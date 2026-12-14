use super::*;
use std::{
    collections::HashSet,
    io::Read,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

#[derive(Clone, Default)]
pub(super) struct DroppedImages(Arc<Mutex<Option<Grant>>>);
struct Grant {
    owner: (SessionLease, String),
    lock: watch::Receiver<()>,
    expires: Instant,
    paths: HashSet<PathBuf>,
}
impl DroppedImages {
    pub(super) fn clear(&self) {
        *self.0.lock().expect("forum drops lock") = None;
    }
    pub(super) fn record(
        &self,
        owner: (SessionLease, String),
        lock: watch::Receiver<()>,
        paths: &[PathBuf],
    ) {
        let grant = (!paths.is_empty() && paths.len() <= 2).then(|| Grant {
            owner,
            lock,
            expires: Instant::now() + Duration::from_secs(10),
            paths: paths.iter().cloned().collect(),
        });
        *self.0.lock().expect("forum drops lock") = grant;
    }
    pub(super) fn consume(
        &self,
        owner: &SessionLease,
        view: &str,
        path: &Path,
    ) -> Result<(), CommandError> {
        let mut guard = self.0.lock().expect("forum drops lock");
        let grant = guard.as_mut().ok_or_else(closed)?;
        if &grant.owner.0 != owner
            || grant.owner.1 != view
            || Instant::now() > grant.expires
            || grant.lock.has_changed().unwrap_or(true)
            || !grant.paths.remove(path)
        {
            return Err(closed());
        }
        if grant.paths.is_empty() {
            *guard = None;
        }
        Ok(())
    }
}
pub(crate) fn remember_forum_drop(app: &AppState, paths: &[PathBuf]) {
    if !app.app_lock().is_locked()
        && let Some(owner) = app.nearby_view.0.borrow().clone()
        && let Ok(lock) = app.app_lock().subscribe_authorization()
    {
        app.nearby_view.1.record(owner, lock, paths);
    }
}
fn read_image(path: &Path) -> Result<Vec<u8>, CommandError> {
    const MAX: u64 = 8 * 1024 * 1024;
    let invalid = || CommandError::InvalidInput("Invalid dropped image".into());
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.open(path).map_err(|_| invalid())?;
    let meta = file.metadata().map_err(|_| invalid())?;
    if !meta.is_file() || meta.len() == 0 || meta.len() > MAX {
        return Err(invalid());
    }
    let mut data = Vec::with_capacity(meta.len() as usize);
    file.take(MAX + 1)
        .read_to_end(&mut data)
        .map_err(|_| invalid())?;
    if data.len() as u64 > MAX
        || !(data.starts_with(&[255, 216, 255])
            || data.starts_with(b"\x89PNG\r\n\x1a\n")
            || (data.starts_with(b"RIFF") && data.get(8..12) == Some(b"WEBP")))
    {
        return Err(invalid());
    }
    Ok(data)
}

#[tauri::command]
pub async fn nearby_dropped_image(
    app: tauri::State<'_, AppState>,
    state: tauri::State<'_, NodeState>,
    owner: String,
    view: String,
    path: PathBuf,
) -> Result<tauri::ipc::Response, CommandError> {
    let admission = RuntimeAdmission::capture(&app, &state, &owner)?;
    let lifetime = ViewLifetime::capture(&app, &admission, &view)?;
    app.nearby_view.1.consume(admission.lease(), &view, &path)?;
    let data = tokio::task::spawn_blocking(move || read_image(&path))
        .await
        .map_err(|_| closed())??;
    admission
        .blocking(move |_, _| {
            if lifetime.view.has_changed().unwrap_or(true)
                || lifetime.lock.has_changed().unwrap_or(true)
                || lifetime.session.has_changed().unwrap_or(true)
            {
                return Err(closed());
            }
            Ok(tauri::ipc::Response::new(data))
        })
        .await
}
