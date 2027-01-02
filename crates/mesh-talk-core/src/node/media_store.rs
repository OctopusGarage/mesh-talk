//! The chat-media store: a DURABLE, encrypted copy of image/screenshot/video bytes that
//! belong to a chat message, kept SEPARATE from the transient chunked file-transfer path.
//!
//! Generic file attachments ride the chunked event-log transfer and are saved to a
//! user-chosen location on demand (their chunks are pruned afterwards). Media messages
//! (images/screenshots/videos) are instead copied here on send / receive-complete so the
//! inline preview always loads from this store — surviving chunk prune AND restart, where
//! the old preview read the soon-to-be-pruned transient chunks and broke.
//!
//! Layout: `<account_dir>/media/<file_conv_hex>.<ext>`. Keying by the per-file
//! conversation id (globally unique per file) means a [`crate::node::HistoryEntry`]'s
//! `file_conv` maps DIRECTLY to its stored file with no conversation lookup, and the
//! per-account dir keeps multi-account installs from colliding. The extension is derived
//! from the original filename so the asset/`<img>` layer can sniff the type; the lookup
//! globs on the stem so the accessor needs only the `file_conv`.

use crate::eventlog::event::ConversationId;
use crate::storage::encryption::{EncryptionKey, generate_salt};
use aes_gcm::{
    Aes256Gcm, Nonce,
    aead::{Aead, KeyInit, Payload},
};
use rand_core::RngCore;
use std::collections::HashSet;
use std::io::{Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::Mutex;

mod dedup;
mod indexed;
mod location;

/// Scheduling evidence only. No pathname or body survives the observation.
#[derive(PartialEq, Eq)]
pub(super) struct MediaStamp {
    revision: i64,
    file: location::Stamp,
}

#[cfg(test)]
pub(in crate::node) mod prune_observations {
    std::thread_local! { pub static ROWS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }
}

pub(in crate::node) type ManagedFiles =
    Box<dyn Iterator<Item = std::io::Result<(ConversationId, PathBuf)>>>;

pub(in crate::node) const INLINE_IMAGE_LIMIT: u64 = 16 * 1024 * 1024;

const MAGIC: &[u8; 8] = b"MTMEDIA1";
const CHUNK: usize = 64 * 1024;
pub(super) const PRESENCE_BATCH: usize = 32;

/// Short-lived hints for a private store open. Contains no plaintext or open handles.
pub(super) struct LocatorPage(Vec<indexed::MediaEntry>);

#[cfg(test)]
std::thread_local! { pub(super) static PRESENCE_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }

pub(super) fn encrypted_size(size: u64) -> u64 {
    size.saturating_add(24)
        .saturating_add(size.div_ceil(CHUNK as u64).max(1).saturating_mul(16))
}

/// Image/screenshot + video extensions treated as inline chat media. Mirrors the
/// frontend's `isImage`/`isVideo` (`mediaFile.tsx`) so the send-side media decision and the
/// display-side render decision agree. Manifest `mime` is not populated end-to-end today
/// (it stays `application/octet-stream`), so the filename extension is the reliable signal.
const MEDIA_EXT: &[&str] = &[
    // images
    "png", "jpg", "jpeg", "gif", "webp", "bmp", "avif", "svg", // videos
    "mp4", "mov", "webm", "m4v", "ogv",
];

/// Whether a file `name` is chat media (image/screenshot/video) that should be persisted to
/// the media store and rendered inline — as opposed to a generic attachment (download card).
/// Extension-based to match the frontend's render decision exactly.
pub fn is_media_name(name: &str) -> bool {
    ext_of(name).is_some_and(|e| MEDIA_EXT.contains(&e.as_str()))
}

/// Whether a file is inline MEDIA. Authoritative source is the sender's intent (the
/// manifest `kind`, set by which button sent it); only when that's absent — legacy v1/v2
/// manifests from older peers — do we fall back to the filename heuristic. This is what
/// makes a `.mov` sent via the ATTACH button a downloadable attachment, not inline media.
pub fn manifest_is_media(m: &crate::file::AnyManifest) -> bool {
    match m.kind() {
        Some(crate::file::FileKind::Media) => true,
        Some(crate::file::FileKind::File) => false,
        None => is_media_name(m.name()),
    }
}

/// The no-prompt lane is bounded and limited to raster image formats. A sender's
/// filename/MIME is still metadata, so this does not assert that bytes decode as
/// an image; completion verifies the signed hashes before display or export.
pub fn automatic_inline_image(m: &crate::file::AnyManifest) -> bool {
    manifest_is_media(m)
        && m.size() <= INLINE_IMAGE_LIMIT
        && matches!(
            m.mime(),
            "image/png"
                | "image/jpeg"
                | "image/gif"
                | "image/webp"
                | "image/bmp"
                | "image/avif"
                | "image/heic"
                | "image/heif"
        )
}

pub(super) const INLINE_VIDEO_LIMIT: u64 = 50 << 20;

/// Large videos retain the file replica policy independently of local chat history.
pub(super) fn range_video(m: &crate::file::AnyManifest) -> bool {
    m.kind() == Some(crate::file::FileKind::Media)
        && m.mime().starts_with("video/")
        && m.size() > INLINE_VIDEO_LIMIT
}

/// Only explicit, bounded encrypted video offers can use the video preference.
pub(super) fn inline_video(m: &crate::file::AnyManifest) -> bool {
    m.kind() == Some(crate::file::FileKind::Media)
        && m.transfer_mode().is_encrypted()
        && m.protection().is_none()
        && (1..=INLINE_VIDEO_LIMIT).contains(&m.size())
        && matches!(
            m.mime(),
            "video/mp4" | "video/x-m4v" | "video/quicktime" | "video/webm" | "video/ogg"
        )
        && super::files::mime_from_name(m.name()) == m.mime()
}

// A recorder label is a presentation hint, never sufficient for consent by itself.
pub(super) fn voice_mime(name: &str) -> Option<&'static str> {
    let (seconds, extension) = name.strip_prefix("voice-note-")?.split_once("s.")?;
    if seconds.starts_with('0')
        || !seconds.bytes().all(|b| b.is_ascii_digit())
        || !(1..=60).contains(&seconds.parse::<u8>().ok()?)
    {
        return None;
    }
    match extension {
        "m4a" => Some("audio/mp4"),
        "webm" => Some("audio/webm"),
        "ogg" => Some("audio/ogg"),
        _ => None,
    }
}

pub(super) fn inline_voice(m: &crate::file::AnyManifest) -> bool {
    m.kind() == Some(crate::file::FileKind::Media)
        && m.transfer_mode().is_encrypted()
        && m.protection().is_none()
        && (1..=2 * 1024 * 1024).contains(&m.size())
        && voice_mime(m.name()) == Some(m.mime())
}

pub(super) fn needs_media_prefix(m: &crate::file::AnyManifest) -> bool {
    automatic_inline_image(m)
        || inline_video(m)
        || inline_voice(m)
        || super::forwarding::inline_record(m, super::forwarding::IMAGE_RECORD)
        || super::forwarding::inline_record(m, super::forwarding::VIDEO_RECORD)
}

pub(super) fn media_signature_matches(mime: &str, bytes: &[u8]) -> bool {
    match mime {
        super::forwarding::RECORD_MIME => bytes.starts_with(br#"{"format":"MTCHAT1","#),
        "video/mp4" | "video/x-m4v" | "audio/mp4" => bytes.get(4..8) == Some(b"ftyp"),
        "video/quicktime" => matches!(
            bytes.get(4..8),
            Some(b"ftyp" | b"moov" | b"mdat" | b"wide" | b"free")
        ),
        "video/webm" | "audio/webm" => bytes.starts_with(b"\x1a\x45\xdf\xa3"),
        "video/ogg" | "audio/ogg" => bytes.starts_with(b"OggS"),
        _ => raster_signature_matches(mime, bytes),
    }
}

/// Reject files renamed to a raster extension before they enter the automatic
/// receive lane. This is a format signature check, not a full image decoder.
pub fn raster_signature_matches(mime: &str, bytes: &[u8]) -> bool {
    match mime {
        "image/png" => bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
        "image/jpeg" => bytes.starts_with(b"\xff\xd8\xff"),
        "image/gif" => bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a"),
        "image/webp" => bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP"),
        "image/bmp" => bytes.starts_with(b"BM"),
        "image/avif" => {
            bytes.get(4..12) == Some(b"ftypavif") || bytes.get(4..12) == Some(b"ftypavis")
        }
        "image/heic" | "image/heif" => {
            bytes.get(4..8) == Some(b"ftyp")
                && bytes.get(8..12).is_some_and(|brand| {
                    [b"heic", b"heix", b"hevc", b"mif1"]
                        .iter()
                        .any(|known| brand == *known)
                })
        }
        _ => false,
    }
}

/// The lowercased extension of `name`, if any (no leading dot).
fn ext_of(name: &str) -> Option<String> {
    Path::new(name)
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
}

#[cfg(test)]
type PrepareHook = Arc<Mutex<Option<Box<dyn FnOnce() + Send + Sync>>>>;

/// The durable chat-media store rooted at `<account_dir>/media`. Cheap to clone (just the
/// dir); all state is on disk.
#[derive(Clone)]
pub struct MediaStore {
    dir: PathBuf,
    retention: bool,
    by_digest: Arc<Mutex<std::collections::BTreeMap<[u8; 32], ConversationId>>>,
    location: Arc<std::sync::RwLock<location::Location>>,
    key: Arc<EncryptionKey>,
    owner_id: String,
    legacy_unmigrated: Arc<Mutex<HashSet<ConversationId>>>,
    index: Option<Arc<indexed::MediaIndex>>,
    mutation: Arc<Mutex<()>>,
    entry_limit: Option<usize>,
    #[cfg(test)]
    prepare_hook: PrepareHook,
}

/// Encrypted and verified bytes that remain invisible until the owner commits.
pub(in crate::node) struct PreparedMediaWrite {
    directory: tempfile::TempDir,
    digest: Option<[u8; 32]>,
    shared: Option<[u8; 32]>,
    destination: PathBuf,
    conversation: ConversationId,
    key: Arc<EncryptionKey>,
    owner_id: String,
}

enum MediaRead {
    Full,
    Inline,
    Playback(u64, std::ops::Range<u64>),
}

impl MediaStore {
    #[cfg(test)]
    pub(in crate::node) fn before_prepare_for_test(&self, hook: Box<dyn FnOnce() + Send + Sync>) {
        *self.prepare_hook.lock().unwrap() = Some(hook);
    }

    /// Open (creating if needed) the media store under `account_dir`.
    pub fn open(account_dir: &Path, password: &str, owner_id: &str) -> std::io::Result<Self> {
        Self::open_inner(account_dir, password, owner_id, None, None)
    }
    fn open_inner(
        account_dir: &Path,
        password: &str,
        owner_id: &str,
        profile: Option<Arc<crate::storage::profile::context::ProfileStorage>>,
        entry_limit: Option<usize>,
    ) -> std::io::Result<Self> {
        let dir = account_dir.join("media");
        std::fs::create_dir_all(&dir)?;
        set_private_dir(&dir)?;
        let salt_path = dir.join("key.salt");
        let salt = if salt_path.exists() {
            if !std::fs::symlink_metadata(&salt_path)?.file_type().is_file() {
                return Err(invalid("media salt is not a regular file"));
            }
            let bytes = std::fs::read(&salt_path)?;
            bytes
                .try_into()
                .map_err(|_| invalid("invalid media key salt"))?
        } else {
            let salt = generate_salt();
            let mut file = private_create_new(&salt_path)?;
            file.write_all(&salt)?;
            file.sync_all()?;
            sync_parent(&salt_path)?;
            salt
        };
        let key = EncryptionKey::from_password(password, &salt)
            .map_err(|e| invalid(&format!("media key derivation: {e}")))?;
        let index = profile
            .map(|profile| indexed::MediaIndex::open(profile, &dir, owner_id, entry_limit))
            .transpose()?
            .map(Arc::new);
        let mut store = Self {
            retention: account_dir
                .file_name()
                .is_some_and(|name| name.to_string_lossy().starts_with("favorites-")),
            by_digest: Default::default(),
            dir,
            location: Default::default(),
            index,
            mutation: Arc::new(Mutex::new(())),
            entry_limit,
            key: Arc::new(key),
            owner_id: owner_id.into(),
            legacy_unmigrated: Arc::new(Mutex::new(HashSet::new())),
            #[cfg(test)]
            prepare_hook: Arc::new(Mutex::new(None)),
        };
        if store.index.is_some() {
            store.indexed_inventory()?;
        } else {
            store.migrate_plaintext()?;
        }
        Ok(store)
    }

    /// Enumerate only regular files named for a managed file conversation.
    /// Symlinks and incomplete `.part` writes are never backup sources.
    fn legacy_managed_files(&self) -> std::io::Result<Vec<(ConversationId, PathBuf)>> {
        let mut files = std::collections::BTreeMap::new();
        for entry in std::fs::read_dir(self.checked_root()?)? {
            #[cfg(test)]
            directory_observations::visit();
            let entry = entry?;
            if !entry.file_type()?.is_file() {
                continue;
            }
            let path = entry.path();
            let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) else {
                continue;
            };
            if stem.len() != 64 {
                continue;
            }
            let mut id = [0u8; 32];
            if hex::decode_to_slice(stem, &mut id).is_err() {
                continue;
            }
            if files.insert(id, path).is_some() {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "duplicate managed media ID",
                ));
            }
        }
        Ok(files
            .into_iter()
            .map(|(id, path)| (ConversationId::new(id), path))
            .collect())
    }

    /// The on-disk path a `file_conv` of media `name` is stored at: `<dir>/<hex>.<ext>`.
    pub(in crate::node) fn path_for(&self, file_conv: ConversationId, name: &str) -> PathBuf {
        let hex = hex::encode(file_conv.as_bytes());
        match ext_of(name) {
            Some(ext) => self.root().join(format!("{hex}.{ext}")),
            None => self.root().join(hex),
        }
    }

    /// Resolve the stored file for `file_conv` regardless of extension (the accessor knows
    /// only the conv id). Returns the first match whose stem is the conv hex.
    #[track_caller]
    pub fn path(&self, file_conv: ConversationId) -> Option<PathBuf> {
        match self.selected_file(file_conv) {
            Ok(file) => file.map(|(path, _)| path),
            Err(error) => {
                log::warn!("media lookup failed: {error}");
                None
            }
        }
    }

    /// Whether media bytes for `file_conv` are durably stored.
    #[track_caller]
    pub fn contains(&self, file_conv: ConversationId) -> bool {
        self.path(file_conv).is_some()
    }

    /// Only one ordinary indexed file can qualify for a metadata check.
    /// Drop the index guard before inspecting the current regular file.
    pub(super) fn publication_stamp(&self, file: ConversationId) -> Option<MediaStamp> {
        let page = self.index.as_ref()?.exact(file, None).ok()?;
        let [entry] = page.as_slice() else {
            return None;
        };
        if entry.partial || entry.legacy {
            return None;
        }
        Some(MediaStamp {
            revision: entry.revision,
            file: location::stamp(&self.checked_root().ok()?.join(&entry.name)).ok()?,
        })
    }

    /// Scheduling hint only. Release the profile connection before filesystem IO.
    /// Duplicate locators need the ordered, paginated selection used by contains.
    pub(super) fn present_files(&self, files: &[ConversationId]) -> HashSet<ConversationId> {
        let fallback = || {
            files
                .iter()
                .copied()
                .filter(|&file| self.contains(file))
                .collect()
        };
        let Ok(root) = self.checked_root() else {
            return fallback();
        };
        let Some(LocatorPage(entries)) = self.unique_locators(files) else {
            return fallback();
        };
        entries
            .into_iter()
            .filter(|e| {
                !e.partial
                    && std::fs::symlink_metadata(root.join(&e.name)).is_ok_and(|m| m.is_file())
            })
            .map(|e| e.file)
            .collect()
    }

    /// Only complete, unambiguous pages can replace ordered exact selection.
    #[track_caller]
    pub(super) fn unique_locators(&self, files: &[ConversationId]) -> Option<LocatorPage> {
        if !(2..=PRESENCE_BATCH).contains(&files.len()) {
            return None;
        }
        let entries = self.index.as_ref()?.presence_page(files).ok()??;
        let mut seen = HashSet::new();
        entries
            .iter()
            .all(|e| seen.insert(e.file))
            .then_some(LocatorPage(entries))
    }

    pub fn migration_warning(&self) -> bool {
        if let Some(index) = &self.index {
            return index.has_legacy().unwrap_or_else(|error| {
                log::warn!("media migration observation failed: {error}");
                true
            });
        }
        self.legacy_unmigrated
            .lock()
            .is_ok_and(|items| !items.is_empty())
    }

    pub fn remove(&self, file_conv: ConversationId) -> std::io::Result<()> {
        let _guard = self
            .mutation
            .lock()
            .map_err(|_| invalid("media mutation lock poisoned"))?;
        self.require_media_root()?;
        if let Some(index) = &self.index {
            loop {
                let page = index.exact(file_conv, None)?;
                if page.is_empty() {
                    return Ok(());
                }
                for entry in page {
                    let path = self.checked_root()?.join(&entry.name);
                    match std::fs::symlink_metadata(&path) {
                        Ok(meta) if meta.is_file() => {
                            std::fs::remove_file(&path)?;
                            sync_parent(&path)?;
                        }
                        Ok(_) => {}
                        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                        Err(error) => return Err(error),
                    }
                    index.remove(&entry.name, Some(entry.revision))?;
                }
            }
        }
        let hex = hex::encode(file_conv.as_bytes());
        let mut removed_path = None;
        for entry in std::fs::read_dir(self.checked_root()?)? {
            #[cfg(test)]
            directory_observations::visit();
            let entry = entry?;
            if !entry.file_type()?.is_file() {
                continue;
            }
            let path = entry.path();
            if path.file_stem().and_then(|stem| stem.to_str()) == Some(hex.as_str()) {
                std::fs::remove_file(&path)?;
                removed_path = Some(path);
            }
        }
        if let Some(path) = removed_path {
            sync_parent(&path)?;
        }
        if let Ok(mut legacy) = self.legacy_unmigrated.lock() {
            legacy.remove(&file_conv);
        }
        Ok(())
    }

    fn require_media_root(&self) -> std::io::Result<()> {
        // Windows may report a missing child when its parent is a regular file.
        // A locator can be retired only while the owning directory is usable.
        if !std::fs::symlink_metadata(self.checked_root()?)?.is_dir() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::NotADirectory,
                "media storage root is not a directory",
            ));
        }
        Ok(())
    }

    /// Scalar namespace changes invalidate a successful reference prune.
    pub(in crate::node) fn inventory_revision(&self) -> std::io::Result<Option<i64>> {
        self.index
            .as_ref()
            .map(|index| index.revision())
            .transpose()
    }

    /// Recover from a crash between local card erasure and managed-file removal.
    pub fn prune_unreferenced(&self, live: &HashSet<ConversationId>) -> std::io::Result<()> {
        self.prune_unreferenced_where(|file| Ok(live.contains(&file)))
    }

    pub(in crate::node) fn prune_unreferenced_where(
        &self,
        mut live: impl FnMut(ConversationId) -> std::io::Result<bool>,
    ) -> std::io::Result<()> {
        self.require_media_root()?;
        if let Some(index) = &self.index {
            let mut after = None;
            loop {
                let page = index.prune_page(after.as_deref())?;
                #[cfg(test)]
                prune_observations::ROWS.with(|count| count.set(count.get() + page.len()));
                if page.is_empty() {
                    return Ok(());
                }
                for entry in page {
                    after = Some(entry.name.clone());
                    let _guard = self
                        .mutation
                        .lock()
                        .map_err(|_| invalid("media mutation lock poisoned"))?;
                    if index.unchanged(&entry)? && (entry.partial || !live(entry.file)?) {
                        let path = self.checked_root()?.join(&entry.name);
                        match std::fs::symlink_metadata(&path) {
                            Ok(meta) if meta.is_file() => {
                                std::fs::remove_file(&path)?;
                                sync_parent(&path)?;
                            }
                            Ok(_) => {}
                            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                            Err(error) => return Err(error),
                        }
                        index.remove(&entry.name, Some(entry.revision))?;
                    }
                }
            }
        }
        let mut removed_path = None;
        for entry in std::fs::read_dir(self.checked_root()?)? {
            #[cfg(test)]
            directory_observations::visit();
            let entry = entry?;
            if !entry.file_type()?.is_file() {
                continue;
            }
            let path = entry.path();
            let Some(stem) = path.file_stem().and_then(|name| name.to_str()) else {
                continue;
            };
            let Ok(bytes) = hex::decode(stem) else {
                continue;
            };
            let Ok(bytes): Result<[u8; 32], _> = bytes.try_into() else {
                continue;
            };
            let conv = ConversationId::new(bytes);
            if !live(conv)? {
                // The directory entry already identifies the exact managed file.
                // Rescanning the whole directory for each orphan is quadratic.
                std::fs::remove_file(&path)?;
                removed_path = Some(path);
                if let Ok(mut legacy) = self.legacy_unmigrated.lock() {
                    legacy.remove(&conv);
                }
            }
        }
        if let Some(path) = removed_path {
            sync_parent(&path)?;
        }
        Ok(())
    }

    /// Copy the file at `src` into the store under `file_conv` (sender side: the source
    /// path is on disk). Streamed so a large media file is never fully buffered. Idempotent:
    /// re-storing the same conv overwrites. A no-op-safe error is returned for IO failures.
    pub fn store_from_path(
        &self,
        file_conv: ConversationId,
        name: &str,
        src: &Path,
    ) -> std::io::Result<PathBuf> {
        let dest = self.path_for(file_conv, name);
        // Stream src -> dest.part -> rename, so a crash mid-copy never leaves a truncated
        // file masquerading as complete.
        let mut reader = std::io::BufReader::new(std::fs::File::open(src)?);
        let size = std::fs::metadata(src)?.len();
        self.store_stream(file_conv, &dest, &mut reader, size)?;
        Ok(dest)
    }

    /// Perform bulk encryption and verification before acquiring a caller's
    /// commit guard. The token cannot expose a managed path before publication.
    pub(in crate::node) fn prepare_from_path_if(
        &self,
        conversation: ConversationId,
        name: &str,
        source: &Path,
        check: impl FnMut() -> std::io::Result<()>,
    ) -> std::io::Result<PreparedMediaWrite> {
        let mut reader = std::io::BufReader::new(std::fs::File::open(source)?);
        let total = std::fs::metadata(source)?.len();
        self.prepare_from_reader_if(conversation, name, &mut reader, total, check)
    }

    pub(in crate::node) fn prepare_from_reader_if(
        &self,
        conversation: ConversationId,
        name: &str,
        reader: &mut impl Read,
        total: u64,
        mut check: impl FnMut() -> std::io::Result<()>,
    ) -> std::io::Result<PreparedMediaWrite> {
        let destination = self.path_for(conversation, name);
        let root = self.checked_root()?;
        if destination.parent() != Some(root.as_path()) {
            return Err(invalid("media location changed"));
        }
        crate::storage::space::require(&root, encrypted_size(total))?;
        let directory = tempfile::Builder::new()
            .prefix(".pending-media-")
            .tempdir_in(root)?;
        self.encrypt_stream(
            conversation,
            &directory.path().join("ciphertext.part"),
            reader,
            total,
            &mut check,
        )?;
        Ok(PreparedMediaWrite {
            digest: None,
            shared: None,
            directory,
            destination,
            conversation,
            key: Arc::clone(&self.key),
            owner_id: self.owner_id.clone(),
        })
    }

    /// Caller has rechecked authorization under its existing commit guard.
    pub(in crate::node) fn publish_prepared(
        &self,
        prepared: PreparedMediaWrite,
    ) -> std::io::Result<PathBuf> {
        if prepared.owner_id != self.owner_id || !Arc::ptr_eq(&prepared.key, &self.key) {
            return Err(invalid("prepared media belongs to another storage owner"));
        }
        let _guard = self
            .mutation
            .lock()
            .map_err(|_| invalid("media mutation lock poisoned"))?;
        if prepared.destination.parent() != Some(self.checked_root()?.as_path()) {
            return Err(invalid("media location changed"));
        }
        if let Some(index) = &self.index {
            index.register(
                self.indexed_name(&prepared.destination)?,
                prepared.conversation,
                false,
                None,
            )?;
        }
        std::fs::rename(
            prepared
                .directory
                .path()
                .join(if prepared.shared.is_some() {
                    "shared.part"
                } else {
                    "ciphertext.part"
                }),
            &prepared.destination,
        )?;
        sync_parent(&prepared.destination)?;
        if let Some(index) = &self.index {
            index.complete(self.indexed_name(&prepared.destination)?)?;
        }
        if let Ok(mut legacy) = self.legacy_unmigrated.lock() {
            legacy.remove(&prepared.conversation);
        }
        Ok(prepared.destination.clone())
    }

    /// Write already-decrypted, already-verified `bytes` into the store under `file_conv`
    /// (receive-complete side: the reassembled bytes are in hand). Atomic via a `.part`
    /// rename. Idempotent.
    pub fn store_bytes(
        &self,
        file_conv: ConversationId,
        name: &str,
        bytes: &[u8],
    ) -> std::io::Result<PathBuf> {
        let dest = self.path_for(file_conv, name);
        let mut reader = bytes;
        self.store_stream(file_conv, &dest, &mut reader, bytes.len() as u64)?;
        Ok(dest)
    }

    /// Read the stored media bytes for `file_conv` (used by the `read_media` IPC accessor).
    /// Refuses to load a file larger than [`MAX_INLINE_MEDIA_BYTES`] fully into memory — an
    /// oversized media file (up to the transfer size limit) would OOM the process; the UI gates
    /// previews well under this, so a `None` here just means "no inline preview".
    #[track_caller]
    pub fn read(&self, file_conv: ConversationId) -> Option<Vec<u8>> {
        let (path, eligible) = self.selected_file(file_conv).ok()??;
        let mut bytes = Vec::new();
        self.read_into(file_conv, &path, eligible, &mut bytes, MediaRead::Inline)
            .ok()?;
        Some(bytes)
    }

    #[track_caller]
    pub fn copy_decrypted(
        &self,
        file_conv: ConversationId,
        writer: &mut impl Write,
    ) -> std::io::Result<u64> {
        self.copy_from_page(file_conv, writer, None)
    }

    #[track_caller]
    pub(super) fn copy_from_page(
        &self,
        file_conv: ConversationId,
        writer: &mut impl Write,
        page: Option<&LocatorPage>,
    ) -> std::io::Result<u64> {
        // The profile guard is gone. Recheck the file, and let exact selection
        // resolve any missing, changed, partial or legacy locator.
        if let Some(entry) = page.and_then(|page| page.0.iter().find(|e| e.file == file_conv))
            && !entry.partial
            && !entry.legacy
        {
            let path = self.checked_root()?.join(&entry.name);
            if std::fs::symlink_metadata(&path).is_ok_and(|m| m.is_file()) {
                return self.read_into(file_conv, &path, false, writer, MediaRead::Full);
            }
        }
        let (path, eligible) = self
            .selected_file(file_conv)?
            .ok_or_else(|| invalid("media missing"))?;
        self.read_into(file_conv, &path, eligible, writer, MediaRead::Full)
    }

    /// Only decrypt authenticated chunks intersecting the authorized playback range.
    pub(super) fn playback_range(
        &self,
        file: ConversationId,
        size: u64,
        range: std::ops::Range<u64>,
    ) -> std::io::Result<Vec<u8>> {
        if range.is_empty() || range.end > size {
            return Err(invalid("invalid media range"));
        }
        let (path, _) = self
            .selected_file(file)?
            .ok_or_else(|| invalid("media missing"))?;
        let mut bytes = Vec::new();
        self.read_into(
            file,
            &path,
            false,
            &mut bytes,
            MediaRead::Playback(size, range),
        )?;
        Ok(bytes)
    }

    fn read_into(
        &self,
        file_conv: ConversationId,
        path: &Path,
        legacy_eligible: bool,
        writer: &mut impl Write,
        selection: MediaRead,
    ) -> std::io::Result<u64> {
        let mut file = std::io::BufReader::new(std::fs::File::open(path)?);
        let mut magic = [0; 8];
        let encrypted = match file.read_exact(&mut magic) {
            Ok(()) => &magic == MAGIC,
            Err(e) if legacy_eligible && e.kind() == std::io::ErrorKind::UnexpectedEof => false,
            Err(e) => return Err(e),
        };
        if !encrypted {
            if !legacy_eligible {
                return Err(invalid("unencrypted media"));
            }
            file.rewind()?;
            if matches!(selection, MediaRead::Inline) {
                let size = file.get_ref().metadata()?.len();
                if size > MAX_INLINE_MEDIA_BYTES {
                    return Err(invalid("oversized inline media"));
                }
                // A concurrent append cannot lift the allocation bound.
                let copied = std::io::copy(&mut file.by_ref().take(size), writer)?;
                if copied != size || file.read(&mut [0u8; 1])? != 0 {
                    return Err(invalid("legacy media size changed"));
                }
                return Ok(copied);
            }
            return std::io::copy(&mut file, writer);
        }
        let mut prefix = [0; 8];
        file.read_exact(&mut prefix)?;
        let mut size_bytes = [0; 8];
        file.read_exact(&mut size_bytes)?;
        let total = u64::from_le_bytes(size_bytes);
        let range = match selection {
            MediaRead::Playback(size, range) if size == total => range,
            MediaRead::Playback(..) => return Err(invalid("media size mismatch")),
            MediaRead::Inline if total > MAX_INLINE_MEDIA_BYTES => {
                return Err(invalid("oversized inline media"));
            }
            MediaRead::Inline | MediaRead::Full => 0..total,
        };
        let file_conv = self.context_id(file_conv, prefix)?;
        let cipher = Aes256Gcm::new(self.key.as_bytes().into());
        let mut index =
            u32::try_from(range.start / CHUNK as u64).map_err(|_| invalid("media too large"))?;
        if index != 0 {
            file.seek(std::io::SeekFrom::Start(
                24 + u64::from(index) * (CHUNK as u64 + 16),
            ))?;
        }
        let mut done = u64::from(index) * CHUNK as u64;
        while done < range.end || index == 0 {
            let len = ((total - done).min(CHUNK as u64)) as usize;
            let mut ciphertext = vec![0u8; len + 16];
            file.read_exact(&mut ciphertext)?;
            let nonce = nonce(prefix, index);
            let nonce =
                Nonce::try_from(nonce.as_slice()).map_err(|_| invalid("invalid media nonce"))?;
            let aad = self.aad(file_conv, total, index, len as u32);
            let plain = cipher
                .decrypt(
                    &nonce,
                    Payload {
                        msg: &ciphertext,
                        aad: &aad,
                    },
                )
                .map_err(|_| invalid("media authentication failed"))?;
            let selected = super::content::window(&range, done, &plain)
                .ok_or_else(|| invalid("invalid media range"))?;
            writer.write_all(selected)?;
            done += plain.len() as u64;
            index = index
                .checked_add(1)
                .ok_or_else(|| invalid("media too large"))?;
        }
        if done == total && file.read(&mut [0u8; 1])? != 0 {
            return Err(invalid("trailing media bytes"));
        }
        Ok(range.end - range.start)
    }

    fn declared_size(&self, path: &Path) -> std::io::Result<u64> {
        let mut file = std::fs::File::open(path)?;
        let mut header = [0u8; 24];
        file.read_exact(&mut header)?;
        if &header[..8] != MAGIC {
            return Err(invalid("unencrypted media"));
        }
        Ok(u64::from_le_bytes(header[16..24].try_into().unwrap()))
    }

    fn aad(&self, conv: ConversationId, total: u64, index: u32, len: u32) -> Vec<u8> {
        let mut aad = Vec::with_capacity(self.owner_id.len() + 52);
        aad.extend_from_slice(self.owner_id.as_bytes());
        aad.extend_from_slice(conv.as_bytes());
        aad.extend_from_slice(&total.to_le_bytes());
        aad.extend_from_slice(&index.to_le_bytes());
        aad.extend_from_slice(&len.to_le_bytes());
        aad
    }

    fn store_stream(
        &self,
        conv: ConversationId,
        dest: &Path,
        reader: &mut impl Read,
        total: u64,
    ) -> std::io::Result<()> {
        let _guard = self
            .mutation
            .lock()
            .map_err(|_| invalid("media mutation lock poisoned"))?;
        self.store_stream_locked(conv, dest, reader, total)
    }

    // The caller already holds the mutation lock, including when maintenance
    // retries a plaintext row while its reference owner remains locked.
    fn store_stream_locked(
        &self,
        conv: ConversationId,
        dest: &Path,
        reader: &mut impl Read,
        total: u64,
    ) -> std::io::Result<()> {
        if dest.parent() != Some(self.checked_root()?.as_path()) {
            return Err(invalid("media location changed"));
        }
        let part = part_path(dest);
        if let Some(index) = &self.index {
            index.reserve_stream(self.indexed_name(dest)?, self.indexed_name(&part)?, conv)?;
        }
        self.encrypt_stream(conv, &part, reader, total, &mut || Ok(()))?;
        std::fs::rename(&part, dest)?;
        sync_parent(dest)?;
        if let Some(index) = &self.index {
            index.complete_stream(self.indexed_name(dest)?, self.indexed_name(&part)?)?;
        }
        if let Ok(mut legacy) = self.legacy_unmigrated.lock() {
            legacy.remove(&conv);
        }
        Ok(())
    }

    fn encrypt_stream(
        &self,
        conv: ConversationId,
        part: &Path,
        reader: &mut impl Read,
        total: u64,
        check: &mut impl FnMut() -> std::io::Result<()>,
    ) -> std::io::Result<()> {
        #[cfg(test)]
        {
            let hook = self.prepare_hook.lock().unwrap().take();
            if let Some(hook) = hook {
                hook();
            }
        }
        let mut file = private_create(part)?;
        let mut prefix = [0u8; 8];
        rand_core::OsRng.fill_bytes(&mut prefix);
        file.write_all(MAGIC)?;
        file.write_all(&prefix)?;
        file.write_all(&total.to_le_bytes())?;
        let cipher = Aes256Gcm::new(self.key.as_bytes().into());
        let mut done = 0u64;
        let mut index = 0u32;
        let mut buffer = vec![0u8; CHUNK];
        while done < total || index == 0 {
            check()?;
            // An empty payload gets one authenticated chunk. Every later pass must
            // still have plaintext to consume; otherwise this loop can write tags
            // indefinitely without making progress.
            if index != 0 && done == total {
                return Err(invalid("media encryption made no progress"));
            }
            let len = ((total - done).min(CHUNK as u64)) as usize;
            reader.read_exact(&mut buffer[..len])?;
            let aad = self.aad(conv, total, index, len as u32);
            let nonce_bytes = nonce(prefix, index);
            let nonce = Nonce::try_from(nonce_bytes.as_slice())
                .map_err(|_| invalid("invalid media nonce"))?;
            let encrypted = cipher
                .encrypt(
                    &nonce,
                    Payload {
                        msg: &buffer[..len],
                        aad: &aad,
                    },
                )
                .map_err(|_| invalid("media encryption failed"))?;
            file.write_all(&encrypted)?;
            done += len as u64;
            index = index
                .checked_add(1)
                .ok_or_else(|| invalid("media too large"))?;
        }
        file.sync_all()?;
        self.verify_file(part, conv, total, check)
    }

    fn verify_file(
        &self,
        path: &Path,
        conv: ConversationId,
        total: u64,
        check: &mut impl FnMut() -> std::io::Result<()>,
    ) -> std::io::Result<()> {
        // Migration verifies before replacing its plaintext source; the same verifier
        // also detects a damaged new write before the atomic rename.
        let mut file = std::io::BufReader::new(std::fs::File::open(path)?);
        let mut header = [0u8; 24];
        file.read_exact(&mut header)?;
        if &header[..8] != MAGIC || u64::from_le_bytes(header[16..24].try_into().unwrap()) != total
        {
            return Err(invalid("media verification header mismatch"));
        }
        let prefix: [u8; 8] = header[8..16].try_into().unwrap();
        let conv = self.context_id(conv, prefix)?;
        let cipher = Aes256Gcm::new(self.key.as_bytes().into());
        let mut done = 0u64;
        let mut index = 0u32;
        while done < total || index == 0 {
            check()?;
            let len = ((total - done).min(CHUNK as u64)) as usize;
            let mut ciphertext = vec![0u8; len + 16];
            file.read_exact(&mut ciphertext)?;
            let aad = self.aad(conv, total, index, len as u32);
            let nonce_bytes = nonce(prefix, index);
            let nonce = Nonce::try_from(nonce_bytes.as_slice())
                .map_err(|_| invalid("invalid media nonce"))?;
            cipher
                .decrypt(
                    &nonce,
                    Payload {
                        msg: &ciphertext,
                        aad: &aad,
                    },
                )
                .map_err(|_| invalid("media verification failed"))?;
            done += len as u64;
            index += 1;
        }
        if file.read(&mut [0u8; 1])? != 0 {
            return Err(invalid("media trailing data"));
        }
        Ok(())
    }

    /// Open a production media namespace on the existing participant database.
    pub(in crate::node) fn open_profile(
        profile: Arc<crate::storage::profile::context::ProfileStorage>,
        account_dir: &Path,
        password: &str,
        owner_id: &str,
        entry_limit: Option<usize>,
    ) -> std::io::Result<Self> {
        Self::open_inner(account_dir, password, owner_id, Some(profile), entry_limit)
    }

    fn indexed_inventory(&mut self) -> std::io::Result<()> {
        let index = self.index.as_ref().expect("indexed media").clone();
        if index.imported()? {
            return Ok(());
        }
        for (number, entry) in std::fs::read_dir(self.checked_root()?)?.enumerate() {
            #[cfg(test)]
            directory_observations::visit();
            if self.entry_limit.is_some_and(|limit| number >= limit) {
                return Err(invalid("media directory entry limit"));
            }
            let entry = entry?;
            if !entry.file_type()?.is_file() {
                continue;
            }
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                continue;
            };
            // A bare `<id>.part` was also a legal completed filename in
            // legacy stores. Preserve that interpretation during import;
            // newly reserved writes carry their exact partial flag in SQL.
            let partial = name
                .strip_suffix(".part")
                .is_some_and(|original| Path::new(original).extension().is_some());
            let original = if partial {
                &name[..name.len() - 5]
            } else {
                name
            };
            let Some(stem) = Path::new(original)
                .file_stem()
                .and_then(|value| value.to_str())
            else {
                continue;
            };
            let mut bytes = [0; 32];
            if stem.len() != 64 || hex::decode_to_slice(stem, &mut bytes).is_err() {
                continue;
            }
            let conv = ConversationId::new(bytes);
            if partial {
                index.register(name, conv, true, Some(false))?;
                continue;
            }
            let mut source = std::fs::File::open(entry.path())?;
            let mut magic = [0; 8];
            let encrypted = source.read(&mut magic)? == 8 && &magic == MAGIC;
            index.register(name, conv, false, Some(!encrypted))?;
            if encrypted {
                continue;
            }
            source.rewind()?;
            let size = source.metadata()?.len();
            if let Err(error) = self.store_stream(conv, &entry.path(), &mut source, size) {
                log::warn!("Media migration failed; original retained: {error}");
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    let _ = std::fs::set_permissions(
                        entry.path(),
                        std::fs::Permissions::from_mode(0o600),
                    );
                }
            }
        }
        index.finish_import()
    }

    #[track_caller]
    fn selected_file(&self, file: ConversationId) -> std::io::Result<Option<(PathBuf, bool)>> {
        let root = self.checked_root()?;
        if let Some(index) = &self.index {
            let mut after = None;
            loop {
                let page = index.exact(file, after.as_deref())?;
                if page.is_empty() {
                    return Ok(None);
                }
                for entry in &page {
                    after = Some(entry.name.clone());
                    if entry.partial {
                        continue;
                    }
                    let path = root.join(&entry.name);
                    match std::fs::symlink_metadata(&path) {
                        Ok(metadata) if metadata.is_file() => {
                            return Ok(Some((path, entry.legacy)));
                        }
                        Ok(_) => {}
                        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                        Err(error) => return Err(error),
                    }
                }
                if page.len() < 32 {
                    return Ok(None);
                }
            }
        }
        let hex = hex::encode(file.as_bytes());
        for entry in std::fs::read_dir(root)? {
            #[cfg(test)]
            directory_observations::visit();
            let entry = entry?;
            if !entry.file_type()?.is_file() {
                continue;
            }
            let path = entry.path();
            if path.file_stem().and_then(|stem| stem.to_str()) == Some(hex.as_str()) {
                return Ok(Some((
                    path,
                    self.legacy_unmigrated
                        .lock()
                        .map_err(|_| invalid("media state lock poisoned"))?
                        .contains(&file),
                )));
            }
        }
        Ok(None)
    }
    fn indexed_name<'a>(&self, path: &'a Path) -> std::io::Result<&'a str> {
        if path.parent() != Some(self.root().as_path()) {
            return Err(invalid("media locator is outside its directory"));
        }
        path.file_name()
            .and_then(|value| value.to_str())
            .ok_or_else(|| invalid("invalid media locator name"))
    }
    /// Visit a stable inventory with only one fixed metadata page retained.
    pub(in crate::node) fn managed_files(&self) -> std::io::Result<ManagedFiles> {
        let Some(index) = &self.index else {
            return Ok(Box::new(self.legacy_managed_files()?.into_iter().map(Ok)));
        };
        let index = index.clone();
        let dir = self.checked_root()?;
        let store = self.clone();
        let revision = index.revision()?;
        let mut after: Option<String> = None;
        let mut previous = None;
        let mut pending = std::collections::VecDeque::new();
        let mut done = false;
        Ok(Box::new(std::iter::from_fn(move || {
            loop {
                if done {
                    return None;
                }
                if pending.is_empty() {
                    if store.checked_root().as_ref().ok() != Some(&dir) {
                        done = true;
                        return Some(Err(invalid("media storage unavailable or changed")));
                    }
                    match index.page(after.as_deref(), Some(revision)) {
                        Ok(page) if page.is_empty() => {
                            done = true;
                            return None;
                        }
                        Ok(page) => pending.extend(page),
                        Err(error) => {
                            done = true;
                            return Some(Err(error));
                        }
                    }
                }
                let entry = pending.pop_front().expect("nonempty media page");
                after = Some(entry.name.clone());
                if entry.partial {
                    continue;
                }
                let path = dir.join(&entry.name);
                match std::fs::symlink_metadata(&path) {
                    Ok(metadata) if metadata.is_file() => {}
                    Ok(_) => continue,
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                    Err(error) => {
                        done = true;
                        return Some(Err(error));
                    }
                }
                if previous == Some(entry.file) {
                    done = true;
                    return Some(Err(invalid("duplicate managed media ID")));
                }
                previous = Some(entry.file);
                return Some(Ok((entry.file, path)));
            }
        })))
    }
    pub(in crate::node) fn schedule_gc(&self) -> std::io::Result<()> {
        match &self.index {
            Some(index) => index.schedule_gc(),
            None => Err(invalid("background media maintenance requires a profile")),
        }
    }
    pub(in crate::node) fn gc_pending(&self) -> std::io::Result<bool> {
        self.index
            .as_ref()
            .map_or(Ok(false), |index| index.gc_pending())
    }
    /// The caller holds its card/reference owner lock for this entire turn, so
    /// an existing file cannot gain a new reference between the check and unlink.
    /// The DB connection is released before invoking that owner's predicate.
    pub(in crate::node) fn gc_step(
        &self,
        mut live: impl FnMut(ConversationId) -> std::io::Result<bool>,
    ) -> std::io::Result<()> {
        let Some(index) = &self.index else {
            return Ok(());
        };
        self.require_media_root()?;
        let Some(page) = index.gc_page()? else {
            return Ok(());
        };
        if page.is_empty() {
            return index.advance_gc(None);
        }
        let count = page.len();
        for (position, entry) in page.into_iter().enumerate() {
            let _guard = self
                .mutation
                .lock()
                .map_err(|_| invalid("media mutation lock poisoned"))?;
            if index.gc_eligible(&entry)? {
                let path = self.checked_root()?.join(&entry.name);
                if entry.partial || !live(entry.file)? {
                    match std::fs::symlink_metadata(&path) {
                        Ok(metadata) if metadata.is_file() => {
                            std::fs::remove_file(&path)?;
                            sync_parent(&path)?;
                        }
                        Ok(_) => {}
                        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                        Err(error) => return Err(error),
                    }
                    index.remove(&entry.name, Some(entry.revision))?;
                } else if entry.legacy {
                    let retry = || -> std::io::Result<()> {
                        if !std::fs::symlink_metadata(&path)?.is_file() {
                            return Err(invalid("legacy media is not a regular file"));
                        }
                        let mut source = std::fs::File::open(&path)?;
                        let mut magic = [0; 8];
                        if source.read(&mut magic)? == 8 && &magic == MAGIC {
                            return index.complete(&entry.name);
                        }
                        source.rewind()?;
                        let size = source.metadata()?.len();
                        self.store_stream_locked(entry.file, &path, &mut source, size)
                    };
                    if let Err(error) = retry() {
                        // A persistent filesystem failure must not starve the
                        // remaining inventory. The exact legacy flag survives
                        // and the next scheduled pass retries this row.
                        log::warn!("Media migration retry failed; original retained: {error}");
                    }
                }
            }
            // This is replayable scan progress, not acceptance of file data.
            // Checkpoint once per bounded page while the last mutation guard
            // is still held. Failure/crash may recheck at most 32 rows; each
            // unlink still obtains current references and its exact revision.
            if position + 1 == count {
                index.advance_gc(Some(&entry.name))?;
            }
        }
        Ok(())
    }

    fn migrate_plaintext(&mut self) -> std::io::Result<()> {
        for entry in std::fs::read_dir(self.checked_root()?)? {
            #[cfg(test)]
            directory_observations::visit();
            let entry = entry?;
            if !entry.file_type()?.is_file() {
                continue;
            }
            let path = entry.path();
            let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            let Ok(conv_bytes) = hex::decode(stem) else {
                continue;
            };
            let Ok(conv_bytes): Result<[u8; 32], _> = conv_bytes.try_into() else {
                continue;
            };
            let conv = ConversationId::new(conv_bytes);
            let mut source = std::fs::File::open(&path)?;
            let mut magic = [0u8; 8];
            if source.read(&mut magic)? == 8 && &magic == MAGIC {
                continue;
            }
            source.rewind()?;
            let size = source.metadata()?.len();
            if let Err(error) = self.store_stream(conv, &path, &mut source, size) {
                log::warn!("Media migration failed; original retained: {error}");
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
                }
                self.legacy_unmigrated.lock().unwrap().insert(conv);
            }
        }
        Ok(())
    }
}

impl super::Node {
    pub(in crate::node) fn media_maintenance_pending(
        &self,
    ) -> Result<bool, crate::eventlog::LogError> {
        Ok(self
            .media
            .gc_pending()
            .map_err(crate::eventlog::LogError::Io)?
            || (self
                .favorite_media
                .gc_pending()
                .map_err(crate::eventlog::LogError::Io)?
                && self.favorite_media.online())
            || self
                .account_documents
                .lock()
                .expect("account documents lock")
                .media_maintenance_pending()?)
    }
    pub(in crate::node) fn maintain_media(&self) -> Result<(), crate::eventlog::LogError> {
        // Hold each reference owner's lock before the media mutation lock.
        // No new card can reuse bytes between the negative check and unlink.
        {
            let files = self.received_files.lock().expect("received files lock");
            let limit = super::transcript_repository::TranscriptPageLimit::new(1, 4096)?;
            self.media
                .gc_step(|file| {
                    files
                        .file_headers(&file, None, limit)
                        .map(|page| !page.rows.is_empty())
                        .map_err(std::io::Error::other)
                })
                .map_err(crate::eventlog::LogError::Io)?;
        }
        if self.favorite_media.online() {
            let favorites = self.favorites.lock().expect("favorites lock");
            let now = self.expiry_now();
            self.favorite_media
                .gc_step(|file| Ok(favorites.has_live_file(file, now)))
                .map_err(crate::eventlog::LogError::Io)?;
        }
        self.account_documents
            .lock()
            .expect("account documents lock")
            .maintain_media()
    }
}

fn nonce(prefix: [u8; 8], index: u32) -> [u8; 12] {
    let mut bytes = [0u8; 12];
    bytes[..8].copy_from_slice(&prefix);
    bytes[8..].copy_from_slice(&index.to_le_bytes());
    bytes
}

fn invalid(message: &str) -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::InvalidData, message)
}

fn set_private_dir(path: &Path) -> std::io::Result<()> {
    if !std::fs::symlink_metadata(path)?.file_type().is_dir() {
        return Err(invalid("media directory is not a regular directory"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

fn private_create(path: &Path) -> std::io::Result<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    options.open(path)
}

fn private_create_new(path: &Path) -> std::io::Result<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    options.open(path)
}

pub(crate) fn sync_parent(path: &Path) -> std::io::Result<()> {
    #[cfg(not(unix))]
    let _ = path;
    #[cfg(unix)]
    std::fs::File::open(
        path.parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new(".")),
    )?
    .sync_all()?;
    Ok(())
}

/// Upper bound on a whole-file in-memory read for inline preview (OOM guard). Comfortably
/// above the frontend's inline caps (16 MB image / 50 MB video); larger media uses the
/// streaming save path instead.
pub(in crate::node) const MAX_INLINE_MEDIA_BYTES: u64 = 64 * 1024 * 1024;

/// `dest` + `.part`: the temp a store writes into before its atomic rename.
fn part_path(dest: &Path) -> PathBuf {
    let mut s = dest.as_os_str().to_os_string();
    s.push(".part");
    PathBuf::from(s)
}

#[cfg(test)]
mod directory_observations {
    use std::cell::Cell;
    thread_local! { static ENTRIES:Cell<usize>=const{Cell::new(0)}; }
    pub(super) fn visit() {
        ENTRIES.with(|count| count.set(count.get() + 1));
    }
    pub(super) fn reset() {
        ENTRIES.with(|count| count.set(0));
    }
    pub(super) fn entries() -> usize {
        ENTRIES.with(Cell::get)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) fn indexed_profile(
        directory: &Path,
    ) -> Arc<crate::storage::profile::context::ProfileStorage> {
        use crate::{
            identity::{account::Account, device::DeviceIdentity},
            storage::profile::{ProfileStorageLease, context::ProfileStorage},
        };
        let device = DeviceIdentity::from_secret_bytes([21; 32], [22; 32]);
        let account = Account::from_secret_bytes([23; 32]);
        let profile = ProfileStorage::open_participant(
            ProfileStorageLease::acquire(directory).unwrap(),
            &device.public(),
            &account.public(),
            &directory.join("media-test-events.log"),
            &directory.join("media-test-sent.log"),
            "password",
        )
        .unwrap();
        profile.complete_participant("password", None).unwrap();
        profile
    }
    pub(super) fn indexed_store(directory: &Path) -> MediaStore {
        MediaStore::open_profile(
            indexed_profile(directory),
            directory,
            "password",
            "owner",
            None,
        )
        .unwrap()
    }
    fn indexed_id(number: u64) -> ConversationId {
        let mut id = [0; 32];
        id[..8].copy_from_slice(&number.to_be_bytes());
        ConversationId::new(id)
    }

    #[test]
    fn indexed_media_stream_reservations_roll_back_together_at_capacity() {
        let directory = tempfile::tempdir().unwrap();
        let profile = indexed_profile(directory.path());
        let open = |limit| {
            MediaStore::open_profile(
                profile.clone(),
                directory.path(),
                "password",
                "owner",
                Some(limit),
            )
            .unwrap()
        };
        let id = indexed_id(1);
        let original = open(1);
        let db = profile.database();
        let counts = || {
            db.read(|c| Ok(c.query_row(
            "SELECT COALESCE(sum(entries),0),(SELECT COUNT(*) FROM media_files) FROM media_namespaces",
            [], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?))
        )?)).unwrap()
        };
        let before = counts();
        let epoch = db.source_epoch();
        assert!(original.store_bytes(id, "image.png", b"rejected").is_err());
        assert_eq!(counts(), before);
        assert_eq!(db.source_epoch(), epoch);
        drop(original);
        let store = open(2);
        for value in [b"first", b"again"] {
            let commits = db.successful_write_commits();
            store.store_bytes(id, "image.png", value).unwrap();
            assert_eq!(db.successful_write_commits() - commits, 2);
            assert_eq!(counts(), (before.0 + 1, before.1 + 1));
            assert_eq!(store.read(id).unwrap(), value.as_slice());
        }
    }

    #[test]
    fn indexed_media_warm_open_does_not_scan_retained_directory_entries() {
        let directory = tempfile::tempdir().unwrap();
        {
            let store = indexed_store(directory.path());
            for number in 0..512 {
                store
                    .store_bytes(indexed_id(number), "image.png", b"media")
                    .unwrap();
            }
        }
        directory_observations::reset();
        let store = indexed_store(directory.path());
        assert_eq!(
            directory_observations::entries(),
            0,
            "warm media open must load index metadata without walking historical files"
        );
        assert_eq!(store.read(indexed_id(511)).unwrap(), b"media");
    }

    #[test]
    fn indexed_media_presence_checks_files_and_falls_back_for_ambiguous_names() {
        let directory = tempfile::tempdir().unwrap();
        let store = indexed_store(directory.path());
        let ids: Vec<_> = (0..32).map(indexed_id).collect();
        for &id in &ids[..31] {
            store.store_bytes(id, "item.png", b"ok").unwrap();
        }
        std::fs::remove_file(store.path(ids[1]).unwrap()).unwrap();
        PRESENCE_READS.set(0);
        let present = store.present_files(&ids);
        assert_eq!(PRESENCE_READS.get(), 1);
        assert_eq!(present.len(), 30);
        assert!(!present.contains(&ids[1]) && !present.contains(&ids[31]));
        store.store_bytes(ids[0], "second.jpg", b"other").unwrap();
        PRESENCE_READS.set(0);
        let both = store.present_files(&ids[..2]);
        assert_eq!(PRESENCE_READS.get(), 3);
        assert_eq!(both, HashSet::from([ids[0]]));
    }

    #[test]
    fn indexed_inline_read_selects_once_and_enforces_the_open_file_limit() {
        let directory = tempfile::tempdir().unwrap();
        let store = indexed_store(directory.path());
        let id = indexed_id(10);
        let path = store.store_bytes(id, "image.png", b"preview").unwrap();
        PRESENCE_READS.set(0);
        assert_eq!(store.read(id).unwrap(), b"preview");
        assert_eq!(PRESENCE_READS.get(), 1);
        let mut bytes = std::fs::read(&path).unwrap();
        bytes[16..24].copy_from_slice(&(MAX_INLINE_MEDIA_BYTES + 1).to_le_bytes());
        std::fs::write(&path, bytes).unwrap();
        let mut output = Vec::new();
        let error = store
            .read_into(id, &path, false, &mut output, MediaRead::Inline)
            .unwrap_err();
        assert_eq!(error.to_string(), "oversized inline media");
        assert!(output.is_empty());
        let legacy = std::fs::File::create(&path).unwrap();
        legacy.set_len(MAX_INLINE_MEDIA_BYTES + 1).unwrap();
        assert!(
            store
                .read_into(id, &path, true, &mut output, MediaRead::Inline)
                .is_err()
        );
        assert!(output.is_empty());
    }

    #[test]
    fn indexed_media_selected_path_does_not_scan_other_entries() {
        let directory = tempfile::tempdir().unwrap();
        let store = indexed_store(directory.path());
        for number in 0..512 {
            store
                .store_bytes(indexed_id(number), "image.png", b"media")
                .unwrap();
        }
        directory_observations::reset();
        assert!(store.path(indexed_id(511)).unwrap().is_file());
        assert_eq!(
            directory_observations::entries(),
            0,
            "selected media lookup must seek its exact managed identity"
        );
    }

    #[test]
    fn indexed_media_node_warm_open_defers_orphan_inventory_work() {
        use crate::{discovery::Roster, identity::device::DeviceIdentity, node::Node};
        use tokio::sync::mpsc;
        let directory = tempfile::tempdir().unwrap();
        let secret = DeviceIdentity::generate().secret_bytes();
        let open = || {
            let (dm, _) = mpsc::unbounded_channel();
            let (channel, _) = mpsc::unbounded_channel();
            let (file, _) = mpsc::unbounded_channel();
            Node::open(
                DeviceIdentity::from_secret_bytes(secret.0, secret.1),
                Arc::new(Mutex::new(Roster::default())),
                dm,
                channel,
                file,
                &directory.path().join("messages.log"),
                &directory.path().join("sent.log"),
                "pw",
            )
            .unwrap()
        };
        let node = open();
        for number in 0..512 {
            node.media
                .store_bytes(indexed_id(number), "image.png", b"orphan")
                .unwrap();
        }
        node.close_profile().unwrap();
        directory_observations::reset();
        let node = open();
        assert_eq!(
            directory_observations::entries(),
            0,
            "actual Node startup must not enumerate media for migration or orphan cleanup"
        );
        node.close_profile().unwrap();
    }

    #[test]
    fn indexed_media_failed_plaintext_migrations_do_not_accumulate_resident_ids() {
        let directory = tempfile::tempdir().unwrap();
        let media = directory.path().join("media");
        std::fs::create_dir(&media).unwrap();
        let protected = directory.path().join("preserve");
        std::fs::write(&protected, b"safe").unwrap();
        for number in 0..256 {
            let path = media.join(format!(
                "{}.png",
                hex::encode(indexed_id(number).as_bytes())
            ));
            std::fs::write(&path, b"legacy plaintext").unwrap();
            std::fs::create_dir(part_path(&path)).unwrap();
        }
        let store = indexed_store(directory.path());
        assert!(store.migration_warning());
        assert_eq!(
            store.legacy_unmigrated.lock().unwrap().len(),
            0,
            "failed migration identities belong to the exact disk index, not a historical RAM set"
        );
        assert_eq!(store.read(indexed_id(255)).unwrap(), b"legacy plaintext");
        assert_eq!(std::fs::read(protected).unwrap(), b"safe");
    }

    #[test]
    fn indexed_media_retries_failed_plaintext_migration_in_a_bounded_maintenance_turn() {
        let directory = tempfile::tempdir().unwrap();
        let media = directory.path().join("media");
        std::fs::create_dir(&media).unwrap();
        let file = indexed_id(1);
        let path = media.join(format!("{}.png", hex::encode(file.as_bytes())));
        std::fs::write(&path, b"legacy plaintext").unwrap();
        std::fs::create_dir(part_path(&path)).unwrap();
        let store = indexed_store(directory.path());
        assert!(store.migration_warning());
        assert_eq!(store.read(file).unwrap(), b"legacy plaintext");
        drop(store);
        std::fs::remove_dir(part_path(&path)).unwrap();
        directory_observations::reset();
        let store = indexed_store(directory.path());
        assert_eq!(directory_observations::entries(), 0);
        store.schedule_gc().unwrap();
        store.gc_step(|_| Ok(true)).unwrap();
        assert!(std::fs::read(path).unwrap().starts_with(MAGIC));
        assert!(!store.migration_warning());
        assert_eq!(store.read(file).unwrap(), b"legacy plaintext");
    }

    #[test]
    fn indexed_media_rejects_corrupt_locator_before_read_or_unlink() {
        let directory = tempfile::tempdir().unwrap();
        let profile = indexed_profile(directory.path());
        let store =
            MediaStore::open_profile(profile.clone(), directory.path(), "password", "owner", None)
                .unwrap();
        let file = indexed_id(6);
        store.store_bytes(file, "image.png", b"retained").unwrap();
        let original = format!("{}.png", hex::encode(file.as_bytes()));
        let external = directory.path().join(&original);
        std::fs::write(&external, b"outside media directory").unwrap();
        let malicious = format!("../{original}");
        profile
            .database()
            .transaction(|c| {
                c.execute(
                    "UPDATE media_files SET name=?1,legacy=1 WHERE name=?2",
                    rusqlite::params![malicious, original],
                )?;
                Ok(())
            })
            .unwrap();
        assert!(
            store.read(file).is_none(),
            "a corrupt inventory locator must not read outside its directory"
        );
        store.schedule_gc().unwrap();
        assert!(store.gc_step(|_| Ok(false)).is_err());
        assert_eq!(std::fs::read(external).unwrap(), b"outside media directory");
    }

    #[test]
    fn indexed_media_protected_gc_page_checkpoints_once() {
        let directory = tempfile::tempdir().unwrap();
        let profile = indexed_profile(directory.path());
        let store =
            MediaStore::open_profile(profile.clone(), directory.path(), "password", "owner", None)
                .unwrap();
        for number in 0..32 {
            store
                .store_bytes(indexed_id(number), "image.png", b"retained")
                .unwrap();
        }
        store.schedule_gc().unwrap();
        let database = profile.database();
        let changes = database.read(|c| Ok(c.total_changes())).unwrap();
        let commits = database.successful_write_commits();
        let mut checked = 0;
        store
            .gc_step(|_| {
                checked += 1;
                Ok(true)
            })
            .unwrap();
        assert_eq!(
            checked, 32,
            "the real bounded page must check every reference"
        );
        assert_eq!(
            database.successful_write_commits() - commits,
            1,
            "a page of retained files needs one progress checkpoint, not one write per read"
        );
        assert_eq!(
            database.read(|c| Ok(c.total_changes())).unwrap() - changes,
            1
        );
        for number in 0..32 {
            assert_eq!(store.read(indexed_id(number)).unwrap(), b"retained");
        }
        store
            .gc_step(|_| panic!("the completed page must not be scanned again"))
            .unwrap();
        assert!(!store.gc_pending().unwrap());
    }

    #[test]
    fn indexed_media_gc_failed_page_reopens_with_bounded_safe_replay() {
        let directory = tempfile::tempdir().unwrap();
        let profile = indexed_profile(directory.path());
        let store =
            MediaStore::open_profile(profile.clone(), directory.path(), "password", "owner", None)
                .unwrap();
        for number in 0..32 {
            store
                .store_bytes(indexed_id(number), "image.png", b"retained")
                .unwrap();
        }
        store.schedule_gc().unwrap();
        let mut checked = 0;
        let error = store
            .gc_step(|_| {
                checked += 1;
                if checked == 9 {
                    Err(std::io::Error::new(
                        std::io::ErrorKind::PermissionDenied,
                        "reference unavailable",
                    ))
                } else {
                    Ok(true)
                }
            })
            .unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::PermissionDenied);
        assert!(store.gc_pending().unwrap());
        for number in 0..32 {
            assert_eq!(store.read(indexed_id(number)).unwrap(), b"retained");
        }
        drop(store);
        drop(profile);
        let reopened = indexed_store(directory.path());
        let mut seen = std::collections::HashSet::new();
        reopened
            .gc_step(|file| {
                assert!(seen.insert(file), "one retry page cannot repeat a row");
                Ok(false)
            })
            .unwrap();
        assert_eq!(
            seen.len(),
            32,
            "recovery must recheck the failed page with fresh references"
        );
        for number in 0..32 {
            assert!(reopened.read(indexed_id(number)).is_none());
        }
        reopened
            .gc_step(|_| panic!("deleted metadata cannot reappear"))
            .unwrap();
        assert!(!reopened.gc_pending().unwrap());
    }

    #[test]
    fn indexed_media_completed_empty_gc_steps_do_not_write_and_new_schedule_collects() {
        let directory = tempfile::tempdir().unwrap();
        let profile = indexed_profile(directory.path());
        let store =
            MediaStore::open_profile(profile.clone(), directory.path(), "password", "owner", None)
                .unwrap();
        store.schedule_gc().unwrap();
        store
            .gc_step(|_| panic!("empty GC cannot consult a file reference"))
            .unwrap();
        assert!(!store.gc_pending().unwrap());
        for cycle in 0..2 {
            let database = profile.database();
            let changes = database.read(|c| Ok(c.total_changes())).unwrap();
            let commits = database.successful_write_commits();
            database
                .read(|c| {
                    c.pragma_update(None, "query_only", true)?;
                    Ok(())
                })
                .unwrap();
            for _ in 0..16 {
                store
                    .gc_step(|_| panic!("completed empty GC must stay empty"))
                    .unwrap();
            }
            database
                .read(|c| {
                    c.pragma_update(None, "query_only", false)?;
                    Ok(())
                })
                .unwrap();
            assert_eq!(
                database.read(|c| Ok(c.total_changes())).unwrap(),
                changes,
                "completed media GC must not rewrite unchanged namespace state (cycle={cycle})"
            );
            assert_eq!(
                database.successful_write_commits(),
                commits,
                "completed media GC must not commit redundant writes (cycle={cycle})"
            );
            if cycle == 0 {
                let file = indexed_id(401);
                store
                    .store_bytes(file, "image.png", b"new unreferenced publication")
                    .unwrap();
                assert!(store.contains(file));
                store.schedule_gc().unwrap();
                assert!(store.gc_pending().unwrap());
                for _ in 0..4 {
                    if !store.gc_pending().unwrap() {
                        break;
                    }
                    store.gc_step(|_| Ok(false)).unwrap();
                }
                assert!(!store.gc_pending().unwrap(), "new scheduled GC must finish");
                assert!(
                    !store.contains(file),
                    "quiet completion must not suppress later orphan collection"
                );
            }
        }
    }

    #[test]
    fn indexed_media_empty_gc_completion_failure_keeps_pending_until_retry() {
        let directory = tempfile::tempdir().unwrap();
        let profile = indexed_profile(directory.path());
        let store =
            MediaStore::open_profile(profile.clone(), directory.path(), "password", "owner", None)
                .unwrap();
        store.schedule_gc().unwrap();
        profile.database().read(|c| {
            c.execute_batch("CREATE TEMP TRIGGER reject_media_gc_completion BEFORE UPDATE OF gc_active ON main.media_namespaces WHEN OLD.gc_active=1 AND NEW.gc_active=0 BEGIN SELECT RAISE(ABORT,'injected media GC completion failure'); END")?;
            Ok(())
        }).unwrap();
        assert!(store.gc_step(|_| Ok(false)).is_err());
        assert!(
            store.gc_pending().unwrap(),
            "failed completion cannot consume the GC schedule"
        );
        profile
            .database()
            .read(|c| {
                c.execute_batch("DROP TRIGGER temp.reject_media_gc_completion")?;
                Ok(())
            })
            .unwrap();
        store.gc_step(|_| Ok(false)).unwrap();
        assert!(
            !store.gc_pending().unwrap(),
            "completion must remain retryable after storage recovery"
        );
    }

    #[test]
    fn indexed_media_gc_is_bounded_resumable_and_excludes_later_publications() {
        let directory = tempfile::tempdir().unwrap();
        let profile = indexed_profile(directory.path());
        let store =
            MediaStore::open_profile(profile.clone(), directory.path(), "password", "owner", None)
                .unwrap();
        for number in 0..130 {
            store
                .store_bytes(indexed_id(number), "image.png", b"retained")
                .unwrap();
        }
        store.schedule_gc().unwrap();
        let late = indexed_id(200);
        store
            .store_bytes(late, "image.png", b"published after cutoff")
            .unwrap();
        directory_observations::reset();
        let mut turns = 0;
        while store.gc_pending().unwrap() {
            let mut examined = 0;
            store
                .gc_step(|file| {
                    examined += 1;
                    Ok(file == indexed_id(12))
                })
                .unwrap();
            assert!(examined <= 32);
            turns += 1;
            assert!(turns < 10);
        }
        assert_eq!(directory_observations::entries(), 0);
        assert_eq!(store.read(indexed_id(12)).unwrap(), b"retained");
        assert_eq!(store.read(late).unwrap(), b"published after cutoff");
        assert!(!store.contains(indexed_id(129)));
        // A new startup cutoff can collect the formerly excluded orphan.
        store.schedule_gc().unwrap();
        drop(store);
        drop(profile);
        let reopened = indexed_store(directory.path());
        while reopened.gc_pending().unwrap() {
            reopened.gc_step(|file| Ok(file == indexed_id(12))).unwrap();
        }
        assert!(reopened.contains(indexed_id(12)));
        assert!(!reopened.contains(late));
    }
    #[test]
    fn indexed_media_failed_completion_flag_never_exposes_ciphertext_as_plaintext() {
        let directory = tempfile::tempdir().unwrap();
        let media = directory.path().join("media");
        std::fs::create_dir(&media).unwrap();
        let id = indexed_id(301);
        let path = media.join(format!("{}.png", hex::encode(id.as_bytes())));
        std::fs::write(&path, b"legacy bytes").unwrap();
        let part = part_path(&path);
        std::fs::create_dir(&part).unwrap();
        let profile = indexed_profile(directory.path());
        let store =
            MediaStore::open_profile(profile.clone(), directory.path(), "password", "owner", None)
                .unwrap();
        assert_eq!(store.read(id).unwrap(), b"legacy bytes");
        std::fs::remove_dir(&part).unwrap();
        profile.database().transaction(|c|{c.execute_batch("CREATE TRIGGER reject_media_flag BEFORE UPDATE OF legacy ON media_files WHEN OLD.legacy=1 AND NEW.legacy=0 BEGIN SELECT RAISE(ABORT,'injected media metadata failure'); END")?;Ok(())}).unwrap();
        assert!(
            store
                .store_bytes(id, "image.png", b"encrypted replacement")
                .is_err()
        );
        assert_ne!(std::fs::read(&path).unwrap(), b"encrypted replacement");
        assert_eq!(
            store.read(id).unwrap(),
            b"encrypted replacement",
            "a successful rename followed by SQL failure must still authenticate/decrypt the encrypted header"
        );
        profile
            .database()
            .transaction(|c| {
                c.execute_batch("DROP TRIGGER reject_media_flag")?;
                Ok(())
            })
            .unwrap();
        store
            .store_bytes(id, "image.png", b"encrypted replacement")
            .unwrap();
        assert!(!store.migration_warning());
    }
    #[test]
    fn indexed_media_gc_storage_failure_preserves_retry_cursor_and_new_reference() {
        let directory = tempfile::tempdir().unwrap();
        let profile = indexed_profile(directory.path());
        let store =
            MediaStore::open_profile(profile.clone(), directory.path(), "password", "owner", None)
                .unwrap();
        let id = indexed_id(302);
        store.store_bytes(id, "image.png", b"old orphan").unwrap();
        store.schedule_gc().unwrap();
        profile.database().transaction(|c|{c.execute_batch("CREATE TRIGGER reject_media_retirement BEFORE DELETE ON media_files BEGIN SELECT RAISE(ABORT,'injected media retirement failure'); END")?;Ok(())}).unwrap();
        assert!(store.gc_step(|_| Ok(false)).is_err());
        assert!(store.gc_pending().unwrap());
        profile
            .database()
            .transaction(|c| {
                c.execute_batch("DROP TRIGGER reject_media_retirement")?;
                Ok(())
            })
            .unwrap();
        store
            .store_bytes(id, "image.png", b"new retained bytes")
            .unwrap();
        while store.gc_pending().unwrap() {
            store.gc_step(|_| Ok(false)).unwrap();
        }
        assert_eq!(
            store.read(id).unwrap(),
            b"new retained bytes",
            "replacement revision fences the old orphan decision"
        );
    }
    #[test]
    fn indexed_media_cleanup_retains_locators_until_storage_is_available() {
        for missing in [true, false] {
            for operation in ["remove", "prune", "gc"] {
                let directory = tempfile::tempdir().unwrap();
                let store = indexed_store(directory.path());
                let id = indexed_id(901);
                store
                    .store_bytes(id, "image.png", b"retryable orphan")
                    .unwrap();
                store.schedule_gc().unwrap();
                let media = directory.path().join("media");
                let retained = directory.path().join("media-temporarily-unavailable");
                std::fs::rename(&media, &retained).unwrap();
                if !missing {
                    std::fs::write(&media, b"not a directory").unwrap();
                }
                let cleanup = || match operation {
                    "remove" => store.remove(id),
                    "prune" => store.prune_unreferenced(&HashSet::new()),
                    "gc" => store.gc_step(|_| Ok(false)),
                    _ => unreachable!(),
                };
                let failed = cleanup();
                if !missing {
                    std::fs::remove_file(&media).unwrap();
                }
                std::fs::rename(&retained, &media).unwrap();
                assert!(
                    failed.is_err(),
                    "{operation} must reject unavailable media storage before retiring locators; missing={missing}"
                );
                assert_eq!(store.read(id).unwrap(), b"retryable orphan");
                cleanup().unwrap();
                assert!(
                    !store.contains(id),
                    "the exact cleanup must succeed after storage is restored"
                );
            }
        }
    }

    #[test]
    fn indexed_media_pruning_seeks_past_deleted_cursor_rows() {
        let directory = tempfile::tempdir().unwrap();
        let store = indexed_store(directory.path());
        for number in 0..70 {
            store
                .store_bytes(indexed_id(number), "image.png", b"bytes")
                .unwrap();
        }
        let retained = indexed_id(35);
        store
            .prune_unreferenced(&HashSet::from([retained]))
            .unwrap();
        assert_eq!(store.read(retained).unwrap(), b"bytes");
        assert_eq!(store.managed_files().unwrap().count(), 1);
        store.prune_unreferenced(&HashSet::new()).unwrap();
        assert_eq!(store.managed_files().unwrap().count(), 0);
    }

    #[test]
    fn indexed_media_export_pages_reject_duplicate_ids_and_changed_inventory() {
        let directory = tempfile::tempdir().unwrap();
        let store = indexed_store(directory.path());
        for number in 0..40 {
            store
                .store_bytes(indexed_id(number), "image.png", b"bytes")
                .unwrap();
        }
        let mut export = store.managed_files().unwrap();
        assert!(export.next().unwrap().is_ok());
        store
            .store_bytes(indexed_id(100), "image.png", b"new")
            .unwrap();
        assert!(export.collect::<std::io::Result<Vec<_>>>().is_err());
        store
            .store_bytes(indexed_id(1), "image.jpg", b"same ID")
            .unwrap();
        assert!(
            store
                .managed_files()
                .unwrap()
                .collect::<std::io::Result<Vec<_>>>()
                .is_err()
        );
    }

    #[test]
    fn indexed_media_preserves_completed_part_extension_and_tracks_new_partials() {
        let directory = tempfile::tempdir().unwrap();
        let media = directory.path().join("media");
        std::fs::create_dir(&media).unwrap();
        let old = indexed_id(50);
        std::fs::write(
            media.join(format!("{}.part", hex::encode(old.as_bytes()))),
            b"legacy complete",
        )
        .unwrap();
        let store = indexed_store(directory.path());
        assert_eq!(store.read(old).unwrap(), b"legacy complete");
        let new = indexed_id(51);
        store
            .store_bytes(new, "complete.part", b"new complete")
            .unwrap();
        assert_eq!(store.read(new).unwrap(), b"new complete");
        assert_eq!(store.managed_files().unwrap().count(), 2);
    }

    #[test]
    fn indexed_media_export_groups_legacy_case_variants_by_exact_id() {
        let directory = tempfile::tempdir().unwrap();
        let media = directory.path().join("media");
        std::fs::create_dir(&media).unwrap();
        for name in [
            format!("{}.jpg", "AB".repeat(32)),
            format!("{}.png", "BB".repeat(32)),
            format!("{}.png", "ab".repeat(32)),
        ] {
            std::fs::write(media.join(name), b"legacy bytes").unwrap();
        }
        let store = indexed_store(directory.path());
        assert!(
            store
                .managed_files()
                .unwrap()
                .collect::<std::io::Result<Vec<_>>>()
                .is_err(),
            "legacy spelling cannot split duplicate identities across the export cursor"
        );
    }

    fn conv(n: u8) -> ConversationId {
        ConversationId::new([n; 32])
    }

    #[test]
    fn classifies_media_by_extension() {
        assert!(is_media_name("photo.PNG"));
        assert!(is_media_name("clip.mp4"));
        assert!(is_media_name("shot.jpeg"));
        assert!(!is_media_name("report.pdf"));
        assert!(!is_media_name("archive.zip"));
        assert!(!is_media_name("noext"));
    }

    #[test]
    fn voice_offer_requires_matching_bounded_media() {
        use crate::file::{AnyManifest, FileKind, FileManifestV2, FileManifestV3};
        let offer = |name: &str, mime: &str, size| {
            AnyManifest::V3(FileManifestV3 {
                image_dimensions: None,
                kind: FileKind::Media,
                v2: FileManifestV2 {
                    name: name.into(),
                    mime: mime.into(),
                    size,
                    checksum: [0; 32],
                    file_key: [1; 32],
                    file_nonce: [2; 8],
                    file_conv: conv(1),
                    chunk_size: crate::file::CHUNK_SIZE as u32,
                    chunk_count: 1,
                    chunk_hashes: vec![[0; 32]],
                },
            })
        };
        for (name, mime, prefix) in [
            ("voice-note-1s.m4a", "audio/mp4", b"0000ftyp".as_slice()),
            ("voice-note-22s.ogg", "audio/ogg", b"OggS"),
            ("voice-note-60s.webm", "audio/webm", b"\x1a\x45\xdf\xa3"),
        ] {
            assert!(inline_voice(&offer(name, mime, 2 << 20)));
            assert!(!inline_voice(&offer(name, mime, (2 << 20) + 1)));
            assert!(!inline_voice(&offer(name, mime, 0)));
            assert!(!inline_voice(&offer(name, "audio/wav", 200)));
            assert!(media_signature_matches(mime, prefix));
            assert!(!media_signature_matches(mime, b"invalid"));
        }
        for name in [
            "voice-note.m4a",
            "voice-note-0s.m4a",
            "voice-note-01s.m4a",
            "voice-note-61s.m4a",
            "song.m4a",
        ] {
            assert!(!inline_voice(&offer(name, "audio/mp4", 200)));
        }
    }

    #[test]
    fn automatic_images_exclude_active_content_and_large_offers() {
        let mut manifest = crate::file::FileManifest {
            name: "photo.png".into(),
            size: 1024,
            mime: "image/png".into(),
            checksum: [0; 32],
            file_key: [1; 32],
            file_conv: conv(1),
            chunk_count: 1,
        };
        assert!(automatic_inline_image(&crate::file::AnyManifest::V1(
            manifest.clone()
        )));
        manifest.size = 17 * 1024 * 1024;
        assert!(!automatic_inline_image(&crate::file::AnyManifest::V1(
            manifest.clone()
        )));
        manifest.size = 1024;
        manifest.name = "vector.svg".into();
        manifest.mime = "image/svg+xml".into();
        assert!(!automatic_inline_image(&crate::file::AnyManifest::V1(
            manifest
        )));
        assert!(!raster_signature_matches(
            "image/png",
            b"MZ renamed executable"
        ));
        assert!(raster_signature_matches("image/png", b"\x89PNG\r\n\x1a\n"));
    }

    #[test]
    fn stores_and_reads_back_by_conv() {
        let dir = tempfile::tempdir().unwrap();
        let store = MediaStore::open(dir.path(), "password", "account").unwrap();
        assert!(!store.contains(conv(1)));
        store.store_bytes(conv(1), "photo.png", b"PNGDATA").unwrap();
        assert!(store.contains(conv(1)));
        assert_eq!(store.read(conv(1)).as_deref(), Some(&b"PNGDATA"[..]));
        // The stored path keeps the original extension so the asset layer can sniff it.
        assert_eq!(store.path(conv(1)).unwrap().extension().unwrap(), "png");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(store.path(conv(1)).unwrap())
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o600
            );
            assert_eq!(
                std::fs::metadata(dir.path().join("media"))
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o700
            );
        }
    }

    #[test]
    fn managed_media_listing_excludes_partial_and_unrelated_files() {
        let dir = tempfile::tempdir().unwrap();
        let store = MediaStore::open(dir.path(), "password", "account").unwrap();
        let id = conv(4);
        store.store_bytes(id, "photo.png", b"image").unwrap();
        std::fs::write(dir.path().join("media").join("orphan.part"), b"no").unwrap();
        std::fs::write(
            dir.path()
                .join("media")
                .join(format!("{}.png", "z".repeat(64))),
            b"not a managed ID",
        )
        .unwrap();
        let files = store
            .managed_files()
            .unwrap()
            .collect::<std::io::Result<Vec<_>>>()
            .unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].0, id);

        std::fs::write(
            dir.path()
                .join("media")
                .join(format!("{}.jpg", hex::encode(id.as_bytes()))),
            b"ambiguous duplicate",
        )
        .unwrap();
        assert_eq!(
            store
                .managed_files()
                .and_then(|files| files.collect::<std::io::Result<Vec<_>>>())
                .unwrap_err()
                .kind(),
            std::io::ErrorKind::InvalidData
        );
    }

    #[test]
    fn store_from_path_streams_source() {
        let dir = tempfile::tempdir().unwrap();
        let store = MediaStore::open(dir.path(), "password", "account").unwrap();
        let src = dir.path().join("src.jpg");
        std::fs::write(&src, vec![0x42u8; 200_000]).unwrap();
        store.store_from_path(conv(7), "src.jpg", &src).unwrap();
        assert_eq!(store.read(conv(7)).unwrap().len(), 200_000);
    }

    #[test]
    fn stored_bytes_are_encrypted_and_tampering_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let store = MediaStore::open(dir.path(), "password", "account").unwrap();
        store
            .store_bytes(conv(2), "private.png", b"private media bytes")
            .unwrap();
        let path = store.path(conv(2)).unwrap();
        let mut disk = std::fs::read(&path).unwrap();
        assert!(disk.starts_with(MAGIC));
        assert!(!disk.windows(7).any(|window| window == b"private"));
        *disk.last_mut().unwrap() ^= 1;
        std::fs::write(path, disk).unwrap();
        assert!(store.read(conv(2)).is_none());
        assert!(store.playback_range(conv(2), 19, 1..4).is_err());
    }

    #[test]
    fn migrates_legacy_plaintext_once_and_keeps_it_readable() {
        let dir = tempfile::tempdir().unwrap();
        let media_dir = dir.path().join("media");
        std::fs::create_dir(&media_dir).unwrap();
        let path = media_dir.join(format!("{}.png", hex::encode(conv(3).as_bytes())));
        std::fs::write(&path, b"old plaintext").unwrap();
        let store = MediaStore::open(dir.path(), "password", "account").unwrap();
        assert_eq!(store.read(conv(3)).unwrap(), b"old plaintext");
        assert!(std::fs::read(&path).unwrap().starts_with(MAGIC));
        drop(store);
        let reopened = MediaStore::open(dir.path(), "password", "account").unwrap();
        assert_eq!(reopened.read(conv(3)).unwrap(), b"old plaintext");
    }

    #[test]
    fn empty_media_is_authenticated() {
        let dir = tempfile::tempdir().unwrap();
        let store = MediaStore::open(dir.path(), "password", "account").unwrap();
        store.store_bytes(conv(4), "empty.png", b"").unwrap();
        assert_eq!(store.read(conv(4)).unwrap(), b"");
        let path = store.path(conv(4)).unwrap();
        let mut disk = std::fs::read(&path).unwrap();
        disk[16] = 1;
        std::fs::write(path, disk).unwrap();
        assert!(store.read(conv(4)).is_none());
    }

    #[test]
    fn account_binding_rejects_a_copied_ciphertext() {
        let a = tempfile::tempdir().unwrap();
        let b = tempfile::tempdir().unwrap();
        let first = MediaStore::open(a.path(), "password", "account-a").unwrap();
        MediaStore::open(b.path(), "password", "account-b").unwrap();
        // Use the same salt so this exercises authenticated account binding, not KDF drift.
        std::fs::copy(
            a.path().join("media/key.salt"),
            b.path().join("media/key.salt"),
        )
        .unwrap();
        let second = MediaStore::open(b.path(), "password", "account-b").unwrap();
        first.store_bytes(conv(5), "copy.png", b"secret").unwrap();
        std::fs::copy(
            first.path(conv(5)).unwrap(),
            second.path_for(conv(5), "copy.png"),
        )
        .unwrap();
        assert!(second.read(conv(5)).is_none());
    }

    #[test]
    fn startup_prune_removes_only_unreferenced_media() {
        let dir = tempfile::tempdir().unwrap();
        let store = MediaStore::open(dir.path(), "password", "device").unwrap();
        store.store_bytes(conv(7), "keep.png", b"keep").unwrap();
        store.store_bytes(conv(8), "erase.png", b"erase").unwrap();
        store
            .store_bytes(conv(8), "erase.jpg", b"erase duplicate")
            .unwrap();
        let unknown = store.dir.join("unmanaged.txt");
        std::fs::write(&unknown, b"preserve").unwrap();
        store.legacy_unmigrated.lock().unwrap().insert(conv(8));
        #[cfg(unix)]
        let link = {
            let link = store
                .dir
                .join(format!("{}.png", hex::encode(conv(9).as_bytes())));
            std::os::unix::fs::symlink(&unknown, &link).unwrap();
            link
        };
        store.prune_unreferenced(&HashSet::from([conv(7)])).unwrap();
        assert_eq!(store.read(conv(7)).unwrap(), b"keep");
        assert!(!store.contains(conv(8)));
        assert!(!store.legacy_unmigrated.lock().unwrap().contains(&conv(8)));
        assert_eq!(std::fs::read(unknown).unwrap(), b"preserve");
        #[cfg(unix)]
        assert!(link.symlink_metadata().unwrap().file_type().is_symlink());
    }

    #[cfg(unix)]
    #[test]
    fn failed_migration_keeps_original_and_reports_warning() {
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir().unwrap();
        let media_dir = dir.path().join("media");
        std::fs::create_dir(&media_dir).unwrap();
        let path = media_dir.join(format!("{}.png", hex::encode(conv(6).as_bytes())));
        std::fs::write(&path, b"old plaintext").unwrap();
        let other = dir.path().join("do-not-touch");
        std::fs::write(&other, b"safe").unwrap();
        symlink(&other, part_path(&path)).unwrap();
        let store = MediaStore::open(dir.path(), "password", "account").unwrap();
        assert!(store.migration_warning());
        assert_eq!(store.read(conv(6)).unwrap(), b"old plaintext");
        assert_eq!(std::fs::read(other).unwrap(), b"safe");
    }
}
