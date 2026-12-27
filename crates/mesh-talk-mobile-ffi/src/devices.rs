//! Small snapshots for the open device screen. Access and retained content
//! synchronize independently, so a code exchange cannot imply history catch-up.
use super::{MobileError, MobileSession, Result};
use mesh_talk_core::node::{AccountAccessSyncPhase, SyncCategory, SyncPhase};

#[derive(Clone, Copy, Debug, PartialEq, uniffi::Enum)]
pub enum SyncProgress {
    Waiting,
    Syncing,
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
            SyncPhase::CatchingUp | SyncPhase::WaitingForFiles => Self::Syncing,
            SyncPhase::UpToDate => Self::Current,
            SyncPhase::Error => Self::Failed,
            SyncPhase::Disabled => Self::Disabled,
        }
    }
}

#[derive(uniffi::Record)]
pub struct DeviceProgress {
    pub device_id: String,
    pub access: SyncProgress,
    pub history: SyncProgress,
}

#[derive(uniffi::Record)]
pub struct DeviceOverview {
    pub siblings: Vec<DeviceProgress>,
    pub history_enabled: bool,
    pub invitation_active: bool,
}

#[uniffi::export]
impl MobileSession {
    pub fn device_overview(&self) -> Result<DeviceOverview> {
        self.access(|s, _| {
            let history_enabled = s.node.device_sync_policy().history;
            let access = s.node.account_access_sync_status();
            let siblings = s
                .node
                .device_sync_status()
                .into_iter()
                .map(|row| {
                    let access = access
                        .iter()
                        .find(|other| other.device_id == row.device_id)
                        .map_or(SyncProgress::Waiting, |other| other.phase.clone().into());
                    DeviceProgress {
                        device_id: row.device_id,
                        access,
                        history: if history_enabled {
                            row.phase.into()
                        } else {
                            SyncProgress::Disabled
                        },
                    }
                })
                .collect();
            Ok(DeviceOverview {
                siblings,
                history_enabled,
                invitation_active: s.node.native_link_pending(),
            })
        })
    }

    pub fn set_history_sync(&self, enabled: bool) -> Result<()> {
        self.access(|s, _| {
            s.node
                .set_device_sync_category(SyncCategory::History, enabled)
                .map_err(|_| MobileError::Profile)
        })
    }
}
