use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Listener, Manager};

const MENU_ASSIST: &str = "assistance-pause";
const PAUSE_LABEL: &str = "Pause Network Assistance for 1 Hour";
const RESUME_LABEL: &str = "Resume Network Assistance";
const MENU_SHOW: &str = "show";
const MENU_HIDE: &str = "hide";
const MENU_QUIT: &str = "quit";
const MENU_UNREAD: &str = "unread";
const MENU_DIAGNOSTICS: &str = "diagnostics";
const MENU_SETTINGS: &str = "settings";
const MENU_ABOUT: &str = "about";
const MENU_HELP: &str = "help";
pub const TRAY_ID: &str = "mesh-talk-tray";

struct TrayMenuState<R: tauri::Runtime> {
    unread: MenuItem<R>,
    assistance: MenuItem<R>,
    navigation: std::sync::Mutex<Navigation>,
    actions: [(&'static str, &'static str, MenuItem<R>); 6],
}

// Update the receipt owner before attempting restoration. Never hold this
// lock over a window, menu or WebView operation.
#[derive(Default)]
struct Navigation {
    ticket: u64,
    pending: Option<usize>,
}
impl Navigation {
    fn begin(&mut self) -> (u64, Option<usize>) {
        self.ticket = self.ticket.wrapping_add(1);
        (self.ticket, self.pending.take())
    }
    fn mark(&mut self, ticket: u64, index: usize) -> bool {
        if ticket != self.ticket {
            return false;
        }
        self.pending = Some(index);
        true
    }
    fn acknowledge(&mut self, ticket: u64, index: usize) -> bool {
        if self.ticket != ticket || self.pending != Some(index) {
            return false;
        }
        self.pending = None;
        true
    }
}

fn unread_tray_labels(count: u32) -> (String, String) {
    if count == 0 {
        return (String::new(), "Mesh-Talk".to_string());
    }
    let title = if count > 99 {
        "99+".to_string()
    } else {
        count.to_string()
    };
    let noun = if count == 1 { "message" } else { "messages" };
    (title, format!("Mesh-Talk — {count} unread {noun}"))
}

fn unread_menu_label(count: u32) -> String {
    match count {
        0 => "No unread messages".to_string(),
        1 => "1 unread message".to_string(),
        _ => format!("{count} unread messages"),
    }
}

/// Keep the menu bar count in sync with the dock/launcher badge. macOS displays the
/// title immediately beside the tray icon; its template icon stays legible in both themes.
pub fn set_unread_count<R: tauri::Runtime>(app: &AppHandle<R>, count: u32) {
    if let Some(tray) = app.tray_by_id(TRAY_ID) {
        let (title, tooltip) = unread_tray_labels(count);
        // tray-icon 0.24.1 leaves the existing macOS title untouched for None.
        // An explicit empty string clears a previously painted unread count.
        let _ = tray.set_title(Some(title.as_str()));
        let _ = tray.set_tooltip(Some(tooltip));
        if let Some(menu) = app.try_state::<TrayMenuState<R>>() {
            let _ = menu.unread.set_text(unread_menu_label(count));
        }
    }
}

/// Tauri's native app submenu starts with the standard About panel. Keep its
/// label and siblings, but dispatch the same action as the tray's About item.
#[cfg(target_os = "macos")]
pub(crate) fn application_menu(app: &AppHandle) -> tauri::Result<Menu<tauri::Wry>> {
    let menu = Menu::default(app)?;
    if let Some(submenu) = menu.items()?.first().and_then(|item| item.as_submenu())
        && let Some(about) = submenu
            .items()?
            .first()
            .and_then(|item| item.as_predefined_menuitem())
    {
        let label = about.text()?;
        let action = MenuItem::with_id(app, MENU_ABOUT, label, true, None::<&str>)?;
        submenu.remove(about)?;
        submenu.prepend(&action)?;
    }
    Ok(menu)
}

// A failed restore cannot rely on a visible WebView to offer recovery.
// Keep the same actionable menu item and leave the unread counter alone.
fn action_label(label: &str, succeeded: bool) -> String {
    if succeeded {
        label.to_owned()
    } else {
        format!("{label} — Failed, retry")
    }
}

fn show_action_result(app: &AppHandle, action: &str, succeeded: bool) {
    if let Some(menu) = app.try_state::<TrayMenuState<tauri::Wry>>()
        && let Some((_, label, item)) = menu.actions.iter().find(|(id, _, _)| *id == action)
    {
        let _ = item.set_text(action_label(label, succeeded));
    }
}

fn restore_from_tray(app: &AppHandle) -> tauri::Result<()> {
    // Startup tolerates a missing window. An explicit tray action needs a live destination.
    crate::window_visibility::restore_main(app)?;
    app.get_webview_window("main")
        .map(|_| ())
        .ok_or(tauri::Error::WindowNotFound)
}

pub(crate) fn hide_main(app: &AppHandle) {
    let hidden = app
        .get_webview_window("main")
        .is_some_and(|view| crate::window_visibility::hide(&view.as_ref().window()).is_ok());
    show_action_result(app, MENU_HIDE, hidden);
    let _ = app.emit("main-window-hide-result", hidden);
}

/// Owned by the installed runtime. Use the earliest pause or daily allowance deadline without polling.
pub(crate) async fn observe_pause<R: tauri::Runtime>(
    app: AppHandle<R>,
    node: std::sync::Arc<mesh_talk_core::node::Node>,
    authority: crate::chat_commands::RuntimeAuthority,
) {
    loop {
        let until = node.assistance_status().pause_until;
        let current = authority.clone();
        let handle = app.clone();
        let _ = app.run_on_main_thread(move || {
            if current.current(|_| ()).is_err() {
                return;
            }
            if let Some(menu) = handle.try_state::<TrayMenuState<R>>() {
                let label = if until == 0 {
                    PAUSE_LABEL
                } else {
                    RESUME_LABEL
                };
                let _ = menu.assistance.set_text(label);
            }
            let _ = handle.emit("assistance-pause-changed", ());
        });
        node.wait_assistance_pause_change(until).await;
    }
}

fn toggle_pause(app: &AppHandle) {
    let admission = crate::runtime_admission::RuntimeAdmission::capture_current(
        &app.state::<crate::state::AppState>(),
        &app.state::<crate::chat_commands::NodeState>(),
    );
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        if let Ok(admission) = admission
            && admission
                .with_runtime(|runtime| {
                    runtime.handle().toggle_assistance_pause();
                    Ok(())
                })
                .await
                .is_ok()
        {
            return;
        }
        // A signed-out or locked session must be opened before this action.
        let _ = restore_from_tray(&app);
    });
}

/// Create the main tray icon and its native, keyboard-accessible menu.
pub fn create_system_tray(app: &AppHandle) -> tauri::Result<()> {
    let show = MenuItem::with_id(app, MENU_SHOW, "Open Mesh-Talk", true, None::<&str>)?;
    let unread = MenuItem::with_id(app, MENU_UNREAD, unread_menu_label(0), false, None::<&str>)?;
    let assistance = MenuItem::with_id(app, MENU_ASSIST, PAUSE_LABEL, true, None::<&str>)?;
    let diagnostics = MenuItem::with_id(
        app,
        MENU_DIAGNOSTICS,
        "Connection Diagnostics…",
        true,
        None::<&str>,
    )?;
    let settings = MenuItem::with_id(app, MENU_SETTINGS, "Settings…", true, None::<&str>)?;
    let about = MenuItem::with_id(app, MENU_ABOUT, "About Mesh-Talk", true, None::<&str>)?;
    let help = MenuItem::with_id(app, MENU_HELP, "Mesh-Talk Help…", true, None::<&str>)?;
    let hide = MenuItem::with_id(app, MENU_HIDE, "Hide", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, MENU_QUIT, "Quit Mesh-Talk", true, None::<&str>)?;

    let tray_menu = Menu::with_items(
        app,
        &[
            &show,
            &unread,
            &PredefinedMenuItem::separator(app)?,
            &assistance,
            &diagnostics,
            &settings,
            &help,
            &about,
            &PredefinedMenuItem::separator(app)?,
            &hide,
            &quit,
        ],
    )?;

    let mut builder = TrayIconBuilder::with_id(TRAY_ID)
        .menu(&tray_menu)
        .icon_as_template(cfg!(target_os = "macos"))
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id.as_ref() {
            MENU_ASSIST => toggle_pause(app),
            MENU_QUIT => app.exit(0),
            MENU_HIDE => hide_main(app),
            MENU_SHOW => {
                if let Err(error) = restore_from_tray(app) {
                    log::warn!("Cannot restore main window from tray: {error}");
                    show_action_result(app, MENU_SHOW, false);
                } else {
                    show_action_result(app, MENU_SHOW, true);
                }
            }
            MENU_DIAGNOSTICS | MENU_SETTINGS | MENU_ABOUT | MENU_HELP => {
                let action: &str = event.id.as_ref();
                let menu = app.state::<TrayMenuState<tauri::Wry>>();
                let Some(index) = menu.actions.iter().position(|(id, _, _)| *id == action) else {
                    return;
                };
                let (ticket, previous) = menu
                    .navigation
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .begin();
                if let Some(previous) = previous {
                    let (_, label, item) = &menu.actions[previous];
                    let _ = item.set_text(*label);
                }
                if let Err(error) = restore_from_tray(app) {
                    log::warn!("Cannot restore main window for tray navigation: {error}");
                    show_action_result(app, action, false);
                } else if menu
                    .navigation
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .mark(ticket, index)
                {
                    let (_, label, item) = &menu.actions[index];
                    let _ = item.set_text(format!("{label} — Retry if unopened"));
                    if app.emit("tray-navigate", (action, ticket)).is_err() {
                        menu.navigation
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .acknowledge(ticket, index);
                        show_action_result(app, action, false);
                    }
                }
            }
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                toggle_window_visibility(tray.app_handle());
            }
        });

    if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone());
    }

    builder.tooltip("Mesh-Talk").build(app)?;
    app.manage(TrayMenuState {
        unread,
        assistance,
        navigation: std::sync::Mutex::new(Navigation::default()),
        actions: [
            (MENU_SHOW, "Open Mesh-Talk", show),
            (MENU_HIDE, "Hide", hide),
            (MENU_SETTINGS, "Settings…", settings),
            (MENU_HELP, "Mesh-Talk Help…", help),
            (MENU_ABOUT, "About Mesh-Talk", about),
            (MENU_DIAGNOSTICS, "Connection Diagnostics…", diagnostics),
        ],
    });
    let handle = app.clone();
    app.listen("tray-handled", move |event| {
        let Ok((action, ticket)) = serde_json::from_str::<(String, u64)>(event.payload()) else {
            return;
        };
        let app = handle.clone();
        let _ = handle.run_on_main_thread(move || {
            let menu = app.state::<TrayMenuState<tauri::Wry>>();
            let Some(index) = menu.actions.iter().position(|(id, _, _)| *id == action) else {
                return;
            };
            let acknowledged = menu
                .navigation
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .acknowledge(ticket, index);
            if acknowledged {
                show_action_result(&app, &action, true);
            }
        });
    });
    Ok(())
}

/// Toggle the main window's visibility.
fn toggle_window_visibility(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main").map(|w| w.as_ref().window()) {
        match window.is_visible() {
            Ok(true) if matches!(window.is_minimized(), Ok(false)) => {
                hide_main(app);
            }
            _ => {
                if let Err(error) = restore_from_tray(app) {
                    log::warn!("Cannot restore main window on tray click: {error}");
                    show_action_result(app, MENU_SHOW, false);
                } else {
                    show_action_result(app, MENU_SHOW, true);
                }
            }
        }
    } else {
        show_action_result(app, MENU_SHOW, false);
    }
}

#[cfg(test)]
mod tests {
    use super::{unread_menu_label, unread_tray_labels};

    #[test]
    fn a_failed_restore_supersedes_even_a_same_destination_receipt() {
        let mut requests = super::Navigation::default();
        let (old, _) = requests.begin();
        assert!(requests.mark(old, 2));
        let (failed, previous) = requests.begin();
        assert_eq!(previous, Some(2));
        assert!(!requests.acknowledge(old, 2));
        assert!(!requests.acknowledge(failed, 2));
        let (retry, _) = requests.begin();
        assert!(requests.mark(retry, 2));
        assert!(!requests.acknowledge(retry, 3));
        assert!(requests.acknowledge(retry, 2));
        assert!(!requests.acknowledge(retry, 2));
    }

    #[test]
    fn failed_action_keeps_its_destination_and_clears_on_retry() {
        assert_eq!(
            super::action_label("Settings…", false),
            "Settings… — Failed, retry"
        );
        assert_eq!(super::action_label("Settings…", true), "Settings…");
    }

    #[test]
    fn unread_menu_has_a_clear_empty_state_and_singular_count() {
        assert_eq!(unread_menu_label(0), "No unread messages");
        assert_eq!(unread_menu_label(1), "1 unread message");
        assert_eq!(unread_menu_label(120), "120 unread messages");
    }

    #[test]
    fn unread_count_is_visible_beside_the_menu_bar_icon() {
        assert_eq!(
            unread_tray_labels(0),
            (String::new(), "Mesh-Talk".to_string())
        );
        assert_eq!(
            unread_tray_labels(1),
            ("1".to_string(), "Mesh-Talk — 1 unread message".to_string())
        );
        assert_eq!(
            unread_tray_labels(3),
            ("3".to_string(), "Mesh-Talk — 3 unread messages".to_string())
        );
        assert_eq!(
            unread_tray_labels(135),
            (
                "99+".to_string(),
                "Mesh-Talk — 135 unread messages".to_string()
            )
        );
    }

    #[test]
    fn startup_has_no_unhandled_config_tray_icon() {
        let context: tauri::Context<tauri::Wry> = tauri::generate_context!();
        assert!(
            context.config().app.tray_icon.is_none(),
            "Tauri auto-registers app.trayIcon before the handled tray is created"
        );
    }
}
