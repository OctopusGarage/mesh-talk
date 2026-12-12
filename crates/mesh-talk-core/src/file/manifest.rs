//! The file manifest: the plaintext announcement of a file (sealed by the node layer
//! with the conversation crypto). Carries the per-file key + the id of the per-file
//! conversation whose events are the chunk ciphertexts, plus integrity hashes.
//!
//! File announcements use these versioned formats:
//!
//! * **v1 [`FileManifest`]** — the original single-checksum, random-nonce format
//!   (positional bincode, no version field). Decode-only now: old peers / old history
//!   still parse; the large-file path no longer produces it.
//! * **v2 [`FileManifestV2`]** — magic+version framed (`MFM2`), adds `chunk_size`, a
//!   per-file nonce salt, and per-chunk SHA-256 hashes so chunks verify on arrival and
//!   resume independently.
//! * **v3 [`FileManifestV3`]** — adds the sender's media/attachment intent. Current
//!   senders use this format when its hash list fits a transport frame.
//! * **v4 [`FileManifestV4`]** — compact large-file format with indexed AEAD and a
//!   whole-file checksum. Omits the per-chunk hash list to fit a transport frame.
//! * **v5** — carries display width and height around an unmodified v3 or v4
//!   image manifest when the sending node has confirmed peer support.
//! * **v6 [`FileManifestV6`]** — wraps v3 or v4 and adds a [`TransferMode`] field.
//! * **v7** — adds the public identity that signed the plaintext range index.
//!   `Encrypted` (default) keeps the existing AES-256-GCM chunk path. `Raw` skips
//!   application-layer encryption so chunks transit as plaintext over the Noise
//!   channel, enabling true zero-copy delivery on the receiver side. Both modes
//!   share the chunk-addressed v2 transfer protocol (out-of-order, concurrent,
//!   multi-source, bitmap resume). Old peers that do not recognise MFM6 fall back
//!   to the event-log path via the inner v3/v4 manifest.
//!
//! [`decode_manifest`] sniffs the framing and returns whichever it can, failing
//! gracefully (no panic) on garbage or an unknown version.

use crate::eventlog::event::ConversationId;
use crate::file::crypto::{
    FileError, FileKey, chunk_hash, file_checksum, open_chunk, open_chunk_indexed,
};
use bincode::Options;
use serde::{Deserialize, Serialize};

/// Magic + version tag for the v2 manifest framing.
const MFM2_MAGIC: &[u8; 4] = b"MFM2";

/// The original (v1) file announcement. LEGACY: decoded for backward compat, not
/// produced by the large-file path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileManifest {
    pub name: String,
    pub size: u64,
    pub mime: String,
    pub checksum: [u8; 32],
    pub file_key: [u8; 32],
    pub file_conv: ConversationId,
    pub chunk_count: u32,
}

impl FileManifest {
    /// Serialize for an event payload (fixint, matching the codebase wire style).
    pub fn encode(&self) -> Vec<u8> {
        bincode::DefaultOptions::new()
            .with_fixint_encoding()
            .serialize(self)
            .expect("file manifest serializes")
    }

    /// Parse a v1 manifest, fail-closed (reject trailing bytes).
    ///
    /// This is a DESCRIPTIVE type. It is bincode (positional, no version field), so
    /// it cannot grow a field in place without shifting every following byte and
    /// breaking deployed peers — evolution is via a VERSION BUMP (see
    /// [`FileManifestV2`]), NOT by tolerating trailing bytes. Trailing bytes stay
    /// rejected purely to fail closed on corruption, not for forward-compat.
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        bincode::DefaultOptions::new()
            .with_fixint_encoding()
            .reject_trailing_bytes()
            .deserialize(bytes)
            .ok()
    }

    /// The per-file key as a [`FileKey`].
    pub fn key(&self) -> FileKey {
        FileKey::from_bytes(self.file_key)
    }
}

/// The v2 file announcement: chunked, per-chunk-hashed, deterministic-nonce.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileManifestV2 {
    pub name: String,
    pub size: u64,
    pub mime: String,
    /// Whole-file SHA-256 (end-to-end integrity after assembly).
    pub checksum: [u8; 32],
    /// Per-file AES-256-GCM key.
    pub file_key: [u8; 32],
    /// Per-file nonce salt; chunk `i`'s nonce is `file_nonce ‖ i` (see crypto.rs).
    pub file_nonce: [u8; 8],
    /// The per-file conversation holding the chunk events.
    pub file_conv: ConversationId,
    /// Plaintext bytes per chunk (the last chunk may be smaller).
    pub chunk_size: u32,
    /// Number of chunks (== events in `file_conv`); always >= 1.
    pub chunk_count: u32,
    /// SHA-256 of each chunk's PLAINTEXT, in order, for on-arrival verification.
    pub chunk_hashes: Vec<[u8; 32]>,
}

impl FileManifestV2 {
    /// Serialize with the `MFM2` magic+version frame.
    pub fn encode(&self) -> Vec<u8> {
        let body = bincode::DefaultOptions::new()
            .with_fixint_encoding()
            .serialize(self)
            .expect("file manifest v2 serializes");
        let mut out = Vec::with_capacity(MFM2_MAGIC.len() + body.len());
        out.extend_from_slice(MFM2_MAGIC);
        out.extend_from_slice(&body);
        out
    }

    /// Parse a `MFM2`-framed manifest, fail-closed (reject trailing bytes / wrong magic).
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        let body = bytes.strip_prefix(MFM2_MAGIC.as_slice())?;
        bincode::DefaultOptions::new()
            .with_fixint_encoding()
            .reject_trailing_bytes()
            .deserialize(body)
            .ok()
    }

    pub fn key(&self) -> FileKey {
        FileKey::from_bytes(self.file_key)
    }
}

/// Magic + version tag for the v3 manifest framing.
const MFM3_MAGIC: &[u8; 4] = b"MFM3";

/// The SENDER'S INTENT for a file, set by which button sent it — so media-vs-attachment
/// follows the interaction, not the file extension (a `.mov` sent via the attach button is
/// a `File`, not `Media`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FileKind {
    /// Sent via the photo/video button: inline preview + persisted to the chat-media store.
    Media,
    /// Sent via the attach button: a generic attachment that lands in the "received files"
    /// tray (whatever its format).
    File,
}

/// The v3 file announcement: v2 PLUS the sender's `kind`. Embeds [`FileManifestV2`] so all
/// its fields + integrity guarantees carry over unchanged; only the intent is added.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileManifestV3 {
    /// Display dimensions obtained during staging or from the negotiated MFM5 header.
    /// The positional v3 and v4 encodings omit this field.
    #[serde(skip)]
    pub image_dimensions: Option<[u32; 2]>,
    pub v2: FileManifestV2,
    pub kind: FileKind,
}

impl FileManifestV3 {
    /// Serialize with the `MFM3` magic+version frame.
    pub fn encode(&self) -> Vec<u8> {
        let body = bincode::DefaultOptions::new()
            .with_fixint_encoding()
            .serialize(self)
            .expect("file manifest v3 serializes");
        let mut out = Vec::with_capacity(MFM3_MAGIC.len() + body.len());
        out.extend_from_slice(MFM3_MAGIC);
        out.extend_from_slice(&body);
        out
    }

    /// Parse an `MFM3`-framed manifest, fail-closed (reject trailing bytes / wrong magic).
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        let body = bytes.strip_prefix(MFM3_MAGIC.as_slice())?;
        bincode::DefaultOptions::new()
            .with_fixint_encoding()
            .reject_trailing_bytes()
            .deserialize(body)
            .ok()
    }

    pub fn key(&self) -> FileKey {
        self.v2.key()
    }
}

/// Compact large-file announcement. Indexed AEAD authenticates each chunk; the
/// whole-file checksum is checked before saving. Small files retain MFM3 hashes so
/// deployed clients can continue receiving them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileManifestV4 {
    pub v3: FileManifestV3,
}

impl FileManifestV4 {
    pub fn encode(&self) -> Vec<u8> {
        let body = bincode::DefaultOptions::new()
            .with_fixint_encoding()
            .serialize(self)
            .expect("file manifest v4 serializes");
        let mut out = Vec::with_capacity(4 + body.len());
        out.extend_from_slice(b"MFM4");
        out.extend_from_slice(&body);
        out
    }

    pub fn decode(bytes: &[u8]) -> Option<Self> {
        let body = bytes.strip_prefix(b"MFM4")?;
        let decoded: Self = bincode::DefaultOptions::new()
            .with_fixint_encoding()
            .reject_trailing_bytes()
            .deserialize(body)
            .ok()?;
        decoded.v3.v2.chunk_hashes.is_empty().then_some(decoded)
    }
}

/// Selects the attachment payload protection and direct wire format.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum TransferMode {
    /// AES-256-GCM chunk encryption (default). Relay nodes and local storage
    /// never see plaintext content.
    #[default]
    Encrypted,
    /// Legacy direct mode. Noise protects the payload on the wire.
    Raw,
    /// Direct-only, opt-in plaintext payload. Noise protects the control frames.
    /// Any observer on the network path can read the file contents.
    PlainTcp,
}

impl TransferMode {
    pub fn is_encrypted(self) -> bool {
        matches!(self, Self::Encrypted)
    }
}

/// V6 manifest: wraps a v3 or v4 manifest and adds [`TransferMode`].
///
/// Mode wrappers require peer support for their declared version. Unknown
/// modes never fall back to an unnegotiated plaintext transfer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileManifestV6 {
    /// The inner manifest (v3 or v4). Serialized as the raw MFM3/MFM4 bytes so
    /// old peers can decode the inner manifest directly when given those bytes.
    pub inner: Vec<u8>,
    /// Transfer mode negotiated by the sender.
    pub mode: TransferMode,
}

impl FileManifestV6 {
    pub fn encode(&self) -> Vec<u8> {
        self.encode_with_magic(b"MFM6")
    }

    /// MFM7 PlainTcp requires independently author-signed digest pages.
    pub(crate) fn encode_verified_ranges(&self, author: &[u8; 32]) -> Vec<u8> {
        debug_assert_eq!(self.mode, TransferMode::PlainTcp);
        let mut encoded = b"MFM7".to_vec();
        encoded.extend_from_slice(author);
        self.encode_body(&mut encoded);
        encoded
    }

    fn encode_with_magic(&self, magic: &[u8; 4]) -> Vec<u8> {
        let mut encoded = magic.to_vec();
        self.encode_body(&mut encoded);
        encoded
    }

    fn encode_body(&self, encoded: &mut Vec<u8>) {
        bincode::DefaultOptions::new()
            .with_fixint_encoding()
            .serialize_into(encoded, self)
            .expect("file manifest mode wrapper serializes");
    }

    pub fn decode(bytes: &[u8]) -> Option<Self> {
        decode_mode_manifest(bytes.strip_prefix(b"MFM6")?)
    }

    /// Decode and return the inner manifest.
    pub fn inner_manifest(&self) -> Option<AnyManifest> {
        decode_manifest(&self.inner)
    }
}

fn decode_mode_manifest(body: &[u8]) -> Option<FileManifestV6> {
    let decoded: FileManifestV6 = bincode::DefaultOptions::new()
        .with_fixint_encoding()
        .reject_trailing_bytes()
        .deserialize(body)
        .ok()?;
    // inner must be a valid v3 or v4 manifest
    if !decoded.inner.starts_with(b"MFM3") && !decoded.inner.starts_with(b"MFM4") {
        return None;
    }
    Some(decoded)
}

/// A decoded manifest of any version. The node layer matches on this so v1/v2 history
/// still opens while new files use v3 (which carries the sender's intent).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AnyManifest {
    V1(FileManifest),
    V2(FileManifestV2),
    V3(FileManifestV3),
    V4(FileManifestV4),
    /// Mode wrapper around a v3/v4 manifest, with or without signed ranges.
    V6 {
        inner: Box<AnyManifest>,
        mode: TransferMode,
        range_author: Option<[u8; 32]>,
        layout: Option<Box<super::snapshot_layout::SnapshotLayout>>,
    },
    Protected {
        protection: crate::protection::MessageProtection,
        inner: Box<AnyManifest>,
    },
}

pub(crate) fn encode_image_frame(legacy: Vec<u8>, dimensions: Option<[u32; 2]>) -> Vec<u8> {
    let Some([width, height]) = dimensions else {
        return legacy;
    };
    let mut bytes = Vec::with_capacity(legacy.len() + 12);
    bytes.extend_from_slice(b"MFM5");
    bytes.extend_from_slice(&width.to_le_bytes());
    bytes.extend_from_slice(&height.to_le_bytes());
    bytes.extend_from_slice(&legacy);
    bytes
}

/// MFM5 carries a bounded display-size hint ahead of an ordinary media manifest.
pub(crate) fn split_image_frame(bytes: &[u8]) -> Option<(Option<[u32; 2]>, &[u8])> {
    let Some(body) = bytes.strip_prefix(b"MFM5") else {
        return Some((None, bytes));
    };
    let (header, manifest) = body.split_at_checked(8)?;
    let width = u32::from_le_bytes(header[..4].try_into().ok()?);
    let height = u32::from_le_bytes(header[4..].try_into().ok()?);
    if width == 0
        || height == 0
        || u64::from(width) * u64::from(height) > 16_777_216
        || !(manifest.starts_with(b"MFM3") || manifest.starts_with(b"MFM4"))
    {
        return None;
    }
    Some((Some([width, height]), manifest))
}

/// Only the exact inner manifest and original expiry can be published as a
/// compatibility projection of an already signed MFM5 preparation.
pub(crate) fn legacy_image_projection(framed: &[u8]) -> Option<Vec<u8>> {
    let (deadline, body) = crate::expiry::split(framed)?;
    let (Some(_), legacy) = split_image_frame(body)? else {
        return None;
    };
    Some(crate::expiry::wrap(legacy, deadline))
}

pub(crate) fn matches_image_projection(prepared: &[u8], published: &[u8]) -> bool {
    prepared == published || legacy_image_projection(prepared).as_deref() == Some(published)
}

/// Decode a manifest of either version, sniffing the `MFM2` magic. Fails gracefully
/// (returns `None`) on garbage rather than panicking — old single-blob formats that
/// don't parse simply don't interoperate.
pub fn decode_manifest(bytes: &[u8]) -> Option<AnyManifest> {
    let (_, bytes) = crate::expiry::split(bytes)?;
    if let Some(rest) = bytes.strip_prefix(b"MFP1") {
        let (protection, body): (crate::protection::MessageProtection, Vec<u8>) =
            bincode::DefaultOptions::new()
                .with_fixint_encoding()
                .with_limit(bytes.len() as u64)
                .reject_trailing_bytes()
                .deserialize(rest)
                .ok()?;
        if body.starts_with(b"MFP") || body.starts_with(b"MTEX") {
            return None;
        }
        let inner = decode_manifest(&body)?;
        if inner.kind() != Some(FileKind::Media) || !inner.mime().starts_with("image/") {
            return None;
        }
        return Some(AnyManifest::Protected {
            protection,
            inner: Box::new(inner),
        });
    }
    if bytes.starts_with(b"MFP") {
        return None;
    }
    if bytes.starts_with(b"MFM8") {
        return super::snapshot_layout::decode_card(bytes);
    }
    if let Some(body) = bytes.strip_prefix(b"MFM7") {
        let (author, body) = body.split_first_chunk::<32>()?;
        let manifest = decode_mode_manifest(body)?;
        if manifest.mode != TransferMode::PlainTcp {
            return None;
        }
        return Some(AnyManifest::V6 {
            inner: Box::new(manifest.inner_manifest()?),
            mode: manifest.mode,
            range_author: Some(*author),
            layout: None,
        });
    }
    if let Some(manifest) = FileManifestV6::decode(bytes) {
        return Some(AnyManifest::V6 {
            inner: Box::new(manifest.inner_manifest()?),
            mode: manifest.mode,
            range_author: None,
            layout: None,
        });
    }
    let (dimensions, bytes) = split_image_frame(bytes)?;
    if let Some(mut v4) = FileManifestV4::decode(bytes) {
        v4.v3.image_dimensions = dimensions;
        return Some(AnyManifest::V4(v4));
    }
    if let Some(mut v3) = FileManifestV3::decode(bytes) {
        v3.image_dimensions = dimensions;
        return Some(AnyManifest::V3(v3));
    }
    if let Some(v2) = FileManifestV2::decode(bytes) {
        return Some(AnyManifest::V2(v2));
    }
    FileManifest::decode(bytes).map(AnyManifest::V1)
}

/// Versioned protected image envelope; ordinary manifests keep their deployed bytes.
pub(crate) fn protect_image_manifest(
    bytes: Vec<u8>,
    protection: crate::protection::MessageProtection,
) -> Vec<u8> {
    let mut out = b"MFP1".to_vec();
    out.extend(
        bincode::DefaultOptions::new()
            .with_fixint_encoding()
            .serialize(&(protection, bytes))
            .expect("protected manifest serializes"),
    );
    out
}

impl AnyManifest {
    pub(crate) fn snapshot_layout(&self) -> Option<&super::snapshot_layout::SnapshotLayout> {
        match self {
            Self::V6 { layout, .. } => layout.as_deref(),
            _ => None,
        }
    }
    pub(crate) fn within_transfer_limit(&self) -> bool {
        let limit = if self.uses_verified_ranges() {
            super::snapshot_layout::MAX_SNAPSHOT_BYTES
        } else {
            super::MAX_TRANSFER_BYTES
        };
        self.size() <= limit
    }

    pub fn original_size(&self) -> u64 {
        self.snapshot_layout()
            .map_or_else(|| self.size(), |layout| layout.size)
    }
    pub fn original_checksum(&self) -> [u8; 32] {
        self.snapshot_layout()
            .map_or_else(|| self.checksum(), |layout| layout.checksum)
    }

    pub fn image_dimensions(&self) -> Option<[u32; 2]> {
        match self {
            Self::V3(m) => m.image_dimensions,
            Self::V4(m) => m.v3.image_dimensions,
            Self::V6 { inner, .. } => inner.image_dimensions(),
            _ => None,
        }
    }

    pub fn protection(&self) -> Option<crate::protection::MessageProtection> {
        match self {
            Self::Protected { protection, .. } => Some(*protection),
            _ => None,
        }
    }

    pub fn unprotected(&self) -> &Self {
        match self {
            Self::Protected { inner, .. } => inner,
            Self::V6 { inner, .. } => inner.unprotected(),
            _ => self,
        }
    }

    /// The transfer mode declared by this manifest. `Encrypted` for all pre-v6 manifests.
    pub fn transfer_mode(&self) -> TransferMode {
        match self {
            Self::V6 { mode, .. } => *mode,
            _ => TransferMode::Encrypted,
        }
    }

    pub(crate) fn uses_verified_ranges(&self) -> bool {
        self.range_author().is_some()
    }

    pub(crate) fn range_author(&self) -> Option<[u8; 32]> {
        match self {
            Self::V6 { range_author, .. } => *range_author,
            _ => None,
        }
    }

    pub(crate) fn chunk_size_limit(&self) -> usize {
        if self.uses_verified_ranges() {
            super::verified_ranges::MAX_CHUNK_BYTES
        } else {
            super::CHUNK_SIZE
        }
    }

    /// Per-chunk plaintext SHA-256 hashes, if present. Required for Raw mode
    /// verification; available on v2/v3 inner manifests, absent on v4.
    pub fn chunk_hashes(&self) -> Option<&[[u8; 32]]> {
        match self {
            Self::V2(m) => Some(&m.chunk_hashes),
            Self::V3(m) => Some(&m.v2.chunk_hashes),
            Self::V6 { inner, .. } => inner.chunk_hashes(),
            Self::Protected { inner, .. } => inner.chunk_hashes(),
            _ => None,
        }
    }

    /// Return the chunk size in bytes, if declared by the manifest.
    pub fn chunk_size(&self) -> Option<u32> {
        match self {
            Self::V2(m) => Some(m.chunk_size),
            Self::V3(m) => Some(m.v2.chunk_size),
            Self::V4(m) => Some(m.v3.v2.chunk_size),
            Self::V6 { inner, .. } => inner.chunk_size(),
            Self::Protected { inner, .. } => inner.chunk_size(),
            Self::V1(_) => None,
        }
    }

    pub fn name(&self) -> &str {
        match self {
            AnyManifest::Protected { inner, .. } => inner.name(),
            AnyManifest::V6 { inner, .. } => inner.name(),
            AnyManifest::V1(m) => &m.name,
            AnyManifest::V2(m) => &m.name,
            AnyManifest::V3(m) => &m.v2.name,
            AnyManifest::V4(m) => &m.v3.v2.name,
        }
    }
    pub fn size(&self) -> u64 {
        match self {
            AnyManifest::Protected { inner, .. } => inner.size(),
            AnyManifest::V6 { inner, .. } => inner.size(),
            AnyManifest::V1(m) => m.size,
            AnyManifest::V2(m) => m.size,
            AnyManifest::V3(m) => m.v2.size,
            AnyManifest::V4(m) => m.v3.v2.size,
        }
    }
    pub fn mime(&self) -> &str {
        match self {
            AnyManifest::Protected { inner, .. } => inner.mime(),
            AnyManifest::V6 { inner, .. } => inner.mime(),
            AnyManifest::V1(m) => &m.mime,
            AnyManifest::V2(m) => &m.mime,
            AnyManifest::V3(m) => &m.v2.mime,
            AnyManifest::V4(m) => &m.v3.v2.mime,
        }
    }
    pub fn file_conv(&self) -> ConversationId {
        match self {
            AnyManifest::Protected { inner, .. } => inner.file_conv(),
            AnyManifest::V6 { inner, .. } => inner.file_conv(),
            AnyManifest::V1(m) => m.file_conv,
            AnyManifest::V2(m) => m.file_conv,
            AnyManifest::V3(m) => m.v2.file_conv,
            AnyManifest::V4(m) => m.v3.v2.file_conv,
        }
    }
    pub fn chunk_count(&self) -> u32 {
        match self {
            AnyManifest::Protected { inner, .. } => inner.chunk_count(),
            AnyManifest::V6 { inner, .. } => inner.chunk_count(),
            AnyManifest::V1(m) => m.chunk_count,
            AnyManifest::V2(m) => m.chunk_count,
            AnyManifest::V3(m) => m.v2.chunk_count,
            AnyManifest::V4(m) => m.v3.v2.chunk_count,
        }
    }
    pub fn checksum(&self) -> [u8; 32] {
        match self {
            AnyManifest::Protected { inner, .. } => inner.checksum(),
            AnyManifest::V6 { inner, .. } => inner.checksum(),
            AnyManifest::V1(m) => m.checksum,
            AnyManifest::V2(m) => m.checksum,
            AnyManifest::V3(m) => m.v2.checksum,
            AnyManifest::V4(m) => m.v3.v2.checksum,
        }
    }
    /// The sender's intent, if the manifest carries it (v3+). `None` for legacy v1/v2
    /// manifests — callers fall back to a filename heuristic for those.
    pub fn kind(&self) -> Option<FileKind> {
        match self {
            AnyManifest::Protected { inner, .. } => inner.kind(),
            AnyManifest::V6 { inner, .. } => inner.kind(),
            AnyManifest::V1(_) | AnyManifest::V2(_) => None,
            AnyManifest::V3(m) => Some(m.kind),
            AnyManifest::V4(m) => Some(m.v3.kind),
        }
    }
}

/// Open a single chunk (`index` into `file_conv`) against whichever manifest version,
/// verifying the v2 per-chunk hash. Returns the plaintext. Used by the streaming
/// assembler so it never buffers the whole file.
pub fn open_chunk_for(
    manifest: &AnyManifest,
    index: u32,
    ciphertext: &[u8],
) -> Result<Vec<u8>, FileError> {
    match manifest {
        AnyManifest::Protected { inner, .. } => open_chunk_for(inner, index, ciphertext),
        AnyManifest::V6 { inner, mode, .. } => {
            if mode.is_encrypted() {
                open_chunk_for(inner, index, ciphertext)
            } else {
                // Raw mode: ciphertext IS the plaintext. Verify against chunk_hashes.
                verify_raw_chunk(inner, index, ciphertext)?;
                Ok(ciphertext.to_vec())
            }
        }
        AnyManifest::V1(m) => open_chunk(&m.key(), ciphertext),
        AnyManifest::V2(m) => open_chunk_v2(m, index, ciphertext),
        AnyManifest::V3(m) => open_chunk_v2(&m.v2, index, ciphertext),
        AnyManifest::V4(m) => {
            let v2 = &m.v3.v2;
            if index >= v2.chunk_count {
                return Err(FileError::Malformed("chunk index exceeds manifest".into()));
            }
            let plaintext = open_chunk_indexed(&v2.key(), &v2.file_nonce, index, ciphertext)?;
            let offset = u64::from(index) * u64::from(v2.chunk_size);
            let expected = v2
                .size
                .checked_sub(offset)
                .ok_or_else(|| FileError::Malformed("chunk index exceeds file size".into()))?
                .min(u64::from(v2.chunk_size));
            if plaintext.len() as u64 != expected {
                return Err(FileError::Malformed(
                    "chunk length differs from manifest".into(),
                ));
            }
            Ok(plaintext)
        }
    }
}

/// Verify a raw (unencrypted) chunk against the per-chunk hash in the inner manifest.
fn verify_raw_chunk(manifest: &AnyManifest, index: u32, data: &[u8]) -> Result<(), FileError> {
    // Extract chunk_hashes from the inner v2/v3 manifest.
    let hashes = match manifest {
        AnyManifest::V2(m) => &m.chunk_hashes,
        AnyManifest::V3(m) => &m.v2.chunk_hashes,
        // V4 omits per-chunk hashes; raw mode requires V3 inner manifest.
        _ => {
            return Err(FileError::Malformed(
                "raw mode requires v3 inner manifest with chunk hashes".into(),
            ));
        }
    };
    let expected = hashes
        .get(index as usize)
        .ok_or(FileError::ChunkHashMismatch(index))?;
    if &chunk_hash(data) != expected {
        return Err(FileError::ChunkHashMismatch(index));
    }
    Ok(())
}

/// Open + verify a v2-style chunk (shared by the v2 and v3 manifest paths).
fn open_chunk_v2(m: &FileManifestV2, index: u32, ciphertext: &[u8]) -> Result<Vec<u8>, FileError> {
    let plaintext = open_chunk_indexed(&m.key(), &m.file_nonce, index, ciphertext)?;
    let expected = m
        .chunk_hashes
        .get(index as usize)
        .ok_or(FileError::ChunkHashMismatch(index))?;
    if &chunk_hash(&plaintext) != expected {
        return Err(FileError::ChunkHashMismatch(index));
    }
    Ok(plaintext)
}

/// Decrypt `chunks` (the per-file conversation's chunk ciphertexts, in order),
/// concatenate, and verify the whole-file SHA-256. LEGACY in-memory path retained for
/// v1; the v2 path streams via [`open_chunk_for`] instead of buffering.
pub fn reassemble_and_verify(
    manifest: &FileManifest,
    chunks: &[Vec<u8>],
) -> Result<Vec<u8>, FileError> {
    let key = manifest.key();
    // Pre-size from the chunks we actually hold, NOT the manifest's attacker-controlled `size`
    // u64 (which could request a huge allocation). Each chunk decrypts to <= CHUNK_SIZE.
    let cap = chunks.len().saturating_mul(crate::file::crypto::CHUNK_SIZE);
    let mut out: Vec<u8> = Vec::with_capacity(cap);
    for chunk in chunks {
        out.extend_from_slice(&open_chunk(&key, chunk)?);
    }
    if file_checksum(&out) != manifest.checksum {
        return Err(FileError::ChecksumMismatch);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::file::crypto::{
        CHUNK_SIZE, FileKey, chunk_count_for, generate_file_nonce, seal_chunk, seal_chunk_indexed,
        split_chunks,
    };
    use rand_core::OsRng;
    use rand_core::RngCore;

    fn random_conv() -> ConversationId {
        let mut id = [0u8; 32];
        OsRng.fill_bytes(&mut id);
        ConversationId::new(id)
    }

    fn seal_file_v1(data: &[u8]) -> (FileManifest, Vec<Vec<u8>>) {
        let key = FileKey::generate();
        let chunks: Vec<Vec<u8>> = split_chunks(data)
            .iter()
            .map(|c| seal_chunk(&key, c).unwrap())
            .collect();
        let manifest = FileManifest {
            name: "report.pdf".into(),
            size: data.len() as u64,
            mime: "application/pdf".into(),
            checksum: file_checksum(data),
            file_key: *key.as_bytes(),
            file_conv: random_conv(),
            chunk_count: chunks.len() as u32,
        };
        (manifest, chunks)
    }

    fn seal_file_v2(data: &[u8]) -> (FileManifestV2, Vec<Vec<u8>>) {
        let key = FileKey::generate();
        let file_nonce = generate_file_nonce();
        let plain_chunks = split_chunks(data);
        let chunk_hashes: Vec<[u8; 32]> = plain_chunks.iter().map(|c| chunk_hash(c)).collect();
        let chunks: Vec<Vec<u8>> = plain_chunks
            .iter()
            .enumerate()
            .map(|(i, c)| seal_chunk_indexed(&key, &file_nonce, i as u32, c).unwrap())
            .collect();
        let manifest = FileManifestV2 {
            name: "report.pdf".into(),
            size: data.len() as u64,
            mime: "application/pdf".into(),
            checksum: file_checksum(data),
            file_key: *key.as_bytes(),
            file_nonce,
            file_conv: random_conv(),
            chunk_size: CHUNK_SIZE as u32,
            chunk_count: chunks.len() as u32,
            chunk_hashes,
        };
        (manifest, chunks)
    }

    #[test]
    fn verified_range_manifest_binds_an_author_and_preserves_legacy_mode_decode() {
        let (mut v2, _) = seal_file_v2(b"file body");
        v2.chunk_hashes.clear();
        let v6 = FileManifestV6 {
            inner: FileManifestV4 {
                v3: FileManifestV3 {
                    image_dimensions: None,
                    v2,
                    kind: FileKind::File,
                },
            }
            .encode(),
            mode: TransferMode::PlainTcp,
        };
        let legacy = decode_manifest(&v6.encode()).unwrap();
        let verified = decode_manifest(&v6.encode_verified_ranges(&[42; 32])).unwrap();
        assert_eq!(legacy.transfer_mode(), verified.transfer_mode());
        assert_eq!(legacy.file_conv(), verified.file_conv());
        assert_eq!(legacy.range_author(), None);
        assert_eq!(verified.range_author(), Some([42; 32]));
    }

    #[test]
    fn compact_manifest_opens_indexed_chunks_and_rejects_wrong_lengths() {
        let data = vec![42u8; CHUNK_SIZE + 17];
        let (mut v2, chunks) = seal_file_v2(&data);
        v2.chunk_hashes.clear();
        let compact = FileManifestV4 {
            v3: FileManifestV3 {
                image_dimensions: None,
                v2,
                kind: FileKind::File,
            },
        };
        let bytes = compact.encode();
        assert!(bytes.starts_with(b"MFM4"));
        let decoded = decode_manifest(&bytes).unwrap();
        assert_eq!(decoded, AnyManifest::V4(compact.clone()));
        let opened = chunks
            .iter()
            .enumerate()
            .flat_map(|(index, chunk)| open_chunk_for(&decoded, index as u32, chunk).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(file_checksum(&opened), compact.v3.v2.checksum);
        assert_eq!(opened, data);
        assert!(open_chunk_for(&decoded, 2, &chunks[0]).is_err());

        let mut wrong_size = compact;
        wrong_size.v3.v2.size += 1;
        assert!(open_chunk_for(&AnyManifest::V4(wrong_size), 1, &chunks[1]).is_err());

        let mut fake_compact = decoded;
        if let AnyManifest::V4(ref mut manifest) = fake_compact {
            manifest.v3.v2.chunk_hashes.push([0; 32]);
            assert!(FileManifestV4::decode(&manifest.encode()).is_none());
        }
    }

    #[test]
    fn manifest_encodes_to_golden_bytes() {
        // Pins the v1 FileManifest wire layout (fixint bincode). A field reorder or
        // type change breaks interop with already-deployed peers — fail loudly here.
        let m = FileManifest {
            name: "f.txt".into(),
            size: 5,
            mime: "text/plain".into(),
            checksum: [1u8; 32],
            file_key: [2u8; 32],
            file_conv: ConversationId::new([3u8; 32]),
            chunk_count: 1,
        };
        let golden = "0500000000000000662e747874\
0500000000000000\
0a00000000000000746578742f706c61696e\
0101010101010101010101010101010101010101010101010101010101010101\
0202020202020202020202020202020202020202020202020202020202020202\
0303030303030303030303030303030303030303030303030303030303030303\
01000000";
        assert_eq!(hex::encode(m.encode()), golden);
        assert_eq!(FileManifest::decode(&m.encode()), Some(m));
    }

    #[test]
    fn v2_manifest_round_trips_and_rejects_trailing() {
        let (m, _) = seal_file_v2(b"hello");
        let bytes = m.encode();
        assert_eq!(&bytes[..4], MFM2_MAGIC);
        assert_eq!(FileManifestV2::decode(&bytes), Some(m.clone()));
        let mut junk = bytes;
        junk.push(0xAB);
        assert_eq!(FileManifestV2::decode(&junk), None);
    }

    #[test]
    fn expiring_manifest_can_be_decoded_without_losing_its_deadline_frame() {
        let (manifest, _) = seal_file_v2(b"secret");
        let wire = crate::expiry::wrap(&manifest.encode(), Some(1_700_000_300_000));
        assert_eq!(decode_manifest(&wire), Some(AnyManifest::V2(manifest)));
    }

    #[test]
    fn decode_manifest_sniffs_version() {
        let (v1, _) = seal_file_v1(b"old");
        let (v2, _) = seal_file_v2(b"new");
        assert!(matches!(
            decode_manifest(&v1.encode()),
            Some(AnyManifest::V1(_))
        ));
        assert!(matches!(
            decode_manifest(&v2.encode()),
            Some(AnyManifest::V2(_))
        ));
        // Garbage fails gracefully (no panic).
        assert!(decode_manifest(b"not a manifest at all").is_none());
        assert!(decode_manifest(&[]).is_none());
    }

    #[test]
    fn image_frame_distinguishes_negotiated_media_from_legacy_and_malformed_headers() {
        let (mut v2, _) = seal_file_v2(b"media");
        v2.mime = "image/png".into();
        let legacy = FileManifestV3 {
            image_dimensions: None,
            v2,
            kind: FileKind::Media,
        }
        .encode();
        assert_eq!(encode_image_frame(legacy.clone(), None), legacy);
        assert_eq!(decode_manifest(&legacy).unwrap().image_dimensions(), None);
        let framed = encode_image_frame(legacy.clone(), Some([1600, 200]));
        assert!(FileManifestV3::decode(&framed).is_none());
        let expiring = crate::expiry::wrap(&framed, Some(123));
        assert_eq!(
            decode_manifest(&expiring).unwrap().image_dimensions(),
            Some([1600, 200])
        );
        assert_eq!(
            decode_manifest(&expiring).unwrap().file_conv(),
            decode_manifest(&legacy).unwrap().file_conv()
        );
        let legacy_deadline = crate::expiry::wrap(&legacy, Some(123));
        assert!(matches_image_projection(&expiring, &legacy_deadline));
        assert!(!matches_image_projection(&expiring, &legacy));
        assert!(!matches_image_projection(&legacy, &framed));
        let mut tampered = legacy_deadline.clone();
        *tampered.last_mut().unwrap() ^= 1;
        assert!(!matches_image_projection(&expiring, &tampered));
        for invalid in [[0, 1], [4097, 4096], [u32::MAX, u32::MAX]] {
            assert!(decode_manifest(&encode_image_frame(legacy.clone(), Some(invalid))).is_none());
        }
        assert!(decode_manifest(&framed[..11]).is_none());
        assert!(decode_manifest(&encode_image_frame(framed, Some([1, 2]))).is_none());
    }

    #[test]
    fn v3_manifest_round_trips_and_carries_kind() {
        let (v2, _) = seal_file_v2(b"clip");
        let media = FileManifestV3 {
            image_dimensions: None,
            v2: v2.clone(),
            kind: FileKind::Media,
        };
        let bytes = media.encode();
        assert_eq!(&bytes[..4], MFM3_MAGIC);
        assert_eq!(FileManifestV3::decode(&bytes), Some(media.clone()));
        // decode_manifest sniffs V3 (not mistaken for V2) and exposes the intent.
        let any = decode_manifest(&bytes).unwrap();
        assert!(matches!(any, AnyManifest::V3(_)));
        assert_eq!(any.kind(), Some(FileKind::Media));
        // The File variant survives too; legacy v1/v2 report no kind.
        let attach = FileManifestV3 {
            image_dimensions: None,
            v2,
            kind: FileKind::File,
        };
        assert_eq!(
            decode_manifest(&attach.encode()).unwrap().kind(),
            Some(FileKind::File)
        );
        assert_eq!(
            decode_manifest(&seal_file_v2(b"x").0.encode())
                .unwrap()
                .kind(),
            None
        );
        // Trailing junk is rejected.
        let mut junk = bytes;
        junk.push(0x00);
        assert_eq!(FileManifestV3::decode(&junk), None);
    }

    #[test]
    fn v2_streams_a_multi_chunk_file_and_verifies_each_chunk() {
        let data = vec![42u8; CHUNK_SIZE * 2 + 17];
        let (m, chunks) = seal_file_v2(&data);
        assert_eq!(m.chunk_count, chunk_count_for(data.len() as u64));
        assert_eq!(m.chunk_count, 3);
        let any = AnyManifest::V2(m);
        // Stream chunk-by-chunk (the assembler's per-chunk path) and rebuild.
        let mut out = Vec::new();
        for (i, ct) in chunks.iter().enumerate() {
            out.extend_from_slice(&open_chunk_for(&any, i as u32, ct).unwrap());
        }
        assert_eq!(out, data);
        assert_eq!(
            file_checksum(&out),
            match &any {
                AnyManifest::V2(m) => m.checksum,
                _ => unreachable!(),
            }
        );
    }

    #[test]
    fn v2_one_chunk_and_empty_boundary() {
        for data in [vec![], vec![9u8; 1], vec![9u8; CHUNK_SIZE]] {
            let (m, chunks) = seal_file_v2(&data);
            assert_eq!(m.chunk_count, 1);
            let any = AnyManifest::V2(m);
            let out = open_chunk_for(&any, 0, &chunks[0]).unwrap();
            assert_eq!(out, data);
        }
    }

    #[test]
    fn v2_exact_two_chunk_boundary() {
        let data = vec![3u8; CHUNK_SIZE * 2];
        let (m, _) = seal_file_v2(&data);
        assert_eq!(m.chunk_count, 2);
    }

    #[test]
    fn v2_tampered_chunk_fails_per_chunk_hash_or_aead() {
        let (m, mut chunks) = seal_file_v2(b"important data");
        chunks[0][0] ^= 0xFF;
        let any = AnyManifest::V2(m);
        // AEAD catches it (or, if it somehow opened, the per-chunk hash would).
        assert!(open_chunk_for(&any, 0, &chunks[0]).is_err());
    }

    #[test]
    fn v2_chunk_at_wrong_index_is_rejected() {
        // A chunk delivered/decrypted at the wrong index fails: nonce mismatch (AEAD)
        // and/or per-chunk hash mismatch. This is what makes a specific chunk
        // independently verifiable for resume.
        let data = {
            let mut d = vec![0u8; CHUNK_SIZE];
            d.resize(2 * CHUNK_SIZE, 1u8);
            d
        };
        let (m, chunks) = seal_file_v2(&data);
        let any = AnyManifest::V2(m);
        // chunk 1's ciphertext opened as index 0 → wrong nonce → fails.
        assert!(open_chunk_for(&any, 0, &chunks[1]).is_err());
    }

    #[test]
    fn v2_missing_hash_entry_is_rejected() {
        let (mut m, chunks) = seal_file_v2(b"data");
        m.chunk_hashes.clear(); // attacker drops the hash list
        let any = AnyManifest::V2(m);
        assert!(matches!(
            open_chunk_for(&any, 0, &chunks[0]),
            Err(FileError::ChunkHashMismatch(0))
        ));
    }

    // ---- v1 legacy reassembly (unchanged behaviour) ----

    #[test]
    fn v1_reassembles_a_multi_chunk_file_and_verifies() {
        let data = vec![42u8; CHUNK_SIZE * 2 + 17];
        let (m, chunks) = seal_file_v1(&data);
        assert_eq!(m.chunk_count, 3);
        assert_eq!(reassemble_and_verify(&m, &chunks).unwrap(), data);
    }

    #[test]
    fn v1_empty_file_reassembles() {
        let (m, chunks) = seal_file_v1(b"");
        assert_eq!(m.chunk_count, 1);
        assert_eq!(
            reassemble_and_verify(&m, &chunks).unwrap(),
            Vec::<u8>::new()
        );
    }

    #[test]
    fn v1_tampered_chunk_fails_reassembly() {
        let (m, mut chunks) = seal_file_v1(b"important data");
        let last = chunks[0].len() - 1;
        chunks[0][last] ^= 0xFF;
        assert!(reassemble_and_verify(&m, &chunks).is_err());
    }

    #[test]
    fn v1_wrong_checksum_is_rejected() {
        let (mut m, chunks) = seal_file_v1(b"important data");
        m.checksum[0] ^= 0xFF;
        assert!(matches!(
            reassemble_and_verify(&m, &chunks),
            Err(FileError::ChecksumMismatch)
        ));
    }

    #[test]
    fn v1_reordered_chunks_are_rejected() {
        let mut data = vec![0u8; CHUNK_SIZE];
        data.resize(2 * CHUNK_SIZE, 1u8);
        data.resize(2 * CHUNK_SIZE + 5, 2u8);
        let (m, chunks) = seal_file_v1(&data);
        let reordered = vec![chunks[1].clone(), chunks[0].clone(), chunks[2].clone()];
        assert!(matches!(
            reassemble_and_verify(&m, &reordered),
            Err(FileError::ChecksumMismatch)
        ));
    }

    #[test]
    fn v1_missing_chunk_is_rejected() {
        let mut data = vec![0u8; CHUNK_SIZE];
        data.resize(2 * CHUNK_SIZE, 1u8);
        data.resize(2 * CHUNK_SIZE + 5, 2u8);
        let (m, chunks) = seal_file_v1(&data);
        let short = vec![chunks[0].clone(), chunks[1].clone()];
        assert!(matches!(
            reassemble_and_verify(&m, &short),
            Err(FileError::ChecksumMismatch)
        ));
    }

    #[test]
    fn v1_wrong_file_key_fails_to_open() {
        let (mut m, chunks) = seal_file_v1(b"important data");
        m.file_key[0] ^= 0xFF;
        assert!(matches!(
            reassemble_and_verify(&m, &chunks),
            Err(FileError::Decrypt)
        ));
    }
}
