use super::*;
use capacity::REVERSAL;
use std::collections::VecDeque;

// Kind values in the local projection. Signed headers remain authoritative.
const UNLIKE: i64 = 0;
const LIKE: i64 = 1;
const COMMENT: i64 = 2;
const DELETE: i64 = 3;
const WAITING: i64 = 0;
const ADMITTED: i64 = 1;
const INVALID: i64 = -1;
const MAX_PENDING: i64 = 64;

impl ForumStore {
    pub(in crate::node) fn write_discussion(
        &self,
        identity: &DeviceIdentity,
        cert: &DeviceCertificate,
        grant_id: Id,
        intent: [u8; 16],
        input: &DiscussionIntent,
        allowed: impl Fn() -> bool,
    ) -> Result<Id> {
        self.check_signer(identity, cert)?;
        match input {
            DiscussionIntent::Vote { reviewed, .. } if reviewed.len() > MAX_PARENTS => {
                return Err(LogError::InvalidPageBudget);
            }
            DiscussionIntent::Comment { text, .. }
                if text.len() > MAX_TEXT || text.trim().is_empty() =>
            {
                return Err(reject("Invalid discussion text"));
            }
            _ => {}
        }
        let hash: Id = Sha256::digest(pack(&(grant_id, input))?).into();
        self.write(|db| {
            current(allowed())?;
            let previous: Option<(Id, Id)> = db
                .query_row(
                    "SELECT input_hash,id
                         FROM forum_action
                         WHERE account=?1 AND intent=?2",
                    params![self.account, intent],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            if let Some((prior, id)) = previous {
                return if prior == hash {
                    Ok(id)
                } else {
                    Err(reject("Discussion intent reused"))
                };
            }
            let grant = self.grant_on(db, &grant_id)?;
            current(self.choices_on(db, &grant_id)?.participate)?;
            let (action, body) = match input {
                DiscussionIntent::Vote { liked, reviewed } => {
                    if self.head_ids(db, &grant_id)? != *reviewed || self.own_gap(db, &grant_id)? {
                        return Err(reject("Refresh your vote before writing"));
                    }
                    (
                        Action::Vote {
                            liked: *liked,
                            parents: reviewed.clone(),
                        },
                        None,
                    )
                }
                DiscussionIntent::Comment { text, reply_to } => {
                    if let Some(id) = reply_to {
                        self.require_comment(db, &grant_id, id, false)?;
                    }
                    (
                        Action::Comment {
                            reply_to: *reply_to,
                            digest: Sha256::digest(text.as_bytes()).into(),
                        },
                        Some(text.as_str()),
                    )
                }
                DiscussionIntent::Delete { target } => {
                    self.require_comment(db, &grant_id, target, true)?;
                    (Action::Delete { target: *target }, None)
                }
            };
            let record = Record::issue(
                identity,
                cert.clone(),
                &grant,
                *uuid::Uuid::new_v4().as_bytes(),
                action,
            )
            .ok_or_else(|| reject("Action outside discussion policy"))?;
            self.admit_record(db, &record, body, Some((intent, hash)))?;
            current(allowed())?;
            Ok(record.id())
        })
    }

    fn require_comment(&self, db: &Connection, grant: &Id, id: &Id, own: bool) -> Result<()> {
        let exists: bool = db.query_row(
            "SELECT EXISTS(SELECT 1
                 FROM forum_action
                 WHERE account=?1 AND grant_id=?2 AND id=?3 AND kind=2 AND state=1
                 AND deleted=0 AND (?4=0 OR actor=account))",
            params![self.account, grant, id, own],
            |r| r.get(0),
        )?;
        current(exists)
    }

    /// All ingress shares this writer. A child of missing parents never
    /// counts as a root. A peer must be able to retry after any failed commit.
    pub(super) fn admit_record(
        &self,
        db: &Connection,
        op: &Record,
        body: Option<&str>,
        intent: Option<([u8; 16], Id)>,
    ) -> Result<()> {
        let grant = self.grant_on(db, &op.grant)?;
        if !op.valid(&grant) || !op.accepts_body(body) {
            return Err(LogError::BadSignature);
        }
        let id = op.id();
        let actor = op.signer.account_ed25519_pub;
        let (kind, link, parents) = match &op.action {
            Action::Vote { liked, parents } => {
                (if *liked { LIKE } else { UNLIKE }, None, parents.as_slice())
            }
            Action::Comment { reply_to, .. } => (COMMENT, *reply_to, &[][..]),
            Action::Delete { target } => (DELETE, Some(*target), std::slice::from_ref(target)),
        };
        if link == Some(id) || parents.contains(&id) {
            return Err(LogError::CorruptId);
        }
        let header = pack(op)?;
        let inserted = db.execute(
            "INSERT INTO forum_action(account,grant_id,actor,id,header,kind,link,body,
                                      intent,input_hash,state)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,0)
             ON CONFLICT(account,id) DO NOTHING",
            params![
                self.account,
                op.grant,
                actor,
                id,
                header,
                kind,
                link,
                body,
                intent.map(|i| i.0),
                intent.map(|i| i.1)
            ],
        )?;
        if inserted == 0 {
            // A body can arrive after a header. Terminal deletions never refill.
            if let Some(text) = body
                && db.execute(
                    "UPDATE forum_action SET body=?3
                 WHERE account=?1 AND id=?2 AND body IS NULL AND deleted=0 AND state=1",
                    params![self.account, id, text],
                )? != 0
            {
                self.invalidate_discussion();
                self.charge_record(db, op, text.len() as i64, 0)?;
            }
            return Ok(());
        }
        self.invalidate_discussion();
        db.execute(
            "INSERT OR IGNORE INTO forum_actor(account,grant_id,actor)
                 VALUES(?1,?2,?3)",
            params![self.account, op.grant, actor],
        )?;
        for parent in parents {
            db.execute(
                "INSERT INTO forum_edge VALUES(?1,?2,?3)",
                params![self.account, parent, id],
            )?;
        }
        let charge = header.len() + body.map_or(0, str::len) + 640 + parents.len() * 192;
        // A cancellation can spend the reserve of the head it supersedes.
        // Release it in this same transaction before checking the final total.
        let positive = matches!(kind, LIKE | COMMENT);
        if positive {
            self.charge_record(db, op, charge as i64, REVERSAL)?;
        }
        self.resolve_pending(db, id)?;
        if !positive {
            self.charge_record(db, op, charge as i64, 0)?;
        }
        let pending: i64 = db.query_row(
            "SELECT count(*) FROM forum_action WHERE account=?1 AND state=0",
            [self.account],
            |r| r.get(0),
        )?;
        if pending > MAX_PENDING {
            return Err(reject("Discussion dependency queue full"));
        }
        Ok(())
    }

    fn dependency_state(&self, db: &Connection, id: Id, op: &Record) -> Result<i64> {
        let mut stmt = db.prepare_cached(
            "SELECT a.grant_id,a.actor,a.kind,a.state
             FROM forum_edge e
             LEFT JOIN forum_action a ON a.account=e.account AND a.id=e.parent
             WHERE e.account=?1 AND e.child=?2",
        )?;
        let mut rows = stmt.query(params![self.account, id])?;
        let mut state = ADMITTED;
        while let Some(row) = rows.next()? {
            let Some(grant) = row.get::<_, Option<Id>>(0)? else {
                state = WAITING;
                continue;
            };
            let kind = row.get::<_, i64>(2)?;
            let parent_state = row.get::<_, i64>(3)?;
            if grant != op.grant
                || row.get::<_, Id>(1)? != op.signer.account_ed25519_pub
                || parent_state == INVALID
                || match op.action {
                    Action::Vote { .. } => !matches!(kind, LIKE | UNLIKE),
                    Action::Delete { .. } => kind != COMMENT,
                    Action::Comment { .. } => true,
                }
            {
                return Ok(INVALID);
            }
            if parent_state == WAITING {
                state = WAITING;
            }
        }
        Ok(state)
    }

    fn resolve_pending(&self, db: &Connection, initial: Id) -> Result<()> {
        let mut queue = VecDeque::from([initial]);
        // Only the newly admitted ID and at most MAX_PENDING waiting rows
        // can change. Never walk an accepted historical branch.
        while let Some(id) = queue.pop_front() {
            let raw: Option<Vec<u8>> = db
                .query_row(
                    "SELECT header
                         FROM forum_action
                         WHERE account=?1 AND id=?2 AND state=0",
                    params![self.account, id],
                    |r| r.get(0),
                )
                .optional()?;
            let Some(raw) = raw else {
                continue;
            };
            let op: Record = unpack(&raw)?;
            let state = self.dependency_state(db, id, &op)?;
            if state == INVALID && id == initial {
                return Err(LogError::CorruptId);
            }
            if state != WAITING {
                db.execute(
                    "UPDATE forum_action SET state=?3,head=(kind<2 AND ?3=1)
                     WHERE account=?1 AND id=?2",
                    params![self.account, id, state],
                )?;
                if state == ADMITTED {
                    let actor = op.signer.account_ed25519_pub;
                    let key = self.stream_key(&op.grant, &actor);
                    // An older profile may have a complete actor graph but no
                    // export order. Never create a stream missing its ancestors.
                    if actor == self.account
                        || self.tip_on(db, &key)?.ordinal != 0
                        || !db.query_row(
                            "SELECT EXISTS(SELECT 1 FROM forum_action
                            WHERE account=?1 AND grant_id=?2 AND actor=?3 AND state=1 AND id<>?4)",
                            params![self.account, op.grant, actor, id],
                            |r| r.get::<_, bool>(0),
                        )?
                    {
                        self.append_history(db, &key, &id)?;
                    }
                    match &op.action {
                        Action::Vote { .. } => {
                            let removed = db.execute(
                                "UPDATE forum_action SET head=0
                                 WHERE account=?1 AND head=1 AND kind=1 AND id IN (SELECT parent
                                 FROM forum_edge
                                 WHERE account=?1 AND child=?2)",
                                params![self.account, id],
                            )?;
                            db.execute(
                                "UPDATE forum_action SET head=0
                                 WHERE account=?1 AND head=1 AND kind=0 AND id IN (SELECT parent
                                 FROM forum_edge
                                 WHERE account=?1 AND child=?2)",
                                params![self.account, id],
                            )?;
                            if removed != 0 {
                                self.charge_record(db, &op, 0, -(removed as i64) * REVERSAL)?;
                            }
                        }
                        Action::Delete { target } => {
                            let removed = db.execute(
                                "UPDATE forum_action SET deleted=1,body=NULL
                                 WHERE account=?1 AND id=?2 AND deleted=0",
                                params![self.account, target],
                            )?;
                            if removed != 0 {
                                self.charge_record(db, &op, 0, -REVERSAL)?;
                            }
                        }
                        Action::Comment { .. } => {}
                    }
                }
                let mut children = db.prepare_cached(
                    "SELECT e.child
                     FROM forum_edge e
                     JOIN forum_action a ON a.account=e.account AND a.id=e.child
                     WHERE e.account=?1 AND e.parent=?2 AND a.state=0",
                )?;
                for child in children.query_map(params![self.account, id], |r| r.get::<_, Id>(0))? {
                    let child = child?;
                    if !queue.contains(&child) {
                        queue.push_back(child);
                    }
                }
            }
            if matches!(op.action, Action::Vote { .. }) {
                self.refresh_vote(db, &op.grant, &op.signer.account_ed25519_pub)?;
            }
        }
        Ok(())
    }

    fn refresh_vote(&self, db: &Connection, grant: &Id, actor: &Id) -> Result<()> {
        let key = params![self.account, grant, actor];
        let (old, gap): (i64, i64) = db.query_row(
            "SELECT liked,gap
                 FROM forum_actor
                 WHERE account=?1 AND grant_id=?2 AND actor=?3",
            key,
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let pending: i64 = db.query_row(
            "SELECT EXISTS(SELECT 1
             FROM forum_action
             WHERE account=?1 AND grant_id=?2 AND actor=?3 AND state=0 AND kind<2)",
            key,
            |r| r.get(0),
        )?;
        let liked: i64 = if pending == 0 {
            db.query_row(
                "SELECT coalesce(min(kind),0)
                 FROM forum_action
                 WHERE account=?1 AND grant_id=?2 AND actor=?3 AND head=1",
                key,
                |r| r.get(0),
            )?
        } else {
            0
        };
        if (old, gap) != (liked, pending) {
            db.execute(
                "UPDATE forum_actor SET liked=?4,gap=?5
                 WHERE account=?1 AND grant_id=?2 AND actor=?3",
                params![self.account, grant, actor, liked, pending],
            )?;
            db.execute(
                "UPDATE forum_discussion SET likes=likes+?3,gaps=gaps+?4
                 WHERE account=?1 AND grant_id=?2",
                params![self.account, grant, liked - old, pending - gap],
            )?;
        }
        Ok(())
    }
}
