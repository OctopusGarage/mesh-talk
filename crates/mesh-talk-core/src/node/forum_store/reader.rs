use super::*;

const CACHE_BYTES: i64 = 16 * 1024 * 1024;
const CACHE_ENTRIES: i64 = 2048;
pub(super) const TTL_MS: i64 = 30 * 24 * 60 * 60 * 1000;
const ROW_OVERHEAD: usize = 256;

// Older installations indexed cache rows by the serving device alone.
pub(super) fn migrate_authors(db: &Connection) -> Result<()> {
    if !db.column_exists(None, "nearby_forum_reader", "author_key")? {
        db.execute_batch("ALTER TABLE nearby_forum_reader ADD COLUMN author_key BLOB;")?;
    }
    db.execute_batch("CREATE INDEX IF NOT EXISTS nearby_forum_reader_author ON nearby_forum_reader(account,author_key,id)")?;
    let mut pending =
        db.prepare("SELECT ordinal,summary FROM nearby_forum_reader WHERE author_key IS NULL")?;
    let rows = pending
        .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Vec<u8>>(1)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for (ordinal, raw) in rows {
        let author = decode(&raw)?.certificate.account_ed25519_pub;
        db.execute(
            "UPDATE nearby_forum_reader SET author_key=?1 WHERE ordinal=?2",
            params![author, ordinal],
        )?;
    }
    Ok(())
}

struct CachedCopy {
    markdown: bool,
    summary: Vec<u8>,
    body: Option<String>,
    body_revision: Option<i64>,
    accessed: i64,
}

impl ForumStore {
    fn expire(&self, db: &Connection, now: i64) -> Result<()> {
        db.execute(
            "DELETE FROM nearby_forum_reader WHERE account=?1 AND accessed<=?2",
            params![self.account, now.saturating_sub(TTL_MS)],
        )?;
        Ok(())
    }

    pub(super) fn trim(&self, db: &Connection, peer: &[u8; 32], id: [u8; 16]) -> Result<()> {
        let (mut count, mut bytes): (i64, i64) = db.query_row(
            "SELECT count(*), coalesce(sum(charge),0) FROM nearby_forum_reader WHERE account=?1",
            [self.account],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        while count > CACHE_ENTRIES || bytes > CACHE_BYTES {
            let charge: i64 = db.query_row(
                "DELETE FROM nearby_forum_reader WHERE ordinal=(
                     SELECT ordinal FROM nearby_forum_reader
                     WHERE account=?1 AND (device!=?2 OR id!=?3)
                     ORDER BY accessed, ordinal LIMIT 1
                 ) RETURNING charge",
                params![self.account, peer, id],
                |r| r.get(0),
            )?;
            count -= 1;
            bytes -= charge;
        }
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn cache(
        &self,
        peer: &[u8; 32],
        account: &[u8; 32],
        summary: &ForumSummary,
        body: Option<&str>,
    ) -> Result<()> {
        if body.is_none() {
            return self.cache_summaries(peer, account, std::slice::from_ref(summary));
        }
        if peer == &self.device {
            return Err(reject("Cannot cache local originals"));
        }
        self.cache_complete_body(
            peer,
            account,
            summary,
            body.expect("body checked above"),
            &[],
        )
    }

    pub(crate) fn cache_complete_body(
        &self,
        peer: &[u8; 32],
        account: &[u8; 32],
        summary: &ForumSummary,
        body: &str,
        images: &[Vec<u8>],
    ) -> Result<()> {
        if peer == &self.device {
            return Err(reject("Cannot cache local originals"));
        }
        signing::verify(summary, peer, account, Some(body))?;
        self.write(|db| {
            let now = cache_clock();
            self.expire(db, now)?;
            self.save_copy(db, summary, Some(body), now)?;
            if mesh_talk_protocol::forum::is_signed_markdown(summary, body) {
                let retained: bool = db.query_row(
                    "SELECT EXISTS(SELECT 1 FROM nearby_forum_image_owner WHERE body=?1)",
                    [body],
                    |row| row.get(0),
                )?;
                if retained {
                    self.install_replica_images_on(db, body, images)?;
                }
            } else if !images.is_empty() {
                return Err(LogError::CorruptId);
            }
            self.trim(db, peer, summary.post_id)
        })
    }

    pub(crate) fn cache_summaries(
        &self,
        peer: &[u8; 32],
        account: &[u8; 32],
        summaries: &[ForumSummary],
    ) -> Result<()> {
        if summaries.len() > mesh_talk_protocol::forum::PAGE_SIZE {
            return Err(LogError::InvalidPageBudget);
        }
        if summaries.is_empty() {
            return Ok(());
        }
        if peer == &self.device {
            return Err(reject("Cannot cache local originals"));
        }
        // Compare against previously verified rows under one read lock; unchanged
        // refreshes avoid signature checks, write transactions and LRU updates.
        let pending = self.read(|db| {
            let mut stmt = db.prepare_cached(
                "SELECT summary FROM nearby_forum_reader
                 WHERE account=?1 AND device=?2 AND id=?3 AND accessed>?4",
            )?;
            let cutoff = cache_clock().saturating_sub(TTL_MS);
            let mut changed = Vec::new();
            for summary in summaries {
                if &summary.certificate.device_ed25519_pub != peer
                    || &summary.certificate.account_ed25519_pub != account
                {
                    return Err(LogError::BadSignature);
                }
                let existing: Option<Vec<u8>> = stmt
                    .query_row(params![self.account, peer, summary.post_id, cutoff], |r| {
                        r.get(0)
                    })
                    .optional()?;
                if existing.as_deref() != Some(&encode(summary)?) {
                    changed.push(summary);
                }
            }
            Ok(changed)
        })?;
        let Some(last) = pending.last() else {
            return Ok(());
        };
        for summary in &pending {
            signing::verify(summary, peer, account, None)?;
        }
        self.write(|db| {
            let now = cache_clock();
            self.expire(db, now)?;
            for summary in &pending {
                self.save_copy(db, summary, None, now)?;
            }
            self.trim(db, peer, last.post_id)
        })
    }

    pub(super) fn save_copy(
        &self,
        db: &Connection,
        summary: &ForumSummary,
        body: Option<&str>,
        now: i64,
    ) -> Result<()> {
        let peer = &summary.certificate.device_ed25519_pub;
        let account = &summary.certificate.account_ed25519_pub;
        // A saved withdrawal still protects the board after ordinary rows are cleared.
        if !summary.withdrawn {
            let retired:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM nearby_forum_favorite WHERE account=?1 AND author=?2 AND id=?3 AND withdrawn=1)",params![self.account,account,summary.post_id],|r|r.get(0))?;
            if retired {
                return Ok(());
            }
        }
        let previous = db
            .query_row(
                "SELECT summary, body, body_revision, accessed, markdown FROM nearby_forum_reader
                 WHERE account=?1 AND author_key=?2 AND id=?3 ORDER BY withdrawn DESC,revision DESC,ordinal DESC LIMIT 1",
                params![self.account, account, summary.post_id],
                |r| {
                    Ok(CachedCopy {
                        markdown:r.get(4)?,
                        summary: r.get(0)?,
                        body: r.get(1)?,
                        body_revision: r.get(2)?,
                        accessed: r.get(3)?,
                    })
                },
            )
            .optional()?;

        let raw = encode(summary)?;
        let mut copy = match previous {
            Some(copy) => {
                let old = decode(&copy.summary)?;
                if old.certificate.device_ed25519_pub != *peer {
                    if old.withdrawn || (!summary.withdrawn && summary.revision < old.revision) {
                        return Ok(());
                    }
                    if old.created_at_ms != summary.created_at_ms {
                        return Err(reject("Nearby post identity collision"));
                    }
                    if old.revision == summary.revision
                        && !summary.withdrawn
                        && old.digest > summary.digest
                    {
                        // Stay on the last verified complete version until the owner merges concurrent edits.
                        return Ok(());
                    }
                    db.execute("UPDATE nearby_forum_reader SET device=?1,device_id=?2 WHERE account=?3 AND author_key=?4 AND id=?5",
                        params![peer, PublicIdentity::user_id_from(peer),self.account,account,summary.post_id])?;
                } else if (!summary.withdrawn && summary.revision < old.revision)
                    || (summary.revision == old.revision
                        && raw != copy.summary
                        && !summary.withdrawn
                        && summary.digest <= old.digest)
                    || (!summary.withdrawn && old.withdrawn)
                    || old.certificate.account_ed25519_pub != *account
                    || summary.created_at_ms != old.created_at_ms
                {
                    return Err(reject("Stale or conflicting nearby post revision"));
                }
                if raw == copy.summary
                    && (body.is_none()
                        || (copy.body_revision == Some(summary.revision as i64)
                            && copy.body.as_deref() == body))
                {
                    return Ok(());
                }
                let mut copy = copy;
                if !summary.withdrawn
                    && old.revision == summary.revision
                    && old.digest != summary.digest
                {
                    copy.body = None;
                    copy.body_revision = None;
                }
                copy
            }
            None => CachedCopy {
                markdown: false,
                summary: Vec::new(),
                body: None,
                body_revision: None,
                accessed: now,
            },
        };
        self.observe_saved(db, summary, body)?;
        if summary.withdrawn {
            copy.body = None;
            copy.body_revision = None;
        }
        if let Some(body) = body {
            copy.markdown = mesh_talk_protocol::forum::is_signed_markdown(summary, body);
            copy.body = Some(body.to_owned());
            copy.body_revision = Some(summary.revision as i64);
            copy.accessed = now;
        }
        let charge = raw.len()
            + copy.body.as_deref().map_or(0, |body| {
                if copy.markdown {
                    media::body_charge(body)
                } else {
                    body.len()
                }
            })
            + ROW_OVERHEAD;
        db.execute(
                "INSERT INTO nearby_forum_reader(
                     account, device, device_id, id, summary, revision, withdrawn,
                     body, body_revision, charge, accessed,author_key,markdown,forum_updated,publisher,indexed_revision
                 ) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?6)
                 ON CONFLICT(account,device,id) DO UPDATE SET
                     summary=excluded.summary, revision=excluded.revision, withdrawn=excluded.withdrawn,
                     body=excluded.body, body_revision=excluded.body_revision,
                     charge=excluded.charge, accessed=excluded.accessed, markdown=excluded.markdown,forum_updated=excluded.forum_updated,publisher=excluded.publisher,indexed_revision=excluded.revision",
                params![self.account, peer, PublicIdentity::user_id_from(peer), summary.post_id,
                    raw, summary.revision as i64, summary.withdrawn, copy.body, copy.body_revision, charge as i64, copy.accessed, account, copy.markdown,i64::try_from(summary.updated_at_ms).unwrap_or(i64::MAX),summary.certificate.account_id()],
            )?;
        Ok(())
    }

    pub(crate) fn known_account_posts(
        &self,
        author: &[u8; 32],
    ) -> Result<Vec<mesh_talk_protocol::forum::KnownRevision>> {
        self.read(|db|{
            let mut stmt=db.prepare_cached("SELECT summary FROM nearby_forum_reader
                WHERE account=?1 AND author_key=?2 AND withdrawn=0 AND accessed>?3
                UNION ALL SELECT latest FROM nearby_forum_favorite WHERE account=?1 AND author=?2 AND withdrawn=0")?;
            let rows=stmt.query_map(params![self.account,author,cache_clock().saturating_sub(TTL_MS)],|r|r.get::<_,Vec<u8>>(0))?;
            let mut known=std::collections::BTreeMap::new();
            for row in rows {
                let summary = decode(&row?)?;
                let version = (summary.revision, summary.digest);
                let current = known.entry(summary.post_id).or_insert(version);
                *current = version.max(*current);
            }
            Ok(known.into_iter().map(|(id,(rev,digest))|(id,rev,digest)).collect())
        })
    }

    pub(crate) fn known_account_summary(
        &self,
        author: &[u8; 32],
        id: [u8; 16],
    ) -> Result<Option<ForumSummary>> {
        self.read(|db| {
            let mut stmt = db.prepare_cached(
                "SELECT summary FROM nearby_forum_reader WHERE account=?1 AND author_key=?2 AND id=?3 AND accessed>?4
                 UNION ALL SELECT latest FROM nearby_forum_favorite WHERE account=?1 AND author=?2 AND id=?3"
            )?;
            let mut rows = stmt.query(params![self.account, author, id, cache_clock().saturating_sub(TTL_MS)])?;
            let mut best = None;
            while let Some(row) = rows.next()? {
                let summary = decode(&row.get::<_, Vec<u8>>(0)?)?;
                let order = |s: &ForumSummary| (s.withdrawn, s.revision, s.digest);
                if best.as_ref().is_none_or(|old| order(&summary) > order(old)) {
                    best = Some(summary);
                }
            }
            Ok(best)
        })
    }

    pub(crate) fn author_source(&self, author: &str, id: [u8; 16]) -> Result<Option<String>> {
        self.read(|db|{
            let mut stmt=db.prepare_cached("SELECT summary,device_id FROM nearby_forum_reader WHERE account=?1 AND id=?2 AND withdrawn=0 AND accessed>?3")?;
            let mut rows=stmt.query(params![self.account,id,cache_clock().saturating_sub(TTL_MS)])?;
            while let Some(row)=rows.next()?{
                if decode(&row.get::<_,Vec<u8>>(0)?)?.certificate.account_id()==author {return Ok(Some(row.get(1)?));}
            }
            Ok(None)
        })
    }

    #[cfg(test)]
    pub(crate) fn cached_ids(&self, peer: &[u8; 32]) -> Result<Vec<([u8; 16], u64)>> {
        self.read(|db| {
            let mut stmt = db.prepare_cached(
                "SELECT id, min(revision) FROM (SELECT id,revision FROM nearby_forum_reader
                 WHERE account=?1 AND device=?2 AND withdrawn=0 AND accessed>?3
                 UNION ALL SELECT id,revision FROM nearby_forum_favorite WHERE account=?1 AND source=?2 AND withdrawn=0) GROUP BY id ORDER BY id LIMIT ?4",
            )?;
            let rows = stmt.query_map(
                params![
                    self.account,
                    peer,
                    cache_clock().saturating_sub(TTL_MS),
                    CACHE_ENTRIES + 256
                ],
                |r| Ok((r.get(0)?, r.get::<_, i64>(1)? as u64)),
            )?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
    }

    #[cfg(test)]
    pub(crate) fn cached_summary(
        &self,
        peer: &[u8; 32],
        id: [u8; 16],
    ) -> Result<Option<ForumSummary>> {
        self.read(|db| {
            let raw: Option<Vec<u8>> = db
                .query_row(
                    "SELECT summary FROM nearby_forum_reader
                 WHERE account=?1 AND device=?2 AND id=?3 AND accessed>?4 UNION ALL SELECT latest FROM nearby_forum_favorite WHERE account=?1 AND source=?2 AND id=?3 AND withdrawn=0 ORDER BY 1 LIMIT 1",
                    params![self.account, peer, id, cache_clock().saturating_sub(TTL_MS)],
                    |r| r.get(0),
                )
                .optional()?;
            raw.as_deref().map(decode).transpose()
        })
    }

    #[cfg(test)]
    pub(crate) fn snapshot_page(&self, offset: usize) -> Result<(Vec<ForumEntry>, bool)> {
        self.board_page(offset, false, None)
    }
    pub(crate) fn board_page(
        &self,
        offset: usize,
        recent: bool,
        author: Option<&str>,
    ) -> Result<(Vec<ForumEntry>, bool)> {
        self.board_selection(offset, recent, author, None)
    }
    pub(crate) fn board_selection(
        &self,
        offset: usize,
        recent: bool,
        author: Option<&str>,
        post: Option<[u8; 16]>,
    ) -> Result<(Vec<ForumEntry>, bool)> {
        const PAGE: usize = 128;
        if offset > (author::MAX_RECORDS + CACHE_ENTRIES) as usize {
            return Ok((Vec::new(), false));
        }
        self.write(|db| {
            self.expire(db, cache_clock())?;
            // SQLite streams each branch from its ordered partial index. OFFSET skips
            // rows within this local view. Only a page of summary blobs enters Rust.
            let filter = if author.is_some() { "AND publisher=?5" } else { "AND ?5 IS NULL" };
            let filter = if post.is_some() { format!("{filter} AND id=?6") } else { format!("{filter} AND ?6 IS NULL") };
            let originals = format!("SELECT summary,1 AS owned,NULL AS cached,forum_updated,ordinal
                FROM nearby_forum_original WHERE account=?1 AND device=?2 AND body IS NOT NULL {filter}");
            let copies = format!("SELECT summary,0,body_revision,forum_updated,ordinal
                FROM nearby_forum_reader WHERE account=?1 AND withdrawn=0 {filter}
                AND NOT EXISTS (SELECT 1 FROM nearby_forum_original o WHERE o.account=?1
                    AND o.device=?2 AND o.id=nearby_forum_reader.id AND nearby_forum_reader.author_key=?1)");
            let query = if recent {
                format!("{originals} UNION ALL {copies}
                    ORDER BY forum_updated DESC,ordinal DESC,owned DESC LIMIT ?3 OFFSET ?4")
            } else {
                format!("SELECT * FROM ({originals} ORDER BY ordinal DESC)
                    UNION ALL SELECT * FROM ({copies} ORDER BY ordinal DESC) LIMIT ?3 OFFSET ?4")
            };
            let mut stmt = db.prepare_cached(&query)?;
            let rows = stmt.query_map(
                params![self.account, self.device, (PAGE + 1) as i64, offset as i64,author,post],
                |r| {
                    Ok((
                        r.get::<_, Vec<u8>>(0)?,
                        r.get::<_, bool>(1)?,
                        r.get::<_, Option<i64>>(2)?.map(|n| n as u64),
                    ))
                },
            )?;
            let mut entries = Vec::new();
            for row in rows {
                let (raw, owned, revision) = row?;
                if entries.len() == PAGE {
                    return Ok((entries, true));
                }
                let summary = decode(&raw)?;
                let body_revision = if owned {
                    Some(summary.revision)
                } else {
                    revision
                };
                let choice = self.carry_choice_on(db, &summary, &raw)?;
                entries.push(ForumEntry {
                    carry_ticket: choice.ticket,
                    carry: choice.enabled,
                    carrier: choice.provider,
                    markdown: false,
                    summary,
                    body_revision,
                    owned,
                    body: None,
                });
            }
            Ok((entries, false))
        })
    }
    #[cfg(test)]
    pub(crate) fn snapshot(&self) -> Result<Vec<ForumEntry>> {
        Ok(self.snapshot_page(0)?.0)
    }

    pub(crate) fn entry(&self, device_id: &str, id: [u8; 16]) -> Result<Option<ForumEntry>> {
        if device_id == PublicIdentity::user_id_from(&self.device) {
            return Ok(self.record(id)?.and_then(|(summary, body)| {
                body.map(|body| ForumEntry {
                    carry_ticket: None,
                    carrier: None,
                    carry: None,
                    markdown: mesh_talk_protocol::forum::is_signed_markdown(&summary, &body),
                    body_revision: Some(summary.revision),
                    summary,
                    body: Some(body),
                    owned: true,
                })
            }));
        }
        self.write(|db| {
            let now = cache_clock();
            self.expire(db, now)?;
            let row = db
                .query_row(
                    "UPDATE nearby_forum_reader SET accessed=?4
                 WHERE account=?1 AND device_id=?2 AND id=?3 AND withdrawn=0
                 RETURNING summary, body, body_revision, markdown",
                    params![self.account, device_id, id, now],
                    |r| {
                        Ok((
                            r.get::<_, Vec<u8>>(0)?,
                            r.get(1)?,
                            r.get::<_, Option<i64>>(2)?.map(|n| n as u64),
                            r.get::<_, bool>(3)?,
                        ))
                    },
                )
                .optional()?;
            row.map(|(raw, body, body_revision, markdown)| {
                Ok(ForumEntry {
                    carry_ticket: None,
                    carrier: None,
                    carry: None,
                    markdown,
                    summary: decode(&raw)?,
                    body,
                    body_revision,
                    owned: false,
                })
            })
            .transpose()
        })
    }
}
