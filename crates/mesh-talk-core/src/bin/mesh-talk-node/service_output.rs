//! Private, bounded output for a managed service. Interactive CLI output stays on stdout.
#[path = "service_output/live.rs"]
pub(crate) mod live;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

const VOLUME: u64 = 256 * 1024;
const RECORD: usize = 4096;
static OUTPUT: OnceLock<Mutex<ServiceOutput>> = OnceLock::new();

pub(super) fn initialize(dir: Option<PathBuf>) {
    if let Some(dir) =
        dir.or_else(|| std::env::var_os("MESH_TALK_SERVICE_LOG_DIR").map(PathBuf::from))
    {
        let _ = OUTPUT.set(Mutex::new(ServiceOutput {
            dir,
            active: None,
            bytes: 0,
            dropped: 0,
        }));
    }
}

pub(super) fn managed() -> bool {
    OUTPUT.get().is_some()
}

/// Only the managed host checks its private log directory, once at startup.
/// No file contents are opened, and inability to claim a request is non-fatal.
pub(super) fn take_activity_request() -> bool {
    let requested = OUTPUT
        .get()
        .and_then(|sink| sink.lock().ok())
        .is_some_and(|sink| claim_activity(&sink.dir));
    if requested {
        live::enable();
    }
    requested
}

fn claim_activity(dir: &std::path::Path) -> bool {
    let request = dir.join("relay-activity.once");
    request
        .symlink_metadata()
        .is_ok_and(|m| m.is_file() && m.len() == 0)
        && fs::remove_file(request).is_ok()
}

pub(super) fn health_line(level: log::Level, args: std::fmt::Arguments<'_>) -> String {
    let timestamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    format!("unix_seconds={timestamp} level={level} {args}")
}

/// Classify startup and runtime failures without copying error text or paths.
pub(super) fn exit_category(mut error: &(dyn std::error::Error + 'static)) -> &'static str {
    loop {
        if let Some(io) = error.downcast_ref::<io::Error>() {
            return match io.kind() {
                io::ErrorKind::NotFound => "post-office exited: resource missing",
                io::ErrorKind::PermissionDenied => "post-office exited: access denied",
                io::ErrorKind::AddrInUse => "post-office exited: endpoint in use",
                io::ErrorKind::StorageFull => "post-office exited: storage full",
                _ => "post-office exited: I/O error",
            };
        }
        let Some(cause) = error.source() else {
            return "post-office exited: runtime error";
        };
        error = cause;
    }
}

fn notify_unavailable() {
    // The application's disk sink may itself be unusable. Send one fixed OS event.
    const MESSAGE: &str = "Mesh Talk post-office service log unavailable";
    eprintln!("{MESSAGE}");
    #[cfg(target_os = "macos")]
    // SAFETY: Fixed NUL-terminated string with no printf conversion specifiers.
    unsafe {
        libc::syslog(
            libc::LOG_ERR,
            c"Mesh Talk post-office service log unavailable".as_ptr(),
        );
    }
    #[cfg(windows)]
    if let Some(root) = std::env::var_os("SystemRoot") {
        let _ = std::process::Command::new(PathBuf::from(root).join("System32/eventcreate.exe"))
            .args([
                "/L",
                "APPLICATION",
                "/T",
                "ERROR",
                "/SO",
                "MeshTalk-PostOffice",
                "/ID",
                "101",
                "/D",
                MESSAGE,
            ])
            .status();
    }
}

pub(super) fn record(line: &str) -> bool {
    let Some(sink) = OUTPUT.get() else {
        return false;
    };
    let first_failure = sink.lock().is_ok_and(|mut sink| sink.record(line));
    if first_failure {
        static NOTICE: std::sync::Once = std::sync::Once::new();
        NOTICE.call_once(notify_unavailable);
    }
    true
}

struct ServiceOutput {
    dir: PathBuf,
    active: Option<File>,
    bytes: u64,
    dropped: u64,
}
impl ServiceOutput {
    fn record(&mut self, line: &str) -> bool {
        let result = (|| {
            if self.dropped != 0 {
                self.append(&format!(
                    "service log recovered: {} records dropped",
                    self.dropped
                ))?;
                self.dropped = 0;
            }
            self.append(line)
        })();
        if result.is_err() {
            self.active = None;
            self.dropped = self.dropped.saturating_add(1);
            return self.dropped == 1;
        }
        false
    }

    fn open(path: &std::path::Path) -> io::Result<File> {
        let mut options = OpenOptions::new();
        options.append(true).create(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        options.open(path)
    }

    fn append(&mut self, line: &str) -> io::Result<()> {
        let active = self.dir.join("service.log");
        let mut end = line.len().min(RECORD - 1);
        while !line.is_char_boundary(end) {
            end -= 1;
        }
        let mut bytes = line.as_bytes()[..end].to_vec();
        bytes.push(b'\n');
        if self.active.is_none() {
            let file = Self::open(&active)?;
            self.bytes = file.metadata()?.len();
            self.active = Some(file);
        }
        if self.bytes.saturating_add(bytes.len() as u64) > VOLUME {
            self.active.take();
            fs::rename(&active, self.dir.join("service.previous.log"))?;
            self.bytes = 0;
            self.active = Some(Self::open(&active)?);
        }
        self.active
            .as_mut()
            .expect("opened above")
            .write_all(&bytes)?;
        self.bytes += bytes.len() as u64;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn activity_request_requires_an_empty_file_and_is_claimed_once() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("relay-activity.once");
        assert!(!claim_activity(dir.path()));
        fs::write(&path, b"unrelated").unwrap();
        assert!(!claim_activity(dir.path()));
        assert_eq!(fs::read(&path).unwrap(), b"unrelated");
        fs::write(&path, []).unwrap();
        assert!(claim_activity(dir.path()));
        assert!(!claim_activity(dir.path()));
        #[cfg(unix)]
        {
            let other = dir.path().join("other");
            fs::write(&other, []).unwrap();
            std::os::unix::fs::symlink(&other, &path).unwrap();
            assert!(!claim_activity(dir.path()));
            assert!(path.is_symlink() && other.exists());
        }
    }

    #[test]
    fn managed_logger_only_writes_allowed_targets_and_levels() {
        use crate::{
            CHANNEL_FANOUT_TARGET, HEALTH_TARGET, NodeLogger, PHYSICAL_WORK_TARGET, SQL_WORK_TARGET,
        };
        let dir = tempfile::tempdir().unwrap();
        let mut sink = ServiceOutput {
            dir: dir.path().into(),
            active: None,
            bytes: 0,
            dropped: 0,
        };
        for (managed, trace_work) in [(true, false), (false, true)] {
            let logger = NodeLogger {
                managed,
                trace_work,
            };
            for (target, level, message) in [
                (
                    HEALTH_TARGET,
                    log::Level::Warn,
                    "operation=maintenance state=deferred",
                ),
                (SQL_WORK_TARGET, log::Level::Info, "sql counter"),
                (PHYSICAL_WORK_TARGET, log::Level::Debug, "physical counter"),
                (
                    CHANNEL_FANOUT_TARGET,
                    log::Level::Debug,
                    "channel_send_turn_completed targets=1 legacy_replies=1",
                ),
                ("mesh_connect::net", log::Level::Warn, "private address"),
                (
                    "mesh_talk_core::node::node",
                    log::Level::Info,
                    "sql-write-work private payload",
                ),
            ] {
                logger.route(
                    &log::Record::builder()
                        .target(target)
                        .level(level)
                        .args(format_args!("{message}"))
                        .build(),
                    |line| {
                        assert!(!sink.record(line));
                    },
                );
            }
            let file = fs::read_to_string(dir.path().join("service.log")).unwrap();
            assert_eq!(file.lines().count(), if managed { 1 } else { 4 });
            assert!(file.starts_with("unix_seconds="));
            assert_eq!(
                file.matches("level=WARN operation=maintenance state=deferred")
                    .count(),
                1
            );
            assert_eq!(file.contains("sql counter"), trace_work);
            assert_eq!(file.contains("physical counter"), trace_work);
            assert_eq!(
                file.contains("channel_send_turn_completed targets=1 legacy_replies=1"),
                trace_work
            );
            assert!(!file.contains("private"));
        }
    }

    #[test]
    fn failure_category_omits_private_details() {
        let error = io::Error::new(io::ErrorKind::PermissionDenied, "/private/account/example");
        assert_eq!(exit_category(&error), "post-office exited: access denied");
    }

    #[test]
    fn failed_rotation_retries_without_appending_past_capacity() {
        let root = tempfile::tempdir().unwrap();
        let active = root.path().join("service.log");
        let previous = root.path().join("service.previous.log");
        fs::write(&active, vec![b'x'; VOLUME as usize]).unwrap();
        fs::create_dir(&previous).unwrap();
        let mut sink = ServiceOutput {
            dir: root.path().into(),
            active: None,
            bytes: 0,
            dropped: 0,
        };
        assert!(sink.record("failure"));
        assert!(!sink.record("second failure"));
        assert_eq!(active.metadata().unwrap().len(), VOLUME);
        fs::remove_dir(&previous).unwrap();
        assert!(!sink.record("recovered"));
        assert_eq!(
            fs::read_to_string(active).unwrap(),
            "service log recovered: 2 records dropped\nrecovered\n"
        );
        assert_eq!(previous.metadata().unwrap().len(), VOLUME);
    }

    #[test]
    fn service_output_rotates_across_restart() {
        let root = tempfile::tempdir().unwrap();
        let open = || ServiceOutput {
            dir: root.path().into(),
            active: None,
            bytes: 0,
            dropped: 0,
        };
        let line = "a".repeat(RECORD * 2);
        for _ in 0..2 {
            let mut sink = open();
            for _ in 0..100 {
                sink.append(&line).unwrap();
            }
        }
        let entries: Vec<_> = fs::read_dir(root.path()).unwrap().collect();
        assert_eq!(entries.len(), 2);
        assert!(
            entries
                .into_iter()
                .all(|e| e.unwrap().metadata().unwrap().len() <= VOLUME)
        );
    }
}
