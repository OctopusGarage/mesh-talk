//! Profile-owned immutable snapshots for outgoing direct attachments.
//!
//! The delivery journal is the owner of a published snapshot. The payload
//! starts at offset zero, followed by the PlainTcp SHA-256 index. Both become
//! durable before the journal can accept the offer.

use super::Node;
use super::delivery_store::DeliveryStore;
use super::session::raw_file::Source;
use crate::eventlog::{ConversationId, LogError};
use crate::file::{AnyManifest, TransferMode};
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub(super) const MAX_SNAPSHOTS: usize = 4;
const SNAPSHOT_PREFIX: &str = "source-";
const PREPARATION_PREFIX: &str = "prepare-";

fn check_snapshot_capacity(dir: &Path) -> io::Result<()> {
    let mut count = 0;
    for entry in std::fs::read_dir(dir)? {
        if entry?
            .file_name()
            .to_string_lossy()
            .starts_with(SNAPSHOT_PREFIX)
        {
            count += 1;
            if count >= MAX_SNAPSHOTS {
                return Err(io::Error::other(
                    "direct attachment staging capacity reached",
                ));
            }
        }
    }
    Ok(())
}

fn snapshot_path(dir: &Path, conv: ConversationId) -> PathBuf {
    dir.join(format!("{SNAPSHOT_PREFIX}{}", hex::encode(conv.as_bytes())))
}

impl Node {
    fn raw_source_directory(&self) -> io::Result<PathBuf> {
        let database = self
            .storage
            .participant_database()
            .ok_or_else(|| io::Error::other("direct attachment profile storage unavailable"))?;
        Ok(database.storage_path().with_extension("direct-files"))
    }

    pub(super) fn prepare_raw_source(&self) -> io::Result<tempfile::NamedTempFile> {
        let dir = self.raw_source_directory()?;
        std::fs::create_dir_all(&dir)?;
        check_snapshot_capacity(&dir)?;
        // The directory entry must survive along with subsequently published files.
        super::media_store::sync_parent(&dir)?;
        tempfile::Builder::new()
            .prefix(PREPARATION_PREFIX)
            .tempfile_in(dir)
    }

    pub(super) fn publish_raw_source(
        &self,
        conv: ConversationId,
        prepared: tempfile::NamedTempFile,
    ) -> io::Result<()> {
        let dir = self.raw_source_directory()?;
        check_snapshot_capacity(&dir)?;
        let path = snapshot_path(&dir, conv);
        prepared
            .persist_noclobber(&path)
            .map_err(|error| error.error)?;
        super::media_store::sync_parent(&path)
    }

    pub(super) fn load_raw_source(&self, manifest: &AnyManifest) -> io::Result<Arc<Source>> {
        let mut sources = self.raw_sources.lock().expect("raw sources lock");
        let conv = manifest.file_conv();
        if let Some(source) = sources.get(&conv) {
            return Ok(Arc::clone(source));
        }
        let path = snapshot_path(&self.raw_source_directory()?, conv);
        let file = File::open(&path)?;
        let hash_bytes = if manifest.uses_verified_ranges() {
            crate::file::verified_ranges::Binding::from_manifest(manifest)
                .ok_or(io::ErrorKind::InvalidData)?
                .index_bytes()
        } else if manifest.transfer_mode() == TransferMode::PlainTcp {
            u64::from(manifest.chunk_count()) * 32
        } else {
            0
        };
        if file.metadata()?.len() != manifest.size() + hash_bytes {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "direct attachment snapshot length",
            ));
        }
        let source = Arc::new(Source {
            #[cfg(not(windows))]
            file,
            #[cfg(windows)]
            path,
            revoked: std::sync::atomic::AtomicBool::new(false),
        });
        sources.insert(conv, Arc::clone(&source));
        Ok(source)
    }

    pub(super) fn reclaim_inactive_raw_source(
        &self,
        delivery: &DeliveryStore,
        conv: ConversationId,
    ) {
        if !raw_source_pending(delivery, conv) {
            self.reclaim_raw_source(conv);
        }
    }

    fn reclaim_raw_source(&self, conv: ConversationId) {
        let mut sources = self.raw_sources.lock().expect("raw sources lock");
        if let Some(source) = sources.remove(&conv) {
            source
                .revoked
                .store(true, std::sync::atomic::Ordering::Release);
        }
        if let Ok(dir) = self.raw_source_directory() {
            let _ = std::fs::remove_file(snapshot_path(&dir, conv));
        }
    }

    /// Run once while opening the profile. Reconcile the journal before
    /// treating an unmatched snapshot as an orphan.
    pub(super) fn recover_raw_sources(&self) -> Result<(), LogError> {
        let Ok(dir) = self.raw_source_directory() else {
            return Ok(());
        };
        let entries = match std::fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error.into()),
        };
        let mut delivery = self.delivery.lock().expect("delivery lock");
        self.recover_delivery(&mut delivery)?;
        for entry in entries {
            let entry = entry?;
            let name = entry.file_name();
            let name = name.to_string_lossy();
            let retired = name
                .strip_prefix(SNAPSHOT_PREFIX)
                .and_then(|id| <[u8; 32]>::try_from(hex::decode(id).ok()?).ok())
                .is_some_and(|bytes| !raw_source_pending(&delivery, ConversationId::new(bytes)));
            if entry.file_type()?.is_file() && (retired || name.starts_with(PREPARATION_PREFIX)) {
                std::fs::remove_file(entry.path())?;
            }
        }
        Ok(())
    }
}

fn raw_source_pending(delivery: &DeliveryStore, conv: ConversationId) -> bool {
    delivery.cards_for_file(conv).iter().any(|file| {
        !file.transfer_mode.is_encrypted() && file.destinations.iter().any(|dest| dest.active)
    })
}
