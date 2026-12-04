use super::*;

const CACHE_BYTES: i64 = 16 * 1024 * 1024;
const CACHE_ENTRIES: i64 = 2048;
const TTL_MS: i64 = 30 * 24 * 60 * 60 * 1000;
const ROW_OVERHEAD: usize = 256;

struct CachedCopy {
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

    fn trim(&self, db: &Connection, peer: &[u8; 32], id: [u8; 16]) -> Result<()> {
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
        signing::verify(summary, peer, account, body)?;
        self.write(|db| {
            let now = cache_clock();
            self.expire(db, now)?;
            self.save_copy(db, summary, body, now)?;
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

    fn save_copy(
        &self,
        db: &Connection,
        summary: &ForumSummary,
        body: Option<&str>,
        now: i64,
    ) -> Result<()> {
        let peer = &summary.certificate.device_ed25519_pub;
        let account = &summary.certificate.account_ed25519_pub;
        let previous = db
            .query_row(
                "SELECT summary, body, body_revision, accessed FROM nearby_forum_reader
                 WHERE account=?1 AND device=?2 AND id=?3",
                params![self.account, peer, summary.post_id],
                |r| {
                    Ok(CachedCopy {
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
                if summary.revision < old.revision
                    || (summary.revision == old.revision && raw != copy.summary)
                    || (summary.revision > old.revision && old.withdrawn)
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
                copy
            }
            None => CachedCopy {
                summary: Vec::new(),
                body: None,
                body_revision: None,
                accessed: now,
            },
        };
        if summary.withdrawn {
            copy.body = None;
            copy.body_revision = None;
        }
        if let Some(body) = body {
            copy.body = Some(body.to_owned());
            copy.body_revision = Some(summary.revision as i64);
            copy.accessed = now;
        }
        let charge = raw.len() + copy.body.as_ref().map_or(0, String::len) + ROW_OVERHEAD;
        db.execute(
                "INSERT INTO nearby_forum_reader(
                     account, device, device_id, id, summary, revision, withdrawn,
                     body, body_revision, charge, accessed
                 ) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)
                 ON CONFLICT(account,device,id) DO UPDATE SET
                     summary=excluded.summary, revision=excluded.revision, withdrawn=excluded.withdrawn,
                     body=excluded.body, body_revision=excluded.body_revision,
                     charge=excluded.charge, accessed=excluded.accessed",
                params![self.account, peer, PublicIdentity::user_id_from(peer), summary.post_id,
                    raw, summary.revision as i64, summary.withdrawn, copy.body, copy.body_revision, charge as i64, copy.accessed],
            )?;
        Ok(())
    }

    pub(crate) fn cached_ids(&self, peer: &[u8; 32]) -> Result<Vec<([u8; 16], u64)>> {
        self.read(|db| {
            let mut stmt = db.prepare_cached(
                "SELECT id, revision FROM nearby_forum_reader
                 WHERE account=?1 AND device=?2 AND withdrawn=0 AND accessed>?3
                 ORDER BY id LIMIT ?4",
            )?;
            let rows = stmt.query_map(
                params![
                    self.account,
                    peer,
                    cache_clock().saturating_sub(TTL_MS),
                    CACHE_ENTRIES
                ],
                |r| Ok((r.get(0)?, r.get::<_, i64>(1)? as u64)),
            )?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
    }

    pub(crate) fn cached_summary(
        &self,
        peer: &[u8; 32],
        id: [u8; 16],
    ) -> Result<Option<ForumSummary>> {
        self.read(|db| {
            let raw: Option<Vec<u8>> = db
                .query_row(
                    "SELECT summary FROM nearby_forum_reader
                 WHERE account=?1 AND device=?2 AND id=?3 AND accessed>?4",
                    params![self.account, peer, id, cache_clock().saturating_sub(TTL_MS)],
                    |r| r.get(0),
                )
                .optional()?;
            raw.as_deref().map(decode).transpose()
        })
    }

    pub(crate) fn snapshot_page(&self, offset: usize) -> Result<(Vec<ForumEntry>, bool)> {
        const PAGE: usize = 128;
        if offset > (author::MAX_RECORDS + CACHE_ENTRIES) as usize {
            return Ok((Vec::new(), false));
        }
        self.write(|db| {
            self.expire(db, cache_clock())?;
            // SQLite streams each branch from its ordered partial index. OFFSET skips
            // rows within this local view. Only a page of summary blobs enters Rust.
            let mut stmt = db.prepare_cached(
                "SELECT summary, 1, NULL FROM (
                    SELECT summary FROM nearby_forum_original
                    WHERE account=?1 AND device=?2 AND body IS NOT NULL ORDER BY ordinal DESC
                 ) UNION ALL SELECT summary, 0, body_revision FROM (
                    SELECT summary, body_revision FROM nearby_forum_reader
                    WHERE account=?1 AND withdrawn=0 ORDER BY ordinal DESC
                 ) LIMIT ?3 OFFSET ?4",
            )?;
            let rows = stmt.query_map(
                params![self.account, self.device, (PAGE + 1) as i64, offset as i64],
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
                entries.push(ForumEntry {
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
                 RETURNING summary, body, body_revision",
                    params![self.account, device_id, id, now],
                    |r| {
                        Ok((
                            r.get::<_, Vec<u8>>(0)?,
                            r.get(1)?,
                            r.get::<_, Option<i64>>(2)?.map(|n| n as u64),
                        ))
                    },
                )
                .optional()?;
            row.map(|(raw, body, body_revision)| {
                Ok(ForumEntry {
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
