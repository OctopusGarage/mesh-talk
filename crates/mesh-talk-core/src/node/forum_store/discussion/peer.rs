//! A direct stream belongs to the live peer. A negotiated carried stream
//! still binds every signed record and proof to one selected actor.
//! A cursor represents verified headers and complete bodies or deletions.
use super::*;
use exchange::{Evidence, Inventory};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::node) struct Access {
    pub grant: Grant,
    pub choices: DiscussionChoices,
    pub closure: Option<ForumSummary>,
}

#[derive(Clone, Copy)]
pub(in crate::node) struct Source {
    pub grant: Id,
    pub actor: Id,
    pub sender: Id,
    pub device: Id,
}

impl Source {
    fn checkpoint_key(&self) -> Id {
        if self.actor == self.sender {
            return self.device;
        }
        Sha256::new()
            .chain_update(b"mesh-talk-discussion-carrier-v1")
            .chain_update(self.sender)
            .chain_update(self.device)
            .finalize()
            .into()
    }
}

pub(in crate::node) struct Import {
    pub source: Source,
    pub expected: Cursor,
    pub repair: Option<Id>,
    pub page: Inventory,
    pub needed: Vec<Id>,
    pub rows: Vec<Evidence>,
}

impl ForumStore {
    pub(in crate::node) fn exchange_enabled(&self) -> Result<bool> {
        // Startup must not create a forum for profiles without consent.
        self.storage.database().read(|db| {
            self.storage.check_participant_account_on(db)?;
            if !db.table_exists(None, "forum_consent")? {
                return Ok(false);
            }
            Ok(db.query_row(
                "SELECT EXISTS(SELECT 1 FROM forum_consent c JOIN forum_discussion d
                  ON c.account=d.account AND c.grant_id=d.grant_id
                  WHERE c.account=?1 AND c.device=?2 AND (c.participate=1 OR c.carry=1)
                  AND d.conflict IS NULL AND (d.withdrawal IS NULL OR c.carry=1))",
                params![self.account, self.device],
                |r| r.get(0),
            )?)
        })
    }

    pub(in crate::node) fn exchange_access(&self, id: &Id) -> Result<Option<Access>> {
        self.read(|db| {
            let choices = self.choices_on(db, id)?;
            if !choices.participate && !choices.carry {
                return Ok(None);
            }
            let Some((bytes, closed)) = db
                .query_row(
                    "SELECT proof,withdrawal FROM forum_discussion
                 WHERE account=?1 AND grant_id=?2 AND conflict IS NULL",
                    params![self.account, id],
                    |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, Option<Vec<u8>>>(1)?)),
                )
                .optional()?
            else {
                return Ok(None);
            };
            if closed.is_some() && !choices.carry {
                return Ok(None);
            }
            let grant: Grant = unpack(&bytes)?;
            if grant.id() != *id || !grant.valid() {
                return Err(LogError::BadSignature);
            }
            let closure = closed.as_deref().map(decode).transpose()?;
            Ok(Some(Access {
                grant,
                choices,
                closure,
            }))
        })
    }

    pub(in crate::node) fn accept_closure(
        &self,
        grant: &Id,
        s: &ForumSummary,
        allowed: impl Fn() -> bool,
    ) -> Result<()> {
        self.write(|db| {
            let live = self.grant_on(db, grant)?;
            if !live.closes(s) {
                return Err(LogError::BadSignature);
            }
            signing::verify(
                s,
                &s.certificate.device_ed25519_pub,
                &live.post.author,
                None,
            )?;
            self.observe_saved(db, s, None)?;
            current(allowed())
        })
    }

    fn checkpoint(&self, db: &Connection, source: Source) -> Result<Cursor> {
        Ok(db
            .query_row(
                "SELECT ordinal,prefix FROM forum_peer_cursor
            WHERE account=?1 AND grant_id=?2 AND actor=?3 AND device=?4",
                params![
                    self.account,
                    source.grant,
                    source.actor,
                    source.checkpoint_key()
                ],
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

    /// A large sweep can evict every checkpoint from its previous pass.
    /// Reconstruct at most one page from *local, complete* evidence before
    /// requesting an already known carried stream. Never synthesize a receipt
    /// or trust an offered total, a journal prefix alone, or an unverified ID.
    pub(in crate::node) fn has_carried_prefix(&self, source: Source, tip: Cursor) -> Result<bool> {
        self.read(|db| {
            if self.checkpoint(db, source)? == tip {
                return Ok(true);
            }
            if tip.ordinal == 0 || tip.ordinal as usize > HISTORY_PAGE {
                return Ok(false);
            }
            let key = self.stream_key(&source.grant, &source.actor);
            let mut q = db.prepare_cached(
                "SELECT j.id FROM forum_journal j
                 JOIN forum_action a ON a.account=j.account AND a.id=j.id
                 WHERE j.account=?1 AND j.grant_id=?2 AND j.ordinal BETWEEN 1 AND ?3
                 AND a.grant_id=?4 AND a.actor=?5 AND a.state=1
                 AND (a.kind!=2 OR a.body IS NOT NULL OR a.deleted=1)
                 ORDER BY j.ordinal",
            )?;
            let mut cursor = Cursor::default();
            for id in q.query_map(
                params![self.account, key, tip.ordinal, source.grant, source.actor],
                |row| row.get(0),
            )? {
                cursor = cursor.next(id?).ok_or(LogError::SequenceExhausted)?;
            }
            Ok(cursor == tip)
        })
    }

    pub(in crate::node) fn peer_since(&self, source: Source) -> Result<(Cursor, Option<Id>)> {
        self.read(|db| {
            let cursor = self.checkpoint(db, source)?;
            let repair = db
                .query_row(
                    "SELECT e.parent FROM forum_action a
                 JOIN forum_edge e ON e.account=a.account AND e.child=a.id
                 LEFT JOIN forum_action p ON p.account=e.account AND p.id=e.parent
                 WHERE a.account=?1 AND a.grant_id=?2 AND a.actor=?3 AND a.state=0
                 AND p.id IS NULL LIMIT 1",
                    params![self.account, source.grant, source.actor],
                    |r| r.get(0),
                )
                .optional()?;
            Ok((cursor, repair))
        })
    }

    pub(in crate::node) fn peer_need(
        &self,
        source: Source,
        expected: Cursor,
        page: &Inventory,
    ) -> Result<Vec<Id>> {
        if page.end().is_none() || (page.base != expected && page.base != Cursor::default()) {
            return Err(LogError::CorruptId);
        }
        self.read(|db| {
            let mut q = db.prepare_cached(
                "SELECT EXISTS(SELECT 1 FROM forum_action WHERE account=?1 AND id=?2
                 AND grant_id=?3 AND actor=?4 AND state=1
                 AND (kind!=2 OR body IS NOT NULL OR deleted=1))",
            )?;
            let mut needed = Vec::new();
            for id in page.all() {
                if !q.query_row(params![self.account, id, source.grant, source.actor], |r| {
                    r.get::<_, bool>(0)
                })? {
                    needed.push(*id);
                }
            }
            Ok(needed)
        })
    }

    fn save_checkpoint(&self, db: &Connection, s: Source, next: Cursor) -> Result<()> {
        db.execute(
            "INSERT OR REPLACE INTO forum_peer_cursor(account,grant_id,actor,device,ordinal,prefix)
                VALUES(?1,?2,?3,?4,?5,?6)",
            params![
                self.account,
                s.grant,
                s.actor,
                s.checkpoint_key(),
                next.ordinal,
                next.prefix
            ],
        )?;
        // Evict progress only. A later encounter falls back to exact ID pages.
        db.execute("DELETE FROM forum_peer_cursor WHERE seq IN (
            SELECT seq FROM forum_peer_cursor WHERE account=?1 ORDER BY seq DESC LIMIT 1 OFFSET 1024)",
            [self.account])?;
        Ok(())
    }

    fn retained_bytes(&self, db: &Connection) -> Result<i64> {
        Ok(db.query_row(
            "SELECT used FROM forum_usage WHERE account=?1",
            [self.account],
            |r| r.get(0),
        )?)
    }

    pub(in crate::node) fn merge_peer(
        &self,
        import: &Import,
        allowed: impl Fn() -> bool,
    ) -> Result<(Cursor, bool)> {
        let Import {
            source: s,
            expected,
            repair,
            page,
            needed,
            rows,
        } = import;
        let next = page.end().ok_or(LogError::CorruptId)?;
        if s.actor == self.account
            || s.sender == self.account
            || (page.base != *expected && page.base != Cursor::default())
            || needed.len() != rows.len()
            || needed.len() > page.all().count()
        {
            return Err(LogError::CorruptId);
        }
        self.write(|db| {
            current(allowed())?;
            self.grant_on(db, &s.grant)?;
            let choices = self.choices_on(db, &s.grant)?;
            current(choices.participate || choices.carry)?;
            current(self.checkpoint(db, *s)? == *expected)?;
            let before = self.retained_bytes(db)?;
            let mut offered = page.all();
            for (id, row) in needed.iter().zip(rows) {
                if !offered.any(|item| item == id) || row.record.id() != *id || !row.complete() {
                    return Err(LogError::CorruptId);
                }
                if page.priority.contains(id)
                    && *repair != Some(*id)
                    && !matches!(
                        row.record.action,
                        Action::Delete { .. } | Action::Vote { liked: false, .. }
                    )
                {
                    return Err(LogError::CorruptId);
                }
                let admit = |op: &Record, text: Option<&str>| {
                    if op.grant != s.grant || op.signer.account_ed25519_pub != s.actor {
                        return Err(LogError::BadSignature);
                    }
                    self.admit_record(db, op, text, None)
                };
                if let Some(header) = &row.counterpart
                    && matches!(header.action, Action::Comment { .. })
                {
                    admit(header, None)?;
                }
                admit(&row.record, row.body.as_deref())?;
                if let Some(proof) = &row.counterpart
                    && matches!(proof.action, Action::Delete { .. })
                {
                    admit(proof, None)?;
                }
            }
            // The ordered journal is topological. Early controls can wait for
            // parents, but a gap in the ordered page cannot advance its cursor.
            let mut q = db.prepare_cached(
                "SELECT EXISTS(SELECT 1 FROM forum_action WHERE account=?1 AND id=?2
                 AND grant_id=?3 AND actor=?4 AND state=1
                 AND (kind!=2 OR body IS NOT NULL OR deleted=1))",
            )?;
            for id in &page.ids {
                if !q.query_row(params![self.account, id, s.grant, s.actor], |r| {
                    r.get::<_, bool>(0)
                })? {
                    return Err(reject("Incomplete discussion page"));
                }
            }
            // An early control from another source must not prevent a
            // shorter, complete branch from supplying a missing parent.
            if next == page.tip {
                for id in &page.priority {
                    if !q.query_row(params![self.account, id, s.grant, s.actor], |r| {
                        r.get::<_, bool>(0)
                    })? {
                        return Err(reject("Incomplete discussion dependencies"));
                    }
                }
            }
            let added = self.retained_bytes(db)? - before;
            if added > 0 {
                let supplied: i64 = db.query_row(
                    "INSERT INTO forum_sender_usage VALUES(?1,?2,?3)
                     ON CONFLICT(account,sender) DO UPDATE SET used=used+?3 RETURNING used",
                    params![self.account, s.sender, added],
                    |r| r.get(0),
                )?;
                if supplied > 8 * 1024 * 1024 {
                    return Err(reject("Discussion sender storage limit reached"));
                }
                let bytes: i64 = db.query_row(
                    "SELECT coalesce(sum(used+reserved),0) FROM forum_actor
                    WHERE account=?1 AND actor=?2",
                    params![self.account, s.actor],
                    |r| r.get(0),
                )?;
                if bytes > 8 * 1024 * 1024 {
                    return Err(reject("Discussion peer storage limit reached"));
                }
            }
            if *expected != next {
                self.save_checkpoint(db, *s, next)?;
            }
            current(allowed())?;
            Ok((next, added > 0))
        })
    }
}
