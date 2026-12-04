//! Unsolicited nearby-post reads use a fresh pinned connection to a fresh LAN route.
use super::{Node, NodeError};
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

type Channel = SecureChannel<TcpStream>;
const EXCHANGE_TIMEOUT: Duration = Duration::from_secs(15);
// One index page and at most 2048 cached IDs, plus the capability probe.
const MAX_REQUESTS: usize = 65;

fn unavailable() -> NodeError {
    NodeError::Authorization("Nearby author is unavailable or this connection is ineligible".into())
}

fn lan_routes(peer: &PeerRecord) -> impl Iterator<Item = SocketAddr> + '_ {
    peer.presence_routes(Instant::now())
        .filter(|(route, _, _)| route.source == RouteSource::Lan)
        .map(|(route, _, _)| route.addr)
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

/// Both halves of the actual socket must resolve to the same currently observed
/// physical interface. Inbound clients use ephemeral ports; their signed
/// announcement supplies the listener port for the exact roster comparison.
struct ForumLink {
    announce: Announce,
    remote: SocketAddr,
    local: SocketAddr,
    generation: u64,
}

impl ForumLink {
    fn new(node: &Node, channel: &Channel, outbound: bool) -> Result<Self, NodeError> {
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
        })
    }

    fn authorized(&self, node: &Node) -> bool {
        if *node.network_changes.borrow() != self.generation
            || !node.forum_host_available()
            || node.runtime_work.is_closed()
        {
            return false;
        }
        if !node.forum_physical_link(self.local, self.remote) {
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
        node.roster
            .lock()
            .expect("roster lock")
            .get(&self.announce.user_id)
            .is_some_and(|peer| {
                peer.public == self.announce.public()
                    && !peer.post_office
                    && peer.account_id.as_ref() == Some(&account)
                    && lan_routes(peer).any(|route| same_endpoint(route, listener))
            })
    }

    async fn send(
        &self,
        node: &Node,
        channel: &mut Channel,
        bytes: &[u8],
        serving: bool,
    ) -> Result<(), NodeError> {
        channel
            .send_if(bytes, |commit| {
                if !self.authorized(node)
                    || (serving && node.forum_store.sharing().ok() != Some(true))
                {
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

    fn forum_destination(&self, peer: &PeerRecord, scope: &[LanInterface]) -> Option<SocketAddr> {
        if !self.forum_host_available() || self.runtime_work.is_closed() || peer.post_office {
            return None;
        }
        let account = peer.account_id.as_ref()?;
        let announce = self
            .roster
            .lock()
            .expect("roster lock")
            .announcement(&peer.public)?
            .clone();
        if announce.account_id().as_ref() != Some(account) || !self.forum_policy(&announce, account)
        {
            return None;
        }
        lan_routes(peer)
            .find(|addr| addr.port() == announce.tcp_port && scope::permits(scope, *addr))
    }

    pub fn forum_peers(&self) -> Vec<String> {
        let scope = self.forum_scope();
        let peers = self.roster.lock().expect("roster lock").peers();
        peers
            .into_iter()
            .filter(|peer| self.forum_destination(peer, &scope).is_some())
            .map(|peer| peer.public.user_id())
            .collect()
    }

    async fn forum_connect(&self, device: &str) -> Result<Option<(ForumLink, Channel)>, NodeError> {
        let peer = self
            .roster
            .lock()
            .expect("roster lock")
            .get(device)
            .cloned()
            .ok_or_else(unavailable)?;
        let address = self
            .forum_destination(&peer, &self.forum_scope())
            .ok_or_else(unavailable)?;
        let mut channel = self
            .forum_dial(address, &peer.public)
            .await
            .map_err(|_| unavailable())?;
        let link = ForumLink::new(self, &channel, true)?;
        link.send(self, &mut channel, forum::PROBE, false).await?;
        // Older peers and paused authors may close after the capability probe.
        // No forum request or cache mutation has occurred at this point.
        let capability = tokio::time::timeout(Duration::from_secs(3), channel.recv()).await;
        if !matches!(capability,Ok(Ok(ref bytes)) if bytes==forum::SUPPORTED) {
            return Ok(None);
        }
        Ok(Some((link, channel)))
    }

    pub(super) async fn serve_forum(&self, channel: &mut Channel) {
        let _ = tokio::time::timeout(EXCHANGE_TIMEOUT, async {
            let link = ForumLink::new(self, channel, false)?;
            link.send(self, channel, forum::SUPPORTED, true).await?;
            for _ in 0..MAX_REQUESTS {
                let bytes = channel.recv().await.map_err(|_| unavailable())?;
                if !link.authorized(self) || !self.forum_store.sharing()? {
                    return Err(unavailable());
                }
                let response = match Request::decode(&bytes).ok_or_else(unavailable)? {
                    Request::Page { before } => Response::Page(self.forum_store.page(before)?),
                    Request::Status { known } => {
                        Response::Status(self.forum_store.changed(&known)?)
                    }
                    Request::Body {
                        id,
                        revision,
                        digest,
                    } => match self.forum_store.record(id)? {
                        Some((s, Some(body)))
                            if !s.withdrawn && s.revision == revision && s.digest == digest =>
                        {
                            Response::Body(Box::new(s), body)
                        }
                        _ => Response::Changed,
                    },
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
        if !link.authorized(self) || !channel.io_admitted() {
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
                self.forum_store.cached_ids(&link.announce.ed25519_pub)?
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
            known.retain(|(id, _)| !summaries.iter().any(|summary| summary.post_id == *id));
            for ids in known.chunks(PAGE_SIZE) {
                let Response::Status(rows) = self
                    .forum_request(
                        &link,
                        &mut channel,
                        Request::Status {
                            known: ids.to_vec(),
                        },
                    )
                    .await?
                else {
                    return Err(unavailable());
                };
                if rows.iter().any(|s| {
                    !ids.iter()
                        .any(|(id, rev)| *id == s.post_id && s.revision > *rev)
                }) {
                    return Err(unavailable());
                }
                self.cache_forum_summaries(&link, &channel, &rows).await?;
            }
            Ok(next)
        })
        .await
        .map_err(|_| unavailable())?
    }

    pub async fn fetch_forum_body(
        self: &Arc<Self>,
        device: &str,
        id: [u8; 16],
    ) -> Result<(), NodeError> {
        let _reader = self
            .forum_readers
            .acquire()
            .await
            .map_err(|_| unavailable())?;
        let _work = self.runtime_work.admit().ok_or_else(unavailable)?;
        tokio::time::timeout(EXCHANGE_TIMEOUT, async {
            let (link, mut channel) = self.forum_connect(device).await?.ok_or_else(unavailable)?;
            let expected = self
                .forum_store
                .cached_summary(&link.announce.ed25519_pub, id)?
                .ok_or_else(unavailable)?;
            let Response::Body(actual, body) = self
                .forum_request(
                    &link,
                    &mut channel,
                    Request::Body {
                        id,
                        revision: expected.revision,
                        digest: expected.digest,
                    },
                )
                .await?
            else {
                return Err(NodeError::RequestConflict);
            };
            if *actual != expected || actual.withdrawn {
                return Err(NodeError::RequestConflict);
            }
            let _guard = self.privacy.gate.read().await;
            if !link.authorized(self) || !channel.io_admitted() {
                return Err(unavailable());
            }
            let cert = link
                .announce
                .account_cert
                .as_ref()
                .ok_or_else(unavailable)?;
            self.forum_store.cache(
                &cert.device_ed25519_pub,
                &cert.account_ed25519_pub,
                &actual,
                Some(&body),
            )?;
            Ok(())
        })
        .await
        .map_err(|_| unavailable())?
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        discovery::DiscoveryVisibility,
        identity::{account::Account, device::DeviceIdentity},
        node::test_support::node_with_files,
    };
    use std::{net::Ipv4Addr, path::Path};
    use tokio::net::TcpListener;

    fn participant(
        dir: &Path,
        identity: DeviceIdentity,
        account: Account,
        own: &Announce,
        other: &Announce,
    ) -> (Arc<Node>, Arc<std::sync::atomic::AtomicBool>) {
        let (node, _, _) = node_with_files(dir, identity, account, other);
        node.configure_privacy(
            dir,
            "pw",
            own,
            Arc::new(DiscoveryVisibility::with_inventory(true, || {
                vec![LanInterface {
                    address: Ipv4Addr::LOCALHOST.into(),
                    prefix: 8,
                    index: Some(1),
                }]
            })),
        )
        .unwrap();
        let unlocked = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let host = unlocked.clone();
        node.set_forum_host_guard(move || host.load(std::sync::atomic::Ordering::Acquire));
        (node, unlocked)
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn authenticated_lan_reads_recheck_authority_and_conditional_status() {
        let author_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let reader_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let author_dir = tempfile::tempdir().unwrap();
        let reader_dir = tempfile::tempdir().unwrap();
        let (author_key, reader_key) = (DeviceIdentity::generate(), DeviceIdentity::generate());
        let (author_account, reader_account) = (Account::generate(), Account::generate());
        let author_proof = Announce::new_with_account(
            &author_key,
            &author_account,
            "a",
            author_listener.local_addr().unwrap().port(),
        );
        let reader_proof = Announce::new_with_account(
            &reader_key,
            &reader_account,
            "b",
            reader_listener.local_addr().unwrap().port(),
        );
        let (author, _) = participant(
            author_dir.path(),
            author_key,
            author_account,
            &author_proof,
            &reader_proof,
        );
        let (reader, _reader_unlocked) = participant(
            reader_dir.path(),
            reader_key,
            reader_account,
            &reader_proof,
            &author_proof,
        );
        author
            .nearby_set_sharing_if(true, |commit| commit())
            .await
            .unwrap();
        author.nearby_write(None, None, Some("original")).unwrap();
        let id = author.forum_store.page(None).unwrap()[0].1.post_id;
        let (device_secret, transport_secret) = author.identity.secret_bytes();
        let account_secret = author.account.secret_bytes();
        author.close_profile().unwrap();
        let (author, author_unlocked) = participant(
            author_dir.path(),
            DeviceIdentity::from_secret_bytes(device_secret, transport_secret),
            Account::from_secret_bytes(account_secret),
            &author_proof,
            &reader_proof,
        );
        let author_id = author.user_id();
        assert_eq!(reader.forum_peers(), vec![author_id.clone()]);
        let cold_open = Instant::now();
        assert!(reader.nearby_page(0).unwrap().0.is_empty());
        let cold_open = cold_open.elapsed();
        // A peer on a previous application version sees only the opaque probe.
        let (unsupported, ()) = tokio::join!(reader.refresh_forum_peer(&author_id), async {
            let (stream, _) = author_listener.accept().await.unwrap();
            let mut channel = author.privacy_accept(stream).await.unwrap();
            assert_eq!(channel.recv().await.unwrap(), forum::PROBE);
            channel.send(b"unsupported").await.unwrap();
            assert!(channel.recv().await.is_err());
        });
        assert_eq!(unsupported.unwrap(), None);
        let frames = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let bytes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let started = Instant::now();
        let (first, ()) = tokio::join!(reader.refresh_forum_peer(&author_id), async {
            let (stream, _) = author_listener.accept().await.unwrap();
            let mut ch = author.privacy_accept(stream).await.unwrap();
            let frames = frames.clone();
            let bytes = bytes.clone();
            ch.set_test_frame_observer(Arc::new(move |_, plaintext| {
                frames.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                // The secure frame contributes a four-byte length and 16-byte Noise tag.
                bytes.fetch_add(20 + plaintext.len(), std::sync::atomic::Ordering::Relaxed);
            }));
            author.serve_connection(ch).await;
        });
        assert_eq!(first.unwrap(), None);
        assert_eq!(frames.load(std::sync::atomic::Ordering::Relaxed), 4);
        assert_eq!(reader.forum_readers.available_permits(), 2);
        eprintln!(
            "forum loopback cold local snapshot {cold_open:?}, one-summary refresh {:?}, {} encrypted application bytes",
            started.elapsed(),
            bytes.load(std::sync::atomic::Ordering::Relaxed)
        );
        let server = tokio::spawn(
            author
                .clone()
                .run_inbound_connections_for_test(author_listener),
        );
        assert!(
            reader
                .nearby_cached_entry(&author_id, id)
                .unwrap()
                .is_none()
        );
        reader.fetch_forum_body(&author_id, id).await.unwrap();
        assert_eq!(
            reader
                .nearby_cached_entry(&author_id, id)
                .unwrap()
                .unwrap()
                .body,
            "original"
        );

        // A different device with B's verified cached copy cannot serve A's original.
        let reader_server = tokio::spawn(
            reader
                .clone()
                .run_inbound_connections_for_test(reader_listener),
        );
        reader
            .nearby_set_sharing_if(true, |commit| commit())
            .await
            .unwrap();
        let (link, mut to_reader) = author
            .forum_connect(&reader.user_id())
            .await
            .unwrap()
            .unwrap();
        let expected = author.forum_store.record(id).unwrap().unwrap().0;
        assert!(matches!(
            author
                .forum_request(
                    &link,
                    &mut to_reader,
                    Request::Body {
                        id,
                        revision: 1,
                        digest: expected.digest
                    }
                )
                .await
                .unwrap(),
            Response::Changed
        ));
        drop(to_reader);
        author
            .nearby_write(Some(id), Some(1), Some("updated"))
            .unwrap();
        assert!(matches!(
            reader.fetch_forum_body(&author_id, id).await,
            Err(NodeError::RequestConflict)
        ));
        assert_eq!(
            reader
                .nearby_cached_entry(&author_id, id)
                .unwrap()
                .unwrap()
                .body,
            "original"
        );
        reader.refresh_forum_peer(&author_id).await.unwrap();
        reader.fetch_forum_body(&author_id, id).await.unwrap();
        assert_eq!(
            reader
                .nearby_cached_entry(&author_id, id)
                .unwrap()
                .unwrap()
                .body,
            "updated"
        );

        let (_, mut active) = reader.forum_connect(&author_id).await.unwrap().unwrap();
        author
            .nearby_set_sharing_if(false, |commit| commit())
            .await
            .unwrap();
        active
            .send(&Request::Page { before: None }.encode().unwrap())
            .await
            .unwrap();
        assert!(active.recv().await.is_err());
        assert_eq!(reader.refresh_forum_peer(&author_id).await.unwrap(), None);
        assert!(reader.fetch_forum_body(&author_id, id).await.is_err());
        assert_eq!(
            reader
                .nearby_cached_entry(&author_id, id)
                .unwrap()
                .unwrap()
                .body,
            "updated"
        );
        for _ in 0..PAGE_SIZE {
            author.nearby_write(None, None, Some("newer post")).unwrap();
        }
        author.nearby_write(Some(id), Some(2), None).unwrap();
        author
            .nearby_set_sharing_if(true, |commit| commit())
            .await
            .unwrap();
        reader.refresh_forum_peer(&author_id).await.unwrap();
        assert!(
            reader
                .nearby_cached_entry(&author_id, id)
                .unwrap()
                .is_none()
        );
        assert_eq!(reader.nearby_posts().unwrap().len(), PAGE_SIZE);
        assert!(
            !reader
                .nearby_posts()
                .unwrap()
                .iter()
                .any(|post| post.id == hex::encode(id))
        );

        let (_, mut active) = reader.forum_connect(&author_id).await.unwrap().unwrap();
        author
            .set_personal_privacy_guarded(Some(&reader.account_id()), true, |commit| commit())
            .await
            .unwrap();
        active
            .send(&Request::Page { before: None }.encode().unwrap())
            .await
            .unwrap();
        assert!(active.recv().await.is_err());
        author
            .set_personal_privacy_guarded(Some(&reader.account_id()), false, |commit| commit())
            .await
            .unwrap();

        let (_, mut active) = reader.forum_connect(&author_id).await.unwrap().unwrap();
        author_unlocked.store(false, std::sync::atomic::Ordering::Release);
        active
            .send(&Request::Page { before: None }.encode().unwrap())
            .await
            .unwrap();
        assert!(active.recv().await.is_err());
        author_unlocked.store(true, std::sync::atomic::Ordering::Release);
        let (_, mut active) = reader.forum_connect(&author_id).await.unwrap().unwrap();
        author.network_changes.send_modify(|epoch| *epoch += 1);
        active
            .send(&Request::Page { before: None }.encode().unwrap())
            .await
            .unwrap();
        assert!(active.recv().await.is_err());

        let (_, mut active) = reader.forum_connect(&author_id).await.unwrap().unwrap();
        author.roster.lock().unwrap().forget(&reader_proof.public());
        author.roster.lock().unwrap().update_unscoped(
            &reader_proof,
            Ipv4Addr::LOCALHOST.into(),
            &author_id,
        );
        let original = author.forum_store.page(None).unwrap().remove(0).1;
        active
            .send(
                &Request::Body {
                    id: original.post_id,
                    revision: original.revision,
                    digest: original.digest,
                }
                .encode()
                .unwrap(),
            )
            .await
            .unwrap();
        assert!(active.recv().await.is_err());
        assert!(author.forum_peers().is_empty());
        server.abort();
        let _ = server.await;
        reader_server.abort();
        let _ = reader_server.await;
    }
}
