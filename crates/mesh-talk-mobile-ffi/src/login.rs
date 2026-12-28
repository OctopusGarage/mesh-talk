//! A single local storage owner and a replaceable account sign-in envelope.
//! Raw account passwords are needed only during explicit authentication.
pub(super) mod security;

use super::{MobileError, Result, profile::State};
use mesh_talk_app::{AccountLogin, enable_full_sync, prepare_account_login, storage_password};
use mesh_talk_core::{
    identity::{
        account_login::ResolvedAccountLogin, account_security::AccountSecurityPolicy, keystore,
        manager::IdentityManager, user::User,
    },
    node::Node,
    storage::file_manager::FileManager,
};
use std::{
    fs,
    io::Write,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};
use zeroize::Zeroizing;

pub(super) struct LocalLogin {
    owner: String,
    identity_password: Zeroizing<String>,
    pub alias: String,
    pub(super) revision: u64,
}

fn invalid<T>(_: T) -> MobileError {
    MobileError::Profile
}

pub(super) fn manager(path: &Path) -> IdentityManager {
    IdentityManager::new(FileManager::new(path.to_owned()))
}

// Only the applied revision is public metadata. Replaying a revision must
// never opt the device back into history after a deliberate local opt-out.
pub(super) fn record_revision(root: &Path, revision: u64) -> Result<()> {
    let mut file = tempfile::NamedTempFile::new_in(root).map_err(invalid)?;
    file.write_all(&revision.to_le_bytes()).map_err(invalid)?;
    file.as_file().sync_all().map_err(invalid)?;
    file.persist(root.join("applied")).map_err(invalid)?;
    Ok(())
}

fn resolve(root: &Path, alias: &str, password: &str) -> Result<ResolvedAccountLogin> {
    if !root.is_dir() || !User::validate_username(alias) {
        return Err(MobileError::Profile);
    }
    let manager = manager(root);
    let login = manager
        .authenticate_account_login(alias, password)
        .map_err(invalid)?;
    if manager
        .account_login_name(&login.user.username)
        .map_err(invalid)?
        .as_deref()
        != Some(alias)
    {
        return Err(MobileError::Profile);
    }
    Ok(login)
}

impl LocalLogin {
    pub(super) fn verify_password(&self, root: &Path, password: &str, storage: &str) -> Result<()> {
        let verified = resolve(root, &self.alias, password)?;
        if verified.user.username != self.owner || verified.node_storage_password != storage {
            return Err(MobileError::Profile);
        }
        Ok(())
    }

    pub(super) fn adopt(
        &self,
        auth: &IdentityManager,
        storage: &str,
        previous: &str,
        target: &str,
        alias: &str,
        password: &str,
    ) -> Result<()> {
        auth.install_account_login_for_adoption_if(
            &self.owner,
            &self.identity_password,
            storage,
            target,
            alias,
            password,
            previous,
            |commit| commit(),
        )
        .map_err(invalid)
    }

    /// Preserve local replay and throttle state. Reject older policy or a
    /// conflicting key at the same generation before committing a new binding.
    pub(super) fn check_security(
        &self,
        root: &Path,
        incoming: Option<&AccountSecurityPolicy>,
    ) -> Result<Option<u64>> {
        let local = manager(root)
            .export_account_security(&self.owner, &self.identity_password)
            .map_err(invalid)?
            .into_policy();
        let Some(policy) = incoming else {
            return if local.generation == 0 {
                Ok(None)
            } else {
                Err(MobileError::Conflict)
            };
        };
        if local.generation > policy.generation {
            return Err(MobileError::Conflict);
        }
        if local.generation == policy.generation {
            if &local != policy {
                return Err(MobileError::Conflict);
            }
            return Ok(None);
        }
        Ok(Some(local.generation))
    }

    pub(super) fn apply_security(&self, root: &Path, policy: AccountSecurityPolicy) -> Result<()> {
        if let Some(generation) = self.check_security(root, Some(&policy))? {
            manager(root)
                .import_account_security(
                    &self.owner,
                    &self.identity_password,
                    generation,
                    policy.into_state(),
                )
                .map_err(invalid)?;
        }
        Ok(())
    }

    pub fn authenticate(
        root: &Path,
        alias: &str,
        password: &str,
    ) -> Result<(Self, Zeroizing<String>)> {
        let login = resolve(root, alias, password)?;
        let revision = match fs::read(root.join("applied")) {
            Ok(bytes) => u64::from_le_bytes(bytes.try_into().map_err(invalid)?),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => 0,
            Err(_) => return Err(MobileError::Profile),
        };
        Ok((
            Self {
                owner: login.user.username.clone(),
                identity_password: Zeroizing::new(login.identity_password.clone()),
                alias: alias.into(),
                revision,
            },
            Zeroizing::new(login.node_storage_password.clone()),
        ))
    }

    /// Create an envelope for a new or pre-login Android profile. Retain the
    /// existing device identity, account keystore, history and storage password.
    pub fn install(
        dir: &Path,
        node: &Node,
        node_password: &str,
        alias: &str,
        password: &str,
        name: &str,
        authorize: impl FnOnce() -> Result<()>,
    ) -> Result<Self> {
        if !User::validate_username(alias) {
            return Err(MobileError::InvalidInput);
        }
        let root = dir.join("login");
        if root.try_exists().map_err(invalid)? {
            return Err(MobileError::Profile);
        }
        let stage = tempfile::tempdir_in(dir).map_err(invalid)?;
        let identity_password = Zeroizing::new(storage_password());
        let manager = manager(stage.path());
        manager
            .register_user(alias, &identity_password)
            .map_err(invalid)?;
        manager
            .set_display_name(alias, &identity_password, name)
            .map_err(invalid)?;
        manager
            .install_account_login(
                alias,
                &identity_password,
                node_password,
                &node.account_id(),
                alias,
                password,
            )
            .map_err(invalid)?;
        let (installed, verified) = Self::authenticate(stage.path(), alias, password)?;
        if verified.as_str() != node_password {
            return Err(MobileError::Profile);
        }
        authorize()?;
        fs::rename(stage.path(), root).map_err(invalid)?;
        Ok(installed)
    }
}

impl State {
    /// Verify only this operation. Never install a login, start enrollment,
    /// open a session or spend a second factor on a message reveal.
    pub(crate) fn verify_local_password(&self, password: &str) -> Result<()> {
        let dir = &self.profile.directory;
        if let Some(login) = &self.login {
            return login.verify_password(&dir.join("login"), password, &self.password);
        }
        let device = keystore::load(&dir.join("identity.keystore"), password).map_err(invalid)?;
        if device.public().user_id() != self.node.user_id() {
            return Err(MobileError::Profile);
        }
        Ok(())
    }

    pub fn verify_factor(&self, proof: Option<&str>) -> Result<()> {
        let login = self.login.as_ref().ok_or(MobileError::Profile)?;
        let manager = manager(&self.profile.directory.join("login"));
        let security = manager
            .export_account_security(&login.owner, &login.identity_password)
            .map_err(invalid)?;
        // A missing local policy is interpreted as disabled for legacy users.
        // A signed account requiring a factor must never take that fallback.
        if let Some(snapshot) = self.node.account_access_snapshot() {
            let value = AccountLogin::decode(&snapshot).map_err(invalid)?;
            if snapshot.account_id() != self.node.account_id()
                || snapshot.revision() != login.revision
                || value.login_name != login.alias
                || value.security.as_ref().is_some_and(|policy| {
                    // The local policy may have committed before publication.
                    // A missing, older or conflicting local factor is never enough.
                    policy.generation > security.generation
                        || (policy.generation == security.generation
                            && (policy.version != security.version || policy.totp != security.totp))
                })
            {
                return Err(MobileError::Profile);
            }
        }
        if security.totp.is_some() {
            let proof = proof
                .filter(|s| !s.trim().is_empty())
                .ok_or(MobileError::SecondFactor)?;
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(invalid)?
                .as_secs();
            manager
                .verify_account_totp(&login.owner, &login.identity_password, proof, now)
                .map_err(|_| MobileError::SecondFactor)?;
        }
        Ok(())
    }

    /// Reconcile only verified private records. A crash before the stamp causes
    /// the same idempotent install to be retried on the next unlock.
    pub fn apply_login(&mut self) -> Result<bool> {
        let Some(snapshot) = self.node.account_access_snapshot() else {
            if self.login.as_ref().is_some_and(|login| login.revision != 0) {
                return Err(MobileError::Profile);
            }
            return Ok(false);
        };
        let login = self.login.as_mut().ok_or(MobileError::Profile)?;
        if snapshot.revision() == login.revision {
            return Ok(false);
        }
        if snapshot.account_id() != self.node.account_id() || snapshot.revision() < login.revision {
            return Err(MobileError::Profile);
        }
        if let Some(editor) = self.security_editor.upgrade() {
            editor.cancel();
        }
        let mut value = AccountLogin::decode(&snapshot).map_err(invalid)?;
        if login.alias != value.login_name {
            self.profile.store.available(
                Some(&self.profile.directory),
                Some(&value.login_name),
                None,
            )?;
        }
        let root = self.profile.directory.join("login");
        let manager = manager(&root);
        if let Some(policy) = value.security.take() {
            login.apply_security(&root, policy).map_err(invalid)?;
        }
        manager
            .install_account_login(
                &login.owner,
                &login.identity_password,
                &self.password,
                &self.node.account_id(),
                &value.login_name,
                &value.password,
            )
            .map_err(invalid)?;
        login.alias.clone_from(&value.login_name);
        if value.sync_all {
            enable_full_sync(&self.node).map_err(invalid)?;
        }
        record_revision(&root, snapshot.revision())?;
        login.revision = snapshot.revision();
        Ok(true)
    }

    pub fn invite(&mut self, alias: &str, password: &str, sync_all: bool) -> Result<String> {
        if self.lan.is_none() || self.node.privacy_snapshot().invisible {
            return Err(MobileError::Network);
        }
        if self.node.native_link_pending() {
            return Err(MobileError::Busy);
        }
        self.apply_login()?;
        self.verify_or_install_login(alias, password, || Ok(()))?;
        let root = self.profile.directory.join("login");
        let login = self.login.as_mut().ok_or(MobileError::Profile)?;
        let security = manager(&root)
            .export_account_security(&login.owner, &login.identity_password)
            .map_err(invalid)?
            .into_policy();
        if sync_all {
            enable_full_sync(&self.node).map_err(invalid)?;
        }
        self.node
            .authorize_legacy_channel_migration_if(|commit| commit())
            .map_err(invalid)?;
        if let Some(bytes) =
            prepare_account_login(&self.node, alias, password, security).map_err(invalid)?
        {
            let snapshot = self
                .node
                .publish_account_access_at_revision(bytes.to_vec(), login.revision)
                .map_err(invalid)?;
            record_revision(&root, snapshot.revision())?;
            login.revision = snapshot.revision();
        }
        self.node.stop_linking();
        Ok(self.node.start_linking())
    }

    fn verify_or_install_login(
        &mut self,
        alias: &str,
        password: &str,
        authorize: impl FnOnce() -> Result<()>,
    ) -> Result<()> {
        let dir = &self.profile.directory;
        let root = dir.join("login");
        if let Some(login) = &self.login {
            if login.alias != alias {
                return Err(MobileError::Profile);
            }
            login.verify_password(&root, password, &self.password)?;
        } else {
            keystore::load(&dir.join("identity.keystore"), password).map_err(invalid)?;
            self.profile
                .store
                .available(Some(dir), Some(alias), Some(&self.node.account_id()))?;
            self.login = Some(LocalLogin::install(
                dir,
                &self.node,
                &self.password,
                alias,
                password,
                &self.name,
                authorize,
            )?);
        }
        Ok(())
    }
}
