//! Local retry policy for transfers, authentication and delivery repair.
//! Work ownership and durable completion remain with the calling node.
use std::time::Duration;

const CAPACITY: usize = 256;

pub(super) struct DeliveryPacing;

impl mesh_connect::retry::RetryPolicy for DeliveryPacing {
    const CAPACITY: usize = CAPACITY;
    const FAILURE_CEILING: Duration = Duration::from_secs(15);
    const PROGRESS_DELAY: Duration = Duration::from_millis(500);
    const JITTER_MS: u32 = 250;
}

pub(super) type RetrySchedule<K, R> = mesh_connect::retry::RetrySchedule<K, R, DeliveryPacing>;

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;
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
        assert_eq!(retries.retained(), CAPACITY * 2);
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
        assert_eq!(
            hints.status(&"event").unwrap().next,
            now + Duration::from_secs(300)
        );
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
        assert_eq!(retries.status(&"peer").unwrap().failures, 1);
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
        let deadline = retries.status(&"peer").unwrap().next;
        let failures = retries.status(&"peer").unwrap().failures;
        retries.defer(&"peer", token, Duration::from_secs(5), now);
        assert_eq!(retries.status(&"peer").unwrap().failures, failures);
        assert_eq!(retries.status(&"peer").unwrap().next, deadline);
        assert!(!retries.status(&"peer").unwrap().reserved);
        assert!(!retries.ready(&"peer", &1, now + Duration::from_secs(10)));
        assert!(retries.ready(&"peer", &2, now));
        let replacement = retries.reserve("peer", 2, now).unwrap().0;
        retries.defer(&"peer", token, Duration::from_secs(300), now);
        assert!(retries.owns(&"peer", replacement));
        assert_eq!(retries.status(&"peer").unwrap().failures, 0);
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
        assert_eq!(retries.status(&"peer").unwrap().failures, 0);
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
        assert_eq!(retries.status(&"file").unwrap().failures, 0);
        let completed = now + Duration::from_secs(20);
        retries.complete(&"file", token, false, completed);
        assert_eq!(retries.status(&"file").unwrap().failures, 1);
        retries.complete(&"file", token, false, completed + Duration::from_secs(1));
        assert_eq!(retries.status(&"file").unwrap().failures, 1);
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
            assert_eq!(retries.retained(), 0);
        }
    }

    #[test]
    fn replaced_routes_and_clear_reject_old_completion_tokens() {
        let mut retries = RetrySchedule::default();
        let now = Instant::now();
        let first = retries.reserve("file", 1, now).unwrap().0;
        let replacement = retries.reserve("file", 2, now).unwrap().0;
        retries.complete(&"file", first, false, now);
        assert!(retries.owns(&"file", replacement));
        assert_eq!(retries.status(&"file").unwrap().failures, 0);
        retries.clear();
        let fresh = retries.reserve("file", 1, now).unwrap().0;
        assert_ne!(first, fresh);
        retries.complete(&"file", first, true, now);
        assert!(retries.owns(&"file", fresh));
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
        assert_eq!(retries.retained(), CAPACITY);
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
        assert_eq!(retries.retained(), CAPACITY);
        for key in 0..CAPACITY {
            assert!(!retries.ready(&key, &1, now));
        }
        assert!(
            retries
                .reserve(CAPACITY, 1, now + Duration::from_secs(2))
                .is_some()
        );
        assert_eq!(retries.retained(), CAPACITY);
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
        assert_eq!(retries.retained(), CAPACITY);
    }
}
