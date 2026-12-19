//! Device-local originals and complete private copies. Only the original
//! publishing device can answer a request for a moment.
use super::*;
use crate::node::{Node, NodeError};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct MomentBody {
    pub text: String,
    pub images: Vec<String>,
}

#[derive(Serialize)]
pub struct Moment {
    pub author: String,
    pub device: String,
    pub id: String,
    pub owned: bool,
    #[serde(flatten)]
    pub payload: Payload,
}

#[derive(Serialize, Deserialize)]
pub struct Payload {
    pub stamp: u64,
    #[serde(flatten)]
    pub body: MomentBody,
}

impl Payload {
    pub(in crate::node) fn validate(&self) -> Result<()> {
        let body = &self.body;
        if body.text.len() > 8192
            || body.images.len() > 2
            || (body.images.is_empty() && body.text.trim().is_empty())
            || self.stamp > now_ms().saturating_add(300_000)
        {
            return Err(reject("Invalid moment"));
        }
        for data in &body.images {
            if data.len() > 262144 {
                return Err(reject("Oversized image"));
            }
            let bytes = STANDARD.decode(data).map_err(|_| LogError::CorruptId)?;
            media::validate_image(
                &mesh_talk_protocol::forum::ForumImage {
                    digest: Sha256::digest(&bytes).into(),
                    bytes: bytes.len() as u32,
                },
                &bytes,
            )?;
        }
        Ok(())
    }
}

pub(in crate::node) fn decode_payload(bytes: &[u8]) -> Result<Payload> {
    serde_json::from_slice(bytes).map_err(|_| LogError::CorruptId)
}

fn audience(grants: &std::collections::BTreeMap<(String, String), String>) -> String {
    let mut hash = Sha256::new();
    for ((account, device), grant) in grants {
        for field in [account, device, grant] {
            hash.update((field.len() as u64).to_be_bytes());
            hash.update(field.as_bytes());
        }
    }
    hex::encode(hash.finalize())
}

impl Node {
    pub fn replace_moment_grants(
        &self,
        grants: std::collections::BTreeMap<(String, String), String>,
    ) {
        *self.moment_grants.lock().expect("moment grants") = grants;
    }

    pub fn publish_moment(&self, body: MomentBody) -> std::result::Result<(), NodeError> {
        match self.submit_moment(
            body,
            &self.moment_audience().1,
            &hex::encode(crate::node::node::random_msg_id()),
        )? {
            "published" => Ok(()),
            _ => Err(reject("Moment audience changed or storage full").into()),
        }
    }

    pub fn submit_moment(
        &self,
        body: MomentBody,
        expected: &str,
        request: &str,
    ) -> std::result::Result<&'static str, NodeError> {
        if request.is_empty() || request.len() > 64 {
            return Err(reject("Invalid submission").into());
        }
        let payload = Payload {
            stamp: now_ms(),
            body,
        };
        payload.validate()?;
        let content = serde_json::to_vec(&payload).map_err(|_| LogError::CorruptId)?;
        let id = hex::encode(Sha256::digest(&content));
        let owner = self.account_id();
        let local = self.user_id();
        let result = self.forum_store.write(|db| {
            let prior: Option<Vec<u8>> = db.query_row(
              "SELECT content FROM moment_submission JOIN personal_moment USING(owner,local,id)
              WHERE owner=?1 AND local=?2 AND request=?3 AND author=owner AND device=local",
              params![owner,local,request], |r|r.get(0)).optional()?;
            if let Some(bytes) = prior {
                let prior = decode_payload(&bytes)?.body;
                if prior.text != payload.body.text || prior.images != payload.body.images {
                    return Err(reject("Conflicting submission"));
                }
                // The original grant snapshot is immutable. A retry must never
                // acknowledge publication to a newly reviewed audience.
                return Ok("alreadyPublished");
            }
            let grants = self.moment_grants.lock().expect("moment grants");
            if audience(&grants) != expected {
                return Ok("changed");
            }
            let count: i64 = db.query_row(
                "SELECT count(*) FROM personal_moment
                WHERE owner=?1 AND local=?2
                AND author=owner
                AND device=local",
                params![owner, local],
                |r| r.get(0),
            )?;
            if count >= 64 {
                return Ok("full");
            }
            db.execute(
                "INSERT INTO personal_moment VALUES(?1,?2,?1,?2,?3,?4,?5)",
                params![owner, local, id, payload.stamp as i64, content],
            )?;
            db.execute(
                "INSERT INTO moment_submission VALUES(?1,?2,?3,?4)",
                params![owner, local, request, id],
            )?;
            let mut insert = db.prepare("INSERT INTO moment_reader VALUES(?1,?2,?3,?4)")?;
            for grant in grants.values() {
                insert.execute(params![owner, local, id, grant])?;
            }
            Ok("published")
        })?;
        Ok(result)
    }

    pub fn delete_moment(&self, id: &str) -> std::result::Result<(), NodeError> {
        let owner = self.account_id();
        let local = self.user_id();
        self.forum_store.write(|db| {
            db.execute(
                "DELETE FROM moment_submission WHERE owner=?1 AND local=?2 AND id=?3",
                params![owner, local, id],
            )?;
            db.execute(
                "DELETE FROM moment_reader WHERE owner=?1 AND local=?2 AND id=?3",
                params![owner, local, id],
            )?;
            db.execute(
                "DELETE FROM personal_moment
                WHERE owner=?1 AND local=?2
                AND author=owner
                AND device=local AND id=?3",
                params![owner, local, id],
            )?;
            Ok(())
        })?;
        Ok(())
    }

    pub fn moment_audience(&self) -> (Vec<(String, String)>, String) {
        let grants = self.moment_grants.lock().expect("moment grants");
        (grants.keys().cloned().collect(), audience(&grants))
    }

    pub fn moment_page(
        &self,
        offset: usize,
        filter: Option<&str>,
    ) -> std::result::Result<(Vec<Moment>, bool), NodeError> {
        let owner = self.account_id();
        let local = self.user_id();
        let filter = filter.map(|id| if id == "me" { owner.as_str() } else { id });
        // Never nest the privacy lock and the participant database mutex.
        // At most 64 originals + 128 copies. Never decode skipped images.
        let mut keys = self.forum_store.read(|db| {
            let mut query = db.prepare(
                "SELECT author,device,id FROM personal_moment
                 WHERE owner=?1 AND local=?2 AND (?3 IS NULL OR author=?3)
                 ORDER BY stamp DESC,id,author,device",
            )?;
            Ok(query
                .query_map(params![owner, local, filter], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                    ))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?)
        })?;
        {
            let privacy = self.privacy.state.read().expect("privacy lock");
            keys.retain(|(author, device, _)| {
                (author == &owner && device == &local)
                    || privacy
                        .as_ref()
                        .is_some_and(|s| s.policy.allows_personal(Some(author)))
            });
        }
        let more = keys.len().saturating_sub(offset) > 8;
        let rows = self.forum_store.read(|db| {
            let mut body = db.prepare(
                "SELECT content FROM personal_moment
                 WHERE owner=?1 AND local=?2 AND author=?3 AND device=?4 AND id=?5",
            )?;
            let mut result = Vec::new();
            for (author, device, id) in keys.into_iter().skip(offset).take(8) {
                let bytes: Option<Vec<u8>> = body
                    .query_row(params![owner, local, author, device, id], |r| r.get(0))
                    .optional()?;
                let Some(bytes) = bytes else { continue };
                result.push(Moment {
                    owned: author == owner && device == local,
                    author,
                    device,
                    id,
                    payload: decode_payload(&bytes)?,
                });
            }
            Ok(result)
        })?;
        let privacy = self.privacy.state.read().expect("privacy lock");
        if rows.iter().any(|r| {
            !r.owned
                && !privacy
                    .as_ref()
                    .is_some_and(|s| s.policy.allows_personal(Some(&r.author)))
        }) {
            return Err(reject("Visibility changed while reading moments").into());
        }
        Ok((rows, more))
    }

    pub(in crate::node) fn moment_index(&self, grant: &str) -> Result<Vec<String>> {
        self.forum_store.read(|db| {
            let mut query = db.prepare(
                "SELECT p.id FROM personal_moment p
                JOIN moment_reader r USING(owner,local,id)
                WHERE owner=?1 AND local=?2
                AND author=owner
                AND device=local
                AND grant_id=?3
                ORDER BY stamp DESC,id
                LIMIT 64",
            )?;
            Ok(query
                .query_map(params![self.account_id(), self.user_id(), grant], |r| {
                    r.get(0)
                })?
                .collect::<rusqlite::Result<_>>()?)
        })
    }

    pub(in crate::node) fn moment_content(&self, id: &str) -> Result<Vec<u8>> {
        self.forum_store.read(|db| {
            Ok(db.query_row(
                "SELECT content FROM personal_moment
                WHERE owner=?1 AND local=?2
                AND author=owner
                AND device=local AND id=?3",
                params![self.account_id(), self.user_id(), id],
                |r| r.get(0),
            )?)
        })
    }

    pub(in crate::node) fn missing_moments(
        &self,
        author: &str,
        device: &str,
        ids: &[String],
    ) -> Result<(Vec<String>, bool)> {
        self.forum_store.read(|db| {
            let mut query = db.prepare(
                "SELECT id FROM personal_moment
                WHERE owner=?1 AND local=?2
                AND author=?3
                AND device=?4
                UNION ALL SELECT id FROM moment_eviction WHERE owner=?1 AND local=?2 AND author=?3 AND device=?4
                AND (-stamp,id,author,device) > (SELECT -stamp,id,author,device FROM personal_moment
                  WHERE owner=?1 AND local=?2 AND author!=owner ORDER BY stamp DESC,id,author,device LIMIT 1 OFFSET 127)",
            )?;
            let cached = query
                .query_map(
                    params![self.account_id(), self.user_id(), author, device],
                    |r| r.get::<_, String>(0),
                )?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            let mut missing = ids
                .iter()
                .filter(|id| !cached.contains(id))
                .take(5)
                .cloned()
                .collect::<Vec<_>>();
            let more = missing.len() > 4;
            missing.truncate(4);
            Ok((missing, more))
        })
    }

    pub(in crate::node) fn cache_moments(
        &self,
        author: &str,
        device: &str,
        ids: &[String],
        items: Vec<(String, u64, Vec<u8>)>,
    ) -> Result<bool> {
        let owner = self.account_id();
        let local = self.user_id();
        self.forum_store.write(|db| {
            let mut query = db.prepare(
                "SELECT id FROM personal_moment
                WHERE owner=?1 AND local=?2
                AND author=?3
                AND device=?4",
            )?;
            let cached = query
                .query_map(params![owner, local, author, device], |r| {
                    r.get::<_, String>(0)
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            let changed = !items.is_empty() || cached.iter().any(|id| !ids.contains(id));
            if !changed {
                return Ok(false);
            }
            for id in cached.iter().filter(|id| !ids.contains(id)) {
                db.execute(
                    "DELETE FROM personal_moment
                WHERE owner=?1 AND local=?2
                AND author=?3
                AND device=?4 AND id=?5",
                    params![owner, local, author, device, id],
                )?;
            }
            for (id, stamp, bytes) in items {
                db.execute(
                    "INSERT OR IGNORE INTO personal_moment VALUES(?1,?2,?3,?4,?5,?6,?7)",
                    params![owner, local, author, device, id, stamp as i64, bytes],
                )?;
            }
            db.execute("INSERT OR REPLACE INTO moment_eviction(owner,local,author,device,id,stamp)
                SELECT owner,local,author,device,id,stamp FROM personal_moment WHERE owner=?1 AND local=?2 AND author!=owner
                ORDER BY stamp DESC,id,author,device LIMIT -1 OFFSET 128",params![owner,local])?;
            db.execute(
                "DELETE FROM moment_eviction WHERE rowid IN (
                   SELECT rowid FROM moment_eviction WHERE owner=?1 AND local=?2
                   ORDER BY rowid DESC LIMIT -1 OFFSET 4096)",
                params![owner, local],
            )?;
            db.execute(
                "DELETE FROM personal_moment
                WHERE rowid IN (SELECT rowid FROM personal_moment
                WHERE owner=?1 AND local=?2
                AND author!=owner
                ORDER BY stamp DESC,id,author,device
                LIMIT -1 OFFSET 128)",
                params![owner, local],
            )?;
            Ok(true)
        })
    }
}
