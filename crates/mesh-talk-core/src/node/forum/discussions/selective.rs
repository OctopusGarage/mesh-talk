//! Local selective operations and explicit linked history. The legacy
//! discussion scheduler never discovers or advertises these grants.
use super::*;
use crate::node::{
    Retention, SelectiveItem, SelectiveSnapshot, forum_store::discussion::Publication,
};
use mesh_talk_protocol::forum::discussion::selective::{
    self as wire, HistoryPage, HistoryRequest, SelectiveGrant,
};

impl DiscussionSession<'_> {
    pub fn publish_selective(
        &self,
        id: [u8; 16],
        text: &str,
        images: &[Vec<u8>],
        markdown: bool,
        audience: Audience,
    ) -> Result<Post, NodeError> {
        if !self.current() {
            return Err(unavailable());
        }
        let n = self.node;
        let cert = n.account.certify(&n.identity.public().ed25519_pub);
        let post = n.forum_store.publish_with_grant(
            &n.identity,
            &cert,
            id,
            text,
            images,
            (markdown, Some(Publication::Selective(audience)), || {
                self.current()
            }),
        )?;
        n.note_account_local_change();
        n.note_forum_catalog_change();
        Ok(Post::from(&post))
    }

    pub fn join_selective(&self, grant: &SelectiveGrant) -> Result<DiscussionState, NodeError> {
        if !self.allows(grant.post.author) {
            return Err(unavailable());
        }
        Ok(self
            .node
            .forum_store
            .join_selective(grant, || self.allows(grant.post.author))?)
    }

    pub fn selective_snapshot(&self, post: Post) -> Result<Option<SelectiveSnapshot>, NodeError> {
        if !self.allows(post.author) {
            return Err(unavailable());
        }
        let view = self.node.forum_store.selective_snapshot(post)?;
        if !self.allows(post.author) {
            return Err(unavailable());
        }
        Ok(view)
    }

    pub fn set_selective_choices(
        &self,
        grant: &SelectiveGrant,
        participate: bool,
        advertise: bool,
    ) -> Result<(), NodeError> {
        self.set_reviewed_choices(grant, participate, advertise, self.relay_generation())
    }

    pub fn set_reviewed_choices(
        &self,
        grant: &SelectiveGrant,
        participate: bool,
        advertise: bool,
        generation: u64,
    ) -> Result<(), NodeError> {
        if self.node.forum_store.choose_selective(
            grant.post,
            grant.id(),
            participate,
            advertise,
            || {
                self.current()
                    && generation == self.relay_generation()
                    && ((!participate && !advertise) || self.allows(grant.post.author))
            },
        )? {
            self.node
                .forum_catalog
                .discussion_epoch
                .fetch_add(1, Ordering::AcqRel);
            self.node.forum_store.selective_work.notify_one();
        }
        Ok(())
    }

    pub fn write_selective(
        &self,
        grant: &SelectiveGrant,
        intent: [u8; 16],
        input: &DiscussionIntent,
    ) -> Result<Id, NodeError> {
        let n = self.node;
        let cert = n.account.certify(&n.identity.public().ed25519_pub);
        Ok(n.forum_store
            .write_selective(&n.identity, &cert, grant, intent, input, |actor| {
                self.allows(actor)
            })?)
    }

    pub fn selective_comment_page(
        &self,
        grant: &SelectiveGrant,
        after: Option<Id>,
    ) -> Result<DiscussionPage, NodeError> {
        if !self.allows(grant.post.author) {
            return Err(unavailable());
        }
        let page = self
            .node
            .forum_store
            .selective_comments(grant.post, &grant.id(), after)?;
        self.visible_comment_page(grant.post, page)
    }

    pub fn selective_item(
        &self,
        grant: &SelectiveGrant,
        id: Id,
    ) -> Result<SelectiveItem, NodeError> {
        if !self.allows(grant.post.author) {
            return Err(unavailable());
        }
        let item = self
            .node
            .forum_store
            .selective_item(grant.post, grant.id(), id)?;
        if !self.allows(item.evidence.header().signer.account_ed25519_pub) {
            return Err(unavailable());
        }
        Ok(item)
    }

    pub fn retain_selective(
        &self,
        grant: &SelectiveGrant,
        reviewed: &SelectiveItem,
        choice: Retention,
    ) -> Result<(), NodeError> {
        let header = reviewed.evidence.header();
        self.node.forum_store.retain_selective(
            grant.post,
            grant.id(),
            header.id(),
            reviewed.generation,
            choice,
            || {
                self.current()
                    && (choice == Retention::Cached
                        || (self.allows(grant.post.author)
                            && self.allows(header.signer.account_ed25519_pub)))
            },
        )?;
        Ok(())
    }

    /// A bounded local preview. Actual transfer requires fresh peer and
    /// generation checks, even for an ID returned here.
    pub fn selective_exports(&self, grant: &SelectiveGrant) -> Result<Vec<Id>, NodeError> {
        if !self.allows(grant.post.author) {
            return Err(unavailable());
        }
        let ids = self
            .node
            .forum_store
            .selective_exports(grant, |actor| self.allows(actor))?;
        if !self.allows(grant.post.author) {
            return Err(unavailable());
        }
        Ok(ids)
    }

    /// Management remains possible after blocking, closure or loss of the
    /// reading cache. This method cannot create a new save or offer.
    pub fn stop_selective(&self, grant: Id, id: Id, remove_save: bool) -> Result<(), NodeError> {
        Ok(self
            .node
            .forum_store
            .stop_selective(grant, id, remove_save, || self.current())?)
    }

    pub fn trim_selective_cache(&self) -> Result<usize, NodeError> {
        Ok(self.node.forum_store.trim_selective(|| self.current())?)
    }

    pub fn retire_selective_exports(&self) -> Result<(), NodeError> {
        if !self.current() {
            return Err(unavailable());
        }
        self.node.forum_store.retire_selective_exports()?;
        self.node
            .forum_catalog
            .discussion_epoch
            .fetch_add(1, Ordering::AcqRel);
        Ok(())
    }

    fn history_eligible(&self, link: &ForumLink, grant: &SelectiveGrant, serving: bool) -> bool {
        self.allows(grant.post.author)
            && self.sibling(link)
            && link.authorized(self.node, serving)
            && self.route(link, grant.audience)
    }

    fn authorized_signers(&self, page: &HistoryPage) -> bool {
        let n = self.node;
        let linked = n.linked_devices();
        page.entries.iter().all(|(_, item)| {
            std::iter::once(item.header())
                .chain(item.deletion())
                .all(|op| {
                    let signer = op.signer.device_ed25519_pub;
                    signer == n.identity.public().ed25519_pub
                        || linked.iter().any(|d| {
                            d.public.ed25519_pub == signer
                                && n.forum_sibling_current(&d.public, None, self.history_revision)
                        })
                })
        })
    }

    /// Pull one page from a certified, currently linked device. Both ends
    /// must independently know this grant. No fallback to V1 history.
    pub async fn pull_selective_history(
        &self,
        device: &str,
        post: Post,
    ) -> Result<bool, NodeError> {
        let n = self.node;
        let _permit = n.runtime_work.admit().ok_or_else(unavailable)?;
        let epoch = n.forum_store.relay_epoch();
        if !self.allows(post.author) {
            return Err(unavailable());
        }
        let view = n
            .account_blocking(move |node| Ok(node.forum_store.selective_snapshot(post)?))
            .await?
            .filter(|v| v.state == DiscussionState::Active)
            .ok_or_else(unavailable)?;
        let grant = view.grant;
        let id = grant.id();
        let (link, request, page) = feature_registry::during(
            &self.lease,
            tokio::time::timeout(EXCHANGE_TIMEOUT, async {
                let (link, mut channel) = n.forum_open(device, false).await?;
                let eligible = || self.history_eligible(&link, &grant, false);
                if !eligible() {
                    return Err(unavailable());
                }
                let source = link.direct.announcement().public().ed25519_pub;
                let cursor = n
                    .account_blocking(move |node| {
                        Ok(node.forum_store.selective_progress(id, source)?)
                    })
                    .await?;
                let request = HistoryRequest {
                    post,
                    grant: id,
                    cursor,
                };
                link.send(n, &mut channel, wire::PROBE, false).await?;
                if channel.recv().await.map_err(|_| unavailable())? != wire::SUPPORTED {
                    return Err(unavailable());
                }
                let bytes = request.encode().ok_or_else(unavailable)?;
                channel
                    .send_if(&bytes, |commit| {
                        if !eligible() {
                            return Err(TransportError::AdmissionDenied);
                        }
                        n.forum_store
                            .admit_relay(epoch, commit)
                            .ok_or(TransportError::AdmissionDenied)?
                    })
                    .await
                    .map_err(|_| unavailable())?;
                let page = HistoryPage::decode(&channel.recv().await.map_err(|_| unavailable())?)
                    .ok_or_else(unavailable)?;
                if !eligible() {
                    return Err(unavailable());
                }
                Ok((link, request, page))
            }),
        )
        .await
        .ok_or_else(unavailable)?
        .map_err(|_| unavailable())??;
        let guard = n.privacy.gate.clone().read_owned().await;
        let (lease, authorization) = (self.lease.clone(), self.authorization.clone());
        let (privacy_revision, sharing, consent, history_revision) = (
            self.privacy_revision,
            self.sharing,
            self.consent,
            self.history_revision,
        );
        n.account_blocking(move |node| {
            let _guard = guard;
            let _commit = node
                .account_sync_commit
                .lock()
                .expect("account sync commit");
            let session = DiscussionSession {
                node: &node,
                lease,
                authorization,
                privacy_revision,
                sharing,
                consent,
                history_revision,
            };
            if !session.authorized_signers(&page) {
                return Err(unavailable());
            }
            let source = link.direct.announcement().public().ed25519_pub;
            node.forum_store
                .merge_selective_history(source, &request, &page, || {
                    session.history_eligible(&link, &grant, false)
                })?;
            Ok(page.entries.len() == HISTORY_PAGE)
        })
        .await
    }
}

impl Node {
    pub(in crate::node) async fn serve_selective_history(self: &Arc<Self>, channel: &mut Channel) {
        let _ = tokio::time::timeout(EXCHANGE_TIMEOUT, async {
            let session = self.discussion_session().ok_or_else(unavailable)?;
            let link = ForumLink::new(self, channel, false)?;
            if !session.current() || !session.sibling(&link) {
                return Err(unavailable());
            }
            link.send(self, channel, wire::SUPPORTED, true).await?;
            let request = HistoryRequest::decode(&channel.recv().await.map_err(|_| unavailable())?)
                .ok_or_else(unavailable)?;
            let epoch = self.forum_store.relay_epoch();
            if !session.allows(request.post.author) || !session.sibling(&link) {
                return Err(unavailable());
            }
            let (grant, page) = self
                .account_blocking(move |n| Ok(n.forum_store.selective_history(&request)?))
                .await?;
            let eligible = || session.history_eligible(&link, &grant, true);
            if !eligible() {
                return Err(unavailable());
            }
            let bytes = page.encode().ok_or_else(unavailable)?;
            channel
                .send_if(&bytes, |commit| {
                    if !eligible() || !session.authorized_signers(&page) {
                        return Err(TransportError::AdmissionDenied);
                    }
                    self.forum_store
                        .admit_relay(epoch, commit)
                        .ok_or(TransportError::AdmissionDenied)?
                })
                .await
                .map_err(|_| unavailable())
        })
        .await;
    }
}
