//! One synchronous writer. Failed writes retain a count, never the failed payload.
use std::fmt::{self, Write as _};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use tauri_plugin_log::fern;

use super::history::VOLUME_BYTES;

pub(super) const PREVIOUS: &str = "mesh-talk.previous.log";
pub(super) const OLDER: &str = "mesh-talk.older.log";
pub(super) const RECOVERY_PREFIX: &str = "log writer recovered: ";
pub(super) const RECOVERY_SUFFIX: &str = " records dropped";
const RECORD_BYTES: usize = 8192;

struct Line(String);

impl fmt::Write for Line {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        let remaining = RECORD_BYTES - 1 - self.0.len();
        let mut end = remaining.min(text.len());
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        self.0.push_str(&text[..end]);
        if end < text.len() {
            Err(fmt::Error)
        } else {
            Ok(())
        }
    }
}

struct Volumes {
    dir: PathBuf,
    file: Option<File>,
    len: u64,
    dropped: u64,
}

impl Volumes {
    fn new(dir: PathBuf) -> Self {
        Self {
            dir,
            file: None,
            len: 0,
            dropped: 0,
        }
    }

    fn open(&mut self, path: &Path) -> io::Result<()> {
        let mut opts = OpenOptions::new();
        opts.create(true).append(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600).custom_flags(libc::O_NOFOLLOW);
        }
        let file = opts.open(path)?;
        self.len = file.metadata()?.len();
        self.file = Some(file);
        Ok(())
    }

    fn append(&mut self, text: &str) -> io::Result<()> {
        let path = self.dir.join("mesh-talk.log");
        if self.file.is_none() {
            self.open(&path)?;
        }
        if self.len.saturating_add(text.len() as u64) > VOLUME_BYTES {
            self.file.take();
            match fs::rename(self.dir.join(PREVIOUS), self.dir.join(OLDER)) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => (),
                result => result?,
            }
            fs::rename(&path, self.dir.join(PREVIOUS))?;
            self.open(&path)?;
        }
        self.file
            .as_mut()
            .expect("file opened above")
            .write_all(text.as_bytes())?;
        self.len += text.len() as u64;
        Ok(())
    }

    fn record(&mut self, line: &str) {
        let result = (|| {
            if self.dropped != 0 {
                self.append(&format!(
                    "{RECOVERY_PREFIX}{}{RECOVERY_SUFFIX}\n",
                    self.dropped
                ))?;
                self.dropped = 0;
            }
            self.append(line)
        })();
        if result.is_err() {
            self.file = None;
            self.dropped = self.dropped.saturating_add(1);
        }
    }
}

fn format_line(args: fmt::Arguments<'_>) -> String {
    let mut line = Line(String::new());
    let _ = line.write_fmt(args);
    line.0.push('\n');
    line.0
}

pub(super) fn dispatch(dir: PathBuf) -> fern::Dispatch {
    let writer = Mutex::new(Volumes::new(dir));
    fern::Dispatch::new().chain(fern::Output::call(move |record| {
        // User-provided Display implementations can themselves log.
        let line = format_line(*record.args());
        if let Ok(mut writer) = writer.lock() {
            writer.record(&line);
        }
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn write_failure_retains_only_count_and_recovers() {
        let dir = tempfile::tempdir().unwrap();
        let active = dir.path().join("mesh-talk.log");
        fs::create_dir(&active).unwrap();
        let mut writer = Volumes::new(dir.path().into());
        let large = "字".repeat(RECORD_BYTES);
        for _ in 0..120 {
            writer.record(&format_line(format_args!("{large}")));
        }
        assert_eq!(writer.dropped, 120);
        fs::remove_dir(&active).unwrap();
        writer.record(&format_line(format_args!("{large}")));
        let data = fs::read_to_string(active).unwrap();
        let (notice, record) = data.split_once('\n').unwrap();
        assert_eq!(notice, "log writer recovered: 120 records dropped");
        assert!(record.len() <= RECORD_BYTES);
    }
}
