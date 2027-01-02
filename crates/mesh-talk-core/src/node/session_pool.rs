//! Node-owned TCP capacity and explicitly reusable sequential-sync sessions.
//!
//! One-shot call/link/directory protocols always dial fresh. A session enters
//! this pool only after its caller completes every response in a sync exchange.

use super::Node;
use crate::identity::device::PublicIdentity;
use crate::transport::{SecureChannel, TransportError};
use std::{
    net::SocketAddr,
    sync::{Arc, Mutex, Weak},
    time::{Duration, Instant},
};
use tokio::{
    net::TcpStream,
    sync::{OwnedSemaphorePermit, Semaphore},
};

pub(super) const MAX_TCP_CONNECTIONS: usize = 32;
pub(super) const CHAT_SEND: usize = 4;
pub(super) const MAIL_RECEIVE: usize = 2;
pub(super) const INCOMING: usize = 2;
pub(super) const SHARED_TCP: usize = MAX_TCP_CONNECTIONS - CHAT_SEND - MAIL_RECEIVE - INCOMING;

// An inbound socket needs both a direction permit and an eligible class.
// Chat sends and mailbox retrieval remain available under inbound pressure.
pub(super) const INBOUND_CAPACITY: usize = 16;

// Scope only the initiating future. Spawned maintenance and retained retries
// do not inherit a user's priority. Route selection remains independent.
tokio::task_local! {
    static LIVE_CHAT: Option<Instant>;
}

pub(super) async fn live_chat<T>(work: impl std::future::Future<Output = T>) -> T {
    LIVE_CHAT.scope(None, Box::pin(work)).await
}

pub(super) async fn live_chat_until<T>(
    until: Instant,
    work: impl std::future::Future<Output = T>,
) -> T {
    LIVE_CHAT.scope(Some(until), Box::pin(work)).await
}

pub(super) fn is_live_chat() -> bool {
    LIVE_CHAT
        .try_with(|deadline| deadline.is_none_or(|until| Instant::now() < until))
        .unwrap_or(false)
}

/// Keep an expired deadline visible to work that must yield at the end of
/// the initiating request, even if it first runs after priority has lapsed.
pub(super) fn live_chat_deadline() -> Option<Instant> {
    LIVE_CHAT.try_with(|deadline| *deadline).ok().flatten()
}

const MAX_CONFERENCE_CONTROLS: usize = 16;
pub(super) const MAX_WATCH_CONNECTIONS: usize = 4;
pub(super) const MAX_DIRECTION_CONNECTIONS: usize = MAX_TCP_CONNECTIONS - INCOMING;
const IDLE_TTL: Duration = Duration::from_secs(15);
const CAPACITY_WAIT: Duration = Duration::from_secs(2);
const CAPACITY_REPORT_INTERVAL: Duration = Duration::from_secs(30);
const ACCOUNT_CAPABILITY_COOLDOWN: Duration = Duration::from_secs(60);
const MAX_ACCOUNT_CAPABILITIES: usize = 256;
const MAX_ROUTE_AFFINITIES: usize = 256;
const MAX_AUTHENTICATION_GATES: usize = 256;
use mesh_connect::admission::Gate as AuthenticationGate;
pub(in crate::node) use mesh_connect::admission::{
    Lease as AuthenticationLease, Priority as AuthenticationPriority,
};

/// Admission purpose is independent of queue priority. Short negotiations need
/// local backpressure before their own deadline; delivery can wait through a
/// valid slow route under its enclosing exchange deadline.
#[derive(Clone, Copy)]
pub(in crate::node) enum AuthenticationAdmission {
    Backpressure,
    /// Bounded small attachment pulls and incoming mailbox drains.
    Receive,
    Mailbox,
    RouteProgress,
    /// Direct DM and receipt delivery only uses endpoints with current evidence.
    RecipientDelivery,
    /// Bounded authenticated phone DM submissions, never background polls.
    PhoneSubmit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::node) enum SessionProtocol {
    Directory(u64),
    Mailbox,
    Sync,
    Account,
}

#[derive(Clone, PartialEq)]
pub(in crate::node) struct PeerEndpointKey {
    identity: PublicIdentity,
    address: SocketAddr,
    generation: u64,
}

struct Idle {
    protocol: SessionProtocol,
    address: SocketAddr,
    generation: u64,
    returned: Instant,
    channel: SecureChannel<TcpStream>,
    _expiry: ExpiryTask,
}

struct ExpiryTask(tokio::task::AbortHandle);

impl Drop for ExpiryTask {
    fn drop(&mut self) {
        self.0.abort();
    }
}

#[derive(Clone, Copy, Debug)]
enum TcpQueue {
    Inbound,
    Live,
    Mail,
    Recipient,
    Ordinary,
    PhoneSubmit,
    Receive,
}

#[derive(Default)]
struct CapacityDiagnostics {
    next_report: Option<Instant>,
    timeouts: u64,
    receive_timeouts: u64,
    recipient_timeouts: u64,
}

impl CapacityDiagnostics {
    fn timed_out(&mut self, now: Instant, queue: TcpQueue) -> Option<(u64, u64, u64)> {
        if matches!(queue, TcpQueue::Recipient | TcpQueue::Live) {
            self.recipient_timeouts = self.recipient_timeouts.saturating_add(1);
        }
        if matches!(queue, TcpQueue::Receive | TcpQueue::Mail) {
            self.receive_timeouts = self.receive_timeouts.saturating_add(1);
        }
        self.timeouts = self.timeouts.saturating_add(1);
        if self.next_report.is_some_and(|next| now < next) {
            return None;
        }
        self.next_report = Some(now + CAPACITY_REPORT_INTERVAL);
        Some((
            std::mem::take(&mut self.timeouts),
            std::mem::take(&mut self.receive_timeouts),
            std::mem::take(&mut self.recipient_timeouts),
        ))
    }
}

type HistoricalRouteKey = ([u8; 32], [u8; 32], SocketAddr);
type HistoricalAuthenticationRetries =
    super::delivery_retry::RetrySchedule<HistoricalRouteKey, (u64, u64)>;

// Up to four five-minute cohorts can still inform the twenty-minute pause.
const HISTORICAL_HINTS: usize = 1024;
const SLOW_ROUTE_PAUSE: Duration = Duration::from_secs(60);
const SLOW_ROUTE_MEMORY: Duration = Duration::from_secs(120);
const SLOW_CONNECT_MAX_PAUSE: Duration = Duration::from_secs(300);
const HISTORICAL_REPAIR: Duration = Duration::from_secs(300);

/// Keep the streak through the scheduled pause and allow a full minute
/// for the next eligible caller. An observation cannot renew the hint.
fn recent_slow_failures(
    retries: &HistoricalAuthenticationRetries,
    route: &HistoricalRouteKey,
    generations: &(u64, u64),
    now: Instant,
) -> u32 {
    let Some((failures, last)) = retries.failure_history(route, generations) else {
        return 0;
    };
    let age = now.saturating_duration_since(last);
    if age < SLOW_ROUTE_MEMORY
        || retries
            .remaining(route, generations, last)
            .is_some_and(|pause| age < pause + SLOW_ROUTE_PAUSE)
    {
        failures
    } else {
        0
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum HistoricalPacing {
    Standard,
    Speculative,
}

fn speculative_pause_active(failures: u32, at: Instant, now: Instant) -> bool {
    let multiplier = 1u32 << failures.saturating_sub(1).min(2);
    failures != 0 && now.saturating_duration_since(at) < HISTORICAL_REPAIR * multiplier
}

pub(super) enum HistoricalPause {
    Shared,
    Extended,
}

impl HistoricalPause {
    pub(super) fn transport(self) -> TransportError {
        if matches!(self, Self::Extended) {
            crate::storage::work_summary::activity(
                crate::storage::work_summary::Activity::HistoricalBackoff,
            );
        }
        DialFailure::HistoricalCooldown.transport()
    }
}

fn historical_probe_pause(
    retries: &HistoricalAuthenticationRetries,
    route: &HistoricalRouteKey,
    generations: &(u64, u64),
    now: Instant,
) -> Option<HistoricalPause> {
    // Count actual failures only, anchored at completion. Do not extend
    // cooldowns on a scan, admission miss, cancelled attempt or local pressure.
    let (failures, at) = retries.failure_history(route, generations)?;
    if !speculative_pause_active(failures, at, now) {
        return None;
    }
    Some(if retries.remaining(route, generations, now).is_some() {
        HistoricalPause::Shared
    } else {
        HistoricalPause::Extended
    })
}

fn historical_route_key(key: &PeerEndpointKey) -> HistoricalRouteKey {
    let mut address = key.address;
    address.set_ip(crate::transport::net::canonical_peer_ip(address.ip()));
    (key.identity.ed25519_pub, key.identity.x25519_pub, address)
}

/// Work pacing only. Cancellation and local capacity retain the earlier learned
/// failures without manufacturing a remote failure or holding any socket lease.
pub(in crate::node) struct HistoricalAuthenticationAttempt<'a> {
    retries: &'a Mutex<HistoricalAuthenticationRetries>,
    key: HistoricalRouteKey,
    pacing: HistoricalPacing,
    prior_failures: u32,
    token: u64,
    completed: bool,
}
impl HistoricalAuthenticationAttempt<'_> {
    pub(in crate::node) fn complete(&mut self, authenticated: bool, now: Instant) {
        self.retries
            .lock()
            .unwrap()
            .complete(&self.key, self.token, authenticated, now);
        self.completed = true;
        use crate::storage::work_summary::{Activity, activity};
        if !authenticated && self.prior_failures > 0 {
            activity(if self.prior_failures == 1 {
                Activity::HistoricalSecond
            } else {
                Activity::HistoricalMature
            });
        }
        activity(match (authenticated, self.pacing) {
            (true, _) => Activity::HistoricalSuccess,
            (false, HistoricalPacing::Speculative) => Activity::HistoricalSpecFailed,
            (false, HistoricalPacing::Standard) => Activity::HistoricalStandardFailed,
        });
    }
}
impl Drop for HistoricalAuthenticationAttempt<'_> {
    fn drop(&mut self) {
        if !self.completed {
            self.retries.lock().unwrap().defer(
                &self.key,
                self.token,
                Duration::from_secs(5),
                Instant::now(),
            );
        }
    }
}

const SLOW_AUTHENTICATION_REPORT_INTERVAL: Duration = Duration::from_secs(300);
/// All offsets refer to the same attempt, after admission. A late poll can
/// outlive the budget even if the underlying operation ultimately succeeds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::node) struct AuthenticationTiming {
    pub elapsed: Duration,
    pub budget: Duration,
    pub armed: Duration,
    pub tcp_ready: Option<Duration>,
    pub returned: Duration,
    pub expired: bool,
}
#[derive(Debug, Default, PartialEq, Eq)]
pub(in crate::node) struct SlowAuthenticationSummary {
    pub attempts: u64,
    pub failures: u64,
    pub historical: u64,
    pub longest: AuthenticationTiming,
}
#[derive(Default)]
struct SlowAuthenticationDiagnostics {
    next_report: Option<Instant>,
    pending: SlowAuthenticationSummary,
}
impl SlowAuthenticationDiagnostics {
    fn observe(
        &mut self,
        now: Instant,
        timing: AuthenticationTiming,
        authenticated: bool,
        historical: bool,
        interactive: bool,
    ) -> Option<SlowAuthenticationSummary> {
        if timing.elapsed < Duration::from_secs(2) {
            return None;
        }
        let one = SlowAuthenticationSummary {
            attempts: 1,
            failures: u64::from(!authenticated),
            historical: u64::from(historical),
            longest: timing,
        };
        // Explicit user actions retain their own diagnostic; they cannot reset
        // the background window or turn background noise into repeated reports.
        if interactive {
            return Some(one);
        }
        self.pending.attempts = self.pending.attempts.saturating_add(1);
        self.pending.failures = self.pending.failures.saturating_add(one.failures);
        self.pending.historical = self.pending.historical.saturating_add(one.historical);
        if timing.elapsed > self.pending.longest.elapsed {
            self.pending.longest = timing;
        }
        if self.next_report.is_some_and(|next| now < next) {
            return None;
        }
        self.next_report = Some(now + SLOW_AUTHENTICATION_REPORT_INTERVAL);
        Some(std::mem::take(&mut self.pending))
    }
}

#[derive(Default)]
struct InboundIdleState {
    next: u64,
    retiring: Option<u64>,
    entries: std::collections::VecDeque<(u64, tokio::sync::oneshot::Sender<()>)>,
}
#[derive(Default)]
struct InboundIdleRegistry {
    state: Mutex<InboundIdleState>,
    changed: tokio::sync::Notify,
}
pub(in crate::node) struct InboundIdleRegistration {
    registry: Arc<InboundIdleRegistry>,
    token: u64,
}
impl Drop for InboundIdleRegistration {
    fn drop(&mut self) {
        let mut state = self.registry.state.lock().unwrap();
        state.entries.retain(|(token, _)| *token != self.token);
        if state.retiring == Some(self.token) {
            state.retiring = None;
        }
        drop(state);
        self.registry.changed.notify_waiters();
    }
}

pub(in crate::node) enum InboundReuse {
    Frame(Vec<u8>),
    Retired(InboundIdleRegistration),
}
async fn wait_registered_inbound(
    channel: &SecureChannel<TcpStream>,
    registration: InboundIdleRegistration,
    mut retire: tokio::sync::oneshot::Receiver<()>,
) -> Result<Option<InboundIdleRegistration>, TransportError> {
    tokio::select! {
        biased;
        ready = channel.inbound_frame_ready() => ready.map(|_| None).map_err(TransportError::Io),
        _ = &mut retire => Ok(Some(registration)),
    }
}

/// Snapshot only. Counters never grant admission or retain sockets.
#[derive(Default)]
pub(in crate::node) struct DialGauge(std::sync::atomic::AtomicUsize);

impl DialGauge {
    pub(in crate::node) fn active(&self) -> usize {
        self.0.load(std::sync::atomic::Ordering::Relaxed)
    }

    pub(in crate::node) fn enter(&self) -> DialActivity<'_> {
        self.0.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        DialActivity(self)
    }
}

pub(in crate::node) struct DialActivity<'a>(&'a DialGauge);
impl Drop for DialActivity<'_> {
    fn drop(&mut self) {
        self.0.0.fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
    }
}

const PEER_TCP: usize = 4;
const RELAY_TCP: usize = 6;

// A weak marker per admitted socket follows the same ownership transfers as
// the global permits (including split channels and blocking file writes).
struct PeerSocket {
    key: [u8; 32],
    owner: Weak<Semaphore>,
    since: Instant,
}

pub(in crate::node) struct SessionPool {
    peer_sockets: Mutex<Vec<PeerSocket>>,
    peer_idle: tokio::sync::Notify,
    connecting: DialGauge,
    authenticating: DialGauge,
    authentication_gates: Mutex<Vec<(PeerEndpointKey, Weak<AuthenticationGate>)>>,
    capacity_diagnostics: Mutex<CapacityDiagnostics>,
    historical_authentication_retries: Mutex<HistoricalAuthenticationRetries>,
    slow_authentication_diagnostics: Mutex<SlowAuthenticationDiagnostics>,
    // Share slow endpoint evidence across speculative owners, never admission
    // authority. Historical routes keep their separate, longer schedule.
    slow_routes: Mutex<HistoricalAuthenticationRetries>,
    common: Arc<Semaphore>,
    send: Arc<Semaphore>,
    mail: Arc<Semaphore>,
    incoming: Arc<Semaphore>,
    total: Arc<Semaphore>,
    outbound: Arc<Semaphore>,
    ordinary_turn: tokio::sync::Mutex<()>,
    recipient_turn: tokio::sync::Mutex<()>,
    phone_turn: tokio::sync::Mutex<()>,
    receive_turn: tokio::sync::Mutex<()>,
    watches: Arc<Semaphore>,
    conference_controls: Arc<Semaphore>,
    historical: Arc<Semaphore>,
    inbound: Arc<Semaphore>,
    idle: Arc<Mutex<Vec<Idle>>>,
    inbound_idle: Arc<InboundIdleRegistry>,
    timings: Mutex<super::route_timing::RouteTimings>,
    account_unsupported: Mutex<std::collections::VecDeque<(PeerEndpointKey, Instant)>>,
    file_identity_unsupported: Mutex<std::collections::VecDeque<(PeerEndpointKey, Instant)>>,
    file_identity_scans: Mutex<std::collections::VecDeque<(PublicIdentity, u8, usize)>>,
    route_affinities: Mutex<std::collections::VecDeque<(PeerEndpointKey, SocketAddr, Instant)>>,
}

impl Default for SessionPool {
    fn default() -> Self {
        Self {
            peer_sockets: Mutex::default(),
            peer_idle: tokio::sync::Notify::new(),
            connecting: DialGauge::default(),
            authenticating: DialGauge::default(),
            authentication_gates: Mutex::new(Vec::new()),
            capacity_diagnostics: Mutex::new(CapacityDiagnostics::default()),
            historical_authentication_retries: Mutex::new(
                HistoricalAuthenticationRetries::with_failure_bounds(
                    HISTORICAL_REPAIR,
                    HISTORICAL_REPAIR,
                ),
            ),
            slow_routes: Mutex::new(HistoricalAuthenticationRetries::with_failure_bounds(
                Duration::from_secs(3),
                SLOW_ROUTE_PAUSE,
            )),
            slow_authentication_diagnostics: Mutex::new(SlowAuthenticationDiagnostics::default()),
            common: Arc::new(Semaphore::new(SHARED_TCP)),
            send: Arc::new(Semaphore::new(CHAT_SEND)),
            mail: Arc::new(Semaphore::new(MAIL_RECEIVE)),
            incoming: Arc::new(Semaphore::new(INCOMING)),
            total: Arc::new(Semaphore::new(MAX_TCP_CONNECTIONS)),
            outbound: Arc::new(Semaphore::new(MAX_DIRECTION_CONNECTIONS)),
            ordinary_turn: Default::default(),
            recipient_turn: Default::default(),
            phone_turn: Default::default(),
            receive_turn: Default::default(),
            watches: Arc::new(Semaphore::new(MAX_WATCH_CONNECTIONS)),
            conference_controls: Arc::new(Semaphore::new(MAX_CONFERENCE_CONTROLS)),
            historical: Arc::new(Semaphore::new(2)),
            inbound: Arc::new(Semaphore::new(INBOUND_CAPACITY)),
            idle: Arc::new(Mutex::new(Vec::new())),
            inbound_idle: Arc::new(InboundIdleRegistry::default()),
            timings: Mutex::new(super::route_timing::RouteTimings::default()),
            account_unsupported: Mutex::new(Default::default()),
            file_identity_unsupported: Mutex::new(Default::default()),
            file_identity_scans: Mutex::new(Default::default()),
            route_affinities: Mutex::new(Default::default()),
        }
    }
}

impl SessionPool {
    fn is_reserved(&self, permit: &OwnedSemaphorePermit) -> bool {
        Arc::ptr_eq(permit.semaphore(), &self.send) || Arc::ptr_eq(permit.semaphore(), &self.mail)
    }

    // Called only after global admission. Never wait on another peer while
    // holding a slot. Drop the ledger guard before touching the idle pool.
    pub(super) fn peer_socket(
        &self,
        peer: &PublicIdentity,
        relay: bool,
    ) -> Result<OwnedSemaphorePermit, TransportError> {
        let limit = if relay { RELAY_TCP } else { PEER_TCP };
        let claim = || {
            let mut sockets = self.peer_sockets.lock().unwrap();
            sockets.retain(|s| s.owner.strong_count() != 0);
            if sockets.iter().filter(|s| s.key == peer.ed25519_pub).count() >= limit {
                return None;
            }
            let owner = Arc::new(Semaphore::new(1));
            sockets.push(PeerSocket {
                key: peer.ed25519_pub,
                owner: Arc::downgrade(&owner),
                since: Instant::now(),
            });
            owner.try_acquire_owned().ok()
        };
        if let Some(permit) = claim() {
            return Ok(permit);
        }
        let mut idle = self.idle.lock().unwrap();
        if let Some(index) = idle
            .iter()
            .enumerate()
            .filter(|(_, entry)| entry.channel.peer_identity() == peer)
            .min_by_key(|(_, entry)| entry.returned)
            .map(|(index, _)| index)
        {
            idle.swap_remove(index);
        }
        drop(idle);
        claim().ok_or_else(|| DialFailure::Peer.transport())
    }

    /// Called after the failed dial has released all global and authentication
    /// permits. A socket can either close or return to the reusable pool. Neither
    /// wake grants a slot. The caller must repeat normal authenticated admission.
    pub(super) async fn wait_for_peer_socket(&self, peer: &PublicIdentity) -> bool {
        use futures_util::stream::{FuturesUnordered, StreamExt};
        let wait = async {
            let mut closed = FuturesUnordered::new();
            {
                let sockets = self.peer_sockets.lock().unwrap();
                for slot in sockets.iter().filter(|slot| slot.key == peer.ed25519_pub) {
                    if let Some(owner) = slot.owner.upgrade() {
                        closed.push(owner.acquire_owned());
                    }
                }
            }
            if closed.len() < PEER_TCP {
                return;
            }
            loop {
                let idle = self.peer_idle.notified();
                tokio::pin!(idle);
                idle.as_mut().enable();
                if self
                    .idle
                    .lock()
                    .unwrap()
                    .iter()
                    .any(|entry| entry.channel.peer_identity() == peer)
                {
                    return;
                }
                tokio::select! {
                    _ = closed.next() => return,
                    _ = &mut idle => {}
                }
            }
        };
        tokio::time::timeout(CAPACITY_WAIT, wait).await.is_ok()
    }

    /// Advisory skip before spawning periodic work. Admission repeats the
    /// check after waiting on the exact endpoint and re-evaluating freshness.
    pub(super) fn slow_route_paused(
        &self,
        key: &PeerEndpointKey,
        network: u64,
        now: Instant,
    ) -> bool {
        self.slow_routes
            .lock()
            .unwrap()
            .remaining(&historical_route_key(key), &(key.generation, network), now)
            .is_some()
    }

    /// Retain occasional full attempts even while failures keep arriving.
    pub(super) fn short_connect_retry(
        &self,
        key: &PeerEndpointKey,
        network: u64,
        now: Instant,
    ) -> bool {
        let count = recent_slow_failures(
            &self.slow_routes.lock().unwrap(),
            &historical_route_key(key),
            &(key.generation, network),
            now,
        );
        count >= 2 && !count.is_multiple_of(4)
    }

    pub(super) fn note_slow_route(
        &self,
        key: &PeerEndpointKey,
        network: u64,
        tcp_ready: Option<Duration>,
        now: Instant,
    ) {
        let mut retries = self.slow_routes.lock().unwrap();
        let route = historical_route_key(key);
        let generations = (key.generation, network);
        let prior = recent_slow_failures(&retries, &route, &generations, now);
        if prior == 0 {
            retries.forget(&route);
        }
        // Preserve the first seven attempts through the one-minute pause.
        // A reachable TCP listener keeps the shorter handshake recovery.
        if tcp_ready.is_none() && prior >= 7 {
            retries.failed_with_ceiling(route, generations, SLOW_CONNECT_MAX_PAUSE, now);
        } else {
            retries.finished(route, generations, false, now);
        }
    }

    pub(super) fn historical_probe_deferred(
        &self,
        key: &PeerEndpointKey,
        network: u64,
        now: Instant,
    ) -> bool {
        self.historical_probe_pause(key, network, now).is_some()
    }

    pub(super) fn historical_probe_pause(
        &self,
        key: &PeerEndpointKey,
        network: u64,
        now: Instant,
    ) -> Option<HistoricalPause> {
        let retries = self.historical_authentication_retries.lock().unwrap();
        historical_probe_pause(
            &retries,
            &historical_route_key(key),
            &(key.generation, network),
            now,
        )
    }

    pub(in crate::node) fn historical_authentication(
        &self,
        key: &PeerEndpointKey,
        network: u64,
        pacing: HistoricalPacing,
        now: Instant,
    ) -> Result<HistoricalAuthenticationAttempt<'_>, TransportError> {
        let route = historical_route_key(key);
        let generations = (key.generation, network);
        let mut retries = self.historical_authentication_retries.lock().unwrap();
        if pacing == HistoricalPacing::Speculative
            && let Some(pause) = historical_probe_pause(&retries, &route, &generations, now)
        {
            drop(retries);
            return Err(pause.transport());
        }
        let prior_failures = retries
            .failure_history(&route, &generations)
            .map_or(0, |(count, _)| count);
        let changed = prior_failures == 0 && retries.routes_changed(&route, &generations);
        let (token, evicted) = retries
            .reserve_preferring(route, generations, now, HISTORICAL_HINTS, |count, at| {
                speculative_pause_active(count, at, now)
            })
            .ok_or_else(|| DialFailure::HistoricalCooldown.transport())?;
        drop(retries);
        use crate::storage::work_summary::{Activity, activity};
        if evicted.is_some() {
            activity(Activity::HistoricalEvicted);
        }
        if changed {
            activity(Activity::HistoricalChanged);
        }
        Ok(HistoricalAuthenticationAttempt {
            retries: &self.historical_authentication_retries,
            key: route,
            pacing,
            prior_failures,
            token,
            completed: false,
        })
    }

    pub(in crate::node) fn observe_slow_authentication(
        &self,
        timing: AuthenticationTiming,
        authenticated: bool,
        historical: bool,
        interactive: bool,
    ) -> Option<SlowAuthenticationSummary> {
        self.slow_authentication_diagnostics
            .lock()
            .unwrap()
            .observe(
                Instant::now(),
                timing,
                authenticated,
                historical,
                interactive,
            )
    }
    /// All background producers share this speculative dial budget. The permit
    /// covers the actual TCP/Noise attempt, never an authenticated session.
    pub(in crate::node) fn historical_dial(&self) -> Result<OwnedSemaphorePermit, TransportError> {
        self.historical
            .clone()
            .try_acquire_owned()
            .map_err(|_| DialFailure::Historical.transport())
    }

    pub(in crate::node) fn historical_capacity_available(&self) -> bool {
        self.historical.available_permits() > 0
    }

    fn remember_authenticated_route(
        &self,
        key: PeerEndpointKey,
        mut actual: SocketAddr,
        now: Instant,
    ) {
        actual.set_ip(crate::transport::net::canonical_peer_ip(actual.ip()));
        let mut entries = self.route_affinities.lock().unwrap();
        entries.retain(|(candidate, _, _)| candidate != &key);
        if entries.len() >= MAX_ROUTE_AFFINITIES {
            entries.pop_front();
        }
        entries.push_back((key, actual, now));
    }

    pub(in crate::node) fn recently_authenticated_route(
        &self,
        key: &PeerEndpointKey,
        now: Instant,
    ) -> bool {
        self.route_affinities
            .lock()
            .unwrap()
            .iter()
            .any(|(candidate, actual, observed)| {
                candidate.identity == key.identity
                    && candidate.generation == key.generation
                    && *actual == key.address
                    && now.saturating_duration_since(*observed) < Duration::from_secs(15)
            })
    }

    /// Serialize unauthenticated sockets for one exact route before they acquire
    /// TCP capacity. Weak entries disappear after the last owner/waiter drops;
    /// active gates must never be evicted, including during a policy reset.
    pub(in crate::node) async fn authentication_admission(
        &self,
        key: PeerEndpointKey,
    ) -> Result<AuthenticationLease, TransportError> {
        self.authentication_admission_priority(key, AuthenticationPriority::Ordinary)
            .await
    }

    pub(in crate::node) async fn authentication_admission_priority(
        &self,
        key: PeerEndpointKey,
        priority: AuthenticationPriority,
    ) -> Result<AuthenticationLease, TransportError> {
        self.authentication_admission_with_policy(
            key,
            priority,
            AuthenticationAdmission::Backpressure,
        )
        .await
    }

    pub(in crate::node) async fn authentication_admission_with_policy(
        &self,
        key: PeerEndpointKey,
        priority: AuthenticationPriority,
        admission: AuthenticationAdmission,
    ) -> Result<AuthenticationLease, TransportError> {
        let admission_wait = match admission {
            AuthenticationAdmission::Backpressure
            | AuthenticationAdmission::Receive
            | AuthenticationAdmission::Mailbox => CAPACITY_WAIT,
            AuthenticationAdmission::PhoneSubmit
            | AuthenticationAdmission::RouteProgress
            | AuthenticationAdmission::RecipientDelivery => {
                CAPACITY_WAIT + self.authentication_timeout(&key.identity, key.address)
            }
        };
        let gate = {
            let mut gates = self.authentication_gates.lock().unwrap();
            gates.retain(|(_, gate)| gate.strong_count() > 0);
            if let Some(gate) = gates
                .iter()
                .find_map(|(candidate, gate)| (candidate == &key).then(|| gate.upgrade()).flatten())
            {
                gate
            } else {
                if gates.len() >= MAX_AUTHENTICATION_GATES {
                    return Err(DialFailure::Authentication.transport());
                }
                let gate = Arc::new(AuthenticationGate::default());
                gates.push((key, Arc::downgrade(&gate)));
                gate
            }
        };
        let waiter = gate
            .enqueue(priority)
            .ok_or_else(|| DialFailure::Authentication.transport())?;
        tokio::time::timeout(admission_wait, waiter.wait())
            .await
            .map_err(|_| DialFailure::Authentication.transport())
    }

    fn prune(&self) {
        self.idle
            .lock()
            .unwrap()
            .retain(|entry| entry.returned.elapsed() < IDLE_TTL && entry.channel.io_admitted());
    }

    pub(in crate::node) fn clear_directory(&self) {
        self.idle
            .lock()
            .unwrap()
            .retain(|entry| !matches!(entry.protocol, SessionProtocol::Directory(_)));
    }

    pub(in crate::node) fn clear(&self) {
        self.clear_sessions(crate::storage::work_summary::Activity::HistoricalReset);
    }

    fn clear_sessions(&self, reason: crate::storage::work_summary::Activity) {
        self.slow_routes.lock().unwrap().clear();
        self.idle.lock().unwrap().clear();
        self.account_unsupported.lock().unwrap().clear();
        self.file_identity_unsupported.lock().unwrap().clear();
        self.file_identity_scans.lock().unwrap().clear();
        self.route_affinities.lock().unwrap().clear();
        self.historical_authentication_retries
            .lock()
            .unwrap()
            .clear();
        crate::storage::work_summary::activity(reason);
    }

    pub(in crate::node) fn network_changed(&self) {
        self.clear_sessions(crate::storage::work_summary::Activity::HistoricalNetwork);
        self.timings.lock().unwrap().clear();
    }

    pub(in crate::node) fn authentication_timeout(
        &self,
        peer: &PublicIdentity,
        address: SocketAddr,
    ) -> Duration {
        self.timings
            .lock()
            .unwrap()
            .deadline(&peer.user_id(), address)
    }

    pub(in crate::node) fn authentication_succeeded(
        &self,
        peer: &PublicIdentity,
        address: SocketAddr,
        elapsed: Duration,
    ) {
        self.timings
            .lock()
            .unwrap()
            .succeeded(&peer.user_id(), address, elapsed);
        let mut address = address;
        address.set_ip(crate::transport::net::canonical_peer_ip(address.ip()));
        self.slow_routes
            .lock()
            .unwrap()
            .forget(&(peer.ed25519_pub, peer.x25519_pub, address));
        self.historical_authentication_retries
            .lock()
            .unwrap()
            .forget(&(peer.ed25519_pub, peer.x25519_pub, address));
    }

    pub(in crate::node) fn authentication_timed_out(
        &self,
        peer: &PublicIdentity,
        address: SocketAddr,
    ) {
        self.timings
            .lock()
            .unwrap()
            .timed_out(&peer.user_id(), address);
    }

    pub(in crate::node) fn routing_cost(
        &self,
        peer: &PublicIdentity,
        address: SocketAddr,
    ) -> Option<Duration> {
        self.timings
            .lock()
            .unwrap()
            .routing_cost(&peer.user_id(), address, Instant::now())
    }

    pub(in crate::node) fn successful_route_cost(
        &self,
        peer: &PublicIdentity,
        address: SocketAddr,
    ) -> Option<Duration> {
        self.timings
            .lock()
            .unwrap()
            .successful_cost(&peer.user_id(), address, Instant::now())
    }

    pub(in crate::node) fn control_timeout(
        &self,
        peer: &PublicIdentity,
        address: SocketAddr,
    ) -> Duration {
        self.timings
            .lock()
            .unwrap()
            .control_deadline(&peer.user_id(), address)
    }

    pub(in crate::node) fn control_succeeded(
        &self,
        peer: &PublicIdentity,
        address: SocketAddr,
        elapsed: Duration,
    ) {
        self.timings
            .lock()
            .unwrap()
            .control_succeeded(&peer.user_id(), address, elapsed);
    }

    pub(in crate::node) fn control_timed_out(&self, peer: &PublicIdentity, address: SocketAddr) {
        self.timings
            .lock()
            .unwrap()
            .control_timed_out(&peer.user_id(), address);
    }

    fn register_inbound_idle(
        &self,
    ) -> Option<(InboundIdleRegistration, tokio::sync::oneshot::Receiver<()>)> {
        let mut state = self.inbound_idle.state.lock().unwrap();
        if state.entries.len() + usize::from(state.retiring.is_some()) >= INBOUND_CAPACITY {
            return None;
        }
        let token = state.next.checked_add(1)?;
        state.next = token;
        let (send, receive) = tokio::sync::oneshot::channel();
        state.entries.push_back((token, send));
        drop(state);
        self.inbound_idle.changed.notify_waiters();
        Some((
            InboundIdleRegistration {
                registry: self.inbound_idle.clone(),
                token,
            },
            receive,
        ))
    }
    fn retire_oldest_inbound_idle(&self) {
        loop {
            let entry = {
                let mut state = self.inbound_idle.state.lock().unwrap();
                if state.retiring.is_some() {
                    return;
                }
                let entry = state.entries.pop_front();
                state.retiring = entry.as_ref().map(|(token, _)| *token);
                entry
            };
            let Some((token, retire)) = entry else {
                return;
            };
            if retire.send(()).is_ok() {
                return;
            }
            let mut state = self.inbound_idle.state.lock().unwrap();
            if state.retiring == Some(token) {
                state.retiring = None;
            }
        }
    }
    /// Retirement only signals a completed idle connection. Its owning future
    /// must drop the channel and release the real permits before admission wins.
    pub(in crate::node) async fn accept_connection_slot(
        &self,
        slots: &Arc<Semaphore>,
    ) -> Result<OwnedSemaphorePermit, TransportError> {
        loop {
            let changed = self.inbound_idle.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            if let Ok(permit) = slots.clone().try_acquire_owned() {
                return Ok(permit);
            }
            // The channel can release its TCP permits just before the outer
            // accept task drops its connection permit. Wait for that owner;
            // do not retire another idle channel during this handoff.
            if self.inbound.available_permits() == 0 {
                self.retire_oldest_inbound_idle();
            }
            tokio::select! {
                result = slots.clone().acquire_owned() => return result.map_err(|_| TransportError::AdmissionDenied),
                _ = changed => {}
            }
        }
    }

    fn prepare_capacity(&self, direction: &Arc<Semaphore>, full: bool) {
        self.prune();
        let inbound = Arc::ptr_eq(direction, &self.inbound);
        if full
            || (!inbound && direction.available_permits() == 0)
            || self.total.available_permits() == 0
        {
            // A new socket needs one slot. Keep other authenticated routes warm.
            let mut idle = self.idle.lock().unwrap();
            if let Some((index, _)) = idle
                .iter()
                .enumerate()
                .min_by_key(|(_, entry)| entry.returned)
            {
                idle.swap_remove(index);
            }
        }
        if full
            || self.total.available_permits() == 0
            || (inbound && direction.available_permits() == 0)
        {
            self.retire_oldest_inbound_idle();
        }
    }

    pub(in crate::node) fn connecting(&self) -> DialActivity<'_> {
        self.connecting.enter()
    }

    pub(in crate::node) fn authenticating(&self) -> DialActivity<'_> {
        self.authenticating.enter()
    }

    fn report_outbound_capacity_timeout(&self, waiting_since: Instant, queue: TcpQueue) {
        let count = self
            .capacity_diagnostics
            .lock()
            .unwrap()
            .timed_out(Instant::now(), queue);
        if let Some((count, receive_count, recipient_count)) = count {
            let idle = self.idle.try_lock().ok().map(|idle| idle.len());
            let oldest_peer_ms = self
                .peer_sockets
                .lock()
                .unwrap()
                .iter()
                .filter(|s| s.owner.strong_count() != 0)
                .map(|s| s.since.elapsed().as_millis())
                .max()
                .unwrap_or(0);
            log::warn!(target: "mesh_talk::delivery",
                "outbound TCP capacity wait exhausted queue={queue:?} oldest_peer_ms={oldest_peer_ms} wait_ms={} total_available={} common_available={} send_available={} mail_available={} incoming_available={} outbound_available={} timeouts_since_report={} receive_timeouts_since_report={} recipient_timeouts_since_report={} inbound_available={} connecting={} authenticating={} outbound_idle={:?}",
                waiting_since.elapsed().as_millis(), self.total.available_permits(),self.common.available_permits(),self.send.available_permits(),self.mail.available_permits(),self.incoming.available_permits(),
                self.outbound.available_permits(), count, receive_count, recipient_count,
                self.inbound.available_permits(), self.connecting.active(), self.authenticating.active(),
                idle);
        }
    }

    async fn acquire(&self, queue: TcpQueue) -> Result<Vec<OwnedSemaphorePermit>, TransportError> {
        let waiting_since = Instant::now();
        // Phone submissions also have a 12s end-to-end gateway deadline.
        let wait = if matches!(queue, TcpQueue::PhoneSubmit) {
            Duration::from_secs(6)
        } else {
            CAPACITY_WAIT
        };
        let result = tokio::time::timeout(wait, async {
            // Never queue an immediate send behind a retained retry waiting
            // for common capacity. The class permit lives with the socket.
            let reserve = match queue {
                TcpQueue::Live | TcpQueue::PhoneSubmit => Some(&self.send),
                TcpQueue::Mail => Some(&self.mail),
                TcpQueue::Inbound => Some(&self.incoming),
                _ => None,
            };
            let (direction, _turn) = match queue {
                TcpQueue::Live | TcpQueue::Mail => (&self.outbound, None),
                TcpQueue::PhoneSubmit => (&self.outbound, Some(self.phone_turn.lock().await)),
                TcpQueue::Receive => (&self.outbound, Some(self.receive_turn.lock().await)),
                TcpQueue::Recipient => (&self.outbound, Some(self.recipient_turn.lock().await)),
                TcpQueue::Ordinary => (&self.outbound, Some(self.ordinary_turn.lock().await)),
                TcpQueue::Inbound => (&self.inbound, None),
            };
            // Keep the same semaphore futures queued while eligibility changes.
            // An active connection can become idle after the initial capacity
            // check; only its actual owner can release the TCP permits.
            let acquisition = async {
                let class = if let Some(reserve) = reserve {
                    // The listener acquires before accept. Park it on inbound
                    // capacity so an idle listener never costs a common slot.
                    let (first, second) = if matches!(queue, TcpQueue::Inbound) {
                        (reserve, &self.common)
                    } else {
                        (&self.common, reserve)
                    };
                    tokio::select! {
                        biased;
                        permit = first.clone().acquire_owned() => permit,
                        permit = second.clone().acquire_owned() => permit,
                    }
                } else {
                    self.common.clone().acquire_owned().await
                }
                .map_err(|_| TransportError::AdmissionDenied)?;
                let directional = direction
                    .clone()
                    .acquire_owned()
                    .await
                    .map_err(|_| TransportError::AdmissionDenied)?;
                let shared = self
                    .total
                    .clone()
                    .acquire_owned()
                    .await
                    .map_err(|_| TransportError::AdmissionDenied)?;
                Ok(vec![directional, shared, class])
            };
            tokio::pin!(acquisition);
            loop {
                let changed = self.inbound_idle.changed.notified();
                tokio::pin!(changed);
                changed.as_mut().enable();
                let full = self.common.available_permits() == 0
                    && reserve.is_none_or(|r| r.available_permits() == 0);
                self.prepare_capacity(direction, full);
                tokio::select! {
                    result = &mut acquisition => return result,
                    _ = changed => {}
                }
            }
        })
        .await
        .map_err(|_| {
            if !matches!(queue, TcpQueue::Inbound) {
                self.report_outbound_capacity_timeout(waiting_since, queue);
            }
            DialFailure::Tcp.transport()
        })?;
        if result.is_ok() {
            crate::transport::diagnostics::record_message(|m| {
                let bucket = match queue {
                    TcpQueue::Live | TcpQueue::PhoneSubmit => &mut m.send_admission,
                    TcpQueue::Mail => &mut m.mail_admission,
                    _ => return,
                };
                bucket.observe(waiting_since.elapsed());
            });
        }
        result
    }

    /// Advisory only for retained group repair. An ordinary caller already
    /// waiting for capacity gets the next chance. Preserve warm reuse and the
    /// normal idle retirement path even when all shared leases are occupied.
    pub(in crate::node) fn group_repair_busy(&self) -> bool {
        if self.ordinary_turn.try_lock().is_err() {
            return true;
        }
        if self.common.available_permits() > 0 || !self.idle.lock().unwrap().is_empty() {
            return false;
        }
        let inbound = self.inbound_idle.state.lock().unwrap();
        inbound.entries.is_empty() && inbound.retiring.is_none()
    }

    // Sibling repairs can reach the turnstile together on one wake. Queue
    // behind existing callers only while shared capacity remains available.
    pub(in crate::node) async fn group_repair_ready(&self) -> bool {
        if !self.group_repair_busy() {
            return true;
        }
        if self.common.available_permits() == 0 {
            return false;
        }
        let Ok(_turn) =
            tokio::time::timeout(Duration::from_millis(25), self.ordinary_turn.lock()).await
        else {
            return false;
        };
        self.common.available_permits() > 0
    }

    pub(in crate::node) async fn outbound(
        &self,
    ) -> Result<Vec<OwnedSemaphorePermit>, TransportError> {
        self.acquire(TcpQueue::Ordinary).await
    }

    pub(super) async fn live_outbound(&self) -> Result<Vec<OwnedSemaphorePermit>, TransportError> {
        self.acquire(TcpQueue::Live).await
    }

    pub(super) async fn mail_outbound(&self) -> Result<Vec<OwnedSemaphorePermit>, TransportError> {
        self.acquire(TcpQueue::Mail).await
    }

    pub(in crate::node) async fn recipient_outbound(
        &self,
    ) -> Result<Vec<OwnedSemaphorePermit>, TransportError> {
        self.acquire(TcpQueue::Recipient).await
    }

    pub(in crate::node) async fn phone_outbound(
        &self,
    ) -> Result<Vec<OwnedSemaphorePermit>, TransportError> {
        self.acquire(TcpQueue::PhoneSubmit).await
    }

    pub(in crate::node) async fn receive_outbound(
        &self,
    ) -> Result<Vec<OwnedSemaphorePermit>, TransportError> {
        self.acquire(TcpQueue::Receive).await
    }

    /// After Noise authentication a parked conference control connection owns
    /// one dedicated lease. Ordinary RPC and mailbox watch budgets stay available.
    pub(in crate::node) fn conference_control_permit(&self) -> Option<OwnedSemaphorePermit> {
        self.conference_controls.clone().try_acquire_owned().ok()
    }

    /// Parked mailbox notification sockets have their own fixed budget. They
    /// never enter the sequential exchange pool or consume ordinary TCP slots.
    /// Each raced route retains its actual permit until its socket is dropped.
    pub(in crate::node) async fn watch_outbound(
        &self,
    ) -> Result<Vec<OwnedSemaphorePermit>, TransportError> {
        let permit = tokio::time::timeout(CAPACITY_WAIT, self.watches.clone().acquire_owned())
            .await
            .map_err(|_| DialFailure::Watch.transport())?
            .map_err(|_| TransportError::AdmissionDenied)?;
        Ok(vec![permit])
    }

    /// Speculative probes never queue behind real traffic or evict a warm
    /// channel. Leave headroom in both budgets at admission, without reserving
    /// capacity from fresh, interactive or recipient dials.
    pub(in crate::node) fn speculative_outbound(
        &self,
    ) -> Result<Vec<OwnedSemaphorePermit>, TransportError> {
        self.prune();
        let busy = || DialFailure::Historical.transport();
        let class = self
            .common
            .clone()
            .try_acquire_owned()
            .map_err(|_| busy())?;
        if self.common.available_permits() == 0 {
            return Err(busy());
        }
        let directional = self
            .outbound
            .clone()
            .try_acquire_owned()
            .map_err(|_| busy())?;
        let shared = self.total.clone().try_acquire_owned().map_err(|_| busy())?;
        if self.outbound.available_permits() == 0 || self.total.available_permits() == 0 {
            return Err(busy());
        }
        Ok(vec![directional, shared, class])
    }

    /// Fill the real budgets synchronously in saturation fixtures.
    #[cfg(test)]
    pub(in crate::node) fn try_outbound(&self) -> Option<Vec<OwnedSemaphorePermit>> {
        self.prepare_capacity(&self.outbound, false);
        let directional = self.outbound.clone().try_acquire_owned().ok()?;
        let shared = self.total.clone().try_acquire_owned().ok()?;
        Some(vec![directional, shared])
    }

    #[cfg(test)]
    pub(in crate::node) fn test_watch_available(&self) -> usize {
        self.watches.available_permits()
    }

    #[cfg(test)]
    pub(in crate::node) fn test_capacity_snapshot(&self) -> (usize, usize, usize, Option<usize>) {
        (
            self.total.available_permits(),
            self.inbound.available_permits(),
            self.outbound.available_permits(),
            self.idle.try_lock().ok().map(|idle| idle.len()),
        )
    }

    pub(in crate::node) async fn inbound(
        &self,
    ) -> Result<Vec<OwnedSemaphorePermit>, TransportError> {
        self.acquire(TcpQueue::Inbound).await
    }

    fn checkout(
        &self,
        protocol: SessionProtocol,
        address: SocketAddr,
        expected: &PublicIdentity,
        generation: u64,
    ) -> Option<SecureChannel<TcpStream>> {
        self.prune();
        let mut idle = self.idle.lock().unwrap();
        while let Some(index) = idle.iter().position(|entry| {
            entry.protocol == protocol
                && entry.address == address
                && entry.generation == generation
                && entry.channel.peer_identity() == expected
        }) {
            let entry = idle.swap_remove(index);
            if entry.channel.idle_tcp_alive() {
                return Some(entry.channel);
            }
        }
        None
    }

    pub(in crate::node) fn file_identity_scan_after(&self, peer: &PublicIdentity) -> Option<i64> {
        self.file_identity_scans
            .lock()
            .unwrap()
            .iter()
            .find(|(public, kind, _)| public == peer && *kind == 0)
            .and_then(|(_, _, value)| i64::try_from(*value).ok())
            .filter(|value| *value != 0)
    }

    pub(in crate::node) fn advance_file_identity_scan(
        &self,
        peer: &PublicIdentity,
        after: Option<i64>,
    ) {
        let mut scans = self.file_identity_scans.lock().unwrap();
        if let Some(index) = scans
            .iter()
            .position(|(public, kind, _)| public == peer && *kind == 0)
        {
            scans.remove(index);
        }
        if scans.len() >= MAX_ACCOUNT_CAPABILITIES {
            scans.pop_front();
        }
        scans.push_back((
            peer.clone(),
            0,
            after
                .and_then(|value| usize::try_from(value).ok())
                .unwrap_or(0),
        ));
    }

    /// Independent bounded cursors keep one peer's scan from skipping another's rows.
    pub(in crate::node) fn file_identity_scan_offset(
        &self,
        peer: &PublicIdentity,
        scan_kind: u8,
        total: usize,
        width: usize,
    ) -> usize {
        if total == 0 {
            return 0;
        }
        let mut scans = self.file_identity_scans.lock().unwrap();
        let old = scans
            .iter()
            .position(|(public, kind, _)| public == peer && *kind == scan_kind)
            .and_then(|index| scans.remove(index))
            .map_or(0, |(_, _, offset)| offset);
        if scans.len() >= MAX_ACCOUNT_CAPABILITIES {
            scans.pop_front();
        }
        let offset = old % total;
        scans.push_back((peer.clone(), scan_kind, (offset + width.min(total)) % total));
        offset
    }

    pub(in crate::node) fn file_identity_capability_due(&self, key: &PeerEndpointKey) -> bool {
        let mut entries = self.file_identity_unsupported.lock().unwrap();
        entries.retain(|(_, at)| at.elapsed() < ACCOUNT_CAPABILITY_COOLDOWN);
        !entries.iter().any(|(candidate, _)| candidate == key)
    }

    pub(in crate::node) fn note_file_identity_unsupported(&self, key: PeerEndpointKey) {
        let mut entries = self.file_identity_unsupported.lock().unwrap();
        entries.retain(|(candidate, at)| {
            candidate != &key && at.elapsed() < ACCOUNT_CAPABILITY_COOLDOWN
        });
        if entries.len() >= MAX_ACCOUNT_CAPABILITIES {
            entries.pop_front();
        }
        entries.push_back((key, Instant::now()));
    }

    pub(in crate::node) fn note_file_identity_supported(&self, key: &PeerEndpointKey) {
        self.file_identity_unsupported
            .lock()
            .unwrap()
            .retain(|(candidate, _)| candidate != key);
    }

    pub(in crate::node) fn account_capability_due(&self, key: &PeerEndpointKey) -> bool {
        let mut entries = self.account_unsupported.lock().unwrap();
        entries.retain(|(_, at)| at.elapsed() < ACCOUNT_CAPABILITY_COOLDOWN);
        !entries.iter().any(|(candidate, _)| candidate == key)
    }

    pub(in crate::node) fn note_account_unsupported(&self, key: PeerEndpointKey) {
        let mut entries = self.account_unsupported.lock().unwrap();
        entries.retain(|(candidate, at)| {
            candidate != &key && at.elapsed() < ACCOUNT_CAPABILITY_COOLDOWN
        });
        if entries.len() >= MAX_ACCOUNT_CAPABILITIES {
            entries.pop_front();
        }
        entries.push_back((key, Instant::now()));
    }

    pub(in crate::node) fn note_account_supported(&self, key: &PeerEndpointKey) {
        self.account_unsupported
            .lock()
            .unwrap()
            .retain(|(candidate, _)| candidate != key);
    }
}

/// Host dial outcomes cross the SDK's existing Noise(String) boundary here.
/// Keep stable spellings for older consumers. Unknown failures never authorize
/// replay or count as admission pressure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::node) enum DialFailure {
    Authentication,
    Tcp,
    Peer,
    Historical,
    HistoricalCooldown,
    SlowRouteCooldown,
    Watch,
    DialDeadline,
    RemoteTimeout,
}

impl DialFailure {
    fn label(self) -> &'static str {
        match self {
            Self::Authentication => "peer authentication capacity busy",
            Self::Tcp => "TCP connection capacity busy",
            Self::Peer => "peer socket capacity busy",
            Self::Historical => "historical route capacity busy",
            Self::SlowRouteCooldown => "slow route retry deferred",
            Self::HistoricalCooldown => "historical route retry deferred",
            Self::Watch => "mailbox watch capacity busy",
            Self::DialDeadline => "dial deadline exceeded",
            Self::RemoteTimeout => "dial timed out",
        }
    }

    pub(in crate::node) fn transport(self) -> TransportError {
        TransportError::Noise(self.label().into())
    }

    pub(super) fn peer_busy(error: &TransportError) -> bool {
        Self::classify(error) == Some(Self::Peer)
    }

    /// All candidates of a single dial use the same physical socket budget.
    /// Endpoint-specific admission failures still allow another route.
    pub(in crate::node) fn shared_budget_exhausted(error: &TransportError) -> bool {
        matches!(
            Self::classify(error),
            Some(Self::Tcp | Self::Peer | Self::Watch)
        )
    }

    pub(super) fn classify(error: &TransportError) -> Option<Self> {
        let TransportError::Noise(message) = error else {
            return None;
        };
        [
            Self::Authentication,
            Self::Tcp,
            Self::Peer,
            Self::Historical,
            Self::HistoricalCooldown,
            Self::SlowRouteCooldown,
            Self::Watch,
            Self::DialDeadline,
            Self::RemoteTimeout,
        ]
        .into_iter()
        .find(|kind| kind.label() == message)
    }
}

pub(in crate::node) fn local_capacity_busy(error: &TransportError) -> bool {
    matches!(
        DialFailure::classify(error),
        Some(
            DialFailure::Authentication
                | DialFailure::Tcp
                | DialFailure::Peer
                | DialFailure::Historical
                | DialFailure::HistoricalCooldown
                | DialFailure::SlowRouteCooldown
                | DialFailure::Watch
        )
    )
}

/// Only the deadline around the admitted TCP/Noise exchange signals a remote timeout.
pub(in crate::node) fn remote_dial_timed_out(error: &TransportError) -> bool {
    DialFailure::classify(error) == Some(DialFailure::RemoteTimeout)
}

pub(in crate::node) fn retryable_transport_error(error: &TransportError) -> bool {
    matches!(error, TransportError::Io(error) if matches!(error.kind(),
        std::io::ErrorKind::UnexpectedEof | std::io::ErrorKind::ConnectionReset |
        std::io::ErrorKind::BrokenPipe | std::io::ErrorKind::NotConnected |
        std::io::ErrorKind::ConnectionAborted))
}

pub(in crate::node) fn retryable_sync_error(error: &super::session::SessionError) -> bool {
    matches!(error, super::session::SessionError::Transport(error) if retryable_transport_error(error))
}

/// One caller-owned reconciliation budget. Only a previously used stream
/// may be replaced, once. No timers or retained permits live in this policy.
#[derive(Default)]
pub(in crate::node) struct SyncExchange {
    retry_pending: bool,
    retry_spent: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::node) enum SyncOrigin {
    Fresh,
    Reused,
    Replacement,
}

impl SyncExchange {
    pub(in crate::node) async fn dial(
        &mut self,
        node: &Node,
        peer: &crate::discovery::roster::PeerRecord,
    ) -> Result<(SecureChannel<TcpStream>, SyncOrigin), TransportError> {
        self.dial_for(
            node,
            peer,
            SessionProtocol::Sync,
            AuthenticationAdmission::Backpressure,
        )
        .await
    }

    pub(in crate::node) async fn dial_mailbox(
        &mut self,
        node: &Node,
        peer: &crate::discovery::roster::PeerRecord,
    ) -> Result<(SecureChannel<TcpStream>, SyncOrigin), TransportError> {
        self.dial_for(
            node,
            peer,
            SessionProtocol::Mailbox,
            AuthenticationAdmission::Mailbox,
        )
        .await
    }

    async fn dial_for(
        &mut self,
        node: &Node,
        peer: &crate::discovery::roster::PeerRecord,
        protocol: SessionProtocol,
        admission: AuthenticationAdmission,
    ) -> Result<(SecureChannel<TcpStream>, SyncOrigin), TransportError> {
        if std::mem::take(&mut self.retry_pending) {
            return node
                .privacy_dial_with_admission(peer.addr, &peer.public, admission)
                .await
                .map(|ch| (ch, SyncOrigin::Replacement));
        }
        node.privacy_dial_or_reuse(protocol, peer.addr, &peer.public, admission)
            .await
            .map(|(ch, reused)| {
                (
                    ch,
                    if reused {
                        SyncOrigin::Reused
                    } else {
                        SyncOrigin::Fresh
                    },
                )
            })
    }

    /// Only invoke at a caller-proven replay-safe boundary.
    pub(in crate::node) fn retry_closed(
        &mut self,
        origin: SyncOrigin,
        error: &super::session::SessionError,
    ) -> bool {
        if self.retry_spent || origin != SyncOrigin::Reused || !retryable_sync_error(error) {
            return false;
        }
        self.retry_spent = true;
        self.retry_pending = true;
        true
    }
}

impl Node {
    fn pooled_presence_current(
        &self,
        protocol: SessionProtocol,
        channel: &SecureChannel<TcpStream>,
    ) -> bool {
        let public = channel.peer_identity();
        let identity_only = channel.peer_announcement().is_none();
        // Resolve durable membership before taking roster/privacy locks.
        let certified = identity_only
            && !matches!(protocol, SessionProtocol::Directory(_))
            && self.certified_sibling(public);
        let generic_or_mailbox =
            matches!(protocol, SessionProtocol::Sync | SessionProtocol::Mailbox);
        if generic_or_mailbox && certified {
            return false;
        }
        let matches = |latest: &crate::discovery::Announce| {
            channel.peer_announcement().map_or_else(
                || {
                    latest.public() == *public
                        && match protocol {
                            SessionProtocol::Directory(_) => {
                                latest.post_office && latest.valid_presence()
                            }
                            SessionProtocol::Mailbox => {
                                latest.post_office && latest.account_cert.is_none()
                            }
                            SessionProtocol::Sync => {
                                !latest.post_office && latest.account_id().is_none()
                            }
                            SessionProtocol::Account => {
                                !latest.post_office
                                    && certified
                                    && latest.valid_presence()
                                    && latest.account_id().as_deref()
                                        == Some(self.account_id().as_str())
                            }
                        }
                },
                |authenticated| {
                    authenticated.public() == latest.public()
                        && authenticated.account_id() == latest.account_id()
                        && authenticated.post_office == latest.post_office
                },
            )
        };
        let latest = self
            .roster
            .lock()
            .expect("roster mutex not poisoned")
            .announcement(public)
            .cloned();
        // The dedicated office listener authenticates only its device. A
        // completed drain can keep that socket exclusively for another drain
        // while the same signed office role is still present in the roster.
        if protocol == SessionProtocol::Mailbox
            && latest
                .as_ref()
                .is_none_or(|a| !a.post_office || !a.valid_presence())
        {
            return false;
        }
        if latest.as_ref().is_some_and(|latest| !matches(latest)) {
            return false;
        }
        let state = self
            .privacy
            .state
            .read()
            .expect("privacy lock not poisoned");
        state.as_ref().is_none_or(|state| {
            // Generic identity-only Noise cannot stand in for a retained account pin,
            // including a pairing certificate with no cached announcement.
            if generic_or_mailbox
                && identity_only
                && (state.proofs.account_for(public).is_some()
                    || latest
                        .as_ref()
                        .is_some_and(|latest| !state.proofs.accepts_binding(latest)))
            {
                return false;
            }
            if protocol == SessionProtocol::Account
                && identity_only
                && (latest
                    .as_ref()
                    .is_some_and(|latest| !state.proofs.accepts_binding(latest))
                    || state
                        .proofs
                        .account_for(public)
                        .is_some_and(|account| account != self.account_id()))
            {
                return false;
            }
            channel
                .peer_announcement()
                .is_none_or(|authenticated| state.proofs.accepts_binding(authenticated))
                && state
                    .proofs
                    .by_author(&public.ed25519_pub)
                    .is_none_or(|latest| matches(&latest))
        })
    }

    /// Only sequential-sync protocols may check out a retained channel. The
    /// ordinary privacy_dial intentionally stays fresh for first-frame protocols.
    pub(in crate::node) async fn privacy_sync_dial(
        &self,
        addr: SocketAddr,
        expected: &PublicIdentity,
    ) -> Result<SecureChannel<TcpStream>, TransportError> {
        self.privacy_sync_dial_with_reuse(addr, expected)
            .await
            .map(|(channel, _)| channel)
    }

    pub(in crate::node) async fn privacy_sync_dial_with_reuse(
        &self,
        addr: SocketAddr,
        expected: &PublicIdentity,
    ) -> Result<(SecureChannel<TcpStream>, bool), TransportError> {
        self.privacy_sync_dial_with_admission(addr, expected, AuthenticationAdmission::Backpressure)
            .await
    }

    pub(in crate::node) async fn privacy_delivery_sync_dial_with_reuse(
        &self,
        addr: SocketAddr,
        expected: &PublicIdentity,
    ) -> Result<(SecureChannel<TcpStream>, bool), TransportError> {
        self.privacy_sync_dial_with_admission(
            addr,
            expected,
            AuthenticationAdmission::RouteProgress,
        )
        .await
    }

    pub(in crate::node) async fn privacy_sync_dial_with_admission(
        &self,
        addr: SocketAddr,
        expected: &PublicIdentity,
        admission: AuthenticationAdmission,
    ) -> Result<(SecureChannel<TcpStream>, bool), TransportError> {
        self.privacy_dial_or_reuse(SessionProtocol::Sync, addr, expected, admission)
            .await
    }

    async fn privacy_dial_or_reuse(
        &self,
        protocol: SessionProtocol,
        addr: SocketAddr,
        expected: &PublicIdentity,
        admission: AuthenticationAdmission,
    ) -> Result<(SecureChannel<TcpStream>, bool), TransportError> {
        if let Some(channel) = self
            .checkout_reusable_channel(protocol, addr, expected)
            .await?
        {
            return Ok((channel, true));
        }
        let channel = self
            .privacy_dial_with_admission(addr, expected, admission)
            .await?;
        Ok((channel, false))
    }

    pub(in crate::node) fn peer_endpoint_key(
        &self,
        mut addr: SocketAddr,
        expected: &PublicIdentity,
    ) -> PeerEndpointKey {
        addr.set_ip(crate::transport::net::canonical_peer_ip(addr.ip()));
        PeerEndpointKey {
            identity: expected.clone(),
            address: addr,
            generation: self
                .privacy
                .generation
                .load(std::sync::atomic::Ordering::SeqCst),
        }
    }

    /// Remember an actually authenticated fallback for this precise dial input.
    /// A different explicit listener must not inherit another endpoint's affinity.
    pub(in crate::node) fn note_dialed_route(
        &self,
        requested: SocketAddr,
        channel: &SecureChannel<TcpStream>,
    ) {
        let (Ok(actual), Some(generation)) = (channel.tcp_peer_addr(), channel.host_generation())
        else {
            return;
        };
        let mut key = self.peer_endpoint_key(requested, channel.peer_identity());
        key.generation = generation;
        self.sessions
            .remember_authenticated_route(key, actual, Instant::now());
    }

    pub(in crate::node) async fn checkout_reusable_channel(
        &self,
        protocol: SessionProtocol,
        mut addr: SocketAddr,
        expected: &PublicIdentity,
    ) -> Result<Option<SecureChannel<TcpStream>>, TransportError> {
        addr.set_ip(crate::transport::net::canonical_peer_ip(addr.ip()));
        {
            let _operation = self.privacy.gate.read().await;
            let generation = self
                .privacy
                .generation
                .load(std::sync::atomic::Ordering::SeqCst);
            let checkout = |endpoint| {
                self.sessions
                    .checkout(protocol, endpoint, expected, generation)
                    .filter(|channel| self.pooled_presence_current(protocol, channel))
            };
            // Most checkouts use the requested endpoint. Resolve current routes only
            // when an authenticated alternate endpoint could actually be reused.
            let channel = checkout(addr).or_else(|| {
                let key = PeerEndpointKey {
                    identity: expected.clone(),
                    address: addr,
                    generation,
                };
                let alternate = self
                    .sessions
                    .route_affinities
                    .lock()
                    .unwrap()
                    .iter()
                    .find(|(candidate, _, _)| candidate == &key)
                    .map(|(_, actual, _)| *actual)
                    .filter(|actual| *actual != addr)?;
                let announce = self.roster.lock().unwrap().announcement(expected).cloned();
                let permitted = self.privacy_route_candidates(addr, expected, announce.as_ref());
                permitted
                    .contains(&alternate)
                    .then(|| checkout(alternate))
                    .flatten()
            });
            if let Some(channel) = channel {
                if !self.account_allowed(expected, channel.peer_announcement())
                    && !self
                        .group_member(expected)
                        .map_err(|error| TransportError::Io(std::io::Error::other(error)))?
                    && !self.group_departure_peer(expected)
                {
                    return Err(TransportError::AdmissionDenied);
                }
                self.note_dialed_route(addr, &channel);
                return Ok(Some(channel));
            }
            // A valid new certificate or role announcement invalidates the old
            // auth snapshot. Drop it and require a fresh, verified handshake.
        }
        Ok(None)
    }

    /// The caller must have consumed a successful complete sync exchange. On
    /// cancellation, malformed replies or I/O errors, simply drop the channel.
    /// Only call after a successful terminal response, before reading a new
    /// frame. Ready bytes win a retirement race; registration ends before recv.
    pub(in crate::node) async fn recv_inbound_reuse(
        &self,
        channel: &mut SecureChannel<TcpStream>,
    ) -> Result<InboundReuse, TransportError> {
        if let Some((registration, retire)) = self.sessions.register_inbound_idle()
            && let Some(retired) = wait_registered_inbound(channel, registration, retire).await?
        {
            return Ok(InboundReuse::Retired(retired));
        }
        channel.recv().await.map(InboundReuse::Frame)
    }

    pub(in crate::node) fn recycle_sync_channel(&self, channel: SecureChannel<TcpStream>) {
        self.recycle_channel(SessionProtocol::Sync, channel);
    }

    pub(in crate::node) fn recycle_account_channel(&self, channel: SecureChannel<TcpStream>) {
        self.recycle_channel(SessionProtocol::Account, channel);
    }

    pub(in crate::node) fn recycle_channel(
        &self,
        protocol: SessionProtocol,
        channel: SecureChannel<TcpStream>,
    ) {
        let Some(generation) = channel.host_generation() else {
            return;
        };
        if !channel.io_admitted() || !channel.idle_tcp_alive() {
            return;
        }
        let Ok(address) = channel.tcp_peer_addr() else {
            return;
        };
        let mut idle = self.sessions.idle.lock().unwrap();
        if matches!(protocol, SessionProtocol::Directory(epoch) if epoch != self.bridge_generation.load(std::sync::atomic::Ordering::Acquire))
        {
            return;
        }
        // Keep at most one idle channel per exact identity/route. Do not keep
        // the final outbound slot idle while other work is awaiting capacity.
        // A reserved connection must never become an ordinary warm lease.
        if channel
            .reception_capacity()
            .iter()
            .any(|p| self.sessions.is_reserved(p))
            || self.sessions.common.available_permits() == 0
            || self.sessions.outbound.available_permits() == 0
            || self.sessions.total.available_permits() == 0
        {
            return;
        }
        idle.retain(|entry| {
            // Sync and mailbox callers have distinct admission evidence but
            // share one idle socket slot per route.
            let same_slot = entry.protocol == protocol
                || matches!(
                    (entry.protocol, protocol),
                    (SessionProtocol::Sync, SessionProtocol::Mailbox)
                        | (SessionProtocol::Mailbox, SessionProtocol::Sync)
                );
            !(same_slot
                && entry.address == address
                && entry.channel.peer_identity() == channel.peer_identity())
        });
        let returned = Instant::now();
        let weak = Arc::downgrade(&self.sessions.idle);
        let expiry = tokio::spawn(async move {
            tokio::time::sleep(IDLE_TTL).await;
            if let Some(idle) = weak.upgrade() {
                idle.lock()
                    .unwrap()
                    .retain(|entry| entry.returned.elapsed() < IDLE_TTL);
            }
        });
        idle.push(Idle {
            protocol,
            address,
            generation,
            returned,
            channel,
            _expiry: ExpiryTask(expiry.abort_handle()),
        });
        drop(idle);
        self.sessions.peer_idle.notify_waiters();
    }
}

#[cfg(test)]
mod tests {
    use super::HistoricalPacing::Speculative;
    use super::*;

    #[test]
    fn sync_exchange_spends_only_one_replacement_on_reused_transport_closure() {
        use super::super::session::SessionError;
        let mut exchange = SyncExchange::default();
        let closed =
            SessionError::Transport(TransportError::Io(std::io::ErrorKind::UnexpectedEof.into()));
        assert!(!exchange.retry_closed(SyncOrigin::Fresh, &closed));
        assert!(!exchange.retry_closed(SyncOrigin::Reused, &SessionError::UnexpectedMessage));
        assert!(!exchange.retry_closed(
            SyncOrigin::Reused,
            &SessionError::Transport(TransportError::AdmissionDenied)
        ));
        assert!(exchange.retry_closed(SyncOrigin::Reused, &closed));
        assert!(!exchange.retry_closed(SyncOrigin::Replacement, &closed));
        assert!(!exchange.retry_closed(SyncOrigin::Reused, &closed));
    }

    #[tokio::test(start_paused = true)]
    async fn dial_phase_counts_release_on_cancellation() {
        let pool = SessionPool::default();
        let connecting = pool.connecting();
        let pending = async {
            let _auth = pool.authenticating();
            assert_eq!(pool.connecting.active(), 1);
            assert_eq!(pool.authenticating.active(), 1);
            std::future::pending::<()>().await
        };
        assert!(tokio::time::timeout(CAPACITY_WAIT, pending).await.is_err());
        assert_eq!(pool.authenticating.active(), 0);
        drop(connecting);
        assert_eq!(pool.connecting.active(), 0);
    }

    #[tokio::test]
    async fn conference_control_leases_preserve_mailbox_and_ordinary_connection_capacity() {
        let pool = SessionPool::default();
        let mut controls = Vec::new();
        for _ in 0..MAX_CONFERENCE_CONTROLS {
            controls.push(pool.conference_control_permit().unwrap());
        }
        assert!(pool.conference_control_permit().is_none());
        let ordinary: Vec<_> = (0..MAX_DIRECTION_CONNECTIONS)
            .map(|_| pool.try_outbound().unwrap())
            .collect();
        let mut watches = Vec::new();
        for _ in 0..MAX_WATCH_CONNECTIONS {
            watches.push(pool.watch_outbound().await.unwrap())
        }
        drop(controls.pop());
        assert!(pool.conference_control_permit().is_some());
        assert_eq!(ordinary.len(), MAX_DIRECTION_CONNECTIONS);
    }

    #[tokio::test]
    async fn parked_mailbox_watches_preserve_normal_capacity_and_release_on_drop() {
        let pool = SessionPool::default();
        let mut watches = Vec::new();
        for _ in 0..4 {
            watches.push(pool.watch_outbound().await.unwrap());
        }
        assert_eq!(pool.test_capacity_snapshot().0, MAX_TCP_CONNECTIONS);
        let mut ordinary = Vec::new();
        for _ in 0..MAX_DIRECTION_CONNECTIONS {
            ordinary.push(pool.try_outbound().unwrap());
        }
        let inbound = [pool.inbound().await.unwrap(), pool.inbound().await.unwrap()];
        assert_eq!(pool.test_capacity_snapshot().0, 0);
        assert!(
            tokio::time::timeout(Duration::from_millis(10), pool.watch_outbound())
                .await
                .is_err()
        );
        drop(watches.pop());
        watches.push(pool.watch_outbound().await.unwrap());
        drop(watches);
        drop(ordinary);
        drop(inbound);
        assert_eq!(pool.test_capacity_snapshot().0, MAX_TCP_CONNECTIONS);
        let mut restored = Vec::new();
        for _ in 0..4 {
            restored.push(pool.watch_outbound().await.unwrap());
        }
    }

    #[tokio::test(start_paused = true)]
    async fn group_repair_waits_only_for_a_brief_ordinary_turn_with_capacity() {
        let pool = SessionPool::default();
        let guard = pool.ordinary_turn.lock().await;
        let mut ready = Box::pin(pool.group_repair_ready());
        assert!(futures_util::poll!(&mut ready).is_pending());
        drop(guard);
        assert!(ready.await);
        let guard = pool.ordinary_turn.lock().await;
        let start = tokio::time::Instant::now();
        assert!(!pool.group_repair_ready().await);
        assert_eq!(start.elapsed(), Duration::from_millis(25));
        drop(guard);
        assert!(pool.group_repair_ready().await);
    }

    #[tokio::test(start_paused = true)]
    async fn group_repair_yields_to_ordinary_waiters_and_live_priority_expires() {
        let pool = SessionPool::default();
        let mut held = Vec::new();
        for _ in 0..SHARED_TCP {
            held.push(pool.outbound().await.unwrap());
        }
        assert!(pool.group_repair_busy());
        assert!(matches!(
            futures_util::poll!(Box::pin(pool.group_repair_ready())),
            std::task::Poll::Ready(false)
        ));
        let mut pending = Box::pin(pool.outbound());
        assert!(futures_util::poll!(&mut pending).is_pending());
        held.pop();
        assert!(pool.group_repair_busy());
        drop(pending.await.unwrap());
        assert!(!pool.group_repair_busy());
        live_chat_until(Instant::now() + Duration::from_secs(15), async {
            assert!(is_live_chat());
            assert!(!tokio::spawn(async { is_live_chat() }).await.unwrap());
        })
        .await;
        live_chat_until(Instant::now(), async {
            assert!(!is_live_chat());
        })
        .await;
        assert!(!is_live_chat());
    }

    #[tokio::test(start_paused = true)]
    async fn common_capacity_comparison_keeps_reservations_fixed_under_stalled_work() {
        // Same twelve long requests and twelve short requests in every run.
        // Isolate common capacity by leaving the other admission limits fixed.
        for common in [4, 12, SHARED_TCP] {
            let pool = SessionPool {
                common: Arc::new(Semaphore::new(common)),
                ..SessionPool::default()
            };
            let mut slow = Vec::new();
            for _ in 0..12 {
                slow.push(pool.outbound().await);
            }
            assert_eq!(slow.iter().filter(|r| r.is_ok()).count(), common.min(12));
            let burst = futures_util::future::join_all((0..12).map(|_| pool.outbound())).await;
            assert_eq!(
                burst.iter().filter(|r| r.is_ok()).count(),
                if common == SHARED_TCP { 12 } else { 0 }
            );
            drop((slow, burst));
            assert_eq!(pool.common.available_permits(), common);
            assert_eq!(pool.total.available_permits(), MAX_TCP_CONNECTIONS);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn background_saturation_preserves_send_mail_and_inbound_until_socket_drop() {
        let pool = SessionPool::default();
        let incoming = [pool.inbound().await.unwrap(), pool.inbound().await.unwrap()];
        let mut held = Vec::new();
        for _ in 0..SHARED_TCP {
            held.push(pool.outbound().await.unwrap());
        }
        let mut queued = Box::pin(pool.outbound());
        assert!(futures_util::poll!(&mut queued).is_pending());
        assert!(pool.speculative_outbound().is_err());
        let start = tokio::time::Instant::now();
        let direct = [
            pool.live_outbound().await.unwrap(),
            pool.live_outbound().await.unwrap(),
            pool.live_outbound().await.unwrap(),
            pool.mail_outbound().await.unwrap(),
        ];
        assert!(
            held.iter()
                .flatten()
                .all(|permit| !pool.is_reserved(permit))
        );
        for permits in &direct {
            assert_eq!(permits.iter().filter(|p| pool.is_reserved(p)).count(), 1);
        }
        let relay = pool.phone_outbound().await.unwrap();
        let mail = pool.mail_outbound().await.unwrap();
        assert_eq!(start, tokio::time::Instant::now());
        assert_eq!(pool.total.available_permits(), 0);
        let mut cancelled = Box::pin(pool.live_outbound());
        assert!(futures_util::poll!(&mut cancelled).is_pending());
        drop(cancelled);
        drop(mail);
        assert!(futures_util::poll!(&mut queued).is_pending());
        let mut short_file = Box::pin(pool.receive_outbound());
        assert!(futures_util::poll!(&mut short_file).is_pending());
        drop(short_file);
        let mail = pool.mail_outbound().await.unwrap();
        drop((direct, relay, mail, incoming));
        assert!(futures_util::poll!(&mut queued).is_pending());
        drop(held.pop());
        drop(queued.await.unwrap());
        drop(held);
        assert_eq!(pool.common.available_permits(), SHARED_TCP);
        assert_eq!(pool.send.available_permits(), CHAT_SEND);
        assert_eq!(pool.mail.available_permits(), MAIL_RECEIVE);
        assert_eq!(pool.incoming.available_permits(), INCOMING);
        assert_eq!(pool.total.available_permits(), MAX_TCP_CONNECTIONS);
    }

    #[tokio::test(start_paused = true)]
    async fn speculative_probes_yield_the_last_slot_and_release_partial_acquisitions() {
        let pool = SessionPool::default();
        for shared in [false, true] {
            let mut active = if shared {
                (1..MAX_TCP_CONNECTIONS)
                    .map(|_| vec![pool.total.clone().try_acquire_owned().unwrap()])
                    .collect::<Vec<_>>()
            } else {
                (1..MAX_DIRECTION_CONNECTIONS)
                    .map(|_| pool.try_outbound().unwrap())
                    .collect()
            };
            let before = pool.test_capacity_snapshot();
            assert!(local_capacity_busy(
                &pool.speculative_outbound().unwrap_err()
            ));
            assert_eq!(pool.test_capacity_snapshot(), before);
            drop(pool.recipient_outbound().await.unwrap());
            drop(active.pop());
            let probe = pool.speculative_outbound().unwrap();
            drop(pool.recipient_outbound().await.unwrap());
            drop(probe);
            drop(active);
            assert_eq!(pool.total.available_permits(), MAX_TCP_CONNECTIONS);
            assert_eq!(pool.outbound.available_permits(), MAX_DIRECTION_CONNECTIONS);
        }
    }

    fn historical_key() -> PeerEndpointKey {
        PeerEndpointKey {
            identity: crate::identity::device::DeviceIdentity::generate().public(),
            address: "127.0.0.1:47479".parse().unwrap(),
            generation: 1,
        }
    }

    #[test]
    fn historical_probe_backoff_preserves_ordinary_recovery_and_does_not_slide() {
        use HistoricalPacing::{Speculative, Standard};
        let pool = SessionPool::default();
        let key = historical_key();
        let mut now = Instant::now();
        let sec = Duration::from_secs;
        for (prior, delay) in [300, 600, 1200, 1200].into_iter().enumerate() {
            let mut attempt = pool
                .historical_authentication(&key, 1, Speculative, now)
                .unwrap();
            assert_eq!(attempt.prior_failures, prior as u32);
            now += sec(10);
            attempt.complete(false, now);
            assert!(pool.historical_probe_deferred(&key, 1, now + sec(delay - 1)));
            assert!(!pool.historical_probe_deferred(&key, 2, now));
            let mut changed = key.clone();
            changed.generation += 1;
            assert!(!pool.historical_probe_deferred(&changed, 1, now));
            assert!(
                pool.historical_authentication(&key, 1, Standard, now + sec(299))
                    .is_err()
            );
            if delay > 300 {
                // A protected request can still recover at the ordinary deadline.
                drop(
                    pool.historical_authentication(&key, 1, Standard, now + sec(300))
                        .unwrap(),
                );
                assert!(
                    pool.historical_authentication(&key, 1, Speculative, now + sec(delay - 1))
                        .is_err()
                );
            }
            now += sec(delay);
            assert!(!pool.historical_probe_deferred(&key, 1, now));
        }
        let mut attempt = pool
            .historical_authentication(&key, 1, Speculative, now)
            .unwrap();
        attempt.complete(false, now);
        pool.authentication_succeeded(&key.identity, key.address, Duration::from_millis(1));
        assert!(!pool.historical_probe_deferred(&key, 1, now));
        assert!(
            pool.historical_authentication(&key, 1, Speculative, now)
                .is_ok()
        );
    }

    #[test]
    fn failed_unchanged_historical_authentication_waits_for_sparse_repair() {
        let pool = SessionPool::default();
        let key = historical_key();
        let now = Instant::now();
        let mut attempt = pool
            .historical_authentication(&key, 1, Speculative, now)
            .unwrap();
        attempt.complete(false, now);
        for elapsed in [31, 60, 120, 299] {
            assert!(
                pool.historical_authentication(
                    &key,
                    1,
                    Speculative,
                    now + Duration::from_secs(elapsed)
                )
                .is_err(),
                "unchanged failed historical endpoint retried after {elapsed}s"
            );
        }
        assert!(
            pool.historical_authentication(&key, 1, Speculative, now + Duration::from_secs(301))
                .is_ok(),
            "sparse repair must still recover an endpoint without new discovery"
        );
    }

    #[test]
    fn historical_authentication_retains_cancelled_work_without_learning_failure() {
        let pool = SessionPool::default();
        let key = historical_key();
        let now = Instant::now();
        drop(
            pool.historical_authentication(&key, 1, Speculative, now)
                .unwrap(),
        );
        assert!(
            pool.historical_authentication(&key, 1, Speculative, now)
                .is_err()
        );
        let mut attempt = pool
            .historical_authentication(&key, 1, Speculative, now + Duration::from_secs(6))
            .unwrap();
        attempt.complete(false, now + Duration::from_secs(6));
        assert!(
            pool.historical_authentication(&key, 1, Speculative, now + Duration::from_secs(35))
                .is_err()
        );
        assert!(
            pool.historical_authentication(&key, 1, Speculative, now + Duration::from_secs(307))
                .is_ok()
        );
    }

    #[test]
    fn historical_authentication_scope_and_late_cancellation_preserve_recovery() {
        let pool = SessionPool::default();
        let key = historical_key();
        let now = Instant::now();
        let mut first = pool
            .historical_authentication(&key, 1, Speculative, now)
            .unwrap();
        first.complete(false, now);
        let mapped = PeerEndpointKey {
            address: "[::ffff:127.0.0.1]:47479".parse().unwrap(),
            ..key.clone()
        };
        assert!(
            pool.historical_authentication(&mapped, 1, Speculative, now)
                .is_err(),
            "mapped addresses share the same failed endpoint"
        );
        for changed in [
            PeerEndpointKey {
                address: "127.0.0.1:47480".parse().unwrap(),
                ..key.clone()
            },
            PeerEndpointKey {
                generation: 2,
                ..key.clone()
            },
            PeerEndpointKey {
                identity: crate::identity::device::DeviceIdentity::generate().public(),
                ..key.clone()
            },
        ] {
            assert!(
                pool.historical_authentication(&changed, 1, Speculative, now)
                    .is_ok()
            );
        }
        // A changed network replaces this route's reservation. The old guard
        // must not defer that replacement when it later retires.
        let old = pool
            .historical_authentication(&key, 2, Speculative, now)
            .unwrap();
        let mut newer = pool
            .historical_authentication(&key, 3, Speculative, now)
            .unwrap();
        drop(old);
        newer.complete(true, now);
        assert!(
            pool.historical_authentication(&key, 3, Speculative, now)
                .is_ok()
        );
        pool.authentication_succeeded(&key.identity, key.address, Duration::from_millis(5));
        assert!(
            pool.historical_authentication(&key, 3, Speculative, now)
                .is_ok(),
            "a real authenticated recovery clears earlier pacing"
        );
    }

    #[test]
    fn historical_rotation_keeps_first_failure_until_extended_pacing_starts() {
        let pool = SessionPool::default();
        let mut key = historical_key();
        let start = Instant::now();
        let mut attempts = [0; 6];
        for i in 0..384 * attempts.len() {
            key.address.set_port(1 + (i % 384) as u16);
            let at = start + Duration::from_millis(i as u64 * 1500);
            if pool.historical_probe_deferred(&key, 1, at) {
                continue;
            }
            attempts[i / 384] += 1;
            pool.historical_authentication(&key, 1, Speculative, at)
                .unwrap()
                .complete(false, at);
        }
        assert_eq!(attempts, [384, 384, 0, 384, 0, 0]);
        assert!(!pool.historical_probe_deferred(&key, 2, start + Duration::from_secs(3500)));
    }

    #[test]
    fn historical_churn_reclaims_expired_before_extended_probe_backoff() {
        let pool = SessionPool::default();
        let now = Instant::now();
        let key = historical_key();
        for at in [now, now + HISTORICAL_REPAIR] {
            pool.historical_authentication(&key, 1, Speculative, at)
                .unwrap()
                .complete(false, at);
        }
        let mut other = key.clone();
        for port in 1..HISTORICAL_HINTS as u16 {
            other.address.set_port(port);
            // Local deferrals fill the retained inventory in small cohorts
            // without exceeding the separate limit on active cooldowns.
            let at = now + HISTORICAL_REPAIR + Duration::from_secs(1 + u64::from(port / 200) * 10);
            let attempt = pool
                .historical_authentication(&other, 1, Speculative, at)
                .unwrap();
            attempt.retries.lock().unwrap().defer(
                &attempt.key,
                attempt.token,
                Duration::from_secs(5),
                at,
            );
        }
        // All shared deadlines expired. Only the oldest still has a longer pause.
        let at = now + HISTORICAL_REPAIR * 2 + Duration::from_secs(2);
        other.address.set_port(HISTORICAL_HINTS as u16);
        pool.historical_authentication(&other, 1, Speculative, at)
            .unwrap()
            .complete(false, at);
        assert!(pool.historical_probe_deferred(&key, 1, at));
        assert!(!pool.historical_probe_deferred(&key, 2, at));
        assert!(!pool.historical_probe_deferred(&key, 1, now + HISTORICAL_REPAIR * 3));
        assert!(
            pool.historical_authentication(&key, 1, HistoricalPacing::Standard, at)
                .is_ok()
        );
    }

    #[test]
    fn historical_authentication_retry_inventory_is_bounded_and_reclaims_expired_slots() {
        let pool = SessionPool::default();
        let now = Instant::now();
        let mut key = historical_key();
        let mut held = Vec::new();
        for index in 0..256u64 {
            key.identity.ed25519_pub[..8].copy_from_slice(&index.to_le_bytes());
            held.push(
                pool.historical_authentication(&key, 1, Speculative, now)
                    .unwrap(),
            );
        }
        key.identity.ed25519_pub[..8].copy_from_slice(&256u64.to_le_bytes());
        let error = pool
            .historical_authentication(&key, 1, Speculative, now)
            .err()
            .unwrap();
        assert!(
            local_capacity_busy(&error),
            "hint capacity is not a remote failure"
        );
        drop(held);
        assert!(
            pool.historical_authentication(&key, 1, Speculative, now + Duration::from_secs(6))
                .is_ok()
        );
    }

    fn timing(seconds: u64) -> AuthenticationTiming {
        AuthenticationTiming {
            elapsed: Duration::from_secs(seconds),
            returned: Duration::from_secs(seconds),
            budget: Duration::from_secs(10),
            ..Default::default()
        }
    }

    #[test]
    fn slow_authentication_keeps_the_longest_attempt_offsets_together() {
        let now = Instant::now();
        let mut diagnostics = SlowAuthenticationDiagnostics::default();
        diagnostics
            .observe(now, timing(3), false, false, false)
            .unwrap();
        let late = AuthenticationTiming {
            elapsed: Duration::from_secs(178),
            budget: Duration::from_secs(20),
            armed: Duration::from_millis(4),
            tcp_ready: Some(Duration::from_millis(30)),
            returned: Duration::from_secs(175),
            expired: true,
        };
        assert!(diagnostics.observe(now, late, false, true, false).is_none());
        let report = diagnostics
            .observe(
                now + SLOW_AUTHENTICATION_REPORT_INTERVAL,
                timing(9),
                true,
                false,
                false,
            )
            .unwrap();
        assert_eq!(report.longest, late);
        assert_eq!(report.failures, 1);
        assert_eq!(report.attempts, 2);
    }

    #[test]
    fn slow_authentication_diagnostics_coalesce_background_and_preserve_interactive_reports() {
        let now = Instant::now();
        let mut diagnostics = SlowAuthenticationDiagnostics::default();
        assert!(
            diagnostics
                .observe(now, timing(1), false, true, false)
                .is_none()
        );
        assert_eq!(
            diagnostics.observe(now, timing(10), false, true, false),
            Some(SlowAuthenticationSummary {
                attempts: 1,
                failures: 1,
                historical: 1,
                longest: timing(10)
            })
        );
        assert!(
            diagnostics
                .observe(now + Duration::from_secs(1), timing(10), false, true, false)
                .is_none()
        );
        assert!(
            diagnostics
                .observe(now + Duration::from_secs(2), timing(3), true, false, false)
                .is_none()
        );
        assert_eq!(
            diagnostics
                .observe(
                    now + Duration::from_secs(299),
                    timing(4),
                    false,
                    false,
                    true
                )
                .unwrap()
                .attempts,
            1
        );
        assert_eq!(
            diagnostics.observe(
                now + Duration::from_secs(300),
                timing(8),
                false,
                true,
                false
            ),
            Some(SlowAuthenticationSummary {
                attempts: 3,
                failures: 2,
                historical: 2,
                longest: timing(10)
            })
        );
        assert!(
            diagnostics
                .observe(
                    now + Duration::from_secs(301),
                    timing(10),
                    false,
                    true,
                    false
                )
                .is_none(),
            "interactive reports never reset the background limit"
        );
        let mut independent = SlowAuthenticationDiagnostics::default();
        assert!(
            independent
                .observe(now, timing(3), false, false, false)
                .is_some()
        );
    }

    #[test]
    fn slow_authentication_diagnostics_bound_pending_counters_without_allocating_routes() {
        let now = Instant::now();
        let mut diagnostics = SlowAuthenticationDiagnostics {
            next_report: Some(now + Duration::from_secs(300)),
            pending: SlowAuthenticationSummary {
                attempts: u64::MAX,
                failures: u64::MAX,
                historical: u64::MAX,
                longest: timing(10),
            },
        };
        assert!(
            diagnostics
                .observe(now, timing(3), false, true, false)
                .is_none()
        );
        assert_eq!(
            diagnostics
                .observe(
                    now + Duration::from_secs(300),
                    timing(3),
                    false,
                    true,
                    false
                )
                .unwrap()
                .attempts,
            u64::MAX
        );
    }

    #[tokio::test]
    async fn historical_budget_is_shared_and_cancellation_releases_actual_owner() {
        let pool = Arc::new(SessionPool::default());
        let first = pool.historical_dial().unwrap();
        let second = pool.historical_dial().unwrap();
        assert!(!pool.historical_capacity_available());
        assert!(local_capacity_busy(&pool.historical_dial().unwrap_err()));
        // Historical pressure cannot consume the independent global/directional
        // capacity needed by fresh peers and explicit interactive operations.
        let live = pool.outbound().await.unwrap();
        let task = tokio::spawn(async move {
            let _owner = second;
            std::future::pending::<()>().await;
        });
        task.abort();
        let _ = task.await;
        assert!(pool.historical_capacity_available());
        assert!(pool.historical_dial().is_ok());
        drop(first);
        drop(live);
        assert_eq!(pool.historical.available_permits(), 2);
    }

    #[test]
    fn slow_route_retry_keeps_full_recovery_attempts_and_forgets_stale_failures() {
        let pool = SessionPool::default();
        let key = authentication_key(1);
        let mut now = Instant::now();
        for short in [false, true, true, false, true] {
            pool.note_slow_route(&key, 2, None, now);
            now += Duration::from_secs(20);
            assert_eq!(pool.short_connect_retry(&key, 2, now), short);
            assert!(!pool.short_connect_retry(&key, 3, now));
            let mut changed = key.clone();
            changed.address.set_port(2);
            assert!(!pool.short_connect_retry(&changed, 2, now));
            changed = key.clone();
            changed.generation += 1;
            assert!(!pool.short_connect_retry(&changed, 2, now));
        }
        now += SLOW_ROUTE_MEMORY;
        assert!(!pool.short_connect_retry(&key, 2, now));
        pool.note_slow_route(&key, 2, None, now);
        assert!(!pool.short_connect_retry(&key, 2, now));
        pool.note_slow_route(&key, 2, None, now);
        assert!(pool.short_connect_retry(&key, 2, now));
        pool.authentication_succeeded(&key.identity, key.address, Duration::from_millis(50));
        assert!(!pool.short_connect_retry(&key, 2, now));
    }

    #[test]
    fn slow_route_sustained_failure_limits_speculative_attempts_without_renewing_on_skip() {
        let pool = SessionPool::default();
        let key = authentication_key(1);
        let start = Instant::now();
        let mut attempts = Vec::new();
        // Even with a producer every second, a skip cannot push out recovery.
        for second in 0..300 {
            let now = start + Duration::from_secs(second);
            if !pool.slow_route_paused(&key, 2, now) {
                attempts.push(second);
                pool.note_slow_route(&key, 2, Some(Duration::from_millis(10)), now);
            }
        }
        assert!((9..=10).contains(&attempts.len()), "{attempts:?}");
        let last = start + Duration::from_secs(*attempts.last().unwrap());
        assert!(pool.slow_route_paused(&key, 2, last + Duration::from_secs(59)));
        assert!(!pool.slow_route_paused(&key, 2, last + Duration::from_secs(60)));
        assert!(!pool.slow_route_paused(&key, 3, last));
        pool.authentication_succeeded(&key.identity, key.address, Duration::from_millis(10));
        assert!(!pool.slow_route_paused(&key, 2, last));
    }

    #[test]
    fn slow_connect_retry_bounds_one_hour_of_repeated_speculative_tcp_failures() {
        let pool = SessionPool::default();
        let key = authentication_key(1);
        let start = Instant::now();
        let mut next = 0;
        let mut attempts = Vec::new();
        // A fresh producer every second, one failed four-second TCP connect
        // at a time. Only real attempts may advance the failure streak.
        for second in 0..3600 {
            let now = start + Duration::from_secs(second);
            if second < next || pool.slow_route_paused(&key, 2, now) {
                continue;
            }
            attempts.push(second);
            next = second + 4;
            pool.note_slow_route(&key, 2, None, start + Duration::from_secs(next));
        }
        assert!((18..=21).contains(&attempts.len()), "{attempts:?}");
        let last = start + Duration::from_secs(next);
        let forgotten = last + SLOW_CONNECT_MAX_PAUSE + SLOW_ROUTE_PAUSE;
        assert!(!pool.short_connect_retry(&key, 2, forgotten));
        assert!(pool.slow_route_paused(&key, 2, last + Duration::from_secs(299)));
        assert!(!pool.slow_route_paused(&key, 2, last + Duration::from_secs(300)));
        assert!(!pool.slow_route_paused(&key, 3, last));
        let mut alternate = key.clone();
        alternate.address.set_port(2);
        assert!(!pool.slow_route_paused(&alternate, 2, last));
        alternate = key.clone();
        alternate.generation += 1;
        assert!(!pool.slow_route_paused(&alternate, 2, last));
        // Even a long streak returns to ordinary pacing after TCP succeeds.
        let attempt = last + SLOW_CONNECT_MAX_PAUSE;
        pool.note_slow_route(&key, 2, Some(Duration::from_millis(3)), attempt);
        assert!(!pool.slow_route_paused(&key, 2, attempt + SLOW_ROUTE_PAUSE));
        let restarted = forgotten + SLOW_ROUTE_MEMORY;
        pool.note_slow_route(&key, 2, None, restarted);
        assert!(!pool.short_connect_retry(&key, 2, restarted));
        assert!(pool.slow_route_paused(&key, 2, restarted));
        pool.authentication_succeeded(&key.identity, key.address, Duration::from_millis(10));
        assert!(!pool.slow_route_paused(&key, 2, restarted));
    }

    #[test]
    fn slow_route_pause_is_short_exact_and_cleared_by_success() {
        let pool = SessionPool::default();
        let key = authentication_key(1);
        let now = Instant::now();
        pool.note_slow_route(&key, 2, None, now);
        assert!(pool.slow_route_paused(&key, 2, now));
        assert!(!pool.slow_route_paused(&key, 3, now));
        let mut changed = key.clone();
        changed.address.set_port(2);
        assert!(!pool.slow_route_paused(&changed, 2, now));
        changed = key.clone();
        changed.generation += 1;
        assert!(!pool.slow_route_paused(&changed, 2, now));
        assert!(!pool.slow_route_paused(&key, 2, now + Duration::from_secs(4)));
        pool.authentication_succeeded(&key.identity, key.address, Duration::from_millis(50));
        assert!(!pool.slow_route_paused(&key, 2, now));
        let pause = DialFailure::SlowRouteCooldown.transport();
        assert!(local_capacity_busy(&pause));
        assert!(!DialFailure::shared_budget_exhausted(&pause));
    }

    #[test]
    fn authenticated_resource_hint_is_exact_expiring_bounded_and_resettable() {
        let pool = SessionPool::default();
        let key = authentication_key(1);
        let now = Instant::now();
        pool.remember_authenticated_route(key.clone(), key.address, now);
        assert!(pool.recently_authenticated_route(&key, now));
        assert!(!pool.recently_authenticated_route(&key, now + Duration::from_secs(15)));
        let mut different = key.clone();
        different.generation += 1;
        assert!(!pool.recently_authenticated_route(&different, now));
        different = key.clone();
        different.address.set_port(2);
        assert!(!pool.recently_authenticated_route(&different, now));
        different = key.clone();
        different.identity = authentication_key(1).identity;
        assert!(!pool.recently_authenticated_route(&different, now));
        for port in 2..=MAX_ROUTE_AFFINITIES as u16 + 1 {
            pool.remember_authenticated_route(authentication_key(port), key.address, now);
        }
        assert_eq!(
            pool.route_affinities.lock().unwrap().len(),
            MAX_ROUTE_AFFINITIES
        );
        assert!(!pool.recently_authenticated_route(&key, now));
        pool.clear();
        assert!(pool.route_affinities.lock().unwrap().is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn peer_socket_wait_is_bounded_cancellable_and_device_scoped() {
        let pool = SessionPool::default();
        let peer = authentication_key(1).identity;
        let other = authentication_key(2).identity;
        let mut occupied: Vec<_> = (0..PEER_TCP)
            .map(|_| pool.peer_socket(&peer, false).unwrap())
            .collect();
        let before = pool.test_capacity_snapshot();
        {
            let wait = pool.wait_for_peer_socket(&peer);
            tokio::pin!(wait);
            assert!(futures_util::poll!(&mut wait).is_pending());
            drop(pool.peer_socket(&other, false).unwrap());
            pool.peer_idle.notify_waiters();
            assert!(futures_util::poll!(&mut wait).is_pending());
            assert_eq!(pool.test_capacity_snapshot(), before);
        }
        drop(occupied.pop());
        occupied.push(pool.peer_socket(&peer, false).unwrap());
        assert!(!pool.wait_for_peer_socket(&peer).await);
        assert!(pool.peer_socket(&peer, false).is_err());
        drop(occupied);
        assert!(pool.wait_for_peer_socket(&peer).await);
        assert_eq!(pool.test_capacity_snapshot(), before);
    }

    #[test]
    fn peer_socket_limits_follow_socket_owners_and_isolate_other_devices() {
        let pool = SessionPool::default();
        let peer = authentication_key(1).identity;
        let other = authentication_key(2).identity;
        let mut held = Vec::new();
        for _ in 0..4 {
            held.push(pool.peer_socket(&peer, false).unwrap());
        }
        let busy = pool.peer_socket(&peer, false).unwrap_err();
        assert!(local_capacity_busy(&busy) && DialFailure::shared_budget_exhausted(&busy));
        let independent = pool.peer_socket(&other, false).unwrap();
        for _ in 0..2 {
            held.push(pool.peer_socket(&peer, true).unwrap());
        }
        pool.clear();
        assert!(pool.peer_socket(&peer, true).is_err());
        drop((held, independent));
        let _next = pool.peer_socket(&peer, false).unwrap();
        assert_eq!(pool.peer_sockets.lock().unwrap().len(), 1);
    }

    #[test]
    fn local_capacity_backpressure_never_classifies_identity_or_protocol_failures_as_busy() {
        for message in [
            "peer authentication capacity busy",
            "peer socket capacity busy",
            "TCP connection capacity busy",
            "historical route capacity busy",
            "historical route retry deferred",
            "mailbox watch capacity busy",
        ] {
            assert!(local_capacity_busy(&TransportError::Noise(message.into())));
        }
        for error in [
            TransportError::IdentityMismatch,
            TransportError::AdmissionDenied,
            TransportError::Noise("invalid Noise handshake".into()),
            TransportError::Io(std::io::ErrorKind::UnexpectedEof.into()),
        ] {
            assert!(!local_capacity_busy(&error));
        }
    }

    #[tokio::test]
    async fn ready_encrypted_frame_wins_idle_retirement_and_cancellation_removes_its_token() {
        use crate::identity::device::DeviceIdentity;
        use tokio::net::TcpListener;
        let first = DeviceIdentity::generate();
        let second = DeviceIdentity::generate();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let (sending, receiving) = tokio::join!(
            async {
                let stream = TcpStream::connect(address).await.unwrap();
                SecureChannel::connect(stream, &first, Some(&second.public()))
                    .await
                    .unwrap()
            },
            async {
                let (stream, _) = listener.accept().await.unwrap();
                SecureChannel::accept(stream, &second).await.unwrap()
            }
        );
        let (mut sending, mut receiving) = (sending, receiving);
        let pool = SessionPool::default();
        let (registration, retire) = pool.register_inbound_idle().unwrap();
        let mut waiting = Box::pin(wait_registered_inbound(&receiving, registration, retire));
        std::future::poll_fn(|context| {
            assert!(std::future::Future::poll(waiting.as_mut(), context).is_pending());
            std::task::Poll::Ready(())
        })
        .await;
        drop(waiting);
        assert!(
            pool.inbound_idle.state.lock().unwrap().entries.is_empty(),
            "cancelled idle reception cannot retain a stale eviction token"
        );
        sending
            .send(b"already arrived framed request")
            .await
            .unwrap();
        receiving.inbound_frame_ready().await.unwrap();
        let (registration, retire) = pool.register_inbound_idle().unwrap();
        pool.retire_oldest_inbound_idle();
        assert!(
            wait_registered_inbound(&receiving, registration, retire)
                .await
                .unwrap()
                .is_none(),
            "already-ready bytes must win simultaneous retirement"
        );
        assert!(pool.inbound_idle.state.lock().unwrap().entries.is_empty());
        assert_eq!(
            receiving.recv().await.unwrap(),
            b"already arrived framed request",
            "readiness and retirement must never consume or corrupt a framed request"
        );
    }

    #[tokio::test]
    async fn pending_total_admission_retires_newly_idle_connection_only_after_owner_drops() {
        use crate::identity::device::DeviceIdentity;
        use tokio::net::TcpListener;
        let first = DeviceIdentity::generate();
        let second = DeviceIdentity::generate();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let (mut sending, mut receiving) = tokio::join!(
            async {
                let stream = TcpStream::connect(address).await.unwrap();
                SecureChannel::connect(stream, &first, Some(&second.public()))
                    .await
                    .unwrap()
            },
            async {
                let (stream, _) = listener.accept().await.unwrap();
                SecureChannel::accept(stream, &second).await.unwrap()
            }
        );
        let pool = SessionPool::default();
        let other_inbound = pool.inbound().await.unwrap();
        receiving.retain_connection_permits(pool.inbound().await.unwrap());
        let outbound: Vec<_> = (0..MAX_DIRECTION_CONNECTIONS)
            .map(|_| pool.try_outbound().unwrap())
            .collect();
        sending.send(b"request").await.unwrap();
        assert_eq!(receiving.recv().await.unwrap(), b"request");
        receiving.send(b"complete").await.unwrap();
        assert_eq!(sending.recv().await.unwrap(), b"complete");
        assert_eq!(pool.total.available_permits(), 0);
        let admission = pool.inbound();
        tokio::pin!(admission);
        assert!(futures_util::poll!(&mut admission).is_pending());
        // The completed real connection becomes eligible only AFTER admission
        // is already queued. No new dial or unrelated capacity check wakes it.
        let (registration, retire) = pool.register_inbound_idle().unwrap();
        let mut waiting = Box::pin(wait_registered_inbound(&receiving, registration, retire));
        assert!(futures_util::poll!(&mut waiting).is_pending());
        assert!(futures_util::poll!(&mut admission).is_pending());
        let registration = match futures_util::poll!(&mut waiting) {
            std::task::Poll::Ready(Ok(Some(registration))) => registration,
            _ => panic!("queued total admission must retire the newly idle connection"),
        };
        assert_eq!(pool.total.available_permits(), 0);
        assert!(
            futures_util::poll!(&mut admission).is_pending(),
            "retirement notification must not manufacture capacity before the real channel drops"
        );
        drop(waiting);
        drop(receiving);
        let admitted = admission.await.unwrap();
        drop(registration);
        drop(admitted);
        drop(other_inbound);
        drop(outbound);
        assert_eq!(pool.total.available_permits(), MAX_TCP_CONNECTIONS);
    }

    #[tokio::test]
    async fn inbound_idle_retirement_is_bounded_and_old_guards_cannot_remove_new_entries() {
        let pool = SessionPool::default();
        let (first, mut retired_first) = pool.register_inbound_idle().unwrap();
        let (second, mut retired_second) = pool.register_inbound_idle().unwrap();
        for _ in 0..MAX_DIRECTION_CONNECTIONS {
            pool.retire_oldest_inbound_idle();
        }
        assert!(retired_first.try_recv().is_ok());
        assert!(
            matches!(
                retired_second.try_recv(),
                Err(tokio::sync::oneshot::error::TryRecvError::Empty)
            ),
            "repeated pressure must wait for the first owner to release its retirement guard"
        );
        drop(first);
        assert_eq!(pool.inbound_idle.state.lock().unwrap().entries.len(), 1);
        pool.retire_oldest_inbound_idle();
        assert!(retired_second.try_recv().is_ok());
        drop(second);
        let registrations: Vec<_> = (0..INBOUND_CAPACITY)
            .map(|_| pool.register_inbound_idle().unwrap())
            .collect();
        assert!(pool.register_inbound_idle().is_none());
        drop(registrations);
        assert!(pool.inbound_idle.state.lock().unwrap().entries.is_empty());
        assert_eq!(
            pool.total.available_permits(),
            MAX_TCP_CONNECTIONS,
            "idle registration and cancellation never manufacture or release real TCP permits"
        );
    }

    #[test]
    fn capacity_diagnostic_throttle_counts_timeouts_without_sliding_its_deadline() {
        let now = Instant::now();
        let mut diagnostics = CapacityDiagnostics::default();
        assert_eq!(
            diagnostics.timed_out(now, TcpQueue::Ordinary),
            Some((1, 0, 0))
        );
        for seconds in [0, 1, 15, 29] {
            assert_eq!(
                diagnostics.timed_out(now + Duration::from_secs(seconds), TcpQueue::Receive),
                None
            );
        }
        assert_eq!(
            diagnostics.timed_out(now + CAPACITY_REPORT_INTERVAL, TcpQueue::Ordinary),
            Some((5, 4, 0))
        );
        assert_eq!(
            diagnostics.timed_out(now + Duration::from_secs(59), TcpQueue::Recipient),
            None
        );
        assert_eq!(
            diagnostics.timed_out(now + CAPACITY_REPORT_INTERVAL * 2, TcpQueue::Ordinary),
            Some((2, 0, 1))
        );
        let mut independent_pool = CapacityDiagnostics::default();
        assert_eq!(
            independent_pool.timed_out(now, TcpQueue::Ordinary),
            Some((1, 0, 0))
        );
    }

    #[tokio::test(start_paused = true)]
    async fn phone_submit_shares_capacity_without_waiting_behind_the_ordinary_backlog() {
        let pool = SessionPool::default();
        let mut active = (0..MAX_DIRECTION_CONNECTIONS)
            .map(|_| pool.try_outbound().unwrap())
            .collect::<Vec<_>>();
        let mut first = Box::pin(pool.outbound());
        let mut backlog = Box::pin(pool.outbound());
        let mut receive = Box::pin(pool.receive_outbound());
        let mut send = Box::pin(pool.phone_outbound());
        for request in [&mut first, &mut backlog] {
            assert!(futures_util::poll!(request).is_pending());
        }
        assert!(futures_util::poll!(&mut receive).is_pending());
        assert!(futures_util::poll!(&mut send).is_pending());
        drop(active.pop().unwrap());
        let permit = first.await.unwrap();
        assert!(futures_util::poll!(&mut backlog).is_pending());
        drop(permit);
        let permit = receive.await.unwrap();
        assert!(futures_util::poll!(&mut send).is_pending());
        drop(permit);
        let permit = send.await.unwrap();
        assert!(futures_util::poll!(&mut backlog).is_pending());
        drop(permit);
        active.push(backlog.await.unwrap());
        let mut cancelled = Box::pin(pool.phone_outbound());
        assert!(futures_util::poll!(&mut cancelled).is_pending());
        drop(cancelled);
        let busy = pool.phone_outbound().await.unwrap_err();
        assert!(local_capacity_busy(&busy));
        assert!(crate::node::BrowserAccess::submission_busy(
            &crate::node::NodeError::Session(super::super::session::SessionError::Transport(busy))
        ));
        drop(active);
        drop(pool.phone_outbound().await.unwrap());
        assert_eq!(pool.total.available_permits(), MAX_TCP_CONNECTIONS);
        assert_eq!(pool.outbound.available_permits(), MAX_DIRECTION_CONNECTIONS);
    }

    #[tokio::test(start_paused = true)]
    async fn recipient_turn_cancellation_and_timeout_leave_capacity_available_to_all_classes() {
        let pool = SessionPool::default();
        let mut active = (0..MAX_DIRECTION_CONNECTIONS)
            .map(|_| pool.try_outbound().unwrap())
            .collect::<Vec<_>>();
        let mut cancelled = Box::pin(pool.recipient_outbound());
        let mut next = Box::pin(pool.recipient_outbound());
        assert!(futures_util::poll!(&mut cancelled).is_pending());
        assert!(futures_util::poll!(&mut next).is_pending());
        drop(cancelled);
        assert!(futures_util::poll!(&mut next).is_pending());
        drop(active.pop());
        active.push(next.await.unwrap());
        assert!(DialFailure::shared_budget_exhausted(
            &pool.recipient_outbound().await.unwrap_err()
        ));
        assert!(pool.recipient_outbound().await.is_err());
        assert_eq!(
            pool.capacity_diagnostics.lock().unwrap().recipient_timeouts,
            1
        );
        drop(active);
        let all = [
            pool.outbound().await.unwrap(),
            pool.recipient_outbound().await.unwrap(),
            pool.receive_outbound().await.unwrap(),
            pool.phone_outbound().await.unwrap(),
        ];
        drop(all);
        assert_eq!(pool.total.available_permits(), MAX_TCP_CONNECTIONS);
        assert_eq!(pool.outbound.available_permits(), MAX_DIRECTION_CONNECTIONS);
    }

    #[tokio::test(start_paused = true)]
    async fn short_receive_keeps_one_ordinary_turn_ahead_under_tcp_pressure() {
        let pool = SessionPool::default();
        let mut active = (0..MAX_DIRECTION_CONNECTIONS)
            .map(|_| pool.try_outbound().unwrap())
            .collect::<Vec<_>>();
        let mut first = std::pin::pin!(pool.outbound());
        let mut next = std::pin::pin!(pool.outbound());
        let mut short = std::pin::pin!(pool.receive_outbound());
        assert!(futures_util::poll!(&mut first).is_pending());
        assert!(futures_util::poll!(&mut next).is_pending());
        assert!(futures_util::poll!(&mut short).is_pending());
        drop(active.pop().unwrap());
        let permits = first.await.unwrap();
        assert!(futures_util::poll!(&mut short).is_pending());
        assert!(futures_util::poll!(&mut next).is_pending());
        drop(permits);
        let permits = short.await.unwrap();
        assert!(futures_util::poll!(&mut next).is_pending());
        drop(permits);
        drop(next.await.unwrap());
        drop(active);
        assert_eq!(pool.total.available_permits(), MAX_TCP_CONNECTIONS);
        assert_eq!(pool.outbound.available_permits(), MAX_DIRECTION_CONNECTIONS);
    }

    #[tokio::test(start_paused = true)]
    async fn receive_admission_cancellation_and_timeout_release_both_queues() {
        let pool = SessionPool::default();
        let mut active = Vec::new();
        for _ in 0..MAX_DIRECTION_CONNECTIONS {
            active.push(pool.try_outbound().unwrap());
        }
        let mut cancelled = Box::pin(pool.receive_outbound());
        let mut waiting = Box::pin(pool.receive_outbound());
        assert!(futures_util::poll!(&mut cancelled).is_pending());
        assert!(futures_util::poll!(&mut waiting).is_pending());
        drop(cancelled);
        drop(active.pop());
        active.push(waiting.await.unwrap());
        let (ordinary, receive) = tokio::join!(pool.outbound(), pool.receive_outbound());
        assert!(ordinary.is_err() && receive.is_err());
        drop(active);
        let (ordinary, receive) = tokio::join!(pool.outbound(), pool.receive_outbound());
        drop((ordinary.unwrap(), receive.unwrap()));
        assert_eq!(pool.total.available_permits(), MAX_TCP_CONNECTIONS);
        assert_eq!(pool.outbound.available_permits(), MAX_DIRECTION_CONNECTIONS);
    }

    #[tokio::test(start_paused = true)]
    async fn capacity_diagnostic_records_only_actual_outbound_capacity_timeouts() {
        let pool = SessionPool::default();
        let outbound = (0..MAX_DIRECTION_CONNECTIONS)
            .map(|_| pool.try_outbound().unwrap())
            .collect::<Vec<_>>();
        assert!(
            pool.capacity_diagnostics
                .lock()
                .unwrap()
                .next_report
                .is_none()
        );
        assert!(pool.outbound().await.is_err());
        assert!(
            pool.capacity_diagnostics
                .lock()
                .unwrap()
                .next_report
                .is_some()
        );
        assert_eq!(pool.capacity_diagnostics.lock().unwrap().timeouts, 0);
        assert!(pool.outbound().await.is_err());
        assert_eq!(pool.capacity_diagnostics.lock().unwrap().timeouts, 1);
        let inbound = [pool.inbound().await.unwrap(), pool.inbound().await.unwrap()];
        assert!(pool.inbound().await.is_err());
        assert_eq!(
            pool.capacity_diagnostics.lock().unwrap().timeouts,
            1,
            "inbound timeouts must not pollute the outbound diagnostic"
        );
        drop(inbound);
        drop(outbound);
        assert!(pool.outbound().await.is_ok());
        assert_eq!(
            pool.capacity_diagnostics.lock().unwrap().timeouts,
            1,
            "successful capacity acquisition must not create a timeout record"
        );
    }

    fn authentication_key(port: u16) -> PeerEndpointKey {
        PeerEndpointKey {
            identity: crate::identity::device::DeviceIdentity::generate().public(),
            address: SocketAddr::from(([127, 0, 0, 1], port)),
            generation: 1,
        }
    }

    #[tokio::test(start_paused = true)]
    async fn control_authentication_overtakes_only_queued_ordinary_handshakes() {
        let pool = SessionPool::default();
        let key = authentication_key(1);
        let active = pool.authentication_admission(key.clone()).await.unwrap();
        let ordinary = pool.authentication_admission(key.clone());
        tokio::pin!(ordinary);
        assert!(futures_util::poll!(&mut ordinary).is_pending());
        let control =
            pool.authentication_admission_priority(key.clone(), AuthenticationPriority::Control);
        tokio::pin!(control);
        assert!(futures_util::poll!(&mut control).is_pending());
        assert_eq!(pool.outbound.available_permits(), MAX_DIRECTION_CONNECTIONS);
        drop(active);
        let first = tokio::time::timeout(CAPACITY_WAIT, async {
            tokio::select! {
                result = &mut control => { drop(result.unwrap()); AuthenticationPriority::Control }
                result = &mut ordinary => { drop(result.unwrap()); AuthenticationPriority::Ordinary }
            }
        }).await.unwrap();
        assert_eq!(
            first,
            AuthenticationPriority::Control,
            "an explicit Control handshake must overtake an earlier queued ordinary Wake without cancelling the active handshake"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn authentication_priority_preserves_class_fifo_and_one_control_then_ordinary_fairness() {
        let pool = SessionPool::default();
        let key = authentication_key(1);
        let active = pool.authentication_admission(key.clone()).await.unwrap();
        let ordinary_first = pool.authentication_admission(key.clone());
        let ordinary_second = pool.authentication_admission(key.clone());
        let control_first =
            pool.authentication_admission_priority(key.clone(), AuthenticationPriority::Control);
        let control_second =
            pool.authentication_admission_priority(key, AuthenticationPriority::Control);
        tokio::pin!(
            ordinary_first,
            ordinary_second,
            control_first,
            control_second
        );
        assert!(futures_util::poll!(&mut ordinary_first).is_pending());
        assert!(futures_util::poll!(&mut ordinary_second).is_pending());
        assert!(futures_util::poll!(&mut control_first).is_pending());
        assert!(futures_util::poll!(&mut control_second).is_pending());
        drop(active);
        assert!(futures_util::poll!(&mut control_second).is_pending());
        let first = control_first.await.unwrap();
        assert!(futures_util::poll!(&mut ordinary_first).is_pending());
        drop(first);
        assert!(futures_util::poll!(&mut control_second).is_pending());
        assert!(futures_util::poll!(&mut ordinary_second).is_pending());
        let ordinary = ordinary_first.await.unwrap();
        drop(ordinary);
        let control = control_second.await.unwrap();
        drop(control);
        assert!(ordinary_second.await.is_ok());
        assert_eq!(pool.total.available_permits(), MAX_TCP_CONNECTIONS);
    }

    #[tokio::test(start_paused = true)]
    async fn authentication_priority_cancellation_and_timeouts_release_waiter_turns() {
        let pool = SessionPool::default();
        let key = authentication_key(1);
        let active = pool.authentication_admission(key.clone()).await.unwrap();
        {
            let cancelled = pool
                .authentication_admission_priority(key.clone(), AuthenticationPriority::Control);
            tokio::pin!(cancelled);
            assert!(futures_util::poll!(&mut cancelled).is_pending());
        }
        assert!(
            pool.authentication_admission_priority(key.clone(), AuthenticationPriority::Control)
                .await
                .is_err()
        );
        drop(active);
        let control = pool
            .authentication_admission_priority(key.clone(), AuthenticationPriority::Control)
            .await
            .unwrap();
        {
            let cancelled = pool.authentication_admission(key.clone());
            tokio::pin!(cancelled);
            assert!(futures_util::poll!(&mut cancelled).is_pending());
        }
        drop(control);
        assert!(
            pool.authentication_admission_priority(key.clone(), AuthenticationPriority::Control)
                .await
                .is_ok()
        );
        assert!(pool.authentication_admission(key).await.is_ok());
        assert_eq!(pool.authentication_gates.lock().unwrap().len(), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn ordinary_authentication_contention_reports_local_backpressure_before_negotiation() {
        let pool = SessionPool::default();
        let key = authentication_key(1);
        let owner = pool.authentication_admission(key.clone()).await.unwrap();
        let started = tokio::time::Instant::now();
        assert!(pool.authentication_admission(key.clone()).await.is_err());
        assert_eq!(
            started.elapsed(),
            CAPACITY_WAIT,
            "ordinary callers must receive local backpressure before their account negotiation deadline"
        );
        assert_eq!(pool.outbound.available_permits(), MAX_DIRECTION_CONNECTIONS);
        drop(owner);
        assert!(pool.authentication_admission(key).await.is_ok());
    }

    #[tokio::test(start_paused = true)]
    async fn authentication_waiter_survives_valid_slow_owner_without_consuming_tcp() {
        let pool = SessionPool::default();
        let key = authentication_key(1);
        let owner = pool.authentication_admission(key.clone()).await.unwrap();
        let waiter = pool.authentication_admission_with_policy(
            key.clone(),
            AuthenticationPriority::Ordinary,
            AuthenticationAdmission::RouteProgress,
        );
        tokio::pin!(waiter);
        tokio::select! {
            result = &mut waiter => panic!("valid owner must retain queued competitor: {}", result.is_ok()),
            _ = tokio::time::sleep(Duration::from_millis(2100)) => {}
        }
        assert!(
            pool.authentication_gates.lock().unwrap()[0]
                .1
                .upgrade()
                .unwrap()
                .is_active()
        );
        assert_eq!(pool.outbound.available_permits(), MAX_DIRECTION_CONNECTIONS);
        drop(owner);
        let successor = waiter
            .await
            .expect("valid slow authentication must hand off admission");
        drop(successor);
        assert!(pool.authentication_admission(key).await.is_ok());
    }

    #[tokio::test(start_paused = true)]
    async fn authentication_gates_scope_both_identity_keys_endpoint_and_generation() {
        let pool = SessionPool::default();
        let key = authentication_key(1);
        let owner = pool.authentication_admission(key.clone()).await.unwrap();
        for changed in 0..4 {
            let mut independent = key.clone();
            match changed {
                0 => independent.identity.ed25519_pub[0] ^= 1,
                1 => independent.identity.x25519_pub[0] ^= 1,
                2 => independent.address.set_port(2),
                _ => independent.generation += 1,
            }
            let _guard = pool
                .authentication_admission_priority(independent, AuthenticationPriority::Control)
                .await
                .unwrap();
        }
        let started = tokio::time::Instant::now();
        assert!(
            pool.authentication_admission_with_policy(
                key.clone(),
                AuthenticationPriority::Ordinary,
                AuthenticationAdmission::RouteProgress,
            )
            .await
            .is_err(),
            "a duplicate waits for bounded admission without another owner"
        );
        assert_eq!(
            started.elapsed(),
            CAPACITY_WAIT + pool.authentication_timeout(&key.identity, key.address),
            "a stalled owner cannot retain a waiter beyond one bounded admission/authentication budget"
        );
        assert_eq!(pool.outbound.available_permits(), MAX_DIRECTION_CONNECTIONS);
        drop(owner);
        assert!(pool.authentication_admission(key).await.is_ok());
    }

    #[tokio::test(start_paused = true)]
    async fn authentication_gates_never_evict_live_owners_and_release_cancelled_waiters() {
        let pool = SessionPool::default();
        let key = authentication_key(1);
        let owner = pool.authentication_admission(key.clone()).await.unwrap();
        let mut owners = Vec::new();
        for port in 2..=MAX_AUTHENTICATION_GATES {
            let mut independent = key.clone();
            independent.address.set_port(port as u16);
            owners.push(pool.authentication_admission(independent).await.unwrap());
        }
        assert!(
            pool.authentication_admission_priority(
                authentication_key(300),
                AuthenticationPriority::Control
            )
            .await
            .is_err()
        );
        pool.clear();
        pool.network_changed();
        // Poll then cancel a duplicate waiter; resets must not create a second
        // owner for the still-active old-generation authentication.
        {
            let waiter = pool.authentication_admission(key.clone());
            tokio::pin!(waiter);
            assert!(
                tokio::time::timeout(Duration::from_millis(1), &mut waiter)
                    .await
                    .is_err()
            );
        }
        assert!(pool.authentication_admission(key.clone()).await.is_err());
        drop(owner);
        let recovered = pool.authentication_admission(key).await.unwrap();
        drop(recovered);
        drop(owners);
        assert!(
            pool.authentication_admission(authentication_key(300))
                .await
                .is_ok()
        );
        assert_eq!(pool.authentication_gates.lock().unwrap().len(), 1);
    }

    #[test]
    fn identity_capability_cooldown_is_bounded_and_independent_of_account_sessions() {
        let pool = SessionPool::default();
        let key = authentication_key(41001);
        pool.note_file_identity_unsupported(key.clone());
        assert!(!pool.file_identity_capability_due(&key));
        assert!(pool.account_capability_due(&key));
        let mut changed = key.clone();
        changed.generation += 1;
        assert!(pool.file_identity_capability_due(&changed));
        assert!(pool.file_identity_capability_due(&authentication_key(41002)));
        pool.note_file_identity_supported(&key);
        assert!(pool.file_identity_capability_due(&key));
        for port in 1..=300 {
            pool.note_file_identity_unsupported(authentication_key(port));
        }
        assert_eq!(
            pool.file_identity_unsupported.lock().unwrap().len(),
            MAX_ACCOUNT_CAPABILITIES
        );
        assert!(pool.file_identity_capability_due(&authentication_key(1)));
        pool.clear();
        assert!(pool.file_identity_capability_due(&authentication_key(300)));
    }

    #[test]
    fn unsupported_account_capabilities_are_bounded_and_scope_specific() {
        let pool = SessionPool::default();
        let identity = crate::identity::device::DeviceIdentity::generate().public();
        let key = |port| PeerEndpointKey {
            identity: identity.clone(),
            address: SocketAddr::from(([127, 0, 0, 1], port)),
            generation: 1,
        };
        for port in 1..=300 {
            pool.note_account_unsupported(key(port));
        }
        assert!(
            pool.account_capability_due(&key(1)),
            "old entries must be evicted at the capacity bound"
        );
        assert!(!pool.account_capability_due(&key(300)));
        assert_eq!(
            pool.account_unsupported.lock().unwrap().len(),
            MAX_ACCOUNT_CAPABILITIES
        );
        let mut changed = key(300);
        changed.generation += 1;
        assert!(pool.account_capability_due(&changed));
        changed = key(300);
        changed.identity = crate::identity::device::DeviceIdentity::generate().public();
        assert!(pool.account_capability_due(&changed));
        assert!(pool.account_capability_due(&key(301)));
        pool.note_account_supported(&key(300));
        assert!(pool.account_capability_due(&key(300)));
        pool.clear();
        assert!(
            pool.account_capability_due(&key(299)),
            "privacy/network reset must clear unsupported state"
        );
    }

    #[test]
    fn unsupported_account_capabilities_expire_without_background_polling() {
        let pool = SessionPool::default();
        let key = PeerEndpointKey {
            identity: crate::identity::device::DeviceIdentity::generate().public(),
            address: SocketAddr::from(([127, 0, 0, 1], 9)),
            generation: 1,
        };
        pool.note_account_unsupported(key.clone());
        pool.account_unsupported
            .lock()
            .unwrap()
            .back_mut()
            .unwrap()
            .1 = Instant::now() - ACCOUNT_CAPABILITY_COOLDOWN;
        assert!(pool.account_capability_due(&key));
    }
}
