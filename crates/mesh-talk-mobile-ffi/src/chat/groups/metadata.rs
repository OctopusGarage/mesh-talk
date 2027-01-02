//! Project Core's accepted, owner-published information only for the
//! selected group. Covers and announcements have independent revisions.
use super::*;
use mesh_talk_core::node::{ChannelMetadataDispatch, ChannelMetadataValue};

#[derive(Clone, Copy, uniffi::Enum)]
pub enum GroupField {
    Cover,
    Announcement,
}

#[derive(uniffi::Record)]
pub struct GroupMetadataValue {
    pub revision: String,
    pub content: Option<String>,
    pub author: String,
    pub authored_at: u64,
}

impl From<ChannelMetadataValue> for GroupMetadataValue {
    fn from(value: ChannelMetadataValue) -> Self {
        Self {
            revision: value.revision,
            content: value.content,
            author: value.author,
            authored_at: value.authored_at,
        }
    }
}

// Cards describe prior changes. Only the current revision may provide text,
// including after a clear or while waiting for its decryption key.
#[derive(uniffi::Record)]
pub struct AnnouncementChange {
    pub revision: String,
    pub authored_at: u64,
    pub removed: bool,
}

#[derive(uniffi::Record)]
pub struct GroupMetadata {
    pub group: String,
    pub account_id: String,
    pub device_id: String,
    pub can_edit: bool,
    pub query_pending: bool,
    pub cover: Option<GroupMetadataValue>,
    pub cover_pending: bool,
    pub announcement: Option<GroupMetadataValue>,
    pub announcement_pending: bool,
    pub announcement_history: Vec<AnnouncementChange>,
}

#[derive(uniffi::Record)]
pub struct GroupUpdate {
    pub group: String,
    pub account_id: String,
    pub device_id: String,
    pub field: GroupField,
    pub expected_revision: Option<String>,
    pub content: Option<String>,
}

impl State {
    fn metadata_group(&self, group: &str) -> Result<ConversationId> {
        let id = self.active_group(group)?;
        if self.temporary_window(id)?.is_some() {
            return Err(MobileError::Unavailable);
        }
        Ok(id)
    }
}

#[uniffi::export]
impl MobileSession {
    pub fn group_metadata(&self, group: String) -> Result<GroupMetadata> {
        self.access(|s, _| {
            let id = s.metadata_group(&group)?;
            let data = s.node.channel_metadata(id).map_err(unavailable)?;
            Ok(GroupMetadata {
                group,
                account_id: s.node.account_id(),
                device_id: s.node.user_id(),
                can_edit: !data.query_pending
                    && s.node.channel_can_manage(id).map_err(unavailable)?,
                query_pending: data.query_pending,
                cover: data.cover.map(Into::into),
                cover_pending: data.cover_pending,
                announcement: data.announcement.map(Into::into),
                announcement_pending: data.announcement_pending,
                announcement_history: data
                    .announcement_history
                    .into_iter()
                    .map(|value| AnnouncementChange {
                        revision: value.revision,
                        authored_at: value.authored_at,
                        removed: value.content.is_none(),
                    })
                    .collect(),
            })
        })
    }

    pub fn publish_group_update(&self, update: GroupUpdate) -> Result<()> {
        self.access(|s, runtime| {
            if update.account_id != s.node.account_id() || update.device_id != s.node.user_id() {
                return Err(MobileError::Conflict);
            }
            let id = s.metadata_group(&update.group)?;
            let expected = update
                .expected_revision
                .as_deref()
                .map(decode)
                .transpose()?
                .map(EventId::new);
            let content = update.content.as_deref();
            s.accept_control(
                runtime,
                |node| {
                    // The exact profile is held by access(). Core checks current
                    // owner, membership, field version and content at admission.
                    match update.field {
                        GroupField::Cover => {
                            node.accept_channel_cover_if(id, content, expected, |commit| commit())
                        }
                        GroupField::Announcement => {
                            node.accept_channel_announcement_if(id, content, expected, |commit| {
                                commit()
                            })
                        }
                    }
                    .map_err(|e| match e {
                        NodeError::InvalidInput(_) => MobileError::InvalidInput,
                        NodeError::RequestConflict => MobileError::Conflict,
                        _ => MobileError::Unavailable,
                    })
                },
                ChannelMetadataDispatch::flush,
            )
        })
    }
}
