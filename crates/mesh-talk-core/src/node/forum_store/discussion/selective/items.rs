use super::usage::{METADATA, PIN};
use super::*;
use std::cell::Cell;

impl ForumStore {
    pub(super) fn evidence_on(
        &self,
        db: &Connection,
        grant: Id,
        id: Id,
    ) -> Result<Option<Evidence>> {
        let mut stmt = db.prepare_cached(
            "SELECT header,body,deletion FROM forum_selective_item
            WHERE account=?1 AND grant_id=?2 AND id=?3",
        )?;
        let mut rows = stmt.query(params![self.account, grant, id])?;
        let Some(r) = rows.next()? else {
            return Ok(None);
        };
        let header: Record = unpack(&r.get::<_, Vec<u8>>(0)?)?;
        if header.id() != id || header.grant != grant {
            return Err(LogError::CorruptId);
        }
        Ok(Some(match r.get::<_, Option<Vec<u8>>>(2)? {
            Some(raw) => Evidence::Removed {
                header,
                deletion: unpack(&raw)?,
            },
            None => Evidence::Live {
                header,
                text: r.get(1)?,
            },
        }))
    }

    pub(super) fn retained_on(&self, db: &Connection, grant: Id, id: Id) -> Result<Evidence> {
        self.evidence_on(db, grant, id)?
            .ok_or_else(|| reject("Comment unavailable"))
    }

    pub(super) fn retention_on(&self, db: &Connection, grant: Id, id: Id) -> Result<Retention> {
        Ok(db
            .query_row(
                "SELECT relay FROM forum_selective_pin
            WHERE account=?1 AND device=?2 AND grant_id=?3 AND id=?4",
                params![self.account, self.device, grant, id],
                |r| {
                    Ok(if r.get(0)? {
                        Retention::Relay
                    } else {
                        Retention::Saved
                    })
                },
            )
            .optional()?
            .unwrap_or(Retention::Cached))
    }

    pub(in crate::node) fn selective_item(
        &self,
        post: Post,
        grant: Id,
        id: Id,
    ) -> Result<SelectiveItem> {
        self.read(|db| {
            let view = self.active_selective(db, post, grant)?;
            let evidence = self.retained_on(db, grant, id)?;
            if !evidence.valid(&view.grant) {
                return Err(LogError::CorruptId);
            }
            Ok(SelectiveItem {
                evidence,
                retention: self.retention_on(db, grant, id)?,
                generation: self.relay_epoch(),
            })
        })
    }

    pub(in crate::node) fn retain_selective(
        &self,
        post: Post,
        grant: Id,
        id: Id,
        generation: u64,
        choice: Retention,
        allowed: impl Fn() -> bool,
    ) -> Result<()> {
        self.write(|db| {
            let view = self.selective_on(db, post)?.ok_or(LogError::CorruptId)?;
            current(view.grant.id() == grant && generation == self.relay_epoch() && allowed())?;
            self.retain_on(db, &view, id, choice)?;
            current(allowed())
        })
    }

    pub(super) fn retain_on(
        &self,
        db: &Connection,
        view: &SelectiveSnapshot,
        id: Id,
        choice: Retention,
    ) -> Result<()> {
        let grant = view.grant.id();
        let old = self.retention_on(db, grant, id)?;
        if old == choice {
            return Ok(());
        }
        if choice == Retention::Cached || old == Retention::Relay {
            self.stop_selective_on(db, grant, id, choice == Retention::Cached)?;
        } else {
            let item = self.retained_on(db, grant, id)?;
            current(
                !view.paused
                    && view.state == DiscussionState::Active
                    && item.deletion().is_none()
                    && item.valid(&view.grant)
                    && item.header().signer.account_ed25519_pub != self.account,
            )?;
            if old == Retention::Cached {
                self.charge_total(db, PIN, 0, false)?;
            }
            db.execute(
                "INSERT INTO forum_selective_pin VALUES(?1,?2,?3,?4,?5)
                    ON CONFLICT(account,device,grant_id,id) DO UPDATE SET relay=?5",
                params![
                    self.account,
                    self.device,
                    grant,
                    id,
                    choice == Retention::Relay
                ],
            )?;
            if choice == Retention::Relay {
                self.selective_changed();
            } else {
                self.invalidate_selective();
            }
        }
        Ok(())
    }

    pub(in crate::node) fn write_selective(
        &self,
        identity: &DeviceIdentity,
        cert: &DeviceCertificate,
        policy: &SelectiveGrant,
        intent: [u8; 16],
        input: &DiscussionIntent,
        allowed: impl Fn(Id) -> bool,
    ) -> Result<Id> {
        self.check_signer(identity, cert)?;
        let (post, grant) = (policy.post, policy.id());
        match input {
            DiscussionIntent::Vote { .. } => {
                return Err(reject("Votes unavailable for this grant"));
            }
            DiscussionIntent::Comment { text, .. }
                if text.len() > MAX_TEXT || text.trim().is_empty() =>
            {
                return Err(reject("Invalid discussion text"));
            }
            _ => {}
        }
        let hash: Id = Sha256::digest(pack(&(grant, input))?).into();
        let replacing = Cell::new(None);
        let result = self.write(|db| {
            current(allowed(post.author))?;
            let view = self.active_selective(db, post, grant)?;
            if let Some((prior, event)) = db
                .query_row(
                    "SELECT input_hash,event FROM forum_selective_intent
                 WHERE account=?1 AND intent=?2",
                    params![self.account, intent],
                    |r| Ok((r.get::<_, Id>(0)?, r.get::<_, Id>(1)?)),
                )
                .optional()?
            {
                if prior != hash {
                    return Err(reject("Discussion intent reused"));
                }
                return Ok(event);
            }
            // A failed removal may have suspended the grant. Permit an
            // explicit retry by the same author, never another live write.
            current(
                view.participate
                    && (!view.paused || matches!(input, DiscussionIntent::Delete { .. })),
            )?;
            let issue = |action| {
                view.grant
                    .issue_record(
                        identity,
                        cert.clone(),
                        *uuid::Uuid::new_v4().as_bytes(),
                        action,
                    )
                    .ok_or(LogError::BadSignature)
            };
            let (event, item) = match input {
                DiscussionIntent::Comment { text, reply_to } => {
                    if let Some(id) = reply_to {
                        let parent = self.retained_on(db, grant, *id)?;
                        current(
                            parent.deletion().is_none()
                                && allowed(parent.header().signer.account_ed25519_pub),
                        )?;
                    }
                    let header = issue(Action::Comment {
                        reply_to: *reply_to,
                        digest: Sha256::digest(text.as_bytes()).into(),
                    })?;
                    (
                        header.id(),
                        Evidence::Live {
                            header,
                            text: text.clone(),
                        },
                    )
                }
                DiscussionIntent::Delete { target } => {
                    let Evidence::Live { header, .. } = self.retained_on(db, grant, *target)?
                    else {
                        return Err(reject("Already deleted"));
                    };
                    current(header.signer.account_ed25519_pub == self.account)?;
                    let deletion = issue(Action::Delete { target: *target })?;
                    replacing.set(Some(*target));
                    (
                        deletion.id(),
                        Evidence::Removed {
                            header,
                            deletion: Box::new(deletion),
                        },
                    )
                }
                DiscussionIntent::Vote { .. } => return Err(LogError::CorruptId),
            };
            self.admit_selective(db, &view, &item, None)?;
            db.execute(
                "INSERT INTO forum_selective_intent VALUES(?1,?2,?3,?4)",
                params![self.account, intent, hash, event],
            )?;
            current(allowed(post.author))?;
            Ok(event)
        });
        if result.is_err()
            && let Some(target) = replacing.get()
        {
            self.hold_selective(grant, target);
        }
        result
    }

    /// One writer for locally issued objects, authenticated sibling history
    /// and an individual, independently verified third-party object.
    pub(super) fn admit_selective(
        &self,
        db: &Connection,
        view: &SelectiveSnapshot,
        item: &Evidence,
        supplier: Option<Id>,
    ) -> Result<bool> {
        let grant = &view.grant;
        let header = item.header();
        let actor = header.signer.account_ed25519_pub;
        let g = grant.id();
        if (actor == self.account) != supplier.is_none() || !item.valid(grant) {
            return Err(LogError::BadSignature);
        }
        let id = header.id();
        let Action::Comment { reply_to, .. } = header.action else {
            return Err(LogError::CorruptId);
        };
        let prior = db
            .query_row(
                "SELECT deletion IS NOT NULL,cost,reserve,sender FROM forum_selective_item
             WHERE account=?1 AND id=?2 AND grant_id=?3",
                params![self.account, id, g],
                |r| {
                    Ok((
                        r.get::<_, bool>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, i64>(2)?,
                        r.get::<_, Option<Id>>(3)?,
                    ))
                },
            )
            .optional()?;
        if let Some((deleted, ..)) = prior
            && (deleted || item.deletion().is_none())
        {
            return Ok(false);
        }
        // A missing parent can later be learned under a different grant.
        // It must never prevent removing a previously admitted reply.
        if prior.is_none()
            && item.deletion().is_none()
            && let Some(parent) = reply_to
        {
            let wrong: bool = db.query_row(
                "SELECT EXISTS(SELECT 1 FROM forum_selective_item
                 WHERE account=?1 AND id=?2 AND grant_id<>?3
                 UNION ALL SELECT 1 FROM forum_action WHERE account=?1 AND id=?2)",
                params![self.account, parent, g],
                |r| r.get(0),
            )?;
            if parent == id || wrong {
                return Err(reject("Invalid reply target"));
            }
        }
        let (sender, old_cost, old_reserve) =
            prior.map_or((supplier, 0, 0), |(_, c, r, s)| (s, c, r));
        let header = pack(header)?;
        let (body, deletion, reserve, event) = match item {
            Evidence::Live { text, .. } => (Some(text.as_str()), None, capacity::REVERSAL, id),
            Evidence::Removed { deletion, .. } => (None, Some(pack(deletion)?), 0, deletion.id()),
        };
        let cost = METADATA
            + header.len() as i64
            + body.map_or(0, str::len) as i64
            + deletion.as_ref().map_or(0, Vec::len) as i64;
        self.charge_selective(db, g, actor, sender, cost - old_cost, reserve - old_reserve)?;
        db.execute(
            "INSERT INTO forum_selective_item
            (account,grant_id,id,actor,header,parent,body,deletion,sender,cost,reserve)
            VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)
            ON CONFLICT(account,id) DO UPDATE SET body=NULL,deletion=?8,cost=?10,reserve=0,held=0",
            params![
                self.account,
                g,
                id,
                actor,
                header,
                reply_to,
                body,
                deletion,
                sender,
                cost,
                reserve
            ],
        )?;
        if deletion.is_some() {
            let removed = db.execute(
                "DELETE FROM forum_selective_pin WHERE account=?1 AND id=?2 AND relay=0",
                params![self.account, id],
            )?;
            if removed > 0 {
                self.charge_total(db, -PIN * removed as i64, 0, true)?;
            }
        }
        if actor == self.account {
            self.append_selective(db, g, event, id)?;
        }
        // A newly cached object is never a source. A removal of an
        // explicitly selected target changes the live and control sets.
        if (actor == self.account && view.participate)
            || (deletion.is_some() && self.retention_on(db, g, id)? == Retention::Relay)
        {
            self.selective_changed();
        } else {
            self.invalidate_discussion();
        }
        Ok(true)
    }

    // A hold never counts as received proof. Keep the live row and its
    // reservation for retry. If even this write fails, deny session exports.
    pub(super) fn hold_selective(&self, grant: Id, id: Id) {
        self.pause_selective();
        let _ = self.write(|db| {
            db.execute(
                "UPDATE forum_selective_item SET held=1
                WHERE account=?1 AND grant_id=?2 AND id=?3 AND deletion IS NULL",
                params![self.account, grant, id],
            )?;
            self.selective_changed();
            Ok(())
        });
    }

    /// Import a single object per transaction. A later, unrelated admission
    /// failure cannot roll back a removal of a known target.
    #[cfg(test)]
    pub(in crate::node) fn import_selective(
        &self,
        sender: Id,
        item: &Evidence,
        allowed: impl Fn() -> bool,
    ) -> Result<bool> {
        self.import_selective_if(sender, item, false, allowed)
    }

    pub(in crate::node) fn import_selective_if(
        &self,
        sender: Id,
        item: &Evidence,
        require_consent: bool,
        allowed: impl Fn() -> bool,
    ) -> Result<bool> {
        let header = item.header();
        let replacing = Cell::new(false);
        let result = self.write(|db| {
            let view = self.active_selective(db, header.post, header.grant)?;
            current(sender != self.account && allowed())?;
            if require_consent {
                current(!view.paused && (view.participate || self.relaying_on(db, header.grant)?))?;
            }
            if item.deletion().is_some()
                && header.signer.account_ed25519_pub != self.account
                && item.valid(&view.grant)
            {
                replacing.set(matches!(
                    self.evidence_on(db, header.grant, header.id())?,
                    Some(Evidence::Live { .. })
                ));
            }
            let changed = self.admit_selective(db, &view, item, Some(sender))?;
            if !allowed() {
                replacing.set(false);
                return Err(reject("Discussion permission changed"));
            }
            Ok(changed)
        });
        if result.is_err() && replacing.get() {
            self.hold_selective(header.grant, header.id());
        }
        result
    }
}
