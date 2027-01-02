//! Bounded SQL federation over the existing authenticated relay protocol.
use super::*;
use crate::node::relay_call;
mod conditional;
mod live;
mod reusable;
use crate::{
    node::session::{
        RemoteHaveBudget, Served, request_round_budgeted, serve_one_budgeted,
        serve_wire_bytes_budgeted,
    },
    postoffice::{
        IndexedPostOffice,
        indexed::IndexedFederationStore,
        storage::{
            federation::{Direction, SessionLease, SessionOwner},
            role::inventory::view::InventoryView,
        },
    },
};
use conditional::{ConditionalState, ProofContext, REQUEST_V5};
pub use reusable::FederationConnection;
use reusable::{REQUEST_V6, ReuseState};

const CAPABILITY_RETRY: Duration = Duration::from_secs(60);
type PeerKey = ([u8; 32], [u8; 32]);
type CallRoutes = HashMap<PeerKey, (SocketAddr, Instant)>;

async fn connect_outbound(
    addr: SocketAddr,
    identity: &DeviceIdentity,
    expected: &PublicIdentity,
    network: Option<&super::super::network::RelayNetwork>,
) -> Result<SecureChannel<TcpStream>, IndexedRelayError> {
    let stream = TcpStream::connect(addr).await?;
    stream.set_nodelay(true)?;
    let mut channel = SecureChannel::connect(stream, identity, Some(expected)).await?;
    if let Some(network) = network {
        network.connect(&mut channel).await?;
    }
    Ok(channel)
}

fn inventory_presence_profile(request: &[u8]) -> (usize, bool, bool) {
    (
        presence_limit(request),
        request == REQUEST_V3 || request == REQUEST_V4,
        request == REQUEST_V4,
    )
}

/// Typed local failures survive negotiation and reach the runtime supervisor.
#[derive(Debug)]
pub enum IndexedRelayError {
    Store(LogError),
    Session(crate::node::session::SessionError),
    Transport(crate::transport::TransportError),
    PreparationPending,
    UnsupportedVersion,
    Protocol(String),
}
impl IndexedRelayError {
    /// Local availability/resource retries never negotiate an older protocol.
    pub fn is_local_retry(&self) -> bool {
        use crate::node::session::SessionError;
        matches!(
            self,
            Self::PreparationPending
                | Self::Store(
                    LogError::StaleCursor
                        | LogError::RelayCapacityUnavailable
                        | LogError::ConversationRetiring
                        | LogError::RelayMailboxUnavailable
                )
                | Self::Session(
                    SessionError::ResourceUnavailable
                        | SessionError::Store(
                            LogError::StaleCursor
                                | LogError::RelayCapacityUnavailable
                                | LogError::ConversationRetiring
                                | LogError::RelayMailboxUnavailable
                        )
                )
        )
    }
}
impl std::fmt::Display for IndexedRelayError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Store(e) => e.fmt(f),
            Self::Session(e) => e.fmt(f),
            Self::Transport(e) => e.fmt(f),
            Self::PreparationPending => f.write_str("federation inventory preparation pending"),
            Self::UnsupportedVersion => f.write_str("unsupported federation version"),
            Self::Protocol(e) => f.write_str(e),
        }
    }
}
impl std::error::Error for IndexedRelayError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Store(e) => Some(e),
            Self::Session(e) => Some(e),
            Self::Transport(e) => Some(e),
            _ => None,
        }
    }
}
impl From<LogError> for IndexedRelayError {
    fn from(e: LogError) -> Self {
        Self::Store(e)
    }
}
impl From<crate::node::session::SessionError> for IndexedRelayError {
    fn from(e: crate::node::session::SessionError) -> Self {
        Self::Session(e)
    }
}
impl From<crate::transport::TransportError> for IndexedRelayError {
    fn from(e: crate::transport::TransportError) -> Self {
        Self::Transport(e)
    }
}
impl From<std::io::Error> for IndexedRelayError {
    fn from(e: std::io::Error) -> Self {
        Self::Transport(crate::transport::TransportError::Io(e))
    }
}
// The legacy wire helpers return strings. This conversion is used only for their
// protocol/transport outcomes, never for a local store or session failure.
impl From<String> for IndexedRelayError {
    fn from(e: String) -> Self {
        if e == "unsupported federation version" {
            Self::UnsupportedVersion
        } else {
            Self::Protocol(e)
        }
    }
}
impl From<&str> for IndexedRelayError {
    fn from(e: &str) -> Self {
        e.to_string().into()
    }
}

#[derive(Clone)]
pub enum IndexedRelayTrust {
    Pinned(Arc<HashSet<String>>),
    Network(super::super::network::RelayNetwork),
}
/// One shared endpoint per dedicated runtime. Clones retain the same profile,
/// directory and process-wide Have gate; they never open another connection.
#[derive(Clone)]
pub struct IndexedRelayEndpoint {
    office: IndexedPostOffice,
    drive: Option<Arc<crate::postoffice::drive::Service>>,
    conference: Option<Arc<crate::postoffice::conference::Service>>,
    lan_listener: Option<crate::lan_https::OfficeListener>,
    turn_issuer: Option<Arc<crate::postoffice::turn::Issuer>>,
    directory: Option<FederationDirectory>,
    trust: Option<IndexedRelayTrust>,
    budget: RemoteHaveBudget,
    live_permits: Arc<tokio::sync::Semaphore>,
    live_routes: Arc<Mutex<live::path::Routes>>,
    watch_permits: Arc<tokio::sync::Semaphore>,
    call_routes: Arc<Mutex<CallRoutes>>,
    call_forwards: Arc<tokio::sync::Semaphore>,
    conditional: Arc<ConditionalState>,
    reuse: Arc<ReuseState>,
}
impl IndexedRelayEndpoint {
    pub fn with_drive_config(mut self, path: &std::path::Path) -> std::io::Result<Self> {
        self.drive = Some(Arc::new(crate::postoffice::drive::Service::load(path)?));
        Ok(self)
    }
    pub fn with_conference_config(mut self, path: &std::path::Path) -> std::io::Result<Self> {
        self.conference = Some(Arc::new(crate::postoffice::conference::Service::load(
            path,
        )?));
        Ok(self)
    }

    pub fn with_lan_listener(mut self, listener: Option<crate::lan_https::OfficeListener>) -> Self {
        self.lan_listener = listener;
        self
    }

    pub fn turn_issuer(&self) -> Option<Arc<crate::postoffice::TurnIssuer>> {
        self.turn_issuer.clone()
    }

    pub fn with_turn_issuer(mut self, path: &std::path::Path) -> std::io::Result<Self> {
        self.turn_issuer = Some(Arc::new(crate::postoffice::turn::Issuer::load(path)?));
        Ok(self)
    }

    pub fn new(
        office: IndexedPostOffice,
        directory: Option<FederationDirectory>,
        trust: Option<IndexedRelayTrust>,
    ) -> Self {
        Self {
            office,
            drive: None,
            conference: None,
            lan_listener: None,
            turn_issuer: None,
            directory,
            trust,
            budget: RemoteHaveBudget::default(),
            live_permits: Arc::new(tokio::sync::Semaphore::new(2)),
            live_routes: Default::default(),
            watch_permits: Arc::new(tokio::sync::Semaphore::new(64)),
            call_routes: Default::default(),
            call_forwards: Arc::new(tokio::sync::Semaphore::new(8)),
            conditional: Arc::new(ConditionalState::default()),
            reuse: Arc::new(ReuseState::default()),
        }
    }
    /// Compatibility edge for existing SDK callers. Runtime uses checked methods.
    pub async fn sync_with_relay(
        &self,
        addr: SocketAddr,
        identity: &DeviceIdentity,
        expected: &PublicIdentity,
    ) -> Result<usize, String> {
        self.sync_with_relay_checked(addr, identity, expected)
            .await
            .map_err(|e| e.to_string())
    }
    pub async fn serve_connection<IO: AsyncRead + AsyncWrite + Unpin + Send>(
        &self,
        channel: SecureChannel<IO>,
        origin_signer: Option<&DeviceIdentity>,
    ) -> Result<(), String> {
        self.serve_connection_checked(channel, origin_signer)
            .await
            .map_err(|e| e.to_string())
    }
    fn directory(&self) -> Option<&Arc<Mutex<BridgeDirectory>>> {
        self.directory.as_ref().map(|d| &d.0)
    }
    fn prepared(&self) -> Result<(), IndexedRelayError> {
        let now = unix_now();
        self.office
            .state
            .request_preparation_at(now)
            .map_err(IndexedRelayError::from)?;
        if !self
            .office
            .state
            .preparation_ready_at(now)
            .map_err(IndexedRelayError::from)?
        {
            return Err(IndexedRelayError::PreparationPending);
        }
        Ok(())
    }
    /// Preparation is demanded outside the connection lifetime. A miss schedules
    /// bounded worker work; this function never hashes a whole mailbox inline.
    pub async fn sync_with_relay_checked(
        &self,
        addr: SocketAddr,
        identity: &DeviceIdentity,
        expected: &PublicIdentity,
    ) -> Result<usize, IndexedRelayError> {
        self.prepared()?;
        let started = Instant::now();
        let result = tokio::time::timeout(
            ROUND_TIMEOUT,
            self.sync_versions(addr, identity, expected, started),
        )
        .await
        .map_err(|_| "federation exchange deadline exceeded".to_string())?;
        if result.is_ok() {
            self.note_call_route(expected, addr);
        }
        result
    }

    fn note_call_route(&self, office: &PublicIdentity, addr: SocketAddr) {
        let now = Instant::now();
        let key = (office.ed25519_pub, office.x25519_pub);
        self.live_routes
            .lock()
            .expect("live routes")
            .verified(key, addr);
        let mut routes = self.call_routes.lock().expect("call route lock");
        if routes.len() >= 256 {
            routes.retain(|_, (_, until)| *until > now);
        }
        if routes.len() < 256 || routes.contains_key(&key) {
            routes.insert(key, (addr, now + Duration::from_secs(300)));
        }
    }

    async fn forward_call(
        &self,
        identity: Option<&DeviceIdentity>,
        office: &PublicIdentity,
        bytes: &[u8],
    ) -> bool {
        let Some(identity) = identity else {
            return false;
        };
        let Ok(_permit) = self.call_forwards.try_acquire() else {
            return false;
        };
        let route = self
            .call_routes
            .lock()
            .expect("call route lock")
            .get(&(office.ed25519_pub, office.x25519_pub))
            .copied();
        let Some((addr, until)) = route else {
            return false;
        };
        if until <= Instant::now()
            || !matches!(&self.trust, Some(IndexedRelayTrust::Network(_)))
                && !matches!(&self.trust, Some(IndexedRelayTrust::Pinned(pins)) if pins.contains(&office.user_id()))
        {
            return false;
        }
        tokio::time::timeout(Duration::from_secs(3), async {
            let mut outbound = connect_outbound(addr, identity, office, self.network()).await?;
            outbound.send(bytes).await?;
            Ok::<_, IndexedRelayError>(relay_call::accepted(&outbound.recv().await?))
        })
        .await
        .is_ok_and(|r| r.unwrap_or(false))
    }

    fn network(&self) -> Option<&super::super::network::RelayNetwork> {
        match &self.trust {
            Some(IndexedRelayTrust::Network(network)) => Some(network),
            _ => None,
        }
    }

    async fn sync_versions(
        &self,
        addr: SocketAddr,
        identity: &DeviceIdentity,
        expected: &PublicIdentity,
        started: Instant,
    ) -> Result<usize, IndexedRelayError> {
        let network = self.network();
        let modern = self.conditional.probe_version(expected);
        let versions: &[&[u8]] = match (network.is_some(), modern) {
            (true, true) => &[REQUEST_V5, REQUEST_V4, REQUEST_V3, REQUEST_V2],
            (true, false) => &[REQUEST_V4, REQUEST_V3, REQUEST_V2],
            (false, true) => &[REQUEST_V5, REQUEST_V4, REQUEST_V3, REQUEST_V2, REQUEST],
            (false, false) => &[REQUEST_V4, REQUEST_V3, REQUEST_V2, REQUEST],
        };
        for request in versions {
            match self
                .sync_version(addr, identity, expected, request, network, started)
                .await
            {
                Err(IndexedRelayError::UnsupportedVersion) => {
                    if *request == REQUEST_V5 {
                        self.conditional.unsupported(expected);
                    }
                    continue;
                }
                result => return result,
            }
        }
        Err("unsupported federation version".into())
    }
    async fn sync_version(
        &self,
        addr: SocketAddr,
        identity: &DeviceIdentity,
        expected: &PublicIdentity,
        request: &[u8],
        network: Option<&super::super::network::RelayNetwork>,
        started: Instant,
    ) -> Result<usize, IndexedRelayError> {
        if request == REQUEST_V5 {
            return self
                .sync_conditional(addr, identity, expected, network, started)
                .await;
        }
        let owner = self.begin_outbound(started)?;
        let mut channel = connect_outbound(addr, identity, expected, network).await?;
        send_frame(&mut channel, request).await?;
        self.sync_inventory_on(&mut channel, expected, request, owner, None, None)
            .await
    }
    fn begin_outbound(&self, started: Instant) -> Result<SessionOwner, IndexedRelayError> {
        SessionOwner::begin(
            self.office.state.profile().clone(),
            Direction::Outbound,
            unix_now(),
            started,
        )
        .map_err(IndexedRelayError::from)
    }

    async fn sync_inventory_on<IO: AsyncRead + AsyncWrite + Unpin + Send>(
        &self,
        channel: &mut SecureChannel<IO>,
        expected: &PublicIdentity,
        request: &[u8],
        owner: SessionOwner,
        conditional: Option<&ProofContext>,
        mut budget: Option<&mut reusable::MailboxBudget>,
    ) -> Result<usize, IndexedRelayError> {
        let lease = owner.lease();
        let (limit, routed, origins) = inventory_presence_profile(request);
        send_presence_pages(channel, self.directory(), limit, routed, origins).await?;
        let view = self
            .office
            .state
            .inventory_view_at(unix_now())
            .map_err(IndexedRelayError::from)?;
        let appended = self
            .send_selected_inventory(channel, &lease, &view, conditional)
            .await?;
        receive_selected_inventory(channel, &lease, conditional)
            .await
            .map_err(|error| {
                if conditional.is_some() && matches!(error, IndexedRelayError::UnsupportedVersion) {
                    IndexedRelayError::Protocol(
                        "conditional federation closed after negotiation".into(),
                    )
                } else {
                    error
                }
            })?;
        let retiring = self.correct_origins(&lease).await?;
        receive_presence_pages(channel, self.directory(), limit, routed, origins).await?;
        self.office
            .state
            .begin_inventory_mismatch_at(
                &view,
                &lease,
                self.office.state.federation_cursor(expected).as_ref(),
                unix_now(),
            )
            .map_err(IndexedRelayError::from)?;
        let mut ids = Vec::with_capacity(MAX_MAILBOXES_PER_EXCHANGE);
        loop {
            let step = self
                .office
                .state
                .inventory_mismatch_step_at(
                    &view,
                    &lease,
                    512,
                    MAX_MAILBOXES_PER_EXCHANGE - ids.len(),
                    unix_now(),
                )
                .map_err(IndexedRelayError::from)?;
            ids.extend(step.ids);
            if step.done || ids.len() == MAX_MAILBOXES_PER_EXCHANGE {
                break;
            }
            // A raw empty bounded slice is progress, never convergence. Yield so
            // the absolute exchange deadline/cancellation can interrupt a scan.
            tokio::task::yield_now().await;
        }
        // The local inventory omits a retiring mailbox. The same key in
        // the peer's inventory is a real mismatch, but requesting it would
        // abort the entire session. Keep it in the comparison budget and
        // out of this round's requests. Normal refresh retries after cleanup.
        let equal = ids.is_empty() && !appended;
        let full = ids.len() == MAX_MAILBOXES_PER_EXCHANGE;
        if let Some(id) = retiring {
            ids.retain(|candidate| *candidate != id);
        }
        let store = Mutex::new(IndexedFederationStore::new(&self.office, lease));
        let expedited = self
            .office
            .state
            .prioritize_local_arrival(expected, &mut ids);
        let mut completed = 0;
        let mut slowest = Duration::ZERO;
        for (index, id) in ids.iter().enumerate() {
            let started = tokio::time::Instant::now();
            // Always try one mailbox. Before moving the fair cursor again,
            // allow one observed mailbox cost for work and one for END/ACK.
            if let Some(batch) = budget.as_deref_mut()
                && index != 0
                && batch.deadline.saturating_duration_since(started) <= slowest * 2
            {
                batch.deferred = true;
                break;
            }
            if index != 0 || !expedited {
                self.office.state.advance_federation_cursor(expected, *id);
            }
            request_round_budgeted(channel, &store, *id, &self.budget)
                .await
                .map_err(IndexedRelayError::from)?;
            completed += 1;
            slowest = slowest.max(started.elapsed());
        }
        if let Some(proof) = conditional {
            self.finish_conditional_client(channel, proof, equal)
                .await?;
        }
        // Preserve the existing paced continuation for a full selection
        // even when one key was skipped. A historical digest also needs it.
        if let Some(batch) = budget {
            batch.deferred |= appended || (full && completed < MAX_MAILBOXES_PER_EXCHANGE);
        }
        // `owner` remains live through every round and transport await. A cloned
        // store/view/lease cannot extend this authority after return/cancellation.
        drop(owner);
        Ok(completed)
    }
    async fn correct_origins(
        &self,
        lease: &SessionLease,
    ) -> Result<Option<ConversationId>, IndexedRelayError> {
        let mut after = None;
        let mut retiring = None;
        loop {
            let step = self
                .office
                .state
                .correct_known_origins_at(lease, after.as_ref(), 512, unix_now())
                .map_err(IndexedRelayError::from)?;
            log::trace!("relay origin correction examined {} keys", step.examined);
            retiring = step.retiring.or(retiring);
            after = step.after;
            if after.is_none() {
                return Ok(retiring);
            }
            tokio::task::yield_now().await;
        }
    }
    /// Returns whether the full inventory used a pre-append digest.
    async fn send_selected_inventory<IO: AsyncRead + AsyncWrite + Unpin + Send>(
        &self,
        channel: &mut SecureChannel<IO>,
        lease: &SessionLease,
        view: &InventoryView,
        proof: Option<&ProofContext>,
    ) -> Result<bool, IndexedRelayError> {
        if let Some(proof) = proof
            && let Some(ids) = &proof.subset
        {
            if !self.can_stage_subset(proof, ids)? {
                return Err(LogError::StaleCursor.into());
            }
            let entries =
                self.office
                    .state
                    .selected_inventory_subset_at(view, lease, ids, unix_now())?;
            send_frame(channel, &encode_page(&entries, true)?).await?;
            return Ok(false);
        }
        self.send_inventory(channel, lease, view).await
    }
    /// Two bounded emitted page buffers at most. Raw empty/nonfederated slices
    /// are coalesced before frame accounting. One bounded lookahead determines
    /// terminality even at the exact 256-frame ceiling.
    async fn send_inventory<IO: AsyncRead + AsyncWrite + Unpin + Send>(
        &self,
        channel: &mut SecureChannel<IO>,
        lease: &SessionLease,
        view: &InventoryView,
    ) -> Result<bool, IndexedRelayError> {
        let mut after = None;
        let mut appended = false;
        let mut done = false;
        let mut frame = Vec::with_capacity(IDS_PER_PAGE);
        loop {
            while frame.len() < IDS_PER_PAGE && !done {
                let page = self
                    .office
                    .state
                    .selected_inventory_page_at(
                        view,
                        lease,
                        after.as_ref(),
                        IDS_PER_PAGE - frame.len(),
                        unix_now(),
                    )
                    .map_err(IndexedRelayError::from)?;
                log::trace!("relay inventory examined {} keys", page.examined);
                appended |= page.appended;
                frame.extend(page.entries);
                after = page.after;
                done = after.is_none();
                tokio::task::yield_now().await;
            }
            let mut next = Vec::new();
            while frame.len() == IDS_PER_PAGE && !done && next.is_empty() {
                let page = self
                    .office
                    .state
                    .selected_inventory_page_at(
                        view,
                        lease,
                        after.as_ref(),
                        IDS_PER_PAGE,
                        unix_now(),
                    )
                    .map_err(IndexedRelayError::from)?;
                appended |= page.appended;
                next = page.entries;
                after = page.after;
                done = after.is_none();
                tokio::task::yield_now().await;
            }
            let last = done && next.is_empty();
            let bytes = encode_page(&frame, last)?;
            self.office
                .state
                .finish_inventory_frame_at(view, lease, frame.len(), last, unix_now())
                .map_err(IndexedRelayError::from)?;
            send_frame(channel, &bytes).await?;
            if last {
                return Ok(appended);
            }
            frame = next;
        }
    }
    /// Authenticated Noise is necessary but federation additionally requires
    /// configured pins or successful mutual membership before metadata access.
    pub async fn serve_connection_checked<IO: AsyncRead + AsyncWrite + Unpin + Send>(
        &self,
        mut channel: SecureChannel<IO>,
        origin_signer: Option<&DeviceIdentity>,
    ) -> Result<(), IndexedRelayError> {
        let started = Instant::now();
        let deadline = tokio::time::Instant::from_std(started + ROUND_TIMEOUT);
        let first = tokio::time::timeout_at(deadline, channel.recv())
            .await
            .map_err(|_| "relay first-frame deadline exceeded".to_string())?
            .map_err(IndexedRelayError::from)?;
        self.serve_prefaced(channel, first, origin_signer, started)
            .await
    }

    /// TCP ingress can switch to native file I/O after the authenticated preface.
    pub async fn serve_tcp_connection_checked(
        &self,
        mut channel: SecureChannel<TcpStream>,
        identity: &DeviceIdentity,
    ) -> Result<(), IndexedRelayError> {
        let started = Instant::now();
        let first = tokio::time::timeout(ROUND_TIMEOUT, channel.recv())
            .await
            .map_err(|_| "relay first-frame deadline exceeded".to_string())??;
        if first == crate::lan_https::OFFICE_QUERY {
            let local = channel.tcp_local_addr()?.ip().to_canonical();
            let remote = channel.tcp_peer_addr()?.ip().to_canonical();
            if let Some(listener) = &self.lan_listener
                && crate::lan_https::lan_pair(local, remote)
            {
                send_frame(&mut channel, &listener.reply).await?;
            }
            return Ok(());
        }
        if mesh_talk_protocol::plain_custody::is_custody_control(&first) {
            return super::super::plain_custody::serve(
                &self.office,
                &mut channel,
                identity,
                &first,
            )
            .await;
        }
        self.serve_prefaced(channel, first, Some(identity), started)
            .await
    }

    async fn serve_prefaced<IO: AsyncRead + AsyncWrite + Unpin + Send>(
        &self,
        mut channel: SecureChannel<IO>,
        mut first: Vec<u8>,
        origin_signer: Option<&DeviceIdentity>,
        started: Instant,
    ) -> Result<(), IndexedRelayError> {
        let deadline = tokio::time::Instant::from_std(started + ROUND_TIMEOUT);
        let mut network_authorized = false;
        if super::super::network::RelayNetwork::is_membership_request(&first) {
            let Some(IndexedRelayTrust::Network(network)) = &self.trust else {
                return Err("relay network membership is not enabled".into());
            };
            tokio::time::timeout_at(deadline, network.accept(&mut channel, &first))
                .await
                .map_err(|_| "federation authorization deadline exceeded".to_string())??;
            first = tokio::time::timeout_at(deadline, channel.recv())
                .await
                .map_err(|_| "federation authorization deadline exceeded".to_string())?
                .map_err(IndexedRelayError::from)?;
            if !is_inventory_request(&first)
                && first != REQUEST_V5
                && first != REQUEST_V6
                && live::Destination::decode(&first).is_none()
                && !relay_call::is_forward(&first)
            {
                return Err("expected authorized federation inventory request".into());
            }
            network_authorized = true;
        }
        if first.starts_with(crate::node::drive::PREFIX) {
            if let Some(service) = &self.drive {
                service.serve(&mut channel, &first).await;
            }
            return Ok(());
        }
        if first.starts_with(crate::postoffice::conference::PREFIX) {
            if let Some(service) = &self.conference {
                return service.serve(&first, &mut channel).await;
            }
            channel.send(crate::postoffice::conference::DENIED).await?;
            return Ok(());
        }
        if first == crate::postoffice::turn::REQUEST {
            let credential = self
                .turn_issuer
                .as_ref()
                .and_then(|issuer| issuer.issue(&channel.peer_identity().user_id(), unix_now()));
            send_frame(
                &mut channel,
                credential
                    .as_deref()
                    .unwrap_or(crate::postoffice::turn::DENIED),
            )
            .await?;
            return Ok(());
        }
        if relay_call::request(&first) {
            let authorized = network_authorized
                || matches!(&self.trust, Some(IndexedRelayTrust::Pinned(pins)) if pins.contains(&channel.peer_identity().user_id()));
            let outcome = self.directory().map(|directory| {
                directory.lock().expect("directory lock").call_request(
                    &first,
                    channel.peer_identity(),
                    authorized,
                )
            });
            let reply = match outcome {
                Some(relay_call::Outcome::Reply(reply)) => reply,
                Some(relay_call::Outcome::Forward { office, request }) => {
                    relay_call::acknowledgement(
                        self.forward_call(origin_signer, &office, &request).await,
                    )
                    .to_vec()
                }
                None => relay_call::acknowledgement(false).to_vec(),
            };
            send_frame(&mut channel, &reply).await?;
            return Ok(());
        }
        if is_inventory_request(&first)
            || first == REQUEST_V5
            || first == REQUEST_V6
            || live::Destination::decode(&first).is_some()
        {
            if !network_authorized
                && !matches!(&self.trust, Some(IndexedRelayTrust::Pinned(pins)) if pins.contains(&channel.peer_identity().user_id()))
            {
                if first == REQUEST_V5 || first == REQUEST_V6 {
                    send_frame(&mut channel, conditional::DENIED).await?;
                }
                return Err("federation peer is not authorized".into());
            }
            if let Some(destination) = live::Destination::decode(&first) {
                return tokio::time::timeout_at(
                    deadline.min(tokio::time::Instant::now() + Duration::from_secs(3)),
                    self.serve_live_mail(&mut channel, origin_signer, destination),
                )
                .await
                .map_err(|_| "live federation deadline exceeded")?;
            }
            if first == REQUEST_V6 {
                return self.serve_reusing(&mut channel, started).await;
            }
            return tokio::time::timeout_at(
                deadline,
                self.serve_federation(&mut channel, &first, started),
            )
            .await
            .map_err(|_| "federation exchange deadline exceeded".to_string())?;
        }
        if crate::node::bridge_directory::is_request(&first) {
            return self
                .serve_directory(&mut channel, &first, origin_signer)
                .await;
        }
        if crate::node::session::mailbox_watch::is_probe(&first) {
            return crate::node::session::mailbox_watch::serve(
                &mut channel,
                &self.office,
                &self.watch_permits,
            )
            .await
            .map_err(Into::into);
        }
        let store = Mutex::new(self.office.clone());
        let mut mailbox_authorized = None;
        match tokio::time::timeout(
            ROUND_TIMEOUT,
            crate::postoffice::mailbox_service::serve(
                &mut channel,
                &store,
                &first,
                &self.budget,
                &mut mailbox_authorized,
            ),
        )
        .await
        {
            Ok(Ok(Served::Handled(_))) => {}
            Ok(Ok(Served::Closed)) => return Ok(()),
            Ok(Err(error)) => return Err(error.into()),
            Err(_) => return Err("relay round deadline exceeded".into()),
        }
        for _ in 1..10_000 {
            match tokio::time::timeout(ROUND_TIMEOUT, async {
                let bytes = match channel.recv().await {
                    Ok(bytes) => bytes,
                    Err(_) => return Ok(Served::Closed),
                };
                crate::postoffice::mailbox_service::serve(
                    &mut channel,
                    &store,
                    &bytes,
                    &self.budget,
                    &mut mailbox_authorized,
                )
                .await
            })
            .await
            {
                Ok(Ok(Served::Handled(_))) => {}
                Ok(Ok(Served::Closed)) => return Ok(()),
                Ok(Err(error)) => return Err(error.into()),
                Err(_) => return Err("relay round deadline exceeded".into()),
            }
        }
        Ok(())
    }
    async fn serve_federation<IO: AsyncRead + AsyncWrite + Unpin + Send>(
        &self,
        channel: &mut SecureChannel<IO>,
        request: &[u8],
        started: Instant,
    ) -> Result<(), IndexedRelayError> {
        if request == REQUEST_V5 {
            send_frame(channel, conditional::SUPPORTED).await?;
            return self.serve_conditional(channel, started).await;
        }
        self.serve_inventory_on(channel, request, started, None)
            .await
    }
    async fn serve_inventory_on<IO: AsyncRead + AsyncWrite + Unpin + Send>(
        &self,
        channel: &mut SecureChannel<IO>,
        request: &[u8],
        started: Instant,
        conditional: Option<&ProofContext>,
    ) -> Result<(), IndexedRelayError> {
        self.prepared()?;
        let owner = SessionOwner::begin(
            self.office.state.profile().clone(),
            Direction::Inbound,
            unix_now(),
            started,
        )
        .map_err(IndexedRelayError::from)?;
        let lease = owner.lease();
        let (limit, routed, origins) = inventory_presence_profile(request);
        receive_presence_pages(channel, self.directory(), limit, routed, origins).await?;
        receive_selected_inventory(channel, &lease, conditional).await?;
        let retiring = self.correct_origins(&lease).await?;
        let view = self
            .office
            .state
            .inventory_view_at(unix_now())
            .map_err(IndexedRelayError::from)?;
        let appended = self
            .send_selected_inventory(channel, &lease, &view, conditional)
            .await?;
        send_presence_pages(channel, self.directory(), limit, routed, origins).await?;
        let store = Mutex::new(IndexedFederationStore::new(&self.office, lease));
        for _ in 0..10_000 {
            let served = if let Some(proof) = conditional {
                let bytes = channel.recv().await?;
                if bytes.starts_with(conditional::END) {
                    let claimed_equal = conditional::decode_flag(&bytes, conditional::END)?;
                    self.finish_conditional_server(
                        channel,
                        proof,
                        &view,
                        &owner.lease(),
                        claimed_equal && !appended && retiring.is_none(),
                    )
                    .await?;
                    drop(owner);
                    return Ok(());
                }
                serve_wire_bytes_budgeted(channel, &store, &bytes, &self.budget).await
            } else {
                serve_one_budgeted(channel, &store, &self.budget).await
            };
            match served.map_err(IndexedRelayError::from)? {
                Served::Closed => break,
                Served::Handled(_) => {}
            }
        }
        drop(owner);
        if conditional.is_some() {
            return Err("conditional federation lacks an explicit completion".into());
        }
        Ok(())
    }
    async fn serve_directory<IO: AsyncRead + AsyncWrite + Unpin + Send>(
        &self,
        channel: &mut SecureChannel<IO>,
        request: &[u8],
        origin_signer: Option<&DeviceIdentity>,
    ) -> Result<(), IndexedRelayError> {
        if let Some(directory) = self.directory() {
            crate::node::bridge_directory::serve(channel, directory, request, origin_signer)
                .await?;
        }
        Ok(())
    }
}
async fn receive_selected_inventory<IO: AsyncRead + AsyncWrite + Unpin + Send>(
    channel: &mut SecureChannel<IO>,
    lease: &SessionLease,
    proof: Option<&ProofContext>,
) -> Result<(), IndexedRelayError> {
    if let Some(ids) = proof.and_then(|p| p.subset.as_deref()) {
        let (entries, last) = decode_page(&channel.recv().await?)?;
        if !last
            || entries.len() > ids.len()
            || entries.iter().any(|entry| !ids.contains(&entry.id))
        {
            return Err("inventory exceeded negotiated tail".into());
        }
        lease.receive_page(&entries, true, unix_now())?;
        return Ok(());
    }
    receive_inventory(channel, lease).await
}
async fn receive_inventory<IO: AsyncRead + AsyncWrite + Unpin + Send>(
    channel: &mut SecureChannel<IO>,
    lease: &SessionLease,
) -> Result<(), IndexedRelayError> {
    for page_number in 0..MAX_PAGES {
        let bytes = channel.recv().await.map_err(|error| {
            if page_number == 0 && matches!(&error, crate::transport::TransportError::Io(io)
                if matches!(io.kind(), std::io::ErrorKind::UnexpectedEof | std::io::ErrorKind::ConnectionReset)) {
                IndexedRelayError::UnsupportedVersion
            } else { error.into() }
        })?;
        let (entries, last) = decode_page(&bytes)?;
        lease
            .receive_page(&entries, last, unix_now())
            .map_err(IndexedRelayError::from)?;
        if last {
            return Ok(());
        }
    }
    Err("incomplete or oversized federation inventory".into())
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod conditional_tests;
