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
use std::io;
use std::path::PathBuf;
use std::sync::Arc;

/// Node-layer implementation of [`RawReceiveStore`].
///
/// Wraps an [`Arc<ProfileStorage>`] so it can be constructed cheaply and
/// passed into the async session layer without holding any locks.
pub(in crate::node) struct NodeRawReceiveStore {
    storage: Arc<ProfileStorage>,
}

impl NodeRawReceiveStore {
    pub(in crate::node) fn new(storage: Arc<ProfileStorage>) -> Self {
        Self { storage }
    }

    fn base_path(&self) -> Option<PathBuf> {
        // The participant database path doubles as a directory anchor.
        // e.g. /home/user/.meshtalk/profile.db  → /home/user/.meshtalk/
        let db = self.storage.participant_database()?;
        Some(db.storage_path().to_path_buf())
    }

    fn bitmap_path(&self, conv: ConversationId) -> Option<PathBuf> {
        let base = self.base_path()?;
        Some(base.with_file_name(format!(".raw-recv-{}.bitmap", hex::encode(conv.as_bytes()))))
    }

    fn part_path(&self, conv: ConversationId) -> Option<PathBuf> {
        let base = self.base_path()?;
        Some(base.with_file_name(format!(".raw-recv-{}.part", hex::encode(conv.as_bytes()))))
    }
}

impl RawReceiveStore for NodeRawReceiveStore {
    fn target_path(&self, conv: ConversationId) -> PathBuf {
        // Return the .part path; callers rename to the final destination.
        self.part_path(conv).unwrap_or_else(|| {
            PathBuf::from(format!("/tmp/.raw-recv-{}", hex::encode(conv.as_bytes())))
        })
    }

    fn bitmap(&self, conv: ConversationId) -> Option<Vec<u8>> {
        let path = self.bitmap_path(conv)?;
        std::fs::read(&path).ok()
    }

    fn save_bitmap(&self, conv: ConversationId, bitmap: &[u8]) -> io::Result<()> {
        let path = self
            .bitmap_path(conv)
            .ok_or_else(|| io::Error::other("storage not available for bitmap"))?;
        // Atomic-ish write: write to a tmp file then rename.
        let tmp = path.with_extension("bitmap.tmp");
        std::fs::write(&tmp, bitmap)?;
        std::fs::rename(&tmp, &path)?;
        Ok(())
    }

    fn manifest(&self, conv: ConversationId) -> Option<AnyManifest> {
        // Manifests are held in the Node's in-memory IndexedFileBook.
        // The store doesn't have direct access to it here, so we return None;
        // the manifest is injected by the caller in delivery_runtime instead.
        // See NodeRawReceiveStoreWithManifest below.
        let _ = conv;
        None
    }
}

/// Wraps [`NodeRawReceiveStore`] with an injected manifest for the duration
/// of a single transfer session. The delivery runtime constructs one of these
/// per `RawChunks` attempt.
pub(in crate::node) struct NodeRawReceiveStoreWithManifest {
    inner: NodeRawReceiveStore,
    manifest: AnyManifest,
    conv: ConversationId,
}

impl NodeRawReceiveStoreWithManifest {
    pub(in crate::node) fn new(storage: Arc<ProfileStorage>, manifest: AnyManifest) -> Self {
        let conv = manifest.file_conv();
        Self {
            inner: NodeRawReceiveStore::new(storage),
            manifest,
            conv,
        }
    }

    /// Remove the bitmap and part files after a completed or cancelled transfer.
    pub(in crate::node) fn cleanup(&self) {
        if let Some(p) = self.inner.bitmap_path(self.conv) {
            let _ = std::fs::remove_file(p);
        }
        if let Some(p) = self.inner.part_path(self.conv) {
            let _ = std::fs::remove_file(p);
        }
    }

    /// Finalize a completed receive: rename `.part` → `.raw-{conv}.bin` and
    /// delete the bitmap. Returns the path of the finalized plaintext file.
    ///
    /// The finalized `.bin` file is the plaintext attachment content, owned
    /// by this node's storage layer. Callers (e.g. the export system) can
    /// move or copy it to the user's chosen destination.
    pub(in crate::node) fn finalize(&self) -> std::io::Result<PathBuf> {
        let part = self.inner.part_path(self.conv).ok_or_else(|| {
            std::io::Error::other("storage not available for raw receive finalize")
        })?;
        let final_path = self
            .inner
            .base_path()
            .ok_or_else(|| std::io::Error::other("storage not available for raw receive finalize"))?
            .with_file_name(format!(".raw-{}.bin", hex::encode(self.conv.as_bytes())));
        std::fs::rename(&part, &final_path)?;
        // Remove bitmap after successful rename
        if let Some(bmp) = self.inner.bitmap_path(self.conv) {
            let _ = std::fs::remove_file(bmp);
        }
        Ok(final_path)
    }

    /// Return the `.part` path so the caller can rename it on completion.
    #[allow(dead_code)]
    pub(in crate::node) fn part_path(&self) -> PathBuf {
        self.inner.target_path(self.conv)
    }

    /// Return the finalized `.bin` path (may not exist yet).
    #[allow(dead_code)]
    pub(in crate::node) fn final_path(&self) -> Option<PathBuf> {
        Some(
            self.inner
                .base_path()?
                .with_file_name(format!(".raw-{}.bin", hex::encode(self.conv.as_bytes()))),
        )
    }

    /// Expose the bitmap path for callers that need to clean it up directly.
    pub(in crate::node) fn inner_bitmap_path(&self) -> Option<PathBuf> {
        self.inner.bitmap_path(self.conv)
    }
}

impl RawReceiveStore for NodeRawReceiveStoreWithManifest {
    fn target_path(&self, conv: ConversationId) -> PathBuf {
        self.inner.target_path(conv)
    }

    fn bitmap(&self, conv: ConversationId) -> Option<Vec<u8>> {
        self.inner.bitmap(conv)
    }

    fn save_bitmap(&self, conv: ConversationId, bitmap: &[u8]) -> io::Result<()> {
        self.inner.save_bitmap(conv, bitmap)
    }

    fn manifest(&self, conv: ConversationId) -> Option<AnyManifest> {
        if conv == self.conv {
            Some(self.manifest.clone())
        } else {
            None
        }
    }
}
