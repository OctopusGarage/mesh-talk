//! The federation loop owns both slots. A slow destination cannot take both.
//! These are disposable hints; custody and history never wait on this queue.
use super::{Duration, Edge, EdgeKey, HashMap, Instant, PublicIdentity, SocketAddr};
use crate::service_output::live::{Stage, note};
use mesh_talk_core::{
    eventlog::ConversationId,
    postoffice::live::{Arrival, ArrivalSource},
};
use std::{cmp::Reverse, collections::VecDeque};

const FRESH: Duration = Duration::from_secs(120);
const CAPACITY: usize = 64;
const SLOTS: usize = 2;

#[derive(Clone, Copy)]
enum Turn {
    First,
    // A miss is authoritative for this offer. A failed connection isn't.
    Alternate(EdgeKey),
    AfterTransport,
}

struct Queued {
    arrival: Arrival,
    turn: Turn,
    expires: Instant,
    // An earlier discovery or a healthy alternate can wake this before the deadline.
    wake: Option<Instant>,
}

// Apart from a learned hop, every offer of a given direction has the
// same ranking and excludes at most one neighbour. Compute the best two
// once per direction per dispatch turn, even with 64 parked offers.
struct Candidates {
    ready: [Option<EdgeKey>; 2],
    next: Option<Instant>,
}

// A burst from many mailboxes shares one recovery attempt per direction.
// Retain failure history beyond the first deadline so an unreachable
// neighbour cannot get a new fast retry for every arriving envelope.
struct TransportBackoff {
    retry_at: Instant,
    forget_at: Instant,
}

impl TransportBackoff {
    fn failed(now: Instant, repeated: bool) -> Self {
        Self {
            retry_at: now + Duration::from_secs(if repeated { 30 } else { 1 }),
            forget_at: now + FRESH,
        }
    }
}

#[derive(Default)]
pub(super) struct Dispatch {
    pending: VecDeque<Queued>,
    recent_next: bool,
    active: HashMap<ConversationId, EdgeKey>,
    learned: HashMap<(ConversationId, ArrivalSource), (EdgeKey, Instant)>,
    unavailable: HashMap<(EdgeKey, ArrivalSource), TransportBackoff>,
}

pub(super) struct Attempt {
    pub arrival: Arrival,
    pub peer: PublicIdentity,
    pub addr: SocketAddr,
    first: bool,
    expires: Instant,
}

impl Dispatch {
    pub fn has_room(&self) -> bool {
        self.pending.len() + self.active.len() < CAPACITY || self.replacement().is_some()
    }

    fn replacement(&self) -> Option<usize> {
        // Prefer retiring a parked hint. During a burst, both slots
        // may be busy before any pending work has been examined. Let
        // the newest untried hint yield its place, preserving the head
        // and admitted retries. Durable repair covers a displaced ID.
        self.pending
            .iter()
            .enumerate()
            .filter(|(_, job)| job.wake.is_some())
            .min_by_key(|(_, job)| job.expires)
            .map(|(index, _)| index)
            .or_else(|| {
                if self.active.is_empty() {
                    return None;
                }
                self.pending
                    .iter()
                    .rposition(|job| matches!(job.turn, Turn::First))
            })
    }

    pub fn enqueue(&mut self, arrival: Arrival) {
        let stage = match arrival.source {
            ArrivalSource::Federation => return,
            ArrivalSource::Participant => Stage::Local,
            ArrivalSource::Upstream => Stage::Received,
        };
        note(stage, Duration::ZERO);
        if self.pending.len() + self.active.len() == CAPACITY {
            let Some(index) = self.replacement() else {
                return;
            };
            self.pending.remove(index);
        }
        self.pending.push_back(Queued {
            arrival,
            turn: Turn::First,
            expires: Instant::now() + FRESH,
            wake: None,
        });
    }

    // Called after next() drains immediately eligible work. Busy slots wake
    // on completion, so an earlier due time cannot spin the federation loop.
    pub fn deadline(&self) -> Option<Instant> {
        if self.active.len() == SLOTS {
            return None;
        }
        self.pending.iter().filter_map(|job| job.wake).min()
    }

    fn available_at(
        &self,
        key: EdgeKey,
        edge: &Edge,
        source: ArrivalSource,
        now: Instant,
    ) -> Option<Instant> {
        if self.active.values().any(|busy| *busy == key)
            || (now.saturating_duration_since(edge.observed) >= FRESH
                && edge
                    .last_success
                    .is_none_or(|last| now.saturating_duration_since(last) >= FRESH))
        {
            return None;
        }
        let route = edge.route_ready_at();
        Some(
            self.unavailable
                .get(&(key, source))
                .map_or(route, |hold| route.max(hold.retry_at)),
        )
    }

    fn candidates(
        &self,
        edges: &HashMap<EdgeKey, Edge>,
        source: ArrivalSource,
        now: Instant,
    ) -> Candidates {
        let mut next = None;
        let mut best = [None, None];
        for (&key, edge) in edges {
            let Some(due) = self.available_at(key, edge, source, now) else {
                continue;
            };
            if due > now {
                next = Some(next.unwrap_or(due).min(due));
                continue;
            }
            let rank = (Reverse(edge.last_success), Reverse(edge.observed), key);
            if best[0].is_none_or(|old| rank < old) {
                best[1] = best[0];
                best[0] = Some(rank);
            } else if best[1].is_none_or(|old| rank < old) {
                best[1] = Some(rank);
            }
        }
        Candidates {
            ready: best.map(|entry| entry.map(|(_, _, key)| key)),
            next,
        }
    }

    pub fn next_with_return_route(
        &mut self,
        edges: &HashMap<EdgeKey, Edge>,
        local: impl Fn(&ConversationId) -> bool,
        participant: impl Fn(&ConversationId) -> Option<PublicIdentity>,
        now: Instant,
    ) -> Option<Attempt> {
        if self.pending.is_empty() || self.active.len() >= SLOTS {
            return None;
        }
        self.learned.retain(|_, (_, until)| *until > now);
        self.unavailable
            .retain(|(k, _), hold| hold.forget_at > now && edges.contains_key(k));
        let (mut outbound, mut inbound) = (None, None);
        // The attempt timeout starts at dispatch. Bound head-of-line
        // waiting as well: alternate the newest eligible offer with the
        // oldest. Skipping a busy mailbox must not reorder either end.
        let recent = self.recent_next;
        let mut skipped = 0;
        while skipped < self.pending.len() {
            let index = if recent {
                self.pending.len() - 1 - skipped
            } else {
                skipped
            };
            let job = &self.pending[index];
            let arrival = job.arrival;
            let scope = arrival.mailbox;
            if now >= job.expires || (arrival.source == ArrivalSource::Participant && local(&scope))
            {
                self.pending.remove(index);
                continue;
            }
            skipped += 1;
            if self.active.contains_key(&scope) {
                self.pending[index].wake = None;
                continue;
            }
            // Discovery allows a handshake even when the first history
            // exchange is stuck. No locator is sent before mutual authentication.
            let cache = match arrival.source {
                ArrivalSource::Participant => &mut outbound,
                ArrivalSource::Upstream => &mut inbound,
                ArrivalSource::Federation => continue,
            };
            let allowed =
                |key: &EdgeKey| !matches!(job.turn, Turn::Alternate(previous) if previous == *key);
            // An export can identify the return neighbour before our first
            // successful import. Never dial an inbound socket's source port.
            let reverse = if arrival.source == ArrivalSource::Upstream {
                participant(&scope).map(|peer| (peer.ed25519_pub, peer.x25519_pub))
            } else {
                None
            };
            let learned = self
                .learned
                .get(&(scope, arrival.source))
                .map(|(key, _)| *key);
            let preferred = reverse
                .into_iter()
                .chain(learned)
                .filter(allowed)
                .find(|key| {
                    edges
                        .get(key)
                        .and_then(|edge| self.available_at(*key, edge, arrival.source, now))
                        .is_some_and(|due| due <= now)
                });
            let choice = preferred.or_else(|| {
                let routes =
                    cache.get_or_insert_with(|| self.candidates(edges, arrival.source, now));
                routes.ready.into_iter().flatten().find(allowed)
            });
            let Some(key) = choice else {
                // Waiting spends no attempt and owns no connection. A busy
                // neighbour wakes on completion, never on a short poll.
                let retry = cache.as_ref().and_then(|routes| routes.next);
                self.pending[index].wake = Some(retry.unwrap_or(job.expires).min(job.expires));
                continue;
            };
            let edge = &edges[&key];
            let job = self.pending.remove(index).expect("selected offer");
            self.recent_next = !recent && !self.pending.is_empty();
            self.active.insert(scope, key);
            return Some(Attempt {
                arrival,
                addr: edge.next_route(now),
                peer: edge.peer.clone(),
                first: matches!(job.turn, Turn::First),
                expires: job.expires,
            });
        }
        None
    }

    pub fn finish(&mut self, attempt: Attempt, accepted: bool, failed: bool, now: Instant) {
        let scope = attempt.arrival.mailbox;
        let key = self.active.remove(&scope).expect("active handoff");
        let outcome = match (accepted, failed, attempt.arrival.source) {
            (true, _, ArrivalSource::Upstream) => Stage::Returned,
            (true, _, _) => Stage::Forwarded,
            (_, true, _) => Stage::Failed,
            _ => Stage::NoRoute,
        };
        note(
            outcome,
            now.saturating_duration_since(attempt.expires - FRESH),
        );
        let direction = (key, attempt.arrival.source);
        if failed {
            let repeated = self
                .unavailable
                .get(&direction)
                .is_some_and(|hold| hold.forget_at > now);
            self.unavailable
                .insert(direction, TransportBackoff::failed(now, repeated));
        } else {
            // A definite miss also proves that the link recovered. The
            // offer itself still cannot use this neighbour again.
            self.unavailable.remove(&direction);
        }
        let route = (scope, attempt.arrival.source);
        self.learned.remove(&route);
        if accepted {
            if self.learned.len() < 256 {
                self.learned.insert(route, (key, now + FRESH));
            }
        } else if attempt.first && now < attempt.expires {
            // Keep the original admission order. A miss on every
            // recent turn must not spend the ordinary turn as well.
            let index = self
                .pending
                .partition_point(|job| job.expires <= attempt.expires);
            self.pending.insert(
                index,
                Queued {
                    arrival: attempt.arrival,
                    turn: if failed {
                        Turn::AfterTransport
                    } else {
                        Turn::Alternate(key)
                    },
                    expires: attempt.expires,
                    wake: None,
                },
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::federation_runtime::observe_edge;
    use mesh_talk_core::eventlog::EventId;

    impl Dispatch {
        fn next(
            &mut self,
            edges: &HashMap<EdgeKey, Edge>,
            local: impl Fn(&ConversationId) -> bool,
            now: Instant,
        ) -> Option<Attempt> {
            self.next_with_return_route(edges, local, |_| None, now)
        }
    }

    fn hint(n: u8) -> Arrival {
        Arrival {
            source: ArrivalSource::Participant,
            id: EventId::new([n; 32]),
            mailbox: ConversationId::new([n; 32]),
        }
    }
    fn edge(edges: &mut HashMap<EdgeKey, Edge>, n: u8) {
        observe_edge(
            edges,
            ([127, 0, 0, 1], 8000 + u16::from(n)).into(),
            PublicIdentity {
                ed25519_pub: [n; 32],
                x25519_pub: [n; 32],
            },
        );
    }

    #[test]
    fn route_backoff_delays_but_does_not_discard_committed_mail() {
        let mut edges = HashMap::new();
        edge(&mut edges, 1);
        let e = edges.values_mut().next().unwrap();
        let mut queue = Dispatch::default();
        queue.enqueue(hint(7));
        let now = Instant::now();
        e.route_failed(e.preferred_addr, now);
        let due = e.ready_at();
        assert!(queue.next(&edges, |_| false, now).is_none());
        assert_eq!(queue.deadline(), Some(due));
        assert!(
            queue
                .next(&edges, |_| false, due - Duration::from_millis(1))
                .is_none()
        );
        let offer = queue
            .next(&edges, |_| false, due)
            .expect("original hint at route recovery");
        assert_eq!(offer.arrival.id, hint(7).id);
        assert_eq!(queue.deadline(), None);
        queue.finish(offer, true, false, due);
        assert!(queue.next(&edges, |_| false, due).is_none());
        assert!(queue.pending.is_empty());
    }

    #[test]
    fn discovery_can_wake_a_cold_offer_and_transport_keeps_its_retry_budget() {
        let mut queue = Dispatch::default();
        queue.enqueue(hint(8));
        let mut edges = HashMap::new();
        assert!(queue.next(&edges, |_| false, Instant::now()).is_none());
        edge(&mut edges, 1);
        let now = Instant::now();
        let first = queue.next(&edges, |_| false, now).expect("cold discovery");
        queue.finish(first, false, true, now);
        assert!(
            queue
                .next(&edges, |_| false, now + Duration::from_millis(999))
                .is_none()
        );
        let due = now + Duration::from_secs(1);
        assert_eq!(queue.deadline(), Some(due));
        let last = queue
            .next(&edges, |_| false, due)
            .expect("second attempt on the only route");
        assert_eq!(last.arrival.id, hint(8).id);
        queue.finish(last, false, true, due);
        assert!(
            queue
                .next(&edges, |_| false, due + Duration::from_secs(30))
                .is_none()
        );
        assert!(queue.pending.is_empty());
    }

    #[test]
    fn a_failing_neighbour_only_gets_one_fast_probe_across_mailboxes() {
        let mut edges = HashMap::new();
        edge(&mut edges, 1);
        let mut queue = Dispatch::default();
        let returned = |n| Arrival {
            source: ArrivalSource::Upstream,
            ..hint(n)
        };
        queue.enqueue(returned(7));
        let now = Instant::now();
        let first = queue.next(&edges, |_| false, now).unwrap();
        queue.finish(first, false, true, now);
        queue.enqueue(returned(8));
        assert!(queue.next(&edges, |_| false, now).is_none());
        let probe_at = now + Duration::from_secs(1);
        assert_eq!(queue.deadline(), Some(probe_at));
        let retry = queue.next(&edges, |_| false, probe_at).unwrap();
        assert_eq!(retry.arrival.id, hint(7).id);
        assert!(queue.next(&edges, |_| false, probe_at).is_none());
        queue.finish(retry, false, true, probe_at);
        let recovery = probe_at + Duration::from_secs(30);
        assert!(
            queue
                .next(&edges, |_| false, recovery - Duration::from_millis(1))
                .is_none()
        );
        assert_eq!(queue.deadline(), Some(recovery));
        let next = queue.next(&edges, |_| false, recovery).unwrap();
        assert_eq!(next.arrival.id, hint(8).id);
        queue.finish(next, true, false, recovery);
        queue.enqueue(returned(9));
        let fresh = queue.next(&edges, |_| false, recovery).unwrap();
        queue.finish(fresh, false, true, recovery);
        assert!(queue.next(&edges, |_| false, recovery).is_none());
        assert_eq!(queue.deadline(), Some(recovery + Duration::from_secs(1)));
    }

    #[test]
    fn parked_hint_wakes_on_an_alternate_and_rechecks_the_local_exporter() {
        let mut queue = Dispatch::default();
        let mut edges = HashMap::new();
        edge(&mut edges, 1);
        let e = edges.values_mut().next().unwrap();
        e.route_failed(e.preferred_addr, Instant::now());
        queue.enqueue(hint(1));
        queue.enqueue(hint(2));
        assert!(queue.next(&edges, |_| false, Instant::now()).is_none());
        let due = queue.deadline().unwrap();
        edge(&mut edges, 2);
        let now = Instant::now();
        assert!(now < due);
        let offer = queue.next(&edges, |s| *s == hint(1).mailbox, now).unwrap();
        assert_eq!(offer.arrival.id, hint(2).id);
        assert_eq!(offer.addr.port(), 8002);
        queue.finish(offer, true, false, now);
        assert!(queue.next(&edges, |_| false, due).is_none());
        assert!(queue.deadline().is_none());
    }

    #[test]
    fn offline_hints_have_a_hard_bound_and_retire_without_extending_the_deadline() {
        let mut queue = Dispatch::default();
        let edges = HashMap::new();
        for i in 0..CAPACITY {
            queue.enqueue(hint(i as u8));
        }
        let now = Instant::now();
        assert!(!queue.has_room());
        assert!(queue.next(&edges, |_| false, now).is_none());
        assert!(queue.has_room());
        let until = queue.deadline().unwrap();
        assert!(
            queue
                .next(&edges, |_| false, now + Duration::from_secs(10))
                .is_none()
        );
        assert_eq!(queue.deadline(), Some(until));
        queue.enqueue(hint(99));
        assert_eq!(queue.pending.len(), CAPACITY);
        assert!(queue.pending.iter().any(|p| p.arrival.id == hint(99).id));
        assert!(!queue.pending.iter().any(|p| p.arrival.id == hint(0).id));
        assert!(
            queue
                .next(&edges, |_| false, Instant::now() + FRESH)
                .is_none()
        );
        assert!(queue.pending.is_empty());
        assert!(queue.deadline().is_none());
    }

    #[test]
    fn occupied_slots_wait_for_completion_even_when_a_route_becomes_due() {
        let mut edges = HashMap::new();
        edge(&mut edges, 1);
        edge(&mut edges, 2);
        let now = Instant::now();
        let due = now + Duration::from_secs(1);
        let mut queue = Dispatch::default();
        for key in edges.keys() {
            queue.unavailable.insert(
                (*key, ArrivalSource::Upstream),
                TransportBackoff::failed(now, false),
            );
        }
        queue.enqueue(Arrival {
            source: ArrivalSource::Upstream,
            ..hint(7)
        });
        queue.enqueue(hint(8));
        queue.enqueue(hint(9));
        let a = queue.next(&edges, |_| false, now).unwrap();
        assert_eq!(queue.deadline(), Some(due));
        let b = queue.next(&edges, |_| false, now).unwrap();
        assert!(queue.deadline().is_none());
        assert!(queue.next(&edges, |_| false, due).is_none());
        assert!(queue.deadline().is_none());
        queue.finish(a, true, false, due);
        let c = queue.next(&edges, |_| false, due).unwrap();
        assert_eq!(c.arrival.id, hint(7).id);
        queue.finish(b, true, false, due);
        queue.finish(c, true, false, due);
        assert!(queue.deadline().is_none());
    }

    #[test]
    fn a_negative_reply_never_retries_the_same_neighbour() {
        let mut queue = Dispatch::default();
        let mut edges = HashMap::new();
        edge(&mut edges, 1);
        queue.enqueue(hint(7));
        let now = Instant::now();
        let offer = queue.next(&edges, |_| false, now).unwrap();
        queue.finish(offer, false, false, now);
        assert!(
            queue
                .next(&edges, |_| false, now + Duration::from_secs(31))
                .is_none()
        );
        edge(&mut edges, 2);
        let later = now + Duration::from_secs(32);
        let second = queue.next(&edges, |_| false, later).unwrap();
        assert_eq!(second.addr.port(), 8002);
        queue.finish(second, false, false, later);
        assert!(queue.pending.is_empty());
    }

    #[test]
    fn cold_discovery_can_offer_before_first_inventory_and_retry_another_peer_once() {
        let mut edges = HashMap::new();
        for n in 1..=3 {
            edge(&mut edges, n);
        }
        let now = Instant::now();
        let mut queue = Dispatch::default();
        queue.enqueue(hint(1));
        let first = queue.next(&edges, |_| false, now).unwrap();
        let key = first.peer.clone();
        queue.finish(first, false, true, now);
        let other = queue.next(&edges, |_| false, now).unwrap();
        assert_ne!(other.peer, key);
        queue.finish(other, false, false, now);
        assert!(queue.next(&edges, |_| false, now).is_none());
        queue.enqueue(hint(2));
        assert!(queue.next(&edges, |_| false, now + FRESH).is_none());
    }

    #[test]
    fn upstream_prefers_the_export_sender_but_still_checks_each_candidate() {
        let mut edges = HashMap::new();
        edge(&mut edges, 1);
        edge(&mut edges, 2);
        let now = Instant::now();
        let sender = ([1; 32], [1; 32]);
        let recent = ([2; 32], [2; 32]);
        edges.get_mut(&recent).unwrap().last_success = Some(now);
        let mut queue = Dispatch::default();
        let reply = Arrival {
            source: ArrivalSource::Upstream,
            ..hint(3)
        };
        let preferred = |scope: &ConversationId| {
            assert_eq!(*scope, reply.mailbox);
            Some(edges[&sender].peer.clone())
        };
        let take = |q: &mut Dispatch| {
            q.next_with_return_route(&edges, |_| false, preferred, now)
                .unwrap()
        };
        queue.enqueue(reply);
        let first = take(&mut queue);
        assert_eq!(first.peer, edges[&sender].peer);
        queue.finish(first, false, false, now);
        let alternate = take(&mut queue);
        assert_eq!(alternate.peer, edges[&recent].peer);
        queue.finish(alternate, true, false, now);
        queue.enqueue(reply);
        let fresh = take(&mut queue);
        assert_eq!(fresh.peer, edges[&sender].peer);
        queue.finish(fresh, false, true, now);
        let recovery = take(&mut queue);
        assert_eq!(recovery.peer, edges[&recent].peer);
        queue.finish(recovery, true, false, now);
        queue.enqueue(reply);
        let held = take(&mut queue);
        assert_eq!(held.peer, edges[&recent].peer);
        queue.finish(held, true, false, now);
        queue.enqueue(hint(4));
        let local = queue
            .next_with_return_route(&edges, |_| false, |_| panic!("wrong direction"), now)
            .unwrap();
        assert_eq!(local.peer, edges[&recent].peer);
    }

    #[test]
    fn return_hints_survive_an_active_exporter_and_isolate_legacy_failures() {
        let mut edges = HashMap::new();
        edge(&mut edges, 1);
        let mut queue = Dispatch::default();
        let now = Instant::now();
        let local = hint(1);
        queue.enqueue(Arrival {
            source: ArrivalSource::Federation,
            ..local
        });
        assert!(queue.pending.is_empty());
        queue.enqueue(Arrival {
            source: ArrivalSource::Upstream,
            ..local
        });
        let attempt = queue.next(&edges, |_| true, now).unwrap();
        queue.finish(attempt, false, true, now);
        queue.enqueue(local);
        let outbound = queue.next(&edges, |_| false, now).unwrap();
        assert_eq!(outbound.arrival.source, ArrivalSource::Participant);
        queue.finish(outbound, true, false, now);
        assert!(queue.next(&edges, |_| false, now).is_none());
    }

    #[test]
    fn a_full_live_queue_serves_new_mail_and_preserves_the_waiting_head() {
        let mut edges = HashMap::new();
        edge(&mut edges, 1);
        edge(&mut edges, 2);
        let mut queue = Dispatch::default();
        queue.enqueue(hint(0));
        let a = queue.next(&edges, |_| false, Instant::now()).unwrap();
        queue.enqueue(hint(1));
        let b = queue.next(&edges, |_| false, Instant::now()).unwrap();
        for i in 2..CAPACITY {
            queue.enqueue(hint(i as u8));
        }
        assert!(
            queue.has_room(),
            "accept a new hint while both slots are busy"
        );
        assert_eq!(queue.deadline(), None);
        let mut busy = a;
        for i in 0..12 {
            let fresh = Arrival {
                source: ArrivalSource::Upstream,
                ..hint(100 + i)
            };
            queue.enqueue(fresh);
            assert!(queue.pending.len() + queue.active.len() <= CAPACITY);
            queue.finish(busy, true, false, Instant::now());
            let old = queue.next(&edges, |_| false, Instant::now()).unwrap();
            assert_eq!(old.arrival.id, hint(2 + i).id);
            queue.finish(old, true, false, Instant::now());
            busy = queue.next(&edges, |_| false, Instant::now()).unwrap();
            assert_eq!(busy.arrival.id, fresh.id);
            assert_eq!(busy.arrival.source, ArrivalSource::Upstream);
        }
        queue.finish(busy, true, false, Instant::now());
        queue.finish(b, true, false, Instant::now());
    }

    #[test]
    fn recent_misses_leave_the_oldest_eligible_offer_in_place() {
        let mut edges = HashMap::new();
        edge(&mut edges, 1);
        edge(&mut edges, 2);
        let mut queue = Dispatch::default();
        for i in 0..12 {
            queue.enqueue(hint(i));
        }
        let next = |q: &mut Dispatch| q.next(&edges, |_| false, Instant::now()).unwrap();
        for i in 0..12 {
            let old = next(&mut queue);
            assert_eq!(old.arrival.id, hint(i).id);
            queue.finish(old, true, false, Instant::now());
            queue.enqueue(hint(100 + i));
            let recent = next(&mut queue);
            assert_eq!(recent.arrival.id, hint(100 + i).id);
            queue.finish(recent, false, false, Instant::now());
        }
        assert_eq!(queue.pending.len(), 12);
    }

    #[test]
    fn occupied_peer_and_mailbox_do_not_block_a_second_direction() {
        let mut edges = HashMap::new();
        edge(&mut edges, 1);
        let mut queue = Dispatch::default();
        for n in [1, 1, 2, 3] {
            queue.enqueue(hint(n));
        }
        let first = queue.next(&edges, |_| false, Instant::now()).unwrap();
        assert!(queue.next(&edges, |_| false, Instant::now()).is_none());
        edge(&mut edges, 2);
        let second = queue.next(&edges, |_| false, Instant::now()).unwrap();
        assert_ne!(first.peer, second.peer);
        // The newest free mailbox gets the second slot. The earlier
        // one keeps its place for the next ordinary turn.
        assert_eq!(second.arrival.mailbox, hint(3).mailbox);
        assert!(queue.next(&edges, |_| false, Instant::now()).is_none());
        queue.finish(second, true, false, Instant::now());
        queue.finish(first, false, false, Instant::now());
        // An outlet activated during the first attempt. Drop both waiting
        // offers for that scope and let the upstream writer take over.
        let third = queue
            .next(&edges, |s| *s == hint(1).mailbox, Instant::now())
            .unwrap();
        assert_eq!(third.arrival.mailbox, hint(2).mailbox);
        assert!(
            queue
                .next(&edges, |s| *s == hint(1).mailbox, Instant::now())
                .is_none()
        );
        assert!(queue.pending.is_empty());
    }
}
