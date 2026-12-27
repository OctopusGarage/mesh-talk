//! One negotiated exchange, with an independent export in each direction.
//! A matching reply names an index on this socket, never a private post ID.
use super::*;
mod carrier;
use crate::node::forum_store::discussion::{Access, Import, Source};
use exchange::{Frame, MAX_OFFERS, Offers, Scan, TURN_BYTES};
use mesh_talk_protocol::forum::ForumSummary;
type Result<T> = std::result::Result<T, NodeError>;

#[derive(Debug, Default)]
pub struct DiscussionTurn {
    /// Continue the offer scan before returning to busy discussions.
    pub next: Option<Scan>,
    /// At least one matched source has more ordered evidence.
    pub pending: bool,
    pub matched: usize,
    /// Newly requested rows committed here, excluding confirmation replays.
    pub received: usize,
    pub bytes: usize,
}

impl DiscussionSession<'_> {
    fn permitted(&self, link: &ForumLink) -> bool {
        self.current()
            && link.direct.account_id() != self.node.account_id()
            && link.authorized(self.node, true)
    }

    fn offered_page(&self, link: &ForumLink, start: u16) -> Result<Offers> {
        let offers = self.eligible_offers(link, None)?;
        let after = start as usize;
        Ok(Offers {
            more: offers.len() > after + PAGE_SIZE,
            ids: offers.into_iter().skip(after).take(PAGE_SIZE).collect(),
        })
    }

    fn access(&self, link: &ForumLink, id: &Id) -> Result<Option<Access>> {
        Ok(self.node.forum_store.exchange_access(id)?.filter(|a| {
            self.allows(a.grant.post.author) && self.route(link, a.grant.policy.audience)
        }))
    }

    /// Start with Scan::default(). A new scan always rechecks durable
    /// per-device coverage. Only the transient offer offsets are reset.
    pub async fn exchange(&self, device: &str, scan: Scan) -> Result<DiscussionTurn> {
        self.exchange_turn(device, scan, *uuid::Uuid::new_v4().as_bytes(), &mut false)
            .await
    }

    pub(super) async fn exchange_turn(
        &self,
        device: &str,
        scan: Scan,
        sweep: [u8; 16],
        negotiated: &mut bool,
    ) -> Result<DiscussionTurn> {
        let node = self.node;
        let _work = node.runtime_work.admit().ok_or_else(unavailable)?;
        feature_registry::during(
            &self.lease,
            tokio::time::timeout(EXCHANGE_TIMEOUT, async {
                if !self.current() || !node.forum_store.exchange_enabled()? {
                    return Err(unavailable());
                }
                // A legacy peer can still exchange its own records. Never
                // downgrade after either side has started a negotiated turn.
                for (probe, supported, carry) in [
                    (exchange::CARRY_PROBE, exchange::CARRY_SUPPORTED, true),
                    (exchange::PROBE, exchange::SUPPORTED, false),
                ] {
                    let (link, mut channel) = node.forum_open(device, true).await?;
                    if !self.permitted(&link) {
                        return Err(unavailable());
                    }
                    link.send(node, &mut channel, probe, true).await?;
                    let response =
                        tokio::time::timeout(std::time::Duration::from_secs(3), channel.recv())
                            .await;
                    if !matches!(response,Ok(Ok(ref bytes)) if bytes==supported) {
                        if !self.permitted(&link) {
                            return Err(unavailable());
                        }
                        continue;
                    }
                    *negotiated = true;
                    let mut conn = Connection::new(self, link, &mut channel);
                    let start = if carry {
                        Frame::StartCarry(scan, sweep)
                    } else {
                        Frame::Start(scan)
                    };
                    conn.send(start, None, || true).await?;
                    return conn.run(scan, true, carry.then_some(sweep)).await;
                }
                Err(unavailable())
            }),
        )
        .await
        .ok_or_else(unavailable)?
        .map_err(|_| unavailable())?
    }
}

impl Node {
    pub(in crate::node) async fn serve_discussion_exchange(
        self: &Arc<Self>,
        channel: &mut Channel,
        carry: bool,
    ) {
        if !self.legacy_network() {
            return;
        }
        let _ = tokio::time::timeout(EXCHANGE_TIMEOUT, async {
            let session = self.discussion_session().ok_or_else(unavailable)?;
            let link = ForumLink::new(self, channel, false)?;
            if !session.permitted(&link) {
                return Err(unavailable());
            }
            let supported = if carry {
                exchange::CARRY_SUPPORTED
            } else {
                exchange::SUPPORTED
            };
            link.send(self, channel, supported, true).await?;
            let mut conn = Connection::new(&session, link, channel);
            let (scan, sweep) = match conn.recv().await? {
                Frame::Start(scan) if !carry => (scan, None),
                Frame::StartCarry(scan, sweep) if carry => (scan, Some(sweep)),
                _ => return Err(unavailable()),
            };
            conn.run(scan, false, sweep).await
        })
        .await;
    }
}

struct Connection<'a, 'n> {
    session: &'a DiscussionSession<'n>,
    link: ForumLink,
    channel: &'a mut Channel,
    result: DiscussionTurn,
}

impl<'a, 'n> Connection<'a, 'n> {
    fn new(session: &'a DiscussionSession<'n>, link: ForumLink, channel: &'a mut Channel) -> Self {
        Self {
            session,
            link,
            channel,
            result: DiscussionTurn {
                bytes: exchange::PROBE.len() + exchange::SUPPORTED.len(),
                ..Default::default()
            },
        }
    }
    fn charge(&mut self, bytes: usize) -> Result<()> {
        self.result.bytes += bytes;
        if self.result.bytes > TURN_BYTES {
            return Err(unavailable());
        }
        Ok(())
    }
    async fn recv(&mut self) -> Result<Frame> {
        let bytes = self.channel.recv().await.map_err(|_| unavailable())?;
        self.charge(bytes.len())?;
        if !self.session.permitted(&self.link) {
            return Err(unavailable());
        }
        Frame::decode(&bytes).ok_or_else(unavailable)
    }
    async fn send(
        &mut self,
        frame: Frame,
        access: Option<&Access>,
        exact: impl Fn() -> bool + Send,
    ) -> Result<()> {
        let bytes = frame.encode().ok_or_else(unavailable)?;
        self.charge(bytes.len())?;
        let (session, link) = (self.session, &self.link);
        self.channel
            .send_if(&bytes, move |commit| {
                if !session.permitted(link)
                    || access.is_some_and(|a| {
                        session.access(link, &a.grant.id()).ok().flatten().as_ref() != Some(a)
                    })
                    || !exact()
                {
                    return Err(TransportError::AdmissionDenied);
                }
                commit()
            })
            .await
            .map_err(|_| unavailable())
    }

    async fn run(
        mut self,
        mut scan: Scan,
        initiator: bool,
        sweep: Option<[u8; 16]>,
    ) -> Result<DiscussionTurn> {
        let mut previous = None;
        for (offer, start) in [
            (initiator, &mut scan.outbound),
            (!initiator, &mut scan.inbound),
        ] {
            if *start == MAX_OFFERS {
                continue;
            }
            let (page, pick) = if offer {
                let session = self.session;
                let link = self.link.clone();
                let page = session.offered_page(&link, *start)?;
                self.send(Frame::Offers(page.clone()), None, || {
                    session.offered_page(&link, *start).ok().as_ref() == Some(&page)
                })
                .await?;
                let pick = self.recv().await?;
                (page, pick)
            } else {
                let Frame::Offers(page) = self.recv().await? else {
                    return Err(unavailable());
                };
                let mut pick = Frame::Skip;
                let mut access = None;
                for (index, id) in page.ids.iter().enumerate() {
                    if Some(*id) == previous {
                        continue;
                    }
                    if let Some(a) = self.session.access(&self.link, id)? {
                        pick = match a.closure.as_ref() {
                            Some(proof) => Frame::Closed(index as u8, Box::new(proof.clone())),
                            None => Frame::Pick(index as u8),
                        };
                        access = Some(a);
                        break;
                    }
                }
                self.send(pick.clone(), access.as_ref(), || true).await?;
                (page, pick)
            };
            if usize::from(*start) + page.ids.len() + usize::from(page.more)
                > usize::from(MAX_OFFERS)
            {
                return Err(unavailable());
            }
            let index = match &pick {
                Frame::Skip => {
                    *start = if page.more {
                        *start + PAGE_SIZE as u16
                    } else {
                        MAX_OFFERS
                    };
                    continue;
                }
                Frame::Pick(i) | Frame::Closed(i, _) => *i as usize,
                _ => return Err(unavailable()),
            };
            let id = *page.ids.get(index).ok_or_else(unavailable)?;
            if previous == Some(id) {
                return Err(unavailable());
            }
            previous = Some(id);
            *start = if page.more || index + 1 < page.ids.len() {
                *start + index as u16 + 1
            } else {
                MAX_OFFERS
            };
            let a = self
                .session
                .access(&self.link, &id)?
                .ok_or_else(unavailable)?;
            if offer && !a.choices.advertise {
                return Err(unavailable());
            }
            if let Frame::Closed(_, proof) = pick {
                if offer {
                    self.apply(&a, Change::Closure(proof)).await?;
                    if sweep.is_some() {
                        let session = self.session;
                        let link = self.link.clone();
                        self.send(Frame::ClosureStored, None, || {
                            session.allows(a.grant.post.author)
                                && session.route(&link, a.grant.policy.audience)
                        })
                        .await?;
                    }
                } else if sweep.is_some() && self.recv().await? != Frame::ClosureStored {
                    return Err(unavailable());
                }
                continue;
            }
            if a.closure.is_some() {
                return Err(unavailable());
            }
            self.result.matched += 1;
            let own = self.session.node.account.public().ed25519_pub;
            let peer = self.link.direct.certificate().account_ed25519_pub;
            for send in [offer, !offer] {
                if send {
                    self.export(&a, own, None).await?;
                    if let Some(sweep) = sweep {
                        self.offer_actors(&a, sweep).await?;
                    }
                } else {
                    self.import(&a, peer, None).await?;
                    if sweep.is_some() {
                        self.select_actor(&a).await?;
                    }
                }
            }
        }
        if scan.outbound < MAX_OFFERS || scan.inbound < MAX_OFFERS {
            self.result.next = Some(scan);
        }
        Ok(self.result)
    }

    async fn export(&mut self, a: &Access, actor: Id, offered: Option<Cursor>) -> Result<bool> {
        let Frame::Since(since, repair) = self.recv().await? else {
            return Err(unavailable());
        };
        if offered.is_none() && !a.choices.participate {
            self.send(Frame::Paused, Some(a), || true).await?;
            return Ok(false);
        }
        let session = self.session;
        let store = &session.node.forum_store;
        let id = a.grant.id();
        let page = store.inventory(&id, &actor, since, repair)?;
        if offered.is_some_and(|tip| tip != page.tip) {
            return Err(unavailable());
        }
        self.send(Frame::Inventory(page.clone()), Some(a), || {
            session.allows(actor)
                && store.inventory(&id, &actor, since, repair).ok().as_ref() == Some(&page)
        })
        .await?;
        let Frame::Need(needed) = self.recv().await? else {
            return Err(unavailable());
        };
        let rows = store.export_evidence(&id, &actor, &page, &needed)?;
        self.send(Frame::Records(rows.clone()), Some(a), || {
            session.allows(actor)
                && store
                    .export_evidence(&id, &actor, &page, &needed)
                    .ok()
                    .as_ref()
                    == Some(&rows)
        })
        .await?;
        let Frame::Stored(end) = self.recv().await? else {
            return Err(unavailable());
        };
        if Some(end) != page.end() {
            return Err(unavailable());
        }
        self.result.pending |= end != page.tip;
        Ok(end != page.tip)
    }
    async fn import(&mut self, a: &Access, actor: Id, offered: Option<Cursor>) -> Result<()> {
        let cert = self.link.direct.certificate();
        let source = Source {
            grant: a.grant.id(),
            actor,
            sender: cert.account_ed25519_pub,
            device: cert.device_ed25519_pub,
        };
        let session = self.session;
        let store = &session.node.forum_store;
        let (expected, repair) = store.peer_since(source)?;
        self.send(Frame::Since(expected, repair), Some(a), || {
            session.allows(actor)
        })
        .await?;
        let page = match self.recv().await? {
            Frame::Paused if offered.is_none() => return Ok(()),
            Frame::Inventory(page) if offered.is_none_or(|tip| tip == page.tip) => page,
            _ => return Err(unavailable()),
        };
        let needed = store.peer_need(source, expected, &page)?;
        self.send(Frame::Need(needed.clone()), Some(a), || {
            session.allows(actor)
        })
        .await?;
        let Frame::Records(rows) = self.recv().await? else {
            return Err(unavailable());
        };
        let count = rows.len();
        let tip = page.tip;
        let end = self
            .apply(
                a,
                Change::Page(Box::new(Import {
                    source,
                    expected,
                    repair,
                    page,
                    needed,
                    rows,
                })),
            )
            .await?;
        self.result.received += count;
        self.result.pending |= end != tip;
        self.send(Frame::Stored(end), Some(a), || session.allows(actor))
            .await
    }
}

enum Change {
    Closure(Box<ForumSummary>),
    Page(Box<Import>),
}

impl Connection<'_, '_> {
    // No network waits under the policy gate or the database writer. The
    // blocking job owns its permit, and losing the caller retires its commit.
    async fn apply(&self, a: &Access, change: Change) -> Result<Cursor> {
        let s = self.session;
        let node = s.node;
        let gate = node.privacy.gate.clone().read_owned().await;
        let link = self.link.clone();
        let access = a.clone();
        let (sharing, consent, privacy_revision, history_revision) =
            (s.sharing, s.consent, s.privacy_revision, s.history_revision);
        let lease = s.lease.clone();
        let authorization = s.authorization.clone();
        let (cancel, _live) = tokio::sync::oneshot::channel::<()>();
        node.account_blocking(move |node| {
            let _gate = gate;
            let session = DiscussionSession {
                node: &node,
                lease,
                authorization,
                sharing,
                consent,
                privacy_revision,
                history_revision,
            };
            let id = access.grant.id();
            if !session.permitted(&link) || session.access(&link, &id)?.as_ref() != Some(&access) {
                return Err(unavailable());
            }
            // The gate pins the local sharing scope. Only in-memory checks
            // may re-enter from inside the transaction.
            let allowed = || {
                !cancel.is_closed()
                    && session.allows(access.grant.post.author)
                    && session.route(&link, access.grant.policy.audience)
            };
            match change {
                Change::Page(page) => {
                    let (end, changed) = node
                        .forum_store
                        .merge_peer(&page, || allowed() && session.allows(page.source.actor))?;
                    if changed && access.choices.carry {
                        node.forum_catalog.discussion_changed.notify_one();
                    }
                    Ok(end)
                }
                Change::Closure(proof) => {
                    node.forum_store.accept_closure(&id, &proof, allowed)?;
                    if access.choices.carry {
                        node.forum_catalog.discussion_changed.notify_one();
                    }
                    Ok(Cursor::default())
                }
            }
        })
        .await
    }
}
