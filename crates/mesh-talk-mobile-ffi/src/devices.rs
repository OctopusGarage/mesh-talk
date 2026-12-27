//! Small snapshots for the open device screen. Access and retained content
//! synchronize independently, so a code exchange cannot imply history catch-up.
use super::{MobileError, MobileSession, Result};
use mesh_talk_core::node::{
    AccountAccessSyncFailure, AccountAccessSyncPhase, DeviceLabel, SyncCategory, SyncPhase,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq, uniffi::Enum)]
pub enum SyncOption {
    History,
    Attachments,
    Profile,
    Appearance,
    Contacts,
}

impl From<SyncOption> for SyncCategory {
    fn from(value: SyncOption) -> Self {
        match value {
            SyncOption::History => Self::History,
            SyncOption::Attachments => Self::Attachments,
            SyncOption::Profile => Self::Profile,
            SyncOption::Appearance => Self::Appearance,
            SyncOption::Contacts => Self::Contacts,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, uniffi::Enum)]
pub enum AccessProblem {
    Network,
    Protocol,
    InvalidRecord,
    Denied,
    Storage,
    Timeout,
}

impl From<AccountAccessSyncFailure> for AccessProblem {
    fn from(failure: AccountAccessSyncFailure) -> Self {
        match failure {
            AccountAccessSyncFailure::Connection | AccountAccessSyncFailure::ResponseClosed => {
                Self::Network
            }
            AccountAccessSyncFailure::UnsupportedProtocol => Self::Protocol,
            AccountAccessSyncFailure::InvalidRecord => Self::InvalidRecord,
            AccountAccessSyncFailure::PermissionDenied => Self::Denied,
            AccountAccessSyncFailure::Storage => Self::Storage,
            AccountAccessSyncFailure::Timeout => Self::Timeout,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, uniffi::Enum)]
pub enum SyncProgress {
    Waiting,
    Syncing,
    WaitingForFiles,
    Current,
    Retrying,
    Disabled,
    UpdateRequired,
    Denied,
    Failed,
}

impl From<AccountAccessSyncPhase> for SyncProgress {
    fn from(phase: AccountAccessSyncPhase) -> Self {
        match phase {
            AccountAccessSyncPhase::Synchronizing => Self::Syncing,
            AccountAccessSyncPhase::UpToDate => Self::Current,
            AccountAccessSyncPhase::WaitingForSource => Self::Waiting,
            AccountAccessSyncPhase::RetryScheduled => Self::Retrying,
            AccountAccessSyncPhase::Unsupported => Self::UpdateRequired,
            AccountAccessSyncPhase::PermissionDenied => Self::Denied,
        }
    }
}

impl From<SyncPhase> for SyncProgress {
    fn from(phase: SyncPhase) -> Self {
        match phase {
            SyncPhase::Offline => Self::Waiting,
            SyncPhase::CatchingUp => Self::Syncing,
            SyncPhase::WaitingForFiles => Self::WaitingForFiles,
            SyncPhase::UpToDate => Self::Current,
            SyncPhase::Error => Self::Failed,
            SyncPhase::Disabled => Self::Disabled,
        }
    }
}

#[derive(uniffi::Record)]
pub struct DeviceProgress {
    pub device_id: String,
    pub label: Option<String>,
    pub online: bool,
    pub last_seen_seconds: Option<u64>,
    pub access: SyncProgress,
    pub problem: Option<AccessProblem>,
    pub attempts: u32,
    pub retry_seconds: u64,
    pub history: SyncProgress,
    pub content: SyncProgress,
    pub documents: SyncProgress,
    pub pending_files: u64,
    pub legacy_files: bool,
}

#[derive(uniffi::Record)]
pub struct DeviceOverview {
    pub siblings: Vec<DeviceProgress>,
    pub hidden_devices: bool,
    pub device_label: String,
    pub share_label: bool,
    pub history_enabled: bool,
    pub attachments_enabled: bool,
    pub profile_enabled: bool,
    pub appearance_enabled: bool,
    pub contacts_enabled: bool,
    pub invitation_active: bool,
}

#[uniffi::export]
impl MobileSession {
    pub fn device_overview(&self) -> Result<DeviceOverview> {
        self.access(|s, _| {
            let policy = s.node.device_sync_policy();
            let local = s.node.device_label();
            let mut labels = s
                .node
                .device_hostnames()
                .map_err(|_| MobileError::Profile)?;
            let access = s.node.account_access_sync_status();
            let statuses = s.node.device_sync_status();
            let presence = s.observe_devices(statuses.iter().map(|row| row.device_id.clone()));
            let hidden_devices = presence.values().any(|p| p.hidden);
            let siblings = statuses
                .into_iter()
                .filter(|row| !presence.get(&row.device_id).is_some_and(|p| p.hidden))
                .map(|row| {
                    let activity = presence.get(&row.device_id);
                    let access = access.iter().find(|other| other.device_id == row.device_id);
                    let failure = access.filter(|other| other.failure.is_some());
                    DeviceProgress {
                        label: labels.remove(&row.device_id),
                        device_id: row.device_id,
                        online: activity.is_some_and(|p| p.online),
                        last_seen_seconds: activity.and_then(|p| p.seen),
                        access: access
                            .map_or(SyncProgress::Waiting, |other| other.phase.clone().into()),
                        problem: failure.and_then(|other| other.failure.map(AccessProblem::from)),
                        attempts: failure.map_or(0, |other| other.attempts),
                        retry_seconds: failure
                            .filter(|other| other.phase == AccountAccessSyncPhase::RetryScheduled)
                            .map_or(0, |other| other.retry_delay_ms.div_ceil(1000)),
                        content: row.phase.into(),
                        documents: if row.document_requires_upgrade {
                            SyncProgress::UpdateRequired
                        } else {
                            row.document_phase.into()
                        },
                        pending_files: row.pending_attachments as u64,
                        legacy_files: row.legacy_file_metadata,
                        history: if policy.history {
                            row.phase.into()
                        } else {
                            SyncProgress::Disabled
                        },
                    }
                })
                .collect();
            Ok(DeviceOverview {
                siblings,
                hidden_devices,
                device_label: local.label,
                share_label: local.share_label,
                history_enabled: policy.history,
                attachments_enabled: policy.attachments,
                profile_enabled: policy.profile,
                appearance_enabled: policy.appearance,
                contacts_enabled: policy.contacts,
                invitation_active: s.node.native_link_pending(),
            })
        })
    }

    pub fn set_history_sync(&self, enabled: bool) -> Result<()> {
        self.set_sync_category(SyncOption::History, enabled)
    }

    pub fn set_sync_category(&self, option: SyncOption, enabled: bool) -> Result<()> {
        self.access(|s, _| {
            if s.node.native_link_pending() {
                return Err(MobileError::Busy);
            }
            let category = SyncCategory::from(option);
            if s.node.device_sync_policy().enabled(category) != enabled {
                s.node
                    .set_device_sync_category(category, enabled)
                    .map_err(|_| MobileError::Profile)?;
            }
            if category == SyncCategory::Appearance && enabled {
                s.preferences(None)?;
            }
            Ok(())
        })
    }

    pub fn rename_device(&self, label: String, share_label: bool) -> Result<()> {
        self.access(|s, _| {
            if s.node.native_link_pending() {
                return Err(MobileError::Busy);
            }
            if label.len() > 128 || label.chars().any(char::is_control) {
                return Err(MobileError::InvalidInput);
            }
            s.node
                .set_device_label(DeviceLabel { label, share_label })
                .map_err(|_| MobileError::Profile)?;
            Ok(())
        })
    }
}
