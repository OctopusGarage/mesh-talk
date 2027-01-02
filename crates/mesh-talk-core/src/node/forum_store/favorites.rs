//! An account's private saved versions. Only verified content enters this table.
use super::*;

const MAX_FAVORITES: usize = 256;

// The reviewed private note and, if present, the saved revision and content digest.
type ReviewedFavorite<'a> = (&'a str, Option<(u64, String)>);

pub(crate) struct SavedPost {
    pub note: String,
    pub latest: ForumSummary,
    pub saved: Option<ForumSummary>,
    pub body: Option<String>,
    pub device: String,
}

impl ForumStore {
    pub(crate) fn bookmark(&self, device: &str, id: [u8; 16]) -> Result<()> {
        let entry = self
            .entry(device, id)?
            .ok_or_else(|| reject("Post unavailable"))?;
        self.write(|db| self.bookmark_on(db, device, &entry))
    }

    pub(super) fn bookmark_on(
        &self,
        db: &Connection,
        device: &str,
        entry: &ForumEntry,
    ) -> Result<()> {
        let id = entry.summary.post_id;
        // Re-read inside the write transaction. A concurrent withdrawal or cache clear wins.
        let source = if entry.owned {
            db.query_row(
                    "SELECT summary,body,revision FROM nearby_forum_original WHERE account=?1 AND device=?2 AND id=?3 AND body IS NOT NULL",
                    params![self.account,self.device,id],
                    |r| Ok((r.get::<_,Vec<u8>>(0)?,r.get::<_,Option<String>>(1)?,r.get::<_,Option<i64>>(2)?))
                ).optional()?
        } else {
            db.query_row(
                    "SELECT summary,body,body_revision FROM nearby_forum_reader WHERE account=?1 AND device_id=?2 AND id=?3 AND withdrawn=0",
                    params![self.account,device,id],
                    |r| Ok((r.get::<_,Vec<u8>>(0)?,r.get::<_,Option<String>>(1)?,r.get::<_,Option<i64>>(2)?))
                ).optional()?
        };
        let (raw, body, revision) = source.ok_or_else(|| reject("Post unavailable"))?;
        if raw != encode(&entry.summary)? {
            return Err(reject("Post changed"));
        }
        let summary = &entry.summary;
        let author = summary.certificate.account_ed25519_pub;
        let count: i64 = db.query_row(
            "SELECT COUNT(*) FROM nearby_forum_favorite
             WHERE account=?1 AND NOT (author=?2 AND id=?3)",
            params![self.account, author, id],
            |r| r.get(0),
        )?;
        if count >= MAX_FAVORITES as i64 {
            return Err(reject("Saved post limit reached"));
        }
        db.execute(
            "INSERT INTO nearby_forum_favorite
                (account,author,id,source,device_id,latest,revision,withdrawn)
                VALUES (?1,?2,?3,?4,?5,?6,?7,0) ON CONFLICT(account,author,id) DO NOTHING",
            params![
                self.account,
                author,
                id,
                summary.certificate.device_ed25519_pub,
                device,
                raw,
                summary.revision as i64
            ],
        )?;
        self.observe_saved(
            db,
            summary,
            body.as_deref()
                .filter(|_| revision == Some(summary.revision as i64)),
        )
    }

    /// Background status and body fetches may update an existing cache row. A
    /// concurrent clear/remove must not recreate an evicted row or orphan media.
    pub(crate) fn reconcile_saved(
        &self,
        peer: &[u8; 32],
        author: &[u8; 32],
        summary: &ForumSummary,
        body: Option<&str>,
        images: &[Vec<u8>],
    ) -> Result<()> {
        signing::verify(summary, peer, author, body)?;
        self.write(|db|{
            let row:Option<Vec<u8>>=db.query_row("SELECT latest FROM nearby_forum_favorite WHERE account=?1 AND author=?2 AND id=?3",
                params![self.account,author,summary.post_id],|r|r.get(0)).optional()?;
            let Some(raw)=row else{return Ok(())};
            let old=decode(&raw)?;
            if old.withdrawn || old.created_at_ms!=summary.created_at_ms || (!summary.withdrawn && (old.revision,old.digest)>(summary.revision,summary.digest)){return Ok(());}
            if let Some(body)=body && mesh_talk_protocol::forum::is_signed_markdown(summary,body) {
                self.install_replica_images_on(db,body,images)?;
            }
            let cache:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM nearby_forum_reader WHERE account=?1 AND author_key=?2 AND id=?3)",
                params![self.account,author,summary.post_id],|r|r.get(0))?;
            if cache {
                self.save_copy(db,summary,body,cache_clock())?;
                self.trim(db,peer,summary.post_id)?;
            }
            self.observe_saved(db,summary,body)
        })
    }

    pub(super) fn observe_saved(
        &self,
        db: &Connection,
        summary: &ForumSummary,
        body: Option<&str>,
    ) -> Result<()> {
        if summary.certificate.account_ed25519_pub == self.account {
            self.invalidate_relay();
        }
        if summary.withdrawn {
            self.close_discussion(db, summary)?;
        }
        let previous: Option<Vec<u8>> = db
            .query_row(
                "SELECT latest FROM nearby_forum_favorite WHERE account=?1 AND author=?2 AND id=?3",
                params![
                    self.account,
                    summary.certificate.account_ed25519_pub,
                    summary.post_id
                ],
                |row| row.get(0),
            )
            .optional()?;
        let Some(previous) = previous else {
            return Ok(());
        };
        let old = decode(&previous)?;
        if old.withdrawn
            || old.created_at_ms != summary.created_at_ms
            || (!summary.withdrawn
                && (old.revision, old.digest) > (summary.revision, summary.digest))
        {
            return Ok(());
        }
        let raw = encode(summary)?;
        if previous != raw {
            self.invalidate_relay();
        }
        db.execute(
            "UPDATE nearby_forum_favorite SET latest=?4,revision=?5,withdrawn=?6,
                    saved=CASE WHEN ?7 IS NULL THEN saved ELSE ?4 END,
                    source=?8,device_id=?9,body=coalesce(?7,body),
                    markdown=CASE WHEN ?7 IS NULL THEN markdown ELSE ?10 END
                    WHERE account=?1 AND author=?2 AND id=?3 AND withdrawn=0
                    AND (?6 OR revision<=?5)",
            params![
                self.account,
                summary.certificate.account_ed25519_pub,
                summary.post_id,
                raw,
                summary.revision as i64,
                summary.withdrawn,
                body,
                summary.certificate.device_ed25519_pub,
                PublicIdentity::user_id_from(&summary.certificate.device_ed25519_pub),
                body.is_some_and(|b| mesh_talk_protocol::forum::is_signed_markdown(summary, b))
            ],
        )?;
        Ok(())
    }

    pub(crate) fn saved_posts(&self, offset: usize) -> Result<Vec<(SavedPost, bool)>> {
        self.read(|db| {
            // Match saved_carry_enabled for other authors without loading bodies
            // or opening a separate read for each entry on the page.
            let mut stmt = db.prepare_cached(
                "SELECT f.latest, f.saved, f.device_id, c.id IS NOT NULL
                 FROM nearby_forum_favorite f
                 LEFT JOIN nearby_forum_selected c
                   ON c.account=f.account AND c.device=?3 AND c.author=f.author
                   AND c.id=f.id AND f.author<>f.account
                 WHERE f.account=?1 ORDER BY f.rowid DESC LIMIT 33 OFFSET ?2",
            )?;
            let mut rows = stmt.query(params![
                self.account,
                offset.min(MAX_FAVORITES) as i64,
                self.device
            ])?;
            let mut page = Vec::new();
            while let Some(row) = rows.next()? {
                let saved = row.get::<_, Option<Vec<u8>>>(1)?;
                let post = SavedPost {
                    latest: decode(&row.get::<_, Vec<u8>>(0)?)?,
                    saved: saved.as_deref().map(decode).transpose()?,
                    body: None,
                    device: row.get(2)?,
                    note: String::new(),
                };
                page.push((post, row.get(3)?));
            }
            Ok(page)
        })
    }

    pub(crate) fn saved_post(&self, author: &str, id: [u8; 16]) -> Result<Option<SavedPost>> {
        self.read(|db| {
            // Account identifiers are derived from public keys; resolve the signed identity.
            let mut stmt=db.prepare_cached("SELECT latest,saved,body,device_id,note FROM nearby_forum_favorite WHERE account=?1 AND id=?2")?;
            let mut rows=stmt.query(params![self.account,id])?;
            while let Some(row)=rows.next()? {
                let latest=decode(&row.get::<_,Vec<u8>>(0)?)?;
                if latest.certificate.account_id()==author {
                    let saved=row.get::<_,Option<Vec<u8>>>(1)?.as_deref().map(decode).transpose()?;
                    return Ok(Some(SavedPost{latest,saved,body:row.get(2)?,device:row.get(3)?,note:row.get(4)?}));
                }
            }
            Ok(None)
        })
    }

    pub(crate) fn set_saved_note(
        &self,
        author: &str,
        id: [u8; 16],
        expected: &str,
        note: &str,
    ) -> Result<bool> {
        if note.chars().count() > 1000 || expected.chars().count() > 1000 {
            return Err(reject("Saved post note exceeds 1000 characters"));
        }
        let post = self
            .saved_post(author, id)?
            .ok_or_else(|| reject("Saved post unavailable"))?;
        self.write(|db| {
            let changed = db.execute(
                "UPDATE nearby_forum_favorite SET note=?4 WHERE account=?1 AND author=?2 AND id=?3 AND note=?5",
                params![
                    self.account,
                    post.latest.certificate.account_ed25519_pub,
                    id,
                    note, expected
                ],
            )?;
            Ok(changed == 1)
        })
    }

    pub(crate) fn remove_saved(&self, author: &str, id: [u8; 16]) -> Result<()> {
        self.remove_saved_if(author, id, None).map(|_| ())
    }

    pub(crate) fn remove_saved_if(
        &self,
        author: &str,
        id: [u8; 16],
        expected: Option<ReviewedFavorite<'_>>,
    ) -> Result<bool> {
        let Some(post) = self.saved_post(author, id)? else {
            return Ok(false);
        };
        if let Some((note, copy)) = &expected
            && (post.note != *note
                || post
                    .saved
                    .as_ref()
                    .map(|s| (s.revision, hex::encode(s.digest)))
                    != *copy)
        {
            return Ok(false);
        }
        let saved = post.saved.as_ref().map(encode).transpose()?;
        self.write(|db| {
            let removed = db.execute(
                "DELETE FROM nearby_forum_favorite WHERE account=?1 AND author=?2 AND id=?3
                 AND (?4 OR (note=?5 AND saved IS ?6))",
                params![
                    self.account,
                    post.latest.certificate.account_ed25519_pub,
                    id,
                    expected.is_none(),
                    post.note,
                    saved
                ],
            )?;
            if removed == 1 {
                self.invalidate_relay();
            }
            Ok(removed == 1)
        })
    }

    pub(crate) fn reader_cache_bytes(&self) -> Result<i64> {
        self.read(|db| {
            Ok(db.query_row(
                "SELECT coalesce(sum(charge),0) FROM nearby_forum_reader WHERE account=?1",
                [self.account],
                |row| row.get(0),
            )?)
        })
    }

    pub(crate) fn clear_reader_cache(&self) -> Result<()> {
        self.write(|db| {
            db.execute(
                "DELETE FROM nearby_forum_carry AS c WHERE account=?1 AND author<>account
                 AND NOT EXISTS (SELECT 1 FROM nearby_forum_favorite AS f
                     WHERE f.account=c.account AND f.author=c.author AND f.id=c.id)",
                [self.account],
            )?;
            db.execute(
                "DELETE FROM nearby_forum_reader WHERE account=?1",
                [self.account],
            )?;
            Ok(())
        })
    }

    pub(crate) fn incomplete_saved(&self, author: &[u8; 32]) -> Result<Vec<[u8; 16]>> {
        self.read(|db|{
            let mut stmt=db.prepare_cached("SELECT id FROM nearby_forum_favorite WHERE account=?1 AND author=?2 AND withdrawn=0 AND (saved IS NULL OR latest!=saved) ORDER BY rowid")?;
            let rows=stmt.query_map(params![self.account,author],|r|r.get(0))?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
    }
}

impl ForumStore {
    // Startup can park without creating forum tables for accounts that never use posts.
    pub(crate) fn watched_authors(&self) -> Result<std::collections::BTreeSet<String>> {
        self.storage.database().read(|db|{
            self.storage.check_participant_account_on(db)?;
            if !db.table_exists(None,"nearby_forum_favorite")? {return Ok(Default::default());}
            let mut stmt=db.prepare_cached("SELECT latest FROM nearby_forum_favorite WHERE account=?1 AND author!=?1 AND withdrawn=0 GROUP BY author")?;
            let rows=stmt.query_map([self.account],|r|r.get::<_,Vec<u8>>(0))?;
            rows.map(|row|Ok(decode(&row?)?.certificate.account_id())).collect()
        })
    }

    pub(crate) fn favorite_revisions(
        &self,
        author: &[u8; 32],
    ) -> Result<Vec<mesh_talk_protocol::forum::KnownRevision>> {
        self.read(|db|{
            let mut stmt=db.prepare_cached("SELECT latest FROM nearby_forum_favorite WHERE account=?1 AND author=?2 AND withdrawn=0")?;
            let rows=stmt.query_map(params![self.account,author],|r|r.get::<_,Vec<u8>>(0))?;
            rows.map(|row|{let s=decode(&row?)?;Ok((s.post_id,s.revision,s.digest))}).collect()
        })
    }
}
