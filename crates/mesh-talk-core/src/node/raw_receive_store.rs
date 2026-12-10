//! Concrete [`RawReceiveStore`] implementation for the `Node` layer.
//!
//! Bitmap files live beside the profile database as
//! `.raw-recv-{conv_hex}.bitmap`. Target files for in-progress Raw transfers
//! are staged as `.raw-recv-{conv_hex}.part` in the same directory. On
//! completion the caller renames the `.part` file to its final destination.
//!
//! The bitmap and part files are cleaned up by the caller after a successful
//! transfer or on explicit cancellation.
use crate::eventlog::ConversationId;
use crate::file::AnyManifest;
use crate::node::session::raw_file::RawReceiveStore;
use crate::storage::profile::context::ProfileStorage;
use std::collections::HashMap;
use std::io::{self, Seek as _, SeekFrom, Write as _};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

#[cfg(windows)]
use windows_publication::{Publication, move_file, publish_temp};

const MAX_ACTIVE_RECEIVES: usize = 4;
#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::node) enum RawReceiveClaim {
    Receiving,
    Repairing,
    Cancelled,
}

#[derive(Clone, Default)]
pub(in crate::node) struct RawReceiveClaims(Arc<ClaimState>);

#[derive(Default)]
struct ClaimState {
    active: Mutex<HashMap<ConversationId, RawReceiveClaim>>,
    released: tokio::sync::Notify,
}

impl RawReceiveClaims {
    fn active(&self) -> std::sync::MutexGuard<'_, HashMap<ConversationId, RawReceiveClaim>> {
        self.0.active.lock().expect("direct receive claims lock")
    }

    pub(in crate::node) async fn wait_until_released(&self, file: ConversationId) {
        loop {
            let released = self.0.released.notified();
            tokio::pin!(released);
            released.as_mut().enable();
            if !self.active().contains_key(&file) {
                return;
            }
            released.await;
        }
    }
}

pub(in crate::node) struct RawReceiveTurn {
    claims: RawReceiveClaims,
    store: NodeRawReceiveStore,
    file: ConversationId,
}

impl RawReceiveTurn {
    pub(in crate::node) fn try_acquire(
        claims: &RawReceiveClaims,
        store: &NodeRawReceiveStore,
        file: ConversationId,
    ) -> Option<Self> {
        Self::try_claim(claims, store, file, RawReceiveClaim::Receiving)
    }

    pub(in crate::node) fn try_acquire_repair(
        claims: &RawReceiveClaims,
        store: &NodeRawReceiveStore,
        file: ConversationId,
    ) -> Option<Self> {
        Self::try_claim(claims, store, file, RawReceiveClaim::Repairing)
    }

    fn try_claim(
        claims: &RawReceiveClaims,
        store: &NodeRawReceiveStore,
        file: ConversationId,
        claim: RawReceiveClaim,
    ) -> Option<Self> {
        let mut active = claims.active();
        if active.len() >= MAX_ACTIVE_RECEIVES || active.contains_key(&file) {
            return None;
        }
        active.insert(file, claim);
        Some(Self {
            claims: claims.clone(),
            store: store.clone(),
            file,
        })
    }

    pub(in crate::node) fn invalidate_damaged_cache(&self) -> io::Result<()> {
        let repairing = self.claims.active().get(&self.file) == Some(&RawReceiveClaim::Repairing);
        if repairing {
            // The turn owns this file until drop. Unrelated transfers must
            // still be able to acquire their claims during filesystem work.
            self.store.remove(self.file)?;
        }
        // A concurrent recall marks this turn cancelled and owns its cleanup.
        Ok(())
    }
}

impl Drop for RawReceiveTurn {
    fn drop(&mut self) {
        let mut active = self.claims.active();
        if active.remove(&self.file) == Some(RawReceiveClaim::Cancelled)
            && self.store.remove(self.file).is_err()
        {
            log::warn!("local direct attachment cleanup failed");
        }
        drop(active);
        self.claims.0.released.notify_waiters();
    }
}

/// Node-layer implementation of [`RawReceiveStore`].
///
/// Uses the directory selected by the owning participant or relay profile.
#[derive(Clone)]
pub(crate) struct NodeRawReceiveStore {
    anchor: Option<PathBuf>,
}

pub(crate) struct RawPartialReplica {
    pub body: std::fs::File,
    pub index: std::fs::File,
    pub available: Vec<u8>,
}

pub(in crate::node) struct PreparedRawReplica {
    body: tempfile::NamedTempFile,
    index: tempfile::NamedTempFile,
}

impl PreparedRawReplica {
    pub(in crate::node) fn split(
        mut snapshot: tempfile::NamedTempFile,
        body_len: u64,
    ) -> io::Result<Self> {
        let parent = snapshot
            .path()
            .parent()
            .ok_or(io::ErrorKind::InvalidInput)?;
        let mut index = tempfile::Builder::new()
            .prefix("prepare-")
            .tempfile_in(parent)?;
        snapshot.seek(SeekFrom::Start(body_len))?;
        io::copy(&mut snapshot, &mut index)?;
        index.as_file().sync_all()?;
        snapshot.as_file().set_len(body_len)?;
        snapshot.as_file().sync_all()?;
        Ok(Self {
            body: snapshot,
            index,
        })
    }
}

impl NodeRawReceiveStore {
    pub(in crate::node) fn new(storage: Arc<ProfileStorage>) -> Self {
        Self {
            anchor: storage
                .participant_database()
                .map(|db| db.storage_path().to_path_buf()),
        }
    }

    pub(in crate::node) fn remove_unreferenced(
        &self,
        claims: &RawReceiveClaims,
        file: ConversationId,
    ) -> io::Result<()> {
        let mut active = claims.active();
        if let Some(claim) = active.get_mut(&file) {
            *claim = RawReceiveClaim::Cancelled;
            return Ok(());
        }
        self.remove(file)
    }

    fn remove(&self, file: ConversationId) -> io::Result<()> {
        let bitmap = self.bitmap_path(file);
        let paths = [
            self.final_path(file),
            self.part_path(file),
            self.index_path(file),
            bitmap
                .as_ref()
                .map(|path| path.with_extension("bitmap.tmp")),
            bitmap,
        ];
        let mut removed = None;
        for path in paths.into_iter().flatten() {
            match std::fs::remove_file(&path) {
                Ok(()) => removed = Some(path),
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
        }
        if let Some(path) = removed {
            super::media_store::sync_parent(&path)?;
        }
        Ok(())
    }

    fn base_path(&self) -> Option<PathBuf> {
        // The participant database path doubles as a directory anchor.
        // e.g. /home/user/.meshtalk/profile.db  → /home/user/.meshtalk/
        self.anchor.clone()
    }

    fn bitmap_path(&self, conv: ConversationId) -> Option<PathBuf> {
        let base = self.base_path()?;
        Some(base.with_file_name(format!(".raw-recv-{}.bitmap", hex::encode(conv.as_bytes()))))
    }

    fn part_path(&self, conv: ConversationId) -> Option<PathBuf> {
        let base = self.base_path()?;
        Some(base.with_file_name(format!(".raw-recv-{}.part", hex::encode(conv.as_bytes()))))
    }

    fn index_path(&self, conv: ConversationId) -> Option<PathBuf> {
        let base = self.base_path()?;
        Some(base.with_file_name(format!(".raw-recv-{}.index", hex::encode(conv.as_bytes()))))
    }

    fn final_path(&self, conv: ConversationId) -> Option<PathBuf> {
        Some(
            self.base_path()?
                .with_file_name(format!(".raw-{}.bin", hex::encode(conv.as_bytes()))),
        )
    }

    pub(in crate::node) fn completed_path(&self, conv: ConversationId) -> Option<PathBuf> {
        self.final_path(conv).filter(|path| path.is_file())
    }

    pub(in crate::node) fn completed_cache_available(
        &self,
        claims: &RawReceiveClaims,
        conv: ConversationId,
    ) -> bool {
        let active = claims.active();
        matches!(active.get(&conv), None | Some(RawReceiveClaim::Receiving))
            && self.completed_path(conv).is_some()
    }

    pub(in crate::node) fn open_replica(
        &self,
        manifest: &AnyManifest,
    ) -> io::Result<(std::fs::File, std::fs::File)> {
        let anchor = self.base_path().ok_or(io::ErrorKind::NotFound)?;
        let directory = anchor.parent().ok_or(io::ErrorKind::NotFound)?;
        Self::open_replica_in(directory, manifest)
    }

    pub(crate) fn open_replica_in(
        directory: &std::path::Path,
        manifest: &AnyManifest,
    ) -> io::Result<(std::fs::File, std::fs::File)> {
        let conv = manifest.file_conv();
        let binding = crate::file::verified_ranges::Binding::from_manifest(manifest)
            .filter(|_| manifest.uses_verified_ranges())
            .ok_or(io::ErrorKind::InvalidData)?;
        let name = hex::encode(conv.as_bytes());
        let body = std::fs::File::open(directory.join(format!(".raw-{name}.bin")))?;
        let index = std::fs::File::open(directory.join(format!(".raw-recv-{name}.index")))?;
        if body.metadata()?.len() != manifest.size()
            || index.metadata()?.len() != binding.index_bytes()
        {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok((body, index))
    }

    pub(crate) fn open_partial_in(
        directory: &std::path::Path,
        manifest: &AnyManifest,
    ) -> io::Result<RawPartialReplica> {
        let store = Self {
            anchor: Some(directory.join("custody")),
        };
        store.open_partial(manifest)
    }

    pub(in crate::node) fn open_partial(
        &self,
        manifest: &AnyManifest,
    ) -> io::Result<RawPartialReplica> {
        let conv = manifest.file_conv();
        let binding = crate::file::verified_ranges::Binding::from_manifest(manifest)
            .filter(|_| manifest.uses_verified_ranges())
            .ok_or(io::ErrorKind::InvalidData)?;
        let limit = u64::from(manifest.chunk_count()).div_ceil(8);
        let bitmap_file =
            std::fs::File::open(self.bitmap_path(conv).ok_or(io::ErrorKind::NotFound)?)?;
        let mut available = Vec::new();
        io::Read::read_to_end(&mut io::Read::take(bitmap_file, limit + 1), &mut available)?;
        if available.len() as u64 > limit || available.iter().all(|&byte| byte == 0) {
            return Err(io::ErrorKind::NotFound.into());
        }
        let body = std::fs::File::open(self.part_path(conv).ok_or(io::ErrorKind::NotFound)?)?;
        let index = std::fs::File::open(self.index_path(conv).ok_or(io::ErrorKind::NotFound)?)?;
        if body.metadata()?.len() != manifest.size()
            || index.metadata()?.len() != binding.index_bytes()
        {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(RawPartialReplica {
            body,
            index,
            available,
        })
    }

    pub(in crate::node) fn publish_replica(
        &self,
        conv: ConversationId,
        replica: PreparedRawReplica,
    ) -> io::Result<()> {
        let path = self.final_path(conv).ok_or(io::ErrorKind::NotFound)?;
        let index = self.index_path(conv).ok_or(io::ErrorKind::NotFound)?;
        #[cfg(windows)]
        let persist = |file: tempfile::NamedTempFile, dest: &std::path::Path| {
            publish_temp(file.into_temp_path(), dest, Publication::NoReplace)
        };
        #[cfg(not(windows))]
        let persist = |file: tempfile::NamedTempFile, dest: &std::path::Path| {
            file.persist_noclobber(dest)
                .map(drop)
                .map_err(|error| error.error)
        };
        persist(replica.index, &index)?;
        if let Err(error) = persist(replica.body, &path) {
            let _ = std::fs::remove_file(index);
            return Err(error);
        }
        super::media_store::sync_parent(&path)
    }
}

impl RawReceiveStore for NodeRawReceiveStore {
    fn target_path(&self, conv: ConversationId) -> io::Result<PathBuf> {
        self.part_path(conv)
            .ok_or_else(|| io::Error::other("direct attachment profile storage unavailable"))
    }

    fn bitmap(&self, conv: ConversationId) -> Option<Vec<u8>> {
        let path = self.bitmap_path(conv)?;
        std::fs::read(&path).ok()
    }

    fn save_bitmap(&self, conv: ConversationId, bitmap: &[u8]) -> io::Result<()> {
        let path = self
            .bitmap_path(conv)
            .ok_or_else(|| io::Error::other("storage not available for bitmap"))?;
        let temporary = path.with_extension("bitmap.tmp");
        let mut checkpoint = std::fs::File::create(&temporary)?;
        checkpoint.write_all(bitmap)?;
        checkpoint.sync_all()?;
        drop(checkpoint);
        #[cfg(windows)]
        move_file(&temporary, &path, Publication::Replace)?;
        #[cfg(not(windows))]
        std::fs::rename(temporary, &path)?;
        super::media_store::sync_parent(&path)
    }

    fn open_range_index(&self, conv: ConversationId) -> io::Result<std::fs::File> {
        let path = self
            .index_path(conv)
            .ok_or_else(|| io::Error::other("direct attachment profile storage unavailable"))?;
        let mut options = std::fs::OpenOptions::new();
        options.read(true).write(true).create(true).truncate(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
        }
        options.open(path)
    }

    fn manifest(&self, _: ConversationId) -> Option<AnyManifest> {
        None
    }

    fn is_complete(&self, conv: ConversationId) -> bool {
        self.completed_path(conv).is_some()
    }

    fn finalize(&self, conv: ConversationId) -> io::Result<()> {
        let part = self
            .part_path(conv)
            .ok_or_else(|| io::Error::other("raw receive storage unavailable"))?;
        let final_path = self
            .final_path(conv)
            .ok_or_else(|| io::Error::other("raw receive storage unavailable"))?;
        if !final_path.is_file() {
            #[cfg(windows)]
            move_file(&part, &final_path, Publication::NoReplace)?;
            #[cfg(not(windows))]
            std::fs::rename(part, &final_path)?;
        }
        super::media_store::sync_parent(&final_path)?;
        if let Some(bitmap) = self.bitmap_path(conv) {
            let _ = std::fs::remove_file(bitmap);
        }
        Ok(())
    }
}

#[cfg(windows)]
pub(in crate::node) mod windows_publication {
    use std::io;
    use std::os::windows::ffi::OsStrExt;
    use std::path::{Component, Path, Prefix};
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_NORMAL, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
        SetFileAttributesW,
    };

    pub(in crate::node) enum Publication {
        NoReplace,
        Replace,
    }

    pub(super) fn move_file(from: &Path, to: &Path, publication: Publication) -> io::Result<()> {
        move_wide(&wide_path(from)?, &wide_path(to)?, publication)
    }

    pub(in crate::node) fn publish_temp(
        mut from: tempfile::TempPath,
        to: &Path,
        publication: Publication,
    ) -> io::Result<()> {
        let source = wide_path(&from)?;
        let target = wide_path(to)?;
        // SAFETY: source is a live, NUL-terminated Windows path.
        // Match tempfile's persist semantics by clearing FILE_ATTRIBUTE_TEMPORARY.
        if unsafe { SetFileAttributesW(source.as_ptr(), FILE_ATTRIBUTE_NORMAL) } == 0 {
            return Err(io::Error::last_os_error());
        }
        move_wide(&source, &target, publication)?;
        from.disable_cleanup(true);
        Ok(())
    }

    fn move_wide(from: &[u16], to: &[u16], publication: Publication) -> io::Result<()> {
        // Omit MOVEFILE_COPY_ALLOWED so the staged file must move on the same volume.
        let flags = MOVEFILE_WRITE_THROUGH
            | match publication {
                Publication::NoReplace => 0,
                Publication::Replace => MOVEFILE_REPLACE_EXISTING,
            };
        // SAFETY: both arguments come from wide_path and remain alive during the call.
        if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), flags) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    fn wide_path(path: &Path) -> io::Result<Vec<u16>> {
        // On Windows, absolute normalizes ordinary paths without resolving links
        // and rejects interior NULs before they can be passed to the OS.
        let path = std::path::absolute(path)?;
        let mut wide: Vec<_> = path.as_os_str().encode_wide().collect();
        // Use extended-length DOS and UNC paths when they reach the Win32 limit.
        if wide.len() >= 260
            && let Some(Component::Prefix(prefix)) = path.components().next()
        {
            wide = match prefix.kind() {
                Prefix::Disk(_) => r"\\?\".encode_utf16().chain(wide).collect(),
                Prefix::UNC(..) => r"\\?\UNC\"
                    .encode_utf16()
                    .chain(wide.into_iter().skip(2))
                    .collect(),
                _ => wide,
            };
        }
        wide.push(0);
        Ok(wide)
    }
}

/// Wraps [`NodeRawReceiveStore`] with an injected manifest for the duration
/// of a single transfer session. The delivery runtime constructs one of these
/// per `RawChunks` attempt.
type Commit<'a> = dyn Fn(&NodeRawReceiveStore, ConversationId) -> io::Result<()> + Send + Sync + 'a;

pub(crate) struct NodeRawReceiveStoreWithManifest<'a> {
    inner: NodeRawReceiveStore,
    manifest: AnyManifest,
    conv: ConversationId,
    commit: Option<&'a Commit<'a>>,
    publication: Option<RawReceiveClaims>,
}

impl<'a> NodeRawReceiveStoreWithManifest<'a> {
    pub(in crate::node) fn new(storage: Arc<ProfileStorage>, manifest: AnyManifest) -> Self {
        let conv = manifest.file_conv();
        Self {
            inner: NodeRawReceiveStore::new(storage),
            manifest,
            conv,
            commit: None,
            publication: None,
        }
    }

    pub(crate) fn in_directory(directory: &std::path::Path, manifest: AnyManifest) -> Self {
        Self {
            conv: manifest.file_conv(),
            inner: NodeRawReceiveStore {
                anchor: Some(directory.join("custody")),
            },
            manifest,
            commit: None,
            publication: None,
        }
    }

    pub(crate) fn with_commit(mut self, commit: &'a Commit<'a>) -> Self {
        self.commit = Some(commit);
        self
    }

    pub(in crate::node) fn with_publication_guard(mut self, claims: &RawReceiveClaims) -> Self {
        self.publication = Some(claims.clone());
        self
    }

    pub(in crate::node) fn claim(&self, claims: &RawReceiveClaims) -> Option<RawReceiveTurn> {
        RawReceiveTurn::try_acquire(claims, &self.inner, self.conv)
    }
}

impl RawReceiveStore for NodeRawReceiveStoreWithManifest<'_> {
    fn target_path(&self, conv: ConversationId) -> io::Result<PathBuf> {
        self.inner.target_path(conv)
    }

    fn bitmap(&self, conv: ConversationId) -> Option<Vec<u8>> {
        self.inner.bitmap(conv)
    }

    fn save_bitmap(&self, conv: ConversationId, bitmap: &[u8]) -> io::Result<()> {
        self.inner.save_bitmap(conv, bitmap)
    }

    fn open_range_index(&self, conv: ConversationId) -> io::Result<std::fs::File> {
        self.inner.open_range_index(conv)
    }

    fn manifest(&self, conv: ConversationId) -> Option<AnyManifest> {
        if conv == self.conv {
            Some(self.manifest.clone())
        } else {
            None
        }
    }

    fn is_complete(&self, conv: ConversationId) -> bool {
        self.inner.is_complete(conv)
    }

    fn finalize(&self, conv: ConversationId) -> io::Result<()> {
        match self.commit {
            Some(commit) => commit(&self.inner, conv),
            None => {
                let active = self.publication.as_ref().map(RawReceiveClaims::active);
                if active
                    .as_ref()
                    .is_some_and(|claims| claims.get(&conv) != Some(&RawReceiveClaim::Receiving))
                {
                    return Err(io::ErrorKind::PermissionDenied.into());
                }
                self.inner.finalize(conv)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn locked_windows_checkpoint_keeps_previous_bitmap_until_retry() {
        use std::os::windows::fs::OpenOptionsExt as _;
        use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;

        let dir = tempfile::tempdir().unwrap();
        let store = NodeRawReceiveStore {
            anchor: Some(dir.path().join("profile.db")),
        };
        let file = ConversationId::new([7; 32]);
        store.save_bitmap(file, &[1]).unwrap();
        let checkpoint = store.bitmap_path(file).unwrap();
        let held = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(&checkpoint)
            .unwrap();
        assert!(store.save_bitmap(file, &[3]).is_err());
        assert_eq!(store.bitmap(file).as_deref(), Some(&[1][..]));
        drop(held);

        store.save_bitmap(file, &[3]).unwrap();
        assert_eq!(store.bitmap(file).as_deref(), Some(&[3][..]));
        assert!(!checkpoint.with_extension("bitmap.tmp").exists());
    }

    #[test]
    fn checkpoint_replacement_and_final_publication_recover_from_failure() {
        let dir = tempfile::tempdir().unwrap();
        let store = NodeRawReceiveStore {
            anchor: Some(dir.path().join("profile.db")),
        };
        let file = ConversationId::new([17; 32]);
        let part = store.target_path(file).unwrap();
        let final_path = store.final_path(file).unwrap();
        std::fs::write(&part, b"verified attachment").unwrap();
        store.save_bitmap(file, &[1]).unwrap();
        store.save_bitmap(file, &[3]).unwrap();
        assert_eq!(store.bitmap(file).as_deref(), Some(&[3][..]));

        std::fs::create_dir(&final_path).unwrap();
        assert!(store.finalize(file).is_err());
        assert!(!store.is_complete(file));
        assert_eq!(store.bitmap(file).as_deref(), Some(&[3][..]));
        assert_eq!(std::fs::read(&part).unwrap(), b"verified attachment");

        std::fs::remove_dir(&final_path).unwrap();
        store.finalize(file).unwrap();
        assert!(store.is_complete(file));
        assert_eq!(std::fs::read(&final_path).unwrap(), b"verified attachment");
        assert!(!part.exists());
        assert_eq!(store.bitmap(file), None);
        store.finalize(file).unwrap();
    }

    #[test]
    fn replica_publication_preserves_existing_completed_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let store = NodeRawReceiveStore {
            anchor: Some(dir.path().join("profile.db")),
        };
        let file = ConversationId::new([27; 32]);
        let final_path = store.final_path(file).unwrap();
        let index_path = store.index_path(file).unwrap();
        std::fs::write(&final_path, b"prior body").unwrap();

        let prepare = || {
            let mut staged = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
            staged.write_all(b"new bodyindex").unwrap();
            PreparedRawReplica::split(staged, 8).unwrap()
        };
        assert!(store.publish_replica(file, prepare()).is_err());
        assert_eq!(std::fs::read(&final_path).unwrap(), b"prior body");
        assert!(!index_path.exists());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);

        std::fs::remove_file(&final_path).unwrap();
        store.publish_replica(file, prepare()).unwrap();
        assert_eq!(std::fs::read(&final_path).unwrap(), b"new body");
        assert_eq!(std::fs::read(&index_path).unwrap(), b"index");
    }
}
