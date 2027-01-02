//! Local projections and mutations for the nearby board.
use super::{ForumSharingScope, Node, NodeError, forum_store::ForumEntry};
use crate::identity::device::PublicIdentity;
use serde::Serialize;

#[derive(Serialize)]
pub struct NearbyPost {
    pub signed_revision: String,
    pub carry_ticket: Option<String>,
    pub carrier: Option<String>,
    pub stale: bool,
    pub digest: String,
    pub carry: Option<bool>,
    pub id: String,
    pub device: String,
    pub author: String,
    pub author_key: String,
    pub revision: u64,
    pub preview: String,
    pub owned: bool,
    pub cached: bool,
    pub updated: u64,
}

#[derive(Serialize)]
pub struct NearbyEntry {
    pub signed_revision: String,
    pub digest: Option<String>,
    pub markdown: bool,
    pub images: Vec<String>,
    pub body: String,
    pub revision: u64,
    #[serde(skip)]
    pub current: bool,
}

impl From<ForumEntry> for NearbyPost {
    fn from(entry: ForumEntry) -> Self {
        let s = entry.summary;
        Self {
            carry_ticket: entry.carry_ticket.map(hex::encode),
            signed_revision: hex::encode(&s.signature),
            digest: hex::encode(s.digest),
            carry: entry.carry,
            carrier: entry.carrier,
            stale: entry
                .body_revision
                .is_some_and(|revision| revision != s.revision),
            id: hex::encode(s.post_id),
            device: PublicIdentity::user_id_from(&s.certificate.device_ed25519_pub),
            author: s.certificate.account_id(),
            author_key: hex::encode(s.certificate.account_ed25519_pub),
            revision: s.revision,
            preview: s.preview,
            owned: entry.owned,
            cached: entry.body_revision.is_some(),
            updated: s.updated_at_ms,
        }
    }
}

#[derive(Serialize)]
pub struct NearbyWorkspace {
    pub draft: Option<String>,
    pub seen: Vec<(String, String, u64)>,
    pub history: bool,
}
impl Node {
    pub fn nearby_workspace(&self) -> Result<NearbyWorkspace, NodeError> {
        let (draft, seen) = self.forum_store.workspace()?;
        Ok(NearbyWorkspace {
            draft,
            seen,
            history: self.device_sync_policy().history,
        })
    }
    pub fn nearby_replace_draft(
        &self,
        previous: Option<&str>,
        draft: Option<&str>,
    ) -> Result<(), NodeError> {
        Ok(self.forum_store.replace_draft(previous, draft)?)
    }
    pub fn nearby_mark_read(
        &self,
        author: &str,
        id: [u8; 16],
        revision: u64,
    ) -> Result<(), NodeError> {
        Ok(self.forum_store.mark_read(author, id, revision)?)
    }

    /// The desktop host supplies current unlocked session authority. A node with
    /// no host policy installed cannot exchange forum data.
    pub fn set_forum_host_guard(&self, guard: impl Fn() -> bool + Send + Sync + 'static) {
        self.set_direct_host_guard(guard);
    }

    pub fn notify_forum_reader_unlocked(&self) {
        self.forum_catalog.discussion_changed.notify_one();
        self.forum_saved_changed.notify_one();
    }

    pub(super) fn forum_host_available(&self) -> bool {
        self.direct_host_available()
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
        self.nearby_filtered_page(offset, false, None)
    }
    pub fn nearby_filtered_page(
        &self,
        offset: usize,
        recent: bool,
        author: Option<&str>,
    ) -> Result<(Vec<NearbyPost>, bool), NodeError> {
        self.nearby_board_selection(offset, recent, author, None)
    }
    pub fn nearby_board_selection(
        &self,
        offset: usize,
        recent: bool,
        author: Option<&str>,
        post: Option<[u8; 16]>,
    ) -> Result<(Vec<NearbyPost>, bool), NodeError> {
        let (entries, more) = match post {
            Some(_) => self
                .forum_store
                .board_selection(offset, recent, author, post)?,
            None => self.forum_store.board_page(offset, recent, author)?,
        };
        let posts = entries
            .into_iter()
            .filter(|entry| self.nearby_entry_visible(entry))
            .map(|entry| {
                let mut post = NearbyPost::from(entry);
                if post.owned {
                    post.device = self.user_id();
                }
                post
            })
            .collect();
        Ok((posts, more))
    }

    pub async fn nearby_read_author(
        self: &std::sync::Arc<Self>,
        author: &str,
        id: [u8; 16],
    ) -> Result<NearbyEntry, NodeError> {
        self.forum_reader()
            .ok_or_else(|| NodeError::Authorization("Forum unavailable".into()))?
            .read_author(author, id)
            .await
    }

    pub(super) async fn read_author_entry(
        &self,
        author: &str,
        id: [u8; 16],
        reader: &super::ForumReader<'_>,
    ) -> Result<NearbyEntry, NodeError> {
        let missing = || NodeError::InvalidInput("Post body unavailable".into());
        if author == self.account_id() {
            return self
                .nearby_cached_entry(&self.user_id(), id)?
                .ok_or_else(missing);
        }
        let source = self
            .forum_store
            .author_source(author, id)?
            .ok_or_else(missing)?;
        let cached = self.nearby_cached_entry(&source, id)?;
        if cached.as_ref().is_some_and(|copy| copy.current) {
            return Ok(cached.unwrap());
        }
        // Keep a slot for a reachable signed copy even with many sibling devices.
        // The live exchange still verifies the exact grant and network scope.
        let eligible = reader.peers();
        let carrier = self
            .forum_store
            .carry_source(author, id)?
            .map(|(_, provider)| provider)
            .filter(|provider| eligible.contains(provider));
        let mut candidates: Vec<_> = {
            let roster = self.roster.lock().expect("roster lock");
            eligible
                .into_iter()
                .filter(|device| {
                    carrier.as_ref() == Some(device)
                        || roster.get(device).and_then(|p| p.account_id.as_deref()) == Some(author)
                })
                .collect()
        };
        candidates.sort_by_key(|device| (device != &source, carrier.as_ref() != Some(device)));
        for device in candidates.into_iter().take(3) {
            if self
                .fetch_forum_body_for(&device, id, Some(author), false)
                .await
                .is_ok()
            {
                break;
            }
        }
        let current = self
            .forum_store
            .author_source(author, id)?
            .ok_or_else(missing)?;
        self.nearby_cached_entry(&current, id)?.ok_or_else(missing)
    }

    pub fn nearby_cached_entry(
        &self,
        device: &str,
        id: [u8; 16],
    ) -> Result<Option<NearbyEntry>, NodeError> {
        let Some(entry) = self
            .forum_store
            .entry(device, id)?
            .filter(|e| self.nearby_entry_visible(e))
        else {
            return Ok(None);
        };
        let (Some(body), Some(revision)) = (entry.body, entry.body_revision) else {
            return Ok(None);
        };
        Ok(Some(NearbyEntry {
            signed_revision: hex::encode(&entry.summary.signature),
            markdown: entry.markdown,
            images: if entry.markdown {
                self.nearby_entry_images(&body)?
            } else {
                vec![]
            },
            digest: (revision == entry.summary.revision).then(|| hex::encode(entry.summary.digest)),
            current: revision == entry.summary.revision,
            body,
            revision,
        }))
    }
    pub fn nearby_entry_images(&self, body: &str) -> Result<Vec<String>, NodeError> {
        use base64::{Engine, engine::general_purpose::STANDARD};
        Ok(self
            .forum_store
            .replica_images(body)?
            .iter()
            .map(|bytes| STANDARD.encode(bytes))
            .collect())
    }

    pub fn nearby_choose_carry(
        &self,
        device: &str,
        id: [u8; 16],
        revision: u64,
        enabled: bool,
    ) -> Result<(), NodeError> {
        self.nearby_choose_carry_if(device, id, revision, enabled, None, || true)
    }

    /// Readers submit the single-use ticket from their reviewed board row.
    /// An original's author can still grant permission at publication time.
    pub fn nearby_choose_carry_if(
        &self,
        device: &str,
        id: [u8; 16],
        revision: u64,
        enabled: bool,
        ticket: Option<[u8; 16]>,
        current: impl Fn() -> bool,
    ) -> Result<(), NodeError> {
        let privacy = self
            .privacy
            .generation
            .load(std::sync::atomic::Ordering::Acquire);
        self.forum_store
            .choose_carry(device, id, revision, enabled, ticket, |entry| {
                current()
                    && (!enabled
                        || (self.nearby_entry_visible(entry)
                            && self
                                .privacy
                                .generation
                                .load(std::sync::atomic::Ordering::Acquire)
                                == privacy))
            })?;
        if !enabled {
            self.forum_catalog.sharing_restricted();
        } else if ticket.is_some() {
            self.forum_saved_changed.notify_one();
        }
        self.note_forum_catalog_change();
        Ok(())
    }
    pub fn nearby_hosting(&self) -> Result<bool, NodeError> {
        Ok(self.forum_store.hosting()?)
    }

    pub async fn nearby_set_hosting_if(
        &self,
        enabled: bool,
        authorize: impl FnOnce(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError>,
    ) -> Result<(), NodeError> {
        let _policy = self.privacy.gate.write().await;
        authorize(&mut || {
            self.forum_store.set_hosting(enabled)?;
            if !enabled {
                self.forum_catalog.sharing_restricted();
            }
            self.note_forum_catalog_change();
            Ok(())
        })
    }

    pub fn nearby_sharing(&self) -> Result<bool, NodeError> {
        Ok(self.nearby_sharing_scope()? != ForumSharingScope::Off)
    }

    pub fn nearby_sharing_scope(&self) -> Result<ForumSharingScope, NodeError> {
        Ok(self.forum_store.sharing_scope()?)
    }

    pub async fn nearby_set_sharing_if(
        &self,
        enabled: bool,
        authorize: impl FnOnce(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError>,
    ) -> Result<(), NodeError> {
        let scope = if enabled {
            ForumSharingScope::Lan
        } else {
            ForumSharingScope::Off
        };
        self.nearby_set_sharing_scope_if(scope, authorize).await
    }

    pub async fn nearby_set_sharing_scope_if(
        &self,
        scope: ForumSharingScope,
        authorize: impl FnOnce(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError>,
    ) -> Result<(), NodeError> {
        let _policy = self.privacy.gate.write().await;
        authorize(&mut || {
            let previous = self.forum_store.sharing_scope()?;
            if previous != scope {
                self.forum_store.set_sharing_scope(scope)?;
                self.forum_catalog.discussion_changed.notify_one();
                if scope == ForumSharingScope::Off || previous == ForumSharingScope::AllEligible {
                    self.forum_catalog.sharing_restricted();
                }
            }
            Ok(())
        })
    }

    pub fn nearby_write(
        &self,
        id: Option<[u8; 16]>,
        revision: Option<u64>,
        body: Option<&str>,
    ) -> Result<(), NodeError> {
        self.nearby_write_format(id, revision, body, &[], false)
    }
    pub fn nearby_write_with_images(
        &self,
        id: Option<[u8; 16]>,
        revision: Option<u64>,
        body: Option<&str>,
        images: &[Vec<u8>],
    ) -> Result<(), NodeError> {
        self.nearby_write_format(
            id,
            revision,
            body,
            images,
            body.is_some_and(|s| s.starts_with(mesh_talk_protocol::forum::MARKDOWN_PREFIX)),
        )
    }
    pub fn nearby_write_format(
        &self,
        id: Option<[u8; 16]>,
        revision: Option<u64>,
        body: Option<&str>,
        images: &[Vec<u8>],
        markdown: bool,
    ) -> Result<(), NodeError> {
        let cert = self.account.certify(&self.identity.public().ed25519_pub);
        match (id, revision, body) {
            (None, None, Some(body)) => {
                self.forum_store.publish_content(
                    &self.identity,
                    &cert,
                    *uuid::Uuid::new_v4().as_bytes(),
                    body,
                    images,
                    markdown,
                )?;
            }
            (Some(id), Some(0), Some(body)) => {
                self.forum_store.publish_content(
                    &self.identity,
                    &cert,
                    id,
                    body,
                    images,
                    markdown,
                )?;
            }
            (Some(id), Some(version), body) => {
                self.forum_store.revise_content(
                    &self.identity,
                    &cert,
                    (id, version),
                    body,
                    images,
                    markdown,
                )?;
            }
            _ => {
                return Err(NodeError::InvalidInput(
                    "expected a new post or a revision of an existing post".into(),
                ));
            }
        }
        self.note_account_local_change();
        self.note_forum_catalog_change();
        if body.is_none() {
            self.forum_catalog.discussion_changed.notify_one();
        }
        Ok(())
    }
}

#[derive(Serialize)]
pub struct NearbyFavorite {
    pub note: String,
    pub current: bool,
    pub markdown: bool,
    pub images: Vec<String>,
    pub post: NearbyPost,
    pub withdrawn: bool,
    pub saved_revision: Option<u64>,
    pub saved_digest: Option<String>,
    pub body: Option<String>,
}

impl Node {
    pub fn nearby_bookmark(&self, device: &str, id: [u8; 16]) -> Result<(), NodeError> {
        let entry = self
            .forum_store
            .entry(device, id)?
            .ok_or_else(|| NodeError::InvalidInput("Post unavailable".into()))?;
        if !self.nearby_entry_visible(&entry) {
            return Err(NodeError::Authorization("Post unavailable".into()));
        }
        self.forum_store.bookmark(device, id)?;
        self.forum_saved_changed.notify_one();
        Ok(())
    }

    pub fn nearby_set_saved_note(
        &self,
        author: &str,
        id: [u8; 16],
        note: &str,
    ) -> Result<(), NodeError> {
        let saved = self
            .forum_store
            .saved_post(author, id)?
            .ok_or_else(|| NodeError::InvalidInput("Saved post unavailable".into()))?;
        if !self.nearby_compare_saved_note(author, id, &saved.note, note)? {
            return Err(NodeError::RequestConflict);
        }
        Ok(())
    }

    pub fn nearby_compare_saved_note(
        &self,
        author: &str,
        id: [u8; 16],
        expected: &str,
        note: &str,
    ) -> Result<bool, NodeError> {
        Ok(self
            .forum_store
            .set_saved_note(author, id, expected, note)?)
    }

    pub fn nearby_stop_saved_carry(&self, author: &str, id: [u8; 16]) -> Result<(), NodeError> {
        let saved = self
            .forum_store
            .saved_post(author, id)?
            .ok_or_else(|| NodeError::InvalidInput("Saved post unavailable".into()))?;
        if author == self.account_id() {
            return Err(NodeError::InvalidInput("Manage the original post".into()));
        }
        self.forum_store
            .disable_carry(&saved.latest.certificate.account_ed25519_pub, id)?;
        self.forum_catalog.sharing_restricted();
        self.note_forum_catalog_change();
        Ok(())
    }

    pub fn nearby_compare_remove_bookmark(
        &self,
        author: &str,
        id: [u8; 16],
        note: &str,
        copy: Option<(u64, String)>,
    ) -> Result<bool, NodeError> {
        if !self
            .forum_store
            .remove_saved_if(author, id, Some((note, copy)))?
        {
            return Ok(false);
        }
        self.forum_catalog.sharing_restricted();
        self.note_forum_catalog_change();
        self.forum_saved_changed.notify_one();
        Ok(true)
    }

    pub fn nearby_remove_bookmark(&self, author: &str, id: [u8; 16]) -> Result<(), NodeError> {
        self.forum_store.remove_saved(author, id)?;
        self.forum_catalog.sharing_restricted();
        self.note_forum_catalog_change();
        self.forum_saved_changed.notify_one();
        Ok(())
    }

    pub fn nearby_cache_bytes(&self) -> Result<i64, NodeError> {
        Ok(self.forum_store.reader_cache_bytes()?)
    }

    pub fn nearby_clear_cache(&self) -> Result<(), NodeError> {
        Ok(self.forum_store.clear_reader_cache()?)
    }

    pub fn nearby_favorites(
        &self,
        offset: usize,
    ) -> Result<(Vec<NearbyFavorite>, bool), NodeError> {
        let mut rows = self.forum_store.saved_posts(offset)?;
        let more = crate::node::catalog::take_page(&mut rows, 32);
        Ok((
            rows.into_iter()
                .map(|(row, enabled)| Self::nearby_saved_projection(row, enabled))
                .collect(),
            more,
        ))
    }

    pub fn nearby_favorite(
        &self,
        author: &str,
        id: [u8; 16],
    ) -> Result<Option<NearbyFavorite>, NodeError> {
        let Some(row) = self.forum_store.saved_post(author, id)? else {
            return Ok(None);
        };
        let enabled =
            author != self.account_id() && self.forum_store.saved_carry_enabled(&row.latest)?;
        let mut item = Self::nearby_saved_projection(row, enabled);
        if item.markdown
            && let Some(body) = item.body.as_deref()
        {
            item.images = self.nearby_entry_images(body)?;
        }
        Ok(Some(item))
    }

    fn nearby_saved_projection(
        row: super::forum_store::favorites::SavedPost,
        enabled: bool,
    ) -> NearbyFavorite {
        let markdown = row
            .saved
            .as_ref()
            .zip(row.body.as_deref())
            .is_some_and(|(s, b)| mesh_talk_protocol::forum::is_signed_markdown(s, b));
        let withdrawn = row.latest.withdrawn;
        let saved_digest = row.saved.as_ref().map(|s| hex::encode(s.digest));
        let saved_revision = row.saved.as_ref().map(|s| s.revision);
        let current = row
            .saved
            .as_ref()
            .is_some_and(|s| s.digest == row.latest.digest && s.revision == row.latest.revision);
        let summary = if withdrawn {
            row.saved.unwrap_or(row.latest)
        } else {
            row.latest
        };
        let mut post = NearbyPost::from(ForumEntry {
            carry_ticket: None,
            carrier: None,
            carry: enabled.then_some(true),
            markdown,
            summary,
            owned: false,
            body_revision: saved_revision,
            body: None,
        });
        post.device = row.device;
        NearbyFavorite {
            note: row.note,
            current,
            markdown,
            images: Vec::new(),
            post,
            withdrawn,
            saved_revision,
            saved_digest,
            body: row.body,
        }
    }

    pub async fn refresh_nearby_favorites_for(
        self: &std::sync::Arc<Self>,
        device: &str,
    ) -> Result<(), NodeError> {
        self.forum_reader()
            .ok_or_else(|| NodeError::Authorization("Forum unavailable".into()))?
            .refresh_favorites(device)
            .await
    }

    pub(super) async fn read_favorites(&self, device: &str) -> Result<(), NodeError> {
        let certificate = {
            let roster = self.roster.lock().expect("roster lock");
            roster
                .get(device)
                .and_then(|p| roster.announcement(&p.public))
                .and_then(|a| a.account_cert.clone())
        };
        if let Some(cert) = certificate {
            let author = cert.account_id();
            for id in self
                .forum_store
                .incomplete_saved(&cert.account_ed25519_pub)?
            {
                self.fetch_forum_body_for(device, id, Some(&author), true)
                    .await?;
            }
        }
        Ok(())
    }
}

impl Node {
    pub fn nearby_conflicts(&self, id: [u8; 16]) -> Result<Vec<super::NearbyConflict>, NodeError> {
        Ok(self.forum_store.conflicts(id)?)
    }
    pub fn nearby_conflict_images(
        &self,
        id: [u8; 16],
        head: &str,
    ) -> Result<Vec<String>, NodeError> {
        let conflict = self
            .nearby_conflicts(id)?
            .into_iter()
            .find(|c| c.head == head)
            .ok_or(NodeError::RequestConflict)?;
        if conflict.markdown {
            self.nearby_entry_images(&conflict.body)
        } else {
            Ok(Vec::new())
        }
    }
    pub fn nearby_resolve(
        &self,
        id: [u8; 16],
        expected_heads: Vec<String>,
        body: &str,
    ) -> Result<(), NodeError> {
        self.nearby_resolve_content(id, expected_heads, body, false)
    }
    pub fn nearby_resolve_content(
        &self,
        id: [u8; 16],
        expected_heads: Vec<String>,
        body: &str,
        markdown: bool,
    ) -> Result<(), NodeError> {
        self.nearby_resolve_with_images(id, expected_heads, body, markdown, &[])
    }

    pub fn nearby_resolve_with_images(
        &self,
        id: [u8; 16],
        expected_heads: Vec<String>,
        body: &str,
        markdown: bool,
        supplied: &[Vec<u8>],
    ) -> Result<(), NodeError> {
        let cert = self.account.certify(&self.identity.public().ed25519_pub);
        let heads = expected_heads
            .into_iter()
            .map(|head| {
                hex::decode(head)
                    .ok()
                    .and_then(|h| h.try_into().ok())
                    .ok_or_else(|| NodeError::InvalidInput("Invalid conflict head".into()))
            })
            .collect::<Result<_, _>>()?;
        self.forum_store
            .resolve(&self.identity, &cert, id, heads, (body, markdown, supplied))?;
        self.note_account_local_change();
        self.note_forum_catalog_change();
        Ok(())
    }
}
