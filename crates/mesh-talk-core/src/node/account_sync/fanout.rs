//! Bounded public fanout scheduling; durable work remains in the source journal.
use crate::{
    eventlog::{ConversationId, EventId},
    identity::device::PublicIdentity,
    node::{
        Node,
        channel::checkpoint::ChannelSource,
        channels::{ControlReplayTargets, FanoutProgress},
        opaque_relay::ControlHistoryBudget,
    },
};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
};

pub(super) const CAPACITY: usize = 128;
pub(super) const WORKERS: usize = 2;
const REFILL_BATCH: usize = CAPACITY / 4;

// A budget can interrupt a single traversal more than once. Rotation alone
// would put the completed recipients back at the end on every retry.
#[derive(Clone, Copy, PartialEq, Eq)]
struct RelayScope {
    source: ChannelSource,
    confirm: Option<EventId>,
    recipients: [u8; 32],
    policy: [u64; 3],
}

impl RelayScope {
    fn ordered_keys(targets: &[PublicIdentity]) -> [u8; 32] {
        use sha2::{Digest, Sha256};
        let mut hash = Sha256::new();
        for peer in targets {
            hash.update(peer.ed25519_pub);
            hash.update(peer.x25519_pub);
        }
        hash.finalize().into()
    }
}

#[derive(Clone, Copy)]
struct RelaySuffix {
    scope: RelayScope,
    remaining: usize,
    expires: tokio::time::Instant,
}

#[derive(Default)]
struct RelayCursor {
    first: usize,
    suffix: Option<RelaySuffix>,
}

// A worker owns one traversal. Only its joined, budget-interrupted result
// can hand the unused suffix back to the queue. No receipt or permission
// survives in this cursor.
pub(in crate::node) struct AccountRelayTurn {
    sequence: u64,
    prior: Option<RelaySuffix>,
    current: OnceLock<RelaySuffix>,
    invalid: AtomicBool,
}

impl AccountRelayTurn {
    const LIFETIME: std::time::Duration = std::time::Duration::from_secs(300);

    // The sibling worker can consume the window before this attempt even
    // opens a stream. Preserve the cursor without consulting storage or
    // using it to skip anything. Its next use still needs a full match.
    pub(in crate::node) fn suspend(&self) {
        if let Some(prior) = self.prior
            && self.current.set(prior).is_err()
        {
            self.invalidate();
        }
    }

    pub(in crate::node) fn remaining(
        &self,
        node: &Node,
        group: ConversationId,
        confirm: Option<EventId>,
        targets: &[PublicIdentity],
    ) -> Option<usize> {
        if targets.len() <= 1
            || self.invalid.load(Ordering::Acquire)
            || node.account_group_fanout_sequence(group) != Some(self.sequence)
        {
            return None;
        }
        // Release the journal before checking the published projection.
        // An unavailable projection only disables the scheduling shortcut.
        let scope = RelayScope {
            source: node.channel_checkpoints.source_binding(group).ok()??,
            confirm,
            recipients: RelayScope::ordered_keys(targets),
            policy: [
                node.privacy.generation.load(Ordering::SeqCst),
                node.privacy.projection_revision.load(Ordering::SeqCst),
                node.bridge_generation.load(Ordering::SeqCst),
            ],
        };
        self.bind(scope, targets.len())
    }

    fn bind(&self, scope: RelayScope, count: usize) -> Option<usize> {
        let now = tokio::time::Instant::now();
        let page = self
            .prior
            .filter(|prior| {
                prior.scope == scope && now < prior.expires && (1..count).contains(&prior.remaining)
            })
            .unwrap_or(RelaySuffix {
                scope,
                remaining: count,
                expires: now + Self::LIFETIME,
            });
        if self.current.set(page).is_err() {
            self.invalidate();
            return None;
        }
        // Source replacement and route wakes can race the projection read.
        (!self.invalid.load(Ordering::Acquire)).then_some(page.remaining)
    }

    pub(in crate::node) fn invalidate(&self) {
        self.invalid.store(true, Ordering::Release);
    }

    fn interrupted(&self, completed: usize) -> Option<RelaySuffix> {
        let mut page = *self.current.get()?;
        if self.invalid.load(Ordering::Acquire) || tokio::time::Instant::now() >= page.expires {
            return None;
        }
        page.remaining = page.remaining.checked_sub(completed)?;
        (page.remaining != 0).then_some(page)
    }
}

#[derive(Default)]
struct ActiveFanout {
    refreshed: bool,
    route_retry: Option<tokio::time::Instant>,
    recovery: Option<Arc<ControlReplayTargets>>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct FanoutRetry {
    at: tokio::time::Instant,
    failure_seconds: u64,
    waiting_for_history: bool,
}

impl FanoutRetry {
    fn deadline(self, shared_release: Option<tokio::time::Instant>) -> tokio::time::Instant {
        // Another group can consume the next window before this turn is
        // admitted. Only a retry parked by history has that dependency.
        if self.waiting_for_history
            && let Some(release) = shared_release
        {
            return self.at.max(release);
        }
        self.at
    }
}

/// Only the source journal's bounded group index supplies observations. Remembered
/// sequences therefore have at most its 100,000 distinct source groups. No event
/// bodies, transmission confirmations or additional durable jobs live here.
#[derive(Default)]
pub(super) struct FanoutQueue {
    // Both workers draw from the same rolling window, including after a
    // route wake or a new journal revision. Only pending groups need a turn.
    history: ControlHistoryBudget,
    relay_start: HashMap<ConversationId, RelayCursor>,
    queued: VecDeque<ConversationId>,
    // Only an unfinished or interrupted journal page needs another local scan.
    // Retrying a known revision is owned by the queue's existing deadlines.
    refill: bool,
    // When a worker overflows before the current pass reaches its end,
    // let the unread suffix run first. Keep only the earliest return point.
    revisit_after: Option<u64>,
    // Let the journal compete for one slot after a whole queue of retries
    // without a fresh admission. No per-group fairness state is needed.
    consecutive_deferrals: usize,
    active: HashMap<ConversationId, ActiveFanout>,
    route_after: HashMap<ConversationId, tokio::time::Instant>,
    seen: HashMap<ConversationId, u64>,
    retry_at: HashMap<ConversationId, FanoutRetry>,
}

/// Roster observations include heartbeats. Only new full identities or changed
/// endpoint sets release retry cooldowns; timestamps and names grant no credit.
type RouteIdentity = ([u8; 32], [u8; 32]);
type RouteValue = (Vec<std::net::SocketAddr>, Option<String>, bool);
type RouteObservation = (RouteValue, Option<std::time::Instant>);

#[derive(Default)]
pub(super) struct FanoutRoutes {
    known: HashMap<RouteIdentity, RouteObservation>,
}
#[derive(Default)]
pub(super) struct FanoutChanges {
    pub(super) affected: HashSet<RouteIdentity>,
    // A lease can lapse and recover between two apparently online snapshots.
    pub(super) recovered: bool,
}

impl FanoutRoutes {
    pub(super) fn observe(
        &mut self,
        peers: impl Iterator<Item = (RouteIdentity, RouteObservation)>,
        now: std::time::Instant,
    ) -> FanoutChanges {
        let mut current = HashMap::with_capacity(self.known.len());
        let mut changes = FanoutChanges::default();
        for (identity, ((mut routes, account, post_office), deadline)) in peers {
            routes.sort_unstable();
            routes.dedup();
            let value = (routes, account, post_office);
            let prior = self.known.get(&identity);
            let recovered = prior.is_some_and(|old| {
                old.1.is_none_or(|at| at <= now) && deadline.is_some_and(|at| at > now)
            });
            changes.recovered |= recovered;
            if recovered || prior.is_none_or(|old| old.0 != value) {
                changes.affected.insert(identity);
            }
            current.insert(identity, (value, deadline));
        }
        self.known = current;
        changes
    }
}

impl FanoutQueue {
    pub(super) fn new() -> Self {
        Self {
            history: ControlHistoryBudget::background(),
            ..Default::default()
        }
    }

    fn ready_index(&self) -> Option<usize> {
        if self.queued.is_empty() {
            return None;
        }
        let now = tokio::time::Instant::now();
        let release = self.history.resume_at();
        self.queued.iter().position(|group| {
            self.retry_at
                .get(group)
                .is_none_or(|retry| retry.deadline(release) <= now)
        })
    }

    fn can_refill_early(&self) -> bool {
        // Starting the borrowed group moves it from queued to active.
        // It does not release the loan while the other worker can return.
        self.queued.len() < CAPACITY
            && self.queued.len() + self.active.len() <= CAPACITY
            && (self.consecutive_deferrals >= CAPACITY || self.ready_index().is_none())
    }

    fn page_limit(&self) -> usize {
        // Starting a worker only lends its position to the worker. Filling
        // it immediately can evict the same revision when a retry comes back.
        let reserved = CAPACITY - self.active.len();
        if self.queued.len() == reserved && self.can_refill_early() {
            // Avoid starving unseen groups behind a stalled queue. Allow one
            // new group under the existing durable overflow protocol.
            return self.queued.len() + 1;
        }
        reserved
    }

    pub(super) fn needs_refill(&self) -> bool {
        // Coalesce maintenance only for a known backlog. Independent source
        // notifications still read a page and admit freshly affected groups.
        self.refill
            && (self.queued.len() + self.active.len() <= CAPACITY - REFILL_BATCH
                || self.can_refill_early())
    }

    pub(super) fn observe_page(
        &mut self,
        cursor: &mut u64,
        started_after: u64,
        page: Vec<(u64, ConversationId)>,
        more: bool,
        affected: Vec<(ConversationId, u64)>,
    ) {
        // A worker may have returned overflow to an earlier durable row
        // during this scan. Never consume that rewind with a stale snapshot.
        let mut advance = *cursor == started_after;
        self.refill = !advance || more;
        let limit = self.page_limit();
        for (sequence, group) in page {
            if !self.observe_with_limit(group, sequence, limit) {
                // Keep the cursor before this gap, but a later revision in
                // this bounded page can refresh a waiting or active group
                // in place without needing a free slot.
                advance = false;
            }
            if advance {
                *cursor = sequence;
            }
        }
        for (group, sequence) in affected {
            if !self.observe(group, sequence) {
                *cursor = (*cursor).min(sequence.saturating_sub(1));
            }
        }
        if !self.refill
            && let Some(after) = self.revisit_after.take()
        {
            *cursor = (*cursor).min(after);
            self.refill = true;
        }
    }

    /// False leaves this new revision unobserved so the durable cursor retries it.
    pub(super) fn observe(&mut self, group: ConversationId, sequence: u64) -> bool {
        // A fresh effect can use the same extra slot without waiting for
        // stalled retries, but cannot add a second loan.
        let limit = CAPACITY - self.active.len().saturating_sub(1);
        self.observe_with_limit(group, sequence, limit)
    }

    fn observe_with_limit(&mut self, group: ConversationId, sequence: u64, limit: usize) -> bool {
        let known = self.seen.get(&group);
        if known.is_some_and(|known| *known >= sequence) {
            return true;
        }
        if let Some(refresh) = self.active.get_mut(&group) {
            refresh.refreshed = true;
            if let Some(turn) = &refresh.recovery {
                turn.invalidate_account_suffix();
            }
        } else if known.is_none() || !self.queued.contains(&group) {
            if self.queued.len() >= limit {
                self.refill = true;
                return false;
            }
            self.queued.push_back(group);
            self.consecutive_deferrals = 0;
        }
        self.retry_at.remove(&group);
        self.relay_start.remove(&group);
        self.route_after.remove(&group);
        self.seen.insert(group, sequence);
        true
    }

    pub(super) fn start_next(&mut self) -> Option<ConversationId> {
        if self.active.len() >= WORKERS {
            return None;
        }
        let index = self.ready_index()?;
        let group = self.queued.remove(index)?;
        self.active.insert(group, ActiveFanout::default());
        Some(group)
    }

    pub(super) fn recovery_targets(&mut self, group: ConversationId) -> Arc<ControlReplayTargets> {
        let active = self.active.get_mut(&group).expect("active account fanout");
        let invalid = active.refreshed || active.route_retry.is_some();
        active
            .recovery
            .get_or_insert_with(|| {
                let cursor = self.relay_start.remove(&group).unwrap_or_default();
                let mut turn = ControlReplayTargets::account_turn(&self.history, cursor.first);
                if let Some(&sequence) = self.seen.get(&group) {
                    turn.account = Some(Box::new(AccountRelayTurn {
                        sequence,
                        prior: cursor.suffix,
                        current: OnceLock::new(),
                        invalid: AtomicBool::new(invalid),
                    }));
                }
                Arc::new(turn)
            })
            .clone()
    }

    /// Keep the observed revision pending after local admission backpressure.
    /// Overflow returns ownership to the existing durable journal cursor.
    #[cfg(test)]
    pub(super) fn defer(&mut self, group: ConversationId) -> bool {
        self.defer_progress(group, FanoutProgress::Deferred)
    }

    pub(super) fn defer_progress(
        &mut self,
        group: ConversationId,
        progress: FanoutProgress,
    ) -> bool {
        let active = self.active.remove(&group).unwrap_or_default();
        if self.queued.len() >= CAPACITY {
            let observed = self.seen.remove(&group);
            self.relay_start.remove(&group);
            self.route_after.remove(&group);
            self.retry_at.remove(&group);
            // Immediate rewinds can give the same borrowed group every
            // turn. Its observed sequence also covers any newer revision.
            if self.refill
                && let Some(sequence) = observed
            {
                let after = sequence.saturating_sub(1);
                self.revisit_after = Some(self.revisit_after.map_or(after, |old| old.min(after)));
                return true;
            }
            self.refill = true;
            return false;
        }
        self.queued.push_back(group);
        self.consecutive_deferrals = (self.consecutive_deferrals + 1).min(CAPACITY);
        // Keep failure history only while this exact revision is pending.
        // A newer revision or semantic route wake during the worker wins over
        // the old completion and must not inherit its cooldown.
        if !active.refreshed {
            let previous = self
                .retry_at
                .get(&group)
                .map_or(0, |retry| retry.failure_seconds);
            if let Some(turn) = active.recovery {
                let mut cursor = RelayCursor {
                    first: turn
                        .next_account_relay()
                        .unwrap_or_else(|| turn.account_relay_start()),
                    suffix: None,
                };
                // A local reservation refusal is neither peer failure nor a
                // 500 ms continuation. A new live effect still wakes immediately.
                if progress == FanoutProgress::Deferred
                    && let Some(at) = turn.history.refused_at()
                {
                    if active.route_retry.is_none()
                        && let Some(account) = turn.account.as_deref()
                    {
                        cursor.suffix = account.interrupted(turn.completed_relays());
                    }
                    self.relay_start.insert(group, cursor);
                    self.retry_at.insert(
                        group,
                        FanoutRetry {
                            at: active.route_retry.map_or(at, |route| route.min(at)),
                            failure_seconds: previous,
                            waiting_for_history: active.route_retry.is_none()
                                && turn.history.waiting_for_history(),
                        },
                    );
                    return true;
                }
                self.relay_start.insert(group, cursor);
            }
            let (delay, seconds) = match progress {
                FanoutProgress::More => (std::time::Duration::from_millis(500), previous),
                FanoutProgress::Limited => (std::time::Duration::from_secs(300), previous),
                _ => {
                    let seconds = (previous * 2).clamp(1, 300);
                    (std::time::Duration::from_secs(seconds), seconds)
                }
            };
            let deadline = tokio::time::Instant::now() + delay;
            let deadline = active
                .route_retry
                .map_or(deadline, |route| route.min(deadline));
            self.retry_at.insert(
                group,
                FanoutRetry {
                    at: deadline,
                    failure_seconds: seconds,
                    waiting_for_history: false,
                },
            );
        }
        true
    }

    pub(super) fn next_retry(&self) -> Option<tokio::time::Instant> {
        if self.queued.is_empty() || self.active.len() >= WORKERS {
            return None;
        }
        let release = self.history.resume_at();
        self.queued
            .iter()
            .filter_map(|group| {
                self.retry_at
                    .get(group)
                    .map(|retry| retry.deadline(release))
            })
            .min()
    }

    /// Coalesced semantic dependency changes release pending work, including
    /// one follow-up when a now-obsolete round is still owned by its worker.
    pub(super) fn wake_pending(&mut self) {
        self.route_after.clear();
        self.retry_at.clear();
        for cursor in self.relay_start.values_mut() {
            cursor.suffix = None;
        }
        for active in self.active.values_mut() {
            active.refreshed = true;
            if let Some(turn) = &active.recovery {
                turn.invalidate_account_suffix();
            }
        }
    }

    pub(super) fn wake_pending_for(&mut self, mut affected: impl FnMut(ConversationId) -> bool) {
        let now = tokio::time::Instant::now();
        // First contact is prompt. Route churn cannot erase learned failure
        // delays. Further changes share one deadline per pending journal group.
        let mut route_deadline = |group| {
            let next = self.route_after.entry(group).or_insert(now);
            if *next <= now {
                *next = now + super::super::channels::CHANNEL_RECOVERY_MAX_INTERVAL;
                now
            } else {
                *next
            }
        };
        let release = self.history.resume_at();
        for group in &self.queued {
            if let Some(retry) = self.retry_at.get_mut(group)
                && affected(*group)
            {
                if let Some(cursor) = self.relay_start.get_mut(group) {
                    cursor.suffix = None;
                }
                retry.at = retry.deadline(release).min(route_deadline(*group));
                retry.waiting_for_history = false;
            }
        }
        for (group, active) in &mut self.active {
            if !active.refreshed && affected(*group) {
                if let Some(turn) = &active.recovery {
                    turn.invalidate_account_suffix();
                }
                let due = route_deadline(*group);
                active.route_retry = Some(active.route_retry.map_or(due, |old| old.min(due)));
            }
        }
    }

    /// A newer committed effect during an active round needs one follow-up.
    /// Forget its observation so the caller can requeue the journal's latest row.
    pub(super) fn finished(&mut self, group: ConversationId) -> bool {
        self.retry_at.remove(&group);
        self.relay_start.remove(&group);
        let active = self.active.remove(&group).unwrap_or_default();
        if !active.refreshed
            && let Some(due) = active.route_retry
            && self.queued.len() < CAPACITY
        {
            self.queued.push_back(group);
            self.retry_at.insert(
                group,
                FanoutRetry {
                    at: due,
                    failure_seconds: 0,
                    waiting_for_history: false,
                },
            );
            return false;
        }
        self.route_after.remove(&group);
        if active.refreshed || active.route_retry.is_some() {
            self.seen.remove(&group);
            true
        } else {
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn group(index: usize) -> ConversationId {
        let mut bytes = [0; 32];
        bytes[..8].copy_from_slice(&(index as u64).to_be_bytes());
        ConversationId::new(bytes)
    }

    #[tokio::test(start_paused = true)]
    async fn account_fanout_held_history_keeps_one_local_deadline_until_new_work() {
        let mut queue = FanoutQueue::new();
        let held = group(1);
        assert!(queue.observe(held, 1));
        assert_eq!(queue.start_next(), Some(held));
        let turn = queue.recovery_targets(held);
        turn.history.refuse_held_history_for_test();
        let shared = turn.history.resume_at().unwrap();
        let retry = shared + ControlHistoryBudget::WINDOW;
        assert!(queue.defer(held));
        assert_eq!(queue.next_retry(), Some(retry));
        tokio::time::sleep_until(shared).await;
        assert_eq!(queue.start_next(), None);
        assert!(queue.observe(group(2), 1));
        assert_eq!(queue.start_next(), Some(group(2)));
        assert!(!queue.recovery_targets(group(2)).history.blocked());
        assert!(!queue.finished(group(2)));
        assert_eq!(queue.next_retry(), Some(retry));
        assert!(queue.observe(held, 2));
        assert_eq!(queue.start_next(), Some(held));
        assert!(!queue.recovery_targets(held).history.blocked());
        assert!(!queue.finished(held));
        assert_eq!(queue.next_retry(), None);
    }

    #[tokio::test(start_paused = true)]
    async fn account_fanout_direct_retry_survives_a_second_history_refusal() {
        let mut queue = FanoutQueue::new();
        let mixed = group(1);
        assert!(queue.observe(mixed, 1));
        assert_eq!(queue.start_next(), Some(mixed));
        let turn = queue.recovery_targets(mixed);
        turn.history.exhaust_selection_for_test();
        turn.history.keep_ordinary_retry();
        let first = turn.history.refused_at().unwrap();
        assert!(queue.defer(mixed));
        assert_eq!(queue.next_retry(), Some(first));
        tokio::time::sleep_until(first).await;
        queue.history.new_attempt().exhaust_selection_for_test();
        assert_eq!(queue.next_retry(), Some(first));
        assert_eq!(queue.start_next(), Some(mixed));
        let retry = queue.recovery_targets(mixed);
        assert!(
            retry.history.blocked(),
            "direct work cannot bypass relay admission"
        );
        assert!(queue.defer(mixed));
        assert_eq!(queue.start_next(), None, "only history remains");
    }

    #[tokio::test(start_paused = true)]
    async fn account_fanout_parked_groups_follow_the_shared_history_deadline() {
        let mut queue = FanoutQueue::new();
        // Everyone has already tried direct delivery and reached history.
        for index in 0..CAPACITY {
            let id = group(index);
            assert!(queue.observe(id, 1));
            assert_eq!(queue.start_next(), Some(id));
            let turn = queue.recovery_targets(id);
            if index == 0 {
                turn.history.exhaust_selection_for_test();
            }
            assert!(turn.history.blocked());
            assert!(queue.defer(id));
        }
        tokio::time::sleep_until(queue.next_retry().unwrap()).await;
        // One worker consumes the next window before its peers are admitted.
        let first = queue.start_next().unwrap();
        assert_eq!(first, group(0));
        let turn = queue.recovery_targets(first);
        turn.history.exhaust_selection_for_test();
        let release = turn.history.resume_at().unwrap();
        assert!(queue.defer(first));
        assert_eq!(
            queue.next_retry(),
            Some(release),
            "stale deadlines must not spin the account loop"
        );
        let mut redundant = 0;
        while let Some(id) = queue.start_next() {
            assert!(queue.recovery_targets(id).history.blocked());
            assert!(queue.defer(id));
            redundant += 1;
            assert!(redundant <= CAPACITY);
        }
        assert_eq!(redundant, 0, "workers started with history already blocked");
        assert_eq!(queue.next_retry(), Some(release));

        // A changed route or a newer journal revision can make useful direct
        // progress. Neither grants permission to exceed the shared allowance.
        queue.wake_pending_for(|id| id == group(2));
        assert_eq!(queue.start_next(), Some(group(2)));
        assert!(queue.recovery_targets(group(2)).history.blocked());
        assert!(queue.defer(group(2)));
        queue.wake_pending_for(|id| id == group(2));
        assert_eq!(
            queue.start_next(),
            None,
            "roster churn must respect the cooldown"
        );
        assert!(queue.observe(group(3), 2));
        assert_eq!(queue.start_next(), Some(group(3)));
        assert!(!queue.finished(group(3)));
        assert_eq!(queue.start_next(), None);
        assert_eq!(queue.next_retry(), Some(release));
        tokio::time::sleep_until(release).await;
        assert_eq!(queue.start_next(), Some(group(1)));
    }

    #[tokio::test(start_paused = true)]
    async fn account_fanout_retirement_does_not_rescan_a_settled_journal() {
        let mut queue = FanoutQueue::new();
        let mut cursor = 0;
        queue.observe_page(&mut cursor, 0, vec![(1, group(1))], false, vec![]);
        for progress in [
            FanoutProgress::More,
            FanoutProgress::Limited,
            FanoutProgress::Deferred,
            FanoutProgress::Deferred,
        ] {
            assert_eq!(queue.start_next(), Some(group(1)));
            if progress == FanoutProgress::Deferred {
                queue
                    .recovery_targets(group(1))
                    .history
                    .exhaust_selection_for_test();
            }
            assert!(queue.defer_progress(group(1), progress));
            assert!(!queue.needs_refill());
            tokio::time::sleep_until(queue.next_retry().unwrap()).await;
        }
        assert_eq!(queue.start_next(), Some(group(1)));
        assert!(!queue.finished(group(1)));
        assert!(!queue.needs_refill());
        assert!(queue.next_retry().is_none());
        // The next journal notification can still enqueue the same group.
        queue.observe_page(&mut cursor, 1, vec![(2, group(1))], false, vec![]);
        assert_eq!(queue.start_next(), Some(group(1)));
        assert_eq!(cursor, 2);
    }

    #[test]
    fn account_fanout_refill_tracks_unread_pages_and_overflow_only_while_admissible() {
        let mut queue = FanoutQueue::new();
        let mut cursor = 0;
        let full = || (1..=CAPACITY).map(|i| (i as u64, group(i))).collect();
        queue.observe_page(&mut cursor, 0, full(), true, vec![]);
        assert!(!queue.needs_refill(), "no room for the next page");
        assert_eq!(queue.start_next(), Some(group(1)));
        assert_eq!(queue.start_next(), Some(group(2)));
        assert!(!queue.needs_refill(), "reserve both workers' positions");
        let after = cursor;
        queue.observe_page(
            &mut cursor,
            after,
            vec![(after + 1, group(0))],
            false,
            vec![],
        );
        assert_eq!(cursor, after, "a competing scan must honor reservations");
        assert!(queue.defer(group(1)));
        assert!(!queue.needs_refill());
        assert!(!queue.finished(group(2)));
        for index in 3..=REFILL_BATCH + 1 {
            assert!(!queue.needs_refill(), "batch ordinary capacity changes");
            let next = queue.start_next().unwrap();
            assert_eq!(next, group(index));
            assert!(!queue.finished(next));
        }
        assert!(queue.needs_refill());
        queue.observe_page(
            &mut cursor,
            after,
            vec![(after + 1, group(0))],
            false,
            vec![],
        );
        assert!(!queue.needs_refill());
        assert_eq!(cursor, after + 1);
    }

    #[tokio::test(start_paused = true)]
    async fn journal_refill_cannot_starve_behind_unfinished_groups() {
        for all_cooling in [false, true] {
            let mut queue = FanoutQueue::new();
            let mut cursor = 0;
            let page = (1..=CAPACITY).map(|i| (i as u64, group(i))).collect();
            queue.observe_page(&mut cursor, 0, page, true, vec![]);
            for index in 1..=CAPACITY {
                assert_eq!(queue.start_next(), Some(group(index)));
                if all_cooling && index == CAPACITY {
                    break;
                }
                assert!(!queue.needs_refill());
                assert!(queue.defer(group(index)));
                if !all_cooling {
                    tokio::time::advance(std::time::Duration::from_secs(1)).await;
                }
            }
            if !all_cooling {
                assert_eq!(queue.start_next(), Some(group(1)));
            }
            assert!(queue.needs_refill());
            let after = cursor;
            queue.observe_page(
                &mut cursor,
                after,
                vec![(after + 1, group(0)), (after + 2, group(CAPACITY + 1))],
                false,
                vec![],
            );
            assert_eq!(cursor, after + 1);
            assert!(queue.seen.contains_key(&group(0)));
            assert_eq!(queue.queued.len(), CAPACITY);
            assert_eq!(queue.consecutive_deferrals, 0);
            assert!(!queue.needs_refill());
        }
    }

    #[tokio::test(start_paused = true)]
    async fn journal_refill_cannot_borrow_again_while_the_first_group_runs() {
        let mut queue = FanoutQueue::new();
        let mut cursor = 0;
        let page = (1..=CAPACITY).map(|i| (i as u64, group(i))).collect();
        queue.observe_page(&mut cursor, 0, page, true, vec![]);
        for _ in 0..CAPACITY - WORKERS {
            let next = queue.start_next().unwrap();
            assert!(queue.defer_progress(next, FanoutProgress::Limited));
        }
        let first = queue.start_next().unwrap();
        let second = queue.start_next().unwrap();
        assert!(queue.needs_refill());
        let after = cursor;
        let tail = (CAPACITY + 1..=CAPACITY + 3)
            .map(|i| (i as u64, group(i)))
            .collect();
        queue.observe_page(&mut cursor, after, tail, false, vec![]);
        assert_eq!(cursor, after + 1);
        assert!(queue.defer_progress(first, FanoutProgress::Limited));
        let borrowed = queue.start_next().unwrap();
        assert_eq!(borrowed, group(CAPACITY + 1));
        assert!(!queue.needs_refill());

        // An unrelated notification can still supply a page and a fresh
        // effect between these two completions. Neither has room to enter.
        let after = cursor;
        let next = group(CAPACITY + 2);
        queue.observe_page(
            &mut cursor,
            after,
            vec![(after + 1, next)],
            false,
            vec![(next, after + 1)],
        );
        assert_eq!(cursor, after);
        assert!(queue.defer_progress(second, FanoutProgress::Limited));
        assert!(queue.defer_progress(borrowed, FanoutProgress::Limited));
        assert_eq!(queue.start_next(), None);
        assert!(!queue.needs_refill());
        assert_eq!(
            queue.next_retry(),
            Some(tokio::time::Instant::now() + std::time::Duration::from_secs(300))
        );
        assert_eq!(queue.revisit_after, Some(CAPACITY as u64));

        // Repeat the same completion order on the next deadline. Reach
        // the unseen suffix before revisiting the overflowed revision.
        tokio::time::sleep_until(queue.next_retry().unwrap()).await;
        for _ in 0..CAPACITY - WORKERS {
            let next = queue.start_next().unwrap();
            assert!(queue.defer_progress(next, FanoutProgress::Limited));
        }
        let first = queue.start_next().unwrap();
        let second = queue.start_next().unwrap();
        assert!(queue.needs_refill());
        let after = cursor;
        queue.observe_page(&mut cursor, after, vec![(after + 1, next)], false, vec![]);
        assert_eq!(cursor, CAPACITY as u64);
        assert!(queue.revisit_after.is_none());
        assert!(queue.defer_progress(first, FanoutProgress::Limited));
        assert_eq!(queue.start_next(), Some(next));
        assert!(!queue.finished(second));
        assert!(!queue.finished(next));
        assert!(queue.needs_refill());
        let after = cursor;
        let tail = vec![(after + 1, borrowed), (after + 2, next)];
        queue.observe_page(&mut cursor, after, tail, false, vec![]);
        assert_eq!(queue.start_next(), Some(borrowed));
        assert_eq!(queue.start_next(), None);
        assert!(!queue.needs_refill());
    }

    #[tokio::test(start_paused = true)]
    async fn journal_refill_refreshes_pending_revisions_past_an_admission_gap() {
        let mut queue = FanoutQueue::new();
        let mut cursor = 0;
        let page = (1..=CAPACITY).map(|i| (i as u64, group(i))).collect();
        queue.observe_page(&mut cursor, 0, page, false, vec![]);
        for _ in 0..CAPACITY {
            let next = queue.start_next().unwrap();
            assert!(queue.defer_progress(next, FanoutProgress::Limited));
        }
        let after = cursor;
        let waiting = group(CAPACITY + 1);
        let page = vec![(after + 1, waiting), (after + 2, group(1))];
        queue.observe_page(&mut cursor, after, page.clone(), false, vec![]);
        assert_eq!(cursor, after);
        assert_eq!(queue.start_next(), Some(group(1)));
        assert!(!queue.finished(group(1)));
        assert!(queue.needs_refill());
        queue.observe_page(&mut cursor, after, page, false, vec![]);
        assert_eq!(cursor, after + 2);
        assert_eq!(queue.start_next(), Some(waiting));
        assert_eq!(queue.start_next(), None);
        assert!(!queue.needs_refill());
    }

    #[tokio::test(start_paused = true)]
    async fn deferred_revision_waits_without_blocking_ready_groups_and_dedupes_success() {
        let mut queue = FanoutQueue::new();
        let first = group(1);
        let second = group(2);
        assert!(queue.observe(first, 1));
        assert_eq!(queue.start_next(), Some(first));
        assert!(queue.defer(first));
        assert!(queue.observe(first, 1));
        assert!(queue.observe(second, 1));
        assert_eq!(queue.start_next(), Some(second));
        assert!(!queue.finished(second));
        assert_eq!(queue.start_next(), None);
        let retry = queue.next_retry().unwrap();
        tokio::time::advance(std::time::Duration::from_millis(999)).await;
        assert_eq!(queue.start_next(), None);
        tokio::time::advance(std::time::Duration::from_millis(1)).await;
        assert_eq!(tokio::time::Instant::now(), retry);
        assert_eq!(queue.start_next(), Some(first));
        assert!(!queue.finished(first));
        assert!(queue.observe(first, 1));
        assert_eq!(queue.start_next(), None);
        assert!(queue.next_retry().is_none());
    }

    #[tokio::test(start_paused = true)]
    async fn account_recovery_budget_resumes_a_finite_relay_suffix() {
        use crate::identity::device::DeviceIdentity;
        let (_dir, node, _sibling) = super::super::selection_tests::sibling_nodes();
        let peers: Vec<_> = (0..3)
            .map(|_| DeviceIdentity::generate().public())
            .collect();
        let group = node.create_channel("resume", peers.clone()).await.unwrap();
        node.prepare_account_group_fanout(group).await.unwrap();
        let account = node.account_id();
        let id = node.new_account_group_operation_id(&account).unwrap();
        node.submit_account_group_text_if(
            &account,
            id,
            group,
            crate::node::AccountGroupTextInput {
                text: b"one finite publication".to_vec(),
                reply_to: None,
                expires_at_ms: None,
                protection: None,
            },
            |commit| commit(),
        )
        .unwrap();
        assert!(
            node.maintain_account_group_operation_effects()
                .contains(&group)
        );
        node.prepare_account_group_fanout(group).await.unwrap();
        let sequence = node.account_group_fanout_sequence(group).unwrap();
        let confirm = node.account_group_fanout_message(group).unwrap();
        assert!(confirm.is_some());

        // The second recipient starts before the first refusal. The next
        // refusal lands between recipients. Neither case reopens the prefix.
        let mut queue = FanoutQueue::new();
        assert!(queue.observe(group, sequence));
        for index in 0..peers.len() {
            assert_eq!(queue.start_next(), Some(group));
            let turn = queue.recovery_targets(group);
            let mut targets = peers.clone();
            turn.order_publication_targets(&node, group, confirm, &mut targets);
            assert_eq!(targets, peers[index..]);
            turn.start_relay();
            turn.finish_relay(&targets[0]);
            if targets.len() == 1 {
                assert!(!queue.finished(group));
                break;
            }
            if index == 0 {
                turn.start_relay();
            }
            turn.history.exhaust_selection_for_test();
            assert!(queue.defer(group));
            let release = queue.next_retry().unwrap();
            tokio::time::advance(release - tokio::time::Instant::now()).await;
            if index == 0 {
                // Another worker can claim the next entire window first.
                assert_eq!(queue.start_next(), Some(group));
                let blocked = queue.recovery_targets(group);
                queue.history.new_attempt().exhaust_selection_for_test();
                assert!(blocked.history.blocked());
                blocked.account.as_ref().unwrap().suspend();
                assert!(queue.defer(group));
                tokio::time::advance(std::time::Duration::from_secs(30)).await;
            }
        }
        assert!(queue.relay_start.is_empty());
        assert_eq!(queue.start_next(), None);

        // All invalidations fall back to full rotation. Keep the real source
        // and confirmation target for every case except the one under test.
        for case in [
            "target", "order", "key", "expired", "route", "active", "failure", "policy",
            "revision", "wake",
        ] {
            let mut queue = FanoutQueue::new();
            assert!(queue.observe(group, sequence));
            assert_eq!(queue.start_next(), Some(group));
            let turn = queue.recovery_targets(group);
            let mut first = peers.clone();
            turn.order_publication_targets(&node, group, confirm, &mut first);
            turn.start_relay();
            turn.finish_relay(&peers[0]);
            turn.history.exhaust_selection_for_test();
            if case == "active" {
                queue.wake_pending_for(|_| true);
            }
            if case == "failure" {
                turn.invalidate_account_suffix();
            }
            assert!(queue.defer(group));
            assert_eq!(
                queue.relay_start[&group].suffix.is_some(),
                !matches!(case, "active" | "failure")
            );
            let mut targets = peers.clone();
            let mut target = confirm;
            match case {
                "target" => target = None,
                "order" => targets.swap(1, 2),
                "key" => targets[0].x25519_pub[0] ^= 1,
                "expired" => tokio::time::advance(AccountRelayTurn::LIFETIME).await,
                "route" => queue.wake_pending_for(|_| true),
                "wake" => queue.wake_pending(),
                "policy" => {
                    node.bridge_generation.fetch_add(1, Ordering::SeqCst);
                }
                "revision" => assert!(queue.observe(group, sequence + 1)),
                _ => {}
            }
            tokio::time::advance(std::time::Duration::from_secs(30)).await;
            assert_eq!(queue.start_next(), Some(group));
            queue.recovery_targets(group).order_publication_targets(
                &node,
                group,
                target,
                &mut targets,
            );
            assert_eq!(targets.len(), peers.len(), "{case}");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn account_recovery_keeps_completed_prefix_when_another_worker_exhausts_the_window() {
        let mut queue = FanoutQueue::new();
        let (first, other) = (group(1), group(2));
        for group in [first, other] {
            assert!(queue.observe(group, 1));
            assert_eq!(queue.start_next(), Some(group));
        }
        let turn = queue.recovery_targets(first);
        let peer = crate::identity::device::DeviceIdentity::generate().public();
        turn.start_relay();
        turn.finish_relay(&peer);
        // The second worker exhausts the window before the first can start
        // its next recipient. No partially attempted recipient needs replay.
        queue
            .recovery_targets(other)
            .history
            .exhaust_selection_for_test();
        assert!(turn.history.blocked());
        assert_eq!(turn.next_account_relay(), Some(1));
        assert!(queue.defer(first));
        let at = queue.next_retry().unwrap();
        tokio::time::advance(at - tokio::time::Instant::now()).await;
        assert_eq!(queue.start_next(), Some(first));
        let mut peers = vec![
            peer.clone(),
            crate::identity::device::DeviceIdentity::generate().public(),
        ];
        queue
            .recovery_targets(first)
            .order_relay_targets(&mut peers);
        assert_eq!(peers.len(), 2);
        assert_eq!(peers[1], peer);
    }

    #[tokio::test(start_paused = true)]
    async fn account_recovery_resumes_partial_recipient_beyond_view_capacity() {
        // More recipients than the heavy and displaced view slots together.
        // Completing one suffix and refusing the next must keep that next
        // prefix hot even if the refusal expires before the owner wakes.
        let history = ControlHistoryBudget::default();
        let peer = crate::identity::device::DeviceIdentity::generate().public();
        let mut first = 0;
        for recipient in 0..69 {
            let turn = ControlReplayTargets::account_turn(&history, first);
            assert!(!turn.history.blocked());
            if recipient > 0 {
                turn.start_relay();
                turn.finish_relay(&peer);
            }
            turn.start_relay();
            turn.history.exhaust_selection_for_test();
            let at = turn.history.resume_at().unwrap();
            tokio::time::advance(at - tokio::time::Instant::now()).await;
            assert!(turn.history.resume_at().is_none());
            assert_eq!(turn.history.refused_at(), Some(at));
            first = turn.next_account_relay().unwrap();
            assert_eq!(first, recipient);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn account_recovery_shares_history_limits_and_rotates_only_attempted_relays() {
        let mut queue = FanoutQueue::new();
        let (first, other) = (group(1), group(2));
        for group in [first, other] {
            assert!(queue.observe(group, 1));
            assert_eq!(queue.start_next(), Some(group));
        }
        let attempt = queue.recovery_targets(first);
        let concurrent = queue.recovery_targets(other);
        attempt.start_relay();
        attempt.history.exhaust_selection_for_test();
        let at = concurrent.history.resume_at().unwrap();
        assert_eq!(attempt.history.refused_at(), Some(at));
        assert_eq!(attempt.next_account_relay(), Some(0));
        assert!(queue.defer(first));
        assert_eq!(queue.next_retry(), Some(at));
        // A concurrent direct failure still starts ordinary backoff.
        assert!(queue.defer(other));
        tokio::time::advance(std::time::Duration::from_secs(1)).await;
        assert_eq!(queue.start_next(), Some(other));
        let blocked = queue.recovery_targets(other);
        assert!(blocked.history.blocked());
        assert_eq!(blocked.next_account_relay(), None);
        assert!(queue.defer(other));
        assert_eq!(queue.next_retry(), Some(at));
        assert_eq!(queue.start_next(), None);
        tokio::time::advance(at - tokio::time::Instant::now()).await;
        assert_eq!(attempt.history.refused_at(), Some(at));
        for (group, next) in [(first, 1), (other, 1)] {
            assert_eq!(queue.start_next(), Some(group));
            let turn = queue.recovery_targets(group);
            assert!(turn.history.resume_at().is_none());
            turn.start_relay();
            assert_eq!(turn.next_account_relay(), Some(next));
        }
        // A new source gets its own starting position and can send live
        // even while a former attempt's rolling window is exhausted.
        let turn = queue.recovery_targets(first);
        turn.history.exhaust_selection_for_test();
        assert!(turn.history.refused_at().is_some());
        assert!(queue.observe(first, 2));
        assert!(queue.defer(first));
        assert_eq!(queue.start_next(), Some(first));
        let fresh = queue.recovery_targets(first);
        assert!(fresh.history.resume_at().is_some());
        assert!(fresh.history.refused_at().is_none());
        fresh.start_relay();
        assert_eq!(fresh.next_account_relay(), Some(1));
        queue.finished(first);
        queue.finished(other);
        assert!(queue.relay_start.is_empty());
        assert_eq!(queue.next_retry(), None);
    }

    #[tokio::test(start_paused = true)]
    async fn bounded_progress_keeps_its_owner_without_spending_failure_backoff() {
        let mut queue = FanoutQueue::new();
        let first = group(1);
        queue.observe(first, 1);
        for _ in 0..4 {
            assert_eq!(queue.start_next(), Some(first));
            assert!(queue.defer_progress(first, FanoutProgress::More));
            assert_eq!(
                queue.next_retry().unwrap() - tokio::time::Instant::now(),
                std::time::Duration::from_millis(500)
            );
            tokio::time::advance(std::time::Duration::from_millis(500)).await;
        }
        assert_eq!(queue.start_next(), Some(first));
        assert!(queue.defer(first));
        assert_eq!(
            queue.next_retry().unwrap() - tokio::time::Instant::now(),
            std::time::Duration::from_secs(1)
        );
        tokio::time::advance(std::time::Duration::from_secs(1)).await;
        assert_eq!(queue.start_next(), Some(first));
        queue.defer_progress(first, FanoutProgress::Limited);
        assert_eq!(
            queue.next_retry().unwrap() - tokio::time::Instant::now(),
            std::time::Duration::from_secs(300)
        );
        queue.wake_pending();
        assert_eq!(queue.start_next(), Some(first));
        assert!(!queue.finished(first));
        assert!(queue.next_retry().is_none());
    }

    #[tokio::test(start_paused = true)]
    async fn repeated_deferral_backs_off_without_identical_observation_reset() {
        let mut queue = FanoutQueue::new();
        let first = group(1);
        queue.observe(first, 2);
        for seconds in [1, 2, 4, 8, 16, 32, 64, 128, 256, 300, 300] {
            assert_eq!(queue.start_next(), Some(first));
            assert!(queue.next_retry().is_none(), "active retry must not spin");
            assert!(queue.defer(first));
            queue.observe(first, 2);
            queue.observe(first, 1);
            assert_eq!(
                queue.next_retry().unwrap() - tokio::time::Instant::now(),
                std::time::Duration::from_secs(seconds)
            );
            tokio::time::advance(std::time::Duration::from_secs(seconds)).await;
        }
        assert_eq!(queue.start_next(), Some(first));
        assert!(!queue.finished(first));
        assert!(queue.next_retry().is_none());
        queue.observe(first, 2);
        assert_eq!(queue.start_next(), None);
    }

    #[tokio::test(start_paused = true)]
    async fn newer_revision_and_semantic_wake_override_old_deferred_completion() {
        let mut queue = FanoutQueue::new();
        let first = group(1);
        queue.observe(first, 1);
        queue.start_next();
        queue.defer(first);
        queue.observe(first, 2);
        assert_eq!(queue.start_next(), Some(first));
        queue.observe(first, 3);
        queue.defer(first);
        assert_eq!(queue.start_next(), Some(first));
        queue.defer(first);
        queue.wake_pending();
        assert_eq!(queue.start_next(), Some(first));
        queue.wake_pending();
        queue.defer(first);
        assert_eq!(queue.start_next(), Some(first));
        queue.defer(first);
        assert_eq!(queue.retry_at.len(), 1);
        assert_eq!(
            queue.next_retry().unwrap() - tokio::time::Instant::now(),
            std::time::Duration::from_secs(1)
        );
        tokio::time::advance(std::time::Duration::from_secs(1)).await;
        queue.start_next();
        queue.finished(first);
        assert!(queue.retry_at.is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn roster_churn_cannot_reset_failing_group_backoff_or_hide_new_work() {
        let mut queue = FanoutQueue::new();
        let g = group(1);
        queue.observe(g, 1);
        assert_eq!(queue.start_next(), Some(g));
        queue.defer(g);
        queue.wake_pending_for(|_| true);
        assert_eq!(queue.start_next(), Some(g));
        queue.wake_pending_for(|_| true);
        queue.defer(g);
        assert_eq!(queue.start_next(), None);
        tokio::time::advance(std::time::Duration::from_secs(2)).await;
        assert_eq!(queue.start_next(), Some(g));
        queue.wake_pending_for(|_| true);
        assert!(!queue.finished(g)); // newer route is retained behind its deadline
        assert_eq!(queue.start_next(), None);
        queue.observe(g, 2);
        assert_eq!(queue.start_next(), Some(g));
        assert!(!queue.finished(g));
        assert!(queue.route_after.is_empty());
        assert!(queue.next_retry().is_none());
    }

    #[test]
    fn route_wake_ignores_heartbeats_and_remembers_removal_for_restoration() {
        let mut routes = FanoutRoutes::default();
        let now = std::time::Instant::now();
        let identity = ([1; 32], [2; 32]);
        let mut peer = (
            identity,
            ((vec!["127.0.0.1:1".parse().unwrap()], None, false), None),
        );
        assert_eq!(
            routes.observe([peer.clone()].into_iter(), now).affected,
            HashSet::from([identity])
        );
        assert!(
            routes
                .observe([peer.clone()].into_iter(), now)
                .affected
                .is_empty()
        );
        assert!(routes.observe(std::iter::empty(), now).affected.is_empty());
        assert_eq!(
            routes.observe([peer.clone()].into_iter(), now).affected,
            HashSet::from([identity])
        );
        peer.1.0.1 = Some("new account".into());
        assert_eq!(
            routes.observe([peer.clone()].into_iter(), now).affected,
            HashSet::from([identity])
        );
        peer.1.0.2 = true;
        assert_eq!(
            routes.observe([peer.clone()].into_iter(), now).affected,
            HashSet::from([identity])
        );
        peer.0.1 = [3; 32];
        assert_eq!(
            routes.observe([peer.clone()].into_iter(), now).affected,
            HashSet::from([peer.0])
        );
    }

    #[test]
    fn presence_return_wakes_without_an_intermediate_offline_observation() {
        let mut routes = FanoutRoutes::default();
        let now = std::time::Instant::now();
        let identity = ([1; 32], [2; 32]);
        let mut peer = (
            identity,
            (
                (vec!["127.0.0.1:1".parse().unwrap()], None, false),
                Some(now + std::time::Duration::from_secs(15)),
            ),
        );
        let first = routes.observe([peer.clone()].into_iter(), now);
        assert!(first.affected.contains(&identity));
        assert!(!first.recovered);
        peer.1.1 = Some(now + std::time::Duration::from_secs(20));
        let renewal = routes.observe(
            [peer.clone()].into_iter(),
            now + std::time::Duration::from_secs(5),
        );
        assert!(renewal.affected.is_empty());
        assert!(!renewal.recovered);
        peer.1.1 = Some(now + std::time::Duration::from_secs(40));
        let restored = routes.observe(
            [peer.clone()].into_iter(),
            now + std::time::Duration::from_secs(25),
        );
        assert!(restored.affected.contains(&identity));
        assert!(restored.recovered);
        peer.1.1 = Some(now + std::time::Duration::from_secs(45));
        peer.1.0.0.push("127.0.0.1:2".parse().unwrap());
        let route = routes.observe([peer].into_iter(), now + std::time::Duration::from_secs(30));
        assert!(route.affected.contains(&identity));
        assert!(!route.recovered);
    }

    #[tokio::test(start_paused = true)]
    async fn unrelated_peer_wake_preserves_other_group_cooldown() {
        let mut queue = FanoutQueue::new();
        let first = group(1);
        let second = group(2);
        for group in [first, second] {
            queue.observe(group, 1);
            assert_eq!(queue.start_next(), Some(group));
            queue.defer(group);
        }
        let original = queue.retry_at[&second];
        queue.wake_pending_for(|group| group == first);
        assert_eq!(queue.retry_at[&second], original);
        assert_eq!(queue.start_next(), Some(first));
        assert_eq!(queue.start_next(), None);
        queue.wake_pending_for(|group| group == second);
        assert_eq!(queue.start_next(), Some(second));
    }

    #[test]
    fn deferred_overflow_returns_same_revision_to_the_durable_cursor() {
        let mut queue = FanoutQueue::new();
        let first = group(CAPACITY + 1);
        assert!(queue.observe(first, 1));
        assert_eq!(queue.start_next(), Some(first));
        for index in 0..CAPACITY {
            assert!(queue.observe(group(index), 1));
        }
        assert!(!queue.defer(first));
        assert_eq!(queue.queued.len(), CAPACITY);
        assert!(!queue.seen.contains_key(&first));
        assert!(queue.next_retry().is_none());
        assert_eq!(queue.start_next(), Some(group(0)));
        assert!(queue.observe(first, 1));
    }

    #[test]
    fn full_queue_preserves_the_oldest_unobserved_revision_for_retry() {
        let mut queue = FanoutQueue::new();
        for index in 0..CAPACITY {
            assert!(queue.observe(group(index), 1));
        }
        let waiting = group(CAPACITY);
        assert!(!queue.observe(waiting, 1));
        assert!(!queue.seen.contains_key(&waiting));
        assert_eq!(queue.start_next(), Some(group(0)));
        assert!(queue.observe(waiting, 1));
        assert_eq!(queue.start_next(), Some(group(1)));
        assert_eq!(
            queue.start_next(),
            None,
            "two actual workers exhaust admission"
        );
        assert!(!queue.finished(group(0)));
        for index in 2..=CAPACITY {
            assert_eq!(queue.start_next(), Some(group(index)));
            assert!(!queue.finished(group(index)));
        }
        assert_eq!(queue.start_next(), None);
        assert!(!queue.finished(group(1)));
    }

    #[test]
    fn queued_updates_coalesce_and_active_updates_request_one_followup() {
        let mut queue = FanoutQueue::new();
        let first = group(1);
        let second = group(2);
        assert!(queue.observe(first, 1));
        assert!(queue.observe(first, 3));
        assert!(queue.observe(first, 2));
        assert!(queue.observe(second, 1));
        assert_eq!(queue.queued.len(), 2);
        assert_eq!(queue.start_next(), Some(first));
        assert!(queue.observe(first, 3));
        let active = &queue.active[&first];
        assert!(!active.refreshed);
        assert!(active.route_retry.is_none());
        assert!(queue.observe(first, 4));
        assert!(queue.observe(first, 5));
        assert_eq!(queue.queued.len(), 1);
        assert!(queue.finished(first));
        assert!(!queue.seen.contains_key(&first));
        assert!(queue.observe(first, 5));
        assert_eq!(
            queue.start_next(),
            Some(second),
            "a refresh retains FIFO fairness"
        );
        assert_eq!(queue.start_next(), Some(first));
        assert!(!queue.finished(first));
        assert!(queue.observe(first, 5));
        assert_eq!(
            queue.start_next(),
            None,
            "the completed sequence is already observed"
        );
        assert!(!queue.finished(second));
    }

    #[test]
    fn an_unqueued_new_revision_is_not_lost_when_the_queue_is_full() {
        let mut queue = FanoutQueue::new();
        let previous = group(CAPACITY + 1);
        assert!(queue.observe(previous, 1));
        assert_eq!(queue.start_next(), Some(previous));
        assert!(!queue.finished(previous));
        for index in 0..CAPACITY {
            assert!(queue.observe(group(index), 1));
        }
        assert!(!queue.observe(previous, 2));
        assert_eq!(queue.seen.get(&previous), Some(&1));
        assert_eq!(queue.start_next(), Some(group(0)));
        assert!(queue.observe(previous, 2));
        assert_eq!(queue.seen.get(&previous), Some(&2));
    }
}
