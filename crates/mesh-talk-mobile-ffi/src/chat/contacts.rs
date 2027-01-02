//! Contact presentation stays separate from discovery, message admission and
//! the saved-message collection. Only the selected account owns these edits.
use super::*;
use crate::MobileSession;
use mesh_talk_app::ContactPreference;
use mesh_talk_core::node::{AccountPreference, Node, SyncCategory};

const CATEGORY: SyncCategory = SyncCategory::Contacts;

/// Read-only fields from Core. Nicknames and profile editing tokens stay
/// outside the public card, which is requested only for the opened account.
#[derive(Debug, PartialEq, Eq, uniffi::Record)]
pub struct ContactProfile {
    pub account_id: String,
    pub display_name: Option<String>,
    pub bio: String,
    pub avatar: Option<String>,
}

#[derive(Debug, Default, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ContactLabel {
    pub pinned: bool,
    pub alias: Option<String>,
    pub revision: u64,
    pub device_id: String,
}

impl ContactLabel {
    fn read(record: &AccountPreference) -> Option<Self> {
        let pref = ContactPreference::from_linked(record.value.as_deref())?;
        Some(Self {
            pinned: pref.pinned,
            alias: pref.custom_alias,
            revision: record.revision,
            device_id: record.device_id.clone(),
        })
    }
}

#[derive(Default)]
pub(super) struct Labels {
    revision: Option<u64>,
    indexed: BTreeMap<String, Option<ContactLabel>>,
}

impl Labels {
    pub(super) fn refresh(&mut self, node: &Node) {
        if let Some((rev, rows)) = node.account_preferences_since(CATEGORY, self.revision) {
            self.indexed = rows
                .iter()
                .filter_map(|row| {
                    let id = row.key.strip_prefix("favorite:")?;
                    key(id).ok()?;
                    Some((id.to_owned(), ContactLabel::read(row)))
                })
                .collect();
            self.revision = Some(rev);
        }
    }

    pub(super) fn get(&self, id: &str) -> Option<ContactLabel> {
        self.indexed
            .get(id)
            .cloned()
            .unwrap_or_else(|| Some(ContactLabel::default()))
    }

    pub(super) fn pinned(&self, id: &str) -> bool {
        self.indexed
            .get(id)
            .is_some_and(|v| v.as_ref().is_some_and(|row| row.pinned))
    }
}

#[uniffi::export]
impl MobileSession {
    pub fn contact_profile(&self, account_id: String) -> Result<ContactProfile> {
        key(&account_id)?;
        self.access(|s, _| {
            if account_id != s.node.account_id() && !s.listed_contact(&account_id)? {
                return Err(MobileError::Unavailable);
            }
            let profile = s.node.account_profile(&account_id).map_err(unavailable)?;
            let (display_name, bio, avatar) = match profile {
                Some(profile) => (Some(profile.display_name), profile.bio, profile.avatar),
                None => {
                    let legacy = s.node.current_profile(&account_id).map_err(unavailable)?;
                    (None, String::new(), legacy.and_then(|p| p.avatar))
                }
            };
            Ok(ContactProfile {
                account_id,
                display_name,
                bio,
                avatar: crate::edit_profile::avatar_url(avatar),
            })
        })
    }

    pub fn edit_contact(
        &self,
        account_id: String,
        expected: ContactLabel,
        pinned: bool,
        alias: String,
    ) -> Result<()> {
        key(&account_id)?;
        if !ContactPreference::valid_alias(&alias) || alias.chars().any(char::is_control) {
            return Err(MobileError::InvalidInput);
        }
        self.access(|s, _| {
            if account_id == s.node.account_id() || !s.listed_contact(&account_id)? {
                return Err(MobileError::Unavailable);
            }
            let key = format!("favorite:{account_id}");
            let current = s.node.account_preference(CATEGORY, &key);
            let previous = match current.as_ref() {
                Some(row) => ContactLabel::read(row).ok_or(MobileError::Unavailable)?,
                None => ContactLabel::default(),
            };
            if previous != expected {
                return Err(MobileError::Conflict);
            }
            let mut next = ContactPreference::from_linked(
                current.as_ref().and_then(|row| row.value.as_deref()),
            )
            .ok_or(MobileError::Unavailable)?;
            next.pinned = pinned;
            next.custom_alias = ContactPreference::normalize_alias(Some(alias));
            if next.pinned == previous.pinned && next.custom_alias == previous.alias {
                return Ok(());
            }
            let value = (!next.is_empty())
                .then(|| serde_json::to_string(&next))
                .transpose()
                .map_err(unavailable)?;
            let version = current
                .as_ref()
                .map(|row| (row.revision, row.device_id.as_str()));
            s.node
                .replace_account_preference(CATEGORY, key, version, value)
                .map_err(unavailable)?
                .ok_or(MobileError::Conflict)?;
            Ok(())
        })
    }
}
