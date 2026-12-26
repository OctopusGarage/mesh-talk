use super::*;
use mesh_talk_protocol::forum::{IMAGE_CHUNK_BYTES, PAGE_SIZE, signed_image_manifest};

const TRIM: &str =
    "DELETE FROM nearby_forum_carry WHERE rowid IN (SELECT rowid FROM nearby_forum_carry
                 WHERE account=?1 AND device=?2 AND enabled=0 ORDER BY rowid DESC LIMIT -1 OFFSET
                 2048)";

type Offer = (ForumSummary, Vec<u8>);
fn permission(s: &ForumSummary) -> Vec<u8> {
    let mut bytes = b"mesh-talk/allow-redistribution/v1\0".to_vec();
    bytes.extend_from_slice(&s.signature);
    bytes
}

impl ForumStore {
    pub(super) fn carry_choice_on(
        &self,
        db: &Connection,
        s: &ForumSummary,
        raw: &[u8],
    ) -> Result<(Option<bool>, Option<String>)> {
        let author = s.certificate.account_ed25519_pub;
        let row: Option<(bool, bool, Option<String>)> = db
            .prepare_cached(
                "SELECT enabled,summary IS ?5,provider FROM nearby_forum_carry WHERE account=?1 AND device=?2
                 AND author=?3 AND id=?4",
            )?
            .query_row(
                params![self.account, self.device, author, s.post_id, raw],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        if author == self.account {
            return Ok((
                (s.certificate.device_ed25519_pub == self.device)
                    .then_some(row.is_some_and(|r| r.0)),
                None,
            ));
        }
        let Some((enabled, current, provider)) = row else {
            return Ok((None, None));
        };
        Ok((
            (enabled || current).then_some(enabled),
            if current {
                provider.filter(|id| !id.is_empty())
            } else {
                None
            },
        ))
    }
    pub(crate) fn disable_carry(&self, author: &[u8; 32], id: [u8; 16]) -> Result<()> {
        self.write(|db| {
            db.execute(
                "UPDATE nearby_forum_carry SET enabled=0
                WHERE account=?1 AND device=?2 AND author=?3 AND id=?4",
                params![self.account, self.device, author, id],
            )?;
            db.execute(TRIM, params![self.account, self.device])?;
            Ok(())
        })
    }

    pub(crate) fn saved_carry_enabled(&self, s: &ForumSummary) -> Result<bool> {
        self.read(|db| Ok(self.carry_choice_on(db, s, &encode(s)?)?.0 == Some(true)))
    }

    pub(crate) fn choose_carry(
        &self,
        device: &str,
        id: [u8; 16],
        revision: u64,
        enabled: bool,
    ) -> Result<()> {
        let entry = self
            .entry(device, id)?
            .ok_or_else(|| reject("Post unavailable"))?;
        let s = entry.summary;
        if s.revision != revision || s.withdrawn {
            return Err(reject("Post changed"));
        }
        let author = s.certificate.account_ed25519_pub;
        let raw = encode(&s)?;
        if !enabled {
            return self.disable_carry(&author, id);
        }
        const COUNT: &str =
            "SELECT count(*) FROM nearby_forum_carry WHERE account=?1 AND device=?2 AND enabled=1";
        const RECLAIM: &str =
            "DELETE FROM nearby_forum_carry WHERE rowid=( SELECT c.rowid FROM nearby_forum_carry
                 c LEFT JOIN nearby_forum_original o ON c.author=c.account AND o.account=c.account
                 AND o.device=c.device AND o.id=c.id LEFT JOIN nearby_forum_favorite f ON
                 f.account=c.account AND f.author=c.author AND f.id=c.id WHERE c.account=?1 AND
                 c.device=?2 AND c.enabled=1 AND ((o.id IS NOT NULL AND o.body IS NULL) OR
                 f.withdrawn=1) ORDER BY c.rowid LIMIT 1)";
        const PUBLISH: &str =
            "INSERT OR REPLACE INTO nearby_forum_carry(account,device,author,id,enabled) SELECT
                 account,device,account,id,1 FROM nearby_forum_original WHERE account=?1 AND
                 device=?2 AND id=?3 AND summary=?4 AND local_signer=1 AND body IS NOT NULL";
        const FORWARD: &str =
            "UPDATE nearby_forum_carry SET enabled=1 WHERE account=?1 AND device=?2 AND author=?3
                 AND id=?4 AND summary=?5 AND EXISTS (SELECT 1 FROM nearby_forum_favorite WHERE
                 account=?1 AND author=?3 AND id=?4 AND latest=?5 AND saved=?5 AND body IS NOT NULL
                 AND withdrawn=0)";
        self.write(|db| {
            let count: i64 =
                db.query_row(COUNT, params![self.account, self.device], |r| r.get(0))?;
            if count >= PAGE_SIZE as i64 {
                // Keep signed withdrawals available until a new selection needs a slot.
                let released = db.execute(RECLAIM, params![self.account, self.device])?;
                if released == 0 {
                    return Err(reject("Sharing limit reached"));
                }
            }
            let changed = if author == self.account {
                db.execute(PUBLISH, params![self.account, self.device, id, raw])?
            } else {
                db.execute(FORWARD, params![self.account, self.device, author, id, raw])?
            };
            if changed != 1 {
                return Err(reject("Save the complete authorized version first"));
            }
            Ok(())
        })
    }
    pub(crate) fn carry_offers(&self, identity: &DeviceIdentity) -> Result<Vec<Offer>> {
        self.read(|db| {
            let mut q = db.prepare_cached(
                "SELECT o.summary,NULL FROM nearby_forum_carry c JOIN nearby_forum_original o ON
                 o.account=c.account AND o.device=c.device AND o.id=c.id WHERE c.account=?1 AND
                 c.device=?2 AND c.author=c.account AND c.enabled=1 AND o.local_signer=1 UNION ALL
                 SELECT f.latest,c.proof FROM nearby_forum_carry c JOIN nearby_forum_favorite f ON
                 f.account=c.account AND f.author=c.author AND f.id=c.id WHERE c.account=?1 AND
                 c.device=?2 AND c.author<>c.account AND c.enabled=1 AND f.latest=c.summary AND
                 (f.withdrawn=1 OR (f.latest=f.saved AND f.body IS NOT NULL)) LIMIT ?3",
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
        signing::verify(s, &cert.device_ed25519_pub, &author, None)?;
        if !DeviceIdentity::verify(
            &cert.device_ed25519_pub,
            &permission(s),
            proof.try_into().map_err(|_| LogError::BadSignature)?,
        ) {
            return Err(LogError::BadSignature);
        }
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
                 SELECT ?1,?2,?3,?4,?5,?6,?7 WHERE EXISTS(SELECT 1 FROM nearby_forum_reader WHERE
                 account=?1 AND author_key=?3 AND id=?4 AND summary=?5) OR EXISTS(SELECT 1 FROM
                 nearby_forum_favorite WHERE account=?1 AND author=?3 AND id=?4 AND latest=?5) ON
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
        const FETCH: &str =
            "SELECT f.latest,f.body FROM nearby_forum_carry c JOIN nearby_forum_favorite f ON
                 f.account=c.account AND f.author=c.author AND f.id=c.id WHERE c.account=?1 AND
                 c.device=?2 AND c.author=?3 AND c.author<>c.account AND c.id=?4 AND c.enabled=1 AND
                 c.summary=f.latest AND f.latest=f.saved AND f.withdrawn=0 AND f.body IS NOT NULL";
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
