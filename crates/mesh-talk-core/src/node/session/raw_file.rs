//! Direct attachment transfer (MRF1).
//!
//! Offer, missing-chunk requests, indices and verified completion are Noise
//! frames. Only PlainTcp replaces each payload frame with a fixed-length
//! plaintext range on the same authenticated TCP connection.

use super::*;
use crate::file::AnyManifest;
use crate::file::crypto::{FileKey, chunk_hash, open_chunk_indexed};
use crate::file::manifest::TransferMode;
use sha2::Digest;
use std::io::{self, SeekFrom};

// ---------------------------------------------------------------------------
// Frame framing
// ---------------------------------------------------------------------------

const MAGIC: &[u8; 4] = b"MRF1";

/// Control frames stay within the Noise payload budget.
const FRAME_LIMIT: u64 = 60 * 1024;
const REQUEST_CHUNKS: usize = 256;
const LEGACY_REQUEST_CHUNKS: usize = 14_000;

pub(in crate::node) fn exchange_timeout(chunks: u32) -> std::time::Duration {
    // Allow time for backpressure, disk writes, and the final full-file scan.
    // The bounded bitmap lets the next attempt continue after this deadline.
    std::time::Duration::from_secs(30 + u64::from(chunks).div_ceil(200))
}

pub(in crate::node) struct Source {
    pub file: std::fs::File,
    #[cfg(windows)]
    pub cursor: tokio::sync::Mutex<()>,
    pub hashes: Vec<[u8; 32]>,
    pub revoked: std::sync::atomic::AtomicBool,
    pub _slot: tokio::sync::OwnedSemaphorePermit,
}

#[derive(Serialize, Deserialize)]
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

// ---------------------------------------------------------------------------
// Bitmap helpers
// ---------------------------------------------------------------------------

/// Returns true if chunk `index` has been recorded as received.
pub(in crate::node) fn bitmap_get(bitmap: &[u8], index: u32) -> bool {
    let byte = (index / 8) as usize;
    let bit = index % 8;
    bitmap.get(byte).is_some_and(|b| (b >> bit) & 1 == 1)
}

/// Marks chunk `index` as received.  Extends the bitmap vec if necessary.
pub(in crate::node) fn bitmap_set(bitmap: &mut Vec<u8>, index: u32) {
    let byte = (index / 8) as usize;
    let bit = index % 8;
    if bitmap.len() <= byte {
        bitmap.resize(byte + 1, 0);
    }
    bitmap[byte] |= 1 << bit;
}

/// Returns the list of chunk indices in `0..total` that are NOT yet set.
#[cfg(test)]
fn bitmap_missing(bitmap: &[u8], total: u32) -> Vec<u32> {
    (0..total).filter(|&i| !bitmap_get(bitmap, i)).collect()
}

/// Returns true when every chunk in `0..total` is marked received.
#[cfg(test)]
fn bitmap_complete(bitmap: &[u8], total: u32) -> bool {
    (0..total).all(|i| bitmap_get(bitmap, i))
}

// ---------------------------------------------------------------------------
// RawReceiveStore trait
// ---------------------------------------------------------------------------

/// Provides the receiver side with persistent state between sessions.
///
/// Implementors live in the `node` layer; this crate only defines the contract.
pub(in crate::node) trait RawReceiveStore: Send + Sync {
    /// Absolute path at which the reconstructed file should be written.
    /// Used for fallocate pre-allocation and chunk pwrite.
    fn target_path(&self, conv: ConversationId) -> std::path::PathBuf;

    /// Current receive-progress bitmap.  `None` means no prior progress;
    /// the receiver should request all chunks.
    fn bitmap(&self, conv: ConversationId) -> Option<Vec<u8>>;

    /// Persist an updated bitmap after one or more chunks have been written.
    fn save_bitmap(&self, conv: ConversationId, bitmap: &[u8]) -> io::Result<()>;

    /// Return the manifest for `conv` so chunk verification can be performed.
    fn manifest(&self, conv: ConversationId) -> Option<AnyManifest>;
    fn is_complete(&self, conv: ConversationId) -> bool;
    fn finalize(&self, conv: ConversationId) -> io::Result<()>;
}

// ---------------------------------------------------------------------------
// Outcome types
// ---------------------------------------------------------------------------

/// What the receiver observed at the end of a `receive()` call.
pub(in crate::node) enum ReceiveOutcome {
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
    mut authorized: impl FnMut() -> bool + Send,
) -> Result<bool, SessionError> {
    let total = manifest.chunk_count();
    let chunk_size = manifest
        .chunk_size()
        .ok_or(SessionError::ResourceUnavailable)?;
    let mode = manifest.transfer_mode();
    let revoked = || source.revoked.load(std::sync::atomic::Ordering::Acquire);
    if revoked() || mode.is_encrypted() || !authorized() {
        return Err(SessionError::UnexpectedMessage);
    }

    #[cfg(windows)]
    let _cursor = source
        .cursor
        .try_lock()
        .map_err(|_| SessionError::ResourceUnavailable)?;

    channel
        .send(&packet(&Frame::Offer {
            file_conv: manifest.file_conv(),
            total,
            chunk_size,
            mode,
        })?)
        .await?;

    let mut buffer = Vec::new();
    let mut next_index = 0;
    let mut requested = false;
    loop {
        let missing = match unpack(&channel.recv().await?)? {
            Frame::Request { missing }
                if if mode == TransferMode::PlainTcp {
                    !missing.is_empty() && missing.len() <= REQUEST_CHUNKS
                } else {
                    !requested
                } =>
            {
                missing
            }
            Frame::AlreadyComplete if !requested => return Ok(true),
            Frame::Done { file_hash } if requested && file_hash == manifest.checksum() => {
                return Ok(true);
            }
            Frame::Fallback => return Ok(false),
            _ => return Err(SessionError::UnexpectedMessage),
        };
        if !authorized() {
            return Err(SessionError::UnexpectedMessage);
        }
        requested = true;

        let legacy_all = 0..if missing.is_empty() { total } else { 0 };
        for index in legacy_all.chain(missing) {
            if revoked()
                || index < next_index
                || index >= total
                || (index.is_multiple_of(REQUEST_CHUNKS as u32) && !authorized())
            {
                return Err(SessionError::UnexpectedMessage);
            }
            next_index = index + 1;
            let (offset, len) = chunk_range(manifest, index, chunk_size);
            if mode == TransferMode::PlainTcp {
                let hash = *source
                    .hashes
                    .get(index as usize)
                    .ok_or(SessionError::ResourceUnavailable)?;
                channel
                    .send(&packet(&Frame::PlainChunk { index, hash })?)
                    .await?;
                if revoked() {
                    return Err(SessionError::UnexpectedMessage);
                }
                channel
                    .send_plain_file_chunk(&source.file, offset, len)
                    .await?;
            } else {
                buffer.resize(len, 0);
                crate::transport::net::read_file_at(&source.file, offset, &mut buffer)
                    .map_err(file_io)?;
                channel.send(&packet(&Frame::Chunk { index })?).await?;
                channel.send(&buffer).await?;
            }
        }
    }
}

fn chunk_range(manifest: &AnyManifest, index: u32, chunk_size: u32) -> (u64, usize) {
    let offset = u64::from(index) * u64::from(chunk_size);
    let len = (manifest.size() - offset).min(u64::from(chunk_size)) as usize;
    (offset, len)
}

const CHUNK_IDLE: std::time::Duration = std::time::Duration::from_secs(15);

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

fn file_io(error: io::Error) -> SessionError {
    SessionError::Transport(error.into())
}

pub(in crate::node) fn offer_conversation(bytes: &[u8]) -> Option<ConversationId> {
    match unpack(bytes).ok()? {
        Frame::Offer { file_conv, .. } => Some(file_conv),
        _ => None,
    }
}

pub(in crate::node) async fn receive_preluded(
    channel: &mut SecureChannel<tokio::net::TcpStream>,
    store: &dyn RawReceiveStore,
    expected_conv: ConversationId,
    offer: &[u8],
    mut authorized: impl FnMut() -> bool + Send,
    mut progress: impl FnMut() + Send,
) -> Result<ReceiveOutcome, SessionError> {
    let Frame::Offer {
        file_conv,
        total,
        chunk_size,
        mode,
    } = unpack(offer)?
    else {
        return Err(SessionError::UnexpectedMessage);
    };
    let manifest = store
        .manifest(expected_conv)
        .ok_or(SessionError::ResourceUnavailable)?;
    let expected_count = manifest
        .size()
        .div_ceil(u64::from(chunk_size.max(1)))
        .max(1);
    if file_conv != expected_conv
        || manifest.size() > crate::file::MAX_TRANSFER_BYTES
        || total != manifest.chunk_count()
        || u64::from(total) != expected_count
        || manifest.chunk_size() != Some(chunk_size)
        || chunk_size == 0
        || chunk_size as usize > crate::file::CHUNK_SIZE
        || mode != manifest.transfer_mode()
        || !authorized()
    {
        return Err(SessionError::UnexpectedMessage);
    }
    if store.is_complete(expected_conv) {
        store.finalize(expected_conv).map_err(file_io)?;
        channel.send(&packet(&Frame::AlreadyComplete)?).await?;
        return Ok(ReceiveOutcome::AlreadyComplete);
    }

    let target_path = store.target_path(expected_conv);
    let mut bitmap = store.bitmap(expected_conv).unwrap_or_default();
    let mut target = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(target_path)
        .map_err(file_io)?;
    if target.metadata().map_err(file_io)?.len() != manifest.size() {
        bitmap.clear();
        store.save_bitmap(expected_conv, &bitmap).map_err(file_io)?;
        if mode == TransferMode::PlainTcp {
            crate::transport::plain_file::ReceiveFile::resize(&target, manifest.size())
                .map_err(file_io)?;
        } else {
            target.set_len(manifest.size()).map_err(file_io)?;
        }
    }

    let mut direct = (mode == TransferMode::PlainTcp)
        .then(|| crate::transport::plain_file::ReceiveFile::new(manifest.size()))
        .transpose()
        .map_err(file_io)?;
    let mut received = 0;
    let mut next_index = 0;
    loop {
        let limit = if mode == TransferMode::PlainTcp {
            REQUEST_CHUNKS
        } else {
            LEGACY_REQUEST_CHUNKS + 1
        };
        let missing: Vec<_> = (next_index..total)
            .filter(|&index| !bitmap_get(&bitmap, index))
            .take(limit)
            .collect();
        if missing.is_empty() {
            break;
        }
        let legacy_all = mode != TransferMode::PlainTcp && missing.len() == limit;
        let indices = if legacy_all { 0..total } else { 0..0 };
        channel
            .send(&packet(&Frame::Request {
                missing: if legacy_all {
                    Vec::new()
                } else {
                    missing.clone()
                },
            })?)
            .await?;

        if !authorized() {
            return Err(SessionError::UnexpectedMessage);
        }
        for expected_index in indices.chain(missing.into_iter().filter(|_| !legacy_all)) {
            let (offset, len) = chunk_range(&manifest, expected_index, chunk_size);
            match unpack(&read_control(channel).await?)? {
                Frame::PlainChunk { index, hash }
                    if mode == TransferMode::PlainTcp && index == expected_index =>
                {
                    let receiver = direct.as_mut().ok_or(SessionError::UnexpectedMessage)?;
                    let bytes = tokio::time::timeout(
                        CHUNK_IDLE,
                        channel.read_plain_file_chunk(receiver, &target, offset, len),
                    )
                    .await
                    .map_err(timeout_error)??;
                    if chunk_hash(bytes) != hash {
                        return Err(SessionError::UnexpectedMessage);
                    }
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
                        return Err(SessionError::UnexpectedMessage);
                    }
                    pwrite_at(&mut target, offset, &plaintext).map_err(file_io)?;
                }
                Frame::Fallback => return Ok(ReceiveOutcome::Partial { received }),
                _ => return Err(SessionError::UnexpectedMessage),
            }
            bitmap_set(&mut bitmap, expected_index);
            next_index = expected_index + 1;
            received += 1;
            if mode != TransferMode::PlainTcp && received % REQUEST_CHUNKS as u32 == 0 {
                target.sync_data().map_err(file_io)?;
                store.save_bitmap(expected_conv, &bitmap).map_err(file_io)?;
                progress();
            }
        }
        if let Some(receiver) = &mut direct {
            receiver.flush().map_err(file_io)?;
        }
        target.sync_data().map_err(file_io)?;
        store.save_bitmap(expected_conv, &bitmap).map_err(file_io)?;
        progress();
    }

    let file_hash = if let Some(mut receiver) = direct {
        receiver.checksum(&target).await.map_err(file_io)?
    } else {
        // Legacy Raw retains the bounded read-based verification path.
        use tokio::io::{AsyncReadExt as _, AsyncSeekExt as _};
        let mut reader = tokio::fs::File::from_std(target.try_clone().map_err(file_io)?);
        reader.seek(SeekFrom::Start(0)).await.map_err(file_io)?;
        let mut hasher = sha2::Sha256::new();
        let mut buffer = vec![0; chunk_size as usize];
        loop {
            let count = reader.read(&mut buffer).await.map_err(file_io)?;
            if count == 0 {
                break;
            }
            hasher.update(&buffer[..count]);
        }
        hasher.finalize().into()
    };
    if file_hash != manifest.checksum() {
        store.save_bitmap(expected_conv, &[]).map_err(file_io)?;
        return Err(SessionError::UnexpectedMessage);
    }
    if !authorized() || !channel.io_admitted() {
        return Err(SessionError::UnexpectedMessage);
    }
    tokio::fs::File::from_std(target)
        .sync_data()
        .await
        .map_err(file_io)?;
    if !authorized() || !channel.io_admitted() {
        return Err(SessionError::UnexpectedMessage);
    }
    store.finalize(expected_conv).map_err(file_io)?;
    progress();
    let reply = if received == 0 {
        Frame::AlreadyComplete
    } else {
        Frame::Done { file_hash }
    };
    channel.send(&packet(&reply)?).await?;
    Ok(ReceiveOutcome::Complete { file_hash })
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    // -----------------------------------------------------------------------
    // bitmap_get
    // -----------------------------------------------------------------------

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
        assert!(bytes.starts_with(MAGIC));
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
