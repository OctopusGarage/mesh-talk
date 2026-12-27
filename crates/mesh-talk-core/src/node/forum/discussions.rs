//! Discussion eligibility is independent of presence and post frames.
mod direct;
mod management;
mod relay;
mod selective;
mod sync;
use super::{
    Channel, EXCHANGE_TIMEOUT, ForumLink, ForumSharingScope, Node, NodeError, unavailable,
};
use crate::{
    identity::account::AccountPublic,
    node::{
        DiscussionChoices, DiscussionComment, DiscussionIntent, DiscussionPage, DiscussionSnapshot,
        DiscussionState, OptionalFeature, feature_registry,
    },
    transport::TransportError,
};
pub use direct::DiscussionTurn;
use mesh_talk_protocol::forum::{PAGE_SIZE, discussion::*};
use std::sync::{Arc, atomic::Ordering};
use tokio::sync::watch;

pub struct DiscussionSession<'a> {
    node: &'a Arc<Node>,
    lease: watch::Receiver<bool>,
    privacy_revision: u64,
    sharing: u64,
    consent: u64,
    history_revision: u64,
    authorization: DiscussionAuthorization,
}

#[derive(Clone)]
struct DiscussionAuthorization {
    host: Option<watch::Receiver<()>>,
    board: Option<Arc<dyn Fn() -> bool + Send + Sync>>,
}

impl Node {
    /// Install before the desktop host guard. A failed subscription must
    /// disable sessions. Non-desktop hosts can use the feature lease alone.
    pub fn set_discussion_authorization(&self, changes: Option<watch::Receiver<()>>) {
        let _ = self.forum_catalog.authorization.set(changes);
    }

    // A registered desktop host retains old development data for inspection.
    // It never starts or answers the previous public protocols.
    fn legacy_network(&self) -> bool {
        self.forum_catalog.authorization.get().is_none()
    }

    pub fn discussion_session(self: &Arc<Self>) -> Option<DiscussionSession<'_>> {
        let lease = self.feature_lease(OptionalFeature::Forum)?;
        let authorization = match self.forum_catalog.authorization.get() {
            Some(changes) => {
                let mut current = changes.clone()?;
                current.borrow_and_update();
                Some(current)
            }
            None => None,
        };
        self.direct_host_available().then(|| DiscussionSession {
            authorization: DiscussionAuthorization {
                host: authorization,
                board: None,
            },
            node: self,
            lease,
            privacy_revision: self.privacy.generation.load(Ordering::Acquire),
            sharing: self.forum_catalog.sharing_epoch(),
            history_revision: self.device_sync_policy_snapshot().1,
            consent: self.forum_catalog.discussion_epoch.load(Ordering::Acquire),
        })
    }

    pub(in crate::node) async fn serve_discussion(self: &Arc<Self>, channel: &mut Channel) {
        if !self.legacy_network() {
            return;
        }
        let _ = tokio::time::timeout(EXCHANGE_TIMEOUT, async {
            let session = self.discussion_session().ok_or_else(unavailable)?;
            let link = ForumLink::new(self, channel, false)?;
            link.send(self, channel, SUPPORTED, true).await?;
            let request = Request::decode(&channel.recv().await.map_err(|_| unavailable())?)
                .ok_or_else(unavailable)?;
            if !session.current() || !link.authorized(self, true) {
                return Err(unavailable());
            }
            let relay =
                matches!(request, Request::Grant { .. }).then(|| self.forum_store.relay_epoch());
            let response = session.response(&link, &request)?;
            let bytes = response.encode().ok_or_else(unavailable)?;
            channel
                .send_if(&bytes, |commit| {
                    // Re-read the exact selection at disclosure. Never reveal a
                    // page assembled before consent, closure or route changed.
                    if !session.current()
                        || !link.authorized(self, true)
                        || session.response(&link, &request).ok().as_ref() != Some(&response)
                    {
                        return Err(TransportError::AdmissionDenied);
                    }
                    if let Some(epoch) = relay {
                        return self
                            .forum_store
                            .admit_relay(epoch, commit)
                            .ok_or(TransportError::AdmissionDenied)?;
                    }
                    commit()
                })
                .await
                .map_err(|_| unavailable())
        })
        .await;
    }
}

fn account(key: Id) -> String {
    AccountPublic { ed25519_pub: key }.account_id()
}

impl DiscussionSession<'_> {
    /// The host also ties work dispatched to profile workers to its exact
    /// board visit. The guard must be a synchronous generation check only.
    pub fn for_board(mut self, current: impl Fn() -> bool + Send + Sync + 'static) -> Self {
        self.authorization.board = Some(Arc::new(current));
        self
    }

    fn current(&self) -> bool {
        self.authorization
            .board
            .as_ref()
            .is_none_or(|guard| guard())
            && self
                .authorization
                .host
                .as_ref()
                .is_none_or(|guard| !guard.has_changed().unwrap_or(true))
            && !self.lease.has_changed().unwrap_or(true)
            && !self.node.runtime_work.is_closed()
            && self.node.direct_host_available()
            && self.node.privacy.generation.load(Ordering::Acquire) == self.privacy_revision
            && self.node.forum_catalog.sharing_epoch() == self.sharing
            && self
                .node
                .forum_catalog
                .discussion_epoch
                .load(Ordering::Acquire)
                == self.consent
    }
    fn allows(&self, author: Id) -> bool {
        self.current() && self.node.carry_author_allowed(&account(author))
    }

    /// These local methods run on the host's profile worker.
    pub fn publish(
        &self,
        id: [u8; 16],
        text: &str,
        images: &[Vec<u8>],
        markdown: bool,
        policy: Policy,
    ) -> Result<Post, NodeError> {
        if !self.current() {
            return Err(unavailable());
        }
        let n = self.node;
        let cert = n.account.certify(&n.identity.public().ed25519_pub);
        let original = n.forum_store.publish_with_policy(
            &n.identity,
            &cert,
            id,
            text,
            images,
            (markdown, Some(policy), || self.current()),
        )?;
        n.note_account_local_change();
        n.note_forum_catalog_change();
        Ok(Post::from(&original))
    }

    pub fn snapshot(&self, post: Post) -> Result<Option<DiscussionSnapshot>, NodeError> {
        if !self.allows(post.author) {
            return Err(unavailable());
        }
        let mut view = self.node.forum_store.discussion_snapshot(post)?;
        let restricted = self
            .node
            .privacy
            .state
            .read()
            .expect("privacy lock")
            .as_ref()
            .is_none_or(|state| state.policy.has_personal_restrictions());
        if let Some(active) = view.as_mut()
            && active.state == DiscussionState::Active
            && restricted
        {
            self.node
                .forum_store
                .visible_votes(active, |actor| self.allows(actor))?;
        }
        if !self.allows(post.author) {
            return Err(unavailable());
        }
        Ok(view)
    }

    fn active(&self, post: Post) -> Result<Grant, NodeError> {
        if !self.allows(post.author) {
            return Err(unavailable());
        }
        self.node
            .forum_store
            .discussion_snapshot(post)?
            .filter(|v| v.state == DiscussionState::Active && self.allows(post.author))
            .map(|v| v.grant)
            .ok_or_else(unavailable)
    }

    /// A policy change retires outstanding sessions, including this one.
    pub fn set_choices(&self, post: Post, choices: DiscussionChoices) -> Result<(), NodeError> {
        // Withdrawal can still authorize an opted-in carrier to return
        // the closing proof. Always allow the user to retire that choice.
        let grant = if choices == DiscussionChoices::default() {
            self.snapshot(post)?.ok_or_else(unavailable)?.grant
        } else {
            self.active(post)?
        };
        self.node
            .forum_store
            .choose_discussion(&grant.id(), choices, || self.allows(post.author))?;
        self.node
            .forum_catalog
            .discussion_epoch
            .fetch_add(1, Ordering::AcqRel);
        self.node.forum_catalog.discussion_changed.notify_one();
        Ok(())
    }

    pub fn write(
        &self,
        post: Post,
        intent: [u8; 16],
        input: &DiscussionIntent,
    ) -> Result<Id, NodeError> {
        let grant = self.active(post)?;
        let n = self.node;
        let cert = n.account.certify(&n.identity.public().ed25519_pub);
        if let DiscussionIntent::Comment {
            reply_to: Some(target),
            ..
        } = input
        {
            let parent = n.forum_store.comment_author(&grant.id(), target)?;
            if !self.allows(parent) {
                return Err(unavailable());
            }
        }
        let id = n.forum_store.write_discussion(
            &n.identity,
            &cert,
            grant.id(),
            intent,
            input,
            || self.allows(post.author),
        )?;
        n.forum_catalog.discussion_changed.notify_one();
        Ok(id)
    }

    pub fn comments(
        &self,
        post: Post,
        after: Option<Id>,
    ) -> Result<Vec<DiscussionComment>, NodeError> {
        Ok(self.comment_page(post, after)?.comments)
    }

    /// Advance over the scanned IDs even if a whole window was hidden.
    /// Parent excerpts are always derived from currently visible headers.
    pub fn comment_page(&self, post: Post, after: Option<Id>) -> Result<DiscussionPage, NodeError> {
        let grant = self.active(post)?;
        let page = self
            .node
            .forum_store
            .discussion_comments(&grant.id(), after)?;
        self.visible_comment_page(post, page)
    }

    fn visible_comment_page(
        &self,
        post: Post,
        mut page: DiscussionPage,
    ) -> Result<DiscussionPage, NodeError> {
        page.comments.retain_mut(|row| {
            if row
                .parent
                .as_ref()
                .is_some_and(|parent| !self.allows(parent.actor))
            {
                row.parent = None;
            }
            self.allows(row.actor)
        });
        if !self.allows(post.author) {
            return Err(unavailable());
        }
        Ok(page)
    }

    /// One content-free invalidation source for the active desktop board.
    pub fn subscribe_views(&self) -> watch::Receiver<()> {
        self.node.forum_store.discussion_views.subscribe()
    }

    /// Schedule a bounded reconciliation using the same queue as activation.
    pub fn refresh(&self, post: Post) -> Result<(), NodeError> {
        let view = self.snapshot(post)?.ok_or_else(unavailable)?;
        if view.state != DiscussionState::Active
            || !(view.choices.carry || view.choices.participate)
            || self.node.forum_effective_scope(true) == ForumSharingScope::Off
        {
            return Err(unavailable());
        }
        self.node.forum_catalog.discussion_changed.notify_one();
        Ok(())
    }

    fn route(&self, link: &ForumLink, audience: Audience) -> bool {
        match audience {
            Audience::Lan => link.direct.permits_scope(self.node, ForumSharingScope::Lan),
            Audience::AllEligible => link.authorized(self.node, false),
        }
    }

    fn sibling(&self, link: &ForumLink) -> bool {
        let proof = link.direct.announcement();
        self.node
            .forum_sibling_current(&proof.public(), Some(proof), self.history_revision)
    }

    fn known(&self, post: Post) -> Result<mesh_talk_protocol::forum::ForumSummary, NodeError> {
        let store = &self.node.forum_store;
        if post.author == self.node.account.public().ed25519_pub {
            Ok(store.record(post.id)?.ok_or_else(unavailable)?.0)
        } else {
            store
                .known_account_summary(&post.author, post.id)?
                .ok_or_else(unavailable)
        }
    }

    fn eligible_offers(&self, link: &ForumLink, after: Option<Id>) -> Result<Vec<Id>, NodeError> {
        let lan = self.route(link, Audience::Lan);
        Ok(self
            .node
            .forum_store
            .offer_candidates(after)?
            .into_iter()
            .filter(|(_, author, scope)| {
                (*scope == Audience::AllEligible || lan) && self.allows(*author)
            })
            .map(|(id, _, _)| id)
            .collect())
    }

    fn served_revision(
        &self,
        post: Post,
        revision: u64,
        digest: Id,
    ) -> Result<Option<mesh_talk_protocol::forum::ForumSummary>, NodeError> {
        if !self.allows(post.author) {
            return Ok(None);
        }
        let store = &self.node.forum_store;
        let own = post.author == self.node.account.public().ed25519_pub;
        let live = if own {
            store
                .record(post.id)?
                .filter(|(_, body)| body.is_some())
                .map(|(s, _)| s)
        } else {
            store
                .carried_body(&post.author, post.id, &digest)?
                .map(|(s, _)| s)
        };
        let Some(s) = live else { return Ok(None) };
        if s.revision != revision
            || s.digest != digest
            || s.withdrawn
            || (own
                && s.certificate.device_ed25519_pub != self.node.identity.public().ed25519_pub
                && !store.hosting()?)
        {
            return Ok(None);
        }
        Ok(Some(s))
    }

    fn response(&self, link: &ForumLink, request: &Request) -> Result<Response, NodeError> {
        let store = &self.node.forum_store;
        match *request {
            Request::History {
                post,
                grant,
                cursor,
            } => {
                if !self.sibling(link) {
                    return Err(unavailable());
                }
                let active = self.active(post)?;
                if active.id() != grant || !self.route(link, active.policy.audience) {
                    return Err(unavailable());
                }
                Ok(Response::History(store.history_page(&grant, cursor)?))
            }
            Request::Offers { after } => Ok(Response::Offers(
                self.eligible_offers(link, after)?
                    .into_iter()
                    .take(PAGE_SIZE)
                    .collect(),
            )),
            Request::Grant {
                post,
                revision,
                digest,
            } => {
                let none = Response::Grant(None);
                let Some(s) = self.served_revision(post, revision, digest)? else {
                    return Ok(none);
                };
                let Some(view) = self.snapshot(post)? else {
                    return Ok(none);
                };
                if view.state != DiscussionState::Active
                    || !view.grant.matches(&s)
                    || !self.route(link, view.grant.policy.audience)
                {
                    return Ok(none);
                }
                Ok(Response::Grant(Some(Box::new(view.grant))))
            }
        }
    }

    fn can_request(&self, link: &ForumLink, request: &Request) -> bool {
        if !self.current() || !link.authorized(self.node, false) {
            return false;
        }
        match request {
            Request::History { post, grant, .. } => {
                self.sibling(link)
                    && self.active(*post).is_ok_and(|active| {
                        active.id() == *grant && self.route(link, active.policy.audience)
                    })
            }
            Request::Offers { .. } => true,
            Request::Grant {
                post,
                revision,
                digest,
            } => {
                let author = account(post.author);
                if !self.allows(post.author) {
                    return false;
                }
                let exact = |s: &mesh_talk_protocol::forum::ForumSummary| {
                    !s.withdrawn && s.revision == *revision && s.digest == *digest
                };
                self.known(*post).is_ok_and(|s| exact(&s))
                    && (link.direct.account_id() == author
                        || self
                            .node
                            .forum_store
                            .carry_source(&author, post.id)
                            .ok()
                            .flatten()
                            .is_some_and(|(s, p)| p == link.direct.device_id() && exact(&s)))
            }
        }
    }

    async fn request(
        &self,
        device: &str,
        request: Request,
    ) -> Result<(ForumLink, Response), NodeError> {
        let node = self.node;
        let _permit = node.runtime_work.admit().ok_or_else(unavailable)?;
        feature_registry::during(
            &self.lease,
            tokio::time::timeout(EXCHANGE_TIMEOUT, async {
                if !self.current() {
                    return Err(unavailable());
                }
                let (link, mut channel) = node.forum_open(device, false).await?;
                if !self.can_request(&link, &request) {
                    return Err(unavailable());
                }
                link.send(node, &mut channel, PROBE, false).await?;
                if channel.recv().await.map_err(|_| unavailable())? != SUPPORTED {
                    return Err(unavailable());
                }
                let bytes = request.encode().ok_or_else(unavailable)?;
                channel
                    .send_if(&bytes, |commit| {
                        if !self.can_request(&link, &request) {
                            return Err(TransportError::AdmissionDenied);
                        }
                        commit()
                    })
                    .await
                    .map_err(|_| unavailable())?;
                let data = channel.recv().await.map_err(|_| unavailable())?;
                if !self.can_request(&link, &request) {
                    return Err(unavailable());
                }
                Ok((link, Response::decode(&data).ok_or_else(unavailable)?))
            }),
        )
        .await
        .ok_or_else(unavailable)?
        .map_err(|_| unavailable())?
    }

    pub async fn offers(&self, device: &str, after: Option<Id>) -> Result<Vec<Id>, NodeError> {
        match self.request(device, Request::Offers { after }).await?.1 {
            Response::Offers(ids) if ids.first().is_none_or(|id| Some(*id) > after) => Ok(ids),
            _ => Err(unavailable()),
        }
    }

    /// Explicitly pull one bounded page from a linked device. Both devices
    /// must have joined the discussion. A full page permits another call.
    pub async fn pull_history(&self, device: &str, post: Post) -> Result<bool, NodeError> {
        let grant = self.active(post)?.id();
        let n = self.node;
        let public = n
            .roster
            .lock()
            .expect("roster lock")
            .get(device)
            .ok_or_else(unavailable)?
            .public
            .clone();
        let source = public.ed25519_pub;
        let cursor = n.forum_store.history_progress(&grant, &source)?;
        let request = Request::History {
            post,
            grant,
            cursor,
        };
        let (link, response) = self.request(device, request).await?;
        let Response::History(page) = response else {
            return Err(unavailable());
        };
        if link.direct.announcement().public() != public {
            return Err(unavailable());
        }
        let guard = n.privacy.gate.clone().read_owned().await;
        let lease = self.lease.clone();
        let authorization = self.authorization.clone();
        let privacy_revision = self.privacy_revision;
        let (sharing, consent, history_revision) =
            (self.sharing, self.consent, self.history_revision);
        n.account_blocking(move |node| {
            let _guard = guard;
            let _commit = node
                .account_sync_commit
                .lock()
                .expect("account sync commit");
            let session = DiscussionSession {
                node: &node,
                authorization,
                lease,
                privacy_revision,
                sharing,
                consent,
                history_revision,
            };
            if !session.sibling(&link) || !session.allows(post.author) {
                return Err(unavailable());
            }
            let active = session.active(post)?;
            for (op, _) in &page.records {
                let signer = op.signer.device_ed25519_pub;
                if signer != node.identity.public().ed25519_pub
                    && !node.linked_devices().iter().any(|dev| {
                        dev.public.ed25519_pub == signer
                            && node.forum_sibling_current(&dev.public, None, history_revision)
                    })
                {
                    return Err(unavailable());
                }
            }
            node.forum_store
                .merge_history(&grant, &source, cursor, &page, || {
                    session.allows(post.author)
                        && session.sibling(&link)
                        && session.route(&link, active.policy.audience)
                })?;
            if !page.records.is_empty() {
                node.forum_catalog.discussion_changed.notify_one();
            }
            Ok(page.records.len() == HISTORY_PAGE)
        })
        .await
    }

    pub async fn join(&self, device: &str, post: Post) -> Result<DiscussionState, NodeError> {
        let known = self.known(post)?;
        let request = Request::Grant {
            post,
            revision: known.revision,
            digest: known.digest,
        };
        let (link, response) = self.request(device, request).await?;
        let Response::Grant(Some(grant)) = response else {
            return Err(unavailable());
        };
        let _policy = self.node.privacy.gate.read().await;
        if !grant.matches(&known) || !self.route(&link, grant.policy.audience) {
            return Err(unavailable());
        }
        Ok(self.node.forum_store.join_discussion(&grant, || {
            self.allows(post.author) && self.route(&link, grant.policy.audience)
        })?)
    }
}
