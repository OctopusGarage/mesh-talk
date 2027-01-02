//! Choices are local to this device. A paired choice uses a single profile
//! transaction, including the reviewed post ticket, slot and private save.
use super::*;
use mesh_talk_protocol::forum::{is_signed_markdown, signed_image_manifest};

#[derive(Debug, Clone, Serialize)]
pub struct PostSelection {
    pub device: String,
    pub revision: u64,
    pub ticket: [u8; 16],
}

#[derive(Debug, Clone, Serialize)]
pub struct RelayChange {
    pub target: Id,
    pub generation: u64,
    pub expected: Retention,
    pub desired: Retention,
    pub also_post: Option<PostSelection>,
    pub intent: [u8; 16],
}

pub struct RelayEntry {
    pub grant: Id,
    pub target: Option<Id>,
    pub preview: Option<String>,
    pub relay: bool,
    pub removed: bool,
    pub paused: bool,
    pub participate: bool,
    pub advertise: bool,
}

impl ForumStore {
    fn reviewed_post_on(
        &self,
        db: &Connection,
        post: Post,
        choice: &PostSelection,
    ) -> Result<ForumEntry> {
        let s = self.verified_post_on(db, post)?;
        current(s.revision == choice.revision && !s.withdrawn && post.author != self.account)?;
        let raw = encode(&s)?;
        let permission = self.carry_choice_on(db, &s, &raw)?;
        current(permission.ticket == Some(choice.ticket) && permission.enabled == Some(false))?;
        let body: String = db
            .query_row(
                "SELECT body FROM nearby_forum_reader WHERE account=?1 AND device_id=?2 AND id=?3
             AND summary=?4 AND body_revision=revision AND withdrawn=0 AND body IS NOT NULL",
                params![self.account, choice.device, post.id, raw],
                |r| r.get(0),
            )
            .optional()?
            .ok_or_else(|| reject("Review the complete post first"))?;
        signing::verify(
            &s,
            &s.certificate.device_ed25519_pub,
            &post.author,
            Some(&body),
        )?;
        Ok(ForumEntry {
            carry_ticket: permission.ticket,
            carrier: permission.provider,
            carry: permission.enabled,
            markdown: is_signed_markdown(&s, &body),
            body_revision: Some(s.revision),
            summary: s,
            body: Some(body),
            owned: false,
        })
    }

    pub(in crate::node) fn review_post_bytes(
        &self,
        post: Post,
        choice: &PostSelection,
    ) -> Result<u64> {
        self.read(|db| {
            let entry = self.reviewed_post_on(db, post, choice)?;
            let body = entry.body.as_deref().ok_or(LogError::CorruptId)?;
            let manifest = signed_image_manifest(&entry.summary, body).ok_or(LogError::CorruptId)?;
            for image in &manifest {
                current(db.query_row(
                    "SELECT EXISTS(SELECT 1 FROM nearby_forum_image_use u JOIN nearby_forum_image i
                     ON i.digest=u.digest WHERE u.body=?1 AND i.digest=?2 AND i.size=?3 AND length(i.data)=i.size)",
                    params![body, image.digest, image.bytes],
                    |r| r.get(0),
                )?)?;
            }
            let saved: bool = db.query_row(
                "SELECT EXISTS(SELECT 1 FROM nearby_forum_favorite
                WHERE account=?1 AND author=?2 AND id=?3 AND saved=?4 AND body IS NOT NULL)",
                params![self.account, post.author, post.id, encode(&entry.summary)?],
                |r| r.get(0),
            )?;
            if saved {
                return Ok(0);
            }
            let images = manifest.iter().map(|i| u64::from(i.bytes)).sum::<u64>();
            Ok(body.len() as u64 + images)
        })
    }

    pub(in crate::node) fn apply_relay_change(
        &self,
        post: Post,
        grant: Id,
        change: &RelayChange,
        allowed: impl Fn(Id) -> bool,
    ) -> Result<bool> {
        let hash: Id = Sha256::digest(pack(&(post, grant, change))?).into();
        self.write(|db| {
            current(allowed(post.author))?;
            // Only the latest receipt is retained. Older requests must still
            // pass the generation check, even after returning to the same state.
            let prior = db
                .query_row(
                    "SELECT input_hash FROM forum_selective_receipt
                 WHERE account=?1 AND device=?2 AND intent=?3",
                    params![self.account, self.device, change.intent],
                    |r| r.get::<_, Id>(0),
                )
                .optional()?;
            if let Some(prior) = prior {
                current(prior == hash)?;
                return Ok(false);
            }
            current(change.generation == self.relay_epoch() && change.expected != change.desired)?;
            let view = self.active_selective(db, post, grant)?;
            let id = change.target;
            current(self.retention_on(db, grant, id)? == change.expected)?;
            let item = self.retained_on(db, grant, id)?;
            let actor = item.header().signer.account_ed25519_pub;
            current(allowed(actor) && actor != self.account)?;
            self.retain_on(db, &view, id, change.desired)?;
            if let Some(pair) = &change.also_post {
                current(change.desired == Retention::Relay)?;
                let entry = self.reviewed_post_on(db, post, pair)?;
                current(view.grant.matches(&entry.summary))?;
                self.choose_carry_on(db, &pair.device, &entry, true, Some(pair.ticket), |_| {
                    allowed(post.author)
                })?;
            }
            db.execute(
                "INSERT OR REPLACE INTO forum_selective_receipt VALUES(?1,?2,?3,?4)",
                params![self.account, self.device, change.intent, hash],
            )?;
            current(allowed(actor) && allowed(post.author))?;
            Ok(true)
        })
    }

    /// Pin and consent management survives cache removal. Suppress text
    /// for any inaccessible actor or grant, but leave local Stop available.
    pub(in crate::node) fn relay_entries(
        &self,
        controls: bool,
        after: Option<(Id, Id)>,
        allowed: impl Fn(Id) -> bool,
    ) -> Result<Vec<RelayEntry>> {
        self.read(|db| {
            let (grant, id) = after.unwrap_or_default();
            let query = if controls {
                "SELECT c.grant_id, NULL, g.author, g.author, NULL, 0, 0,
                    g.withdrawal IS NOT NULL OR g.conflict IS NOT NULL, c.participate,c.advertise
                 FROM forum_selective_consent c CROSS JOIN forum_selective_grant g
                   ON g.account=c.account AND g.grant_id=c.grant_id
                 WHERE c.account=?1 AND c.device=?2 AND c.grant_id>?3
                 ORDER BY c.grant_id LIMIT ?4"
            } else {
                "SELECT p.grant_id,p.id,g.author,i.actor,substr(i.body,1,120),p.relay,i.deletion IS NOT NULL,
                    g.withdrawal IS NOT NULL OR g.conflict IS NOT NULL OR EXISTS(
                      SELECT 1 FROM forum_selective_item h INDEXED BY forum_selective_holds
                      WHERE h.account=p.account AND h.grant_id=p.grant_id AND h.held=1),0,0
                 FROM forum_selective_pin p CROSS JOIN forum_selective_item i
                   ON i.account=p.account AND i.id=p.id AND i.grant_id=p.grant_id
                 CROSS JOIN forum_selective_grant g ON g.account=p.account AND g.grant_id=p.grant_id
                 WHERE p.account=?1 AND p.device=?2 AND (p.grant_id,p.id)>(?3,?5)
                 ORDER BY p.grant_id,p.id LIMIT ?4"
            };
            let mut stmt = db.prepare_cached(query)?;
            let limit = PAGE_SIZE as i64 + 1;
            let args = params![self.account, self.device, grant, limit, id];
            let columns = stmt.parameter_count();
            let mut rows = stmt.query(&args[..columns])?;
            let mut entries = Vec::new();
            while let Some(r) = rows.next()? {
                let hidden = r.get::<_, bool>(7)? || !allowed(r.get(2)?) || !allowed(r.get(3)?);
                entries.push(RelayEntry {
                    grant: r.get(0)?,
                    target: r.get(1)?,
                    preview: if hidden { None } else { r.get(4)? },
                    relay: r.get(5)?,
                    removed: r.get(6)?,
                    paused: hidden || self.selective_paused.load(Ordering::Acquire),
                    participate: r.get(8)?,
                    advertise: r.get(9)?,
                });
            }
            Ok(entries)
        })
    }

    pub(in crate::node) fn retire_choice(
        &self,
        grant: Id,
        target: Option<Id>,
        generation: u64,
        forget: bool,
        allowed: impl Fn() -> bool,
    ) -> Result<()> {
        self.write(|db| {
            current(allowed() && generation == self.relay_epoch())?;
            if let Some(id) = target {
                self.stop_selective_on(db, grant, id, forget)?;
            } else {
                current(!forget)?;
                let changed = db.execute(
                    "DELETE FROM forum_selective_consent
                     WHERE account=?1 AND device=?2 AND grant_id=?3",
                    params![self.account, self.device, grant],
                )?;
                if changed != 0 {
                    self.charge_total(db, -256, 0, true)?;
                    self.selective_changed();
                }
            }
            current(allowed())
        })
    }
}
