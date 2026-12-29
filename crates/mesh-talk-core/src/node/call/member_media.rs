//! One meeting participant may carry opaque WebRTC datagrams between two others.
//! Both endpoints independently grant this pair and authenticate their mapped port
//! with an ICE connectivity check before any packet is forwarded.
use super::*;
use crate::discovery::roster::RouteSource;
use ring::hmac;
use std::net::{IpAddr, SocketAddr, UdpSocket as StdSocket};
use std::sync::{Arc, Weak, atomic::Ordering};
use tokio::net::UdpSocket;
use tokio::sync::watch;
use tokio::time::{Duration, Instant};

const IDLE: Duration = Duration::from_secs(30);
const MAX_PATHS: usize = 6;
const MAX_DATAGRAM: usize = 2048;

#[derive(Deserialize, Clone, PartialEq, Eq)]
pub struct MeetingIceCredential {
    username: String,
    password: String,
}

#[derive(Deserialize)]
pub struct MeetingMediaGrant {
    pub meeting: String,
    connection: String,
    origin: String,
    target: String,
    ice: MeetingIceCredential,
}

pub(super) type PathKey = (ConversationId, String, String);

pub(super) struct MediaPath {
    devices: [String; 2],
    addresses: [SocketAddr; 2],
    credentials: watch::Sender<[Option<MeetingIceCredential>; 2]>,
}

pub(super) fn bind_for(peer: SocketAddr) -> std::io::Result<UdpSocket> {
    let route = StdSocket::bind(if peer.is_ipv4() {
        "0.0.0.0:0"
    } else {
        "[::]:0"
    })?;
    route.connect(peer)?;
    let socket = StdSocket::bind(SocketAddr::new(route.local_addr()?.ip(), 0))?;
    socket.set_nonblocking(true)?;
    UdpSocket::from_std(socket)
}

impl Node {
    pub fn retire_meeting_media(&self, group: ConversationId, meeting: &str, device: Option<&str>) {
        self.relay_calls
            .lock()
            .expect("relay calls lock")
            .media
            .retain(|(g, m, _), path| {
                *g != group
                    || m != meeting
                    || device.is_some_and(|d| !path.devices.iter().any(|p| p == d))
            });
    }

    pub fn meeting_media_grant(
        self: &Arc<Self>,
        group: ConversationId,
        grant: MeetingMediaGrant,
        lock: watch::Receiver<()>,
    ) -> Result<SocketAddr, NodeError> {
        let unavailable = || NodeError::CallRouteUnavailable;
        if self.physical_lan_only()
            || !self.relay_calls_enabled.load(Ordering::Acquire)
            || grant.origin == grant.target
            || [&grant.origin, &grant.target]
                .iter()
                .any(|d| d.len() != 32 || **d == self.user_id())
            || [&grant.connection, &grant.meeting]
                .iter()
                .any(|id| id.is_empty() || id.len() > 128)
            || !(4..=256).contains(&grant.ice.username.len())
            || !(22..=256).contains(&grant.ice.password.len())
            || [&grant.ice.username, &grant.ice.password].iter().any(|s| {
                !s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'+' || b == b'/')
            })
        {
            return Err(unavailable());
        }
        let mut devices = [grant.origin.clone(), grant.target];
        devices.sort();
        let side = usize::from(devices[1] == grant.origin);
        let network = self.subscribe_network_changes();
        let documents = self.subscribe_account_documents();
        let generation = self.privacy.generation.load(Ordering::Acquire);
        let channels = self.subscribe_channel_changes();
        let direct = |device: &str| -> Result<SocketAddr, NodeError> {
            self.accepted_voice_device(group, device)?
                .ok_or_else(unavailable)?;
            let peer = self.routing_peer(device).ok_or_else(unavailable)?;
            peer.routes
                .iter()
                .filter(|r| {
                    matches!(
                        r.source,
                        RouteSource::Lan
                            | RouteSource::Discovery
                            | RouteSource::RoutedQuery
                            | RouteSource::Authenticated
                    )
                })
                .max_by_key(|r| (r.addr == peer.addr, r.last_seen))
                .map(|r| r.addr)
                .ok_or_else(unavailable)
        };
        let peers = [direct(&devices[0])?, direct(&devices[1])?];
        let key = (group, grant.meeting, grant.connection);
        let mut state = self.relay_calls.lock().expect("relay calls lock");
        if !self.network_assistance().enabled
            || state.member_media_off
            || (state.member_media_auto
                && self.group_file_sharing_status().network_cost
                    != crate::node::NetworkCost::Unrestricted)
        {
            return Err(unavailable());
        }
        if let Some(path) = state.media.get(&key) {
            if path.devices != devices {
                return Err(unavailable());
            }
            let existing = path.credentials.borrow()[side].clone();
            if existing.as_ref().is_some_and(|old| *old != grant.ice) {
                return Err(unavailable());
            }
            if existing.is_none() {
                path.credentials
                    .send_modify(|values| values[side] = Some(grant.ice));
            }
            return Ok(path.addresses[1 - side]);
        }
        if state.media.len() >= MAX_PATHS {
            return Err(unavailable());
        }
        let sockets = [
            bind_for(peers[0]).map_err(|_| unavailable())?,
            bind_for(peers[1]).map_err(|_| unavailable())?,
        ];
        let addresses = [
            sockets[0].local_addr().map_err(|_| unavailable())?,
            sockets[1].local_addr().map_err(|_| unavailable())?,
        ];
        let mut initial = [None, None];
        initial[side] = Some(grant.ice);
        let (credentials, receiver) = watch::channel(initial);
        let weak = Arc::downgrade(self);
        state.media.insert(
            key.clone(),
            MediaPath {
                devices: devices.clone(),
                addresses,
                credentials,
            },
        );
        tokio::spawn(async move {
            let path = ActivePath {
                node: weak.clone(),
                group,
                devices,
                generation,
                network,
                documents,
                channels,
                lock,
            };
            path.run(sockets, peers.map(|p| p.ip()), receiver).await;
            if let Some(node) = weak.upgrade() {
                let mut state = node.relay_calls.lock().expect("relay calls lock");
                if state
                    .media
                    .get(&key)
                    .is_some_and(|p| p.addresses == addresses)
                {
                    state.media.remove(&key);
                }
            }
        });
        Ok(addresses[1 - side])
    }
}

struct ActivePath {
    node: Weak<Node>,
    group: ConversationId,
    devices: [String; 2],
    generation: u64,
    network: watch::Receiver<u64>,
    documents: watch::Receiver<u64>,
    channels: tokio::sync::broadcast::Receiver<ConversationId>,
    lock: watch::Receiver<()>,
}

impl ActivePath {
    fn admitted(&self) -> bool {
        self.node.upgrade().is_some_and(|node| {
            self.devices.iter().all(|id| {
                node.group_voice_member(self.group, id)
                    .is_ok_and(|v| v.is_some())
            })
        })
    }

    async fn run(
        mut self,
        sockets: [UdpSocket; 2],
        ips: [IpAddr; 2],
        mut creds: watch::Receiver<[Option<MeetingIceCredential>; 2]>,
    ) {
        let mut buffers = [[0u8; MAX_DATAGRAM + 1]; 2];
        let [left, right] = &mut buffers;
        let mut mapped = [None; 2];
        let mut idle = Instant::now() + IDLE;
        let mut window = Instant::now();
        let mut packets = [0u16; 2];
        loop {
            let (side, received) = tokio::select! {
                _ = self.lock.changed() => return,
                _ = self.network.changed() => return,
                changed = creds.changed() => { if changed.is_err(){return;} continue; }
                channel = self.channels.recv() => {
                    use tokio::sync::broadcast::error::RecvError;
                    match channel {
                        Err(RecvError::Closed) => return,
                        Ok(id) if id != self.group => continue,
                        _ => {}
                    }
                    if !self.admitted() {return;}
                    continue;
                }
                changed = self.documents.changed() => {
                    if changed.is_err() || !self.admitted() {return;}
                    continue;
                }
                _ = tokio::time::sleep_until(idle) => return,
                msg = sockets[0].recv_from(left) => (0,msg),
                msg = sockets[1].recv_from(right) => (1,msg),
            };
            let Ok((n, source)) = received else {
                return;
            };
            if n == 0 || n > MAX_DATAGRAM || source.ip() != ips[side] {
                continue;
            }
            if self.node.upgrade().is_none_or(|node| {
                node.privacy.generation.load(Ordering::Acquire) != self.generation
                    || !node.network_assistance().enabled
                    || !node.relay_calls_enabled.load(Ordering::Acquire)
            }) {
                return;
            }
            let now = Instant::now();
            if now.duration_since(window) >= Duration::from_secs(1) {
                window = now;
                packets = [0; 2];
            }
            if packets[side] >= 256 {
                continue;
            }
            packets[side] += 1;
            let bytes = if side == 0 { &left[..n] } else { &right[..n] };
            match mapped[side] {
                Some(address) if address != source => continue,
                None => {
                    let grants = creds.borrow();
                    let (Some(local), Some(remote)) = (&grants[side], &grants[1 - side]) else {
                        continue;
                    };
                    if !binding(bytes, local, remote) {
                        continue;
                    }
                    mapped[side] = Some(source);
                }
                _ => {}
            }
            if creds.has_changed().is_err() || self.lock.has_changed().unwrap_or(true) {
                return;
            }
            if let Some(destination) = mapped[1 - side] {
                // Do not queue stale speech behind a congested socket.
                let Some(node) = self.node.upgrade() else {
                    return;
                };
                let Some(permit) = node.assistance_activity.budget.datagram(bytes.len()) else {
                    continue;
                };
                if let Ok(sent) = sockets[1 - side].try_send_to(bytes, destination) {
                    permit.sent();
                    node.assistance_activity
                        .calls
                        .fetch_add(sent as u64, Ordering::Relaxed);
                    idle = now + IDLE;
                }
            }
        }
    }
}

// RFC 8445 connectivity check with RFC 8489 short-term MESSAGE-INTEGRITY.
// Only the authenticated prefix may establish a port. Media stays opaque.
fn binding(packet: &[u8], local: &MeetingIceCredential, remote: &MeetingIceCredential) -> bool {
    if packet.len() < 20
        || packet[..2] != [0, 1]
        || packet[4..8] != [0x21, 0x12, 0xa4, 0x42]
        || u16::from_be_bytes([packet[2], packet[3]]) as usize != packet.len() - 20
    {
        return false;
    }
    let mut offset = 20;
    let mut username = false;
    while let Some(h) = packet.get(offset..offset + 4) {
        let ty = u16::from_be_bytes([h[0], h[1]]);
        let len = u16::from_be_bytes([h[2], h[3]]) as usize;
        let Some(value) = packet.get(offset + 4..offset + 4 + len) else {
            return false;
        };
        if ty == 6 {
            if username
                || !value
                    .strip_prefix(remote.username.as_bytes())
                    .and_then(|v| v.strip_prefix(b":"))
                    .is_some_and(|v| v == local.username.as_bytes())
            {
                return false;
            }
            username = true;
        }
        if ty == 8 {
            if !username || len != 20 {
                return false;
            }
            let mut signed = packet[..offset].to_vec();
            signed[2..4].copy_from_slice(&((offset + 24 - 20) as u16).to_be_bytes());
            return hmac::verify(
                &hmac::Key::new(
                    hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY,
                    remote.password.as_bytes(),
                ),
                &signed,
                value,
            )
            .is_ok();
        }
        offset += 4 + len.next_multiple_of(4);
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn member_port_binding_matches_rfc5769_and_rejects_tampering() {
        let mut bytes = hex::decode(concat!(
            "000100582112a442b7e7a701bc34d686fa87dfae802200105354554e207465737420636c69656e74",
            "002400046e0001ff80290008932ff9b151263b36000600096576746a3a68367659202020",
            "000800149aeaa70cbfd8cb56781ef2b5b2d3f249c1b571a280280004e57a3bcf"
        ))
        .unwrap();
        let local = MeetingIceCredential {
            username: "h6vY".into(),
            password: String::new(),
        };
        let remote = MeetingIceCredential {
            username: "evtj".into(),
            password: "VOkJxbRl1RmTxUk/WvJxBt".into(),
        };
        assert!(binding(&bytes, &local, &remote));
        assert!(!binding(&bytes, &remote, &local));
        bytes[8] ^= 1;
        assert!(!binding(&bytes, &local, &remote));
        for n in 0..bytes.len() {
            assert!(!binding(&bytes[..n], &local, &remote));
        }
    }
}
