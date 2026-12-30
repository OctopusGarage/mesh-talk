//! Bounded relay reconciliation driven by explicit public trust pins.
#[path = "federation_runtime/live.rs"]
mod live;

use super::federation_config::FederationSeed;
use futures_util::{StreamExt, stream::FuturesUnordered};
use mesh_talk_core::discovery::Roster;
use mesh_talk_core::identity::device::{DeviceIdentity, PublicIdentity};
use mesh_talk_core::postoffice::federation::{
    FederationConnection, FederationDirectory, IndexedRelayEndpoint, IndexedRelayError,
    MAX_MAILBOXES_PER_EXCHANGE,
};
use mesh_talk_core::postoffice::{IndexedPostOffice, network::RelayNetwork};
use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

// Independent operation budgets, not a process-wide socket cap.
const MAX_SEED_PROBES: usize = 8;
const MAX_RELAY_SYNCS: usize = 8;
const MAX_KNOWN_EDGES: usize = 2048;
// Match discovery's bounded routes per identity; aliases do not own workers.
const MAX_EDGE_ROUTES: usize = 8;
const MAX_LOCAL_RETRY_DELAY: Duration = Duration::from_secs(5);
// A five-second registration renewal already refreshes every healthy edge.
const RECENT_EXCHANGE_WINDOW: Duration = Duration::from_secs(6);
type EdgeKey = ([u8; 32], [u8; 32]);

struct EdgeRoute {
    failures: u32,
    retry_at: Instant,
    observed: Instant,
}

// One sample per peer from first dispatch through the next completed exchange.
// Preparation misses consume local backoff even though they are not health failures.
#[derive(Default)]
struct ExchangeTiming {
    first: Option<Instant>,
    rounds: Duration,
    preparation: u64,
    failures: u64,
}

impl ExchangeTiming {
    fn observe(
        &mut self,
        started: Instant,
        finished: Instant,
        result: &Result<usize, IndexedRelayError>,
        last_report: &mut Option<Instant>,
    ) -> Option<(Duration, Duration, u64, u64)> {
        let first = *self.first.get_or_insert(started);
        self.rounds = self.rounds.saturating_add(finished.duration_since(started));
        match result {
            Err(IndexedRelayError::PreparationPending) => {
                self.preparation = self.preparation.saturating_add(1);
                return None;
            }
            Err(_) => {
                self.failures = self.failures.saturating_add(1);
                return None;
            }
            Ok(_) => {}
        }
        let total = finished.duration_since(first);
        let sample = std::mem::take(self);
        if total < Duration::from_secs(2)
            || last_report.is_some_and(|at| finished.duration_since(at) < Duration::from_secs(60))
        {
            return None;
        }
        *last_report = Some(finished);
        Some((total, sample.rounds, sample.preparation, sample.failures))
    }
}

struct Edge {
    timing: ExchangeTiming,
    health: mesh_talk_core::postoffice::diagnostics::FederationSyncHealth,
    peer: PublicIdentity,
    pending: bool,
    active: bool,
    active_addr: Option<SocketAddr>,
    preferred_addr: SocketAddr,
    routes: HashMap<SocketAddr, EdgeRoute>,
    // Only a completed round restores the one expedited retry. The local
    // inventory producer cannot clear failures from other work on this edge.
    waiting_preparation: Option<(u64, Instant)>,
    preparation_misses: u32,
    expedited: bool,
    local_failures: u32,
    continuation_batches: u32,
    last_success: Option<Instant>,
    retry_at: Instant,
    observed: Instant,
}

impl Edge {
    fn observe_route(&mut self, addr: SocketAddr, now: Instant) {
        self.observed = now;
        if let Some(route) = self.routes.get_mut(&addr) {
            route.observed = now;
            return;
        }
        if self.routes.len() >= MAX_EDGE_ROUTES {
            let oldest = self
                .routes
                .iter()
                .filter(|(candidate, _)| {
                    Some(**candidate) != self.active_addr && **candidate != self.preferred_addr
                })
                .min_by_key(|(_, route)| route.observed)
                .map(|(candidate, _)| *candidate)
                .expect("bounded aliases retain an evictable inactive alternative");
            self.routes.remove(&oldest);
        }
        self.routes.insert(
            addr,
            EdgeRoute {
                failures: 0,
                retry_at: now,
                observed: now,
            },
        );
    }

    fn route_ready_at(&self) -> Instant {
        self.routes
            .values()
            .map(|route| route.retry_at)
            .min()
            .unwrap()
    }

    fn ready_at(&self) -> Instant {
        self.route_ready_at().max(self.retry_at)
    }

    fn next_route(&self, now: Instant) -> SocketAddr {
        if self
            .routes
            .get(&self.preferred_addr)
            .is_some_and(|route| route.retry_at <= now)
        {
            return self.preferred_addr;
        }
        self.routes
            .iter()
            .filter(|(_, route)| route.retry_at <= now)
            .min_by_key(|(addr, route)| (route.retry_at, **addr))
            .map(|(addr, _)| *addr)
            .expect("due identity has an eligible route")
    }

    fn route_failed(&mut self, addr: SocketAddr, now: Instant) {
        let route = self
            .routes
            .get_mut(&addr)
            .expect("active route remains installed");
        route.failures = route.failures.saturating_add(1);
        route.retry_at = now + retry_delay(route.failures);
        // An alternate route can progress immediately. Failed routes retain
        // their own existing backoff even when discovery observes them again.
        self.retry_at = now;
    }

    fn route_succeeded(&mut self, addr: SocketAddr, now: Instant) {
        self.preferred_addr = addr;
        let route = self
            .routes
            .get_mut(&addr)
            .expect("active route remains installed");
        route.failures = 0;
        route.retry_at = now;
    }

    fn request_change(&mut self, mail: bool, presence_source: Option<&PublicIdentity>) {
        if mail || presence_source != Some(&self.peer) {
            self.pending = true;
        }
    }

    fn request_fallback(&mut self, now: Instant) {
        if !self.active
            && self
                .last_success
                .is_none_or(|last| now.saturating_duration_since(last) >= RECENT_EXCHANGE_WINDOW)
        {
            self.pending = true;
        }
    }

    fn wait_for_preparation(&mut self, epoch: u64, current: u64, now: Instant) {
        self.pending = true;
        let delay = local_retry_delay(self.preparation_misses);
        self.preparation_misses = self.preparation_misses.saturating_add(1);
        self.retry_at = now + delay;
        self.waiting_preparation = Some((epoch, now + local_retry_delay(0)));
        // The publication may have raced the attempt and its coalesced wake.
        self.preparation_published(current, now);
    }

    fn preparation_published(&mut self, epoch: u64, now: Instant) {
        if let Some((seen, earliest)) = self.waiting_preparation
            && seen != epoch
        {
            self.waiting_preparation = None;
            let due = earliest.max(now);
            if !self.expedited && due < self.retry_at {
                self.expedited = true;
                self.retry_at = due;
            }
        }
    }

    fn failed(&mut self, addr: SocketAddr, error: &IndexedRelayError, now: Instant) {
        self.waiting_preparation = None;
        self.pending = true;
        if error.is_local_retry() {
            // Transport failures already back off per route. Local pressure
            // belongs to the identity across all of its routes.
            let delay = local_retry_delay(self.local_failures);
            self.local_failures = self.local_failures.saturating_add(1);
            self.retry_at = now + delay;
        } else {
            self.route_failed(addr, now);
        }
    }

    fn succeeded(&mut self, count: usize, deferred: bool, now: Instant) {
        self.waiting_preparation = None;
        self.preparation_misses = 0;
        self.expedited = false;
        self.last_success = Some(now);
        if deferred || count == MAX_MAILBOXES_PER_EXCHANGE {
            // Keep the two histories independent until a batch drains. Otherwise
            // alternating local failures and partial rounds restart both delays.
            self.retry_at = now + local_retry_delay(self.continuation_batches);
            self.continuation_batches = self.continuation_batches.saturating_add(1);
            self.pending = true;
        } else {
            self.local_failures = 0;
            self.continuation_batches = 0;
            self.retry_at = now;
        }
    }
}

struct Probe {
    seed: FederationSeed,
    pending: bool,
    active: bool,
    failures: u32,
    retry_at: Instant,
}

fn local_retry_delay(prior_attempts: u32) -> Duration {
    Duration::from_millis(100u64 << prior_attempts.min(6)).min(MAX_LOCAL_RETRY_DELAY)
}

fn jittered_delay(ceiling_secs: u64) -> Duration {
    let max_ms = ceiling_secs * 1000;
    let floor_ms = max_ms * 4 / 5;
    Duration::from_millis(
        floor_ms + uuid::Uuid::new_v4().as_u128() as u64 % (max_ms - floor_ms + 1),
    )
}

fn retry_delay(failures: u32) -> Duration {
    jittered_delay((1u64 << failures.min(6)).min(60))
}

fn observe_edge(edges: &mut HashMap<EdgeKey, Edge>, addr: SocketAddr, peer: PublicIdentity) {
    let key = (peer.ed25519_pub, peer.x25519_pub);
    if let Some(edge) = edges.get_mut(&key) {
        edge.observe_route(addr, Instant::now());
        return;
    }
    if edges.len() >= MAX_KNOWN_EDGES {
        if let Some(oldest) = edges
            .iter()
            .filter(|(_, edge)| !edge.active)
            .min_by_key(|(_, edge)| edge.observed)
            .map(|(key, _)| *key)
        {
            edges.remove(&oldest);
        } else {
            return;
        }
    }
    edges.insert(
        key,
        Edge {
            timing: Default::default(),
            health: Default::default(),
            peer,
            pending: true,
            active: false,
            active_addr: None,
            preferred_addr: addr,
            routes: HashMap::from([(
                addr,
                EdgeRoute {
                    failures: 0,
                    retry_at: Instant::now(),
                    observed: Instant::now(),
                },
            )]),
            waiting_preparation: None,
            preparation_misses: 0,
            expedited: false,
            local_failures: 0,
            continuation_batches: 0,
            last_success: None,
            retry_at: Instant::now(),
            observed: Instant::now(),
        },
    );
}

fn observe_roster(
    roster: &Mutex<Roster>,
    trusted: &HashSet<String>,
    edges: &mut HashMap<EdgeKey, Edge>,
    network_enabled: bool,
) {
    let known = roster
        .lock()
        .expect("roster lock not poisoned")
        .post_offices();
    for peer in known {
        if network_enabled || trusted.contains(&peer.public.user_id()) {
            observe_edge(edges, peer.addr, peer.public);
        }
    }
}

/// Each edge has one coalesced pending bit and at most one active exchange.
/// A slow edge never delays a new generation on another completed edge.
pub(super) async fn run_federation_loop(
    roster: Arc<Mutex<Roster>>,
    seeds: Vec<FederationSeed>,
    identity: DeviceIdentity,
    store: IndexedPostOffice,
    directory: FederationDirectory,
    network: Option<RelayNetwork>,
    endpoint: IndexedRelayEndpoint,
) -> Result<(), IndexedRelayError> {
    run_federation_loop_inner(
        roster,
        seeds,
        identity,
        store,
        directory,
        network,
        endpoint,
        #[cfg(test)]
        None,
    )
    .await
}

#[cfg(test)]
#[derive(Clone, Default)]
struct LoopObservations {
    successful_rounds: Vec<usize>,
    accepted_live: Option<mesh_talk_core::eventlog::EventId>,
    arrivals: usize,
    dirty_turns: usize,
    fallback_turns: usize,
    quiescent_dirty_baseline: Option<usize>,
}

#[cfg(test)]
struct LoopTestControl {
    disable_fallback: bool,
    observations: tokio::sync::watch::Sender<LoopObservations>,
}

// The eighth argument exists only in test builds to observe and disable idle fallback.
#[cfg_attr(test, allow(clippy::too_many_arguments))]
async fn run_federation_loop_inner(
    roster: Arc<Mutex<Roster>>,
    seeds: Vec<FederationSeed>,
    identity: DeviceIdentity,
    store: IndexedPostOffice,
    directory: FederationDirectory,
    network: Option<RelayNetwork>,
    endpoint: IndexedRelayEndpoint,
    #[cfg(test)] control: Option<Arc<LoopTestControl>>,
) -> Result<(), IndexedRelayError> {
    let mut mail = store.subscribe_changes();
    let mut arrivals = store.subscribe_arrivals();
    let mut live = FuturesUnordered::new();
    let mut dispatch = live::Dispatch::default();
    let mut presence = directory.subscribe_changes();
    let mut presence_baseline = *presence.borrow();
    let mut mail_dirty = false;
    let mut routes = roster
        .lock()
        .expect("roster lock not poisoned")
        .subscribe_changes();
    let trusted = seeds
        .iter()
        .filter(|seed| seed.id != identity.user_id())
        .map(|seed| seed.id.clone())
        .collect::<HashSet<_>>();
    let mut probes = seeds
        .into_iter()
        .filter(|seed| trusted.contains(&seed.id))
        .map(|seed| {
            (
                (seed.id.clone(), seed.discovery),
                Probe {
                    seed,
                    pending: true,
                    active: false,
                    failures: 0,
                    retry_at: Instant::now(),
                },
            )
        })
        .collect::<HashMap<_, _>>();
    let mut edges = HashMap::new();
    let mut last_slow_report = None;
    observe_roster(&roster, &trusted, &mut edges, network.is_some());
    let mut idle_connections: HashMap<EdgeKey, (Instant, FederationConnection)> = HashMap::new();
    let mut exchanges = FuturesUnordered::new();
    let mut queries = FuturesUnordered::new();
    let mut edge_cursor = None;
    let mut probe_cursor = None;
    let mut dirty_at = None;
    let mut idle_rounds = 0u32;
    let mut fallback_at = tokio::time::Instant::now() + jittered_delay(5);
    let identity = Arc::new(identity);
    #[cfg(not(test))]
    let fallback_enabled = true;
    #[cfg(test)]
    let fallback_enabled = !control
        .as_ref()
        .is_some_and(|control| control.disable_fallback);
    loop {
        // Snapshot fair due work before spawning. Pending/active state is owned
        // exclusively here; notifications cannot create duplicate workers.
        let now = Instant::now();
        idle_connections.retain(|key, (deadline, _)| *deadline > now && edges.contains_key(key));
        let mut due = edges
            .iter()
            .filter(|(_, edge)| edge.pending && !edge.active && edge.ready_at() <= now)
            .map(|(key, _)| *key)
            .collect::<Vec<_>>();
        due.sort_unstable();
        if let Some(cursor) = edge_cursor {
            let offset = due.partition_point(|key| *key <= cursor);
            due.rotate_left(offset);
        }
        for key in due.into_iter().take(MAX_RELAY_SYNCS - exchanges.len()) {
            edge_cursor = Some(key);
            let edge = edges.get_mut(&key).unwrap();
            edge.pending = false;
            edge.active = true;
            let addr = edge.next_route(now);
            edge.active_addr = Some(addr);
            let peer = edge.peer.clone();
            let identity = identity.clone();
            let endpoint = endpoint.clone();
            let mut connection = idle_connections
                .remove(&key)
                .map(|(_, connection)| connection)
                .unwrap_or_default();
            // A new route takes a slot from the least-lived cached socket when
            // all outbound slots are occupied; mailbox work never waits for idle expiry.
            if idle_connections.len() + exchanges.len() == MAX_RELAY_SYNCS {
                let oldest = *idle_connections
                    .iter()
                    .min_by_key(|(_, (expiry, _))| *expiry)
                    .expect("dispatch has at least one non-active slot")
                    .0;
                idle_connections.remove(&oldest);
            }
            edge.waiting_preparation = None;
            let started = Instant::now();
            exchanges.push(async move {
                let result = endpoint
                    .sync_with_relay_reusing(addr, &identity, &peer, &mut connection)
                    .await;
                (key, addr, result, connection, started)
            });
        }
        let mut due = probes
            .iter()
            .filter(|(_, probe)| probe.pending && !probe.active && probe.retry_at <= now)
            .map(|(key, _)| key.clone())
            .collect::<Vec<_>>();
        due.sort_unstable();
        if let Some(cursor) = &probe_cursor {
            let offset = due.partition_point(|key| key <= cursor);
            due.rotate_left(offset);
        }
        for key in due.into_iter().take(MAX_SEED_PROBES - queries.len()) {
            probe_cursor = Some(key.clone());
            let probe = probes.get_mut(&key).unwrap();
            probe.pending = false;
            probe.active = true;
            let seed = probe.seed.clone();
            queries.push(async move {
                let proof = mesh_talk_core::postoffice::gateway::query_pinned_relay(
                    seed.discovery,
                    &seed.id,
                )
                .await;
                (
                    key,
                    proof.map(|proof| {
                        (
                            SocketAddr::new(seed.discovery.ip(), proof.tcp_port),
                            proof.public(),
                        )
                    }),
                )
            });
        }
        // Publish readiness only after consuming every initial wake and due edge.
        #[cfg(test)]
        if let Some(control) = &control
            && exchanges.is_empty()
            && edges.values().all(|edge| !edge.active && !edge.pending)
            && dirty_at.is_none()
            && !mail.has_changed().unwrap_or(true)
            && !presence.has_changed().unwrap_or(true)
            && !routes.has_changed().unwrap_or(true)
        {
            control.observations.send_if_modified(|observed| {
                if observed.quiescent_dirty_baseline.is_none()
                    && observed.successful_rounds.last() == Some(&0)
                {
                    observed.quiescent_dirty_baseline = Some(observed.dirty_turns);
                    true
                } else {
                    false
                }
            });
        }
        while let Some(job) = dispatch.next_with_return_route(
            &edges,
            |scope| store.has_live_outlet(scope),
            |scope| endpoint.live_participant_hint(scope),
            now,
        ) {
            let endpoint = endpoint.clone();
            let identity = identity.clone();
            live.push(async move {
                let result = tokio::time::timeout(
                    Duration::from_millis(1200),
                    endpoint.offer_live_mail(job.addr, &identity, &job.peer, job.arrival),
                )
                .await;
                (
                    job,
                    matches!(result, Ok(Ok(true))),
                    !matches!(result, Ok(Ok(_))),
                )
            });
        }
        let next_retry = edges
            .values()
            .filter(|edge| edge.pending && !edge.active && edge.ready_at() > now)
            .map(Edge::ready_at)
            .chain(
                probes
                    .values()
                    .filter(|probe| probe.pending && !probe.active && probe.retry_at > now)
                    .map(|probe| probe.retry_at),
            )
            .chain(idle_connections.values().map(|(deadline, _)| *deadline))
            .chain(dispatch.deadline())
            .min();
        let retry_at = next_retry.map(|next| {
            tokio::time::Instant::now() + next.saturating_duration_since(Instant::now())
        });
        tokio::select! {
            result = arrivals.recv(), if dispatch.has_room() => {
                if let Ok(arrival) = result {
                    dispatch.enqueue(arrival);
                    #[cfg(test)]
                    if let Some(control) = &control {
                        control.observations.send_modify(|o| o.arrivals += 1);
                    }
                }
            }
            Some((job, accepted, failed)) = live.next(), if !live.is_empty() => {
                #[cfg(test)]
                if accepted && let Some(control) = &control {
                    control.observations.send_modify(|o| o.accepted_live = Some(job.arrival.id));
                }
                dispatch.finish(job, accepted, failed, Instant::now());
            }
            result = exchanges.next(), if !exchanges.is_empty() => {
                let Some((key, addr, result, connection, started)) = result else { return Ok(()); };
                let edge = edges.get_mut(&key).expect("active edge remains installed");
                edge.active = false;
                edge.active_addr = None;
                if let Some((total, rounds, preparation, failures)) =
                    edge.timing.observe(started, Instant::now(), &result, &mut last_slow_report)
                {
                    log::info!(target: mesh_talk_core::postoffice::diagnostics::HEALTH_TARGET,
                        "operation=federation_latency state=completed total_ms={} rounds_ms={} between_ms={} preparation_pending={preparation} failures={failures} local_pending={} expedited={}",
                        total.as_millis(), rounds.as_millis(), total.saturating_sub(rounds).as_millis(), edge.preparation_misses, u8::from(edge.expedited));
                }
                edge.health.observe(&result);
                match result {
                    Ok(count) => {
                        let deferred = connection.deferred_mailboxes();
                        if let Some(deadline) = connection.idle_deadline() {
                            idle_connections.insert(key, (deadline, connection));
                        }
                        edge.route_succeeded(addr, Instant::now());
                        edge.succeeded(count, deferred, Instant::now());
                        #[cfg(test)]
                        if let Some(control) = &control {
                            control.observations.send_modify(|observed| {
                                assert!(observed.successful_rounds.len() < 32, "bounded federation round observation capacity exceeded");
                                observed.successful_rounds.push(count);
                            });
                        }
                    }
                    Err(error) => {
                        if store.requires_reopen() { return Err(error); }
                        log::debug!("federation sync at {addr}: {error}");
                        let now = Instant::now();
                        if let Some(epoch) = connection.local_preparation_wait() {
                            edge.wait_for_preparation(epoch, store.preparation_epoch(), now);
                            if let Some(deadline) = connection.idle_deadline().filter(|d| *d > now) {
                                idle_connections.insert(key, (deadline, connection));
                            }
                        } else {
                            edge.failed(addr, &error, now);
                        }
                    }
                }
            }
            result = queries.next(), if !queries.is_empty() => {
                let Some((key, result)) = result else { return Ok(()); };
                let probe = probes.get_mut(&key).unwrap();
                probe.active = false;
                match result {
                    Some((addr, peer)) => {
                        probe.failures = 0;
                        probe.retry_at = Instant::now();
                        observe_edge(&mut edges, addr, peer);
                    }
                    None => {
                        probe.failures = probe.failures.saturating_add(1);
                        probe.retry_at = Instant::now() + retry_delay(probe.failures);
                        probe.pending = true;
                    }
                }
            }
            _ = mail.changed() => {
                mail_dirty = true;
                dirty_at.get_or_insert_with(|| tokio::time::Instant::now() + Duration::from_millis(100));
            }
            _ = presence.changed() => {
                dirty_at.get_or_insert_with(|| tokio::time::Instant::now() + Duration::from_millis(100));
            }
            _ = routes.changed() => { observe_roster(&roster, &trusted, &mut edges, network.is_some()); }
            _ = tokio::time::sleep_until(dirty_at.unwrap_or_else(tokio::time::Instant::now)), if dirty_at.is_some() => {
                dirty_at = None;
                #[cfg(test)]
                if let Some(control) = &control {
                    control.observations.send_modify(|observed| observed.dirty_turns += 1);
                }
                idle_rounds = 0;
                // A new presence registration must shorten an old idle timer,
                // otherwise its first propagated lease could expire before renewal.
                fallback_at = fallback_at.min(tokio::time::Instant::now() + jittered_delay(5));
                let generation = *presence.borrow_and_update();
                let source = directory.sole_import_source(presence_baseline, generation);
                let epoch = store.preparation_epoch();
                let now = Instant::now();
                for edge in edges.values_mut() {
                    edge.preparation_published(epoch, now);
                    edge.request_change(mail_dirty, source.as_ref());
                }
                presence_baseline = generation;
                mail_dirty = false;
            }
            _ = tokio::time::sleep_until(retry_at.unwrap_or_else(tokio::time::Instant::now)), if retry_at.is_some() => {}
            _ = tokio::time::sleep_until(fallback_at), if fallback_enabled => {
                #[cfg(test)]
                if let Some(control) = &control {
                    control.observations.send_modify(|observed| observed.fallback_turns += 1);
                }
                for edge in edges.values_mut() { edge.request_fallback(Instant::now()); }
                for probe in probes.values_mut() { probe.pending = true; }
                let ceiling = if directory.has_live_presence() { 5 } else { 5u64.saturating_mul(1u64 << idle_rounds.min(4)).min(60) };
                fallback_at = tokio::time::Instant::now() + jittered_delay(ceiling);
                idle_rounds = idle_rounds.saturating_add(1);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mesh_talk_core::{
        eventlog::sync::network::NetworkSyncStore,
        postoffice::{PostOffice, federation::IndexedRelayTrust},
        storage::profile::ProfileStorageLease,
    };
    async fn run_federation_loop(
        roster: Arc<Mutex<Roster>>,
        seeds: Vec<FederationSeed>,
        identity: DeviceIdentity,
        store: IndexedPostOffice,
        directory: FederationDirectory,
        network: Option<RelayNetwork>,
    ) {
        run_federation_loop_with_control(roster, seeds, identity, store, directory, network, None)
            .await;
    }
    async fn run_federation_loop_with_control(
        roster: Arc<Mutex<Roster>>,
        seeds: Vec<FederationSeed>,
        identity: DeviceIdentity,
        store: IndexedPostOffice,
        directory: FederationDirectory,
        network: Option<RelayNetwork>,
        control: Option<Arc<LoopTestControl>>,
    ) {
        let trust = network.clone().map(IndexedRelayTrust::Network).or_else(|| {
            Some(IndexedRelayTrust::Pinned(Arc::new(
                seeds.iter().map(|s| s.id.clone()).collect(),
            )))
        });
        let endpoint = IndexedRelayEndpoint::new(store.clone(), Some(directory.clone()), trust);
        let (_stop, rx) = tokio::sync::watch::channel(false);
        tokio::select! {
            result=super::run_federation_loop_inner(roster,seeds,identity,store.clone(),directory,network,endpoint,control)=>{result.unwrap();}
            result=store.run_maintenance(rx)=>{result.unwrap();}
        }
    }
    use mesh_talk_core::discovery::Announce;
    use tokio::net::{TcpListener, UdpSocket};

    fn local_store(temp: &tempfile::TempDir) -> IndexedPostOffice {
        IndexedPostOffice::open_with_lease(
            ProfileStorageLease::acquire(temp.path()).unwrap(),
            &temp.path().join("relay.log"),
            "pw",
            DeviceIdentity::generate(),
        )
        .unwrap()
    }

    #[test]
    fn slow_exchange_separates_preparation_and_retry_gaps_and_resets_even_when_suppressed() {
        let mut timing = ExchangeTiming::default();
        let mut other = ExchangeTiming::default();
        let mut last = None;
        let at = Instant::now();
        let ms = Duration::from_millis;
        let pending = Err(IndexedRelayError::PreparationPending);
        let failed = Err(IndexedRelayError::UnsupportedVersion);
        assert_eq!(timing.observe(at, at + ms(10), &pending, &mut last), None);
        assert_eq!(
            timing.observe(at + ms(110), at + ms(200), &failed, &mut last),
            None
        );
        assert_eq!(
            timing.observe(at + ms(1900), at + ms(2000), &Ok(0), &mut last),
            Some((ms(2000), ms(200), 1, 1))
        );
        assert_eq!(other.observe(at, at + ms(3000), &Ok(1), &mut last), None);
        assert_eq!(
            other.observe(at + ms(61000), at + ms(61999), &Ok(1), &mut last),
            None
        );
        assert_eq!(
            timing.observe(at + ms(62000), at + ms(65000), &Ok(1), &mut last),
            Some((ms(3000), ms(3000), 0, 0))
        );
    }

    #[test]
    fn relay_route_aliases_share_one_exact_identity_schedule() {
        let peer = DeviceIdentity::generate().public();
        let mut edges = HashMap::new();
        observe_edge(&mut edges, "127.0.0.1:47479".parse().unwrap(), peer.clone());
        observe_edge(&mut edges, "127.0.0.2:47479".parse().unwrap(), peer.clone());
        assert_eq!(
            edges.len(),
            1,
            "LAN and routed aliases must share one pending/active reconciliation owner"
        );

        let mut changed_key = peer;
        changed_key.x25519_pub = DeviceIdentity::generate().public().x25519_pub;
        observe_edge(&mut edges, "127.0.0.1:47479".parse().unwrap(), changed_key);
        assert_eq!(edges.len(), 2, "coalescing must bind both full public keys");
    }

    #[test]
    fn preparation_churn_does_not_erase_pressure_or_spin() {
        use mesh_talk_core::eventlog::LogError;
        let addr = "127.0.0.1:47479".parse().unwrap();
        let mut edges = HashMap::new();
        observe_edge(&mut edges, addr, DeviceIdentity::generate().public());
        let edge = edges.values_mut().next().unwrap();
        let mut now = Instant::now();
        for (i, delay) in [100, 200, 400, 800, 1600, 3200, 5000, 5000]
            .into_iter()
            .enumerate()
        {
            edge.failed(addr, &IndexedRelayError::Store(LogError::StaleCursor), now);
            assert_eq!(
                edge.ready_at(),
                now + Duration::from_millis(delay),
                "round {i}"
            );
            now = edge.ready_at();
            edge.wait_for_preparation(i as u64, i as u64 + 1, now);
            now = edge.ready_at();
        }
        edge.succeeded(0, false, now);
        for i in 0..131 {
            edge.wait_for_preparation(i, i, now);
            edge.preparation_published(i + 1, now);
            let delay = [100, 100, 400, 800, 1600, 3200]
                .get(i as usize)
                .copied()
                .unwrap_or(5000);
            assert_eq!(edge.ready_at(), now + Duration::from_millis(delay));
            now = edge.ready_at();
        }
    }

    #[test]
    fn committed_preparation_releases_only_its_own_wait() {
        let addr = "127.0.0.1:47479".parse().unwrap();
        let mut edges = HashMap::new();
        observe_edge(&mut edges, addr, DeviceIdentity::generate().public());
        let edge = edges.values_mut().next().unwrap();
        let mut now = Instant::now();
        for _ in 0..7 {
            now = edge.ready_at().max(now);
            edge.wait_for_preparation(7, 7, now);
        }
        let held = now + Duration::from_secs(5);
        edge.request_change(true, None);
        edge.preparation_published(7, now);
        assert_eq!(edge.ready_at(), held);
        now += Duration::from_millis(150);
        edge.preparation_published(8, now);
        assert_eq!(edge.ready_at(), now);
        assert!(edge.pending);
        edge.failed(
            addr,
            &IndexedRelayError::Store(mesh_talk_core::eventlog::LogError::RelayCapacityUnavailable),
            now,
        );
        edge.preparation_published(9, now);
        assert_eq!(edge.ready_at(), now + Duration::from_millis(100));
        edge.succeeded(MAX_MAILBOXES_PER_EXCHANGE, false, now);
        edge.preparation_published(10, now);
        assert_eq!(edge.ready_at(), now + Duration::from_millis(100));
    }

    #[test]
    fn route_failures_do_not_inflate_local_federation_backoff() {
        let peer = DeviceIdentity::generate().public();
        let first = "127.0.0.1:47479".parse().unwrap();
        let alternate = "127.0.0.2:47479".parse().unwrap();
        let mut edges = HashMap::new();
        observe_edge(&mut edges, first, peer.clone());
        observe_edge(&mut edges, alternate, peer);
        let edge = edges.values_mut().next().unwrap();
        let mut now = Instant::now();
        edge.failed(first, &IndexedRelayError::Protocol("closed".into()), now);
        let route_deadline = edge.routes[&first].retry_at;
        assert!(route_deadline > now);
        assert_eq!(edge.next_route(now), alternate);
        for millis in [100, 200, 400, 800, 1600, 3200, 5000, 5000] {
            edge.pending = false;
            edge.failed(alternate, &IndexedRelayError::PreparationPending, now);
            assert!(edge.pending);
            assert_eq!(edge.ready_at(), now + Duration::from_millis(millis));
            assert_eq!(edge.routes[&first].retry_at, route_deadline);
            now = edge.ready_at();
        }
        edge.succeeded(0, false, now);
        edge.failed(alternate, &IndexedRelayError::PreparationPending, now);
        assert_eq!(edge.ready_at(), now + Duration::from_millis(100));
    }

    #[test]
    fn failed_alias_retains_backoff_and_successful_alternate_stays_preferred() {
        let peer = DeviceIdentity::generate().public();
        let first = "127.0.0.1:47479".parse().unwrap();
        let alternate = "127.0.0.2:47479".parse().unwrap();
        let mut edges = HashMap::new();
        observe_edge(&mut edges, first, peer.clone());
        observe_edge(&mut edges, alternate, peer.clone());
        let edge = edges.get_mut(&(peer.ed25519_pub, peer.x25519_pub)).unwrap();
        let now = Instant::now();
        assert_eq!(edge.next_route(now), first);
        edge.route_failed(first, now);
        let failed_retry = edge.routes[&first].retry_at;
        assert!(failed_retry > now);
        assert!(
            edge.ready_at() <= now,
            "a healthy alternate must not wait for the failed route"
        );
        assert_eq!(edge.next_route(now), alternate);
        edge.observe_route(first, now);
        assert_eq!(
            edge.routes[&first].retry_at, failed_retry,
            "discovery cannot erase route failure backoff"
        );
        edge.route_succeeded(alternate, now);
        edge.succeeded(0, false, now);
        assert_eq!(
            edge.next_route(failed_retry),
            alternate,
            "a recovered alias must not displace the proven route"
        );

        edge.pending = true; // A mail wake received while the worker is active.
        edge.succeeded(0, false, now);
        assert!(edge.pending, "completion must retain a newer mail wake");
    }

    #[test]
    fn live_renewals_satisfy_fallback_while_explicit_changes_and_repair_remain_due() {
        let peer = DeviceIdentity::generate().public();
        let addr = "127.0.0.1:47479".parse().unwrap();
        let mut edges = HashMap::new();
        observe_edge(&mut edges, addr, peer.clone());
        let edge = edges.get_mut(&(peer.ed25519_pub, peer.x25519_pub)).unwrap();
        let now = Instant::now();
        edge.pending = false;
        edge.active = true;
        edge.request_fallback(now);
        assert!(
            !edge.pending,
            "a timer during an exchange cannot queue a duplicate"
        );
        edge.active = false;
        edge.succeeded(0, false, now);
        edge.request_fallback(now + Duration::from_secs(5));
        assert!(
            !edge.pending,
            "a recent renewal already reconciled this edge"
        );
        edge.request_change(false, Some(&peer));
        assert!(!edge.pending, "do not echo a lease back to its source");
        edge.request_change(false, Some(&DeviceIdentity::generate().public()));
        assert!(
            edge.pending,
            "other relays must receive that lease immediately"
        );
        edge.pending = false;
        edge.request_change(true, Some(&peer));
        assert!(edge.pending, "new mail must still reach the lease source");
        edge.request_fallback(now + Duration::from_secs(5));
        assert!(edge.pending);
        edge.pending = false;
        edge.request_fallback(now + RECENT_EXCHANGE_WINDOW);
        assert!(
            edge.pending,
            "a quiet edge must regain fallback eligibility"
        );
    }

    #[test]
    fn bounded_alias_churn_preserves_active_route_and_continuation_deadline() {
        let peer = DeviceIdentity::generate().public();
        let first = "127.0.0.1:47479".parse().unwrap();
        let mut edges = HashMap::new();
        observe_edge(&mut edges, first, peer.clone());
        let edge = edges.get_mut(&(peer.ed25519_pub, peer.x25519_pub)).unwrap();
        let now = Instant::now();
        let active = "127.0.0.2:47479".parse().unwrap();
        edge.observe_route(active, now);
        edge.active = true;
        edge.active_addr = Some(active);
        edge.succeeded(MAX_MAILBOXES_PER_EXCHANGE, false, now);
        let continuation = edge.retry_at;
        for port in 48000..48032 {
            edge.observe_route(SocketAddr::from(([127, 0, 0, 1], port)), now);
            assert!(edge.routes.len() <= MAX_EDGE_ROUTES);
            assert!(edge.routes.contains_key(&first));
            assert!(edge.routes.contains_key(&active));
            assert_eq!(
                edge.retry_at, continuation,
                "aliases must not bypass full-batch pacing"
            );
        }
        assert_eq!(edge.ready_at(), continuation);
    }

    #[tokio::test]
    async fn new_route_alias_cannot_overlap_an_active_identity_exchange() {
        let temp = tempfile::tempdir().unwrap();
        let identity = DeviceIdentity::generate();
        let self_id = identity.user_id();
        let peer = DeviceIdentity::generate();
        let first = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let alternate = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let first_addr = first.local_addr().unwrap();
        let alternate_addr = alternate.local_addr().unwrap();
        let query_sink = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let roster = Arc::new(Mutex::new(Roster::default()));
        roster.lock().unwrap().update(
            &Announce::new_post_office(&peer, "relay", first_addr.port()),
            first_addr.ip(),
            &self_id,
        );
        let runner = tokio::spawn(run_federation_loop(
            roster.clone(),
            vec![FederationSeed {
                id: peer.user_id(),
                discovery: query_sink.local_addr().unwrap(),
            }],
            identity,
            local_store(&temp),
            FederationDirectory::new(),
            None,
        ));
        // Keep the real first TCP/Noise attempt active while discovery publishes
        // a second endpoint for the same exact relay identity.
        // Cold inventory preparation runs before the first connection. Give
        // setup its own budget; overlap and failover retain their deadlines below.
        let held = tokio::time::timeout(Duration::from_secs(30), first.accept())
            .await
            .unwrap()
            .unwrap();
        roster.lock().unwrap().update(
            &Announce::new_post_office(&peer, "relay", alternate_addr.port()),
            alternate_addr.ip(),
            &self_id,
        );
        let overlapping =
            tokio::time::timeout(Duration::from_millis(200), alternate.accept()).await;
        // Closing the stalled route must make its known alternate eligible
        // without waiting for the failed address's retry or idle fallback.
        drop(held);
        let failover = tokio::time::timeout(Duration::from_secs(2), alternate.accept()).await;
        runner.abort();
        let _ = runner.await;
        assert!(
            overlapping.is_err(),
            "a discovery alias must not start a second exchange for an active relay identity"
        );
        assert!(
            failover.is_ok(),
            "a failed active route must release the identity for a healthy alternate"
        );
    }

    #[test]
    fn full_batch_continuation_backs_off_without_delaying_a_drained_edge() {
        let now = Instant::now();
        let mut edges = HashMap::new();
        let saturated = DeviceIdentity::generate().public();
        let healthy = DeviceIdentity::generate().public();
        let saturated_addr = "127.0.0.1:47479".parse().unwrap();
        let healthy_addr = "127.0.0.1:47480".parse().unwrap();
        observe_edge(&mut edges, saturated_addr, saturated.clone());
        observe_edge(&mut edges, healthy_addr, healthy.clone());
        let saturated = edges
            .get_mut(&(saturated.ed25519_pub, saturated.x25519_pub))
            .unwrap();
        let mut completed_at = now;
        for delay_ms in [100, 200, 400, 800, 1600, 3200, 5000, 5000] {
            saturated.pending = false; // The exchange consumes the pending turn.
            saturated.succeeded(MAX_MAILBOXES_PER_EXCHANGE, false, completed_at);
            assert!(saturated.pending);
            assert_eq!(
                saturated.retry_at.duration_since(completed_at),
                Duration::from_millis(delay_ms),
                "a full batch alone must not authorize an immediate endless continuation"
            );
            // Mail accepted by this same exchange publishes a dirty wake. Merely
            // making it pending again must not erase its continuation deadline.
            saturated.pending = true;
            completed_at = saturated.retry_at;
        }
        let saturated_retry = saturated.retry_at;
        let healthy = edges
            .get_mut(&(healthy.ed25519_pub, healthy.x25519_pub))
            .unwrap();
        healthy.pending = false;
        healthy.succeeded(0, false, now);
        healthy.pending = true; // New mail after an idle complete exchange.
        assert!(healthy.retry_at <= now);
        assert!(saturated_retry > now);
    }

    #[test]
    fn deferred_mailboxes_share_full_batch_backoff_until_drained() {
        let peer = DeviceIdentity::generate().public();
        let mut edges = HashMap::new();
        observe_edge(&mut edges, "127.0.0.1:47479".parse().unwrap(), peer.clone());
        let edge = edges.get_mut(&(peer.ed25519_pub, peer.x25519_pub)).unwrap();
        let mut now = Instant::now();
        for (count, deferred, delay) in [
            (1, true, 100),
            (MAX_MAILBOXES_PER_EXCHANGE, false, 200),
            (2, true, 400),
            (1, false, 0),
        ] {
            edge.pending = false;
            edge.succeeded(count, deferred, now);
            assert_eq!(edge.pending, delay != 0);
            assert_eq!(edge.retry_at, now + Duration::from_millis(delay));
            now = edge.retry_at;
        }
    }

    #[test]
    fn local_failures_and_unfinished_batches_keep_independent_backoff_until_drained() {
        use mesh_talk_core::eventlog::LogError;

        let mut edges = HashMap::new();
        let addr = "127.0.0.1:47479".parse().unwrap();
        let peer = DeviceIdentity::generate().public();
        let healthy = DeviceIdentity::generate().public();
        let key = (peer.ed25519_pub, peer.x25519_pub);
        let healthy_key = (healthy.ed25519_pub, healthy.x25519_pub);
        observe_edge(&mut edges, addr, peer);
        observe_edge(&mut edges, "127.0.0.1:47480".parse().unwrap(), healthy);
        let mut now = Instant::now();
        for (i, millis) in [100, 200, 400, 800, 1600, 3200, 5000, 5000]
            .into_iter()
            .enumerate()
        {
            let edge = edges.get_mut(&key).unwrap();
            let (failure, count, deferred) = if i % 2 == 0 {
                (LogError::StaleCursor, MAX_MAILBOXES_PER_EXCHANGE, false)
            } else {
                (LogError::RelayCapacityUnavailable, 1, true)
            };
            edge.pending = false;
            edge.failed(addr, &IndexedRelayError::Store(failure), now);
            assert!(edge.pending);
            assert_eq!(edge.ready_at(), now + Duration::from_millis(millis));
            now = edge.ready_at();

            edge.pending = false;
            edge.succeeded(count, deferred, now);
            assert!(edge.pending);
            edge.request_change(true, None);
            assert_eq!(edge.ready_at(), now + Duration::from_millis(millis));
            let retry = edge.ready_at();
            let other = edges.get_mut(&healthy_key).unwrap();
            other.pending = false;
            other.succeeded(0, false, now);
            other.request_change(true, None);
            assert!(other.pending && other.ready_at() <= now);
            now = retry;
        }

        let edge = edges.get_mut(&key).unwrap();
        edge.pending = false;
        edge.succeeded(0, false, now);
        assert!(!edge.pending);
        assert_eq!(edge.ready_at(), now);
        edge.failed(addr, &IndexedRelayError::Store(LogError::StaleCursor), now);
        assert_eq!(edge.ready_at(), now + Duration::from_millis(100));
        now = edge.ready_at();
        edge.succeeded(1, true, now);
        assert_eq!(edge.ready_at(), now + Duration::from_millis(100));
    }

    #[test]
    fn draining_a_full_batch_backlog_resets_its_continuation_delay() {
        let peer = DeviceIdentity::generate().public();
        let addr = "127.0.0.1:47479".parse().unwrap();
        let mut edges = HashMap::new();
        observe_edge(&mut edges, addr, peer.clone());
        let edge = edges.get_mut(&(peer.ed25519_pub, peer.x25519_pub)).unwrap();
        let mut now = Instant::now();
        for _ in 0..8 {
            edge.pending = false;
            edge.succeeded(MAX_MAILBOXES_PER_EXCHANGE, false, now);
            now = edge.retry_at;
        }
        edge.pending = false;
        edge.succeeded(MAX_MAILBOXES_PER_EXCHANGE - 1, false, now);
        assert!(!edge.pending);
        assert_eq!(edge.retry_at, now);
        edge.pending = false;
        edge.succeeded(MAX_MAILBOXES_PER_EXCHANGE, false, now);
        assert_eq!(
            edge.retry_at.duration_since(now),
            Duration::from_millis(100)
        );
    }

    #[tokio::test]
    async fn healthy_edge_reacts_to_new_mail_while_an_authenticated_edge_is_silent() {
        use mesh_talk_core::eventlog::{ConversationId, Event, EventKind};
        use mesh_talk_core::postoffice::opaque::RelayMailbox;
        let temp = tempfile::tempdir().unwrap();
        let identity = DeviceIdentity::generate();
        let healthy = DeviceIdentity::generate();
        let silent = DeviceIdentity::generate();
        let healthy_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let healthy_addr = healthy_listener.local_addr().unwrap();
        let silent_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let silent_addr = silent_listener.local_addr().unwrap();
        let mut roster = Roster::default();
        let query_sink = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let seeds = [(&healthy, healthy_addr), (&silent, silent_addr)]
            .into_iter()
            .map(|(peer, addr)| {
                roster.update(
                    &Announce::new_post_office(peer, "relay", addr.port()),
                    addr.ip(),
                    &identity.user_id(),
                );
                FederationSeed {
                    id: peer.user_id(),
                    discovery: query_sink.local_addr().unwrap(),
                }
            })
            .collect();
        let store = local_store(&temp);
        let target = Arc::new(Mutex::new(
            PostOffice::open(
                &temp.path().join("target"),
                "pw",
                DeviceIdentity::generate(),
            )
            .unwrap(),
        ));
        let sender = DeviceIdentity::generate();
        let mailbox =
            RelayMailbox::federated(&sender, &DeviceIdentity::generate().public()).unwrap();
        let warmup = mailbox
            .wrap(&Event::new(
                &sender,
                ConversationId::new([7; 32]),
                1,
                vec![],
                1,
                0,
                EventKind::Message,
                b"initial".to_vec(),
            ))
            .unwrap();
        store.clone().ingest(warmup.clone()).unwrap();
        let server = tokio::spawn(
            mesh_talk_core::node::run_federated_relay_accept_loop_with_directory(
                healthy,
                healthy_listener,
                target.clone(),
                Arc::new(HashSet::from([identity.user_id()])),
                FederationDirectory::new(),
            ),
        );
        let (accepted, ready) = tokio::sync::oneshot::channel();
        let stalled = tokio::spawn(async move {
            let (stream, _) = silent_listener.accept().await.unwrap();
            let mut channel = mesh_talk_core::transport::SecureChannel::accept(stream, &silent)
                .await
                .unwrap();
            let _request = channel.recv().await.unwrap();
            accepted.send(()).unwrap();
            std::future::pending::<()>().await;
        });
        let runner = tokio::spawn(run_federation_loop(
            Arc::new(Mutex::new(roster)),
            seeds,
            identity,
            store.clone(),
            FederationDirectory::new(),
            None,
        ));
        tokio::time::timeout(Duration::from_secs(2), ready)
            .await
            .unwrap()
            .unwrap();
        tokio::time::timeout(Duration::from_secs(2), async {
            while !target.lock().unwrap().has(&warmup.id) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        tokio::time::sleep(Duration::from_millis(50)).await;
        let next = mailbox
            .wrap(&Event::new(
                &sender,
                ConversationId::new([7; 32]),
                2,
                vec![],
                2,
                0,
                EventKind::Message,
                b"new generation".to_vec(),
            ))
            .unwrap();
        let id = next.id;
        store.clone().ingest(next).unwrap();
        let delivered = tokio::time::timeout(Duration::from_secs(2), async {
            while !target.lock().unwrap().has(&id) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await;
        let silent_still_active = !stalled.is_finished();
        runner.abort();
        server.abort();
        stalled.abort();
        assert!(
            delivered.is_ok(),
            "a healthy edge must process new mail before the silent edge's thirty-second deadline"
        );
        assert!(silent_still_active);
    }

    #[tokio::test]
    async fn live_mail_overtakes_a_frozen_inventory_on_the_same_peer() {
        check_live_mail_during_frozen_inventory(LiveCase::Outbound).await;
    }

    #[tokio::test]
    async fn upstream_return_reaches_participant_during_frozen_inventory() {
        check_live_mail_during_frozen_inventory(LiveCase::Return).await;
    }

    #[tokio::test]
    async fn live_mail_reconnects_after_authenticated_transport_loss() {
        check_live_mail_during_frozen_inventory(LiveCase::Disconnect).await;
    }

    #[tokio::test]
    async fn upstream_return_reconnects_after_authenticated_transport_loss() {
        check_live_mail_during_frozen_inventory(LiveCase::ReturnDisconnect).await;
    }

    #[tokio::test]
    async fn fresh_live_mail_overtakes_a_burst_during_frozen_inventory() {
        check_live_mail_during_frozen_inventory(LiveCase::Burst).await;
    }

    enum LiveCase {
        Burst,
        Outbound,
        Return,
        Disconnect,
        ReturnDisconnect,
    }

    async fn check_live_mail_during_frozen_inventory(case: LiveCase) {
        use mesh_talk_core::eventlog::{ConversationId, Event, EventKind};
        use mesh_talk_core::postoffice::opaque::RelayMailbox;
        use mesh_talk_core::transport::SecureChannel;
        let imported = matches!(case, LiveCase::Return | LiveCase::ReturnDisconnect);
        let burst = matches!(case, LiveCase::Burst);
        const EARLIER: usize = 8;
        let (release, held) = tokio::sync::oneshot::channel();
        let disconnect = matches!(case, LiveCase::Disconnect | LiveCase::ReturnDisconnect);
        let a = tempfile::tempdir().unwrap();
        let b = tempfile::tempdir().unwrap();
        let mut origin = local_store(&a);
        let mut target = local_store(&b);
        let (_stop, rx) = tokio::sync::watch::channel(false);
        let maintain = target.clone();
        let maintenance = tokio::spawn(async move { maintain.run_maintenance(rx).await });
        let client = DeviceIdentity::generate();
        let server = DeviceIdentity::generate();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let mut roster = Roster::default();
        roster.update(
            &Announce::new_post_office(&server, "relay", addr.port()),
            addr.ip(),
            &client.user_id(),
        );
        let sink = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let seed = FederationSeed {
            id: server.user_id(),
            discovery: sink.local_addr().unwrap(),
        };
        let remote = IndexedRelayEndpoint::new(
            target.clone(),
            Some(FederationDirectory::new()),
            Some(IndexedRelayTrust::Pinned(Arc::new(HashSet::from([
                client.user_id()
            ])))),
        );
        let (freeze, mut frozen) = tokio::sync::oneshot::channel();
        let worker = tokio::spawn(async move {
            // The first request to a cold office schedules preparation and
            // can close before a reusable history connection is established.
            let _paused = loop {
                let history = SecureChannel::accept(listener.accept().await.unwrap().0, &server)
                    .await
                    .unwrap();
                let mut serving = Box::pin(remote.serve_connection_checked(history, None));
                tokio::select! {
                    result = &mut serving => {
                        assert!(matches!(result, Err(IndexedRelayError::PreparationPending)),
                                "history connection closed before pause: {result:?}");
                    },
                    _ = &mut frozen => break serving,
                }
            };
            // Keep the history socket alive without polling its next round.
            if disconnect {
                let mut first = SecureChannel::accept(listener.accept().await.unwrap().0, &server)
                    .await
                    .unwrap();
                assert_eq!(
                    first.recv().await.unwrap(),
                    if imported { b"MTFL1D" } else { b"MTFL1Q" }
                );
                drop(first);
            }
            // Keep the first handoff in flight until the whole burst has
            // reached dispatch. Only permit two further transfers.
            if burst {
                held.await.unwrap();
            }
            for _ in 0..if burst { 3 } else { 1 } {
                let live = SecureChannel::accept(listener.accept().await.unwrap().0, &server)
                    .await
                    .unwrap();
                remote.serve_connection_checked(live, None).await.unwrap();
            }
        });
        let (observations, mut observed) = tokio::sync::watch::channel(LoopObservations::default());
        let runner = tokio::spawn(run_federation_loop_with_control(
            Arc::new(Mutex::new(roster)),
            vec![seed],
            client,
            origin.clone(),
            FederationDirectory::new(),
            None,
            Some(Arc::new(LoopTestControl {
                disable_fallback: true,
                observations,
            })),
        ));
        tokio::time::timeout(Duration::from_secs(10), async {
            while observed.borrow().quiescent_dirty_baseline.is_none() {
                observed.changed().await.unwrap();
            }
        })
        .await
        .expect("initial authenticated exchange");
        let sender = DeviceIdentity::generate();
        let mailbox =
            RelayMailbox::federated(&sender, &DeviceIdentity::generate().public()).unwrap();
        let message = mailbox
            .wrap(&Event::new(
                &sender,
                ConversationId::new([7; 32]),
                1,
                vec![],
                1,
                0,
                EventKind::Message,
                vec![42],
            ))
            .unwrap();
        let id = message.id;
        // Both directions have the same opaque scope. An upstream export
        // here cannot satisfy the return to a participant on another LAN.
        let outlet = if imported {
            origin.live_outlet()
        } else {
            target.live_outlet()
        };
        outlet.replace(std::iter::once(*message.conversation_id.as_bytes()));
        freeze.send(()).unwrap();
        if imported {
            let original = mailbox
                .wrap(&Event::new(
                    &sender,
                    ConversationId::new([7; 32]),
                    2,
                    vec![],
                    2,
                    0,
                    EventKind::Message,
                    vec![43],
                ))
                .unwrap();
            target.ingest(original).unwrap();
        }
        let mut incoming = target.subscribe_arrivals();
        if imported {
            let upstream = origin
                .office_ingress([1; 32], [2; 32], *message.conversation_id.as_bytes())
                .unwrap();
            upstream.enable_export().unwrap();
            let expiry = (std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_secs()
                + 86400)
                * 1000;
            origin
                .import_office_mail(&upstream, &message, 0, 1, expiry)
                .unwrap();
            assert_eq!(upstream.cursor().unwrap(), 1);
            assert!(upstream.export_excluded(id.as_bytes()).unwrap());
        } else {
            if burst {
                for i in 0..EARLIER {
                    let earlier = mailbox
                        .wrap(&Event::new(
                            &sender,
                            ConversationId::new([7; 32]),
                            1,
                            vec![],
                            1,
                            0,
                            EventKind::Message,
                            vec![i as u8],
                        ))
                        .unwrap();
                    origin.ingest(earlier).unwrap();
                }
            }
            origin.ingest(message).unwrap();
        }
        if burst {
            tokio::time::timeout(Duration::from_secs(2), async {
                while observed.borrow().arrivals < EARLIER + 1 {
                    observed.changed().await.unwrap();
                }
            })
            .await
            .expect("all hints queued behind the active handoff");
            release.send(()).unwrap();
            for _ in 0..2 {
                let older = tokio::time::timeout(Duration::from_secs(2), incoming.recv())
                    .await
                    .unwrap()
                    .unwrap();
                assert_ne!(older.id, id, "oldest waiting work also makes progress");
            }
        }
        let wait = Duration::from_secs(if disconnect { 5 } else { 2 });
        let hint = tokio::time::timeout(wait, incoming.recv())
            .await
            .expect("live handoff blocked by inventory")
            .unwrap();
        assert_eq!(
            hint.source,
            mesh_talk_core::postoffice::live::ArrivalSource::Federation
        );
        assert_eq!(hint.id, id);
        assert_eq!(target.live_mail(&hint).unwrap().unwrap().id, *id.as_bytes());
        // Inventory repair can also write a replica. Require the sender to
        // observe the live protocol's acceptance of this exact envelope.
        tokio::time::timeout(Duration::from_secs(2), async {
            while observed.borrow().accepted_live != Some(id) {
                observed.changed().await.unwrap();
            }
        })
        .await
        .expect("missing live acceptance");
        worker.await.unwrap();
        runner.abort();
        maintenance.abort();
        let _ = runner.await;
        let _ = maintenance.await;
    }

    #[tokio::test]
    async fn durable_ingest_pushes_federation_before_its_idle_fallback() {
        use mesh_talk_core::eventlog::{ConversationId, Event, EventKind};
        use mesh_talk_core::postoffice::opaque::RelayMailbox;
        let temp = tempfile::tempdir().unwrap();
        let identity = DeviceIdentity::generate();
        let remote = DeviceIdentity::generate();
        let remote_id = remote.user_id();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let mut roster = Roster::default();
        roster.update(
            &Announce::new_post_office(&remote, "relay", addr.port()),
            addr.ip(),
            &identity.user_id(),
        );
        let store = local_store(&temp);
        let target = Arc::new(Mutex::new(
            PostOffice::open(
                &temp.path().join("target"),
                "pw",
                DeviceIdentity::generate(),
            )
            .unwrap(),
        ));
        let server = tokio::spawn(
            mesh_talk_core::node::run_federated_relay_accept_loop_with_directory(
                remote,
                listener,
                target.clone(),
                Arc::new(HashSet::from([identity.user_id()])),
                FederationDirectory::new(),
            ),
        );
        let unreachable = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        // Reply with a rejected proof immediately, so UDP reachability does not
        // hide the push scheduling boundary behind its four-second timeout.
        let discovery = unreachable.local_addr().unwrap();
        let reject = tokio::spawn(async move {
            let mut bytes = [0; 2048];
            loop {
                let (_, source) = unreachable.recv_from(&mut bytes).await.unwrap();
                unreachable.send_to(b"invalid", source).await.unwrap();
            }
        });
        let sender = DeviceIdentity::generate();
        let inner = Event::new(
            &sender,
            ConversationId::new([9; 32]),
            1,
            vec![],
            1,
            0,
            EventKind::Message,
            b"pushed".to_vec(),
        );
        let events = (0..20)
            .map(|_| {
                RelayMailbox::federated(&sender, &DeviceIdentity::generate().public())
                    .unwrap()
                    .wrap(&inner)
                    .unwrap()
            })
            .collect::<Vec<_>>();
        let ids = events.iter().map(|event| event.id).collect::<Vec<_>>();
        let (observations, mut observed) = tokio::sync::watch::channel(LoopObservations::default());
        let control = Arc::new(LoopTestControl {
            disable_fallback: true,
            observations,
        });
        let runner = tokio::spawn(run_federation_loop_with_control(
            Arc::new(Mutex::new(roster)),
            vec![FederationSeed {
                id: remote_id,
                discovery,
            }],
            identity,
            store.clone(),
            FederationDirectory::new(),
            None,
            Some(control),
        ));
        // Observe the actual drained initial exchange before publishing new mail.
        // A disabled dirty branch cannot borrow progress from initial or idle work.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
        let initial = tokio::time::timeout_at(deadline, async {
            loop {
                if let Some(baseline) = observed.borrow().quiescent_dirty_baseline {
                    break baseline;
                }
                observed.changed().await.unwrap();
            }
        })
        .await;
        if initial.is_err() {
            runner.abort();
            server.abort();
            reject.abort();
            let _ = runner.await;
            let _ = server.await;
            let _ = reject.await;
            panic!("initial empty federation round must become fully quiescent before ingestion");
        }
        let dirty_baseline = initial.unwrap();
        // No await separates the quiescent observation from synchronous ingestion.
        {
            let mut office = store.clone();
            for event in events {
                office.ingest(event).unwrap();
            }
        }
        let delivered = tokio::time::timeout_at(deadline, async {
            loop {
                let observation = observed.borrow().clone();
                let target_complete = ids.iter().all(|id| target.lock().unwrap().has(id));
                if target_complete
                    && observation.dirty_turns > dirty_baseline
                    && observation
                        .successful_rounds
                        .contains(&MAX_MAILBOXES_PER_EXCHANGE)
                    && observation
                        .successful_rounds
                        .last()
                        .is_some_and(|count| *count < MAX_MAILBOXES_PER_EXCHANGE)
                    && observation.successful_rounds.len() >= 3
                {
                    break;
                }
                observed.changed().await.unwrap();
            }
        })
        .await;
        let observation = observed.borrow().clone();
        runner.abort();
        server.abort();
        reject.abort();
        let _ = runner.await;
        let _ = server.await;
        let _ = reject.await;
        assert_eq!(
            observation.fallback_turns, 0,
            "this fixture must never schedule fallback work"
        );
        assert!(
            delivered.is_ok(),
            "durable ingestion must wake full-batch federation and drain all20 IDs without fallback: rounds={:?} dirty_turns={}",
            observation.successful_rounds,
            observation.dirty_turns
        );
    }

    #[tokio::test]
    async fn reconciliation_opens_at_most_eight_noise_handshakes() {
        let temp = tempfile::tempdir().unwrap();
        let identity = DeviceIdentity::generate();
        let mut roster = Roster::default();
        let stalled_queries = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let (accepted_tx, mut accepted_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut listeners = Vec::new();
        let mut seeds = Vec::new();
        for _ in 0..9 {
            let peer = DeviceIdentity::generate();
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            roster.update(
                &Announce::new_post_office(&peer, "relay", addr.port()),
                addr.ip(),
                &identity.user_id(),
            );
            seeds.push(FederationSeed {
                id: peer.user_id(),
                discovery: stalled_queries.local_addr().unwrap(),
            });
            let accepted = accepted_tx.clone();
            listeners.push(tokio::spawn(async move {
                let (stream, _) = listener.accept().await.unwrap();
                accepted.send(stream).unwrap();
            }));
        }
        let runner = tokio::spawn(run_federation_loop(
            Arc::new(Mutex::new(roster)),
            seeds,
            identity,
            local_store(&temp),
            FederationDirectory::default(),
            None,
        ));
        let mut held = Vec::new();
        for _ in 0..8 {
            held.push(
                tokio::time::timeout(Duration::from_secs(6), accepted_rx.recv())
                    .await
                    .unwrap()
                    .unwrap(),
            );
        }
        let ninth = tokio::time::timeout(Duration::from_millis(200), accepted_rx.recv()).await;
        runner.abort();
        let _ = runner.await;
        for listener in listeners {
            listener.abort();
        }
        assert!(
            ninth.is_err(),
            "ninth Noise handshake started while eight remain stalled"
        );
    }

    #[tokio::test]
    async fn known_lan_route_starts_before_stalled_seed_query_finishes() {
        let temp = tempfile::tempdir().unwrap();
        let identity = DeviceIdentity::generate();
        let peer = DeviceIdentity::generate();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let stalled_query = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let mut roster = Roster::default();
        roster.update(
            &Announce::new_post_office(&peer, "relay", addr.port()),
            addr.ip(),
            &identity.user_id(),
        );
        let runner = tokio::spawn(run_federation_loop(
            Arc::new(Mutex::new(roster)),
            vec![FederationSeed {
                id: peer.user_id(),
                discovery: stalled_query.local_addr().unwrap(),
            }],
            identity,
            local_store(&temp),
            FederationDirectory::default(),
            None,
        ));
        let connected = tokio::time::timeout(Duration::from_secs(1), listener.accept()).await;
        runner.abort();
        let _ = runner.await;
        assert!(
            connected.is_ok(),
            "known LAN route waited for the stalled UDP seed"
        );
    }

    #[tokio::test]
    async fn routed_seed_probes_have_at_most_eight_in_flight_queries() {
        let temp = tempfile::tempdir().unwrap();
        let queries = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let seeds = (0..9)
            .map(|_| FederationSeed {
                id: DeviceIdentity::generate().user_id(),
                discovery: queries.local_addr().unwrap(),
            })
            .collect();
        let runner = tokio::spawn(run_federation_loop(
            Arc::new(Mutex::new(Roster::default())),
            seeds,
            DeviceIdentity::generate(),
            local_store(&temp),
            FederationDirectory::default(),
            None,
        ));
        let mut bytes = [0u8; 2048];
        for _ in 0..8 {
            tokio::time::timeout(Duration::from_secs(1), queries.recv_from(&mut bytes))
                .await
                .unwrap()
                .unwrap();
        }
        let ninth =
            tokio::time::timeout(Duration::from_millis(200), queries.recv_from(&mut bytes)).await;
        runner.abort();
        let _ = runner.await;
        assert!(
            ninth.is_err(),
            "ninth UDP query started while eight remain pending"
        );
    }
}
