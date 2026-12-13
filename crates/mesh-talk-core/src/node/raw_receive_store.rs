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

#[derive(Debug)]
pub(in crate::node) struct RawReceivePublicationRevoked;

impl std::fmt::Display for RawReceivePublicationRevoked {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("direct attachment publication is no longer authorized")
    }
}

impl std::error::Error for RawReceivePublicationRevoked {}

impl From<RawReceivePublicationRevoked> for io::Error {
    fn from(error: RawReceivePublicationRevoked) -> Self {
        Self::new(io::ErrorKind::PermissionDenied, error)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RawReceiveClaim {
    Receiving,
    Publishing,
    Repairing,
    Cancelled,
    Cleaning,
}

#[derive(Clone, Default)]
pub(in crate::node) struct RawReceiveClaims(Arc<ClaimState>);

#[derive(Default)]
struct ClaimState {
    active: Mutex<ReceiveClaims>,
    released: tokio::sync::Notify,
}

#[derive(Default)]
struct ReceiveClaims {
    files: HashMap<ConversationId, FileClaim>,
    turns: usize,
}

#[derive(Default)]
struct FileClaim {
    phase: Option<RawReceiveClaim>,
    cache_probes: usize,
    revision: u64,
}

impl FileClaim {
    fn set_phase(&mut self, phase: Option<RawReceiveClaim>) {
        self.phase = phase;
        if !self.allows_cache_read() {
            self.revision = self.revision.wrapping_add(1);
        }
    }

    fn allows_cache_read(&self) -> bool {
        matches!(self.phase, None | Some(RawReceiveClaim::Receiving))
    }
}

impl ReceiveClaims {
    fn phase(&self, file: ConversationId) -> Option<RawReceiveClaim> {
        self.files.get(&file).and_then(|claim| claim.phase)
    }

    fn discard_idle_entry(&mut self, file: ConversationId) {
        if self
            .files
            .get(&file)
            .is_some_and(|claim| claim.phase.is_none() && claim.cache_probes == 0)
        {
            self.files.remove(&file);
        }
    }

    fn release(&mut self, file: ConversationId) {
        self.files
            .get_mut(&file)
            .expect("file claim exists until released")
            .set_phase(None);
        self.discard_idle_entry(file);
    }
}

impl RawReceiveClaims {
    fn active(&self) -> std::sync::MutexGuard<'_, ReceiveClaims> {
        self.0.active.lock().expect("direct receive claims lock")
    }

    fn observe_completed_cache<T>(
        &self,
        file: ConversationId,
        read: impl FnOnce() -> T,
    ) -> Option<T> {
        let revision = {
            let mut active = self.active();
            let claim = active.files.entry(file).or_default();
            if !claim.allows_cache_read() {
                return None;
            }
            // Keep this entry through I/O so that a complete publish or
            // removal between both checks cannot return a stale observation.
            claim.cache_probes += 1;
            claim.revision
        };
        let observed = read();
        let mut active = self.active();
        let claim = active.files.get_mut(&file).expect("cache probe owns entry");
        let unchanged = claim.revision == revision;
        claim.cache_probes -= 1;
        active.discard_idle_entry(file);
        drop(active);
        unchanged.then_some(observed)
    }

    pub(in crate::node) async fn wait_until_released(&self, file: ConversationId) {
        loop {
            let released = self.0.released.notified();
            tokio::pin!(released);
            released.as_mut().enable();
            if self.active().phase(file).is_none() {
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
        if active.turns >= MAX_ACTIVE_RECEIVES || active.phase(file).is_some() {
            return None;
        }
        active.files.entry(file).or_default().set_phase(Some(claim));
        active.turns += 1;
        Some(Self {
            claims: claims.clone(),
            store: store.clone(),
            file,
        })
    }

    pub(in crate::node) fn invalidate_damaged_cache(&self) -> io::Result<()> {
        let repairing = self.claims.active().phase(self.file) == Some(RawReceiveClaim::Repairing);
        if repairing {
            // The turn owns this file until drop. Unrelated transfers must
            // still be able to acquire their claims during filesystem work.
            self.store.remove(self.file)?;
        }
        // A cancelled turn performs any recall cleanup on drop.
        Ok(())
    }
}

impl Drop for RawReceiveTurn {
    fn drop(&mut self) {
        let mut active = self.claims.active();
        if active.phase(self.file) == Some(RawReceiveClaim::Cancelled) {
            // Keep the cancelled turn registered until its cleanup finishes.
            drop(active);
            if self.store.remove(self.file).is_err() {
                log::warn!("local direct attachment cleanup failed");
            }
            active = self.claims.active();
        }
        active.release(self.file);
        active.turns -= 1;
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
        let claim = active.files.entry(file).or_default();
        match claim.phase {
            None => claim.set_phase(Some(RawReceiveClaim::Cleaning)),
            Some(RawReceiveClaim::Cleaning | RawReceiveClaim::Cancelled) => return Ok(()),
            Some(_) => {
                claim.set_phase(Some(RawReceiveClaim::Cancelled));
                return Ok(());
            }
        }
        drop(active);
        let result = self.remove(file);
        claims.active().release(file);
        claims.0.released.notify_waiters();
        result
    }

    fn remove(&self, file: ConversationId) -> io::Result<()> {
        #[cfg(test)]
        tests::stall(tests::FilesystemStep::Remove);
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

    /// A resumed native transfer reuses its preallocated body and signed index.
    /// A stale or truncated file will be reserved again by the writer.
    pub(super) fn unreserved_bytes(&self, manifest: &AnyManifest) -> u64 {
        let file = manifest.file_conv();
        let missing = |path: Option<PathBuf>, size| {
            if path
                .and_then(|p| std::fs::symlink_metadata(p).ok())
                .is_some_and(|m| m.is_file() && m.len() == size)
            {
                0
            } else {
                size
            }
        };
        let index = crate::file::verified_ranges::Binding::from_manifest(manifest)
            .filter(|_| manifest.uses_verified_ranges())
            .map_or(0, |binding| binding.index_bytes());
        missing(self.part_path(file), manifest.size())
            .saturating_add(missing(self.index_path(file), index))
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
        self.completed_cache_path(claims, conv).is_some()
    }

    pub(in crate::node) fn completed_cache_path(
        &self,
        claims: &RawReceiveClaims,
        conv: ConversationId,
    ) -> Option<PathBuf> {
        claims
            .observe_completed_cache(conv, || {
                let path = self.completed_path(conv);
                #[cfg(test)]
                tests::stall(tests::FilesystemStep::CacheMetadata);
                path
            })
            .flatten()
    }

    pub(in crate::node) fn completed_replica_available(
        &self,
        claims: &RawReceiveClaims,
        manifest: &AnyManifest,
    ) -> bool {
        claims
            .observe_completed_cache(manifest.file_conv(), || self.open_replica(manifest).is_ok())
            .unwrap_or(false)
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
        let length = body.metadata()?.len();
        let chunk = u64::from(manifest.chunk_size().ok_or(io::ErrorKind::InvalidData)?);
        // Never advertise an extent past a short relay body, even after
        // corruption or an interrupted resize.
        if length > manifest.size()
            || chunk == 0
            || (length < manifest.size()
                && (!length.is_multiple_of(chunk)
                    || available.iter().enumerate().any(|(i, byte)| {
                        *byte != 0
                            && i as u64 * 8 + u64::from(8 - byte.leading_zeros()) > length / chunk
                    })))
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
        #[cfg(test)]
        tests::stall(tests::FilesystemStep::SyncPublication);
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
    body_limit: Option<u64>,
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
            body_limit: None,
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
            body_limit: None,
        }
    }

    pub(crate) fn with_body_limit(mut self, limit: u64) -> Self {
        self.body_limit = Some(limit);
        self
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
    fn body_limit(&self) -> Option<u64> {
        self.body_limit
    }

    fn target_path(&self, conv: ConversationId) -> io::Result<PathBuf> {
        self.inner.target_path(conv)
    }

    fn bitmap(&self, conv: ConversationId) -> Option<Vec<u8>> {
        self.inner.bitmap(conv)
    }

    fn save_bitmap(&self, conv: ConversationId, bitmap: &[u8]) -> io::Result<()> {
        // Check before replacing the durable checkpoint. If another process filled
        // the volume, no lane can publish a stale bitmap over a newer checkpoint.
        if !bitmap.is_empty() && self.body_limit.is_none() {
            let path = self.inner.target_path(conv)?;
            let directory = path.parent().ok_or(io::ErrorKind::NotFound)?;
            crate::storage::space::require(directory, (4 << 20) + bitmap.len() as u64)?;
        }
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
            None => self.finalize_receive(conv),
        }
    }
}

impl NodeRawReceiveStoreWithManifest<'_> {
    fn finalize_receive(&self, conv: ConversationId) -> io::Result<()> {
        let Some(claims) = &self.publication else {
            return self.inner.finalize(conv);
        };
        {
            let mut active = claims.active();
            let claim = active
                .files
                .get_mut(&conv)
                .filter(|claim| claim.phase == Some(RawReceiveClaim::Receiving))
                .ok_or(RawReceivePublicationRevoked)?;
            claim.set_phase(Some(RawReceiveClaim::Publishing));
        }
        let published = self.inner.finalize(conv);
        let mut active = claims.active();
        let claim = active
            .files
            .get_mut(&conv)
            .filter(|claim| claim.phase == Some(RawReceiveClaim::Publishing))
            .ok_or(RawReceivePublicationRevoked)?;
        // A recall can cancel a publishing turn while filesystem work runs.
        // That turn will reclaim its files on drop and may not report success.
        claim.set_phase(Some(RawReceiveClaim::Receiving));
        published
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::sync::mpsc;
    use std::time::Duration;

    #[derive(Clone, Copy, PartialEq, Eq)]
    pub(super) enum FilesystemStep {
        CacheMetadata,
        Remove,
        SyncPublication,
    }

    struct FilesystemStall {
        step: FilesystemStep,
        entered: mpsc::Sender<()>,
        release: mpsc::Receiver<()>,
    }

    thread_local! {
        static STALL: Cell<Option<FilesystemStall>> = const { Cell::new(None) };
    }

    pub(super) fn stall(step: FilesystemStep) {
        STALL.with(|slot| {
            if let Some(stall) = slot.take() {
                if stall.step == step {
                    stall.entered.send(()).unwrap();
                    stall.release.recv_timeout(Duration::from_secs(10)).unwrap();
                } else {
                    slot.set(Some(stall));
                }
            }
        });
    }

    fn with_filesystem_stall<T: Send>(
        step: FilesystemStep,
        work: impl FnOnce() -> T + Send,
        probe: impl FnOnce() + Send,
    ) -> T {
        std::thread::scope(|scope| {
            let (entered, started) = mpsc::channel();
            let (release, held) = mpsc::channel();
            let worker = scope.spawn(move || {
                STALL.set(Some(FilesystemStall {
                    step,
                    entered,
                    release: held,
                }));
                work()
            });
            started.recv_timeout(Duration::from_secs(3)).unwrap();
            let (done, observed) = mpsc::channel();
            let observer = scope.spawn(move || {
                probe();
                done.send(()).unwrap();
            });
            let observation = observed.recv_timeout(Duration::from_secs(3));
            // Always let the real filesystem operation finish before joining
            // the observer, including when a regression blocked its progress.
            release.send(()).unwrap();
            let result = worker.join().unwrap();
            observation
                .expect("independent progress and recall should finish while file I/O is held");
            observer.join().unwrap();
            result
        })
    }

    fn plain_store(
        directory: &std::path::Path,
        file: ConversationId,
        claims: &RawReceiveClaims,
    ) -> NodeRawReceiveStoreWithManifest<'static> {
        let author = crate::identity::device::DeviceIdentity::generate();
        let checksum = crate::file::chunk_hash(b"body");
        let manifest = AnyManifest::V6 {
            inner: Box::new(AnyManifest::V2(crate::file::FileManifestV2 {
                name: "test.bin".into(),
                size: 4,
                mime: "application/octet-stream".into(),
                checksum,
                file_key: [0; 32],
                file_nonce: [0; 8],
                file_conv: file,
                chunk_size: 4,
                chunk_count: 1,
                chunk_hashes: Vec::new(),
            })),
            mode: crate::file::TransferMode::PlainTcp,
            range_author: Some(author.public().ed25519_pub),
            layout: None,
        };
        let binding = crate::file::verified_ranges::Binding::from_manifest(&manifest).unwrap();
        let store = NodeRawReceiveStoreWithManifest::in_directory(directory, manifest)
            .with_publication_guard(claims);
        binding
            .append_index(store.open_range_index(file).unwrap(), &[checksum], &author)
            .unwrap();
        store
    }

    fn assert_independent_progress(
        claims: &RawReceiveClaims,
        store: &NodeRawReceiveStore,
        other: ConversationId,
        probe: impl FnOnce(),
    ) {
        let _turn = RawReceiveTurn::try_acquire(claims, store, other).unwrap();
        assert!(store.completed_cache_available(claims, other));
        probe();
    }

    #[test]
    fn native_capacity_counts_new_allocations_only() {
        let dir = tempfile::tempdir().unwrap();
        let file = ConversationId::new([8; 32]);
        let store = plain_store(dir.path(), file, &RawReceiveClaims::default());
        let remaining = || store.inner.unreserved_bytes(&store.manifest);
        assert_eq!(remaining(), 4);
        let path = store.target_path(file).unwrap();
        std::fs::write(&path, b"body").unwrap();
        assert_eq!(remaining(), 0);
        std::fs::write(path, b"x").unwrap();
        assert_eq!(remaining(), 4);
        std::fs::remove_file(store.inner.index_path(file).unwrap()).unwrap();
        assert_eq!(remaining(), 4 + 32 + 64);
    }

    #[test]
    fn recall_during_plain_publication_rejects_completion_and_cleans_exact_file() {
        let dir = tempfile::tempdir().unwrap();
        let file = ConversationId::new([1; 32]);
        let other = ConversationId::new([2; 32]);
        let claims = RawReceiveClaims::default();
        let store = plain_store(dir.path(), file, &claims);
        let inner = &store.inner;
        std::fs::write(inner.target_path(file).unwrap(), b"body").unwrap();
        inner.save_bitmap(file, &[1]).unwrap();
        std::fs::write(inner.final_path(other).unwrap(), b"other").unwrap();

        let turn = store.claim(&claims).unwrap();
        let result = with_filesystem_stall(
            FilesystemStep::SyncPublication,
            || store.finalize(file),
            || {
                assert!(inner.open_replica(&store.manifest).is_ok());
                assert_independent_progress(&claims, inner, other, || {
                    assert!(!inner.completed_cache_available(&claims, file));
                    assert!(!inner.completed_replica_available(&claims, &store.manifest));
                    inner.remove_unreferenced(&claims, file).unwrap();
                    assert!(store.claim(&claims).is_none());
                    assert!(!inner.completed_cache_available(&claims, file));
                    assert!(!inner.completed_replica_available(&claims, &store.manifest));
                });
            },
        );
        let error = result.unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        assert!(
            error
                .get_ref()
                .is_some_and(|source| source.is::<RawReceivePublicationRevoked>())
        );
        assert!(!inner.completed_cache_available(&claims, file));
        drop(turn);
        assert!(store.claim(&claims).is_some());
        assert!(!inner.final_path(file).unwrap().exists());
        assert!(!inner.index_path(file).unwrap().exists());
        assert_eq!(inner.bitmap(file), None);
        assert_eq!(
            std::fs::read(inner.final_path(other).unwrap()).unwrap(),
            b"other"
        );
    }

    fn assert_recall_cleanup_is_file_scoped(cancel_turn: bool) {
        let dir = tempfile::tempdir().unwrap();
        let store = NodeRawReceiveStore {
            anchor: Some(dir.path().join("profile.db")),
        };
        let file = ConversationId::new([3; 32]);
        let other = ConversationId::new([4; 32]);
        let claims = RawReceiveClaims::default();
        let final_path = store.final_path(file).unwrap();
        std::fs::write(&final_path, b"recalled").unwrap();
        std::fs::write(store.final_path(other).unwrap(), b"other").unwrap();
        let turn = cancel_turn.then(|| {
            let turn = RawReceiveTurn::try_acquire(&claims, &store, file).unwrap();
            store.remove_unreferenced(&claims, file).unwrap();
            turn
        });

        with_filesystem_stall(
            FilesystemStep::Remove,
            || match turn {
                Some(turn) => drop(turn),
                None => store.remove_unreferenced(&claims, file).unwrap(),
            },
            || {
                assert!(final_path.is_file());
                assert_independent_progress(&claims, &store, other, || {
                    assert!(RawReceiveTurn::try_acquire(&claims, &store, file).is_none());
                    assert!(!store.completed_cache_available(&claims, file));
                    store.remove_unreferenced(&claims, file).unwrap();
                });
            },
        );
        assert!(!final_path.exists());
        assert!(RawReceiveTurn::try_acquire(&claims, &store, file).is_some());
        assert_eq!(
            std::fs::read(store.final_path(other).unwrap()).unwrap(),
            b"other"
        );
    }

    #[test]
    fn idle_plain_recall_allows_unrelated_file_progress_during_cleanup() {
        assert_recall_cleanup_is_file_scoped(false);
    }

    #[test]
    fn cancelled_plain_receive_allows_unrelated_file_progress_during_cleanup() {
        assert_recall_cleanup_is_file_scoped(true);
    }

    #[test]
    fn completed_plain_cache_probe_rejects_path_when_recall_finishes_during_stat() {
        let dir = tempfile::tempdir().unwrap();
        let file = ConversationId::new([5; 32]);
        let claims = RawReceiveClaims::default();
        let store = plain_store(dir.path(), file, &claims);
        let inner = &store.inner;
        let path = inner.final_path(file).unwrap();
        std::fs::write(&path, b"body").unwrap();

        let observed = with_filesystem_stall(
            FilesystemStep::CacheMetadata,
            || inner.completed_cache_path(&claims, file),
            || {
                inner.remove_unreferenced(&claims, file).unwrap();
                assert!(!path.exists());
                assert!(store.claim(&claims).is_some());
            },
        );

        assert_eq!(observed, None);
        assert!(claims.active().files.is_empty());
    }

    #[test]
    fn failed_idle_plain_recall_releases_claim_for_retry() {
        let dir = tempfile::tempdir().unwrap();
        let store = NodeRawReceiveStore {
            anchor: Some(dir.path().join("profile.db")),
        };
        let file = ConversationId::new([6; 32]);
        let claims = RawReceiveClaims::default();
        let part = store.target_path(file).unwrap();
        let obstruction = store.final_path(file).unwrap();
        std::fs::write(&part, b"body").unwrap();
        std::fs::create_dir(&obstruction).unwrap();

        assert!(store.remove_unreferenced(&claims, file).is_err());
        assert!(part.is_file());
        assert!(RawReceiveTurn::try_acquire(&claims, &store, file).is_some());
        std::fs::remove_dir(&obstruction).unwrap();
        store.remove_unreferenced(&claims, file).unwrap();
        assert!(!part.exists());
        assert!(claims.active().files.is_empty());
    }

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
        let file = ConversationId::new([17; 32]);
        let claims = RawReceiveClaims::default();
        let store = plain_store(dir.path(), file, &claims);
        let _turn = store.claim(&claims).unwrap();
        let part = store.target_path(file).unwrap();
        let final_path = store.inner.final_path(file).unwrap();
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
