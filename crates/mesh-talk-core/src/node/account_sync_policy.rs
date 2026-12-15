//! Device-local choices for which account data this node shares and imports.

use crate::eventlog::LogError;
use crate::storage::record_log::EncryptedRecordLog;
use serde::{Deserialize, Serialize};
use std::path::Path;

const MAGIC: &[u8; 6] = b"MTACPL";

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SyncCategory {
    History,
    Attachments,
    Profile,
    Appearance,
    Contacts,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct DeviceSyncPolicy {
    pub history: bool,
    pub attachments: bool,
    pub profile: bool,
    pub appearance: bool,
    pub contacts: bool,
}

impl Default for DeviceSyncPolicy {
    fn default() -> Self {
        Self {
            history: true,
            attachments: false,
            profile: true,
            appearance: false,
            contacts: false,
        }
    }
}

impl DeviceSyncPolicy {
    pub fn enabled(self, category: SyncCategory) -> bool {
        match category {
            SyncCategory::History => self.history,
            SyncCategory::Attachments => self.attachments,
            SyncCategory::Profile => self.profile,
            SyncCategory::Appearance => self.appearance,
            SyncCategory::Contacts => self.contacts,
        }
    }

    fn set(&mut self, category: SyncCategory, enabled: bool) {
        match category {
            SyncCategory::History => self.history = enabled,
            SyncCategory::Attachments => self.attachments = enabled,
            SyncCategory::Profile => self.profile = enabled,
            SyncCategory::Appearance => self.appearance = enabled,
            SyncCategory::Contacts => self.contacts = enabled,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct DeviceLabel {
    pub label: String,
    pub share_label: bool,
}

impl DeviceLabel {
    pub fn display(&self) -> &str {
        if self.label.is_empty() {
            std::env::consts::OS
        } else {
            &self.label
        }
    }
}

// Preserve the original MTFT01 field order. Only the storage owner merges
// changes so an open editor cannot overwrite an unrelated newer preference.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub(super) struct StoredPreferences {
    label: String,
    share_label: bool,
    pub(super) automatic_mib: Option<u32>,
}
type Requests = std::collections::BTreeSet<[u8; 32]>;
type Stored = (StoredPreferences, Requests);
pub(in crate::node) struct Preferences {
    pub(in crate::node) requests: Requests,
    pub(in crate::node) file: EncryptedRecordLog<Stored>,
    pub(in crate::node) current: StoredPreferences,
}
impl Preferences {
    pub(in crate::node) fn open(path: &Path, password: &str, new: bool) -> Result<Self, LogError> {
        let (mut file, mut rows) = EncryptedRecordLog::open(path, password, b"MTFT01")?;
        let (current, requests) = if let Some(row) = rows.pop() {
            row
        } else {
            let value = StoredPreferences {
                label: String::new(),
                share_label: false,
                automatic_mib: new.then_some(50),
            };
            let value = (value, Requests::new());
            file.append_durable(&value)?;
            value
        };
        Ok(Self {
            file,
            current,
            requests,
        })
    }
}

impl super::Node {
    pub fn device_label(&self) -> DeviceLabel {
        let policy = self.account_sync_policy.lock().unwrap();
        let local = &policy.transfer.current;
        DeviceLabel {
            label: local.label.clone(),
            share_label: local.share_label,
        }
    }

    pub fn set_device_label(
        &self,
        mut value: DeviceLabel,
    ) -> Result<DeviceLabel, super::node::NodeError> {
        if value.label.len() > 128 || value.label.chars().any(char::is_control) {
            return Err(super::node::NodeError::Authorization(
                "invalid device label".into(),
            ));
        }
        value.label = value.label.trim().to_owned();
        let _commit = self.account_sync_commit.lock().unwrap();
        {
            let mut policy = self.account_sync_policy.lock().unwrap();
            let mut next = policy.transfer.current.clone();
            next.label = value.label.clone();
            next.share_label = value.share_label;
            policy.save_local(next)?;
        }
        self.set_device_hostname(Some(value.display()))?;
        self.note_ui_change();
        Ok(value)
    }
    pub fn personal_download_limit(&self) -> Option<u32> {
        self.account_sync_policy
            .lock()
            .unwrap()
            .transfer
            .current
            .automatic_mib
    }
    pub fn set_personal_download_limit(
        &self,
        limit: Option<u32>,
    ) -> Result<(), super::node::NodeError> {
        if limit.is_some_and(|n| n > 1048576) {
            return Err(super::node::NodeError::File(
                "invalid download limit".into(),
            ));
        }
        {
            let _commit = self.account_sync_commit.lock().unwrap();
            let mut policy = self.account_sync_policy.lock().unwrap();
            let mut next = policy.transfer.current.clone();
            if next.automatic_mib == limit {
                return Ok(());
            }
            next.automatic_mib = limit;
            policy.save_local(next)?;
        }
        self.account_sync_notify.notify_one();
        self.note_account_local_change();
        self.note_ui_change();
        Ok(())
    }
}

pub(super) struct DeviceSyncPolicyStore {
    pub(super) transfer: Preferences,
    file: EncryptedRecordLog<DeviceSyncPolicy>,
    current: DeviceSyncPolicy,
    // Process-local invalidation only; persisted rows and wire policy stay unchanged.
    revision: u64,
}

impl DeviceSyncPolicyStore {
    pub(super) fn open(path: &Path, password: &str) -> Result<Self, LogError> {
        let new = !path.try_exists()?;
        let (file, rows) = EncryptedRecordLog::open(path, password, MAGIC)?;
        Ok(Self {
            transfer: Preferences::open(&path.with_extension("transfers"), password, new)?,
            file,
            current: rows.last().copied().unwrap_or_default(),
            revision: 0,
        })
    }

    fn save_local(&mut self, value: StoredPreferences) -> Result<(), LogError> {
        if value != self.transfer.current {
            self.transfer
                .file
                .rewrite(&[(value.clone(), self.transfer.requests.clone())])?;
            if self.transfer.current.automatic_mib != value.automatic_mib {
                self.revision = self.revision.wrapping_add(1);
            }
            self.transfer.current = value;
        }
        Ok(())
    }

    pub(super) fn request_transfer(
        &mut self,
        file: [u8; 32],
        wanted: bool,
    ) -> Result<(), LogError> {
        let mut next = self.transfer.requests.clone();
        if wanted {
            next.insert(file);
        } else {
            next.remove(&file);
        }
        if next != self.transfer.requests {
            self.transfer
                .file
                .rewrite(&[(self.transfer.current.clone(), next.clone())])?;
            self.transfer.requests = next;
        }
        Ok(())
    }

    pub(super) fn current(&self) -> DeviceSyncPolicy {
        self.current
    }

    pub(super) fn revision(&self) -> u64 {
        self.revision
    }

    pub(super) fn set(&mut self, category: SyncCategory, enabled: bool) -> Result<(), LogError> {
        let mut next = self.current;
        next.set(category, enabled);
        if next != self.current {
            self.file.append_durable(&next)?;
            self.current = next;
            self.revision = self.revision.wrapping_add(1);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_successful_policy_changes_invalidate_in_flight_sync() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = DeviceSyncPolicyStore::open(&dir.path().join("policy"), "pw").unwrap();
        let original = store.current();
        let revision = store.revision();
        store.file.fail_appends_for_test(true).unwrap();
        assert!(store.set(SyncCategory::Appearance, true).is_err());
        assert_eq!(store.current(), original);
        assert_eq!(store.revision(), revision);
        store.file.fail_appends_for_test(false).unwrap();
        store.set(SyncCategory::Appearance, false).unwrap();
        assert_eq!(store.revision(), revision, "unchanged category is a no-op");
        store.set(SyncCategory::Appearance, true).unwrap();
        store.set(SyncCategory::Appearance, false).unwrap();
        assert_eq!(store.current(), original);
        assert_ne!(
            store.revision(),
            revision,
            "off/on ABA still invalidates sync"
        );
    }

    #[test]
    fn policy_is_local_and_persists_across_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a.log");
        let b = dir.path().join("b.log");
        let mut first = DeviceSyncPolicyStore::open(&a, "pw").unwrap();
        let second = DeviceSyncPolicyStore::open(&b, "pw").unwrap();
        first.set(SyncCategory::History, false).unwrap();
        assert!(!first.current().history);
        assert!(second.current().history);
        drop(first);
        assert!(
            !DeviceSyncPolicyStore::open(&a, "pw")
                .unwrap()
                .current()
                .history
        );
    }
    #[test]
    fn transfer_choices_and_requests_survive_reopen_without_changing_attachment_consent() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sync.log");
        let mut store = DeviceSyncPolicyStore::open(&path, "pw").unwrap();
        let mut prefs = store.transfer.current.clone();
        assert_eq!(prefs.automatic_mib, Some(50));
        assert!(!prefs.share_label);
        prefs.label = "Desk".into();
        prefs.share_label = true;
        store.save_local(prefs.clone()).unwrap();
        assert_eq!(store.revision(), 0);
        prefs.automatic_mib = Some(10);
        store.save_local(prefs.clone()).unwrap();
        assert_eq!(store.revision(), 1);
        store.request_transfer([7; 32], true).unwrap();
        drop(store);
        let mut reopened = DeviceSyncPolicyStore::open(&path, "pw").unwrap();
        assert_eq!(reopened.transfer.current, prefs);
        assert!(reopened.transfer.requests.contains(&[7; 32]));
        assert!(!reopened.current().attachments);
        reopened.request_transfer([7; 32], false).unwrap();
        drop(reopened);
        assert!(
            DeviceSyncPolicyStore::open(&path, "pw")
                .unwrap()
                .transfer
                .requests
                .is_empty()
        );
    }
}
