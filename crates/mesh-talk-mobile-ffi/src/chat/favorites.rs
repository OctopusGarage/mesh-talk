//! Thin access to Core's saved snapshots. Saving never accepts a caller-supplied body.
use super::*;
use crate::MobileSession;
use mesh_talk_core::node::{FavoriteMetadata, FavoriteSource};
use std::collections::HashMap;

#[derive(Clone, uniffi::Record)]
pub struct FavoriteVersion {
    pub id: String,
    pub revision: u64,
    pub device_id: String,
}

#[derive(uniffi::Record)]
pub struct FavoriteLine {
    pub message_id: String,
    pub sender: String,
    pub text: String,
    pub unavailable: bool,
}

#[derive(uniffi::Record)]
pub struct FavoriteCard {
    pub version: FavoriteVersion,
    pub title: String,
    pub description: String,
    pub notes: HashMap<String, String>,
    pub source_label: String,
    pub messages: Vec<FavoriteLine>,
}

#[derive(uniffi::Record)]
pub struct FavoritePage {
    pub items: Vec<FavoriteCard>,
    pub more: bool,
    pub refresh_after_ms: Option<u64>,
}

#[uniffi::export]
impl MobileSession {
    pub fn favorite_text(&self, account_id: String, message_id: String) -> Result<()> {
        self.favorite_messages(account_id, Some(message_id.clone()), vec![message_id])
    }

    pub fn favorite_messages(
        &self,
        account_id: String,
        anchor: Option<String>,
        message_ids: Vec<String>,
    ) -> Result<()> {
        key(&account_id)?;
        self.capture_favorites(account_id, false, anchor, message_ids)
    }

    pub fn favorite_group_messages(
        &self,
        group: String,
        anchor: Option<String>,
        message_ids: Vec<String>,
    ) -> Result<()> {
        self.capture_favorites(group, true, anchor, message_ids)
    }

    pub fn favorites(&self, query: String, offset: u32) -> Result<FavoritePage> {
        self.access(|s, _| {
            let page = s
                .node
                .list_message_favorites(&query, offset as usize, 16)
                .map_err(unavailable)?;
            let now = s.node.expiry_now();
            let mut next = None;
            let items = page
                .items
                .into_iter()
                .map(|saved| {
                    let messages = saved
                        .messages
                        .into_iter()
                        .map(|message| {
                            if let Some(deadline) = message.expires_at_ms.filter(|end| *end > now) {
                                next = Some(deadline.min(next.unwrap_or(deadline)));
                            }
                            let unavailable = message.file.is_some()
                                || message.text.len() > MAX_TEXT
                                || message
                                    .expires_at_ms
                                    .is_some_and(|deadline| deadline <= now);
                            FavoriteLine {
                                message_id: message.id,
                                sender: message.sender_name,
                                text: if unavailable {
                                    String::new()
                                } else {
                                    message.text
                                },
                                unavailable,
                            }
                        })
                        .collect();
                    FavoriteCard {
                        version: FavoriteVersion {
                            id: saved.id,
                            revision: saved.revision,
                            device_id: saved.device_id,
                        },
                        title: saved.metadata.title,
                        description: saved.metadata.description,
                        notes: saved.metadata.notes.into_iter().collect(),
                        source_label: saved.source_label,
                        messages,
                    }
                })
                .collect();
            Ok(FavoritePage {
                items,
                more: page.has_more,
                refresh_after_ms: next.map(|end| end - now),
            })
        })
    }

    pub fn edit_favorite(
        &self,
        version: FavoriteVersion,
        title: String,
        description: String,
        notes: HashMap<String, String>,
    ) -> Result<()> {
        self.access(|s, _| {
            let metadata = FavoriteMetadata {
                title,
                description,
                notes: notes.into_iter().collect(),
            };
            s.node
                .edit_message_favorite_guarded(
                    &version.id,
                    version.revision,
                    &version.device_id,
                    metadata,
                    |commit| commit(),
                )
                .map_err(unavailable)?;
            Ok(())
        })
    }

    pub fn remove_favorite(&self, version: FavoriteVersion) -> Result<()> {
        self.access(|s, _| {
            s.node
                .remove_message_favorite_guarded(
                    &version.id,
                    version.revision,
                    &version.device_id,
                    |commit| commit(),
                )
                .map_err(unavailable)
        })
    }
}

impl MobileSession {
    fn capture_favorites(
        &self,
        target: String,
        is_group: bool,
        anchor: Option<String>,
        message_ids: Vec<String>,
    ) -> Result<()> {
        self.access(|s, _| {
            let source = s.selected_text_source(target, is_group, anchor, message_ids)?;
            s.node
                .save_message_favorite_guarded(source, FavoriteMetadata::default(), |commit| {
                    commit()
                })
                .map_err(unavailable)?;
            Ok(())
        })
    }
}

impl State {
    pub(super) fn selected_text_source(
        &self,
        target: String,
        is_group: bool,
        anchor: Option<String>,
        message_ids: Vec<String>,
    ) -> Result<FavoriteSource> {
        if message_ids.is_empty()
            || message_ids.len() >= mesh_talk_core::node::SearchContext::SIDE_LIMIT * 2
            || message_ids.iter().any(|id| decode(id).is_err())
        {
            return Err(MobileError::InvalidInput);
        }
        // Filter in transcript order, never tap order. Missing, redacted
        // or duplicate IDs reject the entire operation before capture.
        let current = if is_group {
            let channel = self.active_group(&target)?;
            self.read_window(super::MessageDestination::Channel(channel), anchor)?
        } else {
            self.window(target.clone(), anchor)?
        };
        let requested: std::collections::BTreeSet<_> = message_ids.iter().collect();
        let ordered: Vec<_> = current
            .messages
            .into_iter()
            .filter(|message| !message.unavailable && requested.contains(&message.id))
            .map(|message| message.id)
            .collect();
        if ordered.len() != message_ids.len() {
            return Err(MobileError::Unavailable);
        }
        Ok(FavoriteSource {
            kind: if is_group { "channel" } else { "account" }.into(),
            target,
            message_ids: ordered,
        })
    }
}
