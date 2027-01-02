//! Incremental principal authorization over immutable headers. The current
//! policy/reducer state is bounded by current identities; historical membership,
//! departures, ancestry and selected IDs live in the existing selection owner.
use super::super::delivery_receipt::{RECEIPT_FRAME, RECEIPT_FRAMES, possible_sealed_wire_length};
use super::network::ParticipantView;
use super::*;
use crate::{
    discovery::Announce,
    eventlog::{
        Author,
        repository::{
            EventHeader,
            order::{CausalOrder, OrderGeneration, OrderReadiness, OrderWorkBudget},
            selection::{
                AncestryProgress, MAX_MESSAGE_RUN, MAX_RANK_RUN, RankPrefix, Selection,
                SelectionRow,
            },
        },
        sync::network::{NetworkSyncStore, PreparationBudget, PreparationStep, SyncMetadata},
    },
};
use sha2::{Digest, Sha256};
pub(super) mod legacy;
mod progress;
use legacy::LegacyChannel;

enum Principal {
    Denied,
    Public,
    Direct([Author; 2]),
    Receipt(Announce),
    RelayReceipt([Author; 2]),
    Files {
        scopes: Box<
            dyn Iterator<Item = Result<super::super::privacy_runtime::ManifestScope, LogError>>
                + Send,
        >,
        scope: Option<super::super::privacy_runtime::ManifestScope>,
        parent: Option<Box<ParticipantView>>,
        examined: usize,
        skip: usize,
    },
    Modern {
        projection: Box<super::super::channel::ChannelMembershipProjection>,
        closing: bool,
        accounts: [Option<[u8; 32]>; 2],
        account: usize,
        after: Option<Vec<u8>>,
    },
    Legacy(Box<LegacyChannel>),
}
#[derive(Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
enum Phase {
    Begin,
    Kinds,
    Policy,
    Order,
    Authority,
    Classify,
    Files,
    ClosingRoots,
    ClosingAncestors,
    Future,
    Rows,
    Erase,
    Hash,
    Ready,
}
#[derive(serde::Serialize, serde::Deserialize)]
struct Active {
    header: EventHeader,
    parent_after: Option<EventId>,
    parents_done: bool,
    rejected: bool,
    receipt: bool,
    receipt_checked: bool,
    receipt_candidate: bool,
    #[serde(skip)]
    body: Option<Event>,
    meta: Option<crate::channel::ChannelMeta>,
    original_members: usize,
    ancestry: Option<AncestryProgress>,
    ancestry_started: bool,
    ancestry_ready: bool,
    member: usize,
    departure_after: Option<EventId>,
}
impl Active {
    fn new(header: EventHeader) -> Self {
        Self {
            header,
            parent_after: None,
            parents_done: false,
            rejected: false,
            receipt: false,
            receipt_checked: false,
            receipt_candidate: false,
            body: None,
            meta: None,
            original_members: 0,
            ancestry: None,
            ancestry_started: false,
            ancestry_ready: false,
            member: 0,
            departure_after: None,
        }
    }
}
pub(super) struct Preparation {
    pub(super) selection: Option<Selection>,
    phase: Phase,
    pub(super) metadata: SyncMetadata,
    pub(super) cached_bytes: Option<usize>,
    generation: Option<OrderGeneration>,
    principal: Option<Principal>,
    rank: i64,
    active: Option<Active>,
    closing: Option<AncestryProgress>,
    hash: Option<Sha256>,
    hash_after: Option<EventId>,
    hash_pending: usize,
    hash_head: Option<EventId>,
    hash_eof: bool,
    resume_parked_hash: bool,
    reload: bool,
    pub(super) replica_shared: bool,
    restricted: bool,
    policy_local_channel: bool,
    policy_started: bool,
    policy_examined: usize,
    policy_skip: usize,
    policy_scopes: Option<
        Box<
            dyn Iterator<Item = Result<super::super::privacy_runtime::ManifestScope, LogError>>
                + Send,
        >,
    >,
    history_only: bool,
    history_refresh: bool,
}
impl Default for Preparation {
    fn default() -> Self {
        Self {
            selection: None,
            phase: Phase::Begin,
            metadata: SyncMetadata::default(),
            cached_bytes: None,
            generation: None,
            principal: None,
            rank: 0,
            active: None,
            closing: None,
            hash: None,
            hash_after: None,
            hash_pending: 0,
            hash_head: None,
            hash_eof: false,
            resume_parked_hash: false,
            reload: false,
            replica_shared: true,
            restricted: false,
            policy_local_channel: false,
            policy_started: false,
            policy_examined: 0,
            policy_skip: 0,
            policy_scopes: None,
            history_only: false,
            history_refresh: false,
        }
    }
}
impl Preparation {
    pub(super) fn enable_history_upload(&mut self) {
        self.history_only = true;
    }

    pub(super) fn was_ready(&self) -> bool {
        self.phase == Phase::Ready
    }
    pub(super) fn park_range(&mut self) -> bool {
        if self.selection.is_none() {
            return false;
        }
        // Committed SQL selections remain readable without their reducers.
        // Partial preparation and failed saves still require checkpoint reload.
        self.resume_parked_hash = !self.reload && self.phase == Phase::Hash && self.hash.is_some();
        self.reload = !self.ready();
        self.principal = None;
        self.policy_scopes = None;
        self.active = None;
        self.closing = None;
        if !self.resume_parked_hash {
            self.hash = None;
        }
        true
    }
    pub(super) fn history_only(&self) -> bool {
        self.history_only
    }
    pub(super) fn restore_history_owner(
        &mut self,
        store: &GuardedSyncStore<'_>,
        view: &ParticipantView,
    ) -> Result<(), LogError> {
        if self.was_ready() && self.history_only && self.principal.is_none() {
            self.reload = true;
            self.step(store, view, PreparationBudget::default())?;
        }
        Ok(())
    }
    pub(super) fn history_generation(&self) -> Option<OrderGeneration> {
        self.generation
    }

    pub(super) fn resume_history(&mut self, generation: Option<OrderGeneration>) -> bool {
        if !self.ready() || !self.history_only || self.principal.is_none() {
            return false;
        }
        match (self.generation, generation) {
            (Some(old), Some(current))
                if old.job == current.job
                    && old.count <= current.count
                    && self.rank as u64 == old.count => {}
            _ => return false,
        }
        self.generation = generation;
        self.history_refresh = matches!(self.principal, Some(Principal::Modern { .. }));
        self.phase = if self.history_refresh {
            Phase::Authority
        } else {
            Phase::Rows
        };
        self.metadata.fingerprint = None;
        true
    }

    // A phase transition can make progress without charging a row or byte.
    pub(super) fn progress_phase(&self) -> u8 {
        self.phase as u8
    }

    /// Finished network plans retain SQL identities and scalar metadata only.
    /// A parked history plan keeps its finite generation, but releases reducers.
    /// A subsequent append therefore opens fresh preparation instead of resuming it.
    pub(super) fn compact_for_cache(&mut self, history: bool) -> bool {
        if !self.ready() || self.history_only != history {
            return false;
        }
        self.principal = None;
        self.policy_scopes = None;
        self.active = None;
        self.closing = None;
        self.hash = None;
        true
    }

    pub(super) fn ready(&self) -> bool {
        self.phase == Phase::Ready && !self.reload
    }
    pub(super) fn selection(&self) -> Result<&Selection, LogError> {
        self.selection.as_ref().ok_or(LogError::StaleCursor)
    }
    fn stage(&mut self, phase: Phase) -> PreparationStep {
        self.phase = phase;
        PreparationStep::default()
    }
    fn classify(
        &mut self,
        store: &GuardedSyncStore<'_>,
        view: &ParticipantView,
    ) -> Result<PreparationStep, LogError> {
        if self.policy_local_channel {
            self.replica_shared = store
                .node
                .channel_checkpoints
                .replica_enabled_for_network_prefix(
                    view.conversation,
                    self.generation.ok_or(LogError::StaleCursor)?,
                    &store.node.user_id(),
                )?;
        }
        // A direct author needs an authenticated Have to submit its own
        // descendants. Keep the signed group policy and principal checks for
        // inbound possession, and withhold every body in finish_row below.
        if !store.inbound
            && self.policy_local_channel
            && !view.policy.sibling
            && !view.policy.share_messages
        {
            self.replica_shared = false;
        }
        let mut principal = store.principal_with_prefix(
            view.conversation,
            self.replica_shared,
            self.generation.filter(|_| self.history_only),
        )?;
        if self.history_only
            && let Principal::Modern { projection, .. } = &mut principal
        {
            projection.allow_network_prefix();
        }
        let phase = if self.history_refresh {
            Phase::Rows
        } else {
            match &principal {
                Principal::Denied => Phase::Hash,
                Principal::Files { .. } => Phase::Files,
                Principal::Legacy(_) => Phase::Future,
                Principal::Modern { closing: true, .. } => Phase::ClosingRoots,
                _ => Phase::Rows,
            }
        };
        self.history_refresh = false;
        self.principal = Some(principal);
        Ok(self.stage(phase))
    }
    fn step_inner(
        &mut self,
        store: &GuardedSyncStore<'_>,
        view: &ParticipantView,
        budget: PreparationBudget,
        pending: &mut Vec<SelectionRow>,
    ) -> Result<PreparationStep, LogError> {
        budget.validate()?;
        match self.phase {
            Phase::Begin => {
                let rows = budget.rows_for(64)?;
                self.selection = store
                    .node
                    .log
                    .lock()
                    .expect("log lock")
                    .repository()?
                    .begin_selection(
                        &view.repository,
                        2 * super::super::session_pool::MAX_TCP_CONNECTIONS,
                        rows,
                    )?;
                if self.selection.is_some() {
                    Ok(self.stage(Phase::Kinds))
                } else {
                    Ok(PreparationStep {
                        rows,
                        bytes: rows * 64,
                        ..Default::default()
                    })
                }
            }
            Phase::Kinds => {
                let step = store
                    .node
                    .log
                    .lock()
                    .expect("log lock")
                    .repository()?
                    .prepare_kind_metadata_step(budget)?;
                if step.ready {
                    self.phase = Phase::Policy;
                }
                Ok(PreparationStep {
                    ready: false,
                    ..step
                })
            }
            Phase::Policy => {
                if !self.policy_started {
                    let book = store.node.channels.lock().expect("channels lock");
                    self.policy_local_channel = book.state(&view.conversation).is_some();
                    if self.policy_local_channel {
                        self.replica_shared =
                            book.replica_enabled(view.conversation, &store.node.user_id());
                    }
                    self.policy_scopes =
                        Some(Box::new(store.node.manifest_scopes(view.conversation)));
                    self.policy_started = true;
                }
                let next = self
                    .policy_scopes
                    .as_mut()
                    .expect("policy scope cursor")
                    .next()
                    .transpose()?;
                if self.policy_skip > 0 {
                    if next.is_none() {
                        return Err(LogError::StaleCursor);
                    }
                    self.policy_skip -= 1;
                    return Ok(PreparationStep {
                        rows: 1,
                        ..Default::default()
                    });
                }
                let Some(scope) = next else {
                    self.policy_scopes = None;
                    return Ok(self.stage(Phase::Order));
                };
                self.policy_examined += 1;
                let book = store.node.channels.lock().expect("channels lock");
                if book.state(&scope.parent).is_some() {
                    if !self.policy_local_channel
                        && !book.replica_enabled(scope.parent, &store.node.user_id())
                    {
                        self.replica_shared = false;
                    }
                    if view.policy.network_paused && !view.policy.sibling {
                        self.restricted = true;
                    }
                }
                Ok(PreparationStep {
                    rows: 1,
                    ..Default::default()
                })
            }
            Phase::Order => {
                let log = store.node.log.lock().expect("log lock");
                let repository = log.repository()?;
                let step = repository.order_step(
                    &view.conversation,
                    CausalOrder::Logical,
                    OrderWorkBudget {
                        vertices: budget.rows,
                        edges: budget.edges,
                        bytes: budget.bytes.min(64 * 1024),
                    },
                )?;
                if step.readiness == OrderReadiness::Ready {
                    self.generation =
                        repository.order_generation(&view.conversation, CausalOrder::Logical)?;
                    if self.history_only
                        && let Some(generation) = self.generation.as_mut()
                    {
                        let count = NetworkSyncStore::metadata(repository, &view.repository)?.count;
                        if count > generation.count {
                            return Err(LogError::StaleCursor);
                        }
                        generation.count = count;
                    }
                    self.phase = Phase::Authority;
                }
                Ok(PreparationStep {
                    rows: step.seeded + step.ranked + step.cleaned,
                    edges: step.edges,
                    bytes: step.charged_bytes,
                    ready: false,
                })
            }
            Phase::Authority => {
                let kinds = store
                    .node
                    .log
                    .lock()
                    .expect("log lock")
                    .repository()?
                    .raw_kind_revisions(view.conversation)?
                    .ok_or(LogError::StaleCursor)?;
                let known = store
                    .node
                    .channels
                    .lock()
                    .expect("channels lock")
                    .state(&view.conversation)
                    .is_some();
                if kinds[EventKind::MembershipChange as usize] >= 0 || known {
                    // A durable group may predate the first ChannelBook
                    // publication. Apply both the device preference and the
                    // signed replica controls to that prefix as well.
                    self.policy_local_channel = true;
                    let log = store.node.log.lock().expect("log lock");
                    let step = if self.history_only
                        && let Some(generation) = self.generation
                    {
                        store.node.channel_checkpoints.project_network_prefix_step(
                            log.repository()?,
                            &store.node.identity,
                            view.conversation,
                            generation,
                            budget,
                        )?
                    } else {
                        store.node.channel_checkpoints.project_step_with_budget(
                            log.repository()?,
                            &store.node.identity,
                            view.conversation,
                            budget,
                        )?
                    };
                    drop(log);
                    if step.ready {
                        if self.history_only {
                            // Classify the freshly published view in this turn;
                            // a later ordinary append must not starve this phase.
                            self.classify(store, view)?;
                        } else {
                            self.phase = Phase::Classify;
                        }
                    }
                    return Ok(PreparationStep {
                        ready: false,
                        ..step
                    });
                }
                Ok(self.stage(Phase::Classify))
            }
            Phase::Classify => self.classify(store, view),
            Phase::Files => {
                let Principal::Files {
                    scopes,
                    scope,
                    parent,
                    examined,
                    skip,
                } = self.principal.as_mut().expect("file principal")
                else {
                    unreachable!()
                };
                if *skip > 0 {
                    if scopes.next().transpose()?.is_none() {
                        return Err(LogError::StaleCursor);
                    }
                    *skip -= 1;
                    return Ok(PreparationStep {
                        rows: 1,
                        ..Default::default()
                    });
                }
                if parent.is_none()
                    && let Some(scope) = scope.as_ref()
                {
                    *parent = Some(Box::new(NetworkSyncStore::open_view(store, &scope.parent)?));
                }
                if let Some(view) = parent.as_ref() {
                    let step = NetworkSyncStore::prepare_view_step(store, view, budget)?;
                    if !step.ready {
                        return Ok(step);
                    }
                    if step.rows > 0 || step.edges > 0 || step.bytes > 0 {
                        return Ok(PreparationStep {
                            ready: false,
                            ..step
                        });
                    }
                    let selected = {
                        let state = view.preparation.lock().expect("view preparation lock");
                        store
                            .node
                            .log
                            .lock()
                            .expect("log lock")
                            .repository()?
                            .selected_contains(
                                state.selection()?,
                                scope.as_ref().expect("active scope").event,
                            )?
                    };
                    if selected {
                        store
                            .node
                            .log
                            .lock()
                            .expect("log lock")
                            .repository()?
                            .add_selection_author(
                                self.selection.as_ref().expect("selection"),
                                scope.as_ref().expect("active scope").author,
                            )?;
                    }
                    *parent = None;
                    *scope = None;
                    return Ok(PreparationStep {
                        rows: 1,
                        ..Default::default()
                    });
                }
                if let Some(next) = scopes.next().transpose()? {
                    *examined += 1;
                    if next.parent != view.conversation
                        && !store.node.has_file_scope(next.parent)?
                    {
                        *parent = Some(Box::new(NetworkSyncStore::open_view(store, &next.parent)?));
                        *scope = Some(next);
                    }
                    Ok(PreparationStep {
                        rows: 1,
                        ..Default::default()
                    })
                } else {
                    Ok(self.stage(Phase::Rows))
                }
            }
            Phase::ClosingRoots => {
                let Principal::Modern {
                    projection,
                    accounts,
                    account,
                    after,
                    ..
                } = self.principal.as_mut().expect("modern principal")
                else {
                    unreachable!()
                };
                if *account < accounts.len() {
                    if let Some(id) = accounts[*account] {
                        let page = projection.authority.revocation_page_with_limit(
                            &id,
                            after.as_deref(),
                            budget.rows_for(192)?,
                        )?;
                        store
                            .node
                            .log
                            .lock()
                            .expect("log lock")
                            .repository()?
                            .mark_selection_ancestors(
                                self.selection.as_ref().expect("selection"),
                                &page.events,
                            )?;
                        let count = page.events.len();
                        *after = page.next;
                        if count == 0 || after.is_none() {
                            *account += 1;
                            *after = None;
                        }
                        return Ok(PreparationStep {
                            rows: count,
                            bytes: count * 192,
                            ..Default::default()
                        });
                    }
                    *account += 1;
                    return Ok(PreparationStep::default());
                }
                self.closing = Some(AncestryProgress {
                    rank: self.generation.map_or(0, |g| g.count) as i64 - 1,
                    parent_after: None,
                });
                Ok(self.stage(Phase::ClosingAncestors))
            }
            Phase::ClosingAncestors => {
                let Some(generation) = self.generation else {
                    return Ok(self.stage(Phase::Rows));
                };
                let step = store
                    .node
                    .log
                    .lock()
                    .expect("log lock")
                    .repository()?
                    .selection_ancestors_step(
                        self.selection.as_ref().expect("selection"),
                        &view.repository,
                        generation.job,
                        self.closing.as_mut().expect("closing cursor"),
                        budget,
                    )?;
                if step.ready {
                    self.phase = Phase::Rows;
                }
                Ok(PreparationStep {
                    ready: false,
                    ..step
                })
            }
            Phase::Future | Phase::Rows => self.row_step(store, view, budget, pending),
            Phase::Erase => {
                let count = store
                    .node
                    .log
                    .lock()
                    .expect("log lock")
                    .repository()?
                    .clear_selected_rows_step(self.selection()?, budget.rows_for(64)?)?;
                if count == 0 {
                    self.metadata = SyncMetadata::default();
                    self.phase = Phase::Hash;
                }
                Ok(PreparationStep {
                    rows: count,
                    bytes: count * 64,
                    ..Default::default()
                })
            }
            Phase::Hash => self.hash_step(store, view, budget),
            Phase::Ready => Ok(PreparationStep {
                ready: true,
                ..Default::default()
            }),
        }
    }
    fn hash_step(
        &mut self,
        store: &GuardedSyncStore<'_>,
        view: &ParticipantView,
        budget: PreparationBudget,
    ) -> Result<PreparationStep, LogError> {
        if self.history_only {
            // Mailbox upload uses the selected rank suffix, not the optional
            // whole-selection fingerprint consumed by direct network sync.
            self.metadata.fingerprint = None;
            self.phase = Phase::Ready;
            return Ok(PreparationStep {
                ready: true,
                ..Default::default()
            });
        }
        if self.hash.is_none() {
            self.metadata.count += view.pending.len() as u64;
            for event in store
                .pending_channels
                .get(&view.conversation)
                .into_iter()
                .flat_map(|p| &p.events)
            {
                capabilities(&mut self.metadata, event.kind);
            }
            let mut hash = Sha256::new();
            hash.update(self.metadata.count.to_le_bytes());
            self.hash = Some(hash);
        }
        let mut examined = 0;
        let limit = budget.rows.min(budget.bytes / 32);
        if limit == 0 {
            return Err(LogError::PageBudgetTooSmall { required: 32 });
        }
        while examined < limit {
            // Once no invitation IDs remain to merge, hash an ordered page
            // under the same row and byte allowance as the single-ID path.
            if self.hash_pending == view.pending.len() && self.hash_head.is_none() && !self.hash_eof
            {
                let remaining = (limit - examined).min(256);
                let ids = store
                    .node
                    .log
                    .lock()
                    .expect("log lock")
                    .repository()?
                    .selected_ids_page(self.selection()?, self.hash_after, remaining)?;
                self.hash_eof = ids.len() < remaining;
                examined += ids.len();
                let hash = self.hash.as_mut().expect("hash initialized");
                for id in ids {
                    hash.update(id.as_bytes());
                    self.hash_after = Some(id);
                }
                continue;
            }
            if self.hash_head.is_none() && !self.hash_eof {
                let ids = store
                    .node
                    .log
                    .lock()
                    .expect("log lock")
                    .repository()?
                    .selected_ids_page(self.selection()?, self.hash_after, 1)?;
                self.hash_head = ids.first().copied();
                self.hash_eof = self.hash_head.is_none();
                examined += ids.len();
                if examined == limit {
                    break;
                }
            }
            let pending = view.pending.get(self.hash_pending).copied();
            if let Some(id) = pending.filter(|id| self.hash_head.is_none_or(|head| *id <= head)) {
                self.hash
                    .as_mut()
                    .expect("hash initialized")
                    .update(id.as_bytes());
                self.hash_pending += 1;
                examined += 1;
            } else if let Some(id) = self.hash_head.take() {
                self.hash
                    .as_mut()
                    .expect("hash initialized")
                    .update(id.as_bytes());
                self.hash_after = Some(id);
            } else {
                self.metadata.fingerprint = Some(
                    self.hash
                        .take()
                        .expect("hash initialized")
                        .finalize()
                        .into(),
                );
                self.phase = Phase::Ready;
                break;
            }
        }
        Ok(PreparationStep {
            ready: self.ready(),
            rows: examined,
            bytes: examined * 32,
            edges: 0,
        })
    }
}
fn capabilities(metadata: &mut SyncMetadata, kind: EventKind) {
    metadata.channel_v5 |= kind == EventKind::ChannelMetadata;
    metadata.channel_v2 |= kind == EventKind::ChannelReplica;
    metadata.channel_v3 |= matches!(
        kind,
        EventKind::ChannelHistoryPolicy | EventKind::ChannelJoinHistory
    );
    metadata.channel_v4 |= matches!(
        kind,
        EventKind::ChannelAccountAuthority | EventKind::ChannelDeviceInheritance
    );
}

impl GuardedSyncStore<'_> {
    pub(super) fn linear_file_principal(&self, file: ConversationId) -> Result<bool, LogError> {
        Ok(matches!(
            self.principal_with_prefix(file, true, None)?,
            Principal::Public | Principal::Files { .. }
        ))
    }
    fn principal_with_prefix(
        &self,
        conversation: ConversationId,
        replica_shared: bool,
        prefix: Option<OrderGeneration>,
    ) -> Result<Principal, LogError> {
        if self.inbound && !replica_shared {
            return Ok(Principal::Denied);
        }
        let guard = self.node.privacy.state.read().expect("privacy lock");
        let private = guard.as_ref().filter(|s| s.policy.snapshot().invisible);
        let kinds = self
            .node
            .log
            .lock()
            .expect("log lock")
            .repository()?
            .raw_kind_revisions(conversation)?
            .ok_or(LogError::StaleCursor)?;
        let known = self
            .node
            .channels
            .lock()
            .expect("channels lock")
            .state(&conversation)
            .is_some();
        if private.is_none() {
            if kinds[EventKind::MembershipChange as usize] < 0 && !known {
                return Ok(Principal::Public);
            }
            return self.channel_principal(conversation, false, false, guard.as_ref(), prefix);
        }
        let state = private.expect("private state");
        let me = self.node.identity.public();
        let own_account = self.node.account_id();
        let proof = state
            .proofs
            .by_author(&self.peer.ed25519_pub)
            .filter(|p| p.public() == self.peer);
        let peer_account = proof.as_ref().and_then(Announce::account_id);
        let own_peer = peer_account.as_deref() == Some(own_account.as_str());
        let manual = state
            .policy
            .snapshot()
            .allowed_accounts
            .into_iter()
            .filter(|a| a.source == PermissionSource::Manual)
            .map(|a| a.id)
            .collect::<HashSet<_>>();
        let relay = proof.as_ref().is_some_and(|p| p.post_office)
            && peer_account.as_ref().is_some_and(|a| manual.contains(a));
        let proofs = state.proofs.announcements();
        let control_target = proofs.iter().find(|a| {
            a.account_id()
                .is_some_and(|id| id != own_account && state.policy.allows(&id))
                && super::super::delivery_receipt::delivery_conversation_id(&me, &a.public())
                    == conversation
        });
        if let Some(target) = control_target {
            return Ok(if self.peer == target.public() || relay {
                Principal::Receipt(target.clone())
            } else {
                Principal::Denied
            });
        }
        let target = proofs.iter().find(|a| {
            a.account_id()
                .is_some_and(|id| id == own_account || state.policy.allows(&id))
                && super::super::conversation::dm_conversation_id(&me, &a.public()) == conversation
        });
        if let Some(target) = target {
            return Ok(if self.peer == target.public() || own_peer || relay {
                Principal::Direct([
                    Author::from_ed25519(me.ed25519_pub),
                    Author::from_ed25519(target.ed25519_pub),
                ])
            } else {
                Principal::Denied
            });
        }
        if state.own.post_office
            && peer_account.as_ref().is_some_and(|a| manual.contains(a))
            && let Some(other) = proofs.iter().find(|a| {
                a.public() != self.peer
                    && a.account_id().is_some_and(|a| manual.contains(&a))
                    && super::super::delivery_receipt::delivery_conversation_id(
                        &self.peer,
                        &a.public(),
                    ) == conversation
            })
        {
            return Ok(Principal::RelayReceipt([
                Author::from_ed25519(self.peer.ed25519_pub),
                Author::from_ed25519(other.ed25519_pub),
            ]));
        }
        if self.node.has_file_scope(conversation)? {
            return Ok(Principal::Files {
                scopes: Box::new(self.node.manifest_scopes(conversation)),
                scope: None,
                parent: None,
                examined: 0,
                skip: 0,
            });
        }
        self.channel_principal(conversation, relay, own_peer, Some(state), prefix)
    }
    fn channel_principal(
        &self,
        conversation: ConversationId,
        relay: bool,
        own_peer: bool,
        private: Option<&PrivacyState>,
        prefix: Option<OrderGeneration>,
    ) -> Result<Principal, LogError> {
        let projection = if let Some(prefix) = prefix {
            self.node
                .channel_checkpoints
                .network_prefix_projection(conversation, prefix)?
        } else {
            self.node
                .channel_checkpoints
                .published_projection(conversation)?
        };
        let Some(projection) = projection.filter(|p| p.authority.current_event().is_some()) else {
            return Ok(Principal::Legacy(Box::new(LegacyChannel::new(
                self,
                conversation,
                relay,
                own_peer,
            ))));
        };
        let authority = &projection.authority;
        let own = self.node.account.public().ed25519_pub;
        let proof = private
            .and_then(|s| s.proofs.by_author(&self.peer.ed25519_pub))
            .or_else(|| {
                if private.is_none() {
                    self.node
                        .roster
                        .lock()
                        .expect("roster lock")
                        .historical_announcement(&self.peer)
                        .cloned()
                } else {
                    None
                }
            })
            .filter(|p| p.public() == self.peer && p.valid_presence());
        let paired = self.node.certified_sibling(&self.peer)
            && proof
                .as_ref()
                .and_then(|p| p.account_cert.as_ref())
                .is_some_and(|c| c.account_ed25519_pub == own);
        let me_allowed = authority.account_grant(&own).is_some();
        let peer_allowed = proof.as_ref().is_some_and(|p| {
            authority.is_member(&self.peer, p)
                || authority.invitation_for_device(&self.peer, p).is_some()
        }) || (paired && me_allowed);
        let custody = private.is_some_and(|s| {
            s.own.post_office
                && proof
                    .as_ref()
                    .and_then(Announce::account_id)
                    .is_some_and(|id| {
                        s.policy
                            .snapshot()
                            .allowed_accounts
                            .iter()
                            .any(|a| a.id == id && a.source == PermissionSource::Manual)
                    })
        });
        let closing = !((me_allowed || custody) && (peer_allowed || relay));
        let mut accounts = [None, None];
        if closing {
            if me_allowed && let Some(proof) = proof.as_ref() {
                accounts[0] = authority.try_registered_account(&self.peer, proof)?;
            }
            if paired
                || ((peer_allowed || relay)
                    && authority
                        .try_registered_account(
                            &self.node.identity.public(),
                            &self.node.own_group_proof(),
                        )?
                        .is_some())
            {
                accounts[1] = Some(own);
            }
        }
        Ok(Principal::Modern {
            projection: Box::new(projection),
            closing,
            accounts,
            account: 0,
            after: None,
        })
    }
    fn receipt_current(&self, header: &EventHeader) -> bool {
        if header.author.ed25519_pub() != &self.node.identity.public().ed25519_pub {
            return true;
        }
        let binding = self
            .node
            .delivery_control_ids
            .lock()
            .expect("control ids lock")
            .get(&header.id)
            .cloned();
        binding.as_ref().is_some_and(|binding| {
            let guard = self.node.privacy.state.read().expect("privacy lock");
            let proof = if let Some(state) = guard.as_ref() {
                state.proofs.by_author(&binding.device.ed25519_pub)
            } else {
                self.node
                    .roster
                    .lock()
                    .expect("roster lock")
                    .historical_announcement(&binding.device)
                    .cloned()
            };
            proof.is_some_and(|p| {
                p.public() == binding.device
                    && p.account_id() == binding.account
                    && super::super::delivery_receipt::delivery_conversation_id(
                        &self.node.identity.public(),
                        &binding.device,
                    ) == header.conversation
            })
        })
    }
    fn principal_owner_allowed(&self, private: Option<&PrivacyState>, author: Author) -> bool {
        private.is_none_or(|state| {
            state
                .proofs
                .by_author(author.ed25519_pub())
                .and_then(|proof| proof.account_id())
                .is_some_and(|id| id == self.node.account_id() || state.policy.allows(&id))
        })
    }
}
fn legacy_needs_body(kind: EventKind) -> bool {
    matches!(
        kind,
        EventKind::MembershipChange | EventKind::ChannelOwnerTransfer
    )
}

fn skip_future_kind(kind: EventKind) -> bool {
    !matches!(
        kind,
        EventKind::MembershipChange
            | EventKind::ChannelOwnerTransfer
            | EventKind::ChannelAccept
            | EventKind::ChannelLeave
    )
}

/// A probe can only exclude a receipt. Stop at the first matching marker
/// and hand it to the existing full-body check outside the rank read.
struct ReceiptScan {
    remaining: usize,
    probes: usize,
    bytes: usize,
    marker: Option<EventHeader>,
}

impl ReceiptScan {
    fn defer(
        &mut self,
        header: &EventHeader,
        prefix: RankPrefix<'_>,
        row_cost: usize,
    ) -> Result<bool, LogError> {
        let Some(remaining) = self.remaining.checked_sub(row_cost) else {
            return Ok(true);
        };
        self.remaining = remaining;
        if !possible_sealed_wire_length(header.ciphertext_bytes) {
            return Ok(false);
        }
        // Wider graphs and tiny budgets retain the scalar path. Never hold
        // the database for more than eight separate BLOB reads in one turn.
        if self.probes == 8 || header.parent_count > 1 || !header.is_batchable_content() {
            return Ok(true);
        }
        let charge = RECEIPT_FRAME.len() + 32 * header.parent_count;
        let Some(remaining) = self.remaining.checked_sub(charge) else {
            return Ok(true);
        };
        self.remaining = remaining;
        self.probes += 1;
        self.bytes += charge;
        if prefix.matches_any(RECEIPT_FRAMES)? {
            self.marker = Some(*header);
            return Ok(true);
        }
        Ok(false)
    }

    fn candidate(&self) -> Option<Active> {
        self.marker.map(|header| {
            let mut active = Active::new(header);
            active.receipt_checked = true;
            active.receipt_candidate = true;
            active
        })
    }
}

impl Preparation {
    fn advance(&mut self) -> PreparationStep {
        self.active = None;
        self.rank += 1;
        PreparationStep {
            rows: 1,
            bytes: std::mem::size_of::<SelectionRow>(),
            ..Default::default()
        }
    }
    fn row_step(
        &mut self,
        store: &GuardedSyncStore<'_>,
        view: &ParticipantView,
        budget: PreparationBudget,
        pending: &mut Vec<SelectionRow>,
    ) -> Result<PreparationStep, LogError> {
        let row_bytes = std::mem::size_of::<SelectionRow>();
        let allowance = budget.rows_for(row_bytes)?;
        let future = self.phase == Phase::Future;
        let count = self.generation.map_or(0, |g| g.count);
        if self.rank as u64 >= count {
            if future {
                if let Some(Principal::Legacy(legacy)) = self.principal.as_mut() {
                    legacy.finish_future();
                }
                self.rank = 0;
                return Ok(self.stage(Phase::Rows));
            }
            let permitted = !matches!(self.principal.as_ref(),Some(Principal::Legacy(legacy)) if !legacy.permitted());
            return Ok(self.stage(if permitted { Phase::Hash } else { Phase::Erase }));
        }
        // Release privacy before log -> database. The preparation owner
        // rechecks the policy generation before publishing this step.
        let private = store
            .node
            .privacy
            .state
            .read()
            .expect("privacy lock")
            .as_ref()
            .is_some_and(|s| s.policy.snapshot().invisible);
        let receipt_filter =
            !future && (private || matches!(self.principal, Some(Principal::Public)));
        let mut first_parents = None;
        if self.active.is_none() {
            let limit = allowance
                .min(MAX_RANK_RUN)
                .min((count - self.rank as u64) as usize);
            let mut scan = ReceiptScan {
                remaining: budget.bytes,
                bytes: 0,
                probes: 0,
                marker: None,
            };
            let mut public_rows = Vec::new();
            let mut batch = None;
            // A departure can suppress a long suffix. The reducer cannot
            // change until the first row it needs to inspect. Reuse its
            // exact skip predicate for every rank, including controls.
            let excluded = match self.principal.as_ref() {
                Some(Principal::Legacy(legacy)) if !future && legacy.skip(EventKind::Message) => {
                    Some(legacy.as_ref())
                }
                _ => None,
            };
            let (skipped, header) = {
                let log = store.node.log.lock().expect("log lock");
                let repo = log.repository()?;
                let job = self.generation.expect("ranked source").job;
                if !future
                    && excluded.is_none()
                    && !matches!(self.principal, Some(Principal::Public))
                {
                    // Reserve one edge per content row so the entire run can be
                    // classified after releasing log and database guards.
                    let rows = allowance
                        .min((budget.bytes / (row_bytes + 64)).max(1))
                        .min(budget.edges)
                        .min(MAX_MESSAGE_RUN)
                        .min((count - self.rank as u64) as usize);
                    let mut page = repo.selection_rank_and_parents(
                        &view.repository,
                        job,
                        (self.rank, self.history_only, rows),
                        self.selection.as_ref().expect("selection"),
                        (pending, budget.edges.min(budget.rows_for_bytes(64)?)),
                        |header, prefix| {
                            if matches!(self.principal.as_ref(), Some(Principal::Legacy(legacy))
                                    if legacy.skip(header.kind) || legacy_needs_body(header.kind))
                            {
                                return Ok(true);
                            }
                            if !receipt_filter {
                                return Ok(false);
                            }
                            if rows == 1 {
                                return Ok(possible_sealed_wire_length(header.ciphertext_bytes));
                            }
                            scan.defer(header, prefix, row_bytes + 64)
                        },
                    )?;
                    if page.len() > 1
                        || (scan.bytes > 0
                            && page.first().is_some_and(|(_, parents)| parents.is_some()))
                    {
                        batch = Some(page);
                        (0, None)
                    } else {
                        let (header, parents) = page.pop().ok_or(LogError::StaleCursor)?;
                        first_parents = parents;
                        (0, Some(header))
                    }
                } else {
                    repo.selection_rank_run(
                        &view.repository,
                        job,
                        self.rank,
                        limit,
                        self.history_only,
                        |header, prefix| {
                            if future {
                                return Ok(skip_future_kind(header.kind));
                            }
                            if let Some(legacy) = excluded {
                                return Ok(legacy.skip(header.kind));
                            }
                            if !header.is_batchable_content()
                                || scan.defer(&header, prefix, row_bytes)?
                            {
                                return Ok(false);
                            }
                            public_rows.push(header);
                            Ok(true)
                        },
                    )?
                }
            };
            if let Some(batch) = batch {
                // Read immutable facts under one source guard, after releasing
                // the log. Exclude broken chains up front, but a possible
                // parent must still be accepted in rank order below. Closing
                // views keep their individual ancestry checks.
                let mut authorized = None;
                if let Some(Principal::Modern {
                    projection,
                    closing: false,
                    ..
                }) = &self.principal
                {
                    let mut candidates = [None; MAX_MESSAGE_RUN];
                    for (index, (header, parents)) in batch.iter().enumerate() {
                        let parents = parents.as_ref().ok_or(LogError::StaleCursor)?;
                        if parents.closed
                            || parents
                                .after
                                .is_some_and(|id| candidates[..index].contains(&Some(id)))
                        {
                            candidates[index] = Some(header.id);
                        }
                    }
                    if candidates.iter().any(Option::is_some) {
                        authorized = Some(projection.authorized_page(candidates)?);
                    }
                }
                let mut work = PreparationStep::default();
                for (header, parents) in batch {
                    let parents = parents.ok_or(LogError::StaleCursor)?;
                    work.edges += parents.examined;
                    work.bytes += parents.examined * 64;
                    let accepted_parent = parents.closed
                        || parents
                            .after
                            .is_some_and(|id| pending.iter().any(|row| row.header.id == id));
                    let step = if accepted_parent {
                        self.active = Some(Active::new(header));
                        self.finish_row(store, view, pending, false, authorized.as_ref())?
                    } else {
                        self.advance()
                    };
                    work.rows += step.rows;
                    work.bytes += step.bytes;
                }
                work.bytes += scan.bytes;
                self.active = scan.candidate();
                return Ok(work);
            }
            if header.is_none() && skipped != limit {
                return Err(LogError::StaleCursor);
            }
            if future || excluded.is_some() {
                self.rank += skipped as i64;
            } else {
                // Finish in rank order with live device policy and profile
                // size checks, after releasing the log and connection guards.
                debug_assert_eq!(public_rows.len(), skipped);
                for row in public_rows {
                    self.active = Some(Active::new(row));
                    self.finish_row(store, view, pending, false, None)?;
                }
            }
            self.active = scan.candidate().or_else(|| header.map(Active::new));
            if skipped > 0 || scan.bytes > 0 {
                return Ok(PreparationStep {
                    rows: skipped,
                    bytes: skipped * row_bytes + scan.bytes,
                    ..Default::default()
                });
            }
        }
        let active = self.active.as_mut().expect("active header");
        if active.rejected {
            return Ok(self.advance());
        }
        let header = active.header;
        if !future
            && matches!(self.principal.as_ref(),Some(Principal::Legacy(legacy)) if legacy.skip(header.kind))
        {
            return Ok(self.advance());
        }
        let is_legacy = matches!(self.principal, Some(Principal::Legacy(_)));
        let legacy_body = is_legacy && legacy_needs_body(header.kind);
        if receipt_filter && !active.receipt_checked {
            let required = if possible_sealed_wire_length(header.ciphertext_bytes) {
                header
                    .parent_count
                    .checked_mul(32)
                    .and_then(|n| n.checked_add(RECEIPT_FRAME.len()))
                    .ok_or(LogError::RepositoryCounterExhausted)?
            } else {
                0
            };
            if required > budget.bytes {
                return Err(LogError::PageBudgetTooSmall { required });
            }
            active.receipt_candidate = if required > 0 {
                let prefix = store
                    .node
                    .log
                    .lock()
                    .expect("log lock")
                    .repository()?
                    .ciphertext_prefix(&header, RECEIPT_FRAME.len())?;
                super::super::delivery_receipt::possible_sealed_wire(
                    header.ciphertext_bytes,
                    &prefix,
                )
            } else {
                false
            };
            active.receipt_checked = true;
            if required > 0 {
                return Ok(PreparationStep {
                    bytes: required,
                    ..Default::default()
                });
            }
        }
        let receipt_candidate = active.receipt_candidate;
        if (legacy_body || receipt_candidate) && active.body.is_none() {
            let required = header
                .stored_bytes
                .checked_mul(3)
                .and_then(|n| n.checked_add(std::mem::size_of::<Event>()))
                .ok_or(LogError::RepositoryCounterExhausted)?;
            if required > budget.bytes {
                return Err(LogError::PageBudgetTooSmall { required });
            }
            let body = store
                .node
                .log
                .lock()
                .expect("log lock")
                .get(&header.id)?
                .ok_or(LogError::StaleCursor)?;
            active.receipt = receipt_candidate
                && super::super::delivery_receipt::valid_sealed_wire(&body.ciphertext);
            if header.kind == EventKind::MembershipChange && active.meta.is_none() {
                active.meta = crate::channel::ChannelMeta::decode(&body.ciphertext);
                active.original_members = active.meta.as_ref().map_or(0, |m| m.members.len());
            }
            active.body = Some(body);
            return Ok(PreparationStep {
                bytes: required,
                ..Default::default()
            });
        }
        if active.receipt && !store.receipt_current(&header) {
            return Ok(self.advance());
        }
        let closed_required =
            !future && (!matches!(self.principal, Some(Principal::Public)) || active.receipt);
        if closed_required && !active.parents_done {
            let step = if let Some(step) = first_parents {
                debug_assert!(!active.receipt && active.parent_after.is_none());
                step
            } else {
                store
                    .node
                    .log
                    .lock()
                    .expect("log lock")
                    .repository()?
                    .selection_parents_step(
                        self.selection.as_ref().expect("selection"),
                        &view.repository,
                        header.id,
                        active.parent_after,
                        (active.receipt, pending),
                        budget.edges.min(budget.rows_for_bytes(64)?),
                    )?
            };
            if !step.closed {
                active.rejected = true;
                return Ok(PreparationStep {
                    edges: step.examined,
                    bytes: step.examined * 64,
                    ..Default::default()
                });
            }
            active.parent_after = step.after;
            active.parents_done = step.complete;
            if !step.complete || step.examined > 0 {
                return Ok(PreparationStep {
                    edges: step.examined,
                    bytes: step.examined * 64,
                    ..Default::default()
                });
            }
        }
        if is_legacy
            && header.kind == EventKind::MembershipChange
            && active.meta.is_some()
            && !active.ancestry_ready
        {
            let selection = self.selection.as_ref().expect("selection");
            if !active.ancestry_started {
                let cleaned = store
                    .node
                    .log
                    .lock()
                    .expect("log lock")
                    .repository()?
                    .clear_selection_marks_step(selection, budget.rows_for(32)?)?;
                if cleaned > 0 {
                    return Ok(PreparationStep {
                        rows: cleaned,
                        bytes: cleaned * 32,
                        ..Default::default()
                    });
                }
                store
                    .node
                    .log
                    .lock()
                    .expect("log lock")
                    .repository()?
                    .mark_selection_ancestors(selection, &[header.id])?;
                active.ancestry_started = true;
                active.ancestry = Some(AncestryProgress {
                    rank: self.rank,
                    parent_after: None,
                });
            }
            let step = store
                .node
                .log
                .lock()
                .expect("log lock")
                .repository()?
                .selection_ancestors_step(
                    selection,
                    &view.repository,
                    self.generation.expect("ranked source").job,
                    active.ancestry.as_mut().expect("ancestry cursor"),
                    budget,
                )?;
            if step.ready {
                active.ancestry_ready = true;
            }
            return Ok(PreparationStep {
                ready: false,
                ..step
            });
        }
        if let Some(meta) = active.meta.as_mut()
            && active.member < meta.members.len()
        {
            let limit = budget.rows_for(64)?;
            let member = meta.members[active.member].user_id();
            let page = store
                .node
                .log
                .lock()
                .expect("log lock")
                .repository()?
                .selection_departure_page(
                    self.selection.as_ref().expect("selection"),
                    i64::from(future),
                    &member,
                    active.departure_after,
                    limit,
                )?;
            let blocked = page.iter().any(|(_, ancestor)| !*ancestor);
            if blocked {
                meta.members.remove(active.member);
                active.departure_after = None;
            } else if page.len() < limit {
                active.member += 1;
                active.departure_after = None;
            } else {
                active.departure_after = page.last().map(|(id, _)| *id);
            }
            return Ok(PreparationStep {
                rows: page.len(),
                bytes: page.len() * 64,
                ..Default::default()
            });
        }
        self.finish_row(store, view, pending, future, None)
    }

    fn finish_row(
        &mut self,
        store: &GuardedSyncStore<'_>,
        view: &ParticipantView,
        pending: &mut Vec<SelectionRow>,
        future: bool,
        authorized: Option<&[Option<EventId>; MAX_MESSAGE_RUN]>,
    ) -> Result<PreparationStep, LogError> {
        let active = self.active.as_mut().expect("active header");
        let header = active.header;
        let accepted = match self.principal.as_mut().expect("principal") {
            Principal::Denied => false,
            Principal::Public => true,
            Principal::Direct(authors) => {
                authors.contains(&header.author)
                    && !matches!(
                        header.kind,
                        EventKind::MembershipChange
                            | EventKind::KeyRotation
                            | EventKind::ChannelRename
                            | EventKind::ChannelOwnerTransfer
                            | EventKind::ChannelLeave
                            | EventKind::ChannelAccept
                    )
            }
            Principal::Receipt(target) => {
                header.kind == EventKind::Message
                    && (header.author.ed25519_pub() == &store.node.identity.public().ed25519_pub
                        && store
                            .node
                            .delivery_control_ids
                            .lock()
                            .expect("control ids lock")
                            .get(&header.id)
                            .is_some_and(|binding| {
                                binding.device == target.public()
                                    && binding.account == target.account_id()
                            })
                        || active.body.as_ref().is_some_and(|body| {
                            super::super::delivery_receipt::open_receipt(
                                &store.node.identity,
                                &store.node.account_id(),
                                target,
                                body,
                            )
                            .is_some()
                        }))
            }
            Principal::RelayReceipt(authors) => {
                authors.contains(&header.author)
                    && header.kind == EventKind::Message
                    && active.receipt
            }
            Principal::Files { .. } => {
                header.kind == EventKind::Message
                    && store
                        .node
                        .log
                        .lock()
                        .expect("log lock")
                        .repository()?
                        .selection_has_author(
                            self.selection.as_ref().expect("selection"),
                            header.author,
                        )?
            }
            Principal::Modern {
                projection,
                closing,
                ..
            } => {
                let allowed = match authorized {
                    Some(page) => page.contains(&Some(header.id)),
                    None => projection.is_authorized(header.id)?,
                };
                allowed
                    && (!*closing
                        || store
                            .node
                            .log
                            .lock()
                            .expect("log lock")
                            .repository()?
                            .selection_is_ancestor(
                                self.selection.as_ref().expect("selection"),
                                header.id,
                            )?)
            }
            Principal::Legacy(legacy) => {
                let meta = active.meta.take().map(|m| (m, active.original_members));
                let (accepted, departure) = if future {
                    (
                        false,
                        legacy.future_step(&header, active.body.as_ref(), meta),
                    )
                } else {
                    legacy.step(&header, active.body.as_ref(), meta, || {
                        let guard = store.node.privacy.state.read().expect("privacy lock");
                        store.principal_owner_allowed(guard.as_ref(), header.author)
                    })
                };
                if let Some(member) = departure {
                    store
                        .node
                        .log
                        .lock()
                        .expect("log lock")
                        .repository()?
                        .selection_departure(
                            self.selection.as_ref().expect("selection"),
                            i64::from(future),
                            &member,
                            header.id,
                        )?;
                }
                accepted
            }
        };
        // Older clients retained signed avatars larger than a sync frame.
        // Keep them locally, but never let one block a newer profile page.
        if header.kind == EventKind::Profile
            && header.encoded_bytes
                > crate::transport::MAX_PLAINTEXT - crate::eventlog::sync::SYNC_MARGIN
        {
            return Ok(self.advance());
        }
        if accepted {
            let own = header.author.ed25519_pub() == &store.node.identity.public().ed25519_pub;
            let device_policy = store.node.device_sync_policy();
            let selected = match header.kind {
                EventKind::Message => device_policy.history,
                EventKind::FileManifest => device_policy.attachments,
                _ => true,
            };
            let inventory_only = store.inbound
                && !view.policy.sibling
                && !view.policy.share_messages
                && (self.policy_local_channel
                    || matches!(
                        self.principal,
                        Some(Principal::Modern { .. } | Principal::Legacy(_))
                    ));
            pending.push(SelectionRow {
                header,
                rank: self.rank,
                candidate: !store.pull_only && !inventory_only && (!self.restricted || own),
                selected,
                own,
                receipt: active.receipt,
            });
            self.metadata.count += 1;
            capabilities(&mut self.metadata, header.kind);
        }
        Ok(self.advance())
    }
}

#[cfg(test)]
mod parking_tests {
    use super::*;
    use crate::{
        eventlog::sync::range::RangeProgress,
        identity::{account::Account, device::DeviceIdentity},
    };

    #[tokio::test]
    async fn participant_network_modern_page_keeps_parent_and_authority_fences() {
        use crate::storage::database::observations::READ_GUARDS;

        let directory = tempfile::tempdir().unwrap();
        let peer = DeviceIdentity::generate();
        let proof = Announce::new_with_account(&peer, &Account::generate(), "Peer", 9);
        let (node, _, _) = crate::node::test_support::node_with_files(
            directory.path(),
            DeviceIdentity::generate(),
            Account::generate(),
            &proof,
        );
        let channel = node
            .create_account_channel_invited_if("Page", vec![], |commit| commit())
            .await
            .unwrap();
        let controls = node.log.lock().unwrap().events(&channel).unwrap().len();
        for _ in 0..8 {
            node.append_event(channel, EventKind::Message, vec![1])
                .unwrap();
        }
        // The nonmember's row and its dependent child cannot enter the selection.
        let denied = {
            let mut log = node.log.lock().unwrap();
            let (parents, clock) = log.prepare(&channel).unwrap();
            let event = Event::new(
                &peer,
                channel,
                1,
                parents,
                clock,
                1,
                EventKind::Message,
                vec![2],
            );
            let id = event.id;
            log.append_durable(event).unwrap();
            id
        };
        node.append_event(channel, EventKind::Message, vec![3])
            .unwrap();
        node.await_channel_metadata(channel).await.unwrap();

        let owner = node.sync_store(&peer.public());
        let store = owner.lock().unwrap();
        let view = store.open_view(&channel).unwrap();
        let mut prep = Preparation::default();
        let mut pending = Vec::new();
        for _ in 0..128 {
            if prep.phase == Phase::Classify {
                break;
            }
            prep.step_inner(&store, &view, Default::default(), &mut pending)
                .unwrap();
        }
        assert!(prep.phase == Phase::Classify);
        prep.principal = Some(
            store
                .channel_principal(channel, true, false, None, None)
                .unwrap(),
        );
        assert!(matches!(
            prep.principal,
            Some(Principal::Modern { closing: false, .. })
        ));
        prep.phase = Phase::Rows;
        for _ in 0..128 {
            if prep.rank == controls as i64 {
                break;
            }
            prep.row_step(&store, &view, Default::default(), &mut pending)
                .unwrap();
        }
        assert_eq!(prep.rank, controls as i64);
        let staged = pending.len();
        let unit = std::mem::size_of::<SelectionRow>();
        let budget = PreparationBudget {
            rows: 8,
            edges: 8,
            bytes: 8 * (unit + 64),
        };
        let before = READ_GUARDS.get();
        let page = prep.row_step(&store, &view, budget, &mut pending).unwrap();
        assert_eq!(
            READ_GUARDS.get() - before,
            2,
            "one rank guard and one projection guard"
        );
        assert_eq!((page.rows, page.edges, page.bytes), (8, 8, budget.bytes));
        assert_eq!(pending.len(), staged + 8);
        let accepted = pending.last().unwrap().header.id;
        let before = READ_GUARDS.get();
        let rejected = prep.row_step(&store, &view, budget, &mut pending).unwrap();
        assert_eq!(READ_GUARDS.get() - before, 2);
        assert_eq!(
            (rejected.rows, rejected.edges, pending.len()),
            (2, 2, staged + 8)
        );
        // Revisit the same eight ranks without the staged control parent.
        // No descendant can become reachable, so no projection read is needed.
        prep.rank = controls as i64;
        pending.clear();
        let before = READ_GUARDS.get();
        let rejected = prep.row_step(&store, &view, budget, &mut pending).unwrap();
        assert_eq!(READ_GUARDS.get() - before, 1);
        assert_eq!((rejected.rows, rejected.edges, pending.len()), (8, 8, 0));
        let Some(Principal::Modern { projection, .. }) = prep.principal else {
            unreachable!()
        };
        let ids = [Some(denied), None, Some(accepted)];
        assert_eq!(
            projection.authorized_page(ids).unwrap(),
            [None, None, Some(accepted)]
        );
        // Duplicate IDs keep their original slots across gaps, denied
        // rows and absent facts, even when the query returns a sparse set.
        let mixed: [Option<EventId>; 16] = std::array::from_fn(|i| match i % 4 {
            0 => Some(denied),
            1 => None,
            2 => Some(accepted),
            _ => Some(EventId::new([0x5a; 32])),
        });
        assert_eq!(
            projection.authorized_page(mixed).unwrap(),
            mixed.map(|id| id.filter(|value| *value == accepted))
        );
        node.append_event(channel, EventKind::Message, vec![4])
            .unwrap();
        assert!(matches!(
            projection.authorized_page(ids),
            Err(LogError::StaleCursor)
        ));
        assert!(matches!(
            projection.authorized_page(mixed),
            Err(LogError::StaleCursor)
        ));
    }

    #[tokio::test]
    async fn participant_network_future_run_obeys_bytes_rows_and_membership_boundary() {
        let directory = tempfile::tempdir().unwrap();
        let peer = DeviceIdentity::generate();
        let proof = Announce::new_with_account(&peer, &Account::generate(), "Peer", 9);
        let (node, _, _) = crate::node::test_support::node_with_files(
            directory.path(),
            DeviceIdentity::generate(),
            Account::generate(),
            &proof,
        );
        let conversation = ConversationId::new([77; 32]);
        let mut parent = None;
        for seq in 1..=41 {
            // A mixed chain must not degrade into one read per non-message.
            // Ranks 8..38 fall just outside the possible receipt range.
            let kind = match seq {
                41 => EventKind::ChannelAccept,
                4 | 12 => EventKind::Edit,
                5 | 13 => EventKind::Delete,
                6 | 14 => EventKind::React,
                7 | 15 => EventKind::ReadMarker,
                8 | 16 => EventKind::FileManifest,
                9 | 17 => EventKind::Profile,
                _ => EventKind::Message,
            };
            let event = Event::new(
                &node.identity,
                conversation,
                seq,
                parent.into_iter().collect(),
                seq,
                0,
                kind,
                match seq {
                    9..=23 => vec![7; 95],
                    24..=38 => vec![7; 609],
                    40 => {
                        let mut wire = RECEIPT_FRAME.to_vec();
                        wire.extend(
                            bincode::serialize(&crate::dm::SealedEnvelope {
                                ephemeral_pub: [1; 32],
                                ciphertext: vec![2; 48],
                            })
                            .unwrap(),
                        );
                        wire
                    }
                    _ => vec![7; 128],
                },
            );
            parent = Some(event.id);
            node.log.lock().unwrap().append_durable(event).unwrap();
        }
        let generation = {
            let log = node.log.lock().unwrap();
            let repo = log.repository().unwrap();
            repo.ensure_order(&conversation, CausalOrder::Logical)
                .unwrap();
            for _ in 0..128 {
                if repo
                    .order_generation(&conversation, CausalOrder::Logical)
                    .unwrap()
                    .is_some()
                {
                    break;
                }
                repo.order_step(&conversation, CausalOrder::Logical, Default::default())
                    .unwrap();
            }
            repo.order_generation(&conversation, CausalOrder::Logical)
                .unwrap()
                .unwrap()
        };
        let owner = node.sync_store(&peer.public());
        let store = owner.lock().unwrap();
        let view = store.open_view(&conversation).unwrap();
        let mut prep = Preparation {
            generation: Some(generation),
            phase: Phase::Future,
            ..Default::default()
        };
        let mut pending = Vec::new();
        let unit = std::mem::size_of::<SelectionRow>();
        // Same rank budget, eight short ordinary rows vs eight longer ones.
        // Include every prefix in the work budget even when it is a miss.
        for start in [8, 0, 0] {
            let mut probe = Preparation {
                generation: Some(generation),
                phase: Phase::Rows,
                rank: start,
                principal: Some(Principal::Public),
                ..Default::default()
            };
            let seek_runs = || {
                node.storage
                    .database()
                    .read(|c| {
                        Ok(c.prepare_cached(
                    "SELECT conversation,rowid FROM retained_events WHERE domain=?1 AND id=?2",
                )?.reset_status(rusqlite::StatementStatus::Run))
                    })
                    .unwrap()
            };
            let _ = seek_runs();
            let before = READ_GUARDS.get();
            let step = probe
                .row_step(
                    &store,
                    &view,
                    PreparationBudget {
                        rows: 8,
                        edges: 8,
                        bytes: 8 * (unit + 72),
                    },
                    &mut pending,
                )
                .unwrap();
            let bytes = step.bytes;
            assert_eq!(step.rows, 8);
            let guards = READ_GUARDS.get() - before;
            let seeks = seek_runs();
            eprintln!(
                "public start={start} rows={} guards={guards} rowid_seeks={seeks} charged={bytes}",
                pending.len()
            );
            assert_eq!(pending.len(), 8);
            assert_eq!(bytes, 8 * unit + if start == 0 { 40 + 7 * 72 } else { 0 });
            assert_eq!(guards, 1);
            assert_eq!(seeks, 0);
            pending.clear();
        }
        for (rows, units, expected) in [(64, 2, 2), (3, 64, 3), (64, 64, 32), (64, 64, 3)] {
            let budget = PreparationBudget {
                rows,
                edges: 1,
                bytes: units * unit,
            };
            let work = prep.row_step(&store, &view, budget, &mut pending).unwrap();
            assert_eq!(
                (work.rows, work.bytes, work.edges),
                (expected, unit * expected, 0)
            );
            assert!(pending.is_empty());
        }
        assert_eq!(prep.rank, 40);
        assert_eq!(Some(prep.active.unwrap().header.id), parent);
        check_departed_run(&store, &view, conversation, generation, &peer);
        // The ordinary pass must use the combined read even when a 128-byte
        // message could be a receipt on a different privacy path.
        let selection = node
            .log
            .lock()
            .unwrap()
            .repository()
            .unwrap()
            .begin_selection(&view.repository, 4, 128)
            .unwrap()
            .unwrap();
        let mut direct = Preparation {
            generation: Some(generation),
            selection: Some(selection),
            phase: Phase::Rows,
            principal: Some(Principal::Direct([
                Author::from_ed25519(node.identity.public().ed25519_pub),
                Author::from_ed25519(peer.public().ed25519_pub),
            ])),
            ..Default::default()
        };
        use crate::storage::database::observations::READ_GUARDS;
        // Public selection can admit ordinary headers without reading parents,
        // but a tight budget leaves the next prefix for its own step.
        let mut public = Preparation {
            generation: Some(generation),
            phase: Phase::Rows,
            rank: 8,
            principal: Some(Principal::Public),
            ..Default::default()
        };
        let before = READ_GUARDS.get();
        for (rows, units, expected) in [(32, 2, 2), (3, 32, 3), (32, 26, 25)] {
            let budget = PreparationBudget {
                rows,
                edges: 1,
                bytes: units * unit,
            };
            let step = public
                .row_step(&store, &view, budget, &mut pending)
                .unwrap();
            assert_eq!(
                (step.rows, step.bytes, step.edges),
                (expected, unit * expected, 0)
            );
        }
        assert_eq!(READ_GUARDS.get() - before, 3);
        assert_eq!(
            (public.rank, pending.len(), public.metadata.count),
            (38, 30, 30)
        );
        assert!(
            pending
                .iter()
                .enumerate()
                .all(|(i, row)| row.rank == 8 + i as i64 && !row.receipt)
        );
        let prefix = public
            .row_step(&store, &view, PreparationBudget::default(), &mut pending)
            .unwrap();
        assert_eq!((prefix.rows, prefix.bytes, pending.len()), (0, 72, 30));
        assert_eq!(READ_GUARDS.get() - before, 4);
        pending.clear();

        // A full marker after an ordinary short message is a hard stop.
        // It pays for the prefix once. Only the next step may read the body.
        let mut mixed = Preparation {
            generation: Some(generation),
            phase: Phase::Rows,
            rank: 38,
            principal: Some(Principal::Public),
            ..Default::default()
        };
        let bodies = || {
            node.log
                .lock()
                .unwrap()
                .repository()
                .unwrap()
                .body_read_counts()
        };
        let before = bodies();
        let step = mixed
            .row_step(&store, &view, PreparationBudget::default(), &mut pending)
            .unwrap();
        assert_eq!((step.rows, step.bytes, mixed.rank), (1, unit + 2 * 72, 39));
        assert_eq!(bodies(), before);
        let active = mixed.active.as_ref().unwrap();
        assert!(active.receipt_checked && active.receipt_candidate && active.body.is_none());
        let body = mixed
            .row_step(&store, &view, PreparationBudget::default(), &mut pending)
            .unwrap();
        assert_eq!(body.rows, 0);
        assert!(mixed.active.as_ref().unwrap().receipt);
        // The sender has no active delivery binding for this signed envelope.
        mixed
            .row_step(&store, &view, PreparationBudget::default(), &mut pending)
            .unwrap();
        assert_eq!((pending.len(), mixed.rank), (1, 40));
        pending.clear();
        let before = READ_GUARDS.get();
        let charged = direct
            .row_step(
                &store,
                &view,
                PreparationBudget {
                    rows: 8,
                    edges: 8,
                    bytes: 8 * (unit + 64),
                },
                &mut pending,
            )
            .unwrap();
        assert_eq!(
            (charged.rows, charged.edges, charged.bytes),
            (8, 7, 8 * unit + 7 * 64)
        );
        assert_eq!(pending.len(), 8);
        assert_eq!(
            READ_GUARDS.get() - before,
            1,
            "one read for eight dependent ranks"
        );
        pending.clear();
        // A missing first parent must reject the whole chain, even though
        // subsequent parents were read in the same call. Charge every edge.
        let before = READ_GUARDS.get();
        let rejected = direct
            .row_step(
                &store,
                &view,
                PreparationBudget {
                    rows: 64,
                    edges: 4,
                    bytes: 8 * (unit + 64),
                },
                &mut pending,
            )
            .unwrap();
        assert_eq!(READ_GUARDS.get() - before, 1);
        assert_eq!(
            (rejected.rows, rejected.edges, rejected.bytes),
            (4, 4, 4 * (unit + 64))
        );
        assert!(pending.is_empty());
        assert_eq!(direct.metadata.count, 8);
        direct.rank = 0;
        direct.metadata.count = 0;
        let short = direct
            .row_step(
                &store,
                &view,
                PreparationBudget {
                    rows: 64,
                    edges: 64,
                    bytes: 2 * (unit + 64),
                },
                &mut pending,
            )
            .unwrap();
        assert_eq!((short.rows, short.edges, pending.len()), (2, 1, 2));
        direct.rank = 0;
        direct.metadata.count = 0;
        pending.clear();
        // A full run can depend on an accepted row from the preceding
        // run. Stop before acceptance even if the budget admits more.
        let before = READ_GUARDS.get();
        for rows in [16, 16, 8] {
            let step = direct
                .row_step(&store, &view, PreparationBudget::default(), &mut pending)
                .unwrap();
            assert_eq!(step.rows, rows);
        }
        assert_eq!(READ_GUARDS.get() - before, 3);
        assert_eq!((direct.rank, pending.len()), (40, 40));
        assert!(direct.active.is_none());
        // Excluding the author must suppress both root and dependent rows.
        let allowed = direct.principal.take();
        direct.principal = Some(Principal::Direct(
            [Author::from_ed25519(peer.public().ed25519_pub); 2],
        ));
        direct.rank = 0;
        direct.metadata.count = 0;
        pending.clear();
        let rejected = direct
            .row_step(&store, &view, PreparationBudget::default(), &mut pending)
            .unwrap();
        assert_eq!((rejected.rows, rejected.edges), (16, 15));
        assert!(pending.is_empty());
        assert_eq!(direct.metadata.count, 0);
        direct.principal = allowed;
        direct.rank = 0;
        let single = PreparationBudget {
            rows: 1,
            ..Default::default()
        };
        let before = READ_GUARDS.get();
        let root = direct
            .row_step(&store, &view, single, &mut pending)
            .unwrap();
        let next = direct
            .row_step(&store, &view, single, &mut pending)
            .unwrap();
        assert_eq!(READ_GUARDS.get() - before, 2);
        assert_eq!((root.rows, next.edges, pending.len()), (1, 1, 1));
        let child = direct
            .row_step(&store, &view, single, &mut pending)
            .unwrap();
        assert_eq!((child.rows, pending.len()), (1, 2));
        // The same ordinary row in the legacy authorization pass must still
        // charge the edge and see the parent staged in this turn.
        direct.principal = Some(Principal::Legacy(Box::new(LegacyChannel::new(
            &store,
            conversation,
            false,
            false,
        ))));
        let before = READ_GUARDS.get();
        let legacy = direct
            .row_step(&store, &view, single, &mut pending)
            .unwrap();
        assert_eq!(READ_GUARDS.get() - before, 1);
        assert_eq!((legacy.edges, legacy.bytes), (1, 64));
        assert!(!direct.active.as_ref().unwrap().rejected);

        for kind in [
            EventKind::MembershipChange,
            EventKind::ChannelOwnerTransfer,
            EventKind::ChannelAccept,
            EventKind::ChannelLeave,
        ] {
            assert!(!skip_future_kind(kind));
        }
    }

    fn check_departed_run(
        store: &GuardedSyncStore<'_>,
        view: &ParticipantView,
        conversation: ConversationId,
        generation: OrderGeneration,
        peer: &DeviceIdentity,
    ) {
        use crate::channel::{ChannelMeta, ChannelState};
        use crate::storage::database::observations::READ_GUARDS;

        let mut legacy = LegacyChannel::new(store, conversation, false, false);
        legacy.state = Some(ChannelState::from_meta(
            conversation,
            ChannelMeta {
                name: "joined".into(),
                members: vec![store.node.identity.public(), peer.public()],
                epoch: 0,
                owner: store.node.identity.public().user_id(),
            },
        ));
        let leave = Event::new(
            peer,
            conversation,
            1,
            vec![],
            1,
            0,
            EventKind::ChannelLeave,
            vec![],
        );
        assert!(
            legacy
                .step(&EventHeader::of(&leave, 0), None, None, || false)
                .0
        );
        let mut prep = Preparation {
            generation: Some(generation),
            phase: Phase::Rows,
            principal: Some(Principal::Legacy(Box::new(legacy))),
            ..Default::default()
        };
        let mut pending = Vec::new();
        let unit = std::mem::size_of::<SelectionRow>();
        let before = READ_GUARDS.get();
        for (rows, units, expected) in [(64, 2, 2), (3, 64, 3), (64, 64, 32), (64, 64, 3)] {
            let budget = PreparationBudget {
                rows,
                edges: 1,
                bytes: units * unit,
            };
            let work = prep.row_step(store, view, budget, &mut pending).unwrap();
            assert_eq!(
                (work.rows, work.bytes, work.edges),
                (expected, expected * unit, 0)
            );
        }
        assert_eq!(READ_GUARDS.get() - before, 4);
        assert!(pending.is_empty());
        assert_eq!(prep.rank, 40);
        assert_eq!(prep.active.unwrap().header.kind, EventKind::ChannelAccept);
    }

    #[tokio::test]
    async fn parked_complete_range_keeps_readiness_but_failed_save_does_not() {
        let directory = tempfile::tempdir().unwrap();
        let peer = DeviceIdentity::generate();
        let proof = Announce::new_with_account(&peer, &Account::generate(), "Peer", 9);
        let (node, _, _) = crate::node::test_support::node_with_files(
            directory.path(),
            DeviceIdentity::generate(),
            Account::generate(),
            &proof,
        );
        let conversation =
            crate::node::conversation::dm_conversation_id(&node.identity.public(), &peer.public());
        let owner = node.sync_store(&peer.public());
        let mut store = owner.lock().unwrap();
        store.bind_session_peer(&peer.public());
        // Warm only real metadata; capture the measured view after that source
        // qualification exists, so parking cannot hide behind a cold stamp.
        let warm = store.open_view(&conversation).unwrap();
        let mut ready = false;
        for _ in 0..128 {
            if store
                .prepare_view_step(&warm, PreparationBudget::default())
                .unwrap()
                .ready
            {
                ready = true;
                break;
            }
        }
        assert!(ready);
        drop(warm);
        let view = store.open_view(&conversation).unwrap();
        ready = false;
        for _ in 0..128 {
            if matches!(
                store.range_prepare(&view).unwrap(),
                RangeProgress::Ready { .. }
            ) {
                ready = true;
                break;
            }
        }
        assert!(ready && store.reusable_view(&view).unwrap());
        assert!(store.retain_range_view(view).unwrap().is_none());
        let view = store
            .take_custody_view(&conversation)
            .unwrap()
            .expect("range owner retained");
        assert!(
            store.reusable_view(&view).unwrap(),
            "parking a committed complete selection must preserve read-only readiness"
        );
        let saved = {
            let preparation = view.preparation.lock().unwrap();
            node.log
                .lock()
                .unwrap()
                .repository()
                .unwrap()
                .selection_progress(preparation.selection().unwrap(), &view.repository)
                .unwrap()
                .unwrap()
        };
        let step = store
            .prepare_view_step(&view, PreparationBudget::default())
            .unwrap();
        assert!(step.ready && step.rows == 0 && step.edges == 0 && step.bytes == 0);
        {
            let mut preparation = view.preparation.lock().unwrap();
            assert_eq!(
                node.log
                    .lock()
                    .unwrap()
                    .repository()
                    .unwrap()
                    .selection_progress(preparation.selection().unwrap(), &view.repository)
                    .unwrap()
                    .unwrap(),
                saved,
                "a ready parked query cannot overwrite its persisted resume capsule with dropped reducers"
            );
            preparation.restore_history_owner(&store, &view).unwrap();
            assert!(
                preparation.principal.is_some(),
                "the actual classified owner must remain restorable for a later append"
            );
            preparation.park_range();
        }
        // Real SQL save failure must fence an in-memory Ready phase. Parking
        // may discard reducers, but cannot certify an uncommitted checkpoint.
        node.storage.database().transaction(|c| {
            c.execute_batch("CREATE TEMP TRIGGER test_park_failed_progress BEFORE UPDATE ON participant_work.participant_sync_progress BEGIN SELECT RAISE(ABORT,'injected parked progress failure'); END;")?;
            Ok(())
        }).unwrap();
        assert!(
            view.preparation
                .lock()
                .unwrap()
                .save_history_progress(&store, &view)
                .is_err()
        );
        assert!(!store.reusable_view(&view).unwrap());
        assert!(store.retain_range_view(view).unwrap().is_none());
        let view = store
            .take_custody_view(&conversation)
            .unwrap()
            .expect("failed owner remains retryable");
        assert!(
            !store.reusable_view(&view).unwrap(),
            "a failed save remains unready across parking"
        );
        node.storage
            .database()
            .transaction(|c| {
                c.execute_batch("DROP TRIGGER test_park_failed_progress")?;
                Ok(())
            })
            .unwrap();
    }
    #[tokio::test]
    async fn small_dm_range_preparation_finishes_without_phase_only_network_turns() {
        let directory = tempfile::tempdir().unwrap();
        let peer = DeviceIdentity::generate();
        let proof = Announce::new_with_account(&peer, &Account::generate(), "Peer", 9);
        let (node, _, _) = crate::node::test_support::node_with_files(
            directory.path(),
            DeviceIdentity::generate(),
            Account::generate(),
            &proof,
        );
        let conversation =
            crate::node::conversation::dm_conversation_id(&node.identity.public(), &peer.public());
        node.append_event_with_profile_parent(
            conversation,
            crate::eventlog::EventKind::Message,
            vec![7],
            None,
        )
        .unwrap();
        let owner = node.sync_store(&peer.public());
        let mut store = owner.lock().unwrap();
        store.bind_session_peer(&peer.public());
        let view = store.open_view(&conversation).unwrap();
        let mut count = None;
        for _ in 0..2 {
            match store.range_prepare(&view).unwrap() {
                RangeProgress::Ready {
                    count: selected, ..
                } => {
                    count = Some(selected);
                    break;
                }
                RangeProgress::More => {}
                RangeProgress::Unsupported => {
                    panic!("an authorized direct source supports bounded ranges")
                }
            }
        }
        assert_eq!(
            count,
            Some(1),
            "a one-record source must not require phase-only network continuations while its original work allowance remains"
        );
    }
    #[tokio::test]
    async fn requested_export_keeps_one_allowance_across_preparation_stages() {
        use crate::eventlog::sync::network::{ExportPageBudget, RequestedExportStatus};
        let directory = tempfile::tempdir().unwrap();
        let peer = DeviceIdentity::generate();
        let proof = Announce::new_with_account(&peer, &Account::generate(), "Peer", 9);
        let (node, _, _) = crate::node::test_support::node_with_files(
            directory.path(),
            DeviceIdentity::generate(),
            Account::generate(),
            &proof,
        );
        let conversation =
            crate::node::conversation::dm_conversation_id(&node.identity.public(), &peer.public());
        let mut target = None;
        for _ in 0..17 {
            target = Some(
                node.append_event_with_profile_parent(
                    conversation,
                    crate::eventlog::EventKind::Message,
                    vec![7],
                    None,
                )
                .unwrap()
                .1,
            );
        }
        let target = target.unwrap();
        let owner = node.sync_store(&peer.public());
        let mut store = owner.lock().unwrap();
        store.bind_session_peer(&peer.public());
        let view = store.open_view(&conversation).unwrap();
        let budget = PreparationBudget {
            rows: 8,
            edges: 16,
            bytes: 64 * 1024,
        };
        let mut complete = false;
        for _ in 0..256 {
            let response = store
                .requested_export(
                    &view,
                    &[target],
                    ExportPageBudget {
                        examined: 1,
                        events: 1,
                        encoded_bytes: 64 * 1024,
                        allocated_bytes: 256 * 1024,
                    },
                    budget,
                )
                .unwrap();
            assert!(
                response.work.rows <= budget.rows
                    && response.work.edges <= budget.edges
                    && response.work.bytes <= budget.bytes,
                "completed preparation phases must share the caller's original total allowance"
            );
            match response.status {
                RequestedExportStatus::Preparing => assert!(response.events.is_empty()),
                RequestedExportStatus::Unsupported => {
                    panic!("authorized direct export must be supported")
                }
                RequestedExportStatus::More => {}
                RequestedExportStatus::Complete => {
                    assert_eq!(
                        response
                            .events
                            .iter()
                            .map(|event| event.id)
                            .collect::<Vec<_>>(),
                        vec![target]
                    );
                    complete = true;
                    break;
                }
            }
        }
        assert!(
            complete,
            "small bounded stages must eventually prepare the exact requested event"
        );
    }
}
