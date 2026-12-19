//! Public forum exchanges use fresh direct observations and pinned connections.
use super::{ForumSharingScope, Node, NodeError};
use crate::{
    discovery::{
        Announce, PeerRecord,
        roster::RouteSource,
        scope::{self, LanInterface},
    },
    transport::{SecureChannel, TransportError, net::canonical_peer_ip},
};
use mesh_talk_protocol::forum::{self, PAGE_SIZE, Request, Response};
use std::{
    net::SocketAddr,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::net::TcpStream;

mod moments;
type Channel = SecureChannel<TcpStream>;
const EXCHANGE_TIMEOUT: Duration = Duration::from_secs(15);
// One index page and conditional checks for 2048 cached IDs and 256 favorites.
const MAX_REQUESTS: usize = 3 + (2048 + 256) / PAGE_SIZE;

fn unavailable() -> NodeError {
    NodeError::Authorization("Nearby author is unavailable or this connection is ineligible".into())
}

// An introducing post office or bridge never identifies the participant's
// listener. Plain unscoped UDP observations lack a verified routed query.
fn eligible_route(source: RouteSource, physical: bool, scope: ForumSharingScope) -> bool {
    match source {
        RouteSource::Lan => physical && scope != ForumSharingScope::Off,
        RouteSource::RoutedQuery | RouteSource::Authenticated => {
            scope == ForumSharingScope::AllEligible
        }
        _ => false,
    }
}

fn same_endpoint(a: SocketAddr, b: SocketAddr) -> bool {
    let canonical = |mut endpoint: SocketAddr| {
        if endpoint.ip().is_ipv6() && canonical_peer_ip(endpoint.ip()).is_ipv4() {
            endpoint = SocketAddr::new(canonical_peer_ip(endpoint.ip()), endpoint.port());
        }
        endpoint
    };
    canonical(a) == canonical(b)
}

/// Bind every operation to the authenticated account, observed network epoch,
/// actual socket endpoints and signed listener port (inbound clients use ephemeral ports).
pub(super) struct ForumLink {
    announce: Announce,
    remote: SocketAddr,
    local: SocketAddr,
    generation: u64,
    v2: bool,
    sharing_epoch: u64,
}

impl ForumLink {
    pub(super) fn new(node: &Node, channel: &Channel, outbound: bool) -> Result<Self, NodeError> {
        let announce = channel.peer_announcement().ok_or_else(unavailable)?;
        if channel.pairing_only()
            || !channel.io_admitted()
            || !channel.peer_publicly_visible()
            || announce.post_office
            || announce.public() != *channel.peer_identity()
            || !announce.verify()
            || announce.account_cert.is_none()
        {
            return Err(unavailable());
        }
        let remote = channel.tcp_peer_addr().map_err(|_| unavailable())?;
        if outbound && remote.port() != announce.tcp_port {
            return Err(unavailable());
        }
        Ok(Self {
            announce: announce.clone(),
            remote,
            local: channel.tcp_local_addr().map_err(|_| unavailable())?,
            generation: *node.network_changes.borrow(),
            v2: true,
            sharing_epoch: node.forum_catalog.sharing_epoch(),
        })
    }

    pub(super) fn authorized(&self, node: &Node, serving: bool) -> bool {
        if serving && self.sharing_epoch != node.forum_catalog.sharing_epoch() {
            return false;
        }

        let scope = match node.forum_effective_scope(serving) {
            ForumSharingScope::AllEligible if !self.v2 => ForumSharingScope::Lan,
            scope => scope,
        };
        self.permits_scope(node, scope)
    }

    pub(super) fn permits_scope(&self, node: &Node, scope: ForumSharingScope) -> bool {
        if !node.forum_host_available()
            || *node.network_changes.borrow() != self.generation
            || node.runtime_work.is_closed()
        {
            return false;
        }
        let Some(account) = self.announce.account_id() else {
            return false;
        };
        if !node.forum_policy(&self.announce, &account) {
            return false;
        }
        let mut listener = self.remote;
        listener.set_port(self.announce.tcp_port);
        node.forum_socket_eligible(
            self.local,
            listener,
            &self.announce.public(),
            Some(&account),
            scope,
        )
    }

    pub(super) async fn send(
        &self,
        node: &Node,
        channel: &mut Channel,
        bytes: &[u8],
        serving: bool,
    ) -> Result<(), NodeError> {
        channel
            .send_if(bytes, |commit| {
                if !self.authorized(node, serving) {
                    return Err(TransportError::AdmissionDenied);
                }
                commit()
            })
            .await
            .map_err(|_| unavailable())
    }
}

impl Node {
    fn forum_scope(&self) -> Vec<LanInterface> {
        let visibility = self
            .privacy
            .state
            .read()
            .expect("privacy lock")
            .as_ref()
            .map(|state| state.visibility.clone());
        visibility
            .map(|control| control.discovery_scope())
            .unwrap_or_default()
    }

    pub(super) fn forum_physical_link(&self, local: SocketAddr, remote: SocketAddr) -> bool {
        let local = canonical_peer_ip(local.ip());
        self.forum_scope().iter().any(|interface| {
            interface.address == local && scope::permits(std::slice::from_ref(interface), remote)
        })
    }

    fn forum_policy(&self, announce: &Announce, account: &str) -> bool {
        self.privacy
            .state
            .read()
            .expect("privacy lock")
            .as_ref()
            .is_some_and(|state| {
                !state.policy.invisible()
                    && state.policy.allows_personal(Some(account))
                    && state.proofs.accepts_binding(announce)
            })
    }

    pub(super) fn forum_effective_scope(&self, serving: bool) -> ForumSharingScope {
        let scope = if serving {
            self.forum_store
                .sharing_scope()
                .unwrap_or(ForumSharingScope::Off)
        } else {
            ForumSharingScope::AllEligible
        };
        if scope == ForumSharingScope::AllEligible && self.physical_lan_only() {
            ForumSharingScope::Lan
        } else {
            scope
        }
    }

    pub(super) fn forum_socket_eligible(
        &self,
        local: SocketAddr,
        listener: SocketAddr,
        identity: &crate::identity::device::PublicIdentity,
        account: Option<&str>,
        scope: ForumSharingScope,
    ) -> bool {
        let physical = self.forum_physical_link(local, listener);
        let roster = self.roster.lock().expect("roster lock");
        roster.get(&identity.user_id()).is_some_and(|peer| {
            peer.public == *identity
                && !peer.post_office
                && account.is_some()
                && peer.account_id.as_deref() == account
                && peer.presence_routes(Instant::now()).any(|(route, _, _)| {
                    same_endpoint(route.addr, listener)
                        && eligible_route(route.source, physical, scope)
                })
        })
    }

    fn forum_destinations(
        &self,
        peer: &PeerRecord,
        interfaces: &[LanInterface],
        scope: ForumSharingScope,
    ) -> Vec<SocketAddr> {
        if !self.forum_host_available() || self.runtime_work.is_closed() || peer.post_office {
            return Vec::new();
        }
        let Some(account) = &peer.account_id else {
            return Vec::new();
        };
        let announce = self
            .roster
            .lock()
            .expect("roster lock")
            .announcement(&peer.public)
            .cloned();
        let Some(announce) = announce else {
            return Vec::new();
        };
        if announce.account_id().as_ref() != Some(account) || !self.forum_policy(&announce, account)
        {
            return Vec::new();
        }
        let mut routes: Vec<_> = peer
            .presence_routes(Instant::now())
            .filter(|(route, _, _)| {
                route.addr.port() == announce.tcp_port
                    && eligible_route(route.source, scope::permits(interfaces, route.addr), scope)
            })
            .map(|(route, age, _)| (route.source != RouteSource::Lan, age, route.addr))
            .collect();
        routes.sort_unstable();
        let mut addresses = Vec::with_capacity(routes.len());
        for (_, _, address) in routes {
            if !addresses
                .iter()
                .any(|previous| same_endpoint(*previous, address))
            {
                addresses.push(address);
            }
        }
        addresses
    }

    pub(super) fn forum_dial_candidates(
        &self,
        device: &crate::identity::device::PublicIdentity,
        serving: bool,
    ) -> Vec<SocketAddr> {
        let peer = self
            .roster
            .lock()
            .expect("roster lock")
            .get(&device.user_id())
            .cloned();
        peer.filter(|p| p.public == *device)
            .map(|peer| {
                self.forum_destinations(
                    &peer,
                    &self.forum_scope(),
                    self.forum_effective_scope(serving),
                )
            })
            .unwrap_or_default()
    }

    pub fn forum_peers(&self) -> Vec<String> {
        let interfaces = self.forum_scope();
        let scope = self.forum_effective_scope(false);
        let peers = self.roster.lock().expect("roster lock").peers();
        peers
            .into_iter()
            .filter(|peer| !self.forum_destinations(peer, &interfaces, scope).is_empty())
            .map(|peer| peer.public.user_id())
            .collect()
    }

    fn carry_author_allowed(&self, author: &str) -> bool {
        author == self.account_id()
            || self
                .privacy
                .state
                .read()
                .expect("privacy lock")
                .as_ref()
                .is_some_and(|state| state.policy.allows_personal(Some(author)))
    }

    async fn forum_connect(&self, device: &str) -> Result<Option<(ForumLink, Channel)>, NodeError> {
        for (probe, supported, v2) in [
            (forum::PROBE_V2, forum::SUPPORTED_V2, true),
            (forum::PROBE, forum::SUPPORTED, false),
        ] {
            let (mut link, mut channel) = self.forum_open(device, false).await?;
            link.v2 = v2;
            if !v2 && !link.authorized(self, false) {
                return Ok(None);
            }
            link.send(self, &mut channel, probe, false).await?;
            let capability = tokio::time::timeout(Duration::from_secs(3), channel.recv()).await;
            if matches!(capability, Ok(Ok(ref bytes)) if bytes == supported) {
                return Ok(Some((link, channel)));
            }
            // Legacy servers accept only LAN reads. A routed peer need never
            // receive another probe when the current protocol is unavailable.
            link.v2 = false;
            if !link.authorized(self, false) {
                break;
            }
        }
        Ok(None)
    }

    pub(super) async fn forum_open(
        &self,
        device: &str,
        serving: bool,
    ) -> Result<(ForumLink, Channel), NodeError> {
        let generation = *self.network_changes.borrow();
        let scope = self.forum_effective_scope(serving);
        let peer = self
            .roster
            .lock()
            .expect("roster lock")
            .get(device)
            .cloned()
            .ok_or_else(unavailable)?;
        let routes = self.forum_destinations(&peer, &self.forum_scope(), scope);
        for (index, address) in routes.iter().copied().take(2).enumerate() {
            if *self.network_changes.borrow() != generation {
                break;
            }
            let dial = self.forum_dial(address, &peer.public, serving);
            let channel = if index == 0 && routes.len() > 1 {
                let Ok(result) = tokio::time::timeout(Duration::from_secs(4), dial).await else {
                    continue;
                };
                result
            } else {
                dial.await
            };
            let Ok(channel) = channel else { continue };
            let link = ForumLink::new(self, &channel, true)?;
            if link.generation != generation {
                return Err(unavailable());
            }
            return Ok((link, channel));
        }
        Err(unavailable())
    }

    fn forum_serve_summary(&self, summary: &mut forum::ForumSummary) -> Result<(), NodeError> {
        if summary.certificate.device_ed25519_pub != self.identity.public().ed25519_pub {
            let cert = self.account.certify(&self.identity.public().ed25519_pub);
            super::forum_store::attest_account_original(&self.identity, &cert, summary)?;
        }
        Ok(())
    }

    pub(super) async fn serve_forum(&self, channel: &mut Channel, v2: bool) {
        let _ = tokio::time::timeout(EXCHANGE_TIMEOUT, async {
            let mut link = ForumLink::new(self, channel, false)?;
            link.v2 = v2;
            let supported = if v2 {
                forum::SUPPORTED_V2
            } else {
                forum::SUPPORTED
            };
            link.send(self, channel, supported, true).await?;
            let mut snapshot_generation = None;
            let mut offered = false;
            let mut watched = false;
            for _ in 0..MAX_REQUESTS {
                let bytes = channel.recv().await.map_err(|_| unavailable())?;
                if !link.authorized(self, true) {
                    return Err(unavailable());
                }
                if v2 && bytes == forum::WATCH_INDEX {
                    if watched {
                        return Err(unavailable());
                    }
                    watched = true;
                    if let Some(generation) = snapshot_generation {
                        self.forum_catalog.register_reader(
                            &link.announce.user_id,
                            generation,
                            link.sharing_epoch,
                        );
                    }
                    continue;
                }
                let hosting = self.forum_store.hosting()?;
                let may_serve = |s: &forum::ForumSummary| {
                    hosting
                        || s.certificate.device_ed25519_pub == self.identity.public().ed25519_pub
                };
                let response = match Request::decode(&bytes).ok_or_else(unavailable)? {
                    Request::Carried if v2 && !offered && snapshot_generation.is_some() => {
                        offered = true;
                        let mut offers = self.forum_store.carry_offers(&self.identity)?;
                        offers.retain(|(s, _)| {
                            self.carry_author_allowed(&s.certificate.account_id())
                        });
                        Response::Carried(offers)
                    }
                    Request::CarriedBody { author, id, digest } if v2 => {
                        match self.forum_store.carried_body(&author, id, &digest)? {
                            Some((s, body))
                                if self.carry_author_allowed(&s.certificate.account_id()) =>
                            {
                                Response::Body(Box::new(s), body)
                            }
                            _ => Response::Changed,
                        }
                    }
                    Request::CarriedImage {
                        author,
                        id,
                        post_digest,
                        digest,
                        offset,
                    } if v2 => match self.forum_store.carried_body(&author, id, &post_digest)? {
                        Some((s, _)) if self.carry_author_allowed(&s.certificate.account_id()) => {
                            self.forum_store
                                .carried_image(&author, id, &post_digest, &digest, offset)?
                                .map_or(Response::Changed, Response::Image)
                        }
                        _ => Response::Changed,
                    },
                    Request::Page { before } => {
                        if before.is_none() {
                            snapshot_generation
                                .get_or_insert_with(|| self.forum_catalog.generation());
                        }
                        let mut rows = self.forum_store.page_for_reader(before, v2)?;
                        rows.retain(|(_, s)| may_serve(s));
                        for (_, summary) in &mut rows {
                            self.forum_serve_summary(summary)?;
                        }
                        Response::Page(rows)
                    }
                    Request::Status { known } => {
                        let mut rows = self.forum_store.changed(&known)?;
                        rows.retain(may_serve);
                        for summary in &mut rows {
                            self.forum_serve_summary(summary)?;
                        }
                        Response::Status(rows)
                    }
                    Request::StatusWithDigest { known } if v2 => {
                        snapshot_generation.get_or_insert_with(|| self.forum_catalog.generation());
                        let mut rows = self.forum_store.changed_with_digest(&known)?;
                        rows.retain(may_serve);
                        for summary in &mut rows {
                            self.forum_serve_summary(summary)?;
                        }
                        Response::Status(rows)
                    }
                    Request::Image {
                        id,
                        revision,
                        digest,
                        offset,
                    } if v2 => match self
                        .forum_store
                        .original_image_chunk(id, revision, &digest, offset)?
                    {
                        Some(bytes) => Response::Image(bytes),
                        None => Response::Changed,
                    },
                    Request::Body {
                        id,
                        revision,
                        digest,
                    } => match self.forum_store.record(id)? {
                        Some((mut s, Some(body)))
                            if may_serve(&s)
                                && !s.withdrawn
                                && s.revision == revision
                                && s.digest == digest
                                && (v2 || !forum::is_signed_markdown(&s, &body)) =>
                        {
                            self.forum_serve_summary(&mut s)?;
                            Response::Body(Box::new(s), body)
                        }
                        _ => Response::Changed,
                    },
                    _ => return Err(unavailable()),
                };
                link.send(
                    self,
                    channel,
                    &response.encode().ok_or_else(unavailable)?,
                    true,
                )
                .await?;
            }
            Ok::<(), NodeError>(())
        })
        .await;
    }

    async fn forum_request(
        &self,
        link: &ForumLink,
        channel: &mut Channel,
        request: Request,
    ) -> Result<Response, NodeError> {
        link.send(
            self,
            channel,
            &request.encode().ok_or_else(unavailable)?,
            false,
        )
        .await?;
        let bytes = channel.recv().await.map_err(|_| unavailable())?;
        Response::decode(&bytes).ok_or_else(unavailable)
    }

    async fn cache_forum_summaries(
        &self,
        link: &ForumLink,
        channel: &Channel,
        summaries: &[forum::ForumSummary],
    ) -> Result<(), NodeError> {
        let _policy = self.privacy.gate.read().await;
        if !link.authorized(self, false) || !channel.io_admitted() {
            return Err(unavailable());
        }
        let cert = link
            .announce
            .account_cert
            .as_ref()
            .ok_or_else(unavailable)?;
        self.forum_store.cache_summaries(
            &cert.device_ed25519_pub,
            &cert.account_ed25519_pub,
            summaries,
        )?;
        Ok(())
    }

    pub async fn refresh_forum_page(
        self: &Arc<Self>,
        device: &str,
        before: Option<i64>,
    ) -> Result<Option<i64>, NodeError> {
        self.forum_refresh(device, before, false).await
    }

    pub async fn refresh_forum_peer(
        self: &Arc<Self>,
        device: &str,
    ) -> Result<Option<i64>, NodeError> {
        self.forum_refresh(device, None, true).await
    }

    async fn forum_refresh(
        &self,
        device: &str,
        before: Option<i64>,
        status: bool,
    ) -> Result<Option<i64>, NodeError> {
        let _reader = self
            .forum_readers
            .acquire()
            .await
            .map_err(|_| unavailable())?;
        let _work = self.runtime_work.admit().ok_or_else(unavailable)?;
        tokio::time::timeout(EXCHANGE_TIMEOUT, async {
            let Some((link, mut channel)) = self.forum_connect(device).await? else {
                return Ok(None);
            };
            let mut known = if status {
                self.forum_store.known_account_posts(
                    &link
                        .announce
                        .account_cert
                        .as_ref()
                        .ok_or_else(unavailable)?
                        .account_ed25519_pub,
                )?
            } else {
                Vec::new()
            };
            let Response::Page(rows) = self
                .forum_request(&link, &mut channel, Request::Page { before })
                .await?
            else {
                return Err(unavailable());
            };
            let next = (rows.len() == PAGE_SIZE).then(|| rows[PAGE_SIZE - 1].0);
            let mut previous = before;
            let mut summaries = Vec::with_capacity(rows.len());
            for (seq, summary) in rows {
                if seq <= 0 || previous.is_some_and(|p| seq >= p) {
                    return Err(unavailable());
                }
                previous = Some(seq);
                summaries.push(summary);
            }
            self.cache_forum_summaries(&link, &channel, &summaries)
                .await?;
            // The author just returned current revisions for its index page.
            // Conditional lookups are for cached records outside that page.
            known.retain(|(id, _, _)| !summaries.iter().any(|summary| summary.post_id == *id));
            if status {
                self.forum_status(&link, &mut channel, &known, false)
                    .await?;
                // Legacy peers close after WATCH_INDEX. Keep their successful index.
                if link.v2
                    && let Ok(Ok(Response::Carried(rows))) = tokio::time::timeout(
                        Duration::from_secs(2),
                        self.forum_request(&link, &mut channel, Request::Carried),
                    )
                    .await
                {
                    let _policy = self.privacy.gate.read().await;
                    if !link.authorized(self, false) || !channel.io_admitted() {
                        return Err(unavailable());
                    }
                    for (summary, proof) in rows {
                        if self.carry_author_allowed(&summary.certificate.account_id()) {
                            self.forum_store.accept_carry(&summary, &proof, device)?;
                        }
                    }
                }
            }
            Ok(next)
        })
        .await
        .map_err(|_| unavailable())?
    }

    async fn forum_status(
        &self,
        link: &ForumLink,
        channel: &mut Channel,
        known: &[mesh_talk_protocol::forum::KnownRevision],
        saved_only: bool,
    ) -> Result<(), NodeError> {
        for ids in known.chunks(PAGE_SIZE) {
            let Response::Status(rows) = self
                .forum_request(
                    link,
                    channel,
                    if link.v2 {
                        Request::StatusWithDigest {
                            known: ids.to_vec(),
                        }
                    } else {
                        Request::Status {
                            known: ids.iter().map(|(id, rev, _)| (*id, *rev)).collect(),
                        }
                    },
                )
                .await?
            else {
                return Err(unavailable());
            };
            if rows.iter().any(|s| {
                !ids.iter().any(|(id, rev, digest)| {
                    *id == s.post_id
                        && (s.revision > *rev
                            || (link.v2
                                && (s.withdrawn || (s.revision == *rev && s.digest > *digest))))
                })
            }) {
                return Err(unavailable());
            }
            if saved_only {
                let _policy = self.privacy.gate.read().await;
                if !link.authorized(self, false) || !channel.io_admitted() {
                    return Err(unavailable());
                }
                let cert = link
                    .announce
                    .account_cert
                    .as_ref()
                    .ok_or_else(unavailable)?;
                for row in rows {
                    self.forum_store.reconcile_saved(
                        &cert.device_ed25519_pub,
                        &cert.account_ed25519_pub,
                        &row,
                        None,
                        &[],
                    )?;
                }
            } else {
                self.cache_forum_summaries(link, channel, &rows).await?;
            }
        }
        if link.v2 && self.forum_catalog.listening() {
            self.forum_catalog.expect_author(&link.announce.user_id);
            let _ = link.send(self, channel, forum::WATCH_INDEX, false).await;
        }
        Ok(())
    }

    pub async fn refresh_saved_status(
        &self,
        device: &str,
        author: &str,
        known: Vec<mesh_talk_protocol::forum::KnownRevision>,
    ) -> Result<(), NodeError> {
        if known.is_empty() {
            return Ok(());
        }
        if known.len() > 256 {
            return Err(NodeError::InvalidInput("too many saved posts".into()));
        }
        let _reader = self
            .forum_readers
            .acquire()
            .await
            .map_err(|_| unavailable())?;
        let _work = self.runtime_work.admit().ok_or_else(unavailable)?;
        tokio::time::timeout(EXCHANGE_TIMEOUT, async {
            let (link, mut channel) = self.forum_connect(device).await?.ok_or_else(unavailable)?;
            if link.announce.account_id().as_deref() != Some(author) {
                return Err(unavailable());
            }
            self.forum_status(&link, &mut channel, &known, true).await
        })
        .await
        .map_err(|_| unavailable())?
    }

    pub async fn fetch_forum_body(
        self: &Arc<Self>,
        device: &str,
        id: [u8; 16],
    ) -> Result<(), NodeError> {
        self.fetch_forum_body_for(device, id, None, false).await
    }

    pub(super) async fn fetch_forum_body_for(
        self: &Arc<Self>,
        device: &str,
        id: [u8; 16],
        expected_account: Option<&str>,
        saved_only: bool,
    ) -> Result<(), NodeError> {
        let _reader = self
            .forum_readers
            .acquire()
            .await
            .map_err(|_| unavailable())?;
        let _work = self.runtime_work.admit().ok_or_else(unavailable)?;
        tokio::time::timeout(EXCHANGE_TIMEOUT, async {
            let (link, mut channel) = self.forum_connect(device).await?.ok_or_else(unavailable)?;
            let cert = link
                .announce
                .account_cert
                .as_ref()
                .ok_or_else(unavailable)?;
            let carried = expected_account.is_some_and(|a| a != cert.account_id());
            let expected = if carried {
                let author = expected_account.ok_or_else(unavailable)?;
                if saved_only || !link.v2 || !self.carry_author_allowed(author) {
                    return Err(unavailable());
                }
                let (summary, provider) = self
                    .forum_store
                    .carry_source(author, id)?
                    .ok_or_else(unavailable)?;
                if provider != device {
                    return Err(unavailable());
                }
                summary
            } else {
                self.forum_store
                    .known_account_summary(&cert.account_ed25519_pub, id)?
                    .ok_or_else(unavailable)?
            };
            let author = expected.certificate.account_ed25519_pub;
            let request = if carried {
                Request::CarriedBody {
                    author,
                    id,
                    digest: expected.digest,
                }
            } else {
                Request::Body {
                    id,
                    revision: expected.revision,
                    digest: expected.digest,
                }
            };
            let Response::Body(actual, body) =
                self.forum_request(&link, &mut channel, request).await?
            else {
                return Err(NodeError::RequestConflict);
            };
            if actual.withdrawn
                || expected.withdrawn
                || actual.post_id != expected.post_id
                || actual.revision != expected.revision
                || actual.digest != expected.digest
                || actual.preview != expected.preview
                || actual.created_at_ms != expected.created_at_ms
                || actual.updated_at_ms != expected.updated_at_ms
                || actual.certificate.account_ed25519_pub
                    != expected.certificate.account_ed25519_pub
            {
                return Err(NodeError::RequestConflict);
            }
            if carried && *actual != expected {
                return Err(unavailable());
            }
            let cert = if carried { &expected.certificate } else { cert };
            // Verify the signed text before following its image manifest.
            super::forum_store::verify_forum_body(&actual, cert, &body)?;
            let manifest = forum::signed_image_manifest(&actual, &body).ok_or_else(unavailable)?;
            if !link.v2 && !manifest.is_empty() {
                return Err(unavailable());
            }
            let mut images = Vec::with_capacity(manifest.len());
            for image in manifest {
                let length = image.bytes as usize;
                let mut data = Vec::with_capacity(length);
                while data.len() < length {
                    let offset = data.len() as u32;
                    let Response::Image(chunk) = self
                        .forum_request(
                            &link,
                            &mut channel,
                            if carried {
                                Request::CarriedImage {
                                    author,
                                    id,
                                    post_digest: expected.digest,
                                    digest: image.digest,
                                    offset,
                                }
                            } else {
                                Request::Image {
                                    id,
                                    revision: actual.revision,
                                    digest: image.digest,
                                    offset,
                                }
                            },
                        )
                        .await?
                    else {
                        return Err(NodeError::RequestConflict);
                    };
                    if chunk.len() != forum::IMAGE_CHUNK_BYTES.min(length - data.len()) {
                        return Err(unavailable());
                    }
                    data.extend_from_slice(&chunk);
                }
                images.push(data);
            }
            let _guard = self.privacy.gate.read().await;
            if !link.authorized(self, false) || !channel.io_admitted() {
                return Err(unavailable());
            }
            if saved_only {
                self.forum_store.reconcile_saved(
                    &cert.device_ed25519_pub,
                    &cert.account_ed25519_pub,
                    &actual,
                    Some(&body),
                    &images,
                )?;
                return Ok(());
            }
            if carried && !self.carry_author_allowed(&cert.account_id()) {
                return Err(unavailable());
            }
            self.forum_store.cache_complete_body(
                &cert.device_ed25519_pub,
                &cert.account_ed25519_pub,
                &actual,
                &body,
                &images,
            )?;
            Ok(())
        })
        .await
        .map_err(|_| unavailable())?
    }
}

#[cfg(test)]
mod tests;
