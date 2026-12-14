//! Local retention stages verified ciphertext outside the collection lock.
use super::*;
use crate::node::media_store::PreparedMediaWrite;
use std::{
    io::{self, Read, Write},
    path::PathBuf,
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};

#[derive(Default)]
pub(in crate::node) struct Jobs(Mutex<BTreeMap<String, std::sync::Arc<Progress>>>);
#[derive(Default)]
struct Progress {
    bytes: AtomicU64,
    cancel: AtomicBool,
}
struct Job<'a>(&'a Jobs, String);
impl Drop for Job<'_> {
    fn drop(&mut self) {
        self.0.0.lock().unwrap().remove(&self.1);
    }
}

#[derive(Serialize)]
pub struct FavoriteStorage {
    pub path: PathBuf,
    pub bytes: u64,
    pub available_bytes: Option<u64>,
    pub budget_bytes: Option<u64>,
    pub online: bool,
    pub total: usize,
    pub retained: usize,
    pub offset: usize,
    pub files: Vec<StoredFile>,
}
#[derive(Serialize)]
pub struct StoredFile {
    pub file_conv: String,
    pub name: String,
    pub size: u64,
    pub retained: bool,
    pub expires_at_ms: Option<u64>,
    pub observed_replicas: usize,
}
fn file_error(e: impl std::fmt::Display) -> NodeError {
    NodeError::File(e.to_string())
}

// Bridge write-oriented authenticated decoders to the media store reader.
// Dropping the receiver wakes a blocked producer on failure or cancellation.
struct Pipe(std::sync::mpsc::SyncSender<Vec<u8>>);
impl Write for Pipe {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let n = buf.len().min(65536);
        self.0
            .send(buf[..n].to_vec())
            .map_err(|_| io::ErrorKind::BrokenPipe)?;
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
struct Source(std::sync::mpsc::Receiver<Vec<u8>>, io::Cursor<Vec<u8>>);
impl Read for Source {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() {
            return Ok(0);
        }
        loop {
            let n = self.1.read(out)?;
            if n > 0 {
                return Ok(n);
            }
            let Ok(next) = self.0.recv() else {
                return Ok(0);
            };
            self.1 = io::Cursor::new(next);
        }
    }
}
struct Verified<'a, R>(&'a mut R, Sha256, &'a Progress);
impl<R: Read> Read for Verified<'_, R> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let n = self.0.read(out)?;
        self.1.update(&out[..n]);
        self.2.bytes.fetch_add(n as u64, Ordering::Relaxed);
        Ok(n)
    }
}
impl Node {
    pub fn favorite_progress(&self, id: &str, cancel: bool) -> Option<u64> {
        let jobs = self.favorite_jobs.0.lock().unwrap();
        let job = jobs.get(id)?;
        if cancel {
            job.cancel.store(true, Ordering::Release);
        }
        Some(job.bytes.load(Ordering::Relaxed))
    }

    fn stage_favorite(
        &self,
        file: &FavoriteFile,
        expected: [u8; 32],
        reader: &mut impl Read,
        progress: &Progress,
    ) -> Result<PreparedMediaWrite, NodeError> {
        let id =
            conversation(&file.file_conv).ok_or_else(|| invalid("invalid favorite attachment"))?;
        let mut checked = Verified(reader, Sha256::new(), progress);
        let write = self
            .favorite_media
            .prepare_from_reader_if(id, &file.name, &mut checked, file.size, || {
                if progress.cancel.load(Ordering::Acquire) {
                    return Err(io::Error::other("favorite copy cancelled"));
                }
                Ok(())
            })
            .map_err(file_error)?;
        if checked.read(&mut [0]).map_err(file_error)? != 0
            || <[u8; 32]>::from(checked.1.finalize()) != expected
        {
            return Err(file_error("favorite attachment checksum mismatch"));
        }
        self.favorite_media
            .reuse_ciphertext(write, expected, file.size, || {
                if progress.cancel.load(Ordering::Acquire) {
                    return Err(io::Error::other("favorite copy cancelled"));
                }
                Ok(())
            })
            .map_err(file_error)
    }

    pub(super) fn prepare_favorite(
        &self,
        file: &FavoriteFile,
        local: Option<&Path>,
    ) -> Result<Option<PreparedMediaWrite>, NodeError> {
        let id = conversation(&file.file_conv).ok_or_else(|| invalid("invalid attachment"))?;
        if file.size > MAX_FAVORITE_FILE_BYTES {
            return Err(invalid("favorite exceeds transfer limit"));
        }
        let manifest = self.active_attachment_manifest(id)?;
        if manifest
            .as_ref()
            .is_some_and(|m| m.protection().is_some() || m.original_size() != file.size)
        {
            return Err(invalid("favorite attachment is no longer eligible"));
        }
        if local.is_none() && !self.file_ready_to_save(id)? {
            return Ok(None);
        }
        let expected = manifest
            .as_ref()
            .map(|m| m.original_checksum())
            .or(self
                .favorite_media
                .expected_digest(id)
                .map_err(file_error)?)
            .ok_or_else(|| invalid("original checksum unavailable"))?;
        if self
            .favorite_media
            .budget()
            .is_some_and(|limit| file.size > limit)
        {
            return Err(file_error("favorite storage budget exceeded"));
        }
        if !self.favorite_media.online() {
            return Err(file_error("favorite storage offline"));
        }
        if crate::storage::space::available_bytes(&self.favorite_media.root())
            .map_err(file_error)?
            < file.size + file.size.div_ceil(65536).max(1) * 16 + 24
        {
            return Err(file_error(
                "insufficient free space for favorite attachment",
            ));
        }
        let progress = std::sync::Arc::new(Progress::default());
        {
            let mut jobs = self.favorite_jobs.0.lock().unwrap();
            if jobs.contains_key(&file.file_conv) || jobs.len() >= 4 {
                return Err(file_error("favorite copy busy"));
            }
            jobs.insert(file.file_conv.clone(), progress.clone());
        }
        let _job = Job(&self.favorite_jobs, file.file_conv.clone());
        let stage = |r: &mut std::fs::File| self.stage_favorite(file, expected, r, &progress);
        if let Some(path) = local {
            if !std::fs::symlink_metadata(path)
                .map_err(file_error)?
                .is_file()
            {
                return Err(invalid("select a regular file"));
            }
            let mut input = std::fs::File::open(path).map_err(file_error)?;
            if input.metadata().map_err(file_error)?.len() != file.size {
                return Err(invalid("original file size mismatch"));
            }
            return stage(&mut input).map(Some);
        }
        let manifest = manifest.ok_or_else(|| invalid("missing original attachment"))?;
        let media = self.media.contains(id);
        let raw = crate::node::raw_receive_store::NodeRawReceiveStore::new(self.storage.clone());
        let cache = (!manifest.transfer_mode().is_encrypted())
            .then(|| raw.completed_cache_path(&self.raw_receive_claims, id))
            .flatten();
        if !media && manifest.snapshot_layout().is_none() {
            if let Some(path) = cache {
                return stage(&mut std::fs::File::open(path).map_err(file_error)?).map(Some);
            }
            let mut chunks = crate::node::files::chunks::PlaintextChunks::new(self, &manifest)?;
            let write = self.stage_favorite(file, expected, &mut chunks, &progress)?;
            chunks.finish().map_err(file_error)?;
            return Ok(Some(write));
        }
        std::thread::scope(|scope| {
            let (send, receive) = std::sync::mpsc::sync_channel(2);
            let worker = scope.spawn(move || -> io::Result<()> {
                let mut out = Pipe(send);
                if media {
                    self.media.copy_decrypted(id, &mut out)?;
                } else {
                    let path = cache.ok_or_else(|| io::Error::other("snapshot unavailable"))?;
                    manifest.snapshot_layout().unwrap().restore(
                        &mut std::fs::File::open(path)?,
                        &mut out,
                        || Ok(()),
                    )?;
                }
                Ok(())
            });
            let write = self.stage_favorite(
                file,
                expected,
                &mut Source(receive, Default::default()),
                &progress,
            );
            let source = worker
                .join()
                .map_err(|_| file_error("favorite decoder interrupted"))?;
            let write = write?;
            source.map_err(file_error)?;
            Ok(Some(write))
        })
    }
    /// Charge the entire batch before publishing its first file. Replacements
    /// do not count twice. The caller owns the collection commit lock.
    pub(super) fn check_favorite_budget(
        &self,
        additions: impl IntoIterator<Item = (ConversationId, u64)>,
    ) -> Result<(), NodeError> {
        let Some(limit) = self.favorite_media.budget() else {
            return Ok(());
        };
        let mut used = 0u64;
        let mut replacing = std::collections::HashSet::new();
        for (id, size) in additions {
            replacing.insert(id);
            used = used.saturating_add(size);
        }
        if replacing.is_empty() {
            return Ok(());
        }
        for entry in self.favorite_media.managed_files().map_err(file_error)? {
            let (id, _) = entry.map_err(file_error)?;
            if !replacing.contains(&id) {
                used = used.saturating_add(
                    self.favorite_media
                        .retained_size(id)
                        .map_err(file_error)?
                        .unwrap_or(0),
                );
            }
            if used > limit {
                break;
            }
        }
        if used > limit {
            return Err(file_error("favorite storage budget exceeded"));
        }
        Ok(())
    }
    pub(in crate::node) fn publish_favorite_media(
        &self,
        write: PreparedMediaWrite,
        size: u64,
    ) -> Result<(), NodeError> {
        self.check_favorite_budget([(write.id(), size)])?;
        self.favorite_media
            .publish_retained(write)
            .map_err(file_error)
    }
    pub(super) fn commit_favorite_retry(
        &self,
        id: ConversationId,
        write: PreparedMediaWrite,
        size: u64,
    ) -> Result<(), NodeError> {
        let store = self.favorites.lock().unwrap();
        if !store.current.values().any(|r| {
            !r.removed
                && r.favorite.messages.iter().any(|m| {
                    m.expires_at_ms.is_none_or(|end| end > self.expiry_now())
                        && m.file.as_ref().is_some_and(|f| {
                            conversation(&f.file_conv) == Some(id) && f.size == size
                        })
                })
                && !self.favorite_has_protected_content(&r.favorite)
        }) {
            return Err(invalid("favorite no longer available"));
        }
        self.publish_favorite_media(write, size)?;
        drop(store);
        self.note_account_local_change();
        Ok(())
    }
    pub fn retain_favorite_file(
        &self,
        id: ConversationId,
        local: Option<&Path>,
        guard: impl FnOnce(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError>,
    ) -> Result<(), NodeError> {
        let file = self
            .favorite_file_metadata(id)
            .ok_or_else(|| invalid("favorite no longer available"))?;
        let mut write = self.prepare_favorite(&file, local)?;
        if write.is_none() {
            return Err(file_error(
                "attachment not available locally; receive the file first",
            ));
        }
        guard(&mut || {
            self.commit_favorite_retry(
                id,
                write.take().ok_or_else(|| invalid("already committed"))?,
                file.size,
            )
        })?;
        if write.is_some() {
            return Err(invalid("favorite copy not authorized"));
        }
        Ok(())
    }
    /// Authenticate all blocks only for an explicit integrity check. Normal
    /// visibility refreshes must never stream an attachment in the background.
    pub fn verify_favorite_file(&self, id: ConversationId) -> &'static str {
        let Some(file) = self.favorite_file_metadata(id) else {
            return "expired";
        };
        let state = self.favorite_file_status(id);
        if state != "retained" {
            return state;
        }
        let mut hash = Sha256::new();
        let result = self.favorite_media.copy_decrypted(id, &mut hash);
        if self.favorite_file_metadata(id).as_ref() != Some(&file) {
            return "expired";
        }
        if !self.favorite_media.online() {
            return "unavailable";
        }
        if result.ok() != Some(file.size) {
            return "corrupted";
        }
        let digest: [u8; 32] = hash.finalize().into();
        match self.favorite_media.expected_digest(id) {
            Ok(Some(expected)) if digest != expected => "corrupted",
            Err(_) => "corrupted",
            _ => "retained",
        }
    }
    pub fn favorite_file_status(&self, id: ConversationId) -> &'static str {
        let Some(file) = self.favorite_file_metadata(id) else {
            return "expired";
        };
        if !self.favorite_media.online() {
            return "unavailable";
        }
        match self.favorite_media.retained_size(id) {
            Ok(Some(size)) if size == file.size => "retained",
            Ok(Some(_)) | Err(_) => "corrupted",
            Ok(None) if self.favorite_media.was_retained(id) => "unavailable",
            Ok(None) if self.active_attachment_manifest(id).ok().flatten().is_some() => "pending",
            Ok(None) => "card_only",
        }
    }
    pub fn favorite_storage(&self) -> Result<FavoriteStorage, NodeError> {
        self.favorite_storage_page(0)
    }
    pub fn favorite_storage_page(&self, offset: usize) -> Result<FavoriteStorage, NodeError> {
        let mut entries = BTreeMap::<[u8; 32], StoredFile>::new();
        let store = self.favorites.lock().unwrap();
        let now = self.expiry_now();
        for r in store.current.values().filter(|r| !r.removed) {
            if !r.favorite.messages.iter().any(|m| m.file.is_some())
                || self.favorite_protection(&r.favorite)?
            {
                continue;
            }
            for m in &r.favorite.messages {
                let Some(file) = &m.file else { continue };
                if m.expires_at_ms.is_some_and(|end| end <= now) {
                    continue;
                }
                let id =
                    conversation(&file.file_conv).ok_or_else(|| invalid("invalid attachment"))?;
                let entry = entries.entry(*id.as_bytes()).or_insert_with(|| StoredFile {
                    file_conv: file.file_conv.clone(),
                    name: file.name.clone(),
                    size: file.size,
                    retained: false,
                    expires_at_ms: m.expires_at_ms,
                    observed_replicas: store.replicas.get(id.as_bytes()).map_or(0, BTreeSet::len),
                });
                entry.expires_at_ms = entry
                    .expires_at_ms
                    .zip(m.expires_at_ms)
                    .map(|(a, b)| a.max(b));
            }
        }
        let observed = *store.changes.borrow();
        drop(store);
        let media = &self.favorite_media;
        let path = media.root();
        let online = media.online();
        let mut bytes = 0u64;
        for (id, item) in &mut entries {
            let id = ConversationId::new(*id);
            item.retained = online && media.retained_size(id).ok().flatten() == Some(item.size);
            if item.retained {
                bytes = bytes.saturating_add(item.size)
            }
        }
        let mut files: Vec<_> = entries.into_values().collect();
        files.sort_by_key(|f| std::cmp::Reverse(f.size));
        let total = files.len();
        let retained = files.iter().filter(|f| f.retained).count();
        let files = files.into_iter().skip(offset).take(20).collect::<Vec<_>>();
        let store = self.favorites.lock().unwrap();
        if *store.changes.borrow() != observed
            || files
                .iter()
                .any(|f| f.expires_at_ms.is_some_and(|end| end <= self.expiry_now()))
        {
            return Err(invalid("favorite storage changed; retry"));
        }
        drop(store);
        Ok(FavoriteStorage {
            total,
            retained,
            offset,
            bytes,
            available_bytes: if online {
                crate::storage::space::available_bytes(&path).ok()
            } else {
                None
            },
            path,
            budget_bytes: media.budget(),
            online,
            files,
        })
    }
    pub fn set_favorite_budget(&self, limit: Option<u64>) -> Result<(), NodeError> {
        if limit.is_some_and(|limit| limit == 0 || limit > MAX_SAFE_REVISION) {
            return Err(invalid("invalid favorite storage budget"));
        }
        let _store = self.favorites.lock().unwrap();
        self.favorite_media.set_budget(limit).map_err(file_error)
    }
    pub fn move_favorite_storage(
        &self,
        parent: &Path,
        guard: impl FnOnce(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError>,
    ) -> Result<(), NodeError> {
        let mut staged = Some(
            self.favorite_media
                .prepare_move(parent)
                .map_err(file_error)?,
        );
        guard(&mut || {
            let _store = self.favorites.lock().unwrap();
            self.favorite_media
                .commit_move(staged.take().ok_or_else(|| invalid("already moved"))?)
                .map_err(file_error)
        })?;
        if staged.is_some() {
            return Err(invalid("move not authorized"));
        }
        Ok(())
    }
}
