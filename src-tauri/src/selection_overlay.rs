use crate::commands::{CommandError, CommandResult};
use serde::Serialize;
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Emitter, Manager, Runtime};
use tauri_plugin_opener::OpenerExt;

const SELECTION_EVENT: &str = "selection-overlay-changed";
const ACTION_EVENT: &str = "selection-overlay-action";
const OVERLAY_WINDOW_LABEL: &str = "selection-overlay";

#[derive(Clone, Default)]
pub struct SelectionOverlayState(Arc<Mutex<SelectionOverlayInner>>);

#[derive(Default)]
struct SelectionOverlayInner {
    active: bool,
    last_payload: SelectionOverlayPayload,
}

#[derive(Clone, Default, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SelectionOverlayPayload {
    pub active: bool,
    pub bundle_id: String,
    pub text: String,
    pub anchor_x: i32,
    pub anchor_y: i32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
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
    }
}

fn permission_settings_url() -> Option<&'static str> {
    if cfg!(target_os = "macos") {
        Some("x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility")
    } else {
        None
    }
}

impl SelectionOverlayState {
    fn active(&self) -> bool {
        self.0.lock().map(|inner| inner.active).unwrap_or(false)
    }

    fn set_active(&self, active: bool) {
        if let Ok(mut inner) = self.0.lock() {
            inner.active = active;
            if !active {
                inner.last_payload = SelectionOverlayPayload::default();
            }
        }
    }

    fn update(&self, next: &SelectionOverlayPayload) -> bool {
        let Ok(mut inner) = self.0.lock() else {
            return false;
        };
        if inner.last_payload == *next {
            return false;
        }
        inner.last_payload = next.clone();
        true
    }

    fn latest(&self) -> SelectionOverlayPayload {
        self.0
            .lock()
            .map(|inner| inner.last_payload.clone())
            .unwrap_or_default()
    }
}

#[tauri::command]
pub fn selection_overlay_set_active(
    app: tauri::AppHandle,
    state: tauri::State<'_, SelectionOverlayState>,
    active: bool,
) -> CommandResult<()> {
    state.set_active(active);
    if !active && let Some(window) = app.get_webview_window(OVERLAY_WINDOW_LABEL) {
        let _ = window.hide();
    }
    Ok(())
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
pub async fn selection_overlay_apply_text(text: String) -> CommandResult<()> {
    if text.chars().count() > 4000 {
        return Err(CommandError::InvalidInput(
            "selection replacement is too long".into(),
        ));
    }
    platform::apply_text(text).await
}

#[tauri::command]
pub fn selection_overlay_trigger(
    app: tauri::AppHandle,
    state: tauri::State<'_, SelectionOverlayState>,
) -> CommandResult<()> {
    let payload = state.latest();
    if !payload.active || payload.text.is_empty() {
        return Ok(());
    }
    let _ = crate::window_visibility::restore_main(&app);
    let _ = app.emit_to("main", ACTION_EVENT, payload);
    Ok(())
}

pub fn ensure_selection_overlay_window<R: Runtime>(app: &AppHandle<R>) -> tauri::Result<()> {
    if app.get_webview_window(OVERLAY_WINDOW_LABEL).is_some() {
        return Ok(());
    }
    tauri::WebviewWindowBuilder::new(
        app,
        OVERLAY_WINDOW_LABEL,
        tauri::WebviewUrl::App("index.html".into()),
    )
    .visible(false)
    .decorations(false)
    .transparent(true)
    .skip_taskbar(true)
    .always_on_top(true)
    .resizable(false)
    .inner_size(42.0, 42.0)
    .build()?;
    Ok(())
}

fn sync_overlay_window<R: Runtime>(app: &AppHandle<R>, payload: &SelectionOverlayPayload) {
    let Some(window) = app.get_webview_window(OVERLAY_WINDOW_LABEL) else {
        return;
    };
    let visible = payload.active
        && !payload.text.is_empty()
        && payload.anchor_x >= 0
        && payload.anchor_y >= 0
        && !payload.bundle_id.to_ascii_lowercase().contains("mesh-talk");
    if !visible {
        let _ = window.hide();
        return;
    }
    let x = payload.anchor_x.max(0);
    let y = payload.anchor_y.max(0);
    let _ = window.set_position(tauri::Position::Logical(tauri::LogicalPosition::new(
        x as f64, y as f64,
    )));
    let _ = window.show();
}

pub fn start_selection_overlay_monitor<R: Runtime>(app: &AppHandle<R>) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        loop {
            let state = app.state::<SelectionOverlayState>().inner().clone();
            if !state.active() {
                tokio::time::sleep(std::time::Duration::from_millis(900)).await;
                continue;
            }
            let payload = match platform::snapshot().await {
                Ok(Some(snapshot)) => snapshot,
                Ok(None) => SelectionOverlayPayload {
                    active: false,
                    bundle_id: String::new(),
                    text: String::new(),
                    anchor_x: -1,
                    anchor_y: -1,
                },
                Err(error) => {
                    log::debug!("selection overlay snapshot failed: {error}");
                    SelectionOverlayPayload {
                        active: false,
                        bundle_id: String::new(),
                        text: String::new(),
                        anchor_x: -1,
                        anchor_y: -1,
                    }
                }
            };
            sync_overlay_window(&app, &payload);
            if state.update(&payload) {
                let _ = app.emit_to("main", SELECTION_EVENT, payload);
            }
            tokio::time::sleep(std::time::Duration::from_millis(280)).await;
        }
    });
}

#[cfg(target_os = "macos")]
mod platform {
    use super::{CommandError, CommandResult, PermissionStatus, SelectionOverlayPayload};
    use crate::background_command::command;

    const DELIMITER: char = '\u{1f}';
    const SNAPSHOT_SCRIPT: &str = r#"
set _bundle to ""
set _text to ""
set _x to "-1"
set _y to "-1"
set _w to "0"
set _h to "0"
tell application "System Events"
  try
    set _front to first application process whose frontmost is true
    set _bundle to bundle identifier of _front
    set _focused to value of attribute "AXFocusedUIElement" of _front
    try
      set _text to value of attribute "AXSelectedText" of _focused
      if _text is missing value then set _text to ""
    on error
      set _text to ""
    end try
    try
      set _pos to position of _focused
      set _size to size of _focused
      if _pos is not missing value and (count of _pos) ≥ 2 then
        set _x to (item 1 of _pos as text)
        set _y to (item 2 of _pos as text)
      end if
      if _size is not missing value and (count of _size) ≥ 2 then
        set _w to (item 1 of _size as text)
        set _h to (item 2 of _size as text)
      end if
    end try
  on error
    set _bundle to ""
    set _text to ""
  end try
end tell
return _bundle & (ASCII character 31) & _text & (ASCII character 31) & _x & (ASCII character 31) & _y & (ASCII character 31) & _w & (ASCII character 31) & _h
"#;

    const APPLY_SCRIPT: &str = r#"
on run argv
  if (count of argv) is 0 then return
  set _text to item 1 of argv
  tell application "System Events"
    keystroke _text
  end tell
end run
"#;

    fn parse_snapshot(stdout: &[u8]) -> Option<SelectionOverlayPayload> {
        let out = String::from_utf8_lossy(stdout)
            .trim_end_matches('\n')
            .to_string();
        let mut parts = out.split(DELIMITER);
        let bundle_id = parts.next()?;
        let text = parts.next()?;
        let x = parts
            .next()
            .and_then(|value| value.trim().parse::<i32>().ok())
            .unwrap_or(-1);
        let y = parts
            .next()
            .and_then(|value| value.trim().parse::<i32>().ok())
            .unwrap_or(-1);
        let w = parts
            .next()
            .and_then(|value| value.trim().parse::<i32>().ok())
            .unwrap_or(0);
        let value = text.trim().to_string();
        let anchor_x = if x >= 0 { x + w + 6 } else { -1 };
        let anchor_y = if y >= 0 { y - 8 } else { -1 };
        if value.is_empty() {
            return Some(SelectionOverlayPayload {
                active: false,
                bundle_id: bundle_id.to_string(),
                text: String::new(),
                anchor_x,
                anchor_y,
            });
        }
        Some(SelectionOverlayPayload {
            active: true,
            bundle_id: bundle_id.to_string(),
            text: value,
            anchor_x,
            anchor_y,
        })
    }

    pub(super) async fn snapshot() -> Result<Option<SelectionOverlayPayload>, String> {
        let output = command("osascript")
            .arg("-e")
            .arg(SNAPSHOT_SCRIPT)
            .output()
            .await
            .map_err(|error| error.to_string())?;
        if !output.status.success() {
            return Err(String::from_utf8_lossy(&output.stderr).trim().to_string());
        }
        Ok(parse_snapshot(&output.stdout))
    }

    pub(super) async fn apply_text(text: String) -> CommandResult<()> {
        let output = command("osascript")
            .arg("-e")
            .arg(APPLY_SCRIPT)
            .arg(text)
            .output()
            .await
            .map_err(|error| CommandError::Internal(error.to_string()))?;
        if output.status.success() {
            Ok(())
        } else {
            Err(CommandError::Internal(
                String::from_utf8_lossy(&output.stderr).trim().to_string(),
            ))
        }
    }

    pub(super) fn observe_permission<R: tauri::Runtime>(
        _app: &tauri::AppHandle<R>,
        request: bool,
    ) -> PermissionStatus {
        if request {
            crate::permissions::prepare_native_guide(true);
        }
        let output = std::process::Command::new("osascript")
            .arg("-e")
            .arg(SNAPSHOT_SCRIPT)
            .output();
        let Ok(output) = output else {
            return PermissionStatus::Unknown;
        };
        if output.status.success() {
            return PermissionStatus::Granted;
        }
        let stderr = String::from_utf8_lossy(&output.stderr).to_ascii_lowercase();
        if stderr.contains("not authorized")
            || stderr.contains("not permitted")
            || stderr.contains("assistive access")
            || stderr.contains("(-1719)")
            || stderr.contains("(-1743)")
        {
            return if request {
                PermissionStatus::Prompt
            } else {
                PermissionStatus::Denied
            };
        }
        PermissionStatus::Unknown
    }
}

#[cfg(not(target_os = "macos"))]
mod platform {
    use super::{CommandError, CommandResult, PermissionStatus, SelectionOverlayPayload};

    pub(super) async fn snapshot() -> Result<Option<SelectionOverlayPayload>, String> {
        Ok(None)
    }

    pub(super) async fn apply_text(_text: String) -> CommandResult<()> {
        Err(CommandError::InvalidInput(
            "selection overlay is available only on macOS".into(),
        ))
    }

    pub(super) fn observe_permission<R: tauri::Runtime>(
        _app: &tauri::AppHandle<R>,
        _request: bool,
    ) -> PermissionStatus {
        PermissionStatus::Unknown
    }
}
