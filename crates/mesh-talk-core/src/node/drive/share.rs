//! Explicit, account-scoped, expiring read access over authenticated direct connections.
use super::*;
use crate::transport::SecureChannel;
use mesh_blob::BlobStreamVerifier;
use std::{sync::Arc, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    time::timeout,
};
pub(crate) const PREFIX: &[u8] = b"MTDR1";
type Channel = SecureChannel<TcpStream>;
const TIME: Duration = Duration::from_secs(300);
const BLOCK: usize = 256 * 1024;

#[derive(Clone, Copy)]
pub(super) struct DownloadPin {
    digest: [u8; 32],
    size: Option<u64>,
}
static SERVERS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
#[derive(Serialize, Deserialize, Clone)]
pub(crate) enum Request {
    List(u32),
    Group(String, u32),
    Get(String, i64),
    Link(String, String),
    Retain(Uuid, u64),
    Retrieve(Uuid),
    Range(Uuid, u64, u64),
    Release(Uuid),
}
// Only a listing may return this status. Legacy readers reject non-array
// replies without accepting any entries.
const SHARING_OFF: &[u8] = br#"{"sharing":false}"#;
const UNAVAILABLE: &str = "Drive source unavailable or access expired";
fn unavailable() -> NodeError {
    invalid(UNAVAILABLE)
}
// Only an unavailable source can be retried. A host callback or filesystem
// error stays terminal even if its display text matches a remote failure.
#[derive(Debug)]
pub(super) enum FetchError {
    Source,
    Terminal(NodeError),
}

impl From<NodeError> for FetchError {
    fn from(error: NodeError) -> Self {
        Self::Terminal(error)
    }
}
impl From<FetchError> for NodeError {
    fn from(error: FetchError) -> Self {
        match error {
            FetchError::Source => unavailable(),
            FetchError::Terminal(error) => error,
        }
    }
}

#[derive(Clone, Copy, Default, PartialEq)]
struct PublicAudience {
    lan: bool,
    reachable: bool,
}

impl Node {
    // Resolve group state outside SQL. A request never supplies its own audience.
    fn drive_audience(
        &self,
        reader: &str,
        public: &crate::identity::device::PublicIdentity,
        id: Option<&str>,
        filter: Option<&str>,
        network: PublicAudience,
    ) -> Result<String, NodeError> {
        // Linked-device pulls have a separate opt-in. Never bulk import a
        // group feed simply because the receiving device belongs to me.
        if reader == self.account_id() {
            return serde_json::to_string(&[reader]).map_err(|_| unavailable());
        }
        let groups = self.drive_read(|c, owner| {
            let sql = "SELECT account FROM drive_grant_v1
                WHERE owner=?1 AND length(account)=64 AND (?2 IS NULL OR id=?2)
                    AND expires>?3 AND (?4 IS NULL OR account=?4)
                UNION SELECT space FROM drive_archive_v1
                WHERE owner=?1 AND (?2 IS NULL OR id=?2) AND (?4 IS NULL OR space=?4)
                ORDER BY 1 LIMIT 128";
            let mut select = c.prepare(sql)?;
            let args = params![owner, id, super::super::node::now_millis() as i64, filter];
            let rows = select.query_map(args, |r| r.get::<_, String>(0))?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })?;
        let mut audience = vec![reader.to_owned()];
        if network.lan {
            audience.push("public:lan".into());
        }
        if network.reachable {
            audience.push("public:reachable".into());
        }
        for group in groups.into_iter().take(128) {
            let Some(channel) = super::super::favorites::conversation(&group) else {
                continue;
            };
            let book = self.channels.lock().map_err(|_| unavailable())?;
            if let Some(state) = book.state(&channel)
                && !state.is_dissolved()
                && state.owner_account_id().is_some()
                && state.is_accepted_member(&public.user_id())
                && state.members().contains(public)
                && state.member_account_id(&public.user_id()) == Some(reader)
                && self.channel_identity_is_current(state)?
            {
                audience.push(group);
            }
        }
        serde_json::to_string(&audience).map_err(|_| unavailable())
    }
    fn shared_entries(
        &self,
        reader: &str,
        public: &crate::identity::device::PublicIdentity,
        offset: u32,
        group: Option<String>,
        network: PublicAudience,
    ) -> Result<Vec<DriveEntry>, NodeError> {
        let mut audience = self.drive_audience(reader, public, None, group.as_deref(), network)?;
        if let Some(group) = group {
            let allowed: Vec<String> =
                serde_json::from_str(&audience).map_err(|_| unavailable())?;
            if group.len() != 64 || !allowed.contains(&group) {
                return Ok(Vec::new());
            }
            audience = serde_json::to_string(&[group]).map_err(|_| unavailable())?;
        }
        self.drive_read(|c, owner| {
            let sql = "SELECT d.id,d.name,d.size,d.revision,d.modified,'',d.digest,
                max(g.account=?5) + 2*max(g.account='public:lan') +
                4*max(g.account='public:reachable') +
                8*max(g.account NOT IN (?5,'public:lan','public:reachable')) FROM drive_v1 d
                JOIN drive_grant_v1 g ON g.owner=d.owner AND g.id=d.id
                WHERE d.owner=?1 AND g.account IN (SELECT value FROM json_each(?2))
                AND g.expires>?3 AND d.trash=0 AND d.secret IS NOT NULL
                GROUP BY d.id UNION ALL SELECT id,name,size,1,modified,space,digest,8 FROM drive_archive_v1
                WHERE owner=?1 AND space IN (SELECT value FROM json_each(?2))
                ORDER BY 1 LIMIT 21 OFFSET ?4";
            let mut stmt = c.prepare(sql)?;
            let bindings = params![
                owner,
                audience,
                super::super::node::now_millis() as i64,
                offset,
                reader
            ];
            let rows = stmt.query_map(bindings, |r| {
                Ok(DriveEntry {
                    sha256: Some(hex::encode(r.get::<_, [u8; 32]>(6)?)),
                    access_mask: r.get(7)?,
                    id: r.get(0)?,
                    parent: r.get(5)?,
                    name: r.get(1)?,
                    size: nonnegative(r, 2)?,
                    revision: r.get(3)?,
                    modified: r.get(4)?,
                    folder: false,
                    shared: true,
                    replicas: 0,
                })
            })?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })
    }
    fn authorized_object(
        &self,
        reader: &str,
        public: &crate::identity::device::PublicIdentity,
        id: &str,
        revision: i64,
        capability: Option<&str>,
        network: PublicAudience,
    ) -> Option<Object> {
        let uuid = Uuid::parse_str(id).ok()?;
        let audience = match capability {
            Some(grant) => serde_json::to_string(&[grant]).ok()?,
            None => self
                .drive_audience(reader, public, Some(id), None, network)
                .ok()?,
        };
        self.drive_read(|c,owner|{
            let sql="SELECT d.size,d.secret,d.digest FROM drive_v1 d JOIN drive_grant_v1 g
                ON g.owner=d.owner AND g.id=d.id WHERE d.owner=?1 AND d.id=?2 AND d.revision=?3
                AND d.trash=0 AND g.account IN (SELECT value FROM json_each(?4)) AND g.expires>?5
                UNION ALL SELECT size,secret,digest FROM drive_archive_v1
                WHERE owner=?1 AND id=?2 AND ?3=1 AND space IN (SELECT value FROM json_each(?4)) LIMIT 1";
            let args=params![owner,id,revision,audience,super::super::node::now_millis() as i64];
            Ok(c.query_row(sql,args,|r|Ok(Object{
                id:uuid,size:nonnegative(r,0)?,key:r.get(1)?,digest:r.get(2)?,
            }))?)
        }).ok()
    }
    pub(in crate::node) async fn serve_drive(self: &Arc<Self>, ch: &mut Channel, bytes: &[u8]) {
        let Ok(_permit) = SERVERS.try_acquire() else {
            return;
        };
        if bytes.len() > 256 {
            return;
        }
        let Ok(req) = serde_json::from_slice::<Request>(bytes) else {
            return;
        };
        let Some(reader) = self.authenticated_peer_account(ch) else {
            return;
        };
        let Some(lease) = self.feature_lease(super::super::OptionalFeature::DriveSharing) else {
            if matches!(req, Request::List(_) | Request::Group(_, _)) {
                let _ = timeout(Duration::from_secs(1), ch.send(SHARING_OFF)).await;
            }
            return;
        };
        crate::node::feature_registry::serve(lease, self.serve_enabled_drive(ch, req, reader))
            .await;
    }

    async fn serve_enabled_drive(self: &Arc<Self>, ch: &mut Channel, req: Request, reader: String) {
        let link = super::super::direct_service::DirectLink::new(self, ch, false);
        let audience = || {
            use super::super::direct_service::DirectScope;
            let Some(link) = &link else {
                return PublicAudience::default();
            };
            PublicAudience {
                lan: link.permits_scope(self, DirectScope::Lan),
                reachable: link.permits_scope(self, self.direct_scope(DirectScope::AllEligible)),
            }
        };
        let network = audience();
        let _ = timeout(TIME, async {
            let node = self.clone();
            let who = reader.clone();
            let public = ch.peer_identity().clone();
            match req {
                Request::Range(..)
                | Request::Retain(..)
                | Request::Retrieve(..)
                | Request::Release(..) => return None,
                Request::List(offset) | Request::Group(_, offset) => {
                    let group = if let Request::Group(group, _) = req {
                        Some(group)
                    } else {
                        None
                    };
                    let rows = tokio::task::spawn_blocking(move || {
                        node.shared_entries(&who, &public, offset, group, network)
                    })
                    .await
                    .ok()?
                    .ok()?;
                    if network != audience()
                        || self.authenticated_peer_account(ch).as_ref() != Some(&reader)
                    {
                        return None;
                    }
                    ch.send(&serde_json::to_vec(&rows).ok()?).await.ok()?;
                }
                request @ (Request::Get(..) | Request::Link(..)) => {
                    let (id, revision, capability) = match request {
                        Request::Get(id, revision) => (id, revision, None),
                        Request::Link(id, secret) => {
                            let (publisher, object, reader) =
                                (self.clone(), id.clone(), reader.clone());
                            let (grant, revision) = tokio::task::spawn_blocking(move || {
                                publisher.claim_link(&object, &reader, &secret)
                            })
                            .await
                            .ok()??;
                            (id, revision, Some(grant))
                        }
                        _ => return None,
                    };
                    let access = capability.clone();
                    let key = id.clone();
                    let record = tokio::task::spawn_blocking(move || {
                        node.authorized_object(
                            &who,
                            &public,
                            &key,
                            revision,
                            access.as_deref(),
                            network,
                        )
                    })
                    .await
                    .ok()??;
                    let mut file =
                        tokio::fs::File::open(self.drive_root().join(record.id.to_string()))
                            .await
                            .ok()?;
                    let key = mesh_storage::EncryptionKey::from_derived_key(record.key);
                    let mut left = record.size;
                    let mut frame = vec![0; BLOCK + 16];
                    if network != audience()
                        || self.authenticated_peer_account(ch).as_ref() != Some(&reader)
                    {
                        return None;
                    }
                    ch.send(&serde_json::to_vec(&(left, record.digest)).ok()?)
                        .await
                        .ok()?;
                    while left > 0 {
                        let len = left.min(BLOCK as u64) as usize;
                        let mut nonce = [0; mesh_storage::NONCE_SIZE];
                        file.read_exact(&mut nonce).await.ok()?;
                        file.read_exact(&mut frame[..len + 16]).await.ok()?;
                        let plain =
                            mesh_storage::decrypt_data(&frame[..len + 16], &nonce, &key).ok()?;
                        let public = ch.peer_identity().clone();
                        let (node, who, key) = (self.clone(), reader.clone(), id.clone());
                        let access = capability.clone();
                        if !tokio::task::spawn_blocking(move || {
                            node.authorized_object(
                                &who,
                                &public,
                                &key,
                                revision,
                                access.as_deref(),
                                network,
                            )
                            .is_some()
                        })
                        .await
                        .ok()?
                            || network != audience()
                            || self.authenticated_peer_account(ch).as_ref() != Some(&reader)
                        {
                            return None;
                        }
                        for part in plain.chunks(32 * 1024) {
                            ch.send(part).await.ok()?;
                        }
                        left -= len as u64;
                    }
                }
            }
            Some(())
        })
        .await;
    }
    fn current_drive_sibling(&self, peer: &crate::discovery::PeerRecord) -> bool {
        !self.runtime_work.is_closed()
            && self.certified_sibling(&peer.public)
            && self
                .routing_peer(&peer.public.user_id())
                .is_some_and(|current| {
                    current.addr == peer.addr
                        && current.public == peer.public
                        && !current.post_office
                        && current.account_id == peer.account_id
                })
    }

    pub(super) async fn drive_request(
        &self,
        source: &str,
        device: &str,
        req: Request,
    ) -> Result<Channel, FetchError> {
        let mut ch = if source == "office"
            && let Some((key, addr)) = self.pinned_store(device)?
        {
            if !self.relay_allowed(&key) {
                return Err(FetchError::Source);
            }
            let ch = self
                .privacy_dial(addr, &key)
                .await
                .map_err(|_| FetchError::Source)?;
            if !self.relay_allowed(ch.peer_identity())
                || self.pinned_store(device)? != Some((key, addr))
            {
                return Err(FetchError::Source);
            }
            ch
        } else {
            let peer = self
                .routing_peer(device)
                .filter(|p| {
                    if p.post_office {
                        source == "office" && self.relay_allowed(&p.public)
                    } else {
                        p.account_id.as_deref() == Some(source)
                    }
                })
                .ok_or(FetchError::Source)?;
            let mut dial = self.privacy_dial(peer.addr, &peer.public).await;
            // Linking can fill all sibling sockets with initial sync. Only
            // wait after a local rejection, before sending any request. A
            // wake does not reserve capacity or authorize a different route.
            // Permit one turnover of the four sibling sockets. Competing
            // initial transfers can reclaim a just-released slot. Every
            // admission is still covered by the same request deadline.
            for _ in 0..4 {
                if peer.post_office
                    || !dial
                        .as_ref()
                        .is_err_and(crate::node::session_pool::DialFailure::peer_busy)
                    || source != self.account_id()
                {
                    break;
                }
                #[cfg(test)]
                self.trace_account_client(&peer.public, || "drive_peer_capacity".into());
                if !self.sessions.wait_for_peer_socket(&peer.public).await
                    || !self.current_drive_sibling(&peer)
                {
                    return Err(FetchError::Source);
                }
                #[cfg(test)]
                self.trace_account_client(&peer.public, || "drive_peer_released".into());
                dial = self.privacy_dial(peer.addr, &peer.public).await;
            }
            let ch = dial.map_err(|_| FetchError::Source)?;
            if (!peer.post_office
                && self.authenticated_peer_account(&ch).as_deref() != Some(source))
                || (peer.post_office && !self.relay_allowed(ch.peer_identity()))
            {
                return Err(FetchError::Source);
            }
            ch
        };
        let mut bytes = PREFIX.to_vec();
        bytes.extend(serde_json::to_vec(&req).map_err(|_| FetchError::Source)?);
        ch.send(&bytes).await.map_err(|_| FetchError::Source)?;
        Ok(ch)
    }
    pub async fn drive_browse(
        &self,
        source: &str,
        device: &str,
        offset: u32,
    ) -> Result<DrivePage, NodeError> {
        self.drive_browse_scope(source, device, offset, None).await
    }
    pub async fn drive_browse_scope(
        &self,
        source: &str,
        device: &str,
        offset: u32,
        group: Option<String>,
    ) -> Result<DrivePage, NodeError> {
        self.drive_reader(source, device, group)
            .ok_or_else(unavailable)?
            .page(offset)
            .await
    }

    pub(in crate::node) async fn read_drive_page(
        &self,
        source: &str,
        device: &str,
        offset: u32,
        group: Option<String>,
    ) -> Result<DrivePage, NodeError> {
        let request = match group {
            Some(group)
                if source != "office"
                    && group.len() == 64
                    && group.bytes().all(|b| b.is_ascii_hexdigit()) =>
            {
                Request::Group(group, offset)
            }
            Some(_) => return Err(unavailable()),
            None => Request::List(offset),
        };
        timeout(Duration::from_secs(10), async {
            // The responder admits sockets after authentication. Its initial
            // sync may still own all slots just after one opens locally.
            // Retry only an idempotent sibling listing lost before the first
            // reply. Never replay a GET, a link, a protocol error or a denial.
            let sibling = if source == self.account_id() && matches!(request, Request::List(_)) {
                self.routing_peer(device)
            } else {
                None
            };
            let mut delays = [100, 300].into_iter();
            let bytes = loop {
                let mut ch = Box::pin(self.drive_request(source, device, request.clone())).await?;
                match ch.recv().await {
                    Ok(bytes) => break bytes,
                    Err(crate::transport::TransportError::Io(error))
                        if matches!(
                            error.kind(),
                            std::io::ErrorKind::UnexpectedEof
                                | std::io::ErrorKind::ConnectionReset
                                | std::io::ErrorKind::ConnectionAborted
                                | std::io::ErrorKind::BrokenPipe
                        ) =>
                    {
                        let peer = sibling.as_ref().ok_or_else(unavailable)?;
                        let delay = delays.next().ok_or_else(unavailable)?;
                        drop(ch);
                        #[cfg(test)]
                        self.trace_account_client(&peer.public, || {
                            "drive_listing_interrupted".into()
                        });
                        tokio::time::sleep(Duration::from_millis(delay)).await;
                        if !self.current_drive_sibling(peer) {
                            return Err(unavailable());
                        }
                    }
                    Err(_) => return Err(unavailable()),
                }
            };
            if bytes.as_slice() == SHARING_OFF && source != "office" {
                return Ok(DrivePage {
                    sharing_disabled: true,
                    ..Default::default()
                });
            }
            if bytes.len() > 48 * 1024 {
                return Err(unavailable());
            }
            let mut entries: Vec<DriveEntry> =
                serde_json::from_slice(&bytes).map_err(|_| unavailable())?;
            if entries.len() > 21
                || entries.iter().any(|e| {
                    e.folder
                        || e.sha256.as_ref().is_some_and(|d| {
                            d.len() != 64 || !d.bytes().all(|b| b.is_ascii_hexdigit())
                        })
                        || e.size > 64 << 30
                        || Uuid::parse_str(&e.id).is_err()
                        || name_ok(&e.name).is_err()
                })
            {
                return Err(unavailable());
            }
            let more = crate::node::catalog::take_page(&mut entries, 20);
            Ok(DrivePage {
                entries,
                more,
                bytes: 0,
                ..Default::default()
            })
        })
        .await
        .map_err(|_| unavailable())?
    }
    pub async fn drive_download(
        &self,
        source: &str,
        device: &str,
        id: String,
        revision: i64,
        path: &Path,
        guard: impl FnMut(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError> + Send,
    ) -> Result<(), NodeError> {
        self.download_sources(
            std::iter::once((
                source.to_owned(),
                device.to_owned(),
                Request::Get(id, revision),
            )),
            path,
            None,
            guard,
        )
        .await
    }
    /// Read one reviewed file. Reject a different length at the header,
    /// before reserving storage or writing any body bytes.
    pub async fn drive_fetch_exact(
        &self,
        source: DriveSource,
        sha256: String,
        size: u64,
        path: &Path,
        guard: impl FnMut(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError> + Send,
    ) -> Result<(), NodeError> {
        self.drive_fetch_checked(source, Vec::new(), Some(sha256), Some(size), path, guard)
            .await
    }

    /// Each alternate must independently authorize the same content. Local IO
    /// and session failures stop the transfer instead of contacting another host.
    pub async fn drive_fetch(
        &self,
        primary: DriveSource,
        alternatives: Vec<DriveSource>,
        sha256: Option<String>,
        path: &Path,
        guard: impl FnMut(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError> + Send,
    ) -> Result<(), NodeError> {
        self.drive_fetch_checked(primary, alternatives, sha256, None, path, guard)
            .await
    }

    async fn drive_fetch_checked(
        &self,
        primary: DriveSource,
        alternatives: Vec<DriveSource>,
        sha256: Option<String>,
        size: Option<u64>,
        path: &Path,
        guard: impl FnMut(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError> + Send,
    ) -> Result<(), NodeError> {
        let digest = sha256
            .map(|hex| {
                hex::decode(hex)
                    .ok()
                    .and_then(|bytes| <[u8; 32]>::try_from(bytes).ok())
                    .ok_or_else(unavailable)
            })
            .transpose()?;
        if alternatives.len() > 7 || (!alternatives.is_empty() && digest.is_none()) {
            return Err(unavailable());
        }
        let sources = std::iter::once(primary)
            .chain(alternatives)
            .map(|h| (h.source, h.device, Request::Get(h.id, h.revision)));
        self.download_sources(
            sources,
            path,
            digest.map(|digest| DownloadPin { digest, size }),
            guard,
        )
        .await
    }

    // One activation and one deadline for all attempts. The host may revoke
    // access before invoking its callback, including during final publication.
    pub(super) async fn download_sources(
        &self,
        sources: impl Iterator<Item = (String, String, Request)> + Send,
        path: &Path,
        pin: Option<DownloadPin>,
        mut guard: impl FnMut(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError> + Send,
    ) -> Result<(), NodeError> {
        let lease = self
            .feature_lease(crate::node::OptionalFeature::Drive)
            .ok_or_else(unavailable)?;
        let _permit = self.runtime_work.admit().ok_or_else(unavailable)?;
        let mut cancellation = lease.clone();
        let deadline = tokio::time::Instant::now() + TIME;
        let mut guarded = |commit: &mut dyn FnMut() -> Result<(), NodeError>| {
            guard(&mut || {
                if lease.has_changed().unwrap_or(true) {
                    return Err(unavailable());
                }
                commit()
            })
        };
        for (source, device, request) in sources {
            guarded(&mut || Ok(()))?;
            let work = self.download_request(&source, &device, request, path, pin, &mut guarded);
            // Once persist_noclobber succeeds the result is committed. Do not
            // turn it into a failure if the service closes on the same poll.
            let result = tokio::select! {
                biased;
                _ = cancellation.changed() => return Err(unavailable()),
                result = tokio::time::timeout_at(deadline, work) => result.map_err(|_| unavailable())?,
            };
            match result {
                Err(FetchError::Source) => continue,
                other => return other.map_err(Into::into),
            }
        }
        Err(unavailable())
    }
    async fn download_request(
        &self,
        source: &str,
        device: &str,
        request: Request,
        path: &Path,
        pinned: Option<DownloadPin>,
        mut guard: impl FnMut(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError> + Send,
    ) -> Result<(), FetchError> {
        timeout(TIME, async {
            // A silent direct source must leave time for the next candidate.
            // Offices can stage a complete snapshot before returning a header.
            let mut ch = timeout(
                Duration::from_secs(10),
                self.drive_request(source, device, request),
            )
            .await
            .map_err(|_| FetchError::Source)??;
            let header = timeout(
                if source == "office" {
                    TIME
                } else {
                    Duration::from_secs(10)
                },
                ch.recv(),
            )
            .await
            .map_err(|_| FetchError::Source)?
            .map_err(|_| FetchError::Source)?;
            let (left, expected): (u64, [u8; 32]) =
                serde_json::from_slice(&header).map_err(|_| FetchError::Source)?;
            if pinned.is_some_and(|pin| {
                pin.digest != expected || pin.size.is_some_and(|size| size != left)
            }) {
                return Err(FetchError::Source);
            }
            let parent = path.parent().ok_or_else(unavailable)?;
            if left > 64 << 30
                || crate::storage::space::available_bytes(parent).map_err(io)? < left + (64 << 20)
            {
                return Err(invalid("Insufficient space or oversized file").into());
            }
            let mut file = crate::node::content::StagedWrite::new(parent).map_err(io)?;
            let mut verifier = BlobStreamVerifier::new(left);
            let mut reader = crate::node::content::FrameReader::variable(left);
            while let Some(part) = timeout(Duration::from_secs(10), reader.next(&mut ch))
                .await
                .map_err(|_| FetchError::Source)?
                .map_err(|_| FetchError::Source)?
            {
                guard(&mut || Ok(()))?;
                verifier.push(&part).map_err(|_| FetchError::Source)?;
                file.output.write_all(&part).await.map_err(io)?;
            }
            verifier.finish(&expected).map_err(|_| FetchError::Source)?;
            let mut tmp = Some(file.finish().await.map_err(io)?);
            guard(&mut || {
                tmp.take()
                    .ok_or_else(unavailable)?
                    .persist_noclobber(path)
                    .map_err(|e| io(e.error))
            })
            .map_err(FetchError::Terminal)
        })
        .await
        .map_err(|_| FetchError::Source)?
    }
}
