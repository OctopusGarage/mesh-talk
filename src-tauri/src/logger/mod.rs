//! Logger module for Mesh-Talk application
//!
//! This module provides unified logging functionality for both frontend and backend,
//! with support for file rotation, console output, and retention management.

mod history;
mod volumes;
mod work;

use log::LevelFilter as LogLevelFilter;
use std::fs;
use std::path::Path;
use std::path::PathBuf;
use std::time::{Duration, SystemTime};
use tauri_plugin_log::{Target, TargetKind, TimezoneStrategy};

/// Maximum number of days to retain log files
const MAX_LOG_RETENTION_DAYS: u64 = 7;
pub(crate) const GRAPHICS_LOG_TARGET: &str = "mesh_talk::graphics_configuration";
pub(crate) const STARTUP_LOG_TARGET: &str = "mesh_talk::desktop_startup";

// Opt-in metadata only. No background task or timer is created by this observer.
const IPC_WORK_TARGET: &str = "mesh_talk::ipc_work";
const IPC_WORK_NAMES: usize = 256;
const IPC_WORK_WINDOW: Duration = Duration::from_secs(5);
static IPC_WORK_ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
static IPC_WORK: std::sync::OnceLock<IpcWorkObserver> = std::sync::OnceLock::new();

pub(crate) fn work_trace_enabled() -> bool {
    *IPC_WORK_ENABLED.get_or_init(|| {
        std::env::var_os("MESH_TALK_TRACE_WORK").as_deref() == Some(std::ffi::OsStr::new("1"))
    })
}

fn ipc_command_name(enabled: bool, command: &str) -> Option<String> {
    (enabled
        && !command.is_empty()
        && command.len() <= 96
        && command
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_'))
    .then(|| command.to_owned())
}

/// Capture only a bounded name before Invoke is consumed. Disabled mode allocates nothing.
pub(crate) fn capture_ipc_work_name(command: &str) -> Option<String> {
    ipc_command_name(work_trace_enabled(), command)
}

struct IpcWorkState {
    started: std::time::Instant,
    commands: std::collections::BTreeMap<String, u64>,
}
#[derive(serde::Serialize)]
struct IpcWorkSnapshot {
    window_ms: u128,
    commands: std::collections::BTreeMap<String, u64>,
    dropped: u64,
}
struct IpcWorkObserver {
    state: std::sync::Mutex<IpcWorkState>,
    dropped: std::sync::atomic::AtomicU64,
}
impl IpcWorkObserver {
    fn new(started: std::time::Instant) -> Self {
        Self {
            state: std::sync::Mutex::new(IpcWorkState {
                started,
                commands: Default::default(),
            }),
            dropped: Default::default(),
        }
    }

    fn record(
        &self,
        handled: bool,
        command: &str,
        now: std::time::Instant,
        emit: impl FnOnce(IpcWorkSnapshot),
    ) {
        if !handled {
            return;
        }
        let Ok(mut state) = self.state.try_lock() else {
            self.dropped
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            return;
        };
        if let Some(count) = state.commands.get_mut(command) {
            *count = count.saturating_add(1);
        } else if state.commands.len() < IPC_WORK_NAMES {
            state.commands.insert(command.to_owned(), 1);
        } else {
            self.dropped
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        let elapsed = now.saturating_duration_since(state.started);
        if elapsed < IPC_WORK_WINDOW {
            return;
        }
        let snapshot = IpcWorkSnapshot {
            window_ms: elapsed.as_millis(),
            commands: std::mem::take(&mut state.commands),
            dropped: self.dropped.swap(0, std::sync::atomic::Ordering::Relaxed),
        };
        state.started = now;
        drop(state);
        emit(snapshot);
    }
}

/// Counts registered dispatch attempts, not completion, success or side effects.
/// Caller must supply the generated handler's result, never a generic rejection result.
pub(crate) fn record_ipc_work(name: Option<String>, handled: bool) {
    if handled {
        mesh_talk_core::storage::work_summary::ipc();
    }
    let Some(name) = name else {
        return;
    };
    if !handled {
        return;
    }
    let now = std::time::Instant::now();
    IPC_WORK
        .get_or_init(|| IpcWorkObserver::new(now))
        .record(handled, &name, now, |snapshot| {
            if let Ok(json) = serde_json::to_string(&snapshot) {
                log::info!(target: IPC_WORK_TARGET, "ipc.work {json}");
            }
        });
}

fn configured_log_level(debug_build: bool) -> LogLevelFilter {
    if debug_build {
        LogLevelFilter::Debug
    } else {
        LogLevelFilter::Warn
    }
}

/// Get the logs directory path (~/.mesh-talk/logs/)
fn get_mesh_talk_logs_dir() -> Result<PathBuf, Box<dyn std::error::Error>> {
    let logs_dir = crate::data_dir().join("logs");
    fs::create_dir_all(&logs_dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&logs_dir, fs::Permissions::from_mode(0o700))?;
    }
    Ok(logs_dir)
}

/// Initialize the logging system
pub fn init_logging(app_handle: &tauri::AppHandle) -> Result<(), Box<dyn std::error::Error>> {
    // Get the custom logs directory (~/.mesh-talk/logs/)
    let logs_dir = get_mesh_talk_logs_dir()?;

    // Clean up old log files
    cleanup_old_logs(&logs_dir, MAX_LOG_RETENTION_DAYS)?;

    let (builder, migration_failed) = prepare_logger(logs_dir, cfg!(debug_assertions));
    app_handle.plugin(builder.build())?;
    work::install();
    if migration_failed {
        log::warn!("Legacy log archive migration incomplete");
    }
    Ok(())
}

// Retained archives are optional. A migration failure cannot veto the live writer.
fn prepare_logger(logs_dir: PathBuf, debug_build: bool) -> (tauri_plugin_log::Builder, bool) {
    let migration_failed = history::adopt_legacy_archives(&logs_dir).is_err();
    (desktop_logger(logs_dir, debug_build), migration_failed)
}

fn desktop_logger(logs_dir: PathBuf, debug_build: bool) -> tauri_plugin_log::Builder {
    let mut targets = vec![Target::new(TargetKind::Dispatch(volumes::dispatch(
        logs_dir,
    )))];
    if debug_build {
        targets.push(Target::new(TargetKind::Stdout));
    }
    tauri_plugin_log::Builder::new()
        .targets(targets)
        .level(configured_log_level(debug_build))
        .level_for(
            mesh_talk_core::storage::SQL_WORK_TARGET,
            LogLevelFilter::Info,
        )
        .level_for(
            mesh_talk_core::postoffice::diagnostics::HEALTH_TARGET,
            LogLevelFilter::Info,
        )
        .level_for(GRAPHICS_LOG_TARGET, LogLevelFilter::Info)
        .level_for(STARTUP_LOG_TARGET, LogLevelFilter::Info)
        .level_for(work::TARGET, LogLevelFilter::Info)
        .level_for(
            IPC_WORK_TARGET,
            if work_trace_enabled() {
                LogLevelFilter::Info
            } else {
                LogLevelFilter::Warn
            },
        )
        .level_for("mesh_talk_core::node::node", LogLevelFilter::Info)
        .level_for("mesh_talk_core::runtime_startup", LogLevelFilter::Info)
        .timezone_strategy(TimezoneStrategy::UseLocal)
}

/// Clean up log files older than the specified number of days
fn cleanup_old_logs(logs_dir: &Path, max_days: u64) -> Result<(), std::io::Error> {
    let cutoff_time = SystemTime::now() - Duration::from_secs(max_days * 24 * 60 * 60);

    if let Ok(entries) = fs::read_dir(logs_dir) {
        for entry in entries {
            if let Ok(entry) = entry {
                let path = entry.path();

                // Only process files with .log extension
                if path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .is_some_and(history::owned)
                    && let Ok(metadata) = fs::metadata(&path)
                    && let Ok(modified) = metadata.modified()
                    && modified < cutoff_time
                {
                    // Delete old log file
                    let _ = fs::remove_file(&path);
                }
            }
        }
    }

    Ok(())
}

/// Get the path to the logs directory
pub fn get_logs_directory(
    _app_handle: &tauri::AppHandle,
) -> Result<std::path::PathBuf, tauri::Error> {
    get_mesh_talk_logs_dir().map_err(|e| tauri::Error::from(std::io::Error::other(e.to_string())))
}

/// Get the current log file path
pub fn get_current_log_file(
    _app_handle: &tauri::AppHandle,
) -> Result<std::path::PathBuf, tauri::Error> {
    let logs_dir = get_logs_directory(_app_handle)?;
    Ok(logs_dir.join("mesh-talk.log"))
}

/// The logs directory, as a string (for the Diagnostics "Reveal logs folder" button).
#[tauri::command]
pub fn get_logs_dir(app_handle: tauri::AppHandle) -> Result<String, crate::commands::CommandError> {
    let dir = get_logs_directory(&app_handle).map_err(|e| e.to_string())?;
    Ok(dir.to_string_lossy().into_owned())
}

/// The current log file path, as a string.
#[tauri::command]
pub fn get_log_file(app_handle: tauri::AppHandle) -> Result<String, crate::commands::CommandError> {
    let file = get_current_log_file(&app_handle).map_err(|e| e.to_string())?;
    Ok(file.to_string_lossy().into_owned())
}

/// Read up to 64 KiB across retained volumes for the local raw preview.
#[tauri::command]
pub async fn read_log_tail(
    app_handle: tauri::AppHandle,
    app: tauri::State<'_, crate::state::AppState>,
) -> Result<String, crate::commands::CommandError> {
    let authority = crate::diagnostics::DiagnosticsAuthority::capture(&app)?;
    let tail = tokio::task::spawn_blocking(move || read_log_tail_blocking(&app_handle))
        .await
        .map_err(|e| {
            crate::commands::CommandError::Internal(format!("log worker failed: {e}"))
        })??;
    authority.checked(|| Ok(tail.text))
}

fn read_log_tail_blocking(
    app_handle: &tauri::AppHandle,
) -> Result<history::Sample, crate::commands::CommandError> {
    let dir = get_logs_directory(app_handle).map_err(|e| e.to_string())?;
    history::tail(&dir).map_err(|e| e.to_string().into())
}

/// Save the requested fixed-field summary or the legacy raw tail after authorization.
#[tauri::command]
pub async fn save_log_tail(
    app_handle: tauri::AppHandle,
    dest: String,
    summary: Option<bool>,
    app: tauri::State<'_, crate::state::AppState>,
) -> Result<(), crate::commands::CommandError> {
    let authority = crate::diagnostics::DiagnosticsAuthority::capture(&app)?;
    tokio::task::spawn_blocking(move || {
        let tail = read_log_tail_blocking(&app_handle)?;
        let output = if summary.unwrap_or(false) {
            history::report(&tail)
        } else {
            tail.text
        };
        authority.checked(|| Ok(()))?;
        fs::write(&dest, output).map_err(|e| e.to_string())?;
        Ok(())
    })
    .await
    .map_err(|e| crate::commands::CommandError::Internal(format!("log worker failed: {e}")))?
}

#[tauri::command]
pub fn report_sync_listener_failure() {
    static REPORTED: std::sync::Once = std::sync::Once::new();
    REPORTED.call_once(|| log::warn!(target: "mesh_talk::ui", "sync_listener_failed"));
}

#[tauri::command]
pub fn report_ui_render_failure() {
    static REPORTED: std::sync::Once = std::sync::Once::new();
    REPORTED.call_once(|| log::error!(target: "mesh_talk::ui", "render_failed"));
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::File;
    use std::io::Write;
    use tempfile::TempDir;

    #[test]
    fn ipc_work_observer_bounds_names_and_disabled_capture() {
        assert!(ipc_command_name(false, "get_avatars").is_none());
        assert!(ipc_command_name(true, "payload:secret").is_none());
        assert!(ipc_command_name(true, &"a".repeat(97)).is_none());
        assert_eq!(
            ipc_command_name(true, "get_avatars").as_deref(),
            Some("get_avatars")
        );
    }

    #[test]
    fn ipc_work_observer_counts_only_handled_and_emits_after_unlock() {
        let start = std::time::Instant::now();
        let observer = IpcWorkObserver::new(start);
        let mut snapshots = Vec::new();
        observer.record(false, "unknown", start, |_| panic!("unhandled"));
        observer.record(true, "get_avatars", start, |_| panic!("early"));
        observer.record(true, "get_avatars", start + IPC_WORK_WINDOW, |snapshot| {
            assert!(
                observer.state.try_lock().is_ok(),
                "emit must not own observer lock"
            );
            observer.record(true, "reentrant", start + IPC_WORK_WINDOW, |_| {
                panic!("early reentry")
            });
            snapshots.push(snapshot);
        });
        observer.record(
            true,
            "get_avatars",
            start + IPC_WORK_WINDOW * 2,
            |snapshot| {
                assert_eq!(snapshot.commands.get("reentrant"), Some(&1));
            },
        );
        assert_eq!(snapshots.len(), 1);
        assert_eq!(snapshots[0].commands.get("get_avatars"), Some(&2));
        assert!(!snapshots[0].commands.contains_key("unknown"));
        assert_eq!(snapshots[0].dropped, 0);
    }

    #[test]
    fn ipc_work_observer_reports_capacity_and_contention_without_waiting() {
        let start = std::time::Instant::now();
        let observer = IpcWorkObserver::new(start);
        for index in 0..IPC_WORK_NAMES {
            observer.record(true, &format!("command_{index}"), start, |_| {
                panic!("early")
            });
        }
        observer.record(true, "overflow", start, |_| panic!("early"));
        let held = observer.state.lock().unwrap();
        observer.record(true, "get_avatars", start, |_| panic!("held"));
        drop(held);
        observer.record(true, "command_0", start + IPC_WORK_WINDOW, |snapshot| {
            assert_eq!(snapshot.commands.len(), IPC_WORK_NAMES);
            assert_eq!(snapshot.commands.get("command_0"), Some(&2));
            assert_eq!(snapshot.dropped, 2);
        });
    }

    #[test]
    fn release_logging_keeps_only_warnings_and_errors() {
        assert_eq!(configured_log_level(false), LogLevelFilter::Warn);
        assert_eq!(configured_log_level(true), LogLevelFilter::Debug);
    }

    #[test]
    fn migration_failure_still_installs_a_working_writer_and_exports_new_records() {
        let root = TempDir::new().unwrap();
        let dir = root.path().join("logs");
        // Simulate a temporarily unavailable directory during the legacy scan.
        let (builder, failed) = prepare_logger(dir.clone(), false);
        assert!(failed);
        fs::create_dir(&dir).unwrap();
        fs::create_dir(dir.join(volumes::PREVIOUS)).unwrap();
        let app = tauri::test::mock_app();
        let (_, _, writer) = builder.split(app.handle()).unwrap();
        assert!(
            writer.enabled(
                &log::Metadata::builder()
                    .level(log::Level::Info)
                    .target(work::TARGET)
                    .build()
            )
        );
        writer.log(
            &log::Record::builder()
                .level(log::Level::Error)
                .target("test")
                .args(format_args!("current-session-error"))
                .build(),
        );
        let sample = history::tail(&dir).unwrap();
        assert!(sample.text.contains("current-session-error"));
        let report = history::report(&sample);
        assert!(report.contains("Errors: 1"));
        assert!(report.contains("Unreadable archives skipped: 1"));
    }

    #[cfg(unix)]
    #[test]
    fn inaccessible_archive_slot_preserves_legacy_file_for_next_startup() {
        let root = TempDir::new().unwrap();
        let legacy = root.path().join("mesh-talk_2025-01-01_00-00-00.log");
        let slot = root.path().join(volumes::PREVIOUS);
        fs::write(&legacy, "old-session\n").unwrap();
        std::os::unix::fs::symlink(volumes::PREVIOUS, &slot).unwrap();
        let (builder, failed) = prepare_logger(root.path().into(), false);
        assert!(failed);
        let app = tauri::test::mock_app();
        let (_, _, writer) = builder.split(app.handle()).unwrap();
        writer.log(
            &log::Record::builder()
                .level(log::Level::Warn)
                .target("test")
                .args(format_args!("new-session"))
                .build(),
        );
        assert!(
            history::tail(root.path())
                .unwrap()
                .text
                .contains("new-session")
        );
        assert!(legacy.is_file());
        fs::remove_file(&slot).unwrap();
        assert!(!prepare_logger(root.path().into(), false).1);
        assert_eq!(fs::read_to_string(slot).unwrap(), "old-session\n");
    }

    #[test]
    fn sdk_warning_reaches_release_file_and_redacted_summary_once() {
        let dir = TempDir::new().unwrap();
        let app = tauri::test::mock_app();
        let (_, _, writer) = desktop_logger(dir.path().into(), false)
            .split(app.handle())
            .unwrap();
        for (target, level, message) in [
            (
                "mesh_storage::record_log",
                log::Level::Warn,
                "private local context",
            ),
            ("mesh_connect::net", log::Level::Debug, "private address"),
            ("mesh_talk::ui", log::Level::Warn, "sync_listener_failed"),
        ] {
            writer.log(
                &log::Record::builder()
                    .target(target)
                    .level(level)
                    .args(format_args!("{message}"))
                    .build(),
            );
        }
        let sample = history::tail(dir.path()).unwrap();
        assert_eq!(sample.text.matches("private local context").count(), 1);
        assert!(!sample.text.contains("private address"));
        let report = history::report(&sample);
        assert!(report.contains("Recognized records: 2\nWarnings: 2\nErrors: 0"));
        assert!(report.contains("Sync listener failure observed: yes"));
        assert!(!report.contains("private"));
    }

    #[test]
    fn production_writer_retains_archives_and_exports_context_after_rollover() {
        let directory = TempDir::new().unwrap();
        let app = tauri::test::mock_app();
        let (_, _, writer) = desktop_logger(directory.path().into(), false)
            .split(app.handle())
            .unwrap();
        // Large records exercise the real plugin without changing the product threshold.
        let padding = "a".repeat(7900);
        for generation in ["A", "B", "C", "D", "E"] {
            for _ in 0..5 {
                writer.log(
                    &log::Record::builder()
                        .level(log::Level::Warn)
                        .target("test")
                        .args(format_args!("generation-{generation} {padding}"))
                        .build(),
                );
            }
        }
        writer.log(
            &log::Record::builder()
                .level(log::Level::Error)
                .target("mesh_talk::ui")
                .args(format_args!("render_failed"))
                .build(),
        );
        writer.flush();
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 3);
        let tail = history::tail(directory.path()).unwrap();
        for (file, marker) in [
            ("mesh-talk.log", "E"),
            (volumes::PREVIOUS, "D"),
            (volumes::OLDER, "C"),
        ] {
            assert!(
                fs::read_to_string(directory.path().join(file))
                    .unwrap()
                    .contains(&format!("generation-{marker}"))
            );
        }
        assert!(tail.text.contains("generation-D"));
        assert!(history::report(&tail).contains("UI render failure observed: yes"));
    }

    #[test]
    fn test_cleanup_old_logs() {
        let temp_dir = TempDir::new().unwrap();
        let logs_dir = temp_dir.path().join("logs");
        fs::create_dir_all(&logs_dir).unwrap();

        // Create a log file that should be kept (recent)
        let new_file = logs_dir.join("mesh-talk.log");
        let mut file = File::create(&new_file).unwrap();
        writeln!(file, "new log content").unwrap();

        let old_file = logs_dir.join("mesh-talk_2025-01-01_00-00-00.log");
        let unrelated = logs_dir.join("user-export.log");
        for path in [&old_file, &unrelated] {
            File::create(path)
                .unwrap()
                .set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(100))
                .unwrap();
        }

        // Run cleanup
        cleanup_old_logs(&logs_dir, 7).unwrap();

        // Check that the new file still exists
        assert!(new_file.exists());
        assert!(!old_file.exists());
        assert!(unrelated.exists());
    }

    #[test]
    fn test_get_mesh_talk_logs_dir() {
        // Test that our custom log directory function works
        let result = get_mesh_talk_logs_dir();
        assert!(result.is_ok());
        let logs_dir = result.unwrap();
        // Separator-agnostic (Windows uses '\'): the path ends with `.mesh-talk/logs`.
        assert!(logs_dir.ends_with("logs"));
        assert!(logs_dir.parent().unwrap().ends_with(".mesh-talk"));
    }
}
