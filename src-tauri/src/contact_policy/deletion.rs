//! Contact and history removal is local. Verified identity bindings remain intact.
use super::*;

impl HiddenContactsState {
    #[cfg(test)]
    pub(super) fn delete_unlocked(
        &self,
        owner: &str,
        account: &str,
        own_account: &str,
        _online: bool,
        clear_history: impl FnOnce() -> Result<(), String>,
    ) -> Result<HiddenContactsSnapshot, String> {
        if !valid_account(account) || account == own_account {
            return Err("Cannot delete this contact".into());
        }
        let mut snapshot = self.load(owner)?;
        snapshot.contacts.retain(|c| c.account_id != account);
        if !snapshot.deleted.iter().any(|id| id == account) {
            if snapshot.contacts.len() + snapshot.deleted.len() >= MAX_CONTACTS {
                return Err("Too many contact policies".into());
            }
            snapshot.deleted.push(account.into());
            snapshot.deleted.sort();
        }
        // Validate policy and presence before irreversible local history erasure.
        // These stores have separate atomic commits. On failure, report an error
        // and allow retry; never report contact deletion while history remains.
        clear_history()?;
        self.save(&snapshot)?;
        Ok(snapshot)
    }

    // Discovery is evidence of presence, never an explicit visibility restore.
    #[cfg(test)]
    pub(crate) fn visible_accounts(
        &self,
        owner: &str,
        _online: &[String],
        accounts: Vec<String>,
    ) -> Result<Vec<String>, String> {
        let snapshot = self.load(owner)?;
        Ok(accounts
            .into_iter()
            .filter(|id| !snapshot.deleted.contains(id))
            .collect())
    }

    /// Read the same owner-scoped projection as the desktop. The installed
    /// listener already holds its own runtime lease, never reacquire it here.
    pub(crate) fn phone_exclusions(
        &self,
        owner: &str,
        node: &mesh_talk_core::node::Node,
    ) -> Result<std::collections::HashSet<String>, String> {
        let _guard = self
            .lock
            .lock()
            .map_err(|_| "Hidden contacts lock unavailable")?;
        let snapshot = self.personal_snapshot(owner, node)?;
        Ok(snapshot
            .deleted
            .into_iter()
            .chain(
                snapshot
                    .contacts
                    .into_iter()
                    .map(|contact| contact.account_id),
            )
            .collect())
    }

    pub(crate) fn personal_snapshot(
        &self,
        owner: &str,
        node: &mesh_talk_core::node::Node,
    ) -> Result<HiddenContactsSnapshot, String> {
        let mut snapshot = self.load(owner)?;
        // Only a personal delete control can override saved policy. The
        // authenticated index also retains reopened and history-free contacts.
        // Roster discovery and expiry own their separate durable history reads.
        for account in node.personal_account_ids() {
            let personal = node.conversation_personal_state(
                &mesh_talk_core::node::DocumentConversation::Account(account.clone()),
            );
            if !personal.known {
                continue;
            }
            snapshot.deleted.retain(|id| id != &account);
            if personal.hidden && personal.local_cleanup_complete {
                snapshot.contacts.retain(|row| row.account_id != account);
                snapshot.deleted.push(account);
            }
        }
        snapshot.deleted.sort();
        snapshot.deleted.dedup();
        Ok(snapshot)
    }
}

#[tauri::command]
pub async fn delete_contact(
    owner: String,
    expected_account: String,
    account: String,
    clear_history: Option<bool>,
    app: tauri::State<'_, crate::state::AppState>,
    node: tauri::State<'_, crate::chat_commands::NodeState>,
    policy: tauri::State<'_, HiddenContactsState>,
) -> Result<HiddenContactsSnapshot, String> {
    let admission = crate::runtime_admission::RuntimeAdmission::capture(&app, &node, &owner)
        .map_err(|error| error.to_string())?;
    let lease = admission.lease().clone();
    let node = node.inner().clone();
    #[cfg(test)]
    let captured = app.owner_command_captured.clone();
    let app = app.inner().clone();
    let policy = policy.inner().clone();
    let forget = super::observations::access_admitted(
        admission,
        app.app_lock()
            .authorization_revision()
            .map_err(|e| e.to_string())?,
        node.clone(),
        owner.clone(),
        expected_account.clone(),
        super::observations::Operation::Forget {
            id: account.clone(),
        },
    );
    let snapshot = tokio::task::spawn_blocking(move || {
        #[cfg(test)]
        if let Some(entered) = captured.lock().unwrap().as_ref() {
            let _ = entered.send("contact-runtime-wait");
        }
        let guard = node.0.blocking_read();
        policy.transaction_for_lease(&app, &lease, || {
            node.check_installation(&lease)
                .map_err(|error| error.to_string())?;
            let runtime = guard
                .as_ref()
                .ok_or("Deleting a contact requires a running node")?;
            if runtime.host_account_id() != Some(owner.as_str()) {
                return Err("Deleting a contact requires this account's running node".into());
            }
            if runtime.account_id() != expected_account {
                return Err("Contact deletion belongs to another account".into());
            }
            if !valid_account(&account) || account == runtime.account_id() {
                return Err("Cannot delete this contact".into());
            }
            let handle = runtime.handle();
            // The exact installation/session guard already encloses the entire
            // synchronous producer. Do not reacquire that session in its callback.
            handle
                .delete_account_contact_if(
                    &expected_account,
                    &account,
                    clear_history.unwrap_or(false),
                    |commit| commit(),
                )
                .map_err(|error| error.to_string())?;
            // New deletions are account-scoped core controls. Retire the old
            // local projection so it cannot override a later genuine reopen.
            policy.update_unlocked(&owner, &account, false, "", Some(runtime.account_id()))?;
            policy.personal_snapshot(&owner, &handle)
        })
    })
    .await
    .map_err(|_| "Delete contact task failed")??;
    forget.await.map_err(|error| error.to_string())?;
    Ok(snapshot)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn personal_snapshot_follows_delete_and_reopen_without_history_enumeration() {
        let dir = tempfile::tempdir().unwrap();
        let policy = HiddenContactsState::new(dir.path().to_owned());
        let runtime = tauri::async_runtime::block_on(mesh_talk_core::node::NodeRuntime::start(
            dir.path(),
            "alice",
            "Alice",
            "password",
            0,
            |_| {},
            |_| {},
            |_| {},
            |_| {},
            |_| {},
        ))
        .unwrap();
        let node = runtime.handle();
        let account = node.account_id();
        let peer = "ab".repeat(16);
        let before = node.test_history_enumerations();
        node.known_account_ids().unwrap();
        assert_eq!(node.test_history_enumerations(), before + 1);
        let snapshot = || {
            let reads = node.test_history_enumerations();
            let result = policy.personal_snapshot("alice", &node).unwrap();
            assert_eq!(node.test_history_enumerations(), reads);
            result.deleted
        };
        assert!(snapshot().is_empty());
        let hidden = "cd".repeat(16);
        policy
            .update_unlocked("alice", &hidden, true, "Hidden", Some(&account))
            .unwrap();
        let excluded = || policy.phone_exclusions("alice", &node).unwrap();
        assert_eq!(excluded(), [hidden.clone()].into());
        node.delete_account_contact_if(&account, &peer, false, |commit| commit())
            .unwrap();
        for _ in 0..3 {
            assert_eq!(snapshot().as_slice(), std::slice::from_ref(&peer));
        }
        assert_eq!(excluded(), [peer.clone(), hidden.clone()].into());
        node.reopen_account_conversation_if(&account, &peer, |commit| commit())
            .unwrap();
        assert!(snapshot().is_empty());
        assert_eq!(excluded(), [hidden].into());
        tauri::async_runtime::block_on(runtime.stop());
    }
}
