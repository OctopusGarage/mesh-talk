//! Explicit account actions work through Noise while optional public history is off.
use super::selected_same_source_control_latency::{ColdControlScope, executor_setup_lanes_idle};
use super::*;
use crate::node::{AccountGroupTextInput, NodeError};

#[path = "reaction_account_reduction.rs"]
mod reaction_account_reduction;

type ActionTrace = Arc<
    std::sync::Mutex<(
        std::collections::VecDeque<(u128, &'static str, String)>,
        usize,
    )>,
>;

struct ReleaseActionControlOnDrop(Arc<tokio::sync::Semaphore>);

impl Drop for ReleaseActionControlOnDrop {
    fn drop(&mut self) {
        self.0.close();
    }
}

fn record_action_trace(
    trace: &ActionTrace,
    started: std::time::Instant,
    label: &'static str,
    event: String,
) {
    let mut trace = trace.lock().unwrap();
    if trace.0.len() == 1024 {
        trace.0.pop_front();
        trace.1 += 1;
    }
    trace
        .0
        .push_back((started.elapsed().as_millis(), label, event));
}

async fn wait_action_fixture(ready: impl FnMut() -> bool, message: &'static str) {
    wait_action_fixture_diagnosed(ready, || message).await;
}

async fn wait_action_fixture_diagnosed(
    mut ready: impl FnMut() -> bool,
    diagnosis: impl Fn() -> &'static str,
) {
    // Functional provenance/convergence watchdog; dedicated latency fixtures retain 8s.
    super::functional_account_convergence(async {
        while !ready() {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("{}", diagnosis()));
}

#[derive(Debug, Default)]
struct RoleBootstrapDiagnostics {
    // Binding, access capability, operation capability, absent source, metadata,
    // and decoded exact-source role failures. All fields are body-free.
    rejected: [usize; 6],
    captured_source_revision: Option<u64>,
    source_floor: Option<crate::node::AccountDocumentMeta>,
    observed_revisions: std::collections::VecDeque<(Option<u64>, Option<u64>)>,
}

impl RoleBootstrapDiagnostics {
    fn pin_first_source(&mut self, meta: Option<&crate::node::AccountDocumentMeta>) {
        if self.source_floor.is_none()
            && let Some(meta) = meta.filter(|meta| !meta.tombstone)
        {
            self.captured_source_revision = Some(meta.revision);
            self.source_floor = Some(meta.clone());
        }
    }
}

fn role_metadata_reaches_snapshot(
    actual: &crate::node::AccountDocumentMeta,
    floor: &crate::node::AccountDocumentMeta,
) -> bool {
    !actual.tombstone
        && actual.key == floor.key
        && actual.account_public == floor.account_public
        && actual.writer_device == floor.writer_device
        && (actual == floor || actual.revision > floor.revision)
}

fn authenticated_source_role_ready(
    target: &Node,
    source: &Node,
    group: crate::eventlog::ConversationId,
    diagnosis: &mut RoleBootstrapDiagnostics,
) -> bool {
    let public = source.identity.public();
    let key = crate::node::AccountDocumentKey::GroupControl {
        channel: hex::encode(group.as_bytes()),
        source_device: source.user_id(),
    };
    let expected = source
        .account_document_meta(&key)
        .filter(|meta| !meta.tombstone);
    let actual = target.account_document_meta(&key);
    diagnosis.pin_first_source(expected.as_ref());
    let revisions = (
        expected.as_ref().map(|meta| meta.revision),
        actual.as_ref().map(|meta| meta.revision),
    );
    if diagnosis.observed_revisions.back() != Some(&revisions) {
        if diagnosis.observed_revisions.len() == 16 {
            diagnosis.observed_revisions.pop_front();
        }
        diagnosis.observed_revisions.push_back(revisions);
    }
    let rejected = if !target.certified_sibling(&public) {
        Some(0)
    } else if !target
        .account_group_versions
        .lock()
        .unwrap()
        .get(&source.user_id())
        .is_some_and(|support| support.public == public)
    {
        Some(1)
    } else if !target
        .group_operation_versions
        .lock()
        .unwrap()
        .get(&source.user_id())
        .is_some_and(|support| support.public == public)
    {
        Some(2)
    } else if diagnosis.source_floor.is_none() {
        Some(3)
    } else if !actual
        .as_ref()
        .zip(diagnosis.source_floor.as_ref())
        .is_some_and(|(actual, floor)| role_metadata_reaches_snapshot(actual, floor))
    {
        Some(4)
    } else if !target
        .account_document(&key)
        .unwrap()
        .is_some_and(|document| {
            crate::node::account_group::wire::GroupControlHead::decode(
                document.payload(),
                &target.account.public().ed25519_pub,
            )
            .is_some_and(|head| {
                head.group == group
                    && head.proof.public() == public
                    && target.account_group_binding_current(&head.proof)
            })
        })
    {
        Some(5)
    } else {
        None
    };
    if let Some(reason) = rejected {
        diagnosis.rejected[reason] += 1;
        false
    } else {
        true
    }
}

// Keep the exact fixture retry classification in one owner. Cold protocol
// preparation and warm role proof share cursor/backoff semantics, not budgets.
pub(super) async fn accept_reference_control_page(
    target: &Node,
    source: &Node,
    peer: &crate::discovery::roster::PeerRecord,
    cursor: &crate::node::account_documents::sync::DocumentSyncCursor,
    result: Result<(), crate::node::NodeError>,
    interruptions: &mut usize,
) -> bool {
    match result {
        Ok(()) => {
            assert!(
                cursor.error.is_none() && !cursor.requires_upgrade,
                "control bootstrap must not hide a protocol error or capability rejection"
            );
            true
        }
        Err(error) => {
            let capacity_busy = crate::node::account_sync::local_sync_capacity_busy(&error);
            let page_interrupted =
                crate::node::account_documents::sync::group_transport_closed(&error)
                    && cursor.pending
                    && !cursor.up_to_date
                    && cursor.error.is_none()
                    && !cursor.requires_upgrade
                    && target.certified_sibling(&peer.public)
                    && peer.public == source.identity.public();
            assert!(
                capacity_busy || page_interrupted,
                "only local admission backpressure or authenticated pending GroupControl disconnect is retryable: {error}"
            );
            if page_interrupted {
                *interruptions += 1;
                assert!(
                    *interruptions <= 3,
                    "role page repeatedly invalidated during bootstrap"
                );
            }
            // Honor both public retry_at and the owner's private short
            // GroupControl cooldown without discarding cursor progress.
            let delay = cursor
                .retry_at
                .map(|at| at.saturating_duration_since(std::time::Instant::now()))
                .unwrap_or_default()
                .max(std::time::Duration::from_millis(100));
            tokio::time::sleep(delay).await;
            false
        }
    }
}

fn reference_control_announcement(source: &Node, port: u16) -> Announce {
    // Some inbound-only fixtures provide a separate listener.
    configured_announcement(source, port)
        .unwrap_or_else(|| source.signed_announce("Reference action control", port))
}

fn reference_control_peer(
    target: &Node,
    source: &Node,
    address: std::net::SocketAddr,
) -> crate::discovery::roster::PeerRecord {
    let announcement = reference_control_announcement(source, address.port());
    target
        .roster
        .lock()
        .unwrap()
        .update(&announcement, address.ip(), &target.user_id());
    let peer = target.routing_peer(&source.user_id()).unwrap();
    assert_eq!(peer.public, source.identity.public());
    assert!(target.certified_sibling(&peer.public));
    peer
}

fn reference_control_protocol_ready(
    target: &Node,
    source: &Node,
    kind: Option<AccountGroupOperationKind>,
) -> bool {
    let public = source.identity.public();
    target.certified_sibling(&public)
        && target
            .account_group_versions
            .lock()
            .unwrap()
            .get(&source.user_id())
            .is_some_and(|support| support.public == public)
        && super::has_account_group_operation_support(target, source, kind)
}

// Keep each phase independently: repeated page polls must not evict the
// publication or wake that preceded them. No payloads or IDs enter this map.
#[derive(Debug, Default)]
struct OperationProgress(std::collections::BTreeMap<&'static str, (u64, u128, String)>);

impl OperationProgress {
    fn observe(&mut self, phase: &'static str, elapsed: u128, detail: String) {
        let entry = self.0.entry(phase).or_default();
        *entry = (entry.0 + 1, elapsed, detail);
    }
}

pub(super) struct OperationTrace<'a> {
    target: &'a Node,
    previous: Option<Arc<crate::node::account_session::AccountClientTestHook>>,
    installed: Arc<crate::node::account_session::AccountClientTestHook>,
    progress: Arc<Mutex<OperationProgress>>,
}

impl<'a> OperationTrace<'a> {
    pub(super) fn install(target: &'a Node, source: &Node, clock: std::time::Instant) -> Self {
        let progress = Arc::new(Mutex::new(OperationProgress::default()));
        let mut owner = target.account_client_test_hook.lock().unwrap();
        let previous = owner.clone();
        let installed: Arc<crate::node::account_session::AccountClientTestHook> = Arc::new({
            let local = target.identity.public();
            let sibling = source.identity.public();
            let previous = previous.clone();
            let progress = progress.clone();
            move |peer, event| {
                let record = |phase, detail| {
                    progress
                        .lock()
                        .unwrap()
                        .observe(phase, clock.elapsed().as_millis(), detail);
                };
                if peer == local {
                    if event.starts_with("operation_local_published revision=") {
                        record("published", String::new());
                    }
                } else if peer == sibling {
                    for phase in ["wake_send_begin", "wake_received", "wake_send_ack"] {
                        if event
                            .strip_prefix(phase)
                            .is_some_and(|r| r.starts_with(" revision="))
                        {
                            record(phase, String::new());
                        }
                    }
                    if let Some(encoded) = event.strip_prefix("control_request_body=")
                        && let Ok(body) = hex::decode(encoded)
                        && let Some(request) =
                            crate::node::account_documents::wire::DocumentRequest::decode(&body)
                    {
                        let probe = request.operation.as_ref();
                        record(
                            "operation_request",
                            format!(
                                "probe={} after={} digest_zero={}",
                                probe.is_some(),
                                probe.is_some_and(|p| p.after.is_some()),
                                probe.is_none_or(|p| p.known_digest == [0; 32])
                            ),
                        );
                    }
                    if event.contains("scope=Control") {
                        for phase in ["page_begin", "page_end"] {
                            if event.starts_with(phase) {
                                record(phase, String::new());
                            }
                        }
                    }
                }
                if let Some(previous) = &previous {
                    previous(peer, event);
                }
            }
        });
        *owner = Some(installed.clone());
        Self {
            target,
            previous,
            installed,
            progress,
        }
    }

    pub(super) fn report(&self, label: &str) {
        let progress = self.progress.lock().unwrap().0.clone();
        eprintln!("{label} operation phases (count, last_ms, detail)={progress:?}");
    }
}

impl Drop for OperationTrace<'_> {
    fn drop(&mut self) {
        let mut owner = self.target.account_client_test_hook.lock().unwrap();
        if owner
            .as_ref()
            .is_some_and(|current| Arc::ptr_eq(current, &self.installed))
        {
            *owner = self.previous.take();
        }
    }
}

// Requests and results are separate local publications. A successful pull or
// a WakeAck in one direction says nothing about the other publisher's route.
pub(in crate::node) struct ColdReferencePair<'a> {
    requester: ColdReferenceTrace<'a>,
    executor: ColdReferenceTrace<'a>,
}

impl<'a> ColdReferencePair<'a> {
    pub(in crate::node) fn install(requester: &'a Node, executor: &'a Node) -> Self {
        Self {
            requester: ColdReferenceTrace::install(requester, executor),
            executor: ColdReferenceTrace::install(executor, requester),
        }
    }

    pub(super) fn acknowledgements(&self) -> [bool; 2] {
        [
            self.requester.wake_acknowledged(),
            self.executor.wake_acknowledged(),
        ]
    }

    pub(in crate::node) fn ready(&self) -> bool {
        self.acknowledgements() == [true, true]
    }

    // The startup acknowledgements remain valid when later document pages
    // occupy the same peer sockets. Only explicit setup traffic needs both.
    pub(super) fn ready_for_setup(&self) -> bool {
        self.ready() && executor_setup_lanes_idle(&self.requester.setup, &self.executor.setup)
    }
}

struct ColdReferenceTrace<'a> {
    target: &'a Node,
    previous: Option<Arc<crate::node::account_session::AccountClientTestHook>>,
    installed: Arc<crate::node::account_session::AccountClientTestHook>,
    events: Arc<Mutex<std::collections::VecDeque<String>>>,
    control: Arc<Mutex<std::collections::VecDeque<String>>>,
    setup: Arc<Mutex<ColdControlScope>>,
    wake_acknowledged: Arc<std::sync::atomic::AtomicBool>,
}
impl<'a> ColdReferenceTrace<'a> {
    fn install(target: &'a Node, source: &Node) -> Self {
        let events = Arc::new(Mutex::new(std::collections::VecDeque::new()));
        let control = Arc::new(Mutex::new(std::collections::VecDeque::new()));
        let setup = Arc::new(Mutex::new(ColdControlScope::default()));
        let wake_acknowledged = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let mut owner = target.account_client_test_hook.lock().unwrap();
        let previous = owner.clone();
        let installed: Arc<crate::node::account_session::AccountClientTestHook> = Arc::new({
            let exact = source.identity.public();
            let previous = previous.clone();
            let events = events.clone();
            let control = control.clone();
            let setup = setup.clone();
            let wake_acknowledged = wake_acknowledged.clone();
            move |peer, event| {
                // The sender emits this only after checking the echoed epoch
                // and revision. Keep it independent of the bounded page trace.
                if peer == exact
                    && event
                        .strip_prefix("wake_send_ack revision=")
                        .and_then(|r| r.parse::<u64>().ok())
                        .is_some_and(|r| r > 0)
                {
                    wake_acknowledged.store(true, std::sync::atomic::Ordering::Release);
                }
                if peer == exact && event.starts_with("page_") {
                    if event.contains("scope=Control") {
                        let mut pages = control.lock().unwrap();
                        if pages.len() == 16 {
                            pages.pop_front();
                        }
                        pages.push_back(event.chars().take(256).collect());
                    } else {
                        setup.lock().unwrap().observe(&event, false);
                    }
                }
                if peer == exact
                    && (event.starts_with("negotiation_")
                        || event.starts_with("dial_")
                        || event.starts_with("session_")
                        || event.starts_with("page_"))
                {
                    let mut events = events.lock().unwrap();
                    if events.len() == 32 {
                        events.pop_front();
                    }
                    events.push_back(event.chars().take(256).collect());
                }
                // An incumbent callback can block: forward only after all local
                // trace/installation guards have been released.
                if let Some(previous) = &previous {
                    previous(peer, event);
                }
            }
        });
        *owner = Some(installed.clone());
        drop(owner);
        Self {
            target,
            previous,
            installed,
            events,
            control,
            setup,
            wake_acknowledged,
        }
    }

    fn wake_acknowledged(&self) -> bool {
        self.wake_acknowledged
            .load(std::sync::atomic::Ordering::Acquire)
    }
}
impl Drop for ColdReferenceTrace<'_> {
    fn drop(&mut self) {
        let mut owner = self.target.account_client_test_hook.lock().unwrap();
        if owner
            .as_ref()
            .is_some_and(|current| Arc::ptr_eq(current, &self.installed))
        {
            *owner = self.previous.take();
        }
        drop(owner);
        let events = self.events.lock().unwrap().clone();
        if std::thread::panicking() {
            let pages = self.control.lock().unwrap().clone();
            eprintln!(
                "cold Control pages: {pages:?}, wake_acknowledged={}",
                self.wake_acknowledged()
            );
        }
        eprintln!("cold reference Control phases: {events:?}");
    }
}

// Inbound-only fixtures have no autonomous producer to observe. Drive only the
// required real Control exchange inside the caller's existing cold setup budget.
// A genuinely proven exact source is a no-op, including no additional RPC.
pub(super) async fn prepare_inbound_reference_control_protocol(
    target: &Arc<Node>,
    source: &Node,
    address: std::net::SocketAddr,
    kind: Option<AccountGroupOperationKind>,
) {
    let peer = reference_control_peer(target, source, address);
    if reference_control_protocol_ready(target, source, kind) {
        return;
    }
    let _trace = ColdReferenceTrace::install(target, source);
    eprintln!("cold reference Control begin: kind={kind:?}");
    let mut cursor = crate::node::account_documents::sync::DocumentSyncCursor::control();
    let mut interruptions = 0;
    loop {
        let result = target.pull_account_documents_page(&peer, &mut cursor).await;
        let complete = accept_reference_control_page(
            target,
            source,
            &peer,
            &cursor,
            result,
            &mut interruptions,
        )
        .await;
        if complete && reference_control_protocol_ready(target, source, kind) {
            break;
        }
        if complete {
            // Retain the same cursor and existing short domain cooldown, as in
            // the warm proof; never turn a no-I/O pending page into a busy loop.
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    }
    eprintln!("cold reference Control complete: kind={kind:?}");
}

/// Role-page publication can invalidate the authenticated page mid-transfer.
/// Retain the cursor and retry only that precise transport interruption; other
/// errors remain fixture failures, and operation execution keeps its own budget.
pub(super) async fn pull_reference_action_control(
    target: &Arc<Node>,
    source: &Node,
    address: std::net::SocketAddr,
    group: crate::eventlog::ConversationId,
) {
    let peer = reference_control_peer(target, source, address);
    let mut cursor = crate::node::account_documents::sync::DocumentSyncCursor::control();
    let mut interruptions = 0;
    let mut updates = target.subscribe_account_documents();
    let key = crate::node::AccountDocumentKey::GroupControl {
        channel: hex::encode(group.as_bytes()),
        source_device: source.user_id(),
    };
    let mut diagnosis = RoleBootstrapDiagnostics::default();
    diagnosis.pin_first_source(source.account_document_meta(&key).as_ref());
    if authenticated_source_role_ready(target, source, group, &mut diagnosis) {
        return;
    }
    tokio::time::timeout(std::time::Duration::from_secs(3), async {
        loop {
            let result = {
                let pull = target.pull_account_documents_page(&peer, &mut cursor);
                tokio::pin!(pull);
                loop {
                    tokio::select! {
                        biased;
                        result = &mut pull => break result,
                        changed = updates.changed() => {
                            assert!(changed.is_ok(), "the local document observer must remain live");
                            if authenticated_source_role_ready(target,source,group, &mut diagnosis) {return;}
                        }
                    }
                }
            };
            if accept_reference_control_page(target, source, &peer, &cursor, result, &mut interruptions).await {
                if authenticated_source_role_ready(target,source,group, &mut diagnosis) { break; }
                // A completed response may still leave a private short domain
                // cooldown; retain the cursor until the exact source row arrives.
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        }
    })
    .await
    .unwrap_or_else(|_| {
        panic!("the exact authenticated source GroupControl row must arrive within the bootstrap budget: captured_source_revision={:?}, rejected={:?}, observed_revisions={:?}",
            diagnosis.captured_source_revision, diagnosis.rejected, diagnosis.observed_revisions);
    });
}

pub(super) use crate::node::test_support::IndependentPeerRuntime as ActionPeerRuntime;

#[tokio::test]
async fn multithreaded_peer_runtime_authenticates_while_one_worker_is_held() {
    peer_authentication_while_worker_is_held(true).await;
}

// Hold the real maintenance branch, rather than an unrelated spawned task.
// A second host worker only helps if inbound acceptance is separately scheduled.
#[tokio::test]
async fn multithreaded_peer_authenticates_while_account_channel_maintenance_is_held() {
    use futures_util::FutureExt;
    let directory = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let source = node(&directory.path().join("source"), &account);
    let reference = node(&directory.path().join("reference"), &account);
    link(&source, &reference);
    link(&reference, &source);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    configure(&source, &directory.path().join("source"), address.port());
    configure(&reference, &directory.path().join("reference"), 1);
    let group = source
        .create_channel("held maintenance", vec![])
        .await
        .unwrap();
    let (entered, entered_rx) = tokio::sync::oneshot::channel();
    let entered = Mutex::new(Some(entered));
    let (release, released) = std::sync::mpsc::channel::<()>();
    let released = Mutex::new(released);
    *source.account_channel_maintenance_test_hook.lock().unwrap() =
        Some(Arc::new(move |channel| {
            assert_eq!(channel, group);
            if let Some(entered) = entered.lock().unwrap().take() {
                let _ = entered.send(());
                let _ = released.lock().unwrap().recv();
            }
            false
        }));
    let mut owner = ActionPeerRuntime::start_multithreaded(source.clone(), listener).await;
    owner.launch();
    let mut dial = None;
    let outcome = std::panic::AssertUnwindSafe(async {
        tokio::time::timeout(std::time::Duration::from_secs(5), entered_rx)
            .await
            .expect("the actual account channel maintenance branch must enter its hold")
            .unwrap();
        let client = reference.clone();
        let expected = source.identity.public();
        dial = Some(tokio::spawn(async move {
            client.privacy_dial(address, &expected).await
        }));
        // A loaded shared runner must still let the free worker complete the
        // handshake; a blocked accept path would not finish in this budget.
        let channel =
            tokio::time::timeout(std::time::Duration::from_secs(30), dial.as_mut().unwrap())
                .await
                .expect("inbound Noise must progress while the actual maintenance branch is held")
                .expect("the client task must join")
                .expect("the real Noise authentication must succeed");
        dial = None;
        assert_eq!(channel.peer_identity(), &source.identity.public());
    })
    .catch_unwind()
    .await;
    // Release the synchronous worker before aborting/joining its parent owner.
    drop(release);
    if let Some(dial) = dial {
        dial.abort();
        let _ = dial.await;
    }
    owner.stop().await;
    *source.account_channel_maintenance_test_hook.lock().unwrap() = None;
    if let Err(panic) = outcome {
        std::panic::resume_unwind(panic);
    }
}

#[tokio::test]
async fn current_thread_peer_runtime_cannot_authenticate_while_its_worker_is_held() {
    peer_authentication_while_worker_is_held(false).await;
}

async fn peer_authentication_while_worker_is_held(multithreaded: bool) {
    use futures_util::FutureExt;
    let directory = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let source = node(&directory.path().join("source"), &account);
    let reference = node(&directory.path().join("reference"), &account);
    link(&source, &reference);
    link(&reference, &source);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    configure(&source, &directory.path().join("source"), address.port());
    configure(&reference, &directory.path().join("reference"), 1);
    let expected = source.identity.public();
    let mut owner = if multithreaded {
        ActionPeerRuntime::start_multithreaded(source, listener).await
    } else {
        ActionPeerRuntime::start(source, listener).await
    };
    owner.launch();
    let (entered, entered_rx) = tokio::sync::oneshot::channel();
    let (release, released) = std::sync::mpsc::channel::<()>();
    let held = owner.runtime_handle().spawn(async move {
        entered.send(()).unwrap();
        let _ = released.recv();
    });
    let (noise_started, noise_started_rx) = tokio::sync::oneshot::channel();
    let noise_started = Mutex::new(Some(noise_started));
    *reference.account_client_test_hook.lock().unwrap() = Some(Arc::new(move |_, phase| {
        if phase == "dial_noise_begin"
            && let Some(sender) = noise_started.lock().unwrap().take()
        {
            let _ = sender.send(());
        }
    }));
    let mut dial = None;
    let outcome = std::panic::AssertUnwindSafe(async {
        tokio::time::timeout(std::time::Duration::from_secs(5), entered_rx)
            .await
            .expect("the actual host worker must enter its controlled hold")
            .unwrap();
        let client = reference.clone();
        let identity = expected.clone();
        dial = Some(tokio::spawn(async move {
            client.privacy_dial(address, &identity).await
        }));
        tokio::time::timeout(std::time::Duration::from_secs(5), noise_started_rx)
            .await
            .expect("the actual client must reach Noise before response observation")
            .unwrap();
        let response =
            tokio::time::timeout(std::time::Duration::from_secs(5), dial.as_mut().unwrap()).await;
        match response {
            Ok(result) => {
                dial = None;
                assert!(
                    multithreaded,
                    "the held single-thread host cannot answer Noise"
                );
                let response = result
                    .expect("the authenticated client task must join")
                    .expect("the real Noise response must succeed");
                assert_eq!(response.peer_identity(), &expected);
            }
            Err(_) => assert!(
                !multithreaded,
                "the same host must authenticate while one worker remains held"
            ),
        }
        assert!(
            !held.is_finished(),
            "the worker must remain held throughout response observation"
        );
    })
    .catch_unwind()
    .await;
    drop(release);
    let cleanup = std::panic::AssertUnwindSafe(async {
        held.await.unwrap();
        if let Some(mut dial) = dial {
            // Release the reactor first, then join the actual in-flight dial.
            match tokio::time::timeout(std::time::Duration::from_secs(5), &mut dial).await {
                Ok(result) => {
                    let _ = result.expect("client retirement must join");
                }
                Err(_) => {
                    dial.abort();
                    let _ = dial.await;
                    panic!("the released client must retire");
                }
            }
        }
        *reference.account_client_test_hook.lock().unwrap() = None;
        owner.stop().await;
    })
    .catch_unwind()
    .await;
    if let Err(panic) = outcome {
        std::panic::resume_unwind(panic);
    }
    if let Err(panic) = cleanup {
        std::panic::resume_unwind(panic);
    }
}

#[tokio::test]
async fn independent_peer_runtime_keeps_other_host_progress_while_one_reactor_is_held() {
    use futures_util::FutureExt;
    let directory = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let left = node(&directory.path().join("left"), &account);
    let right = node(&directory.path().join("right"), &account);
    let mut left_owner =
        ActionPeerRuntime::start(left, TcpListener::bind("127.0.0.1:0").await.unwrap()).await;
    let mut right_owner =
        ActionPeerRuntime::start(right, TcpListener::bind("127.0.0.1:0").await.unwrap()).await;
    left_owner.launch();
    right_owner.launch();
    let left_handle = left_owner.runtime_handle();
    let right_handle = right_owner.runtime_handle();
    let (entered, entered_rx) = tokio::sync::oneshot::channel();
    // Dropping the sender releases the exact held reactor, including on unwind.
    let (release, released) = std::sync::mpsc::channel::<()>();
    let held = left_handle.spawn(async move {
        entered.send(()).unwrap();
        let _ = released.recv();
    });
    let mut same_host_task = None;
    let mut independent_task = None;
    let outcome = std::panic::AssertUnwindSafe(async {
        tokio::time::timeout(std::time::Duration::from_secs(5), entered_rx)
            .await
            .expect("the host hold must enter before the diagnostic backstop")
            .unwrap();
        let (same_ack, mut same_ack_rx) = tokio::sync::oneshot::channel();
        same_host_task = Some(left_handle.spawn(async move {
            let _ = same_ack.send(());
        }));
        assert!(
            matches!(
                same_ack_rx.try_recv(),
                Err(tokio::sync::oneshot::error::TryRecvError::Empty)
            ),
            "an owned task on the held current-thread reactor cannot run"
        );
        let (independent_ack, independent_ack_rx) = tokio::sync::oneshot::channel();
        independent_task = Some(right_handle.spawn(async move {
            independent_ack.send(std::thread::current().id()).unwrap();
        }));
        let peer_thread =
            tokio::time::timeout(std::time::Duration::from_secs(5), independent_ack_rx)
                .await
                .expect("an independent host must acknowledge before the diagnostic backstop")
                .unwrap();
        assert_ne!(peer_thread, std::thread::current().id());
        assert!(
            !held.is_finished(),
            "host A must remain held through host B's acknowledgement"
        );
        assert!(
            matches!(
                same_ack_rx.try_recv(),
                Err(tokio::sync::oneshot::error::TryRecvError::Empty)
            ),
            "host B's progress must not release host A"
        );
    })
    .catch_unwind()
    .await;
    drop(release);
    let cleanup = std::panic::AssertUnwindSafe(async {
        held.await.unwrap();
        if let Some(task) = same_host_task {
            task.await.unwrap();
        }
        if let Some(task) = independent_task {
            task.await.unwrap();
        }
        left_owner.stop().await;
        right_owner.stop().await;
    })
    .catch_unwind()
    .await;
    if let Err(panic) = outcome {
        std::panic::resume_unwind(panic);
    }
    if let Err(panic) = cleanup {
        std::panic::resume_unwind(panic);
    }
}

#[tokio::test]
async fn independent_peer_runtime_drop_retires_unlaunched_admitted_work() {
    use futures_util::FutureExt;
    let directory = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let source = node(&directory.path().join("source"), &account);
    let admitted = source.runtime_work.admit().unwrap();
    let owner = ActionPeerRuntime::start(
        source.clone(),
        TcpListener::bind("127.0.0.1:0").await.unwrap(),
    )
    .await;
    let runtime = owner.runtime_handle();
    // Leave the real server unlaunched: cancellation during preparation must
    // still close admission and join the host after admitted work retires.
    let mut dropping = tokio::task::spawn_blocking(move || drop(owner));
    let outcome = std::panic::AssertUnwindSafe(async {
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while !source.runtime_work.is_closed() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("Drop must close real host admission before its cleanup backstop");
        assert!(
            !dropping.is_finished(),
            "Drop cannot return while the real admitted work permit is held"
        );
    })
    .catch_unwind()
    .await;
    drop(admitted);
    let retirement = tokio::time::timeout(std::time::Duration::from_secs(5), &mut dropping).await;
    if retirement.is_err() {
        let _ = directory.keep();
    }
    if let Err(panic) = outcome {
        std::panic::resume_unwind(panic);
    }
    retirement
        .expect("Drop must join the unlaunched host after admitted work retires")
        .unwrap();
    assert!(
        runtime.spawn(async {}).await.unwrap_err().is_cancelled(),
        "the host runtime must already be stopped when Drop returns"
    );
    source.close_profile().unwrap();
}

#[tokio::test]
async fn independent_action_peer_runtime_joins_accepted_connections_and_admitted_writers() {
    let directory = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let source = node(&directory.path().join("source"), &account);
    let reference = node(&directory.path().join("reference"), &account);
    link(&source, &reference);
    link(&reference, &source);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    configure(&source, &directory.path().join("source"), address.port());
    configure(&reference, &directory.path().join("reference"), 1);
    source.roster.lock().unwrap().update(
        &reference.signed_announce("fixture reference", 1),
        address.ip(),
        &source.user_id(),
    );
    reference.roster.lock().unwrap().update(
        &source.signed_announce("fixture source", address.port()),
        address.ip(),
        &reference.user_id(),
    );
    let mut owner = ActionPeerRuntime::start(source.clone(), listener).await;
    owner.launch();
    let peer_thread = owner
        .runtime_handle()
        .spawn(async { std::thread::current().id() })
        .await
        .unwrap();
    assert_ne!(peer_thread, std::thread::current().id());
    let channel = reference
        .privacy_sync_dial(address, &source.identity.public())
        .await
        .unwrap();
    assert_eq!(channel.peer_identity(), &source.identity.public());
    let (entered, entered_rx) = tokio::sync::oneshot::channel();
    let (release, release_rx) = std::sync::mpsc::channel();
    let completed = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let written = completed.clone();
    let writer_node = source.clone();
    let writer = owner.runtime_handle().spawn(async move {
        writer_node
            .account_blocking(move |_| {
                entered.send(()).unwrap();
                release_rx.recv().unwrap();
                written.store(true, std::sync::atomic::Ordering::Release);
                Ok(())
            })
            .await
    });
    entered_rx.await.unwrap();
    let mut stopping = tokio::spawn(owner.stop());
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(50), &mut stopping)
            .await
            .is_err(),
        "stop must retain the peer runtime while an admitted blocking writer remains active"
    );
    assert!(source.runtime_work.is_closed());
    release.send(()).unwrap();
    stopping.await.unwrap();
    assert!(completed.load(std::sync::atomic::Ordering::Acquire));
    match writer.await {
        Ok(result) => result.unwrap(),
        Err(error) => assert!(
            error.is_cancelled(),
            "retirement may cancel the waiter, never conceal a writer panic"
        ),
    }
    source.runtime_work.drain().await;
    drop(channel);
}

#[tokio::test]
async fn independent_peer_pause_drains_actual_work_and_allows_same_node_relaunch() {
    use futures_util::FutureExt;
    let directory = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let source = node(&directory.path().join("source"), &account);
    let reference = node(&directory.path().join("reference"), &account);
    link(&source, &reference);
    link(&reference, &source);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    configure(&source, &directory.path().join("source"), address.port());
    configure(&reference, &directory.path().join("reference"), 1);
    let mut owner = ActionPeerRuntime::start(source.clone(), listener).await;
    owner.launch();
    let old_runtime = owner.runtime_handle();
    let mut channel = reference
        .privacy_dial(address, &source.identity.public())
        .await
        .unwrap();
    assert_eq!(channel.peer_identity(), &source.identity.public());
    let (entered, entered_rx) = tokio::sync::oneshot::channel();
    let (release, released) = std::sync::mpsc::channel();
    let completed = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let written = completed.clone();
    let writer_node = source.clone();
    let writer = old_runtime.spawn(async move {
        writer_node
            .account_blocking(move |_| {
                entered.send(()).unwrap();
                released.recv().unwrap();
                written.store(true, std::sync::atomic::Ordering::Release);
                Ok(())
            })
            .await
    });
    entered_rx.await.unwrap();
    let mut pausing = tokio::spawn(owner.pause());
    let observation = std::panic::AssertUnwindSafe(async {
        assert!(
            tokio::time::timeout(std::time::Duration::from_secs(5), channel.recv())
                .await
                .expect("pause must close the actual accepted Noise connection")
                .is_err()
        );
        assert!(
            futures_util::poll!(&mut pausing).is_pending(),
            "pause must retain its runtime until the actual admitted writer finishes"
        );
        assert!(!source.runtime_work.is_closed());
        assert!(!completed.load(std::sync::atomic::Ordering::Acquire));
    })
    .catch_unwind()
    .await;
    release.send(()).unwrap();
    pausing.await.unwrap();
    assert!(completed.load(std::sync::atomic::Ordering::Acquire));
    match writer.await {
        Ok(result) => result.unwrap(),
        Err(error) => assert!(error.is_cancelled()),
    }
    assert!(
        old_runtime
            .spawn(async {})
            .await
            .unwrap_err()
            .is_cancelled()
    );
    assert!(!source.runtime_work.is_closed());
    if let Err(panic) = observation {
        std::panic::resume_unwind(panic);
    }
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let mut relaunched = ActionPeerRuntime::start(source.clone(), listener).await;
    source
        .update_presence(&source.signed_announce("Account role fixture", address.port()))
        .unwrap();
    relaunched.launch();
    let channel = reference
        .privacy_dial(address, &source.identity.public())
        .await
        .expect("the same Node must authenticate after its paused host is relaunched");
    assert_eq!(channel.peer_identity(), &source.identity.public());
    drop(channel);
    relaunched.stop().await;
    assert!(source.runtime_work.is_closed());
}

async fn reference_message_action(recall: bool) {
    let dir = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let owner = node(&dir.path().join("offline-owner"), &Account::generate());
    let source = node(&dir.path().join("source"), &account);
    let reference = node(&dir.path().join("reference"), &account);
    let sibling = node(&dir.path().join("sibling"), &account);
    let external = node(&dir.path().join("external"), &Account::generate());
    let genesis = Event::new(
        &owner.identity,
        new_channel_id(),
        1,
        vec![],
        1,
        1,
        EventKind::MembershipChange,
        ChannelMeta {
            name: "Reference message actions".into(),
            members: vec![
                owner.identity.public(),
                source.identity.public(),
                sibling.identity.public(),
                external.identity.public(),
            ],
            epoch: 0,
            owner: owner.user_id(),
        }
        .encode(),
    );
    let group = genesis.conversation_id;
    for target in [&source, &sibling, &external] {
        install(target, &genesis);
    }
    link(&source, &reference);
    link(&reference, &source);
    let nodes = [&source, &reference, &external, &sibling];
    let mut listeners = Vec::new();
    let mut addresses = Vec::new();
    for (name, target) in [
        ("source", &source),
        ("reference", &reference),
        ("external", &external),
        ("sibling", &sibling),
    ] {
        target
            .set_device_sync_category(SyncCategory::History, false)
            .unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        configure(target, &dir.path().join(name), address.port());
        addresses.push(address);
        listeners.push(listener);
    }
    // Authenticate A/B/C first. D has real physical membership but is not yet
    // introduced as a same-account executor, so the original send selects A.
    for left in nodes.iter().take(3) {
        for (right, address) in nodes.iter().take(3).zip(&addresses) {
            if left.user_id() != right.user_id() {
                left.roster.lock().unwrap().update(
                    &right.signed_announce("Reference action fixture", address.port()),
                    address.ip(),
                    &left.user_id(),
                );
            }
        }
        // Stabilize the signed discovery proofs used by finite public sync
        // views before the hosts start their own delivery work.
        left.cached_peer_snapshot_async().await.unwrap();
    }
    let trace: ActionTrace = Arc::new(std::sync::Mutex::new((
        std::collections::VecDeque::new(),
        0,
    )));
    let trace_started = std::time::Instant::now();
    let peer_labels: std::collections::HashMap<_, _> = [
        (source.user_id(), "source"),
        (reference.user_id(), "reference"),
        (external.user_id(), "external"),
        (sibling.user_id(), "sibling"),
    ]
    .into_iter()
    .collect();
    for (label, node) in [
        ("source", &source),
        ("reference", &reference),
        ("external", &external),
        ("sibling", &sibling),
    ] {
        let client_trace = trace.clone();
        let labels = peer_labels.clone();
        *node.account_client_test_hook.lock().unwrap() = Some(Arc::new(move |peer, event| {
            let peer = labels.get(&peer.user_id()).copied().unwrap_or("unknown");
            record_action_trace(
                &client_trace,
                trace_started,
                label,
                format!("client peer={peer} {event}"),
            );
        }));
        let trace = trace.clone();
        let labels = peer_labels.clone();
        *node.account_session_test_hook.lock().unwrap() = Some(Arc::new(move |peer, frame| {
            let trace = trace.clone();
            let peer = labels.get(&peer.user_id()).copied().unwrap_or("unknown");
            Box::pin(async move {
                use crate::node::account_sync_wire::AccountHistoryFrame;
                let event = match frame {
                    AccountHistoryFrame::DocumentsRequest { body } => {
                        crate::node::account_documents::wire::DocumentRequest::decode(&body).map(
                            |request| {
                                format!(
                                    "request from={peer} domain={:?} after={} probe={}",
                                    request.domain,
                                    request.after.is_some(),
                                    request.operation.is_some()
                                )
                            },
                        )
                    }
                    AccountHistoryFrame::DocumentHeader { body } => {
                        serde_json::from_slice::<crate::node::AccountDocumentMeta>(&body)
                            .ok()
                            .map(|meta| {
                                format!(
                                    "header to={peer} domain={:?} revision={} hash={}",
                                    meta.key.domain(),
                                    meta.revision,
                                    &hex::encode(meta.content_hash)[..12]
                                )
                            })
                    }
                    AccountHistoryFrame::DocumentsComplete { body } => {
                        serde_json::from_slice::<serde_json::Value>(&body)
                            .ok()
                            .map(|complete| {
                                format!(
                                    "complete to={peer} domain={} next={} operation={}",
                                    complete["domain"],
                                    !complete["next"].is_null(),
                                    !complete["operation"].is_null()
                                )
                            })
                    }
                    _ => None,
                };
                if let Some(event) = event {
                    record_action_trace(&trace, trace_started, label, event);
                }
            })
        }));
    }
    let mut tasks = tokio::task::JoinSet::new();
    for (label, node) in [
        ("source", source.clone()),
        ("reference", reference.clone()),
        ("sibling", sibling.clone()),
    ] {
        let trace = trace.clone();
        let mut updates = node.subscribe_account_documents();
        let writers = [source.user_id(), reference.user_id(), sibling.user_id()];
        tasks.spawn(async move {
            let mut observed = std::collections::BTreeMap::new();
            loop {
                for writer in &writers {
                    let key = crate::node::AccountDocumentKey::GroupOperation {
                        channel: hex::encode(group.as_bytes()),
                        source_device: writer.clone(),
                    };
                    if let Some(meta) = node.account_document_meta(&key) {
                        let current = (meta.revision, meta.content_hash);
                        if observed.get(writer) != Some(&current) {
                            observed.insert(writer.clone(), current);
                            record_action_trace(
                                &trace,
                                trace_started,
                                label,
                                format!(
                                    "durable operation writer={} revision={} hash={}",
                                    &writer[..8],
                                    meta.revision,
                                    &hex::encode(meta.content_hash)[..12]
                                ),
                            );
                        }
                    }
                }
                if updates.changed().await.is_err() {
                    break;
                }
            }
        });
    }
    let mut peer_runtimes = Vec::new();
    let mut external_runtime = None;
    let mut reference_launch = None;
    for (target, listener) in nodes.into_iter().zip(listeners) {
        if target.user_id() != reference.user_id() {
            let runtime = ActionPeerRuntime::start_multithreaded(target.clone(), listener).await;
            if target.user_id() == external.user_id() {
                external_runtime = Some(runtime.runtime_handle());
            }
            peer_runtimes.push(runtime);
        } else {
            let (launch, launched) = tokio::sync::oneshot::channel();
            let target = target.clone();
            tasks.spawn(async move {
                launched.await.unwrap();
                Box::pin(target.run_accept_loop(listener)).await;
            });
            reference_launch = Some(launch);
        }
    }
    for runtime in &mut peer_runtimes {
        runtime.launch();
    }
    if let Some(launch) = reference_launch {
        launch.send(()).unwrap();
    }
    let external_runtime = external_runtime.expect("the external peer owns its runtime");
    source.publish_account_group_access(&mut None);
    super::cold_account_control_setup(
        super::observe_account_fixture_condition(|| {
            super::has_account_group_operation_support(
                &reference,
                &source,
                Some(AccountGroupOperationKind::Text),
            ) && super::has_account_group_operation_support(&source, &reference, None)
        }),
        pull_reference_action_control(&reference, &source, addresses[0], group),
    )
    .await;
    assert_eq!(
        reference.account_group_access(group).unwrap().role,
        AccountGroupRole::Member
    );
    assert!(reference.channel_members(group).is_empty());

    let send_id = reference
        .new_account_group_operation_id(&account.account_id())
        .unwrap();
    let sent = reference
        .submit_account_group_text_if(
            &account.account_id(),
            send_id,
            group,
            AccountGroupTextInput {
                text: b"original account action target".to_vec(),
                reply_to: None,
                expires_at_ms: None,
                protection: None,
            },
            |commit| commit(),
        )
        .unwrap();
    assert_eq!(sent.executions[0].device_id, source.user_id());
    wait_action_fixture(
        || {
            reference
                .account_group_operation_status(&account.account_id(), send_id)
                .unwrap()
                .is_some_and(|status| {
                    status.phase == AccountGroupOperationPhase::Committed
                        && status.primary_event.is_some_and(|id| {
                            match external.history(group, 20) {
                                Ok(rows) => rows.iter().any(|row| row.id == id),
                                Err(crate::node::NodeError::Log(
                                    crate::eventlog::LogError::StaleCursor,
                                )) => false,
                                Err(error) => panic!("incoming history read failed: {error}"),
                            }
                        })
                })
        },
        "the original A-authored send and private receipt must arrive over Noise",
    )
    .await;
    let target = reference
        .account_group_operation_status(&account.account_id(), send_id)
        .unwrap()
        .unwrap()
        .primary_event
        .unwrap();
    assert!(
        reference
            .history(group, 20)
            .unwrap()
            .iter()
            .any(|row| row.id == target && row.from_me)
    );
    assert!(
        reference
            .log
            .lock()
            .unwrap()
            .get(&target)
            .unwrap()
            .is_none(),
        "History OFF must leave B with the original private send receipt, not public message history"
    );
    let original = external.log.lock().unwrap().get(&target).unwrap().unwrap();
    assert_eq!(
        original.author.ed25519_pub(),
        &source.identity.public().ed25519_pub
    );
    assert!(original.verify_integrity() && original.verify_signature());

    // The later sibling is cold even though the original author is ready.
    // Hold its real authenticated response beyond the role-page budget; this
    // delay belongs to capability setup, before any Recall is admitted.
    let sibling_control_release = recall.then(|| Arc::new(tokio::sync::Semaphore::new(0)));
    let _release_on_drop = sibling_control_release
        .as_ref()
        .map(|release| ReleaseActionControlOnDrop(release.clone()));
    if let Some(release) = &sibling_control_release {
        let previous = sibling.account_session_test_hook.lock().unwrap().clone();
        let (arrived, held) = tokio::sync::oneshot::channel();
        let arrived = Arc::new(Mutex::new(Some(arrived)));
        let expected_reference = reference.identity.public();
        *sibling.account_session_test_hook.lock().unwrap() = Some(Arc::new({
            let release = release.clone();
            move |peer, frame| {
                let previous = previous.clone();
                let release = release.clone();
                let arrived = arrived.clone();
                let expected_reference = expected_reference.clone();
                Box::pin(async move {
                    if let Some(previous) = previous {
                        previous(peer.clone(), frame.clone()).await;
                    }
                    if peer != expected_reference {
                        return;
                    }
                    let crate::node::account_sync_wire::AccountHistoryFrame::DocumentsRequest {
                        body,
                    } = frame
                    else {
                        return;
                    };
                    let request =
                        crate::node::account_documents::wire::DocumentRequest::decode(&body)
                            .expect("authenticated sibling control request must decode");
                    if request.domain == AccountDocumentDomain::GroupControl {
                        if let Some(arrived) = arrived.lock().unwrap().take() {
                            let _ = arrived.send(());
                        }
                        let _ = release.acquire().await;
                    }
                })
            }
        }));
        let release = release.clone();
        tasks.spawn(async move {
            super::cold_account_setup(held)
                .await
                .expect("the later sibling must enter its real cold capability hold")
                .unwrap();
            tokio::time::sleep(std::time::Duration::from_secs(4)).await;
            release.close();
        });
    }

    // Introduce an independently capable same-account physical executor only
    // after A's original provenance is fixed. These are real device certificates
    // and authenticated operation support, with no synthetic membership grants.
    for left in [&source, &reference, &sibling] {
        for right in [&source, &reference, &sibling] {
            if left.user_id() != right.user_id() {
                link(left, right);
            }
        }
    }
    for left in nodes {
        for (right, address) in nodes.into_iter().zip(&addresses) {
            if left.user_id() != right.user_id() {
                left.roster.lock().unwrap().update(
                    &right.signed_announce("Capable sibling", address.port()),
                    address.ip(),
                    &left.user_id(),
                );
            }
        }
    }
    // Introducing D changes the proof set on both sides of the later pull.
    // Finish all roster updates before yielding to the active hosts.
    for node in nodes {
        node.cached_peer_snapshot_async().await.unwrap();
    }
    sibling.publish_account_group_access(&mut None);
    let kind = if recall {
        AccountGroupOperationKind::Recall
    } else {
        AccountGroupOperationKind::Reaction
    };
    super::cold_account_control_setup(
        super::observe_account_fixture_condition(|| {
            super::has_account_group_operation_support(&reference, &sibling, Some(kind))
                && super::has_account_group_operation_support(&sibling, &reference, None)
        }),
        pull_reference_action_control(&reference, &sibling, addresses[3], group),
    )
    .await;
    if let Some(release) = &sibling_control_release {
        assert!(
            release.is_closed(),
            "the later sibling must finish cold setup before its role qualifies"
        );
    }
    let executors = [source.identity.public(), sibling.identity.public()];
    let turns = if recall { 1 } else { 2 };
    let mut effect_ids = Vec::new();
    for turn in 0..turns {
        let operation = if recall {
            AccountGroupOperation::Recall { target }
        } else {
            AccountGroupOperation::React {
                target,
                emoji: "👍".into(),
                remove: turn == 1,
            }
        };
        let id = reference
            .new_account_group_operation_id(&account.account_id())
            .unwrap();
        // Establish A's add first, then make A unavailable for later React
        // actions. D's remove must address the same logical account
        // reaction while preserving each original physical event author.
        // Recall still pins A even when D is more ready.
        let held_device = if recall || turn > 0 {
            source.user_id()
        } else {
            sibling.user_id()
        };
        if turn == 1 {
            // A failed GroupControl refresh can retire A after its committed
            // add. Exercise that gap even when both hosts remain healthy.
            reference
                .group_operation_versions
                .lock()
                .unwrap()
                .remove(&held_device);
        }
        // A previous receipt does not keep either capability current while
        // the public effect crosses Noise. Requalify both before masking one
        // kind synchronously. Only the receiver's real worker can restore it.
        let mut requested = [false; 2];
        wait_action_fixture(
            || {
                let mut ready = true;
                for (peer, requested) in executors.iter().zip(&mut requested) {
                    if !reference.account_group_operation_ready_for(peer, kind) {
                        ready = false;
                        if !*requested {
                            reference.request_sibling_pull_for_test(peer);
                            *requested = true;
                        }
                    }
                }
                if !ready {
                    return false;
                }
                let access = reference.account_group_access(group).unwrap();
                executors.iter().all(|peer| {
                    access.sources.iter().any(|candidate| {
                        candidate.device == *peer
                            && matches!(&candidate.execution, AccountGroupExecution::ViaDevice(device) if device == peer)
                    })
                })
            },
            "both physical executors must have current authenticated action support before admission",
        )
        .await;
        let original_kinds = {
            let mut support = reference.group_operation_versions.lock().unwrap();
            let selected = support
                .get_mut(&held_device)
                .expect("the qualified capability must survive synchronous admission setup");
            let original = selected.kinds;
            selected.kinds &= !kind.capability_bit();
            original
        };
        let admitted = reference
            .submit_account_group_operation(&account.account_id(), id, group, operation.clone())
            .unwrap();
        reference
            .group_operation_versions
            .lock()
            .unwrap()
            .get_mut(&held_device)
            .unwrap()
            .kinds = original_kinds;
        assert_eq!(
            admitted.executions[0].device_id,
            if recall || turn == 0 {
                source.user_id()
            } else {
                sibling.user_id()
            },
            "React must switch to capable D; Recall must retain original author A"
        );
        record_action_trace(
            &trace,
            trace_started,
            "reference",
            format!("admitted turn={turn}"),
        );
        let mut observed_phases = [false; 3];
        let receipt_deadline =
            tokio::time::Instant::now() + super::FUNCTIONAL_ACCOUNT_CONVERGENCE_BUDGET;
        wait_action_fixture_diagnosed(
            || {
                for (index, label, ready) in [
                    (0, "source", (if recall || turn == 0 { &source } else { &sibling })
                        .account_group_operation_status(&account.account_id(), id).unwrap()
                        .is_some_and(|status| status.phase == AccountGroupOperationPhase::Committed)),
                    (1, "reference", reference.account_group_operation_status(&account.account_id(), id).unwrap()
                        .is_some_and(|status| status.phase == AccountGroupOperationPhase::Committed)),
                    (2, "external", (if recall || turn == 0 { &source } else { &sibling })
                        .account_group_operation_status(&account.account_id(), id).unwrap()
                        .and_then(|status| status.primary_event).is_some_and(|event| external.log.lock().unwrap().get(&event).unwrap().is_some())),
                ] {
                    if ready && !observed_phases[index] {
                        observed_phases[index] = true;
                        record_action_trace(&trace, trace_started, label, format!("committed_or_effect turn={turn}"));
                    }
                }
                reference
                    .account_group_operation_status(&account.account_id(), id)
                    .unwrap()
                    .is_some_and(|status| {
                        status.phase == AccountGroupOperationPhase::Committed
                            && status.primary_event.is_some()
                            && (if recall || turn == 0 { &source } else { &sibling })
                                .account_group_operation_status(&account.account_id(), id).unwrap()
                                .is_some_and(|original| original.phase == AccountGroupOperationPhase::Committed
                                    && original.primary_event == status.primary_event
                                    && original.committed_events == status.committed_events)
                    })
            },
            || {
                eprintln!("action propagation trace (before-write frame hooks; durable events are committed): {:?}", trace.lock().unwrap());
                let selected = if recall || turn == 0 { &source } else { &sibling };
                if selected.account_group_operation_status(&account.account_id(), id).unwrap()
                    .is_some_and(|status| status.phase == AccountGroupOperationPhase::Committed) {
                    "private action receipt: committed source result has not reached the requester"
                } else {
                    "private action receipt: selected source has not committed the original intent"
                }
            },
        )
        .await;
        eprintln!(
            "action client sample turn={turn}: {:?}",
            trace
                .lock()
                .unwrap()
                .0
                .iter()
                .filter(|(_, _, event)| event.contains("client peer=")
                    && (event.contains("page_end") || event.contains("negotiation_end")))
                .rev()
                .take(12)
                .collect::<Vec<_>>()
        );
        eprintln!(
            "action propagation timing turn={turn}: {:?}",
            trace
                .lock()
                .unwrap()
                .0
                .iter()
                .filter(|(_, _, event)| event.starts_with("admitted")
                    || event.starts_with("committed_or_effect"))
                .collect::<Vec<_>>()
        );
        let status = reference
            .account_group_operation_status(&account.account_id(), id)
            .unwrap()
            .unwrap();
        let effect_id = status.primary_event.unwrap();
        let selected = if recall || turn == 0 {
            &source
        } else {
            &sibling
        };
        let private_effect = reference
            .account_group_operation_inputs()
            .into_iter()
            .flat_map(|(_, _, frame)| frame.projection.results)
            .find(|result| result.reference.id == id)
            .and_then(|result| result.message_event)
            .expect("private Committed must retain its exact signed original effect");
        assert_eq!(private_effect.id, effect_id);
        assert!(private_effect.verify_integrity() && private_effect.verify_signature());
        assert_eq!(
            private_effect.author.ed25519_pub(),
            &selected.identity.public().ed25519_pub
        );
        assert!(
            selected
                .log
                .lock()
                .unwrap()
                .get(&effect_id)
                .unwrap()
                .is_some(),
            "the selected executor must retain the committed public effect before the pull"
        );
        if recall {
            assert!(
                reference
                    .recalls
                    .lock()
                    .unwrap()
                    .targets(&group)
                    .contains(&target),
                "private Recall must be durable before any explicit public sync"
            );
            assert!(
                reference
                    .history(group, 20)
                    .unwrap()
                    .iter()
                    .any(|row| row.id == target && row.recalled)
            );
        } else {
            assert!(
                reference
                    .my_dm_reactions
                    .lock()
                    .unwrap()
                    .channel_entries(group)
                    .iter()
                    .any(
                        |(author, saved, _, _)| *author == selected.identity.public()
                            && *saved == effect_id
                    ),
                "private reaction provenance must be durable before any explicit public sync"
            );
        }
        // Private commitment is independent of optional history and background
        // public fanout. Exercise authenticated public receipt as its own seam;
        // never install the source event or plaintext directly in the receiver.
        let observing = external.clone();
        let selected_public = selected.identity.public();
        let receipt_trace = trace.clone();
        let executor = selected.clone();
        let public_receipt = async move {
            let peer = observing.routing_peer(&selected_public.user_id()).unwrap();
            assert_eq!(peer.public, selected_public);
            let mut connection = observing
                .privacy_sync_dial(peer.addr, &peer.public)
                .await
                .unwrap_or_else(|error| {
                    eprintln!(
                        "public action receipt authentication failed turn={turn} external_capacity={:?} executor_capacity={:?} trace={:?}",
                        observing.sessions.test_capacity_snapshot(),
                        executor.sessions.test_capacity_snapshot(),
                        receipt_trace.lock().unwrap()
                    );
                    panic!(
                        "the accepted external member must authenticate the original executor: {error:?}"
                    );
                });
            let store = observing.pull_sync_store(connection.peer_identity());
            // This fixture owns the requester just like the production pull:
            // a received channel control needs reception dispatch even when
            // this round wins the race against the executor's public fanout.
            let reception = observing
                .request_reception_scope(&store, &connection)
                .expect("the external runtime must admit its public action reception");
            super::super::super::session::request_round(&mut connection, &store, group)
                .await
                .expect("the normal authorized public sync must deliver the original event");
            reception.dispatch();
            drop(reception);
            drop(store);
            observing.recycle_sync_channel(connection);
        };
        external_runtime.spawn(public_receipt).await.unwrap();
        effect_ids.push(effect_id);
        assert_eq!(status.id, id);
        assert_eq!(status.committed_events, vec![effect_id]);
        // A successful round can race the executor's existing fanout. Observe
        // durable receipt of this exact effect within the same turn budget,
        // without another pull or copying the private result into the log.
        let effect = tokio::time::timeout_at(receipt_deadline, async {
            loop {
                if let Some(effect) = external.log.lock().unwrap().get(&effect_id).unwrap() {
                    break effect;
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap_or_else(|_| {
            panic!("external member did not receive the signed effect for turn {turn}")
        });
        assert!(effect.verify_integrity() && effect.verify_signature());
        assert_eq!(
            effect.kind,
            if recall {
                EventKind::Delete
            } else {
                EventKind::React
            }
        );
        let sealed = crate::node::channel::SealedPayload::decode(&effect.ciphertext).unwrap();
        let executor = if effect.author.ed25519_pub() == &source.identity.public().ed25519_pub {
            &source
        } else {
            assert_eq!(
                effect.author.ed25519_pub(),
                &sibling.identity.public().ed25519_pub
            );
            &sibling
        };
        let plaintext = sealed
            .open(&external.identity, &executor.identity.public().x25519_pub)
            .unwrap();
        if recall {
            assert_eq!(effect.author, original.author);
            assert_eq!(
                crate::node::recall::DeletePayload::decode(&plaintext)
                    .unwrap()
                    .target,
                target
            );
            wait_action_fixture(
                || match external.history(group, 20) {
                    Ok(rows) => rows.iter().any(|row| row.id == target && row.recalled),
                    Err(NodeError::Log(crate::eventlog::LogError::StaleCursor)) => false,
                    Err(error) => panic!("external recall history failed: {error}"),
                },
                "the authenticated public recall must finish its bounded projection",
            )
            .await;
            assert!(
                reference
                    .recalls
                    .lock()
                    .unwrap()
                    .targets(&group)
                    .contains(&target),
                "the committed explicit Recall must durably project privately on B with optional History OFF"
            );
            assert!(
                reference
                    .history(group, 20)
                    .unwrap()
                    .iter()
                    .any(|row| row.id == target && row.recalled)
            );
        } else {
            let payload = crate::node::reaction::ReactionPayload::decode(&plaintext).unwrap();
            assert_eq!(payload.target, target);
            assert_eq!(payload.emoji, "👍");
            assert_eq!(payload.remove, turn == 1);
            let external_views = external.reactions(group).unwrap();
            let private_views = reference.reactions(group).unwrap();
            if turn == 0 {
                assert!(
                    external_views
                        .iter()
                        .any(|row| row.target == target.to_hex()
                            && row.emoji == "👍"
                            && row.who.len() == 1),
                    "the original A add must count as one logical reaction"
                );
                assert!(
                    private_views.iter().any(|row| row.target == target.to_hex()
                        && row.emoji == "👍"
                        && row.who.len() == 1),
                    "the requester must reduce certified source authors by their authenticated account"
                );
            } else {
                assert!(
                    external_views
                        .iter()
                        .all(|row| row.target != target.to_hex() || row.emoji != "👍")
                );
                assert!(
                    private_views
                        .iter()
                        .all(|row| row.target != target.to_hex() || row.emoji != "👍")
                );
            }
            let rows = reference
                .my_dm_reactions
                .lock()
                .unwrap()
                .channel_entries(group);
            assert!(
                rows.iter().any(|(author, saved_id, _, saved)| *author
                    == executor.identity.public()
                    && *saved_id == effect_id
                    && *saved == payload),
                "terminal adoption must retain the exact original effect in the durable channel projection"
            );
            if turn > 0 {
                assert_eq!(
                    rows.len(),
                    2,
                    "account reduction must retain A and D physical provenance"
                );
                assert!(rows.iter().any(|(author, saved_id, _, saved)| *author
                    == source.identity.public()
                    && *saved_id == effect_ids[0]
                    && !saved.remove));
                assert!(rows.iter().any(|(author, saved_id, _, saved)| *author
                    == sibling.identity.public()
                    && *saved_id == effect_id
                    && saved.remove == (turn == 1)));
            }
        }
        assert_eq!(
            reference
                .submit_account_group_operation(&account.account_id(), id, group, operation)
                .unwrap(),
            status
        );
        assert!(reference.channel_members(group).is_empty());
        assert!(
            reference
                .log
                .lock()
                .unwrap()
                .get(&effect_id)
                .unwrap()
                .is_none(),
            "private action results must not install public history or physical membership on B"
        );
    }
    for holder in [&source, &sibling, &external] {
        let log = holder.log.lock().unwrap();
        for effect_id in &effect_ids {
            let count = log
                .events(&group)
                .unwrap()
                .into_iter()
                .filter(|event| event.id == *effect_id)
                .count();
            if holder.user_id() == external.user_id()
                || holder.user_id() == source.user_id() && recall
            {
                assert_eq!(
                    count, 1,
                    "same original operation retries must not duplicate public effects"
                );
            } else {
                assert!(count <= 1);
            }
        }
    }
    reference.runtime_work.close();
    tasks.shutdown().await;
    reference.sessions.clear();
    reference.runtime_work.drain().await;
    for runtime in peer_runtimes {
        runtime.stop().await;
    }
}

// Admission temporarily overrides cached support without awaiting. A single
// runtime thread keeps live capability responses from replacing that override
// between cache mutation and synchronous executor selection.
#[tokio::test]
async fn reference_member_reacts_over_noise_with_private_projection_and_history_off() {
    reference_message_action(false).await;
}

#[tokio::test]
async fn reference_member_recall_pins_original_author_over_ready_sibling_with_history_off() {
    reference_message_action(true).await;
}

#[tokio::test]
async fn cold_reference_send_preserves_the_host_proof_and_requires_its_wake_ack() {
    let dir = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let source = node(&dir.path().join("source"), &account);
    let target = node(&dir.path().join("target"), &account);
    link(&source, &target);
    link(&target, &source);
    let address: std::net::SocketAddr = "127.0.0.1:45001".parse().unwrap();
    let announced = source.signed_announce("Configured host", address.port());
    source
        .configure_privacy(
            &dir.path().join("source"),
            "pw",
            &announced,
            Arc::new(crate::discovery::DiscoveryVisibility::default()),
        )
        .unwrap();
    configure(&target, &dir.path().join("target"), 9);
    advertise_configured_peer(&target, &source, address);
    target.cached_peer_snapshot_async().await.unwrap();
    assert!(target.historical_author(&announced.ed25519_pub).as_ref() == Some(&announced));
    assert!(configured_announcement(&source, 45002).is_none());
    let peer = reference_control_peer(&target, &source, address);
    target.cached_peer_snapshot_async().await.unwrap();
    let revision = || {
        target
            .privacy
            .state
            .read()
            .unwrap()
            .as_ref()
            .unwrap()
            .proofs
            .revision()
    };
    let cached = revision();
    target
        .remember_peer(&peer.public, Some(&announced), address.ip())
        .unwrap();
    assert_eq!(
        revision(),
        cached,
        "authentication must not rewrite the discovery proof"
    );
    let alternate = reference_control_announcement(&source, 45002);
    assert!(alternate.verify() && alternate.tcp_port == 45002 && alternate.public() == peer.public);

    let member = node(&dir.path().join("member"), &account);
    let other = member.identity.public();
    let pair = ColdReferencePair::install(&target, &source);
    let member_pair = ColdReferencePair::install(&member, &source);
    target.trace_account_client(&other, || "wake_send_ack revision=1".into());
    target.trace_account_client(&peer.public, || "wake_send_begin revision=1".into());
    target.trace_account_client(&peer.public, || "wake_received revision=1".into());
    target.trace_account_client(&peer.public, || "wake_send_ack revision=0".into());
    target.trace_account_client(&peer.public, || "wake_send_ack revision=invalid".into());
    assert_eq!(pair.acknowledgements(), [false, false]);
    target.trace_account_client(&peer.public, || "wake_send_ack revision=1".into());
    assert_eq!(pair.acknowledgements(), [true, false]);
    // A shared owner must qualify each requester independently.
    source.trace_account_client(&other, || "wake_send_ack revision=1".into());
    assert_eq!(member_pair.acknowledgements(), [false, true]);
    member.trace_account_client(&peer.public, || "wake_send_ack revision=1".into());
    assert!(member_pair.ready());
    source.trace_account_client(&target.identity.public(), || {
        "wake_received revision=1".into()
    });
    assert!(!pair.ready());
    source.trace_account_client(&target.identity.public(), || {
        "wake_send_ack revision=2".into()
    });
    assert!(pair.ready());
}

#[tokio::test]
async fn cold_inbound_control_proves_capabilities_before_the_warm_role_clock() {
    use futures_util::FutureExt;
    use std::{future::Future, panic::AssertUnwindSafe, task::Poll};
    let dir = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let source = node(&dir.path().join("source"), &account);
    let target = node(&dir.path().join("target"), &account);
    link(&source, &target);
    link(&target, &source);
    let group = source
        .create_channel("Cold inbound role", vec![])
        .await
        .unwrap();
    source.publish_account_group_access_for(group);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    configure(&source, &dir.path().join("source"), address.port());
    let release = Arc::new(tokio::sync::Semaphore::new(0));
    let _release = ReleaseActionControlOnDrop(release.clone());
    let server_ready = Arc::new(tokio::sync::Notify::new());
    let client_ready = Arc::new(tokio::sync::Notify::new());
    let requests = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    *source.account_session_test_hook.lock().unwrap() = Some(Arc::new({
        let exact = target.identity.public();
        let ready = server_ready.clone();
        let release = release.clone();
        let requests = requests.clone();
        move |peer, frame| {
            let exact = exact.clone();
            let ready = ready.clone();
            let release = release.clone();
            let requests = requests.clone();
            Box::pin(async move {
                if peer == exact
                    && matches!(frame, crate::node::account_sync_wire::AccountHistoryFrame::DocumentsRequest { ref body }
                        if crate::node::account_documents::wire::DocumentRequest::decode(body)
                            .is_some_and(|request| request.domain == AccountDocumentDomain::GroupControl))
                {
                    requests.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    ready.notify_one();
                    let _ = release.acquire().await;
                }
            })
        }
    }));
    *target.account_document_read_test_hook.lock().unwrap() = Some(Arc::new({
        let exact = source.identity.public();
        let ready = client_ready.clone();
        move |peer, request| {
            let exact = exact.clone();
            let ready = ready.clone();
            Box::pin(async move {
                if peer == exact && request.domain == AccountDocumentDomain::GroupControl {
                    ready.notify_one();
                }
            })
        }
    }));
    let server = inbound_server(source.clone(), listener);
    let attempt =
        AssertUnwindSafe(pull_group_control(&target, &source, address, group)).catch_unwind();
    tokio::pin!(attempt);
    let early = super::cold_account_setup(async {
        tokio::select! {
            result = &mut attempt => Some(result),
            _ = async { server_ready.notified().await; client_ready.notified().await; } => None,
        }
    })
    .await
    .expect("both real authenticated Ready owners must reach cold preparation");
    let (pending_after_stimulus, outcome) = if let Some(result) = early {
        (false, result)
    } else {
        tokio::time::pause();
        // Explicitly cross the existing warm 3s budget while the genuine first
        // response is withheld, still below the unchanged production read clock.
        tokio::time::advance(std::time::Duration::from_secs(4)).await;
        let observed = std::future::poll_fn(|cx| Poll::Ready(attempt.as_mut().poll(cx))).await;
        tokio::time::resume();
        release.close();
        match observed {
            Poll::Pending => (true, attempt.await),
            Poll::Ready(result) => (false, result),
        }
    };
    release.close();
    let before = requests.load(std::sync::atomic::Ordering::SeqCst);
    let repeated = if outcome.is_ok() {
        Some(
            AssertUnwindSafe(pull_group_control(&target, &source, address, group))
                .catch_unwind()
                .await,
        )
    } else {
        None
    };
    let after = requests.load(std::sync::atomic::Ordering::SeqCst);
    *target.account_document_read_test_hook.lock().unwrap() = None;
    *source.account_session_test_hook.lock().unwrap() = None;
    source.runtime_work.close();
    target.runtime_work.close();
    server.abort();
    let _ = server.await;
    super::cold_account_setup(async {
        source.runtime_work.drain().await;
        target.runtime_work.drain().await;
    })
    .await
    .expect("the inbound role fixture must retire its actual work");
    assert!(
        repeated.is_some_and(|outcome| outcome.is_ok()),
        "the genuinely warm source must remain ready"
    );
    assert_eq!(
        before, after,
        "proven exact capabilities and role need no additional RPC"
    );
    assert!(
        pending_after_stimulus,
        "the first authenticated response belongs to cold setup, not the warm role clock"
    );
    assert!(
        outcome.is_ok(),
        "real cold capabilities and the exact signed role must complete after release"
    );
    assert_eq!(
        target.account_group_access(group).unwrap().role,
        AccountGroupRole::Owner
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn role_bootstrap_returns_when_the_authenticated_source_row_is_durable_before_a_held_tail() {
    use crate::node::{AccountDocumentKey, account_documents::sync::DocumentSyncCursor};
    use std::sync::atomic::{AtomicUsize, Ordering};
    let dir = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let source = node(&dir.path().join("source"), &account);
    let target = node(&dir.path().join("target"), &account);
    link(&source, &target);
    link(&target, &source);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    configure(&source, &dir.path().join("source"), address.port());
    target.roster.lock().unwrap().update(
        &source.signed_announce("Role bootstrap", address.port()),
        address.ip(),
        &target.user_id(),
    );
    // This fixture isolates one immutable authenticated page, not autonomous
    // account publication while the page is deliberately held.
    let server = inbound_server(source.clone(), listener);
    let peer = target.routing_peer(&source.user_id()).unwrap();
    // A prior complete, authenticated page proves this exact source's protocol.
    // A first-ever incomplete capability response must never qualify instead.
    target
        .pull_account_documents_page(&peer, &mut DocumentSyncCursor::control())
        .await
        .unwrap();
    assert!(
        target
            .account_group_versions
            .lock()
            .unwrap()
            .get(&source.user_id())
            .is_some_and(|support| support.public == source.identity.public())
    );
    let first = source
        .create_channel("First valid role", vec![])
        .await
        .unwrap();
    let second = source
        .create_channel("Unrelated page tail", vec![])
        .await
        .unwrap();
    // The requested role is emitted first; only an unrelated tail is held.
    let group = if first.as_bytes() < second.as_bytes() {
        first
    } else {
        second
    };
    source.publish_account_group_access(&mut None);
    let release = Arc::new(tokio::sync::Semaphore::new(0));
    let (arrived, held) = tokio::sync::oneshot::channel();
    let arrived = Arc::new(Mutex::new(Some(arrived)));
    let headers = Arc::new(AtomicUsize::new(0));
    let expected = target.identity.public();
    *source.account_session_test_hook.lock().unwrap() = Some(Arc::new({
        let release = release.clone();
        move |peer, frame| {
            let release = release.clone();
            let arrived = arrived.clone();
            let headers = headers.clone();
            let expected = expected.clone();
            Box::pin(async move {
                if peer != expected {
                    return;
                }
                let crate::node::account_sync_wire::AccountHistoryFrame::DocumentHeader { body } =
                    frame
                else {
                    return;
                };
                let meta: crate::node::AccountDocumentMeta = serde_json::from_slice(&body).unwrap();
                if matches!(meta.key, AccountDocumentKey::GroupControl { .. })
                    && headers.fetch_add(1, Ordering::SeqCst) == 1
                {
                    if let Some(signal) = arrived.lock().unwrap().take() {
                        let _ = signal.send(());
                    }
                    let _ = release.acquire().await;
                }
            })
        }
    }));
    let pulling = {
        let source = source.clone();
        let target = target.clone();
        tokio::spawn(async move {
            pull_reference_action_control(&target, &source, address, group).await;
        })
    };
    tokio::time::timeout(std::time::Duration::from_secs(3), held)
        .await
        .unwrap()
        .unwrap();
    let wanted = tokio::time::timeout(std::time::Duration::from_secs(3), async {
        loop {
            if target
                .account_documents(AccountDocumentDomain::GroupControl, None, 64)
                .unwrap()
                .items
                .iter()
                .any(|meta| {
                    meta.key
                        == AccountDocumentKey::GroupControl {
                            channel: hex::encode(group.as_bytes()),
                            source_device: source.user_id(),
                        }
                        && source.account_document_meta(&meta.key).as_ref() == Some(meta)
                })
            {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await;
    let completed_while_tail_held = pulling.await;
    release.close();
    source.runtime_work.close();
    server.abort();
    let _ = server.await;
    source.runtime_work.drain().await;
    assert!(
        wanted.is_ok(),
        "the exact signed source role must already be durable"
    );
    assert!(
        completed_while_tail_held.is_ok(),
        "an unrelated page tail must not hide an already durable authenticated source role"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn role_bootstrap_refreshes_the_requested_group_after_a_real_owner_transfer() {
    let dir = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let source = node(&dir.path().join("source"), &account);
    let target = node(&dir.path().join("target"), &account);
    let external = node(&dir.path().join("external"), &Account::generate());
    link(&source, &target);
    link(&target, &source);
    let desired = legacy_group(&source, &external);
    let unrelated = legacy_group(&source, &external);
    for genesis in [&desired, &unrelated] {
        install(&source, genesis);
    }
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    configure(&source, &dir.path().join("source"), address.port());
    source.publish_account_group_access(&mut None);
    let server = inbound_server(source.clone(), listener);
    let group = desired.conversation_id;
    pull_group_control(&target, &source, address, group).await;
    assert_eq!(
        target.account_group_access(group).unwrap().role,
        AccountGroupRole::Owner
    );
    let other_key = crate::node::AccountDocumentKey::GroupControl {
        channel: hex::encode(unrelated.conversation_id.as_bytes()),
        source_device: source.user_id(),
    };
    assert_eq!(
        target.account_document_meta(&other_key),
        source.account_document_meta(&other_key)
    );
    source
        .append_event(
            group,
            EventKind::ChannelOwnerTransfer,
            external.user_id().into_bytes(),
        )
        .unwrap();
    source.process_channel(group);
    settle_group_metadata(&source, group);
    source.publish_account_group_access_for(group);
    assert_eq!(
        source.account_group_access(group).unwrap().role,
        AccountGroupRole::Member
    );
    // This other group remains fresh. It must not make the stale desired group
    // qualify, nor can the previously authenticated Owner row qualify itself.
    assert_eq!(
        target.account_document_meta(&other_key),
        source.account_document_meta(&other_key)
    );
    pull_reference_action_control(&target, &source, address, group).await;
    let role = target.account_group_access(group).unwrap().role;
    source.runtime_work.close();
    server.abort();
    let _ = server.await;
    source.runtime_work.drain().await;
    assert_eq!(
        role,
        AccountGroupRole::Member,
        "bootstrap must import the current signed head for the requested group"
    );
}

#[tokio::test]
async fn role_bootstrap_keeps_its_entry_snapshot_when_source_publication_advances_over_noise() {
    use crate::node::AccountDocumentKey;
    use crate::node::account_documents::sync::DocumentSyncCursor;
    use crate::node::account_sync_wire::AccountHistoryFrame;
    use std::sync::atomic::{AtomicBool, Ordering};
    let dir = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let first = node(&dir.path().join("first"), &account);
    let second = node(&dir.path().join("second"), &account);
    // The wanted source row precedes the unrelated signed member row in the
    // existing key order, so the held tail cannot hide a missing wanted body.
    let (source, member) = if first.user_id() < second.user_id() {
        (first, second)
    } else {
        (second, first)
    };
    let target = node(&dir.path().join("target"), &account);
    for left in [&source, &member, &target] {
        for right in [&source, &member, &target] {
            if left.user_id() != right.user_id() {
                link(left, right);
            }
        }
    }
    let mut servers = Vec::new();
    let mut addresses = Vec::new();
    for (name, node) in [("source-privacy", &source), ("member-privacy", &member)] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        std::fs::create_dir_all(dir.path().join(name)).unwrap();
        configure(node, &dir.path().join(name), address.port());
        addresses.push(address);
        servers.push(inbound_server(node.clone(), listener));
    }
    for (left, right, address) in [
        (&target, &source, addresses[0]),
        (&source, &member, addresses[1]),
    ] {
        left.roster.lock().unwrap().update(
            &right.signed_announce("Snapshot bootstrap", address.port()),
            address.ip(),
            &left.user_id(),
        );
    }
    let peer = target.routing_peer(&source.user_id()).unwrap();
    target
        .pull_account_documents_page(&peer, &mut DocumentSyncCursor::control())
        .await
        .unwrap();
    let genesis = legacy_group(&source, &member);
    let group = genesis.conversation_id;
    install(&source, &genesis);
    install(&member, &genesis);
    source.publish_account_group_access_for(group);
    member.publish_account_group_access_for(group);
    let key = AccountDocumentKey::GroupControl {
        channel: hex::encode(group.as_bytes()),
        source_device: source.user_id(),
    };
    let entry = source.account_document_meta(&key).unwrap();
    let member_peer = source.routing_peer(&member.user_id()).unwrap();
    // Newly learned, real source knowledge will legitimately grow the owner's
    // signed head; it is not claimed to be an ACK-only publication.
    source
        .pull_account_documents_page(&member_peer, &mut DocumentSyncCursor::control())
        .await
        .unwrap();
    assert_eq!(source.account_document_meta(&key).as_ref(), Some(&entry));
    let release = Arc::new(tokio::sync::Semaphore::new(0));
    let (arrived, held) = tokio::sync::oneshot::channel();
    let arrived = Arc::new(Mutex::new(Some(arrived)));
    let advanced = Arc::new(AtomicBool::new(false));
    *source.account_session_test_hook.lock().unwrap() = Some(Arc::new({
        let source = source.clone();
        let release = release.clone();
        let target_public = target.identity.public();
        let advanced = advanced.clone();
        move |peer, frame| {
            let source = source.clone();
            let release = release.clone();
            let arrived = arrived.clone();
            let advanced = advanced.clone();
            let target_public = target_public.clone();
            Box::pin(async move {
                if peer != target_public {
                    return;
                }
                let AccountHistoryFrame::DocumentHeader { body } = frame else {
                    return;
                };
                let meta: crate::node::AccountDocumentMeta = serde_json::from_slice(&body).unwrap();
                let AccountDocumentKey::GroupControl { source_device, .. } = meta.key else {
                    return;
                };
                if source_device == source.user_id() && !advanced.swap(true, Ordering::SeqCst) {
                    // Metadata and its matching signed body were selected before
                    // this hook; advance the live publisher after helper entry.
                    source.publish_account_group_access_for(group);
                } else if source_device != source.user_id() {
                    let signal = arrived.lock().unwrap().take();
                    if let Some(signal) = signal {
                        let _ = signal.send(());
                        let _ = release.acquire().await;
                    }
                }
            })
        }
    }));
    let pulling = {
        let source = source.clone();
        let target = target.clone();
        let address = addresses[0];
        tokio::spawn(async move {
            pull_reference_action_control(&target, &source, address, group).await;
        })
    };
    let tail_held = tokio::time::timeout(std::time::Duration::from_secs(3), held).await;
    let completed = pulling.await;
    let current = source.account_document_meta(&key).unwrap();
    let imported = target.account_document_meta(&key);
    release.close();
    *source.account_session_test_hook.lock().unwrap() = None;
    for server in servers {
        server.abort();
        let _ = server.await;
    }
    for node in [&source, &member, &target] {
        node.runtime_work.close();
        node.runtime_work.drain().await;
    }
    assert!(
        tail_held.is_ok(),
        "the newer publication must remain behind a real authenticated held tail"
    );
    assert!(advanced.load(Ordering::SeqCst));
    assert!(
        current.revision > entry.revision,
        "the real publisher must advance after helper entry"
    );
    assert_eq!(
        imported.as_ref(),
        Some(&entry),
        "the exact entry snapshot is already durable"
    );
    assert!(
        completed.is_ok(),
        "a future publication cannot move an already satisfied source snapshot barrier"
    );
}

#[test]
fn role_snapshot_floor_pins_first_live_head_and_rejects_conflicting_metadata() {
    use crate::node::AccountDocumentKey;
    let dir = tempfile::tempdir().unwrap();
    let source = node(&dir.path().join("source"), &Account::generate());
    let member = node(&dir.path().join("member"), &Account::generate());
    let genesis = legacy_group(&source, &member);
    install(&source, &genesis);
    source.publish_account_group_access_for(genesis.conversation_id);
    let writer = source.user_id();
    let key = AccountDocumentKey::GroupControl {
        channel: hex::encode(genesis.conversation_id.as_bytes()),
        source_device: writer.clone(),
    };
    let initial = source.account_document_meta(&key).unwrap();
    // This pure ordering guard never admits records. Real signed-body and
    // current-binding validation remains exercised by the Noise fixtures.
    let meta = |revision, payload: &[u8], tombstone| {
        let mut value = initial.clone();
        value.revision = revision;
        value.content_hash = crate::node::account_documents::content_hash(payload);
        value.content_len = payload.len() as u32;
        value.tombstone = tombstone;
        value
    };
    let newer = meta(2, b"later signed role", false);
    let mut diagnosis = RoleBootstrapDiagnostics::default();
    diagnosis.pin_first_source(None);
    diagnosis.pin_first_source(Some(&meta(1, b"", true)));
    assert!(diagnosis.source_floor.is_none());
    diagnosis.pin_first_source(Some(&initial));
    diagnosis.pin_first_source(Some(&newer));
    assert_eq!(diagnosis.source_floor.as_ref(), Some(&initial));
    assert!(role_metadata_reaches_snapshot(&initial, &initial));
    assert!(role_metadata_reaches_snapshot(&newer, &initial));
    assert!(!role_metadata_reaches_snapshot(
        &meta(0, b"old", false),
        &initial
    ));
    assert!(!role_metadata_reaches_snapshot(
        &meta(1, b"same revision fork", false),
        &initial
    ));
    assert!(!role_metadata_reaches_snapshot(
        &meta(2, b"", true),
        &initial
    ));
    let mut wrong_group = newer.clone();
    wrong_group.key = AccountDocumentKey::GroupControl {
        channel: hex::encode(new_channel_id().as_bytes()),
        source_device: writer,
    };
    assert!(!role_metadata_reaches_snapshot(&wrong_group, &initial));
}
