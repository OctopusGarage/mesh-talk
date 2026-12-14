//! A native sheet owns recent photo browsing and copying. Only the completed batch crosses IPC.
use crate::{
    chat_commands::NodeState, commands::CommandError, runtime_admission::RuntimeAdmission,
    state::AppState,
};
use std::{
    collections::HashMap,
    ffi::{CStr, CString, c_char, c_void},
    path::Path,
};
use tauri::Manager;
use tokio::sync::oneshot;

// Reserve before the first await so cancellation also covers directory creation
// and a queued main-thread presentation. Never hold the mutex across AppKit.
static REQUEST: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);
struct Request(String);
impl Request {
    fn reserve(id: &str) -> Result<Self, CommandError> {
        let mut current = REQUEST.lock().map_err(|_| invalid())?;
        if current.is_some() {
            return Err(invalid());
        }
        *current = Some(id.to_owned());
        Ok(Self(id.to_owned()))
    }
    fn cancel(id: &str) {
        if let Ok(mut slot) = REQUEST.lock()
            && slot.as_deref() == Some(id)
        {
            *slot = None;
        }
    }
}
impl Drop for Request {
    fn drop(&mut self) {
        Self::cancel(&self.0);
    }
}

type Reply = oneshot::Sender<String>;
unsafe extern "C" {
    fn mesh_pick_media(
        window: *mut c_void,
        options: *const c_char,
        context: *mut c_void,
        done: extern "C" fn(*mut c_void, *const c_char),
    );
    fn mesh_cancel_media(id: *const c_char);
}

extern "C" fn complete(context: *mut c_void, json: *const c_char) {
    // The main-thread picker consumes its callback exactly once, even on cancellation.
    let reply = unsafe { Box::from_raw(context.cast::<Reply>()) };
    // The NSString owns this NUL-terminated buffer for the duration of this call.
    let value = unsafe { CStr::from_ptr(json) }
        .to_string_lossy()
        .into_owned();
    let _ = reply.send(value);
}

fn invalid() -> CommandError {
    CommandError::Validation("media import failed".into())
}

fn staging(cache: &Path) -> Result<tempfile::TempDir, CommandError> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    let root = cache.join("pasted");
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&root)
        .map_err(|_| invalid())?;
    if !root.symlink_metadata().is_ok_and(|m| m.is_dir()) {
        return Err(invalid());
    }
    tempfile::Builder::new()
        .prefix("media-")
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir_in(root)
        .map_err(|_| invalid())
}

fn validate_batch(
    root: &Path,
    names: Vec<String>,
    images_only: bool,
) -> Result<Vec<String>, CommandError> {
    if names.len() > if images_only { 1 } else { 24 } {
        return Err(invalid());
    }
    let mut total = 0u64;
    let mut paths = Vec::new();
    for name in names {
        let file = Path::new(&name);
        if file.file_name() != Some(file.as_os_str()) {
            return Err(invalid());
        }
        let ext = file
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if !(matches!(
            ext.as_str(),
            "jpg" | "jpeg" | "png" | "gif" | "heic" | "heif" | "webp" | "avif"
        ) || !images_only && matches!(ext.as_str(), "mp4" | "m4v" | "mov"))
        {
            return Err(invalid());
        }
        let path = root.join(file);
        let meta = path.symlink_metadata().map_err(|_| invalid())?;
        total = total.saturating_add(meta.len());
        if !meta.is_file()
            || meta.len() == 0
            || total > 2 << 30
            || (images_only && total > 16 << 20)
        {
            return Err(invalid());
        }
        let path = path.to_str().ok_or_else(invalid)?.to_owned();
        if paths.contains(&path) {
            return Err(invalid());
        }
        paths.push(path);
    }
    Ok(paths)
}

#[derive(serde::Serialize)]
#[serde(untagged)]
pub(crate) enum MediaChoice {
    Files(Option<Vec<String>>),
    Phone(&'static str),
}

#[tauri::command]
pub(crate) async fn pick_mac_media(
    window: tauri::WebviewWindow,
    session: tauri::State<'_, AppState>,
    state: tauri::State<'_, NodeState>,
    owner: String,
    id: String,
    images_only: bool,
    labels: HashMap<String, String>,
) -> Result<MediaChoice, CommandError> {
    let mut lock = session.app_lock().subscribe_authorization()?;
    let mut account = session.session().subscribe_changes();
    let admission = RuntimeAdmission::capture(&session, &state, &owner)?;
    let revision = session.app_lock().authorization_revision()?;
    if id.len() != 36
        || !id.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-')
        || labels.len() > 26
        || labels.values().any(|s| s.len() > 512)
    {
        return Err(invalid());
    }
    let request = Request::reserve(&id)?;
    let cache = window.path().app_cache_dir().map_err(|_| invalid())?;
    let dir = tauri::async_runtime::spawn_blocking(move || staging(&cache))
        .await
        .map_err(|_| invalid())??;
    let config = CString::new(
        serde_json::json!({"id":id,"root":dir.path(),"imagesOnly":images_only,"labels":labels})
            .to_string(),
    )
    .map_err(|_| invalid())?;
    let (tx, rx) = oneshot::channel::<String>();
    let host = window.clone();
    window
        .run_on_main_thread(move || {
            if !REQUEST
                .lock()
                .is_ok_and(|slot| slot.as_deref() == Some(&id))
            {
                return;
            }
            if host
                .state::<AppState>()
                .app_lock()
                .with_unchanged_revision(revision, || Ok(()))
                .is_err()
            {
                return;
            }
            let Ok(parent) = host.ns_window() else { return };
            // AppKit copies the options synchronously and holds the callback until dismissal.
            unsafe {
                mesh_pick_media(
                    parent,
                    config.as_ptr(),
                    Box::into_raw(Box::new(tx)).cast(),
                    complete,
                )
            }
        })
        .map_err(|_| invalid())?;
    // No session or runtime guard is held while a person or iCloud is responding.
    let result = tokio::select! {
        result = rx => result.map_err(|_| invalid())?,
        _ = lock.changed() => {cancel_mac_media(window,request.0.clone());return Err(invalid())},
        _ = account.changed() => {cancel_mac_media(window,request.0.clone());return Err(invalid())},
    };
    admission
        .blocking_at_commit(move |runtime, admission, _| {
            if result == "phone" {
                return admission.checked_at_lock_revision(runtime, revision, || {
                    Ok(MediaChoice::Phone("phone"))
                });
            }
            let names: Option<Vec<String>> =
                serde_json::from_str(&result).map_err(|_| invalid())?;
            let paths = names
                .map(|names| validate_batch(dir.path(), names, images_only))
                .transpose()?;
            admission.checked_at_lock_revision(runtime, revision, || {
                if paths.as_ref().is_some_and(|p| !p.is_empty()) {
                    let _ = dir.keep();
                }
                Ok(MediaChoice::Files(paths))
            })
        })
        .await
}

#[tauri::command]
pub(crate) fn cancel_mac_media(window: tauri::WebviewWindow, id: String) {
    Request::cancel(&id);
    if let Ok(id) = CString::new(id) {
        // Only the matching sheet can be retired by this command.
        let _ = window.run_on_main_thread(move || unsafe { mesh_cancel_media(id.as_ptr()) });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mac_media_late_cancel_cannot_retire_new_selection() {
        let first = Request::reserve("first").unwrap();
        assert!(Request::reserve("second").is_err());
        Request::cancel("first");
        let second = Request::reserve("second").unwrap();
        drop(first);
        assert!(Request::reserve("third").is_err());
        drop(second);
    }

    #[test]
    fn mac_media_bounds_import_and_isolates_staging() {
        let cache = tempfile::tempdir().unwrap();
        let batch = staging(cache.path()).unwrap();
        let root = batch.path();
        std::fs::write(root.join("photo.heic"), b"photo").unwrap();
        std::fs::write(root.join("video.MOV"), b"video").unwrap();
        std::os::unix::fs::symlink(root.join("photo.heic"), root.join("link.jpg")).unwrap();
        for name in [
            "../photo.heic",
            "link.jpg",
            "video.MOV",
            "other.app",
            "/photo.heic",
        ] {
            assert!(validate_batch(root, vec![name.into()], true).is_err());
        }
        assert_eq!(
            validate_batch(root, vec!["photo.heic".into(), "video.MOV".into()], false)
                .unwrap()
                .len(),
            2
        );
        assert!(validate_batch(root, vec!["photo.heic".into(); 25], false).is_err());
        std::fs::File::create(root.join("huge.mp4"))
            .unwrap()
            .set_len((2 << 30) + 1)
            .unwrap();
        assert!(validate_batch(root, vec!["huge.mp4".into()], false).is_err());
        let path = root.to_owned();
        drop(batch);
        assert!(!path.exists());
    }
}
