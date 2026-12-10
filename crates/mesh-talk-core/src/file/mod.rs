//! File sharing (files-over-event-log): a per-file key + chunked AES-256-GCM
//! (`crypto`) and the `FileManifest` data model (`manifest`). Pure — the node layer
//! carries chunks as events and seals the manifest with the conversation crypto.

/// Maximum ordinary attachment, including a directory's encoded tar stream.
pub(crate) const MAX_TRANSFER_BYTES: u64 = 64 * 1024 * 1024 * 1024;

pub mod crypto;
pub(crate) mod directory;
pub mod manifest;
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
