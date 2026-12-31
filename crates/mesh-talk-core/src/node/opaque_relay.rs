//! Recipient-encrypted event-log projection for an opaque relay mailbox.

pub(in crate::node) mod incremental;

use super::*;
use crate::eventlog::store::EventLog;
use crate::eventlog::sync::SyncStore;
use crate::eventlog::{AppendOutcome, ConversationId, Event, EventId, EventKind, LogError};
use crate::identity::device::PublicIdentity;
use crate::postoffice::opaque::RelayMailbox;
use crate::storage::work_summary::DrainPhase;
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Mutex, atomic::Ordering};
use tokio::io::{AsyncRead, AsyncWrite};

// IDs only, scoped to one mailbox operation. Exhaustion ends that operation;
// a later drain can retry after missing parents arrive or storage recovers.
const MAX_DEFERRED_EVENTS: usize = 4096;
// A retained operation keeps IDs and at most two MiB of deterministic wrappers.
// Missing data is wrapped one bounded page at a time, independent of file size.
const WRAPPER_CACHE_BYTES: usize = 2 * 1024 * 1024;
const WRAPPER_PAGE_BYTES: usize = crate::transport::MAX_PLAINTEXT * 4;

#[derive(Default)]
struct WrapperCache {
    entries: VecDeque<(EventId, Event)>,
    bytes: usize,
    #[cfg(test)]
    generated: usize,
}
impl WrapperCache {
    fn get(&self, id: EventId) -> Option<Event> {
        self.entries
            .iter()
            .find(|(inner, _)| *inner == id)
            .map(|(_, event)| event.clone())
    }
    fn insert(&mut self, inner: EventId, event: Event) {
        let bytes = event.ciphertext.len().saturating_add(512);
        if bytes > WRAPPER_CACHE_BYTES {
            return;
        }
        if self.entries.iter().any(|(id, _)| *id == inner) {
            return;
        }
        while self.bytes.saturating_add(bytes) > WRAPPER_CACHE_BYTES {
            if let Some((_, old)) = self.entries.pop_front() {
                self.bytes -= old.ciphertext.len().saturating_add(512);
            } else {
                break;
            }
        }
        self.bytes += bytes;
        self.entries.push_back((inner, event));
    }
    fn wrap(
        &mut self,
        mailbox: &RelayMailbox,
        inner: &Event,
    ) -> Result<Event, crate::postoffice::opaque::MailboxError> {
        if let Some(event) = self.get(inner.id) {
            return Ok(event);
        }
        #[cfg(test)]
        {
            self.generated += 1;
        }
        let event = mailbox.wrap(inner)?;
        self.insert(inner.id, event.clone());
        Ok(event)
    }
}

/// `seen` avoids pulling the same retained blobs every three seconds. The
/// signed inner event remains the durable truth; restored hints are checked
/// against retained inner events and can be discarded without losing delivery.
struct OpaqueRoundStore<'a> {
    node: &'a Node,
    relay: PublicIdentity,
    log: EventLog,
    seen: HashSet<EventId>,
    authorize_upload: &'a (dyn Fn() -> bool + Sync),
    mailbox: &'a RelayMailbox,
    recipient: &'a PublicIdentity,
    conversation: Option<ConversationId>,
    outgoing: &'a [(EventId, EventId)],
    controls: &'a HashMap<EventId, Event>,
    wrappers: &'a Mutex<WrapperCache>,
}

impl SyncStore for OpaqueRoundStore<'_> {
    fn requires_channel_v5(&self, _conversation: &ConversationId) -> Result<bool, LogError> {
        Ok(false)
    }
    // Both legacy and federated mailboxes wrap every inner kind as Message.
    // Capability checks must not materialize and seal an upload page merely
    // to rediscover that invariant on every fingerprint probe and sync step.
    fn requires_channel_v2(&self, _conversation: &ConversationId) -> Result<bool, LogError> {
        Ok(false)
    }

    fn requires_channel_v3(&self, _conversation: &ConversationId) -> Result<bool, LogError> {
        Ok(false)
    }

    fn requires_channel_v4(&self, _conversation: &ConversationId) -> Result<bool, LogError> {
        Ok(false)
    }

    fn event_ids(&self, conversation: &ConversationId) -> Result<Vec<EventId>, LogError> {
        let mut ids = self.seen.clone();
        ids.extend(SyncStore::event_ids(&self.log, conversation)?);
        ids.extend(self.outgoing.iter().map(|(_, outer)| *outer));
        Ok(ids.into_iter().collect())
    }

    fn events_excluding(
        &self,
        conversation: &ConversationId,
        have: &HashSet<EventId>,
    ) -> Result<Vec<Event>, LogError> {
        if !self.node.relay_send_allowed(&self.relay) || !(self.authorize_upload)() {
            return Ok(Vec::new());
        }
        let wanted: HashSet<_> = self
            .outgoing
            .iter()
            .filter(|(_, outer)| !have.contains(outer))
            .map(|(inner, _)| *inner)
            .collect();
        let mut source = if let Some(conv) = self.conversation {
            self.node
                .sync_store(self.recipient)
                .lock()
                .expect("projection lock not poisoned")
                .authorized_event_page(&conv, &wanted, WRAPPER_PAGE_BYTES)?
        } else {
            Vec::new()
        };
        source.extend(
            self.controls
                .values()
                .filter(|event| wanted.contains(&event.id))
                .cloned(),
        );
        let mut used = 0usize;
        let mut page = Vec::new();
        for inner in source {
            let Ok(outer) = self
                .wrappers
                .lock()
                .expect("wrapper cache lock not poisoned")
                .wrap(self.mailbox, &inner)
            else {
                continue;
            };
            let bytes = outer.ciphertext.len().saturating_add(512);
            if !page.is_empty() && used.saturating_add(bytes) > WRAPPER_PAGE_BYTES {
                break;
            }
            used += bytes;
            page.push(outer);
        }
        // Incoming wrappers already belong to the remote peer. Only locally
        // projected wrappers need to be returned as reciprocal uploads.
        let _ = conversation;
        Ok(page)
    }

    fn ingest(&mut self, event: Event) -> Result<AppendOutcome, LogError> {
        if !self.node.relay_receive_allowed(&self.relay) {
            // Round-local only: do not mark ignored incoming data durably seen.
            self.seen.insert(event.id);
            return Ok(AppendOutcome::Duplicate);
        }
        if self.outgoing.iter().any(|(_, outer)| *outer == event.id) && event.verify_signed_event()
        {
            return Ok(AppendOutcome::Duplicate);
        }
        self.log.append(event)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::node) enum PublicationObservation {
    SelectedResults,
    QualifiedUnchanged,
    Deferred,
}
pub(in crate::node) struct PublicationProof {
    recipient: PublicIdentity,
    relay: PublicIdentity,
    conversation: ConversationId,
    controls: incremental::QuietControlProof,
    local: super::privacy_sync::HistorySyncStamp,
    privacy: u64,
    bridge: u64,
    federated: bool,
}
struct PublicationRound {
    confirmed: bool,
    legacy_confirmation_targets: Vec<(ConversationId, EventId)>,
    selected: Vec<(EventId, EventId)>,
    quiet: bool,
    proofs: Vec<PublicationProof>,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum MailboxIntent {
    Duplex,
    HistoryPublication,
    FileDispatch,
}

/// One control recovery worker owns this window across all groups, member
/// devices, offices, mailbox generations, route wakes and retry attempts.
/// Retain only timing and bounded work counts. A grant is never custody evidence.
#[derive(Clone, Default)]
pub(in crate::node) struct ControlHistoryBudget {
    window: std::sync::Arc<Mutex<ControlHistoryWindow>>,
    refusal: std::sync::Arc<std::sync::OnceLock<HistoryRefusal>>,
}

// A held middle page can wait longer than the ordinary selection lane.
// Keep that deadline on the attempt so first pages can still start.
struct HistoryRefusal {
    release: tokio::time::Instant,
    held_until: Option<tokio::time::Instant>,
    ordinary_retry: std::sync::atomic::AtomicBool,
}

enum HistoryCheck {
    Reserve,
    Preview { wrote: bool },
}

#[derive(Default)]
struct ControlHistoryWindow {
    selected: VecDeque<tokio::time::Instant>,
    probes: VecDeque<tokio::time::Instant>,
    resume_at: Option<tokio::time::Instant>,
    middle_until: Option<tokio::time::Instant>,
    pace: HistoryPace,
}

#[derive(Default)]
enum HistoryPace {
    #[default]
    Standard,
    Recovery {
        last_upload: Option<tokio::time::Instant>,
        held: Option<HeldPages>,
    },
}

// Worker-local pressure, independent of the number of groups or offices.
// This is never a receipt and cannot advance any selection.
struct HeldPages {
    count: usize,
    last: tokio::time::Instant,
}

impl HistoryPace {
    fn held_pages(&self, now: tokio::time::Instant) -> usize {
        match self {
            Self::Recovery {
                held: Some(run), ..
            } if now < run.last + 3 * ControlHistoryBudget::WINDOW => run.count,
            _ => 0,
        }
    }

    fn selection_limit(&self, now: tokio::time::Instant, batch: &HistoryBatch) -> usize {
        let limit = self.limit(now);
        // Rotating through several short histories can keep the worker
        // busy even when each prefix is small. Keep the first page, exact
        // targets, sparse work, the tail and the probe lane at normal pace.
        if limit < ControlHistoryBudget::LIMIT
            && let HistoryBatch::DensePage { prior_rows, .. } = batch
            && *prior_rows > 0
            && (*prior_rows >= (2 * ControlHistoryBudget::LIMIT) as u64
                || self.held_pages(now) >= ControlHistoryBudget::QUIET_PAGES)
        {
            return incremental::WRAPPER_PAGE_IDS;
        }
        limit
    }

    fn limit(&self, now: tokio::time::Instant) -> usize {
        match self {
            Self::Recovery { last_upload, .. }
                if last_upload.is_none_or(|at| at + ControlHistoryBudget::WINDOW <= now) =>
            {
                2 * incremental::WRAPPER_PAGE_IDS
            }
            _ => ControlHistoryBudget::LIMIT,
        }
    }
}

enum HistoryBatch {
    Selected(usize),
    // Only one page is charged. Later ranks bound a scheduling hint.
    DensePage { prior_rows: u64, following: usize },
    Probes { count: usize, reselect: usize },
}

impl ControlHistoryBudget {
    const LIMIT: usize = 4 * incremental::WRAPPER_PAGE_IDS;
    const QUIET_PAGES: usize = 2 * Self::LIMIT / incremental::WRAPPER_PAGE_IDS;
    // Four two-page windows followed by eight single-page windows.
    const HELD_PREFIX: u64 = (4 * Self::LIMIT) as u64;
    const SUSTAINED_PAGES: usize = Self::HELD_PREFIX as usize / incremental::WRAPPER_PAGE_IDS;
    const COALESCE: std::time::Duration = std::time::Duration::from_millis(500);
    pub(in crate::node) const WINDOW: std::time::Duration = std::time::Duration::from_secs(30);

    pub(in crate::node) fn background() -> Self {
        Self {
            window: std::sync::Arc::new(Mutex::new(ControlHistoryWindow {
                pace: HistoryPace::Recovery {
                    last_upload: None,
                    held: None,
                },
                ..Default::default()
            })),
            refusal: Default::default(),
        }
    }

    // Called after releasing the upload entry and finishing a whole dense
    // page. A sibling's acknowledged repair takes precedence over old work.
    fn note_held_page(&self) {
        let mut window = self.window.lock().expect("control history budget");
        let now = tokio::time::Instant::now();
        let count = window.pace.held_pages(now);
        if let HistoryPace::Recovery { last_upload, held } = &mut window.pace
            && last_upload.is_none_or(|at| at + Self::WINDOW <= now)
        {
            *held = Some(HeldPages {
                count: (count + 1).min(Self::SUSTAINED_PAGES),
                last: now,
            });
        }
    }

    // Only a successful upload can raise the background allowance. A probe,
    // reconnect or new job cannot renew it or erase either sliding queue.
    fn note_upload(&self) {
        let mut window = self.window.lock().expect("control history budget");
        let now = tokio::time::Instant::now();
        let was_quiet = window.pace.limit(now) < Self::LIMIT;
        window.middle_until = None;
        if let HistoryPace::Recovery { last_upload, held } = &mut window.pace {
            *last_upload = Some(now);
            *held = None;
        }
        // A sibling may have been refused while this upload was in flight.
        // Its attempt remains terminal. Let new attempts use the extra room
        // only when a whole page can fit in both lanes.
        if was_quiet
            && window.resume_at.is_some()
            && window.selected.len().max(window.probes.len()) + incremental::WRAPPER_PAGE_IDS
                <= Self::LIMIT
        {
            window.resume_at = None;
        }
    }

    // Admission is shared. A refusal belongs to the particular attempt even
    // if capacity becomes available while its channel is being released.
    pub(in crate::node) fn new_attempt(&self) -> Self {
        Self {
            window: self.window.clone(),
            refusal: Default::default(),
        }
    }

    pub(in crate::node) fn refused_at(&self) -> Option<tokio::time::Instant> {
        let refusal = self.refusal.get()?;
        Some(self.held_retry_at().unwrap_or(refusal.release))
    }

    fn history_only_refusal(&self) -> Option<&HistoryRefusal> {
        self.refusal.get().filter(|refusal| {
            !refusal
                .ordinary_retry
                .load(std::sync::atomic::Ordering::Acquire)
        })
    }

    pub(in crate::node) fn waiting_for_history(&self) -> bool {
        self.history_only_refusal().is_some()
    }

    pub(in crate::node) fn held_retry_at(&self) -> Option<tokio::time::Instant> {
        self.history_only_refusal()?.held_until
    }

    // Once direct and relay work have both returned, other failures and
    // unfinished direct work must retain the ordinary retry.
    pub(in crate::node) fn keep_ordinary_retry(&self) {
        if let Some(refusal) = self.refusal.get() {
            refusal
                .ordinary_retry
                .store(true, std::sync::atomic::Ordering::Release);
        }
    }

    pub(in crate::node) fn blocked(&self) -> bool {
        if let Some(at) = self.resume_at() {
            let _ = self.refusal.set(HistoryRefusal {
                release: at,
                held_until: None,
                ordinary_retry: false.into(),
            });
        }
        self.refused_at().is_some()
    }

    #[cfg(test)]
    pub(in crate::node) fn refuse_held_history_for_test(&self) {
        let page = incremental::WRAPPER_PAGE_IDS;
        let dense = |prior_rows| HistoryBatch::DensePage {
            prior_rows,
            following: 2 * page,
        };
        self.admit(dense(256 - page as u64)).unwrap();
        self.admit_probes(page, page).unwrap();
        assert!(
            self.check_batch(dense(256), HistoryCheck::Preview { wrote: false })
                .is_err()
        );
    }

    #[cfg(test)]
    pub(in crate::node) fn exhaust_selection_for_test(&self) {
        let limit = self
            .window
            .lock()
            .unwrap()
            .pace
            .limit(tokio::time::Instant::now());
        self.admit(HistoryBatch::Selected(limit)).unwrap();
        assert!(self.admit(HistoryBatch::Selected(1)).is_err());
    }

    pub(in crate::node) fn resume_at(&self) -> Option<tokio::time::Instant> {
        self.window
            .lock()
            .expect("control history budget")
            .resume_at
            .filter(|at| *at > tokio::time::Instant::now())
    }

    fn admit_probes(
        &self,
        count: usize,
        reselect: usize,
    ) -> Result<(), super::session::SessionError> {
        self.admit(HistoryBatch::Probes { count, reselect })
    }

    fn release_for(
        admitted: &VecDeque<tokio::time::Instant>,
        count: usize,
        limit: usize,
    ) -> Option<tokio::time::Instant> {
        debug_assert!(count <= limit);
        // After a repair burst expires, the queue can exceed the quiet
        // limit. Wait for the whole excess and the next batch to fit.
        let index = (admitted.len() + count).checked_sub(limit + 1)?;
        Some(admitted[index] + Self::WINDOW)
    }

    // Reserve the whole batch before sending its first frame. Never leave
    // unread answers on the stream or promote a partially visited page.
    fn admit(&self, batch: HistoryBatch) -> Result<(), super::session::SessionError> {
        self.check_batch(batch, HistoryCheck::Reserve)
    }

    // The prefix can only predict a refusal. Success reserves nothing, so
    // another worker can still spend the capacity before real admission.
    fn check_batch(
        &self,
        batch: HistoryBatch,
        check: HistoryCheck,
    ) -> Result<(), super::session::SessionError> {
        let (count, reselect) = match batch {
            HistoryBatch::Selected(count) => (count, None),
            HistoryBatch::DensePage { .. } => (incremental::WRAPPER_PAGE_IDS, None),
            HistoryBatch::Probes { count, reselect } => (count, Some(reselect)),
        };
        if count == 0 {
            return Ok(());
        }
        let mut window = self.window.lock().expect("control history budget");
        let now = tokio::time::Instant::now();
        let limit = window.pace.selection_limit(now, &batch);
        // Rotating groups can fill every quiet window even while each
        // individual cursor is yielding. Space only long middle pages.
        let sustained = matches!(batch, HistoryBatch::DensePage { prior_rows, following }
                if prior_rows > 0 && following > incremental::WRAPPER_PAGE_IDS)
            && window.pace.held_pages(now) >= Self::SUSTAINED_PAGES;
        let middle_until = window.middle_until.filter(|at| sustained && *at > now);
        let admitted = if reselect.is_some() {
            &mut window.probes
        } else {
            &mut window.selected
        };
        while admitted
            .front()
            .is_some_and(|start| *start + Self::WINDOW <= now)
        {
            admitted.pop_front();
        }
        if admitted.len() + count <= limit {
            if let Some(at) = middle_until {
                // No shared refusal. The ordinary lane has capacity and
                // unrelated work can still use it before this deadline.
                return self.refuse(window, at, Some(at));
            }
            if matches!(check, HistoryCheck::Reserve) {
                admitted.extend(std::iter::repeat_n(now, count));
                if sustained {
                    // Only a reservation starts this interval. Another
                    // preview, refusal or route wake cannot extend it.
                    window.middle_until = Some(now + 2 * Self::WINDOW);
                }
            }
            return Ok(());
        }
        // A rejected probe ends the stream. Only its retry must reserve
        // both the probes and the unfinished selection again.
        let release_at = |limit| {
            let lane = if reselect.is_some() {
                &window.probes
            } else {
                &window.selected
            };
            let at = Self::release_for(lane, count, limit).expect("saturated history lane");
            reselect
                .filter(|&rows| rows > 0)
                .and_then(|rows| Self::release_for(&window.selected, rows, limit))
                .map_or(at, |other| at.max(other))
        };
        let mut release = release_at(limit);
        // Account for a repair burst expiring before reconnect. An idle
        // reset can raise the limit. Never delay this retry for extra pages.
        let next_limit = limit.min(window.pace.selection_limit(release, &batch));
        if next_limit < limit {
            release = release_at(next_limit);
        }
        // A saturated long run can otherwise reopen a stream for every
        // page in the preceding burst. Wait only for whole pages already
        // due close to the first release. Never chain the grace period.
        if let HistoryBatch::DensePage { following, .. } = batch
            && window.selected.len() >= next_limit
        {
            let cutoff = release + Self::COALESCE;
            let wanted = count + following.min(next_limit - count);
            for rows in (2 * count..=wanted).step_by(count) {
                let Some(at) = Self::release_for(&window.selected, rows, next_limit) else {
                    break;
                };
                if at > cutoff || window.pace.selection_limit(at, &batch) < next_limit {
                    break;
                }
                release = at;
            }
        }
        // A refused preview follows a page actually acknowledged on this
        // stream. A cold checkout refused by a sibling has no such evidence.
        // Leave the last two pages, active repairs and sparse work alone.
        let held = matches!(check, HistoryCheck::Preview { wrote: false })
            && matches!(batch, HistoryBatch::DensePage { prior_rows, following }
                if (prior_rows >= Self::HELD_PREFIX || sustained)
                    && following > incremental::WRAPPER_PAGE_IDS)
            && matches!(window.pace, HistoryPace::Recovery { last_upload, .. }
                if last_upload.is_none_or(|at| at + Self::WINDOW * 2 <= now));
        // A sibling may have reserved a middle page after both workers
        // passed preflight. Even when the shared lane is full, honor an
        // existing later deadline for this page only. Other work can use
        // the first release, including a concurrent direct retry.
        let held_until = if held {
            Some(release + Self::WINDOW)
        } else {
            middle_until.filter(|at| *at > release)
        };
        window.resume_at = Some(release);
        self.refuse(window, release, held_until)
    }

    fn refuse(
        &self,
        window: std::sync::MutexGuard<'_, ControlHistoryWindow>,
        release: tokio::time::Instant,
        held_until: Option<tokio::time::Instant>,
    ) -> Result<(), super::session::SessionError> {
        let _ = self.refusal.set(HistoryRefusal {
            release,
            held_until,
            ordinary_retry: false.into(),
        });
        drop(window);
        use crate::storage::work_summary::{Activity, activity};
        activity(Activity::ControlHistoryLimited);
        Err(super::session::SessionError::ResourceUnavailable)
    }
}

/// Reports a fully consumed remote prefix to this pass's watch owner.
/// The owner discards all reports if any exchange is interrupted.
pub(super) type CoveredMailbox<'a> =
    dyn Fn(&mesh_talk_protocol::mailbox::rpc::MailboxCursor) + Sync + 'a;

#[derive(Clone, Copy)]
pub(in crate::node) enum RoundObservation<'a> {
    None,
    Publication(
        &'a ControlHistoryBudget,
        Option<&'a super::profile_io::ContactProfileIds>,
    ),
    ControlReplay(&'a super::channels::ControlReplayTargets),
    Drain(&'a DrainBudget, Option<&'a CoveredMailbox<'a>>),
    // Observe the same local work and waits as a duplex drain. Only
    // Drain may renew its idle allowance on admitted incoming entries.
    SiblingHistory(&'a DrainBudget),
}

impl<'a> RoundObservation<'a> {
    fn drain_budget(self) -> Option<&'a DrainBudget> {
        match self {
            Self::Drain(budget, _) | Self::SiblingHistory(budget) => Some(budget),
            Self::None | Self::Publication(..) | Self::ControlReplay(_) => None,
        }
    }

    // Capture only a live idle deadline. An already overdue network step
    // or an earlier fairness cap cannot be blamed on local preparation.
    fn start_preparation(self, phase: DrainPhase) -> Option<tokio::time::Instant> {
        self.phase(phase);
        let budget = self.drain_budget()?;
        let idle = *budget.idle.lock().expect("drain deadline");
        (idle <= budget.hard && tokio::time::Instant::now() < idle).then_some(idle)
    }

    fn check_preparation(
        self,
        deadline: Option<tokio::time::Instant>,
    ) -> Result<(), super::session::SessionError> {
        // Synchronous selection can outlive timeout_at within one poll.
        // No new request has left this node, so preserve route health.
        if deadline.is_some_and(|end| tokio::time::Instant::now() >= end) {
            return Err(super::session::SessionError::ResourceUnavailable);
        }
        Ok(())
    }

    fn phase(self, phase: DrainPhase) {
        if let Some(budget) = self.drain_budget() {
            budget.set_phase(phase);
        }
    }
}

/// One authenticated peer turn, including dial and both mailbox generations.
/// Only the owning future can report progress. No timer or task survives it.
pub(super) struct DrainBudget {
    allowance: std::time::Duration,
    idle: Mutex<tokio::time::Instant>,
    phase: Mutex<DrainPhase>,
    probe_answered: std::sync::atomic::AtomicBool,
    hard: tokio::time::Instant,
}

impl DrainBudget {
    pub(super) fn new(allowance: std::time::Duration) -> Self {
        let now = tokio::time::Instant::now();
        Self {
            allowance,
            idle: Mutex::new(now + allowance),
            phase: Mutex::new(DrainPhase::Gate),
            probe_answered: std::sync::atomic::AtomicBool::new(false),
            hard: now + (allowance * 3).min(super::route_timing::MAX_CONTROL_DEADLINE),
        }
    }

    // Only the owning future writes the phase. Read it after the attempt
    // returns or is dropped. Phase changes never renew the idle deadline.
    pub(super) fn set_phase(&self, phase: DrainPhase) {
        *self.phase.lock().expect("drain phase") = phase;
    }

    pub(super) fn phase(&self) -> DrainPhase {
        *self.phase.lock().expect("drain phase")
    }

    // Both mailbox generations negotiate. Even a legacy reply ends replay
    // eligibility for the entire peer turn, regardless of imported row count.
    pub(super) fn awaiting_first_probe(&self) -> bool {
        self.phase() == DrainPhase::Negotiate && !self.probe_answered.load(Ordering::Relaxed)
    }

    fn begin_turn(&self) {
        // A previous step may already have crossed its deadline within one poll.
        // Only time spent yielding a live turn is local scheduling pressure.
        let idle = *self.idle.lock().expect("drain deadline");
        if tokio::time::Instant::now() < idle.min(self.hard) {
            self.set_phase(DrainPhase::Turn);
        }
    }

    fn admitted(&self) {
        let now = tokio::time::Instant::now();
        let mut idle = self.idle.lock().expect("drain deadline");
        if now < *idle && now < self.hard {
            *idle = now + self.allowance;
        }
    }

    pub(super) async fn run<F: std::future::Future>(
        &self,
        attempt: F,
    ) -> Result<F::Output, DrainExpiry> {
        tokio::pin!(attempt);
        loop {
            let deadline = *self.idle.lock().expect("drain deadline");
            if deadline <= tokio::time::Instant::now() && deadline <= self.hard {
                return Err(if self.phase() == DrainPhase::Turn {
                    DrainExpiry::LocalTurn
                } else {
                    DrainExpiry::Stalled
                });
            }
            if self.hard <= tokio::time::Instant::now() {
                return Err(DrainExpiry::Yield);
            }
            let until = deadline.min(self.hard);
            if let Some(result) = super::route_timing::poll_before(until, attempt.as_mut()).await {
                return Ok(result);
            }
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum DrainExpiry {
    Stalled,
    LocalTurn,
    Yield,
}

/// Transport progress is separate from retained event custody. Semantic
/// completion survives restart only after its owning durable fact is proved.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ProcessedWrapper {
    Retained(EventId),
    DurableSemantic,
    SessionOnly,
}

/// Only a background control replay without an exact target may leave
/// an old completion untouched across a proven unrelated route change.
#[derive(Clone, Copy, PartialEq, Eq)]
enum HistoryReplay {
    Exact,
    Background,
    KeptCompletion,
}

/// One mailbox projection retained only between complete protocol exchanges.
/// Cancellation requires discarding this state together with its channel.
/// Retains principal-bound IDs and a two-MiB wrapper cache. Outgoing pages are
/// authorized afresh without cloning full ciphertext history. Each deterministic
/// wrapper is generated for its ID and again only when its upload page misses
/// the bounded cache; ordinary streamed transfer therefore performs O(N) wraps.
pub(in crate::node) struct OpaqueMailboxProgress {
    intent: MailboxIntent,
    control_history: Option<ControlHistoryBudget>,
    history_replay: HistoryReplay,
    mailbox: RelayMailbox,
    recipient: PublicIdentity,
    relay: PublicIdentity,
    dispatch_identity: Option<(ConversationId, EventId)>,
    identity_controls: Option<Vec<Event>>,
    consent_offers: Option<Vec<(ConversationId, EventId)>>,
    conversation: Option<ConversationId>,
    sync: super::session::SyncProgress,
    uploaded: Vec<(EventId, EventId)>,
    deferred_events: HashSet<EventId>,
    rejected_wrapper: Option<EventId>,
    missing_parents: Option<(EventId, Vec<EventId>)>,
    required_parent: Option<EventId>,
    processed_events: HashMap<EventId, ProcessedWrapper>,
    assembled: std::collections::VecDeque<(EventId, Event)>,
    wrapper_ids: HashMap<EventId, EventId>,
    wrappers: Mutex<WrapperCache>,
    incremental: incremental::Mode,
    uninvited_channels: super::privacy_sync::UninvitedChannelStaging,
}

impl OpaqueMailboxProgress {
    fn open_history(
        &self,
        outer: &Event,
    ) -> Result<Event, crate::postoffice::opaque::MailboxError> {
        if let Some((_, event)) = self.assembled.iter().find(|(id, _)| *id == outer.id) {
            return Ok(event.clone());
        }
        self.mailbox.open(outer)
    }

    pub(in crate::node) fn new(
        relay: &PublicIdentity,
        recipient: &PublicIdentity,
        conversation: Option<ConversationId>,
        mailbox: RelayMailbox,
    ) -> Self {
        Self {
            intent: MailboxIntent::Duplex,
            control_history: None,
            history_replay: HistoryReplay::Exact,
            mailbox,
            recipient: recipient.clone(),
            relay: relay.clone(),
            dispatch_identity: None,
            identity_controls: None,
            consent_offers: None,
            conversation,
            sync: super::session::SyncProgress::default(),
            uploaded: Vec::new(),
            deferred_events: HashSet::new(),
            rejected_wrapper: None,
            missing_parents: None,
            required_parent: None,
            processed_events: HashMap::new(),
            assembled: Default::default(),
            wrapper_ids: HashMap::new(),
            wrappers: Mutex::new(WrapperCache::default()),
            incremental: incremental::Mode::default(),
            uninvited_channels: super::privacy_sync::UninvitedChannelStaging::new(relay),
        }
    }

    /// Publish one conversation without duplicating the dedicated inbox drain.
    /// Legacy endpoints retain their existing duplex compatibility exchange.
    pub(in crate::node) fn new_history_publication(
        relay: &PublicIdentity,
        recipient: &PublicIdentity,
        conversation: ConversationId,
        mailbox: RelayMailbox,
    ) -> Self {
        let mut progress = Self::new(relay, recipient, Some(conversation), mailbox);
        progress.intent = MailboxIntent::HistoryPublication;
        progress
    }

    /// A genuine queued file request owns whole-file dispatch recovery. Its
    /// source watermark must not alias archival publication or inbox progress.
    pub(in crate::node) fn new_file_dispatch(
        relay: &PublicIdentity,
        recipient: &PublicIdentity,
        conversation: ConversationId,
        mailbox: RelayMailbox,
        dispatch_identity: Option<(ConversationId, EventId)>,
    ) -> Self {
        let mut progress = Self::new(relay, recipient, Some(conversation), mailbox);
        progress.intent = MailboxIntent::FileDispatch;
        progress.dispatch_identity = dispatch_identity;
        progress
    }

    pub(in crate::node) fn mailbox_id(&self) -> ConversationId {
        self.mailbox.id()
    }

    pub(in crate::node) fn uploaded(&self) -> &[(EventId, EventId)] {
        &self.uploaded
    }

    fn defer_event(&mut self, outer: EventId) -> Result<(), super::session::SessionError> {
        if self.deferred_events.len() >= MAX_DEFERRED_EVENTS
            && !self.deferred_events.contains(&outer)
        {
            return Err(super::session::SessionError::NoProgress);
        }
        self.deferred_events.insert(outer);
        Ok(())
    }
}

struct SelectedOpaqueControl {
    id: EventId,
    kind: SelectedOpaqueControlKind,
}

enum SelectedOpaqueControlKind {
    Identity(Vec<(ConversationId, EventId)>),
    Consent(ConversationId, EventId),
}

impl SelectedOpaqueControl {
    // A prepared consent already binds this exact offer. Queue only its IDs.
    // Selection still resolves the live control and requires the same event ID.
    fn from_prepared(event: Event, consent: Option<(ConversationId, EventId)>) -> Self {
        let kind = match consent {
            Some((file, manifest)) => SelectedOpaqueControlKind::Consent(file, manifest),
            None => SelectedOpaqueControlKind::Identity(
                super::file_message_identity::bundle_references(&event),
            ),
        };
        Self { id: event.id, kind }
    }
}

impl Node {
    pub(super) fn short_attachment_deadline(
        &self,
        file: ConversationId,
        offer: EventId,
    ) -> Result<Option<u64>, LogError> {
        let entry = self
            .received_files
            .lock()
            .expect("file rows lock")
            .entry(offer)?
            .ok_or(LogError::RelayMailboxUnavailable)?;
        let manifest = super::files::validated_manifest(&entry.plaintext)
            .filter(|manifest| manifest.file_conv() == file)
            .ok_or(LogError::RelayMailboxUnavailable)?;
        let (expiry, _) =
            crate::expiry::split(&entry.plaintext).ok_or(LogError::RelayMailboxUnavailable)?;
        Ok(crate::postoffice::short_attachment_deadline(
            manifest.size(),
            entry.wall_clock,
            expiry,
        ))
    }

    pub(super) async fn pull_short_attachment_from_post_office(
        &self,
        file: ConversationId,
        offer: EventId,
        author: &PublicIdentity,
        cursor: usize,
    ) -> Result<(), super::node::NodeError> {
        if self.attachment_consent_status(file)?
            != Some(super::attachment_consent::ReceiveDecision::Accepted)
        {
            return Ok(());
        }
        let Some(expiry) = self.short_attachment_deadline(file, offer)? else {
            return Ok(());
        };
        if expiry <= super::node::now_millis() / 1000 {
            return Ok(());
        }
        let candidates = self.post_office_drain_candidates();
        if candidates.is_empty() {
            return Ok(());
        }
        let relay = &candidates[cursor % candidates.len()];
        for federated in [false, true] {
            if federated && !self.bridge_directory_allowed() {
                continue;
            }
            let Ok(mailbox) = RelayMailbox::short_attachment(
                &self.identity,
                author,
                (!federated).then_some(&relay.public),
                file,
                expiry,
            ) else {
                continue;
            };
            let attempt = async {
                let mut channel = self.privacy_sync_dial(relay.addr, &relay.public).await?;
                let mut progress = OpaqueMailboxProgress::new(&relay.public, author, None, mailbox);
                while !self
                    .advance_opaque_mailbox_if(&mut channel, &mut progress, &|| false)
                    .await?
                {
                    if !self.relay_receive_allowed(&relay.public)
                        || (federated && !self.bridge_directory_allowed())
                    {
                        return Err(super::session::SessionError::ResourceUnavailable);
                    }
                }
                self.recycle_sync_channel(channel);
                Ok::<_, super::session::SessionError>(())
            };
            if matches!(
                tokio::time::timeout(super::delivery_runtime::RELAY_EXCHANGE_TIMEOUT, attempt)
                    .await,
                Ok(Err(super::session::SessionError::ShortCustodyUnsupported))
            ) {
                self.record_attachment_relay_notice(
                    file,
                    super::AttachmentRelayNotice::ShortCustodyUnsupported,
                );
            }
            if self.file_progress(file)?.is_some_and(|p| p.done >= p.total) {
                break;
            }
        }
        Ok(())
    }

    /// A linked device can leave a sent copy without ever announcing itself.
    /// This path never uploads local history or initiates a legacy mailbox.
    pub(in crate::node) async fn receive_sibling_history<IO>(
        &self,
        channel: &mut crate::transport::SecureChannel<IO>,
        sibling: &PublicIdentity,
        budget: &DrainBudget,
    ) -> Result<(), super::session::SessionError>
    where
        IO: AsyncRead + AsyncWrite + Unpin + Send,
    {
        let mailbox = RelayMailbox::federated(&self.identity, sibling)
            .map_err(|e| super::session::SessionError::Serialization(e.to_string()))?;
        let mut progress =
            OpaqueMailboxProgress::new(channel.peer_identity(), sibling, None, mailbox);
        while self.bridge_directory_allowed()
            && self.relay_receive_allowed(channel.peer_identity())
            && self.device_sync_policy().history
            && self.certified_sibling(sibling)
        {
            if self
                .advance_opaque_mailbox_observing(
                    channel,
                    &mut progress,
                    &|| false,
                    RoundObservation::SiblingHistory(budget),
                )
                .await?
            {
                break;
            }
        }
        Ok(())
    }

    pub(super) async fn drain_opaque_relay<IO: AsyncRead + AsyncWrite + Unpin + Send>(
        &self,
        channel: &mut crate::transport::SecureChannel<IO>,
        recipient: &PublicIdentity,
        budget: &DrainBudget,
        covered: Option<&CoveredMailbox<'_>>,
    ) -> Result<(), super::session::SessionError> {
        self.opaque_relay_round_with_intent_observing(
            channel,
            recipient,
            None,
            None,
            MailboxIntent::Duplex,
            RoundObservation::Drain(budget, covered),
        )
        .await
        .map(|_| ())
    }

    /// Reconcile one pairwise mailbox, uploading only events authorized for
    /// `recipient`. Every event returned by the relay is decrypted and passed
    /// through the ordinary local admission gate before it is surfaced.
    pub(in crate::node) async fn opaque_relay_round<IO>(
        &self,
        channel: &mut crate::transport::SecureChannel<IO>,
        recipient: &PublicIdentity,
        conversation: Option<ConversationId>,
    ) -> Result<Vec<(EventId, EventId)>, super::session::SessionError>
    where
        IO: AsyncRead + AsyncWrite + Unpin + Send,
    {
        self.opaque_relay_round_for(channel, recipient, conversation, None)
            .await
    }

    pub(in crate::node) async fn opaque_relay_round_for<IO>(
        &self,
        channel: &mut crate::transport::SecureChannel<IO>,
        recipient: &PublicIdentity,
        conversation: Option<ConversationId>,
        confirm: Option<EventId>,
    ) -> Result<Vec<(EventId, EventId)>, super::session::SessionError>
    where
        IO: AsyncRead + AsyncWrite + Unpin + Send,
    {
        self.opaque_relay_round_with_intent(
            channel,
            recipient,
            conversation,
            confirm,
            MailboxIntent::Duplex,
        )
        .await
    }

    /// Publish history without making every outgoing scope drain the same inbox.
    pub(in crate::node) async fn publish_history_with_custody<IO>(
        &self,
        channel: &mut crate::transport::SecureChannel<IO>,
        recipient: &PublicIdentity,
        conversation: ConversationId,
        confirm: Option<EventId>,
    ) -> Result<(Vec<(EventId, EventId)>, bool), super::session::SessionError>
    where
        IO: AsyncRead + AsyncWrite + Unpin + Send,
    {
        self.publish_history_round(
            channel,
            recipient,
            conversation,
            confirm,
            RoundObservation::None,
        )
        .await
    }

    pub(in crate::node) async fn publish_history_round<IO>(
        &self,
        channel: &mut crate::transport::SecureChannel<IO>,
        recipient: &PublicIdentity,
        conversation: ConversationId,
        confirm: Option<EventId>,
        observe: RoundObservation<'_>,
    ) -> Result<(Vec<(EventId, EventId)>, bool), super::session::SessionError>
    where
        IO: AsyncRead + AsyncWrite + Unpin + Send,
    {
        if !self.relay_send_allowed(channel.peer_identity()) {
            return Ok((Vec::new(), false));
        }
        let privacy = self.privacy.generation.load(Ordering::SeqCst);
        let bridge = self.bridge_generation.load(Ordering::SeqCst);
        let publication = self
            .opaque_relay_round_with_intent_observing(
                channel,
                recipient,
                Some(conversation),
                confirm,
                MailboxIntent::HistoryPublication,
                observe,
            )
            .await?;
        let mut held = publication.confirmed;
        for (mailbox, outer) in publication.legacy_confirmation_targets {
            if held {
                break;
            }
            held = super::session::request_durable_have(channel, mailbox, outer).await?;
        }
        // The second mailbox may suspend after the first one has answered.
        if held
            && (!channel.io_admitted()
                || !self.relay_send_allowed(channel.peer_identity())
                || privacy != self.privacy.generation.load(Ordering::SeqCst)
                || bridge != self.bridge_generation.load(Ordering::SeqCst))
        {
            return Err(super::session::SessionError::UnexpectedMessage);
        }
        Ok((publication.selected, held))
    }

    pub(super) async fn confirm_history_relay_custody<IO>(
        &self,
        channel: &mut crate::transport::SecureChannel<IO>,
        recipient: &PublicIdentity,
        conversation: ConversationId,
        event: EventId,
    ) -> Result<bool, super::session::SessionError>
    where
        IO: AsyncRead + AsyncWrite + Unpin + Send,
    {
        Ok(self
            .publish_history_with_custody(channel, recipient, conversation, Some(event))
            .await?
            .1)
    }

    pub(in crate::node) fn publication_proofs_current(
        &self,
        proofs: &[PublicationProof],
    ) -> Result<bool, super::session::SessionError> {
        for proof in proofs {
            if !self.relay_send_allowed(&proof.relay)
                || self.privacy.generation.load(Ordering::SeqCst) != proof.privacy
                || self.bridge_generation.load(Ordering::SeqCst) != proof.bridge
                || (proof.federated && !self.bridge_directory_allowed())
            {
                return Ok(false);
            }
            if !self.quiet_control_proof_current(&proof.controls, &proof.recipient)? {
                return Ok(false);
            }
            let current = self
                .sync_store(&proof.recipient)
                .lock()
                .expect("projection")
                .history_sync_stamp(&proof.conversation)?;
            if current.as_ref() != Some(&proof.local) {
                return Ok(false);
            }
        }
        Ok(!proofs.is_empty())
    }

    pub(in crate::node) async fn observe_history_publication<IO>(
        &self,
        channel: &mut crate::transport::SecureChannel<IO>,
        recipient: &PublicIdentity,
        conversation: ConversationId,
        mode: RoundObservation<'_>,
    ) -> Result<
        (
            Vec<(EventId, EventId)>,
            PublicationObservation,
            Vec<PublicationProof>,
        ),
        super::session::SessionError,
    >
    where
        IO: AsyncRead + AsyncWrite + Unpin + Send,
    {
        let result = self
            .opaque_relay_round_with_intent_observing(
                channel,
                recipient,
                Some(conversation),
                None,
                MailboxIntent::HistoryPublication,
                mode,
            )
            .await?;
        let observation = if !result.selected.is_empty() {
            PublicationObservation::SelectedResults
        } else if result.quiet {
            PublicationObservation::QualifiedUnchanged
        } else {
            PublicationObservation::Deferred
        };
        Ok((result.selected, observation, result.proofs))
    }

    async fn opaque_relay_round_with_intent<IO>(
        &self,
        channel: &mut crate::transport::SecureChannel<IO>,
        recipient: &PublicIdentity,
        conversation: Option<ConversationId>,
        confirm: Option<EventId>,
        intent: MailboxIntent,
    ) -> Result<Vec<(EventId, EventId)>, super::session::SessionError>
    where
        IO: AsyncRead + AsyncWrite + Unpin + Send,
    {
        Ok(self
            .opaque_relay_round_with_intent_observing(
                channel,
                recipient,
                conversation,
                confirm,
                intent,
                RoundObservation::None,
            )
            .await?
            .selected)
    }

    async fn opaque_relay_round_with_intent_observing<IO>(
        &self,
        channel: &mut crate::transport::SecureChannel<IO>,
        recipient: &PublicIdentity,
        conversation: Option<ConversationId>,
        confirm: Option<EventId>,
        intent: MailboxIntent,
        observe: RoundObservation<'_>,
    ) -> Result<PublicationRound, super::session::SessionError>
    where
        IO: AsyncRead + AsyncWrite + Unpin + Send,
    {
        if !self.relay_send_allowed(channel.peer_identity())
            && !self.relay_receive_allowed(channel.peer_identity())
        {
            return Ok(PublicationRound {
                selected: Vec::new(),
                confirmed: false,
                legacy_confirmation_targets: Vec::new(),
                quiet: false,
                proofs: Vec::new(),
            });
        }
        let legacy = RelayMailbox::new(&self.identity, recipient, channel.peer_identity())
            .map_err(|e| super::session::SessionError::Serialization(e.to_string()))?;
        // Start the copy that can cross offices before compatibility work.
        // Route hints only change order. Each scope keeps its own admission,
        // exact custody check and publication generation.
        let cross_site = confirm.is_some()
            && intent == MailboxIntent::HistoryPublication
            && self.bridge_directory_allowed()
            && self
                .roster
                .lock()
                .expect("roster lock")
                .get(&recipient.user_id())
                .is_some_and(|peer| peer.public == *recipient && !peer.has_direct_route());
        let (first, remaining) = if cross_site {
            let federated = RelayMailbox::federated(&self.identity, recipient)
                .map_err(|e| super::session::SessionError::Serialization(e.to_string()))?;
            (federated, Some(legacy))
        } else {
            (legacy, None)
        };
        let mut uploaded = self
            .opaque_mailbox_round_confirmed_observing(
                channel,
                recipient,
                conversation,
                first,
                confirm,
                intent,
                observe,
            )
            .await?;
        let second = match remaining {
            Some(legacy) => legacy,
            None if self.bridge_directory_allowed() => {
                RelayMailbox::federated(&self.identity, recipient)
                    .map_err(|e| super::session::SessionError::Serialization(e.to_string()))?
            }
            None => return Ok(uploaded),
        };
        let next = self
            .opaque_mailbox_round_confirmed_observing(
                channel,
                recipient,
                conversation,
                second,
                confirm,
                intent,
                observe,
            )
            .await?;
        uploaded.quiet &= next.quiet;
        uploaded.selected.extend(next.selected);
        uploaded.confirmed |= next.confirmed;
        uploaded
            .legacy_confirmation_targets
            .extend(next.legacy_confirmation_targets);
        uploaded.proofs.extend(next.proofs);
        Ok(uploaded)
    }

    #[cfg(test)]
    async fn opaque_mailbox_round<IO>(
        &self,
        channel: &mut crate::transport::SecureChannel<IO>,
        recipient: &PublicIdentity,
        conversation: Option<ConversationId>,
        mailbox: RelayMailbox,
    ) -> Result<Vec<(EventId, EventId)>, super::session::SessionError>
    where
        IO: AsyncRead + AsyncWrite + Unpin + Send,
    {
        self.opaque_mailbox_round_confirmed(
            channel,
            recipient,
            conversation,
            mailbox,
            None,
            MailboxIntent::Duplex,
        )
        .await
    }

    #[cfg(test)]
    async fn opaque_mailbox_round_confirmed<IO>(
        &self,
        channel: &mut crate::transport::SecureChannel<IO>,
        recipient: &PublicIdentity,
        conversation: Option<ConversationId>,
        mailbox: RelayMailbox,
        confirm: Option<EventId>,
        intent: MailboxIntent,
    ) -> Result<Vec<(EventId, EventId)>, super::session::SessionError>
    where
        IO: AsyncRead + AsyncWrite + Unpin + Send,
    {
        Ok(self
            .opaque_mailbox_round_confirmed_observing(
                channel,
                recipient,
                conversation,
                mailbox,
                confirm,
                intent,
                RoundObservation::None,
            )
            .await?
            .selected)
    }

    async fn opaque_mailbox_round_confirmed_observing<IO>(
        &self,
        channel: &mut crate::transport::SecureChannel<IO>,
        recipient: &PublicIdentity,
        conversation: Option<ConversationId>,
        mailbox: RelayMailbox,
        confirm: Option<EventId>,
        intent: MailboxIntent,
        observe: RoundObservation<'_>,
    ) -> Result<PublicationRound, super::session::SessionError>
    where
        IO: AsyncRead + AsyncWrite + Unpin + Send,
    {
        let privacy = self.privacy.generation.load(Ordering::SeqCst);
        let bridge = self.bridge_generation.load(Ordering::SeqCst);
        let mut progress = match intent {
            MailboxIntent::Duplex => OpaqueMailboxProgress::new(
                channel.peer_identity(),
                recipient,
                conversation,
                mailbox,
            ),
            MailboxIntent::HistoryPublication => OpaqueMailboxProgress::new_history_publication(
                channel.peer_identity(),
                recipient,
                conversation.ok_or(super::session::SessionError::UnexpectedMessage)?,
                mailbox,
            ),
            MailboxIntent::FileDispatch => OpaqueMailboxProgress::new_file_dispatch(
                channel.peer_identity(),
                recipient,
                conversation.ok_or(super::session::SessionError::UnexpectedMessage)?,
                mailbox,
                None,
            ),
        };
        if intent == MailboxIntent::HistoryPublication {
            // Ordinary relay confirmations do not set priority_target.
            // Only this boundary knows whether a confirmation was requested.
            if confirm.is_none() && matches!(observe, RoundObservation::ControlReplay(_)) {
                progress.history_replay = HistoryReplay::Background;
            }
            progress.control_history = match observe {
                RoundObservation::ControlReplay(targets) => Some(targets.history.clone()),
                RoundObservation::Publication(history, _) => Some(history.clone()),
                _ => None,
            };
        }
        // Modern negotiation yields before any history rows. Arm the target
        // once for this exchange only. Legacy duplex keeps its original order.
        let mut priority = confirm.filter(|_| {
            intent == MailboxIntent::HistoryPublication
                && RelayMailbox::is_federated_id(&progress.mailbox.id())
        });
        let contact = match observe {
            RoundObservation::Publication(_, contact) => contact,
            _ => None,
        };
        let federated = RelayMailbox::is_federated_id(&progress.mailbox.id());
        let current = || {
            contact.is_none()
                || (self.privacy.generation.load(Ordering::SeqCst) == privacy
                    && (!federated
                        || (self.bridge_directory_allowed()
                            && self.bridge_generation.load(Ordering::SeqCst) == bridge)))
        };
        loop {
            let done = self
                .advance_opaque_mailbox_observing(channel, &mut progress, &current, observe)
                .await?;
            if let Some(target) = priority.take()
                && let incremental::Mode::Active(active) = &mut progress.incremental
            {
                active.priority_target = Some(target);
            }
            if done {
                break;
            }
        }
        if let Some(ids) = contact
            && let incremental::Mode::Active(active) = &progress.incremental
        {
            if !current() || !channel.io_admitted() || !self.relay_send_allowed(&progress.relay) {
                return Err(super::session::SessionError::UnexpectedMessage);
            }
            // A continuation can finish an older finite DM cut after a new
            // profile was appended. Preserve its progress without crediting
            // the new publication for unrelated records.
            if !active.history_skipped
                && !ids
                    .ids()
                    .all(|id| progress.uploaded.iter().any(|(inner, _)| *inner == id))
            {
                return Err(super::session::SessionError::NoProgress);
            }
        }
        let mut confirmed = false;
        let mut legacy_confirmation_targets = Vec::new();
        if let Some(inner) = confirm {
            if !channel.io_admitted() {
                return Err(super::session::SessionError::UnexpectedMessage);
            }
            let relay = progress.relay.clone();
            let federated = RelayMailbox::is_federated_id(&progress.mailbox.id());
            let privacy = self.privacy.generation.load(Ordering::SeqCst);
            let bridge = self.bridge_generation.load(Ordering::SeqCst);
            let current = || {
                self.relay_send_allowed(&relay)
                    && self.privacy.generation.load(Ordering::SeqCst) == privacy
                    && (!federated
                        || (self.bridge_directory_allowed()
                            && self.bridge_generation.load(Ordering::SeqCst) == bridge))
            };
            let modern_publication = intent == MailboxIntent::HistoryPublication
                && matches!(progress.incremental, incremental::Mode::Active(_));
            let source = if modern_publication {
                let conversation = progress.conversation.ok_or(LogError::StaleCursor)?;
                let owner = self.sync_store(&progress.recipient);
                let stamp = owner
                    .lock()
                    .expect("projection")
                    .history_sync_stamp(&conversation)?
                    .ok_or(LogError::StaleCursor)?;
                Some(stamp)
            } else {
                None
            };
            // Keep the ready export under the existing lease until the
            // exact HAVE and any repair finish. No guard crosses the wait.
            let (outer, selection) = self
                .resolve_opaque_confirmation_at(&mut progress, inner, source.as_ref(), &current)
                .await?;
            let outer = if modern_publication {
                match outer {
                    Some(outer) => Some(
                        self.ensure_opaque_confirmation_custody(
                            channel,
                            &mut progress,
                            (inner, outer),
                            source.as_ref().ok_or(LogError::StaleCursor)?,
                            &current,
                        )
                        .await?,
                    ),
                    None => {
                        progress.uploaded.retain(|(id, _)| *id != inner);
                        None
                    }
                }
            } else {
                outer
            };
            if !current() || !channel.io_admitted() {
                return Err(super::session::SessionError::UnexpectedMessage);
            }
            if let Some(outer) = outer {
                if intent == MailboxIntent::HistoryPublication {
                    // Modern confirmation has already read durable HAVE on this
                    // authenticated scope, including after a target repair.
                    if modern_publication {
                        confirmed = true;
                    } else {
                        legacy_confirmation_targets.push((progress.mailbox.id(), outer));
                    }
                }
                if !progress.uploaded.contains(&(inner, outer)) {
                    if progress.uploaded.len() >= 64 {
                        progress.uploaded.remove(0);
                    }
                    progress.uploaded.push((inner, outer));
                }
                if let Some(selection) = selection {
                    selection.return_selection(self);
                }
            }
        }
        let local = if matches!(observe, RoundObservation::Publication(..))
            && confirm.is_none()
            && channel.io_admitted()
            && channel.peer_identity() == &progress.relay
        {
            self.qualified_unchanged_publication(&progress)?
        } else {
            None
        };
        let proofs = local
            .into_iter()
            .map(|(local, controls)| PublicationProof {
                recipient: progress.recipient.clone(),
                relay: progress.relay.clone(),
                conversation: progress.conversation.expect("qualified history"),
                local,
                controls,
                privacy,
                bridge,
                federated: RelayMailbox::is_federated_id(&progress.mailbox.id()),
            })
            .collect::<Vec<_>>();
        let quiet = !proofs.is_empty() && self.publication_proofs_current(&proofs)?;
        Ok(PublicationRound {
            selected: progress.uploaded,
            confirmed,
            legacy_confirmation_targets,
            quiet,
            proofs,
        })
    }

    #[cfg(test)]
    pub(in crate::node) async fn advance_opaque_mailbox<IO>(
        &self,
        channel: &mut crate::transport::SecureChannel<IO>,
        progress: &mut OpaqueMailboxProgress,
    ) -> Result<bool, super::session::SessionError>
    where
        IO: AsyncRead + AsyncWrite + Unpin + Send,
    {
        self.advance_opaque_mailbox_if(channel, progress, &|| true)
            .await
    }

    pub(in crate::node) async fn advance_opaque_mailbox_if<IO, F>(
        &self,
        channel: &mut crate::transport::SecureChannel<IO>,
        progress: &mut OpaqueMailboxProgress,
        authorize_upload: &F,
    ) -> Result<bool, super::session::SessionError>
    where
        IO: AsyncRead + AsyncWrite + Unpin + Send,
        F: Fn() -> bool + Sync,
    {
        self.advance_opaque_mailbox_observing(
            channel,
            progress,
            authorize_upload,
            RoundObservation::None,
        )
        .await
    }

    async fn advance_opaque_mailbox_observing<IO, F>(
        &self,
        channel: &mut crate::transport::SecureChannel<IO>,
        progress: &mut OpaqueMailboxProgress,
        authorize_upload: &F,
        observe: RoundObservation<'_>,
    ) -> Result<bool, super::session::SessionError>
    where
        IO: AsyncRead + AsyncWrite + Unpin + Send,
        F: Fn() -> bool + Sync,
    {
        if channel.peer_identity() != &progress.relay {
            return Err(super::session::SessionError::UnexpectedMessage);
        }
        // Keep the incremental exchange state out of every enclosing
        // send, receive and recovery future. Cancellation stays caller-owned.
        if let Some(complete) =
            Box::pin(self.advance_incremental_mailbox(channel, progress, authorize_upload, observe))
                .await?
        {
            return Ok(complete);
        }
        observe.phase(DrainPhase::Legacy);
        if RelayMailbox::short_expiry(&progress.mailbox.id()).is_some() {
            if let Some(file) = progress.conversation
                && progress.intent == MailboxIntent::FileDispatch
                && authorize_upload()
            {
                self.record_attachment_relay_notice(
                    file,
                    super::AttachmentRelayNotice::ShortCustodyUnsupported,
                );
            }
            return Err(super::session::SessionError::ShortCustodyUnsupported);
        }
        let mut seen = self
            .opaque_receive_cache
            .lock()
            .expect("opaque cache lock not poisoned")
            .seen(
                progress.mailbox.id(),
                &self.log.lock().expect("log lock not poisoned"),
            )?;
        seen.extend(progress.deferred_events.iter().copied());
        // Optional hint persistence may fail independently of admitted history.
        // Keep only this active exchange's progress, under the existing HAVE
        // identifier budget, so a disabled cache cannot pin the same page.
        {
            let log = self.log.lock().expect("log lock not poisoned");
            for (outer, outcome) in &progress.processed_events {
                if match outcome {
                    ProcessedWrapper::Retained(inner) => log.has(inner)?,
                    ProcessedWrapper::DurableSemantic | ProcessedWrapper::SessionOnly => true,
                } {
                    seen.insert(*outer);
                }
            }
        }
        let mut controls = HashMap::new();
        let mut source_ids = Vec::new();
        if self.relay_send_allowed(&progress.relay) && authorize_upload() {
            if let Some(conv) = progress.conversation {
                source_ids = self
                    .sync_store(&progress.recipient)
                    .lock()
                    .expect("projection lock not poisoned")
                    .authorized_event_ids(&conv)?;
            }
            controls = self.legacy_opaque_controls(progress, authorize_upload, |event, _| event)?;
        }
        let requested: HashSet<_> = source_ids.iter().copied().collect();
        source_ids.extend(controls.keys().copied());
        if source_ids.len() > 200_000 {
            return Err(super::session::SessionError::NoProgress);
        }
        let mut outgoing = Vec::with_capacity(source_ids.len());
        for (index, inner) in source_ids.into_iter().enumerate() {
            if index.is_multiple_of(8) {
                tokio::task::yield_now().await;
            }
            let outer = if let Some(outer) = progress.wrapper_ids.get(&inner) {
                *outer
            } else {
                let event = match controls.get(&inner) {
                    Some(event) => Some(event.clone()),
                    None => self
                        .log
                        .lock()
                        .expect("log lock not poisoned")
                        .get(&inner)?,
                };
                let Some(event) = event else {
                    continue;
                };
                let wrapper = match progress
                    .wrappers
                    .lock()
                    .expect("wrapper cache lock not poisoned")
                    .wrap(&progress.mailbox, &event)
                {
                    Ok(wrapper) => wrapper,
                    Err(crate::postoffice::opaque::MailboxError::TooLarge) => continue,
                    Err(error) => {
                        return Err(super::session::SessionError::Serialization(
                            error.to_string(),
                        ));
                    }
                };
                progress.wrapper_ids.insert(inner, wrapper.id);
                wrapper.id
            };
            outgoing.push((inner, outer));
        }
        let current: HashSet<_> = outgoing.iter().map(|(inner, _)| *inner).collect();
        progress
            .wrapper_ids
            .retain(|inner, _| current.contains(inner));
        progress.uploaded = outgoing
            .iter()
            .copied()
            .filter(|(inner, _)| requested.contains(inner))
            .collect();
        let outer_store = Mutex::new(OpaqueRoundStore {
            node: self,
            relay: progress.relay.clone(),
            log: EventLog::default(),
            seen,
            authorize_upload,
            mailbox: &progress.mailbox,
            recipient: &progress.recipient,
            conversation: progress.conversation,
            outgoing: &outgoing,
            controls: &controls,
            wrappers: &progress.wrappers,
        });
        let complete = progress
            .sync
            .step(channel, &outer_store, progress.mailbox.id())
            .await?;
        let wrappers: Vec<Event> = outer_store
            .lock()
            .expect("opaque store lock not poisoned")
            .log
            .events(&progress.mailbox.id())
            .into_iter()
            .cloned()
            .collect();
        drop(outer_store);
        self.accept_opaque_wrappers(progress, wrappers)?;
        if !self.relay_send_allowed(channel.peer_identity()) {
            progress.uploaded.clear();
        }
        Ok(complete)
    }
    fn legacy_opaque_controls<T>(
        &self,
        progress: &mut OpaqueMailboxProgress,
        authorize_upload: &(impl Fn() -> bool + Sync),
        select: impl Fn(Event, Option<(ConversationId, EventId)>) -> T,
    ) -> Result<HashMap<EventId, T>, LogError> {
        let mut controls = HashMap::new();
        if RelayMailbox::short_expiry(&progress.mailbox.id()).is_some() {
            return Ok(controls);
        }
        if self.relay_send_allowed(&progress.relay) && authorize_upload() {
            if progress.identity_controls.is_none() {
                progress.identity_controls =
                    Some(self.file_message_identity_controls_for(&progress.recipient, false)?);
            }
            if let Some(identities) = &progress.identity_controls {
                for bundle in identities {
                    if let Some(current) = self.current_opaque_identity_control(
                        &progress.recipient,
                        bundle.id,
                        &super::file_message_identity::bundle_references(bundle),
                    )? {
                        controls.insert(current.id, select(current, None));
                    }
                }
            }
            // Legacy rounds rebuild outgoing bodies from a fixed discovery
            // page. Incremental rounds queue only identifiers and resolve
            // one signed decision immediately before its wire operation.
            if progress.consent_offers.is_none() {
                progress.consent_offers = Some(self.file_consent_offers(&progress.recipient)?);
            }
            let offers = progress.consent_offers.as_deref().unwrap_or_default();
            crate::storage::work_summary::activity_count(
                crate::storage::work_summary::Activity::ConsentUnscoped,
                offers.len() as u64,
            );
            for outcome in self.prepare_file_consent_controls(&progress.recipient, offers, false)? {
                if let super::file_consent::ConsentControlOutcome::Prepared(event, offer) = outcome
                {
                    controls.insert(event.id, select(event, Some(offer)));
                }
            }
            #[cfg(test)]
            self.trace_account_client(&progress.recipient, || "consent_controls_prepared".into());
        }
        Ok(controls)
    }

    fn current_opaque_identity_control(
        &self,
        recipient: &PublicIdentity,
        id: EventId,
        references: &[(ConversationId, EventId)],
    ) -> Result<Option<Event>, LogError> {
        let guarded = self.sync_store(recipient);
        for (file, manifest) in references {
            if let Some(current) = guarded
                .lock()
                .expect("projection lock")
                .file_message_identity(file, manifest)?
                .filter(|current| current.id == id)
            {
                return Ok(Some(current));
            }
        }
        Ok(None)
    }

    fn selected_opaque_control<F: Fn() -> bool + Sync>(
        &self,
        progress: &OpaqueMailboxProgress,
        selected: &SelectedOpaqueControl,
        authorize_upload: &F,
    ) -> Result<Option<Event>, LogError> {
        if !self.relay_send_allowed(&progress.relay) || !authorize_upload() {
            return Ok(None);
        }
        match &selected.kind {
            SelectedOpaqueControlKind::Identity(references) => {
                self.current_opaque_identity_control(&progress.recipient, selected.id, references)
            }
            SelectedOpaqueControlKind::Consent(file, manifest) => Ok(self
                .file_consent_controls(&progress.recipient, &[(*file, *manifest)], false)?
                .into_iter()
                .find(|event| event.id == selected.id)),
        }
    }

    fn accept_opaque_wrappers(
        &self,
        progress: &mut OpaqueMailboxProgress,
        wrappers: Vec<Event>,
    ) -> Result<(), super::session::SessionError> {
        progress.missing_parents = None;
        let mut inner: Vec<(EventId, Event)> = Vec::new();
        let mut processed = Vec::new();
        let mut retained = Vec::new();
        let mut semantic = Vec::new();
        let mut local_media = Vec::new();
        let mut attachment_progress = false;
        for outer in wrappers {
            self.observe_mailbox_work(
                super::work_observation::reason::OUTER,
                Some((progress.mailbox.id(), outer.id)),
            );
            match progress.open_history(&outer) {
                Ok(event) => inner.push((outer.id, event)),
                Err(_) => {
                    self.observe_mailbox_work(super::work_observation::reason::OPEN_FAILED, None);
                    processed.push(outer.id);
                }
            }
        }
        // A file's manifest is in its DM conversation and its chunks are in
        // another conversation, so the DAG alone does not order them.
        inner.sort_by_key(|(_, event)| {
            (
                event.kind != EventKind::FileManifest,
                event.lamport,
                event.id,
            )
        });
        let store = self.sync_store(&progress.relay);
        store
            .lock()
            .expect("projection lock not poisoned")
            .swap_uninvited_channel_staging(&mut progress.uninvited_channels)?;
        // Every error returns operation-owned ancestry to the progress owner.
        let result: Result<(), super::session::SessionError> = (|| {
            for (outer_id, event) in inner {
                if !self.relay_receive_allowed(&progress.relay) {
                    break;
                }
                if super::file_message_identity::is_bundle(&event) {
                    use super::file_message_identity::FileMessageIdentityImportError;
                    if self
                        .delivery_suspended
                        .load(std::sync::atomic::Ordering::Acquire)
                    {
                        break;
                    }
                    let source = super::file_message_identity::bundle_accounts(&event)
                        .map(|(source, _)| source);
                    let actor = self
                        .historical_author(&progress.recipient.ed25519_pub)
                        .filter(|proof| proof.public() == progress.recipient)
                        .and_then(|proof| proof.account_id());
                    if source.is_none()
                        || source != actor
                        || !self.known_account_allowed(&progress.recipient)
                    {
                        self.observe_mailbox_work(
                            super::work_observation::reason::IDENTITY_HANDLED,
                            None,
                        );
                        processed.push(outer_id);
                        continue;
                    }
                    let inner_id = event.id;
                    match self.import_file_message_identity_checked(event) {
                        Ok(()) => {
                            // The append-only binding and all import side effects
                            // completed; raw log retention is not its authority.
                            semantic.push((outer_id, inner_id));
                            self.observe_mailbox_work(
                                super::work_observation::reason::IDENTITY_HANDLED,
                                None,
                            );
                            processed.push(outer_id)
                        }
                        Err(FileMessageIdentityImportError::Invalid(_)) => {
                            self.observe_mailbox_work(
                                super::work_observation::reason::IDENTITY_HANDLED,
                                None,
                            );
                            processed.push(outer_id)
                        }
                        Err(
                            FileMessageIdentityImportError::MissingProof
                            | FileMessageIdentityImportError::Persistence(_),
                        ) => {
                            self.observe_mailbox_work(
                                super::work_observation::reason::IDENTITY_DEFERRED,
                                None,
                            );
                            progress.defer_event(outer_id)?;
                        }
                    }
                    continue;
                }
                match self.accept_file_consent_event(&event, &progress.recipient) {
                    Ok(true) => {
                        self.remember_consent_transport(
                            progress.mailbox.id(),
                            outer_id,
                            &event,
                            &progress.recipient,
                        )?;
                        // Recognized controls include ineligible/malformed ones.
                        // Only an exact durable decision or authenticated own echo
                        // qualifies this cursor for reuse in another runtime.
                        if self.consent_transport_seen(
                            progress.mailbox.id(),
                            outer_id,
                            &progress.recipient,
                        )? {
                            semantic.push((outer_id, event.id));
                        }
                        self.observe_mailbox_work(
                            super::work_observation::reason::CONSENT_HANDLED,
                            None,
                        );
                        processed.push(outer_id);
                        continue;
                    }
                    Err(error) => {
                        // Retry this control after local storage recovers, while
                        // allowing unrelated messages in the same mailbox through.
                        self.observe_mailbox_work(
                            super::work_observation::reason::CONSENT_DEFERRED,
                            None,
                        );
                        log::debug!("file consent persistence deferred: {error}");
                        // Do not re-download this failed control in every protocol
                        // step. This ID is deliberately absent from the node-wide seen cache:
                        // a fresh mailbox operation must retry its persistence.
                        progress.defer_event(outer_id)?;
                        continue;
                    }
                    Ok(false) => {}
                }
                // Fully authenticated own-device profiles need no presentation;
                // foreign profiles need an exact prior presentation terminal or
                // authorized source-retirement fact. Neither certifies custody.
                // Explicit authenticated dependency repair must install the raw
                // parent through the original guarded admission below.
                if event.kind == EventKind::Profile
                    && progress.required_parent != Some(event.id)
                    && event.verify_signed_event()
                    && (event.author
                        == crate::eventlog::event::Author::from_ed25519(
                            self.identity.public().ed25519_pub,
                        )
                        || self
                            .profile_receive_work
                            .lock()
                            .expect("profile receive work")
                            .processed(event.id)?)
                {
                    self.remember_semantic_profile(
                        progress.mailbox.id(),
                        outer_id,
                        event.id,
                        event.author
                            == crate::eventlog::event::Author::from_ed25519(
                                self.identity.public().ed25519_pub,
                            ),
                    )?;
                    processed.push(outer_id);
                    self.observe_mailbox_work(
                        super::work_observation::reason::SEMANTIC_PROFILE,
                        None,
                    );
                    semantic.push((outer_id, event.id));
                    continue;
                }
                if self
                    .log
                    .lock()
                    .expect("log mutex not poisoned")
                    .has(&event.id)?
                {
                    processed.push(outer_id);
                    self.observe_mailbox_work(
                        super::work_observation::reason::RETAINED_DUPLICATE,
                        None,
                    );
                    retained.push((outer_id, event.id));
                    continue;
                }
                // Re-inserting reclaimed chunks can leave redundant ciphertext
                // or invalidate this page again when the chunks are retired.
                // Keep only operation-local progress so a rewind rechecks media.
                if progress.required_parent.is_none()
                    && matches!(progress.incremental, incremental::Mode::Active(_))
                    && self.completed_media_replay(&event, &progress.recipient)?
                {
                    processed.push(outer_id);
                    local_media.push(outer_id);
                    continue;
                }
                let inner_id = event.id;
                let conv = event.conversation_id;
                let is_chunk_candidate = event.kind == EventKind::Message;
                let (admission, staged) = {
                    let mut store = store.lock().expect("projection lock not poisoned");
                    let admission =
                        store.ingest_with_mailbox_peer(event, Some(&progress.recipient));
                    let staged = store.uninvited_channel_staged(conv, inner_id);
                    (admission, staged)
                };
                if !attachment_progress
                    && is_chunk_candidate
                    && matches!(&admission, Ok(crate::eventlog::AppendOutcome::Appended))
                    && self.has_file_scope(conv).unwrap_or(false)
                {
                    attachment_progress = true;
                }
                if let Err(error) = admission {
                    self.observe_mailbox_work(
                        super::work_observation::reason::ADMISSION_FAILED,
                        None,
                    );
                    self.observe_mailbox_work(
                        super::work_observation::reason::admission(&error),
                        None,
                    );
                    // Valid wrappers are only transport progress: missing parents,
                    // receive policy or storage failure may reject their contents.
                    // Recreating the round store must not make the same rejected
                    // page appear newly applied forever. Defer only this operation,
                    // so later drains retry after dependencies or policy recover.
                    if let LogError::MissingParents(parents) = &error {
                        progress.missing_parents = Some((outer_id, parents.clone()));
                    } else if matches!(error, LogError::AdmissionRejected(_)) {
                        progress.rejected_wrapper = Some(outer_id);
                    }
                    log::debug!("opaque event admission deferred: {error}");
                    progress.defer_event(outer_id)?;
                } else if staged {
                    self.observe_mailbox_work(super::work_observation::reason::STAGED, None);
                    // Staging is memory-only preparation. Cancellation drops it,
                    // so this wrapper must remain retryable without session hints.
                    progress.defer_event(outer_id)?;
                } else {
                    processed.push(outer_id);
                    if self
                        .log
                        .lock()
                        .expect("log lock not poisoned")
                        .has(&inner_id)?
                    {
                        self.observe_mailbox_work(
                            super::work_observation::reason::ADMITTED_RETAINED,
                            None,
                        );
                        retained.push((outer_id, inner_id));
                    } else {
                        self.observe_mailbox_work(
                            super::work_observation::reason::ADMITTED_NONRETAINED,
                            None,
                        );
                    }
                    self.emit_new_messages(conv);
                    self.process_channel_reception(conv, "catch_up");
                    self.process_file_events_reception(conv, "catch_up");
                    self.process_profile_events(conv);
                    self.persist_media_if_complete(conv);
                }
            }
            for (outer, inner) in retained.iter().chain(&semantic) {
                self.remember_wrapper_id(progress.mailbox.id(), *inner, *outer);
            }
            let classified: HashMap<_, _> = retained
                .iter()
                .map(|(outer, inner)| (*outer, ProcessedWrapper::Retained(*inner)))
                .chain(
                    semantic
                        .iter()
                        .map(|(outer, _)| (*outer, ProcessedWrapper::DurableSemantic)),
                )
                .chain(
                    local_media
                        .into_iter()
                        .map(|outer| (outer, ProcessedWrapper::SessionOnly)),
                )
                .collect();
            for outer in &processed {
                if progress.processed_events.len() >= super::session::MAX_HAVE_IDS_TOTAL
                    && !progress.processed_events.contains_key(outer)
                {
                    return Err(super::session::SessionError::NoProgress);
                }
                progress.processed_events.insert(
                    *outer,
                    classified
                        .get(outer)
                        .copied()
                        .unwrap_or(ProcessedWrapper::SessionOnly),
                );
            }
            if !retained.is_empty() {
                self.opaque_receive_cache
                    .lock()
                    .expect("opaque cache lock not poisoned")
                    .remember(progress.mailbox.id(), &retained);
            }
            // Semantic facts authorize durable transport progress only. They
            // never enter retained pairs, HAVE, or custody inventories.
            processed.retain(|outer| !classified.contains_key(outer));
            if !processed.is_empty() {
                self.opaque_receive_cache
                    .lock()
                    .expect("opaque cache lock not poisoned")
                    .remember_session(progress.mailbox.id(), &processed);
            }
            Ok(())
        })();
        if attachment_progress {
            // The direct lane reads the same retained events and can continue
            // from this durable progress even when the rest of the page fails.
            self.file_pull_notify.notify_one();
        }
        store
            .lock()
            .expect("projection lock not poisoned")
            .swap_uninvited_channel_staging(&mut progress.uninvited_channels)?;
        result
    }
}

#[cfg(test)]
mod drain_budget_tests {
    use super::{DrainBudget, DrainExpiry, DrainPhase, RoundObservation};

    #[tokio::test(start_paused = true)]
    async fn late_poll_does_not_dispatch_or_blame_a_relay_for_local_yield() {
        for (phase, expiry) in [
            (DrainPhase::Turn, DrainExpiry::LocalTurn),
            (DrainPhase::ControlHave, DrainExpiry::Stalled),
        ] {
            let budget = DrainBudget::new(Duration::from_secs(5));
            let sent = std::cell::Cell::new(false);
            let mut attempt = std::pin::pin!(budget.run(async {
                if phase == DrainPhase::Turn {
                    budget.begin_turn();
                } else {
                    budget.set_phase(phase);
                }
                tokio::task::yield_now().await;
                budget.set_phase(DrainPhase::Negotiate);
                sent.set(true);
            }));
            assert!(futures_util::poll!(&mut attempt).is_pending());
            tokio::time::advance(Duration::from_secs(6)).await;
            assert_eq!(attempt.await, Err(expiry));
            assert!(!sent.get());
            assert_eq!(budget.phase(), phase);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn overdue_network_step_keeps_its_phase_at_turn_boundary() {
        let budget = DrainBudget::new(Duration::from_secs(5));
        budget.set_phase(DrainPhase::ControlHave);
        tokio::time::advance(Duration::from_secs(5)).await;
        budget.begin_turn();
        assert_eq!(budget.phase(), DrainPhase::ControlHave);
        assert_eq!(budget.run(async {}).await, Err(DrainExpiry::Stalled));
    }

    #[tokio::test(start_paused = true)]
    async fn local_control_selection_expires_before_the_first_request() {
        let budget = DrainBudget::new(Duration::from_secs(5));
        let observe = RoundObservation::Drain(&budget, None);
        let deadline = observe.start_preparation(DrainPhase::Control);
        tokio::time::advance(Duration::from_secs(5)).await;
        let error = observe.check_preparation(deadline).unwrap_err();
        assert!(crate::node::delivery_runtime::local_relay_pause(&error).is_some());
        assert_eq!(budget.phase(), DrainPhase::Control);
        assert!(observe.start_preparation(DrainPhase::Control).is_none());
        assert!(
            RoundObservation::Publication(&Default::default(), None)
                .start_preparation(DrainPhase::Control)
                .is_none()
        );
        assert!(
            RoundObservation::None
                .start_preparation(DrainPhase::Control)
                .is_none()
        );
    }

    #[tokio::test(start_paused = true)]
    async fn slow_have_response_still_stalls_on_the_original_deadline() {
        let budget = DrainBudget::new(Duration::from_secs(5));
        let start = Instant::now();
        let result = budget
            .run(async {
                let observe = RoundObservation::Drain(&budget, None);
                let deadline = observe.start_preparation(DrainPhase::Control);
                sleep(Duration::from_secs(4)).await;
                observe.check_preparation(deadline).unwrap();
                observe.phase(DrainPhase::ControlHave);
                sleep(Duration::from_secs(2)).await;
            })
            .await;
        assert_eq!(result, Err(DrainExpiry::Stalled));
        assert_eq!(budget.phase(), DrainPhase::ControlHave);
        assert_eq!(start.elapsed(), Duration::from_secs(5));
    }

    #[tokio::test(start_paused = true)]
    async fn phase_survives_cancellation_without_renewing_the_budget() {
        let budget = DrainBudget::new(Duration::from_secs(5));
        let start = Instant::now();
        let result = budget
            .run(async {
                let observe = RoundObservation::Drain(&budget, None);
                observe.phase(DrainPhase::Negotiate);
                sleep(Duration::from_secs(4)).await;
                observe.phase(DrainPhase::Delta);
                sleep(Duration::from_secs(2)).await;
            })
            .await;
        assert_eq!(result, Err(DrainExpiry::Stalled));
        assert_eq!(budget.phase(), DrainPhase::Delta);
        assert_eq!(start.elapsed(), Duration::from_secs(5));
    }
    use std::time::Duration;
    use tokio::time::{Instant, sleep};

    #[tokio::test(start_paused = true)]
    async fn admitted_work_extends_one_attempt_but_never_restarts_it() {
        let budget = DrainBudget::new(Duration::from_secs(5));
        let mut starts = 0;
        let result = budget
            .run(async {
                starts += 1;
                for _ in 0..3 {
                    sleep(Duration::from_secs(4)).await;
                    budget.admitted();
                }
                42
            })
            .await;
        assert_eq!(result, Ok(42));
        assert_eq!(starts, 1);
    }

    #[tokio::test(start_paused = true)]
    async fn routed_mailbox_budget_admits_slow_progress_but_caps_the_turn() {
        let budget = DrainBudget::new(Duration::from_secs(30));
        let start = Instant::now();
        assert_eq!(
            budget
                .run(async {
                    for _ in 0..4 {
                        sleep(Duration::from_secs(19)).await;
                        budget.admitted();
                    }
                })
                .await,
            Err(DrainExpiry::Yield)
        );
        assert_eq!(start.elapsed(), Duration::from_secs(60));
    }

    #[tokio::test(start_paused = true)]
    async fn stalled_peer_and_busy_local_turn_expire_separately() {
        for (steps, seconds, cause) in [
            (0, 5, DrainExpiry::Stalled),
            (1, 9, DrainExpiry::Stalled),
            (4, 15, DrainExpiry::Yield),
        ] {
            let started = Instant::now();
            let budget = DrainBudget::new(Duration::from_secs(5));
            let result = budget
                .run(async {
                    for _ in 0..steps {
                        sleep(Duration::from_secs(4)).await;
                        budget.admitted();
                    }
                    std::future::pending::<()>().await
                })
                .await;
            assert_eq!(result, Err(cause));
            assert_eq!(started.elapsed(), Duration::from_secs(seconds));
        }
    }
}

#[cfg(test)]
mod permission_tests {
    #[test]
    fn bounded_wrapper_cache_reuses_wrappers_and_limits_ciphertext_memory() {
        let alice = crate::identity::device::DeviceIdentity::generate();
        let bob = crate::identity::device::DeviceIdentity::generate();
        let relay = crate::identity::device::DeviceIdentity::generate();
        let mailbox =
            crate::postoffice::opaque::RelayMailbox::new(&alice, &bob.public(), &relay.public())
                .unwrap();
        let conv = crate::eventlog::ConversationId::new([8; 32]);
        let events: Vec<_> = (0..80)
            .map(|seq| {
                crate::eventlog::Event::new(
                    &alice,
                    conv,
                    seq,
                    vec![],
                    seq,
                    0,
                    crate::eventlog::EventKind::Message,
                    vec![7; 32_000],
                )
            })
            .collect();
        let mut cache = super::WrapperCache::default();
        let ids: Vec<_> = events
            .iter()
            .map(|event| cache.wrap(&mailbox, event).unwrap().id)
            .collect();
        assert!(cache.bytes <= super::WRAPPER_CACHE_BYTES);
        // The initial metadata pass and one streamed upload must do at most
        // two wraps per event even when the projection exceeds the byte budget.
        for (event, expected) in events.iter().zip(ids) {
            let outer = cache.wrap(&mailbox, event).unwrap();
            assert_eq!(outer.id, expected);
            assert_eq!(cache.wrap(&mailbox, event).unwrap().id, expected);
            assert!(cache.bytes <= super::WRAPPER_CACHE_BYTES);
        }
        assert!(cache.generated <= events.len() * 2);
    }

    use super::*;
    use crate::identity::{account::Account, device::DeviceIdentity};
    use std::sync::Arc;

    #[tokio::test]
    async fn work_observation_enabled_and_disabled_preserve_wrapper_receive_results() {
        use crate::discovery::Announce;
        for enabled in [false, true] {
            let root = tempfile::tempdir().unwrap();
            let remote = DeviceIdentity::generate();
            let account = Account::generate();
            let proof = Announce::new_with_account(&remote, &account, "Remote", 47475);
            let (mut node, _, _) = super::super::test_support::node_with_files(
                root.path(),
                DeviceIdentity::generate(),
                Account::generate(),
                &proof,
            );
            Arc::get_mut(&mut node)
                .expect("fixture has one Node owner")
                .order_work_observation =
                enabled.then(super::super::work_observation::OrderWorkObserver::for_test);
            let relay = DeviceIdentity::generate().public();
            let mailbox = RelayMailbox::new(&node.identity, &remote.public(), &relay).unwrap();
            let outer = Event::new(
                &remote,
                mailbox.id(),
                1,
                vec![],
                1,
                0,
                EventKind::Message,
                vec![0; 32],
            );
            let mut progress = OpaqueMailboxProgress::new(&relay, &remote.public(), None, mailbox);
            let bodies = node
                .log
                .lock()
                .unwrap()
                .repository()
                .unwrap()
                .body_read_counts();
            node.accept_opaque_wrappers(&mut progress, vec![outer.clone()])
                .unwrap();
            node.accept_opaque_wrappers(&mut progress, vec![outer.clone()])
                .unwrap();
            assert_eq!(
                progress.processed_events.get(&outer.id),
                Some(&ProcessedWrapper::SessionOnly)
            );
            assert!(progress.deferred_events.is_empty());
            assert!(!node.log.lock().unwrap().has(&outer.id).unwrap());
            assert_eq!(
                node.log
                    .lock()
                    .unwrap()
                    .repository()
                    .unwrap()
                    .body_read_counts(),
                bodies
            );
            let held = node.log.lock().unwrap();
            let other = node.clone();
            let (send, receive) = std::sync::mpsc::channel();
            let worker = std::thread::spawn(move || {
                other.observe_order_work();
                let _ = send.send(());
            });
            let returned = receive
                .recv_timeout(std::time::Duration::from_secs(2))
                .is_ok();
            drop(held);
            worker.join().unwrap();
            assert!(
                returned,
                "actual observation must not wait for the log owner"
            );
            if let Some(slot) = &node.order_work_observation {
                let held = slot.lock().unwrap();
                let other = node.clone();
                let (send, receive) = std::sync::mpsc::channel();
                let worker = std::thread::spawn(move || {
                    other.observe_mailbox_work(super::super::work_observation::reason::OUTER, None);
                    let _ = send.send(());
                });
                let returned = receive
                    .recv_timeout(std::time::Duration::from_secs(2))
                    .is_ok();
                drop(held);
                worker.join().unwrap();
                assert!(
                    returned,
                    "actual branch recording must not wait for observer"
                );
            }
        }
    }

    #[tokio::test]
    async fn opaque_receive_restart_skips_payload_and_recovers_missing_inner() {
        struct ObservedRelay {
            log: EventLog,
            exported: std::cell::Cell<usize>,
        }
        impl SyncStore for ObservedRelay {
            fn requires_channel_v2(&self, _: &ConversationId) -> Result<bool, LogError> {
                Ok(false)
            }
            fn requires_channel_v3(&self, _: &ConversationId) -> Result<bool, LogError> {
                Ok(false)
            }
            fn requires_channel_v4(&self, _: &ConversationId) -> Result<bool, LogError> {
                Ok(false)
            }
            fn event_ids(&self, conv: &ConversationId) -> Result<Vec<EventId>, LogError> {
                SyncStore::event_ids(&self.log, conv)
            }
            fn events_excluding(
                &self,
                conv: &ConversationId,
                have: &HashSet<EventId>,
            ) -> Result<Vec<Event>, LogError> {
                self.log.events_excluding(conv, have)
            }
            fn events_excluding_bounded(
                &self,
                conv: &ConversationId,
                have: &HashSet<EventId>,
                bytes: usize,
                frames: usize,
            ) -> Result<Vec<Event>, LogError> {
                let events = self
                    .log
                    .events_excluding_bounded(conv, have, bytes, frames)?;
                self.exported.set(self.exported.get() + events.len());
                Ok(events)
            }
            fn ingest(&mut self, event: Event) -> Result<AppendOutcome, LogError> {
                self.log.append(event)
            }
        }
        for federated in [false, true] {
            let root = tempfile::tempdir().unwrap();
            let identity = DeviceIdentity::generate();
            let keys = identity.secret_bytes();
            let account = Account::generate();
            let account_key = account.secret_bytes();
            let remote = DeviceIdentity::generate();
            let proof = crate::discovery::Announce::new_with_account(
                &remote,
                &Account::generate(),
                "Remote",
                47475,
            );
            let relay = DeviceIdentity::generate();
            let relay_public = relay.public();
            let mailbox = if federated {
                RelayMailbox::federated(&identity, &remote.public())
            } else {
                RelayMailbox::new(&identity, &remote.public(), &relay_public)
            }
            .unwrap();
            let conv = super::super::conversation::dm_conversation_id(
                &identity.public(),
                &remote.public(),
            );
            let inner = Event::new(
                &remote,
                conv,
                1,
                vec![],
                1,
                0,
                EventKind::Message,
                vec![7; 32000],
            );
            let outer = mailbox.wrap(&inner).unwrap();
            let mut relay_log = EventLog::default();
            relay_log.append(outer.clone()).unwrap();
            let relay_log = Arc::new(Mutex::new(ObservedRelay {
                log: relay_log,
                exported: std::cell::Cell::new(0),
            }));
            let newer = Event::new(
                &remote,
                conv,
                2,
                vec![inner.id],
                2,
                0,
                EventKind::Message,
                vec![8; 32000],
            );
            for pass in 0..6 {
                if pass == 2 {
                    relay_log
                        .lock()
                        .unwrap()
                        .log
                        .append(mailbox.wrap(&newer).unwrap())
                        .unwrap();
                }
                if pass == 4 {
                    // Corruption disables the optional cache, without preventing login or receive.
                    std::fs::write(root.path().join("events.log.opaque-receive"), b"corrupt")
                        .unwrap();
                }
                let (node, _, _) = super::super::test_support::node_with_files(
                    root.path(),
                    DeviceIdentity::from_secret_bytes(keys.0, keys.1),
                    Account::from_secret_bytes(account_key),
                    &proof,
                );
                node.cached_peer_snapshot_async().await.unwrap();
                if pass == 3 {
                    // Retained history may disappear independently of optional
                    // hints. Preserve the published source barrier and use the
                    // actual repository maintenance boundary.
                    node.log.lock().unwrap().drop_conversation(&conv).unwrap();
                }
                let before = relay_log.lock().unwrap().exported.get();
                let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
                let address = listener.local_addr().unwrap();
                let store = relay_log.clone();
                let relay_keys = relay.secret_bytes();
                let task = tokio::spawn(async move {
                    let (server, _) = listener.accept().await.unwrap();
                    let relay = DeviceIdentity::from_secret_bytes(relay_keys.0, relay_keys.1);
                    let mut channel = crate::transport::SecureChannel::accept(server, &relay)
                        .await
                        .unwrap();
                    while matches!(
                        super::super::session::serve_one(&mut channel, &store).await,
                        Ok(super::super::session::Served::Handled(_))
                    ) {}
                });
                let client = tokio::net::TcpStream::connect(address).await.unwrap();
                let mut channel = crate::transport::SecureChannel::connect(
                    client,
                    &node.identity,
                    Some(&relay_public),
                )
                .await
                .unwrap();
                let receiving_mailbox = if federated {
                    RelayMailbox::federated(&node.identity, &remote.public())
                } else {
                    RelayMailbox::new(&node.identity, &remote.public(), &relay_public)
                }
                .unwrap();
                tokio::time::timeout(
                    std::time::Duration::from_secs(10),
                    node.opaque_mailbox_round(
                        &mut channel,
                        &remote.public(),
                        None,
                        receiving_mailbox,
                    ),
                )
                .await
                .expect("optional hint failure cannot pin an active mailbox round")
                .unwrap();
                if pass >= 2 && !node.log.lock().unwrap().has(&newer.id).unwrap() {
                    // Outer IDs do not encode the inner DAG. If a child arrives
                    // on an earlier page, a fresh operation retries it after its
                    // parent has been admitted; rejected hints never persist.
                    let mailbox = if federated {
                        RelayMailbox::federated(&node.identity, &remote.public())
                    } else {
                        RelayMailbox::new(&node.identity, &remote.public(), &relay_public)
                    }
                    .unwrap();
                    node.opaque_mailbox_round(&mut channel, &remote.public(), None, mailbox)
                        .await
                        .unwrap();
                }
                drop(channel);
                task.await.unwrap();
                let after = relay_log.lock().unwrap().exported.get();
                assert!(node.log.lock().unwrap().has(&inner.id).unwrap());
                if pass >= 2 {
                    assert!(node.log.lock().unwrap().has(&newer.id).unwrap());
                }
                let transferred = after - before;
                if pass <= 2 {
                    assert_eq!(
                        transferred,
                        usize::from(pass != 1),
                        "exact wrapper count for pass {pass}, federated={federated}"
                    );
                } else {
                    assert!(
                        (2..=3).contains(&transferred),
                        "missing-inner/corrupt-cache fallback transfers both wrappers, retrying a child-first page if necessary"
                    );
                }
                if pass == 4 {
                    // Even unavailable optional SQL hints cannot pin receiving.
                    // The next open must fall back to active-exchange progress.
                    node.storage
                        .database()
                        .transaction(|c| {
                            c.execute_batch("DROP INDEX opaque_session_epochs")?;
                            Ok(())
                        })
                        .unwrap();
                }
            }
        }
    }

    #[test]
    fn opaque_capability_probe_does_not_wrap_inner_controls() {
        let root = tempfile::tempdir().unwrap();
        let remote = DeviceIdentity::generate();
        let proof = crate::discovery::Announce::new_with_account(
            &remote,
            &Account::generate(),
            "Remote",
            47475,
        );
        let (node, _, _) = super::super::test_support::node_with_files(
            root.path(),
            DeviceIdentity::generate(),
            Account::generate(),
            &proof,
        );
        let relay = DeviceIdentity::generate().public();
        let mailbox = RelayMailbox::new(&node.identity, &remote.public(), &relay).unwrap();
        let inner = Event::new(
            &node.identity,
            ConversationId::new([8; 32]),
            1,
            vec![],
            1,
            0,
            EventKind::ChannelAccountAuthority,
            vec![7; 32_000],
        );
        let outer = mailbox.wrap(&inner).unwrap();
        assert_eq!(outer.kind, EventKind::Message);
        let controls = HashMap::from([(inner.id, inner.clone())]);
        let outgoing = [(inner.id, outer.id)];
        let wrappers = Mutex::new(WrapperCache::default());
        let store = OpaqueRoundStore {
            node: &node,
            relay,
            log: EventLog::default(),
            seen: HashSet::new(),
            authorize_upload: &|| true,
            mailbox: &mailbox,
            recipient: &remote.public(),
            conversation: None,
            outgoing: &outgoing,
            controls: &controls,
            wrappers: &wrappers,
        };
        assert!(!store.requires_channel_v2(&mailbox.id()).unwrap());
        assert!(!store.requires_channel_v3(&mailbox.id()).unwrap());
        assert!(!store.requires_channel_v4(&mailbox.id()).unwrap());
        assert!(!store.requires_channel_v5(&mailbox.id()).unwrap());
        assert_eq!(
            wrappers.lock().unwrap().generated,
            0,
            "opaque capability checks must not seal or clone upload pages"
        );
    }

    #[tokio::test]
    async fn rejected_inner_event_does_not_pin_relay_pages_and_is_retried_next_operation() {
        use crate::discovery::Announce;
        use tokio::net::{TcpListener, TcpStream};

        let root = tempfile::tempdir().unwrap();
        let remote = DeviceIdentity::generate();
        let account = Account::generate();
        let proof = Announce::new_with_account(&remote, &account, "Remote", 47475);
        let (node, _, _) = super::super::test_support::node_with_files(
            root.path(),
            DeviceIdentity::generate(),
            Account::generate(),
            &proof,
        );
        node.cached_peer_snapshot_async().await.unwrap();
        let rejected = Event::new(
            &remote,
            ConversationId::new([42; 32]),
            1,
            vec![],
            1,
            0,
            EventKind::Message,
            vec![1; 32_000],
        );
        let conv = super::super::conversation::dm_conversation_id(
            &node.identity.public(),
            &remote.public(),
        );
        let accepted = Event::new(
            &remote,
            conv,
            1,
            vec![],
            1,
            0,
            EventKind::Message,
            vec![2; 32_000],
        );
        // A valid opaque wrapper can contain an inner event which current
        // attachment policy rejects. Put it before the next page's admissible DM.
        let (relay, mailbox, rejected_outer, accepted_outer) = (0..64)
            .find_map(|_| {
                let relay = DeviceIdentity::generate();
                let mailbox =
                    RelayMailbox::new(&node.identity, &remote.public(), &relay.public()).unwrap();
                let first = mailbox.wrap(&rejected).unwrap();
                let second = mailbox.wrap(&accepted).unwrap();
                (first.id < second.id).then_some((relay, mailbox, first, second))
            })
            .expect("find a mailbox whose rejected event precedes the accepted event");
        assert!(
            rejected_outer.ciphertext.len() + accepted_outer.ciphertext.len()
                > crate::transport::MAX_PLAINTEXT
        );
        let rejected_id = rejected_outer.id;
        let relay_public = relay.public();
        let mut relay_store = EventLog::default();
        relay_store.append(rejected_outer).unwrap();
        relay_store.append(accepted_outer).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut channel = crate::transport::SecureChannel::accept(stream, &relay)
                .await
                .unwrap();
            let store = Mutex::new(relay_store);
            while matches!(
                super::super::session::serve_one(&mut channel, &store).await,
                Ok(super::super::session::Served::Handled(_))
            ) {}
        });
        let stream = TcpStream::connect(address).await.unwrap();
        let mut channel =
            crate::transport::SecureChannel::connect(stream, &node.identity, Some(&relay_public))
                .await
                .unwrap();
        let mut progress =
            OpaqueMailboxProgress::new(&relay_public, &remote.public(), None, mailbox);
        let completed = tokio::time::timeout(std::time::Duration::from_secs(5), async {
            for _ in 0..6 {
                if node
                    .advance_opaque_mailbox(&mut channel, &mut progress)
                    .await
                    .unwrap()
                {
                    return true;
                }
            }
            false
        })
        .await
        .expect("bounded relay steps must not stall");
        assert!(
            completed,
            "a rejected inner event must not be downloaded every round"
        );
        assert!(node.log.lock().unwrap().has(&accepted.id).unwrap());
        assert!(!node.log.lock().unwrap().has(&rejected.id).unwrap());
        assert!(
            !node
                .opaque_receive_cache
                .lock()
                .unwrap()
                .seen(progress.mailbox.id(), &node.log.lock().unwrap())
                .unwrap()
                .contains(&rejected_id),
            "rejected data must remain retryable after policy or storage recovery"
        );
        // A fresh operation really receives and retries the rejected wrapper;
        // the old operation's transfer hint must not become durable admission.
        let mailbox = RelayMailbox::new(&node.identity, &remote.public(), &relay_public).unwrap();
        let mut next = OpaqueMailboxProgress::new(&relay_public, &remote.public(), None, mailbox);
        for _ in 0..2 {
            assert!(
                !node
                    .advance_opaque_mailbox(&mut channel, &mut next)
                    .await
                    .unwrap()
            );
        }
        assert!(next.deferred_events.contains(&rejected_id));
        drop(channel);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn relay_direction_matrix_preserves_pending_local_events() {
        for send in [false, true] {
            for receive in [false, true] {
                let root = tempfile::tempdir().unwrap();
                let identity = DeviceIdentity::generate();
                let remote = DeviceIdentity::generate();
                let account = Account::generate();
                let (dm, _) = tokio::sync::mpsc::unbounded_channel();
                let (group, _) = tokio::sync::mpsc::unbounded_channel();
                let (files, _) = tokio::sync::mpsc::unbounded_channel();
                let node = Node::open(
                    identity,
                    Arc::new(Mutex::new(crate::discovery::roster::Roster::default())),
                    dm,
                    group,
                    files,
                    &root.path().join("messages"),
                    &root.path().join("sent"),
                    "pw",
                )
                .unwrap();
                let remote_proof = crate::discovery::Announce::new_with_account(
                    &remote, &account, "Remote", 47475,
                );
                node.roster.lock().unwrap().update(
                    &remote_proof,
                    "127.0.0.1".parse().unwrap(),
                    &node.user_id(),
                );
                node.cached_peer_snapshot_async().await.unwrap();
                let relay = DeviceIdentity::generate();
                let keys = relay.secret_bytes();
                let relay_public = relay.public();
                let mailbox =
                    RelayMailbox::new(&node.identity, &remote.public(), &relay_public).unwrap();
                let conv = super::super::conversation::dm_conversation_id(
                    &node.identity.public(),
                    &remote.public(),
                );
                let outgoing = Event::new(
                    &node.identity,
                    conv,
                    1,
                    vec![],
                    1,
                    0,
                    EventKind::Message,
                    b"outgoing".to_vec(),
                );
                node.log.lock().unwrap().append(outgoing.clone()).unwrap();
                let incoming_conv = conv;
                let incoming = Event::new(
                    &remote,
                    incoming_conv,
                    1,
                    vec![],
                    1,
                    0,
                    EventKind::Message,
                    b"incoming".to_vec(),
                );
                let incoming_outer = mailbox.wrap(&incoming).unwrap();
                let relay_store = Arc::new(Mutex::new(EventLog::default()));
                relay_store
                    .lock()
                    .unwrap()
                    .append(incoming_outer.clone())
                    .unwrap();
                node.set_post_office_permissions(send, receive);
                let (client_io, server_io) = tokio::io::duplex(128 * 1024);
                let server_store = relay_store.clone();
                let task = tokio::spawn(async move {
                    let id = DeviceIdentity::from_secret_bytes(keys.0, keys.1);
                    let mut channel = crate::transport::SecureChannel::accept(server_io, &id)
                        .await
                        .unwrap();
                    while matches!(
                        super::super::session::serve_one(&mut channel, &server_store).await,
                        Ok(super::super::session::Served::Handled(_))
                    ) {}
                });
                let mut channel = crate::transport::SecureChannel::connect(
                    client_io,
                    &node.identity,
                    Some(&relay_public),
                )
                .await
                .unwrap();
                node.opaque_relay_round(&mut channel, &remote.public(), Some(conv))
                    .await
                    .unwrap();
                assert_eq!(
                    relay_store
                        .lock()
                        .unwrap()
                        .has(&mailbox.wrap(&outgoing).unwrap().id),
                    send
                );
                assert!(
                    node.log.lock().unwrap().has(&outgoing.id).unwrap(),
                    "disabling upload retains accepted local work"
                );
                assert_eq!(
                    node.log.lock().unwrap().has(&incoming.id).unwrap(),
                    receive,
                    "receive permission gates durable inner-event admission"
                );
                assert_eq!(
                    node.opaque_receive_cache
                        .lock()
                        .unwrap()
                        .seen(mailbox.id(), &node.log.lock().unwrap())
                        .unwrap()
                        .contains(&incoming_outer.id),
                    receive
                );
                drop(channel);
                task.await.unwrap();
                node.set_post_office_enabled(false);
                assert!(!node.relay_send_allowed(&relay_public));
                assert!(!node.relay_receive_allowed(&relay_public));
            }
        }
    }
}

#[cfg(test)]
mod incremental_tests;

#[cfg(test)]
mod incremental_receive_tests;

#[cfg(test)]
mod incremental_admission_tests;
