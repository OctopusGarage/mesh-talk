//! Bounded mailbox replication. Cursors record transport progress, never delivery.
use super::*;
use crate::eventlog::Author;
use crate::node::work_observation::{CustodyWork, RetainedOrigin, reason};

mod checkpoints;
mod confirmation;
mod controls;
mod repair_quiet;
use crate::node::{
    privacy_sync::{HistoryDirectory, HistorySyncStamp, HistoryUpload},
    session::{self, mailbox},
};
use crate::storage::work_summary::BudgetCursor;
use mesh_talk_protocol::mailbox::rpc::{MailboxCursor, MailboxDeltaPage};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;

// Local hint namespace; it distinguishes rebuildable publication progress from
// receive checkpoints without changing their deployed key bytes.
pub(in crate::node) const HISTORY_PUBLICATION_KEY_SUFFIX: &[u8] = b"\0history-publication-v1";

/// A single transport owner fetches a federated wrapper at a time, even when
/// multiple relays advertise it. A cancelled owner releases the claim.
#[derive(Default)]
pub(in crate::node) struct BodyRequests {
    active: Mutex<HashSet<(ConversationId, EventId)>>,
    direct: Mutex<DirectAttachmentHints>,
}

// Both windows are participant-local hints. A mailbox ID is derived from the
// exact peer and relay keys; no attachment identity is sent to a post office.
const DIRECT_ATTACHMENT_IDS: usize = crate::eventlog::repository::STAGING_BATCH;
const DIRECT_ATTACHMENT_MAILBOXES: usize = 8;

#[derive(Default)]
struct DirectAttachmentHints {
    recent: VecDeque<(Author, EventId)>,
    generation: u64,
    projections: VecDeque<DirectAttachmentProjection>,
    projecting: HashSet<ConversationId>,
}

struct DirectAttachmentProjection {
    mailbox: ConversationId,
    generation: u64,
    // IDs only, including unavailable bodies so a failed optional projection
    // falls back to normal GET without repeating storage and crypto work.
    wrappers: HashMap<EventId, Option<EventId>>,
}

impl DirectAttachmentHints {
    fn remember(&mut self, chunks: impl IntoIterator<Item = (Author, EventId)>) {
        for chunk in chunks {
            if self.recent.contains(&chunk) {
                continue;
            }
            if self.recent.len() == DIRECT_ATTACHMENT_IDS {
                self.recent.pop_front();
            }
            self.recent.push_back(chunk);
            self.generation = self.generation.saturating_add(1);
        }
    }

    fn projection_update(
        &self,
        mailbox: ConversationId,
        author: Author,
    ) -> Option<(DirectAttachmentProjection, Vec<EventId>)> {
        let known = self
            .projections
            .iter()
            .find(|entry| entry.mailbox == mailbox);
        if known.is_some_and(|entry| entry.generation == self.generation) {
            return None;
        }
        let mut ids: Vec<_> = self
            .recent
            .iter()
            .filter_map(|(source, id)| (*source == author).then_some(*id))
            .collect();
        if ids.is_empty() {
            return None;
        }
        let mut projection = DirectAttachmentProjection {
            mailbox,
            generation: self.generation,
            wrappers: known.map_or_else(HashMap::new, |entry| entry.wrappers.clone()),
        };
        projection.wrappers.retain(|id, _| ids.contains(id));
        ids.retain(|id| !projection.wrappers.contains_key(id));
        Some((projection, ids))
    }

    fn install_projection(&mut self, projection: DirectAttachmentProjection) {
        if let Some(index) = self
            .projections
            .iter()
            .position(|entry| entry.mailbox == projection.mailbox)
        {
            if self.projections[index].generation > projection.generation {
                return;
            }
            self.projections.remove(index);
        } else if self.projections.len() == DIRECT_ATTACHMENT_MAILBOXES {
            self.projections.pop_front();
        }
        self.projections.push_back(projection);
    }

    fn matching_inner(&self, mailbox: ConversationId, outer: EventId) -> Option<EventId> {
        self.projections
            .iter()
            .find(|entry| entry.mailbox == mailbox)?
            .wrappers
            .iter()
            .find_map(|(&inner, &wrapped)| (wrapped == Some(outer)).then_some(inner))
    }
}

#[cfg(test)]
#[test]
fn direct_attachment_projection_is_mailbox_scoped_and_reuses_unchanged_work() {
    let mut hints = DirectAttachmentHints::default();
    let mailbox = ConversationId::new([1; 32]);
    let other_mailbox = ConversationId::new([2; 32]);
    let author = Author::from_ed25519([3; 32]);
    let other_author = Author::from_ed25519([4; 32]);
    let inner = EventId::new([5; 32]);
    let next = EventId::new([6; 32]);
    let outer = EventId::new([7; 32]);
    hints.remember([(author, inner)]);
    assert!(
        hints
            .projection_update(other_mailbox, other_author)
            .is_none()
    );
    let (mut projection, work) = hints.projection_update(mailbox, author).unwrap();
    assert_eq!(work, vec![inner]);
    projection.wrappers.insert(inner, Some(outer));
    hints.install_projection(projection);
    hints.remember([(author, inner)]);
    assert!(hints.projection_update(mailbox, author).is_none());
    assert_eq!(hints.matching_inner(mailbox, outer), Some(inner));
    assert_eq!(hints.matching_inner(other_mailbox, outer), None);
    hints.remember([(author, next)]);
    let (_, work) = hints.projection_update(mailbox, author).unwrap();
    assert_eq!(work, vec![next]);
    for value in 10..=35 {
        let mailbox = ConversationId::new([value; 32]);
        let (projection, _) = hints.projection_update(mailbox, author).unwrap();
        hints.install_projection(projection);
    }
    assert_eq!(hints.projections.len(), DIRECT_ATTACHMENT_MAILBOXES);
    for value in 10..=35 {
        hints.remember([(author, EventId::new([value; 32]))]);
    }
    assert_eq!(hints.recent.len(), DIRECT_ATTACHMENT_IDS);
    let (projection, _) = hints.projection_update(mailbox, author).unwrap();
    assert!(!projection.wrappers.contains_key(&inner));
}

struct DirectProjectionClaim<'a> {
    owner: &'a Mutex<DirectAttachmentHints>,
    mailbox: ConversationId,
}

impl Drop for DirectProjectionClaim<'_> {
    fn drop(&mut self) {
        self.owner
            .lock()
            .expect("direct attachment hints")
            .projecting
            .remove(&self.mailbox);
    }
}

#[derive(Debug, PartialEq, Eq)]
enum BodyBusy {
    Duplicate,
    Capacity,
}

pub(super) struct BodyRequest<'a> {
    owner: &'a BodyRequests,
    key: (ConversationId, EventId),
}

enum ReceiveEntry<'a> {
    Incoming(Option<BodyRequest<'a>>),
    Retry,
}

impl BodyRequests {
    fn claim_projection(
        &self,
        mailbox: ConversationId,
        author: Author,
    ) -> Option<(
        DirectProjectionClaim<'_>,
        DirectAttachmentProjection,
        Vec<EventId>,
    )> {
        let mut hints = self.direct.lock().expect("direct attachment hints");
        if hints.projecting.contains(&mailbox) {
            return None;
        }
        let (projection, ids) = hints.projection_update(mailbox, author)?;
        hints.projecting.insert(mailbox);
        Some((
            DirectProjectionClaim {
                owner: &self.direct,
                mailbox,
            },
            projection,
            ids,
        ))
    }

    #[cfg(test)]
    pub(super) fn hold_body(&self, mailbox: ConversationId, id: EventId) -> BodyRequest<'_> {
        self.try_claim((mailbox, id)).unwrap()
    }
    fn try_claim(&self, key: (ConversationId, EventId)) -> Result<BodyRequest<'_>, BodyBusy> {
        let mut active = self.active.lock().expect("mailbox body requests");
        if active.len() >= MAX_PENDING {
            return Err(BodyBusy::Capacity);
        }
        if !active.insert(key) {
            return Err(BodyBusy::Duplicate);
        }
        Ok(BodyRequest { owner: self, key })
    }
}

impl Drop for BodyRequest<'_> {
    fn drop(&mut self) {
        self.owner
            .active
            .lock()
            .expect("mailbox body requests")
            .remove(&self.key);
    }
}

#[cfg(test)]
#[test]
fn federated_body_claims_are_exact_and_released_on_cancellation() {
    let requests = BodyRequests::default();
    let mailbox = ConversationId::new([1; 32]);
    let id = EventId::new([2; 32]);
    let claim = requests.try_claim((mailbox, id)).unwrap();
    assert!(matches!(
        requests.try_claim((mailbox, id)),
        Err(BodyBusy::Duplicate)
    ));
    assert!(requests.try_claim((mailbox, EventId::new([3; 32]))).is_ok());
    assert!(
        requests
            .try_claim((ConversationId::new([4; 32]), id))
            .is_ok()
    );
    drop(claim);
    assert!(requests.try_claim((mailbox, id)).is_ok());
}

#[cfg(test)]
#[test]
fn cancelled_direct_projection_releases_exact_mailbox_without_publishing() {
    let requests = BodyRequests::default();
    let mailbox = ConversationId::new([1; 32]);
    let other = ConversationId::new([2; 32]);
    let author = Author::from_ed25519([3; 32]);
    let inner = EventId::new([4; 32]);
    requests.direct.lock().unwrap().remember([(author, inner)]);
    let (claim, _, ids) = requests.claim_projection(mailbox, author).unwrap();
    assert_eq!(ids, vec![inner]);
    assert!(requests.claim_projection(mailbox, author).is_none());
    assert!(requests.claim_projection(other, author).is_some());
    drop(claim);
    assert!(requests.claim_projection(mailbox, author).is_some());
}

pub(in crate::node) const WRAPPER_PAGE_IDS: usize = 16;
const MAX_VIEWS: usize = 4;
const MAX_PUBLICATION_PREFIXES: usize = 64;
const MAX_COMPLETED_PUBLICATIONS: usize = 128;
const MAX_RECEIVE_OWNERS: usize = 2;
// A participant can alternate between local and federated scopes on several
// relays. Keep a small FIFO of settled positions without extending admission.
const MAX_DISPLACED_RECEIVE_CURSORS: usize = 8;
const UNFINISHED_IDLE: std::time::Duration = std::time::Duration::from_secs(30);
const MAX_PENDING: usize = 256;
pub(in crate::node) const RETAINED_PREFIX_LIMIT: usize = 16;
// At most one mailbox page can require classification on a fresh runtime.
const MAX_SESSION_RECHECKS: usize = 64;
const MAX_RESULTS: usize = 64;
const MAX_UNSELECTED_TARGETS: usize = 64;
const MAX_UNSELECTED_SCOPE_BYTES: usize = 256;
// Six entry owners, IDs only; independent of the 16-KiB receipt envelope.
const MAX_REPAIR_HINT_BYTES: usize = 2 * 1024 * 1024;
use mesh_talk_protocol::mailbox::MAX_INNER_BYTES;

#[cfg(test)]
thread_local! {
    pub(super) static COMPLETION_STAMP_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    pub(super) static CONTROL_SCOPE_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static SHAPE_PAGES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    pub(super) static HISTORY_HINT_BATCHES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    pub(super) static HISTORY_METADATA_ROWS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    pub(in crate::node) static HISTORY_PROBE_CHECKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    pub(super) static PROBE_WINDOW_LOOKUPS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    pub(super) static EXPIRE_PREPARATION: std::cell::Cell<Option<DrainPhase>> = const { std::cell::Cell::new(None) };
    pub(super) static SCALAR_RETAINED_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    pub(in crate::node) static RECEIVE_ENTRY_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
async fn expire_preparation_for_test(phase: DrainPhase) {
    if EXPIRE_PREPARATION.get() == Some(phase) {
        EXPIRE_PREPARATION.set(None);
        tokio::time::pause();
        tokio::time::advance(std::time::Duration::from_secs(6)).await;
        tokio::time::resume();
    }
}

#[derive(Clone, Copy, Debug)]
enum UploadScope {
    History,
    ReceiveOnly,
}

#[derive(Debug, PartialEq, Eq)]
enum LeaseBusy {
    NoSlot,
    Locked,
    Active,
}

impl LeaseBusy {
    fn activity(self, scope: UploadScope) -> crate::storage::work_summary::Activity {
        use crate::storage::work_summary::Activity;
        match (self, scope) {
            (Self::NoSlot, UploadScope::History) => Activity::LeaseHistoryFull,
            (Self::NoSlot, UploadScope::ReceiveOnly) => Activity::LeaseReceiveFull,
            (Self::Locked, _) => Activity::LeaseLocked,
            (Self::Active, _) => Activity::LeaseActive,
        }
    }
}

type UploadEntryOwner = Arc<Mutex<UploadEntry>>;

#[derive(Default)]
pub(in crate::node) struct UploadCache {
    history_wrappers: HistoryWrappers,
    verified_receipts: Vec<Option<[u8; 32]>>,
    entries: BTreeMap<Vec<u8>, UploadEntryOwner>,
    receive_entries: BTreeMap<Vec<u8>, UploadEntryOwner>,
    receive_cursors: VecDeque<(Vec<u8>, ReceiveCursor)>,
    // Optional selected-membership absence only; no custody/permission state.
    unselected: VecDeque<UnselectedTarget>,
    quiet_consents: controls::QuietConsentCache,
    settled_repairs: repair_quiet::QuietRepairCache,
    rejected: VecDeque<RejectionPause>,
    // A displaced publisher retains only scalar progress, without holding its selection.
    publication_prefixes: VecDeque<(Vec<u8>, PublicationPrefix)>,
    // Send-only receipts can lose their optional SQL slot to receive progress.
    // Retain no view, cursor, pending work or payload with these bounded hints.
    completed_publications: VecDeque<(Vec<u8>, Receipt)>,
}

// A short scheduling hint only. The checkpoint remains pending and no
// transport, retention or application evidence is created by a hit.
#[derive(PartialEq, Eq)]
struct RejectedRetry {
    key: Vec<u8>,
    id: EventId,
    cursor: MailboxCursor,
    local: (i64, i64),
    privacy: u64,
    bridge: u64,
}

const INITIAL_REJECTION_DELAY: std::time::Duration = std::time::Duration::from_secs(30);

struct RejectionPause {
    scope: RejectedRetry,
    until: tokio::time::Instant,
    delay: std::time::Duration,
}

impl UploadCache {
    #[cfg(test)]
    pub(super) fn age_rejections(&mut self, elapsed: std::time::Duration) {
        assert!(!self.rejected.is_empty());
        for hint in &mut self.rejected {
            hint.until -= elapsed;
        }
    }

    // Extract an expired hint only for its next attempt. A lookup during
    // cooldown cannot slide it. Cancellation or any other outcome drops the
    // old streak, and only a second authenticated rejection can lengthen it.
    fn next_rejection_delay(
        &mut self,
        scope: &RejectedRetry,
        duplicate: bool,
    ) -> Result<std::time::Duration, crate::storage::work_summary::Activity> {
        use std::time::Duration;
        const INITIAL: Duration = INITIAL_REJECTION_DELAY;
        const LIMIT: Duration = Duration::from_secs(300);
        let now = tokio::time::Instant::now();
        let Some(index) = self
            .rejected
            .iter()
            .position(|hint| hint.scope.id == scope.id && hint.scope.key == scope.key)
        else {
            return Ok(INITIAL);
        };
        let hint = &self.rejected[index];
        if hint.scope == *scope && hint.until > now {
            return Err(crate::storage::work_summary::Activity::RejectionPaused);
        }
        // Another relay owns this exact body. Leave the expired hint due:
        // no GET ran here, so neither consume the streak nor advance its clock.
        if duplicate && hint.scope == *scope {
            return Err(crate::storage::work_summary::Activity::RejectionBusy);
        }
        // A sparse drain can arrive well after the deadline. It still runs
        // immediately, but a fresh matching rejection keeps the earned delay.
        let delay = if hint.scope == *scope {
            (hint.delay * 2).min(LIMIT)
        } else {
            INITIAL
        };
        self.rejected.remove(index);
        Ok(delay)
    }

    fn remember_rejection(&mut self, scope: RejectedRetry, delay: std::time::Duration) {
        if self.rejected.len() >= MAX_PENDING {
            self.rejected.pop_front();
        }
        self.rejected.push_back(RejectionPause {
            scope,
            until: tokio::time::Instant::now() + delay,
            delay,
        });
    }
}
/// Immutable mappings span transient upload views. Keep cache ownership separate
/// from selection, permission and relay custody, which are always checked live.
#[derive(Default)]
struct HistoryWrappers {
    pairs: std::collections::HashMap<(ConversationId, EventId), HistoryWrapper>,
    slots: Vec<(ConversationId, EventId)>,
    replacements: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WrapperShape {
    Unknown,
    Single,
    Segmented { tail: EventId },
}

struct WrappedUpload {
    inner: EventId,
    wrapper: Event,
    history: bool,
}

enum HistoryBody {
    Wrapped(WrappedUpload),
    NeedsSegmentation(Event),
}

#[derive(Debug, PartialEq, Eq)]
struct HistoryWrapper {
    outer: EventId,
    shape: WrapperShape,
    // A signed hint was read or accepted during this entry's lifetime.
    // This is never evidence of current storage, selection or custody.
    hint_recorded: bool,
}

impl HistoryWrappers {
    // Six bounded upload/receive owners can interleave their scans. Keep a
    // shared allocation without reserving memory for inactive owners.
    const CAPACITY: usize = (MAX_VIEWS + MAX_RECEIVE_OWNERS) * 2048;

    // Sequential eviction at capacity + one page makes every page cold.
    // Keep replacements together so a miss doesn't scatter across 16 SQL
    // lookups. Alternate halves so even an unaligned page of new mappings
    // cannot evict one of its own earlier insertions.
    fn replacement_slot(&mut self) -> usize {
        const HALF: usize = HistoryWrappers::CAPACITY / 2;
        const { assert!(HALF.is_multiple_of(WRAPPER_PAGE_IDS)) };
        let index = self.replacements as usize;
        self.replacements = self.replacements.wrapping_add(1);
        let page = index / WRAPPER_PAGE_IDS;
        // Disperse groups within each half. Fold the low bits into the
        // high bits to avoid repeating the same order on longer sweeps.
        let phase = (page as u32).wrapping_mul(0x9e37_79b9);
        let fraction = u64::from(phase ^ (phase << 16));
        let group = (fraction * (HALF / WRAPPER_PAGE_IDS) as u64) >> 32;
        (page % 2) * HALF + group as usize * WRAPPER_PAGE_IDS + index % WRAPPER_PAGE_IDS
    }

    fn missing(&self, mailbox: ConversationId, ids: &[EventId]) -> Vec<EventId> {
        ids.iter()
            .copied()
            .filter(|id| !self.pairs.contains_key(&(mailbox, *id)))
            .collect()
    }

    fn remember(
        &mut self,
        mailbox: ConversationId,
        inner: EventId,
        outer: EventId,
    ) -> &mut HistoryWrapper {
        self.remember_for_page(mailbox, inner, outer, &[])
    }

    fn remember_for_page(
        &mut self,
        mailbox: ConversationId,
        inner: EventId,
        outer: EventId,
        page: &[EventId],
    ) -> &mut HistoryWrapper {
        let key = (mailbox, inner);
        let fresh = || HistoryWrapper {
            outer,
            shape: WrapperShape::Unknown,
            hint_recorded: false,
        };
        if self.slots.len() == Self::CAPACITY && !self.pairs.contains_key(&key) {
            // Warming a miss must preserve hits already omitted from the SQL
            // lookup. Consecutive candidates have distinct offsets for one
            // page, even across counter wrap. At most 15 other IDs can match.
            debug_assert!(page.len() <= WRAPPER_PAGE_IDS);
            let mut slot = self.replacement_slot();
            for _ in 0..page.len() {
                let (scope, id) = self.slots[slot];
                if scope != mailbox || !page.contains(&id) {
                    break;
                }
                slot = self.replacement_slot();
            }
            let victim = std::mem::replace(&mut self.slots[slot], key);
            let removed = self.pairs.remove(&victim);
            debug_assert!(removed.is_some());
            return self.pairs.entry(key).or_insert_with(fresh);
        }
        let pair = self.pairs.entry(key).or_insert_with(|| {
            self.slots.push(key);
            fresh()
        });
        if pair.outer != outer {
            *pair = fresh();
        }
        pair
    }
}

#[cfg(test)]
#[test]
fn history_wrapper_cache_is_mailbox_scoped_and_duplicate_observations_are_bounded() {
    let mut hints = HistoryWrappers::default();
    let mailbox = ConversationId::new([1; 32]);
    let other = ConversationId::new([2; 32]);
    let first = EventId::new([3; 32]);
    let outer = EventId::new([4; 32]);
    hints.remember(mailbox, first, outer);
    hints.remember(other, first, first);
    for seq in 2..=HistoryWrappers::CAPACITY {
        let mut id = [0; 32];
        id[..8].copy_from_slice(&(seq as u64).to_be_bytes());
        hints.remember(other, first, first);
        hints.remember(mailbox, EventId::new(id), outer);
    }
    assert_eq!(hints.pairs.len(), HistoryWrappers::CAPACITY);
    assert!(hints.pairs.capacity() <= 16_384);
    assert!(hints.slots.capacity() <= 16_384);
    assert_eq!(hints.slots.len(), hints.pairs.len());
    assert_eq!(hints.replacements, 1);
    assert!(!hints.pairs.contains_key(&(mailbox, first)));
    assert_eq!(
        hints.pairs.get(&(other, first)),
        Some(&HistoryWrapper {
            outer: first,
            shape: WrapperShape::Unknown,
            hint_recorded: false
        })
    );

    // A page may straddle the replacement counter wrap. Keep its entire
    // prefix, discard a replaced mapping's shape and leave hits in place.
    hints.replacements = u32::MAX - 7;
    let ids: Vec<_> = (0..WRAPPER_PAGE_IDS)
        .map(|i| EventId::new([i as u8 + 10; 32]))
        .collect();
    for &id in &ids {
        let pair = hints.remember(other, id, outer);
        pair.hint_recorded = true;
        pair.shape = WrapperShape::Single;
    }
    assert!(hints.missing(other, &ids).is_empty());
    let before = hints.replacements;
    let pair = hints.remember(other, ids[0], first);
    assert_eq!(pair.outer, first);
    assert!(!pair.hint_recorded);
    assert_eq!(pair.shape, WrapperShape::Unknown);
    assert_eq!(hints.replacements, before);
}

#[cfg(test)]
#[test]
fn history_wrapper_replay_avoids_cyclic_page_misses_after_overflow() {
    const PAGES: usize = HistoryWrappers::CAPACITY / WRAPPER_PAGE_IDS;
    for (pages, limit) in [
        (PAGES, 0),
        (PAGES + 1, 4),
        (PAGES + 24, 96),
        (2 * PAGES, 1300),
    ] {
        let mut hints = HistoryWrappers::default();
        let mailbox = ConversationId::new([1; 32]);
        let outer = EventId::new([2; 32]);
        // A single cold key requires a lookup even if all others are hot.
        let ids: Vec<_> = (0..pages * WRAPPER_PAGE_IDS)
            .map(|rank| {
                let mut bytes = [0; 32];
                bytes[..8].copy_from_slice(&(rank as u64).to_le_bytes());
                EventId::new(bytes)
            })
            .collect();
        let mut misses = Vec::new();
        for _ in 0..5 {
            let mut cold_pages = 0;
            for page in ids.chunks(WRAPPER_PAGE_IDS) {
                let missing = hints.missing(mailbox, page);
                cold_pages += usize::from(!missing.is_empty());
                for inner in missing {
                    hints.remember_for_page(mailbox, inner, outer, page);
                }
                assert!(hints.missing(mailbox, page).is_empty());
            }
            assert_eq!(hints.pairs.len(), HistoryWrappers::CAPACITY);
            misses.push(cold_pages);
        }
        eprintln!("history wrapper cold pages {pages}: {misses:?}");
        assert_eq!(misses[0], pages);
        assert!(
            misses[1..].iter().all(|&count| count <= limit),
            "{pages} pages: {misses:?}"
        );
    }
}

struct UnselectedTarget {
    scope: Vec<u8>,
    stamp: HistorySyncStamp,
    inner: EventId,
}
#[derive(Clone)]
struct FileDispatchRemote {
    binding: RemoteBinding,
    floor: (i64, i64),
    manifest: Option<EventId>,
}

// Connection-local page state disappears on cancellation. Keep only the
// acknowledged ranks on the exclusive publication owner. This
// cannot answer a custody request or establish a completed publication.
#[derive(Clone)]
struct PendingDispatch {
    // Ordering only. Neither a wrapper nor an answer crosses streams.
    prioritized: Option<EventId>,
    remote: RemoteBinding,
    floor: (i64, i64),
    dense: Option<DispatchedRanks>,
    sparse: Option<SparseDispatch>,
}

impl PendingDispatch {
    fn resume(
        &self,
        remote: &RemoteBinding,
        floor: (i64, i64),
        order: crate::eventlog::repository::order::OrderGeneration,
    ) -> Option<Self> {
        (self.remote.accepts(self.floor, remote, floor)
            && (self.dense.is_some() || self.sparse.is_some())
            && self
                .dense
                .is_none_or(|prefix| prefix.job == order.job && (prefix.last as u64) < order.count)
            && self.sparse.as_ref().is_none_or(|sparse| {
                sparse.job == order.job
                    && sparse.valid()
                    && sparse
                        .runs
                        .last()
                        .is_some_and(|&(_, last)| (last as u64) < order.count)
            }))
        .then(|| self.clone())
    }
}

struct PublicationPrefix {
    pending_dispatch: Option<PendingDispatch>,
    file_dispatch_remote: Option<FileDispatchRemote>,
    selection: [u8; 16],
    stamp: HistorySyncStamp,
    rank: i64,
    last: (EventId, EventId),
}

struct UploadEntry {
    history_publication: bool,
    displaced_prefix: Option<PublicationPrefix>,
    pending_dispatch: Option<PendingDispatch>,
    active_leases: usize,
    used: std::time::Instant,
    progress_at: std::time::Instant,
    progress_generation: u64,
    // Only a ready export can have multiple readers. Each entry owns its
    // cursor and remote evidence. Extending the local cut requires exclusivity.
    view: Option<Arc<HistoryUpload>>,
    rank: i64,
    complete: bool,
    stamp: Option<HistorySyncStamp>,
    last: Option<(EventId, EventId)>,
    file_dispatch_remote: Option<FileDispatchRemote>,
    receipt: Option<Receipt>,
    repair_hints: BTreeMap<EventId, EventId>,
    repair_declarations: HashSet<EventId>,
    repair_lease: Option<super::super::node::ProfileCompactionLease>,
    repair_generation: u64,
    // Fence cold reads across explicit same-generation repair invalidation.
    repair_reset_epoch: u64,
    repair_progress: std::time::Instant,
}
impl UploadEntry {
    fn resumable_selection(&self) -> Option<[u8; 16]> {
        if self.complete || !(self.history_publication || self.file_dispatch_remote.is_some()) {
            return None;
        }
        self.stamp.as_ref()?;
        self.last?;
        self.view.as_ref()?.ready_selection_id()
    }

    fn take_publication_prefix(&mut self) -> Option<PublicationPrefix> {
        // Cancellation between admission and the first delta leaves the old
        // prefix unconsumed. Return it without inventing any new progress.
        if self.view.is_none() {
            return self.displaced_prefix.take();
        }
        Some(PublicationPrefix {
            selection: self.resumable_selection()?,
            stamp: self.stamp.clone()?,
            rank: self.rank,
            last: self.last?,
            pending_dispatch: self.pending_dispatch.take(),
            file_dispatch_remote: self.file_dispatch_remote.clone(),
        })
    }

    /// A full stamp change can preserve the exact interrupted publication
    /// after a fresh checkout. Never transfer its priority or a file cursor.
    fn restore_publication_prefix(
        &mut self,
        stamp: Option<&HistorySyncStamp>,
        intent: MailboxIntent,
    ) -> BudgetCursor {
        let (Some(mut prefix), Some(current), Some(view)) =
            (self.displaced_prefix.take(), stamp, self.view.as_deref())
        else {
            return BudgetCursor::MissingPlan;
        };
        let outcome = if current == &prefix.stamp
            && (self.history_publication || intent == MailboxIntent::FileDispatch)
            && view.ready_selection_id() == Some(prefix.selection)
        {
            BudgetCursor::Kept
        } else if self.history_publication
            && current != &prefix.stamp
            && view.reusable_history_selection(current) == Some(prefix.selection)
        {
            if let Some(pending) = &mut prefix.pending_dispatch {
                pending.prioritized = None;
            }
            BudgetCursor::Refreshed
        } else {
            return BudgetCursor::MissingPlan;
        };
        self.rank = prefix.rank;
        self.last = Some(prefix.last);
        self.pending_dispatch = prefix.pending_dispatch;
        outcome
    }

    fn has_history_cursor(&self) -> bool {
        self.rank >= 0 || self.last.is_some()
    }

    fn protect_unfinished(&self, generation: u64, now: std::time::Instant) -> bool {
        self.view.is_some()
            && !self.complete
            && self.progress_generation == generation
            && now.saturating_duration_since(self.progress_at) < UNFINISHED_IDLE
    }
    fn note_progress(&mut self, advanced: bool, generation: u64, now: std::time::Instant) {
        if advanced {
            self.progress_at = now;
            self.progress_generation = generation;
        }
    }

    fn remember_repair_hint(
        &mut self,
        inner: EventId,
        outer: EventId,
    ) -> Result<(), session::SessionError> {
        let bytes = self.repair_hints.len() * 64 + self.repair_declarations.len() * 32;
        if !self.repair_hints.contains_key(&inner) && bytes + 64 > MAX_REPAIR_HINT_BYTES {
            return Err(session::SessionError::ResourceUnavailable);
        }
        self.repair_hints.insert(inner, outer);
        Ok(())
    }
    fn remember_repair_declaration(
        &mut self,
        inner: EventId,
    ) -> Result<bool, session::SessionError> {
        let bytes = self.repair_hints.len() * 64 + self.repair_declarations.len() * 32;
        if !self.repair_declarations.contains(&inner) && bytes + 32 > MAX_REPAIR_HINT_BYTES {
            return Err(session::SessionError::ResourceUnavailable);
        }
        Ok(self.repair_declarations.insert(inner))
    }
}
struct Lease(UploadEntryOwner);

// Keep admission owned until cancellation cleanup finishes, independent of the
// caller progress's drop order. Only ready views borrowed for exact targets retire;
// partial preparation and preexisting uploads retain their normal protection.
pub(super) struct TransientReadyView {
    lease: Lease,
    retire: bool,
}
impl TransientReadyView {
    // Return only the local export on success. Release the entry lock before
    // rechecking the source, and keep admission until retirement finishes.
    pub(super) fn return_selection(mut self, node: &Node) {
        let upload = self.lease.0.lock().expect("upload entry").view.take();
        self.retire = false;
        if let Some(upload) = upload {
            node.retain_mailbox_selection(upload, None);
        }
    }
}
impl Drop for TransientReadyView {
    fn drop(&mut self) {
        if self.retire {
            let retired = self.lease.0.lock().expect("upload entry").view.take();
            drop(retired);
        }
    }
}
impl Lease {
    // Cleanup retains actual admission; dropping the caller cannot admit a new
    // user of this entry before its temporary selection has retired.
    fn retain(&self) -> Self {
        let mut entry = self.0.lock().expect("upload entry");
        assert!(entry.active_leases != 0, "retain an active upload lease");
        entry.active_leases = entry
            .active_leases
            .checked_add(1)
            .expect("bounded upload leases");
        Self(self.0.clone())
    }
}
impl Drop for Lease {
    fn drop(&mut self) {
        let mut entry = self.0.lock().expect("upload entry");
        entry.active_leases = entry
            .active_leases
            .checked_sub(1)
            .expect("active upload lease");
    }
}
impl UploadCache {
    pub(in crate::node) fn repair_maintenance_deadline(
        &self,
        generation: u64,
    ) -> Option<tokio::time::Instant> {
        let now = tokio::time::Instant::now();
        self.entries
            .values()
            .chain(self.receive_entries.values())
            .filter_map(|entry| {
                let entry = match entry.try_lock() {
                    Ok(entry) => entry,
                    Err(std::sync::TryLockError::WouldBlock) => {
                        return Some(now + std::time::Duration::from_secs(3));
                    }
                    Err(std::sync::TryLockError::Poisoned(error)) => {
                        panic!("upload entry: {error}")
                    }
                };
                entry.repair_lease.as_ref()?;
                Some(if entry.repair_generation != generation {
                    now
                } else {
                    tokio::time::Instant::from_std(entry.repair_progress)
                        + std::time::Duration::from_millis(30_001)
                })
            })
            .min()
    }
    fn unselected_target(
        &mut self,
        scope: &[u8],
        stamp: &HistorySyncStamp,
        inner: EventId,
    ) -> bool {
        self.unselected
            .retain(|entry| entry.scope != scope || &entry.stamp == stamp);
        self.unselected
            .iter()
            .any(|entry| entry.scope == scope && &entry.stamp == stamp && entry.inner == inner)
    }
    fn remember_unselected(&mut self, scope: &[u8], stamp: &HistorySyncStamp, inner: EventId) {
        // 64 entries, each <=256 scope bytes + two fixed 32-byte values. No
        // historical body, persistent tombstone or SQL selection is retained.
        if scope.len() > MAX_UNSELECTED_SCOPE_BYTES || self.unselected_target(scope, stamp, inner) {
            return;
        }
        if self.unselected.len() == MAX_UNSELECTED_TARGETS {
            self.unselected.pop_front();
        }
        self.unselected.push_back(UnselectedTarget {
            scope: scope.to_vec(),
            stamp: stamp.clone(),
            inner,
        });
    }

    pub(in crate::node) fn observed_len(&self) -> usize {
        self.entries.len() + self.receive_entries.len()
    }
    pub(in crate::node) fn observed_control_hints(&self) -> usize {
        self.quiet_consents.len()
    }

    #[cfg(test)]
    pub(super) fn clear_history_wrappers(&mut self) {
        self.history_wrappers = HistoryWrappers::default();
    }

    #[cfg(test)]
    pub(super) fn clear(&mut self) {
        self.verified_receipts.clear();
        self.entries.clear();
        self.receive_entries.clear();
        self.receive_cursors.clear();
        self.unselected.clear();
        self.publication_prefixes.clear();
        self.completed_publications.clear();
        self.quiet_consents = Default::default();
        self.rejected.clear();
        self.settled_repairs.clear();
    }

    pub(in crate::node) fn clear_receive_repair_leases(&mut self) {
        self.receive_cursors.clear();
        self.rejected.clear();
        self.settled_repairs.clear();
        for entry in self.entries.values().chain(self.receive_entries.values()) {
            let mut entry = match entry.try_lock() {
                Ok(entry) => entry,
                // Compaction protection is conservative, not publication
                // authority. Retry contended owners on a later maintenance pass.
                Err(std::sync::TryLockError::WouldBlock) => continue,
                Err(std::sync::TryLockError::Poisoned(error)) => {
                    panic!("upload entry: {error}");
                }
            };
            entry.repair_reset_epoch = entry.repair_reset_epoch.wrapping_add(1);
            entry.repair_lease = None;
            entry.repair_declarations.clear();
            if let Some(receipt) = entry.receipt.as_mut() {
                receipt.repair = None;
            }
        }
    }
    pub(in crate::node) fn clear_stale_receive_repair_leases(&mut self, generation: u64) {
        for entry in self.entries.values().chain(self.receive_entries.values()) {
            let mut entry = match entry.try_lock() {
                Ok(entry) => entry,
                // Compaction protection is conservative, not publication
                // authority. Retry contended owners on a later maintenance pass.
                Err(std::sync::TryLockError::WouldBlock) => continue,
                Err(std::sync::TryLockError::Poisoned(error)) => {
                    panic!("upload entry: {error}");
                }
            };
            if entry.repair_generation != generation
                || tokio::time::Instant::now()
                    .into_std()
                    .saturating_duration_since(entry.repair_progress)
                    > std::time::Duration::from_secs(30)
            {
                entry.repair_reset_epoch = entry.repair_reset_epoch.wrapping_add(1);
                entry.repair_lease = None;
                entry.repair_declarations.clear();
                if let Some(repair) = entry
                    .receipt
                    .as_mut()
                    .and_then(|receipt| receipt.repair.as_mut())
                    && repair.active
                {
                    // Protection was abandoned: earlier raw parents may now be
                    // compacted. Rewind this runtime's derived scan conservatively.
                    repair.scan = repair.captured.clone();
                    let upper = repair
                        .scan
                        .window
                        .unwrap_or((repair.scan.after, repair.scan.revision));
                    repair.scan.after = 0;
                    repair.scan.window = Some(upper);
                    repair.page = None;
                    repair.scan_complete = false;
                    repair.spent.fill(0);
                }
                if entry.repair_generation != generation
                    && let Some(repair) = entry
                        .receipt
                        .as_mut()
                        .and_then(|receipt| receipt.repair.as_mut())
                {
                    repair.spent.fill(0);
                }
            }
        }
    }
    // A paused sender still needs its exact export for the next page. Share
    // only the ready local cut. Never wait for an entry or take its progress.
    fn idle_publication(
        &self,
        peer: &PublicIdentity,
        stamp: &HistorySyncStamp,
        resume: Option<[u8; 16]>,
    ) -> Option<Arc<HistoryUpload>> {
        self.entries.values().find_map(|owner| {
            let mut entry = owner.try_lock().ok()?;
            if entry.active_leases != 0
                || !entry.history_publication
                || entry.displaced_prefix.is_some()
                || entry.stamp.as_ref() != Some(stamp)
            {
                return None;
            }
            let view = entry.view.as_ref()?;
            let selection = view.reusable_history_selection(stamp)?;
            if view.recipient() != peer || resume.is_some_and(|id| id != selection) {
                return None;
            }
            if !entry.complete {
                entry.last?; // At least one acknowledged row, no preparation in flight.
                return Some(Arc::clone(view));
            }
            if &entry.receipt.as_ref()?.completed.as_ref()?.local != stamp {
                return None;
            }
            // The receipt keeps the donor's acknowledged ranks. Retire the
            // runtime cursor with the view, just as on a normal eviction.
            entry.rank = -1;
            entry.last = None;
            entry.pending_dispatch = None;
            entry.complete = false;
            entry.stamp = None;
            entry.view.take()
        })
    }

    // Return the removed owner to the caller: its SQL retirement must run only
    // after the global cache guard is released.
    fn acquire(
        &mut self,
        key: &[u8],
        scope: UploadScope,
        generation: u64,
        now: std::time::Instant,
    ) -> Result<(Lease, Option<UploadEntryOwner>), LeaseBusy> {
        // Receive-only work cannot construct a history selection. Its receipt
        // and repair state has an independent, strictly bounded admission lane.
        let (entries, limit) = match scope {
            UploadScope::History => (&mut self.entries, MAX_VIEWS),
            UploadScope::ReceiveOnly => (&mut self.receive_entries, MAX_RECEIVE_OWNERS),
        };
        let mut retired = None;
        if !entries.contains_key(key) {
            let victim = if entries.len() >= limit {
                let oldest = entries
                    .iter()
                    .filter_map(|(k, e)| {
                        let e = match e.try_lock() {
                            Ok(entry) => entry,
                            Err(std::sync::TryLockError::WouldBlock) => return None,
                            Err(std::sync::TryLockError::Poisoned(error)) => {
                                panic!("upload entry: {error}");
                            }
                        };
                        if e.active_leases != 0 || e.protect_unfinished(generation, now) {
                            return None;
                        }
                        // Empty/completed entries yield before expired or
                        // authority-stale unfinished work. Capacity stays fixed.
                        let pending = e.view.is_some() && !e.complete;
                        Some((k.clone(), pending, e.used))
                    })
                    .min_by_key(|(_, pending, used)| (*pending, *used))
                    .map(|(k, _, _)| k)
                    .ok_or(LeaseBusy::NoSlot)?;
                Some(oldest)
            } else {
                None
            };
            // Only after admission succeeds, claim the requested scope before
            // retiring the victim. At capacity the incoming hint may itself be
            // the FIFO head, especially when callers rotate between scopes.
            let receipt = match scope {
                UploadScope::ReceiveOnly => self
                    .receive_cursors
                    .iter()
                    .position(|(scope, _)| scope.as_slice() == key)
                    .and_then(|at| self.receive_cursors.remove(at))
                    .filter(|(_, cursor)| cursor.generation == generation)
                    .map(|(_, cursor)| cursor.into_receipt()),
                UploadScope::History => self
                    .completed_publications
                    .iter()
                    .position(|(scope, _)| scope.as_slice() == key)
                    .and_then(|at| self.completed_publications.remove(at))
                    .map(|(_, receipt)| receipt),
            };
            let displaced_prefix = self
                .publication_prefixes
                .iter()
                .position(|(scope, _)| scope.as_slice() == key)
                .and_then(|at| self.publication_prefixes.remove(at))
                .map(|(_, prefix)| prefix);
            if let Some(oldest) = victim {
                retired = entries.remove(&oldest);
                if let Some(owner) = &retired
                    && let Ok(mut entry) = owner.try_lock()
                {
                    if matches!(scope, UploadScope::ReceiveOnly) {
                        if oldest.len() <= MAX_UNSELECTED_SCOPE_BYTES
                            && let Some(cursor) = ReceiveCursor::settled(&entry, generation)
                        {
                            if self.receive_cursors.len() == MAX_DISPLACED_RECEIVE_CURSORS {
                                self.receive_cursors.pop_front();
                            }
                            self.receive_cursors.push_back((oldest, cursor));
                        }
                    } else if let Some(prefix) = entry.take_publication_prefix() {
                        if self.publication_prefixes.len() == MAX_PUBLICATION_PREFIXES {
                            self.publication_prefixes.pop_front();
                        }
                        self.publication_prefixes.push_back((oldest, prefix));
                    } else if (entry.history_publication || entry.file_dispatch_remote.is_some())
                        && oldest.len() <= MAX_UNSELECTED_SCOPE_BYTES
                        && let Some(receipt) = &entry.receipt
                        && receipt.completed.is_some()
                        && receipt.cursor.is_none()
                        && receipt.pending.is_empty()
                        && receipt.repair.is_none()
                        && !receipt.session_only
                    {
                        if self.completed_publications.len() == MAX_COMPLETED_PUBLICATIONS {
                            self.completed_publications.pop_front();
                        }
                        self.completed_publications
                            .push_back((oldest, receipt.clone()));
                    }
                }
            }
            entries.insert(
                key.to_vec(),
                Arc::new(Mutex::new(UploadEntry {
                    history_publication: false,
                    // The first delta validates the displaced file prefix against
                    // this authenticated relay and both progress floors.
                    file_dispatch_remote: displaced_prefix
                        .as_ref()
                        .and_then(|prefix| prefix.file_dispatch_remote.clone()),
                    displaced_prefix,
                    pending_dispatch: None,
                    active_leases: 0,
                    used: now,
                    progress_at: now,
                    progress_generation: generation,
                    view: None,
                    rank: -1,
                    complete: false,
                    stamp: None,
                    last: None,
                    receipt,
                    repair_hints: BTreeMap::new(),
                    repair_declarations: HashSet::new(),
                    repair_lease: None,
                    repair_generation: 0,
                    repair_reset_epoch: 0,
                    repair_progress: tokio::time::Instant::now().into_std(),
                })),
            );
        }
        let entry = entries.get(key).expect("installed upload entry").clone();
        {
            let mut e = match entry.try_lock() {
                Ok(entry) => entry,
                Err(std::sync::TryLockError::WouldBlock) => {
                    return Err(LeaseBusy::Locked);
                }
                Err(std::sync::TryLockError::Poisoned(error)) => {
                    panic!("upload entry: {error}");
                }
            };
            if e.active_leases != 0 {
                return Err(LeaseBusy::Active);
            }
            e.active_leases = 1;
            e.used = now;
        }
        Ok((Lease(entry), retired))
    }
}
#[derive(Default)]
pub(super) enum Mode {
    #[default]
    Unknown,
    Legacy,
    Active(Box<State>),
}
impl OpaqueMailboxProgress {
    // The manifest travels in the pair's DM history. The separate file
    // conversation and group dispatches must recover every requested chunk.
    fn private_manifest_target(&self) -> Option<EventId> {
        match (self.intent, self.conversation, self.dispatch_identity) {
            (MailboxIntent::FileDispatch, Some(dm), Some((file, manifest))) if dm != file => {
                Some(manifest)
            }
            _ => None,
        }
    }

    // Classify by the dispatch phase, even when a different task owns the turn.
    fn file_probe_activity(&self, inner: EventId) -> crate::storage::work_summary::Activity {
        use crate::storage::work_summary::Activity;
        match self.dispatch_identity {
            None => Activity::FileGroupProbe,
            Some((file, _)) if self.conversation == Some(file) => Activity::FileChunkProbe,
            Some((_, target)) if inner == target => Activity::FileDmTargetProbe,
            Some(_) => Activity::FileDmPriorProbe,
        }
    }

    pub(in crate::node) fn acknowledged_new_upload(&self) -> bool {
        matches!(&self.incremental, Mode::Active(state) if state.wrote)
    }

    fn private_file_dispatch(&self) -> bool {
        self.intent == MailboxIntent::FileDispatch && self.dispatch_identity.is_some()
    }

    /// With negotiation, delta and controls out of the way, the first work
    /// after yielding is the private file's live history admission check.
    /// This describes the next step and conveys no permission itself.
    pub(in crate::node) fn private_file_history_continuation(&self) -> bool {
        self.private_file_dispatch()
            && self.conversation.is_some()
            && matches!(&self.incremental, Mode::Active(active)
                if active.remote_done
                    && active.controls.as_ref().is_some_and(controls::ControlQueue::is_empty)
                    && active.history_checked
                    && !active.history_done)
    }
}

pub(super) struct QuietControlProof(controls::ControlScope);
pub(super) struct State {
    key: Vec<u8>,
    lease: Lease,
    receipt: Receipt,
    saved: Option<Receipt>,
    page: Option<MailboxDeltaPage>,
    incoming: VecDeque<EventId>,
    // Index probe only. Never persisted with the receipt or used as proof.
    retained_scope_hint: Option<ConversationId>,
    retained_origin: RetainedOrigin,
    legacy_prefix: Option<Box<[u8]>>,
    remote_done: bool,
    retry: Option<VecDeque<EventId>>,
    // This stream alone can reuse an early upload. Neither value is a
    // checkpoint, a contiguous dispatch prefix or a durable custody proof.
    pub(super) priority_target: Option<EventId>,
    early_upload: Option<(EventId, EventId)>,
    history_checked: bool,
    history_done: bool,
    pub(super) history_skipped: bool,
    controls_initially_empty: bool,
    history_ids: VecDeque<(EventId, Option<EventId>)>,
    history_hints: Vec<(EventId, EventId)>,
    prior_dispatch: Option<Box<PriorDispatch>>,
    dense_page: Option<DensePage>,
    sparse: Option<SparseDispatch>,
    pending_ranks: VecDeque<i64>,
    dispatched: Option<DispatchedRanks>,
    history_after: i64,
    history_complete: bool,
    controls: Option<controls::ControlQueue>,
    control_scope: Option<controls::ControlScope>,
    wrote: bool,
    final_probe: bool,
    remote: Option<RemoteBinding>,
    remote_floor: Option<(i64, i64)>,
    repair_generation: Option<u64>,
    // Capture before work: later checkpoint saves cannot absorb a dependency arrival.
    repair_source: Option<(i64, i64)>,
}
// A dense retry starts at the first unacknowledged rank and can fill
// the new page past the original cut. The tail only estimates admission.
struct DensePage {
    end: DispatchedRanks,
    following: usize,
    budgeted: bool,
}

impl State {
    fn receive_and_controls_done(&self) -> bool {
        self.remote_done
            && self.retry.as_ref().is_some_and(VecDeque::is_empty)
            && self
                .controls
                .as_ref()
                .is_some_and(controls::ControlQueue::is_empty)
    }

    // Only the same warm, finished mailbox may suppress a background
    // replay. A paused selection or repair always gets its normal turn.
    fn replay_directory(&self) -> Option<(&HistorySyncStamp, HistoryDirectory)> {
        let completed = self.receipt.completed.as_ref()?;
        let directory = completed.directory?;
        // A write still needs a final remote probe. Keep the exact path
        // whenever another delta can reset the binding in this exchange.
        if self.wrote
            || !self.receive_and_controls_done()
            || !completed.accepts(self.remote.as_ref()?, self.remote_floor?)
            || self.receipt.repair.is_some()
            || self.receipt.session_only
            || !self.receipt.pending.is_empty()
            || self.priority_target.is_some()
            || self.prior_dispatch.is_some()
            || self.legacy_prefix.is_some()
        {
            return None;
        }
        Some((&completed.local, directory))
    }

    fn keep_settled_replay(&self, directory: HistoryDirectory) -> bool {
        let mut entry = self.lease.0.lock().expect("upload entry");
        if entry.active_leases != 1
            || entry.displaced_prefix.is_some()
            || self.saved.as_ref() != Some(&self.receipt)
            || entry.receipt.as_ref() != Some(&self.receipt)
        {
            return false;
        }
        let Some(proof) = self.receipt.completed.as_ref() else {
            return false;
        };
        if entry.complete {
            // Even a finished view retains acknowledged ranks for a future append.
            if entry.stamp.as_ref() != Some(&proof.local) {
                return false;
            }
        } else if entry.view.is_some()
            || entry.has_history_cursor()
            || entry.pending_dispatch.is_some()
        {
            // Eviction may leave the warm receipt alone. Never skip interrupted work.
            return false;
        }
        // Advance only the hot copy, scoped to this relay, recipient and mailbox.
        // Keep the saved and in-flight receipts equal so this costs no SQL write.
        let Some(hot) = entry.receipt.as_mut().and_then(|r| r.completed.as_mut()) else {
            return false;
        };
        hot.directory = Some(directory);
        true
    }

    // Predict only the next page of this stream's contiguous, acknowledged
    // cut. A sparse selection, target or new stream needs the actual scan.
    fn next_control_batch(&self) -> Option<HistoryBatch> {
        let prefix = self.dispatched?;
        if self.history_after != prefix.last
            || self.sparse.is_some()
            || self.priority_target.is_some()
        {
            return None;
        }
        let prior_rows = u64::try_from(prefix.last).ok()? + 1;
        let entry = self.lease.0.lock().expect("upload entry");
        let count = entry.view.as_ref()?.dense_history_count(prefix.job)?;
        let remaining = count.checked_sub(prior_rows)?;
        let size = WRAPPER_PAGE_IDS as u64;
        match remaining {
            0 => None,
            n if n <= size => Some(HistoryBatch::Selected(n as usize)),
            n => Some(HistoryBatch::DensePage {
                prior_rows,
                following: (n - size).min((ControlHistoryBudget::LIMIT - WRAPPER_PAGE_IDS) as u64)
                    as usize,
            }),
        }
    }

    // Only the final receive cursor of this completed pass can close a
    // watch gap. A pending retry may still need the original notification.
    fn covered_delta(&self) -> Option<&MailboxCursor> {
        let receipt = &self.receipt;
        let cursor = receipt.cursor.as_ref()?;
        (matches!(self.retained_origin, RetainedOrigin::Delta)
            && self.remote_done
            && self.page.is_none()
            && self.incoming.is_empty()
            && cursor.window.is_none()
            && self.remote_floor == Some((cursor.after, cursor.revision))
            && self.remote.as_ref() == Some(&RemoteBinding::from(cursor))
            && receipt.pending.is_empty()
            && receipt.repair.is_none()
            && !receipt.session_only
            && matches!(receipt.session_rechecks, SessionRechecks::None)
            && self.saved.as_ref() == Some(receipt))
        .then_some(cursor)
    }

    fn retry_selection_size(&self) -> usize {
        let remaining = self.history_ids.len();
        if remaining == 0 {
            return 0;
        }
        let following = self.dense_page.as_ref().map_or(0, |page| page.following);
        (remaining + following).min(WRAPPER_PAGE_IDS)
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
struct RemoteBinding {
    store_uuid: [u8; 16],
    conversation: ConversationId,
    epoch: i64,
    first_seen: Option<u64>,
}
impl RemoteBinding {
    fn accepts(&self, previous: (i64, i64), remote: &Self, current: (i64, i64)) -> bool {
        self == remote && previous.0 <= current.0 && previous.1 <= current.1
    }

    // Report the first differing component without exporting its value.
    // This classification never decides whether a cursor may resume.
    fn file_clear_reason(
        &self,
        previous: (i64, i64),
        remote: &Self,
        current: (i64, i64),
        reset: bool,
    ) -> crate::storage::work_summary::Activity {
        use crate::storage::work_summary::Activity;
        if self.store_uuid != remote.store_uuid {
            Activity::FileClearStore
        } else if self.epoch != remote.epoch {
            Activity::FileClearEpoch
        } else if self.first_seen != remote.first_seen {
            Activity::FileClearFirstSeen
        } else if current.0 < previous.0 {
            Activity::FileClearUpper
        } else if current.1 < previous.1 {
            Activity::FileClearRevision
        } else if reset {
            Activity::FileClearReset
        } else {
            Activity::FileClearCursor
        }
    }
}

impl From<&MailboxCursor> for RemoteBinding {
    fn from(cursor: &MailboxCursor) -> Self {
        Self {
            store_uuid: cursor.store_uuid,
            conversation: cursor.conversation,
            epoch: cursor.epoch,
            first_seen: cursor.first_seen,
        }
    }
}
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
struct CompletedUpload {
    local: HistorySyncStamp,
    // Issued with the final exact observation. Never recover this from
    // a signed checkpoint, even if loaded by the same process.
    #[serde(skip)]
    directory: Option<HistoryDirectory>,
    remote: RemoteBinding,
    upper: i64,
    revision: i64,
    targets: Vec<(EventId, EventId)>,
}
// Dispatch is a fact about immutable order ranks. It carries no authorization,
// target pairs, receive cursor or evidence that the current history is complete.
#[derive(Serialize, Deserialize)]
struct PriorDispatch {
    remote: RemoteBinding,
    upper: i64,
    revision: i64,
    dense: Option<DispatchedRanks>,
    sparse: Option<SparseDispatch>,
}

impl CompletedUpload {
    // A private DM dispatch can stop at a prefix. Only an actual receipt
    // for the requested row can settle another dispatch under this stamp.
    fn covers_manifest(&self, manifest: Option<EventId>) -> bool {
        manifest.is_none_or(|id| self.targets.iter().any(|&(inner, _)| inner == id))
    }

    fn accepts(&self, remote: &RemoteBinding, floor: (i64, i64)) -> bool {
        self.remote
            .accepts((self.upper, self.revision), remote, floor)
    }

    fn remember_target(&mut self, inner: EventId, outer: EventId) {
        if let Some(index) = self.targets.iter().position(|(id, _)| *id == inner) {
            if self.targets[index].1 == outer {
                return;
            }
            self.targets.remove(index);
        }
        if self.targets.len() >= MAX_RESULTS {
            self.targets.remove(0);
        }
        self.targets.push((inner, outer));
    }
}
/// Every logical rank from zero through last was actually dispatched. The
/// repository replaces the job identity whenever that ordered prefix changes.
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
struct DispatchedRanks {
    job: [u8; 16],
    last: i64,
}

impl DispatchedRanks {
    fn extends_page(
        previous: Option<Self>,
        job: [u8; 16],
        start: i64,
        end: i64,
        selected: usize,
    ) -> Option<Self> {
        let expected = previous
            .filter(|prefix| prefix.job == job)
            .map_or(-1, |prefix| prefix.last);
        (start == expected
            && selected != 0
            && end.checked_sub(start) == i64::try_from(selected).ok())
        .then_some(Self { job, last: end })
    }
}

/// Exact acknowledged logical ranks beyond a selection gap. Re-evaluate the
/// current selection on every changed stamp. Never infer anything about a gap.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
struct SparseDispatch {
    job: [u8; 16],
    runs: Vec<(i64, i64)>,
}

impl SparseDispatch {
    const LIMIT: usize = 64;

    fn valid(&self) -> bool {
        !self.runs.is_empty()
            && self.runs.len() <= Self::LIMIT
            && self
                .runs
                .iter()
                .all(|&(first, last)| first >= 0 && first <= last)
            && self.runs.windows(2).all(|pair| pair[0].1 < pair[1].0)
    }

    fn contains(&self, rank: i64) -> bool {
        let i = self.runs.partition_point(|&(_, last)| last < rank);
        self.runs.get(i).is_some_and(|&(first, _)| first <= rank)
    }

    fn acknowledge(&mut self, rank: i64) {
        let i = self.runs.partition_point(|&(_, last)| last < rank);
        if self.runs.get(i).is_some_and(|&(first, _)| first <= rank) {
            return;
        }
        let left = i > 0 && self.runs[i - 1].1.checked_add(1) == Some(rank);
        let right = self
            .runs
            .get(i)
            .is_some_and(|&(first, _)| rank.checked_add(1) == Some(first));
        match (left, right) {
            (true, true) => self.runs[i - 1].1 = self.runs.remove(i).1,
            (true, false) => self.runs[i - 1].1 = rank,
            (false, true) => self.runs[i].0 = rank,
            (false, false) if self.runs.len() < Self::LIMIT => self.runs.insert(i, (rank, rank)),
            // Overflow may repeat work but cannot widen a run.
            _ => {}
        }
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Receipt {
    #[serde(skip)]
    sparse: Option<SparseDispatch>,
    #[serde(skip)]
    dispatched: Option<DispatchedRanks>,
    cursor: Option<MailboxCursor>,
    pending: Vec<EventId>,
    epoch: i64,
    source_floor: i64,
    runtime: [u8; 16],
    session_only: bool,
    // None with session_only set is the conservative legacy state.
    // Never rebuild a partial list after overflow or an untracked repair.
    #[serde(skip)]
    session_rechecks: SessionRechecks,
    completed: Option<CompletedUpload>,
    repair: Option<Repair>,
}
#[derive(Clone, Default, PartialEq, Eq)]
enum SessionRechecks {
    #[default]
    None,
    Exact(Vec<EventId>),
    // Not a classification. The next validated delta must recheck these first.
    RestartPending(Vec<EventId>),
}

// A cursor is only a starting position for a fresh delta. It must go through
// the same local revision, conversation and runtime checks as a resident hit.
struct ReceiveCursor {
    cursor: MailboxCursor,
    epoch: i64,
    source_floor: i64,
    runtime: [u8; 16],
    generation: u64,
}

impl ReceiveCursor {
    fn settled(entry: &UploadEntry, generation: u64) -> Option<Self> {
        let receipt = entry.receipt.as_ref()?;
        let cursor = receipt.cursor.as_ref()?;
        if entry.progress_generation != generation
            || entry.repair_lease.is_some()
            || cursor.window.is_some()
            || !receipt.has_only_cursor_fields()
        {
            return None;
        }
        Some(Self {
            cursor: cursor.clone(),
            epoch: receipt.epoch,
            source_floor: receipt.source_floor,
            runtime: receipt.runtime,
            generation,
        })
    }

    fn into_receipt(self) -> Receipt {
        Receipt::from_cursor(
            Some(self.cursor),
            self.epoch,
            self.source_floor,
            self.runtime,
        )
    }
}

impl Receipt {
    fn from_cursor(
        cursor: Option<MailboxCursor>,
        epoch: i64,
        source_floor: i64,
        runtime: [u8; 16],
    ) -> Self {
        Self {
            cursor,
            pending: Vec::new(),
            epoch,
            source_floor,
            runtime,
            session_only: false,
            session_rechecks: SessionRechecks::None,
            completed: None,
            sparse: None,
            dispatched: None,
            repair: None,
        }
    }

    fn has_only_cursor_fields(&self) -> bool {
        self.pending.is_empty()
            && self.repair.is_none()
            && !self.session_only
            && matches!(self.session_rechecks, SessionRechecks::None)
            && self.completed.is_none()
            && self.dispatched.is_none()
            && self.sparse.is_none()
    }

    fn note_session_only(&mut self, id: EventId) {
        if !self.session_only {
            self.session_rechecks = SessionRechecks::Exact(vec![id]);
        } else if let SessionRechecks::Exact(ids) = &mut self.session_rechecks
            && !ids.contains(&id)
        {
            if ids.len() == MAX_SESSION_RECHECKS {
                self.session_rechecks = SessionRechecks::None;
            } else {
                ids.push(id);
            }
        }
        self.session_only = true;
    }

    fn queue_receive_page(&mut self, incoming: &mut VecDeque<EventId>, fresh: &[EventId]) {
        // Recheck only after the relay accepts the prior cursor. The page
        // cursor authorizes GET for its prefix. A mid-page repair save must
        // restart from the beginning if these rechecks were interrupted.
        if let SessionRechecks::RestartPending(ids) = &mut self.session_rechecks {
            incoming.extend(std::mem::take(ids));
            self.session_rechecks = SessionRechecks::None;
            self.cursor = None;
        }
        incoming.extend(fresh.iter().copied());
    }

    fn reset_receive_cursor(&mut self) {
        self.cursor = None;
        self.session_only = false;
        self.session_rechecks = SessionRechecks::None;
        self.pending.clear();
        self.repair = None;
    }
}
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Repair {
    captured: MailboxCursor,
    witness: [u8; 32],
    active: bool,
    scan: MailboxCursor,
    page: Option<RepairPage>,
    rewind: bool,
    focus: Option<(EventId, EventId)>,
    conversation: ConversationId,
    local_epoch: i64,
    global_epoch: Option<i64>,
    owner: EventId,
    spent: [u8; 32],
    scan_complete: bool,
}
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
struct RepairPage {
    cursor: MailboxCursor,
    ids: Vec<EventId>,
    next: usize,
    complete: bool,
}
fn pending_repair_witness(pending: &[EventId]) -> ([u8; 32], Vec<EventId>) {
    use sha2::{Digest, Sha256};
    let mut sorted = pending.to_vec();
    sorted.sort();
    let mut hash = Sha256::new();
    hash.update(b"MeshTalkMailboxRepairV1\0");
    for id in &sorted {
        hash.update(id.as_bytes());
    }
    (hash.finalize().into(), sorted)
}
impl Repair {
    fn spent_for(&self, pending: &[EventId], child: EventId) -> bool {
        pending
            .binary_search(&child)
            .is_ok_and(|position| self.spent[position / 8] & (1_u8 << (position % 8)) != 0)
    }
    fn mark_spent(&mut self, pending: &[EventId], child: EventId) {
        if let Ok(position) = pending.binary_search(&child) {
            self.spent[position / 8] |= 1_u8 << (position % 8);
        }
    }
}
#[derive(Serialize, Deserialize)]
struct Sealed {
    body: Vec<u8>,
    signature: Vec<u8>,
}
fn state(p: &OpaqueMailboxProgress) -> &State {
    match &p.incremental {
        Mode::Active(s) => s,
        _ => unreachable!("negotiated mailbox"),
    }
}
fn state_mut(p: &mut OpaqueMailboxProgress) -> &mut State {
    match &mut p.incremental {
        Mode::Active(s) => s,
        _ => unreachable!("negotiated mailbox"),
    }
}
fn cache_key(p: &OpaqueMailboxProgress) -> Result<Vec<u8>, session::SessionError> {
    let mut key = bincode::serialize(&(
        p.relay.clone(),
        p.recipient.clone(),
        p.mailbox.id(),
        p.conversation,
    ))
    .map_err(|e| session::SessionError::Serialization(e.to_string()))?;
    if p.private_manifest_target().is_some() {
        // One bounded owner per DM. Older binaries must never interpret its
        // prefix as completion of the entire file-dispatch history.
        key.extend_from_slice(b"\0file-prefix-v1");
    } else if p.intent == MailboxIntent::FileDispatch {
        key.extend_from_slice(b"\0file-dispatch-v1");
    }
    if p.intent != MailboxIntent::Duplex {
        // Local hint namespace only: leave every old duplex cursor, pending
        // repair and runtime binding untouched. The wire mailbox is unchanged.
        key.extend_from_slice(HISTORY_PUBLICATION_KEY_SUFFIX);
    }
    Ok(key)
}
impl Node {
    #[cfg(test)]
    pub(super) fn displace_history_uploads_for_test(&self) {
        let now = std::time::Instant::now() + UNFINISHED_IDLE;
        let generation = self.privacy.generation.load(Ordering::Acquire);
        let mut held = Vec::new();
        for slot in 0..MAX_VIEWS {
            let (lease, retired) = self
                .opaque_upload_cache
                .lock()
                .unwrap()
                .acquire(&[slot as u8], UploadScope::History, generation, now)
                .unwrap();
            held.push(lease);
            self.retire_mailbox_upload_entry(retired);
        }
        // Remove the four empty placeholders. The next two relays must
        // coexist in hot slots, otherwise evicting the second relay could
        // accidentally give the first one its original SQL plan back.
        drop(held);
        let mut cache = self.opaque_upload_cache.lock().unwrap();
        for slot in 0..MAX_VIEWS {
            let empty = cache.entries.remove([slot as u8].as_slice()).unwrap();
            assert!(empty.lock().unwrap().view.is_none());
        }
    }

    /// Removed entry ownership arrives only after the global admission guard is
    /// released. Keep optional plan retirement outside both cache/entry locks.
    fn retire_mailbox_upload_entry(&self, retired: Option<UploadEntryOwner>) {
        let Some(retired) = retired else {
            return;
        };
        let Ok(retired) = Arc::try_unwrap(retired) else {
            return;
        };
        let mut retired = retired.into_inner().expect("upload entry");
        let resume = retired.resumable_selection();
        if let Some(upload) = retired.view.take() {
            self.retain_mailbox_selection(upload, resume);
        }
    }

    fn retain_mailbox_selection(&self, upload: Arc<HistoryUpload>, resume: Option<[u8; 16]>) {
        // Parking a selection changes its SQL ownership. Only the final
        // reader may do that, including when two entries retire concurrently.
        let Some(upload) = Arc::into_inner(upload) else {
            return;
        };
        let recipient = upload.recipient().clone();
        let owner = self.sync_store(&recipient);
        if let Err(error) = owner
            .lock()
            .expect("projection")
            .retain_history_upload_for(upload, resume)
        {
            log::debug!("retired history preparation not reusable: {error}");
        }
    }

    fn incremental_receive_allowed(&self, p: &OpaqueMailboxProgress) -> bool {
        p.intent == MailboxIntent::Duplex && self.relay_receive_allowed(&p.relay)
    }

    #[cfg(test)]
    pub(in crate::node) fn mailbox_receive_cursor_for_test(
        &self,
        key: &[u8],
        mailbox: ConversationId,
    ) -> Option<i64> {
        self.load_mailbox_receipt(key, mailbox)
            .unwrap()
            .cursor
            .map(|cursor| cursor.after)
    }

    #[cfg(test)]
    pub(super) fn write_legacy_session_receipt_for_test(
        &self,
        key: &[u8],
        mailbox: ConversationId,
    ) {
        let receipt = self.load_mailbox_receipt(key, mailbox).unwrap();
        assert!(receipt.session_only);
        // The deployed untagged layout has no record of which IDs were volatile.
        let bytes = self
            .seal_mailbox_hint(key, bincode::serialize(&receipt).unwrap())
            .unwrap();
        assert!(
            self.opaque_receive_cache
                .lock()
                .unwrap()
                .put_checkpoint(key, &bytes)
                .unwrap()
        );
    }

    #[cfg(test)]
    pub(in crate::node) fn seed_duplex_receipt_pending_for_test(
        &self,
        relay: &PublicIdentity,
        recipient: &PublicIdentity,
        conversation: ConversationId,
        pending: EventId,
    ) -> (Vec<u8>, Vec<u8>) {
        let mailbox = RelayMailbox::new(&self.identity, recipient, relay).unwrap();
        let progress = OpaqueMailboxProgress::new(relay, recipient, Some(conversation), mailbox);
        let key = cache_key(&progress).unwrap();
        let mut receipt = self
            .load_mailbox_receipt(&key, progress.mailbox.id())
            .unwrap();
        receipt.pending = vec![pending];
        let sealed = self
            .seal_mailbox_hint(&key, bincode::serialize(&receipt).unwrap())
            .unwrap();
        assert!(
            self.opaque_receive_cache
                .lock()
                .unwrap()
                .put_checkpoint(&key, &sealed)
                .unwrap()
        );
        assert!(
            self.load_mailbox_receipt(&key, progress.mailbox.id())
                .unwrap()
                == receipt
        );
        (key, sealed)
    }

    fn known_upload_wrapper(&self, mailbox: ConversationId, inner: EventId) -> Option<EventId> {
        let warm = self
            .opaque_upload_cache
            .lock()
            .expect("upload cache")
            .history_wrappers
            .pairs
            .get(&(mailbox, inner))
            .map(|pair| pair.outer);
        if warm.is_some() {
            return warm;
        }
        // Release the upload owner before the optional signed storage lookup.
        let outer = self.cached_wrapper_id(mailbox, inner)?;
        self.remember_authenticated_wrapper(mailbox, inner, outer, &[]);
        Some(outer)
    }

    /// The priority row may lie beyond this page. An in-page absence is
    /// already a completed lookup, valid only for this dispatch.
    fn priority_upload_wrapper(
        &self,
        mailbox: ConversationId,
        target: EventId,
        page: &VecDeque<(EventId, Option<EventId>)>,
    ) -> Option<EventId> {
        match page.iter().find(|(id, _)| *id == target) {
            Some((_, known)) => *known,
            None => self.known_upload_wrapper(mailbox, target),
        }
    }

    /// Snapshot each optional lookup once per selected page, including misses.
    /// Only authenticated hits enter the shared cache. A miss takes the normal
    /// selected-body path and never suppresses later pages or other operations.
    fn history_wrapper_page(
        &self,
        mailbox: ConversationId,
        ids: &[EventId],
    ) -> VecDeque<(EventId, Option<EventId>)> {
        self.warm_history_wrappers(mailbox, ids);
        let mut unknown = Vec::new();
        let page: VecDeque<_> = {
            let cache = self.opaque_upload_cache.lock().expect("upload cache");
            ids.iter()
                .map(|&inner| {
                    let outer = cache
                        .history_wrappers
                        .pairs
                        .get(&(mailbox, inner))
                        .map(|pair| {
                            if pair.shape == WrapperShape::Unknown {
                                unknown.push(inner);
                            }
                            pair.outer
                        });
                    (inner, outer)
                })
                .collect()
        };
        // Keep the single-item and failed lookup paths lazy. Do not hold
        // the upload cache across log access or change a displaced mapping.
        if unknown.len() >= 2 {
            #[cfg(test)]
            SHAPE_PAGES.with(|count| count.set(count.get() + 1));
            let headers = self
                .log
                .lock()
                .expect("log lock")
                .repository()
                .and_then(|repo| repo.headers_by_id(&unknown));
            if let Ok(headers) = headers {
                let mut cache = self.opaque_upload_cache.lock().expect("upload cache");
                for header in headers {
                    if header.encoded_bytes <= MAX_INNER_BYTES
                        && let Some(pair) =
                            cache.history_wrappers.pairs.get_mut(&(mailbox, header.id))
                        && pair.shape == WrapperShape::Unknown
                        && page.contains(&(header.id, Some(pair.outer)))
                    {
                        pair.shape = WrapperShape::Single;
                    }
                }
            }
        }
        page
    }

    fn warm_history_wrappers(&self, mailbox: ConversationId, ids: &[EventId]) {
        let missing: Vec<_> = {
            let cache = self.opaque_upload_cache.lock().expect("upload cache");
            cache.history_wrappers.missing(mailbox, ids)
        };
        if missing.is_empty() {
            return;
        }
        let keys: Vec<_> = missing
            .iter()
            .map(|inner| checkpoints::hint_key(mailbox, *inner))
            .collect();
        let Ok(values) = self
            .opaque_receive_cache
            .lock()
            .expect("opaque cache")
            .get_wrapper_hint_page(&keys)
        else {
            return;
        };
        for ((inner, key), bytes) in missing.into_iter().zip(keys).zip(values) {
            if let Some(outer) = bytes
                .as_deref()
                .and_then(|bytes| self.open_mailbox_hint(&key, bytes))
                .and_then(|body| <[u8; 32]>::try_from(body).ok())
            {
                self.remember_authenticated_wrapper(mailbox, inner, EventId::new(outer), ids);
            }
        }
    }

    fn remember_upload_wrapper(&self, mailbox: ConversationId, inner: EventId, outer: EventId) {
        self.opaque_upload_cache
            .lock()
            .expect("upload cache")
            .history_wrappers
            .remember(mailbox, inner, outer);
    }

    fn remember_authenticated_wrapper(
        &self,
        mailbox: ConversationId,
        inner: EventId,
        outer: EventId,
        page: &[EventId],
    ) {
        self.opaque_upload_cache
            .lock()
            .expect("upload cache")
            .history_wrappers
            .remember_for_page(mailbox, inner, outer, page)
            .hint_recorded = true;
    }

    fn remember_single_upload(&self, mailbox: ConversationId, inner: EventId, outer: EventId) {
        {
            let mut cache = self.opaque_upload_cache.lock().expect("upload cache");
            let pair = cache.history_wrappers.remember(mailbox, inner, outer);
            pair.shape = WrapperShape::Single;
            if pair.hint_recorded {
                return;
            }
        }
        // Never hold the upload owner across signing or the optional write.
        // Failed writes must remain eligible for repair on the next upload.
        if self.remember_wrapper_id(mailbox, inner, outer) {
            let mut cache = self.opaque_upload_cache.lock().expect("upload cache");
            if let Some(pair) = cache.history_wrappers.pairs.get_mut(&(mailbox, inner))
                && pair.outer == outer
            {
                pair.hint_recorded = true;
            }
        }
    }

    fn remember_wrapper_shape(
        &self,
        mailbox: ConversationId,
        inner: EventId,
        outer: EventId,
        shape: WrapperShape,
    ) {
        let mut cache = self.opaque_upload_cache.lock().expect("upload cache");
        cache.history_wrappers.remember(mailbox, inner, outer).shape = shape;
    }

    fn record_mailbox_result(
        &self,
        p: &mut OpaqueMailboxProgress,
        inner: EventId,
        outer: EventId,
        rank: Option<i64>,
    ) {
        if p.uploaded.len() >= MAX_RESULTS {
            p.uploaded.remove(0);
        }
        p.uploaded.push((inner, outer));
        {
            let mut entry = state(p).lease.0.lock().expect("upload entry");
            let changed = entry.last != Some((inner, outer));
            entry.last = Some((inner, outer));
            let active = state(p);
            if (p.intent == MailboxIntent::HistoryPublication
                || p.private_manifest_target().is_some())
                && let (Some(remote), Some(floor)) = (active.remote.as_ref(), active.remote_floor)
                && (active.dense_page.is_some() || rank.is_some())
            {
                // The first delta qualified any existing pending ranks against
                // this relay. New acknowledgements require its latest floors.
                let pending = entry
                    .pending_dispatch
                    .get_or_insert_with(|| PendingDispatch {
                        prioritized: None,
                        remote: remote.clone(),
                        floor,
                        dense: active.dispatched,
                        sparse: None,
                    });
                pending.floor = floor;
                if p.control_history.is_some()
                    && let Some((target, _)) = active.early_upload
                {
                    // Attach the hint only after ordinary progress. An early
                    // send alone cannot create or advance a continuation.
                    pending.prioritized = Some(target);
                }
                if let Some(page) = &active.dense_page {
                    // The acknowledged front is still queued. Never count the rest
                    // of this page, even if the channel closes on the next request.
                    let remaining = active.history_ids.len() - 1;
                    pending.dense = Some(DispatchedRanks {
                        job: page.end.job,
                        last: page.end.last - remaining as i64,
                    });
                } else if let (Some(rank), Some(sparse)) = (rank, &active.sparse) {
                    // Seed once from the qualified runs including this rank.
                    // Mirror subsequent acknowledgements without copying the runs.
                    if let Some(runs) = pending.sparse.as_mut() {
                        runs.acknowledge(rank);
                    } else {
                        pending.sparse = Some(sparse.clone());
                    }
                }
            }
            // Only validated preparation may advance the authority generation;
            // an acknowledgement cannot relabel an old view after revocation.
            let generation = entry.progress_generation;
            entry.note_progress(changed, generation, std::time::Instant::now());
        }
        self.remember_upload_wrapper(p.mailbox.id(), inner, outer);
        state_mut(p).history_hints.push((outer, inner));
    }

    fn remember_history_page(&self, p: &mut OpaqueMailboxProgress) {
        let hints = &mut state_mut(p).history_hints;
        if hints.is_empty() {
            return;
        }
        let hints = std::mem::take(hints);
        #[cfg(test)]
        HISTORY_HINT_BATCHES.with(|batches| batches.set(batches.get() + 1));
        self.opaque_receive_cache
            .lock()
            .expect("opaque cache")
            .remember(p.mailbox.id(), &hints);
    }
    pub(super) fn qualified_unchanged_publication(
        &self,
        p: &OpaqueMailboxProgress,
    ) -> Result<Option<(HistorySyncStamp, QuietControlProof)>, session::SessionError> {
        let Mode::Active(state) = &p.incremental else {
            return Ok(None);
        };
        if p.intent != MailboxIntent::HistoryPublication
            || !state.history_skipped
            || state.wrote
            || !state.controls_initially_empty
            || !state.history_done
            || !state.history_ids.is_empty()
            || !state.remote_done
            || !state.retry.as_ref().is_some_and(VecDeque::is_empty)
            || !state
                .controls
                .as_ref()
                .is_some_and(controls::ControlQueue::is_empty)
            || !p.uploaded.is_empty()
            || !self.upload_permitted(p, &|| true)
        {
            return Ok(None);
        }
        let Some(before) = state.control_scope.as_ref() else {
            return Ok(None);
        };
        let Some(after) = self.consent_control_scope(p)? else {
            return Ok(None);
        };
        if !before.permits_reuse(&after) {
            return Ok(None);
        }
        let Some(completed) = state.receipt.completed.as_ref() else {
            return Ok(None);
        };
        let Some(conv) = p.conversation else {
            return Ok(None);
        };
        let local = completed.local.clone();
        let current = self
            .sync_store(&p.recipient)
            .lock()
            .expect("projection")
            .history_sync_stamp(&conv)?;
        Ok(
            (current == Some(local.clone()) && self.upload_permitted(p, &|| true))
                .then_some((local, QuietControlProof(after))),
        )
    }
    fn upload_permitted<F: Fn() -> bool + Sync>(
        &self,
        p: &OpaqueMailboxProgress,
        current: &F,
    ) -> bool {
        current() && self.relay_send_allowed(&p.relay)
    }
    // A duplex round can finish its receive work with uploads disabled.
    // A private file turn cannot skip a required stage. Even a transient
    // refusal must reach the transfer owner before another read can succeed.
    fn optional_upload_permitted<F: Fn() -> bool + Sync>(
        &self,
        p: &OpaqueMailboxProgress,
        current: &F,
    ) -> Result<bool, session::SessionError> {
        let allowed = self.upload_permitted(p, current);
        if !allowed && p.private_file_dispatch() {
            return Err(session::SessionError::UnexpectedMessage);
        }
        Ok(allowed)
    }

    fn validate_mailbox_history(&self, p: &OpaqueMailboxProgress) -> Result<(), LogError> {
        self.observe_mailbox_work(reason::HISTORY_AUTHORITY_CHECK, None);
        let owner = self.sync_store(&p.recipient);
        let store = owner.lock().expect("projection");
        let entry = state(p).lease.0.lock().expect("upload entry");
        let view = entry.view.as_ref().ok_or(LogError::StaleCursor)?;
        store.validate_history_upload(view)
    }
    fn prepare_single_upload<F: Fn() -> bool + Sync>(
        &self,
        p: &OpaqueMailboxProgress,
        event: Event,
        current: &F,
        history: bool,
    ) -> Result<WrappedUpload, session::SessionError> {
        // Private history was admitted before selecting the body. Wrapping
        // it is synchronous and local. Controls can cross a HAVE wait with
        // an already prepared body and still need their own admission.
        let admitted = history && p.private_file_dispatch();
        if !admitted && !self.upload_permitted(p, current) {
            return Err(session::SessionError::UnexpectedMessage);
        }
        let wrapper = p
            .mailbox
            .wrap(&event)
            .map_err(|e| session::SessionError::Serialization(e.to_string()))?;
        Ok(WrappedUpload {
            inner: event.id,
            wrapper,
            history,
        })
    }

    async fn upload_wrapped_event<IO: AsyncRead + AsyncWrite + Unpin, F: Fn() -> bool + Sync>(
        &self,
        channel: &mut crate::transport::SecureChannel<IO>,
        p: &mut OpaqueMailboxProgress,
        upload: WrappedUpload,
        current: &F,
    ) -> Result<EventId, session::SessionError> {
        let WrappedUpload {
            inner: id,
            wrapper,
            history,
        } = upload;
        if !self.upload_permitted(p, current) {
            return Err(session::SessionError::UnexpectedMessage);
        }
        let outer = wrapper.id;
        if !mailbox::upload(channel, wrapper).await? {
            return Err(session::SessionError::NoProgress);
        }
        if history {
            self.history_upload_acknowledged(p, outer);
            self.validate_mailbox_history(p)?;
        }
        if !self.upload_permitted(p, current) {
            return Err(session::SessionError::UnexpectedMessage);
        }
        state_mut(p).wrote = true;
        if history {
            self.remember_single_upload(p.mailbox.id(), id, outer);
        } else {
            self.remember_wrapper_id(p.mailbox.id(), id, outer);
        }
        Ok(outer)
    }
    fn quiet_pending_retry(
        &self,
        p: &OpaqueMailboxProgress,
        id: EventId,
    ) -> Result<bool, LogError> {
        let Some(repair) = state(p)
            .receipt
            .repair
            .as_ref()
            .filter(|repair| !repair.active)
        else {
            return Ok(false);
        };
        let Some(cursor) = state(p).receipt.cursor.as_ref() else {
            return Ok(false);
        };
        let (witness, pending) = pending_repair_witness(&state(p).receipt.pending);
        let captured = repair
            .captured
            .window
            .unwrap_or((repair.captured.after, repair.captured.revision));
        let current = cursor.window.unwrap_or((cursor.after, cursor.revision));
        if p.required_parent.is_some()
            || witness != repair.witness
            || !repair.spent_for(&pending, id)
            || RemoteBinding::from(&repair.captured) != RemoteBinding::from(cursor)
            || captured.0 > current.0
            || captured.1 != current.1
            || !self.mailbox_repair_scope_valid(repair)?
        {
            return Ok(false);
        }
        let local = self.mailbox_local_binding()?;
        Ok(self
            .opaque_upload_cache
            .lock()
            .expect("upload cache")
            .settled_repairs
            .contains(
                &state(p).key,
                self.privacy.generation.load(Ordering::Acquire),
                local,
                repair,
                std::time::Instant::now(),
            ))
    }
    /// Direct signed attachment readers report only authenticated retained chunks.
    pub(in crate::node) fn remember_direct_attachment_chunks(
        &self,
        chunks: impl IntoIterator<Item = (Author, EventId)>,
    ) {
        self.opaque_body_requests
            .direct
            .lock()
            .expect("direct attachment hints")
            .remember(chunks);
    }

    async fn retained_direct_attachment(&self, p: &OpaqueMailboxProgress, outer: EventId) -> bool {
        let mailbox = p.mailbox.id();
        let author = Author::from_ed25519(p.recipient.ed25519_pub);
        if let Some((_claim, mut projection, ids)) =
            self.opaque_body_requests.claim_projection(mailbox, author)
        {
            for id in ids {
                if !self.incremental_receive_allowed(p) {
                    return false;
                }
                // Read at most one ordinary chunk at a time and release storage
                // before sealing. Legacy segmented records use the normal GET.
                let event = self
                    .log
                    .lock()
                    .expect("log lock")
                    .repository()
                    .and_then(|repo| {
                        repo.get_bounded(&id, 3 * MAX_INNER_BYTES + std::mem::size_of::<Event>())
                    })
                    .ok()
                    .flatten();
                let wrapper = event
                    .filter(|event| event.author == author && event.kind == EventKind::Message)
                    .and_then(|event| p.mailbox.wrap(&event).ok())
                    .map(|wrapper| wrapper.id);
                projection.wrappers.insert(id, wrapper);
                tokio::task::yield_now().await;
            }
            self.opaque_body_requests
                .direct
                .lock()
                .expect("direct attachment hints")
                .install_projection(projection);
        }
        let id = self
            .opaque_body_requests
            .direct
            .lock()
            .expect("direct attachment hints")
            .matching_inner(mailbox, outer);
        if let Some(inner) = id {
            let retained = self
                .log
                .lock()
                .expect("log lock")
                .has(&inner)
                .unwrap_or(false);
            if retained && self.incremental_receive_allowed(p) {
                self.opaque_receive_cache
                    .lock()
                    .expect("opaque cache")
                    .remember(mailbox, &[(outer, inner)]);
                return true;
            }
        }
        false
    }

    fn advance_retained_mailbox_prefix(
        &self,
        p: &mut OpaqueMailboxProgress,
    ) -> Result<Option<BodyRequest<'_>>, session::SessionError> {
        if state(p).incoming.len() < 2 || !self.incremental_receive_allowed(p) {
            return Ok(None);
        }
        let receipt = &state(p).receipt;
        let repair_owner = receipt
            .repair
            .as_ref()
            .filter(|repair| repair.active)
            .map(|repair| repair.owner);
        let count = state(p)
            .incoming
            .iter()
            .take(RETAINED_PREFIX_LIMIT)
            .take_while(|id| {
                !receipt.pending.contains(id)
                    && repair_owner.as_ref() != Some(id)
                    && !p.deferred_events.contains(id)
            })
            .count();
        if count < 2 {
            return Ok(None);
        }
        let (retained, claim) = {
            let mailbox = p.mailbox.id();
            let active = state_mut(p);
            let ids = &active.incoming.make_contiguous()[..count];
            let cache = self.opaque_receive_cache.lock().expect("opaque cache");
            let log = self.log.lock().expect("log lock");
            let Ok(retained) = cache.retained_seen_prefix(
                mailbox,
                ids,
                &log,
                &mut active.retained_scope_hint,
                None,
            ) else {
                return Ok(None);
            };
            // Claim only the first proven miss, before releasing the hint and
            // log owners. A competing relay cannot finish and publish a hit
            // between that check and our claim. Busy or unexamined entries
            // still take the ordinary claim and fresh read below.
            let claim = ids
                .get(retained)
                .and_then(|id| self.opaque_body_requests.try_claim((mailbox, *id)).ok());
            (retained, claim)
        };
        if retained == 0 {
            return Ok(claim);
        }
        if !self.incremental_receive_allowed(p) {
            return Err(
                LogError::AdmissionRejected("mailbox receive permission revoked".into()).into(),
            );
        }
        state_mut(p).incoming.drain(..retained);
        self.observe_mailbox_work(reason::RETAINED_PREFIX_BATCH, None);
        self.observe_retained_hits(state(p).retained_origin, retained as u64);
        Ok(claim)
    }

    async fn resolve_segment<IO: AsyncRead + AsyncWrite + Unpin>(
        &self,
        channel: &mut crate::transport::SecureChannel<IO>,
        p: &mut OpaqueMailboxProgress,
        cursor: &MailboxCursor,
        head: &Event,
    ) -> Result<bool, session::SessionError> {
        if p.assembled.iter().any(|(id, _)| *id == head.id) {
            return Ok(true);
        }
        let Some(tail_id) = p.mailbox.segment_tail_id(head) else {
            return Ok(true);
        };
        if !self.incremental_receive_allowed(p) {
            return Err(session::SessionError::UnexpectedMessage);
        }
        // A piece can be missing, or federation can deliver the head first.
        // An exact GET outside this cursor's prefix ends the session. Leave
        // the head pending until the ordinary drain observes a current prefix.
        let tail_on_page = state(p)
            .page
            .as_ref()
            .is_some_and(|page| page.cursor == *cursor && page.ids.contains(&tail_id));
        let observed;
        let prefix = if tail_on_page {
            cursor
        } else {
            if !session::request_durable_have(channel, p.mailbox.id(), tail_id).await? {
                return Ok(false);
            }
            observed = mailbox::delta(channel, p.mailbox.id(), Some(cursor)).await?;
            if observed.reset
                || (!observed.ids.contains(&tail_id)
                    && (!observed.complete || cursor.window.is_some()))
            {
                return Ok(false);
            }
            &observed.cursor
        };
        if !self.incremental_receive_allowed(p) {
            return Err(session::SessionError::UnexpectedMessage);
        }
        let tails = mailbox::get(channel, p.mailbox.id(), prefix, &[tail_id]).await?;
        if !self.incremental_receive_allowed(p) {
            return Err(session::SessionError::UnexpectedMessage);
        }
        let Some(tail) = tails.first() else {
            return Ok(false);
        };
        let Ok(event) = p.mailbox.assemble_event(head, tail) else {
            // Let normal envelope admission classify the invalid record.
            return Ok(true);
        };
        if p.assembled.len() == 2 {
            p.assembled.pop_back();
        }
        p.assembled.push_back((head.id, event));
        Ok(true)
    }

    async fn incremental_receive_one<IO: AsyncRead + AsyncWrite + Unpin>(
        &self,
        channel: &mut crate::transport::SecureChannel<IO>,
        p: &mut OpaqueMailboxProgress,
        id: EventId,
        entry: ReceiveEntry<'_>,
        observe: RoundObservation<'_>,
    ) -> Result<(), session::SessionError> {
        let retry = matches!(entry, ReceiveEntry::Retry);
        let phase = if retry {
            DrainPhase::Retry
        } else {
            DrainPhase::Entry
        };
        let deadline = observe.start_preparation(phase);
        #[cfg(test)]
        RECEIVE_ENTRY_CALLS.with(|calls| calls.set(calls.get() + 1));
        if !self.incremental_receive_allowed(p) {
            return Err(
                LogError::AdmissionRejected("mailbox receive permission revoked".into()).into(),
            );
        }
        // Keep the durable pending ID, but do not fetch its body merely to
        // rediscover that the exact unchanged dependency repair was exhausted.
        p.assembled.clear();
        if retry && self.quiet_pending_retry(p, id)? {
            return Ok(());
        }
        let rejection_scope = if retry
            && p.intent == MailboxIntent::Duplex
            && p.required_parent.is_none()
            && state(p).receipt.repair.is_none()
            && state(p).key.len() <= 256
            && let Some(cursor) = state(p).receipt.cursor.clone()
        {
            Some(RejectedRetry {
                key: state(p).key.clone(),
                id,
                cursor,
                local: self.mailbox_local_binding()?,
                privacy: self.privacy.generation.load(Ordering::Acquire),
                bridge: self.bridge_generation.load(Ordering::Acquire),
            })
        } else {
            None
        };
        let key = (p.mailbox.id(), id);
        let (claim, probed_miss) = match entry {
            ReceiveEntry::Incoming(Some(request)) if request.key == key => (Ok(request), true),
            _ => (self.opaque_body_requests.try_claim(key), false),
        };
        let rejection = if let Some(scope) = rejection_scope {
            let next = self
                .opaque_upload_cache
                .lock()
                .expect("upload cache")
                .next_rejection_delay(&scope, matches!(claim, Err(BodyBusy::Duplicate)));
            let delay = match next {
                Ok(delay) => delay,
                Err(reason) => {
                    crate::storage::work_summary::activity(reason);
                    return Ok(());
                }
            };
            Some((scope, delay))
        } else {
            None
        };
        // A competing relay keeps its existing checkpoint when this request
        // is deferred. Only validated receipt state may advance the cursor.
        let _body_request = claim.map_err(|_| session::SessionError::ResourceUnavailable)?;
        let retained = !probed_miss && {
            let cache = self.opaque_receive_cache.lock().expect("opaque cache");
            let log = self.log.lock().expect("log lock");
            #[cfg(test)]
            let before = crate::storage::database::observations::READ_GUARDS.get();
            let found = cache
                .retained_seen_selected(p.mailbox.id(), &[id], &log)
                .unwrap_or_default()
                .contains(&id);
            #[cfg(test)]
            SCALAR_RETAINED_READS.with(|reads| {
                reads.set(
                    reads.get() + crate::storage::database::observations::READ_GUARDS.get()
                        - before,
                );
            });
            found
        };
        let retained = retained
            || (p.required_parent.is_none() && self.retained_direct_attachment(p, id).await);
        if retained {
            self.observe_retained_hits(
                if retry {
                    RetainedOrigin::Retry
                } else {
                    state(p).retained_origin
                },
                1,
            );
        }
        let semantic = !retained
            && p.required_parent.is_none()
            && self.semantic_transport_seen(p.mailbox.id(), id, &p.recipient)?;
        if semantic {
            self.observe_mailbox_work(reason::SEMANTIC_HIT, None);
        }
        if !retained && !semantic {
            // An explicit retry must fetch the body even if the session saw it.
            // Keep durable and semantic checks above, and skip the redundant
            // session hint and event-log reads in this case.
            let session_seen = !retry && {
                let cache = self.opaque_receive_cache.lock().expect("opaque cache");
                let log = self.log.lock().expect("log lock");
                cache
                    .session_seen_selected(p.mailbox.id(), &[id], &log)
                    .unwrap_or_default()
                    .contains(&id)
            };
            if session_seen {
                self.observe_mailbox_work(reason::SESSION_HIT, None);
                state_mut(p).receipt.note_session_only(id);
            } else {
                let cursor = state(p)
                    .page
                    .as_ref()
                    .map(|page| page.cursor.clone())
                    .or_else(|| state(p).receipt.cursor.clone())
                    .ok_or(session::SessionError::UnexpectedMessage)?;
                let source = match &rejection {
                    Some((scope, _)) => scope.local,
                    None => self.mailbox_local_binding()?,
                };
                #[cfg(test)]
                expire_preparation_for_test(phase).await;
                observe.check_preparation(deadline)?;
                state_mut(p).repair_source = Some(source);
                self.observe_mailbox_work(
                    if retry {
                        reason::GET_RETRY
                    } else {
                        reason::GET
                    },
                    None,
                );
                let events = mailbox::get(channel, p.mailbox.id(), &cursor, &[id]).await?;
                // A policy change can arrive while the authenticated GET is in
                // flight. Keep this ID queued without admitting its response.
                if !self.incremental_receive_allowed(p) {
                    return Err(LogError::AdmissionRejected(
                        "mailbox receive permission revoked".into(),
                    )
                    .into());
                }
                let child = events.first().cloned();
                if let Some(head) = &child
                    && !self.resolve_segment(channel, p, &cursor, head).await?
                {
                    p.defer_event(id)?;
                } else {
                    p.rejected_wrapper = None;
                    self.accept_opaque_wrappers(p, events)?;
                    if p.rejected_wrapper.take() == Some(id)
                        && let Some((scope, delay)) = rejection
                        && scope.local == self.mailbox_local_binding()?
                        && scope.privacy == self.privacy.generation.load(Ordering::Acquire)
                        && scope.bridge == self.bridge_generation.load(Ordering::Acquire)
                    {
                        self.opaque_upload_cache
                            .lock()
                            .expect("upload cache")
                            .remember_rejection(scope, delay);
                        if delay > INITIAL_REJECTION_DELAY {
                            use crate::storage::work_summary::{Activity, activity};
                            activity(Activity::RejectionRepeated);
                        }
                    }
                }
                if let Some((outer, missing)) = p.missing_parents.take()
                    && outer == id
                    && let Some(child) = child
                {
                    self.recover_mailbox_parents(channel, p, child, cursor, missing)
                        .await?;
                }
                if let Some(outcome) = p.processed_events.get(&id) {
                    if *outcome == super::ProcessedWrapper::SessionOnly {
                        state_mut(p).receipt.note_session_only(id);
                    }
                    p.deferred_events.remove(&id);
                } else if !p.deferred_events.contains(&id) {
                    return Err(session::SessionError::NoProgress);
                }
            }
        }
        if !self.incremental_receive_allowed(p) {
            return Err(
                LogError::AdmissionRejected("mailbox receive permission revoked".into()).into(),
            );
        }
        // Another receive path may have completed an earlier deferral
        // between the first GET and this operation's pending retry.
        if retained || semantic {
            p.deferred_events.remove(&id);
        }
        let failed = p.deferred_events.contains(&id);
        let pending = &mut state_mut(p).receipt.pending;
        if failed {
            if !pending.contains(&id) {
                if pending.len() >= MAX_PENDING {
                    return Err(session::SessionError::ResourceUnavailable);
                }
                pending.push(id);
            }
        } else {
            pending.retain(|outer| *outer != id);
        }
        if !failed
            && state(p)
                .receipt
                .repair
                .as_ref()
                .is_some_and(|repair| repair.active && repair.owner == id)
        {
            self.finish_mailbox_repair(p)?;
        }
        p.processed_events.clear();
        p.assembled.clear();
        Ok(())
    }
    fn validate_mailbox_repair(&self, p: &OpaqueMailboxProgress) -> Result<(), LogError> {
        if let Some(generation) = state(p).repair_generation {
            if self.privacy.generation.load(Ordering::Acquire) != generation {
                return Err(LogError::StaleCursor);
            }
            let entry = state(p).lease.0.lock().expect("upload entry");
            if entry.repair_generation != generation || entry.repair_lease.is_none() {
                return Err(LogError::StaleCursor);
            }
        }
        if state(p).repair_generation.is_some()
            && let Some(repair) = state(p).receipt.repair.as_ref()
            && !self.mailbox_repair_scope_valid(repair)?
        {
            return Err(LogError::StaleCursor);
        }
        Ok(())
    }
    fn mailbox_repair_scope_valid(&self, repair: &Repair) -> Result<bool, LogError> {
        let log = self.log.lock().expect("log lock");
        let repository = log.repository()?;
        Ok(if let Some(epoch) = repair.global_epoch {
            repository.destructive_policy_revision()? == epoch
        } else {
            repository.conversation_destructive_epoch(&repair.conversation)? == repair.local_epoch
        })
    }
    fn hold_mailbox_repair_lease(&self, p: &mut OpaqueMailboxProgress) -> Result<(), LogError> {
        let generation = self.privacy.generation.load(Ordering::Acquire);
        let needed = {
            let entry = state(p).lease.0.lock().expect("upload entry");
            entry.repair_lease.is_none() || entry.repair_generation != generation
        };
        if needed {
            let lease = self.acquire_profile_compaction_lease()?;
            let old = {
                let mut entry = state(p).lease.0.lock().expect("upload entry");
                entry.repair_generation = generation;
                entry.repair_progress = tokio::time::Instant::now().into_std();
                entry.repair_lease.replace(lease)
            };
            drop(old);
            self.storage.database().maintenance_waker().notify();
        }
        state_mut(p).repair_generation = Some(generation);
        self.validate_mailbox_repair(p)
    }
    fn finish_mailbox_repair(
        &self,
        p: &mut OpaqueMailboxProgress,
    ) -> Result<(), session::SessionError> {
        let (witness, pending) = pending_repair_witness(&state(p).receipt.pending);
        if let Some(repair) = state_mut(p).receipt.repair.as_mut() {
            if repair.witness != witness {
                repair.witness = witness;
                repair.spent.fill(0);
            }
            repair.mark_spent(&pending, repair.owner);
            repair.active = false;
            repair.page = None;
        }
        self.save_mailbox_receipt(p)?;
        // A completed finite attempt retains only bounded scheduling evidence,
        // independently of the heavyweight owner and its compaction lease.
        // Tag with the attempt's captured generation, never a newer policy.
        #[cfg(test)]
        self.trace_account_client(&p.recipient, || "mailbox_repair_before_quiet".into());
        let current = self.mailbox_local_binding()?;
        if let (Some(generation), Some(repair), Some(local)) = (
            state(p).repair_generation,
            state(p).receipt.repair.as_ref(),
            state(p).repair_source,
        ) && local == current
        {
            let mut cache = self.opaque_upload_cache.lock().expect("upload cache");
            // Cache -> entry matches admission/retirement order. Contention
            // declines this optional record instead of blocking either owner.
            match state(p).lease.0.try_lock() {
                Ok(entry)
                    if entry.repair_generation == generation
                        && entry.repair_lease.is_some()
                        && entry.receipt.as_ref() == Some(&state(p).receipt) =>
                {
                    cache.settled_repairs.remember(
                        &state(p).key,
                        generation,
                        local,
                        repair,
                        std::time::Instant::now(),
                    );
                }
                Ok(_) | Err(std::sync::TryLockError::WouldBlock) => {}
                Err(std::sync::TryLockError::Poisoned(_)) => panic!("upload entry"),
            }
        }
        let lease = {
            let mut entry = state(p).lease.0.lock().expect("upload entry");
            entry.repair_hints.clear();
            entry.repair_declarations.clear();
            entry.repair_lease.take()
        };
        drop(lease);
        state_mut(p).repair_generation = None;
        Ok(())
    }
    /// A captured repair scan can pass already retained, unrelated wrappers.
    /// The first unknown entry or dependency still needs individual admission.
    fn retained_repair_prefix(
        &self,
        p: &mut OpaqueMailboxProgress,
        ids: &[EventId],
        required: &HashSet<EventId>,
    ) -> usize {
        let receipt = &state(p).receipt;
        let repair = receipt.repair.as_ref().expect("repair marker");
        let count = ids
            .iter()
            .take(RETAINED_PREFIX_LIMIT)
            .take_while(|id| {
                **id != repair.owner
                    && repair.focus.is_none_or(|(_, outer)| outer != **id)
                    && !receipt.pending.contains(id)
                    && !p.deferred_events.contains(id)
            })
            .count();
        if count < 2 {
            return 0;
        }
        let mailbox = p.mailbox.id();
        let cache = self.opaque_receive_cache.lock().expect("opaque cache");
        let log = self.log.lock().expect("log lock");
        cache
            .retained_seen_prefix(
                mailbox,
                &ids[..count],
                &log,
                &mut state_mut(p).retained_scope_hint,
                Some(required),
            )
            .unwrap_or(0)
    }

    fn retry_recovery_child(
        &self,
        p: &mut OpaqueMailboxProgress,
        child: &Event,
        required: &mut HashSet<EventId>,
    ) -> Result<bool, session::SessionError> {
        self.validate_mailbox_repair(p)?;
        self.accept_opaque_wrappers(p, vec![child.clone()])?;
        self.validate_mailbox_repair(p)?;
        if p.processed_events.contains_key(&child.id) {
            p.deferred_events.remove(&child.id);
            return Ok(true);
        }
        if let Some((outer, missing)) = p.missing_parents.take()
            && outer == child.id
        {
            required.extend(missing);
        }
        Ok(false)
    }
    fn admit_recovery_wrapper(
        &self,
        p: &mut OpaqueMailboxProgress,
        wrapper: Event,
        required: &mut HashSet<EventId>,
        child: EventId,
    ) -> Result<(), session::SessionError> {
        self.validate_mailbox_repair(p)?;
        let event = match p.open_history(&wrapper) {
            Ok(event) => event,
            Err(_) => {
                // An unrelated opaque wrapper has the same transport-only
                // classification as normal receive. It proves neither durable
                // admission nor custody, and cannot survive a runtime change.
                self.accept_opaque_wrappers(p, vec![wrapper])?;
                // Repair can visit wrappers outside the committed prefix.
                state_mut(p).receipt.session_only = true;
                state_mut(p).receipt.session_rechecks = SessionRechecks::None;
                return Ok(());
            }
        };
        let id = event.id;
        let outer = wrapper.id;
        let parent = required.contains(&id);
        let was_present = parent && self.log.lock().expect("log lock").has(&id)?;
        let owns_recipe = state(p)
            .receipt
            .repair
            .as_ref()
            .is_some_and(|repair| repair.active && repair.owner == child);
        if parent && event.verify_signed_event() {
            self.remember_wrapper_id(p.mailbox.id(), id, outer);
            let mut entry = state(p).lease.0.lock().expect("upload entry");
            entry.remember_repair_hint(id, outer)?;
        }
        p.required_parent = parent.then_some(id);
        let result = self.accept_opaque_wrappers(p, vec![wrapper]);
        p.required_parent = None;
        result?;
        if let Some((failed, missing)) = p.missing_parents.take()
            && failed == outer
            && parent
        {
            if required.len().saturating_add(missing.len()) > session::MAX_HAVE_IDS_TOTAL {
                return Err(session::SessionError::ResourceUnavailable);
            }
            required.extend(missing);
            let fresh = owns_recipe && {
                let mut entry = state(p).lease.0.lock().expect("upload entry");
                entry.remember_repair_declaration(id)?
            };
            if fresh && let Some(repair) = state_mut(p).receipt.repair.as_mut() {
                // One rewind is earned by an exact newly authenticated unresolved
                // declaration, never by oscillating MissingParents subsets.
                repair.rewind = true;
                repair.focus = Some((id, outer));
            }
        }
        if parent && self.log.lock().expect("log lock").has(&id)? {
            let mut entry = state(p).lease.0.lock().expect("upload entry");
            entry.repair_hints.remove(&id);
            entry.repair_declarations.remove(&id);
            if !was_present {
                entry.repair_progress = tokio::time::Instant::now().into_std();
            }
        }
        #[cfg(test)]
        if parent && self.log.lock().expect("log lock").has(&id)? {
            self.trace_account_client(&p.recipient, || "mailbox_parent_recovered".into());
        }
        Ok(())
    }

    async fn recover_known_mailbox_parents<IO: AsyncRead + AsyncWrite + Unpin>(
        &self,
        channel: &mut crate::transport::SecureChannel<IO>,
        p: &mut OpaqueMailboxProgress,
        child: &Event,
        cursor: &MailboxCursor,
        required: &mut HashSet<EventId>,
        allow_cached: bool,
    ) -> Result<bool, session::SessionError> {
        let mut attempted = HashSet::new();
        loop {
            self.validate_mailbox_repair(p)?;
            if required.len() > session::MAX_HAVE_IDS_TOTAL {
                return Err(session::SessionError::ResourceUnavailable);
            }
            let before = required.len();
            let mut installed = false;
            let candidates: Vec<_> = required.iter().copied().collect();
            for inner in candidates {
                if attempted.contains(&inner) {
                    continue;
                }
                if self.log.lock().expect("log lock").has(&inner)? {
                    required.remove(&inner);
                    continue;
                }
                let hot = state(p)
                    .lease
                    .0
                    .lock()
                    .expect("upload entry")
                    .repair_hints
                    .get(&inner)
                    .copied();
                let outer = p.wrapper_ids.get(&inner).copied().or(hot).or_else(|| {
                    allow_cached
                        .then(|| self.cached_wrapper_id(p.mailbox.id(), inner))
                        .flatten()
                });
                let Some(outer) = outer else {
                    attempted.insert(inner);
                    continue;
                };
                attempted.insert(inner);
                if !self.incremental_receive_allowed(p) {
                    return Err(LogError::AdmissionRejected(
                        "mailbox receive permission revoked".into(),
                    )
                    .into());
                }
                if !session::request_durable_have(channel, p.mailbox.id(), outer).await? {
                    continue;
                }
                self.validate_mailbox_repair(p)?;
                let wrappers = mailbox::get(channel, p.mailbox.id(), cursor, &[outer]).await?;
                if !self.incremental_receive_allowed(p) {
                    return Err(LogError::AdmissionRejected(
                        "mailbox receive permission revoked".into(),
                    )
                    .into());
                }
                for wrapper in wrappers {
                    if !self.resolve_segment(channel, p, cursor, &wrapper).await? {
                        continue;
                    }
                    let _step = self.acquire_profile_compaction_lease()?;
                    self.validate_mailbox_repair(p)?;
                    let event = p
                        .open_history(&wrapper)
                        .map_err(|error| session::SessionError::Serialization(error.to_string()))?;
                    if event.id != inner {
                        return Err(session::SessionError::UnexpectedMessage);
                    }
                    self.admit_recovery_wrapper(p, wrapper, required, child.id)?;
                }
                if self.log.lock().expect("log lock").has(&inner)? {
                    required.remove(&inner);
                    installed = true;
                    if self.retry_recovery_child(p, child, required)? {
                        return Ok(true);
                    }
                }
                tokio::task::yield_now().await;
            }
            if self.retry_recovery_child(p, child, required)? {
                return Ok(true);
            }
            if installed {
                attempted.clear();
            }
            // Every additional pass requires an installed parent or a newly
            // authenticated dependency. Rejections never create a retry loop.
            if !installed && required.len() == before {
                return Ok(false);
            }
        }
    }

    async fn recover_mailbox_parents<IO: AsyncRead + AsyncWrite + Unpin>(
        &self,
        channel: &mut crate::transport::SecureChannel<IO>,
        p: &mut OpaqueMailboxProgress,
        child: Event,
        cursor: MailboxCursor,
        missing: Vec<EventId>,
    ) -> Result<(), session::SessionError> {
        // One active child owns its captured page; a bitmap qualifies finite
        // failed attempts independently for every sorted durable pending ID.
        let conversation = p
            .open_history(&child)
            .map_err(|error| session::SessionError::Serialization(error.to_string()))?
            .conversation_id;
        let changed = state(p)
            .receipt
            .repair
            .as_ref()
            .map(|repair| self.mailbox_repair_scope_valid(repair))
            .transpose()?
            .is_some_and(|valid| !valid);
        let generation_changed = state(p)
            .lease
            .0
            .lock()
            .expect("upload entry")
            .repair_generation
            != self.privacy.generation.load(Ordering::Acquire);
        if changed {
            state_mut(p).receipt.repair = None;
            state(p)
                .lease
                .0
                .lock()
                .expect("upload entry")
                .repair_declarations
                .clear();
        }
        if generation_changed && let Some(repair) = state_mut(p).receipt.repair.as_mut() {
            repair.spent.fill(0);
        }
        self.hold_mailbox_repair_lease(p)?;
        let mut required: HashSet<_> = missing.into_iter().collect();
        if !state(p).receipt.pending.contains(&child.id) {
            if state(p).receipt.pending.len() >= MAX_PENDING {
                return Err(session::SessionError::ResourceUnavailable);
            }
            state_mut(p).receipt.pending.push(child.id);
        }
        let (witness, pending) = pending_repair_witness(&state(p).receipt.pending);
        let floor = cursor.window.unwrap_or((cursor.after, cursor.revision));
        let global_epoch = if pending.len() > 1 {
            Some(
                self.log
                    .lock()
                    .expect("log lock")
                    .repository()?
                    .destructive_policy_revision()?,
            )
        } else {
            None
        };
        let remote_changed = state(p).receipt.repair.as_ref().is_some_and(|repair| {
            RemoteBinding::from(&repair.captured) != RemoteBinding::from(&cursor)
        });
        if remote_changed {
            state_mut(p).receipt.repair = None;
        }
        if let Some(repair) = state_mut(p).receipt.repair.as_mut() {
            if repair.witness != witness {
                repair.witness = witness;
                repair.spent.fill(0);
            }
            if repair.active && pending.binary_search(&repair.owner).is_err() {
                repair.active = false;
                repair.page = None;
                repair.focus = None;
            }
            if !repair.active
                && repair
                    .captured
                    .window
                    .unwrap_or((repair.captured.after, repair.captured.revision))
                    != floor
            {
                repair.spent.fill(0);
            }
            repair.global_epoch = global_epoch;
        }
        let spent = state(p)
            .receipt
            .repair
            .as_ref()
            .is_some_and(|repair| repair.spent_for(&pending, child.id));
        let active = state(p)
            .receipt
            .repair
            .as_ref()
            .is_some_and(|repair| repair.active);
        if !active && !spent {
            let previous_spent = state(p)
                .receipt
                .repair
                .as_ref()
                .map_or([0; 32], |repair| repair.spent);
            let mut scan = cursor.clone();
            scan.after = 0;
            scan.window = Some(floor);
            let epoch = self
                .log
                .lock()
                .expect("log lock")
                .repository()?
                .conversation_destructive_epoch(&conversation)?;
            state_mut(p).receipt.repair = Some(Repair {
                captured: cursor.clone(),
                witness,
                active: true,
                scan,
                page: None,
                rewind: false,
                focus: None,
                conversation,
                local_epoch: epoch,
                global_epoch,
                owner: child.id,
                spent: previous_spent,
                scan_complete: false,
            });
            state(p)
                .lease
                .0
                .lock()
                .expect("upload entry")
                .repair_declarations
                .clear();
            self.save_mailbox_receipt(p)?;
        }
        let owns_scan = state(p)
            .receipt
            .repair
            .as_ref()
            .is_some_and(|repair| repair.active && repair.owner == child.id);
        if owns_scan
            && let Some((inner, outer)) = state(p)
                .receipt
                .repair
                .as_ref()
                .and_then(|repair| repair.focus)
        {
            required.insert(inner);
            p.wrapper_ids.insert(inner, outer);
        }
        // Probe only this authenticated child's dependencies. A nonowner never
        // advances, finishes, or spends another child's captured scan.
        if self
            .recover_known_mailbox_parents(channel, p, &child, &cursor, &mut required, true)
            .await?
        {
            if owns_scan || !active {
                self.finish_mailbox_repair(p)?;
            }
            return Ok(());
        }
        if !owns_scan {
            if !active {
                self.finish_mailbox_repair(p)?;
            }
            return Ok(());
        }
        loop {
            self.validate_mailbox_repair(p)?;
            if state(p)
                .receipt
                .repair
                .as_ref()
                .expect("repair marker")
                .scan_complete
            {
                if state(p)
                    .receipt
                    .repair
                    .as_ref()
                    .expect("repair marker")
                    .rewind
                {
                    let repair = state_mut(p).receipt.repair.as_mut().expect("repair marker");
                    repair.rewind = false;
                    repair.scan_complete = false;
                    repair.scan = repair.captured.clone();
                    let upper = repair
                        .scan
                        .window
                        .unwrap_or((repair.scan.after, repair.scan.revision));
                    repair.scan.after = 0;
                    repair.scan.window = Some(upper);
                    repair.page = None;
                    self.save_mailbox_receipt(p)?;
                    state(p)
                        .lease
                        .0
                        .lock()
                        .expect("upload entry")
                        .repair_progress = std::time::Instant::now();
                    #[cfg(test)]
                    self.trace_account_client(&p.recipient, || "mailbox_repair_rewind".into());
                    continue;
                }
                self.finish_mailbox_repair(p)?;
                return Ok(());
            }
            if !self.incremental_receive_allowed(p) {
                let lease = state(p)
                    .lease
                    .0
                    .lock()
                    .expect("upload entry")
                    .repair_lease
                    .take();
                drop(lease);
                return Err(LogError::AdmissionRejected(
                    "mailbox receive permission revoked".into(),
                )
                .into());
            }
            if state(p)
                .receipt
                .repair
                .as_ref()
                .expect("repair marker")
                .page
                .is_none()
            {
                let scan = state(p)
                    .receipt
                    .repair
                    .as_ref()
                    .expect("repair marker")
                    .scan
                    .clone();
                let page = mailbox::delta(channel, p.mailbox.id(), Some(&scan)).await?;
                if !self.incremental_receive_allowed(p) {
                    return Err(LogError::AdmissionRejected(
                        "mailbox receive permission revoked".into(),
                    )
                    .into());
                }
                self.validate_mailbox_repair(p)?;
                if page.reset {
                    return Err(LogError::StaleCursor.into());
                }
                state_mut(p)
                    .receipt
                    .repair
                    .as_mut()
                    .expect("repair marker")
                    .page = Some(RepairPage {
                    cursor: page.cursor,
                    ids: page.ids,
                    next: 0,
                    complete: page.complete,
                });
                self.save_mailbox_receipt(p)?;
            }
            let page = state(p)
                .receipt
                .repair
                .as_ref()
                .expect("repair marker")
                .page
                .as_ref()
                .expect("repair page")
                .clone();
            if let Some(outer) = page.ids.get(page.next).copied() {
                let retained = self.retained_repair_prefix(p, &page.ids[page.next..], &required);
                let wrappers = if retained == 0 {
                    #[cfg(test)]
                    self.trace_account_client(&p.recipient, || {
                        "mailbox_repair_body_admitted".into()
                    });
                    mailbox::get(channel, p.mailbox.id(), &page.cursor, &[outer]).await?
                } else {
                    Vec::new()
                };
                if !self.incremental_receive_allowed(p) {
                    return Err(LogError::AdmissionRejected(
                        "mailbox receive permission revoked".into(),
                    )
                    .into());
                }
                for wrapper in wrappers {
                    if self
                        .resolve_segment(channel, p, &page.cursor, &wrapper)
                        .await?
                    {
                        let _step = self.acquire_profile_compaction_lease()?;
                        self.validate_mailbox_repair(p)?;
                        self.admit_recovery_wrapper(p, wrapper, &mut required, child.id)?;
                    }
                }
                // Recheck the child even after a retained run. Another route
                // may have supplied its parent while this scan was pending.
                if self.retry_recovery_child(p, &child, &mut required)? {
                    self.finish_mailbox_repair(p)?;
                    return Ok(());
                }
                p.processed_events.retain(|id, _| *id == child.id);
                let next = page.next + retained.max(1);
                state_mut(p)
                    .receipt
                    .repair
                    .as_mut()
                    .expect("repair marker")
                    .page
                    .as_mut()
                    .expect("repair page")
                    .next = next;
                // There is no suspension between checking a retained prefix
                // and saving its offset. A fetched body still advances alone.
                self.save_mailbox_receipt(p)?;
                state(p)
                    .lease
                    .0
                    .lock()
                    .expect("upload entry")
                    .repair_progress = std::time::Instant::now();
                #[cfg(test)]
                self.trace_account_client(&p.recipient, || {
                    format!("mailbox_repair_frontier {} {}", page.cursor.after, next)
                });
                tokio::task::yield_now().await;
                continue;
            }
            {
                let repair = state_mut(p).receipt.repair.as_mut().expect("repair marker");
                repair.scan = page.cursor.clone();
                repair.page = None;
                repair.scan_complete = page.complete;
            }
            self.save_mailbox_receipt(p)?;
            if !page.complete {
                continue;
            }
            if self
                .recover_known_mailbox_parents(
                    channel,
                    p,
                    &child,
                    &page.cursor,
                    &mut required,
                    true,
                )
                .await?
            {
                self.finish_mailbox_repair(p)?;
                return Ok(());
            }
            // Finalization is now durable. A timeout in the targeted phase
            // resumes this phase rather than replaying the last page forever.
        }
    }
    pub(super) async fn advance_incremental_mailbox<IO, F>(
        &self,
        channel: &mut crate::transport::SecureChannel<IO>,
        p: &mut OpaqueMailboxProgress,
        current: &F,
        observe: RoundObservation<'_>,
    ) -> Result<Option<bool>, session::SessionError>
    where
        IO: AsyncRead + AsyncWrite + Unpin,
        F: Fn() -> bool + Sync,
    {
        if matches!(p.incremental, Mode::Legacy) {
            return Ok(None);
        }
        if let Some(budget) = observe.drain_budget() {
            budget.begin_turn();
        }
        // Cold metadata turns may perform no socket I/O. Give other runtime
        // work a turn between bounded steps rather than monopolizing a worker.
        tokio::task::yield_now().await;
        if matches!(p.incremental, Mode::Unknown) {
            observe.phase(DrainPhase::Negotiate);
            let supported = mailbox::negotiate(channel, p.mailbox.id()).await?;
            if let RoundObservation::Drain(budget, _) = observe {
                budget.probe_answered.store(true, Ordering::Relaxed);
            }
            if !supported {
                p.incremental = Mode::Legacy;
                return Ok(None);
            }
            // Negotiation has finished. Admission, plan retirement and the
            // checkpoint read are synchronous and share the original deadline.
            let deadline = observe.start_preparation(DrainPhase::Lease);
            let key = cache_key(p)?;
            let generation = self.privacy.generation.load(Ordering::Acquire);
            let scope = if p.conversation.is_none() {
                UploadScope::ReceiveOnly
            } else {
                UploadScope::History
            };
            let admission = {
                self.opaque_upload_cache
                    .lock()
                    .expect("upload cache")
                    .acquire(&key, scope, generation, std::time::Instant::now())
            };
            // Keep observation outside the cache lock. Only drains and
            // sibling history contribute to the drain phase counters.
            let (lease, retired) = admission.map_err(|busy| {
                if observe.drain_budget().is_some() {
                    crate::storage::work_summary::activity(busy.activity(scope));
                }
                session::SessionError::ResourceUnavailable
            })?;
            self.retire_mailbox_upload_entry(retired);
            #[cfg(test)]
            expire_preparation_for_test(DrainPhase::Lease).await;
            observe.check_preparation(deadline).inspect_err(|_| {
                use crate::storage::work_summary::{Activity, activity};
                activity(Activity::LeaseDeadline);
            })?;
            observe.phase(DrainPhase::Receipt);
            let (hot, repair_reset_epoch) = {
                let mut entry = lease.0.lock().expect("upload entry");
                entry.history_publication = p.intent == MailboxIntent::HistoryPublication;
                (entry.receipt.clone(), entry.repair_reset_epoch)
            };
            let checkpoints::LoadedReceipt {
                legacy_prefix,
                receipt,
                prior_dispatch,
                retained_origin,
                warm,
            } = self.load_mailbox_receipt_with_runtime(
                &key,
                p.mailbox.id(),
                p.intent,
                hot.clone(),
            )?;
            #[cfg(test)]
            self.trace_account_client(&p.recipient, || "mailbox_receipt_before_warm".into());
            let old_lease = {
                let mut entry = lease.0.lock().expect("upload entry");
                // Maintenance may rewind a busy owner while durable validation
                // runs. Never restore the receipt captured before that change.
                if entry.receipt != hot || entry.repair_reset_epoch != repair_reset_epoch {
                    return Err(LogError::StaleCursor.into());
                }
                let old_lease = if hot.as_ref().is_some_and(|old| {
                    old.epoch != receipt.epoch
                        || old.source_floor > receipt.source_floor
                        || old.runtime != receipt.runtime
                }) {
                    entry.repair_hints.clear();
                    entry.repair_declarations.clear();
                    entry.repair_lease.take()
                } else {
                    None
                };
                // Warm only this still-current bounded owner, preserving the
                // cold repair normalization without changing durable progress.
                // A failed optional read says nothing about the saved cursor.
                // Cancellation before the first page must leave it retryable.
                entry.receipt = warm.then(|| receipt.clone());
                old_lease
            };
            drop(old_lease);
            #[cfg(test)]
            expire_preparation_for_test(DrainPhase::Receipt).await;
            observe.check_preparation(deadline)?;
            let saved = Some(receipt.clone());
            p.incremental = Mode::Active(Box::new(State {
                key,
                lease,
                receipt,
                saved,
                page: None,
                incoming: VecDeque::new(),
                retained_scope_hint: None,
                retained_origin,
                legacy_prefix,
                remote_done: false,
                retry: None,
                priority_target: None,
                early_upload: None,
                history_checked: false,
                history_done: false,
                history_skipped: false,
                controls_initially_empty: false,
                history_ids: VecDeque::new(),
                history_hints: Vec::new(),
                prior_dispatch,
                dense_page: None,
                sparse: None,
                pending_ranks: VecDeque::new(),
                dispatched: None,
                history_after: -1,
                history_complete: false,
                controls: None,
                control_scope: None,
                wrote: false,
                final_probe: false,
                remote: None,
                remote_floor: None,
                repair_generation: None,
                repair_source: None,
            }));
            return Ok(Some(false));
        }
        // Control discovery runs once, possibly after the receive page was
        // consumed. Preserve its reset for this step without retaining IDs.
        let mut reset_controls = false;
        if !state(p).remote_done && state(p).page.is_none() {
            observe.phase(DrainPhase::Delta);
            // A send-only probe observes the current finite upper, never an old
            // receive window; it does not advance the incoming receive cursor.
            let receiving = self.incremental_receive_allowed(p);
            let prior = if receiving {
                state(p).receipt.cursor.as_ref()
            } else {
                None
            };
            let page = mailbox::delta(channel, p.mailbox.id(), prior).await?;
            #[cfg(test)]
            expire_preparation_for_test(DrainPhase::Delta).await;
            // A send-only probe has not validated the receive cursor.
            if receiving != self.incremental_receive_allowed(p) {
                return Err(LogError::StaleCursor.into());
            }
            reset_controls = page.reset;
            let remote = RemoteBinding::from(&page.cursor);
            let floor = page
                .cursor
                .window
                .unwrap_or((page.cursor.after, page.cursor.revision));
            let own_creation = state(p).wrote
                && state(p).remote.as_ref().is_some_and(|old| {
                    old.first_seen.is_none()
                        && old.store_uuid == remote.store_uuid
                        && old.epoch == remote.epoch
                });
            let stale_completion = state(p)
                .receipt
                .completed
                .as_ref()
                .is_some_and(|completed| !completed.accepts(&remote, floor));
            let reset = !own_creation
                && (page.reset || state(p).remote.as_ref().is_some_and(|old| *old != remote));
            let mut invalidate = stale_completion || reset;
            if invalidate && p.history_replay == HistoryReplay::Background {
                p.history_replay = HistoryReplay::Exact;
            }
            let mut keep_prefix = false;
            if p.intent == MailboxIntent::FileDispatch {
                let mut entry = state(p).lease.0.lock().expect("upload entry");
                let manifest = p.private_manifest_target();
                let previous = entry.file_dispatch_remote.replace(FileDispatchRemote {
                    binding: remote.clone(),
                    floor,
                    manifest,
                });
                let retarget = previous
                    .as_ref()
                    .is_some_and(|prior| prior.manifest != manifest);
                let changed = previous.as_ref().is_some_and(|prior| {
                    (prior.binding != remote && !own_creation)
                        || floor.0 < prior.floor.0
                        || floor.1 < prior.floor.1
                });
                invalidate |= changed;
                // Until a replacement finishes, the saved receipt can still name
                // the old store. Independently qualify an interrupted cursor on
                // the first delta. The view and order are checked again at use.
                keep_prefix = state(p).remote.is_none()
                    && previous.is_some()
                    && !retarget
                    && !reset
                    && !changed
                    && !entry.complete
                    && (entry.has_history_cursor() || entry.displaced_prefix.is_some());
                // A different target can reuse certified ranks, never another
                // request's interrupted cursor or its in-memory completion.
                if retarget || (invalidate && !keep_prefix) {
                    entry.rank = -1;
                    entry.displaced_prefix = None;
                    entry.pending_dispatch = None;
                    entry.last = None;
                    entry.complete = false;
                }
            } else if p.intent == MailboxIntent::Duplex && invalidate {
                let mut entry = state(p).lease.0.lock().expect("upload entry");
                entry.rank = -1;
                entry.complete = false;
            }
            // The relay owns a bounded buffer. Its retirement invalidates receive
            // progress, not the sender's already accepted publication work. An
            // explicit target still requires fresh custody in confirmation.rs.
            if p.intent != MailboxIntent::HistoryPublication && invalidate {
                if let Some(proof) = &state(p).receipt.completed {
                    if p.intent == MailboxIntent::FileDispatch {
                        crate::storage::work_summary::file_history_clear(
                            || {
                                proof.remote.file_clear_reason(
                                    (proof.upper, proof.revision),
                                    &remote,
                                    floor,
                                    page.reset,
                                )
                            },
                            keep_prefix,
                        );
                        self.record_work_trace(reason::COMPLETION_REMOTE_CLEARED, None);
                    } else {
                        self.observe_mailbox_work(reason::COMPLETION_REMOTE_CLEARED, None);
                    }
                }
                let active = state_mut(p);
                active.receipt.completed = None;
                active.receipt.sparse = None;
                active.prior_dispatch = None;
                active.sparse = None;
                active.pending_ranks.clear();
                state_mut(p).history_checked = false;
                state_mut(p).history_done = false;
                self.remember_history_page(p);
                state_mut(p).history_ids.clear();
            }
            if p.intent == MailboxIntent::HistoryPublication {
                if state(p).remote.is_none() {
                    // A local epoch change forces a fresh authorized selection.
                    // As with an append, each page still verifies order job and count.
                    if let Some(prior) = state_mut(p).prior_dispatch.take()
                        && prior
                            .remote
                            .accepts((prior.upper, prior.revision), &remote, floor)
                    {
                        let active = state_mut(p);
                        active.dispatched = prior.dense;
                        active.sparse = prior.sparse;
                    }
                    let previous = &state(p).receipt;
                    if previous
                        .completed
                        .as_ref()
                        .is_some_and(|proof| proof.accepts(&remote, floor))
                    {
                        let (dense, sparse) = (previous.dispatched, previous.sparse.clone());
                        let active = state_mut(p);
                        active.dispatched = dense;
                        active.sparse = sparse;
                    }
                } else if !own_creation
                    && (state(p).remote.as_ref() != Some(&remote)
                        || state(p)
                            .remote_floor
                            .is_some_and(|prior| floor.0 < prior.0 || floor.1 < prior.1))
                {
                    state_mut(p).dispatched = None;
                    state_mut(p).sparse = None;
                    state_mut(p).pending_ranks.clear();
                    state_mut(p).dense_page = None;
                }
            }
            state_mut(p).remote = Some(remote);
            state_mut(p).remote_floor = Some(floor);
            if page.reset && !own_creation {
                self.observe_mailbox_work(reason::UPLOAD_RESET, None);
                // The replacement delta starts from the beginning. Its first
                // repair save must not publish the retired cursor or its exceptions.
                state_mut(p).receipt.reset_receive_cursor();
                state_mut(p).retained_origin = RetainedOrigin::RelayReset;
                state_mut(p).repair_generation = None;
                let lease = {
                    let mut entry = state(p).lease.0.lock().expect("upload entry");
                    entry.repair_hints.clear();
                    entry.repair_declarations.clear();
                    entry.repair_lease.take()
                };
                drop(lease);
                state_mut(p).retry = None;
            }
            if receiving {
                let active = state_mut(p);
                active
                    .receipt
                    .queue_receive_page(&mut active.incoming, &page.ids);
                active.page = Some(page);
            } else {
                state_mut(p).remote_done = true;
            }
        }
        if p.intent == MailboxIntent::Duplex {
            let prefix_deadline = observe.start_preparation(DrainPhase::Entry);
            // Account for verified entries before a subsequent GET, repair or
            // control exchange can suspend this step. Neither retries nor an
            // empty page can extend the idle deadline.
            let before = state(p).incoming.len();
            let claim = self.advance_retained_mailbox_prefix(p)?;
            observe.check_preparation(prefix_deadline)?;
            let advanced = before - state(p).incoming.len();
            if let RoundObservation::Drain(budget, _) = observe
                && advanced != 0
            {
                budget.admitted();
            }
            // A full batch says nothing about the next ID. Give another
            // possible prefix its own bounded step, interleaved with uploads.
            // A short prefix or a single tail still needs the scalar path.
            if (advanced < RETAINED_PREFIX_LIMIT || state(p).incoming.len() == 1)
                && let Some(id) = state(p).incoming.front().copied()
            {
                self.incremental_receive_one(
                    channel,
                    p,
                    id,
                    ReceiveEntry::Incoming(claim),
                    observe,
                )
                .await?;
                if let RoundObservation::Drain(budget, _) = observe
                    && !p.deferred_events.contains(&id)
                {
                    budget.admitted();
                }
                state_mut(p).incoming.pop_front();
            }
            if state(p).incoming.is_empty() && state(p).page.is_some() {
                let receipt_deadline = observe.start_preparation(DrainPhase::Receipt);
                self.finish_mailbox_page(p)?;
                observe.check_preparation(receipt_deadline)?;
            }
            if state(p).remote_done {
                if state(p).retry.is_none() {
                    let mut retry: VecDeque<_> = state(p).receipt.pending.iter().copied().collect();
                    if let Some(owner) = state(p)
                        .receipt
                        .repair
                        .as_ref()
                        .filter(|repair| repair.active)
                        .map(|repair| repair.owner)
                        && retry.contains(&owner)
                    {
                        retry.retain(|id| *id != owner);
                        retry.push_front(owner);
                    }
                    state_mut(p).retry = Some(retry);
                }
                if let Some(id) = state(p).retry.as_ref().and_then(|ids| ids.front().copied()) {
                    self.incremental_receive_one(channel, p, id, ReceiveEntry::Retry, observe)
                        .await?;
                    state_mut(p)
                        .retry
                        .as_mut()
                        .expect("active retry queue")
                        .pop_front();
                    let deadline = observe.start_preparation(DrainPhase::Receipt);
                    self.save_mailbox_receipt(p)?;
                    observe.check_preparation(deadline)?;
                }
            }
        } else {
            // No incoming page or repair is admitted for this operation. This
            // local queue is not evidence that any persisted pending ID arrived.
            state_mut(p).retry = Some(VecDeque::new());
        }
        let mut local_deadline = self
            .advance_incremental_control(channel, p, current, observe, reset_controls)
            .await?;
        // A drain has no conversation. Its history step is local and the
        // control deadline covers the remaining receipt work. A conversation
        // can perform network I/O, so never carry the deadline across it.
        if p.conversation.is_some() {
            observe.check_preparation(local_deadline.take())?;
        }
        if let Err(error) = self
            .incremental_history_step(channel, p, current, observe)
            .await
        {
            // A rolling limit can end every stream before a long publication
            // finishes. Keep the original scheduling result even if the optional
            // restart hint cannot be saved. No per-row or per-page writes.
            if matches!(error, session::SessionError::ResourceUnavailable)
                && matches!(observe, RoundObservation::ControlReplay(_))
                && p.control_history
                    .as_ref()
                    .is_some_and(|b| b.refused_at().is_some())
                && p.uploaded.len() >= WRAPPER_PAGE_IDS
            {
                self.save_interrupted_dispatch(p);
            }
            return Err(error);
        }
        let done = state(p).history_done && state(p).receive_and_controls_done();
        let final_probe = done && state(p).wrote && !state(p).final_probe;
        if !done || final_probe {
            observe.check_preparation(local_deadline)?;
        }
        if final_probe {
            state_mut(p).final_probe = true;
            state_mut(p).remote_done = false;
            state_mut(p).retry = None;
            return Ok(Some(false));
        }
        if done && self.optional_upload_permitted(p, current)? {
            observe.phase(DrainPhase::Receipt);
            // Receive-only drains have no conversation to certify. Keep the
            // receipt save below, but skip the upload lease and stamp copies.
            if p.history_replay != HistoryReplay::KeptCompletion
                && let Some(conv) = p.conversation
                && let Some((upper, revision)) = state(p).remote_floor
                && let Some(remote) = state(p).remote.as_ref()
                && let Some(local) = {
                    let entry = state(p).lease.0.lock().expect("upload entry");
                    entry.stamp.as_ref().filter(|_| entry.complete).cloned()
                }
                && !state(p)
                    .receipt
                    .completed
                    .as_ref()
                    .is_some_and(|completed| {
                        completed.local == local && completed.accepts(remote, (upper, revision))
                            && completed.covers_manifest(p.private_manifest_target())
                    })
                // Only a replacement needs a fresh authority check. Keeping
                // the existing receipt never certifies a new source or target.
                && let Some(observed) = {
                    #[cfg(test)]
                    COMPLETION_STAMP_READS.with(|reads| reads.set(reads.get() + 1));
                    self.sync_store(&p.recipient)
                        .lock()
                        .expect("projection")
                        .publication_observation(&conv, None)?
                }
                && observed.stamp == local
            {
                let remote = remote.clone();
                // One DM has many file targets. Replacing its entire target list
                // on each switch makes even two completed files evict each other.
                let targets = if p.private_manifest_target().is_some()
                    && let Some(mut previous) = state_mut(p).receipt.completed.take()
                    && previous.local == local
                    && previous.accepts(&remote, (upper, revision))
                {
                    for &(inner, outer) in &p.uploaded {
                        previous.remember_target(inner, outer);
                    }
                    previous.targets
                } else {
                    p.uploaded.clone()
                };
                let directory = if p.intent == MailboxIntent::HistoryPublication {
                    observed.directory_revision.map(HistoryDirectory::new)
                } else {
                    None
                };
                let active = state_mut(p);
                active.receipt.dispatched = active.dispatched;
                active.receipt.sparse = active.sparse.take().filter(|s| !s.runs.is_empty());
                active.receipt.completed = Some(CompletedUpload {
                    local,
                    directory,
                    remote,
                    upper,
                    revision,
                    targets,
                });
            }
            self.save_mailbox_receipt(p)?;
            if let RoundObservation::Drain(_, Some(covered)) = observe
                && p.conversation.is_none()
                && p.deferred_events.is_empty()
                && self.incremental_receive_allowed(p)
                && let Some(cursor) = state(p).covered_delta()
            {
                covered(cursor);
            }
            #[cfg(test)]
            expire_preparation_for_test(DrainPhase::Receipt).await;
        }
        if done && observe.check_preparation(local_deadline).is_err() {
            // This mailbox is committed. Only a subsequent mailbox needs to
            // yield to the expired budget. Its first turn preserves this
            // local phase without charging the relay for a local delay.
            observe.phase(DrainPhase::Turn);
        }
        Ok(Some(done))
    }

    fn observe_completion_work(&self, p: &OpaqueMailboxProgress, class: usize) {
        use crate::storage::work_summary::{Activity, activity};
        if p.intent != MailboxIntent::FileDispatch {
            return self.observe_mailbox_work(class, None);
        }
        // Preserve the optional trace and submit just one desktop observation.
        // A remote clear can precede a missing receipt on the next evaluation.
        activity(match class {
            reason::COMPLETION_MISSING => Activity::FileHistoryMissing,
            reason::COMPLETION_STAMP_UNKNOWN => Activity::FileHistoryUnknown,
            reason::COMPLETION_LOCAL_CHANGED => Activity::FileHistoryLocalChanged,
            reason::COMPLETION_REMOTE_CHANGED => Activity::FileHistoryRemoteChanged,
            reason::VIEW_SKIP => Activity::FileHistorySkipped,
            _ => return self.observe_mailbox_work(class, None),
        });
        self.record_work_trace(class, None);
    }

    async fn incremental_history_step<
        IO: AsyncRead + AsyncWrite + Unpin,
        F: Fn() -> bool + Sync,
    >(
        &self,
        channel: &mut crate::transport::SecureChannel<IO>,
        p: &mut OpaqueMailboxProgress,
        current: &F,
        observe: RoundObservation<'_>,
    ) -> Result<(), session::SessionError> {
        let contact = match observe {
            RoundObservation::Publication(_, contact)
                if p.intent == MailboxIntent::HistoryPublication =>
            {
                contact
            }
            _ => None,
        };
        let Some(conv) = p.conversation else {
            state_mut(p).history_done = true;
            return Ok(());
        };
        // An already selected single wrapper goes straight to live admission
        // around HAVE. Only inspect immutable in-memory shape before that
        // check. Unknown or segmented wrappers still need normal admission.
        if p.private_file_history_continuation()
            && state(p).priority_target.is_none()
            && state(p).early_upload.is_none()
            && let Some((inner, Some(outer))) = state(p).history_ids.front().copied()
        {
            let shape = self.history_wrapper_shape(p.mailbox.id(), inner, outer);
            if shape != WrapperShape::Single && !self.upload_permitted(p, current) {
                return Err(session::SessionError::UnexpectedMessage);
            }
            let result = self
                .dispatch_known_history_row(channel, p, inner, outer, shape, current)
                .await?;
            self.finish_history_row(p, inner, result)?;
            self.finish_history_page_if_empty(p);
            return Ok(());
        }
        if !self.optional_upload_permitted(p, current)? {
            if contact.is_some() {
                return Err(session::SessionError::UnexpectedMessage);
            }
            state_mut(p).history_done = true;
            return Ok(());
        }
        if !state(p).history_checked {
            let owner = self.sync_store(&p.recipient);
            let store = owner.lock().expect("projection");
            let prior = if p.history_replay == HistoryReplay::Background {
                state(p)
                    .replay_directory()
                    .map(|(stamp, directory)| (stamp, directory, &p.relay))
            } else {
                None
            };
            let checked = store.publication_observation(&conv, prior)?;
            let unrelated_refresh = checked.as_ref().and_then(|o| o.unrelated_refresh);
            let stamp = checked.as_ref().map(|o| o.stamp.clone());
            // Exactly one reason per evaluated completion miss. This only
            // observes existing predicates; unknown evidence still fails closed.
            let completion_miss = match (state(p).receipt.completed.as_ref(), stamp.as_ref()) {
                (None, _) => Some(reason::COMPLETION_MISSING),
                (Some(_), None) => Some(reason::COMPLETION_STAMP_UNKNOWN),
                (Some(completed), Some(stamp)) if &completed.local != stamp => {
                    Some(reason::COMPLETION_LOCAL_CHANGED)
                }
                (Some(completed), Some(_))
                    if p.intent != MailboxIntent::HistoryPublication
                        && state(p).remote.as_ref() != Some(&completed.remote) =>
                {
                    Some(reason::COMPLETION_REMOTE_CHANGED)
                }
                (Some(completed), Some(_))
                    if !completed.covers_manifest(p.private_manifest_target()) =>
                {
                    Some(reason::COMPLETION_MISSING)
                }
                (Some(_), Some(_)) => None,
            };
            let keep = completion_miss == Some(reason::COMPLETION_LOCAL_CHANGED)
                && unrelated_refresh
                    .is_some_and(|directory| state(p).keep_settled_replay(directory));
            if let Some(reason) = completion_miss
                && !keep
            {
                self.observe_completion_work(p, reason);
            } else {
                if keep {
                    // Scheduling only. No profile or quiet-round credit,
                    // target evidence or replacement V3.
                    p.history_replay = HistoryReplay::KeptCompletion;
                } else {
                    state_mut(p).history_skipped = p.intent == MailboxIntent::HistoryPublication;
                }
                self.observe_completion_work(p, reason::VIEW_SKIP);
                let active = state_mut(p);
                active.history_checked = true;
                active.history_done = true;
                return Ok(());
            }
            // A local deletion discards the completion and all target evidence.
            // Only acknowledged positions can survive a fresh DM selection.
            // The page still checks the order job, count and exact target.
            if p.private_manifest_target().is_some() && stamp.is_some() {
                let active = state_mut(p);
                if let (Some(remote), Some(floor)) = (&active.remote, active.remote_floor) {
                    if let Some(completed) = &active.receipt.completed
                        && completed.accepts(remote, floor)
                    {
                        active.sparse = active.receipt.sparse.clone();
                    } else if let Some(prior) = active.prior_dispatch.take()
                        && prior
                            .remote
                            .accepts((prior.upper, prior.revision), remote, floor)
                    {
                        active.sparse = prior.sparse;
                    }
                }
            }
            // A contact card needs the same authorized DM selection as
            // recovery. Share the local export only, never a mailbox cursor.
            let mut shared = None;
            if p.intent == MailboxIntent::HistoryPublication
                && (contact.is_some() || matches!(observe, RoundObservation::ControlReplay(_)))
                && let Some(current) = stamp.as_ref()
                && let (true, resume) = {
                    let entry = state(p).lease.0.lock().expect("upload entry");
                    let resume = entry
                        .displaced_prefix
                        .as_ref()
                        .map(|prefix| prefix.selection);
                    (entry.view.is_none(), resume)
                }
                && store.needs_history_selection(conv)
            {
                // Release both guards before checking the exact source again.
                // This selection is still active, so no SQL park/activate cycle.
                let candidate = self
                    .opaque_upload_cache
                    .try_lock()
                    .ok()
                    .and_then(|cache| cache.idle_publication(&p.recipient, current, resume));
                if let Some(upload) = candidate
                    && store.history_sync_stamp(&conv)?.as_ref() == Some(current)
                {
                    store.validate_history_upload(&upload)?;
                    self.observe_mailbox_work(reason::QUERY_VIEW_REUSED, None);
                    shared = Some(upload);
                }
            }
            let mut e = state(p).lease.0.lock().expect("upload entry");
            let had_cursor = e.has_history_cursor() || e.displaced_prefix.is_some();
            let mut cursor = BudgetCursor::Kept;
            if e.view.is_none() || e.stamp.is_none() || stamp.is_none() {
                e.pending_dispatch = None;
            } else if e.stamp != stamp {
                // An append can leave the old finite cut valid. Keep its ACKs
                // only if the view survives validation or resume below. Never
                // carry target priority or a file dispatch across a new stamp.
                if p.intent == MailboxIntent::HistoryPublication {
                    if let Some(pending) = &mut e.pending_dispatch {
                        pending.prioritized = None;
                    }
                } else {
                    e.pending_dispatch = None;
                }
            }
            if e.view.is_none() {
                self.observe_mailbox_work(reason::VIEW_ABSENT, None);
                let resume = e.displaced_prefix.as_ref().map(|prefix| prefix.selection);
                e.view = Some(match shared {
                    Some(view) => view,
                    None => Arc::new(store.open_history_upload_for(&conv, resume)?),
                });
                e.rank = -1;
                e.last = None;
                e.complete = false;
                cursor = e.restore_publication_prefix(stamp.as_ref(), p.intent);
                e.stamp = stamp;
            } else if !e.complete {
                match store.validate_history_upload(e.view.as_ref().expect("upload view")) {
                    Ok(()) => {}
                    Err(LogError::StaleCursor) => {
                        self.observe_mailbox_work(reason::VIEW_STALE, None);
                        cursor = BudgetCursor::Stale;
                        e.view = Some(Arc::new(store.open_history_upload(&conv)?));
                        e.rank = -1;
                        e.last = None;
                        e.pending_dispatch = None;
                        e.stamp = stamp;
                    }
                    Err(error) => return Err(error.into()),
                }
            } else if stamp.is_none() || e.stamp != stamp {
                self.observe_mailbox_work(
                    if stamp.is_none() {
                        reason::STAMP_UNKNOWN
                    } else {
                        reason::STAMP_CHANGED
                    },
                    None,
                );
                // A sibling still using this finite cut must never observe an
                // append to its selection. Reopen independently in that case.
                let reused = match Arc::get_mut(e.view.as_mut().expect("upload view")) {
                    Some(view) => {
                        let resumed = store.resume_history_upload(view)?;
                        if !resumed {
                            cursor = BudgetCursor::Reopened;
                        } else if p.intent == MailboxIntent::HistoryPublication
                            && let Some(before) = checked
                        {
                            view.bind_extended_publication(before);
                        }
                        resumed
                    }
                    None => {
                        cursor = BudgetCursor::Shared;
                        false
                    }
                };
                self.observe_mailbox_work(
                    if reused {
                        reason::VIEW_RESUMED
                    } else {
                        reason::VIEW_NEW
                    },
                    None,
                );
                if !reused {
                    e.view = Some(Arc::new(store.open_history_upload(&conv)?));
                }
                if !reused || p.private_manifest_target().is_some() {
                    // A resumed order may still end at the old target. Replay
                    // the fresh selection with certified sparse ranks only.
                    e.rank = -1;
                    e.last = None;
                    e.pending_dispatch = None;
                }
                e.complete = false;
                e.stamp = stamp;
            }
            let done = e.complete;
            let last = e.last;
            let pending = e.pending_dispatch.as_ref().and_then(|pending| {
                let active = state(p);
                pending.resume(
                    active.remote.as_ref()?,
                    active.remote_floor?,
                    e.view.as_ref()?.history_generation()?,
                )
            });
            if pending.is_none() {
                e.pending_dispatch = None;
            }
            if !had_cursor {
                cursor = BudgetCursor::Empty;
            }
            drop(e);
            drop(store);
            // Once per qualified budgeted selection, before the first page.
            // This describes the local cursor, never a relay custody claim.
            if !done && p.intent == MailboxIntent::HistoryPublication && p.control_history.is_some()
            {
                cursor.observe();
            }
            // A partial DM stream owns only its cursor. Its acknowledgements
            // may complete the receipt but cannot filter a new selection.
            if let Some(pending) = pending
                && (p.intent == MailboxIntent::HistoryPublication || done)
            {
                let budgeted = p.control_history.is_some();
                let active = state_mut(p);
                // Only a qualified continuation can give this slot back to
                // ordinary rows. A different target still goes first. Do not
                // populate early_upload or suppress final custody checks.
                if budgeted && active.priority_target == pending.prioritized {
                    active.priority_target = None;
                }
                active.dispatched = pending.dense;
                active.sparse = pending.sparse;
            }
            state_mut(p).history_checked = true;
            state_mut(p).history_done = done;
            if done && let Some((inner, outer)) = last {
                p.uploaded.push((inner, outer));
            }
        }
        if state(p).history_done {
            return Ok(());
        }
        if state(p).history_ids.is_empty() {
            if p.intent == MailboxIntent::HistoryPublication
                && matches!(observe, RoundObservation::ControlReplay(_))
                && let Some(budget) = &p.control_history
                && let Some(batch) = state(p).next_control_batch()
            {
                budget.check_batch(
                    batch,
                    HistoryCheck::Preview {
                        wrote: state(p).wrote,
                    },
                )?;
            }
            let (mut page, mut dense_page, generation, profile) = {
                let owner = self.sync_store(&p.recipient);
                let store = owner.lock().expect("projection");
                let mut e = state(p).lease.0.lock().expect("upload entry");
                let view = e.view.as_ref().expect("upload view");
                let before @ (_, _, export_ready) = view.preparation_progress();
                // Ready pages check the actual SQL export cursor with the
                // ranks below. No preparation or progress renewal is due.
                if !export_ready {
                    let generation = self.privacy.generation.load(Ordering::Acquire);
                    let step = store.prepare_history_upload_step(
                        view,
                        crate::eventlog::sync::network::PreparationBudget::default(),
                    )?;
                    let advanced = step.rows != 0
                        || step.edges != 0
                        || step.bytes != 0
                        || view.preparation_progress() != before;
                    e.note_progress(advanced, generation, std::time::Instant::now());
                    #[cfg(test)]
                    HISTORY_METADATA_ROWS.with(|rows| rows.set(rows.get() + step.rows));
                    if !step.ready {
                        return Ok(());
                    }
                }
                let generation = e.view.as_ref().expect("upload view").history_generation();
                let previous = state(p).dispatched.filter(|prefix| {
                    generation.is_some_and(|g| {
                        prefix.job == g.job && prefix.last >= 0 && (prefix.last as u64) < g.count
                    })
                });
                // A new append can replace the principal selection while preserving
                // the repository's logical ranks. Skip only a hole-free run of
                // acknowledged IDs. No selected pair or current custody is implied.
                let start = previous.map_or(e.rank, |prefix| e.rank.max(prefix.last));
                // Read one more ID than this publication needs to distinguish a
                // larger DM from a profile-only history. Preserve live continuations.
                let profile = contact.filter(|_| {
                    start < 0
                        && !e.has_history_cursor()
                        && e.pending_dispatch.is_none()
                        && state(p).sparse.is_none()
                        && state(p).priority_target.is_none()
                });
                let mut page = store.history_upload_id_page(
                    e.view.as_ref().expect("upload view"),
                    start,
                    crate::eventlog::sync::network::IdPageBudget {
                        ids: profile.map_or(WRAPPER_PAGE_IDS, |ids| ids.len() + 1),
                        examined: 64,
                    },
                )?;
                #[cfg(test)]
                HISTORY_METADATA_ROWS.with(|rows| rows.set(rows.get() + page.ids.len()));
                if let Some(target) = p.private_manifest_target() {
                    // Logical order is topological. Keep authorized predecessors
                    // (including recall rules) but no successor can be a parent.
                    // Do this before applying the interrupted-page cursor.
                    if let Some(index) = page.ids.iter().position(|id| *id == target) {
                        page.next_rank = page.ranks[index];
                        page.ids.truncate(index + 1);
                        page.ranks.truncate(index + 1);
                        page.complete = true;
                    } else if page.complete
                        || (start < 0
                            && !store.history_upload_contains(
                                e.view.as_ref().expect("upload view"),
                                target,
                            )?)
                    {
                        // A new target can be outside a previously prepared cut.
                        // Never publish an unrelated history or certify absence.
                        e.view = None;
                        e.pending_dispatch = None;
                        return Err(LogError::StaleCursor.into());
                    }
                }
                // Publication can outlive its stream. The last accepted row and
                // the rank page belong to the same validated, exclusively leased
                // view. Resume after that row when cancellation split this page.
                // Explicit target confirmation still checks current relay custody.
                if p.intent != MailboxIntent::Duplex
                    && let Some((last, _)) = e.last
                    && let Some(index) = page.ids.iter().position(|id| *id == last)
                {
                    page.ids.drain(..=index);
                    page.ranks.drain(..=index);
                }
                let dense_page = generation
                    .filter(|_| p.intent == MailboxIntent::HistoryPublication)
                    .and_then(|g| {
                        DispatchedRanks::extends_page(
                            previous,
                            g.job,
                            start,
                            page.next_rank,
                            page.ids.len(),
                        )
                        .map(|end| DensePage {
                            end,
                            budgeted: false,
                            following: g
                                .count
                                .saturating_sub(end.last as u64 + 1)
                                .min((ControlHistoryBudget::LIMIT - WRAPPER_PAGE_IDS) as u64)
                                as usize,
                        })
                    });
                (page, dense_page, generation, profile)
            };
            let sampled = profile.filter(|ids| page.ids.len() > ids.len());
            if let Some(ids) = sampled
                && self
                    .try_publish_contact_profile(channel, p, current, *ids, &page.ids)
                    .await?
            {
                return Ok(());
            }
            // A dense prefix could jump past the requested manifest. For DM
            // dispatch, filter only actual ranks from the new authorized page.
            let manifest = p.private_manifest_target();
            if p.intent == MailboxIntent::HistoryPublication || manifest.is_some() {
                let active = state_mut(p);
                if let Some(order) = generation {
                    active.dispatched = active.dispatched.filter(|prefix| {
                        prefix.job == order.job
                            && prefix.last >= 0
                            && (prefix.last as u64) < order.count
                    });
                    if active.sparse.as_ref().is_some_and(|s| {
                        s.job != order.job
                            || s.runs
                                .last()
                                .is_some_and(|&(_, last)| last as u64 >= order.count)
                    }) {
                        active.sparse = None;
                    }
                    if dense_page.is_none() || active.sparse.is_some() {
                        let sparse = active.sparse.get_or_insert_with(|| SparseDispatch {
                            job: order.job,
                            runs: Vec::new(),
                        });
                        // Ranks and IDs originate in the same validated SQL rows.
                        // Never use the cursor end as a proxy for a selected rank.
                        let mut ranks = page.ranks.into_iter();
                        page.ids.retain(|id| {
                            let rank = ranks.next().expect("selected rank");
                            if Some(*id) != manifest && sparse.contains(rank) {
                                return false;
                            }
                            active.pending_ranks.push_back(rank);
                            true
                        });
                    }
                } else {
                    active.dispatched = None;
                    active.sparse = None;
                }
            }
            if sampled.is_none()
                && let Some(budget) = &p.control_history
            {
                let batch = match &mut dense_page {
                    Some(dense)
                        if matches!(observe, RoundObservation::ControlReplay(_))
                            && page.ids.len() == WRAPPER_PAGE_IDS
                            && !page.complete
                            && state(p).sparse.is_none()
                            && state(p).priority_target.is_none() =>
                    {
                        dense.budgeted = true;
                        HistoryBatch::DensePage {
                            // extends_page proved continuity from rank zero
                            // and this is a full page. Charge no future ranks.
                            prior_rows: dense.end.last as u64 + 1 - WRAPPER_PAGE_IDS as u64,
                            following: dense.following,
                        }
                    }
                    _ => HistoryBatch::Selected(page.ids.len()),
                };
                budget.admit(batch)?;
            }
            let active = state_mut(p);
            active.dense_page = dense_page.filter(|_| active.sparse.is_none());
            state_mut(p).history_after = page.next_rank;
            state_mut(p).history_complete = page.complete;
            if !page.ids.is_empty() {
                state_mut(p).history_ids = self.history_wrapper_page(p.mailbox.id(), &page.ids);
            }
        }
        if let Some((inner, known)) = state(p).history_ids.front().copied() {
            if let Some(target) = state_mut(p).priority_target.take()
                && target != inner
            {
                // Validate against the ready, recipient-specific selection,
                // including when the target lies outside this bounded page.
                let selected = {
                    let owner = self.sync_store(&p.recipient);
                    let store = owner.lock().expect("projection");
                    let entry = state(p).lease.0.lock().expect("upload entry");
                    let view = entry.view.as_ref().ok_or(LogError::StaleCursor)?;
                    store.history_upload_contains(view, target)?
                };
                if selected {
                    let cached =
                        self.priority_upload_wrapper(p.mailbox.id(), target, &state(p).history_ids);
                    let result = self
                        .dispatch_history_row(channel, p, target, cached, current)
                        .await?;
                    state_mut(p).early_upload = result.map(|outer| (target, outer));
                    // Keep the page and all its ranks intact. Cancellation must
                    // resume at the first ordinary row, even after success.
                    return Ok(());
                }
            }
            if !self.probe_history_prefix(channel, p, current).await? {
                let outer = if let Some((_, outer)) =
                    state(p).early_upload.filter(|(id, _)| *id == inner)
                {
                    self.validate_mailbox_history(p)?;
                    Some(outer)
                } else {
                    self.dispatch_history_row(channel, p, inner, known, current)
                        .await?
                };
                self.finish_history_row(p, inner, outer)?;
            }
        }
        self.finish_history_page_if_empty(p);
        Ok(())
    }

    fn finish_history_page_if_empty(&self, p: &mut OpaqueMailboxProgress) {
        if state(p).history_ids.is_empty() {
            self.remember_history_page(p);
            let after = state(p).history_after;
            let complete = state(p).history_complete;
            let (manifest_ranks, advanced) = {
                let mut e = state(p).lease.0.lock().expect("upload entry");
                let advanced = after > e.rank || (complete && !e.complete);
                e.rank = after;
                e.complete = complete;
                let generation = e.progress_generation;
                e.note_progress(advanced, generation, std::time::Instant::now());
                // The resumed page omitted the already accepted prefix. Use
                // the exclusive owner's bounded evidence for the whole cut.
                let ranks = if complete && p.private_manifest_target().is_some() {
                    e.pending_dispatch
                        .as_ref()
                        .and_then(|pending| pending.sparse.clone())
                } else {
                    None
                };
                (ranks, advanced)
            };
            if p.intent == MailboxIntent::HistoryPublication && p.control_history.is_some() {
                use crate::storage::work_summary::{Activity, activity};
                if let Some(progress) = Activity::budget_page_progress(advanced, complete) {
                    activity(progress);
                }
            }
            if let Some(ranks) = manifest_ranks {
                state_mut(p).sparse = Some(ranks);
            }
            if let Some(prefix) = state_mut(p).dense_page.take() {
                // A hole clears dense_page and an interrupted page never
                // reaches here. Count only full, acknowledged recovery work.
                if prefix.budgeted
                    && advanced
                    && !state(p).wrote
                    && let Some(budget) = &p.control_history
                {
                    budget.note_held_page();
                }
                state_mut(p).dispatched = Some(prefix.end);
            }
            state_mut(p).history_done = complete;
        }
    }

    /// A prepared profile identifies the work, never its eligibility. Reuse the
    /// current selection and wrapper transport without acknowledging DM ranks.
    async fn try_publish_contact_profile<
        IO: AsyncRead + AsyncWrite + Unpin,
        F: Fn() -> bool + Sync,
    >(
        &self,
        channel: &mut crate::transport::SecureChannel<IO>,
        p: &mut OpaqueMailboxProgress,
        current: &F,
        profile: crate::node::profile_io::ContactProfileIds,
        sample: &[EventId],
    ) -> Result<bool, session::SessionError> {
        let mut cleanup = TransientReadyView {
            lease: state(p).lease.retain(),
            retire: true,
        };
        let budget = p.control_history.as_ref().ok_or(LogError::StaleCursor)?;
        let extra = profile.ids().filter(|id| !sample.contains(id)).count();
        // One reservation includes the sample, even on a membership miss.
        budget.admit(HistoryBatch::Selected(sample.len() + extra))?;
        {
            let owner = self.sync_store(&p.recipient);
            let store = owner.lock().expect("projection");
            let entry = state(p).lease.0.lock().expect("upload entry");
            let view = entry.view.as_ref().ok_or(LogError::StaleCursor)?;
            for id in profile.ids() {
                if !sample.contains(&id) && !store.history_upload_contains(view, id)? {
                    // Keep the checked page for ordinary reconciliation.
                    cleanup.retire = false;
                    return Ok(false);
                }
            }
        }
        let mut results = Vec::with_capacity(profile.len());
        for id in profile.ids() {
            let known = self.known_upload_wrapper(p.mailbox.id(), id);
            let outer = self
                .dispatch_history_row(channel, p, id, known, current)
                .await?
                .ok_or(LogError::StaleCursor)?;
            results.push((id, outer));
        }
        // All profile records reached this mailbox. Only this request is done. The
        // upload entry remains incomplete and carries no rank or last row.
        p.uploaded.extend(results);
        state_mut(p).history_done = true;
        cleanup.return_selection(self);
        Ok(true)
    }

    fn finish_history_row(
        &self,
        p: &mut OpaqueMailboxProgress,
        inner: EventId,
        outer: Option<EventId>,
    ) -> Result<(), session::SessionError> {
        if outer.is_none() && p.private_manifest_target().is_some() {
            return Err(session::SessionError::NoProgress);
        }
        let rank = state_mut(p).pending_ranks.pop_front();
        if let Some(outer) = outer {
            if let Some(rank) = rank
                && let Some(sparse) = state_mut(p).sparse.as_mut()
            {
                sparse.acknowledge(rank);
            }
            self.record_mailbox_result(p, inner, outer, rank);
        } else {
            // A non-exportable row breaks the contiguous dispatch prefix.
            state_mut(p).dense_page = None;
        }
        state_mut(p).history_ids.pop_front();
        Ok(())
    }

    // Limit the outstanding requests to less than 1 KiB of ordinary HAVE
    // frames on a buffered TCP connection. Never pipeline bodies or a fresh
    // exact confirmation. No reply survives this call or crosses a session.
    async fn probe_history_prefix<IO: AsyncRead + AsyncWrite + Unpin, F: Fn() -> bool + Sync>(
        &self,
        channel: &mut crate::transport::SecureChannel<IO>,
        p: &mut OpaqueMailboxProgress,
        current: &F,
    ) -> Result<bool, session::SessionError> {
        const WINDOW: usize = 8;
        let active = state(p);
        // An early result or a known gap in either leading position rules
        // out a window before any allocation or shared wrapper lookup.
        if p.intent != MailboxIntent::HistoryPublication
            || !channel.supports_small_request_window()
            || active.history_ids.len() < 2
            || active.history_ids.iter().take(2).any(|(inner, known)| {
                known.is_none() || active.early_upload.is_some_and(|(id, _)| id == *inner)
            })
        {
            return Ok(false);
        }
        let mailbox = p.mailbox.id();
        let mut probes = Vec::with_capacity(WINDOW);
        {
            #[cfg(test)]
            PROBE_WINDOW_LOOKUPS.set(PROBE_WINDOW_LOOKUPS.get() + 1);
            let cache = self.opaque_upload_cache.lock().expect("upload cache");
            for &(inner, known) in active.history_ids.iter().take(WINDOW) {
                let Some(outer) = known else { break };
                if active.early_upload.is_some_and(|(id, _)| id == inner)
                    || !matches!(cache.history_wrappers.pairs.get(&(mailbox, inner)),
                        Some(pair) if pair.outer == outer && pair.shape == WrapperShape::Single)
                {
                    break;
                }
                probes.push((inner, outer));
            }
        }
        if probes.len() < 2 {
            return Ok(false);
        }
        if let Some(budget) = &p.control_history {
            budget.admit_probes(probes.len(), state(p).retry_selection_size())?;
        }
        for &(inner, outer) in &probes {
            self.admit_history_probe(p, inner, outer, current)?;
            session::send_durable_have(channel, mailbox, outer).await?;
        }
        // The window has no effects until every reply matches and the source
        // is checked again. Never hold a view guard or a proof across I/O.
        let mut held = [false; WINDOW];
        for (index, &(_, outer)) in probes.iter().enumerate() {
            held[index] = session::receive_durable_have(channel, mailbox, outer).await?;
            if !channel.io_admitted() || !self.upload_permitted(p, current) {
                return Err(session::SessionError::UnexpectedMessage);
            }
        }
        self.validate_history_probe(p, current)?;
        if !channel.io_admitted() {
            return Err(session::SessionError::UnexpectedMessage);
        }
        // Repair all misses without probing them twice. Only positives up to
        // the first gap can advance the prefix.
        let mut prefix = probes.len();
        for (index, &present) in held[..probes.len()].iter().enumerate() {
            if !present {
                self.observe_publication_miss(p, probes[index].1);
                state_mut(p).history_ids[index].1 = None;
                prefix = prefix.min(index);
            }
        }
        for &(inner, outer) in &probes[..prefix] {
            self.finish_history_row(p, inner, Some(outer))?;
        }
        Ok(true)
    }

    fn validate_history_probe<F: Fn() -> bool + Sync>(
        &self,
        p: &OpaqueMailboxProgress,
        current: &F,
    ) -> Result<(), session::SessionError> {
        #[cfg(test)]
        HISTORY_PROBE_CHECKS.set(HISTORY_PROBE_CHECKS.get() + 1);
        self.validate_mailbox_history(p)?;
        self.require_history_permission(p, current)
    }

    // A negative HAVE that immediately needs a selected body must still
    // check the live sender at the reply. The synchronous body reader owns
    // the view checks before and after selection. No result crosses a wait.
    fn require_history_permission<F: Fn() -> bool + Sync>(
        &self,
        p: &OpaqueMailboxProgress,
        current: &F,
    ) -> Result<(), session::SessionError> {
        if !self.upload_permitted(p, current) {
            return Err(session::SessionError::UnexpectedMessage);
        }
        Ok(())
    }

    fn admit_history_probe<F: Fn() -> bool + Sync>(
        &self,
        p: &OpaqueMailboxProgress,
        inner: EventId,
        part: EventId,
        current: &F,
    ) -> Result<(), session::SessionError> {
        self.validate_history_probe(p, current)?;
        use crate::storage::work_summary::{Activity, activity};
        let kind = match p.intent {
            MailboxIntent::Duplex => Activity::DuplexProbe,
            MailboxIntent::HistoryPublication => {
                Activity::publication_probe(p.control_history.is_some())
            }
            MailboxIntent::FileDispatch => p.file_probe_activity(inner),
        };
        let work = if matches!(kind, Activity::ReplayProbe) {
            CustodyWork::ReplayProbe
        } else if matches!(kind, Activity::BudgetedAccountProbe) {
            CustodyWork::AccountProbe
        } else if p.intent == MailboxIntent::FileDispatch {
            CustodyWork::FileProbe
        } else {
            CustodyWork::Probe
        };
        activity(kind);
        self.observe_history_custody(p.relay.ed25519_pub, p.mailbox.id(), part, work);
        Ok(())
    }

    fn history_upload_acknowledged(&self, p: &OpaqueMailboxProgress, part: EventId) {
        use crate::storage::work_summary::Activity;
        if let Some(budget) = &p.control_history {
            budget.note_upload();
        }
        if self.order_work_observation.is_none()
            || p.intent != MailboxIntent::HistoryPublication
            || p.control_history.is_none()
        {
            return;
        }
        let work = match Activity::publication_probe(true) {
            Activity::ReplayProbe => CustodyWork::ReplayAck,
            Activity::BudgetedAccountProbe => CustodyWork::AccountAck,
            _ => return,
        };
        self.observe_history_custody(p.relay.ed25519_pub, p.mailbox.id(), part, work);
    }

    fn observe_publication_miss(&self, p: &OpaqueMailboxProgress, part: EventId) {
        use crate::storage::work_summary::Activity;
        self.observe_mailbox_work(reason::HISTORY_CUSTODY_MISS, None);
        if self.order_work_observation.is_some()
            && p.intent == MailboxIntent::HistoryPublication
            && p.control_history.is_some()
            && matches!(
                Activity::publication_probe(true),
                Activity::BudgetedAccountProbe
            )
        {
            self.observe_history_custody(
                p.relay.ed25519_pub,
                p.mailbox.id(),
                part,
                CustodyWork::AccountMiss,
            );
        }
    }

    async fn dispatch_history_row<IO: AsyncRead + AsyncWrite + Unpin, F: Fn() -> bool + Sync>(
        &self,
        channel: &mut crate::transport::SecureChannel<IO>,
        p: &mut OpaqueMailboxProgress,
        inner: EventId,
        known: Option<EventId>,
        current: &F,
    ) -> Result<Option<EventId>, session::SessionError> {
        let Some(outer) = known else {
            return self.upload_history_event(channel, p, inner, current).await;
        };
        let shape = self.history_wrapper_shape(p.mailbox.id(), inner, outer);
        self.dispatch_known_history_row(channel, p, inner, outer, shape, current)
            .await
    }

    fn history_wrapper_shape(
        &self,
        mailbox: ConversationId,
        inner: EventId,
        outer: EventId,
    ) -> WrapperShape {
        self.opaque_upload_cache
            .lock()
            .expect("upload cache")
            .history_wrappers
            .pairs
            .get(&(mailbox, inner))
            .filter(|pair| pair.outer == outer)
            .map_or(WrapperShape::Unknown, |pair| pair.shape)
    }

    // Only immutable envelope shape is reusable. A segmented head alone
    // proves nothing about its tail. Probe both on the current relay.
    async fn dispatch_known_history_row<
        IO: AsyncRead + AsyncWrite + Unpin,
        F: Fn() -> bool + Sync,
    >(
        &self,
        channel: &mut crate::transport::SecureChannel<IO>,
        p: &mut OpaqueMailboxProgress,
        inner: EventId,
        outer: EventId,
        shape: WrapperShape,
        current: &F,
    ) -> Result<Option<EventId>, session::SessionError> {
        let mailbox = p.mailbox.id();
        match shape {
            WrapperShape::Unknown => {
                if self.segmented_history(inner)? {
                    return self.upload_history_event(channel, p, inner, current).await;
                }
                self.remember_wrapper_shape(mailbox, inner, outer, WrapperShape::Single);
            }
            WrapperShape::Single => {}
            WrapperShape::Segmented { tail } => {
                // Repair a missing part in place. Falling back to a fresh
                // upload would restart the pair and repeat earlier probes.
                self.dispatch_history_segments(channel, p, inner, [tail, outer], None, current)
                    .await?;
                return Ok(Some(outer));
            }
        }
        if let Some(budget) = &p.control_history {
            budget.admit_probes(1, state(p).retry_selection_size())?;
        }
        self.admit_history_probe(p, inner, outer, current)?;
        let held = session::request_durable_have(channel, mailbox, outer).await?;
        if held {
            self.validate_history_probe(p, current)?;
            return Ok(Some(outer));
        }
        self.require_history_permission(p, current)?;
        self.observe_publication_miss(p, outer);
        self.upload_history_event(channel, p, inner, current).await
    }
    fn segmented_history(&self, id: EventId) -> Result<bool, LogError> {
        Ok(self
            .log
            .lock()
            .expect("log lock")
            .repository()?
            .header(&id)?
            .is_some_and(|header| header.encoded_bytes > MAX_INNER_BYTES))
    }

    fn prepare_history_event<T>(
        &self,
        p: &OpaqueMailboxProgress,
        id: EventId,
        prepare: impl FnOnce(Event) -> T,
    ) -> Result<Option<T>, LogError> {
        // Pin the exact export, without holding the entry across local
        // preparation or a live sender check. A replacement cannot inherit it.
        let view = state(p)
            .lease
            .0
            .lock()
            .expect("upload entry")
            .view
            .clone()
            .ok_or(LogError::StaleCursor)?;
        let store = self
            .sync_store(&p.recipient)
            .into_inner()
            .expect("projection");
        let prepared = match store.prepare_history_upload_event(
            &view,
            id,
            crate::transport::MAX_PLAINTEXT,
            prepare,
        ) {
            Ok(None) => return Err(LogError::StaleCursor),
            Err(LogError::PageBudgetTooSmall { .. }) => return Ok(None),
            result => result?,
        };
        let entry = state(p).lease.0.lock().expect("upload entry");
        if !entry
            .view
            .as_ref()
            .is_some_and(|current| Arc::ptr_eq(&view, current))
        {
            return Err(LogError::StaleCursor);
        }
        Ok(prepared)
    }

    async fn dispatch_history_segments<
        IO: AsyncRead + AsyncWrite + Unpin,
        F: Fn() -> bool + Sync,
    >(
        &self,
        channel: &mut crate::transport::SecureChannel<IO>,
        p: &mut OpaqueMailboxProgress,
        inner: EventId,
        ids: [EventId; 2],
        prepared: Option<[Event; 2]>,
        current: &F,
    ) -> Result<(), session::SessionError> {
        if let Some(budget) = &p.control_history {
            budget.admit_probes(ids.len(), state(p).retry_selection_size())?;
        }
        // Count both cached probes even if the first miss prepares the pair.
        // Only budgeted control work also counts cold uploads.
        let count_probes = prepared.is_none() || p.control_history.is_some();
        let mut parts = prepared.map(|pair| pair.map(Some)).unwrap_or_default();
        for (index, id) in ids.into_iter().enumerate() {
            if count_probes {
                self.admit_history_probe(p, inner, id, current)?;
            } else {
                self.validate_history_probe(p, current)?;
            }
            let held = session::request_durable_have(channel, p.mailbox.id(), id).await?;
            if held {
                // The next part's entry check or the final check below
                // revalidates authority after this response.
                continue;
            }
            if count_probes {
                self.observe_publication_miss(p, id);
            }
            if parts[index].is_none() {
                // Cached shape only. Read the selected body on the first
                // miss and require the exact same tail and head.
                self.require_history_permission(p, current)?;
                let event = self
                    .prepare_history_event(p, inner, std::convert::identity)?
                    .ok_or(LogError::StaleCursor)?;
                let pair = p
                    .mailbox
                    .segment_event(&event)
                    .map_err(|e| session::SessionError::Serialization(e.to_string()))?;
                if [pair[0].id, pair[1].id] != ids {
                    return Err(LogError::StaleCursor.into());
                }
                parts = pair.map(Some);
            }
            self.validate_history_probe(p, current)?;
            if !mailbox::upload(channel, parts[index].take().expect("selected segment")).await? {
                return Err(session::SessionError::NoProgress);
            }
            self.history_upload_acknowledged(p, id);
            state_mut(p).wrote = true;
        }
        self.validate_history_probe(p, current)
    }

    async fn upload_history_event<IO: AsyncRead + AsyncWrite + Unpin, F: Fn() -> bool + Sync>(
        &self,
        channel: &mut crate::transport::SecureChannel<IO>,
        p: &mut OpaqueMailboxProgress,
        id: EventId,
        current: &F,
    ) -> Result<Option<EventId>, session::SessionError> {
        // Finish local preparation before suspending on segment I/O.
        let parts = {
            let prepared = self.prepare_history_event(p, id, |event| {
                if crate::eventlog::sync::encoded_event_size(&event) > MAX_INNER_BYTES {
                    return Ok(HistoryBody::NeedsSegmentation(event));
                }
                let upload = self.prepare_single_upload(p, event, current, true)?;
                // The body reader's final view check now covers local wrapping
                // too. Live permission and acknowledgement still bracket the I/O.
                self.observe_mailbox_work(reason::HISTORY_AUTHORITY_CHECK, None);
                Ok::<_, session::SessionError>(HistoryBody::Wrapped(upload))
            })?;
            match prepared.transpose()? {
                None => return Ok(None),
                Some(HistoryBody::Wrapped(upload)) => {
                    return self
                        .upload_wrapped_event(channel, p, upload, current)
                        .await
                        .map(Some);
                }
                Some(HistoryBody::NeedsSegmentation(event)) => p
                    .mailbox
                    .segment_event(&event)
                    .map_err(|e| session::SessionError::Serialization(e.to_string()))?,
            }
        };
        let tail = parts[0].id;
        let head = parts[1].id;
        self.dispatch_history_segments(channel, p, id, [tail, head], Some(parts), current)
            .await?;
        self.remember_wrapper_shape(p.mailbox.id(), id, head, WrapperShape::Segmented { tail });
        Ok(Some(head))
    }
}

#[cfg(test)]
mod upload_admission_tests {
    use super::*;

    #[test]
    fn receive_cursor_handoff_is_bounded_and_excludes_unfinished_work() {
        let bytes = std::mem::size_of::<(Vec<u8>, ReceiveCursor)>() + MAX_UNSELECTED_SCOPE_BYTES;
        assert!(MAX_DISPLACED_RECEIVE_CURSORS * bytes <= 4096);
        let mut cache = UploadCache::default();
        let now = std::time::Instant::now();
        let receipt = |index| {
            Receipt::from_cursor(
                Some(MailboxCursor {
                    store_uuid: [index; 16],
                    conversation: ConversationId::new([index; 32]),
                    epoch: 3,
                    first_seen: Some(4),
                    revision: 6,
                    after: 5,
                    window: None,
                }),
                1,
                2,
                [3; 16],
            )
        };
        let acquire = |cache: &mut UploadCache, index: u8, tick: u64| {
            cache
                .acquire(
                    &[index],
                    UploadScope::ReceiveOnly,
                    1,
                    now + std::time::Duration::from_millis(tick),
                )
                .map(|(lease, _)| lease)
        };
        let limit = (MAX_DISPLACED_RECEIVE_CURSORS + MAX_RECEIVE_OWNERS) as u8;
        for index in 0..=limit {
            let lease = acquire(&mut cache, index, index.into()).unwrap();
            lease.0.lock().unwrap().receipt = Some(receipt(index));
        }
        assert_eq!(cache.receive_entries.len(), MAX_RECEIVE_OWNERS);
        assert_eq!(cache.receive_cursors.len(), MAX_DISPLACED_RECEIVE_CURSORS);
        assert_eq!(cache.receive_cursors.front().unwrap().0, [1]);
        let held = acquire(&mut cache, limit, 20).unwrap();
        let busy = acquire(&mut cache, limit - 1, 21).unwrap();
        assert!(acquire(&mut cache, 1, 22).is_err());
        drop(busy);
        let resumed = acquire(&mut cache, 1, 23).unwrap();
        assert!(resumed.0.lock().unwrap().receipt.as_ref() == Some(&receipt(1)));
        assert_eq!(cache.receive_cursors.front().unwrap().0, [2]);
        assert_eq!(cache.receive_cursors.len(), MAX_DISPLACED_RECEIVE_CURSORS);
        let mut entry = resumed.0.lock().unwrap();
        for change in 0..4 {
            let mut candidate = receipt(1);
            match change {
                0 => candidate.pending.push(EventId::new([7; 32])),
                1 => candidate.session_only = true,
                2 => {
                    candidate.session_rechecks =
                        SessionRechecks::RestartPending(vec![EventId::new([7; 32])])
                }
                _ => candidate.cursor.as_mut().unwrap().window = Some((7, 8)),
            }
            entry.receipt = Some(candidate);
            assert!(ReceiveCursor::settled(&entry, 1).is_none());
        }
        drop(entry);
        drop(resumed);
        drop(held);
        cache.clear_receive_repair_leases();
        assert!(cache.receive_cursors.is_empty());
    }

    #[test]
    fn full_publication_queues_reclaim_the_requested_scope_before_retirement() {
        let root = tempfile::tempdir().unwrap();
        let peer = DeviceIdentity::generate();
        let proof = Announce::new_with_account(&peer, &Account::generate(), "Peer", 9);
        let (node, _, _) = crate::node::test_support::node_with_files(
            root.path(),
            DeviceIdentity::generate(),
            Account::generate(),
            &proof,
        );
        let conversation =
            crate::node::conversation::dm_conversation_id(&node.identity.public(), &peer.public());
        let event = crate::eventlog::Event::new(
            &node.identity,
            conversation,
            1,
            vec![],
            1,
            0,
            crate::eventlog::EventKind::Message,
            vec![7; 32],
        );
        let last = (event.id, EventId::new([9; 32]));
        node.log.lock().unwrap().append_durable(event).unwrap();
        let (view, stamp) = {
            let owner = node.sync_store(&peer.public());
            let store = owner.lock().unwrap();
            let view = store.open_history_upload(&conversation).unwrap();
            for _ in 0..64 {
                if store
                    .prepare_history_upload_step(&view, Default::default())
                    .unwrap()
                    .ready
                {
                    break;
                }
            }
            (
                view,
                store.history_sync_stamp(&conversation).unwrap().unwrap(),
            )
        };
        let selection = view.ready_selection_id().unwrap();
        let mut receipt = node.load_mailbox_receipt(b"victim", conversation).unwrap();
        receipt.completed = Some(CompletedUpload {
            local: stamp.clone(),
            directory: None,
            remote: RemoteBinding {
                store_uuid: [1; 16],
                conversation,
                epoch: 1,
                first_seen: Some(1),
            },
            upper: 1,
            revision: 1,
            targets: vec![last],
        });
        let mut cache = UploadCache::default();
        for i in 0..MAX_COMPLETED_PUBLICATIONS {
            cache
                .completed_publications
                .push_back((vec![1, i as u8], receipt.clone()));
        }
        for i in 0..MAX_PUBLICATION_PREFIXES {
            cache.publication_prefixes.push_back((
                vec![2, i as u8],
                PublicationPrefix {
                    pending_dispatch: None,
                    file_dispatch_remote: None,
                    selection,
                    stamp: stamp.clone(),
                    rank: i as i64,
                    last,
                },
            ));
        }
        let now = std::time::Instant::now();
        let mut leases: Vec<_> = (0..MAX_VIEWS)
            .map(|i| {
                cache
                    .acquire(&[i as u8], UploadScope::History, 1, now)
                    .unwrap()
                    .0
            })
            .collect();
        for key in [[1, 0], [2, 0]] {
            assert!(matches!(
                cache.acquire(&key, UploadScope::History, 1, now),
                Err(LeaseBusy::NoSlot)
            ));
        }
        let victim = leases.pop().unwrap();
        {
            let mut entry = victim.0.lock().unwrap();
            entry.history_publication = true;
            entry.complete = true;
            entry.receipt = Some(receipt.clone());
        }
        drop(victim);
        let (lease, _) = cache
            .acquire(&[1, 0], UploadScope::History, 1, now)
            .unwrap();
        assert_eq!(
            cache.completed_publications.len(),
            MAX_COMPLETED_PUBLICATIONS
        );
        assert_eq!(cache.completed_publications.front().unwrap().0, [1, 1]);
        {
            let mut entry = lease.0.lock().unwrap();
            assert!(entry.receipt.as_ref() == Some(&receipt));
            entry.history_publication = true;
            entry.view = Some(Arc::new(view));
            entry.stamp = Some(stamp.clone());
            entry.last = Some(last);
            entry.rank = 42;
            entry.complete = true;
        }
        assert!(
            cache
                .idle_publication(&peer.public(), &stamp, None)
                .is_none(),
            "a completed lease is still in use until the owner releases it"
        );
        {
            let mut entry = lease.0.lock().unwrap();
            assert_eq!(entry.rank, 42);
            assert_eq!(
                entry.view.as_ref().unwrap().ready_selection_id(),
                Some(selection)
            );
            entry.complete = false;
        }
        drop(lease);
        let mut unrelated = selection;
        unrelated[0] ^= 1;
        assert!(
            cache
                .idle_publication(&peer.public(), &stamp, Some(unrelated))
                .is_none()
        );
        assert!(
            cache
                .idle_publication(&node.identity.public(), &stamp, None)
                .is_none()
        );
        let shared = cache
            .idle_publication(&peer.public(), &stamp, Some(selection))
            .unwrap();
        assert_eq!(shared.ready_selection_id(), Some(selection));
        assert!(Arc::ptr_eq(
            &shared,
            cache.entries[&[1, 0][..]]
                .lock()
                .unwrap()
                .view
                .as_ref()
                .unwrap()
        ));
        let (lease, _) = cache
            .acquire(&[2, 0], UploadScope::History, 1, now + UNFINISHED_IDLE)
            .unwrap();
        assert_eq!(cache.publication_prefixes.len(), MAX_PUBLICATION_PREFIXES);
        assert_eq!(cache.publication_prefixes.front().unwrap().0, [2, 1]);
        assert_eq!(cache.publication_prefixes.back().unwrap().1.rank, 42);
        assert_eq!(
            lease
                .0
                .lock()
                .unwrap()
                .displaced_prefix
                .as_ref()
                .unwrap()
                .rank,
            0
        );
        // Cancel before loading the receipt. With all other slots leased,
        // force a second eviction of the still-unopened owner.
        drop(lease);
        let later = now + UNFINISHED_IDLE;
        let (other, _) = cache
            .acquire(&[2, 1], UploadScope::History, 1, later)
            .unwrap();
        assert_eq!(cache.publication_prefixes.len(), MAX_PUBLICATION_PREFIXES);
        drop(other);
        let (again, _) = cache
            .acquire(&[2, 0], UploadScope::History, 1, later)
            .unwrap();
        let entry = again.0.lock().unwrap();
        let prefix = entry.displaced_prefix.as_ref().unwrap();
        assert_eq!(prefix.selection, selection);
        assert_eq!(prefix.rank, 0);
        assert_eq!(prefix.last, last);
    }

    #[test]
    fn file_clear_reports_the_first_changed_component() {
        use crate::storage::work_summary::Activity;
        let prior = RemoteBinding {
            store_uuid: [1; 16],
            conversation: ConversationId::new([2; 32]),
            epoch: 3,
            first_seen: Some(4),
        };
        let mut next = prior.clone();
        let reason = |remote: &RemoteBinding, floor, reset| {
            prior.file_clear_reason((9, 7), remote, floor, reset)
        };
        assert!(matches!(
            reason(&next, (10, 8), false),
            Activity::FileClearCursor
        ));
        assert!(matches!(
            reason(&next, (9, 7), true),
            Activity::FileClearReset
        ));
        assert!(matches!(
            reason(&next, (9, 6), true),
            Activity::FileClearRevision
        ));
        assert!(matches!(
            reason(&next, (8, 6), true),
            Activity::FileClearUpper
        ));
        next.first_seen = None;
        assert!(matches!(
            reason(&next, (0, 0), true),
            Activity::FileClearFirstSeen
        ));
        next.epoch += 1;
        assert!(matches!(
            reason(&next, (0, 0), true),
            Activity::FileClearEpoch
        ));
        next.store_uuid[0] += 1;
        assert!(matches!(
            reason(&next, (0, 0), true),
            Activity::FileClearStore
        ));
    }

    #[test]
    fn pending_dispatch_requires_same_relay_floors_and_order() {
        let mut remote = RemoteBinding {
            store_uuid: [1; 16],
            conversation: ConversationId::new([2; 32]),
            epoch: 3,
            first_seen: Some(4),
        };
        let mut order = crate::eventlog::repository::order::OrderGeneration {
            job: [5; 16],
            source_revision: 7,
            count: 40,
        };
        let mut pending = PendingDispatch {
            prioritized: Some(EventId::new([8; 32])),
            remote: remote.clone(),
            floor: (15, 10),
            dense: Some(DispatchedRanks {
                job: order.job,
                last: 18,
            }),
            sparse: None,
        };
        let resumed = pending.resume(&remote, (16, 11), order).unwrap();
        assert_eq!(resumed.dense.unwrap().last, 18);
        assert_eq!(resumed.prioritized, pending.prioritized);
        assert!(pending.resume(&remote, (14, 11), order).is_none());
        assert!(pending.resume(&remote, (16, 9), order).is_none());
        order.count = 18;
        assert!(pending.resume(&remote, (16, 11), order).is_none());
        order.count = 40;
        order.job = [6; 16];
        assert!(pending.resume(&remote, (16, 11), order).is_none());
        order.job = pending.dense.unwrap().job;
        remote.store_uuid = [7; 16];
        assert!(pending.resume(&remote, (16, 11), order).is_none());

        remote = pending.remote.clone();
        pending.sparse = Some(SparseDispatch {
            job: order.job,
            runs: vec![(20, 22), (24, 32)],
        });
        let resumed = pending.resume(&remote, (15, 10), order).unwrap();
        assert_eq!(resumed.dense.unwrap().last, 18);
        let runs = resumed.sparse.unwrap();
        assert!(runs.contains(22) && !runs.contains(23) && runs.contains(24));
        order.count = 32;
        assert!(pending.resume(&remote, (16, 11), order).is_none());
        order.count = 40;
        pending.dense = None;
        assert!(pending.resume(&remote, (16, 11), order).is_some());
        assert!(pending.resume(&remote, (14, 11), order).is_none());
        assert!(pending.resume(&remote, (16, 9), order).is_none());
        remote.first_seen = Some(5);
        assert!(pending.resume(&remote, (16, 11), order).is_none());
        remote = pending.remote.clone();
        order.job = [6; 16];
        assert!(pending.resume(&remote, (16, 11), order).is_none());
    }

    #[test]
    fn dispatch_rank_watermark_never_crosses_unselected_rows_or_generations() {
        let job = [4; 16];
        let first = DispatchedRanks::extends_page(None, job, -1, 15, 16);
        assert_eq!(first.unwrap().last, 15);
        assert!(DispatchedRanks::extends_page(first, job, 15, 23, 7).is_none());
        assert!(DispatchedRanks::extends_page(first, job, 16, 23, 7).is_none());
        assert!(DispatchedRanks::extends_page(first, [5; 16], 15, 16, 1).is_none());
        assert!(DispatchedRanks::extends_page(None, job, -1, 0, 0).is_none());
        assert_eq!(
            DispatchedRanks::extends_page(first, job, 15, 16, 1)
                .unwrap()
                .last,
            16
        );
    }

    use crate::{
        discovery::Announce,
        identity::{account::Account, device::DeviceIdentity},
    };

    #[tokio::test(start_paused = true)]
    async fn profile_owner_expires_abandoned_repair_at_its_owned_deadline() {
        let directory = tempfile::tempdir().unwrap();
        let proof = Announce::new_with_account(
            &DeviceIdentity::generate(),
            &Account::generate(),
            "peer",
            9,
        );
        let (node, _, _) = crate::node::test_support::node_with_files(
            directory.path(),
            DeviceIdentity::generate(),
            Account::generate(),
            &proof,
        );
        let mut cache = UploadCache::default();
        let (lease, retired) = cache
            .acquire(
                b"expiry",
                UploadScope::History,
                0,
                tokio::time::Instant::now().into_std(),
            )
            .unwrap();
        drop(retired);
        {
            let mut entry = lease.0.lock().unwrap();
            entry.repair_progress = tokio::time::Instant::now().into_std();
            entry.repair_generation = 0;
            entry.repair_lease = Some(node.acquire_profile_compaction_lease().unwrap());
        }
        *node.opaque_upload_cache.lock().unwrap() = cache;
        let (sent, mut idle) = tokio::sync::mpsc::unbounded_channel();
        *node.account_client_test_hook.lock().unwrap() = Some(Arc::new(move |_, phase| {
            if phase == "profile_maintenance_wait" {
                let _ = sent.send(());
            }
        }));
        async fn wait(received: &mut tokio::sync::mpsc::UnboundedReceiver<()>) -> bool {
            let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
            while std::time::Instant::now() < until {
                if received.try_recv().is_ok() {
                    return true;
                }
                tokio::task::yield_now().await;
            }
            false
        }
        let owner = tokio::spawn(node.clone().run_profile_compaction_loop());
        let initial = wait(&mut idle).await;
        tokio::time::advance(std::time::Duration::from_secs(30)).await;
        for _ in 0..32 {
            tokio::task::yield_now().await;
        }
        let protected = node.profile_compaction_leases.lock().unwrap().active == 1;
        tokio::time::advance(std::time::Duration::from_millis(2)).await;
        let expired = wait(&mut idle).await;
        let remaining = node.profile_compaction_leases.lock().unwrap().active;
        node.runtime_work.close();
        owner.abort();
        let _ = owner.await;
        node.runtime_work.drain().await;
        assert!(initial && protected && expired);
        assert_eq!(
            remaining, 0,
            "repair expiration must not wait for300s integrity repair"
        );
    }

    #[test]
    fn file_dispatch_has_a_distinct_publication_priority_key() {
        use crate::storage::work_summary::Activity;
        let source = DeviceIdentity::generate();
        let recipient = DeviceIdentity::generate().public();
        let relay = DeviceIdentity::generate().public();
        let conversation = ConversationId::new([3; 32]);
        let mailbox = || RelayMailbox::new(&source, &recipient, &relay).unwrap();
        let duplex = OpaqueMailboxProgress::new(&relay, &recipient, Some(conversation), mailbox());
        let archive = OpaqueMailboxProgress::new_history_publication(
            &relay,
            &recipient,
            conversation,
            mailbox(),
        );
        let file = OpaqueMailboxProgress::new_file_dispatch(
            &relay,
            &recipient,
            conversation,
            mailbox(),
            None,
        );
        assert_eq!(duplex.mailbox.id(), file.mailbox.id());
        assert_eq!(archive.mailbox.id(), file.mailbox.id());
        let file_key = cache_key(&file).unwrap();
        assert_ne!(file_key, cache_key(&duplex).unwrap());
        assert_ne!(file_key, cache_key(&archive).unwrap());
        assert!(file_key.ends_with(HISTORY_PUBLICATION_KEY_SUFFIX));
        assert!(file_key.len() <= MAX_UNSELECTED_SCOPE_BYTES);
        assert!(matches!(
            file.file_probe_activity(EventId::new([5; 32])),
            Activity::FileGroupProbe
        ));
        let chunks = ConversationId::new([4; 32]);
        let private = |scope| {
            OpaqueMailboxProgress::new_file_dispatch(
                &relay,
                &recipient,
                scope,
                mailbox(),
                Some((chunks, EventId::new([5; 32]))),
            )
        };
        assert!(matches!(
            private(conversation).file_probe_activity(EventId::new([5; 32])),
            Activity::FileDmTargetProbe
        ));
        assert!(matches!(
            private(conversation).file_probe_activity(EventId::new([6; 32])),
            Activity::FileDmPriorProbe
        ));
        assert!(matches!(
            private(chunks).file_probe_activity(EventId::new([6; 32])),
            Activity::FileChunkProbe
        ));
        assert_eq!(file.private_manifest_target(), None);
        let prefix_key = cache_key(&private(conversation)).unwrap();
        assert_ne!(prefix_key, file_key);
        assert!(prefix_key.ends_with(HISTORY_PUBLICATION_KEY_SUFFIX));
        assert!(prefix_key.len() <= MAX_UNSELECTED_SCOPE_BYTES);
        assert_eq!(private(chunks).private_manifest_target(), None);
        assert_eq!(
            private(conversation).private_manifest_target(),
            Some(EventId::new([5; 32]))
        );
    }

    #[test]
    fn lease_pressure_identifies_the_saturated_lane_and_releases_capacity() {
        use crate::storage::work_summary::Activity;
        let now = std::time::Instant::now();
        let mut cache = UploadCache::default();
        let mut receive: Vec<_> = (0..MAX_RECEIVE_OWNERS)
            .map(|i| {
                cache
                    .acquire(&[i as u8], UploadScope::ReceiveOnly, 1, now)
                    .unwrap()
                    .0
            })
            .collect();
        let busy = cache
            .acquire(b"next", UploadScope::ReceiveOnly, 1, now)
            .err()
            .unwrap();
        assert!(matches!(
            busy.activity(UploadScope::ReceiveOnly),
            Activity::LeaseReceiveFull
        ));
        let (history, _) = cache
            .acquire(b"next", UploadScope::History, 1, now)
            .unwrap();
        let active = cache
            .acquire(b"next", UploadScope::History, 1, now)
            .err()
            .unwrap();
        assert!(matches!(
            active.activity(UploadScope::History),
            Activity::LeaseActive
        ));
        drop(receive.pop());
        assert!(
            cache
                .acquire(b"next", UploadScope::ReceiveOnly, 1, now)
                .is_ok()
        );
        drop(history);
    }

    #[test]
    fn retained_cleanup_lease_prevents_early_scope_reuse() {
        let mut cache = UploadCache::default();
        let now = std::time::Instant::now();
        let (caller, retired) = cache
            .acquire(b"owned", UploadScope::History, 1, now)
            .unwrap();
        assert!(retired.is_none());
        let cleanup = caller.retain();
        drop(caller);
        assert!(matches!(
            cache.acquire(b"owned", UploadScope::History, 1, now),
            Err(LeaseBusy::Active)
        ));
        drop(cleanup);
        let (resumed, retired) = cache
            .acquire(b"owned", UploadScope::History, 1, now)
            .unwrap();
        assert!(retired.is_none());
        drop(resumed);
    }

    #[test]
    fn upload_maintenance_does_not_wait_for_a_held_entry_owner() {
        for (stale_only, scope) in [
            (false, UploadScope::History),
            (true, UploadScope::History),
            (false, UploadScope::ReceiveOnly),
            (true, UploadScope::ReceiveOnly),
        ] {
            let now = std::time::Instant::now();
            let mut cache = UploadCache::default();
            let (lease, retired) = cache.acquire(b"held", scope, 0, now).unwrap();
            assert!(retired.is_none());
            let held = lease.0.clone();
            drop(lease);
            let cache = Arc::new(Mutex::new(cache));
            let (entered, entered_rx) = std::sync::mpsc::channel();
            let (release, release_rx) = std::sync::mpsc::channel();
            let holder = std::thread::spawn(move || {
                let _entry = held.lock().unwrap();
                entered.send(()).unwrap();
                let _ = release_rx.recv_timeout(std::time::Duration::from_secs(10));
            });
            entered_rx
                .recv_timeout(std::time::Duration::from_secs(2))
                .unwrap();
            let (finished, finished_rx) = std::sync::mpsc::channel();
            let worker_cache = cache.clone();
            let worker = std::thread::spawn(move || {
                let mut cache = worker_cache.lock().unwrap();
                if stale_only {
                    cache.clear_stale_receive_repair_leases(1);
                } else {
                    cache.clear_receive_repair_leases();
                }
                let _ = finished.send(());
            });
            let completed = finished_rx.recv_timeout(std::time::Duration::from_secs(2));
            let _ = release.send(());
            holder.join().unwrap();
            worker.join().unwrap();
            assert!(
                completed.is_ok(),
                "maintenance waited on a held entry (stale_only={stale_only}, scope={scope:?})"
            );
            // The skipped entry remains available for a later cleanup pass.
            let mut cache = cache.lock().unwrap();
            cache.clear_stale_receive_repair_leases(1);
            cache.clear_receive_repair_leases();
        }
    }

    #[test]
    fn upload_admission_does_not_wait_for_an_unrelated_entry_owner() {
        for (same_key, scope) in [
            (true, UploadScope::History),
            (false, UploadScope::History),
            (true, UploadScope::ReceiveOnly),
            (false, UploadScope::ReceiveOnly),
        ] {
            let now = std::time::Instant::now();
            let mut cache = UploadCache::default();
            let limit = match scope {
                UploadScope::History => MAX_VIEWS,
                UploadScope::ReceiveOnly => MAX_RECEIVE_OWNERS,
            };
            for key in 0..limit as u8 {
                let (lease, retired) = cache.acquire(&[key], scope, 0, now).unwrap();
                assert!(retired.is_none());
                drop(lease);
            }
            let held = match scope {
                UploadScope::History => &cache.entries,
                UploadScope::ReceiveOnly => &cache.receive_entries,
            }
            .get([0u8].as_slice())
            .unwrap()
            .clone();
            let cache = Arc::new(Mutex::new(cache));
            let (entered, entered_rx) = std::sync::mpsc::channel();
            let (release, release_rx) = std::sync::mpsc::channel();
            let holder_entry = held.clone();
            let holder = std::thread::spawn(move || {
                let _guard = holder_entry.lock().unwrap();
                entered.send(()).unwrap();
                // Independent escape hatch also releases the fixture if its
                // observer unwinds before sending the normal release signal.
                let _ = release_rx.recv_timeout(std::time::Duration::from_secs(10));
            });
            entered_rx
                .recv_timeout(std::time::Duration::from_secs(2))
                .expect("entry holder did not become active");
            let (finished, finished_rx) = std::sync::mpsc::channel();
            let worker_cache = cache.clone();
            let worker = std::thread::spawn(move || {
                let key: &[u8] = if same_key { &[0] } else { b"fifth" };
                let result = { worker_cache.lock().unwrap().acquire(key, scope, 0, now) };
                let valid = match result {
                    Err(LeaseBusy::Locked) => same_key,
                    Ok((lease, retired)) => {
                        let valid = !same_key
                            && retired
                                .as_ref()
                                .is_some_and(|owner| !Arc::ptr_eq(owner, &held));
                        // Any removed SQL owner drops after the global guard.
                        drop(lease);
                        drop(retired);
                        valid
                    }
                    Err(_) => false,
                };
                let _ = finished.send(valid);
            });
            let completed = finished_rx.recv_timeout(std::time::Duration::from_secs(2));
            // Release before asserting or joining: baseline acquire blocks on
            // this actual entry mutex while retaining the global cache guard.
            let _ = release.send(());
            holder.join().unwrap();
            worker.join().unwrap();
            assert!(
                completed.is_ok(),
                "admission waited for a held entry owner (same_key={same_key}, scope={scope:?})"
            );
            assert!(
                completed.unwrap(),
                "held same-key work must defer; fifth scope must use another eligible owner"
            );
        }
    }

    #[test]
    fn unfinished_upload_admission_bounds_busy_stalled_and_changed_generation_work() {
        let root = tempfile::tempdir().unwrap();
        let peer = DeviceIdentity::generate();
        let proof = Announce::new_with_account(&peer, &Account::generate(), "Peer", 9);
        let (node, _, _) = crate::node::test_support::node_with_files(
            root.path(),
            DeviceIdentity::generate(),
            Account::generate(),
            &proof,
        );
        let conversation =
            crate::node::conversation::dm_conversation_id(&node.identity.public(), &peer.public());
        node.log
            .lock()
            .unwrap()
            .append_durable(crate::eventlog::Event::new(
                &node.identity,
                conversation,
                1,
                vec![],
                1,
                0,
                crate::eventlog::EventKind::Message,
                vec![7; 32],
            ))
            .unwrap();
        let now = std::time::Instant::now();
        let generation = node.privacy.generation.load(Ordering::Acquire);
        let pending = || {
            let mut cache = UploadCache::default();
            for key in 0..MAX_VIEWS as u8 {
                let (lease, retired) = cache
                    .acquire(&[key], UploadScope::History, generation, now)
                    .unwrap();
                assert!(retired.is_none());
                lease.0.lock().unwrap().view = Some(Arc::new(
                    node.sync_store(&peer.public())
                        .lock()
                        .unwrap()
                        .open_history_upload(&conversation)
                        .unwrap(),
                ));
                drop(lease);
            }
            cache
        };
        let mut cache = pending();
        assert!(matches!(
            cache.acquire(b"fifth", UploadScope::History, generation, now),
            Err(LeaseBusy::NoSlot)
        ));
        // Acquiring and validating an idle owner does not renew actual progress.
        let later = now + std::time::Duration::from_secs(29);
        let (lease, retired) = cache
            .acquire(&[0], UploadScope::History, generation, later)
            .unwrap();
        assert!(retired.is_none());
        lease
            .0
            .lock()
            .unwrap()
            .note_progress(false, generation, later);
        assert_eq!(lease.0.lock().unwrap().progress_at, now);
        drop(lease);
        let (lease, retired) = cache
            .acquire(
                b"fifth",
                UploadScope::History,
                generation,
                now + UNFINISHED_IDLE,
            )
            .unwrap();
        assert!(
            retired.is_some(),
            "stalled unfinished work must be reclaimable at its deadline"
        );
        assert_eq!(cache.entries.len(), MAX_VIEWS);
        drop(lease);
        drop(retired);

        let mut cache = pending();
        let mut held = Vec::new();
        for key in 0..MAX_VIEWS as u8 {
            let (lease, retired) = cache
                .acquire(&[key], UploadScope::History, generation, now)
                .unwrap();
            assert!(retired.is_none());
            held.push(lease);
        }
        assert!(
            matches!(
                cache.acquire(
                    b"fifth",
                    UploadScope::History,
                    generation + 1,
                    now + UNFINISHED_IDLE
                ),
                Err(LeaseBusy::NoSlot)
            ),
            "busy leases cannot be reclaimed even when stale or expired"
        );
        drop(held);
        let (lease, retired) = cache
            .acquire(b"fifth", UploadScope::History, generation + 1, now)
            .unwrap();
        assert!(
            retired.is_some(),
            "changed privacy generation releases idle obsolete work"
        );
        drop(lease);
        drop(retired);

        let mut cache = pending();
        // A completed view is preferred even over older expired pending work.
        cache
            .entries
            .get([3u8].as_slice())
            .unwrap()
            .lock()
            .unwrap()
            .complete = true;
        let (lease, retired) = cache
            .acquire(
                b"fifth",
                UploadScope::History,
                generation,
                now + UNFINISHED_IDLE,
            )
            .unwrap();
        assert!(retired.as_ref().unwrap().lock().unwrap().complete);
        assert!(!cache.entries.contains_key([3u8].as_slice()));
        drop(lease);
        drop(retired);

        let mut cache = pending();
        {
            let mut entry = cache.entries.get([0u8].as_slice()).unwrap().lock().unwrap();
            entry.note_progress(true, generation, later);
            assert_eq!(entry.progress_at, later);
        }
        let (lease, retired) = cache
            .acquire(
                b"fifth",
                UploadScope::History,
                generation,
                now + UNFINISHED_IDLE,
            )
            .unwrap();
        assert!(retired.is_some());
        assert!(
            cache.entries.contains_key([0u8].as_slice()),
            "measured work or a zero-work phase transition protects productive unfinished work"
        );
        drop(lease);
        drop(retired);
    }
}
