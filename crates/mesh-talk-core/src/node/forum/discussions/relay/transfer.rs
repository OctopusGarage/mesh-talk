use super::*;
use mesh_talk_protocol::forum::discussion::selective::relay::{PAGE_IDS, can_stream_more};

impl Connection<'_, '_> {
    /// Only the supplier holds continuation keys. A new generation starts
    /// at removals again, including when the route or visibility changed.
    pub(super) async fn export(&mut self, grant: &SelectiveGrant, sweep: [u8; 16]) -> Result<()> {
        let s = self.session;
        let peer = self.link.direct.certificate();
        let key = (peer.device_ed25519_pub, grant.id());
        let recipient = peer.account_ed25519_pub;
        let catalog = &s.node.forum_catalog;
        let epoch = self.epoch();
        let network = self.link.direct.generation;
        let privacy = s.privacy_revision;
        let mut scan = catalog
            .relay_scan(key)
            .filter(|p| (p.epoch, p.network, p.privacy) == (epoch, network, privacy))
            .unwrap_or(RelayScan {
                epoch,
                privacy,
                network,
                ..Default::default()
            });
        // While another grant is catching up, a finished multi-page grant
        // must not keep restarting the same sweep. This is never a receipt.
        if scan.finished == Some(sweep) {
            return self.send(Frame::Skip, epoch).await;
        }
        scan.finished = None;
        loop {
            let policy = grant.clone();
            let stream = self.batch && scan.kind == Kind::Live;
            let RelayPage { page, next } = self
                .profile(move |s, link, _| {
                    if !s.allows(policy.post.author) || !s.route(&link, policy.audience) {
                        return Err(unavailable());
                    }
                    Ok(s.node.forum_store.relay_page(
                        &policy,
                        Some(scan.kind),
                        scan.after,
                        if scan.dense && !stream {
                            HISTORY_PAGE
                        } else {
                            PAGE_IDS
                        },
                        |actor| actor != recipient && s.allows(actor),
                    )?)
                })
                .await?;
            self.send(Frame::Page(page.clone()), epoch).await?;
            let indices = match self.recv().await? {
                Frame::BatchNeed(ids) if stream => ids,
                Frame::Need(ids) if !stream => ids,
                _ => return Err(unavailable()),
            };
            if !page.accepts_request(&indices, stream) || self.epoch() != epoch {
                return Err(unavailable());
            }
            let offered = !page.ids.is_empty();
            let page = Arc::new(page);
            // Even an empty request has one empty Items reply. Never load
            // more than four bodies or hold a database lease across I/O.
            let mut sent = 0;
            loop {
                let end = (sent + HISTORY_PAGE).min(indices.len());
                let chunk = indices[sent..end].to_vec();
                let page = page.clone();
                let policy = grant.clone();
                let items = self
                    .profile(move |s, link, _| {
                        if !s.allows(policy.post.author) || !s.route(&link, policy.audience) {
                            return Err(unavailable());
                        }
                        Ok(s.node
                            .forum_store
                            .relay_items(&policy, &page, &chunk, |actor| {
                                actor != recipient && s.allows(actor)
                            })?)
                    })
                    .await?;
                self.send(Frame::Items(items), epoch).await?;
                sent = end;
                if sent == indices.len() || !can_stream_more(self.result.bytes) {
                    break;
                }
            }
            let remaining = continuation(&page, &indices, sent, next, stream);
            // Narrow subsequent four-item offers only for dense, single-frame requests.
            let dense = !stream
                && indices.len() == HISTORY_PAGE
                && indices[HISTORY_PAGE - 1] as usize == HISTORY_PAGE - 1;
            if self.recv().await? != Frame::Stored || self.epoch() != epoch {
                return Err(unavailable());
            }
            if scan.kind == Kind::Replacements {
                scan.saw_removal |= offered;
            }
            if let Some(after) = remaining {
                scan.dense = dense;
                scan.after = Some(after);
                catalog.advance_relay(key, scan);
                self.send(Frame::Done { pending: true }, epoch).await?;
                self.result.pending = true;
                return Ok(());
            }
            scan.after = None;
            scan.dense = false;
            scan.kind = match scan.kind {
                // Both proof passes enumerate the same visible IDs. Even
                // one early hit requires the second pass for missing bodies.
                Kind::Replacements if scan.saw_removal => {
                    scan.saw_removal = false;
                    Kind::Removals
                }
                Kind::Replacements | Kind::Removals => Kind::Live,
                Kind::Live => {
                    scan.kind = Kind::Replacements;
                    scan.finished = Some(sweep);
                    catalog.advance_relay(key, scan);
                    self.send(Frame::Done { pending: false }, epoch).await?;
                    return Ok(());
                }
            };
        }
    }

    pub(super) async fn import(&mut self, grant: &SelectiveGrant, automatic: bool) -> Result<()> {
        let mut last = None;
        loop {
            let page = match self.recv().await? {
                Frame::Skip if last.is_none() => return Ok(()),
                Frame::Page(p) if last.is_none_or(|k| p.kind > k) => p,
                Frame::Done { pending }
                    if last.is_some() && (pending || last == Some(Kind::Live)) =>
                {
                    self.result.pending |= pending;
                    return Ok(());
                }
                _ => return Err(unavailable()),
            };
            last = Some(page.kind);
            let epoch = self.epoch();
            let policy = grant.clone();
            let stream = self.batch && page.kind == Kind::Live;
            let (page, indices) = self
                .profile(move |s, link, _| {
                    if s.match_access(&link, policy.id(), !automatic)?.is_none() {
                        return Err(unavailable());
                    }
                    let indices = s.node.forum_store.relay_need(&policy, &page, stream)?;
                    Ok((page, indices))
                })
                .await?;
            let request = if stream {
                Frame::BatchNeed
            } else {
                Frame::Need
            };
            self.send(request(indices.clone()), epoch).await?;
            let page = Arc::new(page);
            let mut received = 0;
            loop {
                let end = (received + HISTORY_PAGE).min(indices.len());
                let chunk = indices[received..end].to_vec();
                let page = page.clone();
                let Frame::Items(items) = self.recv().await? else {
                    return Err(unavailable());
                };
                let policy = grant.clone();
                let count = self
                    .profile(move |s, link, current| {
                        let store = &s.node.forum_store;
                        let sender = link.direct.certificate().account_ed25519_pub;
                        let allowed = || {
                            current()
                                && s.allows(policy.post.author)
                                && s.route(&link, policy.audience)
                        };
                        if !allowed()
                            || store.relay_epoch() != epoch
                            || !page.matches(&policy, &chunk, &items)
                            || items.iter().any(|item| {
                                let actor = item.header().signer.account_ed25519_pub;
                                actor == s.node.account.public().ed25519_pub || !s.allows(actor)
                            })
                        {
                            return Err(unavailable());
                        }
                        // One verified item per transaction. On failure retain
                        // earlier commits but withhold the entire page receipt.
                        let mut committed = 0;
                        for item in items {
                            let actor = item.header().signer.account_ed25519_pub;
                            if store.import_selective_if(sender, &item, automatic, || {
                                allowed() && s.allows(actor)
                            })? {
                                committed += 1;
                            }
                        }
                        Ok(committed)
                    })
                    .await?;
                self.result.received += count;
                received = end;
                if received == indices.len() || !can_stream_more(self.result.bytes) {
                    break;
                }
            }
            self.send(Frame::Stored, self.epoch()).await?;
        }
    }
}

// A full request may have left other missing IDs in this page. The
// supplier never accepts a caller-provided continuation key.
fn continuation(
    page: &Page,
    indices: &[u8],
    sent: usize,
    next: Option<Id>,
    stream: bool,
) -> Option<Id> {
    if sent < indices.len() || sent == page.request_limit(stream) {
        let i = indices[sent - 1] as usize;
        if i + 1 < page.ids.len() {
            return Some(page.ids[i]);
        }
    }
    next
}
