//! Routing hints are not presence. Only fresh discovery or pinned authentication
//! updates the live roster; expired/loaded hints remain private dial candidates.
use super::*;
use crate::discovery::roster::PeerRecord;
use std::{
    collections::HashSet,
    sync::Arc,
    time::{Duration, Instant},
};

#[cfg(test)]
thread_local! {
    pub(super) static FULL_PROOF_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

// Bound this producer's tasks as well as the shared historical socket budget.
const MAX_ACTIVE_PRIVATE_PROBES: usize = 2;
const MAX_PRIVATE_PROBES_PER_ROUND: usize = 8;

enum CachedRoutes<'a> {
    Device(&'a str),
    MissingFrom(&'a HashSet<String>),
    Probe,
    #[cfg(test)]
    AllAddresses,
}

type ProbeIdentity = ([u8; 32], [u8; 32]);
pub(in crate::node) type PrivateProbeRetries =
    super::delivery_retry::RetrySchedule<ProbeIdentity, (u64, u64, Vec<std::net::SocketAddr>)>;

pub(in crate::node) fn private_probe_retries() -> PrivateProbeRetries {
    PrivateProbeRetries::with_failure_ceiling(Duration::from_secs(300))
}

fn private_probe_repair_due(
    current: &PeerRecord,
    candidate: &PeerRecord,
    now: Instant,
) -> Option<Instant> {
    if current.public != candidate.public
        || current.account_id != candidate.account_id
        || current.post_office != candidate.post_office
    {
        return None;
    }
    current
        .direct_discovery_deadline(candidate.addr)
        .and_then(|deadline| deadline.checked_sub(super::transport::HANDSHAKE_TIMEOUT))
        .filter(|due| *due > now)
}

fn finish_private_probe(
    retries: &mut PrivateProbeRetries,
    key: ProbeIdentity,
    token: u64,
    result: Result<(), crate::transport::TransportError>,
    now: Instant,
) {
    match result {
        Ok(()) => retries.complete(&key, token, true, now),
        Err(error) if super::session_pool::local_capacity_busy(&error) => {
            retries.defer(&key, token, Duration::from_secs(5), now);
        }
        Err(_) => retries.complete(&key, token, false, now),
    }
}

impl Node {
    /// Infrastructure classification from a validated full device binding.
    pub fn device_is_post_office(&self, device: &crate::identity::device::PublicIdentity) -> bool {
        self.historical_author(&device.ed25519_pub)
            .is_some_and(|proof| proof.public() == *device && proof.post_office)
    }

    /// A verified account binding for a channel member, including members no longer in
    /// the live roster. Match the full device identity before trusting the stored proof.
    pub fn account_id_for_device(
        &self,
        device: &crate::identity::device::PublicIdentity,
    ) -> Option<String> {
        if *device == self.identity.public() || self.certified_sibling(device) {
            return Some(self.account_id());
        }
        self.historical_author(&device.ed25519_pub)
            .filter(|proof| proof.public() == *device)
            .and_then(|proof| proof.account_id())
    }
    /// Recheck the live channel against current routing and device authority.
    /// This binds an account only. Each caller must still authorize its own operation.
    pub(in crate::node) fn authenticated_peer_account(
        &self,
        ch: &crate::transport::SecureChannel<tokio::net::TcpStream>,
    ) -> Option<String> {
        let public = ch.peer_identity();
        let peer = self.routing_peer(&public.user_id())?;
        if !ch.io_admitted()
            || peer.public != *public
            || peer.post_office
            || !self.personal_peer_allowed(public, ch.peer_announcement())
        {
            return None;
        }
        if let Some(a) = ch.peer_announcement()
            && a.participant_certificate(public)?.account_id() != *peer.account_id.as_ref()?
        {
            return None;
        }
        if peer.account_id.as_deref() == Some(self.account_id().as_str())
            && !self.certified_sibling(public)
        {
            return None;
        }
        peer.account_id
            .filter(|a| self.account_id_for_device(public).as_ref() == Some(a))
    }

    /// Identity resolution has no endpoint requirement. Configured nodes use the
    /// durable signed binding; legacy SDK nodes retain only bounded memory history.
    pub(in crate::node) fn historical_peer_proofs(&self) -> Vec<crate::discovery::Announce> {
        #[cfg(test)]
        FULL_PROOF_READS.with(|count| count.set(count.get() + 1));
        let memory = self
            .roster
            .lock()
            .expect("roster lock not poisoned")
            .historical_announcements();
        let guard = self
            .privacy
            .state
            .read()
            .expect("privacy lock not poisoned");
        if let Some(state) = guard.as_ref() {
            let mut proofs = state.proofs.announcements();
            if !state.policy.invisible() {
                proofs.extend(memory.into_iter().filter(|proof| {
                    proof.account_id().is_none()
                        && state.proofs.by_author(&proof.ed25519_pub).is_none()
                }));
            }
            proofs
        } else {
            memory
        }
    }

    /// Exact lookup in the same identity history used by participant inventories.
    /// Resolving a record confers neither live presence nor routing authority.
    pub(super) fn historical_identity_proof(&self, id: &str) -> Option<crate::discovery::Announce> {
        let state = self
            .privacy
            .state
            .read()
            .expect("privacy lock not poisoned");
        if let Some(state) = state.as_ref() {
            if let Some(proof) = state.proofs.by_id(id) {
                return Some(proof.clone());
            }
            if state.policy.invisible() {
                return None;
            }
        }
        self.roster
            .lock()
            .expect("roster lock not poisoned")
            .historical_by_id(id)
            .filter(|proof| state.is_none() || proof.account_cert.is_none())
            .cloned()
    }

    pub(in crate::node) fn historical_author(
        &self,
        author: &[u8; 32],
    ) -> Option<crate::discovery::Announce> {
        let proof = {
            let state = self
                .privacy
                .state
                .read()
                .expect("privacy lock not poisoned");
            if let Some(state) = state.as_ref() {
                state.proofs.by_author(author).or_else(|| {
                    if state.policy.invisible() {
                        return None;
                    }
                    self.roster
                        .lock()
                        .expect("roster lock not poisoned")
                        .historical_by_author(author)
                        .filter(|p| p.account_id().is_none())
                })
            } else {
                self.roster
                    .lock()
                    .expect("roster lock not poisoned")
                    .historical_by_author(author)
            }
        };
        proof.filter(|p| self.known_account_allowed(&p.public()))
    }

    pub(in crate::node) fn historical_dm_peers(&self) -> Vec<crate::discovery::Announce> {
        self.historical_peer_proofs()
            .into_iter()
            .filter(|proof| self.historical_dm_peer_allowed(proof))
            .collect()
    }

    pub(super) fn historical_dm_peer_allowed(&self, proof: &crate::discovery::Announce) -> bool {
        let peer = proof.public();
        !proof.post_office && peer != self.identity.public() && self.known_account_allowed(&peer)
    }

    #[cfg(test)]
    pub(in crate::node) fn cached_routing_peers(&self) -> Vec<PeerRecord> {
        self.cached_routing_peers_for(CachedRoutes::AllAddresses)
    }

    // These are private candidates, not authorized routes. Release the policy
    // and proof guard before either caller consults current group membership.
    fn cached_routing_candidates(&self, selection: CachedRoutes<'_>) -> Vec<(bool, PeerRecord)> {
        // The pinned dial selects among all verified endpoints. The routing
        // winner and its authority are per device, independent of IP count.
        let (user_id, addresses_per_device) = match selection {
            CachedRoutes::Device(id) => (Some(id), 1),
            CachedRoutes::MissingFrom(_) | CachedRoutes::Probe => (None, 1),
            #[cfg(test)]
            CachedRoutes::AllAddresses => (None, usize::MAX),
        };
        let guard = self
            .privacy
            .state
            .read()
            .expect("privacy lock not poisoned");
        let Some(state) = guard.as_ref() else {
            return Vec::new();
        };
        state
            .routes
            .device_routes_for(user_id)
            .filter(|(public, _)| {
                !matches!(selection, CachedRoutes::MissingFrom(live) if live.contains(&public.user_id()))
            })
            .flat_map(|(public, ips)| {
                ips.iter().take(addresses_per_device).map(move |ip| (public.clone(), *ip))
            })
            .filter_map(|(public, ip)| {
                let proof = state
                    .proofs
                    .by_author(&public.ed25519_pub)
                    .filter(|a| a.public() == public)?;
                let account = proof.account_id()?;
                let account_allowed = !state.policy.invisible()
                    || account == self.account_id()
                    || state.policy.allows(&account);
                Some((
                    account_allowed,
                    PeerRecord {
                        public,
                        addr: std::net::SocketAddr::new(ip, proof.tcp_port),
                        routes: Vec::new(),
                        name: proof.name,
                        post_office: proof.post_office,
                        account_id: Some(account),
                        // Internal compatibility with send helpers, never inserted into
                        // the roster or returned by Runtime::peers as online presence.
                        last_seen: Instant::now() - Duration::from_secs(60),
                    },
                ))
            })
            .collect()
    }

    fn cached_routing_peers_for(&self, selection: CachedRoutes<'_>) -> Vec<PeerRecord> {
        self.cached_routing_candidates(selection)
            .into_iter()
            .filter_map(|(account_allowed, peer)| {
                (account_allowed
                    || match self.group_member(&peer.public) {
                        Ok(member) => member,
                        Err(error) => {
                            log::warn!("routing candidate deferred after storage failure: {error}");
                            return None;
                        }
                    }
                    || self.group_departure_peer(&peer.public))
                .then_some(peer)
            })
            .collect()
    }

    /// Capability maintenance already requires a shared group or departure
    /// for every non-sibling. Resolve live and fallback candidates together.
    pub(in crate::node) fn account_maintenance_peers(
        &self,
    ) -> Result<Vec<PeerRecord>, crate::eventlog::LogError> {
        let live = self
            .roster
            .lock()
            .expect("roster lock not poisoned")
            .peers();
        // Even a live post office shadows an older ordinary route.
        let winners = live.iter().map(|peer| peer.public.user_id()).collect();
        let cached = self.cached_routing_candidates(CachedRoutes::MissingFrom(&winners));
        let account = self.account_id();
        let mut unresolved = std::collections::HashMap::new();
        let mut peers = Vec::with_capacity(live.len() + cached.len());
        for (required, peer) in live.into_iter().map(|peer| (true, peer)).chain(cached) {
            if peer.post_office {
                continue;
            }
            if peer.account_id.as_deref() != Some(account.as_str()) {
                unresolved.insert((peer.public.ed25519_pub, peer.public.x25519_pub), required);
            }
            peers.push(peer);
        }
        if unresolved.is_empty() {
            return Ok(peers);
        }
        let scan = self.visit_shared_group_members(|members| {
            for member in members {
                unresolved.remove(&(member.ed25519_pub, member.x25519_pub));
            }
            unresolved.is_empty()
        });
        // Live and account-allowed routes require a complete decision. An
        // unproven private fallback alone was never an admitted route. Defer
        // it on error without granting a departure from a partial scan.
        let complete = match scan {
            Ok(_) => true,
            Err(error) if unresolved.values().any(|required| *required) => return Err(error),
            Err(_) => {
                log::warn!("cached group routes deferred during account maintenance");
                false
            }
        };
        peers.retain(|peer| {
            !unresolved.contains_key(&(peer.public.ed25519_pub, peer.public.x25519_pub))
                || (complete && self.group_departure_peer(&peer.public))
        });
        Ok(peers)
    }

    pub(in crate::node) fn routing_peers(&self) -> Vec<PeerRecord> {
        let mut peers = self
            .roster
            .lock()
            .expect("roster lock not poisoned")
            .peers();
        self.extend_with_cached_routes(&mut peers);
        peers
    }

    pub(in crate::node) fn extend_with_cached_routes(&self, peers: &mut Vec<PeerRecord>) {
        // Preserve the caller's roster or persisted snapshot winner. A shadowed
        // fallback doesn't need a proof lookup or a shared-group scan.
        let live = peers.iter().map(|peer| peer.public.user_id()).collect();
        peers.extend(self.cached_routing_peers_for(CachedRoutes::MissingFrom(&live)));
    }

    pub(in crate::node) fn routing_peer(&self, user_id: &str) -> Option<PeerRecord> {
        // get() and peers() observe the same roster map without extra expiry
        // filtering. Preserve its existing winner before optional cached routes.
        let live = {
            self.roster
                .lock()
                .expect("roster lock not poisoned")
                .get(user_id)
                .cloned()
        };
        if live.is_some() {
            return live;
        }
        self.cached_routing_peers_for(CachedRoutes::Device(user_id))
            .into_iter()
            .next()
    }

    // A current directory observation makes the device online without
    // making any of its historical IPs fresh direct endpoints.
    #[cfg(test)]
    pub(in crate::node) fn observe_directory_for_test(&self, proof: &crate::discovery::Announce) {
        let relay = "127.0.0.1:9".parse().unwrap();
        let mut roster = self.roster.lock().unwrap();
        assert!(
            roster
                .update_relayed(proof, relay, &self.user_id())
                .accepted()
        );
        roster.set_directory_expiry(
            &proof.user_id,
            relay,
            Instant::now() + Duration::from_secs(15),
            1,
        );
    }

    #[cfg(test)]
    pub(in crate::node) async fn probe_private_routes(self: &Arc<Self>) {
        self.probe_private_routes_with_budget(super::transport::HANDSHAKE_TIMEOUT)
            .await;
    }

    pub(in crate::node) async fn run_private_route_probes(self: Arc<Self>) {
        let mut tick = tokio::time::interval(Duration::from_secs(5));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut network = self.network_changes.subscribe();
        let mut roster = self.subscribe_roster_changes();
        let mut forced = false;
        loop {
            // Cache-only contacts cannot become eligible by waiting. Park
            // until discovery, a route insertion or a network change.
            tick.reset();
            let (active, repair) = self
                .probe_private_routes_round(super::transport::HANDSHAKE_TIMEOUT, forced)
                .await;
            forced = tokio::select! {
                _ = tick.tick(), if active => false,
                _ = self.privacy.route_probe_work.notified(), if !active => false,
                changed = roster.changed(), if !active => {
                    if changed.is_err() { return; }
                    false
                }
                _ = async {
                    match repair {
                        Some(at) => tokio::time::sleep_until(tokio::time::Instant::from_std(at)).await,
                        None => std::future::pending::<()>().await,
                    }
                } => false,
                changed = network.changed() => {
                    if changed.is_err() { return; }
                    true
                },
            };
        }
    }

    #[cfg(test)]
    pub(in crate::node) async fn probe_private_routes_with_budget(
        self: &Arc<Self>,
        budget: Duration,
    ) {
        self.probe_private_routes_round(budget, true).await;
    }

    async fn probe_private_routes_round(
        self: &Arc<Self>,
        budget: Duration,
        forced: bool,
    ) -> (bool, Option<Instant>) {
        #[cfg(test)]
        self.trace_account_client(&self.identity.public(), || {
            "private_route_probe_round".into()
        });
        let mut repair: Option<Instant> = None;
        let retry_snapshot = self.cached_peer_snapshot_async().await.is_err();
        if retry_snapshot {
            log::warn!("verified discovery cache update failed");
        }
        let mut peers = self.cached_routing_peers_for(CachedRoutes::Probe);
        let observed = Instant::now();
        peers.retain(|peer| peer.post_office || self.has_live_presence(&peer.public, observed));
        if peers.is_empty() {
            return (retry_snapshot, None);
        }
        // Advance only launched or deliberately deferred devices. Cancellation
        // must not skip the suffix that this round never examined.
        let cursor_base = self
            .privacy
            .route_probe_cursor
            .load(std::sync::atomic::Ordering::Relaxed);
        let start = cursor_base as usize % peers.len();
        let mut advanced = 0u64;
        let mut first_deferred: Option<(u64, u64)> = None;
        peers.rotate_left(start);
        peers.truncate(MAX_PRIVATE_PROBES_PER_ROUND);
        let mut peers = peers.into_iter();
        let mut reserved = Vec::new();
        // Admit every complete child before spawning. The JoinSet remains owned
        // by this round, including when its unchanged whole-round budget expires.
        let mut probes = tokio::task::JoinSet::new();
        let _ = tokio::time::timeout(budget, async {
            loop {
                while probes.len() < MAX_ACTIVE_PRIVATE_PROBES {
                    let Some(peer) = peers.next() else {
                        break;
                    };
                    if !forced {
                        let due = self
                            .roster
                            .lock()
                            .expect("roster lock")
                            .get(&peer.public.user_id())
                            .and_then(|current| {
                                private_probe_repair_due(current, &peer, Instant::now())
                            });
                        if let Some(due) = due {
                            repair = Some(repair.map_or(due, |previous| previous.min(due)));
                            // Fresh devices consume their fair position too; a
                            // signed prefix must not hide later private peers.
                            self.privacy
                                .route_probe_cursor
                                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            advanced += 1;
                            continue;
                        }
                    }
                    let key = (peer.public.ed25519_pub, peer.public.x25519_pub);
                    let announcement = self
                        .roster
                        .lock()
                        .expect("roster lock")
                        .announcement(&peer.public)
                        .cloned();
                    let mut routes = self.privacy_route_candidates(
                        peer.addr,
                        &peer.public,
                        announcement.as_ref(),
                    );
                    // Affinity ordering is not a changed route set. Ordinary
                    // heartbeats must not reset a failed historical probe.
                    routes.sort_unstable();
                    let all_historical = !routes.is_empty()
                        && routes.iter().all(|address| {
                            self.historical_route_candidate(*address, &peer.public, Instant::now())
                        });
                    let generation = self
                        .privacy
                        .generation
                        .load(std::sync::atomic::Ordering::Acquire);
                    let network = *self.network_changes.borrow();
                    // A rotated, cooled prefix must not queue a child or
                    // consume a launch slot ahead of a fresh suffix.
                    let now = Instant::now();
                    if !forced
                        && !routes.is_empty()
                        && routes.iter().all(|address| {
                            let endpoint = self.peer_endpoint_key(*address, &peer.public);
                            self.sessions.slow_route_paused(&endpoint, network, now)
                                || (self
                                    .sessions
                                    .historical_probe_deferred(&endpoint, network, now)
                                    && (all_historical
                                        || self.historical_route_candidate(
                                            *address,
                                            &peer.public,
                                            now,
                                        )))
                        })
                    {
                        if all_historical {
                            crate::storage::work_summary::activity(
                                crate::storage::work_summary::Activity::HistoricalSkip,
                            );
                        }
                        self.privacy
                            .route_probe_cursor
                            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        advanced += 1;
                        continue;
                    }
                    let reservation = self
                        .privacy
                        .route_probe_retries
                        .lock()
                        .expect("probe retry lock")
                        .reserve(key, (generation, network, routes), Instant::now());
                    let Some((token, _)) = reservation else {
                        // This device retains its retry deadline, so a deferred
                        // prefix must not hide later healthy devices each round.
                        self.privacy
                            .route_probe_cursor
                            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        advanced += 1;
                        continue;
                    };
                    if all_historical && !self.sessions.historical_capacity_available() {
                        self.privacy
                            .route_probe_retries
                            .lock()
                            .expect("probe retry lock")
                            .defer(&key, token, Duration::from_secs(5), Instant::now());
                        let cursor = self
                            .privacy
                            .route_probe_cursor
                            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        first_deferred.get_or_insert((advanced, cursor));
                        advanced += 1;
                        continue;
                    }
                    let Some(work) = self.runtime_work.admit() else {
                        self.privacy
                            .route_probe_retries
                            .lock()
                            .expect("probe retry lock")
                            .forget(&key);
                        return;
                    };
                    let cursor = self
                        .privacy
                        .route_probe_cursor
                        .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let position = (advanced, cursor);
                    advanced += 1;
                    let node = self.clone();
                    reserved.push((key, token));
                    probes.spawn(work.track(async move {
                        let result = node
                            .private_probe_dial(peer.addr, &peer.public, forced)
                            .await
                            .map(|_| ());
                        (key, token, position, result)
                    }));
                }
                match probes.join_next().await {
                    Some(Ok((key, token, position, result))) => {
                        if result
                            .as_ref()
                            .is_err_and(super::session_pool::local_capacity_busy)
                            && first_deferred.is_none_or(|first| position.0 < first.0)
                        {
                            first_deferred = Some(position);
                        }
                        reserved.retain(|entry| *entry != (key, token));
                        finish_private_probe(
                            &mut self
                                .privacy
                                .route_probe_retries
                                .lock()
                                .expect("probe retry lock"),
                            key,
                            token,
                            result,
                            Instant::now(),
                        );
                    }
                    Some(Err(_)) => {}
                    None => break,
                }
            }
        })
        .await;
        // Retire actual socket owners before publishing hints or starting the
        // next round, including whole-round timeout and child cancellation.
        probes.shutdown().await;
        if let Some((_, cursor)) = first_deferred {
            let _ = self.privacy.route_probe_cursor.compare_exchange(
                cursor_base.wrapping_add(advanced),
                cursor,
                std::sync::atomic::Ordering::Relaxed,
                std::sync::atomic::Ordering::Relaxed,
            );
        }
        // A spent round budget is no progress too. These advisory hints never
        // grant presence or retire durable work. Actual socket owners have
        // retired; new/changed routes bypass the old deadline.
        for (key, token) in reserved {
            self.privacy
                .route_probe_retries
                .lock()
                .expect("probe retry lock")
                .complete(&key, token, false, Instant::now());
        }
        if self
            .privacy
            .state
            .read()
            .expect("privacy lock")
            .as_ref()
            .is_some_and(|state| state.routes.prune_due())
            && let Some(work) = self.runtime_work.admit()
        {
            let node = self.clone();
            let _ = work
                .spawn_blocking(move || {
                    let mut guard = node.privacy.state.write().expect("privacy lock");
                    let Some(state) = guard.as_mut() else {
                        return;
                    };
                    let epoch = (
                        node.privacy
                            .generation
                            .load(std::sync::atomic::Ordering::Acquire),
                        *node.network_changes.borrow(),
                    );
                    let own = state.own.account_id();
                    let changed = state
                        .routes
                        .prune_failed(epoch, |public| {
                            let proof = state
                                .proofs
                                .by_author(&public.ed25519_pub)
                                .filter(|a| a.public() == *public)?;
                            let account = proof.account_id()?;
                            Some((
                                proof.tcp_port,
                                own.as_ref() == Some(&account) || state.policy.allows(&account),
                            ))
                        })
                        .unwrap_or_else(|_| {
                            log::warn!("private route cache cleanup failed");
                            false
                        });
                    drop(guard);
                    if changed {
                        node.storage.database().maintenance_waker().notify();
                    }
                })
                .await;
        }
        (true, repair)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transport::TransportError;

    #[tokio::test(start_paused = true)]
    async fn private_route_worker_parks_empty_and_wakes_for_first_cached_endpoint() {
        let dir = tempfile::tempdir().unwrap();
        let node = routing_point_node(dir.path());
        let (round, mut rounds) = tokio::sync::mpsc::unbounded_channel();
        *node.account_client_test_hook.lock().unwrap() = Some(Arc::new(move |_, event| {
            if event == "private_route_probe_round" {
                let _ = round.send(());
            }
        }));
        let worker = tokio::spawn(node.clone().run_private_route_probes());
        rounds.recv().await.unwrap();
        tokio::time::advance(Duration::from_secs(35)).await;
        tokio::task::yield_now().await;
        assert!(rounds.try_recv().is_err());
        let peer = crate::identity::device::DeviceIdentity::generate();
        node.privacy
            .state
            .write()
            .unwrap()
            .as_mut()
            .unwrap()
            .routes
            .record(&peer.public(), "127.0.0.1".parse().unwrap())
            .unwrap();
        tokio::time::timeout(Duration::from_millis(10), rounds.recv())
            .await
            .unwrap()
            .unwrap();
        tokio::time::advance(Duration::from_secs(35)).await;
        tokio::task::yield_now().await;
        assert!(
            rounds.try_recv().is_err(),
            "unknown cached peer must park the worker"
        );
        worker.abort();
        assert!(worker.await.unwrap_err().is_cancelled());
    }

    #[tokio::test]
    async fn offline_contact_blocks_cached_dials_until_new_presence() {
        let dir = tempfile::tempdir().unwrap();
        let node = routing_point_node(dir.path());
        let peer = crate::identity::device::DeviceIdentity::generate();
        let account = crate::identity::account::Account::generate();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let proof =
            crate::discovery::Announce::new_with_account(&peer, &account, "peer", addr.port());
        let public = proof.public();
        {
            let mut guard = node.privacy.state.write().unwrap();
            let state = guard.as_mut().unwrap();
            state.proofs.record(&proof).unwrap();
            state.routes.record(&public, addr.ip()).unwrap();
            state
                .policy
                .grant(
                    &proof.account_id().unwrap(),
                    "peer",
                    super::super::PermissionSource::Manual,
                )
                .unwrap();
        }
        for phase in 0..3 {
            if phase == 1 {
                node.observe_directory_for_test(&proof);
                node.roster.lock().unwrap().set_directory_expiry(
                    &proof.user_id,
                    "127.0.0.1:9".parse().unwrap(),
                    Instant::now(),
                    1,
                );
            } else if phase == 2 {
                node.roster.lock().unwrap().forget(&public);
            }
            assert!(!node.has_live_presence(&public, Instant::now()));
            tokio::time::timeout(Duration::from_secs(1), async {
                node.probe_private_routes_round(Duration::from_secs(1), false)
                    .await;
                assert!(node.private_probe_dial(addr, &public, true).await.is_err());
                assert!(node.privacy_dial(addr, &public).await.is_err());
                assert!(
                    node.privacy_dial_with_admission(
                        addr,
                        &public,
                        super::super::session_pool::AuthenticationAdmission::RecipientDelivery
                    )
                    .await
                    .is_err()
                );
            })
            .await
            .unwrap();
            assert!(
                tokio::time::timeout(Duration::from_millis(50), listener.accept())
                    .await
                    .is_err()
            );
        }
        node.roster
            .lock()
            .unwrap()
            .update(&proof, addr.ip(), &node.user_id());
        assert!(node.has_live_presence(&public, Instant::now()));
        tokio::select! {
            _ = node.privacy_dial(addr,&public) => panic!("expected a new connection"),
            accepted = listener.accept() => { accepted.unwrap(); },
            _ = tokio::time::sleep(Duration::from_secs(2)) => panic!("no recovery"),
        }
    }

    #[tokio::test]
    async fn scheduled_private_probe_prunes_repeated_refusal_but_preserves_identity() {
        let dir = tempfile::tempdir().unwrap();
        let node = routing_point_node(dir.path());
        let peer = crate::identity::device::DeviceIdentity::generate();
        let account = crate::identity::account::Account::generate();
        // A bound, non-listening socket can silently drop SYNs on macOS.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        drop(listener);
        let proof =
            crate::discovery::Announce::new_with_account(&peer, &account, "peer", addr.port());
        {
            let mut guard = node.privacy.state.write().unwrap();
            let state = guard.as_mut().unwrap();
            state.proofs.record(&proof).unwrap();
            state.routes.record(&peer.public(), addr.ip()).unwrap();
            let epoch = (
                node.privacy
                    .generation
                    .load(std::sync::atomic::Ordering::Acquire),
                *node.network_changes.borrow(),
            );
            state
                .routes
                .failed_probe(&peer.public(), addr.ip(), addr.port(), epoch);
        }
        node.observe_directory_for_test(&proof);
        // A slow current route can become historical while still paused.
        // Do not reserve a device retry or consume its second refusal.
        let endpoint = node.peer_endpoint_key(addr, &peer.public());
        let network = *node.network_changes.borrow();
        node.sessions
            .note_slow_route(&endpoint, network, None, Instant::now());
        node.probe_private_routes_round(Duration::from_secs(2), false)
            .await;
        let public = peer.public();
        let generation = node
            .privacy
            .generation
            .load(std::sync::atomic::Ordering::Acquire);
        assert!(
            node.privacy
                .route_probe_retries
                .lock()
                .unwrap()
                .remaining(
                    &(public.ed25519_pub, public.x25519_pub),
                    &(generation, network, vec![addr]),
                    Instant::now()
                )
                .is_none()
        );
        assert!(
            node.privacy
                .state
                .read()
                .unwrap()
                .as_ref()
                .unwrap()
                .routes
                .contains(&public, addr.ip())
        );
        // Clear only the session pool hint. The route owner still holds its
        // first refusal, so a real dial must now reach the pruning threshold.
        node.sessions
            .authentication_succeeded(&public, addr, Duration::from_millis(10));
        // Windows can take over two seconds to refuse a closed loopback port.
        // Let the historical TCP budget expire inside the production round.
        node.probe_private_routes_round(super::super::transport::HANDSHAKE_TIMEOUT, false)
            .await;
        let guard = node.privacy.state.read().unwrap();
        let state = guard.as_ref().unwrap();
        assert!(state.routes.is_empty());
        assert_eq!(state.proofs.account_for(&peer.public()), proof.account_id());
    }

    fn routing_point_node(path: &std::path::Path) -> Arc<Node> {
        use crate::{
            discovery::Announce,
            identity::{account::Account, device::DeviceIdentity},
        };
        let identity = DeviceIdentity::generate();
        let account = Account::generate();
        let proof = Announce::new_with_account(&identity, &account, "owner", 1);
        let (node, _, _) =
            crate::node::test_support::node_with_files(path, identity, account, &proof);
        node.configure_privacy(
            path,
            "pw",
            &node.signed_announce("owner", 1),
            Arc::new(crate::discovery::DiscoveryVisibility::new(true)),
        )
        .unwrap();
        node
    }

    fn routing_point_under_held_guard<G>(
        node: Arc<Node>,
        id: String,
        guard: G,
    ) -> Option<PeerRecord> {
        let (started, start) = std::sync::mpsc::sync_channel(1);
        let (sent, received) = std::sync::mpsc::sync_channel(1);
        let worker = std::thread::spawn(move || {
            started.send(()).unwrap();
            sent.send(node.routing_peer(&id)).unwrap();
        });
        let dispatched = start.recv_timeout(Duration::from_secs(1));
        let observed = received.recv_timeout(Duration::from_millis(250));
        // Always release and join actual work BEFORE an assertion, including
        // the expected RED timeout. No stranded thread can outlive its profile.
        drop(guard);
        let retired = worker.join();
        assert!(retired.is_ok(), "lookup worker panicked");
        assert!(dispatched.is_ok(), "lookup worker was not admitted");
        observed.expect("point lookup must not wait for unrelated routing/authority owners")
    }

    #[test]
    fn periodic_probe_requires_exact_signed_endpoint_and_recovery_budget() {
        use crate::discovery::{Announce, roster::RouteSource};
        use crate::identity::{account::Account, device::DeviceIdentity};
        let identity = DeviceIdentity::generate();
        let account = Account::generate();
        let proof = Announce::new_with_account(&identity, &account, "peer", 47479);
        let mut roster = crate::discovery::Roster::default();
        roster.update(&proof, "127.0.0.1".parse().unwrap(), "owner");
        let signed = roster.get(&proof.user_id).unwrap().clone();
        let now = signed.routes[0].last_seen;
        let due = now + Duration::from_secs(5);
        assert_eq!(private_probe_repair_due(&signed, &signed, now), Some(due));
        assert_eq!(private_probe_repair_due(&signed, &signed, due), None);
        for source in [
            RouteSource::Lan,
            RouteSource::Discovery,
            RouteSource::RoutedQuery,
        ] {
            let mut observation = signed.clone();
            observation.routes[0].source = source;
            assert_eq!(
                private_probe_repair_due(&observation, &signed, now),
                Some(due)
            );
        }
        let mut adaptive = signed.clone();
        adaptive.routes[0].source = RouteSource::RoutedQuery;
        adaptive.routes[0].presence_expires_at = Some(now + Duration::from_secs(45));
        assert_eq!(
            private_probe_repair_due(&adaptive, &signed, now),
            Some(now + Duration::from_secs(35))
        );
        for remaining in [Duration::ZERO, super::super::transport::HANDSHAKE_TIMEOUT] {
            adaptive.routes[0].presence_expires_at = Some(now + remaining);
            assert_eq!(private_probe_repair_due(&adaptive, &signed, now), None);
        }
        for source in [
            RouteSource::Authenticated,
            RouteSource::PostOffice,
            RouteSource::Gateway,
        ] {
            let mut observation = signed.clone();
            observation.routes[0].source = source;
            observation.routes[0].presence_expires_at = Some(now + Duration::from_secs(60));
            assert_eq!(private_probe_repair_due(&observation, &signed, now), None);
        }
        let mut changed = signed.clone();
        changed.addr.set_port(47480);
        assert_eq!(private_probe_repair_due(&signed, &changed, now), None);
        changed = signed.clone();
        let replacement = DeviceIdentity::generate().public();
        changed.public.ed25519_pub = replacement.ed25519_pub;
        assert_eq!(private_probe_repair_due(&signed, &changed, now), None);
        changed = signed.clone();
        changed.public.x25519_pub = replacement.x25519_pub;
        assert_eq!(private_probe_repair_due(&signed, &changed, now), None);
        changed = signed.clone();
        changed.account_id = None;
        assert_eq!(private_probe_repair_due(&signed, &changed, now), None);
        changed = signed.clone();
        changed.post_office = !changed.post_office;
        assert_eq!(private_probe_repair_due(&signed, &changed, now), None);
    }

    #[test]
    fn routing_point_live_winner_does_not_wait_for_unrelated_privacy_owner() {
        use crate::{
            discovery::Announce,
            identity::{account::Account, device::DeviceIdentity},
        };
        let dir = tempfile::tempdir().unwrap();
        let node = routing_point_node(dir.path());
        let proof = Announce::new_with_account(
            &DeviceIdentity::generate(),
            &Account::generate(),
            "live",
            54321,
        );
        node.roster
            .lock()
            .unwrap()
            .update(&proof, "127.0.0.1".parse().unwrap(), &node.user_id());
        let guard = node.privacy.state.write().unwrap();
        let result =
            routing_point_under_held_guard(node.clone(), proof.user_id.clone(), guard).unwrap();
        assert_eq!(result.public, proof.public());
        assert_eq!(result.addr, "127.0.0.1:54321".parse().unwrap());
        assert_eq!(result.name, "live");
    }

    #[test]
    fn routing_point_cached_target_does_not_query_unrelated_group_authority() {
        use crate::{
            discovery::Announce,
            identity::{account::Account, device::DeviceIdentity},
            node::privacy::PermissionSource,
        };
        let dir = tempfile::tempdir().unwrap();
        let node = routing_point_node(dir.path());
        let target = Announce::new_with_account(
            &DeviceIdentity::generate(),
            &Account::generate(),
            "allowed target",
            54321,
        );
        let unrelated = Announce::new_with_account(
            &DeviceIdentity::generate(),
            &Account::generate(),
            "unrelated denied",
            54322,
        );
        {
            let mut guard = node.privacy.state.write().unwrap();
            let state = guard.as_mut().unwrap();
            state.policy.set_invisible(true).unwrap();
            state
                .policy
                .grant(
                    &target.account_id().unwrap(),
                    "target",
                    PermissionSource::Manual,
                )
                .unwrap();
            for proof in [&target, &unrelated] {
                state.proofs.record(proof).unwrap();
                state
                    .routes
                    .record(&proof.public(), "127.0.0.1".parse().unwrap())
                    .unwrap();
            }
        }
        let group = node.channels.lock().unwrap();
        let result =
            routing_point_under_held_guard(node.clone(), target.user_id.clone(), group).unwrap();
        assert_eq!(result.public, target.public());
        assert_eq!(result.addr, "127.0.0.1:54321".parse().unwrap());
        // Releasing the unrelated group owner must not turn this point lookup
        // into cached permission. The target's next lookup checks live policy.
        node.privacy
            .state
            .write()
            .unwrap()
            .as_mut()
            .unwrap()
            .policy
            .revoke(&target.account_id().unwrap())
            .unwrap();
        assert!(
            node.routing_peer(&target.user_id).is_none(),
            "revoked target without shared group authority must remain denied"
        );
        assert!(node.routing_peer(&unrelated.user_id).is_none());
    }

    #[test]
    fn routing_point_preserves_live_precedence_cached_ip_order_and_missing_results() {
        use crate::{
            discovery::Announce,
            identity::{account::Account, device::DeviceIdentity},
        };
        let dir = tempfile::tempdir().unwrap();
        let node = routing_point_node(dir.path());
        let peer = DeviceIdentity::generate();
        let account = Account::generate();
        let cached = Announce::new_with_account(&peer, &account, "cached", 54321);
        {
            let mut guard = node.privacy.state.write().unwrap();
            let state = guard.as_mut().unwrap();
            state.proofs.record(&cached).unwrap();
            for ip in ["127.0.0.2", "127.0.0.1"] {
                state
                    .routes
                    .record(&cached.public(), ip.parse().unwrap())
                    .unwrap();
            }
        }
        let addresses: Vec<_> = node
            .cached_routing_peers()
            .into_iter()
            .filter(|record| record.public == cached.public())
            .map(|record| record.addr)
            .collect();
        assert_eq!(
            addresses,
            vec![
                "127.0.0.2:54321".parse().unwrap(),
                "127.0.0.1:54321".parse().unwrap()
            ]
        );
        let probes = node.cached_routing_peers_for(CachedRoutes::Probe);
        assert_eq!(probes.len(), 1);
        assert_eq!(probes[0].addr, addresses[0]);
        assert_eq!(
            node.privacy_route_candidates(probes[0].addr, &cached.public(), Some(&cached)),
            addresses,
            "one probe must retain all verified dial alternatives"
        );
        assert_eq!(
            node.routing_peer(&cached.user_id).unwrap().addr,
            addresses[0]
        );
        let live = Announce::new_with_account(&peer, &account, "live", 54323);
        node.roster
            .lock()
            .unwrap()
            .update(&live, "127.0.0.3".parse().unwrap(), &node.user_id());
        let actual = node.routing_peer(&cached.user_id).unwrap();
        assert_eq!(actual.addr, "127.0.0.3:54323".parse().unwrap());
        assert_eq!(actual.name, "live");
        node.roster.lock().unwrap().forget(&cached.public());
        assert_eq!(
            node.routing_peer(&cached.user_id).unwrap().addr,
            addresses[0]
        );
        assert!(node.routing_peer("absent device").is_none());
        // Public snapshots continue to exclude historical private dial hints.
        assert!(node.roster.lock().unwrap().peers().is_empty());
    }

    #[test]
    fn private_probe_capacity_defers_without_erasing_peer_failures() {
        let mut retries = private_probe_retries();
        let key = ([1; 32], [2; 32]);
        let routes = (0, 0, vec!["127.0.0.1:47479".parse().unwrap()]);
        let mut now = Instant::now();
        for _ in 0..12 {
            let token = retries.reserve(key, routes.clone(), now).unwrap().0;
            finish_private_probe(
                &mut retries,
                key,
                token,
                Err(TransportError::Noise("dial timed out".into())),
                now,
            );
            now += Duration::from_secs(301);
        }
        let token = retries.reserve(key, routes.clone(), now).unwrap().0;
        finish_private_probe(
            &mut retries,
            key,
            token,
            Err(TransportError::Noise("TCP connection capacity busy".into())),
            now + Duration::from_secs(2),
        );
        assert!(!retries.ready(&key, &routes, now + Duration::from_secs(299)));
        assert!(retries.ready(&key, &routes, now + Duration::from_secs(301)));
        let changed = (1, 1, routes.2.clone());
        assert!(retries.ready(&key, &changed, now));
        let replacement = retries.reserve(key, changed.clone(), now).unwrap().0;
        finish_private_probe(&mut retries, key, token, Ok(()), now);
        assert!(retries.owns(&key, replacement));
        finish_private_probe(
            &mut retries,
            key,
            replacement,
            Err(TransportError::Noise(
                "peer authentication capacity busy".into(),
            )),
            now,
        );
        assert!(!retries.ready(&key, &changed, now + Duration::from_secs(4)));
        assert!(retries.ready(&key, &changed, now + Duration::from_secs(5)));
    }

    #[test]
    fn authenticated_private_probe_clears_pacing_without_delaying_healthy_presence() {
        let mut retries = private_probe_retries();
        let key = ([1; 32], [2; 32]);
        let routes = (0, 0, vec!["127.0.0.1:47479".parse().unwrap()]);
        let now = Instant::now();
        let token = retries.reserve(key, routes.clone(), now).unwrap().0;
        finish_private_probe(&mut retries, key, token, Ok(()), now);
        assert!(retries.ready(&key, &routes, now));
    }
}
