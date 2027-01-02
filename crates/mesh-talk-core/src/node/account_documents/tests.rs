use super::*;
use store::AccountDocumentStore;
#[path = "inventory_causality_tests.rs"]
mod inventory_causality;
// A positive asynchronous history observer may see an unfinished projection.
// Keep Pending distinct from ready-empty history and propagate every real error.
fn ready_history(
    result: Result<Vec<crate::node::HistoryEntry>, crate::node::NodeError>,
) -> Option<Vec<crate::node::HistoryEntry>> {
    match result {
        Ok(history) => Some(history),
        Err(crate::node::NodeError::Log(crate::eventlog::LogError::StaleCursor)) => None,
        Err(error) => panic!("history observation failed: {error}"),
    }
}

fn key() -> AccountDocumentKey {
    AccountDocumentKey::Draft {
        conversation: DocumentConversation::Account("a".repeat(32)),
    }
}
#[test]
fn signed_documents_survive_restart_and_enforce_cas_tombstones_and_account_scope() {
    let dir = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let writer = DeviceIdentity::generate().public().user_id();
    let mut store =
        AccountDocumentStore::open(dir.path(), "pw", &account.public().ed25519_pub).unwrap();
    let first = store
        .put(
            &account,
            writer.clone(),
            key(),
            b"private draft",
            None,
            false,
        )
        .unwrap();
    assert!(first.valid(&account.public().ed25519_pub));
    assert!(
        store
            .put(&account, writer.clone(), key(), b"stale", None, false)
            .is_err()
    );
    drop(store);
    let mut store =
        AccountDocumentStore::open(dir.path(), "pw", &account.public().ed25519_pub).unwrap();
    assert_eq!(
        store.get(&key()).unwrap().unwrap().payload(),
        b"private draft"
    );
    let removed = store
        .put(&account, writer, key(), &[], Some(&first.version()), true)
        .unwrap();
    assert!(removed.tombstone);
    assert!(store.get(&key()).unwrap().is_none());
    assert!(
        !format!(
            "{:?}",
            AccountDocument {
                meta: first,
                payload: b"private draft".to_vec()
            }
        )
        .contains("private draft")
    );
    let other = Account::generate();
    assert!(
        AccountDocumentStore::open(dir.path(), "pw", &other.public().ed25519_pub)
            .unwrap()
            .meta(&key())
            .is_none()
    );
}
#[test]
fn call_history_checkpoint_reopens_and_completion_replaces_one_peer_row() {
    let dir = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let writer = DeviceIdentity::generate().public().user_id();
    let open =
        || AccountDocumentStore::open(dir.path(), "pw", &account.public().ed25519_pub).unwrap();
    let peer = "a".repeat(32);
    let key = AccountDocumentKey::CallHistory {
        floor: None,
        peer_account: peer.clone(),
        started_ms: 42,
        call_id: "call-1".into(),
    };
    let mut store = open();
    let provisional = br#"{"outgoing":true,"video":false,"outcome":"interrupted","seconds":null}"#;
    let completed = br#"{"outgoing":true,"video":false,"outcome":"completed","seconds":8}"#;
    let checkpoint = store
        .put(
            &account,
            writer.clone(),
            key.clone(),
            provisional,
            None,
            false,
        )
        .unwrap();
    drop(store);
    let mut store = open();
    assert_eq!(
        store.recent_calls(&peer, 1, 0).unwrap()[0].payload(),
        provisional
    );
    store
        .put(
            &account,
            writer,
            key,
            completed,
            Some(&checkpoint.version()),
            false,
        )
        .unwrap();
    drop(store);
    let store = open();
    let rows = store.recent_calls(&peer, 10, 0).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].payload(), completed);
    assert!(store.recent_calls(&peer, 10, 43).unwrap().is_empty());
    assert!(
        store
            .recent_calls(&"b".repeat(32), 10, 0)
            .unwrap()
            .is_empty()
    );
}

pub(in crate::node) fn node(path: &std::path::Path, account: &Account) -> std::sync::Arc<Node> {
    node_with_identity(path, account, DeviceIdentity::generate())
}
pub(super) fn node_with_identity(
    path: &std::path::Path,
    account: &Account,
    identity: DeviceIdentity,
) -> std::sync::Arc<Node> {
    use crate::discovery::Roster;
    use std::sync::{Arc, Mutex};
    use tokio::sync::mpsc;
    std::fs::create_dir_all(path).unwrap();
    let (tx, _) = mpsc::unbounded_channel();
    let (ctx, _) = mpsc::unbounded_channel();
    let (ftx, _) = mpsc::unbounded_channel();
    Node::open_with_account(
        identity,
        Account::from_secret_bytes(account.secret_bytes()),
        Arc::new(Mutex::new(Roster::default())),
        tx,
        ctx,
        ftx,
        &path.join("events.log"),
        &path.join("sent.log"),
        "pw",
    )
    .unwrap()
}

pub(super) use super::super::test_support::settle_group_metadata;

#[tokio::test]
async fn channel_custody_scheduling_tracks_group_rows_without_restarting_for_private_messages() {
    use crate::eventlog::{Author, ConversationId, Event, EventKind};
    let dir = tempfile::tempdir().unwrap();
    let node = node(dir.path(), &Account::generate());
    let group = node.create_channel("Custody scope", vec![]).await.unwrap();
    let private = ConversationId::new([0x82; 32]);
    let append = |conversation: ConversationId, kind| {
        let mut log = node.log.lock().unwrap();
        let author = Author::from_ed25519(node.identity.public().ed25519_pub);
        let (parents, lamport) = log.prepare(&conversation).unwrap();
        let sequence = log.next_sequence(&conversation, &author).unwrap();
        let event = Event::new(
            &node.identity,
            conversation,
            sequence,
            parents,
            lamport,
            1,
            kind,
            vec![1],
        );
        log.append_durable(event).unwrap();
    };
    let observe = || node.channel_custody_projection_revision().unwrap();
    let initial = observe();
    append(private, EventKind::Message);
    assert_eq!(
        observe(),
        initial,
        "private message must not restart group custody"
    );
    append(private, EventKind::FileManifest);
    assert_eq!(
        observe(),
        initial,
        "private manifest must not restart group custody"
    );
    append(group, EventKind::Message);
    let message = observe();
    assert_ne!(message, initial);
    append(group, EventKind::React);
    assert_eq!(observe(), message);
    append(group, EventKind::FileManifest);
    assert_ne!(observe(), message);
}

#[tokio::test]
async fn read_receipt_publication_only_invalidates_receipt_observers() {
    let dir = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let node = node(dir.path(), &account);
    let mut desktop = node.subscribe_desktop_ui_changes();
    let mut documents = node.subscribe_account_documents();
    let before = *desktop.borrow_and_update();
    let conversation = DocumentConversation::Account("a".repeat(32));
    let message = "b".repeat(64);

    let custody = node.observe_channel_custody_revision().await.unwrap();
    let publication = node.group_publication_revision().unwrap();
    let file_authority = node.group_file_authority_revision().unwrap();
    let meta = node
        .mark_account_message_seen_if(conversation.clone(), message.clone(), |commit| commit())
        .unwrap();
    let after = *desktop.borrow_and_update();
    assert_eq!(after.state, before.state);
    assert_eq!(after.documents, before.documents);
    assert_eq!(after.read_receipts, before.read_receipts + 1);
    assert!(documents.has_changed().unwrap());
    documents.borrow_and_update();
    let page = node
        .account_documents(AccountDocumentDomain::ReadReceipt, None, 1)
        .unwrap();
    assert_eq!(page.items, vec![meta.clone()]);

    let duplicate = node
        .mark_account_message_seen_if(conversation, message, |commit| commit())
        .unwrap();
    assert_eq!(duplicate, meta);
    assert!(!desktop.has_changed().unwrap());
    assert!(!documents.has_changed().unwrap());

    assert_eq!(
        node.group_file_authority_revision().unwrap(),
        file_authority
    );
    assert_eq!(node.group_publication_revision().unwrap(), publication);
    node.documents_imported_domain(Some(AccountDocumentDomain::ReadReceipt));
    assert_eq!(node.group_publication_revision().unwrap(), publication);
    assert_eq!(
        node.group_file_authority_revision().unwrap(),
        file_authority
    );
    let imported = *desktop.borrow_and_update();
    assert_eq!(imported.state, after.state);
    assert_eq!(imported.documents, after.documents);
    assert_eq!(imported.read_receipts, after.read_receipts + 1);
    assert!(documents.has_changed().unwrap());
    assert_eq!(
        node.observe_channel_custody_revision().await.unwrap(),
        custody
    );
    node.documents_imported_domain(Some(AccountDocumentDomain::ChannelCustody));
    let witnessed = node.observe_channel_custody_revision().await.unwrap();
    assert_ne!(witnessed, custody);
    assert_eq!(
        node.group_file_authority_revision().unwrap(),
        file_authority
    );
    node.documents_imported_domain(Some(AccountDocumentDomain::GroupControl));
    assert_ne!(
        node.observe_channel_custody_revision().await.unwrap(),
        witnessed
    );
    let changed_publication = node.group_publication_revision().unwrap();
    assert_ne!(changed_publication, publication);
    let changed = node.group_file_authority_revision().unwrap();
    assert_ne!(changed, file_authority);
    node.documents_imported_domain(None);
    assert_ne!(
        node.group_publication_revision().unwrap(),
        changed_publication
    );
    assert_ne!(node.group_file_authority_revision().unwrap(), changed);
}

#[test]
fn completed_channel_metadata_wakes_deferred_inventory_without_an_idle_loop() {
    use crate::{
        channel::{ChannelMeta, new_channel_id},
        eventlog::{Event, EventKind},
    };
    use futures_util::FutureExt;
    let directory = tempfile::tempdir().unwrap();
    let source = node(directory.path(), &Account::generate());
    let group = new_channel_id();
    let initial = Event::new(
        &source.identity,
        group,
        1,
        vec![],
        1,
        1,
        EventKind::MembershipChange,
        ChannelMeta {
            name: "Deferred inventory".into(),
            members: vec![source.identity.public()],
            epoch: 0,
            owner: source.user_id(),
        }
        .encode(),
    );
    source.log.lock().unwrap().append(initial).unwrap();
    while source
        .account_sync_notify
        .notified()
        .now_or_never()
        .is_some()
    {}
    assert!(matches!(
        source.try_publish_group_inventory_groups(&[group]),
        Err(NodeError::Log(crate::eventlog::LogError::StaleCursor))
    ));
    assert!(
        source
            .account_sync_notify
            .notified()
            .now_or_never()
            .is_none()
    );
    settle_group_metadata(&source, group);
    assert!(
        source
            .account_sync_notify
            .notified()
            .now_or_never()
            .is_some(),
        "completed metadata must resume the publisher that observed Pending"
    );
    source.refresh_channel_control_metadata(group).unwrap();
    assert!(
        source
            .account_sync_notify
            .notified()
            .now_or_never()
            .is_none(),
        "an unchanged ready read must not create a publication wake loop"
    );
    group_inventory_source_document(&source, group);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn failed_initial_sibling_custody_is_repaired_after_history_recovers() {
    failed_initial_sibling_custody_recovery(false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn routed_offline_member_does_not_starve_sibling_custody_report_after_history_recovers() {
    failed_initial_sibling_custody_recovery(true).await;
}

#[tokio::test]
async fn custody_report_progresses_while_unrelated_channel_recovery_is_held() {
    use crate::{discovery::Announce, node::account_devices::AccountDevice};
    use futures_util::FutureExt;
    use std::sync::{Arc, atomic::Ordering};
    use std::time::{Duration, Instant};
    use tokio::net::TcpListener;

    let dir = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let source = node(&dir.path().join("source"), &account);
    let sibling = node(&dir.path().join("sibling"), &account);
    let unrelated = DeviceIdentity::generate();
    let group = source
        .create_channel("Pending report", vec![sibling.identity.public()])
        .await
        .unwrap();
    source
        .send_channel_message(group, b"original pending custody report")
        .await
        .unwrap();
    let event = source.channel_history(group, 10).unwrap()[0].id;
    assert!(source.channel_custody_observations(group, event).is_empty());
    let other = source
        .create_channel("Unrelated recovery", vec![unrelated.public()])
        .await
        .unwrap();
    assert!(
        source.channel_history(other, 10).unwrap().is_empty(),
        "the held route cannot be selected for any locally authored message custody"
    );
    for (owner, peer) in [(&source, &sibling), (&sibling, &source)] {
        owner
            .account_devices
            .lock()
            .unwrap()
            .insert(AccountDevice {
                public: peer.identity.public(),
                certificate: account.certify(&peer.identity.public().ed25519_pub),
            })
            .unwrap();
    }
    let sibling_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let sibling_address = sibling_listener.local_addr().unwrap();
    source.roster.lock().unwrap().update(
        &Announce::new_with_account(
            &sibling.identity,
            &account,
            "custody sibling",
            sibling_address.port(),
        ),
        sibling_address.ip(),
        &source.user_id(),
    );
    let mut held = OfflineCustodyRoute::start(&source, true).await;
    source.roster.lock().unwrap().update(
        &Announce::new(&unrelated, "unrelated recovery", held.address.port()),
        held.address.ip(),
        &source.user_id(),
    );
    source
        .channel_recovery_periodic_disabled
        .store(true, Ordering::Relaxed);
    source.schedule_channel_recovery(other);
    let mut tasks = tokio::task::JoinSet::new();
    let (start_parent, parent_ready) = tokio::sync::oneshot::channel();
    let recovering = Arc::clone(&source);
    let parent = tasks
        .spawn(async move {
            parent_ready.await.unwrap();
            recovering
                .run_channel_recovery_with_maintenance(
                    Arc::new(tokio::sync::Notify::new()),
                    true,
                    std::future::pending(),
                )
                .await;
        })
        .id();
    let dial_port = Arc::new(std::sync::Mutex::new(None));
    let previous = source.account_client_test_hook.lock().unwrap().take();
    let inherited = previous.clone();
    let observed_port = Arc::clone(&dial_port);
    let expected_peer = unrelated.public();
    let installed: Arc<super::super::account_session::AccountClientTestHook> =
        Arc::new(move |peer, phase| {
            if tokio::task::try_id() == Some(parent)
                && peer == expected_peer
                && let Some(ports) = phase.strip_prefix("dial_socket_ports=(Some(")
                && let Some(port) = ports
                    .split(')')
                    .next()
                    .and_then(|value| value.parse::<u16>().ok())
            {
                *observed_port.lock().unwrap() = Some(port);
            }
            if let Some(inherited) = &inherited {
                inherited(peer, phase);
            }
        });
    struct RestoreHook {
        node: Arc<Node>,
        previous: Option<Arc<super::super::account_session::AccountClientTestHook>>,
        installed: Arc<super::super::account_session::AccountClientTestHook>,
    }
    impl Drop for RestoreHook {
        fn drop(&mut self) {
            let mut current = self.node.account_client_test_hook.lock().unwrap();
            if current
                .as_ref()
                .is_some_and(|hook| Arc::ptr_eq(hook, &self.installed))
            {
                *current = self.previous.take();
            }
        }
    }
    *source.account_client_test_hook.lock().unwrap() = Some(Arc::clone(&installed));
    let _restore = RestoreHook {
        node: Arc::clone(&source),
        previous,
        installed,
    };
    start_parent.send(()).unwrap();
    let outcome = std::panic::AssertUnwindSafe(async {
        let accepted_peer = tokio::time::timeout(Duration::from_secs(8), held.attempts.recv()).await
            .expect("unrelated recovery must send actual Noise bytes before custody measurement")
            .expect("the held endpoint remains owned");
        assert_eq!(Some(accepted_peer.port()), *dial_port.lock().unwrap(),
            "the held Noise bytes belong to this exact recovery parent's dial, not another publisher");
        assert!(!*held.release.borrow());
        assert!(source.channel_custody_observations(group, event).is_empty(), "no report was warmed before the unrelated hold");
        // Keep the sibling genuinely empty while the production recovery owner
        // runs: a range exchange could otherwise install the original and
        // legitimately supersede the negative observation before inspection.
        // Only exact Have is served; all other authenticated request frames stay
        // held on their own connection, without retaining a store mutex.
        let negative_queries = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let served_negative_queries = Arc::clone(&negative_queries);
        let serving = Arc::clone(&sibling);
        let expected_source = source.identity.public();
        tasks.spawn(async move {
            let mut children = tokio::task::JoinSet::new();
            loop {
                tokio::select! {
                    accepted = sibling_listener.accept() => {
                        let (stream, _) = accepted.unwrap();
                        let Some(permit) = serving.runtime_work.admit() else { return; };
                        let peer = Arc::clone(&serving);
                        let queries = Arc::clone(&served_negative_queries);
                        let expected_source = expected_source.clone();
                        children.spawn(permit.track(Box::pin(async move {
                            let Ok(mut channel) = peer.privacy_accept(stream).await else { return; };
                            assert_eq!(channel.peer_identity(), &expected_source);
                            let store = peer.sync_store(channel.peer_identity());
                            let Some(_reception) = peer.request_reception_scope(&store, &channel) else { return; };
                            while let Ok(bytes) = channel.recv().await {
                                if super::super::session::durable_have_query_for_test(&bytes) != Some((group, event)) {
                                    std::future::pending::<()>().await;
                                    return;
                                }
                                assert!(peer.log.lock().unwrap().get(&event).unwrap().is_none(),
                                    "the negative responder must not acquire the original through concurrent recovery");
                                queries.fetch_add(1, Ordering::Release);
                                match super::super::session::serve_wire_bytes(&mut channel, &store, &bytes).await {
                                    Ok(super::super::session::Served::Handled(id)) => {
                                        assert_eq!(id, group);
                                    }
                                    _ => return,
                                }
                            }
                        })));
                    }
                    result = children.join_next(), if !children.is_empty() => {
                        if let Some(Err(error)) = result {
                            assert!(error.is_cancelled(), "negative Have responder failed: {error}");
                        }
                    }
                }
            }
        });
        let started = Instant::now();
        source.channel_recovery_periodic_disabled.store(false, Ordering::Relaxed);
        tokio::time::timeout(Duration::from_secs(8), async {
            loop {
                let changed = source.delivery_status_notify.notified();
                tokio::pin!(changed);
                changed.as_mut().enable();
                let observations = source.channel_custody_observations(group, event);
                if !observations.is_empty() { break; }
                changed.await;
            }
        }).await.expect("authenticated custody report must publish while unrelated recovery remains held");
        assert!(started.elapsed() < Duration::from_secs(8));
        assert!(!*held.release.borrow(), "the report cannot borrow completion of the unrelated exchange");
        assert!(negative_queries.load(Ordering::Acquire) > 0,
            "the report must follow the sibling's real exact-event Have response");
        assert!(sibling.log.lock().unwrap().get(&event).unwrap().is_none(),
            "original transfer remains held throughout the negative report measurement");
        let observations = source.channel_custody_observations(group, event);
        let expected_key = AccountDocumentKey::ChannelCustody {
            channel: hex::encode(group.as_bytes()),
            event: event.to_hex(),
            holder: sibling.user_id(),
        };
        assert!(observations.iter().any(|meta| {
            meta.valid(&account.public().ed25519_pub) && meta.tombstone
                && meta.writer_device == source.user_id() && meta.key == expected_key
        }), "the source signed the current sibling's negative exact-event durable-have observation");
    }).catch_unwind().await;
    held.release.send_replace(true);
    source.runtime_work.close();
    sibling.runtime_work.close();
    let retired = tokio::time::timeout(Duration::from_secs(5), async {
        held.stop().await;
        tasks.shutdown().await;
        source.runtime_work.drain().await;
        sibling.runtime_work.drain().await;
    })
    .await;
    if retired.is_err() {
        let retained = dir.keep();
        panic!(
            "custody fixture retirement unverified; retained {}",
            retained.display()
        );
    }
    if let Err(panic) = outcome {
        std::panic::resume_unwind(panic);
    }
}

// This endpoint never authenticates, answers Have, or stores a custody copy.
// Read one real Noise byte before closing so the failure belongs to this route,
// rather than to an unrelated service at a hard-coded host port.
struct OfflineCustodyRoute {
    address: std::net::SocketAddr,
    release: tokio::sync::watch::Sender<bool>,
    attempts: tokio::sync::mpsc::Receiver<std::net::SocketAddr>,
    server: tokio::task::JoinHandle<()>,
}
impl OfflineCustodyRoute {
    async fn start(node: &Node, held: bool) -> Self {
        use tokio::io::AsyncReadExt;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let (release, opened) = tokio::sync::watch::channel(!held);
        let (observed, attempts) = tokio::sync::mpsc::channel(16);
        let work = node.runtime_work.clone();
        let server = tokio::spawn(async move {
            let mut children = tokio::task::JoinSet::new();
            loop {
                tokio::select! {
                    accepted = listener.accept() => {
                        let (mut stream, peer) = accepted.unwrap();
                        let Some(permit) = work.admit() else { return; };
                        let mut opened = opened.clone();
                        let observed = observed.clone();
                        children.spawn(permit.track(Box::pin(async move {
                            let mut byte = [0];
                            if stream.read_exact(&mut byte).await.is_ok() {
                                let _ = observed.try_send(peer);
                                while !*opened.borrow_and_update() {
                                    if opened.changed().await.is_err() { break; }
                                }
                            }
                            // No Noise response or application frame is sent.
                            drop(stream);
                        })));
                    }
                    _ = children.join_next(), if !children.is_empty() => {}
                }
            }
        });
        Self {
            address,
            release,
            attempts,
            server,
        }
    }
    async fn stop(&mut self) {
        self.release.send_replace(true);
        self.server.abort();
        let _ = (&mut self.server).await;
    }
}
impl Drop for OfflineCustodyRoute {
    fn drop(&mut self) {
        self.release.send_replace(true);
        self.server.abort();
    }
}

#[tokio::test]
async fn offline_custody_route_closes_an_observed_real_noise_attempt() {
    use futures_util::FutureExt;
    let dir = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let source = node(&dir.path().join("source"), &account);
    let external = DeviceIdentity::generate();
    let mut route = OfflineCustodyRoute::start(&source, true).await;
    let stream = tokio::net::TcpStream::connect(route.address).await.unwrap();
    let exact_peer = stream.local_addr().unwrap();
    let probe_source = source.clone();
    let expected = external.public();
    let mut probe = tokio::spawn(async move {
        crate::transport::SecureChannel::connect(stream, &probe_source.identity, Some(&expected))
            .await
    });
    let mut probe_result_consumed = false;
    let outcome = std::panic::AssertUnwindSafe(async {
        let peer = tokio::time::timeout(std::time::Duration::from_secs(8), route.attempts.recv())
            .await
            .expect("the exact endpoint must receive real Noise bytes")
            .unwrap();
        assert_eq!(
            peer, exact_peer,
            "the observed Noise bytes belong to this exact accepted socket"
        );
        assert!(
            !probe.is_finished(),
            "an unreleased endpoint cannot complete authentication"
        );
        route.release.send_replace(true);
        let joined = tokio::time::timeout(std::time::Duration::from_secs(8), &mut probe)
            .await
            .expect("closing the observed socket must finish the attempt");
        probe_result_consumed = true;
        let error = match joined.unwrap() {
            Err(error) => error,
            Ok(_) => panic!("the offline endpoint cannot authenticate"),
        };
        assert!(
            super::super::session_pool::retryable_transport_error(&error),
            "{error:?}"
        );
    })
    .catch_unwind()
    .await;
    if !probe_result_consumed {
        probe.abort();
        let _ = probe.await;
    }
    route.stop().await;
    source.runtime_work.close();
    source.runtime_work.drain().await;
    if let Err(panic) = outcome {
        std::panic::resume_unwind(panic);
    }
}

async fn failed_initial_sibling_custody_recovery(with_offline_route: bool) {
    use crate::{discovery::Announce, node::account_devices::AccountDevice};
    use std::time::Duration;
    use tokio::net::TcpListener;
    let dir = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let source = node(&dir.path().join("source"), &account);
    let sibling = node(&dir.path().join("sibling"), &account);
    let external = DeviceIdentity::generate();
    for (owner, peer) in [(&source, &sibling), (&sibling, &source)] {
        owner
            .account_devices
            .lock()
            .unwrap()
            .insert(AccountDevice {
                public: peer.identity.public(),
                certificate: account.certify(&peer.identity.public().ed25519_pub),
            })
            .unwrap();
    }
    // No endpoint exists during initial control publication. The original
    // legacy membership still contains an external principal, currently offline.
    let group = source
        .create_channel(
            "Failed initial custody",
            vec![sibling.identity.public(), external.public()],
        )
        .await
        .unwrap();
    // Establish only signed channel metadata before the message exists.
    // Cold control negotiation must not compete with the two measured
    // recovery paths. Preparation retires its listeners before the failed send.
    prepare_custody_channel(&source, &sibling, group, None).await;
    let source_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let sibling_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let source_addr = source_listener.local_addr().unwrap();
    let sibling_addr = sibling_listener.local_addr().unwrap();
    for (owner, peer, address) in [
        (&source, &sibling, sibling_addr),
        (&sibling, &source, source_addr),
    ] {
        owner.roster.lock().unwrap().update(
            &Announce::new_with_account(&peer.identity, &account, "custody peer", address.port()),
            address.ip(),
            &owner.user_id(),
        );
    }
    // Consume the first dial on this listener without answering Noise. Keep
    // the stream until the real send fails, then retire it before launching
    // recovery so the host never admits an abandoned startup handshake.
    {
        use tokio::io::AsyncReadExt;
        let mut send =
            Box::pin(source.send_channel_message(group, b"synthetic failed initial custody"));
        let held = tokio::select! {
            result = &mut send => panic!("initial send finished before the Noise attempt: {}", result.is_ok()),
            stream = async {
                let (mut stream, _) = sibling_listener.accept().await.unwrap();
                stream.read_u8().await.unwrap();
                stream
            } => stream,
        };
        send.await.unwrap();
        drop(held);
    }
    assert_eq!(
        *source.channel_last_send.lock().unwrap(),
        Some((1, 0)),
        "one real routed sibling was attempted but the original exchange never completed"
    );
    let event = source.channel_history(group, 10).unwrap()[0].id;
    assert!(source.channel_custody_observations(group, event).is_empty());
    assert_eq!(source.channel_custody_count(group, event).unwrap(), Some(0));
    assert!(
        sibling
            .channel_custody_observations(group, event)
            .is_empty()
    );
    assert!(sibling.log.lock().unwrap().get(&event).unwrap().is_none());
    let mut offline = if with_offline_route {
        Some(OfflineCustodyRoute::start(&source, false).await)
    } else {
        None
    };
    if let Some(route) = &offline {
        // Publish only after the original one-peer failure. The fixture owns
        // this unavailable route and never serves the external identity.
        source.roster.lock().unwrap().update(
            &Announce::new(&external, "Offline custody member", route.address.port()),
            source_addr.ip(),
            &source.user_id(),
        );
        assert!(
            source
                .routing_peer(&external.public().user_id())
                .is_some_and(|peer| peer.public == external.public() && peer.addr == route.address)
        );
    }
    #[derive(Debug, Default)]
    struct RecoveryPhases {
        first: [Vec<(u128, String, String)>; 2],
        last: [std::collections::VecDeque<(u128, String, String)>; 2],
    }
    // Each simulated application owns its two protocol workers and reactor.
    // Synchronous history reads on the test runtime must not prevent the
    // source or sibling from accepting and advancing the real recovery.
    let mut source_server = crate::node::test_support::IndependentPeerRuntime::start_multithreaded(
        source.clone(),
        source_listener,
    )
    .await;
    let mut sibling_server =
        crate::node::test_support::IndependentPeerRuntime::start_multithreaded(
            sibling.clone(),
            sibling_listener,
        )
        .await;
    let phases = std::sync::Arc::new(std::sync::Mutex::new(RecoveryPhases::default()));
    let started = std::time::Instant::now();
    struct RestoreHooks<'a> {
        nodes: [&'a Node; 2],
        previous: Vec<Option<std::sync::Arc<super::super::account_session::AccountClientTestHook>>>,
    }
    impl Drop for RestoreHooks<'_> {
        fn drop(&mut self) {
            for (node, old) in self.nodes.into_iter().zip(self.previous.drain(..)) {
                *node.account_client_test_hook.lock().unwrap() = old;
            }
        }
    }
    let mut restore = RestoreHooks {
        nodes: [&source, &sibling],
        previous: Vec::new(),
    };
    for (index, node) in [&source, &sibling].into_iter().enumerate() {
        let old = node.account_client_test_hook.lock().unwrap().take();
        restore.previous.push(old.clone());
        let phases = phases.clone();
        *node.account_client_test_hook.lock().unwrap() =
            Some(std::sync::Arc::new(move |peer, phase| {
                if phase.starts_with("custody_")
                    || phase.starts_with("wake_")
                    || phase == "channel_recovery_custody_input_done unchanged=false"
                    || phase.starts_with("page_end") && phase.contains("scope=Optional")
                {
                    let mut phases = phases.lock().unwrap();
                    let row = (started.elapsed().as_millis(), peer.user_id(), phase.clone());
                    if phases.first[index].len() < 24 {
                        phases.first[index].push(row);
                    } else {
                        if phases.last[index].len() == 24 {
                            phases.last[index].pop_front();
                        }
                        phases.last[index].push_back(row);
                    }
                }
                if let Some(old) = &old {
                    old(peer, phase);
                }
            }));
    }
    source_server.launch();
    sibling_server.launch();
    let failure_snapshot = |stage: &str, history_ok: bool, repaired_ok: Option<bool>| {
        eprintln!(
            "failed-initial custody recovery stage={stage} elapsed={:?} history_ok={history_ok} repaired_ok={repaired_ok:?} offline_route={with_offline_route} source_observations={} sibling_observations={} phases={:?}",
            started.elapsed(),
            source.channel_custody_observations(group, event).len(),
            sibling.channel_custody_observations(group, event).len(),
            phases.lock().unwrap()
        );
    };
    use futures_util::FutureExt;
    let outcome = std::panic::AssertUnwindSafe(async {
        let history = tokio::time::timeout(Duration::from_secs(8), async {
            while !ready_history(sibling.channel_history(group, 10))
                .is_some_and(|history| history.iter().any(|row| row.id == event && row.from_me))
            {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await;
        if history.is_err() {
            failure_snapshot("history", false, None);
        }
        // A failed prerequisite must retain its own boundary, rather than wait
        // another eight seconds and replace its evidence with later traffic.
        history.expect("authenticated History recovers the exact original outgoing message");
        let repaired = tokio::time::timeout(Duration::from_secs(8), async {
            while sibling.channel_custody_count(group, event).unwrap() != Some(0) {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await;
        if repaired.is_err() {
            failure_snapshot("custody", true, Some(false));
        }
        assert!(
            repaired.is_ok(),
            "real failed initial custody must remain repairable: offline_route={with_offline_route} source_observations={} sibling_observations={}",
            source.channel_custody_observations(group, event).len(),
            sibling.channel_custody_observations(group, event).len()
        );
        assert!(!source.channel_custody_observations(group, event).is_empty());
        assert!(!sibling.channel_custody_observations(group, event).is_empty());
    })
    .catch_unwind()
    .await;
    let offline_observed = offline.as_mut().map(|route| {
        let mut retained_wire_attempts = 0;
        while route.attempts.try_recv().is_ok() {
            retained_wire_attempts += 1;
        }
        (
            retained_wire_attempts,
            route.attempts.is_closed(),
            *route.release.borrow(),
        )
    });
    if let Some(route) = &offline {
        route.release.send_replace(true);
    }
    source.runtime_work.close();
    sibling.runtime_work.close();
    let retired = tokio::time::timeout(Duration::from_secs(5), async {
        if let Some(route) = &mut offline {
            route.stop().await;
        }
        tokio::join!(source_server.stop(), sibling_server.stop());
        source.runtime_work.drain().await;
        sibling.runtime_work.drain().await;
    })
    .await;
    if retired.is_err() {
        let retained = dir.keep();
        eprintln!(
            "custody recovery retirement unverified; retained {}",
            retained.display()
        );
        if let Err(panic) = outcome {
            std::panic::resume_unwind(panic);
        }
        panic!(
            "custody recovery retirement unverified; retained {}",
            retained.display()
        );
    }
    drop(restore);
    if let Err(panic) = outcome {
        eprintln!(
            "failed-initial custody cleanup completed_at={:?} offline(retained_wire_attempts,observer_closed,released)={offline_observed:?}",
            started.elapsed(),
        );
        std::panic::resume_unwind(panic);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn nonphysical_history_sibling_can_supply_a_read_only_zero_custody_report() {
    use crate::{discovery::Announce, node::account_devices::AccountDevice};
    use std::time::Duration;
    use tokio::net::TcpListener;
    let dir = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let source = node(&dir.path().join("source"), &account);
    let sibling = node(&dir.path().join("new-sibling"), &account);
    let group = source
        .create_account_channel_invited_if("Existing account group", vec![], |commit| commit())
        .await
        .unwrap();
    source
        .send_channel_message(group, b"before the new device linked")
        .await
        .unwrap();
    let event = source.channel_history(group, 10).unwrap()[0].id;
    assert!(
        source
            .channels
            .lock()
            .unwrap()
            .state(&group)
            .unwrap()
            .owner_account_id()
            .is_some()
    );
    assert!(
        !source
            .channels
            .lock()
            .unwrap()
            .state(&group)
            .unwrap()
            .members()
            .contains(&sibling.identity.public())
    );
    for (owner, peer) in [(&source, &sibling), (&sibling, &source)] {
        owner
            .account_devices
            .lock()
            .unwrap()
            .insert(AccountDevice {
                public: peer.identity.public(),
                certificate: account.certify(&peer.identity.public().ed25519_pub),
            })
            .unwrap();
    }
    // Establish signed account access before timing the plaintext-only
    // History import. No genesis, original event or physical grant is copied.
    prepare_custody_channel(&source, &sibling, group, None).await;
    assert!(sibling.log.lock().unwrap().get(&event).unwrap().is_none());
    let source_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let sibling_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    for (owner, peer, address) in [
        (&source, &sibling, sibling_listener.local_addr().unwrap()),
        (&sibling, &source, source_listener.local_addr().unwrap()),
    ] {
        owner.roster.lock().unwrap().update(
            &Announce::new_with_account(
                &peer.identity,
                &account,
                "new linked device",
                address.port(),
            ),
            address.ip(),
            &owner.user_id(),
        );
    }
    let mut source_server = crate::node::test_support::IndependentPeerRuntime::start_multithreaded(
        source.clone(),
        source_listener,
    )
    .await;
    // Retain real History and bounded inbound serving without introducing a
    // channel-membership producer on the deliberately nonphysical sibling.
    let mut sibling_server =
        crate::node::test_support::IndependentPeerRuntime::start_multithreaded_with(
            sibling.clone(),
            sibling_listener,
            |serving, listener| async move {
                let mut tasks = tokio::task::JoinSet::new();
                tasks.spawn(serving.clone().run_inbound_connections_for_test(listener));
                tasks.spawn(serving.run_account_history_loop());
                while let Some(result) = tasks.join_next().await {
                    result.expect("owned nonphysical sibling service must not panic");
                }
            },
        )
        .await;
    source_server.launch();
    sibling_server.launch();
    let mut history = false;
    let mut shared_count = None;
    let mut requested_absence = false;
    let recovered = tokio::time::timeout(Duration::from_secs(8), async {
        loop {
            history = ready_history(sibling.channel_history(group, 10))
                .is_some_and(|history| history.iter().any(|row| row.id == event && row.from_me));
            let reports = source.channel_custody_observations(group, event);
            let shared = sibling.channel_custody_observations(group, event);
            // History, signed observations and the verified role are separate
            // arrivals. An unresolved role must not be interpreted as zero.
            let signed_absence = history && reports.len() == 1 && reports[0].tombstone;
            if signed_absence && !requested_absence && reports != shared {
                // The history-only receiver can finish its startup pull before
                // the source signs the absence. As for the positive below,
                // request that document once, without relying on a repair tick.
                sibling.request_sibling_pull_for_test(&source.identity.public());
                requested_absence = true;
            }
            if signed_absence && reports == shared {
                // The count checks the current role inside its own read. A
                // separate access check can race the next document projection.
                shared_count = sibling.channel_custody_count(group, event).unwrap();
                if shared_count.is_some() {
                    break;
                }
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
    let original_present = sibling.log.lock().unwrap().get(&event).unwrap().is_some();
    let physically_enrolled = source
        .channels
        .lock()
        .unwrap()
        .state(&group)
        .unwrap()
        .members()
        .contains(&sibling.identity.public());
    let reports = source.channel_custody_observations(group, event);
    let shared_reports = sibling.channel_custody_observations(group, event);
    let mut replies = Vec::with_capacity(2);
    let positive = if recovered.is_ok() {
        // The existing original-event durability boundary, separate from
        // History's plaintext-only import, is required for a positive reply.
        let originals: Vec<_> = source
            .log
            .lock()
            .unwrap()
            .events(&group)
            .unwrap()
            .into_iter()
            .collect();
        for original in originals {
            sibling
                .log
                .lock()
                .unwrap()
                .append_durable(original)
                .unwrap();
        }
        sibling.process_channel(group);
        let peer = source.routing_peer(&sibling.user_id()).unwrap();
        // This explicit recheck can overlap the receiver's document pull.
        // Spend the one permitted retry only after capacity is available and
        // only if the first query had no authenticated answer.
        let query = tokio::time::timeout(Duration::from_secs(8), async {
            let first = source
                .recheck_channel_custody_peer(group, event, &peer)
                .await;
            replies.push(first);
            if first.is_none() && source.sessions.wait_for_peer_socket(&peer.public).await {
                replies.push(
                    source
                        .recheck_channel_custody_peer(group, event, &peer)
                        .await,
                );
            }
            let reports = source.channel_custody_observations(group, event);
            replies.last() == Some(&Some(true)) && reports.len() == 1 && !reports[0].tombstone
        })
        .await;
        let shared = tokio::time::timeout(Duration::from_secs(8), async {
            if matches!(query, Ok(true)) {
                // The receiver runs only the history loop. Request the new signed
                // observation after the source has replaced its tombstone.
                sibling.request_sibling_pull_for_test(&source.identity.public());
            }
            loop {
                let reports = source.channel_custody_observations(group, event);
                if reports.len() == 1
                    && !reports[0].tombstone
                    && sibling.channel_custody_observations(group, event) == reports
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await;
        Some((
            matches!(query, Ok(true)),
            shared.is_ok(),
            source.channel_custody_count(group, event).unwrap(),
            sibling.channel_custody_count(group, event).unwrap(),
        ))
    } else {
        None
    };
    source.runtime_work.close();
    sibling.runtime_work.close();
    tokio::join!(source_server.stop(), sibling_server.stop());
    source.runtime_work.drain().await;
    sibling.runtime_work.drain().await;
    assert!(
        history,
        "the existing authenticated History path must recover the exact plaintext"
    );
    assert!(
        !original_present,
        "History and read-only queries cannot replicate the original ciphertext"
    );
    assert!(
        !physically_enrolled,
        "a custody report cannot enroll the linked device as a physical member"
    );
    assert!(
        recovered.is_ok(),
        "a certified nonphysical sibling can report an honest absence: source_reports={} shared={} requested_absence={requested_absence} shared_count={shared_count:?}",
        reports.len(),
        reports == shared_reports,
    );
    assert_eq!(reports.len(), 1);
    assert_eq!(
        shared_reports, reports,
        "the exact signed negative report is shared through ordinary private documents"
    );
    assert_eq!(source.channel_custody_count(group, event).unwrap(), Some(0));
    assert_eq!(
        shared_count,
        Some(0),
        "verified account access, an exact own History row and only signed negatives establish zero without a physical grant"
    );
    assert!(
        reports[0].tombstone,
        "plaintext-only History must never become a positive original-custody claim"
    );
    assert_eq!(
        positive,
        Some((true, true, Some(0), None)),
        "stored originals must produce a shared positive report while the nonphysical count stays unknown, replies={replies:?}"
    );
}

#[tokio::test]
async fn unreadable_channel_custody_blob_is_repaired_without_version_churn() {
    use crate::discovery::Announce;
    use futures_util::FutureExt;
    let dir = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let other = Account::generate();
    let source = node(&dir.path().join("source"), &account);
    let holder = node(&dir.path().join("holder"), &other);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    source.roster.lock().unwrap().update(
        &Announce::new_with_account(&holder.identity, &other, "holder", address.port()),
        address.ip(),
        &source.user_id(),
    );
    // Only the holder's real inbound provider runs. In particular, no source
    // migrator or document worker can race this independent storage-fault proof.
    let serving = holder.clone();
    let server = tokio::spawn(async move {
        let mut connections = tokio::task::JoinSet::new();
        loop {
            tokio::select! {
                result = listener.accept() => {
                    let (stream, _) = result.unwrap();
                    let serving = serving.clone();
                    connections.spawn(Box::pin(async move {
                        if let Ok(channel) = serving.privacy_accept(stream).await {
                            serving.serve_connection(channel).await;
                        }
                    }));
                }
                _ = connections.join_next(), if !connections.is_empty() => {}
            }
        }
    });
    let observed = std::panic::AssertUnwindSafe(async {
        let channel = source
            .create_channel("custody blob repair", vec![holder.identity.public()])
            .await
            .unwrap();
        source
            .send_channel_message(channel, b"actual holder custody before blob repair")
            .await
            .unwrap();
        let event = source.channel_history(channel, 10).unwrap()[0].id;
        let peer = source.routing_peer(&holder.user_id()).unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(8), async {
            loop {
                source
                    .distribute_channel_confirming(
                        channel,
                        std::slice::from_ref(&peer.public),
                        Some(event),
                    )
                    .await;
                if holder.log.lock().unwrap().get(&event).unwrap().is_some()
                    && source.channel_custody_count(channel, event).unwrap() == Some(1)
                {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("normal exact fanout setup must finish before injecting blob loss");
        assert!(
            holder.log.lock().unwrap().get(&event).unwrap().is_some(),
            "the real holder must retain the exact original encrypted event"
        );
        // Only inbound serving runs in this fixture. Complete the ordinary
        // bounded projection owner before asserting received plaintext.
        crate::node::test_support::settle_group_metadata(&holder, channel);
        holder.process_channel(channel);
        assert!(
            holder
                .channel_history(channel, 10)
                .unwrap()
                .iter()
                .any(|row| row.id == event)
        );
        let reads = source.account_documents.lock().unwrap().body_read_count();
        assert_eq!(
            source.channel_custody_count(channel, event).unwrap(),
            Some(1)
        );
        assert_eq!(
            source.account_documents.lock().unwrap().body_read_count() - reads,
            1,
            "one custody decision must read each signed holder witness only once"
        );
        let key = AccountDocumentKey::ChannelCustody {
            channel: hex::encode(channel.as_bytes()),
            event: event.to_hex(),
            holder: holder.user_id(),
        };
        let before = source.account_document_meta(&key).unwrap();
        let payload = source
            .account_document(&key)
            .unwrap()
            .unwrap()
            .payload()
            .to_vec();
        {
            let mut documents = source.account_documents.lock().unwrap();
            documents.remove_blob_for_test(before.content_hash);
            *documents = AccountDocumentStore::open(
                &dir.path().join("source"),
                "pw",
                &account.public().ed25519_pub,
            )
            .unwrap();
        }
        assert_eq!(
            source.channel_custody_count(channel, event).unwrap(),
            None,
            "unreadable positive evidence is unknown, never zero confirmed copies"
        );
        assert_eq!(
            source.channel_custody_counts(channel, &[event]).unwrap(),
            vec![(None, None)]
        );
        let peer = source.routing_peer(&holder.user_id()).unwrap();
        source
            .recheck_channel_custody_peer(channel, event, &peer)
            .await;
        assert_eq!(
            source.account_document_meta(&key).unwrap(),
            before,
            "an identical authenticated holder report repairs the blob without signed version churn"
        );
        assert_eq!(
            source.account_document(&key).unwrap().unwrap().payload(),
            payload.as_slice()
        );
        assert_eq!(
            source.channel_custody_count(channel, event).unwrap(),
            Some(1)
        );
        // A relay fault cannot erase a verified member. Repeated IDs and
        // separate queries must each see current bytes and signed negatives.
        let relay = DeviceIdentity::generate().public();
        let relay_key = AccountDocumentKey::ChannelCustody {
            channel: hex::encode(channel.as_bytes()),
            event: event.to_hex(),
            holder: format!("relay:{}", relay.user_id()),
        };
        let publish = |held| {
            source
                .publish_channel_custody(channel, event, &relay, held, false, true)
                .unwrap();
        };
        publish(true);
        let relay_head = source.account_document_meta(&relay_key).unwrap();
        let counts = || {
            source
                .channel_custody_counts(channel, &[event, event])
                .unwrap()
        };
        assert_eq!(counts(), vec![(Some(1), Some(1)); 2]);
        source
            .account_documents
            .lock()
            .unwrap()
            .remove_blob_for_test(relay_head.content_hash);
        assert_eq!(counts(), vec![(Some(1), None); 2]);
        assert_eq!(
            source
                .channel_post_office_custody_count(channel, event)
                .unwrap(),
            None
        );
        publish(true);
        assert_eq!(
            source.account_document_meta(&relay_key).unwrap(),
            relay_head
        );
        assert_eq!(counts(), vec![(Some(1), Some(1)); 2]);
        publish(false);
        assert_eq!(counts(), vec![(Some(1), Some(0)); 2]);
        source.runtime_work.close();
        source.runtime_work.drain().await;
        *source.account_documents.lock().unwrap() = AccountDocumentStore::open(
            &dir.path().join("source"),
            "pw",
            &account.public().ed25519_pub,
        )
        .unwrap();
        assert_eq!(source.account_document_meta(&key).unwrap(), before);
        assert_eq!(
            source.account_document(&key).unwrap().unwrap().payload(),
            payload.as_slice(),
            "the repaired original witness must survive encrypted-store reopening"
        );
        assert_eq!(
            source.channel_custody_count(channel, event).unwrap(),
            Some(1)
        );
    })
    .catch_unwind()
    .await;
    for current in [&source, &holder] {
        current.runtime_work.close();
    }
    server.abort();
    let _ = server.await;
    for current in [&source, &holder] {
        current.runtime_work.drain().await;
    }
    if let Err(panic) = observed {
        std::panic::resume_unwind(panic);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn channel_custody_is_shared_with_certified_sibling_while_holder_is_offline() {
    channel_custody_sibling_scenario(true).await;
}

#[tokio::test]
async fn sibling_custody_report_queries_never_replicate_the_missing_original() {
    use crate::{
        channel::{ChannelMeta, new_channel_id},
        discovery::Announce,
        eventlog::{Event, EventKind},
        node::{account_devices::AccountDevice, session},
        transport::SecureChannel,
    };
    use tokio::net::TcpListener;
    let dir = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let source = node(&dir.path().join("source"), &account);
    let sibling = node(&dir.path().join("sibling"), &account);
    for (owner, peer) in [(&source, &sibling), (&sibling, &source)] {
        owner
            .account_devices
            .lock()
            .unwrap()
            .insert(AccountDevice {
                public: peer.identity.public(),
                certificate: account.certify(&peer.identity.public().ed25519_pub),
            })
            .unwrap();
    }
    let genesis = Event::new(
        &source.identity,
        new_channel_id(),
        1,
        vec![],
        1,
        1,
        EventKind::MembershipChange,
        ChannelMeta {
            name: "Read-only custody report".into(),
            members: vec![source.identity.public(), sibling.identity.public()],
            epoch: 0,
            owner: source.user_id(),
        }
        .encode(),
    );
    let group = genesis.conversation_id;
    for current in [&source, &sibling] {
        current
            .log
            .lock()
            .unwrap()
            .append_durable(genesis.clone())
            .unwrap();
        current.process_channel(group);
    }
    source
        .send_channel_message(group, b"original absent at query recipient")
        .await
        .unwrap();
    let event = source.channel_history(group, 10).unwrap()[0].id;
    // Reserve both endpoints together so each independent query has a fresh
    // real route; a responder close cannot race pooled-channel reuse.
    let listeners = [
        TcpListener::bind("127.0.0.1:0").await.unwrap(),
        TcpListener::bind("127.0.0.1:0").await.unwrap(),
    ];
    for (index, listener) in listeners.into_iter().enumerate() {
        if index == 1 {
            // Store the actual signed causal events durably before the positive query.
            let events: Vec<_> = source
                .log
                .lock()
                .unwrap()
                .events(&group)
                .unwrap()
                .into_iter()
                .collect();
            for event in events {
                sibling.log.lock().unwrap().append_durable(event).unwrap();
            }
            sibling.process_channel(group);
        }
        let address = listener.local_addr().unwrap();
        source.roster.lock().unwrap().update(
            &Announce::new_with_account(&sibling.identity, &account, "report peer", address.port()),
            address.ip(),
            &source.user_id(),
        );
        let peer = source.routing_peer(&sibling.user_id()).unwrap();
        let served = sibling.clone();
        let responder = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut channel = SecureChannel::accept(stream, &served.identity)
                .await
                .unwrap();
            let bytes = channel.recv().await.unwrap();
            assert_eq!(
                session::durable_have_query_for_test(&bytes),
                Some((group, event)),
                "report repair must send only the exact-event query, never a sync request or event payload"
            );
            let store = served.sync_store(channel.peer_identity());
            assert!(
                matches!(session::serve_wire_bytes(&mut channel, &store, &bytes).await.unwrap(), session::Served::Handled(id) if id == group)
            );
        });
        assert_eq!(
            source
                .recheck_channel_custody_peer(group, event, &peer)
                .await,
            Some(index == 1),
            "both absence and presence must come from an authenticated reply"
        );
        responder.await.unwrap();
        assert_eq!(
            sibling.log.lock().unwrap().get(&event).unwrap().is_some(),
            index == 1,
            "a read-only query cannot replicate an absent original"
        );
        let observations = source.channel_custody_observations(group, event);
        assert_eq!(observations.len(), 1);
        assert_eq!(
            observations[0].tombstone,
            index == 0,
            "the published report must match the actual durable storage at query time"
        );
        assert_eq!(
            source.channel_custody_count(group, event).unwrap(),
            Some(0),
            "authenticated own-sibling custody never becomes an external replica"
        );
    }
}

async fn pull_custody_page_observed(
    node: &std::sync::Arc<Node>,
    peer: &crate::discovery::roster::PeerRecord,
    cursor: &mut sync::DocumentSyncCursor,
    mut local_busy: impl FnMut(usize),
) {
    let started = std::time::Instant::now();
    let mut attempts = 0;
    let mut busy = 0;
    let result = tokio::time::timeout(std::time::Duration::from_secs(30), async {
        loop {
            if let Some(retry_at) = cursor.retry_at {
                tokio::time::sleep_until(retry_at.into()).await;
            }
            attempts += 1;
            match node.pull_account_documents_page(peer, cursor).await {
                Ok(()) if !cursor.admission_deferred() => return,
                Ok(()) => {}
                Err(error) => {
                    assert!(
                        super::super::account_sync::local_sync_capacity_busy(&error),
                        "custody page protocol exchange failed: {error}"
                    );
                    busy += 1;
                    local_busy(busy);
                }
            }
            assert!(cursor.admission_deferred());
            assert!(cursor.retry_at.is_some());
        }
    })
    .await;
    eprintln!(
        "functional custody page attempts={attempts} local_busy={busy} elapsed_ms={} completed={}",
        started.elapsed().as_millis(),
        result.is_ok()
    );
    result.expect("functional custody page must complete within thirty seconds");
}
async fn pull_custody_page(
    node: &std::sync::Arc<Node>,
    peer: &crate::discovery::roster::PeerRecord,
    cursor: &mut sync::DocumentSyncCursor,
) {
    pull_custody_page_observed(node, peer, cursor, |_| {}).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn channel_custody_never_counts_sender_sibling_as_other_member() {
    channel_custody_sibling_scenario(false).await;
}

// Post-create custody observes exact authenticated peer capabilities.
fn custody_linked_capabilities_ready(source: &Node, sibling: &Node) -> bool {
    [(source, sibling), (sibling, source)]
        .into_iter()
        .all(|(node, peer)| {
            node.account_group_versions
                .lock()
                .unwrap()
                .get(&peer.user_id())
                .is_some_and(|support| support.public == peer.identity.public())
        })
}
// Kept only as the negative control for the old aggregate prerequisite.
// Production aggregate progress includes unrelated independent document lanes.
fn custody_linked_routes_ready(source: &Node, sibling: &Node) -> bool {
    custody_linked_capabilities_ready(source, sibling)
        && [(source, sibling), (sibling, source)]
            .into_iter()
            .all(|(node, peer)| {
                node.device_sync_status().into_iter().any(|status| {
                    status.device_id == peer.user_id()
                        && status.document_phase == crate::node::SyncPhase::UpToDate
                        && status.document_error.is_none()
                        && !status.document_requires_upgrade
                })
            })
}

fn custody_channel_keys(
    source: &Node,
    channel: crate::eventlog::ConversationId,
) -> [AccountDocumentKey; 2] {
    let channel = hex::encode(channel.as_bytes());
    [
        AccountDocumentKey::GroupInventory {
            channel: channel.clone(),
            source_device: source.user_id(),
        },
        AccountDocumentKey::GroupControl {
            channel,
            source_device: source.user_id(),
        },
    ]
}

// Preserve an existing independent-lane hold while preventing this fresh
// source custody observation from reaching the sibling before the offline cut.
struct CustodyTransferHold<'a> {
    source: &'a Node,
    previous: Option<std::sync::Arc<crate::node::account_session::AccountSessionTestHook>>,
    release: std::sync::Arc<tokio::sync::Semaphore>,
    entered: Option<tokio::sync::oneshot::Receiver<()>>,
}

impl<'a> CustodyTransferHold<'a> {
    fn new(source: &'a Node, sibling: &Node) -> Self {
        let previous = source.account_session_test_hook.lock().unwrap().clone();
        let release = std::sync::Arc::new(tokio::sync::Semaphore::new(0));
        let (arrived, entered) = tokio::sync::oneshot::channel();
        let arrived = std::sync::Arc::new(std::sync::Mutex::new(Some(arrived)));
        let peer = sibling.identity.public();
        *source.account_session_test_hook.lock().unwrap() = Some(std::sync::Arc::new({
            let release = release.clone();
            let previous = previous.clone();
            move |observed, frame| {
                let release = release.clone();
                let arrived = arrived.clone();
                let previous = previous.clone();
                let peer = peer.clone();
                Box::pin(async move {
                    if observed == peer
                        && matches!(&frame, crate::node::account_sync_wire::AccountHistoryFrame::DocumentsRequest { body }
                            if wire::DocumentRequest::decode(body).is_some_and(|request| request.domain == AccountDocumentDomain::ChannelCustody))
                    {
                        if let Some(arrived) = arrived.lock().unwrap().take() {
                            let _ = arrived.send(());
                        }
                        let _ = release.acquire().await;
                    }
                    if let Some(previous) = previous {
                        previous(observed, frame).await;
                    }
                })
            }
        }));
        Self {
            source,
            previous,
            release,
            entered: Some(entered),
        }
    }

    async fn wait_entered(&mut self, deadline: tokio::time::Instant) {
        tokio::time::timeout_at(deadline, self.entered.take().unwrap())
            .await
            .expect("a real authenticated custody request must reach the offline-cut hold")
            .expect("the custody provider must remain alive until the offline cut");
    }
}

impl Drop for CustodyTransferHold<'_> {
    fn drop(&mut self) {
        *self.source.account_session_test_hook.lock().unwrap() = self.previous.take();
        self.release.close();
    }
}

// A successful public send does not lease a ready history projection. Observe
// its exact outgoing body without resending or changing the caller's deadline.
async fn wait_custody_source_event(
    source: &Node,
    channel: crate::eventlog::ConversationId,
    text: &[u8],
    deadline: tokio::time::Instant,
) -> Result<crate::eventlog::EventId, tokio::time::error::Elapsed> {
    tokio::time::timeout_at(deadline, async {
        loop {
            if let Some(history) = ready_history(source.channel_history(channel, 10))
                && let Some(row) = history
                    .into_iter()
                    .find(|row| row.from_me && row.text.as_slice() == text)
            {
                break row.id;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
}

#[tokio::test(start_paused = true)]
async fn custody_source_history_observation_keeps_identity_and_original_deadline() {
    use std::time::Duration;
    let directory = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let source = node(directory.path(), &account);
    let channel = source
        .create_channel("source observation", vec![])
        .await
        .unwrap();
    let text = b"the exact outgoing custody message";
    source.send_channel_message(channel, text).await.unwrap();
    // No autonomous hosts run in this controlled source fixture.
    let event = source.channel_history(channel, 10).unwrap()[0].id;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(8);
    let missing = tokio::time::timeout(
        Duration::from_secs(9),
        wait_custody_source_event(&source, channel, b"another message", deadline),
    )
    .await;
    let missing_finished_at = tokio::time::Instant::now();
    let observed = wait_custody_source_event(
        &source,
        channel,
        text,
        tokio::time::Instant::now() + Duration::from_secs(8),
    )
    .await;
    source.runtime_work.close();
    source.runtime_work.drain().await;
    assert!(
        matches!(missing, Ok(Err(_))),
        "an unrelated ready row cannot satisfy source readiness"
    );
    assert_eq!(
        missing_finished_at, deadline,
        "missing identity retains its original absolute deadline"
    );
    assert_eq!(observed.unwrap(), event);
}

// Observes the real owner's durable confirmation without driving network work.
// Register before the read: a publication between the read and await must wake us.
async fn observe_custody_source<T>(source: &Node, mut read: impl FnMut() -> Option<T>) -> T {
    loop {
        let changed = source.delivery_status_notify.notified();
        tokio::pin!(changed);
        changed.as_mut().enable();
        if let Some(value) = read() {
            return value;
        }
        changed.await;
    }
}

async fn wait_custody_source_count(
    source: &Node,
    channel: crate::eventlog::ConversationId,
    event: crate::eventlog::EventId,
    expected: usize,
    deadline: tokio::time::Instant,
) -> Result<(), tokio::time::error::Elapsed> {
    let confirmed = observe_custody_source(source, || {
        let observed = source.channel_custody_count(channel, event).unwrap();
        if observed == Some(expected) {
            return Some(());
        }
        assert!(
            observed.is_none_or(|count| count < expected),
            "custody source setup exceeded its exact expected count"
        );
        None
    });
    tokio::time::timeout_at(deadline, confirmed).await
}

// Prepare only this channel over authenticated requests before autonomous work.
// Optional-scope quiescence and Wake revisions are separate protocol contracts.
async fn prepare_custody_channel(
    source: &std::sync::Arc<Node>,
    sibling: &std::sync::Arc<Node>,
    channel: crate::eventlog::ConversationId,
    initial_holder: Option<&std::sync::Arc<Node>>,
) {
    use crate::{discovery::roster::PeerRecord, node::test_support::IndependentPeerRuntime};
    use futures_util::FutureExt;
    use tokio::net::TcpListener;
    let required = [
        group_inventory_source_document(source, channel)
            .meta
            .clone(),
        group_control_source_document(source, channel).meta.clone(),
    ];
    let mut hosts = Vec::new();
    let mut peers = Vec::new();
    for node in [source, sibling] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        peers.push(PeerRecord {
            public: node.identity.public(),
            addr: listener.local_addr().unwrap(),
            name: "custody preparation".into(),
            account_id: Some(node.account.account_id()),
            last_seen: std::time::Instant::now(),
            post_office: false,
            routes: Vec::new(),
        });
        let mut host = IndependentPeerRuntime::start_multithreaded_with(
            node.clone(),
            listener,
            |node, listener| node.run_inbound_connections_for_test(listener),
        )
        .await;
        host.launch();
        hosts.push(host);
    }
    let outcome = std::panic::AssertUnwindSafe(async {
        tokio::time::timeout(std::time::Duration::from_secs(30), async {
            for (node, peer) in [(source, &peers[1]), (sibling, &peers[0])] {
                for domain in [
                    AccountDocumentDomain::GroupInventory,
                    AccountDocumentDomain::GroupControl,
                ] {
                    let mut cursor = sync::DocumentSyncCursor::for_domain(domain);
                    pull_custody_page(node, peer, &mut cursor).await;
                    assert!(!cursor.requires_upgrade && cursor.error.is_none());
                }
            }
            assert!(custody_linked_capabilities_ready(source, sibling));
            for head in &required {
                let document = sibling
                    .account_document(&head.key)
                    .unwrap()
                    .expect("real preparation must import the signed channel document");
                assert!(
                    !document.meta.tombstone
                        && document.meta.valid(&source.account.public().ed25519_pub)
                        && document.meta.writer_device == head.writer_device
                        && document.meta.order() >= head.order()
                );
            }
            if let Some(holder) = initial_holder {
                // These inbound-only hosts have no recovery worker. Pull
                // genesis over the real session and finish local reception
                // before starting History. No message or custody row exists.
                let members = source.channel_members(channel);
                assert!(members.contains(&holder.identity.public()));
                for member in [sibling, holder] {
                    let public = source.identity.public();
                    let mut conn = member.privacy_dial(peers[0].addr, &public).await.unwrap();
                    let store = member.sync_store(&public);
                    Box::pin(crate::node::session::request_round(
                        &mut conn, &store, channel,
                    ))
                    .await
                    .unwrap();
                    member.await_channel_metadata(channel).await.unwrap();
                    member
                        .process_channel_reception_inner(channel, "live")
                        .unwrap();
                    assert_eq!(member.channel_members(channel), members);
                }
            }
        })
        .await
        .expect("the exact channel protocol preparation must complete within thirty seconds");
    })
    .catch_unwind()
    .await;
    // Pause joins inbound work without closing the node's later runtime owner.
    for host in hosts {
        host.pause().await;
    }
    if let Err(panic) = outcome {
        std::panic::resume_unwind(panic);
    }
}

#[tokio::test]
async fn channel_custody_converges_while_directory_is_held() {
    use crate::{
        discovery::Announce,
        node::{account_devices::AccountDevice, account_sync_wire::AccountHistoryFrame},
    };
    use futures_util::FutureExt;
    use std::{
        net::IpAddr,
        sync::{Arc, Mutex},
        time::Duration,
    };
    use tokio::{
        net::TcpListener,
        sync::{Semaphore, oneshot},
    };
    struct ReleaseOnDrop(Arc<Semaphore>);
    impl Drop for ReleaseOnDrop {
        fn drop(&mut self) {
            self.0.close();
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let other = Account::generate();
    let source = node(&dir.path().join("source"), &account);
    let sibling = node(&dir.path().join("sibling"), &account);
    let external = node(&dir.path().join("external"), &other);
    for (owner, peer) in [(&source, &sibling), (&sibling, &source)] {
        owner
            .account_devices
            .lock()
            .unwrap()
            .insert(AccountDevice {
                public: peer.identity.public(),
                certificate: account.certify(&peer.identity.public().ed25519_pub),
            })
            .unwrap();
    }
    // Publish the actual channel before any remote directory turn. Its first
    // inventory page can finish while the following hostname page stays held.
    let channel = source
        .create_channel(
            "independent directory",
            vec![sibling.identity.public(), external.identity.public()],
        )
        .await
        .unwrap();
    prepare_custody_channel(&source, &sibling, channel, None).await;
    let release = Arc::new(Semaphore::new(0));
    let _release_on_drop = ReleaseOnDrop(release.clone());
    let (arrived, held) = oneshot::channel();
    let arrived = Arc::new(Mutex::new(Some(arrived)));
    let active = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let exact_sibling = sibling.identity.public();
    *source.account_session_test_hook.lock().unwrap() = Some(Arc::new({
        let release = release.clone();
        let active = active.clone();
        move |peer, frame| {
            let release = release.clone();
            let arrived = arrived.clone();
            let active = active.clone();
            let exact_sibling = exact_sibling.clone();
            Box::pin(async move {
                if peer == exact_sibling
                    && matches!(frame, AccountHistoryFrame::DocumentsRequest { ref body } if wire::DocumentRequest::decode(body).is_some_and(|request| request.domain == AccountDocumentDomain::DeviceHostname))
                {
                    struct Active(std::sync::Arc<std::sync::atomic::AtomicUsize>);
                    impl Drop for Active {
                        fn drop(&mut self) {
                            self.0.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
                        }
                    }
                    active.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    let _active = Active(active);
                    if let Some(signal) = arrived.lock().unwrap().take() {
                        let _ = signal.send(());
                    }
                    let _ = release.acquire().await;
                }
            })
        }
    }));
    let mut hosts = Vec::new();
    let mut announcements = Vec::new();
    for (current, owner) in [
        (&source, &account),
        (&sibling, &account),
        (&external, &other),
    ] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        announcements.push(Announce::new_with_account(
            &current.identity,
            owner,
            "custody setup",
            listener.local_addr().unwrap().port(),
        ));
        hosts.push(Some(
            crate::node::test_support::IndependentPeerRuntime::start_multithreaded(
                current.clone(),
                listener,
            )
            .await,
        ));
    }
    let page_trace = Arc::new(Mutex::new(std::collections::VecDeque::new()));
    *sibling.account_client_test_hook.lock().unwrap() = Some(Arc::new({
        let trace = page_trace.clone();
        let expected = source.identity.public();
        let started = std::time::Instant::now();
        move |peer, phase| {
            if peer == expected
                && phase.starts_with("page_end ")
                && (phase.contains("scope=Directory") || phase.contains("scope=Optional"))
            {
                let mut pages = trace.lock().unwrap();
                if pages.len() == 24 {
                    pages.pop_front();
                }
                pages.push_back((started.elapsed().as_millis(), phase));
            }
        }
    }));
    // Install both holds before the first route is visible. Optional can
    // finish its startup comparison while Directory is parked and before
    // publication. The first real custody request must wait for the cut.
    let mut custody_hold = CustodyTransferHold::new(&source, &sibling);
    // Hold every hostname request before protocol admission. Arming after
    // launch lets an earlier request pass the hook, then read the new hostname
    // while a later request is held. Channel preparation above pulls only the
    // inventory/control domains and has joined its providers before this point.
    for host in hosts.iter_mut().flatten() {
        host.launch();
    }
    let result = std::panic::AssertUnwindSafe(async {
        // Admit the sibling's pull before competing cold dials. A close
        // before the authenticated hook can arm the hostname cooldown.
        let [source_route, sibling_route, external_route] = announcements.as_slice() else {
            unreachable!("one route for each participant")
        };
        let announce = |observer: &Node, route: &Announce| {
            observer.roster.lock().unwrap().update(
                route,
                IpAddr::from([127, 0, 0, 1]),
                &observer.user_id(),
            );
        };
        announce(&sibling, source_route);
        tokio::time::timeout(Duration::from_secs(30), held).await.expect("the initial authenticated hostname request must enter the directory hold before publication").unwrap();
        // Restore the full test topology except the sibling-to-holder edge.
        announce(&source, sibling_route);
        announce(&source, external_route);
        announce(&external, source_route);
        announce(&external, sibling_route);
        source.distribute_channel(channel, &[external.identity.public()]).await;
        let keys = custody_channel_keys(&source, channel);
        source.set_device_hostname(Some("held-directory-update")).unwrap();
        assert!(active.load(std::sync::atomic::Ordering::SeqCst) > 0, "the actual authenticated directory handler must still be held");
        assert!(!custody_linked_routes_ready(&source, &sibling), "the old aggregate predicate still includes the held unrelated directory lane");
        assert!(!release.is_closed());
        assert_ne!(sibling.device_hostnames().unwrap().get(&source.user_id()).map(String::as_str), Some("held-directory-update"), "the real directory update must remain unimported before measured work");
        // Advance actual descriptive inventory after the Directory lane is
        // parked on hostname. This later display publication must not move the
        // already authenticated channel-bootstrap barrier.
        let before_display = source.account_document_meta(&keys[0]).unwrap();
        source.set_profile_display_name("post-hold inventory display").unwrap();
        source.publish_group_inventory_for(channel);
        // The publisher may defer to bounded source/directory preparation. Its
        // void return is not a durable-publication receipt. Observe the actual
        // signed display update without driving another publication turn.
        let later_inventory = tokio::time::timeout(Duration::from_secs(30), async {
            loop {
                if source.account_document_meta(&keys[0]).is_some_and(|meta| meta.order() > before_display.order()) {
                    let document = source.account_document(&keys[0]).unwrap().expect("the locally published inventory body must be durable");
                    let meta = &document.meta;
                    assert!(!meta.tombstone && meta.valid(&account.public().ed25519_pub) && meta.writer_device == source.user_id(), "the later inventory must retain its exact authenticated source");
                    let reference: GroupInventoryReference = serde_json::from_slice(document.payload()).unwrap();
                    if meta.order() > before_display.order()
                        && reference.members.iter().any(|member| member.public == source.identity.public() && member.name.as_deref() == Some("post-hold inventory display"))
                    {
                        break meta.clone();
                    }
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }).await.expect("the owning publisher must advance the real signed display inventory after the hold");
        assert!(later_inventory.order() > before_display.order(), "the owning publisher must advance the real signed inventory after the hold");
        assert!(sibling.account_document_meta(&keys[0]).unwrap().order() < later_inventory.order(), "the held Directory lane must retain its already imported bootstrap inventory");
        assert!(custody_linked_capabilities_ready(&source, &sibling));
        assert!(active.load(std::sync::atomic::Ordering::SeqCst) > 0);
        assert!(sibling.routing_peer(&external.user_id()).is_none(), "the sibling must have no route for an independent external-holder query");
        let text = b"independent custody progress";
        source.send_channel_message(channel, text).await.unwrap();
        assert!(sibling.routing_peer(&external.user_id()).is_none(), "public send must not teach the sibling an external-holder route");
        let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
        let event = wait_custody_source_event(&source, channel, text, deadline).await.expect("the exact outgoing source event must become readable within the shared custody setup deadline");
        wait_custody_source_count(&source, channel, event, 1, deadline).await.expect("the real external holder must confirm while the independent directory remains held");
        assert_eq!(source.channel_custody_count(channel, event).unwrap(), Some(1));
        // Durable ciphertext custody precedes the independent plaintext
        // projection. Observe its actual owner within the same functional
        // budget while the unrelated Directory handler remains held.
        let external_history = tokio::time::timeout_at(deadline, async {
            loop {
                if let Some(history) = ready_history(external.channel_history(channel, 10))
                    && history.iter().any(|row| row.id == event) {
                    break history;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }).await.expect("the exact external plaintext must project while the independent directory remains held");
        assert!(active.load(std::sync::atomic::Ordering::SeqCst) > 0);
        assert!(!release.is_closed());
        assert!(external_history.iter().any(|row| row.id == event));
        let external_head = source.channel_custody_observations(channel, event).into_iter().find(|meta| {
            meta.writer_device == source.user_id()
                && matches!(&meta.key, AccountDocumentKey::ChannelCustody { holder, .. } if *holder == external.user_id())
                && !meta.tombstone
        }).expect("the source must publish its actual authenticated external-holder observation");
        assert!(external_head.valid(&account.public().ed25519_pub));
        custody_hold.wait_entered(deadline).await;
        assert!(sibling.account_document_meta(&external_head.key).is_none(), "the new source observation must remain unimported while the holder is online");
        // Preserve the original offline-holder proof and prevent a competing
        // sibling-authored observation from replacing the source's signed row.
        hosts[2].take().unwrap().stop().await;
        source.roster.lock().unwrap().forget(&external.identity.public());
        sibling.roster.lock().unwrap().forget(&external.identity.public());
        assert!(sibling.routing_peer(&external.user_id()).is_none());
        assert!(sibling.account_document_meta(&external_head.key).is_none(), "the source observation must still be absent at the actual offline cut");
        drop(custody_hold);
        tokio::time::timeout(Duration::from_secs(8), async {
            while !ready_history(sibling.channel_history(channel, 10))
                .is_some_and(|history| history.iter().any(|row| row.id == event && row.from_me)) {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }).await.expect("the exact outgoing event must reach sibling history while directory is held");
        tokio::time::timeout(Duration::from_secs(8), async {
            loop {
                let imported_source_observation = sibling.account_document(&external_head.key).ok().flatten().is_some_and(|document| {
                    let meta = &document.meta;
                    !meta.tombstone && meta.writer_device == source.user_id()
                        && meta.valid(&account.public().ed25519_pub) && meta.order() >= external_head.order()
                });
                if sibling.channel_custody_count(channel, event).unwrap() == Some(1) && imported_source_observation { break; }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }).await.expect("actual newly published source-authenticated external custody must converge while directory is held");
        assert!(external_history.iter().any(|row| row.id == event), "the external member must retain the exact fresh event");
        assert!(!sibling.channel_custody_observations(channel, event).is_empty(), "fresh external custody must arrive as an actual account-private document");
        assert!(!release.is_closed());
        assert!(active.load(std::sync::atomic::Ordering::SeqCst) > 0, "the authenticated directory handler must remain held through fresh custody convergence");
        assert_ne!(sibling.device_hostnames().unwrap().get(&source.user_id()).map(String::as_str), Some("held-directory-update"), "fresh custody must not depend on importing the held directory update");
    }).catch_unwind().await;
    release.close();
    *source.account_session_test_hook.lock().unwrap() = None;
    for host in hosts.into_iter().flatten() {
        host.stop().await;
    }
    *sibling.account_client_test_hook.lock().unwrap() = None;
    if result.is_err() {
        eprintln!(
            "custody sibling page outcomes: {:?}",
            page_trace.lock().unwrap()
        );
    }
    if let Err(panic) = result {
        std::panic::resume_unwind(panic);
    }
}

async fn channel_custody_sibling_scenario(external_online: bool) {
    use crate::{
        discovery::Announce,
        node::{account_devices::AccountDevice, test_support::IndependentPeerRuntime},
    };
    use futures_util::FutureExt;
    use std::{net::IpAddr, time::Duration};
    use tokio::net::TcpListener;
    // Match the history worker's optional scope: disabling History must not
    // redirect this custody check into mandatory inventory/control exchanges.
    let custody_cursor = || {
        let mut cursor = sync::DocumentSyncCursor::optional();
        cursor.domain = AccountDocumentDomain::ChannelCustody as usize;
        cursor
    };
    let dir = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let other = Account::generate();
    let a = node(&dir.path().join("a"), &account);
    let mut sibling = node(&dir.path().join("sibling"), &account);
    let bob = node(&dir.path().join("bob"), &other);
    for (left, right) in [(&a, &sibling), (&sibling, &a)] {
        left.account_devices
            .lock()
            .unwrap()
            .insert(AccountDevice {
                public: right.identity.public(),
                certificate: account.certify(&right.identity.public().ed25519_pub),
            })
            .unwrap();
    }
    let channel = a
        .create_channel(
            "custody fixture",
            vec![sibling.identity.public(), bob.identity.public()],
        )
        .await
        .unwrap();
    let setup_deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    prepare_custody_channel(&a, &sibling, channel, Some(&bob)).await;
    let mut servers = Vec::new();
    let mut offline_wake = None;
    for (current, owner) in [(&a, &account), (&sibling, &account), (&bob, &other)] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        for observer in [&a, &sibling, &bob] {
            if observer.user_id() != current.user_id()
                && !(external_online
                    && current.user_id() == bob.user_id()
                    && observer.user_id() == sibling.user_id())
            {
                observer.roster.lock().unwrap().update(
                    &Announce::new_with_account(
                        &current.identity,
                        owner,
                        "fixture",
                        address.port(),
                    ),
                    IpAddr::from([127, 0, 0, 1]),
                    &observer.user_id(),
                );
            }
        }
        let server = if !external_online && std::sync::Arc::ptr_eq(current, &a) {
            // A cold Wake can fail during the initial fanout and leave the
            // route cooling down across the first signed custody report.
            let (start, gate) = tokio::sync::oneshot::channel();
            offline_wake = Some(start);
            IndependentPeerRuntime::start_multithreaded_with(
                current.clone(),
                listener,
                move |node, listener| node.run_accept_loop_with_wake_gate(listener, gate),
            )
            .await
        } else {
            IndependentPeerRuntime::start_multithreaded(current.clone(), listener).await
        };
        servers.push(Some(server));
    }
    // Bounded metadata-only diagnostics for this one source/sibling route.
    let custody_trace =
        std::sync::Arc::new(std::sync::Mutex::new(std::collections::VecDeque::new()));
    let custody_trace_started = std::time::Instant::now();
    let custody_important =
        std::sync::Arc::new(std::sync::Mutex::new(std::collections::VecDeque::new()));
    let custody_trace_omitted = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let first_source_wake = std::sync::Arc::new(std::sync::OnceLock::new());
    let first_sibling_history = std::sync::Arc::new(std::sync::OnceLock::new());
    let (setup, mut startup) = tokio::sync::watch::channel(SiblingStartup::default());
    for (label, current, peer, direction) in [
        ("source", &a, sibling.identity.public(), Some(0)),
        ("sibling", &sibling, a.identity.public(), Some(1)),
        ("holder", &bob, a.identity.public(), None),
    ] {
        let setup = direction
            .filter(|_| !external_online)
            .map(|i| (setup.clone(), i));
        let trace = custody_trace.clone();
        let omitted = custody_trace_omitted.clone();
        let important = custody_important.clone();
        let first_wake = first_source_wake.clone();
        let first_history = first_sibling_history.clone();
        *current.account_client_test_hook.lock().unwrap() =
            Some(std::sync::Arc::new(move |observed, phase| {
                if observed == peer
                    && phase.starts_with("page_end ")
                    && let Some((setup, direction)) = &setup
                    && !setup.is_closed()
                {
                    setup.send_if_modified(|state| state.observe(*direction, &phase));
                }
                if label == "source" && observed == peer && phase.starts_with("wake_send_begin ") {
                    let _ = first_wake.set(phase.clone());
                }
                if label == "sibling" && observed == peer && phase.starts_with("history_begin ") {
                    let _ = first_history.set(());
                }
                if !phase.starts_with("custody_probe_")
                    && !phase.starts_with("history_wire_failed")
                    && (observed != peer
                        || !(phase.starts_with("page_")
                            || phase.starts_with("negotiation_")
                            || phase.starts_with("session_")
                            || phase.starts_with("dial_authentication_")
                            || phase.starts_with("dial_outbound_")
                            || phase.starts_with("wake_")
                            || phase.starts_with("fixture_")
                            || phase.starts_with("history_")
                            || phase.starts_with("favorite_")))
                {
                    return;
                }
                let entry = (
                    custody_trace_started.elapsed().as_millis(),
                    label,
                    tokio::task::try_id(),
                    phase,
                );
                if entry.3.starts_with("fixture_")
                    || entry.3.starts_with("custody_probe_")
                    || (entry.3.contains("outcome=") && !entry.3.contains("outcome=ok"))
                {
                    let mut important = important.lock().unwrap();
                    if important.len() == 32 {
                        important.pop_front();
                    }
                    important.push_back(entry.clone());
                }
                let mut trace = trace.lock().unwrap();
                if trace.len() == 128 {
                    trace.pop_front();
                    omitted.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                }
                trace.push_back(entry);
            }));
    }
    let mut runtime_work = vec![
        a.runtime_work.clone(),
        sibling.runtime_work.clone(),
        bob.runtime_work.clone(),
    ];
    let outcome = std::panic::AssertUnwindSafe(Box::pin(async {
    if !external_online {
        // Complete the offline cut before either linked host starts dialing.
        // Neither observer should spend its cold pass on a retired listener.
        servers[2].take().unwrap().pause().await;
        for observer in [&a, &sibling] {
            observer.roster.lock().unwrap().forget(&bob.identity.public());
            assert!(observer.routing_peer(&bob.user_id()).is_none());
        }
    }
    // The first source Wake depends on the sibling's History row. If the cold
    // pull reads an empty source and live fanout misses, neither can progress.
    let start_history = (!external_online).then(|| {
        let (start, gate) = tokio::sync::oneshot::channel();
        *sibling.account_history_start_gate.lock().unwrap() = Some((a.identity.public(), gate));
        start
    });
    for server in servers.iter_mut().flatten() { server.launch(); }
    drop(setup);
    if !external_online {
        // Initial mandatory pulls and the first fanout compete for the same
        // sockets. Observe both directions before the message exists, without
        // waiting for Optional or releasing the source's Wake publisher.
        drop(
            tokio::time::timeout_at(setup_deadline, startup.wait_for(SiblingStartup::documents_ready))
                .await
                .expect("both siblings must finish Control and Directory within channel setup")
                .expect("both sibling observers must survive setup"),
        );
    }
    drop(startup);
    a.trace_account_client(&sibling.identity.public(), || {
        "fixture_channel_setup_complete".into()
    });
    let mut custody_hold = external_online.then(|| {
        assert!(
            sibling.routing_peer(&bob.user_id()).is_none(),
            "the sibling must have no independent holder route, including cached routes"
        );
        CustodyTransferHold::new(&a, &sibling)
    });
    let mut required_source_observation = None;
    a.trace_account_client(&sibling.identity.public(), || "fixture_before_send".into());
    let text = b"synthetic custody fixture";
    a.send_channel_message(channel, text)
        .await
        .unwrap();
    a.trace_account_client(&sibling.identity.public(), || "fixture_after_send".into());
    let source_deadline = tokio::time::Instant::now()
        + Duration::from_secs(if external_online { 30 } else { 8 });
    let event = wait_custody_source_event(&a, channel, text, source_deadline)
        .await.expect("the exact outgoing source event must become readable within the existing preparation or delivery budget");
    if let Some(start) = start_history {
        assert!(
            first_sibling_history.get().is_none(),
            "the sibling's first History request must see the committed outgoing event"
        );
        start.send(()).expect("the sibling's History worker must remain live");
    }
    if external_online {
        // Sender acceptance is not receiver projection completion. Its actual
        // independent host owns reception; share the existing cold setup bound
        // with the exact durable-have observation before withdrawing the holder.
        let deadline = source_deadline;
        tokio::time::timeout_at(deadline, async {
            loop {
                match bob.channel_history(channel, 10) {
                    Ok(rows) if rows.iter().any(|row| row.id == event) => break,
                    Ok(_) | Err(NodeError::Log(crate::eventlog::LogError::StaleCursor)) => {}
                    Err(error) => panic!("holder history preparation failed: {error}"),
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the live holder must project the exact sent event before going offline");
        // A successful send does not promise a completed durable-have probe.
        // Establish the exact receipt while its real holder is still online;
        // the independent post-stop eight-second observations start afterward.
        let confirmed = wait_custody_source_count(&a, channel, event, 1, deadline).await;
        if confirmed.is_err() {
            eprintln!(
                "online holder custody setup count={:?} workers_finished={:?} omitted={} phases={:?}",
                a.channel_custody_count(channel, event).unwrap(),
                servers
                    .iter()
                    .map(|server| server.as_ref().map(|_| "owned independent host"))
                    .collect::<Vec<_>>(),
                custody_trace_omitted.load(std::sync::atomic::Ordering::Relaxed),
                custody_trace.lock().unwrap()
            );
        }
        confirmed.expect(
            "the online external holder must confirm this exact message before going offline",
        );
        assert_eq!(a.channel_custody_count(channel, event).unwrap(), Some(1));
        let key = AccountDocumentKey::ChannelCustody {
            channel: hex::encode(channel.as_bytes()),
            event: event.to_hex(),
            holder: bob.user_id(),
        };
        let head = a.account_document_meta(&key).unwrap();
        assert!(
            !head.tombstone
                && head.writer_device == a.user_id()
                && head.valid(&account.public().ed25519_pub)
        );
        custody_hold.as_mut().unwrap().wait_entered(deadline).await;
        assert!(
            sibling.account_document_meta(&key).is_none(),
            "the exact source observation must remain unimported while the holder is online"
        );
        assert!(sibling.routing_peer(&bob.user_id()).is_none());
        let server = servers[2].take().unwrap();
        server.pause().await;
        a.roster.lock().unwrap().forget(&bob.identity.public());
        sibling
            .roster
            .lock()
            .unwrap()
            .forget(&bob.identity.public());
        assert!(sibling.routing_peer(&bob.user_id()).is_none());
        assert!(
            sibling.account_document_meta(&key).is_none(),
            "the source observation must still be absent at the actual offline cut"
        );
        required_source_observation = Some(head);
        drop(custody_hold.take());
    }
    a.trace_account_client(&sibling.identity.public(), || {
        "fixture_holder_offline".into()
    });
    // The already-offline branch shares its existing first delivery budget
    // with source identification; the post-stop branch starts its original clock.
    let history_deadline = if external_online {
        tokio::time::Instant::now() + Duration::from_secs(8)
    } else {
        source_deadline
    };
    tokio::time::timeout_at(history_deadline, async {
        while !ready_history(sibling.channel_history(channel, 10))
            .is_some_and(|history| history.iter().any(|row| row.id == event && row.from_me))
        {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("sibling imports the exact outgoing message");
    let custody_metadata = |current: &Node| {
        current
            .channel_custody_observations(channel, event)
            .iter()
            .map(|meta| (meta.revision, meta.content_hash, meta.content_len))
            .collect::<Vec<_>>()
    };
    let custody_status = |current: &Node| {
        current
            .device_sync_status()
            .into_iter()
            .map(|status| {
                (
                    status.device_id,
                    status.phase,
                    status.document_phase,
                    status.error.is_some(),
                    status.document_error.is_some(),
                )
            })
            .collect::<Vec<_>>()
    };
    let custody_start = (
        a.channel_custody_count(channel, event).unwrap(),
        custody_metadata(&a),
        custody_metadata(&sibling),
        custody_status(&a),
        custody_status(&sibling),
    );
    let expected = usize::from(external_online);
    let mut final_expected = expected;
    let custody_observation_offset = custody_trace_started.elapsed().as_millis();
    let custody_observation_started = std::time::Instant::now();
    let actual = tokio::time::timeout(Duration::from_secs(8), async {
        if !external_online {
            // A local sender can report a zero count even without a signed
            // observation. Wait for this exact sibling's report inside the
            // original budget. A signed absence and an own copy both count as zero.
            let key = AccountDocumentKey::ChannelCustody {
                channel: hex::encode(channel.as_bytes()),
                event: event.to_hex(),
                holder: sibling.user_id(),
            };
            let head = observe_custody_source(&a, || a.account_document_meta(&key)).await;
            assert!(head.writer_device == a.user_id() && head.valid(&account.public().ed25519_pub));
            assert_eq!(
                first_source_wake.get(), None,
                "source Wake started before observing the signed sibling report"
            );
            required_source_observation = Some(head);
            offline_wake.take().unwrap().send(()).expect("source publisher must remain live");
        }
        let required = required_source_observation.as_ref().expect("signed custody observation");
        loop {
            let imported_source_observation =
                sibling.account_document_meta(&required.key).is_some_and(|meta| {
                    (!external_online || !meta.tombstone)
                        && meta.writer_device == a.user_id()
                        && meta.valid(&account.public().ed25519_pub)
                        && meta.order() >= required.order()
                });
            if sibling.channel_custody_count(channel, event).unwrap() == Some(expected)
                && imported_source_observation
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
    if actual.is_err() || std::env::var_os("MESH_TALK_CUSTODY_TRACE").is_some() {
        eprintln!(
            "custody observation offset_ms={custody_observation_offset} start={custody_start:?} finish elapsed_ms={} source_count={:?} target_count={:?} source_meta={:?} target_meta={:?} source_status={:?} target_status={:?} omitted={} important={:?} phases={:?}",
            custody_observation_started.elapsed().as_millis(),
            a.channel_custody_count(channel, event).unwrap(),
            sibling.channel_custody_count(channel, event).unwrap(),
            custody_metadata(&a),
            custody_metadata(&sibling),
            custody_status(&a),
            custody_status(&sibling),
            custody_trace_omitted.load(std::sync::atomic::Ordering::Relaxed),
            custody_important.lock().unwrap(),
            custody_trace.lock().unwrap()
        );
    }
    if std::env::var_os("MESH_TALK_CUSTODY_TRACE").is_none() {
        for current in [&a, &sibling, &bob] {
            *current.account_client_test_hook.lock().unwrap() = None;
        }
    }
    assert!(
        actual.is_ok(),
        "authenticated external custody must converge before restart"
    );
    if !external_online {
        sibling
            .set_device_sync_category(SyncCategory::History, false)
            .unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        for observer in [&a, &sibling] {
            observer.roster.lock().unwrap().update(
                &Announce::new_with_account(&bob.identity, &other, "Bob", port),
                IpAddr::from([127, 0, 0, 1]),
                &observer.user_id(),
            );
        }
        let bob_server = servers.len();
        let mut host = crate::node::test_support::IndependentPeerRuntime::start_multithreaded(bob.clone(), listener).await;
        host.launch();
        servers.push(Some(host));
        let members = a
            .channels
            .lock()
            .unwrap()
            .state(&channel)
            .unwrap()
            .members()
            .to_vec();
        a.distribute_channel_message(channel, &members, event).await;
        // Fanout makes one best-effort attempt; authenticated custody is an
        // independent observation. Let the existing recovery worker finish
        // the returning holder's exact confirmation. This wait only observes.
        tokio::time::timeout(Duration::from_secs(8), async {
            while a.channel_custody_count(channel, event).unwrap() != Some(1) {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap_or_else(|error| {
            let holder_has_event = bob.log.lock().unwrap().get(&event).unwrap().is_some();
            let holder_store = bob.sync_store(&a.identity.public());
            let exact_visible = crate::eventlog::sync::SyncStore::durable_have(
                &*holder_store.lock().unwrap(), &channel, &event,
            );
            panic!("the returning external holder must confirm this exact message: {error}; retained={holder_has_event}; exact_visible={exact_visible:?}; source_count={:?}", a.channel_custody_count(channel, event));
        });
        assert_eq!(a.channel_custody_count(channel, event).unwrap(), Some(1));
        assert_eq!(
            bob.channel_custody_count(channel, event).unwrap(),
            None,
            "incoming foreign history is never own custody"
        );
        let source_peer = sibling.routing_peer(&a.user_id()).unwrap();
        // Automatic delivery and the returning holder's receipt are proven.
        // Join the receiver before the explicit policy and replay probes so
        // its parallel pulls cannot race them for the same peer sockets.
        a.roster.lock().unwrap().forget(&sibling.identity.public());
        servers[1].take().unwrap().pause().await;
        assert!(
            servers[1].is_none() && a.routing_peer(&sibling.user_id()).is_none(),
            "explicit custody pulls must own the receiver after automatic propagation"
        );
        let mut cursor = custody_cursor();
        pull_custody_page(&sibling, &source_peer, &mut cursor).await;
        assert_eq!(
            sibling.channel_custody_count(channel, event).unwrap(),
            Some(0),
            "history-off must not import a late confirmation"
        );
        sibling
            .set_device_sync_category(SyncCategory::History, true)
            .unwrap();
        let mut cursor = custody_cursor();
        pull_custody_page(&sibling, &source_peer, &mut cursor).await;
        assert_eq!(
            sibling.channel_custody_count(channel, event).unwrap(),
            Some(1),
            "confirmation arriving after history must update independently"
        );
        let held = a.channel_custody_observations(channel, event).into_iter().find(|meta| matches!(&meta.key, AccountDocumentKey::ChannelCustody { holder, .. } if holder == &bob.user_id())).unwrap();
        let old_payload = a
            .account_document(&held.key)
            .unwrap()
            .unwrap()
            .payload()
            .to_vec();
        // Model complete durable ciphertext loss on the synthetic holder. A real
        // authenticated negative probe uses the exact runtime recheck operation.
        let bob_server = servers[bob_server].take().unwrap();
        bob_server.pause().await;
        bob.runtime_work.close();
        bob.runtime_work.drain().await;
        let secret = bob.identity.secret_bytes();
        let lost = node_with_identity(
            &dir.path().join("bob-lost"),
            &other,
            DeviceIdentity::from_secret_bytes(secret.0, secret.1),
        );
        lost.roster.lock().unwrap().update(
            &Announce::new_with_account(&a.identity, &account, "A1", source_peer.addr.port()),
            source_peer.addr.ip(),
            &lost.user_id(),
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut bob_peer = a.routing_peer(&bob.user_id()).unwrap();
        bob_peer.addr = listener.local_addr().unwrap();
        bob_peer.routes.clear();
        // This exact endpoint is only an authenticated loss probe. Publishing
        // it as Bob's delivery route lets ordinary background retries repair
        // the lost copy and legitimately supersede the negative evidence.
        a.roster.lock().unwrap().forget(&bob.identity.public());
        sibling
            .roster
            .lock()
            .unwrap()
            .forget(&bob.identity.public());
        runtime_work.push(lost.runtime_work.clone());
        let lost_server = servers.len();
        let mut host = crate::node::test_support::IndependentPeerRuntime::start_multithreaded(lost.clone(), listener).await;
        host.launch();
        servers.push(Some(host));
        a.recheck_channel_custody_peer(channel, event, &bob_peer)
            .await;
        assert_eq!(a.channel_custody_count(channel, event).unwrap(), Some(0));
        let negative_version = a.account_document_meta(&held.key).unwrap().version();
        let mut cursor = custody_cursor();
        pull_custody_page(&sibling, &source_peer, &mut cursor).await;
        assert_eq!(
            a.channel_custody_count(channel, event).unwrap(),
            Some(0),
            "source reacquired a durable external copy during the negative snapshot check"
        );
        assert_eq!(
            sibling
                .account_document_meta(&held.key)
                .map(|meta| meta.version()),
            Some(negative_version),
            "the explicit custody exchange must import the exact signed negative version"
        );
        assert_eq!(
            sibling.channel_custody_count(channel, event).unwrap(),
            Some(0),
            "negative evidence must propagate after the earlier positive"
        );
        assert!(
            !sibling
                .account_documents
                .lock()
                .unwrap()
                .merge(held, &old_payload)
                .unwrap(),
            "stale positive replay cannot undo the shared tombstone"
        );
        assert_eq!(
            sibling.channel_custody_count(channel, event).unwrap(),
            Some(0)
        );
        a.channel_custody
            .lock()
            .unwrap()
            .confirm(event, &bob.user_id())
            .unwrap();
        a.migrate_channel_custody(&mut None).unwrap();
        assert_eq!(
            a.channel_custody_count(channel, event).unwrap(),
            Some(0),
            "an old journal positive cannot resurrect the newer shared negative"
        );
        // The receive host is already joined. Retire work from the explicit
        // exchanges before reopening this profile.
        sibling.runtime_work.close();
        sibling.sessions.clear();
        sibling.runtime_work.drain().await;
        let secret = sibling.identity.secret_bytes();
        drop(sibling);
        sibling = node_with_identity(
            &dir.path().join("sibling"),
            &account,
            DeviceIdentity::from_secret_bytes(secret.0, secret.1),
        );
        runtime_work.push(sibling.runtime_work.clone());
        assert_eq!(
            sibling.channel_custody_count(channel, event).unwrap(),
            Some(0),
            "the negative survives a fresh encrypted-store open"
        );
        // A retry turn can return without completing a transfer. Hold the
        // existing exact-endpoint authentication owner to exercise that real
        // deferral; no reception may be inferred from its None report.
        a.sessions.clear();
        let authentication = a.sessions.authentication_admission(
            a.peer_endpoint_key(bob_peer.addr, &bob_peer.public),
        ).await.unwrap();
        let (received, received_event) = tokio::sync::oneshot::channel();
        let received = std::sync::Mutex::new(Some(received));
        let expected_phase = format!(
            "gossip_diag_ciphertext_applied channel={} event={}",
            hex::encode(channel.as_bytes()), event.to_hex(),
        );
        *lost.account_client_test_hook.lock().unwrap() = Some(std::sync::Arc::new(move |_, phase| {
            if phase == expected_phase
                && let Some(received) = received.lock().unwrap().take()
            {
                let _ = received.send(());
            }
        }));
        let repair_deadline = tokio::time::Instant::now()
            + crate::node::account_group::FUNCTIONAL_ACCOUNT_CONVERGENCE_BUDGET;
        // Only now expose the repaired holder as a normal delivery route.
        a.roster.lock().unwrap().update(
            &Announce::new_with_account(&lost.identity, &other, "Bob", bob_peer.addr.port()),
            bob_peer.addr.ip(),
            &a.user_id(),
        );
        assert!(
            a.retry_one_channel_custody(
                0,
                &mut std::collections::HashMap::new(),
                &mut std::collections::HashMap::new(),
            )
            .await
            .is_none()
        );
        assert!(
            lost.log.lock().unwrap().get(&event).unwrap().is_none(),
            "a deferred retry turn cannot certify remote reception while authentication is held"
        );
        assert_eq!(a.channel_custody_count(channel, event).unwrap(), Some(0));
        drop(authentication);
        // Roster publication wakes the existing custody recovery owner. Observe
        // its exact accepted payload without resetting its cursor or backoff.
        tokio::time::timeout_at(repair_deadline, received_event)
            .await
            .expect("the shared negative must permit recovery after authentication capacity returns")
            .expect("the exact raw-reception observer must remain live");
        *lost.account_client_test_hook.lock().unwrap() = None;
        assert!(
            lost.log.lock().unwrap().get(&event).unwrap().is_some(),
            "a shared negative must allow retry despite an old local journal positive"
        );
        // Apply the receiver's retained controls before asking it to qualify
        // the repaired copy. The first exchange bootstrapped its lost state.
        lost.process_channel(channel);
        assert!(
            a.retry_one_channel_custody(
                0,
                &mut std::collections::HashMap::new(),
                &mut std::collections::HashMap::new(),
            )
            .await
            .is_none()
        );
        wait_custody_source_count(&a, channel, event, 1, repair_deadline)
            .await
            .unwrap_or_else(|error| {
                let retained = lost.log.lock().unwrap().get(&event).unwrap().is_some();
                let holder_store = lost.sync_store(&a.identity.public());
                let visible = crate::eventlog::sync::SyncStore::durable_have(&*holder_store.lock().unwrap(), &channel, &event);
                panic!("the recovery owner must confirm the repaired external copy: {error}; retained={retained}; exact_visible={visible:?}");
            });
        assert_eq!(
            a.channel_custody_count(channel, event).unwrap(),
            Some(1),
            "a fresh authenticated probe repairs the negative"
        );
        let mut cursor = custody_cursor();
        pull_custody_page(&sibling, &source_peer, &mut cursor).await;
        assert_eq!(
            sibling.channel_custody_count(channel, event).unwrap(),
            Some(1)
        );
        final_expected = 1;
        lost.runtime_work.close();
        let lost_server = servers[lost_server].take().unwrap();
        lost_server.stop().await;
    }
    (final_expected, sibling, channel, event)
    })).catch_unwind().await;
    if outcome.is_err() {
        eprintln!(
            "custody scenario panic omitted={} important={:?} phases={:?}",
            custody_trace_omitted.load(std::sync::atomic::Ordering::Relaxed),
            custody_important.lock().unwrap(),
            custody_trace.lock().unwrap()
        );
    }
    for work in &runtime_work {
        work.close();
    }
    let drained = tokio::time::timeout(Duration::from_secs(5), async {
        for server in servers.into_iter().flatten() {
            server.stop().await;
        }
        futures_util::future::join_all(runtime_work.iter().map(|work| work.drain())).await;
    })
    .await;
    *a.account_client_test_hook.lock().unwrap() = None;
    if drained.is_err() {
        let retained = dir.keep();
        eprintln!("custody fixture retirement unverified; retained profile directory={retained:?}");
        if let Err(panic) = outcome {
            std::panic::resume_unwind(panic);
        }
        panic!("custody fixture admitted work did not retire before profile removal");
    }
    let (final_expected, sibling, channel, event) =
        outcome.unwrap_or_else(|panic| std::panic::resume_unwind(panic));
    *sibling.account_client_test_hook.lock().unwrap() = None;
    let secret = sibling.identity.secret_bytes();
    drop(sibling);
    let reopened = node_with_identity(
        &dir.path().join("sibling"),
        &account,
        DeviceIdentity::from_secret_bytes(secret.0, secret.1),
    );
    assert_eq!(
        reopened.channel_custody_count(channel, event).unwrap(),
        Some(final_expected),
        "a fresh node must retain synchronized observations and tombstones"
    );
    assert_eq!(
        a.channel_custody_count(channel, event).unwrap(),
        Some(final_expected),
        "sender siblings do not count as another member account; sibling status={:?}",
        reopened.channel_custody_count(channel, event).unwrap()
    );
}
#[tokio::test]
async fn account_worker_retries_local_authentication_contention_without_a_false_sync_error() {
    use crate::{
        discovery::Announce,
        node::{SyncPhase, account_devices::AccountDevice},
    };
    use std::time::{Duration, Instant};
    use tokio::net::TcpListener;
    let dir = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let source = node(&dir.path().join("source"), &account);
    let target = node(&dir.path().join("target"), &account);
    let trace = std::sync::Arc::new(std::sync::Mutex::new(std::collections::VecDeque::new()));
    let started = Instant::now();
    let draft_attempts = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    {
        let trace = trace.clone();
        let draft_attempts = draft_attempts.clone();
        *target.account_client_test_hook.lock().unwrap() =
            Some(std::sync::Arc::new(move |_, event| {
                if event.starts_with("page_begin domain=Draft ") {
                    draft_attempts.lock().unwrap().push((
                        started.elapsed(),
                        event.contains("deferred=true retry_ms=0 "),
                    ));
                }
                if event.starts_with("channel_recovery")
                    || event.starts_with("control_queue")
                    || event.starts_with("control_refresh")
                {
                    return;
                }
                let mut trace = trace.lock().unwrap();
                if trace.len() == 128 {
                    trace.pop_front();
                }
                trace.push_back(format!(
                    "target {}ms {event}",
                    started.elapsed().as_millis()
                ));
            }));
    }
    for (owner, sibling) in [(&source, &target), (&target, &source)] {
        owner
            .account_devices
            .lock()
            .unwrap()
            .insert(AccountDevice {
                public: sibling.identity.public(),
                certificate: account.certify(&sibling.identity.public().ed25519_pub),
            })
            .unwrap();
    }
    source
        .put_account_document_if(key(), b"automatic retry".to_vec(), None, |commit| commit())
        .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    target.roster.lock().unwrap().update(
        &Announce::new_with_account(&source.identity, &account, "source", address.port()),
        address.ip(),
        &target.user_id(),
    );
    let peer = target.routing_peer(&source.user_id()).unwrap();
    let held = target
        .sessions
        .authentication_admission(target.peer_endpoint_key(address, &peer.public))
        .await
        .unwrap();
    let server = tokio::spawn(source.clone().run_accept_loop(listener));
    let worker = tokio::spawn(target.clone().run_account_history_loop());
    let until = Instant::now() + Duration::from_secs(6);
    while Instant::now() < until {
        target.account_sync_notify.notify_one();
        for status in target.device_sync_status() {
            assert_ne!(status.phase, SyncPhase::Error, "{status:?}");
            assert_ne!(status.document_phase, SyncPhase::Error, "{status:?}");
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(!target.device_sync_status().is_empty());
    assert!(target.account_document(&key()).unwrap().is_none());
    let attempts_while_held = draft_attempts.lock().unwrap().clone();
    drop(held);
    let recovered = tokio::time::timeout(Duration::from_secs(15), async {
        while target.account_document(&key()).unwrap().is_none() {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await;
    let statuses = target.device_sync_status();
    worker.abort();
    server.abort();
    let _ = worker.await;
    let _ = server.await;
    source.runtime_work.close();
    target.runtime_work.close();
    tokio::time::timeout(Duration::from_secs(5), async {
        source.runtime_work.drain().await;
        target.runtime_work.drain().await;
    })
    .await
    .expect("contention fixture must retire its actual work");
    *source.account_client_test_hook.lock().unwrap() = None;
    *target.account_client_test_hook.lock().unwrap() = None;
    assert!(
        recovered.is_ok(),
        "statuses={statuses:?}; trace={:?}",
        trace.lock().unwrap()
    );
    // The initial attempt and one due early retry exhaust this window.
    // The 50 ms wakes must neither preempt the retry nor restart the page.
    let [(initial, false), (retry, true)] = attempts_while_held.as_slice() else {
        panic!("expected one initial Draft page and its due continuation: {attempts_while_held:?}");
    };
    assert!(*retry >= *initial + Duration::from_millis(250));
    assert_eq!(
        target.account_document(&key()).unwrap().unwrap().payload(),
        b"automatic retry"
    );
}

#[tokio::test]
async fn authentication_backpressure_preserves_document_progress_and_recovers() {
    use crate::{discovery::roster::PeerRecord, node::account_devices::AccountDevice};
    use std::{sync::Arc, time::Instant};
    use tokio::net::TcpListener;
    let dir = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let source = node(&dir.path().join("source"), &account);
    let target = node(&dir.path().join("target"), &account);
    for (owner, sibling) in [(&source, &target), (&target, &source)] {
        owner
            .account_devices
            .lock()
            .unwrap()
            .insert(AccountDevice {
                public: sibling.identity.public(),
                certificate: account.certify(&sibling.identity.public().ed25519_pub),
            })
            .unwrap();
        owner
            .set_device_sync_category(SyncCategory::Appearance, true)
            .unwrap();
    }
    let key = AccountDocumentKey::CustomizationPack {
        pack_id: "queued".into(),
    };
    source
        .put_account_document_if(key.clone(), b"queued settings".to_vec(), None, |commit| {
            commit()
        })
        .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let peer = PeerRecord {
        public: source.identity.public(),
        addr,
        name: "source".into(),
        account_id: Some(account.account_id()),
        last_seen: Instant::now(),
        post_office: false,
        routes: Vec::new(),
    };
    let held = target
        .sessions
        .authentication_admission(target.peer_endpoint_key(addr, &peer.public))
        .await
        .unwrap();
    let domain = AccountDocumentDomain::CustomizationPack;
    let mut cursor = sync::DocumentSyncCursor::for_domain(domain);
    cursor.digests[domain as usize] = [9; 32];
    let error = target
        .pull_account_documents_page(&peer, &mut cursor)
        .await
        .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("peer authentication capacity busy")
    );
    assert_eq!(
        cursor.status(target.device_sync_policy()).0,
        super::super::SyncPhase::CatchingUp,
        "local admission contention is queued sync work, not an authentication failure"
    );
    assert_eq!(
        cursor.digests[domain as usize], [9; 32],
        "no exchange started: retain the verified cursor"
    );
    assert!(
        cursor.retry_at.is_some(),
        "retry must be delayed rather than spin"
    );
    assert!(
        !cursor.begin_refresh(),
        "coalesced wakes cannot restart a queued page"
    );
    let retry_at = cursor.retry_at;
    target
        .pull_account_documents_page(&peer, &mut cursor)
        .await
        .unwrap();
    assert_eq!(cursor.retry_at, retry_at);
    assert!(
        !cursor.pending,
        "a deferred turn cannot self-requeue without I/O"
    );
    target.group_operation_versions.lock().unwrap().insert(
        source.user_id(),
        sync::GroupOperationSupport {
            public: source.identity.public(),
            observed_at: Instant::now(),
            kinds: crate::node::AccountGroupOperationKind::legacy_capabilities(),
        },
    );
    let mut control = sync::DocumentSyncCursor::for_domain(AccountDocumentDomain::GroupControl);
    let error = target
        .pull_account_documents_page(&peer, &mut control)
        .await
        .unwrap_err();
    assert!(super::super::account_sync::local_sync_capacity_busy(&error));
    assert!(
        target
            .group_operation_versions
            .lock()
            .unwrap()
            .contains_key(&source.user_id()),
        "local contention cannot retire authenticated peer operation support"
    );
    let mut held = Some(held);
    let serving = Arc::clone(&source);
    let task = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let channel = serving.privacy_accept(stream).await.unwrap();
        serving.serve_connection(channel).await;
    });
    let mut observed_busy = 0;
    pull_custody_page_observed(&target, &peer, &mut cursor, |busy| {
        observed_busy = busy;
        if busy == 2 {
            drop(held.take());
        }
    })
    .await;
    assert_eq!(
        observed_busy, 2,
        "two real local admission failures must precede the signed page"
    );
    assert!(held.is_none());
    let imported = target.account_document_meta(&key).unwrap();
    assert!(imported.valid(&account.public().ed25519_pub));
    assert_eq!(
        imported.version(),
        source.account_document_meta(&key).unwrap().version()
    );
    assert_eq!(
        target.account_document(&key).unwrap().unwrap().payload(),
        b"queued settings"
    );
    task.abort();
}

#[tokio::test]
async fn certified_siblings_transfer_large_typed_document_over_existing_account_session() {
    use crate::{discovery::roster::PeerRecord, node::account_devices::AccountDevice};
    use std::{sync::Arc, time::Instant};
    use tokio::net::TcpListener;
    let dir = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let source = node(&dir.path().join("source"), &account);
    let target = node(&dir.path().join("target"), &account);
    for (a, b) in [(&source, &target), (&target, &source)] {
        a.account_devices
            .lock()
            .unwrap()
            .insert(AccountDevice {
                public: b.identity.public(),
                certificate: account.certify(&b.identity.public().ed25519_pub),
            })
            .unwrap();
        a.set_device_sync_category(SyncCategory::Appearance, true)
            .unwrap();
    }
    let key = AccountDocumentKey::CustomizationPack {
        pack_id: "test-pack".into(),
    };
    let payload = vec![7; 1024 * 1024 + 31];
    source
        .put_account_document_if(key.clone(), payload.clone(), None, |commit| commit())
        .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let serving = Arc::clone(&source);
    let task = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let channel = serving.privacy_accept(stream).await.unwrap();
        serving.serve_connection(channel).await;
    });
    let peer = PeerRecord {
        public: source.identity.public(),
        addr: address,
        name: "source".into(),
        account_id: Some(account.account_id()),
        last_seen: Instant::now(),
        post_office: false,
        routes: Vec::new(),
    };
    let mut cursor = sync::DocumentSyncCursor::for_domain(AccountDocumentDomain::CustomizationPack);
    target
        .pull_account_documents_page(&peer, &mut cursor)
        .await
        .unwrap();
    assert_eq!(
        target.account_document(&key).unwrap().unwrap().payload(),
        payload
    );
    source
        .set_device_sync_category(SyncCategory::Appearance, false)
        .unwrap();
    let mut declined =
        sync::DocumentSyncCursor::for_domain(AccountDocumentDomain::CustomizationPack);
    target
        .pull_account_documents_page(&peer, &mut declined)
        .await
        .unwrap();
    let status = declined.status(target.device_sync_policy());
    assert_eq!(status.0, super::super::SyncPhase::Disabled);
    assert_eq!(status.1.as_deref(), Some("source_sync_off"));
    assert!(!declined.up_to_date);
    // Pooled session stays valid until runtime-owned shutdown; abort only fixture listener task.
    task.abort();
    let _ = task.await;
}
#[tokio::test]
async fn signed_own_account_sdk_presence_reuses_five_typed_document_pages() {
    for boundary in [
        "unchanged",
        "configured",
        "identity_x",
        "other_root",
        "relay",
        "historical_relay",
    ] {
        sdk_account_reuse_boundary(boundary).await;
    }
}

async fn sdk_account_reuse_boundary(boundary: &str) {
    use crate::discovery::Announce;
    use crate::node::account_devices::AccountDevice;
    let dir = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let source = node(&dir.path().join("source"), &account);
    let target = node(&dir.path().join("target"), &account);
    assert!(source.privacy.state.read().unwrap().is_none());
    assert!(target.privacy.state.read().unwrap().is_none());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    for (current, sibling, port) in [(&source, &target, 9), (&target, &source, address.port())] {
        current
            .account_devices
            .lock()
            .unwrap()
            .insert(AccountDevice {
                public: sibling.identity.public(),
                certificate: account.certify(&sibling.identity.public().ed25519_pub),
            })
            .unwrap();
        current
            .set_device_sync_category(SyncCategory::Appearance, true)
            .unwrap();
        let proof = sibling.signed_announce("Certified SDK sibling", port);
        assert!(proof.valid_presence() && !proof.post_office);
        assert_eq!(proof.account_id(), Some(account.account_id()));
        current
            .roster
            .lock()
            .unwrap()
            .update(&proof, address.ip(), &current.user_id());
    }
    let accepted = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let observed = accepted.clone();
    let serving = source.clone();
    let server = tokio::spawn(async move {
        let mut connections = tokio::task::JoinSet::new();
        loop {
            let (stream, _) = listener.accept().await.unwrap();
            observed.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let source = serving.clone();
            connections.spawn(async move {
                let channel = source.privacy_accept(stream).await.unwrap();
                assert!(channel.peer_announcement().is_none());
                source.serve_connection(channel).await;
            });
            while connections.try_join_next().is_some() {}
        }
    });
    let peer = target.routing_peer(&source.user_id()).unwrap();
    let key = AccountDocumentKey::CustomizationPack {
        pack_id: "sdk-account-reuse".into(),
    };
    for revision in 0..5u8 {
        let payload = vec![revision; 257];
        source
            .put_account_document_if(
                key.clone(),
                payload.clone(),
                source
                    .account_document_meta(&key)
                    .map(|meta| meta.version()),
                |commit| commit(),
            )
            .unwrap();
        let expected = source.account_document_meta(&key).unwrap();
        let mut cursor =
            sync::DocumentSyncCursor::for_domain(AccountDocumentDomain::CustomizationPack);
        target
            .pull_account_documents_page(&peer, &mut cursor)
            .await
            .unwrap();
        assert_eq!(target.account_document_meta(&key), Some(expected));
        assert_eq!(
            target.account_document(&key).unwrap().unwrap().payload(),
            payload
        );
    }
    let connections = accepted.load(std::sync::atomic::Ordering::SeqCst);
    let public = source.identity.public();
    let mut requested = public.clone();
    let generation = target
        .privacy
        .generation
        .load(std::sync::atomic::Ordering::SeqCst);
    match boundary {
        "configured" | "historical_relay" => {
            target
                .configure_privacy(
                    &dir.path().join("target"),
                    "pw",
                    &target.signed_announce("Target", 9),
                    std::sync::Arc::new(crate::discovery::DiscoveryVisibility::new(true)),
                )
                .unwrap();
            if boundary == "historical_relay" {
                let proof = Announce::new_post_office_with_account(
                    &source.identity,
                    &account,
                    "Relay",
                    address.port(),
                );
                assert!(proof.valid_presence());
                target
                    .privacy
                    .state
                    .write()
                    .unwrap()
                    .as_mut()
                    .unwrap()
                    .proofs
                    .record(&proof)
                    .unwrap();
            }
        }
        "identity_x" => {
            requested = DeviceIdentity::from_secret_bytes(
                source.identity.secret_bytes().0,
                DeviceIdentity::generate().secret_bytes().1,
            )
            .public();
            assert_eq!(requested.ed25519_pub, public.ed25519_pub);
            assert_ne!(requested.x25519_pub, public.x25519_pub);
        }
        "other_root" | "relay" => {
            let proof = if boundary == "other_root" {
                Announce::new_with_account(
                    &source.identity,
                    &Account::generate(),
                    "Rehomed",
                    address.port(),
                )
            } else {
                Announce::new_post_office_with_account(
                    &source.identity,
                    &account,
                    "Relay",
                    address.port(),
                )
            };
            assert!(proof.valid_presence());
            target
                .roster
                .lock()
                .unwrap()
                .update(&proof, address.ip(), &target.user_id());
            assert_eq!(
                target.roster.lock().unwrap().announcement(&public),
                Some(&proof)
            );
        }
        "unchanged" => {}
        _ => unreachable!(),
    }
    assert_eq!(
        target
            .privacy
            .generation
            .load(std::sync::atomic::Ordering::SeqCst),
        generation,
        "presence/pin changes must exercise the retained binding rather than a generation reset"
    );
    let retained = target
        .checkout_reusable_channel(
            super::super::session_pool::SessionProtocol::Account,
            address,
            &requested,
        )
        .await
        .unwrap();
    assert_eq!(
        retained.is_some(),
        matches!(boundary, "unchanged" | "configured"),
        "boundary={boundary}"
    );
    drop(retained);
    target.sessions.clear();
    server.abort();
    let _ = server.await;
    assert_eq!(
        connections, 1,
        "five completed certified Account pages must retain one authenticated SDK socket despite signed own-account discovery"
    );
}

#[test]
fn signatures_conflicts_receipts_and_payload_bounds_fail_closed() {
    let dir = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let other = Account::generate();
    let writer = DeviceIdentity::generate().public().user_id();
    let mut store =
        AccountDocumentStore::open(dir.path(), "pw", &account.public().ed25519_pub).unwrap();
    let meta = store
        .put(&account, writer.clone(), key(), b"draft", None, false)
        .unwrap();
    for change in 0..7 {
        let mut bad = meta.clone();
        match change {
            0 => bad.signature[0] ^= 1,
            1 => bad.account_public = other.public().ed25519_pub,
            2 => {
                bad.key = AccountDocumentKey::CustomizationPack {
                    pack_id: "other".into(),
                }
            }
            3 => bad.revision += 1,
            4 => bad.content_hash[0] ^= 1,
            5 => bad.content_len += 1,
            _ => bad.tombstone = true,
        };
        assert!(store.merge(bad, b"draft").is_err());
    }
    let old = meta.clone();
    let next = store
        .put(
            &account,
            writer.clone(),
            key(),
            b"new",
            Some(&meta.version()),
            false,
        )
        .unwrap();
    assert!(!store.merge(old, b"draft").unwrap());
    assert_eq!(store.meta(&key()).unwrap(), next);
    assert!(
        store
            .put(
                &account,
                writer.clone(),
                AccountDocumentKey::Draft {
                    conversation: DocumentConversation::Account("b".repeat(32))
                },
                &vec![0; 65537],
                None,
                false
            )
            .is_err()
    );
    let seen = AccountDocumentKey::ReadReceipt {
        conversation: DocumentConversation::Channel("c".repeat(64)),
        message_id: "exact-message-before-history".into(),
    };
    let receipt = store
        .put(&account, writer.clone(), seen.clone(), &[], None, false)
        .unwrap();
    assert!(
        store
            .put(
                &account,
                writer,
                seen.clone(),
                &[],
                Some(&receipt.version()),
                true
            )
            .is_err()
    );
    drop(store);
    let store =
        AccountDocumentStore::open(dir.path(), "pw", &account.public().ed25519_pub).unwrap();
    assert!(store.get(&seen).unwrap().is_some());
}
#[test]
fn missing_blob_is_not_converged_and_equal_signed_record_repairs_it() {
    let dir = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let writer = DeviceIdentity::generate().public().user_id();
    let mut store =
        AccountDocumentStore::open(dir.path(), "pw", &account.public().ed25519_pub).unwrap();
    let meta = store
        .put(&account, writer, key(), b"draft", None, false)
        .unwrap();
    let before = store.digest(AccountDocumentDomain::Draft);
    store.remove_blob_for_test(meta.content_hash);
    drop(store);
    let mut store =
        AccountDocumentStore::open(dir.path(), "pw", &account.public().ed25519_pub).unwrap();
    assert!(store.get(&key()).is_err());
    assert_eq!(store.digest(AccountDocumentDomain::Draft), [0; 32]);
    assert!(store.merge(meta, b"draft").unwrap());
    assert_eq!(store.digest(AccountDocumentDomain::Draft), before);
    assert_eq!(store.get(&key()).unwrap().unwrap().payload(), b"draft");
}
#[test]
fn failed_index_commit_keeps_previous_visible_document_and_reclaims_orphan() {
    let dir = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let writer = DeviceIdentity::generate().public().user_id();
    let mut store =
        AccountDocumentStore::open(dir.path(), "pw", &account.public().ed25519_pub).unwrap();
    let first = store
        .put(&account, writer.clone(), key(), b"first", None, false)
        .unwrap();
    store.fail_index_for_test(true);
    assert!(
        store
            .put(
                &account,
                writer,
                key(),
                b"second",
                Some(&first.version()),
                false
            )
            .is_err()
    );
    assert_eq!(store.get(&key()).unwrap().unwrap().payload(), b"first");
    store.fail_index_for_test(false);
    drop(store);
    assert_eq!(
        AccountDocumentStore::open(dir.path(), "pw", &account.public().ed25519_pub)
            .unwrap()
            .get(&key())
            .unwrap()
            .unwrap()
            .payload(),
        b"first"
    );
}
#[test]
fn document_extension_preserves_old_tags_and_rejects_legacy_codec() {
    use super::super::account_sync_wire::{AccountHistoryFrame, AccountSyncVersion};
    let request = wire::DocumentRequest {
        version: 1,
        account_id: "a".repeat(32),
        domain: AccountDocumentDomain::Draft,
        after: None,
        known_digest: [0; 32],
        operation: None,
    };
    let frame = AccountHistoryFrame::DocumentsRequest {
        body: request.encode(),
    };
    assert!(frame.encode_version(AccountSyncVersion::V1).is_none());
    let bytes = frame.encode_version(AccountSyncVersion::V2).unwrap();
    assert_eq!(&bytes[6..10], &21u32.to_le_bytes());
    assert!(AccountHistoryFrame::decode_versioned(&bytes).is_some());
    assert!(
        AccountHistoryFrame::DocumentChunk {
            bytes: vec![0; 16385]
        }
        .encode_version(AccountSyncVersion::V2)
        .is_none()
    );
    assert!(wire::DocumentRequest::decode(&vec![0; 8193]).is_none());
    let mut invalid = request;
    invalid.after = Some(AccountDocumentKey::ReadReceipt {
        conversation: DocumentConversation::Account("a".repeat(32)),
        message_id: "x".into(),
    });
    assert!(wire::DocumentRequest::decode(&invalid.encode()).is_none());
}
#[tokio::test]
async fn unrelated_noise_peer_cannot_fetch_account_documents() {
    use crate::{
        node::account_sync_wire::{AccountHistoryFrame, AccountSyncVersion},
        transport::SecureChannel,
    };
    use tokio::net::{TcpListener, TcpStream};
    let dir = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let source = node(&dir.path().join("source"), &account);
    source
        .put_account_document_if(key(), b"private draft".to_vec(), None, |commit| commit())
        .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let serving = source.clone();
    let task = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let channel = serving.privacy_accept(stream).await.unwrap();
        serving.serve_connection(channel).await;
    });
    let stranger = DeviceIdentity::generate();
    let mut channel = SecureChannel::connect(
        TcpStream::connect(address).await.unwrap(),
        &stranger,
        Some(&source.identity.public()),
    )
    .await
    .unwrap();
    let request = wire::DocumentRequest {
        version: 1,
        account_id: account.account_id(),
        domain: AccountDocumentDomain::Draft,
        after: None,
        known_digest: [0; 32],
        operation: None,
    };
    channel
        .send(
            &AccountHistoryFrame::DocumentsRequest {
                body: request.encode(),
            }
            .encode_version(AccountSyncVersion::V2)
            .unwrap(),
        )
        .await
        .unwrap();
    assert!(
        tokio::time::timeout(std::time::Duration::from_secs(2), channel.recv())
            .await
            .unwrap()
            .is_err()
    );
    task.await.unwrap();
}
#[tokio::test]
async fn interrupted_document_does_not_replace_previous_visible_version() {
    use crate::{
        discovery::roster::PeerRecord,
        node::{
            account_devices::AccountDevice,
            account_sync_wire::{AccountHistoryFrame, AccountSyncVersion},
        },
    };
    use tokio::net::TcpListener;
    let dir = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let source = node(&dir.path().join("source"), &account);
    let target = node(&dir.path().join("target"), &account);
    for (a, b) in [(&source, &target), (&target, &source)] {
        a.account_devices
            .lock()
            .unwrap()
            .insert(AccountDevice {
                public: b.identity.public(),
                certificate: account.certify(&b.identity.public().ed25519_pub),
            })
            .unwrap();
    }
    let old = source
        .put_account_document_if(key(), b"old".to_vec(), None, |commit| commit())
        .unwrap();
    target
        .account_documents
        .lock()
        .unwrap()
        .merge(old.clone(), b"old")
        .unwrap();
    let next = source
        .put_account_document_if(
            key(),
            b"new incomplete draft".to_vec(),
            Some(old.version()),
            |commit| commit(),
        )
        .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = source.clone();
    let task = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut channel = server.privacy_accept(stream).await.unwrap();
        let bytes = channel.recv().await.unwrap();
        let Some((_, AccountHistoryFrame::SessionRequest { request_id, .. })) =
            AccountHistoryFrame::decode_versioned(&bytes)
        else {
            panic!("expected pooled request")
        };
        for frame in [
            AccountHistoryFrame::SessionReady { request_id },
            AccountHistoryFrame::DocumentHeader {
                body: serde_json::to_vec(&next).unwrap(),
            },
            AccountHistoryFrame::DocumentChunk {
                bytes: b"new incomplete".to_vec(),
            },
        ] {
            channel
                .send(&frame.encode_version(AccountSyncVersion::V2).unwrap())
                .await
                .unwrap();
        }
    });
    let peer = PeerRecord {
        public: source.identity.public(),
        addr: address,
        name: "source".into(),
        post_office: false,
        routes: Vec::new(),
        account_id: Some(account.account_id()),
        last_seen: std::time::Instant::now(),
    };
    let mut cursor = sync::DocumentSyncCursor::default();
    assert!(
        target
            .pull_account_documents_page(&peer, &mut cursor)
            .await
            .is_err()
    );
    assert_eq!(
        target.account_document(&key()).unwrap().unwrap().payload(),
        b"old"
    );
    assert!(!cursor.up_to_date);
    task.await.unwrap();
}
#[tokio::test]
async fn existing_bounded_account_worker_converges_documents_without_a_new_daemon() {
    use crate::{discovery::Announce, node::account_devices::AccountDevice};
    use tokio::net::TcpListener;
    let dir = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let source = node(&dir.path().join("source"), &account);
    let target = node(&dir.path().join("target"), &account);
    for (a, b) in [(&source, &target), (&target, &source)] {
        a.account_devices
            .lock()
            .unwrap()
            .insert(AccountDevice {
                public: b.identity.public(),
                certificate: account.certify(&b.identity.public().ed25519_pub),
            })
            .unwrap();
    }
    source
        .put_account_document_if(
            key(),
            b"autonomous private draft".to_vec(),
            None,
            |commit| commit(),
        )
        .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    target.roster.lock().unwrap().update(
        &Announce::new_with_account(&source.identity, &account, "source", address.port()),
        address.ip(),
        &target.user_id(),
    );
    let server = tokio::spawn(source.clone().run_accept_loop(listener));
    let worker = tokio::spawn(target.clone().run_account_history_loop());
    tokio::time::timeout(std::time::Duration::from_secs(8), async {
        loop {
            if target.account_document(&key()).unwrap().is_some() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("existing worker imports document");
    assert_eq!(
        target.account_document(&key()).unwrap().unwrap().payload(),
        b"autonomous private draft"
    );
    worker.abort();
    assert!(worker.await.unwrap_err().is_cancelled());
    server.abort();
    let _ = server.await;
}
#[tokio::test]
async fn document_pre_ack_close_preserves_history_and_retries_only_with_session_ready() {
    use crate::{
        discovery::roster::PeerRecord,
        node::{
            account_devices::AccountDevice,
            account_sync_wire::{AccountHistoryFrame, AccountSessionRequest, AccountSyncVersion},
        },
    };
    use tokio::net::TcpListener;
    let dir = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let source = node(&dir.path().join("source"), &account);
    let target = node(&dir.path().join("target"), &account);
    for (a, b) in [(&source, &target), (&target, &source)] {
        a.account_devices
            .lock()
            .unwrap()
            .insert(AccountDevice {
                public: b.identity.public(),
                certificate: account.certify(&b.identity.public().ed25519_pub),
            })
            .unwrap();
    }
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = source.clone();
    let task = tokio::spawn(async move {
        let mut probes = 0;
        loop {
            let (stream, _) = listener.accept().await.unwrap();
            let mut channel = server.privacy_accept(stream).await.unwrap();
            let bytes = channel.recv().await.unwrap();
            let (_, frame) = AccountHistoryFrame::decode_versioned(&bytes).unwrap();
            match frame {
                AccountHistoryFrame::SessionRequest { request, .. } => {
                    if probes < 2 {
                        assert!(matches!(request, AccountSessionRequest::Documents { .. }));
                    } else {
                        assert!(matches!(request, AccountSessionRequest::History { .. }));
                    }
                    probes += 1;
                }
                AccountHistoryFrame::Request {
                    account_id,
                    cursor,
                    known_digest,
                    wanted,
                    ..
                } => {
                    assert_eq!(probes, 3);
                    server
                        .serve_account_history(
                            &mut channel,
                            AccountSyncVersion::V2,
                            &account_id,
                            cursor,
                            known_digest,
                            wanted,
                        )
                        .await;
                    drop(channel);
                    // History has now installed its one-shot cooldown. The
                    // next Draft request still has to negotiate and complete.
                    let (stream, _) = listener.accept().await.unwrap();
                    let channel = server.privacy_accept(stream).await.unwrap();
                    server.serve_connection(channel).await;
                    return;
                }
                _ => panic!("unexpected old-client frame"),
            }
        }
    });
    let peer = PeerRecord {
        public: source.identity.public(),
        addr: address,
        name: "source".into(),
        post_office: false,
        routes: Vec::new(),
        account_id: Some(account.account_id()),
        last_seen: std::time::Instant::now(),
    };
    let mut cursor = sync::DocumentSyncCursor::for_domain(AccountDocumentDomain::Draft);
    assert!(
        target
            .pull_account_documents_page(&peer, &mut cursor)
            .await
            .is_err()
    );
    assert!(!cursor.requires_upgrade);
    assert!(cursor.retry_at.is_some());
    assert!(cursor.error.as_deref().unwrap().contains("interrupted"));
    target
        .pull_account_documents_page(&peer, &mut cursor)
        .await
        .unwrap();
    let mut exchange = target
        .begin_account_exchange(
            &peer,
            AccountSyncVersion::V2,
            AccountHistoryFrame::Request {
                version: 2,
                account_id: account.account_id(),
                cursor: None,
                known_digest: [0; 32],
                wanted: target.device_sync_policy(),
            },
        )
        .await
        .unwrap();
    let mut completed = false;
    for _ in 0..10 {
        let bytes = exchange.recv().await.unwrap();
        if matches!(
            AccountHistoryFrame::decode_versioned(&bytes),
            Some((_, AccountHistoryFrame::Complete { .. }))
        ) {
            completed = true;
            break;
        }
    }
    assert!(completed);
    drop(exchange);
    let endpoint = target.peer_endpoint_key(address, &peer.public);
    assert!(!target.sessions.account_capability_due(&endpoint));
    source
        .put_account_document_if(key(), b"recovered draft".to_vec(), None, |commit| commit())
        .unwrap();
    cursor.retry_at = None;
    target
        .pull_account_documents_page(&peer, &mut cursor)
        .await
        .unwrap();
    assert!(target.sessions.account_capability_due(&endpoint));
    assert_eq!(
        target.account_document(&key()).unwrap().unwrap().payload(),
        b"recovered draft"
    );
    target.sessions.clear();
    task.await.unwrap();
}
#[test]
fn absent_delete_and_concurrent_create_converge_without_stale_resurrection() {
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let mut left =
        AccountDocumentStore::open(a.path(), "pw", &account.public().ed25519_pub).unwrap();
    let mut right =
        AccountDocumentStore::open(b.path(), "pw", &account.public().ed25519_pub).unwrap();
    let created = left
        .put(&account, "1".repeat(32), key(), b"concurrent", None, false)
        .unwrap();
    let removed = right
        .put(&account, "f".repeat(32), key(), &[], None, true)
        .unwrap();
    left.merge(removed.clone(), &[]).unwrap();
    right.merge(created.clone(), b"concurrent").unwrap();
    assert_eq!(left.meta(&key()), right.meta(&key()));
    assert!(
        left.put(
            &account,
            "1".repeat(32),
            key(),
            b"stale",
            Some(&created.version()),
            false
        )
        .is_err()
    );
    assert!(left.get(&key()).unwrap().is_none());
    assert_eq!(
        left.digest(AccountDocumentDomain::Draft),
        right.digest(AccountDocumentDomain::Draft)
    );
}
#[tokio::test]
async fn policy_off_on_while_payload_is_inflight_denies_document_commit() {
    use crate::{
        discovery::roster::PeerRecord,
        node::{
            account_devices::AccountDevice,
            account_sync_wire::{AccountHistoryFrame, AccountSyncVersion},
        },
    };
    use tokio::net::TcpListener;
    let dir = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let source = node(&dir.path().join("source"), &account);
    let target = node(&dir.path().join("target"), &account);
    for (a, b) in [(&source, &target), (&target, &source)] {
        a.account_devices
            .lock()
            .unwrap()
            .insert(AccountDevice {
                public: b.identity.public(),
                certificate: account.certify(&b.identity.public().ed25519_pub),
            })
            .unwrap();
    }
    let meta = source
        .put_account_document_if(key(), b"inflight".to_vec(), None, |commit| commit())
        .unwrap();
    let digest = source
        .account_documents
        .lock()
        .unwrap()
        .digest(AccountDocumentDomain::Draft);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = source.clone();
    let (sent, received) = tokio::sync::oneshot::channel();
    let (release, released) = tokio::sync::oneshot::channel();
    let task = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut channel = server.privacy_accept(stream).await.unwrap();
        let bytes = channel.recv().await.unwrap();
        let Some((_, AccountHistoryFrame::SessionRequest { request_id, .. })) =
            AccountHistoryFrame::decode_versioned(&bytes)
        else {
            panic!("expected session request")
        };
        for frame in [
            AccountHistoryFrame::SessionReady { request_id },
            AccountHistoryFrame::DocumentHeader {
                body: serde_json::to_vec(&meta).unwrap(),
            },
        ] {
            channel
                .send(&frame.encode_version(AccountSyncVersion::V2).unwrap())
                .await
                .unwrap();
        }
        sent.send(()).unwrap();
        released.await.unwrap();
        for frame in [
            AccountHistoryFrame::DocumentChunk {
                bytes: b"inflight".to_vec(),
            },
            AccountHistoryFrame::DocumentsComplete {
                body: serde_json::to_vec(&wire::DocumentComplete {
                    device_info: false,
                    private_notes: true,
                    call_history: true,
                    recall_agreement: false,
                    enabled: true,
                    domain: AccountDocumentDomain::Draft,
                    next: None,
                    digest,
                    operation: None,
                })
                .unwrap(),
            },
        ] {
            let _ = channel
                .send(&frame.encode_version(AccountSyncVersion::V2).unwrap())
                .await;
        }
    });
    let peer = PeerRecord {
        public: source.identity.public(),
        addr: address,
        name: "source".into(),
        post_office: false,
        routes: Vec::new(),
        account_id: Some(account.account_id()),
        last_seen: std::time::Instant::now(),
    };
    let pulling = target.clone();
    let client = tokio::spawn(async move {
        pulling
            .pull_account_documents_page(&peer, &mut sync::DocumentSyncCursor::default())
            .await
    });
    received.await.unwrap();
    target
        .set_device_sync_category(SyncCategory::History, false)
        .unwrap();
    target
        .set_device_sync_category(SyncCategory::History, true)
        .unwrap();
    release.send(()).unwrap();
    assert!(client.await.unwrap().is_err());
    assert!(target.account_document(&key()).unwrap().is_none());
    task.await.unwrap();
}
#[test]
fn equal_revision_and_writer_use_content_hash_as_the_only_value_tie_break() {
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let mut left =
        AccountDocumentStore::open(a.path(), "pw", &account.public().ed25519_pub).unwrap();
    let mut right =
        AccountDocumentStore::open(b.path(), "pw", &account.public().ed25519_pub).unwrap();
    let first = AccountDocumentMeta::new(&account, "a".repeat(32), key(), 77, b"one", false);
    let second = AccountDocumentMeta::new(&account, "a".repeat(32), key(), 77, b"two", false);
    left.merge(first.clone(), b"one").unwrap();
    left.merge(second.clone(), b"two").unwrap();
    right.merge(second.clone(), b"two").unwrap();
    right.merge(first.clone(), b"one").unwrap();
    let winner = if first.content_hash > second.content_hash {
        first
    } else {
        second
    };
    assert_eq!(left.meta(&key()).unwrap().version(), winner.version());
    assert_eq!(left.meta(&key()), right.meta(&key()));
    assert_eq!(
        left.digest(AccountDocumentDomain::Draft),
        right.digest(AccountDocumentDomain::Draft)
    );
}

#[tokio::test]
async fn private_dm_reaction_catches_up_through_a_third_certified_device() {
    use crate::node::account_devices::AccountDevice;
    let dir = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let source = node(&dir.path().join("reaction-source"), &account);
    let relay = node(&dir.path().join("reaction-relay"), &account);
    let fresh = node(&dir.path().join("reaction-fresh"), &account);
    for a in [&source, &relay, &fresh] {
        for b in [&source, &relay, &fresh] {
            a.account_devices
                .lock()
                .unwrap()
                .insert(AccountDevice {
                    public: b.identity.public(),
                    certificate: account.certify(&b.identity.public().ed25519_pub),
                })
                .unwrap();
        }
    }
    let peer_account = Account::generate().account_id();
    let target = crate::eventlog::EventId::new([42; 32]);
    source
        .react_to_account(&peer_account, target, "👍", false)
        .await
        .unwrap();
    let expected = source.account_reactions(&peer_account).unwrap();
    assert_eq!(expected.len(), 1);
    for (from, to) in [(&source, &relay), (&relay, &fresh)] {
        pull_document_cycle(from, to, &account).await;
    }
    assert_eq!(
        fresh.account_reactions(&peer_account).unwrap(),
        expected,
        "a newly linked device must recover old reactions from any certified sibling"
    );
    assert!(
        fresh.account_history_revision() > 0,
        "a committed remote control must invalidate already-open history and reaction views"
    );
    let revision = fresh.account_history_revision();
    pull_document_cycle(&source, &fresh, &account).await;
    assert_eq!(
        fresh.account_history_revision(),
        revision,
        "duplicate witnessed controls must not trigger reload loops"
    );
}

pub(in crate::node) async fn pull_document_cycle(
    from: &std::sync::Arc<Node>,
    to: &std::sync::Arc<Node>,
    account: &Account,
) {
    use crate::{discovery::roster::PeerRecord, node::account_devices::AccountDevice};
    use std::{sync::Arc, time::Instant};
    use tokio::net::TcpListener;
    for (a, b) in [(from, to), (to, from)] {
        a.account_devices
            .lock()
            .unwrap()
            .insert(AccountDevice {
                public: b.identity.public(),
                certificate: account.certify(&b.identity.public().ed25519_pub),
            })
            .unwrap();
    }
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let serving = Arc::clone(from);
    let task = tokio::spawn(async move { Box::pin(serving.run_accept_loop(listener)).await });
    let peer = PeerRecord {
        public: from.identity.public(),
        addr: address,
        name: "source".into(),
        account_id: Some(account.account_id()),
        last_seen: Instant::now(),
        post_office: false,
        routes: Vec::new(),
    };
    let mut cursor = sync::DocumentSyncCursor::default();
    for _ in 0..super::DOMAIN_COUNT * 4 {
        to.pull_account_documents_page(&peer, &mut cursor)
            .await
            .unwrap();
        if !cursor.pending {
            break;
        }
    }
    assert!(
        !cursor.pending,
        "document sync did not finish its first cycle"
    );
    task.abort();
    let _ = task.await;
}

#[tokio::test]
async fn call_history_sync_uses_certified_sibling_history_exchange() {
    let dir = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let source = node(&dir.path().join("source"), &account);
    let sibling = node(&dir.path().join("sibling"), &account);
    let mut activity = super::CallActivity::default();
    sibling.refresh_call_activity(&mut activity);
    assert!(activity.clocks().is_empty());
    let peer = Account::generate().account_id();
    let key = AccountDocumentKey::CallHistory {
        floor: None,
        peer_account: peer.clone(),
        started_ms: 42,
        call_id: "call-1".into(),
    };
    let payload = br#"{"outgoing":true,"video":true,"outcome":"completed","seconds":8}"#;
    source
        .put_account_document_if(key, payload.to_vec(), None, |commit| commit())
        .unwrap();
    pull_document_cycle(&source, &sibling, &account).await;
    let body_reads = || sibling.account_documents.lock().unwrap().body_read_count();
    let before = body_reads();
    sibling.refresh_call_activity(&mut activity);
    assert_eq!(activity.clocks().get(&peer), Some(&42));
    sibling.refresh_call_activity(&mut activity);
    assert_eq!(body_reads(), before);
    assert!(
        sibling
            .contact_history_account_ids(&[])
            .unwrap()
            .contains(&peer)
    );
    assert_eq!(
        sibling.recent_call_documents(&peer, 1, 0).unwrap()[0].payload(),
        payload
    );
}

#[tokio::test]
async fn private_dm_recall_catches_up_before_a_late_original_message() {
    use crate::node::{
        BackfillRecord, DmEnvelope, MessageBody, conversation::account_conversation_id,
        node::now_millis,
    };
    let dir = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let source = node(&dir.path().join("recall-source"), &account);
    let fresh = node(&dir.path().join("recall-fresh"), &account);
    let peer = Account::generate().account_id();
    let target = [43; 32];
    let wall = now_millis();
    let conv = account_conversation_id(&account.account_id(), &peer);
    let envelope = DmEnvelope::new(
        account.account_id(),
        peer.clone(),
        target,
        MessageBody::new(b"recalled private body".to_vec(), None).encode(),
    )
    .encode();
    source
        .sentlog
        .lock()
        .unwrap()
        .record(conv, 1, wall, &envelope)
        .unwrap();
    source
        .recall_account(&peer, crate::eventlog::EventId::new(target))
        .await
        .unwrap();
    pull_document_cycle(&source, &fresh, &account).await;
    fresh
        .import_account_backfill(&[BackfillRecord {
            conv: *conv.as_bytes(),
            from: account.account_id(),
            wall_clock: wall,
            event_id: target,
            plaintext: envelope,
        }])
        .unwrap();
    assert!(
        fresh
            .account_history(&peer, 10)
            .unwrap()
            .iter()
            .all(|m| m.id != crate::eventlog::EventId::new(target) || m.recalled),
        "catch-up must never show the late recalled plaintext"
    );
}

#[tokio::test]
async fn private_peer_reaction_witness_reaches_an_offline_linked_device() {
    use crate::{
        discovery::Announce,
        eventlog::{Event, EventId, EventKind},
        node::{ReactionEnvelope, conversation::dm_conversation_id, test_support::node_with_files},
    };
    let dir = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let actor_account = Account::generate();
    let actor = DeviceIdentity::generate();
    let observer_identity = DeviceIdentity::generate();
    let proof = Announce::new_with_account(&actor, &actor_account, "peer", 9);
    let path = dir.path().join("observer");
    std::fs::create_dir_all(&path).unwrap();
    let (observer, _, _) = node_with_files(
        &path,
        observer_identity,
        Account::from_secret_bytes(account.secret_bytes()),
        &proof,
    );
    let fresh = node(&dir.path().join("offline-fresh"), &account);
    let conv = dm_conversation_id(&observer.identity.public(), &actor.public());
    let target = EventId::new([44; 32]);
    let env = ReactionEnvelope::new(
        actor_account.account_id(),
        account.account_id(),
        *target.as_bytes(),
        "👍".into(),
        false,
    );
    let event = Event::new(
        &actor,
        conv,
        1,
        vec![],
        1,
        10,
        EventKind::React,
        crate::dm::seal(
            &actor,
            &observer.identity.public().x25519_pub,
            &env.encode(),
        )
        .unwrap(),
    );
    observer.log.lock().unwrap().append(event).unwrap();
    observer
        .account_documents
        .lock()
        .unwrap()
        .fail_index_for_test(true);
    assert!(observer.project_private_dm_controls(conv).is_err());
    assert!(
        observer
            .account_documents(AccountDocumentDomain::DmReaction, None, 64)
            .unwrap()
            .items
            .is_empty()
    );
    observer
        .account_documents
        .lock()
        .unwrap()
        .fail_index_for_test(false);
    observer.emit_new_messages(conv);
    pull_document_cycle(&observer, &fresh, &account).await;
    let got = fresh
        .account_reactions(&actor_account.account_id())
        .unwrap();
    assert_eq!(
        got.len(),
        1,
        "verified peer controls must reach a different device key through private account catch-up"
    );
    assert_eq!(got[0].who, vec![actor_account.account_id()]);
}

#[test]
fn private_control_original_order_removal_and_generic_write_guards() {
    use crate::{eventlog::EventId, node::reaction::ReactionPayload};
    let dir = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let source = node(dir.path(), &account);
    let peer = Account::generate().account_id();
    let target = EventId::new([45; 32]);
    let action = |remove| ReactionPayload {
        target,
        emoji: "👍".into(),
        remove,
    };
    source
        .publish_own_account_reaction(&peer, 20, &action(true))
        .unwrap();
    source
        .publish_own_account_reaction(&peer, 10, &action(false))
        .unwrap();
    source
        .publish_own_account_reaction(&peer, 20, &action(false))
        .unwrap();
    assert!(
        source.account_reactions(&peer).unwrap().is_empty(),
        "late/tied adds cannot resurrect a removal"
    );
    let key = AccountDocumentKey::DmReaction {
        peer_account: peer.clone(),
        target: target.to_hex(),
        actor_account: account.account_id(),
        emoji: "👍".into(),
    };
    let version = source.account_document_meta(&key).unwrap().version();
    let history_revision = source.account_history_revision();
    assert!(
        source
            .put_account_document_if(key.clone(), vec![], Some(version.clone()), |c| c())
            .is_err()
    );
    assert!(
        source
            .remove_account_document_if(key, Some(version), |c| c())
            .is_err()
    );
    let key = AccountDocumentKey::DmRecall {
        peer_account: peer,
        target: target.to_hex(),
        actor_account: account.account_id(),
    };
    assert!(
        source
            .put_account_document_if(key.clone(), vec![], None, |c| c())
            .is_err()
    );
    assert!(
        source
            .remove_account_document_if(key, None, |c| c())
            .is_err()
    );
    assert_eq!(
        source.account_history_revision(),
        history_revision,
        "rejected generic controls must not invalidate history"
    );
}

#[tokio::test]
async fn accepted_own_recall_retries_a_failed_document_commit_after_the_window() {
    use crate::node::{
        DmEnvelope, MessageBody, conversation::account_conversation_id, node::now_millis,
        recall::RECALL_WINDOW_MS,
    };
    let dir = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let source = node(dir.path(), &account);
    let peer = Account::generate().account_id();
    let target = crate::eventlog::EventId::new([46; 32]);
    let wall = now_millis() - RECALL_WINDOW_MS - 1;
    let conv = account_conversation_id(&account.account_id(), &peer);
    let envelope = DmEnvelope::new(
        account.account_id(),
        peer.clone(),
        *target.as_bytes(),
        MessageBody::new(b"previously accepted recall".to_vec(), None).encode(),
    )
    .encode();
    source
        .sentlog
        .lock()
        .unwrap()
        .record(conv, 1, wall, &envelope)
        .unwrap();
    assert!(
        source.recall_account(&peer, target).await.is_err(),
        "an unaccepted late recall stays forbidden"
    );
    source
        .recalls
        .lock()
        .unwrap()
        .record(conv, target, wall)
        .unwrap();
    source
        .account_documents
        .lock()
        .unwrap()
        .fail_index_for_test(true);
    assert!(source.recall_account(&peer, target).await.is_err());
    source
        .account_documents
        .lock()
        .unwrap()
        .fail_index_for_test(false);
    source.recall_account(&peer, target).await.expect(
        "previously accepted durable recall must repair its private document even after the window",
    );
    assert_eq!(
        source.private_dm_recall_claims(&peer),
        vec![(target, account.account_id())]
    );
}

#[tokio::test]
async fn private_controls_obey_history_policy_survive_restart_and_reject_another_root() {
    let dir = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let source = node(&dir.path().join("policy-source"), &account);
    let path = dir.path().join("policy-fresh");
    let fresh = node(&path, &account);
    let peer = Account::generate().account_id();
    let target = crate::eventlog::EventId::new([47; 32]);
    source
        .react_to_account(&peer, target, "👍", false)
        .await
        .unwrap();
    source
        .set_device_sync_category(SyncCategory::History, false)
        .unwrap();
    pull_document_cycle(&source, &fresh, &account).await;
    assert!(fresh.account_reactions(&peer).unwrap().is_empty());
    source
        .set_device_sync_category(SyncCategory::History, true)
        .unwrap();
    pull_document_cycle(&source, &fresh, &account).await;
    let expected = source.account_reactions(&peer).unwrap();
    assert_eq!(fresh.account_reactions(&peer).unwrap(), expected);
    let key = AccountDocumentKey::DmReaction {
        peer_account: peer.clone(),
        target: target.to_hex(),
        actor_account: account.account_id(),
        emoji: "👍".into(),
    };
    let doc = source.account_document(&key).unwrap().unwrap();
    let foreign = node(&dir.path().join("foreign-root"), &Account::generate());
    assert!(
        foreign
            .account_documents
            .lock()
            .unwrap()
            .merge(doc.meta.clone(), doc.payload())
            .is_err()
    );
    let identity = fresh.identity.secret_bytes();
    drop(fresh);
    let reopened = node_with_identity(
        &path,
        &account,
        DeviceIdentity::from_secret_bytes(identity.0, identity.1),
    );
    assert_eq!(reopened.account_reactions(&peer).unwrap(), expected);
    source
        .react_to_account(&peer, target, "👍", true)
        .await
        .unwrap();
    pull_document_cycle(&source, &reopened, &account).await;
    assert!(reopened.account_reactions(&peer).unwrap().is_empty());
    assert!(
        !reopened
            .account_documents
            .lock()
            .unwrap()
            .merge(doc.meta.clone(), doc.payload())
            .unwrap(),
        "an old witnessed add cannot overtake the later removal"
    );
    assert!(reopened.account_reactions(&peer).unwrap().is_empty());
}

#[test]
fn private_legacy_control_import_is_explicit_and_bound_to_the_kept_root() {
    use crate::node::{
        DmEnvelope, MessageBody, conversation::account_conversation_id, reaction::ReactionPayload,
    };
    let dir = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let source = node(dir.path(), &account);
    let peer_account = Account::generate();
    let peer = peer_account.account_id();
    let target = crate::eventlog::EventId::new([48; 32]);
    let conv = account_conversation_id(&account.account_id(), &peer);
    let env = DmEnvelope::new(
        account.account_id(),
        peer.clone(),
        *target.as_bytes(),
        MessageBody::new(b"kept source".to_vec(), None).encode(),
    )
    .encode();
    source
        .sentlog
        .lock()
        .unwrap()
        .record(conv, 1, 10, &env)
        .unwrap();
    source
        .my_dm_reactions
        .lock()
        .unwrap()
        .record(
            conv,
            11,
            ReactionPayload {
                target,
                emoji: "👍".into(),
                remove: false,
            },
        )
        .unwrap();
    source
        .recalls
        .lock()
        .unwrap()
        .record(conv, target, 10)
        .unwrap();
    assert!(
        source
            .account_documents(AccountDocumentDomain::DmReaction, None, 64)
            .unwrap()
            .items
            .is_empty()
    );
    source.publish_legacy_account_controls().unwrap();
    assert_eq!(
        source
            .account_documents(AccountDocumentDomain::DmReaction, None, 64)
            .unwrap()
            .items
            .len(),
        1
    );
    assert_eq!(
        source.private_dm_recall_claims(&peer),
        vec![(target, account.account_id())]
    );
    drop(source);
    let adopted = node(&dir.path().join("adopted"), &peer_account);
    // This account was the old sender's peer: the conversation hash is symmetric.
    // Keep the old unscoped cache and old send route without relabelling either.
    adopted
        .sentlog
        .lock()
        .unwrap()
        .record(conv, 1, 10, &env)
        .unwrap();
    adopted
        .recalls
        .lock()
        .unwrap()
        .record(conv, target, 10)
        .unwrap();
    assert!(
        adopted
            .account_documents(AccountDocumentDomain::DmReaction, None, 64)
            .unwrap()
            .items
            .is_empty()
    );
    adopted.publish_legacy_account_controls().unwrap();
    assert!(
        adopted
            .account_documents(AccountDocumentDomain::DmRecall, None, 64)
            .unwrap()
            .items
            .is_empty(),
        "old unscoped RecallLog cannot acquire another root through a mismatched retained route"
    );
}

#[test]
fn private_peer_control_ingress_rejects_wrong_actor_and_unrelated_route() {
    use crate::{
        discovery::Announce,
        eventlog::{Event, EventKind},
        node::{ReactionEnvelope, conversation::dm_conversation_id, test_support::node_with_files},
    };
    let dir = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let actor_account = Account::generate();
    let actor = DeviceIdentity::generate();
    let identity = DeviceIdentity::generate();
    let proof = Announce::new_with_account(&actor, &actor_account, "peer", 9);
    let (observer, _, _) = node_with_files(
        dir.path(),
        identity,
        Account::from_secret_bytes(account.secret_bytes()),
        &proof,
    );
    let conv = dm_conversation_id(&observer.identity.public(), &actor.public());
    let target = [49; 32];
    for (index, (sender, recipient)) in [
        (Account::generate().account_id(), account.account_id()),
        (actor_account.account_id(), Account::generate().account_id()),
    ]
    .into_iter()
    .enumerate()
    {
        let env = ReactionEnvelope::new(sender, recipient, target, "👍".into(), false);
        let event = Event::new(
            &actor,
            conv,
            index as u64 + 1,
            vec![],
            index as u64 + 1,
            10,
            EventKind::React,
            crate::dm::seal(
                &actor,
                &observer.identity.public().x25519_pub,
                &env.encode(),
            )
            .unwrap(),
        );
        observer.log.lock().unwrap().append(event).unwrap();
    }
    observer.emit_new_messages(conv);
    assert!(
        observer
            .account_documents(AccountDocumentDomain::DmReaction, None, 64)
            .unwrap()
            .items
            .is_empty()
    );
    assert!(
        observer
            .account_reactions(&actor_account.account_id())
            .unwrap()
            .is_empty()
    );
}

#[test]
fn private_control_request_versions_keep_legacy_domains_unchanged() {
    use wire::DocumentRequest;
    for (domain, version, accepted) in [
        (AccountDocumentDomain::Draft, 1, true),
        (AccountDocumentDomain::AvatarOverride, 1, true),
        (AccountDocumentDomain::DmReaction, 1, false),
        (AccountDocumentDomain::DmReaction, 2, true),
        (AccountDocumentDomain::DmRecall, 2, true),
        (AccountDocumentDomain::ChannelCustody, 1, false),
        (AccountDocumentDomain::ChannelCustody, 2, false),
        (AccountDocumentDomain::ChannelCustody, 3, true),
        (AccountDocumentDomain::GroupInventory, 1, false),
        (AccountDocumentDomain::GroupInventory, 2, false),
        (AccountDocumentDomain::GroupInventory, 3, false),
        (AccountDocumentDomain::GroupInventory, 4, true),
        (AccountDocumentDomain::GroupInventory, 5, false),
        (AccountDocumentDomain::GroupControl, 1, false),
        (AccountDocumentDomain::GroupControl, 2, false),
        (AccountDocumentDomain::GroupControl, 3, false),
        (AccountDocumentDomain::GroupControl, 4, false),
        (AccountDocumentDomain::GroupControl, 5, true),
        (AccountDocumentDomain::DeviceInfo, 9, false),
        (AccountDocumentDomain::DeviceInfo, 10, true),
        (AccountDocumentDomain::DeviceInfo, 11, false),
        (AccountDocumentDomain::Draft, 4, false),
    ] {
        let request = DocumentRequest {
            version,
            domain,
            account_id: "a".repeat(32),
            after: None,
            known_digest: [0; 32],
            operation: None,
        };
        assert_eq!(
            DocumentRequest::decode(&request.encode()).is_some(),
            accepted
        );
    }
}

async fn assert_optional_close_retry(
    target: &std::sync::Arc<Node>,
    peer: &crate::discovery::roster::PeerRecord,
    domain: AccountDocumentDomain,
) {
    use crate::node::account_sync::DocumentCheckpoint;
    use std::time::Instant;
    let mut optional = DocumentCheckpoint::from(sync::DocumentSyncCursor::optional());
    optional.domain = domain as usize;
    let started = Instant::now();
    assert!(optional.pull_page(target, peer).await.is_err());
    assert!(optional.pending && !optional.requires_upgrade);
    assert_eq!(optional.domain, domain as usize);
    let delay = std::time::Duration::from_millis(250);
    assert!((started + delay..=Instant::now() + delay).contains(&optional.retry_at.unwrap()));
    assert!(!optional.begin_refresh());
    optional.retry_at = Some(Instant::now());
    assert!(optional.pull_page(target, peer).await.is_err());
    assert!(optional.status(target.device_sync_policy()).2);
}

#[tokio::test]
async fn unsupported_control_domains_do_not_pause_legacy_draft_updates() {
    use crate::{
        discovery::roster::PeerRecord,
        node::{
            account_devices::AccountDevice,
            account_sync_wire::{AccountHistoryFrame, AccountSessionRequest, AccountSyncVersion},
        },
    };
    use std::time::Instant;
    use tokio::net::TcpListener;
    let dir = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let source = node(&dir.path().join("old-source"), &account);
    let target = node(&dir.path().join("new-target"), &account);
    for (a, b) in [(&source, &target), (&target, &source)] {
        a.account_devices
            .lock()
            .unwrap()
            .insert(AccountDevice {
                public: b.identity.public(),
                certificate: account.certify(&b.identity.public().ed25519_pub),
            })
            .unwrap();
    }
    let old = source
        .put_account_document_if(key(), b"before probe".to_vec(), None, |c| c())
        .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let serving = source.clone();
    let task = tokio::spawn(async move {
        loop {
            let (stream, _) = listener.accept().await.unwrap();
            let server = serving.clone();
            tokio::spawn(async move {
                let mut channel = server.privacy_accept(stream).await.unwrap();
                while let Ok(bytes) = channel.recv().await {
                    let Some((
                        _,
                        AccountHistoryFrame::SessionRequest {
                            request_id,
                            request: AccountSessionRequest::Documents { body },
                        },
                    )) = AccountHistoryFrame::decode_versioned(&bytes)
                    else {
                        break;
                    };
                    let request: wire::DocumentRequest = serde_json::from_slice(&body).unwrap();
                    if request.version != 1 {
                        break;
                    }
                    if channel
                        .send(
                            &AccountHistoryFrame::SessionReady { request_id }
                                .encode_version(AccountSyncVersion::V2)
                                .unwrap(),
                        )
                        .await
                        .is_err()
                    {
                        break;
                    }
                    if !server.serve_account_documents(&mut channel, request).await {
                        break;
                    }
                }
            });
        }
    });
    let peer = PeerRecord {
        public: source.identity.public(),
        addr: address,
        name: "old source".into(),
        account_id: Some(account.account_id()),
        last_seen: Instant::now(),
        post_office: false,
        routes: vec![],
    };
    assert_optional_close_retry(&target, &peer, AccountDocumentDomain::DmReaction).await;
    let mut cursor = sync::DocumentSyncCursor::for_domain(AccountDocumentDomain::DmReaction);
    assert!(
        target
            .pull_account_documents_page(&peer, &mut cursor)
            .await
            .is_err()
    );
    assert!(
        cursor.requires_upgrade,
        "the optional new-domain close needs an upgrade hint"
    );
    source
        .put_account_document_if(key(), b"after probe".to_vec(), Some(old.version()), |c| c())
        .unwrap();
    for _ in 0..2 {
        target
            .pull_account_documents_page(&peer, &mut cursor)
            .await
            .unwrap();
    }
    assert_eq!(
        target.account_document(&key()).unwrap().unwrap().payload(),
        b"after probe",
        "legacy domains must keep converging during optional control cooldown"
    );
    assert!(cursor.requires_upgrade);
    task.abort();
    let _ = task.await;
}

#[tokio::test]
async fn unsupported_channel_custody_cooldown_does_not_hide_legacy_document_failure() {
    use crate::{discovery::roster::PeerRecord, node::account_devices::AccountDevice};
    use std::time::Instant;
    use tokio::net::TcpListener;
    let directory = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let source = node(&directory.path().join("legacy"), &account);
    let target = node(&directory.path().join("target"), &account);
    for (owner, sibling) in [(&source, &target), (&target, &source)] {
        owner
            .account_devices
            .lock()
            .unwrap()
            .insert(AccountDevice {
                public: sibling.identity.public(),
                certificate: account.certify(&sibling.identity.public().ed25519_pub),
            })
            .unwrap();
    }
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let serving = source.clone();
    let server = tokio::spawn(async move {
        loop {
            let (stream, _) = listener.accept().await.unwrap();
            let owner = serving.clone();
            tokio::spawn(async move {
                let mut connection = owner.privacy_accept(stream).await.unwrap();
                // Reject every negotiated document page before acknowledgement.
                let _ = connection.recv().await;
            });
        }
    });
    let peer = PeerRecord {
        public: source.identity.public(),
        addr: address,
        name: "history-only legacy sibling".into(),
        account_id: Some(account.account_id()),
        last_seen: Instant::now(),
        post_office: false,
        routes: vec![],
    };
    let mut cursor = sync::DocumentSyncCursor::for_domain(AccountDocumentDomain::ChannelCustody);
    assert!(
        target
            .pull_account_documents_page(&peer, &mut cursor)
            .await
            .is_err()
    );
    assert!(
        cursor.pending,
        "optional rejection must still try older domains"
    );
    assert_eq!(cursor.domain, AccountDocumentDomain::Draft as usize);
    assert!(
        target
            .pull_account_documents_page(&peer, &mut cursor)
            .await
            .is_err()
    );
    assert!(
        !cursor.pending,
        "an unrelated optional cooldown must not keep failed legacy work pending"
    );
    assert!(cursor.status(target.device_sync_policy()).2);
    target
        .pull_account_documents_page(&peer, &mut cursor)
        .await
        .unwrap();
    assert!(
        !cursor.pending,
        "the retry cooldown must allow history to settle"
    );
    server.abort();
    let _ = server.await;
}

#[tokio::test]
async fn unsupported_channel_custody_does_not_pause_v2_controls_or_legacy_drafts() {
    use crate::{
        discovery::roster::PeerRecord,
        node::{
            account_devices::AccountDevice,
            account_sync_wire::{AccountHistoryFrame, AccountSessionRequest, AccountSyncVersion},
        },
    };
    use std::time::Instant;
    use tokio::net::TcpListener;
    let dir = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let source = node(&dir.path().join("old-source"), &account);
    let target = node(&dir.path().join("new-target"), &account);
    for (a, b) in [(&source, &target), (&target, &source)] {
        a.account_devices
            .lock()
            .unwrap()
            .insert(AccountDevice {
                public: b.identity.public(),
                certificate: account.certify(&b.identity.public().ed25519_pub),
            })
            .unwrap();
    }
    let old = source
        .put_account_document_if(key(), b"before probe".to_vec(), None, |c| c())
        .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let serving = source.clone();
    let task = tokio::spawn(async move {
        loop {
            let (stream, _) = listener.accept().await.unwrap();
            let server = serving.clone();
            tokio::spawn(async move {
                let mut channel = server.privacy_accept(stream).await.unwrap();
                while let Ok(bytes) = channel.recv().await {
                    let Some((
                        _,
                        AccountHistoryFrame::SessionRequest {
                            request_id,
                            request: AccountSessionRequest::Documents { body },
                        },
                    )) = AccountHistoryFrame::decode_versioned(&bytes)
                    else {
                        break;
                    };
                    let request: wire::DocumentRequest = serde_json::from_slice(&body).unwrap();
                    if request.version > 2 {
                        break;
                    }
                    if channel
                        .send(
                            &AccountHistoryFrame::SessionReady { request_id }
                                .encode_version(AccountSyncVersion::V2)
                                .unwrap(),
                        )
                        .await
                        .is_err()
                    {
                        break;
                    }
                    if !server.serve_account_documents(&mut channel, request).await {
                        break;
                    }
                }
            });
        }
    });
    let peer = PeerRecord {
        public: source.identity.public(),
        addr: address,
        name: "old source".into(),
        account_id: Some(account.account_id()),
        last_seen: Instant::now(),
        post_office: false,
        routes: vec![],
    };
    assert_optional_close_retry(&target, &peer, AccountDocumentDomain::ChannelCustody).await;
    let mut cursor = sync::DocumentSyncCursor::for_domain(AccountDocumentDomain::ChannelCustody);
    assert!(
        target
            .pull_account_documents_page(&peer, &mut cursor)
            .await
            .is_err()
    );
    assert!(
        cursor.status(target.device_sync_policy()).2,
        "unsupported custody must retain its history upgrade hint"
    );
    source
        .put_account_document_if(key(), b"after probe".to_vec(), Some(old.version()), |c| c())
        .unwrap();
    source
        .set_device_sync_category(SyncCategory::Appearance, true)
        .unwrap();
    target
        .set_device_sync_category(SyncCategory::Appearance, true)
        .unwrap();
    for _ in 0..6 {
        target
            .pull_account_documents_page(&peer, &mut cursor)
            .await
            .unwrap();
    }
    assert_eq!(
        target.account_document(&key()).unwrap().unwrap().payload(),
        b"after probe",
        "legacy domains must keep converging during optional control cooldown"
    );
    assert!(
        cursor.status(target.device_sync_policy()).2,
        "V2 success must not clear the custody upgrade hint"
    );
    assert!(!cursor.up_to_date);
    assert_eq!(
        cursor.domain, 6,
        "both V2 control domains still exchange during custody cooldown"
    );
    task.abort();
    let _ = task.await;
}

#[test]
fn private_recall_witness_cannot_recall_another_accounts_target() {
    use crate::{
        discovery::Announce,
        eventlog::{Event, EventId, EventKind},
        node::{
            DmEnvelope, MessageBody, RecallEnvelope,
            conversation::{account_conversation_id, dm_conversation_id},
            test_support::node_with_files,
        },
    };
    let dir = tempfile::tempdir().unwrap();
    let own = Account::generate();
    let peer = Account::generate();
    let actor = DeviceIdentity::generate();
    let proof = Announce::new_with_account(&actor, &peer, "peer", 9);
    let (observer, _, _) = node_with_files(
        dir.path(),
        DeviceIdentity::generate(),
        Account::from_secret_bytes(own.secret_bytes()),
        &proof,
    );
    let target = EventId::new([50; 32]);
    let acct_conv = account_conversation_id(&own.account_id(), &peer.account_id());
    let body = DmEnvelope::new(
        own.account_id(),
        peer.account_id(),
        *target.as_bytes(),
        MessageBody::new(b"authored by us".to_vec(), None).encode(),
    )
    .encode();
    observer
        .sentlog
        .lock()
        .unwrap()
        .record(acct_conv, 1, 1, &body)
        .unwrap();
    let conv = dm_conversation_id(&observer.identity.public(), &actor.public());
    let recall = RecallEnvelope::new(peer.account_id(), own.account_id(), *target.as_bytes());
    let event = Event::new(
        &actor,
        conv,
        1,
        vec![],
        1,
        2,
        EventKind::Delete,
        crate::dm::seal(
            &actor,
            &observer.identity.public().x25519_pub,
            &recall.encode(),
        )
        .unwrap(),
    );
    observer.log.lock().unwrap().append(event).unwrap();
    observer.emit_new_messages(conv);
    assert!(
        !observer
            .recalled_targets_account(&peer.account_id())
            .unwrap()
            .contains(&target)
    );
    assert!(
        !observer
            .private_dm_message_recalled(&peer.account_id(), target, &own.account_id())
            .unwrap()
    );
    assert!(
        observer
            .account_history(&peer.account_id(), 10)
            .unwrap()
            .iter()
            .all(|message| !message.recalled)
    );
}

#[tokio::test]
async fn channel_custody_refreshes_holder_certificates_and_deduplicates_explicit_legacy_members() {
    use crate::{discovery::Announce, eventlog::EventId, node::account_devices::AccountDevice};
    use futures_util::FutureExt;
    use tokio::net::TcpListener;
    let dir = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let bob_account = Account::generate();
    let source = node(&dir.path().join("source"), &account);
    let sibling = node(&dir.path().join("sibling"), &account);
    let bob = node(&dir.path().join("bob"), &bob_account);
    let bob2 = node(&dir.path().join("bob2"), &bob_account);
    for (left, right) in [(&source, &sibling), (&sibling, &source)] {
        left.account_devices
            .lock()
            .unwrap()
            .insert(AccountDevice {
                public: right.identity.public(),
                certificate: account.certify(&right.identity.public().ed25519_pub),
            })
            .unwrap();
    }
    let cold_negotiations = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let observed_negotiations = cold_negotiations.clone();
    *sibling.account_client_test_hook.lock().unwrap() =
        Some(std::sync::Arc::new(move |_, phase| {
            if phase.starts_with("negotiation_begin ") {
                observed_negotiations.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
        }));
    let mut servers = Vec::new();
    let mut addresses = Vec::new();
    for current in [&source, &sibling, &bob, &bob2] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        addresses.push(address);
        // Bare signed announcements model a legacy member before its verified
        // account certificate becomes available through discovery.
        for observer in [&source, &sibling, &bob, &bob2] {
            if observer.user_id() != current.user_id() {
                let announce = if current.user_id() == source.user_id()
                    || current.user_id() == sibling.user_id()
                {
                    Announce::new_with_account(
                        &current.identity,
                        &account,
                        "fixture",
                        address.port(),
                    )
                } else {
                    Announce::new(&current.identity, "fixture", address.port())
                };
                observer.roster.lock().unwrap().update(
                    &announce,
                    address.ip(),
                    &observer.user_id(),
                );
            }
        }
        servers.push(
            crate::node::test_support::IndependentPeerRuntime::start_multithreaded_with(
                current.clone(),
                listener,
                |node, listener| node.run_inbound_connections_for_test(listener),
            )
            .await,
        );
    }
    let outcome = std::panic::AssertUnwindSafe(async {
        // Direct requests own this scenario. Keep the real bounded inbound
        // dispatcher and independent hosts, without unrelated automatic repair
        // racing the cold imports or consuming their connection capacity.
        // Populate every real route before any listener starts.
        for server in &mut servers {
            server.launch();
        }
        let channel = source
            .create_channel(
                "legacy custody certificate refresh",
                vec![
                    bob.identity.public(),
                    bob2.identity.public(),
                    sibling.identity.public(),
                ],
            )
            .await
            .unwrap();
        // This direct-protocol fixture has no autonomous recovery owner.
        // Commit without best-effort fanout, then own the real sync/Have rounds
        // instead of waiting for an accepted send to imply remote custody.
        let event = source
            .enqueue_channel_message_reply_expiring_if(
                channel,
                b"synthetic certificate refresh",
                None,
                None,
                |commit| commit(),
            )
            .unwrap();
        assert_eq!(
            source.channel_custody_count(channel, event).unwrap(),
            Some(0)
        );
        tokio::time::timeout(std::time::Duration::from_secs(30), async {
            for (index, (holder, address)) in [
                (&bob, addresses[2]),
                (&bob2, addresses[3]),
                (&sibling, addresses[1]),
            ]
            .into_iter()
            .enumerate()
            {
                // Own a fresh authenticated exchange: the best-effort fanout's
                // admission result is not evidence that its protocol completed.
                let public = holder.identity.public();
                let mut connection = source
                    .privacy_dial(address, &public)
                    .await
                    .expect("authenticate the baseline holder connection");
                let store = source.sync_store(&public);
                crate::node::session::request_round_paged(&mut connection, &store, channel)
                    .await
                    .expect("complete the baseline group-copy round");
                let held =
                    crate::node::session::request_durable_have(&mut connection, channel, event)
                        .await
                        .expect("complete the baseline durable Have request");
                assert!(
                    held,
                    "each baseline holder must durably retain the exact message"
                );
                if index < 2 {
                    // Sign only the actual authenticated positive Have result.
                    source
                        .publish_channel_custody(channel, event, &public, held, false, false)
                        .unwrap();
                    assert_eq!(
                        source.channel_custody_count(channel, event).unwrap(),
                        Some(index + 1),
                        "each legacy holder must have its own durable custody witness"
                    );
                }
            }
        })
        .await
        .expect("both real legacy holders must confirm before their certificate bindings change");
        // These inbound-only hosts have no participant recovery owner. Finish
        // their retained membership projections before testing fresh exact
        // custody views, independently of the baseline range continuations.
        for holder in [&bob, &bob2] {
            crate::node::test_support::settle_group_metadata(holder, channel);
            let peer = source.routing_peer(&holder.user_id()).unwrap();
            let mut connection = source
                .privacy_dial(peer.addr, &peer.public)
                .await
                .expect("authenticate a fresh baseline exact-custody connection");
            assert!(
                crate::node::session::request_durable_have(&mut connection, channel, event)
                    .await
                    .expect("complete a fresh baseline exact-custody query"),
                "each settled legacy holder must confirm custody on a fresh connection"
            );
        }
        assert_eq!(
            source.channel_custody_count(channel, event).unwrap(),
            Some(2),
            "unbound explicit legacy members have separate device principals"
        );
        let key = AccountDocumentKey::ChannelCustody {
            channel: hex::encode(channel.as_bytes()),
            event: event.to_hex(),
            holder: bob.user_id(),
        };
        let before = source.account_document_meta(&key).unwrap();
        assert_eq!(
            cold_negotiations.load(std::sync::atomic::Ordering::Relaxed),
            0,
            "the explicit cold import must not race autonomous sibling negotiations"
        );
        assert!(
            sibling.account_document_meta(&key).is_none(),
            "the first manual import must not observe preloaded custody evidence"
        );
        let source_peer = sibling.routing_peer(&source.user_id()).unwrap();
        let mut cursor =
            sync::DocumentSyncCursor::for_domain(AccountDocumentDomain::ChannelCustody);
        // This fixture serves inbound protocols without a recovery producer.
        // Received originals and private documents do not finish the separate
        // bounded physical-membership projection by themselves.
        crate::node::test_support::settle_group_metadata(&sibling, channel);
        eprintln!("certificate custody phase=legacy_import");
        pull_custody_page(&sibling, &source_peer, &mut cursor).await;
        assert!(
            cold_negotiations.load(std::sync::atomic::Ordering::Relaxed) > 0,
            "the cold-import witness must observe the real explicit negotiation"
        );
        assert_eq!(
            sibling.channel_custody_count(channel, event).unwrap(),
            Some(2)
        );
        for (holder, address) in [(&bob, addresses[2]), (&bob2, addresses[3])] {
            source.roster.lock().unwrap().update(
                &Announce::new_with_account(&holder.identity, &bob_account, "Bob", address.port()),
                address.ip(),
                &source.user_id(),
            );
            let peer = source.routing_peer(&holder.user_id()).unwrap();
            source
                .recheck_channel_custody_peer(channel, event, &peer)
                .await;
        }
        let upgraded = source.account_document_meta(&key).unwrap();
        assert!(upgraded.revision > before.revision);
        assert_ne!(upgraded.content_hash, before.content_hash);
        let peer = source.routing_peer(&bob.user_id()).unwrap();
        source
            .recheck_channel_custody_peer(channel, event, &peer)
            .await;
        assert_eq!(
            source.account_document_meta(&key).unwrap(),
            upgraded,
            "unchanged positive rechecks do not churn revisions"
        );
        let mut cursor =
            sync::DocumentSyncCursor::for_domain(AccountDocumentDomain::ChannelCustody);
        eprintln!("certificate custody phase=upgraded_import");
        pull_custody_page(&sibling, &source_peer, &mut cursor).await;
        assert_eq!(
            sibling.channel_custody_count(channel, event).unwrap(),
            Some(1),
            "positive runtime rechecks upgrade the sibling's certified principal projection"
        );
        assert!(
            source
                .put_account_document_if(
                    key.clone(),
                    b"forged".to_vec(),
                    Some(upgraded.version()),
                    |commit| commit()
                )
                .is_err()
        );
        assert!(
            source
                .remove_account_document_if(key, Some(upgraded.version()), |commit| commit())
                .is_err()
        );
        assert_eq!(
            source
                .channel_custody_count(channel, EventId::new([0; 32]))
                .unwrap(),
            None
        );
        (channel, event)
    })
    .catch_unwind()
    .await;
    // Retire every independent producer even when a protocol or semantic
    // assertion fails, before the encrypted profiles can be removed or reopened.
    for server in servers {
        server.stop().await;
    }
    let (channel, event) = outcome.unwrap_or_else(|panic| std::panic::resume_unwind(panic));
    let secret = sibling.identity.secret_bytes();
    drop(sibling);
    let reopened = node_with_identity(
        &dir.path().join("sibling"),
        &account,
        DeviceIdentity::from_secret_bytes(secret.0, secret.1),
    );
    assert_eq!(
        reopened.channel_custody_count(channel, event).unwrap(),
        Some(1),
        "certified explicit members deduplicate after discovery is forgotten"
    );
}

#[derive(Default, Debug)]
struct SiblingStartup {
    // Source and target each pull their own Control and Directory scopes.
    terminal: [crate::node::test_support::StartupDocumentPages; 2],
    source_ack: bool,
}

impl SiblingStartup {
    fn documents_ready(&self) -> bool {
        self.terminal.iter().all(|pages| pages.ready())
    }

    fn observe(&mut self, direction: usize, phase: &str) -> bool {
        if direction == 0 && phase.starts_with("wake_send_ack ") && self.documents_ready() {
            return !std::mem::replace(&mut self.source_ack, true);
        }
        self.terminal[direction].observe(phase)
    }
}

#[test]
fn offline_custody_setup_requires_each_mandatory_page_before_fanout() {
    let control =
        "page_end outcome=ok scope=Control completed=true pending=false after=false deferred=false";
    let directory = "page_end outcome=ok scope=Directory completed=true pending=false after=false deferred=false";
    for (last, page) in [(0, control), (0, directory), (1, control), (1, directory)] {
        let mut setup = SiblingStartup::default();
        for direction in 0..2 {
            for phase in [control, directory] {
                if (direction, phase) != (last, page) {
                    setup.observe(direction, phase);
                }
            }
        }
        setup.observe(1 - last, page);
        setup.observe(last, &page.replace("outcome=ok", "outcome=transport"));
        setup.observe(last, &page.replace("completed=true", "completed=false"));
        assert!(!setup.documents_ready());
        assert!(setup.observe(last, page));
        assert!(setup.documents_ready());
        assert!(!setup.source_ack);
        assert!(!setup.observe(last, &page.replace("pending=false", "pending=true")));
        assert!(setup.documents_ready());
    }
}

#[test]
fn inventory_setup_requires_both_sibling_directions_before_the_source_wake() {
    let mut setup = SiblingStartup::default();
    let control =
        "page_end outcome=ok scope=Control completed=true pending=false after=false deferred=false";
    let directory = "page_end outcome=ok scope=Directory completed=true pending=false after=false deferred=false";
    setup.observe(0, control);
    setup.observe(0, directory);
    setup.observe(1, control);
    for invalid in [
        "wake_send_ack revision=1".to_owned(),
        directory.replace("outcome=ok", "outcome=transport"),
        directory.replace("completed=true", "completed=false"),
        directory.replace("pending=false", "pending=true"),
        directory.replace("after=false", "after=true"),
        directory.replace("deferred=false", "deferred=true"),
        directory.replace("Directory", "Optional"),
    ] {
        setup.observe(1, &invalid);
        assert!(!setup.documents_ready());
    }
    setup.observe(0, "wake_send_ack revision=1");
    setup.observe(1, directory);
    assert!(setup.documents_ready());
    setup.observe(1, "wake_send_ack revision=2");
    assert!(!setup.source_ack);
    setup.observe(0, "wake_send_ack revision=2");
    assert!(setup.source_ack);
}

#[tokio::test]
async fn group_inventory_publication_progresses_while_unrelated_peer_sync_is_held() {
    use crate::{
        channel::{ChannelMeta, new_channel_id},
        discovery::{Announce, DiscoveryVisibility},
        eventlog::{Event, EventKind, LogError},
        node::{NodeError, account_devices::AccountDevice},
    };
    use futures_util::FutureExt;
    use std::{
        sync::{
            Arc,
            atomic::{AtomicBool, AtomicUsize, Ordering},
        },
        time::Duration,
    };
    use tokio::net::TcpListener;
    struct Held(Arc<AtomicBool>);
    impl Drop for Held {
        fn drop(&mut self) {
            self.0.store(false, Ordering::Release);
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let peer_account = Account::generate();
    let source_path = dir.path().join("source");
    let target_path = dir.path().join("target");
    let peer_path = dir.path().join("peer");
    let source = node(&source_path, &account);
    let target = node(&target_path, &account);
    let peer = node(&peer_path, &peer_account);
    let source_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let target_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let peer_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let source_proof = Announce::new_with_account(
        &source.identity,
        &account,
        "source",
        source_listener.local_addr().unwrap().port(),
    );
    let target_proof = Announce::new_with_account(
        &target.identity,
        &account,
        "target",
        target_listener.local_addr().unwrap().port(),
    );
    let peer_proof = Announce::new_with_account(
        &peer.identity,
        &peer_account,
        "peer",
        peer_listener.local_addr().unwrap().port(),
    );
    for (node, path, proof) in [
        (&source, &source_path, &source_proof),
        (&target, &target_path, &target_proof),
        (&peer, &peer_path, &peer_proof),
    ] {
        node.configure_privacy(path, "pw", proof, Arc::new(DiscoveryVisibility::default()))
            .unwrap();
    }
    for (node, other) in [(&source, &target), (&target, &source)] {
        node.account_devices
            .lock()
            .unwrap()
            .insert(AccountDevice {
                public: other.identity.public(),
                certificate: account.certify(&other.identity.public().ed25519_pub),
            })
            .unwrap();
        for category in [
            SyncCategory::History,
            SyncCategory::Attachments,
            SyncCategory::Appearance,
            SyncCategory::Contacts,
            SyncCategory::Profile,
        ] {
            node.set_device_sync_category(category, false).unwrap();
        }
    }
    for (node, proof) in [
        (&source, &target_proof),
        (&target, &source_proof),
        (&peer, &source_proof),
    ] {
        node.roster
            .lock()
            .unwrap()
            .update(proof, "127.0.0.1".parse().unwrap(), &node.user_id());
    }
    let held_group = new_channel_id();
    let initial = Event::new(
        &peer.identity,
        held_group,
        1,
        vec![],
        1,
        1,
        EventKind::MembershipChange,
        ChannelMeta {
            name: "unrelated peer recovery".into(),
            members: vec![source.identity.public(), peer.identity.public()],
            epoch: 0,
            owner: peer.user_id(),
        }
        .encode(),
    );
    source.log.lock().unwrap().append_durable(initial).unwrap();
    // Only the unrelated group's existing source is prepared before the worker.
    // The later new group must be prepared and published by the live owner.
    source.await_channel_metadata(held_group).await.unwrap();
    let active = Arc::new(AtomicBool::new(false));
    let (entered, entry) = tokio::sync::oneshot::channel();
    let mut tasks = tokio::task::JoinSet::new();
    let held = active.clone();
    let peer_server = peer.clone();
    let expected_source = source.identity.public();
    tasks.spawn(async move {
        let mut reject_first_sync = true;
        loop {
            let (stream, _) = peer_listener.accept().await.unwrap();
            let Ok(mut channel) = peer_server.privacy_accept(stream).await else {
                continue;
            };
            assert_eq!(channel.peer_identity(), &expected_source);
            let Ok(first) = channel.recv().await else {
                continue;
            };
            if super::super::session::fingerprint_request_conversation(&first) != Some(held_group) {
                // A separate metadata query cannot satisfy the sync hold.
                continue;
            }
            if reject_first_sync {
                // A real failed preparation exchange must not poison the
                // later independent held-publication measurement.
                reject_first_sync = false;
                continue;
            }
            held.store(true, Ordering::Release);
            let _held = Held(held);
            let _ = entered.send(());
            // Withhold the response while observing actual transport liveness.
            // EOF or another frame retires the hold; a stale server task must
            // not qualify a client round that already completed or timed out.
            let _ = channel.recv().await;
            break;
        }
    });
    let new_group = new_channel_id();
    let key = AccountDocumentKey::GroupInventory {
        channel: hex::encode(new_group.as_bytes()),
        source_device: source.user_id(),
    };
    let armed = Arc::new(AtomicBool::new(false));
    let turns = Arc::new(AtomicUsize::new(0));
    let first_pending = Arc::new(AtomicBool::new(false));
    let peer_begins = Arc::new(AtomicUsize::new(0));
    let peer_ends = Arc::new(AtomicUsize::new(0));
    let phases = Arc::new(std::sync::Mutex::new(std::collections::VecDeque::new()));
    let started = std::time::Instant::now();
    let (setup, mut startup) = tokio::sync::watch::channel(SiblingStartup::default());
    let wakes_during_hold = Arc::new(AtomicUsize::new(0));
    *target.account_client_test_hook.lock().unwrap() = Some(Arc::new({
        let setup = setup.clone();
        let armed = armed.clone();
        let wakes = wakes_during_hold.clone();
        let sibling = source.identity.public();
        move |remote, phase| {
            if remote != sibling {
                return;
            }
            if phase.starts_with("page_end ") {
                setup.send_if_modified(|state| state.observe(1, &phase));
            } else if armed.load(Ordering::Acquire) && phase.starts_with("wake_received ") {
                wakes.fetch_add(1, Ordering::Relaxed);
            }
        }
    }));
    *source.account_client_test_hook.lock().unwrap() = Some(Arc::new({
        let weak = Arc::downgrade(&source);
        let armed = armed.clone();
        let turns = turns.clone();
        let first_pending = first_pending.clone();
        let peer_begins = peer_begins.clone();
        let peer_ends = peer_ends.clone();
        let phases = phases.clone();
        let expected_peer = peer.identity.public();
        let sibling = target.identity.public();
        let begin = format!("channel_recovery_peer_begin channel={held_group:?}");
        let end = format!("channel_recovery_peer_end channel={held_group:?}");
        move |remote, phase| {
            if remote == sibling
                && (phase.starts_with("page_end ") || phase.starts_with("wake_send_ack "))
            {
                setup.send_if_modified(|state| state.observe(0, &phase));
            }
            if remote == expected_peer {
                if phase == begin {
                    peer_begins.fetch_add(1, Ordering::Relaxed);
                }
                if phase.starts_with(&end) {
                    peer_ends.fetch_add(1, Ordering::Relaxed);
                }
            }
            if armed.load(Ordering::Acquire)
                && phase == "channel_recovery_plaintext_done"
                && turns.fetch_add(1, Ordering::Relaxed) == 0
            {
                let node = weak.upgrade().unwrap();
                let pending = match node.channel_checkpoints.source_binding(new_group) {
                    Ok(None) | Err(LogError::StaleCursor) => true,
                    Ok(Some(_)) => false,
                    Err(_) => panic!("first local turn failed outside bounded preparation"),
                };
                first_pending.store(pending, Ordering::Relaxed);
            }
            if phase.starts_with("channel_recovery_") || phase.starts_with("inventory_publication_")
            {
                let mut phases = phases.lock().unwrap();
                if phases.len() == 64 {
                    phases.pop_front();
                }
                phases.push_back((started.elapsed().as_millis(), phase));
            }
        }
    }));
    let (start_wake, gate) = tokio::sync::oneshot::channel();
    let mut source_host =
        crate::node::test_support::IndependentPeerRuntime::start_multithreaded_with(
            source.clone(),
            source_listener,
            move |node, listener| node.run_accept_loop_with_wake_gate(listener, gate),
        )
        .await;
    let mut target_host = crate::node::test_support::IndependentPeerRuntime::start_multithreaded(
        target.clone(),
        target_listener,
    )
    .await;
    source_host.launch();
    target_host.launch();
    let observed = std::panic::AssertUnwindSafe(async {
        // Spend one setup budget. Authenticate both directions before the
        // source's first Wake, then expose the unrelated peer. No cold work
        // should consume the held transport's own deadline.
        tokio::time::timeout(Duration::from_secs(30), async {
            drop(
                startup
                    .wait_for(SiblingStartup::documents_ready)
                    .await
                    .unwrap(),
            );
            start_wake.send(()).expect("source must survive setup");
            drop(startup.wait_for(|state| state.source_ack).await.unwrap());
            source.roster.lock().unwrap().update(
                &peer_proof,
                "127.0.0.1".parse().unwrap(),
                &source.user_id(),
            );
            source.schedule_channel_recovery(held_group);
            entry.await.unwrap();
        })
        .await
        .unwrap_or_else(|_| {
            panic!(
                "authenticated peer hold did not start after sibling setup: {:?}",
                startup.borrow()
            )
        });
        assert!(active.load(Ordering::Acquire));
        let ends_before = peer_ends.load(Ordering::Relaxed);
        let begins_before = peer_begins.load(Ordering::Relaxed);
        assert!(
            ends_before >= 1,
            "the real preparation failure must be observed"
        );
        assert_eq!(
            begins_before,
            ends_before + 1,
            "exactly one peer round must remain live"
        );
        let event = Event::new(
            &peer.identity,
            new_group,
            1,
            vec![],
            1,
            1,
            EventKind::MembershipChange,
            ChannelMeta {
                name: "new local inventory during peer hold".into(),
                members: vec![source.identity.public(), peer.identity.public()],
                epoch: 0,
                owner: peer.user_id(),
            }
            .encode(),
        );
        // The source is a legacy member, never the owner: its certified sibling
        // receives descriptive Directory state without automatic membership.
        assert!(event.verify_signature() && event.verify_integrity());
        source.log.lock().unwrap().append_durable(event).unwrap();
        assert!(
            source
                .channel_checkpoints
                .source_binding(new_group)
                .unwrap()
                .is_none()
        );
        assert!(source.account_document_meta(&key).is_none());
        assert!(target.account_document_meta(&key).is_none());
        armed.store(true, Ordering::Release);
        // One retained-input notification, with no manual local or network turn.
        source.channel_recovery_notify.notify_one();
        let delivered = tokio::time::timeout(Duration::from_secs(8), async {
            let mut required = None;
            loop {
                if required.is_none() {
                    required = source.account_document_meta(&key);
                }
                let imported = required.as_ref().is_some_and(|head| {
                    !head.tombstone
                        && head.writer_device == source.user_id()
                        && head.valid(&account.public().ed25519_pub)
                        && target
                            .account_document(&key)
                            .unwrap()
                            .is_some_and(|document| document.meta == *head)
                });
                let presented = match target.list_channels() {
                    Ok(rows) => rows.iter().any(|row| {
                        row.id == new_group
                            && row.name == "new local inventory during peer hold"
                            && row.archived
                    }),
                    Err(NodeError::Log(LogError::StaleCursor)) => false,
                    Err(error) => panic!("Directory presentation failed: {error}"),
                };
                if imported && presented {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await;
        assert!(
            active.load(Ordering::Acquire),
            "the unrelated peer response must remain held"
        );
        assert_eq!(
            peer_ends.load(Ordering::Relaxed),
            ends_before,
            "peer timeout or completion cannot rescue local publication"
        );
        assert_eq!(
            peer_begins.load(Ordering::Relaxed),
            begins_before,
            "a replacement peer round cannot rescue local publication"
        );
        delivered.expect(
            "new signed Directory publication must not wait for an unrelated peer sync response",
        );
        assert!(
            first_pending.load(Ordering::Relaxed),
            "the first bounded local turn must leave the new source unfinished"
        );
        assert!(
            turns.load(Ordering::Relaxed) > 1,
            "new local preparation must resume across bounded turns"
        );
    })
    .catch_unwind()
    .await;
    eprintln!(
        "held peer publication turns={} first_pending={} peer_ends={} held={} wakes_during_hold={} source_head={} target_head={} policy_ready={} phases={:?}",
        turns.load(Ordering::Relaxed),
        first_pending.load(Ordering::Relaxed),
        peer_ends.load(Ordering::Relaxed),
        active.load(Ordering::Acquire),
        wakes_during_hold.load(Ordering::Relaxed),
        source.account_document_meta(&key).is_some(),
        target.account_document_meta(&key).is_some(),
        source
            .channel_checkpoints
            .prepared_history_policy(new_group)
            .is_ok(),
        phases.lock().unwrap()
    );
    *source.account_client_test_hook.lock().unwrap() = None;
    *target.account_client_test_hook.lock().unwrap() = None;
    for node in [&source, &target, &peer] {
        node.runtime_work.close();
        node.sessions.clear();
    }
    tasks.abort_all();
    let failures = tokio::time::timeout(Duration::from_secs(15), async {
        let mut failures = 0;
        while let Some(result) = tasks.join_next().await {
            if let Err(error) = result
                && !error.is_cancelled()
            {
                failures += 1;
            }
        }
        tokio::join!(source_host.stop(), target_host.stop());
        for node in [&source, &target, &peer] {
            node.runtime_work.drain().await;
        }
        failures
    })
    .await
    .expect("all held-peer fixture owners must join");
    assert_eq!(
        failures, 0,
        "a worker panic must not masquerade as blocked local publication"
    );
    assert!(
        !active.load(Ordering::Acquire),
        "parent cancellation must drop the held peer response"
    );
    if let Err(panic) = observed {
        std::panic::resume_unwind(panic);
    }
}

#[tokio::test]
async fn group_inventory_worker_shares_two_legacy_groups_without_owner_and_survives_restart() {
    group_inventory_worker_scenario(false).await;
}
#[tokio::test]
async fn group_inventory_worker_keeps_directory_when_all_optional_categories_are_off() {
    group_inventory_worker_scenario(true).await;
}
async fn group_inventory_worker_scenario(optional_off: bool) {
    use crate::{
        channel::{ChannelMeta, new_channel_id},
        discovery::Announce,
        eventlog::{Event, EventKind},
        node::account_devices::AccountDevice,
    };
    use tokio::net::TcpListener;
    let dir = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let owner = node(&dir.path().join("owner"), &Account::generate());
    let source_path = dir.path().join("source");
    let source = node(&source_path, &Account::generate());
    let target_path = dir.path().join("target");
    let target = node(&target_path, &account);
    let mut ids = Vec::new();
    for name in ["Labali", "labali"] {
        let id = new_channel_id();
        let event = Event::new(
            &owner.identity,
            id,
            1,
            vec![],
            1,
            1,
            EventKind::MembershipChange,
            ChannelMeta {
                name: name.into(),
                members: vec![owner.identity.public(), source.identity.public()],
                epoch: 0,
                owner: owner.user_id(),
            }
            .encode(),
        );
        for node in [&owner, &source] {
            node.log.lock().unwrap().append(event.clone()).unwrap();
            node.process_channel(id);
        }
        assert!(source.channel_owner_account_id(id).is_none());
        ids.push(id);
    }
    // The exact legacy device grant remains valid after this device adopts the
    // current root; reconstruct its metadata rather than copying old-root docs.
    source.prepare_account_transition(&account).unwrap();
    source
        .persist_account_adoption(&account.public(), || Ok(()), || Ok(source.account.public()))
        .unwrap();
    let secret = source.identity.secret_bytes();
    drop(source);
    let source = node_with_identity(
        &source_path,
        &account,
        DeviceIdentity::from_secret_bytes(secret.0, secret.1),
    );
    let owner_announce =
        Announce::new_with_account(&owner.identity, &owner.account, "Owner canonical", 4242);
    source.roster.lock().unwrap().update(
        &owner_announce,
        "127.0.0.1".parse().unwrap(),
        &source.user_id(),
    );
    drop(owner); // No third-party owner participates in inventory synchronization.
    if optional_off {
        source
            .put_account_document_if(key(), b"must not transfer".to_vec(), None, |commit| {
                commit()
            })
            .unwrap();
        for node in [&source, &target] {
            for category in [
                SyncCategory::History,
                SyncCategory::Attachments,
                SyncCategory::Appearance,
                SyncCategory::Contacts,
                SyncCategory::Profile,
            ] {
                node.set_device_sync_category(category, false).unwrap();
            }
        }
    }
    for (a, b) in [(&source, &target), (&target, &source)] {
        a.account_devices
            .lock()
            .unwrap()
            .insert(AccountDevice {
                public: b.identity.public(),
                certificate: account.certify(&b.identity.public().ed25519_pub),
            })
            .unwrap();
    }
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let target_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let target_address = target_listener.local_addr().unwrap();
    let source_announce =
        Announce::new_with_account(&source.identity, &account, "source", address.port());
    let target_announce =
        Announce::new_with_account(&target.identity, &account, "target", target_address.port());
    for (node, path, announce) in [
        (&source, &source_path, &source_announce),
        (&target, &target_path, &target_announce),
    ] {
        node.configure_privacy(
            path,
            "pw",
            announce,
            std::sync::Arc::new(crate::discovery::DiscoveryVisibility::default()),
        )
        .unwrap();
    }
    source
        .remember_peer(
            &owner_announce.public(),
            Some(&owner_announce),
            "127.0.0.1".parse().unwrap(),
        )
        .unwrap();
    // Persist only the discovered identities before the simultaneous cold start.
    // Neither host has served a page or sent a Wake at this boundary.
    for (observer, announce, ip) in [
        (&target, &source_announce, address.ip()),
        (&source, &target_announce, target_address.ip()),
    ] {
        observer
            .roster
            .lock()
            .unwrap()
            .update(announce, ip, &observer.user_id());
        observer.cached_peer_snapshot_async().await.unwrap();
        assert!(observer.historical_author(&announce.ed25519_pub).as_ref() == Some(announce));
    }
    assert!(
        target
            .list_channels()
            .unwrap()
            .iter()
            .all(|row| !ids.contains(&row.id))
    );
    let source_phase = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let publication_trace =
        std::sync::Arc::new(std::sync::Mutex::new(std::collections::VecDeque::new()));
    let publication_started = std::time::Instant::now();
    *source.account_client_test_hook.lock().unwrap() = Some(std::sync::Arc::new({
        let phase = source_phase.clone();
        let trace = publication_trace.clone();
        move |_, event| {
            if event.starts_with("channel_recovery_") || event.starts_with("inventory_publication_")
            {
                let mut trace = trace.lock().unwrap();
                if trace.len() == 64 {
                    trace.pop_front();
                }
                trace.push_back((publication_started.elapsed().as_millis(), event.clone()));
            }
            let value = match event.as_str() {
                "channel_recovery_maintenance_begin" => 1,
                "channel_recovery_maintenance_done" => 2,
                "channel_recovery_plaintext_done" => 3,
                "channel_recovery_join_history_done" => 4,
                "channel_recovery_group_metadata_done" => 5,
                "channel_recovery_membership_done" => 6,
                "channel_recovery_fallback_done" => 7,
                _ => return,
            };
            phase.store(value, std::sync::atomic::Ordering::Relaxed);
        }
    }));
    let mut server = crate::node::test_support::IndependentPeerRuntime::start_multithreaded(
        source.clone(),
        listener,
    )
    .await;
    // Both real hosts retain authenticated publication wakes and independent
    // reactors while the observer reads their durable projections.
    let mut worker = crate::node::test_support::IndependentPeerRuntime::start_multithreaded(
        target.clone(),
        target_listener,
    )
    .await;
    server.launch();
    worker.launch();
    let result = tokio::time::timeout(std::time::Duration::from_secs(8), async {
        loop {
            let rows = target.list_channels().unwrap();
            if ids.iter().all(|id| rows.iter().any(|row| row.id == *id)) {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await;
    if result.is_err() || std::env::var_os("MESH_TALK_INVENTORY_TRACE").is_some() {
        // Selected scalars distinguish publication, transport and presentation
        // without printing signed payloads, identifiers or credentials.
        let rows = ids
            .iter()
            .map(|id| {
                let key = AccountDocumentKey::GroupInventory {
                    channel: hex::encode(id.as_bytes()),
                    source_device: source.user_id(),
                };
                [&source, &target].map(|node| {
                    let checkpoint = match node.channel_checkpoints.source_binding(*id) {
                        Ok(Some(_)) => 1,
                        Ok(None) => 0,
                        Err(crate::eventlog::LogError::StaleCursor) => 2,
                        Err(_) => 3,
                    };
                    (
                        checkpoint,
                        node.account_document_meta(&key).is_some(),
                        node.account_document(&key)
                            .is_ok_and(|value| value.is_some()),
                        node.list_channels()
                            .is_ok_and(|rows| rows.iter().any(|row| row.id == *id)),
                    )
                })
            })
            .collect::<Vec<_>>();
        let prepared = ids
            .iter()
            .map(|id| {
                let policy = match source.channel_checkpoints.prepared_history_policy(*id) {
                    Ok(_) => 1,
                    Err(crate::eventlog::LogError::StaleCursor) => 2,
                    Err(_) => 3,
                };
                let projection = match source.channel_checkpoints.published_projection(*id) {
                    Ok(Some(_)) => 1,
                    Ok(None) => 0,
                    Err(crate::eventlog::LogError::StaleCursor) => 2,
                    Err(_) => 3,
                };
                (policy, projection)
            })
            .collect::<Vec<_>>();
        let routes = target
            .device_sync_status()
            .into_iter()
            .filter(|status| status.device_id == source.user_id())
            .map(|status| {
                (
                    status.document_phase,
                    status.document_error.is_some(),
                    status.document_requires_upgrade,
                )
            })
            .collect::<Vec<_>>();
        eprintln!(
            "inventory progress source_phase={} selected(checkpoint,meta,body,presentation)={rows:?} prepared(policy,projection)={prepared:?} target_routes(phase,error,upgrade)={routes:?} phases={:?}",
            source_phase.load(std::sync::atomic::Ordering::Relaxed),
            publication_trace.lock().unwrap()
        );
    }
    *source.account_client_test_hook.lock().unwrap() = None;
    source.runtime_work.close();
    target.runtime_work.close();
    tokio::join!(worker.stop(), server.stop());
    source.runtime_work.drain().await;
    target.runtime_work.drain().await;
    assert!(
        result.is_ok(),
        "same-account descriptive inventory must include both distinct legacy groups with their owner offline"
    );
    if optional_off {
        assert!(
            target.account_document(&key()).unwrap().is_none(),
            "mandatory directory exchange must not enable optional history documents"
        );
    }
    for id in &ids {
        let row = target
            .list_channels()
            .unwrap()
            .into_iter()
            .find(|row| row.id == *id)
            .unwrap();
        assert!(row.archived);
        let reference = target.channel_shared_reference(*id).unwrap();
        assert!(
            reference
                .members
                .iter()
                .any(|member| member.public.user_id() == reference.owner
                    && member.name.as_deref() == Some("Owner canonical")),
            "offline owner display names must come from the certified source snapshot"
        );
        assert!(!target.channel_can_manage(*id).unwrap());
        assert!(
            target.channel_members(*id).is_empty(),
            "display references must never become membership"
        );
    }
    let secret = target.identity.secret_bytes();
    let identity = DeviceIdentity::from_secret_bytes(secret.0, secret.1);
    drop(target);
    drop(source);
    let reopened = node_with_identity(&target_path, &account, identity);
    for id in ids {
        assert!(
            reopened
                .list_channels()
                .unwrap()
                .iter()
                .any(|row| row.id == id)
        );
    }
}

pub(super) fn group_inventory_legacy_fixture(
    owner: &Node,
    source: &Node,
    name: &str,
) -> crate::eventlog::ConversationId {
    use crate::{
        channel::{ChannelMeta, new_channel_id},
        eventlog::{Event, EventKind},
    };
    let id = new_channel_id();
    let event = Event::new(
        &owner.identity,
        id,
        1,
        vec![],
        1,
        1,
        EventKind::MembershipChange,
        ChannelMeta {
            name: name.into(),
            members: vec![owner.identity.public(), source.identity.public()],
            epoch: 0,
            owner: owner.user_id(),
        }
        .encode(),
    );
    source.log.lock().unwrap().append(event).unwrap();
    source.process_channel(id);
    settle_group_metadata(source, id);
    id
}
pub(in crate::node) fn group_inventory_source_document(
    source: &Node,
    id: crate::eventlog::ConversationId,
) -> AccountDocument {
    try_group_inventory_source_document(source, id, |_| {})
        .unwrap_or_else(|error| panic!("directory fixture publication failed: {error}"))
}

pub(super) fn try_group_inventory_source_document(
    source: &Node,
    id: crate::eventlog::ConversationId,
    mut on_pending: impl FnMut(usize),
) -> Result<AccountDocument, NodeError> {
    let count = source
        .log
        .lock()
        .unwrap()
        .repository()
        .unwrap()
        .metadata(&id)
        .unwrap()
        .map_or(0, |meta| meta.count);
    for turn in 0..count.saturating_mul(16).saturating_add(1024) {
        {
            let log = source.log.lock().unwrap();
            let repository = log.repository().unwrap();
            if source
                .channel_checkpoints
                .project_step(repository, &source.identity, id)
                .unwrap()
            {
                source
                    .channel_checkpoints
                    .prepare_presentation_step(
                        repository,
                        &source.identity,
                        id,
                        crate::eventlog::sync::network::PreparationBudget::default(),
                    )
                    .unwrap();
            }
        }
        let reads = || source.account_documents.lock().unwrap().body_read_count();
        let before = reads();
        match source.try_publish_group_inventory_groups(&[id]) {
            Ok(()) => break,
            Err(NodeError::Log(crate::eventlog::LogError::StaleCursor)) => {}
            Err(NodeError::Log(crate::eventlog::LogError::Io(error)))
                if error.kind() == std::io::ErrorKind::WouldBlock =>
            {
                on_pending(reads() - before);
            }
            Err(error) => return Err(error),
        }
        assert!(
            turn + 1 < count.saturating_mul(16).saturating_add(1024),
            "finite directory fixture did not settle"
        );
    }
    source
        .account_document(&AccountDocumentKey::GroupInventory {
            channel: hex::encode(id.as_bytes()),
            source_device: source.user_id(),
        })?
        .ok_or_else(|| {
            NodeError::InvalidInput("directory fixture did not publish a document".into())
        })
}

fn copy_public_group(source: &Node, target: &Node, group: crate::eventlog::ConversationId) {
    let events: Vec<_> = source
        .log
        .lock()
        .unwrap()
        .events(&group)
        .unwrap()
        .into_iter()
        .collect();
    for event in events {
        target.log.lock().unwrap().append(event).unwrap();
    }
    target.process_channel(group);
    settle_group_metadata(target, group);
}

fn group_control_source_document(
    source: &Node,
    group: crate::eventlog::ConversationId,
) -> AccountDocument {
    settle_group_metadata(source, group);
    source.publish_account_group_access(&mut None);
    source
        .account_document(&AccountDocumentKey::GroupControl {
            channel: hex::encode(group.as_bytes()),
            source_device: source.user_id(),
        })
        .unwrap()
        .unwrap()
}

#[test]
fn group_control_signed_heads_and_metadata_reject_forged_or_malformed_records() {
    use crate::node::account_group::wire::{GroupControlHead, MAX_HEAD_BYTES};
    let dir = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let owner = node(&dir.path().join("owner"), &account);
    let member = node(&dir.path().join("member"), &account);
    let group = group_inventory_legacy_fixture(&owner, &member, "Bound signed source");
    copy_public_group(&member, &owner, group);
    let document = group_control_source_document(&owner, group);
    let head = GroupControlHead::decode(document.payload(), &account.public().ed25519_pub).unwrap();
    let mut store = AccountDocumentStore::open(
        &dir.path().join("store"),
        "pw",
        &account.public().ed25519_pub,
    )
    .unwrap();
    assert!(
        store
            .merge(document.meta.clone(), document.payload())
            .unwrap()
    );
    let original = serde_json::from_slice::<serde_json::Value>(document.payload()).unwrap();
    for field in ["signature", "role", "source", "revision", "proof"] {
        let mut forged = original.clone();
        match field {
            "signature" => {
                forged["signature"][0] =
                    serde_json::json!(forged["signature"][0].as_u64().unwrap() ^ 1)
            }
            "role" => forged["access"]["source"]["role"] = serde_json::json!("member"),
            "source" => {
                forged["access"]["source"]["device"]["x25519_pub"][0] = serde_json::json!(
                    forged["access"]["source"]["device"]["x25519_pub"][0]
                        .as_u64()
                        .unwrap()
                        ^ 1
                )
            }
            "revision" => forged["revision"] = serde_json::json!(head.revision + 1),
            "proof" => {
                forged["proof"]["x25519_pub"][0] =
                    serde_json::json!(forged["proof"]["x25519_pub"][0].as_u64().unwrap() ^ 1)
            }
            _ => unreachable!(),
        }
        let payload = serde_json::to_vec(&forged).unwrap();
        let meta = AccountDocumentMeta::new(
            &account,
            owner.user_id(),
            document.meta.key.clone(),
            head.revision,
            &payload,
            false,
        );
        assert!(
            store.merge(meta, &payload).is_err(),
            "forged {field} must be rejected before installation"
        );
    }
    let wrong_signer = GroupControlHead::new(
        &member.identity,
        group,
        head.revision,
        head.proof.clone(),
        head.access.clone(),
    )
    .encode();
    let wrong_signer_meta = AccountDocumentMeta::new(
        &account,
        owner.user_id(),
        document.meta.key.clone(),
        head.revision,
        &wrong_signer,
        false,
    );
    assert!(store.merge(wrong_signer_meta, &wrong_signer).is_err());
    let wrong_keys = [
        AccountDocumentKey::GroupControl {
            channel: "f".repeat(64),
            source_device: owner.user_id(),
        },
        AccountDocumentKey::GroupControl {
            channel: hex::encode(group.as_bytes()),
            source_device: member.user_id(),
        },
    ];
    for key in wrong_keys {
        let AccountDocumentKey::GroupControl { source_device, .. } = &key else {
            unreachable!()
        };
        let meta = AccountDocumentMeta::new(
            &account,
            source_device.clone(),
            key,
            head.revision,
            document.payload(),
            false,
        );
        assert!(store.merge(meta, document.payload()).is_err());
    }
    let wrong_revision = AccountDocumentMeta::new(
        &account,
        owner.user_id(),
        document.meta.key.clone(),
        head.revision + 1,
        document.payload(),
        false,
    );
    assert!(store.merge(wrong_revision, document.payload()).is_err());
    let wrong_account = AccountDocumentMeta::new(
        &Account::generate(),
        owner.user_id(),
        document.meta.key.clone(),
        head.revision,
        document.payload(),
        false,
    );
    assert!(store.merge(wrong_account, document.payload()).is_err());
    let tombstone = AccountDocumentMeta::new(
        &account,
        owner.user_id(),
        document.meta.key.clone(),
        head.revision + 1,
        &[],
        true,
    );
    assert!(store.merge(tombstone, &[]).is_err());
    for payload in [vec![b'{'], vec![0; MAX_HEAD_BYTES + 1]] {
        let meta = AccountDocumentMeta::new(
            &account,
            owner.user_id(),
            document.meta.key.clone(),
            head.revision + 1,
            &payload,
            false,
        );
        assert!(store.merge(meta, &payload).is_err());
    }
    assert_eq!(
        store.get(&document.meta.key).unwrap().unwrap().payload(),
        document.payload()
    );
    assert!(
        member
            .put_account_document_if(
                document.meta.key.clone(),
                document.payload().to_vec(),
                None,
                |commit| commit()
            )
            .is_err()
    );
}

#[tokio::test]
async fn group_control_terminal_sources_keep_other_members_but_dissolution_overrides_stale_roles() {
    use crate::node::AccountGroupRole;
    let dir = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let owner = node(&dir.path().join("owner"), &account);
    let member = node(&dir.path().join("member"), &account);
    let reference = node(&dir.path().join("reference"), &account);
    reference
        .set_device_sync_category(SyncCategory::History, false)
        .unwrap();
    let group = group_inventory_legacy_fixture(&owner, &member, "Terminal observation");
    copy_public_group(&member, &owner, group);
    for source in [&owner, &member] {
        let document = group_control_source_document(source, group);
        reference
            .account_documents
            .lock()
            .unwrap()
            .merge(document.meta.clone(), document.payload())
            .unwrap();
    }
    assert_eq!(
        reference.account_group_access(group).unwrap().role,
        AccountGroupRole::Owner
    );
    owner.dissolve_channel(group).await.unwrap();
    let terminal = group_control_source_document(&owner, group);
    reference
        .account_documents
        .lock()
        .unwrap()
        .merge(terminal.meta.clone(), terminal.payload())
        .unwrap();
    assert_eq!(
        reference.account_group_access(group).unwrap().role,
        AccountGroupRole::Dissolved,
        "a stale Member head cannot resurrect a group with a signed terminal source observation"
    );
    assert!(reference.channel_members(group).is_empty());
}

#[tokio::test]
async fn group_control_current_account_binding_replacement_revokes_old_owner_observation() {
    use crate::node::AccountGroupRole;
    let dir = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let owner = node(&dir.path().join("owner"), &account);
    let member = node(&dir.path().join("member"), &account);
    let group = group_inventory_legacy_fixture(&owner, &member, "Binding replacement");
    copy_public_group(&member, &owner, group);
    let inventory = group_inventory_source_document(&owner, group);
    member
        .account_documents
        .lock()
        .unwrap()
        .merge(inventory.meta.clone(), inventory.payload())
        .unwrap();
    let document = group_control_source_document(&owner, group);
    member
        .account_documents
        .lock()
        .unwrap()
        .merge(document.meta.clone(), document.payload())
        .unwrap();
    let member_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let member_port = member_listener.local_addr().unwrap().port();
    member
        .configure_privacy(
            &dir.path().join("member"),
            "pw",
            &member.signed_announce("Member", member_port),
            std::sync::Arc::new(crate::discovery::DiscoveryVisibility::default()),
        )
        .unwrap();
    let prior = owner.signed_announce("Owner", 1);
    member
        .roster
        .lock()
        .unwrap()
        .update(&prior, "127.0.0.1".parse().unwrap(), &member.user_id());
    member.cached_peer_snapshot().unwrap();
    assert_eq!(
        member.account_group_access(group).unwrap().role,
        AccountGroupRole::Owner
    );
    let warm_inventory = member.group_inventory_references();
    assert!(
        warm_inventory
            .values()
            .any(|reference| reference.source_device == owner.user_id())
    );
    assert_eq!(member.group_inventory_references(), warm_inventory);
    let live_before_replacement = member
        .inventory_live_binding_checks
        .load(std::sync::atomic::Ordering::Relaxed);
    let replacement = Account::generate();
    let secret = owner.identity.secret_bytes();
    let replacement_path = dir.path().join("replacement");
    let current_owner = node_with_identity(
        &replacement_path,
        &replacement,
        DeviceIdentity::from_secret_bytes(secret.0, secret.1),
    );
    copy_public_group(&owner, &current_owner, group);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let current = crate::discovery::Announce::new_with_account(
        &current_owner.identity,
        &replacement,
        "Owner moved account",
        port,
    );
    current_owner
        .configure_privacy(
            &replacement_path,
            "pw",
            &current,
            std::sync::Arc::new(crate::discovery::DiscoveryVisibility::default()),
        )
        .unwrap();
    let server = tokio::spawn(current_owner.clone().run_accept_loop(listener));
    member
        .roster
        .lock()
        .unwrap()
        .update(&current, "127.0.0.1".parse().unwrap(), &member.user_id());
    let change = member
        .account_binding_changes(&account.account_id())
        .pop()
        .unwrap();
    member
        .accept_account_binding_change_guarded(&change, |commit| commit())
        .await
        .unwrap();
    let after_replacement = member.group_inventory_references();
    assert!(
        after_replacement
            .values()
            .all(|reference| reference.source_device != owner.user_id()),
        "warm intrinsic inventory validation must not preserve replaced account binding"
    );
    assert!(
        member
            .inventory_live_binding_checks
            .load(std::sync::atomic::Ordering::Relaxed)
            > live_before_replacement
    );
    server.abort();
    let _ = server.await;
    assert_eq!(
        member.account_group_access(group).unwrap().role,
        AccountGroupRole::Member
    );
    assert_eq!(
        member.channel_owner(group),
        owner.user_id(),
        "public signer identity must remain unchanged"
    );
}

#[test]
fn group_control_old_head_replay_and_reopen_preserve_the_latest_signed_observation() {
    use crate::eventlog::EventKind;
    let dir = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let owner = node(&dir.path().join("owner"), &account);
    let member = node(&dir.path().join("member"), &Account::generate());
    let group = group_inventory_legacy_fixture(&owner, &member, "Head replay");
    copy_public_group(&member, &owner, group);
    let old = group_control_source_document(&owner, group);
    owner
        .append_event(
            group,
            EventKind::ChannelOwnerTransfer,
            member.user_id().into_bytes(),
        )
        .unwrap();
    owner.process_channel(group);
    settle_group_metadata(&owner, group);
    let current = group_control_source_document(&owner, group);
    let store_path = dir.path().join("store");
    let mut store =
        AccountDocumentStore::open(&store_path, "pw", &account.public().ed25519_pub).unwrap();
    assert!(store.merge(old.meta.clone(), old.payload()).unwrap());
    assert!(
        store
            .merge(current.meta.clone(), current.payload())
            .unwrap()
    );
    assert!(!store.merge(old.meta.clone(), old.payload()).unwrap());
    drop(store);
    let store =
        AccountDocumentStore::open(&store_path, "pw", &account.public().ed25519_pub).unwrap();
    assert_eq!(
        store.get(&current.meta.key).unwrap().unwrap().payload(),
        current.payload()
    );
    assert_eq!(
        store
            .list(AccountDocumentDomain::GroupControl, None, 64)
            .len(),
        1
    );
}

#[test]
fn group_control_restored_older_public_state_cannot_republish_a_newer_own_head_as_owner() {
    use crate::{
        eventlog::EventKind,
        node::{AccountGroupExecution, AccountGroupRole},
    };
    let dir = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let owner = node(&dir.path().join("owner"), &account);
    let external = node(&dir.path().join("external"), &Account::generate());
    let group = group_inventory_legacy_fixture(&owner, &external, "Restored public prefix");
    copy_public_group(&external, &owner, group);
    let secret = owner.identity.secret_bytes();
    let restored = node_with_identity(
        &dir.path().join("restored"),
        &account,
        DeviceIdentity::from_secret_bytes(secret.0, secret.1),
    );
    copy_public_group(&owner, &restored, group);
    owner
        .append_event(
            group,
            EventKind::ChannelOwnerTransfer,
            external.user_id().into_bytes(),
        )
        .unwrap();
    owner.process_channel(group);
    settle_group_metadata(&owner, group);
    let current = group_control_source_document(&owner, group);
    restored
        .account_documents
        .lock()
        .unwrap()
        .merge(current.meta.clone(), current.payload())
        .unwrap();
    let access = restored.account_group_access(group).unwrap();
    assert_eq!(access.role, AccountGroupRole::Member);
    assert_eq!(access.execution, AccountGroupExecution::Reconciling);
    restored.publish_account_group_access(&mut None);
    let retained = restored
        .account_document(&current.meta.key)
        .unwrap()
        .unwrap();
    assert_eq!(retained.meta, current.meta);
    assert_eq!(
        retained.payload(),
        current.payload(),
        "stale public replay must not create a higher-revision Owner head"
    );
}

#[test]
fn group_control_rejected_parent_cannot_hide_a_later_applied_owner_transfer_on_restore() {
    use crate::{
        channel::{ChannelMeta, new_channel_id},
        eventlog::{Event, EventKind},
        node::AccountGroupRole,
    };
    let dir = tempfile::tempdir().unwrap();
    let owner = node(&dir.path().join("owner"), &Account::generate());
    let account = Account::generate();
    let source = node(&dir.path().join("source"), &account);
    let recipient = node(&dir.path().join("recipient"), &Account::generate());
    let group = new_channel_id();
    let genesis = Event::new(
        &owner.identity,
        group,
        1,
        vec![],
        1,
        1,
        EventKind::MembershipChange,
        ChannelMeta {
            name: "Rejected parent causal knowledge".into(),
            members: vec![
                owner.identity.public(),
                source.identity.public(),
                recipient.identity.public(),
            ],
            epoch: 0,
            owner: owner.user_id(),
        }
        .encode(),
    );
    let first = (2..18)
        .map(|clock| {
            Event::new(
                &owner.identity,
                group,
                2,
                vec![genesis.id],
                2,
                clock,
                EventKind::ChannelOwnerTransfer,
                source.user_id().into_bytes(),
            )
        })
        .min_by_key(|event| event.id)
        .unwrap();
    let rejected = (18..1042)
        .map(|clock| {
            Event::new(
                &owner.identity,
                group,
                3,
                vec![genesis.id],
                2,
                clock,
                EventKind::ChannelOwnerTransfer,
                recipient.user_id().into_bytes(),
            )
        })
        .find(|event| event.id > first.id)
        .expect("signed competing owner decision");
    for event in [&genesis, &first, &rejected] {
        source.log.lock().unwrap().append(event.clone()).unwrap();
    }
    source.process_channel(group);
    settle_group_metadata(&source, group);
    assert_eq!(source.channel_owner(group), source.user_id());
    let keys = source.identity.secret_bytes();
    let restored = node_with_identity(
        &dir.path().join("restored"),
        &account,
        DeviceIdentity::from_secret_bytes(keys.0, keys.1),
    );
    copy_public_group(&source, &restored, group);
    let applied_seq = source
        .append_event(
            group,
            EventKind::ChannelOwnerTransfer,
            recipient.user_id().into_bytes(),
        )
        .unwrap();
    let applied = source
        .log
        .lock()
        .unwrap()
        .authored_event(
            group,
            crate::eventlog::event::Author::from_ed25519(source.identity.public().ed25519_pub),
            applied_seq,
        )
        .unwrap()
        .unwrap()
        .id;
    source.process_channel(group);
    settle_group_metadata(&source, group);
    assert_eq!(
        source.channel_owner(group),
        recipient.user_id(),
        "the existing full reducer applies the valid new owner's transfer"
    );
    assert!(
        !source
            .account_group_projection(group)
            .unwrap()
            .is_authorized(applied)
            .unwrap(),
        "the rejected competing parent means the historical authorized index omits this applied decision"
    );
    let latest = group_control_source_document(&source, group);
    restored
        .account_documents
        .lock()
        .unwrap()
        .merge(latest.meta.clone(), latest.payload())
        .unwrap();
    restored.publish_account_group_access(&mut None);
    assert!(
        restored.account_document_meta(&latest.meta.key) == Some(latest.meta.clone()),
        "knowledge of an applied role decision must survive its rejected parent; restored B must not republish Owner"
    );
    assert_eq!(
        restored.account_group_access(group).unwrap().role,
        AccountGroupRole::Member
    );
}

#[test]
fn group_control_unreadable_latest_own_head_cannot_be_overwritten_by_a_restored_owner() {
    use crate::{eventlog::EventKind, node::AccountGroupRole};
    let dir = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let owner = node(&dir.path().join("owner"), &account);
    let external = node(&dir.path().join("external"), &Account::generate());
    let group = group_inventory_legacy_fixture(&owner, &external, "Unreadable latest authority");
    copy_public_group(&external, &owner, group);
    let keys = owner.identity.secret_bytes();
    let restored = node_with_identity(
        &dir.path().join("restored"),
        &account,
        DeviceIdentity::from_secret_bytes(keys.0, keys.1),
    );
    copy_public_group(&owner, &restored, group);
    owner
        .append_event(
            group,
            EventKind::ChannelOwnerTransfer,
            external.user_id().into_bytes(),
        )
        .unwrap();
    owner.process_channel(group);
    settle_group_metadata(&owner, group);
    let latest = group_control_source_document(&owner, group);
    restored
        .account_documents
        .lock()
        .unwrap()
        .merge(latest.meta.clone(), latest.payload())
        .unwrap();
    restored
        .account_documents
        .lock()
        .unwrap()
        .remove_blob_for_test(latest.meta.content_hash);
    restored.publish_account_group_access(&mut None);
    assert!(
        restored.account_document_meta(&latest.meta.key) == Some(latest.meta.clone()),
        "an unreadable durable latest-source floor must not be replaced by an older local Owner projection"
    );
    assert_eq!(
        restored.account_group_access(group).unwrap().role,
        AccountGroupRole::Unknown
    );
}

#[tokio::test]
async fn group_control_source_leave_is_individual_and_all_known_left_sources_project_left() {
    use crate::{
        channel::{ChannelMeta, new_channel_id},
        eventlog::{Event, EventKind},
        node::AccountGroupRole,
    };
    let dir = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let owner = node(&dir.path().join("owner"), &Account::generate());
    let first = node(&dir.path().join("first"), &account);
    let second = node(&dir.path().join("second"), &account);
    let reference = node(&dir.path().join("reference"), &account);
    let group = new_channel_id();
    let genesis = Event::new(
        &owner.identity,
        group,
        1,
        vec![],
        1,
        1,
        EventKind::MembershipChange,
        ChannelMeta {
            name: "Individual source departures".into(),
            members: vec![
                owner.identity.public(),
                first.identity.public(),
                second.identity.public(),
            ],
            epoch: 0,
            owner: owner.user_id(),
        }
        .encode(),
    );
    for node in [&owner, &first, &second] {
        node.log.lock().unwrap().append(genesis.clone()).unwrap();
        node.process_channel(group);
        settle_group_metadata(node, group);
    }
    for source in [&first, &second] {
        let document = group_control_source_document(source, group);
        reference
            .account_documents
            .lock()
            .unwrap()
            .merge(document.meta.clone(), document.payload())
            .unwrap();
    }
    first.leave_channel(group).await.unwrap();
    let left = group_control_source_document(&first, group);
    reference
        .account_documents
        .lock()
        .unwrap()
        .merge(left.meta.clone(), left.payload())
        .unwrap();
    let access = reference.account_group_access(group).unwrap();
    assert_eq!(
        access.role,
        AccountGroupRole::Member,
        "one source departure must retain another accepted sibling"
    );
    assert_eq!(access.sources.len(), 1);
    assert_eq!(access.sources[0].device, second.identity.public());
    second.leave_channel(group).await.unwrap();
    let left = group_control_source_document(&second, group);
    reference
        .account_documents
        .lock()
        .unwrap()
        .merge(left.meta.clone(), left.payload())
        .unwrap();
    assert_eq!(
        reference.account_group_access(group).unwrap().role,
        AccountGroupRole::Left
    );
}

#[tokio::test]
async fn sequential_legacy_departures_retain_only_a_whole_account_closed_source() {
    use crate::{
        channel::{ChannelMeta, new_channel_id},
        eventlog::{Event, EventKind},
        node::{AccountGroupRole, account_group::wire::GroupControlHead},
    };
    let dir = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let owner = node(&dir.path().join("owner"), &Account::generate());
    let first = node(&dir.path().join("first"), &account);
    let second = node(&dir.path().join("second"), &account);
    let reference = node(&dir.path().join("reference"), &account);
    let group = new_channel_id();
    let genesis = Event::new(
        &owner.identity,
        group,
        1,
        vec![],
        1,
        1,
        EventKind::MembershipChange,
        ChannelMeta {
            name: "Sequential whole-account closure".into(),
            members: vec![
                owner.identity.public(),
                first.identity.public(),
                second.identity.public(),
            ],
            epoch: 0,
            owner: owner.user_id(),
        }
        .encode(),
    );
    for source in [&first, &second] {
        source.log.lock().unwrap().append(genesis.clone()).unwrap();
        source.process_channel(group);
        settle_group_metadata(source, group);
    }
    // Each physical source must actually know its sibling's certified binding,
    // otherwise its individual departure cannot observe that remaining member.
    let first_member = group_control_source_document(&first, group);
    let second_member = group_control_source_document(&second, group);
    for (target, document) in [
        (&first, &second_member),
        (&second, &first_member),
        (&reference, &first_member),
        (&reference, &second_member),
    ] {
        target
            .account_documents
            .lock()
            .unwrap()
            .merge(document.meta.clone(), document.payload())
            .unwrap();
    }
    first.leave_channel(group).await.unwrap();
    let first_left = group_control_source_document(&first, group);
    let first_head =
        GroupControlHead::decode(first_left.payload(), &account.public().ed25519_pub).unwrap();
    assert_eq!(first_head.access.source.role, AccountGroupRole::Left);
    assert_eq!(first_head.access.observation.role, AccountGroupRole::Member);
    assert_eq!(first_head.access.observation.sources.len(), 1);
    assert_eq!(
        first_head.access.observation.sources[0].source.device,
        second.identity.public()
    );
    reference
        .account_documents
        .lock()
        .unwrap()
        .merge(first_left.meta.clone(), first_left.payload())
        .unwrap();
    let before = reference.account_group_access_with_closed(group).unwrap();
    assert_eq!(before.role, AccountGroupRole::Member);
    assert_eq!(before.sources.len(), 1);
    assert_eq!(before.sources[0].device, second.identity.public());
    // B's final signed cut contains A's real departure before B leaves.
    let first_leave = first
        .log
        .lock()
        .unwrap()
        .events(&group)
        .unwrap()
        .into_iter()
        .find(|event| event.kind == EventKind::ChannelLeave)
        .unwrap()
        .clone();
    second.log.lock().unwrap().append(first_leave).unwrap();
    second.process_channel(group);
    settle_group_metadata(&second, group);
    second
        .account_documents
        .lock()
        .unwrap()
        .merge(first_left.meta.clone(), first_left.payload())
        .unwrap();
    second.leave_channel(group).await.unwrap();
    let second_left = group_control_source_document(&second, group);
    let second_head =
        GroupControlHead::decode(second_left.payload(), &account.public().ed25519_pub).unwrap();
    assert_eq!(second_head.access.source.role, AccountGroupRole::Left);
    assert_eq!(second_head.access.observation.role, AccountGroupRole::Left);
    assert!(second_head.access.observation.sources.is_empty());
    assert!(first_head.access.compatible(&second_head.access));
    reference
        .account_documents
        .lock()
        .unwrap()
        .merge(second_left.meta.clone(), second_left.payload())
        .unwrap();
    let closed = reference.account_group_access_with_closed(group).unwrap();
    assert_eq!(closed.role, AccountGroupRole::Left);
    assert_eq!(
        closed.sources.len(),
        1,
        "an earlier individual departure that still observed an active sibling is not a whole-account closure source"
    );
    assert_eq!(closed.sources[0].device, second.identity.public());
    assert_eq!(
        closed.sources[0].lifetime,
        second_head.access.source.lifetime
    );
}

#[tokio::test]
async fn captured_initial_account_upgrade_never_resurrects_a_completed_legacy_departure() {
    use crate::{
        eventlog::EventKind,
        node::{
            AccountGroupRole,
            channel_account_authority::{AccountAuthorityControl, AccountGrant},
        },
    };
    let dir = tempfile::tempdir().unwrap();
    let owner_account = Account::generate();
    let member_account = Account::generate();
    let owner = node(&dir.path().join("owner"), &owner_account);
    let member = node(&dir.path().join("member"), &member_account);
    let group = owner
        .create_channel("Captured legacy cutover", vec![member.identity.public()])
        .await
        .unwrap();
    let initial = owner
        .log
        .lock()
        .unwrap()
        .events(&group)
        .unwrap()
        .into_iter()
        .collect::<Vec<_>>();
    for event in &initial {
        member.log.lock().unwrap().append(event.clone()).unwrap();
    }
    member.process_channel(group);
    settle_group_metadata(&member, group);
    assert!(
        member
            .account_group_projection(group)
            .unwrap()
            .authority
            .current_event()
            .is_none()
    );
    assert_eq!(
        member.account_group_access(group).unwrap().role,
        AccountGroupRole::Member
    );
    // Capture an actual owner-signed initial cut on its own causal branch.
    // A later owner rename makes its clock strictly greater than the member's
    // departure without inserting that cut into the member's local history.
    owner
        .rename_channel(group, "Owner comparison branch")
        .await
        .unwrap();
    let legacy = owner.account_group_projection(group).unwrap();
    let mut grants = std::collections::BTreeMap::new();
    let mut bindings = Vec::new();
    for accepted in &legacy.accepted {
        let (source, incarnation) = if accepted.public == owner.identity.public() {
            (&owner, [1; 16])
        } else {
            assert_eq!(accepted.public, member.identity.public());
            (&member, [2; 16])
        };
        let proof = source.own_group_proof();
        grants.insert(
            source.account.public().ed25519_pub,
            AccountGrant {
                incarnation,
                pending: false,
                original: proof.clone(),
                membership_event: accepted.membership_event,
                acceptance_event: accepted.acceptance_event,
            },
        );
        bindings.push(proof);
    }
    let cut = AccountAuthorityControl {
        version: 1,
        previous: None,
        issuer: owner.own_group_proof(),
        owner_account: owner.account.public().ed25519_pub,
        grants: grants.into_values().collect(),
        revoked: vec![],
        legacy_bindings: bindings,
        account_signature: vec![],
    };
    owner
        .append_event(
            group,
            EventKind::ChannelAccountAuthority,
            cut.signed_encode(group, &owner.account),
        )
        .unwrap();
    let upgrade_id = owner
        .log
        .lock()
        .unwrap()
        .events(&group)
        .unwrap()
        .into_iter()
        .find(|event| event.kind == EventKind::ChannelAccountAuthority)
        .unwrap()
        .id;
    owner.process_channel(group);
    settle_group_metadata(&owner, group);
    assert_eq!(
        owner
            .account_group_projection(group)
            .unwrap()
            .authority
            .current_event(),
        Some(upgrade_id),
        "the captured cutover must be an actually admitted owner decision"
    );
    let captured = owner
        .log
        .lock()
        .unwrap()
        .events(&group)
        .unwrap()
        .into_iter()
        .collect::<Vec<_>>();
    assert!(
        member
            .account_group_projection(group)
            .unwrap()
            .authority
            .current_event()
            .is_none(),
        "the real departure must use the legacy protocol, not an altered modern payload"
    );
    member.leave_channel(group).await.unwrap();
    let before = member.account_group_access_with_closed(group).unwrap();
    assert_eq!(before.role, AccountGroupRole::Left);
    assert_eq!(before.sources.len(), 1);
    let closed = before.sources[0].lifetime.clone();
    member
        .delete_left_group_if(&member.account_id(), group, |commit| commit())
        .unwrap();
    assert!(
        member
            .conversation_personal_state(&DocumentConversation::Channel(hex::encode(
                group.as_bytes()
            )))
            .local_cleanup_complete
    );
    // Deliver the valid captured owner branch only after the completed departure.
    for event in captured {
        member.log.lock().unwrap().append(event).unwrap();
    }
    member.process_channel(group);
    settle_group_metadata(&member, group);
    let after = member.account_group_access_with_closed(group).unwrap();
    assert_eq!(
        after.role,
        AccountGroupRole::Left,
        "an automatic format cutover cannot rejoin a departed account"
    );
    assert!(!after.sources.is_empty());
    assert!(after.sources.iter().all(|source| source.lifetime == closed));
    member
        .delete_left_group_if(&member.account_id(), group, |commit| commit())
        .unwrap();
}

#[tokio::test]
async fn initial_upgrade_after_observed_departure_preserves_legacy_cleanup_provenance() {
    use crate::{
        eventlog::EventKind,
        node::{
            AccountGroupRole,
            account_group::wire::GroupControlHead,
            channel_account_authority::{AccountAuthorityControl, AccountGrant},
        },
    };
    let dir = tempfile::tempdir().unwrap();
    let owner = node(&dir.path().join("owner"), &Account::generate());
    let member = node(&dir.path().join("member"), &Account::generate());
    let group = owner
        .create_channel("Already observed departure", vec![member.identity.public()])
        .await
        .unwrap();
    copy_public_group(&owner, &member, group);
    member.leave_channel(group).await.unwrap();
    let closed = member
        .account_group_access_with_closed(group)
        .unwrap()
        .sources[0]
        .lifetime
        .clone();
    copy_public_group(&member, &owner, group);
    let projection = owner.account_group_projection(group).unwrap();
    assert!(projection.authority.current_event().is_none());
    let accepted = projection
        .accepted
        .iter()
        .find(|accepted| accepted.public == owner.identity.public())
        .unwrap();
    let proof = owner.own_group_proof();
    let cut = AccountAuthorityControl {
        version: 1,
        previous: None,
        issuer: proof.clone(),
        owner_account: owner.account.public().ed25519_pub,
        grants: vec![AccountGrant {
            incarnation: [1; 16],
            pending: false,
            original: proof.clone(),
            membership_event: accepted.membership_event,
            acceptance_event: accepted.acceptance_event,
        }],
        revoked: vec![],
        legacy_bindings: vec![proof],
        account_signature: vec![],
    };
    owner
        .append_event(
            group,
            EventKind::ChannelAccountAuthority,
            cut.signed_encode(group, &owner.account),
        )
        .unwrap();
    owner.process_channel(group);
    settle_group_metadata(&owner, group);
    assert!(
        owner
            .account_group_projection(group)
            .unwrap()
            .authority
            .current_event()
            .is_some(),
        "only proven departed accepted bindings may be omitted from the initial cut"
    );
    copy_public_group(&owner, &member, group);
    let after = member.account_group_access_with_closed(group).unwrap();
    assert_eq!(after.role, AccountGroupRole::Left);
    assert!(after.sources.iter().any(|source| source.lifetime == closed));
    member
        .delete_left_group_if(&member.account_id(), group, |commit| commit())
        .unwrap();
    let document = group_control_source_document(&member, group);
    let head =
        GroupControlHead::decode(document.payload(), &member.account.public().ed25519_pub).unwrap();
    assert!(head.valid(&member.account.public().ed25519_pub));
    assert_eq!(head.access.observation.role, AccountGroupRole::Left);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn initial_upgrade_whole_cohort_closure_reaches_a_history_free_certified_reference() {
    initial_upgrade_whole_cohort_closure_case(false).await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn initial_upgrade_partly_observed_cohort_closure_reaches_a_history_free_reference() {
    initial_upgrade_whole_cohort_closure_case(true).await;
}
async fn initial_upgrade_whole_cohort_closure_case(observed_first: bool) {
    use crate::{
        discovery::roster::PeerRecord,
        eventlog::EventKind,
        node::{
            AccountGroupRole, SyncCategory,
            account_devices::AccountDevice,
            account_group::wire::GroupControlHead,
            channel_account_authority::{AccountAuthorityControl, AccountGrant},
        },
    };
    use std::{sync::Arc, time::Instant};
    let dir = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let owner = node(&dir.path().join("owner"), &Account::generate());
    let first = node(&dir.path().join("first"), &account);
    let second = node(&dir.path().join("second"), &account);
    let reference = node(&dir.path().join("reference"), &account);
    let group = owner
        .create_channel(
            "Initial cohort closure",
            vec![first.identity.public(), second.identity.public()],
        )
        .await
        .unwrap();
    copy_public_group(&owner, &first, group);
    copy_public_group(&owner, &second, group);
    if observed_first {
        first.leave_channel(group).await.unwrap();
        copy_public_group(&first, &owner, group);
    }
    let legacy = owner.account_group_projection(group).unwrap();
    let mut grants = std::collections::BTreeMap::new();
    let mut bindings = vec![];
    for accepted in legacy.accepted.iter().filter(|member| {
        legacy
            .state
            .as_ref()
            .unwrap()
            .members()
            .contains(&member.public)
    }) {
        let source = [&owner, &first, &second]
            .into_iter()
            .find(|source| source.identity.public() == accepted.public)
            .unwrap();
        let proof = source.own_group_proof();
        // Keep the grant's primary original distinct from the exporting
        // first device, so its old physical closure cannot be relabeled.
        let primary = if source.account_id() == account.account_id() {
            second.own_group_proof()
        } else {
            proof.clone()
        };
        grants
            .entry(source.account.public().ed25519_pub)
            .or_insert(AccountGrant {
                incarnation: if source.account_id() == owner.account_id() {
                    [1; 16]
                } else {
                    [2; 16]
                },
                pending: false,
                original: primary,
                membership_event: accepted.membership_event,
                acceptance_event: accepted.acceptance_event,
            });
        bindings.push(proof);
    }
    let control = AccountAuthorityControl {
        version: 1,
        previous: None,
        issuer: owner.own_group_proof(),
        owner_account: owner.account.public().ed25519_pub,
        grants: grants.into_values().collect(),
        revoked: vec![],
        legacy_bindings: bindings,
        account_signature: vec![],
    };
    owner
        .append_event(
            group,
            EventKind::ChannelAccountAuthority,
            control.signed_encode(group, &owner.account),
        )
        .unwrap();
    owner.process_channel(group);
    settle_group_metadata(&owner, group);
    let upgrade = owner
        .account_group_projection(group)
        .unwrap()
        .authority
        .current_event()
        .unwrap();
    if !observed_first {
        first.leave_channel(group).await.unwrap();
    }
    second.leave_channel(group).await.unwrap();
    let leaves: Vec<_> = [&first, &second]
        .into_iter()
        .map(|source| {
            source
                .log
                .lock()
                .unwrap()
                .events(&group)
                .unwrap()
                .into_iter()
                .find(|event| event.kind == EventKind::ChannelLeave)
                .unwrap()
                .clone()
        })
        .collect();
    copy_public_group(&owner, &first, group);
    assert_eq!(
        first.account_group_access(group).unwrap().role,
        AccountGroupRole::Member,
        "one departed original cannot close its still-active sibling"
    );
    first.log.lock().unwrap().append(leaves[1].clone()).unwrap();
    first.process_channel(group);
    settle_group_metadata(&first, group);
    assert_eq!(
        first.account_group_access_with_closed(group).unwrap().role,
        AccountGroupRole::Left
    );
    let document = group_control_source_document(&first, group);
    let head = GroupControlHead::decode(document.payload(), &account.public().ed25519_pub).unwrap();
    assert!(head.valid(&account.public().ed25519_pub));
    assert_eq!(head.access.observation.role, AccountGroupRole::Left);
    assert_eq!(
        head.access.source.lifetime.member,
        first.identity.public(),
        "legacy closure must retain the exporting original's exact physical lifetime"
    );
    let ids: Vec<_> = head.access.controls.iter().map(|event| event.id).collect();
    assert!(ids.contains(&upgrade));
    for leave in &leaves {
        assert!(
            ids.contains(&leave.id),
            "the negative proof needs every original departure"
        );
    }
    for target in [&first, &reference] {
        for source in [&first, &reference] {
            target
                .account_devices
                .lock()
                .unwrap()
                .insert(AccountDevice {
                    public: source.identity.public(),
                    certificate: account.certify(&source.identity.public().ed25519_pub),
                })
                .unwrap();
        }
        target
            .set_device_sync_category(SyncCategory::History, false)
            .unwrap();
    }
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let serving = Arc::clone(&first);
    let task = tokio::spawn(async move { Box::pin(serving.run_accept_loop(listener)).await });
    let peer = PeerRecord {
        public: first.identity.public(),
        addr: address,
        name: "closed original".into(),
        account_id: Some(account.account_id()),
        last_seen: Instant::now(),
        post_office: false,
        routes: vec![],
    };
    let mut cursor = sync::DocumentSyncCursor::control();
    let exchange = tokio::time::timeout(std::time::Duration::from_secs(8), async {
        for _ in 0..4 {
            reference
                .pull_account_documents_page(&peer, &mut cursor)
                .await
                .unwrap();
            if reference.account_document_meta(&document.meta.key) == Some(document.meta.clone()) {
                break;
            }
        }
    })
    .await;
    task.abort();
    let _ = task.await;
    exchange.unwrap();
    assert_eq!(
        reference.account_document_meta(&document.meta.key),
        Some(document.meta.clone())
    );
    let closed = reference.account_group_access_with_closed(group).unwrap();
    assert_eq!(closed.role, AccountGroupRole::Left);
    assert!(!closed.sources.is_empty());
    assert!(
        reference
            .log
            .lock()
            .unwrap()
            .events(&group)
            .unwrap()
            .is_empty(),
        "mandatory authority proof must work without optional history"
    );
}

#[tokio::test]
async fn group_control_terminal_source_invalidates_other_cached_lifetimes_before_reinvite() {
    group_control_terminal_source_case(true).await;
}

#[tokio::test]
async fn group_control_unacknowledged_conflicting_sources_remain_reconciling() {
    group_control_terminal_source_case(false).await;
}

async fn group_control_terminal_source_case(acknowledge: bool) {
    use crate::{
        channel::{ChannelMeta, new_channel_id},
        eventlog::{Event, EventKind},
        node::AccountGroupRole,
    };
    let dir = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let owner = node(&dir.path().join("owner"), &Account::generate());
    let first = node(&dir.path().join("first"), &account);
    let second = node(&dir.path().join("second"), &account);
    let reference = node(&dir.path().join("reference"), &account);
    let group = new_channel_id();
    let genesis = Event::new(
        &owner.identity,
        group,
        1,
        vec![],
        1,
        1,
        EventKind::MembershipChange,
        ChannelMeta {
            name: "Mixed source lifetime removal".into(),
            members: vec![
                owner.identity.public(),
                first.identity.public(),
                second.identity.public(),
            ],
            epoch: 0,
            owner: owner.user_id(),
        }
        .encode(),
    );
    owner.log.lock().unwrap().append(genesis).unwrap();
    owner.process_channel(group);
    settle_group_metadata(&owner, group);
    for source in [&first, &second] {
        copy_public_group(&owner, source, group);
    }
    let _first_prior = group_control_source_document(&first, group);
    let stale = group_control_source_document(&second, group);
    if acknowledge {
        first
            .account_documents
            .lock()
            .unwrap()
            .merge(stale.meta.clone(), stale.payload())
            .unwrap();
    }
    reference
        .account_documents
        .lock()
        .unwrap()
        .merge(stale.meta.clone(), stale.payload())
        .unwrap();
    assert_eq!(
        reference.account_group_access(group).unwrap().role,
        AccountGroupRole::Member
    );
    owner
        .append_event(
            group,
            EventKind::MembershipChange,
            ChannelMeta {
                name: "Mixed source lifetime removal".into(),
                members: vec![owner.identity.public()],
                epoch: 1,
                owner: owner.user_id(),
            }
            .encode(),
        )
        .unwrap();
    owner.process_channel(group);
    settle_group_metadata(&owner, group);
    copy_public_group(&owner, &first, group);
    let terminal = group_control_source_document(&first, group);
    reference
        .account_documents
        .lock()
        .unwrap()
        .merge(terminal.meta.clone(), terminal.payload())
        .unwrap();
    let access = reference.account_group_access(group).unwrap();
    if !acknowledge {
        assert_eq!(
            access.role,
            AccountGroupRole::Unknown,
            "reference cannot invent causal ordering between unacknowledged conflicting source observations"
        );
        assert_eq!(
            access.execution,
            crate::node::AccountGroupExecution::Reconciling
        );
        return;
    }
    assert_eq!(
        access.role,
        AccountGroupRole::Left,
        "one source carries actual owner-signed removal of both sources; the other writer's cached Member must be invalidated"
    );
    assert!(access.sources.is_empty());
    reference
        .account_documents
        .lock()
        .unwrap()
        .merge(stale.meta.clone(), stale.payload())
        .unwrap();
    assert_eq!(
        reference.account_group_access(group).unwrap().role,
        AccountGroupRole::Left
    );
    assert!(
        reference.channel_members(group).is_empty(),
        "reference must still have no installed public group"
    );
    second
        .account_documents
        .lock()
        .unwrap()
        .merge(terminal.meta.clone(), terminal.payload())
        .unwrap();
    owner
        .append_event(
            group,
            EventKind::MembershipChange,
            ChannelMeta {
                name: "Mixed source lifetime removal".into(),
                members: vec![owner.identity.public(), second.identity.public()],
                epoch: 2,
                owner: owner.user_id(),
            }
            .encode_invitation(),
        )
        .unwrap();
    owner.process_channel(group);
    settle_group_metadata(&owner, group);
    copy_public_group(&owner, &second, group);
    let invited = group_control_source_document(&second, group);
    reference
        .account_documents
        .lock()
        .unwrap()
        .merge(invited.meta.clone(), invited.payload())
        .unwrap();
    let access = reference.account_group_access(group).unwrap();
    assert_eq!(access.role, AccountGroupRole::Invited);
    let fresh = access.sources[0].lifetime.clone();
    let old = crate::node::account_group::wire::GroupControlHead::decode(
        stale.payload(),
        &account.public().ed25519_pub,
    )
    .unwrap();
    assert_ne!(fresh.membership, old.access.source.lifetime.membership);
    assert!(fresh.acceptance.is_none());
    second.accept_channel_invite(group).await.unwrap();
    let accepted = group_control_source_document(&second, group);
    reference
        .account_documents
        .lock()
        .unwrap()
        .merge(accepted.meta.clone(), accepted.payload())
        .unwrap();
    let access = reference.account_group_access(group).unwrap();
    assert_eq!(access.role, AccountGroupRole::Member);
    assert_eq!(access.sources[0].lifetime.membership, fresh.membership);
    assert!(access.sources[0].lifetime.acceptance.is_some());
    assert!(reference.channel_members(group).is_empty());
}

#[tokio::test]
async fn group_control_fresh_reinvite_keeps_private_causal_ancestors_out_of_mandatory_metadata() {
    use crate::{eventlog::EventKind, node::AccountGroupRole};
    let dir = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let owner = node(&dir.path().join("owner"), &Account::generate());
    let source = node(&dir.path().join("source"), &account);
    let reference = node(&dir.path().join("reference"), &account);
    let group = group_inventory_legacy_fixture(&owner, &source, "Interleaved private ancestry");
    copy_public_group(&source, &owner, group);
    let _prior = group_control_source_document(&source, group);
    source.leave_channel(group).await.unwrap();
    copy_public_group(&source, &owner, group);
    let left = group_control_source_document(&source, group);
    reference
        .account_documents
        .lock()
        .unwrap()
        .merge(left.meta.clone(), left.payload())
        .unwrap();
    let private = b"private ancestry payload must never enter mandatory access metadata";
    owner
        .append_event(group, EventKind::Message, private.to_vec())
        .unwrap();
    owner
        .add_channel_member(group, source.identity.public())
        .await
        .unwrap();
    copy_public_group(&owner, &source, group);
    source.accept_channel_invite(group).await.unwrap();
    assert_eq!(
        source.account_group_access(group).unwrap().role,
        AccountGroupRole::Member,
        "the full actual DAG validates the fresh invitation through an intervening private event"
    );
    let fresh = group_control_source_document(&source, group);
    assert!(
        fresh.meta.revision > left.meta.revision,
        "current accepted lifetime must publish despite private causal ancestors"
    );
    assert!(
        !fresh
            .payload()
            .windows(private.len())
            .any(|bytes| bytes == private)
    );
    let value: serde_json::Value = serde_json::from_slice(fresh.payload()).unwrap();
    let exported = value["access"]["controls"].as_array().unwrap();
    assert!(
        exported
            .iter()
            .all(|event| event["kind"] != serde_json::json!("Message"))
    );
    reference
        .account_documents
        .lock()
        .unwrap()
        .merge(fresh.meta.clone(), fresh.payload())
        .unwrap();
    let access = reference.account_group_access(group).unwrap();
    assert_eq!(access.role, AccountGroupRole::Member);
    assert!(access.sources[0].lifetime.acceptance.is_some());
    assert!(reference.channel_members(group).is_empty());
}

#[test]
fn group_control_equivalent_source_knowledge_reaches_a_publication_fixed_point() {
    use crate::{
        channel::{ChannelMeta, new_channel_id},
        eventlog::{Event, EventKind},
    };
    let dir = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let owner = node(&dir.path().join("owner"), &Account::generate());
    let first = node(&dir.path().join("first"), &account);
    let second = node(&dir.path().join("second"), &account);
    let group = new_channel_id();
    let genesis = Event::new(
        &owner.identity,
        group,
        1,
        vec![],
        1,
        1,
        EventKind::MembershipChange,
        ChannelMeta {
            name: "Equivalent knowledge".into(),
            members: vec![
                owner.identity.public(),
                first.identity.public(),
                second.identity.public(),
            ],
            epoch: 0,
            owner: owner.user_id(),
        }
        .encode(),
    );
    for source in [&first, &second] {
        source.log.lock().unwrap().append(genesis.clone()).unwrap();
        source.process_channel(group);
        settle_group_metadata(source, group);
    }
    let exchange = || {
        let left = group_control_source_document(&first, group);
        let right = group_control_source_document(&second, group);
        second
            .account_documents
            .lock()
            .unwrap()
            .merge(left.meta.clone(), left.payload())
            .unwrap();
        first
            .account_documents
            .lock()
            .unwrap()
            .merge(right.meta.clone(), right.payload())
            .unwrap();
    };
    for _ in 0..4 {
        exchange();
    }
    let stable_first = group_control_source_document(&first, group);
    let stable_second = group_control_source_document(&second, group);
    for _ in 0..12 {
        exchange();
    }
    assert_eq!(
        group_control_source_document(&first, group).meta,
        stable_first.meta,
        "equivalent source views must not ACK each other's ACK-only revisions forever"
    );
    assert_eq!(
        group_control_source_document(&second, group).meta,
        stable_second.meta
    );
}

#[test]
fn group_control_resource_limit_publishes_a_small_invalidating_head_and_recovers() {
    group_control_resource_limit_case(false, false);
}

#[test]
fn group_control_multifrontier_resource_invalidation_recovers_after_merge_and_reopen() {
    group_control_resource_limit_case(true, false);
}

#[test]
fn group_control_role_control_forks_recover_after_invalidation_merge_and_reopen() {
    group_control_resource_limit_case(true, true);
}

fn group_control_resource_limit_case(multifrontier: bool, role_forks: bool) {
    use crate::{
        channel::ChannelMeta,
        discovery::Announce,
        eventlog::EventKind,
        node::{AccountGroupExecution, AccountGroupRole},
    };
    let dir = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let owner = node(&dir.path().join("owner"), &account);
    let external = node(&dir.path().join("external"), &Account::generate());
    let reference = node(&dir.path().join("reference"), &account);
    let group = group_inventory_legacy_fixture(&owner, &external, "Bounded account sources");
    copy_public_group(&external, &owner, group);
    let prior = group_control_source_document(&owner, group);
    reference
        .account_documents
        .lock()
        .unwrap()
        .merge(prior.meta.clone(), prior.payload())
        .unwrap();
    let mut members = vec![owner.identity.public(), external.identity.public()];
    for _ in 0..66 {
        let device = DeviceIdentity::generate();
        let proof = Announce::new_with_account(&device, &account, "Actual synthetic member", 9);
        owner
            .roster
            .lock()
            .unwrap()
            .update(&proof, "127.0.0.1".parse().unwrap(), &owner.user_id());
        members.push(device.public());
    }
    owner
        .append_event(
            group,
            EventKind::MembershipChange,
            ChannelMeta {
                name: "Bounded account sources".into(),
                members: members.clone(),
                epoch: 1,
                owner: owner.user_id(),
            }
            .encode(),
        )
        .unwrap();
    owner.process_channel(group);
    settle_group_metadata(&owner, group);
    if multifrontier {
        let parents = owner.log.lock().unwrap().heads(&group).unwrap();
        let first = crate::eventlog::Event::new(
            &owner.identity,
            group,
            3,
            parents.clone(),
            3,
            3,
            if role_forks {
                EventKind::MembershipChange
            } else {
                EventKind::Message
            },
            if role_forks {
                ChannelMeta {
                    name: "Concurrent authorized membership".into(),
                    members: members.clone(),
                    epoch: 2,
                    owner: owner.user_id(),
                }
                .encode()
            } else {
                b"private first branch".to_vec()
            },
        );
        let second = crate::eventlog::Event::new(
            &external.identity,
            group,
            1,
            parents,
            3,
            4,
            if role_forks {
                EventKind::ChannelLeave
            } else {
                EventKind::Message
            },
            if role_forks {
                Vec::new()
            } else {
                b"private second branch".to_vec()
            },
        );
        owner.log.lock().unwrap().append(first).unwrap();
        owner.log.lock().unwrap().append(second).unwrap();
        assert_eq!(owner.log.lock().unwrap().heads(&group).unwrap().len(), 2);
        owner.process_channel(group);
        settle_group_metadata(&owner, group);
    }
    let unavailable = group_control_source_document(&owner, group);
    assert!(unavailable.meta.revision > prior.meta.revision);
    assert!(
        unavailable.payload().len() < 32 * 1024,
        "resource fallback reserves a small negative observation"
    );
    reference
        .account_documents
        .lock()
        .unwrap()
        .merge(unavailable.meta.clone(), unavailable.payload())
        .unwrap();
    let access = reference.account_group_access(group).unwrap();
    assert_eq!(access.role, AccountGroupRole::Unknown);
    assert_eq!(access.execution, AccountGroupExecution::Reconciling);
    assert_eq!(
        group_control_source_document(&owner, group).meta,
        unavailable.meta,
        "unchanged resource failure must reach a publication fixed point"
    );
    if multifrontier {
        let secrets = owner.identity.secret_bytes();
        let restored = node_with_identity(
            &dir.path().join("restored"),
            &account,
            DeviceIdentity::from_secret_bytes(secrets.0, secrets.1),
        );
        let mut events: Vec<_> = owner
            .log
            .lock()
            .unwrap()
            .events(&group)
            .unwrap()
            .into_iter()
            .collect();
        events.retain(|event| event.parents.is_empty());
        for event in events {
            restored.log.lock().unwrap().append(event).unwrap();
        }
        restored
            .append_event(
                group,
                EventKind::MembershipChange,
                ChannelMeta {
                    name: "Different authenticated branch".into(),
                    members: vec![restored.identity.public(), external.identity.public()],
                    epoch: 2,
                    owner: restored.user_id(),
                }
                .encode(),
            )
            .unwrap();
        restored
            .append_event(group, EventKind::Message, b"different event one".to_vec())
            .unwrap();
        restored
            .append_event(group, EventKind::Message, b"different event two".to_vec())
            .unwrap();
        restored.process_channel(group);
        settle_group_metadata(&restored, group);
        assert_eq!(
            restored
                .log
                .lock()
                .unwrap()
                .fingerprint_and_len(&group)
                .unwrap()
                .1,
            owner
                .log
                .lock()
                .unwrap()
                .fingerprint_and_len(&group)
                .unwrap()
                .1
        );
        restored
            .account_documents
            .lock()
            .unwrap()
            .merge(unavailable.meta.clone(), unavailable.payload())
            .unwrap();
        restored.publish_account_group_access(&mut None);
        assert_eq!(
            restored.account_document_meta(&unavailable.meta.key),
            Some(unavailable.meta.clone()),
            "a same-length restored prefix missing an original event cannot restore positive authority"
        );
        assert_eq!(
            restored.account_group_access(group).unwrap().role,
            AccountGroupRole::Unknown
        );
        owner
            .append_event(
                group,
                EventKind::Message,
                b"merge both complete original branches".to_vec(),
            )
            .unwrap();
    }
    members.truncate(3);
    owner
        .append_event(
            group,
            EventKind::MembershipChange,
            ChannelMeta {
                name: "Bounded account sources".into(),
                members,
                epoch: 3,
                owner: owner.user_id(),
            }
            .encode(),
        )
        .unwrap();
    owner.process_channel(group);
    settle_group_metadata(&owner, group);
    let secrets = owner.identity.secret_bytes();
    drop(owner);
    let owner = node_with_identity(
        &dir.path().join("owner"),
        &account,
        DeviceIdentity::from_secret_bytes(secrets.0, secrets.1),
    );
    let recovered = group_control_source_document(&owner, group);
    reference
        .account_documents
        .lock()
        .unwrap()
        .merge(recovered.meta.clone(), recovered.payload())
        .unwrap();
    assert_eq!(
        reference.account_group_access(group).unwrap().role,
        AccountGroupRole::Owner
    );
}

#[test]
fn group_control_acknowledges_present_owner_decisions_that_lose_a_canonical_fork() {
    use crate::{
        channel::{ChannelMeta, new_channel_id},
        discovery::Announce,
        eventlog::{Event, EventKind},
        node::AccountGroupRole,
    };
    let dir = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let owner = node(&dir.path().join("owner"), &account);
    let sibling = node(&dir.path().join("sibling"), &account);
    let foreign = node(&dir.path().join("foreign"), &Account::generate());
    let reference = node(&dir.path().join("reference"), &account);
    let group = new_channel_id();
    let genesis = Event::new(
        &owner.identity,
        group,
        1,
        vec![],
        1,
        1,
        EventKind::MembershipChange,
        ChannelMeta {
            name: "Evaluated conflicting owner decisions".into(),
            members: vec![
                owner.identity.public(),
                sibling.identity.public(),
                foreign.identity.public(),
            ],
            epoch: 0,
            owner: owner.user_id(),
        }
        .encode(),
    );
    owner.log.lock().unwrap().append(genesis.clone()).unwrap();
    let old = (2..18)
        .map(|clock| {
            Event::new(
                &owner.identity,
                group,
                2,
                vec![genesis.id],
                2,
                clock,
                EventKind::ChannelOwnerTransfer,
                sibling.user_id().into_bytes(),
            )
        })
        .max_by_key(|event| event.id)
        .unwrap();
    owner.log.lock().unwrap().append(old.clone()).unwrap();
    owner.process_channel(group);
    settle_group_metadata(&owner, group);
    owner.roster.lock().unwrap().update(
        &Announce::new_with_account(&sibling.identity, &account, "Actual owner adoption", 9),
        "127.0.0.1".parse().unwrap(),
        &owner.user_id(),
    );
    let prior = group_control_source_document(&owner, group);
    reference
        .account_documents
        .lock()
        .unwrap()
        .merge(prior.meta.clone(), prior.payload())
        .unwrap();
    assert_eq!(
        reference.account_group_access(group).unwrap().role,
        AccountGroupRole::Owner
    );
    sibling
        .account_documents
        .lock()
        .unwrap()
        .merge(prior.meta.clone(), prior.payload())
        .unwrap();
    let winning = (3..1024)
        .map(|clock| {
            Event::new(
                &owner.identity,
                group,
                3,
                vec![genesis.id],
                2,
                clock,
                EventKind::ChannelOwnerTransfer,
                foreign.user_id().into_bytes(),
            )
        })
        .find(|event| event.id < old.id)
        .expect("deterministic signed competing decision");
    owner.log.lock().unwrap().append(winning).unwrap();
    owner.process_channel(group);
    settle_group_metadata(&owner, group);
    copy_public_group(&owner, &sibling, group);
    assert!(
        !sibling
            .account_group_projection(group)
            .unwrap()
            .is_authorized(old.id)
            .unwrap()
    );
    assert!(sibling.log.lock().unwrap().get(&old.id).unwrap().is_some());
    sibling.roster.lock().unwrap().update(
        &Announce::new_with_account(
            &foreign.identity,
            &foreign.account,
            "Foreign owner adoption",
            9,
        ),
        "127.0.0.1".parse().unwrap(),
        &sibling.user_id(),
    );
    let current = group_control_source_document(&sibling, group);
    reference
        .account_documents
        .lock()
        .unwrap()
        .merge(current.meta.clone(), current.payload())
        .unwrap();
    assert_eq!(
        reference.account_group_access(group).unwrap().role,
        AccountGroupRole::Member,
        "the full reducer evaluated and rejected the old decision; it is not missing and must not block exact-head supersession"
    );
}

#[test]
fn group_control_private_messages_and_reactions_do_not_republish_role_metadata() {
    use crate::eventlog::EventKind;
    let dir = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let owner = node(&dir.path().join("owner"), &account);
    let member = node(&dir.path().join("member"), &Account::generate());
    let group = group_inventory_legacy_fixture(&owner, &member, "No private message churn");
    copy_public_group(&member, &owner, group);
    let prior = group_control_source_document(&owner, group);
    for kind in [EventKind::Message, EventKind::React, EventKind::Profile] {
        owner
            .append_event(group, kind, b"private payload".to_vec())
            .unwrap();
        owner.process_channel(group);
        settle_group_metadata(&owner, group);
        assert_eq!(
            group_control_source_document(&owner, group).meta,
            prior.meta
        );
    }
}

fn assert_incomplete_publication_index_atomicity(owner: &Node, document: &AccountDocument) {
    use crate::node::account_group::wire::GroupControlHead;
    let signed =
        GroupControlHead::decode(document.payload(), &owner.account.public().ed25519_pub).unwrap();
    let group = signed.group;
    let frontier = owner
        .group_control_heads(group)
        .into_iter()
        .find(|head| head.proof.public() == owner.identity.public())
        .unwrap()
        .access
        .local_frontier;
    assert!(frontier.len() > 4096);
    let replacement = GroupControlHead::new(
        &owner.identity,
        group,
        document.meta.revision + 1,
        signed.proof.clone(),
        signed.access.clone(),
    );
    let payload = replacement.encode();
    let meta = AccountDocumentMeta::new(
        &owner.account,
        owner.user_id(),
        document.meta.key.clone(),
        replacement.revision,
        &payload,
        false,
    );
    {
        let mut store = owner.account_documents.lock().unwrap();
        store.publication_budget_for_test(0);
        assert!(
            store
                .merge_local_group_control(meta.clone(), &payload, frontier.clone())
                .is_err()
        );
        assert!(store.meta(&meta.key).as_ref() == Some(&document.meta));
        assert!(
            store
                .local_publication_frontier(&document.meta, &owner.identity.public())
                .as_ref()
                == Some(&frontier)
        );
        store.publication_budget_for_test(32 * 1024 * 1024);
        store.fail_index_for_test(true);
        assert!(
            store
                .merge_local_group_control(meta.clone(), &payload, frontier.clone())
                .is_err()
        );
        assert!(store.meta(&meta.key).as_ref() == Some(&document.meta));
        assert!(
            store
                .local_publication_frontier(&document.meta, &owner.identity.public())
                .as_ref()
                == Some(&frontier)
        );
        store.fail_index_for_test(false);
        store.compact_next_for_test();
        assert!(
            store
                .merge_local_group_control(meta.clone(), &payload, frontier.clone())
                .unwrap()
        );
        assert!(
            store
                .local_publication_frontier(&meta, &owner.identity.public())
                .as_ref()
                == Some(&frontier)
        );
        let mut wrong_source = owner.identity.public();
        wrong_source.x25519_pub[0] ^= 1;
        assert!(
            store
                .local_publication_frontier(&meta, &wrong_source)
                .is_none()
        );
        assert!(
            store
                .local_publication_frontier(&document.meta, &owner.identity.public())
                .is_none()
        );
    }
    // The ordinary remote ingestion path receives only signed wire bytes; it
    // cannot borrow the local source's receipt from this publication.
    let dir = tempfile::tempdir().unwrap();
    let mut remote =
        store::AccountDocumentStore::open(dir.path(), "pw", &owner.account.public().ed25519_pub)
            .unwrap();
    remote.merge(meta.clone(), &payload).unwrap();
    assert!(
        remote
            .local_publication_frontier(&meta, &owner.identity.public())
            .is_none()
    );
    let wire_header = serde_json::to_vec(&meta).unwrap();
    assert!(
        !wire_header
            .windows(b"_local_group_publication".len())
            .any(|part| part == b"_local_group_publication")
    );
}

#[test]
fn group_control_more_than_4096_concurrent_authorization_controls_do_not_freeze_owner() {
    use crate::{
        eventlog::{Event, EventKind},
        node::AccountGroupRole,
    };
    let dir = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let owner = node(&dir.path().join("owner"), &account);
    let external = node(&dir.path().join("external"), &Account::generate());
    let reference = node(&dir.path().join("reference"), &account);
    let group = group_inventory_legacy_fixture(&owner, &external, "Large authorization frontier");
    copy_public_group(&external, &owner, group);
    let parents = owner.log.lock().unwrap().heads(&group).unwrap();
    for seq in 2..=4098 {
        let event = Event::new(
            &owner.identity,
            group,
            seq,
            parents.clone(),
            2,
            seq,
            EventKind::ChannelOwnerTransfer,
            owner.user_id().into_bytes(),
        );
        owner.log.lock().unwrap().append(event).unwrap();
    }
    owner.process_channel(group);
    settle_group_metadata(&owner, group);
    let prior = group_control_source_document(&owner, group);
    let signed = crate::node::account_group::wire::GroupControlHead::decode(
        prior.payload(),
        &account.public().ed25519_pub,
    )
    .unwrap();
    assert_eq!(
        signed.reference().content_hash,
        prior.meta.content_hash,
        "exact-head references reuse the document owner's stored payload hash domain"
    );
    reference
        .account_documents
        .lock()
        .unwrap()
        .merge(prior.meta.clone(), prior.payload())
        .unwrap();
    assert_eq!(
        reference.account_group_access(group).unwrap().role,
        AccountGroupRole::Owner
    );
    assert_incomplete_publication_index_atomicity(&owner, &prior);
    let secrets = owner.identity.secret_bytes();
    drop(owner);
    let owner = node_with_identity(
        &dir.path().join("owner"),
        &account,
        DeviceIdentity::from_secret_bytes(secrets.0, secrets.1),
    );
    owner
        .account_documents
        .lock()
        .unwrap()
        .publication_budget_for_test(0);
    owner
        .append_event(
            group,
            EventKind::ChannelOwnerTransfer,
            external.user_id().into_bytes(),
        )
        .unwrap();
    owner.process_channel(group);
    settle_group_metadata(&owner, group);
    let current = group_control_source_document(&owner, group);
    assert!(
        current.meta.revision > prior.meta.revision,
        "a bounded wire frontier must not freeze an obsolete Owner after a real transfer"
    );
    assert!(
        owner
            .account_documents
            .lock()
            .unwrap()
            .local_publication_frontier(&current.meta, &owner.identity.public())
            .is_none(),
        "a complete replacement atomically releases the old required receipt even at zero spare budget"
    );
    reference
        .account_documents
        .lock()
        .unwrap()
        .merge(current.meta.clone(), current.payload())
        .unwrap();
    assert_eq!(
        reference.account_group_access(group).unwrap().role,
        AccountGroupRole::Member
    );
}

#[test]
fn group_control_unavailable_obsolete_cache_cannot_orphan_a_large_negative_head() {
    group_control_obsolete_cache_recovery_case(true);
}

#[test]
fn group_control_broken_obsolete_cache_does_not_downgrade_a_large_current_view() {
    group_control_obsolete_cache_recovery_case(false);
}

fn group_control_obsolete_cache_recovery_case(force_negative: bool) {
    use crate::{
        channel::ChannelMeta,
        discovery::Announce,
        eventlog::{Event, EventKind},
        node::AccountGroupRole,
    };
    let dir = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let owner = node(&dir.path().join("owner"), &account);
    let secrets = owner.identity.secret_bytes();
    drop(owner);
    // A damaged obsolete cache must not prevent profile opening, nor become a
    // second durability owner for the signed head's recovery requirements.
    for entry in std::fs::read_dir(dir.path().join("owner")).unwrap() {
        let entry = entry.unwrap();
        if entry
            .file_name()
            .to_string_lossy()
            .starts_with("group-publications-")
        {
            std::fs::write(entry.path(), b"damaged obsolete publication cache").unwrap();
        }
    }
    let owner = node_with_identity(
        &dir.path().join("owner"),
        &account,
        DeviceIdentity::from_secret_bytes(secrets.0, secrets.1),
    );
    let external = node(&dir.path().join("external"), &Account::generate());
    let group = group_inventory_legacy_fixture(&owner, &external, "Atomic negative recovery");
    let mut members = vec![owner.identity.public(), external.identity.public()];
    for _ in 0..(if force_negative { 66 } else { 0 }) {
        let device = DeviceIdentity::generate();
        let proof = Announce::new_with_account(&device, &account, "Synthetic certified member", 9);
        owner
            .roster
            .lock()
            .unwrap()
            .update(&proof, "127.0.0.1".parse().unwrap(), &owner.user_id());
        members.push(device.public());
    }
    owner
        .append_event(
            group,
            EventKind::MembershipChange,
            ChannelMeta {
                name: "Atomic negative recovery".into(),
                members,
                epoch: 1,
                owner: owner.user_id(),
            }
            .encode(),
        )
        .unwrap();
    let parents = owner.log.lock().unwrap().heads(&group).unwrap();
    let events: Vec<_> = (3..=4099)
        .map(|seq| {
            Event::new(
                &owner.identity,
                group,
                seq,
                parents.clone(),
                3,
                seq,
                EventKind::ChannelOwnerTransfer,
                owner.user_id().into_bytes(),
            )
        })
        .collect();
    let expected_heads: std::collections::HashSet<_> =
        events.iter().map(|event| event.id).collect();
    assert_eq!(events.len(), 4097);
    assert_eq!(expected_heads.len(), 4097);
    // Check retained identities through the index, without repeating the
    // signature verification already performed by append_on and channel replay.
    let corpus_ids = |repository: &crate::eventlog::repository::EventRepository| {
        let mut ids = std::collections::HashSet::new();
        let mut cursor = None;
        loop {
            let page = repository
                .ids_page(
                    &group,
                    cursor.as_ref(),
                    crate::eventlog::repository::pages::PageBudget::default(),
                )
                .unwrap();
            for id in page.items {
                assert!(ids.insert(id), "duplicate retained event identity");
            }
            cursor = page.next;
            if cursor.is_none() {
                return ids;
            }
        }
    };
    let expected_corpus = {
        // No observer runs between these fixture appends. Preserve normal
        // per-event validation and indices, but commit their preparation once.
        // Keep the production lock order and release both guards before replay.
        let log = owner.log.lock().unwrap();
        let repository = log.repository().unwrap();
        let mut expected_corpus = corpus_ids(repository);
        let original_count = expected_corpus.len();
        expected_corpus.extend(expected_heads.iter().copied());
        assert_eq!(expected_corpus.len(), original_count + 4097);
        owner
            .storage
            .participant_database()
            .unwrap()
            .transaction(|tx| {
                for event in &events {
                    assert_eq!(
                        repository.append_on(tx, event)?,
                        crate::eventlog::AppendOutcome::Appended
                    );
                }
                Ok(())
            })
            .unwrap();
        assert_eq!(
            log.heads(&group)
                .unwrap()
                .into_iter()
                .collect::<std::collections::HashSet<_>>(),
            expected_heads
        );
        assert_eq!(corpus_ids(repository), expected_corpus);
        expected_corpus
    };
    owner.process_channel(group);
    settle_group_metadata(&owner, group);
    let negative = group_control_source_document(&owner, group);
    let head = crate::node::account_group::wire::GroupControlHead::decode(
        negative.payload(),
        &account.public().ed25519_pub,
    )
    .unwrap();
    assert_eq!(head.access.unavailable, force_negative);
    assert!(!head.access.complete_frontier);
    // Both the resource pressure and the causal frontier change. Recovery must
    // retain exact knowledge of every old branch, including across restart.
    owner
        .append_event(
            group,
            EventKind::MembershipChange,
            ChannelMeta {
                name: "Atomic negative recovery".into(),
                members: vec![owner.identity.public(), external.identity.public()],
                epoch: 2,
                owner: owner.user_id(),
            }
            .encode(),
        )
        .unwrap();
    owner
        .append_event(
            group,
            EventKind::ChannelOwnerTransfer,
            external.user_id().into_bytes(),
        )
        .unwrap();
    owner.process_channel(group);
    settle_group_metadata(&owner, group);
    let secrets = owner.identity.secret_bytes();
    drop(owner);
    let owner = node_with_identity(
        &dir.path().join("owner"),
        &account,
        DeviceIdentity::from_secret_bytes(secrets.0, secrets.1),
    );
    {
        let log = owner.log.lock().unwrap();
        let retained = corpus_ids(log.repository().unwrap());
        assert_eq!(retained.len(), expected_corpus.len() + 2);
        assert!(expected_corpus.is_subset(&retained));
    }
    let current = group_control_source_document(&owner, group);
    assert!(
        current.meta.revision > negative.meta.revision,
        "a current incomplete negative head must retain an atomic recovery receipt"
    );
    let head = crate::node::account_group::wire::GroupControlHead::decode(
        current.payload(),
        &account.public().ed25519_pub,
    )
    .unwrap();
    assert!(!head.access.unavailable);
    assert_eq!(head.access.observation.role, AccountGroupRole::Member);
}

#[test]
fn group_control_normal_authorization_history_growth_keeps_bounded_current_heads() {
    use crate::{channel::ChannelMeta, eventlog::EventKind, node::AccountGroupRole};
    let dir = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let owner = node(&dir.path().join("owner"), &account);
    let external = node(&dir.path().join("external"), &Account::generate());
    let reference = node(&dir.path().join("reference"), &account);
    let group = group_inventory_legacy_fixture(&owner, &external, "Long lived authorization");
    copy_public_group(&external, &owner, group);
    let prior = group_control_source_document(&owner, group);
    reference
        .account_documents
        .lock()
        .unwrap()
        .merge(prior.meta.clone(), prior.payload())
        .unwrap();
    for epoch in 1..=4096 {
        owner
            .append_event(
                group,
                EventKind::MembershipChange,
                ChannelMeta {
                    name: "Long lived authorization".into(),
                    members: vec![owner.identity.public(), external.identity.public()],
                    epoch,
                    owner: owner.user_id(),
                }
                .encode(),
            )
            .unwrap();
    }
    owner
        .append_event(
            group,
            EventKind::ChannelOwnerTransfer,
            external.user_id().into_bytes(),
        )
        .unwrap();
    owner.process_channel(group);
    settle_group_metadata(&owner, group);
    assert_eq!(
        owner.account_group_access(group).unwrap().role,
        AccountGroupRole::Member
    );
    let current = group_control_source_document(&owner, group);
    assert!(
        current.meta.revision > prior.meta.revision,
        "ordinary authorization history growth must not freeze the previous Owner head"
    );
    assert!(
        current.payload().len() < 128 * 1024,
        "wire head remains bounded by current sources and anchors"
    );
    reference
        .account_documents
        .lock()
        .unwrap()
        .merge(current.meta.clone(), current.payload())
        .unwrap();
    assert_eq!(
        reference.account_group_access(group).unwrap().role,
        AccountGroupRole::Member
    );
    assert_eq!(
        owner
            .account_documents(AccountDocumentDomain::GroupControl, None, 64)
            .unwrap()
            .items
            .len(),
        1
    );
}

#[tokio::test]
async fn group_control_removal_and_reinvite_never_reuse_the_old_membership_lifetime() {
    let dir = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let owner = node(&dir.path().join("owner"), &Account::generate());
    let source = node(&dir.path().join("source"), &account);
    let reference = node(&dir.path().join("reference"), &account);
    let group = group_inventory_legacy_fixture(&owner, &source, "Fresh lifetime");
    copy_public_group(&source, &owner, group);
    copy_public_group(&source, &reference, group);
    let original = group_control_source_document(&source, group);
    reference
        .account_documents
        .lock()
        .unwrap()
        .merge(original.meta.clone(), original.payload())
        .unwrap();
    let prior = source.account_group_access(group).unwrap().sources[0]
        .lifetime
        .clone();
    owner
        .remove_channel_member(group, &source.user_id())
        .await
        .unwrap();
    copy_public_group(&owner, &reference, group);
    assert!(
        reference
            .account_group_access(group)
            .unwrap()
            .sources
            .is_empty()
    );
    owner
        .add_channel_member(group, source.identity.public())
        .await
        .unwrap();
    copy_public_group(&owner, &source, group);
    source.accept_channel_invite(group).await.unwrap();
    copy_public_group(&source, &reference, group);
    let current = source.account_group_access(group).unwrap().sources[0]
        .lifetime
        .clone();
    assert_ne!(current.membership, prior.membership);
    assert!(current.acceptance.is_some());
    assert!(
        reference
            .account_group_access(group)
            .unwrap()
            .sources
            .iter()
            .all(|observation| observation.lifetime != prior)
    );
    let refreshed = group_control_source_document(&source, group);
    reference
        .account_documents
        .lock()
        .unwrap()
        .merge(refreshed.meta.clone(), refreshed.payload())
        .unwrap();
    assert_eq!(
        reference.account_group_access(group).unwrap().sources[0].lifetime,
        current
    );
}
#[test]
fn group_inventory_preserves_unchanged_revision_heals_blobs_and_rejects_forged_controls() {
    let dir = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let source = node(&dir.path().join("source"), &account);
    let owner = node(&dir.path().join("owner"), &Account::generate());
    let id = group_inventory_legacy_fixture(&owner, &source, "Real group");
    let first = group_inventory_source_document(&source, id);
    let second = group_inventory_source_document(&source, id);
    assert_eq!(
        first.meta, second.meta,
        "unchanged local snapshots must not churn revisions"
    );
    source
        .account_documents
        .lock()
        .unwrap()
        .remove_blob_for_test(first.meta.content_hash);
    assert!(source.account_document(&first.meta.key).is_err());
    let healed = group_inventory_source_document(&source, id);
    assert_eq!(healed.meta, first.meta);
    assert_eq!(healed.payload(), first.payload());
    assert!(
        source
            .put_account_document_if(
                first.meta.key.clone(),
                first.payload().to_vec(),
                Some(first.meta.version()),
                |commit| commit()
            )
            .is_err()
    );
    assert!(
        source
            .remove_account_document_if(
                first.meta.key.clone(),
                Some(first.meta.version()),
                |commit| commit()
            )
            .is_err()
    );
    let target = node(&dir.path().join("target"), &account);
    let mut value: serde_json::Value = serde_json::from_slice(first.payload()).unwrap();
    value["source_device"] = serde_json::json!("a".repeat(32));
    let forged = serde_json::to_vec(&value).unwrap();
    let forged_meta = AccountDocumentMeta::new(
        &account,
        source.user_id(),
        first.meta.key.clone(),
        first.meta.revision + 1,
        &forged,
        false,
    );
    assert!(
        target
            .account_documents
            .lock()
            .unwrap()
            .merge(forged_meta, &forged)
            .is_err()
    );
    let foreign = Account::generate();
    let foreign_meta = AccountDocumentMeta::new(
        &foreign,
        source.user_id(),
        first.meta.key.clone(),
        first.meta.revision + 1,
        first.payload(),
        false,
    );
    assert!(
        target
            .account_documents
            .lock()
            .unwrap()
            .merge(foreign_meta, first.payload())
            .is_err()
    );
    value = serde_json::from_slice(first.payload()).unwrap();
    value["observer"]["certificate"] =
        serde_json::to_value(foreign.certify(&source.identity.public().ed25519_pub)).unwrap();
    let payload = serde_json::to_vec(&value).unwrap();
    let meta = AccountDocumentMeta::new(
        &account,
        source.user_id(),
        first.meta.key.clone(),
        first.meta.revision + 1,
        &payload,
        false,
    );
    assert!(
        target
            .account_documents
            .lock()
            .unwrap()
            .merge(meta, &payload)
            .is_err()
    );
}

#[test]
fn group_inventory_sources_retract_independently_and_restore_absence_preserves_reference() {
    let dir = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let a = node(&dir.path().join("a"), &account);
    let b = node(&dir.path().join("b"), &account);
    let owner = node(&dir.path().join("owner"), &Account::generate());
    let target = node(&dir.path().join("target"), &account);
    let id = group_inventory_legacy_fixture(&owner, &a, "Before");
    let first = group_inventory_source_document(&a, id);
    // This retained v4 fixture deliberately constructs two descriptive writers.
    // Current source-authenticated directory bodies cannot be re-signed by a sibling.
    let mut value: serde_json::Value = serde_json::from_slice(first.payload()).unwrap();
    value.as_object_mut().unwrap().remove("directory");
    let legacy_payload = serde_json::to_vec(&value).unwrap();
    let legacy_meta = AccountDocumentMeta::new(
        &account,
        a.user_id(),
        first.meta.key.clone(),
        first.meta.revision,
        &legacy_payload,
        false,
    );
    target
        .account_documents
        .lock()
        .unwrap()
        .merge(legacy_meta, &legacy_payload)
        .unwrap();
    value["source_device"] = serde_json::json!(b.user_id());
    value["observer"] = serde_json::to_value(crate::node::account_devices::AccountDevice {
        public: b.identity.public(),
        certificate: account.certify(&b.identity.public().ed25519_pub),
    })
    .unwrap();
    value["members"].as_array_mut().unwrap().push(serde_json::json!({"public":b.identity.public(),"account_id":account.account_id(),"pending":false,"post_office":false,"name":"Sibling"}));
    value["name"] = serde_json::json!("Newer");
    // Both accepted devices project to the same account member.
    let payload = serde_json::to_vec(&value).unwrap();
    let second_key = AccountDocumentKey::GroupInventory {
        channel: hex::encode(id.as_bytes()),
        source_device: b.user_id(),
    };
    let second = AccountDocumentMeta::new(
        &account,
        b.user_id(),
        second_key.clone(),
        first.meta.revision + 1,
        &payload,
        false,
    );
    target
        .account_documents
        .lock()
        .unwrap()
        .merge(second.clone(), &payload)
        .unwrap();
    assert_eq!(target.channel_shared_reference(id).unwrap().name, "Newer");
    let retraction = AccountDocumentMeta::new(
        &account,
        b.user_id(),
        second_key,
        second.revision + 1,
        &[],
        true,
    );
    target
        .account_documents
        .lock()
        .unwrap()
        .merge(retraction, &[])
        .unwrap();
    assert!(
        !target
            .account_documents
            .lock()
            .unwrap()
            .merge(second, &payload)
            .unwrap()
    );
    assert_eq!(
        target.channel_shared_reference(id).unwrap().name,
        "Before",
        "one source retraction cannot erase another source"
    );
    target.publish_group_inventory(&mut None);
    assert_eq!(
        target.channel_shared_reference(id).unwrap().name,
        "Before",
        "borrowed reference cannot be re-exported under target source"
    );
    assert!(
        target
            .account_document_meta(&AccountDocumentKey::GroupInventory {
                channel: hex::encode(id.as_bytes()),
                source_device: target.user_id()
            })
            .is_none()
    );
    // A partial restore of this source's book does not assert a group deletion.
    *a.channels.lock().unwrap() = crate::node::channel::ChannelBook::new();
    a.publish_group_inventory(&mut None);
    assert_eq!(
        a.account_document_meta(&first.meta.key).unwrap(),
        first.meta
    );
    assert!(a.channel_shared_reference(id).is_some());
}

#[tokio::test]
async fn group_inventory_adoption_reconstructs_live_legacy_grants_but_excludes_old_modern_membership()
 {
    let dir = tempfile::tempdir().unwrap();
    let previous = Account::generate();
    let current = Account::generate();
    let source_path = dir.path().join("source");
    let source = node(&source_path, &previous);
    let owner = node(&dir.path().join("owner"), &Account::generate());
    let legacy = group_inventory_legacy_fixture(&owner, &source, "Still authorized legacy grant");
    let modern = source
        .create_channel("Old root modern", vec![])
        .await
        .unwrap();
    let mut maintenance =
        crate::node::channel_account_maintenance::ChannelAccountMaintenance::default();
    for _ in 0..source.list_channels().unwrap().len() {
        source.maintain_account_channels(&mut maintenance).await;
    }
    assert!(source.channel_owner_account_id(modern).is_some());
    let current_sibling = node(&dir.path().join("current-sibling"), &current);
    let invited_modern = source
        .create_channel("Current account invited", vec![])
        .await
        .unwrap();
    for _ in 0..source.list_channels().unwrap().len() {
        source.maintain_account_channels(&mut maintenance).await;
    }
    source
        .try_account_channel_invite(
            invited_modern,
            &current_sibling.identity.public(),
            &current_sibling.own_group_proof(),
        )
        .unwrap();
    copy_public_group(&source, &current_sibling, invited_modern);
    let old_document = group_inventory_source_document(&source, legacy);
    source.prepare_account_transition(&current).unwrap();
    source
        .persist_account_adoption(&current.public(), || Ok(()), || Ok(source.account.public()))
        .unwrap();
    let secret = source.identity.secret_bytes();
    drop(source);
    let adopted = node_with_identity(
        &source_path,
        &current,
        DeviceIdentity::from_secret_bytes(secret.0, secret.1),
    );
    assert!(
        adopted
            .account_document_meta(&old_document.meta.key)
            .is_none(),
        "old root documents must not be copied on adoption"
    );
    // This bare reopened node has no recovery worker. Complete only the three
    // retained groups before reading their strict account-scoped projections.
    for group in [modern, legacy, invited_modern] {
        settle_group_metadata(&adopted, group);
    }
    assert_eq!(
        adopted.channel_previous_account(modern).unwrap(),
        Some(previous.account_id()),
        "old modern grants remain a previous-account archive after device adoption"
    );
    assert_eq!(
        adopted.channel_previous_account(legacy).unwrap(),
        None,
        "a real legacy device membership survives account adoption"
    );
    assert_eq!(
        adopted.channel_previous_account(invited_modern).unwrap(),
        None,
        "a current-account invitation addressed to a certified sibling takes precedence"
    );
    current_sibling
        .accept_channel_invite(invited_modern)
        .await
        .unwrap();
    copy_public_group(&current_sibling, &adopted, invited_modern);
    assert_eq!(
        adopted.channel_previous_account(invited_modern).unwrap(),
        None,
        "an accepted current-account grant on a certified sibling takes precedence"
    );
    let _ = group_inventory_source_document(&adopted, legacy);
    adopted.publish_group_inventory(&mut None);
    let new_document = adopted
        .account_document(&old_document.meta.key)
        .unwrap()
        .unwrap();
    assert_ne!(
        new_document.meta.account_public,
        old_document.meta.account_public
    );
    assert!(
        adopted
            .account_document_meta(&AccountDocumentKey::GroupInventory {
                channel: hex::encode(modern.as_bytes()),
                source_device: adopted.user_id()
            })
            .is_none()
    );
    let current_modern = adopted
        .create_channel("Current root modern", vec![])
        .await
        .unwrap();
    let mut current_maintenance =
        crate::node::channel_account_maintenance::ChannelAccountMaintenance::default();
    for _ in 0..adopted.list_channels().unwrap().len() {
        adopted
            .maintain_account_channels(&mut current_maintenance)
            .await;
    }
    assert_eq!(
        adopted.channel_owner_account_id(current_modern),
        Some(current.account_id())
    );
    assert_eq!(
        adopted.channel_previous_account(current_modern).unwrap(),
        None
    );
    let sibling = node(&dir.path().join("sibling"), &current);
    sibling
        .account_documents
        .lock()
        .unwrap()
        .merge(new_document.meta.clone(), new_document.payload())
        .unwrap();
    assert!(sibling.channel_shared_reference(legacy).is_some());
    assert!(!sibling.channel_can_send(legacy).unwrap());
    assert!(!sibling.channel_can_manage(legacy).unwrap());
    assert!(sibling.channel_members(legacy).is_empty());
}

#[tokio::test]
async fn group_inventory_v4_cooldown_preserves_fallback_while_v5_interruptions_retry() {
    use crate::{
        discovery::roster::PeerRecord,
        node::{
            account_devices::AccountDevice,
            account_sync_wire::{AccountHistoryFrame, AccountSessionRequest, AccountSyncVersion},
        },
    };
    use std::{
        sync::{Arc, Mutex},
        time::Instant,
    };
    use tokio::net::TcpListener;
    for optional_off in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let account = Account::generate();
        let source = node(&dir.path().join("old-source"), &account);
        let target = node(&dir.path().join("target"), &account);
        for (a, b) in [(&source, &target), (&target, &source)] {
            a.account_devices
                .lock()
                .unwrap()
                .insert(AccountDevice {
                    public: b.identity.public(),
                    certificate: account.certify(&b.identity.public().ed25519_pub),
                })
                .unwrap();
            a.set_device_sync_category(SyncCategory::Appearance, !optional_off)
                .unwrap();
            a.set_device_sync_category(SyncCategory::History, !optional_off)
                .unwrap();
            a.set_device_sync_category(SyncCategory::Profile, !optional_off)
                .unwrap();
        }
        source
            .put_account_document_if(key(), b"optional draft".to_vec(), None, |commit| commit())
            .unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let versions = Arc::new(Mutex::new(Vec::new()));
        let observed = versions.clone();
        let serving = source.clone();
        let task = tokio::spawn(async move {
            loop {
                let (stream, _) = listener.accept().await.unwrap();
                let server = serving.clone();
                let observed = observed.clone();
                tokio::spawn(async move {
                    let mut channel = server.privacy_accept(stream).await.unwrap();
                    while let Ok(bytes) = channel.recv().await {
                        let Some((
                            _,
                            AccountHistoryFrame::SessionRequest {
                                request_id,
                                request: AccountSessionRequest::Documents { body },
                            },
                        )) = AccountHistoryFrame::decode_versioned(&bytes)
                        else {
                            break;
                        };
                        let request: wire::DocumentRequest = serde_json::from_slice(&body).unwrap();
                        observed
                            .lock()
                            .unwrap()
                            .push((request.domain, request.version));
                        if request.version >= 4 {
                            break;
                        }
                        if channel
                            .send(
                                &AccountHistoryFrame::SessionReady { request_id }
                                    .encode_version(AccountSyncVersion::V2)
                                    .unwrap(),
                            )
                            .await
                            .is_err()
                        {
                            break;
                        }
                        if !server.serve_account_documents(&mut channel, request).await {
                            break;
                        }
                    }
                });
            }
        });
        let peer = PeerRecord {
            public: source.identity.public(),
            addr: address,
            name: "older sibling".into(),
            account_id: Some(account.account_id()),
            last_seen: Instant::now(),
            post_office: false,
            routes: vec![],
        };
        let mut cursor = sync::DocumentSyncCursor::default();
        for expected in [5, 4] {
            assert!(
                target
                    .pull_account_documents_page(&peer, &mut cursor)
                    .await
                    .is_err()
            );
            assert_eq!(
                versions.lock().unwrap().last().map(|(_, version)| *version),
                Some(expected)
            );
        }
        assert!(cursor.status(target.device_sync_policy()).2);
        // An interrupted v5 request has a short retry interval; unlike the
        // rejected v4 inventory domain it is not an authenticated downgrade.
        tokio::time::sleep(std::time::Duration::from_millis(120)).await;
        let mut hostname_rejections = 0;
        for _ in 0..16 {
            if let Err(error) = target.pull_account_documents_page(&peer, &mut cursor).await {
                let (domain, version) = *versions.lock().unwrap().last().unwrap();
                assert!(matches!(version, 5 | 6));
                if domain == AccountDocumentDomain::DeviceHostname {
                    hostname_rejections += 1;
                }
                assert!(matches!(
                    domain,
                    AccountDocumentDomain::DeviceHostname
                        | AccountDocumentDomain::GroupControl
                        | AccountDocumentDomain::PublicProfile
                        | AccountDocumentDomain::GroupActivity
                ));
                assert!(
                    matches!(error,
                        NodeError::Session(crate::node::session::SessionError::Transport(
                            crate::transport::TransportError::Io(error)
                        )) if error.kind() == std::io::ErrorKind::UnexpectedEof
                    ),
                    "only the fixture's deliberate unsupported-domain transport closure is retryable"
                );
            }
        }
        assert_eq!(
            hostname_rejections, 1,
            "unsupported hostname metadata has its own cooldown"
        );
        let requests = versions.lock().unwrap().clone();
        assert_eq!(
            requests
                .iter()
                .filter(|(domain, _)| *domain == AccountDocumentDomain::DeviceHostname)
                .count(),
            2,
            "one replacement dial precedes the independent hostname cooldown on fresh or pooled sessions"
        );
        assert!(
            requests
                .iter()
                .filter(|(domain, _)| *domain == AccountDocumentDomain::GroupControl)
                .count()
                >= 2,
            "the separate group-control transport interruption must retry promptly"
        );
        let versions: Vec<_> = requests.into_iter().map(|(_, version)| version).collect();
        assert_eq!(
            versions.iter().filter(|version| **version == 4).count(),
            2,
            "an interrupted inventory probe gets one replacement before its independent cooldown"
        );
        assert!(
            versions.iter().filter(|version| **version == 5).count() >= 2,
            "a closed v5 transport must be retried without a five-minute upgrade claim"
        );
        if optional_off {
            assert!(
                versions.iter().all(|version| matches!(version, 4 | 5)),
                "disabled optional domains cannot be attempted after selector wraps"
            );
            assert!(
                !cursor.up_to_date,
                "interrupted mandatory state must not claim synchronization is complete"
            );
            assert!(target.account_document(&key()).unwrap().is_none());
        } else {
            for version in [1, 2, 3] {
                assert!(
                    versions.contains(&version),
                    "v4 rejection must preserve v{version}"
                );
            }
            assert_eq!(
                target.account_document(&key()).unwrap().unwrap().payload(),
                b"optional draft"
            );
            assert_ne!(
                cursor.digests[6], [0; 32],
                "v3 custody still settles independently"
            );
        }
        assert!(
            cursor.status(target.device_sync_policy()).2,
            "other versions cannot clear the mandatory inventory upgrade hint"
        );
        task.abort();
        let _ = task.await;
    }
}

#[test]
fn group_inventory_archive_projection_is_coherent_and_real_local_state_wins() {
    let dir = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let source = node(&dir.path().join("source"), &account);
    let owner = node(&dir.path().join("owner"), &Account::generate());
    let id = group_inventory_legacy_fixture(&owner, &source, "Latest descriptive snapshot");
    let document = group_inventory_source_document(&source, id);
    let mut target = node(&dir.path().join("target"), &account);
    std::sync::Arc::get_mut(&mut target)
        .unwrap()
        .archived_channels
        .push(crate::node::ChannelSummary {
            id,
            name: "Old archived name".into(),
            member_count: 99,
            owner: "a".repeat(32),
            archived: true,
            dissolved: false,
            left: false,
            pending_invite: false,
        });
    target
        .account_documents
        .lock()
        .unwrap()
        .merge(document.meta.clone(), document.payload())
        .unwrap();
    let rows = target.list_channels().unwrap();
    assert_eq!(rows.len(), 1);
    let row = &rows[0];
    let reference = target.channel_shared_reference(id).unwrap();
    assert_eq!(row.name, reference.name);
    assert_eq!(row.member_count, reference.member_count);
    assert_eq!(row.owner, reference.owner);
    assert!(row.archived);
    // A real local book remains the authority for the native/UI projection.
    let event = source.log.lock().unwrap().events(&id).unwrap()[0].clone();
    target.log.lock().unwrap().append(event).unwrap();
    // The target is absent from this legacy event, so merely retaining that event
    // must not install membership or make the reference writable.
    target.process_channel(id);
    assert!(!target.channel_can_send(id).unwrap());
    assert!(target.channel_members(id).is_empty());
    assert!(source.channel_shared_reference(id).is_none());
    assert!(!source.list_channels().unwrap()[0].archived);
}

#[test]
fn group_inventory_partial_roster_is_explicit_bounded_and_retains_owner_observer() {
    use crate::{
        channel::{ChannelMeta, new_channel_id},
        eventlog::{Event, EventKind},
    };
    let dir = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let source = node(&dir.path().join("source"), &account);
    let owner = node(&dir.path().join("owner"), &Account::generate());
    let id = new_channel_id();
    let mut members = vec![owner.identity.public(), source.identity.public()];
    members.extend((0..255).map(|_| DeviceIdentity::generate().public()));
    let event = Event::new(
        &owner.identity,
        id,
        1,
        vec![],
        1,
        1,
        EventKind::MembershipChange,
        ChannelMeta {
            name: "Large group".into(),
            members,
            epoch: 0,
            owner: owner.user_id(),
        }
        .encode(),
    );
    source.log.lock().unwrap().append(event).unwrap();
    source.process_channel(id);
    let document = group_inventory_source_document(&source, id);
    let reference: GroupInventoryReference = serde_json::from_slice(document.payload()).unwrap();
    assert!(!reference.members_complete);
    assert_eq!(reference.members.len(), 256);
    assert_eq!(reference.member_count, 257);
    assert!(
        reference
            .members
            .iter()
            .any(|member| member.public == source.identity.public())
    );
    assert!(
        reference
            .members
            .iter()
            .any(|member| member.public == owner.identity.public())
    );
    let target = node(&dir.path().join("target"), &account);
    let mut forged: serde_json::Value = serde_json::from_slice(document.payload()).unwrap();
    forged["members_complete"] = serde_json::json!(true);
    let payload = serde_json::to_vec(&forged).unwrap();
    let meta = AccountDocumentMeta::new(
        &account,
        source.user_id(),
        document.meta.key.clone(),
        document.meta.revision + 1,
        &payload,
        false,
    );
    assert!(
        target
            .account_documents
            .lock()
            .unwrap()
            .merge(meta, &payload)
            .is_err(),
        "truncated facts cannot claim a complete roster"
    );
}

#[test]
fn group_inventory_publishes_validated_departure_and_dissolution_without_granting_membership() {
    use crate::{
        channel::ChannelMeta,
        eventlog::{Event, EventKind},
    };
    let dir = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let source = node(&dir.path().join("source"), &account);
    let owner = node(&dir.path().join("owner"), &Account::generate());
    let target = node(&dir.path().join("target"), &account);
    let id = group_inventory_legacy_fixture(&owner, &source, "Status fixture");
    let initial = group_inventory_source_document(&source, id);
    target
        .account_documents
        .lock()
        .unwrap()
        .merge(initial.meta.clone(), initial.payload())
        .unwrap();
    let (parents, lamport) = source.log.lock().unwrap().prepare(&id).unwrap();
    let departure = Event::new(
        &owner.identity,
        id,
        2,
        parents,
        lamport,
        2,
        EventKind::MembershipChange,
        ChannelMeta {
            name: "Status fixture".into(),
            members: vec![owner.identity.public()],
            epoch: 1,
            owner: owner.user_id(),
        }
        .encode(),
    );
    source.log.lock().unwrap().append(departure).unwrap();
    source.process_channel(id);
    settle_group_metadata(&source, id);
    assert!(!source.channel_can_send(id).unwrap());
    let left = group_inventory_source_document(&source, id);
    assert!(left.meta.revision > initial.meta.revision);
    target
        .account_documents
        .lock()
        .unwrap()
        .merge(left.meta.clone(), left.payload())
        .unwrap();
    let reference = target.channel_shared_reference(id).unwrap();
    assert!(reference.left);
    assert_eq!(reference.member_count, 1);
    assert!(!reference.dissolved);
    let (parents, lamport) = source.log.lock().unwrap().prepare(&id).unwrap();
    source
        .log
        .lock()
        .unwrap()
        .append(Event::new(
            &owner.identity,
            id,
            3,
            parents,
            lamport,
            3,
            EventKind::ChannelDissolve,
            vec![],
        ))
        .unwrap();
    source.process_channel(id);
    let dissolved = group_inventory_source_document(&source, id);
    target
        .account_documents
        .lock()
        .unwrap()
        .merge(dissolved.meta.clone(), dissolved.payload())
        .unwrap();
    assert!(target.channel_shared_reference(id).unwrap().dissolved);
    assert!(
        target.list_channels().unwrap()[0].archived
            && target.list_channels().unwrap()[0].left
            && target.list_channels().unwrap()[0].dissolved
    );
    assert!(target.channel_members(id).is_empty());
    assert!(!target.channel_can_send(id).unwrap());
    assert!(!target.channel_can_manage(id).unwrap());
}

#[test]
fn group_inventory_post_office_display_fact_keeps_existing_member_count_consistent() {
    use crate::{
        channel::{ChannelMeta, new_channel_id},
        discovery::Announce,
        eventlog::{Event, EventKind},
    };
    let dir = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let source = node(&dir.path().join("source"), &account);
    let owner = node(&dir.path().join("owner"), &Account::generate());
    let relay = DeviceIdentity::generate();
    source.roster.lock().unwrap().update(
        &Announce::new_post_office(&relay, "Relay", 4242),
        "127.0.0.1".parse().unwrap(),
        &source.user_id(),
    );
    assert!(source.device_is_post_office(&relay.public()));
    let id = new_channel_id();
    source
        .log
        .lock()
        .unwrap()
        .append(Event::new(
            &owner.identity,
            id,
            1,
            vec![],
            1,
            1,
            EventKind::MembershipChange,
            ChannelMeta {
                name: "Legacy group with explicit relay".into(),
                members: vec![
                    owner.identity.public(),
                    source.identity.public(),
                    relay.public(),
                ],
                epoch: 0,
                owner: owner.user_id(),
            }
            .encode(),
        ))
        .unwrap();
    source.process_channel(id);
    settle_group_metadata(&source, id);
    assert_eq!(source.list_channels().unwrap()[0].member_count, 2);
    let _ = group_inventory_source_document(&source, id);
    let key = AccountDocumentKey::GroupInventory {
        channel: hex::encode(id.as_bytes()),
        source_device: source.user_id(),
    };
    let document = source
        .account_document(&key)
        .unwrap()
        .expect("verified infrastructure facts cannot prevent inventory publication");
    let reference: GroupInventoryReference = serde_json::from_slice(document.payload()).unwrap();
    assert_eq!(reference.member_count, 2);
    assert_eq!(reference.members.len(), 3);
    assert!(reference.members_complete);
    let value: serde_json::Value = serde_json::from_slice(document.payload()).unwrap();
    let relay_fact = value["members"]
        .as_array()
        .unwrap()
        .iter()
        .find(|member| member["public"] == serde_json::to_value(relay.public()).unwrap())
        .unwrap();
    assert_eq!(relay_fact["post_office"], true);
    let target = node(&dir.path().join("target"), &account);
    target
        .account_documents
        .lock()
        .unwrap()
        .merge(document.meta.clone(), document.payload())
        .unwrap();
    assert_eq!(target.list_channels().unwrap()[0].member_count, 2);
    assert!(
        target.channel_members(id).is_empty(),
        "infrastructure display facts cannot become memberships"
    );
}

#[test]
fn group_inventory_long_canonical_names_fit_payload_budget_and_preserve_required_members() {
    use crate::{
        channel::{ChannelMeta, new_channel_id},
        discovery::Announce,
        eventlog::{Event, EventKind},
    };
    for owner_is_observer in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let account = Account::generate();
        let source = node(&dir.path().join("source"), &account);
        let external_owner = DeviceIdentity::generate();
        let owner = if owner_is_observer {
            &source.identity
        } else {
            &external_owner
        };
        let name = "😀".repeat(50);
        assert_eq!(name.len(), 200);
        source.set_profile_display_name(&name).unwrap();
        let mut members = vec![source.identity.public()];
        if !owner_is_observer {
            members.push(owner.public());
            source.roster.lock().unwrap().update(
                &Announce::new(owner, &name, 4242),
                "127.0.0.1".parse().unwrap(),
                &source.user_id(),
            );
        }
        while members.len() < 256 {
            let peer = DeviceIdentity::generate();
            source.roster.lock().unwrap().update(
                &Announce::new_with_account(&peer, &account, &name, 4242),
                "127.0.0.1".parse().unwrap(),
                &source.user_id(),
            );
            members.push(peer.public());
        }
        let id = new_channel_id();
        source
            .log
            .lock()
            .unwrap()
            .append(Event::new(
                owner,
                id,
                1,
                vec![],
                1,
                1,
                EventKind::MembershipChange,
                ChannelMeta {
                    name: "Long canonical member names".into(),
                    members,
                    epoch: 0,
                    owner: owner.public().user_id(),
                }
                .encode(),
            ))
            .unwrap();
        source.process_channel(id);
        settle_group_metadata(&source, id);
        let count = source.list_channels().unwrap()[0].member_count;
        let _ = group_inventory_source_document(&source, id);
        let key = AccountDocumentKey::GroupInventory {
            channel: hex::encode(id.as_bytes()),
            source_device: source.user_id(),
        };
        let document = source
            .account_document(&key)
            .unwrap()
            .expect("valid long canonical member names must not suppress group inventory");
        assert!(document.payload().len() <= key.limit());
        let reference: GroupInventoryReference =
            serde_json::from_slice(document.payload()).unwrap();
        assert_eq!(reference.member_count, count);
        assert!(
            !reference.members_complete,
            "byte-budget truncation must be explicit"
        );
        assert!(reference.members.len() < 256);
        assert!(
            reference
                .members
                .iter()
                .all(|member| member.name.as_deref() == Some(&name))
        );
        assert!(
            reference
                .members
                .iter()
                .any(|member| member.public == owner.public())
        );
        assert!(
            reference
                .members
                .iter()
                .any(|member| member.public == source.identity.public())
        );
        let repeated = group_inventory_source_document(&source, id);
        assert_eq!(
            repeated.meta, document.meta,
            "deterministic budgeting must not churn revisions"
        );
        let target = node(&dir.path().join("target"), &account);
        target
            .account_documents
            .lock()
            .unwrap()
            .merge(document.meta.clone(), document.payload())
            .unwrap();
        assert_eq!(target.list_channels().unwrap()[0].member_count, count);
        assert!(
            !target
                .channel_shared_reference(id)
                .unwrap()
                .members_complete
        );
        assert!(!target.channel_can_send(id).unwrap());
    }
}

#[tokio::test]
async fn group_inventory_display_labels_cover_real_create_and_rename_without_changing_book_names() {
    let dir = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let source = node(&dir.path().join("source"), &account);
    let long = "界".repeat(342);
    let boundary = format!("{}x", "界".repeat(341));
    assert_eq!(boundary.len(), 1024);
    let cases = [
        long.as_str(),
        "Team\nChat",
        "\n\t\r",
        "",
        "  Ordinary name  ",
        boundary.as_str(),
    ];
    for name in cases {
        let id = source.create_channel(name, vec![]).await.unwrap();
        let _ = group_inventory_source_document(&source, id);
        let key = AccountDocumentKey::GroupInventory {
            channel: hex::encode(id.as_bytes()),
            source_device: source.user_id(),
        };
        let document = source
            .account_document(&key)
            .unwrap()
            .expect("a valid real group name must always have an inventory display label");
        let reference: GroupInventoryReference =
            serde_json::from_slice(document.payload()).unwrap();
        assert!(reference.name.len() <= 1024 && !reference.name.chars().any(char::is_control));
        assert_eq!(
            source.channels.lock().unwrap().state(&id).unwrap().name(),
            name
        );
        assert_eq!(reference.channel_id, hex::encode(id.as_bytes()));
        if name == long {
            assert!(reference.name.ends_with('…'));
            assert!(long.starts_with(reference.name.trim_end_matches('…')));
        } else if name == "Team\nChat" {
            assert_eq!(reference.name, "Team Chat");
        } else if name.trim().is_empty() {
            assert!(reference.name.contains(&hex::encode(id.as_bytes())[..12]));
        } else {
            assert_eq!(
                reference.name, name,
                "ordinary names and exact UTF-8 byte boundaries must remain intact"
            );
        }
        assert_eq!(
            group_inventory_source_document(&source, id).meta,
            document.meta
        );
    }
    let id = source
        .create_channel("Before rename", vec![])
        .await
        .unwrap();
    let initial = group_inventory_source_document(&source, id);
    source.rename_channel(id, &long).await.unwrap();
    let renamed = group_inventory_source_document(&source, id);
    let reference: GroupInventoryReference = serde_json::from_slice(renamed.payload()).unwrap();
    assert!(reference.name.ends_with('…') && reference.name.len() <= 1024);
    assert!(
        renamed.meta.revision > initial.meta.revision,
        "a long valid rename must not leave the previous inventory label stale"
    );
    assert_eq!(
        source.channels.lock().unwrap().state(&id).unwrap().name(),
        long
    );
    source.rename_channel(id, "Team\nChat").await.unwrap();
    let controlled = group_inventory_source_document(&source, id);
    let reference: GroupInventoryReference = serde_json::from_slice(controlled.payload()).unwrap();
    assert_eq!(reference.name, "Team Chat");
    assert_eq!(
        source.channels.lock().unwrap().state(&id).unwrap().name(),
        "Team\nChat"
    );
    assert_eq!(
        group_inventory_source_document(&source, id).meta,
        controlled.meta
    );
}

#[test]
fn device_hostnames_are_account_private_bounded_persistent_and_read_only() {
    let dir = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let source = node(&dir.path().join("source"), &account);
    let target = node(&dir.path().join("target"), &account);
    let outsider = node(&dir.path().join("outsider"), &Account::generate());
    source.set_device_hostname(Some("Kingson-MacBook")).unwrap();
    let key = AccountDocumentKey::DeviceHostname {
        device_id: source.user_id(),
    };
    let first = source.account_document(&key).unwrap().unwrap();
    source.set_device_hostname(Some("Kingson-MacBook")).unwrap();
    assert_eq!(source.account_document_meta(&key), Some(first.meta.clone()));
    assert!(
        target
            .account_documents
            .lock()
            .unwrap()
            .merge(first.meta.clone(), first.payload())
            .unwrap()
    );
    assert!(
        outsider
            .account_documents
            .lock()
            .unwrap()
            .merge(first.meta.clone(), first.payload())
            .is_err()
    );
    // Unknown device labels never enter the roster or its presentation projection.
    assert!(
        !target
            .device_hostnames()
            .unwrap()
            .contains_key(&source.user_id())
    );
    target
        .account_devices
        .lock()
        .unwrap()
        .insert(crate::node::account_devices::AccountDevice {
            public: source.identity.public(),
            certificate: account.certify(&source.identity.public().ed25519_pub),
        })
        .unwrap();
    assert_eq!(
        target.device_hostnames().unwrap()[&source.user_id()],
        "Kingson-MacBook"
    );
    assert!(source.set_device_hostname(Some("bad\nhost")).is_err());
    assert!(source.set_device_hostname(Some(&"a".repeat(256))).is_err());
    assert!(
        source
            .put_account_document_if(
                key.clone(),
                b"spoof".to_vec(),
                Some(first.meta.version()),
                |commit| commit()
            )
            .is_err()
    );
    let forged = AccountDocumentMeta::new(
        &account,
        target.user_id(),
        key.clone(),
        first.meta.revision + 1,
        b"spoof",
        false,
    );
    assert!(!forged.valid(&account.public().ed25519_pub));
    let reopened = AccountDocumentStore::open(
        &dir.path().join("target"),
        "pw",
        &account.public().ed25519_pub,
    )
    .unwrap();
    assert_eq!(
        reopened.get(&key).unwrap().unwrap().payload(),
        b"Kingson-MacBook"
    );
    source.set_device_hostname(None).unwrap();
    assert!(
        !source
            .device_hostnames()
            .unwrap()
            .contains_key(&source.user_id())
    );
}

#[tokio::test]
async fn unrelated_noise_peer_cannot_fetch_device_hostnames() {
    use crate::{
        node::account_sync_wire::{AccountHistoryFrame, AccountSyncVersion},
        transport::SecureChannel,
    };
    use tokio::net::{TcpListener, TcpStream};
    let dir = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let source = node(&dir.path().join("source"), &account);
    source
        .set_device_hostname(Some("Private-Office-PC"))
        .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let serving = source.clone();
    let task = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let channel = serving.privacy_accept(stream).await.unwrap();
        serving.serve_connection(channel).await;
    });
    let stranger = DeviceIdentity::generate();
    let mut channel = SecureChannel::connect(
        TcpStream::connect(address).await.unwrap(),
        &stranger,
        Some(&source.identity.public()),
    )
    .await
    .unwrap();
    let request = wire::DocumentRequest {
        version: 5,
        account_id: account.account_id(),
        domain: AccountDocumentDomain::DeviceHostname,
        after: None,
        known_digest: [0; 32],
        operation: None,
    };
    channel
        .send(
            &AccountHistoryFrame::DocumentsRequest {
                body: request.encode(),
            }
            .encode_version(AccountSyncVersion::V2)
            .unwrap(),
        )
        .await
        .unwrap();
    assert!(
        tokio::time::timeout(std::time::Duration::from_secs(2), channel.recv())
            .await
            .unwrap()
            .is_err()
    );
    task.await.unwrap();
}

#[tokio::test]
async fn device_hostnames_use_encrypted_sibling_sync_with_optional_categories_off() {
    use crate::{
        discovery::{Announce, roster::PeerRecord},
        node::account_devices::AccountDevice,
    };
    use std::time::Instant;
    use tokio::net::TcpListener;
    let dir = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let source = node(&dir.path().join("source"), &account);
    let target = node(&dir.path().join("target"), &account);
    for (a, b) in [(&source, &target), (&target, &source)] {
        a.account_devices
            .lock()
            .unwrap()
            .insert(AccountDevice {
                public: b.identity.public(),
                certificate: account.certify(&b.identity.public().ed25519_pub),
            })
            .unwrap();
        for category in [
            SyncCategory::History,
            SyncCategory::Attachments,
            SyncCategory::Profile,
            SyncCategory::Appearance,
            SyncCategory::Contacts,
        ] {
            a.set_device_sync_category(category, false).unwrap();
        }
    }
    let signing = DeviceIdentity::generate();
    let phone = signing.public();
    // The target receives no optional history page and has never seen the phone.
    assert!(source.grant_phone(&phone).is_err());
    source
        .account_devices
        .lock()
        .unwrap()
        .insert(AccountDevice {
            public: phone.clone(),
            certificate: account.certify(&phone.ed25519_pub),
        })
        .unwrap();
    let gateway = crate::node::BrowserAccess::open(target.clone(), "https://other.local").unwrap();
    assert!(gateway.phone_authorized(&phone).await.is_err());
    source.grant_phone(&phone).unwrap();
    let (_, root) = crate::lan_https::identity(&dir.path().join("ca"), "office.local").unwrap();
    let office = DeviceIdentity::generate().public();
    let settings = serde_json::json!([{
        "account":hex::encode(account.public().ed25519_pub),
        "device":hex::encode(source.identity.public().ed25519_pub),
        "url":"https://relay.example","office":office,"peers":[phone],"send":true,"receive":true
    }]);
    source
        .configure_public_mailboxes(&settings.to_string(), Some(&root))
        .unwrap();
    let access = crate::node::BrowserAccess::prepare(source.clone());
    assert!(access.publish("https://wrong.local", Some(&root)).is_err());
    access.publish("https://office.local", Some(&root)).unwrap();
    assert!(gateway.phone_authorized(&phone).await.is_err());
    source
        .set_device_hostname(Some("Private-Office-PC"))
        .unwrap();
    let report = r#"{"platform":"iphone","systemVersion":null,"client":"pwa","version":"1.2.3","channel":"dev"}"#;
    let report_request = async |sent: &str| {
        let (nonce, _) = access.challenge(&[4; 32]).unwrap();
        let signature = signing.sign(
            &[
                b"mesh-talk-browser-gateways-v1".as_slice(),
                &source.identity.public().ed25519_pub,
                &nonce,
                b"\n",
                report.as_bytes(),
            ]
            .concat(),
        );
        access
            .gateway_directory(&phone, nonce, signature, "", Some(sent))
            .await
    };
    assert!(
        report_request(&report.replace("dev", "stable"))
            .await
            .is_err()
    );
    let phone_key = AccountDocumentKey::DeviceInfo {
        device_id: phone.user_id(),
    };
    assert!(source.account_document_meta(&phone_key).is_none());
    report_request(report).await.unwrap();
    let original = source.account_document_meta(&phone_key).unwrap();
    report_request(report).await.unwrap();
    assert_eq!(source.account_document_meta(&phone_key).unwrap(), original);
    let info = DeviceInfo {
        platform: "macos".into(),
        system_version: Some("15.5".into()),
        client: "desktop".into(),
        version: Some("1.2.3-dev".into()),
        channel: "dev".into(),
    };
    source.publish_desktop_info(info.clone()).unwrap();
    let key = AccountDocumentKey::DeviceInfo {
        device_id: source.user_id(),
    };
    let head = source.account_document_meta(&key).unwrap();
    let payload = source
        .account_documents
        .lock()
        .unwrap()
        .get(&key)
        .unwrap()
        .unwrap();
    let mut forged = head.clone();
    forged.writer_device = phone.user_id();
    assert!(!device_info::valid_payload(&forged, payload.payload()));
    let mut malformed = info.clone();
    malformed.version = Some("1.2.3\nOther installation".into());
    assert!(source.publish_desktop_info(malformed).is_err());
    source.publish_desktop_info(info.clone()).unwrap();
    assert_eq!(source.account_document_meta(&key).unwrap(), head);
    assert!(
        source
            .put_account_document_if(key, vec![], None, |commit| commit())
            .is_err()
    );
    let announce = Announce::new_with_account(&source.identity, &account, "Public nickname", 4242);
    assert!(!format!("{announce:?}").contains("1.2.3-dev"));
    assert!(!format!("{announce:?}").contains("Private-Office-PC"));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let peer = PeerRecord {
        public: source.identity.public(),
        addr: listener.local_addr().unwrap(),
        name: "Public nickname".into(),
        account_id: Some(account.account_id()),
        last_seen: Instant::now(),
        post_office: false,
        routes: vec![],
    };
    let serving = source.clone();
    let server = tokio::spawn(async move {
        use crate::node::account_sync_wire::{AccountHistoryFrame, AccountSessionRequest};
        // Close the first authenticated request before SessionReady. Recovery
        // must negotiate again without waiting for a capability cooldown.
        let (stream, _) = listener.accept().await.unwrap();
        let mut channel = serving.privacy_accept(stream).await.unwrap();
        let bytes = channel.recv().await.unwrap();
        let Some((
            _,
            AccountHistoryFrame::SessionRequest {
                request: AccountSessionRequest::Documents { body },
                ..
            },
        )) = AccountHistoryFrame::decode_versioned(&bytes)
        else {
            panic!("expected a negotiated hostname page");
        };
        assert_eq!(
            wire::DocumentRequest::decode(&body).unwrap().domain,
            AccountDocumentDomain::DeviceHostname
        );
        drop(channel);
        serving.run_accept_loop(listener).await;
    });
    let mut cursor = sync::DocumentSyncCursor::directory();
    cursor.domain = AccountDocumentDomain::DeviceHostname as usize;
    target
        .pull_account_documents_page(&peer, &mut cursor)
        .await
        .unwrap();
    assert_eq!(
        target.device_hostnames().unwrap()[&source.user_id()],
        "Private-Office-PC"
    );
    target
        .pull_account_documents_page(&peer, &mut cursor)
        .await
        .unwrap();
    let directory = target.device_directory().unwrap();
    assert_eq!(directory.info.get(&source.user_id()), Some(&info));
    assert!(directory.phones.contains(&phone.user_id()));
    assert_eq!(directory.info[&phone.user_id()].platform, "iphone");
    assert_eq!(directory.info[&phone.user_id()].channel, "dev");
    assert!(directory.info[&phone.user_id()].system_version.is_none());
    let reopened = AccountDocumentStore::open(
        &dir.path().join("target"),
        "pw",
        &account.public().ed25519_pub,
    )
    .unwrap();
    assert_eq!(reopened.get(&phone_key).unwrap().unwrap().meta, original);
    drop(reopened);
    gateway.phone_authorized(&phone).await.unwrap();
    assert_eq!(gateway.paired_phones(), vec![phone.user_id()]);
    let mut swapped = phone.clone();
    swapped.x25519_pub = DeviceIdentity::generate().public().x25519_pub;
    assert!(gateway.phone_authorized(&swapped).await.is_err());
    let (nonce, _) = gateway.challenge(&[7; 32]).unwrap();
    let signature = signing.sign(
        &[
            b"mesh-talk-browser-contacts-v1".as_slice(),
            &target.identity.public().ed25519_pub,
            &nonce,
        ]
        .concat(),
    );
    let directory = gateway
        .contacts(&phone, nonce, signature, &Default::default())
        .await
        .unwrap();
    assert_eq!(directory["gateways"][0][0], "https://office.local");
    assert!(
        gateway
            .contacts(&phone, nonce, signature, &Default::default())
            .await
            .is_err()
    );
    assert_eq!(
        target.phone_gateways(&mut Vec::new())[0][0],
        "https://office.local"
    );
    assert!(
        directory["gateways"][0][3]
            .as_str()
            .unwrap()
            .starts_with(&hex::encode(Sha256::digest(&root)))
    );
    assert_eq!(
        directory["offices"][0]["key"],
        hex::encode(office.ed25519_pub)
    );
    assert_eq!(directory["offices"][0]["url"], "https://relay.example");
    assert!(directory["offices"][0].get("peers").is_none());
    assert_eq!(access.paired_phones(), vec![phone.user_id()]);
    assert!(
        access
            .revoke_if(&phone.user_id(), |_| Err::<bool, NodeError>(invalid()))
            .await
            .is_err()
    );
    assert_eq!(access.paired_phones(), vec![phone.user_id()]);
    assert!(access.revoke(&phone.user_id()).await.unwrap());
    assert!(access.paired_phones().is_empty());
    let bytes = std::fs::read(
        dir.path()
            .join("target")
            .join(format!("account-documents-{}.log", account.account_id())),
    )
    .unwrap();
    assert!(
        !bytes
            .windows(b"Private-Office-PC".len())
            .any(|w| w == b"Private-Office-PC")
    );
    source
        .set_device_hostname(Some("Renamed-Office-PC"))
        .unwrap();
    cursor = sync::DocumentSyncCursor::for_domain(AccountDocumentDomain::DeviceHostname);
    target
        .pull_account_documents_page(&peer, &mut cursor)
        .await
        .unwrap();
    assert_eq!(
        target.device_hostnames().unwrap()[&source.user_id()],
        "Renamed-Office-PC"
    );
    assert!(gateway.phone_authorized(&phone).await.is_err());
    assert!(gateway.paired_phones().is_empty());
    assert!(
        !target
            .device_directory()
            .unwrap()
            .info
            .contains_key(&phone.user_id())
    );
    assert!(report_request(report).await.is_err());
    source.grant_phone(&phone).unwrap();
    assert!(
        !source
            .device_directory()
            .unwrap()
            .info
            .contains_key(&phone.user_id())
    );
    source.set_device_hostname(None).unwrap();
    cursor = sync::DocumentSyncCursor::for_domain(AccountDocumentDomain::DeviceHostname);
    target
        .pull_account_documents_page(&peer, &mut cursor)
        .await
        .unwrap();
    assert!(
        !target
            .device_hostnames()
            .unwrap()
            .contains_key(&source.user_id())
    );
    gateway.phone_authorized(&phone).await.unwrap();
    assert_eq!(gateway.paired_phones(), vec![phone.user_id()]);
    let gateway = std::sync::Arc::new(gateway);
    drop(gateway.prepare_revocation(phone.user_id()).await);
    gateway.phone_authorized(&phone).await.unwrap();
    let revoke = gateway.prepare_revocation(phone.user_id()).await;
    assert!(tokio::task::spawn_blocking(revoke).await.unwrap().unwrap());
    assert!(gateway.paired_phones().is_empty());
    assert!(gateway.phone_authorized(&phone).await.is_err());
    server.abort();
    if let Err(error) = server.await {
        assert!(error.is_cancelled());
    }
}
#[tokio::test]
async fn canonical_left_denies_stale_physical_enqueue_and_fresh_lifetime_restores_it() {
    use crate::{
        channel::ChannelMeta,
        eventlog::{Event, EventKind},
        node::{AccountGroupRole, channel_account_authority::AccountAuthorityControl},
    };
    let dir = tempfile::tempdir().unwrap();
    let f = crate::node::channels::account_self_control::tests::fixture(false);
    let source = node_with_identity(
        &dir.path().join("source"),
        &f.account,
        DeviceIdentity::from_secret_bytes(f.member.secret_bytes().0, f.member.secret_bytes().1),
    );
    let stale = node(&dir.path().join("stale"), &f.account);
    let authority = f.events.last().unwrap().id;
    let grant = f.witness().grant;
    let inherited = crate::node::channel_account_bootstrap::DeviceControl::Inherit {
        authority,
        grant,
        device: stale.own_group_proof(),
        account_signature: f
            .account
            .sign(
                &crate::node::channel_account_bootstrap::inheritance_account_message(
                    f.group,
                    authority,
                    grant,
                    &stale.identity.public(),
                ),
            )
            .to_vec(),
    };
    let inheritance = Event::new(
        &stale.identity,
        f.group,
        1,
        vec![authority],
        3,
        3,
        EventKind::ChannelDeviceInheritance,
        inherited.encode(),
    );
    for target in [&source, &stale] {
        for event in f.events.iter().chain(std::iter::once(&inheritance)) {
            target
                .log
                .lock()
                .unwrap()
                .append_durable(event.clone())
                .unwrap();
        }
        settle_group_metadata(target, f.group);
        assert_eq!(
            target.account_group_access(f.group).unwrap().role,
            AccountGroupRole::Member
        );
    }
    source.publish_account_group_access_for(f.group);
    let key = AccountDocumentKey::GroupControl {
        channel: hex::encode(f.group.as_bytes()),
        source_device: source.user_id(),
    };
    let member_head = source.account_document(&key).unwrap().unwrap();
    stale
        .account_documents
        .lock()
        .unwrap()
        .merge(member_head.meta.clone(), member_head.payload())
        .unwrap();
    let leave = Event::new(
        &source.identity,
        f.group,
        1,
        vec![inheritance.id],
        4,
        4,
        EventKind::ChannelLeave,
        vec![],
    );
    source
        .log
        .lock()
        .unwrap()
        .append_durable(leave.clone())
        .unwrap();
    settle_group_metadata(&source, f.group);
    source.publish_account_group_access_for(f.group);
    assert_eq!(
        source.account_group_access(f.group).unwrap().role,
        AccountGroupRole::Left
    );
    let left_head = source.account_document(&key).unwrap().unwrap();
    stale
        .account_documents
        .lock()
        .unwrap()
        .merge(left_head.meta.clone(), left_head.payload())
        .unwrap();
    assert_eq!(
        stale.account_group_access(f.group).unwrap().role,
        AccountGroupRole::Left
    );
    assert!(
        stale
            .account_group_projection(f.group)
            .unwrap()
            .authority
            .is_member(&stale.identity.public(), &stale.own_group_proof()),
        "the real physical public cut deliberately still grants this device"
    );
    let snapshot = || {
        [
            "events.log",
            "sent.log",
            "delivery-transactions.log",
            "delivery-outbox.log",
            "channel.senders",
        ]
        .map(|name| std::fs::read(dir.path().join("stale").join(name)).ok())
    };
    let before = snapshot();
    let sender_before = stale
        .channels
        .lock()
        .unwrap()
        .state(&f.group)
        .unwrap()
        .export_my_senders();
    assert!(
        stale
            .enqueue_channel_message_reply_expiring_if(
                f.group,
                b"forbidden after account departure",
                None,
                None,
                |commit| commit()
            )
            .is_err(),
        "canonical Left must deny before allocating a Message or sender key"
    );
    assert_eq!(snapshot(), before);
    assert_eq!(
        stale
            .channels
            .lock()
            .unwrap()
            .state(&f.group)
            .unwrap()
            .export_my_senders(),
        sender_before
    );
    assert!(
        stale
            .delivery
            .lock()
            .unwrap()
            .pending_transactions()
            .is_empty()
    );

    // A real owner-authorized new lifetime supersedes the old terminal head.
    let fresh_root = Event::new(
        &f.owner,
        f.group,
        3,
        vec![leave.id],
        5,
        5,
        EventKind::MembershipChange,
        ChannelMeta {
            name: "Fresh accepted membership".into(),
            members: vec![f.owner.public(), stale.identity.public()],
            epoch: 2,
            owner: f.owner.public().user_id(),
        }
        .encode(),
    );
    let mut fresh = AccountAuthorityControl::decode(&f.events[1].ciphertext).unwrap();
    fresh.previous = Some(authority);
    fresh.legacy_bindings.clear();
    let member = fresh
        .grants
        .iter_mut()
        .find(|entry| entry.id() == Some(grant))
        .unwrap();
    member.incarnation = [99; 16];
    member.original = stale.own_group_proof();
    member.membership_event = fresh_root.id;
    member.acceptance_event = None;
    let fresh_authority = Event::new(
        &f.owner,
        f.group,
        4,
        vec![fresh_root.id],
        6,
        6,
        EventKind::ChannelAccountAuthority,
        fresh.signed_encode(f.group, &f.owner_account),
    );
    for event in [&leave, &fresh_root, &fresh_authority] {
        stale
            .log
            .lock()
            .unwrap()
            .append_durable(event.clone())
            .unwrap();
    }
    settle_group_metadata(&stale, f.group);
    stale.publish_account_group_access_for(f.group);
    let current = stale.account_group_access(f.group).unwrap();
    assert_eq!(current.role, AccountGroupRole::Member);
    assert!(
        current
            .sources
            .iter()
            .any(|source| source.device == stale.identity.public()
                && source.lifetime.membership == fresh_root.id)
    );
    stale
        .enqueue_channel_message_reply_expiring_if(
            f.group,
            b"allowed after a genuine new lifetime",
            None,
            None,
            |commit| commit(),
        )
        .unwrap();
}

#[test]
fn group_inventory_repeated_queries_reuse_intrinsic_validation_but_check_live_binding() {
    use std::sync::atomic::Ordering;
    let dir = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let source = node(&dir.path().join("source"), &account);
    let owner = node(&dir.path().join("owner"), &Account::generate());
    let id = group_inventory_legacy_fixture(&owner, &source, "Repeated inventory");
    let document = group_inventory_source_document(&source, id);
    let before = source.inventory_body_validations.load(Ordering::Relaxed);
    let live_before = source.inventory_live_binding_checks.load(Ordering::Relaxed);
    let first = source.group_inventory_references();
    assert!(first.contains_key(&hex::encode(id.as_bytes())));
    for _ in 0..8 {
        assert_eq!(source.group_inventory_references(), first);
        assert_eq!(source.group_inventory_references(), first);
    }
    assert_eq!(
        source.inventory_body_validations.load(Ordering::Relaxed) - before,
        1,
        "unchanged document bodies must be decoded and cryptographically validated once"
    );
    assert_eq!(
        source.inventory_live_binding_checks.load(Ordering::Relaxed) - live_before,
        17,
        "every direct inventory query must still check current source binding"
    );
    source
        .account_documents
        .lock()
        .unwrap()
        .remove_blob_for_test(document.meta.content_hash);
    assert!(
        source.group_inventory_references().is_empty(),
        "validated body must not mask a missing or corrupt durable blob"
    );
    let healed = group_inventory_source_document(&source, id);
    assert_eq!(healed.meta, document.meta);
    assert_eq!(source.group_inventory_references(), first);
    let mut forged_value: serde_json::Value = serde_json::from_slice(document.payload()).unwrap();
    forged_value["name"] = serde_json::json!("Forged replacement");
    let forged_payload = serde_json::to_vec(&forged_value).unwrap();
    let forged_meta = AccountDocumentMeta::new(
        &account,
        source.user_id(),
        document.meta.key.clone(),
        document.meta.revision + 1,
        &forged_payload,
        false,
    );
    assert!(
        source
            .account_documents
            .lock()
            .unwrap()
            .merge(forged_meta, &forged_payload)
            .is_err(),
        "warm memo must not accept changed payload with stale directory signature"
    );
    assert_eq!(source.group_inventory_references(), first);
    let tombstone = AccountDocumentMeta::new(
        &account,
        source.user_id(),
        document.meta.key.clone(),
        document.meta.revision + 1,
        &[],
        true,
    );
    source
        .account_documents
        .lock()
        .unwrap()
        .merge(tombstone, &[])
        .unwrap();
    assert!(
        source.group_inventory_references().is_empty(),
        "warm memo must honor signed retraction"
    );
    assert!(
        !source
            .account_documents
            .lock()
            .unwrap()
            .merge(document.meta.clone(), document.payload())
            .unwrap(),
        "older live body must not resurrect retracted inventory"
    );
    assert!(source.group_inventory_references().is_empty());
    let foreign = node(&dir.path().join("foreign"), &Account::generate());
    assert!(
        foreign
            .account_documents
            .lock()
            .unwrap()
            .merge(document.meta.clone(), document.payload())
            .is_err()
    );
    assert!(foreign.group_inventory_references().is_empty());
}

#[test]
fn group_control_repeated_access_reuses_intrinsic_validation() {
    use crate::node::account_group::wire::control_head_body_validations;
    let dir = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let source = node(&dir.path().join("source"), &account);
    let group = crate::eventlog::ConversationId::new([24; 32]);
    let identity = source.identity.public();
    let genesis = crate::eventlog::Event::new(
        &source.identity,
        group,
        1,
        vec![],
        1,
        1,
        crate::eventlog::EventKind::MembershipChange,
        crate::channel::ChannelMeta {
            name: "Repeated control head".into(),
            members: vec![identity.clone()],
            epoch: 0,
            owner: identity.user_id(),
        }
        .encode(),
    );
    source.log.lock().unwrap().append_durable(genesis).unwrap();
    source.process_channel(group);
    settle_group_metadata(&source, group);
    source.publish_account_group_access_for(group);
    assert_eq!(
        source
            .account_documents
            .lock()
            .unwrap()
            .group_control_rows(&hex::encode(group.as_bytes()))
            .len(),
        1
    );
    let reads = || source.account_documents.lock().unwrap().body_read_count();
    let start = reads();
    let before = control_head_body_validations();
    let first = source.account_group_access(group).unwrap();
    for _ in 0..8 {
        let current = source.account_group_access(group).unwrap();
        assert_eq!(current.role, first.role);
        assert_eq!(current.execution, first.execution);
        assert_eq!(current.sources.len(), first.sources.len());
    }
    assert_eq!(
        reads() - start,
        9,
        "each decision must read the one durable head exactly once"
    );
    assert_eq!(
        control_head_body_validations() - before,
        1,
        "unchanged signed control head must cross the full-body decode/crypto path once"
    );
}

#[tokio::test]
async fn idle_resource_physical_channel_listing_skips_unused_inventory_bodies() {
    let dir = tempfile::tempdir().unwrap();
    let source = node(&dir.path().join("source"), &Account::generate());
    let owner = node(&dir.path().join("owner"), &Account::generate());
    let id = group_inventory_legacy_fixture(&owner, &source, "Physical inventory");
    group_inventory_source_document(&source, id);
    let before = source.test_group_inventory_body_read_count();
    assert!(
        source
            .group_inventory_references()
            .contains_key(&hex::encode(id.as_bytes()))
    );
    assert!(
        source.test_group_inventory_body_read_count() > before,
        "fixture must contain a real inventory body"
    );
    let before = source.test_group_inventory_body_read_count();
    for _ in 0..8 {
        assert!(
            source
                .list_channels()
                .unwrap()
                .iter()
                .any(|channel| channel.id == id)
        );
    }
    assert_eq!(source.test_group_inventory_body_read_count(), before);
    let mut maintenance =
        crate::node::channel_account_maintenance::ChannelAccountMaintenance::default();
    for _ in 0..8 {
        source.maintain_account_channels(&mut maintenance).await;
    }
    assert_eq!(source.test_group_inventory_body_read_count(), before);
}

#[test]
fn idle_resource_nonlocal_inventory_listing_reads_and_checks_live_sources() {
    use std::sync::atomic::Ordering;
    let dir = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let source = node(&dir.path().join("source"), &account);
    let target = node(&dir.path().join("target"), &account);
    let owner = node(&dir.path().join("owner"), &Account::generate());
    let id = group_inventory_legacy_fixture(&owner, &source, "Reference only");
    let document = group_inventory_source_document(&source, id);
    target
        .account_documents
        .lock()
        .unwrap()
        .merge(document.meta.clone(), document.payload())
        .unwrap();
    assert!(!target.channels.lock().unwrap().channel_ids().contains(&id));
    let reads = target.test_group_inventory_body_read_count();
    let checks = target.inventory_live_binding_checks.load(Ordering::Relaxed);
    for _ in 0..8 {
        let summary = target
            .list_channels()
            .unwrap()
            .into_iter()
            .find(|c| c.id == id)
            .unwrap();
        assert!(summary.archived);
        assert_eq!(summary.name, "Reference only");
    }
    assert_eq!(target.test_group_inventory_body_read_count() - reads, 8);
    assert_eq!(
        target.inventory_live_binding_checks.load(Ordering::Relaxed) - checks,
        8
    );
    assert!(
        !target.channels.lock().unwrap().channel_ids().contains(&id),
        "inventory must not install membership"
    );
    target
        .account_documents
        .lock()
        .unwrap()
        .remove_blob_for_test(document.meta.content_hash);
    assert!(
        !target.list_channels().unwrap().iter().any(|c| c.id == id),
        "warm validation must not hide missing durable inventory"
    );
}

#[tokio::test]
async fn maintenance_uses_archived_checkpoint_ids_without_rereading_display_inventory() {
    use crate::node::channel_account_maintenance::ChannelAccountMaintenance;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    let dir = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let source = node(&dir.path().join("source"), &account);
    let target = node(&dir.path().join("target"), &account);
    let owner = node(&dir.path().join("owner"), &Account::generate());
    let id = group_inventory_legacy_fixture(&owner, &source, "Retained history");
    let document = group_inventory_source_document(&source, id);
    target
        .account_documents
        .lock()
        .unwrap()
        .merge(document.meta.clone(), document.payload())
        .unwrap();
    let event = source.log.lock().unwrap().events(&id).unwrap()[0].clone();
    {
        let mut log = target.log.lock().unwrap();
        log.append(event).unwrap();
        assert!((0..32).any(|_| {
            target
                .channel_checkpoints
                .project_step(log.repository().unwrap(), &target.identity, id)
                .unwrap()
        }));
    }
    assert!(target.channels.lock().unwrap().state(&id).is_none());
    assert!(
        target
            .channel_checkpoints
            .metadata_page(None, false)
            .unwrap()
            .iter()
            .any(|state| state.id() == id)
    );
    let visits = Arc::new(AtomicUsize::new(0));
    let count = visits.clone();
    *target.account_channel_maintenance_test_hook.lock().unwrap() =
        Some(Arc::new(move |channel| {
            assert_eq!(channel, id);
            count.fetch_add(1, Ordering::Relaxed);
            false
        }));
    let mut work = ChannelAccountMaintenance::default();
    let reads = || target.test_group_inventory_body_read_count();
    let before = reads();
    for _ in 0..8 {
        target.maintain_account_channels(&mut work).await;
    }
    assert_eq!(visits.load(Ordering::Relaxed), 8);
    assert_eq!(
        reads() - before,
        0,
        "archived IDs do not need display inventory"
    );
    assert_eq!(target.list_channels().unwrap()[0].name, "Retained history");
    assert_eq!(
        reads() - before,
        1,
        "the display still needs live inventory"
    );
    assert!(!target.channel_can_send(id).unwrap());
}

#[tokio::test]
async fn deferred_inventory_ignores_unrelated_routes_but_rechecks_live_sources() {
    use crate::discovery::Announce;
    use crate::node::channel_account_maintenance::ChannelAccountMaintenance;
    use std::net::Ipv4Addr;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    let dir = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let source = node(&dir.path().join("source"), &account);
    let target = node(&dir.path().join("target"), &account);
    let owner = node(&dir.path().join("owner"), &Account::generate());
    let id = group_inventory_legacy_fixture(&owner, &source, "Archived group");
    let document = group_inventory_source_document(&source, id);
    target
        .account_documents
        .lock()
        .unwrap()
        .merge(document.meta.clone(), document.payload())
        .unwrap();
    let other = Announce::new_with_account(
        &DeviceIdentity::generate(),
        &Account::generate(),
        "other",
        47476,
    );
    let route = |ip| {
        target.roster.lock().unwrap().update(
            &other,
            Ipv4Addr::new(127, 0, 0, ip).into(),
            &target.user_id(),
        );
    };
    route(1);
    let visits = Arc::new(AtomicUsize::new(0));
    let count = visits.clone();
    *target.account_channel_maintenance_test_hook.lock().unwrap() =
        Some(Arc::new(move |channel| {
            assert_eq!(channel, id);
            count.fetch_add(1, Ordering::Relaxed);
            false
        }));
    let mut work = ChannelAccountMaintenance::default();
    target.maintain_account_channels(&mut work).await;
    assert_eq!(visits.load(Ordering::Relaxed), 1);
    let deadline = work.deadline();
    let reads = || target.test_group_inventory_body_read_count();
    let before = reads();
    for ip in 2..=7 {
        route(ip);
        target
            .maintain_account_channels_after_wake(&mut work, true)
            .await;
    }
    assert_eq!(
        reads() - before,
        0,
        "route-only wakes reopened archived inventory"
    );
    assert_eq!(visits.load(Ordering::Relaxed), 1);
    assert_eq!(work.deadline(), deadline);

    // A new scheduling input and an explicit turn must still rediscover the group.
    target
        .privacy
        .projection_revision
        .fetch_add(1, Ordering::SeqCst);
    target
        .maintain_account_channels_after_wake(&mut work, true)
        .await;
    assert_eq!(visits.load(Ordering::Relaxed), 2);
    assert_eq!(reads() - before, 1);
    route(8);
    target
        .maintain_account_channels_after_wake(&mut work, false)
        .await;
    assert_eq!(visits.load(Ordering::Relaxed), 3);
    target
        .account_documents
        .lock()
        .unwrap()
        .remove_blob_for_test(document.meta.content_hash);
    target
        .maintain_account_channels_after_wake(&mut work, false)
        .await;
    assert_eq!(
        visits.load(Ordering::Relaxed),
        3,
        "a missing body cannot grant visibility"
    );
    *target.account_channel_maintenance_test_hook.lock().unwrap() = None;
}

#[tokio::test]
async fn private_notes_keep_independent_certified_writers_and_reject_stale_updates() {
    let dir = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let source = node(&dir.path().join("source"), &account);
    let sibling = node(&dir.path().join("sibling"), &account);
    let key = |device: &Node| AccountDocumentKey::PrivateNote {
        note_id: "c".repeat(32),
        source_device: device.identity.public().user_id(),
    };
    let payload=br##"{"title":"private","body":"# Hello","updated":1,"pinned":false,"state":"active","clock":{}}"##;
    let put = |n: &Node, k, bytes: &[u8]| {
        n.put_account_document_if(k, bytes.to_vec(), None, |commit| commit())
    };
    assert!(put(&source, key(&sibling), payload).is_err());
    assert!(put(&source, key(&source), b"{}").is_err());
    put(&source, key(&source), payload).unwrap();
    assert!(put(&source, key(&source), payload).is_err());
    put(&sibling, key(&sibling), payload).unwrap();
    source
        .set_device_sync_category(SyncCategory::History, false)
        .unwrap();
    pull_document_cycle(&source, &sibling, &account).await;
    assert!(sibling.account_document(&key(&source)).unwrap().is_none());
    source
        .set_device_sync_category(SyncCategory::History, true)
        .unwrap();
    pull_document_cycle(&source, &sibling, &account).await;
    assert_eq!(
        sibling
            .account_documents(AccountDocumentDomain::PrivateNote, None, 64)
            .unwrap()
            .items
            .len(),
        2
    );
}
