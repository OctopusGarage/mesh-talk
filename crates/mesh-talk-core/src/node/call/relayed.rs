//! Endpoint protection and admission for ephemeral post-office signaling.
use super::*;
use crate::discovery::roster::{PeerRecord, RouteSource};
use crate::identity::device::{DeviceIdentity, PublicIdentity};
use crate::node::relay_call;
use crate::transport::TransportError;
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::Ordering;
use std::time::Instant;

const BODY_MAGIC: &[u8] = b"mesh-talk-relayed-call-v1";
const LIFETIME_MS: u64 = 30_000;
const CLOCK_SKEW_MS: u64 = 2_000;

// An old sender could have been this far ahead of the receiver at revocation.
// Wait two skew intervals before leasing so a slow, legitimate caller can
// immediately satisfy the same cutoff as a fast caller.
fn clock_ready(since: u64, now: u64) -> bool {
    now > since.saturating_add(2 * CLOCK_SKEW_MS)
}
const MAX_REPLAY_IDS: usize = 1024;
const MAX_OFFICES: usize = 256;

#[derive(Serialize, Deserialize)]
struct Body {
    sender: PublicIdentity,
    target: PublicIdentity,
    issued_ms: u64,
    nonce: [u8; 16],
    payload: Vec<u8>,
}

fn seal(
    sender: &DeviceIdentity,
    target: &PublicIdentity,
    issued_ms: u64,
    payload: &[u8],
) -> Result<Vec<u8>, NodeError> {
    if payload.len() > relay_call::MAX_SEALED {
        return Err(NodeError::InvalidInput(
            "call signal exceeds relay frame limit".into(),
        ));
    }
    let body = frame(
        BODY_MAGIC,
        &Body {
            sender: sender.public(),
            target: target.clone(),
            issued_ms,
            nonce: *uuid::Uuid::new_v4().as_bytes(),
            payload: payload.to_vec(),
        },
    );
    let mut signed = sender.sign(&body).to_vec();
    signed.extend_from_slice(&body);
    let sealed = crate::dm::seal(sender, &target.x25519_pub, &signed).map_err(NodeError::Seal)?;
    if sealed.len() > relay_call::MAX_SEALED {
        return Err(NodeError::InvalidInput(
            "call signal exceeds relay frame limit".into(),
        ));
    }
    Ok(sealed)
}

fn open(
    target: &DeviceIdentity,
    sender: &PublicIdentity,
    sealed: &[u8],
    start: u64,
    now: u64,
) -> Option<Body> {
    // Validate the strict sealed-box vector length before handing it to bincode.
    if sealed.len() > relay_call::MAX_SEALED
        || u64::from_le_bytes(sealed.get(32..40)?.try_into().ok()?) != (sealed.len() - 40) as u64
    {
        return None;
    }
    let plain = crate::dm::open(target, &sender.x25519_pub, sealed).ok()?;
    let (sig, bytes) = plain.split_at_checked(64)?;
    if !DeviceIdentity::verify(&sender.ed25519_pub, bytes, sig.try_into().ok()?) {
        return None;
    }
    let body: Body = unframe(BODY_MAGIC, bytes)?;
    (body.sender == *sender
        && body.target == target.public()
        && clock_ready(start, now)
        && body.issued_ms > start.saturating_add(CLOCK_SKEW_MS)
        && body.issued_ms <= now.saturating_add(CLOCK_SKEW_MS)
        && now.saturating_sub(body.issued_ms) < LIFETIME_MS + CLOCK_SKEW_MS)
        .then_some(body)
}

#[derive(Default)]
pub(in crate::node) struct RelayCallClient {
    pub(super) conference: super::conference::Entries,
    pub(super) member_media_auto: bool,
    pub(super) member_media_off: bool,
    pub(super) media: HashMap<super::member_media::PathKey, super::member_media::MediaPath>,
    offices: HashMap<SocketAddr, (PublicIdentity, Instant, u64)>,
    receive_since_ms: u64,
    seen: HashMap<([u8; 32], [u8; 16]), u64>,
}

#[derive(Clone, Copy)]
pub(super) enum RelayScope {
    LinkedView,
    Personal,
    Group(ConversationId),
}

pub(super) const VIEW_PREFIX: &[u8] = b"linked-view/1 ";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ViewSignal<'a> {
    id: &'a str,
    #[serde(rename = "type")]
    kind: &'a str,
    #[serde(rename = "visitMinutes")]
    visit_minutes: Option<u16>,
    monitor: Option<u8>,
    monitors: Option<u8>,
    sdp: Option<String>,
}

impl RelayScope {
    pub(super) fn parse(payload: &[u8]) -> Option<Self> {
        if let Some(raw) = payload.strip_prefix(VIEW_PREFIX) {
            if raw.len() > 64 * 1024 {
                return None;
            }
            let msg: ViewSignal<'_> = serde_json::from_slice(raw).ok()?;
            if msg.monitor.is_some_and(|i| msg.kind != "offer" || i >= 8)
                || msg
                    .monitors
                    .is_some_and(|n| msg.kind != "answer" || !(1..=8).contains(&n))
            {
                return None;
            }
            if let Some(minutes) = msg.visit_minutes
                && (msg.kind != "answer" || !matches!(minutes, 0 | 10 | 30 | 60 | 240))
            {
                return None;
            }
            let valid = match msg.kind {
                "offer" | "answer" => msg.sdp.is_some_and(|s| !s.is_empty()),
                "stop" | "interrupted" => msg.sdp.is_none(),
                _ => false,
            };
            return (valid && msg.id.len() == 36 && uuid::Uuid::parse_str(msg.id).is_ok())
                .then_some(Self::LinkedView);
        }
        let scope: CallScope<'_> = serde_json::from_slice(payload).ok()?;
        match (scope.protocol, scope.group, scope.kind) {
            (None, None, "offer" | "answer" | "bye" | "ringing") => Some(Self::Personal),
            (
                Some("group-voice-1" | DISTRIBUTED_VOICE),
                Some(group),
                "announce" | "join" | "ready" | "route" | "introduce" | "assist" | "mapped" | "via"
                | "track" | "repair" | "roster" | "offer" | "answer" | "leave" | "end",
            ) if (scope.kind != "track" || scope.protocol == Some(DISTRIBUTED_VOICE))
                && scope
                    .meeting
                    .is_some_and(|meeting| !meeting.is_empty() && meeting.len() <= 128) =>
            {
                let mut id = [0; 32];
                hex::decode_to_slice(group, &mut id).ok()?;
                Some(Self::Group(ConversationId::new(id)))
            }
            _ => None,
        }
    }

    pub(super) fn admits(
        self,
        node: &Node,
        peer: &PublicIdentity,
        proof: Option<&Announce>,
    ) -> bool {
        match self {
            Self::LinkedView => {
                peer != &node.identity.public()
                    && proof.is_some_and(|p| {
                        !p.post_office
                            && p.public() == *peer
                            && p.account_id().as_deref() == Some(node.account_id().as_str())
                    })
                    && node.certified_sibling(peer)
                    && node.personal_peer_allowed(peer, proof)
            }
            Self::Personal => node.personal_peer_allowed(peer, proof),
            Self::Group(group) => proof.is_some_and(|p| {
                p.public() == *peer
                    && !p.post_office
                    && p.account_id().is_some_and(|account| {
                        node.group_voice_member(group, &peer.user_id())
                            .is_ok_and(|current| current.as_deref() == Some(account.as_str()))
                    })
            }),
        }
    }
}

fn meeting_negotiation(group: ConversationId, meeting: &str, payload: &[u8]) -> bool {
    !meeting.is_empty()
        && meeting.len() <= 128
        && payload.len() <= 32768
        && serde_json::from_slice::<CallScope<'_>>(payload).is_ok_and(|s| {
            matches!(s.protocol, Some("group-voice-1" | DISTRIBUTED_VOICE))
                && (s.kind != "track" || s.protocol == Some(DISTRIBUTED_VOICE))
                && s.group == Some(hex::encode(group.as_bytes()).as_str())
                && s.meeting == Some(meeting)
                && matches!(
                    s.kind,
                    "track"
                        | "route"
                        | "announce"
                        | "join"
                        | "ready"
                        | "roster"
                        | "leave"
                        | "end"
                        | "offer"
                        | "answer"
                        | "repair"
                )
        })
}

impl Node {
    /// Protect negotiation for one admitted meeting peer before another member carries it.
    pub fn seal_group_voice_signal(
        &self,
        group: ConversationId,
        meeting: &str,
        target: &str,
        payload: &[u8],
    ) -> Result<Vec<u8>, NodeError> {
        if !meeting_negotiation(group, meeting, payload) {
            return Err(NodeError::CallRouteUnavailable);
        }
        let peer = self
            .accepted_voice_device(group, target)?
            .ok_or(NodeError::CallRouteUnavailable)?;
        seal(&self.identity, &peer.public(), self.expiry_now(), payload)
    }

    /// Validate the original author, recipient, meeting, expiry and nonce independently of the carrier.
    pub fn open_group_voice_signal(
        &self,
        group: ConversationId,
        meeting: &str,
        sender: &str,
        sealed: &[u8],
    ) -> Result<Vec<u8>, NodeError> {
        let peer = self
            .accepted_voice_device(group, sender)?
            .ok_or(NodeError::CallRouteUnavailable)?;
        let now = self.expiry_now();
        let body = open(&self.identity, &peer.public(), sealed, 0, now)
            .ok_or(NodeError::CallRouteUnavailable)?;
        if !meeting_negotiation(group, meeting, &body.payload) {
            return Err(NodeError::CallRouteUnavailable);
        }
        let mut state = self.relay_calls.lock().expect("relay calls lock");
        state.seen.retain(|_, until| *until > now);
        let key = (peer.public().ed25519_pub, body.nonce);
        if state.seen.len() >= MAX_REPLAY_IDS || state.seen.contains_key(&key) {
            return Err(NodeError::CallRouteUnavailable);
        }
        state.seen.insert(
            key,
            body.issued_ms.saturating_add(LIFETIME_MS + CLOCK_SKEW_MS),
        );
        Ok(body.payload)
    }

    /// Enable device-addressed post-office signaling for eligible live calls.
    /// Re-negotiate the existing directory lease when local consent changes.
    pub fn set_relay_calls_enabled(&self, enabled: bool) {
        {
            let mut state = self.relay_calls.lock().expect("relay calls lock");
            if self.relay_calls_enabled.swap(enabled, Ordering::AcqRel) == enabled {
                return;
            }
            state.media.clear();
            state.conference.clear();
            state.offices.clear();
            state.receive_since_ms = self.expiry_now();

            self.bridge_generation.fetch_add(1, Ordering::AcqRel);
        }
        self.sessions.clear_directory();
        self.bridge_notify.notify_one();
        self.roster
            .lock()
            .expect("roster lock")
            .publish_observation();
    }

    pub(in crate::node) fn relay_call_participation(&self) -> bool {
        self.relay_calls_enabled.load(Ordering::Acquire)
            && self.post_office_send_enabled.load(Ordering::Acquire)
            && self.post_office_receive_enabled.load(Ordering::Acquire)
            && clock_ready(
                self.relay_calls
                    .lock()
                    .expect("relay calls lock")
                    .receive_since_ms,
                self.expiry_now(),
            )
    }

    pub(in crate::node) fn reset_call_reception_epoch(&self) {
        let mut state = self.relay_calls.lock().expect("relay calls lock");
        state.receive_since_ms = self.expiry_now();
        state.offices.clear();
        state.conference.clear();
    }

    #[cfg(test)]
    pub(crate) fn settle_relay_call_clock_for_test(&self) {
        self.relay_calls.lock().unwrap().receive_since_ms =
            self.expiry_now().saturating_sub(2 * CLOCK_SKEW_MS + 2);
    }

    pub(in crate::node) fn record_call_office(
        &self,
        relay: &PeerRecord,
        current: bool,
        seen: Instant,
        directory: u64,
    ) {
        let mut state = self.relay_calls.lock().expect("relay calls lock");
        let before = state
            .offices
            .get(&relay.addr)
            .is_some_and(|(id, last, generation)| {
                id == &relay.public
                    && *generation == directory
                    && last.elapsed() < crate::discovery::roster::PUBLIC_PRESENCE_TTL
            });
        if current {
            if state.offices.len() >= MAX_OFFICES && !state.offices.contains_key(&relay.addr) {
                state.offices.retain(|_, (_, last, _)| {
                    last.elapsed() < crate::discovery::roster::PUBLIC_PRESENCE_TTL
                });
            }
            if state.offices.len() < MAX_OFFICES || state.offices.contains_key(&relay.addr) {
                state
                    .offices
                    .insert(relay.addr, (relay.public.clone(), seen, directory));
            }
        } else {
            state.offices.remove(&relay.addr);
        }
        let changed = before != state.offices.contains_key(&relay.addr);
        drop(state);
        if changed {
            self.roster
                .lock()
                .expect("roster lock")
                .publish_observation();
        }
    }

    /// A fresh introduction through a call-capable office. Live target admission
    /// is decided by the destination office when the caller submits the signal.
    pub fn has_relay_call_route(&self, peer: &PeerRecord) -> bool {
        self.call_office_endpoint(peer, None).is_some()
    }

    fn call_office_endpoint(
        &self,
        peer: &PeerRecord,
        office: Option<&PeerRecord>,
    ) -> Option<SocketAddr> {
        if !self.relay_call_participation() || !self.bridge_directory_allowed() || peer.post_office
        {
            return None;
        }
        let state = self.relay_calls.lock().expect("relay calls lock");
        let generation = self.bridge_generation.load(Ordering::Acquire);
        let mut alternative = None;
        for (route, _, _) in peer.presence_routes(Instant::now()) {
            if route.source != RouteSource::PostOffice {
                continue;
            }
            let Some((public, seen, directory)) = state.offices.get(&route.addr) else {
                continue;
            };
            if *directory != generation
                || seen.elapsed() >= crate::discovery::roster::PUBLIC_PRESENCE_TTL
                || office.is_some_and(|office| office.public != *public)
            {
                continue;
            }
            if office.is_none_or(|office| office.addr == route.addr) {
                return Some(route.addr);
            }
            alternative = Some(route.addr);
        }
        alternative
    }

    fn call_delivery_office(
        &self,
        target: &PeerRecord,
        mut office: PeerRecord,
    ) -> Option<PeerRecord> {
        // A multi-homed relay's latest discovery address can differ from the
        // endpoint that authenticated this recipient's current introduction.
        office.addr = self.call_office_endpoint(target, Some(&office))?;
        Some(office)
    }

    pub(super) async fn send_relay_call(
        &self,
        target: &PeerRecord,
        payload: &[u8],
        directory: u64,
        scope: RelayScope,
        authorize: &mut (
                 impl FnMut(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError> + Send
             ),
    ) -> Result<(), NodeError> {
        let (offices, proof) = {
            let roster = self.roster.lock().expect("roster lock");
            (
                self.post_office_candidates_for(&roster, &target.public),
                roster.announcement(&target.public).cloned(),
            )
        };
        let privacy = self.privacy.generation.load(Ordering::Acquire);
        // Refuse unauthorized submissions locally, before opening an office session.
        // Recheck after dial at the guarded write below.
        if !scope.admits(self, &target.public, proof.as_ref()) {
            return Err(NodeError::Session(SessionError::Transport(
                TransportError::AdmissionDenied,
            )));
        }
        let sealed = seal(&self.identity, &target.public, self.expiry_now(), payload)?;
        let request = relay_call::submit(&target.public, &sealed);
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(8);
        for relay in offices
            .into_iter()
            .filter_map(|office| self.call_delivery_office(target, office))
            .take(4)
        {
            let exchange = self.adaptive_control_timeout(&relay.public, async {
                let mut channel = self
                    .privacy_dial_interactive(relay.addr, &relay.public)
                    .await?;
                channel
                    .send_if(&request, |commit| {
                        // The roster may have changed while dialing the office.
                        let refreshed;
                        let current = if matches!(scope, RelayScope::LinkedView) {
                            refreshed = self
                                .roster
                                .lock()
                                .expect("roster lock")
                                .announcement(&target.public)
                                .cloned();
                            refreshed.as_ref()
                        } else {
                            proof.as_ref()
                        };
                        if self.privacy.generation.load(Ordering::Acquire) != privacy
                            || self.bridge_generation.load(Ordering::Acquire) != directory
                            || self.call_office_endpoint(target, Some(&relay)) != Some(relay.addr)
                            || !scope.admits(self, &target.public, current)
                            || !self.known_account_allowed(&target.public)
                        {
                            return Err(crate::transport::TransportError::AdmissionDenied);
                        }
                        authorized_write(authorize, &mut || {
                            let _consent = self.relay_calls.lock().expect("relay calls lock");
                            if !self.relay_calls_enabled.load(Ordering::Acquire)
                                || !self.post_office_send_enabled.load(Ordering::Acquire)
                                || !self.post_office_receive_enabled.load(Ordering::Acquire)
                                || self.privacy.generation.load(Ordering::Acquire) != privacy
                                || self.bridge_generation.load(Ordering::Acquire) != directory
                            {
                                return Err(crate::transport::TransportError::AdmissionDenied);
                            }
                            commit()
                        })
                    })
                    .await?;
                let ack = channel.recv().await?;
                if relay_call::accepted(&ack) {
                    Ok(true)
                } else if ack == relay_call::acknowledgement(false) {
                    Ok(false)
                } else {
                    Err(TransportError::Serialization(
                        "invalid live call relay response".into(),
                    ))
                }
            });
            let office_deadline =
                deadline.min(tokio::time::Instant::now() + std::time::Duration::from_secs(3));
            let outcome = tokio::time::timeout_at(office_deadline, exchange)
                .await
                .unwrap_or(None);
            match outcome {
                Some(Ok(true)) => return Ok(()),
                None | Some(Ok(false)) => {}
                Some(Err(TransportError::Io(error))) if super::unreachable(&error) => {}
                Some(Err(error)) => return Err(NodeError::Session(SessionError::Transport(error))),
            }
            if tokio::time::Instant::now() >= deadline {
                break;
            }
            authorize(&mut || Ok(()))?;
        }
        Err(NodeError::CallRouteUnavailable)
    }

    pub(in crate::node) async fn drain_relay_calls(
        &self,
        relay: &PeerRecord,
        directory: u64,
        privacy: u64,
    ) {
        let current = || {
            self.relay_call_participation()
                && self.bridge_directory_allowed()
                && self.relay_receive_allowed(&relay.public)
                && self.bridge_generation.load(Ordering::Acquire) == directory
                && self.privacy.generation.load(Ordering::Acquire) == privacy
        };
        let _ = self
            .adaptive_control_timeout(&relay.public, async {
                for _ in 0..8 {
                    if !current() {
                        return;
                    }
                    let Ok(mut channel) = self
                        .privacy_dial_interactive(relay.addr, &relay.public)
                        .await
                    else {
                        return;
                    };
                    if channel
                        .send_if(&relay_call::receive(), |commit| {
                            if current() {
                                commit()
                            } else {
                                Err(crate::transport::TransportError::AdmissionDenied)
                            }
                        })
                        .await
                        .is_err()
                    {
                        return;
                    }
                    let Ok(response) = channel.recv().await else {
                        return;
                    };
                    let Some(rows) = relay_call::received(&response) else {
                        return;
                    };
                    if rows.is_empty() {
                        return;
                    }
                    for (sender, sealed) in rows {
                        let _guard = self.privacy.gate.read().await;
                        if !channel.io_admitted() || !current() {
                            return;
                        }
                        self.accept_relay_call(&sender, &sealed, directory);
                    }
                }
            })
            .await;
    }

    fn accept_relay_call(&self, sender: &PublicIdentity, sealed: &[u8], directory: u64) {
        let proof = self
            .roster
            .lock()
            .expect("roster lock")
            .announcement(sender)
            .cloned();
        let Some(proof) = proof.filter(|p| !p.post_office && p.public() == *sender && p.verify())
        else {
            return;
        };
        if !self.account_allowed(sender, Some(&proof)) {
            return;
        }
        let now = self.expiry_now();
        let since = self
            .relay_calls
            .lock()
            .expect("relay calls lock")
            .receive_since_ms;
        let Some(body) = open(&self.identity, sender, sealed, since, now) else {
            return;
        };
        if !RelayScope::parse(&body.payload)
            .is_some_and(|scope| scope.admits(self, sender, Some(&proof)))
        {
            return;
        }
        let mut state = self.relay_calls.lock().expect("relay calls lock");
        if !self.relay_calls_enabled.load(Ordering::Acquire)
            || self.bridge_generation.load(Ordering::Acquire) != directory
        {
            return;
        }
        state.seen.retain(|_, until| *until > now);
        let key = (sender.ed25519_pub, body.nonce);
        if since != state.receive_since_ms
            || !self.post_office_send_enabled.load(Ordering::Acquire)
            || !self.post_office_receive_enabled.load(Ordering::Acquire)
            || state.seen.len() >= MAX_REPLAY_IDS
            || state.seen.contains_key(&key)
        {
            return;
        }
        if self
            .call_signal_incoming
            .send(ReceivedCallSignal {
                from: sender.user_id(),
                payload: body.payload,
            })
            .is_ok()
        {
            state.seen.insert(
                key,
                body.issued_ms.saturating_add(LIFETIME_MS + CLOCK_SKEW_MS),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::identity::account::Account;

    impl Node {
        // Exercise ordinary traffic on the requesting SDK while its media
        // relay is full. The third account never becomes a linked device.
        pub(crate) async fn check_linked_view_traffic(self: &std::sync::Arc<Self>) {
            use crate::node::test_support::{IndependentPeerRuntime, node_with_files};
            use tokio::net::TcpListener;
            let dir = tempfile::tempdir().unwrap();
            let outgoing = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let incoming = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = incoming.local_addr().unwrap();
            let (recipient, mut messages, mut files) = node_with_files(
                dir.path(),
                DeviceIdentity::generate(),
                Account::generate(),
                &self.signed_announce("viewer", outgoing.local_addr().unwrap().port()),
            );
            recipient.set_attachment_global_auto(true).unwrap();
            self.roster.lock().unwrap().update(
                &recipient.signed_announce("recipient", addr.port()),
                addr.ip(),
                &self.user_id(),
            );
            let mut source =
                IndependentPeerRuntime::start_multithreaded(self.clone(), outgoing).await;
            let mut sink =
                IndependentPeerRuntime::start_multithreaded(recipient.clone(), incoming).await;
            source.launch();
            sink.launch();
            let target = recipient.account_id();
            let bytes = vec![0x5a; 512 * 1024];
            let path = dir.path().join("payload.bin");
            std::fs::write(&path, &bytes).unwrap();
            let received = tokio::time::timeout(std::time::Duration::from_secs(30), async {
                let (chat, transfer) = tokio::join!(
                    self.send_to_account(&target, b"relay busy", None),
                    self.send_file_to_account(&target, &path, crate::file::FileKind::File)
                );
                chat.unwrap();
                let file = transfer.unwrap();
                std::fs::remove_file(path).unwrap();
                let message = messages.recv().await.unwrap();
                assert_eq!(message.from, self.user_id());
                assert_eq!(message.text, b"relay busy");
                assert_eq!(files.recv().await.unwrap().file_conv, file);
                while !recipient
                    .file_progress(file)
                    .unwrap()
                    .is_some_and(|p| p.done == p.total)
                {
                    recipient.pull_pending_files().await;
                    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                }
                let output = dir.path().join("received.bin");
                recipient.save_file(file, &output).unwrap();
                assert_eq!(std::fs::read(output).unwrap(), bytes);
            })
            .await;
            sink.stop().await;
            source.pause().await;
            received.expect("chat and file should arrive while TURN is occupied");
        }

        pub(crate) fn link_view_fixture_peer(&self, peer: &Self) {
            assert_eq!(self.account_id(), peer.account_id());
            let binding = peer
                .linked_devices()
                .into_iter()
                .find(|d| d.public == peer.identity.public())
                .unwrap();
            self.account_devices
                .lock()
                .unwrap()
                .insert(binding)
                .unwrap();
        }
    }

    #[test]
    fn distributed_track_requires_wrapped_key_protocol_on_both_routes() {
        let group = ConversationId::new([3; 32]);
        for (version, allowed) in [(1, false), (2, false), (3, true), (4, false)] {
            let payload = serde_json::to_vec(&serde_json::json!({
                "protocol": format!("group-voice-{version}"),
                "group": hex::encode(group.as_bytes()), "meeting": "room", "kind": "track",
            }))
            .unwrap();
            assert_eq!(
                matches!(RelayScope::parse(&payload), Some(RelayScope::Group(id)) if id == group),
                allowed
            );
            assert_eq!(meeting_negotiation(group, "room", &payload), allowed);
        }
    }

    #[test]
    fn sealed_call_binds_both_device_keys_scope_and_lifetime() {
        let a = DeviceIdentity::generate();
        let b = DeviceIdentity::generate();
        let other = DeviceIdentity::generate();
        let issued = 100_000;
        let mut sealed = seal(&a, &b.public(), issued, b"private SDP fingerprint").unwrap();
        assert!(!sealed.windows(7).any(|w| w == b"private"));
        for now in [issued - CLOCK_SKEW_MS, issued + CLOCK_SKEW_MS] {
            assert_eq!(
                open(&b, &a.public(), &sealed, 1, now).unwrap().payload,
                b"private SDP fingerprint"
            );
        }
        assert!(open(&other, &a.public(), &sealed, 1, issued).is_none());
        let spoofed = PublicIdentity {
            ed25519_pub: other.public().ed25519_pub,
            ..a.public()
        };
        assert!(open(&b, &spoofed, &sealed, 1, issued).is_none());
        assert!(open(&b, &a.public(), &sealed, 1, issued - CLOCK_SKEW_MS - 1).is_none());
        assert!(
            open(
                &b,
                &a.public(),
                &sealed,
                1,
                issued + LIFETIME_MS + CLOCK_SKEW_MS
            )
            .is_none()
        );
        let reenabled = issued - CLOCK_SKEW_MS;
        assert!(
            open(
                &b,
                &a.public(),
                &sealed,
                reenabled,
                reenabled + 2 * CLOCK_SKEW_MS + 1
            )
            .is_none(),
            "future-dated signal made under prior consent"
        );
        *sealed.last_mut().unwrap() ^= 1;
        assert!(open(&b, &a.public(), &sealed, 1, issued).is_none());
    }

    #[tokio::test]
    async fn member_carried_negotiation_requires_recipient_meeting_and_fresh_nonce() {
        let root = tempfile::tempdir().unwrap();
        let peer = DeviceIdentity::generate();
        let proof = Announce::new_with_account(&peer, &Account::generate(), "peer", 1);
        let (node, _, _) = crate::node::test_support::node_with_files(
            root.path(),
            DeviceIdentity::generate(),
            Account::generate(),
            &proof,
        );
        let group = node
            .create_channel("Meeting", vec![peer.public()])
            .await
            .unwrap();
        crate::node::test_support::settle_group_metadata(&node, group);
        let payload = serde_json::json!({"protocol":"group-voice-1","group":hex::encode(group.as_bytes()),"kind":"offer","meeting":"room"}).to_string();
        let outgoing = node
            .seal_group_voice_signal(group, "room", &peer.user_id(), payload.as_bytes())
            .unwrap();
        assert!(
            open(
                &peer,
                &node.identity.public(),
                &outgoing,
                0,
                node.expiry_now()
            )
            .is_some()
        );
        assert!(
            node.seal_group_voice_signal(group, "elsewhere", &peer.user_id(), payload.as_bytes())
                .is_err()
        );
        let received = seal(
            &peer,
            &node.identity.public(),
            node.expiry_now(),
            payload.as_bytes(),
        )
        .unwrap();
        assert!(
            node.open_group_voice_signal(group, "elsewhere", &peer.user_id(), &received)
                .is_err()
        );
        assert_eq!(
            node.open_group_voice_signal(group, "room", &peer.user_id(), &received)
                .unwrap(),
            payload.as_bytes()
        );
        assert!(
            node.open_group_voice_signal(group, "room", &peer.user_id(), &received)
                .is_err()
        );
    }

    #[tokio::test]
    async fn call_uses_the_authenticated_introducer_when_the_office_changes_preferred_address() {
        let temp = tempfile::tempdir().unwrap();
        let device = DeviceIdentity::generate();
        let proof = Announce::new_with_account(&device, &Account::generate(), "callee", 1);
        let (node, _, _) = crate::node::test_support::node_with_files(
            temp.path(),
            DeviceIdentity::generate(),
            Account::generate(),
            &proof,
        );
        node.set_bridge_discovery_enabled(true);
        node.set_relay_calls_enabled(true);
        node.settle_relay_call_clock_for_test();
        let current = node.bridge_generation.load(Ordering::Acquire);
        let introduced_at = SocketAddr::from(([127, 0, 0, 1], 47479));
        let mut target = node.routing_peer(&device.user_id()).unwrap();
        let mut introduction = target.routes[0].clone();
        introduction.source = RouteSource::PostOffice;
        introduction.addr = introduced_at;
        introduction.presence_expires_at =
            Some(Instant::now() + std::time::Duration::from_secs(10));
        target.routes = vec![introduction];
        let mut office = target.clone();
        office.public = DeviceIdentity::generate().public();
        office.post_office = true;
        office.addr = introduced_at;
        node.record_call_office(&office, true, Instant::now(), current);
        office.addr = SocketAddr::from(([127, 0, 0, 2], 47479));
        assert!(node.has_relay_call_route(&target));
        let selected = node
            .call_delivery_office(&target, office.clone())
            .expect("fresh authenticated return endpoint");
        assert_eq!(selected.addr, introduced_at);
        let mut unrelated = office.clone();
        unrelated.public = DeviceIdentity::generate().public();
        assert!(node.call_delivery_office(&target, unrelated).is_none());
        target.routes[0].presence_expires_at = Some(Instant::now());
        assert!(node.call_delivery_office(&target, office).is_none());
    }

    const VIEW_OFFER: &[u8] = br#"linked-view/1 {"type":"offer","id":"12345678-1234-4123-8123-123456789abc","sdp":"v=0\r\n"}"#;

    fn certify_view_peer(node: &Node, peer: &DeviceIdentity) {
        node.account_devices
            .lock()
            .unwrap()
            .insert(crate::node::account_devices::AccountDevice {
                public: peer.public(),
                certificate: node.account.certify(&peer.public().ed25519_pub),
            })
            .unwrap();
    }

    #[tokio::test]
    async fn linked_view_checks_the_noise_account_before_sending_an_offer() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let temp = tempfile::tempdir().unwrap();
        let account = Account::generate();
        let peer = DeviceIdentity::generate();
        let proof = Announce::new_with_account(&peer, &account, "peer", port);
        let switched = Announce::new_with_account(&peer, &Account::generate(), "peer", port);
        let (node, _, _) = crate::node::test_support::node_with_files(
            temp.path(),
            DeviceIdentity::generate(),
            account,
            &proof,
        );
        certify_view_peer(&node, &peer);
        // Leave exactly one common permit for the real linked-view dial.
        // Keep it contested across successful and rejected handshakes.
        let mut busy = Vec::new();
        for _ in 1..crate::node::session_pool::SHARED_TCP {
            busy.push(node.sessions.outbound().await.unwrap());
        }
        let payload = VIEW_OFFER;
        let uid = peer.user_id();
        for (presented, allowed) in [
            (Some(&proof), true),
            (None, false),
            (Some(&switched), false),
        ] {
            let exchange = async {
                let (stream, _) = listener.accept().await.unwrap();
                // Before answering Noise the offer still owns the last
                // common slot. Both chat paths and mailbox must fit now.
                let mut ordinary = Box::pin(node.sessions.outbound());
                assert!(futures_util::poll!(&mut ordinary).is_pending());
                drop(ordinary);
                let reserved = node.sessions.test_capacity_snapshot().0;
                let direct = node.sessions.live_outbound().await.unwrap();
                let relay = node.sessions.live_outbound().await.unwrap();
                let mailbox = node.sessions.mail_outbound().await.unwrap();
                let inbound = node.sessions.inbound().await.unwrap();
                assert_eq!(node.sessions.test_capacity_snapshot().0 + 4, reserved);
                drop((direct, relay, mailbox, inbound));
                assert_eq!(node.sessions.test_capacity_snapshot().0, reserved);
                let mut channel = crate::transport::SecureChannel::accept_with_presence(
                    stream,
                    &peer,
                    presented,
                    |_| true,
                )
                .await
                .unwrap();
                channel.recv().await
            };
            let (sent, received) =
                tokio::time::timeout(std::time::Duration::from_secs(10), async {
                    tokio::join!(node.send_call_signal(&uid, payload), exchange)
                })
                .await
                .unwrap();
            if allowed {
                sent.unwrap();
                assert_eq!(
                    super::super::CallSignal::decode(&received.unwrap())
                        .unwrap()
                        .payload,
                    payload
                );
            } else {
                assert!(sent.is_err());
                assert!(received.is_err());
            }
        }
    }

    #[tokio::test]
    async fn linked_view_rejects_a_sealed_offer_from_a_different_account_with_the_same_keys() {
        let temp = tempfile::tempdir().unwrap();
        let peer = DeviceIdentity::generate();
        let switched = Announce::new_with_account(&peer, &Account::generate(), "peer", 1);
        let (node, _, _) = crate::node::test_support::node_with_files(
            temp.path(),
            DeviceIdentity::generate(),
            Account::generate(),
            &switched,
        );
        certify_view_peer(&node, &peer);
        assert!(node.certified_sibling(&peer.public()));
        assert_eq!(
            node.roster.lock().unwrap().announcement(&peer.public()),
            Some(&switched)
        );
        node.set_relay_calls_enabled(true);
        node.settle_relay_call_clock_for_test();
        let mut inbox = node.take_call_signal_receiver().unwrap();
        let payload = VIEW_OFFER;
        let sealed = seal(&peer, &node.identity.public(), node.expiry_now(), payload).unwrap();
        node.accept_relay_call(
            &peer.public(),
            &sealed,
            node.bridge_generation.load(Ordering::Acquire),
        );
        assert!(inbox.try_recv().is_err());
    }

    #[tokio::test]
    async fn linked_view_requires_an_admitted_full_key_and_deduplicates_office_delivery() {
        let temp = tempfile::tempdir().unwrap();
        let account = Account::generate();
        let peer = DeviceIdentity::generate();
        let proof = Announce::new_with_account(&peer, &account, "other PC", 1);
        let (node, _, _) = crate::node::test_support::node_with_files(
            temp.path(),
            DeviceIdentity::generate(),
            account,
            &proof,
        );
        let payload = VIEW_OFFER;
        for (kind, field, value, accepted) in [
            ("offer", "monitor", 7, true),
            ("offer", "monitor", 8, false),
            ("answer", "monitor", 0, false),
            ("offer", "monitors", 2, false),
            ("answer", "monitors", 2, true),
            ("answer", "monitors", 0, false),
        ] {
            let frame = format!(
                r#"linked-view/1 {{"type":"{kind}","id":"12345678-1234-4123-8123-123456789abc","sdp":"x","{field}":{value}}}"#
            );
            assert_eq!(RelayScope::parse(frame.as_bytes()).is_some(), accepted);
        }
        for (kind, minutes, accepted) in [
            ("offer", 60, false),
            ("answer", 60, true),
            ("answer", 0, true),
            ("answer", 1, false),
        ] {
            let frame = format!(
                r#"linked-view/1 {{"type":"{kind}","id":"12345678-1234-4123-8123-123456789abc","sdp":"x","visitMinutes":{minutes}}}"#
            );
            assert_eq!(RelayScope::parse(frame.as_bytes()).is_some(), accepted);
        }
        assert!(RelayScope::parse(br#"linked-view/1 {"type":"offer"}"#).is_none());
        assert!(RelayScope::parse(br#"linked-view/1 {"type":"interrupted","id":"12345678-1234-4123-8123-123456789abc"}"#).is_some());
        assert!(RelayScope::parse(br#"linked-view/1 {"type":"interrupted","id":"12345678-1234-4123-8123-123456789abc","sdp":"x"}"#).is_none());
        let scope = RelayScope::parse(payload).unwrap();
        assert!(!scope.admits(&node, &peer.public(), Some(&proof)));
        certify_view_peer(&node, &peer);
        let mut changed = peer.public();
        changed.x25519_pub[0] ^= 1;
        assert!(!scope.admits(&node, &changed, Some(&proof)));
        assert!(scope.admits(&node, &peer.public(), Some(&proof)));
        assert!(!scope.admits(&node, &peer.public(), None));
        let switched = Announce::new_with_account(&peer, &Account::generate(), "other account", 1);
        assert!(switched.verify());
        assert!(!scope.admits(&node, &peer.public(), Some(&switched)));
        node.set_relay_calls_enabled(true);
        let generation = node.bridge_generation.load(Ordering::Acquire);
        let mut inbox = node.take_call_signal_receiver().unwrap();
        node.settle_relay_call_clock_for_test();
        let sealed = seal(&peer, &node.identity.public(), node.expiry_now(), payload).unwrap();
        for _ in 0..2 {
            node.accept_relay_call(&peer.public(), &sealed, generation);
        }
        let received = inbox.try_recv().unwrap();
        assert_eq!(received.from, peer.user_id());
        assert_eq!(received.payload, payload);
        assert!(inbox.try_recv().is_err());
    }

    #[tokio::test]
    async fn duplicate_call_surfaces_once_and_unknown_sender_cannot_ring() {
        let temp = tempfile::tempdir().unwrap();
        let a = DeviceIdentity::generate();
        let outsider = DeviceIdentity::generate();
        let proof = Announce::new_with_account(&a, &Account::generate(), "sender", 1);
        let (node, _, _) = crate::node::test_support::node_with_files(
            temp.path(),
            DeviceIdentity::generate(),
            Account::generate(),
            &proof,
        );
        node.set_relay_calls_enabled(true);
        let generation = node.bridge_generation.load(Ordering::Acquire);
        let mut inbox = node.take_call_signal_receiver().unwrap();
        node.settle_relay_call_clock_for_test();
        for id in [&outsider, &a] {
            let sealed = seal(
                id,
                &node.identity.public(),
                node.expiry_now(),
                br#"{"kind":"offer"}"#,
            )
            .unwrap();
            node.accept_relay_call(&id.public(), &sealed, generation);
            node.accept_relay_call(&id.public(), &sealed, generation);
        }
        assert_eq!(inbox.try_recv().unwrap().from, a.user_id());
        assert!(inbox.try_recv().is_err());
        let pending = seal(
            &a,
            &node.identity.public(),
            node.expiry_now(),
            br#"{"kind":"offer"}"#,
        )
        .unwrap();
        node.clear_bridge_introductions();
        let next = node.bridge_generation.load(Ordering::Acquire);
        node.accept_relay_call(&a.public(), &pending, next);
        assert!(
            inbox.try_recv().is_err(),
            "old offers must not survive withdrawal of directory consent"
        );
    }
}
