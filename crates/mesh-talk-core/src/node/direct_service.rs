//! Direct service directory and authenticated socket binding. A route is
//! only a candidate. Recheck the binding before each disclosure.
use super::Node;
use crate::{
    discovery::{
        Announce, PeerRecord,
        roster::RouteSource,
        scope::{self, LanInterface},
    },
    transport::{SecureChannel, net::canonical_peer_ip},
};
use std::{net::SocketAddr, time::Instant};
use tokio::net::TcpStream;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DirectScope {
    Off,
    Lan,
    AllEligible,
}

// An introducing post office or bridge never identifies the participant's
// listener. Plain unscoped UDP observations lack a verified routed query.
fn eligible_route(source: RouteSource, physical: bool, scope: DirectScope) -> bool {
    match source {
        RouteSource::Lan => physical && scope != DirectScope::Off,
        RouteSource::RoutedQuery | RouteSource::Authenticated => scope == DirectScope::AllEligible,
        _ => false,
    }
}

// Discovery takes the first matching route without sorting. Dialing ranks
// all eligible routes. Never substitute a peer's unrelated preferred address.
fn direct_routes<'a>(
    peer: &'a PeerRecord,
    listener_port: u16,
    interfaces: &'a [LanInterface],
    scope: DirectScope,
    now: Instant,
) -> impl Iterator<Item = (bool, u64, SocketAddr)> + 'a {
    peer.presence_routes(now)
        .filter(move |(route, _, _)| {
            route.addr.port() == listener_port
                && eligible_route(route.source, scope::permits(interfaces, route.addr), scope)
        })
        .map(|(route, age, _)| (route.source != RouteSource::Lan, age, route.addr))
}

fn same_endpoint(a: SocketAddr, b: SocketAddr) -> bool {
    let canonical = |mut endpoint: SocketAddr| {
        if endpoint.ip().is_ipv6() && canonical_peer_ip(endpoint.ip()).is_ipv4() {
            endpoint = SocketAddr::new(canonical_peer_ip(endpoint.ip()), endpoint.port());
        }
        endpoint
    };
    canonical(a) == canonical(b)
}

/// Bind every operation to the authenticated account, observed network epoch,
/// actual socket endpoints and signed listener port (inbound clients use ephemeral ports).
#[derive(Clone)]
pub(super) struct DirectLink {
    announce: Announce,
    account_id: String,
    remote: SocketAddr,
    local: SocketAddr,
    pub(super) generation: u64,
}

impl DirectLink {
    pub(super) fn new(
        node: &Node,
        channel: &SecureChannel<TcpStream>,
        outbound: bool,
    ) -> Option<Self> {
        let announce = channel.peer_announcement()?;
        if channel.pairing_only() || !channel.io_admitted() || !channel.peer_publicly_visible() {
            return None;
        }
        let certificate = announce.participant_certificate(channel.peer_identity())?;
        let remote = channel.tcp_peer_addr().ok()?;
        if outbound && remote.port() != announce.tcp_port {
            return None;
        }
        Some(Self {
            announce: announce.clone(),
            account_id: certificate.account_id(),
            remote,
            local: channel.tcp_local_addr().ok()?,
            generation: *node.network_changes.borrow(),
        })
    }
    pub(super) fn account_id(&self) -> &str {
        &self.account_id
    }

    pub(super) fn device_id(&self) -> &str {
        &self.announce.user_id
    }

    pub(super) fn announcement(&self) -> &Announce {
        &self.announce
    }

    pub(super) fn certificate(&self) -> &crate::identity::account::DeviceCertificate {
        self.announce
            .account_cert
            .as_ref()
            .expect("direct links require a verified participant")
    }

    pub(super) fn permits_scope(&self, node: &Node, scope: DirectScope) -> bool {
        if !node.direct_host_available()
            || *node.network_changes.borrow() != self.generation
            || node.runtime_work.is_closed()
        {
            return false;
        }
        if !node.direct_policy(&self.announce, self.account_id()) {
            return false;
        }
        let mut listener = self.remote;
        listener.set_port(self.announce.tcp_port);
        node.direct_socket_eligible(
            self.local,
            listener,
            &self.announce.public(),
            Some(self.account_id()),
            scope,
        )
    }
}

impl Node {
    /// Install the device session guard once before exposing direct services.
    pub fn set_direct_host_guard(&self, guard: impl Fn() -> bool + Send + Sync + 'static) {
        let _ = self.direct_host.set(Box::new(guard));
        self.forum_saved_changed.notify_one();
        self.forum_catalog.discussion_changed.notify_one();
    }

    pub(super) fn direct_host_available(&self) -> bool {
        self.direct_host.get().is_some_and(|guard| guard())
    }
    pub(super) fn direct_scope(&self, requested: DirectScope) -> DirectScope {
        if requested == DirectScope::AllEligible && self.physical_lan_only() {
            DirectScope::Lan
        } else {
            requested
        }
    }

    pub(super) fn direct_interfaces(&self) -> Vec<LanInterface> {
        let visibility = self
            .privacy
            .state
            .read()
            .expect("privacy lock")
            .as_ref()
            .map(|state| state.visibility.clone());
        visibility
            .map(|control| control.discovery_scope())
            .unwrap_or_default()
    }

    pub(super) fn direct_physical_link(&self, local: SocketAddr, remote: SocketAddr) -> bool {
        let local = canonical_peer_ip(local.ip());
        self.direct_interfaces().iter().any(|interface| {
            interface.address == local && scope::permits(std::slice::from_ref(interface), remote)
        })
    }

    fn direct_policy(&self, announce: &Announce, account: &str) -> bool {
        self.privacy
            .state
            .read()
            .expect("privacy lock")
            .as_ref()
            .is_some_and(|state| {
                !state.policy.invisible()
                    && state.policy.allows_personal(Some(account))
                    && state.proofs.accepts_binding(announce)
            })
    }

    pub(super) fn direct_socket_eligible(
        &self,
        local: SocketAddr,
        listener: SocketAddr,
        identity: &crate::identity::device::PublicIdentity,
        account: Option<&str>,
        scope: DirectScope,
    ) -> bool {
        let physical = self.direct_physical_link(local, listener);
        let roster = self.roster.lock().expect("roster lock");
        roster.get(&identity.user_id()).is_some_and(|peer| {
            peer.public == *identity
                && !peer.post_office
                && account.is_some()
                && peer.account_id.as_deref() == account
                && peer.presence_routes(Instant::now()).any(|(route, _, _)| {
                    same_endpoint(route.addr, listener)
                        && eligible_route(route.source, physical, scope)
                })
        })
    }

    /// Snapshot of direct candidates. A successful service probe is still
    /// required before attributing a capability to a peer.
    pub(super) fn direct_service_candidates(
        &self,
        scope: DirectScope,
    ) -> impl Iterator<Item = (Announce, SocketAddr)> + '_ {
        let interfaces = self.direct_interfaces();
        // Release the roster before calling host guards or entering privacy policy.
        let candidates: Vec<_> = {
            let roster = self.roster.lock().expect("roster lock");
            roster
                .peer_records()
                .filter(|peer| !peer.post_office && peer.account_id.is_some())
                .filter_map(|peer| {
                    let announcement = roster.announcement(&peer.public)?;
                    let (_, _, address) = direct_routes(
                        peer,
                        announcement.tcp_port,
                        &interfaces,
                        scope,
                        Instant::now(),
                    )
                    .next()?;
                    Some((peer.account_id.clone(), announcement.clone(), address))
                })
                .collect()
        };
        candidates
            .into_iter()
            .filter_map(|(account, announce, addr)| {
                let account = account?;
                (self.direct_host_available()
                    && !self.runtime_work.is_closed()
                    && announce.account_id().as_ref() == Some(&account)
                    && self.direct_policy(&announce, &account))
                .then_some((announce, addr))
            })
    }

    pub(super) fn direct_destinations(
        &self,
        peer: &PeerRecord,
        interfaces: &[LanInterface],
        scope: DirectScope,
    ) -> Vec<SocketAddr> {
        if !self.direct_host_available() || self.runtime_work.is_closed() || peer.post_office {
            return Vec::new();
        }
        let Some(account) = &peer.account_id else {
            return Vec::new();
        };
        let announce = self
            .roster
            .lock()
            .expect("roster lock")
            .announcement(&peer.public)
            .cloned();
        let Some(announce) = announce else {
            return Vec::new();
        };
        if announce.account_id().as_ref() != Some(account)
            || !self.direct_policy(&announce, account)
        {
            return Vec::new();
        }
        let mut routes: Vec<_> =
            direct_routes(peer, announce.tcp_port, interfaces, scope, Instant::now()).collect();
        routes.sort_unstable();
        let mut addresses = Vec::with_capacity(routes.len());
        for (_, _, address) in routes {
            if !addresses
                .iter()
                .any(|previous| same_endpoint(*previous, address))
            {
                addresses.push(address);
            }
        }
        addresses
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn candidate_uses_the_eligible_listener_even_when_the_preferred_address_differs() {
        use crate::{
            discovery::Roster,
            identity::{account::Account, device::DeviceIdentity},
        };
        let proof = Announce::new_with_account(
            &DeviceIdentity::generate(),
            &Account::generate(),
            "peer",
            81,
        );
        let mut roster = Roster::default();
        roster.update_routed(&proof, "192.168.1.2".parse().unwrap(), "self");
        let mut peer = roster.get(&proof.user_id).unwrap().clone();
        let now = peer.routes[0].last_seen;
        let eligible = peer.routes[0].addr;
        let mut unrelated = peer.routes[0].clone();
        unrelated.addr.set_port(82);
        peer.addr = unrelated.addr;
        peer.routes.insert(0, unrelated);
        let first = |scope, at| {
            direct_routes(&peer, proof.tcp_port, &[], scope, at)
                .next()
                .map(|r| r.2)
        };
        assert_eq!(first(DirectScope::AllEligible, now), Some(eligible));
        assert_eq!(first(DirectScope::Lan, now), None);
        assert_eq!(first(DirectScope::Off, now), None);
        assert_eq!(
            first(
                DirectScope::AllEligible,
                now + std::time::Duration::from_secs(121)
            ),
            None
        );
    }

    #[test]
    fn scope_requires_matching_evidence_and_preserves_listener_port() {
        use DirectScope::*;
        assert!(eligible_route(RouteSource::Lan, true, Lan));
        assert!(!eligible_route(RouteSource::Lan, false, AllEligible));
        assert!(!eligible_route(RouteSource::Lan, true, Off));
        for route in [RouteSource::RoutedQuery, RouteSource::Authenticated] {
            assert!(!eligible_route(route, true, Lan));
            assert!(eligible_route(route, false, AllEligible));
        }
        let local = "127.0.0.1:81".parse().unwrap();
        assert!(same_endpoint(
            local,
            "[::ffff:127.0.0.1]:81".parse().unwrap()
        ));
        assert!(!same_endpoint(local, "127.0.0.1:82".parse().unwrap()));
    }
}
