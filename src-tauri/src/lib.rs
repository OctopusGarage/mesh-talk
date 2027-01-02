// Pragmatic, intentional lint allowances (the substantive clippy lints stay on):
//  - module_inception: test modules are `mod tests` inside `*/tests.rs`.
//  - too_many_arguments: a few constructors; refactor tracked separately.
//  - assertions_on_constants: placeholder "can construct" smoke tests.
//  - single_match: a couple of intentional single-arm matches.
//  - manual_flatten: a nested `if let Ok` loop kept for readability.
#![allow(
    clippy::module_inception,
    clippy::too_many_arguments,
    clippy::assertions_on_constants,
    clippy::single_match,
    clippy::manual_flatten
)]

// Protocol/core modules live in the `mesh_talk_core` crate; this crate is the
// Tauri desktop shell over it.
pub mod account_documents;
pub mod account_profile;
mod account_security;
mod announcement_reminders;
mod app_icon;
#[cfg(target_os = "macos")]
mod app_icon_defaults;
pub mod app_lock;
pub mod avatars;
mod background_command;
mod channel_reception;
pub mod chat_commands;
pub mod commands;
pub mod config_store;
pub mod contact_policy;
mod customization_packs;
mod desktop_exit;
mod desktop_session;
mod device_enrollment;
mod device_profile;
pub mod diagnostics;
mod drafts;
mod drive;
mod easytier_discovery;
pub mod events;
pub mod favorites;
mod google_drive;
mod history_storage;
mod image_text;
mod integrations;
mod lan_review;
mod lan_review_http;
mod linked_account;
mod linked_controller;
#[cfg(any(target_os = "macos", target_os = "windows"))]
mod linked_input;
#[cfg(any(target_os = "linux", test))]
mod linux_media_permissions;
pub mod logger;
#[cfg(target_os = "macos")]
mod mac_media;
mod marketplace;
pub mod message_favorites;
pub mod message_forwarding;
mod message_visibility;
mod network_cost;
mod notifications;
pub mod owner_commands;
pub mod perf;
mod permissions;
#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
mod power;
pub mod privacy_commands;
mod reception_host;
pub mod recovery;
mod routed_discovery;
mod runtime_admission;
mod runtime_bootstrap;
mod screenshot_shortcuts;
mod selection_overlay;
#[cfg(target_os = "macos")]
mod sensitive_clipboard;
pub mod services;
pub mod session_store;
pub mod settings;
mod shared_account_login;
mod speech;
pub mod state;
mod tailscale_discovery;
mod translation;
pub mod tray;
pub mod trust;
pub mod updates;
mod window_geometry;
mod window_visibility;

use crate::settings::SettingsState;
use crate::state::AppState;
use std::sync::Arc;
use tauri::{Manager, WindowEvent};

// Set only through the explicitly configured entry point used by the native
// evaluation example. Ordinary application startup never sets this value.
static RUNTIME_DATA_ROOT: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();
static RUNTIME_DISCOVERY_PORT: std::sync::OnceLock<u16> = std::sync::OnceLock::new();

pub(crate) fn configured_discovery_port() -> u16 {
    RUNTIME_DISCOVERY_PORT
        .get()
        .copied()
        .unwrap_or(mesh_talk_core::node::DEFAULT_DISCOVERY_PORT)
}

pub(crate) fn configured_data_root() -> Option<&'static std::path::PathBuf> {
    RUNTIME_DATA_ROOT.get()
}

/// The user's home directory, cross-platform: `HOME` on Unix/macOS, `USERPROFILE` on
/// Windows (where `HOME` is normally unset). Anchors the app's data + logs at `~/.mesh-talk`.
pub(crate) fn user_home_dir() -> Option<std::path::PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(std::path::PathBuf::from)
}

/// The app's data directory (`~/.mesh-talk`, falling back to `./.mesh-talk` if no home
/// dir is resolvable). Single source of truth for the keystore, node, and logs locations.
pub(crate) fn data_dir() -> std::path::PathBuf {
    if let Some(root) = configured_data_root() {
        return root.clone();
    }
    user_home_dir()
        .unwrap_or_else(|| std::path::PathBuf::from("."))
        .join(".mesh-talk")
}

/// Tauri application entry point. The serverless node is the whole product now;
/// it starts per-session on login (see `commands::login` → `spawn_node_runtime`).
pub fn run_tauri() {
    run_tauri_configured(None, None, |builder| builder);
}

/// Run the same desktop application with an optional explicit storage root and
/// builder extension. The native evaluation example supplies its dev-only
/// driver here; the shipping entry point supplies neither.
pub fn run_tauri_configured(
    data_root: Option<std::path::PathBuf>,
    discovery_port: Option<u16>,
    extend: impl FnOnce(tauri::Builder<tauri::Wry>) -> tauri::Builder<tauri::Wry>,
) {
    if let Some(port) = discovery_port {
        assert_ne!(port, 0, "configured discovery port must be nonzero");
        RUNTIME_DISCOVERY_PORT
            .set(port)
            .expect("runtime configured only once");
    }
    if let Some(root) = data_root {
        assert!(root.is_absolute(), "configured data root must be absolute");
        RUNTIME_DATA_ROOT
            .set(root)
            .expect("runtime configured only once");
    }
    let started = std::time::Instant::now();
    crate::diagnostics::record_desktop_start(started);
    let mut desktop_start = Some(started);
    let mut exiting = false;
    let stopped_profile = std::sync::Arc::new(desktop_exit::DesktopExit::default());
    log::info!("Starting Mesh-Talk desktop runtime");

    // Data directory + file manager (~/.mesh-talk), shared by the auth keystore.
    lazy_static::lazy_static! {
        static ref FILE_MANAGER: Arc<mesh_talk_core::storage::file_manager::FileManager> = {
            let data_path = data_dir();
            Arc::new(mesh_talk_core::storage::file_manager::FileManager::new(data_path))
        };
    }
    let _file_manager = FILE_MANAGER.clone();

    // Resolve an interrupted restore before auth can expose either new profile.
    crate::recovery::recover_interrupted_publication(&data_dir())
        .expect("recovery publication marker must be resolved before auth starts");

    // Auth (login/register) is the only stateful service the shell needs; the
    // node manages its own per-account stores out of `NodeState`.
    crate::services::auth_service::AuthService::init_global(FILE_MANAGER.as_ref().clone());
    let app_state = AppState::new(crate::services::auth_service::AuthService::global().clone());

    log::info!("No sockets are bound until a user signs in.");

    let settings_state = SettingsState::default();
    let trust_state = crate::trust::TrustState::default();
    let favorites_state = crate::favorites::FavoritesState::default();
    let avatars_state = crate::avatars::AvatarsState::default();

    let mut context = tauri::generate_context!();
    #[cfg(target_os = "windows")]
    if context.default_window_icon().is_none() {
        // Tauri 2.12 reads the icon from the executable's resources on Windows.
        // The native evaluation example does not embed those resources.
        context.set_default_window_icon(Some(
            tauri::image::Image::from_bytes(include_bytes!("../icons/icon.png"))
                .expect("bundled app icon is a valid PNG"),
        ));
    }
    if let Some(root) = configured_data_root() {
        let namespace = root
            .parent()
            .and_then(|p| p.file_name())
            .expect("fixture namespace")
            .to_string_lossy();
        context.config_mut().identifier = format!("com.mesh-talk.native-eval.{namespace}");
    }

    let builder = tauri::Builder::default()
        .register_asynchronous_uri_scheme_protocol(
            "meshvideo",
            crate::chat_commands::video_protocol,
        )
        // Single-instance MUST be the first plugin registered (Tauri requirement): its
        // callback runs in the already-running process when a second launch is attempted,
        // so we surface the existing window instead of spawning a duplicate that would
        // fight over the keystore + discovery port.
        .plugin(tauri_plugin_single_instance::init(|app, _argv, _cwd| {
            if let Err(error) = crate::window_visibility::restore_main(app) {
                log::warn!("Cannot restore main window on repeated launch: {error}");
            }
        }));
    #[cfg(target_os = "macos")]
    let builder = builder.menu(crate::tray::application_menu);
    // Extensions come after single-instance, which must remain the first plugin.
    let builder = extend(builder)
        // Restore window size/position across launches (clamps off-screen geometry).
        .plugin(
            tauri_plugin_window_state::Builder::default()
                .with_state_flags(
                    tauri_plugin_window_state::StateFlags::all()
                        & !tauri_plugin_window_state::StateFlags::VISIBLE,
                )
                .build(),
        );
    // WKWebView can expose getDisplayMedia on older macOS even though the
    // system window picker (SCContentSharingPicker) is unavailable.
    #[cfg(target_os = "macos")]
    let builder = if objc2::available!(macos = 14.0) {
        builder
    } else {
        builder.plugin(
            tauri::plugin::Builder::<tauri::Wry, ()>::new("system-window-picker")
                .js_init_script("Object.defineProperty(window, '__MESH_TALK_SYSTEM_WINDOW_PICKER__', { value: false });")
                .build(),
        )
    };
    #[cfg(not(target_os = "linux"))]
    let builder = builder.plugin(
        tauri_plugin_global_shortcut::Builder::new()
            .with_handler(crate::screenshot_shortcuts::handle_shortcut)
            .build(),
    );
    let app = builder
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        // Launch-at-login. `--hidden` is passed on autostart so a login-time launch
        // comes up straight to the tray (see the WindowEvent handler / frontend boot).
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            Some(vec!["--hidden"]),
        ))
        .setup(move |app| {
            #[cfg(target_os = "macos")]
            permissions::install(app.handle());
            #[cfg(target_os = "macos")]
            translation::chrome::start(app.state::<AppState>().inner());
            #[cfg(target_os = "macos")]
            desktop_exit::mac::install(
                app.state::<crate::chat_commands::NodeState>()
                    .inner()
                    .clone(),
                app.state::<std::sync::Arc<desktop_exit::DesktopExit>>()
                    .inner()
                    .clone(),
            )?;
            #[cfg(target_os = "windows")]
            app.manage(crate::window_visibility::ObservedMinimized::default());
            #[cfg(target_os = "linux")]
            app.manage(crate::window_visibility::HiddenPositions::default());
            if crate::logger::init_logging(app.handle()).is_err() {
                eprintln!("Mesh Talk file logging unavailable during startup");
            }
            if let Ok(cache) = app.path().app_cache_dir() {
                crate::chat_commands::clean_stale_pasted_files(&cache);
            }
            #[cfg(target_os = "linux")]
            crate::diagnostics::log_linux_graphics_configuration();
            crate::config_store::quarantine_legacy(&app.handle().clone());
            // Seed the managed settings from disk before any window/notification logic runs.
            crate::settings::load_into_state(&app.handle().clone(), &app.state::<SettingsState>())?;
            {
                let handle = app.handle().clone();
                tauri::async_runtime::spawn(async move {
                    loop {
                        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                        handle.state::<crate::app_lock::AppLock>().tick(&handle);
                        crate::screenshot_shortcuts::suspend_retired(&handle).await;
                    }
                });
            }
            crate::tray::create_system_tray(&app.handle().clone())?;

            // Chat-history retention: one app-lifetime task that periodically erases messages
            // older than the configured window. Spawned once here (not per-login) so tasks
            // don't accumulate across login/logout; it's a no-op while logged out (no node) or
            // when retention is off. An immediate prune on a tightened window is handled in
            // `set_app_settings`.
            {
                let app_handle = app.handle().clone();
                tauri::async_runtime::spawn(async move {
                    use tauri::Manager;
                    loop {
                        crate::settings::prune_running_settings(
                            &app_handle.state::<crate::state::AppState>(),
                            &app_handle.state::<crate::chat_commands::NodeState>(),
                            &app_handle.state::<SettingsState>(),
                        )
                        .await;
                        tokio::time::sleep(std::time::Duration::from_secs(3600)).await;
                    }
                });
            }

            // Frameless chrome off macOS: macOS uses the native overlay title bar (traffic
            // lights float over our content via `titleBarStyle: Overlay`), but Windows/Linux
            // would otherwise show the traditional title bar. Drop their native decorations
            // so the app provides its own (custom window controls live in the frontend).
            if let Some(window) = app.get_webview_window("main") {
                #[cfg(target_os = "linux")]
                linux_media_permissions::install(&window)?;
                #[cfg(not(target_os = "macos"))]
                let _ = window.set_decorations(false);
                // The window-state plugin restores saved pixel sizes without
                // enforcing the configured minimum. A damaged state file can
                // otherwise leave only a title-bar-height window visible.
                if let Some(config) = app.config().app.windows.iter().find(|w| w.label == "main") {
                    let scale = window.scale_factor()?;
                    let restored = window.inner_size()?.to_logical::<f64>(scale);
                    let minimum = tauri::LogicalSize::new(
                        config.min_width.unwrap_or(0.0),
                        config.min_height.unwrap_or(0.0),
                    );
                    let preferred = tauri::LogicalSize::new(config.width, config.height);
                    if let Some(repaired) =
                        crate::window_geometry::repaired_startup_size(restored, minimum, preferred)
                    {
                        log::warn!(
                            "Repairing restored main window size from {}x{} to {}x{}",
                            restored.width,
                            restored.height,
                            repaired.width,
                            repaired.height
                        );
                        window.set_size(repaired)?;
                    }
                }
            }

            // Keep the initial window hidden until its safe/authorized surface
            // is decoded. Explicit tray/single-instance visibility still wins.
            crate::window_visibility::defer_initial_presentation(
                app.handle(),
                !std::env::args().any(|argument| argument == "--hidden"),
            );

            #[cfg(debug_assertions)]
            if configured_data_root().is_none() {
                // Native evaluation uses a dedicated data root. Opening then
                // closing debug tools can leave WKWebView's split-pane size
                // behind, making viewport and window geometry disagree.
                let window = app.get_webview_window("main").unwrap();
                window.open_devtools();
                window.close_devtools();
            }
            Ok(())
        })
        // Close-to-tray: if "minimize to tray" is on, hide instead of exiting so the
        // node runtime stays alive and keeps receiving. Quit (tray menu) is the real exit.
        .on_webview_event(|webview, event| {
            if webview.label() == "main"
                && let tauri::WebviewEvent::DragDrop(tauri::DragDropEvent::Drop { paths, .. }) =
                    event
                && let Some(app) = webview.try_state::<AppState>()
            {
                crate::chat_commands::remember_forum_drop(&app, paths);
            }
        })
        .on_window_event(|window, event| {
            if window.label() == "main"
                && let WindowEvent::DragDrop(tauri::DragDropEvent::Drop { paths, .. }) = event
                && let Some(app) = window.try_state::<AppState>()
            {
                crate::chat_commands::remember_forum_drop(&app, paths);
            }
            crate::window_visibility::observe_window_event(window, event);
            #[cfg(target_os = "windows")]
            if matches!(event, WindowEvent::Resized(_) | WindowEvent::Focused(_)) {
                crate::window_visibility::publish_minimized(window);
            }
            if let WindowEvent::CloseRequested { api, .. } = event
                && window.label() == "main"
            {
                let hide = window
                    .app_handle()
                    .try_state::<SettingsState>()
                    .map(|s| s.get().minimize_to_tray)
                    .unwrap_or(true);
                if hide {
                    api.prevent_close();
                    crate::tray::hide_main(window.app_handle());
                }
            }
        })
        .manage(crate::window_visibility::MainPresentation::default())
        .manage(crate::window_visibility::InitialPresentation::new(
            !std::env::args().any(|argument| argument == "--hidden"),
        ))
        .manage(app_state.app_lock().clone())
        .manage(app_state)
        .manage(settings_state)
        .manage(crate::screenshot_shortcuts::ScreenshotShortcutState::default())
        .manage(crate::events::NotificationContextState::default())
        .manage(crate::reception_host::ReceptionHostState::default())
        .manage(trust_state)
        .manage(favorites_state)
        .manage(avatars_state)
        .manage(crate::contact_policy::HiddenContactsState::default())
        .manage(stopped_profile.clone())
        .manage(crate::chat_commands::NodeState::empty())
        .manage(crate::google_drive::DriveState::default())
        .invoke_handler({
            let handler: fn(tauri::ipc::Invoke<tauri::Wry>) -> bool = tauri::generate_handler![
                marketplace::download_marketplace_resource,
                marketplace::sources::marketplace_sources,
                app_icon::get_app_icon_theme,
                #[cfg(target_os = "macos")]
                app_icon::set_default_app_icon,
                app_icon::set_app_icon_theme,
                app_icon::create_app_icon_shortcut,
                crate::window_visibility::initial_presentation_ready,
                owner_commands::owner_node_identity,
                owner_commands::owner_roster_observation,
                owner_commands::owner_presence_if_groups_changed,
                reception_host::owner_reception_page,
                reception_host::owner_reception_ack,
                reception_host::snapshot::load_reception_snapshot,
                reception_host::snapshot::save_reception_snapshot,
                message_visibility::load_hidden_messages,
                message_visibility::set_message_hidden,
                owner_commands::owner_startup_identity,
                customization_packs::local_pack_storage,
                announcement_reminders::local_announcement_reminders,
                owner_commands::owner_create_channel,
                owner_commands::owner_personal_conversation_states,
                owner_commands::owner_delete_left_channel,
                owner_commands::owner_new_account_group_operation_id,
                owner_commands::owner_submit_account_group_control,
                owner_commands::owner_submit_account_group_text,
                owner_commands::owner_submit_account_group_sticker,
                owner_commands::owner_submit_account_group_file,
                owner_commands::owner_account_group_operation_status,
                owner_commands::owner_list_account_group_operations,
                owner_commands::owner_cancel_account_group_operation,
                owner_commands::owner_enqueue_text,
                owner_commands::owner_reveal_message,
                owner_commands::owner_reveal_image,
                image_text::owner_recognize_image_text,
                speech::voice_input,
                speech::speech_readiness,
                speech::open_speech_settings,
                permissions::permission_guide_language,
                permissions::device_permissions,
                #[cfg(target_os = "macos")]
                updates::native::permission_signing::permission_signing_status,
                #[cfg(target_os = "macos")]
                updates::native::permission_signing::change_permission_signing,
                #[cfg(target_os = "macos")]
                updates::native::permission_signing::restart_after_signing,
                permissions::open_device_permission,
                translation::conversation_translation,
                translation::relay::configure_translation_relay,
                translation::translate_message,
                #[cfg(target_os = "macos")]
                sensitive_clipboard::copy_expiring_text,
                owner_commands::owner_enqueue_channel_text,
                owner_commands::owner_enqueue_channel_sticker,
                owner_commands::owner_enqueue_channel_file,
                owner_commands::owner_enqueue_sticker,
                owner_commands::owner_enqueue_file,
                owner_commands::owner_request_dm_repair,
                owner_commands::owner_account_history,
                owner_commands::owner_delivery_statuses,
                commands::login,
                account_security::account_totp_status,
                account_security::account_totp_begin,
                account_security::account_totp_save_recovery,
                account_security::account_totp_confirm,
                account_security::account_totp_disable,
                account_security::account_totp_cancel,
                account_security::account_totp_retry_sync,
                device_enrollment::begin_device_enrollment,
                device_enrollment::probe_device_enrollment,
                device_enrollment::complete_device_enrollment,
                device_enrollment::cancel_device_enrollment,
                device_enrollment::enrollment_registration_notice,
                crate::contact_policy::get_hidden_contacts,
                crate::contact_policy::set_contact_hidden,
                crate::contact_policy::set_contact_hidden_batch,
                crate::contact_policy::delete_contact,
                crate::privacy_commands::get_privacy,
                crate::privacy_commands::get_account_binding_changes,
                crate::privacy_commands::accept_account_binding_change,
                crate::privacy_commands::set_invisible,
                crate::privacy_commands::set_privacy_allowed,
                crate::privacy_commands::set_personal_privacy,
                crate::privacy_commands::initiate_privacy_contact,
                commands::logout,
                commands::register,
                commands::rename_account,
                commands::auto_login,
                commands::retry_saved_session,
                crate::app_lock::lock_app,
                crate::app_lock::lock_status,
                crate::app_lock::unlock_app,
                crate::app_lock::note_activity,
                crate::app_lock::set_call_active,
                commands::clear_saved_session,
                commands::adopt_linked_account,
                google_drive::google_drive_available,
                google_drive::google_drive_connect,
                google_drive::google_drive_resume,
                google_drive::google_drive_forget,
                google_drive::google_drive_disconnect,
                google_drive::google_drive_progress,
                google_drive::google_drive_list,
                google_drive::google_drive_create_backup,
                google_drive::google_drive_download,
                google_drive::google_drive_inspect,
                google_drive::google_drive_restore,
                recovery::create_backup,
                recovery::prepare_backup_key,
                recovery::setup::backup_setup,
                recovery::setup::confirm_backup_key,
                recovery::setup::set_backup_destination,
                recovery::backup_status,
                recovery::inspect_backup,
                recovery::restore_backup,
                crate::chat_commands::my_id,
                crate::chat_commands::list_peers,
                crate::chat_commands::send_dm,
                crate::chat_commands::call_ice_servers,
                crate::chat_commands::send_call_signal,
                linked_controller::verify_linked_controller,
                crate::selection_overlay::selection_overlay_set_active,
                crate::selection_overlay::selection_overlay_permission,
                crate::selection_overlay::request_selection_overlay_permission,
                crate::selection_overlay::open_selection_overlay_settings,
                crate::chat_commands::owner_direct_file,
                crate::chat_commands::group_voice_member,
                crate::chat_commands::group_voice_envelope,
                crate::chat_commands::group_voice_fanout_status,
                crate::chat_commands::group_voice_fanout_candidates,
                crate::chat_commands::group_voice_fanout_open,
                crate::chat_commands::group_voice_fanout_connect,
                crate::chat_commands::group_voice_fanout_send,
                crate::chat_commands::group_voice_fanout_disconnect,
                crate::chat_commands::group_voice_fanout_close,
                crate::chat_commands::group_voice_media_grant,
                crate::chat_commands::group_voice_media_retire,
                crate::chat_commands::history,
                crate::chat_commands::account_id,
                crate::chat_commands::publish_avatar,
                crate::chat_commands::peer_profile_avatar,
                crate::chat_commands::send_to_account,
                crate::chat_commands::account_history,
                crate::chat_commands::start_linking,
                crate::chat_commands::finish_linking_preparation,
                crate::runtime_bootstrap::phone_tls::phone_gateway_settings,
                crate::runtime_bootstrap::phone_tls::revoke_phone_access,
                crate::chat_commands::start_phone_linking,
                crate::chat_commands::stop_linking,
                crate::chat_commands::link_device,
                crate::chat_commands::owner_device_setting,
                crate::chat_commands::get_device_sync_policy,
                crate::chat_commands::get_device_sync_status,
                crate::chat_commands::get_device_hostnames,
                crate::chat_commands::get_account_login_sync_status,
                crate::chat_commands::set_device_sync_category,
                crate::chat_commands::get_account_preferences,
                crate::chat_commands::set_account_preference,
                crate::chat_commands::seed_account_preference,
                crate::chat_commands::rekey_account,
                crate::chat_commands::list_accounts,
                crate::chat_commands::send_file_to_account,
                crate::chat_commands::react_account,
                crate::chat_commands::list_channels,
                crate::chat_commands::create_channel,
                crate::chat_commands::add_channel_member,
                crate::chat_commands::remove_channel_member,
                crate::chat_commands::remove_channel_account_members,
                crate::chat_commands::transfer_channel_owner,
                crate::chat_commands::leave_channel,
                crate::chat_commands::accept_channel_invite,
                crate::chat_commands::rename_channel,
                crate::chat_commands::dissolve_channel,
                crate::chat_commands::channel_members,
                crate::chat_commands::set_channel_replica_enabled,
                crate::chat_commands::group_file_sharing_status,
                crate::chat_commands::set_group_file_sharing_override,
                crate::chat_commands::set_channel_history_policy,
                crate::chat_commands::channel_metadata,
                crate::chat_commands::recall_policy,
                crate::chat_commands::change_recall_policy,
                crate::chat_commands::set_channel_cover,
                crate::chat_commands::set_channel_announcement,
                crate::chat_commands::channel_custody_statuses,
                crate::chat_commands::channel_activity,
                crate::chat_commands::send_channel_message,
                crate::chat_commands::channel_history,
                crate::chat_commands::fetch_channel_history_page,
                crate::chat_commands::send_file_dm,
                crate::chat_commands::send_file_channel,
                crate::chat_commands::save_file,
                crate::chat_commands::file_statuses,
                crate::chat_commands::group_attachment_receipts,
                crate::chat_commands::media_migration_warning,
                crate::chat_commands::attachment_receive_policy,
                crate::chat_commands::set_attachment_global_auto,
                crate::chat_commands::set_attachment_contact_auto,
                crate::chat_commands::set_attachment_group_auto,
                crate::chat_commands::set_attachment_auto_limit,
                crate::chat_commands::decide_attachment,
                crate::chat_commands::save_file_to_dir,
                crate::chat_commands::downloads::download_projection,
                crate::chat_commands::default_download_dir,
                crate::chat_commands::open_download_dir,
                crate::chat_commands::safety_number,
                crate::chat_commands::read_file,
                crate::chat_commands::read_media,
                crate::chat_commands::read_media_preview,
                crate::chat_commands::early_thumbnail,
                crate::chat_commands::open_video_reader,
                crate::chat_commands::activate_video_reader,
                crate::chat_commands::close_video_reader,
                crate::chat_commands::local_image_dimensions,
                crate::chat_commands::react_dm,
                crate::chat_commands::react_channel,
                crate::chat_commands::search,
                crate::owner_commands::owner_search_recent,
                crate::owner_commands::owner_search_context,
                crate::owner_commands::owner_follow_ups,
                crate::owner_commands::owner_set_follow_up,
                crate::owner_commands::owner_follow_up_previews,
                crate::owner_commands::owner_reaction_summaries,
                crate::lan_review::owner_preview_lan_review,
                crate::lan_review::owner_start_lan_review,
                crate::lan_review::owner_revoke_lan_review,
                crate::message_forwarding::owner_inspect_forward_messages,
                crate::message_forwarding::owner_list_forward_batches,
                crate::message_forwarding::owner_forward_messages,
                crate::message_forwarding::owner_export_forwarded_attachment,
                crate::drive::owner_drive,
                crate::drive::owner_drive_remote,
                crate::drive::owner_drive_send_copy,
                crate::message_favorites::owner_list_message_favorites,
                crate::message_favorites::owner_save_message_favorite,
                crate::message_favorites::owner_edit_message_favorite,
                crate::message_favorites::owner_remove_message_favorite,
                crate::message_favorites::owner_inspect_message_favorites,
                crate::message_favorites::owner_favorite_file_available,
                crate::message_favorites::owner_favorite_storage,
                crate::message_favorites::owner_favorite_file_status,
                crate::message_favorites::owner_retain_favorite_file,
                crate::message_favorites::owner_favorite_progress,
                crate::message_favorites::owner_set_favorite_budget,
                crate::message_favorites::owner_move_favorite_storage,
                crate::message_favorites::owner_read_favorite_file,
                crate::message_favorites::owner_save_favorite_file,
                crate::chat_commands::delete_message,
                crate::chat_commands::recall_message,
                crate::chat_commands::clear_conversation,
                crate::chat_commands::send_sticker,
                crate::chat_commands::diag_get_peers,
                crate::chat_commands::diag_network_info,
                crate::chat_commands::get_presence,
                contact_policy::observations::contact_observations,
                crate::chat_commands::rescan_peers,
                crate::chat_commands::probe_peer_endpoint,
                crate::chat_commands::register_sticker_source,
                crate::chat_commands::pending_sticker_sources,
                #[cfg(target_os = "macos")]
                mac_media::pick_mac_media,
                #[cfg(any(target_os = "macos", target_os = "windows"))]
                linked_input::watch_linked_display,
                #[cfg(any(target_os = "macos", target_os = "windows"))]
                linked_input::desktop::saved_desktop,
                #[cfg(any(target_os = "macos", target_os = "windows"))]
                linked_input::desktop::remember_desktop,
                #[cfg(any(target_os = "macos", target_os = "windows"))]
                linked_input::desktop::open_desktop,
                #[cfg(any(target_os = "macos", target_os = "windows"))]
                linked_input::desktop::desktop_frame,
                #[cfg(any(target_os = "macos", target_os = "windows"))]
                linked_input::unwatch_linked_display,
                #[cfg(any(target_os = "macos", target_os = "windows"))]
                linked_input::authorize_linked_input,
                #[cfg(any(target_os = "macos", target_os = "windows"))]
                linked_input::linked_input,
                #[cfg(any(target_os = "macos", target_os = "windows"))]
                linked_input::end_linked_input,
                #[cfg(target_os = "macos")]
                mac_media::cancel_mac_media,
                crate::chat_commands::write_camera_video,
                crate::chat_commands::write_temp_file,
                crate::chat_commands::save_whiteboard_snapshot,
                crate::chat_commands::moment_feed,
                crate::chat_commands::moment_write,
                crate::chat_commands::moment_refresh,
                crate::chat_commands::nearby_board,
                crate::chat_commands::nearby_discussion,
                crate::chat_commands::nearby_relays,
                crate::chat_commands::nearby_personal,
                crate::chat_commands::nearby_close,
                crate::chat_commands::nearby_refresh,
                crate::chat_commands::nearby_read,
                crate::chat_commands::nearby_dropped_image,
                crate::chat_commands::nearby_share,
                crate::chat_commands::nearby_bookmark,
                crate::chat_commands::nearby_stop_saved_carry,
                crate::chat_commands::nearby_remove_bookmark,
                crate::chat_commands::nearby_set_saved_note,
                crate::chat_commands::nearby_cache_bytes,
                crate::chat_commands::nearby_clear_cache,
                crate::chat_commands::nearby_favorites,
                crate::chat_commands::nearby_favorite,
                crate::chat_commands::nearby_conflicts,
                crate::chat_commands::nearby_conflict_images,
                crate::chat_commands::nearby_resolve,
                crate::chat_commands::nearby_scope,
                crate::chat_commands::nearby_watch,
                crate::chat_commands::nearby_write,
                crate::chat_commands::delete_temp_file,
                crate::chat_commands::capture_screen,
                crate::chat_commands::screenshot_available,
                crate::chat_commands::set_badge,
                crate::chat_commands::network_name,
                crate::events::set_notification_context,
                crate::notifications::notification_permission,
                crate::notifications::request_notification_permission,
                crate::notifications::open_notification_settings,
                crate::logger::get_logs_dir,
                crate::logger::get_log_file,
                crate::logger::report_ui_render_failure,
                crate::logger::report_sync_listener_failure,
                crate::logger::read_log_tail,
                crate::logger::save_log_tail,
                crate::diagnostics::env_info,
                crate::diagnostics::host_resource_sample,
                crate::diagnostics::start_host_resource_sampling,
                crate::diagnostics::stop_host_resource_sampling,
                crate::updates::check_for_update,
                crate::updates::download_update,
                crate::updates::native::prepare_update,
                crate::updates::native::install_update,
                crate::updates::cancel_update_download,
                crate::integrations::local_access::get_local_agent_access,
                crate::integrations::local_access::set_local_agent_access,
                crate::settings::get_app_settings,
                crate::settings::update_channel_preference,
                crate::settings::update_mode_preference,
                crate::settings::appearance::local_appearance,
                crate::history_storage::history_storage_usage,
                crate::settings::reconcile_account_settings,
                crate::drafts::load_conversation_drafts,
                crate::drafts::save_conversation_drafts,
                crate::drafts::publish_legacy_conversation_drafts,
                crate::settings::set_app_settings,
                crate::screenshot_shortcuts::sync_screenshot_shortcuts,
                crate::screenshot_shortcuts::suspend_screenshot_shortcuts,
                crate::screenshot_shortcuts::pause_screenshot_shortcuts,
                crate::screenshot_shortcuts::wake_screenshot_window,
                crate::trust::get_trust,
                crate::trust::mark_verified,
                crate::account_documents::get_account_documents,
                crate::account_documents::get_account_document_meta,
                crate::account_documents::read_account_document,
                crate::account_documents::reveal_private_note,
                crate::account_documents::put_account_document,
                crate::account_documents::remove_account_document,
                crate::account_documents::mark_account_message_seen,
                crate::account_documents::publish_legacy_account_controls,
                crate::account_profile::get_account_profile,
                crate::account_profile::save_account_bio,
                crate::account_profile::set_personal_status,
                crate::favorites::get_favorites,
                crate::favorites::set_favorite,
                crate::favorites::set_favorite_records,
                crate::favorites::set_alias,
                crate::favorites::set_channel_hidden,
                crate::avatars::get_avatars,
                crate::avatars::publish_legacy_avatar_overrides,
                crate::avatars::set_avatar
            ];
            move |invoke: tauri::ipc::Invoke<tauri::Wry>| {
                if invoke
                    .message
                    .webview_ref()
                    .state::<crate::app_lock::AppLock>()
                    .is_locked()
                    && !crate::app_lock::allowed_while_locked(invoke.message.command())
                {
                    invoke
                        .resolver
                        .reject(commands::CommandError::Authorization("app locked".into()));
                    true
                } else {
                    let work_name = crate::logger::capture_ipc_work_name(invoke.message.command());
                    let handled = handler(invoke);
                    crate::logger::record_ipc_work(work_name, handled);
                    handled
                }
            }
        })
        .build(context)
        .unwrap_or_else(|e| {
            // A failed launch must be a non-zero exit, not a silent success.
            log::error!("Error while running tauri application: {e}");
            std::process::exit(1);
        });
    #[cfg(target_os = "macos")]
    app_icon::restore_custom_dock_before_run(app.handle());
    app.run(move |app, event| {
        // Keep the event loop available to producers waiting on native callbacks.
        // The lifecycle guard remains held through the second exit event.
        if let tauri::RunEvent::ExitRequested { api, code, .. } = &event
            && *code != Some(tauri::RESTART_EXIT_CODE)
            && !stopped_profile.ready()
        {
            api.prevent_exit();
            if !exiting {
                exiting = true;
                let app = app.clone();
                let node = app
                    .state::<crate::chat_commands::NodeState>()
                    .inner()
                    .clone();
                let stopped = stopped_profile.clone();
                let code = code.unwrap_or(0);
                tauri::async_runtime::spawn(async move {
                    stopped.retire(&node).await;
                    app.exit(code);
                });
            }
        }
        #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
        if matches!(event, tauri::RunEvent::Ready) {
            app_icon::restore_app_icon_theme(app.clone());
        }
        if matches!(event, tauri::RunEvent::Ready)
            && let Some(started) = desktop_start.take()
        {
            crate::diagnostics::record_desktop_ready(started.elapsed());
        }
        #[cfg(target_os = "macos")]
        if matches!(event, tauri::RunEvent::Reopen { .. })
            && let Err(error) = crate::window_visibility::restore_main(app)
        {
            log::warn!("Cannot restore main window on macOS reopen: {error}");
        }
        #[cfg(not(target_os = "macos"))]
        let _ = (app, event);
    });
}
