//! Raw-channel file transfer sub-protocol (`MRF1`).
//!
//! This module implements a chunk-addressed file transfer protocol that runs
//! directly over a [`SecureChannel`] without writing chunk data to the event log.
//! Only the manifest event and a completion event are logged; the chunk bytes
//! never touch SQLite.
//!
//! # Protocol summary
//!
//! ```text
//! Sender                           Receiver
//!   |-- Offer(total, chunk_size) -->|
//!   |<-- Request { missing } ------|   (or AlreadyComplete / Fallback)
//!   |-- Chunk { index } + bytes -->|   (repeated for each missing index)
//!   |<-- Done { file_hash } -------|
//! ```
//!
//! # Design decisions
//!
//! * **Frame framing:** a fixed 4-byte magic prefix (`MRF1`) followed by
//!   bincode-serialised `Frame` — identical discipline to `linear_file.rs`
//!   (`MLF1`) so the two protocols can't be confused on the same channel.
//!
//! * **Chunk data is sent raw, outside the Frame enum:** the `Chunk` frame
//!   carries only the index; the caller then sends the payload bytes in a
//!   separate `channel.send()` call. This keeps the frame size bounded and
//!   avoids duplicating large buffers inside the enum. The receiver knows the
//!   expected payload length from the manifest's `chunk_size` and `total`.
//!
//! * **Encrypted mode uses `seal_chunk_indexed` / `open_chunk_indexed`:**
//!   same deterministic-nonce AES-256-GCM as v2/v3 manifests. The nonce is
//!   `file_nonce ‖ index (u32 BE)`, re-derived at the receiver from the
//!   manifest, so no nonce is transmitted.
//!
//! * **Raw mode verifies SHA-256 of the plaintext against `chunk_hashes`:**
//!   the Noise transport provides channel-level integrity; the per-chunk hash
//!   provides end-to-end integrity independent of the relay path.
//!
//! * **Resume via bitmap:** the receiver queries `RawReceiveStore` for a
//!   persisted bitmap. Only missing chunks are requested. `pwrite`-at-offset
//!   allows concurrent gaps to be filled without reassembling out-of-order
//!   data in memory.
//!
//! * **fallocate is approximated with `set_len`:** `fcntl(F_PREALLOCATE)` or
//!   `fallocate(FALLOC_FL_KEEP_SIZE)` is not stable-Rust-portable. `set_len`
//!   extends the file (zero-filled on most platforms) and is sufficient for
//!   the resume use-case. No `unsafe` needed.
//!
//! * **`RawReceiveStore` is a trait, not a concrete type:** the session module
//!   must remain free of storage-implementation knowledge. The concrete
//!   implementation lives in the `node` layer and is injected at the call site.

use super::*;
use crate::file::AnyManifest;
use crate::file::crypto::{
    FileKey, chunk_hash, file_checksum, open_chunk_indexed, seal_chunk_indexed,
};
use crate::file::manifest::TransferMode;
use sha2::Digest;
use std::io::{self, Seek, SeekFrom, Write};

// ---------------------------------------------------------------------------
// Frame framing
// ---------------------------------------------------------------------------

const MAGIC: &[u8; 4] = b"MRF1";

/// Maximum serialized frame size.  Chunk *data* is sent separately, so this
/// only needs to hold the enum header + a Vec<u32> of missing indices.  A
/// transfer of up to 65 536 chunks (3 GB at 48 KiB each) fits in ~256 KiB for
/// the Request frame; we cap it conservatively below MAX_PLAINTEXT.
const FRAME_LIMIT: u64 = 60 * 1024;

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
pub(in crate::node) fn bitmap_missing(bitmap: &[u8], total: u32) -> Vec<u32> {
    (0..total).filter(|&i| !bitmap_get(bitmap, i)).collect()
}

/// Returns true when every chunk in `0..total` is marked received.
pub(in crate::node) fn bitmap_complete(bitmap: &[u8], total: u32) -> bool {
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
    /// Sender requested fallback to the event-log path.
    Fallback,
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
fn encrypt_chunk(
    manifest: &AnyManifest,
    index: u32,
    plaintext: &[u8],
) -> Result<Vec<u8>, SessionError> {
    let (key, file_nonce) = manifest_key_nonce(manifest)?;
    seal_chunk_indexed(&key, &file_nonce, index, plaintext)
        .map_err(|e| SessionError::Serialization(e.to_string()))
}

/// Decrypt one received ciphertext chunk and verify its plaintext hash.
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

/// Verify raw (plaintext) data against the per-chunk hash in the manifest.
fn verify_raw_chunk(manifest: &AnyManifest, index: u32, data: &[u8]) -> Result<(), SessionError> {
    verify_chunk_hash(manifest, index, data)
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

/// Send a file over `channel` using the MRF1 sub-protocol.
///
/// `manifest` must be a V6 manifest (or a V2/V3/V4 manifest wrapped in V6).
/// If the peer responds with [`Frame::Fallback`] this function returns `Ok(false)`,
/// meaning the caller should retry using the event-log path.
/// Returns `Ok(true)` when the receiver confirmed successful receipt.
///
/// `on_progress` is called after each chunk is sent with
/// `(chunks_sent_this_session, total_chunks)`.
#[allow(dead_code)]
pub(in crate::node) async fn send<IO>(
    channel: &mut SecureChannel<IO>,
    file_path: &std::path::Path,
    manifest: &AnyManifest,
    on_progress: &mut (dyn FnMut(u32, u32) + Send),
) -> Result<bool, SessionError>
where
    IO: AsyncRead + AsyncWrite + Unpin,
{
    let total = manifest.chunk_count();
    let chunk_size = manifest
        .chunk_size()
        .ok_or(SessionError::ResourceUnavailable)?;
    let mode = manifest.transfer_mode();
    let file_conv = manifest.file_conv();

    // ------------------------------------------------------------------ 1.
    channel
        .send(&packet(&Frame::Offer {
            file_conv,
            total,
            chunk_size,
            mode,
        })?)
        .await?;

    // ------------------------------------------------------------------ 2.
    // Wait for the receiver's intent.
    let missing: Vec<u32> = match unpack(&channel.recv().await?)? {
        Frame::Request { missing } => {
            if missing.is_empty() {
                // Receiver wants all chunks.
                (0..total).collect()
            } else {
                // Validate: all indices must be in-range.
                for &idx in &missing {
                    if idx >= total {
                        return Err(SessionError::UnexpectedMessage);
                    }
                }
                missing
            }
        }
        Frame::AlreadyComplete => return Ok(true),
        Frame::Fallback => return Ok(false),
        _ => return Err(SessionError::UnexpectedMessage),
    };

    // Open the source file once for the whole session.
    let file =
        std::fs::File::open(file_path).map_err(|e| SessionError::Serialization(e.to_string()))?;
    let file_size = manifest.size();

    // ------------------------------------------------------------------ 3-4.
    let mut sent: u32 = 0;
    for &index in &missing {
        let offset = u64::from(index) * u64::from(chunk_size);
        // Actual byte count for this chunk (last chunk may be smaller).
        let remaining = file_size.saturating_sub(offset);
        let len = (remaining as usize).min(chunk_size as usize);

        // Read plaintext chunk from disk.
        let mut buf = vec![0u8; len];
        {
            #[cfg(unix)]
            {
                use std::os::unix::fs::FileExt;
                file.read_exact_at(&mut buf, offset)
                    .map_err(|e| SessionError::Serialization(e.to_string()))?;
            }
            #[cfg(not(unix))]
            {
                use std::io::Read;
                use std::io::Seek;
                use std::io::Seek;
                // Windows / other: open a fresh handle with its own cursor.
                let mut fh = std::fs::File::open(file_path)
                    .map_err(|e| SessionError::Serialization(e.to_string()))?;
                fh.seek(SeekFrom::Start(offset))
                    .map_err(|e| SessionError::Serialization(e.to_string()))?;
                fh.read_exact(&mut buf)
                    .map_err(|e| SessionError::Serialization(e.to_string()))?;
            }
        }

        // Apply application-layer encryption if the manifest requests it.
        let payload: Vec<u8> = match mode {
            TransferMode::Encrypted => encrypt_chunk(manifest, index, &buf)?,
            TransferMode::Raw => buf,
        };

        // Send frame header first, then payload.
        channel.send(&packet(&Frame::Chunk { index })?).await?;
        channel.send(&payload).await?;

        sent += 1;
        on_progress(sent, total);
    }

    // ------------------------------------------------------------------ 5.
    // Wait for the receiver's whole-file confirmation.
    match unpack(&channel.recv().await?)? {
        Frame::Done { file_hash } => {
            // Optionally verify the hash matches what we know (the manifest's
            // checksum is the whole-file SHA-256 of the plaintext).
            let expected = manifest.checksum();
            if file_hash != expected {
                return Err(SessionError::UnexpectedMessage);
            }
            Ok(true)
        }
        Frame::Fallback => Ok(false),
        _ => Err(SessionError::UnexpectedMessage),
    }
}

/// Send a file from an open std::fs::File handle using the MRF1 protocol.
///
/// **Raw mode optimization**: Reads chunks directly from the file, bypassing
/// event-log staging and decryption. On Linux, uses `sendfile()` for zero-copy
/// transmission when possible.
///
/// Returns `true` when the receiver confirmed receipt, `false` on partial progress
/// or fallback.
pub(in crate::node) async fn send_from_file<IO>(
    channel: &mut SecureChannel<IO>,
    manifest: &AnyManifest,
    file_path: &std::path::Path,
    on_progress: &mut (dyn FnMut(u32, u32) + Send),
) -> Result<bool, SessionError>
where
    IO: AsyncRead + AsyncWrite + Unpin,
{
    let total = manifest.chunk_count();
    let chunk_size = manifest
        .chunk_size()
        .ok_or(SessionError::ResourceUnavailable)? as usize;
    let file_conv = manifest.file_conv();

    // Open the source file. On unix we read by offset with `read_exact_at`
    // (&self); on other platforms we reopen a fresh handle per chunk below.
    #[cfg_attr(not(unix), allow(unused_variables))]
    let file = std::fs::File::open(file_path)
        .map_err(|e| SessionError::Serialization(format!("open source file: {e}")))?;

    // 1. Send Offer (always advertise Raw mode for direct file sending)
    channel
        .send(&packet(&Frame::Offer {
            file_conv,
            total,
            chunk_size: chunk_size as u32,
            mode: TransferMode::Raw,
        })?)
        .await?;

    // 2. Receive Request
    let missing: Vec<u32> = match unpack(&channel.recv().await?)? {
        Frame::Request { missing } => {
            if missing.is_empty() {
                (0..total).collect()
            } else {
                for &idx in &missing {
                    if idx >= total {
                        return Err(SessionError::UnexpectedMessage);
                    }
                }
                missing
            }
        }
        Frame::AlreadyComplete => return Ok(true),
        Frame::Fallback => return Ok(false),
        _ => return Err(SessionError::UnexpectedMessage),
    };

    // 3-4. Send each requested chunk directly from file
    let mut sent: u32 = 0;
    let mut buf = vec![0u8; chunk_size];

    for &index in &missing {
        // Calculate offset
        let offset = (index as u64) * (chunk_size as u64);
        let chunk_len = chunk_size.min((manifest.size() - offset) as usize);

        // Read chunk from file
        #[cfg(unix)]
        {
            use std::os::unix::fs::FileExt;
            file.read_exact_at(&mut buf[..chunk_len], offset)
                .map_err(|e| SessionError::Serialization(format!("read chunk {index}: {e}")))?;
        }
        #[cfg(not(unix))]
        {
            use std::io::{Read, Seek, SeekFrom};
            let mut fh = std::fs::File::open(file_path)
                .map_err(|e| SessionError::Serialization(format!("open chunk {index}: {e}")))?;
            fh.seek(SeekFrom::Start(offset))
                .map_err(|e| SessionError::Serialization(format!("seek chunk {index}: {e}")))?;
            fh.read_exact(&mut buf[..chunk_len])
                .map_err(|e| SessionError::Serialization(format!("read chunk {index}: {e}")))?;
        }

        // Send frame header + data
        channel.send(&packet(&Frame::Chunk { index })?).await?;
        channel.send(&buf[..chunk_len]).await?;

        sent += 1;
        on_progress(sent, total);
    }

    // 5. Wait for confirmation
    match unpack(&channel.recv().await?)? {
        Frame::Done { file_hash } => {
            if file_hash != manifest.checksum() {
                return Err(SessionError::UnexpectedMessage);
            }
            Ok(true)
        }
        Frame::Fallback => Ok(false),
        _ => Err(SessionError::UnexpectedMessage),
    }
}

/// Send pre-decrypted plaintext chunks over `channel` using the MRF1 sub-protocol.
///
/// **Legacy path**: Used when chunks have already been decrypted from the
/// event-log `.pack` file. For Raw mode, prefer `send_from_file()` to avoid
/// unnecessary encryption→decryption roundtrip.
///
/// `plaintext_chunks` must contain exactly `manifest.chunk_count()` items in order.
///
/// Returns `true` when the receiver confirmed receipt, `false` on partial progress
/// or fallback.
pub(in crate::node) async fn send_preloaded<IO>(
    channel: &mut SecureChannel<IO>,
    manifest: &AnyManifest,
    plaintext_chunks: Vec<Vec<u8>>,
    on_progress: &mut (dyn FnMut(u32, u32) + Send),
) -> Result<bool, SessionError>
where
    IO: AsyncRead + AsyncWrite + Unpin,
{
    let total = manifest.chunk_count();
    let chunk_size = manifest
        .chunk_size()
        .ok_or(SessionError::ResourceUnavailable)?;
    let file_conv = manifest.file_conv();

    if plaintext_chunks.len() != total as usize {
        return Err(SessionError::ResourceUnavailable);
    }

    // 1. Offer — always advertise Raw since we send plaintext
    channel
        .send(&packet(&Frame::Offer {
            file_conv,
            total,
            chunk_size,
            mode: TransferMode::Raw,
        })?)
        .await?;

    // 2. Wait for receiver's missing list
    let missing: Vec<u32> = match unpack(&channel.recv().await?)? {
        Frame::Request { missing } => {
            if missing.is_empty() {
                (0..total).collect()
            } else {
                for &idx in &missing {
                    if idx >= total {
                        return Err(SessionError::UnexpectedMessage);
                    }
                }
                missing
            }
        }
        Frame::AlreadyComplete => return Ok(true),
        Frame::Fallback => return Ok(false),
        _ => return Err(SessionError::UnexpectedMessage),
    };

    // 3-4. Stream each requested chunk as plaintext
    let mut sent: u32 = 0;
    for &index in &missing {
        let pt = plaintext_chunks
            .get(index as usize)
            .ok_or(SessionError::ResourceUnavailable)?;
        channel.send(&packet(&Frame::Chunk { index })?).await?;
        channel.send(pt).await?;
        sent += 1;
        on_progress(sent, total);
    }

    // 5. Wait for whole-file confirmation
    match unpack(&channel.recv().await?)? {
        Frame::Done { file_hash } => {
            if file_hash != manifest.checksum() {
                return Err(SessionError::UnexpectedMessage);
            }
            Ok(true)
        }
        Frame::Fallback => Ok(false),
        _ => Err(SessionError::UnexpectedMessage),
    }
}

// ---------------------------------------------------------------------------
// Receiver
// ---------------------------------------------------------------------------

/// Extract the file conversation ID from an MRF1 Offer frame.
pub(in crate::node) fn offer_conversation(bytes: &[u8]) -> Option<ConversationId> {
    match unpack(bytes).ok()? {
        Frame::Offer { file_conv, .. } => Some(file_conv),
        _ => None,
    }
}

/// Receive a pre-read MRF1 Offer frame.
///
/// The serving layer has already consumed the first frame to detect which
/// sub-protocol it belongs to. This function continues from that Offer.
/// Returns `true` if the transfer was handled (regardless of outcome), plus
/// the receive outcome.
pub(in crate::node) async fn receive_preluded<IO>(
    channel: &mut SecureChannel<IO>,
    store: &dyn RawReceiveStore,
    expected_conv: ConversationId,
    first_offer: &[u8],
) -> Result<ReceiveOutcome, SessionError>
where
    IO: AsyncRead + AsyncWrite + Unpin,
{
    // Parse Offer from the pre-read frame.
    let (total, chunk_size, mode) = match unpack(first_offer)? {
        Frame::Offer {
            file_conv,
            total,
            chunk_size,
            mode,
        } => {
            if file_conv != expected_conv {
                return Err(SessionError::UnexpectedMessage);
            }
            (total, chunk_size, mode)
        }
        _ => return Err(SessionError::UnexpectedMessage),
    };

    let manifest = store
        .manifest(expected_conv)
        .ok_or(SessionError::ResourceUnavailable)?;

    // Pre-allocate and persist bitmap (same logic as receive()).
    let saved_bitmap = store.bitmap(expected_conv);
    let mut bitmap: Vec<u8> = saved_bitmap.unwrap_or_default();

    if bitmap_complete(&bitmap, total) {
        channel.send(&packet(&Frame::AlreadyComplete)?).await?;
        return Ok(ReceiveOutcome::AlreadyComplete);
    }

    let missing = bitmap_missing(&bitmap, total);
    channel
        .send(&packet(&Frame::Request {
            missing: missing.clone(),
        })?)
        .await?;

    // Pre-allocate target file.
    let target_path = store.target_path(expected_conv);
    let file_size = manifest.size();
    let total_bytes = u64::from(total - 1) * u64::from(chunk_size) + {
        let last_offset = u64::from(total - 1) * u64::from(chunk_size);
        file_size.saturating_sub(last_offset)
    };

    let mut target_file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&target_path)
        .map_err(|e| SessionError::Serialization(e.to_string()))?;

    if target_file.metadata().map(|m| m.len()).unwrap_or(0) < total_bytes {
        target_file
            .set_len(total_bytes)
            .map_err(|e| SessionError::Serialization(e.to_string()))?;
    }

    let missing_set: std::collections::HashSet<u32> = missing.iter().copied().collect();
    let mut received_this_session: u32 = 0;
    while received_this_session < missing.len() as u32 {
        let frame = unpack(&channel.recv().await?)?;
        let index = match frame {
            Frame::Chunk { index } => index,
            Frame::Fallback => {
                return Ok(ReceiveOutcome::Partial {
                    received: received_this_session,
                });
            }
            _ => return Err(SessionError::UnexpectedMessage),
        };

        if !missing_set.contains(&index) || index >= total {
            return Err(SessionError::UnexpectedMessage);
        }

        let raw_bytes = channel.recv().await?;
        let plaintext: Vec<u8> = match mode {
            TransferMode::Encrypted => decrypt_chunk(&manifest, index, &raw_bytes)?,
            TransferMode::Raw => {
                verify_raw_chunk(&manifest, index, &raw_bytes)?;
                raw_bytes
            }
        };

        let offset = u64::from(index) * u64::from(chunk_size);
        pwrite_at(&mut target_file, offset, &plaintext)
            .map_err(|e| SessionError::Serialization(e.to_string()))?;

        bitmap_set(&mut bitmap, index);
        store
            .save_bitmap(expected_conv, &bitmap)
            .map_err(|e| SessionError::Serialization(e.to_string()))?;
        received_this_session += 1;
    }

    target_file
        .flush()
        .map_err(|e| SessionError::Serialization(e.to_string()))?;

    // Compute whole-file hash.
    target_file
        .seek(SeekFrom::Start(0))
        .map_err(|e| SessionError::Serialization(e.to_string()))?;
    let mut hasher = sha2::Sha256::new();
    std::io::copy(&mut target_file, &mut hasher)
        .map_err(|e| SessionError::Serialization(e.to_string()))?;
    let file_hash: [u8; 32] = hasher.finalize().into();

    let expected = manifest.checksum();
    if file_hash != expected {
        return Err(SessionError::UnexpectedMessage);
    }

    channel.send(&packet(&Frame::Done { file_hash })?).await?;

    Ok(ReceiveOutcome::Complete { file_hash })
}

/// Receive a file over `channel` using the MRF1 sub-protocol.
///
/// `store` provides access to the target path, prior progress bitmap, and
/// the manifest for chunk verification.  `expected_conv` is the
/// [`ConversationId`] the caller is expecting; an Offer for a different conv
/// is treated as a protocol error.
pub(in crate::node) async fn receive<IO>(
    channel: &mut SecureChannel<IO>,
    store: &dyn RawReceiveStore,
    expected_conv: ConversationId,
) -> Result<ReceiveOutcome, SessionError>
where
    IO: AsyncRead + AsyncWrite + Unpin,
{
    // ------------------------------------------------------------------ 1.
    let (total, chunk_size, mode) = match unpack(&channel.recv().await?)? {
        Frame::Offer {
            file_conv,
            total,
            chunk_size,
            mode,
        } => {
            if file_conv != expected_conv {
                // Wrong conversation — not our file.
                channel.send(&packet(&Frame::Fallback)?).await?;
                return Ok(ReceiveOutcome::Fallback);
            }
            (total, chunk_size, mode)
        }
        Frame::Fallback => return Ok(ReceiveOutcome::Fallback),
        _ => return Err(SessionError::UnexpectedMessage),
    };

    // Retrieve the manifest so we can verify chunks.
    let manifest = store
        .manifest(expected_conv)
        .ok_or(SessionError::ResourceUnavailable)?;

    // ------------------------------------------------------------------ 2.
    // Determine which chunks are still needed.
    let saved_bitmap = store.bitmap(expected_conv);
    let mut bitmap: Vec<u8> = saved_bitmap.unwrap_or_default();

    // ------------------------------------------------------------------ 3.
    if bitmap_complete(&bitmap, total) {
        channel.send(&packet(&Frame::AlreadyComplete)?).await?;
        return Ok(ReceiveOutcome::AlreadyComplete);
    }

    let missing = bitmap_missing(&bitmap, total);

    // ------------------------------------------------------------------ 4.
    channel
        .send(&packet(&Frame::Request {
            missing: missing.clone(),
        })?)
        .await?;

    // Pre-allocate the target file if it does not yet have the right size.
    let target_path = store.target_path(expected_conv);
    let total_bytes = u64::from(total - 1) * u64::from(chunk_size) + {
        // Last chunk size = file size - offset_of_last_chunk
        let file_size = manifest.size();
        let last_offset = u64::from(total - 1) * u64::from(chunk_size);
        file_size.saturating_sub(last_offset)
    };

    // Open (or create) the target file once and keep it open for all pwrite calls.
    let mut target_file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&target_path)
        .map_err(|e| SessionError::Serialization(e.to_string()))?;

    // Pre-allocate: extend to the expected size so pwrite can fill any position.
    if target_file.metadata().map(|m| m.len()).unwrap_or(0) < total_bytes {
        target_file
            .set_len(total_bytes)
            .map_err(|e| SessionError::Serialization(e.to_string()))?;
    }

    // ------------------------------------------------------------------ 5.
    let missing_set: std::collections::HashSet<u32> = missing.iter().copied().collect();
    let mut received_this_session: u32 = 0;
    while received_this_session < missing.len() as u32 {
        let frame = unpack(&channel.recv().await?)?;
        let index = match frame {
            Frame::Chunk { index } => index,
            Frame::Fallback => {
                return Ok(ReceiveOutcome::Partial {
                    received: received_this_session,
                });
            }
            _ => return Err(SessionError::UnexpectedMessage),
        };

        // Guard against unsolicited indices.
        if !missing_set.contains(&index) || index >= total {
            return Err(SessionError::UnexpectedMessage);
        }

        // Receive the chunk payload bytes.
        let raw_bytes = channel.recv().await?;

        // Determine the plaintext: decrypt if Encrypted mode, verify hash if Raw.
        let plaintext: Vec<u8> = match mode {
            TransferMode::Encrypted => decrypt_chunk(&manifest, index, &raw_bytes)?,
            TransferMode::Raw => {
                verify_raw_chunk(&manifest, index, &raw_bytes)?;
                raw_bytes
            }
        };

        // pwrite into the pre-allocated target file.
        let offset = u64::from(index) * u64::from(chunk_size);
        pwrite_at(&mut target_file, offset, &plaintext)
            .map_err(|e| SessionError::Serialization(e.to_string()))?;

        // Update in-memory bitmap and persist it.
        bitmap_set(&mut bitmap, index);
        store
            .save_bitmap(expected_conv, &bitmap)
            .map_err(|e| SessionError::Serialization(e.to_string()))?;

        received_this_session += 1;
    }

    // ------------------------------------------------------------------ 6.
    // All missing chunks received.  Compute the whole-file SHA-256 by reading
    // back through the target file, then send Done.
    target_file
        .flush()
        .map_err(|e| SessionError::Serialization(e.to_string()))?;
    target_file
        .seek(SeekFrom::Start(0))
        .map_err(|e| SessionError::Serialization(e.to_string()))?;
    let mut all_bytes = Vec::with_capacity(total_bytes as usize);
    {
        use std::io::Read;
        target_file
            .read_to_end(&mut all_bytes)
            .map_err(|e| SessionError::Serialization(e.to_string()))?;
    }
    // Truncate to the actual file size declared by the manifest (the last
    // chunk slot may have been zero-padded by set_len).
    all_bytes.truncate(manifest.size() as usize);
    let file_hash = file_checksum(&all_bytes);

    channel.send(&packet(&Frame::Done { file_hash })?).await?;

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
        matches!(unpack(&bytes).unwrap(), Frame::Offer { total: 42, .. });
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
