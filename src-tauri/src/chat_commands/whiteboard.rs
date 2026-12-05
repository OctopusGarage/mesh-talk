//! User-requested local export of a direct-call whiteboard.
use super::default_download_dir;
use crate::{commands::CommandError, settings::SettingsState, state::AppState};
use std::{io::Write, path::Path};

const MAX_PNG_BYTES: usize = 6 * 1024 * 1024;

#[tauri::command]
pub async fn save_whiteboard_snapshot<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    state: tauri::State<'_, AppState>,
    settings: tauri::State<'_, SettingsState>,
    owner: String,
    bytes: Vec<u8>,
) -> Result<String, CommandError> {
    let lease = state
        .session()
        .capture()
        .map_err(CommandError::Authorization)?;
    if lease.owner() != owner {
        return Err(CommandError::Authorization("session owner mismatch".into()));
    }
    let revision = state.app_lock().authorization_revision()?;
    let configured =
        crate::config_store::with_account_lease(&state, &lease, "settings.json", |_| {
            Ok(settings.get_for_owner(&owner)?.download_dir)
        })?;
    let dir = if configured.is_empty() {
        default_download_dir(app)
            .ok_or_else(|| CommandError::Validation("download folder unavailable".into()))?
    } else {
        configured
    };
    let state = state.inner().clone();
    tokio::task::spawn_blocking(move || {
        let directory = Path::new(&dir);
        let path = directory.join(format!("whiteboard-{:016x}.png", rand::random::<u64>()));
        save_png(&path, &bytes, || {
            state
                .session()
                .matching(&lease, |_| {
                    state
                        .app_lock()
                        .with_unchanged_revision(revision, || Ok(()))
                })
                .map_err(CommandError::Authorization)?
        })?;
        Ok(path.to_string_lossy().into_owned())
    })
    .await
    .map_err(|e| CommandError::Internal(e.to_string()))?
}

// The configured volume may be remote. Admission linearizes permission to start
// the next I/O step. Neither staging nor the admitted rename holds a session lock.
fn save_png(
    path: &Path,
    bytes: &[u8],
    admit: impl Fn() -> Result<(), CommandError>,
) -> Result<(), CommandError> {
    admit()?;
    let dir = path
        .parent()
        .ok_or_else(|| CommandError::InvalidInput("invalid download path".into()))?;
    let temporary = stage_png(dir, bytes)?;
    admit()?;
    temporary
        .persist_noclobber(path)
        .map_err(|e| CommandError::Io(e.to_string()))?;
    Ok(())
}

fn stage_png(dir: &Path, bytes: &[u8]) -> Result<tempfile::NamedTempFile, CommandError> {
    if bytes.len() > MAX_PNG_BYTES || !bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Err(CommandError::Validation("invalid whiteboard PNG".into()));
    }
    let mut temp =
        tempfile::NamedTempFile::new_in(dir).map_err(|e| CommandError::Io(e.to_string()))?;
    temp.write_all(bytes)
        .and_then(|()| temp.as_file().sync_all())
        .map_err(|e| CommandError::Io(e.to_string()))?;
    Ok(temp)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whiteboard_snapshot_ipc_enforces_owner_settings_and_lock_before_publishing() {
        use crate::services::{auth_service::AuthService, user::User};
        use mesh_talk_core::{
            identity::manager::IdentityManager, storage::file_manager::FileManager,
        };
        use serde_json::json;
        use std::sync::Arc;
        use tauri::Manager;

        let root = tempfile::tempdir().unwrap();
        let state = AppState::new(AuthService::new(Arc::new(IdentityManager::new(
            FileManager::new(root.path().to_owned()),
        ))));
        let settings = SettingsState::isolated(root.path().join("settings.json"));
        let app = tauri::test::mock_builder()
            .manage(settings.clone())
            .manage(state.app_lock().clone())
            .manage(state.clone())
            .invoke_handler(tauri::generate_handler![save_whiteboard_snapshot])
            .build(tauri::test::mock_context(tauri::test::noop_assets()))
            .unwrap();
        let view = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
            .build()
            .unwrap();
        let invoke = |owner: &str, bytes: &[u8]| {
            tauri::test::get_ipc_response(
                &view,
                tauri::webview::InvokeRequest {
                    cmd: "save_whiteboard_snapshot".into(),
                    callback: tauri::ipc::CallbackFn(0),
                    error: tauri::ipc::CallbackFn(1),
                    url: if cfg!(windows) {
                        "http://tauri.localhost"
                    } else {
                        "tauri://localhost"
                    }
                    .parse()
                    .unwrap(),
                    body: tauri::ipc::InvokeBody::Json(json!({ "owner": owner, "bytes": bytes })),
                    headers: Default::default(),
                    invoke_key: tauri::test::INVOKE_KEY.into(),
                },
            )
            .map(|body| body.deserialize::<String>().unwrap())
        };
        let bytes = include_bytes!("../../icons/32x32.png");
        assert_eq!(invoke("alice", bytes).unwrap_err()["kind"], "authorization");
        state.session().publish(
            "session".into(),
            User {
                user_id: "alice".into(),
                account_login_name: None,
                name: "alice".into(),
                display_name: "Alice".into(),
                address: "local".into(),
                created_at: 0,
                last_seen: 0,
                is_online: true,
            },
            "pw".into(),
        );
        assert!(
            invoke("bob", bytes)
                .unwrap_err()
                .to_string()
                .contains("session owner mismatch")
        );
        assert!(
            invoke("alice", bytes)
                .unwrap_err()
                .to_string()
                .contains("settings owner mismatch")
        );
        let dir = root.path().join("downloads");
        let config =
            crate::config_store::account_path(root.path(), "alice", "settings.json").unwrap();
        // Resolve the platform default without writing to the user's Downloads.
        settings.activate("alice").unwrap();
        let invalid = invoke("alice", b"invalid").unwrap_err().to_string();
        assert!(
            invalid.contains("invalid whiteboard PNG")
                || invalid.contains("download folder unavailable")
        );
        crate::config_store::write_account(&config, &json!({ "download_dir": dir })).unwrap();
        settings.activate("alice").unwrap();
        assert_eq!(invoke("alice", bytes).unwrap_err()["kind"], "io");
        std::fs::create_dir(&dir).unwrap();
        let saved = std::path::PathBuf::from(invoke("alice", bytes).unwrap());
        assert_eq!(saved.parent(), Some(dir.as_path()));
        assert!(
            saved
                .file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .starts_with("whiteboard-")
        );
        assert_eq!(saved.extension().unwrap(), "png");
        assert_eq!(std::fs::read(saved).unwrap(), bytes);
        crate::app_lock::lock_app(app.state(), app.state()).unwrap();
        assert_eq!(invoke("alice", bytes).unwrap_err()["message"], "app locked");
        assert_eq!(std::fs::read_dir(dir).unwrap().count(), 1);
    }

    #[test]
    fn whiteboard_png_staging_reclaims_unpublished_bytes() {
        let dir = tempfile::tempdir().unwrap();
        assert!(stage_png(dir.path(), b"other").is_err());
        assert!(stage_png(dir.path(), &vec![0; MAX_PNG_BYTES + 1]).is_err());
        let bytes = include_bytes!("../../icons/32x32.png");
        let temp = stage_png(dir.path(), bytes).unwrap();
        assert_eq!(std::fs::read(temp.path()).unwrap(), bytes);
        drop(temp);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn whiteboard_png_publication_rejects_retired_authority_and_preserves_existing_files() {
        let dir = tempfile::tempdir().unwrap();
        let bytes = include_bytes!("../../icons/32x32.png");
        let path = dir.path().join("snapshot.png");
        let deny = || Err(CommandError::Authorization("retired".into()));
        // Denial at entry precedes even access to the download directory.
        assert!(matches!(
            save_png(&dir.path().join("missing/snapshot.png"), bytes, deny),
            Err(CommandError::Authorization(_))
        ));
        let admitted = std::cell::Cell::new(false);
        assert!(
            save_png(&path, bytes, || {
                if admitted.replace(true) {
                    deny()
                } else {
                    Ok(())
                }
            })
            .is_err()
        );
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
        save_png(&path, bytes, || Ok(())).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        std::fs::write(&path, b"existing").unwrap();
        assert!(save_png(&path, bytes, || Ok(())).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"existing");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }
}
