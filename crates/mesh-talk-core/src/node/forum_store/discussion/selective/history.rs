//! Own actions only. A sibling pulls a prefix of this journal. Remote
//! objects, private retention choices and carrier indexes never enter it.
use super::*;
use mesh_talk_protocol::forum::discussion::selective::HistoryRequest;

impl ForumStore {
    pub(super) fn append_selective(
        &self,
        db: &Connection,
        grant: Id,
        event: Id,
        target: Id,
    ) -> Result<()> {
        let previous = db
            .query_row(
                "SELECT ordinal,prefix FROM forum_selective_journal
            WHERE account=?1 AND grant_id=?2 ORDER BY ordinal DESC LIMIT 1",
                params![self.account, grant],
                |r| {
                    Ok(Cursor {
                        ordinal: r.get(0)?,
                        prefix: r.get(1)?,
                    })
                },
            )
            .optional()?
            .unwrap_or_default();
        let cursor = previous.next(event).ok_or(LogError::SequenceExhausted)?;
        db.execute(
            "INSERT INTO forum_selective_journal VALUES(?1,?2,?3,?4,?5,?6)",
            params![
                self.account,
                grant,
                cursor.ordinal,
                cursor.prefix,
                event,
                target
            ],
        )?;
        Ok(())
    }

    pub(in crate::node) fn selective_history(
        &self,
        request: &HistoryRequest,
    ) -> Result<(SelectiveGrant, HistoryPage)> {
        self.read(|db| {
            let grant = request.grant;
            let view = self.active_selective(db, request.post, grant)?;
            current(view.participate && !view.paused)?;
            let mut base = request.cursor;
            if base != Cursor::default()
                && !db.query_row(
                    "SELECT EXISTS(SELECT 1 FROM forum_selective_journal
                WHERE account=?1 AND grant_id=?2 AND ordinal=?3 AND prefix=?4)",
                    params![self.account, grant, base.ordinal, base.prefix],
                    |r| r.get::<_, bool>(0),
                )?
            {
                base = Cursor::default();
            }
            let mut q = db.prepare_cached(
                "SELECT event,target FROM forum_selective_journal
                WHERE account=?1 AND grant_id=?2 AND ordinal>?3 ORDER BY ordinal LIMIT ?4",
            )?;
            let mut rows = q.query(params![
                self.account,
                grant,
                base.ordinal,
                HISTORY_PAGE as i64
            ])?;
            let mut entries = vec![];
            while let Some(row) = rows.next()? {
                let event: Id = row.get(0)?;
                let target: Id = row.get(1)?;
                let item = self.retained_on(db, grant, target)?;
                if item.header().signer.account_ed25519_pub != self.account
                    || !item.valid(&view.grant)
                    || (event != target && !item.deletion().is_some_and(|d| d.id() == event))
                {
                    return Err(LogError::CorruptId);
                }
                entries.push((event, item));
            }
            Ok((
                view.grant,
                HistoryPage {
                    grant,
                    base,
                    entries,
                },
            ))
        })
    }

    fn selective_progress_on(&self, db: &Connection, grant: Id, source: Id) -> Result<Cursor> {
        Ok(db
            .query_row(
                "SELECT ordinal,prefix FROM forum_selective_progress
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
    pub(in crate::node) fn selective_progress(&self, grant: Id, source: Id) -> Result<Cursor> {
        self.read(|db| self.selective_progress_on(db, grant, source))
    }

    pub(in crate::node) fn merge_selective_history(
        &self,
        source: Id,
        request: &HistoryRequest,
        page: &HistoryPage,
        allowed: impl Fn() -> bool,
    ) -> Result<bool> {
        let grant = request.grant;
        if source == self.device
            || page.grant != grant
            || page.entries.len() > HISTORY_PAGE
            || (page.base != request.cursor && page.base != Cursor::default())
        {
            return Err(LogError::CorruptId);
        }
        let validate = |db: &Connection| {
            let view = self.active_selective(db, request.post, grant)?;
            current(allowed() && self.selective_progress_on(db, grant, source)? == request.cursor)?;
            let mut next = page.base;
            for (event, item) in &page.entries {
                if item.header().signer.account_ed25519_pub != self.account
                    || !item.valid(&view.grant)
                    || (item.header().id() != *event
                        && !item.deletion().is_some_and(|d| d.id() == *event))
                {
                    return Err(LogError::BadSignature);
                }
                next = next.next(*event).ok_or(LogError::SequenceExhausted)?;
            }
            Ok((view, next))
        };
        // Before a quota-consuming admission, commit verified removals of
        // known bodies separately. No cursor or unrelated rows ride along.
        let mut changed = false;
        if page
            .entries
            .iter()
            .any(|(_, item)| item.deletion().is_some())
        {
            self.read(validate)?;
            for (_, item) in &page.entries {
                if item.deletion().is_none() {
                    continue;
                }
                let id = item.header().id();
                let replacing = std::cell::Cell::new(false);
                let result = self.write(|db| {
                    let view = self.active_selective(db, request.post, grant)?;
                    current(
                        allowed()
                            && self.selective_progress_on(db, grant, source)? == request.cursor,
                    )?;
                    if !matches!(
                        self.evidence_on(db, grant, id)?,
                        Some(Evidence::Live { .. })
                    ) {
                        return Ok(false);
                    }
                    replacing.set(true);
                    let applied = self.admit_selective(db, &view, item, None)?;
                    current(allowed())?;
                    Ok(applied)
                });
                if result.is_err() && replacing.get() {
                    self.hold_selective(grant, id);
                }
                changed |= result?;
            }
        }
        self.write(|db| {
            let (view, next) = validate(db)?;
            for (_, item) in &page.entries {
                changed |= self.admit_selective(db, &view, item, None)?;
            }
            if next != request.cursor {
                db.execute(
                    "INSERT OR REPLACE INTO forum_selective_progress
                    (account,grant_id,source,ordinal,prefix)
                    VALUES(?1,?2,?3,?4,?5)",
                    params![self.account, grant, source, next.ordinal, next.prefix],
                )?;
                db.execute(
                    "DELETE FROM forum_selective_progress WHERE seq IN
                    (SELECT seq FROM forum_selective_progress
                     WHERE account=?1 ORDER BY seq DESC LIMIT -1 OFFSET 256)",
                    [self.account],
                )?;
            }
            current(allowed())?;
            Ok(changed)
        })
    }
}
