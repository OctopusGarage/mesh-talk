//! Favorites IPC adapts the core collection under exact desktop-session admission.
use crate::{
    chat_commands::NodeState, commands::CommandError, runtime_admission::RuntimeAdmission,
    state::AppState,
};
use mesh_talk_core::node::{
    FavoriteMetadata, FavoriteSource, MessageFavorite, MessageFavoriteList,
};
use tauri_plugin_dialog::DialogExt;

#[tauri::command]
pub async fn owner_list_message_favorites(
    owner: String,
    query: String,
    offset: usize,
    limit: usize,
    app: tauri::State<'_, AppState>,
    node: tauri::State<'_, NodeState>,
) -> Result<MessageFavoriteList, CommandError> {
    let admission = RuntimeAdmission::capture(&app, &node, &owner)?;
    let response = admission
        .clone()
        .blocking(move |runtime, _| {
            let mut result = runtime
                .handle()
                .list_message_favorites(&query, offset, limit)
                .map_err(CommandError::from)?;
            // JSON escaping can expand a bounded binary record. Bound the actual
            // IPC representation too, and preserve continuation semantics.
            while serde_json::to_vec(&result)
                .map_err(|e| CommandError::Internal(e.to_string()))?
                .len()
                > 2 * 1024 * 1024
            {
                result.items.pop();
                result.has_more = true;
                if result.items.is_empty() {
                    return Err(CommandError::InvalidInput(
                        "favorite exceeds response byte limit".into(),
                    ));
                }
            }
            Ok(result)
        })
        .await?;
    admission.with_runtime(move |_| Ok(response)).await
}

#[tauri::command]
pub async fn owner_save_message_favorite(
    owner: String,
    source: FavoriteSource,
    metadata: FavoriteMetadata,
    app: tauri::State<'_, AppState>,
    node: tauri::State<'_, NodeState>,
) -> Result<MessageFavorite, CommandError> {
    let admission = RuntimeAdmission::capture(&app, &node, &owner)?;
    let response = admission
        .clone()
        .blocking_at_commit(move |runtime, admission, revision| {
            runtime
                .handle()
                .save_message_favorite_guarded(source, metadata, |commit| {
                    admission.authorize_at_lock_revision(runtime, revision, commit)
                })
                .map_err(CommandError::from)
        })
        .await?;
    admission.with_runtime(move |_| Ok(response)).await
}

#[tauri::command]
pub async fn owner_edit_message_favorite(
    owner: String,
    id: String,
    expected_revision: u64,
    expected_device_id: String,
    metadata: FavoriteMetadata,
    app: tauri::State<'_, AppState>,
    node: tauri::State<'_, NodeState>,
) -> Result<MessageFavorite, CommandError> {
    let admission = RuntimeAdmission::capture(&app, &node, &owner)?;
    let response = admission
        .clone()
        .blocking(move |runtime, _| {
            runtime
                .handle()
                .edit_message_favorite_guarded(
                    &id,
                    expected_revision,
                    &expected_device_id,
                    metadata,
                    |commit| commit(),
                )
                .map_err(CommandError::from)
        })
        .await?;
    admission.with_runtime(move |_| Ok(response)).await
}

#[tauri::command]
pub async fn owner_remove_message_favorite(
    owner: String,
    id: String,
    expected_revision: u64,
    expected_device_id: String,
    app: tauri::State<'_, AppState>,
    node: tauri::State<'_, NodeState>,
) -> Result<(), CommandError> {
    let admission = RuntimeAdmission::capture(&app, &node, &owner)?;
    admission
        .blocking(move |runtime, _| {
            runtime
                .handle()
                .remove_message_favorite_guarded(
                    &id,
                    expected_revision,
                    &expected_device_id,
                    |commit| commit(),
                )
                .map_err(CommandError::from)
        })
        .await
}

#[tauri::command]
pub async fn owner_inspect_message_favorites(
    owner: String,
    source: FavoriteSource,
    app: tauri::State<'_, AppState>,
    node: tauri::State<'_, NodeState>,
) -> Result<mesh_talk_core::node::FavoriteInspection, CommandError> {
    let admission = RuntimeAdmission::capture(&app, &node, &owner)?;
    let result = admission
        .clone()
        .blocking(move |runtime, _| {
            runtime
                .handle()
                .inspect_message_favorites(&source)
                .map_err(CommandError::from)
        })
        .await?;
    admission.with_runtime(move |_| Ok(result)).await
}

#[tauri::command]
pub async fn owner_favorite_file_available(
    owner: String,
    file_conv: String,
    app: tauri::State<'_, AppState>,
    node: tauri::State<'_, NodeState>,
) -> Result<bool, CommandError> {
    let admission = RuntimeAdmission::capture(&app, &node, &owner)?;
    let id = crate::chat_commands::parse_channel_id(&file_conv)?;
    admission
        .with_runtime(move |runtime| Ok(runtime.handle().favorite_file_available(id)))
        .await
}

#[tauri::command]
pub async fn owner_read_favorite_file(
    owner: String,
    file_conv: String,
    app: tauri::State<'_, AppState>,
    node: tauri::State<'_, NodeState>,
) -> Result<tauri::ipc::Response, CommandError> {
    let admission = RuntimeAdmission::capture(&app, &node, &owner)?;
    let id = crate::chat_commands::parse_channel_id(&file_conv)?;
    let bytes = admission
        .clone()
        .blocking(move |runtime, _| {
            runtime
                .handle()
                .read_favorite_file(id)
                .ok_or_else(|| CommandError::InvalidInput("favorite file unavailable".into()))
        })
        .await?;
    admission
        .with_runtime(move |runtime| {
            if !runtime.handle().favorite_file_available(id) {
                return Err(CommandError::InvalidInput(
                    "favorite file unavailable".into(),
                ));
            }
            Ok(tauri::ipc::Response::new(bytes))
        })
        .await
}

#[tauri::command]
pub async fn owner_save_favorite_file(
    owner: String,
    file_conv: String,
    dest: String,
    to_directory: bool,
    app: tauri::State<'_, AppState>,
    node: tauri::State<'_, NodeState>,
) -> Result<String, CommandError> {
    let admission = RuntimeAdmission::capture(&app, &node, &owner)?;
    let id = crate::chat_commands::parse_channel_id(&file_conv)?;
    use mesh_talk_core::node::{
        ManualExportDestination::{Directory, SelectedFile},
        ManualExportSource::Favorite,
    };
    let path = std::path::Path::new(&dest);
    let destination = if to_directory {
        Directory(path)
    } else {
        SelectedFile(path)
    };
    crate::chat_commands::downloads::save_manual_export(
        admission,
        Favorite(id),
        destination,
        |_| {},
    )
    .await
}

#[tauri::command]
pub async fn owner_favorite_file_status(
    owner: String,
    verify: Option<bool>,
    file_conv: String,
    app: tauri::State<'_, AppState>,
    node: tauri::State<'_, NodeState>,
) -> Result<&'static str, CommandError> {
    let admission = RuntimeAdmission::capture(&app, &node, &owner)?;
    let id = crate::chat_commands::parse_channel_id(&file_conv)?;
    admission
        .blocking_at_commit(move |runtime, a, rev| {
            let status = if verify == Some(true) {
                runtime.handle().verify_favorite_file(id)
            } else {
                runtime.handle().favorite_file_status(id)
            };
            a.checked_at_lock_revision(runtime, rev, || Ok(status))
        })
        .await
}

#[tauri::command]
pub async fn owner_favorite_progress(
    owner: String,
    file_conv: String,
    cancel: bool,
    app: tauri::State<'_, AppState>,
    node: tauri::State<'_, NodeState>,
) -> Result<Option<u64>, CommandError> {
    RuntimeAdmission::capture(&app, &node, &owner)?
        .with_runtime(move |r| Ok(r.handle().favorite_progress(&file_conv, cancel)))
        .await
}

#[tauri::command]
pub async fn owner_favorite_storage(
    owner: String,
    offset: Option<usize>,
    app: tauri::State<'_, AppState>,
    node: tauri::State<'_, NodeState>,
) -> Result<mesh_talk_core::node::FavoriteStorage, CommandError> {
    RuntimeAdmission::capture(&app, &node, &owner)?
        .blocking_at_commit(move |runtime, a, rev| {
            let result = runtime
                .handle()
                .favorite_storage_page(offset.unwrap_or(0))?;
            a.checked_at_lock_revision(runtime, rev, || Ok(result))
        })
        .await
}

#[tauri::command]
pub async fn owner_set_favorite_budget(
    owner: String,
    budget_bytes: Option<u64>,
    app: tauri::State<'_, AppState>,
    node: tauri::State<'_, NodeState>,
) -> Result<(), CommandError> {
    RuntimeAdmission::capture(&app, &node, &owner)?
        .blocking(move |runtime, _| Ok(runtime.handle().set_favorite_budget(budget_bytes)?))
        .await
}

async fn choose(
    pick: impl FnOnce() -> Option<tauri_plugin_dialog::FilePath> + Send + 'static,
) -> Result<Option<std::path::PathBuf>, CommandError> {
    tokio::task::spawn_blocking(move || {
        pick()
            .map(|p| {
                p.into_path()
                    .map_err(|_| CommandError::InvalidInput("select a local path".into()))
            })
            .transpose()
    })
    .await
    .map_err(|_| CommandError::Internal("file picker interrupted".into()))?
}

#[tauri::command]
pub async fn owner_move_favorite_storage<R: tauri::Runtime>(
    handle: tauri::AppHandle<R>,
    owner: String,
    app: tauri::State<'_, AppState>,
    node: tauri::State<'_, NodeState>,
) -> Result<bool, CommandError> {
    let admission = RuntimeAdmission::capture(&app, &node, &owner)?;
    let revision = app.app_lock().authorization_revision()?;
    let Some(parent) = choose(move || handle.dialog().file().blocking_pick_folder()).await? else {
        return Ok(false);
    };
    admission
        .blocking_at_commit(move |r, a, _| {
            a.checked_at_lock_revision(r, revision, || Ok(()))?;
            r.handle().move_favorite_storage(&parent, |commit| {
                a.authorize_at_lock_revision(r, revision, commit)
            })?;
            Ok(true)
        })
        .await
}

#[tauri::command]
pub async fn owner_retain_favorite_file<R: tauri::Runtime>(
    handle: tauri::AppHandle<R>,
    owner: String,
    file_conv: String,
    import_local: bool,
    app: tauri::State<'_, AppState>,
    node: tauri::State<'_, NodeState>,
) -> Result<&'static str, CommandError> {
    let admission = RuntimeAdmission::capture(&app, &node, &owner)?;
    let revision = app.app_lock().authorization_revision()?;
    let id = crate::chat_commands::parse_channel_id(&file_conv)?;
    let path = if import_local {
        choose(move || handle.dialog().file().blocking_pick_file()).await?
    } else {
        None
    };
    admission
        .blocking_at_commit(move |r, a, _| {
            a.checked_at_lock_revision(r, revision, || Ok(()))?;
            if !import_local || path.is_some() {
                r.handle()
                    .retain_favorite_file(id, path.as_deref(), |commit| {
                        a.authorize_at_lock_revision(r, revision, commit)
                    })?;
            }
            let status = r.handle().favorite_file_status(id);
            a.checked_at_lock_revision(r, revision, || Ok(status))
        })
        .await
}

#[tokio::test]
async fn favorite_picker_preserves_cancellation_and_the_selected_local_path() {
    use tauri_plugin_dialog::FilePath;
    assert!(choose(|| None).await.unwrap().is_none());
    let path = std::env::temp_dir().join("selected file");
    let selected = path.clone();
    let result = choose(move || Some(FilePath::Path(selected)))
        .await
        .unwrap();
    assert_eq!(result, Some(path));
    assert!(matches!(
        choose(|| Some(FilePath::Url("https://example.org/".parse().unwrap()))).await,
        Err(CommandError::InvalidInput(_))
    ));
}
