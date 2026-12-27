use super::*;
use mesh_talk_protocol::forum::discussion::selective::relay::PAGE_IDS;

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
            let RelayPage { page, next } = self
                .profile(move |s, link, _| {
                    if !s.allows(policy.post.author) || !s.route(&link, policy.audience) {
                        return Err(unavailable());
                    }
                    Ok(s.node.forum_store.relay_page(
                        &policy,
                        Some(scan.kind),
                        scan.after,
                        if scan.dense { HISTORY_PAGE } else { PAGE_IDS },
                        |actor| actor != recipient && s.allows(actor),
                    )?)
                })
                .await?;
            self.send(Frame::Page(page.clone()), epoch).await?;
            let Frame::Need(indices) = self.recv().await? else {
                return Err(unavailable());
            };
            if !page.accepts(&indices) || self.epoch() != epoch {
                return Err(unavailable());
            }
            let remaining = continuation(&page, &indices, next);
            // If the reader needs the entire leading batch, avoid offering
            // the same suffix up to 32 times. Widen again on the first gap.
            let dense = indices.len() == HISTORY_PAGE
                && indices[HISTORY_PAGE - 1] as usize == HISTORY_PAGE - 1;
            let offered = !page.ids.is_empty();
            let policy = grant.clone();
            let items = self
                .profile(move |s, link, _| {
                    if !s.allows(policy.post.author) || !s.route(&link, policy.audience) {
                        return Err(unavailable());
                    }
                    Ok(s.node
                        .forum_store
                        .relay_items(&policy, &page, &indices, |actor| {
                            actor != recipient && s.allows(actor)
                        })?)
                })
                .await?;
            self.send(Frame::Items(items), epoch).await?;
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
            let (page, indices) = self
                .profile(move |s, link, _| {
                    if s.match_access(&link, policy.id(), !automatic)?.is_none() {
                        return Err(unavailable());
                    }
                    let indices = s.node.forum_store.relay_need(&policy, &page)?;
                    Ok((page, indices))
                })
                .await?;
            self.send(Frame::Need(indices.clone()), epoch).await?;
            let Frame::Items(items) = self.recv().await? else {
                return Err(unavailable());
            };
            let policy = grant.clone();
            let count = self
                .profile(move |s, link, current| {
                    let store = &s.node.forum_store;
                    let sender = link.direct.certificate().account_ed25519_pub;
                    let allowed = || {
                        current() && s.allows(policy.post.author) && s.route(&link, policy.audience)
                    };
                    if !allowed()
                        || store.relay_epoch() != epoch
                        || !page.matches(&policy, &indices, &items)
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
            self.send(Frame::Stored, self.epoch()).await?;
        }
    }
}

// A full request may have left other missing IDs in this page. The
// supplier never accepts a caller-provided continuation key.
fn continuation(page: &Page, indices: &[u8], next: Option<Id>) -> Option<Id> {
    if indices.len() == HISTORY_PAGE {
        let i = indices[HISTORY_PAGE - 1] as usize;
        if i + 1 < page.ids.len() {
            return Some(page.ids[i]);
        }
    }
    next
}
