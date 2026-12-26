//! Separate append-only streams for each grant and actor. The original
//! grant key remains exclusive to own actions and linked-device history.
use super::*;

impl ForumStore {
    pub(super) fn stream_key(&self, grant: &Id, actor: &Id) -> Id {
        if actor == &self.account {
            return *grant;
        }
        Sha256::new()
            .chain_update(b"mesh-talk-discussion-carried-stream-v1")
            .chain_update(grant)
            .chain_update(actor)
            .finalize()
            .into()
    }

    pub(super) fn tip_on(&self, db: &Connection, key: &Id) -> Result<Cursor> {
        Ok(db
            .query_row(
                "SELECT ordinal,prefix
             FROM forum_journal
             WHERE account=?1 AND grant_id=?2
             ORDER BY ordinal DESC LIMIT 1",
                params![self.account, key],
                |r| {
                    Ok(Cursor {
                        ordinal: r.get(0)?,
                        prefix: r.get(1)?,
                    })
                },
            )
            .optional()?
            .unwrap_or_default())
    }

    pub(super) fn append_history(&self, db: &Connection, key: &Id, id: &Id) -> Result<()> {
        let previous = self.tip_on(db, key)?;
        let cursor = previous.next(*id).ok_or(LogError::SequenceExhausted)?;
        db.execute(
            "INSERT INTO forum_journal VALUES(?1,?2,?3,?4,?5)",
            params![self.account, key, cursor.ordinal, cursor.prefix, id],
        )?;
        Ok(())
    }

    pub(super) fn resume_on(&self, db: &Connection, grant: &Id, cursor: Cursor) -> Result<Cursor> {
        if cursor != Cursor::default() {
            let prefix: Option<Id> = db
                .query_row(
                    "SELECT prefix FROM forum_journal
                 WHERE account=?1 AND grant_id=?2 AND ordinal=?3",
                    params![self.account, grant, cursor.ordinal],
                    |r| r.get(0),
                )
                .optional()?;
            if prefix != Some(cursor.prefix) {
                return Ok(Cursor::default());
            }
        }
        Ok(cursor)
    }

    pub(in crate::node) fn history_page(&self, grant: &Id, mut cursor: Cursor) -> Result<History> {
        self.read(|db| {
            self.grant_on(db, grant)?;
            current(self.choices_on(db, grant)?.participate)?;
            cursor = self.resume_on(db, grant, cursor)?;
            let mut q = db.prepare_cached(
                "SELECT a.header,a.body
                 FROM forum_journal j
                 JOIN forum_action a ON j.account=a.account AND j.id=a.id
                 WHERE j.account=?1 AND j.grant_id=?2 AND j.ordinal>?3 AND a.actor=j.account
                 AND a.state=1
                 ORDER BY j.ordinal LIMIT ?4",
            )?;
            let mut rows = q.query(params![
                self.account,
                grant,
                cursor.ordinal,
                HISTORY_PAGE as i64
            ])?;
            let mut records = Vec::new();
            while let Some(row) = rows.next()? {
                records.push((unpack(&row.get::<_, Vec<u8>>(0)?)?, row.get(1)?));
            }
            Ok(History {
                base: cursor,
                records,
            })
        })
    }

    fn progress_on(&self, db: &Connection, grant: &Id, source: &Id) -> Result<Cursor> {
        Ok(db
            .query_row(
                "SELECT ordinal,prefix
             FROM forum_progress
             WHERE account=?1 AND grant_id=?2 AND source=?3",
                params![self.account, grant, source],
                |r| {
                    Ok(Cursor {
                        ordinal: r.get(0)?,
                        prefix: r.get(1)?,
                    })
                },
            )
            .optional()?
            .unwrap_or_default())
    }
    pub(in crate::node) fn history_progress(&self, grant: &Id, source: &Id) -> Result<Cursor> {
        self.read(|db| self.progress_on(db, grant, source))
    }

    pub(in crate::node) fn merge_history(
        &self,
        grant: &Id,
        source: &Id,
        expected: Cursor,
        page: &History,
        allowed: impl Fn() -> bool,
    ) -> Result<()> {
        if page.records.len() > HISTORY_PAGE
            || (page.base != expected && page.base != Cursor::default())
        {
            return Err(LogError::CorruptId);
        }
        self.write(|db| {
            self.grant_on(db, grant)?;
            current(self.progress_on(db, grant, source)? == expected)?;
            let mut next = page.base;
            for (op, text) in &page.records {
                if &op.grant != grant || op.signer.account_ed25519_pub != self.account {
                    return Err(LogError::BadSignature);
                }
                self.admit_record(db, op, text.as_deref(), None)?;
                let admitted: bool = db.query_row(
                    "SELECT state=1 FROM forum_action WHERE account=?1 AND id=?2",
                    params![self.account, op.id()],
                    |r| r.get(0),
                )?;
                if !admitted {
                    return Err(reject("Incomplete sibling history"));
                }
                next = next.next(op.id()).ok_or(LogError::SequenceExhausted)?;
            }
            if next != expected {
                db.execute(
                    "INSERT INTO forum_progress
                         VALUES(?1,?2,?3,?4,?5)
                         ON CONFLICT(account,grant_id,source) DO UPDATE SET ordinal=?4,prefix=?5",
                    params![self.account, grant, source, next.ordinal, next.prefix],
                )?;
            }
            current(allowed())
        })
    }
}
