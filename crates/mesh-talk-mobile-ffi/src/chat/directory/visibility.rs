//! A local hide is a directory filter. Removal and reopening are signed
//! personal controls, independent of discovery, admission and contact labels.
use super::*;
use mesh_talk_core::{node::Node, storage::record_log::EncryptedRecordLog};
use serde::{Deserialize, Serialize};

const MAGIC: &[u8; 6] = b"MTHID1";
const MAX_HIDDEN: usize = 4096;
const MANAGED_PAGE: usize = 12;

#[derive(Clone, PartialEq, Serialize, Deserialize)]
struct Hidden {
    owner: String,
    device: String,
    ids: BTreeSet<String>,
}

#[derive(Default)]
pub(super) struct Visibility {
    local: Option<Hidden>,
    revision: Option<u64>,
    removed: BTreeSet<String>,
}

#[derive(Clone, uniffi::Record)]
pub struct ContactReview {
    pub owner: String,
    pub device: String,
    pub account_id: String,
    pub history_revision: u64,
    pub latest_id: Option<String>,
}

#[derive(uniffi::Enum)]
pub enum ContactChange {
    Hide,
    Delete,
    DeleteAndClear,
}

#[derive(Clone, uniffi::Record)]
pub struct ManagedContact {
    pub owner: String,
    pub device: String,
    pub account_id: String,
    pub name: String,
    pub deleted: bool,
    pub revision: u64,
}

#[derive(uniffi::Record)]
pub struct ManagedContacts {
    pub rows: Vec<ManagedContact>,
    pub start: u32,
    pub total: u32,
    pub previous: Option<u32>,
    pub next: Option<u32>,
}

fn check_owner(node: &Node, owner: &str, device: &str, id: &str) -> Result<()> {
    key(id)?;
    if id == owner {
        return Err(MobileError::InvalidInput);
    }
    if node.account_id() != owner || node.user_id() != device {
        return Err(MobileError::Conflict);
    }
    Ok(())
}

fn deleted(node: &Node, id: &str) -> bool {
    let state = node.conversation_personal_state(&DocumentConversation::Account(id.into()));
    state.known && state.hidden && state.local_cleanup_complete
}

impl Visibility {
    fn local(&self) -> &Hidden {
        self.local.as_ref().expect("contact visibility loaded")
    }

    pub(super) fn excludes(&self, id: &str) -> bool {
        self.local().ids.contains(id) || self.removed.contains(id)
    }
}

impl State {
    fn hidden_path(&self) -> std::path::PathBuf {
        self.profile.directory.join(format!(
            "hidden-{}-{}.log",
            self.node.account_id(),
            self.node.user_id()
        ))
    }

    pub(super) fn load_visibility(&mut self) -> Result<()> {
        if self.contacts.visibility.local.is_none() {
            let path = self.hidden_path();
            let mut hidden = Hidden {
                owner: self.node.account_id(),
                device: self.node.user_id(),
                ids: BTreeSet::new(),
            };
            if path.try_exists().map_err(unavailable)? {
                let (_, mut rows) =
                    EncryptedRecordLog::<Hidden>::open(&path, &self.password, MAGIC)
                        .map_err(unavailable)?;
                let saved = rows.pop().ok_or(MobileError::Unavailable)?;
                if !rows.is_empty()
                    || saved.owner != hidden.owner
                    || saved.device != hidden.device
                    || saved.ids.len() > MAX_HIDDEN
                    || saved
                        .ids
                        .iter()
                        .any(|id| *id == hidden.owner || key(id).is_err())
                {
                    return Err(MobileError::Unavailable);
                }
                hidden = saved;
            }
            self.contacts.visibility.local = Some(hidden);
        }
        // Read the clock before consulting Core's authenticated in-memory
        // index. A concurrent apply invalidates this view on the next wake.
        let revision = *self.node.subscribe_account_documents().borrow();
        let visible = &mut self.contacts.visibility;
        if visible.revision != Some(revision) {
            visible.removed = self
                .node
                .personal_account_ids()
                .into_iter()
                .filter(|id| deleted(&self.node, id))
                .collect();
            visible.revision = Some(revision);
        }
        Ok(())
    }

    pub(in crate::chat) fn contact_excluded(&mut self, id: &str) -> Result<bool> {
        self.load_visibility()?;
        Ok(self.contacts.visibility.excludes(id))
    }

    fn set_hidden(&mut self, id: &str, hidden: bool) -> Result<()> {
        let mut next = self.contacts.visibility.local().clone();
        if hidden {
            if next.ids.len() >= MAX_HIDDEN {
                return Err(MobileError::Unavailable);
            }
            next.ids.insert(id.into());
        } else if !next.ids.remove(id) {
            return Err(MobileError::Conflict);
        }
        crate::chat::snapshot::publish(&self.hidden_path(), &self.password, MAGIC, &next)?;
        self.contacts.visibility.local = Some(next);
        Ok(())
    }

    fn contact_review(&mut self, review: &ContactReview) -> Result<()> {
        let id = &review.account_id;
        check_owner(&self.node, &review.owner, &review.device, id)?;
        if self.contact_excluded(id)? || !self.listed_contact(id)? {
            return Err(MobileError::Conflict);
        }
        if self.recover_text(id)?.is_some() || self.transfer.upgrade().is_some() {
            return Err(MobileError::Busy);
        }
        let expected = review
            .latest_id
            .as_deref()
            .map(decode)
            .transpose()?
            .map(EventId::new);
        if self
            .node
            .account_history(id, 1)
            .map_err(unavailable)?
            .last()
            .map(|m| m.id)
            != expected
            || self.node.account_history_revision() != review.history_revision
        {
            return Err(MobileError::Conflict);
        }
        Ok(())
    }
}

#[uniffi::export]
impl MobileSession {
    pub fn change_contact(&self, review: ContactReview, action: ContactChange) -> Result<()> {
        self.access(|s, _| {
            s.contact_review(&review)?;
            let id = &review.account_id;
            match action {
                ContactChange::Hide => s.set_hidden(id, true),
                ContactChange::Delete | ContactChange::DeleteAndClear => {
                    s.invalidate_chat_history();
                    // The session gate already holds this exact profile. No
                    // reentry from the synchronous authorization callback.
                    s.node
                        .delete_account_contact_if(
                            &review.owner,
                            id,
                            matches!(action, ContactChange::DeleteAndClear),
                            |commit| commit(),
                        )
                        .map_err(unavailable)
                }
            }
        })
    }

    pub fn managed_contacts(&self, deleted: bool, start: u32) -> Result<ManagedContacts> {
        self.access(|s, _| {
            s.load_visibility()?;
            s.contacts.labels.refresh(&s.node);
            let nearby = s.nearby()?;
            let view = &s.contacts.visibility;
            let local = view.local();
            let ids = if deleted { &view.removed } else { &local.ids };
            let total = ids.len();
            let start = if (start as usize) < total { start } else { 0 };
            let mut rows = Vec::with_capacity(MANAGED_PAGE);
            let none = BTreeSet::new();
            for id in ids.iter().skip(start as usize).take(MANAGED_PAGE) {
                rows.push(ManagedContact {
                    owner: local.owner.clone(),
                    device: local.device.clone(),
                    account_id: id.clone(),
                    name: s.person(id, &local.owner, &nearby, &none, true)?.name,
                    deleted,
                    revision: view.revision.expect("visibility loaded"),
                });
            }
            let end = start + rows.len() as u32;
            Ok(ManagedContacts {
                rows,
                start,
                total: total as u32,
                previous: (start > 0).then(|| start.saturating_sub(MANAGED_PAGE as u32)),
                next: ((end as usize) < total).then_some(end),
            })
        })
    }

    pub fn restore_contact(&self, row: ManagedContact) -> Result<()> {
        self.access(|s, _| {
            let id = &row.account_id;
            check_owner(&s.node, &row.owner, &row.device, id)?;
            s.load_visibility()?;
            if !row.deleted {
                return s.set_hidden(id, false);
            }
            if s.contacts.visibility.revision != Some(row.revision) || !deleted(&s.node, id) {
                return Err(MobileError::Conflict);
            }
            s.node
                .reopen_account_conversation_if(&row.owner, id, |commit| commit())
                .map_err(unavailable)
        })
    }
}
