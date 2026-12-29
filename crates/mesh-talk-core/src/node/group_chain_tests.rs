//! S12: three simulated LANs (A-B, C-D, E-F), joined only by B-C and D-E.
//! Every edge is real authenticated loopback TCP; roster adjacency is the
//! simulated reachability boundary. No discovery task, relay, or all-to-all route
//! is installed. Explicit production recovery ticks make each boundary observable.
use super::{Node, test_support::IndependentPeerRuntime};
use crate::{
    discovery::{Announce, Roster},
    eventlog::{ConversationId, EventLog},
    identity::device::DeviceIdentity,
};
use std::{
    net::{IpAddr, Ipv4Addr, SocketAddr},
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{net::TcpListener, sync::mpsc, task::JoinHandle};

struct Chain {
    _dir: tempfile::TempDir,
    nodes: Vec<Arc<Node>>,
    addresses: Vec<SocketAddr>,
    servers: Vec<Option<JoinHandle<()>>>,
    recovery_trace: Arc<Mutex<std::collections::VecDeque<(u128, usize, String)>>>,
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn current_group_metadata_crosses_real_tcp_after_owner_goes_offline() {
    let mut chain = tokio::time::timeout(Duration::from_secs(30), Chain::new())
        .await
        .expect("independent group hosts must initialize before the protocol window");
    let phase = std::cell::Cell::new("create owner invitation");
    tokio::time::timeout(Duration::from_secs(20), async {
        let group = chain.nodes[0]
            .create_channel_invited("metadata", vec![chain.nodes[1].identity.public()])
            .await
            .unwrap();
        phase.set("accepted holder pulls owner invitation");
        chain.round(1, 0, group).await;
        phase.set("holder accepts owner invitation");
        chain.nodes[1].accept_channel_invite(group).await.unwrap();
        phase.set("holder pushes acceptance to owner");
        chain.round(1, 0, group).await;
        phase.set("owner publishes history policy");
        chain.nodes[0]
            .set_channel_history_policy(group, crate::channel::HistoryPolicy::Off)
            .await
            .unwrap();
        phase.set("owner publishes announcement");
        chain.nodes[0]
            .set_channel_announcement_if(group, Some("Current announcement"), None, |commit| {
                commit()
            })
            .await
            .unwrap();
        phase.set("owner invites downstream member");
        chain.nodes[0]
            .add_channel_member(group, chain.nodes[2].identity.public())
            .await
            .unwrap();
        phase.set("holder pulls current owner metadata and downstream invitation");
        chain.round(1, 0, group).await;
        phase.set("unaccepted downstream pulls accepted holder");
        chain.round(2, 1, group).await;
        let mut denied = false;
        for _ in 0..128 {
            match chain.nodes[2].channel_metadata(group) {
                Err(_) => {
                    denied = true;
                    break;
                }
                Ok(value) => {
                    assert!(
                        value.query_pending,
                        "unaccepted membership must not become readable"
                    );
                    assert!(value.cover.is_none());
                    assert!(value.announcement.is_none());
                    assert!(value.announcement_history.is_empty());
                }
            }
            tokio::task::yield_now().await;
        }
        assert!(denied, "prepared metadata must deny unaccepted membership");
        phase.set("downstream accepts invitation");
        chain.nodes[2].accept_channel_invite(group).await.unwrap();
        phase.set("holder pulls downstream acceptance");
        chain.round(1, 2, group).await;
        chain.servers[0].take().unwrap().abort();
        assert!(
            chain.nodes[2]
                .channel_metadata(group)
                .unwrap()
                .announcement
                .is_none()
        );
        phase.set("holder retries retained authorized metadata with owner offline");
        let mut released = Vec::new();
        for _ in 0..128 {
            released = chain.nodes[1].retry_group_metadata().unwrap();
            if !released.is_empty() {
                break;
            }
            tokio::task::yield_now().await;
        }
        assert_eq!(released, vec![group]);
        phase.set("accepted downstream pulls metadata from reachable holder with owner offline");
        chain.round(2, 1, group).await;
        let mut metadata = None;
        for _ in 0..128 {
            let value = chain.nodes[2].channel_metadata(group).unwrap();
            if !value.query_pending {
                metadata = Some(value);
                break;
            }
            assert!(value.announcement.is_none());
            tokio::task::yield_now().await;
        }
        assert_eq!(
            metadata
                .expect("selected metadata must finish")
                .announcement
                .unwrap()
                .content
                .as_deref(),
            Some("Current announcement")
        );
        assert!(
            chain.nodes[2]
                .channel_history(group, 100)
                .unwrap()
                .is_empty()
        );
    })
    .await
    .unwrap_or_else(|_| {
        panic!(
            "group metadata must converge over a reachable accepted holder: phase={}",
            phase.get()
        )
    });
}

impl Drop for Chain {
    fn drop(&mut self) {
        for server in self.servers.iter().flatten() {
            server.abort();
        }
    }
}

impl Chain {
    async fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let mut nodes = Vec::new();
        let mut addresses = Vec::new();
        let mut listeners = Vec::new();
        for i in 0..7 {
            let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
            addresses.push(listener.local_addr().unwrap());
            listeners.push(listener);
            let (dm, _) = mpsc::unbounded_channel();
            let (channel, _) = mpsc::unbounded_channel();
            let (file, _) = mpsc::unbounded_channel();
            // Sidecars and managed media belong to the directory, not the log
            // filename. Independent network peers must never share that store.
            let node_dir = dir.path().join(i.to_string());
            std::fs::create_dir(&node_dir).unwrap();
            let node = Node::open(
                DeviceIdentity::generate(),
                Arc::new(Mutex::new(Roster::default())),
                dm,
                channel,
                file,
                &node_dir.join("events.log"),
                &node_dir.join("sent.log"),
                "pw",
            )
            .unwrap();
            node.set_post_office_enabled(false);
            nodes.push(node);
        }
        let servers = listeners
            .into_iter()
            .zip(&nodes)
            .map(|(listener, node)| Some(Self::serve(Arc::clone(node), listener)))
            .collect();
        let chain = Self {
            _dir: dir,
            nodes,
            addresses,
            servers,
            recovery_trace: Arc::default(),
        };
        for index in 0..6 {
            chain.refresh_adjacent_presence(index);
        }
        chain
    }

    // No discovery worker runs here. Long invitation and ancestry exchanges
    // can outlive a presence lease. Renew only the two original live edges
    // before a bounded pull, never the outsider or a stopped bridge.
    fn refresh_adjacent_presence(&self, index: usize) {
        self.refresh_live_neighbors(index, |peer| {
            self.servers[peer]
                .as_ref()
                .is_some_and(|task| !task.is_finished())
        });
    }

    fn refresh_live_neighbors(&self, index: usize, live: impl Fn(usize) -> bool) {
        assert!(index < 6);
        let node = &self.nodes[index];
        for adjacent in [index.checked_sub(1), Some(index + 1)]
            .into_iter()
            .flatten()
        {
            if adjacent >= 6 || !live(adjacent) {
                continue;
            }
            let proof = Announce::new(
                &self.nodes[adjacent].identity,
                "adjacent member",
                self.addresses[adjacent].port(),
            );
            node.roster.lock().unwrap().update(
                &proof,
                IpAddr::V4(Ipv4Addr::LOCALHOST),
                &node.user_id(),
            );
        }
    }

    fn enable_recovery_trace(&self) {
        let started = std::time::Instant::now();
        for (index, node) in self.nodes.iter().enumerate() {
            let trace = self.recovery_trace.clone();
            *node.account_client_test_hook.lock().unwrap() = Some(Arc::new(move |_, phase| {
                if !phase.starts_with("channel_recovery_")
                    && !phase.starts_with("dial_")
                    && !phase.starts_with("range_prepare_")
                {
                    return;
                }
                let mut trace = trace.lock().unwrap();
                if trace.len() == 256 {
                    trace.pop_front();
                }
                trace.push_back((started.elapsed().as_millis(), index, phase));
            }));
        }
    }

    fn serve(node: Arc<Node>, listener: TcpListener) -> JoinHandle<()> {
        // Use the production admission/serving path without background recovery:
        // each test drives precisely the same recovery operation used by the host.
        tokio::spawn(async move {
            let mut connections = tokio::task::JoinSet::new();
            loop {
                let (stream, _) = listener.accept().await.unwrap();
                let node = Arc::clone(&node);
                connections.spawn(async move {
                    if let Ok(channel) = node.privacy_accept(stream).await {
                        node.serve_connection(channel).await;
                    }
                });
                while connections.try_join_next().is_some() {}
            }
        })
    }

    async fn round(&self, from: usize, to: usize, channel: ConversationId) {
        assert!(from.abs_diff(to) == 1, "only adjacent members have routes");
        let mut connection = self.nodes[from]
            .privacy_dial(self.addresses[to], &self.nodes[to].identity.public())
            .await
            .unwrap();
        let store = self.nodes[from].sync_store(&self.nodes[to].identity.public());
        super::session::request_round(&mut connection, &store, channel)
            .await
            .unwrap();
        // This topology has no recovery worker. Complete only the local
        // reception admitted by this exact round before observing its result.
        self.settle_retained(from, channel).await;
        // The server processes the final appended round after its response.
        tokio::task::yield_now().await;
        self.settle_retained(to, channel).await;
    }

    // No background recovery is running in this topology fixture. Advance only
    // already-retained local work, never create an extra route across a partition.
    async fn settle_retained(&self, index: usize, channel: ConversationId) {
        let node = &self.nodes[index];
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                // The independent server may append after the previous cut.
                // Reprepare retained canonical metadata before retrying plaintext.
                node.await_channel_metadata(channel).await.unwrap();
                match node.process_channel_reception_inner(channel, "live") {
                    Ok(()) | Err(super::NodeError::Log(crate::eventlog::LogError::StaleCursor)) => {
                    }
                    Err(error) => panic!("retained channel work failed: {error}"),
                }
                node.process_channel_file_reception(channel, "live")
                    .unwrap();
                let pending: bool = node
                    .storage
                    .database()
                    .read(|c| {
                        c.query_row(
                            "SELECT EXISTS(SELECT 1 FROM channel_runtime_work WHERE channel=?1)",
                            [channel.as_bytes().as_slice()],
                            |row| row.get(0),
                        )
                        .map_err(Into::into)
                    })
                    .unwrap();
                if !pending && node.pending_channel_file().is_none() {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("bounded retained channel work must converge locally");
    }

    async fn accepted_group(&self) -> ConversationId {
        let channel = self.nodes[0]
            .create_channel_invited(
                "three LANs",
                self.nodes[1..6]
                    .iter()
                    .map(|node| node.identity.public())
                    .collect(),
            )
            .await
            .unwrap();
        for i in 1..6 {
            self.round(i, i - 1, channel).await;
            assert!(
                self.nodes[i]
                    .list_channels()
                    .unwrap()
                    .iter()
                    .any(|c| c.id == channel && c.pending_invite)
            );
            self.nodes[i].accept_channel_invite(channel).await.unwrap();
        }
        // Bring every signed acceptance back to A, then distribute that causal
        // ancestry forward before A encrypts the tested message.
        for i in (0..5).rev() {
            self.round(i, i + 1, channel).await;
        }
        for i in 1..6 {
            self.round(i, i - 1, channel).await;
        }
        for node in &self.nodes[..6] {
            assert!(
                node.list_channels()
                    .unwrap()
                    .iter()
                    .any(|c| c.id == channel && !c.pending_invite)
            );
        }
        assert_eq!(self.nodes[0].roster.lock().unwrap().peers().len(), 1);
        let roster = self.nodes[0].roster.lock().unwrap();
        let remote_c = self.nodes[2].user_id();
        assert!(
            !roster
                .peers()
                .iter()
                .any(|peer| peer.public.user_id() == remote_c
                    && !peer.presence_evidence(std::time::Instant::now()).is_empty()),
            "accepted group ancestry through B cannot establish C's presence at A"
        );
        channel
    }

    // A sharing barrier or partition deliberately prevents full convergence.
    // Exercise one real adjacent attempt and settle only its retained local work.
    async fn attempt_blocked_recovery(&self, index: usize, channel: ConversationId) {
        let phase = std::cell::Cell::new("adjacent network pull");
        tokio::time::timeout(Duration::from_secs(5), async {
            self.refresh_adjacent_presence(index);
            let node = &self.nodes[index];
            node.channel_recovery_pending
                .lock()
                .unwrap()
                .remove(&channel);
            node.pull_one_channel_from_member(0).await;
            phase.set("retained local canonical and plaintext settle");
            self.settle_retained(index, channel).await;
        })
        .await
        .unwrap_or_else(|_| {
            panic!(
                "bounded blocked adjacent recovery: node_index={index} phase={}",
                phase.get()
            )
        });
    }

    async fn recover_retained(&self, index: usize, channel: ConversationId) {
        self.recover_until(index, channel, None).await;
    }

    async fn recover_until(
        &self,
        index: usize,
        channel: ConversationId,
        messages: Option<&[&[u8]]>,
    ) {
        // The original recovery deadline includes deferred local processing.
        // No worker or additional network route is introduced by this barrier.
        let phase = std::cell::Cell::new("admission");
        let iteration = std::cell::Cell::new(0usize);
        let retry_waits = std::cell::Cell::new(0usize);
        let last_delay = std::cell::Cell::new(Duration::ZERO);
        tokio::time::timeout(Duration::from_secs(5), async {
            self.refresh_adjacent_presence(index);
            let node = &self.nodes[index];
            for turn in 0..128 {
                iteration.set(turn + 1);
                // This fixture drives recovery without the periodic worker.
                // The restored upstream listener can have the same address,
                // so the failed dial's cooldown remains valid. Wait inside
                // the original deadline before spending another pull turn.
                if messages.is_some()
                    && let Some(upstream) = index.checked_sub(1)
                    && let Some(delay) = node.member_retry_remaining(
                        channel, &self.nodes[upstream].user_id(),
                    )
                {
                    phase.set("upstream retry deadline");
                    retry_waits.set(retry_waits.get() + 1);
                    last_delay.set(delay);
                    tokio::time::sleep(delay).await;
                }
                node.channel_recovery_pending
                    .lock()
                    .unwrap()
                    .remove(&channel);
                // These independent hosts have no maintenance loop. A server
                // can retain the previous exchange before its local projection
                // is ready to serve the next one. Drive that already-admitted
                // local work just as `round` does, without adding network edges.
                phase.set("adjacent retained local preparation");
                for adjacent in [index.checked_sub(1), index.checked_add(1)]
                    .into_iter()
                    .flatten()
                    .filter(|adjacent| *adjacent < self.nodes.len())
                {
                    if self.servers[adjacent].is_some() {
                        self.settle_retained(adjacent, channel).await;
                    }
                }
                phase.set("adjacent network pull");
                node.pull_one_channel_from_member(turn).await;
                phase.set("retained local canonical and plaintext settle");
                self.settle_retained(index, channel).await;
                phase.set("continuation check");
                let pending = node
                    .channel_recovery_pending
                    .lock()
                    .unwrap()
                    .remove(&channel);
                // Delivery across a restored bridge is witnessed by exact local
                // history, independently of an unfinished reverse comparison
                // with another adjacent holder. Other fixtures still require
                // the recovery queue itself to finish.
                if messages.map_or(!pending, |messages| {
                    messages.iter().all(|text| self.has_text(index, channel, text))
                }) {
                    return;
                }
                tokio::task::yield_now().await;
            }
            panic!("adjacent recovery did not settle in 128 turns: node_index={index} phase={} expected_messages={}", phase.get(), messages.is_some());
        })
        .await
        .unwrap_or_else(|_| {
            let expected_present = messages.map(|expected| {
                self.nodes[index].channel_history(channel, 100).map(|history| {
                    expected.iter().all(|text| history.iter().any(|entry| entry.text == *text))
                }).map_err(|error| error.to_string())
            });
            panic!(
                "bounded adjacent recovery and retained projection: node_index={index} iteration={} phase={} retry_waits={} last_delay={:?} expected_present={expected_present:?} trace={:?}",
                iteration.get(),
                phase.get(),
                retry_waits.get(),
                last_delay.get(),
                self.recovery_trace.lock().unwrap()
            )
        });
    }

    fn has_text(&self, index: usize, channel: ConversationId, text: &[u8]) -> bool {
        self.nodes[index]
            .channel_history(channel, 100)
            .unwrap()
            .iter()
            .any(|entry| entry.text == text)
    }
}

#[tokio::test]
async fn network_assistance_revokes_replication_but_preserves_incoming_and_signed_intent() {
    use super::NetworkAssistance;
    let chain = Chain::new().await;
    let group = chain.accepted_group().await;
    let middle = &chain.nodes[1];
    let last = &chain.nodes[2];
    middle.set_network_assistance(NetworkAssistance {
        enabled: false,
        ..Default::default()
    });
    chain.nodes[0]
        .send_channel_message(group, b"local pause")
        .await
        .unwrap();
    chain.recover_until(1, group, Some(&[b"local pause"])).await;
    assert!(middle.channel_replica_enabled(group, &middle.user_id()));
    assert!(middle.group_file_sharing_status().paused);
    chain.attempt_blocked_recovery(2, group).await;
    assert!(!chain.has_text(2, group, b"local pause"));
    middle.set_network_assistance(NetworkAssistance {
        files: false,
        ..Default::default()
    });
    last.set_network_assistance(NetworkAssistance {
        receive_messages: false,
        ..Default::default()
    });
    chain.attempt_blocked_recovery(2, group).await;
    assert!(!chain.has_text(2, group, b"local pause"));
    last.set_network_assistance(Default::default());
    middle.set_network_assistance(NetworkAssistance {
        daily_limit_mib: 1,
        files: false,
        ..Default::default()
    });
    let before = middle.assistance_status().history;
    middle.toggle_assistance_pause();
    chain.attempt_blocked_recovery(2, group).await;
    assert!(!chain.has_text(2, group, b"local pause"));
    assert_eq!(middle.assistance_status().history, before);
    middle.toggle_assistance_pause();
    chain.recover_until(2, group, Some(&[b"local pause"])).await;
    assert!(middle.assistance_status().history > before);
    assert_eq!(
        middle.assistance_status().daily_used,
        middle.assistance_status().history - before
    );
    let remaining = 1024 * 1024 - middle.assistance_status().daily_used;
    middle
        .assistance_activity
        .budget
        .reserve(remaining)
        .await
        .unwrap()
        .sent();
    chain.nodes[0]
        .send_channel_message(group, b"quota")
        .await
        .unwrap();
    chain.recover_until(1, group, Some(&[b"quota"])).await;
    chain.attempt_blocked_recovery(2, group).await;
    assert!(!chain.has_text(2, group, b"quota"));
    middle.set_network_assistance(NetworkAssistance {
        daily_limit_mib: 2,
        files: false,
        ..Default::default()
    });
    chain.recover_until(2, group, Some(&[b"quota"])).await;
    assert!(middle.group_file_sharing_status().paused);
}

#[tokio::test]
async fn group_chain_crosses_three_lans_without_sender_routes_or_relays() {
    let chain = Chain::new().await;
    chain.enable_recovery_trace();
    let group = chain.accepted_group().await;
    chain.nodes[0]
        .send_channel_message(group, b"A to F through members")
        .await
        .unwrap();
    for i in 1..6 {
        chain
            .recover_until(i, group, Some(&[b"A to F through members"]))
            .await;
        assert!(
            chain.has_text(i, group, b"A to F through members"),
            "member {i} decrypts original author's event"
        );
    }
    let original = chain.nodes[0].channel_history(group, 100).unwrap()[0].id;
    for node in &chain.nodes[1..6] {
        assert_eq!(node.channel_history(group, 100).unwrap()[0].id, original);
    }
    // A fully authenticated nonmember guesses the group id and bypasses the
    // local projection using a raw sync store: the serving member must deny it.
    let outsider = &chain.nodes[6];
    let mut connection = outsider
        .privacy_dial(chain.addresses[4], &chain.nodes[4].identity.public())
        .await
        .unwrap();
    let unguarded = Mutex::new(EventLog::default());
    let _ = super::session::request_round(&mut connection, &unguarded, group).await;
    assert!(
        unguarded.lock().unwrap().events(&group).is_empty(),
        "no group metadata, keys, or content disclosed to a nonmember"
    );
    // A second reconciliation does not duplicate the delivered message.
    chain
        .recover_until(5, group, Some(&[b"A to F through members"]))
        .await;
    assert_eq!(chain.nodes[5].channel_history(group, 100).unwrap().len(), 1);
    // Removal rotates the epoch. Even a formerly accepted member cannot
    // recover the later sender key or ciphertext by guessing the group id.
    chain.nodes[0]
        .remove_channel_member(group, &chain.nodes[5].user_id())
        .await
        .unwrap();
    for i in 1..5 {
        chain.recover_retained(i, group).await;
    }
    chain.nodes[0]
        .send_channel_message(group, b"after F removal")
        .await
        .unwrap();
    for i in 1..5 {
        chain
            .recover_until(i, group, Some(&[b"after F removal"]))
            .await;
    }
    assert!(chain.has_text(4, group, b"after F removal"));
    let mut removed_connection = chain.nodes[5]
        .privacy_dial(chain.addresses[4], &chain.nodes[4].identity.public())
        .await
        .unwrap();
    let removed_store = Mutex::new(EventLog::default());
    let _ = super::session::request_round(&mut removed_connection, &removed_store, group).await;
    assert!(
        removed_store.lock().unwrap().events(&group).is_empty(),
        "removed member cannot fetch rekey or later ciphertext"
    );
    assert!(!chain.has_text(5, group, b"after F removal"));
}

#[tokio::test]
async fn metered_group_file_replica_pauses_both_directions_without_losing_history_or_chunks() {
    assert_metered_group_file_replica(crate::file::FileKind::Media).await;
}

#[tokio::test]
async fn metered_group_file_replica_preserves_explicit_attachment_consent() {
    assert_metered_group_file_replica(crate::file::FileKind::File).await;
}

async fn assert_metered_group_file_replica(kind: crate::file::FileKind) {
    use super::NetworkCost;
    use crate::eventlog::sync::SyncStore;
    let chain = Chain::new().await;
    let group = chain.accepted_group().await;
    let source = chain._dir.path().join("metered.png");
    // C has authenticated A previously, but has no current route to A. File
    // consent validates the original author independently of recovery holder B.
    {
        let mut roster = chain.nodes[2].roster.lock().unwrap();
        roster.update(
            &Announce::new(&chain.nodes[0].identity, "original author", 9),
            IpAddr::V4(Ipv4Addr::LOCALHOST),
            &chain.nodes[2].user_id(),
        );
        roster.forget(&chain.nodes[0].identity.public());
    }
    let mut payload = vec![7; crate::file::CHUNK_SIZE * 3];
    payload[..8].copy_from_slice(b"\x89PNG\r\n\x1a\n");
    std::fs::write(&source, &payload).unwrap();
    let file = chain.nodes[0]
        .send_file_channel(group, &source, kind)
        .await
        .unwrap();
    chain.round(1, 0, group).await;
    chain.nodes[1].process_file_events(group);
    if kind == crate::file::FileKind::File {
        assert_eq!(chain.nodes[1].file_progress(file).unwrap().unwrap().done, 0);
        chain.nodes[1].decide_attachment(file, true).unwrap();
    }
    chain.round(1, 0, file).await;
    let holder = &chain.nodes[1];
    assert!(holder.file_progress(file).unwrap().unwrap().done > 0);
    let retained = holder.log.lock().unwrap().events(&file).unwrap().len();
    let chunk_ids: std::collections::HashSet<_> = holder
        .log
        .lock()
        .unwrap()
        .events(&file)
        .unwrap()
        .iter()
        .map(|event| event.id)
        .collect();
    let group_events = holder.log.lock().unwrap().events(&group).unwrap().len();
    let peer = chain.nodes[2].identity.public();
    let inbound = holder.serve_sync_store(&peer);
    let outbound = holder.sync_store(&peer);
    assert!(!inbound.lock().unwrap().event_ids(&file).unwrap().is_empty());

    holder.set_network_cost(NetworkCost::Restricted);
    for store in [&inbound, &outbound] {
        let store = store.lock().unwrap();
        assert_eq!(
            store
                .event_ids(&file)
                .unwrap()
                .into_iter()
                .collect::<std::collections::HashSet<_>>(),
            chunk_ids,
            "a paused holder must advertise retained chunks to avoid duplicate downloads"
        );
        assert!(
            store
                .events_excluding(&file, &Default::default())
                .unwrap()
                .is_empty()
        );
        assert!(store.authorized_event_ids(&file).unwrap().is_empty());
        assert!(
            store
                .authorized_event_page(&file, &chunk_ids, 50_000)
                .unwrap()
                .is_empty()
        );
        assert!(
            !store.event_ids(&group).unwrap().is_empty(),
            "text and offers remain available"
        );
    }
    chain.round(2, 1, group).await;
    chain.settle_retained(2, group).await;
    if kind == crate::file::FileKind::File {
        chain.nodes[2].decide_attachment(file, true).unwrap();
    }
    chain.round(2, 1, file).await;
    assert!(
        chain.nodes[2]
            .log
            .lock()
            .unwrap()
            .events(&file)
            .unwrap()
            .is_empty()
    );
    assert_eq!(chain.nodes[2].file_progress(file).unwrap().unwrap().done, 0);
    assert!(!chain.nodes[2].file_ready_to_save(file).unwrap());
    assert_eq!(
        holder.log.lock().unwrap().events(&file).unwrap().len(),
        retained
    );
    assert_eq!(
        holder.log.lock().unwrap().events(&group).unwrap().len(),
        group_events
    );
    assert!(holder.channel_replica_enabled(group, &holder.user_id()));
    // The original source still supports the recipient's explicit download.
    chain.nodes[0].set_network_cost(NetworkCost::Restricted);
    assert!(
        !chain.nodes[0]
            .serve_sync_store(&holder.identity.public())
            .lock()
            .unwrap()
            .event_ids(&file)
            .unwrap()
            .is_empty()
    );

    assert_eq!(holder.assistance_status().files, 0);
    assert_eq!(chain.nodes[0].assistance_status().files, 0);
    holder.set_network_cost(NetworkCost::Unrestricted);
    holder.set_network_assistance(super::NetworkAssistance {
        daily_limit_mib: 500,
        ..Default::default()
    });
    chain.round(2, 1, file).await;
    assert!(holder.assistance_status().files > 0);
    assert_eq!(
        holder.assistance_status().daily_used,
        holder.assistance_status().files
    );
    assert_eq!(
        chain.nodes[2].file_progress(file).unwrap().unwrap().done,
        holder.file_progress(file).unwrap().unwrap().done
    );
    holder.set_network_cost(NetworkCost::Restricted);
    let mut connection = holder
        .privacy_dial(chain.addresses[2], &peer)
        .await
        .unwrap();
    let report = super::session::request_round(&mut connection, &outbound, file)
        .await
        .unwrap();
    assert_eq!(
        report.duplicates, 0,
        "a metered holder must not re-download its retained chunks"
    );
    assert!(holder.set_group_file_sharing_override(NetworkCost::Restricted, true));
    assert!(
        !outbound
            .lock()
            .unwrap()
            .events_excluding(&file, &Default::default())
            .unwrap()
            .is_empty()
    );
    holder
        .set_channel_replica_enabled(group, false)
        .await
        .unwrap();
    for store in [&inbound, &outbound] {
        assert!(
            store
                .lock()
                .unwrap()
                .events_excluding(&file, &Default::default())
                .unwrap()
                .is_empty(),
            "a temporary network exception must not override the saved sharing preference"
        );
    }
    assert_eq!(
        holder.log.lock().unwrap().events(&file).unwrap().len(),
        retained
    );
    let outsider = holder.serve_sync_store(&chain.nodes[6].identity.public());
    assert!(
        outsider
            .lock()
            .unwrap()
            .event_ids(&group)
            .unwrap()
            .is_empty()
    );
}

// Keep the restored listener runnable while adjacent peers prepare local history.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn group_chain_waits_for_sharing_and_recovers_after_bridge_partition() {
    let mut chain = Chain::new().await;
    let group = chain.accepted_group().await;
    chain.nodes[2]
        .set_channel_replica_enabled(group, false)
        .await
        .unwrap();
    chain.nodes[0]
        .send_channel_message(group, b"held behind C")
        .await
        .unwrap();
    for index in 1..=2 {
        chain
            .recover_until(index, group, Some(&[b"held behind C"]))
            .await;
    }
    assert!(
        chain.has_text(2, group, b"held behind C"),
        "share off still receives its own copy"
    );
    chain.nodes[2].retry_channel_controls().await;
    // A local send must not smuggle the retained A message as causal ancestry.
    // With this append-only DAG it waits downstream until a sharing holder can
    // supply those missing parents; the local send remains durably accepted.
    let held = chain.nodes[0].channel_history(group, 100).unwrap()[0].id;
    chain.nodes[2]
        .send_channel_message(group, b"C while not sharing")
        .await
        .unwrap();
    for i in 3..6 {
        chain.attempt_blocked_recovery(i, group).await;
    }
    for i in 3..6 {
        assert!(!chain.has_text(i, group, b"held behind C"));
        assert!(
            !chain.nodes[i].log.lock().unwrap().has(&held).unwrap(),
            "not even retained user-message ciphertext crosses the barrier"
        );
        assert!(
            !chain.has_text(i, group, b"C while not sharing"),
            "own send waits for missing signed parents"
        );
    }
    chain.nodes[2]
        .set_channel_replica_enabled(group, true)
        .await
        .unwrap();
    // Seed D only from its existing C edge before cutting the bridge. A full
    // D recovery sweep also contacts E and can legitimately forward the seed
    // before the test installs its partition.
    chain.round(3, 2, group).await;
    let messages: &[&[u8]] = &[b"held behind C", b"C while not sharing"];
    for text in messages {
        assert!(
            chain.has_text(3, group, text),
            "D must hold both messages before the cut"
        );
    }
    // D stops serving before E copies the event. No other cross-site edge exists.
    let server = chain.servers[3].take().unwrap();
    server.abort();
    let _ = server.await;
    chain.attempt_blocked_recovery(4, group).await;
    chain.attempt_blocked_recovery(5, group).await;
    for index in [4, 5] {
        for text in messages {
            assert!(
                !chain.has_text(index, group, text),
                "the cut must isolate E and F"
            );
        }
    }
    let listener = TcpListener::bind(chain.addresses[3]).await.unwrap();
    // Retire pre-cut idle transports on both ends of the restored edge.
    // The channel retry owner retains its same-route failure and deadline.
    chain.nodes[3].sessions.clear();
    chain.nodes[4].sessions.clear();
    chain.enable_recovery_trace();
    chain.servers[3] = Some(Chain::serve(Arc::clone(&chain.nodes[3]), listener));
    chain.refresh_adjacent_presence(3);
    chain.recover_until(4, group, Some(messages)).await;
    chain.recover_until(5, group, Some(messages)).await;
    assert!(chain.has_text(5, group, b"held behind C"));
    assert!(
        chain.has_text(5, group, b"C while not sharing"),
        "deferred own send also recovers with its missing parents"
    );
}

#[tokio::test]
async fn unprocessed_durable_group_never_exposes_events_to_nonmember() {
    use crate::eventlog::sync::SyncStore;
    let chain = Chain::new().await;
    let group = chain.nodes[0]
        .create_channel_invited(
            "unprocessed",
            chain.nodes[1..6]
                .iter()
                .map(|n| n.identity.public())
                .collect(),
        )
        .await
        .unwrap();
    let signed = chain.nodes[0]
        .log
        .lock()
        .unwrap()
        .events(&group)
        .unwrap()
        .into_iter()
        .collect::<Vec<_>>();
    for event in signed {
        chain.nodes[5].log.lock().unwrap().append(event).unwrap();
    }
    assert!(
        chain.nodes[5]
            .channels
            .lock()
            .unwrap()
            .state(&group)
            .is_none()
    );
    let store = chain.nodes[5].serve_sync_store(&chain.nodes[6].identity.public());
    {
        let store = store.lock().unwrap();
        assert_eq!(
            store.fingerprint_and_len(&group).unwrap(),
            (crate::eventlog::sync::fingerprint(Vec::new()), 0)
        );
        assert!(!store.requires_channel_v2(&group).unwrap());
        assert!(store.event_ids(&group).unwrap().is_empty());
        assert!(
            store
                .events_excluding(&group, &Default::default())
                .unwrap()
                .is_empty()
        );
    }
    let peer = chain.nodes[4].identity.public();
    let member_store = chain.nodes[5].serve_sync_store(&peer);
    let before = member_store
        .lock()
        .unwrap()
        .fingerprint_and_len(&group)
        .unwrap();
    assert!(
        before.1 > 0,
        "authorized invitation ancestry still bootstraps before book refresh"
    );
    chain.nodes[5].process_channel(group);
    chain.nodes[5].await_channel_metadata(group).await.unwrap();
    let replays = chain.nodes[5]
        .channel_projection_replays
        .load(std::sync::atomic::Ordering::Relaxed);
    assert_eq!(
        member_store
            .lock()
            .unwrap()
            .fingerprint_and_len(&group)
            .unwrap(),
        before
    );
    assert_eq!(
        chain.nodes[5]
            .channel_projection_replays
            .load(std::sync::atomic::Ordering::Relaxed)
            - replays,
        1,
        "populating owner pin and members invalidates an unprocessed-log entry"
    );
}

#[tokio::test]
async fn public_group_idle_metadata_is_reused_across_fresh_peer_scoped_stores() {
    use crate::eventlog::sync::SyncStore;
    use std::sync::atomic::Ordering;
    let chain = Chain::new().await;
    let group = chain.accepted_group().await;
    chain.nodes[0]
        .set_channel_replica_enabled(group, true)
        .await
        .unwrap();
    let node = &chain.nodes[0];
    let before = node.channel_projection_replays.load(Ordering::Relaxed);
    let first = node.serve_sync_store(&chain.nodes[2].identity.public());
    let fp = first.lock().unwrap().fingerprint_and_len(&group).unwrap();
    assert!(first.lock().unwrap().requires_channel_v2(&group).unwrap());
    let fresh = node.serve_sync_store(&chain.nodes[2].identity.public());
    assert_eq!(
        fresh.lock().unwrap().fingerprint_and_len(&group).unwrap(),
        fp
    );
    assert_eq!(
        node.channel_projection_replays.load(Ordering::Relaxed) - before,
        1,
        "idle probes share one authorized metadata projection across new connections"
    );
}

#[tokio::test]
async fn public_group_history_capability_metadata_is_cached_and_principal_scoped() {
    use crate::{channel::HistoryPolicy, eventlog::sync::SyncStore};
    use std::sync::atomic::Ordering;
    let chain = Chain::new().await;
    let group = chain.accepted_group().await;
    let node = &chain.nodes[0];
    let member = chain.nodes[2].identity.public();
    // Default invitations already contain a bounded history offer.
    let original = node
        .serve_sync_store(&member)
        .lock()
        .unwrap()
        .fingerprint_and_len(&group)
        .unwrap();
    node.set_channel_history_policy(group, HistoryPolicy::LastTen)
        .await
        .unwrap();
    let before = node.channel_projection_replays.load(Ordering::Relaxed);
    for _ in 0..2 {
        let store = node.serve_sync_store(&member);
        let store = store.lock().unwrap();
        assert!(store.requires_channel_v3(&group).unwrap());
        assert!(!store.requires_channel_v2(&group).unwrap());
        assert_ne!(store.fingerprint_and_len(&group).unwrap(), original);
    }
    assert_eq!(
        node.channel_projection_replays.load(Ordering::Relaxed) - before,
        1
    );
    let outsider = node.serve_sync_store(&chain.nodes[6].identity.public());
    let outsider = outsider.lock().unwrap();
    assert!(!outsider.requires_channel_v3(&group).unwrap());
    assert!(outsider.event_ids(&group).unwrap().is_empty());
}

#[tokio::test]
async fn public_group_metadata_invalidates_for_authority_history_and_privacy_changes() {
    use crate::{
        discovery::visibility::DiscoveryVisibility,
        eventlog::{EventKind, sync::SyncStore},
        identity::device::PublicIdentity,
    };
    use std::sync::atomic::Ordering;
    fn metadata(
        node: &Node,
        peer: &PublicIdentity,
        group: ConversationId,
    ) -> (([u8; 32], usize), bool) {
        let store = node.serve_sync_store(peer);
        let store = store.lock().unwrap();
        (
            store.fingerprint_and_len(&group).unwrap(),
            store.requires_channel_v2(&group).unwrap(),
        )
    }
    let chain = Chain::new().await;
    let group = chain.accepted_group().await;
    let node = &chain.nodes[0];
    let member = chain.nodes[2].identity.public();
    let original = metadata(node, &member, group);
    assert!(original.0.1 > 0);
    assert!(!original.1);
    assert_eq!(
        metadata(node, &chain.nodes[6].identity.public(), group).0.1,
        0,
        "cached member metadata never crosses principals"
    );
    let mut wrong_static = member.clone();
    wrong_static.x25519_pub = chain.nodes[6].identity.public().x25519_pub;
    assert_eq!(
        metadata(node, &wrong_static, group).0.1,
        0,
        "cache binds both identity keys"
    );

    node.send_channel_message(group, b"cache append")
        .await
        .unwrap();
    assert_ne!(
        metadata(node, &member, group).0,
        original.0,
        "durable append invalidates digest metadata"
    );
    node.append_event(group, EventKind::ChannelReplica, vec![0])
        .unwrap();
    let before_book_refresh = metadata(node, &member, group);
    assert!(before_book_refresh.0.1 > 0);
    assert!(before_book_refresh.1);
    node.process_channel(group);
    node.await_channel_metadata(group).await.unwrap();
    assert_eq!(
        metadata(node, &member, group).0.1,
        0,
        "sharing policy refresh invalidates even without another log append"
    );
    node.set_channel_replica_enabled(group, true).await.unwrap();
    assert!(metadata(node, &member, group).0.1 > 0);

    // Configuration can change without a generation increment. Public/private
    // mode and configured state are independent key inputs.
    let directory = chain._dir.path().join("privacy");
    std::fs::create_dir_all(&directory).unwrap();
    node.configure_privacy(
        &directory,
        "pw",
        &node.signed_announce("A", chain.addresses[0].port()),
        Arc::new(DiscoveryVisibility::new(true)),
    )
    .unwrap();
    let before = node.channel_projection_replays.load(Ordering::Relaxed);
    assert!(metadata(node, &member, group).0.1 > 0);
    assert_eq!(
        node.channel_projection_replays.load(Ordering::Relaxed) - before,
        1,
        "new public configuration does not reuse unconfigured entry"
    );
    node.set_invisible(true).await.unwrap();
    let before = node.channel_projection_replays.load(Ordering::Relaxed);
    let private = metadata(node, &member, group);
    assert!(
        node.channel_projection_replays.load(Ordering::Relaxed) > before,
        "invisible proofs are replayed, never read from the public cache"
    );
    let before = node.channel_projection_replays.load(Ordering::Relaxed);
    assert_eq!(metadata(node, &member, group), private);
    assert!(
        node.channel_projection_replays.load(Ordering::Relaxed) > before,
        "even unchanged private metadata replays current proofs"
    );
    node.set_invisible(false).await.unwrap();
    assert!(metadata(node, &member, group).0.1 > 0);
    let before = node.channel_projection_replays.load(Ordering::Relaxed);
    node.privacy.generation.fetch_add(1, Ordering::SeqCst);
    assert!(metadata(node, &member, group).0.1 > 0);
    assert_eq!(
        node.channel_projection_replays.load(Ordering::Relaxed) - before,
        1,
        "a changed public privacy generation invalidates metadata"
    );

    node.remove_channel_member(group, &member.user_id())
        .await
        .unwrap();
    assert_eq!(
        metadata(node, &member, group).0.1,
        0,
        "removal invalidates a former member's metadata"
    );
    let remaining = chain.nodes[3].identity.public();
    assert!(metadata(node, &remaining, group).0.1 > 0);
    node.log
        .lock()
        .unwrap()
        .retain_conversations(&Default::default())
        .unwrap();
    assert_eq!(
        metadata(node, &remaining, group).0.1,
        0,
        "whole-conversation compaction cannot expose erased metadata"
    );
    assert!(!metadata(node, &remaining, group).1);
}

#[tokio::test]
async fn public_group_metadata_cache_is_bounded_under_distinct_authenticated_principals() {
    use crate::eventlog::sync::SyncStore;
    let chain = Chain::new().await;
    let group = chain.accepted_group().await;
    for _ in 0..160 {
        let outsider = DeviceIdentity::generate().public();
        let store = chain.nodes[0].serve_sync_store(&outsider);
        assert_eq!(
            store.lock().unwrap().fingerprint_and_len(&group).unwrap().1,
            0
        );
    }
    assert_eq!(
        chain.nodes[0]
            .channel_projection_cache
            .lock()
            .unwrap()
            .len(),
        128
    );
    let member = chain.nodes[1].identity.public();
    let store = chain.nodes[0].serve_sync_store(&member);
    assert!(
        store.lock().unwrap().fingerprint_and_len(&group).unwrap().1 > 0,
        "eviction cannot change member authority"
    );
    assert!(
        chain.nodes[0]
            .channel_projection_cache
            .lock()
            .unwrap()
            .len()
            <= 128
    );
}

#[tokio::test]
async fn established_group_owner_pin_rejects_a_competing_signed_genesis() {
    use crate::{
        channel::ChannelMeta,
        eventlog::{Event, EventKind, sync::SyncStore},
    };
    let chain = Chain::new().await;
    let group = chain.accepted_group().await;
    chain.nodes[0]
        .send_channel_message(group, b"legitimate group content")
        .await
        .unwrap();
    let original = chain.nodes[0].channel_history(group, 100).unwrap()[0].id;
    let attacker = &chain.nodes[6];
    // Valid signature and self-consistent metadata do not confer authority over
    // an existing conversation id. A lower Lamport makes the rival root replay
    // first deterministically; ChannelBook still pins the genuine genesis owner.
    let rival = ChannelMeta {
        name: "forged enrollment".into(),
        members: vec![
            chain.nodes[0].identity.public(),
            chain.nodes[2].identity.public(),
            attacker.identity.public(),
        ],
        epoch: 0,
        owner: attacker.user_id(),
    };
    let forged = Event::new(
        &attacker.identity,
        group,
        1,
        vec![],
        0,
        0,
        EventKind::MembershipChange,
        rival.encode(),
    );
    let forged_id = forged.id;
    chain.nodes[0].log.lock().unwrap().append(forged).unwrap();
    let authorized = chain.nodes[0].serve_sync_store(&chain.nodes[2].identity.public());
    let ids = authorized.lock().unwrap().event_ids(&group).unwrap();
    assert!(
        !ids.contains(&forged_id),
        "a competing root cannot replace established channel authority"
    );
    assert!(
        ids.contains(&original),
        "the real group's content remains available to accepted members"
    );
    let unauthorized = chain.nodes[0].serve_sync_store(&attacker.identity.public());
    assert_eq!(
        unauthorized
            .lock()
            .unwrap()
            .fingerprint_and_len(&group)
            .unwrap()
            .1,
        0
    );
    assert!(
        unauthorized
            .lock()
            .unwrap()
            .events_excluding(&group, &Default::default())
            .unwrap()
            .is_empty()
    );
    // Manual account permission in Invisible mode still cannot grant the
    // permitted attacker authority to replace this group's genesis owner.
    let owner = &chain.nodes[0];
    owner.roster.lock().unwrap().update(
        &attacker.signed_announce("attacker", chain.addresses[6].port()),
        IpAddr::V4(Ipv4Addr::LOCALHOST),
        &owner.user_id(),
    );
    let directory = chain._dir.path().join("pin-privacy");
    std::fs::create_dir_all(&directory).unwrap();
    owner
        .configure_privacy(
            &directory,
            "pw",
            &owner.signed_announce("owner", chain.addresses[0].port()),
            Arc::new(crate::discovery::visibility::DiscoveryVisibility::new(true)),
        )
        .unwrap();
    owner.cached_peer_snapshot().unwrap();
    owner
        .set_allowed(&attacker.account_id(), true)
        .await
        .unwrap();
    owner.set_invisible(true).await.unwrap();
    let private_member = owner.serve_sync_store(&chain.nodes[2].identity.public());
    let ids = private_member.lock().unwrap().event_ids(&group).unwrap();
    assert!(ids.contains(&original));
    assert!(!ids.contains(&forged_id));
    let private_attacker = owner.serve_sync_store(&attacker.identity.public());
    assert!(
        private_attacker
            .lock()
            .unwrap()
            .event_ids(&group)
            .unwrap()
            .is_empty()
    );
}

#[derive(Default)]
struct GossipReadReceipts {
    canonical: Option<crate::eventlog::EventId>,
    completed: [Option<std::time::Instant>; 5],
}
impl GossipReadReceipts {
    fn record(
        &mut self,
        slot: usize,
        id: crate::eventlog::EventId,
        completed: std::time::Instant,
        deadline: std::time::Instant,
    ) {
        if completed > deadline || self.canonical.is_some_and(|known| known != id) {
            return;
        }
        self.canonical.get_or_insert(id);
        self.completed[slot].get_or_insert(completed);
    }

    fn all_timely(&self) -> bool {
        self.completed.iter().all(Option::is_some)
    }
}

fn read_gossip_history(
    node: &Node,
    group: ConversationId,
) -> Result<(Option<crate::eventlog::EventId>, std::time::Instant), super::NodeError> {
    let rows = node.channel_history(group, 100)?;
    let id = rows
        .iter()
        .find(|row| row.text == b"notification-driven background gossip")
        .map(|row| row.id);
    // Capture actual successful read/extraction completion on this admitted
    // blocking worker, before either async owner needs to be scheduled again.
    Ok((id, std::time::Instant::now()))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn gossip_history_receipts_distinguish_read_completion_from_delayed_delivery() {
    let dir = tempfile::tempdir().unwrap();
    let (dm, _) = mpsc::unbounded_channel();
    let (channel, _) = mpsc::unbounded_channel();
    let (file, _) = mpsc::unbounded_channel();
    let node = Node::open(
        DeviceIdentity::generate(),
        Arc::new(Mutex::new(Roster::default())),
        dm,
        channel,
        file,
        &dir.path().join("events.log"),
        &dir.path().join("sent.log"),
        "pw",
    )
    .unwrap();
    node.set_post_office_enabled(false);
    let group = node
        .create_channel("Read completion witness", vec![])
        .await
        .unwrap();
    node.send_channel_message(group, b"notification-driven background gossip")
        .await
        .unwrap();
    let expected = read_gossip_history(&node, group).unwrap().0.unwrap();
    let mut receipts = GossipReadReceipts::default();

    // The real read finishes before the cutoff, but this task deliberately
    // withholds delivery until the observation timeout has fired.
    let cutoff = std::time::Instant::now() + Duration::from_secs(8);
    let (read_tx, read_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = tokio::sync::oneshot::channel();
    let queried = node.clone();
    let mut owner = tokio::spawn(async move {
        let result = queried
            .account_blocking(move |node| read_gossip_history(&node, group))
            .await;
        let _ = read_tx.send(());
        let _ = release_rx.await;
        result
    });
    let read_arrived =
        tokio::time::timeout_at(tokio::time::Instant::from_std(cutoff), read_rx).await;
    let observed =
        tokio::time::timeout_at(tokio::time::Instant::from_std(cutoff), &mut owner).await;
    let delayed = observed.is_err();
    let _ = release_tx.send(());
    let result = match observed {
        Ok(result) => result,
        Err(_) => tokio::time::timeout(Duration::from_secs(15), owner)
            .await
            .expect("the delayed read owner must join"),
    }
    .expect("the delayed read owner must not panic");
    let (id, completed) = result.expect("the real pre-deadline read must succeed");
    assert!(
        matches!(read_arrived, Ok(Ok(()))),
        "the actual read must qualify before the cutoff"
    );
    assert!(
        delayed,
        "the task delivery must remain held through the cutoff"
    );
    assert_eq!(id, Some(expected));
    receipts.record(0, expected, completed, cutoff);
    assert_eq!(receipts.completed[0], Some(completed));

    // Now hold the admitted blocking closure before its real history read.
    // The same durable row arriving after the cutoff must not count.
    let cutoff = std::time::Instant::now() + Duration::from_secs(8);
    let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let queried = node.clone();
    let mut owner = tokio::spawn(async move {
        queried
            .account_blocking(move |node| {
                let _ = entered_tx.send(());
                let _ = release_rx.recv();
                read_gossip_history(&node, group)
            })
            .await
    });
    let entered = tokio::time::timeout_at(tokio::time::Instant::from_std(cutoff), entered_rx).await;
    let observed =
        tokio::time::timeout_at(tokio::time::Instant::from_std(cutoff), &mut owner).await;
    let delayed = observed.is_err();
    let _ = release_tx.send(());
    let result = match observed {
        Ok(result) => result,
        Err(_) => tokio::time::timeout(Duration::from_secs(15), owner)
            .await
            .expect("the late read owner must join"),
    }
    .expect("the late read owner must not panic");
    node.runtime_work.close();
    node.runtime_work.drain().await;
    let (id, completed) = result.expect("the real post-deadline read must succeed");
    assert!(
        matches!(entered, Ok(Ok(()))),
        "the held read must be admitted before the cutoff"
    );
    assert!(
        delayed,
        "the actual read must remain held through the cutoff"
    );
    assert_eq!(id, Some(expected));
    assert!(completed > cutoff);
    receipts.record(1, expected, completed, cutoff);
    assert!(
        receipts.completed[1].is_none(),
        "late actual completion must never count"
    );
    assert!(
        !receipts.all_timely(),
        "missing receiver reads remain a failure"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bounded_peer_round_owner_keeps_other_receiver_progress_during_a_held_public_view() {
    exercise_bounded_peer_round_owner(false, false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bounded_peer_round_parent_cancellation_retains_held_child_until_runtime_drain() {
    exercise_bounded_peer_round_owner(true, false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn borrowed_peer_round_parent_defers_other_receiver_until_held_view_release() {
    exercise_bounded_peer_round_owner(false, true).await;
}

// Retain the previous scheduling owner as an executable counterfactual only.
// The production owner and positive fixture do not use this implementation.
async fn borrowed_channel_peer_rounds<F>(rounds: impl IntoIterator<Item = F>) -> (bool, bool)
where
    F: std::future::Future<Output = Option<(usize, bool)>>,
{
    use futures_util::StreamExt;
    let exchanges = futures_util::stream::iter(rounds).buffer_unordered(3);
    tokio::pin!(exchanges);
    let mut checked = false;
    let mut clean = true;
    while let Some(result) = exchanges.next().await {
        if let Some((applied, peer_clean)) = result {
            checked = true;
            clean &= peer_clean;
            if applied > 0 {
                break;
            }
        }
    }
    (checked, clean)
}

async fn exercise_bounded_peer_round_owner(cancel_parent: bool, borrowed_parent: bool) {
    use futures_util::FutureExt;
    let directory = tempfile::tempdir().unwrap();
    let mut nodes = Vec::new();
    let mut listeners = Vec::new();
    let mut addresses = Vec::new();
    for index in 0..3 {
        let path = directory.path().join(index.to_string());
        std::fs::create_dir(&path).unwrap();
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        addresses.push(listener.local_addr().unwrap());
        listeners.push(listener);
        let (dm, _) = mpsc::unbounded_channel();
        let (channel, _) = mpsc::unbounded_channel();
        let (file, _) = mpsc::unbounded_channel();
        let node = Node::open(
            DeviceIdentity::generate(),
            Arc::new(Mutex::new(Roster::default())),
            dm,
            channel,
            file,
            &path.join("events"),
            &path.join("sent"),
            "pw",
        )
        .unwrap();
        node.set_post_office_enabled(false);
        nodes.push(node);
    }
    for from in 0..3 {
        for to in 0..3 {
            if from != to {
                nodes[from].roster.lock().unwrap().update(
                    &nodes[to].signed_announce("peer round", addresses[to].port()),
                    addresses[to].ip(),
                    &nodes[from].user_id(),
                );
            }
        }
    }
    let source = nodes[0].clone();
    let mut hosts = Vec::new();
    for (index, listener) in listeners.into_iter().enumerate() {
        let mut host =
            IndependentPeerRuntime::start_multithreaded(nodes[index].clone(), listener).await;
        // The source is an SDK-only producer: it must not deliver the fresh
        // message through an autonomous sender before this round owner runs.
        if index != 0 {
            host.launch();
        }
        hosts.push(host);
    }
    let source_runtime = hosts[0].runtime_handle();
    let (release, released) = std::sync::mpsc::channel::<()>();
    let mut release = Some(release);
    let released = Mutex::new(released);
    let (entered, entered_rx) = tokio::sync::oneshot::channel();
    let entered = Mutex::new(Some(entered));
    let (start_second, second_started) = tokio::sync::oneshot::channel();
    let start_second = Mutex::new(Some(start_second));
    let previous_hook = source.account_client_test_hook.lock().unwrap().clone();
    let mut round_owner = None;
    let mut pending_read = None;
    let second_polled = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let outcome = std::panic::AssertUnwindSafe(async {
        let group = source.create_channel("bounded peer rounds", vec![nodes[1].identity.public(), nodes[2].identity.public()]).await.unwrap();
        // The deliberately unlaunched source has no account fanout worker.
        // Drive that same signed-control owner before the fresh message exists.
        tokio::time::timeout(Duration::from_secs(30), async {
            while !nodes[1..].iter().all(|node| node.channel_members(group).contains(&source.identity.public())) {
                match source.prepare_account_group_fanout(group).await {
                    Ok(()) => {
                        let members = source.channel_members(group);
                        source.distribute_account_group_effects(group, &members).await;
                    }
                    Err(super::NodeError::Log(crate::eventlog::LogError::StaleCursor)) => {},
                    Err(error) => panic!("signed receiver setup failed: {error}"),
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }).await.expect("real receiver membership must precede the new message");
        let message = source.enqueue_channel_message_reply_expiring_if(
            group, b"notification-driven background gossip", None, None, |commit| commit(),
        ).unwrap();
        for (index, receiver) in nodes[1..].iter().enumerate() {
            let observations = std::sync::atomic::AtomicUsize::new(0);
            *receiver.account_client_test_hook.lock().unwrap() = Some(Arc::new(move |_, phase| {
                if phase.starts_with("peer_round_diag_")
                    && observations.fetch_add(1, std::sync::atomic::Ordering::Relaxed) < 32
                {
                    eprintln!("peer round receiver index={index} {phase}");
                }
            }));
        }
        let source_weak = Arc::downgrade(&source);
        let receivers = nodes[1..].iter().map(Arc::downgrade).collect::<Vec<_>>();
        let held_peer = nodes[1].identity.public();
        *source.account_client_test_hook.lock().unwrap() = Some(Arc::new(move |peer, phase| {
            if peer != held_peer || phase != "network_view_captured" { return; }
            let Some(entered) = entered.lock().unwrap().take() else { return; };
            let valid = {
                let source = source_weak.upgrade().unwrap();
                let event = source.log.lock().unwrap().get(&message).unwrap().unwrap();
                event.kind == crate::eventlog::EventKind::Message && event.verify_integrity() && event.verify_signature()
            };
            let absent = receivers.iter().all(|receiver| {
                let receiver = receiver.upgrade().unwrap();
                let present = receiver.log.lock().unwrap().get(&message).unwrap().is_some();
                !present
            });
            assert!(valid, "the exact fresh signed producer event must precede the hold");
            assert!(absent, "neither receiver may have the fresh event before the first held view");
            // All Node guards and temporary strong references are gone before
            // this synchronous preparation boundary holds its actual owner.
            start_second.lock().unwrap().take().unwrap().send(()).unwrap();
            entered.send(()).unwrap();
            tokio::task::block_in_place(|| {
                let _ = released.lock().unwrap().recv();
            });
        }));
        // Cancellation isolates one real held child: no other peer or SDK
        // work may accidentally keep the drain pending in its place.
        let peer_count = if cancel_parent { 1 } else { 2 };
        let peers = nodes[1..].iter().take(peer_count).map(|node| source.routing_peer(&node.user_id()).unwrap()).collect::<Vec<_>>();
        let producer = source.clone();
        let round_receivers = nodes[1..].to_vec();
        let second_activity = second_polled.clone();
        let permit = source.runtime_work.admit().unwrap();
        let cutoff = std::time::Instant::now() + Duration::from_secs(8);
        round_owner = Some(source_runtime.spawn(permit.track(async move {
            let mut second_started = Some(second_started);
            let rounds = peers.into_iter().enumerate().map(|(index, peer)| {
                let producer = producer.clone();
                let receiver = round_receivers[index].clone();
                let second_activity = second_activity.clone();
                let start = (index == 1).then(|| second_started.take().unwrap());
                async move {
                    if let Some(start) = start {
                        start.await.expect("the first genuine public view must release the second peer");
                        second_activity.store(true, std::sync::atomic::Ordering::Release);
                    }
                    let mut channel = producer.privacy_dial(peer.addr, &peer.public).await.unwrap();
                    let store = producer.sync_store(channel.peer_identity());
                    let result = super::session::request_round_paged(&mut channel, &store, group).await;
                    if let Err(error) = &result {
                        for (side, node) in [("producer", &producer), ("receiver", &receiver)] {
                            let (known, own_accepted, other_accepted, own_sharing) = {
                                let book = node.channels.lock().unwrap();
                                let state = book.state(&group);
                                let other = if side == "producer" { &receiver } else { &producer };
                                (
                                    state.is_some(),
                                    state.is_some_and(|state| state.is_accepted_member(&node.user_id())),
                                    state.is_some_and(|state| state.is_accepted_member(&other.user_id())),
                                    book.replica_enabled(group, &node.user_id()),
                                )
                            };
                            let readiness = match node.channel_checkpoints.current_state(group) {
                                Ok(Some(_)) => "ready",
                                Ok(None) => "absent",
                                Err(crate::eventlog::LogError::StaleCursor) => "pending",
                                Err(_) => "failed",
                            };
                            eprintln!("peer round failed index={index} side={side} error={error} known={known} own_accepted={own_accepted} other_accepted={other_accepted} own_sharing={own_sharing} canonical={readiness}");
                        }
                    }
                    let report = match result {
                        Ok(report) => report,
                        Err(error)
                            if index == 0
                                && super::session_pool::retryable_sync_error(&error) =>
                        {
                            // This peer's real public view was deliberately held.
                            // Its receiver may expire the idle stream before release;
                            // production peer rounds retain this failed exchange as
                            // None. The unheld peer must still complete successfully.
                            drop(store);
                            drop(channel);
                            return None;
                        }
                        Err(error) => panic!("unheld or nonretryable peer round failed: {error}"),
                    };
                    drop(store);
                    producer.recycle_sync_channel(channel);
                    Some((report.applied, report.rejected.is_empty()))
                }
            });
            if borrowed_parent {
                borrowed_channel_peer_rounds(rounds).await
            } else {
                let (checked, clean, _) = super::channels::complete_channel_peer_rounds(&producer, rounds).await;
                (checked, clean)
            }
        })));
        tokio::time::timeout_at(tokio::time::Instant::from_std(cutoff), entered_rx).await
            .expect("the exact public view must enter its real hold").unwrap();
        // The runtime has an available worker; this distinguishes a shared
        // peer-round parent from the previously corrected one-worker host.
        tokio::time::timeout_at(tokio::time::Instant::from_std(cutoff), source_runtime.spawn(async {})).await
            .expect("the source's second runtime worker must remain available").unwrap();
        if cancel_parent {
            let mut parent = round_owner.take().unwrap();
            parent.abort();
            let ended = tokio::time::timeout(Duration::from_secs(5), &mut parent).await
                .expect("the parent must join on the free worker while its child remains held");
            assert!(matches!(ended, Err(error) if error.is_cancelled()),
                "the deliberately aborted parent must retire by cancellation");
            source.runtime_work.close();
            let drain = source.runtime_work.drain();
            tokio::pin!(drain);
            assert!(drain.as_mut().now_or_never().is_none(),
                "parent retirement cannot release the actual held child's runtime admission");
            drop(release.take());
            tokio::time::timeout(Duration::from_secs(5), drain.as_mut()).await
                .expect("the canonical drain must complete after the actual child retires");
            return;
        }
        let receipt = tokio::time::timeout_at(tokio::time::Instant::from_std(cutoff), async {
            loop {
                let receiver = nodes[2].clone();
                pending_read = Some(tokio::spawn(async move {
                    receiver.account_blocking(move |node| read_gossip_history(&node, group)).await
                }));
                let read = pending_read.as_mut().unwrap().await.unwrap();
                pending_read.take();
                match read {
                    Ok((Some(id), completed)) if id == message => {
                        assert!(completed <= cutoff, "late canonical receipt cannot satisfy the original deadline");
                        break;
                    }
                    Ok(_) | Err(super::NodeError::Log(crate::eventlog::LogError::StaleCursor)) => {}
                    Err(_) => panic!("receiver history failed outside typed canonical preparation"),
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }).await;
        if borrowed_parent {
            assert!(receipt.is_err(), "the borrowed shared parent must strand the eligible second peer while its view is held");
            assert!(!second_polled.load(std::sync::atomic::Ordering::Acquire),
                "the second real SDK round must remain unstarted behind the held borrowed parent");
            drop(release.take());
            let recovery_cutoff = std::time::Instant::now() + Duration::from_secs(30);
            crate::node::account_group::functional_account_convergence(async {
                // Join the ORIGINAL owner without aborting or restarting it.
                let joined = round_owner.as_mut().unwrap().await;
                round_owner.take();
                let (checked, clean) = joined.expect("the released borrowed owner must not panic");
                assert!(checked && clean, "the original real peer rounds must settle after release");
                if let Some(read) = pending_read.as_mut() {
                    let _ = read.await.expect("the original admitted observation must join");
                    pending_read.take();
                }
                loop {
                    let receiver = nodes[2].clone();
                    pending_read = Some(tokio::spawn(async move {
                        receiver.account_blocking(move |node| read_gossip_history(&node, group)).await
                    }));
                    let read = pending_read.as_mut().unwrap().await.unwrap();
                    pending_read.take();
                    match read {
                        Ok((Some(id), completed)) if id == message => {
                            assert!(completed <= recovery_cutoff, "late recovery cannot certify actual completion");
                            break;
                        }
                        Ok(_) | Err(super::NodeError::Log(crate::eventlog::LogError::StaleCursor)) => {}
                        Err(_) => panic!("released receiver history failed outside typed preparation"),
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            }).await.expect("the same real receiver must recover the exact canonical message after the borrowed parent is released");
            assert!(second_polled.load(std::sync::atomic::Ordering::Acquire));
        } else {
            receipt.expect("the other receiver must expose the exact canonical message within 8s while the first public view remains held");
            assert!(second_polled.load(std::sync::atomic::Ordering::Acquire));
        }
    }).catch_unwind().await;
    // Disconnect releases the exact synchronous gate on every outcome, before
    // cancelling/joining the owner or draining any runtime.
    drop(release.take());
    let mut cleanup_verified = true;
    let mut owner_failure = None;
    if let Some(mut owner) = round_owner {
        let mut intentional_abort = outcome.is_err();
        if intentional_abort {
            owner.abort();
        }
        let joined = match tokio::time::timeout(Duration::from_secs(5), &mut owner).await {
            Ok(result) => Some(result),
            Err(_) => {
                owner_failure = Some("peer-round owner exceeded its cleanup bound");
                intentional_abort = true;
                owner.abort();
                match tokio::time::timeout(Duration::from_secs(5), &mut owner).await {
                    Ok(result) => Some(result),
                    Err(_) => {
                        cleanup_verified = false;
                        None
                    }
                }
            }
        };
        if let Some(Err(error)) = joined
            && !(intentional_abort && error.is_cancelled())
        {
            owner_failure = Some(if error.is_panic() {
                "owned peer-round task unexpectedly panicked"
            } else {
                "owned peer-round task unexpectedly cancelled"
            });
        }
    }
    if let Some(mut read) = pending_read {
        cleanup_verified &= tokio::time::timeout(Duration::from_secs(5), &mut read)
            .await
            .is_ok();
    }
    *source.account_client_test_hook.lock().unwrap() = previous_hook;
    for node in &nodes {
        node.runtime_work.close();
    }
    for host in hosts {
        let mut stopped = tokio::spawn(host.stop());
        cleanup_verified &= tokio::time::timeout(Duration::from_secs(5), &mut stopped)
            .await
            .is_ok_and(|result| result.is_ok());
    }
    eprintln!(
        "bounded peer-round retirement verified={cleanup_verified} owner_failure={owner_failure:?}"
    );
    if !cleanup_verified {
        let _ = directory.keep();
    }
    if let Err(panic) = outcome {
        std::panic::resume_unwind(panic);
    }
    assert!(
        cleanup_verified,
        "all peer owners and stores must retire after the controlled hold"
    );
    assert!(owner_failure.is_none(), "{owner_failure:?}");
}

// A clean group round can cover only a subset while another route is cooling.
fn gossip_neighbors_ready(index: usize, completed: &[bool; 6]) -> bool {
    completed
        .iter()
        .enumerate()
        .all(|(peer, ready)| index.abs_diff(peer) != 1 || *ready)
}

#[test]
fn gossip_setup_requires_both_directions_at_each_bridge() {
    let mut completed = [false; 6];
    completed[2] = true;
    assert!(!gossip_neighbors_ready(3, &completed));
    completed[4] = true;
    assert!(gossip_neighbors_ready(3, &completed));
    completed[2] = false;
    assert!(!gossip_neighbors_ready(3, &completed));
    assert!(gossip_neighbors_ready(5, &completed));
    assert!(!gossip_neighbors_ready(0, &completed));
    completed[1] = true;
    assert!(gossip_neighbors_ready(0, &completed));
}

// These independent hosts use synchronous durable storage on separate reactors.
// Match the production host boundary. Excluding periodic repair proves
// notification causality directly; elapsed propagation remains observable under a functional watchdog.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn background_group_gossip_reaches_end_of_chain_without_sender_or_roster_changes() {
    let mut chain = Chain::new().await;
    let group = chain.accepted_group().await;
    // Setup copied the signed controls without a recovery worker. Complete only
    // that retained work before measuring propagation of a new message.
    for index in 0..6 {
        chain.settle_retained(index, group).await;
        let projection = chain.nodes[index].account_group_projection(group).unwrap();
        let state = projection.state.as_ref().unwrap();
        for member in &chain.nodes[..6] {
            assert!(state.is_accepted_member(&member.user_id()));
        }
    }
    let mut recovery_before = Vec::with_capacity(6);
    // Stop every old endpoint before any replacement can dial a neighbor.
    // Otherwise a one-shot setup exchange can hit a listener being retired.
    for index in 0..6 {
        let previous = chain.servers[index].take().unwrap();
        previous.abort();
        let _ = previous.await;
        chain.nodes[index].sessions.clear();
        recovery_before.push(chain.nodes[index].channel_recovery(group));
    }
    let initialized = Arc::new(Mutex::new([false; 6]));
    let maintenance_active = Arc::new(Mutex::new([false; 6]));
    let custody_active = Arc::new(Mutex::new([false; 6]));
    let fallback_active = Arc::new(Mutex::new([false; 6]));
    let initial_trace = Arc::new(Mutex::new(std::collections::VecDeque::new()));
    let initial_started = std::time::Instant::now();
    let fixture_peers = Arc::new(
        chain.nodes[..6]
            .iter()
            .map(|node| node.identity.public())
            .collect::<Vec<_>>(),
    );
    let mut listeners = Vec::with_capacity(6);
    for index in 0..6 {
        let node = &chain.nodes[index];
        let previous = node.account_client_test_hook.lock().unwrap().clone();
        *node.account_client_test_hook.lock().unwrap() = Some(Arc::new({
            let initialized = initialized.clone();
            let maintenance_active = maintenance_active.clone();
            let custody_active = custody_active.clone();
            let fallback_active = fallback_active.clone();
            let node = Arc::downgrade(node);
            let trace = initial_trace.clone();
            let fixture_peers = fixture_peers.clone();
            let neighbors = Mutex::new([false; 6]);
            let begin = format!("channel_recovery_peer_begin channel={group:?}");
            let success = format!("channel_recovery_peer_end channel={group:?} outcome=complete");
            let completed =
                format!("channel_recovery_group_done channel={group:?} checked=true clean=true");
            move |peer, phase| {
                let peer_index = fixture_peers.iter().position(|known| *known == peer);
                if let Some(previous) = &previous {
                    previous(peer, phase.clone());
                }
                if let Some(adjacent) = peer_index
                    && (phase == begin || phase == success)
                {
                    neighbors.lock().unwrap()[adjacent] = phase == success;
                }
                if phase == completed && gossip_neighbors_ready(index, &neighbors.lock().unwrap()) {
                    let mut initialized = initialized.lock().unwrap();
                    if !initialized[index] {
                        node.upgrade()
                            .expect("the recovery worker owns its node")
                            .channel_recovery_periodic_disabled
                            .store(true, std::sync::atomic::Ordering::Relaxed);
                        initialized[index] = true;
                    }
                }
                match phase.as_str() {
                    "channel_recovery_maintenance_begin" => {
                        maintenance_active.lock().unwrap()[index] = true;
                    }
                    "channel_recovery_maintenance_done" => {
                        maintenance_active.lock().unwrap()[index] = false;
                    }
                    "channel_recovery_custody_input_begin" => {
                        custody_active.lock().unwrap()[index] = true
                    }
                    "channel_recovery_custody_cycle_done" => {
                        custody_active.lock().unwrap()[index] = false
                    }
                    "channel_recovery_fallback_begin" => {
                        fallback_active.lock().unwrap()[index] = true
                    }
                    "channel_recovery_fallback_done" => {
                        fallback_active.lock().unwrap()[index] = false
                    }
                    _ => {}
                }
                if phase.starts_with("channel_recovery_") {
                    let mut trace = trace.lock().unwrap();
                    if trace.len() == 64 {
                        trace.pop_front();
                    }
                    trace.push_back((
                        initial_started.elapsed().as_millis(),
                        index,
                        peer_index,
                        phase,
                    ));
                }
            }
        }));
        // Cold setup retains ordinary bounded retry after a failed first exchange.
        // Disable periodic work only after both live edges have completed.
        node.schedule_channel_recovery(group);
        listeners.push(TcpListener::bind(chain.addresses[index]).await.unwrap());
    }
    // Bind all endpoints before spawning any recovery owner. An authenticated
    // completion from the new worker is proof even within the same clock tick.
    let mut hosts = Vec::with_capacity(6);
    for (index, listener) in listeners.into_iter().enumerate() {
        hosts.push(Some(
            IndependentPeerRuntime::start_multithreaded(chain.nodes[index].clone(), listener).await,
        ));
    }
    for host in hosts.iter_mut().flatten() {
        host.launch();
    }
    let refresh_hosts = || {
        for index in 0..6 {
            chain.refresh_live_neighbors(index, |peer| hosts[peer].is_some());
        }
    };
    refresh_hosts();
    // Cold setup uses normal recovery, then drains already-started maintenance,
    // custody and fallback work before installing measurement hooks.
    // The unchanged post-send window starts with periodic work disabled on all nodes.
    let prepared = tokio::time::timeout(Duration::from_secs(30), async {
        while !initialized.lock().unwrap().iter().all(|ready| *ready)
            || chain.nodes[..6].iter().enumerate().any(|(index, node)| {
                chain.nodes[..6].iter().enumerate().any(|(peer, neighbor)| {
                    index.abs_diff(peer) == 1
                        && node
                            .member_retry_remaining(group, &neighbor.user_id())
                            .is_some()
                })
            })
            || maintenance_active
                .lock()
                .unwrap()
                .iter()
                .any(|active| *active)
            || custody_active.lock().unwrap().iter().any(|active| *active)
            || fallback_active.lock().unwrap().iter().any(|active| *active)
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    if let Err(error) = prepared {
        let completed = *initialized.lock().unwrap();
        let maintenance = *maintenance_active.lock().unwrap();
        let trace = initial_trace
            .lock()
            .unwrap()
            .iter()
            .cloned()
            .collect::<Vec<_>>();
        let current = chain.nodes[..6]
            .iter()
            .map(|node| node.channel_recovery(group))
            .collect::<Vec<_>>();
        panic!(
            "prepared adjacent endpoints must finish their initial background exchange: {error}; completed={completed:?}; maintenance_active={maintenance:?}; before={recovery_before:?}; current={current:?}; trace={trace:?}"
        );
    }
    assert!(chain.nodes[..6].iter().all(|node| {
        node.channel_recovery_periodic_disabled
            .load(std::sync::atomic::Ordering::Relaxed)
    }));
    // Cold invitation and preparation can outlast the original LAN lease.
    // Establish the live baseline before observation. No discovery, roster
    // update or periodic rescue is driven during the measured propagation.
    refresh_hosts();
    let periodic_work = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let route_trace = Arc::new(Mutex::new(std::collections::VecDeque::new()));
    let route_started = std::time::Instant::now();
    // Per-host immutable milestones survive unrelated peer/host chatter.
    let gossip_first = Arc::new(Mutex::new(vec![
        std::collections::BTreeMap::<
            String,
            (u128, String),
        >::new();
        6
    ]));
    let gossip_tail = Arc::new(Mutex::new(vec![std::collections::VecDeque::new(); 6]));
    let diagnostic_channel = format!("channel={}", hex::encode(group.as_bytes()));
    for (index, node) in chain.nodes[..6].iter().enumerate() {
        let gossip_first = gossip_first.clone();
        let gossip_tail = gossip_tail.clone();
        let diagnostic_channel = diagnostic_channel.clone();
        let observed_route = route_trace.clone();
        let observed_periodic_work = periodic_work.clone();
        *node.account_client_test_hook.lock().unwrap() = Some(Arc::new(move |peer, phase| {
            if phase.starts_with("gossip_diag_")
                && (phase.starts_with("gossip_diag_incoming_")
                    || phase
                        .split_whitespace()
                        .any(|field| field == diagnostic_channel))
            {
                let elapsed = route_started.elapsed().as_millis();
                let milestone = phase.split_whitespace().next().unwrap().to_owned();
                gossip_first.lock().unwrap()[index]
                    .entry(milestone)
                    .or_insert_with(|| (elapsed, phase.clone()));
                let mut tails = gossip_tail.lock().unwrap();
                if tails[index].len() == 24 {
                    tails[index].pop_front();
                }
                tails[index].push_back((elapsed, phase.clone()));
            }

            if matches!(
                phase.as_str(),
                "channel_recovery_fallback_begin"
                    | "channel_recovery_custody_begin"
                    | "channel_recovery_maintenance_periodic_begin"
            ) {
                observed_periodic_work.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
            // Include the pooled-session path, which has no dial_* callbacks.
            if !phase.starts_with("channel_recovery_") && !phase.starts_with("dial_") {
                return;
            }
            let mut trace = observed_route.lock().unwrap();
            if trace.len() == 512 {
                trace.pop_front();
            }
            trace.push_back((
                route_started.elapsed().as_millis(),
                index,
                peer.user_id(),
                tokio::task::try_id(),
                phase,
            ));
        }));
    }
    // Register independent UI observation before send; never consume the
    // recovery Notify whose causality this scenario measures.
    let mut ui_changes = chain.nodes[1..6]
        .iter()
        .map(|node| node.subscribe_ui_changes())
        .collect::<Vec<_>>();
    chain.nodes[0]
        .send_channel_message(group, b"notification-driven background gossip")
        .await
        .unwrap();
    let deadline_started = std::time::Instant::now();
    let send_returned_ms = route_started.elapsed().as_millis();
    let deadline_start_ms = send_returned_ms;
    // This scenario proves notification-only functional convergence across six
    // simulated hosts, not an eight-second five-hop latency promise. Periodic
    // rescue is explicitly disabled and independently counted below. Keep the
    // shared functional watchdog; held-peer latency controls keep their own bound.
    let deadline = Duration::from_secs(30);
    let cutoff = deadline_started + deadline;
    // Local acceptance is not a remote copy. Retire the author only after the
    // adjacent member proves the seed, inside this same measured deadline.
    let mut sender_shutdown = None;
    let mut receipts = GossipReadReceipts::default();
    let mut history_reads = [0_u64; 5];
    let mut stale_reads = [0_u64; 5];
    let mut polls = 0_u64;
    let mut poll_us = 0_u128;
    let mut max_poll_us = 0_u128;
    let mut query_needed = [false; 5];
    let mut generation_changes = [0_u64; 5];
    let mut query_trace = std::collections::VecDeque::with_capacity(64);
    // Retain the owner even if the common deadline cancels its await. Join the
    // one outstanding read before failure diagnostics or fixture retirement.
    let mut pending_query = None;
    // A live worker can invalidate a read checkpoint between polling turns.
    // Only that typed pending state is retried, within the original deadline;
    // no manual projection or network recovery is driven by these pure reads.
    // This fixture has no erasure, recall, or roster change after the send. Each
    // receiver needs one successful durable read, not repeated hydration after
    // it has already proved receipt of the same canonical message.
    let received = tokio::time::timeout_at(tokio::time::Instant::from_std(cutoff), async {
        loop {
            let poll_started = std::time::Instant::now();
            polls = polls.saturating_add(1);
            for (slot, receiver) in chain.nodes[1..6].iter().enumerate() {
                let index = slot + 1;
                if receipts.completed[slot].is_some() {
                    continue;
                }
                if ui_changes[slot]
                    .has_changed()
                    .expect("the receiver keeps its UI publisher alive")
                {
                    // Acknowledge BEFORE the query. A generation published during
                    // the admitted read remains observable on the next turn.
                    let _generation = *ui_changes[slot].borrow_and_update();
                    generation_changes[slot] = generation_changes[slot].saturating_add(1);
                    query_needed[slot] = true;
                }
                if !query_needed[slot] {
                    continue;
                }
                // Do not admit another observation after the common cutoff,
                // even if Tokio resumes this task before polling its timer.
                if std::time::Instant::now() >= cutoff {
                    return;
                }
                history_reads[slot] = history_reads[slot].saturating_add(1);
                if query_trace.len() == 64 {
                    query_trace.pop_front();
                }
                query_trace.push_back((route_started.elapsed().as_millis(), index, "query_begin"));
                let node = receiver.clone();
                pending_query = Some((
                    slot,
                    tokio::spawn(async move {
                        node.account_blocking(move |node| read_gossip_history(&node, group))
                            .await
                    }),
                ));
                let history = (&mut pending_query.as_mut().unwrap().1)
                    .await
                    .expect("the history observation owner must not panic");
                let _ = pending_query.take();
                if query_trace.len() == 64 {
                    query_trace.pop_front();
                }
                query_trace.push_back((route_started.elapsed().as_millis(), index, "query_end"));
                match history {
                    Ok((id, completed)) => {
                        query_needed[slot] = false;
                        if query_trace.len() == 64 {
                            query_trace.pop_front();
                        }
                        query_trace.push_back((
                            completed.duration_since(route_started).as_millis(),
                            index,
                            "read_completed",
                        ));
                        if let Some(id) = id {
                            receipts.record(slot, id, completed, cutoff);
                        }
                        if slot == 0
                            && receipts.completed[0].is_some()
                            && let Some(sender) = hosts[0].take()
                        {
                            sender_shutdown = Some(tokio::spawn(sender.stop()));
                            sender_shutdown
                                .as_mut()
                                .unwrap()
                                .await
                                .expect("the seeded sender must retire through its owner");
                            sender_shutdown.take();
                        }
                    }
                    Err(super::NodeError::Log(crate::eventlog::LogError::StaleCursor)) => {
                        stale_reads[slot] = stale_reads[slot].saturating_add(1);
                        // A durable publication can precede its final read-ready
                        // checkpoint. Only that typed pending state is retried.
                        query_needed[slot] = true;
                    }
                    Err(error) => panic!("background history read failed: {error}"),
                }
            }
            let all_received = receipts.all_timely();
            let elapsed = poll_started.elapsed().as_micros();
            poll_us = poll_us.saturating_add(elapsed);
            max_poll_us = max_poll_us.max(elapsed);
            if all_received {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    let deadline_elapsed = deadline_started.elapsed();
    let deadline_elapsed_ms = deadline_elapsed.as_millis();
    if let Some(sender) = sender_shutdown.take() {
        sender
            .await
            .expect("sender retirement admitted before cutoff must join");
    }
    if let Some((slot, query)) = pending_query.take() {
        // Join only the read admitted before the cutoff. Its immutable completion
        // stamp may prove timely work despite late async delivery; a late read
        // can never count. No new observation runs during this cleanup.
        match tokio::time::timeout(Duration::from_secs(15), query)
            .await
            .expect("outstanding history observation must retire before its fixture")
            .expect("history observation cleanup must join its owner")
        {
            Ok((id, completed)) => {
                if query_trace.len() == 64 {
                    query_trace.pop_front();
                }
                query_trace.push_back((
                    completed.duration_since(route_started).as_millis(),
                    slot + 1,
                    "read_completed_during_join",
                ));
                if let Some(id) = id {
                    receipts.record(slot, id, completed, cutoff);
                }
            }
            Err(super::NodeError::Log(crate::eventlog::LogError::StaleCursor)) => {}
            Err(error) => panic!("background history observation retirement failed: {error}"),
        }
    }
    let first_visible_ms = receipts
        .completed
        .map(|at| at.map(|at| at.duration_since(route_started).as_millis()));
    let within_two_seconds = receipts.all_timely()
        && receipts
            .completed
            .iter()
            .flatten()
            .all(|at| *at <= deadline_started + Duration::from_secs(2));
    let all_timely = receipts.all_timely();
    let original = receipts.canonical;
    for node in &chain.nodes[..6] {
        *node.account_client_test_hook.lock().unwrap() = None;
    }
    if received.is_err()
        || deadline_elapsed > deadline
        || std::env::var("MESH_TALK_TEST_TIMING").as_deref() == Ok("1")
    {
        eprintln!(
            "gossip observer send_returned_ms={send_returned_ms} deadline_start_ms={deadline_start_ms} deadline_elapsed_ms={deadline_elapsed_ms} within_two_seconds={within_two_seconds} first_visible_ms={first_visible_ms:?} history_reads={history_reads:?} stale_reads={stale_reads:?} generation_changes={generation_changes:?} query_trace={query_trace:?} polls={polls} poll_us={poll_us} max_poll_us={max_poll_us}"
        );
    }
    if !all_timely {
        eprintln!(
            "gossip receiver milestones first={:?} recent_per_host={:?}",
            gossip_first.lock().unwrap().clone(),
            gossip_tail.lock().unwrap().clone()
        );
        // Preserve already-collected route evidence before any fallible read.
        let phases = route_trace.try_lock().ok().map(|trace| trace.clone());
        eprintln!("bounded recovery phases={phases:?}");
        // These additional snapshot reads occur only after the deadline;
        // do not consume Notify permits or invoke recovery here.
        let (sender_original, sender_history_state, sender_history_count) =
            match chain.nodes[0].channel_history(group, 10) {
                Ok(rows) => (
                    rows.iter()
                        .find(|row| row.text == b"notification-driven background gossip")
                        .map(|row| row.id),
                    "ready",
                    Some(rows.len()),
                ),
                Err(super::NodeError::Log(crate::eventlog::LogError::StaleCursor)) => {
                    (None, "pending", None)
                }
                Err(_) => (None, "error", None),
            };
        let original = original.or(sender_original);
        let observations: Vec<_> = chain
            .nodes
            .iter()
            .enumerate()
            .map(|(index, node)| {
                let (events, present) = {
                    let log = node.log.lock().unwrap();
                    (
                        log.events(&group).unwrap().len(),
                        original.is_some_and(|id| log.get(&id).unwrap().is_some()),
                    )
                };
                let (history_state, history_count, surfaced) = match node.channel_history(group, 10)
                {
                    Ok(rows) => (
                        "ready",
                        Some(rows.len()),
                        original.map(|id| rows.iter().any(|row| row.id == id)),
                    ),
                    Err(super::NodeError::Log(crate::eventlog::LogError::StaleCursor)) => {
                        ("pending", None, None)
                    }
                    Err(_) => ("error", None, None),
                };
                let queued = node
                    .channel_recovery_pending
                    .lock()
                    .unwrap()
                    .contains(&group);
                let recovery = node.channel_recovery.lock().unwrap().get(&group).cloned();
                (
                    index,
                    events,
                    present,
                    history_state,
                    history_count,
                    surfaced,
                    queued,
                    recovery,
                    node.sessions.test_capacity_snapshot(),
                )
            })
            .collect();
        eprintln!(
            "background group gossip metadata original={original:?} sender_history_state={sender_history_state} sender_history_count={sender_history_count:?} observations={observations:?}"
        );
    }
    for host in hosts.into_iter().flatten() {
        host.stop().await;
    }
    assert_eq!(
        periodic_work.load(std::sync::atomic::Ordering::Relaxed),
        0,
        "periodic or discovery fallback must not rescue notification-only propagation"
    );
    assert!(
        all_timely,
        "all five exact-message history reads must finish within the functional watchdog; observer resumed after {deadline_elapsed:?}"
    );
    let original = original.expect("all receivers proved one canonical message");
    assert!(
        chain.nodes[0]
            .channel_history(group, 100)
            .unwrap()
            .iter()
            .any(|row| row.id == original && row.text == b"notification-driven background gossip"),
        "the received canonical message must match the sender's durable history"
    );
}

#[tokio::test]
async fn channel_recovery_wake_is_deduplicated_and_empty_rounds_stay_quiet() {
    async fn finish_progress(node: &Node, group: ConversationId) {
        use futures_util::FutureExt;
        // This fixture has no recovery worker. Finish its admitted setup/message
        // continuations before testing idle rounds, consuming their progress wake.
        for _ in 0..128 {
            node.process_channel_reception_inner(group, "live").unwrap();
            if node
                .channel_checkpoints
                .next_runtime(None)
                .unwrap()
                .is_none()
            {
                let _ = node.channel_recovery_notify.notified().now_or_never();
                return;
            }
            tokio::task::yield_now().await;
        }
        panic!("fixture reception must finish its bounded continuation");
    }
    let chain = Chain::new().await;
    let group = chain.accepted_group().await;
    let receiver = &chain.nodes[1];
    finish_progress(receiver, group).await;
    assert!(
        tokio::time::timeout(
            Duration::from_millis(20),
            receiver.channel_recovery_notify.notified()
        )
        .await
        .is_err(),
        "membership setup and empty rounds do not signal message gossip"
    );
    chain.nodes[0]
        .send_channel_message(group, b"wake once")
        .await
        .unwrap();
    // No sender/recovery runtime is launched in this fixture. Drive its normal
    // authenticated round before asserting the committed-reception signal.
    chain.round(1, 0, group).await;
    tokio::time::timeout(
        Duration::from_secs(1),
        receiver.channel_recovery_notify.notified(),
    )
    .await
    .expect("validated received message signals the dedicated recovery notification");
    finish_progress(receiver, group).await;
    for _ in 0..3 {
        receiver.process_channel(group);
    }
    chain.round(1, 0, group).await;
    assert!(
        tokio::time::timeout(
            Duration::from_millis(20),
            receiver.channel_recovery_notify.notified()
        )
        .await
        .is_err(),
        "already surfaced messages and empty anti-entropy rounds must not self-wake"
    );
}

#[tokio::test]
async fn owned_read_failure_retains_untracked_group_chunks_and_existing_media() {
    let chain = Chain::new().await;
    let group = chain.accepted_group().await;
    let source = chain._dir.path().join("reclamation.png");
    let mut bytes = vec![7; crate::file::CHUNK_SIZE + 31];
    bytes[..8].copy_from_slice(b"\x89PNG\r\n\x1a\n");
    std::fs::write(&source, &bytes).unwrap();
    let file = chain.nodes[0]
        .send_file_channel(group, &source, crate::file::FileKind::Media)
        .await
        .unwrap();
    chain.round(1, 0, group).await;
    chain.nodes[1].process_file_events(group);
    chain.round(1, 0, file).await;
    let receiver = &chain.nodes[1];
    receiver
        .set_channel_replica_enabled(group, false)
        .await
        .unwrap();
    receiver
        .media
        .store_bytes(file, "reclamation.png", &bytes)
        .unwrap();
    let path = receiver.media.path(file).unwrap();
    let encrypted_before = std::fs::read(&path).unwrap();
    let chunks_before = receiver.log.lock().unwrap().events(&file).unwrap().len();
    assert!(chunks_before > 0);
    assert_eq!(receiver.completion_candidates(file).unwrap().len(), 1);
    // Current group reception reserves completion evidence. The fallback still
    // has to preserve older/imported cards that lack this optional binding.
    assert_eq!(
        receiver
            .delivery
            .lock()
            .unwrap()
            .omit_file_completion_binding_for_test(file),
        1
    );
    assert!(
        receiver.completion_candidates(file).unwrap().is_empty(),
        "legacy group reception uses the untracked fallback"
    );
    let mut reached_completion = false;
    let result =
        receiver.save_file_progress(file, &chain._dir.path().join("export.png"), |progress| {
            if progress.done == progress.total {
                reached_completion = true;
                receiver.log.lock().unwrap().fail_reads(true);
            }
        });
    assert!(
        reached_completion,
        "arm failure only after the final chunk read"
    );
    assert!(matches!(
        result,
        Err(super::NodeError::Log(crate::eventlog::LogError::Io(_)))
    ));
    // Inspect durable state only after the simulated storage outage has ended.
    // Indexed reads correctly observe the same failure as the failed reclaim.
    receiver.log.lock().unwrap().fail_reads(false);
    assert_eq!(
        receiver.log.lock().unwrap().events(&file).unwrap().len(),
        chunks_before
    );
    assert!(
        std::fs::read(&path).unwrap() == encrypted_before,
        "failed reclaim must preserve encrypted managed bytes"
    );
    assert!(
        receiver.media.read(file).unwrap() == bytes,
        "retained media must decrypt to complete original bytes"
    );
    let checks_before_retry = receiver
        .untracked_chunk_validations
        .load(std::sync::atomic::Ordering::Relaxed);
    receiver
        .save_file(file, &chain._dir.path().join("export-retry.png"))
        .unwrap();
    assert!(
        receiver
            .untracked_chunk_validations
            .load(std::sync::atomic::Ordering::Relaxed)
            > checks_before_retry,
        "a real untracked retry must verify retained chunk ancestry"
    );
    assert!(
        receiver
            .log
            .lock()
            .unwrap()
            .events(&file)
            .unwrap()
            .is_empty(),
        "successful share-off reclaim removes the same chunks after storage recovers"
    );
}

#[tokio::test]
async fn sharers_only_requires_explicit_group_declaration_and_honors_revocation() {
    use super::NetworkAssistance;
    let chain = Chain::new().await;
    let group = chain.accepted_group().await;
    let author = &chain.nodes[0];
    let holder = &chain.nodes[1];
    let requester = &chain.nodes[2];
    let peer = requester.identity.public();
    let path = chain._dir.path().join("shared.bin");
    std::fs::write(&path, b"cached group payload").unwrap();
    let file = author
        .send_file_channel(group, &path, crate::file::FileKind::File)
        .await
        .unwrap();
    chain.round(1, 0, group).await;
    holder.process_file_events(group);
    holder.decide_attachment(file, true).unwrap();
    chain.round(1, 0, file).await;
    {
        let mut roster = requester.roster.lock().unwrap();
        roster.update(
            &Announce::new(&author.identity, "author", 9),
            IpAddr::V4(Ipv4Addr::LOCALHOST),
            &requester.user_id(),
        );
        roster.forget(&author.identity.public());
    }
    chain.round(2, 1, group).await;
    chain.settle_retained(2, group).await;
    requester.decide_attachment(file, true).unwrap();
    let store = holder.serve_sync_store(&peer);
    let can_send = || {
        !store
            .lock()
            .unwrap()
            .authorized_event_ids(&file)
            .unwrap()
            .is_empty()
    };
    assert!(can_send());
    assert!(holder.channel_replica_enabled(group, &peer.user_id()));
    assert!(!holder.channel_replica_declared(group, &peer.user_id()));
    let strict = NetworkAssistance {
        sharers_only: true,
        ..Default::default()
    };
    holder.set_network_assistance(strict);
    assert!(!can_send());
    chain.round(2, 1, file).await;
    assert_eq!(requester.file_progress(file).unwrap().unwrap().done, 0);
    for enabled in [true, false, true] {
        requester
            .set_channel_replica_enabled(group, enabled)
            .await
            .unwrap();
        // The setter distributes the signed control itself. Drain that delivery
        // before attempting a catch-up round with a potentially paused peer.
        chain.settle_retained(1, group).await;
        if holder.channel_replica_declared(group, &peer.user_id()) != enabled {
            chain.round(2, 1, group).await;
        }
        assert_eq!(
            holder.channel_replica_declared(group, &peer.user_id()),
            enabled
        );
        assert_eq!(can_send(), enabled);
        if !enabled {
            chain.round(2, 1, file).await;
            assert_eq!(requester.file_progress(file).unwrap().unwrap().done, 0);
        }
    }
    holder.set_network_assistance(NetworkAssistance {
        enabled: false,
        ..strict
    });
    assert!(!can_send());
    holder.set_network_assistance(strict);
    chain.round(2, 1, file).await;
    assert!(requester.file_progress(file).unwrap().unwrap().done > 0);
}
