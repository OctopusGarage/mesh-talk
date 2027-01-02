//! V3 adds one independently selected actor per direction and match.
//! Neither the actor list nor a cursor authorizes an arbitrary ID lookup.
use super::*;
use crate::node::forum_catalog::ActorScan;

impl Connection<'_, '_> {
    pub(super) async fn offer_actors(&mut self, a: &Access, sweep: [u8; 16]) -> Result<()> {
        let session = self.session;
        let catalog = &session.node.forum_catalog;
        let cert = self.link.direct.certificate();
        let recipient = cert.account_ed25519_pub;
        let grant = a.grant.id();
        let key = (cert.device_ed25519_pub, grant);
        let scan = catalog.actor_scan(key);
        if !a.choices.carry || scan.finished == Some(sweep) {
            return self.send(Frame::Paused, Some(a), || true).await;
        }

        let (mut streams, more) = session
            .node
            .account_blocking(move |node| {
                Ok(node
                    .forum_store
                    .carried_streams(&grant, &recipient, scan.after)?)
            })
            .await?;
        let last = streams.last().map(|(id, _)| *id);
        streams.retain(|(actor, _)| session.allows(*actor));
        let frame = Frame::Actors {
            streams: streams.clone(),
            more: more || scan.revisit,
        };
        self.send(frame, Some(a), || {
            streams.iter().all(|(actor, _)| session.allows(*actor))
        })
        .await?;

        let (after, remaining, partial) = match self.recv().await? {
            Frame::Skip => (last, more, false),
            Frame::Pick(i) => {
                let i = usize::from(i);
                let &(actor, tip) = streams.get(i).ok_or_else(unavailable)?;
                let partial = self.export(a, actor, Some(tip)).await?;
                (Some(actor), more || i + 1 < streams.len(), partial)
            }
            _ => return Err(unavailable()),
        };
        // Rotate even when the selected actor still has more pages. Revisit
        // it after quieter actors and avoid rescanning finished discussions
        // while other matches in the same native work item are catching up.
        let revisit = partial || scan.revisit;
        self.result.pending |= remaining || revisit;
        let next = if remaining {
            ActorScan {
                after,
                revisit,
                finished: None,
            }
        } else {
            ActorScan {
                finished: (!revisit).then_some(sweep),
                ..Default::default()
            }
        };
        catalog.advance_actors(key, next);
        Ok(())
    }

    pub(super) async fn select_actor(&mut self, a: &Access) -> Result<()> {
        let (streams, more) = match self.recv().await? {
            Frame::Paused => return Ok(()),
            Frame::Actors { streams, more } => (streams, more),
            _ => return Err(unavailable()),
        };
        self.result.pending |= more;
        let session = self.session;
        let cert = self.link.direct.certificate();
        let sender = cert.account_ed25519_pub;
        let own = session.node.account.public().ed25519_pub;
        for (i, &(actor, tip)) in streams.iter().enumerate() {
            if actor == own || actor == sender {
                return Err(unavailable());
            }
            if !session.allows(actor) {
                continue;
            }
            let source = Source {
                grant: a.grant.id(),
                actor,
                sender,
                device: cert.device_ed25519_pub,
            };
            if session.node.forum_store.has_carried_prefix(source, tip)? {
                continue;
            }
            self.result.pending |= i + 1 < streams.len();
            self.send(Frame::Pick(i as u8), Some(a), || session.allows(actor))
                .await?;
            return self.import(a, actor, Some(tip)).await;
        }
        self.send(Frame::Skip, Some(a), || true).await
    }
}
