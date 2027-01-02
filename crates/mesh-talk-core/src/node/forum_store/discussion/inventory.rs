//! Export one explicitly selected actor stream. Accepted controls
//! can redact bodies but never remove a header or reuse an ordinal in place.
use super::*;
use exchange::{Evidence, Inventory};

impl ForumStore {
    fn export_key(&self, db: &Connection, grant: &Id, actor: &Id) -> Result<Id> {
        self.grant_on(db, grant)?;
        let choices = self.choices_on(db, grant)?;
        current(if actor == &self.account {
            choices.participate
        } else {
            choices.carry
        })?;
        Ok(self.stream_key(grant, actor))
    }

    pub(in crate::node) fn inventory(
        &self,
        grant: &Id,
        actor: &Id,
        since: Cursor,
        missing: Option<Id>,
    ) -> Result<Inventory> {
        self.read(|db| {
            let key = self.export_key(db, grant, actor)?;
            let base = self.resume_on(db, &key, since)?;
            let tip = self.tip_on(db, &key)?;
            let mut q = db.prepare_cached(
                "SELECT id FROM forum_journal WHERE account=?1 AND grant_id=?2
                 AND ordinal>?3 ORDER BY ordinal LIMIT ?4",
            )?;
            let ids = q
                .query_map(
                    params![self.account, key, base.ordinal, HISTORY_PAGE as i64],
                    |r| r.get(0),
                )?
                .collect::<rusqlite::Result<Vec<Id>>>()?;
            let mut priority = Vec::new();
            if base != tip {
                // Limit early controls to one of each kind. Sequential pages
                // still advance on every turn, even during a long repair.
                for kind in [0, 3] {
                    let id: Option<Id> = db
                        .query_row(
                            "SELECT id FROM forum_action WHERE account=?1 AND grant_id=?2
                         AND actor=?4 AND state=1 AND kind IN (0,3) AND kind=?3
                         ORDER BY seq DESC LIMIT 1",
                            params![self.account, grant, kind, actor],
                            |r| r.get(0),
                        )
                        .optional()?;
                    if let Some(id) = id
                        && !ids.contains(&id)
                    {
                        priority.push(id);
                    }
                }
                if let Some(id) = missing
                    && !ids.contains(&id)
                    && !priority.contains(&id)
                    && db.query_row(
                        "SELECT EXISTS(SELECT 1 FROM forum_journal
                        WHERE account=?1 AND grant_id=?2 AND id=?3)",
                        params![self.account, key, id],
                        |r| r.get::<_, bool>(0),
                    )?
                {
                    priority.push(id);
                }
            }
            let page = Inventory {
                base,
                tip,
                ids,
                priority,
            };
            page.end().ok_or(LogError::CorruptId)?;
            Ok(page)
        })
    }

    pub(in crate::node) fn export_evidence(
        &self,
        grant: &Id,
        actor: &Id,
        page: &Inventory,
        needed: &[Id],
    ) -> Result<Vec<Evidence>> {
        // A request must be a subsequence of this connection's inventory.
        let mut offered = page.all();
        for id in needed {
            if !offered.any(|current| current == id) {
                return Err(LogError::CorruptId);
            }
        }
        self.read(|db| {
            let key = self.export_key(db, grant, actor)?;
            if self.resume_on(db, &key, page.tip)? != page.tip {
                return Err(reject("Discussion inventory changed"));
            }
            let mut q = db.prepare_cached(
                "SELECT header,body,deleted FROM forum_action
                 WHERE account=?1 AND grant_id=?2 AND actor=?4 AND state=1 AND id=?3",
            )?;
            let mut rows = Vec::with_capacity(needed.len());
            for id in needed {
                let (header, body, deleted): (Vec<u8>, Option<String>, bool) = q
                    .query_row(params![self.account, grant, id, actor], |r| {
                        Ok((r.get(0)?, r.get(1)?, r.get(2)?))
                    })?;
                let record: Record = unpack(&header)?;
                let counterpart = match record.action {
                    Action::Delete { target } => Some(db.query_row(
                        "SELECT header FROM forum_action WHERE account=?1 AND grant_id=?2
                         AND actor=?4 AND state=1 AND kind=2 AND id=?3 AND deleted=1",
                        params![self.account, grant, target, actor],
                        |r| r.get::<_, Vec<u8>>(0),
                    )?),
                    Action::Comment { .. } if deleted => Some(db.query_row(
                        "SELECT header FROM forum_action WHERE account=?1 AND grant_id=?2
                         AND actor=?4 AND state=1 AND kind=3 AND link=?3 ORDER BY id LIMIT 1",
                        params![self.account, grant, id, actor],
                        |r| r.get::<_, Vec<u8>>(0),
                    )?),
                    _ => None,
                }
                .as_deref()
                .map(unpack)
                .transpose()?;
                let row = Evidence {
                    record,
                    body,
                    counterpart,
                };
                if row.record.id() != *id
                    || row.record.signer.account_ed25519_pub != *actor
                    || !row.complete()
                {
                    return Err(LogError::CorruptId);
                }
                rows.push(row);
            }
            Ok(rows)
        })
    }
}
