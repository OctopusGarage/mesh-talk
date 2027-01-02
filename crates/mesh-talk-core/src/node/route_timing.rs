//! Bounded latency estimates for authenticated route attempts.

use std::{
    collections::HashMap,
    net::SocketAddr,
    time::{Duration, Instant},
};

const MAX_ROUTES: usize = 256;

/// Successful authenticated endpoints are advisory, just like route timings.
/// Retain the most recently successful devices within the same hint budget.
#[derive(Default)]
pub(super) struct PreferredRoutes {
    entries: HashMap<String, (SocketAddr, u64)>,
    sequence: u64,
}

impl PreferredRoutes {
    pub(super) fn insert(&mut self, device: String, address: SocketAddr) {
        self.sequence = self.sequence.wrapping_add(1);
        if !self.entries.contains_key(&device) && self.entries.len() >= MAX_ROUTES {
            let oldest = self
                .entries
                .iter()
                .min_by_key(|(_, (_, updated))| *updated)
                .map(|(device, _)| device.clone());
            if let Some(oldest) = oldest {
                self.entries.remove(&oldest);
            }
        }
        self.entries.insert(device, (address, self.sequence));
    }

    pub(super) fn get(&self, device: &str) -> Option<&SocketAddr> {
        self.entries.get(device).map(|(address, _)| address)
    }

    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.entries.len()
    }
}
const MIN_DEADLINE: Duration = Duration::from_secs(3);
const COLD_DEADLINE: Duration = Duration::from_secs(10);
pub(super) const MAX_AUTHENTICATION_DEADLINE: Duration = Duration::from_secs(20);
const MAX_DEADLINE: Duration = MAX_AUTHENTICATION_DEADLINE;
const MIN_CONTROL_DEADLINE: Duration = Duration::from_secs(15);
pub(super) const MAX_CONTROL_DEADLINE: Duration = Duration::from_secs(60);

/// Do not resume network work when a delayed wake made both the timer and
/// the operation ready. The owner decides whether to extend a soft deadline.
/// Preserve work completed by a poll that started on time, including commits.
/// Borrow the pinned operation so a large dial only occupies its caller's frame.
pub(super) async fn poll_before<F: Future>(
    deadline: tokio::time::Instant,
    mut work: std::pin::Pin<&mut F>,
) -> Option<F::Output> {
    let guarded = std::future::poll_fn(|cx| {
        if tokio::time::Instant::now() >= deadline {
            return std::task::Poll::Ready(None);
        }
        work.as_mut().poll(cx).map(Some)
    });
    tokio::time::timeout_at(deadline, guarded)
        .await
        .ok()
        .flatten()
}

struct Estimate {
    observed_at: Instant,
    authentication: Option<Sample>,
    control: Option<Sample>,
    backoff: Duration,
    control_backoff: Duration,
    updated: u64,
    authentication_updated: u64,
    control_updated: u64,
}

impl Estimate {
    // A new authentication can reveal a slower path before the next complete
    // control exchange. Once that exchange succeeds, prefer its direct sample.
    fn newer_authentication_cost(&self) -> Duration {
        if self.authentication_updated > self.control_updated {
            self.authentication
                .as_ref()
                .map_or(Duration::ZERO, Sample::margin)
                * 3
        } else {
            Duration::ZERO
        }
    }
}

pub(super) use mesh_connect::timing::Latency as Sample;

/// Performance hints only: these estimates never authorize a route or identity.
#[derive(Default)]
pub(super) struct RouteTimings {
    entries: HashMap<(String, SocketAddr), Estimate>,
    sequence: u64,
}

impl RouteTimings {
    /// Unclamped measured cost, separate from conservative protocol deadlines.
    /// Expired hints cannot pin an automatic route after network conditions change.
    pub(super) fn routing_cost(
        &self,
        device: &str,
        address: SocketAddr,
        now: Instant,
    ) -> Option<Duration> {
        let e = self.entries.get(&(device.to_owned(), address))?;
        if now.saturating_duration_since(e.observed_at) >= Duration::from_secs(120) {
            return None;
        }
        let measured = e
            .control
            .as_ref()
            .map_or(Duration::ZERO, Sample::margin)
            .max(e.newer_authentication_cost());
        let penalty = (e.backoff * 3).max(e.control_backoff);
        let cost = measured.max(penalty);
        (!cost.is_zero()).then_some(cost)
    }

    /// A failure penalty can demote a route, but cannot buy it extra time.
    pub(super) fn successful_cost(
        &self,
        device: &str,
        address: SocketAddr,
        now: Instant,
    ) -> Option<Duration> {
        let e = self.entries.get(&(device.to_owned(), address))?;
        if !e.backoff.is_zero() || !e.control_backoff.is_zero() {
            return None;
        }
        self.routing_cost(device, address, now)
    }

    pub(super) fn control_timed_out(&mut self, device: &str, address: SocketAddr) {
        let next = (self.control_deadline(device, address) * 2).min(MAX_CONTROL_DEADLINE);
        self.entry(device, address).control_backoff = next;
    }
    pub(super) fn deadline(&self, device: &str, address: SocketAddr) -> Duration {
        self.entries
            .get(&(device.to_owned(), address))
            .map_or(COLD_DEADLINE, |e| {
                e.authentication
                    .as_ref()
                    .map_or(COLD_DEADLINE, Sample::margin)
                    .max(e.backoff)
                    .clamp(MIN_DEADLINE, MAX_DEADLINE)
            })
    }

    pub(super) fn succeeded(&mut self, device: &str, address: SocketAddr, elapsed: Duration) {
        let e = self.entry(device, address);
        Sample::observe(&mut e.authentication, elapsed.min(MAX_DEADLINE));
        e.authentication_updated = e.updated;
        e.backoff = Duration::ZERO;
    }

    pub(super) fn control_deadline(&self, device: &str, address: SocketAddr) -> Duration {
        self.entries
            .get(&(device.to_owned(), address))
            .map_or(MIN_CONTROL_DEADLINE, |e| {
                // An exchange includes authentication and multiple sync/control round trips.
                let authentication = e.newer_authentication_cost();
                let control = e.control.as_ref().map_or(Duration::ZERO, Sample::margin);
                authentication
                    .max(e.backoff * 3)
                    .max(control * 2)
                    .max(e.control_backoff)
                    .clamp(MIN_CONTROL_DEADLINE, MAX_CONTROL_DEADLINE)
            })
    }

    pub(super) fn control_succeeded(
        &mut self,
        device: &str,
        address: SocketAddr,
        elapsed: Duration,
    ) {
        let e = self.entry(device, address);
        Sample::observe(&mut e.control, elapsed.min(MAX_CONTROL_DEADLINE));
        e.control_updated = e.updated;
        e.control_backoff = Duration::ZERO;
    }

    fn entry(&mut self, device: &str, address: SocketAddr) -> &mut Estimate {
        self.sequence = self.sequence.wrapping_add(1);
        let key = (device.to_owned(), address);
        if !self.entries.contains_key(&key) && self.entries.len() >= MAX_ROUTES {
            let oldest = self
                .entries
                .iter()
                .min_by_key(|(_, e)| e.updated)
                .map(|(key, _)| key.clone());
            if let Some(oldest) = oldest {
                self.entries.remove(&oldest);
            }
        }
        let e = self.entries.entry(key).or_insert(Estimate {
            observed_at: Instant::now(),
            authentication: None,
            control: None,
            backoff: Duration::ZERO,
            control_backoff: Duration::ZERO,
            updated: self.sequence,
            authentication_updated: 0,
            control_updated: 0,
        });
        e.observed_at = Instant::now();
        e.updated = self.sequence;
        e
    }

    pub(super) fn timed_out(&mut self, device: &str, address: SocketAddr) {
        let next = (self.deadline(device, address) * 2).min(MAX_DEADLINE);
        self.entry(device, address).backoff = next;
    }

    pub(super) fn clear(&mut self) {
        self.entries.clear();
    }
    #[cfg(test)]
    fn len(&self) -> usize {
        self.entries.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    fn route() -> std::net::SocketAddr {
        "127.0.0.1:47479".parse().unwrap()
    }
    #[test]
    fn origin_grace_ignores_failures_and_stale_observations() {
        let mut t = RouteTimings::default();
        let cost = |t: &RouteTimings| t.successful_cost("office", route(), Instant::now());
        assert_eq!(cost(&t), None);
        t.timed_out("office", route());
        assert_eq!(cost(&t), None);
        t.succeeded("office", route(), Duration::from_millis(300));
        assert!(cost(&t).is_some());
        t.control_timed_out("office", route());
        assert_eq!(cost(&t), None);
        t.control_succeeded("office", route(), Duration::from_secs(2));
        assert!(cost(&t).unwrap() >= Duration::from_secs(2));
        assert_eq!(
            t.successful_cost("office", route(), Instant::now() + Duration::from_secs(121)),
            None
        );
    }

    #[test]
    fn routing_cost_uses_unclamped_recent_samples_and_failure_penalties() {
        let mut timings = RouteTimings::default();
        let now = std::time::Instant::now();
        timings.control_succeeded("fast", route(), Duration::from_millis(20));
        timings.control_succeeded("slow", route(), Duration::from_millis(500));
        assert!(
            timings.routing_cost("fast", route(), now).unwrap()
                < timings.routing_cost("slow", route(), now).unwrap()
        );
        timings.control_timed_out("fast", route());
        assert!(
            timings.routing_cost("fast", route(), now).unwrap()
                > timings.routing_cost("slow", route(), now).unwrap()
        );
        assert!(
            timings
                .routing_cost("slow", route(), now + Duration::from_secs(121))
                .is_none()
        );
        timings.clear();
        assert!(timings.routing_cost("slow", route(), now).is_none());
    }

    #[test]
    fn routing_cost_keeps_slow_control_evidence_after_a_fast_dial() {
        let mut timings = RouteTimings::default();
        timings.control_succeeded("relay", route(), Duration::from_secs(4));
        let before = timings
            .routing_cost("relay", route(), Instant::now())
            .unwrap();
        timings.succeeded("relay", route(), Duration::from_millis(25));
        assert_eq!(
            timings.routing_cost("relay", route(), Instant::now()),
            Some(before)
        );
    }

    #[test]
    fn first_timeout_demotes_a_route_before_any_success() {
        let mut timings = RouteTimings::default();
        let now = Instant::now();
        timings.timed_out("dial", route());
        timings.control_timed_out("exchange", route());

        for peer in ["dial", "exchange"] {
            assert!(timings.routing_cost(peer, route(), now).unwrap() > Duration::from_secs(1));
            assert!(
                timings
                    .routing_cost(peer, route(), now + Duration::from_secs(121))
                    .is_none()
            );
        }
        timings.succeeded("dial", route(), Duration::from_millis(30));
        timings.control_succeeded("exchange", route(), Duration::from_millis(30));
        for peer in ["dial", "exchange"] {
            assert!(timings.routing_cost(peer, route(), now).unwrap() < Duration::from_secs(1));
        }
    }

    #[test]
    fn stalled_control_exchange_backs_off_even_when_authentication_is_fast() {
        let mut timings = RouteTimings::default();
        timings.succeeded("alice", route(), Duration::from_millis(50));
        timings.control_timed_out("alice", route());
        assert_eq!(
            timings.control_deadline("alice", route()),
            Duration::from_secs(30)
        );
        timings.succeeded("alice", route(), Duration::from_millis(50));
        assert_eq!(
            timings.control_deadline("alice", route()),
            Duration::from_secs(30)
        );
        for _ in 0..10 {
            timings.control_timed_out("alice", route());
        }
        assert_eq!(
            timings.control_deadline("alice", route()),
            Duration::from_secs(60)
        );
        timings.control_succeeded("alice", route(), Duration::from_millis(50));
        assert_eq!(
            timings.control_deadline("alice", route()),
            Duration::from_secs(15)
        );
    }
    #[test]
    fn fast_reused_exchanges_can_recover_from_old_slow_handshake_measurements() {
        let mut timings = RouteTimings::default();
        timings.succeeded("alice", route(), Duration::from_secs(8));
        assert_eq!(
            timings.control_deadline("alice", route()),
            Duration::from_secs(60)
        );
        for _ in 0..100 {
            timings.control_succeeded("alice", route(), Duration::from_millis(100));
        }
        assert_eq!(
            timings.control_deadline("alice", route()),
            Duration::from_secs(15)
        );
        timings.succeeded("alice", route(), Duration::from_secs(8));
        assert_eq!(
            timings.control_deadline("alice", route()),
            Duration::from_secs(60),
            "a new slow authentication must inform its in-flight exchange"
        );
    }
    #[test]
    fn unknown_routes_start_with_ten_seconds() {
        let timings = RouteTimings::default();
        assert_eq!(timings.deadline("alice", route()), Duration::from_secs(10));
    }
    #[test]
    fn never_successful_route_backs_off_after_real_timeouts() {
        let mut timings = RouteTimings::default();
        timings.timed_out("alice", route());
        assert_eq!(timings.deadline("alice", route()), Duration::from_secs(20));
        assert_eq!(timings.deadline("bob", route()), Duration::from_secs(10));
        timings.succeeded("alice", route(), Duration::from_millis(100));
        assert_eq!(timings.deadline("alice", route()), Duration::from_secs(3));
    }
    #[test]
    fn fast_routes_back_off_after_timeout_without_unbounded_growth() {
        let mut timings = RouteTimings::default();
        timings.succeeded("alice", route(), Duration::from_millis(100));
        assert_eq!(timings.deadline("alice", route()), Duration::from_secs(3));
        timings.timed_out("alice", route());
        assert_eq!(timings.deadline("alice", route()), Duration::from_secs(6));
        for _ in 0..10 {
            timings.timed_out("alice", route());
        }
        assert_eq!(timings.deadline("alice", route()), Duration::from_secs(20));
        timings.succeeded("alice", route(), Duration::from_millis(100));
        assert_eq!(timings.deadline("alice", route()), Duration::from_secs(3));
    }
    #[test]
    fn slow_and_variable_routes_get_margin_but_do_not_change_other_devices_or_ports() {
        let mut timings = RouteTimings::default();
        timings.succeeded("alice", route(), Duration::from_secs(4));
        assert!(timings.deadline("alice", route()) > Duration::from_secs(10));
        timings.succeeded("bob", route(), Duration::from_millis(50));
        assert_eq!(timings.deadline("bob", route()), Duration::from_secs(3));
        let other = "127.0.0.1:47480".parse().unwrap();
        assert_eq!(timings.deadline("bob", other), Duration::from_secs(10));
        let before = timings.deadline("bob", route());
        timings.succeeded("bob", route(), Duration::from_secs(3));
        assert!(timings.deadline("bob", route()) > before);
    }
    #[test]
    fn network_change_and_capacity_eviction_discard_old_estimates() {
        let mut timings = RouteTimings::default();
        timings.succeeded("alice", route(), Duration::from_millis(100));
        timings.clear();
        assert_eq!(timings.deadline("alice", route()), Duration::from_secs(10));
        for i in 0..300 {
            timings.succeeded(&format!("peer-{i}"), route(), Duration::from_millis(100));
        }
        assert_eq!(timings.len(), 256);
        assert_eq!(timings.deadline("peer-0", route()), Duration::from_secs(10));
        assert_eq!(
            timings.deadline("peer-299", route()),
            Duration::from_secs(3)
        );
    }
    #[test]
    fn complete_exchange_budget_adapts_without_penalizing_another_peer() {
        let mut timings = RouteTimings::default();
        assert_eq!(
            timings.control_deadline("alice", route()),
            Duration::from_secs(15)
        );
        timings.succeeded("alice", route(), Duration::from_secs(4));
        assert!(timings.control_deadline("alice", route()) > Duration::from_secs(15));
        timings.control_succeeded("alice", route(), Duration::from_secs(18));
        assert!(timings.control_deadline("alice", route()) >= Duration::from_secs(18));
        assert_eq!(
            timings.control_deadline("bob", route()),
            Duration::from_secs(15)
        );
        for _ in 0..100 {
            timings.control_succeeded("alice", route(), Duration::from_millis(50));
        }
        timings.succeeded("alice", route(), Duration::from_millis(50));
        timings.timed_out("alice", route());
        assert!(timings.control_deadline("alice", route()) <= Duration::from_secs(60));
        timings.clear();
        assert_eq!(
            timings.control_deadline("alice", route()),
            Duration::from_secs(15)
        );
    }
}
