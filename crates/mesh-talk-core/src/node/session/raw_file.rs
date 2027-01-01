//! Direct attachment transfer (MRF1).
//!
//! Offer, missing-chunk requests, indices and verified completion are Noise
//! frames. Only PlainTcp replaces each payload frame with a fixed-length
//! plaintext range on the same authenticated TCP connection.

use super::*;
use crate::file::AnyManifest;
use crate::file::crypto::{FileKey, chunk_hash, open_chunk_indexed};
use crate::file::manifest::TransferMode;
use crate::file::verified_ranges::{Binding, DigestPage, PAGE_CHUNKS};
use crate::transport::plain_file::{ReceiveError as PayloadReceiveError, with_staged_file_io};
use mesh_blob::BlobLayout;
use sha2::Digest;
use std::collections::HashSet;
use std::hash::Hash;
use std::io::{self, SeekFrom};
use std::time::Duration;
use tokio::time::Instant;

mod parallel;
pub(in crate::node) use parallel::{RangePeer, receive_from_sources};

/// Coarse outcome of one download job. Multiple failures retain the most
/// actionable cause, and successful local publication supersedes all of them.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(in crate::node) enum NativePullFailure {
    RouteInterrupted,
    AuthorizationChanged,
    LocalStorage,
}

impl From<SessionError> for NativePullFailure {
    fn from(error: SessionError) -> Self {
        match error {
            SessionError::Store(_) => Self::LocalStorage,
            SessionError::Transport(crate::transport::TransportError::AdmissionDenied) => {
                Self::AuthorizationChanged
            }
            _ => Self::RouteInterrupted,
        }
    }
}

impl From<io::Error> for NativePullFailure {
    fn from(error: io::Error) -> Self {
        use crate::node::raw_receive_store::RawReceivePublicationRevoked;
        if error
            .get_ref()
            .is_some_and(|source| source.is::<RawReceivePublicationRevoked>())
        {
            Self::AuthorizationChanged
        } else {
            Self::LocalStorage
        }
    }
}

#[derive(Debug)]
enum ReceiveFailure {
    Session(SessionError),
    Storage(io::Error),
    AuthorizationChanged,
}

impl From<SessionError> for ReceiveFailure {
    fn from(error: SessionError) -> Self {
        Self::Session(error)
    }
}

impl From<io::Error> for ReceiveFailure {
    fn from(error: io::Error) -> Self {
        Self::Storage(error)
    }
}

impl From<PayloadReceiveError> for ReceiveFailure {
    fn from(error: PayloadReceiveError) -> Self {
        match error {
            PayloadReceiveError::Storage(error) => Self::Storage(error),
            PayloadReceiveError::Channel(error) => Self::Session(error.into()),
        }
    }
}

impl From<ReceiveFailure> for SessionError {
    fn from(error: ReceiveFailure) -> Self {
        match error {
            ReceiveFailure::Session(error) => error,
            ReceiveFailure::Storage(error) => file_io(error),
            ReceiveFailure::AuthorizationChanged => Self::UnexpectedMessage,
        }
    }
}

impl From<ReceiveFailure> for NativePullFailure {
    fn from(error: ReceiveFailure) -> Self {
        match error {
            ReceiveFailure::Session(error) => error.into(),
            ReceiveFailure::Storage(error) => error.into(),
            ReceiveFailure::AuthorizationChanged => Self::AuthorizationChanged,
        }
    }
}

// ---------------------------------------------------------------------------
// Frame framing
// ---------------------------------------------------------------------------

const MAGIC: &[u8; 4] = b"MRF1";

/// Fetch and offer openers carry a fixed-width enum tag and a 32-byte
/// conversation. The 37-byte range finish shares this magic and must reach
/// the range service for scope and status validation.
pub(in crate::node) fn may_open(bytes: &[u8]) -> bool {
    bytes.len() >= MAGIC.len() + 4 + 32 && bytes.starts_with(MAGIC)
}

/// Control frames stay within the Noise payload budget.
const FRAME_LIMIT: u64 = crate::file::RANGE_FRAME_BYTES;
const REQUEST_CHUNKS: usize = 256;
const INITIAL_REQUEST_CHUNKS: usize = 8;
const LEGACY_REQUEST_CHUNKS: usize = 14_000;

pub(crate) fn legacy_exchange_timeout(chunks: u32) -> Duration {
    Duration::from_secs(30 + u64::from(chunks).div_ceil(200))
}

fn verification_timeout(size: u64) -> Duration {
    // A full SHA-256 scan has a separate allowance based on bytes.
    Duration::from_secs(30 + size.div_ceil(200 * crate::file::CHUNK_SIZE as u64))
}

fn final_reply_timeout(size: u64) -> Duration {
    // A receiver may still be broadcasting the verification checkpoint to
    // other lanes when this one sees it. Allow that control turn, local
    // publication after the checksum, and the final control write.
    verification_timeout(size) + CHUNK_IDLE * 3
}

pub(in crate::node) struct Source {
    #[cfg(not(windows))]
    pub file: std::fs::File,
    #[cfg(windows)]
    pub path: std::path::PathBuf,
    pub revoked: std::sync::atomic::AtomicBool,
}

/// Limits active file turns and keeps duplicate work from claiming one lane.
pub(in crate::node) struct FileTurn<'a, Key: Copy + Eq + Hash> {
    active: &'a std::sync::Mutex<HashSet<Key>>,
    key: Key,
}

impl<'a, Key: Copy + Eq + Hash> FileTurn<'a, Key> {
    pub(in crate::node) fn try_acquire(
        active: &'a std::sync::Mutex<HashSet<Key>>,
        key: Key,
        limit: usize,
    ) -> Option<Self> {
        let mut claims = active.lock().expect("direct file turns lock");
        if claims.len() >= limit || !claims.insert(key) {
            return None;
        }
        Some(Self { active, key })
    }
}

impl<Key: Copy + Eq + Hash> Drop for FileTurn<'_, Key> {
    fn drop(&mut self) {
        self.active
            .lock()
            .expect("direct file turns lock")
            .remove(&self.key);
    }
}

#[derive(Clone, Serialize, Deserialize)]
enum Frame {
    /// Sender → receiver: I have this file; here are its dimensions.
    Offer {
        file_conv: ConversationId,
        total: u32,
        chunk_size: u32,
        mode: TransferMode,
    },
    /// Receiver → sender: send me these chunk indices.
    /// An empty `missing` vec means "all chunks, from the top".
    Request { missing: Vec<u32> },
    /// Sender → receiver: the following `chunk_size` bytes (or fewer for the
    /// last chunk) contain chunk data for `index`.
    Chunk { index: u32 },
    /// Receiver → sender: all chunks received and verified; here is the
    /// whole-file SHA-256 so the sender can confirm end-to-end integrity.
    Done { file_hash: [u8; 32] },
    /// Either party: protocol incompatible; fall back to the event-log path.
    Fallback,
    /// Receiver → sender: the file is already complete; nothing to do.
    AlreadyComplete,
    /// Authenticated digest for the following plaintext range.
    PlainChunk { index: u32, hash: [u8; 32] },
    /// Receiver could not reserve local space before requesting payload bytes.
    CapacityUnavailable,
    /// Independently author-authenticated digest page for PlainTcp MFM7.
    SignedIndex(DigestPage),
    /// Receiver-initiated range exchange for an accepted MFM7 offer.
    Fetch { file_conv: ConversationId },
    /// A lane can revisit a lower page after another source loses its claim.
    RequestRanges { missing: Vec<u32> },
    PartialOffer {
        file_conv: ConversationId,
        total: u32,
        chunk_size: u32,
        available: Vec<u8>,
    },
    /// The original Fetch remains the fallback for peers that do not negotiate feedback.
    FetchFeedback { file_conv: ConversationId },
    /// All counted pieces have reached a durable checkpoint. Verification is a
    /// separate bounded phase and never serves as a completion receipt.
    Checkpoint { chunks: u32, verifying: bool },
}

fn packet(frame: &Frame) -> Result<Vec<u8>, SessionError> {
    let mut bytes = MAGIC.to_vec();
    bincode::DefaultOptions::new()
        .with_fixint_encoding()
        .with_limit(FRAME_LIMIT)
        .serialize_into(&mut bytes, frame)
        .map_err(|e| SessionError::Serialization(e.to_string()))?;
    Ok(bytes)
}

fn unpack(bytes: &[u8]) -> Result<Frame, SessionError> {
    let raw = bytes
        .strip_prefix(MAGIC.as_slice())
        .ok_or(SessionError::UnexpectedMessage)?;
    bincode::DefaultOptions::new()
        .with_fixint_encoding()
        .with_limit(FRAME_LIMIT)
        .reject_trailing_bytes()
        .deserialize(raw)
        .map_err(|_| SessionError::UnexpectedMessage)
}

pub(in crate::node) fn fetch_conversation(bytes: &[u8]) -> Option<(ConversationId, bool)> {
    match unpack(bytes).ok()? {
        Frame::Fetch { file_conv } => Some((file_conv, false)),
        Frame::FetchFeedback { file_conv } => Some((file_conv, true)),
        _ => None,
    }
}

pub(in crate::node) async fn request_fetch(
    channel: &mut SecureChannel<tokio::net::TcpStream>,
    file_conv: ConversationId,
    feedback: bool,
) -> Result<Vec<u8>, SessionError> {
    let request = if feedback {
        Frame::FetchFeedback { file_conv }
    } else {
        Frame::Fetch { file_conv }
    };
    write_control(channel, &packet(&request)?).await?;
    read_fetch_offer(channel, file_conv).await
}

pub(in crate::node) async fn read_fetch_offer(
    channel: &mut SecureChannel<tokio::net::TcpStream>,
    file_conv: ConversationId,
) -> Result<Vec<u8>, SessionError> {
    let offer = read_control(channel).await?;
    if !matches!(unpack(&offer)?, Frame::Offer { file_conv: offered, .. }
        | Frame::PartialOffer { file_conv: offered, .. } if offered == file_conv)
    {
        return Err(SessionError::UnexpectedMessage);
    }
    Ok(offer)
}

pub(in crate::node) async fn request_custody(
    channel: &mut SecureChannel<tokio::net::TcpStream>,
    request: &mesh_talk_protocol::plain_custody::Frame,
) -> Result<mesh_talk_protocol::plain_custody::Frame, SessionError> {
    use mesh_talk_protocol::plain_custody::{decode, encode};
    let bytes = encode(request).ok_or(SessionError::UnexpectedMessage)?;
    write_control(channel, &bytes).await?;
    decode(&read_control(channel).await?).ok_or(SessionError::UnexpectedMessage)
}

pub(in crate::node) fn custody_grant(
    publisher: (
        &crate::identity::device::DeviceIdentity,
        &crate::identity::account::Account,
    ),
    recipient: crate::identity::device::PublicIdentity,
    relay: crate::identity::device::PublicIdentity,
    file: ConversationId,
    manifest: &[u8],
    wall_clock: u64,
) -> Result<mesh_talk_protocol::plain_custody::Grant, SessionError> {
    let size = crate::node::files::validated_manifest(manifest)
        .ok_or(SessionError::UnexpectedMessage)?
        .size();
    let limit =
        wall_clock.saturating_add(crate::postoffice::attachment_relay_age(size).as_secs() * 1000);
    let expires = crate::expiry::split(manifest)
        .ok_or(SessionError::UnexpectedMessage)?
        .0
        .map_or(limit, |expiry| expiry.min(limit));
    if expires <= crate::node::node::now_millis() {
        return Err(SessionError::ResourceUnavailable);
    }
    mesh_talk_protocol::plain_custody::Grant::issue(
        publisher.0,
        publisher.1,
        recipient,
        relay,
        *file.as_bytes(),
        crate::file::snapshot_layout::custody_manifest(manifest)
            .ok_or(SessionError::UnexpectedMessage)?
            .into_owned(),
        expires,
    )
    .ok_or(SessionError::UnexpectedMessage)
}

// ---------------------------------------------------------------------------
// Bitmap helpers
// ---------------------------------------------------------------------------

use mesh_blob::bitmap::{self, contains as bitmap_get, mark as bitmap_set};

/// Returns the list of chunk indices in `0..total` that are NOT yet set.
#[cfg(test)]
fn bitmap_missing(bitmap: &[u8], total: u32) -> Vec<u32> {
    bitmap::missing(bitmap, 0..total).collect()
}

/// Returns true when every chunk in `0..total` is marked received.
#[cfg(test)]
fn bitmap_complete(bitmap: &[u8], total: u32) -> bool {
    bitmap::count(bitmap, total) == total
}

// ---------------------------------------------------------------------------
// RawReceiveStore trait
// ---------------------------------------------------------------------------

/// Provides the receiver side with persistent state between sessions.
///
/// Implementors live in the `node` layer; this crate only defines the contract.
pub(crate) trait RawReceiveStore: Send + Sync {
    /// Only a relay with a signed-range grant may stop at a shorter prefix.
    fn body_limit(&self) -> Option<u64> {
        None
    }

    /// Absolute path at which the reconstructed file should be written.
    /// Used for fallocate pre-allocation and chunk pwrite.
    fn target_path(&self, conv: ConversationId) -> io::Result<std::path::PathBuf>;

    /// Current receive-progress bitmap.  `None` means no prior progress;
    /// the receiver should request all chunks.
    fn bitmap(&self, conv: ConversationId) -> Option<Vec<u8>>;

    /// Persist an updated bitmap after one or more chunks have been written.
    fn save_bitmap(&self, conv: ConversationId, bitmap: &[u8]) -> io::Result<()>;

    fn open_range_index(&self, conv: ConversationId) -> io::Result<std::fs::File>;

    /// Return the manifest for `conv` so chunk verification can be performed.
    fn manifest(&self, conv: ConversationId) -> Option<AnyManifest>;
    fn is_complete(&self, conv: ConversationId) -> bool;
    fn finalize(&self, conv: ConversationId) -> io::Result<()>;
}

// ---------------------------------------------------------------------------
// Outcome types
// ---------------------------------------------------------------------------

/// A cloned handle may finish syncing after cancellation. It cannot write
/// new data, rename the part, update the journal or advance its bitmap.
async fn sync_staged_data(file: &std::fs::File) -> io::Result<()> {
    tokio::time::timeout(
        CHUNK_IDLE,
        tokio::fs::File::from_std(file.try_clone()?).sync_data(),
    )
    .await
    .map_err(|_| io::ErrorKind::TimedOut)?
}

fn open_reserved_receive(
    store: &dyn RawReceiveStore,
    conv: ConversationId,
    size: u64,
) -> io::Result<(std::fs::File, Vec<u8>)> {
    let path = store.target_path(conv)?;
    let mut bitmap = store.bitmap(conv).unwrap_or_default();
    let mut options = std::fs::OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let target = options.open(path)?;
    if target.metadata()?.len() != size {
        bitmap.clear();
        store.save_bitmap(conv, &bitmap)?;
        crate::transport::plain_file::ReceiveFile::resize(&target, size)?;
    }
    Ok((target, bitmap))
}

struct ReceiveIndex {
    binding: Binding,
    author: [u8; 32],
    file: std::fs::File,
    current: Option<DigestPage>,
    dirty: bool,
}

impl ReceiveIndex {
    fn reserve(
        store: &dyn RawReceiveStore,
        manifest: &AnyManifest,
        author: [u8; 32],
    ) -> io::Result<Self> {
        let binding = Binding::from_manifest(manifest).ok_or(io::ErrorKind::InvalidData)?;
        let file = store.open_range_index(manifest.file_conv())?;
        if file.metadata()?.len() != binding.index_bytes() {
            crate::transport::plain_file::ReceiveFile::resize(&file, binding.index_bytes())?;
        }
        Ok(Self {
            binding,
            author,
            file,
            current: None,
            dirty: false,
        })
    }

    fn accept(&mut self, page: DigestPage, expected_index: u32) -> Result<(), ReceiveFailure> {
        if page.page != expected_index / PAGE_CHUNKS
            || !page.is_authentic(self.binding, &self.author)
        {
            return Err(SessionError::UnexpectedMessage.into());
        }
        with_staged_file_io(|| self.binding.write_page(&mut self.file, &page))?;
        self.current = Some(page);
        self.dirty = true;
        Ok(())
    }

    async fn checkpoint(&mut self) -> io::Result<()> {
        if self.dirty {
            sync_staged_data(&self.file).await?;
            self.dirty = false;
        }
        Ok(())
    }

    fn checkpoint_blocking(&mut self) -> io::Result<()> {
        if self.dirty {
            self.file.sync_data()?;
            self.dirty = false;
        }
        Ok(())
    }

    async fn retain_verified(
        &self,
        receiver: &mut crate::transport::plain_file::ReceiveFile,
        target: &std::fs::File,
        layout: BlobLayout,
        bitmap: &mut Vec<u8>,
    ) -> io::Result<()> {
        let mut repaired = false;
        let total = layout.chunk_count();
        for first in (0..total).step_by(PAGE_CHUNKS as usize) {
            let page = self
                .binding
                .read_page(&self.file, 0, first / PAGE_CHUNKS)
                .ok()
                .filter(|page| page.is_authentic(self.binding, &self.author));
            for index in first..(first + PAGE_CHUNKS).min(total) {
                if !bitmap_get(bitmap, index) {
                    continue;
                }
                if let Some(expected) = page.as_ref().and_then(|page| page.hash(index)) {
                    let (offset, len) = layout
                        .chunk_range(index)
                        .map_err(|_| io::ErrorKind::InvalidData)?;
                    let len = len as usize;
                    if layout
                        .verify_chunk(index, expected, receiver.inspect(target, offset, len)?)
                        .is_ok()
                    {
                        continue;
                    }
                }
                bitmap::clear(bitmap, index);
                repaired = true;
            }
            tokio::task::yield_now().await;
        }
        // An index that agrees with every chunk but disagrees with the file
        // checksum cannot certify any part of this offer for publication.
        if !repaired {
            bitmap.clear();
        }
        Ok(())
    }
}

/// What the receiver observed at the end of a `receive()` call.
pub(crate) enum ReceiveOutcome {
    /// All chunks received and verified; `file_hash` is the whole-file SHA-256.
    Complete {
        #[allow(dead_code)]
        file_hash: [u8; 32],
    },
    /// Session ended early (transport closed, sender fell back, etc.).
    Partial {
        #[allow(dead_code)]
        received: u32,
    },
    /// File was already complete; no data was transferred.
    AlreadyComplete,
}

// ---------------------------------------------------------------------------
// Helpers for chunk-level crypto
// ---------------------------------------------------------------------------

/// Extract the AES-256-GCM key and 8-byte nonce salt from a manifest, if
/// available (requires a v2 or v3 inner manifest).
///
/// Returns `Err(SessionError::ResourceUnavailable)` when the manifest does not
/// carry the per-file key / nonce (e.g., a v1 or v4 manifest in Encrypted mode).
/// V6 manifests in Raw mode do not need key/nonce, so callers skip this step.
fn manifest_key_nonce(manifest: &AnyManifest) -> Result<(FileKey, [u8; 8]), SessionError> {
    // Unwrap V6 / Protected wrappers to reach the inner manifest with the key.
    let inner = manifest.unprotected();
    match inner {
        AnyManifest::V2(m) => Ok((m.key(), m.file_nonce)),
        AnyManifest::V3(m) => Ok((m.v2.key(), m.v2.file_nonce)),
        AnyManifest::V4(m) => Ok((m.v3.v2.key(), m.v3.v2.file_nonce)),
        _ => Err(SessionError::ResourceUnavailable),
    }
}

#[allow(dead_code)]
fn decrypt_chunk(
    manifest: &AnyManifest,
    index: u32,
    ciphertext: &[u8],
) -> Result<Vec<u8>, SessionError> {
    let (key, file_nonce) = manifest_key_nonce(manifest)?;
    let plaintext = open_chunk_indexed(&key, &file_nonce, index, ciphertext)
        .map_err(|e| SessionError::Serialization(e.to_string()))?;
    verify_chunk_hash(manifest, index, &plaintext)?;
    Ok(plaintext)
}

fn verify_chunk_hash(
    manifest: &AnyManifest,
    index: u32,
    plaintext: &[u8],
) -> Result<(), SessionError> {
    let hashes = manifest
        .chunk_hashes()
        .ok_or(SessionError::ResourceUnavailable)?;
    let expected = hashes
        .get(index as usize)
        .ok_or(SessionError::UnexpectedMessage)?;
    if &chunk_hash(plaintext) != expected {
        return Err(SessionError::UnexpectedMessage);
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// pwrite helper
// ---------------------------------------------------------------------------

/// Write `data` at byte offset `offset` in `file`, seeking back to the
/// previous position afterward.
///
/// On Unix platforms this uses `write_at` from `FileExt` (no-seek atomic
/// pwrite). On Windows we fall back to seek+write.
fn pwrite_at(file: &mut std::fs::File, offset: u64, data: &[u8]) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::FileExt;
        file.write_all_at(data, offset)
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::FileExt;
        // `seek_write` on Windows does not advance the file cursor, but it
        // does not support partial writes either. Loop until all bytes are written.
        let mut written = 0usize;
        while written < data.len() {
            let n = file.seek_write(&data[written..], offset + written as u64)?;
            if n == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::WriteZero,
                    "pwrite returned 0",
                ));
            }
            written += n;
        }
        Ok(())
    }
    #[cfg(not(any(unix, windows)))]
    {
        // Generic fallback: seek + write (not atomic, but functional).
        let saved = file.stream_position()?;
        file.seek(SeekFrom::Start(offset))?;
        file.write_all(data)?;
        file.seek(SeekFrom::Start(saved))?;
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Sender
// ---------------------------------------------------------------------------

/// Send from the snapshot used to build the manifest. Each PlainTcp request
/// is a bounded batch; legacy receivers request one ordered set.
pub(in crate::node) async fn send_from_file(
    channel: &mut SecureChannel<tokio::net::TcpStream>,
    manifest: &AnyManifest,
    source: &Source,
    feedback: bool,
    mut authorized: impl FnMut() -> bool + Send,
    confirm_prefix: impl FnMut(u32) + Send,
) -> Result<bool, SessionError> {
    let revoked = || source.revoked.load(std::sync::atomic::Ordering::Acquire);
    if revoked() || manifest.transfer_mode().is_encrypted() || !authorized() {
        return Err(SessionError::UnexpectedMessage);
    }

    // TransmitFile can consult the synchronous file cursor for offset zero.
    // Opening the immutable snapshot independently gives each turn its own
    // cursor, including when several recipients request the first range.
    #[cfg(windows)]
    let file = &std::fs::File::open(&source.path).map_err(file_io)?;
    #[cfg(not(windows))]
    let file = &source.file;
    if revoked() {
        return Err(SessionError::UnexpectedMessage);
    }
    send_ranges(
        channel,
        manifest,
        TransferFiles {
            body: file,
            index: file,
            index_offset: manifest.size(),
            meter: None,
            available: None,
        },
        feedback,
        || !revoked(),
        authorized,
        confirm_prefix,
    )
    .await
}

/// An authorized replica serves the same body and signed index from two native
/// files. It uses the same range protocol and does not own the sender's outbox.
pub(crate) async fn send_from_replica(
    channel: &mut SecureChannel<tokio::net::TcpStream>,
    manifest: &AnyManifest,
    file: &std::fs::File,
    index: &std::fs::File,
    authorized: impl FnMut() -> bool + Send,
) -> Result<bool, SessionError> {
    send_replica_with_feedback(
        channel,
        manifest,
        file,
        index,
        None,
        ReplicaOptions::default(),
        authorized,
    )
    .await
}

type ReplicaMeter<'a> = (
    &'a std::sync::atomic::AtomicU64,
    &'a std::sync::Arc<crate::node::network_cost::daily::Budget>,
);

#[derive(Default)]
pub(crate) struct ReplicaOptions<'a> {
    pub feedback: bool,
    pub meter: Option<ReplicaMeter<'a>>,
}

pub(crate) async fn send_replica_with_feedback(
    channel: &mut SecureChannel<tokio::net::TcpStream>,
    manifest: &AnyManifest,
    file: &std::fs::File,
    index: &std::fs::File,
    available: Option<&[u8]>,
    options: ReplicaOptions<'_>,
    authorized: impl FnMut() -> bool + Send,
) -> Result<bool, SessionError> {
    if !manifest.uses_verified_ranges() {
        return Err(SessionError::UnexpectedMessage);
    }
    send_ranges(
        channel,
        manifest,
        TransferFiles {
            body: file,
            index,
            index_offset: 0,
            available,
            meter: options.meter,
        },
        options.feedback,
        || true,
        authorized,
        |_| {},
    )
    .await
}

pub(crate) async fn send_partial_replica(
    channel: &mut SecureChannel<tokio::net::TcpStream>,
    manifest: &AnyManifest,
    file: &std::fs::File,
    index: &std::fs::File,
    available: &[u8],
    authorized: impl FnMut() -> bool + Send,
) -> Result<bool, SessionError> {
    send_replica_with_feedback(
        channel,
        manifest,
        file,
        index,
        Some(available),
        ReplicaOptions::default(),
        authorized,
    )
    .await
}

struct TransferFiles<'a> {
    meter: Option<ReplicaMeter<'a>>,
    body: &'a std::fs::File,
    index: &'a std::fs::File,
    index_offset: u64,
    available: Option<&'a [u8]>,
}

async fn send_ranges(
    channel: &mut SecureChannel<tokio::net::TcpStream>,
    manifest: &AnyManifest,
    files: TransferFiles<'_>,
    feedback: bool,
    live: impl Fn() -> bool + Send,
    mut authorized: impl FnMut() -> bool + Send,
    mut confirm_prefix: impl FnMut(u32) + Send,
) -> Result<bool, SessionError> {
    let layout = transfer_layout(manifest)?;
    let total = layout.chunk_count();
    let chunk_size = manifest
        .chunk_size()
        .ok_or(SessionError::ResourceUnavailable)?;
    let mode = manifest.transfer_mode();
    if !live() || !authorized() {
        return Err(SessionError::UnexpectedMessage);
    }
    let offer = match files.available {
        Some(available) => Frame::PartialOffer {
            file_conv: manifest.file_conv(),
            total,
            chunk_size,
            available: available.to_vec(),
        },
        None => Frame::Offer {
            file_conv: manifest.file_conv(),
            total,
            chunk_size,
            mode,
        },
    };
    write_control(channel, &packet(&offer)?).await?;

    let proof_binding = if manifest.uses_verified_ranges() {
        Some(Binding::from_manifest(manifest).ok_or(SessionError::UnexpectedMessage)?)
    } else {
        None
    };
    let mut digest_page: Option<DigestPage> = None;
    let mut buffer = Vec::new();
    let mut next_index = 0;
    let mut requested = false;
    let mut independent = false;
    let mut durable = 0;
    let plain = mode == TransferMode::PlainTcp;
    let mut sent = Vec::new();
    let mut sent_count = 0;
    let mut control_deadline = Instant::now() + CHUNK_IDLE;
    let mut receipt_deadline = None;
    loop {
        let deadline = receipt_deadline.unwrap_or(control_deadline);
        if Instant::now() >= deadline {
            return Err(file_io(io::ErrorKind::TimedOut.into()));
        }
        let bytes = tokio::time::timeout_at(deadline, channel.recv())
            .await
            .map_err(timeout_error)??;
        if Instant::now() >= deadline {
            return Err(file_io(io::ErrorKind::TimedOut.into()));
        }
        let frame = unpack(&bytes)?;
        if !authorized() || !live() {
            return Err(SessionError::UnexpectedMessage);
        }
        let (missing, range_request) = match frame {
            Frame::Checkpoint { chunks, verifying }
                if feedback
                    && proof_binding.is_some()
                    && requested
                    && independent
                    && receipt_deadline.is_none()
                    && (durable..=total).contains(&chunks)
                    && if verifying {
                        chunks == total
                    } else {
                        chunks > durable
                    } =>
            {
                durable = chunks;
                // A byte-complete checkpoint is still waiting for final proof.
                confirm_prefix(durable.min(total.saturating_sub(1)));
                if verifying {
                    receipt_deadline = Some(Instant::now() + final_reply_timeout(manifest.size()));
                } else {
                    control_deadline = Instant::now() + CROSS_SOURCE_IDLE;
                }
                continue;
            }
            Frame::Request { missing }
                if files.available.is_none()
                    && if mode == TransferMode::PlainTcp {
                        !missing.is_empty() && missing.len() <= REQUEST_CHUNKS
                    } else {
                        !requested
                    } =>
            {
                (missing, false)
            }
            Frame::RequestRanges { missing }
                if proof_binding.is_some()
                    && !missing.is_empty()
                    && missing.len() <= REQUEST_CHUNKS =>
            {
                (missing, true)
            }
            Frame::AlreadyComplete if !requested => return Ok(true),
            Frame::Done { file_hash } if requested && file_hash == manifest.checksum() => {
                return Ok(true);
            }
            Frame::CapacityUnavailable if !requested => {
                return Err(SessionError::ResourceUnavailable);
            }
            Frame::Fallback => return Ok(false),
            _ => return Err(SessionError::UnexpectedMessage),
        };
        if receipt_deadline.is_some() {
            return Err(SessionError::UnexpectedMessage);
        }
        requested = true;
        independent = range_request;

        // Every request starts at the receiver's first missing chunk and
        // follows its synced checkpoint. Unsent data never increments progress.
        if !independent {
            let prefix = missing.first().copied().unwrap_or(0);
            if prefix < next_index || prefix >= total {
                return Err(SessionError::UnexpectedMessage);
            }
            confirm_prefix(prefix);
        }

        let legacy_all = 0..if missing.is_empty() { total } else { 0 };
        if independent {
            next_index = 0;
        }
        for index in legacy_all.chain(missing) {
            if !live()
                || index < next_index
                || index >= total
                || files
                    .available
                    .is_some_and(|available| !bitmap_get(available, index))
                || (index.is_multiple_of(REQUEST_CHUNKS as u32) && !authorized())
            {
                return Err(SessionError::UnexpectedMessage);
            }
            next_index = index + 1;
            let (offset, len) = chunk_range(layout, index)?;
            if plain {
                // A repeated range is legal. Only a new range or an advancing
                // durable checkpoint may extend the sender's wait.
                let new_range = !bitmap_get(&sent, index);
                let send_deadline = (!new_range).then_some(control_deadline);
                let send_range = async {
                    let hash = if let Some(binding) = proof_binding {
                        let page = index / PAGE_CHUNKS;
                        if digest_page
                            .as_ref()
                            .is_none_or(|cached| cached.page != page)
                        {
                            let published = with_staged_file_io(|| {
                                binding.read_page(files.index, files.index_offset, page)
                            })
                            .map_err(file_io)?;
                            write_control(
                                channel,
                                &packet(&Frame::SignedIndex(published.clone()))?,
                            )
                            .await?;
                            digest_page = Some(published);
                        }
                        digest_page
                            .as_ref()
                            .and_then(|page| page.hash(index))
                            .ok_or(SessionError::UnexpectedMessage)?
                    } else {
                        let mut hash = [0; 32];
                        with_staged_file_io(|| {
                            crate::transport::net::read_file_at(
                                files.index,
                                manifest.size() + u64::from(index) * 32,
                                &mut hash,
                            )
                        })
                        .map_err(file_io)?;
                        hash
                    };
                    write_control(channel, &packet(&Frame::PlainChunk { index, hash })?).await?;
                    // Bound each native admission turn even when the signed
                    // integrity chunk is larger than a normal wire payload.
                    for sent in (0..len).step_by(crate::file::CHUNK_SIZE) {
                        if !live() {
                            return Err(SessionError::UnexpectedMessage);
                        }
                        let bytes = (len - sent).min(crate::file::CHUNK_SIZE);
                        let permit = reserve_upload(files.meter, bytes).await?;
                        if !live() {
                            return Err(SessionError::ResourceUnavailable);
                        }
                        channel
                            .send_plain_file_chunk(files.body, offset + sent as u64, bytes)
                            .await?;
                        if let Some((meter, _)) = files.meter {
                            permit.sent();
                            meter.fetch_add(bytes as u64, std::sync::atomic::Ordering::Relaxed);
                        }
                    }
                    Ok::<_, SessionError>(())
                };
                if let Some(deadline) = send_deadline {
                    if Instant::now() >= deadline {
                        return Err(file_io(io::ErrorKind::TimedOut.into()));
                    }
                    tokio::time::timeout_at(deadline, send_range)
                        .await
                        .map_err(timeout_error)??;
                } else {
                    send_range.await?;
                    bitmap_set(&mut sent, index);
                    sent_count += 1;
                    let idle = if feedback && independent {
                        CHUNK_IDLE
                    } else if (!independent && next_index == total) || sent_count == total {
                        // An ordered request reaching EOF, or a complete set
                        // of served ranges, can be followed by a legacy scan.
                        final_reply_timeout(manifest.size())
                    } else {
                        // The legacy peer may be verifying a resumed file
                        // after receiving its last hole at an arbitrary index.
                        LEGACY_REPLY_IDLE
                    };
                    control_deadline = Instant::now() + idle;
                }
            } else {
                let permit = reserve_upload(files.meter, len).await?;
                if !live() {
                    return Err(SessionError::ResourceUnavailable);
                }
                buffer.resize(len, 0);
                crate::transport::net::read_file_at(files.body, offset, &mut buffer)
                    .map_err(file_io)?;
                write_control(channel, &packet(&Frame::Chunk { index })?).await?;
                write_control(channel, &buffer).await?;
                if let Some((meter, _)) = files.meter {
                    permit.sent();
                    meter.fetch_add(len as u64, std::sync::atomic::Ordering::Relaxed);
                }
                control_deadline = Instant::now() + CHUNK_IDLE;
            }
        }
    }
}

async fn reserve_upload(
    meter: Option<ReplicaMeter<'_>>,
    len: usize,
) -> Result<crate::node::network_cost::daily::Permit, SessionError> {
    match meter {
        Some((_, budget)) => budget
            .reserve(len as u64)
            .await
            .ok_or(SessionError::ResourceUnavailable),
        None => Ok(Default::default()),
    }
}
fn transfer_layout(manifest: &AnyManifest) -> Result<BlobLayout, SessionError> {
    let size = manifest
        .chunk_size()
        .ok_or(SessionError::UnexpectedMessage)?;
    if size as usize > manifest.chunk_size_limit() {
        return Err(SessionError::UnexpectedMessage);
    }
    let layout = BlobLayout::new(manifest.size(), size, manifest.transfer_limit())
        .map_err(|_| SessionError::UnexpectedMessage)?;
    if layout.chunk_count() != manifest.chunk_count() {
        return Err(SessionError::UnexpectedMessage);
    }
    Ok(layout)
}

fn chunk_range(layout: BlobLayout, index: u32) -> Result<(u64, usize), SessionError> {
    layout
        .chunk_range(index)
        .map(|(offset, len)| (offset, len as usize))
        .map_err(|_| SessionError::UnexpectedMessage)
}

const CHUNK_IDLE: Duration = Duration::from_secs(15);
const CROSS_SOURCE_IDLE: Duration = CHUNK_IDLE.saturating_mul(2);
const LEGACY_REPLY_IDLE: Duration = CHUNK_IDLE.saturating_mul(2);

fn timeout_error(_: tokio::time::error::Elapsed) -> SessionError {
    file_io(std::io::ErrorKind::TimedOut.into())
}

async fn read_control(
    channel: &mut SecureChannel<tokio::net::TcpStream>,
) -> Result<Vec<u8>, SessionError> {
    Ok(tokio::time::timeout(CHUNK_IDLE, channel.recv())
        .await
        .map_err(timeout_error)??)
}

async fn write_control(
    channel: &mut SecureChannel<tokio::net::TcpStream>,
    bytes: &[u8],
) -> Result<(), SessionError> {
    tokio::time::timeout(CHUNK_IDLE, channel.send(bytes))
        .await
        .map_err(timeout_error)??;
    Ok(())
}

async fn verify_plain_file(
    receiver: &mut crate::transport::plain_file::ReceiveFile,
    target: &std::fs::File,
    manifest: &AnyManifest,
) -> io::Result<[u8; 32]> {
    tokio::time::timeout(
        verification_timeout(manifest.size()),
        receiver.checksum(target),
    )
    .await
    .map_err(|_| io::Error::from(io::ErrorKind::TimedOut))?
}

fn file_io(error: io::Error) -> SessionError {
    SessionError::Transport(error.into())
}

async fn receive_plain_payload(
    channel: &mut SecureChannel<tokio::net::TcpStream>,
    receiver: &mut crate::transport::plain_file::ReceiveFile,
    target: &std::fs::File,
    layout: BlobLayout,
    index: u32,
    hash: [u8; 32],
) -> Result<(), ReceiveFailure> {
    let (offset, len) = chunk_range(layout, index)?;
    let turns = len.div_ceil(crate::file::CHUNK_SIZE).max(1) as u32;
    let bytes = tokio::time::timeout(
        CHUNK_IDLE * turns,
        channel.read_plain_file_chunk(receiver, target, offset, len),
    )
    .await
    .map_err(timeout_error)??;
    if layout.verify_chunk(index, hash, bytes).is_err() {
        return Err(SessionError::UnexpectedMessage.into());
    }
    Ok(())
}

pub(in crate::node) fn offer_conversation(bytes: &[u8]) -> Option<ConversationId> {
    match unpack(bytes).ok()? {
        Frame::Offer { file_conv, .. } => Some(file_conv),
        _ => None,
    }
}

pub(in crate::node) async fn reject_capacity(
    channel: &mut SecureChannel<tokio::net::TcpStream>,
) -> Result<(), SessionError> {
    write_control(channel, &packet(&Frame::CapacityUnavailable)?).await
}

pub(crate) async fn receive_preluded(
    channel: &mut SecureChannel<tokio::net::TcpStream>,
    store: &dyn RawReceiveStore,
    expected_conv: ConversationId,
    offer: &[u8],
    authorized: impl FnMut() -> bool + Send,
    progress: impl FnMut() + Send,
) -> Result<ReceiveOutcome, SessionError> {
    receive_preluded_classified(channel, store, expected_conv, offer, authorized, progress)
        .await
        .map_err(SessionError::from)
}

async fn receive_preluded_classified(
    channel: &mut SecureChannel<tokio::net::TcpStream>,
    store: &dyn RawReceiveStore,
    expected_conv: ConversationId,
    offer: &[u8],
    mut authorized: impl FnMut() -> bool + Send,
    mut progress: impl FnMut() + Send,
) -> Result<ReceiveOutcome, ReceiveFailure> {
    let Frame::Offer {
        file_conv,
        total,
        chunk_size,
        mode,
    } = unpack(offer)?
    else {
        return Err(SessionError::UnexpectedMessage.into());
    };
    let manifest = store
        .manifest(expected_conv)
        .ok_or(SessionError::ResourceUnavailable)?;
    let layout = transfer_layout(&manifest)?;
    if file_conv != expected_conv
        || total != layout.chunk_count()
        || manifest.chunk_size() != Some(chunk_size)
        || mode != manifest.transfer_mode()
    {
        return Err(SessionError::UnexpectedMessage.into());
    }
    if !authorized() {
        return Err(ReceiveFailure::AuthorizationChanged);
    }
    if store.is_complete(expected_conv) {
        with_staged_file_io(|| store.finalize(expected_conv))?;
        write_control(channel, &packet(&Frame::AlreadyComplete)?).await?;
        return Ok(ReceiveOutcome::AlreadyComplete);
    }

    let body_bytes = store.body_limit().unwrap_or(manifest.size());
    let partial = body_bytes < manifest.size();
    if body_bytes > manifest.size()
        || partial
            && (!manifest.uses_verified_ranges()
                || mode != TransferMode::PlainTcp
                || body_bytes == 0
                || !body_bytes.is_multiple_of(u64::from(chunk_size)))
    {
        return Err(SessionError::UnexpectedMessage.into());
    }
    let end = if partial {
        (body_bytes / u64::from(chunk_size)) as u32
    } else {
        total
    };
    let prepared = with_staged_file_io(|| {
        let index = manifest
            .range_author()
            .map(|author| ReceiveIndex::reserve(store, &manifest, author))
            .transpose()?;
        let (target, bitmap) = open_reserved_receive(store, expected_conv, body_bytes)?;
        Ok::<_, io::Error>((target, bitmap, index))
    });
    let (mut target, mut bitmap, mut proof) = match prepared {
        Ok(prepared) => prepared,
        Err(error) => {
            if error.kind() == io::ErrorKind::StorageFull {
                let _ = reject_capacity(channel).await;
            }
            return Err(error.into());
        }
    };

    let mut direct = (mode == TransferMode::PlainTcp)
        .then(|| crate::transport::plain_file::ReceiveFile::new(body_bytes))
        .transpose()?;
    let mut received = 0;
    let mut next_index = 0;
    // The receiver has no link estimate on a new connection. Commit a short
    // first request so a slow link can make progress before the turn expires.
    let mut request_window =
        (INITIAL_REQUEST_CHUNKS * crate::file::CHUNK_SIZE).div_ceil(chunk_size as usize);
    loop {
        let limit = if mode == TransferMode::PlainTcp {
            request_window
        } else {
            LEGACY_REQUEST_CHUNKS + 1
        };
        let missing: Vec<_> = bitmap::missing(&bitmap, next_index..end)
            .take(limit)
            .collect();
        if missing.is_empty() {
            break;
        }
        let requested = missing.len();
        let started = tokio::time::Instant::now();
        let legacy_all = mode != TransferMode::PlainTcp && missing.len() == limit;
        let indices = if legacy_all { 0..total } else { 0..0 };
        write_control(
            channel,
            &packet(&Frame::Request {
                missing: if legacy_all {
                    Vec::new()
                } else {
                    missing.clone()
                },
            })?,
        )
        .await?;

        if !authorized() {
            return Err(ReceiveFailure::AuthorizationChanged);
        }
        for expected_index in indices.chain(missing.into_iter().filter(|_| !legacy_all)) {
            let (offset, len) = chunk_range(layout, expected_index)?;
            let mut frame = unpack(&read_control(channel).await?)?;
            if let Frame::SignedIndex(page) = frame {
                proof
                    .as_mut()
                    .ok_or(SessionError::UnexpectedMessage)?
                    .accept(page, expected_index)?;
                frame = unpack(&read_control(channel).await?)?;
            }
            match frame {
                Frame::PlainChunk { index, hash }
                    if mode == TransferMode::PlainTcp && index == expected_index =>
                {
                    if let Some(proof) = proof.as_ref()
                        && proof.current.as_ref().and_then(|page| page.hash(index)) != Some(hash)
                    {
                        return Err(SessionError::UnexpectedMessage.into());
                    }
                    let receiver = direct.as_mut().ok_or(SessionError::UnexpectedMessage)?;
                    receive_plain_payload(channel, receiver, &target, layout, index, hash).await?;
                }
                Frame::Chunk { index }
                    if mode != TransferMode::PlainTcp && index == expected_index =>
                {
                    let bytes = read_control(channel).await?;
                    let plaintext = if mode.is_encrypted() {
                        decrypt_chunk(&manifest, expected_index, &bytes)?
                    } else {
                        verify_chunk_hash(&manifest, expected_index, &bytes)?;
                        bytes
                    };
                    if plaintext.len() != len || !channel.io_admitted() {
                        return Err(SessionError::UnexpectedMessage.into());
                    }
                    pwrite_at(&mut target, offset, &plaintext)?;
                }
                Frame::Fallback => return Ok(ReceiveOutcome::Partial { received }),
                _ => return Err(SessionError::UnexpectedMessage.into()),
            }
            bitmap_set(&mut bitmap, expected_index);
            next_index = expected_index + 1;
            received += 1;
            if mode != TransferMode::PlainTcp && received % REQUEST_CHUNKS as u32 == 0 {
                sync_staged_data(&target).await?;
                with_staged_file_io(|| store.save_bitmap(expected_conv, &bitmap))?;
                progress();
            }
        }
        if let Some(receiver) = &mut direct {
            receiver.flush()?;
        }
        sync_staged_data(&target).await?;
        if let Some(proof) = proof.as_mut() {
            proof.checkpoint().await?;
        }
        with_staged_file_io(|| store.save_bitmap(expected_conv, &bitmap))?;
        progress();
        if mode == TransferMode::PlainTcp && requested == request_window {
            request_window =
                crate::file::next_receive_window(request_window, REQUEST_CHUNKS, started.elapsed());
        }
    }

    if partial {
        // Every completed window has synced its data, proof and bitmap. The
        // sender must keep other sources eligible and must not record Held.
        write_control(channel, &packet(&Frame::Fallback)?).await?;
        return Ok(ReceiveOutcome::Partial { received });
    }

    let file_hash = if let Some(receiver) = direct.as_mut() {
        verify_plain_file(receiver, &target, &manifest).await?
    } else {
        // Legacy Raw retains the bounded read-based verification path.
        use tokio::io::{AsyncReadExt as _, AsyncSeekExt as _};
        let mut reader = tokio::fs::File::from_std(target.try_clone()?);
        reader.seek(SeekFrom::Start(0)).await?;
        let mut hasher = sha2::Sha256::new();
        let mut buffer = vec![0; chunk_size as usize];
        loop {
            let count = reader.read(&mut buffer).await?;
            if count == 0 {
                break;
            }
            hasher.update(&buffer[..count]);
        }
        hasher.finalize().into()
    };
    if file_hash != manifest.checksum() {
        if let (Some(proof), Some(receiver)) = (proof.as_ref(), direct.as_mut()) {
            proof
                .retain_verified(receiver, &target, layout, &mut bitmap)
                .await?;
        } else {
            bitmap.clear();
        }
        with_staged_file_io(|| store.save_bitmap(expected_conv, &bitmap))?;
        return Err(SessionError::UnexpectedMessage.into());
    }
    drop(direct);
    drop(proof);
    if !authorized() || !channel.io_admitted() {
        return Err(ReceiveFailure::AuthorizationChanged);
    }
    sync_staged_data(&target).await?;
    drop(target);
    if !authorized() || !channel.io_admitted() {
        return Err(ReceiveFailure::AuthorizationChanged);
    }
    with_staged_file_io(|| store.finalize(expected_conv))?;
    progress();
    let reply = if received == 0 {
        Frame::AlreadyComplete
    } else {
        Frame::Done { file_hash }
    };
    write_control(channel, &packet(&reply)?).await?;
    Ok(ReceiveOutcome::Complete { file_hash })
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod deadline_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn large_plain_custody_grants_expire_after_three_days() {
        use crate::file::{
            FileKind, FileManifestV2, FileManifestV3, FileManifestV4, FileManifestV6,
        };
        use crate::identity::{account::Account, device::DeviceIdentity};

        let publisher = DeviceIdentity::generate();
        let recipient = DeviceIdentity::generate().public();
        let relay = DeviceIdentity::generate().public();
        let account = Account::generate();
        let file = ConversationId::new([9; 32]);
        let issued_at = crate::node::node::now_millis();
        let day = 86_400_000;
        for (size, lifetime) in [
            (64 * 1024 * 1024, 30 * day),
            (64 * 1024 * 1024 + 1, 3 * day),
        ] {
            let chunk_size = crate::file::verified_ranges::chunk_bytes(size) as u32;
            let manifest = FileManifestV6 {
                inner: FileManifestV4 {
                    v3: FileManifestV3 {
                        v2: FileManifestV2 {
                            name: "custody.bin".into(),
                            size,
                            mime: "application/octet-stream".into(),
                            checksum: [0; 32],
                            file_key: [0; 32],
                            file_nonce: [0; 8],
                            file_conv: file,
                            chunk_size,
                            chunk_count: size.div_ceil(u64::from(chunk_size)) as u32,
                            chunk_hashes: Vec::new(),
                        },
                        kind: FileKind::File,
                        image_dimensions: None,
                    },
                }
                .encode(),
                mode: TransferMode::PlainTcp,
            }
            .encode_verified_ranges(&publisher.public().ed25519_pub);
            let grant = custody_grant(
                (&publisher, &account),
                recipient.clone(),
                relay.clone(),
                file,
                &manifest,
                issued_at,
            )
            .unwrap();
            assert_eq!(
                grant.expires_at_ms,
                issued_at + lifetime,
                "file size {size}"
            );
        }
    }

    #[test]
    fn checkpoint_window_tracks_measured_rate_with_legacy_bounds() {
        use std::time::Duration;
        assert_eq!(
            crate::file::next_receive_window(256, REQUEST_CHUNKS, Duration::from_secs(4)),
            128
        );
        assert_eq!(
            crate::file::next_receive_window(128, REQUEST_CHUNKS, Duration::from_secs(4)),
            64
        );
        assert_eq!(
            crate::file::next_receive_window(8, REQUEST_CHUNKS, Duration::from_secs(4)),
            4
        );
        assert_eq!(
            crate::file::next_receive_window(1, REQUEST_CHUNKS, Duration::from_secs(4)),
            1
        );
        assert_eq!(
            crate::file::next_receive_window(64, REQUEST_CHUNKS, Duration::from_millis(250)),
            128
        );
        assert_eq!(
            crate::file::next_receive_window(256, REQUEST_CHUNKS, Duration::from_millis(250)),
            256
        );
    }

    // -----------------------------------------------------------------------
    // bitmap_get
    // -----------------------------------------------------------------------

    #[test]
    fn resume_preserves_persisted_lsb_first_progress_and_repairs_only_bad_chunks() {
        // Existing checkpoint bytes, independent of the SDK writer.
        let mut checkpoint = vec![0x81, 0x03];
        assert_eq!(bitmap::count(&checkpoint, 10), 4);
        assert_eq!(bitmap_missing(&checkpoint, 10), [1, 2, 3, 4, 5, 6]);
        bitmap::clear(&mut checkpoint, 7);
        assert_eq!(checkpoint, [0x01, 0x03]);
        assert_eq!(bitmap::missing(&checkpoint, 7..10).collect::<Vec<_>>(), [7]);
        assert!(bitmap_set(&mut checkpoint, 7));
        assert!(!bitmap_set(&mut checkpoint, 8));
        assert_eq!(checkpoint, [0x81, 0x03]);
    }

    #[test]
    fn bitmap_get_unset_returns_false() {
        let bitmap = vec![0u8; 4];
        for i in 0..32 {
            assert!(!bitmap_get(&bitmap, i), "index {i} should be unset");
        }
    }

    #[test]
    fn bitmap_get_beyond_bitmap_returns_false() {
        let bitmap: Vec<u8> = vec![];
        assert!(!bitmap_get(&bitmap, 0));
        assert!(!bitmap_get(&bitmap, 100));
    }

    // -----------------------------------------------------------------------
    // bitmap_set
    // -----------------------------------------------------------------------

    #[test]
    fn bitmap_set_first_index() {
        let mut bm = Vec::new();
        bitmap_set(&mut bm, 0);
        assert!(bitmap_get(&bm, 0));
        assert!(!bitmap_get(&bm, 1));
    }

    #[test]
    fn bitmap_set_extends_vec() {
        let mut bm = Vec::new();
        bitmap_set(&mut bm, 23);
        assert!(bitmap_get(&bm, 23));
        assert_eq!(bm.len(), 3); // byte 2 (index 23 → byte 23/8=2, bit 7)
    }

    #[test]
    fn bitmap_set_idempotent() {
        let mut bm = Vec::new();
        bitmap_set(&mut bm, 5);
        bitmap_set(&mut bm, 5); // second set should not corrupt anything
        assert!(bitmap_get(&bm, 5));
        // other bits in same byte must remain unset
        for i in 0..8u32 {
            if i != 5 {
                assert!(!bitmap_get(&bm, i), "bit {i} should be unset");
            }
        }
    }

    #[test]
    fn bitmap_set_multiple_indices() {
        let mut bm = Vec::new();
        for i in [0u32, 7, 8, 15, 16, 31] {
            bitmap_set(&mut bm, i);
        }
        for i in [0u32, 7, 8, 15, 16, 31] {
            assert!(bitmap_get(&bm, i), "index {i} should be set");
        }
        for i in [1u32, 6, 9, 14, 17, 30] {
            assert!(!bitmap_get(&bm, i), "index {i} should be unset");
        }
    }

    // -----------------------------------------------------------------------
    // bitmap_missing
    // -----------------------------------------------------------------------

    #[test]
    fn bitmap_missing_empty_bitmap_returns_all() {
        let bm: Vec<u8> = vec![];
        let missing = bitmap_missing(&bm, 4);
        assert_eq!(missing, vec![0, 1, 2, 3]);
    }

    #[test]
    fn bitmap_missing_fully_set_returns_empty() {
        let mut bm = Vec::new();
        for i in 0..4 {
            bitmap_set(&mut bm, i);
        }
        let missing = bitmap_missing(&bm, 4);
        assert!(missing.is_empty());
    }

    #[test]
    fn bitmap_missing_partial() {
        let mut bm = Vec::new();
        bitmap_set(&mut bm, 0);
        bitmap_set(&mut bm, 2);
        let missing = bitmap_missing(&bm, 4);
        assert_eq!(missing, vec![1, 3]);
    }

    #[test]
    fn bitmap_missing_zero_total() {
        let bm: Vec<u8> = vec![];
        assert!(bitmap_missing(&bm, 0).is_empty());
    }

    // -----------------------------------------------------------------------
    // bitmap_complete
    // -----------------------------------------------------------------------

    #[test]
    fn bitmap_complete_empty_total_is_complete() {
        // Edge case: 0 chunks means nothing to receive → complete.
        assert!(bitmap_complete(&[], 0));
    }

    #[test]
    fn bitmap_complete_requires_all_set() {
        let mut bm = Vec::new();
        bitmap_set(&mut bm, 0);
        bitmap_set(&mut bm, 1);
        // 2 of 3 → not complete
        assert!(!bitmap_complete(&bm, 3));
        bitmap_set(&mut bm, 2);
        assert!(bitmap_complete(&bm, 3));
    }

    #[test]
    fn bitmap_complete_ignores_bits_beyond_total() {
        // A bitmap with extra bits set past `total` should still be "complete"
        // as long as all bits 0..total are set.
        let mut bm = Vec::new();
        for i in 0..10 {
            bitmap_set(&mut bm, i);
        }
        assert!(bitmap_complete(&bm, 5));
    }

    // -----------------------------------------------------------------------
    // bitmap round-trip
    // -----------------------------------------------------------------------

    #[test]
    fn bitmap_set_then_missing_is_consistent() {
        let total = 100u32;
        let mut bm = Vec::new();
        let received: Vec<u32> = (0..total).filter(|i| i % 3 != 0).collect();
        for &i in &received {
            bitmap_set(&mut bm, i);
        }
        let missing = bitmap_missing(&bm, total);
        let expected_missing: Vec<u32> = (0..total).filter(|i| i % 3 == 0).collect();
        assert_eq!(missing, expected_missing);
        assert!(!bitmap_complete(&bm, total));

        // Complete it
        for &i in &expected_missing {
            bitmap_set(&mut bm, i);
        }
        assert!(bitmap_missing(&bm, total).is_empty());
        assert!(bitmap_complete(&bm, total));
    }

    // -----------------------------------------------------------------------
    // Frame serialization round-trip
    // -----------------------------------------------------------------------

    #[test]
    fn largest_snapshot_partial_offer_fits_one_control_frame() {
        let size = crate::file::snapshot_layout::MAX_SNAPSHOT_BYTES;
        let chunk_size = crate::file::verified_ranges::chunk_bytes(size) as u32;
        let total = size.div_ceil(u64::from(chunk_size)) as u32;
        let bytes = packet(&Frame::PartialOffer {
            file_conv: ConversationId::new([0; 32]),
            total,
            chunk_size,
            available: vec![0; total.div_ceil(8) as usize],
        })
        .unwrap();
        assert!(bytes.len() <= crate::transport::MAX_PLAINTEXT);
        assert!(
            matches!(unpack(&bytes).unwrap(), Frame::PartialOffer {total: n, ..} if n == total)
        );
    }

    #[test]
    fn frame_offer_round_trips() {
        use crate::eventlog::event::ConversationId;
        let conv = ConversationId::new([0u8; 32]);
        let frame = Frame::Offer {
            file_conv: conv,
            total: 42,
            chunk_size: 49152,
            mode: TransferMode::Encrypted,
        };
        let bytes = packet(&frame).unwrap();
        assert!(may_open(&bytes));
        for frame in [
            Frame::Fetch { file_conv: conv },
            Frame::FetchFeedback { file_conv: conv },
        ] {
            let fetch = packet(&frame).unwrap();
            assert!(may_open(&fetch));
            assert_eq!(fetch_conversation(&fetch).unwrap().0, conv);
        }
        assert!(!may_open(
            &[MAGIC.as_slice(), conv.as_bytes(), &[1]].concat()
        ));
        assert!(matches!(
            unpack(&bytes).unwrap(),
            Frame::Offer { total: 42, .. }
        ));
    }

    #[test]
    fn frame_wrong_magic_rejected() {
        let mut bytes = packet(&Frame::Fallback).unwrap();
        bytes[0] = b'X'; // corrupt magic
        assert!(matches!(
            unpack(&bytes),
            Err(SessionError::UnexpectedMessage)
        ));
    }

    #[test]
    fn frame_request_missing_round_trips() {
        let missing = vec![0u32, 7, 15, 31];
        let frame = Frame::Request {
            missing: missing.clone(),
        };
        let bytes = packet(&frame).unwrap();
        match unpack(&bytes).unwrap() {
            Frame::Request { missing: got } => assert_eq!(got, missing),
            _ => panic!("wrong variant"),
        }
    }

    #[test]
    fn frame_done_round_trips() {
        let hash = [0xABu8; 32];
        let bytes = packet(&Frame::Done { file_hash: hash }).unwrap();
        match unpack(&bytes).unwrap() {
            Frame::Done { file_hash } => assert_eq!(file_hash, hash),
            _ => panic!("wrong variant"),
        }
    }

    // -----------------------------------------------------------------------
    // pwrite_at sanity
    // -----------------------------------------------------------------------

    #[test]
    fn pwrite_at_writes_at_offset() {
        use std::io::Read;
        let dir = std::env::temp_dir();
        let path = dir.join(format!("mrf1_pwrite_test_{}", std::process::id()));
        {
            let f = std::fs::File::create(&path).unwrap();
            f.set_len(16).unwrap();
        }
        {
            let mut f = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(&path)
                .unwrap();
            pwrite_at(&mut f, 4, b"ABCD").unwrap();
            pwrite_at(&mut f, 10, b"XY").unwrap();
        }
        let mut f = std::fs::File::open(&path).unwrap();
        let mut buf = Vec::new();
        f.read_to_end(&mut buf).unwrap();
        assert_eq!(&buf[4..8], b"ABCD");
        assert_eq!(&buf[10..12], b"XY");
        // The rest should be zero (pre-allocated).
        for &b in &buf[0..4] {
            assert_eq!(b, 0);
        }
        std::fs::remove_file(&path).ok();
    }
}
