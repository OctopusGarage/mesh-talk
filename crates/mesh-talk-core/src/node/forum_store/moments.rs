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

impl Node {
    pub fn replace_moment_grants(
        &self,
        grants: std::collections::BTreeMap<(String, String), String>,
    ) {
        *self.moment_grants.lock().expect("moment grants") = grants;
    }

    pub fn publish_moment(&self, body: MomentBody) -> std::result::Result<(), NodeError> {
        let payload = Payload {
            stamp: now_ms(),
            body,
        };
        payload.validate()?;
        let content = serde_json::to_vec(&payload).map_err(|_| LogError::CorruptId)?;
        let id = hex::encode(Sha256::digest(&content));
        let owner = self.account_id();
        let local = self.user_id();
        self.forum_store.write(|db| {
            let grants = self.moment_grants.lock().expect("moment grants");
            let count: i64 = db.query_row(
                "SELECT count(*) FROM personal_moment
                WHERE owner=?1 AND local=?2
                AND author=owner
                AND device=local",
                params![owner, local],
                |r| r.get(0),
            )?;
            if count >= 64 {
                return Err(reject("Delete an older moment before publishing more"));
            }
            db.execute(
                "INSERT INTO personal_moment VALUES(?1,?2,?1,?2,?3,?4,?5)",
                params![owner, local, id, payload.stamp as i64, content],
            )?;
            let mut insert = db.prepare("INSERT INTO moment_reader VALUES(?1,?2,?3,?4)")?;
            for grant in grants.values() {
                insert.execute(params![owner, local, id, grant])?;
            }
            Ok(())
        })?;
        Ok(())
    }

    pub fn delete_moment(&self, id: &str) -> std::result::Result<(), NodeError> {
        let owner = self.account_id();
        let local = self.user_id();
        self.forum_store.write(|db| {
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

    pub fn moment_reader_count(&self) -> usize {
        self.moment_grants.lock().expect("moment grants").len()
    }

    pub fn moment_page(
        &self,
        offset: usize,
        filter: Option<&str>,
    ) -> std::result::Result<(Vec<Moment>, bool), NodeError> {
        let owner = self.account_id();
        let local = self.user_id();
        let filter = filter.map(|id| if id == "me" { owner.as_str() } else { id });
        let mut rows = self.forum_store.read(|db| {
            let mut query = db.prepare(
                "SELECT author,device,id,content FROM personal_moment
                WHERE owner=?1 AND local=?2
                AND (?4 IS NULL OR author=?4)
                ORDER BY stamp DESC,id,author,device
                LIMIT 9 OFFSET ?3",
            )?;
            let mut rows = query.query(params![owner, local, offset as i64, filter])?;
            let mut result = Vec::new();
            while let Some(row) = rows.next()? {
                let author: String = row.get(0)?;
                let device: String = row.get(1)?;
                result.push(Moment {
                    owned: author == owner && device == local,
                    author,
                    device,
                    id: row.get(2)?,
                    payload: decode_payload(&row.get::<_, Vec<u8>>(3)?)?,
                });
            }
            Ok(result)
        })?;
        let more = rows.len() > 8;
        rows.truncate(8);
        let privacy = self.privacy.state.read().expect("privacy lock");
        rows.retain(|r| {
            r.owned
                || privacy
                    .as_ref()
                    .is_some_and(|s| s.policy.allows_personal(Some(&r.author)))
        });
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
    ) -> Result<Vec<String>> {
        self.forum_store.read(|db| {
            let mut query = db.prepare(
                "SELECT id FROM personal_moment
                WHERE owner=?1 AND local=?2
                AND author=?3
                AND device=?4",
            )?;
            let cached = query
                .query_map(
                    params![self.account_id(), self.user_id(), author, device],
                    |r| r.get::<_, String>(0),
                )?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(ids
                .iter()
                .filter(|id| !cached.contains(id))
                .take(4)
                .cloned()
                .collect())
        })
    }

    pub(in crate::node) fn cache_moments(
        &self,
        author: &str,
        device: &str,
        ids: &[String],
        items: Vec<(String, u64, Vec<u8>)>,
    ) -> Result<()> {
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
            db.execute(
                "DELETE FROM personal_moment
                WHERE rowid IN (SELECT rowid FROM personal_moment
                WHERE owner=?1 AND local=?2
                AND author!=owner
                ORDER BY stamp DESC,id
                LIMIT -1 OFFSET 128)",
                params![owner, local],
            )?;
            Ok(())
        })
    }
}
