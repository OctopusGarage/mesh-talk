//! Local account replacement after device loss. The old account never
//! certifies the new one. A private intent lives only until the keystore
//! winner has a usable login and the device's previous privacy choices.
use super::{invalid, manager, record_revision, sync_directory};
use crate::{
    LocalLogin, MobileError, MobileSecurity, MobileSession, Result, State, profiles::LocalProfile,
};
use mesh_talk_core::{
    node::{DeviceSyncPolicy, Node, NodeError},
    storage::record_log::EncryptedRecordLog,
};
use std::{fs, path::Path, sync::Arc};
use zeroize::{Zeroize, Zeroizing};

const FILE: &str = "account-rekey.log";
const MAGIC: &[u8; 6] = b"MTRKEY";

#[derive(serde::Serialize, serde::Deserialize)]
struct Replacement {
    previous: String,
    target: String,
    device: String,
    alias: String,
    name: String,
    password: String,
    choices: DeviceSyncPolicy,
}

impl Drop for Replacement {
    fn drop(&mut self) {
        self.password.zeroize();
    }
}

pub(super) fn pending(dir: &Path) -> Result<bool> {
    dir.join(FILE).try_exists().map_err(invalid)
}

impl State {
    pub(crate) fn record_rekey(
        &self,
        target: &str,
        password: &str,
        editor: &MobileSecurity,
    ) -> Result<()> {
        let login = self.login.as_ref().ok_or(MobileError::Profile)?;
        self.profile.store.available(
            Some(&self.profile.directory),
            Some(&login.alias),
            Some(target),
        )?;
        self.record_adoption(
            FILE,
            MAGIC,
            &Replacement {
                previous: self.node.account_id(),
                target: target.into(),
                device: self.node.user_id(),
                alias: login.alias.clone(),
                name: self.name.clone(),
                password: password.into(),
                choices: self.node.device_sync_policy(),
            },
            || editor.admit(self).map_err(|_| MobileError::Conflict),
        )
    }
}

#[uniffi::export]
impl MobileSession {
    /// The editor owns cancellation up to the durable intent. Offline only:
    /// no concurrent account pull or live participant can change authority.
    pub fn rekey_account(
        &self,
        editor: Arc<MobileSecurity>,
        previous_account: String,
        current_password: String,
        new_password: String,
        proof: Option<String>,
    ) -> Result<String> {
        let current = Zeroizing::new(current_password);
        let next = Zeroizing::new(new_password);
        let proof = proof.map(Zeroizing::new);
        if !(8..=1024).contains(&next.len())
            || next.trim().is_empty()
            || next.trim() == current.trim()
        {
            return Err(MobileError::InvalidInput);
        }
        let _enter = self.runtime.enter();
        let mut slot = self.state.try_lock().map_err(|_| MobileError::Busy)?;
        let state = slot.as_mut().ok_or(MobileError::Locked)?;
        if state.lan.is_some() || state.group_creation.upgrade().is_some() {
            return Err(MobileError::Busy);
        }
        state.apply_login()?;
        if state.node.account_id() != previous_account {
            return Err(MobileError::Conflict);
        }
        editor.verify(state, &current)?;
        state.verify_factor(proof.as_ref().map(|p| p.as_str()))?;
        let directory = &state.profile.directory;
        let mut target = None;
        let mut rejection = MobileError::Profile;
        let outcome = state.node.rekey_account_if(
            &directory.join("account.keystore"),
            &state.password,
            |id| {
                target = Some(id.to_owned());
                state.record_rekey(id, &next, &editor).map_err(|error| {
                    rejection = error;
                    NodeError::Authorization("account replacement was not authorized".into())
                })
            },
        );
        if !editor.is_closed() && outcome.is_err() && !pending(directory)? {
            return Err(rejection);
        }
        // Never resume this session after a possibly committed write.
        let state = slot.take().ok_or(MobileError::Locked)?;
        drop(slot);
        let (selected, storage, login) = state.retire(&self.runtime, false)?;
        if !pending(&selected.directory)? {
            return Err(rejection);
        }
        let reopened = State::resume(selected, storage, login)?;
        let id = reopened.node.account_id();
        reopened.stop(&self.runtime)?;
        if Some(&id) != target.as_ref() || id == previous_account {
            return Err(MobileError::Profile);
        }
        Ok(id)
    }
}

/// Called before looking up the new account's profile. Repeating an interrupted
/// login install cannot change the local owner, replay state or second factor.
pub(crate) fn recover_rekey(
    selected: &LocalProfile,
    node: &Node,
    storage: &str,
    login: &mut Option<LocalLogin>,
) -> Result<()> {
    let dir = &selected.directory;
    if !pending(dir)? {
        return Ok(());
    }
    if dir.join(super::FILE).try_exists().map_err(invalid)? {
        return Err(MobileError::Profile);
    }
    let path = dir.join(FILE);
    let (_, records) =
        EncryptedRecordLog::<Replacement>::open(&path, storage, MAGIC).map_err(invalid)?;
    let [record] = records.as_slice() else {
        return Err(MobileError::Profile);
    };
    let local = login.as_ref().ok_or(MobileError::Profile)?;
    if record.device != node.user_id()
        || record.previous == record.target
        || record.alias != local.alias
    {
        return Err(MobileError::Profile);
    }
    let id = node.account_id();
    if id == record.target {
        if node.account_access_snapshot().is_some() {
            return Err(MobileError::Profile);
        }
        selected
            .store
            .available(Some(dir), Some(&record.alias), Some(&id))?;
        let root = dir.join("login");
        let auth = manager(&root);
        let hints = auth.account_login_hints().map_err(invalid)?;
        let [binding] = hints.as_slice() else {
            return Err(MobileError::Profile);
        };
        if binding.account_id == record.previous {
            local.adopt(
                &auth,
                storage,
                &record.previous,
                &id,
                &record.alias,
                &record.password,
            )?;
        } else if binding.account_id != id || binding.login_name != record.alias {
            return Err(MobileError::Profile);
        }
        let (mut installed, verified) =
            LocalLogin::authenticate(&root, &record.alias, &record.password)?;
        if verified.as_str() != storage {
            return Err(MobileError::Profile);
        }
        if node.account_display_name(&id).map_err(invalid)?.is_none() {
            node.set_profile_display_name(&record.name)
                .map_err(invalid)?;
        }
        mesh_talk_app::apply_sync_choices(node, record.choices).map_err(invalid)?;
        record_revision(&root, 0)?;
        installed.revision = 0;
        *login = Some(installed);
    } else if id != record.previous {
        return Err(MobileError::Profile);
    }
    fs::remove_file(path).map_err(invalid)?;
    sync_directory(dir)
}
