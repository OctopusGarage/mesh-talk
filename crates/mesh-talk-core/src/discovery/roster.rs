//! The roster: the set of currently-known peers, keyed by `user_id`.

use crate::discovery::announce::{Announce, same_verified_contents};
use crate::identity::device::PublicIdentity;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::net::{IpAddr, SocketAddr};
use std::time::{Duration, Instant};
use tokio::sync::Notify;

/// A peer's stable fingerprint id.
pub type UserId = String;

/// Origin describes how an address was learned, never who the peer is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RouteSource {
    Lan,
    /// Signed UDP discovery whose local-versus-routed scope is not established.
    Discovery,
    RoutedQuery,
    Gateway,
    Authenticated,
    /// Address belongs to a post office, not this peer's TCP listener.
    PostOffice,
}

#[derive(Debug, Clone)]
pub struct PeerEndpoint {
    pub addr: SocketAddr,
    pub source: RouteSource,
    pub last_seen: Instant,
    pub last_authenticated: Option<Instant>,
    /// Round trip of a nonce-bound signed discovery reply at last_seen.
    pub routed_rtt: Option<Duration>,
    /// Public observation deadline for authenticated/directory evidence, never a route lease.
    pub presence_expires_at: Option<Instant>,
    /// Original directory expiry in Unix seconds, retained across repeated old-relay evidence.
    pub presence_origin_expires_at: Option<u64>,
    /// Trusted directory forwarding distance; zero denotes a direct registration.
    pub origin_hops: Option<u8>,
    /// Optional consented registration relationship; never routing authority.
    pub registration_origin: Option<crate::node::RegistrationOrigin>,
}

impl PeerEndpoint {
    fn is_direct(&self) -> bool {
        matches!(
            self.source,
            RouteSource::Lan
                | RouteSource::Discovery
                | RouteSource::RoutedQuery
                | RouteSource::Authenticated
        )
    }

    fn public_presence_deadline(&self) -> Option<Instant> {
        match self.source {
            RouteSource::Lan | RouteSource::Discovery => Some(self.last_seen + PUBLIC_PRESENCE_TTL),
            RouteSource::RoutedQuery => self
                .presence_expires_at
                .or(Some(self.last_seen + PUBLIC_PRESENCE_TTL)),
            RouteSource::Authenticated | RouteSource::PostOffice => self.presence_expires_at,
            RouteSource::Gateway => None,
        }
    }
    fn public_presentation_deadline(&self, physical_lan: bool) -> Option<Instant> {
        let deadline = self.public_presence_deadline()?;
        Some(match self.source {
            RouteSource::RoutedQuery => self.last_seen + CROSS_NETWORK_PRESENCE_TTL,
            RouteSource::PostOffice => {
                deadline + (CROSS_NETWORK_PRESENCE_TTL - PUBLIC_PRESENCE_TTL)
            }
            RouteSource::Authenticated if !physical_lan => {
                deadline + (CROSS_NETWORK_PRESENCE_TTL - PUBLIC_PRESENCE_TTL)
            }
            _ => deadline,
        })
    }
}

const MAX_ROUTES_PER_PEER: usize = 8;
/// Public observations expire promptly after logout, independently of dial-route retention.
pub const PUBLIC_PRESENCE_TTL: Duration = Duration::from_secs(15);
/// Maximum adaptive freshness lease for measured routed observations.
pub const PUBLIC_RECONNECT_TTL: Duration = Duration::from_secs(60);
/// Cross-network presentation tolerance, anchored to the original public observation.
pub const CROSS_NETWORK_PRESENCE_TTL: Duration = Duration::from_secs(120);

/// Keep a directly discovered endpoint ahead of a bridge gateway, even when
/// the gateway refreshes its directory more recently. Routes within each tier
/// retain their existing newest-first behavior.
fn preferred_route(routes: &[PeerEndpoint]) -> Option<&PeerEndpoint> {
    routes
        .iter()
        .rev()
        .find(|route| {
            route.source != RouteSource::Gateway && route.source != RouteSource::PostOffice
        })
        .or_else(|| {
            routes
                .iter()
                .rev()
                .find(|route| route.source != RouteSource::PostOffice)
        })
        .or_else(|| routes.last())
}

/// What we know about a discovered peer: its keys, where to reach it, whether it
/// serves as a post office, and when we last heard from it.
#[derive(Debug, Clone)]
pub struct PeerRecord {
    pub public: PublicIdentity,
    pub addr: SocketAddr,
    /// Bounded alternative paths for the same verified public identity.
    pub routes: Vec<PeerEndpoint>,
    pub name: String,
    pub post_office: bool,
    /// The account this device belongs to, from its verified cert (`None` if the
    /// device advertised no account). Devices sharing an `account_id` are the same
    /// user's devices.
    pub account_id: Option<String>,
    pub last_seen: Instant,
}

/// Scheduling projection only: route provenance is retained, freshness/order are not.
/// The fallback remains distinct instead of inventing provenance for legacy records.
pub(crate) type SchedulingEndpoints = (Vec<(SocketAddr, u8)>, Option<SocketAddr>);

/// Addresses a direct participant exchange can try.
/// Directory introductions belong to the office, and multiple observations
/// of one socket do not change its identity. Never use this for admission.
pub(crate) fn participant_addresses(endpoints: &SchedulingEndpoints) -> Vec<SocketAddr> {
    let (routes, fallback) = endpoints;
    let mut addresses: Vec<_> = routes
        .iter()
        .filter_map(|&(addr, source)| (source != RouteSource::PostOffice as u8).then_some(addr))
        .chain(*fallback)
        .collect();
    // The roster already orders by address then source.
    if fallback.is_some() {
        addresses.sort_unstable();
    }
    addresses.dedup();
    addresses
}

/// Retry inputs for work sent directly to a peer. An introducing office
/// is a separate carrier. Preserve the full route set for the office itself.
/// Admission and dialing always use the live peer and current policy.
#[derive(Clone, PartialEq, Eq)]
pub(crate) enum DirectSchedulingRoutes {
    Office(SchedulingEndpoints),
    Participant(Vec<SocketAddr>),
}

impl PeerRecord {
    pub(crate) fn direct_scheduling_routes(&self) -> DirectSchedulingRoutes {
        let endpoints = self.scheduling_endpoints();
        if self.post_office {
            DirectSchedulingRoutes::Office(endpoints)
        } else {
            DirectSchedulingRoutes::Participant(participant_addresses(&endpoints))
        }
    }

    pub(crate) fn scheduling_endpoints(&self) -> SchedulingEndpoints {
        let canonical = |mut addr: SocketAddr| {
            addr.set_ip(crate::transport::net::canonical_peer_ip(addr.ip()));
            addr
        };
        let mut routes: Vec<_> = self
            .routes
            .iter()
            .map(|route| (canonical(route.addr), route.source as u8))
            .collect();
        routes.sort_unstable();
        routes.dedup();
        let preferred = canonical(self.addr);
        let fallback = (!routes.iter().any(|(addr, _)| *addr == preferred)).then_some(preferred);
        (routes, fallback)
    }
    /// Scheduling evidence from a signed direct observation of this exact endpoint.
    /// This neither authenticates a connection nor renews the observation.
    pub(crate) fn direct_discovery_deadline(&self, address: SocketAddr) -> Option<Instant> {
        self.routes
            .iter()
            .filter(|route| {
                route.addr == address
                    && matches!(
                        route.source,
                        RouteSource::Lan | RouteSource::Discovery | RouteSource::RoutedQuery
                    )
            })
            .filter_map(PeerEndpoint::public_presence_deadline)
            .max()
    }

    /// Fresh public observations, independently of preferred route or TCP success.
    /// The third value is the remaining monotonic lifetime in seconds.
    pub fn presence_evidence(&self, now: Instant) -> Vec<(RouteSource, u64, u64)> {
        self.presence_routes(now)
            .map(|(route, age, remaining)| (route.source, age, remaining))
            .collect()
    }

    /// Last current public-evidence deadline, independently of retained dial routes.
    pub(crate) fn presence_deadline(&self, now: Instant) -> Option<Instant> {
        self.routes
            .iter()
            .filter_map(PeerEndpoint::public_presence_deadline)
            .filter(|deadline| *deadline > now)
            .max()
    }

    /// Fresh observations with their exact introducing endpoint retained.
    /// A post-office endpoint identifies the introducer, not the member's location.
    pub fn presence_routes(&self, now: Instant) -> impl Iterator<Item = (&PeerEndpoint, u64, u64)> {
        self.routes.iter().filter_map(move |route| {
            let age = now.saturating_duration_since(route.last_seen).as_secs();
            let deadline = route.public_presence_deadline()?;
            (deadline > now).then(|| {
                (
                    route,
                    age,
                    deadline.saturating_duration_since(now).as_secs(),
                )
            })
        })
    }

    /// Bounded presentation tolerance, independent of fresh device evidence.
    /// Physical LAN observations expire promptly. Other public paths tolerate
    /// loss for two minutes; private traffic and repeated directory metadata
    /// cannot move the original observation deadline.
    pub fn reconnect_remaining(&self, now: Instant) -> Duration {
        self.presentation_deadline()
            .map(|deadline| deadline.saturating_duration_since(now))
            .unwrap_or_default()
    }

    /// Coalesce participant work across brief observation gaps. Never use this
    /// for admission, endpoint selection or authorization. Infrastructure needs
    /// prompt mailbox recovery on every genuine service lease renewal after loss.
    pub(crate) fn scheduling_deadline(&self, now: Instant) -> Option<Instant> {
        if self.post_office {
            return self.presence_deadline(now);
        }
        self.presentation_deadline()
            .filter(|deadline| *deadline > now)
    }

    fn presentation_deadline(&self) -> Option<Instant> {
        self.routes
            .iter()
            .filter_map(|route| {
                route.public_presentation_deadline(self.routes.iter().any(|other| {
                    other.source == RouteSource::Lan && other.addr.ip() == route.addr.ip()
                }))
            })
            .max()
    }

    /// Age of the newest original public observation, never a private route refresh.
    pub fn public_observation_age(&self, now: Instant) -> Option<Duration> {
        self.routes
            .iter()
            .filter_map(|route| {
                let deadline = route.public_presence_deadline()?;
                let observed = match route.source {
                    RouteSource::Authenticated | RouteSource::PostOffice => {
                        deadline.checked_sub(PUBLIC_PRESENCE_TTL)?
                    }
                    _ => route.last_seen,
                };
                Some(now.saturating_duration_since(observed))
            })
            .min()
    }

    /// A known application route without an intermediate Mesh Talk post office.
    /// Discovery is a candidate; transport still verifies reachability and identity.
    pub fn has_direct_route(&self) -> bool {
        self.routes.iter().any(PeerEndpoint::is_direct)
    }

    /// A proxy can forward a connection without forwarding other ports on the host.
    pub(crate) fn selected_route_is_direct(&self) -> bool {
        self.routes
            .iter()
            .any(|route| route.addr == self.addr && route.is_direct())
    }

    /// Whether this peer has a current, directly discovered LAN path.
    pub fn has_lan_route(&self) -> bool {
        self.routes
            .iter()
            .any(|route| route.source == RouteSource::Lan)
    }
}

/// The outcome of feeding an announce to the roster. Distinguishing `New` from
/// `Refreshed` lets the listener unicast a reply only on first sight of a peer
/// and avoid a reply storm on every re-announcement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdateOutcome {
    /// The announce was invalid or our own — nothing recorded.
    Rejected,
    /// A peer we had not seen before was recorded for the first time.
    New,
    /// A peer we already knew re-announced (record refreshed).
    Refreshed,
}

impl UpdateOutcome {
    /// True if the announce was accepted (recorded), whether new or a refresh.
    pub fn accepted(self) -> bool {
        !matches!(self, UpdateOutcome::Rejected)
    }
}

/// Maximum distinct peers the roster will hold. A hostile LAN can announce thousands
/// of distinct (validly-signed) fake `user_id`s; without a cap the roster — and so the
/// process memory — would grow unbounded. 1024 is far above any plausible real LAN.
/// When full, recording a NEW peer evicts the least-recently-seen existing one (LRU),
/// so a flood of fakes can churn the table but can't grow it without bound. Refreshing
/// or looking up a KNOWN peer is never blocked by the cap.
pub const MAX_PEERS: usize = 1024;

/// Undo only one staged directory update, retaining independent route changes.
pub(crate) struct RelayedRollback {
    user_id: String,
    public: PublicIdentity,
    previous: Vec<(usize, PeerEndpoint)>,
    staged: PeerEndpoint,
    pub(crate) display: RelayDisplay,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RelayDisplay {
    Accepted,
    KeptDirectName,
    KeptRelayName,
    ReusedSignature,
}

// Only the proof contributes to exported metadata. The source identifies
// which still-live observation may resolve a name-only conflict.
struct LiveAnnouncement {
    proof: Announce,
    origin: (SocketAddr, RouteSource),
}

impl LiveAnnouncement {
    fn source_is_fresh(&self, routes: &[PeerEndpoint], now: Instant) -> bool {
        routes.iter().any(|route| {
            (route.addr, route.source) == self.origin
                && route
                    .public_presence_deadline()
                    .is_some_and(|deadline| deadline > now)
        })
    }

    fn prefers_current_display(
        &self,
        incoming: &Announce,
        relay: SocketAddr,
        routes: &[PeerEndpoint],
        now: Instant,
    ) -> bool {
        // Both proofs and device keys were checked by update_relayed.
        // Another directory cannot replace this source's current name.
        // The same relay can rename immediately. With no committed public
        // deadline a directory entry has no preference over another entry.
        !self.proof.post_office
            && self.proof.account_cert == incoming.account_cert
            && self.proof.tcp_port != 0
            && self.proof.tcp_port == incoming.tcp_port
            && self.origin != (relay, RouteSource::PostOffice)
            && self.source_is_fresh(routes, now)
    }
}

/// The known-peers map.
pub struct Roster {
    peers: HashMap<UserId, PeerRecord>,
    announcements: HashMap<UserId, LiveAnnouncement>,
    historical: BTreeMap<UserId, Announce>,
    conflicting_history: HashSet<UserId>,
    linked_bindings: HashMap<UserId, (PublicIdentity, crate::identity::account::DeviceCertificate)>,
    metadata_digest: Option<[u8; 32]>,
    // One exact peer, including a missing or conflicted history entry.
    // Cleared together with the exported metadata on every proof change.
    last_history_digest: Option<(PublicIdentity, Option<[u8; 32]>)>,
    #[cfg(test)]
    history_digest_lookups: usize,
    metadata_epoch: u64,
    #[cfg(test)]
    pub(crate) metadata_rebuilds: usize,
    changes: std::sync::Arc<Notify>,
    channel_routes: HashSet<UserId>,
    online_notify: std::sync::Arc<Notify>,
    direct_repairs: tokio::sync::watch::Sender<()>,
    recovery: HashMap<UserId, Instant>,
    pending_routes: std::collections::BTreeSet<UserId>,
    opened: Option<PublicIdentity>,
    opened_at: HashMap<UserId, Instant>,
    online_peers: HashMap<UserId, (PublicIdentity, std::time::SystemTime)>,
    observations: tokio::sync::watch::Sender<u64>,
}

impl Default for Roster {
    fn default() -> Self {
        Self {
            peers: HashMap::new(),
            announcements: HashMap::new(),
            historical: BTreeMap::new(),
            conflicting_history: HashSet::new(),
            linked_bindings: HashMap::new(),
            metadata_digest: None,
            last_history_digest: None,
            #[cfg(test)]
            history_digest_lookups: 0,
            metadata_epoch: 0,
            #[cfg(test)]
            metadata_rebuilds: 0,
            changes: std::sync::Arc::new(Notify::new()),
            channel_routes: HashSet::new(),
            online_notify: Default::default(),
            direct_repairs: tokio::sync::watch::channel(()).0,
            recovery: Default::default(),
            pending_routes: Default::default(),
            opened: None,
            opened_at: Default::default(),
            online_peers: HashMap::new(),
            observations: tokio::sync::watch::channel(0).0,
        }
    }
}

impl Roster {
    // A cheap scheduling hint. Never rebuild signed metadata on the async reactor.
    pub(crate) fn metadata_epoch(&self) -> u64 {
        self.metadata_epoch
    }

    /// In-process invalidation hint for a connected phone. Include changes
    /// in reachable endpoints and public freshness, never heartbeat times.
    /// No key, proof, or hash is published or used to authorize a lookup.
    pub(crate) fn phone_directory_stamp(&self, now: Instant) -> u64 {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let mut stamp = DefaultHasher::new();
        self.metadata_epoch().hash(&mut stamp);
        for peer in self.peer_records() {
            peer.public.ed25519_pub.hash(&mut stamp);
            peer.addr.hash(&mut stamp);
            peer.post_office.hash(&mut stamp);
            peer.account_id.hash(&mut stamp);
            peer.presence_deadline(now).is_some().hash(&mut stamp);
        }
        stamp.finish()
    }

    fn invalidate_metadata(&mut self) {
        self.metadata_epoch = self.metadata_epoch.wrapping_add(1);
        self.last_history_digest = None;
        self.metadata_digest = None;
    }

    /// Content identity of exported signed metadata, never presence or authority.
    pub(crate) fn metadata_digest(&mut self) -> Result<[u8; 32], crate::eventlog::LogError> {
        use sha2::{Digest, Sha256};
        if let Some(digest) = self.metadata_digest {
            return Ok(digest);
        }
        #[cfg(test)]
        {
            self.metadata_rebuilds += 1;
        }
        let historical: Vec<_> = self
            .historical
            .iter()
            .filter(|(id, _)| !self.conflicting_history.contains(*id))
            .map(|(_, proof)| proof)
            .collect();
        let mut live: Vec<_> = self
            .announcements
            .values()
            .map(|live| &live.proof)
            .collect();
        live.sort_by(|a, b| a.user_id.cmp(&b.user_id));
        let bytes = bincode::serialize(&(historical, live))
            .map_err(|error| crate::eventlog::LogError::Serialization(error.to_string()))?;
        let digest = Sha256::digest(bytes).into();
        self.metadata_digest = Some(digest);
        Ok(digest)
    }

    fn store_live(
        &mut self,
        announce: &Announce,
        origin: (SocketAddr, RouteSource),
        routes: &[PeerEndpoint],
        now: Instant,
    ) {
        if let Some(live) = self.announcements.get_mut(&announce.user_id)
            && same_verified_contents(&live.proof, announce)
        {
            // An identical copy cannot take ownership of a fresh observation.
            // A direct observation can always supersede a directory copy.
            if origin.1 != RouteSource::PostOffice || !live.source_is_fresh(routes, now) {
                live.origin = origin;
            }
            return;
        }
        self.invalidate_metadata();
        self.announcements.insert(
            announce.user_id.clone(),
            LiveAnnouncement {
                proof: announce.clone(),
                origin,
            },
        );
    }

    fn remove_live(&mut self, id: &str) {
        self.channel_routes.remove(id);
        self.online_peers.remove(id);
        self.recovery.remove(id);
        self.opened_at.remove(id);
        self.pending_routes.remove(id);
        if self.announcements.remove(id).is_some() {
            self.invalidate_metadata();
        }
    }

    fn store_history(&mut self, announce: &Announce) {
        if self
            .historical
            .get(&announce.user_id)
            .is_none_or(|old| !same_verified_contents(old, announce))
        {
            self.invalidate_metadata();
            self.historical
                .insert(announce.user_id.clone(), announce.clone());
        }
    }

    /// The delivery worker is the sole consumer. Heartbeats update presence but
    /// only a fresh offline-to-online edge admits a retained retry.
    pub(crate) fn online_notifications(&self) -> std::sync::Arc<Notify> {
        self.online_notify.clone()
    }

    pub(crate) fn take_online_peers(&mut self) -> Vec<(PublicIdentity, std::time::SystemTime)> {
        let now = Instant::now();
        let mut ready = Vec::new();
        self.online_peers.retain(|id, (public, observed)| {
            let Some(peer) = self.peers.get(id).filter(|peer| peer.public == *public) else {
                return false;
            };
            if peer.presence_deadline(now).is_some() {
                ready.push((public.clone(), *observed));
                return false;
            }
            // A short directory lease may expire before the worker runs.
            // Park this unconsumed edge until fresh evidence wakes it again.
            peer.scheduling_deadline(now).is_some()
        });
        ready
    }

    // Hints never publish presence or authorize a pull. Keep at most one
    // foreground request and one recovery credit per live roster entry.
    pub(crate) fn request_open_repair(&mut self, account: &str, id: &str) {
        let now = Instant::now();
        let Some(peer) = self.peers.get(id).filter(|p| {
            !p.post_office
                && p.account_id.as_deref() == Some(account)
                && p.presence_deadline(now).is_some()
        }) else {
            return;
        };
        if self
            .opened_at
            .get(id)
            .is_some_and(|t| now.duration_since(*t) < Duration::from_secs(60))
        {
            return;
        }
        self.opened_at.insert(id.to_owned(), now);
        self.opened = Some(peer.public.clone());
        self.online_notify.notify_one();
    }

    fn route_recovered(&mut self, id: &str, now: Instant) {
        if self
            .peers
            .get(id)
            .is_none_or(|p| p.post_office || p.presence_deadline(now).is_none())
            || self
                .recovery
                .get(id)
                .is_some_and(|t| now.duration_since(*t) < Duration::from_secs(60))
        {
            return;
        }
        self.recovery.insert(id.to_owned(), now);
        self.pending_routes.insert(id.to_owned());
        self.online_notify.notify_one();
        self.direct_repairs.send_replace(());
    }

    /// Independent of the DM worker's consumable queue. This is a scheduling
    /// hint only, subject to the same per-device cooldown as direct repair.
    pub(crate) fn subscribe_direct_repairs(&self) -> tokio::sync::watch::Receiver<()> {
        self.direct_repairs.subscribe()
    }

    /// Qualify a scheduling hint without consuming the DM worker's repair.
    pub(crate) fn last_direct_repair(&self, id: &str) -> Option<Instant> {
        self.recovery.get(id).copied()
    }

    pub(crate) fn take_repairs(&mut self) -> (Vec<PublicIdentity>, Option<Announce>) {
        let now = Instant::now();
        let opened = self
            .opened
            .take()
            .filter(|p| {
                self.get(&p.user_id())
                    .is_some_and(|r| r.public == *p && r.presence_deadline(now).is_some())
            })
            .and_then(|p| self.announcement(&p).cloned());
        // Limit indexed probes even when many devices change addresses at
        // once. Leave the existing wake armed for a later delivery turn.
        let mut routes = Vec::new();
        for _ in 0..8 {
            let Some(id) = self.pending_routes.pop_first() else {
                break;
            };
            if let Some(peer) = self
                .peers
                .get(&id)
                .filter(|p| p.presence_deadline(now).is_some())
            {
                routes.push(peer.public.clone());
            }
        }
        if !self.pending_routes.is_empty() {
            self.online_notify.notify_one();
        }
        (routes, opened)
    }

    fn record_online_edge(&mut self, id: &str, was_online: bool, was_fresh: bool, now: Instant) {
        if (!was_online || (!was_fresh && self.online_peers.contains_key(id)))
            && let Some(peer) = self.peers.get(id)
            && peer.presence_deadline(now).is_some()
        {
            self.pending_routes.remove(id);
            self.online_peers.insert(
                id.to_owned(),
                (peer.public.clone(), std::time::SystemTime::now()),
            );
            self.online_notify.notify_one();
        }
    }

    /// Independent subscribers do not consume recovery's coalesced notification.
    pub fn subscribe_changes(&self) -> tokio::sync::watch::Receiver<u64> {
        self.observations.subscribe()
    }

    pub(crate) fn publish_observation(&self) {
        self.observations
            .send_modify(|generation| *generation = generation.wrapping_add(1));
    }

    /// One coalesced hint per retained device. The local channel owner drains
    /// these independently of DM recovery and rechecks live routes at admission.
    pub(crate) fn take_channel_routes(&mut self) -> Vec<PublicIdentity> {
        self.channel_routes
            .drain()
            .filter_map(|id| self.peers.get(&id).map(|peer| peer.public.clone()))
            .collect()
    }

    fn notify_changes(&self) {
        self.changes.notify_one();
        self.publish_observation();
    }

    /// Install a locally authorized own-account device transition. Callers derive
    /// this from the durable account-device registry, never discovery traffic.
    pub(crate) fn authorize_linked_account(
        &mut self,
        public: &PublicIdentity,
        certificate: &crate::identity::account::DeviceCertificate,
    ) {
        debug_assert!(certificate.verify());
        debug_assert_eq!(certificate.device_ed25519_pub, public.ed25519_pub);
        let id = public.user_id();
        let changed = self
            .announcements
            .get(&id)
            .map(|live| &live.proof)
            .into_iter()
            .chain(self.historical.get(&id))
            .any(|old| old.public() != *public || old.account_cert.as_ref() != Some(certificate))
            || self.conflicting_history.contains(&id);
        if changed {
            self.forget(public);
            self.invalidate_metadata();
            self.historical.remove(&id);
            self.conflicting_history.remove(&id);
        }
        self.linked_bindings
            .insert(id, (public.clone(), certificate.clone()));
    }

    /// The protocol has validated an exact-device, old/new-root signed transition.
    /// Discovery alone must never invoke this authority boundary.
    pub(crate) fn authorize_verified_account_transition(
        &mut self,
        public: &PublicIdentity,
        certificate: &crate::identity::account::DeviceCertificate,
    ) {
        self.authorize_linked_account(public, certificate);
    }

    /// Only successful updates insert these complete proofs. Reuse their
    /// immutable signature fact, never their account authority or presence.
    /// Forget/eviction already removes this bounded live evidence.
    fn valid_announcement(&self, announce: &Announce) -> bool {
        self.announcements
            .get(&announce.user_id)
            .is_some_and(|live| live.proof == *announce)
            || announce.valid_presence()
    }

    fn linked_binding_matches(&self, announce: &Announce) -> bool {
        self.linked_bindings
            .get(&announce.user_id)
            .is_none_or(|(public, cert)| {
                announce.public() == *public && announce.account_cert.as_ref() == Some(cert)
            })
    }

    /// Wakes recovery when discovery learns a new peer or a peer's route changes.
    /// Notifications coalesce; consumers must inspect the roster after waking.
    pub fn changes(&self) -> std::sync::Arc<Notify> {
        std::sync::Arc::clone(&self.changes)
    }

    pub(crate) fn historical_announcement(&self, public: &PublicIdentity) -> Option<&Announce> {
        self.historical_by_id(&public.user_id())
            .filter(|a| a.public() == *public)
    }

    /// The participant observation hashes one historical announcement, not
    /// the whole roster. Repeated checks still take the current roster lock.
    pub(crate) fn historical_announcement_digest(
        &mut self,
        public: &PublicIdentity,
    ) -> Result<Option<[u8; 32]>, crate::eventlog::LogError> {
        use sha2::{Digest, Sha256};
        if let Some((peer, digest)) = &self.last_history_digest
            && peer == public
        {
            return Ok(*digest);
        }
        #[cfg(test)]
        {
            self.history_digest_lookups += 1;
        }
        let digest = self
            .historical_announcement(public)
            .map(|proof| {
                bincode::serialize(proof)
                    .map(|bytes| Sha256::digest(bytes).into())
                    .map_err(|error| crate::eventlog::LogError::Serialization(error.to_string()))
            })
            .transpose()?;
        self.last_history_digest = Some((public.clone(), digest));
        Ok(digest)
    }

    pub(crate) fn next_historical_after(&self, cursor: Option<&str>) -> Option<Announce> {
        let start = cursor.map_or(std::ops::Bound::Unbounded, std::ops::Bound::Excluded);
        self.historical
            .range::<str, _>((start, std::ops::Bound::Unbounded))
            .chain(self.historical.range::<str, _>((
                std::ops::Bound::Unbounded,
                std::ops::Bound::Included(cursor.unwrap_or("")),
            )))
            .find(|(id, _)| !self.conflicting_history.contains(*id))
            .map(|(_, a)| a.clone())
    }
    pub(crate) fn historical_by_id(&self, id: &str) -> Option<&Announce> {
        self.historical
            .get(id)
            .filter(|_| !self.conflicting_history.contains(id))
    }

    pub(crate) fn historical_by_author(&self, author: &[u8; 32]) -> Option<Announce> {
        self.historical_by_id(&PublicIdentity::user_id_from(author))
            .filter(|a| a.ed25519_pub == *author)
            .cloned()
    }
    /// Verify and record an announce received from `source_ip`. Returns an
    /// [`UpdateOutcome`]: `Rejected` if inauthentic or our own `self_user_id`,
    /// `New` on first sight of the peer, `Refreshed` if it was already known.
    /// The peer's address is `(source_ip, announce.tcp_port)` — the announce names
    /// the TCP port; the IP comes from the datagram source.
    pub fn update(
        &mut self,
        announce: &Announce,
        source_ip: IpAddr,
        self_user_id: &str,
    ) -> UpdateOutcome {
        self.update_from(
            announce,
            source_ip,
            announce.tcp_port,
            self_user_id,
            RouteSource::Lan,
        )
    }

    pub(crate) fn update_unscoped(
        &mut self,
        announce: &Announce,
        ip: IpAddr,
        own: &str,
    ) -> UpdateOutcome {
        self.update_from(announce, ip, announce.tcp_port, own, RouteSource::Discovery)
    }

    /// Public, authenticated presence carries no claim of physical LAN scope.
    pub fn update_authenticated(
        &mut self,
        announce: &Announce,
        ip: IpAddr,
        own: &str,
    ) -> UpdateOutcome {
        self.update_from(
            announce,
            ip,
            announce.tcp_port,
            own,
            RouteSource::Authenticated,
        )
    }

    /// Attach a directory origin deadline only to the exact staged introduction.
    pub(crate) fn set_directory_expiry(
        &mut self,
        id: &str,
        relay: SocketAddr,
        expiry: Instant,
        origin_secs: u64,
    ) {
        let now = Instant::now();
        let previous = self.peers.get(id);
        let was_online = previous.and_then(|p| p.scheduling_deadline(now)).is_some();
        let was_fresh = previous.and_then(|p| p.presence_deadline(now)).is_some();
        let mut changed = false;
        if let Some(peer) = self.peers.get_mut(id) {
            for route in &mut peer.routes {
                if route.addr == relay && route.source == RouteSource::PostOffice {
                    let capped = expiry.min(now + PUBLIC_PRESENCE_TTL);
                    // Only a newer origin registration can renew the shorter public
                    // lease. Compare original wire seconds, without conversion jitter.
                    let newer = route
                        .presence_origin_expires_at
                        .is_none_or(|old| origin_secs > old);
                    let previous = route.presence_expires_at;
                    route.presence_expires_at = Some(if newer {
                        capped
                    } else {
                        route.presence_expires_at.unwrap_or(capped).min(capped)
                    });
                    changed |= previous != route.presence_expires_at;
                    if newer {
                        route.presence_origin_expires_at = Some(origin_secs);
                    }
                }
            }
        }
        self.record_online_edge(id, was_online, was_fresh, now);
        if changed {
            self.publish_observation();
        }
    }

    pub(crate) fn set_registration_origin(
        &mut self,
        id: &str,
        relay: SocketAddr,
        origin: Option<&crate::node::discovery_origin::VerifiedRegistrationOrigin>,
    ) {
        let mut changed = false;
        if let Some(peer) = self.peers.get_mut(id) {
            let now = crate::node::discovery_origin::unix_now();
            let origin = origin.and_then(|proof| proof.current_for(&peer.public, now));
            for route in &mut peer.routes {
                if route.addr == relay
                    && route.source == RouteSource::PostOffice
                    && route.registration_origin.as_ref() != origin
                {
                    route.registration_origin = origin.cloned();
                    changed = true;
                }
            }
        }
        if changed {
            self.publish_observation();
        }
    }

    pub(crate) fn set_directory_origin_hops(
        &mut self,
        id: &str,
        relay: SocketAddr,
        origin_secs: u64,
        hops: Option<u8>,
    ) {
        let mut changed = false;
        if let Some(peer) = self.peers.get_mut(id) {
            for route in &mut peer.routes {
                if route.source == RouteSource::PostOffice
                    && route.addr == relay
                    && route.presence_origin_expires_at == Some(origin_secs)
                {
                    changed |= route.origin_hops != hops;
                    route.origin_hops = hops;
                }
            }
        }
        if changed {
            self.publish_observation();
        }
    }

    pub fn update_routed(
        &mut self,
        announce: &Announce,
        source_ip: IpAddr,
        self_user_id: &str,
    ) -> UpdateOutcome {
        self.update_from(
            announce,
            source_ip,
            announce.tcp_port,
            self_user_id,
            RouteSource::RoutedQuery,
        )
    }

    /// Only nonce-bound, signature-verified discovery can supply this RTT.
    /// Slow paths get up to sixty seconds; healthy samples shrink by five
    /// seconds per observation, avoiding an abrupt return to a strict lease.
    pub(crate) fn update_routed_with_latency(
        &mut self,
        announce: &Announce,
        source_ip: IpAddr,
        own: &str,
        rtt: Duration,
    ) -> UpdateOutcome {
        let previous = self
            .peers
            .get(&announce.user_id)
            .filter(|p| p.public == announce.public())
            .and_then(|p| {
                p.routes
                    .iter()
                    .find(|r| r.source == RouteSource::RoutedQuery && r.addr.ip() == source_ip)
            })
            .and_then(|r| {
                r.presence_expires_at
                    .map(|deadline| deadline.saturating_duration_since(r.last_seen))
            })
            .unwrap_or(PUBLIC_PRESENCE_TTL);
        let measured = (PUBLIC_PRESENCE_TTL
            + rtt
                .saturating_sub(Duration::from_millis(100))
                .min(Duration::from_secs(5))
                * 150)
            .min(PUBLIC_RECONNECT_TTL);
        let lease = measured
            .max(previous.saturating_sub(Duration::from_secs(5)))
            .max(PUBLIC_PRESENCE_TTL);
        let outcome = self.update_routed(announce, source_ip, own);
        if outcome != UpdateOutcome::Rejected
            && let Some(peer) = self.peers.get_mut(&announce.user_id)
            && let Some(route) = peer
                .routes
                .iter_mut()
                .find(|r| r.source == RouteSource::RoutedQuery && r.addr.ip() == source_ip)
        {
            route.presence_expires_at = Some(route.last_seen + lease);
            route.routed_rtt = Some(rtt);
        }
        outcome
    }

    /// Signed relay proof supplied over a Noise-authenticated local bridge
    /// directory. Its TCP port is served locally by that relay's gateway.
    pub fn update_gateway(
        &mut self,
        announce: &Announce,
        gateway_ip: IpAddr,
        gateway_port: u16,
        self_user_id: &str,
    ) -> UpdateOutcome {
        if !announce.post_office || announce.account_id().is_none() || gateway_port == 0 {
            return UpdateOutcome::Rejected;
        }
        self.update_from(
            announce,
            gateway_ip,
            gateway_port,
            self_user_id,
            RouteSource::Gateway,
        )
    }

    /// A signed ordinary peer introduced by a relay. The relay's address is
    /// useful for opaque mailbox delivery but is never a direct peer endpoint.
    /// Post offices need their own verified gateway route instead.
    pub fn update_relayed(
        &mut self,
        announce: &Announce,
        relay: SocketAddr,
        self_user_id: &str,
    ) -> UpdateOutcome {
        if announce.user_id == self_user_id
            || !self.valid_announcement(announce)
            || !self.linked_binding_matches(announce)
            || announce.post_office
            || announce.account_id().is_none()
            || self.peers.get(&announce.user_id).is_some_and(|old| {
                old.public != announce.public() || old.account_id != announce.account_id()
            })
            || self.historical.get(&announce.user_id).is_some_and(|old| {
                old.public() != announce.public() || old.account_id() != announce.account_id()
            })
        {
            return UpdateOutcome::Rejected;
        }
        let now = Instant::now();
        let existing = self.peers.get(&announce.user_id);
        let existed = existing.is_some();
        let name_changed = existing.is_some_and(|peer| peer.name != announce.name);
        let mut routes = existing.map(|peer| peer.routes.clone()).unwrap_or_default();
        let route_changed = !routes
            .iter()
            .any(|route| route.addr == relay && route.source == RouteSource::PostOffice);
        let prior = routes
            .iter()
            .find(|route| route.addr == relay && route.source == RouteSource::PostOffice);
        let prior_expiry = prior.and_then(|route| route.presence_expires_at);
        let prior_origin = prior.and_then(|route| route.presence_origin_expires_at);
        let prior_hops = prior.and_then(|route| route.origin_hops);
        let prior_registration = prior.and_then(|route| route.registration_origin.clone());
        routes.retain(|route| route.addr != relay || route.source != RouteSource::PostOffice);
        routes.push(PeerEndpoint {
            addr: relay,
            source: RouteSource::PostOffice,
            last_seen: now,
            last_authenticated: None,
            routed_rtt: None,
            presence_expires_at: prior_expiry,
            presence_origin_expires_at: prior_origin,
            origin_hops: prior_hops,
            registration_origin: prior_registration,
        });
        if routes.len() > MAX_ROUTES_PER_PEER {
            routes.remove(0);
        }
        if !existed
            && self.peers.len() >= MAX_PEERS
            && let Some(oldest) = self
                .peers
                .iter()
                .min_by_key(|(_, peer)| peer.last_seen)
                .map(|(id, _)| id.clone())
        {
            self.peers.remove(&oldest);
            self.remove_live(&oldest);
        }
        // A relay can refresh its own route without replacing another fresh
        // name. Keep the entire signed proof together, including across staging.
        let preferred = self.announcements.get(&announce.user_id).filter(|live| {
            name_changed && live.prefers_current_display(announce, relay, &routes, now)
        });
        let name_changed = name_changed && preferred.is_none();
        let name = if let Some(live) = preferred {
            live.proof.name.clone()
        } else {
            if self.historical.len() < MAX_PEERS || self.historical.contains_key(&announce.user_id)
            {
                self.store_history(announce);
            }
            self.store_live(announce, (relay, RouteSource::PostOffice), &routes, now);
            announce.name.clone()
        };
        let direct = preferred_route(&routes).map(|route| route.addr);
        self.peers.insert(
            announce.user_id.clone(),
            PeerRecord {
                public: announce.public(),
                addr: direct.unwrap_or(relay),
                routes,
                name,
                post_office: false,
                account_id: announce.account_id(),
                last_seen: now,
            },
        );
        if route_changed {
            self.channel_routes.insert(announce.user_id.clone());
        }
        if route_changed || name_changed {
            self.notify_changes();
        }
        if existed {
            UpdateOutcome::Refreshed
        } else {
            UpdateOutcome::New
        }
    }

    /// Stage a directory route without evicting an unrelated peer at capacity.
    pub(crate) fn stage_relayed(
        &mut self,
        announce: &Announce,
        relay: SocketAddr,
        self_user_id: &str,
    ) -> Option<RelayedRollback> {
        if !self.peers.contains_key(&announce.user_id) && self.peers.len() >= MAX_PEERS {
            return None;
        }
        let previous = self
            .peers
            .get(&announce.user_id)
            .map(|peer| peer.routes.clone())
            .unwrap_or_default();
        if self.update_relayed(announce, relay, self_user_id) == UpdateOutcome::Rejected {
            return None;
        }
        let accepted = self.peers.get(&announce.user_id)?;
        let staged = accepted
            .routes
            .iter()
            .find(|route| route.addr == relay && route.source == RouteSource::PostOffice)?
            .clone();
        // Retain only records this update changed. Restoring the entire old
        // snapshot would resurrect routes independently removed while awaiting IO.
        let current = &accepted.routes;
        let previous = previous
            .into_iter()
            .enumerate()
            .filter(|(_, old)| {
                !current.iter().any(|route| {
                    route.addr == old.addr
                        && route.source == old.source
                        && route.last_seen == old.last_seen
                        && route.last_authenticated == old.last_authenticated
                })
            })
            .collect();
        let live = self.announcements.get(&announce.user_id)?;
        let display = if accepted.name != announce.name {
            if live.origin.1 == RouteSource::PostOffice {
                RelayDisplay::KeptRelayName
            } else {
                RelayDisplay::KeptDirectName
            }
        } else if live.proof.sig != announce.sig {
            RelayDisplay::ReusedSignature
        } else {
            RelayDisplay::Accepted
        };
        Some(RelayedRollback {
            user_id: announce.user_id.clone(),
            public: announce.public(),
            previous,
            staged,
            display,
        })
    }

    /// Restore overwritten or capacity-evicted routes without replacing newer
    /// direct/authenticated observations. Revocation must not restore old relay paths.
    pub(crate) fn rollback_relayed(&mut self, undo: RelayedRollback, restore_relays: bool) {
        let Some(peer) = self
            .peers
            .get_mut(&undo.user_id)
            .filter(|peer| peer.public == undo.public)
        else {
            return;
        };
        peer.routes.retain(|route| {
            !(route.addr == undo.staged.addr
                && route.source == undo.staged.source
                && route.last_seen == undo.staged.last_seen
                && route.last_authenticated == undo.staged.last_authenticated)
        });
        for (index, route) in undo.previous {
            if (!restore_relays && route.source == RouteSource::PostOffice)
                || peer
                    .routes
                    .iter()
                    .any(|current| current.addr == route.addr && current.source == route.source)
            {
                continue;
            }
            // A concurrent discovery may have consumed the restored slot. Keep
            // independently learned routes ahead of the oldest mailbox hint.
            if peer.routes.len() == MAX_ROUTES_PER_PEER {
                let oldest_relay = peer
                    .routes
                    .iter()
                    .enumerate()
                    .filter(|(_, current)| current.source == RouteSource::PostOffice)
                    .min_by_key(|(_, current)| current.last_seen)
                    .map(|(index, _)| index);
                if route.source == RouteSource::PostOffice {
                    continue;
                }
                let Some(oldest_relay) = oldest_relay else {
                    continue;
                };
                peer.routes.remove(oldest_relay);
            }
            peer.routes.insert(index.min(peer.routes.len()), route);
        }
        if let Some(route) = preferred_route(&peer.routes) {
            peer.addr = route.addr;
            peer.last_seen = route.last_seen;
            self.channel_routes.insert(undo.user_id.clone());
        } else {
            self.peers.remove(&undo.user_id);
            self.remove_live(&undo.user_id);
        }
        self.notify_changes();
    }

    fn update_from(
        &mut self,
        announce: &Announce,
        source_ip: IpAddr,
        port: u16,
        self_user_id: &str,
        source: RouteSource,
    ) -> UpdateOutcome {
        if announce.user_id == self_user_id {
            return UpdateOutcome::Rejected; // self-filter
        }
        if !self.valid_announcement(announce) || !self.linked_binding_matches(announce) {
            return UpdateOutcome::Rejected;
        }
        if self.historical.get(&announce.user_id).is_some_and(|old| {
            old.public() != announce.public()
                || (old.account_id().is_some() && old.account_id() != announce.account_id())
        }) {
            if self.conflicting_history.insert(announce.user_id.clone()) {
                self.invalidate_metadata();
            }
        } else if self.historical.len() < MAX_PEERS
            || self.historical.contains_key(&announce.user_id)
        {
            self.store_history(announce);
        }
        let addr = SocketAddr::new(source_ip, port);
        let previous = self.peers.get(&announce.user_id);
        let existed = previous.is_some();
        let route_changed = previous.is_none_or(|peer| {
            peer.public != announce.public() || !peer.routes.iter().any(|route| route.addr == addr)
        });
        let now = Instant::now();
        let same_participant = previous.filter(|p| {
            p.public == announce.public()
                && p.account_id == announce.account_id()
                && p.post_office == announce.post_office
        });
        let was_online = same_participant
            .and_then(|p| p.scheduling_deadline(now))
            .is_some();
        let was_fresh = same_participant
            .and_then(|p| p.presence_deadline(now))
            .is_some();
        // A fresh directory entry can coexist with an expired direct path.
        let direct_was_fresh = same_participant.is_some_and(|peer| {
            peer.routes.iter().any(|route| {
                route.addr == addr
                    && route.is_direct()
                    && route.public_presence_deadline().is_some_and(|at| at > now)
            })
        });
        let mut routes = previous
            .filter(|peer| peer.public == announce.public())
            .map(|peer| peer.routes.clone())
            .unwrap_or_default();
        let previous_route = routes
            .iter()
            .find(|route| route.addr == addr && route.source == source);
        let previous_auth = previous_route.and_then(|route| route.last_authenticated);
        routes.retain(|route| {
            route.source != source || (route.addr != addr && route.addr.ip() != source_ip)
        });
        routes.push(PeerEndpoint {
            addr,
            source,
            last_seen: now,
            last_authenticated: previous_auth,
            routed_rtt: None,
            presence_expires_at: (source == RouteSource::Authenticated)
                .then_some(now + PUBLIC_PRESENCE_TTL),
            presence_origin_expires_at: None,
            origin_hops: None,
            registration_origin: None,
        });
        if routes.len() > MAX_ROUTES_PER_PEER {
            routes.remove(0);
        }
        // Cap enforcement: a NEW peer that would push us over MAX_PEERS evicts the
        // least-recently-seen existing peer first, so a flood of distinct fake ids can
        // churn the table but never grows it past the cap. Known peers (refreshes) are
        // exempt — they overwrite in place and don't add an entry.
        if !existed
            && self.peers.len() >= MAX_PEERS
            && let Some(oldest) = self
                .peers
                .iter()
                .min_by_key(|(_, r)| r.last_seen)
                .map(|(id, _)| id.clone())
        {
            self.peers.remove(&oldest);
            self.remove_live(&oldest);
        }
        self.store_live(announce, (addr, source), &routes, now);
        self.peers.insert(
            announce.user_id.clone(),
            PeerRecord {
                public: announce.public(),
                addr: preferred_route(&routes).map_or(addr, |route| route.addr),
                routes,
                name: announce.name.clone(),
                post_office: announce.post_office,
                account_id: announce.account_id(),
                last_seen: now,
            },
        );
        self.record_online_edge(&announce.user_id, was_online, was_fresh, now);
        // A restored direct path may carry recent pending DMs even when
        // the participant never went offline. Directory renewals alone must
        // not consume the direct route's recovery credit.
        if was_online
            && !direct_was_fresh
            && !matches!(source, RouteSource::PostOffice | RouteSource::Gateway)
            && !self.online_peers.contains_key(&announce.user_id)
        {
            self.route_recovered(&announce.user_id, now);
        }
        if route_changed {
            self.channel_routes.insert(announce.user_id.clone());
            self.changes.notify_one();
        }
        self.publish_observation();
        if existed {
            UpdateOutcome::Refreshed
        } else {
            UpdateOutcome::New
        }
    }

    pub fn get(&self, user_id: &str) -> Option<&PeerRecord> {
        self.peers.get(user_id)
    }

    /// Record a live address only after a pinned Noise handshake succeeded.
    pub fn mark_authenticated(&mut self, public: &PublicIdentity, addr: SocketAddr) {
        let Some(peer) = self
            .peers
            .get_mut(&public.user_id())
            .filter(|peer| peer.public == *public)
        else {
            return;
        };
        let now = Instant::now();
        let recovered;
        let mut new_route = false;
        if let Some(route) = peer.routes.iter_mut().find(|route| route.addr == addr) {
            recovered = route
                .last_authenticated
                .is_none_or(|t| now.duration_since(t) >= PUBLIC_PRESENCE_TTL);
            route.last_authenticated = Some(now);
            if route.source == RouteSource::Authenticated {
                route.last_seen = now;
            }
        } else {
            peer.routes.push(PeerEndpoint {
                addr,
                source: RouteSource::Authenticated,
                last_seen: now,
                last_authenticated: Some(now),
                routed_rtt: None,
                presence_expires_at: None,
                presence_origin_expires_at: None,
                origin_hops: None,
                registration_origin: None,
            });
            if peer.routes.len() > MAX_ROUTES_PER_PEER {
                peer.routes.remove(0);
            }
            new_route = true;
            recovered = true;
        }
        peer.addr = addr;
        peer.last_seen = now;
        if recovered {
            self.route_recovered(&public.user_id(), now);
        }
        if new_route {
            self.channel_routes.insert(public.user_id());
            self.notify_changes();
        }
    }

    /// Signed source proof retained only while the corresponding roster entry is live.
    pub fn announcement(&self, public: &PublicIdentity) -> Option<&Announce> {
        self.announcements
            .get(&public.user_id())
            .map(|live| &live.proof)
            .filter(|a| a.public() == *public)
    }

    pub fn announcements(&self) -> Vec<Announce> {
        self.announcements
            .values()
            .map(|live| live.proof.clone())
            .collect()
    }

    /// Bounded signed identity history; never implies online presence or permission.
    pub(crate) fn historical_announcements(&self) -> Vec<Announce> {
        self.historical
            .iter()
            .filter(|(id, _)| !self.conflicting_history.contains(*id))
            .map(|(_, proof)| proof.clone())
            .collect()
    }

    pub fn peers(&self) -> Vec<PeerRecord> {
        self.peer_records().cloned().collect()
    }

    pub(crate) fn peer_records(&self) -> impl Iterator<Item = &PeerRecord> {
        self.peers.values()
    }

    /// The known peers that advertise the post-office role.
    pub fn post_offices(&self) -> Vec<PeerRecord> {
        self.peers
            .values()
            .filter(|r| r.post_office)
            .cloned()
            .collect()
    }

    /// The public identities of all known devices belonging to `account_id`.
    /// Empty if none are currently known. This is how an account resolves to the
    /// set of endpoints a message must fan out to.
    pub fn devices_of_account(&self, account_id: &str) -> Vec<PublicIdentity> {
        self.peers
            .values()
            .filter(|r| r.account_id.as_deref() == Some(account_id))
            .map(|r| r.public.clone())
            .collect()
    }

    /// Drop peers not seen within `ttl`.
    pub fn evict_stale(&mut self, ttl: Duration) {
        let before: usize = self.peers.values().map(|peer| peer.routes.len() + 1).sum();
        let now = Instant::now();
        self.peers.retain(|id, r| {
            let old_len = r.routes.len();
            r.routes.retain(|route| {
                let lifespan = match route.source {
                    RouteSource::Lan | RouteSource::Discovery => ttl,
                    RouteSource::RoutedQuery => ttl.max(Duration::from_secs(120)),
                    RouteSource::Gateway => ttl.max(Duration::from_secs(45)),
                    RouteSource::Authenticated => ttl.max(Duration::from_secs(300)),
                    RouteSource::PostOffice => ttl.max(Duration::from_secs(45)),
                };
                now.saturating_duration_since(route.last_seen) < lifespan
                    || (route.source == RouteSource::PostOffice
                        && route
                            .public_presentation_deadline(false)
                            .is_some_and(|deadline| deadline > now))
            });
            if r.routes.len() != old_len {
                self.channel_routes.insert(id.clone());
            }
            if let Some(last) = preferred_route(&r.routes) {
                r.addr = last.addr;
                r.last_seen = last.last_seen;
                true
            } else {
                now.saturating_duration_since(r.last_seen) < ttl
            }
        });
        self.channel_routes.retain(|id| self.peers.contains_key(id));
        self.recovery.retain(|id, _| self.peers.contains_key(id));
        self.opened_at.retain(|id, _| self.peers.contains_key(id));
        self.pending_routes.retain(|id| self.peers.contains_key(id));
        self.online_peers
            .retain(|id, _| self.peers.contains_key(id));
        let live_before = self.announcements.len();
        self.announcements
            .retain(|id, _| self.peers.contains_key(id));
        if live_before != self.announcements.len() {
            self.invalidate_metadata();
        }
        let after: usize = self.peers.values().map(|peer| peer.routes.len() + 1).sum();
        if before != after {
            self.notify_changes();
        }
    }

    /// Authenticated private presence supersedes an earlier public sighting.
    pub fn forget(&mut self, public: &PublicIdentity) {
        let id = public.user_id();
        if self.peers.get(&id).is_some_and(|p| p.public == *public) {
            self.peers.remove(&id);
            self.remove_live(&id);
            self.notify_changes();
        }
    }

    /// Withdraw only the mailbox introduction, preserving independently
    /// discovered LAN or routed paths for the same identity.
    pub fn forget_relayed(&mut self, user_id: &str) {
        let Some(peer) = self.peers.get_mut(user_id) else {
            return;
        };
        let old_len = peer.routes.len();
        peer.routes
            .retain(|route| route.source != RouteSource::PostOffice);
        if peer.routes.len() != old_len {
            self.channel_routes.insert(user_id.to_owned());
        }
        if let Some(route) = preferred_route(&peer.routes) {
            peer.addr = route.addr;
            peer.last_seen = route.last_seen;
        } else {
            self.peers.remove(user_id);
            self.remove_live(user_id);
        }
        self.notify_changes();
    }
}

#[cfg(test)]
mod routed_tests {
    fn assert_metadata_oracle(roster: &mut Roster) -> [u8; 32] {
        use sha2::{Digest, Sha256};
        let mut live = roster.announcements();
        live.sort_by(|a, b| a.user_id.cmp(&b.user_id));
        let mut historical = roster.historical_announcements();
        historical.sort_by(|a, b| a.user_id.cmp(&b.user_id));
        let oracle: [u8; 32] =
            Sha256::digest(bincode::serialize(&(historical, live)).unwrap()).into();
        assert_eq!(roster.metadata_digest().unwrap(), oracle);
        oracle
    }

    #[test]
    fn metadata_digest_tracks_capacity_eviction_in_both_admission_paths() {
        for relayed in [false, true] {
            let mut roster = Roster::default();
            let account = Account::generate();
            let ip = "127.0.0.1".parse().unwrap();
            let relay = "127.0.0.2:47479".parse().unwrap();
            for _ in 0..MAX_PEERS {
                let proof = Announce::new_with_account(
                    &DeviceIdentity::generate(),
                    &account,
                    "Peer",
                    47475,
                );
                roster.update(&proof, ip, "self");
            }
            let before = assert_metadata_oracle(&mut roster);
            let victim = roster
                .peers
                .iter()
                .min_by_key(|(_, p)| p.last_seen)
                .unwrap()
                .0
                .clone();
            let incoming =
                Announce::new_with_account(&DeviceIdentity::generate(), &account, "New", 47475);
            if relayed {
                roster.update_relayed(&incoming, relay, "self");
            } else {
                roster.update(&incoming, ip, "self");
            }
            assert_eq!(roster.peers.len(), MAX_PEERS);
            assert!(!roster.announcements.contains_key(&victim));
            assert_ne!(assert_metadata_oracle(&mut roster), before);
        }
    }

    #[test]
    fn metadata_digest_tracks_conflict_recovery_relay_rollback_and_expiry() {
        let mut roster = Roster::default();
        let device = DeviceIdentity::generate();
        let account = Account::generate();
        let proof = Announce::new_with_account(&device, &account, "Peer", 47475);
        let ip = "127.0.0.1".parse().unwrap();
        let relay = "127.0.0.2:47479".parse().unwrap();
        let empty = assert_metadata_oracle(&mut roster);
        let undo = roster.stage_relayed(&proof, relay, "self").unwrap();
        let staged = assert_metadata_oracle(&mut roster);
        roster.update(&proof, ip, "self");
        roster.rollback_relayed(undo, false);
        assert_eq!(assert_metadata_oracle(&mut roster), staged);
        roster.forget_relayed(&proof.user_id);
        assert_eq!(assert_metadata_oracle(&mut roster), staged);
        let rebuilds = roster.metadata_rebuilds;
        let mut invalid = proof.clone();
        invalid.sig[0] ^= 1;
        assert_eq!(roster.update(&invalid, ip, "self"), UpdateOutcome::Rejected);
        assert_eq!(
            roster.update(&proof, ip, &proof.user_id),
            UpdateOutcome::Rejected
        );
        roster.mark_authenticated(&device.public(), "127.0.0.3:47475".parse().unwrap());
        assert_eq!(assert_metadata_oracle(&mut roster), staged);
        assert_eq!(roster.metadata_rebuilds, rebuilds);
        let adopted = Announce::new_with_account(&device, &Account::generate(), "Adopted", 47476);
        roster.update(&adopted, ip, "self");
        assert!(roster.historical_announcements().is_empty());
        assert_ne!(assert_metadata_oracle(&mut roster), staged);
        roster.authorize_verified_account_transition(
            &device.public(),
            adopted.account_cert.as_ref().unwrap(),
        );
        assert_eq!(assert_metadata_oracle(&mut roster), empty);
        assert_eq!(roster.update(&proof, ip, "self"), UpdateOutcome::Rejected);
        roster.update(&adopted, ip, "self");
        assert_metadata_oracle(&mut roster);
        roster.forget(&device.public());
        let historical = assert_metadata_oracle(&mut roster);
        assert_ne!(historical, empty);
        let undo = roster.stage_relayed(&adopted, relay, "self").unwrap();
        assert_metadata_oracle(&mut roster);
        roster.rollback_relayed(undo, false);
        assert_eq!(assert_metadata_oracle(&mut roster), historical);
        roster.update(&adopted, ip, "self");
        roster.update_relayed(&adopted, relay, "self");
        let live = assert_metadata_oracle(&mut roster);
        // Only the LAN route expires: retained relay must keep the live proof.
        roster
            .peers
            .get_mut(&proof.user_id)
            .unwrap()
            .routes
            .iter_mut()
            .filter(|r| r.source != RouteSource::PostOffice)
            .for_each(|r| r.last_seen = Instant::now() - Duration::from_secs(500));
        roster.evict_stale(Duration::from_secs(1));
        assert_eq!(assert_metadata_oracle(&mut roster), live);
        let peer = roster.peers.get_mut(&proof.user_id).unwrap();
        peer.last_seen = Instant::now() - Duration::from_secs(500);
        for route in &mut peer.routes {
            route.last_seen = peer.last_seen;
        }
        roster.evict_stale(Duration::from_secs(1));
        assert_eq!(assert_metadata_oracle(&mut roster), historical);
    }

    #[test]
    fn historical_digest_reuses_only_the_same_peer_and_unchanged_proof() {
        use sha2::{Digest, Sha256};
        let mut roster = Roster::default();
        let device = DeviceIdentity::generate();
        let public = device.public();
        let account = Account::generate();
        let proof = Announce::new_with_account(&device, &account, "Peer", 47475);
        let ip = "127.0.0.1".parse().unwrap();
        let digest =
            |a: &Announce| -> [u8; 32] { Sha256::digest(bincode::serialize(a).unwrap()).into() };
        let observe = |r: &mut Roster| r.historical_announcement_digest(&public).unwrap();
        for _ in 0..8 {
            assert_eq!(observe(&mut roster), None);
        }
        assert_eq!(roster.history_digest_lookups, 1);
        roster.update(&proof, ip, "self");
        let expected = Some(digest(&proof));
        for _ in 0..8 {
            roster.update(&proof, ip, "self");
            assert_eq!(observe(&mut roster), expected);
        }
        assert_eq!(roster.history_digest_lookups, 2);
        let mut different = public.clone();
        different.x25519_pub[0] ^= 1;
        assert_eq!(
            roster.historical_announcement_digest(&different).unwrap(),
            None
        );
        assert_eq!(observe(&mut roster), expected);
        assert_eq!(roster.history_digest_lookups, 4);
        let next = Announce::new_with_account(&device, &account, "Renamed", 47476);
        roster.update(&next, ip, "self");
        assert_eq!(observe(&mut roster), Some(digest(&next)));
        let adopted = Announce::new_with_account(&device, &Account::generate(), "Adopted", 47477);
        roster.update(&adopted, ip, "self");
        assert_eq!(observe(&mut roster), None);
        roster
            .authorize_verified_account_transition(&public, adopted.account_cert.as_ref().unwrap());
        assert_eq!(observe(&mut roster), None);
        roster.update(&adopted, ip, "self");
        assert_eq!(observe(&mut roster), Some(digest(&adopted)));
    }

    #[test]
    fn metadata_digest_reuses_equal_heartbeats_and_tracks_exports() {
        use sha2::{Digest, Sha256};
        let mut roster = Roster::default();
        let device = DeviceIdentity::generate();
        let account = Account::generate();
        let proof = Announce::new_with_account(&device, &account, "Peer", 47475);
        let ip = "127.0.0.1".parse().unwrap();
        roster.update(&proof, ip, "self");
        let first = roster.metadata_digest().unwrap();
        let count = roster.metadata_rebuilds;
        for _ in 0..8 {
            roster.update(&proof, ip, "self");
            assert_eq!(roster.metadata_digest().unwrap(), first);
        }
        assert_eq!(
            roster.metadata_rebuilds, count,
            "warm heartbeat must not materialize metadata"
        );
        let renamed = Announce::new_with_account(&device, &account, "Renamed", 47476);
        roster.update(&renamed, ip, "self");
        let changed = roster.metadata_digest().unwrap();
        assert_ne!(first, changed);
        let mut live = roster.announcements();
        live.sort_by(|a, b| a.user_id.cmp(&b.user_id));
        let oracle: [u8; 32] =
            Sha256::digest(bincode::serialize(&(roster.historical_announcements(), live)).unwrap())
                .into();
        assert_eq!(changed, oracle);
        let office = Announce::new_post_office_with_account(&device, &account, "Renamed", 47476);
        roster.update(&office, ip, "self");
        assert_ne!(assert_metadata_oracle(&mut roster), changed);
        let mut observations = roster.subscribe_changes();
        let rebuilds = roster.metadata_rebuilds;
        roster.update(&office, "127.0.0.4".parse().unwrap(), "self");
        assert!(observations.has_changed().unwrap());
        observations.borrow_and_update();
        assert_metadata_oracle(&mut roster);
        assert_eq!(roster.metadata_rebuilds, rebuilds);
    }

    #[test]
    fn identical_announcements_reuse_only_live_verified_proofs() {
        use crate::discovery::announce::verification_observations;
        use crate::identity::account::certificate_observations;
        for relayed in [false, true] {
            let device = DeviceIdentity::generate();
            let account = Account::generate();
            let proof = Announce::new_with_account(&device, &account, "Peer", 47475);
            let mut roster = Roster::default();
            let source: SocketAddr = "127.0.0.1:47479".parse().unwrap();
            let update = |roster: &mut Roster, proof: &Announce| {
                if relayed {
                    roster.update_relayed(proof, source, "self")
                } else {
                    roster.update(proof, source.ip(), "self")
                }
            };
            certificate_observations::reset();
            verification_observations::reset();
            assert_eq!(update(&mut roster, &proof), UpdateOutcome::New);
            assert!(certificate_observations::count() > 0);
            let mut observations = roster.subscribe_changes();
            let old = Instant::now() - Duration::from_secs(60);
            for route in &mut roster.peers.get_mut(&proof.user_id).unwrap().routes {
                route.last_seen = old;
            }
            certificate_observations::reset();
            verification_observations::reset();
            for _ in 0..8 {
                assert_eq!(update(&mut roster, &proof), UpdateOutcome::Refreshed);
            }
            assert_eq!(
                certificate_observations::count(),
                0,
                "identical already-verified heartbeats repeated certificate verification"
            );
            assert_eq!(
                verification_observations::count(),
                0,
                "live roster proofs must avoid even intrinsic verification requests"
            );
            assert!(
                roster
                    .get(&proof.user_id)
                    .unwrap()
                    .routes
                    .iter()
                    .all(|r| r.last_seen > old)
            );
            assert_eq!(
                observations.has_changed().unwrap(),
                !relayed,
                "reuse must preserve direct presence and relay-origin freshness semantics"
            );
            observations.borrow_and_update();
            roster.forget(&device.public());
            certificate_observations::reset();
            verification_observations::reset();
            assert_eq!(update(&mut roster, &proof), UpdateOutcome::New);
            assert!(
                verification_observations::count() > 0,
                "forgotten presence must cross the verification boundary again"
            );
            let peer = roster.peers.get_mut(&proof.user_id).unwrap();
            peer.last_seen = old;
            for route in &mut peer.routes {
                route.last_seen = old;
            }
            roster.evict_stale(Duration::ZERO);
            assert!(roster.announcement(&device.public()).is_none());
            certificate_observations::reset();
            verification_observations::reset();
            assert_eq!(update(&mut roster, &proof), UpdateOutcome::New);
            assert!(
                verification_observations::count() > 0,
                "evicted presence must cross the verification boundary again"
            );
        }
    }

    #[test]
    fn announcement_reuse_rechecks_changes_and_current_account_binding() {
        use crate::identity::account::certificate_observations;
        let device = DeviceIdentity::generate();
        let account = Account::generate();
        let proof = Announce::new_with_account(&device, &account, "Peer", 47475);
        let source: IpAddr = "127.0.0.1".parse().unwrap();
        let mut roster = Roster::default();
        assert!(roster.update(&proof, source, "self").accepted());
        let mut forged = vec![proof.clone(); 7];
        forged[0].name.push('!');
        forged[1].tcp_port += 1;
        forged[2].post_office = true;
        forged[3].x25519_pub[0] ^= 1;
        forged[4].sig[0] ^= 1;
        forged[5].account_cert.as_mut().unwrap().signature[0] ^= 1;
        forged[6].account_cert.as_mut().unwrap().account_ed25519_pub[0] ^= 1;
        for bad in forged {
            for _ in 0..2 {
                assert_eq!(roster.update(&bad, source, "self"), UpdateOutcome::Rejected);
                assert_eq!(
                    roster.update_relayed(&bad, "127.0.0.1:47479".parse().unwrap(), "self"),
                    UpdateOutcome::Rejected
                );
            }
            assert_eq!(roster.announcement(&device.public()), Some(&proof));
        }
        let renamed = Announce::new_with_account(&device, &account, "Renamed", 47475);
        certificate_observations::reset();
        assert!(roster.update(&renamed, source, "self").accepted());
        assert!(certificate_observations::count() > 0);
        let adopted = Announce::new_with_account(&device, &Account::generate(), "Adopted", 47475);
        roster.authorize_linked_account(&device.public(), adopted.account_cert.as_ref().unwrap());
        assert_eq!(
            roster.update(&renamed, source, "self"),
            UpdateOutcome::Rejected
        );
        assert!(roster.update(&adopted, source, "self").accepted());
        assert_eq!(
            roster.update_relayed(&renamed, "127.0.0.1:47479".parse().unwrap(), "self"),
            UpdateOutcome::Rejected
        );
        assert_eq!(roster.announcement(&device.public()), Some(&adopted));
    }

    #[test]
    fn registration_origin_is_bound_to_the_exact_directory_route_and_clears_on_omission() {
        use crate::node::discovery_origin::{OriginConsent, RegistrationOrigin};
        let device = DeviceIdentity::generate();
        let office = DeviceIdentity::generate();
        let proof = Announce::new_with_account(&device, &Account::generate(), "Duncan", 1);
        let now_secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let origin = RegistrationOrigin::new(
            &office,
            "Windows 10 office",
            OriginConsent::new(&device, &office.public(), now_secs + 10),
        )
        .unwrap();
        let mut roster = Roster::default();
        let relay = "127.0.0.1:47479".parse().unwrap();
        let other_relay = "127.0.0.2:47479".parse().unwrap();
        roster.update_relayed(&proof, relay, "self");
        roster.update_relayed(&proof, other_relay, "self");
        let checks = &crate::node::discovery_origin::ORIGIN_SIGNATURE_CHECKS;
        let before = checks.get();
        let origin = origin.into_verified(&device.public(), now_secs).unwrap();
        roster.set_registration_origin(&proof.user_id, relay, Some(&origin));
        assert_eq!(
            checks.get() - before,
            2,
            "verify each signature once across admission and roster publication"
        );
        let peer = roster.get(&proof.user_id).unwrap();
        assert_eq!(
            peer.routes
                .iter()
                .find(|route| route.addr == relay)
                .unwrap()
                .registration_origin
                .as_ref()
                .unwrap()
                .office_user_id(),
            office.user_id()
        );
        assert!(
            peer.routes
                .iter()
                .find(|route| route.addr == other_relay)
                .unwrap()
                .registration_origin
                .is_none()
        );
        // Directory staging preserves the last committed metadata until commit;
        // an accepted omission, including a legacy reply, removes it.
        roster.update_relayed(&proof, relay, "self");
        assert!(
            roster
                .get(&proof.user_id)
                .unwrap()
                .routes
                .iter()
                .find(|route| route.addr == relay)
                .unwrap()
                .registration_origin
                .is_some()
        );
        roster.set_registration_origin(&proof.user_id, relay, None);
        assert!(
            roster
                .get(&proof.user_id)
                .unwrap()
                .routes
                .iter()
                .find(|route| route.addr == relay)
                .unwrap()
                .registration_origin
                .is_none()
        );

        let stranger = DeviceIdentity::generate();
        let other_proof = Announce::new_with_account(&stranger, &Account::generate(), "Other", 1);
        roster.update_relayed(&other_proof, relay, "self");
        roster.set_registration_origin(&other_proof.user_id, relay, Some(&origin));
        assert!(
            roster.get(&other_proof.user_id).unwrap().routes[0]
                .registration_origin
                .is_none(),
            "another participant cannot borrow consent"
        );
    }

    #[test]
    fn online_retry_edges_wait_for_fresh_evidence_if_first_lease_was_missed() {
        let proof = Announce::new_with_account(
            &DeviceIdentity::generate(),
            &Account::generate(),
            "peer",
            1,
        );
        let mut roster = Roster::default();
        let relay = "127.0.0.1:47479".parse().unwrap();
        let id = &proof.user_id;
        roster.update_relayed(&proof, relay, "self");
        roster.set_directory_expiry(id, relay, Instant::now() + PUBLIC_PRESENCE_TTL, 1);
        roster.peers.get_mut(id).unwrap().routes[0].presence_expires_at =
            Some(Instant::now() - Duration::from_secs(5));
        assert!(roster.take_online_peers().is_empty());
        roster.set_directory_expiry(id, relay, Instant::now() + PUBLIC_PRESENCE_TTL, 1);
        assert!(roster.take_online_peers().is_empty());
        roster.set_directory_expiry(id, relay, Instant::now() + PUBLIC_PRESENCE_TTL, 2);
        assert_eq!(roster.take_online_peers().len(), 1);
        assert!(roster.take_online_peers().is_empty());
    }

    #[test]
    fn online_retry_edges_tolerate_cross_network_gaps_but_preserve_direct_repair() {
        let device = DeviceIdentity::generate();
        let proof = Announce::new_with_account(&device, &Account::generate(), "peer", 1);
        let mut roster = Roster::default();
        let relay: SocketAddr = "127.0.0.1:47479".parse().unwrap();
        let id = &proof.user_id;
        let mut repairs = roster.subscribe_direct_repairs();
        for origin in 1..=31 {
            roster.update_relayed(&proof, relay, "self");
            roster.set_directory_expiry(id, relay, Instant::now() + PUBLIC_PRESENCE_TTL, origin);
            assert_eq!(roster.take_online_peers().len(), usize::from(origin == 1));
            assert!(roster.take_repairs().0.is_empty());
            // Age the observation by 20 seconds, leaving only continuity.
            roster.peers.get_mut(id).unwrap().routes[0].presence_expires_at =
                Some(Instant::now() - Duration::from_secs(5));
            assert!(
                roster
                    .get(id)
                    .unwrap()
                    .presence_evidence(Instant::now())
                    .is_empty()
            );
        }
        assert!(!repairs.has_changed().unwrap());
        let ip = "100.64.0.1".parse().unwrap();
        roster.update_routed(&proof, ip, "self");
        assert!(roster.take_online_peers().is_empty());
        assert_eq!(roster.take_repairs().0, vec![device.public()]);
        assert!(repairs.has_changed().unwrap());
        repairs.mark_unchanged();
        let first_repair = roster.last_direct_repair(id).unwrap();
        roster.peers.get_mut(id).unwrap().routes[1].last_seen -= Duration::from_secs(20);
        roster.update_routed(&proof, ip, "self");
        assert!(roster.take_online_peers().is_empty());
        assert!(roster.take_repairs().0.is_empty());
        assert!(!repairs.has_changed().unwrap());
        assert_eq!(roster.last_direct_repair(id), Some(first_repair));
        // A fresh office must not mask recovery at the same direct address.
        roster.set_directory_expiry(id, relay, Instant::now() + PUBLIC_PRESENCE_TTL, 32);
        *roster.recovery.get_mut(id).unwrap() -= Duration::from_secs(61);
        let aged = roster.last_direct_repair(id);
        roster.peers.get_mut(id).unwrap().routes[1].last_seen -= Duration::from_secs(20);
        roster.update_routed(&proof, ip, "self");
        assert!(roster.take_online_peers().is_empty());
        assert_eq!(roster.take_repairs().0, vec![device.public()]);
        assert!(repairs.has_changed().unwrap());
        assert!(roster.last_direct_repair(id) > aged);
        for route in &mut roster.peers.get_mut(id).unwrap().routes {
            route.last_seen -= CROSS_NETWORK_PRESENCE_TTL;
            route.presence_expires_at = Some(Instant::now() - CROSS_NETWORK_PRESENCE_TTL);
        }
        roster.update_routed(&proof, ip, "self");
        assert_eq!(roster.take_online_peers().len(), 1);
        assert!(roster.take_repairs().0.is_empty());

        roster.forget(&device.public());
        roster.update(&proof, ip, "self");
        assert_eq!(roster.take_online_peers().len(), 1);
        roster.peers.get_mut(id).unwrap().routes[0].last_seen -= PUBLIC_PRESENCE_TTL;
        roster.update(&proof, ip, "self");
        assert_eq!(roster.take_online_peers().len(), 1);
    }

    #[test]
    fn online_retry_edges_require_live_presence_and_coalesce_heartbeats() {
        let device = DeviceIdentity::generate();
        let proof = Announce::new_with_account(&device, &Account::generate(), "member", 1);
        let mut roster = Roster::default();
        let relay = "127.0.0.1:47479".parse().unwrap();
        roster.update_relayed(&proof, relay, "self");
        assert!(roster.take_online_peers().is_empty());
        roster.set_directory_expiry(
            &proof.user_id,
            relay,
            Instant::now() + PUBLIC_PRESENCE_TTL,
            100,
        );
        assert_eq!(
            roster
                .take_online_peers()
                .into_iter()
                .map(|(peer, _)| peer)
                .collect::<Vec<_>>(),
            vec![device.public()]
        );
        roster.update(&proof, relay.ip(), "self");
        assert!(roster.take_online_peers().is_empty());
        assert_eq!(roster.take_repairs().0, vec![device.public()]);
        roster.update(&proof, relay.ip(), "self");
        assert!(roster.take_repairs().0.is_empty());
        roster.request_open_repair("wrong", &proof.user_id);
        assert!(roster.take_repairs().1.is_none());
        let account = proof.account_id().unwrap();
        roster.request_open_repair(&account, &proof.user_id);
        assert!(roster.take_repairs().1.is_some());
        roster.request_open_repair(&account, &proof.user_id);
        assert!(roster.take_repairs().1.is_none());
        roster.forget(&device.public());
        roster.update(&proof, relay.ip(), "self");
        roster.update(&proof, relay.ip(), "self");
        assert_eq!(
            roster
                .take_online_peers()
                .into_iter()
                .map(|(peer, _)| peer)
                .collect::<Vec<_>>(),
            vec![device.public()]
        );
        roster.update(&proof, relay.ip(), "self");
        assert!(roster.take_online_peers().is_empty());
    }

    #[test]
    fn relayed_display_yields_only_to_the_current_fresh_direct_proof() {
        let device = DeviceIdentity::generate();
        let account = Account::generate();
        let mut roster = Roster::default();
        let relay = "127.0.0.1:47479".parse().unwrap();
        let lan = "127.0.0.2".parse().unwrap();
        let proof = |name, port| Announce::new_with_account(&device, &account, name, port);
        let direct = proof("Direct", 1234);
        let other = proof("Forwarded", 1234);
        let id = &direct.user_id;
        roster.update(&direct, lan, "self");
        let mut changed = roster.subscribe_changes();
        let epoch = roster.metadata_epoch();
        let mut invalid = other.clone();
        invalid.sig.clear();
        assert_eq!(
            roster.update_relayed(&invalid, relay, "self"),
            UpdateOutcome::Rejected
        );
        assert!(!changed.has_changed().unwrap());
        let undo = roster.stage_relayed(&other, relay, "self").unwrap();
        assert_eq!(undo.display, RelayDisplay::KeptDirectName);
        assert!(changed.has_changed().unwrap(), "the relay route is new");
        assert_eq!(roster.get(id).unwrap().routes.len(), 2);
        assert_eq!(roster.get(id).unwrap().name, direct.name);
        assert_eq!(roster.announcement(&device.public()), Some(&direct));
        assert_eq!(roster.historical_by_id(id), Some(&direct));
        assert_eq!(roster.metadata_epoch(), epoch);
        roster.rollback_relayed(undo, true);
        assert_eq!(roster.get(id).unwrap().routes.len(), 1);

        roster.update_relayed(&direct, relay, "self");
        changed.borrow_and_update();
        roster.update_relayed(&other, relay, "self");
        assert!(!changed.has_changed().unwrap());
        let route = &mut roster.peers.get_mut(id).unwrap().routes[0];
        assert_eq!(route.source, RouteSource::Lan);
        route.last_seen = Instant::now() - PUBLIC_PRESENCE_TTL;
        roster.update_relayed(&other, relay, "self");
        assert!(changed.has_changed().unwrap());
        assert_eq!(roster.announcement(&device.public()), Some(&other));

        // An older direct endpoint for a recycled port must not pin a relay-only name.
        roster.update(&direct, lan, "self");
        let moved = proof("Moved", 4322);
        roster.update_relayed(&moved, relay, "self");
        assert_eq!(roster.announcement(&device.public()), Some(&moved));
        roster.update_relayed(&other, relay, "self");
        let revised = proof("Revised", 1234);
        roster.update_relayed(&revised, relay, "self");
        assert_eq!(roster.announcement(&device.public()), Some(&revised));
    }

    #[test]
    fn relayed_name_change_publishes_observation_without_route_change() {
        let device = DeviceIdentity::generate();
        let account = Account::generate();
        let mut roster = Roster::default();
        let relay = "127.0.0.1:47479".parse().unwrap();
        let proof = Announce::new_with_account(&device, &account, "before", 1);
        roster.update_relayed(&proof, relay, "self");
        let mut observer = roster.subscribe_changes();
        roster.update_relayed(&proof, relay, "self");
        assert!(!observer.has_changed().unwrap());
        let renamed = Announce::new_with_account(&device, &account, "after", 1);
        roster.update_relayed(&renamed, relay, "self");
        assert!(
            observer.has_changed().unwrap(),
            "name-only update must reach name-directory subscriber"
        );
        observer.borrow_and_update();
        roster.update_relayed(&renamed, relay, "self");
        assert!(!observer.has_changed().unwrap());
    }

    #[test]
    fn directory_commit_notifies_presence_after_staging_without_recovery_storms() {
        let device = DeviceIdentity::generate();
        let proof = Announce::new_with_account(&device, &Account::generate(), "member", 1);
        let mut roster = Roster::default();
        let relay = "127.0.0.1:47479".parse().unwrap();
        roster.update_relayed(&proof, relay, "self");
        let mut observer = roster.subscribe_changes();
        let _ = futures_util::FutureExt::now_or_never(roster.changes().notified());
        let now = Instant::now();
        roster.set_directory_expiry(&proof.user_id, relay, now + Duration::from_secs(10), 10);
        assert!(
            observer.has_changed().unwrap(),
            "committed public evidence must notify the UI"
        );
        observer.borrow_and_update();
        roster.set_directory_expiry(&proof.user_id, relay, now + Duration::from_secs(10), 10);
        assert!(
            !observer.has_changed().unwrap(),
            "identical origin is quiet"
        );
        roster.set_directory_expiry(&proof.user_id, relay, now + Duration::from_secs(14), 14);
        assert!(
            observer.has_changed().unwrap(),
            "renewed origin must not wait for the desktop fallback"
        );
        assert!(
            futures_util::FutureExt::now_or_never(roster.changes().notified()).is_none(),
            "presentation renewal must not launch expensive recovery"
        );
    }

    #[test]
    fn directory_history_survives_route_cleanup_until_its_original_presentation_deadline() {
        let device = DeviceIdentity::generate();
        let proof = Announce::new_with_account(&device, &Account::generate(), "member", 1);
        let mut roster = Roster::default();
        let relay = "127.0.0.1:47479".parse().unwrap();
        roster.update_relayed(&proof, relay, "self");
        let now = Instant::now();
        let origin = now - Duration::from_secs(46);
        {
            let peer = roster.peers.get_mut(&proof.user_id).unwrap();
            peer.last_seen = origin;
            peer.routes[0].last_seen = origin;
            peer.routes[0].presence_expires_at = Some(origin + PUBLIC_PRESENCE_TTL);
        }
        roster.evict_stale(Duration::from_secs(30));
        let peer = roster
            .get(&proof.user_id)
            .expect("routing cleanup must retain bounded public history");
        assert!(peer.presence_evidence(now).is_empty());
        assert_eq!(
            peer.reconnect_remaining(origin + Duration::from_secs(119)),
            Duration::from_secs(1)
        );
        assert_eq!(
            peer.reconnect_remaining(origin + Duration::from_secs(120)),
            Duration::ZERO
        );
        {
            let peer = roster.peers.get_mut(&proof.user_id).unwrap();
            peer.last_seen = now - Duration::from_secs(121);
            peer.routes[0].last_seen = peer.last_seen;
            peer.routes[0].presence_expires_at = Some(peer.last_seen + PUBLIC_PRESENCE_TTL);
        }
        roster.evict_stale(Duration::from_secs(30));
        assert!(roster.get(&proof.user_id).is_none());
    }

    #[test]
    fn roster_watch_broadcasts_renewals_without_consuming_recovery_notifications() {
        let mut roster = Roster::default();
        let mut first = roster.subscribe_changes();
        let second = roster.subscribe_changes();
        let proof = Announce::new_with_account(
            &DeviceIdentity::generate(),
            &Account::generate(),
            "member",
            1,
        );
        roster.update(&proof, "127.0.0.1".parse().unwrap(), "self");
        assert!(first.has_changed().unwrap());
        assert!(second.has_changed().unwrap());
        assert!(futures_util::FutureExt::now_or_never(roster.changes().notified()).is_some());
        assert_eq!(roster.take_channel_routes(), vec![proof.public()]);
        first.borrow_and_update();
        roster.update(&proof, "127.0.0.1".parse().unwrap(), "self");
        assert!(roster.take_channel_routes().is_empty());
        assert!(
            first.has_changed().unwrap(),
            "fresh public leases must reach presentation subscribers"
        );
        assert!(
            futures_util::FutureExt::now_or_never(roster.changes().notified()).is_none(),
            "lease renewals do not schedule expensive recovery"
        );
        first.borrow_and_update();
        roster.update(&proof, "127.0.0.2".parse().unwrap(), "self");
        roster.update(&proof, "127.0.0.3".parse().unwrap(), "self");
        assert_eq!(roster.take_channel_routes(), vec![proof.public()]);
        roster.update(&proof, "127.0.0.4".parse().unwrap(), "self");
        first.borrow_and_update();
        roster.forget(&proof.public());
        assert!(roster.take_channel_routes().is_empty());
        assert!(first.has_changed().unwrap());
    }

    use super::*;
    use crate::identity::account::Account;
    use crate::identity::device::DeviceIdentity;

    #[test]
    fn measured_routed_latency_grows_the_online_lease_and_shrinks_it_gradually() {
        let device = DeviceIdentity::generate();
        let proof = Announce::new_with_account(&device, &Account::generate(), "Peer", 1);
        let mut roster = Roster::default();
        let ip = "127.0.0.1".parse().unwrap();
        roster.update_routed_with_latency(&proof, ip, "self", Duration::from_millis(10));
        let route = &roster.get(&proof.user_id).unwrap().routes[0];
        assert_eq!(
            route.presence_expires_at.unwrap() - route.last_seen,
            Duration::from_secs(15)
        );
        roster.update_routed_with_latency(&proof, ip, "self", Duration::from_millis(500));
        let peer = roster.get(&proof.user_id).unwrap();
        let route = &peer.routes[0];
        assert_eq!(route.routed_rtt, Some(Duration::from_millis(500)));
        assert_eq!(
            route.presence_expires_at.unwrap() - route.last_seen,
            Duration::from_secs(60)
        );
        assert!(
            !peer
                .presence_evidence(route.last_seen + Duration::from_secs(45))
                .is_empty()
        );
        roster.update_routed_with_latency(&proof, ip, "self", Duration::from_millis(10));
        let route = &roster.get(&proof.user_id).unwrap().routes[0];
        assert_eq!(
            route.presence_expires_at.unwrap() - route.last_seen,
            Duration::from_secs(55)
        );
        for _ in 0..20 {
            roster.update_routed_with_latency(&proof, ip, "self", Duration::from_millis(10));
        }
        let route = &roster.get(&proof.user_id).unwrap().routes[0];
        assert_eq!(
            route.presence_expires_at.unwrap() - route.last_seen,
            Duration::from_secs(15)
        );
    }

    #[test]
    fn routed_latency_lease_tolerates_loss_without_sliding_beyond_two_minutes() {
        let device = DeviceIdentity::generate();
        let proof = Announce::new_with_account(&device, &Account::generate(), "Peer", 1);
        let mut roster = Roster::default();
        roster.update_routed(&proof, "127.0.0.1".parse().unwrap(), "self");
        let peer = roster.peers.get_mut(&proof.user_id).unwrap();
        let origin = peer.routes[0].last_seen;
        peer.routes[0].presence_expires_at = Some(origin + Duration::from_secs(60));
        assert!(
            !peer
                .presence_evidence(origin + Duration::from_secs(45))
                .is_empty()
        );
        assert_eq!(
            peer.reconnect_remaining(origin + Duration::from_secs(119)),
            Duration::from_secs(1)
        );
        assert!(
            peer.presence_evidence(origin + Duration::from_secs(60))
                .is_empty()
        );
        assert_eq!(
            peer.reconnect_remaining(origin + Duration::from_secs(120)),
            Duration::ZERO
        );
    }

    #[test]
    fn authenticated_tolerance_uses_the_observed_path_not_an_old_lan_address() {
        let device = DeviceIdentity::generate();
        let proof = Announce::new_with_account(&device, &Account::generate(), "Peer", 1);
        let mut roster = Roster::default();
        let lan = "192.168.1.2".parse().unwrap();
        roster.update(&proof, lan, "self");
        roster.update_authenticated(&proof, lan, "self");
        let peer = roster.get(&proof.user_id).unwrap();
        let after_local_expiry = Instant::now() + PUBLIC_PRESENCE_TTL;
        assert_eq!(peer.reconnect_remaining(after_local_expiry), Duration::ZERO);
        roster.update_authenticated(&proof, "100.64.0.2".parse().unwrap(), "self");
        let peer = roster.get(&proof.user_id).unwrap();
        assert!(
            peer.reconnect_remaining(Instant::now() + Duration::from_secs(119)) > Duration::ZERO,
            "old LAN discovery must not shorten a different authenticated path"
        );
    }

    #[test]
    fn reconnect_window_is_bounded_by_public_deadline_not_route_refresh() {
        let device = DeviceIdentity::generate();
        let proof = Announce::new_with_account(&device, &Account::generate(), "Peer", 1);
        let mut roster = Roster::default();
        roster.update_authenticated(&proof, "127.0.0.1".parse().unwrap(), "self");
        let peer = roster.get(&proof.user_id).unwrap();
        let origin = peer.routes[0].presence_expires_at.unwrap() - PUBLIC_PRESENCE_TTL;
        assert_eq!(peer.reconnect_remaining(origin), Duration::from_secs(120));
        assert!(
            peer.presence_evidence(origin + Duration::from_secs(15))
                .is_empty()
        );
        assert_eq!(
            peer.reconnect_remaining(origin + Duration::from_secs(15)),
            Duration::from_secs(105)
        );
        assert_eq!(
            peer.reconnect_remaining(origin + Duration::from_secs(120)),
            Duration::ZERO
        );
        assert_eq!(
            peer.reconnect_remaining(origin + Duration::from_secs(119)),
            Duration::from_secs(1)
        );
        let mut copy = peer.clone();
        copy.routes[0].last_seen = origin + Duration::from_secs(119);
        copy.routes[0].last_authenticated = Some(copy.routes[0].last_seen);
        assert_eq!(
            copy.reconnect_remaining(origin + Duration::from_secs(120)),
            Duration::ZERO
        );
        assert_eq!(
            copy.public_observation_age(origin + Duration::from_secs(119)),
            Some(Duration::from_secs(119)),
            "private route refresh does not rewrite public history"
        );
        copy.routes[0].source = RouteSource::PostOffice;
        assert_eq!(
            copy.reconnect_remaining(origin + Duration::from_secs(119)),
            Duration::from_secs(1)
        );
        assert_eq!(
            copy.reconnect_remaining(origin + Duration::from_secs(120)),
            Duration::ZERO
        );
        copy.routes[0].presence_expires_at = None;
        assert_eq!(copy.reconnect_remaining(origin), Duration::ZERO);
        copy.routes[0].source = RouteSource::Gateway;
        assert_eq!(copy.reconnect_remaining(origin), Duration::ZERO);
        roster.forget(&proof.public());
        assert!(
            roster.get(&proof.user_id).is_none(),
            "explicit withdrawal has no reconnect grace"
        );
    }

    #[test]
    fn logout_expires_authenticated_presence_without_discarding_routes() {
        let device = DeviceIdentity::generate();
        let proof = Announce::new_with_account(&device, &Account::generate(), "Peer", 1);
        let mut roster = Roster::default();
        roster.update_authenticated(&proof, "127.0.0.1".parse().unwrap(), "self");
        let observed = Instant::now();
        let peer = roster.get(&proof.user_id).unwrap();
        assert!(!peer.presence_evidence(observed).is_empty());
        assert!(
            peer.presence_evidence(observed + Duration::from_secs(20))
                .is_empty(),
            "a logged-out desktop must not remain online for the route's five-minute lease"
        );
        assert!(peer.has_direct_route());
    }

    #[test]
    fn authenticated_route_success_cannot_manufacture_or_extend_public_presence() {
        let device = DeviceIdentity::generate();
        let proof = Announce::new_with_account(&device, &Account::generate(), "Peer", 1);
        let mut roster = Roster::default();
        roster.update_authenticated(&proof, "127.0.0.1".parse().unwrap(), "self");
        let past = Instant::now() - Duration::from_secs(16);
        for route in &mut roster.peers.get_mut(&proof.user_id).unwrap().routes {
            route.last_seen = past;
            route.presence_expires_at = Some(past + PUBLIC_PRESENCE_TTL);
        }
        roster.mark_authenticated(&device.public(), "127.0.0.1:1".parse().unwrap());
        roster.mark_authenticated(&device.public(), "127.0.0.2:1".parse().unwrap());
        let peer = roster.get(&proof.user_id).unwrap();
        assert!(peer.has_direct_route());
        assert!(peer.presence_evidence(Instant::now()).is_empty());
    }

    #[test]
    fn fresh_presence_routes_keep_introducing_endpoints_until_each_deadline() {
        let device = DeviceIdentity::generate();
        let proof = Announce::new_with_account(&device, &Account::generate(), "Peer", 1);
        let mut roster = Roster::default();
        roster.update(&proof, "192.168.1.2".parse().unwrap(), "self");
        let mut peer = roster.get(&proof.user_id).unwrap().clone();
        let now = peer.routes[0].last_seen;
        for (endpoint, lifetime) in [("127.0.0.2:47479", 5), ("127.0.0.3:47479", 10)] {
            let mut route = peer.routes[0].clone();
            route.source = RouteSource::PostOffice;
            route.addr = endpoint.parse().unwrap();
            route.presence_expires_at = Some(now + Duration::from_secs(lifetime));
            peer.routes.push(route);
        }
        let project = |at| {
            peer.presence_routes(at)
                .map(|(route, _, _)| (route.source, route.addr.to_string()))
                .collect::<Vec<_>>()
        };
        assert_eq!(project(now).len(), 3);
        assert_eq!(
            project(now + Duration::from_secs(5)),
            vec![
                (RouteSource::Lan, "192.168.1.2:1".into()),
                (RouteSource::PostOffice, "127.0.0.3:47479".into()),
            ]
        );
        assert_eq!(project(now + Duration::from_secs(15)), vec![]);
    }

    #[test]
    fn person_presence_observations_expire_at_each_sources_own_deadline() {
        let device = DeviceIdentity::generate();
        let proof = Announce::new_with_account(&device, &Account::generate(), "Peer", 1);
        let mut roster = Roster::default();
        roster.update(&proof, "127.0.0.1".parse().unwrap(), "self");
        let template = roster.get(&proof.user_id).unwrap().clone();
        let observed = Instant::now();
        for (source, lifetime) in [
            (RouteSource::Lan, 15),
            (RouteSource::Discovery, 15),
            (RouteSource::RoutedQuery, 15),
            (RouteSource::Authenticated, 15),
            (RouteSource::PostOffice, 7),
        ] {
            let mut peer = template.clone();
            peer.routes[0].source = source;
            peer.routes[0].last_seen = observed;
            peer.routes[0].presence_expires_at = Some(observed + Duration::from_secs(lifetime));
            let deadline = observed + Duration::from_secs(lifetime);
            assert!(
                !peer
                    .presence_evidence(deadline - Duration::from_millis(1))
                    .is_empty(),
                "{source:?} must remain eligible before its deadline"
            );
            assert!(
                peer.presence_evidence(deadline).is_empty(),
                "{source:?} must expire exactly at its own deadline"
            );
            assert!(
                peer.presence_evidence(deadline + Duration::from_secs(1))
                    .is_empty()
            );
        }
    }

    #[test]
    fn old_relay_forty_five_second_origin_gets_one_short_public_lease() {
        let device = DeviceIdentity::generate();
        let proof = Announce::new_with_account(&device, &Account::generate(), "Peer", 1);
        let relay = "127.0.0.2:2".parse().unwrap();
        let mut roster = Roster::default();
        roster.update_relayed(&proof, relay, "self");
        let now = Instant::now();
        let origin = now + Duration::from_secs(45);
        roster.set_directory_expiry(&proof.user_id, relay, origin, 45);
        let peer = roster.get(&proof.user_id).unwrap();
        assert!(!peer.presence_evidence(now).is_empty());
        assert!(
            peer.presence_evidence(now + Duration::from_secs(20))
                .is_empty()
        );
        let expired = now - Duration::from_secs(1);
        roster.peers.get_mut(&proof.user_id).unwrap().routes[0].presence_expires_at = Some(expired);
        roster.update_relayed(&proof, relay, "self");
        roster.set_directory_expiry(
            &proof.user_id,
            relay,
            origin + Duration::from_millis(900),
            45,
        );
        assert!(
            roster
                .get(&proof.user_id)
                .unwrap()
                .presence_evidence(Instant::now())
                .is_empty()
        );
        roster.set_directory_expiry(&proof.user_id, relay, origin + Duration::from_secs(5), 50);
        assert!(
            !roster
                .get(&proof.user_id)
                .unwrap()
                .presence_evidence(Instant::now())
                .is_empty()
        );
    }

    #[test]
    fn legacy_directory_refresh_cannot_renew_an_existing_origin_deadline() {
        let device = DeviceIdentity::generate();
        let proof = Announce::new_with_account(&device, &Account::generate(), "Peer", 1);
        let relay = "127.0.0.2:2".parse().unwrap();
        let mut roster = Roster::default();
        roster.update_relayed(&proof, relay, "self");
        let deadline = Instant::now() + Duration::from_secs(3);
        roster.set_directory_expiry(&proof.user_id, relay, deadline, 3);
        for _ in 0..3 {
            roster.update_relayed(&proof, relay, "self");
        }
        let peer = roster.get(&proof.user_id).unwrap();
        assert_eq!(peer.routes[0].presence_expires_at, Some(deadline));
        assert!(peer.presence_evidence(deadline).is_empty());
        roster.update_routed(&proof, "100.100.0.1".parse().unwrap(), "self");
        roster.forget_relayed(&proof.user_id);
        let peer = roster.get(&proof.user_id).unwrap();
        assert_eq!(peer.presence_evidence(Instant::now()).len(), 1);
        assert_eq!(
            peer.presence_evidence(Instant::now())[0].0,
            RouteSource::RoutedQuery
        );
    }

    #[test]
    fn directory_expiry_and_authentication_never_renew_discovery() {
        let device = DeviceIdentity::generate();
        let proof = Announce::new_with_account(&device, &Account::generate(), "Peer", 1);
        let relay = "127.0.0.2:2".parse().unwrap();
        let ip = "127.0.0.1".parse().unwrap();
        let mut roster = Roster::default();
        roster.update_relayed(&proof, relay, "self");
        let now = Instant::now();
        roster.set_directory_expiry(&proof.user_id, relay, now + Duration::from_secs(3), 3);
        let peer = roster.get(&proof.user_id).unwrap();
        assert_eq!(peer.presence_evidence(now).len(), 1);
        assert!(!peer.has_direct_route());
        assert!(
            peer.presence_evidence(now + Duration::from_secs(3))
                .is_empty()
        );
        roster.update(&proof, ip, "self");
        assert_eq!(
            roster
                .get(&proof.user_id)
                .unwrap()
                .presence_evidence(now + Duration::from_secs(4))
                .len(),
            1
        );
        let seen = roster
            .get(&proof.user_id)
            .unwrap()
            .routes
            .iter()
            .find(|r| r.source == RouteSource::Lan)
            .unwrap()
            .last_seen;
        roster.update_authenticated(&proof, ip, "self");
        roster.mark_authenticated(&device.public(), "127.0.0.1:1".parse().unwrap());
        let peer = roster.get(&proof.user_id).unwrap();
        assert_eq!(
            peer.routes
                .iter()
                .find(|r| r.source == RouteSource::Lan)
                .unwrap()
                .last_seen,
            seen
        );
        assert!(
            peer.presence_evidence(now + Duration::from_secs(14))
                .iter()
                .any(|e| e.0 == RouteSource::Authenticated)
        );
        assert!(
            !peer
                .presence_evidence(now + Duration::from_secs(121))
                .iter()
                .any(|e| e.0 == RouteSource::Lan)
        );
    }

    #[test]
    fn presence_sources_expire_independently_and_routes_do_not_imply_presence() {
        let device = DeviceIdentity::generate();
        let proof = Announce::new_with_account(&device, &Account::generate(), "Peer", 1);
        let mut roster = Roster::default();
        roster.update(&proof, "127.0.0.1".parse().unwrap(), "self");
        roster.update_routed(&proof, "100.100.0.1".parse().unwrap(), "self");
        let mut peer = roster.get(&device.user_id()).unwrap().clone();
        let now = Instant::now();
        assert_eq!(peer.presence_evidence(now).len(), 2);
        for route in &mut peer.routes {
            route.last_seen = now
                - Duration::from_secs(if route.source == RouteSource::Lan {
                    16
                } else {
                    10
                });
        }
        assert_eq!(peer.presence_evidence(now).len(), 1);
        assert_eq!(peer.presence_evidence(now)[0].0, RouteSource::RoutedQuery);
        assert!(
            peer.presence_evidence(now + Duration::from_secs(6))
                .is_empty()
        );
        peer.routes.clear();
        assert!(peer.presence_evidence(now).is_empty());
        roster.update_relayed(&proof, "127.0.0.2:2".parse().unwrap(), "self");
        let peer = roster.get(&device.user_id()).unwrap();
        assert!(
            !peer
                .presence_evidence(now)
                .iter()
                .any(|e| e.0 == RouteSource::PostOffice),
            "legacy directory proofs have no origin freshness"
        );
    }

    #[test]
    fn direct_route_capability_distinguishes_transport_from_relay_hints() {
        let id = DeviceIdentity::generate();
        let announce = Announce::new(&id, "Peer", 47475);
        let mut roster = Roster::default();
        roster.update_routed(&announce, "100.101.1.20".parse().unwrap(), "self");
        let mut peer = roster.get(&id.user_id()).unwrap().clone();
        for (source, direct) in [
            (RouteSource::Lan, true),
            (RouteSource::Discovery, true),
            (RouteSource::RoutedQuery, true),
            (RouteSource::Authenticated, true),
            (RouteSource::Gateway, false),
            (RouteSource::PostOffice, false),
        ] {
            peer.routes[0].source = source;
            assert_eq!(peer.has_direct_route(), direct, "{source:?}");
            assert_eq!(peer.selected_route_is_direct(), direct, "{source:?}");
        }
        let mut direct = peer.routes[0].clone();
        direct.source = RouteSource::RoutedQuery;
        direct.addr.set_port(47476);
        peer.routes.push(direct);
        assert!(!peer.selected_route_is_direct());
        assert!(
            peer.has_direct_route(),
            "an indirect preferred route must not hide an alternative direct route"
        );
        peer.routes.clear();
        assert!(
            !peer.has_direct_route(),
            "an address alone is not direct-route evidence"
        );
    }

    #[test]
    fn authorized_linked_binding_retires_old_beacons_and_historical_conflicts() {
        let device = DeviceIdentity::generate();
        let old = Account::generate();
        let adopted = Account::generate();
        let before = Announce::new_with_account(&device, &old, "Before", 1234);
        let after = Announce::new_with_account(&device, &adopted, "After", 1235);
        let mut roster = Roster::default();
        let ip = "127.0.0.1".parse().unwrap();
        assert!(roster.update(&before, ip, "self").accepted());
        roster.authorize_linked_account(&device.public(), after.account_cert.as_ref().unwrap());
        assert!(roster.get(&device.user_id()).is_none());
        assert!(!roster.update(&before, ip, "self").accepted());
        assert!(roster.update(&after, ip, "self").accepted());
        assert_eq!(
            roster.historical_announcement(&device.public()),
            Some(&after)
        );
        assert!(
            !roster
                .update_relayed(&before, "127.0.0.1:7890".parse().unwrap(), "self")
                .accepted()
        );
        assert_eq!(
            roster.get(&device.user_id()).unwrap().account_id,
            Some(adopted.account_id())
        );
    }

    #[test]
    fn same_identity_keeps_lan_and_routed_addresses() {
        let id = DeviceIdentity::generate();
        let announce = Announce::new(&id, "Bob", 47475);
        let lan: IpAddr = "192.168.1.20".parse().unwrap();
        let routed: IpAddr = "100.101.102.20".parse().unwrap();
        let mut roster = Roster::default();
        roster.update(&announce, lan, "self");
        roster.update_routed(&announce, routed, "self");
        let peer = roster.get(&id.user_id()).unwrap();
        assert_eq!(peer.routes.len(), 2);
        assert!(peer.routes.iter().any(|route| route.addr.ip() == lan));
        assert!(peer.routes.iter().any(|route| route.addr.ip() == routed));
        assert_eq!(peer.addr.ip(), routed);
    }

    #[test]
    fn direct_discovery_rejects_signed_unusable_endpoints() {
        let id = DeviceIdentity::generate();
        let source: IpAddr = "192.168.1.20".parse().unwrap();
        let zero_port = Announce::new(&id, "Bob", 0);
        let oversized_name = Announce::new(&id, "x".repeat(1025), 47475);
        assert!(zero_port.verify());
        assert!(oversized_name.verify());
        let mut roster = Roster::default();
        for proof in [&zero_port, &oversized_name] {
            assert_eq!(
                roster.update(proof, source, "self"),
                UpdateOutcome::Rejected
            );
            assert_eq!(
                roster.update_routed(proof, source, "self"),
                UpdateOutcome::Rejected
            );
        }
        assert!(roster.get(&id.user_id()).is_none());
    }

    #[test]
    fn relay_introduction_keeps_direct_address_and_never_claims_relay_as_peer() {
        let device = DeviceIdentity::generate();
        let proof = Announce::new_with_account(&device, &Account::generate(), "Bob", 47475);
        let direct: IpAddr = "192.168.1.20".parse().unwrap();
        let relay: SocketAddr = "100.101.102.30:47800".parse().unwrap();
        let mut roster = Roster::default();
        assert_eq!(
            roster.update_relayed(&proof, relay, "self"),
            UpdateOutcome::New
        );
        assert_eq!(roster.get(&proof.user_id).unwrap().addr, relay);
        roster.update(&proof, direct, "self");
        roster.update_relayed(&proof, relay, "self");
        let peer = roster.get(&proof.user_id).unwrap();
        assert_eq!(peer.addr.ip(), direct);
        assert!(
            peer.routes
                .iter()
                .any(|r| r.source == RouteSource::PostOffice && r.addr == relay)
        );
        roster.forget_relayed(&proof.user_id);
        assert_eq!(roster.get(&proof.user_id).unwrap().addr.ip(), direct);
    }

    #[test]
    fn relay_introduction_rejects_post_office_identity() {
        let device = DeviceIdentity::generate();
        let proof =
            Announce::new_post_office_with_account(&device, &Account::generate(), "Relay", 47475);
        let relay: SocketAddr = "100.101.102.30:47800".parse().unwrap();
        let mut roster = Roster::default();
        assert_eq!(
            roster.update_relayed(&proof, relay, "self"),
            UpdateOutcome::Rejected
        );
        assert!(roster.get(&proof.user_id).is_none());
        assert!(roster.historical_announcement(&device.public()).is_none());
    }

    #[test]
    fn authenticated_connection_marks_the_existing_route_without_changing_its_origin() {
        let id = DeviceIdentity::generate();
        let announce = Announce::new(&id, "Bob", 47475);
        let ip: IpAddr = "100.101.1.20".parse().unwrap();
        let addr = SocketAddr::new(ip, 47475);
        let mut roster = Roster::default();
        roster.update_routed(&announce, ip, "self");
        roster.mark_authenticated(&id.public(), addr);
        let route = &roster.get(&id.user_id()).unwrap().routes[0];
        assert_eq!(route.source, RouteSource::RoutedQuery);
        assert!(route.last_authenticated.is_some());
    }

    #[test]
    fn gateway_route_requires_a_certified_post_office_proof() {
        let id = DeviceIdentity::generate();
        let account = Account::generate();
        let ordinary = Announce::new_with_account(&id, &account, "ordinary", 47475);
        let uncertified = Announce::new_post_office(&id, "relay", 47475);
        let relay = Announce::new_post_office_with_account(&id, &account, "relay", 47475);
        let ip: IpAddr = "100.101.102.30".parse().unwrap();
        let mut roster = Roster::default();
        assert_eq!(
            roster.update_gateway(&ordinary, ip, 47475, "self"),
            UpdateOutcome::Rejected
        );
        assert_eq!(
            roster.update_gateway(&uncertified, ip, 47475, "self"),
            UpdateOutcome::Rejected
        );
        assert_eq!(
            roster.update_gateway(&relay, ip, 50000, "self"),
            UpdateOutcome::New
        );
        let peer = roster.get(&id.user_id()).unwrap();
        assert!(peer.post_office);
        assert_eq!(peer.routes[0].source, RouteSource::Gateway);
        assert_eq!(peer.addr, SocketAddr::new(ip, 50000));
    }

    #[test]
    fn direct_lan_relay_survives_gateway_directory_refresh() {
        let id = DeviceIdentity::generate();
        let account = Account::generate();
        let relay = Announce::new_post_office_with_account(&id, &account, "relay", 47475);
        let lan: IpAddr = "192.168.3.72".parse().unwrap();
        let gateway: IpAddr = "192.168.3.16".parse().unwrap();
        let direct = SocketAddr::new(lan, 47475);
        let mut roster = Roster::default();
        roster.update_gateway(&relay, gateway, 47476, "self");
        assert!(!roster.get(&id.user_id()).unwrap().has_lan_route());
        roster.update(&relay, lan, "self");
        assert!(roster.get(&id.user_id()).unwrap().has_lan_route());
        roster.update_gateway(&relay, gateway, 47476, "self");
        let peer = roster.get(&id.user_id()).unwrap();
        assert_eq!(peer.addr, direct);
        assert_eq!(peer.routes.len(), 2);
        assert!(
            peer.routes
                .iter()
                .any(|route| route.source == RouteSource::Gateway)
        );
        roster.evict_stale(Duration::from_secs(30));
        assert_eq!(roster.get(&id.user_id()).unwrap().addr, direct);
    }

    #[test]
    fn authenticated_new_address_is_a_separate_bounded_route() {
        let id = DeviceIdentity::generate();
        let proof = Announce::new(&id, "Bob", 47475);
        let mut roster = Roster::default();
        roster.update(&proof, "192.168.1.20".parse().unwrap(), "self");
        let new_addr: SocketAddr = "100.101.1.20:47475".parse().unwrap();
        roster.mark_authenticated(&id.public(), new_addr);
        let peer = roster.get(&id.user_id()).unwrap();
        assert_eq!(peer.addr, new_addr);
        assert_eq!(peer.routes.len(), 2);
        let route = peer
            .routes
            .iter()
            .find(|route| route.addr == new_addr)
            .unwrap();
        assert_eq!(route.source, RouteSource::Authenticated);
        assert!(route.last_authenticated.is_some());
        roster.forget_relayed(&id.user_id());
        assert_eq!(roster.get(&id.user_id()).unwrap().routes.len(), 2);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::identity::device::DeviceIdentity;
    use std::net::Ipv4Addr;

    fn ip() -> IpAddr {
        IpAddr::V4(Ipv4Addr::new(192, 168, 1, 50))
    }

    #[tokio::test]
    async fn new_or_relocated_peer_wakes_recovery() {
        let alice = DeviceIdentity::generate();
        let mut roster = Roster::default();
        let changed = roster.changes();
        roster.update(&Announce::new(&alice, "Alice", 4000), ip(), "self");
        tokio::time::timeout(Duration::from_secs(1), changed.notified())
            .await
            .expect("new peer wakes recovery");

        roster.update(&Announce::new(&alice, "Alice", 4001), ip(), "self");
        tokio::time::timeout(Duration::from_secs(1), changed.notified())
            .await
            .expect("changed route wakes recovery");
    }

    #[test]
    fn historical_cursor_skips_conflicted_first_peer_and_wraps() {
        let mut identities = [DeviceIdentity::generate(), DeviceIdentity::generate()];
        identities.sort_by_key(|d| d.public().user_id());
        let account = crate::identity::account::Account::generate();
        let mut roster = Roster::default();
        for device in &identities {
            roster.update(
                &Announce::new_with_account(device, &account, "peer", 9),
                ip(),
                "self",
            );
        }
        roster.update(
            &Announce::new_with_account(
                &identities[0],
                &crate::identity::account::Account::generate(),
                "conflict",
                9,
            ),
            ip(),
            "self",
        );
        let valid = identities[1].public();
        assert_eq!(roster.next_historical_after(None).unwrap().public(), valid);
        assert_eq!(
            roster
                .next_historical_after(Some(&valid.user_id()))
                .unwrap()
                .public(),
            valid
        );
    }

    #[test]
    fn historical_identity_survives_expiry_but_conflicting_account_fails_closed() {
        use crate::identity::account::Account;
        let device = DeviceIdentity::generate();
        let mut roster = Roster::default();
        // An accountless legacy announcement has no binding to conflict with.
        roster.update(&Announce::new(&device, "Alice", 1), ip(), "self");
        let account = Account::generate();
        let first = Announce::new_with_account(&device, &account, "Alice", 1);
        roster.update(&first, ip(), "self");
        roster.evict_stale(Duration::ZERO);
        assert!(roster.peers().is_empty());
        assert_eq!(roster.historical_announcements(), vec![first]);
        let changed = Announce::new_with_account(&device, &Account::generate(), "Alice", 1);
        roster.update(&changed, ip(), "self");
        assert!(roster.historical_announcements().is_empty());
        assert_eq!(roster.announcements(), vec![changed]);
    }

    #[test]
    fn records_a_valid_announce_with_source_ip_and_port() {
        let alice = DeviceIdentity::generate();
        let announce = Announce::new(&alice, "Alice", 4000);
        let mut roster = Roster::default();

        assert_eq!(
            roster.update(&announce, ip(), "some-other-self"),
            UpdateOutcome::New
        );
        let rec = roster
            .get(&alice.public().user_id())
            .expect("alice recorded");
        assert_eq!(rec.addr, SocketAddr::new(ip(), 4000));
        assert_eq!(rec.name, "Alice");
        assert_eq!(rec.public, alice.public());
    }

    #[test]
    fn self_announce_is_filtered_out() {
        let me = DeviceIdentity::generate();
        let announce = Announce::new(&me, "Me", 4000);
        let mut roster = Roster::default();
        assert_eq!(
            roster.update(&announce, ip(), &me.public().user_id()),
            UpdateOutcome::Rejected
        );
        assert!(roster.get(&me.public().user_id()).is_none());
    }

    #[test]
    fn forged_announce_is_rejected() {
        let alice = DeviceIdentity::generate();
        let mut announce = Announce::new(&alice, "Alice", 4000);
        announce.sig[0] ^= 0xFF;
        let mut roster = Roster::default();
        assert_eq!(
            roster.update(&announce, ip(), "self"),
            UpdateOutcome::Rejected
        );
        assert!(roster.get(&alice.public().user_id()).is_none());
    }

    #[test]
    fn peers_lists_all_records() {
        let alice = DeviceIdentity::generate();
        let bob = DeviceIdentity::generate();
        let mut roster = Roster::default();
        roster.update(&Announce::new(&alice, "Alice", 4000), ip(), "self");
        roster.update(&Announce::new(&bob, "Bob", 4001), ip(), "self");
        assert_eq!(roster.peers().len(), 2);
    }

    #[test]
    fn evict_stale_drops_old_records() {
        let alice = DeviceIdentity::generate();
        let mut roster = Roster::default();
        roster.update(&Announce::new(&alice, "Alice", 4000), ip(), "self");

        roster.evict_stale(Duration::from_secs(3600));
        assert!(roster.get(&alice.public().user_id()).is_some());
        roster.evict_stale(Duration::ZERO);
        assert!(roster.get(&alice.public().user_id()).is_none());
    }

    #[test]
    fn phone_directory_ignores_heartbeats_but_observes_rename_expiry_and_return() {
        let alice = DeviceIdentity::generate();
        let mut roster = Roster::default();
        let stamp = |roster: &Roster| roster.phone_directory_stamp(Instant::now());
        let empty = stamp(&roster);
        let announce = Announce::new(&alice, "Alice", 4000);
        roster.update(&announce, ip(), "self");
        let first = stamp(&roster);
        assert_ne!(first, empty);
        roster.update(&announce, ip(), "self");
        assert_eq!(first, stamp(&roster));
        let renamed = Announce::new(&alice, "A", 4000);
        roster.update(&renamed, ip(), "self");
        let current = stamp(&roster);
        assert_ne!(first, current);
        let deadline = roster
            .peer_records()
            .next()
            .unwrap()
            .presence_deadline(Instant::now())
            .unwrap();
        assert_ne!(current, roster.phone_directory_stamp(deadline));
        roster.update(&renamed, ip(), "self");
        assert_eq!(current, stamp(&roster));
        roster.update(&Announce::new(&alice, "A", 4001), ip(), "self");
        assert_ne!(current, stamp(&roster));
    }

    #[test]
    fn re_announce_refreshes_addr_for_same_peer() {
        // A peer that re-announces on a new port overwrites its prior record
        // (the addr-binding argument relies on this).
        let alice = DeviceIdentity::generate();
        let mut roster = Roster::default();
        roster.update(&Announce::new(&alice, "Alice", 4000), ip(), "self");
        roster.update(&Announce::new(&alice, "Alice", 5000), ip(), "self");

        let rec = roster
            .get(&alice.public().user_id())
            .expect("alice present");
        assert_eq!(rec.addr.port(), 5000); // refreshed to the new port
        assert_eq!(roster.peers().len(), 1); // still one peer, not two
    }

    #[test]
    fn update_reports_new_then_refreshed_for_same_peer() {
        let alice = DeviceIdentity::generate();
        let mut roster = Roster::default();
        // First sight → New; re-announce of the same peer → Refreshed.
        assert_eq!(
            roster.update(&Announce::new(&alice, "Alice", 4000), ip(), "self"),
            UpdateOutcome::New
        );
        assert_eq!(
            roster.update(&Announce::new(&alice, "Alice", 4001), ip(), "self"),
            UpdateOutcome::Refreshed
        );
    }

    #[test]
    fn get_unknown_user_returns_none() {
        let roster = Roster::default();
        assert!(roster.get("nonexistent-user-id").is_none());
    }

    #[test]
    fn post_offices_lists_only_flagged_peers() {
        let alice = DeviceIdentity::generate();
        let relay = DeviceIdentity::generate();
        let mut roster = Roster::default();
        roster.update(&Announce::new(&alice, "Alice", 4000), ip(), "self");
        roster.update(
            &Announce::new_post_office(&relay, "Relay", 4001),
            ip(),
            "self",
        );

        // Both peers are present; only the relay is a post office.
        assert_eq!(roster.peers().len(), 2);
        let pos = roster.post_offices();
        assert_eq!(pos.len(), 1);
        assert_eq!(pos[0].public, relay.public());
        assert!(pos[0].post_office);
        // The normal peer's record carries the flag too (false).
        assert!(!roster.get(&alice.public().user_id()).unwrap().post_office);
    }

    #[test]
    fn groups_two_devices_under_one_account() {
        use crate::identity::account::Account;
        let account = Account::generate();
        let dev_a = DeviceIdentity::generate();
        let dev_b = DeviceIdentity::generate();
        let mut roster = Roster::default();
        roster.update(
            &Announce::new_with_account(&dev_a, &account, "A", 4000),
            ip(),
            "self",
        );
        roster.update(
            &Announce::new_with_account(&dev_b, &account, "B", 4001),
            ip(),
            "self",
        );

        let devices = roster.devices_of_account(&account.account_id());
        assert_eq!(devices.len(), 2);
        assert!(devices.contains(&dev_a.public()));
        assert!(devices.contains(&dev_b.public()));
    }

    #[test]
    fn does_not_group_devices_of_a_different_account() {
        use crate::identity::account::Account;
        let mine = Account::generate();
        let theirs = Account::generate();
        let my_dev = DeviceIdentity::generate();
        let their_dev = DeviceIdentity::generate();
        let mut roster = Roster::default();
        roster.update(
            &Announce::new_with_account(&my_dev, &mine, "Mine", 4000),
            ip(),
            "self",
        );
        roster.update(
            &Announce::new_with_account(&their_dev, &theirs, "Theirs", 4001),
            ip(),
            "self",
        );

        assert_eq!(roster.devices_of_account(&mine.account_id()).len(), 1);
        assert_eq!(roster.devices_of_account(&theirs.account_id()).len(), 1);
        assert!(roster.devices_of_account("unknown-account").is_empty());
    }

    #[test]
    fn roster_is_bounded_under_a_flood_of_distinct_peers() {
        // Announce far more distinct (validly-signed) peers than the cap; the roster
        // must never exceed MAX_PEERS, evicting the least-recently-seen to make room.
        let mut roster = Roster::default();
        for i in 0..(MAX_PEERS + 50) {
            let dev = DeviceIdentity::generate();
            let outcome =
                roster.update(&Announce::new(&dev, format!("peer{i}"), 4000), ip(), "self");
            assert_eq!(outcome, UpdateOutcome::New);
            assert!(
                roster.peers().len() <= MAX_PEERS,
                "roster grew past the cap at insert {i}"
            );
        }
        assert_eq!(roster.peers().len(), MAX_PEERS);
    }

    #[test]
    fn refreshing_a_known_peer_is_not_blocked_by_the_cap() {
        // Fill to the cap, then re-announce an EXISTING peer: it must refresh in place
        // (no new entry, no eviction churn).
        let mut roster = Roster::default();
        let first = DeviceIdentity::generate();
        roster.update(&Announce::new(&first, "first", 4000), ip(), "self");
        for i in 1..MAX_PEERS {
            let dev = DeviceIdentity::generate();
            roster.update(&Announce::new(&dev, format!("p{i}"), 4000), ip(), "self");
        }
        assert_eq!(roster.peers().len(), MAX_PEERS);
        // The first peer is still present and re-announcing it refreshes (not New).
        let outcome = roster.update(&Announce::new(&first, "first", 4001), ip(), "self");
        assert_eq!(outcome, UpdateOutcome::Refreshed);
        assert_eq!(roster.peers().len(), MAX_PEERS);
        assert_eq!(
            roster.get(&first.public().user_id()).unwrap().addr.port(),
            4001
        );
    }

    #[test]
    fn peer_without_account_is_not_grouped() {
        let dev = DeviceIdentity::generate();
        let mut roster = Roster::default();
        roster.update(&Announce::new(&dev, "Solo", 4000), ip(), "self");
        let rec = roster.get(&dev.public().user_id()).expect("recorded");
        assert_eq!(rec.account_id, None);
    }
}
