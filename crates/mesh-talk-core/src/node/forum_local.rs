//! Local projections and mutations for the nearby board.
use super::{Node, NodeError, forum_store::ForumEntry};
use crate::identity::device::PublicIdentity;
use serde::Serialize;

#[derive(Serialize)]
pub struct NearbyPost {
    pub id: String,
    pub device: String,
    pub author: String,
    pub revision: u64,
    pub preview: String,
    pub owned: bool,
    pub cached: bool,
    pub updated: u64,
}

#[derive(Serialize)]
pub struct NearbyEntry {
    pub body: String,
    pub revision: u64,
    #[serde(skip)]
    pub current: bool,
}

impl From<ForumEntry> for NearbyPost {
    fn from(entry: ForumEntry) -> Self {
        let s = entry.summary;
        Self {
            id: hex::encode(s.post_id),
            device: PublicIdentity::user_id_from(&s.certificate.device_ed25519_pub),
            author: s.certificate.account_id(),
            revision: s.revision,
            preview: s.preview,
            owned: entry.owned,
            cached: entry.body_revision.is_some(),
            updated: s.updated_at_ms,
        }
    }
}

impl Node {
    /// The desktop host supplies current unlocked session authority. A node with
    /// no host policy installed cannot exchange forum data.
    pub fn set_forum_host_guard(&self, guard: impl Fn() -> bool + Send + Sync + 'static) {
        let _ = self.forum_host.set(Box::new(guard));
    }

    pub(super) fn forum_host_available(&self) -> bool {
        self.forum_host.get().is_some_and(|guard| guard())
    }

    #[cfg(test)]
    pub(super) fn nearby_posts(&self) -> Result<Vec<NearbyPost>, NodeError> {
        Ok(self.nearby_page(0)?.0)
    }

    fn nearby_entry_visible(&self, entry: &ForumEntry) -> bool {
        entry.owned
            || self
                .privacy
                .state
                .read()
                .expect("privacy lock")
                .as_ref()
                .is_some_and(|state| {
                    state
                        .policy
                        .allows_personal(Some(&entry.summary.certificate.account_id()))
                })
    }

    pub fn nearby_page(&self, offset: usize) -> Result<(Vec<NearbyPost>, bool), NodeError> {
        let (entries, more) = self.forum_store.snapshot_page(offset)?;
        let posts = entries
            .into_iter()
            .filter(|entry| self.nearby_entry_visible(entry))
            .map(Into::into)
            .collect();
        Ok((posts, more))
    }

    pub fn nearby_cached_entry(
        &self,
        device: &str,
        id: [u8; 16],
    ) -> Result<Option<NearbyEntry>, NodeError> {
        Ok(self
            .forum_store
            .entry(device, id)?
            .filter(|entry| self.nearby_entry_visible(entry))
            .and_then(|entry| {
                Some(NearbyEntry {
                    current: entry.body_revision == Some(entry.summary.revision),
                    body: entry.body?,
                    revision: entry.body_revision?,
                })
            }))
    }

    pub fn nearby_sharing(&self) -> Result<bool, NodeError> {
        Ok(self.forum_store.sharing()?)
    }

    pub async fn nearby_set_sharing_if(
        &self,
        enabled: bool,
        authorize: impl FnOnce(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError>,
    ) -> Result<(), NodeError> {
        let _policy = self.privacy.gate.write().await;
        authorize(&mut || Ok(self.forum_store.set_sharing(enabled)?))
    }

    pub fn nearby_write(
        &self,
        id: Option<[u8; 16]>,
        revision: Option<u64>,
        body: Option<&str>,
    ) -> Result<(), NodeError> {
        let cert = self.account.certify(&self.identity.public().ed25519_pub);
        match (id, revision, body) {
            (None, None, Some(body)) => {
                self.forum_store.publish(&self.identity, &cert, body)?;
            }
            (Some(id), Some(0), Some(body)) => {
                self.forum_store
                    .publish_with_id(&self.identity, &cert, id, body)?;
            }
            (Some(id), Some(version), body) => {
                self.forum_store
                    .revise(&self.identity, &cert, id, version, body)?;
            }
            _ => {
                return Err(NodeError::InvalidInput(
                    "expected a new post or a revision of an existing post".into(),
                ));
            }
        }
        Ok(())
    }
}
