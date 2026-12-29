//! File sharing (files-over-event-log): a per-file key + chunked AES-256-GCM
//! (`crypto`) and the `FileManifest` data model (`manifest`). Pure — the node layer
//! carries chunks as events and seals the manifest with the conversation crypto.

/// Maximum ordinary attachment, including a directory's encoded tar stream.
// MRF1 advertises the whole availability bitmap in one control frame.
// Reserve 1 KiB for framing and the extra chunks of a padded snapshot.
pub(crate) const RANGE_FRAME_BYTES: u64 = 60 * 1024;
pub(crate) const MAX_TRANSFER_BYTES: u64 =
    (RANGE_FRAME_BYTES - 1024) * 8 * verified_ranges::MAX_CHUNK_BYTES as u64;

pub mod crypto;
pub(crate) mod directory;
pub mod manifest;
pub mod snapshot_layout;
pub mod sticker;
pub(crate) mod verified_ranges;

pub use crypto::{
    CHUNK_SIZE, FileError, FileKey, chunk_count_for, chunk_hash, file_checksum,
    generate_file_nonce, open_chunk, open_chunk_indexed, seal_chunk, seal_chunk_indexed,
    split_chunks,
};
pub use manifest::{
    AnyManifest, FileKind, FileManifest, FileManifestV2, FileManifestV3, FileManifestV4,
    FileManifestV6, TransferMode, decode_manifest, open_chunk_for, reassemble_and_verify,
};

/// Grow or shrink a request batch toward one second of verified receive work.
pub(crate) fn next_receive_window(
    current: usize,
    ceiling: usize,
    elapsed: std::time::Duration,
) -> usize {
    receive_window_for(current, ceiling, elapsed, std::time::Duration::from_secs(1))
}

/// Bound each change to a factor of two, including after a cold start.
pub(crate) fn receive_window_for(
    current: usize,
    ceiling: usize,
    elapsed: std::time::Duration,
    target: std::time::Duration,
) -> usize {
    let predicted = current as u128 * target.as_micros() / elapsed.as_micros().max(1);
    predicted.clamp(
        (current / 2).max(1) as u128,
        (current * 2).min(ceiling) as u128,
    ) as usize
}
