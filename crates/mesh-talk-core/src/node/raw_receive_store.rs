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

const MAX_ACTIVE_RECEIVES: usize = 4;
#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::node) enum RawReceiveClaim {
    Receiving,
    Repairing,
    Cancelled,
}

pub(in crate::node) type RawReceiveClaims = Mutex<HashMap<ConversationId, RawReceiveClaim>>;

pub(in crate::node) struct RawReceiveTurn<'a> {
    claims: &'a RawReceiveClaims,
    store: &'a NodeRawReceiveStore,
    file: ConversationId,
}

impl<'a> RawReceiveTurn<'a> {
    pub(in crate::node) fn try_acquire(
        claims: &'a RawReceiveClaims,
        store: &'a NodeRawReceiveStore,
        file: ConversationId,
    ) -> Option<Self> {
        Self::try_claim(claims, store, file, RawReceiveClaim::Receiving)
    }

    pub(in crate::node) fn try_acquire_repair(
        claims: &'a RawReceiveClaims,
        store: &'a NodeRawReceiveStore,
        file: ConversationId,
    ) -> Option<Self> {
        Self::try_claim(claims, store, file, RawReceiveClaim::Repairing)
    }

    fn try_claim(
        claims: &'a RawReceiveClaims,
        store: &'a NodeRawReceiveStore,
        file: ConversationId,
        claim: RawReceiveClaim,
    ) -> Option<Self> {
        let mut active = claims.lock().expect("direct receive claims lock");
        if active.len() >= MAX_ACTIVE_RECEIVES || active.contains_key(&file) {
            return None;
        }
        active.insert(file, claim);
        Some(Self {
            claims,
            store,
            file,
        })
    }

    pub(in crate::node) fn invalidate_damaged_cache(&self) -> io::Result<()> {
        let repairing = self
            .claims
            .lock()
            .expect("direct receive claims lock")
            .get(&self.file)
            == Some(&RawReceiveClaim::Repairing);
        if repairing {
            // The turn owns this file until drop. Unrelated transfers must
            // still be able to acquire their claims during filesystem work.
            self.store.remove(self.file)?;
        }
        // A concurrent recall marks this turn cancelled and owns its cleanup.
        Ok(())
    }
}

impl Drop for RawReceiveTurn<'_> {
    fn drop(&mut self) {
        let mut active = self.claims.lock().expect("direct receive claims lock");
        if active.remove(&self.file) == Some(RawReceiveClaim::Cancelled)
            && self.store.remove(self.file).is_err()
        {
            log::warn!("local direct attachment cleanup failed");
        }
    }
}

/// Node-layer implementation of [`RawReceiveStore`].
///
/// Uses the directory selected by the owning participant or relay profile.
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
        let mut active = claims.lock().expect("direct receive claims lock");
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
        let active = claims.lock().expect("direct receive claims lock");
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
        replica
            .index
            .persist_noclobber(&index)
            .map_err(|error| error.error)?;
        if let Err(error) = replica.body.persist_noclobber(&path) {
            let _ = std::fs::remove_file(index);
            return Err(error.error);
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
            std::fs::rename(part, &final_path)?;
        }
        super::media_store::sync_parent(&final_path)?;
        if let Some(bitmap) = self.bitmap_path(conv) {
            let _ = std::fs::remove_file(bitmap);
        }
        Ok(())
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
    publication: Option<&'a RawReceiveClaims>,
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

    pub(in crate::node) fn with_publication_guard(mut self, claims: &'a RawReceiveClaims) -> Self {
        self.publication = Some(claims);
        self
    }

    pub(in crate::node) fn claim<'store>(
        &'store self,
        claims: &'store RawReceiveClaims,
    ) -> Option<RawReceiveTurn<'store>> {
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
                let active = self
                    .publication
                    .map(|claims| claims.lock().expect("direct receive claims lock"));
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
