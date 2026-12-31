//! Fixed-layout staging for the macOS updater. No code is executed here.
use crate::updates::delta_codec::{MAX_BASE_SIZE, MAX_OUTPUT_SIZE};
use std::{
    ffi::CString,
    fs,
    io::{self, Read},
    os::unix::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt},
    },
    path::{Component, Path, PathBuf},
};

const MAIN: &str = "Contents/MacOS/mesh-talk";
const TILE: &str = "Contents/PlugIns/MeshTalkTile.docktileplugin/Contents/MacOS/MeshTalkTile";
const MAX_ENTRIES: usize = 512;

pub(super) fn bundle_path() -> Option<PathBuf> {
    let executable = std::env::current_exe().ok()?;
    let bundle = executable.ancestors().nth(3)?;
    let metadata = fs::symlink_metadata(bundle).ok()?;
    // SAFETY: geteuid has no arguments or side effects.
    let owner = unsafe { libc::geteuid() };
    if executable != bundle.join(MAIN)
        || bundle.extension()? != "app"
        || metadata.uid() != owner
        || !metadata.is_dir()
    {
        return None;
    }
    Some(bundle.to_owned())
}

pub(super) fn c_path(path: &Path) -> io::Result<CString> {
    CString::new(path.as_os_str().as_bytes()).map_err(io::Error::other)
}

pub(super) fn swap(current: &Path, prepared: &Path) -> io::Result<()> {
    let current = c_path(current)?;
    let prepared = c_path(prepared)?;
    // SAFETY: Both C strings remain alive. The two directories are on the
    // same volume. Refuse filesystems without an atomic exchange operation.
    if unsafe { libc::renamex_np(current.as_ptr(), prepared.as_ptr(), libc::RENAME_SWAP) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

// Both canonical and delta macOS targets contain the same tar stream.
// Extract only ordinary files and directories below the fixed bundle root.
// Do not inherit owner IDs, special bits, links or archive-supplied ACLs.
pub(super) fn unpack(bytes: &[u8], destination: &Path) -> io::Result<()> {
    let mut archive =
        tar::Archive::new(flate2::read::GzDecoder::new(bytes).take(MAX_OUTPUT_SIZE + 1));
    let invalid = || io::Error::other("unexpected application archive");
    let mut total = 0u64;
    fs::create_dir(destination)?;
    for (index, entry) in archive.entries()?.enumerate() {
        let mut entry = entry?;
        let path = entry.path()?;
        let path = path.strip_prefix("./").unwrap_or(&path);
        let relative = path.strip_prefix("mesh-talk.app").map_err(|_| invalid())?;
        if index >= MAX_ENTRIES
            || !relative
                .components()
                .all(|c| matches!(c, Component::Normal(_)))
            || (!relative.as_os_str().is_empty() && !relative.starts_with("Contents"))
        {
            return Err(invalid());
        }
        let target = destination.join(relative);
        let kind = entry.header().entry_type();
        if kind.is_dir() {
            fs::create_dir_all(target)?;
            continue;
        }
        total = total
            .checked_add(entry.size())
            .filter(|&n| n <= MAX_OUTPUT_SIZE)
            .ok_or_else(invalid)?;
        if !kind.is_file() || relative.as_os_str().is_empty() {
            return Err(invalid());
        }
        let executable = relative == Path::new(MAIN) || relative == Path::new(TILE);
        fs::create_dir_all(target.parent().ok_or_else(invalid)?)?;
        let mut file = fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(if executable { 0o755 } else { 0o644 })
            .open(target)?;
        if io::copy(&mut entry, &mut file)? != entry.size() {
            return Err(invalid());
        }
    }
    let mut expanded = archive.into_inner();
    io::copy(&mut expanded, &mut io::sink())?;
    if expanded.limit() == 0
        || !destination.join(MAIN).is_file()
        || !destination.join(TILE).is_file()
    {
        return Err(invalid());
    }
    Ok(())
}

// Never unpack the disposable cache to disk. Bound both compressed and
// expanded input and ignore extension headers in this unauthenticated stream.
pub(super) fn cached_base(
    path: &Path,
    cancel: &tokio::sync::watch::Receiver<bool>,
) -> Option<Vec<u8>> {
    let metadata = path.symlink_metadata().ok()?;
    if !metadata.is_file() || metadata.len() > MAX_OUTPUT_SIZE {
        return None;
    }
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .ok()?;
    let mut archive = tar::Archive::new(
        flate2::read::GzDecoder::new(file.take(MAX_OUTPUT_SIZE)).take(MAX_OUTPUT_SIZE),
    );
    let mut buffer = [0u8; 64 * 1024];
    for entry in archive.entries().ok()?.raw(true).take(MAX_ENTRIES) {
        let mut entry = entry.ok()?;
        let name = entry.path().ok()?;
        let main = name.strip_prefix("./").unwrap_or(&name)
            == Path::new("mesh-talk.app/Contents/MacOS/mesh-talk");
        if main && (!entry.header().entry_type().is_file() || entry.size() > MAX_BASE_SIZE as u64) {
            return None;
        }
        let mut result = Vec::new();
        while !*cancel.borrow() {
            let n = entry.read(&mut buffer).ok()?;
            if n == 0 {
                break;
            }
            if main {
                result.extend_from_slice(&buffer[..n]);
            }
        }
        if *cancel.borrow() {
            return None;
        }
        if main {
            return (result.len() as u64 == entry.size()).then_some(result);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::{Compression, write::GzEncoder};

    fn payload(entries: &[(&str, tar::EntryType)]) -> Vec<u8> {
        let mut archive = tar::Builder::new(GzEncoder::new(Vec::new(), Compression::fast()));
        for &(name, kind) in entries {
            let mut header = tar::Header::new_gnu();
            header.set_entry_type(kind);
            header.set_size(4);
            header.set_mode(0o7777);
            header.set_cksum();
            archive
                .append_data(&mut header, name, b"data".as_slice())
                .unwrap();
        }
        archive.into_inner().unwrap().finish().unwrap()
    }

    const APP: &str = "mesh-talk.app/Contents/MacOS/mesh-talk";
    const PLUGIN: &str =
        "mesh-talk.app/Contents/PlugIns/MeshTalkTile.docktileplugin/Contents/MacOS/MeshTalkTile";

    #[test]
    fn cached_original_is_bounded_cancelable_and_never_installed() {
        let root = tempfile::tempdir().unwrap();
        let cached = root.path().join("payload");
        let (tx, cancel) = tokio::sync::watch::channel(false);
        let file = tar::EntryType::Regular;
        fs::write(&cached, payload(&[(PLUGIN, file), (APP, file)])).unwrap();
        assert_eq!(cached_base(&cached, &cancel).unwrap(), b"data");
        tx.send(true).unwrap();
        assert!(cached_base(&cached, &cancel).is_none());
        tx.send(false).unwrap();
        fs::write(&cached, payload(&[(APP, tar::EntryType::Symlink)])).unwrap();
        assert!(cached_base(&cached, &cancel).is_none());
        fs::write(&cached, b"not gzip").unwrap();
        assert!(cached_base(&cached, &cancel).is_none());
        assert_eq!(root.path().read_dir().unwrap().count(), 1);
    }

    #[test]
    fn archive_requires_one_root_regular_files_and_both_executables() {
        let file = tar::EntryType::Regular;
        for entries in [
            vec![(APP, file)],
            vec![
                (APP, file),
                (PLUGIN, file),
                ("other.app/Contents/file", file),
            ],
            vec![(APP, file), (PLUGIN, file), (APP, file)],
            vec![(APP, tar::EntryType::Link), (PLUGIN, file)],
            vec![(APP, file), (PLUGIN, tar::EntryType::Symlink)],
        ] {
            let root = tempfile::tempdir().unwrap();
            assert!(unpack(&payload(&entries), &root.path().join("new")).is_err());
        }
    }

    #[test]
    fn atomic_exchange_leaves_current_in_place_on_failure() {
        let root = tempfile::tempdir().unwrap();
        let current = root.path().join("current");
        let prepared = root.path().join("candidate");
        fs::create_dir(&current).unwrap();
        fs::write(current.join("old"), b"old").unwrap();
        assert!(swap(&current, &prepared).is_err());
        assert!(current.join("old").exists());
        let file = tar::EntryType::Regular;
        unpack(&payload(&[(APP, file), (PLUGIN, file)]), &prepared).unwrap();
        assert_eq!(
            fs::metadata(prepared.join(MAIN)).unwrap().mode() & 0o7100,
            0o100
        );
        swap(&current, &prepared).unwrap();
        assert_eq!(fs::read(current.join(MAIN)).unwrap(), b"data");
        assert!(prepared.join("old").exists());
    }
}
