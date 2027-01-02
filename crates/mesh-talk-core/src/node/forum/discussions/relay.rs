//! V5 and receive-only V6 share the direct connection owner, profile
//! worker, send admission and participant queue with earlier discussions.
use super::*;
use crate::node::{
    forum_catalog::RelayScan,
    forum_store::discussion::{RelayAccess, RelayPage},
};
use exchange::{MAX_OFFERS, Offers, Scan, TURN_BYTES};
use mesh_talk_protocol::forum::discussion::selective::{
    SelectiveGrant,
    relay::{BATCH_PROBE, BATCH_SUPPORTED, Frame, GrantRequest, Kind, PROBE, Page, SUPPORTED},
};
mod catalog;
mod transfer;
type Result<T> = std::result::Result<T, NodeError>;

impl DiscussionSession<'_> {
    /// Revisit eligible peers without revealing the requested grant. A
    /// receive-only reader can explicitly pull from a chosen peer instead.
    pub fn refresh_selective(&self, grant: &SelectiveGrant) -> Result<()> {
        if !self.allows(grant.post.author)
            || self.node.forum_effective_scope(true) == ForumSharingScope::Off
            || !self
                .node
                .forum_store
                .relay_access(grant.id())?
                .is_some_and(|a| a.view.grant == *grant && a.automatic())
        {
            return Err(unavailable());
        }
        self.node.forum_store.selective_work.notify_one();
        Ok(())
    }

    /// Fetch a grant from a verified source of the exact signed revision.
    pub async fn join_selective_from(&self, device: &str, post: Post) -> Result<DiscussionState> {
        let n = self.node;
        let _work = n.runtime_work.admit().ok_or_else(unavailable)?;
        feature_registry::during(
            &self.lease,
            tokio::time::timeout(EXCHANGE_TIMEOUT, async {
                if !self.allows(post.author) {
                    return Err(unavailable());
                }
                let (link, mut channel, _) = self.open_relay(device, false, false).await?;
                let mut conn = Connection::new(self, link, &mut channel, false, false)?;
                let epoch = conn.epoch();
                let request = conn
                    .profile(move |s, link, _| {
                        let known = s.known(post)?;
                        let req = GrantRequest::for_post(&known).ok_or_else(unavailable)?;
                        let peer = link.direct;
                        let author = account(post.author);
                        if peer.account_id() != author
                            && !s
                                .node
                                .forum_store
                                .carry_source(&author, post.id)?
                                .is_some_and(|(summary, provider)| {
                                    provider == peer.device_id() && summary == known
                                })
                        {
                            return Err(unavailable());
                        }
                        Ok(req)
                    })
                    .await?;
                conn.send(Frame::RequestGrant(request), epoch).await?;
                let Frame::Grant(Some(grant)) = conn.recv().await? else {
                    return Err(unavailable());
                };
                conn.profile(move |s, link, current| {
                    let allowed =
                        || current() && s.allows(post.author) && s.route(&link, grant.audience);
                    if grant.post != post || !allowed() {
                        return Err(unavailable());
                    }
                    Ok(s.node
                        .forum_store
                        .join_exact_selective(request, &grant, allowed)?)
                })
                .await
            }),
        )
        .await
        .ok_or_else(unavailable)?
        .map_err(|_| unavailable())?
    }

    /// One reader-initiated, receive-only contact. Pass the returned scan
    /// to continue through the supplier's advertised discussions.
    pub async fn pull_selective(
        &self,
        device: &str,
        post: Post,
        after: u16,
    ) -> Result<DiscussionTurn> {
        if !self.allows(post.author) || after >= MAX_OFFERS {
            return Err(unavailable());
        }
        self.relay_turn(
            device,
            Scan {
                outbound: MAX_OFFERS,
                inbound: after,
            },
            Some(post),
            *uuid::Uuid::new_v4().as_bytes(),
            &mut false,
        )
        .await
    }

    pub async fn exchange_selective(&self, device: &str, scan: Scan) -> Result<DiscussionTurn> {
        self.relay_turn(
            device,
            scan,
            None,
            *uuid::Uuid::new_v4().as_bytes(),
            &mut false,
        )
        .await
    }

    async fn open_relay(
        &self,
        device: &str,
        sharing: bool,
        mut batch: bool,
    ) -> Result<(ForumLink, Channel, bool)> {
        loop {
            if !self.current() {
                return Err(unavailable());
            }
            let (link, mut channel) = self.node.forum_open(device, sharing).await?;
            if !self.relay_peer(&link) {
                return Err(unavailable());
            }
            let (probe, expected) = if batch {
                (BATCH_PROBE, BATCH_SUPPORTED)
            } else {
                (PROBE, SUPPORTED)
            };
            link.send(self.node, &mut channel, probe, sharing).await?;
            match channel.recv().await {
                Ok(reply) if reply == expected => return Ok((link, channel, batch)),
                // Older routers close an unknown probe. Retry once on a fresh
                // authenticated channel, before Start, within the same deadline.
                Err(TransportError::Io(e))
                    if batch && e.kind() == std::io::ErrorKind::UnexpectedEof =>
                {
                    batch = false
                }
                _ => return Err(unavailable()),
            }
        }
    }

    fn relay_peer(&self, link: &ForumLink) -> bool {
        let peer = link.direct.certificate().account_ed25519_pub;
        self.allows(peer) && peer != self.node.account.public().ed25519_pub
    }

    pub(super) async fn relay_turn(
        &self,
        device: &str,
        scan: Scan,
        manual: Option<Post>,
        sweep: [u8; 16],
        negotiated: &mut bool,
    ) -> Result<DiscussionTurn> {
        let n = self.node;
        let _work = n.runtime_work.admit().ok_or_else(unavailable)?;
        feature_registry::during(
            &self.lease,
            tokio::time::timeout(EXCHANGE_TIMEOUT, async {
                if manual.is_none()
                    && !n
                        .account_blocking(|node| Ok(node.forum_store.selective_enabled()?))
                        .await?
                {
                    return Err(unavailable());
                }
                let (link, mut channel, batch) = self
                    .open_relay(device, manual.is_none(), manual.is_some())
                    .await?;
                *negotiated = true;
                let mut conn = Connection::new(self, link, &mut channel, manual.is_none(), batch)?;
                let filter = if let Some(post) = manual {
                    Some(
                        conn.profile(move |s, _, _| {
                            let view = s
                                .selective_snapshot(post)?
                                .filter(|v| v.state == DiscussionState::Active)
                                .ok_or_else(unavailable)?;
                            Ok(view.grant.id())
                        })
                        .await?,
                    )
                } else {
                    None
                };
                conn.send(
                    Frame::Start {
                        scan,
                        read_only: manual.is_some(),
                        sweep,
                    },
                    conn.epoch(),
                )
                .await?;
                conn.run(scan, true, manual.is_some(), filter, sweep).await
            }),
        )
        .await
        .ok_or_else(unavailable)?
        .map_err(|_| unavailable())?
    }
}

impl Node {
    pub(in crate::node) async fn serve_selective_relay(
        self: &Arc<Self>,
        channel: &mut Channel,
        batch: bool,
    ) {
        let Ok(_slot) = self.forum_readers.try_acquire() else {
            return;
        };
        let _ = tokio::time::timeout(EXCHANGE_TIMEOUT, async {
            let session = self.discussion_session().ok_or_else(unavailable)?;
            let link = ForumLink::new(self, channel, false)?;
            if !session.relay_peer(&link) {
                return Err(unavailable());
            }
            link.send(
                self,
                channel,
                if batch { BATCH_SUPPORTED } else { SUPPORTED },
                true,
            )
            .await?;
            let mut conn = Connection::new(&session, link, channel, true, batch)?;
            match conn.recv().await? {
                Frame::RequestGrant(req) if !batch => conn.serve_grant(req).await,
                Frame::Start {
                    scan,
                    read_only,
                    sweep,
                } if !batch || read_only => conn
                    .run(scan, false, read_only, None, sweep)
                    .await
                    .map(|_| ()),
                _ => Err(unavailable()),
            }
        })
        .await;
    }
}

struct Connection<'a, 'n> {
    session: &'a DiscussionSession<'n>,
    link: ForumLink,
    channel: &'a mut Channel,
    scope: ForumSharingScope,
    result: DiscussionTurn,
    batch: bool,
}

impl<'a, 'n> Connection<'a, 'n> {
    fn new(
        session: &'a DiscussionSession<'n>,
        link: ForumLink,
        channel: &'a mut Channel,
        sharing: bool,
        batch: bool,
    ) -> Result<Self> {
        let scope = session.node.forum_effective_scope(sharing);
        if !session.relay_peer(&link) || !link.direct.permits_scope(session.node, scope) {
            return Err(unavailable());
        }
        Ok(Self {
            session,
            link,
            channel,
            scope,
            batch,
            result: DiscussionTurn {
                bytes: PROBE.len() + SUPPORTED.len(),
                ..Default::default()
            },
        })
    }

    fn epoch(&self) -> u64 {
        self.session.node.forum_store.relay_epoch()
    }

    fn charge(&mut self, n: usize) -> Result<()> {
        self.result.bytes += n;
        if self.result.bytes > TURN_BYTES {
            return Err(unavailable());
        }
        Ok(())
    }

    async fn recv(&mut self) -> Result<Frame> {
        let raw = self.channel.recv().await.map_err(|_| unavailable())?;
        self.charge(raw.len())?;
        if !self.session.relay_peer(&self.link)
            || !self
                .link
                .direct
                .permits_scope(self.session.node, self.scope)
        {
            return Err(unavailable());
        }
        Frame::decode(&raw).ok_or_else(unavailable)
    }

    async fn send(&mut self, frame: Frame, epoch: u64) -> Result<()> {
        let raw = frame.encode().ok_or_else(unavailable)?;
        self.charge(raw.len())?;
        let (s, link, scope) = (self.session, &self.link, self.scope);
        self.channel
            .send_if(&raw, |commit| {
                if !s.relay_peer(link) || !link.direct.permits_scope(s.node, scope) {
                    return Err(TransportError::AdmissionDenied);
                }
                s.node
                    .forum_store
                    .admit_relay(epoch, commit)
                    .ok_or(TransportError::AdmissionDenied)?
            })
            .await
            .map_err(|_| unavailable())
    }

    // Own cancellation in the actual worker. The privacy lease ends before
    // the next frame. Inside a database transaction current() uses no SQL.
    async fn profile<T: Send + 'static>(
        &self,
        work: impl FnOnce(&DiscussionSession<'_>, ForumLink, &dyn Fn() -> bool) -> Result<T>
        + Send
        + 'static,
    ) -> Result<T> {
        let s = self.session;
        let guard = s.node.privacy.gate.clone().read_owned().await;
        let (lease, authorization) = (s.lease.clone(), s.authorization.clone());
        let (sharing, consent, privacy_revision, history_revision) =
            (s.sharing, s.consent, s.privacy_revision, s.history_revision);
        let (cancel, _live) = tokio::sync::oneshot::channel::<()>();
        let scope = self.scope;
        let link = self.link.clone();
        s.node
            .account_blocking(move |node| {
                let _guard = guard;
                let session = DiscussionSession {
                    node: &node,
                    lease,
                    authorization,
                    sharing,
                    consent,
                    privacy_revision,
                    history_revision,
                };
                let current = || {
                    !cancel.is_closed()
                        && session.relay_peer(&link)
                        && link.direct.permits_scope(&node, scope)
                };
                if !current() {
                    return Err(unavailable());
                }
                work(&session, link.clone(), &current)
            })
            .await
    }

    async fn serve_grant(&mut self, req: GrantRequest) -> Result<()> {
        let epoch = self.epoch();
        let grant = self
            .profile(move |s, link, _| {
                let Some(mut live) = s.served_revision(req.post, req.revision, req.digest)? else {
                    return Ok(None);
                };
                if live.certificate.account_ed25519_pub == s.node.account.public().ed25519_pub {
                    s.node.forum_serve_summary(&mut live)?;
                }
                if GrantRequest::for_post(&live) != Some(req) {
                    return Ok(None);
                }
                let view = s.selective_snapshot(req.post)?.filter(|v| {
                    v.state == DiscussionState::Active
                        && !v.paused
                        && v.grant.matches(&live)
                        && s.route(&link, v.grant.audience)
                });
                Ok(view.map(|v| Box::new(v.grant)))
            })
            .await?;
        self.send(Frame::Grant(grant), epoch).await
    }
}
