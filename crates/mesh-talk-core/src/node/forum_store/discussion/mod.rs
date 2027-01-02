//! Local participant state. The existing profile transaction serializes grant
//! checks, evidence, projections, idempotent commands and publication order.
use super::*;
use mesh_talk_protocol::forum::{PAGE_SIZE, discussion::*};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
mod actions;
mod capacity;
mod history;
mod inventory;
mod peer;
mod selective;
pub(in crate::node) use selective::Publication;
pub(in crate::node) use selective::relay::{RelayAccess, RelayPage};
pub use selective::{
    PostSelection, RelayChange, RelayEntry, Retention, SelectiveItem, SelectiveSnapshot,
};
mod streams;
pub(in crate::node) use peer::{Access, Import, Source};
#[cfg(test)]
mod tests;
mod views;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscussionChoices {
    pub participate: bool,
    pub advertise: bool,
    pub carry: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiscussionState {
    Active,
    Conflict,
    Closed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiscussionSnapshot {
    pub grant: Grant,
    pub state: DiscussionState,
    pub choices: DiscussionChoices,
    pub known_likes: u32,
    pub unresolved: u32,
    pub partial: bool,
    pub own_gap: bool,
    pub my_heads: Vec<Id>,
    pub my_vote: Option<bool>,
}

#[derive(Clone, Debug, Serialize)]
pub enum DiscussionIntent {
    Vote { liked: bool, reviewed: Vec<Id> },
    Comment { reply_to: Option<Id>, text: String },
    Delete { target: Id },
}

#[derive(Debug)]
pub struct DiscussionPage {
    pub comments: Vec<DiscussionComment>,
    pub next: Option<Id>,
}

#[derive(Debug)]
pub struct DiscussionParent {
    pub actor: Id,
    pub deleted: bool,
    pub excerpt: Option<String>,
}

#[derive(Debug)]
pub struct DiscussionComment {
    pub id: Id,
    pub retention: Retention,
    pub actor: Id,
    pub reply_to: Option<Id>,
    pub parent: Option<DiscussionParent>,
    pub deleted: bool,
    pub text: Option<String>,
}

fn pack<T: Serialize>(value: &T) -> Result<Vec<u8>> {
    bincode::serialize(value).map_err(|e| LogError::Serialization(e.to_string()))
}
fn unpack<T: serde::de::DeserializeOwned>(raw: &[u8]) -> Result<T> {
    bincode::deserialize(raw).map_err(|e| LogError::Serialization(e.to_string()))
}

fn current(authorized: bool) -> Result<()> {
    if !authorized {
        return Err(reject("Discussion permission changed"));
    }
    Ok(())
}

impl ForumStore {
    fn invalidate_discussion(&self) {
        self.discussion_dirty.store(true, Ordering::Relaxed);
    }

    fn grant_on(&self, db: &Connection, id: &Id) -> Result<Grant> {
        let bytes: Vec<u8> = db
            .query_row(
                "SELECT proof
             FROM forum_discussion
             WHERE account=?1 AND grant_id=?2 AND conflict IS NULL
             AND withdrawal IS NULL",
                params![self.account, id],
                |r| r.get(0),
            )
            .optional()?
            .ok_or_else(|| reject("Discussion unavailable"))?;
        let grant: Grant = unpack(&bytes)?;
        if grant.id() != *id || !grant.valid() {
            return Err(LogError::BadSignature);
        }
        Ok(grant)
    }

    pub(super) fn check_publish_policy(
        &self,
        db: &Connection,
        s: &ForumSummary,
        policy: Option<Publication>,
    ) -> Result<()> {
        let stored: Option<Vec<u8>> = db
            .query_row(
                "SELECT proof
                     FROM forum_discussion
                     WHERE account=?1 AND author=?1 AND post=?2",
                params![self.account, s.post_id],
                |r| r.get(0),
            )
            .optional()?;
        let prior = stored
            .as_deref()
            .map(unpack::<Grant>)
            .transpose()?
            .map(|g| Publication::Legacy(g.policy));
        let selected = self.selective_on(db, s.into())?;
        let prior = match selected {
            Some(view) if view.state == DiscussionState::Active && view.grant.matches(s) => {
                Some(Publication::Selective(view.grant.audience))
            }
            Some(_) => return Err(reject("Discussion unavailable")),
            None => prior,
        };
        if prior != policy {
            return Err(reject(
                "Post already published with different discussion settings",
            ));
        }
        Ok(())
    }

    pub(super) fn install_grant(
        &self,
        db: &Connection,
        grant: &Grant,
        live: &ForumSummary,
    ) -> Result<DiscussionState> {
        let post = grant.post;
        if !grant.valid() || !grant.matches(live) {
            return Err(LogError::BadSignature);
        }
        signing::verify(
            live,
            &live.certificate.device_ed25519_pub,
            &post.author,
            None,
        )?;
        let key = params![self.account, post.author, post.id];
        let existing: Option<(Id, bool, bool)> = db
            .query_row(
                "SELECT grant_id,withdrawal IS NOT NULL,conflict IS NOT NULL
                 FROM forum_discussion
                 WHERE account=?1 AND author=?2 AND post=?3",
                key,
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        if let Some((id, closed, conflict)) = existing {
            if closed {
                return Ok(DiscussionState::Closed);
            }
            if id != grant.id() && !conflict {
                self.invalidate_discussion();
                self.retire_offer(db, post)?;
                db.execute(
                    "UPDATE forum_discussion SET conflict=?4
                     WHERE account=?1 AND author=?2 AND post=?3",
                    params![self.account, post.author, post.id, pack(grant)?],
                )?;
            }
            return Ok(if conflict || id != grant.id() {
                DiscussionState::Conflict
            } else {
                DiscussionState::Active
            });
        }
        // Includes space for a second, conflicting proof and device choices.
        self.invalidate_discussion();
        self.charge_total(db, 2048, 1024, false)?;
        db.execute(
            "INSERT INTO forum_discussion(account,author,post,grant_id,proof)
             VALUES(?1,?2,?3,?4,?5)",
            params![self.account, post.author, post.id, grant.id(), pack(grant)?],
        )?;
        Ok(DiscussionState::Active)
    }

    fn verified_post_on(&self, db: &Connection, post: Post) -> Result<ForumSummary> {
        let raw: Vec<u8> = db
            .query_row(
                "SELECT summary
                         FROM ( SELECT summary,body IS NULL AS withdrawn, revision
                         FROM nearby_forum_original
                         WHERE account=?1 AND account=?2 AND id=?3 AND device=?5
                         UNION ALL SELECT summary, withdrawn, revision
                         FROM nearby_forum_reader
                         WHERE account=?1 AND author_key=?2 AND id=?3 AND accessed>?4
                         UNION ALL SELECT latest,withdrawn,revision
                         FROM nearby_forum_favorite
                         WHERE account=?1 AND author=?2 AND id=?3)
                         ORDER BY withdrawn DESC,revision DESC LIMIT 1",
                params![
                    self.account,
                    post.author,
                    post.id,
                    cache_clock().saturating_sub(reader::TTL_MS),
                    self.device
                ],
                |r| r.get(0),
            )
            .optional()?
            .ok_or_else(|| reject("Verified post required"))?;
        decode(&raw)
    }

    pub(in crate::node) fn join_discussion(
        &self,
        grant: &Grant,
        allowed: impl Fn() -> bool,
    ) -> Result<DiscussionState> {
        self.write(|db| {
            let state = self.install_grant(db, grant, &self.verified_post_on(db, grant.post)?)?;
            current(allowed())?;
            Ok(state)
        })
    }

    // Called only on the verified original and reader ingestion paths.
    pub(super) fn close_discussion(&self, db: &Connection, s: &ForumSummary) -> Result<()> {
        self.close_selective_on(db, s)?;
        let changed = db.execute(
            "UPDATE forum_discussion SET withdrawal=?4
             WHERE account=?1 AND author=?2 AND post=?3 AND withdrawal IS NULL",
            params![
                self.account,
                s.certificate.account_ed25519_pub,
                s.post_id,
                encode(s)?
            ],
        )?;
        if changed != 0 {
            self.invalidate_discussion();
            self.retire_offer(db, s.into())?;
            self.charge_total(db, 1024, -1024, true)?;
        }
        Ok(())
    }

    fn retire_offer(&self, db: &Connection, post: Post) -> Result<()> {
        db.execute(
            "UPDATE forum_consent SET advertise=0 WHERE account=?1
             AND grant_id=(SELECT grant_id FROM forum_discussion
                 WHERE account=?1 AND author=?2 AND post=?3)",
            params![self.account, post.author, post.id],
        )?;
        Ok(())
    }

    fn choices_on(&self, db: &Connection, id: &Id) -> Result<DiscussionChoices> {
        Ok(db
            .query_row(
                "SELECT participate,advertise,carry
             FROM forum_consent
             WHERE account=?1 AND device=?2 AND grant_id=?3",
                params![self.account, self.device, id],
                |r| {
                    Ok(DiscussionChoices {
                        participate: r.get(0)?,
                        advertise: r.get(1)?,
                        carry: r.get(2)?,
                    })
                },
            )
            .optional()?
            .unwrap_or_default())
    }

    pub(in crate::node) fn choose_discussion(
        &self,
        id: &Id,
        choice: DiscussionChoices,
        allowed: impl Fn() -> bool,
    ) -> Result<()> {
        self.write(|db| {
            if choice == DiscussionChoices::default() {
                let removed = db.execute(
                    "DELETE FROM forum_consent WHERE account=?1 AND device=?2 AND grant_id=?3",
                    params![self.account, self.device, id],
                )?;
                if removed != 0 {
                    self.invalidate_discussion();
                }
                return current(allowed());
            }
            self.grant_on(db, id)?;
            let previous = self.choices_on(db, id)?;
            if choice.advertise && !previous.advertise {
                let count: i64 = db.query_row(
                    "SELECT count(*)
                     FROM forum_consent
                     WHERE account=?1 AND device=?2 AND advertise=1",
                    params![self.account, self.device],
                    |r| r.get(0),
                )?;
                if count >= i64::from(exchange::MAX_OFFERS) {
                    return Err(reject("Too many announced discussions"));
                }
            }
            if previous != choice {
                self.invalidate_discussion();
                db.execute(
                    "INSERT INTO forum_consent
                     VALUES(?1,?2,?3,?4,?5,?6)
                     ON CONFLICT(account,device,grant_id) DO UPDATE SET
                     participate=?4,advertise=?5,carry=?6",
                    params![
                        self.account,
                        self.device,
                        id,
                        choice.participate,
                        choice.advertise,
                        choice.carry
                    ],
                )?;
            }
            current(allowed())
        })
    }

    pub(in crate::node) fn offer_candidates(
        &self,
        after: Option<Id>,
    ) -> Result<Vec<(Id, Id, Audience)>> {
        self.read(|db| {
            let mut q = db.prepare_cached(
                "SELECT d.grant_id,d.author,d.proof
                 FROM forum_consent c
                 JOIN forum_discussion d ON d.account=c.account AND d.grant_id=c.grant_id
                 WHERE c.account=?1 AND c.device=?2 AND c.advertise=1 AND c.grant_id>?3
                 AND d.withdrawal IS NULL AND d.conflict IS NULL
                 AND (c.carry=1 OR (c.participate=1 AND EXISTS(SELECT 1
                 FROM forum_action a
                 WHERE a.account=c.account AND a.grant_id=c.grant_id AND a.actor=c.account
                 AND a.state=1)))
                 ORDER BY c.grant_id LIMIT 256",
            )?;
            let mut rows = q.query(params![
                self.account,
                self.device,
                after.unwrap_or_default()
            ])?;
            let mut offers = Vec::new();
            while let Some(row) = rows.next()? {
                let grant: Grant = unpack(&row.get::<_, Vec<u8>>(2)?)?;
                offers.push((row.get(0)?, row.get(1)?, grant.policy.audience));
            }
            Ok(offers)
        })
    }
}
