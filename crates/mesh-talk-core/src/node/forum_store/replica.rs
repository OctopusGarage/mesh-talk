//! Signed parent links preserve concurrent edits. A withdrawal dominates every branch.
use super::*;
pub(in crate::node) use mesh_talk_protocol::forum::replica::ForumOperation;
use mesh_talk_protocol::forum::replica::MAX_HEADS;
use serde::Serialize;
use sha2::{Digest, Sha256};

type Hash = [u8; 32];
const MAX_OPERATIONS: i64 = 65_536;
const MAX_METADATA: i64 = 64 * 1024 * 1024;
const MAX_HEAD_BYTES: i64 = 32 * 1024 * 1024;

#[derive(Serialize)]
pub struct NearbyConflict {
    pub head: String,
    pub body: String,
    pub markdown: bool,
}

fn prefix_hash(previous: Hash, op: &ForumOperation) -> Hash {
    Sha256::new()
        .chain_update(b"mesh-talk-forum-journal-v2")
        .chain_update(previous)
        .chain_update(op.signing_bytes())
        .finalize()
        .into()
}

fn verify_operation(op: &ForumOperation, account: &Hash, body: Option<&str>) -> Result<()> {
    let signer = op.summary.certificate.device_ed25519_pub;
    signing::verify(&op.summary, &signer, account, body)?;
    let signature = op
        .signature
        .as_slice()
        .try_into()
        .map_err(|_| LogError::BadSignature)?;
    if !op.valid_parents() || !DeviceIdentity::verify(&signer, &op.signing_bytes(), signature) {
        return Err(LogError::BadSignature);
    }
    Ok(())
}

impl ForumStore {
    pub(super) fn heads_on(&self, db: &Connection, id: [u8; 16]) -> Result<Vec<Hash>> {
        let mut stmt=db.prepare_cached("SELECT hash FROM nearby_forum_op WHERE account=?1 AND device=?2 AND id=?3 AND head=1 ORDER BY hash")?;
        Ok(stmt
            .query_map(params![self.account, self.device, id], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub(super) fn append_local(
        &self,
        db: &Connection,
        identity: &DeviceIdentity,
        s: &ForumSummary,
        body: Option<&str>,
        parents: Vec<Hash>,
    ) -> Result<()> {
        let mut op = ForumOperation {
            summary: s.clone(),
            parents,
            signature: Vec::new(),
        };
        op.signature = identity.sign(&op.signing_bytes()).to_vec();
        self.insert_operation(db, &op, body, None)?;
        Ok(())
    }

    pub(super) fn ensure_legacy_on(
        &self,
        db: &Connection,
        identity: &DeviceIdentity,
        s: &ForumSummary,
        body: Option<&str>,
    ) -> Result<()> {
        if self.heads_on(db, s.post_id)?.is_empty() {
            if s.certificate.device_ed25519_pub != identity.public().ed25519_pub {
                return Err(LogError::BadSignature);
            }
            signing::verify(s, &self.device, &self.account, body)?;
            self.append_local(db, identity, s, body, Vec::new())?;
            db.execute(
                "DELETE FROM nearby_forum_legacy WHERE account=?1 AND device=?2 AND id=?3",
                params![self.account, self.device, s.post_id],
            )?;
        }
        Ok(())
    }

    fn insert_operation(
        &self,
        db: &Connection,
        op: &ForumOperation,
        body: Option<&str>,
        images: Option<&[Vec<u8>]>,
    ) -> Result<bool> {
        let hash: Hash = Sha256::digest(op.signing_bytes()).into();
        let s = &op.summary;
        let existing: Option<(bool,bool)> = db.query_row(
            "SELECT head,body IS NULL FROM nearby_forum_op WHERE account=?1 AND device=?2 AND hash=?3",
            params![self.account,self.device,hash], |row| Ok((row.get(0)?,row.get(1)?)),
        ).optional()?;
        if existing.is_some()
            && (existing != Some((true, true))
                || body.is_none()
                || self
                    .original_on(db, s.post_id)?
                    .is_some_and(|(s, _)| s.withdrawn))
        {
            return Ok(false);
        }
        let markdown =
            body.is_some_and(|text| mesh_talk_protocol::forum::is_signed_markdown(s, text));
        if let (Some(body), Some(images)) = (body, images) {
            if markdown {
                self.install_replica_images_on(db, body, images)?;
            } else if !images.is_empty() {
                return Err(LogError::CorruptId);
            }
        }
        let charge = author::body_charge(s, body) as i64;
        if existing.is_some() {
            // Another source still has the exact live head's full body.
            db.execute(
                "UPDATE nearby_forum_op SET body=?4,body_charge=?5,markdown=?6
                WHERE account=?1 AND device=?2 AND hash=?3",
                params![self.account, self.device, hash, body, charge, markdown],
            )?;
            self.export_and_project(db, op, hash)?;
            return Ok(true);
        }
        let mut parent_revision = 0;
        for parent in &op.parents {
            let row: Option<(i64, bool)> = db
                .query_row(
                    "SELECT revision,withdrawn FROM nearby_forum_op
                 WHERE account=?1 AND device=?2 AND id=?3 AND hash=?4",
                    params![self.account, self.device, s.post_id, parent],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            let (revision, false) =
                row.ok_or_else(|| reject("Missing nearby revision predecessor"))?
            else {
                return Err(reject("Cannot edit a withdrawn nearby post"));
            };
            parent_revision = parent_revision.max(revision as u64);
        }
        if !op.parents.is_empty() && s.revision != parent_revision + 1 {
            return Err(reject("Invalid nearby revision"));
        }
        let proof = bincode::serialize(op).map_err(|e| LogError::Serialization(e.to_string()))?;
        db.execute(
            "INSERT INTO nearby_forum_op(account,device,id,hash,proof,body,head,withdrawn,revision,digest,body_charge,markdown)
             VALUES(?1,?2,?3,?4,?5,?6,1,?7,?8,?9,?10,?11)",
            params![self.account,self.device,s.post_id,hash,proof,body,s.withdrawn,s.revision as i64,s.digest,charge,markdown]
        )?;
        for parent in &op.parents {
            db.execute(
                "UPDATE nearby_forum_op SET head=0,body=NULL,body_charge=0
                 WHERE account=?1 AND device=?2 AND hash=?3",
                params![self.account, self.device, parent],
            )?;
        }
        if self.heads_on(db, s.post_id)?.len() > MAX_HEADS {
            return Err(reject("Too many concurrent nearby edits"));
        }
        self.export_and_project(db, op, hash)?;
        Ok(true)
    }

    fn export_and_project(&self, db: &Connection, op: &ForumOperation, hash: Hash) -> Result<()> {
        let s = &op.summary;
        let prior: Option<Hash> = db
            .query_row(
                "SELECT prefix FROM nearby_forum_export
            WHERE account=?1 AND device=?2 ORDER BY ordinal DESC LIMIT 1",
                params![self.account, self.device],
                |r| r.get(0),
            )
            .optional()?;
        let prefix = prefix_hash(prior.unwrap_or_default(), op);
        db.execute(
            "INSERT INTO nearby_forum_export(account,device,hash,prefix) VALUES(?1,?2,?3,?4)",
            params![self.account, self.device, hash, prefix],
        )?;
        let (records,metadata,bodies):(i64,i64,i64)=db.query_row(
            "SELECT records,metadata,bodies FROM nearby_forum_op_budget WHERE account=?1 AND device=?2",
            params![self.account,self.device],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))
        )?;
        // Keep a terminal record available for every admitted live post.
        let reserve = if s.withdrawn { 0 } else { author::MAX_RECORDS };
        if records > MAX_OPERATIONS - reserve
            || metadata > MAX_METADATA - reserve * 4096
            || bodies > MAX_HEAD_BYTES
        {
            return Err(reject("Nearby revision storage is full"));
        }
        let (winner,text):(Vec<u8>,Option<String>)=db.query_row(
            "SELECT proof,body FROM nearby_forum_op WHERE account=?1 AND device=?2 AND id=?3 AND head=1
             ORDER BY withdrawn DESC, revision DESC, digest DESC, hash DESC LIMIT 1",
            params![self.account,self.device,s.post_id],|r|Ok((r.get(0)?,r.get(1)?))
        )?;
        let winner: ForumOperation =
            bincode::deserialize(&winner).map_err(|e| LogError::Serialization(e.to_string()))?;
        if winner.summary.withdrawn {
            db.execute("UPDATE nearby_forum_op SET body=NULL,body_charge=0 WHERE account=?1 AND device=?2 AND id=?3 AND body IS NOT NULL",params![self.account,self.device,s.post_id])?;
        }
        if winner.summary.withdrawn || text.is_some() {
            self.save_original(db, &winner.summary, text.as_deref())?;
        }
        Ok(())
    }

    pub(in crate::node) fn replica_record_after(
        &self,
        identity: &DeviceIdentity,
        after: i64,
    ) -> Result<Option<(i64, ForumOperation, Option<String>)>> {
        let next = |db: &Connection| -> Result<Option<(i64, ForumOperation, Option<String>)>> {
            let row: Option<(i64, Vec<u8>, Option<String>)> = db
                .query_row(
                    "SELECT e.ordinal,o.proof,o.body FROM nearby_forum_export e JOIN nearby_forum_op o
                 ON o.account=e.account AND o.device=e.device AND o.hash=e.hash
                 WHERE e.account=?1 AND e.device=?2 AND e.ordinal>?3 ORDER BY e.ordinal LIMIT 1",
                    params![self.account, self.device, after],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?;
            row.map(|(n, bytes, text)| {
                let proof = bincode::deserialize(&bytes)
                    .map_err(|e| LogError::Serialization(e.to_string()))?;
                Ok((n, proof, text))
            })
            .transpose()
        };
        let (row, legacy) = self.read(|db| {
            let row = next(db)?;
            let legacy = if row.is_none() {
                db.query_row(
                    "SELECT id FROM nearby_forum_legacy WHERE account=?1 AND device=?2 LIMIT 1",
                    params![self.account, self.device],
                    |r| r.get::<_, [u8; 16]>(0),
                )
                .optional()?
            } else {
                None
            };
            Ok((row, legacy))
        })?;
        let Some(id) = legacy else {
            return Ok(row);
        };
        self.write(|db| {
            if let Some((summary, body)) = self.original_on(db, id)? {
                self.ensure_legacy_on(db, identity, &summary, body.as_deref())?;
            }
            next(db)
        })
    }
    pub(in crate::node) fn merge_replica(
        &self,
        identity: &DeviceIdentity,
        op: &ForumOperation,
        body: Option<&str>,
        images: &[Vec<u8>],
        source: &Hash,
        checkpoint: (i64, Hash),
    ) -> Result<(bool, Hash)> {
        let (ordinal, prior) = checkpoint;
        verify_operation(op, &self.account, body)?;
        if body.is_none() && !images.is_empty() {
            return Err(LogError::CorruptId);
        }
        self.write(|db| {
            if let Some((original, text)) = self.original_on(db, op.summary.post_id)? {
                self.ensure_legacy_on(db, identity, &original, text.as_deref())?;
            }
            let changed=self.insert_operation(db, op, body, Some(images))?;
            let hash=prefix_hash(prior,op);
            db.execute("INSERT INTO nearby_forum_sync_cursor(account,device,source,ordinal,hash)
                        VALUES(?1,?2,?3,?4,?5)
                        ON CONFLICT(account,device,source) DO UPDATE SET ordinal=excluded.ordinal,hash=excluded.hash",
                        params![self.account,self.device,source,ordinal,hash])?;
            Ok((changed,hash))
        })
    }

    pub(in crate::node) fn replica_cursor(&self, source: &Hash) -> Result<(i64, Hash)> {
        self.read(|db| {
            Ok(db
                .query_row(
                    "SELECT ordinal,hash FROM nearby_forum_sync_cursor
            WHERE account=?1 AND device=?2 AND source=?3",
                    params![self.account, self.device, source],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?
                .unwrap_or_default())
        })
    }

    pub(in crate::node) fn replica_cursor_valid(&self, ordinal: i64, hash: Hash) -> Result<bool> {
        if ordinal == 0 {
            return Ok(hash == [0; 32]);
        }
        self.read(|db| {
            Ok(db.query_row(
                "SELECT EXISTS(SELECT 1 FROM nearby_forum_export
            WHERE account=?1 AND device=?2 AND ordinal=?3 AND prefix=?4)",
                params![self.account, self.device, ordinal, hash],
                |r| r.get(0),
            )?)
        })
    }

    fn conflicts_on(&self, db: &Connection, id: [u8; 16]) -> Result<Vec<NearbyConflict>> {
        if self.original_on(db, id)?.is_none_or(|(s, _)| s.withdrawn)
            || self.heads_on(db, id)?.len() < 2
        {
            return Ok(Vec::new());
        }
        let mut stmt = db.prepare_cached(
            "SELECT hash,body,proof FROM nearby_forum_op
            WHERE account=?1 AND device=?2 AND id=?3 AND head=1 ORDER BY hash",
        )?;
        let mut conflicts = Vec::new();
        let rows = stmt.query_map(params![self.account, self.device, id], |row| {
            Ok((
                row.get::<_, Hash>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, Vec<u8>>(2)?,
            ))
        })?;
        for row in rows {
            let (hash, body, proof) = row?;
            let body = body.ok_or_else(|| {
                reject("A concurrent post version is unavailable. Refresh before resolving.")
            })?;
            let op: ForumOperation =
                bincode::deserialize(&proof).map_err(|e| LogError::Serialization(e.to_string()))?;
            let markdown = mesh_talk_protocol::forum::is_signed_markdown(&op.summary, &body);
            conflicts.push(NearbyConflict {
                head: hex::encode(hash),
                body,
                markdown,
            });
        }
        if conflicts.len() < 2 {
            conflicts.clear();
        }
        Ok(conflicts)
    }

    pub(in crate::node) fn conflicts(&self, id: [u8; 16]) -> Result<Vec<NearbyConflict>> {
        self.read(|db| self.conflicts_on(db, id))
    }

    pub(in crate::node) fn resolve(
        &self,
        identity: &DeviceIdentity,
        cert: &DeviceCertificate,
        id: [u8; 16],
        mut expected: Vec<Hash>,
        (body, markdown, supplied): (&str, bool, &[Vec<u8>]),
    ) -> Result<()> {
        self.check_signer(identity, cert)?;
        if !markdown && !supplied.is_empty() {
            return Err(LogError::CorruptId);
        }
        // A references-only merge can reuse only the reviewed heads' images.
        // An explicit attachment set must validate against the entire manifest.
        let retained = if markdown && supplied.is_empty() {
            self.replica_images(body)?
        } else {
            Vec::new()
        };
        let images = if supplied.is_empty() {
            retained.as_slice()
        } else {
            supplied
        };
        self.write(|db| {
            let heads = self.heads_on(db, id)?;
            expected.sort_unstable();
            if heads.len() < 2 || heads != expected {
                return Err(reject("Nearby conflict changed. Refresh before resolving."));
            }
            let (old, _) = self
                .original_on(db, id)?
                .ok_or_else(|| reject("Unknown nearby post"))?;
            if old.withdrawn {
                return Err(reject("Nearby post was withdrawn"));
            }
            if markdown && supplied.is_empty() {
                let candidates = self.conflicts_on(db, id)?;
                let allowed = candidates
                    .iter()
                    .filter(|head| head.markdown)
                    .flat_map(|head| {
                        mesh_talk_protocol::forum::image_manifest(&head.body).unwrap_or_default()
                    })
                    .map(|image| image.digest)
                    .collect::<std::collections::HashSet<_>>();
                if mesh_talk_protocol::forum::image_manifest(body).is_none_or(|images| {
                    images.iter().any(|image| !allowed.contains(&image.digest))
                }) {
                    return Err(reject(
                        "Resolved images must be retained by a concurrent head.",
                    ));
                }
            }
            let next = signing::sign_content(
                identity,
                cert,
                id,
                old.revision
                    .checked_add(1)
                    .ok_or(LogError::SequenceExhausted)?,
                old.created_at_ms,
                Some(body),
                markdown,
            )?;
            if markdown {
                self.install_replica_images_on(db, body, images)?;
            }
            self.append_local(db, identity, &next, Some(body), heads)
        })
    }
}
