//! Mandatory bounded network-store seam. The collecting [`super::SyncStore`]
//! SDK is deliberately independent: there is no blanket collecting fallback.
use super::{ApplyReport, FileConsentStatus};
use crate::eventlog::{AppendOutcome, ConversationId, Event, EventId, LogError};
use std::collections::HashSet;

pub use mesh_talk_protocol::legacy_round::{QuietComparison, SyncMetadata};

/// Work includes rejected rows and graph edges, not just selected output. The
/// transport releases the store lock and yields after each preparation step.
#[derive(Clone, Copy, Debug)]
pub struct PreparationBudget {
    pub rows: usize,
    pub edges: usize,
    pub bytes: usize,
}
impl Default for PreparationBudget {
    fn default() -> Self {
        Self {
            rows: 64,
            edges: 512,
            bytes: 8 * 1024 * 1024,
        }
    }
}
impl PreparationBudget {
    pub fn validate(self) -> Result<(), LogError> {
        scan_limit(self.rows)?;
        scan_limit(self.edges)?;
        if self.bytes == 0 {
            return Err(LogError::InvalidPageBudget);
        }
        Ok(())
    }
    pub(crate) fn rows_for_bytes(self, row_bytes: usize) -> Result<usize, LogError> {
        let rows = self.bytes / row_bytes;
        if rows == 0 {
            return Err(LogError::PageBudgetTooSmall {
                required: row_bytes,
            });
        }
        Ok(rows)
    }
    pub(crate) fn rows_for(self, row_bytes: usize) -> Result<usize, LogError> {
        Ok(self.rows.min(self.rows_for_bytes(row_bytes)?))
    }
}
#[derive(Clone, Copy, Debug, Default)]
pub struct PreparationStep {
    pub ready: bool,
    pub rows: usize,
    pub edges: usize,
    pub bytes: usize,
}

#[derive(Clone, Copy, Debug)]
pub struct IdPageBudget {
    pub ids: usize,
    pub examined: usize,
}
impl IdPageBudget {
    pub fn validate(self) -> Result<(), LogError> {
        if self.ids == 0 || self.ids > 1500 || self.examined == 0 || self.ids > self.examined {
            return Err(LogError::InvalidPageBudget);
        }
        scan_limit(self.examined).map(|_| ())
    }
}

#[derive(Clone, Copy, Debug)]
pub struct ExportPageBudget {
    pub examined: usize,
    pub events: usize,
    pub encoded_bytes: usize,
    pub allocated_bytes: usize,
}
impl ExportPageBudget {
    pub fn validate(self) -> Result<(), LogError> {
        if self.events == 0 || self.encoded_bytes == 0 || self.allocated_bytes == 0 {
            return Err(LogError::InvalidPageBudget);
        }
        scan_limit(self.examined).map(|_| ())
    }
}
pub(crate) fn scan_limit(examined: usize) -> Result<i64, LogError> {
    if examined == 0 {
        return Err(LogError::InvalidPageBudget);
    }
    i64::try_from(examined)
        .ok()
        .and_then(|n| n.checked_add(1))
        .ok_or(LogError::InvalidPageBudget)
}

/// EOF is exclusively `next == None`. Empty items with a continuation are
/// scanning progress and must not be reported as convergence.
#[derive(Debug)]
pub struct SyncPage<T, C> {
    pub items: Vec<T>,
    pub next: Option<C>,
    pub examined: usize,
}
#[derive(Debug)]
pub struct ExportPage<C> {
    pub events: Vec<Event>,
    pub next: Option<C>,
    pub examined: usize,
    pub encoded_bytes: usize,
    pub allocated_bytes: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RequestedExportStatus {
    Unsupported,
    Preparing,
    More,
    Complete,
}
pub struct RequestedExport {
    pub status: RequestedExportStatus,
    pub events: Vec<Event>,
    pub unavailable: Vec<EventId>,
    pub consumed: usize,
    pub work: PreparationStep,
}

/// A request-local result. Only an empty window can bypass outgoing selection.
/// A view here still needs live validation before the reply and after the send.
pub enum FileAvailability<V> {
    Unsupported,
    Select,
    Empty(V),
}

/// A source cutoff freezes membership, never authorization. Every selector and
/// `validate_view` must check current destructive/authority bindings. Views own
/// leases and scalar context, never a borrowed lock/transaction or all history.
/// Local failures propagate with their original source. `StaleCursor` identifies
/// invalid view/cursor context; allocation/frame failures use typed budget errors.
pub trait NetworkSyncStore {
    fn export_meter(
        &self,
        _view: &Self::View,
        _events: &[Event],
    ) -> mesh_talk_protocol::legacy_round::ExportMeter {
        Default::default()
    }
    type View;
    type HaveCursor;
    type ExportCursor;
    /// Cheap scope qualification before allocating a signed-chunk export view.
    fn supports_file_chunk_scope(&self, _file: &ConversationId) -> Result<bool, LogError> {
        Ok(false)
    }

    /// Select normally unless the store can prove there are no candidate
    /// records at all in the requested window of its current finite cut.
    fn file_availability(
        &self,
        file: &ConversationId,
        _author: crate::eventlog::Author,
        _start: u32,
        _count: u32,
    ) -> Result<FileAvailability<Self::View>, LogError> {
        Ok(if self.supports_file_chunk_scope(file)? {
            FileAvailability::Select
        } else {
            FileAvailability::Unsupported
        })
    }

    fn available_file_chunks(
        &self,
        _view: &Self::View,
        _author: crate::eventlog::Author,
        _start: u32,
        _count: u32,
    ) -> Result<Option<Vec<bool>>, LogError> {
        Ok(None)
    }

    /// Export one signed chunk from a fully prepared outgoing view.
    fn export_file_chunk(
        &self,
        _view: &Self::View,
        _author: crate::eventlog::Author,
        _index: u32,
        _encoded_limit: usize,
    ) -> Result<Option<Event>, LogError> {
        Ok(None)
    }
    /// Qualify optional node-owned preparation reuse with the actual authenticated
    /// peer. Cached plans grant no remote outcome or custody authority.
    fn bind_session_peer(&mut self, _peer: &crate::identity::device::PublicIdentity) {}
    /// Optional current scalar probe. Returning metadata grants no export or Have
    /// permission; a differing fingerprint still requires a qualified owned view.
    fn probe_metadata(
        &self,
        _conversation: &ConversationId,
    ) -> Result<Option<SyncMetadata>, LogError> {
        Ok(None)
    }
    /// Optional receiver-only scheduling seam. Runtime opt-in requires an
    /// ordinary pull-only view whose actual captured Have is unique, has empty
    /// pending contributors, and exports no events. Earn evidence only after a
    /// fully completed zero-wire-event exchange proves remote Have is a subset
    /// of local Have under identical exact before/after local qualification.
    /// Store fixed metadata in a shared bounded owner with a nonrenewing <=300s
    /// repair deadline; never cache permission, full equality, custody or delivery.
    fn quiet_comparison(
        &self,
        _conversation: &ConversationId,
    ) -> Result<Option<QuietComparison>, LogError> {
        Ok(None)
    }
    /// Revalidate exact current owner/source/authority and the original deadline
    /// after the awaited probe. Unknown, changed or expired evidence opts out.
    fn validate_quiet_comparison(
        &self,
        _conversation: &ConversationId,
        _hint: QuietComparison,
    ) -> Result<bool, LogError> {
        Ok(false)
    }
    /// Only opt in when the actual captured ordinary Have is unique and has no
    /// extra pending contributors; its exact local observation must still match.
    fn quiet_comparison_token(&self, _view: &Self::View) -> Result<Option<[u8; 32]>, LogError> {
        Ok(None)
    }
    /// Retain only the completed result described above, rechecking the actual
    /// view and token. Repeated matches must not renew its repair deadline.
    fn retain_quiet_comparison(
        &self,
        _view: &Self::View,
        _hint: QuietComparison,
    ) -> Result<(), LogError> {
        Ok(())
    }
    fn open_view(&self, conversation: &ConversationId) -> Result<Self::View, LogError>;
    /// Optionally transfer an exclusively owned view with a qualified owner and
    /// authorization binding. Retained range work may still be partially prepared:
    /// finish `prepare_view_step` unless `reusable_view` qualifies current readiness.
    /// Mutable export/Have state must not be shared with another request. A miss
    /// uses ordinary bounded authorization preparation.
    fn take_custody_view(
        &mut self,
        _conversation: &ConversationId,
    ) -> Result<Option<Self::View>, LogError> {
        Ok(None)
    }
    /// An independent request needs a ready, exact current selection. A
    /// backend can qualify it during checkout while retaining exclusive
    /// ownership. Never return an older range continuation on this path.
    fn take_ready_custody_view(
        &mut self,
        conversation: &ConversationId,
    ) -> Result<Option<Self::View>, LogError> {
        match self.take_custody_view(conversation)? {
            Some(view) if self.reusable_view(&view)? => Ok(Some(view)),
            _ => Ok(None),
        }
    }
    /// Check out an independent file view and qualify its empty-Have export
    /// before releasing the store. A false result still needs preparation.
    fn take_ready_file_export(
        &mut self,
        conversation: &ConversationId,
    ) -> Result<Option<(Self::View, bool)>, LogError> {
        let Some(view) = self.take_ready_custody_view(conversation)? else {
            return Ok(None);
        };
        let ready = self.reusable_export(&view, &HashSet::new())?;
        Ok(Some((view, ready)))
    }
    /// Return an independent export after sending its signed file response.
    /// Only preparation can survive. The next checkout must qualify the
    /// current source and permissions before using the selection.
    fn retain_file_export(&mut self, view: Self::View) -> Result<Option<Self::View>, LogError> {
        self.retain_custody_view(view)
    }
    /// Only the legacy preparation owner may resume this partial selection.
    fn take_legacy_view(
        &mut self,
        conversation: &ConversationId,
    ) -> Result<Option<Self::View>, LogError> {
        self.take_custody_view(conversation)
    }

    fn retain_legacy_preparation(
        &mut self,
        view: Self::View,
    ) -> Result<Option<Self::View>, LogError> {
        self.retain_range_view(view)
    }
    /// Return ownership after an exact custody query and final validation, or
    /// after an ordinary Response and its terminal Have have both been sent,
    /// or after the requester's complete probe/followup exchange. This is one
    /// exclusive local preparation lease, never a cached remote outcome.
    /// Custody callers keep an uncached view alive through response sending.
    /// This never caches the custody answer or a partially sent ordinary response.
    fn retain_custody_view(&mut self, view: Self::View) -> Result<Option<Self::View>, LogError> {
        Ok(Some(view))
    }
    /// Opening captures a finite source. Implementations with derived authority
    /// prepare it here; there is no collecting fallback in the session adapter.
    fn prepare_view_step(
        &self,
        view: &Self::View,
        budget: PreparationBudget,
    ) -> Result<PreparationStep, LogError> {
        budget.validate()?;
        self.validate_view(view)?;
        Ok(PreparationStep {
            ready: true,
            ..Default::default()
        })
    }
    /// Qualify an exclusively owned prepared view for another selection phase.
    /// True requires the complete current source and authority stamp to match;
    /// finite-cutoff validation alone may intentionally permit later appends.
    /// Have-dependent export preparation remains a separate obligation.
    fn reusable_view(&self, _view: &Self::View) -> Result<bool, LogError> {
        Ok(false)
    }
    /// Reuse completed export preparation only for this exclusively owned view
    /// under fresh source and authority qualification. Have-dependent plans
    /// require exact Have; independent plans must rebind their page cursor to
    /// the current Have. This never skips fresh filtering or bounded reads.
    fn reusable_export(
        &self,
        _view: &Self::View,
        _have: &HashSet<EventId>,
    ) -> Result<bool, LogError> {
        Ok(false)
    }
    /// Whether preparation needs staged peer IDs for ancestor closure. False
    /// never removes the current Have filter from the final export pages.
    fn export_preparation_needs_have(&self, _view: &Self::View) -> Result<bool, LogError> {
        Ok(true)
    }
    /// Have-dependent closure has the same bounded, cancellable work boundary.
    fn reset_export_step(
        &self,
        view: &Self::View,
        budget: PreparationBudget,
    ) -> Result<PreparationStep, LogError> {
        budget.validate()?;
        self.validate_view(view)?;
        Ok(PreparationStep {
            ready: true,
            ..Default::default()
        })
    }
    /// The session walks its already admitted Have set once, yielding between
    /// batches. Implementations never copy it into another resident ID set.
    fn stage_export_have(&self, view: &Self::View, _ids: &[EventId]) -> Result<(), LogError> {
        self.validate_view(view)
    }
    fn prepare_export_step(
        &self,
        view: &Self::View,
        _have: &HashSet<EventId>,
        budget: PreparationBudget,
    ) -> Result<PreparationStep, LogError> {
        budget.validate()?;
        self.validate_view(view)?;
        Ok(PreparationStep {
            ready: true,
            ..Default::default()
        })
    }
    fn metadata(&self, view: &Self::View) -> Result<SyncMetadata, LogError>;
    /// Last policy check immediately before a bounded frame is handed to transport.
    #[track_caller]
    fn validate_view(&self, view: &Self::View) -> Result<(), LogError>;
    fn have_page(
        &self,
        view: &Self::View,
        after: Option<&Self::HaveCursor>,
        budget: IdPageBudget,
    ) -> Result<SyncPage<EventId, Self::HaveCursor>, LogError>;
    fn ordered_repair_page(
        &self,
        _view: &Self::View,
        _after: i64,
        _anchors: &[EventId],
        _budget: ExportPageBudget,
    ) -> Result<Option<(Vec<Event>, i64, bool)>, LogError> {
        Ok(None)
    }
    fn requested_export(
        &self,
        _view: &Self::View,
        _targets: &[EventId],
        _budget: ExportPageBudget,
        _preparation: PreparationBudget,
    ) -> Result<RequestedExport, LogError> {
        Ok(RequestedExport {
            status: RequestedExportStatus::Unsupported,
            events: vec![],
            unavailable: vec![],
            consumed: 0,
            work: PreparationStep::default(),
        })
    }
    fn requested_inventory_page(
        &self,
        _view: &Self::View,
        _after: Option<i64>,
        _budget: IdPageBudget,
    ) -> Result<Option<SyncPage<EventId, i64>>, LogError> {
        Err(LogError::InvalidPageBudget)
    }
    /// One finite recent-message page, never whole-conversation equality.
    fn recent_page(
        &self,
        _view: &Self::View,
        _cursor: Option<&[u8]>,
        _records: usize,
        _bytes: usize,
    ) -> Result<RecentPage, LogError> {
        Ok(RecentPage::status(RecentStatus::Unsupported))
    }
    /// Validate the live view at entry before accessing any range state.
    /// The session separately rechecks the encoded reply before sending it.
    fn range_prepare(
        &self,
        view: &Self::View,
    ) -> Result<crate::eventlog::sync::range::RangeProgress, LogError> {
        self.validate_view(view)?;
        Ok(crate::eventlog::sync::range::RangeProgress::Unsupported)
    }
    fn range_receiver_prepare(
        &self,
        _view: &Self::View,
    ) -> Result<crate::eventlog::sync::range::RangeReceiverProgress, LogError> {
        Ok(crate::eventlog::sync::range::RangeReceiverProgress::Unsupported)
    }
    fn range_checkpoint(
        &self,
        _view: &Self::View,
    ) -> Result<Option<crate::eventlog::sync::range::index::Checkpoint>, LogError> {
        Ok(None)
    }
    fn range_reverse_required(&self) -> bool {
        true
    }
    fn retain_range_view(&mut self, view: Self::View) -> Result<Option<Self::View>, LogError> {
        self.retain_custody_view(view)
    }
    /// Finish the forward turn and report whether ordered repair is active.
    /// Checkpoint errors must reach the caller. Parking is best effort and
    /// grants no authority to a subsequent checkout.
    fn finish_forward_range(&mut self, view: Self::View) -> Result<bool, LogError> {
        let ordered = self
            .range_checkpoint(&view)?
            .is_some_and(|checkpoint| checkpoint.ordered_cursor().is_some());
        drop(self.retain_range_view(view));
        Ok(ordered)
    }
    fn retain_range_checkpoint(
        &self,
        _view: &Self::View,
        _checkpoint: crate::eventlog::sync::range::index::Checkpoint,
    ) -> Result<(), LogError> {
        Err(LogError::InvalidPageBudget)
    }
    fn range_summary(&self, _view: &Self::View, _request: &[u8]) -> Result<Vec<u8>, LogError> {
        Err(LogError::InvalidPageBudget)
    }
    fn export_page(
        &self,
        view: &Self::View,
        have: &HashSet<EventId>,
        after: Option<&Self::ExportCursor>,
        budget: ExportPageBudget,
    ) -> Result<ExportPage<Self::ExportCursor>, LogError>;
    fn ingest(&mut self, event: Event) -> Result<AppendOutcome, LogError>;
    fn durable_have(&self, conversation: &ConversationId, id: &EventId) -> Result<bool, LogError>;
    /// Mandatory paged callers prepare authorization before probing an exact ID.
    /// Custom stores retain their existing exact durability implementation.
    fn durable_have_in_view(
        &self,
        view: &Self::View,
        conversation: &ConversationId,
        id: &EventId,
    ) -> Result<bool, LogError> {
        self.validate_view(view)?;
        self.durable_have(conversation, id)
    }

    fn file_consent(
        &self,
        file: &ConversationId,
        manifest: &EventId,
    ) -> Result<FileConsentStatus, LogError>;
    fn signed_file_consent(
        &self,
        file: &ConversationId,
        manifest: &EventId,
    ) -> Result<Option<Event>, LogError>;
    /// Volatile progress for the exact original sender, separate from signed consent.
    fn group_file_progress(
        &self,
        _file: &ConversationId,
        _manifest: &EventId,
    ) -> Result<Option<crate::node::FileProgress>, LogError> {
        Ok(None)
    }
    /// Optional signed logical attachment identity; never part of public history.
    fn file_message_identity(
        &self,
        _file: &ConversationId,
        _manifest: &EventId,
    ) -> Result<Option<Event>, LogError> {
        Ok(None)
    }
    fn accept_file_message_identity(&mut self, _bundle: Event) -> Result<bool, LogError> {
        Ok(false)
    }
    /// Optional exact sticker reconstruction from ciphertext-free signed headers.
    fn sticker_file_consent(
        &mut self,
        _file: &ConversationId,
        _manifest: &EventId,
        _headers: Vec<Event>,
    ) -> Result<Option<Event>, LogError> {
        Ok(None)
    }
    /// Optional metadata-only recovery for an already authorized exact file offer.
    fn sticker_file_proof(
        &self,
        _file: &ConversationId,
        _manifest: &EventId,
    ) -> Result<Option<Vec<Event>>, LogError> {
        Ok(None)
    }
    fn admission_denied(&self) -> bool;
}

/// Shared received-batch gate, independent of any collecting export API.
/// A second local write failure preserves the already committed first event.
pub(crate) fn apply_received_events(
    events: &[Event],
    mut ingest: impl FnMut(Event) -> Result<AppendOutcome, LogError>,
) -> Result<ApplyReport, LogError> {
    let mut report = ApplyReport::default();
    for event in events {
        match ingest(event.clone()) {
            Ok(AppendOutcome::Appended) => report.applied += 1,
            Ok(AppendOutcome::Duplicate) => report.duplicates += 1,
            Err(error) if error.is_peer_rejection() => {
                if report.rejected.len() < super::MAX_REJECTED_DETAIL {
                    report.rejected.push((event.id, error.to_string()));
                }
            }
            Err(error) => return Err(error),
        }
    }
    Ok(report)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum RecentStatus {
    Ready,
    More,
    Blocked,
    Unsupported,
    Reset,
}
#[derive(serde::Serialize, serde::Deserialize)]
pub struct RecentPage {
    pub status: RecentStatus,
    pub events: Vec<Event>,
    pub next: Option<Vec<u8>>,
    pub examined: usize,
}
impl RecentPage {
    pub fn status(status: RecentStatus) -> Self {
        Self {
            status,
            events: vec![],
            next: None,
            examined: 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // A minimal third-party adapter implements only the mandatory seam. Its
    // history methods deliberately fail if optional negotiation calls them.
    #[derive(Default)]
    struct MinimalAdapter {
        revoked: std::cell::Cell<bool>,
        validations: std::cell::Cell<usize>,
        probes: std::cell::Cell<usize>,
        drops: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    }
    struct Lease(std::sync::Arc<std::sync::atomic::AtomicUsize>);
    impl Drop for Lease {
        fn drop(&mut self) {
            self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
    }
    impl NetworkSyncStore for MinimalAdapter {
        type View = Lease;
        type HaveCursor = ();
        type ExportCursor = ();
        fn open_view(&self, _: &ConversationId) -> Result<Lease, LogError> {
            Ok(Lease(self.drops.clone()))
        }
        fn metadata(&self, _: &Lease) -> Result<SyncMetadata, LogError> {
            panic!("optional capability negotiation must not read history metadata")
        }
        fn validate_view(&self, _: &Lease) -> Result<(), LogError> {
            self.validations.set(self.validations.get() + 1);
            if self.revoked.get() {
                Err(LogError::StaleCursor)
            } else {
                Ok(())
            }
        }
        fn have_page(
            &self,
            _: &Lease,
            _: Option<&()>,
            _: IdPageBudget,
        ) -> Result<SyncPage<EventId, ()>, LogError> {
            panic!("optional capability negotiation must not enumerate IDs")
        }
        fn export_page(
            &self,
            _: &Lease,
            _: &HashSet<EventId>,
            _: Option<&()>,
            _: ExportPageBudget,
        ) -> Result<ExportPage<()>, LogError> {
            panic!("optional capability negotiation must not collect bodies")
        }
        fn ingest(&mut self, _: Event) -> Result<AppendOutcome, LogError> {
            panic!("optional capability negotiation must not mutate history")
        }
        fn durable_have(&self, _: &ConversationId, _: &EventId) -> Result<bool, LogError> {
            self.probes.set(self.probes.get() + 1);
            Ok(true)
        }
        fn file_consent(
            &self,
            _: &ConversationId,
            _: &EventId,
        ) -> Result<FileConsentStatus, LogError> {
            panic!("optional capability negotiation must not infer consent")
        }
        fn signed_file_consent(
            &self,
            _: &ConversationId,
            _: &EventId,
        ) -> Result<Option<Event>, LogError> {
            panic!("optional capability negotiation must not infer consent")
        }
        fn admission_denied(&self) -> bool {
            false
        }
    }

    fn export_budget() -> ExportPageBudget {
        ExportPageBudget {
            examined: 1,
            events: 1,
            encoded_bytes: 1024,
            allocated_bytes: 1024,
        }
    }

    #[test]
    fn minimal_adapter_opts_out_of_extensions_without_collecting_or_acknowledging_history() {
        use crate::eventlog::sync::range::RangeReceiverProgress;
        let mut adapter = MinimalAdapter::default();
        let scope = ConversationId::new([1; 32]);
        let view = adapter.open_view(&scope).unwrap();
        let have = HashSet::new();
        assert!(adapter.probe_metadata(&scope).unwrap().is_none());
        assert!(adapter.quiet_comparison(&scope).unwrap().is_none());
        assert!(adapter.quiet_comparison_token(&view).unwrap().is_none());
        let hint = QuietComparison {
            local_token: [2; 32],
            remote_fingerprint: [3; 32],
            remote_count: 0,
        };
        adapter.retain_quiet_comparison(&view, hint).unwrap();
        assert!(!adapter.validate_quiet_comparison(&scope, hint).unwrap());
        assert!(adapter.quiet_comparison(&scope).unwrap().is_none());
        assert!(!adapter.reusable_view(&view).unwrap());
        assert!(!adapter.reusable_export(&view, &have).unwrap());
        assert!(adapter.export_preparation_needs_have(&view).unwrap());
        assert!(adapter.take_custody_view(&scope).unwrap().is_none());
        assert!(matches!(
            adapter.range_receiver_prepare(&view).unwrap(),
            RangeReceiverProgress::Unsupported
        ));
        assert!(adapter.range_checkpoint(&view).unwrap().is_none());
        assert!(adapter.range_reverse_required());
        assert!(matches!(
            adapter.range_summary(&view, b"unnegotiated"),
            Err(LogError::InvalidPageBudget)
        ));
        let index = crate::eventlog::sync::range::index::RangeIndex::default();
        let checkpoint = crate::eventlog::sync::range::index::Checkpoint::for_remote(
            [1; 32], [2; 32], &index, 0,
        );
        assert!(matches!(
            adapter.retain_range_checkpoint(&view, checkpoint),
            Err(LogError::InvalidPageBudget)
        ));
        assert!(matches!(
            adapter.requested_inventory_page(
                &view,
                None,
                IdPageBudget {
                    ids: 1,
                    examined: 1
                }
            ),
            Err(LogError::InvalidPageBudget)
        ));
        assert!(
            adapter
                .ordered_repair_page(&view, 0, &[], export_budget())
                .unwrap()
                .is_none()
        );
        let requested = adapter
            .requested_export(
                &view,
                &[EventId::new([4; 32])],
                export_budget(),
                PreparationBudget::default(),
            )
            .unwrap();
        assert_eq!(requested.status, RequestedExportStatus::Unsupported);
        assert!(requested.events.is_empty() && requested.unavailable.is_empty());
        assert_eq!(
            requested.consumed, 0,
            "unsupported export cannot acknowledge a target"
        );
        assert!(!requested.work.ready);
        assert_eq!(
            (
                requested.work.rows,
                requested.work.edges,
                requested.work.bytes
            ),
            (0, 0, 0)
        );
        let recent = adapter.recent_page(&view, None, 200, 60 * 1024).unwrap();
        assert_eq!(recent.status, RecentStatus::Unsupported);
        assert!(recent.events.is_empty() && recent.next.is_none());
        assert_eq!(recent.examined, 0);
        assert_eq!(adapter.validations.get(), 0);
        assert_eq!(adapter.probes.get(), 0);
        let returned = adapter
            .retain_range_view(view)
            .unwrap()
            .expect("unsupported retention returns ownership to caller");
        assert_eq!(adapter.drops.load(std::sync::atomic::Ordering::SeqCst), 0);
        drop(returned);
        assert_eq!(adapter.drops.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    #[test]
    fn default_range_preparation_validates_once_even_without_range_support() {
        use crate::eventlog::sync::range::RangeProgress;

        let adapter = MinimalAdapter::default();
        let view = adapter.open_view(&ConversationId::new([1; 32])).unwrap();
        assert_eq!(adapter.validations.get(), 0);
        assert!(matches!(
            adapter.range_prepare(&view).unwrap(),
            RangeProgress::Unsupported
        ));
        assert_eq!(adapter.validations.get(), 1);

        adapter.revoked.set(true);
        assert!(matches!(
            adapter.range_prepare(&view),
            Err(LogError::StaleCursor)
        ));
        assert_eq!(adapter.validations.get(), 2);
        assert_eq!(adapter.probes.get(), 0);
    }

    #[test]
    fn default_preparation_rechecks_revocation_before_exact_custody_and_never_reuses_a_view() {
        let adapter = MinimalAdapter::default();
        let scope = ConversationId::new([1; 32]);
        let view = adapter.open_view(&scope).unwrap();
        let have = HashSet::new();
        let valid = PreparationBudget::default();
        for invalid in [
            PreparationBudget { rows: 0, ..valid },
            PreparationBudget { edges: 0, ..valid },
            PreparationBudget { bytes: 0, ..valid },
        ] {
            assert!(matches!(
                adapter.prepare_view_step(&view, invalid),
                Err(LogError::InvalidPageBudget)
            ));
            assert!(matches!(
                adapter.reset_export_step(&view, invalid),
                Err(LogError::InvalidPageBudget)
            ));
            assert!(matches!(
                adapter.prepare_export_step(&view, &have, invalid),
                Err(LogError::InvalidPageBudget)
            ));
        }
        assert_eq!(
            adapter.validations.get(),
            0,
            "invalid work budgets must fail before touching the adapter"
        );
        for step in [
            adapter.prepare_view_step(&view, valid).unwrap(),
            adapter.reset_export_step(&view, valid).unwrap(),
            adapter.prepare_export_step(&view, &have, valid).unwrap(),
        ] {
            assert!(step.ready);
            assert_eq!((step.rows, step.edges, step.bytes), (0, 0, 0));
        }
        adapter
            .stage_export_have(&view, &[EventId::new([4; 32])])
            .unwrap();
        assert!(
            adapter
                .durable_have_in_view(&view, &scope, &EventId::new([4; 32]))
                .unwrap()
        );
        assert_eq!(adapter.probes.get(), 1);
        adapter.revoked.set(true);
        assert!(matches!(
            adapter.prepare_view_step(&view, valid),
            Err(LogError::StaleCursor)
        ));
        assert!(matches!(
            adapter.reset_export_step(&view, valid),
            Err(LogError::StaleCursor)
        ));
        assert!(matches!(
            adapter.prepare_export_step(&view, &have, valid),
            Err(LogError::StaleCursor)
        ));
        assert!(matches!(
            adapter.stage_export_have(&view, &[]),
            Err(LogError::StaleCursor)
        ));
        assert!(matches!(
            adapter.durable_have_in_view(&view, &scope, &EventId::new([4; 32])),
            Err(LogError::StaleCursor)
        ));
        assert_eq!(
            adapter.probes.get(),
            1,
            "revoked views must never reach the durable storage probe"
        );
        assert!(!adapter.reusable_view(&view).unwrap());
    }

    #[test]
    fn preparation_byte_budget_limits_rows_and_rejects_an_unfittable_record() {
        let budget = PreparationBudget {
            rows: 4,
            edges: 8,
            bytes: 65,
        };
        assert_eq!(budget.rows_for_bytes(32).unwrap(), 2);
        assert_eq!(budget.rows_for(32).unwrap(), 2);
        assert_eq!(budget.rows_for(1).unwrap(), 4);
        assert!(matches!(
            budget.rows_for_bytes(66),
            Err(LogError::PageBudgetTooSmall { required: 66 })
        ));
        assert!(matches!(
            PreparationBudget {
                rows: usize::MAX,
                ..budget
            }
            .validate(),
            Err(LogError::InvalidPageBudget)
        ));
        assert!(matches!(
            PreparationBudget {
                edges: usize::MAX,
                ..budget
            }
            .validate(),
            Err(LogError::InvalidPageBudget)
        ));
    }

    #[test]
    fn explicit_budgets_reject_zero_overflow_and_oversized_have() {
        for budget in [
            IdPageBudget {
                ids: 0,
                examined: 1,
            },
            IdPageBudget {
                ids: 1501,
                examined: 1501,
            },
            IdPageBudget {
                ids: 1,
                examined: 0,
            },
            IdPageBudget {
                ids: 1,
                examined: usize::MAX,
            },
        ] {
            assert!(matches!(
                budget.validate(),
                Err(LogError::InvalidPageBudget)
            ));
        }
        assert!(
            IdPageBudget {
                ids: 1500,
                examined: 1500
            }
            .validate()
            .is_ok()
        );
        let mut budget = ExportPageBudget {
            examined: 1,
            events: 1,
            encoded_bytes: 1,
            allocated_bytes: 1,
        };
        assert!(budget.validate().is_ok());
        budget.examined = usize::MAX;
        assert!(matches!(
            budget.validate(),
            Err(LogError::InvalidPageBudget)
        ));
    }

    #[test]
    fn empty_page_with_cursor_is_not_eof() {
        let page = SyncPage::<EventId, u64> {
            items: vec![],
            next: Some(7),
            examined: 3,
        };
        assert!(page.items.is_empty());
        assert!(page.next.is_some());
    }
}
