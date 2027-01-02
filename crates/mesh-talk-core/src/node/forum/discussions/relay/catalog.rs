use super::*;

impl DiscussionSession<'_> {
    pub(super) fn match_access(
        &self,
        link: &ForumLink,
        id: Id,
        manual: bool,
    ) -> Result<Option<RelayAccess>> {
        Ok(self.node.forum_store.relay_access(id)?.filter(|a| {
            let grant = &a.view.grant;
            self.allows(grant.post.author)
                && self.route(link, grant.audience)
                && if manual {
                    a.view.state == DiscussionState::Active
                } else {
                    a.automatic()
                }
        }))
    }
}

impl Connection<'_, '_> {
    async fn offers(&mut self, offset: usize) -> Result<Offers> {
        let epoch = self.epoch();
        let page = self
            .profile(move |s, link, _| {
                Ok(s.node
                    .forum_store
                    .selective_offers(offset, |author, audience| {
                        s.allows(author) && s.route(&link, audience)
                    })?)
            })
            .await?;
        self.send(Frame::Offers(page.clone()), epoch).await?;
        Ok(page)
    }

    async fn pick(
        &mut self,
        offers: &Offers,
        filter: Option<Id>,
        previous: Option<Id>,
    ) -> Result<Option<usize>> {
        let ids = offers.ids.clone();
        let epoch = self.epoch();
        let pick = self
            .profile(move |s, link, _| {
                for (i, id) in ids.into_iter().enumerate() {
                    if Some(id) == previous || filter.is_some_and(|target| id != target) {
                        continue;
                    }
                    if s.match_access(&link, id, filter.is_some())?.is_some() {
                        return Ok(Some(i));
                    }
                }
                Ok(None)
            })
            .await?;
        self.send(pick.map_or(Frame::Skip, |i| Frame::Pick(i as u8)), epoch)
            .await?;
        Ok(pick)
    }

    /// A single match per offer direction. A reader-only connection never
    /// sends an offer, interest key, closure or object in the reverse direction.
    pub(super) async fn run(
        mut self,
        mut scan: Scan,
        initiator: bool,
        read_only: bool,
        filter: Option<Id>,
        sweep: [u8; 16],
    ) -> Result<DiscussionTurn> {
        let mut previous = None;
        for (offer, start) in [
            (initiator, &mut scan.outbound),
            (!initiator, &mut scan.inbound),
        ] {
            if *start == MAX_OFFERS {
                continue;
            }
            let epoch = self.epoch();
            let (page, pick) = if offer {
                let page = self.offers(*start as usize).await?;
                let pick = match self.recv().await? {
                    Frame::Skip => None,
                    Frame::Pick(i) => Some(i as usize),
                    _ => return Err(unavailable()),
                };
                (page, pick)
            } else {
                let Frame::Offers(page) = self.recv().await? else {
                    return Err(unavailable());
                };
                let end = *start as usize + page.ids.len();
                if end > MAX_OFFERS as usize || (page.more && end == MAX_OFFERS as usize) {
                    return Err(unavailable());
                }
                let pick = self.pick(&page, filter, previous).await?;
                (page, pick)
            };
            let Some(i) = pick else {
                *start = if page.more {
                    *start + PAGE_SIZE as u16
                } else {
                    MAX_OFFERS
                };
                continue;
            };
            let id = *page.ids.get(i).ok_or_else(unavailable)?;
            if previous == Some(id) || self.epoch() != epoch {
                return Err(unavailable());
            }
            previous = Some(id);
            *start = if !read_only && (page.more || i + 1 < page.ids.len()) {
                *start + i as u16 + 1
            } else {
                MAX_OFFERS
            };
            let access = self
                .profile(move |s, link, _| s.match_access(&link, id, filter.is_some()))
                .await?;
            if offer && access.as_ref().is_none_or(|a| !a.view.advertise) {
                // Advertising alone cannot start a pull or export.
                self.send(Frame::Skip, epoch).await?;
                continue;
            }
            let access = access.ok_or_else(unavailable)?;
            if !self.open_match(&access, offer, read_only, epoch).await? {
                continue;
            }
            self.result.matched += 1;
            let grant = &access.view.grant;
            if offer {
                self.export(grant, sweep).await?
            } else {
                self.import(grant, !read_only).await?
            }
            if !read_only {
                if offer {
                    self.import(grant, true).await?
                } else {
                    self.export(grant, sweep).await?
                }
            }
        }
        if scan.outbound < MAX_OFFERS || scan.inbound < MAX_OFFERS {
            self.result.next = Some(scan);
        }
        Ok(self.result)
    }

    async fn open_match(
        &mut self,
        access: &RelayAccess,
        offer: bool,
        read_only: bool,
        epoch: u64,
    ) -> Result<bool> {
        for send in [offer, !offer] {
            if send {
                if let Some(proof) = &access.closure {
                    if !access.automatic() {
                        return Err(unavailable());
                    }
                    self.send(Frame::Closed(Box::new(proof.clone())), epoch)
                        .await?;
                    if self.recv().await? != Frame::Stored {
                        return Err(unavailable());
                    }
                    return Ok(false);
                }
                self.send(Frame::Open, epoch).await?;
            } else {
                match self.recv().await? {
                    Frame::Open => {}
                    Frame::Skip if !offer => return Ok(false),
                    Frame::Closed(proof) if !(read_only && offer) => {
                        let grant = access.view.grant.clone();
                        if access.closure.as_ref() != Some(proof.as_ref()) {
                            self.profile(move |s, link, current| {
                                Ok(s.node.forum_store.accept_selective_closure(
                                    &grant,
                                    &proof,
                                    !read_only,
                                    || {
                                        current()
                                            && s.allows(grant.post.author)
                                            && s.route(&link, grant.audience)
                                    },
                                )?)
                            })
                            .await?;
                        }
                        self.send(Frame::Stored, self.epoch()).await?;
                        return Ok(false);
                    }
                    _ => return Err(unavailable()),
                }
            }
        }
        Ok(true)
    }
}
