//! Discover opt-in peers through an already discovered post office. All claims
//! remain self-signed, and the relay endpoint is kept separate from direct routes.

use super::*;
use crate::discovery::Announce;
use crate::discovery::roster::{PeerRecord, RelayDisplay, RelayedRollback, RouteSource};
use crate::node::bridge_directory;
use futures_util::{StreamExt, stream};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, atomic::Ordering};
use std::time::{Duration, Instant};

mod diagnostics;
use diagnostics::DirectoryObservation;
pub use diagnostics::RelayDiagnostics;

struct BridgeResponse {
    endpoint: std::net::SocketAddr,
    proofs: Vec<Announce>,
    gateway: Option<bridge_directory::GatewayRoute>,
    expiries: HashMap<String, bridge_directory::PresenceDeadline>,
    calls_pending: bool,
}

const DIRECTORY_REFRESH_INTERVAL: Duration = Duration::from_secs(5);
#[cfg(test)]
const BRIDGE_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_CONCURRENT_DIRECTORY_QUERIES: usize = 8;
const DIRECTORY_MEMBERSHIP_TTL: Duration = crate::discovery::roster::PUBLIC_PRESENCE_TTL;

#[derive(Default)]
pub(in crate::node) struct BridgeRefreshState {
    generation: Option<(u64, u64, bool)>,
    relays: HashMap<([u8; 32], [u8; 32]), RelayQueryState>,
    active: Arc<Mutex<HashSet<DirectoryQueryKey>>>,
}

impl BridgeRefreshState {
    fn invalidate(&mut self) {
        self.generation = None;
        self.relays.clear();
    }
}

type DirectoryQueryKey = ([u8; 32], [u8; 32], std::net::SocketAddr);

/// Owns one exact relay query across overlapping refresh waves, including cancellation.
struct ActiveDirectoryQuery {
    active: Arc<Mutex<HashSet<DirectoryQueryKey>>>,
    key: DirectoryQueryKey,
}

impl ActiveDirectoryQuery {
    fn acquire(
        active: Arc<Mutex<HashSet<DirectoryQueryKey>>>,
        key: DirectoryQueryKey,
    ) -> Option<Self> {
        {
            let mut entries = active.lock().expect("directory activity lock not poisoned");
            if entries.len() >= MAX_CONCURRENT_DIRECTORY_QUERIES || !entries.insert(key) {
                return None;
            }
        }
        Some(Self { active, key })
    }
}

impl Drop for ActiveDirectoryQuery {
    fn drop(&mut self) {
        self.active
            .lock()
            .expect("directory activity lock not poisoned")
            .remove(&self.key);
    }
}

struct RelayQueryState {
    endpoint: std::net::SocketAddr,
    failures: u32,
    retry_at: Instant,
    version: usize,
    upgrade_at: Instant,
    observation: DirectoryObservation,
}

impl RelayQueryState {
    fn after_failure(
        endpoint: std::net::SocketAddr,
        previous: Option<&Self>,
        now: Instant,
        failure: QueryFailure,
    ) -> Self {
        let failures = previous.map_or(1, |old| old.failures.saturating_add(1));
        let ceiling_ms = (1u64 << failures.min(6)).min(60) * 1000;
        let jitter = uuid::Uuid::new_v4().as_u128() as u64 % (ceiling_ms / 5 + 1);
        let retry_at = now + Duration::from_millis(ceiling_ms * 4 / 5 + jitter);
        let known = previous.filter(|old| old.upgrade_at > now);
        Self {
            endpoint,
            failures,
            retry_at,
            version: known.map_or(0, |old| old.version),
            upgrade_at: known.map_or(now, |old| old.upgrade_at),
            observation: DirectoryObservation::failed(now, failure, previous),
        }
    }
}

#[derive(Debug, Clone, Copy, serde::Serialize)]
#[serde(rename_all = "snake_case")]
enum QueryFailure {
    Unavailable,
    Unsupported,
    Invalid,
}

/// Results staged in the roster are rolled back if persistence, policy checks,
/// or cancellation prevent publication to the bridge recovery set.
struct StagedIntroductions<'a> {
    node: &'a Node,
    peers: HashMap<String, Instant>,
    committed: bool,
    rollback: Vec<RelayedRollback>,
    generation: u64,
}

impl Drop for StagedIntroductions<'_> {
    fn drop(&mut self) {
        if !self.committed {
            let mut roster = self.node.roster.lock().expect("roster lock not poisoned");
            let restore_relays =
                self.node.bridge_generation.load(Ordering::Acquire) == self.generation;
            for undo in self.rollback.drain(..).rev() {
                roster.rollback_relayed(undo, restore_relays);
            }
        }
    }
}

#[derive(PartialEq, Eq)]
struct BridgePolicyStamp {
    directory: u64,
    privacy: u64,
    preference: Option<String>,
}

impl BridgePolicyStamp {
    fn capture(node: &Node) -> Self {
        Self {
            directory: node.bridge_generation.load(Ordering::Acquire),
            privacy: node.privacy.generation.load(Ordering::Acquire),
            preference: node
                .bridge_hub_id
                .lock()
                .expect("bridge hub lock not poisoned")
                .clone(),
        }
    }

    fn current(&self, node: &Node) -> bool {
        node.bridge_directory_allowed()
            && node.bridge_generation.load(Ordering::Acquire) == self.directory
            && node.privacy.generation.load(Ordering::Acquire) == self.privacy
            && *node
                .bridge_hub_id
                .lock()
                .expect("bridge hub lock not poisoned")
                == self.preference
    }
}

impl Node {
    /// Optional disclosure of this device's registering office, never a location.
    pub fn origin_sharing_enabled(&self) -> bool {
        self.origin_sharing_enabled.load(Ordering::Acquire)
    }

    pub async fn set_origin_sharing_enabled(&self, enabled: bool) {
        self.set_origin_sharing_enabled_if(enabled, |commit| commit())
            .await
            .expect("unconditionally authorized origin setting");
    }

    /// Acknowledgement follows active writes; old prepared frames fail their
    /// channel generation check even if the preference is toggled off and on.
    pub async fn set_origin_sharing_enabled_if(
        &self,
        enabled: bool,
        mut authorize: impl FnMut(&mut dyn FnMut() -> std::io::Result<()>) -> std::io::Result<()>,
    ) -> std::io::Result<()> {
        let _wake = self.profile_policy_wake();
        let _guard = self.privacy.gate.write().await;
        authorize(&mut || {
            if self.origin_sharing_enabled.swap(enabled, Ordering::AcqRel) != enabled {
                self.privacy.generation.fetch_add(1, Ordering::SeqCst);
                self.sessions.clear();
                self.bridge_generation.fetch_add(1, Ordering::AcqRel);
                self.bridge_notify.notify_one();
            }
            Ok(())
        })
    }

    pub(in crate::node) fn bridge_directory_allowed(&self) -> bool {
        !self.physical_lan_only()
            && self.post_office_enabled.load(Ordering::Acquire)
            && self.bridge_discovery_enabled.load(Ordering::Acquire)
            && !self
                .privacy
                .state
                .read()
                .expect("privacy lock")
                .as_ref()
                .is_some_and(|s| s.policy.invisible())
    }

    /// Explicitly share this device's public presence with a discovered relay
    /// directory. Disabling immediately revokes introduced-peer recovery.
    pub fn set_bridge_discovery_enabled(&self, enabled: bool) {
        let previous = self
            .bridge_discovery_enabled
            .swap(enabled, Ordering::AcqRel);
        if enabled && previous {
            return;
        }
        if !enabled {
            self.clear_bridge_introductions();
        }
        self.delivery_notify.notify_one();
        self.bridge_notify.notify_one();
        self.post_office_receive_notify.notify_one();
        if !enabled {
            self.storage.database().maintenance_waker().notify();
        }
    }

    pub(in crate::node) fn clear_bridge_introductions(&self) {
        if self.relay_calls_enabled.load(Ordering::Acquire) {
            self.reset_call_reception_epoch();
        }
        self.bridge_generation.fetch_add(1, Ordering::AcqRel);
        self.sessions.clear_directory();
        self.bridge_dm_pull_peers
            .lock()
            .expect("bridge peers lock not poisoned")
            .clear();
        // Expired authorization may still have bounded presentation history.
        // An explicit policy withdrawal revokes that history too.
        let mut roster = self.roster.lock().expect("roster lock not poisoned");
        let introduced = roster
            .peers()
            .into_iter()
            .filter(|peer| {
                peer.routes
                    .iter()
                    .any(|route| route.source == crate::discovery::roster::RouteSource::PostOffice)
            })
            .map(|peer| peer.public.user_id())
            .collect::<Vec<_>>();
        for id in introduced {
            roster.forget_relayed(&id);
        }
    }

    fn expire_bridge_introductions(&self) {
        let mut peers = self
            .bridge_dm_pull_peers
            .lock()
            .expect("bridge peers lock not poisoned");
        let now = Instant::now();
        peers.retain(|_, seen| now.saturating_duration_since(*seen) < DIRECTORY_MEMBERSHIP_TTL);
        // Only recovery authorization expires here. Public origin deadlines and
        // bounded presentation history remain owned by the roster, not this map.
    }

    /// Start-to-start waves keep healthy registration independent of stalled peers.
    /// The task owns every child; retirement and network changes abort old work.
    pub(in crate::node) async fn run_bridge_directory(self: Arc<Self>) {
        let mut waves = tokio::task::JoinSet::new();
        let mut tick = tokio::time::interval(DIRECTORY_REFRESH_INTERVAL);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut network = self.network_changes.subscribe();
        let mut policy = BridgePolicyStamp::capture(&self);
        let mut allowed = self.bridge_directory_allowed();
        loop {
            tokio::select! {
                _ = tick.tick(), if allowed => {},
                _ = self.bridge_notify.notified() => {},
                _ = network.changed() => {
                    waves.shutdown().await;
                    self.bridge_refresh.lock().await.invalidate();
                }
                completed = waves.join_next(), if !waves.is_empty() => {
                    if let Some(Err(error)) = completed { log::debug!("directory refresh task ended: {error}"); }
                    continue;
                }
            }
            let current_policy = BridgePolicyStamp::capture(&self);
            if current_policy != policy {
                waves.shutdown().await;
                self.bridge_refresh.lock().await.invalidate();
                policy = current_policy;
            }
            let previously_allowed = allowed;
            allowed = self.bridge_directory_allowed();
            if !allowed {
                waves.shutdown().await;
                continue;
            }
            if !previously_allowed {
                tick.reset();
            }
            if waves.len() < MAX_CONCURRENT_DIRECTORY_QUERIES {
                let node = self.clone();
                waves.spawn(async move { node.refresh_bridge_directory().await });
            }
        }
    }

    /// Register with each reachable, verified post office. Local and gateway
    /// relays are peers: clients use their local relay first, while registrations
    /// on both sides make cross-site introductions and mailbox drains possible.
    pub async fn refresh_bridge_directory(&self) -> usize {
        if !self.bridge_directory_allowed() {
            return 0;
        }
        let Ok(mut refresh) = self.bridge_refresh.try_lock() else {
            return 0;
        };
        let policy = BridgePolicyStamp::capture(self);
        let generation = (
            policy.directory,
            policy.privacy,
            self.relay_call_participation(),
        );
        if refresh.generation != Some(generation) {
            refresh.relays.clear();
            refresh.generation = Some(generation);
        }
        let candidates = {
            let roster = self.roster.lock().expect("roster lock not poisoned");
            self.post_office_candidates(&roster)
        };
        let now = Instant::now();
        let live: HashSet<_> = candidates
            .iter()
            .map(|relay| (relay.public.ed25519_pub, relay.public.x25519_pub))
            .collect();
        refresh.relays.retain(|key, _| live.contains(key));
        let mut candidates = candidates
            .into_iter()
            .filter_map(|relay| {
                let key = (relay.public.ed25519_pub, relay.public.x25519_pub);
                let previous = refresh
                    .relays
                    .get(&key)
                    .filter(|state| state.endpoint == relay.addr);
                if previous.is_some_and(|state| state.retry_at > now) {
                    return None;
                }
                let version = previous
                    .filter(|state| state.upgrade_at > now)
                    .map_or(0, |state| state.version);
                Some((relay, version))
            })
            .collect::<Vec<_>>();
        // Known healthy relays get the first available slot on a refresh wave.
        candidates.sort_by_key(|(relay, _)| {
            refresh
                .relays
                .get(&(relay.public.ed25519_pub, relay.public.x25519_pub))
                .is_none_or(|state| state.failures != 0)
        });
        let active = refresh.active.clone();
        drop(refresh); // Never hold scheduling metadata across network or persistence I/O.
        let mut introduced = HashSet::new();
        let mut responses = stream::iter(candidates.into_iter().map(|(relay, version)| {
            let active = active.clone();
            async move {
                let query = ActiveDirectoryQuery::acquire(
                    active,
                    (
                        relay.public.ed25519_pub,
                        relay.public.x25519_pub,
                        relay.addr,
                    ),
                )?;
                let response = self.query_bridge_relay_versioned(&relay, version).await;
                Some((relay, response, Instant::now(), query))
            }
        }))
        .buffer_unordered(MAX_CONCURRENT_DIRECTORY_QUERIES);
        let mut drains = stream::FuturesUnordered::new();
        loop {
            let response = tokio::select! {
                _ = drains.next(), if !drains.is_empty() => continue,
                item = responses.next() => match item { Some(item) => item, None => break },
            };
            let Some((mut relay, response, received, query)) = response else {
                continue;
            };
            if !policy.current(self) {
                return 0;
            }
            self.expire_bridge_introductions();
            let key = (relay.public.ed25519_pub, relay.public.x25519_pub);
            let mut refresh = self.bridge_refresh.lock().await;
            if refresh.generation != Some(generation) {
                return 0;
            }
            let response = match response {
                Ok((response, version)) => {
                    // Successful legacy renewals must not postpone the next upgrade probe.
                    let upgrade_at = refresh
                        .relays
                        .get(&key)
                        .filter(|old| {
                            old.endpoint == relay.addr
                                && old.version == version
                                && old.upgrade_at > received
                        })
                        .map_or(received + Duration::from_secs(60), |old| old.upgrade_at);
                    // Backoff and negotiation belong to the scheduled input. Directory
                    // proofs and proxy ports belong to the actual authenticated socket.
                    let requested = relay.addr;
                    relay.addr = response.endpoint;
                    refresh.relays.insert(
                        key,
                        RelayQueryState {
                            endpoint: requested,
                            observation: DirectoryObservation::received(
                                received, &relay, &response,
                            ),
                            failures: 0,
                            retry_at: received,
                            version,
                            upgrade_at,
                        },
                    );
                    Some((response, version))
                }
                Err(failure) => {
                    let previous = refresh
                        .relays
                        .get(&key)
                        .filter(|old| old.endpoint == relay.addr);
                    let next =
                        RelayQueryState::after_failure(relay.addr, previous, received, failure);
                    refresh.relays.insert(key, next);
                    None
                }
            };
            drop(refresh);
            if let Some((
                BridgeResponse {
                    proofs,
                    gateway,
                    expiries,
                    calls_pending,
                    ..
                },
                version,
            )) = response
                && let Some(ids) = self
                    .publish_bridge_response_with_expiry(
                        &relay, proofs, gateway, received, &policy, expiries,
                    )
                    .await
            {
                self.record_call_office(&relay, version == 0, received, policy.directory);
                if calls_pending {
                    drains.push(async move {
                        let _query = query;
                        self.drain_relay_calls(&relay, generation.0, generation.1)
                            .await;
                    });
                }
                introduced.extend(ids);
            }
        }
        while drains.next().await.is_some() {}
        self.expire_bridge_introductions();
        introduced.len()
    }

    #[cfg(test)]
    async fn publish_bridge_response(
        &self,
        relay: &PeerRecord,
        proofs: Vec<Announce>,
        gateway: Option<(String, u16)>,
        received: Instant,
        policy: &BridgePolicyStamp,
    ) -> Option<Vec<String>> {
        self.publish_bridge_response_with_expiry(
            relay,
            proofs,
            gateway,
            received,
            policy,
            HashMap::new(),
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn publish_bridge_response_with_expiry(
        &self,
        relay: &PeerRecord,
        proofs: Vec<Announce>,
        gateway: Option<(String, u16)>,
        received: Instant,
        policy: &BridgePolicyStamp,
        expiries: HashMap<String, bridge_directory::PresenceDeadline>,
    ) -> Option<Vec<String>> {
        if !policy.current(self) || !self.relay_allowed(&relay.public) {
            return None;
        }
        let mut staged = StagedIntroductions {
            node: self,
            peers: HashMap::new(),
            committed: false,
            rollback: Vec::new(),
            generation: policy.directory,
        };
        let own_id = self.user_id();
        let mut changed_route = false;
        let mut kept_direct_names = 0;
        let mut kept_relay_names = 0;
        let mut reused_signatures = 0;
        let snapshot = {
            let mut roster = self.roster.lock().expect("roster lock not poisoned");
            let mut gateway_peer = None;
            // A forwarded directory query authenticates the remote office, but
            // its gateway port belongs to that office, not our first hop.
            if let Some((id, port)) = gateway.filter(|_| relay.selected_route_is_direct()) {
                for proof in proofs.iter().filter(|p| p.post_office && p.user_id == id) {
                    let addr = std::net::SocketAddr::new(relay.addr.ip(), port);
                    let known = roster.get(&id).is_some_and(|peer| {
                        peer.post_office
                            && peer.public == proof.public()
                            && peer.account_id == proof.account_id()
                            && peer
                                .routes
                                .iter()
                                .any(|r| r.source == RouteSource::Gateway && r.addr == addr)
                    });
                    if roster.update_gateway(proof, addr.ip(), port, &own_id)
                        != crate::discovery::UpdateOutcome::Rejected
                    {
                        changed_route |= !known;
                        gateway_peer = Some(id.clone());
                    }
                }
            }
            for proof in proofs {
                if proof.post_office || proof.public() == self.identity.public() {
                    continue;
                }
                let known = roster.get(&proof.user_id).is_some_and(|peer| {
                    peer.routes
                        .iter()
                        .any(|r| r.source == RouteSource::PostOffice && r.addr == relay.addr)
                });
                if let Some(undo) = roster.stage_relayed(&proof, relay.addr, &own_id) {
                    changed_route |= !known;
                    match undo.display {
                        RelayDisplay::KeptDirectName => kept_direct_names += 1,
                        RelayDisplay::KeptRelayName => kept_relay_names += 1,
                        RelayDisplay::ReusedSignature => reused_signatures += 1,
                        RelayDisplay::Accepted => {}
                    }
                    staged.rollback.push(undo);
                    staged.peers.insert(proof.user_id, received);
                }
            }
            // Only this response's accepted identities participate in its persistence barrier.
            staged
                .peers
                .keys()
                .chain(gateway_peer.iter())
                .filter_map(|id| {
                    let peer = roster.get(id)?;
                    Some((roster.announcement(&peer.public)?.clone(), peer.clone()))
                })
                .unzip()
        };
        use crate::storage::work_summary::{Activity, activity_count};
        for (event, count) in [
            (Activity::RelayDirectNameKept, kept_direct_names),
            (Activity::RelaySourceNameKept, kept_relay_names),
            (Activity::RelaySignatureReused, reused_signatures),
        ] {
            if count != 0 {
                activity_count(event, count);
            }
        }
        self.persist_captured_peers_async(snapshot).await.ok()?;
        let mut bridge_peers = self
            .bridge_dm_pull_peers
            .lock()
            .expect("bridge peers lock not poisoned");
        if !policy.current(self)
            || !self.relay_allowed(&relay.public)
            || received.elapsed() >= DIRECTORY_MEMBERSHIP_TTL
        {
            return None;
        }
        // Publish presence only after persistence and the final policy check.
        // Provisional directory routes must not turn a concurrent UI snapshot green.
        {
            let mut roster = self.roster.lock().expect("roster lock not poisoned");
            for id in staged.peers.keys() {
                if let Some(expiry) = expiries.get(id) {
                    roster.set_directory_expiry(
                        id,
                        relay.addr,
                        expiry.expires_at,
                        expiry.origin_secs,
                    );
                    roster.set_directory_origin_hops(
                        id,
                        relay.addr,
                        expiry.origin_secs,
                        expiry.origin_hops,
                    );
                }
                // An accepted omission (including a legacy response) clears
                // optional origin data without withdrawing ordinary discovery.
                roster.set_registration_origin(
                    id,
                    relay.addr,
                    expiries.get(id).and_then(|expiry| expiry.origin.as_ref()),
                );
            }
        }
        let ids = staged.peers.keys().cloned().collect();
        let newly_eligible = staged.peers.keys().any(|id| {
            bridge_peers
                .get(id)
                .is_none_or(|seen| seen.elapsed() >= DIRECTORY_MEMBERSHIP_TTL)
        });
        bridge_peers.extend(staged.peers.iter().map(|(id, seen)| (id.clone(), *seen)));
        staged.committed = true;
        drop(bridge_peers);
        if changed_route || newly_eligible {
            self.delivery_notify.notify_one();
        }
        // A parked watch covers only the mailbox IDs captured before its drain.
        // Rebuild that set after publication, never on an unchanged lease renewal.
        if newly_eligible {
            self.post_office_receive_notify.notify_one();
        }
        Some(ids)
    }

    #[cfg(test)]
    async fn query_bridge_relay(&self, relay: &PeerRecord) -> Option<BridgeResponse> {
        self.query_bridge_relay_versioned(relay, 0)
            .await
            .ok()
            .map(|(response, _)| response)
    }

    async fn query_bridge_relay_versioned(
        &self,
        relay: &PeerRecord,
        start_version: usize,
    ) -> Result<(BridgeResponse, usize), QueryFailure> {
        // One budget includes all route dialing and any authenticated legacy
        // rejection. A timeout is never a reason to repeat four fresh dials.
        let policy = BridgePolicyStamp::capture(self);
        self.adaptive_control_timeout(&relay.public, async {
            if !self.relay_allowed(&relay.public) {
                return Err(QueryFailure::Unavailable);
            }
            let requests = [
                // Construct consent only after the guarded dial below. Preparing
                // it here could carry an old opt-in across a new channel epoch.
                bridge_directory::REQUEST_V8,
                bridge_directory::REQUEST_V7,
                bridge_directory::origin_request_header(),
                bridge_directory::provenance_request(),
                bridge_directory::freshness_request(),
                bridge_directory::request(),
                bridge_directory::gateway_request(),
                bridge_directory::legacy_request(),
            ];
            for (version, request) in requests.into_iter().enumerate().skip(start_version) {
                if request == bridge_directory::REQUEST_V8
                    && (!self.relay_call_participation()
                        || !self.relay_receive_allowed(&relay.public))
                {
                    continue;
                }
                match self.query_bridge_relay_once(relay, request, &policy).await {
                    Ok(response) => {
                        if !self.bridge_directory_allowed() || !self.relay_allowed(&relay.public) {
                            return Err(QueryFailure::Unavailable);
                        }
                        return Ok((response, version));
                    }
                    Err(QueryFailure::Unsupported) => continue,
                    Err(error) => return Err(error),
                }
            }
            Err(QueryFailure::Unsupported)
        })
        .await
        .ok_or(QueryFailure::Unavailable)?
    }

    async fn query_bridge_relay_once(
        &self,
        relay: &PeerRecord,
        request: &[u8],
        policy: &BridgePolicyStamp,
    ) -> Result<BridgeResponse, QueryFailure> {
        let started = Instant::now();
        let protocol = super::session_pool::SessionProtocol::Directory(policy.directory);
        let reusable_request = matches!(
            request,
            bridge_directory::REQUEST_V7 | bridge_directory::REQUEST_V8
        );
        let pooled = if reusable_request {
            self.checkout_reusable_channel(protocol, relay.addr, &relay.public)
                .await
                .map_err(|_| QueryFailure::Unavailable)?
        } else {
            None
        };
        let reused = pooled.is_some();
        let mut channel = match pooled {
            Some(channel) => channel,
            None => self
                .privacy_dial(relay.addr, &relay.public)
                .await
                .map_err(|_| QueryFailure::Unavailable)?,
        };
        let request = if reusable_request || request == bridge_directory::origin_request_header() {
            let _guard = self.privacy.gate.read().await;
            if !channel.io_admitted() || !self.bridge_directory_allowed() {
                return Err(QueryFailure::Unavailable);
            }
            let share_origin = self.origin_sharing_enabled() && {
                let roster = self.roster.lock().expect("roster lock not poisoned");
                let candidates = self.post_office_candidates(&roster);
                candidates
                    .iter()
                    .find(|peer| peer.has_lan_route())
                    .or_else(|| candidates.first())
                    .is_some_and(|peer| peer.public == relay.public)
            };
            bridge_directory::registration_request(
                request,
                &self.identity,
                &relay.public,
                share_origin,
            )
        } else {
            request.to_vec()
        };
        channel
            .send_if(&request, |commit| {
                if !policy.current(self)
                    || !self.relay_allowed(&relay.public)
                    || (request.starts_with(bridge_directory::REQUEST_V8)
                        && !self.relay_call_participation())
                {
                    return Err(crate::transport::TransportError::AdmissionDenied);
                }
                commit()
            })
            .await
            .map_err(|_| QueryFailure::Unavailable)?;
        let mut response = bridge_directory::DirectoryResponse::new(relay.public.clone());
        for page in 0..bridge_directory::MAX_MEMBERS {
            let bytes = channel.recv().await.map_err(|error| {
                if !reused && page == 0 && matches!(&error, crate::transport::TransportError::Io(io)
                    if matches!(io.kind(), std::io::ErrorKind::UnexpectedEof | std::io::ErrorKind::ConnectionReset)) {
                    QueryFailure::Unsupported
                } else { QueryFailure::Unavailable }
            })?;
            match response.add_page(&bytes).ok_or(QueryFailure::Invalid)? {
                bridge_directory::DirectoryProgress::More => {}
                bridge_directory::DirectoryProgress::Complete(snapshot) => {
                    if request.starts_with(bridge_directory::REQUEST_V8)
                        && !response.supports_calls()
                    {
                        return Err(QueryFailure::Unsupported);
                    }
                    let mut actual = channel
                        .tcp_peer_addr()
                        .map_err(|_| QueryFailure::Unavailable)?;
                    actual.set_ip(crate::transport::net::canonical_peer_ip(actual.ip()));
                    self.observe_control_exchange(&channel, started);
                    if reusable_request && response.negotiated_reuse() && policy.current(self) {
                        self.recycle_channel(protocol, channel);
                    }
                    let calls_pending = request.starts_with(bridge_directory::REQUEST_V8)
                        && response.calls_pending();
                    return Ok(BridgeResponse {
                        endpoint: actual,
                        proofs: snapshot.0,
                        gateway: snapshot.1,
                        expiries: response.expiries,
                        calls_pending,
                    });
                }
            }
        }
        Err(QueryFailure::Invalid)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::discovery::Roster;
    use crate::discovery::roster::RouteSource;
    use crate::identity::account::Account;
    use crate::identity::device::DeviceIdentity;
    use std::net::{IpAddr, Ipv4Addr};
    use std::sync::{Arc, Mutex};

    #[tokio::test]
    async fn origin_sharing_defaults_off_and_opt_out_serializes_with_active_sends() {
        let temp = tempfile::tempdir().unwrap();
        let node = directory_client(temp.path());
        assert!(!node.origin_sharing_enabled());
        node.set_origin_sharing_enabled(true).await;
        let policy = BridgePolicyStamp::capture(&node);
        let generation = node.privacy.generation.load(Ordering::SeqCst);
        let active_send = node.privacy.gate.read().await;
        let mut disable = Box::pin(node.set_origin_sharing_enabled(false));
        assert!(futures_util::poll!(&mut disable).is_pending());
        assert!(node.origin_sharing_enabled());
        drop(active_send);
        disable.await;
        assert!(!node.origin_sharing_enabled());
        assert!(!policy.current(&node));
        assert!(node.privacy.generation.load(Ordering::SeqCst) > generation);

        let rejected = node
            .set_origin_sharing_enabled_if(true, |_| {
                Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "stale desktop session",
                ))
            })
            .await;
        assert!(rejected.is_err());
        assert!(!node.origin_sharing_enabled());
    }

    #[tokio::test]
    async fn origin_consent_uses_one_local_office_and_opt_out_preserves_discovery() {
        let temp = tempfile::tempdir().unwrap();
        let node = directory_client(temp.path());
        let mut servers = Vec::new();
        let mut directories = Vec::new();
        let mut offices = Vec::new();
        for (local, name) in [(true, "Windows 10 office"), (false, "Forwarding office")] {
            let id = DeviceIdentity::generate();
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let announcement = Announce::new_post_office_with_account(
                &id,
                &Account::generate(),
                name,
                addr.port(),
            );
            if local {
                node.roster
                    .lock()
                    .unwrap()
                    .update(&announcement, addr.ip(), &node.user_id());
            } else {
                node.roster.lock().unwrap().update_routed(
                    &announcement,
                    addr.ip(),
                    &node.user_id(),
                );
                node.set_bridge_hub_id(Some(&id.user_id())).unwrap();
            }
            let directory = crate::postoffice::federation::FederationDirectory::new();
            directory.set_office_name(name);
            let (ed, x) = id.secret_bytes();
            let office = Arc::new(Mutex::new(
                crate::postoffice::PostOffice::open(&temp.path().join(id.user_id()), "pw", id)
                    .unwrap(),
            ));
            offices.push(announcement.public());
            directories.push(directory.clone());
            servers.push(tokio::spawn(
                super::super::postbox::run_federated_relay_accept_loop_with_directory(
                    DeviceIdentity::from_secret_bytes(ed, x),
                    listener,
                    office,
                    Arc::new(HashSet::new()),
                    directory,
                ),
            ));
        }
        for enabled in [false, true, false] {
            node.set_origin_sharing_enabled(enabled).await;
            node.refresh_bridge_directory().await;
            for (index, directory) in directories.iter().enumerate() {
                let entries = directory.shared().lock().unwrap().export_with_origins(
                    Instant::now(),
                    super::super::discovery_origin::unix_now(),
                );
                let entry = entries
                    .iter()
                    .find(|entry| entry.presence.announce.user_id == node.user_id())
                    .expect("origin opt-out must preserve ordinary registration");
                assert_eq!(entry.origin.is_some(), enabled && index == 0);
                if let Some(origin) = &entry.origin {
                    assert_eq!(origin.office_user_id(), offices[0].user_id());
                    assert_eq!(origin.office_name(), "Windows 10 office");
                }
            }
        }
        // Both registrations left a negotiated channel parked. One additional
        // outbound request under pressure should reclaim only one of them.
        let (_, _, available, parked) = node.sessions.test_capacity_snapshot();
        assert_eq!(parked, Some(2));
        let mut active = Vec::new();
        for _ in 0..=available {
            active.push(node.sessions.try_outbound().expect("outbound capacity"));
        }
        assert_eq!(node.sessions.test_capacity_snapshot().3, Some(1));
        for server in servers {
            server.abort();
        }
    }

    #[tokio::test]
    async fn expired_directory_membership_retains_origin_bound_presentation_until_explicit_disable()
    {
        let temp = tempfile::tempdir().unwrap();
        let node = directory_client(temp.path());
        let member = DeviceIdentity::generate();
        let proof = Announce::new_with_account(&member, &Account::generate(), "remote", 1);
        let observed = Instant::now() - Duration::from_secs(16);
        let relay = "127.0.0.1:47479".parse().unwrap();
        {
            let mut roster = node.roster.lock().unwrap();
            roster.update_relayed(&proof, relay, &node.user_id());
            roster.set_directory_expiry(
                &member.user_id(),
                relay,
                observed + DIRECTORY_MEMBERSHIP_TTL,
                1,
            );
        }
        node.bridge_dm_pull_peers
            .lock()
            .unwrap()
            .insert(member.user_id(), observed);
        node.expire_bridge_introductions();
        assert!(
            !node
                .bridge_dm_pull_peers
                .lock()
                .unwrap()
                .contains_key(&member.user_id()),
            "expired membership must not authorize recovery"
        );
        {
            let roster = node.roster.lock().unwrap();
            let peer = roster
                .get(&member.user_id())
                .expect("expiry is not authoritative withdrawal");
            assert!(peer.presence_evidence(Instant::now()).is_empty());
            assert_eq!(
                peer.reconnect_remaining(observed + Duration::from_secs(119)),
                Duration::from_secs(1)
            );
            assert_eq!(
                peer.reconnect_remaining(observed + Duration::from_secs(120)),
                Duration::ZERO
            );
        }
        node.set_bridge_discovery_enabled(false);
        assert!(
            node.roster.lock().unwrap().get(&member.user_id()).is_none(),
            "explicit disable clears even expired introduction history"
        );
    }

    #[tokio::test]
    async fn healthy_directory_renews_while_a_previous_relay_query_is_still_pending() {
        assert_directory_refresh_independence(false).await;
    }

    #[tokio::test]
    async fn participant_directory_waves_renew_healthy_registration_before_a_slow_query_finishes() {
        assert_directory_refresh_independence(true).await;
    }

    async fn assert_directory_refresh_independence(runtime: bool) {
        use std::sync::atomic::AtomicUsize;
        let temp = tempfile::tempdir().unwrap();
        let node = directory_client(temp.path());
        let healthy = DeviceIdentity::generate();
        let slow = DeviceIdentity::generate();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let stalled_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        for (identity, address) in [
            (&healthy, listener.local_addr().unwrap()),
            (&slow, stalled_listener.local_addr().unwrap()),
        ] {
            let proof = Announce::new_post_office_with_account(
                identity,
                &Account::generate(),
                "relay",
                address.port(),
            );
            node.roster
                .lock()
                .unwrap()
                .update(&proof, address.ip(), &node.user_id());
        }
        let healthy_count = Arc::new(AtomicUsize::new(0));
        let slow_count = Arc::new(AtomicUsize::new(0));
        let count = healthy_count.clone();
        let directory = crate::postoffice::federation::FederationDirectory::new();
        let member = DeviceIdentity::generate();
        let proof = Announce::new_with_account(&member, &Account::generate(), "member", 1);
        directory
            .shared()
            .lock()
            .unwrap()
            .register(&member.public(), Some(&proof), true, Instant::now())
            .unwrap();
        let keys = healthy.secret_bytes();
        let office = Arc::new(Mutex::new(
            crate::postoffice::PostOffice::open(&temp.path().join("office"), "pw", healthy)
                .unwrap(),
        ));
        let server = tokio::spawn(async move {
            loop {
                let (stream, _) = listener.accept().await.unwrap();
                let mut channel = crate::transport::SecureChannel::accept(
                    stream,
                    &DeviceIdentity::from_secret_bytes(keys.0, keys.1),
                )
                .await
                .unwrap();
                let writes = count.clone();
                channel.set_test_frame_observer(Arc::new(move |sent, _| {
                    if sent {
                        writes.fetch_add(1, Ordering::SeqCst);
                    }
                }));
                super::super::postbox::serve_relay_or_bridge_connection(
                    channel,
                    office.clone(),
                    Some(directory.shared()),
                )
                .await;
            }
        });
        let count = slow_count.clone();
        let stalled = tokio::spawn(async move {
            let mut tasks = tokio::task::JoinSet::new();
            loop {
                tokio::select! {
                    accepted = stalled_listener.accept() => {
                        let (stream, _) = accepted.unwrap();
                        let keys = slow.secret_bytes();
                        let count = count.clone();
                        tasks.spawn(async move {
                            let mut channel = crate::transport::SecureChannel::accept(stream, &DeviceIdentity::from_secret_bytes(keys.0, keys.1)).await.unwrap();
                            assert!(bridge_directory::is_request(&channel.recv().await.unwrap()));
                            count.fetch_add(1, Ordering::SeqCst);
                            let _ = channel.recv().await;
                        });
                    }
                    _ = tasks.join_next(), if !tasks.is_empty() => {},
                }
            }
        });
        let client = node.clone();
        let first = tokio::spawn(async move {
            if runtime {
                client.run_bridge_directory().await;
                0
            } else {
                client.refresh_bridge_directory().await
            }
        });
        tokio::time::timeout(Duration::from_secs(5), async {
            while healthy_count.load(Ordering::SeqCst) < 1
                || slow_count.load(Ordering::SeqCst) < 1
                || !node
                    .bridge_dm_pull_peers
                    .lock()
                    .unwrap()
                    .contains_key(&member.user_id())
            {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        let next = if runtime {
            tokio::time::timeout(Duration::from_secs(7), async {
                while healthy_count.load(Ordering::SeqCst) < 2 {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
        } else {
            tokio::time::timeout(Duration::from_secs(3), node.refresh_bridge_directory())
                .await
                .map(|_| ())
        };
        let renewed = healthy_count.load(Ordering::SeqCst) >= 2;
        let pending = !first.is_finished();
        let duplicated = slow_count.load(Ordering::SeqCst);
        let policy_refresh = if runtime {
            let old_policy = BridgePolicyStamp::capture(&node);
            let relay = node
                .roster
                .lock()
                .unwrap()
                .peers()
                .into_iter()
                .find(|peer| peer.post_office)
                .unwrap();
            node.set_bridge_discovery_enabled(false);
            tokio::time::timeout(Duration::from_secs(3), async {
                while !node
                    .bridge_refresh
                    .lock()
                    .await
                    .active
                    .lock()
                    .unwrap()
                    .is_empty()
                {
                    tokio::task::yield_now().await;
                }
            })
            .await
            .expect("old directory queries drain on disable");
            let disabled_count = slow_count.load(Ordering::SeqCst);
            tokio::time::sleep(DIRECTORY_REFRESH_INTERVAL + Duration::from_millis(50)).await;
            assert_eq!(slow_count.load(Ordering::SeqCst), disabled_count);
            assert!(node.bridge_dm_pull_peers.lock().unwrap().is_empty());
            node.set_bridge_discovery_enabled(true);
            let stale = DeviceIdentity::generate();
            let stale_proof = Announce::new_with_account(&stale, &Account::generate(), "late", 1);
            assert!(
                node.publish_bridge_response(
                    &relay,
                    vec![stale_proof],
                    None,
                    Instant::now(),
                    &old_policy
                )
                .await
                .is_none()
            );
            assert!(node.roster.lock().unwrap().get(&stale.user_id()).is_none());
            tokio::time::timeout(Duration::from_secs(3), async {
                while slow_count.load(Ordering::SeqCst) < 2 {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
        } else {
            Ok(())
        };
        first.abort();
        let _ = first.await;
        tokio::time::timeout(Duration::from_secs(1), async {
            while !node
                .bridge_refresh
                .lock()
                .await
                .active
                .lock()
                .unwrap()
                .is_empty()
            {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("retirement releases every query activity slot");
        server.abort();
        let _ = server.await;
        stalled.abort();
        let _ = stalled.await;
        assert!(
            next.is_ok() && renewed,
            "a second healthy registration cannot wait for the previous stalled relay"
        );
        assert!(
            pending,
            "the original progressing/slow query was not cancelled to fake a refresh"
        );
        assert_eq!(duplicated, 1, "one active query per relay");
        assert!(
            policy_refresh.is_ok(),
            "an off/on policy transition must retire old generation queries immediately"
        );
    }

    #[tokio::test]
    async fn malformed_directory_response_does_not_retry_other_versions() {
        let dir = tempfile::tempdir().unwrap();
        let node = directory_client(dir.path());
        let relay = crate::identity::device::DeviceIdentity::generate();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let proof = Announce::new_post_office_with_account(
            &relay,
            &Account::generate(),
            "relay",
            addr.port(),
        );
        node.roster
            .lock()
            .unwrap()
            .update(&proof, addr.ip(), &node.user_id());
        let peer = node
            .roster
            .lock()
            .unwrap()
            .get(&relay.user_id())
            .unwrap()
            .clone();
        let count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let seen = count.clone();
        let server = tokio::spawn(async move {
            loop {
                let (stream, _) = listener.accept().await.unwrap();
                seen.fetch_add(1, Ordering::SeqCst);
                let mut channel = crate::transport::SecureChannel::accept(stream, &relay)
                    .await
                    .unwrap();
                let _ = channel.recv().await.unwrap();
                channel
                    .send(b"malformed authenticated directory response")
                    .await
                    .unwrap();
            }
        });
        assert!(node.query_bridge_relay(&peer).await.is_none());
        assert_eq!(
            count.load(Ordering::SeqCst),
            1,
            "malformed replies are failures, not version negotiation"
        );
        assert_eq!(node.refresh_bridge_directory().await, 0);
        let diag = serde_json::to_value(node.relay_diagnostics(&peer)).unwrap();
        assert_eq!(diag["directory"]["failure"], "invalid");
        assert_eq!(diag["directory"]["failures"], 1);
        assert!(diag["directory"]["reply_endpoint"].is_null());
        assert_eq!(count.load(Ordering::SeqCst), 2);
        node.refresh_bridge_directory().await;
        assert_eq!(
            count.load(Ordering::SeqCst),
            2,
            "a failed relay must back off independently"
        );
        server.abort();
    }

    #[tokio::test]
    async fn negotiated_directory_renews_on_one_socket_and_reauthenticates_after_policy_change() {
        let dir = tempfile::tempdir().unwrap();
        let node = directory_client(dir.path());
        let relay = DeviceIdentity::generate();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let proof = Announce::new_post_office_with_account(
            &relay,
            &Account::generate(),
            "relay",
            addr.port(),
        );
        node.roster
            .lock()
            .unwrap()
            .update(&proof, addr.ip(), &node.user_id());
        let record = node
            .roster
            .lock()
            .unwrap()
            .get(&proof.user_id)
            .unwrap()
            .clone();
        let directory = Arc::new(Mutex::new(bridge_directory::BridgeDirectory::default()));
        let registrations = directory.lock().unwrap().subscribe_changes();
        let connections = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let accepted = connections.clone();
        let server = tokio::spawn(async move {
            loop {
                let (stream, _) = listener.accept().await.unwrap();
                let mut channel = crate::transport::SecureChannel::accept(stream, &relay)
                    .await
                    .unwrap();
                accepted.fetch_add(1, Ordering::SeqCst);
                let first = channel.recv().await.unwrap();
                bridge_directory::serve(&mut channel, &directory, &first, Some(&relay))
                    .await
                    .unwrap();
            }
        });
        for registration in 1..=2 {
            assert!(node.query_bridge_relay(&record).await.is_some());
            assert_eq!(*registrations.borrow(), registration);
            assert_eq!(connections.load(Ordering::SeqCst), 1);
        }
        node.set_bridge_discovery_enabled(false);
        node.set_bridge_discovery_enabled(true);
        assert!(node.query_bridge_relay(&record).await.is_some());
        assert_eq!(connections.load(Ordering::SeqCst), 2);
        let renamed = node.signed_announce("renamed", 1);
        node.update_presence(&renamed).unwrap();
        assert!(node.query_bridge_relay(&record).await.is_some());
        assert_eq!(connections.load(Ordering::SeqCst), 3);
        assert_eq!(*registrations.borrow(), 4);
        server.abort();
    }

    #[tokio::test]
    async fn authenticated_legacy_rejection_is_negotiated_once_and_cached() {
        let dir = tempfile::tempdir().unwrap();
        let node = directory_client(dir.path());
        node.set_relay_calls_enabled(true);
        node.settle_relay_call_clock_for_test();
        let relay = DeviceIdentity::generate();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let proof = Announce::new_post_office_with_account(
            &relay,
            &Account::generate(),
            "relay",
            addr.port(),
        );
        node.roster
            .lock()
            .unwrap()
            .update(&proof, addr.ip(), &node.user_id());
        let requests = Arc::new(Mutex::new(Vec::new()));
        let received = requests.clone();
        let server = tokio::spawn(async move {
            loop {
                let (stream, _) = listener.accept().await.unwrap();
                let mut channel = crate::transport::SecureChannel::accept(stream, &relay)
                    .await
                    .unwrap();
                let request = channel.recv().await.unwrap();
                received.lock().unwrap().push(request.clone());
                if request.starts_with(bridge_directory::REQUEST_V8)
                    || request.starts_with(bridge_directory::REQUEST_V7)
                    || request.starts_with(bridge_directory::origin_request_header())
                    || request == bridge_directory::provenance_request()
                    || request == bridge_directory::freshness_request()
                {
                    continue;
                }
                for page in bridge_directory::encode_for_request(&request, &[], None).unwrap() {
                    channel.send(&page).await.unwrap();
                }
            }
        });
        node.refresh_bridge_directory().await;
        let key = (proof.ed25519_pub, proof.x25519_pub);
        let upgrade_at = node.bridge_refresh.lock().await.relays[&key].upgrade_at;
        node.refresh_bridge_directory().await;
        assert_eq!(
            node.bridge_refresh.lock().await.relays[&key].upgrade_at,
            upgrade_at
        );
        assert_eq!(
            *requests.lock().unwrap(),
            vec![
                bridge_directory::registration_request(
                    bridge_directory::REQUEST_V8,
                    &node.identity,
                    &proof.public(),
                    false
                ),
                bridge_directory::registration_request(
                    bridge_directory::REQUEST_V7,
                    &node.identity,
                    &proof.public(),
                    false
                ),
                bridge_directory::origin_request(&node.identity, &proof.public(), false),
                bridge_directory::provenance_request().to_vec(),
                bridge_directory::freshness_request().to_vec(),
                bridge_directory::request().to_vec(),
                bridge_directory::request().to_vec(),
            ]
        );
        server.abort();
    }

    fn directory_client(path: &std::path::Path) -> Arc<Node> {
        let own = DeviceIdentity::generate();
        let account = Account::generate();
        let own_proof = Announce::new_with_account(&own, &account, "client", 1);
        let dummy = Announce::new_with_account(
            &DeviceIdentity::generate(),
            &Account::generate(),
            "dummy",
            1,
        );
        let (node, _, _) = super::super::test_support::node_with_files(path, own, account, &dummy);
        node.configure_privacy(
            path,
            "pw",
            &own_proof,
            Arc::new(crate::discovery::DiscoveryVisibility::default()),
        )
        .unwrap();
        node.set_bridge_discovery_enabled(true);
        node
    }

    #[tokio::test]
    async fn directory_only_devices_exchange_ephemeral_calls_through_pinned_office() {
        let temp = tempfile::tempdir().unwrap();
        let alice_dir = tempfile::tempdir().unwrap();
        let bob_dir = tempfile::tempdir().unwrap();
        let alice = directory_client(alice_dir.path());
        let bob = directory_client(bob_dir.path());
        alice.set_relay_calls_enabled(true);
        bob.set_relay_calls_enabled(true);
        assert!(!alice.relay_call_participation());
        assert!(!bob.relay_call_participation());

        let relay = DeviceIdentity::generate();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let proof = Announce::new_post_office_with_account(
            &relay,
            &Account::generate(),
            "office",
            addr.port(),
        );
        for node in [&alice, &bob] {
            node.roster
                .lock()
                .unwrap()
                .update(&proof, addr.ip(), &node.user_id());
        }
        let (ed, x) = relay.secret_bytes();
        let office = Arc::new(Mutex::new(
            crate::postoffice::PostOffice::open(&temp.path().join("office.log"), "pw", relay)
                .unwrap(),
        ));
        let server = tokio::spawn(
            super::super::postbox::run_federated_relay_accept_loop_with_directory(
                DeviceIdentity::from_secret_bytes(ed, x),
                listener,
                office,
                Arc::new(HashSet::new()),
                crate::postoffice::federation::FederationDirectory::new(),
            ),
        );
        // The first wave still registers ordinary presence during the clock
        // fence. Its V7 result must not suppress V8 on the next eligible wave.
        bob.refresh_bridge_directory().await;
        alice.refresh_bridge_directory().await;
        let legacy = alice.routing_peer(&bob.user_id()).unwrap();
        assert!(!alice.has_relay_call_route(&legacy));
        alice.settle_relay_call_clock_for_test();
        bob.settle_relay_call_clock_for_test();
        bob.refresh_bridge_directory().await;
        alice.refresh_bridge_directory().await;
        let peer = alice.routing_peer(&bob.user_id()).unwrap();
        assert!(!peer.has_direct_route());
        assert!(alice.has_relay_call_route(&peer));
        assert!(
            alice
                .send_call_signal(
                    &bob.user_id(),
                    br#"{"kind":"offer","protocol":"group-voice-1"}"#
                )
                .await
                .is_err()
        );
        let mut inbox = bob.take_call_signal_receiver().unwrap();
        alice
            .send_call_signal(&bob.user_id(), br#"{"kind":"offer"}"#)
            .await
            .unwrap();
        assert!(inbox.try_recv().is_err());
        bob.refresh_bridge_directory().await;
        assert_eq!(
            inbox.try_recv().unwrap(),
            crate::node::ReceivedCallSignal {
                from: alice.user_id(),
                payload: br#"{"kind":"offer"}"#.to_vec()
            }
        );
        let mut answers = alice.take_call_signal_receiver().unwrap();
        bob.send_call_signal(&alice.user_id(), br#"{"kind":"ringing"}"#)
            .await
            .unwrap();
        bob.send_call_signal(&alice.user_id(), br#"{"kind":"answer"}"#)
            .await
            .unwrap();
        alice.refresh_bridge_directory().await;
        assert_eq!(
            answers.try_recv().unwrap().payload,
            br#"{"kind":"ringing"}"#
        );
        assert_eq!(answers.try_recv().unwrap().payload, br#"{"kind":"answer"}"#);
        let mut admission_checks = 0;
        let revoked = alice
            .send_call_signal_if(&bob.user_id(), br#"{"kind":"offer"}"#, |commit| {
                admission_checks += 1;
                if admission_checks == 2 {
                    alice.set_post_office_permissions(true, false);
                }
                commit()
            })
            .await;
        assert!(revoked.is_err());
        assert_eq!(
            admission_checks, 2,
            "withdraw just before the encrypted frame is committed"
        );
        bob.refresh_bridge_directory().await;
        assert!(inbox.try_recv().is_err());
        alice.set_post_office_permissions(true, true);
        alice.settle_relay_call_clock_for_test();
        alice.refresh_bridge_directory().await;
        // Previously advertised LAN listener stopped answering. Keep its port
        // reserved to exercise a stalled handshake without racing port reuse.
        let stale = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = stale.local_addr().unwrap();
        let stale_proof = bob.signed_announce("client", addr.port());
        alice
            .roster
            .lock()
            .unwrap()
            .update(&stale_proof, addr.ip(), &alice.user_id());
        let observed = alice.routing_peer(&bob.user_id()).unwrap();
        assert!(observed.has_direct_route() && alice.has_relay_call_route(&observed));
        alice
            .send_call_signal(&bob.user_id(), br#"{"kind":"bye"}"#)
            .await
            .unwrap();
        bob.refresh_bridge_directory().await;
        assert_eq!(inbox.try_recv().unwrap().payload, br#"{"kind":"bye"}"#);
        drop(stale);
        bob.set_personal_privacy_guarded(Some(&alice.account_id()), true, |commit| commit())
            .await
            .unwrap();
        alice
            .send_call_signal(&bob.user_id(), br#"{"kind":"offer"}"#)
            .await
            .unwrap();
        bob.refresh_bridge_directory().await;
        assert!(
            inbox.try_recv().is_err(),
            "blocked account rang through relay"
        );
        bob.set_post_office_permissions(false, true);
        bob.refresh_bridge_directory().await;
        assert!(
            !bob.relay_call_participation(),
            "receive-only client cannot answer"
        );
        assert!(
            alice
                .send_call_signal(&bob.user_id(), br#"{"kind":"offer"}"#)
                .await
                .is_err(),
            "receive-only lease accepted ringing"
        );
        let wrong = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = wrong.local_addr().unwrap();
        let proof = bob.signed_announce("client", addr.port());
        alice
            .roster
            .lock()
            .unwrap()
            .update(&proof, addr.ip(), &alice.user_id());
        let impostor = tokio::spawn(async move {
            let (socket, _) = wrong.accept().await.unwrap();
            let _ =
                crate::transport::SecureChannel::accept(socket, &DeviceIdentity::generate()).await;
        });
        let error = alice
            .send_call_signal(&bob.user_id(), br#"{"kind":"offer"}"#)
            .await
            .unwrap_err();
        assert!(matches!(
            error,
            NodeError::Session(super::super::session::SessionError::Transport(
                crate::transport::TransportError::UnexpectedPeer
            ))
        ));
        impostor.await.unwrap();
        alice.set_post_office_permissions(false, true);
        assert!(!alice.has_relay_call_route(&peer));
        assert!(
            alice
                .send_call_signal(&bob.user_id(), br#"{"kind":"bye"}"#)
                .await
                .is_err()
        );
        server.abort();
    }

    #[tokio::test]
    async fn directory_renewals_only_wake_delivery_for_usable_changes() {
        use futures_util::FutureExt;
        let temp = tempfile::tempdir().unwrap();
        let node = directory_client(temp.path());
        let member = DeviceIdentity::generate();
        let proof = Announce::new_with_account(&member, &Account::generate(), "member", 1);
        let relay_id = DeviceIdentity::generate();
        let relay_proof =
            Announce::new_post_office_with_account(&relay_id, &Account::generate(), "relay", 47001);
        let relay = {
            let mut roster = node.roster.lock().unwrap();
            roster.update(&relay_proof, Ipv4Addr::LOCALHOST.into(), &node.user_id());
            roster.get(&relay_id.user_id()).unwrap().clone()
        };
        let policy = BridgePolicyStamp::capture(&node);
        let woke = || node.delivery_notify.notified().now_or_never().is_some();
        let receive_woke = || {
            node.post_office_receive_notify
                .notified()
                .now_or_never()
                .is_some()
        };
        woke();
        receive_woke();
        *node.peer_snapshot_hook.lock().unwrap() =
            Some(Box::new(|| panic!("empty reply persisted peers")));
        node.publish_bridge_response(&relay, vec![], None, Instant::now(), &policy)
            .await
            .unwrap();
        assert!(!woke());
        assert!(!receive_woke());
        assert!(node.peer_snapshot_hook.lock().unwrap().take().is_some());
        for (proofs, expected) in [(vec![proof.clone()], true), (vec![proof.clone()], false)] {
            node.publish_bridge_response(&relay, proofs, None, Instant::now(), &policy)
                .await
                .unwrap();
            assert_eq!(woke(), expected);
            assert_eq!(receive_woke(), expected);
        }
        for (port, expected) in [(47003, true), (47003, false), (47004, true)] {
            node.publish_bridge_response(
                &relay,
                vec![relay_proof.clone()],
                Some((relay_id.user_id(), port)),
                Instant::now(),
                &policy,
            )
            .await
            .unwrap();
            assert_eq!(woke(), expected);
        }
        assert!(!receive_woke(), "gateway-only changes keep mailbox scopes");
        // A route that returns after recovery authorization expired is new work.
        node.bridge_dm_pull_peers
            .lock()
            .unwrap()
            .insert(member.user_id(), Instant::now() - DIRECTORY_MEMBERSHIP_TTL);
        node.publish_bridge_response(&relay, vec![proof], None, Instant::now(), &policy)
            .await
            .unwrap();
        assert!(woke());
        assert!(receive_woke());
    }

    #[tokio::test]
    async fn reapplying_enabled_relay_settings_does_not_schedule_network_work() {
        use futures_util::FutureExt;
        let temp = tempfile::tempdir().unwrap();
        let node = directory_client(temp.path());
        node.set_post_office_enabled(true);
        node.set_post_office_permissions(true, true);
        let _ = node.bridge_notify.notified().now_or_never();
        let _ = node.delivery_notify.notified().now_or_never();
        let _ = node.post_office_receive_notify.notified().now_or_never();

        node.set_post_office_permissions(true, true);
        node.set_post_office_enabled(true);
        node.set_bridge_hub_id(None).unwrap();
        node.set_bridge_discovery_enabled(true);
        assert!(node.bridge_notify.notified().now_or_never().is_none());
        assert!(node.delivery_notify.notified().now_or_never().is_none());
        assert!(
            node.post_office_receive_notify
                .notified()
                .now_or_never()
                .is_none()
        );
    }

    #[test]
    fn unavailable_directory_backs_off_and_preserves_negotiated_version_until_probe() {
        let now = Instant::now();
        let endpoint = "127.0.0.1:47479".parse().unwrap();
        let mut state = RelayQueryState {
            endpoint,
            failures: 0,
            retry_at: now,
            version: 2,
            upgrade_at: now + Duration::from_secs(60),
            observation: DirectoryObservation::failed(now, QueryFailure::Unavailable, None),
        };
        for ceiling in [2, 4, 8, 16, 32, 60, 60] {
            state = RelayQueryState::after_failure(
                endpoint,
                Some(&state),
                now,
                QueryFailure::Unavailable,
            );
            assert_eq!(state.version, 2);
            let delay = state.retry_at.duration_since(now);
            assert!(
                (Duration::from_millis(ceiling * 800)..=Duration::from_secs(ceiling))
                    .contains(&delay)
            );
        }
        let later = now + Duration::from_secs(61);
        assert_eq!(
            RelayQueryState::after_failure(
                endpoint,
                Some(&state),
                later,
                QueryFailure::Unavailable
            )
            .version,
            0
        );
        assert_eq!(
            RelayQueryState::after_failure(endpoint, None, later, QueryFailure::Unavailable)
                .failures,
            1
        );
    }

    #[tokio::test(start_paused = true)]
    async fn disabled_directory_parks_until_policy_enables_renewal() {
        use std::{
            future::{Future, poll_fn},
            sync::atomic::AtomicUsize,
        };
        let temp = tempfile::tempdir().unwrap();
        let node = directory_client(temp.path());
        node.set_bridge_discovery_enabled(false);
        let mut worker = Box::pin(node.clone().run_bridge_directory());
        let polls = Arc::new(AtomicUsize::new(0));
        let observed = polls.clone();
        let task = tokio::spawn(poll_fn(move |cx| {
            observed.fetch_add(1, Ordering::Relaxed);
            worker.as_mut().poll(cx)
        }));
        tokio::task::yield_now().await;
        let baseline = polls.load(Ordering::Relaxed);
        assert!(baseline > 0);
        tokio::time::advance(DIRECTORY_REFRESH_INTERVAL * 10).await;
        tokio::task::yield_now().await;
        assert_eq!(polls.load(Ordering::Relaxed), baseline);
        node.set_bridge_discovery_enabled(true);
        tokio::time::timeout(Duration::from_secs(1), async {
            while node.bridge_refresh.lock().await.generation.is_none() {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        })
        .await
        .expect("re-enablement admits the new directory generation");
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
    }

    #[tokio::test]
    async fn tcp_failure_does_not_erase_fresh_routed_presence() {
        let temp = tempfile::tempdir().unwrap();
        let node = directory_client(temp.path());
        let device = DeviceIdentity::generate();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        drop(listener);
        let proof = Announce::new_with_account(&device, &Account::generate(), "Peer", addr.port());
        node.roster
            .lock()
            .unwrap()
            .update_routed(&proof, addr.ip(), &node.user_id());
        assert!(node.privacy_dial(addr, &device.public()).await.is_err());
        let peers = node.roster.lock().unwrap().peers();
        let peer = peers.iter().find(|p| p.public == device.public()).unwrap();
        assert!(
            peer.presence_evidence(Instant::now())
                .iter()
                .any(|e| e.0 == RouteSource::RoutedQuery)
        );
        assert!(!peer.has_lan_route());
    }

    #[tokio::test]
    async fn physical_scope_revokes_bridge_imports_without_changing_bridge_preference() {
        let temp = tempfile::tempdir().unwrap();
        let node = directory_client(temp.path());
        assert!(node.bridge_directory_allowed());
        let member = DeviceIdentity::generate();
        let proof = Announce::new_with_account(&member, &Account::generate(), "remote", 1);
        node.roster.lock().unwrap().update_relayed(
            &proof,
            "127.0.0.1:47475".parse().unwrap(),
            &node.user_id(),
        );
        node.bridge_dm_pull_peers
            .lock()
            .unwrap()
            .insert(member.user_id(), Instant::now());
        let stamp = BridgePolicyStamp::capture(&node);
        node.set_physical_lan_only(true).await;
        assert!(node.physical_lan_only());
        assert!(!node.bridge_directory_allowed());
        assert!(!stamp.current(&node));
        assert!(node.bridge_dm_pull_peers.lock().unwrap().is_empty());
        assert!(node.roster.lock().unwrap().get(&member.user_id()).is_none());
        assert!(node.bridge_discovery_enabled.load(Ordering::Acquire));
        node.set_physical_lan_only(false).await;
        assert!(node.bridge_directory_allowed());
        assert!(
            !stamp.current(&node),
            "scope off/on must not resurrect in-flight introductions"
        );
    }

    #[tokio::test]
    async fn staged_introductions_roll_back_on_cancellation_or_policy_aba() {
        for cancel in [true, false] {
            let temp = tempfile::tempdir().unwrap();
            let node = directory_client(temp.path());
            let relay = DeviceIdentity::generate();
            let relay_proof =
                Announce::new_post_office_with_account(&relay, &Account::generate(), "relay", 1);
            node.roster.lock().unwrap().update(
                &relay_proof,
                "127.0.0.1".parse().unwrap(),
                &node.user_id(),
            );
            let route = node
                .roster
                .lock()
                .unwrap()
                .get(&relay.user_id())
                .unwrap()
                .clone();
            let member = DeviceIdentity::generate();
            let proof = Announce::new_with_account(&member, &Account::generate(), "remote", 1);
            let (started, waiting) = tokio::sync::oneshot::channel();
            let (release, resume) = std::sync::mpsc::channel();
            let resume = Mutex::new(resume);
            *node.peer_snapshot_hook.lock().unwrap() = Some(Box::new(move || {
                let _ = started.send(());
                let _ = resume.lock().unwrap().recv();
            }));
            let client = node.clone();
            let policy = BridgePolicyStamp::capture(&node);
            let expiries = HashMap::from([(
                proof.user_id.clone(),
                bridge_directory::PresenceDeadline {
                    expires_at: Instant::now() + DIRECTORY_MEMBERSHIP_TTL,
                    origin_secs: 15,
                    origin: None,
                    origin_hops: None,
                },
            )]);
            let publish = tokio::spawn(async move {
                client
                    .publish_bridge_response_with_expiry(
                        &route,
                        vec![proof],
                        None,
                        Instant::now(),
                        &policy,
                        expiries,
                    )
                    .await
            });
            tokio::time::timeout(Duration::from_secs(3), waiting)
                .await
                .unwrap()
                .unwrap();
            {
                let roster = node.roster.lock().unwrap();
                let staged = roster.get(&member.user_id()).unwrap();
                assert!(
                    staged.presence_evidence(Instant::now()).is_empty(),
                    "uncommitted directory routes cannot publish presence"
                );
            }
            if cancel {
                publish.abort();
                assert!(publish.await.unwrap_err().is_cancelled());
                release.send(()).unwrap();
            } else {
                node.set_bridge_discovery_enabled(false);
                node.set_bridge_discovery_enabled(true);
                release.send(()).unwrap();
                assert!(
                    publish.await.unwrap().is_none(),
                    "off/on must invalidate an earlier query"
                );
            }
            assert!(node.roster.lock().unwrap().get(&member.user_id()).is_none());
            assert!(
                !node
                    .bridge_dm_pull_peers
                    .lock()
                    .unwrap()
                    .contains_key(&member.user_id())
            );
        }
    }

    #[tokio::test]
    async fn cancelled_reply_preserves_committed_routes_and_original_refresh_times() {
        for same_relay in [false, true] {
            let temp = tempfile::tempdir().unwrap();
            let node = directory_client(temp.path());
            let member = DeviceIdentity::generate();
            let proof = Announce::new_with_account(&member, &Account::generate(), "remote", 1);
            let mut relays = Vec::new();
            for port in [47001, 47002] {
                let identity = DeviceIdentity::generate();
                let announce = Announce::new_post_office_with_account(
                    &identity,
                    &Account::generate(),
                    "relay",
                    port,
                );
                let mut roster = node.roster.lock().unwrap();
                roster.update(&announce, "127.0.0.1".parse().unwrap(), &node.user_id());
                relays.push(roster.get(&identity.user_id()).unwrap().clone());
            }
            let policy = BridgePolicyStamp::capture(&node);
            node.publish_bridge_response(
                &relays[0],
                vec![proof.clone()],
                None,
                Instant::now(),
                &policy,
            )
            .await
            .unwrap();
            // Fill the route cap, including an independent direct route. Staging
            // another relay may evict an old route, which cancellation must restore.
            let before = {
                let mut roster = node.roster.lock().unwrap();
                for port in 47100..47106 {
                    roster.update_relayed(
                        &proof,
                        format!("127.0.0.1:{port}").parse().unwrap(),
                        &node.user_id(),
                    );
                }
                roster.update(&proof, "127.0.0.2".parse().unwrap(), &node.user_id());
                roster.get(&member.user_id()).unwrap().routes.clone()
            };
            let (started, waiting) = tokio::sync::oneshot::channel();
            let (release, resume) = std::sync::mpsc::channel();
            let resume = Mutex::new(resume);
            *node.peer_snapshot_hook.lock().unwrap() = Some(Box::new(move || {
                let _ = started.send(());
                let _ = resume.lock().unwrap().recv();
            }));
            let client = node.clone();
            let relay = relays[usize::from(!same_relay)].clone();
            let publish = tokio::spawn(async move {
                client
                    .publish_bridge_response(&relay, vec![proof], None, Instant::now(), &policy)
                    .await
            });
            tokio::time::timeout(Duration::from_secs(3), waiting)
                .await
                .unwrap()
                .unwrap();
            // A concurrent direct refresh must also survive the rollback.
            node.roster
                .lock()
                .unwrap()
                .mark_authenticated(&member.public(), "127.0.0.2:1".parse().unwrap());
            publish.abort();
            assert!(publish.await.unwrap_err().is_cancelled());
            release.send(()).unwrap();
            let roster = node.roster.lock().unwrap();
            let after = roster
                .get(&member.user_id())
                .expect("earlier committed peer survives");
            for old in before
                .iter()
                .filter(|route| route.source == RouteSource::PostOffice)
            {
                assert!(
                    after.routes.iter().any(|route| route.addr == old.addr
                        && route.source == old.source
                        && route.last_seen == old.last_seen),
                    "prior relay route and timestamp survive cancellation: {}",
                    old.addr
                );
            }
            assert!(after.has_lan_route());
            assert!(
                after
                    .routes
                    .iter()
                    .any(|route| route.source == RouteSource::Lan
                        && route.last_authenticated.is_some()),
                "concurrent direct authentication survives rollback"
            );
            assert!(after.routes.len() <= 8);
            assert!(
                node.bridge_dm_pull_peers
                    .lock()
                    .unwrap()
                    .contains_key(&member.user_id())
            );
        }
    }

    #[tokio::test]
    async fn directory_refresh_reaches_relays_beyond_the_first_eight() {
        let temp = tempfile::tempdir().unwrap();
        let node = directory_client(temp.path());
        let mut servers = Vec::new();
        for index in 0..9 {
            let id = DeviceIdentity::generate();
            let office_account = Account::generate();
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let announce =
                Announce::new_post_office_with_account(&id, &office_account, "relay", addr.port());
            node.roster
                .lock()
                .unwrap()
                .update(&announce, addr.ip(), &node.user_id());
            let (ed, x) = id.secret_bytes();
            let office = Arc::new(Mutex::new(
                crate::postoffice::PostOffice::open(
                    &temp.path().join(format!("relay-{index}")),
                    "pw",
                    id,
                )
                .unwrap(),
            ));
            let directory = crate::postoffice::federation::FederationDirectory::new();
            let member = DeviceIdentity::generate();
            let member_proof =
                Announce::new_with_account(&member, &Account::generate(), "remote", 1);
            directory
                .shared()
                .lock()
                .unwrap()
                .register(&member.public(), Some(&member_proof), true, Instant::now())
                .unwrap();
            servers.push(tokio::spawn(
                super::super::postbox::run_federated_relay_accept_loop_with_directory(
                    DeviceIdentity::from_secret_bytes(ed, x),
                    listener,
                    office,
                    Arc::new(std::collections::HashSet::new()),
                    directory,
                ),
            ));
        }
        // This counts completed authenticated directory queries, not ordinary
        // LAN discoveries, so the ninth relay cannot be silently skipped.
        let count = node.refresh_bridge_directory().await;
        assert_eq!(
            count, 9,
            "all eligible relays must be queried with bounded concurrency"
        );
        let peers = node.roster.lock().unwrap().peers();
        let introduced: Vec<_> = peers
            .iter()
            .filter(|p| {
                !p.post_office && p.routes.iter().any(|r| r.source == RouteSource::PostOffice)
            })
            .collect();
        assert_eq!(introduced.len(), 9);
        for peer in introduced {
            assert!(
                !peer.has_direct_route(),
                "directory introduction is not a recipient route"
            );
            assert!(
                peer.presence_evidence(Instant::now())
                    .iter()
                    .any(|e| e.0 == RouteSource::PostOffice),
                "authenticated loopback directory query retains fresh source evidence"
            );
        }
        for server in servers {
            server.abort();
        }
    }

    #[tokio::test]
    async fn healthy_directory_is_published_while_another_query_stalls() {
        let temp = tempfile::tempdir().unwrap();
        let node = directory_client(temp.path());
        let healthy = DeviceIdentity::generate();
        let slow = DeviceIdentity::generate();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let stalled_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        for (identity, address) in [
            (&healthy, listener.local_addr().unwrap()),
            (&slow, stalled_listener.local_addr().unwrap()),
        ] {
            let proof = Announce::new_post_office_with_account(
                identity,
                &Account::generate(),
                "relay",
                address.port(),
            );
            node.roster
                .lock()
                .unwrap()
                .update(&proof, address.ip(), &node.user_id());
        }
        node.set_bridge_hub_id(Some(&slow.user_id())).unwrap();
        assert_eq!(
            node.post_office_candidates(&node.roster.lock().unwrap())[0].public,
            slow.public(),
            "the stalled query must precede the healthy query"
        );
        let member = DeviceIdentity::generate();
        let proof = Announce::new_with_account(&member, &Account::generate(), "remote", 1);
        let directory = crate::postoffice::federation::FederationDirectory::new();
        directory
            .shared()
            .lock()
            .unwrap()
            .register(&member.public(), Some(&proof), true, Instant::now())
            .unwrap();
        let (ed, x) = healthy.secret_bytes();
        let office = Arc::new(Mutex::new(
            crate::postoffice::PostOffice::open(&temp.path().join("relay"), "pw", healthy).unwrap(),
        ));
        let (served, response_served) = tokio::sync::oneshot::channel();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut channel = crate::transport::SecureChannel::accept(
                stream,
                &DeviceIdentity::from_secret_bytes(ed, x),
            )
            .await
            .unwrap();
            let served = Mutex::new(Some(served));
            channel.set_test_frame_observer(Arc::new(move |sent, _| {
                if sent && let Some(served) = served.lock().unwrap().take() {
                    let _ = served.send(());
                }
            }));
            super::super::postbox::serve_relay_or_bridge_connection(
                channel,
                office,
                Some(directory.shared()),
            )
            .await;
        });
        let release = Arc::new(tokio::sync::Notify::new());
        let resume = release.clone();
        let (accepted, query_accepted) = tokio::sync::oneshot::channel();
        let stalled = tokio::spawn(async move {
            let (stream, _) = stalled_listener.accept().await.unwrap();
            let mut channel = crate::transport::SecureChannel::accept(stream, &slow)
                .await
                .unwrap();
            let request = channel.recv().await.unwrap();
            assert!(bridge_directory::is_request(&request));
            let _ = accepted.send(());
            tokio::select! {
                _ = resume.notified() => {},
                result = channel.recv() => panic!("stalled query ended before release: {result:?}"),
            }
        });
        let client = node.clone();
        let refresh = tokio::spawn(async move { client.refresh_bridge_directory().await });
        // Separate authenticated request/response setup from publication. The
        // publication bound starts only when the healthy response was served.
        let setup = tokio::time::timeout(BRIDGE_TIMEOUT, async {
            let healthy = response_served.await;
            let stalled = query_accepted.await;
            (healthy, stalled)
        })
        .await;
        let published = tokio::time::timeout(Duration::from_secs(3), async {
            while !node
                .bridge_dm_pull_peers
                .lock()
                .unwrap()
                .contains_key(&member.user_id())
            {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await;
        let refresh_pending = !refresh.is_finished();
        let stall_held = !stalled.is_finished();
        release.notify_one();
        refresh.abort();
        let _ = refresh.await;
        server.abort();
        let _ = server.await;
        stalled.abort();
        let _ = stalled.await;
        let (healthy_response, stalled_request) =
            setup.expect("authenticated healthy response and stalled query complete setup");
        healthy_response.expect("healthy response was fully served");
        stalled_request.expect("slow server accepted the directory request");
        assert!(
            stall_held,
            "stalled server must remain held until publication"
        );
        assert!(
            refresh_pending,
            "healthy publication must precede refresh completion"
        );
        assert!(
            published.is_ok(),
            "a stalled relay must not delay a healthy introduction's publication"
        );
    }

    #[tokio::test]
    async fn gateway_port_belongs_only_to_the_direct_directory_endpoint() {
        use crate::postoffice::{federation::FederationDirectory, gateway::GatewayProof};
        for (direct, fallback) in [(false, false), (true, false), (false, true)] {
            let temp = tempfile::tempdir().unwrap();
            let node = directory_client(temp.path());
            let relay = DeviceIdentity::generate();
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let account = Account::generate();
            let proof =
                Announce::new_post_office_with_account(&relay, &account, "relay", addr.port());
            {
                let mut roster = node.roster.lock().unwrap();
                if direct {
                    roster.update(&proof, addr.ip(), &node.user_id());
                } else {
                    roster.update_gateway(&proof, addr.ip(), addr.port(), &node.user_id());
                    if fallback {
                        // Simulate a newer direct announcement while the authenticated
                        // gateway still wins the dial for this same pinned identity.
                        roster.update(&proof, "127.0.0.2".parse().unwrap(), &node.user_id());
                        node.preferred_routes
                            .lock()
                            .unwrap()
                            .insert(relay.user_id(), addr);
                    }
                }
            }
            let requested = node
                .roster
                .lock()
                .unwrap()
                .get(&relay.user_id())
                .unwrap()
                .clone();
            assert_eq!(requested.addr != addr, fallback);
            assert_eq!(node.relay_cost_endpoint(&requested), requested.addr);
            let remote = DeviceIdentity::generate();
            let directory =
                FederationDirectory::with_gateway(Arc::new(Mutex::new(Some(GatewayProof {
                    announce: Announce::new_post_office_with_account(
                        &remote,
                        &Account::generate(),
                        "hub",
                        47479,
                    ),
                    proxy_port: 47477,
                }))));
            let member = DeviceIdentity::generate();
            let member_proof =
                Announce::new_with_account(&member, &Account::generate(), "member", 1);
            directory
                .shared()
                .lock()
                .unwrap()
                .register(&member.public(), Some(&member_proof), true, Instant::now())
                .unwrap();
            let (ed, x) = relay.secret_bytes();
            let office = Arc::new(Mutex::new(
                crate::postoffice::PostOffice::open(&temp.path().join("office"), "pw", relay)
                    .unwrap(),
            ));
            let server = tokio::spawn(
                super::super::postbox::run_federated_relay_accept_loop_with_directory(
                    DeviceIdentity::from_secret_bytes(ed, x),
                    listener,
                    office,
                    Arc::new(std::collections::HashSet::new()),
                    directory,
                ),
            );
            assert_eq!(node.refresh_bridge_directory().await, 1);
            server.abort();
            let _ = server.await;
            let diag = serde_json::to_value(node.relay_diagnostics(&requested)).unwrap();
            assert_eq!(diag["directory"]["requested"], requested.addr.to_string());
            assert_eq!(diag["directory"]["reply_endpoint"], addr.to_string());
            assert_eq!(
                diag["directory"]["ignored_gateway"].as_str(),
                (!direct).then_some("hub")
            );
            assert_eq!(node.relay_cost_endpoint(&requested), addr);
            if !direct {
                let state = node.bridge_refresh.lock().await;
                let entry = &state.relays[&(proof.ed25519_pub, proof.x25519_pub)];
                let expired = serde_json::to_value(
                    entry.snapshot(&requested, Instant::now() + DIRECTORY_MEMBERSHIP_TTL),
                )
                .unwrap();
                assert!(expired["ignored_gateway"].is_null());
                let failed = RelayQueryState::after_failure(
                    requested.addr,
                    Some(entry),
                    Instant::now(),
                    QueryFailure::Unavailable,
                );
                let history =
                    serde_json::to_value(failed.snapshot(&requested, Instant::now())).unwrap();
                assert_eq!(history["reply_endpoint"], addr.to_string());
                assert!(history["ignored_gateway"].is_null());
            }
            {
                let roster = node.roster.lock().unwrap();
                assert!(
                    roster
                        .get(&member.user_id())
                        .unwrap()
                        .routes
                        .iter()
                        .any(|route| route.source == RouteSource::PostOffice && route.addr == addr)
                );
                let hub = roster.get(&remote.user_id());
                assert_eq!(
                    hub.is_some(),
                    direct,
                    "a proxy only forwards its configured port"
                );
                if let Some(hub) = hub {
                    assert_eq!(hub.addr, std::net::SocketAddr::new(addr.ip(), 47477));
                    assert!(!hub.has_direct_route());
                }
            }
            node.set_bridge_discovery_enabled(false);
            node.set_bridge_discovery_enabled(true);
            assert!(
                serde_json::to_value(node.relay_diagnostics(&requested)).unwrap()["directory"]
                    .is_null()
            );
        }
    }

    #[test]
    fn gateway_directory_route_keeps_a_local_site_relay_available() {
        let a = DeviceIdentity::generate();
        let b = DeviceIdentity::generate();
        let (hub, local) = if a.user_id() < b.user_id() {
            (&a, &b)
        } else {
            (&b, &a)
        };
        let account = Account::generate();
        let mut roster = Roster::default();
        let ip = IpAddr::V4(Ipv4Addr::LOCALHOST);
        roster.update(
            &Announce::new_post_office_with_account(local, &account, "local", 47475),
            ip,
            "self",
        );
        roster.update_gateway(
            &Announce::new_post_office_with_account(hub, &account, "hub", 47476),
            ip,
            50000,
            "self",
        );
        let elected = super::super::postbox::elected_post_office(&roster).unwrap();
        assert_eq!(elected.public, hub.public());
        let candidates = super::super::postbox::post_office_candidates(&roster, None);
        assert_eq!(candidates[0].public, local.public());
        assert_eq!(candidates[1].public, hub.public());
        assert!(
            elected
                .routes
                .iter()
                .any(|route| route.addr == elected.addr && route.source == RouteSource::Gateway)
        );
    }
}
