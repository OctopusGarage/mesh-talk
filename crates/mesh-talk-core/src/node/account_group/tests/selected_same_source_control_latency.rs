//! A new explicit receipt must not inherit a pre-operation background read.
use super::*;
use crate::node::account_sync_wire::AccountHistoryFrame;
use std::time::Duration;
use tokio::sync::{Semaphore, oneshot};

pub(super) type BTrace =
    Arc<Mutex<std::collections::VecDeque<(u128, &'static str, Option<tokio::task::Id>, String)>>>;

type CriticalControlEvent = (u128, &'static str, Option<tokio::task::Id>, String);
#[derive(Clone, Debug, Default)]
struct CriticalControlTrace {
    first: Vec<CriticalControlEvent>,
    last: std::collections::VecDeque<CriticalControlEvent>,
    total: usize,
    tasks: std::collections::VecDeque<tokio::task::Id>,
    queues: Vec<(&'static str, String)>,
}
impl CriticalControlTrace {
    fn begin_budget(&mut self, clock: std::time::Instant) {
        self.first.clear();
        self.last.clear();
        self.queues.clear();
        self.total = 0;
        self.record(clock, "fixture", "B_submit_begin".into());
    }
    fn record(&mut self, clock: std::time::Instant, side: &'static str, event: String) {
        let row = (
            clock.elapsed().as_millis(),
            side,
            tokio::task::try_id(),
            event,
        );
        self.total += 1;
        // Keep the complete bounded operation interval, including the middle
        // request/Complete nonce pairs needed to distinguish stale cursors from
        // scheduler delay. The former 128 + 64 sample lost those transitions.
        if self.first.len() < 1024 {
            self.first.push(row);
        } else {
            if self.last.len() == 64 {
                self.last.pop_front();
            }
            self.last.push_back(row);
        }
    }
    fn client(
        &mut self,
        clock: std::time::Instant,
        side: &'static str,
        event: &str,
        enabled: bool,
    ) {
        if event.starts_with("control_task ") {
            if self.tasks.len() == 64 {
                self.tasks.pop_front();
            }
            self.tasks.push_back(tokio::task::id());
        }
        if !enabled {
            return;
        }
        if let Some(body) = event.strip_prefix("control_request_body=") {
            let request = crate::node::account_documents::wire::DocumentRequest::decode(
                &hex::decode(body).unwrap(),
            )
            .unwrap();
            self.record(clock, side, Self::request(&request));
            return;
        }
        if event.starts_with("control_queue ") {
            if let Some((_, previous)) = self.queues.iter_mut().find(|(peer, _)| *peer == side) {
                if previous == event {
                    return;
                }
                *previous = event.into();
            } else {
                assert!(self.queues.len() < 8, "fixture identities are bounded");
                self.queues.push((side, event.into()));
            }
        }
        let control_task = tokio::task::try_id().is_some_and(|id| self.tasks.contains(&id));
        if event.starts_with("control_")
            || event.starts_with("wake_")
            || event.starts_with("operation_local_published")
            || event.starts_with("operation_owner ")
            || event.starts_with("operation_publication_owner ")
            || control_task
                && (event.starts_with("page_")
                    || event.starts_with("negotiation_")
                    || event.starts_with("dial_"))
        {
            self.record(clock, side, event.chars().take(512).collect());
        }
    }
    fn request(request: &crate::node::account_documents::wire::DocumentRequest) -> String {
        format!(
            "Control_request version={} nonce={} after={:?} probe_after={:?} roles={} operations={}",
            request.version,
            request
                .operation
                .as_ref()
                .map_or_else(|| "none".into(), |probe| hex::encode(probe.nonce)),
            request.after,
            request
                .operation
                .as_ref()
                .and_then(|probe| probe.after.as_ref()),
            hex::encode(request.known_digest),
            request
                .operation
                .as_ref()
                .map_or_else(|| "none".into(), |probe| hex::encode(probe.known_digest))
        )
    }
    fn frame(
        &mut self,
        clock: std::time::Instant,
        side: &'static str,
        frame: &AccountHistoryFrame,
    ) {
        match frame {
            AccountHistoryFrame::DocumentsRequest { body } => {
                if let Some(request) =
                    crate::node::account_documents::wire::DocumentRequest::decode(body)
                        .filter(|request| request.domain == AccountDocumentDomain::GroupControl)
                {
                    self.record(clock, side, Self::request(&request));
                }
            }
            AccountHistoryFrame::DocumentsComplete { body } => {
                let complete: serde_json::Value = serde_json::from_slice(body).unwrap();
                if complete["domain"] == "group_control" {
                    let nonce =
                        serde_json::from_value::<[u8; 32]>(complete["operation"]["nonce"].clone())
                            .ok()
                            .map(hex::encode);
                    self.record(
                        clock,
                        side,
                        format!(
                            "Control_complete nonce={nonce:?} next={} enabled={}",
                            complete["next"], complete["enabled"]
                        ),
                    );
                }
            }
            _ => {}
        }
    }
    fn snapshot(
        &self,
    ) -> (
        usize,
        Vec<CriticalControlEvent>,
        std::collections::VecDeque<CriticalControlEvent>,
    ) {
        (self.total, self.first.clone(), self.last.clone())
    }
}

#[derive(Clone, Debug)]
pub(in crate::node) struct ControlTestPage {
    pub task: tokio::task::Id,
    pub dispatched_at: std::time::Instant,
    pub origin: String,
    pub request: crate::node::account_documents::wire::DocumentRequest,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::node) struct ControlTestDispatch {
    pub paired: bool,
    pub protected: bool,
    pub resumed: bool,
    pub replacement: bool,
    pub hint: bool,
}
impl ControlTestDispatch {
    pub fn natural_origin(self) -> bool {
        !self.resumed && !self.replacement
    }
    fn unpaired_background(self) -> bool {
        !self.paired && !self.protected && self.natural_origin()
    }
    fn turn_origin(self) -> String {
        format!(
            "control_turn_origin resumed={} replacement={}",
            self.resumed, self.replacement
        )
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct ColdControlCorpus {
    rows: usize,
    tail: Option<(u64, [u8; 32])>,
}

#[derive(Default)]
pub(super) struct ColdControlScope {
    settled: bool,
    paired: bool,
    settled_corpus: Option<ColdControlCorpus>,
    latest_read: Option<std::sync::Weak<()>>,
    capability_requested: bool,
    directory_busy: bool,
    optional_busy: bool,
}
impl ColdControlScope {
    pub(super) fn invalidate(&mut self) {
        self.settled = false;
    }
    pub(super) fn observe(&mut self, event: &str, corpus_present: bool) {
        // Each direction has an independent cursor per scope. A gap between
        // pages with an immediate continuation is not the end of the pass.
        if event.starts_with("page_begin ") || event.starts_with("page_end ") {
            let has = |field| event.split_ascii_whitespace().any(|part| part == field);
            let busy = event.starts_with("page_begin ") || has("pending=true");
            if has("scope=Directory") {
                self.directory_busy = busy;
            } else if has("scope=Optional") {
                self.optional_busy = busy;
            }
        } else if event.starts_with("control_task ") {
            self.invalidate();
            // The parent can cancel before the child's first trace. Only an
            // explicit retirement clears the announced comparison debt.
            self.paired |= event.starts_with("control_task paired=true ");
        } else if event.starts_with("control_cancel ") && event.ends_with("reason=same_source") {
            // The child can finish before abort takes effect. Its late scope
            // completion cannot pay the pair the parent is about to create.
            self.invalidate();
            self.paired = true;
        } else if event == "document_scope_settled scope=Control" {
            self.settled = corpus_present;
        } else if event == "control_pair_retired" {
            self.paired = false;
        }
    }
    pub(super) fn pair_retired(&self) -> bool {
        !self.paired
    }
    pub(super) fn setup_lanes_idle(&self) -> bool {
        !self.directory_busy && !self.optional_busy
    }
    fn ready_for_role_page(&self, capable: bool) -> bool {
        capable && self.pair_retired() && self.setup_lanes_idle()
    }
    pub(super) fn ready(&self) -> bool {
        self.settled && self.pair_retired()
    }
    fn observe_corpus(&mut self, event: &str, corpus: Option<ColdControlCorpus>) {
        if event.starts_with("control_task ") {
            self.latest_read = crate::node::account_session::observed_control_task_lifetime();
        }
        self.observe(event, corpus.is_some());
        if event == "document_scope_settled scope=Control" {
            self.settled_corpus = corpus;
        }
    }
    fn ready_for(&self, corpus: ColdControlCorpus) -> bool {
        self.ready() && self.settled_corpus == Some(corpus)
    }
    fn latest_read_retired(&self) -> bool {
        self.latest_read
            .as_ref()
            .is_some_and(|child| child.strong_count() == 0)
    }
    // The prefix may arrive through a third sibling. Never use it as
    // evidence for this direction's authenticated operation probe.
    pub(super) fn take_capability_request(&mut self, capable: bool) -> bool {
        if capable
            || self.capability_requested
            || self.paired
            || self
                .latest_read
                .as_ref()
                .is_some_and(|read| read.strong_count() > 0)
        {
            return false;
        }
        self.capability_requested = true;
        true
    }
    // A reverse import can align both stores without ever having settled
    // the forward direction on this tail. It can authorize a comparison,
    // but only the forward worker's settlement can certify the corpus.
    fn needs_post_import_read(&self, corpus: ColdControlCorpus) -> bool {
        !self.ready_for(corpus) && self.pair_retired() && self.latest_read_retired()
    }
    fn needs_fresh_read(&self, corpus: ColdControlCorpus) -> bool {
        !self.settled
            && self.pair_retired()
            && self.settled_corpus == Some(corpus)
            && self.latest_read_retired()
    }
}

// A pull can import newer rows, but cannot send the receiver's newer
// rows back to its source. Check the full Control index, including pages
// beyond the first 64 rows, before spending the one forward refresh.
fn control_source_behind(source: &Node, receiver: &Node) -> bool {
    let domain = AccountDocumentDomain::GroupControl;
    let source_digest = source.account_documents(domain, None, 1).unwrap().digest;
    let mut after = None;
    loop {
        let page = receiver
            .account_documents(domain, after.as_ref(), 64)
            .unwrap();
        if source_digest != [0; 32] && source_digest == page.digest {
            return false;
        }
        if page.items.iter().any(|row| {
            source
                .account_document_meta(&row.key)
                .is_none_or(|known| known.revision < row.revision)
        }) {
            return true;
        }
        after = page.next;
        if after.is_none() {
            return false;
        }
    }
}

// Current metadata and the normal validator's processed-input index prove the
// immutable prefix locally; reverse transfers cannot certify canonical rows.
fn verified_prefix_counts(
    node: &Node,
    expected: &[crate::node::AccountDocumentMeta],
) -> (usize, usize) {
    expected.iter().fold((0, 0), |(present, consumed), meta| {
        if node.account_document_meta(&meta.key).as_ref() == Some(meta) {
            (
                present + 1,
                consumed + usize::from(node.operation_input_consumed_for_test(meta)),
            )
        } else {
            (present, consumed)
        }
    })
}

#[tokio::test]
async fn canonical_prefix_preparation_uses_verified_inputs_after_an_early_empty_comparison() {
    use crate::node::account_documents::sync::{
        DocumentSyncCursor, seed_legacy_control_page_for_test,
        seed_legacy_control_page_revision_for_test,
    };
    use futures_util::FutureExt;
    let dir = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let owner = node(&dir.path().join("owner"), &account);
    let replica = node(&dir.path().join("replica"), &account);
    link(&owner, &replica);
    link(&replica, &owner);
    let mut expected: Vec<_> = (1..=65u8)
        .map(|value| {
            let key = seed_legacy_control_page_for_test(&owner, ConversationId::new([value; 32]));
            owner.account_document_meta(&key).unwrap()
        })
        .collect();
    let mut servers = Vec::new();
    for (label, current, peer) in [("owner", &owner, &replica), ("replica", &replica, &owner)] {
        current
            .set_device_sync_category(SyncCategory::History, false)
            .unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        configure(current, &dir.path().join(label), address.port());
        peer.roster.lock().unwrap().update(
            &current.signed_announce("Canonical prefix", address.port()),
            address.ip(),
            &peer.user_id(),
        );
        let serving = current.clone();
        servers.push(tokio::spawn(async move {
            let mut connections = tokio::task::JoinSet::new();
            loop {
                tokio::select! {
                    accepted = listener.accept() => {
                        let (stream, _) = accepted.unwrap();
                        let node = serving.clone();
                        let Some(permit) = node.runtime_work.admit() else { return; };
                        connections.spawn(permit.track(Box::pin(async move {
                            if let Ok(channel) = node.privacy_accept(stream).await {
                                node.serve_connection(channel).await;
                            }
                        })));
                    }
                    _ = connections.join_next(), if !connections.is_empty() => {}
                }
            }
        }));
    }
    let scope = Arc::new(Mutex::new(ColdControlScope::default()));
    *owner.account_client_test_hook.lock().unwrap() = Some(Arc::new({
        let scope = scope.clone();
        let exact = replica.identity.public();
        let owner = Arc::downgrade(&owner);
        let replica = Arc::downgrade(&replica);
        let expected = expected.clone();
        move |peer, event| {
            if peer == exact {
                let corpus_present =
                    owner
                        .upgrade()
                        .zip(replica.upgrade())
                        .is_some_and(|(owner, replica)| {
                            expected.iter().all(|meta| {
                                owner.account_document_meta(&meta.key).as_ref() == Some(meta)
                                    && replica.account_document_meta(&meta.key).as_ref()
                                        == Some(meta)
                            })
                        });
                scope.lock().unwrap().observe(&event, corpus_present);
            }
        }
    }));
    let outcome = std::panic::AssertUnwindSafe(async {
        assert_eq!(
            verified_prefix_counts(&owner, &expected),
            (65, 0),
            "present rows are not yet processed proof"
        );
        assert_eq!(verified_prefix_counts(&replica, &expected), (0, 0));
        assert!(control_source_behind(&replica, &owner));
        assert!(!control_source_behind(&owner, &replica));
        let mut original = DocumentSyncCursor::control();
        super::cold_account_setup(async {
            loop {
                owner
                    .pull_account_documents_page(
                        &owner.routing_peer(&replica.user_id()).unwrap(),
                        &mut original,
                    )
                    .await
                    .unwrap();
                if original.control_comparison_complete() {
                    break;
                }
            }
        })
        .await
        .unwrap();
        assert!(
            original.control_comparison_complete()
                && !original.pending
                && original.error.is_none()
                && !original.up_to_date,
            "a valid completed empty comparison cannot match the canonical owner's full digest"
        );
        let mut incoming = DocumentSyncCursor::control();
        super::cold_account_setup(async {
            loop {
                replica
                    .pull_account_documents_page(
                        &replica.routing_peer(&owner.user_id()).unwrap(),
                        &mut incoming,
                    )
                    .await
                    .unwrap();
                if incoming.up_to_date {
                    break;
                }
            }
        })
        .await
        .unwrap();
        assert_eq!(
            verified_prefix_counts(&replica, &expected),
            (65, 0),
            "real import still requires normal consumption"
        );
        assert!(!control_source_behind(&replica, &owner));
        assert!(!control_source_behind(&owner, &replica));
        owner.maintain_account_group_operation_effects();
        replica.maintain_account_group_operation_effects();
        assert_eq!(verified_prefix_counts(&owner, &expected), (65, 65));
        assert_eq!(verified_prefix_counts(&replica, &expected), (65, 65));
        assert!(super::has_account_group_operation_support(
            &owner,
            &replica,
            Some(AccountGroupOperationKind::Rename)
        ));
        assert!(super::has_account_group_operation_support(
            &replica,
            &owner,
            Some(AccountGroupOperationKind::Rename)
        ));
        assert!(
            !scope.lock().unwrap().ready(),
            "the old full-scope predicate still fails without a redundant reverse transfer"
        );
        {
            let mut scope = scope.lock().unwrap();
            assert!(!scope.paired);
            scope.observe("control_task paired=true protected=true", false);
            assert!(scope.paired, "verified inputs cannot pay real pair debt");
            scope.observe("control_pair_retired", false);
            assert!(!scope.paired);
        }
        let key =
            seed_legacy_control_page_revision_for_test(&owner, ConversationId::new([1; 32]), 2);
        assert_eq!(
            verified_prefix_counts(&owner, &expected),
            (64, 64),
            "changed current metadata rejects an old proof"
        );
        expected[0] = owner.account_document_meta(&key).unwrap();
        assert_eq!(
            verified_prefix_counts(&owner, &expected),
            (65, 64),
            "stale processed hashes cannot certify a replacement"
        );
        owner.maintain_account_group_operation_effects();
        assert_eq!(verified_prefix_counts(&owner, &expected), (65, 65));
        assert_eq!(verified_prefix_counts(&replica, &expected), (64, 64));
        assert!(control_source_behind(&replica, &owner));
        assert!(!control_source_behind(&owner, &replica));
    })
    .catch_unwind()
    .await;
    for node in [&owner, &replica] {
        node.runtime_work.close();
    }
    for server in servers {
        server.abort();
        let _ = server.await;
    }
    let mut drained = true;
    for node in [&owner, &replica] {
        if tokio::time::timeout(Duration::from_secs(5), node.runtime_work.drain())
            .await
            .is_err()
        {
            drained = false;
        }
    }
    *owner.account_client_test_hook.lock().unwrap() = None;
    if !drained {
        let retained = dir.keep();
        panic!("canonical prefix fixture did not retire; retained {retained:?}");
    }
    if let Err(panic) = outcome {
        std::panic::resume_unwind(panic);
    }
}

#[test]
fn cold_capability_demand_is_once_per_missing_idle_direction() {
    let mut forward = ColdControlScope::default();
    assert!(!forward.take_capability_request(true));
    let child = Arc::new(());
    let mut reverse = ColdControlScope {
        latest_read: Some(Arc::downgrade(&child)),
        ..Default::default()
    };
    assert!(!reverse.take_capability_request(false));
    drop(child);
    reverse.observe("control_task paired=true protected=true", false);
    assert!(!reverse.take_capability_request(false));
    reverse.observe("control_pair_retired", false);
    assert!(reverse.take_capability_request(false));
    assert!(!reverse.take_capability_request(false));
    assert!(
        forward.take_capability_request(false),
        "a later failed probe can retire earlier support"
    );
    assert!(!forward.take_capability_request(false));
}

#[test]
fn cold_control_corpus_observer_preserves_strict_tail_across_natural_reads_and_pair_debt() {
    let old = ColdControlCorpus {
        rows: 65,
        tail: Some((1, [1; 32])),
    };
    let new = ColdControlCorpus {
        rows: 66,
        tail: Some((2, [2; 32])),
    };
    let mut scope = ColdControlScope::default();
    scope.observe_corpus("document_scope_settled scope=Control", Some(old));
    assert!(scope.ready_for(old));
    scope.observe_corpus("control_task paired=false protected=false", Some(old));
    assert!(
        !scope.ready_for(old),
        "strict current settlement is still owed after a natural read"
    );
    assert!(
        !scope.needs_fresh_read(old),
        "a missing child witness cannot authorize the single refresh"
    );
    let child = Arc::new(());
    scope.latest_read = Some(Arc::downgrade(&child));
    assert!(
        !scope.needs_fresh_read(old),
        "a live natural page still owns its comparison"
    );
    drop(child);
    assert!(scope.needs_fresh_read(old));
    assert!(!scope.needs_fresh_read(new));
    assert!(scope.needs_post_import_read(new));
    assert!(!scope.ready_for(new));
    scope.observe_corpus("document_scope_settled scope=Control", Some(new));
    assert!(!scope.needs_post_import_read(new));
    assert!(scope.ready_for(new));
    assert!(!scope.needs_fresh_read(new));
    assert!(
        !scope.ready_for(old),
        "the old tail cannot certify the new corpus"
    );
    scope.observe_corpus("control_task paired=true protected=true", Some(new));
    let paired = Arc::new(());
    scope.latest_read = Some(Arc::downgrade(&paired));
    drop(paired);
    assert!(!scope.needs_fresh_read(new));
    assert!(!scope.needs_post_import_read(new));
    assert!(!scope.ready_for(new));
    scope.observe_corpus("document_scope_settled scope=Control", Some(new));
    assert!(!scope.needs_post_import_read(new));
    assert!(
        !scope.ready_for(new),
        "completed rows do not pay the live pair debt"
    );
}

#[test]
fn initial_background_hold_rejects_a_paid_but_live_control_pair() {
    let natural = ControlTestDispatch {
        paired: false,
        protected: false,
        resumed: false,
        replacement: false,
        hint: false,
    };
    assert!(natural.unpaired_background());
    let paid_pair = ControlTestDispatch {
        paired: true,
        ..natural
    };
    assert!(paid_pair.natural_origin() && !paid_pair.protected);
    assert!(
        !paid_pair.unpaired_background(),
        "an existing pair cannot establish the fresh same-source cancellation boundary"
    );

    let mut scope = ColdControlScope::default();
    scope.observe("control_task paired=true protected=true", false);
    scope.observe("document_scope_settled scope=Control", true);
    assert!(
        !scope.ready(),
        "a completed prefix cannot hide an unpaid original comparison"
    );
    scope.observe("control_pair_retired", false);
    assert!(scope.ready());
    scope.observe("control_task paired=false protected=false", false);
    assert!(
        !scope.ready(),
        "an earlier completed scope is not current readiness"
    );
    scope.observe("document_scope_settled scope=Control", false);
    assert!(!scope.ready(), "the exact corpus must already be present");
    scope.observe("control_cancel task=Id(1) reason=same_source", false);
    scope.observe("document_scope_settled scope=Control", true);
    assert!(
        !scope.ready(),
        "a late child completion cannot settle an announced same-source cancellation"
    );
    scope.observe("control_task paired=false protected=false", false);
    scope.observe("document_scope_settled scope=Control", true);
    assert!(
        !scope.ready(),
        "a late first child poll cannot erase its parent's announced comparison debt"
    );
    scope.observe("control_task paired=true protected=true", false);
    scope.observe("document_scope_settled scope=Control", true);
    assert!(!scope.ready());
    scope.observe("control_pair_retired", false);
    assert!(scope.ready());
}
impl ControlTestPage {
    pub fn dispatch(&self) -> Option<ControlTestDispatch> {
        let flag = |name: &str| {
            let prefix = format!("{name}=");
            let mut values = self
                .origin
                .split_ascii_whitespace()
                .filter_map(|token| token.strip_prefix(&prefix));
            let value = match values.next()? {
                "true" => true,
                "false" => false,
                _ => return None,
            };
            values.next().is_none().then_some(value)
        };
        Some(ControlTestDispatch {
            paired: flag("paired")?,
            protected: flag("protected")?,
            resumed: flag("resumed")?,
            replacement: flag("replacement")?,
            hint: flag("hint")?,
        })
    }
    pub fn contains_demand(&self, id: AccountGroupOperationId) -> bool {
        self.origin.contains(&format!("{id:?}"))
    }
}
#[derive(Clone, Debug)]
struct ControlTestOrigin {
    task: tokio::task::Id,
    event: String,
    dispatched_at: std::time::Instant,
    lifetime: Option<std::sync::Weak<()>>,
}
#[derive(Default, Debug)]
pub(in crate::node) struct ControlTestPages {
    origins: std::collections::VecDeque<ControlTestOrigin>,
    pages: std::collections::VecDeque<ControlTestPage>,
    active: std::collections::HashSet<tokio::task::Id>,
}
impl ControlTestPages {
    pub(in crate::node) fn lifetime(&self, task: tokio::task::Id) -> Option<std::sync::Weak<()>> {
        self.origins
            .iter()
            .rev()
            .find(|origin| origin.task == task)
            .and_then(|origin| origin.lifetime.clone())
    }

    pub fn observe(&mut self, event: &str) {
        if event.starts_with("control_task ") {
            if self.origins.len() == 64 {
                let Some(retired) = self
                    .origins
                    .iter()
                    .position(|origin| !self.is_active(origin.task))
                else {
                    // Impossible scheduler overcapacity is not dispatch evidence.
                    // Keep all existing live witnesses and reject the new one.
                    return;
                };
                let origin = self.origins.remove(retired).unwrap();
                self.active.remove(&origin.task);
            }
            self.active.insert(tokio::task::id());
            self.origins.push_back(ControlTestOrigin {
                task: tokio::task::id(),
                event: event.into(),
                dispatched_at: std::time::Instant::now(),
                lifetime: super::super::super::account_session::observed_control_task_lifetime(),
            });
        }
        if event.starts_with("page_end ") {
            self.active.remove(&tokio::task::id());
        }
        if event.starts_with("control_cancel task=") {
            let ended: Vec<_> = self
                .active
                .iter()
                .copied()
                .filter(|task| event.starts_with(&format!("control_cancel task={task:?} ")))
                .collect();
            for task in ended {
                self.active.remove(&task);
            }
        }
        if let Some(body) = event.strip_prefix("control_request_body=") {
            let request = crate::node::account_documents::wire::DocumentRequest::decode(
                &hex::decode(body).unwrap(),
            )
            .unwrap();
            let task = tokio::task::id();
            let Some(origin) = self
                .origins
                .iter()
                .rev()
                .find(|origin| origin.task == task)
                .cloned()
            else {
                // Hooks can attach after a task starts, and this bounded ledger
                // can retire an older origin. Neither is dispatch evidence.
                return;
            };
            if self.pages.len() == 64 {
                let Some(retired) = self
                    .pages
                    .iter()
                    .position(|page| !self.is_active(page.task))
                else {
                    return;
                };
                self.pages.remove(retired);
            }
            self.pages.push_back(ControlTestPage {
                task,
                dispatched_at: origin.dispatched_at,
                origin: origin.event,
                request,
            });
        }
    }
    pub fn is_active(&self, task: tokio::task::Id) -> bool {
        self.active.contains(&task)
            && self
                .origins
                .iter()
                .rev()
                .find(|origin| origin.task == task)
                .and_then(|origin| origin.lifetime.as_ref())
                .is_some_and(|lifetime| lifetime.upgrade().is_some())
    }
    pub fn live_request(
        &self,
        request: &crate::node::account_documents::wire::DocumentRequest,
    ) -> Option<ControlTestPage> {
        let page = self.request(request)?;
        self.is_active(page.task).then_some(page)
    }
    pub fn request(
        &self,
        request: &crate::node::account_documents::wire::DocumentRequest,
    ) -> Option<ControlTestPage> {
        self.nonce(request.operation.as_ref()?.nonce)
    }
    pub fn nonce(&self, nonce: [u8; 32]) -> Option<ControlTestPage> {
        self.pages
            .iter()
            .rev()
            .find(|page| {
                page.request
                    .operation
                    .as_ref()
                    .is_some_and(|probe| probe.nonce == nonce)
            })
            .cloned()
    }
    pub fn task(&self, task: tokio::task::Id) -> Option<ControlTestPage> {
        self.pages
            .iter()
            .rev()
            .find(|page| page.task == task)
            .cloned()
    }
    fn protected_read_retired_since(&self, start: std::time::Instant) -> bool {
        self.pages.back().is_some_and(|page| {
            page.dispatched_at >= start
                && page.dispatch().is_some_and(|d| d.protected && !d.paired)
                && self
                    .lifetime(page.task)
                    .is_some_and(|lifetime| lifetime.upgrade().is_none())
        })
    }
    pub fn summary(&self) -> Vec<String> {
        self.pages
            .iter()
            .rev()
            .take(16)
            .map(|page| {
                format!(
                    "task={:?} {} nonce={} continuation={}",
                    page.task,
                    page.origin.split(" requests=").next().unwrap(),
                    page.request
                        .operation
                        .as_ref()
                        .map_or_else(|| "none".into(), |probe| hex::encode(&probe.nonce[..4])),
                    page.request.after.is_some()
                        || page
                            .request
                            .operation
                            .as_ref()
                            .is_some_and(|probe| probe.after.is_some()),
                )
            })
            .collect()
    }
}

#[tokio::test]
async fn control_page_observer_rejects_retired_children_and_preserves_exact_dispatch() {
    use crate::node::account_documents::wire::{DocumentRequest, OperationProbe};
    let directory = tempfile::tempdir().unwrap();
    let source = node(directory.path(), &Account::generate());
    for outcome in ["return", "abort", "panic"] {
        let pages = Arc::new(Mutex::new(ControlTestPages::default()));
        *source.account_client_test_hook.lock().unwrap() = Some(Arc::new({
            let pages = pages.clone();
            move |_, event| pages.lock().unwrap().observe(&event)
        }));
        let request = DocumentRequest {
            version: 7,
            account_id: source.account_id(),
            domain: AccountDocumentDomain::GroupControl,
            after: None,
            known_digest: [0; 32],
            operation: Some(OperationProbe {
                version: 1,
                nonce: [1; 32],
                after: None,
                known_digest: [0; 32],
                asset: None,
                legacy_leave: true,
                personal: true,
            }),
        };
        assert!(
            DocumentRequest::decode(&serde_json::to_vec(&request).unwrap()).is_some(),
            "the observer fixture must use an owner-valid version-7 request"
        );
        let (arrived, observed) = oneshot::channel();
        let (release, released) = oneshot::channel();
        let child_source = source.clone();
        let child_request = request.clone();
        let child = tokio::spawn(async move {
            let lifetime = Arc::new(());
            child_source.trace_control_task(&child_source.identity.public(),
                "control_task paired=true protected=true requests={} resumed=true replacement=false hint=false".into(), Arc::downgrade(&lifetime));
            child_source.trace_account_client(&child_source.identity.public(), || {
                format!(
                    "control_request_body={}",
                    hex::encode(serde_json::to_vec(&child_request).unwrap())
                )
            });
            arrived.send(()).unwrap();
            released.await.unwrap();
            if outcome == "panic" {
                panic!("deliberate child panic");
            }
            child_source.trace_account_client(&child_source.identity.public(), || {
                "page_end outcome=ok".into()
            });
            drop(lifetime);
        });
        observed.await.unwrap();
        let original = pages.lock().unwrap().live_request(&request).unwrap();
        let original_lifetime = pages.lock().unwrap().lifetime(original.task).unwrap();
        assert_eq!(original.task, child.id());
        let dispatch = original.dispatch().unwrap();
        assert!(dispatch.protected && dispatch.resumed && !dispatch.replacement && !dispatch.hint);
        {
            let mut history = ControlTestPages::default();
            let mut page = original.clone();
            page.origin = page.origin.replace("paired=true", "paired=false");
            let start = page.dispatched_at;
            history.pages.push_back(page);
            assert!(!history.protected_read_retired_since(start));
            let token = Arc::new(());
            let mut origin = pages.lock().unwrap().origins.back().unwrap().clone();
            origin.lifetime = Some(Arc::downgrade(&token));
            history.origins.push_back(origin);
            assert!(!history.protected_read_retired_since(start));
            drop(token);
            assert!(history.protected_read_retired_since(start));
            assert!(!history.protected_read_retired_since(start + Duration::from_secs(1)));
            history.pages.push_back(original.clone());
            assert!(!history.protected_read_retired_since(start));
        }
        // Retired comparison churn must not evict the one still-live child
        // from either bounded ledger. This fails under oldest-first eviction.
        for nonce in 2..=66u8 {
            let newer_source = source.clone();
            let mut newer_request = request.clone();
            newer_request.operation.as_mut().unwrap().nonce = [nonce; 32];
            tokio::spawn(async move {
            let lifetime = Arc::new(());
            newer_source.trace_control_task(&newer_source.identity.public(),
                "control_task paired=false protected=false requests={} resumed=false replacement=false hint=true".into(), Arc::downgrade(&lifetime));
            newer_source.trace_account_client(&newer_source.identity.public(), || format!("control_request_body={}", hex::encode(serde_json::to_vec(&newer_request).unwrap())));
        }).await.unwrap();
        }
        assert!(pages.lock().unwrap().origins.len() <= 64);
        assert!(pages.lock().unwrap().pages.len() <= 64);
        assert!(
            original_lifetime.strong_count() > 0,
            "the real original child remains held across history churn"
        );
        let exact = pages.lock().unwrap().live_request(&request).unwrap();
        assert_eq!(exact.task, original.task);
        assert_eq!(exact.dispatch(), Some(dispatch));
        // Saturate the bounded observer with genuinely live child tokens.
        // Reject the 65th witness instead of evicting any existing live one.
        let capacity_release = Arc::new(Semaphore::new(0));
        let _capacity_release = ReleaseReadOnDrop(capacity_release.clone());
        let mut capacity_children = tokio::task::JoinSet::new();
        for nonce in 70..=133u8 {
            let candidate_source = source.clone();
            let release = capacity_release.clone();
            let mut candidate = request.clone();
            candidate.operation.as_mut().unwrap().nonce = [nonce; 32];
            let sent_request = candidate.clone();
            let (sent, seen) = oneshot::channel();
            capacity_children.spawn(async move {
                let lifetime = Arc::new(());
                candidate_source.trace_control_task(&candidate_source.identity.public(),
                    "control_task paired=false protected=false requests={} resumed=false replacement=false hint=false".into(), Arc::downgrade(&lifetime));
                candidate_source.trace_account_client(&candidate_source.identity.public(), || format!("control_request_body={}", hex::encode(serde_json::to_vec(&sent_request).unwrap())));
                sent.send(()).unwrap();
                let _ = release.acquire().await;
                drop(lifetime);
            });
            seen.await.unwrap();
            let accepted = pages.lock().unwrap().live_request(&candidate).is_some();
            assert_eq!(accepted, nonce < 133);
            let original_active = pages.lock().unwrap().is_active(original.task);
            assert!(original_active);
        }
        let bounds = {
            let observed = pages.lock().unwrap();
            (observed.origins.len(), observed.pages.len())
        };
        assert_eq!(bounds, (64, 64));
        capacity_release.close();
        while let Some(ended) = capacity_children.join_next().await {
            ended.unwrap();
        }
        if outcome == "abort" {
            child.abort();
        } else {
            release.send(()).unwrap();
        }
        let result = child.await;
        match outcome {
            "return" => result.unwrap(),
            "abort" => assert!(result.unwrap_err().is_cancelled()),
            "panic" => assert!(result.unwrap_err().is_panic()),
            _ => unreachable!(),
        }
        assert!(
            pages.lock().unwrap().request(&request).is_some(),
            "historical continuation evidence is retained"
        );
        assert!(
            pages.lock().unwrap().live_request(&request).is_none(),
            "retired exact nonce cannot establish a held read"
        );
    }
    *source.account_client_test_hook.lock().unwrap() = None;
}

#[test]
fn control_page_dispatch_flags_are_complete_and_orthogonal() {
    let request = crate::node::account_documents::wire::DocumentRequest {
        version: 5,
        account_id: Account::generate().account_id(),
        domain: AccountDocumentDomain::GroupControl,
        after: None,
        known_digest: [0; 32],
        operation: None,
    };
    // Missing or duplicated fields cannot impersonate a natural false/false origin.
    for origin in [
        "control_task paired=true protected=true requests={} hint=true",
        "control_task paired=true protected=true requests={} resumed=false replacement=false hint=true resumed=false",
    ] {
        let parsed = |origin: &str| {
            // A real task ID is unnecessary for flag parsing; use a short scoped runtime.
            let runtime = tokio::runtime::Builder::new_current_thread()
                .build()
                .unwrap();
            let origin = origin.to_owned();
            let request = request.clone();
            runtime.block_on(async {
                tokio::spawn(async move {
                    ControlTestPage {
                        task: tokio::task::id(),
                        dispatched_at: std::time::Instant::now(),
                        origin,
                        request,
                    }
                    .dispatch()
                })
                .await
                .unwrap()
            })
        };
        assert!(parsed(origin).is_none());
        let dispatch = parsed("control_task paired=true protected=true requests={} resumed=false replacement=false hint=true").unwrap();
        assert!(
            dispatch.natural_origin() && dispatch.protected && dispatch.hint,
            "natural origin does not mean unprotected"
        );
    }
}

#[tokio::test]
async fn control_page_observer_requires_an_observed_dispatch_without_poisoning_late_hooks() {
    let pages = Arc::new(Mutex::new(ControlTestPages::default()));
    let observed = pages.clone();
    let task = tokio::spawn(async move {
        let request = crate::node::account_documents::wire::DocumentRequest {
            version: 5,
            account_id: Account::generate().account_id(),
            domain: crate::node::AccountDocumentDomain::GroupControl,
            after: None,
            known_digest: [0; 32],
            operation: None,
        };
        let body = format!(
            "control_request_body={}",
            hex::encode(serde_json::to_vec(&request).unwrap())
        );
        observed.lock().unwrap().observe(&body);
        assert!(observed.lock().unwrap().pages.is_empty());

        let origin = "control_task paired=false protected=false requests=[]";
        observed.lock().unwrap().observe(origin);
        observed.lock().unwrap().observe(&body);
        let page = observed.lock().unwrap().task(tokio::task::id()).unwrap();
        assert_eq!(page.origin, origin);
        assert!(
            !observed.lock().unwrap().is_active(page.task),
            "a dispatch without a child lifetime fails closed"
        );
        assert!(
            observed.lock().unwrap().live_request(&request).is_none(),
            "a request without an operation nonce fails closed"
        );
        assert_eq!(
            serde_json::to_value(&page.request).unwrap(),
            serde_json::to_value(&request).unwrap()
        );
    });
    task.await.unwrap();
    assert_eq!(pages.lock().unwrap().pages.len(), 1);
}

pub(super) fn record_b_trace(
    trace: &BTrace,
    started: std::time::Instant,
    side: &'static str,
    phase: String,
) {
    // Exact bodies belong only to the bounded nonce ledger; keep the shared
    // human-readable ring available for page/payment/cancellation transitions.
    if phase.starts_with("control_request_body=") {
        return;
    }
    let mut rows = trace.lock().unwrap();
    if rows.len() == 384 {
        rows.pop_front();
    }
    rows.push_back((
        started.elapsed().as_millis(),
        side,
        tokio::task::try_id(),
        phase,
    ));
}
pub(super) fn result_snapshot(
    node: &Node,
    group: ConversationId,
    id: Option<AccountGroupOperationId>,
) -> String {
    let key = crate::node::AccountDocumentKey::GroupOperation {
        channel: hex::encode(group.as_bytes()),
        source_device: node.user_id(),
    };
    let meta = node.account_document_meta(&key);
    let committed = node
        .account_document(&key)
        .ok()
        .flatten()
        .and_then(|document| {
            crate::node::account_group::operations::wire::OperationFrame::decode(
                document.payload(),
                &node.account.public().ed25519_pub,
            )
        })
        .is_some_and(|frame| {
            frame.group == group
                && frame.proof.public() == node.identity.public()
                && frame.projection.results.iter().any(|row| {
                    Some(row.reference.id) == id
                        && row.status.phase == AccountGroupOperationPhase::Committed
                })
        });
    format!(
        "operation_revision={:?} matching_terminal={committed}",
        meta.map(|meta| meta.revision)
    )
}
pub(super) fn record_control_frame(
    trace: &BTrace,
    clock: std::time::Instant,
    side: &'static str,
    frame: &AccountHistoryFrame,
    group: ConversationId,
    writer: &str,
) {
    let record = match frame {
        AccountHistoryFrame::DocumentsRequest { body } => {
            crate::node::account_documents::wire::DocumentRequest::decode(body)
                .filter(|request| request.domain == AccountDocumentDomain::GroupControl)
                .map(|request| {
                    format!(
                        "Control_request after={:?} probe_after={:?} known_zero={}",
                        request.after,
                        request
                            .operation
                            .as_ref()
                            .and_then(|probe| probe.after.as_ref()),
                        request.known_digest == [0; 32]
                    )
                })
        }
        AccountHistoryFrame::DocumentHeader { body } => serde_json::from_slice::<
            crate::node::AccountDocumentMeta,
        >(body)
        .ok()
        .and_then(|meta| {
            let crate::node::AccountDocumentKey::GroupOperation {
                channel,
                source_device,
            } = &meta.key
            else {
                return None;
            };
            (*channel == hex::encode(group.as_bytes()) && source_device == writer).then(|| {
                format!(
                    "matching_operation_header revision={} hash={}",
                    meta.revision,
                    hex::encode(&meta.content_hash[..4])
                )
            })
        }),
        AccountHistoryFrame::DocumentsComplete { body } => {
            serde_json::from_slice::<serde_json::Value>(body)
                .ok()
                .filter(|complete| complete["domain"] == "group_control")
                .map(|complete| {
                    format!(
                        "Control_complete next={} enabled={}",
                        complete["next"], complete["enabled"]
                    )
                })
        }
        _ => None,
    };
    if let Some(record) = record {
        record_b_trace(trace, clock, side, record);
    }
}
fn b_operation_snapshot(
    node: &Node,
    peer: &Node,
    group: crate::eventlog::ConversationId,
    id: AccountGroupOperationId,
) -> serde_json::Value {
    use crate::node::account_documents::AccountDocumentKey;
    // Lifecycle list reads never advance the pending-query nonce or Notify.
    let status = node
        .list_account_group_operations(
            &node.account_id(),
            AccountGroupOperationQuery {
                group: Some(group),
                pending_only: false,
                after: None,
                limit: 64,
            },
        )
        .unwrap()
        .into_iter()
        .find(|status| status.id == id);
    let metadata = [node.user_id(), peer.user_id()].into_iter().map(|writer| {
        let key = AccountDocumentKey::GroupOperation { channel: hex::encode(group.as_bytes()), source_device: writer.clone() };
        let meta = node.account_document_meta(&key);
        let frame = node.account_document(&key).unwrap().and_then(|document| crate::node::account_group::operations::wire::OperationFrame::decode(document.payload(), &node.account.public().ed25519_pub));
        serde_json::json!({"writer_local": writer==node.user_id(), "revision":meta.as_ref().map(|meta|meta.revision),
            "hash":meta.as_ref().map(|meta|hex::encode(&meta.content_hash[..4])),
            "request":frame.as_ref().is_some_and(|frame|frame.projection.requests.iter().any(|row|row.reference.id==id)),
            "result":frame.as_ref().and_then(|frame|frame.projection.results.iter().find(|row|row.reference.id==id)).map(|row|row.status.phase.clone())})
    }).collect::<Vec<_>>();
    let ready = node
        .group_operation_versions
        .lock()
        .unwrap()
        .get(&peer.user_id())
        .is_some_and(|support| {
            support.public == peer.identity.public()
                && support.kinds & AccountGroupOperationKind::Rename.capability_bit() != 0
        });
    serde_json::json!({"phase": status.as_ref().map(|status|status.phase.clone()), "execution_devices":status.as_ref().map(|status|status.executions.iter().map(|row|row.device_id.clone()).collect::<Vec<_>>()), "exact_capability":ready,
        "selected_peer":node.pending_account_operation_sources().contains(&(peer.identity.public().ed25519_pub,peer.identity.public().x25519_pub)),"capacity":format!("{:?}",node.sessions.test_capacity_snapshot()),"metadata":metadata})
}

struct ReleaseReadOnDrop(Arc<Semaphore>);
impl Drop for ReleaseReadOnDrop {
    fn drop(&mut self) {
        self.0.close();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn selected_source_lower_key_receipt_preserves_both_partial_control_comparisons() {
    Box::pin(run_same_source_receipt(SameSourceScenario::Partial)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn another_selected_executor_overtakes_a_completed_operations_paired_background_page() {
    Box::pin(run_same_source_receipt(SameSourceScenario::OtherSelected)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn incoming_operation_wake_runs_after_paid_pair_pages_before_unrelated_continuation() {
    Box::pin(run_same_source_receipt(SameSourceScenario::PaidBoundary)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn same_source_cold_preparation_replaces_a_retired_partial_candidate() {
    Box::pin(run_same_source_receipt(
        SameSourceScenario::InterruptedPreparation,
    ))
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn selected_executor_preparation_waits_for_real_a_inputs_and_pair_retirement() {
    Box::pin(run_same_source_receipt(
        SameSourceScenario::OtherSelectedPreparation,
    ))
    .await;
}

pub(super) fn executor_setup_lanes_idle(
    requester: &Mutex<ColdControlScope>,
    executor: &Mutex<ColdControlScope>,
) -> bool {
    [requester, executor]
        .into_iter()
        .all(|direction| direction.lock().unwrap().setup_lanes_idle())
}

// The two hooks select the same authenticated publisher and executor.
// Receipt precedes the pull, while the sender validates the echoed epoch
// and revision before reporting an acknowledgement.
#[derive(Default)]
struct ExecutorWake {
    received: Option<(u64, std::time::Instant)>,
    acknowledged: u64,
}

impl ExecutorWake {
    fn observe_executor(&mut self, phase: &str) {
        if let Some(revision) = phase
            .strip_prefix("wake_received revision=")
            .and_then(|value| value.parse::<u64>().ok())
            .filter(|revision| *revision != 0)
            && self.received.is_none_or(|(seen, _)| revision > seen)
        {
            self.received = Some((revision, std::time::Instant::now()));
        }
    }

    fn observe_publisher(&mut self, phase: &str) {
        if let Some(revision) = phase
            .strip_prefix("wake_send_ack revision=")
            .and_then(|value| value.parse::<u64>().ok())
        {
            self.acknowledged = self.acknowledged.max(revision);
        }
    }

    fn confirmed_at(&self, published: u64) -> Option<std::time::Instant> {
        let (revision, received_at) = self.received?;
        (revision >= published && self.acknowledged == revision).then_some(received_at)
    }
}

#[test]
fn executor_setup_requires_the_publishers_matching_wake_ack() {
    let mut wake = ExecutorWake::default();
    wake.observe_executor("wake_received revision=4");
    wake.observe_executor("wake_send_ack revision=4");
    wake.observe_publisher("wake_send_begin revision=4");
    wake.observe_publisher("wake_send_ack revision=invalid");
    wake.observe_publisher("wake_send_ack revision=3");
    assert!(wake.confirmed_at(4).is_none());
    wake.observe_publisher("wake_send_ack revision=4");
    let first = wake.confirmed_at(4).unwrap();
    wake.observe_executor("wake_received revision=4");
    wake.observe_executor("wake_received revision=3");
    assert_eq!(wake.confirmed_at(4), Some(first));
    assert!(wake.confirmed_at(5).is_none());
    wake.observe_executor("wake_received revision=6");
    assert!(wake.confirmed_at(5).is_none());
    wake.observe_publisher("wake_send_ack revision=6");
    assert!(
        wake.confirmed_at(5).is_some(),
        "a batch can cover revision 5"
    );
}

#[test]
fn executor_setup_waits_for_both_directions_before_the_natural_hold() {
    let requester = Mutex::new(ColdControlScope::default());
    let executor = Mutex::new(ColdControlScope::default());
    let idle = || executor_setup_lanes_idle(&requester, &executor);
    let observe = |direction: &Mutex<ColdControlScope>, event| {
        direction.lock().unwrap().observe(event, false);
    };
    let ready =
        |direction: &Mutex<ColdControlScope>| direction.lock().unwrap().ready_for_role_page(true);
    assert!(!requester.lock().unwrap().ready_for_role_page(false));
    observe(&requester, "control_task paired=true protected=true");
    assert!(!ready(&requester));
    observe(&requester, "page_begin scope=Directory pending=false");
    observe(&requester, "control_pair_retired");
    assert!(!ready(&requester));
    observe(&executor, "page_begin scope=Optional pending=false");
    observe(&requester, "page_end scope=Directory pending=true");
    observe(&executor, "page_end scope=Optional pending=false");
    assert!(!idle(), "the requester's next Directory page is still due");
    assert!(!ready(&requester) && ready(&executor));
    observe(&executor, "page_begin scope=Optional pending=false");
    observe(&requester, "page_end scope=Directory pending=false");
    observe(&executor, "page_end scope=Control pending=false");
    assert!(!idle(), "the executor still owns the Optional page");
    assert!(ready(&requester) && !ready(&executor));
    observe(
        &executor,
        "page_end scope=Optional pending=false deferred=true",
    );
    assert!(idle(), "the fixture need not wait for future retry timers");
    assert!(ready(&requester) && ready(&executor));
}

fn executor_has_processed_current_inputs<const N: usize>(
    executor: &Node,
    publishers: [&Node; N],
    group: ConversationId,
    scope: &Mutex<ColdControlScope>,
) -> bool {
    let inputs = publishers.iter().all(|publisher| {
        let key = crate::node::AccountDocumentKey::GroupOperation {
            channel: hex::encode(group.as_bytes()),
            source_device: publisher.user_id(),
        };
        publisher.account_document_meta(&key).is_some_and(|meta| {
            executor.account_document_meta(&key).as_ref() == Some(&meta)
                && executor.operation_input_consumed_for_test(&meta)
        })
    });
    inputs && !scope.lock().unwrap().paired
}

#[derive(Clone, Copy)]
enum SameSourceScenario {
    Partial,
    OtherSelected,
    OtherSelectedPreparation,
    PaidBoundary,
    InterruptedPreparation,
}

type PostHandoffPage = (u128, tokio::task::Id, Option<[u8; 32]>, bool, String);

type PaidCheckpoint = (
    u8,
    Option<crate::node::AccountDocumentKey>,
    [u8; 32],
    Option<[u8; 32]>,
);
#[derive(Clone, Debug, Default)]
struct PaidBoundaryEvidence {
    stages: Vec<(u128, String)>,
    active_page: Option<tokio::task::Id>,
    natural_page: Option<tokio::task::Id>,
    prefix_page: Option<tokio::task::Id>,
    resume_page: Option<tokio::task::Id>,
    original: Option<PaidCheckpoint>,
    resumed: Option<PaidCheckpoint>,
    prefix_paid: bool,
    resume_paid: bool,
    source_aborts: usize,
    pair_retirements: usize,
    requester_wake: bool,
    awaiting_hint: bool,
    hint_ready: Arc<tokio::sync::Notify>,
    ready_requester_hint: Option<String>,
    requester_control: Option<(u128, String)>,
    requester_page: Option<tokio::task::Id>,
    requester_nonce: Option<[u8; 32]>,
    post_handoff_pages: Vec<PostHandoffPage>,
    continuation_trapped: bool,
    trapped_protected: Option<bool>,
    trapped_origin: Option<String>,
    trapped_after_requester: bool,
    trapped_page: Option<tokio::task::Id>,
    trapped_nonce: Option<[u8; 32]>,
    invalid: Option<String>,
}
impl PaidBoundaryEvidence {
    fn record(&mut self, clock: std::time::Instant, event: impl Into<String>) {
        // Critical transitions only. Routine queue/page chatter stays in the
        // separately bounded shared ring and cannot evict payment evidence.
        if self.stages.len() < 24 {
            self.stages
                .push((clock.elapsed().as_millis(), event.into()));
        }
    }
}

struct PaidPairBoundary {
    original: Arc<Semaphore>,
    prefix: Arc<Semaphore>,
    resume: Arc<Semaphore>,
    continuation: Arc<Semaphore>,
    evidence: Arc<Mutex<PaidBoundaryEvidence>>,
    pages: Arc<Mutex<ControlTestPages>>,
}
impl Drop for PaidPairBoundary {
    fn drop(&mut self) {
        self.original.close();
        self.prefix.close();
        self.resume.close();
        self.continuation.close();
    }
}

pub(super) async fn send_boundary_wake(source: &Arc<Node>, target: &Arc<Node>) -> ([u8; 16], u64) {
    use crate::node::account_sync_wire::AccountSyncVersion;
    let peer = source.routing_peer(&target.user_id()).unwrap();
    let (epoch, revision) = source.account_wake_token_for_test();
    let mut channel = source
        .begin_account_exchange(
            &peer,
            AccountSyncVersion::V2,
            AccountHistoryFrame::Wake {
                account_id: source.account_id(),
                epoch,
                revision,
            },
        )
        .await
        .unwrap();
    let bytes = channel.recv().await.unwrap();
    assert!(matches!(AccountHistoryFrame::decode_versioned(&bytes),
        Some((AccountSyncVersion::V2, AccountHistoryFrame::WakeAck { epoch: received, revision: received_revision }))
        if received == epoch && received_revision == revision));
    channel.recycle(source);
    (epoch, revision)
}

/// Create an actual pair through a held authenticated natural tail and a newer
/// source Wake. Pay its fresh prefix, then hold its exact original resume.
async fn hold_original_pair_resume(
    source: &Arc<Node>,
    executor: &Arc<Node>,
    requester: &Arc<Node>,
    partial_keys: &Arc<Mutex<Vec<crate::node::AccountDocumentKey>>>,
    source_control: (
        ConversationId,
        &Mutex<ColdControlScope>,
        &Mutex<ExecutorWake>,
    ),
    trace: &BTrace,
    clock: std::time::Instant,
) -> PaidPairBoundary {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    let (group, source_scope, source_wake) = source_control;
    super::cold_account_setup(super::observe_account_fixture_condition(|| {
        // This fault owns Control inputs and pair retirement. Optional document
        // lanes can remain busy without changing the paid-page precondition.
        let keys = partial_keys.lock().unwrap().clone();
        let prefix_current = keys.iter().all(|key| {
            source.account_document_meta(key).is_some_and(|meta| {
                executor.account_document_meta(key).as_ref() == Some(&meta)
                    && executor.operation_input_consumed_for_test(&meta)
            })
        });
        prefix_current
            && executor_has_processed_current_inputs(
                executor,
                [source, requester],
                group,
                source_scope,
            )
    }))
    .await
    .expect("the executor must consume current Control inputs and retire its prior source pair before the deterministic fault");
    let pages = Arc::new(Mutex::new(ControlTestPages::default()));
    let gates = PaidPairBoundary {
        original: Arc::new(Semaphore::new(0)),
        prefix: Arc::new(Semaphore::new(0)),
        resume: Arc::new(Semaphore::new(0)),
        continuation: Arc::new(Semaphore::new(0)),
        evidence: Arc::new(Mutex::new(PaidBoundaryEvidence::default())),
        pages: pages.clone(),
    };
    let arrived = Arc::new(Semaphore::new(0));
    let prefix_arrived = Arc::new(Semaphore::new(0));
    let resume_arrived = Arc::new(Semaphore::new(0));
    let phase = Arc::new(AtomicUsize::new(0));
    let aborted = Arc::new(AtomicBool::new(false));
    let seed_pending = Arc::new(AtomicBool::new(true));
    let previous_client = executor.account_client_test_hook.lock().unwrap().clone();
    *executor.account_client_test_hook.lock().unwrap() = Some(Arc::new({
        let exact = source.identity.public();
        let requester = requester.identity.public();
        let original = gates.original.clone();
        let evidence = gates.evidence.clone();
        let aborted = aborted.clone();
        let pages = pages.clone();
        let trace = trace.clone();
        let source = source.clone();
        let partial_keys = partial_keys.clone();
        let seed_pending = seed_pending.clone();
        move |peer, event| {
            if let Some(prior) = &previous_client {
                prior(peer.clone(), event.clone());
            }
            if peer == requester {
                let mut data = evidence.lock().unwrap();
                if data.awaiting_hint
                    && event.starts_with("control_queue")
                    && event.contains("active_other=true")
                    && event.contains("hint=true ready=true")
                    && data.ready_requester_hint.is_none()
                {
                    data.ready_requester_hint = Some(event.clone());
                    data.record(clock, "requester_hint_ready");
                    data.hint_ready.notify_one();
                }
                if data.requester_wake
                    && data.requester_nonce.is_none()
                    && let Some(body) = event.strip_prefix("control_request_body=")
                {
                    data.requester_nonce =
                        crate::node::account_documents::wire::DocumentRequest::decode(
                            &hex::decode(body).unwrap(),
                        )
                        .and_then(|request| request.operation.map(|probe| probe.nonce));
                }
                if data.requester_wake
                    && event == "negotiation_begin domain=Some(GroupControl)"
                    && data.requester_control.is_none()
                {
                    data.requester_control = Some((clock.elapsed().as_millis(), event.clone()));
                    data.requester_page = tokio::task::try_id();
                    data.record(clock, "requester_control_started");
                }
            }
            if peer == exact {
                pages.lock().unwrap().observe(&event);
                // Cancellation is announced before abort(). The replacement
                // child starts after the join, before it opens a socket. Stop
                // holding the old responder here so it cannot block that dial.
                if event.starts_with("control_task paired=true protected=true ")
                    && aborted.load(Ordering::Acquire)
                    && !original.is_closed()
                {
                    let tail = evidence.lock().unwrap().natural_page.unwrap();
                    let lifetime = pages.lock().unwrap().lifetime(tail).unwrap();
                    assert_eq!(lifetime.strong_count(), 0, "the natural tail is still live");
                    original.close();
                }
                // A paid live pair is also unprotected. Seed the new row only
                // at a genuinely unpaired dispatch, before its request snapshot.
                if event.starts_with("control_task paired=false protected=false ")
                    && seed_pending.swap(false, Ordering::AcqRel)
                {
                    partial_keys.lock().unwrap().push(
                        crate::node::account_documents::sync::seed_legacy_control_page_for_test(
                            &source,
                            crate::eventlog::ConversationId::new([67; 32]),
                        ),
                    );
                }
                {
                    let mut data = evidence.lock().unwrap();
                    if event == "negotiation_begin domain=Some(GroupControl)" {
                        data.active_page = tokio::task::try_id();
                    }
                    if data.natural_page.is_some_and(|task| {
                        event == format!("control_cancel task={task:?} reason=same_source")
                    }) {
                        data.source_aborts += 1;
                        data.record(clock, "same_source_owned_abort");
                        aborted.store(true, Ordering::Release);
                    } else if event.starts_with("control_cancel ") {
                        data.record(clock, event.clone());
                    }
                    if event == "control_pair_retired" {
                        data.pair_retirements += 1;
                        data.record(clock, "pair_retired");
                    }
                    if event.starts_with("page_end") && tokio::task::try_id() == data.prefix_page {
                        data.prefix_paid =
                            event.contains("outcome=ok") && event.contains("after=true");
                        data.record(clock, format!("prefix_completed {event}"));
                    }
                    if event.starts_with("page_end") && tokio::task::try_id() == data.resume_page {
                        data.resume_paid =
                            event.contains("outcome=ok") && event.contains("after=false");
                        data.record(clock, format!("original_resume_completed {event}"));
                    }
                }
                if (event.starts_with("control_") && !event.starts_with("control_request_body="))
                    || event.starts_with("page_end")
                {
                    record_b_trace(&trace, clock, "executor_to_unrelated_A", event);
                }
            }
        }
    }));
    let previous_server = source.account_session_test_hook.lock().unwrap().clone();
    *source.account_session_test_hook.lock().unwrap() = Some(Arc::new({
        let exact = executor.identity.public();
        let aborted = aborted.clone();
        let trace = trace.clone();
        let phase = phase.clone();
        let original = gates.original.clone();
        let prefix = gates.prefix.clone();
        let resume = gates.resume.clone();
        let continuation = gates.continuation.clone();
        let arrived = arrived.clone();
        let prefix_arrived = prefix_arrived.clone();
        let resume_arrived = resume_arrived.clone();
        let checkpoint = Arc::new(Mutex::new(None));
        let evidence = gates.evidence.clone();
        let pages = pages.clone();
        move |peer, frame| {
            let prior = previous_server.clone();
            let exact = exact.clone();
            let aborted = aborted.clone();
            let trace = trace.clone();
            let phase = phase.clone();
            let original = original.clone();
            let prefix = prefix.clone();
            let resume = resume.clone();
            let continuation = continuation.clone();
            let arrived = arrived.clone();
            let prefix_arrived = prefix_arrived.clone();
            let resume_arrived = resume_arrived.clone();
            let checkpoint = checkpoint.clone();
            let evidence = evidence.clone();
            let pages = pages.clone();
            Box::pin(async move {
                if peer != exact {
                    if let Some(prior) = prior {
                        prior(peer, frame).await;
                    }
                    return;
                }
                let AccountHistoryFrame::DocumentsRequest { body } = frame else {
                    return;
                };
                let request =
                    crate::node::account_documents::wire::DocumentRequest::decode(&body).unwrap();
                if request.domain != AccountDocumentDomain::GroupControl {
                    return;
                }
                let Some(page) = pages.lock().unwrap().live_request(&request) else {
                    return;
                };
                let dispatch = page
                    .dispatch()
                    .expect("the exact child carries complete dispatch flags");
                let after = request
                    .operation
                    .as_ref()
                    .and_then(|probe| probe.after.as_ref())
                    .map(|after| {
                        if after.legacy_leave {
                            crate::node::AccountDocumentKey::GroupLegacyOperation {
                                channel: after.channel.clone(),
                                source_device: after.source_device.clone(),
                            }
                        } else {
                            crate::node::AccountDocumentKey::GroupOperation {
                                channel: after.channel.clone(),
                                source_device: after.source_device.clone(),
                            }
                        }
                    })
                    .or(request.after.clone());
                let stamp = (
                    request.version,
                    after.clone(),
                    request.known_digest,
                    request.operation.as_ref().map(|probe| probe.known_digest),
                );
                match phase.load(Ordering::Acquire) {
                    0 if matches!(
                        after,
                        Some(crate::node::AccountDocumentKey::GroupLegacyOperation { .. })
                    ) =>
                    {
                        if !dispatch.unpaired_background() {
                            return;
                        }
                        assert!(
                            page.origin.contains("protected=false"),
                            "the first tail must be an actual natural comparison"
                        );
                        *checkpoint.lock().unwrap() = Some(stamp.clone());
                        {
                            let mut data = evidence.lock().unwrap();
                            data.original = Some(stamp);
                            data.natural_page = Some(page.task);
                            // Cold comparisons can retire before this natural
                            // read. Count only the newly established pair.
                            data.source_aborts = 0;
                            data.pair_retirements = 0;
                            data.record(clock, "natural_tail_held");
                        }
                        phase.store(1, Ordering::Release);
                        record_b_trace(
                            &trace,
                            clock,
                            "fixture",
                            "executor_natural_tail_held".into(),
                        );
                        arrived.add_permits(1);
                        let _ = original.acquire().await;
                    }
                    1 if after.is_none() => {
                        assert!(
                            aborted.load(Ordering::Acquire),
                            "a genuine newer Wake must preempt the exact unpaired natural task: page={page:?}; evidence={:?}",
                            evidence.lock().unwrap()
                        );
                        assert!(
                            page.origin
                                .starts_with("control_task paired=true protected=true "),
                            "{page:?}"
                        );
                        {
                            let mut data = evidence.lock().unwrap();
                            data.prefix_page = Some(page.task);
                            data.record(
                                clock,
                                format!("protected_prefix_held version={}", stamp.0),
                            );
                        }
                        phase.store(2, Ordering::Release);
                        record_b_trace(
                            &trace,
                            clock,
                            "fixture",
                            "executor_protected_prefix_held".into(),
                        );
                        prefix_arrived.add_permits(1);
                        let _ = prefix.acquire().await;
                    }
                    2 => {
                        assert!(page.origin.contains("protected=true"));
                        assert_eq!(
                            checkpoint.lock().unwrap().as_ref(),
                            Some(&stamp),
                            "the original resume must preserve exact scope, continuation and both digests"
                        );
                        {
                            let mut data = evidence.lock().unwrap();
                            data.resumed = Some(stamp);
                            data.resume_page = Some(page.task);
                            data.record(clock, "exact_original_resume_held");
                        }
                        phase.store(3, Ordering::Release);
                        record_b_trace(
                            &trace,
                            clock,
                            "fixture",
                            "executor_original_resume_held".into(),
                        );
                        resume_arrived.add_permits(1);
                        let _ = resume.acquire().await;
                        record_b_trace(
                            &trace,
                            clock,
                            "fixture",
                            "executor_original_resume_released".into(),
                        );
                    }
                    3 => {
                        {
                            let mut data = evidence.lock().unwrap();
                            // The fault ends at the genuine requester handoff.
                            // Later owned replacements/resumes may be required
                            // to finish that same request and must run normally.
                            if data.requester_control.is_some() {
                                if data.post_handoff_pages.len() < 8 {
                                    let origin = dispatch.turn_origin();
                                    data.post_handoff_pages.push((
                                        clock.elapsed().as_millis(),
                                        page.task,
                                        request.operation.as_ref().map(|probe| probe.nonce),
                                        page.origin.contains("protected=true"),
                                        origin,
                                    ));
                                    data.record(clock, "post_handoff_continuation_allowed");
                                }
                                return;
                            }
                            if !data.prefix_paid
                                || !data.resume_paid
                                || !data.requester_wake
                                || data.pair_retirements != 0
                            {
                                data.invalid = Some(format!(
                                    "continuation did not retain the same fully-paid pair: protected={} origin={}",
                                    page.origin.contains("protected=true"),
                                    dispatch.turn_origin()
                                ));
                                data.record(clock, "invalid_boundary_not_trapped");
                                return;
                            }
                            data.continuation_trapped = true;
                            data.trapped_protected = Some(page.origin.contains("protected=true"));
                            data.trapped_origin = Some(dispatch.turn_origin());
                            data.trapped_after_requester = data.requester_control.is_some();
                            data.trapped_page = Some(page.task);
                            data.trapped_nonce =
                                request.operation.as_ref().map(|probe| probe.nonce);
                            data.record(clock, "paid_pair_foreground_continuation_trapped");
                        }
                        record_b_trace(
                            &trace,
                            clock,
                            "fixture",
                            "executor_unrelated_continuation_trapped".into(),
                        );
                        let _ = continuation.acquire().await;
                    }
                    _ => {}
                }
            })
        }
    }));
    // Seed the natural unpaired page through actual scoped receiver demand.
    // No publisher Wake is created: the later authenticated Wake must still
    // replace this exact original page and pay its protected prefix/resume.
    executor.request_sibling_pull_for_test(&source.identity.public());
    super::cold_account_setup(arrived.acquire())
        .await
        .unwrap_or_else(|error| {
            panic!(
                "the real natural tail must arrive: {error:?}; pages={:?}; evidence={:?}",
                pages.lock().unwrap().summary(),
                gates.evidence.lock().unwrap()
            )
        })
        .unwrap()
        .forget();
    // Change the actual full-scope digest after the held snapshot. The newer
    // Wake must create a nonempty partial prefix, not an empty comparison that
    // would legitimately retire as soon as the old tail is repaid.
    partial_keys.lock().unwrap().push(
        crate::node::account_documents::sync::seed_legacy_control_page_for_test(
            source,
            crate::eventlog::ConversationId::new([68; 32]),
        ),
    );
    // The normal publisher already owes this revision. A second direct Wake
    // can occupy the socket that the replacement prefix needs.
    source.note_account_local_change();
    let (_, revision) = source.account_wake_token_for_test();
    super::cold_account_setup(async {
        super::observe_account_fixture_condition(|| {
            source_wake.lock().unwrap().confirmed_at(revision).is_some()
        })
        .await;
        prefix_arrived.acquire().await
    })
    .await
    .unwrap_or_else(|error| {
        let acknowledged = source_wake.lock().unwrap().confirmed_at(revision).is_some();
        panic!(
            "the real publisher must receive the executor's WakeAck and the protected prefix must arrive: {error:?}; acknowledged={acknowledged}; evidence={:?}",
            gates.evidence.lock().unwrap()
        )
    })
    .unwrap()
    .forget();
    assert!(
        gates.original.is_closed(),
        "the cancelled tail must release its responder before the protected prefix arrives"
    );
    gates.prefix.close();
    super::cold_account_setup(resume_arrived.acquire())
        .await
        .unwrap_or_else(|error| {
            panic!(
                "the exact protected resume must arrive: {error:?}; pages={:?}; evidence={:?}",
                pages.lock().unwrap().summary(),
                gates.evidence.lock().unwrap()
            )
        })
        .unwrap()
        .forget();
    gates
}

async fn retire_same_source_workers(
    devices: &[(&str, Arc<Node>)],
    servers: &mut tokio::task::JoinSet<()>,
) -> bool {
    for (_, node) in devices {
        node.runtime_work.close();
    }
    servers.shutdown().await;
    let mut drained = true;
    for (_, node) in devices {
        drained &= tokio::time::timeout(Duration::from_secs(5), node.runtime_work.drain())
            .await
            .is_ok();
    }
    drained
}

fn exact_private_receipt(
    requester_node: &Node,
    source_node: &Node,
    group: ConversationId,
    id: AccountGroupOperationId,
    requester: &crate::node::account_group::operations::AccountGroupOperationStatus,
    source: &crate::node::account_group::operations::AccountGroupOperationStatus,
) -> bool {
    requester.phase == AccountGroupOperationPhase::Committed
        && source.phase == AccountGroupOperationPhase::Committed
        && requester.committed_events == source.committed_events
        && requester_node
            .account_group_operation_inputs()
            .into_iter()
            .any(|(_, _, frame)| {
                frame.group == group
                    && frame.proof.public() == source_node.identity.public()
                    && frame.projection.results.iter().any(|result| {
                        result.reference.id == id
                            && result.reference.origin.public() == requester_node.identity.public()
                            && result.reference.executor.device == source_node.identity.public()
                            && result.status.phase == AccountGroupOperationPhase::Committed
                            && result.status.committed_events == requester.committed_events
                    })
            })
}

async fn run_same_source_receipt(scenario: SameSourceScenario) {
    use futures_util::FutureExt;
    let other_selected = matches!(
        scenario,
        SameSourceScenario::OtherSelected
            | SameSourceScenario::OtherSelectedPreparation
            | SameSourceScenario::PaidBoundary
    );
    let paid_boundary = matches!(scenario, SameSourceScenario::PaidBoundary);
    let held_executor_preparation =
        matches!(scenario, SameSourceScenario::OtherSelectedPreparation);
    let preparation_wake = matches!(scenario, SameSourceScenario::InterruptedPreparation);
    let dir = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let owner = node(&dir.path().join("owner"), &account);
    let reference = node(&dir.path().join("reference"), &account);
    let external = node(&dir.path().join("external"), &Account::generate());
    let other = other_selected.then(|| node(&dir.path().join("other"), &account));
    // Keep the paid-boundary result below the existing A head in Control
    // ordering. Random IDs could avoid the late lower-key comparison path.
    // These IDs cannot collide with the separate legacy rows 1..=68.
    let (other_group, group) = if paid_boundary {
        (
            ConversationId::new([0xd0; 32]),
            ConversationId::new([0xe0; 32]),
        )
    } else {
        (new_channel_id(), new_channel_id())
    };
    let genesis = Event::new(
        &owner.identity,
        group,
        1,
        vec![],
        1,
        1,
        EventKind::MembershipChange,
        ChannelMeta {
            name: "Before same-source hold".into(),
            members: vec![owner.identity.public(), external.identity.public()],
            epoch: 0,
            owner: owner.user_id(),
        }
        .encode(),
    );
    let pending = DeviceIdentity::generate();
    let invitation = Event::new(
        &owner.identity,
        group,
        2,
        vec![genesis.id],
        2,
        2,
        EventKind::MembershipChange,
        ChannelMeta {
            name: "Before same-source hold".into(),
            members: vec![
                owner.identity.public(),
                external.identity.public(),
                pending.public(),
            ],
            epoch: 1,
            owner: owner.user_id(),
        }
        .encode_invitation(),
    );
    for target in [&owner, &external] {
        install(target, &genesis);
        install(target, &invitation);
    }
    link(&owner, &reference);
    link(&reference, &owner);
    if let Some(other) = &other {
        for peer in [&owner, &reference] {
            link(other, peer);
            link(peer, other);
        }
        let first = Event::new(
            &other.identity,
            other_group,
            1,
            vec![],
            1,
            1,
            EventKind::MembershipChange,
            ChannelMeta {
                name: "Other executor".into(),
                members: vec![other.identity.public(), external.identity.public()],
                epoch: 0,
                owner: other.user_id(),
            }
            .encode(),
        );
        let invited = Event::new(
            &other.identity,
            other_group,
            2,
            vec![first.id],
            2,
            2,
            EventKind::MembershipChange,
            ChannelMeta {
                name: "Other executor".into(),
                members: vec![
                    other.identity.public(),
                    external.identity.public(),
                    pending.public(),
                ],
                epoch: 1,
                owner: other.user_id(),
            }
            .encode_invitation(),
        );
        for target in [other, &external] {
            install(target, &first);
            install(target, &invited);
        }
    }
    // Import the immutable prefix through the real background workers before
    // arming a held request. Row 66 then creates genuine source demand;
    // the operation budgets must not include cold replication of rows 1..65.
    let partial_keys = Arc::new(Mutex::new(Vec::new()));
    for value in 1..=65u8 {
        partial_keys.lock().unwrap().push(
            crate::node::account_documents::sync::seed_legacy_control_page_for_test(
                &owner,
                crate::eventlog::ConversationId::new([value; 32]),
            ),
        );
    }
    let prefix_metadata = Arc::new(
        partial_keys
            .lock()
            .unwrap()
            .iter()
            .map(|key| owner.account_document_meta(key).unwrap())
            .collect::<Vec<_>>(),
    );
    let mut siblings = vec![owner.clone(), reference.clone()];
    siblings.extend(other.iter().cloned());
    let mut cold_scopes = Vec::new();
    for (target_index, target) in siblings.iter().enumerate() {
        let mut peers = Vec::new();
        for (peer_index, peer) in siblings.iter().enumerate() {
            if peer.user_id() == target.user_id() {
                continue;
            }
            let scope = Arc::new(Mutex::new(ColdControlScope::default()));
            cold_scopes.push((
                target_index,
                peer_index,
                target.clone(),
                peer.clone(),
                scope.clone(),
            ));
            peers.push((peer.identity.public(), Arc::downgrade(peer), scope));
        }
        *target.account_client_test_hook.lock().unwrap() = Some(Arc::new({
            let target = Arc::downgrade(target);
            let expected = prefix_metadata.clone();
            let current_keys = partial_keys.clone();
            move |public, event| {
                let Some((_, peer, scope)) = peers.iter().find(|(exact, _, _)| *exact == public)
                else {
                    return;
                };
                let corpus = (event == "document_scope_settled scope=Control")
                    .then(|| {
                        target
                            .upgrade()
                            .zip(peer.upgrade())
                            .and_then(|(target, peer)| {
                                let keys = current_keys.lock().unwrap().clone();
                                let mut corpus = ColdControlCorpus {
                                    rows: keys.len(),
                                    tail: None,
                                };
                                for (index, key) in keys.iter().enumerate() {
                                    let meta = peer.account_document_meta(key)?;
                                    if expected
                                        .get(index)
                                        .is_some_and(|expected| expected != &meta)
                                        || target.account_document_meta(key).as_ref() != Some(&meta)
                                    {
                                        return None;
                                    }
                                    corpus.tail = Some((meta.revision, meta.content_hash));
                                }
                                Some(corpus)
                            })
                    })
                    .flatten();
                scope.lock().unwrap().observe_corpus(&event, corpus);
            }
        }));
    }
    let mut devices = vec![
        ("owner", owner.clone()),
        ("reference", reference.clone()),
        ("external", external.clone()),
    ];
    if let Some(other) = &other {
        devices.push(("other", other.clone()));
    }
    let mut endpoints = Vec::new();
    let mut listeners = Vec::new();
    for (name, target) in &devices {
        target
            .set_device_sync_category(SyncCategory::History, false)
            .unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        configure(target, &dir.path().join(name), address.port());
        endpoints.push(address);
        listeners.push((target.clone(), listener));
    }
    // No discovery worker runs in this fixture. Renew only the existing live
    // edges at phase boundaries so setup cannot consume the next phase's lease.
    let refresh_presence = || {
        for ((_, right), address) in devices.iter().zip(&endpoints) {
            for (_, left) in &devices {
                if left.user_id() != right.user_id() {
                    advertise_configured_peer(left, right, *address);
                }
            }
        }
    };
    refresh_presence();
    // Complete the initial discovery writes before any finite comparison.
    // Later renewals retain these exact proofs, including at admission.
    for (_, node) in &devices {
        node.cached_peer_snapshot_async().await.unwrap();
    }
    let mut servers = tokio::task::JoinSet::new();
    let requester_boot = reference.account_wake_token_for_test();
    let mut requester_start = None;
    let mut paid_owner_start = None;
    for (target, listener) in listeners {
        let gated_requester = !other_selected && Arc::ptr_eq(&target, &reference);
        if gated_requester || (paid_boundary && Arc::ptr_eq(&target, &owner)) {
            let (start, gate) = oneshot::channel();
            if gated_requester {
                requester_start = Some(start);
            } else {
                paid_owner_start = Some(start);
            }
            servers.spawn(async move {
                Box::pin(target.run_accept_loop_with_wake_gate(listener, gate)).await;
            });
        } else {
            servers.spawn(async move {
                Box::pin(target.run_accept_loop(listener)).await;
            });
        }
    }
    owner.publish_account_group_access(&mut None);
    if let Some(other) = &other {
        other.publish_account_group_access(&mut None);
    }
    let current_prefix_counts = || {
        siblings
            .iter()
            .map(|node| verified_prefix_counts(node, &prefix_metadata))
            .collect::<Vec<_>>()
    };
    let cold = super::cold_account_setup(async {
        let required = (prefix_metadata.len(), prefix_metadata.len());
        let mut paid_boot = None;
        loop {
            let counts = current_prefix_counts();
            let mut all_ready = true;
            for (target_index, peer_index, node, peer, scope) in &cold_scopes {
                if counts[*target_index] != required || counts[*peer_index] != required {
                    all_ready = false;
                    continue;
                }
                let capable = super::has_account_group_operation_support(
                    node,
                    peer,
                    Some(AccountGroupOperationKind::Rename),
                );
                // A failed probe retires cached support even after every row
                // was consumed. The next periodic reconciliation is outside
                // the cold budget. Ask the receiver's worker once, then wait
                // for real authenticated support in this exact direction.
                let request = {
                    let mut state = scope.lock().unwrap();
                    // The simultaneous hosts share peer admission across scopes.
                    // Finish active startup pages before the role pulls. No
                    // further idle condition applies to the timed operation.
                    all_ready &= state.ready_for_role_page(capable);
                    state.take_capability_request(capable)
                };
                if request {
                    node.request_sibling_pull_for_test(&peer.identity.public());
                }
            }
            // B needs A's real publisher to replace the held natural read
            // later. A rejected cold dial would cool that route for the
            // entire test. Start it once the competing passes have drained.
            if all_ready && let Some(start) = paid_owner_start.take() {
                paid_boot = Some(owner.account_wake_token_for_test());
                start
                    .send(())
                    .expect("the source publisher must still be live");
            }
            if all_ready
                && paid_boot.is_none_or(|token| {
                    other
                        .as_ref()
                        .is_some_and(|executor| executor.received_wake_for_test(&owner, token))
                })
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
    if let Err(error) = cold {
        let counts = current_prefix_counts();
        let directions = cold_scopes
            .iter()
            .map(|(target, peer_index, node, peer, scope)| {
                let capability = super::has_account_group_operation_support(
                    node,
                    peer,
                    Some(AccountGroupOperationKind::Rename),
                );
                let state = {
                    let scope = scope.lock().unwrap();
                    (
                        scope.settled,
                        scope.paired,
                        scope.capability_requested,
                        scope.directory_busy,
                        scope.optional_busy,
                    )
                };
                (
                    *target,
                    *peer_index,
                    capability,
                    counts[*target],
                    counts[*peer_index],
                    state,
                )
            })
            .collect::<Vec<_>>();
        for (_, node) in &devices {
            node.runtime_work.close();
        }
        servers.shutdown().await;
        let mut drained = true;
        for (_, node) in &devices {
            if tokio::time::timeout(Duration::from_secs(5), node.runtime_work.drain())
                .await
                .is_err()
            {
                drained = false;
            }
        }
        if !drained {
            let retained = dir.keep();
            eprintln!(
                "cold same-source work did not retire; retaining private fixture store at {retained:?}"
            );
        }
        panic!(
            "real capabilities and required cold state must precede role-page bootstrap: {error:?}; expected_prefix={} siblings=(owner,reference,other) directions=(target,peer,capability,target_(present,consumed),peer_(present,consumed),(settled,paired,requested,directory_busy,optional_busy)) {directions:?}",
            prefix_metadata.len()
        );
    }
    // Keep the large role exchange boxed, as in the shared setup owner.
    Box::pin(async {
        super::message_action_reference::pull_reference_action_control(
            &reference,
            &owner,
            endpoints[0],
            group,
        )
        .await;
        if let Some(other) = &other {
            super::message_action_reference::pull_reference_action_control(
                &reference,
                other,
                endpoints[3],
                other_group,
            )
            .await;
        }
    })
    .await;
    assert_eq!(
        reference.account_group_access(group).unwrap().role,
        AccountGroupRole::Owner
    );
    assert!(reference.channel_members(group).is_empty());
    assert!(reference.pending_account_operation_sources().is_empty());
    let last = crate::node::AccountDocumentKey::GroupLegacyOperation {
        channel: hex::encode([66; 32]),
        source_device: owner.user_id(),
    };
    assert!(
        siblings
            .iter()
            .all(|node| node.account_document_meta(&last).is_none()),
        "the controlled tail must remain absent until the hold hooks are armed"
    );

    let b_trace: BTrace = Arc::new(Mutex::new(std::collections::VecDeque::new()));
    let b_critical = Arc::new(Mutex::new(CriticalControlTrace::default()));
    let b_clock = std::time::Instant::now();
    let b_active = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (b_requester_scope, requester_b_scope) = if let Some(other) = &other {
        let scope = |reader: &Arc<Node>, source: &Arc<Node>| {
            cold_scopes
                .iter()
                .find(|(_, _, node, peer, _)| {
                    Arc::ptr_eq(node, reader) && Arc::ptr_eq(peer, source)
                })
                .expect("each sibling direction was observed from bootstrap")
                .4
                .clone()
        };
        (scope(other, &reference), scope(&reference, other))
    } else {
        Default::default()
    };
    let b_requester_pages = Arc::new(Mutex::new(ControlTestPages::default()));
    let b_requester_wake = Arc::new(Mutex::new(ExecutorWake::default()));
    let b_source_wake = Arc::new(Mutex::new(ExecutorWake::default()));
    if let Some(other) = &other {
        let previous = other.account_client_test_hook.lock().unwrap().clone();
        *other.account_client_test_hook.lock().unwrap() = Some(Arc::new({
            let critical = b_critical.clone();
            let active = b_active.clone();
            let requester = reference.identity.public();
            let source_a = owner.identity.public();
            let own = other.identity.public();
            let scope = b_requester_scope.clone();
            let pages = b_requester_pages.clone();
            let wake = b_requester_wake.clone();
            let source_wake = b_source_wake.clone();
            move |peer, phase| {
                if let Some(previous) = &previous {
                    previous(peer.clone(), phase.clone());
                }
                let side = if peer == requester {
                    if held_executor_preparation && phase.starts_with("wake_") {
                        wake.lock().unwrap().observe_executor(&phase);
                    }
                    scope.lock().unwrap().observe(&phase, false);
                    pages.lock().unwrap().observe(&phase);
                    "B_to_requester"
                } else if peer == source_a {
                    if paid_boundary && phase.starts_with("wake_") {
                        source_wake.lock().unwrap().observe_executor(&phase);
                    }
                    "B_to_A"
                } else if peer == own {
                    "B_publication"
                } else {
                    return;
                };
                critical.lock().unwrap().client(
                    b_clock,
                    side,
                    &phase,
                    active.load(std::sync::atomic::Ordering::Acquire),
                );
            }
        }));
    }
    let executor_natural = Arc::new(Semaphore::new(0));
    let executor_paired = Arc::new(Semaphore::new(0));
    let _executor_preparation_release = ReleaseReadOnDrop(executor_natural.clone());
    let _executor_pair_release = ReleaseReadOnDrop(executor_paired.clone());
    let executor_fault_armed = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let executor_natural_seen = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let executor_paired_seen = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let executor_paired_task = Arc::new(Mutex::new(None));
    let executor_rejected_requests = Arc::new(Mutex::new([0_u64; 3]));
    if held_executor_preparation {
        let exact = other.as_ref().unwrap().identity.public();
        *reference.account_session_test_hook.lock().unwrap() = Some(Arc::new({
            let pages = b_requester_pages.clone();
            let armed = executor_fault_armed.clone();
            let natural = executor_natural.clone();
            let paired = executor_paired.clone();
            let natural_seen = executor_natural_seen.clone();
            let paired_seen = executor_paired_seen.clone();
            let paired_task = executor_paired_task.clone();
            let rejected = executor_rejected_requests.clone();
            move |peer, frame| {
                let pages = pages.clone();
                let armed = armed.clone();
                let natural = natural.clone();
                let paired = paired.clone();
                let natural_seen = natural_seen.clone();
                let paired_seen = paired_seen.clone();
                let paired_task = paired_task.clone();
                let rejected = rejected.clone();
                let exact = exact.clone();
                Box::pin(async move {
                    if peer != exact || !armed.load(std::sync::atomic::Ordering::Acquire) {
                        return;
                    }
                    let AccountHistoryFrame::DocumentsRequest { body } = frame else {
                        return;
                    };
                    let Some(request) =
                        crate::node::account_documents::wire::DocumentRequest::decode(&body)
                    else {
                        return;
                    };
                    if request.domain != AccountDocumentDomain::GroupControl {
                        return;
                    }
                    let page = pages.lock().unwrap().live_request(&request);
                    let Some(page) = page else {
                        let mut counts = rejected.lock().unwrap();
                        counts[0] = counts[0].saturating_add(1);
                        return;
                    };
                    let Some(dispatch) = page.dispatch() else {
                        let mut counts = rejected.lock().unwrap();
                        counts[1] = counts[1].saturating_add(1);
                        return;
                    };
                    if !dispatch.unpaired_background() && !dispatch.paired {
                        let mut counts = rejected.lock().unwrap();
                        counts[2] = counts[2].saturating_add(1);
                    }
                    if dispatch.unpaired_background()
                        && !natural_seen.swap(true, std::sync::atomic::Ordering::AcqRel)
                    {
                        let _ = natural.acquire().await;
                    } else if dispatch.paired
                        && natural_seen.load(std::sync::atomic::Ordering::Acquire)
                    {
                        let hold = {
                            let mut captured = paired_task.lock().unwrap();
                            if captured.is_none() {
                                *captured = Some(page.task);
                                true
                            } else {
                                false
                            }
                        };
                        if hold {
                            paired_seen.store(true, std::sync::atomic::Ordering::Release);
                            let _ = paired.acquire().await;
                        }
                    }
                })
            }
        }));
    }
    // Keep the setup interval too: a natural Control read may legitimately
    // yield to authenticated publication before either operation is admitted.
    let abort_trace: BTrace = Arc::new(Mutex::new(std::collections::VecDeque::new()));
    let prefix_consumption = || {
        siblings
            .iter()
            .enumerate()
            .map(|(index, current)| {
                let consumed = prefix_metadata
                    .iter()
                    .filter(|meta| current.operation_input_consumed_for_test(meta))
                    .count();
                (index, consumed, prefix_metadata.len())
            })
            .collect::<Vec<_>>()
    };
    let cold_prefix_consumed = prefix_consumption();
    eprintln!("diagnostic_cold_prefix_consumed={cold_prefix_consumed:?}");
    record_b_trace(
        &abort_trace,
        b_clock,
        "fixture",
        format!("cold_prefix_consumed={cold_prefix_consumed:?}"),
    );
    let active_a_page = Arc::new(Mutex::new(None::<tokio::task::Id>));
    let control_pages = Arc::new(Mutex::new(ControlTestPages::default()));
    let classes = Arc::new(Mutex::new(Vec::new()));
    let aborts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let held_pages = Arc::new(Mutex::new(Vec::<(tokio::task::Id, usize)>::new()));
    // The exact preemption contract begins at the authenticated held read,
    // not earlier natural publication/cold setup traffic.
    let abort_window = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let retired = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let preparation_candidate =
        Arc::new(Mutex::new(None::<(tokio::task::Id, std::sync::Weak<()>)>));
    let preparation_cancelled = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let preparation_wake_acknowledged = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let interrupted_pair_failed = Arc::new(std::sync::atomic::AtomicBool::new(false));
    *reference.account_client_test_hook.lock().unwrap() = Some(Arc::new({
        let interrupted_pair_failed = interrupted_pair_failed.clone();
        let classes = classes.clone();
        let aborts = aborts.clone();
        let held_pages = held_pages.clone();
        let abort_window = abort_window.clone();
        let retired = retired.clone();
        let exact_owner = owner.identity.public();
        let exact_requester = reference.identity.public();
        let exact_other = other.as_ref().map(|other| other.identity.public());
        let requester_b_scope = requester_b_scope.clone();
        let wake = b_requester_wake.clone();
        let b_trace = b_trace.clone();
        let b_critical = b_critical.clone();
        let b_active = b_active.clone();
        let abort_trace = abort_trace.clone();
        let active_a_page = active_a_page.clone();
        let control_pages = control_pages.clone();
        let preparation_candidate = preparation_candidate.clone();
        let preparation_cancelled = preparation_cancelled.clone();
        move |peer, phase| {
            if peer == exact_owner {
                control_pages.lock().unwrap().observe(&phase);
                if preparation_candidate
                    .lock()
                    .unwrap()
                    .as_ref()
                    .is_some_and(|(task, _)| {
                        phase == format!("control_cancel task={task:?} reason=same_source")
                    })
                {
                    preparation_cancelled.store(true, std::sync::atomic::Ordering::Release);
                }
            }
            let side = if peer == exact_owner {
                Some("requester_to_A")
            } else if exact_other.as_ref() == Some(&peer) {
                if held_executor_preparation {
                    if phase.starts_with("wake_") {
                        wake.lock().unwrap().observe_publisher(&phase);
                    }
                    requester_b_scope.lock().unwrap().observe(&phase, false);
                }
                Some("requester_to_B")
            } else if peer == exact_requester {
                Some("requester_publication")
            } else {
                None
            };
            if let Some(side) = side {
                b_critical.lock().unwrap().client(
                    b_clock,
                    side,
                    &phase,
                    b_active.load(std::sync::atomic::Ordering::Acquire),
                );
            }
            if b_active.load(std::sync::atomic::Ordering::Relaxed)
                && (peer == exact_owner
                    || exact_other.as_ref() == Some(&peer)
                    || peer == exact_requester)
            {
                record_b_trace(
                    &b_trace,
                    b_clock,
                    if peer == exact_owner {
                        "requester_to_A"
                    } else if peer == exact_requester {
                        "requester_publication"
                    } else {
                        "requester_to_B"
                    },
                    phase.clone(),
                );
            }
            if peer != exact_owner {
                return;
            }
            // Cursor.domain may name a skipped domain from another lane.
            // Negotiation identifies the actual GroupControl exchange task.
            let starts_page = phase.starts_with("negotiation_begin domain=Some(GroupControl)");
            let ends_page = phase.starts_with("page_end ")
                && tokio::task::try_id().is_some()
                && tokio::task::try_id() == *active_a_page.lock().unwrap();
            if phase.starts_with("control_dispatch ") {
                *active_a_page.lock().unwrap() = None;
            } else if starts_page {
                *active_a_page.lock().unwrap() = tokio::task::try_id();
            }
            if starts_page
                || ends_page
                || phase.starts_with("control_turn_origin ")
                || phase.starts_with("control_dispatch ")
                || phase.starts_with("control_owned_abort ")
                || phase == "control_pair_retired"
            {
                record_b_trace(
                    &abort_trace,
                    b_clock,
                    "requester_to_A",
                    format!(
                        "page_task={:?} held_window={} {phase}",
                        *active_a_page.lock().unwrap(),
                        abort_window.load(std::sync::atomic::Ordering::Acquire)
                    ),
                );
            }
            if ends_page {
                if preparation_wake
                    && abort_window.load(std::sync::atomic::Ordering::Acquire)
                    && !retired.load(std::sync::atomic::Ordering::Acquire)
                    && !["outcome=ok", "scope=Control", "completed=true"]
                        .iter()
                        .all(|field| phase.split_ascii_whitespace().any(|part| part == *field))
                {
                    // A later retry cannot erase the interruption of either comparison.
                    interrupted_pair_failed.store(true, std::sync::atomic::Ordering::Release);
                }
                *active_a_page.lock().unwrap() = None;
            }
            if phase.starts_with("control_turn_origin") || phase.starts_with("control_dispatch") {
                let mut rows = classes.lock().unwrap();
                if rows.len() == 16 {
                    rows.remove(0);
                }
                rows.push(phase);
            } else if phase == "control_pair_retired" {
                retired.store(true, std::sync::atomic::Ordering::Release);
            } else if phase.starts_with("control_cancel task=")
                && abort_window.load(std::sync::atomic::Ordering::Acquire)
                && let Some((_, count)) =
                    held_pages.lock().unwrap().iter_mut().find(|(task, _)| {
                        phase.starts_with(&format!("control_cancel task={task:?} "))
                    })
            {
                *count += 1;
                aborts.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
        }
    }));
    let release = Arc::new(Semaphore::new(0));
    let _release_on_drop = ReleaseReadOnDrop(release.clone());
    let (arrived, held) = oneshot::channel();
    let arrived = Arc::new(Mutex::new(Some(arrived)));
    let (resumed_signal, resumed_wait) = oneshot::channel();
    let resumed_signal = Arc::new(Mutex::new(Some(resumed_signal)));
    let resumed_release = Arc::new(Semaphore::new(0));
    let _resumed_release_on_drop = ReleaseReadOnDrop(resumed_release.clone());
    let active_operation = Arc::new(Mutex::new(None));
    *owner.account_client_test_hook.lock().unwrap() = Some(Arc::new({
        let source = Arc::downgrade(&owner);
        let active_operation = active_operation.clone();
        let trace = abort_trace.clone();
        let peer = reference.identity.public();
        let executor = other.as_ref().map(|node| node.identity.public());
        let source_wake = b_source_wake.clone();
        move |observed, phase| {
            if paid_boundary && executor.as_ref() == Some(&observed) && phase.starts_with("wake_") {
                source_wake.lock().unwrap().observe_publisher(&phase);
            }
            if phase.starts_with("operation_owner ")
                || phase.starts_with("operation_publication_owner ")
            {
                record_b_trace(&trace, b_clock, "A_owner_phase", phase);
            } else if phase.starts_with("operation_local_published") {
                if let Some(source) = source.upgrade() {
                    record_b_trace(
                        &trace,
                        b_clock,
                        "A_publication",
                        result_snapshot(&source, group, *active_operation.lock().unwrap()),
                    );
                }
            } else if observed == peer
                && ((phase.starts_with("control_")
                    && !phase.starts_with("control_queue")
                    && !phase.starts_with("control_refresh"))
                    || phase.starts_with("wake_")
                    || phase.starts_with("negotiation_"))
            {
                record_b_trace(&trace, b_clock, "A_to_requester", phase);
            }
        }
    }));
    let previous_reference_session = reference.account_session_test_hook.lock().unwrap().clone();
    *reference.account_session_test_hook.lock().unwrap() = Some(Arc::new({
        let previous = previous_reference_session;
        let trace = abort_trace.clone();
        let peer = owner.identity.public();
        let writer = owner.user_id();
        move |observed, frame| {
            let trace = trace.clone();
            let peer = peer.clone();
            let writer = writer.clone();
            let previous = previous.clone();
            Box::pin(async move {
                if observed == peer {
                    record_control_frame(
                        &trace,
                        b_clock,
                        "requester_receive",
                        &frame,
                        group,
                        &writer,
                    );
                }
                if let Some(previous) = previous {
                    previous(observed, frame).await;
                }
            })
        }
    }));
    let authorized_paid_dispatch = Arc::new(Mutex::new(None::<tokio::task::Id>));
    let checkpoints = Arc::new(Mutex::new(Vec::new()));
    let tail_revision = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let rejected = Arc::new(Mutex::new([0usize; 6]));
    *owner.account_session_test_hook.lock().unwrap() = Some(Arc::new({
        let authorized_paid_dispatch = authorized_paid_dispatch.clone();
        let release = release.clone();
        let checkpoints = checkpoints.clone();
        let exact_reference = reference.identity.public();
        let owner_id = owner.user_id();
        let source = Arc::downgrade(&owner);
        let requester = Arc::downgrade(&reference);
        let active_operation = active_operation.clone();
        let resumed_signal = resumed_signal.clone();
        let resumed_release = resumed_release.clone();
        let partial_keys = partial_keys.clone();
        let tail_revision = tail_revision.clone();
        let preparation_candidate = preparation_candidate.clone();
        let preparation_wake_acknowledged = preparation_wake_acknowledged.clone();
        let abort_trace = abort_trace.clone();
        let abort_window = abort_window.clone();
        let held_pages = held_pages.clone();
        let control_pages = control_pages.clone();
        let rejected = rejected.clone();
        move |peer, frame| {
            let owner_id = owner_id.clone();
            let source = source.clone();
            let requester = requester.clone();
            let active_operation = active_operation.clone();
            let resumed_signal = resumed_signal.clone();
            let resumed_release = resumed_release.clone();
            let partial_keys = partial_keys.clone();
            let tail_revision = tail_revision.clone();
            let preparation_candidate = preparation_candidate.clone();
            let preparation_wake_acknowledged = preparation_wake_acknowledged.clone();
            let abort_trace = abort_trace.clone();
            let abort_window = abort_window.clone();
            let held_pages = held_pages.clone();
            let authorized_paid_dispatch = authorized_paid_dispatch.clone();
            let release = release.clone();
            let arrived = arrived.clone();
            let checkpoints = checkpoints.clone();
            let exact_reference = exact_reference.clone();
            let control_pages = control_pages.clone();
            let rejected = rejected.clone();
            Box::pin(async move {
                if peer != exact_reference {
                    return;
                }
                record_control_frame(&abort_trace, b_clock, "A_server", &frame, group, &owner_id);
                let AccountHistoryFrame::DocumentsRequest { body } = frame else {
                    return;
                };
                let request =
                    crate::node::account_documents::wire::DocumentRequest::decode(&body).unwrap();
                if request.domain != AccountDocumentDomain::GroupControl {
                    return;
                }
                if let Some(source) = source.upgrade() {
                    record_b_trace(
                        &abort_trace,
                        b_clock,
                        "A_snapshot_start",
                        result_snapshot(&source, group, *active_operation.lock().unwrap()),
                    );
                }
                let Some(page) = control_pages.lock().unwrap().live_request(&request) else {
                    rejected.lock().unwrap()[0] += 1;
                    return;
                };
                let Some(dispatch) = page.dispatch() else {
                    rejected.lock().unwrap()[1] += 1;
                    return;
                };
                if arrived.lock().unwrap().is_some() && !dispatch.unpaired_background() {
                    let mut rejected = rejected.lock().unwrap();
                    rejected[2] += usize::from(dispatch.paired);
                    rejected[3] += usize::from(dispatch.protected);
                    rejected[4] += usize::from(!dispatch.natural_origin());
                    return;
                }
                let effective_after = request.operation.as_ref().and_then(|probe| probe.after.as_ref()).map(|after| {
                    if after.legacy_leave {
                        crate::node::account_documents::AccountDocumentKey::GroupLegacyOperation { channel: after.channel.clone(), source_device: after.source_device.clone() }
                    } else {
                        crate::node::account_documents::AccountDocumentKey::GroupOperation { channel: after.channel.clone(), source_device: after.source_device.clone() }
                    }
                }).or_else(|| request.after.clone());
                let admitted = *active_operation.lock().unwrap();
                if other_selected
                    && effective_after.is_none()
                    && let Some(id) = admitted
                {
                    // Isolate post-terminal fairness: the foreground READ
                    // snapshots after a real signed terminal publication.
                    // This observes a local watch, without another RPC.
                    let source = source.upgrade().unwrap();
                    let mut changed = source.subscribe_account_documents();
                    loop {
                        let key =
                            crate::node::account_documents::AccountDocumentKey::GroupOperation {
                                channel: hex::encode(group.as_bytes()),
                                source_device: source.user_id(),
                            };
                        let published = source.account_document(&key).unwrap().and_then(|document| crate::node::account_group::operations::wire::OperationFrame::decode(document.payload(), &source.account.public().ed25519_pub));
                        if published.is_some_and(|frame| {
                            frame.proof.public() == source.identity.public()
                                && frame.group == group
                                && frame.projection.results.iter().any(|result| {
                                    result.reference.id == id
                                        && result.status.phase
                                            == AccountGroupOperationPhase::Committed
                                })
                        }) {
                            break;
                        }
                        if changed.changed().await.is_err() {
                            return;
                        }
                    }
                }
                if effective_after.is_none()
                    && dispatch.unpaired_background()
                    && arrived.lock().unwrap().is_some()
                {
                    // The immutable prefix is already imported and its old
                    // comparisons are paid. A newer Wake may retire a candidate
                    // during preparation. Revise the same tail at the next
                    // genuine unpaired comparison, within the original cold
                    // budget; stop changing it as soon as the hold is captured.
                    let source = source.upgrade().unwrap();
                    let revision = {
                        // Capture takes this same mutex. Keep the final check,
                        // revision and synchronous publication indivisible so
                        // an old responder cannot mutate after another holds.
                        let admission = arrived.lock().unwrap();
                        if admission.is_none() {
                            return;
                        }
                        let revision =
                            tail_revision.fetch_add(1, std::sync::atomic::Ordering::AcqRel) + 1;
                        let key = crate::node::account_documents::sync::seed_legacy_control_page_revision_for_test(
                            &source,
                            crate::eventlog::ConversationId::new([66; 32]),
                            revision,
                        );
                        assert!(
                            partial_keys.lock().unwrap().last() == Some(&key),
                            "preparation may revise only the same controlled tail key"
                        );
                        revision
                    };
                    if preparation_wake && revision == 2 {
                        let lifetime = control_pages
                            .lock()
                            .unwrap()
                            .origins
                            .iter()
                            .find(|origin| origin.task == page.task)
                            .and_then(|origin| origin.lifetime.clone())
                            .expect("the first preparation request owns a live child");
                        *preparation_candidate.lock().unwrap() = Some((page.task, lifetime));
                        source.note_account_local_change();
                        send_boundary_wake(&source, &requester.upgrade().unwrap()).await;
                        preparation_wake_acknowledged
                            .store(true, std::sync::atomic::Ordering::Release);
                    }
                }
                if !matches!(
                    &effective_after,
                    Some(
                        crate::node::account_documents::AccountDocumentKey::GroupLegacyOperation { .. }
                    )
                ) {
                    rejected.lock().unwrap()[5] += 1;
                    return;
                }
                checkpoints.lock().unwrap().push((
                    request.version,
                    effective_after.clone(),
                    request.known_digest,
                    request.operation.as_ref().map(|probe| probe.known_digest),
                ));
                let signal = arrived.lock().unwrap().take();
                if let Some(signal) = signal {
                    // This is a completed SessionReady and an authenticated
                    // read, not an accepted operation or mutation transaction.
                    assert!(
                        tail_revision.load(std::sync::atomic::Ordering::Acquire) > 0
                            && partial_keys.lock().unwrap().len() == 66,
                        "the held tail must follow the prepared prefix and its one new row"
                    );
                    let operation_key =
                        crate::node::account_documents::AccountDocumentKey::GroupOperation {
                            channel: hex::encode(group.as_bytes()),
                            source_device: owner_id.clone(),
                        };
                    assert!(
                        effective_after
                            .as_ref()
                            .is_some_and(|after| operation_key < *after),
                        "the new terminal result must sort before the preserved partial checkpoint"
                    );
                    let task = page.task;
                    held_pages.lock().unwrap().push((task, 0));
                    abort_window.store(true, std::sync::atomic::Ordering::Release);
                    record_b_trace(
                        &abort_trace,
                        b_clock,
                        "fixture",
                        format!("A_original_read_held page_task={:?}", Some(page.task)),
                    );
                    let _ = signal.send(());
                    let _ = release.acquire().await;
                } else if other_selected
                    && (!matches!(scenario, SameSourceScenario::OtherSelected)
                        || *authorized_paid_dispatch.lock().unwrap() == Some(page.task))
                    && !held_executor_preparation
                    && admitted.is_some_and(|id| {
                        requester.upgrade().is_some_and(|requester| {
                            requester.account_group_operation_inputs().into_iter().any(
                                |(_, _, frame)| {
                                    frame.group == group
                                        && frame.projection.results.iter().any(|result| {
                                            result.reference.id == id
                                                && result.status.phase
                                                    == AccountGroupOperationPhase::Committed
                                        })
                                },
                            )
                        })
                    })
                {
                    let signal = resumed_signal.lock().unwrap().take();
                    if let Some(signal) = signal {
                        assert!(
                            dispatch.protected,
                            "the paired background page must be protected from publication hints"
                        );
                        let task = page.task;
                        {
                            let mut pages = held_pages.lock().unwrap();
                            assert!(
                                pages.len() == 1 && pages[0].0 != task,
                                "the second held read owns a separate bounded page task"
                            );
                            pages.push((task, 0));
                        }
                        record_b_trace(
                            &abort_trace,
                            b_clock,
                            "fixture",
                            format!("A_paired_resume_held page_task={:?}", Some(page.task)),
                        );
                        let _ = signal.send(());
                        let _ = resumed_release.acquire().await;
                    }
                }
            })
        }
    }));
    let (paid_dispatch_arrived, paid_dispatch_wait) = oneshot::channel();
    let paid_dispatch_arrived = Arc::new(Mutex::new(Some(paid_dispatch_arrived)));
    let paid_dispatch_release = Arc::new(Semaphore::new(0));
    let _paid_dispatch_cleanup = ReleaseReadOnDrop(paid_dispatch_release.clone());
    if matches!(scenario, SameSourceScenario::OtherSelected) {
        *reference.account_control_dispatch_test_hook.lock().unwrap() = Some(Arc::new({
            let exact = owner.identity.public();
            let signal = paid_dispatch_arrived.clone();
            let release = paid_dispatch_release.clone();
            let authorized = authorized_paid_dispatch.clone();
            let operation = active_operation.clone();
            move |peer, paid_resume| {
                let signal = signal.clone();
                let release = release.clone();
                let authorized = authorized.clone();
                let operation = operation.clone();
                let exact = exact.clone();
                Box::pin(async move {
                    if !paid_resume || peer != exact {
                        return;
                    }
                    let Some(id) = *operation.lock().unwrap() else {
                        return;
                    };
                    // This is the pair's owed parked turn, after the real
                    // foreground prefix. The main task observes the unchanged
                    // full private receipt before it may release this gate.
                    let captured = signal.lock().unwrap().take();
                    if let Some(signal) = captured {
                        *authorized.lock().unwrap() = Some(tokio::task::id());
                        let _ = signal.send(id);
                        let _ = release.acquire().await;
                    }
                })
            }
        }));
    }
    let mut executor_preparation_failure = None;
    super::cold_account_setup(async {
        // Paid unchanged comparisons are idle. Publish the one controlled tail
        // only after every hold hook is armed, then use the authenticated Wake
        // to create the genuine background comparison this scenario requires.
        let tail_key =
            crate::node::account_documents::sync::seed_legacy_control_page_revision_for_test(
                &owner,
                crate::eventlog::ConversationId::new([66; 32]),
                1,
            );
        partial_keys.lock().unwrap().push(tail_key);
        tail_revision.store(1, std::sync::atomic::Ordering::Release);
        owner.note_account_local_change();
        send_boundary_wake(&owner, &reference).await;
        reference.account_sync_notify.notify_one();
        held.await?;
        if preparation_wake {
            super::observe_account_fixture_condition(|| {
                preparation_wake_acknowledged.load(std::sync::atomic::Ordering::Acquire)
            })
            .await;
        }
        Ok::<(), oneshot::error::RecvError>(())
    })
        .await
        .unwrap_or_else(|error| {
            let pages = control_pages.lock().unwrap();
            panic!(
                "the natural same-source background read must be held before admission: {error:?}; tail_revision={} checkpoints={} observed_pages={} live_pages={} preparation_cancelled={} preparation_retired={} wake_acknowledged={} rejected_missing_live_dispatch_paired_protected_origin_continuation={:?}",
                tail_revision.load(std::sync::atomic::Ordering::Acquire),
                checkpoints.lock().unwrap().len(),
                pages.pages.len(),
                pages.pages.iter().filter(|page| pages.is_active(page.task)).count(),
                preparation_cancelled.load(std::sync::atomic::Ordering::Acquire),
                preparation_candidate.lock().unwrap().as_ref().is_some_and(|(_, lifetime)| lifetime.upgrade().is_none()),
                preparation_wake_acknowledged.load(std::sync::atomic::Ordering::Acquire),
                rejected.lock().unwrap()
            )
        })
        .unwrap();
    if preparation_wake {
        // Only retirement after this live, unpaired hold can release startup Wake.
        retired.store(false, std::sync::atomic::Ordering::Release);
        let candidate = preparation_candidate.lock().unwrap();
        let (original, lifetime) = candidate
            .as_ref()
            .expect("the authenticated Wake must target the first real preparation request");
        assert!(
            preparation_cancelled.load(std::sync::atomic::Ordering::Acquire)
                && lifetime.upgrade().is_none()
                && held_pages
                    .lock()
                    .unwrap()
                    .first()
                    .is_some_and(|(task, _)| task != original)
                && tail_revision.load(std::sync::atomic::Ordering::Acquire) >= 2,
            "the retired preparation request must be replaced by a newly revised, genuinely unpaired live hold"
        );
        assert!(
            prefix_metadata
                .iter()
                .all(|meta| owner.account_document_meta(&meta.key).as_ref() == Some(meta)),
            "re-arming the tail must preserve all 65 signed prefix rows"
        );
    }
    assert!(reference.pending_account_operation_sources().is_empty());
    let preoperation_classes = classes.lock().unwrap().clone();
    assert!(
        preoperation_classes
            .iter()
            .any(|phase| phase == "control_turn_origin resumed=false replacement=false")
    );
    assert!(
        preoperation_classes
            .iter()
            .any(|phase| phase.starts_with("control_dispatch protected=false"))
    );
    refresh_presence();
    let id = reference
        .new_account_group_operation_id(&account.account_id())
        .unwrap();
    *active_operation.lock().unwrap() = Some(id);
    let admission_prefix_consumed = prefix_consumption();
    eprintln!("diagnostic_A_admission_prefix_consumed={admission_prefix_consumed:?}");
    record_b_trace(
        &abort_trace,
        b_clock,
        "fixture",
        format!("A_admission_prefix_consumed={admission_prefix_consumed:?}"),
    );
    record_b_trace(&abort_trace, b_clock, "fixture", "A_admission_begin".into());
    let a_admission = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if !other_selected {
            assert!(
                !owner.received_wake_for_test(&reference, requester_boot),
                "the requester Wake must not race cold prefix replication"
            );
        }
        reference
            .submit_account_group_operation_if(
                &account.account_id(),
                id,
                group,
                AccountGroupOperation::Rename {
                    name: "After same-source hold".into(),
                },
                |commit| {
                    let task = held_pages
                        .lock()
                        .unwrap()
                        .first()
                        .expect("the exact natural page is held")
                        .0;
                    let live = control_pages.lock().unwrap().is_active(task);
                    assert!(
                        live,
                        "the exact held natural task must be live at admission"
                    );
                    commit()
                },
            )
            .unwrap();
    }));
    if let Err(error) = a_admission {
        release.close();
        resumed_release.close();
        executor_natural.close();
        executor_paired.close();
        if !retire_same_source_workers(&devices, &mut servers).await {
            let retained = dir.keep();
            eprintln!("A admission did not retire; retaining private store at {retained:?}");
        }
        std::panic::resume_unwind(error);
    }
    record_b_trace(&abort_trace, b_clock, "fixture", "A_admitted".into());
    let receipt = tokio::time::timeout(Duration::from_secs(8), async {
        let mut observed_committed = false;
        loop {
            // A partial prefix still owes the original resume and its own
            // suffix. Keep startup Wake off their shared peer socket until
            // the scheduler retires both comparisons, inside the same budget.
            if (!preparation_wake || retired.load(std::sync::atomic::Ordering::Acquire))
                && let Some(start) = requester_start.take()
            {
                start
                    .send(())
                    .expect("requester must survive cold prefix preparation");
            }
            let requester = reference
                .account_group_operation_status(&account.account_id(), id)
                .unwrap();
            let source = owner
                .account_group_operation_status(&account.account_id(), id)
                .unwrap();
            if !observed_committed
                && source
                    .as_ref()
                    .is_some_and(|status| status.phase == AccountGroupOperationPhase::Committed)
            {
                observed_committed = true;
                record_b_trace(
                    &abort_trace,
                    b_clock,
                    "fixture",
                    "A_source_committed_first_observed".into(),
                );
            }
            if let (Some(requester), Some(source)) = (requester, source)
                && exact_private_receipt(&reference, &owner, group, id, &requester, &source)
                && (!preparation_wake || owner.received_wake_for_test(&reference, requester_boot))
            {
                break (requester, source);
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
    record_b_trace(
        &abort_trace,
        b_clock,
        "fixture",
        if receipt.is_ok() {
            "A_private_receipt"
        } else {
            "A_deadline_expired"
        }
        .into(),
    );
    if std::env::var_os("MESH_TALK_OPERATION_TRACE").is_some()
        || std::env::var("MESH_TALK_TEST_TIMING").is_ok_and(|value| value == "1")
    {
        eprintln!("A_receipt_owner_phases={:?}", abort_trace.lock().unwrap());
    }
    let before_release_requester = reference
        .account_group_operation_status(&account.account_id(), id)
        .unwrap();
    let before_release_source = owner
        .account_group_operation_status(&account.account_id(), id)
        .unwrap();
    let requester_wake_received = owner.received_wake_for_test(&reference, requester_boot);
    let mut second_id = None;
    let mut executor_boundary = None;
    let other_receipt = if let Some(other) = &other {
        if receipt.is_ok() && executor_preparation_failure.is_none() {
            refresh_presence();
            let needs_independent_scope = matches!(scenario, SameSourceScenario::OtherSelected);
            if needs_independent_scope {
                // This variant measures the requester's selected-B preemption.
                // Let B's existing worker finish its unrelated A scope, including
                // the exact newly introduced tail, before the requester opens
                // its paid resume socket. PaidBoundary faults B's incoming lane.
                assert!(second_id.is_none());
                let keys = partial_keys.lock().unwrap().clone();
                assert_eq!(keys.len(), 66);
                let tail = owner.account_document_meta(keys.last().unwrap()).unwrap();
                let expected = ColdControlCorpus {
                    rows: keys.len(),
                    tail: Some((tail.revision, tail.content_hash)),
                };
                let scope = &cold_scopes
                    .iter()
                    .find(|(_, _, node, peer, _)| {
                        node.user_id() == other.user_id() && peer.user_id() == owner.user_id()
                    })
                    .unwrap()
                    .4;
                // The controlled tail was seeded directly into storage while
                // preparing A's read. Advertise that fixture publication only
                // after A's receipt, before opening the protected paid page.
                let mut requested = false;
                let mut reverse_requested = false;
                super::cold_account_setup(async {
                    assert_eq!(paid_dispatch_wait.await.expect("A paid resume reaches preparation"), id);
                    // WakeAck only confirms delivery of the hint. Let B consume
                    // the requester's current input and retire its read before
                    // advertising A's tail, so the requester cannot preempt the
                    // very comparison whose settlement we are waiting for.
                    send_boundary_wake(&reference, other).await;
                    super::observe_account_fixture_condition(|| {
                        executor_has_processed_current_inputs(other, [&reference], group, &b_requester_scope)
                            && b_requester_scope.lock().unwrap().latest_read_retired()
                    }).await;
                    owner.note_account_local_change();
                    send_boundary_wake(&owner, other).await;
                    assert_eq!(held_pages.lock().unwrap().len(), 1, "B preparation precedes the second wire hold");
                    loop {
                        if other.account_document_meta(&tail.key).as_ref() == Some(&tail)
                            && executor_has_processed_current_inputs(other, [&owner, &reference], group, &b_requester_scope)
                        {
                            // A matching tail and consumed inputs do not imply
                            // equal Control digests. If B learned a newer row,
                            // first let A's real worker pull it from B. Another
                            // B-to-A comparison alone cannot repair that gap.
                            if control_source_behind(&owner, other) {
                                if !reverse_requested {
                                    reverse_requested = true;
                                    owner.request_sibling_pull_for_test(&other.identity.public());
                                }
                            } else {
                                let aligned_after_import = reverse_requested
                                    && !control_source_behind(other, &owner);
                                // Recheck settlement after the store reads.
                                let renew = {
                                    let state = scope.lock().unwrap();
                                    if state.ready_for(expected) {
                                        break;
                                    }
                                    !requested && (state.needs_fresh_read(expected)
                                        || aligned_after_import && state.needs_post_import_read(expected))
                                };
                                if renew {
                                    requested = true;
                                    other.request_sibling_pull_for_test(&owner.identity.public());
                                }
                            }
                        }
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                })
                .await
                .unwrap_or_else(|error| {
                    let (settled, paired, matches, retired) = {
                        let state = scope.lock().unwrap();
                        (state.settled, state.paired, state.settled_corpus == Some(expected), state.latest_read_retired())
                    };
                    let owner_behind = control_source_behind(&owner, other);
                    let other_behind = control_source_behind(other, &owner);
                    let requester_retired = b_requester_scope.lock().unwrap().latest_read_retired();
                    let inputs = executor_has_processed_current_inputs(other, [&owner, &reference], group, &b_requester_scope);
                    panic!(
                        "B's exact unrelated Control scope must settle before B admission: {error:?}; settled={settled} paired={paired} corpus_matches={matches} read_retired={retired} requester_retired={requester_retired} inputs_ready={inputs} requested={requested} reverse_requested={reverse_requested} owner_behind={owner_behind} other_behind={other_behind} tail_matches={} dispatch_released={}",
                        other.account_document_meta(&tail.key).as_ref() == Some(&tail),
                        paid_dispatch_release.is_closed(),
                    );
                });
                assert!(owner.account_document_meta(&tail.key).as_ref() == Some(&tail));
                assert!(!resumed_release.is_closed());
                assert_eq!(
                    held_pages.lock().unwrap().len(),
                    1,
                    "B preparation must not issue the paid resume wire read"
                );
                paid_dispatch_release.close();
            }
            if !held_executor_preparation {
                tokio::time::timeout(Duration::from_secs(8), resumed_wait)
                    .await
                    .expect("completed operation must yield a paired background page")
                    .unwrap();
            }

            assert!(
                !reference.pending_account_operation_sources().contains(&(
                    owner.identity.public().ed25519_pub,
                    owner.identity.public().x25519_pub
                )),
                "A is terminal before B is admitted"
            );
            let held_before_b_setup = needs_independent_scope.then(|| {
                let held = held_pages.lock().unwrap().last().unwrap().0;
                assert!(control_pages.lock().unwrap().is_active(held));
                (held, checkpoints.lock().unwrap().last().unwrap().clone())
            });
            if paid_boundary {
                // This variant faults B's unrelated incoming-hint scheduler,
                // not the parent's selected-B-vs-held-A boundary. Finish that
                // exact warmup pair before rows 67/68 create a different pair.
                retired.store(false, std::sync::atomic::Ordering::Release);
                release.close();
                resumed_release.close();
                super::cold_account_setup(async {
                    while !retired.load(std::sync::atomic::Ordering::Acquire)
                        || !partial_keys.lock().unwrap().iter().all(|key| {
                            reference.account_document_meta(key).is_some()
                        })
                    {
                        tokio::time::sleep(Duration::from_millis(20)).await;
                    }
                })
                .await
                .unwrap_or_else(|error| panic!("the exact parent pair must retire before the independent fault: {error:?}; trace={:?}", abort_trace.lock().unwrap()));
                record_b_trace(
                    &abort_trace,
                    b_clock,
                    "fixture",
                    "parent_pair_retired_before_new_fault".into(),
                );
            }
            let independent_preparation = std::panic::AssertUnwindSafe(async {
            if !paid_boundary {
                let b_key = crate::node::AccountDocumentKey::GroupOperation {
                    channel: hex::encode(other_group.as_bytes()),
                    source_device: reference.user_id(),
                };
                assert!(
                    reference.account_document_meta(&b_key).is_none(),
                    "B intent is absent before preparation"
                );
                if held_executor_preparation {
                    // This control owns the pair-debt conjunct. Complete A and
                    // all its input preparation before arming any timed B read.
                    release.close();
                    resumed_release.close();
                    super::cold_account_setup(async {
                        // Both directions spend the same peer socket budget.
                        // Drain unrelated passes before publishing the setup
                        // revision and again before holding the natural read.
                        let idle = || executor_setup_lanes_idle(&requester_b_scope, &b_requester_scope);
                        super::observe_account_fixture_condition(idle).await;
                        // Let the normal publisher own the revision. A direct
                        // duplicate can win the race while that sender is still
                        // due, spending another socket during the next hold.
                        let setup_key = crate::node::account_documents::sync::seed_legacy_control_page_for_test(
                            &reference, ConversationId::new([71; 32]),
                        );
                        let setup_meta = reference.account_document_meta(&setup_key).unwrap();
                        reference.note_account_local_change();
                        let (_, revision) = reference.account_wake_token_for_test();
                        super::observe_account_fixture_condition(|| {
                            let Some(received_at) = b_requester_wake.lock().unwrap().confirmed_at(revision) else {
                                return false;
                            };
                            if !idle()
                                || other.account_document_meta(&setup_key).as_ref() != Some(&setup_meta)
                                || !executor_has_processed_current_inputs(other, [&owner, &reference], group, &b_requester_scope)
                            {
                                return false;
                            }
                            let pages = b_requester_pages.lock().unwrap();
                            pages.pages.iter().any(|page| page.dispatched_at >= received_at)
                                && pages.origins.iter().all(|origin| {
                                    origin.lifetime.as_ref().is_none_or(|lifetime| lifetime.upgrade().is_none())
                                })
                        }).await;
                    }).await.expect("the setup revision, real A inputs, and previous B work must finish before the debt control is armed");
                    executor_fault_armed.store(true, std::sync::atomic::Ordering::Release);
                    crate::node::account_documents::sync::seed_legacy_control_page_for_test(
                        &reference, ConversationId::new([69; 32]),
                    );
                    // Receiver-owned demand opens the original natural page.
                    // A publisher Wake here could instead preempt a prior read
                    // into the paired origin this first hold must not accept.
                    let requested_at = std::time::Instant::now();
                    other.request_sibling_pull_for_test(&reference.identity.public());
                    let mut renewed = false;
                    super::cold_account_setup(super::observe_account_fixture_condition(|| {
                        if executor_natural_seen.load(std::sync::atomic::Ordering::Acquire) {
                            return true;
                        }
                        // A protected continuation can consume the initial demand.
                        // It cannot stand in for the natural read or its later pair.
                        if !renewed
                            && executor_rejected_requests.lock().unwrap()[2] > 0
                            && b_requester_scope.lock().unwrap().pair_retired()
                            && b_requester_pages.lock().unwrap().protected_read_retired_since(requested_at)
                        {
                            renewed = true;
                            other.request_sibling_pull_for_test(&reference.identity.public());
                        }
                        false
                    })).await.unwrap_or_else(|error| panic!("real Control input and receiver demand must start the executor's natural read: {error:?}; rejected_no_live_missing_dispatch_ineligible_origin={:?}; pages={:?}", *executor_rejected_requests.lock().unwrap(), b_requester_pages.lock().unwrap().summary()));
                    // No unrelated preparation is performed under this hold:
                    // the next real revision creates the same-source pair.
                    crate::node::account_documents::sync::seed_legacy_control_page_for_test(
                        &reference, ConversationId::new([70; 32]),
                    );
                    reference.note_account_local_change();
                    let (_, paired_revision) = reference.account_wake_token_for_test();
                    let mut paired_receipt = None;
                    super::cold_account_setup(super::observe_account_fixture_condition(|| {
                        paired_receipt = b_requester_wake.lock().unwrap().confirmed_at(paired_revision);
                        paired_receipt.is_some()
                            && executor_paired_seen.load(std::sync::atomic::Ordering::Acquire)
                            && executor_paired_task.lock().unwrap().is_some()
                    }))
                    .await
                    .unwrap_or_else(|error| panic!("the newer real Control publication must create the held executor pair: {error:?}; rejected_no_live_missing_dispatch_ineligible_origin={:?}; pages={:?}", *executor_rejected_requests.lock().unwrap(), b_requester_pages.lock().unwrap().summary()));
                    let task = executor_paired_task
                        .lock()
                        .unwrap()
                        .expect("the actual paired request was captured");
                    let received_at = paired_receipt
                        .expect("the publisher must have the executor's matching WakeAck before accepting the pair");
                    let live = {
                        let pages = b_requester_pages.lock().unwrap();
                        pages.is_active(task) && pages.task(task).is_some_and(|page| page.dispatched_at >= received_at)
                    };
                    assert!(
                        live,
                        "the live executor pair must have been dispatched after the new Wake"
                    );
                    assert!(
                        receipt.is_ok(),
                        "the former A-terminal-only readiness already accepts"
                    );
                    let paired = b_requester_scope.lock().unwrap().paired;
                    assert!(paired, "the authenticated held child must still own real comparison debt");
                    assert!(
                        !executor_has_processed_current_inputs(
                            other,
                            [&owner, &reference],
                            group,
                            &b_requester_scope
                        ),
                        "a genuinely held old pair must reject independent-executor preparation"
                    );
                    executor_natural.close();
                    executor_paired.close();
                }
                if matches!(scenario, SameSourceScenario::OtherSelected) {
                    assert!(executor_has_processed_current_inputs(other, [&owner, &reference], group, &b_requester_scope),
                        "B's prepared signed inputs and retired ingestion pair remain current at admission");
                } else {
                    super::cold_account_setup(super::observe_account_fixture_condition(|| {
                        executor_has_processed_current_inputs(other, [&owner, &reference], group, &b_requester_scope)
                    })).await.expect("B must process A's actual current signed inputs and retire its ingestion pair before admission");
                }
                assert!(
                    reference.account_document_meta(&b_key).is_none(),
                    "preparation must not admit or preload B intent"
                );
                if !held_executor_preparation {
                    let task = held_pages.lock().unwrap().last().expect("the exact requester A resume remains held").0;
                    let live = control_pages.lock().unwrap().is_active(task);
                    assert!(live, "the exact requester A resume must survive executor preparation");
                }
            }
            }).catch_unwind().await;
            if let Err(error) = independent_preparation {
                executor_preparation_failure = Some(error);
                executor_natural.close();
                executor_paired.close();
                None
            } else if held_executor_preparation {
                None
            } else {
                let second = reference
                    .new_account_group_operation_id(&account.account_id())
                    .unwrap();
                second_id = Some(second);
                b_active.store(true, std::sync::atomic::Ordering::Relaxed);
                b_critical
                    .lock()
                    .unwrap()
                    .record(b_clock, "fixture", "B_admission_begin".into());
                record_b_trace(&b_trace, b_clock, "fixture", "B_admission_begin".into());
                record_b_trace(&abort_trace, b_clock, "fixture", "B_admission_begin".into());
                let previous_b_client = other.account_client_test_hook.lock().unwrap().clone();
                *other.account_client_test_hook.lock().unwrap() = Some(Arc::new({
                    let previous = previous_b_client;
                    let trace = b_trace.clone();
                    let requester = reference.identity.public();
                    let own = other.identity.public();
                    move |peer, phase| {
                        if let Some(previous) = &previous {
                            previous(peer.clone(), phase.clone());
                        }
                        if peer == requester || peer == own {
                            record_b_trace(&trace, b_clock, "B_client", phase);
                        }
                    }
                }));
                for (side, target, expected) in [
                    ("B_server", other, reference.identity.public()),
                    ("requester_server", &reference, other.identity.public()),
                    ("A_server_for_B", &owner, other.identity.public()),
                ] {
                    let previous = target.account_session_test_hook.lock().unwrap().clone();
                    *target.account_session_test_hook.lock().unwrap() = Some(Arc::new({
                        let trace = b_trace.clone();
                        let critical = b_critical.clone();
                        move |peer, frame| {
                            let trace = trace.clone();
                            let critical = critical.clone();
                            let expected = expected.clone();
                            let previous = previous.clone();
                            Box::pin(async move {
                                if peer != expected {
                                    if let Some(previous) = previous {
                                        previous(peer, frame).await;
                                    }
                                    return;
                                }
                                critical.lock().unwrap().frame(b_clock, side, &frame);
                                use crate::node::account_documents::wire::DocumentRequest;
                                let phase = match &frame {
                            AccountHistoryFrame::DocumentsRequest{body} => DocumentRequest::decode(body).filter(|request|request.domain==AccountDocumentDomain::GroupControl).map(|request| format!("Control_request version={} partial={} nonce={:?}",request.version,request.after.is_some() || request.operation.as_ref().is_some_and(|probe|probe.after.is_some()),request.operation.as_ref().map(|probe|hex::encode(&probe.nonce[..4])))),
                            AccountHistoryFrame::DocumentHeader{body} => serde_json::from_slice::<crate::node::AccountDocumentMeta>(body).ok().filter(|meta|matches!(&meta.key,crate::node::AccountDocumentKey::GroupOperation{channel,..} if *channel==hex::encode(other_group.as_bytes()))).map(|meta|format!("B_operation_header revision={} hash={}",meta.revision,hex::encode(&meta.content_hash[..4]))),
                            AccountHistoryFrame::DocumentsComplete{body} => serde_json::from_slice::<serde_json::Value>(body).ok().filter(|value|value.get("domain").and_then(|v|v.as_str())==Some("group_control")).map(|value|format!("Control_complete next={} enabled={}",!value["next"].is_null(),value["enabled"])),
                            _ => None,
                        };
                                if let Some(phase) = phase {
                                    record_b_trace(&trace, b_clock, side, phase);
                                }
                                if let Some(previous) = previous {
                                    previous(peer, frame).await;
                                }
                            })
                        }
                    }));
                }

                if paid_boundary {
                    let actual_a_head = owner
                        .account_document_meta(&crate::node::AccountDocumentKey::GroupOperation {
                            channel: hex::encode(group.as_bytes()),
                            source_device: owner.user_id(),
                        })
                        .expect("A's completed private receipt has a real signed source head");
                    let b_result_key = crate::node::AccountDocumentKey::GroupOperation {
                        channel: hex::encode(other_group.as_bytes()),
                        source_device: other.user_id(),
                    };
                    assert!(
                        b_result_key < actual_a_head.key,
                        "the new B result must precede the actual already-published A Control head"
                    );
                    executor_boundary = Some(
                        hold_original_pair_resume(
                            &owner,
                            other,
                            &reference,
                            &partial_keys,
                            (
                                group,
                                &cold_scopes
                                    .iter()
                                    .find(|(_, _, node, peer, _)| {
                                        node.user_id() == other.user_id()
                                            && peer.user_id() == owner.user_id()
                                    })
                                    .expect("the executor has an exact source Control scope")
                                    .4,
                                &b_source_wake,
                            ),
                            &b_trace,
                            b_clock,
                        )
                        .await,
                    );
                }
                let request_wake_before_submit = reference.account_wake_token_for_test().1;
                b_critical.lock().unwrap().begin_budget(b_clock);
                reference
                    .submit_account_group_operation_if(
                        &account.account_id(),
                        second,
                        other_group,
                        AccountGroupOperation::Rename {
                            name: "Other executor overtook background".into(),
                        },
                        |commit| {
                            if let Some(boundary) = &executor_boundary {
                                let task = boundary
                                    .evidence
                                    .lock()
                                    .unwrap()
                                    .resume_page
                                    .expect("the exact executor resume is held");
                                assert!(
                                    boundary.pages.lock().unwrap().is_active(task),
                                    "the exact executor resume must be live at B admission"
                                );
                            } else {
                                let task = held_pages
                                    .lock()
                                    .unwrap()
                                    .last()
                                    .expect("the exact paired resume is held")
                                    .0;
                                if let Some((held, checkpoint)) = &held_before_b_setup {
                                    assert_eq!(task, *held);
                                    assert!(checkpoints.lock().unwrap().last() == Some(checkpoint));
                                    assert!(!resumed_release.is_closed());
                                }
                                assert!(
                                    control_pages.lock().unwrap().is_active(task),
                                    "the exact paired resume must be live at B admission"
                                );
                            }
                            commit()
                        },
                    )
                    .unwrap();
                record_b_trace(&b_trace, b_clock, "fixture", "B_admitted".into());
                b_critical
                    .lock()
                    .unwrap()
                    .record(b_clock, "fixture", "B_admitted".into());
                record_b_trace(&abort_trace, b_clock, "fixture", "B_admitted".into());
                Some(
                tokio::time::timeout(Duration::from_secs(8), async {
                    let mut executor_committed_observed = false;
                    let mut requester_committed_observed = false;
                    if let Some(boundary) = &executor_boundary {
                        // Wait inside the ORIGINAL operation budget for its
                        // actual signed request publication, then deliver a real
                        // authenticated Wake before paying the held resume page.
                        let own_key = crate::node::AccountDocumentKey::GroupOperation {
                            channel: hex::encode(other_group.as_bytes()),
                            source_device: reference.user_id(),
                        };
                        while reference.account_wake_token_for_test().1 <= request_wake_before_submit || !reference.account_document(&own_key).unwrap().and_then(|document| {
                            crate::node::account_group::operations::wire::OperationFrame::decode(
                                document.payload(), &reference.account.public().ed25519_pub,
                            )
                        }).is_some_and(|frame| {
                            frame.group == other_group
                                && frame.proof.public() == reference.identity.public()
                                && frame.projection.requests.iter().any(|row| row.reference.id == second)
                        }) {
                            tokio::time::sleep(Duration::from_millis(10)).await;
                        }
                        // The scheduler can see the authenticated hint before the
                        // sender receives its ACK. Arm first and retain that signal.
                        let ready = {
                            let mut data = boundary.evidence.lock().unwrap();
                            data.awaiting_hint = true;
                            data.hint_ready.clone()
                        };
                        send_boundary_wake(&reference, other).await;
                        {
                            let mut data = boundary.evidence.lock().unwrap();
                            data.requester_wake = true;
                            data.record(b_clock, "authenticated_requester_wake_acknowledged");
                        }
                        record_b_trace(
                            &b_trace,
                            b_clock,
                            "fixture",
                            "incoming_request_wake_acknowledged_before_paid_resume".into(),
                        );
                        // Acknowledgement alone does not discharge a prior retry
                        // deadline. Keep this wait inside B's original budget.
                        ready.notified().await;
                        boundary.resume.close();
                    }
                    // Observe this one submitted B demand without generating
                    // retry nonces and additional signed request publications.
                    // A's timed public polling above still tests that repeated
                    // reads cannot restart its selected executor.
                    loop {
                        let local = reference
                            .retained_account_group_operation_status(&account.account_id(), second)
                            .unwrap();
                        let remote = other
                            .retained_account_group_operation_status(&account.account_id(), second)
                            .unwrap();
                        if !executor_committed_observed
                            && remote.as_ref().is_some_and(|status| {
                                status.phase == AccountGroupOperationPhase::Committed
                            })
                        {
                            executor_committed_observed = true;
                            b_critical.lock().unwrap().record(
                                b_clock,
                                "fixture",
                                "B_executor_committed_first_observed".into(),
                            );
                        }
                        if !requester_committed_observed
                            && local.as_ref().is_some_and(|status| {
                                status.phase == AccountGroupOperationPhase::Committed
                            })
                        {
                            requester_committed_observed = true;
                            b_critical.lock().unwrap().record(
                                b_clock,
                                "fixture",
                                "B_requester_committed_first_observed".into(),
                            );
                        }
                        if let (Some(local), Some(remote)) = (local, remote)
                            && local.phase == AccountGroupOperationPhase::Committed
                            && remote.phase == AccountGroupOperationPhase::Committed
                            && local.committed_events == remote.committed_events
                            && reference.account_group_operation_inputs().into_iter().any(
                                |(_, _, frame)| {
                                    frame.group == other_group
                                        && frame.proof.public() == other.identity.public()
                                        && frame.projection.results.iter().any(|result| {
                                            result.reference.id == second
                                                && result.status.phase
                                                    == AccountGroupOperationPhase::Committed
                                                && result.status.committed_events
                                                    == local.committed_events
                                        })
                                },
                            )
                        {
                            break local.committed_events;
                        }
                        tokio::time::sleep(Duration::from_millis(20)).await;
                    }
                })
                .await,
            )
            }
        } else {
            None
        }
    } else {
        None
    };
    let b_critical_snapshot = other_receipt.as_ref().map(|result| {
        if paid_boundary && (result.is_err()
            || std::env::var("MESH_TALK_TEST_TIMING").is_ok_and(|value| value == "1"))
        {
            eprintln!("paid_boundary_storage profile_root={:?} native_temp={:?} TEMP={:?} TMP={:?} RUNNER_TEMP={:?}",
                dir.path(), std::env::temp_dir(), std::env::var_os("TEMP"),
                std::env::var_os("TMP"), std::env::var_os("RUNNER_TEMP"));
        }
        let mut trace = b_critical.lock().unwrap();
        trace.record(
            b_clock,
            "fixture",
            if result.is_ok() {
                "B_private_receipt"
            } else {
                "B_deadline_expired"
            }
            .into(),
        );
        let snapshot = trace.snapshot();
        eprintln!(
            "B_critical_at_receipt_deadline paid_boundary={paid_boundary} snapshot={snapshot:?}"
        );
        snapshot
    });
    if let Some(result) = &other_receipt {
        record_b_trace(
            &b_trace,
            b_clock,
            "fixture",
            if result.is_ok() {
                "B_private_receipt"
            } else {
                "B_deadline_expired"
            }
            .into(),
        );
    }
    let b_failure_snapshot = if other_receipt.as_ref().is_some_and(Result::is_err) {
        second_id.map(|second| {
            (
                b_operation_snapshot(&reference, other.as_ref().unwrap(), other_group, second),
                b_operation_snapshot(other.as_ref().unwrap(), &reference, other_group, second),
                classes.lock().unwrap().clone(),
                b_critical_snapshot.clone(),
            )
        })
    } else {
        None
    };
    if let Some((requester, executor, _, _)) = &b_failure_snapshot {
        eprintln!(
            "B_metadata_at_deadline paid_boundary={paid_boundary} requester={requester} executor={executor}"
        );
    }
    if let Some(result) = &other_receipt {
        record_b_trace(
            &abort_trace,
            b_clock,
            "fixture",
            if result.is_ok() {
                "B_private_receipt"
            } else {
                "B_deadline_expired"
            }
            .into(),
        );
    }
    refresh_presence();
    let aborts_before_release = aborts.load(std::sync::atomic::Ordering::Relaxed);
    let held_abort_counts = held_pages.lock().unwrap().clone();
    let effects = owner
        .log
        .lock()
        .unwrap()
        .events(&group)
        .unwrap()
        .into_iter()
        .filter(|event| event.kind == EventKind::ChannelRename)
        .collect::<Vec<_>>();
    paid_dispatch_release.close();
    release.close();
    resumed_release.close();
    executor_natural.close();
    executor_paired.close();
    let paid_boundary_evidence = executor_boundary
        .as_ref()
        .map(|boundary| boundary.evidence.lock().unwrap().clone());
    if let Some(evidence) = &paid_boundary_evidence {
        eprintln!("paid_pair_boundary_evidence={evidence:?}");
    }
    drop(executor_boundary);
    let private_failed = receipt.is_err();
    // Draining both preserved background comparisons is fixture recovery,
    // outside the unchanged eight-second A/B operation assertions above.
    let recovered = super::cold_account_setup(async {
        loop {
            let receipt = reference
                .account_group_operation_status(&account.account_id(), id)
                .unwrap();
            let public = external
                .channels
                .lock()
                .unwrap()
                .state(&group)
                .is_some_and(|state| state.name() == "After same-source hold");
            let partial_complete = partial_keys
                .lock()
                .unwrap()
                .iter()
                .all(|key| reference.account_document_meta(key).is_some());
            let b_receipt_recovered = !paid_boundary
                || second_id.is_some_and(|second| {
                    let source = other.as_ref().unwrap();
                    source
                        .account_group_operation_status(&account.account_id(), second)
                        .unwrap()
                        .is_some_and(|status| status.phase == AccountGroupOperationPhase::Committed)
                        && reference.account_group_operation_inputs().into_iter().any(
                            |(_, _, frame)| {
                                frame.group == other_group
                                    && frame.proof.public() == source.identity.public()
                                    && frame.projection.results.iter().any(|row| {
                                        row.reference.id == second
                                            && row.status.phase
                                                == AccountGroupOperationPhase::Committed
                                    })
                            },
                        )
                });
            if checkpoints.lock().unwrap().len() >= 2
                && partial_complete
                && b_receipt_recovered
                && (private_failed || retired.load(std::sync::atomic::Ordering::Relaxed))
                && public
                && receipt
                    .is_some_and(|status| status.phase == AccountGroupOperationPhase::Committed)
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
    let second_phases = second_id.map(|second| {
        (
            reference
                .account_group_operation_status(&account.account_id(), second)
                .unwrap()
                .map(|status| status.phase),
            other
                .as_ref()
                .unwrap()
                .account_group_operation_status(&account.account_id(), second)
                .unwrap()
                .map(|status| status.phase),
        )
    });
    let recovery_snapshot = (
        receipt.is_ok(),
        other_receipt.as_ref().map(Result::is_ok),
        second_phases,
        retired.load(std::sync::atomic::Ordering::Relaxed),
        checkpoints.lock().unwrap().len(),
        partial_keys
            .lock()
            .unwrap()
            .iter()
            .filter(|key| reference.account_document_meta(key).is_some())
            .count(),
        aborts_before_release,
    );
    if other_selected {
        eprintln!("B_after_release paid_boundary={paid_boundary} recovery={recovery_snapshot:?}");
    }
    *owner.account_session_test_hook.lock().unwrap() = None;
    *owner.account_client_test_hook.lock().unwrap() = None;
    *reference.account_client_test_hook.lock().unwrap() = None;
    *reference.account_control_dispatch_test_hook.lock().unwrap() = None;
    *reference.account_session_test_hook.lock().unwrap() = None;
    if let Some(other) = &other {
        *other.account_client_test_hook.lock().unwrap() = None;
        *other.account_session_test_hook.lock().unwrap() = None;
    }
    let preserved = {
        let rows = checkpoints.lock().unwrap();
        rows.len() >= 2 && rows[0] == rows[1]
    };
    let drained = retire_same_source_workers(&devices, &mut servers).await;
    if !drained {
        let retained = dir.keep();
        eprintln!(
            "same-source work did not retire; retaining private fixture store at {retained:?}"
        );
        if let Some(error) = executor_preparation_failure {
            std::panic::resume_unwind(error);
        }
        panic!("all original fixture owners must drain");
    }
    if let Some(error) = executor_preparation_failure {
        std::panic::resume_unwind(error);
    }
    if paid_boundary && other_receipt.as_ref().is_some_and(Result::is_err) {
        // Preserve the post-cutoff publication/transport evidence before the
        // stricter RED guard diagnoses an unrelated failure. Owners have now
        // retired, so this snapshot cannot race a still-writing fixture task.
        let snapshot = b_critical.lock().unwrap().snapshot();
        eprintln!("B_critical_after_recovery snapshot={snapshot:?}");
    }
    if let Some(evidence) = &paid_boundary_evidence {
        assert!(
            evidence.prefix_paid
                && evidence.resume_paid
                && evidence.requester_wake
                && evidence.ready_requester_hint.is_some()
                && evidence.original == evidence.resumed
                && evidence.source_aborts == 1
                && evidence.invalid.is_none(),
            "the deterministic boundary must pay both protected pages and preserve the exact original checkpoint: {evidence:?}"
        );
        if other_receipt.as_ref().is_some_and(Result::is_err) {
            assert!(
                evidence.continuation_trapped
                    && evidence.ready_requester_hint.is_some()
                    && evidence.requester_control.is_none()
                    && evidence.trapped_protected == Some(true)
                    && evidence.trapped_origin.as_deref()
                        == Some("control_turn_origin resumed=false replacement=false"),
                "a RED must show the genuine ready requester blocked by the still-live paid pair: {evidence:?}"
            );
        } else {
            assert!(
                evidence.requester_control.is_some()
                    && (!evidence.continuation_trapped || evidence.trapped_after_requester),
                "the genuine incoming requester must run before any unrelated continuation after both owed pages are paid: {evidence:?}"
            );
        }
    }
    assert!(
        recovered.is_ok(),
        "releasing the old metadata read must restore ordinary progress and public receipt: {recovery_snapshot:?}; requester_wake_received={requester_wake_received}; B_failure_snapshot={b_failure_snapshot:?}; paid_boundary={paid_boundary_evidence:?}; abort_tail={:?}",
        abort_trace
            .lock()
            .unwrap()
            .iter()
            .rev()
            .take(16)
            .collect::<Vec<_>>()
    );
    assert!(
        before_release_source
            .as_ref()
            .is_some_and(|status| status.phase == AccountGroupOperationPhase::Committed),
        "the real source must commit while its prior read is held; abort_trace={:?}",
        abort_trace.lock().unwrap()
    );
    if preparation_wake {
        assert!(
            !interrupted_pair_failed.load(std::sync::atomic::Ordering::Acquire),
            "the interrupted preparation must repay both comparisons without a failed page"
        );
        assert!(
            requester_wake_received,
            "the real requester Wake must reach the source inside the same receipt budget"
        );
    }
    let (requester, source) = receipt.unwrap_or_else(|_| panic!("same-source pre-operation background read blocked its new private receipt: requester={:?} source={:?} abort_trace={:?}", before_release_requester.map(|status| status.phase), before_release_source.map(|status| status.phase), abort_trace.lock().unwrap()));
    assert_eq!(
        held_abort_counts.len(),
        if other_selected && !held_executor_preparation {
            2
        } else {
            1
        }
    );
    assert!(
        if paid_boundary {
            held_abort_counts.iter().map(|(_, count)| *count).eq([1, 0])
        } else {
            held_abort_counts.iter().all(|(_, count)| *count == 1)
        },
        "each exact held page must retain its scenario's cancellation count: held={held_abort_counts:?}; all_aborts={:?}",
        abort_trace.lock().unwrap()
    );
    assert_eq!(
        aborts_before_release,
        if other_selected && !paid_boundary && !held_executor_preparation {
            2
        } else {
            1
        },
        "the captured held tasks yield exactly once each while A retains repeated public status polling; unrelated metadata preemptions remain visible in abort_trace={:?}",
        abort_trace.lock().unwrap()
    );
    assert!(
        preserved,
        "the authenticated comparison checkpoint must not be reset or skipped"
    );
    if other_selected && !held_executor_preparation {
        let events = other_receipt.expect("the second real operation was admitted after A committed")
            .unwrap_or_else(|_| panic!("a new selected executor must overtake A's held paired background within its unchanged eight seconds: {b_failure_snapshot:?}; paid_boundary={paid_boundary_evidence:?}; held_tasks={held_abort_counts:?}"));
        assert_eq!(events.len(), 1);
        let other = other.as_ref().unwrap();
        for node in [&reference, other] {
            let public = node
                .account_group_operation_status(&account.account_id(), second_id.unwrap())
                .unwrap()
                .expect("the public status API must retain the observed B receipt");
            assert_eq!(public.phase, AccountGroupOperationPhase::Committed);
            assert_eq!(public.committed_events, events);
        }
        let event = other
            .log
            .lock()
            .unwrap()
            .get(&events[0])
            .unwrap()
            .unwrap()
            .clone();
        assert!(event.verify_integrity() && event.verify_signature());
        assert_eq!(
            event.author.ed25519_pub(),
            &other.identity.public().ed25519_pub
        );
    }
    assert_eq!(effects.len(), 1);
    assert!(effects[0].verify_integrity() && effects[0].verify_signature());
    assert_eq!(
        effects[0].author.ed25519_pub(),
        &owner.identity.public().ed25519_pub
    );
    assert_eq!(requester.committed_events, vec![effects[0].id]);
    assert_eq!(source.committed_events, requester.committed_events);
}
