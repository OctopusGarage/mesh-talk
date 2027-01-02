//! Bounded inventory and opaque mailbox reconciliation between pinned relays.
//! The requester and responder both use the ordinary durable sync protocol;
//! neither handles plaintext messages or impersonates another relay.

use crate::eventlog::LogError;
use crate::eventlog::event::{ConversationId, Event, EventId};
use crate::eventlog::store::AppendOutcome;
use crate::eventlog::sync::SyncStore;
use crate::identity::device::{DeviceIdentity, PublicIdentity};
use crate::node::bridge_directory::{
    BridgeDirectory, FederatedPresence, FederatedPresenceSource, FederatedPresenceWithOrigin,
    VerifiedPresence,
};
use crate::node::session::request_round;
#[cfg(test)]
use crate::postoffice::gateway::GatewayProof;
use crate::postoffice::{FederatedMailbox, MAX_RELAY_AGE, PostOffice};
use crate::transport::{MAX_PLAINTEXT, SecureChannel};
use bincode::Options;
use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;

mod indexed;
pub use indexed::{
    FederationConnection, IndexedRelayEndpoint, IndexedRelayError, IndexedRelayTrust,
};

const REQUEST_V4: &[u8] = b"MTFI4Q";
const PRESENCE_ORIGIN_FRAME: &[u8] = b"MTFP3D";
const REQUEST: &[u8] = b"MTFI1Q";
const REQUEST_V3: &[u8] = b"MTFI3Q";
const REQUEST_V2: &[u8] = b"MTFI2Q";
const RESPONSE: &[u8] = b"MTFI1R";
const IDS_PER_PAGE: usize = 512;
const MAX_PAGES: usize = 256;
const ROUND_TIMEOUT: Duration = Duration::from_secs(30);
/// Maximum mailbox work in one bounded exchange; a full batch schedules continuation.
pub const MAX_MAILBOXES_PER_EXCHANGE: usize = 16;
const ROUTED_PRESENCE_FRAME: &[u8] = b"MTFP2D";
const PRESENCE_FRAME: &[u8] = b"MTFP1D";
const PRESENCE_PER_PAGE: usize = 16;

/// Arrival hints belong to one bounded inventory exchange. Unknown mailboxes
/// stay in memory until a valid event establishes durable custody.
pub(crate) struct FederationStore {
    store: Arc<Mutex<PostOffice>>,
    arrivals: HashMap<ConversationId, u64>,
}

impl FederationStore {
    fn new(store: &Arc<Mutex<PostOffice>>, inventory: Vec<FederatedMailbox>) -> Self {
        let mut arrivals = HashMap::with_capacity(inventory.len());
        for entry in inventory {
            arrivals
                .entry(entry.id)
                .and_modify(|seen: &mut u64| *seen = (*seen).min(entry.first_seen_secs))
                .or_insert(entry.first_seen_secs);
        }
        Self {
            store: Arc::clone(store),
            arrivals,
        }
    }
}

impl SyncStore for FederationStore {
    fn requires_channel_v5(&self, conversation: &ConversationId) -> Result<bool, LogError> {
        self.store
            .lock()
            .expect("post office lock not poisoned")
            .requires_channel_v5(conversation)
    }
    fn requires_channel_v2(&self, conversation: &ConversationId) -> Result<bool, LogError> {
        self.store
            .lock()
            .expect("post office lock not poisoned")
            .requires_channel_v2(conversation)
    }

    fn requires_channel_v3(&self, conversation: &ConversationId) -> Result<bool, LogError> {
        self.store
            .lock()
            .expect("post office lock not poisoned")
            .requires_channel_v3(conversation)
    }

    fn requires_channel_v4(&self, conversation: &ConversationId) -> Result<bool, LogError> {
        self.store
            .lock()
            .expect("post office lock not poisoned")
            .requires_channel_v4(conversation)
    }

    fn fingerprint_and_len(
        &self,
        conversation: &ConversationId,
    ) -> Result<([u8; 32], usize), LogError> {
        self.store
            .lock()
            .expect("post office lock not poisoned")
            .fingerprint_and_len(conversation)
    }

    fn durable_have(&self, conversation: &ConversationId, id: &EventId) -> Result<bool, LogError> {
        self.store
            .lock()
            .expect("post office lock not poisoned")
            .durable_have(conversation, id)
    }

    fn event_ids(&self, conversation: &ConversationId) -> Result<Vec<EventId>, LogError> {
        self.store
            .lock()
            .expect("post office lock not poisoned")
            .event_ids(conversation)
    }

    fn events_excluding(
        &self,
        conversation: &ConversationId,
        have: &HashSet<EventId>,
    ) -> Result<Vec<Event>, LogError> {
        self.store
            .lock()
            .expect("post office lock not poisoned")
            .events_excluding(conversation, have)
    }

    fn events_excluding_bounded(
        &self,
        conversation: &ConversationId,
        have: &HashSet<EventId>,
        event_budget: usize,
        max_frames: usize,
    ) -> Result<Vec<Event>, LogError> {
        self.store
            .lock()
            .expect("post office lock not poisoned")
            .events_excluding_bounded(conversation, have, event_budget, max_frames)
    }

    fn ingest(&mut self, event: Event) -> Result<AppendOutcome, LogError> {
        let mut office = self.store.lock().expect("post office lock not poisoned");
        if office.opaque_only && !crate::postoffice::opaque::envelope_shape(&event) {
            return Err(LogError::AdmissionRejected(
                "post office requires an opaque envelope".into(),
            ));
        }
        let origin = self.arrivals.get(&event.conversation_id).copied();
        let now = SystemTime::now();
        if let Some(first_seen_secs) = origin
            && office
                .first_seen
                .get(&event.conversation_id)
                .is_some_and(|&prior| first_seen_secs < prior)
        {
            // Another session may have established custody after this inventory
            // arrived. Correct that existing clock even for a duplicate event.
            office.adopt_federated_arrivals(
                &[FederatedMailbox {
                    id: event.conversation_id,
                    digest: [0; 32],
                    first_seen_secs,
                }],
                now,
            )?;
        }
        office.record_at_with_arrival(event, now, origin)
    }
}

#[derive(Clone, Default)]
pub struct FederationDirectory(Arc<Mutex<BridgeDirectory>>);

impl FederationDirectory {
    pub fn new() -> Self {
        Self::default()
    }

    #[cfg(test)]
    pub(crate) fn with_gateway(gateway: Arc<Mutex<Option<GatewayProof>>>) -> Self {
        Self(Arc::new(Mutex::new(BridgeDirectory::with_gateway(gateway))))
    }

    pub fn set_office_public(&self, public: PublicIdentity) {
        self.0
            .lock()
            .expect("directory lock not poisoned")
            .set_office_public(public);
    }
    pub fn set_office_name(&self, name: &str) {
        self.0
            .lock()
            .expect("directory lock not poisoned")
            .set_office_name(name);
    }

    pub fn subscribe_changes(&self) -> tokio::sync::watch::Receiver<u64> {
        self.0
            .lock()
            .expect("directory lock not poisoned")
            .subscribe_changes()
    }

    /// Authenticated relay that supplied every change in this watch interval.
    pub fn sole_import_source(&self, before: u64, through: u64) -> Option<PublicIdentity> {
        self.0
            .lock()
            .expect("directory lock not poisoned")
            .sole_import_source(before, through)
    }

    /// Directory-only registration by a certified HTTPS client. Reuse federated
    /// expiry semantics so a bridge cannot refresh a captured registration.
    pub fn register_phone(
        &self,
        announce: crate::discovery::Announce,
        expires: u64,
        target: &str,
        account: Option<&str>,
    ) -> Option<FederatedPresence> {
        self.register_phone_page(announce, expires, target, account, None)
            .0
    }

    /// The same authenticated registration may request a bounded subset of
    /// opted-in public announcements. Matching never extends the origin lease.
    pub fn register_phone_page(
        &self,
        announce: crate::discovery::Announce,
        expires: u64,
        target: &str,
        account: Option<&str>,
        page: Option<(u64, &HashSet<String>)>,
    ) -> (Option<FederatedPresence>, Vec<FederatedPresence>) {
        let owner = announce
            .account_cert
            .as_ref()
            .map(|cert| hex::encode(cert.account_ed25519_pub));
        let now = unix_now();
        if expires <= now
            || expires > now.saturating_add(15)
            || !announce.valid_presence()
            || announce.post_office
            || announce.account_cert.is_none()
        {
            return (None, Vec::new());
        }
        let mut directory = self.0.lock().expect("directory lock not poisoned");
        directory.import_federated(
            &[FederatedPresence {
                announce,
                expires_at_secs: expires,
            }],
            now,
        );
        let live = directory.export_federated(Instant::now(), now);
        drop(directory);
        let peer = live
            .iter()
            .find(|p| {
                p.announce.user_id == target
                    || account.is_some_and(|id| p.announce.account_id().as_deref() == Some(id))
            })
            .cloned();
        let (Some(owner), Some((through, tags))) = (owner, page) else {
            return (peer, vec![]);
        };
        (peer, Self::matching_page(live, &owner, through, tags, now))
    }

    /// Only opt-in directory registrations cross this boundary. A routed peer
    /// retains its original deadline, including on a return through another site.
    pub fn public_announcements(&self) -> Vec<FederatedPresence> {
        let now = unix_now();
        let mut peers = self
            .0
            .lock()
            .expect("directory lock not poisoned")
            .export_federated(Instant::now(), now);
        peers.retain(|p| {
            p.announce.account_cert.is_some()
                && !p.announce.post_office
                && p.expires_at_secs > now
                && p.expires_at_secs <= now.saturating_add(15)
        });
        peers
    }

    /// An HTTPS federation page is authenticated by the connector. It carries
    /// public discovery only, never a call route, gateway or origin assertion.
    pub fn merge_public_announcements(&self, peers: &[FederatedPresence]) -> bool {
        let now = unix_now();
        if peers.len() > 32
            || peers.iter().any(|p| {
                p.expires_at_secs > now.saturating_add(15)
                    || p.announce.account_cert.is_none()
                    || p.announce.post_office
                    || !p.announce.valid_presence()
            })
        {
            return false;
        }
        self.0
            .lock()
            .expect("directory lock not poisoned")
            .import_federated(peers, now);
        true
    }

    /// Read-only lookup. An upstream directory request must never register a
    /// phone, activate export or create a mailbox route on behalf of a viewer.
    pub fn participant_page(
        &self,
        owner: &str,
        through: u64,
        tags: &HashSet<String>,
    ) -> Vec<FederatedPresence> {
        let now = unix_now();
        let live = self
            .0
            .lock()
            .expect("directory lock not poisoned")
            .export_federated(Instant::now(), now);
        Self::matching_page(live, owner, through, tags, now)
    }

    fn matching_page(
        live: Vec<FederatedPresence>,
        owner: &str,
        through: u64,
        tags: &HashSet<String>,
        now: u64,
    ) -> Vec<FederatedPresence> {
        use mesh_talk_protocol::mailbox::browser::availability::{
            MAX_INTERESTS, availability_reference,
        };
        if tags.is_empty()
            || tags.len() > MAX_INTERESTS
            || through <= now
            || through > now.saturating_add(86400)
        {
            return vec![];
        }
        let mut found: HashMap<String, FederatedPresence> = HashMap::new();
        for proof in live {
            if proof.announce.post_office || proof.expires_at_secs > now + 15 {
                continue;
            }
            let Some(id) = proof.announce.account_id() else {
                continue;
            };
            if tags.contains(&availability_reference(owner, &id, through))
                && found
                    .get(&id)
                    .is_none_or(|prior| prior.expires_at_secs < proof.expires_at_secs)
            {
                found.insert(id, proof);
            }
        }
        // Leave room for the original request, primary peer and escaped bridge
        // envelope. Prefer the requested order at the caller when rendering.
        let mut bytes = 0;
        let mut peers: Vec<_> = found.into_values().collect();
        peers.sort_by(|a, b| a.announce.user_id.cmp(&b.announce.user_id));
        peers.retain(|proof| {
            let Ok(encoded) = serde_json::to_vec(proof) else {
                return false;
            };
            if bytes + encoded.len() > 64 * 1024 {
                return false;
            }
            bytes += encoded.len();
            true
        });
        peers
    }

    pub fn has_live_presence(&self) -> bool {
        self.0
            .lock()
            .expect("directory lock not poisoned")
            .has_live_presence(Instant::now(), unix_now())
    }

    pub(crate) fn shared(&self) -> Arc<Mutex<BridgeDirectory>> {
        Arc::clone(&self.0)
    }

    /// Network mode requires mutual membership before any inventory/presence.
    /// It never retries the legacy pin-only protocol on authorization failure.
    pub async fn sync_with_network_relay(
        &self,
        addr: SocketAddr,
        identity: &DeviceIdentity,
        expected: &PublicIdentity,
        store: &Arc<Mutex<PostOffice>>,
        network: &super::network::RelayNetwork,
    ) -> Result<usize, String> {
        tokio::time::timeout(ROUND_TIMEOUT, async {
            for request in [REQUEST_V4, REQUEST_V3, REQUEST_V2] {
                match sync_version(
                    addr,
                    identity,
                    expected,
                    store,
                    Some(&self.0),
                    request,
                    Some(network),
                )
                .await
                {
                    Err(error) if error == "unsupported federation version" => continue,
                    result => return result,
                }
            }
            Err("unsupported federation version".to_string())
        })
        .await
        .map_err(|_| "federation exchange deadline exceeded".to_string())?
    }

    pub async fn sync_with_relay(
        &self,
        addr: SocketAddr,
        identity: &DeviceIdentity,
        expected: &PublicIdentity,
        store: &Arc<Mutex<PostOffice>>,
    ) -> Result<usize, String> {
        sync_with_directory(addr, identity, expected, store, Some(&self.0)).await
    }
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn encode_presence_page(proofs: &[FederatedPresence], last: bool) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::from(PRESENCE_FRAME);
    bytes.push(u8::from(last));
    bytes.extend_from_slice(&bincode::serialize(proofs).map_err(|e| e.to_string())?);
    (bytes.len() <= MAX_PLAINTEXT)
        .then_some(bytes)
        .ok_or_else(|| "federation presence page is too large".into())
}

fn decode_presence_page(bytes: &[u8]) -> Result<(Vec<FederatedPresence>, bool), String> {
    let body = bytes
        .strip_prefix(PRESENCE_FRAME)
        .ok_or_else(|| "invalid federation presence frame".to_string())?;
    if bytes.len() > MAX_PLAINTEXT || body.is_empty() || body[0] > 1 {
        return Err("invalid federation presence page".into());
    }
    let proofs: Vec<FederatedPresence> = bincode::DefaultOptions::new()
        .with_fixint_encoding()
        .with_limit(MAX_PLAINTEXT as u64)
        .reject_trailing_bytes()
        .deserialize(&body[1..])
        .map_err(|e| e.to_string())?;
    if proofs.len() > PRESENCE_PER_PAGE {
        return Err("federation presence page exceeds bound".into());
    }
    Ok((proofs, body[0] == 1))
}

async fn send_frame<IO>(channel: &mut SecureChannel<IO>, bytes: &[u8]) -> Result<(), String>
where
    IO: AsyncRead + AsyncWrite + Unpin,
{
    tokio::time::timeout(ROUND_TIMEOUT, channel.send(bytes)).await
        .map_err(|_| "federation write deadline exceeded".to_string())?
        .map_err(|e| {
            if matches!(&e, crate::transport::TransportError::Io(io) if matches!(io.kind(),
                std::io::ErrorKind::BrokenPipe | std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::UnexpectedEof)) {
                "unsupported federation version".to_string()
            } else { e.to_string() }
        })
}

fn encode_origin_page(
    proofs: &[FederatedPresenceWithOrigin],
    last: bool,
) -> Result<Vec<u8>, String> {
    let mut bytes = PRESENCE_ORIGIN_FRAME.to_vec();
    bytes.push(u8::from(last));
    bytes.extend(bincode::serialize(proofs).map_err(|error| error.to_string())?);
    (bytes.len() <= MAX_PLAINTEXT)
        .then_some(bytes)
        .ok_or_else(|| "federation origin page is too large".into())
}

fn decode_origin_page(bytes: &[u8]) -> Result<(Vec<VerifiedPresence>, bool), String> {
    let body = bytes
        .strip_prefix(PRESENCE_ORIGIN_FRAME)
        .ok_or("invalid federation origin frame")?;
    if bytes.len() > MAX_PLAINTEXT || body.is_empty() || body[0] > 1 {
        return Err("invalid federation origin page".into());
    }
    let proofs: Vec<FederatedPresenceWithOrigin> = bincode::DefaultOptions::new()
        .with_fixint_encoding()
        .with_limit(MAX_PLAINTEXT as u64)
        .reject_trailing_bytes()
        .deserialize(&body[1..])
        .map_err(|error| error.to_string())?;
    let now = unix_now();
    if proofs.len() > PRESENCE_PER_PAGE
        || proofs.iter().any(|entry| {
            entry
                .origin_hops
                .is_some_and(|h| h > crate::node::bridge_directory::MAX_ORIGIN_HOPS)
        })
    {
        return Err("federation origin count exceeds bound".into());
    }
    Ok((
        proofs
            .into_iter()
            .map(|entry| entry.verify_origin(now))
            .collect(),
        body[0] == 1,
    ))
}

async fn send_presence_pages<IO>(
    channel: &mut SecureChannel<IO>,
    directory: Option<&Arc<Mutex<BridgeDirectory>>>,
    limit: usize,
    routed: bool,
    origins: bool,
) -> Result<(), String>
where
    IO: AsyncRead + AsyncWrite + Unpin,
{
    if origins {
        let mut proofs = directory
            .map(|directory| {
                directory
                    .lock()
                    .expect("directory lock not poisoned")
                    .export_with_origins(Instant::now(), unix_now())
            })
            .unwrap_or_default();
        proofs.truncate(limit);
        if proofs.is_empty() {
            send_frame(channel, &encode_origin_page(&[], true)?).await?;
        } else {
            let count = proofs.len().div_ceil(PRESENCE_PER_PAGE);
            for (index, page) in proofs.chunks(PRESENCE_PER_PAGE).enumerate() {
                send_frame(channel, &encode_origin_page(page, index + 1 == count)?).await?;
            }
        }
        return Ok(());
    }
    let mut proofs = directory
        .map(|directory| {
            directory
                .lock()
                .expect("directory lock not poisoned")
                .export_presence_sources(Instant::now(), unix_now())
        })
        .unwrap_or_default();
    proofs.truncate(limit);
    let encode = |entries: &[FederatedPresenceSource], last| {
        if routed {
            let mut bytes = Vec::from(ROUTED_PRESENCE_FRAME);
            bytes.push(u8::from(last));
            bytes.extend_from_slice(&bincode::serialize(entries).map_err(|e| e.to_string())?);
            (bytes.len() <= MAX_PLAINTEXT)
                .then_some(bytes)
                .ok_or_else(|| "federation presence page is too large".to_string())
        } else {
            let legacy: Vec<_> = entries.iter().map(|entry| entry.presence.clone()).collect();
            encode_presence_page(&legacy, last)
        }
    };
    let chunks = proofs.chunks(PRESENCE_PER_PAGE).collect::<Vec<_>>();
    if chunks.is_empty() {
        send_frame(channel, &encode(&[], true)?).await?;
    } else {
        for (index, chunk) in chunks.iter().enumerate() {
            send_frame(channel, &encode(chunk, index + 1 == chunks.len())?).await?;
        }
    }
    Ok(())
}

async fn receive_presence_pages<IO>(
    channel: &mut SecureChannel<IO>,
    directory: Option<&Arc<Mutex<BridgeDirectory>>>,
    limit: usize,
    routed: bool,
    origins: bool,
) -> Result<(), String>
where
    IO: AsyncRead + AsyncWrite + Unpin,
{
    if origins {
        let mut proofs = Vec::new();
        let mut complete = false;
        for _ in 0..limit.div_ceil(PRESENCE_PER_PAGE) {
            let bytes = tokio::time::timeout(ROUND_TIMEOUT, channel.recv())
                .await
                .map_err(|error| error.to_string())?
                .map_err(|error| error.to_string())?;
            let (page, last) = decode_origin_page(&bytes)?;
            proofs.extend(page);
            if proofs.len() > limit {
                return Err("federation origin count exceeds bound".into());
            }
            if last {
                complete = true;
                break;
            }
        }
        if !complete {
            return Err("incomplete federation origin presence".into());
        }
        if let Some(directory) = directory {
            directory
                .lock()
                .map_err(|error| error.to_string())?
                .import_from(channel.peer_identity(), |d| {
                    d.import_verified_origins(&proofs, unix_now())
                });
        }
        return Ok(());
    }
    let mut proofs = Vec::new();
    let mut complete = false;
    for _ in 0..limit.div_ceil(PRESENCE_PER_PAGE) {
        let bytes = tokio::time::timeout(ROUND_TIMEOUT, channel.recv())
            .await
            .map_err(|e| e.to_string())?
            .map_err(|e| e.to_string())?;
        let (page, last) = if routed {
            let body = bytes
                .strip_prefix(ROUTED_PRESENCE_FRAME)
                .ok_or_else(|| "invalid routed federation presence frame".to_string())?;
            if bytes.len() > MAX_PLAINTEXT || body.is_empty() || body[0] > 1 {
                return Err("invalid routed federation presence page".into());
            }
            let page: Vec<FederatedPresenceSource> = bincode::DefaultOptions::new()
                .with_fixint_encoding()
                .with_limit(MAX_PLAINTEXT as u64)
                .reject_trailing_bytes()
                .deserialize(&body[1..])
                .map_err(|e| e.to_string())?;
            if page.len() > PRESENCE_PER_PAGE
                || page.iter().any(|entry| {
                    entry
                        .origin_hops
                        .is_some_and(|h| h > crate::node::bridge_directory::MAX_ORIGIN_HOPS)
                })
            {
                return Err("invalid federation origin distance".into());
            }
            (page, body[0] == 1)
        } else {
            let (page, last) = decode_presence_page(&bytes)?;
            (
                page.into_iter()
                    .map(|presence| FederatedPresenceSource {
                        presence,
                        origin_hops: None,
                    })
                    .collect(),
                last,
            )
        };
        proofs.extend(page);
        if last {
            complete = true;
            break;
        }
    }
    if !complete {
        return Err("incomplete federation presence".into());
    }
    if let Some(directory) = directory {
        let mut directory = directory.lock().map_err(|e| e.to_string())?;
        directory.import_from(channel.peer_identity(), |directory| {
            if routed {
                directory.import_presence_sources(&proofs, unix_now());
            } else {
                let legacy: Vec<_> = proofs.into_iter().map(|entry| entry.presence).collect();
                directory.import_federated(&legacy, unix_now());
            }
        });
    }
    Ok(())
}

pub(crate) fn is_inventory_request(bytes: &[u8]) -> bool {
    bytes == REQUEST || bytes == REQUEST_V2 || bytes == REQUEST_V3 || bytes == REQUEST_V4
}

pub(crate) fn presence_limit(request: &[u8]) -> usize {
    if request == REQUEST_V2 || request == REQUEST_V3 || request == REQUEST_V4 {
        crate::node::bridge_directory::MAX_MEMBERS
    } else {
        crate::node::bridge_directory::LEGACY_MAX_MEMBERS
    }
}

fn encode_page(ids: &[FederatedMailbox], last: bool) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::from(RESPONSE);
    bytes.push(u8::from(last));
    bytes.extend_from_slice(&bincode::serialize(ids).map_err(|e| e.to_string())?);
    (bytes.len() <= MAX_PLAINTEXT)
        .then_some(bytes)
        .ok_or_else(|| "federation inventory page is too large".into())
}

fn decode_page(bytes: &[u8]) -> Result<(Vec<FederatedMailbox>, bool), String> {
    let body = bytes
        .strip_prefix(RESPONSE)
        .ok_or_else(|| "invalid federation inventory frame".to_string())?;
    if bytes.len() > MAX_PLAINTEXT || body.is_empty() || body[0] > 1 {
        return Err("invalid federation inventory page".into());
    }
    let ids: Vec<FederatedMailbox> = bincode::DefaultOptions::new()
        .with_fixint_encoding()
        .with_limit(MAX_PLAINTEXT as u64)
        .reject_trailing_bytes()
        .deserialize(&body[1..])
        .map_err(|e| e.to_string())?;
    let now = unix_now();
    if ids.len() > IDS_PER_PAGE
        || ids.iter().any(|entry| {
            !crate::postoffice::opaque::RelayMailbox::is_federated_id(&entry.id)
                || entry.first_seen_secs <= now.saturating_sub(MAX_RELAY_AGE.as_secs())
                || entry.first_seen_secs > now.saturating_add(300)
        })
    {
        return Err("invalid federation mailbox id".into());
    }
    Ok((ids, body[0] == 1))
}

async fn send_inventory_pages<IO>(
    channel: &mut SecureChannel<IO>,
    ids: &[FederatedMailbox],
) -> Result<(), String>
where
    IO: AsyncRead + AsyncWrite + Unpin,
{
    if ids.len() > IDS_PER_PAGE * MAX_PAGES {
        return Err("federation inventory exceeds configured bound".into());
    }
    let chunks = ids.chunks(IDS_PER_PAGE).collect::<Vec<_>>();
    if chunks.is_empty() {
        send_frame(channel, &encode_page(&[], true)?).await?;
    } else {
        for (index, chunk) in chunks.iter().enumerate() {
            send_frame(channel, &encode_page(chunk, index + 1 == chunks.len())?).await?;
        }
    }
    Ok(())
}

async fn receive_inventory_pages<IO>(
    channel: &mut SecureChannel<IO>,
) -> Result<Vec<FederatedMailbox>, String>
where
    IO: AsyncRead + AsyncWrite + Unpin,
{
    let mut entries = Vec::new();
    let mut complete = false;
    for page_number in 0..MAX_PAGES {
        let page = tokio::time::timeout(ROUND_TIMEOUT, channel.recv())
            .await
            .map_err(|e| e.to_string())?
            .map_err(|e| {
                if page_number == 0
                    && matches!(&e, crate::transport::TransportError::Io(io)
                    if matches!(io.kind(), std::io::ErrorKind::UnexpectedEof | std::io::ErrorKind::ConnectionReset))
                {
                    "unsupported federation version".to_string()
                } else {
                    e.to_string()
                }
            })?;
        let (remote, last) = decode_page(&page)?;
        entries.extend(remote);
        if last {
            complete = true;
            break;
        }
    }
    if !complete || entries.len() > IDS_PER_PAGE * MAX_PAGES {
        return Err("incomplete or oversized federation inventory".into());
    }
    Ok(entries)
}

pub(crate) async fn send_inventory<IO>(
    channel: &mut SecureChannel<IO>,
    store: &Arc<Mutex<PostOffice>>,
    directory: Option<&Arc<Mutex<BridgeDirectory>>>,
    request: &[u8],
) -> Result<FederationStore, String>
where
    IO: AsyncRead + AsyncWrite + Unpin,
{
    tokio::time::timeout(
        ROUND_TIMEOUT,
        send_inventory_inner(channel, store, directory, request),
    )
    .await
    .map_err(|_| "federation inventory deadline exceeded".to_string())?
}

async fn send_inventory_inner<IO>(
    channel: &mut SecureChannel<IO>,
    store: &Arc<Mutex<PostOffice>>,
    directory: Option<&Arc<Mutex<BridgeDirectory>>>,
    request: &[u8],
) -> Result<FederationStore, String>
where
    IO: AsyncRead + AsyncWrite + Unpin,
{
    let limit = presence_limit(request);
    let routed = request == REQUEST_V3 || request == REQUEST_V4;
    let origins = request == REQUEST_V4;
    receive_presence_pages(channel, directory, limit, routed, origins).await?;
    let remote = receive_inventory_pages(channel).await?;
    let mut local = {
        let mut office = store.lock().map_err(|e| e.to_string())?;
        office.prune_expired().map_err(|e| e.to_string())?;
        office
            .adopt_federated_arrivals(&remote, SystemTime::now())
            .map_err(|e| e.to_string())?;
        office.federated_inventory()
    };
    local.sort_by_key(|entry| *entry.id.as_bytes());
    send_inventory_pages(channel, &local).await?;
    send_presence_pages(channel, directory, limit, routed, origins).await?;
    Ok(FederationStore::new(store, remote))
}

/// Reconcile every federated mailbox held by either relay. The remote public
/// identity is pinned at the Noise handshake; a failed path leaves local data
/// durable for the next retry.
pub async fn sync_with_relay(
    addr: SocketAddr,
    identity: &DeviceIdentity,
    expected: &PublicIdentity,
    store: &Arc<Mutex<PostOffice>>,
) -> Result<usize, String> {
    sync_with_directory(addr, identity, expected, store, None).await
}

async fn sync_with_directory(
    addr: SocketAddr,
    identity: &DeviceIdentity,
    expected: &PublicIdentity,
    store: &Arc<Mutex<PostOffice>>,
    directory: Option<&Arc<Mutex<BridgeDirectory>>>,
) -> Result<usize, String> {
    tokio::time::timeout(ROUND_TIMEOUT, async {
        for request in [REQUEST_V4, REQUEST_V3, REQUEST_V2, REQUEST] {
            match sync_version(addr, identity, expected, store, directory, request, None).await {
                Ok(count) => return Ok(count),
                // Only a pre-response authenticated close negotiates a lower version.
                Err(error) if error == "unsupported federation version" => continue,
                Err(error) => return Err(error),
            }
        }
        Err("unsupported federation version".to_string())
    })
    .await
    .map_err(|_| "federation exchange deadline exceeded".to_string())?
}

async fn sync_version(
    addr: SocketAddr,
    identity: &DeviceIdentity,
    expected: &PublicIdentity,
    store: &Arc<Mutex<PostOffice>>,
    directory: Option<&Arc<Mutex<BridgeDirectory>>>,
    request: &[u8],
    network: Option<&super::network::RelayNetwork>,
) -> Result<usize, String> {
    let limit = presence_limit(request);
    let stream = tokio::time::timeout(ROUND_TIMEOUT, TcpStream::connect(addr))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())?;
    stream.set_nodelay(true).map_err(|e| e.to_string())?;
    let mut channel = tokio::time::timeout(
        ROUND_TIMEOUT,
        SecureChannel::connect(stream, identity, Some(expected)),
    )
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())?;
    if let Some(network) = network {
        network.connect(&mut channel).await?;
    }
    send_frame(&mut channel, request).await?;
    send_presence_pages(
        &mut channel,
        directory,
        limit,
        request == REQUEST_V3 || request == REQUEST_V4,
        request == REQUEST_V4,
    )
    .await?;
    let mut local = {
        let mut office = store.lock().map_err(|e| e.to_string())?;
        office.prune_expired().map_err(|e| e.to_string())?;
        office.federated_inventory()
    };
    local.sort_by_key(|entry| *entry.id.as_bytes());
    send_inventory_pages(&mut channel, &local).await?;
    let remote = receive_inventory_pages(&mut channel).await?;
    store
        .lock()
        .map_err(|e| e.to_string())?
        .adopt_federated_arrivals(&remote, SystemTime::now())
        .map_err(|e| e.to_string())?;
    receive_presence_pages(
        &mut channel,
        directory,
        limit,
        request == REQUEST_V3 || request == REQUEST_V4,
        request == REQUEST_V4,
    )
    .await?;
    let local_digests = local
        .iter()
        .map(|entry| (entry.id, entry.digest))
        .collect::<std::collections::HashMap<_, _>>();
    let remote_ids = remote.iter().map(|entry| entry.id).collect::<HashSet<_>>();
    let mut changed = HashSet::new();
    for entry in &remote {
        if local_digests.get(&entry.id) != Some(&entry.digest) {
            changed.insert(entry.id);
        }
    }
    changed.extend(
        local
            .iter()
            .filter(|entry| !remote_ids.contains(&entry.id))
            .map(|entry| entry.id),
    );
    let ids = store.lock().map_err(|e| e.to_string())?.federation_batch(
        expected,
        changed.into_iter().collect(),
        MAX_MAILBOXES_PER_EXCHANGE,
    );
    let session_store = Mutex::new(FederationStore::new(store, remote));
    for id in &ids {
        // Advance before awaiting: a timeout or malformed mailbox cannot pin
        // every later conversation behind the same failing first item.
        store
            .lock()
            .map_err(|e| e.to_string())?
            .advance_federation_cursor(expected, *id);
        tokio::time::timeout(
            ROUND_TIMEOUT,
            request_round(&mut channel, &session_store, *id),
        )
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| format!("{e:?}"))?;
    }
    Ok(ids.len())
}

#[cfg(test)]
mod tests;
