//! Device-scoped conference tickets carried by the existing group signaling path.
use super::*;
use crate::{
    discovery::roster::PeerRecord,
    postoffice::conference as office,
    voice_fanout::{self, Capability},
};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    net::SocketAddr,
    sync::{Arc, Weak, atomic::Ordering},
};
use tokio::{
    net::UdpSocket,
    sync::{broadcast, watch},
    time::{Duration, timeout},
};
mod endpoint;
mod member_routes;
pub use endpoint::ConferenceMode;

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ConferenceScope {
    pub group: ConversationId,
    pub meeting: String,
    pub stream: String,
}
impl ConferenceScope {
    fn publisher(&self) -> Result<&str, NodeError> {
        let Some((device, epoch)) = self.stream.split_once('.') else {
            return Err(unavailable());
        };
        if self.meeting.is_empty()
            || self.meeting.len() > 128
            || device.len() != 32
            || !device
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
            || uuid::Uuid::parse_str(epoch).is_err()
        {
            return Err(unavailable());
        }
        Ok(device)
    }
}

#[derive(Serialize, Deserialize)]
struct Ticket {
    scope: ConferenceScope,
    issuer: String,
    host: PublicIdentity,
    recipient: String,
    mode: ConferenceMode,
    addr: SocketAddr,
    cap: [u8; 32],
}
#[derive(Serialize)]
pub struct ConferenceGrants {
    pub publisher: String,
    pub subscribers: BTreeMap<String, String>,
}
pub struct ConferenceHost {
    pub host: String,
    pub listeners: Vec<String>,
    pub upstream: Option<String>,
}
type Publisher = (Arc<UdpSocket>, Capability);

pub(in crate::node) struct Entry {
    scope: ConferenceScope,
    _stop: watch::Sender<()>,
    publisher: Option<Publisher>,
    hosted: Option<voice_fanout::FanoutRelay>,
    assisting: bool,
    via_member: bool,
    lock: watch::Receiver<()>,
    network: watch::Receiver<u64>,
}
pub(in crate::node) type Entries = HashMap<String, Entry>;

fn unavailable() -> NodeError {
    NodeError::CallRouteUnavailable
}

struct Reservation {
    node: Weak<Node>,
    handle: String,
}
impl Drop for Reservation {
    fn drop(&mut self) {
        if let Some(node) = self.node.upgrade() {
            node.disconnect_conference(&self.handle)
        }
    }
}

struct Lifetime {
    node: Weak<Node>,
    group: ConversationId,
    members: Vec<String>,
    stop: watch::Receiver<()>,
    lock: watch::Receiver<()>,
    network: watch::Receiver<u64>,
    documents: watch::Receiver<u64>,
    channels: broadcast::Receiver<ConversationId>,
}
impl Lifetime {
    async fn cancelled(mut self) {
        loop {
            if self.stop.has_changed().unwrap_or(true)
                || self.lock.has_changed().unwrap_or(true)
                || self.network.has_changed().unwrap_or(true)
            {
                return;
            }
            if !self
                .node
                .upgrade()
                .is_some_and(|n| n.conference_members(self.group, &self.members).is_ok())
            {
                return;
            }
            loop {
                tokio::select! {
                    biased;
                    _ = self.stop.changed()=>return,
                    _ = self.lock.changed()=>return,
                    _ = self.network.changed()=>return,
                    result = self.documents.changed()=>{if result.is_err(){return} break},
                    result = self.channels.recv()=>match result {
                        Err(broadcast::error::RecvError::Closed)=>return,
                        Ok(id) if id!=self.group=>continue,
                        _=>break
                    },
                }
            }
        }
    }
}
impl Node {
    fn conference_members(
        &self,
        group: ConversationId,
        devices: &[String],
    ) -> Result<(), NodeError> {
        if self.physical_lan_only() || !self.relay_calls_enabled.load(Ordering::Acquire) {
            return Err(unavailable());
        }
        for d in devices {
            if d.len() != 32
                || !d
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
                || self.group_voice_member(group, d)?.is_none()
            {
                return Err(unavailable());
            }
        }
        Ok(())
    }

    fn conference_office(&self, host: &str) -> Result<PeerRecord, NodeError> {
        self.routing_peer(host)
            .filter(|p| p.post_office && p.has_direct_route() && self.relay_send_allowed(&p.public))
            .ok_or_else(unavailable)
    }

    pub fn conference_member_available(&self, group: ConversationId) -> bool {
        self.conference_members(group, &[self.user_id()]).is_ok()
    }

    /// User-triggered probes share one three-second window. Select at most three
    /// eligible direct office routes in the relay owner's stable preference order.
    pub async fn conference_offices(
        &self,
        group: ConversationId,
        preferred: Option<&str>,
    ) -> Vec<String> {
        if !self.conference_member_available(group) {
            return Vec::new();
        }
        let mut peers = {
            let roster = self.roster.lock().expect("roster lock");
            self.post_office_candidates(&roster)
        };
        if let Some(id) = preferred {
            peers.sort_by_key(|peer| peer.public.user_id() != id)
        }
        let ids: Vec<_> = peers
            .into_iter()
            .filter(|p| p.has_direct_route() && self.relay_send_allowed(&p.public))
            .take(3)
            .map(|p| p.public.user_id())
            .collect();
        futures_util::future::join_all(ids.into_iter().map(|id| async move {
            self.conference_office_available(group, &id)
                .await
                .then_some(id)
        }))
        .await
        .into_iter()
        .flatten()
        .collect()
    }

    pub async fn conference_office_available(&self, group: ConversationId, host: &str) -> bool {
        let probe = async {
            self.conference_members(group, &[self.user_id()])?;
            let peer = self.conference_office(host)?;
            let mut channel = self
                .privacy_dial_interactive(peer.addr, &peer.public)
                .await
                .map_err(|_| unavailable())?;
            channel
                .send(office::PROBE)
                .await
                .map_err(|_| unavailable())?;
            Ok::<_, NodeError>(
                channel.recv().await.map_err(|_| unavailable())? == office::AVAILABLE,
            )
        };
        matches!(timeout(Duration::from_secs(3), probe).await, Ok(Ok(true)))
    }

    pub(in crate::node) fn restrict_call_assistance(&self) {
        let mut calls = self.relay_calls.lock().expect("relay calls lock");
        let policy = self.network_assistance();
        if !policy.enabled
            || (calls.member_media_auto
                && self.group_file_sharing_status().network_cost
                    != crate::node::NetworkCost::Unrestricted)
        {
            calls.media.clear();
        }
        calls.conference.retain(|_, entry| {
            (!entry.assisting || policy.enabled) && (!entry.via_member || policy.receive_calls)
        });
    }

    pub fn set_member_media_policy(&self, enabled: bool, automatic: bool) {
        let mut calls = self.relay_calls.lock().expect("relay calls lock");
        calls.member_media_off = !enabled;
        calls.member_media_auto = automatic;
        if !enabled
            || (automatic
                && self.group_file_sharing_status().network_cost
                    != crate::node::NetworkCost::Unrestricted)
        {
            calls.media.clear();
        }
    }

    fn reserve_conference(
        self: &Arc<Self>,
        scope: &ConferenceScope,
        members: Vec<String>,
        lock: watch::Receiver<()>,
        assisting: bool,
        via_member: bool,
    ) -> Result<(Reservation, Lifetime), NodeError> {
        let (sender, stop) = watch::channel(());
        let life = Lifetime {
            node: Arc::downgrade(self),
            group: scope.group,
            members,
            stop,
            lock,
            network: self.subscribe_network_changes(),
            documents: self.subscribe_account_documents(),
            channels: self.subscribe_channel_changes(),
        };
        self.conference_members(scope.group, &life.members)?;
        let mut calls = self.relay_calls.lock().expect("relay calls lock");
        let policy = self.network_assistance();
        if (assisting && !policy.enabled)
            || (via_member && !policy.receive_calls)
            || calls.conference.len() >= 96
            || life.lock.has_changed().unwrap_or(true)
            || life.network.has_changed().unwrap_or(true)
        {
            return Err(unavailable());
        }
        let handle = uuid::Uuid::new_v4().to_string();
        calls.conference.insert(
            handle.clone(),
            Entry {
                scope: scope.clone(),
                _stop: sender,
                publisher: None,
                hosted: None,
                assisting,
                via_member,
                lock: life.lock.clone(),
                network: life.network.clone(),
            },
        );
        Ok((
            Reservation {
                node: Arc::downgrade(self),
                handle,
            },
            life,
        ))
    }

    /// Local UDP send evidence for other speakers and remote listeners only.
    pub fn conference_forwarding(&self, group: ConversationId, meeting: &str) -> (bool, bool) {
        let calls = self.relay_calls.lock().expect("relay calls lock");
        calls
            .conference
            .values()
            .filter(|entry| entry.scope.group == group && entry.scope.meeting == meeting)
            .filter_map(|entry| entry.hosted.as_ref())
            .map(voice_fanout::FanoutRelay::forwarding_health)
            .fold((false, false), |(sent, busy), (s, b)| {
                (sent || s, busy || b)
            })
    }

    pub fn disconnect_conference(&self, handle: &str) {
        self.relay_calls
            .lock()
            .expect("relay calls lock")
            .conference
            .remove(handle);
    }
    pub fn close_conference(&self, group: ConversationId, meeting: &str, stream: Option<&str>) {
        self.relay_calls
            .lock()
            .expect("relay calls lock")
            .conference
            .retain(|_, e| {
                e.scope.group != group
                    || e.scope.meeting != meeting
                    || stream.is_some_and(|s| s != e.scope.stream)
            });
    }

    fn conference_ticket(&self, ticket: Ticket) -> String {
        let body = frame(b"MTCFT1", &ticket);
        let mut bytes = self.identity.sign(&body).to_vec();
        bytes.extend_from_slice(&body);
        hex::encode(bytes)
    }

    fn read_conference_ticket(
        &self,
        scope: &ConferenceScope,
        raw: &str,
        mode: ConferenceMode,
    ) -> Result<Ticket, NodeError> {
        if raw.len() > 4096 {
            return Err(unavailable());
        }
        let bytes = hex::decode(raw).map_err(|_| unavailable())?;
        let (sig, body) = bytes.split_at_checked(64).ok_or_else(unavailable)?;
        let ticket = unframe::<Ticket>(b"MTCFT1", body).ok_or_else(unavailable)?;
        if ticket.scope != *scope
            || ticket.mode != mode
            || ticket.recipient != self.user_id()
            || ticket.addr.port() == 0
        {
            return Err(unavailable());
        }
        let proof = self
            .accepted_voice_device(scope.group, &ticket.issuer)?
            .ok_or_else(unavailable)?;
        if !crate::identity::device::DeviceIdentity::verify(
            &proof.public().ed25519_pub,
            body,
            sig.try_into().map_err(|_| unavailable())?,
        ) {
            return Err(unavailable());
        }
        Ok(ticket)
    }

    fn trusted_media_address(&self, ticket: &Ticket) -> Result<(), NodeError> {
        if !office::unicast(ticket.addr.ip()) {
            return Err(unavailable());
        }
        if ticket.host.user_id() == ticket.issuer {
            // read_conference_ticket already verified this member's signed locator.
            let proof = self
                .accepted_voice_device(ticket.scope.group, &ticket.issuer)?
                .ok_or_else(unavailable)?;
            if proof.public() != ticket.host {
                return Err(unavailable());
            }
        } else {
            // A remote delegate obtained the host identity in a pinned Noise exchange.
            // Apply local direction and privacy rules even if its LAN is not in our roster.
            let allowed = match ticket.mode {
                ConferenceMode::Publish => self.relay_send_allowed(&ticket.host),
                ConferenceMode::Subscribe => self.relay_receive_allowed(&ticket.host),
            };
            if !allowed {
                return Err(unavailable());
            }
        }
        Ok(())
    }

    pub async fn open_conference(
        self: &Arc<Self>,
        scope: ConferenceScope,
        host: ConferenceHost,
        lock: watch::Receiver<()>,
    ) -> Result<ConferenceGrants, NodeError> {
        let publisher = scope.publisher()?.to_owned();
        if !(1..=office::MAX_LISTENERS).contains(&host.listeners.len())
            || host.listeners.iter().collect::<HashSet<_>>().len() != host.listeners.len()
        {
            return Err(unavailable());
        }
        if host.host.len() != 32 {
            return Err(unavailable());
        }
        let mut members = host.listeners.clone();
        members.push(publisher.clone());
        let mut upstream = None;
        if let Some(raw) = host.upstream.as_ref() {
            let ticket = self.read_conference_ticket(&scope, raw, ConferenceMode::Subscribe)?;
            self.trusted_media_address(&ticket)?;
            members.push(ticket.issuer.clone());
            upstream = Some((ticket.addr, ticket.cap));
        }
        members.sort_unstable();
        members.dedup();
        let (reservation, lifetime) = self.reserve_conference(
            &scope,
            members,
            lock,
            host.host == self.user_id() && publisher != self.user_id(),
            false,
        )?;
        let mut cancelled = Box::pin(lifetime.cancelled());
        let establish = async {
            let request = office::Request {
                listeners: host.listeners.len(),
                upstream,
            };
            if host.host == self.user_id() {
                let mut addresses = BTreeMap::new();
                for device in host.listeners.iter().chain(std::iter::once(&publisher)) {
                    if self.user_id() == *device || addresses.contains_key(device) {
                        continue;
                    }
                    if let Some(peer) = self.routing_peer(device).filter(|p| p.has_direct_route())
                        && let Ok(socket) = super::member_media::bind_for(peer.addr)
                        && let Ok(local) = socket.local_addr()
                    {
                        addresses.insert(device.clone(), local.ip());
                    }
                }
                let routes = member_routes::MemberRoutes::new(addresses)?;
                let (relay, allocation) = office::allocate(routes.bind_ip(), request)
                    .await
                    .map_err(|_| unavailable())?;
                return Ok((
                    allocation,
                    Some(routes),
                    Some(relay),
                    None,
                    self.identity.public(),
                ));
            }
            let peer = self.conference_office(&host.host)?;
            let permit = self
                .sessions
                .conference_control_permit()
                .ok_or_else(unavailable)?;
            let mut channel = self
                .privacy_dial_interactive(peer.addr, &peer.public)
                .await
                .map_err(|_| unavailable())?;
            let mut request_bytes = office::PREFIX.to_vec();
            request_bytes.extend(serde_json::to_vec(&request).expect("request serializes"));
            channel
                .send(&request_bytes)
                .await
                .map_err(|_| unavailable())?;
            let raw = channel.recv().await.map_err(|_| unavailable())?;
            let allocation: office::Allocation =
                serde_json::from_slice(&raw).map_err(|_| unavailable())?;
            if allocation.listeners.len() != host.listeners.len() || allocation.addr.port() == 0 {
                return Err(unavailable());
            }
            channel.retain_connection_permits(vec![permit]);
            Ok((allocation, None, None, Some(channel), peer.public))
        };
        let (allocation, routes, relay, mut channel, host_public) = tokio::select! {
            biased; _=&mut cancelled=>return Err(unavailable()),
            result=timeout(Duration::from_secs(8),establish)=>result.map_err(|_|unavailable())??,
        };
        let ticket = |recipient: String, mode, cap| {
            let addr = routes.as_ref().map_or(allocation.addr, |r| {
                r.address(&recipient, allocation.addr.port())
            });
            self.conference_ticket(Ticket {
                scope: scope.clone(),
                issuer: self.user_id(),
                host: host_public.clone(),
                recipient,
                mode,
                addr,
                cap,
            })
        };
        if let Some(local) = &relay
            && publisher != self.user_id()
        {
            local.meter_forwarding(
                self.assistance_activity.calls.clone(),
                self.assistance_activity.budget.clone(),
            );
            for (listener, cap) in host.listeners.iter().zip(&allocation.listeners) {
                if *listener != self.user_id() {
                    local.observe_forwarding_to(&Capability(*cap));
                }
            }
        }
        let grants = ConferenceGrants {
            publisher: ticket(publisher, ConferenceMode::Publish, allocation.publisher),
            subscribers: host
                .listeners
                .into_iter()
                .zip(allocation.listeners)
                .map(|(id, cap)| (id.clone(), ticket(id, ConferenceMode::Subscribe, cap)))
                .collect(),
        };
        self.relay_calls
            .lock()
            .expect("relay calls lock")
            .conference
            .get_mut(&reservation.handle)
            .ok_or_else(unavailable)?
            .hosted = relay;
        tokio::spawn(async move {
            let _reservation = reservation;
            tokio::select! {
                _=cancelled=>(),
                _=tokio::time::sleep(office::LEASE)=>(),
                _=async {if let Some(ch)=channel.as_mut(){let _=ch.recv().await;}else{std::future::pending::<()>().await}}=>(),
            }
        });
        Ok(grants)
    }
}
