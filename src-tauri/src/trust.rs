//! Desktop admission and persistence for installation-local device trust.
use crate::chat_commands::NodeState;
use crate::commands::CommandError;
use crate::config_store;
use crate::runtime_admission::RuntimeAdmission;
use crate::state::AppState;
use mesh_talk_app::trust::{
    TrustFile, TrustInfo, evaluate, install_grants, offline_trust_info, set_verified,
};
use std::path::Path;
use std::sync::{Arc, Mutex};

/// Serializes trust table read/modify/write operations within the process.
#[derive(Clone, Default)]
pub struct TrustState(Arc<Mutex<()>>);

/// The persistence file inside the host account's profile.
const TRUST_FILE: &str = "trust.json";

pub(crate) fn install_grants_at(
    state: &TrustState,
    node: &mesh_talk_core::node::Node,
    path: &Path,
) -> Result<(), CommandError> {
    let _guard = state.0.lock().unwrap();
    install_grants(node, &config_store::read_account::<TrustFile>(path)?);
    Ok(())
}

/// Observe a certified device/account binding, or read local history when the
/// current fingerprint is empty because no device is available.
#[tauri::command]
pub async fn get_trust(
    app: tauri::State<'_, AppState>,
    state: tauri::State<'_, TrustState>,
    node_state: tauri::State<'_, NodeState>,
    owner: String,
    account_id: String,
    current_fingerprint: String,
) -> Result<TrustInfo, CommandError> {
    let admission = RuntimeAdmission::capture(&app, &node_state, &owner)?;
    let state = state.inner().clone();
    let path = config_store::account_path(&crate::data_dir(), &owner, TRUST_FILE)
        .ok_or_else(|| CommandError::Authorization("invalid account owner".into()))?;
    admission
        .blocking(move |runtime, _| {
            if !current_fingerprint.is_empty() {
                require_certified_binding(runtime, &account_id, &current_fingerprint)?;
            }
            let _guard = state.0.lock().unwrap();
            let mut file = config_store::read_account::<TrustFile>(&path)?;
            if current_fingerprint.is_empty() {
                return Ok(offline_trust_info(&file, account_id));
            }
            let (info, changed) = evaluate(&mut file, account_id, current_fingerprint);
            if changed {
                config_store::write_account(&path, &file)?;
            }
            Ok(info)
        })
        .await
}

fn require_certified_binding(
    runtime: &mesh_talk_core::node::NodeRuntime,
    account_id: &str,
    fingerprint: &str,
) -> Result<(), CommandError> {
    let binding = runtime
        .peer_public(fingerprint)
        .and_then(|public| runtime.account_id_for_device(&public));
    if binding.as_deref() != Some(account_id) {
        return Err(CommandError::Authorization(
            "device is not certified for this account".into(),
        ));
    }
    Ok(())
}

/// Mark a contact verified. The user is asserting they compared the safety number
/// out-of-band; we update only the current verification pin, so
/// verifying after a legitimate fingerprint change clears the warning.
#[tauri::command]
pub async fn mark_verified(
    app: tauri::State<'_, AppState>,
    state: tauri::State<'_, TrustState>,
    node_state: tauri::State<'_, NodeState>,
    owner: String,
    account_id: String,
    fingerprint: String,
) -> Result<(), CommandError> {
    let admission = RuntimeAdmission::capture(&app, &node_state, &owner)?;
    let state = state.inner().clone();
    let path = config_store::account_path(&crate::data_dir(), &owner, TRUST_FILE)
        .ok_or_else(|| CommandError::Authorization("invalid account owner".into()))?;
    admission
        .blocking(move |runtime, _| {
            require_certified_binding(runtime, &account_id, &fingerprint)?;
            let _guard = state.0.lock().unwrap();
            let mut file = config_store::read_account::<TrustFile>(&path)?;
            set_verified(&mut file, account_id, fingerprint);
            config_store::write_account(&path, &file)?;
            install_grants(&runtime.handle(), &file);
            Ok(())
        })
        .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use mesh_talk_app::trust::{evaluate_at, verified_fingerprints};

    #[test]
    fn malformed_or_unreadable_history_is_not_treated_as_a_new_installation() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("trust.json");
        assert!(
            config_store::read_account::<TrustFile>(&path)
                .unwrap()
                .is_empty()
        );
        let corrupt = b"{incomplete private history";
        std::fs::write(&path, corrupt).unwrap();
        assert!(config_store::read_account::<TrustFile>(&path).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), corrupt);
        assert!(config_store::read_account::<TrustFile>(root.path()).is_err());
    }

    #[test]
    fn legacy_history_migration_persists_changes_without_inventing_first_seen_date() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("trust.json");
        std::fs::write(
            &path,
            r#"{"contacts":{"acct":{"first_seen_fingerprint":"old","verified":true}}}"#,
        )
        .unwrap();
        let mut file = config_store::read_account::<TrustFile>(&path).unwrap();
        let (_, changed) = evaluate_at(&mut file, "acct".into(), "new".into(), 500);
        assert!(changed);
        config_store::write_account(&path, &file).unwrap();
        let mut restored = config_store::read_account::<TrustFile>(&path).unwrap();
        let (info, changed) = evaluate_at(&mut restored, "acct".into(), "new".into(), 600);
        assert!(!changed);
        assert_eq!(info.first_seen_at_ms, None);
        assert_eq!(info.device_changes.len(), 1);
        assert_eq!(info.device_changes[0].observed_at_ms, 500);
        assert_eq!(verified_fingerprints(&restored), vec!["old"]);
    }

    #[test]
    fn unsupported_malformed_or_mixed_storage_envelopes_are_errors_and_remain_untouched() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("trust.json");
        for raw in [
            r#"{"schema":3,"records":{}}"#,
            r#"{"schema":2}"#,
            r#"{"schema":2,"records":null}"#,
            r#"{"schema":2,"records":{},"contacts":{}}"#,
            r#"{"schema":2,"contacts":{}}"#,
            r#"{"records":{}}"#,
            r#"{"schema":2,"records":{},"unexpected":true}"#,
            r#"{"schema":2,"records":{"acct":{"verified":true}}}"#,
            r#"{"contacts":null}"#,
            r#"{}"#,
        ] {
            std::fs::write(&path, raw).unwrap();
            assert!(
                config_store::read_account::<TrustFile>(&path).is_err(),
                "invalid envelope accepted: {raw}"
            );
            assert_eq!(std::fs::read_to_string(&path).unwrap(), raw);
        }
    }
}
