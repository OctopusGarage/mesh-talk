//! One device-bound adoption intent, authenticated under the existing local
//! storage password. The actual account keystore decides which side won a
//! crash. Neither a marker nor a password for the old account unlocks the new one.
use super::{
    LocalLogin, MobileError, Result, State,
    login::{manager, record_revision},
};
use mesh_talk_app::AccountLogin;
use mesh_talk_core::{node::DeviceSyncPolicy, storage::record_log::EncryptedRecordLog};
use std::{fs, path::Path};

mod rekey;
pub(super) use rekey::recover_rekey;

const FILE: &str = "account-switch.log";
const MAGIC: &[u8; 6] = b"MTADPT";

#[derive(serde::Serialize, serde::Deserialize)]
struct Intent {
    previous: String,
    target: String,
    device: String,
    revision: u64,
    choices: DeviceSyncPolicy,
}

fn invalid<T>(_: T) -> MobileError {
    MobileError::Profile
}

pub(super) fn pending(dir: &Path) -> Result<bool> {
    Ok(dir.join(FILE).try_exists().map_err(invalid)? || rekey::pending(dir)?)
}

fn sync_directory(dir: &Path) -> Result<()> {
    #[cfg(unix)]
    fs::File::open(dir)
        .and_then(|file| file.sync_all())
        .map_err(invalid)?;
    #[cfg(not(unix))]
    let _ = dir;
    Ok(())
}

impl State {
    fn record_adoption<T: serde::Serialize + serde::de::DeserializeOwned>(
        &self,
        file_name: &str,
        magic: &[u8; 6],
        record: &T,
        authorize: impl FnOnce() -> Result<()>,
    ) -> Result<()> {
        let dir = &self.profile.directory;
        if pending(dir)? {
            return Err(MobileError::Profile);
        }
        let stage = tempfile::tempdir_in(dir).map_err(invalid)?;
        let path = stage.path().join(file_name);
        let (mut file, _) =
            EncryptedRecordLog::open(&path, &self.password, magic).map_err(invalid)?;
        file.append_durable(record).map_err(invalid)?;
        drop(file);
        authorize()?;
        fs::rename(path, dir.join(file_name)).map_err(invalid)?;
        sync_directory(dir)
    }

    /// Installation lease is held across publication and authentication.
    pub(super) fn record_switch(&self, target: &str, revision: u64) -> Result<()> {
        if target == self.node.account_id() {
            return Err(MobileError::Profile);
        }
        self.record_adoption(
            FILE,
            MAGIC,
            &Intent {
                previous: self.node.account_id(),
                target: target.to_owned(),
                device: self.node.user_id(),
                revision,
                choices: self.node.device_sync_policy(),
            },
            || Ok(()),
        )
    }

    pub(super) fn recover_switch(&mut self) -> Result<()> {
        let dir = &self.profile.directory;
        if !pending(dir)? {
            return Ok(());
        }
        let path = dir.join(FILE);
        let (_, records) =
            EncryptedRecordLog::<Intent>::open(&path, &self.password, MAGIC).map_err(invalid)?;
        let [intent] = records.as_slice() else {
            return Err(MobileError::Profile);
        };
        if intent.device != self.node.user_id() || intent.previous == intent.target {
            return Err(MobileError::Profile);
        }
        let current = self.node.account_id();
        if current == intent.target {
            let snapshot = self
                .node
                .account_access_snapshot()
                .ok_or(MobileError::Profile)?;
            if snapshot.account_id() != current || snapshot.revision() != intent.revision {
                return Err(MobileError::Profile);
            }
            let mut value = AccountLogin::decode(&snapshot).map_err(invalid)?;
            self.profile
                .store
                .available(Some(dir), Some(&value.login_name), Some(&current))?;
            let root = dir.join("login");
            if let Some(login) = &self.login {
                let auth = manager(&root);
                let hints = auth.account_login_hints().map_err(invalid)?;
                let [binding] = hints.as_slice() else {
                    return Err(MobileError::Profile);
                };
                if binding.account_id == intent.previous {
                    login.adopt(
                        &auth,
                        &self.password,
                        &intent.previous,
                        &current,
                        &value.login_name,
                        &value.password,
                    )?;
                } else if binding.account_id != current || binding.login_name != value.login_name {
                    return Err(MobileError::Profile);
                }
            } else {
                LocalLogin::install(
                    dir,
                    &self.node,
                    &self.password,
                    &value.login_name,
                    &value.password,
                    &self.name,
                    || Ok(()),
                )?;
            }
            let (mut login, storage) =
                LocalLogin::authenticate(&root, &value.login_name, &value.password)?;
            if storage.as_str() != self.password.as_str() {
                return Err(MobileError::Profile);
            }
            if let Some(policy) = value.security.take() {
                login.apply_security(&root, policy)?;
            }
            // Never let a source's sync-all preference reverse local consent.
            mesh_talk_app::apply_sync_choices(&self.node, intent.choices).map_err(invalid)?;
            record_revision(&root, intent.revision)?;
            login.revision = intent.revision;
            self.login = Some(login);
        } else if current != intent.previous {
            return Err(MobileError::Profile);
        }
        fs::remove_file(path).map_err(invalid)?;
        sync_directory(dir)
    }
}
