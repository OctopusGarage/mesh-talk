//! Shared native sign-in and enrollment. Hosts retain session authority,
//! storage layout, cancellation and the atomic publication of a verified stage.
mod call_history;
pub mod call_ice;
mod contact;
mod mentions;
mod profile;
pub mod recovery;
mod security;
pub mod translation;
pub mod trust;
pub use call_history::recent_direct_calls;
pub use contact::ContactPreference;
pub use mentions::mentions_display_name;
pub use profile::{portable_appearance, valid_avatar_url};
pub use security::{authenticator_seed, prepare_security_update};

use mesh_talk_core::{
    identity::{account_security::AccountSecurityPolicy, manager::IdentityManager},
    node::{
        AccountAccessSnapshot, DeviceSyncPolicy, EnrolledDevice, Node, NodeError, SyncCategory,
    },
    storage::file_manager::FileManager,
};
use rand_core::{OsRng, RngCore};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use zeroize::{Zeroize, Zeroizing};

#[derive(Debug, thiserror::Error)]
pub enum LoginError {
    #[error("{0}")]
    Validation(String),
    #[error("{0}")]
    Auth(String),
    #[error("{0}")]
    Authorization(String),
    #[error("{0}")]
    Service(String),
    #[error("{0}")]
    Internal(String),
    #[error("{0}")]
    Io(String),
    #[error("{0}")]
    Crypto(String),
    #[error("{0}")]
    LinkUpgradeRequired(String),
    #[error(transparent)]
    Node(#[from] NodeError),
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AccountLogin {
    version: u8,
    pub login_name: String,
    pub password: String,
    /// Explicit source consent to enable all five categories once for this revision.
    #[serde(default)]
    pub sync_all: bool,
    #[serde(default)]
    pub security: Option<mesh_talk_core::identity::account_security::AccountSecurityPolicy>,
}
impl Drop for AccountLogin {
    fn drop(&mut self) {
        self.password.zeroize();
    }
}
impl AccountLogin {
    pub fn decode(snapshot: &AccountAccessSnapshot) -> Result<Self, LoginError> {
        Self::decode_bytes(snapshot.payload())
    }

    fn decode_bytes(bytes: &[u8]) -> Result<Self, LoginError> {
        let value: Self = serde_json::from_slice(bytes)
            .map_err(|_| LoginError::Validation("Invalid private account login record".into()))?;
        if value.version != 1
            || !mesh_talk_core::identity::user::User::validate_username(&value.login_name)
            || value.password.trim().is_empty()
        {
            return Err(LoginError::Validation(
                "Unsupported private account login record".into(),
            ));
        }
        if let Some(policy) = &value.security {
            policy
                .validate()
                .map_err(|e| LoginError::Validation(e.into()))?;
        }
        Ok(value)
    }
}

/// Called by a verified source or when first applying a signed login revision.
/// Enrollment applies the joining device's independent history choice instead.
pub fn enable_full_sync(node: &Node) -> Result<(), NodeError> {
    apply_sync_choices(
        node,
        DeviceSyncPolicy {
            history: true,
            attachments: true,
            profile: true,
            appearance: true,
            contacts: true,
        },
    )
}

/// Preserve the exact receiving device's consent during account adoption.
pub fn apply_sync_choices(node: &Node, choices: DeviceSyncPolicy) -> Result<(), NodeError> {
    for category in [
        SyncCategory::History,
        SyncCategory::Attachments,
        SyncCategory::Profile,
        SyncCategory::Appearance,
        SyncCategory::Contacts,
    ] {
        let enabled = choices.enabled(category);
        if node.device_sync_policy().enabled(category) != enabled {
            node.set_device_sync_category(category, enabled)?;
        }
    }
    Ok(())
}

/// Only on explicit source consent. Never overwrite a newer login with
/// credentials that happened to unlock this device before synchronization.
pub fn prepare_account_login(
    node: &Node,
    login_name: &str,
    password: &str,
    security: AccountSecurityPolicy,
) -> Result<Option<Zeroizing<Vec<u8>>>, LoginError> {
    let policy = node.device_sync_policy();
    let sync_all = policy.history
        && policy.attachments
        && policy.profile
        && policy.appearance
        && policy.contacts;
    let mut value = if let Some(snapshot) = node.account_access_snapshot() {
        if snapshot.account_id() != node.account_id() {
            return Err(LoginError::Authorization(
                "Security source account mismatch".into(),
            ));
        }
        let value = AccountLogin::decode(&snapshot)?;
        if let Some(published) = &value.security
            && (published.generation > security.generation
                || (published.generation == security.generation && published != &security))
        {
            return Err(LoginError::Service(
                "Conflicting or newer published security policy".into(),
            ));
        }
        if value.sync_all == sync_all && value.security.as_ref() == Some(&security) {
            return Ok(None);
        }
        // A device preparing a code may still have stale local credentials.
        // Only its explicitly selected sync intent can update a proven record.
        value
    } else {
        AccountLogin {
            version: 1,
            login_name: login_name.into(),
            password: password.to_owned(),
            sync_all,
            security: None,
        }
    };
    value.sync_all = sync_all;
    value.security = Some(security);
    let bytes = Zeroizing::new(
        serde_json::to_vec(&value)
            .map_err(|_| LoginError::Internal("Unable to prepare account login".into()))?,
    );
    Ok(Some(bytes))
}

pub fn storage_password() -> String {
    let mut bytes = Zeroizing::new([0u8; 32]);
    OsRng.fill_bytes(&mut *bytes);
    hex::encode(bytes.as_slice())
}

pub struct StagedDevice {
    pub login: AccountLogin,
    pub owner: String,
    pub directory: PathBuf,
}

/// Only write to a caller-owned private staging directory. Verify both the
/// sign-in envelope and the reopened node before either may become visible.
pub fn stage_device(
    enrolled: &EnrolledDevice,
    login_root: &Path,
    profile_path: impl FnOnce(&str) -> PathBuf,
) -> Result<StagedDevice, LoginError> {
    let mut credentials = AccountLogin::decode(enrolled.access_snapshot())?;
    let profile = enrolled.profile().ok_or_else(|| {
        LoginError::LinkUpgradeRequired(
            "Update the source device to transfer its verified profile".into(),
        )
    })?;
    let identity_password = Zeroizing::new(storage_password());
    let node_password = Zeroizing::new(storage_password());
    let manager = IdentityManager::new(FileManager::new(login_root.to_path_buf()));
    let user = manager
        .register_user(&credentials.login_name, &identity_password)
        .map_err(|_| LoginError::Auth("Could not prepare linked sign-in".into()))?;
    manager
        .set_display_name(
            &credentials.login_name,
            &identity_password,
            &profile.display_name,
        )
        .map_err(|_| LoginError::Auth("Invalid source nickname".into()))?;
    let directory = profile_path(&user.user_id);
    std::fs::create_dir_all(&directory)
        .map_err(|_| LoginError::Io("Could not stage linked account".into()))?;
    enrolled.persist_profile(&directory, &node_password)?;
    manager
        .install_account_login(
            &credentials.login_name,
            &identity_password,
            &node_password,
            &enrolled.account_id(),
            &credentials.login_name,
            &credentials.password,
        )
        .map_err(|_| LoginError::Auth("Could not prepare shared sign-in".into()))?;
    let verified = manager
        .authenticate_account_login(&credentials.login_name, &credentials.password)
        .map_err(|_| LoginError::Auth("Shared sign-in verification failed".into()))?;
    if verified.user.user_id != user.user_id {
        return Err(LoginError::Authorization(
            "Device enrollment expired; start again".into(),
        ));
    }
    let reopened = Node::open_recovery_profile(&directory, &node_password)
        .map_err(|_| LoginError::Crypto("Linked account verification failed".into()))?;
    if reopened.account_id() != enrolled.account_id() {
        return Err(LoginError::Authorization(
            "Device enrollment expired; start again".into(),
        ));
    }
    if credentials.sync_all {
        for category in [
            SyncCategory::Attachments,
            SyncCategory::Profile,
            SyncCategory::Appearance,
            SyncCategory::Contacts,
        ] {
            reopened.set_device_sync_category(category, true)?;
        }
    }
    if let Some(policy) = credentials.security.take()
        && policy.generation > 0
    {
        manager
            .import_account_security(
                &credentials.login_name,
                &identity_password,
                0,
                policy.into_state(),
            )
            .map_err(|_| LoginError::Auth("Could not install account security policy".into()))?;
    }
    reopened
        .close_profile()
        .map_err(|_| LoginError::Crypto("Linked profile still has active storage work".into()))?;
    Ok(StagedDevice {
        login: credentials,
        owner: user.user_id,
        directory,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn older_records_do_not_imply_sync_consent() {
        let login = AccountLogin::decode_bytes(
            br#"{"version":1,"login_name":"alice","password":" pass "}"#,
        )
        .unwrap();
        assert_eq!(login.password, " pass ");
        assert!(!login.sync_all);
        assert!(login.security.is_none());
    }

    #[test]
    fn invalid_credentials_or_unknown_policy_never_downgrade_to_password_only() {
        for invalid in [
            r#"{"version":2,"login_name":"alice","password":"pw"}"#,
            r#"{"version":1,"login_name":"alice","password":"pw","future":true}"#,
            r#"{"version":1,"login_name":"../alice","password":"pw"}"#,
            r#"{"version":1,"login_name":"alice","password":"  "}"#,
            r#"{"version":1,"login_name":"alice","password":"pw","security":{"version":2,"generation":0,"totp":null}}"#,
        ] {
            assert!(AccountLogin::decode_bytes(invalid.as_bytes()).is_err());
        }
    }
}
