//! Bounded diagnostic reads across the active and two most recent volumes.
use std::fs;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

use super::volumes::{OLDER, PREVIOUS};

pub(super) const VOLUME_BYTES: u64 = 40_000;
const EXPORT_BYTES: usize = 64 * 1024;

fn archive_name(name: &str) -> bool {
    let Some(date) = name
        .strip_prefix("mesh-talk_")
        .and_then(|s| s.strip_suffix(".log"))
    else {
        return false;
    };
    let bytes = date.as_bytes();
    bytes.len() >= 19
        && bytes[..19].iter().enumerate().all(|(i, &c)| match i {
            4 | 7 | 13 | 16 => c == b'-',
            10 => c == b'_',
            _ => c.is_ascii_digit(),
        })
        && (bytes.len() == 19
            || (bytes.len() > 20
                && bytes[19] == b'_'
                && bytes[20..].iter().all(u8::is_ascii_digit)))
}

pub(super) fn owned(name: &str) -> bool {
    matches!(name, "mesh-talk.log" | PREVIOUS | OLDER) || archive_name(name)
}

pub(super) fn adopt_legacy_archives(dir: &Path) -> io::Result<()> {
    let mut archives = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if !archive_name(&entry.file_name().to_string_lossy()) {
            continue;
        }
        match entry.metadata() {
            Ok(meta) if meta.is_file() => {
                archives.push((meta.modified()?, entry.path()));
                archives.sort_unstable_by(|a, b| b.cmp(a));
                archives.truncate(2);
            }
            Ok(_) => continue,
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e),
        }
    }
    let mut legacy = archives.into_iter();
    for slot in [PREVIOUS, OLDER] {
        let path = dir.join(slot);
        if !path.try_exists()?
            && let Some((_, source)) = legacy.next()
        {
            fs::rename(source, path)?;
        }
    }
    Ok(())
}

pub(super) struct Sample {
    pub text: String,
    pub bytes: usize,
    skipped_archives: usize,
}

fn read_volume(path: &Path, limit: usize) -> io::Result<Vec<u8>> {
    let mut file = fs::File::open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid log volume",
        ));
    }
    let len = metadata.len();
    let size = len.min(limit as u64);
    file.seek(SeekFrom::Start(len - size))?;
    let mut chunk = Vec::new();
    file.take(size).read_to_end(&mut chunk)?;
    Ok(chunk)
}

pub(super) fn tail(dir: &Path) -> io::Result<Sample> {
    let mut remaining = EXPORT_BYTES;
    let mut chunks = Vec::new();
    let mut skipped_archives = 0;
    for name in ["mesh-talk.log", PREVIOUS, OLDER] {
        let chunk = match read_volume(&dir.join(name), remaining) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(_) if name != "mesh-talk.log" => {
                skipped_archives += 1;
                continue;
            }
            Err(error) => return Err(error),
        };
        remaining -= chunk.len();
        chunks.push(chunk);
        if remaining == 0 {
            break;
        }
    }
    let bytes: Vec<_> = chunks.into_iter().rev().flatten().collect();
    Ok(Sample {
        text: String::from_utf8_lossy(&bytes).into_owned(),
        bytes: bytes.len(),
        skipped_archives,
    })
}

// Only fixed categories and counters leave the raw preview in a support report.
pub(super) fn report(sample: &Sample) -> String {
    let mut warnings = 0;
    let mut errors = 0;
    let mut recognized = 0;
    let mut render_failure = false;
    let mut sync_listener_failure = false;
    let mut observed_drops = 0u64;
    for line in sample.text.split_inclusive('\n') {
        // Only count a complete recovery notice with the writer's exact decimal format.
        if let Some(count) = line
            .strip_suffix('\n')
            .and_then(|s| s.strip_prefix(super::volumes::RECOVERY_PREFIX))
            .and_then(|s| s.strip_suffix(super::volumes::RECOVERY_SUFFIX))
            .filter(|s| !s.starts_with('0') && s.bytes().all(|b| b.is_ascii_digit()))
            .and_then(|s| s.parse::<u64>().ok())
        {
            observed_drops = observed_drops.saturating_add(count);
        }
        let line = line.trim_end_matches(['\r', '\n']);
        let Some(fields) = line.splitn(3, ']').nth(2) else {
            continue;
        };
        if ["[TRACE][", "[DEBUG][", "[INFO][", "[WARN][", "[ERROR]["]
            .iter()
            .any(|prefix| fields.starts_with(prefix))
        {
            recognized += 1;
        }
        if fields.starts_with("[WARN][") {
            warnings += 1;
        }
        if fields.starts_with("[ERROR][") {
            errors += 1;
        }
        if fields == "[WARN][mesh_talk::ui] sync_listener_failed" {
            sync_listener_failure = true;
        }
        if fields == "[ERROR][mesh_talk::ui] render_failed" {
            render_failure = true;
        }
    }
    let observed = |seen: bool| {
        if seen {
            "yes"
        } else if recognized == 0 {
            "unknown"
        } else {
            "no"
        }
    };
    format!(
        "Mesh Talk {} ({}/{})\nScope: recent process-wide log tail (best effort during rotation)\nSample bytes: {}\nRecognized records: {recognized}\nWarnings: {warnings}\nErrors: {errors}\nUI render failure observed: {}\nSync listener failure observed: {}\nDropped records observed in sample: {observed_drops}\nUnreadable archives skipped: {}\n",
        crate::updates::current_build_version(),
        std::env::consts::OS,
        std::env::consts::ARCH,
        sample.bytes,
        observed(render_failure),
        observed(sync_listener_failure),
        sample.skipped_archives
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn counts_only_complete_recovery_notices_in_the_sample() {
        let text = "log writer recovered: 3 records dropped\nlog writer recovered: 5 records dropped\nlog writer recovered: +7 records dropped\nlog writer recovered: 09 records dropped\n[WARN] log writer recovered: 6 records dropped\nlog writer recovered: 99 records dropped";
        let result = report(&Sample {
            text: text.into(),
            bytes: text.len(),
            skipped_archives: 0,
        });
        assert!(result.contains("Dropped records observed in sample: 8\n"));
        assert!(!result.contains("+7"));
    }

    #[test]
    fn bounded_history_and_private_report() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join("mesh-talk_2026-01-01_00-00-00.log"),
            vec![b'a'; 40000],
        )
        .unwrap();
        fs::write(dir.path().join("mesh-talk.log"), vec![b'b'; 40000]).unwrap();
        adopt_legacy_archives(dir.path()).unwrap();
        let text = tail(dir.path()).unwrap().text;
        assert_eq!(text.len(), EXPORT_BYTES);
        assert!(text.ends_with(&"b".repeat(40000)));
        assert!(!owned("user-export.log"));
        let raw = "[date][time][ERROR][mesh_talk::ui] render_failed\n[date][time][WARN][net] secret /Users/alice 127.0.0.1\nsecret";
        let summary = report(&Sample {
            text: raw.into(),
            bytes: raw.len(),
            skipped_archives: 0,
        });
        assert!(summary.starts_with(&format!(
            "Mesh Talk {} (",
            crate::updates::current_build_version()
        )));
        assert!(summary.contains("Warnings: 1\nErrors: 1\nUI render failure observed: yes"));
        assert!(!summary.contains("secret"));
        let empty = tempfile::tempdir().unwrap();
        let summary = report(&tail(empty.path()).unwrap());
        assert!(summary.contains("Sample bytes: 0\nRecognized records: 0"));
        assert!(summary.contains("failure observed: unknown"));
    }
}
