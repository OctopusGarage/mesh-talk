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
                partial: false,
                own_gap: false,
                my_heads: vec![],
                my_vote: None,
            };
            if state == DiscussionState::Active {
                view.known_likes = row.get(3)?;
                view.unresolved = row.get(4)?;
                view.my_heads = self.head_ids(db, &id)?;
                view.own_gap = self.own_gap(db, &id)?;
                if !view.own_gap && !view.my_heads.is_empty() {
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

    /// Restricted readers cannot use the unfiltered materialized count.
    /// Bound the cost even if most actors are hidden. The caller must label
    /// this projection as partial whenever there are more contributing rows.
    pub(in crate::node) fn visible_votes(
        &self,
        view: &mut DiscussionSnapshot,
        visible: impl Fn(Id) -> bool,
    ) -> Result<()> {
        self.read(|db| {
            let mut q = db.prepare_cached(
                "SELECT actor,liked,gap FROM forum_actor
                WHERE account=?1 AND grant_id=?2 AND (liked=1 OR gap=1) ORDER BY actor LIMIT 257",
            )?;
            let mut rows = q.query(params![self.account, view.grant.id()])?;
            view.known_likes = 0;
            view.unresolved = 0;
            for _ in 0..256 {
                let Some(row) = rows.next()? else {
                    return Ok(());
                };
                if visible(row.get(0)?) {
                    view.known_likes += row.get::<_, u32>(1)?;
                    view.unresolved += row.get::<_, u32>(2)?;
                }
            }
            view.partial = rows.next()?.is_some();
            Ok(())
        })
    }

    pub(in crate::node) fn comment_author(&self, grant: &Id, id: &Id) -> Result<Id> {
        self.read(|db| {
            Ok(db.query_row(
                "SELECT actor FROM forum_action WHERE account=?1
            AND grant_id=?2 AND id=?3 AND state=1 AND kind=2 AND deleted=0",
                params![self.account, grant, id],
                |r| r.get(0),
            )?)
        })
    }

    pub(in crate::node) fn discussion_comments(
        &self,
        id: &Id,
        after: Option<Id>,
    ) -> Result<DiscussionPage> {
        self.read(|db| {
            self.grant_on(db, id)?;
            self.project_comments(
                db,
                id,
                after,
                "SELECT a.id,a.actor,
                    a.link,a.deleted,a.body,p.actor,p.deleted,
                    CASE WHEN p.deleted=0 THEN substr(p.body,1,120) END, NULL
                 FROM forum_action a
                 LEFT JOIN forum_action p ON p.account=a.account AND p.id=a.link
                     AND p.grant_id=a.grant_id AND p.kind=2 AND p.state=1
                 WHERE a.account=?1 AND a.grant_id=?2 AND a.kind=2 AND a.state=1 AND a.id>?3
                 ORDER BY a.id LIMIT ?4",
            )
        })
    }

    pub(in crate::node) fn selective_comments(
        &self,
        post: Post,
        id: &Id,
        after: Option<Id>,
    ) -> Result<DiscussionPage> {
        self.read(|db| {
            self.active_selective(db, post, *id)?;
            self.project_comments(
                db,
                id,
                after,
                "SELECT a.id,a.actor,a.parent,a.deletion IS NOT NULL,a.body,
                    p.actor,p.deletion IS NOT NULL,substr(p.body,1,120),pin.relay
                 FROM forum_selective_item a
                 LEFT JOIN forum_selective_pin pin ON pin.account=a.account AND pin.device=?5
                    AND pin.grant_id=a.grant_id AND pin.id=a.id
                 LEFT JOIN forum_selective_item p ON p.account=a.account
                     AND p.grant_id=a.grant_id AND p.id=a.parent
                 WHERE a.account=?1 AND a.grant_id=?2 AND a.id>?3
                 ORDER BY a.id LIMIT ?4",
            )
        })
    }

    fn project_comments(
        &self,
        db: &Connection,
        id: &Id,
        after: Option<Id>,
        query: &str,
    ) -> Result<DiscussionPage> {
        let mut stmt = db.prepare_cached(query)?;
        let start = after.unwrap_or_default();
        let limit = PAGE_SIZE as i64 + 1;
        let args = params![self.account, id, start, limit, self.device];
        let columns = stmt.parameter_count();
        let mut comments = stmt
            .query_map(&args[..columns], |r| {
                Ok(DiscussionComment {
                    id: r.get(0)?,
                    retention: match r.get::<_, Option<bool>>(8)? {
                        None => Retention::Cached,
                        Some(false) => Retention::Saved,
                        Some(true) => Retention::Relay,
                    },
                    actor: r.get(1)?,
                    reply_to: r.get(2)?,
                    parent: match r.get::<_, Option<Id>>(5)? {
                        Some(actor) => Some(DiscussionParent {
                            actor,
                            deleted: r.get(6)?,
                            excerpt: r.get(7)?,
                        }),
                        None => None,
                    },
                    deleted: r.get(3)?,
                    text: r.get(4)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let next = (comments.len() > PAGE_SIZE).then(|| comments[PAGE_SIZE - 1].id);
        comments.truncate(PAGE_SIZE);
        Ok(DiscussionPage { comments, next })
    }
}
