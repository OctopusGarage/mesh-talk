//! Opt-in continuity for a user-owned macOS installation. The app signature
//! owns the selection across restarts. Only the updater can provide new code.
use super::macos_bundle::{bundle_path, c_path, swap, unpack};
use crate::{app_lock::SensitiveAction, state::AppState};
use std::{
    ffi::{c_char, c_void},
    fs,
    os::unix::fs::PermissionsExt,
    sync::atomic::{AtomicU8, Ordering},
};
use tauri::Manager;

unsafe extern "C" {
    fn mesh_permission_signing_state() -> i32;
    fn mesh_prepare_permission_signature(
        destination: *const c_char,
        operation: i32,
        cleanup: *mut *mut c_void,
    ) -> bool;
    fn mesh_finish_permission_signature(cleanup: *mut c_void, remove: bool) -> bool;
}

const AD_HOC: i32 = 1;
const ENABLED: i32 = 2;
const NEEDS_ATTENTION: i32 = 3;
const SIGNING_ERROR: &str =
    "Could not preserve the local signing identity. Check Settings → Permissions and retry.";

// A change survives closing Settings. A later restart attempt must still go
// through the draft, transfer and call checks, even after an interrupted IPC.
static RESTART: AtomicU8 = AtomicU8::new(0);
static READING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

enum Operation<'a> {
    Install(&'a [u8]),
    Enable(&'a SensitiveAction),
    Remove(&'a SensitiveAction),
}

impl Operation<'_> {
    // Stable scalar values consumed by PermissionSigning.m.
    fn native_code(&self) -> i32 {
        match self {
            Self::Install(_) => 0,
            Self::Enable(_) => 1,
            Self::Remove(_) => 2,
        }
    }

    fn remove_identity(&self, committed: bool) -> bool {
        matches!(
            (self, committed),
            (Self::Enable(_), false) | (Self::Remove(_), true)
        )
    }
}

fn signing_state() -> i32 {
    // SAFETY: Read-only native probe with no arguments or retained callbacks.
    unsafe { mesh_permission_signing_state() }
}

fn status() -> &'static str {
    match RESTART.load(Ordering::Acquire) {
        1 => return "restart",
        2 => return "cleanup",
        _ => {}
    }
    if !super::available() || bundle_path().is_none() {
        return "unavailable";
    }
    match signing_state() {
        AD_HOC => "off",
        ENABLED => "on",
        NEEDS_ATTENTION => "repair",
        _ => "unavailable",
    }
}

fn check_main<R: tauri::Runtime>(window: &tauri::WebviewWindow<R>) -> Result<(), &'static str> {
    if window.label() != "main" || crate::app_lock::app_locked(window.app_handle()) {
        return Err("locked");
    }
    Ok(())
}

#[tauri::command]
pub(crate) async fn permission_signing_status<R: tauri::Runtime>(
    window: tauri::WebviewWindow<R>,
) -> Result<&'static str, &'static str> {
    check_main(&window)?;
    let guard = READING.try_lock().map_err(|_| "busy")?;
    tokio::task::spawn_blocking(move || {
        let _guard = guard;
        status()
    })
    .await
    .map_err(|_| "unavailable")
}

#[tauri::command]
pub(crate) async fn change_permission_signing<R: tauri::Runtime>(
    window: tauri::WebviewWindow<R>,
    state: tauri::State<'_, AppState>,
    enable: bool,
) -> Result<&'static str, &'static str> {
    check_main(&window)?;
    let guard = super::DOWNLOAD_LOCK
        .get_or_init(|| tokio::sync::Mutex::new(()))
        .try_lock()
        .map_err(|_| "busy")?;
    if !super::available() || RESTART.load(Ordering::Acquire) != 0 {
        return Err("unavailable");
    }
    let lease = state.session().capture().map_err(|_| "locked")?;
    let proof = SensitiveAction::verify(
        &state,
        &lease,
        None,
        if enable {
            "enable a local code signing identity for Mesh Talk"
        } else {
            "remove Mesh Talk’s local code signing identity"
        },
    )
    .await
    .map_err(|_| "cancelled")?;
    tokio::task::spawn_blocking(move || {
        let _guard = guard;
        proof.checked(|| Ok(())).map_err(|_| "locked")?;
        replace(if enable {
            Operation::Enable(&proof)
        } else {
            Operation::Remove(&proof)
        })?;
        Ok(status())
    })
    .await
    .map_err(|_| "failed")?
}

#[tauri::command]
pub(crate) async fn restart_after_signing<R: tauri::Runtime>(
    window: tauri::WebviewWindow<R>,
) -> Result<(), &'static str> {
    check_main(&window)?;
    if RESTART.load(Ordering::Acquire) == 0 {
        return Err("unavailable");
    }
    super::restart(window.app_handle().clone()).await;
    Ok(())
}

pub(super) fn requires_local_install() -> Result<bool, String> {
    if RESTART.load(Ordering::Acquire) != 0 {
        return Err("Restart Mesh Talk to finish changing the signing identity first".into());
    }
    install_route(signing_state())
}

fn install_route(state: i32) -> Result<bool, String> {
    match state {
        0 | AD_HOC => Ok(false),
        ENABLED => Ok(true),
        _ => Err(SIGNING_ERROR.into()),
    }
}

pub(super) fn install(verified: &[u8]) -> Result<(), String> {
    replace(Operation::Install(verified)).map_err(|_| SIGNING_ERROR.into())
}

fn replace(op: Operation<'_>) -> Result<(), &'static str> {
    let current = bundle_path().ok_or("unavailable")?;
    let parent = current.parent().ok_or("unavailable")?;
    let stage = tempfile::Builder::new()
        .prefix(".mesh-talk-")
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in(parent)
        .map_err(|_| "folder")?;
    let prepared = stage.path().join("mesh-talk.app");
    if let Operation::Install(bytes) = op {
        unpack(bytes, &prepared).map_err(|_| "archive")?;
    }
    let destination = c_path(&prepared).map_err(|_| "folder")?;
    let mut cleanup = std::ptr::null_mut();
    // SAFETY: The native worker copies the path synchronously and returns at
    // most one retained certificate. Always release it, including on failure.
    let ready = unsafe {
        mesh_prepare_permission_signature(destination.as_ptr(), op.native_code(), &mut cleanup)
    };
    let committed = ready
        && match op {
            Operation::Install(_) => swap(&current, &prepared).is_ok(),
            Operation::Enable(proof) | Operation::Remove(proof) => {
                // Only the atomic rename runs under session and lock authority.
                proof
                    .checked(|| Ok(swap(&current, &prepared).is_ok()))
                    .unwrap_or(false)
            }
        };
    let remove = op.remove_identity(committed);
    // SAFETY: This consumes exactly the optional retain from the prepare call.
    let cleaned = unsafe { mesh_finish_permission_signature(cleanup, remove) };
    if !committed {
        return Err(if cleaned { "failed" } else { "cleanup" });
    }
    if !matches!(op, Operation::Install(_)) {
        RESTART.store(if cleaned { 1 } else { 2 }, Ordering::Release);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_or_unrecognized_identity_never_selects_standard_installation() {
        assert_eq!(install_route(AD_HOC), Ok(false));
        assert_eq!(install_route(ENABLED), Ok(true));
        assert!(install_route(NEEDS_ATTENTION).is_err());
        assert!(install_route(4).is_err());
        assert!(install_route(-1).is_err());
        for committed in [false, true] {
            assert!(!Operation::Install(&[]).remove_identity(committed));
        }
    }
}
