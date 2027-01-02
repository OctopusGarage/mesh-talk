//! Production participant network adapter. A finite authorization selection lives
//! in the encrypted profile DB; unchanged pages only check scalar revisions.
//! Preparation advances bounded header/edge pages and yields in the session owner.
mod linear_file;
mod recent_history;
use super::prepared_views::Purpose;
use super::*;
use crate::eventlog::{
    repository::network::{
        AuthorityRead, ExportCursor, HaveCursor, HistorySyncBinding, NetworkView,
    },
    repository::order::OrderGeneration,
    repository::selection::UploadRankSource,
    sync::{
        FileConsentStatus,
        network::{
            ExportPage, ExportPageBudget, FileAvailability, IdPageBudget, NetworkSyncStore,
            PreparationBudget, PreparationStep, SyncMetadata, SyncPage,
        },
    },
};
use crate::node::channel_projection_cache::{PagedProjectionScope, PullComparisonScope};
use crate::node::filebook::scopes::OfferProbe;
use crate::node::work_observation::reason as query_reason;
use crate::storage::work_summary::{Activity, activity};
use std::sync::{Mutex, atomic::Ordering};

pub(in crate::node) struct RetainedSelection {
    purpose: Purpose,
    denied: bool,
    inbound: bool,
    pull_only: bool,
    view: ParticipantView,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CustodyCheckout {
    AllowContinuation,
    RequireReady,
}

enum PreparedReturn {
    Qualified(Purpose),
    FileCandidate,
}

/// Only the synchronous checkout may use this observation. Never park it
/// with the selection or carry it through preparation or a network wait.
struct CheckedOutSelection {
    retained: RetainedSelection,
    exact: Option<HistorySyncStamp>,
}

/// Exact local history and authorization observation, not mailbox completion.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(in crate::node) struct HistorySyncStamp {
    pub(super) fingerprint: [u8; 32],
}

/// A process-local selection and the directory revision used to build
/// its exact stamp. Nothing here is serialized as completion evidence.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::node) struct SelectionStamp {
    pub(in crate::node) exact: HistorySyncStamp,
    directory: Option<u64>,
}

impl From<HistorySyncStamp> for SelectionStamp {
    fn from(exact: HistorySyncStamp) -> Self {
        // A resumed history cut has no paired directory observation.
        Self {
            exact,
            directory: None,
        }
    }
}

impl From<HistoryObservation> for SelectionStamp {
    fn from(current: HistoryObservation) -> Self {
        Self {
            exact: current.stamp,
            directory: current.directory_revision,
        }
    }
}

impl SelectionStamp {
    fn baseline(&self) -> Option<HistoryBaseline<'_>> {
        Some(HistoryBaseline {
            stamp: &self.exact,
            directory: HistoryDirectory::new(self.directory?),
            relay: None,
        })
    }
}

struct HistoryBaseline<'a> {
    stamp: &'a HistorySyncStamp,
    directory: HistoryDirectory,
    // A publication depends on a third principal in addition to both peers.
    relay: Option<&'a PublicIdentity>,
}

/// Only a warm, settled replay can advance the journal cursor. The original
/// directory revision stays bound to the unmodified completion stamp.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::node) struct HistoryDirectory {
    issued: u64,
    checked: u64,
}

impl HistoryDirectory {
    pub(in crate::node) fn new(issued: u64) -> Self {
        Self {
            issued,
            checked: issued,
        }
    }
}

/// A fresh V3 observation. A proven unrelated refresh can preserve local
/// preparation or a replay deadline. It cannot certify a send or a grant.
pub(in crate::node) struct HistoryObservation {
    binding: HistorySyncBinding,
    pub(in crate::node) stamp: HistorySyncStamp,
    pub(in crate::node) directory_revision: Option<u64>,
    pub(in crate::node) unrelated_refresh: Option<HistoryDirectory>,
}

/// One bounded runtime cache entry. Its existing SQL selection and profile
/// lease stay owned until this entry is evicted; no guard crosses an await.
pub(in crate::node) struct HistoryUpload {
    view: ParticipantView,
    peer: PublicIdentity,
    denied: bool,
    cache_eligible: bool,
    inbound: bool,
    pull_only: bool,
    export_initialized: Mutex<bool>,
    export_ready: Mutex<bool>,
}

impl HistoryUpload {
    // Exclusive resume validates the live participant and order before and
    // after extending the cut. Only pair that extension with the exact source
    // observed before resume. A racing append or an unchanged finite cutoff
    // leaves the old stamp alone. Reuse still requires a finished export.
    pub(in crate::node) fn bind_extended_publication(&mut self, before: HistoryObservation) {
        if !*self.export_ready.get_mut().expect("upload export lock")
            && self.view.repository.history_binding == before.binding
        {
            self.view.replace_stamp(before.into());
        }
    }

    pub(in crate::node) fn reusable_history_selection(
        &self,
        stamp: &HistorySyncStamp,
    ) -> Option<[u8; 16]> {
        if !self.cache_eligible
            || self.view.exact_stamp() != Some(stamp)
            || !*self.export_ready.try_lock().ok()?
        {
            return None;
        }
        self.ready_selection_id()
    }

    /// Only the same live SQL selection can reuse a retired rank cursor.
    pub(in crate::node) fn ready_selection_id(&self) -> Option<[u8; 16]> {
        let preparation = self.view.preparation.try_lock().ok()?;
        preparation
            .ready()
            .then(|| {
                preparation
                    .selection()
                    .ok()
                    .map(|selection| selection.runtime_id())
            })
            .flatten()
    }

    pub(in crate::node) fn history_generation(
        &self,
    ) -> Option<crate::eventlog::repository::order::OrderGeneration> {
        self.view
            .preparation
            .lock()
            .expect("view preparation lock")
            .history_generation()
    }

    /// Only for declining a page before doing work. Every admitted attempt
    /// still reads the live selection, cursor, policy and exact ordered IDs.
    pub(in crate::node) fn dense_history_count(&self, job: [u8; 16]) -> Option<u64> {
        if !*self.export_ready.try_lock().ok()? {
            return None;
        }
        let preparation = self.view.preparation.try_lock().ok()?;
        let order = preparation.history_generation()?;
        (order.job == job
            && preparation.ready()
            && preparation.selection().ok()?.outgoing_prefix() == order.count)
            .then_some(order.count)
    }

    pub(in crate::node) fn recipient(&self) -> &PublicIdentity {
        &self.peer
    }

    /// Runtime scheduling progress only; never authorization or custody evidence.
    pub(in crate::node) fn preparation_progress(&self) -> (u8, bool, bool) {
        let phase = self
            .view
            .preparation
            .lock()
            .expect("view preparation lock")
            .progress_phase();
        let initialized = *self.export_initialized.lock().expect("upload export lock");
        let ready = *self.export_ready.lock().expect("upload export lock");
        (phase, initialized, ready)
    }
}

#[cfg(test)]
pub(in crate::node) struct HistoryUploadPage {
    pub(in crate::node) events: Vec<Event>,
    pub(in crate::node) next_rank: i64,
    pub(in crate::node) complete: bool,
}

pub(in crate::node) struct HistoryUploadIdPage {
    pub(in crate::node) ranks: Vec<i64>,
    pub(in crate::node) ids: Vec<EventId>,
    pub(in crate::node) next_rank: i64,
    pub(in crate::node) complete: bool,
}

#[derive(Clone, PartialEq, Eq, serde::Serialize)]
pub(super) struct Policy {
    privacy_generation: u64,
    pending: [u8; 32],
    pub(super) network_paused: bool,
    // Recheck declarations from memory without rescanning offers per chunk.
    // The effective decision is already part of the serialized policy stamp.
    #[serde(skip)]
    audience_scopes: Option<Vec<ConversationId>>,
    pub(super) share_messages: bool,
    pub(super) sibling: bool,
    device_policy: u64,
}
#[derive(Clone, PartialEq, Eq, serde::Serialize)]
struct Observation {
    source: i64,
    destructive_policy: i64,
    roster: Option<[u8; 32]>,
    proofs: Option<u64>,
    file_scopes: (u64, (u64, u64)),
    controls: Option<[i64; 32]>,
    delivery_controls: u64,
    established: Option<[u8; 32]>,
}
impl Observation {
    fn permits_preparation_progress(&self, current: &Self) -> bool {
        let mut expected = self.clone();
        match (self.controls, current.controls) {
            // Complete kind metadata distinguishes ordinary appends from policy
            // changes without discarding the repository's finite cutoff.
            (Some(before), Some(after)) if before == after => expected.source = current.source,
            // Cold backfill may establish the first control stamp, but cannot
            // certify any concurrent append while its previous stamp is absent.
            (None, Some(_)) if self.source == current.source => {
                expected.controls = current.controls
            }
            _ => {}
        }
        expected == *current
    }
}
pub(in crate::node) struct ParticipantView {
    pub(super) conversation: ConversationId,
    pub(super) repository: NetworkView,
    pub(super) preparation: Box<Mutex<super::principal::Preparation>>,
    pub(super) policy: Policy,
    observed: Mutex<Observation>,
    // Staged invitations already have an 8 MiB owner budget.
    pub(super) pending: Vec<EventId>,
    export_have: Mutex<Option<[u8; 32]>>,
    range_export_phase: Mutex<u8>,
    recent_ready: std::sync::atomic::AtomicBool,
    range_checkpoint: Mutex<Option<crate::eventlog::sync::range::index::Checkpoint>>,
    range_receiver: Mutex<crate::eventlog::sync::range::RangeBuild<ParticipantHaveCursor>>,
    range: Mutex<crate::eventlog::sync::range::RangeBuild<i64>>,
    sibling_closure: bool,
    // Finite views travel through nested futures. Keep the paired stamp
    // off their stacks and reuse the allocation on a warm checkout.
    metadata_stamp: Option<Box<SelectionStamp>>,
    // Keep only active finite cuts stable against physical Profile reclamation.
    // Parked derived indexes must release this count-only maintenance lease.
    compaction_lease: Option<super::super::node::ProfileCompactionLease>,
}
impl ParticipantView {
    fn replace_stamp(&mut self, stamp: SelectionStamp) {
        if let Some(previous) = self.metadata_stamp.as_deref_mut() {
            *previous = stamp;
        } else {
            self.metadata_stamp = Some(Box::new(stamp));
        }
    }

    fn exact_stamp(&self) -> Option<&HistorySyncStamp> {
        self.metadata_stamp.as_ref().map(|s| &s.exact)
    }

    /// An owned continuation resumes its captured prefix. A completed
    /// independent answer instead needs an exact current history stamp.
    fn continues_range(&mut self) -> bool {
        if self
            .range_checkpoint
            .get_mut()
            .expect("owned checkpoint")
            .as_ref()
            .is_some_and(|checkpoint| checkpoint.ordered_cursor().is_some())
        {
            return true;
        }
        let preparation = self.preparation.get_mut().expect("owned preparation");
        preparation.history_only()
            && (!preparation.was_ready()
                || (!self.recent_ready.load(Ordering::Acquire)
                    && self
                        .range
                        .get_mut()
                        .expect("owned range")
                        .snapshot()
                        .is_none()
                    && self
                        .range_receiver
                        .get_mut()
                        .expect("owned receiver")
                        .snapshot()
                        .is_none()))
    }
}

#[derive(Clone)]
pub(in crate::node) enum ParticipantHaveCursor {
    Retained(HaveCursor),
    Pending(usize),
}
#[derive(Clone)]
pub(in crate::node) struct ParticipantExportCursor {
    retained: ExportCursor,
    have: [u8; 32],
}
impl GuardedSyncStore<'_> {
    #[cfg(test)]
    pub(in crate::node) fn prepare_range_selection_for_test(
        &self,
        view: &ParticipantView,
    ) -> Result<(), LogError> {
        // Stop at the real boundary between selection preparation and range
        // index construction, retaining the actual partial range owner.
        loop {
            let (supported, work) = self.requested_prepare(view, PreparationBudget::default())?;
            assert!(supported);
            if work.ready {
                return Ok(());
            }
        }
    }
    fn evict_idle_range_pressure(&self) -> bool {
        let retired = {
            let mut cache = self
                .node
                .prepared_sync_views
                .lock()
                .expect("prepared sync cache");
            (0..8)
                .filter_map(|_| cache.retire_oldest())
                .collect::<Vec<_>>()
        };
        let evicted = !retired.is_empty();
        // SQL selection retirement and last Arc index reservations run outside
        // the cache lock. Active views/snapshots are never forcibly retired.
        drop(retired);
        if evicted {
            activity(Activity::ViewPressure);
        }
        evicted
    }
    fn park_sync_preparation(
        &mut self,
        view: ParticipantView,
        purpose: Purpose,
    ) -> Result<Option<ParticipantView>, LogError> {
        self.validate_view(&view)?;
        self.park_validated_sync_preparation(view, purpose)
    }
    // Only for an owned view checked in this synchronous call. Checkout
    // revalidates both the parked selection and its current authority.
    fn park_validated_sync_preparation(
        &mut self,
        mut view: ParticipantView,
        purpose: Purpose,
    ) -> Result<Option<ParticipantView>, LogError> {
        if !self.use_node_preparation
            || !view.pending.is_empty()
            || !self.pending_channels.is_empty()
        {
            return Ok(Some(view));
        }
        let preparation = view.preparation.get_mut().expect("owned preparation");
        if preparation.history_only() != (purpose == Purpose::Ordinary) || !preparation.park_range()
        {
            return Ok(Some(view));
        }
        let sql_bytes = self
            .node
            .log
            .lock()
            .expect("log")
            .repository()?
            .selection_cache_bytes(preparation.selection()?)?;
        let bytes = (64usize * 1024)
            .saturating_add(
                view.pending
                    .capacity()
                    .saturating_mul(std::mem::size_of::<EventId>()),
            )
            .saturating_add(view.range.lock().expect("range").retained_heap_bytes())
            .saturating_add(
                view.range_receiver
                    .lock()
                    .expect("receiver")
                    .retained_heap_bytes(),
            )
            .saturating_add(
                view.range_checkpoint
                    .lock()
                    .expect("checkpoint")
                    .as_ref()
                    .map_or(0, |checkpoint| checkpoint.heap_bytes()),
            );
        if !super::prepared_views::PreparedCache::<RetainedSelection>::accepts_bytes(bytes) {
            // The active exchange may retain an oversized derived plan under
            // its existing connection admission; never pretend the idle cache
            // retained it and silently restart preparation every turn.
            return Ok(Some(view));
        }
        // Ordinary ranges are checked out by scope only. Their captured
        // metadata stays on the view and checkout observes live authority
        // under a new compaction lease before it can reuse any progress.
        let stamp = if purpose == Purpose::Ordinary {
            None
        } else {
            let Some(stamp) = self.history_sync_stamp(&view.conversation)? else {
                return Ok(Some(view));
            };
            if Some(&stamp) != view.metadata_stamp.as_ref().map(|s| &s.exact) {
                return Ok(Some(view));
            }
            Some(stamp)
        };
        drop(view.compaction_lease.take());
        preparation
            .selection
            .as_mut()
            .ok_or(LogError::StaleCursor)?
            .park();
        let scope = self.prepared_scope(view.conversation, purpose);
        // A concurrent recent page or unfinished range can return after a
        // ready source for this cut. Never transfer a checkpoint or issued
        // token between selections. Checkout still requalifies the winner.
        let receiver = view.range_receiver.get_mut().expect("owned receiver");
        let unissued = purpose == Purpose::Ordinary
            && view.metadata_stamp.is_some()
            && view
                .range_checkpoint
                .get_mut()
                .expect("owned checkpoint")
                .is_none()
            && view
                .range
                .get_mut()
                .expect("owned range")
                .snapshot()
                .is_none()
            && receiver.snapshot().is_none();
        let mut cache = self.node.prepared_sync_views.lock().expect("cache");
        if unissued
            && let Some(parked) = cache.parked_mut(&scope)
            && parked.view.metadata_stamp == view.metadata_stamp
            && parked.view.repository.history_binding == view.repository.history_binding
            && parked
                .view
                .range
                .get_mut()
                .expect("parked range")
                .snapshot()
                .is_some()
            // A source alone need not cover the receiver's entire Have set.
            && (receiver.is_pristine()
                || parked
                    .view
                    .range_receiver
                    .get_mut()
                    .expect("parked receiver")
                    .snapshot()
                    .is_some())
        {
            drop(cache);
            activity(Activity::ViewSourceKept);
            return Ok(None);
        }
        let retired = cache.insert_range(
            scope,
            stamp,
            bytes,
            sql_bytes,
            RetainedSelection {
                purpose,
                denied: self.denied,
                inbound: self.inbound,
                pull_only: self.pull_only,
                view,
            },
            std::time::Instant::now(),
        );
        drop(cache);
        if !retired.is_empty() {
            activity(Activity::ViewDisplaced);
        }
        drop(retired);
        Ok(None)
    }
    fn range_live_stamp(
        &self,
        conversation: &ConversationId,
    ) -> Result<HistorySyncStamp, LogError> {
        use sha2::Digest;
        let bytes = bincode::serialize(&self.network_observation(conversation)?)
            .map_err(|e| LogError::Serialization(e.to_string()))?;
        Ok(HistorySyncStamp {
            fingerprint: sha2::Sha256::digest(bytes).into(),
        })
    }
    // Only for pages inside one synchronous, validated operation. The
    // repository still checks selection ownership and the captured cut per
    // page. Callers recheck live policy before publishing any result.
    fn validated_have_page(
        &self,
        view: &ParticipantView,
        after: Option<&ParticipantHaveCursor>,
        budget: IdPageBudget,
    ) -> Result<SyncPage<EventId, ParticipantHaveCursor>, LogError> {
        if let Some(ParticipantHaveCursor::Pending(start)) = after {
            if *start > view.pending.len() {
                return Err(LogError::StaleCursor);
            }
            let end = start
                .saturating_add(budget.ids.min(budget.examined))
                .min(view.pending.len());
            let result = SyncPage {
                items: view.pending[*start..end].to_vec(),
                examined: end - start,
                next: (end < view.pending.len()).then_some(ParticipantHaveCursor::Pending(end)),
            };
            return Ok(result);
        }
        let retained_after = match after {
            Some(ParticipantHaveCursor::Retained(cursor)) => Some(cursor),
            None => None,
            Some(ParticipantHaveCursor::Pending(_)) => unreachable!(),
        };
        let page = {
            let preparation = view.preparation.lock().expect("view preparation lock");
            if !preparation.ready() {
                return Err(LogError::StaleCursor);
            }
            self.node
                .log
                .lock()
                .expect("log lock")
                .repository()?
                .selected_have_page(
                    preparation.selection()?,
                    &view.repository,
                    retained_after,
                    budget,
                )?
        };
        let next = page
            .next
            .map(ParticipantHaveCursor::Retained)
            .or_else(|| (!view.pending.is_empty()).then_some(ParticipantHaveCursor::Pending(0)));
        Ok(SyncPage {
            items: page.items,
            examined: page.examined,
            next,
        })
    }

    fn validated_inventory_page(
        &self,
        view: &ParticipantView,
        after: Option<i64>,
        budget: IdPageBudget,
    ) -> Result<SyncPage<EventId, i64>, LogError> {
        let preparation = view.preparation.lock().expect("view preparation lock");
        let (ids, next, complete) = self
            .node
            .log
            .lock()
            .expect("log lock")
            .repository()?
            .selected_upload_id_rank_page(
                preparation.selection()?,
                &view.repository,
                after.unwrap_or(-1),
                UploadRankSource::Inventory,
                budget,
                |_| {},
            )?;
        Ok(SyncPage {
            items: ids,
            next: (!complete).then_some(next),
            examined: budget.examined,
        })
    }

    fn requested_prepare(
        &self,
        view: &ParticipantView,
        budget: PreparationBudget,
    ) -> Result<(bool, PreparationStep), LogError> {
        budget.validate()?;
        self.validate_view(view)?;
        // A fully qualified SQL export remains valid at its captured cutoff.
        // Restoring its principal against a newer logical order can reject
        // legitimate older-timestamp ancestors received during repair.
        if view
            .preparation
            .lock()
            .expect("view preparation lock")
            .was_ready()
            && *view.range_export_phase.lock().expect("range export phase") == 2
        {
            view.preparation
                .lock()
                .expect("view preparation lock")
                .selection()?;
            return Ok((
                true,
                PreparationStep {
                    ready: true,
                    ..Default::default()
                },
            ));
        }
        view.preparation
            .lock()
            .expect("view preparation lock")
            .enable_history_upload();
        let mut work = PreparationStep::default();
        if !view
            .preparation
            .lock()
            .expect("view preparation lock")
            .ready()
        {
            // The entry check covers this synchronous turn. The preparation
            // helper still compares the observation and live policy after work.
            work = self.prepare_validated_view_step(view, budget)?;
            if !work.ready {
                return Ok((true, work));
            }
            work.ready = false;
        }
        if self.export_preparation_needs_have(view)? {
            return Ok((false, work));
        }
        let mut phase = view.range_export_phase.lock().expect("range export phase");
        // Only completed stages share unused allowance. A partial/blocked stage
        // yields instead of looping in place; 0 -> 1 -> 2 is monotonic, so at
        // most two export steps can follow this one principal step.
        for _ in 0..2 {
            if *phase == 2 {
                work.ready = true;
                break;
            }
            let remaining = PreparationBudget {
                rows: budget.rows - work.rows,
                edges: budget.edges - work.edges,
                bytes: budget.bytes - work.bytes,
            };
            if remaining.rows == 0 || remaining.edges == 0 || remaining.bytes == 0 {
                break;
            }
            let next = match if *phase == 0 {
                self.reset_export_step(view, remaining)
            } else {
                self.prepare_export_step(view, &HashSet::new(), remaining)
            } {
                Ok(step) => step,
                Err(LogError::PageBudgetTooSmall { required })
                    if (work.rows != 0 || work.edges != 0 || work.bytes != 0)
                        && required <= budget.bytes =>
                {
                    break;
                }
                Err(error) => return Err(error),
            };
            work.rows += next.rows;
            work.edges += next.edges;
            work.bytes += next.bytes;
            if !next.ready {
                break;
            }
            *phase += 1;
            work.ready = *phase == 2;
        }
        self.validate_view(view)?;
        Ok((true, work))
    }
    fn prepared_scope(
        &self,
        conversation: ConversationId,
        purpose: Purpose,
    ) -> super::prepared_views::Scope {
        super::prepared_views::Scope {
            peer: self.peer.clone(),
            purpose,
            conversation,
            inbound: self.inbound,
            pull_only: self.pull_only,
            denied: self.denied,
        }
    }
    /// The caller owns the prepared view and has just matched the exact
    /// history stamp. Recheck live authority before consulting its export.
    fn bind_ready_export(
        &self,
        view: &ParticipantView,
        have: &HashSet<EventId>,
    ) -> Result<bool, LogError> {
        let needs_have = self.export_preparation_needs_have(view)?;
        let fingerprint = crate::eventlog::sync::fingerprint(have.iter().copied().collect());
        let mut prepared = view.export_have.lock().expect("view export lock");
        let reusable = prepared.is_some() && (!needs_have || *prepared == Some(fingerprint));
        if reusable {
            // The plan is unchanged, but subsequent pages still bind the fresh
            // query and reject a cursor from any other Have set.
            *prepared = Some(fingerprint);
        }
        Ok(reusable)
    }
    fn checkout_custody_view(
        &mut self,
        conversation: &ConversationId,
        mode: CustodyCheckout,
    ) -> Result<Option<ParticipantView>, LogError> {
        let retained = self.take_retained_selection(conversation);
        #[cfg(test)]
        if let Err(error) = &retained {
            self.node.trace_account_client(&self.peer, || {
                format!("history_checkout_failed error={error}")
            });
        }
        let retained = match retained {
            Ok(retained) => retained,
            Err(LogError::StaleCursor) => {
                self.node
                    .observe_mailbox_work(query_reason::QUERY_VIEW_INVALID, None);
                return Ok(None);
            }
            Err(error) => return Err(error),
        };
        let Some(CheckedOutSelection { retained, exact }) = retained else {
            self.node
                .observe_mailbox_work(query_reason::QUERY_VIEW_ABSENT, None);
            return Ok(None);
        };
        let RetainedSelection {
            purpose,
            denied,
            inbound,
            pull_only,
            mut view,
        } = retained;
        if purpose != Purpose::Ordinary
            || view.conversation != *conversation
            || denied != self.denied
            || inbound != self.inbound
            || pull_only != self.pull_only
            || self.node.runtime_work.is_closed()
        {
            self.node
                .observe_mailbox_work(query_reason::QUERY_SCOPE_MISS, None);
            return Ok(None);
        }
        let independent = mode == CustodyCheckout::RequireReady;
        if independent
            && !view
                .preparation
                .get_mut()
                .expect("owned preparation")
                .ready()
        {
            return Ok(None);
        }
        if independent || !view.continues_range() {
            let current = match exact {
                Some(stamp) => Some(stamp),
                None => self.history_sync_stamp(conversation)?,
            };
            if current.is_none() || current.as_ref() != view.exact_stamp() {
                self.node
                    .observe_mailbox_work(query_reason::QUERY_STAMP_MISS, None);
                return Ok(None);
            }
        }
        match self.validate_view(&view) {
            Ok(()) => {
                // The first exact stamp was checked after activating the
                // selection. Observe again after live validation to reject
                // an append during that check, even for a valid finite cut.
                if independent
                    && self.history_sync_stamp(conversation)?.as_ref() != view.exact_stamp()
                {
                    self.node
                        .observe_mailbox_work(query_reason::QUERY_STAMP_MISS, None);
                    return Ok(None);
                }
                self.node
                    .observe_mailbox_work(query_reason::QUERY_VIEW_REUSED, None);
                #[cfg(test)]
                self.node
                    .trace_account_client(&self.peer, || "network_view_requalified".into());
                Ok(Some(view))
            }
            Err(LogError::StaleCursor) => {
                self.node
                    .observe_mailbox_work(query_reason::QUERY_VIEW_INVALID, None);
                Ok(None)
            }
            Err(error) => Err(error),
        }
    }
    fn take_retained_selection(
        &mut self,
        conversation: &ConversationId,
    ) -> Result<Option<CheckedOutSelection>, LogError> {
        if !self.use_node_preparation {
            let mut value = self.custody_view.take();
            if let Some(retained) = &mut value {
                retained.view.compaction_lease =
                    Some(self.node.acquire_profile_compaction_lease()?);
            }
            return Ok(value.map(|retained| CheckedOutSelection {
                retained,
                exact: None,
            }));
        }
        self.take_node_prepared_selection(conversation, Purpose::Ordinary)
    }
    fn take_node_prepared_selection(
        &self,
        conversation: &ConversationId,
        purpose: Purpose,
    ) -> Result<Option<CheckedOutSelection>, LogError> {
        if self.node.runtime_work.is_closed() {
            return Ok(None);
        }
        let scope = self.prepared_scope(*conversation, purpose);
        // A miss opens a fresh view through the normal authority path. Only
        // a present candidate needs a compaction lease and a checkout stamp.
        if !self
            .node
            .prepared_sync_views
            .lock()
            .expect("prepared sync cache lock")
            .contains_scope(&scope)
        {
            if purpose == Purpose::Ordinary {
                activity(Activity::ViewNotCached);
            }
            return Ok(None);
        }
        // Reacquire before observing the current cut or checking out an idle plan.
        let compaction_lease = (!purpose.is_history())
            .then(|| self.node.acquire_profile_compaction_lease())
            .transpose()?;
        // A completed history plan owns its paired observation. Take it
        // exclusively before checking the first stamp, outside the cache
        // lock. A displaced cursor still names its exact SQL selection.
        let stamp = if matches!(purpose, Purpose::Ordinary | Purpose::History) {
            None
        } else {
            let Some(stamp) = self.history_sync_stamp(conversation)? else {
                return Ok(None);
            };
            Some(stamp)
        };
        let (value, retired) = {
            let mut cache = self
                .node
                .prepared_sync_views
                .lock()
                .expect("prepared sync cache lock");
            if self.node.runtime_work.is_closed() {
                return Ok(None);
            }
            if let Some(stamp) = &stamp
                && !matches!(purpose, Purpose::HistoryResume(_))
            {
                cache.take(&scope, stamp)
            } else {
                (cache.take_candidate(&scope), Vec::new())
            }
        };
        drop(retired);
        if let Some(mut value) = value {
            value.view.compaction_lease = compaction_lease;
            let stamp = if purpose == Purpose::History {
                let Some(current) = self.ready_history_source(&value.view)? else {
                    return Ok(None);
                };
                Some(current.stamp)
            } else {
                stamp
            };
            if self.node.runtime_work.is_closed() {
                return Ok(None);
            }
            self.node
                .log
                .lock()
                .expect("log lock")
                .repository()?
                .activate_cached_selection(
                    value
                        .view
                        .preparation
                        .get_mut()
                        .expect("owned view preparation")
                        .selection
                        .as_mut()
                        .ok_or(LogError::StaleCursor)?,
                )?;
            // A partial range never consumes the latest binding. Its
            // caller checks the active view and live policy under the new
            // lease before returning any progress, even after an append.
            let unchecked = |retained| CheckedOutSelection {
                retained,
                exact: None,
            };
            let stamp = match stamp {
                Some(stamp) if purpose.is_history() => {
                    // HistoryResume may have a newer directory revision. Leave
                    // its original stamp untouched until the owner checks the
                    // exact binding, live participant and published order.
                    return Ok(Some(CheckedOutSelection {
                        retained: value,
                        exact: Some(stamp),
                    }));
                }
                Some(stamp) => stamp,
                None if value.view.continues_range() => return Ok(Some(unchecked(value))),
                None => {
                    // Only a ready ordinary selection can carry work across a
                    // proven third-party refresh. Never advance a partial cut.
                    let baseline = if value
                        .view
                        .preparation
                        .get_mut()
                        .expect("owned preparation")
                        .ready()
                    {
                        value
                            .view
                            .metadata_stamp
                            .as_deref()
                            .and_then(SelectionStamp::baseline)
                    } else {
                        None
                    };
                    match self.observe_history_at(conversation, None, baseline)? {
                        Some(current)
                            if current.unrelated_refresh.is_some()
                                || value.view.exact_stamp() == Some(&current.stamp) =>
                        {
                            let exact = current.stamp.clone();
                            if current.unrelated_refresh.is_some() {
                                // The caller still checks the live participant and
                                // independent requests take another exact stamp.
                                value.view.replace_stamp(current.into());
                                activity(Activity::ViewDirectoryRefresh);
                            }
                            return Ok(Some(CheckedOutSelection {
                                retained: value,
                                exact: Some(exact),
                            }));
                        }
                        Some(current) => current.stamp,
                        None => self.range_live_stamp(conversation)?,
                    }
                }
            };
            if value.view.exact_stamp() != Some(&stamp) {
                activity(Activity::ViewChanged);
                let old_count = value
                    .view
                    .preparation
                    .get_mut()
                    .expect("owned preparation")
                    .history_generation()
                    .map(|g| g.count);
                let Some(old_count) = old_count else {
                    activity(Activity::ViewIneligible);
                    return Ok(None);
                };
                let source_complete = value
                    .view
                    .range
                    .get_mut()
                    .expect("owned range")
                    .snapshot()
                    .is_some_and(|snapshot| {
                        snapshot
                            .index()
                            .summary(crate::eventlog::sync::range::index::Prefix::root())
                            .is_ok_and(|s| s.count as u64 == old_count)
                    });
                let receiver_complete = value
                    .view
                    .range_receiver
                    .get_mut()
                    .expect("owned receiver")
                    .snapshot()
                    .is_some_and(|snapshot| {
                        snapshot
                            .index()
                            .summary(crate::eventlog::sync::range::index::Prefix::root())
                            .is_ok_and(|s| s.count as u64 == old_count)
                    });
                let eligible = value.view.pending.is_empty()
                    && value
                        .view
                        .preparation
                        .get_mut()
                        .expect("owned preparation")
                        .history_only()
                    && (source_complete
                        || receiver_complete
                        || value.view.recent_ready.load(Ordering::Acquire));
                if !eligible {
                    activity(Activity::ViewIneligible);
                    return Ok(None);
                }
                let old_have_end = value.view.repository.have_end_cursor();
                let mut upload = HistoryUpload {
                    view: value.view,
                    peer: self.peer.clone(),
                    denied: self.denied,
                    inbound: self.inbound,
                    pull_only: self.pull_only,
                    cache_eligible: true,
                    export_initialized: Mutex::new(true),
                    export_ready: Mutex::new(true),
                };
                if !self.resume_history_upload(&mut upload)? {
                    activity(Activity::ViewResumeMiss);
                    return Ok(None);
                }
                activity(Activity::ViewResumed);
                if source_complete {
                    upload
                        .view
                        .range
                        .get_mut()
                        .expect("owned range")
                        .resume_after(
                            i64::try_from(old_count)
                                .map_err(|_| LogError::RepositoryCounterExhausted)?
                                - 1,
                        );
                } else {
                    *upload.view.range.get_mut().expect("owned range") = Default::default();
                }
                *upload
                    .view
                    .range_export_phase
                    .get_mut()
                    .expect("exportphase") = if source_complete { 1 } else { 0 };
                if receiver_complete {
                    let cursor = ParticipantHaveCursor::Retained(
                        upload.view.repository.extend_have_cursor(&old_have_end)?,
                    );
                    upload
                        .view
                        .range_receiver
                        .get_mut()
                        .expect("receiver")
                        .resume_after(cursor);
                } else {
                    *upload.view.range_receiver.get_mut().expect("receiver") = Default::default();
                }
                *upload.view.range_checkpoint.get_mut().expect("checkpoint") = None;
                upload.view.recent_ready.store(false, Ordering::Release);
                upload.view.replace_stamp(stamp.into());
                value.view = upload.view;
            }
            Ok(Some(unchecked(value)))
        } else {
            Ok(None)
        }
    }
    fn cache_prepared_view(
        &self,
        mut view: ParticipantView,
        admission: PreparedReturn,
    ) -> Result<Option<ParticipantView>, LogError> {
        let purpose = match admission {
            PreparedReturn::Qualified(purpose) => purpose,
            PreparedReturn::FileCandidate => Purpose::Ordinary,
        };
        // Pending uninvited ancestry remains operation-owned, never node-wide.
        let history = purpose.is_history()
            || view
                .preparation
                .get_mut()
                .expect("owned preparation")
                .history_only();
        if !view.pending.is_empty()
            || !self.pending_channels.is_empty()
            || !view
                .preparation
                .get_mut()
                .expect("owned view preparation")
                .compact_for_cache(history)
        {
            return Ok(Some(view));
        }
        let bytes = match view
            .preparation
            .get_mut()
            .expect("owned view preparation")
            .cached_bytes
        {
            Some(bytes) => bytes,
            None => {
                let bytes = self
                    .node
                    .log
                    .lock()
                    .expect("log lock")
                    .repository()?
                    .selection_cache_bytes(
                        view.preparation
                            .get_mut()
                            .expect("owned view preparation")
                            .selection()?,
                    )?;
                view.preparation
                    .get_mut()
                    .expect("owned view preparation")
                    .cached_bytes = Some(bytes);
                bytes
            }
        };
        if !super::PreparedSyncCache::accepts_bytes(bytes) {
            return Ok(Some(view));
        }
        let scope = self.prepared_scope(view.conversation, purpose);
        let stamp = view.exact_stamp().cloned().ok_or(LogError::StaleCursor)?;
        let (retired, compaction_lease) = {
            let mut cache = self
                .node
                .prepared_sync_views
                .lock()
                .expect("prepared sync cache lock");
            // Retirement closes commit authority before draining the cache.
            // A request can finish after a sibling has returned a newer plan.
            // Never displace it with an unchecked candidate from before the send.
            if self.node.runtime_work.is_closed()
                || (matches!(admission, PreparedReturn::FileCandidate)
                    && cache.contains_scope(&scope))
            {
                return Ok(Some(view));
            }
            // Owned mutable access takes no preparation mutex or DB lock here.
            view.preparation
                .get_mut()
                .expect("owned view preparation")
                .selection
                .as_mut()
                .ok_or(LogError::StaleCursor)?
                .park();
            let compaction_lease = view.compaction_lease.take();
            let retired = cache.insert(
                scope,
                stamp,
                bytes,
                RetainedSelection {
                    purpose,
                    denied: self.denied,
                    inbound: self.inbound,
                    pull_only: self.pull_only,
                    view,
                },
                std::time::Instant::now(),
            );
            (retired, compaction_lease)
        };
        drop(retired);
        drop(compaction_lease);
        if purpose == Purpose::Ordinary {
            self.node
                .observe_mailbox_work(query_reason::QUERY_VIEW_RETAINED, None);
        }
        Ok(None)
    }
    pub(in crate::node) fn history_upload_id_page(
        &self,
        upload: &HistoryUpload,
        after_rank: i64,
        budget: IdPageBudget,
    ) -> Result<HistoryUploadIdPage, LogError> {
        budget.validate()?;
        self.validate_history_upload(upload)?;
        if !*upload.export_ready.lock().expect("upload export lock") {
            return Err(LogError::StaleCursor);
        }
        let mut ranks = Vec::new();
        let (ids, next_rank, complete) = {
            let preparation = upload
                .view
                .preparation
                .lock()
                .expect("view preparation lock");
            if !preparation.ready() {
                return Err(LogError::StaleCursor);
            }
            self.node
                .log
                .lock()
                .expect("log lock")
                .repository()?
                .selected_upload_id_rank_page(
                    preparation.selection()?,
                    &upload.view.repository,
                    after_rank,
                    UploadRankSource::History {
                        upper: preparation
                            .history_generation()
                            .map_or(0, |generation| generation.count),
                    },
                    budget,
                    |rank| ranks.push(rank),
                )?
        };
        self.validate_history_upload(upload)?;
        Ok(HistoryUploadIdPage {
            ranks,
            ids,
            next_rank,
            complete,
        })
    }

    pub(in crate::node) fn history_upload_event(
        &self,
        upload: &HistoryUpload,
        id: EventId,
        max_bytes: usize,
    ) -> Result<Option<Event>, LogError> {
        self.prepare_history_upload_event(upload, id, max_bytes, std::convert::identity)
    }

    /// Prepare local data only. The callback runs without selection or log
    /// locks. No result may escape until the same view has been checked again.
    pub(in crate::node) fn prepare_history_upload_event<T>(
        &self,
        upload: &HistoryUpload,
        id: EventId,
        max_bytes: usize,
        prepare: impl FnOnce(Event) -> T,
    ) -> Result<Option<T>, LogError> {
        self.validate_history_upload(upload)?;
        if !*upload.export_ready.lock().expect("upload export lock") {
            return Err(LogError::StaleCursor);
        }
        let event = {
            let preparation = upload
                .view
                .preparation
                .lock()
                .expect("view preparation lock");
            if !preparation.ready() {
                return Err(LogError::StaleCursor);
            }
            self.node
                .log
                .lock()
                .expect("log lock")
                .repository()?
                .selected_upload_event(
                    preparation.selection()?,
                    &upload.view.repository,
                    id,
                    preparation
                        .history_generation()
                        .map_or(0, |generation| generation.count),
                    max_bytes,
                )?
        };
        let prepared = event.map(prepare);
        self.validate_history_upload(upload)?;
        Ok(prepared)
    }

    pub(in crate::node) fn history_upload_contains(
        &self,
        upload: &HistoryUpload,
        id: EventId,
    ) -> Result<bool, LogError> {
        self.validate_history_upload(upload)?;
        if !*upload.export_ready.lock().expect("upload export lock") {
            return Err(LogError::StaleCursor);
        }
        let contains = {
            let preparation = upload
                .view
                .preparation
                .lock()
                .expect("view preparation lock");
            if !preparation.ready() {
                return Err(LogError::StaleCursor);
            }
            self.node
                .log
                .lock()
                .expect("log lock")
                .repository()?
                .selected_upload_contains(
                    preparation.selection()?,
                    &upload.view.repository,
                    id,
                    preparation
                        .history_generation()
                        .map_or(0, |generation| generation.count),
                )?
        };
        self.validate_history_upload(upload)?;
        Ok(contains)
    }

    pub(in crate::node) fn open_history_upload(
        &self,
        conversation: &ConversationId,
    ) -> Result<HistoryUpload, LogError> {
        self.open_history_upload_for(conversation, None)
    }

    pub(in crate::node) fn needs_history_selection(&self, conversation: ConversationId) -> bool {
        !self.denied
            && self.pending_channels.is_empty()
            && !self.node.runtime_work.is_closed()
            && !self
                .node
                .prepared_sync_views
                .lock()
                .expect("prepared sync cache lock")
                .contains_scope(&self.prepared_scope(conversation, Purpose::History))
    }

    pub(in crate::node) fn open_history_upload_for(
        &self,
        conversation: &ConversationId,
        resume: Option<[u8; 16]>,
    ) -> Result<HistoryUpload, LogError> {
        let mut requested = resume.map_or(Purpose::History, Purpose::HistoryResume);
        let mut cached = None;
        if !self.denied && self.pending_channels.is_empty() {
            cached = self.take_node_prepared_selection(conversation, requested)?;
            if cached.is_none() && resume.is_some() {
                // A missing prefix owner can still reuse an ordinary history
                // plan. The caller checks the selection ID before using ranks.
                requested = Purpose::History;
                cached = self.take_node_prepared_selection(conversation, requested)?;
            }
        }
        if let Some(CheckedOutSelection {
            retained,
            exact: Some(before),
        }) = cached
        {
            let RetainedSelection {
                purpose,
                denied,
                inbound,
                pull_only,
                view,
            } = retained;
            if purpose == requested
                && denied == self.denied
                && inbound == self.inbound
                && pull_only == self.pull_only
                && view.metadata_stamp.is_some()
                && let Some(after) = self.observe_history_at(
                    conversation,
                    Some(&view.repository.history_binding),
                    None,
                )?
                && after.stamp == before
            {
                let mut upload = HistoryUpload {
                    view,
                    peer: self.peer.clone(),
                    denied: self.denied,
                    cache_eligible: true,
                    inbound: self.inbound,
                    pull_only: self.pull_only,
                    export_initialized: Mutex::new(true),
                    export_ready: Mutex::new(true),
                };
                match self.validate_history_upload(&upload) {
                    Ok(()) => {
                        // Only a live view of this exact cut may use the new
                        // full stamp. A completion still needs a fresh check.
                        if purpose == Purpose::History && upload.view.exact_stamp() != Some(&before)
                        {
                            activity(Activity::HistoryDirectoryRefresh);
                        }
                        upload.view.replace_stamp(after.into());
                        self.node
                            .observe_mailbox_work(query_reason::QUERY_VIEW_REUSED, None);
                        return Ok(upload);
                    }
                    Err(LogError::StaleCursor) if matches!(purpose, Purpose::HistoryResume(_)) => {}
                    Err(error) => return Err(error),
                }
            }
        }
        let mut view = NetworkSyncStore::open_view(self, conversation)?;
        // HistoryUpload can remain dormant in its upload cache between jobs.
        // Its existing binding/refresh owner handles physical compaction; it
        // must not inherit the ordinary active exchange's maintenance lease.
        drop(view.compaction_lease.take());
        // Connection-staged invitation ancestry belongs to that connection's
        // bounded exchange, not a reusable retained-history upload.
        if !view.pending.is_empty() {
            return Err(LogError::StaleCursor);
        }
        view.preparation
            .lock()
            .expect("view preparation lock")
            .enable_history_upload();
        let upload = HistoryUpload {
            view,
            peer: self.peer.clone(),
            denied: self.denied,
            cache_eligible: !self.denied && self.pending_channels.is_empty(),
            inbound: self.inbound,
            pull_only: self.pull_only,
            export_initialized: Mutex::new(false),
            export_ready: Mutex::new(false),
        };
        self.validate_history_upload(&upload)?;
        Ok(upload)
    }

    #[cfg(test)]
    fn retain_history_upload(&self, upload: HistoryUpload) -> Result<(), LogError> {
        self.retain_history_upload_for(upload, None)
    }

    // Only a complete local projection can use this check, before activation
    // or after live validation on return. It carries no relay or receipt state.
    fn ready_history_source(
        &self,
        view: &ParticipantView,
    ) -> Result<Option<HistoryObservation>, LogError> {
        let Some(captured) = view.metadata_stamp.as_deref() else {
            return Ok(None);
        };
        let current = self.observe_history_at(
            &view.conversation,
            Some(&view.repository.history_binding),
            captured.baseline(),
        )?;
        Ok(current
            .filter(|source| source.stamp == captured.exact || source.unrelated_refresh.is_some()))
    }

    /// Return only an exact, ready local plan. Remote upload progress and proof
    /// remain in their mailbox owner; this cache never certifies delivery/custody.
    pub(in crate::node) fn retain_history_upload_for(
        &self,
        upload: HistoryUpload,
        resume: Option<[u8; 16]>,
    ) -> Result<(), LogError> {
        let Some(_work) = self.node.runtime_work.admit() else {
            return Ok(());
        };
        // Keep destruction of an unretained SQL owner inside this work permit.
        let mut upload = upload;
        if !upload.cache_eligible
            || self.denied
            || !self.pending_channels.is_empty()
            || !*upload
                .export_initialized
                .lock()
                .expect("upload export lock")
            || !*upload.export_ready.lock().expect("upload export lock")
            || !upload
                .view
                .preparation
                .lock()
                .expect("view preparation lock")
                .ready()
        {
            return Ok(());
        }
        self.validate_history_upload(&upload)?;
        if resume.is_none() {
            let Some(current) = self.ready_history_source(&upload.view)? else {
                return Ok(());
            };
            if current.unrelated_refresh.is_some() {
                upload.view.replace_stamp(current.into());
                activity(Activity::HistoryDirectoryRefresh);
            }
        } else if upload.view.metadata_stamp.is_none()
            || self
                .history_stamp_at(
                    &upload.view.conversation,
                    Some(&upload.view.repository.history_binding),
                )?
                .is_none()
        {
            // An interrupted selection keeps its original stamp and cursor.
            return Ok(());
        }
        let purpose = resume.map_or(Purpose::History, Purpose::HistoryResume);
        drop(self.cache_prepared_view(upload.view, PreparedReturn::Qualified(purpose))?);
        Ok(())
    }

    #[track_caller]
    pub(in crate::node) fn validate_history_upload(
        &self,
        upload: &HistoryUpload,
    ) -> Result<(), LogError> {
        if upload.peer != self.peer
            || upload.denied != self.denied
            || upload.inbound != self.inbound
            || upload.pull_only != self.pull_only
        {
            return Err(LogError::StaleCursor);
        }
        let generation = upload.history_generation();
        self.validate_participant_view(&upload.view, generation, None)?;
        // Never hold preparation across log or database acquisition. A concurrent
        // replacement cannot inherit a check against the old order.
        if upload.history_generation() != generation {
            return Err(LogError::StaleCursor);
        }
        Ok(())
    }

    // Call only between the entry and exit checks for the same synchronous turn.
    fn advance_preparation(
        &self,
        view: &ParticipantView,
        budget: PreparationBudget,
    ) -> Result<PreparationStep, LogError> {
        let (step, _phase) = {
            let mut preparation = view.preparation.lock().expect("view preparation lock");
            let step = preparation.step(self, view, budget);
            (step, preparation.progress_phase())
        };
        #[cfg(test)]
        if let Err(error) = &step {
            self.node.trace_account_client(&self.peer, || {
                format!("history_preparation_failed phase={_phase} error={error}")
            });
        }
        step
    }

    // Every caller validates this view in the same synchronous turn.
    // Keep the post-step observation and live policy check here.
    fn prepare_validated_view_step(
        &self,
        view: &ParticipantView,
        budget: PreparationBudget,
    ) -> Result<PreparationStep, LogError> {
        // Keep the observation that was actually validated. Recapturing here
        // could absorb an authority change between validation and preparation.
        let before = view.observed.lock().expect("view observation lock").clone();
        let step = self.advance_preparation(view, budget)?;
        let after = self.network_observation(&view.conversation)?;
        if !before.permits_preparation_progress(&after)
            || !self.policy_unchanged(&view.conversation, &view.policy)
        {
            return Err(LogError::StaleCursor);
        }
        *view.observed.lock().expect("view observation lock") = after;
        Ok(step)
    }

    pub(in crate::node) fn prepare_history_upload_step(
        &self,
        upload: &HistoryUpload,
        budget: PreparationBudget,
    ) -> Result<PreparationStep, LogError> {
        budget.validate()?;
        self.validate_history_upload(upload)?;
        let view = &upload.view;
        let ready = view
            .preparation
            .lock()
            .expect("view preparation lock")
            .ready();
        let export_initialized = *upload
            .export_initialized
            .lock()
            .expect("upload export lock");
        let mut step = if !ready {
            // With a known control revision the final view check below already
            // compares the same live authority and verifies the logical order.
            // Cold preparation can establish the first revision. Check that
            // transition against the original source before accepting readiness.
            let warm = view
                .observed
                .lock()
                .expect("view observation lock")
                .controls
                .is_some();
            let mut step = if warm {
                self.advance_preparation(view, budget)?
            } else {
                self.prepare_validated_view_step(view, budget)?
            };
            // The outgoing parent closure is a separate bounded phase. Never
            // hand off partially computed sibling/share-off flags.
            step.ready = false;
            step
        } else if !export_initialized {
            let preparation = view.preparation.lock().expect("view preparation lock");
            let mut step = self
                .node
                .log
                .lock()
                .expect("log lock")
                .repository()?
                .reset_selected_export_step(preparation.selection()?, &view.repository, budget)?;
            if step.ready {
                *upload
                    .export_initialized
                    .lock()
                    .expect("upload export lock") = true;
            }
            step.ready = false;
            step
        } else {
            let preparation = view.preparation.lock().expect("view preparation lock");
            self.node
                .log
                .lock()
                .expect("log lock")
                .repository()?
                .selected_export_step(
                    preparation.selection()?,
                    &view.repository,
                    view.sibling_closure,
                    !self.inbound && !preparation.replica_shared,
                    budget,
                )?
        };
        self.validate_history_upload(upload)?;
        if step.ready {
            *upload.export_ready.lock().expect("upload export lock") = true;
        }
        // Reading an already ready entry spends no extra rows.
        step.ready |= *upload.export_ready.lock().expect("upload export lock");
        Ok(step)
    }

    pub(in crate::node) fn resume_history_upload(
        &self,
        upload: &mut HistoryUpload,
    ) -> Result<bool, LogError> {
        if upload.peer != self.peer
            || upload.denied != self.denied
            || upload.inbound != self.inbound
            || upload.pull_only != self.pull_only
            || !*upload.export_ready.lock().expect("upload export lock")
        {
            return Ok(false);
        }
        match self.validate_history_upload(upload) {
            Ok(()) => {}
            Err(LogError::StaleCursor | LogError::ConversationRetiring) => return Ok(false),
            Err(error) => return Err(error),
        }
        let changed = {
            let log = self.node.log.lock().expect("log lock");
            log.repository()?
                .changed_history_view(&upload.view.repository)?
        };
        let Some((repository, generation)) = changed else {
            return Ok(true);
        };
        {
            let mut preparation = upload
                .view
                .preparation
                .lock()
                .expect("view preparation lock");
            match preparation.restore_history_owner(self, &upload.view) {
                Ok(()) => {}
                // An incoming ancestor can replace the logical-order job.
                // Requalify a new cutoff instead of reviving an obsolete job.
                Err(LogError::StaleCursor) => return Ok(false),
                Err(error) => return Err(error),
            }
            if !preparation.resume_history(generation) {
                return Ok(false);
            }
        }
        upload.view.repository = repository;
        *upload.export_ready.lock().expect("upload export lock") = false;
        self.validate_history_upload(upload)?;
        upload
            .view
            .preparation
            .lock()
            .expect("view preparation lock")
            .save_history_progress(self, &upload.view)?;
        Ok(true)
    }

    #[cfg(test)]
    pub(in crate::node) fn history_upload_page(
        &self,
        upload: &HistoryUpload,
        after_rank: i64,
        budget: ExportPageBudget,
    ) -> Result<HistoryUploadPage, LogError> {
        budget.validate()?;
        self.validate_history_upload(upload)?;
        if !*upload.export_ready.lock().expect("upload export lock") {
            return Err(LogError::StaleCursor);
        }
        let (events, next_rank, complete) = {
            let preparation = upload
                .view
                .preparation
                .lock()
                .expect("view preparation lock");
            if !preparation.ready() {
                return Err(LogError::StaleCursor);
            }
            self.node
                .log
                .lock()
                .expect("log lock")
                .repository()?
                .selected_upload_rank_page(
                    preparation.selection()?,
                    &upload.view.repository,
                    after_rank,
                    &[],
                    preparation
                        .history_generation()
                        .map_or(0, |generation| generation.count),
                    budget,
                )?
        };
        self.validate_history_upload(upload)?;
        Ok(HistoryUploadPage {
            events,
            next_rank,
            complete,
        })
    }

    #[track_caller]
    pub(in crate::node) fn history_sync_stamp(
        &self,
        conversation: &ConversationId,
    ) -> Result<Option<HistorySyncStamp>, LogError> {
        self.history_stamp_at(conversation, None)
    }

    #[track_caller]
    fn history_stamp_at(
        &self,
        conversation: &ConversationId,
        expected: Option<&HistorySyncBinding>,
    ) -> Result<Option<HistorySyncStamp>, LogError> {
        Ok(self
            .observe_history_at(conversation, expected, None)?
            .map(|o| o.stamp))
    }

    #[track_caller]
    pub(in crate::node) fn publication_observation(
        &self,
        conversation: &ConversationId,
        previous: Option<(&HistorySyncStamp, HistoryDirectory, &PublicIdentity)>,
    ) -> Result<Option<HistoryObservation>, LogError> {
        self.observe_history_at(
            conversation,
            None,
            previous.map(|(stamp, directory, relay)| HistoryBaseline {
                stamp,
                directory,
                relay: Some(relay),
            }),
        )
    }

    #[track_caller]
    fn observe_history_at(
        &self,
        conversation: &ConversationId,
        expected: Option<&HistorySyncBinding>,
        previous: Option<HistoryBaseline<'_>>,
    ) -> Result<Option<HistoryObservation>, LogError> {
        use sha2::{Digest, Sha256};
        #[cfg(test)]
        HISTORY_STAMPS.set(HISTORY_STAMPS.get() + 1);
        let policy = self.network_policy(conversation)?;
        let (mut observation, Some(binding)) =
            self.observe_network_state(conversation, AuthorityRead::History(conversation), None)?
        else {
            // A cold control index cannot certify unchanged history.
            return Ok(None);
        };
        // Ordinary appends in another conversation do not affect this source.
        // Global raw controls and unclassified destructive dependencies remain
        // exact fences; this scope's binding retains every physical rewrite.
        observation.source = 0;
        // Reacquire all owners independently. Only facts from the same
        // observation share a connection guard, never the two observations.
        let (mut after, Some(current_binding)) =
            self.observe_network_state(conversation, AuthorityRead::History(conversation), None)?
        else {
            return Ok(None);
        };
        after.source = 0;
        if observation != after
            || binding != current_binding
            || expected.is_some_and(|old| old != &binding)
            || !self.policy_unchanged(conversation, &policy)
        {
            return Ok(None);
        }
        let own = self.node.identity.public();
        let account = self.node.account_id();
        let fingerprint = |observation: &Observation| -> Result<HistorySyncStamp, LogError> {
            let bytes = bincode::serialize(&(
                &binding,
                &self.peer,
                &own,
                &account,
                &policy,
                observation,
                self.pull_only,
                self.inbound,
            ))
            .map_err(|error| LogError::Serialization(error.to_string()))?;
            // Counter meaning is part of a persisted completion certificate. An
            // unversioned old full-counter hash must never alias a later value of
            // the classified authority counter after a real destructive change.
            let mut hash = Sha256::new();
            // Older publication certificates could skip records above a single envelope.
            hash.update(b"MeshTalkHistorySyncAuthorityV3\0");
            hash.update(bytes);
            Ok(HistorySyncStamp {
                fingerprint: hash.finalize().into(),
            })
        };

        let stamp = fingerprint(&observation)?;
        let directory_revision = observation.proofs;
        let unrelated_refresh = if let Some(HistoryBaseline {
            stamp: old,
            directory,
            relay,
        }) = previous
            && old != &stamp
            && let Some(now) = directory_revision
            && directory.issued < now
            && directory.issued <= directory.checked
            && self
                .node
                .privacy
                .state
                .read()
                .expect("privacy lock")
                .as_ref()
                .is_some_and(|state| {
                    // The owner records at most 32 devices. A gap, a role change
                    // (even if reversed) or a refresh of either endpoint fails closed.
                    state.proofs.revision() == now
                        && state.proofs.selection_revision() <= directory.issued
                        && state.proofs.changes().since(directory.checked).is_some_and(
                            |mut changes| {
                                changes
                                    .all(|id| id != &self.peer && id != &own && Some(id) != relay)
                            },
                        )
                }) {
            // Prove equality of every other input using the original V3
            // encoding. Only the true current stamp can leave this method.
            observation.proofs = Some(directory.issued);
            (fingerprint(&observation)? == *old).then_some(HistoryDirectory {
                checked: now,
                ..directory
            })
        } else {
            None
        };
        Ok(Some(HistoryObservation {
            binding,
            stamp,
            directory_revision,
            unrelated_refresh,
        }))
    }

    fn replica_paused(&self, scopes: Option<&[ConversationId]>) -> bool {
        if self.node.group_file_sharing_status().paused {
            return true;
        }
        let Some(scopes) = scopes.filter(|s| !s.is_empty()) else {
            return false;
        };
        // Fail closed for unusually ambiguous files without an unbounded scan.
        if scopes.len() > 64 {
            return true;
        }
        let member = self.peer.user_id();
        let book = self.node.channels.lock().expect("channels lock");
        scopes
            .iter()
            .any(|group| book.state(group).is_some() && !book.replica_declared(*group, &member))
    }

    fn network_policy(&self, conversation: &ConversationId) -> Result<Policy, LogError> {
        let audience_scopes = self
            .node
            .network_assistance()
            .sharers_only
            .then(|| {
                self.node
                    .manifest_scopes(*conversation)
                    .take(65)
                    .map(|scope| scope.map(|s| s.parent))
                    .collect::<Result<Vec<_>, _>>()
            })
            .transpose()?;
        Ok(Policy {
            privacy_generation: self.node.privacy.generation.load(Ordering::SeqCst),
            pending: crate::eventlog::sync::fingerprint(self.pending_ids(conversation)),
            share_messages: self.node.network_assistance().shares_messages(),
            network_paused: self.replica_paused(audience_scopes.as_deref()),
            audience_scopes,
            sibling: self.node.certified_sibling(&self.peer),
            device_policy: self.node.device_sync_policy_snapshot().1,
        })
    }
    fn policy_unchanged(&self, conversation: &ConversationId, policy: &Policy) -> bool {
        self.node.privacy.generation.load(Ordering::SeqCst) == policy.privacy_generation
            && crate::eventlog::sync::fingerprint(self.pending_ids(conversation)) == policy.pending
            && self.node.device_sync_policy_snapshot().1 == policy.device_policy
            && self.node.certified_sibling(&self.peer) == policy.sibling
            && self.node.network_assistance().shares_messages() == policy.share_messages
            && self.node.network_assistance().sharers_only == policy.audience_scopes.is_some()
            && self.replica_paused(policy.audience_scopes.as_deref()) == policy.network_paused
    }
    fn capture_view(
        &self,
        conversation: &ConversationId,
        compaction_lease: super::super::node::ProfileCompactionLease,
        metadata_stamp: Option<Box<SelectionStamp>>,
        empty_cut: Option<(NetworkView, &mut OfferProbe)>,
    ) -> Result<ParticipantView, LogError> {
        let policy = self.network_policy(conversation)?;
        let (repository, observed) = if let Some((cut, offer)) = empty_cut {
            // The empty range already has a finite cut. Capture authority,
            // validate that cut and read the live offer under one guard.
            let (observed, _) = self.observe_network_state(
                conversation,
                AuthorityRead::View(&cut, None),
                Some(offer),
            )?;
            self.require_current_policy(conversation, &policy)?;
            (cut, observed)
        } else {
            let observed = self.network_observation(conversation)?;
            let view = NetworkSyncStore::open_view(
                self.node.log.lock().expect("log lock").repository()?,
                conversation,
            )?;
            (view, observed)
        };
        let pending = self.pending_ids(conversation);
        let sibling_closure = policy.sibling
            && *conversation
                == super::super::conversation::dm_conversation_id(
                    &self.node.identity.public(),
                    &self.peer,
                );
        let view = ParticipantView {
            conversation: *conversation,
            repository,
            preparation: Box::new(Mutex::new(super::principal::Preparation::default())),
            policy,
            observed: Mutex::new(observed),
            pending,
            export_have: Mutex::new(None),
            range_export_phase: Mutex::new(0),
            recent_ready: std::sync::atomic::AtomicBool::new(false),
            range_checkpoint: Mutex::new(None),
            range_receiver: Mutex::new(Default::default()),
            range: Mutex::new(Default::default()),
            sibling_closure,
            metadata_stamp,
            compaction_lease: Some(compaction_lease),
        };
        #[cfg(test)]
        self.node
            .trace_account_client(&self.peer, || "network_view_captured".into());
        Ok(view)
    }

    fn validate_file_view(&self, view: &ParticipantView) -> Result<bool, LogError> {
        let mut offer = OfferProbe {
            file: view.conversation,
            present: false,
        };
        self.validate_participant_view(view, None, Some(&mut offer))?;
        Ok(self.offer_present(offer))
    }

    fn offer_present(&self, offer: OfferProbe) -> bool {
        #[cfg(test)]
        if self
            .node
            .withheld_file_scopes
            .lock()
            .unwrap()
            .contains(&offer.file)
        {
            return false;
        }
        offer.present
    }

    fn require_current_policy(
        &self,
        conversation: &ConversationId,
        policy: &Policy,
    ) -> Result<(), LogError> {
        if !self.policy_unchanged(conversation, policy) {
            self.node
                .observe_mailbox_work(query_reason::VIEW_REJECT_POLICY, None);
            #[cfg(test)]
            self.node
                .trace_account_client(&self.peer, || "history_view_failed stage=policy".into());
            return Err(LogError::StaleCursor);
        }
        Ok(())
    }

    #[track_caller]
    fn validate_participant_view(
        &self,
        view: &ParticipantView,
        generation: Option<OrderGeneration>,
        offer: Option<&mut OfferProbe>,
    ) -> Result<(), LogError> {
        #[cfg(test)]
        VIEW_CHECKS.set(VIEW_CHECKS.get() + 1);
        let (current, _) = self
            .observe_network_state(
                &view.conversation,
                AuthorityRead::View(&view.repository, generation),
                offer,
            )
            .inspect_err(|_error| {
                self.node
                    .observe_mailbox_work(query_reason::VIEW_REJECT_REPOSITORY, None);
                #[cfg(test)]
                self.node.trace_account_client(&self.peer, || {
                    format!("history_view_failed stage=repository error={_error}")
                });
            })?;
        // Recheck the live device and sharing policy after any wait for storage.
        // No connection or log guard is held while consulting runtime owners.
        self.require_current_policy(&view.conversation, &view.policy)?;
        let ready = view
            .preparation
            .lock()
            .expect("view preparation lock")
            .ready();
        let mut observed = view.observed.lock().expect("view observation lock");
        let unchanged = if ready {
            // Ordinary appends preserve the finite cutoff. Raw control changes,
            // including rejected controls, and all mutable policy owners do not.
            let mut expected = observed.clone();
            expected.source = current.source;
            expected == current
        } else {
            observed.permits_preparation_progress(&current)
        };
        if !unchanged {
            let changed = (
                observed.destructive_policy != current.destructive_policy,
                observed.roster != current.roster,
                observed.proofs != current.proofs,
                observed.file_scopes != current.file_scopes,
                observed.controls != current.controls,
                observed.delivery_controls != current.delivery_controls,
                observed.established != current.established,
            );
            drop(observed);
            for (different, reason) in [
                (changed.0, query_reason::VIEW_CHANGED_DESTRUCTIVE),
                (changed.1, query_reason::VIEW_CHANGED_ROSTER),
                (changed.2, query_reason::VIEW_CHANGED_PROOFS),
                (changed.3, query_reason::VIEW_CHANGED_FILES),
                (changed.4, query_reason::VIEW_CHANGED_CONTROLS),
                (changed.5, query_reason::VIEW_CHANGED_RECEIPTS),
                (changed.6, query_reason::VIEW_CHANGED_MEMBERS),
            ] {
                if different {
                    self.node.observe_mailbox_work(reason, None);
                }
            }
            #[cfg(test)]
            self.node.trace_account_client(&self.peer, || {
                let preparation = view.preparation.lock().expect("preparation");
                format!("history_view_failed stage=observation ready={ready} scope={} changed(destructive,roster,proofs,files,controls,receipts,established)={changed:?} phase={} generation={:?}", hex::encode(view.conversation.as_bytes()), preparation.progress_phase(), preparation.history_generation().map(|value| (value.source_revision, value.count)))
            });
            return Err(LogError::StaleCursor);
        }
        *observed = current;
        Ok(())
    }

    fn network_observation(&self, conversation: &ConversationId) -> Result<Observation, LogError> {
        self.observe_network_state(conversation, AuthorityRead::Current, None)
            .map(|(observation, _)| observation)
    }

    #[track_caller]
    fn observe_network_state(
        &self,
        conversation: &ConversationId,
        read: AuthorityRead<'_>,
        offer: Option<&mut OfferProbe>,
    ) -> Result<(Observation, Option<HistorySyncBinding>), LogError> {
        #[cfg(test)]
        AUTHORITY_OBSERVATIONS.set(AUTHORITY_OBSERVATIONS.get() + 1);
        let established = self
            .node
            .channels
            .lock()
            .expect("channels lock")
            .state(conversation)
            .map(|state| state.established_membership_digest());
        // Capture the published handle and release files before log -> database.
        // No file lock is acquired inside the shared revision read.
        let book = self.node.files.lock().expect("files lock").clone();
        let projection = self.node.privacy.projection_revision.load(Ordering::SeqCst);
        // Keep the full directory revision in the persisted V3 stamp. Only
        // in-process views can reuse work across unrelated route refreshes.
        let history_stamp = matches!(read, AuthorityRead::History(_));
        let ((source, destructive_policy, controls), scopes, binding) = self
            .node
            .log
            .lock()
            .expect("log lock")
            .repository()?
            .network_authority_revisions_with(read, |database, c, committed| {
                self.node
                    .manifest_scopes
                    .revisions_with_offers_on(&book, database, c, committed, offer)
            })?;
        let roster = self
            .node
            .roster
            .lock()
            .expect("roster lock")
            .historical_announcement_digest(&self.peer)?;
        let proofs = self
            .node
            .privacy
            .state
            .read()
            .expect("privacy lock")
            .as_ref()
            .map(|s| {
                if history_stamp {
                    s.proofs.revision()
                } else {
                    s.proofs.selection_revision()
                }
            });
        let delivery_controls = {
            let controls = self
                .node
                .delivery_control_ids
                .lock()
                .expect("control ids lock");
            if history_stamp {
                // The full revision is part of the persistent V3 certificate.
                controls.revision()
            } else {
                controls.view_revision(conversation)
            }
        };
        let file_scopes = (projection, scopes);
        let controls = controls.map(|mut revisions| {
            for kind in [
                EventKind::Message,
                EventKind::Edit,
                EventKind::Delete,
                EventKind::React,
                EventKind::ReadMarker,
                EventKind::FileManifest,
                EventKind::Profile,
            ] {
                revisions[kind as usize] = -1;
            }
            revisions
        });
        Ok((
            Observation {
                source,
                destructive_policy,
                roster,
                proofs,
                delivery_controls,
                file_scopes,
                controls,
                established,
            },
            binding,
        ))
    }

    fn projection_principal(&self, conversation: ConversationId) -> PullComparisonScope {
        PullComparisonScope {
            peer: self.peer.clone(),
            own: self.node.identity.public(),
            own_account: self.node.account_id(),
            conversation,
        }
    }

    fn paged_projection_scope(&self, conversation: ConversationId) -> PagedProjectionScope {
        PagedProjectionScope {
            principal: self.projection_principal(conversation),
            inbound: self.inbound,
            pull_only: self.pull_only,
        }
    }

    fn pull_comparison_scope(
        &self,
        conversation: &ConversationId,
    ) -> Result<Option<(PullComparisonScope, HistorySyncStamp)>, LogError> {
        // Gate before any expensive observation or remote inventory hashing.
        if !self.pull_only
            || self.inbound
            || self.denied
            || !self.use_node_preparation
            || self.node.runtime_work.is_closed()
            || self
                .pending_channels
                .get(conversation)
                .is_some_and(|pending| !pending.events.is_empty())
        {
            return Ok(None);
        }
        let Some(stamp) = self.history_sync_stamp(conversation)? else {
            return Ok(None);
        };
        Ok(Some((self.projection_principal(*conversation), stamp)))
    }

    fn pending_ids(&self, conversation: &ConversationId) -> Vec<EventId> {
        let mut ids: Vec<_> = self
            .pending_channels
            .get(conversation)
            .into_iter()
            .flat_map(|pending| pending.events.iter().map(|event| event.id))
            .collect();
        ids.sort_unstable();
        ids.dedup();
        ids
    }
}
#[cfg(test)]
thread_local! {
    static HISTORY_STAMPS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static AUTHORITY_OBSERVATIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static VIEW_CHECKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
impl GuardedSyncStore<'_> {
    pub(in crate::node) fn qualification_counts(&self) -> (usize, usize) {
        (HISTORY_STAMPS.get(), VIEW_CHECKS.get())
    }
}

impl NetworkSyncStore for GuardedSyncStore<'_> {
    fn export_meter(
        &self,
        view: &Self::View,
        events: &[Event],
    ) -> mesh_talk_protocol::legacy_round::ExportMeter {
        if view.policy.sibling || events.is_empty() {
            return Default::default();
        }
        let own = self.node.identity.public().ed25519_pub;
        let bytes = events
            .iter()
            .filter(|e| {
                e.author.ed25519_pub() != &own && e.author.ed25519_pub() != &self.peer.ed25519_pub
            })
            .map(|e| e.ciphertext.len() as u64)
            .sum();
        if bytes == 0 {
            return Default::default();
        }
        let activity = &self.node.assistance_activity;
        let counter = if self
            .node
            .channels
            .lock()
            .expect("channels lock")
            .state(&view.conversation)
            .is_some()
        {
            &activity.history
        } else if self
            .node
            .manifest_scopes(view.conversation)
            .take(64)
            .flatten()
            .any(|scope| {
                self.node
                    .channels
                    .lock()
                    .expect("channels lock")
                    .state(&scope.parent)
                    .is_some()
            })
        {
            &activity.files
        } else {
            return Default::default();
        };
        mesh_talk_protocol::legacy_round::ExportMeter::new(counter.clone(), bytes)
    }
    fn bind_session_peer(&mut self, peer: &PublicIdentity) {
        self.use_node_preparation = peer == &self.peer && !self.node.runtime_work.is_closed();
        if self.use_node_preparation {
            drop(self.custody_view.take());
        }
    }
    type View = ParticipantView;
    type HaveCursor = ParticipantHaveCursor;
    type ExportCursor = ParticipantExportCursor;
    fn quiet_comparison(
        &self,
        conversation: &ConversationId,
    ) -> Result<Option<crate::eventlog::sync::network::QuietComparison>, LogError> {
        let Some((scope, stamp)) = self.pull_comparison_scope(conversation)? else {
            return Ok(None);
        };
        let hint = self
            .node
            .channel_projection_cache
            .lock()
            .expect("projection cache")
            .pull_comparison(&scope, &stamp);
        // Recheck after the cache owner has been released.
        if self.pull_comparison_scope(conversation)?.as_ref() != Some(&(scope, stamp)) {
            return Ok(None);
        }
        Ok(hint)
    }
    fn validate_quiet_comparison(
        &self,
        conversation: &ConversationId,
        hint: crate::eventlog::sync::network::QuietComparison,
    ) -> Result<bool, LogError> {
        Ok(self.quiet_comparison(conversation)? == Some(hint))
    }
    fn quiet_comparison_token(&self, view: &Self::View) -> Result<Option<[u8; 32]>, LogError> {
        if !view.pending.is_empty() {
            return Ok(None);
        }
        let ready_ordinary = {
            let p = view.preparation.lock().expect("view preparation");
            p.ready() && p.metadata.fingerprint.is_some()
        };
        if !ready_ordinary {
            return Ok(None);
        }
        let Some((_, stamp)) = self.pull_comparison_scope(&view.conversation)? else {
            return Ok(None);
        };
        if view.exact_stamp() != Some(&stamp) {
            return Ok(None);
        }
        self.validate_view(view)?;
        if self.history_sync_stamp(&view.conversation)?.as_ref() != Some(&stamp) {
            return Ok(None);
        }
        Ok(Some(stamp.fingerprint))
    }
    fn retain_quiet_comparison(
        &self,
        view: &Self::View,
        hint: crate::eventlog::sync::network::QuietComparison,
    ) -> Result<(), LogError> {
        if self.quiet_comparison_token(view)? != Some(hint.local_token) {
            return Ok(());
        }
        let Some((scope, stamp)) = self.pull_comparison_scope(&view.conversation)? else {
            return Ok(());
        };
        if stamp.fingerprint != hint.local_token {
            return Ok(());
        }
        self.node
            .channel_projection_cache
            .lock()
            .expect("projection cache")
            .insert_pull_comparison(scope, stamp, hint);
        Ok(())
    }
    fn probe_metadata(
        &self,
        conversation: &ConversationId,
    ) -> Result<Option<SyncMetadata>, LogError> {
        // Copy only an immutable candidate. No cache wait separates the
        // two independent source observations from the returned answer.
        let scope = self.paged_projection_scope(*conversation);
        let candidate = self
            .node
            .channel_projection_cache
            .lock()
            .expect("projection cache lock not poisoned")
            .paged_candidate(&scope);
        // A miss cannot answer the probe. The prepared-view fallback owns
        // its own admission, including repository errors and retirement.
        let Some((stored, value)) = candidate else {
            self.node
                .observe_mailbox_work(query_reason::QUERY_META_MISS, None);
            return Ok(None);
        };
        let Some(current) = self.observe_history_at(conversation, None, stored.baseline())? else {
            self.node
                .observe_mailbox_work(query_reason::QUERY_STAMP_UNKNOWN, None);
            return Ok(None);
        };
        let refreshed = current.unrelated_refresh.is_some();
        let metadata = (stored.exact == current.stamp || refreshed).then_some(value);
        if refreshed {
            activity(Activity::MetaDirectoryRefresh);
            // Preserve FIFO order. Losing a race here costs a future miss only.
            if let Ok(mut cache) = self.node.channel_projection_cache.try_lock() {
                cache.refresh_paged(&scope, &stored, current.into());
            }
        }
        self.node.observe_mailbox_work(
            if metadata.is_some() {
                query_reason::QUERY_META_HIT
            } else {
                query_reason::QUERY_META_MISS
            },
            None,
        );
        Ok(metadata)
    }
    fn open_view(&self, conversation: &ConversationId) -> Result<Self::View, LogError> {
        self.node
            .observe_mailbox_work(query_reason::QUERY_VIEW_NEW, None);
        // Serialize capture with physical Profile reclamation without retaining
        // a mutex/SQL guard across preparation yields or network I/O.
        let compaction_lease = self.node.acquire_profile_compaction_lease()?;
        // Capture BEFORE the finite repository cutoff. A later append must
        // never label this older view with its newer exact history stamp.
        let metadata_stamp = self
            .observe_history_at(conversation, None, None)?
            .map(|observed| Box::new(SelectionStamp::from(observed)));
        self.capture_view(conversation, compaction_lease, metadata_stamp, None)
    }
    fn reusable_view(&self, view: &Self::View) -> Result<bool, LogError> {
        if !view
            .preparation
            .lock()
            .expect("view preparation lock")
            .ready()
        {
            return Ok(false);
        }
        let Some(stamp) = view.exact_stamp() else {
            return Ok(false);
        };
        if self.history_sync_stamp(&view.conversation)?.as_ref() != Some(stamp) {
            return Ok(false);
        }
        match self.validate_view(view) {
            Ok(()) => {}
            Err(LogError::StaleCursor) => return Ok(false),
            Err(error) => return Err(error),
        }
        // Validation observes live authority independently. Recheck the exact
        // source afterward instead of absorbing an append during validation.
        Ok(self.history_sync_stamp(&view.conversation)?.as_ref() == Some(stamp))
    }
    fn take_custody_view(
        &mut self,
        conversation: &ConversationId,
    ) -> Result<Option<Self::View>, LogError> {
        self.checkout_custody_view(conversation, CustodyCheckout::AllowContinuation)
    }
    fn take_ready_custody_view(
        &mut self,
        conversation: &ConversationId,
    ) -> Result<Option<Self::View>, LogError> {
        self.checkout_custody_view(conversation, CustodyCheckout::RequireReady)
    }
    fn take_ready_file_export(
        &mut self,
        conversation: &ConversationId,
    ) -> Result<Option<(Self::View, bool)>, LogError> {
        // RequireReady ends with an exact stamp after live validation.
        // Only this synchronous checkout can use it for export qualification.
        let Some(view) = self.take_ready_custody_view(conversation)? else {
            return Ok(None);
        };
        let ready = self.bind_ready_export(&view, &HashSet::new())?;
        Ok(Some((view, ready)))
    }
    fn retain_file_export(&mut self, mut view: Self::View) -> Result<Option<Self::View>, LogError> {
        if !self.use_node_preparation || view.continues_range() {
            return self.retain_custody_view(view);
        }
        if self.node.runtime_work.is_closed() {
            return Ok(Some(view));
        }
        // Validate after the send, but keep only the original selection and
        // its original cutoff. Independent checkout re-reads the exact stamp
        // after activation and again after checking live authority.
        self.validate_view(&view)?;
        if view.metadata_stamp.is_none() {
            return Ok(Some(view));
        }
        self.cache_prepared_view(view, PreparedReturn::FileCandidate)
    }
    fn range_reverse_required(&self) -> bool {
        !self.pull_only
    }
    fn take_legacy_view(
        &mut self,
        conversation: &ConversationId,
    ) -> Result<Option<Self::View>, LogError> {
        if self.use_node_preparation {
            match self.take_node_prepared_selection(conversation, Purpose::LegacyPreparation) {
                Ok(Some(CheckedOutSelection { retained, .. })) => {
                    match self.validate_view(&retained.view) {
                        Ok(()) => {
                            let current = self.history_sync_stamp(conversation)?;
                            if current.is_some() && current.as_ref() == retained.view.exact_stamp()
                            {
                                return Ok(Some(retained.view));
                            }
                        }
                        Err(LogError::StaleCursor) => {}
                        Err(error) => return Err(error),
                    }
                }
                Ok(None) | Err(LogError::StaleCursor) => {}
                Err(error) => return Err(error),
            }
        }
        self.take_custody_view(conversation)
    }
    fn retain_legacy_preparation(
        &mut self,
        view: Self::View,
    ) -> Result<Option<Self::View>, LogError> {
        let history_only = view
            .preparation
            .lock()
            .expect("view preparation lock")
            .history_only();
        if history_only {
            self.retain_range_view(view)
        } else {
            self.park_sync_preparation(view, Purpose::LegacyPreparation)
        }
    }
    fn retain_range_view(&mut self, view: Self::View) -> Result<Option<Self::View>, LogError> {
        self.park_sync_preparation(view, Purpose::Ordinary)
    }
    fn finish_forward_range(&mut self, mut view: Self::View) -> Result<bool, LogError> {
        self.validate_view(&view)?;
        let ordered = view
            .range_checkpoint
            .get_mut()
            .expect("owned checkpoint")
            .as_ref()
            .is_some_and(|checkpoint| checkpoint.ordered_cursor().is_some());
        drop(self.park_validated_sync_preparation(view, Purpose::Ordinary));
        Ok(ordered)
    }
    fn retain_custody_view(
        &mut self,
        mut view: Self::View,
    ) -> Result<Option<Self::View>, LogError> {
        let result = (|| {
            // Evict before admitting another selection. The existing SQL owner
            // bounds both live selections and incremental retirement work.
            drop(self.custody_view.take());
            if self.node.runtime_work.is_closed() {
                return Ok(Some(view));
            }
            let ready = view
                .preparation
                .lock()
                .expect("view preparation lock")
                .ready();
            if !ready {
                return Ok(Some(view));
            }
            self.validate_view(&view)?;
            if let Some(stamp) = view.exact_stamp()
                && self.history_sync_stamp(&view.conversation)?.as_ref() == Some(stamp)
            {
                if self.use_node_preparation {
                    return self
                        .cache_prepared_view(view, PreparedReturn::Qualified(Purpose::Ordinary));
                }
                let compaction_lease = view.compaction_lease.take();
                self.custody_view = Some(RetainedSelection {
                    purpose: Purpose::Ordinary,
                    denied: self.denied,
                    inbound: self.inbound,
                    pull_only: self.pull_only,
                    view,
                });
                drop(compaction_lease);
                self.node
                    .observe_mailbox_work(query_reason::QUERY_VIEW_RETAINED, None);
                Ok(None)
            } else {
                Ok(Some(view))
            }
        })();
        #[cfg(test)]
        if let Err(error) = &result {
            self.node.trace_account_client(&self.peer, || {
                format!("history_custody_failed stage=retain error={error}")
            });
        }
        result
    }
    fn prepare_view_step(
        &self,
        view: &Self::View,
        budget: PreparationBudget,
    ) -> Result<PreparationStep, LogError> {
        self.validate_view(view)?;
        self.prepare_validated_view_step(view, budget)
    }
    fn validate_view(&self, view: &Self::View) -> Result<(), LogError> {
        self.validate_participant_view(view, None, None)
    }
    fn supports_file_chunk_scope(&self, file: &ConversationId) -> Result<bool, LogError> {
        self.node
            .file_scope_book(*file)
            .map_or(Ok(false), |book| book.has_chunk_offer(*file))
    }

    fn file_availability(
        &self,
        file: &ConversationId,
        author: crate::eventlog::Author,
        start: u32,
        count: u32,
    ) -> Result<FileAvailability<Self::View>, LogError> {
        let Some(book) = self.node.file_scope_book(*file) else {
            return Ok(FileAvailability::Unsupported);
        };
        // An active transfer should pay no extra query between windows.
        // Consume once, before storage. A stalled source then gets the
        // empty-window probe again, even on this connection.
        let transferring = self
            .recent_chunk_file
            .try_lock()
            .is_ok_and(|mut last| last.take() == Some(*file));
        if transferring || !self.use_node_preparation || self.denied {
            return Ok(if book.has_chunk_offer(*file)? {
                FileAvailability::Select
            } else {
                FileAvailability::Unsupported
            });
        }
        let lease = self.node.acquire_profile_compaction_lease()?;
        let window = self
            .node
            .log
            .lock()
            .expect("log lock")
            .repository()?
            .file_availability(file, author, start, count, |database, c, source| {
                book.has_chunk_offer_on(database, c, source, *file)
            })?;
        let cut = match window {
            FileAvailability::Unsupported => return Ok(FileAvailability::Unsupported),
            FileAvailability::Select => return Ok(FileAvailability::Select),
            FileAvailability::Empty(cut) => cut,
        };
        // A fresh negative result has no parked selection or reuse stamp.
        // Capture live policy after storage and check the actual offer again.
        let mut offer = OfferProbe {
            file: *file,
            present: false,
        };
        let view = self.capture_view(file, lease, None, Some((cut, &mut offer)))?;
        if !self.offer_present(offer) {
            return Ok(FileAvailability::Unsupported);
        }
        Ok(FileAvailability::Empty(view))
    }

    fn available_file_chunks(
        &self,
        view: &Self::View,
        author: crate::eventlog::Author,
        start: u32,
        count: u32,
    ) -> Result<Option<Vec<bool>>, LogError> {
        if !self.validate_file_view(view)? {
            return Ok(None);
        }
        if !(1..=32).contains(&count) || start.checked_add(count).is_none() {
            return Err(LogError::InvalidPageBudget);
        }
        let available = {
            let preparation = view.preparation.lock().expect("view preparation lock");
            let export = view.export_have.lock().expect("view export lock");
            if !preparation.ready() || export.is_none() {
                return Err(LogError::StaleCursor);
            }
            let log = self.node.log.lock().expect("log lock");
            let repository = log.repository()?;
            repository
                .selected_file_chunk_headers(
                    preparation.selection()?,
                    &view.repository,
                    author,
                    start,
                    count,
                )?
                .into_iter()
                .map(|header| header.is_some())
                .collect()
        };
        // This bitmap is provisional. The serving session validates the view
        // after releasing the store mutex, immediately before encoding it.
        Ok(Some(available))
    }

    fn export_file_chunk(
        &self,
        view: &Self::View,
        author: crate::eventlog::Author,
        index: u32,
        encoded_limit: usize,
    ) -> Result<Option<Event>, LogError> {
        if !self.validate_file_view(view)? {
            return Ok(None);
        }
        let event = {
            let preparation = view.preparation.lock().expect("view preparation lock");
            let export = view.export_have.lock().expect("view export lock");
            if !preparation.ready() || export.is_none() {
                return Err(LogError::StaleCursor);
            }
            let log = self.node.log.lock().expect("log lock");
            let repository = log.repository()?;
            let Some(header) = repository.selected_file_chunk_header(
                preparation.selection()?,
                &view.repository,
                author,
                index,
            )?
            else {
                return Ok(None);
            };
            if header.encoded_bytes > encoded_limit {
                return Ok(None);
            }
            repository.get_bounded(&header.id, 4 * 1024 * 1024)?
        };
        self.validate_view(view)?;
        if event.is_some()
            && self.use_node_preparation
            && let Ok(mut last) = self.recent_chunk_file.try_lock()
        {
            *last = Some(view.conversation);
        }
        Ok(event)
    }

    fn metadata(&self, view: &Self::View) -> Result<SyncMetadata, LogError> {
        self.validate_view(view)?;
        let preparation = view.preparation.lock().expect("view preparation lock");
        if !preparation.ready() {
            return Err(LogError::StaleCursor);
        }
        let metadata = preparation.metadata;
        #[cfg(test)]
        let diagnostic_cut = (
            preparation.history_only(),
            preparation
                .history_generation()
                .map(|generation| generation.count),
        );
        drop(preparation);
        #[cfg(test)]
        {
            let stamp_matches =
                self.history_sync_stamp(&view.conversation)?.as_ref() == view.exact_stamp();
            let live_count = self
                .node
                .log
                .lock()
                .expect("log lock")
                .repository()?
                .metadata(&view.conversation)?
                .map(|metadata| metadata.count);
            self.node.trace_account_client(&self.peer, || {
            format!(
                "peer_round_diag_metadata count={} inbound={} history_only={} prepared_count={:?} live_count={live_count:?} stamp_matches={stamp_matches}",
                metadata.count, self.inbound, diagnostic_cut.0, diagnostic_cut.1
            )
        });
        }
        if metadata.fingerprint.is_some()
            && let Some(stamp) = view.metadata_stamp.as_deref()
        {
            // Only skip a redundant insertion. Return the validated finite
            // view's own metadata, never the cache's answer. An eviction
            // after this check merely loses a chance to warm the cache.
            let already_cached = self
                .node
                .channel_projection_cache
                .lock()
                .expect("projection cache lock not poisoned")
                .get_paged(&stamp.exact)
                .is_some();
            if already_cached
                || self.history_sync_stamp(&view.conversation)?.as_ref() != Some(&stamp.exact)
            {
                return Ok(metadata);
            }
            let scope = self.paged_projection_scope(view.conversation);
            let evicted = self
                .node
                .channel_projection_cache
                .lock()
                .expect("projection cache lock not poisoned")
                .insert_paged(Some(scope), stamp.clone(), metadata);
            if evicted {
                self.node
                    .observe_mailbox_work(query_reason::QUERY_META_EVICTED, None);
            }
        }
        Ok(metadata)
    }
    fn have_page(
        &self,
        view: &Self::View,
        after: Option<&ParticipantHaveCursor>,
        budget: IdPageBudget,
    ) -> Result<SyncPage<EventId, ParticipantHaveCursor>, LogError> {
        budget.validate()?;
        self.validate_view(view)?;
        let page = self.validated_have_page(view, after, budget)?;
        self.validate_view(view)?;
        Ok(page)
    }
    fn reusable_export(
        &self,
        view: &Self::View,
        have: &HashSet<EventId>,
    ) -> Result<bool, LogError> {
        // A missing plan needs no history reads. Release the export lock
        // before observing the source or consulting the preparation.
        let has_plan = view.export_have.lock().expect("view export lock").is_some();
        if !has_plan
            || view.metadata_stamp.is_none()
            || self.history_sync_stamp(&view.conversation)?.as_ref() != view.exact_stamp()
            || !view
                .preparation
                .lock()
                .expect("view preparation lock")
                .ready()
        {
            self.validate_view(view)?;
            return Ok(false);
        }
        self.bind_ready_export(view, have)
    }
    fn export_preparation_needs_have(&self, view: &Self::View) -> Result<bool, LogError> {
        self.validate_view(view)?;
        let preparation = view.preparation.lock().expect("view preparation lock");
        if !preparation.ready() {
            return Err(LogError::StaleCursor);
        }
        preparation.selection()?;
        Ok(view.sibling_closure || (!self.inbound && !preparation.replica_shared))
    }
    fn reset_export_step(
        &self,
        view: &Self::View,
        budget: PreparationBudget,
    ) -> Result<PreparationStep, LogError> {
        self.validate_view(view)?;
        *view.export_have.lock().expect("view export lock") = None;
        let mut preparation = view.preparation.lock().expect("view preparation lock");
        preparation.cached_bytes = None;
        if !preparation.ready() {
            return Err(LogError::StaleCursor);
        }
        self.node
            .log
            .lock()
            .expect("log lock")
            .repository()?
            .reset_selected_export_step(preparation.selection()?, &view.repository, budget)
    }
    fn stage_export_have(&self, view: &Self::View, ids: &[EventId]) -> Result<(), LogError> {
        self.validate_view(view)?;
        let mut preparation = view.preparation.lock().expect("view preparation lock");
        preparation.cached_bytes = None;
        self.node
            .log
            .lock()
            .expect("log lock")
            .repository()?
            .stage_selected_have(preparation.selection()?, &view.repository, ids)
    }
    fn prepare_export_step(
        &self,
        view: &Self::View,
        have: &HashSet<EventId>,
        budget: PreparationBudget,
    ) -> Result<PreparationStep, LogError> {
        self.validate_view(view)?;
        let step = {
            let mut preparation = view.preparation.lock().expect("view preparation lock");
            let step = self
                .node
                .log
                .lock()
                .expect("log lock")
                .repository()?
                .selected_export_step(
                    preparation.selection()?,
                    &view.repository,
                    view.sibling_closure,
                    !self.inbound && !preparation.replica_shared,
                    budget,
                )?;
            if step.rows != 0 || step.edges != 0 || step.bytes != 0 {
                preparation.cached_bytes = None;
            }
            step
        };
        self.validate_view(view)?;
        if step.ready {
            *view.export_have.lock().expect("view export lock") = Some(
                crate::eventlog::sync::fingerprint(have.iter().copied().collect()),
            );
        }
        Ok(step)
    }
    fn ordered_repair_page(
        &self,
        view: &Self::View,
        after: i64,
        anchors: &[EventId],
        budget: ExportPageBudget,
    ) -> Result<Option<(Vec<Event>, i64, bool)>, LogError> {
        // requested_prepare validates even a fully prepared selection.
        let (supported, work) = self.requested_prepare(view, PreparationBudget::default())?;
        if !supported || !work.ready {
            return Ok(None);
        }
        let result = {
            let prep = view.preparation.lock().expect("view preparation lock");
            self.node
                .log
                .lock()
                .expect("log lock")
                .repository()?
                .selected_upload_rank_page(
                    prep.selection()?,
                    &view.repository,
                    after,
                    anchors,
                    prep.history_generation()
                        .map_or(0, |generation| generation.count),
                    budget,
                )?
        };
        self.validate_view(view)?;
        Ok(Some(result))
    }
    fn requested_export(
        &self,
        view: &Self::View,
        targets: &[EventId],
        budget: ExportPageBudget,
        preparation: PreparationBudget,
    ) -> Result<crate::eventlog::sync::network::RequestedExport, LogError> {
        use crate::eventlog::sync::network::{RequestedExport, RequestedExportStatus as Status};
        budget.validate()?;
        if targets.len() > 200 || targets.iter().collect::<HashSet<_>>().len() != targets.len() {
            return Err(LogError::InvalidPageBudget);
        }
        let (supported, work) = self.requested_prepare(view, preparation)?;
        let mut result = RequestedExport {
            status: if !supported {
                Status::Unsupported
            } else if !work.ready {
                Status::Preparing
            } else {
                Status::More
            },
            events: vec![],
            unavailable: vec![],
            consumed: 0,
            work,
        };
        if !supported || !work.ready {
            return Ok(result);
        }
        let selected = view.preparation.lock().expect("view preparation lock");
        let log = self.node.log.lock().expect("log lock");
        let repo = log.repository()?;
        let mut remaining = budget.encoded_bytes.min(budget.allocated_bytes);
        for id in targets.iter().take(budget.examined).take(budget.events) {
            if remaining == 0 {
                break;
            }
            match repo.selected_upload_event(
                selected.selection()?,
                &view.repository,
                *id,
                i64::MAX as u64,
                remaining,
            ) {
                Ok(Some(event)) => {
                    remaining =
                        remaining.saturating_sub(crate::eventlog::sync::encoded_event_size(&event));
                    result.events.push(event);
                }
                Ok(None) => result.unavailable.push(*id),
                Err(LogError::PageBudgetTooSmall { .. }) => {
                    // Explicitly defer this target without acknowledging it as
                    // synchronized; unrelated fitting targets may still advance.
                    result.unavailable.push(*id);
                }
                Err(error) => return Err(error),
            }
            result.consumed += 1;
        }
        drop(log);
        drop(selected);
        self.validate_view(view)?;
        if result.consumed == targets.len() {
            result.status = Status::Complete;
        }
        Ok(result)
    }
    fn requested_inventory_page(
        &self,
        view: &Self::View,
        after: Option<i64>,
        budget: IdPageBudget,
    ) -> Result<Option<SyncPage<EventId, i64>>, LogError> {
        budget.validate()?;
        let (supported, work) = self.requested_prepare(view, PreparationBudget::default())?;
        if !supported {
            return Err(LogError::InvalidPageBudget);
        }
        if !work.ready {
            return Ok(None);
        }
        let page = self.validated_inventory_page(view, after, budget)?;
        self.validate_view(view)?;
        Ok(Some(page))
    }
    fn recent_page(
        &self,
        view: &Self::View,
        cursor: Option<&[u8]>,
        records: usize,
        bytes: usize,
    ) -> Result<crate::eventlog::sync::network::RecentPage, LogError> {
        self.recent_history_page(view, cursor, records, bytes)
    }
    fn range_prepare(
        &self,
        view: &Self::View,
    ) -> Result<crate::eventlog::sync::range::RangeProgress, LogError> {
        use crate::eventlog::sync::range::RangeProgress;
        let (supported, work) = self.requested_prepare(view, PreparationBudget::default())?;
        #[cfg(test)]
        self.node.trace_account_client(&self.peer, || format!(
            "range_prepare_progress inbound={} supported={supported} ready={} rows={} edges={} bytes={} phase={}",
            self.inbound, work.ready, work.rows, work.edges, work.bytes,
            view.preparation.lock().expect("preparation").progress_phase(),
        ));

        if !supported {
            return Ok(RangeProgress::Unsupported);
        }
        if !work.ready {
            return Ok(RangeProgress::More);
        }
        let mut range = view.range.lock().expect("range build");
        range.bind_sql(
            view.preparation
                .lock()
                .expect("preparation")
                .selection()?
                .range_index(0),
        )?;
        let pages = if work.rows != 0 || work.edges != 0 || work.bytes != 0 {
            3
        } else {
            4
        };
        let result = range.advance_with_page_limit(None, pages, |cursor, budget| {
            self.validated_inventory_page(view, cursor.copied(), budget)
        });
        drop(range);
        let result = match result {
            Err(error)
                if crate::eventlog::sync::range::is_index_capacity_error(&error)
                    && self.evict_idle_range_pressure() =>
            {
                RangeProgress::More
            }
            result => result?,
        };

        self.validate_view(view)?;
        Ok(result)
    }
    fn range_receiver_prepare(
        &self,
        view: &Self::View,
    ) -> Result<crate::eventlog::sync::range::RangeReceiverProgress, LogError> {
        use crate::eventlog::sync::range::{RangeProgress, RangeReceiverProgress};
        self.validate_view(view)?;
        if let Some(snapshot) = view
            .range_receiver
            .lock()
            .expect("receiver range build")
            .snapshot()
        {
            return Ok(RangeReceiverProgress::Ready(snapshot));
        }
        view.preparation
            .lock()
            .expect("preparation")
            .enable_history_upload();
        let mut charged = false;
        if !view
            .preparation
            .lock()
            .expect("view preparation lock")
            .ready()
        {
            // The receiver already validated before checking its snapshot.
            let step = self.prepare_validated_view_step(view, PreparationBudget::default())?;
            charged = step.rows != 0 || step.edges != 0 || step.bytes != 0;
            if !step.ready {
                return Ok(RangeReceiverProgress::More);
            }
        }
        let selected = self.metadata(view)?.count;
        // Outgoing IDs are unique members of this exact selection. With no
        // staged invitations, covering every selected row proves equality
        // with have_page. The converse cannot authorize an export.
        let source = if view.pending.is_empty() && selected != 0 {
            view.range.lock().expect("range build").snapshot()
        } else {
            None
        };
        let mut build = view.range_receiver.lock().expect("receiver range build");
        if let Some(source) = source {
            let selection = view
                .preparation
                .lock()
                .expect("preparation")
                .selection()?
                .runtime_id();
            if let Some(snapshot) = build.borrow_complete_source(source, selection, selected)? {
                drop(build);
                self.validate_view(view)?;
                return Ok(RangeReceiverProgress::Ready(snapshot));
            }
        }
        build.bind_sql(
            view.preparation
                .lock()
                .expect("preparation")
                .selection()?
                .range_index(1),
        )?;
        let progress =
            build.advance_with_page_limit(None, if charged { 3 } else { 4 }, |cursor, budget| {
                self.validated_have_page(view, cursor, budget)
            });
        if progress
            .as_ref()
            .is_err_and(crate::eventlog::sync::range::is_index_capacity_error)
        {
            drop(build);
            if self.evict_idle_range_pressure() {
                self.validate_view(view)?;
                return Ok(RangeReceiverProgress::More);
            }
            return Err(progress.err().expect("capacity error"));
        }
        let result = match progress? {
            RangeProgress::Ready { .. } => {
                RangeReceiverProgress::Ready(build.snapshot().ok_or(LogError::StaleCursor)?)
            }
            _ => RangeReceiverProgress::More,
        };
        drop(build);
        self.validate_view(view)?;
        Ok(result)
    }
    fn range_checkpoint(
        &self,
        view: &Self::View,
    ) -> Result<Option<crate::eventlog::sync::range::index::Checkpoint>, LogError> {
        self.validate_view(view)?;
        Ok(view
            .range_checkpoint
            .lock()
            .expect("range checkpoint")
            .clone())
    }
    fn retain_range_checkpoint(
        &self,
        view: &Self::View,
        checkpoint: crate::eventlog::sync::range::index::Checkpoint,
    ) -> Result<(), LogError> {
        self.validate_view(view)?;
        *view.range_checkpoint.lock().expect("range checkpoint") = Some(checkpoint);
        self.validate_view(view)
    }
    fn range_summary(&self, view: &Self::View, request: &[u8]) -> Result<Vec<u8>, LogError> {
        self.validate_view(view)?;
        let bytes = view
            .range
            .lock()
            .expect("range build")
            .answer(*view.conversation.as_bytes(), request)?;
        self.validate_view(view)?;
        Ok(bytes)
    }
    fn export_page(
        &self,
        view: &Self::View,
        have: &HashSet<EventId>,
        after: Option<&ParticipantExportCursor>,
        budget: ExportPageBudget,
    ) -> Result<ExportPage<ParticipantExportCursor>, LogError> {
        budget.validate()?;
        self.validate_view(view)?;
        // Have already has an exchange-owned cardinality/capacity budget. Keep
        // only its digest between pages; selected membership stays on disk.
        let fingerprint = crate::eventlog::sync::fingerprint(have.iter().copied().collect());
        if after.is_some_and(|cursor| cursor.have != fingerprint) {
            return Err(LogError::StaleCursor);
        }
        let preparation = view.preparation.lock().expect("view preparation lock");
        if !preparation.ready() {
            return Err(LogError::StaleCursor);
        }
        let prepared = view.export_have.lock().expect("view export lock");
        if *prepared != Some(fingerprint) {
            return Err(LogError::StaleCursor);
        }
        let page = self
            .node
            .log
            .lock()
            .expect("log lock")
            .repository()?
            .selected_export_page(
                preparation.selection()?,
                &view.repository,
                have,
                after.map(|a| &a.retained),
                budget,
            )?;
        drop(prepared);
        drop(preparation);
        self.validate_view(view)?;
        Ok(ExportPage {
            events: page.events,
            next: page.next.map(|retained| ParticipantExportCursor {
                retained,
                have: fingerprint,
            }),
            examined: page.examined,
            encoded_bytes: page.encoded_bytes,
            allocated_bytes: page.allocated_bytes,
        })
    }
    fn ingest(&mut self, event: Event) -> Result<AppendOutcome, LogError> {
        #[cfg(test)]
        let message =
            (event.kind == EventKind::Message).then_some((event.conversation_id, event.id));
        let result = SyncStore::ingest(self, event);
        #[cfg(test)]
        self.node.trace_account_client(&self.peer, || {
            let outcome = match &result {
                Ok(AppendOutcome::Appended) => "appended",
                Ok(_) => "retained",
                Err(LogError::AdmissionRejected(_)) => "admission_rejected",
                Err(LogError::StaleCursor) => "stale",
                Err(_) => "other_error",
            };
            format!(
                "peer_round_diag_ingest outcome={outcome} inbound={} denied={}",
                self.inbound, self.denied
            )
        });
        #[cfg(test)]
        if matches!(result, Ok(AppendOutcome::Appended))
            && let Some((channel, id)) = message
        {
            self.node.trace_account_client(&self.peer, || {
                format!(
                    "gossip_diag_ciphertext_applied channel={} event={}",
                    hex::encode(channel.as_bytes()),
                    id.to_hex()
                )
            });
        }
        result
    }

    fn durable_have(&self, conversation: &ConversationId, id: &EventId) -> Result<bool, LogError> {
        SyncStore::durable_have(self, conversation, id)
    }
    fn durable_have_in_view(
        &self,
        view: &Self::View,
        conversation: &ConversationId,
        id: &EventId,
    ) -> Result<bool, LogError> {
        let mut _stage = "scope";
        let result = (|| {
            if *conversation != view.conversation {
                return Err(LogError::StaleCursor);
            }
            _stage = "validate_before";
            self.validate_view(view)?;
            let retained = {
                let preparation = view.preparation.lock().expect("view preparation lock");
                _stage = "preparation";
                if !preparation.ready() {
                    return Err(LogError::StaleCursor);
                }
                let log = self.node.log.lock().expect("log lock");
                _stage = "selection";
                let selected = log
                    .repository()?
                    .selected_contains(preparation.selection()?, *id)?;
                if selected {
                    _stage = "sync";
                    log.sync()?;
                }
                selected
            };
            _stage = "completion";
            let stored = retained
                || (!self.denied
                    && self
                        .node
                        .historical_file_completion(*conversation, *id, &self.peer)?);
            _stage = "validate_after";
            self.validate_view(view)?;
            Ok(stored)
        })();
        #[cfg(test)]
        if let Err(error) = &result {
            self.node.trace_account_client(&self.peer, || {
                format!("history_custody_failed stage=read operation={_stage} error={error}")
            });
        }
        result
    }
    fn file_consent(
        &self,
        file: &ConversationId,
        manifest: &EventId,
    ) -> Result<FileConsentStatus, LogError> {
        SyncStore::file_consent(self, file, manifest)
    }
    fn signed_file_consent(
        &self,
        file: &ConversationId,
        manifest: &EventId,
    ) -> Result<Option<Event>, LogError> {
        SyncStore::signed_file_consent(self, file, manifest)
    }
    fn group_file_progress(
        &self,
        file: &ConversationId,
        manifest: &EventId,
    ) -> Result<Option<super::super::FileProgress>, LogError> {
        self.node
            .direct_group_file_progress(*file, *manifest, &self.peer)
    }
    fn file_message_identity(
        &self,
        file: &ConversationId,
        manifest: &EventId,
    ) -> Result<Option<Event>, LogError> {
        SyncStore::file_message_identity(self, file, manifest)
    }
    fn accept_file_message_identity(&mut self, bundle: Event) -> Result<bool, LogError> {
        // The identity owner updates an already accepted file row and publishes
        // its own history invalidation; this introduces no raw reception work.
        SyncStore::accept_file_message_identity(self, bundle)
    }
    fn sticker_file_consent(
        &mut self,
        file: &ConversationId,
        manifest: &EventId,
        headers: Vec<Event>,
    ) -> Result<Option<Event>, LogError> {
        // Reconstructed chunks record their actual file conversation at the
        // ordinary durable-ingest seam, including a partially accepted proof.
        SyncStore::sticker_file_consent(self, file, manifest, headers)
    }
    fn sticker_file_proof(
        &self,
        file: &ConversationId,
        manifest: &EventId,
    ) -> Result<Option<Vec<Event>>, LogError> {
        SyncStore::sticker_file_proof(self, file, manifest)
    }
    fn admission_denied(&self) -> bool {
        self.denied
    }
}

#[cfg(test)]
fn open_prepared(store: &GuardedSyncStore<'_>, conversation: &ConversationId) -> ParticipantView {
    let view = NetworkSyncStore::open_view(store, conversation).unwrap();
    for _ in 0..100_000 {
        if NetworkSyncStore::prepare_view_step(store, &view, PreparationBudget::default())
            .unwrap()
            .ready
        {
            return view;
        }
    }
    panic!("participant preparation did not terminate");
}

#[cfg(test)]
mod incremental_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        channel::ChannelMeta,
        discovery::Announce,
        identity::{account::Account, device::DeviceIdentity},
    };

    pub(super) fn prepare_upload(store: &GuardedSyncStore<'_>, upload: &HistoryUpload) -> usize {
        let mut rows = 0;
        for _ in 0..10_000 {
            let budget = PreparationBudget {
                rows: 8,
                edges: 16,
                bytes: 65536,
            };
            let step = store.prepare_history_upload_step(upload, budget).unwrap();
            assert!(
                step.rows <= budget.rows
                    && step.edges <= budget.edges
                    && step.bytes <= budget.bytes
            );
            rows += step.rows;
            if step.ready {
                return rows;
            }
        }
        panic!("history upload preparation failed to progress");
    }

    pub(super) fn upload_page_budget() -> ExportPageBudget {
        ExportPageBudget {
            examined: 16,
            events: 16,
            encoded_bytes: 65536,
            allocated_bytes: 262144,
        }
    }

    fn prepare_export(
        store: &GuardedSyncStore<'_>,
        view: &ParticipantView,
        have: &HashSet<EventId>,
    ) {
        while !NetworkSyncStore::reset_export_step(store, view, PreparationBudget::default())
            .unwrap()
            .ready
        {}
        let ids: Vec<_> = have.iter().copied().collect();
        for ids in ids.chunks(64) {
            NetworkSyncStore::stage_export_have(store, view, ids).unwrap();
        }
        while !NetworkSyncStore::prepare_export_step(
            store,
            view,
            have,
            PreparationBudget::default(),
        )
        .unwrap()
        .ready
        {}
    }

    pub(super) fn collect(
        store: &GuardedSyncStore<'_>,
        view: &ParticipantView,
        have: &HashSet<EventId>,
    ) -> Vec<EventId> {
        prepare_export(store, view, have);
        let mut after = None;
        let mut result = Vec::new();
        loop {
            let page = NetworkSyncStore::export_page(
                store,
                view,
                have,
                after.as_ref(),
                ExportPageBudget {
                    examined: 1,
                    events: 1,
                    encoded_bytes: 65536,
                    allocated_bytes: 262144,
                },
            )
            .unwrap();
            result.extend(page.events.into_iter().map(|event| event.id));
            after = page.next;
            if after.is_none() {
                break;
            }
        }
        result
    }

    #[tokio::test]
    async fn participant_export_reuse_checks_only_completed_plans_and_revalidates_authority() {
        use crate::storage::database::observations::READ_GUARDS;

        let directory = tempfile::tempdir().unwrap();
        let peer = DeviceIdentity::generate();
        let proof = Announce::new_with_account(&peer, &Account::generate(), "Peer", 9);
        let (node, _, _) = super::super::super::test_support::node_with_files(
            directory.path(),
            DeviceIdentity::generate(),
            Account::generate(),
            &proof,
        );
        node.cached_peer_snapshot_async().await.unwrap();
        let conversation = super::super::super::conversation::dm_conversation_id(
            &node.identity.public(),
            &peer.public(),
        );
        let owner = node.serve_sync_store(&peer.public());
        let store = owner.lock().unwrap();
        node.append_event(conversation, EventKind::Message, vec![1])
            .unwrap();
        // Warm the raw-kind index before capturing an exact finite cut.
        drop(open_prepared(&store, &conversation));
        let view = open_prepared(&store, &conversation);
        assert!(view.metadata_stamp.is_some());
        let have = HashSet::new();
        let check = |reusable, expected| {
            let guards = READ_GUARDS.get();
            let (stamps, checks) = store.qualification_counts();
            assert_eq!(store.reusable_export(&view, &have).unwrap(), reusable);
            let (now, validated) = store.qualification_counts();
            assert_eq!(
                (now - stamps, validated - checks, READ_GUARDS.get() - guards),
                expected
            );
        };
        check(false, (0, 1, 1));
        prepare_export(&store, &view, &have);
        check(true, (1, 1, 3));
        node.append_event(conversation, EventKind::Message, vec![2])
            .unwrap();
        check(false, (1, 1, 3));
        node.privacy.generation.fetch_add(1, Ordering::SeqCst);
        assert!(matches!(
            store.reusable_export(&view, &have),
            Err(LogError::StaleCursor)
        ));
    }

    fn open_partial_range(
        store: &GuardedSyncStore<'_>,
        channel: &ConversationId,
    ) -> ParticipantView {
        use crate::eventlog::sync::range::RangeProgress;
        let view = NetworkSyncStore::open_view(store, channel).unwrap();
        // Retiring a previous selection may consume the first turn. Wait for
        // admission, then stop before preparing the whole 128-row fixture.
        for _ in 0..1000 {
            assert!(matches!(
                store.range_prepare(&view).unwrap(),
                RangeProgress::More
            ));
            if view.preparation.lock().unwrap().selection().is_ok() {
                return view;
            }
        }
        panic!("no selection admitted");
    }

    #[tokio::test]
    async fn range_source_reuses_qualified_index_after_ordinary_append() {
        use crate::eventlog::sync::range::RangeProgress;
        let directory = tempfile::tempdir().unwrap();
        let peer = DeviceIdentity::generate();
        let proof = Announce::new_with_account(&peer, &Account::generate(), "Peer", 9);
        let (node, _, _) = super::super::super::test_support::node_with_files(
            directory.path(),
            DeviceIdentity::generate(),
            Account::generate(),
            &proof,
        );
        let channel = node
            .create_channel("Range append", vec![peer.public()])
            .await
            .unwrap();
        for _ in 0..128 {
            node.append_event(channel, EventKind::Message, vec![7])
                .unwrap();
        }
        node.await_channel_metadata(channel).await.unwrap();
        let owner = node.sync_store(&peer.public());
        let mut store = owner.lock().unwrap();
        NetworkSyncStore::bind_session_peer(&mut *store, &peer.public());
        drop(open_prepared(&store, &channel));
        let view = NetworkSyncStore::open_view(&*store, &channel).unwrap();
        let mut count = 0;
        for _ in 0..10000 {
            match store.range_prepare(&view).unwrap() {
                RangeProgress::Ready { count: n, .. } => {
                    count = n;
                    break;
                }
                RangeProgress::More => {}
                RangeProgress::Unsupported => panic!("group must support ranges"),
            }
        }
        let assert_borrowed = |store: &GuardedSyncStore<'_>, view: &ParticipantView| {
            use crate::eventlog::sync::range::RangeReceiverProgress;
            let source = view.range.lock().unwrap().snapshot().unwrap();
            let RangeReceiverProgress::Ready(receiver) =
                store.range_receiver_prepare(view).unwrap()
            else {
                panic!("a complete outgoing set must avoid rebuilding the same receiver tree");
            };
            assert_ne!(receiver.token(), source.token());
            assert!(std::ptr::addr_eq(receiver.index(), source.index()));
            let selection = view
                .preparation
                .lock()
                .unwrap()
                .selection()
                .unwrap()
                .runtime_id();
            let build = view.range_receiver.lock().unwrap();
            assert!(build.snapshot().is_none());
            let n = source.index().revision();
            assert!(
                build
                    .borrow_complete_source(source.clone(), selection, n + 1)
                    .unwrap()
                    .is_none()
            );
            let mut other = selection;
            other[0] ^= 1;
            assert!(
                build
                    .borrow_complete_source(source, other, n)
                    .unwrap()
                    .is_none()
            );
            receiver.token()
        };
        let before = assert_borrowed(&store, &view);
        assert!(count >= 128);
        // Two exchanges own separate selections for the same cut. Return the
        // ready one before the other exchange returns its partial selection.
        let source_token = view.range.lock().unwrap().snapshot().unwrap().token();
        let partial = open_partial_range(&store, &channel);
        assert!(partial.metadata_stamp.is_some());
        assert_eq!(partial.metadata_stamp, view.metadata_stamp);
        assert!(store.retain_custody_view(view).unwrap().is_none());
        assert!(store.retain_range_view(partial).unwrap().is_none());
        let (stamps, checks) = store.qualification_counts();
        let view = store.take_custody_view(&channel).unwrap().unwrap();
        let (now, validated) = store.qualification_counts();
        assert_eq!((now - stamps, validated - checks), (1, 1));
        assert_eq!(
            view.range.lock().unwrap().snapshot().unwrap().token(),
            source_token
        );
        assert_eq!(assert_borrowed(&store, &view), before);
        assert!(store.retain_custody_view(view).unwrap().is_none());
        // Independent requests can reuse a completed node-owned cut, but
        // require a second exact observation after the participant check.
        let (stamps, checks) = store.qualification_counts();
        let view = store.take_ready_custody_view(&channel).unwrap().unwrap();
        let (now, validated) = store.qualification_counts();
        assert_eq!((now - stamps, validated - checks), (2, 1));
        assert_eq!(assert_borrowed(&store, &view), before);
        assert!(store.retain_custody_view(view).unwrap().is_none());
        node.append_event(channel, EventKind::Message, vec![8])
            .unwrap();
        let view = store
            .take_custody_view(&channel)
            .unwrap()
            .expect("qualified append reuses cached source index");
        let mut final_count = None;
        for _ in 0..10000 {
            match store.range_prepare(&view).unwrap() {
                RangeProgress::Ready { count, .. } => {
                    final_count = Some(count);
                    break;
                }
                RangeProgress::More => {}
                RangeProgress::Unsupported => panic!("append changed capability"),
            }
        }
        assert_ne!(before, assert_borrowed(&store, &view));
        assert_eq!(final_count, Some(count + 1));

        // An invitation outside the outgoing selection needs a separate
        // receiver tree, even when every committed row was exportable.
        use crate::eventlog::sync::range::RangeReceiverProgress;
        let mut view = view;
        let invitation = EventId::new([222; 32]);
        view.pending.push(invitation);
        assert!(matches!(
            store.range_receiver_prepare(&view).unwrap(),
            RangeReceiverProgress::More
        ));
        for _ in 0..32 {
            if let RangeReceiverProgress::Ready(receiver) =
                store.range_receiver_prepare(&view).unwrap()
            {
                assert!(receiver.index().contains(invitation.as_bytes()).unwrap());
                let source = view.range.lock().unwrap().snapshot().unwrap();
                assert!(!source.index().contains(invitation.as_bytes()).unwrap());
                return;
            }
        }
        panic!("receiver did not finish the pending page");
    }

    #[tokio::test]
    async fn range_receiver_extends_qualified_prefix_after_durable_commit() {
        use crate::eventlog::sync::range::RangeReceiverProgress;
        let directory = tempfile::tempdir().unwrap();
        let peer = DeviceIdentity::generate();
        let proof = Announce::new_with_account(&peer, &Account::generate(), "Peer", 9);
        let (node, _, _) = super::super::super::test_support::node_with_files(
            directory.path(),
            DeviceIdentity::generate(),
            Account::generate(),
            &proof,
        );
        let channel = node
            .create_channel("Receiver append", vec![peer.public()])
            .await
            .unwrap();
        for _ in 0..128 {
            node.append_event(channel, EventKind::Message, vec![7])
                .unwrap();
        }
        node.await_channel_metadata(channel).await.unwrap();
        let owner = node.sync_store(&peer.public());
        let mut store = owner.lock().unwrap();
        NetworkSyncStore::bind_session_peer(&mut *store, &peer.public());
        drop(open_prepared(&store, &channel));
        let view = NetworkSyncStore::open_view(&*store, &channel).unwrap();
        let mut count = 0;
        for _ in 0..10000 {
            match store.range_receiver_prepare(&view).unwrap() {
                RangeReceiverProgress::Ready(snapshot) => {
                    count = snapshot
                        .index()
                        .summary(crate::eventlog::sync::range::index::Prefix::root())
                        .unwrap()
                        .count;
                    break;
                }
                RangeReceiverProgress::More => {}
                _ => panic!("receiver unsupported"),
            }
        }
        assert!(count >= 128);
        assert!(store.retain_range_view(view).unwrap().is_none());
        node.append_event(channel, EventKind::Message, vec![9])
            .unwrap();
        let view = store
            .take_custody_view(&channel)
            .unwrap()
            .expect("receiver prefix must survive qualified append");
        let mut after = None;
        for _ in 0..10000 {
            match store.range_receiver_prepare(&view).unwrap() {
                RangeReceiverProgress::Ready(snapshot) => {
                    after = Some(
                        snapshot
                            .index()
                            .summary(crate::eventlog::sync::range::index::Prefix::root())
                            .unwrap()
                            .count,
                    );
                    break;
                }
                RangeReceiverProgress::More => {}
                _ => panic!("receiver unsupported"),
            }
        }
        assert_eq!(after, Some(count + 1));
    }

    #[tokio::test]
    async fn range_partial_preparation_survives_reconnection() {
        use crate::eventlog::sync::range::RangeProgress;
        use crate::storage::database::observations::READ_GUARDS;
        let directory = tempfile::tempdir().unwrap();
        let peer = DeviceIdentity::generate();
        let proof = Announce::new_with_account(&peer, &Account::generate(), "Peer", 9);
        let (node, _, _) = super::super::super::test_support::node_with_files(
            directory.path(),
            DeviceIdentity::generate(),
            Account::generate(),
            &proof,
        );
        let channel = node
            .create_channel("Cold reconnect", vec![peer.public()])
            .await
            .unwrap();
        for _ in 0..129 {
            node.append_event(channel, EventKind::Message, vec![7])
                .unwrap();
        }
        node.await_channel_metadata(channel).await.unwrap();
        let mut ready = false;
        let mut revoked = false;
        let mut resumed = false;
        for _ in 0..10000 {
            let owner = node.sync_store(&peer.public());
            let mut store = owner.lock().unwrap();
            store.bind_session_peer(&peer.public());
            HISTORY_STAMPS.set(0);
            let guards = READ_GUARDS.get();
            let checks = VIEW_CHECKS.get();
            let view = match store.take_custody_view(&channel).unwrap() {
                Some(view) => {
                    assert_eq!(
                        (
                            HISTORY_STAMPS.get(),
                            VIEW_CHECKS.get() - checks,
                            READ_GUARDS.get() - guards
                        ),
                        (0, 1, 2),
                        "partial checkout needs selection activation and live authority only"
                    );
                    if !revoked {
                        assert!(store.retain_range_view(view).unwrap().is_none());
                        node.privacy.generation.fetch_add(1, Ordering::SeqCst);
                        assert!(
                            store.take_custody_view(&channel).unwrap().is_none(),
                            "changing privacy while parked must invalidate the partial view"
                        );
                        revoked = true;
                        continue;
                    }
                    resumed = true;
                    view
                }
                None => store.open_view(&channel).unwrap(),
            };
            let result = store.range_prepare(&view).unwrap();
            HISTORY_STAMPS.set(0);
            let checks = VIEW_CHECKS.get();
            assert!(!store.finish_forward_range(view).unwrap());
            assert_eq!(VIEW_CHECKS.get() - checks, 1);
            assert_eq!(
                HISTORY_STAMPS.get(),
                0,
                "parking must not read a discarded history stamp"
            );
            if matches!(result, RangeProgress::Ready { .. }) {
                ready = true;
                break;
            }
        }
        assert!(
            ready && resumed,
            "cold finite preparation must progress across reconnects"
        );

        // A remote repair checkpoint belongs to the returning selection.
        // Even the ready source parked above cannot replace that work.
        use crate::eventlog::sync::range::index::{Checkpoint, RangeIndex};
        let owner = node.sync_store(&peer.public());
        let mut store = owner.lock().unwrap();
        store.bind_session_peer(&peer.public());
        let partial = open_partial_range(&store, &channel);
        let mut checkpoint = Checkpoint::for_remote([1; 32], [2; 32], &RangeIndex::default(), 0);
        checkpoint.begin_ordered_repair();
        store.retain_range_checkpoint(&partial, checkpoint).unwrap();
        let checks = VIEW_CHECKS.get();
        assert!(store.finish_forward_range(partial).unwrap());
        assert_eq!(VIEW_CHECKS.get() - checks, 1);
        let resumed = store.take_custody_view(&channel).unwrap().unwrap();
        assert_eq!(
            store
                .range_checkpoint(&resumed)
                .unwrap()
                .unwrap()
                .ordered_cursor(),
            Some(-1)
        );
        node.privacy.generation.fetch_add(1, Ordering::SeqCst);
        assert!(matches!(
            store.finish_forward_range(resumed),
            Err(LogError::StaleCursor)
        ));
        assert!(store.take_custody_view(&channel).unwrap().is_none());
    }

    #[tokio::test]
    async fn targeted_group_export_checks_selection_and_bounds_bodies() {
        use crate::eventlog::sync::network::RequestedExportStatus;
        let directory = tempfile::tempdir().unwrap();
        let peer = DeviceIdentity::generate();
        let proof = Announce::new_with_account(&peer, &Account::generate(), "Peer", 9);
        let (node, _, _) = super::super::super::test_support::node_with_files(
            directory.path(),
            DeviceIdentity::generate(),
            Account::generate(),
            &proof,
        );
        let channel = node
            .create_channel("Targeted", vec![peer.public()])
            .await
            .unwrap();
        node.append_event(channel, EventKind::Message, vec![7])
            .unwrap();
        node.append_event(channel, EventKind::Message, vec![7; 4096])
            .unwrap();
        node.append_event(channel, EventKind::Message, vec![8])
            .unwrap();
        node.await_channel_metadata(channel).await.unwrap();
        let events = node.log.lock().unwrap().events(&channel).unwrap();
        let target = events.last().unwrap().id;
        let oversized = events
            .iter()
            .max_by_key(|event| event.ciphertext.len())
            .unwrap()
            .id;
        let absent = EventId::new([222; 32]);
        let owner = node.sync_store(&peer.public());
        let store = owner.lock().unwrap();
        let view = open_prepared(&store, &channel);
        let mut result = None;
        for _ in 0..10000 {
            let page = store
                .requested_export(
                    &view,
                    &[target, absent],
                    upload_page_budget(),
                    PreparationBudget {
                        rows: 2,
                        edges: 8,
                        bytes: 65536,
                    },
                )
                .unwrap();
            assert!(page.work.rows <= 2 && page.work.edges <= 8);
            if page.status != RequestedExportStatus::Preparing {
                result = Some(page);
                break;
            }
        }
        let page = result.expect("bounded preparation finishes");
        assert_eq!(page.status, RequestedExportStatus::Complete);
        assert_eq!(page.consumed, 2);
        assert_eq!(page.events.len(), 1);
        assert_eq!(page.events[0].id, target);
        assert_eq!(page.unavailable, vec![absent]);
        let mut small_budget = upload_page_budget();
        small_budget.encoded_bytes = 1024;
        small_budget.allocated_bytes = 1024;
        let page = store
            .requested_export(
                &view,
                &[oversized, target],
                small_budget,
                PreparationBudget::default(),
            )
            .unwrap();
        assert_eq!(page.status, RequestedExportStatus::Complete);
        assert_eq!(page.consumed, 2);
        assert_eq!(page.unavailable, vec![oversized]);
        assert_eq!(
            page.events.iter().map(|event| event.id).collect::<Vec<_>>(),
            vec![target]
        );
        assert!(
            store
                .requested_export(
                    &view,
                    &[target, target],
                    upload_page_budget(),
                    PreparationBudget::default()
                )
                .is_err()
        );
    }

    #[test]
    fn participant_network_pending_observation_keeps_authority_and_cold_index_fences() {
        let captured = Observation {
            source: 10,
            destructive_policy: 0,
            roster: Some([1; 32]),
            proofs: Some(1),
            file_scopes: (1, (1, 1)),
            controls: Some([-1; 32]),
            delivery_controls: 1,
            established: Some([2; 32]),
        };
        let mut appended = captured.clone();
        appended.source += 1;
        assert!(captured.permits_preparation_progress(&appended));
        let changes: [fn(&mut Observation); 9] = [
            |value| value.destructive_policy += 1,
            |value| value.roster = None,
            |value| value.proofs = Some(2),
            |value| value.file_scopes.0 += 1,
            |value| value.file_scopes.1.0 += 1,
            |value| value.file_scopes.1.1 += 1,
            |value| value.delivery_controls += 1,
            |value| value.established = None,
            |value| value.controls.as_mut().unwrap()[EventKind::ChannelReplica as usize] = 11,
        ];
        for (index, change) in changes.into_iter().enumerate() {
            let mut changed = appended.clone();
            change(&mut changed);
            assert!(
                !captured.permits_preparation_progress(&changed),
                "ordinary append hid changed authority field {index}"
            );
        }

        let mut cold = captured.clone();
        cold.controls = None;
        assert!(cold.permits_preparation_progress(&captured));
        assert!(!cold.permits_preparation_progress(&appended));
        let mut still_cold = cold.clone();
        still_cold.source += 1;
        assert!(!cold.permits_preparation_progress(&still_cold));
        assert!(!captured.permits_preparation_progress(&cold));
    }

    #[test]
    fn participant_network_preparation_survives_unrelated_ordinary_appends() {
        let directory = tempfile::tempdir().unwrap();
        let peer = DeviceIdentity::generate();
        let proof = Announce::new_with_account(&peer, &Account::generate(), "Peer", 9);
        let (node, _, _) = super::super::super::test_support::node_with_files(
            directory.path(),
            DeviceIdentity::generate(),
            Account::generate(),
            &proof,
        );
        let conversation = super::super::super::conversation::dm_conversation_id(
            &node.identity.public(),
            &peer.public(),
        );
        for seq in 1..=129 {
            node.log
                .lock()
                .unwrap()
                .append_durable(Event::new(
                    &node.identity,
                    conversation,
                    seq,
                    vec![],
                    seq,
                    0,
                    EventKind::Message,
                    vec![7; 32],
                ))
                .unwrap();
        }
        // Derived raw-kind readiness is complete before this exchange. Ordinary
        // activity in another conversation changes no captured authority input.
        while !node
            .log
            .lock()
            .unwrap()
            .repository()
            .unwrap()
            .prepare_kind_metadata_step(PreparationBudget::default())
            .unwrap()
            .ready
        {}
        let owner = node.sync_store(&peer.public());
        let store = owner.lock().unwrap();
        let before = node
            .log
            .lock()
            .unwrap()
            .repository()
            .unwrap()
            .body_read_counts();
        let view = NetworkSyncStore::open_view(&*store, &conversation).unwrap();
        let budget = PreparationBudget {
            rows: 8,
            edges: 16,
            bytes: 64 * 1024,
        };
        assert!(
            !NetworkSyncStore::prepare_view_step(&*store, &view, budget)
                .unwrap()
                .ready
        );
        let mut ready = false;
        for seq in 1..=1000 {
            node.log
                .lock()
                .unwrap()
                .append_durable(Event::new(
                    &node.identity,
                    ConversationId::new([91; 32]),
                    seq,
                    vec![],
                    seq,
                    0,
                    EventKind::Message,
                    vec![3],
                ))
                .unwrap();
            let work = NetworkSyncStore::prepare_view_step(&*store, &view, budget).expect(
                "unrelated ordinary activity must not repeatedly discard finite preparation",
            );
            assert!(
                work.rows <= budget.rows
                    && work.edges <= budget.edges
                    && work.bytes <= budget.bytes
            );
            if work.ready {
                ready = true;
                break;
            }
        }
        assert!(
            ready,
            "continuous unrelated traffic starved the finite exchange"
        );
        assert_eq!(
            NetworkSyncStore::metadata(&*store, &view).unwrap().count,
            129
        );
        NetworkSyncStore::validate_view(&*store, &view).unwrap();
        assert_eq!(
            node.log
                .lock()
                .unwrap()
                .repository()
                .unwrap()
                .body_read_counts(),
            before,
            "finite preparation and validation must not decode historical bodies"
        );
    }

    #[tokio::test]
    async fn participant_network_small_ready_channel_has_no_empty_preparation_turns() {
        for retained in [8usize, 9] {
            let directory = tempfile::tempdir().unwrap();
            let peer = DeviceIdentity::generate();
            let proof = Announce::new_with_account(&peer, &Account::generate(), "Peer", 9);
            let (node, _, _) = super::super::super::test_support::node_with_files(
                directory.path(),
                DeviceIdentity::generate(),
                Account::generate(),
                &proof,
            );
            let channel = node
                .create_channel("Small ready group", vec![peer.public()])
                .await
                .unwrap();
            while node.log.lock().unwrap().events(&channel).unwrap().len() < retained {
                node.append_event(channel, EventKind::Message, vec![1])
                    .unwrap();
            }
            node.await_channel_metadata(channel).await.unwrap();
            let owner = node.sync_store(&peer.public());
            let store = owner.lock().unwrap();
            // Prepare current kind/order/authority metadata once, as the real
            // recovery worker's completed setup does. Each later view is new.
            drop(open_prepared(&store, &channel));
            for _ in 0..3 {
                let view = NetworkSyncStore::open_view(&*store, &channel).unwrap();
                let budget = PreparationBudget::default();
                let mut turns = 0;
                loop {
                    let work = NetworkSyncStore::prepare_view_step(&*store, &view, budget).unwrap();
                    turns += 1;
                    assert!(
                        work.rows <= budget.rows
                            && work.edges <= budget.edges
                            && work.bytes <= budget.bytes
                    );
                    assert!(
                        work.ready || work.rows != 0 || work.edges != 0 || work.bytes != 0,
                        "an already-current phase must not persist and yield an empty turn"
                    );
                    assert!(
                        turns <= 2,
                        "a {retained}-event current view must finish within two measured turns"
                    );
                    if work.ready {
                        break;
                    }
                }
                assert_eq!(
                    NetworkSyncStore::metadata(&*store, &view).unwrap().count,
                    retained as u64
                );
                NetworkSyncStore::validate_view(&*store, &view).unwrap();
            }
        }
    }

    #[tokio::test]
    async fn participant_network_canonical_authority_respects_each_preparation_budget() {
        let directory = tempfile::tempdir().unwrap();
        let account = Account::generate();
        let peer = DeviceIdentity::generate();
        let proof = Announce::new_with_account(&peer, &account, "Peer", 9);
        let (node, _, _) = super::super::super::test_support::node_with_files(
            directory.path(),
            DeviceIdentity::generate(),
            account,
            &proof,
        );
        let channel = node
            .create_channel("Bounded authority", vec![peer.public()])
            .await
            .unwrap();
        // These retained, rejected controls must still consume canonical work.
        // Do not run the producer after appending: preparation owns this backlog.
        let mut parent = node
            .log
            .lock()
            .unwrap()
            .events(&channel)
            .unwrap()
            .last()
            .unwrap()
            .id;
        for n in 0..129 {
            let event = Event::new(
                &peer,
                channel,
                n + 1,
                vec![parent],
                1000 + n,
                1000 + n,
                EventKind::ChannelRename,
                vec![255],
            );
            parent = event.id;
            node.log.lock().unwrap().append_durable(event).unwrap();
        }
        let owner = node.sync_store(&peer.public());
        let store = owner.lock().unwrap();
        let view = NetworkSyncStore::open_view(&*store, &channel).unwrap();
        let budget = PreparationBudget {
            rows: 3,
            edges: 7,
            bytes: 64 * 1024,
        };
        let mut ready = false;
        let mut turns = 0;
        for _ in 0..20_000 {
            let step = NetworkSyncStore::prepare_view_step(&*store, &view, budget).unwrap();
            assert!(
                step.rows <= budget.rows
                    && step.edges <= budget.edges
                    && step.bytes <= budget.bytes,
                "canonical authority exceeded the caller's complete turn budget"
            );
            turns += 1;
            if step.ready {
                ready = true;
                break;
            }
        }
        assert!(
            ready,
            "small turns must eventually finish canonical authority"
        );
        assert!(
            turns > 129 / budget.rows,
            "preparation silently drained rejected controls"
        );
        NetworkSyncStore::validate_view(&*store, &view).unwrap();
        let expected = store.visible_projection(&channel, false).unwrap();
        assert_eq!(
            NetworkSyncStore::metadata(&*store, &view).unwrap().count as usize,
            expected.len(),
            "bounded authority changed the legacy permission result"
        );
    }

    #[tokio::test]
    async fn participant_network_wide_parent_preparation_honors_small_byte_turns() {
        let directory = tempfile::tempdir().unwrap();
        let account = Account::generate();
        let peer = DeviceIdentity::generate();
        let proof = Announce::new_with_account(&peer, &account, "Peer", 9);
        let (node, _, _) = super::super::super::test_support::node_with_files(
            directory.path(),
            DeviceIdentity::generate(),
            account,
            &proof,
        );
        node.configure_privacy(
            directory.path(),
            "pw",
            &node.own_group_proof(),
            std::sync::Arc::new(crate::discovery::DiscoveryVisibility::new(true)),
        )
        .unwrap();
        node.privacy
            .state
            .write()
            .unwrap()
            .as_mut()
            .unwrap()
            .proofs
            .record(&proof)
            .unwrap();
        node.set_invisible(true).await.unwrap();
        node.account_devices
            .lock()
            .unwrap()
            .insert(super::super::super::account_devices::AccountDevice {
                public: peer.public(),
                certificate: node.account.certify(&peer.public().ed25519_pub),
            })
            .unwrap();
        node.set_device_sync_category(crate::node::SyncCategory::History, false)
            .unwrap();
        node.set_device_sync_category(crate::node::SyncCategory::Attachments, true)
            .unwrap();
        let conversation = super::super::super::conversation::dm_conversation_id(
            &node.identity.public(),
            &peer.public(),
        );
        let mut parents = Vec::new();
        for seq in 1..=1025 {
            let event = Event::new(
                &node.identity,
                conversation,
                seq,
                vec![],
                seq,
                0,
                EventKind::Message,
                vec![1],
            );
            parents.push(event.id);
            node.log.lock().unwrap().append_durable(event).unwrap();
        }
        let child = Event::new(
            &node.identity,
            conversation,
            1026,
            parents.clone(),
            1026,
            0,
            EventKind::FileManifest,
            vec![2],
        );
        node.log
            .lock()
            .unwrap()
            .append_durable(child.clone())
            .unwrap();
        let counts = || {
            node.log
                .lock()
                .unwrap()
                .repository()
                .unwrap()
                .body_read_counts()
        };
        let owner = node.sync_store(&peer.public());
        let store = owner.lock().unwrap();
        assert!(
            node.privacy
                .state
                .read()
                .unwrap()
                .as_ref()
                .unwrap()
                .policy
                .snapshot()
                .invisible,
            "exercise private parent authorization before export closure"
        );
        let view = NetworkSyncStore::open_view(&*store, &conversation).unwrap();
        let budget = PreparationBudget {
            rows: 7,
            edges: 11,
            bytes: 512,
        };
        let bounded = |step: PreparationStep| {
            assert!(
                step.rows <= budget.rows
                    && step.edges <= budget.edges
                    && step.bytes <= budget.bytes,
                "every rejected or admitted edge must fit the turn"
            );
            step.ready
        };
        let before = counts();
        let mut prepared = false;
        for _ in 0..20_000 {
            if bounded(NetworkSyncStore::prepare_view_step(&*store, &view, budget).unwrap()) {
                prepared = true;
                break;
            }
        }
        assert!(
            prepared,
            "wide legal parent lists must retain resumable progress"
        );
        assert_eq!(
            NetworkSyncStore::metadata(&*store, &view).unwrap().count,
            1026
        );
        assert_eq!(counts(), before);
        for count in [1024, 1025] {
            let have: HashSet<_> = parents[..count].iter().copied().collect();
            loop {
                let reset = NetworkSyncStore::reset_export_step(
                    &*store,
                    &view,
                    PreparationBudget {
                        bytes: 64,
                        ..budget
                    },
                )
                .unwrap();
                assert!(
                    reset.rows <= 2 && reset.bytes <= 64,
                    "replacing peer Have uses the same finite byte admission: {reset:?}"
                );
                if reset.ready {
                    break;
                }
            }
            for ids in parents[..count].chunks(64) {
                NetworkSyncStore::stage_export_have(&*store, &view, ids).unwrap();
            }
            let before = counts();
            assert!(
                matches!(
                    NetworkSyncStore::prepare_export_step(
                        &*store,
                        &view,
                        &have,
                        PreparationBudget {
                            bytes: 63,
                            ..budget
                        }
                    ),
                    Err(LogError::PageBudgetTooSmall { required: 64 })
                ),
                "a budget that cannot examine one edge must fail instead of spinning"
            );
            let mut edge_turns = 0;
            let mut ready = false;
            for _ in 0..20_000 {
                let step =
                    NetworkSyncStore::prepare_export_step(&*store, &view, &have, budget).unwrap();
                edge_turns += usize::from(step.edges > 0);
                if bounded(step) {
                    ready = true;
                    break;
                }
            }
            assert!(ready);
            assert!(
                edge_turns > 100,
                "one wide vertex must yield between edge pages"
            );
            assert_eq!(counts(), before, "Have closure reads no Event bodies");
            let mut cursor = None;
            let mut exported = Vec::new();
            loop {
                let page = NetworkSyncStore::export_page(
                    &*store,
                    &view,
                    &have,
                    cursor.as_ref(),
                    ExportPageBudget {
                        examined: 64,
                        events: 1,
                        encoded_bytes: 65536,
                        allocated_bytes: 262144,
                    },
                )
                .unwrap();
                exported.extend(page.events.into_iter().map(|event| event.id));
                cursor = page.next;
                if cursor.is_none() {
                    break;
                }
            }
            assert_eq!(
                exported,
                if count == 1025 {
                    vec![child.id]
                } else {
                    vec![]
                },
                "the last required Have parent decides export without losing the candidate"
            );
        }
    }

    #[test]
    fn participant_network_open_defers_history_work_at_increasing_sizes() {
        for count in [128, 512] {
            let directory = tempfile::tempdir().unwrap();
            let peer = DeviceIdentity::generate();
            let proof = Announce::new_with_account(&peer, &Account::generate(), "Peer", 9);
            let (node, _, _) = super::super::super::test_support::node_with_files(
                directory.path(),
                DeviceIdentity::generate(),
                Account::generate(),
                &proof,
            );
            let conversation = super::super::super::conversation::dm_conversation_id(
                &node.identity.public(),
                &peer.public(),
            );
            for seq in 1..=count {
                let event = Event::new(
                    &node.identity,
                    conversation,
                    seq,
                    vec![],
                    seq,
                    0,
                    EventKind::Message,
                    vec![7; 2048],
                );
                node.log.lock().unwrap().append_durable(event).unwrap();
            }
            let counts = || {
                node.log
                    .lock()
                    .unwrap()
                    .repository()
                    .unwrap()
                    .body_read_counts()
            };
            let owner = node.sync_store(&peer.public());
            let store = owner.lock().unwrap();
            let before = counts();
            let view = NetworkSyncStore::open_view(&*store, &conversation).unwrap();
            assert_eq!(
                counts(),
                before,
                "opening {count} retained messages must only capture scalar context; bounded preparation belongs to session turns"
            );
            let mut turns = 0;
            let mut reloaded = false;
            loop {
                let budget = PreparationBudget::default();
                let step = NetworkSyncStore::prepare_view_step(&*store, &view, budget).unwrap();
                assert!(
                    step.rows <= budget.rows
                        && step.edges <= budget.edges
                        && step.bytes <= budget.bytes,
                    "every preparation turn must honor work budgets"
                );
                turns += 1;
                if !reloaded && !step.ready && view.preparation.lock().unwrap().metadata.count > 0 {
                    view.preparation
                        .lock()
                        .unwrap()
                        .discard_transient_preparation();
                    reloaded = true;
                }
                if step.ready {
                    break;
                }
                assert!(turns < 20 * count, "preparation must make finite progress");
            }
            assert!(turns >= count / 64);
            assert!(
                reloaded,
                "exercise a real durable-cursor resume before readiness"
            );
            assert_eq!(
                NetworkSyncStore::metadata(&*store, &view).unwrap().count,
                count
            );
            assert_eq!(
                counts(),
                before,
                "ordinary message preparation must only read headers"
            );
        }
    }

    #[tokio::test]
    async fn participant_network_chained_preparation_amortizes_commits_across_reloaded_turns() {
        for count in [128, 256] {
            let directory = tempfile::tempdir().unwrap();
            let peer = DeviceIdentity::generate();
            let peer_account = Account::generate();
            let proof = Announce::new_with_account(&peer, &peer_account, "Peer", 9);
            let (node, _, _) = super::super::super::test_support::node_with_files(
                directory.path(),
                DeviceIdentity::generate(),
                Account::generate(),
                &proof,
            );
            node.configure_privacy(
                directory.path(),
                "pw",
                &node.own_group_proof(),
                std::sync::Arc::new(crate::discovery::DiscoveryVisibility::new(true)),
            )
            .unwrap();
            node.privacy
                .state
                .write()
                .unwrap()
                .as_mut()
                .unwrap()
                .proofs
                .record(&proof)
                .unwrap();
            node.set_allowed(&peer_account.account_id(), true)
                .await
                .unwrap();
            node.set_invisible(true).await.unwrap();
            let conversation = super::super::super::conversation::dm_conversation_id(
                &node.identity.public(),
                &peer.public(),
            );
            let mut expected = Vec::new();
            for seq in 1..=count {
                let event = Event::new(
                    &node.identity,
                    conversation,
                    seq,
                    expected.last().copied().into_iter().collect(),
                    seq,
                    0,
                    EventKind::Message,
                    vec![7; 2048],
                );
                expected.push(event.id);
                node.log.lock().unwrap().append_durable(event).unwrap();
            }
            let database = node.storage.database();
            let selected_rows = || {
                database
                    .read(|c| {
                        Ok(c.query_row(
                            "SELECT count(*) FROM participant_work.participant_sync_rows",
                            [],
                            |r| r.get::<_, i64>(0),
                        )?)
                    })
                    .unwrap()
            };
            let owner = node.sync_store(&peer.public());
            let store = owner.lock().unwrap();
            let view = NetworkSyncStore::open_view(&*store, &conversation).unwrap();
            let mut checked_row_turns = 0;
            let mut reloaded_turns = 0;
            let mut ready = false;
            for _ in 0..20 * count {
                let rows_before = selected_rows();
                let commits_before = database.successful_write_commits();
                let budget = PreparationBudget::default();
                let step = NetworkSyncStore::prepare_view_step(&*store, &view, budget).unwrap();
                let rows_added = selected_rows() - rows_before;
                let commits = database.successful_write_commits() - commits_before;
                assert!(
                    step.rows <= budget.rows
                        && step.edges <= budget.edges
                        && step.bytes <= budget.bytes
                );
                // A turn already inside Rows isolates row admission from cold index setup.
                if rows_before > 0 && rows_added > 1 {
                    checked_row_turns += 1;
                    assert!(
                        commits <= 2,
                        "{count} chained messages: a bounded turn admitted {rows_added} rows with {commits} durable write commits; rows and their resume cursor must commit together"
                    );
                }
                if step.ready {
                    ready = true;
                    break;
                }
                // Restart every committed row batch. The SHA accumulator is
                // intentionally transient; repeatedly restarting Hash would
                // prevent any multi-page fingerprint from reaching EOF.
                let mut preparation = view.preparation.lock().unwrap();
                if rows_added > 0 && preparation.selection.is_some() {
                    preparation.discard_transient_preparation();
                    reloaded_turns += 1;
                }
            }
            assert!(ready, "reloaded bounded preparation must finish");
            assert!(checked_row_turns > 0 && reloaded_turns > 1);
            assert_eq!(
                NetworkSyncStore::metadata(&*store, &view).unwrap().count,
                count
            );
            assert_eq!(
                collect(&store, &view, &HashSet::new()),
                expected,
                "buffered parent closure must survive every durable resume boundary"
            );
        }
    }

    #[test]
    fn participant_network_preparation_rolls_back_rows_on_cursor_failure() {
        let directory = tempfile::tempdir().unwrap();
        let peer = DeviceIdentity::generate();
        let proof = Announce::new_with_account(&peer, &Account::generate(), "Peer", 9);
        let (node, _, _) = super::super::super::test_support::node_with_files(
            directory.path(),
            DeviceIdentity::generate(),
            Account::generate(),
            &proof,
        );
        let conversation = super::super::super::conversation::dm_conversation_id(
            &node.identity.public(),
            &peer.public(),
        );
        let mut expected = Vec::new();
        for seq in 1..=8 {
            let event = Event::new(
                &node.identity,
                conversation,
                seq,
                vec![],
                seq,
                0,
                EventKind::Message,
                vec![1; 2048],
            );
            expected.push(event.id);
            node.log.lock().unwrap().append_durable(event).unwrap();
        }
        let owner = node.sync_store(&peer.public());
        let store = owner.lock().unwrap();
        let view = NetworkSyncStore::open_view(&*store, &conversation).unwrap();
        let single_row = PreparationBudget {
            rows: 1,
            ..PreparationBudget::default()
        };
        for _ in 0..100 {
            NetworkSyncStore::prepare_view_step(&*store, &view, single_row).unwrap();
            if view.preparation.lock().unwrap().metadata.count == 1 {
                break;
            }
        }
        assert_eq!(view.preparation.lock().unwrap().metadata.count, 1);
        node.storage.database().transaction(|c| {
            c.execute_batch("CREATE TEMP TRIGGER test_fail_selection_progress BEFORE UPDATE ON participant_work.participant_sync_progress BEGIN SELECT RAISE(ABORT,'injected selection cursor failure'); END;")?;
            Ok(())
        }).unwrap();
        assert!(
            NetworkSyncStore::prepare_view_step(&*store, &view, PreparationBudget::default())
                .is_err()
        );
        assert_eq!(
            node.storage
                .database()
                .read(|c| {
                    c.query_row(
                        "SELECT count(*) FROM participant_work.participant_sync_rows",
                        [],
                        |row| row.get::<_, i64>(0),
                    )
                    .map_err(Into::into)
                })
                .unwrap(),
            1,
            "row admission and the resume cursor must both roll back on a failed save"
        );
        assert!(
            !view.preparation.lock().unwrap().ready(),
            "failed cursor save cannot publish a ready view"
        );
        node.storage
            .database()
            .transaction(|c| {
                c.execute_batch("DROP TRIGGER test_fail_selection_progress")?;
                Ok(())
            })
            .unwrap();
        for _ in 0..100 {
            if NetworkSyncStore::prepare_view_step(&*store, &view, PreparationBudget::default())
                .unwrap()
                .ready
            {
                break;
            }
        }
        assert_eq!(NetworkSyncStore::metadata(&*store, &view).unwrap().count, 8);
        assert_eq!(collect(&store, &view, &HashSet::new()), expected);
        let before = node
            .log
            .lock()
            .unwrap()
            .repository()
            .unwrap()
            .body_read_counts();
        let ordinary = Event::new(
            &node.identity,
            conversation,
            9,
            vec![],
            9,
            0,
            EventKind::Message,
            vec![1],
        );
        node.log.lock().unwrap().append_durable(ordinary).unwrap();
        node.roster
            .lock()
            .unwrap()
            .update(&proof, "127.0.0.9".parse().unwrap(), &node.user_id());
        NetworkSyncStore::validate_view(&*store, &view).unwrap();
        assert_eq!(
            NetworkSyncStore::metadata(&*store, &view).unwrap().count,
            8,
            "ordinary append preserves the finite cutoff"
        );
        assert_eq!(
            node.log
                .lock()
                .unwrap()
                .repository()
                .unwrap()
                .body_read_counts(),
            before
        );
        let preparing = NetworkSyncStore::open_view(&*store, &conversation).unwrap();
        NetworkSyncStore::prepare_view_step(&*store, &preparing, PreparationBudget::default())
            .unwrap();
        let changed = Event::new(
            &node.identity,
            conversation,
            10,
            vec![],
            10,
            0,
            EventKind::ChannelReplica,
            vec![0],
        );
        node.log.lock().unwrap().append_durable(changed).unwrap();
        assert!(matches!(
            NetworkSyncStore::prepare_view_step(&*store, &preparing, PreparationBudget::default()),
            Err(LogError::StaleCursor)
        ));
        assert!(matches!(
            NetworkSyncStore::validate_view(&*store, &view),
            Err(LogError::StaleCursor)
        ));
        assert_eq!(
            node.log
                .lock()
                .unwrap()
                .repository()
                .unwrap()
                .body_read_counts(),
            before,
            "generation invalidation must not hydrate history"
        );
    }

    #[test]
    fn participant_network_sibling_selection_recomputes_exact_have_ancestry() {
        let directory = tempfile::tempdir().unwrap();
        let account = Account::generate();
        let peer = DeviceIdentity::generate();
        let proof = Announce::new_with_account(&peer, &account, "Peer", 9);
        let (node, _, _) = super::super::super::test_support::node_with_files(
            directory.path(),
            DeviceIdentity::generate(),
            account,
            &proof,
        );
        node.account_devices
            .lock()
            .unwrap()
            .insert(super::super::super::account_devices::AccountDevice {
                public: peer.public(),
                certificate: node.account.certify(&peer.public().ed25519_pub),
            })
            .unwrap();
        let conversation = super::super::super::conversation::dm_conversation_id(
            &node.identity.public(),
            &peer.public(),
        );
        node.set_device_sync_category(crate::node::SyncCategory::History, false)
            .unwrap();
        node.set_device_sync_category(crate::node::SyncCategory::Attachments, true)
            .unwrap();
        let a = Event::new(
            &node.identity,
            conversation,
            1,
            vec![],
            100,
            0,
            EventKind::Message,
            vec![1],
        );
        let b = Event::new(
            &node.identity,
            conversation,
            2,
            vec![a.id],
            1,
            0,
            EventKind::FileManifest,
            vec![2],
        );
        let c = Event::new(
            &node.identity,
            conversation,
            3,
            vec![b.id],
            2,
            0,
            EventKind::FileManifest,
            vec![3],
        );
        for e in [&a, &b, &c] {
            node.log.lock().unwrap().append_durable(e.clone()).unwrap();
        }
        let owner = node.sync_store(&peer.public());
        let store = owner.lock().unwrap();
        let view = open_prepared(&store, &conversation);
        let mut upload = store.open_history_upload(&conversation).unwrap();
        prepare_upload(&store, &upload);
        let initial_upload = store
            .history_upload_page(&upload, -1, upload_page_budget())
            .unwrap();
        assert!(
            initial_upload.events.is_empty() && initial_upload.complete,
            "sibling upload must retain the missing history-parent fence"
        );
        for (have, expected) in [
            (HashSet::new(), vec![]),
            (HashSet::from([a.id]), vec![b.id, c.id]),
            (HashSet::from([a.id, b.id]), vec![c.id]),
            (HashSet::new(), vec![]),
        ] {
            let before = node
                .log
                .lock()
                .unwrap()
                .repository()
                .unwrap()
                .body_read_counts();
            assert_eq!(collect(&store, &view, &have), expected);
            let after = node
                .log
                .lock()
                .unwrap()
                .repository()
                .unwrap()
                .body_read_counts();
            assert_eq!(
                after.0 - before.0,
                expected.len(),
                "closure must use headers/edges, even when Have changes"
            );
        }
        prepare_export(&store, &view, &HashSet::from([a.id]));
        let first = NetworkSyncStore::export_page(
            &*store,
            &view,
            &HashSet::from([a.id]),
            None,
            ExportPageBudget {
                examined: 1,
                events: 1,
                encoded_bytes: 65536,
                allocated_bytes: 262144,
            },
        )
        .unwrap();
        assert!(first.next.is_some());
        assert!(matches!(
            NetworkSyncStore::export_page(
                &*store,
                &view,
                &HashSet::new(),
                first.next.as_ref(),
                ExportPageBudget {
                    examined: 1,
                    events: 1,
                    encoded_bytes: 65536,
                    allocated_bytes: 262144
                }
            ),
            Err(LogError::StaleCursor)
        ));
        node.log
            .lock()
            .unwrap()
            .append_durable(Event::new(
                &node.identity,
                conversation,
                4,
                vec![c.id],
                101,
                0,
                EventKind::FileManifest,
                vec![4],
            ))
            .unwrap();
        assert!(store.resume_history_upload(&mut upload).unwrap());
        prepare_upload(&store, &upload);
        let blocked = store
            .history_upload_page(&upload, initial_upload.next_rank, upload_page_budget())
            .unwrap();
        assert!(
            blocked.events.is_empty() && blocked.complete,
            "resumed sibling closure must not release a tail with an excluded ancestor"
        );
        node.set_device_sync_category(crate::node::SyncCategory::Attachments, false)
            .unwrap();
        assert!(matches!(
            NetworkSyncStore::validate_view(&*store, &view),
            Err(LogError::StaleCursor)
        ));
    }

    async fn dependent_file_authorization_fixture() -> (
        tempfile::TempDir,
        std::sync::Arc<Node>,
        DeviceIdentity,
        Account,
        ConversationId,
        ConversationId,
    ) {
        let directory = tempfile::tempdir().unwrap();
        let peer = DeviceIdentity::generate();
        let peer_account = Account::generate();
        let proof = Announce::new_with_account(&peer, &peer_account, "Peer", 9);
        let (node, _, _) = super::super::super::test_support::node_with_files(
            directory.path(),
            DeviceIdentity::generate(),
            Account::generate(),
            &proof,
        );
        node.configure_privacy(
            directory.path(),
            "pw",
            &node.own_group_proof(),
            std::sync::Arc::new(crate::discovery::DiscoveryVisibility::new(true)),
        )
        .unwrap();
        node.privacy
            .state
            .write()
            .unwrap()
            .as_mut()
            .unwrap()
            .proofs
            .record(&proof)
            .unwrap();
        node.set_allowed(&peer_account.account_id(), true)
            .await
            .unwrap();
        node.set_invisible(true).await.unwrap();
        let parent = ConversationId::new([190; 32]);
        let genesis = Event::new(
            &node.identity,
            parent,
            1,
            vec![],
            1,
            0,
            EventKind::MembershipChange,
            ChannelMeta {
                name: "retirement dependency".into(),
                members: vec![node.identity.public(), peer.public()],
                epoch: 0,
                owner: node.user_id(),
            }
            .encode(),
        );
        node.log.lock().unwrap().append_durable(genesis).unwrap();
        node.process_channel(parent);
        let path = directory.path().join("payload.txt");
        std::fs::write(&path, b"file authorization belongs to its live parent").unwrap();
        let file = node
            .send_file_channel(parent, &path, crate::file::FileKind::File)
            .await
            .unwrap();
        (directory, node, peer, peer_account, parent, file)
    }

    fn received_profile_compaction_inputs(
        node: &std::sync::Arc<Node>,
        peer: &DeviceIdentity,
        account: &Account,
    ) -> (ConversationId, Vec<Event>, Event) {
        let conversation = super::super::super::conversation::dm_conversation_id(
            &node.identity.public(),
            &peer.public(),
        );
        let mut profiles = Vec::new();
        // Eleven leaves minus the latest pair and one genuine referenced
        // ancestor produce the production minimum of eight droppable sources.
        for revision in 1..=11 {
            let payload = crate::node::profile::ProfilePayload::new(account, None, revision);
            let event = Event::new(
                peer,
                conversation,
                revision,
                vec![],
                revision,
                1,
                EventKind::Profile,
                crate::dm::seal(peer, &node.identity.public().x25519_pub, &payload.encode())
                    .unwrap(),
            );
            node.log
                .lock()
                .unwrap()
                .append_durable(event.clone())
                .unwrap();
            profiles.push(event);
        }
        let child = Event::new(
            peer,
            conversation,
            12,
            vec![profiles[0].id],
            12,
            1,
            EventKind::Message,
            crate::dm::seal(
                peer,
                &node.identity.public().x25519_pub,
                b"retained ancestor witness",
            )
            .unwrap(),
        );
        node.log
            .lock()
            .unwrap()
            .append_durable(child.clone())
            .unwrap();
        // This is the actual receive/discovery owner. No explicit maintenance
        // request or synthetic classifier counter grants destructive demand.
        node.process_profile_events(conversation);
        (conversation, profiles, child)
    }

    fn finish_natural_profile_compaction(node: &Node, conversation: ConversationId) -> usize {
        let mut dropped = 0;
        for _ in 0..64 {
            node.process_profile_events(conversation);
            dropped += node.drain_profile_compaction().unwrap().unwrap_or(0);
        }
        dropped
    }

    #[tokio::test]
    async fn signed_availability_loopback_reuses_the_export_on_fresh_stores() {
        use crate::node::filebook::indexed::OFFER_PAGE_QUERIES;
        use crate::{
            node::session::{Served, request_signed_chunk_availability, serve_one_paged},
            storage::database::observations::READ_GUARDS,
            transport::SecureChannel,
        };
        let (_directory, node, peer, _, _, file) = dependent_file_authorization_fixture().await;
        let author = crate::eventlog::Author::from_ed25519(node.identity.public().ed25519_pub);
        let remote = peer.public();
        let local = node.identity.public();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let other = DeviceIdentity::generate();
        let other_account = Account::generate();
        let announce = |name: &str, port| {
            let proof = Announce::new_with_account(&other, &other_account, name, port);
            node.remember_peer(&proof.public(), Some(&proof), "127.0.0.2".parse().unwrap())
                .unwrap();
        };
        announce("before", 7);
        let starts = [0, 1, 1, 0, 1, 0, 1, 0, 1, 0, 1, 0];
        let server = async {
            let (socket, _) = listener.accept().await.unwrap();
            let mut channel = SecureChannel::accept(socket, &node.identity).await.unwrap();
            let mut costs = Vec::new();
            for (turn, &start) in starts.iter().enumerate() {
                if turn >= 4 {
                    // A known third device changes its name or port between
                    // requests. No frame or prepared bitmap may be replayed.
                    announce(&format!("device {}", turn / 2), 7 + (turn % 2) as u16);
                }
                let owner = node.serve_sync_store(&remote);
                let before = READ_GUARDS.get();
                let observations = AUTHORITY_OBSERVATIONS.get();
                let queries = OFFER_PAGE_QUERIES.get();
                let commits = node.storage.database().successful_write_commits();
                let (stamps, checks) = owner.lock().unwrap().qualification_counts();
                assert!(matches!(
                    serve_one_paged(&mut channel, &owner).await.unwrap(),
                    Served::Handled(id) if id == file
                ));
                // The first two warmed turns have no intervening directory
                // write. Probe the offer exactly once, during live admission.
                if matches!(turn, 2 | 3) {
                    assert_eq!(OFFER_PAGE_QUERIES.get() - queries, 1);
                }
                if turn >= 2 && start == 1 {
                    assert_eq!(
                        AUTHORITY_OBSERVATIONS.get() - observations,
                        3,
                        "capture with the offer and check authority on both sides of the send"
                    );
                }
                if turn >= 2 {
                    let (after, validated) = owner.lock().unwrap().qualification_counts();
                    costs.push((
                        after - stamps,
                        validated - checks,
                        READ_GUARDS.get() - before,
                        node.storage.database().successful_write_commits() - commits,
                    ));
                }
            }
            assert_eq!(
                costs,
                starts[2..]
                    .iter()
                    .map(|start| if *start == 0 {
                        (2, 5, 12, 0)
                    } else {
                        // One probe, capture with live offer admission, then
                        // independent view checks before and after the send.
                        (0, 2, 4, 0)
                    })
                    .collect::<Vec<_>>(),
                "only possible hits need a reusable export, every response needs live checks"
            );
        };
        let client = async {
            let socket = tokio::net::TcpStream::connect(address).await.unwrap();
            let mut channel = SecureChannel::connect(socket, &peer, Some(&local))
                .await
                .unwrap();
            for start in starts {
                assert_eq!(
                    request_signed_chunk_availability(&mut channel, file, author, start, 2)
                        .await
                        .unwrap(),
                    Some(vec![start == 0, false])
                );
            }
        };
        tokio::join!(client, server);
    }

    #[tokio::test]
    async fn participant_probe_metadata_rechecks_only_proven_unrelated_refreshes() {
        use crate::storage::database::observations::READ_GUARDS;

        let (_directory, node, peer, peer_account, _, _) =
            dependent_file_authorization_fixture().await;
        let conversation = super::super::super::conversation::dm_conversation_id(
            &node.identity.public(),
            &peer.public(),
        );
        let other = DeviceIdentity::generate();
        let account = Account::generate();
        let record = |proof: Announce| {
            node.remember_peer(&proof.public(), Some(&proof), "127.0.0.2".parse().unwrap())
                .unwrap();
        };
        let refresh = |i| {
            record(Announce::new_with_account(
                &other,
                &account,
                format!("device {i}"),
                7,
            ));
        };
        refresh(0);
        let append = |seq| {
            let event = Event::new(
                &node.identity,
                conversation,
                seq,
                vec![],
                seq,
                0,
                EventKind::Message,
                vec![7; 128],
            );
            node.log.lock().unwrap().append_durable(event).unwrap();
        };
        for seq in 1..=64 {
            append(seq);
        }
        let owner = node.serve_sync_store(&peer.public());
        let mut store = owner.lock().unwrap();
        NetworkSyncStore::bind_session_peer(&mut *store, &peer.public());
        let warm = || {
            drop(open_prepared(&store, &conversation));
            let view = open_prepared(&store, &conversation);
            let value = NetworkSyncStore::metadata(&*store, &view).unwrap();
            assert!(value.fingerprint.is_some());
            assert!(
                NetworkSyncStore::probe_metadata(&*store, &conversation)
                    .unwrap()
                    .is_some()
            );
            value.fingerprint
        };
        let probe = || NetworkSyncStore::probe_metadata(&*store, &conversation).unwrap();
        let expected = warm();
        // Observe more changes than fit in the journal. Each successful hit
        // must stand on a fresh pair of observations without touching SQL state.
        let mut previous = store.history_sync_stamp(&conversation).unwrap().unwrap();
        for i in 1..=35 {
            refresh(i);
            let stamp = store.history_sync_stamp(&conversation).unwrap().unwrap();
            assert_ne!(previous, stamp);
            previous = stamp;
            let reads = READ_GUARDS.get();
            let commits = node.storage.database().successful_write_commits();
            assert_eq!(probe().and_then(|value| value.fingerprint), expected);
            assert_eq!(READ_GUARDS.get() - reads, 2);
            assert_eq!(node.storage.database().successful_write_commits(), commits);
        }
        for i in 36..=68 {
            refresh(i);
        }
        assert!(probe().is_none(), "an unobserved journal gap must miss");
        warm();
        record(Announce::new_with_account(
            &peer,
            &peer_account,
            "renamed",
            9,
        ));
        assert!(probe().is_none(), "the requesting device is not unrelated");
        warm();
        record(Announce::new_post_office_with_account(
            &other, &account, "office", 8,
        ));
        refresh(69);
        assert!(probe().is_none(), "a reverted role change must miss");
        warm();
        refresh(70);
        append(65);
        assert!(probe().is_none(), "a rename cannot hide a new event");
        assert_ne!(warm(), expected);
        refresh(71);
        node.privacy.generation.fetch_add(1, Ordering::SeqCst);
        assert!(probe().is_none(), "a rename cannot hide a policy change");
    }

    #[tokio::test]
    async fn signed_availability_empty_cut_rechecks_policy_storage_and_new_chunks() {
        let (_directory, node, peer, _, parent, file) =
            dependent_file_authorization_fixture().await;
        let author = crate::eventlog::Author::from_ed25519(node.identity.public().ed25519_pub);
        let owner = node.serve_sync_store(&peer.public());
        let mut store = owner.lock().unwrap();
        NetworkSyncStore::bind_session_peer(&mut *store, &peer.public());
        assert!(matches!(
            store.file_availability(&parent, author, 1, 1).unwrap(),
            FileAvailability::Unsupported
        ));
        let empty = |store: &GuardedSyncStore<'_>| {
            let FileAvailability::Empty(view) =
                store.file_availability(&file, author, 1, 1).unwrap()
            else {
                panic!("a window beyond the last local event must not need an outgoing plan");
            };
            assert!(view.exact_stamp().is_none());
            assert!(view.preparation.lock().unwrap().selection.is_none());
            view
        };
        let before = node.storage.database().successful_write_commits();
        let first = empty(&store);
        NetworkSyncStore::validate_view(&*store, &first).unwrap();
        assert!(store.retain_file_export(first).unwrap().is_some());
        assert!(store.take_ready_file_export(&file).unwrap().is_none());
        assert_eq!(node.storage.database().successful_write_commits(), before);

        let in_flight = empty(&store);
        node.privacy.generation.fetch_add(1, Ordering::SeqCst);
        assert!(matches!(
            NetworkSyncStore::validate_view(&*store, &in_flight),
            Err(LogError::StaleCursor)
        ));
        assert!(matches!(
            store.retain_file_export(in_flight),
            Err(LogError::StaleCursor)
        ));
        let database = node.storage.database();
        database
            .transaction(|c| {
                c.execute_batch("ALTER TABLE file_book_offers RENAME TO offline_offers")?;
                Ok(())
            })
            .unwrap();
        assert!(store.file_availability(&file, author, 1, 1).is_err());
        database
            .transaction(|c| {
                c.execute_batch("ALTER TABLE offline_offers RENAME TO file_book_offers")?;
                Ok(())
            })
            .unwrap();

        let previous = empty(&store);
        node.log
            .lock()
            .unwrap()
            .append_durable(Event::new(
                &node.identity,
                file,
                2,
                vec![],
                2,
                0,
                EventKind::Message,
                vec![7; 32],
            ))
            .unwrap();
        // An old in-flight result cannot hide a new body on the next request.
        drop(previous);
        assert!(matches!(
            store.file_availability(&file, author, 1, 1).unwrap(),
            FileAvailability::Select
        ));
        let view = open_prepared(&store, &file);
        prepare_export(&store, &view, &HashSet::new());
        assert_eq!(
            store.available_file_chunks(&view, author, 1, 1).unwrap(),
            Some(vec![true])
        );
        // Serving a body opts the next window into the normal exporter.
        // Even if that window is empty, only one probe can be bypassed.
        assert!(
            store
                .export_file_chunk(&view, author, 1, usize::MAX)
                .unwrap()
                .is_some()
        );
        assert!(matches!(
            store.file_availability(&file, author, 2, 1).unwrap(),
            FileAvailability::Select
        ));
        let FileAvailability::Empty(old) = store.file_availability(&file, author, 2, 1).unwrap()
        else {
            panic!("the next slot has no local row");
        };
        node.log.lock().unwrap().drop_conversation(&file).unwrap();
        assert!(matches!(
            NetworkSyncStore::validate_view(&*store, &old),
            Err(LogError::StaleCursor)
        ));
    }

    #[tokio::test]
    async fn returned_file_export_rechecks_appends_and_preserves_a_newer_checkout() {
        let (_directory, node, peer, _, _, file) = dependent_file_authorization_fixture().await;
        let owner = node.serve_sync_store(&peer.public());
        let mut store = owner.lock().unwrap();
        NetworkSyncStore::bind_session_peer(&mut *store, &peer.public());
        let author = crate::eventlog::Author::from_ed25519(node.identity.public().ed25519_pub);
        let prepare = |store: &GuardedSyncStore<'_>| {
            let view = open_prepared(store, &file);
            prepare_export(store, &view, &HashSet::new());
            view
        };
        drop(prepare(&store)); // Complete any first-use metadata preparation.
        let other = DeviceIdentity::generate();
        let account = Account::generate();
        let announce = |name: &str| {
            let proof = Announce::new_with_account(&other, &account, name, 7);
            node.remember_peer(&proof.public(), Some(&proof), "127.0.0.2".parse().unwrap())
                .unwrap();
        };
        announce("before");
        let old = prepare(&store);
        let late = prepare(&store);
        assert_eq!(
            store.available_file_chunks(&old, author, 1, 1).unwrap(),
            Some(vec![false])
        );
        // A new signed row arrives while two independent replies are in flight.
        // A simultaneous unrelated refresh must not requalify that older cut.
        announce("after");
        node.log
            .lock()
            .unwrap()
            .append_durable(Event::new(
                &node.identity,
                file,
                2,
                vec![],
                2,
                0,
                EventKind::Message,
                vec![7; 32],
            ))
            .unwrap();
        assert!(store.retain_file_export(old).unwrap().is_none());
        assert!(store.take_ready_file_export(&file).unwrap().is_none());

        let fresh = prepare(&store);
        assert_eq!(
            store.available_file_chunks(&fresh, author, 1, 1).unwrap(),
            Some(vec![true])
        );
        assert!(store.retain_file_export(fresh).unwrap().is_none());
        assert!(store.retain_file_export(late).unwrap().is_some());
        let (current, ready) = store.take_ready_file_export(&file).unwrap().unwrap();
        assert!(ready);
        assert_eq!(
            store.available_file_chunks(&current, author, 1, 1).unwrap(),
            Some(vec![true])
        );
        node.privacy.generation.fetch_add(1, Ordering::SeqCst);
        assert!(matches!(
            store.retain_file_export(current),
            Err(LogError::StaleCursor)
        ));
        assert!(store.take_ready_file_export(&file).unwrap().is_none());
    }

    #[tokio::test]
    async fn ready_file_export_shares_only_the_final_checkout_stamp() {
        use crate::storage::database::observations::READ_GUARDS;

        let (_directory, node, peer, _, _, file) = dependent_file_authorization_fixture().await;
        let owner = node.serve_sync_store(&peer.public());
        let mut store = owner.lock().unwrap();
        NetworkSyncStore::bind_session_peer(&mut *store, &peer.public());
        assert!(store.take_ready_file_export(&file).unwrap().is_none());
        // The first preparation may advance the raw control index.
        drop(open_prepared(&store, &file));
        let view = open_prepared(&store, &file);
        assert!(store.retain_custody_view(view).unwrap().is_none());
        let (view, ready) = store.take_ready_file_export(&file).unwrap().unwrap();
        assert!(!ready, "checkout alone does not prepare an export");
        prepare_export(&store, &view, &HashSet::new());
        assert!(store.retain_custody_view(view).unwrap().is_none());

        let (stamps, checks) = store.qualification_counts();
        let before = READ_GUARDS.get();
        let (view, ready) = store.take_ready_file_export(&file).unwrap().unwrap();
        assert!(ready);
        let (after, validated) = store.qualification_counts();
        assert_eq!(
            (
                after - stamps,
                validated - checks,
                READ_GUARDS.get() - before
            ),
            (2, 2, 7),
            "activation, two independent observation pairs and both live checks"
        );
        let author = crate::eventlog::Author::from_ed25519(node.identity.public().ed25519_pub);
        assert_eq!(
            store.available_file_chunks(&view, author, 0, 2).unwrap(),
            Some(vec![true, false])
        );
        assert!(store.retain_custody_view(view).unwrap().is_none());
        node.privacy.generation.fetch_add(1, Ordering::SeqCst);
        assert!(store.take_ready_file_export(&file).unwrap().is_none());
    }

    #[tokio::test]
    async fn participant_network_chunk_bitmap_requires_one_admission_and_a_final_live_check() {
        use crate::storage::database::observations::READ_GUARDS;

        let (_directory, node, peer, _, _, file) = dependent_file_authorization_fixture().await;
        let owner = node.sync_store(&peer.public());
        let store = owner.lock().unwrap();
        let upload = store.open_history_upload(&file).unwrap();
        prepare_upload(&store, &upload);
        let view = &upload.view;
        prepare_export(&store, view, &HashSet::new());
        let author = crate::eventlog::Author::from_ed25519(node.identity.public().ed25519_pub);
        let (_, before) = store.qualification_counts();
        let guards = READ_GUARDS.get();
        let answer = store.available_file_chunks(view, author, 0, 2).unwrap();
        assert_eq!(answer, Some(vec![true, false]));
        assert_eq!(store.qualification_counts().1, before + 1);
        assert_eq!(
            READ_GUARDS.get() - guards,
            2,
            "admission plus selected headers"
        );
        drop(store);

        // As in the serving session, reacquire the store after selection.
        // The selected bits must never survive a policy change as authority.
        node.privacy.generation.fetch_add(1, Ordering::SeqCst);
        let store = owner.lock().unwrap();
        assert!(matches!(
            NetworkSyncStore::validate_view(&*store, view),
            Err(LogError::StaleCursor)
        ));
        assert_eq!(store.qualification_counts().1, before + 2);
        assert!(matches!(
            store.available_file_chunks(view, author, 0, 2),
            Err(LogError::StaleCursor)
        ));
    }

    #[tokio::test]
    async fn participant_network_chunk_export_checks_live_offers_and_fails_closed() {
        use crate::node::filebook::indexed::OFFER_PAGE_QUERIES;
        use crate::storage::database::observations::READ_GUARDS;

        let (_directory, node, peer, _, parent, file) =
            dependent_file_authorization_fixture().await;
        let owner = node.sync_store(&peer.public());
        let store = owner.lock().unwrap();
        let view = open_prepared(&store, &file);
        prepare_export(&store, &view, &HashSet::new());
        let author = crate::eventlog::Author::from_ed25519(node.identity.public().ed25519_pub);
        let export = || store.export_file_chunk(&view, author, 0, usize::MAX);
        assert!(!node.has_file_scope(parent).unwrap());
        assert!(node.has_file_scope(file).unwrap());
        let guards = READ_GUARDS.get();
        let before = store.qualification_counts().1;
        assert!(export().unwrap().is_some());
        assert_eq!(
            READ_GUARDS.get() - guards,
            4,
            "admission, header, body and final check"
        );
        assert_eq!(store.qualification_counts().1 - before, 2);

        let supports = |id| NetworkSyncStore::supports_file_chunk_scope(&*store, &id);
        let queries = OFFER_PAGE_QUERIES.get();
        assert!(supports(file).unwrap());
        assert_eq!(OFFER_PAGE_QUERIES.get(), queries, "warm request preflight");
        assert!(!supports(parent).unwrap(), "a different file must miss");
        assert_eq!(OFFER_PAGE_QUERIES.get() - queries, 1);
        assert!(node.has_file_scope(file).unwrap());
        assert_eq!(OFFER_PAGE_QUERIES.get() - queries, 2, "ordinary scope read");
        assert!(
            store
                .available_file_chunks(&view, author, 0, 1)
                .unwrap()
                .is_some()
        );
        assert_eq!(OFFER_PAGE_QUERIES.get() - queries, 3, "live admission");

        // Even a warm, prepared view has to read the requested file again.
        let database = node.storage.database();
        database
            .transaction(|c| {
                c.execute_batch("ALTER TABLE file_book_offers RENAME TO offline_offers")?;
                Ok(())
            })
            .unwrap();
        assert!(supports(file).is_err());
        assert!(export().is_err());
        assert!(store.available_file_chunks(&view, author, 0, 1).is_err());
        assert!(node.has_file_scope(file).is_err());
        database
            .transaction(|c| {
                c.execute_batch("ALTER TABLE offline_offers RENAME TO file_book_offers")?;
                Ok(())
            })
            .unwrap();
        assert!(export().unwrap().is_some());
        database
            .transaction(|c| {
                assert!(
                    c.execute(
                        "DELETE FROM file_book_offers WHERE file=?1",
                        [file.as_bytes().as_slice()]
                    )? > 0
                );
                Ok(())
            })
            .unwrap();
        assert!(!supports(file).unwrap());
        assert!(!node.has_file_scope(file).unwrap());
        assert!(matches!(export(), Err(LogError::StaleCursor)));
        assert!(matches!(
            store.available_file_chunks(&view, author, 0, 1),
            Err(LogError::StaleCursor)
        ));
    }

    #[tokio::test]
    async fn participant_network_unrelated_profile_compaction_preserves_prepared_file_authorization()
     {
        let (_directory, node, peer, peer_account, parent, file) =
            dependent_file_authorization_fixture().await;
        let (unrelated, profiles, child) =
            received_profile_compaction_inputs(&node, &peer, &peer_account);
        let owner = node.sync_store(&peer.public());
        let store = owner.lock().unwrap();
        let own_view_upload = store.open_history_upload(&unrelated).unwrap();
        prepare_upload(&store, &own_view_upload);
        let own_view = &own_view_upload.view;
        let file_view_upload = store.open_history_upload(&file).unwrap();
        prepare_upload(&store, &file_view_upload);
        let file_view = &file_view_upload.view;
        let have = HashSet::new();
        let selected = collect(&store, file_view, &have);
        assert!(
            !selected.is_empty(),
            "the real parent manifest must grant actual file export"
        );
        let file_binding = node
            .log
            .lock()
            .unwrap()
            .repository()
            .unwrap()
            .history_sync_binding(&file)
            .unwrap();
        let stamp = store.history_sync_stamp(&file).unwrap().unwrap();
        let proof =
            bincode::serialize(&node.historical_author(&peer.public().ed25519_pub).unwrap())
                .unwrap();
        let manifests = node
            .log
            .lock()
            .unwrap()
            .events(&parent)
            .unwrap()
            .into_iter()
            .filter(|event| event.kind == EventKind::FileManifest)
            .map(|event| event.id)
            .collect::<Vec<_>>();
        assert!(!manifests.is_empty());
        assert_eq!(finish_natural_profile_compaction(&node, unrelated), 8);
        {
            let log = node.log.lock().unwrap();
            assert!(log.get(&profiles[0].id).unwrap().as_ref() == Some(&profiles[0]));
            assert!(log.get(&child.id).unwrap().as_ref() == Some(&child));
            assert!(
                profiles[1..9]
                    .iter()
                    .all(|event| log.get(&event.id).unwrap().is_none())
            );
            assert!(manifests.iter().all(|id| log.get(id).unwrap().is_some()));
            assert_eq!(
                log.repository()
                    .unwrap()
                    .history_sync_binding(&file)
                    .unwrap(),
                file_binding
            );
        }
        assert_eq!(
            bincode::serialize(&node.historical_author(&peer.public().ed25519_pub).unwrap())
                .unwrap(),
            proof
        );
        assert!(
            matches!(
                NetworkSyncStore::validate_view(&*store, own_view),
                Err(LogError::StaleCursor)
            ),
            "the compacted conversation's own physical epoch must still reject its view"
        );
        // Current 28 invalidates B through the global destructive counter even
        // though no canonical/authority dependency of B changed: expected RED.
        assert_eq!(
            store.history_sync_stamp(&file).unwrap(),
            Some(stamp),
            "unrelated classified leaf compaction must preserve exact FILES reuse evidence"
        );
        NetworkSyncStore::validate_view(&*store, file_view).unwrap();
        assert_eq!(
            collect(&store, file_view, &have),
            selected,
            "the same retained parent manifest must authorize the exact same file events"
        );
    }

    #[tokio::test]
    async fn participant_network_profile_compaction_sql_failure_preserves_bindings_until_retry() {
        let (_directory, node, peer, peer_account, _parent, file) =
            dependent_file_authorization_fixture().await;
        let (unrelated, profiles, _) =
            received_profile_compaction_inputs(&node, &peer, &peer_account);
        let owner = node.sync_store(&peer.public());
        let store = owner.lock().unwrap();
        let own_view_upload = store.open_history_upload(&unrelated).unwrap();
        prepare_upload(&store, &own_view_upload);
        let own_view = &own_view_upload.view;
        let file_view_upload = store.open_history_upload(&file).unwrap();
        prepare_upload(&store, &file_view_upload);
        let file_view = &file_view_upload.view;
        let stamp = store.history_sync_stamp(&file).unwrap();
        let revisions = || {
            let log = node.log.lock().unwrap();
            let repo = log.repository().unwrap();
            (
                repo.destructive_policy_revision().unwrap(),
                repo.receive_repair_revision().unwrap(),
                repo.conversation_destructive_epoch(&unrelated).unwrap(),
            )
        };
        let before = revisions();
        node.storage.database().transaction(|c| {
            c.execute_batch("CREATE TEMP TRIGGER reject_classified_profile_delete BEFORE DELETE ON retained_events WHEN OLD.kind=8 BEGIN SELECT RAISE(ABORT,'injected classified Profile delete failure'); END;")?;
            Ok(())
        }).unwrap();
        let mut failed = false;
        for _ in 0..64 {
            if node.drain_profile_compaction().is_err() {
                failed = true;
                break;
            }
        }
        assert!(
            failed,
            "the real publication must reach the injected post-classification delete"
        );
        assert_eq!(
            revisions(),
            before,
            "classification and destructive publication must roll back together"
        );
        assert!(
            profiles
                .iter()
                .all(|event| node.log.lock().unwrap().get(&event.id).unwrap().is_some())
        );
        assert_eq!(store.history_sync_stamp(&file).unwrap(), stamp);
        NetworkSyncStore::validate_view(&*store, file_view).unwrap();
        NetworkSyncStore::validate_view(&*store, own_view).unwrap();
        node.storage
            .database()
            .transaction(|c| {
                c.execute_batch("DROP TRIGGER reject_classified_profile_delete")?;
                Ok(())
            })
            .unwrap();
        assert_eq!(finish_natural_profile_compaction(&node, unrelated), 8);
        let after = revisions();
        assert!(after.0 > before.0 && after.2 > before.2);
        assert_eq!(
            after.1, before.1,
            "only the validated semantic class is subtracted"
        );
        assert!(matches!(
            NetworkSyncStore::validate_view(&*store, own_view),
            Err(LogError::StaleCursor)
        ));
    }

    #[tokio::test]
    async fn participant_network_actual_dm_parent_profile_compaction_preserves_file_authorization()
    {
        let (directory, node, peer, peer_account, _channel, _channel_file) =
            dependent_file_authorization_fixture().await;
        // Unlike the unrelated-DM case, these legitimate received Profiles live
        // in the actual manifest parent. Their exact payloads authenticate to the
        // peer account through the ordinary Profile receive owner.
        let (parent, profiles, child) =
            received_profile_compaction_inputs(&node, &peer, &peer_account);
        for profile in &profiles {
            assert!(
                node.profile_receive_work
                    .lock()
                    .unwrap()
                    .processed(profile.id)
                    .unwrap()
            );
        }
        let path = directory.path().join("dm-parent.txt");
        std::fs::write(&path, b"real DM file with a retained Profile ancestor").unwrap();
        let (manifest_id, file) = node
            .enqueue_file_dm(&peer.user_id(), &path, crate::file::FileKind::File)
            .await
            .unwrap();
        let manifest = node.log.lock().unwrap().get(&manifest_id).unwrap().unwrap();
        assert_eq!(manifest.conversation_id, parent);
        assert_eq!(manifest.kind, EventKind::FileManifest);
        assert!(
            manifest.parents.contains(&child.id),
            "the genuine manifest must retain the message whose parent is the old Profile"
        );
        assert_eq!(child.parents, vec![profiles[0].id]);
        node.process_profile_events(parent);
        let owner = node.sync_store(&peer.public());
        let store = owner.lock().unwrap();
        let parent_view_upload = store.open_history_upload(&parent).unwrap();
        prepare_upload(&store, &parent_view_upload);
        let parent_view = &parent_view_upload.view;
        let view_upload = store.open_history_upload(&file).unwrap();
        prepare_upload(&store, &view_upload);
        let view = &view_upload.view;
        let have = HashSet::new();
        let selected = collect(&store, view, &have);
        assert!(!selected.is_empty());
        let stamp = store.history_sync_stamp(&file).unwrap().unwrap();
        let binding = node
            .log
            .lock()
            .unwrap()
            .repository()
            .unwrap()
            .history_sync_binding(&file)
            .unwrap();
        let proof =
            bincode::serialize(&node.historical_author(&peer.public().ed25519_pub).unwrap())
                .unwrap();
        assert!(
            node.log
                .lock()
                .unwrap()
                .repository()
                .unwrap()
                .order_generation(
                    &parent,
                    crate::eventlog::repository::order::CausalOrder::Logical
                )
                .unwrap()
                .is_some()
        );
        assert_eq!(finish_natural_profile_compaction(&node, parent), 8);
        {
            let log = node.log.lock().unwrap();
            assert_eq!(log.get(&manifest_id).unwrap(), Some(manifest));
            assert_eq!(log.get(&child.id).unwrap(), Some(child));
            assert_eq!(log.get(&profiles[0].id).unwrap(), Some(profiles[0].clone()));
            assert!(
                profiles[1..9]
                    .iter()
                    .all(|event| log.get(&event.id).unwrap().is_none())
            );
            assert!(
                log.repository()
                    .unwrap()
                    .order_generation(
                        &parent,
                        crate::eventlog::repository::order::CausalOrder::Logical
                    )
                    .unwrap()
                    .is_none(),
                "compaction must actually retire the parent's old canonical order"
            );
            assert_eq!(
                log.repository()
                    .unwrap()
                    .history_sync_binding(&file)
                    .unwrap(),
                binding
            );
        }
        assert_eq!(
            bincode::serialize(&node.historical_author(&peer.public().ed25519_pub).unwrap())
                .unwrap(),
            proof
        );
        assert!(matches!(
            NetworkSyncStore::validate_view(&*store, parent_view),
            Err(LogError::StaleCursor)
        ));
        assert_eq!(
            store.history_sync_stamp(&file).unwrap(),
            Some(stamp),
            "classified parent leaf removal preserves the exact retained file authority"
        );
        NetworkSyncStore::validate_view(&*store, view).unwrap();
        assert_eq!(
            collect(&store, view, &have),
            selected,
            "retiring only the parent's derived order cannot fabricate or revoke the retained manifest proof"
        );
        let before_retirement = store.history_sync_stamp(&file).unwrap();
        assert!(matches!(
            node.log
                .lock()
                .unwrap()
                .repository()
                .unwrap()
                .begin_retirement(&parent)
                .unwrap(),
            crate::eventlog::repository::retirement::RetirementBegin::Started(_)
        ));
        assert_ne!(store.history_sync_stamp(&file).unwrap(), before_retirement);
        assert!(
            matches!(
                NetworkSyncStore::validate_view(&*store, view),
                Err(LogError::StaleCursor)
            ),
            "real retirement of that same parent must revoke the cached file authority"
        );
        assert_eq!(
            node.log
                .lock()
                .unwrap()
                .repository()
                .unwrap()
                .history_sync_binding(&file)
                .unwrap(),
            binding,
            "the revocation must come from the actual parent, not a changed file binding"
        );
    }

    #[tokio::test]
    async fn participant_history_sync_stamp_never_aliases_legacy_full_counter_after_parent_retirement()
     {
        use sha2::{Digest, Sha256};
        let (_directory, node, peer, peer_account, parent, file) =
            dependent_file_authorization_fixture().await;
        let (unrelated, _, _) = received_profile_compaction_inputs(&node, &peer, &peer_account);
        let owner = node.sync_store(&peer.public());
        let store = owner.lock().unwrap();
        let view_upload = store.open_history_upload(&file).unwrap();
        prepare_upload(&store, &view_upload);
        let view = &view_upload.view;
        assert!(!collect(&store, view, &HashSet::new()).is_empty());
        assert_eq!(finish_natural_profile_compaction(&node, unrelated), 8);
        let binding = node
            .log
            .lock()
            .unwrap()
            .repository()
            .unwrap()
            .history_sync_binding(&file)
            .unwrap();
        let policy = store.network_policy(&file).unwrap();
        let mut legacy_observation = store.network_observation(&file).unwrap();
        legacy_observation.source = 0;
        let legacy_full = node
            .log
            .lock()
            .unwrap()
            .repository()
            .unwrap()
            .destructive_policy_revision()
            .unwrap();
        legacy_observation.destructive_policy = legacy_full;
        // Exact pre-migration 28 tuple and SHA-256 domain (no prefix), not a
        // call to the new serializer or a substituted counterfeit fingerprint.
        let legacy_bytes = bincode::serialize(&(
            binding.clone(),
            &store.peer,
            node.identity.public(),
            node.account_id(),
            policy.clone(),
            legacy_observation.clone(),
            store.pull_only,
            store.inbound,
        ))
        .unwrap();
        let legacy = HistorySyncStamp {
            fingerprint: Sha256::digest(legacy_bytes).into(),
        };
        let persisted = bincode::serialize(&legacy).unwrap();
        let persisted_legacy: HistorySyncStamp = bincode::deserialize(&persisted).unwrap();
        assert!(matches!(
            node.log
                .lock()
                .unwrap()
                .repository()
                .unwrap()
                .begin_retirement(&parent)
                .unwrap(),
            crate::eventlog::repository::retirement::RetirementBegin::Started(_)
        ));
        assert_eq!(
            node.log
                .lock()
                .unwrap()
                .repository()
                .unwrap()
                .history_sync_binding(&file)
                .unwrap(),
            binding,
            "real parent retirement must not change the file's own binding"
        );
        assert!(store.policy_unchanged(&file, &policy));
        let mut current = store.network_observation(&file).unwrap();
        current.source = 0;
        assert_eq!(
            current.destructive_policy, legacy_full,
            "the real D=2,C=1 authority counter must collide with the old full D=1 value"
        );
        assert!(
            current == legacy_observation,
            "all other exact fingerprint inputs remain equal across this real parent retirement"
        );
        let current_stamp = store.history_sync_stamp(&file).unwrap().unwrap();
        assert_ne!(
            current_stamp, persisted_legacy,
            "an old persisted completion fingerprint must not regain validity when new counter semantics reuse its numeric value"
        );
        assert!(
            matches!(
                NetworkSyncStore::validate_view(&*store, view),
                Err(LogError::StaleCursor)
            ),
            "the actual parent retirement independently invalidates the dormant historical view"
        );
    }

    #[tokio::test]
    async fn participant_network_missing_or_corrupt_compaction_classification_fails_closed() {
        for missing in [false, true] {
            let (_directory, node, peer, _peer_account, _parent, file) =
                dependent_file_authorization_fixture().await;
            let owner = node.sync_store(&peer.public());
            let store = owner.lock().unwrap();
            let view = open_prepared(&store, &file);
            assert!(store.history_sync_stamp(&file).unwrap().is_some());
            node.storage.database().transaction(|c| {
                if missing {
                    c.execute_batch("DROP TABLE participant_semantic_compaction_revisions")?;
                } else {
                    c.execute_batch("INSERT INTO participant_semantic_compaction_revisions(domain,counter) SELECT domain,1000000 FROM participant_event_publication WHERE singleton=1 ON CONFLICT(domain) DO UPDATE SET counter=excluded.counter")?;
                }
                Ok(())
            }).unwrap();
            let stamp = store.history_sync_stamp(&file);
            assert!(
                !matches!(stamp, Ok(Some(_))),
                "missing={missing}: unavailable classification cannot certify outgoing reuse"
            );
            assert!(
                NetworkSyncStore::validate_view(&*store, &view).is_err(),
                "missing={missing}: a prepared file view must fail closed on unavailable classification"
            );
        }
    }

    #[tokio::test]
    async fn participant_network_file_scope_revisions_follow_each_owner_and_reject_stale_account() {
        let (_directory, node, peer, _, parent, file) =
            dependent_file_authorization_fixture().await;
        let database = node.storage.database();
        database
            .transaction(|c| {
                c.execute_batch("ANALYZE file_book_owners")?;
                Ok(())
            })
            .unwrap();
        let initial = node.file_scope_revision().unwrap();
        let owner = node.sync_store(&peer.public());
        let observe = || {
            owner
                .lock()
                .unwrap()
                .network_observation(&parent)
                .map(|o| o.file_scopes.1)
        };
        assert_eq!(observe().unwrap(), initial);
        use crate::node::filebook::scopes::FILE_SCOPE_REVISIONS_SQL;
        use crate::storage::profile::participant::event_ownership::CHECK_EVENT_OWNER_SQL;
        use rusqlite::StatementStatus::{RePrepare, VmStep};
        let queries = [CHECK_EVENT_OWNER_SQL, FILE_SCOPE_REVISIONS_SQL];
        database
            .read(|c| {
                for sql in queries {
                    let query = c.prepare_cached(sql)?;
                    query.reset_status(RePrepare);
                    query.reset_status(VmStep);
                }
                Ok(())
            })
            .unwrap();
        for _ in 0..32 {
            assert_eq!(observe().unwrap(), initial);
            assert_eq!(node.file_scope_revision().unwrap(), initial);
        }
        database
            .read(|c| {
                for sql in queries {
                    let query = c.prepare_cached(sql)?;
                    assert_eq!(query.get_status(RePrepare), 0);
                    assert_eq!(
                        query.get_status(VmStep),
                        0,
                        "unchanged history probes repeated {sql}"
                    );
                }
                Ok(())
            })
            .unwrap();
        // A warmed pair must not mask a missing owner table. Restoration
        // allows recovery without reopening the node or trusting an error.
        database
            .transaction(|c| {
                c.execute_batch(
                    "ALTER TABLE sent_file_scope_revision RENAME TO unavailable_revision",
                )?;
                Ok(())
            })
            .unwrap();
        assert!(node.file_scope_revision().is_err());
        assert!(observe().is_err());
        database
            .transaction(|c| {
                c.execute_batch(
                    "ALTER TABLE unavailable_revision RENAME TO sent_file_scope_revision",
                )?;
                Ok(())
            })
            .unwrap();
        assert_eq!(node.file_scope_revision().unwrap(), initial);
        let account = node.account.public().ed25519_pub;
        node.storage
            .database()
            .transaction(|c| {
                assert_eq!(
                    c.execute(
                        "UPDATE file_book_owners SET revision=revision+1 WHERE account=?1",
                        [account.as_slice()]
                    )?,
                    1
                );
                Ok(())
            })
            .unwrap();
        assert_eq!(
            node.file_scope_revision().unwrap(),
            (initial.0 + 1, initial.1)
        );
        node.storage.database().transaction(|c| {
            c.execute("INSERT INTO sent_file_scope_revision VALUES(?1,1) ON CONFLICT(account) DO UPDATE SET revision=revision+1", [account.as_slice()])?;
            Ok(())
        }).unwrap();
        assert_eq!(
            node.file_scope_revision().unwrap(),
            (initial.0 + 1, initial.1 + 1)
        );
        node.storage.database().transaction(|c| {
            c.execute("UPDATE participant_event_ownership SET generation=generation+1 WHERE singleton=1", [])?;
            Ok(())
        }).unwrap();
        assert!(matches!(observe(), Err(LogError::StaleCursor)));
        let store = owner.lock().unwrap();
        assert!(matches!(
            NetworkSyncStore::supports_file_chunk_scope(&*store, &file),
            Err(LogError::StaleCursor)
        ));
        assert!(matches!(
            node.file_scope_revision(),
            Err(LogError::StaleCursor)
        ));
    }

    #[tokio::test]
    async fn participant_network_parent_retirement_invalidates_prepared_file_authorization() {
        let (_directory, node, peer, _peer_account, parent, file) =
            dependent_file_authorization_fixture().await;
        let owner = node.sync_store(&peer.public());
        let store = owner.lock().unwrap();
        let view = open_prepared(&store, &file);
        assert!(NetworkSyncStore::metadata(&*store, &view).unwrap().count > 0);
        let have = HashSet::new();
        prepare_export(&store, &view, &have);
        let scopes = node.file_scope_revision().unwrap();
        let transcript_rows = node.received_files.lock().unwrap().count(None).unwrap();
        let parent_rows = || {
            node.storage
                .database()
                .read(|c| {
                    c.query_row(
                        "SELECT count(*) FROM retained_events WHERE conversation=?1",
                        [parent.as_bytes().as_slice()],
                        |r| r.get::<_, i64>(0),
                    )
                    .map_err(Into::into)
                })
                .unwrap()
        };
        let physical_parent_rows = parent_rows();
        let before = node
            .log
            .lock()
            .unwrap()
            .repository()
            .unwrap()
            .body_read_counts();
        assert!(matches!(
            node.log
                .lock()
                .unwrap()
                .repository()
                .unwrap()
                .begin_retirement(&parent)
                .unwrap(),
            crate::eventlog::repository::retirement::RetirementBegin::Started(_)
        ));
        assert_eq!(
            parent_rows(),
            physical_parent_rows,
            "test the logical boundary before any physical deletion"
        );
        assert_eq!(
            node.file_scope_revision().unwrap(),
            scopes,
            "Book and fanout scopes remain unchanged"
        );
        assert_eq!(
            node.received_files.lock().unwrap().count(None).unwrap(),
            transcript_rows
        );
        NetworkSyncStore::validate_view(
            node.log.lock().unwrap().repository().unwrap(),
            &view.repository,
        )
        .unwrap();
        let metadata_stale = matches!(
            NetworkSyncStore::metadata(&*store, &view),
            Err(LogError::StaleCursor)
        );
        let have_stale = matches!(
            NetworkSyncStore::have_page(
                &*store,
                &view,
                None,
                IdPageBudget {
                    ids: 1,
                    examined: 1
                }
            ),
            Err(LogError::StaleCursor)
        );
        let export_stale = matches!(
            NetworkSyncStore::export_page(
                &*store,
                &view,
                &have,
                None,
                ExportPageBudget {
                    examined: 64,
                    events: 1,
                    encoded_bytes: 65536,
                    allocated_bytes: 262144
                }
            ),
            Err(LogError::StaleCursor)
        );
        assert!(
            metadata_stale && have_stale && export_stale,
            "retired parent must invalidate all ready FILES selectors: metadata={metadata_stale}, Have={have_stale}, export={export_stale}"
        );
        assert_eq!(
            node.log
                .lock()
                .unwrap()
                .repository()
                .unwrap()
                .body_read_counts(),
            before,
            "destructive dependency validation must stay metadata-only"
        );
    }

    #[tokio::test]
    async fn paused_group_assistance_reports_authorized_have_without_offering_payloads() {
        use crate::node::NetworkAssistance;
        let directory = tempfile::tempdir().unwrap();
        let peer = DeviceIdentity::generate();
        let proof = Announce::new_with_account(&peer, &Account::generate(), "Member", 9);
        let (node, _, _) = super::super::super::test_support::node_with_files(
            directory.path(),
            DeviceIdentity::generate(),
            Account::generate(),
            &proof,
        );
        let conversation = node
            .create_channel("Local", vec![peer.public()])
            .await
            .unwrap();
        node.set_network_assistance(NetworkAssistance {
            enabled: false,
            ..Default::default()
        });
        let owner = node.serve_sync_store(&peer.public());
        let store = owner.lock().unwrap();
        let view = open_prepared(&store, &conversation);
        let have = |s: &GuardedSyncStore<'_>, v: &ParticipantView| {
            NetworkSyncStore::have_page(
                s,
                v,
                None,
                IdPageBudget {
                    ids: 16,
                    examined: 16,
                },
            )
            .unwrap()
            .items
        };
        assert!(!have(&store, &view).is_empty());
        assert!(collect(&store, &view, &HashSet::new()).is_empty());
        let outsider = node.serve_sync_store(&DeviceIdentity::generate().public());
        let other = outsider.lock().unwrap();
        let unknown = open_prepared(&other, &conversation);
        assert!(have(&other, &unknown).is_empty());
        assert!(collect(&other, &unknown, &HashSet::new()).is_empty());
        node.set_network_assistance(NetworkAssistance::default());
        assert!(store.validate_view(&view).is_err());
        let restored = open_prepared(&store, &conversation);
        assert!(!collect(&store, &restored, &HashSet::new()).is_empty());
    }

    #[tokio::test]
    async fn durable_share_off_precedes_lagging_channel_presentation() {
        let directory = tempfile::tempdir().unwrap();
        let peer = DeviceIdentity::generate();
        let proof = Announce::new_with_account(&peer, &Account::generate(), "Peer", 9);
        let (node, _, _) = super::super::super::test_support::node_with_files(
            directory.path(),
            DeviceIdentity::generate(),
            Account::generate(),
            &proof,
        );
        let conversation = ConversationId::new([194; 32]);
        let genesis = Event::new(
            &peer,
            conversation,
            1,
            vec![],
            1,
            0,
            EventKind::MembershipChange,
            ChannelMeta {
                name: "lagging sharing presentation".into(),
                members: vec![node.identity.public(), peer.public()],
                epoch: 0,
                owner: peer.user_id(),
            }
            .encode(),
        );
        node.log
            .lock()
            .unwrap()
            .append_durable(genesis.clone())
            .unwrap();
        // A new device can have the durable controls before ChannelBook
        // has ever seen the group. It must not volunteer the creator's event.
        node.set_network_assistance(crate::node::NetworkAssistance {
            enabled: false,
            ..Default::default()
        });
        {
            let owner = node.sync_store(&peer.public());
            let store = owner.lock().unwrap();
            let view = open_prepared(&store, &conversation);
            assert!(store.export_preparation_needs_have(&view).unwrap());
            assert!(collect(&store, &view, &HashSet::new()).is_empty());
        }
        node.set_network_assistance(crate::node::NetworkAssistance::default());
        node.process_channel(conversation);
        super::super::super::test_support::settle_group_metadata(&node, conversation);
        assert!(node.shares_replica(&conversation).unwrap());
        let share_off = Event::new(
            &node.identity,
            conversation,
            1,
            vec![genesis.id],
            2,
            0,
            EventKind::ChannelReplica,
            vec![0],
        );
        let third_party = Event::new(
            &peer,
            conversation,
            2,
            vec![share_off.id],
            3,
            0,
            EventKind::Message,
            vec![1],
        );
        for event in [&share_off, &third_party] {
            node.log
                .lock()
                .unwrap()
                .append_durable(event.clone())
                .unwrap();
        }
        // No presentation refresh: network authorization must use the durable
        // control projection prepared for its own source, not the older UI book.
        assert!(node.shares_replica(&conversation).unwrap());
        let owner = node.sync_store(&peer.public());
        let store = owner.lock().unwrap();
        let view = open_prepared(&store, &conversation);
        let outgoing = collect(&store, &view, &HashSet::new());
        assert!(
            !outgoing.contains(&third_party.id),
            "a durable sharing revocation must block third-party export before presentation catches up"
        );
    }

    #[tokio::test]
    async fn participant_network_share_off_closure_and_source_revocation_are_fresh() {
        let directory = tempfile::tempdir().unwrap();
        let peer = DeviceIdentity::generate();
        let proof = Announce::new_with_account(&peer, &Account::generate(), "Peer", 9);
        let (node, _, _) = super::super::super::test_support::node_with_files(
            directory.path(),
            DeviceIdentity::generate(),
            Account::generate(),
            &proof,
        );
        let conversation = ConversationId::new([193; 32]);
        let genesis = Event::new(
            &node.identity,
            conversation,
            1,
            vec![],
            100,
            0,
            EventKind::MembershipChange,
            ChannelMeta {
                name: "selection".into(),
                members: vec![node.identity.public(), peer.public()],
                epoch: 0,
                owner: node.user_id(),
            }
            .encode(),
        );
        let share_off = Event::new(
            &node.identity,
            conversation,
            2,
            vec![genesis.id],
            1,
            0,
            EventKind::ChannelReplica,
            vec![0],
        );
        let third_party = Event::new(
            &peer,
            conversation,
            1,
            vec![share_off.id],
            2,
            0,
            EventKind::Message,
            vec![1],
        );
        let own = Event::new(
            &node.identity,
            conversation,
            3,
            vec![third_party.id],
            3,
            0,
            EventKind::Message,
            vec![2],
        );
        let tail = Event::new(
            &node.identity,
            conversation,
            4,
            vec![own.id],
            4,
            0,
            EventKind::Message,
            vec![3],
        );
        for e in [&genesis, &share_off, &third_party, &own, &tail] {
            node.log.lock().unwrap().append_durable(e.clone()).unwrap();
        }
        node.process_channel(conversation);
        crate::node::test_support::settle_group_metadata(&node, conversation);
        assert!(!node.shares_replica(&conversation).unwrap());
        let owner = node.sync_store(&peer.public());
        let store = owner.lock().unwrap();
        let view = open_prepared(&store, &conversation);
        assert_eq!(
            collect(&store, &view, &HashSet::new()),
            vec![genesis.id, share_off.id]
        );
        let upload = store.open_history_upload(&conversation).unwrap();
        prepare_upload(&store, &upload);
        let upload_page = store
            .history_upload_page(&upload, -1, upload_page_budget())
            .unwrap();
        assert_eq!(
            upload_page
                .events
                .iter()
                .map(|event| event.id)
                .collect::<Vec<_>>(),
            vec![genesis.id, share_off.id],
            "upload retains the existing share-off parent closure"
        );
        assert_eq!(
            collect(
                &store,
                &view,
                &HashSet::from([genesis.id, share_off.id, third_party.id])
            ),
            vec![own.id, tail.id]
        );
        let mut cursor = None;
        let mut have = Vec::new();
        loop {
            let page = NetworkSyncStore::have_page(
                &*store,
                &view,
                cursor.as_ref(),
                IdPageBudget {
                    ids: 2,
                    examined: 2,
                },
            )
            .unwrap();
            have.extend(page.items);
            cursor = page.next;
            if cursor.is_none() {
                break;
            }
        }
        assert_eq!(
            have,
            vec![genesis.id, share_off.id, third_party.id, own.id, tail.id],
            "share-off does not hide possession"
        );
        // Append directly, before ChannelBook catches up: durable authority wins.
        let removed = Event::new(
            &node.identity,
            conversation,
            5,
            vec![tail.id],
            5,
            0,
            EventKind::MembershipChange,
            ChannelMeta {
                name: "selection".into(),
                members: vec![node.identity.public()],
                epoch: 1,
                owner: node.user_id(),
            }
            .encode(),
        );
        node.log.lock().unwrap().append_durable(removed).unwrap();
        assert!(matches!(
            NetworkSyncStore::validate_view(&*store, &view),
            Err(LogError::StaleCursor)
        ));
    }

    #[test]
    fn participant_network_pending_invites_and_new_capabilities_invalidate_views() {
        let directory = tempfile::tempdir().unwrap();
        let peer = DeviceIdentity::generate();
        let proof = Announce::new_with_account(&peer, &Account::generate(), "Peer", 9);
        let (node, _, _) = super::super::super::test_support::node_with_files(
            directory.path(),
            DeviceIdentity::generate(),
            Account::generate(),
            &proof,
        );
        let conversation = ConversationId::new([194; 32]);
        let owner = node.sync_store(&peer.public());
        let mut store = owner.lock().unwrap();
        let staged = Event::new(
            &peer,
            conversation,
            1,
            vec![],
            1,
            0,
            EventKind::MembershipChange,
            vec![1],
        );
        store.pending_channels.insert(
            conversation,
            super::super::PendingChannel {
                events: vec![staged.clone()],
                ..Default::default()
            },
        );
        let view = open_prepared(&store, &conversation);
        assert_eq!(NetworkSyncStore::metadata(&*store, &view).unwrap().count, 1);
        let first = NetworkSyncStore::have_page(
            &*store,
            &view,
            None,
            IdPageBudget {
                ids: 1,
                examined: 1,
            },
        )
        .unwrap();
        let pending = NetworkSyncStore::have_page(
            &*store,
            &view,
            first.next.as_ref(),
            IdPageBudget {
                ids: 1,
                examined: 1,
            },
        )
        .unwrap();
        assert_eq!(pending.items, vec![staged.id]);
        assert!(pending.next.is_none());
        store.pending_channels.clear();
        assert!(matches!(
            NetworkSyncStore::validate_view(&*store, &view),
            Err(LogError::StaleCursor)
        ));
        drop(view);
        let view = open_prepared(&store, &conversation);
        let capability = Event::new(
            &peer,
            conversation,
            1,
            vec![],
            1,
            0,
            EventKind::ChannelReplica,
            vec![1],
        );
        node.log.lock().unwrap().append_durable(capability).unwrap();
        let before = node
            .log
            .lock()
            .unwrap()
            .repository()
            .unwrap()
            .body_read_counts();
        assert!(matches!(
            NetworkSyncStore::validate_view(&*store, &view),
            Err(LogError::StaleCursor)
        ));
        assert_eq!(
            node.log
                .lock()
                .unwrap()
                .repository()
                .unwrap()
                .body_read_counts(),
            before,
            "capability invalidation uses fixed metadata"
        );
    }
    #[tokio::test]
    async fn participant_network_proof_rehome_invalidates_without_source_mutation() {
        let directory = tempfile::tempdir().unwrap();
        let peer = DeviceIdentity::generate();
        let peer_account = Account::generate();
        let proof = Announce::new_with_account(&peer, &peer_account, "Peer", 9);
        let (node, _, _) = super::super::super::test_support::node_with_files(
            directory.path(),
            DeviceIdentity::generate(),
            Account::generate(),
            &proof,
        );
        node.configure_privacy(
            directory.path(),
            "pw",
            &node.own_group_proof(),
            std::sync::Arc::new(crate::discovery::DiscoveryVisibility::new(true)),
        )
        .unwrap();
        node.privacy
            .state
            .write()
            .unwrap()
            .as_mut()
            .unwrap()
            .proofs
            .record(&proof)
            .unwrap();
        node.set_invisible(true).await.unwrap();
        node.set_allowed(&peer_account.account_id(), true)
            .await
            .unwrap();
        let conversation = super::super::super::conversation::dm_conversation_id(
            &node.identity.public(),
            &peer.public(),
        );
        let event = Event::new(
            &node.identity,
            conversation,
            1,
            vec![],
            1,
            0,
            EventKind::Message,
            vec![1],
        );
        node.log
            .lock()
            .unwrap()
            .append_durable(event.clone())
            .unwrap();
        let owner = node.sync_store(&peer.public());
        let store = owner.lock().unwrap();
        let view = open_prepared(&store, &conversation);
        assert_eq!(collect(&store, &view, &HashSet::new()), vec![event.id]);
        let source = node
            .log
            .lock()
            .unwrap()
            .repository()
            .unwrap()
            .source_revision()
            .unwrap();
        let generation = node.privacy.generation.load(Ordering::SeqCst);
        let other = DeviceIdentity::generate();
        let other_account = Account::generate();
        let record = |announcement: &Announce| {
            node.privacy
                .state
                .write()
                .unwrap()
                .as_mut()
                .unwrap()
                .proofs
                .record(announcement)
                .unwrap();
        };
        record(&Announce::new_with_account(
            &other,
            &other_account,
            "Other",
            7,
        ));
        assert!(matches!(
            NetworkSyncStore::validate_view(&*store, &view),
            Err(LogError::StaleCursor)
        ));
        let view = open_prepared(&store, &conversation);
        let preparing = NetworkSyncStore::open_view(&*store, &conversation).unwrap();
        for (name, port) in [("Renamed", 7), ("Renamed", 8), ("Other", 7)] {
            let before = store.history_sync_stamp(&conversation).unwrap().unwrap();
            record(&Announce::new_with_account(
                &other,
                &other_account,
                name,
                port,
            ));
            assert!(
                NetworkSyncStore::validate_view(&*store, &view).is_ok(),
                "an unrelated route refresh must preserve the prepared selection"
            );
            NetworkSyncStore::validate_view(&*store, &preparing).unwrap();
            assert!(store.history_sync_stamp(&conversation).unwrap().unwrap() != before);
        }
        NetworkSyncStore::prepare_view_step(&*store, &preparing, PreparationBudget::default())
            .unwrap();
        assert_eq!(collect(&store, &view, &HashSet::new()), vec![event.id]);
        record(&Announce::new_post_office_with_account(
            &other,
            &other_account,
            "Office",
            8,
        ));
        // A role change must remain visible even if the next record reverts it.
        record(&Announce::new_with_account(
            &other,
            &other_account,
            "Other",
            7,
        ));
        assert!(matches!(
            NetworkSyncStore::validate_view(&*store, &view),
            Err(LogError::StaleCursor)
        ));
        let view = open_prepared(&store, &conversation);
        let rehomed = Announce::new_with_account(&peer, &Account::generate(), "Peer", 9);
        node.privacy
            .state
            .write()
            .unwrap()
            .as_mut()
            .unwrap()
            .proofs
            .record_explicit_account(&rehomed)
            .unwrap();
        assert_eq!(
            node.log
                .lock()
                .unwrap()
                .repository()
                .unwrap()
                .source_revision()
                .unwrap(),
            source
        );
        assert_eq!(node.privacy.generation.load(Ordering::SeqCst), generation);
        assert!(
            matches!(
                NetworkSyncStore::validate_view(&*store, &view),
                Err(LogError::StaleCursor)
            ),
            "fresh proof revision must prevent old account authorization from surviving a rehome"
        );
    }
    #[test]
    fn participant_network_authorized_capability_is_not_masked_by_rejected_raw_control() {
        let directory = tempfile::tempdir().unwrap();
        let peer = DeviceIdentity::generate();
        let proof = Announce::new_with_account(&peer, &Account::generate(), "Peer", 9);
        let (node, _, _) = super::super::super::test_support::node_with_files(
            directory.path(),
            DeviceIdentity::generate(),
            Account::generate(),
            &proof,
        );
        let conversation = ConversationId::new([195; 32]);
        let genesis = Event::new(
            &node.identity,
            conversation,
            1,
            vec![],
            1,
            0,
            EventKind::MembershipChange,
            ChannelMeta {
                name: "capability".into(),
                members: vec![node.identity.public(), peer.public()],
                epoch: 0,
                owner: node.user_id(),
            }
            .encode(),
        );
        let rejected = Event::new(
            &node.identity,
            conversation,
            2,
            vec![genesis.id],
            2,
            0,
            EventKind::ChannelAccountAuthority,
            b"invalid account authority".to_vec(),
        );
        for event in [&genesis, &rejected] {
            node.log
                .lock()
                .unwrap()
                .append_durable(event.clone())
                .unwrap();
        }
        let owner = node.sync_store(&peer.public());
        let store = owner.lock().unwrap();
        let view = open_prepared(&store, &conversation);
        let metadata = NetworkSyncStore::metadata(&*store, &view).unwrap();
        assert!(
            !metadata.channel_v2
                && !metadata.channel_v3
                && !metadata.channel_v4
                && !metadata.channel_v5
        );
        let valid = Event::new(
            &node.identity,
            conversation,
            3,
            vec![genesis.id],
            3,
            0,
            EventKind::ChannelReplica,
            vec![1],
        );
        node.log.lock().unwrap().append_durable(valid).unwrap();
        assert!(
            matches!(
                NetworkSyncStore::validate_view(&*store, &view),
                Err(LogError::StaleCursor)
            ),
            "new authorized capability must invalidate the V1 view even when raw metadata already contains rejected V4"
        );
    }
}

#[cfg(test)]
mod control_publication_tests {
    use super::*;
    use crate::{
        discovery::Announce,
        identity::{account::Account, device::DeviceIdentity},
    };

    #[test]
    fn participant_network_control_publication_invalidates_view_opened_after_privacy_bump() {
        let directory = tempfile::tempdir().unwrap();
        let peer = DeviceIdentity::generate();
        let peer_account = Account::generate();
        let proof = Announce::new_with_account(&peer, &peer_account, "Peer", 9);
        let (node, _, _) = super::super::super::test_support::node_with_files(
            directory.path(),
            DeviceIdentity::generate(),
            Account::generate(),
            &proof,
        );
        let original_conversation = super::super::super::conversation::dm_conversation_id(
            &node.identity.public(),
            &peer.public(),
        );
        let original = Event::new(
            &peer,
            original_conversation,
            1,
            vec![],
            1,
            1,
            EventKind::Message,
            vec![1],
        );
        let accepted = super::super::super::received_log::ReceivedEntry {
            conversation: original_conversation,
            event_id: original.id,
            wall_clock: original.wall_clock,
            from: peer.public().user_id(),
            plaintext: b"accepted message".to_vec(),
        };
        let payload = super::super::super::delivery_receipt::ReceiptPayload::prepare(
            &node.identity.public(),
            &node.account_id(),
            &proof,
            &original,
            &accepted,
            2,
        )
        .unwrap();
        let conversation = payload.conversation();
        let receipt = Event::new(
            &node.identity,
            conversation,
            1,
            vec![],
            1,
            2,
            EventKind::Message,
            payload.seal(&node.identity).unwrap(),
        );
        node.log
            .lock()
            .unwrap()
            .append_durable(receipt.clone())
            .unwrap();
        let binding = super::super::super::delivery_store::ControlBinding {
            device: peer.public(),
            account: Some(peer_account.account_id()),
        };
        node.delivery_control_ids.lock().unwrap().insert(
            &node.identity.public(),
            receipt.id,
            binding.clone(),
        );
        // Pause cancellation at its real publication window: the generation is
        // already new, while the previously authorized control map is visible.
        node.privacy.generation.fetch_add(1, Ordering::SeqCst);
        let owner = node.sync_store(&peer.public());
        let store = owner.lock().unwrap();
        let view = open_prepared(&store, &conversation);
        let read_counts = || {
            node.log
                .lock()
                .unwrap()
                .repository()
                .unwrap()
                .body_read_counts()
        };
        let before = read_counts();
        NetworkSyncStore::validate_view(&*store, &view).unwrap();
        let have = NetworkSyncStore::have_page(
            &*store,
            &view,
            None,
            IdPageBudget {
                ids: 1,
                examined: 1,
            },
        )
        .unwrap();
        assert_eq!(have.items, vec![receipt.id]);
        assert_eq!(
            read_counts(),
            before,
            "unchanged control checks must not scan history"
        );
        let generation = node.privacy.generation.load(Ordering::SeqCst);
        let source = node
            .log
            .lock()
            .unwrap()
            .repository()
            .unwrap()
            .source_revision()
            .unwrap();
        node.delivery_control_ids
            .lock()
            .unwrap()
            .replace(Default::default());
        assert_eq!(node.privacy.generation.load(Ordering::SeqCst), generation);
        assert_eq!(
            node.log
                .lock()
                .unwrap()
                .repository()
                .unwrap()
                .source_revision()
                .unwrap(),
            source
        );
        assert!(
            matches!(
                NetworkSyncStore::validate_view(&*store, &view),
                Err(LogError::StaleCursor)
            ),
            "control publication after view capture must revoke the old SQL selection"
        );
        assert!(
            matches!(
                NetworkSyncStore::export_page(
                    &*store,
                    &view,
                    &HashSet::new(),
                    None,
                    ExportPageBudget {
                        examined: 1,
                        events: 1,
                        encoded_bytes: 65536,
                        allocated_bytes: 262144
                    }
                ),
                Err(LogError::StaleCursor)
            ),
            "erased control must not leave the old selection"
        );
        drop(view);
        let empty = open_prepared(&store, &conversation);
        assert_eq!(
            NetworkSyncStore::metadata(&*store, &empty).unwrap().count,
            0
        );
        // A different conversation has no use for this control binding.
        let unrelated = open_prepared(&store, &original_conversation);
        let preparing = NetworkSyncStore::open_view(&*store, &original_conversation).unwrap();
        let before = store
            .history_sync_stamp(&original_conversation)
            .unwrap()
            .unwrap();
        // Recovery publishes an individual binding without rewriting event source.
        node.delivery_control_ids.lock().unwrap().insert(
            &node.identity.public(),
            receipt.id,
            binding,
        );
        assert!(matches!(
            NetworkSyncStore::validate_view(&*store, &empty),
            Err(LogError::StaleCursor)
        ));
        NetworkSyncStore::validate_view(&*store, &unrelated).unwrap();
        NetworkSyncStore::validate_view(&*store, &preparing).unwrap();
        assert_ne!(
            store
                .history_sync_stamp(&original_conversation)
                .unwrap()
                .unwrap(),
            before,
            "persistent history certificates keep the full control revision"
        );
        node.delivery_control_ids
            .lock()
            .unwrap()
            .replace(Default::default());
        assert!(matches!(
            NetworkSyncStore::validate_view(&*store, &unrelated),
            Err(LogError::StaleCursor)
        ));
    }
    #[tokio::test]
    async fn participant_probe_metadata_rejects_cold_and_appended_finite_views() {
        let directory = tempfile::tempdir().unwrap();
        let peer = DeviceIdentity::generate();
        let proof = Announce::new_with_account(&peer, &Account::generate(), "Peer", 9);
        let (node, _, _) = super::super::super::test_support::node_with_files(
            directory.path(),
            DeviceIdentity::generate(),
            Account::generate(),
            &proof,
        );
        node.cached_peer_snapshot_async().await.unwrap();
        let conversation = super::super::super::conversation::dm_conversation_id(
            &node.identity.public(),
            &peer.public(),
        );
        let append = |seq| {
            node.log
                .lock()
                .unwrap()
                .append_durable(Event::new(
                    &node.identity,
                    conversation,
                    seq,
                    vec![],
                    seq,
                    0,
                    EventKind::Message,
                    vec![1],
                ))
                .unwrap();
        };
        append(1);
        // Model a legitimate pre-existing backfill backlog even when the fresh
        // fixture's insert trigger already advanced its initially empty index.
        node.storage
            .database()
            .transaction(|connection| {
                connection.execute("UPDATE participant_kind_scan SET ordinal=-1", [])?;
                Ok(())
            })
            .unwrap();
        let owner = node.sync_store(&peer.public());
        let store = owner.lock().unwrap();
        let before = READ_GUARDS.get();
        let stamps = HISTORY_STAMPS.get();
        for _ in 0..8 {
            assert!(
                NetworkSyncStore::probe_metadata(&*store, &conversation)
                    .unwrap()
                    .is_none()
            );
        }
        assert_eq!(READ_GUARDS.get(), before);
        assert_eq!(HISTORY_STAMPS.get(), stamps);
        let cold = open_prepared(&store, &conversation);
        assert!(
            cold.metadata_stamp.is_none(),
            "fixture must start without raw-kind evidence"
        );
        assert!(!NetworkSyncStore::reusable_view(&*store, &cold).unwrap());
        assert_eq!(NetworkSyncStore::metadata(&*store, &cold).unwrap().count, 1);
        assert!(
            NetworkSyncStore::probe_metadata(&*store, &conversation)
                .unwrap()
                .is_none(),
            "finishing preparation must never upgrade an initially cold stamp"
        );
        drop(cold);

        // Finish A without publishing metadata. An append before the first
        // preparation turn may fail closed when its newer order exceeds A's
        // cutoff; that existing contract is separate from cache publication.
        let finite = open_prepared(&store, &conversation);
        assert!(finite.metadata_stamp.is_some());
        assert!(NetworkSyncStore::reusable_view(&*store, &finite).unwrap());
        append(2);
        assert!(!NetworkSyncStore::reusable_view(&*store, &finite).unwrap());
        assert_eq!(
            NetworkSyncStore::metadata(&*store, &finite).unwrap().count,
            1
        );
        assert!(
            NetworkSyncStore::probe_metadata(&*store, &conversation)
                .unwrap()
                .is_none(),
            "an old finite cutoff cannot acquire the current appended history stamp"
        );
        let current = open_prepared(&store, &conversation);
        assert_eq!(
            NetworkSyncStore::metadata(&*store, &current).unwrap().count,
            2
        );
        // Each return validates the view. Only the test diagnostic takes
        // a stamp, with no second stamp to insert an already cached entry.
        let (stamps, checks) = store.qualification_counts();
        for _ in 0..8 {
            assert_eq!(
                NetworkSyncStore::metadata(&*store, &current).unwrap().count,
                2
            );
        }
        assert_eq!(store.qualification_counts(), (stamps + 8, checks + 8));
        use crate::storage::database::observations::READ_GUARDS;
        let before = READ_GUARDS.get();
        let stamps = HISTORY_STAMPS.get();
        for _ in 0..8 {
            assert_eq!(
                NetworkSyncStore::probe_metadata(&*store, &conversation)
                    .unwrap()
                    .unwrap()
                    .count,
                2
            );
        }
        assert_eq!(READ_GUARDS.get() - before, 16);
        assert_eq!(HISTORY_STAMPS.get() - stamps, 8);
        append(3);
        assert_eq!(
            NetworkSyncStore::metadata(&*store, &current).unwrap().count,
            2,
            "the cached entry cannot upgrade an older finite view"
        );
        assert!(
            NetworkSyncStore::probe_metadata(&*store, &conversation)
                .unwrap()
                .is_none()
        );
    }

    #[tokio::test]
    async fn participant_probe_metadata_scopes_full_peer_direction_controls_and_deletion() {
        let directory = tempfile::tempdir().unwrap();
        let peer = DeviceIdentity::generate();
        let proof = Announce::new_with_account(&peer, &Account::generate(), "Peer", 9);
        let (node, _, _) = super::super::super::test_support::node_with_files(
            directory.path(),
            DeviceIdentity::generate(),
            Account::generate(),
            &proof,
        );
        node.cached_peer_snapshot_async().await.unwrap();
        let conversation = super::super::super::conversation::dm_conversation_id(
            &node.identity.public(),
            &peer.public(),
        );
        node.log
            .lock()
            .unwrap()
            .append_durable(Event::new(
                &node.identity,
                conversation,
                1,
                vec![],
                1,
                0,
                EventKind::Message,
                vec![1],
            ))
            .unwrap();
        let owner = node.sync_store(&peer.public());
        let store = owner.lock().unwrap();
        drop(open_prepared(&store, &conversation)); // settle the initially cold index
        let ready = open_prepared(&store, &conversation);
        NetworkSyncStore::metadata(&*store, &ready).unwrap();
        assert!(
            NetworkSyncStore::probe_metadata(&*store, &conversation)
                .unwrap()
                .is_some()
        );
        let mut other_transport = peer.public();
        other_transport.x25519_pub = DeviceIdentity::generate().public().x25519_pub;
        let prior = HISTORY_STAMPS.get();
        for other in [other_transport, DeviceIdentity::generate().public()] {
            assert!(
                NetworkSyncStore::probe_metadata(
                    &*node.sync_store(&other).lock().unwrap(),
                    &conversation
                )
                .unwrap()
                .is_none(),
                "both peer keys must qualify the scalar cache"
            );
        }
        for inbound in [
            node.serve_sync_store(&peer.public()),
            node.pull_sync_store(&peer.public()),
        ] {
            assert!(
                NetworkSyncStore::probe_metadata(&*inbound.lock().unwrap(), &conversation)
                    .unwrap()
                    .is_none(),
                "inbound and pull-only stores have separate authority"
            );
        }
        assert_eq!(HISTORY_STAMPS.get(), prior, "no candidate in those scopes");
        let control = Event::new(
            &node.identity,
            ConversationId::new([217; 32]),
            1,
            vec![],
            1,
            0,
            EventKind::ChannelReplica,
            vec![0],
        );
        node.log.lock().unwrap().append_durable(control).unwrap();
        assert!(
            NetworkSyncStore::probe_metadata(&*store, &conversation)
                .unwrap()
                .is_none(),
            "even a rejected raw control invalidates qualified metadata"
        );
        let refreshed = open_prepared(&store, &conversation);
        NetworkSyncStore::metadata(&*store, &refreshed).unwrap();
        assert!(
            NetworkSyncStore::probe_metadata(&*store, &conversation)
                .unwrap()
                .is_some()
        );
        // The fixture has retained ciphertext but no plaintext sidecars. A
        // no-op presentation clear must not impersonate an authority change.
        assert_eq!(node.clear_conversation(conversation).unwrap(), 0);
        assert!(
            NetworkSyncStore::probe_metadata(&*store, &conversation)
                .unwrap()
                .is_some(),
            "unchanged history must preserve qualified inventory"
        );
        assert_eq!(
            node.log
                .lock()
                .unwrap()
                .drop_conversation(&conversation)
                .unwrap(),
            1
        );
        assert!(
            NetworkSyncStore::probe_metadata(&*store, &conversation)
                .unwrap()
                .is_none(),
            "actual retained-history deletion must invalidate previously qualified inventory"
        );
    }

    #[test]
    fn participant_probe_metadata_shares_legacy_fifo_bound_without_touching_hits() {
        use super::super::super::channel_projection_cache::{
            ChannelProjectionCache, ProjectionKey, ProjectionMetadata,
        };
        let mut cache = ChannelProjectionCache::default();
        let own = DeviceIdentity::generate().public();
        let peer = DeviceIdentity::generate().public();
        let key = |index| ProjectionKey {
            conversation: ConversationId::new([index; 32]),
            raw: ([0; 32], 0),
            peer: peer.clone(),
            own: own.clone(),
            own_account: "owner".into(),
            established: None,
            privacy_generation: 0,
            privacy_configured: false,
            inbound: false,
            sharing: false,
        };
        let legacy = ProjectionMetadata {
            fingerprint: [0; 32],
            len: 0,
            requires_v2: false,
            requires_v3: false,
            requires_v4: false,
            requires_v5: false,
        };
        for index in 0..64 {
            cache.insert(key(index), legacy);
        }
        let metadata = SyncMetadata {
            fingerprint: Some([1; 32]),
            count: 1,
            ..Default::default()
        };
        for index in 0..64 {
            cache.insert_paged(
                None,
                HistorySyncStamp {
                    fingerprint: [index; 32],
                },
                metadata,
            );
        }
        assert_eq!(cache.len(), 128);
        let oldest = HistorySyncStamp {
            fingerprint: [0; 32],
        };
        for _ in 0..3 {
            assert!(cache.get(&key(0)).is_some());
            assert!(cache.get_paged(&oldest).is_some());
        }
        cache.insert_paged(
            None,
            HistorySyncStamp {
                fingerprint: [64; 32],
            },
            metadata,
        );
        assert_eq!(cache.len(), 128);
        assert!(
            cache.get(&key(0)).is_none(),
            "reads must not change FIFO eviction"
        );
        assert!(cache.get_paged(&oldest).is_some());
        for index in 65..128 {
            cache.insert_paged(
                None,
                HistorySyncStamp {
                    fingerprint: [index; 32],
                },
                metadata,
            );
        }
        cache.insert_paged(
            None,
            HistorySyncStamp {
                fingerprint: [128; 32],
            },
            metadata,
        );
        assert_eq!(cache.len(), 128);
        assert!(cache.get_paged(&oldest).is_none());
        cache.insert_paged(
            None,
            HistorySyncStamp {
                fingerprint: [129; 32],
            },
            SyncMetadata::default(),
        );
        assert_eq!(cache.len(), 128);
        assert!(
            cache
                .get_paged(&HistorySyncStamp {
                    fingerprint: [129; 32]
                })
                .is_none(),
            "history-only metadata without a fingerprint cannot enter the cache"
        );
    }

    #[test]
    fn participant_probe_metadata_replaces_superseded_scoped_revisions() {
        use super::super::super::channel_projection_cache::{
            ChannelProjectionCache, PagedProjectionScope, PullComparisonScope,
        };
        let own = DeviceIdentity::generate().public();
        let peer = DeviceIdentity::generate().public();
        let scope = |inbound| PagedProjectionScope {
            principal: PullComparisonScope {
                peer: peer.clone(),
                own: own.clone(),
                own_account: "local".into(),
                conversation: ConversationId::new([1; 32]),
            },
            inbound,
            pull_only: false,
        };
        let stamp = |revision| HistorySyncStamp {
            fingerprint: [revision; 32],
        };
        let metadata = SyncMetadata {
            fingerprint: Some([3; 32]),
            ..Default::default()
        };
        let mut cache = ChannelProjectionCache::default();
        cache.insert_paged(Some(scope(true)), stamp(0), metadata);
        for revision in 1..=200 {
            assert!(!cache.insert_paged(Some(scope(false)), stamp(revision), metadata));
        }
        assert_eq!(cache.len(), 2);
        assert!(cache.get_paged(&stamp(0)).is_some());
        assert!(cache.get_paged(&stamp(1)).is_none());
        assert!(cache.get_paged(&stamp(200)).is_some());
        // A probe can wait for live authority while a concurrent publisher
        // replaces the same scope. Refresh may not roll that publisher back.
        let (previous, _) = cache.paged_candidate(&scope(false)).unwrap();
        cache.insert_paged(Some(scope(false)), stamp(201), metadata);
        cache.refresh_paged(&scope(false), &previous, stamp(202).into());
        assert!(cache.get_paged(&stamp(201)).is_some());
        assert!(cache.get_paged(&stamp(202)).is_none());
        assert_eq!(cache.len(), 2);
    }

    /// Exercise fresh store wrappers on both sides of an authenticated equal-FP
    /// exchange. Only scalar metadata can survive between these independent views.
    #[tokio::test]
    async fn participant_probe_metadata_loopback_reuses_without_selection_commits() {
        use crate::{
            node::session::{Served, request_round_paged, serve_one_paged},
            transport::SecureChannel,
        };
        for history in [32, 128] {
            let left_dir = tempfile::tempdir().unwrap();
            let right_dir = tempfile::tempdir().unwrap();
            let left_identity = DeviceIdentity::generate();
            let right_identity = DeviceIdentity::generate();
            let left_account = Account::generate();
            let right_account = Account::generate();
            let left_proof = Announce::new_with_account(&left_identity, &left_account, "Left", 9);
            let right_proof =
                Announce::new_with_account(&right_identity, &right_account, "Right", 9);
            let (left, _, _) = super::super::super::test_support::node_with_files(
                left_dir.path(),
                left_identity,
                left_account,
                &right_proof,
            );
            let (right, _, _) = super::super::super::test_support::node_with_files(
                right_dir.path(),
                right_identity,
                right_account,
                &left_proof,
            );
            left.cached_peer_snapshot_async().await.unwrap();
            right.cached_peer_snapshot_async().await.unwrap();
            let conversation = super::super::super::conversation::dm_conversation_id(
                &left.identity.public(),
                &right.identity.public(),
            );
            let append_shared = |seq| {
                let event = Event::new(
                    &left.identity,
                    conversation,
                    seq,
                    vec![],
                    seq,
                    0,
                    EventKind::Message,
                    vec![7; 128],
                );
                for node in [&left, &right] {
                    node.log
                        .lock()
                        .unwrap()
                        .append_durable(event.clone())
                        .unwrap();
                }
            };
            for seq in 1..=history {
                append_shared(seq);
            }
            // A cold raw-kind index deliberately cannot qualify a reusable stamp.
            let settle = || {
                for node in [&left, &right] {
                    while !node
                        .log
                        .lock()
                        .unwrap()
                        .repository()
                        .unwrap()
                        .prepare_kind_metadata_step(PreparationBudget::default())
                        .unwrap()
                        .ready
                    {}
                }
            };
            settle();
            let commits = || {
                (
                    left.storage.database().successful_write_commits(),
                    right.storage.database().successful_write_commits(),
                )
            };
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let server_node = right.clone();
            let remote = left.identity.public();
            let (served, mut completed) = tokio::sync::mpsc::unbounded_channel();
            let task = tokio::spawn(async move {
                let (server, _) = listener.accept().await.unwrap();
                let mut channel = SecureChannel::accept(server, &server_node.identity)
                    .await
                    .unwrap();
                loop {
                    // No selection or per-GuardedSyncStore cache crosses a round.
                    let store = server_node.serve_sync_store(&remote);
                    if matches!(
                        serve_one_paged(&mut channel, &store).await.unwrap(),
                        Served::Closed
                    ) {
                        break;
                    }
                    // The probe view's destructor has completed before baseline reads.
                    served.send(()).unwrap();
                }
            });
            let client = tokio::net::TcpStream::connect(address).await.unwrap();
            let mut channel =
                SecureChannel::connect(client, &left.identity, Some(&right.identity.public()))
                    .await
                    .unwrap();
            for phase in 0..3 {
                if phase == 1 {
                    append_shared(history + 1);
                    settle();
                } else if phase == 2 {
                    // Revocation generation changes invalidate even equal inventory.
                    for node in [&left, &right] {
                        node.privacy.generation.fetch_add(1, Ordering::SeqCst);
                    }
                }
                let before = commits();
                request_round_paged(
                    &mut channel,
                    &left.sync_store(&right.identity.public()),
                    conversation,
                )
                .await
                .unwrap();
                completed.recv().await.unwrap();
                let warmed = commits();
                assert!(
                    warmed.0 > before.0 && warmed.1 > before.1,
                    "new exact scope must prepare on both participants, history={history}, phase={phase}"
                );
                for _ in 0..2 {
                    request_round_paged(
                        &mut channel,
                        &left.sync_store(&right.identity.public()),
                        conversation,
                    )
                    .await
                    .unwrap();
                    completed.recv().await.unwrap();
                    assert_eq!(
                        commits(),
                        warmed,
                        "quiet equal-fingerprint probes must not rebuild selections, history={history}, phase={phase}"
                    );
                }
            }
            drop(channel);
            task.await.unwrap();
        }
    }

    #[tokio::test]
    async fn participant_empty_range_does_not_defer_zero_work_export_phases() {
        use crate::eventlog::sync::range::RangeProgress;
        let directory = tempfile::tempdir().unwrap();
        let peer = DeviceIdentity::generate();
        let proof = Announce::new_with_account(&peer, &Account::generate(), "Peer", 9);
        let (node, _, _) = super::super::super::test_support::node_with_files(
            directory.path(),
            DeviceIdentity::generate(),
            Account::generate(),
            &proof,
        );
        let conversation = super::super::super::conversation::dm_conversation_id(
            &node.identity.public(),
            &peer.public(),
        );
        let owner = node.serve_sync_store(&peer.public());
        let store = owner.lock().unwrap();
        let view = open_prepared(&store, &conversation);
        assert!(
            matches!(
                store.range_prepare(&view).unwrap(),
                RangeProgress::Ready { count: 0, .. }
            ),
            "an empty authorized range must not require network round trips for zero-work export transitions"
        );
    }

    #[tokio::test]
    async fn participant_small_dm_preparation_uses_remaining_turn_budget() {
        let directory = tempfile::tempdir().unwrap();
        let peer = DeviceIdentity::generate();
        let proof = Announce::new_with_account(&peer, &Account::generate(), "Peer", 9);
        let (node, _, _) = super::super::super::test_support::node_with_files(
            directory.path(),
            DeviceIdentity::generate(),
            Account::generate(),
            &proof,
        );
        let conversation = super::super::super::conversation::dm_conversation_id(
            &node.identity.public(),
            &peer.public(),
        );
        node.log
            .lock()
            .unwrap()
            .append_durable(Event::new(
                &peer,
                conversation,
                1,
                vec![],
                1,
                0,
                EventKind::Message,
                vec![7],
            ))
            .unwrap();
        let owner = node.serve_sync_store(&peer.public());
        let store = owner.lock().unwrap();
        let view = NetworkSyncStore::open_view(&*store, &conversation).unwrap();
        let budget = PreparationBudget::default();
        let mut ready = false;
        for _ in 0..2 {
            let step = NetworkSyncStore::prepare_view_step(&*store, &view, budget).unwrap();
            assert!(
                step.rows <= budget.rows
                    && step.edges <= budget.edges
                    && step.bytes <= budget.bytes,
                "phase coalescing must preserve the existing complete turn allowance"
            );
            if step.ready {
                ready = true;
                break;
            }
        }
        assert!(
            ready,
            "one small DM should finish within two original-budget turns, not one turn per setup phase"
        );
        assert_eq!(NetworkSyncStore::metadata(&*store, &view).unwrap().count, 1);
    }

    #[tokio::test]
    async fn participant_durable_have_stale_derived_cache_is_a_miss() {
        let directory = tempfile::tempdir().unwrap();
        let peer = DeviceIdentity::generate();
        let proof = Announce::new_with_account(&peer, &Account::generate(), "Peer", 9);
        let (node, _, _) = super::super::super::test_support::node_with_files(
            directory.path(),
            DeviceIdentity::generate(),
            Account::generate(),
            &proof,
        );
        node.cached_peer_snapshot_async().await.unwrap();
        let scope = super::super::super::conversation::dm_conversation_id(
            &node.identity.public(),
            &peer.public(),
        );
        let event = Event::new(&peer, scope, 1, vec![], 1, 0, EventKind::Message, vec![7]);
        let id = event.id;
        node.log.lock().unwrap().append_durable(event).unwrap();
        let owner = node.serve_sync_store(&peer.public());
        let mut store = owner.lock().unwrap();
        NetworkSyncStore::bind_session_peer(&mut *store, &peer.public());
        let view = open_prepared(&store, &scope);
        assert!(
            NetworkSyncStore::retain_custody_view(&mut *store, view)
                .unwrap()
                .is_none()
        );
        // Derived SQL selections may retire independently of durable messages.
        // An expired cached handle must reopen with fresh authority, not close
        // the authenticated request or invent a negative custody observation.
        node.storage
            .database()
            .selection_work_transaction(|c| {
                c.execute(
                    "UPDATE participant_work.participant_sync_views SET retired=1 WHERE retired=0",
                    [],
                )?;
                Ok(())
            })
            .unwrap();
        assert!(
            NetworkSyncStore::take_custody_view(&mut *store, &scope)
                .unwrap()
                .is_none(),
            "a stale derived handle must be classified as a cache miss"
        );
        let view = open_prepared(&store, &scope);
        assert!(NetworkSyncStore::durable_have_in_view(&*store, &view, &scope, &id).unwrap());
    }

    #[tokio::test]
    async fn participant_durable_have_connection_reuses_selection_and_rechecks_authority() {
        use crate::{
            node::session::{Served, request_durable_have, serve_one_paged},
            transport::SecureChannel,
        };
        async fn query(
            channel: &mut SecureChannel<tokio::net::TcpStream>,
            completed: &mut tokio::sync::mpsc::UnboundedReceiver<()>,
            conversation: ConversationId,
            event: EventId,
        ) -> bool {
            let result = tokio::time::timeout(
                std::time::Duration::from_secs(10),
                request_durable_have(channel, conversation, event),
            )
            .await
            .expect("custody request stalled")
            .unwrap();
            tokio::time::timeout(std::time::Duration::from_secs(10), completed.recv())
                .await
                .expect("serving completion stalled")
                .expect("server exited");
            result
        }
        let directory = tempfile::tempdir().unwrap();
        let peer = DeviceIdentity::generate();
        let peer_account = Account::generate();
        let proof = Announce::new_with_account(&peer, &peer_account, "Peer", 9);
        let (node, _, _) = super::super::super::test_support::node_with_files(
            directory.path(),
            DeviceIdentity::generate(),
            Account::generate(),
            &proof,
        );
        node.configure_privacy(
            directory.path(),
            "pw",
            &node.own_group_proof(),
            std::sync::Arc::new(crate::discovery::DiscoveryVisibility::new(true)),
        )
        .unwrap();
        node.privacy
            .state
            .write()
            .unwrap()
            .as_mut()
            .unwrap()
            .proofs
            .record(&proof)
            .unwrap();
        node.set_allowed(&peer_account.account_id(), true)
            .await
            .unwrap();
        node.set_invisible(true).await.unwrap();
        let conversation = super::super::super::conversation::dm_conversation_id(
            &node.identity.public(),
            &peer.public(),
        );
        let append = |conversation, seq| {
            let event = Event::new(
                &node.identity,
                conversation,
                seq,
                vec![],
                seq,
                0,
                EventKind::Message,
                // Exercise both short prefix checks and header-only rows
                // on the private serving path, including requalification.
                vec![7; if seq % 16 < 10 { 128 } else { 2048 }],
            );
            let id = event.id;
            node.log.lock().unwrap().append_durable(event).unwrap();
            id
        };
        let mut selected = None;
        for seq in 1..=128 {
            selected = Some(append(conversation, seq));
        }
        let selected = selected.unwrap();
        let missing = EventId::new([93; 32]);
        let counters = || {
            (
                node.storage
                    .database()
                    .read(|c| Ok(c.total_changes()))
                    .unwrap(),
                node.storage.database().successful_write_commits(),
                node.log
                    .lock()
                    .unwrap()
                    .repository()
                    .unwrap()
                    .body_read_counts(),
            )
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server_node = node.clone();
        let remote = peer.public();
        let (served, mut completed) = tokio::sync::mpsc::unbounded_channel();
        let task = tokio::spawn(async move {
            let (server, _) = listener.accept().await.unwrap();
            let mut channel = SecureChannel::accept(server, &server_node.identity)
                .await
                .unwrap();
            // Production owns one store for the lifetime of this connection.
            let store = server_node.serve_sync_store(&remote);
            loop {
                if matches!(
                    serve_one_paged(&mut channel, &store).await.unwrap(),
                    Served::Closed
                ) {
                    break;
                }
                served.send(()).unwrap();
            }
        });
        let client = tokio::net::TcpStream::connect(address).await.unwrap();
        let mut channel = SecureChannel::connect(client, &peer, Some(&node.identity.public()))
            .await
            .unwrap();
        // First preparation may have an unqualified cold metadata stamp.
        for _ in 0..3 {
            assert!(query(&mut channel, &mut completed, conversation, selected).await);
        }
        let warm = counters();
        for _ in 0..3 {
            assert!(query(&mut channel, &mut completed, conversation, selected).await);
            assert!(!query(&mut channel, &mut completed, conversation, missing).await);
        }
        assert_eq!(
            counters(),
            warm,
            "warm present/missing custody requests must not rewrite selections or read historical bodies"
        );

        append(ConversationId::new([203; 32]), 1);
        let unrelated = counters();
        assert!(query(&mut channel, &mut completed, conversation, selected).await);
        assert_eq!(
            counters(),
            unrelated,
            "unrelated ordinary append must retain custody preparation"
        );

        let tail = append(conversation, 129);
        let changed = counters();
        assert!(
            query(&mut channel, &mut completed, conversation, tail).await,
            "newly appended retained events must not be hidden by the old finite selection"
        );
        let prepared = counters();
        assert!(
            prepared.0 > changed.0 && prepared.1 > changed.1,
            "changed conversation must prepare a current authorization selection"
        );
        for _ in 0..3 {
            assert!(query(&mut channel, &mut completed, conversation, tail).await);
        }
        assert_eq!(
            counters(),
            prepared,
            "refreshed custody preparation must become quiet again"
        );

        node.set_allowed(&peer_account.account_id(), false)
            .await
            .unwrap();
        assert!(
            !query(&mut channel, &mut completed, conversation, selected).await,
            "warm positive custody must not outlive current peer authority"
        );
        drop(channel);
        tokio::time::timeout(std::time::Duration::from_secs(10), task)
            .await
            .expect("connection owner failed to retire")
            .unwrap();
        let retirement = node
            .retire_prepared_sync_views()
            .expect("cached selection retirement");
        retirement.await.unwrap();
        node.runtime_work.drain().await;
        let active: i64 = node
            .storage
            .database()
            .read(|c| {
                Ok(c.query_row(
                    "SELECT count(*) FROM participant_work.participant_sync_views WHERE retired=0",
                    [],
                    |r| r.get(0),
                )?)
            })
            .unwrap();
        assert_eq!(
            active, 0,
            "retired node cache must release its selection leases"
        );
    }

    #[tokio::test]
    async fn participant_durable_have_request_uses_no_historical_bodies() {
        use crate::{
            node::session::{request_durable_have, serve_one_paged},
            transport::SecureChannel,
        };
        let directory = tempfile::tempdir().unwrap();
        let peer = DeviceIdentity::generate();
        let proof = Announce::new_with_account(&peer, &Account::generate(), "Peer", 9);
        let (node, _, _) = super::super::super::test_support::node_with_files(
            directory.path(),
            DeviceIdentity::generate(),
            Account::generate(),
            &proof,
        );
        let conversation = super::super::super::conversation::dm_conversation_id(
            &node.identity.public(),
            &peer.public(),
        );
        let mut selected = None;
        for seq in 1..=128 {
            let event = Event::new(
                &node.identity,
                conversation,
                seq,
                vec![],
                seq,
                0,
                EventKind::Message,
                vec![7; 2048],
            );
            selected = Some(event.id);
            node.log.lock().unwrap().append_durable(event).unwrap();
        }
        let before = node
            .log
            .lock()
            .unwrap()
            .repository()
            .unwrap()
            .body_read_counts();
        let (client, server) = tokio::io::duplex(65536);
        let server_node = node.clone();
        let remote = peer.public();
        let task = tokio::spawn(async move {
            let mut channel = SecureChannel::accept(server, &server_node.identity)
                .await
                .unwrap();
            let store = server_node.sync_store(&remote);
            for _ in 0..2 {
                serve_one_paged(&mut channel, &store).await.unwrap();
            }
        });
        let mut channel = SecureChannel::connect(client, &peer, Some(&node.identity.public()))
            .await
            .unwrap();
        assert!(
            request_durable_have(&mut channel, conversation, selected.unwrap())
                .await
                .unwrap()
        );
        assert!(
            !request_durable_have(&mut channel, conversation, EventId::new([93; 32]))
                .await
                .unwrap()
        );
        task.await.unwrap();
        assert_eq!(
            node.log
                .lock()
                .unwrap()
                .repository()
                .unwrap()
                .body_read_counts(),
            before,
            "a selected custody probe must not decode retained history"
        );
    }

    #[tokio::test]
    async fn guarded_pull_only_remote_subset_scope_pending_owner_guards() {
        let directory = tempfile::tempdir().unwrap();
        let peer = DeviceIdentity::generate();
        let proof = Announce::new_with_account(&peer, &Account::generate(), "Peer", 9);
        let (node, _, _) = super::super::super::test_support::node_with_files(
            directory.path(),
            DeviceIdentity::generate(),
            Account::generate(),
            &proof,
        );
        node.cached_peer_snapshot_async().await.unwrap();
        let conversation = super::super::super::conversation::dm_conversation_id(
            &node.identity.public(),
            &peer.public(),
        );
        let event = Event::new(
            &node.identity,
            conversation,
            1,
            vec![],
            1,
            0,
            EventKind::Message,
            vec![1],
        );
        node.log
            .lock()
            .unwrap()
            .append_durable(event.clone())
            .unwrap();
        let owner = node.pull_sync_store(&peer.public());
        let mut store = owner.lock().unwrap();
        let view = open_prepared(&store, &conversation);
        assert!(
            store.quiet_comparison_token(&view).unwrap().is_none(),
            "unbound transport cannot enroll a runtime hint"
        );
        store.bind_session_peer(&peer.public());
        let token = store.quiet_comparison_token(&view).unwrap().unwrap();
        let hint = crate::eventlog::sync::network::QuietComparison {
            local_token: token,
            remote_fingerprint: crate::eventlog::sync::fingerprint(vec![]),
            remote_count: 0,
        };
        store.retain_quiet_comparison(&view, hint).unwrap();
        assert_eq!(store.quiet_comparison(&conversation).unwrap(), Some(hint));
        assert!(
            !NetworkSyncStore::durable_have(&*store, &conversation, &EventId::new([240; 32]))
                .unwrap(),
            "quiet scheduling cannot fabricate durable custody"
        );
        for owner in [
            node.sync_store(&peer.public()),
            node.serve_sync_store(&peer.public()),
            node.pull_sync_store(&DeviceIdentity::generate().public()),
        ] {
            let mut other = owner.lock().unwrap();
            other.bind_session_peer(&peer.public());
            assert!(
                other.quiet_comparison(&conversation).unwrap().is_none(),
                "direction/full peer/duplex scopes cannot borrow a pull hint"
            );
        }
        let mut wrong = hint;
        wrong.local_token = [239; 32];
        store.retain_quiet_comparison(&view, wrong).unwrap();
        assert_eq!(store.quiet_comparison(&conversation).unwrap(), Some(hint));
        // This creates actual duplicate retained+pending contributors. Current
        // pending later clears, but the captured view must remain ineligible.
        store.pending_channels.insert(
            conversation,
            super::super::PendingChannel {
                events: vec![event],
                ..Default::default()
            },
        );
        let pending = open_prepared(&store, &conversation);
        assert!(store.quiet_comparison_token(&pending).unwrap().is_none());
        store.pending_channels.clear();
        assert!(
            store.quiet_comparison_token(&pending).unwrap().is_none(),
            "actual captured pending contributor must exclude a hint even after live pending clears"
        );
        drop(pending);
        let upload = store.open_history_upload(&conversation).unwrap();
        super::tests::prepare_upload(&store, &upload);
        assert!(
            store
                .quiet_comparison_token(&upload.view)
                .unwrap()
                .is_none(),
            "history-only preparation cannot enroll ordinary comparison metadata"
        );
        drop(upload);
        node.log
            .lock()
            .unwrap()
            .append_durable(Event::new(
                &node.identity,
                conversation,
                2,
                vec![],
                2,
                0,
                EventKind::Message,
                vec![2],
            ))
            .unwrap();
        assert!(
            !store
                .validate_quiet_comparison(&conversation, hint)
                .unwrap()
        );
        assert!(
            store.quiet_comparison_token(&view).unwrap().is_none(),
            "finite view validity alone cannot certify an unchanged answer"
        );
        let current = open_prepared(&store, &conversation);
        let current_hint = crate::eventlog::sync::network::QuietComparison {
            local_token: store.quiet_comparison_token(&current).unwrap().unwrap(),
            ..hint
        };
        store
            .retain_quiet_comparison(&current, current_hint)
            .unwrap();
        assert_eq!(
            store.quiet_comparison(&conversation).unwrap(),
            Some(current_hint),
            "runtime closure control must start with currently qualified evidence"
        );
        node.runtime_work.close();
        assert!(store.quiet_comparison(&conversation).unwrap().is_none());
        assert!(store.quiet_comparison_token(&view).unwrap().is_none());
    }

    #[tokio::test(start_paused = true)]
    async fn guarded_pull_only_remote_subset_cache_deadline_and_shared_capacity() {
        use super::super::super::channel_projection_cache::{
            ChannelProjectionCache, ProjectionKey, ProjectionMetadata, PullComparisonScope,
        };
        let mut cache = ChannelProjectionCache::default();
        let own = DeviceIdentity::generate().public();
        let peer = DeviceIdentity::generate().public();
        let key = |tag| ProjectionKey {
            conversation: ConversationId::new([tag; 32]),
            raw: ([0; 32], 0),
            peer: peer.clone(),
            own: own.clone(),
            own_account: "owner".into(),
            established: None,
            privacy_generation: 0,
            privacy_configured: false,
            inbound: false,
            sharing: false,
        };
        let scope = |tag| PullComparisonScope {
            conversation: ConversationId::new([tag; 32]),
            peer: peer.clone(),
            own: own.clone(),
            own_account: "owner".into(),
        };
        let stamp = |tag| HistorySyncStamp {
            fingerprint: [tag; 32],
        };
        let hint = |tag| crate::eventlog::sync::network::QuietComparison {
            local_token: [tag; 32],
            remote_fingerprint: [222; 32],
            remote_count: 0,
        };
        let legacy = ProjectionMetadata {
            fingerprint: [11; 32],
            len: 0,
            requires_v2: false,
            requires_v3: false,
            requires_v4: false,
            requires_v5: false,
        };
        for tag in 0..64 {
            cache.insert(key(tag), legacy);
        }
        let metadata = SyncMetadata {
            fingerprint: Some([77; 32]),
            ..Default::default()
        };
        for tag in 64..96 {
            cache.insert_paged(None, stamp(tag), metadata);
        }
        for tag in 96..128 {
            cache.insert_pull_comparison(scope(tag), stamp(tag), hint(tag));
        }
        assert_eq!(cache.len(), 128);
        tokio::time::advance(std::time::Duration::from_secs(250)).await;
        assert_eq!(
            cache.pull_comparison(&scope(96), &stamp(96)),
            Some(hint(96))
        );
        cache.insert_pull_comparison(scope(96), stamp(96), hint(96));
        tokio::time::advance(std::time::Duration::from_secs(51)).await;
        assert!(
            cache.pull_comparison(&scope(96), &stamp(96)).is_none(),
            "hits/identical observations must not renew the original deadline"
        );
        assert_eq!(
            cache.get_paged(&stamp(64)).unwrap().fingerprint,
            Some([77; 32]),
            "remote comparison must never overwrite ordinary local fingerprint metadata"
        );
        cache.insert_pull_comparison(scope(128), stamp(128), hint(128));
        assert_eq!(cache.len(), 128);
        assert!(
            cache.get(&key(0)).is_none(),
            "new hint shares the existing FIFO quota"
        );
        assert!(cache.get(&key(1)).is_some());
    }
}
