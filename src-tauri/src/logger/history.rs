//! Bounded diagnostic reads across the plugin's active and dated files.
use std::fs;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

pub(super) const VOLUME_BYTES: u128 = 40_000;
pub(super) const ARCHIVES: usize = 2;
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
    name == "mesh-talk.log" || archive_name(name)
}

pub(super) fn tail(dir: &Path) -> io::Result<String> {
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
                archives.truncate(ARCHIVES);
            }
            Ok(_) => continue,
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e),
        }
    }
    let mut remaining = EXPORT_BYTES;
    let mut chunks = Vec::new();
    for path in
        std::iter::once(dir.join("mesh-talk.log")).chain(archives.into_iter().map(|(_, p)| p))
    {
        let mut file = match fs::File::open(path) {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e),
        };
        let len = file.metadata()?.len();
        let size = len.min(remaining as u64);
        file.seek(SeekFrom::Start(len - size))?;
        let mut chunk = Vec::new();
        file.take(size).read_to_end(&mut chunk)?;
        remaining -= chunk.len();
        chunks.push(chunk);
        if remaining == 0 {
            break;
        }
    }
    let bytes: Vec<_> = chunks.into_iter().rev().flatten().collect();
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

// Only fixed categories and counters leave the raw preview in a support report.
pub(super) fn report(raw: &str) -> String {
    let mut warnings = 0;
    let mut errors = 0;
    let mut render_failures = 0;
    for line in raw.lines() {
        let Some(fields) = line.splitn(3, ']').nth(2) else {
            continue;
        };
        if fields.starts_with("[WARN][") {
            warnings += 1;
        }
        if fields.starts_with("[ERROR][") {
            errors += 1;
        }
        if fields == "[ERROR][mesh_talk::ui] render_failed" {
            render_failures += 1;
        }
    }
    format!(
        "Mesh Talk {} ({}/{})\nScope: recent process-wide log tail\nWarnings: {warnings}\nErrors: {errors}\nUI render failures: {render_failures}\n",
        crate::updates::current_build_version(),
        std::env::consts::OS,
        std::env::consts::ARCH
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_history_and_private_report() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join("mesh-talk_2026-01-01_00-00-00.log"),
            vec![b'a'; 40000],
        )
        .unwrap();
        fs::write(dir.path().join("mesh-talk.log"), vec![b'b'; 40000]).unwrap();
        let text = tail(dir.path()).unwrap();
        assert_eq!(text.len(), EXPORT_BYTES);
        assert!(text.ends_with(&"b".repeat(40000)));
        assert!(!owned("user-export.log"));
        let summary = report(
            "[date][time][ERROR][mesh_talk::ui] render_failed\n[date][time][WARN][net] secret /Users/alice 127.0.0.1\nsecret",
        );
        assert!(summary.starts_with(&format!(
            "Mesh Talk {} (",
            crate::updates::current_build_version()
        )));
        assert!(summary.contains("Warnings: 1\nErrors: 1\nUI render failures: 1"));
        assert!(!summary.contains("secret"));
    }
}
