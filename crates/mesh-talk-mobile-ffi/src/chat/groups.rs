//! Account group permissions and execution routes are independent. Android
//! never chooses a signing device, sends a device-only control or promotes
//! an invitation to membership on the strength of a local tap.
use super::*;
use crate::MobileSession;
use mesh_talk_core::{
    eventlog::ConversationId,
    node::{AccountGroupExecution, AccountGroupRole, ChannelSummary},
};

mod creation;
mod metadata;
mod operations;
mod temporary;
pub use creation::MobileGroupCreation;
pub use metadata::{
    AnnouncementChange, GroupField, GroupMetadata, GroupMetadataValue, GroupUpdate,
};
pub use operations::{GroupAction, GroupStatus, OperationState};
pub use temporary::{TemporaryRule, TemporaryWindow};

const PAGE: usize = 32;

#[derive(Debug, Copy, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum GroupRole {
    Invited,
    Member,
    Owner,
    Left,
    Dissolved,
    Unknown,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum GroupRoute {
    Local,
    LinkedDevice,
    Waiting,
    Upgrade,
    Reconciling,
}

#[derive(uniffi::Record)]
pub struct GroupInfo {
    pub id: String,
    pub name: String,
    pub role: GroupRole,
    pub route: GroupRoute,
    pub unread: u32,
    pub muted: bool,
    pub attention: u32,
    pub first_unread: Option<String>,
    pub temporary: Option<TemporaryWindow>,
}

#[derive(uniffi::Record)]
pub struct GroupPage {
    pub items: Vec<GroupInfo>,
    pub next: Option<String>,
}

fn title(name: &str) -> Result<String> {
    let name = name.trim();
    if name.is_empty() || name.len() > 16 * 1024 {
        return Err(MobileError::InvalidInput);
    }
    Ok(name.to_owned())
}

pub(super) fn channel(group: &str) -> Result<ConversationId> {
    if group.bytes().any(|b| b.is_ascii_uppercase()) {
        return Err(MobileError::InvalidInput);
    }
    Ok(ConversationId::new(decode(group)?))
}

fn draft_key(group: &str) -> AccountDocumentKey {
    AccountDocumentKey::Draft {
        conversation: DocumentConversation::Channel(group.into()),
    }
}

impl State {
    fn group_access(&self, id: ConversationId) -> Result<Option<(GroupRole, GroupRoute)>> {
        let personal = self
            .node
            .conversation_personal_state(&DocumentConversation::Channel(hex::encode(
                id.as_bytes(),
            )));
        if (personal.hidden && personal.local_cleanup_complete)
            || self
                .temporary_window(id)?
                .is_some_and(|window| window.remaining_ms == 0)
        {
            return Ok(None);
        }
        // A control batch can advance between the directory read and
        // projection. Keep unrelated rows available, but reveal neither this
        // name nor its history or actions until current ownership is known.
        match self.node.channel_previous_account(id) {
            Ok(Some(_)) => return Ok(None),
            Err(mesh_talk_core::eventlog::LogError::StaleCursor) => {
                return Ok(Some((GroupRole::Unknown, GroupRoute::Reconciling)));
            }
            Err(_) => return Err(MobileError::Unavailable),
            Ok(None) => {}
        }
        let access = match self.node.listed_account_group_access(id) {
            Ok(Some(access)) if access.account_id == self.node.account_id() => access,
            Ok(_) => return Ok(None),
            Err(_) => return Ok(Some((GroupRole::Unknown, GroupRoute::Reconciling))),
        };
        let role = match access.role {
            AccountGroupRole::Invited => GroupRole::Invited,
            AccountGroupRole::Owner => GroupRole::Owner,
            AccountGroupRole::Member => GroupRole::Member,
            AccountGroupRole::Left => GroupRole::Left,
            AccountGroupRole::Dissolved => GroupRole::Dissolved,
            AccountGroupRole::Unknown => GroupRole::Unknown,
        };
        let route = match access.execution {
            AccountGroupExecution::Local => GroupRoute::Local,
            AccountGroupExecution::ViaDevice(_) => GroupRoute::LinkedDevice,
            AccountGroupExecution::RequiresUpgrade => GroupRoute::Upgrade,
            AccountGroupExecution::WaitingForDevice => GroupRoute::Waiting,
            AccountGroupExecution::Reconciling => GroupRoute::Reconciling,
        };
        Ok(Some((role, route)))
    }

    fn group_role(&self, id: ConversationId) -> Result<GroupRole> {
        self.group_access(id)?
            .map(|(role, _)| role)
            .ok_or(MobileError::Unavailable)
    }

    pub(super) fn active_group(&self, group: &str) -> Result<ConversationId> {
        let id = channel(group)?;
        if !matches!(self.group_role(id)?, GroupRole::Member | GroupRole::Owner) {
            return Err(MobileError::Unavailable);
        }
        Ok(id)
    }

    pub(super) fn readable_group(&self, group: &str) -> Result<ConversationId> {
        let id = channel(group)?;
        if matches!(
            self.group_role(id)?,
            GroupRole::Invited | GroupRole::Unknown
        ) {
            return Err(MobileError::Unavailable);
        }
        Ok(id)
    }

    fn group_row(&self, row: ChannelSummary) -> Result<Option<GroupInfo>> {
        let temporary = self.temporary_window(row.id)?;
        Ok(self.group_access(row.id)?.map(|(role, route)| {
            let id = hex::encode(row.id.as_bytes());
            let (unread, first_unread) = match role {
                GroupRole::Unknown | GroupRole::Invited => (0, None),
                _ => self.read_summary(&id),
            };
            let (muted, attention) = self.group_attention(&id, unread);
            GroupInfo {
                id,
                muted,
                attention,
                role,
                route,
                unread,
                first_unread,
                temporary,
                name: if role == GroupRole::Unknown {
                    String::new()
                } else {
                    row.name
                },
            }
        }))
    }
}

#[derive(uniffi::Record)]
pub struct GroupMember {
    pub account_id: String,
    pub name: Option<String>,
    pub owner: bool,
    pub self_account: bool,
}

#[uniffi::export]
impl MobileSession {
    pub fn group_candidates(&self, first: Option<String>) -> Result<Inbox> {
        self.access(|s, _| s.people(true, first, None))
    }

    /// A device without a verified account binding is never an account target.
    pub fn group_members(&self, group: String) -> Result<Vec<GroupMember>> {
        self.access(|s, _| {
            let id = s.active_group(&group)?;
            let owner = s.node.channel_owner_account_id(id).or_else(|| {
                s.node
                    .channel_shared_reference(id)
                    .and_then(|r| r.owner_account_id.clone())
            });
            let me = s.node.account_id();
            let (bound, _) = s
                .node
                .channel_member_account_sets(id)
                .map_err(unavailable)?;
            if bound.len() > 256 {
                return Err(MobileError::Unavailable);
            }
            Ok(bound
                .into_iter()
                .map(|account| GroupMember {
                    name: s.node.account_display_name(&account).ok().flatten(),
                    owner: owner.as_ref() == Some(&account),
                    self_account: account == me,
                    account_id: account,
                })
                .collect())
        })
    }

    pub fn groups(&self, after: Option<String>) -> Result<GroupPage> {
        let cursor = after.as_deref().map(channel).transpose()?;
        self.access(|s, _| {
            s.load_reads()?;
            let mut rows = s.node.list_channels().map_err(unavailable)?;
            rows.sort_unstable_by_key(|row| *row.id.as_bytes());
            let mut items = Vec::new();
            for row in rows {
                if cursor.is_some_and(|id| row.id.as_bytes() <= id.as_bytes()) {
                    continue;
                }
                if let Some(group) = s.group_row(row)? {
                    items.push(group);
                    if items.len() > PAGE {
                        items.pop();
                        return Ok(GroupPage {
                            next: items.last().map(|g| g.id.clone()),
                            items,
                        });
                    }
                }
            }
            Ok(GroupPage { items, next: None })
        })
    }

    pub fn group_info(&self, group: String) -> Result<GroupInfo> {
        let id = channel(&group)?;
        self.access(|s, _| {
            if s.temporary_window(id)?.is_some_and(|t| t.remaining_ms == 0) {
                return Err(MobileError::ChatEnded);
            }
            s.load_reads()?;
            let summary = s
                .node
                .list_channels()
                .map_err(unavailable)?
                .into_iter()
                .find(|row| row.id == id)
                .ok_or(MobileError::Unavailable)?;
            s.group_row(summary)?.ok_or(MobileError::Unavailable)
        })
    }

    /// The running participant owns recovery while connected. An offline
    /// selection can advance only an unresolved, locally visible group.
    pub fn advance_offline_group(&self, group: String) -> Result<bool> {
        let id = channel(&group)?;
        self.access(|s, _| {
            if s.lan.is_some()
                || !matches!(
                    s.group_access(id)?,
                    Some((GroupRole::Unknown, GroupRoute::Reconciling))
                )
            {
                return Ok(false);
            }
            s.node
                .advance_selected_group_membership(id)
                .map_err(unavailable)
        })
    }

    pub fn group_history(&self, group: String, anchor: Option<String>) -> Result<MessageWindow> {
        self.access(|s, _| {
            let id = s.readable_group(&group)?;
            s.read_window(MessageDestination::Channel(id), anchor)
        })
    }

    pub fn group_draft(&self, group: String) -> Result<Draft> {
        self.access(|s, _| {
            let id = s.active_group(&group)?;
            if s.temporary_window(id)?.is_some() {
                return Ok(Draft::default());
            }
            s.open_draft(&group, draft_key(&group), MessageDestination::Channel(id))
        })
    }

    pub fn save_group_draft(
        &self,
        group: String,
        text: String,
        reply_to: Option<String>,
    ) -> Result<()> {
        channel(&group)?;
        self.save_composer(group, text, reply_to, None)
    }

    pub fn save_composer(
        &self,
        source: String,
        text: String,
        reply_to: Option<String>,
        protection: Option<Protection>,
    ) -> Result<()> {
        self.access(|s, _| {
            let key = if source.len() == 32 {
                key(&source)?
            } else {
                let id = s.active_group(&source)?;
                if s.temporary_window(id)?.is_some() {
                    return Err(MobileError::Unavailable);
                }
                draft_key(&source)
            };
            s.save_conversation_draft(&source, key, text, reply_to, protection)
        })
    }
}
