//! Private, bounded output for a managed service. Interactive CLI output stays on stdout.
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

const VOLUME: u64 = 256 * 1024;
const RECORD: usize = 4096;
static OUTPUT: OnceLock<Option<Mutex<ServiceOutput>>> = OnceLock::new();

pub(super) fn managed() -> bool {
    output().is_some()
}

fn output() -> Option<&'static Mutex<ServiceOutput>> {
    OUTPUT
        .get_or_init(|| {
            std::env::var_os("MESH_TALK_SERVICE_LOG_DIR").map(|dir| {
                Mutex::new(ServiceOutput {
                    dir: dir.into(),
                    active: None,
                    bytes: 0,
                })
            })
        })
        .as_ref()
}

pub(super) fn record(line: &str) -> bool {
    let Some(sink) = output() else { return false };
    if let Ok(mut sink) = sink.lock()
        && sink.append(line).is_err()
    {
        sink.active = None;
        static WARNED: std::sync::Once = std::sync::Once::new();
        WARNED.call_once(|| eprintln!("Mesh Talk service log unavailable"));
    }
    true
}

struct ServiceOutput {
    dir: PathBuf,
    active: Option<File>,
    bytes: u64,
}
impl ServiceOutput {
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
        };
        assert!(sink.append("failure").is_err());
        assert_eq!(active.metadata().unwrap().len(), VOLUME);
        fs::remove_dir(&previous).unwrap();
        sink.append("recovered").unwrap();
        assert_eq!(fs::read_to_string(active).unwrap(), "recovered\n");
        assert_eq!(previous.metadata().unwrap().len(), VOLUME);
    }

    #[test]
    fn service_output_rotates_across_restart() {
        let root = tempfile::tempdir().unwrap();
        let open = || ServiceOutput {
            dir: root.path().into(),
            active: None,
            bytes: 0,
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
