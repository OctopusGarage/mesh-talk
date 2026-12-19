//! Read-only device capability checks and explicit privacy settings navigation.
use crate::commands::CommandError;

#[cfg(target_os = "macos")]
unsafe extern "C" {
    fn mesh_prepare_permission_guide(kind: i32);
    fn mesh_permission_flags() -> u32;
    fn mesh_permission_guide(kind: i32, zh: bool);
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

#[tauri::command]
pub(crate) async fn device_permissions() -> Result<Vec<&'static str>, CommandError> {
    #[cfg(target_os = "macos")]
    {
        tokio::task::spawn_blocking(|| {
            // SAFETY: observation only, no AppKit views or borrowed arguments.
            let flags = unsafe { mesh_permission_flags() };
            ["screen", "input", "microphone", "camera", "speech"]
                .into_iter()
                .enumerate()
                .filter_map(|(i, name)| (flags & (1 << i) != 0).then_some(name))
                .collect()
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
        "camera" => Some(("Privacy_Camera", 0)),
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
) -> Result<(), CommandError> {
    use tauri_plugin_opener::OpenerExt;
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
    let url = format!("x-apple.systempreferences:com.apple.preference.security?{name}");
    app.opener()
        .open_url(url, None::<&str>)
        .map_err(|_| CommandError::Internal("cannot open privacy settings".into()))?;
    #[cfg(target_os = "macos")]
    app.run_on_main_thread(move || {
        // SAFETY: AppKit work runs on the main thread with scalar inputs.
        unsafe { mesh_permission_guide(kind, zh) };
    })
    .map_err(|_| CommandError::Internal("permission guide unavailable".into()))?;
    #[cfg(not(target_os = "macos"))]
    let _ = (kind, zh);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_screen_and_input_offer_bundle_drag() {
        assert_eq!(pane("screen"), Some(("Privacy_ScreenCapture", 1)));
        assert_eq!(pane("input"), Some(("Privacy_Accessibility", 2)));
        assert_eq!(pane("camera"), Some(("Privacy_Camera", 0)));
        assert_eq!(windows_pane("input"), None);
        assert_eq!(
            windows_pane("microphone"),
            Some("ms-settings:privacy-microphone")
        );
        assert_eq!(pane("file:///Applications"), None);
    }
}
