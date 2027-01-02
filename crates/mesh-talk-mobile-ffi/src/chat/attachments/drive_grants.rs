//! Grants are persistent catalog entries. Advertising is an explicit
//! decision for just this connected session, independent of local access.
use super::*;
use mesh_talk_core::node::{DriveAction, OptionalFeature};

#[derive(uniffi::Record)]
pub struct DriveGrant {
    pub target: String,
    pub expires: Option<i64>,
    pub permanent: bool,
}

#[derive(uniffi::Record)]
pub struct DriveAccess {
    pub entries: Vec<DriveGrant>,
    pub more: bool,
}

#[uniffi::export]
impl MobileSession {
    pub fn drive_sharing(&self) -> Result<bool> {
        self.access(|s, _| {
            Ok(s.lan.is_some() && s.node.feature_enabled(OptionalFeature::DriveSharing))
        })
    }

    pub fn set_drive_sharing(&self, enabled: bool) -> Result<()> {
        self.access(|s, _| {
            if enabled && s.lan.is_none() {
                return Err(MobileError::Network);
            }
            s.node
                .set_optional_feature(OptionalFeature::DriveSharing, enabled);
            Ok(())
        })
    }

    pub fn drive_shares(&self, offset: u32) -> Result<PersonalDrive> {
        if offset >= 16_384 {
            return Err(MobileError::InvalidInput);
        }
        self.access(|s, _| {
            s.node
                .drive(DriveAction::SharedList { offset }, |commit| commit())
                .map(Into::into)
                .map_err(unavailable)
        })
    }

    pub fn drive_access(&self, file: DriveRevision, offset: u32) -> Result<DriveAccess> {
        if offset >= 16_384 {
            return Err(MobileError::InvalidInput);
        }
        self.access(|s, _| {
            let page = s
                .node
                .drive(
                    DriveAction::Access {
                        id: file.id,
                        revision: file.revision,
                        offset,
                    },
                    |commit| commit(),
                )
                .map_err(unavailable)?;
            Ok(DriveAccess {
                entries: page
                    .access
                    .into_iter()
                    .map(|(target, expires)| DriveGrant {
                        target,
                        expires,
                        permanent: expires == Some(DriveAction::UNTIL_REVOKED),
                    })
                    .collect(),
                more: page.more,
            })
        })
    }

    pub fn grant_drive_access(&self, file: DriveRevision, target: String, days: u16) -> Result<()> {
        self.access(|s, _| {
            if !matches!(target.as_str(), "public:lan" | "public:reachable") {
                // The same accounts and current, non-temporary groups as a forwarded file.
                s.forward_target(target.clone())?;
            }
            let expires = match days {
                0 => DriveAction::UNTIL_REVOKED,
                1 | 7 | 30 | 90 | 365 => s.node.expiry_now() as i64 + i64::from(days) * 86_400_000,
                _ => return Err(MobileError::InvalidInput),
            };
            s.node
                .drive(
                    DriveAction::Grant {
                        id: file.id,
                        revision: file.revision,
                        account: target,
                        expires,
                    },
                    |commit| commit(),
                )
                .map_err(unavailable)?;
            Ok(())
        })
    }

    pub fn revoke_drive_access(
        &self,
        file: DriveRevision,
        selected: Option<DriveGrant>,
    ) -> Result<()> {
        let DriveRevision { id, revision } = file;
        let action = if let Some(grant) = selected {
            DriveAction::RemoveGrant {
                id,
                revision,
                account: grant.target,
                expires: grant.expires.ok_or(MobileError::InvalidInput)?,
            }
        } else {
            DriveAction::Revoke { id, revision }
        };
        self.access(|s, _| {
            s.node
                .drive(action, |commit| commit())
                .map_err(unavailable)?;
            Ok(())
        })
    }
}
