//! Shared account-aware loopback fixture. Receive policy keeps production defaults;
//! tests that need the legacy automatic-transfer behavior opt in explicitly.

use super::{Node, ReceivedDm, ReceivedFile};
use crate::discovery::{Announce, Roster};
use crate::identity::{account::Account, device::DeviceIdentity};
use std::{
    net::{IpAddr, Ipv4Addr},
    path::Path,
    sync::{Arc, Mutex},
};
use tokio::{net::TcpListener, sync::mpsc};

impl Node {
    /// One-shot proof requests need a fresh authenticated stream. An autonomous
    /// pull can leave an idle channel whose remote end is already closing.
    /// Wait once for a busy peer before sending. Never replay a failed request.
    pub(super) async fn fixture_sync_dial(
        &self,
        addr: std::net::SocketAddr,
        peer: &crate::identity::device::PublicIdentity,
    ) -> Result<
        crate::transport::SecureChannel<tokio::net::TcpStream>,
        crate::transport::TransportError,
    > {
        let opened = self.privacy_dial(addr, peer).await;
        if opened
            .as_ref()
            .is_err_and(super::session_pool::DialFailure::peer_busy)
            && self.sessions.wait_for_peer_socket(peer).await
        {
            return self.privacy_dial(addr, peer).await;
        }
        opened
    }
}

pub(super) fn node_with_files(
    dir: &Path,
    identity: DeviceIdentity,
    account: Account,
    proof: &Announce,
) -> (
    Arc<Node>,
    mpsc::UnboundedReceiver<ReceivedDm>,
    mpsc::UnboundedReceiver<ReceivedFile>,
) {
    let roster = Arc::new(Mutex::new(Roster::default()));
    roster
        .lock()
        .unwrap()
        .update(proof, IpAddr::V4(Ipv4Addr::LOCALHOST), &identity.user_id());
    let (tx, rx) = mpsc::unbounded_channel();
    let (ch, _) = mpsc::unbounded_channel();
    let (file, files) = mpsc::unbounded_channel();
    let node = Node::open_with_account(
        identity,
        account,
        roster,
        tx,
        ch,
        file,
        &dir.join("events.log"),
        &dir.join("sent.log"),
        "pw",
    )
    .unwrap();
    (node, rx, files)
}

/// Explicit signed-append fixtures do not run the participant recovery loop.
/// Drive its existing bounded metadata turns before testing a ready consumer.
pub(super) fn settle_group_metadata(node: &Node, group: crate::eventlog::ConversationId) {
    use crate::eventlog::LogError;
    let count = node
        .log
        .lock()
        .unwrap()
        .repository()
        .unwrap()
        .metadata(&group)
        .unwrap()
        .map_or(0, |meta| meta.count);
    let turns = count.saturating_mul(64).saturating_add(1024);
    for _ in 0..turns {
        match node.refresh_channel_control_metadata(group) {
            Ok(()) | Err(LogError::StaleCursor) => {}
            Err(error) => panic!("fixture channel metadata failed: {error}"),
        }
        // A removed physical member has a fresh canonical projection but no
        // local presentation to install. That is completion, not pending work.
        match node.channel_checkpoints.source_binding(group) {
            Ok(Some(_)) => match node.channel_checkpoints.current_state(group) {
                Ok(None) => return,
                Ok(Some(_)) | Err(LogError::StaleCursor) => {}
                Err(error) => panic!("fixture current metadata failed: {error}"),
            },
            Ok(None) | Err(LogError::StaleCursor) => {}
            Err(error) => panic!("fixture canonical metadata failed: {error}"),
        }
        let installed = node.channel_checkpoints.install_prepared_presentation(
            &mut node.channels.lock().unwrap(),
            &node.user_id(),
            group,
        );
        match installed {
            Ok(true) => return,
            Ok(false) | Err(LogError::StaleCursor) => {}
            Err(error) => panic!("fixture channel presentation failed: {error}"),
        }
    }
    panic!("fixture channel metadata did not settle within {turns} bounded turns");
}

// The cursor may already point at the following domain. Use the worker's
// scope and require a successful terminal page, including no local deferral.
pub(super) fn terminal_document_scope(phase: &str) -> Option<&str> {
    if !phase.starts_with("page_end ")
        || ![
            "outcome=ok",
            "completed=true",
            "pending=false",
            "after=false",
            "deferred=false",
        ]
        .iter()
        .all(|field| phase.split_ascii_whitespace().any(|part| part == *field))
    {
        return None;
    }
    phase
        .split_ascii_whitespace()
        .find_map(|part| part.strip_prefix("scope="))
}

// One peer's first successful mandatory pages. The opposite direction owns
// separate cursors, so a repeated completion here cannot qualify that peer.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct StartupDocumentPages {
    control: bool,
    directory: bool,
}

impl StartupDocumentPages {
    pub(super) fn observe(&mut self, phase: &str) -> bool {
        let completed = match terminal_document_scope(phase) {
            Some("Control") => &mut self.control,
            Some("Directory") => &mut self.directory,
            _ => return false,
        };
        !std::mem::replace(completed, true)
    }

    pub(super) fn ready(&self) -> bool {
        self.control && self.directory
    }
}

// Per authenticated sibling and channel record. Visible rows can precede
// the final file-identity work and the scheduler's cursor/digest commit.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct ChannelHistorySweep {
    offered: Option<u64>,
    completed: Option<(u64, bool)>,
}

impl ChannelHistorySweep {
    // Wake a waiter only at a terminal sweep. Snapshot whether the exact
    // record preceded it so a later offer cannot qualify an earlier commit.
    pub(super) fn observe(&mut self, phase: &str, expected: &str) -> bool {
        if let Some((revision, record)) = phase
            .strip_prefix("history_channel_committed revision=")
            .and_then(|receipt| receipt.split_once(' '))
            && record == expected
        {
            let revision = revision.parse().expect("owner emits a policy revision");
            self.offered = self.offered.max(Some(revision));
        }
        let Some(revision) = phase.strip_prefix("history_sweep_committed revision=") else {
            return false;
        };
        let revision = revision.parse().expect("owner emits a policy revision");
        if self.completed.is_some_and(|(seen, _)| seen > revision) {
            return false;
        }
        self.completed = Some((revision, self.offered == Some(revision)));
        true
    }

    pub(super) fn included(&self, revision: u64) -> Option<bool> {
        self.completed
            .filter(|(seen, _)| *seen == revision)
            .map(|(_, offered)| offered)
    }
}

// Each simulated remote host owns its reactor and retirement independently.
pub(super) struct IndependentPeerRuntime {
    launch: Option<tokio::sync::oneshot::Sender<()>>,
    shutdown: Option<tokio::sync::oneshot::Sender<PeerRuntimeShutdown>>,
    thread: Option<std::thread::JoinHandle<()>>,
    handle: tokio::runtime::Handle,
}

enum PeerRuntimeShutdown {
    Retire,
    Pause,
}
impl IndependentPeerRuntime {
    pub(super) async fn start(node: Arc<Node>, listener: TcpListener) -> Self {
        Self::start_with_workers(node, listener, false, |node, listener| {
            node.run_accept_loop(listener)
        })
        .await
    }

    // Match the CLI's multi-thread Tokio host while retaining the explicitly
    // single-thread account-action fixtures' scheduling and ownership contract.
    pub(super) async fn start_multithreaded(node: Arc<Node>, listener: TcpListener) -> Self {
        Self::start_multithreaded_with(node, listener, |node, listener| {
            node.run_accept_loop(listener)
        })
        .await
    }

    // Custom protocol providers use the same reactor and retirement owner as
    // ordinary peers; invoke their handler only after the explicit launch.
    pub(super) async fn start_multithreaded_with<F, Fut>(
        node: Arc<Node>,
        listener: TcpListener,
        handler: F,
    ) -> Self
    where
        F: FnOnce(Arc<Node>, TcpListener) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = ()> + Send + 'static,
    {
        Self::start_with_workers(node, listener, true, handler).await
    }

    async fn start_with_workers<F, Fut>(
        node: Arc<Node>,
        listener: TcpListener,
        multithreaded: bool,
        handler: F,
    ) -> Self
    where
        F: FnOnce(Arc<Node>, TcpListener) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = ()> + Send + 'static,
    {
        let listener = listener.into_std().unwrap();
        let (shutdown, mut stopped) = tokio::sync::oneshot::channel();
        let (launch, launched) = tokio::sync::oneshot::channel();
        let (ready, ready_rx) = tokio::sync::oneshot::channel();
        let thread = std::thread::Builder::new()
            .name("account-action-peer".into())
            .spawn(move || {
                let mut builder = if multithreaded {
                    let mut builder = tokio::runtime::Builder::new_multi_thread();
                    builder.worker_threads(2);
                    builder
                } else {
                    tokio::runtime::Builder::new_current_thread()
                };
                let runtime = builder.enable_all().build().unwrap();
                runtime.block_on(async {
                    let listener = TcpListener::from_std(listener).unwrap();
                    ready.send(tokio::runtime::Handle::current()).unwrap();
                    let mut shutdown_mode = PeerRuntimeShutdown::Retire;
                    let launched = tokio::select! {
                        result = &mut stopped => {
                            shutdown_mode = result.unwrap_or(PeerRuntimeShutdown::Retire);
                            false
                        },
                        result = launched => result.is_ok(),
                    };
                    let task = if launched {
                        let server_node = node.clone();
                        let task = tokio::spawn(async move {
                            handler(server_node, listener).await;
                        });
                        shutdown_mode = stopped.await.unwrap_or(PeerRuntimeShutdown::Retire);
                        Some(task)
                    } else {
                        None
                    };
                    if matches!(shutdown_mode, PeerRuntimeShutdown::Retire) {
                        node.runtime_work.close();
                    }
                    if let Some(task) = task {
                        task.abort();
                        if let Err(error) = task.await {
                            assert!(
                                error.is_cancelled(),
                                "owned peer server failed before shutdown"
                            );
                        }
                    }
                    node.sessions.clear();
                    node.runtime_work.drain().await;
                });
                // An admitted exchange can return a socket after the first
                // eviction. Retire the reactor and its tasks before handing
                // the same Node back to a caller on another runtime.
                drop(runtime);
                node.sessions.clear();
            })
            .unwrap();
        Self {
            launch: Some(launch),
            shutdown: Some(shutdown),
            thread: Some(thread),
            handle: ready_rx.await.unwrap(),
        }
    }
    pub(super) fn runtime_handle(&self) -> tokio::runtime::Handle {
        self.handle.clone()
    }
    pub(super) fn launch(&mut self) {
        self.launch.take().unwrap().send(()).unwrap();
    }
    pub(super) async fn stop(self) {
        self.finish(PeerRuntimeShutdown::Retire).await;
    }
    // A network-offline cut joins actual producers and admitted work while
    // retaining the same profile for a later explicit listener relaunch.
    pub(super) async fn pause(self) {
        self.finish(PeerRuntimeShutdown::Pause).await;
    }
    async fn finish(mut self, mode: PeerRuntimeShutdown) {
        if let Some(shutdown) = self.shutdown.take() {
            let _ = shutdown.send(mode);
        }
        let thread = self.thread.take().unwrap();
        let joined = tokio::task::spawn_blocking(move || thread.join())
            .await
            .unwrap();
        assert!(
            joined.is_ok(),
            "owned peer runtime must finish its shutdown and writer drain"
        );
    }
}
impl Drop for IndependentPeerRuntime {
    fn drop(&mut self) {
        if let Some(shutdown) = self.shutdown.take() {
            let _ = shutdown.send(PeerRuntimeShutdown::Retire);
        }
        if let Some(thread) = self.thread.take() {
            let joined = thread.join();
            if !std::thread::panicking() {
                assert!(joined.is_ok(), "owned peer runtime failed during cleanup");
            }
        }
    }
}

/// Complete existing routed group fanout before an offline cut or local assertion.
/// Expected peers must already be named members; this never seeds a future
/// sibling or adds a route, and never starts generic source recovery.
pub(super) async fn complete_group_fanout(
    source: &Arc<Node>,
    group: crate::eventlog::ConversationId,
    expected: &[&Arc<Node>],
) {
    assert!(expected.iter().all(|peer| {
        source
            .channel_members(group)
            .contains(&peer.identity.public())
    }));
    tokio::time::timeout(std::time::Duration::from_secs(15), async {
        loop {
            source.prepare_account_group_fanout(group).await.unwrap();
            let progress = source
                .distribute_channel_confirming(group, &source.channel_members(group), None)
                .await;
            let mut known = true;
            for peer in expected {
                if peer.log.lock().unwrap().conversation_len(&group).unwrap() == 0 {
                    known = false;
                    continue;
                }
                peer.await_channel_metadata(group).await.unwrap();
                known &= peer
                    .account_group_projection(group)
                    .unwrap()
                    .state
                    .is_some();
            }
            if known && progress == crate::node::channels::FanoutProgress::Complete {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        }
    })
    .await
    .expect("the exact group fanout must finish over existing permitted routes");
}

/// Metadata-only diagnostics for the real local protocol regression fixtures.
pub(super) fn trace_sync_failures(node: &Arc<Node>, label: &'static str) {
    let start = std::time::Instant::now();
    *node.account_client_test_hook.lock().unwrap() = Some(Arc::new(move |_, phase| {
        if phase.starts_with("history_")
            || phase.starts_with("delivery_range_")
            || phase.starts_with("receipt_collect_")
            || phase.starts_with("control_fanout_round_")
        {
            eprintln!(
                "sync_diag {label} ms={} {phase}",
                start.elapsed().as_millis()
            );
        }
    }));
}
