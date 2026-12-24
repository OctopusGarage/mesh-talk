use crate::commands::{CommandError, CommandResult};
use serde::Serialize;
use tauri::Runtime;
use tauri_plugin_opener::OpenerExt;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
#[serde(rename_all = "snake_case")]
pub enum PermissionStatus {
    Granted,
    Denied,
    Prompt,
    Unknown,
}

#[derive(Clone, Serialize)]
pub struct SelectionOverlayPermission {
    status: PermissionStatus,
    platform: &'static str,
    can_open_settings: bool,
    can_drag: bool,
}

fn permission_snapshot(status: PermissionStatus) -> SelectionOverlayPermission {
    SelectionOverlayPermission {
        status,
        platform: if cfg!(target_os = "macos") {
            "macos"
        } else if cfg!(target_os = "windows") {
            "windows"
        } else if cfg!(target_os = "linux") {
            "linux"
        } else {
            "other"
        },
        can_open_settings: permission_settings_url().is_some(),
        can_drag: crate::permissions::can_drag("accessibility"),
    }
}

fn permission_settings_url() -> Option<&'static str> {
    if cfg!(target_os = "macos") {
        Some("x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility")
    } else {
        None
    }
}

#[tauri::command]
pub async fn selection_overlay_permission<R: Runtime>(
    app: tauri::AppHandle<R>,
) -> SelectionOverlayPermission {
    let status =
        tauri::async_runtime::spawn_blocking(move || platform::observe_permission(&app, false))
            .await
            .unwrap_or(PermissionStatus::Unknown);
    permission_snapshot(status)
}

#[tauri::command]
pub async fn request_selection_overlay_permission<R: Runtime>(
    app: tauri::AppHandle<R>,
) -> SelectionOverlayPermission {
    let status =
        tauri::async_runtime::spawn_blocking(move || platform::observe_permission(&app, true))
            .await
            .unwrap_or(PermissionStatus::Unknown);
    permission_snapshot(status)
}

#[tauri::command]
pub async fn open_selection_overlay_settings<R: Runtime>(
    app: tauri::AppHandle<R>,
) -> CommandResult<()> {
    crate::app_lock::reject_if_locked(&app)?;
    let url = permission_settings_url()
        .ok_or_else(|| CommandError::Internal("Open system privacy settings manually".into()))?;
    #[cfg(target_os = "macos")]
    crate::permissions::prepare_native_guide(true);
    app.opener()
        .open_url(url, None::<&str>)
        .map_err(|error| CommandError::Internal(format!("Cannot open system settings: {error}")))?;
    Ok(())
}

#[tauri::command]
pub async fn selection_overlay_set_active(
    app: tauri::AppHandle,
    active: bool,
    options: Option<String>,
) -> CommandResult<()> {
    #[cfg(target_os = "macos")]
    {
        let installed = platform::monitor(app, active, options)?;
        if !installed.await.unwrap_or(false) {
            return Err(CommandError::Internal(
                "Selection monitor unavailable".into(),
            ));
        }
    }
    #[cfg(not(target_os = "macos"))]
    let _ = (app, active, options);
    Ok(())
}

#[cfg(any(test, target_os = "macos"))]
fn valid_input(text: &str) -> bool {
    !text.trim().is_empty() && !text.contains('\0') && text.chars().count() <= 4000
}

#[cfg(target_os = "macos")]
mod platform {
    use super::*;
    use std::{
        ffi::{CStr, CString, c_char},
        sync::OnceLock,
    };
    use tauri::{Emitter, Manager};

    static APP: OnceLock<tauri::AppHandle> = OnceLock::new();
    unsafe extern "C" {
        fn mesh_selection_trusted(request: bool) -> bool;
        fn mesh_selection_monitor(enable: bool, options: *const c_char) -> bool;
        fn mesh_selection_translated(request: u64, status: i32, result: *const c_char);
    }
    pub(super) fn observe_permission<R: Runtime>(
        app: &tauri::AppHandle<R>,
        request: bool,
    ) -> PermissionStatus {
        if request && crate::app_lock::app_locked(app) {
            return PermissionStatus::Unknown;
        }
        if request && !unsafe { mesh_selection_trusted(false) } {
            crate::permissions::prepare_native_guide(true);
        }
        if unsafe { mesh_selection_trusted(request) } {
            PermissionStatus::Granted
        } else if request {
            PermissionStatus::Prompt
        } else {
            PermissionStatus::Denied
        }
    }
    #[unsafe(no_mangle)]
    extern "C" fn mesh_selection_unlocked() -> bool {
        APP.get()
            .is_some_and(|app| !app.state::<crate::app_lock::AppLock>().is_locked())
    }

    pub(super) fn suspend() {
        if let Some(app) = APP.get() {
            let _ = monitor(app.clone(), false, None);
        }
    }

    #[derive(serde::Deserialize)]
    struct Service {
        owner: String,
        account: String,
        online: crate::translation::OnlineRequest,
    }

    #[unsafe(no_mangle)]
    extern "C" fn mesh_selection_menu_unavailable() {
        if let Some(app) = APP.get().filter(|_| mesh_selection_unlocked()) {
            let _ = app.emit("selection-menu-unavailable", ());
        }
    }

    // Called on the panel's serial preference queue, never on the AppKit thread.
    #[unsafe(no_mangle)]
    extern "C" fn mesh_selection_remember(value: *const c_char) -> bool {
        #[derive(serde::Deserialize)]
        struct Change {
            owner: String,
            account: String,
            selection: crate::translation::SelectionPreference,
        }
        let Some(app) = APP.get().filter(|_| mesh_selection_unlocked()) else {
            return false;
        };
        let Ok(change) =
            serde_json::from_slice::<Change>(unsafe { CStr::from_ptr(value) }.to_bytes())
        else {
            return false;
        };
        let saved = tauri::async_runtime::block_on(crate::translation::conversation_translation(
            app.state(),
            app.state(),
            change.owner,
            change.account,
            "defaults".into(),
            None,
            None,
            None,
            Some(change.selection),
        ))
        .is_ok();
        if saved {
            // Invalidate only. The active renderer reads its own scoped preferences.
            let _ = app.emit("selection-preference-changed", ());
        }
        saved
    }

    // AppKit lends strings for the synchronous callback only. A null service
    // always means local translation. Malformed online choices fail closed.
    #[unsafe(no_mangle)]
    extern "C" fn mesh_selection_translate(
        request: u64,
        value: *const c_char,
        language: *const c_char,
        mode: u8,
        service: *const c_char,
    ) {
        if !mesh_selection_unlocked() {
            return;
        }
        let text = unsafe { CStr::from_ptr(value) }
            .to_string_lossy()
            .into_owned();
        let target = unsafe { CStr::from_ptr(language) }
            .to_string_lossy()
            .into_owned();
        let online = (!service.is_null()).then(|| {
            serde_json::from_slice::<Service>(unsafe { CStr::from_ptr(service) }.to_bytes())
        });
        tauri::async_runtime::spawn(async move {
            let (status, result) =
                if valid_input(&text) && matches!(mode, 0 | 2) && mesh_selection_unlocked() {
                    match online {
                        None => crate::translation::translate_selection(text, target, mode).await,
                        Some(Ok(choice)) if mode == 0 => {
                            let app = APP.get().expect("monitor installed");
                            crate::translation::translate_message(
                                app.state(),
                                app.state(),
                                choice.owner,
                                choice.account,
                                text,
                                target,
                                Some(0),
                                Some(choice.online),
                            )
                            .await
                            .unwrap_or_else(|_| (3, String::new()))
                        }
                        _ => (3, String::new()),
                    }
                } else {
                    (3, String::new())
                };
            if mesh_selection_unlocked() {
                let result = CString::new(result).unwrap_or_default();
                // AppKit copies the result before enqueuing a generation-checked update.
                unsafe { mesh_selection_translated(request, status, result.as_ptr()) }
            }
        });
    }
    pub(super) fn monitor(
        app: tauri::AppHandle,
        active: bool,
        options: Option<String>,
    ) -> CommandResult<tokio::sync::oneshot::Receiver<bool>> {
        APP.get_or_init(|| app.clone());
        let options = CString::new(options.unwrap_or_default()).unwrap_or_default();
        let (reply, installed) = tokio::sync::oneshot::channel();
        app.run_on_main_thread(move || {
            let ok = unsafe { mesh_selection_monitor(active, options.as_ptr()) };
            let _ = reply.send(ok);
        })
        .map_err(|_| CommandError::Internal("Selection monitor unavailable".into()))?;
        Ok(installed)
    }
}

#[cfg(not(target_os = "macos"))]
mod platform {
    pub(super) fn observe_permission<R: tauri::Runtime>(
        _: &tauri::AppHandle<R>,
        _: bool,
    ) -> super::PermissionStatus {
        super::PermissionStatus::Unknown
    }
}

#[cfg(target_os = "macos")]
pub(crate) fn suspend() {
    platform::suspend();
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn selection_bounds_preserve_unicode() {
        assert!(valid_input(&"语".repeat(4000)));
        for bad in [" ".into(), "a\0b".into(), "语".repeat(4001)] {
            assert!(!valid_input(&bad));
        }
    }
}
