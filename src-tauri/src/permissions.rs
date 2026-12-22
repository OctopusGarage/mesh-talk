//! Device capability checks, explicit requests and privacy settings navigation.
use crate::commands::CommandError;

#[cfg(target_os = "macos")]
unsafe extern "C" {
    fn mesh_permission_language(language: *const std::ffi::c_char);
    fn mesh_prepare_permission_guide(kind: i32);
    fn mesh_can_drag_permission(kind: i32) -> bool;
    fn mesh_permission_status(kind: i32) -> u32;
    fn mesh_request_permission(kind: i32) -> bool;
    fn mesh_set_permission_handler(changed: extern "C" fn(), notification: extern "C" fn() -> u32);
    fn mesh_permission_guide(kind: i32, zh: bool);
}

#[cfg(target_os = "macos")]
pub(crate) fn install(app: &tauri::AppHandle) {
    static APP: std::sync::OnceLock<tauri::AppHandle> = std::sync::OnceLock::new();
    extern "C" fn changed() {
        use tauri::Emitter;
        if let Some(app) = APP.get() {
            let _ = app.emit_to("main", "device-permissions-changed", ());
        }
    }
    extern "C" fn notification() -> u32 {
        APP.get().map_or(0, crate::notifications::guide_status)
    }
    if APP.set(app.clone()).is_ok() {
        // SAFETY: both callbacks are process-lifetime functions. Notification reads
        // are called only by the guide's single background worker.
        unsafe { mesh_set_permission_handler(changed, notification) };
    }
}

#[cfg(target_os = "macos")]
pub(crate) fn guide_settings(kind: i32) {
    // SAFETY: AppKit presentation is dispatched to the main queue.
    unsafe { mesh_prepare_permission_guide(kind) }
}

// Native prompts can open System Settings without any webview callback.
#[cfg(target_os = "macos")]
pub(crate) fn prepare_native_guide(selection: bool) {
    // SAFETY: only scalar arguments cross the boundary. AppKit is queued on main.
    unsafe { mesh_prepare_permission_guide(if selection { 3 } else { 1 }) }
}

#[cfg(target_os = "macos")]
pub(crate) fn dismiss_guide() {
    // SAFETY: kind zero queues dismissal on the AppKit main thread.
    unsafe { mesh_prepare_permission_guide(0) }
}

// Only the main view owns the application language. Native prompts may
// originate outside that view, so retain the language for this process only.
#[tauri::command]
pub(crate) fn permission_guide_language<R: tauri::Runtime>(
    window: tauri::WebviewWindow<R>,
    language: String,
) {
    #[cfg(target_os = "macos")]
    if window.label() == "main"
        && language.len() <= 12
        && let Ok(tag) = std::ffi::CString::new(language)
    {
        // SAFETY: the native entry copies the UTF-8 tag before returning.
        unsafe { mesh_permission_language(tag.as_ptr()) };
    }
    #[cfg(not(target_os = "macos"))]
    let _ = (window, language);
}

/// macOS Screen Recording permission (TCC) check + request, via CoreGraphics. Without this
/// permission, `screencapture` silently returns only the DESKTOP wallpaper (window content is
/// blanked) — so we must verify it up front rather than hand back a confusing desktop shot.
#[cfg(target_os = "macos")]
pub(crate) mod screen_recording {
    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGPreflightScreenCaptureAccess() -> bool;
        fn CGRequestScreenCaptureAccess() -> bool;
    }
    /// Whether this app currently holds the Screen Recording permission.
    pub fn has_access() -> bool {
        unsafe { CGPreflightScreenCaptureAccess() }
    }
    /// Register the app in (and prompt for) System Settings → Screen Recording. A fresh
    /// grant only takes effect for capture after the app is restarted.
    pub fn request_access() {
        unsafe {
            let _ = CGRequestScreenCaptureAccess();
        }
    }
}

pub(crate) fn can_drag(target: &str) -> bool {
    #[cfg(target_os = "macos")]
    return pane(target).is_some_and(|(_, kind)| {
        // SAFETY: read-only bundle and pane check with a known scalar kind.
        unsafe { mesh_can_drag_permission(kind) }
    });
    #[cfg(not(target_os = "macos"))]
    {
        let _ = target;
        false
    }
}

#[derive(serde::Serialize)]
pub(crate) struct DevicePermissions {
    #[serde(flatten)]
    statuses: std::collections::BTreeMap<&'static str, &'static str>,
    drag_targets: Vec<&'static str>,
}

#[tauri::command]
pub(crate) async fn device_permissions() -> Result<DevicePermissions, CommandError> {
    #[cfg(target_os = "macos")]
    {
        tokio::task::spawn_blocking(|| {
            let targets = [
                "screen",
                "accessibility",
                "input",
                "microphone",
                "camera",
                "speech",
                "photos",
            ];
            let statuses = targets
                .into_iter()
                .filter_map(|name| pane(name).map(|(_, kind)| (name, kind)))
                .map(|(name, kind)| {
                    // SAFETY: scalar, read-only queries with known device kinds.
                    let status = match unsafe { mesh_permission_status(kind) } {
                        1 => "granted",
                        2 => "prompt",
                        3 => "denied",
                        4 => "restricted",
                        5 => "limited",
                        6 => "unconfirmed",
                        _ => "unknown",
                    };
                    (name, status)
                })
                .collect();
            DevicePermissions {
                statuses,
                drag_targets: targets.into_iter().filter(|name| can_drag(name)).collect(),
            }
        })
        .await
        .map_err(|_| CommandError::Internal("permission check failed".into()))
    }
    #[cfg(not(target_os = "macos"))]
    Err(CommandError::InvalidInput("unsupported platform".into()))
}

fn pane(target: &str) -> Option<(&'static str, i32)> {
    match target {
        "screen" => Some(("Privacy_ScreenCapture", 1)),
        "input" => Some(("Privacy_Accessibility", 2)),
        "accessibility" => Some(("Privacy_Accessibility", 3)),
        "microphone" => Some(("Privacy_Microphone", 4)),
        "camera" => Some(("Privacy_Camera", 5)),
        "speech" => Some(("Privacy_SpeechRecognition", 6)),
        "photos" => Some(("Privacy_Photos", 7)),
        "network" => Some(("Privacy_LocalNetwork", 9)),
        _ => None,
    }
}

fn windows_pane(target: &str) -> Option<&'static str> {
    match target {
        "camera" => Some("ms-settings:privacy-webcam"),
        "microphone" => Some("ms-settings:privacy-microphone"),
        _ => None,
    }
}

#[tauri::command]
pub(crate) async fn open_device_permission<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    target: String,
    zh: bool,
    request: Option<bool>,
) -> Result<(), CommandError> {
    use tauri_plugin_opener::OpenerExt;
    crate::app_lock::reject_if_locked(&app)?;
    if cfg!(target_os = "windows")
        && let Some(url) = windows_pane(&target)
    {
        return app
            .opener()
            .open_url(url, None::<&str>)
            .map_err(|_| CommandError::Internal("cannot open privacy settings".into()));
    }
    let (name, kind) = pane(&target)
        .filter(|_| cfg!(target_os = "macos"))
        .ok_or_else(|| CommandError::InvalidInput("unsupported permission".into()))?;
    #[cfg(target_os = "macos")]
    if request == Some(true) && matches!(kind, 1 | 2) {
        let owner = app.clone();
        let handled = tokio::task::spawn_blocking(move || {
            crate::app_lock::reject_if_locked(&owner)?;
            // The two Accessibility probes can disagree. Only event posting
            // authorizes input. A stale row must not send users back to Settings.
            if kind == 2 {
                // SAFETY: read-only event posting preflight.
                return Ok::<_, CommandError>(unsafe { mesh_permission_status(kind) } == 1);
            }
            if !screen_recording::has_access() {
                crate::app_lock::reject_if_locked(&owner)?;
                prepare_native_guide(false);
                screen_recording::request_access();
            }
            // The caller refreshes the snapshot and offers explicit recovery.
            Ok(true)
        })
        .await
        .map_err(|_| CommandError::Internal("permission check failed".into()))??;
        if handled {
            return Ok(());
        }
        crate::app_lock::reject_if_locked(&app)?;
    }
    #[cfg(target_os = "macos")]
    if request == Some(true) && (4..=7).contains(&kind) {
        let notify = app.clone();
        return app
            .run_on_main_thread(move || {
                // SAFETY: native code validates the prompt state again before requesting.
                if crate::app_lock::app_locked(&notify) {
                    return;
                }
                if !unsafe { mesh_request_permission(kind) } {
                    use tauri::Emitter;
                    let _ = notify.emit_to("main", "device-permissions-changed", ());
                }
            })
            .map_err(|_| CommandError::Internal("permission request unavailable".into()));
    }
    let url = format!("x-apple.systempreferences:com.apple.preference.security?{name}");
    app.opener()
        .open_url(url, None::<&str>)
        .map_err(|_| CommandError::Internal("cannot open privacy settings".into()))?;
    #[cfg(target_os = "macos")]
    let owner = app.clone();
    #[cfg(target_os = "macos")]
    app.run_on_main_thread(move || {
        if crate::app_lock::app_locked(&owner) {
            return;
        }
        // SAFETY: AppKit work runs on the main thread with scalar inputs.
        unsafe { mesh_permission_guide(kind, zh) };
    })
    .map_err(|_| CommandError::Internal("permission guide unavailable".into()))?;
    #[cfg(not(target_os = "macos"))]
    let _ = (kind, zh, request);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_screen_and_input_offer_bundle_drag() {
        assert_eq!(pane("screen"), Some(("Privacy_ScreenCapture", 1)));
        assert_eq!(pane("input"), Some(("Privacy_Accessibility", 2)));
        assert_eq!(pane("camera"), Some(("Privacy_Camera", 5)));
        assert_eq!(pane("accessibility"), Some(("Privacy_Accessibility", 3)));
        for kind in ["photos", "microphone", "camera", "speech"] {
            assert!(pane(kind).unwrap().1 > 3);
        }
        assert_eq!(pane("network"), Some(("Privacy_LocalNetwork", 9)));
        assert_eq!(windows_pane("input"), None);
        assert_eq!(
            windows_pane("microphone"),
            Some("ms-settings:privacy-microphone")
        );
        assert_eq!(pane("file:///Applications"), None);
        for name in [
            "microphone",
            "camera",
            "speech",
            "photos",
            "network",
            "unknown",
        ] {
            assert!(!can_drag(name));
        }
        let snapshot = DevicePermissions {
            statuses: [("input", "unconfirmed"), ("accessibility", "granted")].into(),
            drag_targets: vec!["screen", "accessibility", "input"],
        };
        let payload = serde_json::to_value(snapshot).unwrap();
        assert_eq!(payload["input"], "unconfirmed");
        assert_eq!(payload["accessibility"], "granted");
        assert_eq!(payload["drag_targets"][2], "input");
    }
}
