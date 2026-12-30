//! The federation loop owns both slots. A slow destination cannot take both.
//! These are disposable hints; custody and history never wait on this queue.
use super::{Duration, Edge, EdgeKey, HashMap, Instant, PublicIdentity, SocketAddr};
use mesh_talk_core::{
    eventlog::ConversationId,
    postoffice::live::{Arrival, ArrivalSource},
};
use std::collections::VecDeque;

const FRESH: Duration = Duration::from_secs(120);
const CAPACITY: usize = 64;
const SLOTS: usize = 2;

#[derive(Default)]
pub(super) struct Dispatch {
    pending: VecDeque<(Arrival, Option<EdgeKey>)>,
    active: HashMap<ConversationId, EdgeKey>,
    learned: HashMap<(ConversationId, ArrivalSource), (EdgeKey, Instant)>,
    unavailable: HashMap<(EdgeKey, ArrivalSource), Instant>,
}

pub(super) struct Attempt {
    pub arrival: Arrival,
    pub peer: PublicIdentity,
    pub addr: SocketAddr,
    first: bool,
}

impl Dispatch {
    pub fn has_room(&self) -> bool {
        self.pending.len() + self.active.len() < CAPACITY
    }

    pub fn enqueue(&mut self, arrival: Arrival) {
        if arrival.source != ArrivalSource::Federation && self.has_room() {
            self.pending.push_back((arrival, None));
        }
    }

    pub fn next(
        &mut self,
        edges: &HashMap<EdgeKey, Edge>,
        local: impl Fn(&ConversationId) -> bool,
        now: Instant,
    ) -> Option<Attempt> {
        if self.pending.is_empty() || self.active.len() >= SLOTS {
            return None;
        }
        self.learned.retain(|_, (_, until)| *until > now);
        self.unavailable
            .retain(|(k, _), until| *until > now && edges.contains_key(k));
        for _ in 0..self.pending.len() {
            let (arrival, tried) = self.pending.pop_front()?;
            let scope = arrival.mailbox;
            if self.active.contains_key(&scope) {
                self.pending.push_back((arrival, tried));
                continue;
            }
            if arrival.source == ArrivalSource::Participant && local(&scope) {
                continue;
            }
            let previous = self
                .learned
                .get(&(scope, arrival.source))
                .map(|(key, _)| key);
            // Recent discovery allows a handshake even when the first history
            // exchange is stuck. No locator is sent before mutual authentication.
            let best = edges
                .iter()
                .filter(|(key, edge)| {
                    Some(**key) != tried
                        && !self.unavailable.contains_key(&(**key, arrival.source))
                        && (now.saturating_duration_since(edge.observed) < FRESH
                            || edge
                                .last_success
                                .is_some_and(|t| now.saturating_duration_since(t) < FRESH))
                        && edge.routes.values().any(|route| route.retry_at <= now)
                })
                .min_by_key(|(key, edge)| {
                    (
                        self.active.values().any(|busy| busy == *key),
                        Some(*key) != previous,
                        std::cmp::Reverse(edge.last_success),
                        std::cmp::Reverse(edge.observed),
                        **key,
                    )
                });
            let Some((key, edge)) = best else { continue };
            if self.active.values().any(|busy| busy == key) {
                self.pending.push_back((arrival, tried));
                continue;
            }
            self.active.insert(scope, *key);
            return Some(Attempt {
                arrival,
                addr: edge.next_route(now),
                peer: edge.peer.clone(),
                first: tried.is_none(),
            });
        }
        None
    }

    pub fn finish(&mut self, attempt: Attempt, accepted: bool, failed: bool, now: Instant) {
        let scope = attempt.arrival.mailbox;
        let key = self.active.remove(&scope).expect("active handoff");
        let route = (scope, attempt.arrival.source);
        self.learned.remove(&route);
        if accepted {
            if self.learned.len() < 256 {
                self.learned.insert(route, (key, now + FRESH));
            }
        } else {
            if failed {
                self.unavailable
                    .insert((key, attempt.arrival.source), now + Duration::from_secs(30));
            }
            if attempt.first {
                self.pending.push_front((attempt.arrival, Some(key)));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::federation_runtime::observe_edge;
    use mesh_talk_core::eventlog::EventId;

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
        assert_eq!(second.arrival.mailbox, hint(2).mailbox);
        assert!(queue.next(&edges, |_| false, Instant::now()).is_none());
        queue.finish(second, true, false, Instant::now());
        queue.finish(first, false, false, Instant::now());
        // An outlet activated during the first attempt. Drop both waiting
        // offers for that scope and let the upstream writer take over.
        let third = queue
            .next(&edges, |s| *s == hint(1).mailbox, Instant::now())
            .unwrap();
        assert_eq!(third.arrival.mailbox, hint(3).mailbox);
        assert!(
            queue
                .next(&edges, |s| *s == hint(1).mailbox, Instant::now())
                .is_none()
        );
        assert!(queue.pending.is_empty());
    }
}
