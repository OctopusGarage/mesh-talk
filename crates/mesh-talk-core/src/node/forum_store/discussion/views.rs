use super::*;
impl ForumStore {
    pub(super) fn head_ids(&self, db: &Connection, grant: &Id) -> Result<Vec<Id>> {
        let mut stmt = db.prepare_cached(
            "SELECT id
             FROM forum_action
             WHERE account=?1 AND grant_id=?2 AND actor=?1 AND head=1
             ORDER BY id LIMIT ?3",
        )?;
        Ok(stmt
            .query_map(
                params![self.account, grant, (MAX_PARENTS + 1) as i64],
                |r| r.get(0),
            )?
            .collect::<rusqlite::Result<_>>()?)
    }
    pub(super) fn own_gap(&self, db: &Connection, grant: &Id) -> Result<bool> {
        Ok(db
            .query_row(
                "SELECT gap
                     FROM forum_actor
                     WHERE account=?1 AND grant_id=?2 AND actor=?1",
                params![self.account, grant],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or(false))
    }
    pub(in crate::node) fn discussion_snapshot(
        &self,
        post: Post,
    ) -> Result<Option<DiscussionSnapshot>> {
        self.read(|db| {
            let mut stmt = db.prepare_cached(
                "SELECT proof,withdrawal IS NOT NULL,conflict IS NOT NULL,likes,gaps
                 FROM forum_discussion
                 WHERE account=?1 AND author=?2 AND post=?3",
            )?;
            let mut rows = stmt.query(params![self.account, post.author, post.id])?;
            let Some(row) = rows.next()? else {
                return Ok(None);
            };
            let grant: Grant = unpack(&row.get::<_, Vec<u8>>(0)?)?;
            if !grant.valid() || grant.post != post {
                return Err(LogError::BadSignature);
            }
            let id = grant.id();
            let state = if row.get(1)? {
                DiscussionState::Closed
            } else if row.get(2)? {
                DiscussionState::Conflict
            } else {
                DiscussionState::Active
            };
            let mut view = DiscussionSnapshot {
                grant,
                state,
                choices: self.choices_on(db, &id)?,
                known_likes: 0,
                unresolved: 0,
                my_heads: vec![],
                my_vote: None,
            };
            if state == DiscussionState::Active {
                view.known_likes = row.get(3)?;
                view.unresolved = row.get(4)?;
                view.my_heads = self.head_ids(db, &id)?;
                if !self.own_gap(db, &id)? && !view.my_heads.is_empty() {
                    view.my_vote = Some(db.query_row(
                        "SELECT liked
                         FROM forum_actor
                         WHERE account=?1 AND grant_id=?2 AND actor=?1",
                        params![self.account, id],
                        |r| r.get(0),
                    )?);
                }
            }
            Ok(Some(view))
        })
    }

    pub(in crate::node) fn discussion_comments(
        &self,
        id: &Id,
        after: Option<Id>,
    ) -> Result<Vec<DiscussionComment>> {
        self.read(|db| {
            self.grant_on(db, id)?;
            let mut stmt = db.prepare_cached(
                "SELECT a.id,a.actor,
                    CASE WHEN p.id IS NULL OR (p.grant_id=a.grant_id AND p.kind=2 AND p.state=1)
                         THEN a.link END,a.deleted,a.body
                 FROM forum_action a
                 LEFT JOIN forum_action p ON p.account=a.account AND p.id=a.link
                 WHERE a.account=?1 AND a.grant_id=?2 AND a.kind=2 AND a.state=1 AND a.id>?3
                 ORDER BY a.id LIMIT ?4",
            )?;
            Ok(stmt
                .query_map(
                    params![
                        self.account,
                        id,
                        after.unwrap_or_default(),
                        PAGE_SIZE as i64
                    ],
                    |r| {
                        Ok(DiscussionComment {
                            id: r.get(0)?,
                            actor: r.get(1)?,
                            reply_to: r.get(2)?,
                            deleted: r.get(3)?,
                            text: r.get(4)?,
                        })
                    },
                )?
                .collect::<rusqlite::Result<_>>()?)
        })
    }
}
