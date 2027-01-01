//! Unfiltered repository network selectors. These are not an expiry/participant
//! policy facade; runtime owners must supply their own current authorization.
use super::metadata::{METADATA_COLUMNS, read_metadata};
use super::*;
use crate::eventlog::sync::FileConsentStatus;
use crate::eventlog::sync::network::{
    ExportPage, ExportPageBudget, IdPageBudget, NetworkSyncStore, SyncMetadata, SyncPage,
    scan_limit,
};
use std::collections::HashSet;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(super) struct Binding {
    store_uuid: [u8; 16],
    domain: EventDomainId,
    pub(super) conversation: ConversationId,
    pub(super) cutoff: i64,
    epoch: i64,
}
struct ViewValidation {
    source: CommittedSource,
    logical_job: Option<[u8; 16]>,
}

/// Only history stamps need a conversation binding alongside authority.
/// Ordinary observations and existing view validation do no extra scope work.
pub(crate) enum AuthorityRead<'a> {
    Current,
    History(&'a ConversationId),
    View(&'a NetworkView, Option<order::OrderGeneration>),
}

/// Retains the profile lease even while the owning store is unlocked/dropped.
pub(crate) struct NetworkView {
    pub(super) binding: Binding,
    pub(crate) history_binding: HistorySyncBinding,
    metadata: SyncMetadata,
    validated_source: std::sync::Mutex<Option<ViewValidation>>,
    lease: RepositoryOwner,
}
#[derive(Clone, Debug)]
pub(crate) struct HaveCursor {
    binding: Binding,
    after: i64,
    id: [u8; 32],
}
#[derive(Clone, Debug)]
pub(crate) struct ExportCursor {
    binding: Binding,
    after: i64,
    id: [u8; 32],
}
impl NetworkView {
    /// Finite commit boundary only; this marker grants no authorization.
    pub(crate) fn have_end_cursor(&self) -> HaveCursor {
        HaveCursor {
            binding: self.binding,
            after: self.binding.cutoff - 1,
            id: [255; 32],
        }
    }
    /// Rebind only an append-only boundary in the same retained source. Runtime
    /// callers additionally requalify their policy and causal-order prefix.
    pub(crate) fn extend_have_cursor(&self, old: &HaveCursor) -> Result<HaveCursor, LogError> {
        if old.binding.store_uuid != self.binding.store_uuid
            || old.binding.domain != self.binding.domain
            || old.binding.conversation != self.binding.conversation
            || old.binding.epoch != self.binding.epoch
            || old.binding.cutoff > self.binding.cutoff
            || old.after != old.binding.cutoff - 1
            || old.id != [255; 32]
        {
            return Err(LogError::StaleCursor);
        }
        Ok(HaveCursor {
            binding: self.binding,
            after: old.after,
            id: old.id,
        })
    }
}
// Index shape is part of this owner: no ID-order postfilter, sorting or temp keyset.
const SELECT_COMMIT_IDS: &str = "SELECT commit_ordinal,id FROM retained_events INDEXED BY retained_events_commit WHERE domain=?1 AND conversation=?2 AND commit_ordinal>=?3 AND commit_ordinal<?4 AND (commit_ordinal,id)>(?5,?6) ORDER BY commit_ordinal,id LIMIT ?7";

/// Exact scalar source identity for a local history observation. Absence is
/// distinct from an existing empty or retiring conversation.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct HistorySyncBinding {
    store_uuid: [u8; 16],
    domain: [u8; 16],
    conversation: ConversationId,
    scope: Option<(i64, i64, i64)>,
}

impl HistorySyncBinding {
    /// A freshly staged conversation has exactly one committed revision per
    /// append and has never undergone retirement or destructive maintenance.
    pub(crate) fn fresh_appends(&self, count: u64) -> bool {
        self.scope.is_some_and(|(revision, epoch, lifecycle)| {
            epoch == 0 && lifecycle == 0 && u64::try_from(revision) == Ok(count)
        })
    }
}

impl EventRepository {
    /// Physical changes to this scope invalidate a pending dependency repair.
    /// Ordinary appends and compaction in other conversations leave it usable.
    pub(crate) fn conversation_destructive_epoch(
        &self,
        conversation: &ConversationId,
    ) -> Result<i64, LogError> {
        self.database
            .read(|c| self.network_epoch_on(c, conversation))
    }

    pub(crate) fn history_sync_binding(
        &self,
        conversation: &ConversationId,
    ) -> Result<HistorySyncBinding, LogError> {
        self.database
            .read(|c| self.cached_history_binding_on(c, conversation, self.committed_source_on(c)?))
    }

    // The caller supplies the committed source from this same read guard.
    fn committed_history_binding(
        &self,
        conversation: &ConversationId,
        source: Option<CommittedSource>,
    ) -> Option<HistorySyncBinding> {
        let source = source?;
        let last = self.history_binding.try_lock().ok()?;
        let (recorded, binding) = last.as_ref()?;
        (*recorded == source && binding.conversation == *conversation).then(|| binding.clone())
    }

    pub(super) fn cached_history_binding_on(
        &self,
        c: &Connection,
        conversation: &ConversationId,
        source: Option<CommittedSource>,
    ) -> Result<HistorySyncBinding, LogError> {
        if let Some(binding) = self.committed_history_binding(conversation, source) {
            return Ok(binding);
        }
        let binding = self.history_sync_binding_on(c, conversation)?;
        if let Some(source) = source
            && let Ok(mut last) = self.history_binding.try_lock()
        {
            *last = Some((source, binding.clone()));
        }
        Ok(binding)
    }

    fn history_sync_binding_on(
        &self,
        c: &Connection,
        conversation: &ConversationId,
    ) -> Result<HistorySyncBinding, LogError> {
        // Validate retirement metadata through its owning contract before
        // exposing a binding. All reads share the same connection guard.
        let scope = self
            .scope_on(c, conversation)?
            .map(|scope| (scope.revision, scope.epoch, scope.lifecycle));
        Ok(HistorySyncBinding {
            store_uuid: self.store_uuid,
            domain: self.domain.0,
            conversation: *conversation,
            scope,
        })
    }

    pub(super) fn network_epoch_on(
        &self,
        c: &Connection,
        conv: &ConversationId,
    ) -> Result<i64, LogError> {
        #[cfg(test)]
        self.scope_queries
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let epoch: Option<i64> = c.prepare_cached("SELECT destructive_epoch FROM event_conversations WHERE domain=?1 AND conversation=?2")?.query_row(params![self.domain.0.as_slice(),conv.as_bytes().as_slice()],|r|r.get(0)).optional()?;
        nonnegative(epoch.unwrap_or(0))
    }
    /// Reuse only repository facts observed on this view's leased connection.
    /// Participant policy, per-rank cutoffs and selection ownership remain live.
    pub(super) fn validate_committed_view_on(
        &self,
        c: &Connection,
        view: &NetworkView,
        logical_job: Option<[u8; 16]>,
    ) -> Result<(), LogError> {
        self.validated_view_source_on(c, view, logical_job)
            .map(|_| ())
    }

    // Only a cold validation reads the current metadata. Its caller can use
    // that row under this same connection guard, never the view's old cutoff.
    pub(super) fn validated_view_source_on(
        &self,
        c: &Connection,
        view: &NetworkView,
        logical_job: Option<[u8; 16]>,
    ) -> Result<(Option<CommittedSource>, Option<ConversationMetadata>), LogError> {
        let source = if std::ptr::eq(&*self.database, &*view.lease)
            && self.domain == view.binding.domain
            && self.store_uuid == view.binding.store_uuid
        {
            self.committed_source_on(c)?
        } else {
            None
        };
        if let Some(source) = source
            && let Ok(last) = view.validated_source.try_lock()
            && let Some(last) = last.as_ref()
            && last.source == source
            && (logical_job.is_none() || last.logical_job == logical_job)
        {
            return Ok((Some(source), None));
        }
        let current = self.validate_network_with_source_on(c, view, source)?;
        if let Some(job) = logical_job {
            self.require_selection_order_on(c, view, job)?;
        }
        if let Some(source) = source
            && let Ok(mut last) = view.validated_source.try_lock()
        {
            *last = Some(ViewValidation {
                source,
                logical_job,
            });
        }
        Ok((source, current.filter(|_| source.is_some())))
    }

    pub(crate) fn validate_network_on(
        &self,
        c: &Connection,
        view: &NetworkView,
    ) -> Result<(), LogError> {
        self.validate_network_with_source_on(c, view, None)
            .map(|_| ())
    }

    fn validate_network_with_source_on(
        &self,
        c: &Connection,
        view: &NetworkView,
        source: Option<CommittedSource>,
    ) -> Result<Option<ConversationMetadata>, LogError> {
        if view.binding.store_uuid != self.store_uuid || view.binding.domain != self.domain {
            return Err(LogError::StaleCursor);
        }
        // A current history stamp already checked the scope and retirement job.
        // A finite view tolerates appends but never retirement or a new epoch.
        let conversation = &view.binding.conversation;
        let active = match self.committed_history_binding(conversation, source) {
            Some(binding) => match binding.scope {
                Some((_, epoch, lifecycle)) => epoch == view.binding.epoch && lifecycle == 0,
                None => view.binding.epoch == 0,
            },
            None => self
                .scope_with_expected_epoch_on(c, conversation, Some(view.binding.epoch))?
                .is_none_or(|s| s.lifecycle == 0),
        };
        if !active {
            return Err(LogError::StaleCursor);
        }
        // A source cutoff freezes membership, not the minimum supported wire
        // protocol. A newly required control invalidates an older capability
        // binding before even its cached fingerprint or Have can be handed off.
        // Read fixed metadata only; ordinary appends retain this finite view.
        // Scope/retirement authority was checked above for this same source.
        // Read metadata and the covering kind-index probe together without
        // re-entering helpers that each repeat the two scope queries. This
        // observation is local to this validation, never retained in the view.
        if let Some((current, channel_v5)) =
            self.network_capabilities_on(c, &view.binding.conversation)?
        {
            let v5 = view.metadata.channel_v5;
            let v4 = v5 || view.metadata.channel_v4;
            let v3 = v4 || view.metadata.channel_v3;
            let v2 = v3 || view.metadata.channel_v2;
            if (channel_v5 && !v5)
                || (current.channel_v4 && !v4)
                || (current.channel_v3 && !v3)
                || (current.channel_v2 && !v2)
            {
                return Err(LogError::StaleCursor);
            }
            return Ok(Some(current));
        }
        Ok(None)
    }
    // Called under the same connection guard as the validated scope.
    fn network_capabilities_on(
        &self,
        c: &Connection,
        conv: &ConversationId,
    ) -> Result<Option<(metadata::ConversationMetadata, bool)>, LogError> {
        let mut stmt = c.prepare_cached(&format!(
            "SELECT {METADATA_COLUMNS},EXISTS(SELECT 1 FROM retained_events INDEXED BY retained_events_kind_author WHERE domain=?1 AND conversation=?2 AND kind=?3) FROM event_conversations WHERE domain=?1 AND conversation=?2"
        ))?;
        let mut rows = stmt.query(params![
            self.domain.0.as_slice(),
            conv.as_bytes().as_slice(),
            EventKind::ChannelMetadata as i64
        ])?;
        rows.next()?
            .map(|row| Ok((read_metadata(row)?, row.get(9)?)))
            .transpose()
    }
    pub(super) fn empty_export_page<C>() -> ExportPage<C> {
        ExportPage {
            events: Vec::new(),
            next: None,
            examined: 0,
            encoded_bytes: 0,
            allocated_bytes: 0,
        }
    }

    /// Charge the row that will supply the body. The caller owns selection
    /// and advances its cursor only if the event fits. A failed read aborts
    /// the whole page. A full nonempty page keeps the next event pending.
    pub(super) fn push_export_event_on<C>(
        &self,
        c: &Connection,
        view: &NetworkView,
        id: EventId,
        budget: ExportPageBudget,
        page: &mut ExportPage<C>,
    ) -> Result<bool, LogError> {
        #[cfg(test)]
        self.network_header_fetches
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let read = self.get_checked_on(c, &id, Some(view), |header| {
            let allocation = header.body_allocation()?;
            let encoded = page
                .encoded_bytes
                .checked_add(header.encoded_bytes)
                .ok_or(LogError::RepositoryCounterExhausted)?;
            let allocated = page
                .allocated_bytes
                .checked_add(allocation)
                .ok_or(LogError::RepositoryCounterExhausted)?;
            if encoded > budget.encoded_bytes || allocated > budget.allocated_bytes {
                return Err(LogError::PageBudgetTooSmall {
                    required: if encoded > budget.encoded_bytes {
                        header.encoded_bytes
                    } else {
                        allocation
                    },
                });
            }
            page.encoded_bytes = encoded;
            page.allocated_bytes = allocated;
            Ok(())
        });
        let event = match read {
            Ok(Some(event)) => event,
            Ok(None) => return Err(corrupt("selected export body disappeared")),
            Err(LogError::PageBudgetTooSmall { .. }) if !page.events.is_empty() => {
                return Ok(false);
            }
            Err(error) => return Err(error),
        };
        page.events.reserve_exact(1);
        page.events.push(event);
        Ok(true)
    }
    /// Current cache only, never a synchronous O(N) fingerprint computation.
    fn cached_fingerprint_on(
        &self,
        c: &Connection,
        conv: &ConversationId,
        revision: i64,
    ) -> Result<Option<[u8; 32]>, LogError> {
        let cache:Option<(Option<i64>,Option<Vec<u8>>)>=c.prepare_cached("SELECT fingerprint_revision,fingerprint FROM event_conversations WHERE domain=?1 AND conversation=?2")?.query_row(params![self.domain.0.as_slice(),conv.as_bytes().as_slice()],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
        match cache {
            None | Some((None, None)) => Ok(None),
            Some((Some(cached), Some(bytes))) => {
                nonnegative(cached)?;
                let digest = bytes
                    .try_into()
                    .map_err(|_| corrupt("invalid persisted fingerprint"))?;
                if cached > revision {
                    return Err(corrupt("fingerprint revision exceeds conversation"));
                }
                Ok((cached == revision).then_some(digest))
            }
            _ => Err(corrupt("incomplete persisted fingerprint")),
        }
    }
}
impl EventRepository {
    pub(crate) fn network_open_view_on(
        &self,
        c: &Connection,
        conv: &ConversationId,
    ) -> Result<NetworkView, LogError> {
        self.open_bound_view_on(c, self.history_sync_binding_on(c, conv)?)
    }

    /// The caller probed this range under the same connection guard. Only
    /// the scope is reusable. Capture the cutoff and capabilities afresh,
    /// then discard the cut if an external commit raced the range probe.
    pub(super) fn open_view_at_source_on(
        &self,
        c: &Connection,
        conv: &ConversationId,
        source: CommittedSource,
    ) -> Result<Option<NetworkView>, LogError> {
        let binding = self.cached_history_binding_on(c, conv, Some(source))?;
        let view = self.open_bound_view_on(c, binding)?;
        Ok((self.committed_source_on(c)? == Some(source)).then_some(view))
    }

    /// After live participant validation, compare the retained source before
    /// rebuilding its view. One connection guard covers any replacement and
    /// the corresponding published logical order.
    pub(crate) fn changed_history_view(
        &self,
        previous: &NetworkView,
    ) -> Result<Option<(NetworkView, Option<order::OrderGeneration>)>, LogError> {
        let conv = &previous.binding.conversation;
        self.database.read(|c| {
            let binding = self.cached_history_binding_on(c, conv, self.committed_source_on(c)?)?;
            if binding == previous.history_binding {
                return Ok(None);
            }
            let view = self.open_bound_view_on(c, binding)?;
            let generation = self.current_order_on(c, conv, order::CausalOrder::Logical)?;
            Ok(Some((view, generation)))
        })
    }

    fn open_bound_view_on(
        &self,
        c: &Connection,
        history_binding: HistorySyncBinding,
    ) -> Result<NetworkView, LogError> {
        let conv = history_binding.conversation;
        let cutoff = nonnegative(
            c.prepare_cached("SELECT next_commit FROM event_domains WHERE domain=?1")?
                .query_row([self.domain.0.as_slice()], |r| r.get(0))?,
        )?;
        let epoch = match history_binding.scope {
            Some((_, _, 1)) => return Err(LogError::ConversationRetiring),
            Some((_, epoch, _)) => epoch,
            None => 0,
        };
        let mut captured = SyncMetadata::default();
        if let Some((m, channel_v5)) = self.network_capabilities_on(c, &conv)? {
            captured = SyncMetadata {
                count: m.count,
                channel_v2: m.channel_v2,
                channel_v3: m.channel_v3,
                channel_v4: m.channel_v4,
                channel_v5,
                fingerprint: self.cached_fingerprint_on(c, &conv, m.revision)?,
            };
        }
        Ok(NetworkView {
            history_binding,
            binding: Binding {
                store_uuid: self.store_uuid,
                domain: self.domain,
                conversation: conv,
                cutoff,
                epoch,
            },
            metadata: captured,
            validated_source: Default::default(),
            lease: self.database.clone(),
        })
    }
    pub(crate) fn network_have_page_on(
        &self,
        c: &Connection,
        view: &NetworkView,
        after: Option<&HaveCursor>,
        budget: IdPageBudget,
    ) -> Result<SyncPage<EventId, HaveCursor>, LogError> {
        budget.validate()?;

        self.validate_network_on(c, view)?;
        if after.is_some_and(|a| a.binding != view.binding) {
            return Err(LogError::StaleCursor);
        }
        let limit = budget.ids.min(budget.examined);
        let (last, id) = after.map_or((-1, [0; 32]), |a| (a.after, a.id));
        let mut stmt = c.prepare_cached(SELECT_COMMIT_IDS)?;
        let mut rows = stmt.query(params![
            self.domain.0.as_slice(),
            view.binding.conversation.as_bytes().as_slice(),
            last.max(0),
            view.binding.cutoff,
            last,
            id.as_slice(),
            scan_limit(limit)?
        ])?;
        let mut items = Vec::new();
        let mut cursor = None;
        while let Some(row) = rows.next()? {
            if items.len() == limit {
                return Ok(SyncPage {
                    examined: items.len(),
                    items,
                    next: cursor,
                });
            }
            let ordinal = nonnegative(row.get(0)?)?;
            let id = blob(row, 1)?;
            items.reserve_exact(1);
            items.push(EventId::new(id));
            cursor = Some(HaveCursor {
                binding: view.binding,
                after: ordinal,
                id,
            });
        }
        Ok(SyncPage {
            examined: items.len(),
            items,
            next: None,
        })
    }
    pub(crate) fn network_export_page_on(
        &self,
        c: &Connection,
        view: &NetworkView,
        have: &HashSet<EventId>,
        after: Option<&ExportCursor>,
        budget: ExportPageBudget,
    ) -> Result<ExportPage<ExportCursor>, LogError> {
        self.network_export_selected_on(c, view, have, after, budget, None)
    }
    pub(super) fn network_export_selected_on(
        &self,
        c: &Connection,
        view: &NetworkView,
        have: &HashSet<EventId>,
        after: Option<&ExportCursor>,
        budget: ExportPageBudget,
        selection: Option<&[u8; 16]>,
    ) -> Result<ExportPage<ExportCursor>, LogError> {
        budget.validate()?;

        self.validate_network_on(c, view)?;
        if after.is_some_and(|a| a.binding != view.binding) {
            return Err(LogError::StaleCursor);
        }
        let (last, id) = after.map_or((-1, [0; 32]), |a| (a.after, a.id));
        let mut cursor = ExportCursor {
            binding: view.binding,
            after: last,
            id,
        };
        let mut page = Self::empty_export_page();
        let mut stmt = c.prepare_cached(SELECT_COMMIT_IDS)?;
        let mut rows = stmt.query(params![
            self.domain.0.as_slice(),
            view.binding.conversation.as_bytes().as_slice(),
            last.max(0),
            view.binding.cutoff,
            last,
            id.as_slice(),
            scan_limit(budget.examined)?
        ])?;
        while let Some(row) = rows.next()? {
            if page.examined == budget.examined || page.events.len() == budget.events {
                page.next = Some(cursor);
                return Ok(page);
            }
            let ordinal = nonnegative(row.get(0)?)?;
            let id = EventId::new(blob(row, 1)?);
            // Peer-known IDs cannot contribute an export. Charge/advance their
            // cursor below without preparing per-ID authorization SQL or bodies.
            let allowed = !have.contains(&id) && match selection {
                Some(selection) => c.prepare_cached("SELECT EXISTS(SELECT 1 FROM participant_work.participant_sync_rows WHERE view=?1 AND id=?2 AND outgoing=1)")?.query_row(params![selection.as_slice(), id.as_bytes().as_slice()], |r| r.get::<_, bool>(0))?,
                None => true,
            };
            if allowed && !self.push_export_event_on(c, view, id, budget, &mut page)? {
                page.next = Some(cursor);
                return Ok(page);
            }
            page.examined += 1;
            cursor.after = ordinal;
            cursor.id = *id.as_bytes();
        }
        Ok(page)
    }
    pub(crate) fn network_metadata_on(
        &self,
        c: &Connection,
        view: &NetworkView,
    ) -> Result<SyncMetadata, LogError> {
        self.validate_network_on(c, view)?;
        Ok(view.metadata)
    }
}
impl NetworkSyncStore for EventRepository {
    type View = NetworkView;
    type HaveCursor = HaveCursor;
    type ExportCursor = ExportCursor;
    fn open_view(&self, conv: &ConversationId) -> Result<NetworkView, LogError> {
        self.database.read(|c| self.network_open_view_on(c, conv))
    }
    fn metadata(&self, view: &NetworkView) -> Result<SyncMetadata, LogError> {
        self.database.read(|c| self.network_metadata_on(c, view))
    }
    fn validate_view(&self, view: &NetworkView) -> Result<(), LogError> {
        self.database
            .read(|c| self.validate_committed_view_on(c, view, None))
    }
    fn have_page(
        &self,
        view: &NetworkView,
        after: Option<&HaveCursor>,
        budget: IdPageBudget,
    ) -> Result<SyncPage<EventId, HaveCursor>, LogError> {
        budget.validate()?;
        self.database
            .read(|c| self.network_have_page_on(c, view, after, budget))
    }
    fn export_page(
        &self,
        view: &NetworkView,
        have: &HashSet<EventId>,
        after: Option<&ExportCursor>,
        budget: ExportPageBudget,
    ) -> Result<ExportPage<ExportCursor>, LogError> {
        budget.validate()?;
        self.database
            .read(|c| self.network_export_page_on(c, view, have, after, budget))
    }
    fn ingest(&mut self, event: Event) -> Result<AppendOutcome, LogError> {
        self.append(&event)
    }
    // Raw repository visibility is deliberately insufficient for runtime custody.
    fn durable_have(&self, _: &ConversationId, _: &EventId) -> Result<bool, LogError> {
        Ok(false)
    }
    fn file_consent(&self, _: &ConversationId, _: &EventId) -> Result<FileConsentStatus, LogError> {
        Ok(FileConsentStatus::Pending)
    }
    fn signed_file_consent(
        &self,
        _: &ConversationId,
        _: &EventId,
    ) -> Result<Option<Event>, LogError> {
        Ok(None)
    }
    fn admission_denied(&self) -> bool {
        false
    }
}
#[cfg(test)]
mod tests;
