//! Real custody evidence must not wait behind an acknowledged history response.
use super::*;
use crate::node::account_sync_wire::AccountHistoryFrame;
use crate::node::test_support::{IndependentPeerRuntime, StartupDocumentPages};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use tokio::sync::{Semaphore, oneshot};

// A record becomes visible during import, before the peer's terminal digest
// has been checked. Observe the live sibling pull without requesting a page.
#[derive(Clone, Copy, Debug, Default)]
struct CustodyProgress {
    source_pages: StartupDocumentPages,
    sibling_pages: StartupDocumentPages,
    source_ack_revision: Option<u64>,
    source_cooldowns: usize,
    history_sweeps: usize,
    wakes: usize,
    requests: usize,
    comparisons: usize,
    local_denials: usize,
    interruptions: usize,
    compared: bool,
    terminal: bool,
}

impl CustodyProgress {
    fn can_start_wake(&self, has_source_report: bool) -> bool {
        has_source_report && self.source_pages.ready() && self.sibling_pages.ready()
    }

    fn ready(&self, published: u64) -> bool {
        self.source_ack_revision.is_some_and(|ack| ack >= published)
            && self.history_sweeps > 0
            && self.compared
            && self.terminal
    }

    fn observe_source(&mut self, phase: &str) {
        self.source_pages.observe(phase);
        if let Some(revision) = phase
            .strip_prefix("wake_send_ack revision=")
            .and_then(|value| value.parse::<u64>().ok())
            .filter(|revision| *revision > 0)
        {
            self.source_ack_revision = self.source_ack_revision.max(Some(revision));
        } else if phase.starts_with("remote_cooldown ") {
            self.source_cooldowns += 1;
        }
    }

    fn observe(&mut self, phase: &str) {
        self.sibling_pages.observe(phase);
        match phase {
            "document_scope_started scope=Optional" | "custody_setup_exchange_started" => {
                if phase == "custody_setup_exchange_started" {
                    self.requests += 1;
                }
                self.compared = false;
                self.terminal = false;
            }
            "custody_setup_exchange_completed settled=true" => {
                self.comparisons += 1;
                self.compared = true;
            }
            _ if phase.starts_with("wake_received ") => self.wakes += 1,
            _ if phase.starts_with("history_sweep_committed ") => self.history_sweeps += 1,
            _ if phase.starts_with("page_end ") && phase.contains("scope=Optional") => {
                self.terminal =
                    crate::node::test_support::terminal_document_scope(phase) == Some("Optional");
                if phase.contains("outcome=capacity_busy") {
                    self.local_denials += 1;
                } else if !phase.contains("outcome=ok ") {
                    self.interruptions += 1;
                }
            }
            _ => {}
        }
    }
}

#[test]
fn held_history_wake_requires_the_report_and_both_mandatory_directions() {
    let control =
        "page_end outcome=ok scope=Control completed=true pending=false after=false deferred=false";
    let directory = control.replace("Control", "Directory");
    let mut progress = CustodyProgress::default();
    progress.observe_source(control);
    let mut missing_source_directory = progress;
    missing_source_directory.observe(control);
    missing_source_directory.observe(&directory);
    assert!(!missing_source_directory.can_start_wake(true));
    progress.observe_source(&directory);
    progress.observe_source(&directory);
    progress.observe(control);
    for phase in [
        directory.replace("Directory", "Optional"),
        directory.replace("outcome=ok", "outcome=capacity_busy"),
        directory.replace("pending=false", "pending=true"),
        directory.replace("deferred=false", "deferred=true"),
    ] {
        progress.observe(&phase);
        assert!(!progress.can_start_wake(true));
    }
    progress.observe(&directory);
    assert!(!progress.can_start_wake(false));
    assert!(progress.can_start_wake(true));
}

#[test]
fn held_history_setup_requires_a_current_custody_comparison() {
    let terminal = "page_end outcome=ok scope=Optional completed=true pending=false after=false deferred=false";
    let mut progress = CustodyProgress::default();
    progress.observe("custody_setup_exchange_started");
    progress.observe("custody_setup_exchange_completed settled=false");
    progress.observe(terminal);
    assert!(!progress.ready(2));
    progress.observe("custody_setup_exchange_started");
    progress.observe("custody_setup_exchange_completed settled=true");
    progress.observe(terminal);
    progress.observe("history_sweep_committed revision=1");
    progress.observe("wake_send_ack revision=2");
    assert!(
        !progress.ready(2),
        "a reverse Wake cannot qualify the source"
    );
    progress.observe_source("wake_send_ack revision=invalid");
    progress.observe_source("wake_send_ack revision=0");
    assert_eq!(progress.source_ack_revision, None);
    progress.observe_source("wake_send_ack revision=1");
    assert!(progress.ready(1));
    assert!(
        !progress.ready(2),
        "a startup acknowledgement can predate custody"
    );
    progress.observe_source("wake_send_ack revision=3");
    progress.observe_source("wake_send_ack revision=1");
    assert!(progress.ready(2));
    progress.observe("document_scope_started scope=Optional");
    progress.observe("wake_received revision=2");
    progress.observe("page_end outcome=capacity_busy scope=Optional");
    assert!(!progress.ready(2));
    assert_eq!(progress.local_denials, 1);
    progress.observe("custody_setup_exchange_started");
    progress.observe("custody_setup_exchange_completed settled=true");
    progress.observe(&terminal.replace("pending=false", "pending=true"));
    progress.observe(&terminal.replace("Optional", "Directory"));
    assert!(!progress.ready(2));
    progress.observe(terminal);
    assert!(progress.ready(2));
    progress.observe("custody_setup_exchange_started");
    assert!(!progress.ready(2));
}

struct ReleaseHistoryOnDrop(Arc<Semaphore>);
impl Drop for ReleaseHistoryOnDrop {
    fn drop(&mut self) {
        self.0.close();
    }
}

#[tokio::test]
async fn external_custody_reaches_sibling_while_authenticated_history_is_held() {
    let dir = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let source = node(&dir.path().join("source"), &account);
    let sibling = node(&dir.path().join("sibling"), &account);
    let external = node(&dir.path().join("external"), &Account::generate());
    let genesis = Event::new(
        &source.identity,
        new_channel_id(),
        1,
        vec![],
        1,
        1,
        EventKind::MembershipChange,
        ChannelMeta {
            name: "Held history custody".into(),
            members: vec![
                source.identity.public(),
                sibling.identity.public(),
                external.identity.public(),
            ],
            epoch: 0,
            owner: source.user_id(),
        }
        .encode(),
    );
    let group = genesis.conversation_id;
    for node in [&source, &sibling, &external] {
        install(node, &genesis);
        assert!(node.device_sync_policy().history);
    }
    link(&source, &sibling);
    link(&sibling, &source);
    let mut addresses = Vec::new();
    let mut listeners = Vec::new();
    for (name, node) in [
        ("source", &source),
        ("sibling", &sibling),
        ("external", &external),
    ] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        configure(node, &dir.path().join(name), address.port());
        addresses.push(address);
        listeners.push(listener);
    }
    for (observer, host, address) in [
        (&source, &sibling, addresses[1]),
        (&sibling, &source, addresses[0]),
    ] {
        advertise_configured_peer(observer, host, address);
        observer.cached_peer_snapshot_async().await.unwrap();
        let configured = configured_announcement(host, address.port()).unwrap();
        assert!(
            observer.historical_author(&configured.ed25519_pub).as_ref() == Some(&configured),
            "cold custody discovery must cache the proof presented by the authenticated host"
        );
    }
    // No real external handshake/cache exists before the held history page.
    // The signed physical membership is real; only its advertised route is down.
    for node in [&source, &sibling] {
        node.roster.lock().unwrap().update(
            &external.signed_announce("Offline custody member", 9),
            addresses[2].ip(),
            &node.user_id(),
        );
    }
    let external_listener = listeners.pop().unwrap();
    let sibling_listener = listeners.pop().unwrap();
    let source_listener = listeners.pop().unwrap();
    // The observer reads durable state synchronously. Each real peer owns
    // its reactor, including the external host that stays offline until held.
    // Start the real host and its repair workers immediately. Only the
    // outgoing Wake publisher waits for the report and mandatory startup pages.
    let (start_wake, gate) = oneshot::channel();
    let mut source_host = IndependentPeerRuntime::start_multithreaded_with(
        source.clone(),
        source_listener,
        move |node, listener| node.run_accept_loop_with_wake_gate(listener, gate),
    )
    .await;
    let mut sibling_host =
        IndependentPeerRuntime::start_multithreaded(sibling.clone(), sibling_listener).await;
    let mut external_host =
        IndependentPeerRuntime::start_multithreaded(external.clone(), external_listener).await;
    let progress = Arc::new(Mutex::new(CustodyProgress::default()));
    *source.account_client_test_hook.lock().unwrap() = Some(Arc::new({
        let expected = sibling.identity.public();
        let progress = progress.clone();
        move |peer, phase| {
            if peer == expected {
                progress.lock().unwrap().observe_source(&phase);
            }
        }
    }));
    *sibling.account_client_test_hook.lock().unwrap() = Some(Arc::new({
        let expected = source.identity.public();
        let progress = progress.clone();
        move |peer, phase| {
            if peer == expected {
                progress.lock().unwrap().observe(&phase);
            }
        }
    }));
    source_host.launch();
    sibling_host.launch();
    let sender = source.clone();
    source_host
        .runtime_handle()
        .spawn(async move {
            sender
                .send_channel_message(group, b"original custody target")
                .await
        })
        .await
        .unwrap()
        .unwrap();
    let event = source.channel_history(group, 10).unwrap()[0].id;
    let own_copy = crate::node::AccountDocumentKey::ChannelCustody {
        channel: hex::encode(group.as_bytes()),
        event: event.to_hex(),
        holder: sibling.user_id(),
    };
    let writer = source.user_id();
    let source_report = || {
        source
            .account_document_meta(&own_copy)
            .filter(|meta| meta.writer_device == writer)
    };
    let bootstrapped = super::cold_account_setup(async {
        // A durable-have probe can record either a signed negative or the
        // sibling's own copy. Neither counts as an external holder. The report
        // may arrive while both directions are negotiating mandatory pages.
        // A failed first Wake can cool the route beyond this setup deadline.
        super::observe_account_fixture_condition(|| {
            let reported = source_report().is_some();
            progress.lock().unwrap().can_start_wake(reported)
        })
        .await;
        let setup = *progress.lock().unwrap();
        assert!(
            setup.source_pages.ready() && setup.sibling_pages.ready(),
            "premature source Wake gate: {setup:?}"
        );
        assert_eq!(
            setup.source_ack_revision, None,
            "source Wake ran before custody setup"
        );
        let published = source.account_wake_token_for_test().1;
        start_wake
            .send(())
            .expect("source host must survive custody setup");
        loop {
            match sibling.channel_history(group, 10) {
                Ok(rows)
                    if rows.iter().any(|row| row.id == event && row.from_me)
                        && sibling.channel_custody_count(group, event).unwrap() == Some(0)
                        && source_report().is_some_and(|meta| {
                            sibling.account_document_meta(&own_copy).as_ref() == Some(&meta)
                        })
                        && progress.lock().unwrap().ready(published) =>
                {
                    break;
                }
                Ok(_)
                | Err(crate::node::NodeError::Log(crate::eventlog::LogError::StaleCursor)) => {}
                Err(_) => panic!("cold custody history observation failed"),
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
    if let Err(error) = bootstrapped {
        let custody_state = |node: &Node| {
            let observations = node.channel_custody_observations(group, event);
            let positive = observations.iter().filter(|meta| !meta.tombstone);
            let readable = positive
                .clone()
                .filter(|meta| node.channel_custody_holder_binding(&meta.key).is_some())
                .count();
            let physical = node
                .channels
                .lock()
                .unwrap()
                .state(&group)
                .is_some_and(|state| node.channel_identity_matches_account(state));
            (observations.len(), positive.count(), readable, physical)
        };
        let source_evidence = custody_state(&source);
        let sibling_evidence = custody_state(&sibling);
        let sibling_outgoing_copy = sibling
            .channel_history(group, 10)
            .map(|rows| rows.iter().any(|row| row.id == event && row.from_me));
        let source_custody = source.channel_custody_count(group, event);
        let sibling_custody = sibling.channel_custody_count(group, event);
        let external_has_original = external
            .log
            .lock()
            .unwrap()
            .get(&event)
            .map(|event| event.is_some());
        let observed = *progress.lock().unwrap();
        panic!(
            "the real outgoing copy, entitlement and own-sibling-only evidence must bootstrap: {error:?}; sibling_outgoing_copy={sibling_outgoing_copy:?} source_custody={source_custody:?} sibling_custody={sibling_custody:?} external_has_original={external_has_original:?} evidence=(total,positive,readable,physical) source={source_evidence:?} sibling={sibling_evidence:?} progress={observed:?}"
        );
    }
    assert_eq!(source.channel_custody_count(group, event).unwrap(), Some(0));
    assert!(external.log.lock().unwrap().get(&event).unwrap().is_none());

    let release = Arc::new(Semaphore::new(0));
    let _release_on_drop = ReleaseHistoryOnDrop(release.clone());
    let (arrived, held) = oneshot::channel();
    let arrived = Arc::new(Mutex::new(Some(arrived)));
    let history_requests = Arc::new(AtomicUsize::new(0));
    let exact_sibling = sibling.identity.public();
    *source.account_session_test_hook.lock().unwrap() = Some(Arc::new({
        let release = release.clone();
        let history_requests = history_requests.clone();
        move |peer, frame| {
            let release = release.clone();
            let arrived = arrived.clone();
            let history_requests = history_requests.clone();
            let exact_sibling = exact_sibling.clone();
            Box::pin(async move {
                if peer != exact_sibling || !matches!(frame, AccountHistoryFrame::Request { .. }) {
                    return;
                }
                history_requests.fetch_add(1, Ordering::SeqCst);
                let signal = arrived.lock().unwrap().take();
                if let Some(signal) = signal {
                    let _ = signal.send(());
                    // SessionReady was sent; only this history response waits.
                    let _ = release.acquire().await;
                }
            })
        }
    }));
    source.note_account_local_change();
    super::cold_account_setup(held)
        .await
        .unwrap_or_else(|error| {
            let observed = *progress.lock().unwrap();
            panic!("the next real authenticated History request must reach the gate: {error:?} progress={observed:?}")
        })
        .unwrap();

    let at_hold = *progress.lock().unwrap();
    external_host.launch();
    advertise_configured_peer(&source, &external, addresses[2]);
    advertise_configured_peer(&external, &source, addresses[0]);
    // Keep the sibling's external route unreachable: only a private document
    // from the original source may carry this actual external possession proof.
    let custody_key = crate::node::AccountDocumentKey::ChannelCustody {
        channel: hex::encode(group.as_bytes()),
        event: event.to_hex(),
        holder: external.user_id(),
    };
    let converged = tokio::time::timeout(Duration::from_secs(8), async {
        loop {
            if source.channel_custody_count(group, event).unwrap() == Some(1)
                && sibling.channel_custody_count(group, event).unwrap() == Some(1)
                && source.account_document_meta(&custody_key)
                    == sibling.account_document_meta(&custody_key)
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
    let source_count = source.channel_custody_count(group, event).unwrap();
    let external_has_original = external.log.lock().unwrap().get(&event).unwrap().is_some();
    let source_meta = source.account_document_meta(&custody_key);
    let sibling_count = sibling.channel_custody_count(group, event).unwrap();
    let matched =
        source_meta.is_some() && source_meta == sibling.account_document_meta(&custody_key);
    let before_release = *progress.lock().unwrap();
    release.close();
    source.note_account_local_change();
    let resumed = tokio::time::timeout(Duration::from_secs(8), async {
        loop {
            if history_requests.load(Ordering::SeqCst) >= 2
                && sibling.channel_custody_count(group, event).unwrap() == Some(1)
                && source.account_document_meta(&custody_key)
                    == sibling.account_document_meta(&custody_key)
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
    *source.account_session_test_hook.lock().unwrap() = None;
    *source.account_client_test_hook.lock().unwrap() = None;
    *sibling.account_client_test_hook.lock().unwrap() = None;
    let after_release = *progress.lock().unwrap();
    for node in [&source, &sibling, &external] {
        node.runtime_work.close();
    }
    let stopping = async {
        tokio::join!(
            source_host.stop(),
            sibling_host.stop(),
            external_host.stop()
        );
    };
    tokio::pin!(stopping);
    if tokio::time::timeout(Duration::from_secs(5), &mut stopping)
        .await
        .is_err()
    {
        // Keep the joins and profiles alive even when the drain bound fails.
        stopping.await;
        panic!("released history fixture must drain owned work");
    }
    assert!(
        resumed.is_ok(),
        "history and custody must resume after release: requests={} before_release=(source={source_count:?}, sibling={sibling_count:?}, external={external_has_original}, matched={matched}) progress={at_hold:?} -> {before_release:?} -> {after_release:?}",
        history_requests.load(Ordering::SeqCst),
    );
    assert_eq!(
        source_count,
        Some(1),
        "the real custody retry producer must authenticate external durable possession while history is held"
    );
    assert!(external_has_original);
    assert!(source_meta.is_some());
    assert!(
        converged.is_ok(),
        "external custody must converge while history is held: sibling={sibling_count:?} matched={matched} progress={at_hold:?} -> {before_release:?}"
    );
}
