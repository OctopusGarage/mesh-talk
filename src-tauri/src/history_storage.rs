//! Owner-authorized observation of retained transcript data.
use crate::{commands::CommandError, runtime_admission::RuntimeAdmission};
use serde::Serialize;

#[derive(Serialize)]
pub struct HistoryStorageUsage {
    bytes: u64,
    complete: bool,
}

#[tauri::command]
pub async fn history_storage_usage(
    app: tauri::State<'_, crate::state::AppState>,
    node_state: tauri::State<'_, crate::chat_commands::NodeState>,
    owner: String,
    expected_account: String,
) -> Result<HistoryStorageUsage, CommandError> {
    RuntimeAdmission::capture(&app, &node_state, &owner)?
        .blocking_at_commit(move |runtime, admission, revision| {
            if runtime.account_id() != expected_account {
                return Err(CommandError::Authorization("storage owner changed".into()));
            }
            let bytes = runtime.handle().history_data_bytes()?;
            admission.checked_at_lock_revision(runtime, revision, || {
                Ok(HistoryStorageUsage {
                    bytes,
                    complete: true,
                })
            })
        })
        .await
}
