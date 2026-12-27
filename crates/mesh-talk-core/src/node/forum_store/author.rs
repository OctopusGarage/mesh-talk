use super::*;

pub(super) const MAX_RECORDS: i64 = 8192;
const MAX_BYTES: i64 = 32 * 1024 * 1024;
const METADATA_CHARGE: usize = 192;

pub(super) fn body_charge(summary: &ForumSummary, body: Option<&str>) -> usize {
    body.map_or(0, |body| {
        if mesh_talk_protocol::forum::is_signed_markdown(summary, body) {
            media::body_charge(body)
        } else {
            body.len()
        }
    })
}

impl ForumStore {
    pub(super) fn check_signer(
        &self,
        identity: &DeviceIdentity,
        cert: &DeviceCertificate,
    ) -> Result<()> {
        if identity.public().ed25519_pub != self.device
            || cert.account_ed25519_pub != self.account
            || !cert.verify_for_device(&self.device)
        {
            return Err(LogError::BadSignature);
        }
        Ok(())
    }
    pub(super) fn original_on(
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

    pub(super) fn save_original(
        &self,
        db: &Connection,
        summary: &ForumSummary,
        body: Option<&str>,
    ) -> Result<()> {
        let markdown =
            body.is_some_and(|text| mesh_talk_protocol::forum::is_signed_markdown(summary, text));
        let raw = encode(summary)?;
        let charge = raw.len() + body_charge(summary, body) + METADATA_CHARGE;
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
            "INSERT INTO nearby_forum_original(account,device,id,revision,summary,body,charge,markdown,forum_updated,publisher,indexed_revision,local_signer)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?4,?11)
             ON CONFLICT(account,device,id) DO UPDATE SET
                 revision=excluded.revision, summary=excluded.summary,
                 body=excluded.body, charge=excluded.charge, markdown=excluded.markdown,forum_updated=excluded.forum_updated,publisher=excluded.publisher,indexed_revision=excluded.revision,local_signer=excluded.local_signer",
            params![
                self.account,
                self.device,
                summary.post_id,
                i64::try_from(summary.revision).map_err(|_| LogError::SequenceExhausted)?,
                raw,
                body,
                charge,
                markdown, i64::try_from(summary.updated_at_ms).unwrap_or(i64::MAX), summary.certificate.account_id(),summary.certificate.device_ed25519_pub==self.device
            ],
        )?;
        self.observe_saved(db, summary, body)?;
        Ok(())
    }
    #[cfg(test)]
    pub(crate) fn publish(
        &self,
        identity: &DeviceIdentity,
        cert: &DeviceCertificate,
        body: &str,
    ) -> Result<ForumSummary> {
        self.publish_with_id(identity, cert, *uuid::Uuid::new_v4().as_bytes(), body)
    }

    #[cfg(test)]
    pub(crate) fn publish_with_id(
        &self,
        identity: &DeviceIdentity,
        cert: &DeviceCertificate,
        id: [u8; 16],
        body: &str,
    ) -> Result<ForumSummary> {
        self.publish_with_images(identity, cert, id, body, &[])
    }
    #[cfg(test)]
    pub(crate) fn publish_with_images(
        &self,
        identity: &DeviceIdentity,
        cert: &DeviceCertificate,
        id: [u8; 16],
        body: &str,
        images: &[Vec<u8>],
    ) -> Result<ForumSummary> {
        self.publish_content(
            identity,
            cert,
            id,
            body,
            images,
            body.starts_with(mesh_talk_protocol::forum::MARKDOWN_PREFIX),
        )
    }
    pub(crate) fn publish_content(
        &self,
        identity: &DeviceIdentity,
        cert: &DeviceCertificate,
        id: [u8; 16],
        body: &str,
        images: &[Vec<u8>],
        markdown: bool,
    ) -> Result<ForumSummary> {
        self.publish_with_policy(identity, cert, id, body, images, (markdown, None, || true))
    }

    pub(in crate::node) fn publish_with_policy(
        &self,
        identity: &DeviceIdentity,
        cert: &DeviceCertificate,
        id: [u8; 16],
        body: &str,
        images: &[Vec<u8>],
        (markdown, policy, allowed): (
            bool,
            Option<mesh_talk_protocol::forum::discussion::Policy>,
            impl Fn() -> bool,
        ),
    ) -> Result<ForumSummary> {
        self.publish_with_grant(
            identity,
            cert,
            id,
            body,
            images,
            (
                markdown,
                policy.map(discussion::Publication::Legacy),
                allowed,
            ),
        )
    }

    pub(in crate::node) fn publish_with_grant(
        &self,
        identity: &DeviceIdentity,
        cert: &DeviceCertificate,
        id: [u8; 16],
        body: &str,
        images: &[Vec<u8>],
        (markdown, policy, allowed): (bool, Option<discussion::Publication>, impl Fn() -> bool),
    ) -> Result<ForumSummary> {
        self.check_signer(identity, cert)?;
        let s = signing::sign_content(identity, cert, id, 1, now_ms(), Some(body), markdown)?;
        self.write(|db| {
            if let Some((original, text)) = self.original_on(db, id)? {
                if original.revision == 1
                    && !original.withdrawn
                    && text.as_deref() == Some(body)
                    && original.digest == s.digest
                {
                    self.check_publish_policy(db, &original, policy)?;
                    if !allowed() {
                        return Err(reject("Discussion session retired"));
                    }
                    return Ok(original);
                }
                return Err(reject(
                    "This post identifier already has a different or later revision.",
                ));
            }
            if self.post_key_reserved(db, id)? {
                return Err(reject("Post identifier already reserved by a discussion"));
            }
            if markdown {
                self.install_replica_images_on(db, body, images)?;
            } else if !images.is_empty() {
                return Err(LogError::CorruptId);
            }
            self.append_local(db, identity, &s, Some(body), Vec::new())?;
            if let Some(policy) = policy {
                self.issue_publication(db, identity, &s, policy)?;
                if !allowed() {
                    return Err(reject("Discussion session retired"));
                }
            }
            Ok(s)
        })
    }
    #[cfg(test)]
    pub(crate) fn revise(
        &self,
        identity: &DeviceIdentity,
        cert: &DeviceCertificate,
        id: [u8; 16],
        expected: u64,
        body: Option<&str>,
    ) -> Result<ForumSummary> {
        self.revise_with_images(identity, cert, id, expected, body, &[])
    }
    #[cfg(test)]
    pub(crate) fn revise_with_images(
        &self,
        identity: &DeviceIdentity,
        cert: &DeviceCertificate,
        id: [u8; 16],
        expected: u64,
        body: Option<&str>,
        images: &[Vec<u8>],
    ) -> Result<ForumSummary> {
        self.revise_content(
            identity,
            cert,
            (id, expected),
            body,
            images,
            body.is_some_and(|body| body.starts_with(mesh_talk_protocol::forum::MARKDOWN_PREFIX)),
        )
    }
    pub(crate) fn revise_content(
        &self,
        identity: &DeviceIdentity,
        cert: &DeviceCertificate,
        version: ([u8; 16], u64),
        body: Option<&str>,
        images: &[Vec<u8>],
        markdown: bool,
    ) -> Result<ForumSummary> {
        let (id, expected) = version;
        self.check_signer(identity, cert)?;
        if body.is_none() && (!images.is_empty() || markdown) {
            return Err(LogError::CorruptId);
        }
        self.write(|db| {
            let (old, old_body) = self
                .original_on(db, id)?
                .ok_or_else(|| reject("Unknown nearby post"))?;
            self.ensure_legacy_on(db, identity, &old, old_body.as_deref())?;
            let heads = self.heads_on(db, id)?;
            if heads.len() > 1 && body.is_some() {
                return Err(reject("Resolve concurrent nearby edits before editing."));
            }
            if old.revision == expected.checked_add(1).ok_or(LogError::SequenceExhausted)?
                && old_body.as_deref() == body
                && body.is_none_or(|text| {
                    mesh_talk_protocol::forum::is_signed_markdown(&old, text) == markdown
                })
            {
                return Ok(old);
            }
            if old.withdrawn || old.revision != expected {
                return Err(reject(
                    "Post was withdrawn or changed. Refresh before editing.",
                ));
            }
            let s = signing::sign_content(
                identity,
                cert,
                id,
                expected + 1,
                old.created_at_ms,
                body,
                markdown,
            )?;
            if let Some(body) = body {
                if markdown {
                    self.install_replica_images_on(db, body, images)?;
                } else if !images.is_empty() {
                    return Err(LogError::CorruptId);
                }
            }
            self.append_local(db, identity, &s, body, heads)?;
            Ok(s)
        })
    }
    pub(crate) fn record(&self, id: [u8; 16]) -> Result<Option<(ForumSummary, Option<String>)>> {
        self.read(|db| self.original_on(db, id))
    }
    #[cfg(test)]
    pub(crate) fn page(&self, before: Option<i64>) -> Result<Vec<(i64, ForumSummary)>> {
        self.page_for_reader(before, true)
    }
    pub(crate) fn page_for_reader(
        &self,
        before: Option<i64>,
        rich_content: bool,
    ) -> Result<Vec<(i64, ForumSummary)>> {
        self.read(|db| {
            let mut stmt = db.prepare_cached(
                "SELECT ordinal,summary FROM nearby_forum_original
                 WHERE account=?1 AND device=?2 AND body IS NOT NULL AND ordinal<?3 AND (?5 OR markdown=0) AND (?6 OR local_signer=1)
                 ORDER BY ordinal DESC LIMIT ?4",
            )?;
            let rows = stmt.query_map(
                params![
                    self.account,
                    self.device,
                    before.unwrap_or(i64::MAX),
                    mesh_talk_protocol::forum::PAGE_SIZE as i64, rich_content,self.hosting_on(db)?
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

    pub(crate) fn changed_with_digest(
        &self,
        known: &[mesh_talk_protocol::forum::KnownRevision],
    ) -> Result<Vec<ForumSummary>> {
        if known.len() > mesh_talk_protocol::forum::PAGE_SIZE {
            return Err(LogError::InvalidPageBudget);
        }
        self.read(|db| {
            let mut stmt = db.prepare_cached(
                "SELECT summary FROM nearby_forum_original
                WHERE account=?1 AND device=?2 AND id=?3",
            )?;
            let mut changes = Vec::new();
            for (id, revision, digest) in known {
                let raw: Option<Vec<u8>> = stmt
                    .query_row(params![self.account, self.device, id], |r| r.get(0))
                    .optional()?;
                if let Some(raw) = raw {
                    let summary = decode(&raw)?;
                    if summary.withdrawn
                        || summary.revision > *revision
                        || (summary.revision == *revision && summary.digest > *digest)
                    {
                        changes.push(summary);
                    }
                }
            }
            Ok(changes)
        })
    }
    pub(crate) fn changed(&self, known: &[([u8; 16], u64)]) -> Result<Vec<ForumSummary>> {
        if known.len() > mesh_talk_protocol::forum::PAGE_SIZE {
            return Err(LogError::InvalidPageBudget);
        }
        self.read(|db| {
            let mut stmt = db.prepare_cached(
                "SELECT summary FROM nearby_forum_original
                 WHERE account=?1 AND device=?2 AND id=?3 AND revision>?4 AND markdown=0",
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
