//! The discovery service: a broadcast loop (advertise our announce) and a listen
//! loop (record peers). The datagram handler is pure so it can be unit-tested;
//! the loops are thin wrappers over a `tokio` UDP socket.

use crate::discovery::DiscoveryVisibility;
use crate::discovery::announce::{Announce, decode, encode};
use crate::discovery::query::{self, Nonce, QueryTracker};
use crate::discovery::roster::{Roster, UpdateOutcome};
use crate::transport::net::{ipv4_interface_addrs, join_discovery_group_all_ifaces};
use std::collections::{BTreeSet, HashMap};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::net::UdpSocket;
use tokio::sync::Notify;
use tokio::task::JoinHandle;

/// A shared, swappable encoded announce. The discovery loops read the current bytes
/// on every send, so swapping in a freshly re-signed announce (e.g. on a display-name
/// change) propagates live without restarting discovery. Cheap to read: each send
/// clones the inner `Arc`, never the bytes.
pub type SharedAnnounce = Arc<Mutex<Arc<Vec<u8>>>>;

/// Encode `announce` once and wrap it as a [`SharedAnnounce`].
pub fn shared_announce(announce: &Announce) -> SharedAnnounce {
    Arc::new(Mutex::new(Arc::new(encode(announce))))
}

/// Re-encode `announce` and swap it into `shared` so the discovery loops advertise it
/// from their next send onward — the live-rename path (no discovery restart needed).
pub fn swap_announce(shared: &SharedAnnounce, announce: &Announce) {
    *shared.lock().expect("announce mutex not poisoned") = Arc::new(encode(announce));
}

/// Snapshot the current encoded announce (an `Arc` clone — no byte copy).
fn current_announce(shared: &SharedAnnounce) -> Arc<Vec<u8>> {
    Arc::clone(&shared.lock().expect("announce mutex not poisoned"))
}

type ResponseSigner = Arc<dyn Fn(Nonce, &Announce) -> Option<Vec<u8>> + Send + Sync>;

/// Generic unicast discovery state. Candidate enumeration belongs to the host;
/// this component only sends identity-free queries and processes their replies.
pub struct RoutedDiscovery {
    pending: Mutex<QueryTracker>,
    signer: ResponseSigner,
    replies: Mutex<ResponseBudget>,
    #[cfg(test)]
    trace: std::sync::OnceLock<Mutex<DiscoveryTrace>>,
}

#[cfg(test)]
#[derive(Debug, Clone)]
pub(crate) struct DiscoveryWitness {
    pub elapsed_ms: u128,
    pub stage: &'static str,
    pub endpoint: SocketAddr,
    pub nonce: Option<Nonce>,
    pub outcome: String,
}

#[cfg(test)]
struct DiscoveryTrace {
    started: Instant,
    omitted: usize,
    events: std::collections::VecDeque<DiscoveryWitness>,
}

#[derive(Default)]
struct ResponseBudget {
    window: Option<Instant>,
    sent: u8,
    recent: HashMap<IpAddr, Instant>,
    // Hold an actual consumed quota window until its rejection is observed.
    // Instance-local test evidence must not depend on signing or scheduling time.
    #[cfg(test)]
    observed_window: Option<(Instant, Arc<tokio::sync::Notify>)>,
}

impl ResponseBudget {
    fn allow(&mut self, source: IpAddr, now: Instant) -> bool {
        #[cfg(test)]
        let now = self.observed_window.as_ref().map_or(now, |(now, _)| *now);
        if self
            .window
            .is_none_or(|start| now.saturating_duration_since(start) >= Duration::from_secs(1))
        {
            self.window = Some(now);
            self.sent = 0;
        }
        self.recent
            .retain(|_, sent| now.saturating_duration_since(*sent) < Duration::from_secs(1));
        if self.sent >= 8 || self.recent.contains_key(&source) || self.recent.len() >= 256 {
            #[cfg(test)]
            if let Some((_, denied)) = &self.observed_window {
                denied.notify_one();
            }
            return false;
        }
        self.sent += 1;
        self.recent.insert(source, now);
        true
    }
}

impl RoutedDiscovery {
    pub fn new(signer: ResponseSigner) -> Self {
        Self {
            pending: Mutex::new(QueryTracker::default()),
            signer,
            replies: Mutex::new(ResponseBudget::default()),
            #[cfg(test)]
            trace: std::sync::OnceLock::new(),
        }
    }

    #[cfg(test)]
    pub(crate) fn enable_trace(&self) {
        self.trace.get_or_init(|| {
            Mutex::new(DiscoveryTrace {
                started: Instant::now(),
                omitted: 0,
                events: std::collections::VecDeque::with_capacity(128),
            })
        });
    }

    // Callers release pending/reply/roster guards before tracing. Visibility
    // admission may still be held; the trace guard acquires no other lock and
    // never crosses an await. Snapshots only clone bounded public metadata.
    #[cfg(test)]
    fn witness(
        &self,
        stage: &'static str,
        endpoint: SocketAddr,
        nonce: Option<Nonce>,
        outcome: impl FnOnce() -> String,
    ) {
        if let Some(trace) = self.trace.get() {
            let outcome = outcome();
            let mut trace = trace.lock().unwrap();
            if trace.events.len() == 128 {
                trace.events.pop_front();
                trace.omitted += 1;
            }
            let elapsed_ms = trace.started.elapsed().as_millis();
            trace.events.push_back(DiscoveryWitness {
                elapsed_ms,
                stage,
                endpoint,
                nonce,
                outcome,
            });
        }
    }

    #[cfg(test)]
    pub(crate) fn trace_snapshot(&self) -> (usize, Vec<DiscoveryWitness>) {
        self.trace.get().map_or_else(
            || (0, Vec::new()),
            |trace| {
                let trace = trace.lock().unwrap();
                (trace.omitted, trace.events.iter().cloned().collect())
            },
        )
    }

    #[cfg(test)]
    pub(crate) fn trace_watermark(&self) -> usize {
        self.trace.get().map_or(0, |trace| {
            let trace = trace.lock().unwrap();
            trace.omitted + trace.events.len()
        })
    }

    // No snapshot allocation: a cached peer is readiness only when this call's
    // own endpoint/nonce also reached the roster with the expected verified binding.
    #[cfg(test)]
    pub(crate) fn fresh_certified_probe_since(
        &self,
        watermark: usize,
        endpoint: SocketAddr,
        user_id: &str,
        account_id: &str,
    ) -> bool {
        let Some(trace) = self.trace.get() else {
            return false;
        };
        let trace = trace.lock().unwrap();
        if trace.omitted > watermark {
            return false;
        }
        trace
            .events
            .iter()
            .enumerate()
            .filter(|(index, event)| {
                trace.omitted + index >= watermark
                    && event.stage == "query_sent"
                    && event.endpoint == endpoint
            })
            .take(2)
            .any(|(_, sent)| {
                sent.nonce.is_some()
                    && trace.events.iter().enumerate().any(|(index, event)| {
                        trace.omitted + index >= watermark
                            && event.stage == "roster_identity"
                            && event.endpoint == endpoint
                            && event.nonce == sent.nonce
                            && event.outcome.split_once(' ') == Some((user_id, account_id))
                    })
            })
    }

    /// One bounded query to an explicitly supplied candidate endpoint.
    pub async fn probe(&self, socket: &UdpSocket, target: SocketAddr) -> std::io::Result<bool> {
        self.probe_if(socket, target, false, |commit| commit())
            .await
    }

    pub(crate) async fn probe_if(
        &self,
        socket: &UdpSocket,
        target: SocketAddr,
        explicit: bool,
        mut authorize: impl FnMut(&mut dyn FnMut() -> std::io::Result<()>) -> std::io::Result<()> + Send,
    ) -> std::io::Result<bool> {
        let nonce = uuid::Uuid::new_v4().into_bytes();
        loop {
            socket.writable().await?;
            let mut sent = false;
            let result = authorize(&mut || {
                if !self
                    .pending
                    .lock()
                    .expect("query lock not poisoned")
                    .record_probe(target.ip(), nonce, Instant::now(), explicit)
                {
                    return Ok(());
                }
                socket.try_send_to(&query::encode_query(nonce), target)?;
                #[cfg(test)]
                self.witness("query_sent", target, Some(nonce), || "ok".into());
                sent = true;
                Ok(())
            });
            match result {
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => continue,
                Err(error) => return Err(error),
                Ok(()) => return Ok(sent),
            }
        }
    }
}

/// Decode + verify + record one received datagram. Returns the [`UpdateOutcome`]
/// (`New` on first sight of a peer — used by the listener to fire a unicast reply
/// exactly once). Pure (apart from locking the roster) — no I/O.
pub fn handle_datagram(
    roster: &Mutex<Roster>,
    data: &[u8],
    source: SocketAddr,
    self_user_id: &str,
) -> UpdateOutcome {
    handle_datagram_with_scope(roster, data, source, self_user_id, true)
}

fn handle_datagram_with_scope(
    roster: &Mutex<Roster>,
    data: &[u8],
    source: SocketAddr,
    self_user_id: &str,
    local_scope: bool,
) -> UpdateOutcome {
    let Some(announce) = decode(data) else {
        return UpdateOutcome::Rejected;
    };
    record_lan_announce(roster, &announce, source, self_user_id, local_scope)
}

fn record_lan_announce(
    roster: &Mutex<Roster>,
    announce: &Announce,
    source: SocketAddr,
    self_user_id: &str,
    local_scope: bool,
) -> UpdateOutcome {
    let mut roster = roster.lock().expect("roster mutex not poisoned");
    if local_scope {
        roster.update(announce, source.ip(), self_user_id)
    } else {
        roster.update_unscoped(announce, source.ip(), self_user_id)
    }
}

/// Receive only a pinned installed relay for an isolated LAN acceptance run.
/// The participant's ordinary listener owns expiry. This socket never sends a
/// response, even on first contact, and cannot advertise the fixture identity.
pub async fn observe_lan_relay(
    socket: UdpSocket,
    roster: Arc<Mutex<Roster>>,
    self_user_id: String,
    visibility: Arc<DiscoveryVisibility>,
    relay_id: String,
) {
    let mut buf = [0; 2048];
    loop {
        let (n, source) = match socket.recv_from(&mut buf).await {
            Ok(packet) => packet,
            Err(error) if retryable_udp_receive_error(&error) => continue,
            Err(_) => return,
        };
        let Some(announce) = decode(&buf[..n]) else {
            continue;
        };
        if !announce.post_office
            || announce.public().user_id() != relay_id
            || !visibility.accepts_source(source)
        {
            continue;
        }
        let local = crate::discovery::scope::permits(&visibility.discovery_scope(), source);
        record_lan_announce(&roster, &announce, source, &self_user_id, local);
    }
}

/// Peers not heard from within this window are evicted from the roster. Broadcast
/// interval is ~2s, so this tolerates ~15 missed announces before dropping a peer —
/// long enough to ride out brief loss, short enough that stale addresses (a peer that
/// went offline or changed IP) don't linger and misdirect fan-out / post-office picks.
const PEER_TTL: Duration = Duration::from_secs(30);

/// Listen for announces on `socket`, feeding the roster, until a fatal socket
/// error or task cancellation. Peer reset/refusal errors are transient and do not
/// end discovery. Stale-route cleanup runs at most once per second while
/// receiving, including query/rejection traffic, and after a `PEER_TTL` receive
/// timeout on a silent network. Busy traffic never triggers a full roster scan
/// for every individual datagram.
///
/// On first sight of a peer
/// ([`UpdateOutcome::New`]) we unicast our own announce straight back to the
/// datagram's source IP at the discovery port (`discovery_port`, NOT the peer's
/// TCP port). This makes discovery converge in <1s and survive one-directional
/// multicast loss. Replying only on first sight — not on every periodic
/// re-announce — avoids a 2-second reply storm. Our own announce is self-filtered
/// by `user_id`, so we never reply to ourselves.
pub async fn run_listen(
    socket: Arc<UdpSocket>,
    roster: Arc<Mutex<Roster>>,
    self_user_id: String,
    self_announce: SharedAnnounce,
    discovery_port: u16,
) {
    run_listen_with_visibility(
        socket,
        roster,
        self_user_id,
        self_announce,
        discovery_port,
        Arc::new(DiscoveryVisibility::default()),
    )
    .await;
}

async fn run_listen_with_visibility(
    socket: Arc<UdpSocket>,
    roster: Arc<Mutex<Roster>>,
    self_user_id: String,
    self_announce: SharedAnnounce,
    discovery_port: u16,
    visibility: Arc<DiscoveryVisibility>,
) {
    run_listen_with_routed(
        socket,
        roster,
        self_user_id,
        self_announce,
        discovery_port,
        visibility,
        None,
    )
    .await;
}

fn retryable_udp_receive_error(error: &std::io::Error) -> bool {
    // Unconnected UDP sockets may surface ICMP errors from an earlier send as
    // receive errors (notably WSAECONNRESET 10054 on Windows). A departed peer
    // does not invalidate the local discovery socket or its other peers.
    matches!(
        error.kind(),
        std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::ConnectionRefused
    )
}

async fn run_listen_with_routed(
    socket: Arc<UdpSocket>,
    roster: Arc<Mutex<Roster>>,
    self_user_id: String,
    self_announce: SharedAnnounce,
    discovery_port: u16,
    visibility: Arc<DiscoveryVisibility>,
    routed: Option<Arc<RoutedDiscovery>>,
) {
    let mut buf = vec![0u8; 2048];
    let mut physical_scope = visibility.discovery_scope();
    let mut scope_refreshed = Instant::now();
    let mut last_prune = Instant::now();
    loop {
        // Routed queries and rejected packets take early continue paths below.
        // Their traffic must not indefinitely postpone stale-route cleanup.
        if last_prune.elapsed() >= Duration::from_secs(1) {
            roster
                .lock()
                .expect("roster mutex not poisoned")
                .evict_stale(PEER_TTL);
            last_prune = Instant::now();
        }
        match tokio::time::timeout(PEER_TTL, socket.recv_from(&mut buf)).await {
            Ok(Ok((n, source))) => {
                #[cfg(test)]
                if let Some(routed) = &routed {
                    routed.witness("received", source, None, || "datagram".into());
                }
                // Matching the bytes we just published is sufficient to discard
                // local multicast loopback before scope checks or signature work.
                if buf[..n] == *current_announce(&self_announce).as_slice() {
                    continue;
                }
                if !visibility.accepts_source(source) {
                    #[cfg(test)]
                    if let Some(routed) = &routed {
                        routed.witness("source_rejected", source, None, || "scope".into());
                    }
                    continue;
                }
                if let Some(routed) = &routed {
                    if let Some(nonce) = query::decode_query(&buf[..n]) {
                        #[cfg(test)]
                        routed.witness("query_decoded", source, Some(nonce), || "ok".into());
                        if !visibility.is_public().await {
                            continue;
                        }
                        let allowed = routed
                            .replies
                            .lock()
                            .expect("reply lock not poisoned")
                            .allow(source.ip(), Instant::now());
                        #[cfg(test)]
                        routed.witness("query_quota", source, Some(nonce), || allowed.to_string());
                        if allowed {
                            let announce = decode(&current_announce(&self_announce));
                            #[cfg(test)]
                            routed.witness("announce_decoded", source, Some(nonce), || {
                                announce.is_some().to_string()
                            });
                            if let Some(announce) = announce {
                                let reply = (routed.signer)(nonce, &announce);
                                #[cfg(test)]
                                routed.witness("response_signed", source, Some(nonce), || {
                                    reply.is_some().to_string()
                                });
                                if let Some(reply) = reply {
                                    let _sent =
                                        visibility.send_announce(&socket, &reply, source).await;
                                    #[cfg(test)]
                                    routed.witness("response_sent", source, Some(nonce), || {
                                        match _sent {
                                            Ok(sent) => sent.to_string(),
                                            Err(error) => format!("{:?}", error.kind()),
                                        }
                                    });
                                }
                            }
                        }
                        continue;
                    }
                    if n >= 4 && &buf[..4] == b"MTDR" {
                        let outcome = visibility
                            .receive(|automatic| {
                                let answer = routed
                                    .pending
                                    .lock()
                                    .expect("query lock not poisoned")
                                    .accept_probe(
                                        source.ip(),
                                        &buf[..n],
                                        Instant::now(),
                                        automatic,
                                    );
                                #[cfg(test)]
                                routed.witness(
                                    "response_accepted",
                                    source,
                                    buf[..n].get(5..21).and_then(|bytes| bytes.try_into().ok()),
                                    || answer.is_some().to_string(),
                                );
                                let (announce, rtt) = answer?;
                                let outcome = roster
                                    .lock()
                                    .expect("roster mutex not poisoned")
                                    .update_routed_with_latency(
                                        &announce,
                                        source.ip(),
                                        &self_user_id,
                                        rtt,
                                    );
                                #[cfg(test)]
                                {
                                    let nonce =
                                        buf[..n].get(5..21).and_then(|bytes| bytes.try_into().ok());
                                    routed.witness("roster_updated", source, nonce, || {
                                        format!("{outcome:?}")
                                    });
                                    if outcome.accepted() {
                                        routed.witness("roster_identity", source, nonce, || {
                                            format!(
                                                "{} {}",
                                                announce.public().user_id(),
                                                announce.account_id().as_deref().unwrap_or("")
                                            )
                                        });
                                    }
                                }
                                Some(outcome)
                            })
                            .await;
                        if outcome == Some(UpdateOutcome::New) {
                            let bytes = current_announce(&self_announce);
                            let _ = visibility.send_announce(&socket, &bytes, source).await;
                        }
                        continue;
                    }
                }
                let outcome = visibility
                    .receive(|automatic| {
                        if !automatic {
                            return UpdateOutcome::Rejected;
                        }
                        // Reuse a short-lived interface snapshot, not one OS inventory per peer.
                        if scope_refreshed.elapsed() >= Duration::from_secs(2) {
                            physical_scope = visibility.discovery_scope();
                            scope_refreshed = Instant::now();
                        }
                        handle_datagram_with_scope(
                            &roster,
                            &buf[..n],
                            source,
                            &self_user_id,
                            crate::discovery::scope::permits(&physical_scope, source),
                        )
                    })
                    .await;
                if outcome == UpdateOutcome::New {
                    // First sight → unicast our (current) announce back to the peer's
                    // discovery port so the link is recorded symmetrically.
                    let reply_target = SocketAddr::new(source.ip(), discovery_port);
                    let bytes = current_announce(&self_announce);
                    let _ = visibility
                        .send_announce(&socket, &bytes, reply_target)
                        .await;
                }
            }
            Ok(Err(error)) if retryable_udp_receive_error(&error) => {
                log::debug!("discovery ignored a transient UDP peer error: {error}");
            }
            Ok(Err(error)) => {
                log::warn!(
                    "discovery UDP listener stopped: {error}; kind={:?}, os_error={:?}",
                    error.kind(),
                    error.raw_os_error()
                );
                break;
            }
            Err(_) => {} // recv timed out → fall through to evict
        }
    }
}

/// Stagger announcements at startup to tolerate packet loss and speed up
/// first contact. Each is idempotent — peers self-filter dupes by
/// `user_id` — so an extra few packets are harmless. Sent before the steady loop.
const BROADCAST_STARTUP_BURST_MS: [u64; 3] = [100, 500, 2000];

/// Periodically send our `announce` to `target` (the multicast group in
/// production) over `socket`, every `interval`. `socket` must already be
/// configured for the target (e.g. broadcast-enabled if `target` is a broadcast
/// address); this function only sends.
///
/// At startup it first fires a staggered burst ([`BROADCAST_STARTUP_BURST_MS`]) so
/// first-contact converges fast even if an early multicast packet is dropped, then
/// settles into the steady `interval` loop. If `trigger` is supplied, a notify on it
/// fires an immediate extra announce (used by the manual "announce now" control).
///
/// A transient `send_to` error (e.g. WiFi not yet up at launch, or the network
/// dropping out) is ignored — the loop keeps ticking and retries next interval,
/// so discovery self-heals when the network returns rather than dying silently.
pub async fn run_broadcast(
    socket: Arc<UdpSocket>,
    announce: SharedAnnounce,
    target: SocketAddr,
    interval: Duration,
    trigger: Option<Arc<Notify>>,
) {
    run_broadcast_with_visibility(
        socket,
        announce,
        target,
        interval,
        trigger,
        Arc::new(DiscoveryVisibility::default()),
    )
    .await;
}

async fn run_broadcast_with_visibility(
    socket: Arc<UdpSocket>,
    announce: SharedAnnounce,
    target: SocketAddr,
    interval: Duration,
    trigger: Option<Arc<Notify>>,
    visibility: Arc<DiscoveryVisibility>,
) {
    // Startup offsets are measured from launch, not added to one another. Manual
    // requests remain responsive even while the burst is in progress.
    let started = tokio::time::Instant::now();
    for offset_ms in BROADCAST_STARTUP_BURST_MS {
        let deadline = started + Duration::from_millis(offset_ms);
        loop {
            if let Some(notify) = &trigger {
                tokio::select! {
                    _ = tokio::time::sleep_until(deadline) => break,
                    _ = notify.notified() => {}
                }
            } else {
                tokio::time::sleep_until(deadline).await;
                break;
            }
            let bytes = current_announce(&announce);
            let _ = visibility.send_announce(&socket, &bytes, target).await;
        }
        let bytes = current_announce(&announce);
        let _ = visibility.send_announce(&socket, &bytes, target).await;
    }
    let mut tick = tokio::time::interval(interval);
    tick.tick().await; // consume the immediate first tick (the burst just sent)
    loop {
        // Steady re-announce on the timer, OR an immediate one when triggered.
        match &trigger {
            Some(notify) => tokio::select! {
                _ = tick.tick() => {}
                _ = notify.notified() => {}
            },
            None => {
                tick.tick().await;
            }
        }
        // Read the current announce each send so a runtime rename takes effect here.
        // Ignore send errors: the network may be transiently down. Retry next tick.
        let bytes = current_announce(&announce);
        let _ = visibility.send_announce(&socket, &bytes, target).await;
    }
}

/// The discovery port unicast-scan cadence: offsets from launch for quick startup
/// sweeps so a peer that came up just before us is found fast, then a steady
/// slow interval (multicast/broadcast carry the steady-state load; the scan is
/// the fallback for when those are blocked but unicast is allowed).
const SCAN_STARTUP_DELAYS_SECS: [u64; 3] = [1, 3, 7];
const SCAN_STEADY_INTERVAL: Duration = Duration::from_secs(5);
// Together with the two-second sweep budget this stays below public presence's
// 15-second lease on networks where unicast is the only discovery path.
const SCAN_MAX_INTERVAL: Duration = Duration::from_secs(10);
const SCAN_SWEEP_BUDGET: Duration = Duration::from_secs(2);
const SCAN_MAX_TARGETS: usize = 512;
const SCAN_PACKET_SPACING: Duration = Duration::from_millis(2);
const SCAN_QUIET_INTERVAL: Duration = Duration::from_secs(300);
const KNOWN_KEEPALIVE_INTERVAL: Duration = Duration::from_secs(5);
const KNOWN_READY_BATCH: usize = 64;

/// Unicast UDP fallback. For each local non-loopback IPv4 interface,
/// derive its /24 and send our `announce` to `x.y.z.1..=254` at `discovery_port`,
/// deduplicating shared subnets and skipping all of our addresses. The receiver's
/// normal listen loop records us directly (and, on first sight, replies), so two
/// scanning sides converge symmetrically even when multicast/broadcast is dropped.
/// Send errors are ignored per-target.
pub async fn run_scan(
    socket: Arc<UdpSocket>,
    announce: SharedAnnounce,
    discovery_port: u16,
    trigger: Option<Arc<Notify>>,
) {
    run_scan_with_visibility(
        socket,
        announce,
        discovery_port,
        trigger,
        Arc::new(DiscoveryVisibility::default()),
    )
    .await;
}

async fn run_scan_with_visibility(
    socket: Arc<UdpSocket>,
    announce: SharedAnnounce,
    discovery_port: u16,
    trigger: Option<Arc<Notify>>,
    visibility: Arc<DiscoveryVisibility>,
) {
    run_scan_with_roster(socket, announce, discovery_port, trigger, visibility, None).await;
}

async fn run_scan_with_roster(
    socket: Arc<UdpSocket>,
    announce: SharedAnnounce,
    discovery_port: u16,
    trigger: Option<Arc<Notify>>,
    visibility: Arc<DiscoveryVisibility>,
    roster: Option<Arc<Mutex<Roster>>>,
) {
    let mut visibility_changes = visibility.subscribe_changes();
    let mut cursor = 0usize;
    let started = tokio::time::Instant::now();
    for delay in SCAN_STARTUP_DELAYS_SECS {
        let deadline = started + Duration::from_secs(delay);
        loop {
            if let Some(notify) = &trigger {
                tokio::select! {
                    _ = tokio::time::sleep_until(deadline) => break,
                    _ = notify.notified() => {},
                    changed = visibility_changes.changed() => { if changed.is_err() { return; } }
                }
            } else {
                tokio::select! {
                    _ = tokio::time::sleep_until(deadline) => break,
                    changed = visibility_changes.changed() => { if changed.is_err() { return; } }
                }
            }
            let bytes = current_announce(&announce);
            scan_once_with_visibility(&socket, &bytes, discovery_port, &visibility, &mut cursor)
                .await;
        }
        let bytes = current_announce(&announce);
        scan_once_with_visibility(&socket, &bytes, discovery_port, &visibility, &mut cursor).await;
    }
    if let Some(roster) = roster {
        let mut full_at = tokio::time::Instant::now() + SCAN_QUIET_INTERVAL;
        let mut known_at = Some(tokio::time::Instant::now());
        let mut known_cursor = 0usize;
        let mut known_remaining = 0usize;
        let mut roster_changes = roster.lock().expect("roster mutex").subscribe_changes();
        loop {
            let deadline = known_at.map_or(full_at, |known| full_at.min(known));
            let triggered = tokio::select! {
                _ = tokio::time::sleep_until(deadline) => false,
                _ = async {
                    match &trigger {
                        Some(notify) => notify.notified().await,
                        None => std::future::pending().await,
                    }
                } => true,
                changed = visibility_changes.changed() => {
                    if changed.is_err() { return; }
                    known_at.get_or_insert_with(tokio::time::Instant::now);
                    true
                },
                changed = roster_changes.changed(), if known_at.is_none() => {
                    if changed.is_err() { return; }
                    known_at = Some(tokio::time::Instant::now());
                    false
                },
            };
            if triggered || tokio::time::Instant::now() >= full_at {
                let bytes = current_announce(&announce);
                scan_once_with_visibility(
                    &socket,
                    &bytes,
                    discovery_port,
                    &visibility,
                    &mut cursor,
                )
                .await;
                full_at = tokio::time::Instant::now() + SCAN_QUIET_INTERVAL;
            }
            if known_at.is_some_and(|at| tokio::time::Instant::now() >= at) {
                // Mark the wake before reading the roster so a concurrent
                // publication cannot be lost when the keepalive parks.
                roster_changes.borrow_and_update();
                let targets = if visibility.is_public().await {
                    known_discovery_targets(&roster.lock().expect("roster mutex"), discovery_port)
                } else {
                    Vec::new()
                };
                if targets.is_empty() {
                    known_at = None;
                    known_cursor = 0;
                    known_remaining = 0;
                    continue;
                }
                let bytes = current_announce(&announce);
                let complete = send_known_keepalives(
                    &socket,
                    &bytes,
                    &targets,
                    &visibility,
                    &mut known_cursor,
                    &mut known_remaining,
                )
                .await;
                // A timed-out batch retains its fair cursor and resumes without
                // another five-second delay. No child outlives this producer.
                known_at = Some(
                    tokio::time::Instant::now()
                        + if complete {
                            KNOWN_KEEPALIVE_INTERVAL
                        } else {
                            Duration::from_millis(10)
                        },
                );
            }
        }
    }
    // Standalone run_scan has no roster owner. Preserve its historical fallback
    // cadence; every production desktop/headless spawn supplies the existing roster.
    let mut idle_sweeps = 0u32;
    loop {
        let ceiling = SCAN_STEADY_INTERVAL
            .saturating_mul(1u32 << idle_sweeps.min(2))
            .min(SCAN_MAX_INTERVAL);
        let max_ms = ceiling.as_millis() as u64;
        let floor_ms = max_ms * 4 / 5;
        let delay = Duration::from_millis(
            floor_ms + uuid::Uuid::new_v4().as_u128() as u64 % (max_ms - floor_ms + 1),
        );
        let triggered = match &trigger {
            Some(notify) => tokio::select! {
                _ = tokio::time::sleep(delay) => false,
                _ = notify.notified() => true,
            },
            None => {
                tokio::time::sleep(delay).await;
                false
            }
        };
        idle_sweeps = if triggered {
            0
        } else {
            idle_sweeps.saturating_add(1)
        };
        let bytes = current_announce(&announce);
        scan_once_with_visibility(&socket, &bytes, discovery_port, &visibility, &mut cursor).await;
    }
}

// Roster cardinality and per-peer routes are bounded by their existing owner.
// Use observed direct discovery IPs, never advertised TCP ports, gateway routes,
// post-office introductions, private authenticated routes or arbitrary history.
fn known_discovery_targets(roster: &Roster, port: u16) -> Vec<SocketAddr> {
    roster
        .peer_records()
        .flat_map(|peer| &peer.routes)
        .filter(|route| {
            matches!(
                route.source,
                crate::discovery::roster::RouteSource::Lan
                    | crate::discovery::roster::RouteSource::Discovery
            )
        })
        .filter_map(|route| match route.addr.ip() {
            IpAddr::V4(ip) => Some(SocketAddr::new(ip.into(), port)),
            IpAddr::V6(_) => None,
        })
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

async fn send_known_keepalives(
    socket: &UdpSocket,
    bytes: &[u8],
    targets: &[SocketAddr],
    visibility: &DiscoveryVisibility,
    cursor: &mut usize,
    remaining: &mut usize,
) -> bool {
    if targets.is_empty() {
        *cursor = 0;
        *remaining = 0;
        return true;
    }
    let start = *cursor % targets.len();
    if *remaining == 0 || *remaining > targets.len() {
        *remaining = targets.len();
    }
    let count = *remaining;
    let mut visited = 0;
    let _ = tokio::time::timeout(SCAN_SWEEP_BUDGET, async {
        for offset in 0..count {
            if offset != 0 && offset % KNOWN_READY_BATCH == 0 {
                tokio::task::yield_now().await;
            }
            let target = targets[(start + offset) % targets.len()];
            visited += 1;
            if matches!(
                visibility.send_announce(socket, bytes, target).await,
                Ok(false)
            ) && !visibility.is_public().await
            {
                return;
            }
        }
    })
    .await;
    *cursor = start.wrapping_add(visited);
    *remaining = remaining.saturating_sub(visited);
    *remaining == 0
}

/// The set of /24 hosts to scan for a given own address: `x.y.z.1..=254` minus
/// our own address. Pure (no I/O) so the target-derivation logic can be unit
/// tested without real interfaces or sockets.
fn scan_targets(own: Ipv4Addr) -> Vec<Ipv4Addr> {
    let [a, b, c, _] = own.octets();
    (1u8..=254)
        .map(|host| Ipv4Addr::new(a, b, c, host))
        .filter(|target| *target != own)
        .collect()
}

fn scan_targets_for_interfaces(own: &[Ipv4Addr]) -> Vec<Ipv4Addr> {
    let local: BTreeSet<_> = own.iter().copied().collect();
    own.iter()
        // The Tailscale interface is routed, not a LAN. Scanning its /24 would
        // send our signed identity announce to unrelated tailnet machines.
        .filter(|addr| {
            let octets = addr.octets();
            !(octets[0] == 100 && (64..128).contains(&octets[1]))
        })
        .flat_map(|addr| scan_targets(*addr))
        .filter(|target| !local.contains(target))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

/// One sweep: enumerate interfaces fresh (they may change) and unicast `bytes` to
/// each unique /24 host except our own addresses. Fire-and-forget; errors ignored.
#[cfg(test)]
async fn scan_once(socket: &UdpSocket, bytes: &[u8], discovery_port: u16) {
    scan_once_with_visibility(
        socket,
        bytes,
        discovery_port,
        &DiscoveryVisibility::default(),
        &mut 0,
    )
    .await;
}

async fn scan_once_with_visibility(
    socket: &UdpSocket,
    bytes: &[u8],
    discovery_port: u16,
    visibility: &DiscoveryVisibility,
    cursor: &mut usize,
) {
    if !visibility.is_public().await {
        return;
    }
    let interfaces = if visibility.physical_lan_only() {
        visibility.physical_ipv4_addrs()
    } else {
        ipv4_interface_addrs()
    };
    let mut targets = scan_targets_for_interfaces(&interfaces)
        .into_iter()
        .map(|ip| SocketAddr::new(IpAddr::V4(ip), discovery_port))
        // A /24 fallback scan can exceed the real interface netmask. Skip
        // disallowed targets instead of ending the scan before another LAN.
        .filter(|target| visibility.accepts_source(*target))
        .collect::<Vec<_>>();
    if targets.is_empty() {
        return;
    }
    let start = *cursor % targets.len();
    targets.rotate_left(start);
    let count = targets.len().min(SCAN_MAX_TARGETS);
    targets.truncate(count);
    let mut visited = 0;
    let _ = tokio::time::timeout(
        SCAN_SWEEP_BUDGET,
        scan_addresses_counted(socket, bytes, targets, visibility, &mut visited),
    )
    .await;
    // Preserve progress even if cancellation or socket backpressure cuts a
    // sweep short. Restarting at zero would starve the last interface forever.
    *cursor = start.wrapping_add(visited);
}

#[cfg(test)]
async fn scan_addresses(
    socket: &UdpSocket,
    bytes: &[u8],
    targets: impl IntoIterator<Item = SocketAddr>,
    visibility: &DiscoveryVisibility,
) -> bool {
    scan_addresses_counted(socket, bytes, targets, visibility, &mut 0).await
}

async fn scan_addresses_counted(
    socket: &UdpSocket,
    bytes: &[u8],
    targets: impl IntoIterator<Item = SocketAddr>,
    visibility: &DiscoveryVisibility,
    visited: &mut usize,
) -> bool {
    // Linux can charge unresolved neighbours to the sending socket until ARP
    // expires. Keep that pressure off the listener used for routed challenges.
    // First-sight replies target the configured discovery port, not this port.
    #[cfg(target_os = "linux")]
    let sweep = {
        let Ok(mut bind) = socket.local_addr() else {
            return false;
        };
        bind.set_port(0);
        let Ok(sender) = UdpSocket::bind(bind).await else {
            return false;
        };
        sender
    };
    #[cfg(target_os = "linux")]
    let socket = &sweep;

    for (index, target) in targets.into_iter().enumerate() {
        if index != 0 {
            tokio::time::sleep(SCAN_PACKET_SPACING).await;
        }
        *visited += 1;
        if matches!(
            visibility.send_announce(socket, bytes, target).await,
            Ok(false)
        ) {
            return false;
        }
    }
    true
}

// Interface identity matters even when a replacement adapter has the same IP.
// Inventory failures retain the last observation instead of inventing a handoff.
type InterfaceSnapshot = BTreeSet<(String, IpAddr, Option<u32>)>;
const INTERFACE_POLL_INTERVAL: Duration = Duration::from_secs(2);
const REJOIN_INTERVAL: Duration = Duration::from_secs(30);

fn interface_snapshot() -> Option<InterfaceSnapshot> {
    Some(
        if_addrs::get_if_addrs()
            .ok()?
            .into_iter()
            .filter(|iface| !iface.is_loopback())
            .map(|iface| (iface.name.clone(), iface.ip(), iface.index))
            .collect(),
    )
}

fn update_interface_snapshot(
    previous: &mut Option<InterfaceSnapshot>,
    current: Option<InterfaceSnapshot>,
) -> bool {
    let Some(current) = current else {
        return false;
    };
    let changed = previous.as_ref() != Some(&current);
    *previous = Some(current);
    changed
}

/// Rejoin and wake the existing privacy-gated producers when interfaces change.
/// The periodic fallback still retries joins that failed without another change.
async fn run_rejoin(
    socket: Arc<UdpSocket>,
    trigger: Arc<Notify>,
    network_changes: Option<tokio::sync::watch::Sender<u64>>,
) {
    // Subscribe before the first inventory so a concurrent handoff remains
    // observable. Failure falls back to the existing short poll.
    #[cfg(any(target_os = "linux", target_os = "macos", windows))]
    let mut events = super::interface_events::InterfaceEvents::subscribe().ok();
    let mut previous = interface_snapshot();
    let mut last_rejoin = Instant::now();
    loop {
        #[cfg(any(target_os = "linux", target_os = "macos", windows))]
        if let Some(watcher) = &mut events {
            let remaining = REJOIN_INTERVAL.saturating_sub(last_rejoin.elapsed());
            tokio::select! {
                result = watcher.next() => {
                    if result.is_err() {
                        events = None;
                    }
                }
                _ = tokio::time::sleep(remaining) => {}
            }
        } else {
            tokio::time::sleep(INTERFACE_POLL_INTERVAL).await;
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
        tokio::time::sleep(INTERFACE_POLL_INTERVAL).await;
        let changed = update_interface_snapshot(&mut previous, interface_snapshot());
        if changed || last_rejoin.elapsed() >= REJOIN_INTERVAL {
            join_discovery_group_all_ifaces(&socket);
            last_rejoin = Instant::now();
        }
        if changed {
            // Includes the desktop's routed candidate task when supplied by its
            // participant owner; headless hosts share the same LAN wake path.
            if let Some(changes) = &network_changes {
                changes.send_modify(|generation| *generation = generation.wrapping_add(1));
            }
            trigger.notify_waiters();
        }
    }
}

/// Spawn the full discovery task set on one shared `socket` and return their
/// handles: listen (with announce/response reply), multicast broadcast (2s),
/// unicast /24 scan fallback, and periodic multicast re-join. The three call sites
/// (desktop runtime, CLI node, post office) all use this — they only differ in the
/// prebuilt `announce` they pass.
pub fn spawn_discovery(
    socket: Arc<UdpSocket>,
    roster: Arc<Mutex<Roster>>,
    announce: Announce,
    self_user_id: String,
    discovery_port: u16,
) -> Vec<JoinHandle<()>> {
    spawn_discovery_with_trigger(
        socket,
        roster,
        shared_announce(&announce),
        self_user_id,
        discovery_port,
        None,
    )
}

/// As [`spawn_discovery`], but the broadcast and scan loops also watch `trigger`:
/// a `notify_waiters()` on it fires an immediate re-announce AND an immediate /24
/// sweep (in addition to their timers). The desktop runtime wires this to a manual
/// "announce now / rescan" control so a user can force first-contact when LAN
/// discovery is flaky. Pass `None` (or use [`spawn_discovery`]) when no manual
/// trigger is needed.
pub fn spawn_discovery_with_trigger(
    socket: Arc<UdpSocket>,
    roster: Arc<Mutex<Roster>>,
    announce: SharedAnnounce,
    self_user_id: String,
    discovery_port: u16,
    trigger: Option<Arc<Notify>>,
) -> Vec<JoinHandle<()>> {
    spawn_discovery_with_visibility(
        socket,
        roster,
        announce,
        self_user_id,
        discovery_port,
        trigger,
        Arc::new(DiscoveryVisibility::default()),
    )
}

/// Spawn discovery with a shared disclosure gate. Private visibility suppresses
/// all UDP identity advertisements, including replies and triggered scans, but
/// retains passive discovery and multicast membership. This is NOT application
/// admission: the host must enforce account/author permissions separately.
/// Set the initial state before spawning to avoid a public startup burst.
pub fn spawn_discovery_with_visibility(
    socket: Arc<UdpSocket>,
    roster: Arc<Mutex<Roster>>,
    announce: SharedAnnounce,
    self_user_id: String,
    discovery_port: u16,
    trigger: Option<Arc<Notify>>,
    visibility: Arc<DiscoveryVisibility>,
) -> Vec<JoinHandle<()>> {
    spawn_discovery_with_routed(
        socket,
        roster,
        announce,
        self_user_id,
        discovery_port,
        trigger,
        visibility,
        None,
    )
}

/// Launch LAN discovery plus optional routed-query handling on the same UDP socket.
pub fn spawn_discovery_with_routed(
    socket: Arc<UdpSocket>,
    roster: Arc<Mutex<Roster>>,
    announce: SharedAnnounce,
    self_user_id: String,
    discovery_port: u16,
    trigger: Option<Arc<Notify>>,
    visibility: Arc<DiscoveryVisibility>,
    routed: Option<Arc<RoutedDiscovery>>,
) -> Vec<JoinHandle<()>> {
    spawn_discovery_with_network_changes(
        socket,
        roster,
        announce,
        self_user_id,
        discovery_port,
        trigger,
        visibility,
        routed,
        None,
    )
    .into_handles()
}

/// Named producer ownership; public callers retain the historical four-handle order.
pub(crate) struct DiscoveryTasks {
    listener: JoinHandle<()>,
    broadcast: JoinHandle<()>,
    scan: JoinHandle<()>,
    rejoin: JoinHandle<()>,
    #[cfg(test)]
    first_polls: Arc<std::sync::atomic::AtomicUsize>,
}

impl DiscoveryTasks {
    pub(crate) fn into_handles(self) -> Vec<JoinHandle<()>> {
        vec![self.listener, self.broadcast, self.scan, self.rejoin]
    }
    #[cfg(test)]
    pub(crate) fn ambient_ids(&self) -> [tokio::task::Id; 3] {
        [self.broadcast.id(), self.scan.id(), self.rejoin.id()]
    }
    #[cfg(test)]
    pub(crate) fn ambient_first_polls(&self) -> Arc<std::sync::atomic::AtomicUsize> {
        self.first_polls.clone()
    }
}

#[cfg(test)]
fn spawn_observed_ambient(
    future: impl std::future::Future<Output = ()> + Send + 'static,
    first_polls: Arc<std::sync::atomic::AtomicUsize>,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        first_polls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        future.await;
    })
}

pub(crate) fn spawn_discovery_with_network_changes(
    socket: Arc<UdpSocket>,
    roster: Arc<Mutex<Roster>>,
    announce: SharedAnnounce,
    self_user_id: String,
    discovery_port: u16,
    trigger: Option<Arc<Notify>>,
    visibility: Arc<DiscoveryVisibility>,
    routed: Option<Arc<RoutedDiscovery>>,
    network_changes: Option<tokio::sync::watch::Sender<u64>>,
) -> DiscoveryTasks {
    let trigger = trigger.unwrap_or_else(|| Arc::new(Notify::new()));
    let target: SocketAddr = (
        crate::transport::net::DISCOVERY_MULTICAST_GROUP,
        discovery_port,
    )
        .into();
    #[cfg(test)]
    let first_polls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let listener = tokio::spawn(run_listen_with_routed(
        Arc::clone(&socket),
        roster.clone(),
        self_user_id,
        Arc::clone(&announce),
        discovery_port,
        Arc::clone(&visibility),
        routed,
    ));
    let broadcast = run_broadcast_with_visibility(
        Arc::clone(&socket),
        Arc::clone(&announce),
        target,
        Duration::from_secs(2),
        Some(Arc::clone(&trigger)),
        Arc::clone(&visibility),
    );
    #[cfg(test)]
    let broadcast = spawn_observed_ambient(broadcast, first_polls.clone());
    #[cfg(not(test))]
    let broadcast = tokio::spawn(broadcast);
    let scan = run_scan_with_roster(
        Arc::clone(&socket),
        announce,
        discovery_port,
        Some(Arc::clone(&trigger)),
        visibility,
        Some(roster),
    );
    #[cfg(test)]
    let scan = spawn_observed_ambient(scan, first_polls.clone());
    #[cfg(not(test))]
    let scan = tokio::spawn(scan);
    let rejoin = run_rejoin(socket, trigger, network_changes);
    #[cfg(test)]
    let rejoin = spawn_observed_ambient(rejoin, first_polls.clone());
    #[cfg(not(test))]
    let rejoin = tokio::spawn(rejoin);
    DiscoveryTasks {
        listener,
        broadcast,
        scan,
        rejoin,
        #[cfg(test)]
        first_polls,
    }
}

/// IPv6 uses unicast only; the existing IPv4 LAN multicast loop remains separate.
pub fn spawn_routed_listener(
    socket: Arc<UdpSocket>,
    roster: Arc<Mutex<Roster>>,
    announce: SharedAnnounce,
    self_user_id: String,
    discovery_port: u16,
    visibility: Arc<DiscoveryVisibility>,
    routed: Arc<RoutedDiscovery>,
) -> JoinHandle<()> {
    tokio::spawn(run_listen_with_routed(
        socket,
        roster,
        self_user_id,
        announce,
        discovery_port,
        visibility,
        Some(routed),
    ))
}

#[cfg(test)]
#[path = "privacy_tests.rs"]
mod privacy_tests;

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn idle_discovery_keeps_known_unicast_lease_without_repeating_subnet_inventory() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let producer = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let receiver = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let discovery_port = receiver.local_addr().unwrap().port();
        let identity = DeviceIdentity::generate();
        let remote = DeviceIdentity::generate();
        // TCP listener ports are deliberately unrelated to the UDP discovery port.
        let own = Announce::new(&identity, "producer", 54321);
        let peer = Announce::new(&remote, "receiver", 54322);
        let roster = Arc::new(Mutex::new(Roster::default()));
        roster
            .lock()
            .unwrap()
            .update(&peer, "127.0.0.1".parse().unwrap(), &identity.user_id());
        let received = Arc::new(Mutex::new(Roster::default()));
        received
            .lock()
            .unwrap()
            .update(&own, "127.0.0.1".parse().unwrap(), &remote.user_id());
        let peer_socket = receiver.clone();
        let producer_address = producer.local_addr().unwrap();
        let heartbeat_bytes = encode(&peer);
        let heartbeat = tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(5)).await;
                peer_socket
                    .send_to(&heartbeat_bytes, producer_address)
                    .await
                    .unwrap();
            }
        });
        let listening = tokio::spawn(run_listen(
            receiver.clone(),
            received.clone(),
            remote.user_id(),
            shared_announce(&peer),
            producer.local_addr().unwrap().port(),
        ));
        let inventories = Arc::new(AtomicUsize::new(0));
        let visibility = Arc::new(DiscoveryVisibility::with_inventory(true, {
            let inventories = inventories.clone();
            move || {
                inventories.fetch_add(1, Ordering::SeqCst);
                vec![crate::discovery::scope::LanInterface {
                    address: "127.0.0.2".parse().unwrap(),
                    prefix: 24,
                    index: None,
                }]
            }
        }));
        visibility.set_physical_lan_only(true).await;
        let trigger = Arc::new(Notify::new());
        let mut handles = spawn_discovery_with_routed(
            producer,
            roster,
            shared_announce(&own),
            identity.user_id(),
            discovery_port,
            Some(trigger.clone()),
            visibility.clone(),
            None,
        );
        // Interface-owner behavior has its own real notification tests. Keep
        // this injected inventory stable independently of the host's adapters.
        handles[3].abort();
        let result = async {
            tokio::time::sleep(Duration::from_secs(10)).await;
            let baseline = inventories.load(Ordering::SeqCst);
            let first_seen = received
                .lock()
                .unwrap()
                .get(&identity.user_id())
                .unwrap()
                .last_seen;
            // Roster public leases use std::Instant, so this proof uses wall
            // time rather than a paused Tokio clock that cannot expire them.
            tokio::time::sleep(Duration::from_secs(16)).await;
            let observed = received
                .lock()
                .unwrap()
                .get(&identity.user_id())
                .unwrap()
                .clone();
            assert!(
                observed.last_seen > first_seen,
                "known discovery IP must receive keepalives"
            );
            assert!(
                observed.presence_deadline(Instant::now()).is_some(),
                "unicast-only public presence must remain current beyond its fifteen-second lease"
            );
            let extra = inventories.load(Ordering::SeqCst) - baseline;
            assert!(
                extra < 64,
                "settled known peers must not enumerate/filter/send a full subnet every few seconds: {extra} inventory evaluations"
            );
            let before_trigger = inventories.load(Ordering::SeqCst);
            trigger.notify_waiters();
            tokio::time::timeout(Duration::from_secs(1), async {
                while inventories.load(Ordering::SeqCst) < before_trigger + 200 {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            })
            .await
            .expect("manual/interface rescan trigger must bypass sparse fallback");
            visibility.set_public(false).await;
            let private_inventory = inventories.load(Ordering::SeqCst);
            trigger.notify_waiters();
            tokio::time::sleep(Duration::from_millis(100)).await;
            assert_eq!(
                inventories.load(Ordering::SeqCst),
                private_inventory,
                "withdrawn visibility gates even triggered inventory work"
            );
            visibility.set_public(true).await;
            tokio::time::timeout(Duration::from_secs(1), async {
                while inventories.load(Ordering::SeqCst) == private_inventory {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            })
            .await
            .expect("restored visibility permits the next rescan immediately");
            // Reuse the passive fixture's UDP listener for a newly joining
            // identity. Its own startup scan must discover the settled producer.
            listening.abort();
            heartbeat.abort();
            let late = DeviceIdentity::generate();
            let late_proof = Announce::new(&late, "late joining device", 54323);
            let late_roster = Arc::new(Mutex::new(Roster::default()));
            handles.push(tokio::spawn(run_listen(
                receiver.clone(),
                late_roster.clone(),
                late.user_id(),
                shared_announce(&late_proof),
                producer_address.port(),
            )));
            handles.push(tokio::spawn(run_scan_with_visibility(
                receiver.clone(),
                shared_announce(&late_proof),
                producer_address.port(),
                None,
                visibility.clone(),
            )));
            tokio::time::timeout(Duration::from_secs(3), async {
                loop {
                    if late_roster
                        .lock()
                        .unwrap()
                        .get(&identity.user_id())
                        .is_some()
                    {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            })
            .await
            .expect("late startup scan plus first-sight reply discovers a settled identity");
        };
        use futures_util::FutureExt;
        let outcome = std::panic::AssertUnwindSafe(result).catch_unwind().await;
        heartbeat.abort();
        listening.abort();
        let _ = heartbeat.await;
        let _ = listening.await;
        for handle in &handles {
            handle.abort();
        }
        for handle in handles.drain(..) {
            let _ = handle.await;
        }
        if let Err(panic) = outcome {
            std::panic::resume_unwind(panic);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn idle_discovery_hidden_scan_does_not_enumerate_interfaces() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let socket = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let inventories = Arc::new(AtomicUsize::new(0));
        let visibility = Arc::new(DiscoveryVisibility::with_inventory(false, {
            let inventories = inventories.clone();
            move || {
                inventories.fetch_add(1, Ordering::SeqCst);
                vec![crate::discovery::scope::LanInterface {
                    address: "127.0.0.2".parse().unwrap(),
                    prefix: 24,
                    index: None,
                }]
            }
        }));
        visibility.set_physical_lan_only(true).await;
        let identity = DeviceIdentity::generate();
        let worker = tokio::spawn(run_scan_with_visibility(
            socket,
            shared_announce(&Announce::new(&identity, "hidden", 54321)),
            47474,
            None,
            visibility,
        ));
        let result = async {
            tokio::task::yield_now().await;
            tokio::time::advance(Duration::from_secs(2)).await;
            for _ in 0..32 {
                tokio::task::yield_now().await;
            }
            assert_eq!(
                inventories.load(Ordering::SeqCst),
                0,
                "hidden scan must gate before interface inventory and target construction"
            );
        };
        use futures_util::FutureExt;
        let outcome = std::panic::AssertUnwindSafe(result).catch_unwind().await;
        worker.abort();
        let _ = worker.await;
        if let Err(panic) = outcome {
            std::panic::resume_unwind(panic);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn idle_discovery_restoration_with_empty_roster_wakes_unknown_scan() {
        let sender = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let receiver = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let visibility = Arc::new(DiscoveryVisibility::with_inventory(false, || {
            vec![crate::discovery::scope::LanInterface {
                address: "127.0.0.2".parse().unwrap(),
                prefix: 24,
                index: None,
            }]
        }));
        visibility.set_physical_lan_only(true).await;
        let identity = DeviceIdentity::generate();
        let own = Announce::new(&identity, "restored", 54321);
        let worker = tokio::spawn(run_scan_with_roster(
            sender,
            shared_announce(&own),
            receiver.local_addr().unwrap().port(),
            None,
            visibility.clone(),
            Some(Arc::new(Mutex::new(Roster::default()))),
        ));
        let result = async {
            tokio::task::yield_now().await;
            for _ in 0..9 {
                tokio::time::advance(Duration::from_secs(1)).await;
                for _ in 0..16 {
                    tokio::task::yield_now().await;
                }
            }
            visibility.set_public(true).await;
            let mut bytes = [0; 2048];
            let (len, _) = tokio::time::timeout(
                Duration::from_secs(1),
                receiver.recv_from(&mut bytes),
            )
            .await
            .expect(
                "visibility restoration must not wait for three-hundred-second unknown-host repair",
            )
            .unwrap();
            assert_eq!(decode(&bytes[..len]), Some(own));
        };
        use futures_util::FutureExt;
        let outcome = std::panic::AssertUnwindSafe(result).catch_unwind().await;
        worker.abort();
        let _ = worker.await;
        if let Err(panic) = outcome {
            std::panic::resume_unwind(panic);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn idle_discovery_first_known_endpoint_wakes_parked_keepalive() {
        let sender = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let receiver = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let visibility = Arc::new(DiscoveryVisibility::with_inventory(true, || {
            vec![crate::discovery::scope::LanInterface {
                address: Ipv4Addr::LOCALHOST.into(),
                prefix: 32,
                index: None,
            }]
        }));
        visibility.set_physical_lan_only(true).await;
        let own = Announce::new(&DeviceIdentity::generate(), "sender", 54321);
        let peer = Announce::new(&DeviceIdentity::generate(), "receiver", 54322);
        let roster = Arc::new(Mutex::new(Roster::default()));
        let worker = tokio::spawn(run_scan_with_roster(
            sender,
            shared_announce(&own),
            receiver.local_addr().unwrap().port(),
            None,
            visibility,
            Some(roster.clone()),
        ));
        tokio::task::yield_now().await;
        for _ in 0..9 {
            tokio::time::advance(Duration::from_secs(1)).await;
            tokio::task::yield_now().await;
        }
        roster
            .lock()
            .unwrap()
            .update(&peer, Ipv4Addr::LOCALHOST.into(), &own.user_id);
        let mut bytes = [0; 2048];
        let observed =
            tokio::time::timeout(Duration::from_secs(1), receiver.recv_from(&mut bytes)).await;
        worker.abort();
        let _ = worker.await;
        let (len, _) = observed.expect("first route must wake keepalive").unwrap();
        assert_eq!(decode(&bytes[..len]), Some(own));
    }

    #[tokio::test]
    async fn idle_discovery_known_ready_batches_reach_tail_beyond_subnet_budget() {
        let sender = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let receiver = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        // Maximum retained roster1024 x eight routes. The tail is well beyond
        // the512unknown-target cap and cannot wait behind2ms-per-packet pacing.
        let mut targets =
            vec!["127.0.0.2:9".parse().unwrap(); crate::discovery::roster::MAX_PEERS * 8 - 64];
        targets.extend(std::iter::repeat_n(receiver.local_addr().unwrap(), 64));
        let mut cursor = 0;
        let mut remaining = 0;
        assert!(
            send_known_keepalives(
                &sender,
                b"known",
                &targets,
                &DiscoveryVisibility::default(),
                &mut cursor,
                &mut remaining
            )
            .await
        );
        assert_eq!(cursor, targets.len());
        assert_eq!(remaining, 0);
        let mut bytes = [0; 32];
        let (len, _) = tokio::time::timeout(Duration::from_secs(1), receiver.recv_from(&mut bytes))
            .await
            .expect("bounded ready batches must reach known tail without another timer period")
            .unwrap();
        assert_eq!(&bytes[..len], b"known");
    }

    #[test]
    fn idle_discovery_known_targets_use_udp_port_and_exclude_gateway_introductions() {
        let mut roster = Roster::default();
        let direct = Announce::new(&DeviceIdentity::generate(), "direct", 54321);
        roster.update(&direct, "127.0.0.1".parse().unwrap(), "self");
        let gateway = Announce::new_post_office_with_account(
            &DeviceIdentity::generate(),
            &crate::identity::account::Account::generate(),
            "gateway only",
            54322,
        );
        assert!(
            roster
                .update_gateway(&gateway, "127.0.0.2".parse().unwrap(), 54322, "self")
                .accepted()
        );
        let introduced = Announce::new_with_account(
            &DeviceIdentity::generate(),
            &crate::identity::account::Account::generate(),
            "introduced only",
            54323,
        );
        assert!(
            roster
                .update_relayed(&introduced, "127.0.0.3:54324".parse().unwrap(), "self")
                .accepted()
        );
        assert_eq!(
            known_discovery_targets(&roster, 47475),
            vec!["127.0.0.1:47475".parse().unwrap()]
        );
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn fallback_sweep_leaves_linux_routed_sender_independent() {
        let listener = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let peer = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let target = peer.local_addr().unwrap();
        let visibility = DiscoveryVisibility::default();
        assert!(scan_addresses(&listener, b"scan", [target, target], &visibility).await);
        let receive = || async {
            let mut data = [0; 16];
            let (len, source) =
                tokio::time::timeout(Duration::from_secs(2), peer.recv_from(&mut data))
                    .await
                    .unwrap()
                    .unwrap();
            (data[..len].to_vec(), source)
        };
        let (bytes, source) = receive().await;
        let bound = listener.local_addr().unwrap();
        assert_eq!(source.ip(), bound.ip());
        assert_ne!(source.port(), bound.port());
        assert_eq!(bytes, b"scan");
        assert_eq!(receive().await, (bytes, source));
        visibility
            .with_routed_send(listener.send_to(b"query", target))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(receive().await, (b"query".to_vec(), bound));
    }

    #[tokio::test]
    async fn fallback_scan_paces_datagrams_instead_of_bursting_a_subnet() {
        let socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let receiver = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let target = receiver.local_addr().unwrap();
        let started = Instant::now();
        assert!(
            scan_addresses(
                &socket,
                b"scan",
                std::iter::repeat_n(target, 32),
                &DiscoveryVisibility::default()
            )
            .await
        );
        assert!(
            started.elapsed() >= Duration::from_millis(50),
            "fallback probes must be paced"
        );
    }

    #[tokio::test]
    async fn exact_local_announce_bypasses_scope_inventory_but_peer_still_discovers() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let receiver = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let sender = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let target = receiver.local_addr().unwrap();
        let own = DeviceIdentity::generate();
        let peer = DeviceIdentity::generate();
        let own_announce = Announce::new(&own, "self", 43210);
        let peer_announce = Announce::new(&peer, "peer", 43211);
        let inventories = Arc::new(AtomicUsize::new(0));
        let visibility = Arc::new(DiscoveryVisibility::with_inventory(true, {
            let inventories = inventories.clone();
            move || {
                inventories.fetch_add(1, Ordering::SeqCst);
                vec![crate::discovery::scope::LanInterface {
                    address: "127.0.0.2".parse().unwrap(),
                    prefix: 24,
                    index: None,
                }]
            }
        }));
        visibility.set_physical_lan_only(true).await;
        let roster = Arc::new(Mutex::new(Roster::default()));
        let worker = tokio::spawn(run_listen_with_visibility(
            receiver,
            roster.clone(),
            own.user_id(),
            shared_announce(&own_announce),
            sender.local_addr().unwrap().port(),
            visibility,
        ));
        let result = tokio::time::timeout(Duration::from_secs(2), async {
            sender
                .send_to(&encode(&own_announce), target)
                .await
                .unwrap();
            sender
                .send_to(&encode(&peer_announce), target)
                .await
                .unwrap();
            let mut reply = [0; 2048];
            let (bytes, _) = sender.recv_from(&mut reply).await.unwrap();
            assert_eq!(reply[..bytes], encode(&own_announce));
        })
        .await;
        worker.abort();
        let _ = worker.await;
        result.expect("the peer should receive a first-contact reply");
        assert_eq!(roster.lock().unwrap().peers().len(), 1);
        // Initial scope, incoming peer admission and outbound reply admission.
        assert_eq!(inventories.load(Ordering::SeqCst), 3);
    }

    #[test]
    fn interface_changes_refresh_discovery_without_waiting_for_periodic_rejoin() {
        let first = [("en0".to_owned(), "192.168.1.10".parse().unwrap(), Some(2))].into();
        let mut previous = Some(first);
        assert!(!update_interface_snapshot(&mut previous, None));
        let first = previous.clone();
        assert!(!update_interface_snapshot(&mut previous, first));
        let moved = [("en0".to_owned(), "192.168.2.10".parse().unwrap(), Some(2))].into();
        assert!(update_interface_snapshot(&mut previous, Some(moved)));
        let changed_adapter = [("en1".to_owned(), "192.168.2.10".parse().unwrap(), Some(3))].into();
        assert!(update_interface_snapshot(
            &mut previous,
            Some(changed_adapter)
        ));
        assert!(update_interface_snapshot(
            &mut previous,
            Some(BTreeSet::new())
        ));
        let returned = [("en1".to_owned(), "192.168.2.10".parse().unwrap(), Some(3))].into();
        assert!(update_interface_snapshot(&mut previous, Some(returned)));
        assert!(INTERFACE_POLL_INTERVAL <= Duration::from_secs(2));
    }

    #[test]
    fn udp_peer_reset_and_refusal_are_retryable_but_local_socket_failures_are_fatal() {
        use std::io::{Error, ErrorKind};
        for kind in [ErrorKind::ConnectionReset, ErrorKind::ConnectionRefused] {
            assert!(
                retryable_udp_receive_error(&Error::from(kind)),
                "peer error {kind:?} must not stop discovery"
            );
        }
        for kind in [
            ErrorKind::InvalidInput,
            ErrorKind::PermissionDenied,
            ErrorKind::NotConnected,
        ] {
            assert!(
                !retryable_udp_receive_error(&Error::from(kind)),
                "local socket failure {kind:?} must remain fatal"
            );
        }
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn windows_listener_survives_icmp_reset_from_a_stopped_udp_peer() {
        let listener = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let listen_addr = listener.local_addr().unwrap();
        let departed = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let departed_addr = departed.local_addr().unwrap();
        drop(departed);
        // Windows reports the ICMP port-unreachable reply as WSAECONNRESET on
        // this same unconnected socket's next recv_from, not as a send failure.
        listener
            .send_to(b"departed-peer", departed_addr)
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(2), listener.readable())
            .await
            .expect("Windows should deliver the closed peer's ICMP error")
            .unwrap();

        let roster = Arc::new(Mutex::new(Roster::default()));
        let own = DeviceIdentity::generate();
        let peer = DeviceIdentity::generate();
        let sender = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let task = tokio::spawn(run_listen(
            Arc::clone(&listener),
            Arc::clone(&roster),
            own.user_id(),
            shared_announce(&Announce::new(&own, "local", 1)),
            sender.local_addr().unwrap().port(),
        ));
        let received = tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                sender
                    .send_to(&encode(&Announce::new(&peer, "live", 4000)), listen_addr)
                    .await
                    .unwrap();
                if roster.lock().unwrap().get(&peer.user_id()).is_some() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await;
        let exited = task.is_finished();
        task.abort();
        let _ = task.await;
        assert!(
            received.is_ok(),
            "fresh signed announces were lost after the UDP peer reset"
        );
        assert!(
            !exited,
            "discovery listener exited after a transient peer reset"
        );
    }

    use super::*;
    use crate::identity::device::DeviceIdentity;
    use std::net::{IpAddr, Ipv4Addr};

    fn source() -> SocketAddr {
        SocketAddr::new(IpAddr::V4(Ipv4Addr::new(127, 0, 0, 1)), 12345)
    }

    #[tokio::test]
    async fn pinned_gateway_query_recovers_after_another_loopback_client_consumes_reply_budget() {
        use crate::identity::account::Account;
        use crate::postoffice::gateway::query_pinned_relay;
        use futures_util::FutureExt;
        use std::sync::atomic::{AtomicUsize, Ordering};

        let identity = Arc::new(DeviceIdentity::generate());
        let account = Account::generate();
        let announce = Announce::new_post_office_with_account(&identity, &account, "hub", 41001);
        let socket = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let endpoint = socket.local_addr().unwrap();
        let replies = Arc::new(AtomicUsize::new(0));
        let routed = Arc::new(RoutedDiscovery::new({
            let identity = identity.clone();
            let replies = replies.clone();
            Arc::new(move |nonce, announce| {
                let response = query::encode_response(nonce, announce, &identity);
                if response.is_some() {
                    replies.fetch_add(1, Ordering::SeqCst);
                }
                response
            })
        }));
        let server = tokio::spawn(run_listen_with_routed(
            socket,
            Arc::new(Mutex::new(Roster::default())),
            identity.user_id(),
            shared_announce(&announce),
            endpoint.port(),
            Arc::new(DiscoveryVisibility::default()),
            Some(routed.clone()),
        ));
        let observed = std::panic::AssertUnwindSafe(async {
            // Prime with exactly one datagram. A retrying primer could leave
            // a duplicate nonce queued and falsely satisfy the later witness.
            let primer = UdpSocket::bind("127.0.0.1:0").await.unwrap();
            let nonce = uuid::Uuid::new_v4().into_bytes();
            primer.send_to(&query::encode_query(nonce), endpoint).await.unwrap();
            let mut bytes = [0u8; 2048];
            let (len, from) = tokio::time::timeout(
                Duration::from_secs(4), primer.recv_from(&mut bytes),
            ).await.expect("the single priming datagram must receive a real reply").unwrap();
            assert_eq!(from, endpoint);
            assert_eq!(query::decode_response(&bytes[..len], nonce), Some(announce.clone()),
                "the first real signed query must consume the pinned per-IP allowance");
            assert_eq!(replies.load(Ordering::SeqCst), 1);
            let denied = Arc::new(tokio::sync::Notify::new());
            {
                let mut budget = routed.replies.lock().unwrap();
                let consumed = budget.recent[&endpoint.ip()];
                budget.observed_window = Some((consumed, denied.clone()));
            }
            let expected = identity.user_id();
            let second = query_pinned_relay(endpoint, &expected);
            tokio::pin!(second);
            // Poll the same real query until its datagram is actually rejected
            // by the consumed per-IP quota. Its own four-second deadline bounds
            // this observation; no silence interval certifies packet reception.
            tokio::select! {
                biased;
                () = denied.notified() => {}
                proof = second.as_mut() => panic!(
                    "the consumed quota must reject the query before completion: {proof:?}"
                ),
            }
            assert_eq!(replies.load(Ordering::SeqCst), 1, "a rejected query must not be signed");
            // Return to the real clock. The original query must recover by its
            // own retransmission, with no cancellation, restart or quota reset.
            routed.replies.lock().unwrap().observed_window = None;
            let proof = second.await;
            assert_eq!(proof, Some(announce), "the second pinned gateway query must recover from the quota drop within its existing four-second request budget");
        }).catch_unwind().await;
        server.abort();
        let stopped = server.await;
        if let Err(panic) = observed {
            std::panic::resume_unwind(panic);
        }
        assert!(
            stopped.is_ok() || stopped.as_ref().is_err_and(|error| error.is_cancelled()),
            "the real responder must be joined without a hidden task panic"
        );
    }

    #[tokio::test]
    async fn routed_query_discovers_a_peer_without_sending_our_identity_first() {
        routed_query_roundtrip(Duration::ZERO, Duration::from_secs(15)).await;
    }

    #[tokio::test]
    async fn slow_signed_udp_roundtrip_adapts_online_lease_to_sixty_seconds() {
        routed_query_roundtrip(Duration::from_millis(500), Duration::from_secs(60)).await;
    }

    async fn routed_query_roundtrip(delay: Duration, expected_lease: Duration) {
        let alice = Arc::new(DeviceIdentity::generate());
        let bob = Arc::new(DeviceIdentity::generate());
        let bob_account = crate::identity::account::Account::generate();
        let a_socket = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let b_socket = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let a_roster = Arc::new(Mutex::new(Roster::default()));
        let b_roster = Arc::new(Mutex::new(Roster::default()));
        let a_queries = Arc::new(RoutedDiscovery::new({
            let alice = Arc::clone(&alice);
            Arc::new(move |nonce, announce| query::encode_response(nonce, announce, &alice))
        }));
        let b_queries = Arc::new(RoutedDiscovery::new({
            let bob = Arc::clone(&bob);
            Arc::new(move |nonce, announce| {
                std::thread::sleep(delay);
                query::encode_response(nonce, announce, &bob)
            })
        }));
        a_queries.enable_trace();
        b_queries.enable_trace();
        let a_task = tokio::spawn(run_listen_with_routed(
            Arc::clone(&a_socket),
            Arc::clone(&a_roster),
            alice.user_id(),
            shared_announce(&Announce::new(&alice, "Alice", 41001)),
            47474,
            Arc::new(DiscoveryVisibility::default()),
            Some(Arc::clone(&a_queries)),
        ));
        let b_task = tokio::spawn(run_listen_with_routed(
            Arc::clone(&b_socket),
            Arc::clone(&b_roster),
            bob.user_id(),
            shared_announce(&Announce::new_with_account(
                &bob,
                &bob_account,
                "Bob",
                41002,
            )),
            47474,
            Arc::new(DiscoveryVisibility::default()),
            Some(Arc::clone(&b_queries)),
        ));
        let watermark = a_queries.trace_watermark();
        a_queries
            .probe(&a_socket, b_socket.local_addr().unwrap())
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(2), async {
            while a_roster.lock().unwrap().get(&bob.user_id()).is_none() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("query discovered Bob");
        {
            let roster = a_roster.lock().unwrap();
            let peer = roster.get(&bob.user_id()).unwrap();
            let route = peer
                .routes
                .iter()
                .find(|r| r.source == crate::discovery::roster::RouteSource::RoutedQuery)
                .unwrap();
            assert_eq!(
                route.presence_expires_at.unwrap() - route.last_seen,
                expected_lease
            );
        }
        let endpoint = b_socket.local_addr().unwrap();
        assert!(a_queries.fresh_certified_probe_since(
            watermark,
            endpoint,
            &bob.user_id(),
            &bob_account.account_id()
        ));
        assert!(!a_queries.fresh_certified_probe_since(
            watermark,
            endpoint,
            "other-user",
            &bob_account.account_id()
        ));
        assert!(!a_queries.fresh_certified_probe_since(
            watermark,
            endpoint,
            &bob.user_id(),
            "other-account"
        ));
        assert!(!a_queries.fresh_certified_probe_since(
            watermark,
            a_socket.local_addr().unwrap(),
            &bob.user_id(),
            &bob_account.account_id()
        ));
        assert!(!a_queries.fresh_certified_probe_since(
            a_queries.trace_watermark(),
            endpoint,
            &bob.user_id(),
            &bob_account.account_id()
        ));
        let (_, source_events) = a_queries.trace_snapshot();
        assert!(
            source_events
                .iter()
                .any(|event| event.stage == "response_accepted" && event.outcome == "true")
        );
        assert!(
            source_events
                .iter()
                .any(|event| event.stage == "roster_updated")
        );
        let (_, target_events) = b_queries.trace_snapshot();
        for stage in [
            "received",
            "query_decoded",
            "query_quota",
            "announce_decoded",
            "response_signed",
            "response_sent",
        ] {
            assert!(
                target_events.iter().any(|event| event.stage == stage),
                "missing {stage}: {target_events:?}"
            );
        }
        let source = a_socket.local_addr().unwrap();
        let first = target_events
            .iter()
            .find(|event| event.stage == "query_decoded")
            .unwrap();
        assert_eq!(first.endpoint, source);
        assert!(first.nonce.is_some());
        assert!(
            target_events
                .windows(2)
                .all(|events| events[0].elapsed_ms <= events[1].elapsed_ms)
        );
        {
            let mut budget = b_queries.replies.lock().unwrap();
            let consumed = budget.recent[&source.ip()];
            budget.observed_window = Some((consumed, Arc::new(Notify::new())));
        }
        a_queries
            .probe(&a_socket, b_socket.local_addr().unwrap())
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(2), async {
            while !b_queries
                .trace_snapshot()
                .1
                .iter()
                .any(|event| event.stage == "query_quota" && event.outcome == "false")
            {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("actual second UDP query must witness quota rejection");
        let untraced = RoutedDiscovery::new(Arc::new(|_, _| None));
        untraced.witness("unused", source, None, || {
            panic!("disabled tracing must not construct outcome metadata")
        });
        assert!(untraced.trace_snapshot().1.is_empty());
        let before = a_queries.trace_snapshot().1.len();
        for _ in 0..130 {
            b_queries.witness("bound_control", source, None, || "fixed".into());
        }
        let (omitted, bounded) = b_queries.trace_snapshot();
        assert_eq!(bounded.len(), 128);
        assert!(omitted >= 2);
        assert_eq!(a_queries.trace_snapshot().1.len(), before);
        for _ in 0..130 {
            a_queries.witness("omitted_control", source, None, || "fixed".into());
        }
        assert!(
            !a_queries.fresh_certified_probe_since(
                watermark,
                endpoint,
                &bob.user_id(),
                &bob_account.account_id()
            ),
            "omitted proof must remain pending"
        );
        a_task.abort();
        b_task.abort();
        assert!(a_task.await.unwrap_err().is_cancelled());
        assert!(b_task.await.unwrap_err().is_cancelled());
    }

    #[tokio::test]
    async fn invisible_node_does_not_answer_an_unknown_routed_query() {
        let bob = Arc::new(DeviceIdentity::generate());
        let asker = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let responder = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let query_state = Arc::new(RoutedDiscovery::new({
            let bob = Arc::clone(&bob);
            Arc::new(move |nonce, announce| query::encode_response(nonce, announce, &bob))
        }));
        let task = tokio::spawn(run_listen_with_routed(
            Arc::clone(&responder),
            Arc::new(Mutex::new(Roster::default())),
            bob.user_id(),
            shared_announce(&Announce::new(&bob, "Bob", 41002)),
            47474,
            Arc::new(DiscoveryVisibility::new(false)),
            Some(query_state),
        ));
        asker
            .send_to(
                &query::encode_query([7; 16]),
                responder.local_addr().unwrap(),
            )
            .await
            .unwrap();
        let mut buf = [0u8; 2048];
        assert!(
            tokio::time::timeout(Duration::from_millis(150), asker.recv_from(&mut buf))
                .await
                .is_err()
        );
        task.abort();
    }

    #[test]
    fn signed_udp_without_established_scope_is_online_without_a_lan_claim() {
        let device = DeviceIdentity::generate();
        let proof = Announce::new(&device, "Peer", 1234);
        let roster = Mutex::new(Roster::default());
        let address = "192.168.1.20:47474".parse().unwrap();
        assert_eq!(
            handle_datagram_with_scope(&roster, &encode(&proof), address, "self", false),
            UpdateOutcome::New
        );
        let guard = roster.lock().unwrap();
        let peer = guard.get(&device.user_id()).unwrap();
        assert!(!peer.has_lan_route());
        assert!(peer.has_direct_route());
        assert_eq!(
            peer.presence_evidence(Instant::now())[0].0,
            crate::discovery::roster::RouteSource::Discovery
        );
    }

    #[test]
    fn handle_datagram_records_a_valid_announce() {
        let alice = DeviceIdentity::generate();
        let roster = Mutex::new(Roster::default());
        let bytes = encode(&Announce::new(&alice, "Alice", 4000));
        assert_eq!(
            handle_datagram(&roster, &bytes, source(), "self"),
            UpdateOutcome::New
        );
        assert!(
            roster
                .lock()
                .unwrap()
                .get(&alice.public().user_id())
                .is_some()
        );
    }

    #[test]
    fn handle_datagram_self_filters_own_announce() {
        // A datagram carrying our OWN user_id is dropped (not recorded), even
        // though it is a valid announce.
        let me = DeviceIdentity::generate();
        let roster = Mutex::new(Roster::default());
        let bytes = encode(&Announce::new(&me, "Me", 4000));
        assert_eq!(
            handle_datagram(&roster, &bytes, source(), &me.public().user_id()),
            UpdateOutcome::Rejected
        );
        assert!(roster.lock().unwrap().get(&me.public().user_id()).is_none());
    }

    #[test]
    fn handle_datagram_reports_refreshed_on_repeat_sight() {
        // First sight → New; the same peer re-announcing → Refreshed (this is what
        // gates the listener's reply: a reply fires only on New, not on Refreshed).
        let alice = DeviceIdentity::generate();
        let roster = Mutex::new(Roster::default());
        let bytes = encode(&Announce::new(&alice, "Alice", 4000));
        assert_eq!(
            handle_datagram(&roster, &bytes, source(), "self"),
            UpdateOutcome::New
        );
        assert_eq!(
            handle_datagram(&roster, &bytes, source(), "self"),
            UpdateOutcome::Refreshed
        );
    }

    #[test]
    fn scan_targets_covers_full_subnet_excluding_own() {
        // A /24 sweep targets x.y.z.1..=254 minus our own address: 253 targets,
        // .1 and .254 included (range endpoints), .0 and .255 excluded, and the
        // own address never appears.
        let own = Ipv4Addr::new(192, 168, 1, 50);
        let targets = scan_targets(own);
        assert_eq!(targets.len(), 253); // 254 hosts minus our own
        assert!(!targets.contains(&own), "must not scan our own address");
        assert!(targets.contains(&Ipv4Addr::new(192, 168, 1, 1)));
        assert!(targets.contains(&Ipv4Addr::new(192, 168, 1, 254)));
        assert!(!targets.contains(&Ipv4Addr::new(192, 168, 1, 0)));
        assert!(!targets.contains(&Ipv4Addr::new(192, 168, 1, 255)));
    }

    #[test]
    fn scan_targets_excludes_own_at_range_edge() {
        // Own address at a range endpoint (.1) is still excluded; the rest of the
        // /24 (252 + .254 = ...) is intact at 253 targets.
        let own = Ipv4Addr::new(10, 0, 0, 1);
        let targets = scan_targets(own);
        assert_eq!(targets.len(), 253);
        assert!(!targets.contains(&own));
        assert!(targets.contains(&Ipv4Addr::new(10, 0, 0, 2)));
        assert!(targets.contains(&Ipv4Addr::new(10, 0, 0, 254)));
    }

    #[test]
    fn lan_scan_never_sweeps_tailscale_address_space() {
        let tailnet: Ipv4Addr = "100.101.1.20".parse().unwrap();
        assert!(scan_targets_for_interfaces(&[tailnet]).is_empty());
    }

    #[test]
    fn handle_datagram_rejects_garbage() {
        let roster = Mutex::new(Roster::default());
        assert_eq!(
            handle_datagram(&roster, b"not a datagram", source(), "self"),
            UpdateOutcome::Rejected
        );
    }

    #[tokio::test]
    async fn passive_relay_requires_signed_pinned_role_and_never_replies() {
        let relay = DeviceIdentity::generate();
        let other = DeviceIdentity::generate();
        let id = relay.public().user_id();
        let roster = Arc::new(Mutex::new(Roster::default()));
        let listener = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let task = tokio::spawn(observe_lan_relay(
            listener,
            roster.clone(),
            other.public().user_id(),
            Arc::new(DiscoveryVisibility::new(false)),
            id.clone(),
        ));
        let sender = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let valid = Announce::new_post_office(&relay, "relay", 4000);
        let mut forged = valid.clone();
        forged.tcp_port = 4001;
        let wrong = DeviceIdentity::generate();
        for packet in [
            valid,
            forged,
            Announce::new(&relay, "user", 4002),
            Announce::new_post_office(&wrong, "other", 4003),
        ] {
            sender.send_to(&encode(&packet), addr).await.unwrap();
        }
        assert!(
            tokio::time::timeout(Duration::from_millis(150), sender.recv(&mut [0; 2048]))
                .await
                .is_err()
        );
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
        let roster = roster.lock().unwrap();
        assert_eq!(roster.get(&id).unwrap().addr.port(), 4000);
        assert!(roster.get(&wrong.public().user_id()).is_none());
    }

    #[tokio::test]
    async fn listen_loop_records_a_received_announce() {
        let alice = DeviceIdentity::generate();
        let listener = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let listen_addr = listener.local_addr().unwrap();
        let roster = Arc::new(Mutex::new(Roster::default()));
        let self_id = DeviceIdentity::generate();
        let self_announce = shared_announce(&Announce::new(&self_id, "Self", 1));
        tokio::spawn(run_listen(
            listener.clone(),
            roster.clone(),
            self_id.public().user_id(),
            self_announce,
            47474,
        ));

        let sender = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let announce = Announce::new(&alice, "Alice", 4000);
        sender
            .send_to(&encode(&announce), listen_addr)
            .await
            .unwrap();

        let mut recorded = false;
        for _ in 0..100 {
            if roster
                .lock()
                .unwrap()
                .get(&alice.public().user_id())
                .is_some()
            {
                recorded = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(recorded, "listener did not record the announce");
        let r = roster.lock().unwrap();
        assert_eq!(r.get(&alice.public().user_id()).unwrap().addr.port(), 4000);
    }

    #[tokio::test]
    async fn broadcast_loop_sends_decodable_announces() {
        let alice = DeviceIdentity::generate();
        let receiver = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let recv_addr = receiver.local_addr().unwrap();
        let sender = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let announce = Announce::new(&alice, "Alice", 4000);

        tokio::spawn(run_broadcast(
            sender,
            shared_announce(&announce),
            recv_addr,
            Duration::from_millis(10),
            None,
        ));

        let mut buf = vec![0u8; 2048];
        let (n, _src) = tokio::time::timeout(Duration::from_secs(2), receiver.recv_from(&mut buf))
            .await
            .expect("received an announce within 2s")
            .unwrap();
        let decoded = decode(&buf[..n]).expect("decodes");
        assert_eq!(decoded, announce);
        assert!(decoded.verify());
    }

    #[tokio::test]
    async fn broadcast_picks_up_a_swapped_announce_live() {
        // The broadcast loop reads the shared announce on each send, so swapping in a
        // freshly-built announce (the runtime-rename path) changes what peers receive
        // without restarting discovery.
        let alice = DeviceIdentity::generate();
        let receiver = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let recv_addr = receiver.local_addr().unwrap();
        let sender = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let shared = shared_announce(&Announce::new(&alice, "Alice", 4000));

        tokio::spawn(run_broadcast(
            sender,
            Arc::clone(&shared),
            recv_addr,
            Duration::from_millis(10),
            None,
        ));

        // Swap in a new name; subsequent sends must carry it (and still verify).
        swap_announce(&shared, &Announce::new(&alice, "Alice Renamed", 4000));

        let mut buf = vec![0u8; 2048];
        let mut saw_renamed = false;
        for _ in 0..50 {
            let (n, _src) =
                tokio::time::timeout(Duration::from_secs(2), receiver.recv_from(&mut buf))
                    .await
                    .expect("an announce within 2s")
                    .unwrap();
            let decoded = decode(&buf[..n]).expect("decodes");
            assert!(decoded.verify());
            if decoded.name == "Alice Renamed" {
                saw_renamed = true;
                break;
            }
        }
        assert!(saw_renamed, "swapped announce never reached the receiver");
    }

    #[tokio::test]
    async fn broadcast_burst_fires_several_announces_before_the_steady_loop() {
        // The startup burst sends multiple announces within the first ~2s, all
        // decodable and BEFORE the long steady interval would have ticked. Use a
        // very long steady interval so any announce we receive must be a burst one.
        let alice = DeviceIdentity::generate();
        let receiver = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let recv_addr = receiver.local_addr().unwrap();
        let sender = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let announce = Announce::new(&alice, "Alice", 4000);

        tokio::spawn(run_broadcast(
            sender,
            shared_announce(&announce),
            recv_addr,
            Duration::from_secs(3600), // steady loop won't tick during the test
            None,
        ));

        // Expect at least the first two burst announces (100ms, 500ms) inside 2s.
        let mut buf = vec![0u8; 2048];
        for _ in 0..2 {
            let (n, _src) =
                tokio::time::timeout(Duration::from_secs(2), receiver.recv_from(&mut buf))
                    .await
                    .expect("a burst announce within 2s")
                    .unwrap();
            assert_eq!(decode(&buf[..n]).expect("decodes"), announce);
        }
    }

    #[tokio::test]
    async fn broadcast_finishes_startup_burst_within_its_documented_offsets() {
        let id = DeviceIdentity::generate();
        let receiver = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let sender = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let target = receiver.local_addr().unwrap();
        let started = tokio::time::Instant::now();
        let task = tokio::spawn(run_broadcast(
            sender,
            shared_announce(&Announce::new(&id, "Alice", 4000)),
            target,
            Duration::from_secs(3600),
            None,
        ));
        let mut buf = [0; 2048];
        for _ in 0..BROADCAST_STARTUP_BURST_MS.len() {
            tokio::time::timeout_at(
                started + Duration::from_millis(2350),
                receiver.recv_from(&mut buf),
            )
            .await
            .expect("all startup announces arrive close to 100, 500, and 2000ms")
            .unwrap();
        }
        task.abort();
    }

    #[tokio::test]
    async fn manual_broadcast_trigger_works_during_startup_burst() {
        let id = DeviceIdentity::generate();
        let receiver = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let sender = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let target = receiver.local_addr().unwrap();
        let trigger = Arc::new(Notify::new());
        let task = tokio::spawn(run_broadcast(
            sender,
            shared_announce(&Announce::new(&id, "Alice", 4000)),
            target,
            Duration::from_secs(3600),
            Some(Arc::clone(&trigger)),
        ));
        let mut buf = [0; 2048];
        receiver.recv_from(&mut buf).await.unwrap(); // first scheduled send at 100ms
        trigger.notify_waiters();
        tokio::time::timeout(Duration::from_millis(250), receiver.recv_from(&mut buf))
            .await
            .expect("manual trigger should not wait for the next startup send")
            .unwrap();
        task.abort();
    }

    #[test]
    fn scan_targets_for_interfaces_deduplicates_subnets_and_excludes_local_addresses() {
        let own = [
            Ipv4Addr::new(192, 168, 1, 10),
            Ipv4Addr::new(192, 168, 1, 11),
            Ipv4Addr::new(10, 0, 0, 5),
        ];
        let targets = scan_targets_for_interfaces(&own);
        assert_eq!(targets.len(), 505);
        assert!(!targets.contains(&own[0]));
        assert!(!targets.contains(&own[1]));
        assert!(!targets.contains(&own[2]));
        assert_eq!(
            targets
                .iter()
                .filter(|ip| **ip == Ipv4Addr::new(192, 168, 1, 9))
                .count(),
            1
        );
    }

    #[tokio::test]
    async fn broadcast_trigger_fires_an_immediate_announce() {
        // With a long steady interval (and after the burst), a notify on the trigger
        // produces an extra announce promptly — the manual "announce now" path.
        let alice = DeviceIdentity::generate();
        let receiver = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let recv_addr = receiver.local_addr().unwrap();
        let sender = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let announce = Announce::new(&alice, "Alice", 4000);
        let trigger = Arc::new(Notify::new());

        tokio::spawn(run_broadcast(
            sender,
            shared_announce(&announce),
            recv_addr,
            Duration::from_secs(3600),
            Some(Arc::clone(&trigger)),
        ));

        // Drain the startup burst (3 announces) so the next one is trigger-driven.
        let mut buf = vec![0u8; 2048];
        for _ in 0..BROADCAST_STARTUP_BURST_MS.len() {
            let _ = tokio::time::timeout(Duration::from_secs(3), receiver.recv_from(&mut buf))
                .await
                .expect("burst announce")
                .unwrap();
        }
        // No further announce without a trigger (steady interval is an hour).
        assert!(
            tokio::time::timeout(Duration::from_millis(300), receiver.recv_from(&mut buf))
                .await
                .is_err(),
            "no announce should arrive between the burst and a trigger"
        );
        // Fire the trigger → an immediate announce arrives.
        trigger.notify_waiters();
        let (n, _src) = tokio::time::timeout(Duration::from_secs(2), receiver.recv_from(&mut buf))
            .await
            .expect("triggered announce within 2s")
            .unwrap();
        assert_eq!(decode(&buf[..n]).expect("decodes"), announce);
    }

    #[tokio::test]
    async fn listen_replies_on_first_sight_but_not_on_refresh() {
        // The peer binds a known port and sends from it, so the listener's reply
        // (aimed at source-ip:discovery_port) lands back on the peer's socket.
        let peer_sock = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let peer_port = peer_sock.local_addr().unwrap().port();
        let peer = DeviceIdentity::generate();
        let peer_announce = Announce::new(&peer, "Peer", 4000);

        let listener = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let listen_addr = listener.local_addr().unwrap();
        // Restrict receives to our listener; ephemeral ports can overlap other
        // tests' discovery targets when nextest runs them in separate processes.
        peer_sock.connect(listen_addr).await.unwrap();
        let roster = Arc::new(Mutex::new(Roster::default()));
        let self_id = DeviceIdentity::generate();
        let self_announce = shared_announce(&Announce::new(&self_id, "Self", 1));
        tokio::spawn(run_listen(
            listener,
            roster,
            self_id.public().user_id(),
            self_announce,
            peer_port, // reply to the peer's bound port (its "discovery port")
        ));

        // First sight → expect a unicast reply (our self-announce) back.
        peer_sock.send(&encode(&peer_announce)).await.unwrap();
        let mut buf = vec![0u8; 2048];
        let (n, _src) = tokio::time::timeout(Duration::from_secs(2), peer_sock.recv_from(&mut buf))
            .await
            .expect("reply on first sight")
            .unwrap();
        let reply = decode(&buf[..n]).expect("reply decodes");
        assert_eq!(reply.user_id, self_id.public().user_id());

        // Other process-isolated discovery tests can announce to the protocol port,
        // which the OS may also allocate to this ephemeral socket. Exercise that
        // interference explicitly: only this fixture's listener may supply replies.
        let unrelated = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let other_id = DeviceIdentity::generate();
        unrelated
            .send_to(
                &encode(&Announce::new(&other_id, "Other test", 4001)),
                peer_sock.local_addr().unwrap(),
            )
            .await
            .unwrap();

        // Re-announce (refresh) → NO reply (avoids the 2s reply storm).
        peer_sock.send(&encode(&peer_announce)).await.unwrap();
        let second =
            tokio::time::timeout(Duration::from_millis(300), peer_sock.recv_from(&mut buf)).await;
        assert!(
            second.is_err(),
            "refresh must not trigger a reply: {second:?}"
        );
    }

    #[tokio::test]
    async fn scan_does_not_send_to_own_address() {
        // scan_once must skip our own interface address. Bind a socket on a local
        // interface address and confirm a sweep over its /24 never targets it.
        let own_addrs = ipv4_interface_addrs();
        let Some(own) = own_addrs.into_iter().next() else {
            return; // no non-loopback iface in this env — nothing to assert
        };
        // Listen on our own address at a chosen port; a scan over the /24 must not
        // deliver anything to it (the own-address skip).
        let port = {
            let probe = UdpSocket::bind(SocketAddr::new(IpAddr::V4(own), 0))
                .await
                .unwrap();
            probe.local_addr().unwrap().port()
        };
        let listener = UdpSocket::bind(SocketAddr::new(IpAddr::V4(own), port))
            .await
            .unwrap();
        let scanner = Arc::new(UdpSocket::bind("0.0.0.0:0").await.unwrap());
        let id = DeviceIdentity::generate();
        let bytes = encode(&Announce::new(&id, "Scanner", 4000));
        scan_once(&scanner, &bytes, port).await;

        let mut buf = vec![0u8; 2048];
        let got =
            tokio::time::timeout(Duration::from_millis(300), listener.recv_from(&mut buf)).await;
        assert!(got.is_err(), "scan delivered a datagram to our own address");
    }
}
