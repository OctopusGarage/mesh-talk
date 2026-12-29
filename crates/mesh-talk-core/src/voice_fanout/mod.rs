//! One ephemeral relay per audio-track generation. The control plane owns
//! meeting authorization, lease replacement and retirement on membership loss.
//! Every destination proves receipt of a challenge at its observed UDP tuple.
mod sequence;
pub use sequence::SequenceWindow;
mod wire;
use rand_core::{OsRng, RngCore};
use std::{
    collections::HashMap,
    io,
    net::SocketAddr,
    sync::{Arc, Mutex, Weak},
    time::Duration,
};
use tokio::{
    net::UdpSocket,
    sync::{Semaphore, oneshot, watch},
    task::JoinHandle,
    time::Instant,
};
pub use wire::{
    Capability, MAX_MEDIA_BYTES, bind_ready, bind_request, bind_response, publish_packet,
    receive_packet,
};

const MAX_HOPS: u8 = 4;
const MAX_SUBSCRIBERS: usize = 64;
const MAX_LEASE: Duration = Duration::from_secs(3600);
static TRACKS: Semaphore = Semaphore::const_new(64);

struct Subscriber {
    report_activity: bool,
    slow_bind: bool,
    key: Capability,
    endpoint: Option<SocketAddr>,
    challenge: Option<(SocketAddr, [u8; 16], Instant)>,
}
struct Upstream {
    socket: Arc<UdpSocket>,
    addr: SocketAddr,
    key: Capability,
    ready: watch::Sender<bool>,
}
struct Track {
    meter: Option<(
        Arc<std::sync::atomic::AtomicU64>,
        Arc<crate::node::network_cost::daily::Budget>,
    )>,
    closed: bool,
    publisher: Capability,
    publisher_enabled: bool,
    upstream: Option<Upstream>,
    install_uplink: Option<oneshot::Sender<Arc<UdpSocket>>>,
    subscribers: HashMap<[u8; 16], Subscriber>,
    sequences: SequenceWindow,
    window: Instant,
    last_forward: Option<Instant>,
    last_pressure: Option<Instant>,
    media_count: u16,
    output: Vec<u8>,
    binding_count: u16,
}

pub struct FanoutRelay {
    track: Arc<Mutex<Track>>,
    socket: Weak<UdpSocket>,
    address: SocketAddr,
    deadline: Instant,
    worker: Option<JoinHandle<()>>,
}

fn unavailable() -> io::Error {
    io::Error::new(io::ErrorKind::NotConnected, "track relay unavailable")
}

impl FanoutRelay {
    pub async fn bind(bind: SocketAddr, lease: Duration) -> io::Result<Self> {
        if lease.is_zero() || lease > MAX_LEASE {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid track lease",
            ));
        }
        let permit = TRACKS.try_acquire().map_err(|_| unavailable())?;
        let socket = if bind.ip() == std::net::Ipv6Addr::UNSPECIFIED {
            // A multi-interface member may issue both IPv4 and IPv6 tickets.
            // Set this explicitly: the platform default differs on Windows.
            use socket2::{Domain, Protocol, Socket, Type};
            let socket = Socket::new(Domain::IPV6, Type::DGRAM, Some(Protocol::UDP))?;
            socket.set_only_v6(false)?;
            socket.set_nonblocking(true)?;
            socket.bind(&bind.into())?;
            UdpSocket::from_std(socket.into())?
        } else {
            UdpSocket::bind(bind).await?
        };
        let socket = Arc::new(socket);
        let address = socket.local_addr()?;
        let weak = Arc::downgrade(&socket);
        let deadline = Instant::now() + lease;
        let (install_uplink, mut uplink_rx) = oneshot::channel::<Arc<UdpSocket>>();
        let track = Arc::new(Mutex::new(Track {
            meter: None,
            closed: false,
            publisher: Capability::random(),
            publisher_enabled: true,
            upstream: None,
            install_uplink: Some(install_uplink),
            subscribers: HashMap::new(),
            sequences: SequenceWindow::default(),
            window: Instant::now(),
            media_count: 0,
            last_forward: None,
            last_pressure: None,
            output: Vec::with_capacity(wire::MAX_PACKET),
            binding_count: 0,
        }));
        let active = track.clone();
        let worker = tokio::spawn(async move {
            let _permit = permit;
            let mut packet = [0; wire::MAX_PACKET + 1];
            let mut upstream_packet = [0; wire::MAX_PACKET + 1];
            let mut uplink: Option<Arc<UdpSocket>> = None;
            let expiry = tokio::time::sleep_until(deadline);
            tokio::pin!(expiry);
            loop {
                let (result, from_upstream) = tokio::select! {
                    _ = &mut expiry => break,
                    installed = &mut uplink_rx, if uplink.is_none() => {
                        let Ok(socket) = installed else { break };
                        uplink = Some(socket);
                        continue;
                    }
                    r = socket.recv_from(&mut packet) => (r, false),
                    r = async { uplink.as_ref().expect("installed uplink").recv_from(&mut upstream_packet).await }, if uplink.is_some() => (r, true),
                };
                let (n, source) = match result {
                    Ok(received) => received,
                    // A peer's ICMP response or oversized datagram on Windows
                    // affects that single datagram, not the track's socket.
                    Err(error)
                        if matches!(
                            error.kind(),
                            io::ErrorKind::ConnectionRefused
                                | io::ErrorKind::ConnectionReset
                                | io::ErrorKind::Interrupted
                        ) || (cfg!(windows) && error.raw_os_error() == Some(10040)) =>
                    {
                        if Instant::now() >= deadline {
                            break;
                        }
                        continue;
                    }
                    _ => break,
                };
                if Instant::now() >= deadline {
                    break;
                }
                active.lock().expect("track lock").handle(
                    &socket,
                    source,
                    if from_upstream {
                        &upstream_packet[..n]
                    } else {
                        &packet[..n]
                    },
                    from_upstream,
                );
            }
            // Expired owners may still be referenced by the control plane.
            // Release downstream grants and wake pending attaches immediately.
            let mut track = active.lock().expect("track lock");
            track.closed = true;
            track.subscribers.clear();
            track.upstream.take();
        });
        Ok(Self {
            track,
            socket: weak,
            address,
            deadline,
            worker: Some(worker),
        })
    }

    pub fn local_addr(&self) -> SocketAddr {
        self.address
    }
    pub fn publisher(&self) -> Capability {
        self.track.lock().expect("track lock").publisher.clone()
    }
    pub fn subscribe(&self) -> io::Result<Capability> {
        let mut track = self.track.lock().expect("track lock");
        if track.closed
            || Instant::now() >= self.deadline
            || self.socket.strong_count() == 0
            || track.subscribers.len() >= MAX_SUBSCRIBERS
        {
            return Err(unavailable());
        }
        let key = Capability::random();
        track.subscribers.insert(
            key.selector(),
            Subscriber {
                report_activity: false,
                slow_bind: false,
                key: key.clone(),
                endpoint: None,
                challenge: None,
            },
        );
        Ok(key)
    }
    pub(crate) fn meter_forwarding(
        &self,
        meter: Arc<std::sync::atomic::AtomicU64>,
        budget: Arc<crate::node::network_cost::daily::Budget>,
    ) {
        self.track.lock().expect("track lock").meter = Some((meter, budget));
    }
    pub(crate) fn observe_forwarding_to(&self, key: &Capability) {
        if let Some(sub) = self
            .track
            .lock()
            .expect("track lock")
            .subscribers
            .get_mut(&key.selector())
        {
            sub.report_activity = true;
        }
    }
    pub(crate) fn forwarding_health(&self) -> (bool, bool) {
        let track = self.track.lock().expect("track lock");
        let recent = |at: Instant| at.elapsed() < Duration::from_secs(3);
        (
            !track.closed && track.last_forward.is_some_and(recent),
            !track.closed && track.last_pressure.is_some_and(recent),
        )
    }
    pub fn revoke(&self, key: &Capability) {
        let mut track = self.track.lock().expect("track lock");
        if track.publisher == *key {
            track.publisher_enabled = false;
        }
        track.subscribers.remove(&key.selector());
    }

    /// Connect this site's audience to one upstream subscription. Duplicate
    /// attaches to the same upstream share its binding. A different upstream
    /// needs a fresh track generation and fresh grants.
    pub async fn attach_upstream(
        &self,
        addr: SocketAddr,
        subscriber: Capability,
    ) -> io::Result<()> {
        // The downstream listener may be bound to a LAN interface while the
        // upstream is reachable only through a VPN or another interface.
        let any = if addr.is_ipv4() {
            "0.0.0.0:0"
        } else {
            "[::]:0"
        };
        let candidate = Arc::new(UdpSocket::bind(any).await?);
        candidate.connect(addr).await?;
        verify_endpoint(&candidate, &subscriber).await?;
        let (socket, mut ready) = {
            let mut track = self.track.lock().expect("track lock");
            if track.closed || addr == self.address || Instant::now() >= self.deadline {
                return Err(unavailable());
            }
            if let Some(sender) = track.install_uplink.take() {
                sender.send(candidate.clone()).map_err(|_| unavailable())?;
            }
            let upstream = track.upstream.get_or_insert_with(|| Upstream {
                socket: candidate,
                addr,
                key: subscriber.clone(),
                ready: watch::channel(false).0,
            });
            if upstream.addr != addr || upstream.key != subscriber {
                return Err(unavailable());
            }
            (upstream.socket.clone(), upstream.ready.subscribe())
        };
        let deadline = self.deadline.min(Instant::now() + Duration::from_secs(3));
        let request = bind_request(&subscriber);
        while !*ready.borrow_and_update() {
            tokio::time::timeout_at(deadline, socket.send(&request))
                .await
                .map_err(|_| unavailable())??;
            let retry = deadline.min(Instant::now() + Duration::from_millis(250));
            if let Ok(changed) = tokio::time::timeout_at(retry, ready.changed()).await {
                changed.map_err(|_| unavailable())?;
            }
            if Instant::now() >= deadline {
                return Err(unavailable());
            }
        }
        Ok(())
    }

    pub async fn shutdown(mut self) {
        if let Some(task) = self.worker.take() {
            task.abort();
            let _ = task.await;
        }
    }
}
impl Drop for FanoutRelay {
    fn drop(&mut self) {
        self.track.lock().expect("track lock").closed = true;
        if let Some(task) = &self.worker {
            task.abort();
        }
    }
}

impl Track {
    fn handle(
        &mut self,
        socket: &UdpSocket,
        source: SocketAddr,
        packet: &[u8],
        from_upstream: bool,
    ) {
        if self.closed {
            return;
        }
        let Some((kind, selector)) = wire::header(packet) else {
            return;
        };
        let now = Instant::now();
        if now.duration_since(self.window) >= Duration::from_secs(1) {
            self.window = now;
            self.media_count = 0;
            self.binding_count = 0;
        }
        if !from_upstream && kind == wire::PROBE {
            if self.binding_count >= 256 {
                return;
            }
            let key = self
                .subscribers
                .get(&selector)
                .map(|sub| &sub.key)
                .or_else(|| {
                    (self.upstream.is_none() && self.publisher_enabled).then_some(&self.publisher)
                });
            if let Some(key) = key
                && let Some(nonce) = wire::verified(key, wire::PROBE, packet)
                && nonce.len() == 16
            {
                self.binding_count += 1;
                let proof = wire::envelope(key, wire::PROOF, nonce);
                let _ = socket.try_send_to(&proof, source);
            }
            return;
        }
        if !from_upstream && matches!(kind, wire::BIND | wire::RESPONSE) {
            if self.binding_count >= 256 {
                return;
            }
            if let Some(sub) = self.subscribers.get_mut(&selector)
                && sub.bind(socket, source, packet, kind, now)
            {
                self.binding_count += 1;
                if sub.report_activity && std::mem::take(&mut sub.slow_bind) {
                    self.last_pressure = Some(now);
                }
            }
            return;
        }
        let data = if let Some(up) = &self.upstream {
            if !from_upstream || source != up.addr {
                return;
            }
            match kind {
                wire::CHALLENGE => {
                    if let Some(response) = bind_response(&up.key, packet) {
                        let _ = up.socket.try_send(&response);
                    }
                    return;
                }
                wire::READY if bind_ready(&up.key, packet) => {
                    up.ready.send_replace(true);
                    return;
                }
                wire::MEDIA => wire::verified(&up.key, wire::MEDIA, packet),
                _ => None,
            }
        } else if self.publisher_enabled {
            wire::verified(&self.publisher, wire::PUBLISH, packet)
        } else {
            None
        };
        let Some((hops, seq, sealed)) = data.and_then(wire::fields) else {
            return;
        };
        if (hops == 0) != self.upstream.is_none()
            || hops >= MAX_HOPS
            || self.media_count >= 128
            || !self.sequences.accept(seq)
        {
            return;
        }
        self.media_count += 1;
        // One reusable buffer per track. The opaque payload is copied once
        // irrespective of the number of subscribers.
        wire::prepare_media(&mut self.output, wire::MEDIA, hops + 1, seq, sealed);
        for (selector, sub) in &self.subscribers {
            if let Some(addr) = sub.endpoint {
                wire::sign(&mut self.output, &sub.key, selector);
                let permit = if let Some((_, budget)) = &self.meter
                    && sub.report_activity
                {
                    let Some(permit) = budget.datagram(self.output.len()) else {
                        continue;
                    };
                    Some(permit)
                } else {
                    None
                };
                let sent = socket.try_send_to(&self.output, addr);
                if sub.report_activity {
                    if let Ok(n) = sent {
                        if let (Some((meter, _)), Some(permit)) = (&self.meter, permit) {
                            permit.sent();
                            meter.fetch_add(n as u64, std::sync::atomic::Ordering::Relaxed);
                        }
                        self.last_forward = Some(now);
                    } else {
                        self.last_pressure = Some(now);
                    }
                }
            }
        }
    }
}

impl Subscriber {
    fn bind(
        &mut self,
        socket: &UdpSocket,
        source: SocketAddr,
        packet: &[u8],
        kind: u8,
        now: Instant,
    ) -> bool {
        let Some(data) = wire::verified(&self.key, kind, packet) else {
            return false;
        };
        if data.len() != 16 {
            return false;
        }
        if kind == wire::BIND {
            let mut nonce = [0; 16];
            OsRng.fill_bytes(&mut nonce);
            self.challenge = Some((source, nonce, now + Duration::from_secs(3)));
            let _ = socket.try_send_to(&wire::envelope(&self.key, wire::CHALLENGE, &nonce), source);
        } else if self
            .challenge
            .is_some_and(|(addr, nonce, until)| addr == source && now < until && data == nonce)
        {
            // Measure only an authenticated response to this exact challenge.
            self.slow_bind = self.challenge.is_some_and(|(_, _, until)| {
                until.duration_since(now) < Duration::from_millis(2700)
            });
            self.challenge = None;
            self.endpoint = Some(source);
            let _ = socket.try_send_to(&wire::envelope(&self.key, wire::READY, &[]), source);
        }
        true
    }
}

/// Bind an already connected UDP socket, retrying lost handshake packets.
/// Call before giving the socket to the media receiver.
pub async fn bind_subscriber(socket: &UdpSocket, key: &Capability) -> io::Result<()> {
    let deadline = Instant::now() + Duration::from_secs(3);
    let request = bind_request(key);
    let mut buffer = [0; wire::MAX_PACKET + 1];
    tokio::time::timeout_at(deadline, async {
        loop {
            socket.send(&request).await?;
            let retry = Instant::now() + Duration::from_millis(250);
            while let Ok(received) = tokio::time::timeout_at(retry, socket.recv(&mut buffer)).await
            {
                let packet = &buffer[..received?];
                if bind_ready(key, packet) {
                    return Ok(());
                }
                if let Some(response) = bind_response(key, packet) {
                    socket.send(&response).await?;
                }
                if Instant::now() >= retry {
                    break;
                }
            }
        }
    })
    .await
    .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "track subscription timed out"))?
}

/// Prove that the connected UDP peer holds this grant before any media is
/// transmitted. The client nonce prevents a recorded answer from verifying
/// another address. At most two fixed-size probes are sent.
pub async fn verify_endpoint(socket: &UdpSocket, key: &Capability) -> io::Result<()> {
    let mut nonce = [0u8; 16];
    OsRng.fill_bytes(&mut nonce);
    let probe = wire::envelope(key, wire::PROBE, &nonce);
    let mut buffer = [0; wire::MAX_PACKET + 1];
    for _ in 0..2 {
        let deadline = Instant::now() + Duration::from_millis(500);
        let result: Result<io::Result<()>, _> = tokio::time::timeout_at(deadline, async {
            socket.send(&probe).await?;
            loop {
                let n = socket.recv(&mut buffer).await?;
                if wire::verified(key, wire::PROOF, &buffer[..n]) == Some(nonce.as_slice()) {
                    return Ok(());
                }
                if Instant::now() >= deadline {
                    return Err(io::ErrorKind::TimedOut.into());
                }
            }
        })
        .await;
        match result {
            Ok(Ok(())) => return Ok(()),
            Ok(Err(error)) if error.kind() != io::ErrorKind::TimedOut => return Err(error),
            _ => {}
        }
    }
    Err(io::Error::new(
        io::ErrorKind::TimedOut,
        "track endpoint proof timed out",
    ))
}

#[cfg(test)]
mod tests;
