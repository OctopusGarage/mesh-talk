//! Observations scoped to the existing directory scheduler. No independent
//! endpoint registry, probes, disk writes or lifetime beyond the privacy epoch.
use super::{
    BridgePolicyStamp, BridgeResponse, DIRECTORY_MEMBERSHIP_TTL, Node, PeerRecord, QueryFailure,
    RelayQueryState, RouteSource,
};
use serde::Serialize;
use std::{net::SocketAddr, time::Instant};

pub(super) struct DirectoryObservation {
    at: Instant,
    failure: Option<QueryFailure>,
    last_reply: Option<(Instant, SocketAddr)>,
    nested: Option<String>,
}

impl DirectoryObservation {
    pub(super) fn failed(
        at: Instant,
        failure: QueryFailure,
        previous: Option<&RelayQueryState>,
    ) -> Self {
        Self {
            at,
            failure: Some(failure),
            last_reply: previous.and_then(|old| old.observation.last_reply),
            nested: None,
        }
    }

    pub(super) fn received(at: Instant, relay: &PeerRecord, response: &BridgeResponse) -> Self {
        // A validated signed office name is explanatory only. Do not retain a
        // port that cannot be bound to a host, or introduce a new dial target.
        let nested = response
            .gateway
            .as_ref()
            .filter(|_| !relay.selected_route_is_direct())
            .and_then(|(id, _)| {
                response
                    .proofs
                    .iter()
                    .find(|p| p.post_office && p.user_id == *id)
            })
            .map(|p| {
                p.name
                    .chars()
                    .filter(|c| !c.is_control())
                    .take(64)
                    .collect()
            });
        Self {
            at,
            failure: None,
            last_reply: Some((at, relay.addr)),
            nested,
        }
    }
}

/// Local diagnostics, never a delivery receipt or authorization to dial.
#[derive(Serialize)]
pub struct RelayDiagnostics {
    routes: Vec<Route>,
    directory: Option<Directory>,
    delivery_backoff: bool,
}

#[derive(Serialize)]
struct Route {
    endpoint: SocketAddr,
    gateway: bool,
    cost_basis: bool,
    cost_ms: Option<u64>,
    authenticated_secs: Option<u64>,
}

#[derive(Serialize)]
pub(super) struct Directory {
    requested: SocketAddr,
    age_secs: u64,
    failure: Option<QueryFailure>,
    failures: u32,
    retry_secs: u64,
    reply_endpoint: Option<SocketAddr>,
    reply_age_secs: Option<u64>,
    ignored_gateway: Option<String>,
}

impl RelayQueryState {
    pub(super) fn snapshot(&self, peer: &PeerRecord, now: Instant) -> Option<Directory> {
        let known = |endpoint| {
            peer.routes
                .iter()
                .any(|r| r.addr == endpoint && r.source != RouteSource::PostOffice)
        };
        let obs = &self.observation;
        let age = now.saturating_duration_since(obs.at);
        if !known(self.endpoint) && !obs.last_reply.is_some_and(|(_, addr)| known(addr)) {
            return None;
        }
        let reply = obs.last_reply.filter(|(_, addr)| known(*addr));
        Some(Directory {
            requested: self.endpoint,
            age_secs: age.as_secs(),
            failure: obs.failure,
            failures: self.failures,
            retry_secs: self
                .retry_at
                .saturating_duration_since(now)
                .as_secs_f64()
                .ceil() as u64,
            reply_endpoint: reply.map(|(_, addr)| addr),
            reply_age_secs: reply.map(|(at, _)| now.saturating_duration_since(at).as_secs()),
            ignored_gateway: obs
                .nested
                .clone()
                .filter(|_| reply.is_some() && age < DIRECTORY_MEMBERSHIP_TTL),
        })
    }
}

impl Node {
    /// Read only existing evidence. A busy scheduler can omit the directory
    /// sample for one frame instead of blocking the diagnostics command.
    pub(in crate::node) fn relay_diagnostics(&self, peer: &PeerRecord) -> Option<RelayDiagnostics> {
        if !peer.post_office || !self.relay_allowed(&peer.public) {
            return None;
        }
        let now = Instant::now();
        let basis = self.relay_cost_endpoint(peer);
        let routes = peer
            .routes
            .iter()
            .filter(|r| r.source != RouteSource::PostOffice)
            .map(|r| Route {
                endpoint: r.addr,
                gateway: r.source == RouteSource::Gateway,
                cost_basis: r.addr == basis,
                cost_ms: self
                    .sessions
                    .routing_cost(&peer.public, r.addr)
                    .map(|cost| cost.as_millis() as u64),
                authenticated_secs: r
                    .last_authenticated
                    .map(|t| now.saturating_duration_since(t).as_secs()),
            })
            .collect();
        let directory = self.directory_diagnostics(peer, now);
        Some(RelayDiagnostics {
            routes,
            directory,
            delivery_backoff: !self.relay_retry_due(&peer.public),
        })
    }

    fn directory_diagnostics(&self, peer: &PeerRecord, now: Instant) -> Option<Directory> {
        let policy = BridgePolicyStamp::capture(self);
        let generation = (
            policy.directory,
            policy.privacy,
            self.relay_call_participation(),
        );
        let snapshot = {
            let refresh = self.bridge_refresh.try_lock().ok()?;
            if refresh.generation != Some(generation) {
                return None;
            }
            refresh
                .relays
                .get(&(peer.public.ed25519_pub, peer.public.x25519_pub))?
                .snapshot(peer, now)?
        };
        policy.current(self).then_some(snapshot)
    }
}
