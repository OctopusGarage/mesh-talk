use super::*;
use mesh_talk_protocol::forum::{IMAGE_CHUNK_BYTES, PAGE_SIZE, signed_image_manifest};

pub(super) const TRIM: &str =
    "DELETE FROM nearby_forum_carry WHERE rowid IN (SELECT rowid FROM nearby_forum_carry
                 WHERE account=?1 AND device=?2 AND enabled=0 AND NOT EXISTS (
                 SELECT 1 FROM nearby_forum_relay r WHERE r.account=?1 AND r.device=?2
                 AND r.author=nearby_forum_carry.author AND r.id=nearby_forum_carry.id
                 AND r.selected IS NOT NULL) ORDER BY rowid DESC LIMIT -1 OFFSET
                 2048)";

#[derive(Default)]
pub(super) struct CarryChoice {
    pub enabled: Option<bool>,
    pub provider: Option<String>,
    pub ticket: Option<[u8; 16]>,
}

type Offer = (ForumSummary, Vec<u8>);
pub(super) fn permission(s: &ForumSummary) -> Vec<u8> {
    let mut bytes = b"mesh-talk/allow-redistribution/v1\0".to_vec();
    bytes.extend_from_slice(&s.signature);
    bytes
}

fn verify_permission(s: &ForumSummary, proof: &[u8], body: Option<&str>) -> Result<()> {
    let cert = &s.certificate;
    signing::verify(s, &cert.device_ed25519_pub, &cert.account_ed25519_pub, body)?;
    if !DeviceIdentity::verify(
        &cert.device_ed25519_pub,
        &permission(s),
        proof.try_into().map_err(|_| LogError::BadSignature)?,
    ) {
        return Err(LogError::BadSignature);
    }
    Ok(())
}

impl ForumStore {
    // A profile writer invalidates prepared responses before releasing the DB.
    // The final lock covers synchronous Noise admission only. Its holder must
    // never call the database, take a policy lock, or wait for the socket.
    pub(crate) fn relay_epoch(&self) -> u64 {
        *self.relay_epoch.lock().expect("forum relay epoch")
    }

    pub(super) fn invalidate_relay(&self) {
        let mut epoch = self.relay_epoch.lock().expect("forum relay epoch");
        *epoch = epoch.wrapping_add(1);
    }

    pub(crate) fn admit_relay<T>(&self, expected: u64, commit: impl FnOnce() -> T) -> Option<T> {
        let epoch = self.relay_epoch.lock().expect("forum relay epoch");
        (*epoch == expected).then(commit)
    }

    pub(super) fn carry_choice_on(
        &self,
        db: &Connection,
        s: &ForumSummary,
        raw: &[u8],
    ) -> Result<CarryChoice> {
        let author = s.certificate.account_ed25519_pub;
        if author == self.account {
            let local = s.certificate.device_ed25519_pub == self.device;
            let enabled = local
                && db.query_row(
                    "SELECT EXISTS(SELECT 1 FROM nearby_forum_carry
                WHERE account=?1 AND device=?2 AND author=account AND id=?3 AND enabled=1)",
                    params![self.account, self.device, s.post_id],
                    |r| r.get(0),
                )?;
            return Ok(CarryChoice {
                enabled: local.then_some(enabled),
                ..Default::default()
            });
        }
        Ok(db
            .prepare_cached(
                "SELECT c.provider,r.ticket,EXISTS(SELECT 1 FROM nearby_forum_selected a
              WHERE a.account=?1 AND a.device=?2 AND a.author=?3 AND a.id=?4 AND a.summary=?5)
             FROM nearby_forum_carry c JOIN nearby_forum_relay r USING(account,device,author,id)
             WHERE c.account=?1 AND c.device=?2 AND c.author=?3 AND c.id=?4
             AND c.summary=?5 AND c.proof IS NOT NULL",
            )?
            .query_row(
                params![self.account, self.device, author, s.post_id, raw],
                |r| {
                    Ok(CarryChoice {
                        provider: r.get::<_, Option<String>>(0)?.filter(|id| !id.is_empty()),
                        ticket: Some(r.get(1)?),
                        enabled: Some(r.get(2)?),
                    })
                },
            )
            .optional()?
            .unwrap_or_default())
    }

    pub(crate) fn disable_carry(&self, author: &[u8; 32], id: [u8; 16]) -> Result<()> {
        self.write(|db| {
            db.execute(
                "UPDATE nearby_forum_carry SET enabled=0
                WHERE account=?1 AND device=?2 AND author=?3 AND id=?4 AND enabled=1",
                params![self.account, self.device, author, id],
            )?;
            db.execute(
                "UPDATE nearby_forum_relay SET selected=NULL,ticket=randomblob(16),consumed=NULL
                 WHERE account=?1 AND device=?2 AND author=?3 AND id=?4",
                params![self.account, self.device, author, id],
            )?;
            self.invalidate_relay();
            db.execute(TRIM, params![self.account, self.device])?;
            Ok(())
        })
    }

    pub(crate) fn saved_carry_enabled(&self, s: &ForumSummary) -> Result<bool> {
        self.read(|db| Ok(self.carry_choice_on(db, s, &encode(s)?)?.enabled == Some(true)))
    }

    fn reserve_carry_slot(&self, db: &Connection) -> Result<()> {
        let args = params![self.account, self.device];
        let count: i64 = db.query_row(
            "SELECT (SELECT count(*) FROM nearby_forum_carry WHERE account=?1 AND device=?2
             AND author=account AND enabled=1) + (SELECT count(*) FROM nearby_forum_relay
             WHERE account=?1 AND device=?2 AND selected IS NOT NULL)",
            args,
            |r| r.get(0),
        )?;
        if count < PAGE_SIZE as i64 {
            return Ok(());
        }
        // Only terminal offers may yield their slot to a new selection.
        let released = db.execute(
            "DELETE FROM nearby_forum_carry WHERE rowid=(
            SELECT c.rowid FROM nearby_forum_carry c JOIN nearby_forum_original o
            USING(account,device,id) WHERE c.account=?1 AND c.device=?2
            AND c.author=c.account AND c.enabled=1 AND o.body IS NULL LIMIT 1)",
            args,
        )?;
        if released == 0
            && db.execute(
                "DELETE FROM nearby_forum_carry WHERE account=?1 AND device=?2
            AND (author,id)=(SELECT r.author,r.id FROM nearby_forum_relay r
            JOIN nearby_forum_favorite f USING(account,author,id) WHERE r.account=?1
            AND r.device=?2 AND r.selected IS NOT NULL AND f.withdrawn=1 LIMIT 1)",
                args,
            )? == 0
        {
            return Err(reject("Sharing limit reached"));
        }
        Ok(())
    }

    pub(crate) fn choose_carry(
        &self,
        device: &str,
        id: [u8; 16],
        revision: u64,
        enabled: bool,
        ticket: Option<[u8; 16]>,
        allowed: impl Fn(&ForumEntry) -> bool,
    ) -> Result<()> {
        let entry = self
            .entry(device, id)?
            .ok_or_else(|| reject("Post unavailable"))?;
        let s = &entry.summary;
        if s.revision != revision || s.withdrawn || !allowed(&entry) {
            return Err(reject("Post changed"));
        }
        self.write(|db| self.choose_carry_on(db, device, &entry, enabled, ticket, allowed))
    }

    // A combined relay uses the same slot limit, ticket and verified favorite
    // inside the transaction that pins the comment.
    pub(super) fn choose_carry_on(
        &self,
        db: &Connection,
        device: &str,
        entry: &ForumEntry,
        enabled: bool,
        ticket: Option<[u8; 16]>,
        allowed: impl Fn(&ForumEntry) -> bool,
    ) -> Result<()> {
        let s = &entry.summary;
        let id = s.post_id;
        let author = s.certificate.account_ed25519_pub;
        let raw = encode(s)?;
        let current = self.carry_choice_on(db, s, &raw)?;
        if current.enabled.is_none() || entry.owned != (author == self.account) {
            return Err(reject("Redistribution unavailable"));
        }
        if entry.owned {
            if ticket.is_some() {
                return Err(reject("Post changed"));
            }
            if current.enabled == Some(enabled) {
                return Ok(());
            }
            if enabled {
                self.reserve_carry_slot(db)?;
            }
            let changed = db.execute(
                    "INSERT OR REPLACE INTO nearby_forum_carry(account,device,author,id,enabled)
                     SELECT account,device,account,id,?5 FROM nearby_forum_original WHERE account=?1
                     AND device=?2 AND id=?3 AND summary=?4 AND local_signer=1 AND body IS NOT NULL",
                    params![self.account, self.device, id, raw, enabled],
                )?;
            if changed != 1 {
                return Err(reject("Post changed"));
            }
        } else {
            let ticket = ticket.ok_or_else(|| reject("Review this revision first"))?;
            if current.ticket != Some(ticket) {
                // Retry of the last committed choice after losing its IPC reply.
                let retry: bool = db.query_row(
                    "SELECT EXISTS(SELECT 1 FROM nearby_forum_relay
                         WHERE account=?1 AND device=?2 AND author=?3 AND id=?4 AND consumed=?5
                         AND (selected IS NOT NULL)=?6)",
                    params![self.account, self.device, author, id, ticket, enabled],
                    |r| r.get(0),
                )?;
                if retry && current.enabled == Some(enabled) {
                    return Ok(());
                }
                return Err(reject("Relay choice changed"));
            }
            let images = if enabled {
                if current.enabled != Some(true) {
                    self.reserve_carry_slot(db)?;
                }
                self.bookmark_on(db, device, entry)?;
                self.verify_relay_copy(db, s, &raw)?
            } else {
                0
            };
            let changed = db.execute(
                    "UPDATE nearby_forum_relay SET consumed=ticket,ticket=randomblob(16),
                     selected=?6, images=?7 WHERE account=?1 AND device=?2 AND author=?3 AND id=?4 AND ticket=?5",
                    params![self.account, self.device, author, id, ticket, enabled.then_some(&raw), images as i64],
                )?;
            if changed != 1 {
                return Err(reject("Relay choice changed"));
            }
        }
        if !enabled {
            db.execute(TRIM, params![self.account, self.device])?;
        }
        if !allowed(entry) {
            return Err(reject("Relay permission changed"));
        }
        self.invalidate_relay();
        Ok(())
    }

    fn verify_relay_copy(&self, db: &Connection, s: &ForumSummary, raw: &[u8]) -> Result<usize> {
        let author = s.certificate.account_ed25519_pub;
        let (body, proof): (String, Vec<u8>) = db
            .query_row(
                "SELECT f.body,c.proof FROM nearby_forum_favorite f JOIN nearby_forum_carry c
                 USING(account,author,id) WHERE f.account=?1 AND f.author=?2 AND f.id=?3
                 AND f.latest=?4 AND f.saved=?4 AND f.withdrawn=0 AND f.body IS NOT NULL
                 AND c.device=?5 AND c.summary=?4",
                params![self.account, author, s.post_id, raw, self.device],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?
            .ok_or_else(|| reject("Save the complete authorized version first"))?;
        verify_permission(s, &proof, Some(&body))?;
        // The media owner decoded these JPEGs on admission. Check the exact
        // bytes again here without decoding pixels under the profile lock.
        let manifest = signed_image_manifest(s, &body).ok_or(LogError::CorruptId)?;
        for image in &manifest {
            use sha2::{Digest, Sha256};
            let data: Vec<u8> = db
                .query_row(
                    "SELECT i.data FROM nearby_forum_image i
                     JOIN nearby_forum_image_use u USING(digest)
                     WHERE u.body=?1 AND i.digest=?2 AND i.size=?3 AND length(i.data)=?3",
                    params![body, image.digest, image.bytes],
                    |r| r.get(0),
                )
                .optional()?
                .ok_or(LogError::CorruptId)?;
            if <[u8; 32]>::from(Sha256::digest(data)) != image.digest {
                return Err(LogError::CorruptId);
            }
        }
        Ok(manifest.len())
    }

    pub(crate) fn carry_offers(&self, identity: &DeviceIdentity) -> Result<Vec<Offer>> {
        self.read(|db| {
            let mut q = db.prepare_cached(
                "SELECT o.summary,NULL FROM nearby_forum_carry c JOIN nearby_forum_original o ON
                 o.account=c.account AND o.device=c.device AND o.id=c.id WHERE c.account=?1 AND
                 c.device=?2 AND c.author=c.account AND c.enabled=1 AND o.local_signer=1 UNION ALL
                 SELECT summary,proof FROM nearby_forum_selected WHERE account=?1 AND device=?2 LIMIT ?3",
            )?;
            let mut rows = q.query(params![self.account, self.device, PAGE_SIZE as i64])?;
            let mut offers = vec![];
            while let Some(r) = rows.next()? {
                let s = decode(&r.get::<_, Vec<u8>>(0)?)?;
                let sig = r
                    .get::<_, Option<Vec<u8>>>(1)?
                    .unwrap_or_else(|| identity.sign(&permission(&s)).to_vec());
                offers.push((s, sig));
            }
            Ok(offers)
        })
    }
    pub(crate) fn accept_carry(
        &self,
        s: &ForumSummary,
        proof: &[u8],
        provider: &str,
    ) -> Result<()> {
        let cert = &s.certificate;
        let author = cert.account_ed25519_pub;
        if author == self.account {
            return Ok(());
        }
        let raw = encode(s)?;
        // An exact match to a previously verified grant is safe to reuse. Still let
        // the ordinary reader cache restore an expired or evicted summary.
        let unchanged = self.read(|db| {
            Ok(db.query_row(
                "SELECT EXISTS(SELECT 1 FROM nearby_forum_carry WHERE account=?1 AND device=?2
                 AND author=?3 AND id=?4 AND summary=?5 AND proof=?6 AND provider=?7)",
                params![
                    self.account,
                    self.device,
                    author,
                    s.post_id,
                    raw,
                    proof,
                    provider
                ],
                |row| row.get::<_, bool>(0),
            )?)
        })?;
        if unchanged {
            return self.cache_summaries(
                &cert.device_ed25519_pub,
                &author,
                std::slice::from_ref(s),
            );
        }
        verify_permission(s, proof, None)?;
        if let Some(old) = self.known_account_summary(&author, s.post_id)? {
            if old.withdrawn && !s.withdrawn
                || (!s.withdrawn
                    && (old.revision > s.revision
                        || old.revision == s.revision && old.digest != s.digest))
            {
                return Ok(());
            }
        } else if s.withdrawn {
            // A joined discussion can outlive both the reading cache and the
            // saved copy. Remember the verified closing proof for that key.
            return self.write(|db| self.close_discussion(db, s));
        }
        self.cache_summaries(&cert.device_ed25519_pub, &author, std::slice::from_ref(s))?;
        const REMEMBER: &str =
            "INSERT INTO nearby_forum_carry(account,device,author,id,summary,proof,provider)
                 SELECT ?1,?2,?3,?4,?5,?6,?7 WHERE coalesce(
                     (SELECT latest FROM nearby_forum_favorite WHERE account=?1 AND author=?3 AND id=?4),
                     (SELECT summary FROM nearby_forum_reader WHERE account=?1 AND author_key=?3 AND id=?4)
                 )=?5 ON
                 CONFLICT(account,device,author,id) DO UPDATE SET
                 summary=excluded.summary,proof=excluded.proof,provider=excluded.provider WHERE
                 summary IS NOT excluded.summary OR provider IS NOT excluded.provider";
        self.write(|db| {
            db.execute(
                REMEMBER,
                params![
                    self.account,
                    self.device,
                    author,
                    s.post_id,
                    raw,
                    proof,
                    provider
                ],
            )?;
            db.execute(TRIM, params![self.account, self.device])?;
            Ok(())
        })
    }
    pub(crate) fn carry_source(
        &self,
        author: &str,
        id: [u8; 16],
    ) -> Result<Option<(ForumSummary, String)>> {
        self.read(|db| {
            let mut q = db.prepare_cached(
                "SELECT summary,provider FROM nearby_forum_carry WHERE account=?1 AND device=?2 AND
                 id=?3 AND summary IS NOT NULL",
            )?;
            let mut rows = q.query(params![self.account, self.device, id])?;
            while let Some(row) = rows.next()? {
                let s = decode(&row.get::<_, Vec<u8>>(0)?)?;
                if !s.withdrawn && s.certificate.account_id() == author {
                    return Ok(Some((s, row.get(1)?)));
                }
            }
            Ok(None)
        })
    }
    pub(crate) fn carried_body(
        &self,
        author: &[u8; 32],
        id: [u8; 16],
        digest: &[u8; 32],
    ) -> Result<Option<(ForumSummary, String)>> {
        const FETCH: &str = "SELECT summary,body FROM nearby_forum_selected
             WHERE account=?1 AND device=?2 AND author=?3 AND id=?4 AND withdrawn=0";
        self.read(|db| {
            let row: Option<(Vec<u8>, String)> = db
                .query_row(FETCH, params![self.account, self.device, author, id], |r| {
                    Ok((r.get(0)?, r.get(1)?))
                })
                .optional()?;
            let Some((raw, body)) = row else {
                return Ok(None);
            };
            let s = decode(&raw)?;
            Ok((s.digest == *digest).then_some((s, body)))
        })
    }
    pub(crate) fn carried_image(
        &self,
        author: &[u8; 32],
        id: [u8; 16],
        post: &[u8; 32],
        digest: &[u8; 32],
        offset: u32,
    ) -> Result<Option<Vec<u8>>> {
        let Some((s, body)) = self.carried_body(author, id, post)? else {
            return Ok(None);
        };
        let Some(image) = signed_image_manifest(&s, &body)
            .and_then(|images| images.into_iter().find(|i| i.digest == *digest))
        else {
            return Ok(None);
        };
        if offset >= image.bytes {
            return Ok(None);
        }
        self.read(|db| {
            Ok(db
                .query_row(
                    "SELECT substr(data,?1,?2) FROM nearby_forum_image WHERE digest=?3 AND size=?4",
                    params![offset + 1, IMAGE_CHUNK_BYTES as i64, digest, image.bytes],
                    |r| r.get(0),
                )
                .optional()?)
        })
    }
}
