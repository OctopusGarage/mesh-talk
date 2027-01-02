//! Selective discussion state lives in the participant DB. Legacy grant,
//! consent, journal and inventory queries have no path to these objects.
use super::*;
use mesh_talk_protocol::forum::discussion::selective::{Evidence, HistoryPage, SelectiveGrant};
mod history;
mod items;
mod management;
pub use management::{PostSelection, RelayChange, RelayEntry};
pub(super) mod relay;
mod selections;
#[cfg(test)]
mod tests;
mod usage;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::node) enum Publication {
    Legacy(Policy),
    Selective(Audience),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SelectiveSnapshot {
    pub grant: SelectiveGrant,
    pub state: DiscussionState,
    pub participate: bool,
    pub advertise: bool,
    pub paused: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Retention {
    Cached,
    Saved,
    Relay,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelectiveItem {
    pub evidence: Evidence,
    pub retention: Retention,
    pub generation: u64,
}

impl ForumStore {
    pub(in crate::node::forum_store) fn post_key_reserved(
        &self,
        db: &Connection,
        id: [u8; 16],
    ) -> Result<bool> {
        Ok(db.query_row(
            "SELECT EXISTS(SELECT 1 FROM forum_selective_grant
             WHERE account=?1 AND author=?1 AND post=?2
            UNION ALL SELECT 1 FROM forum_discussion
             WHERE account=?1 AND author=?1 AND post=?2)",
            params![self.account, id],
            |r| r.get(0),
        )?)
    }

    pub(in crate::node::forum_store) fn issue_publication(
        &self,
        db: &Connection,
        key: &DeviceIdentity,
        s: &ForumSummary,
        policy: Publication,
    ) -> Result<()> {
        let state = match policy {
            Publication::Legacy(policy) => {
                let grant = Grant::issue(key, s, policy).ok_or(LogError::BadSignature)?;
                self.install_grant(db, &grant, s)?
            }
            Publication::Selective(audience) => {
                let grant =
                    SelectiveGrant::issue(key, s, audience).ok_or(LogError::BadSignature)?;
                self.install_selective(db, &grant, s)?
            }
        };
        current(state == DiscussionState::Active)
    }

    pub(super) fn selective_on(
        &self,
        db: &Connection,
        post: Post,
    ) -> Result<Option<SelectiveSnapshot>> {
        let mut q = db.prepare_cached(
            "SELECT g.proof,g.grant_id,g.conflict IS NOT NULL,
            g.withdrawal IS NOT NULL,
            coalesce(c.participate,0),coalesce(c.advertise,0),
            EXISTS(SELECT 1 FROM forum_selective_item i INDEXED BY forum_selective_holds
              WHERE i.account=g.account AND i.grant_id=g.grant_id AND held=1)
            FROM forum_selective_grant g
            LEFT JOIN forum_selective_consent c ON c.account=g.account
              AND c.grant_id=g.grant_id AND c.device=?4
            WHERE g.account=?1 AND g.author=?2 AND g.post=?3",
        )?;
        let mut rows = q.query(params![self.account, post.author, post.id, self.device])?;
        let Some(row) = rows.next()? else {
            return Ok(None);
        };
        let grant: SelectiveGrant = unpack(&row.get::<_, Vec<u8>>(0)?)?;
        if grant.post != post || grant.id() != row.get::<_, Id>(1)? || !grant.valid() {
            return Err(LogError::BadSignature);
        }
        let state = if row.get(3)? {
            DiscussionState::Closed
        } else if row.get(2)? {
            DiscussionState::Conflict
        } else {
            DiscussionState::Active
        };
        Ok(Some(SelectiveSnapshot {
            grant,
            state,
            participate: row.get(4)?,
            advertise: row.get(5)?,
            paused: self.selective_paused.load(Ordering::Acquire) || row.get(6)?,
        }))
    }

    pub(in crate::node) fn selective_snapshot(
        &self,
        post: Post,
    ) -> Result<Option<SelectiveSnapshot>> {
        self.read(|db| self.selective_on(db, post))
    }

    pub(super) fn active_selective(
        &self,
        db: &Connection,
        post: Post,
        id: Id,
    ) -> Result<SelectiveSnapshot> {
        self.selective_on(db, post)?
            .filter(|s| s.grant.id() == id && s.state == DiscussionState::Active)
            .ok_or_else(|| reject("Selective discussion unavailable"))
    }

    fn invalidate_selective(&self) {
        self.invalidate_discussion();
        self.invalidate_relay();
    }

    fn selective_changed(&self) {
        self.invalidate_selective();
        self.export_dirty.store(true, Ordering::Relaxed);
    }

    fn install_selective(
        &self,
        db: &Connection,
        g: &SelectiveGrant,
        s: &ForumSummary,
    ) -> Result<DiscussionState> {
        if !g.valid() || !g.matches(s) {
            return Err(LogError::BadSignature);
        }
        signing::verify(s, &s.certificate.device_ed25519_pub, &g.post.author, None)?;
        if let Some(old) = self.selective_on(db, g.post)? {
            if old.state != DiscussionState::Active || old.grant.id() == g.id() {
                return Ok(old.state);
            }
            db.execute(
                "UPDATE forum_selective_grant SET conflict=?3 WHERE account=?1 AND grant_id=?2",
                params![self.account, old.grant.id(), pack(g)?],
            )?;
            self.selective_changed();
            return Ok(DiscussionState::Conflict);
        }
        self.charge_total(db, 2048, 1024, false)?;
        db.execute(
            "INSERT INTO forum_selective_grant(account,grant_id,author,post,proof)
            VALUES(?1,?2,?3,?4,?5)",
            params![self.account, g.id(), g.post.author, g.post.id, pack(g)?],
        )?;
        self.invalidate_selective();
        Ok(DiscussionState::Active)
    }

    pub(in crate::node) fn join_selective(
        &self,
        g: &SelectiveGrant,
        allowed: impl Fn() -> bool,
    ) -> Result<DiscussionState> {
        self.write(|db| {
            let s = self.verified_post_on(db, g.post)?;
            let state = self.install_selective(db, g, &s)?;
            current(allowed())?;
            Ok(state)
        })
    }

    pub(super) fn close_selective_on(&self, db: &Connection, s: &ForumSummary) -> Result<()> {
        let Some(view) = self.selective_on(db, s.into())? else {
            return Ok(());
        };
        if view.state == DiscussionState::Closed {
            return Ok(());
        }
        Self::verify_selective_closure(&view.grant, s)?;
        self.selective_changed();
        db.execute(
            "UPDATE forum_selective_grant SET withdrawal=?3 WHERE account=?1 AND grant_id=?2",
            params![self.account, view.grant.id(), encode(s)?],
        )?;
        self.charge_total(db, 1024, -1024, true)
    }

    fn verify_selective_closure(grant: &SelectiveGrant, proof: &ForumSummary) -> Result<()> {
        if !grant.closes(proof) {
            return Err(LogError::BadSignature);
        }
        signing::verify(
            proof,
            &proof.certificate.device_ed25519_pub,
            &grant.post.author,
            None,
        )
    }

    pub(in crate::node) fn choose_selective(
        &self,
        post: Post,
        id: Id,
        participate: bool,
        advertise: bool,
        allowed: impl Fn() -> bool,
    ) -> Result<bool> {
        self.write(|db| {
            let view = self.selective_on(db, post)?.ok_or(LogError::CorruptId)?;
            current(view.grant.id() == id && allowed())?;
            if (view.participate, view.advertise) == (participate, advertise) {
                return Ok(false);
            }
            let key = params![self.account, self.device, id];
            if !participate && !advertise {
                db.execute(
                    "DELETE FROM forum_selective_consent
                     WHERE account=?1 AND device=?2 AND grant_id=?3",
                    key,
                )?;
                self.charge_total(db, -256, 0, true)?;
            } else {
                if (advertise && !view.advertise) || (participate && !view.participate) {
                    current(view.state == DiscussionState::Active && !view.paused)?;
                }
                if advertise && !view.advertise {
                    let count: i64 = db.query_row(
                        "SELECT count(*) FROM forum_selective_consent INDEXED BY forum_selective_advertised
                         WHERE account=?1 AND device=?2 AND advertise=1",
                        params![self.account, self.device],
                        |r| r.get(0),
                    )?;
                    if count >= i64::from(exchange::MAX_OFFERS) {
                        return Err(reject("Too many announced discussions"));
                    }
                }
                if !view.participate && !view.advertise {
                    self.charge_total(db, 256, 0, false)?;
                }
                db.execute(
                    "INSERT INTO forum_selective_consent VALUES(?1,?2,?3,?4,?5)
                ON CONFLICT(account,device,grant_id) DO UPDATE SET participate=?4,advertise=?5",
                    params![self.account, self.device, id, participate, advertise],
                )?;
            }
            // The session wakes the queue after retiring old consent leases.
            current(allowed())?;
            self.invalidate_selective();
            Ok(true)
        })
    }

    // A detected restore retires this device's publication authority. Private
    // saves survive. Newly linked devices have no consent rows to inherit.
    pub(in crate::node) fn retire_selective_exports(&self) -> Result<()> {
        self.pause_selective();
        self.write(|db| {
            let n = db.execute(
                "DELETE FROM forum_selective_consent WHERE account=?1 AND device=?2",
                params![self.account, self.device],
            )?;
            db.execute(
                "UPDATE forum_selective_pin SET relay=0 WHERE account=?1 AND device=?2 AND relay=1",
                params![self.account, self.device],
            )?;
            db.execute(
                "DELETE FROM forum_selective_progress WHERE account=?1",
                [self.account],
            )?;
            if n > 0 {
                self.charge_total(db, -256 * n as i64, 0, true)?;
            }
            self.selective_changed();
            Ok(())
        })
    }
    fn pause_selective(&self) {
        self.selective_paused.store(true, Ordering::Release);
        self.invalidate_relay();
    }
}
