//! Runtime-local retry pacing. These hints never retire or confirm durable work.

use std::{
    collections::{HashMap, hash_map::DefaultHasher},
    hash::{Hash, Hasher},
    time::{Duration, Instant},
};

const CAPACITY: usize = 256;

struct Entry<R> {
    routes: R,
    failures: u32,
    // Valid only for a nonzero count. A reservation or local deferral can
    // update eviction recency without shifting this remote observation.
    last_failure: Instant,
    local_pause: Duration,
    next: Instant,
    touched: Instant,
    reservation: Option<u64>,
}

pub(super) struct RetrySchedule<K, R> {
    entries: HashMap<K, Entry<R>>,
    generation: u64,
    failure_floor: Duration,
    failure_ceiling: Duration,
}

impl<K, R> Default for RetrySchedule<K, R> {
    fn default() -> Self {
        Self {
            entries: HashMap::new(),
            generation: 0,
            failure_floor: Duration::ZERO,
            failure_ceiling: Duration::from_secs(15),
        }
    }
}

impl<K: Eq + Hash + Clone, R: Eq + Clone> RetrySchedule<K, R> {
    pub(super) fn with_failure_ceiling(failure_ceiling: Duration) -> Self {
        assert!(!failure_ceiling.is_zero());
        Self {
            failure_ceiling,
            ..Self::default()
        }
    }
    /// A recovery floor applies only after an observed remote failure, never
    /// to a reservation or local admission/cancellation deferral.
    pub(super) fn with_failure_bounds(floor: Duration, ceiling: Duration) -> Self {
        assert!(!floor.is_zero() && floor <= ceiling);
        Self {
            failure_floor: floor,
            ..Self::with_failure_ceiling(ceiling)
        }
    }
    /// With no future deadline, admission needs no route comparison.
    /// The worker still reserves against freshly observed routes.
    pub(super) fn waiting(&self, key: &K, now: Instant) -> bool {
        self.entries.get(key).is_some_and(|entry| entry.next > now)
    }

    pub(super) fn ready(&mut self, key: &K, routes: &R, now: Instant) -> bool {
        self.entries
            .get(key)
            .is_none_or(|e| e.routes != *routes || now >= e.next)
    }
    /// Advisory only. A route change or eviction starts a new observation.
    pub(super) fn previously_failed(&self, key: &K, routes: &R) -> bool {
        self.entries
            .get(key)
            .is_some_and(|entry| entry.routes == *routes && entry.failures > 0)
    }

    pub(super) fn routes_changed(&self, key: &K, routes: &R) -> bool {
        self.entries
            .get(key)
            .is_some_and(|entry| entry.routes != *routes)
    }

    pub(super) fn failure_history(&self, key: &K, routes: &R) -> Option<(u32, Instant)> {
        self.entries
            .get(key)
            .filter(|entry| entry.routes == *routes && entry.failures > 0)
            .map(|entry| (entry.failures, entry.last_failure))
    }

    /// Remaining lifetime of a route-qualified hint; reading never renews it.
    pub(super) fn remaining(&self, key: &K, routes: &R, now: Instant) -> Option<Duration> {
        self.entries
            .get(key)
            .filter(|entry| entry.routes == *routes && entry.next > now)
            .map(|entry| entry.next.duration_since(now))
    }
    pub(super) fn finished(&mut self, key: K, routes: R, progress: bool, now: Instant) {
        if progress {
            self.settled(key, routes, Duration::from_millis(500), now);
        } else {
            self.failed_with_ceiling(key, routes, self.failure_ceiling, now);
        }
    }

    pub(super) fn failed_with_ceiling(
        &mut self,
        key: K,
        routes: R,
        ceiling: Duration,
        now: Instant,
    ) {
        let failures = self
            .entries
            .get(&key)
            .filter(|entry| entry.routes == routes)
            .map_or(1, |entry| entry.failures.saturating_add(1));
        let delay = Self::failure_delay(&key, failures, self.failure_floor, ceiling);
        self.record_completion(key, routes, failures, delay, now);
    }

    /// Successful absence of work is neither progress nor a failed attempt.
    /// Keep a finite repair deadline without turning a clean poll into a loop.
    pub(super) fn settled(&mut self, key: K, routes: R, delay: Duration, now: Instant) {
        self.record_completion(key, routes, 0, delay, now);
    }

    fn record_completion(
        &mut self,
        key: K,
        routes: R,
        failures: u32,
        delay: Duration,
        now: Instant,
    ) {
        if !self.entries.contains_key(&key)
            && self.entries.len() >= CAPACITY
            && let Some(oldest) = self
                .entries
                .iter()
                .min_by_key(|(_, e)| e.touched)
                .map(|(k, _)| k.clone())
        {
            self.entries.remove(&oldest);
        }
        self.entries.insert(
            key,
            Entry {
                routes,
                failures,
                last_failure: now,
                local_pause: Duration::ZERO,
                next: now + delay,
                touched: now,
                reservation: None,
            },
        );
    }
    /// Reserve before spawning cancellable work. Unexpired hints cannot be
    /// displaced by inventory churn; callers defer admission when full.
    pub(super) fn reserve(&mut self, key: K, routes: R, now: Instant) -> Option<(u64, Option<K>)> {
        self.reserve_preferring(key, routes, now, CAPACITY, |_, _| false)
    }

    /// Prefer keeping advisory streaks only among otherwise reclaimable slots.
    pub(super) fn reserve_preferring(
        &mut self,
        key: K,
        routes: R,
        now: Instant,
        retained_capacity: usize,
        keep: impl Fn(u32, Instant) -> bool,
    ) -> Option<(u64, Option<K>)> {
        if !self.ready(&key, &routes, now) {
            return None;
        }
        // Retain failure streaks across longer route rotations without raising
        // the number of simultaneous reservations and shared cooldowns. An
        // expired key coming back also needs a free active slot. Replacing a
        // live key on a new generation merely reuses its own slot.
        let active = |entry: &Entry<R>| entry.reservation.is_some() || entry.next > now;
        if retained_capacity > CAPACITY
            && self.entries.len() >= CAPACITY
            && !self.entries.get(&key).is_some_and(active)
            && self
                .entries
                .values()
                .filter(|entry| active(entry))
                .nth(CAPACITY - 1)
                .is_some()
        {
            return None;
        }
        let mut evicted = None;
        if !self.entries.contains_key(&key) && self.entries.len() >= retained_capacity {
            let oldest = self
                .entries
                .iter()
                .filter(|(_, entry)| entry.reservation.is_none() && entry.next <= now)
                .min_by_key(|(_, entry)| (keep(entry.failures, entry.last_failure), entry.touched))
                .map(|(key, _)| key.clone())?;
            self.entries.remove(&oldest);
            evicted = Some(oldest);
        }
        let (failures, last_failure) = self.failure_history(&key, &routes).unwrap_or((0, now));
        // This counter intentionally survives clear/eviction: a late completion
        // must never acquire a replacement reservation with the same key/routes.
        self.generation = self.generation.checked_add(1)?;
        let token = self.generation;
        self.entries.insert(
            key.clone(),
            Entry {
                routes,
                failures,
                last_failure,
                local_pause: Duration::ZERO,
                next: now
                    + Self::failure_delay(
                        &key,
                        failures.saturating_add(1),
                        Duration::ZERO,
                        self.failure_ceiling,
                    ),
                touched: now,
                reservation: Some(token),
            },
        );
        Some((token, evicted))
    }

    pub(super) fn owns(&self, key: &K, token: u64) -> bool {
        self.entries
            .get(key)
            .is_some_and(|entry| entry.reservation == Some(token))
    }

    pub(super) fn forget(&mut self, key: &K) {
        self.entries.remove(key);
    }

    /// A completed unreserved attempt met local contention. Preserve learned
    /// failures without applying another remote penalty or sliding an active wait.
    pub(super) fn pause_ready(&mut self, key: K, routes: R, delay: Duration, now: Instant) {
        if self
            .entries
            .get(&key)
            .is_some_and(|entry| entry.reservation.is_some())
        {
            return;
        }
        // Use the bounded reservation admission so a full table cannot displace
        // live work. This entire transition holds the caller's exclusive borrow.
        // A busy route can wake every few seconds without observing a
        // remote outcome. Pace only consecutive local deferrals. A completed
        // round, replacement route or new schedule starts at the base delay.
        let pause = self
            .entries
            .get(&key)
            .filter(|entry| entry.routes == routes)
            .map_or(delay, |entry| {
                entry.local_pause.saturating_mul(2).max(delay)
            })
            .min(self.failure_ceiling.max(delay));
        if self.reserve(key.clone(), routes, now).is_some() {
            let entry = self.entries.get_mut(&key).expect("just reserved");
            entry.local_pause = pause;
            entry.next = now + pause;
            entry.reservation = None;
        }
    }

    /// Local admission pressure proves neither remote failure nor success.
    /// Retain learned failures and release only this attempt's reservation.
    pub(super) fn defer(&mut self, key: &K, token: u64, delay: Duration, now: Instant) {
        let Some(entry) = self
            .entries
            .get_mut(key)
            .filter(|entry| entry.reservation == Some(token))
        else {
            return;
        };
        entry.next = entry.next.max(now + delay);
        entry.touched = now;
        entry.reservation = None;
    }

    /// Continue the same transfer without waiting. A successful dial or frame
    /// does not resolve failures at a later step on the same route set.
    pub(super) fn continue_transfer(&mut self, key: &K, token: u64, now: Instant) {
        if let Some(entry) = self
            .entries
            .get_mut(key)
            .filter(|entry| entry.reservation == Some(token))
        {
            entry.next = now;
            entry.touched = now;
            entry.reservation = None;
        }
    }

    /// A clean protocol boundary clears pacing immediately, even if the phase
    /// did not change. Failed work gets a full deadline from actual completion.
    pub(super) fn complete(&mut self, key: &K, token: u64, clean: bool, now: Instant) {
        let Some(entry) = self
            .entries
            .get_mut(key)
            .filter(|entry| entry.reservation == Some(token))
        else {
            return;
        };
        if clean {
            self.entries.remove(key);
        } else {
            entry.failures = entry.failures.saturating_add(1);
            entry.last_failure = now;
            entry.next = now
                + Self::failure_delay(
                    key,
                    entry.failures,
                    self.failure_floor,
                    self.failure_ceiling,
                );
            entry.touched = now;
            entry.reservation = None;
        }
    }

    fn failure_delay(key: &K, failures: u32, floor: Duration, ceiling: Duration) -> Duration {
        let mut hasher = DefaultHasher::new();
        key.hash(&mut hasher);
        failures.hash(&mut hasher);
        let base = Duration::from_secs(1_u64 << failures.saturating_sub(1).min(63))
            .max(floor)
            .min(ceiling);
        // Slide the jitter window below the ceiling instead of clipping every
        // saturated key to the same instant. Fixed floor == ceiling stays exact.
        let window = Duration::from_millis(250).min(ceiling.saturating_sub(floor));
        let start = base.min(ceiling - window);
        start + Duration::from_millis(hasher.finish() % (window.as_millis() as u64 + 1))
    }

    pub(super) fn clear(&mut self) {
        self.entries.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn retained_streaks_do_not_expand_active_admission_or_revive_old_tokens() {
        let mut retries =
            RetrySchedule::with_failure_bounds(Duration::from_secs(5), Duration::from_secs(5));
        let start = Instant::now();
        let reserve = |schedule: &mut RetrySchedule<usize, u8>, key, generation, at| {
            schedule.reserve_preferring(key, generation, at, CAPACITY * 2, |_, _| false)
        };
        let (first, _) = reserve(&mut retries, 0, 1, start).unwrap();
        retries.complete(&0, first, false, start);
        let now = start + Duration::from_secs(6);
        for key in 1..=CAPACITY {
            let (token, _) = reserve(&mut retries, key, 1, now).unwrap();
            retries.complete(&key, token, false, now);
        }
        assert!(reserve(&mut retries, 0, 1, now).is_none());
        assert!(reserve(&mut retries, CAPACITY + 1, 1, now).is_none());
        let (new, _) = reserve(&mut retries, 1, 2, now).unwrap();
        retries.complete(&1, new, true, now);
        let (resumed, _) = reserve(&mut retries, 0, 1, now).unwrap();
        retries.complete(&0, first, true, now);
        assert!(retries.owns(&0, resumed));
        retries.complete(&0, resumed, false, now);
        assert_eq!(retries.failure_history(&0, &1), Some((2, now)));
        for key in CAPACITY + 1..=CAPACITY * 3 {
            let at = now + Duration::from_secs(key as u64);
            let (token, _) = reserve(&mut retries, key, 1, at).unwrap();
            retries.complete(&key, token, false, at);
        }
        assert_eq!(retries.entries.len(), CAPACITY * 2);
        assert!(!retries.previously_failed(&0, &1));
    }

    #[test]
    fn capped_retry_spreads_keys_without_shortening_fixed_cooldowns() {
        let cap = Duration::from_secs(60);
        let delays = (0..32)
            .map(|key| {
                RetrySchedule::<u32, ()>::failure_delay(&key, 10, Duration::from_secs(3), cap)
            })
            .collect::<std::collections::HashSet<_>>();
        assert!(delays.len() > 1);
        assert!(
            delays
                .iter()
                .all(|d| *d <= cap && *d >= cap - Duration::from_millis(250))
        );
        assert_eq!(
            RetrySchedule::<u32, ()>::failure_delay(&7, 10, cap, cap),
            cap
        );
    }

    #[test]
    fn hint_remaining_qualifies_routes_and_never_renews_its_original_expiry() {
        let mut hints = RetrySchedule::default();
        let now = Instant::now();
        hints.settled("event", 1, Duration::from_secs(300), now);
        for elapsed in [0, 1, 150, 299] {
            assert_eq!(
                hints.remaining(&"event", &1, now + Duration::from_secs(elapsed)),
                Some(Duration::from_secs(300 - elapsed))
            );
            assert_eq!(
                hints.remaining(&"event", &2, now + Duration::from_secs(elapsed)),
                None
            );
        }
        assert_eq!(
            hints.remaining(&"event", &1, now + Duration::from_secs(300)),
            None
        );
        assert!(hints.ready(&"event", &1, now + Duration::from_secs(300)));
        assert_eq!(hints.entries["event"].next, now + Duration::from_secs(300));
    }

    #[test]
    fn repeated_local_pressure_backs_off_until_progress_or_route_change() {
        let mut retries = RetrySchedule::with_failure_ceiling(Duration::from_secs(60));
        let mut now = Instant::now();
        let base = Duration::from_secs(3);
        for seconds in [3, 6, 12, 24, 48, 60, 60] {
            retries.pause_ready("peer", 1, base, now);
            assert_eq!(
                retries.remaining(&"peer", &1, now),
                Some(Duration::from_secs(seconds))
            );
            assert!(!retries.previously_failed(&"peer", &1));
            now += Duration::from_secs(seconds);
        }
        retries.pause_ready("peer", 2, base, now);
        assert_eq!(retries.remaining(&"peer", &2, now), Some(base));
        retries.finished("peer", 2, true, now);
        now += base;
        retries.pause_ready("peer", 2, base, now);
        assert_eq!(retries.remaining(&"peer", &2, now), Some(base));
    }

    #[test]
    fn pressure_pause_does_not_slide_or_erase_route_failures() {
        let mut retries = RetrySchedule::default();
        let now = Instant::now();
        let delay = Duration::from_secs(3);
        retries.finished("peer", 1, false, now);
        let ready = now + delay;
        retries.pause_ready("peer", 1, delay, ready);
        retries.pause_ready("peer", 1, delay, ready + Duration::from_secs(1));
        assert_eq!(retries.entries["peer"].failures, 1);
        assert_eq!(retries.remaining(&"peer", &1, ready), Some(delay));
        assert!(retries.ready(&"peer", &2, ready));
        assert!(retries.ready(&"peer", &1, ready + delay));
        let (token, _) = retries.reserve("other", 1, ready).unwrap();
        retries.pause_ready("other", 1, delay, ready + delay);
        assert!(retries.owns(&"other", token));
    }

    #[test]
    fn local_deferral_preserves_failures_deadlines_and_exact_reservation_authority() {
        let mut retries = RetrySchedule::default();
        let mut now = Instant::now();
        for _ in 0..6 {
            retries.finished("peer", 1, false, now);
            now += Duration::from_secs(20);
        }
        let token = retries.reserve("peer", 1, now).unwrap().0;
        let deadline = retries.entries["peer"].next;
        let failures = retries.entries["peer"].failures;
        retries.defer(&"peer", token, Duration::from_secs(5), now);
        assert_eq!(retries.entries["peer"].failures, failures);
        assert_eq!(retries.entries["peer"].next, deadline);
        assert_eq!(retries.entries["peer"].reservation, None);
        assert!(!retries.ready(&"peer", &1, now + Duration::from_secs(10)));
        assert!(retries.ready(&"peer", &2, now));
        let replacement = retries.reserve("peer", 2, now).unwrap().0;
        retries.defer(&"peer", token, Duration::from_secs(300), now);
        assert_eq!(retries.entries["peer"].reservation, Some(replacement));
        assert_eq!(retries.entries["peer"].failures, 0);
        retries.clear();
        let fresh = retries.reserve("peer", 2, now).unwrap().0;
        retries.defer(&"peer", replacement, Duration::from_secs(300), now);
        assert!(retries.owns(&"peer", fresh));
    }

    #[test]
    fn local_deferral_has_a_finite_delay_without_creating_peer_failure_evidence() {
        let mut retries = RetrySchedule::default();
        let now = Instant::now();
        let token = retries.reserve("peer", 1, now).unwrap().0;
        let completed = now + Duration::from_secs(2);
        retries.defer(&"peer", token, Duration::from_secs(5), completed);
        assert_eq!(retries.entries["peer"].failures, 0);
        assert!(!retries.ready(&"peer", &1, completed + Duration::from_secs(4)));
        assert!(retries.ready(&"peer", &1, completed + Duration::from_secs(5)));
        retries.defer(&"peer", token, Duration::from_secs(300), completed);
        assert!(retries.ready(&"peer", &1, completed + Duration::from_secs(5)));
    }

    #[test]
    fn historical_failure_ceiling_is_isolated_from_ordinary_delivery() {
        let mut historical = RetrySchedule::with_failure_ceiling(Duration::from_secs(300));
        let mut ordinary = RetrySchedule::default();
        let mut now = Instant::now();
        for _ in 0..40 {
            historical.finished("peer", 1, false, now);
            ordinary.finished("peer", 1, false, now);
            now += Duration::from_secs(301);
        }
        historical.finished("peer", 1, false, now);
        ordinary.finished("peer", 1, false, now);
        assert!(!historical.ready(&"peer", &1, now + Duration::from_secs(299)));
        assert!(historical.ready(&"peer", &1, now + Duration::from_secs(300)));
        assert!(ordinary.ready(&"peer", &1, now + Duration::from_secs(15)));
        assert!(historical.ready(&"peer", &2, now));
        let token = historical.reserve("peer", 2, now).unwrap().0;
        historical.complete(&"peer", token, true, now);
        assert!(historical.ready(&"peer", &2, now));
    }

    #[test]
    fn reservation_survives_cancellation_and_completion_sets_single_failure_deadline() {
        let mut retries = RetrySchedule::default();
        let now = Instant::now();
        let token = retries.reserve("file", 1, now).unwrap().0;
        assert!(!retries.ready(&"file", &1, now + Duration::from_millis(900)));
        assert_eq!(retries.entries["file"].failures, 0);
        let completed = now + Duration::from_secs(20);
        retries.complete(&"file", token, false, completed);
        assert_eq!(retries.entries["file"].failures, 1);
        retries.complete(&"file", token, false, completed + Duration::from_secs(1));
        assert_eq!(retries.entries["file"].failures, 1);
        assert!(!retries.ready(&"file", &1, completed + Duration::from_millis(900)));
        assert!(retries.ready(&"file", &1, completed + Duration::from_millis(1250)));
    }

    #[test]
    fn clean_boundaries_clear_reservations_without_delaying_same_phase_work() {
        let mut retries = RetrySchedule::default();
        let now = Instant::now();
        for _ in 0..20 {
            let token = retries.reserve("chunks", 1, now).unwrap().0;
            retries.complete(&"chunks", token, true, now);
            assert!(retries.ready(&"chunks", &1, now));
            assert!(retries.entries.is_empty());
        }
    }

    #[test]
    fn replaced_routes_and_clear_reject_old_completion_tokens() {
        let mut retries = RetrySchedule::default();
        let now = Instant::now();
        let first = retries.reserve("file", 1, now).unwrap().0;
        let replacement = retries.reserve("file", 2, now).unwrap().0;
        retries.complete(&"file", first, false, now);
        assert_eq!(retries.entries["file"].reservation, Some(replacement));
        assert_eq!(retries.entries["file"].failures, 0);
        retries.clear();
        let fresh = retries.reserve("file", 1, now).unwrap().0;
        assert_ne!(first, fresh);
        retries.complete(&"file", first, true, now);
        assert_eq!(retries.entries["file"].reservation, Some(fresh));
    }

    #[test]
    fn active_reservations_cannot_be_evicted_after_their_provisional_deadline() {
        let mut retries = RetrySchedule::default();
        let now = Instant::now();
        for key in 0..CAPACITY {
            assert!(retries.reserve(key, 1, now).is_some());
        }
        assert!(
            retries
                .reserve(CAPACITY, 1, now + Duration::from_secs(20))
                .is_none()
        );
        assert_eq!(retries.entries.len(), CAPACITY);
    }

    #[test]
    fn reservation_inventory_defers_churn_without_evicting_unexpired_work() {
        let mut retries = RetrySchedule::default();
        let now = Instant::now();
        for key in 0..CAPACITY {
            let token = retries.reserve(key, 1, now).unwrap().0;
            if key % 2 == 0 {
                retries.complete(&key, token, false, now);
            }
        }
        for key in CAPACITY..CAPACITY * 2 {
            assert!(retries.reserve(key, 1, now).is_none());
        }
        assert_eq!(retries.entries.len(), CAPACITY);
        for key in 0..CAPACITY {
            assert!(!retries.ready(&key, &1, now));
        }
        assert!(
            retries
                .reserve(CAPACITY, 1, now + Duration::from_secs(2))
                .is_some()
        );
        assert_eq!(retries.entries.len(), CAPACITY);
    }

    #[test]
    fn timer_wakes_do_not_slide_cooldown_and_unrelated_lanes_remain_ready() {
        let mut retries = RetrySchedule::default();
        let now = Instant::now();
        retries.finished((0, "alice"), 1, false, now);
        assert!(!retries.ready(&(0, "alice"), &1, now));
        assert!(retries.ready(&(1, "alice"), &1, now));
        assert!(retries.ready(&(0, "bob"), &1, now));
        for ms in [100, 250, 500, 900] {
            assert!(!retries.ready(&(0, "alice"), &1, now + Duration::from_millis(ms)));
        }
        assert!(retries.ready(&(0, "alice"), &1, now + Duration::from_millis(1250)));
    }
    #[test]
    fn failures_back_off_with_a_bound_and_progress_recovers_quickly() {
        let mut retries = RetrySchedule::default();
        let mut now = Instant::now();
        for _ in 0..12 {
            retries.finished("alice", 1, false, now);
            now += Duration::from_secs(15);
            assert!(retries.ready(&"alice", &1, now));
        }
        retries.finished("alice", 1, false, now);
        assert!(!retries.ready(&"alice", &1, now + Duration::from_secs(8)));
        assert!(retries.ready(&"alice", &2, now));
        retries.finished("alice", 2, true, now);
        assert!(retries.ready(&"alice", &2, now + Duration::from_secs(1)));
        retries.clear();
        assert!(retries.ready(&"alice", &2, now));
    }
    #[test]
    fn failed_peer_inventory_is_bounded() {
        let mut retries = RetrySchedule::default();
        let now = Instant::now();
        for peer in 0..400 {
            retries.finished(peer, 1, false, now);
        }
        assert_eq!(retries.entries.len(), CAPACITY);
    }
}
