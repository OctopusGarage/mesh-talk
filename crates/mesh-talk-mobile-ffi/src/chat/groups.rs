//! Account group permissions and execution routes are independent. Android
//! never chooses a signing device, sends a device-only control or promotes
//! an invitation to membership on the strength of a local tap.
use super::*;
use crate::MobileSession;
use mesh_talk_core::{
    eventlog::ConversationId,
    node::{AccountGroupExecution, AccountGroupRole, ChannelSummary, GroupInventoryMember},
};
use std::collections::BTreeSet;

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

fn shared_member_labels(
    members: &[GroupInventoryMember],
    complete: bool,
) -> Result<BTreeSet<String>> {
    if !complete {
        return Err(MobileError::Unavailable);
    }
    Ok(members
        .iter()
        .filter(|m| !m.pending && !m.post_office)
        .filter_map(|m| m.account_id.clone())
        .collect())
}

fn validate_member_accounts(bound: &BTreeSet<String>, me: &str, owner: Option<&str>) -> Result<()> {
    if bound.len() > 256 || !bound.contains(me) || owner.is_some_and(|id| !bound.contains(id)) {
        return Err(MobileError::Unavailable);
    }
    Ok(())
}

#[uniffi::export]
impl MobileSession {
    pub fn group_candidates(&self, first: Option<String>) -> Result<Inbox> {
        self.access(|s, _| s.people(true, first, None))
    }

    /// Display only. A sibling's directory never confers membership or signing authority.
    pub fn group_members(&self, group: String) -> Result<Vec<GroupMember>> {
        self.access(|s, _| {
            let id = s.active_group(&group)?;
            let me = s.node.account_id();
            // A linked participant can have account authority without a local
            // device roster. Keep the owner and labels from the same source.
            let (owner, bound) = if let Some(reference) = s.node.channel_shared_reference(id) {
                let labels = shared_member_labels(
                    &reference.members,
                    reference.members_complete && !reference.dissolved,
                )?;
                (reference.owner_account_id, labels)
            } else {
                let (accounts, _) = s
                    .node
                    .channel_member_account_sets(id)
                    .map_err(unavailable)?;
                (s.node.channel_owner_account_id(id), accounts)
            };
            validate_member_accounts(&bound, &me, owner.as_deref())?;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_complete_sibling_directory_displays_each_accepted_account_once() {
        use mesh_talk_core::identity::device::DeviceIdentity;
        let label = |account: Option<&str>, pending, post_office| GroupInventoryMember {
            public: DeviceIdentity::generate().public(),
            account_id: account.map(str::to_owned),
            name: None,
            pending,
            post_office,
        };
        let members = [
            label(Some("owner"), false, false),
            label(Some("owner"), false, false),
            label(Some("pending"), true, false),
            label(Some("office"), false, true),
            label(None, false, false),
        ];
        assert!(shared_member_labels(&members, false).is_err());
        assert_eq!(
            shared_member_labels(&members, true).unwrap(),
            BTreeSet::from(["owner".to_owned()])
        );
    }

    #[test]
    fn incomplete_active_rosters_are_unavailable_instead_of_empty() {
        let mut accounts = BTreeSet::new();
        let check = |ids: &BTreeSet<String>| validate_member_accounts(ids, "me", Some("owner"));
        assert!(matches!(check(&accounts), Err(MobileError::Unavailable)));
        accounts.insert("owner".to_owned());
        assert!(matches!(check(&accounts), Err(MobileError::Unavailable)));
        accounts.clear();
        accounts.insert("me".to_owned());
        assert!(matches!(check(&accounts), Err(MobileError::Unavailable)));
        validate_member_accounts(&accounts, "me", None).unwrap();
        validate_member_accounts(&accounts, "me", Some("me")).unwrap();
        accounts.insert("owner".to_owned());
        check(&accounts).unwrap();
        accounts.extend((0..255).map(|i| i.to_string()));
        assert!(matches!(check(&accounts), Err(MobileError::Unavailable)));
    }
}
