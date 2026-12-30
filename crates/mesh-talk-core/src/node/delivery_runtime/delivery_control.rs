//! Control-route ownership and retry state for the delivery runtime.
//!
//! This module contains scheduling state only. Network authorization, durable
//! delivery and file transfer remain owned by the delivery runtime.
use super::*;

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(super) enum ControlWork {
    Destination(EventId),
    Receipt(EventId),
    Pull(String),
}

// Scheduling inputs only. Actual dials keep the current preferred address and
// authenticate the exact physical endpoint through the existing transport owner.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub(super) struct RelayRouteInput {
    pub(super) ed25519: [u8; 32],
    pub(super) x25519: [u8; 32],
    pub(super) account: Option<String>,
    pub(super) post_office: bool,
    pub(super) endpoints: crate::discovery::roster::SchedulingEndpoints,
}
impl RelayRouteInput {
    pub(super) fn observe(peer: &crate::discovery::roster::PeerRecord) -> Self {
        Self {
            ed25519: peer.public.ed25519_pub,
            x25519: peer.public.x25519_pub,
            account: peer.account_id.clone(),
            post_office: peer.post_office,
            endpoints: peer.scheduling_endpoints(),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct ControlRouteInput {
    pub(super) endpoints: std::collections::BTreeSet<(String, std::net::SocketAddr)>,
    pub(super) relays: std::collections::BTreeSet<RelayRouteInput>,
    pub(super) overlay: Option<u64>,
    pub(super) publicly_observed: bool,
    pub(super) policy_generation: u64,
    pub(super) demand_generation: u64,
}

pub(super) struct ControlRoutes {
    pub(super) peer: PublicIdentity,
    pub(super) relays: std::collections::BTreeSet<RelayRouteInput>,
    pub(super) endpoints: std::collections::BTreeSet<(String, std::net::SocketAddr)>,
    pub(super) overlay: Option<u64>,
    pub(super) publicly_observed: bool,
    pub(super) policy_generation: u64,
    pub(super) demand_generation: u64,
}

pub(super) struct ActiveControl {
    pub(super) trigger: Option<SendTrigger>,
    pub(super) task: tokio::task::AbortHandle,
    pub(super) routes: ControlRoutes,
}

/// Task IDs distinguish an aborted route owner from its same-key replacement.
#[derive(Default)]
pub(super) struct ControlTaskOwners {
    pub(super) current: std::collections::HashMap<ControlWork, ActiveControl>,
    pub(super) owners: std::collections::HashMap<tokio::task::Id, ControlWork>,
}
impl ControlTaskOwners {
    pub(super) fn insert(
        &mut self,
        key: ControlWork,
        routes: ControlRoutes,
        task: tokio::task::AbortHandle,
    ) -> &mut ActiveControl {
        self.owners.insert(task.id(), key.clone());
        self.current
            .entry(key)
            .insert_entry(ActiveControl {
                task,
                routes,
                trigger: None,
            })
            .into_mut()
    }
    pub(super) fn finished(
        &mut self,
        task: tokio::task::Id,
    ) -> Option<(ControlWork, ActiveControl)> {
        let key = self.owners.remove(&task)?;
        if self
            .current
            .get(&key)
            .is_some_and(|current| current.task.id() == task)
        {
            let current = self.current.remove(&key)?;
            Some((key, current))
        } else {
            None
        }
    }
    pub(super) fn cancel(&mut self, key: &ControlWork) {
        if let Some(current) = self.current.remove(key) {
            current.task.abort();
        }
    }
    pub(super) fn clear(&mut self) {
        self.current.clear();
        self.owners.clear();
    }
}

impl ControlWork {
    pub(super) fn retry_key(&self, peer: &PublicIdentity) -> (u8, String) {
        (
            match self {
                Self::Destination(_) => 0,
                Self::Receipt(_) => 1,
                Self::Pull(_) => 2,
            },
            peer.user_id(),
        )
    }
}

pub(super) type DestinationRetryKey = (EventId, [u8; 32], [u8; 32]);

pub(super) struct ControlCompletion {
    pub(super) key: ControlWork,
    pub(super) persistence_failed: bool,
    pub(super) progress: Reconciliation,
    pub(super) observation: Option<(
        super::delivery_observation::AttemptToken,
        Option<DeliveryRecoveryReason>,
    )>,
    pub(super) fresh_hold: bool,
    pub(super) continuation: TransferContinuation,
}

impl ControlCompletion {
    pub(super) fn exchange(key: ControlWork, progress: Reconciliation) -> Self {
        Self {
            key,
            persistence_failed: false,
            progress,
            observation: None,
            fresh_hold: false,
            continuation: TransferContinuation::None,
        }
    }
}

#[derive(Default)]
pub(super) struct ControlRetries {
    pub(super) peers: super::delivery_retry::RetrySchedule<(u8, String), ControlRouteInput>,
    pub(super) custody:
        super::delivery_retry::RetrySchedule<DestinationRetryKey, ControlRouteInput>,
    pub(super) receipts:
        super::delivery_retry::RetrySchedule<DestinationRetryKey, ControlRouteInput>,
}

impl ControlRetries {
    pub(super) fn clear(&mut self) {
        self.peers.clear();
        self.custody.clear();
        self.receipts.clear();
    }

    pub(super) fn record_completion(
        &mut self,
        key: &ControlWork,
        routes: &ControlRoutes,
        current: &ControlRoutes,
        progress: Reconciliation,
        fresh_hold: bool,
        now: std::time::Instant,
    ) {
        // Presence expiry and unrelated demand do not invalidate a fresh Have.
        // Endpoint, relay and policy changes do.
        let qualified_hold = fresh_hold
            && routes.same_endpoints(current)
            && routes.policy_generation == current.policy_generation;
        let input = if qualified_hold { current } else { routes }.retry_routes();
        let peer_key = key.retry_key(&routes.peer);
        if let ControlWork::Destination(event) = key {
            let hint = (*event, routes.peer.ed25519_pub, routes.peer.x25519_pub);
            if qualified_hold {
                self.receipts.forget(&hint);
                self.custody
                    .settled(hint, input.clone(), QUIET_REPAIR_INTERVAL, now);
            }
            if progress == Reconciliation::Quiet {
                let delay = self
                    .custody
                    .remaining(&hint, &input, now)
                    .unwrap_or(std::time::Duration::from_millis(500));
                self.receipts.settled(hint, input.clone(), delay, now);
            }
            // Exact-event custody and receipt timing cannot block another event.
            progress.schedule_destination_peer(&mut self.peers, peer_key, input, now);
        } else {
            progress.schedule(&mut self.peers, peer_key, input, now);
        }
    }
}

impl ControlRoutes {
    pub(super) fn same_endpoints(&self, other: &Self) -> bool {
        self.overlay == other.overlay
            && self.endpoints == other.endpoints
            && self.relays == other.relays
    }

    pub(super) fn retry_routes(&self) -> ControlRouteInput {
        ControlRouteInput {
            endpoints: self.endpoints.clone(),
            relays: self.relays.clone(),
            overlay: self.overlay,
            publicly_observed: self.publicly_observed,
            policy_generation: self.policy_generation,
            demand_generation: self.demand_generation,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn work_keys_keep_independent_retry_lanes() {
        let peer = crate::identity::device::DeviceIdentity::generate().public();
        assert_eq!(
            ControlWork::Destination(EventId::new([1; 32]))
                .retry_key(&peer)
                .0,
            0
        );
        assert_eq!(
            ControlWork::Receipt(EventId::new([2; 32]))
                .retry_key(&peer)
                .0,
            1
        );
        assert_eq!(ControlWork::Pull("account".into()).retry_key(&peer).0, 2);
    }

    #[test]
    fn retry_routes_snapshot_preserves_route_generations() {
        let peer = crate::identity::device::DeviceIdentity::generate().public();
        let routes = ControlRoutes {
            peer,
            relays: std::collections::BTreeSet::new(),
            endpoints: std::collections::BTreeSet::new(),
            overlay: Some(42),
            publicly_observed: true,
            policy_generation: 7,
            demand_generation: 11,
        };
        let input = routes.retry_routes();
        assert_eq!(input.overlay, Some(42));
        assert!(input.publicly_observed);
        assert_eq!(input.policy_generation, 7);
        assert_eq!(input.demand_generation, 11);
    }
}
