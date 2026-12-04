use super::*;

pub(super) const MAX_RECORDS: i64 = 8192;
const MAX_BYTES: i64 = 32 * 1024 * 1024;
const METADATA_CHARGE: usize = 192;

impl ForumStore {
    fn check_signer(&self, identity: &DeviceIdentity, cert: &DeviceCertificate) -> Result<()> {
        if identity.public().ed25519_pub != self.device
            || cert.account_ed25519_pub != self.account
            || !cert.verify_for_device(&self.device)
        {
            return Err(LogError::BadSignature);
        }
        Ok(())
    }
    fn original_on(
        &self,
        db: &Connection,
        id: [u8; 16],
    ) -> Result<Option<(ForumSummary, Option<String>)>> {
        let raw: Option<(Vec<u8>, Option<String>)> = db
            .query_row(
                "SELECT summary, body
                 FROM nearby_forum_original
                 WHERE account=?1
                 AND device=?2
                 AND id=?3",
                params![self.account, self.device, id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        raw.map(|(s, b)| Ok((decode(&s)?, b))).transpose()
    }

    fn save_original(
        &self,
        db: &Connection,
        summary: &ForumSummary,
        body: Option<&str>,
    ) -> Result<()> {
        let raw = encode(summary)?;
        let charge = raw.len() + body.map_or(0, str::len) + METADATA_CHARGE;
        let charge = charge as i64;
        let (count, bytes): (i64, i64) = db.query_row(
            "SELECT count(*), coalesce(sum(charge),0)
                 FROM nearby_forum_original
                 WHERE account=?1
                 AND device=?2
                 AND id != ?3",
            params![self.account, self.device, summary.post_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        if count >= MAX_RECORDS || bytes + charge > MAX_BYTES {
            return Err(reject(
                "Nearby author storage is full. Withdraw older posts to free text space; the permanent record limit is 8192.",
            ));
        }
        db.execute(
            "INSERT INTO nearby_forum_original(account,device,id,revision,summary,body,charge)
             VALUES(?1,?2,?3,?4,?5,?6,?7)
             ON CONFLICT(account,device,id) DO UPDATE SET
                 revision=excluded.revision, summary=excluded.summary,
                 body=excluded.body, charge=excluded.charge",
            params![
                self.account,
                self.device,
                summary.post_id,
                i64::try_from(summary.revision).map_err(|_| LogError::SequenceExhausted)?,
                raw,
                body,
                charge
            ],
        )?;
        Ok(())
    }
    pub(crate) fn publish(
        &self,
        identity: &DeviceIdentity,
        cert: &DeviceCertificate,
        body: &str,
    ) -> Result<ForumSummary> {
        self.publish_with_id(identity, cert, *uuid::Uuid::new_v4().as_bytes(), body)
    }

    pub(crate) fn publish_with_id(
        &self,
        identity: &DeviceIdentity,
        cert: &DeviceCertificate,
        id: [u8; 16],
        body: &str,
    ) -> Result<ForumSummary> {
        self.check_signer(identity, cert)?;
        let s = signing::sign(identity, cert, id, 1, now_ms(), Some(body))?;
        self.write(|db| {
            if let Some((original, text)) = self.original_on(db, id)? {
                if original.revision == 1 && !original.withdrawn && text.as_deref() == Some(body) {
                    return Ok(original);
                }
                return Err(reject(
                    "This post identifier already has a different or later revision.",
                ));
            }
            self.save_original(db, &s, Some(body))?;
            Ok(s)
        })
    }
    pub(crate) fn revise(
        &self,
        identity: &DeviceIdentity,
        cert: &DeviceCertificate,
        id: [u8; 16],
        expected: u64,
        body: Option<&str>,
    ) -> Result<ForumSummary> {
        self.check_signer(identity, cert)?;
        self.write(|db| {
            let (old, old_body) = self
                .original_on(db, id)?
                .ok_or_else(|| reject("Unknown nearby post"))?;
            if old.revision == expected.checked_add(1).ok_or(LogError::SequenceExhausted)?
                && old_body.as_deref() == body
            {
                return Ok(old);
            }
            if old.withdrawn || old.revision != expected {
                return Err(reject(
                    "Post was withdrawn or changed. Refresh before editing.",
                ));
            }
            let s = signing::sign(identity, cert, id, expected + 1, old.created_at_ms, body)?;
            self.save_original(db, &s, body)?;
            Ok(s)
        })
    }
    pub(crate) fn record(&self, id: [u8; 16]) -> Result<Option<(ForumSummary, Option<String>)>> {
        self.read(|db| self.original_on(db, id))
    }
    pub(crate) fn page(&self, before: Option<i64>) -> Result<Vec<(i64, ForumSummary)>> {
        self.read(|db| {
            let mut stmt = db.prepare_cached(
                "SELECT ordinal,summary FROM nearby_forum_original
                 WHERE account=?1 AND device=?2 AND body IS NOT NULL AND ordinal<?3
                 ORDER BY ordinal DESC LIMIT ?4",
            )?;
            let rows = stmt.query_map(
                params![
                    self.account,
                    self.device,
                    before.unwrap_or(i64::MAX),
                    mesh_talk_protocol::forum::PAGE_SIZE as i64
                ],
                |r| Ok((r.get(0)?, r.get::<_, Vec<u8>>(1)?)),
            )?;
            rows.map(|row| {
                let (ordinal, raw) = row?;
                Ok((ordinal, decode(&raw)?))
            })
            .collect()
        })
    }

    pub(crate) fn changed(&self, known: &[([u8; 16], u64)]) -> Result<Vec<ForumSummary>> {
        if known.len() > mesh_talk_protocol::forum::PAGE_SIZE {
            return Err(LogError::InvalidPageBudget);
        }
        self.read(|db| {
            let mut stmt = db.prepare_cached(
                "SELECT summary FROM nearby_forum_original
                 WHERE account=?1 AND device=?2 AND id=?3 AND revision>?4",
            )?;
            let mut changes = Vec::new();
            for (id, revision) in known {
                if *revision > i64::MAX as u64 {
                    continue;
                }
                let raw: Option<Vec<u8>> = stmt
                    .query_row(
                        params![self.account, self.device, id, *revision as i64],
                        |r| r.get(0),
                    )
                    .optional()?;
                if let Some(bytes) = raw {
                    changes.push(decode(&bytes)?);
                }
            }
            Ok(changes)
        })
    }
}
