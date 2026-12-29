//! File transfer: chunked send (DM/account/channel) and save, streamed to/from disk
//! so staging does not buffer the whole file. Files become an MFM3 or compact MFM4 manifest
//! plus one chunk event per `CHUNK_SIZE` piece in a dedicated per-file conversation;
//! the chunk events ride the normal bounded sync, which already re-requests only the
//! events a peer is missing — so transfer RESUMES across reconnects for free.

mod channel_receive;
mod image_frame;
pub(in crate::node) use channel_receive::ChannelFileTurn;
pub(in crate::node) use image_frame::{
    IMAGE_FRAME_PROBE, IMAGE_FRAME_SUPPORTED, ImageFrameCapabilities,
};
pub(in crate::node) mod chunks;
mod export;
mod receipts;
mod reception;
pub(in crate::node) use chunks::ChunkChain;

use super::node::MAX_FILE_SIZE;
use super::*;

pub(in crate::node) fn same_file_transfer(
    left: &crate::file::AnyManifest,
    right: &crate::file::AnyManifest,
) -> bool {
    file_transfer_fingerprint(left)
        .zip(file_transfer_fingerprint(right))
        .is_some_and(|(left, right)| left == right)
}

/// The existing transfer-binding rule ignores presentation names and MIME but
/// preserves the manifest version, protection and immutable transfer fields.
/// The indexed file owner uses this same rule for its persisted fingerprint.
pub(in crate::node) fn file_transfer_fingerprint(
    manifest: &crate::file::AnyManifest,
) -> Option<[u8; 32]> {
    use crate::file::AnyManifest;
    fn v1(mut manifest: crate::file::FileManifest) -> Vec<u8> {
        manifest.name.clear();
        manifest.mime.clear();
        manifest.encode()
    }
    fn v2(mut manifest: crate::file::FileManifestV2) -> Vec<u8> {
        manifest.name.clear();
        manifest.mime.clear();
        manifest.encode()
    }
    let (version, body) = match manifest.unprotected() {
        AnyManifest::V1(manifest) => (1, v1(manifest.clone())),
        AnyManifest::V2(manifest) => (2, v2(manifest.clone())),
        AnyManifest::V3(manifest) => (3, v2(manifest.v2.clone())),
        AnyManifest::V4(manifest) => (4, v2(manifest.v3.v2.clone())),
        AnyManifest::V6 { inner, .. } => match inner.as_ref() {
            AnyManifest::V3(manifest) => (3, v2(manifest.v2.clone())),
            AnyManifest::V4(manifest) => (4, v2(manifest.v3.v2.clone())),
            _ => return None,
        },
        AnyManifest::Protected { .. } => return None,
    };
    let protection = match manifest.protection() {
        None => 0,
        Some(MessageProtection::Click) => 1,
        Some(MessageProtection::Authenticate) => 2,
    };
    let mut hash = Sha256::new();
    hash.update(b"mesh-talk/file-transfer-binding/v1\0");
    hash.update([version, protection]);
    hash.update(body);
    if manifest.transfer_mode() == crate::file::TransferMode::PlainTcp {
        hash.update(b"plain-tcp");
        if let Some(author) = manifest.range_author() {
            hash.update(b"author-verified-ranges");
            hash.update(author);
        }
    }
    if let Some(layout) = manifest.snapshot_layout() {
        hash.update(b"MFM8");
        hash.update(bincode::serialize(layout).ok()?);
    }
    Some(hash.finalize().into())
}
use crate::eventlog::LogError;
use crate::eventlog::event::{Author, ConversationId, EventId, EventKind};
use crate::file::{
    AnyManifest, CHUNK_SIZE, FileKey, FileKind, FileManifestV2, FileManifestV3, FileManifestV4,
    chunk_count_for, chunk_hash, file_checksum, generate_file_nonce, open_chunk_for,
    seal_chunk_indexed,
};
use crate::node::conversation::dm_conversation_id;
use sha2::{Digest, Sha256};
use std::io::{BufReader, Read, Write};
use std::path::Path;
use std::sync::Arc;

pub(in crate::node) struct StagedRaw {
    pub(in crate::node) snapshot: tempfile::NamedTempFile,
    pub(in crate::node) layout: Option<crate::file::snapshot_layout::SnapshotLayout>,
}

// Allow for signed event headers and indexes in both receive and relay estimates.
pub(super) fn estimated_signed_attachment_storage(payload: u64, chunks: u64) -> u64 {
    payload.saturating_add(chunks.saturating_mul(2048))
}

struct ChecksumWriter<'a> {
    output: &'a mut std::fs::File,
    checksum: &'a mut Sha256,
}

impl Write for ChecksumWriter<'_> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.output.write_all(bytes)?;
        self.checksum.update(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.output.flush()
    }
}

/// Only new encrypted sends choose a storage class. Existing signed offers
/// keep their original kind for recovery, forwarding and export.
pub(in crate::node) fn encrypted_send_kind(kind: FileKind, mime: &str, size: u64) -> FileKind {
    if kind == FileKind::Media
        && (mime.starts_with("image/") || mime.starts_with("video/"))
        && size > super::session::MAX_HAVE_IDS_TOTAL as u64 * CHUNK_SIZE as u64
    {
        FileKind::File
    } else {
        kind
    }
}

/// Both ends of an ordered page must agree on eligibility. Stickers have
/// independent alias and content admission. Legacy offers keep reconciliation.
pub(in crate::node) fn ordered_payload(m: &AnyManifest) -> bool {
    m.transfer_mode().is_encrypted()
        && m.protection().is_none()
        && match m.kind() {
            Some(FileKind::File) => true,
            Some(FileKind::Media) => !crate::file::sticker::is_sticker_name(m.name()),
            None => false,
        }
}

pub(in crate::node) fn check_file_size(size: u64, kind: FileKind) -> Result<(), NodeError> {
    let limit = match kind {
        FileKind::File => MAX_FILE_SIZE,
        FileKind::Media => super::session::MAX_HAVE_IDS_TOTAL as u64 * CHUNK_SIZE as u64,
    };
    if size > limit {
        return Err(NodeError::InvalidInput(format!(
            "file too large: {size} bytes (max {limit})"
        )));
    }
    Ok(())
}

pub(crate) fn validated_manifest(bytes: &[u8]) -> Option<AnyManifest> {
    use bincode::Options;
    let (_, bytes) = crate::expiry::split(bytes)?;
    if bytes.len() > crate::transport::MAX_PLAINTEXT {
        return None;
    }
    let decode = bincode::DefaultOptions::new()
        .with_fixint_encoding()
        .with_limit(crate::transport::MAX_PLAINTEXT as u64)
        .reject_trailing_bytes();
    let (dimensions, bytes) = crate::file::manifest::split_image_frame(bytes)?;
    let mut manifest = if bytes.starts_with(b"MFP")
        || bytes.starts_with(b"MFM6")
        || bytes.starts_with(b"MFM7")
        || bytes.starts_with(b"MFM8")
    {
        // Versioned mode wrappers preserve the inner manifest geometry.
        crate::file::decode_manifest(bytes)?
    } else if let Some(body) = bytes.strip_prefix(b"MFM4") {
        AnyManifest::V4(decode.deserialize::<FileManifestV4>(body).ok()?)
    } else if let Some(body) = bytes.strip_prefix(b"MFM3") {
        AnyManifest::V3(decode.deserialize::<FileManifestV3>(body).ok()?)
    } else if let Some(body) = bytes.strip_prefix(b"MFM2") {
        AnyManifest::V2(decode.deserialize::<FileManifestV2>(body).ok()?)
    } else {
        AnyManifest::V1(
            decode
                .deserialize::<crate::file::FileManifest>(bytes)
                .ok()?,
        )
    };
    if dimensions.is_some() && !crate::node::media_store::automatic_inline_image(&manifest) {
        return None;
    }
    match &mut manifest {
        AnyManifest::V3(m) => m.image_dimensions = dimensions,
        AnyManifest::V4(m) => m.v3.image_dimensions = dimensions,
        _ => {}
    }
    if manifest.protection().is_some()
        && !crate::node::media_store::automatic_inline_image(&manifest)
    {
        return None;
    }
    if !manifest.within_transfer_limit()
        || (manifest.uses_verified_ranges()
            && manifest.chunk_size().map(|size| size as usize)
                != Some(crate::file::verified_ranges::chunk_bytes(manifest.size())))
        || (manifest.mime() == crate::file::directory::MIME
            && manifest.size() > crate::file::directory::MAX_ARCHIVE_BYTES)
        || manifest.chunk_count() == 0
        || (super::session::file_requires_range(manifest.chunk_count())
            && !matches!(manifest.unprotected(), AnyManifest::V4(m)
                if m.v3.kind == FileKind::File && m.v3.v2.chunk_size as usize == CHUNK_SIZE)
            && manifest.transfer_mode() != crate::file::TransferMode::PlainTcp)
    {
        return None;
    }
    if crate::file::sticker::is_sticker_name(manifest.name())
        && (manifest.protection().is_some()
            || !crate::file::sticker::valid_manifest(
                manifest.name(),
                manifest.mime(),
                manifest.size(),
                manifest.kind() == Some(FileKind::Media),
            ))
    {
        return None;
    }
    let max_chunk_size = manifest.chunk_size_limit();
    match manifest.unprotected() {
        AnyManifest::V1(m) if m.chunk_count != chunk_count_for(m.size) => return None,
        AnyManifest::V2(m) | AnyManifest::V3(FileManifestV3 { v2: m, .. })
            if m.chunk_size == 0
                || m.chunk_size as usize > CHUNK_SIZE
                || u64::from(m.chunk_count) != m.size.div_ceil(u64::from(m.chunk_size)).max(1)
                || m.chunk_hashes.len() != m.chunk_count as usize =>
        {
            return None;
        }
        AnyManifest::V4(m)
            if m.v3.v2.chunk_size == 0
                || m.v3.v2.chunk_size as usize > max_chunk_size
                || u64::from(m.v3.v2.chunk_count)
                    != m.v3.v2.size.div_ceil(u64::from(m.v3.v2.chunk_size)).max(1)
                || !m.v3.v2.chunk_hashes.is_empty() =>
        {
            return None;
        }
        _ => {}
    }
    Some(manifest)
}

fn outgoing_manifest(manifest: &FileManifestV3) -> AnyManifest {
    if manifest.v2.chunk_hashes.is_empty() {
        AnyManifest::V4(FileManifestV4 {
            v3: manifest.clone(),
        })
    } else {
        AnyManifest::V3(manifest.clone())
    }
}

pub(in crate::node) fn outgoing_manifest_bytes(manifest: &FileManifestV3) -> Vec<u8> {
    if manifest.v2.chunk_hashes.is_empty() {
        FileManifestV4 {
            v3: manifest.clone(),
        }
        .encode()
    } else {
        manifest.encode()
    }
}

/// Select MFM3 whenever it fits for deployed peers; MFM4 keeps the same indexed
/// ciphertext and whole-file checksum without a frame-sized list of chunk hashes.
pub(in crate::node) fn compact_manifest_needed(
    identity: &crate::identity::device::DeviceIdentity,
    prospective: &FileManifestV3,
) -> Result<bool, NodeError> {
    let sealed_overhead = bincode::serialized_size(&crate::dm::SealedEnvelope {
        ephemeral_pub: [0; 32],
        ciphertext: vec![0; 16],
    })
    .map_err(|_| NodeError::File("manifest encoding failed".into()))?;
    // Staging is shared by account and direct sends. Reserve the largest
    // existing wrapper so adding a personal proof or deadline cannot overflow
    // an otherwise frame-sized MFM3 hash list after its chunks are staged.
    let sealed_overhead = sealed_overhead
        + PERSONAL_FILE_PROOF_MAGIC.len() as u64
        + 32
        + crate::expiry::wrap(&[], Some(1)).len() as u64;
    let fits_frame = |size: u64| {
        if size > crate::transport::MAX_PLAINTEXT as u64 {
            return false;
        }
        let event = crate::eventlog::Event::new(
            identity,
            ConversationId::new([0; 32]),
            1,
            vec![],
            1,
            0,
            EventKind::FileManifest,
            vec![0; size as usize],
        );
        super::session::event_fits_frame(&event)
    };
    let legacy_size = (prospective.encode().len() as u64)
        .saturating_add(u64::from(prospective.v2.chunk_count) * 32)
        .saturating_add(sealed_overhead);
    if fits_frame(legacy_size) {
        return Ok(false);
    }
    let compact_size = FileManifestV4 {
        v3: prospective.clone(),
    }
    .encode()
    .len() as u64
        + sealed_overhead;
    if fits_frame(compact_size) {
        Ok(true)
    } else {
        Err(NodeError::InvalidInput(
            "file manifest exceeds transport frame".into(),
        ))
    }
}

const PERSONAL_FILE_PROOF_MAGIC: &[u8] = b"MTPFM1";
const PERSONAL_FILE_PROOF_DOMAIN: &[u8] = b"mesh-talk/personal-file-manifest/v1\0";

fn personal_manifest_digest(plaintext: &[u8]) -> [u8; 32] {
    let mut hash = Sha256::new();
    hash.update(PERSONAL_FILE_PROOF_DOMAIN);
    hash.update(plaintext);
    hash.finalize().into()
}

pub(in crate::node) fn is_personal_file_proof(proof: &crate::eventlog::Event) -> bool {
    proof.ciphertext.starts_with(PERSONAL_FILE_PROOF_MAGIC)
}

/// Account certification and the expected personal host are checked by the
/// importer. The original signature binds the exact cached plaintext and host.
pub(in crate::node) fn personal_file_proof_matches(
    row: &ReceivedEntry,
    proof: &crate::eventlog::Event,
) -> bool {
    let Some(body) = proof.ciphertext.strip_prefix(PERSONAL_FILE_PROOF_MAGIC) else {
        return false;
    };
    body.len() > 32
        && body[..32] == personal_manifest_digest(&row.plaintext)
        && proof.id == row.event_id
        && proof.conversation_id == row.conversation
        && proof.wall_clock == row.wall_clock
        && proof.author.user_id() == row.from
        && proof.kind == EventKind::FileManifest
        && proof.verify_signed_event()
}

/// A durable plaintext row is a local metadata cache, not authority without its
/// retained signed original. Host conversations may legitimately differ from
/// the original device-pair conversation; neither may alias the chunk stream.
pub(in crate::node) fn eligible_manifest_row(
    entry: &ReceivedEntry,
    original: Option<&crate::eventlog::Event>,
    existing: Option<&AnyManifest>,
) -> Option<AnyManifest> {
    let original = original?;
    let manifest = validated_manifest(&entry.plaintext)?;
    (original.id == entry.event_id
        && original.kind == EventKind::FileManifest
        && original.verify_integrity()
        && original.verify_signature()
        && (!is_personal_file_proof(original) || personal_file_proof_matches(entry, original))
        && entry.from == original.author.user_id()
        && entry.wall_clock == original.wall_clock
        && manifest.file_conv() != original.conversation_id
        && manifest.file_conv() != entry.conversation
        && existing.is_none_or(|existing| same_file_transfer(existing, &manifest)))
    .then_some(manifest)
}

/// Import the prior local FILES cache once. A warm open reads only the persisted
/// checkpoint; accepted live writes already install their projection atomically.
pub(in crate::node) fn import_file_book(
    book: &super::filebook::indexed::IndexedFileBook,
    records: &super::received_store::ReceivedStore,
    log: &crate::eventlog::persist::PersistentEventLog,
    proofs: &super::account_file_repository::IndexedAccountFileProofs,
    delivery: &super::delivery_store::DeliveryStore,
    identities: &super::file_message_identity::IndexedFileMessageIdentities,
    suppression: &super::account_suppression::IndexedAccountSuppression,
) -> Result<(), LogError> {
    while let Some(before) = book.import_position()? {
        let page = records.header_scan_page(
            None,
            before,
            super::transcript_repository::TranscriptPageLimit::new(1, 4096)?,
        )?;
        let Some(header) = page.rows.first() else {
            book.profile()
                .database()
                .transaction(|c| book.advance_import_on(c, before, None))?;
            break;
        };
        let ordinal = header.ordinal;
        let accepted = if book.eligible_ordinal(ordinal)? {
            None
        } else if let Some(entry) = records.row_by_ordinal(ordinal)? {
            if delivery.file_erased(entry.conversation, entry.event_id)
                || delivery.manifest_event_erased(entry.event_id)
                || identities.row_suppressed(&entry, suppression)?
            {
                None
            } else {
                let original = match log.get(&entry.event_id)? {
                    Some(event) => Some(event),
                    None => proofs.get(&entry.event_id)?,
                };
                match original {
                    Some(original)
                        if eligible_manifest_row(&entry, Some(&original), None)
                            .map(|manifest| book.accepts(&manifest))
                            .transpose()?
                            .unwrap_or(false) =>
                    {
                        Some((entry, original))
                    }
                    _ => None,
                }
            }
        } else {
            return Err(LogError::CorruptFile("file import row disappeared".into()));
        };
        book.profile().database().transaction(|c| {
            if let Some((entry, original)) = &accepted {
                super::filebook::indexed::install_on(c, entry, original)?;
            }
            book.advance_import_on(c, before, Some(ordinal))
        })?;
    }
    Ok(())
}

/// Progress of a file transfer: `done`/`total` chunks. The terminal callback always
/// has `done == total`.
#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
pub struct FileProgress {
    pub done: u32,
    pub total: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AttachmentRelayNotice {
    CapacityUnavailable,
    ShortCustodyUnsupported,
    PlainCustodyUnavailable,
}

const RELAY_NOTICE_TTL: std::time::Duration = std::time::Duration::from_secs(60);
const MAX_RELAY_NOTICES: usize = 128;

#[derive(Default)]
pub(super) struct AttachmentRelayNotices(
    std::collections::VecDeque<(ConversationId, AttachmentRelayNotice, std::time::Instant)>,
);

impl AttachmentRelayNotices {
    fn get(&self, file: ConversationId, now: std::time::Instant) -> Option<AttachmentRelayNotice> {
        self.0
            .iter()
            .find(|(id, _, at)| {
                *id == file && now.saturating_duration_since(*at) < RELAY_NOTICE_TTL
            })
            .map(|(_, notice, _)| *notice)
    }

    fn record(
        &mut self,
        file: ConversationId,
        notice: AttachmentRelayNotice,
        now: std::time::Instant,
    ) -> bool {
        let changed = self.get(file, now) != Some(notice);
        self.0.retain(|(id, _, at)| {
            *id != file && now.saturating_duration_since(*at) < RELAY_NOTICE_TTL
        });
        if self.0.len() >= MAX_RELAY_NOTICES {
            self.0.pop_front();
        }
        self.0.push_back((file, notice, now));
        changed
    }
}

#[cfg(test)]
#[test]
fn attachment_relay_notice_is_bounded_and_expires_without_a_timer() {
    use AttachmentRelayNotice::*;
    let now = std::time::Instant::now();
    let target = ConversationId::new([0; 32]);
    let mut notices = AttachmentRelayNotices::default();
    assert!(notices.record(target, CapacityUnavailable, now));
    assert!(!notices.record(target, CapacityUnavailable, now));
    assert_eq!(notices.get(target, now), Some(CapacityUnavailable));
    assert_eq!(notices.get(target, now + RELAY_NOTICE_TTL), None);
    assert!(notices.record(target, ShortCustodyUnsupported, now));
    for marker in 1..=MAX_RELAY_NOTICES as u8 {
        notices.record(
            ConversationId::new([marker; 32]),
            PlainCustodyUnavailable,
            now,
        );
    }
    assert_eq!(notices.get(target, now), None);
    assert_eq!(notices.0.len(), MAX_RELAY_NOTICES);
}

/// Participant-local attachment state for the desktop file card.
pub struct AttachmentCardStatus {
    pub progress: FileProgress,
    pub ready: bool,
    pub transfer_mode: crate::file::TransferMode,
    pub short_custody_deadline_ms: Option<u64>,
    pub short_custody_elapsed: bool,
    pub custody_confirmed: bool,
    pub group_custody_pending: bool,
    pub relay_notice: Option<AttachmentRelayNotice>,
    /// Additional bytes needed on the participant volume, excluding exports.
    pub receive_bytes_needed: u64,
}

/// Source authority for an interactive export.
#[derive(Clone, Copy)]
pub enum ManualExportSource {
    Attachment(ConversationId),
    Favorite(ConversationId),
}

/// A selected file may replace the original selection. A directory derives a fresh safe name.
#[derive(Clone, Copy)]
pub enum ManualExportDestination<'a> {
    SelectedFile(&'a Path),
    Directory(&'a Path),
}

/// Chunks confirmed in recipient logs across this file's external destinations.
/// `delivered` becomes true only after final custody has been verified for each.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OutgoingFileProgress {
    pub done: u32,
    pub total: u32,
    pub delivered: bool,
    pub consent: Option<crate::node::ReceiveDecision>,
    pub mixed_devices: bool,
}

impl Node {
    pub(in crate::node) fn reseed_live_file_book(
        &self,
        delivery: &super::delivery_store::DeliveryStore,
    ) -> Result<(), NodeError> {
        let book = self.files.lock().expect("files lock").clone();
        let revision = book.begin_reconcile()?;
        for offer in book.offers(None, None) {
            let offer = offer?;
            let row = self
                .received_files
                .lock()
                .expect("files lock")
                .row_by_ordinal(offer.ordinal)?;
            let valid = if let Some(row) = row {
                if delivery.file_erased(row.conversation, row.event_id)
                    || delivery.manifest_event_erased(row.event_id)
                    || self.file_message_row_suppressed(&row)?
                {
                    false
                } else {
                    let original = match self.log.lock().expect("log lock").get(&row.event_id)? {
                        Some(event) => Some(event),
                        None => self
                            .account_file_proofs
                            .lock()
                            .expect("proof lock")
                            .get(&row.event_id)?,
                    };
                    eligible_manifest_row(&row, original.as_ref(), None)
                        .map(|manifest| book.accepts(&manifest))
                        .transpose()?
                        .unwrap_or(false)
                }
            } else {
                false
            };
            if !valid {
                book.stage_revoke(offer.ordinal)?;
            }
        }
        // Every fallible observation precedes publication. A storage failure or
        // concurrent accepted binding leaves the prior projection intact.
        book.finish_reconcile(revision)?;
        Ok(())
    }
    /// Send the file at `path` to a DM peer. Streams + seals it into a fresh per-file
    /// conversation, seals the manifest to the recipient, posts a `FileManifest`
    /// event into the DM conversation, and distributes both. Returns the per-file
    /// conversation id (the handle for the recipient to save).
    pub async fn send_file_dm(
        self: &Arc<Self>,
        recipient: &str,
        path: &Path,
        kind: FileKind,
    ) -> Result<ConversationId, NodeError> {
        self.send_file_dm_progress(recipient, path, kind, |_| {})
            .await
    }

    /// Send a file DM with an explicit transport mode. Selecting PlainTcp
    /// exposes the attachment bytes to observers on the direct network path.
    pub async fn send_file_dm_with_mode(
        self: &Arc<Self>,
        recipient: &str,
        path: &Path,
        kind: FileKind,
        transfer_mode: crate::file::TransferMode,
    ) -> Result<ConversationId, NodeError> {
        self.enqueue_file_dm_with_mode(recipient, path, kind, transfer_mode, |_| {})
            .await
            .map(|(id, file_conv)| {
                let node = Arc::clone(self);
                tokio::spawn(async move {
                    node.flush_delivery(id).await;
                    node.flush_file_delivery(id).await;
                });
                file_conv
            })
    }

    #[doc(hidden)]
    async fn enqueue_file_dm_with_mode(
        self: &Arc<Self>,
        recipient: &str,
        path: &Path,
        kind: FileKind,
        transfer_mode: crate::file::TransferMode,
        on_progress: impl FnMut(FileProgress) + Send + 'static,
    ) -> Result<(crate::eventlog::EventId, ConversationId), NodeError> {
        use crate::file::TransferMode;

        let peer = self
            .routing_peer(recipient)
            .ok_or_else(|| NodeError::UnknownPeer(recipient.to_string()))?;

        self.initiate_device_locally_if(&peer.public, &mut |commit| commit())
            .await?;

        let dm_conv = dm_conversation_id(&self.identity.public(), &peer.public);

        match transfer_mode {
            TransferMode::Encrypted => {
                // Standard encrypted path: stage file (encrypt + write to event log),
                // then post a V3 manifest. No V6 wrapping needed.
                let (mut manifest, file_conv) =
                    self.stage_file_blocking(path, kind, on_progress).await?;
                self.select_image_manifest(&mut manifest, std::slice::from_ref(&peer), None)
                    .await;

                let id = self.accept_staged_manifest_if(
                    std::slice::from_ref(&peer),
                    dm_conv,
                    peer.account_id.clone(),
                    &manifest,
                    None,
                    &mut |commit| commit(),
                )?;

                Ok((id, file_conv))
            }

            TransferMode::Raw | TransferMode::PlainTcp => {
                let _slot = Arc::clone(&self.raw_source_slots)
                    .try_acquire_owned()
                    .map_err(|_| NodeError::File("direct file staging capacity reached".into()))?;
                // Snapshot the exact bytes described by the V6 manifest.
                let (mut manifest, file_conv, snapshot) = self
                    .stage_file_raw_blocking(path, kind, transfer_mode, on_progress)
                    .await?;
                self.select_image_manifest(&mut manifest, std::slice::from_ref(&peer), None)
                    .await;

                if transfer_mode == TransferMode::Raw
                    && compact_manifest_needed(&self.identity, &manifest)?
                {
                    return Err(NodeError::File(
                        "legacy Raw manifest exceeds the frame budget".into(),
                    ));
                }
                let id = self.accept_staged_v6_manifest(
                    std::slice::from_ref(&peer),
                    dm_conv,
                    peer.account_id.clone(),
                    transfer_mode,
                    (manifest, snapshot, None),
                    &mut |commit| commit(),
                )?;

                Ok((id, file_conv))
            }
        }
    }

    /// Publish an immutable attachment snapshot and durably accept its offer.
    fn accept_staged_v6_manifest(
        &self,
        peers: &[crate::discovery::PeerRecord],
        host: ConversationId,
        target_account: Option<String>,
        mode: crate::file::TransferMode,
        prepared: (FileManifestV3, StagedRaw, Option<u64>),
        authorize: &mut impl FnMut(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError>,
    ) -> Result<crate::eventlog::EventId, NodeError> {
        use super::delivery_store::OutgoingDelivery;
        let mut target_account_slot = Some(target_account);
        let mut accepted = None;
        let (inner_manifest, snapshot, expires_at_ms) = prepared;
        super::expiry_policy::validate_outgoing(expires_at_ms)?;
        let StagedRaw { snapshot, layout } = snapshot;
        let mut snapshot = Some(snapshot);
        let manifest = crate::file::FileManifestV6 {
            inner: outgoing_manifest_bytes(&inner_manifest),
            mode,
        };
        let mode_bytes = if let Some(layout) = &layout {
            crate::file::snapshot_layout::encode_card(
                &inner_manifest,
                layout,
                &self.identity.public().ed25519_pub,
            )
        } else if mode == crate::file::TransferMode::PlainTcp {
            manifest.encode_verified_ranges(&self.identity.public().ed25519_pub)
        } else {
            manifest.encode()
        };

        authorize(&mut || {
            let target = target_account_slot
                .take()
                .ok_or_else(|| NodeError::Authorization("accept is single-use".into()))?;

            let _policy = self.recall_policy_commit.lock().expect("recall policy");
            self.ensure_manifest_recall_links(target.as_deref(), peers)?;
            let mut store = self.delivery.lock().expect("delivery lock not poisoned");
            self.recover_delivery(&mut store).map_err(NodeError::Log)?;
            let clock = super::node::now_millis();

            // V6 manifest is already encoded - wrap in MFM5 image frame if needed
            let body = crate::file::manifest::encode_image_frame(
                mode_bytes.clone(),
                inner_manifest
                    .image_dimensions
                    .filter(|_| inner_manifest.kind != FileKind::Media),
            );
            let plaintext = crate::expiry::wrap(&body, expires_at_ms);

            let destinations =
                self.prepare_dm_manifest_destinations(peers, target.as_deref(), clock, &plaintext)?;

            let personal = target.as_deref() == Some(self.account_id().as_str())
                && host
                    == super::conversation::account_conversation_id(
                        &self.account_id(),
                        &self.account_id(),
                    )
                && destinations.is_empty();

            let id = if personal {
                let proof = self.build_personal_manifest_proof(host, clock, &plaintext)?;
                let id = proof.id;
                self.account_file_proofs
                    .lock()
                    .expect("file proofs lock not poisoned")
                    .insert(proof)
                    .map_err(NodeError::Log)?;
                id
            } else {
                destinations
                    .first()
                    .ok_or_else(|| NodeError::File("no file destinations".into()))?
                    .event
                    .id
            };

            let transaction = {
                let log = self.log.lock().expect("log lock not poisoned");
                store.prepare_outgoing_manifest(
                    OutgoingDelivery {
                        logical_id: id,
                        sender_account: self.account_id(),
                        recipient_account: target.clone(),
                        conversation: host,
                        wall_clock: clock,
                        destinations,
                    },
                    plaintext,
                    &log,
                )
            }
            .map_err(NodeError::Log)?;

            // The snapshot must survive before publishing a recoverable journal intent.
            // An uncertain commit preserves the source for startup reconciliation.
            self.publish_raw_source(
                inner_manifest.v2.file_conv,
                snapshot.take().expect("single-use snapshot"),
            )
            .map_err(|error| NodeError::File(format!("publish direct attachment: {error}")))?;
            self.commit_outgoing_transaction(&mut store, transaction)?;
            self.account_sync_notify.notify_one();
            accepted = Some(id);
            Ok(())
        })?;

        accepted.ok_or_else(|| {
            NodeError::Authorization("authorization did not execute acceptance".into())
        })
    }

    /// [`Node::send_file_dm`] with a progress callback invoked as chunks are sealed.
    pub async fn send_file_dm_progress(
        self: &Arc<Self>,
        recipient: &str,
        path: &Path,
        kind: FileKind,
        on_progress: impl FnMut(FileProgress) + Send + 'static,
    ) -> Result<ConversationId, NodeError> {
        self.send_file_dm_progress_if(recipient, path, kind, on_progress, |commit| commit())
            .await
    }

    pub async fn send_file_dm_progress_if(
        self: &Arc<Self>,
        recipient: &str,
        path: &Path,
        kind: FileKind,
        on_progress: impl FnMut(FileProgress) + Send + 'static,
        mut authorize: impl FnMut(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError>
        + Send,
    ) -> Result<ConversationId, NodeError> {
        let (id, file) = self
            .enqueue_file_dm_progress_if(recipient, path, kind, on_progress, &mut authorize)
            .await?;
        self.flush_delivery(id).await;
        self.flush_file_delivery(id).await;
        Ok(file)
    }

    /// Durably accept one immutable file card. Network retries belong to the
    /// accept-loop worker; the card ID remains stable through local recovery.
    pub async fn enqueue_file_dm(
        self: &Arc<Self>,
        recipient: &str,
        path: &Path,
        kind: FileKind,
    ) -> Result<(crate::eventlog::EventId, ConversationId), NodeError> {
        self.enqueue_file_dm_progress(recipient, path, kind, |_| {})
            .await
    }

    pub async fn enqueue_file_dm_progress(
        self: &Arc<Self>,
        recipient: &str,
        path: &Path,
        kind: FileKind,
        on_progress: impl FnMut(FileProgress) + Send + 'static,
    ) -> Result<(crate::eventlog::EventId, ConversationId), NodeError> {
        self.enqueue_file_dm_progress_if(recipient, path, kind, on_progress, |commit| commit())
            .await
    }

    pub async fn enqueue_file_dm_progress_if(
        self: &Arc<Self>,
        recipient: &str,
        path: &Path,
        kind: FileKind,
        on_progress: impl FnMut(FileProgress) + Send + 'static,
        mut authorize: impl FnMut(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError>
        + Send,
    ) -> Result<(crate::eventlog::EventId, ConversationId), NodeError> {
        authorize(&mut || Ok(()))?;
        let peer = self
            .routing_peer(recipient)
            .ok_or_else(|| NodeError::UnknownPeer(recipient.to_string()))?;

        self.initiate_device_locally_if(&peer.public, &mut authorize)
            .await?;
        let (mut manifest, file_conv) = self.stage_file_blocking(path, kind, on_progress).await?;
        self.select_image_manifest(&mut manifest, std::slice::from_ref(&peer), None)
            .await;
        let dm_conv = dm_conversation_id(&self.identity.public(), &peer.public);
        let id = self.accept_staged_manifest_if(
            std::slice::from_ref(&peer),
            dm_conv,
            peer.account_id.clone(),
            &manifest,
            None,
            &mut authorize,
        )?;
        Ok((id, file_conv))
    }

    /// Send a file to an ACCOUNT: stage it once (shared symmetric chunks), then seal
    /// the manifest to every known device of `target_account_id` AND our own other
    /// devices (self-sync), delivering the file + manifest to each.
    pub async fn send_file_to_account(
        self: &Arc<Self>,
        target_account_id: &str,
        path: &Path,
        kind: FileKind,
    ) -> Result<ConversationId, NodeError> {
        self.send_file_to_account_progress(target_account_id, path, kind, |_| {})
            .await
    }

    /// [`Node::send_file_to_account`] with a progress callback.
    pub async fn send_file_to_account_progress(
        self: &Arc<Self>,
        target_account_id: &str,
        path: &Path,
        kind: FileKind,
        on_progress: impl FnMut(FileProgress) + Send + 'static,
    ) -> Result<ConversationId, NodeError> {
        self.send_file_to_account_progress_if(
            target_account_id,
            path,
            kind,
            on_progress,
            |accept| accept(),
        )
        .await
    }

    /// Legacy immediate-send policy with authorization at the same grant and
    /// durable-acceptance seams used by queued account delivery.
    pub async fn send_file_to_account_progress_if(
        self: &Arc<Self>,
        target_account_id: &str,
        path: &Path,
        kind: FileKind,
        on_progress: impl FnMut(FileProgress) + Send + 'static,
        authorize: impl FnMut(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError>,
    ) -> Result<ConversationId, NodeError> {
        let (id, file) = self
            .enqueue_file_to_account_progress_if(
                target_account_id,
                path,
                kind,
                on_progress,
                authorize,
            )
            .await?;
        self.flush_delivery(id).await;
        self.flush_file_delivery(id).await;
        Ok(file)
    }

    pub async fn enqueue_file_to_account(
        self: &Arc<Self>,
        target_account_id: &str,
        path: &Path,
        kind: FileKind,
    ) -> Result<(crate::eventlog::EventId, ConversationId), NodeError> {
        self.enqueue_file_to_account_progress(target_account_id, path, kind, |_| {})
            .await
    }

    pub async fn enqueue_file_to_account_progress(
        self: &Arc<Self>,
        target_account_id: &str,
        path: &Path,
        kind: FileKind,
        on_progress: impl FnMut(FileProgress) + Send + 'static,
    ) -> Result<(crate::eventlog::EventId, ConversationId), NodeError> {
        self.enqueue_file_to_account_progress_if(
            target_account_id,
            path,
            kind,
            on_progress,
            |accept| accept(),
        )
        .await
    }

    /// Calls `authorize` initially, around the synchronous local privacy grant,
    /// and at final WAL acceptance after staging. For each successful invocation,
    /// execute the supplied synchronous operation exactly once and propagate its result.
    /// The final WAL operation is single-use and must run under the owner guard.
    pub async fn enqueue_file_to_account_progress_if(
        self: &Arc<Self>,
        target_account_id: &str,
        path: &Path,
        kind: FileKind,
        on_progress: impl FnMut(FileProgress) + Send + 'static,
        authorize: impl FnMut(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError>,
    ) -> Result<(crate::eventlog::EventId, ConversationId), NodeError> {
        self.enqueue_file_to_account_progress_expiring_if(
            target_account_id,
            path,
            kind,
            on_progress,
            None,
            authorize,
        )
        .await
    }

    pub async fn enqueue_file_to_account_progress_expiring_if(
        self: &Arc<Self>,
        target_account_id: &str,
        path: &Path,
        kind: FileKind,
        on_progress: impl FnMut(FileProgress) + Send + 'static,
        expires_at_ms: Option<u64>,
        authorize: impl FnMut(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError>,
    ) -> Result<(crate::eventlog::EventId, ConversationId), NodeError> {
        self.enqueue_file_to_account_progress_expiring_if_inner(
            target_account_id,
            path,
            kind,
            on_progress,
            expires_at_ms,
            (None, crate::file::TransferMode::Encrypted),
            authorize,
        )
        .await
    }

    /// Accept an explicitly plaintext attachment to a private account conversation.
    /// Each recipient device remains independently authorized by the account outbox.
    pub async fn enqueue_plain_file_to_account_progress_expiring_if(
        self: &Arc<Self>,
        target_account_id: &str,
        path: &Path,
        kind: FileKind,
        on_progress: impl FnMut(FileProgress) + Send + 'static,
        expires_at_ms: Option<u64>,
        authorize: impl FnMut(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError>,
    ) -> Result<(crate::eventlog::EventId, ConversationId), NodeError> {
        self.enqueue_file_to_account_progress_expiring_if_inner(
            target_account_id,
            path,
            kind,
            on_progress,
            expires_at_ms,
            (None, crate::file::TransferMode::PlainTcp),
            authorize,
        )
        .await
    }

    pub async fn enqueue_protected_file_to_account_progress_expiring_if(
        self: &Arc<Self>,
        target_account_id: &str,
        path: &Path,
        kind: FileKind,
        on_progress: impl FnMut(FileProgress) + Send + 'static,
        expires_at_ms: Option<u64>,
        protection: MessageProtection,
        authorize: impl FnMut(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError>,
    ) -> Result<(crate::eventlog::EventId, ConversationId), NodeError> {
        self.enqueue_file_to_account_progress_expiring_if_inner(
            target_account_id,
            path,
            kind,
            on_progress,
            expires_at_ms,
            (Some(protection), crate::file::TransferMode::Encrypted),
            authorize,
        )
        .await
    }

    async fn enqueue_file_to_account_progress_expiring_if_inner(
        self: &Arc<Self>,
        target_account_id: &str,
        path: &Path,
        kind: FileKind,
        on_progress: impl FnMut(FileProgress) + Send + 'static,
        expires_at_ms: Option<u64>,
        policy: (Option<MessageProtection>, crate::file::TransferMode),
        mut authorize: impl FnMut(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError>,
    ) -> Result<(crate::eventlog::EventId, ConversationId), NodeError> {
        super::expiry_policy::validate_outgoing(expires_at_ms)?;
        authorize(&mut || Ok(()))?;
        let (protection, transfer_mode) = policy;
        let personal = target_account_id == self.account_id();
        if personal && !transfer_mode.is_encrypted() {
            return Err(NodeError::File(
                "plaintext attachments require a recipient account".into(),
            ));
        }
        // Own devices receive one account-history card and optionally pull blobs.
        let audience = self.account_fanout_targets(target_account_id);
        let dests = audience
            .iter()
            .filter(|peer| peer.account_id.as_deref() != Some(self.account_id().as_str()))
            .cloned()
            .collect::<Vec<_>>();
        if !personal
            && !dests
                .iter()
                .any(|p| p.account_id.as_deref() == Some(target_account_id))
        {
            return Err(NodeError::UnknownPeer(target_account_id.to_string()));
        }
        if !personal {
            self.initiate_contact_locally_if(target_account_id, &mut authorize)
                .await?;
        }

        if protection.is_some() {
            validate_protected_image_path(path, kind)?;
        }
        let account_conv = super::conversation::account_conversation_id(
            &self.account.account_id(),
            target_account_id,
        );
        if !transfer_mode.is_encrypted() {
            let _slot = Arc::clone(&self.raw_source_slots)
                .try_acquire_owned()
                .map_err(|_| NodeError::File("direct file staging capacity reached".into()))?;
            let (mut manifest, file_conv, snapshot) = self
                .stage_file_raw_blocking(path, kind, transfer_mode, on_progress)
                .await?;
            self.select_image_manifest(&mut manifest, &audience, None)
                .await;
            let id = self.accept_staged_v6_manifest(
                &dests,
                account_conv,
                Some(target_account_id.to_owned()),
                transfer_mode,
                (manifest, snapshot, expires_at_ms),
                &mut authorize,
            )?;
            return Ok((id, file_conv));
        }
        let (mut manifest, file_conv) = self
            .stage_file_for_host_blocking(
                path,
                kind,
                on_progress,
                account_conv,
                Some(target_account_id.to_owned()),
                expires_at_ms,
            )
            .await?;
        if protection.is_some() {
            self.validate_staged_protected_image(&manifest)?;
            manifest.v2.name = format!(
                "protected-image.{}",
                path.extension().and_then(|s| s.to_str()).unwrap_or("img")
            );
        }
        self.select_image_manifest(&mut manifest, &audience, protection)
            .await;
        let id = self.accept_staged_manifest_with_protection_if(
            &dests,
            account_conv,
            Some(target_account_id.to_owned()),
            &manifest,
            expires_at_ms,
            protection,
            &mut authorize,
        )?;
        Ok((id, file_conv))
    }

    #[cfg(test)]
    pub(in crate::node) fn accept_staged_manifest(
        &self,
        peers: &[crate::discovery::PeerRecord],
        host: ConversationId,
        target_account: Option<String>,
        manifest: &FileManifestV3,
    ) -> Result<crate::eventlog::EventId, NodeError> {
        self.accept_staged_manifest_if(peers, host, target_account, manifest, None, &mut |accept| {
            accept()
        })
    }

    fn accept_staged_manifest_if(
        &self,
        peers: &[crate::discovery::PeerRecord],
        host: ConversationId,
        target_account: Option<String>,
        manifest: &FileManifestV3,
        expires_at_ms: Option<u64>,
        authorize: &mut impl FnMut(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError>,
    ) -> Result<crate::eventlog::EventId, NodeError> {
        self.accept_staged_manifest_with_protection_if(
            peers,
            host,
            target_account,
            manifest,
            expires_at_ms,
            None,
            authorize,
        )
    }

    fn accept_staged_manifest_with_protection_if(
        &self,
        peers: &[crate::discovery::PeerRecord],
        host: ConversationId,
        target_account: Option<String>,
        manifest: &FileManifestV3,
        expires_at_ms: Option<u64>,
        protection: Option<MessageProtection>,
        authorize: &mut impl FnMut(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError>,
    ) -> Result<crate::eventlog::EventId, NodeError> {
        super::expiry_policy::validate_outgoing(expires_at_ms)?;
        let mut target_account = Some(target_account);
        let mut accepted = None;
        authorize(&mut || {
            let target = target_account
                .take()
                .ok_or_else(|| NodeError::Authorization("accept is single-use".into()))?;
            accepted = Some(self.accept_staged_manifest_authorized(
                peers,
                host,
                target,
                manifest,
                expires_at_ms,
                protection,
                None,
            )?);
            Ok(())
        })?;
        accepted.ok_or_else(|| {
            NodeError::Authorization("authorization did not execute acceptance".into())
        })
    }

    pub(in crate::node) fn accept_staged_manifest_authorized(
        &self,
        peers: &[crate::discovery::PeerRecord],
        host: ConversationId,
        target_account: Option<String>,
        manifest: &FileManifestV3,
        expires_at_ms: Option<u64>,
        protection: Option<MessageProtection>,
        request: Option<super::delivery_store::RequestRecord>,
    ) -> Result<crate::eventlog::EventId, NodeError> {
        super::expiry_policy::validate_outgoing(expires_at_ms)?;
        use super::delivery_store::OutgoingDelivery;
        let _policy = self.recall_policy_commit.lock().expect("recall policy");
        self.ensure_manifest_recall_links(target_account.as_deref(), peers)?;
        let mut store = self.delivery.lock().expect("delivery lock not poisoned");
        self.recover_delivery(&mut store).map_err(NodeError::Log)?;
        let clock = super::node::now_millis();
        let body = crate::file::manifest::encode_image_frame(
            protected_manifest_bytes(manifest, protection),
            manifest.image_dimensions.filter(|_| protection.is_none()),
        );
        let plaintext = crate::expiry::wrap(&body, expires_at_ms);
        let destinations = self.prepare_dm_manifest_destinations(
            peers,
            target_account.as_deref(),
            clock,
            &plaintext,
        )?;
        let personal = target_account.as_deref() == Some(self.account_id().as_str())
            && host
                == super::conversation::account_conversation_id(
                    &self.account_id(),
                    &self.account_id(),
                )
            && destinations.is_empty();
        let id = if personal {
            let proof = self.build_personal_manifest_proof(host, clock, &plaintext)?;
            let id = proof.id;
            // Detached proofs precede WAL acceptance. Export is row-driven, so a
            // failed acceptance can leave only an invisible orphan proof.
            self.account_file_proofs
                .lock()
                .expect("file proofs lock not poisoned")
                .insert(proof)
                .map_err(NodeError::Log)?;
            id
        } else {
            destinations
                .first()
                .ok_or_else(|| NodeError::File("no file destinations".into()))?
                .event
                .id
        };
        let transaction = {
            let log = self.log.lock().expect("log lock not poisoned");
            store.prepare_outgoing_manifest(
                OutgoingDelivery {
                    logical_id: id,
                    sender_account: self.account_id(),
                    recipient_account: target_account,
                    conversation: host,
                    wall_clock: clock,
                    destinations,
                },
                plaintext,
                &log,
            )
        }
        .map_err(NodeError::Log)?;
        let transaction = if let Some(mut request) = request {
            request.message_id = id;
            super::delivery_store::DeliveryTransaction::Requested {
                request,
                transaction: Box::new(transaction),
            }
        } else {
            transaction
        };
        self.commit_outgoing_transaction(&mut store, transaction)?;
        self.account_sync_notify.notify_one();
        Ok(id)
    }

    pub(in crate::node) fn build_personal_manifest_proof(
        &self,
        host: ConversationId,
        clock: u64,
        plaintext: &[u8],
    ) -> Result<crate::eventlog::Event, NodeError> {
        let log = self.log.lock().expect("log lock not poisoned");
        let author = Author::from_ed25519(self.identity.public().ed25519_pub);
        // This event is detached signed evidence, never grafted into the DAG.
        // Its immutable ID binds the random self-seal and exact manifest digest;
        // sequence/lamport describe only the observed host frontier, not a new
        // per-author DAG position or an independent persisted counter.
        let (parents, lamport) = log.prepare(&host).map_err(NodeError::Log)?;
        let seq = log.next_sequence(&host, &author).map_err(NodeError::Log)?;
        let sealed = crate::dm::seal(
            &self.identity,
            &self.identity.public().x25519_pub,
            plaintext,
        )
        .map_err(NodeError::Seal)?;
        let mut ciphertext = PERSONAL_FILE_PROOF_MAGIC.to_vec();
        ciphertext.extend_from_slice(&personal_manifest_digest(plaintext));
        ciphertext.extend_from_slice(&sealed);
        let proof = crate::eventlog::Event::new(
            &self.identity,
            host,
            seq,
            parents,
            lamport,
            clock,
            EventKind::FileManifest,
            ciphertext,
        );
        if !super::session::event_fits_frame(&proof) {
            return Err(NodeError::InvalidInput(
                "file manifest exceeds transport frame".into(),
            ));
        }
        Ok(proof)
    }

    /// Send the file at `path` to a channel we hold the key for.
    pub async fn send_file_channel(
        self: &Arc<Self>,
        channel: ConversationId,
        path: &Path,
        kind: FileKind,
    ) -> Result<ConversationId, NodeError> {
        self.send_file_channel_progress(channel, path, kind, |_| {})
            .await
    }

    /// [`Node::send_file_channel`] with a progress callback.
    pub async fn send_file_channel_progress(
        self: &Arc<Self>,
        channel: ConversationId,
        path: &Path,
        kind: FileKind,
        on_progress: impl FnMut(FileProgress) + Send + 'static,
    ) -> Result<ConversationId, NodeError> {
        self.send_file_channel_progress_expiring(channel, path, kind, on_progress, None)
            .await
    }

    pub async fn send_file_channel_progress_expiring(
        self: &Arc<Self>,
        channel: ConversationId,
        path: &Path,
        kind: FileKind,
        on_progress: impl FnMut(FileProgress) + Send + 'static,
        expires_at_ms: Option<u64>,
    ) -> Result<ConversationId, NodeError> {
        self.send_file_channel_progress_expiring_if(
            channel,
            path,
            kind,
            on_progress,
            expires_at_ms,
            |commit| commit(),
        )
        .await
    }

    pub async fn send_file_channel_progress_expiring_if(
        self: &Arc<Self>,
        channel: ConversationId,
        path: &Path,
        kind: FileKind,
        on_progress: impl FnMut(FileProgress) + Send + 'static,
        expires_at_ms: Option<u64>,
        authorize: impl FnMut(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError> + Send,
    ) -> Result<ConversationId, NodeError> {
        let (manifest, file) = self
            .enqueue_file_channel_progress_expiring_if(
                channel,
                path,
                kind,
                on_progress,
                expires_at_ms,
                authorize,
            )
            .await?;
        self.flush_channel_file_record(channel, file, manifest)
            .await;
        Ok(file)
    }

    pub async fn enqueue_file_channel_progress_expiring_if(
        self: &Arc<Self>,
        channel: ConversationId,
        path: &Path,
        kind: FileKind,
        on_progress: impl FnMut(FileProgress) + Send + 'static,
        expires_at_ms: Option<u64>,
        authorize: impl FnMut(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError> + Send,
    ) -> Result<(EventId, ConversationId), NodeError> {
        self.enqueue_file_channel_progress_expiring_if_inner(
            channel,
            path,
            kind,
            on_progress,
            expires_at_ms,
            None,
            authorize,
        )
        .await
    }

    /// Accept a plaintext attachment to a channel using its normal signed
    /// history offer. Eligible recipients pull the native file after consent.
    pub async fn enqueue_plain_file_channel_progress_expiring_if(
        self: &Arc<Self>,
        channel: ConversationId,
        path: &Path,
        kind: FileKind,
        on_progress: impl FnMut(FileProgress) + Send + 'static,
        expires_at_ms: Option<u64>,
        mut authorize: impl FnMut(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError>
        + Send,
    ) -> Result<(EventId, ConversationId), NodeError> {
        authorize(&mut || Ok(()))?;
        super::expiry_policy::validate_outgoing(expires_at_ms)?;
        self.await_channel_metadata(channel).await?;
        let _slot = Arc::clone(&self.raw_source_slots)
            .try_acquire_owned()
            .map_err(|_| NodeError::File("direct file staging capacity reached".into()))?;
        let permit = self
            .runtime_work
            .admit()
            .ok_or_else(|| NodeError::File("participant runtime is stopping".into()))?;
        let node = Arc::clone(self);
        let path = path.to_owned();
        let (manifest, file, copy, layout) = permit
            .spawn_blocking(move || {
                let (manifest, file, raw) = node.stage_file_raw(
                    &path,
                    kind,
                    crate::file::TransferMode::PlainTcp,
                    on_progress,
                )?;
                let copy = super::raw_receive_store::PreparedRawReplica::split(
                    raw.snapshot,
                    manifest.v2.size,
                )
                .map_err(|error| NodeError::Log(error.into()))?;
                Ok::<_, NodeError>((manifest, file, copy, raw.layout))
            })
            .await
            .map_err(|error| NodeError::File(format!("stage group attachment: {error}")))?
            .into_inner()?;
        self.await_channel_metadata(channel).await?;
        super::expiry_policy::validate_outgoing(expires_at_ms)?;
        let bytes = match layout {
            Some(layout) => crate::file::snapshot_layout::encode_card(
                &manifest,
                &layout,
                &self.identity.public().ed25519_pub,
            ),
            None => crate::file::FileManifestV6 {
                inner: outgoing_manifest_bytes(&manifest),
                mode: crate::file::TransferMode::PlainTcp,
            }
            .encode_verified_ranges(&self.identity.public().ed25519_pub),
        };
        let store = super::raw_receive_store::NodeRawReceiveStore::new(self.storage.clone());
        let mut copy = Some(copy);
        let id = self.enqueue_channel_payload_if(
            channel,
            crate::expiry::wrap(&bytes, expires_at_ms),
            EventKind::FileManifest,
            None,
            &mut |commit| {
                authorize(&mut || {
                    let copy = copy
                        .take()
                        .ok_or_else(|| NodeError::Authorization("accept is single-use".into()))?;
                    // Publish the verified source before accepting a durable offer.
                    store
                        .publish_replica(file, copy)
                        .map_err(|error| NodeError::Log(error.into()))?;
                    commit()
                })
            },
        )?;
        if let Err(error) = self.queue_group_file_delivery(file, id)
            && !matches!(error, LogError::StaleCursor)
        {
            log::warn!("Group file custody admission deferred after storage failure: {error}");
        }
        Ok((id, file))
    }

    pub async fn enqueue_protected_file_channel_progress_expiring_if(
        self: &Arc<Self>,
        channel: ConversationId,
        path: &Path,
        kind: FileKind,
        on_progress: impl FnMut(FileProgress) + Send + 'static,
        expires_at_ms: Option<u64>,
        protection: MessageProtection,
        authorize: impl FnMut(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError> + Send,
    ) -> Result<(EventId, ConversationId), NodeError> {
        self.enqueue_file_channel_progress_expiring_if_inner(
            channel,
            path,
            kind,
            on_progress,
            expires_at_ms,
            Some(protection),
            authorize,
        )
        .await
    }

    async fn enqueue_file_channel_progress_expiring_if_inner(
        self: &Arc<Self>,
        channel: ConversationId,
        path: &Path,
        kind: FileKind,
        on_progress: impl FnMut(FileProgress) + Send + 'static,
        expires_at_ms: Option<u64>,
        protection: Option<MessageProtection>,
        mut authorize: impl FnMut(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError>
        + Send,
    ) -> Result<(EventId, ConversationId), NodeError> {
        authorize(&mut || Ok(()))?;
        self.await_channel_metadata(channel).await?;
        self.require_live_chat(channel)?;
        super::expiry_policy::validate_outgoing(expires_at_ms)?;
        {
            let book = self.channels.lock().expect("channels mutex not poisoned");
            let state = book
                .state(&channel)
                .ok_or_else(|| NodeError::Channel(format!("unknown channel {channel:?}")))?;
            if !self.channel_identity_is_current(state)? {
                return Err(NodeError::Channel("not an accepted channel member".into()));
            }
        }
        if protection.is_some() {
            validate_protected_image_path(path, kind)?;
        }
        let (mut manifest, file_conv) = self
            .stage_file_for_host_blocking(path, kind, on_progress, channel, None, expires_at_ms)
            .await?;
        if protection.is_some() {
            self.validate_staged_protected_image(&manifest)?;
            manifest.v2.name = format!(
                "protected-image.{}",
                path.extension().and_then(|s| s.to_str()).unwrap_or("img")
            );
        }
        super::expiry_policy::validate_outgoing(expires_at_ms)?;
        // Staging yielded while writing immutable chunks. Current group changes
        // may exceed the final synchronous admission turn's budget; finish them
        // through the existing async owner before attempting atomic acceptance.
        // A retired caller must not start that extra preparation work.
        authorize(&mut || Ok(()))?;
        self.await_channel_metadata(channel).await?;
        super::expiry_policy::validate_outgoing(expires_at_ms)?;
        if manifest.image_dimensions.is_some()
            && protection.is_none()
            && !self.confirm_channel_image_audience(channel).await
        {
            manifest.image_dimensions = None;
        }
        let id = self.enqueue_channel_payload_if(
            channel,
            crate::expiry::wrap(
                &crate::file::manifest::encode_image_frame(
                    protected_manifest_bytes(&manifest, protection),
                    manifest.image_dimensions.filter(|_| protection.is_none()),
                ),
                expires_at_ms,
            ),
            EventKind::FileManifest,
            None,
            &mut authorize,
        )?;
        if let Err(error) = self.queue_group_file_delivery(file_conv, id)
            && !matches!(error, LogError::StaleCursor)
        {
            // The manifest is already committed. The durable row scan retries
            // scheduling; a transient lookup failure must not reject its send.
            log::warn!("Group file scheduling deferred after storage failure: {error}");
        }
        Ok((id, file_conv))
    }

    /// Fan out an already accepted channel offer and its automatically permitted bytes.
    pub async fn flush_channel_file(
        self: &std::sync::Arc<Self>,
        channel: ConversationId,
        file: ConversationId,
    ) {
        self.flush_channel_file_with_confirmation(channel, file, None)
            .await;
    }

    /// Confirm the accepted file-message record independently of its chunks.
    /// Keep the compatibility flush above for callers without an acceptance ID.
    pub async fn flush_channel_file_record(
        self: &Arc<Self>,
        channel: ConversationId,
        file: ConversationId,
        manifest: EventId,
    ) {
        let confirming = match self.log.lock().expect("log lock").get(&manifest) {
            Ok(Some(event))
                if event.conversation_id == channel
                    && event.kind == EventKind::FileManifest
                    && event.author.user_id() == self.user_id() =>
            {
                Some(manifest)
            }
            _ => None,
        };
        self.flush_channel_file_with_confirmation(channel, file, confirming)
            .await;
    }

    async fn flush_channel_file_with_confirmation(
        self: &Arc<Self>,
        channel: ConversationId,
        file: ConversationId,
        confirming: Option<EventId>,
    ) {
        let members = self
            .channels
            .lock()
            .expect("channels lock")
            .state(&channel)
            .map(|state| state.recipient_members());
        let automatic_inline = match self.files.lock().expect("files lock").manifest(file) {
            Ok(manifest) => manifest.as_ref().is_some_and(|m| {
                super::media_store::automatic_inline_image(m)
                    || super::forwarding::inline_record(m, super::forwarding::IMAGE_RECORD)
            }),
            Err(error) => {
                log::warn!("channel file fanout deferred: {error}");
                return;
            }
        };
        if let Some(members) = members {
            // This owner retains the complete bounded network fanout. Keep its
            // future off callers' stacks without detaching work or admission.
            Box::pin(self.distribute_channel_file(
                channel,
                file,
                &members,
                automatic_inline,
                confirming,
            ))
            .await;
        }
    }

    /// Off-reactor wrapper around [`Node::stage_file`]: staging is a synchronous burst of
    /// disk reads + per-chunk AEAD + per-chunk encrypted-log appends/flushes, so run it on
    /// the blocking pool to keep it off a tokio worker (the receive/save path is offloaded
    /// the same way). The result is identical — just executed on a blocking thread.
    pub(in crate::node) async fn stage_file_blocking(
        self: &Arc<Self>,
        path: &Path,
        kind: FileKind,
        on_progress: impl FnMut(FileProgress) + Send + 'static,
    ) -> Result<(FileManifestV3, ConversationId), NodeError> {
        let permit = self
            .runtime_work
            .admit()
            .ok_or_else(|| NodeError::File("participant runtime is stopping".into()))?;
        let node = Arc::clone(self);
        let path = path.to_path_buf();
        // The async sender may be aborted during retirement. Keep admission in
        // the actual writer, whose blocking operation cannot be canceled.
        permit
            .spawn_blocking(move || node.stage_file(&path, kind, on_progress))
            .await
            .map_err(|e| NodeError::File(format!("stage join error: {e}")))?
            .into_inner()
    }

    /// Hash a profile-owned snapshot for direct delivery. Retaining the snapshot
    /// prevents later edits or replacement of the original path from being sent.
    pub(in crate::node) async fn stage_file_raw_blocking(
        self: &Arc<Self>,
        path: &Path,
        kind: FileKind,
        mode: crate::file::TransferMode,
        on_progress: impl FnMut(FileProgress) + Send + 'static,
    ) -> Result<(FileManifestV3, ConversationId, StagedRaw), NodeError> {
        let permit = self
            .runtime_work
            .admit()
            .ok_or_else(|| NodeError::File("participant runtime is stopping".into()))?;
        let node = Arc::clone(self);
        let path = path.to_path_buf();
        permit
            .spawn_blocking(move || node.stage_file_raw(&path, kind, mode, on_progress))
            .await
            .map_err(|e| NodeError::File(format!("stage raw join error: {e}")))?
            .into_inner()
    }

    pub(in crate::node) fn stage_file_raw(
        &self,
        path: &Path,
        kind: FileKind,
        mode: crate::file::TransferMode,
        mut on_progress: impl FnMut(FileProgress),
    ) -> Result<(FileManifestV3, ConversationId, StagedRaw), NodeError> {
        // Group sends already supply their packed source. Direct sends still
        // own the selected directory here, inside the bounded staging worker.
        let archive = if mode == crate::file::TransferMode::PlainTcp
            && kind == FileKind::File
            && path.is_dir()
        {
            Some(crate::file::directory::pack(path)?)
        } else {
            None
        };
        let source = archive.as_ref().map_or(path, |temp| temp.path());
        let file =
            std::fs::File::open(source).map_err(|e| NodeError::File(format!("open: {e}")))?;
        let size = file
            .metadata()
            .map_err(|e| NodeError::File(format!("stat file: {e}")))?
            .len();
        check_file_size(size, kind)?;
        let (name, mime) = if archive.is_some() {
            (
                crate::file::directory::archive_name(path)?,
                crate::file::directory::MIME.to_owned(),
            )
        } else {
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "file".to_string());
            let mime = mime_from_name(&name);
            (name, mime)
        };

        // Raw mode still carries a key/nonce in the manifest for wire compatibility,
        // but they are never used to encrypt chunk data.
        let key = FileKey::generate();
        let file_nonce = generate_file_nonce();
        let file_conv = crate::channel::new_channel_id();
        let mut reader = BufReader::new(file);
        let mut snapshot = self
            .prepare_raw_source()
            .map_err(|e| NodeError::File(format!("open snapshot: {e}")))?;
        let mixed = mode == crate::file::TransferMode::PlainTcp && kind == FileKind::File;
        let layout = if mixed {
            let layout = crate::file::snapshot_layout::SnapshotLayout::stage(
                &mut reader,
                size,
                &mut snapshot,
                || {
                    if self.runtime_work.is_closed() {
                        return Err(std::io::ErrorKind::Interrupted.into());
                    }
                    Ok(())
                },
            )
            .map_err(|e| NodeError::File(format!("prepare attachment layout: {e}")))?;
            reader = BufReader::new(
                snapshot
                    .reopen()
                    .map_err(|e| NodeError::File(format!("open staged ranges: {e}")))?,
            );
            Some(layout)
        } else {
            None
        };
        let size = if mixed {
            snapshot
                .as_file()
                .metadata()
                .map_err(|e| NodeError::File(format!("inspect snapshot: {e}")))?
                .len()
        } else {
            size
        };
        let chunk_size = if mode == crate::file::TransferMode::PlainTcp {
            crate::file::verified_ranges::chunk_bytes(size)
        } else {
            CHUNK_SIZE
        };
        let chunk_count = size.div_ceil(chunk_size as u64).max(1) as u32;
        let mut whole = Sha256::new();
        let mut chunk_hashes: Vec<[u8; 32]> = Vec::with_capacity(chunk_count as usize);
        let mut image_dimensions = None;
        let mut buf = vec![0u8; chunk_size];

        for index in 0..chunk_count {
            if self.runtime_work.is_closed() {
                return Err(NodeError::File("participant runtime is stopping".into()));
            }
            let n = read_full(&mut reader, &mut buf)
                .map_err(|e| NodeError::File(format!("read: {e}")))?;
            let expected = (size - u64::from(index) * chunk_size as u64).min(chunk_size as u64);
            if n as u64 != expected {
                return Err(NodeError::File("file size changed while preparing".into()));
            }
            let plain = &buf[..n];
            if index == 0
                && kind == FileKind::Media
                && size <= super::media_store::INLINE_IMAGE_LIMIT
                && !crate::file::sticker::is_sticker_name(&name)
            {
                image_dimensions = image_frame::display_dimensions(plain, &mime);
            }
            if !mixed {
                snapshot
                    .write_all(plain)
                    .map_err(|e| NodeError::File(format!("write snapshot: {e}")))?;
            }
            whole.update(plain);
            chunk_hashes.push(chunk_hash(plain));
            on_progress(FileProgress {
                done: index + 1,
                total: chunk_count,
            });
        }

        // Verify the file did not grow/shrink during hashing.
        if reader
            .get_ref()
            .metadata()
            .map_err(|e| NodeError::File(format!("stat source: {e}")))?
            .len()
            != size
        {
            return Err(NodeError::File("file size changed while preparing".into()));
        }

        let mut manifest = FileManifestV3 {
            image_dimensions,
            v2: FileManifestV2 {
                name,
                size,
                mime,
                checksum: whole.finalize().into(),
                file_key: *key.as_bytes(),
                file_nonce,
                file_conv,
                chunk_size: chunk_size as u32,
                chunk_count,
                chunk_hashes,
            },
            kind,
        };
        if mode == crate::file::TransferMode::PlainTcp {
            crate::file::verified_ranges::Binding::from_staged(&manifest.v2)
                .append_index(
                    std::io::BufWriter::new(&mut snapshot),
                    &manifest.v2.chunk_hashes,
                    &self.identity,
                )
                .map_err(|error| NodeError::File(format!("write snapshot index: {error}")))?;
            manifest.v2.chunk_hashes = Vec::new();
        }
        snapshot
            .as_file()
            .sync_all()
            .map_err(|error| NodeError::File(format!("sync direct attachment: {error}")))?;
        Ok((manifest, file_conv, StagedRaw { snapshot, layout }))
    }

    pub(in crate::node) async fn stage_file_for_host_blocking(
        self: &Arc<Self>,
        path: &Path,
        kind: FileKind,
        mut on_progress: impl FnMut(FileProgress) + Send + 'static,
        host: ConversationId,
        account: Option<String>,
        deadline: Option<u64>,
    ) -> Result<(FileManifestV3, ConversationId), NodeError> {
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("");
        if !crate::file::sticker::is_sticker_name(name) {
            return self.stage_file_blocking(path, kind, on_progress).await;
        }
        let permit = self
            .runtime_work
            .admit()
            .ok_or_else(|| NodeError::File("participant runtime is stopping".into()))?;
        let node = Arc::clone(self);
        let path = path.to_path_buf();
        permit
            .spawn_blocking(move || {
                let bytes = super::sticker_media::snapshot(&path, kind)?
                    .ok_or_else(|| NodeError::InvalidInput("invalid sticker name".into()))?;
                let name = path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .unwrap_or("");
                if let Some(manifest) =
                    node.reusable_sticker(host, account.as_deref(), name, &bytes, deadline)?
                {
                    on_progress(FileProgress {
                        done: manifest.v2.chunk_count,
                        total: manifest.v2.chunk_count,
                    });
                    let file = manifest.v2.file_conv;
                    return Ok((manifest, file));
                }
                node.stage_sticker_snapshot(name, &bytes, on_progress, &mut |_, _| {})
            })
            .await
            .map_err(|error| NodeError::File(format!("stage join error: {error}")))?
            .into_inner()
    }

    /// Stream `path` from disk, sealing each `CHUNK_SIZE` piece (deterministic-nonce v2
    /// AEAD) into a fresh per-file conversation as one chunk event, hashing each chunk
    /// (and the whole file) as we go. Never holds more than one chunk in memory.
    /// Returns the (unsealed) v2 manifest; the caller seals + posts it into the conv.
    pub(in crate::node) fn stage_file(
        &self,
        path: &Path,
        kind: FileKind,
        on_progress: impl FnMut(FileProgress),
    ) -> Result<(FileManifestV3, ConversationId), NodeError> {
        self.stage_file_with_chunks(path, kind, on_progress, &mut |_, _| {})
    }

    pub(in crate::node) fn stage_file_with_chunks(
        &self,
        path: &Path,
        kind: FileKind,
        on_progress: impl FnMut(FileProgress),
        on_sealed_chunk: &mut dyn FnMut(u32, &[u8]),
    ) -> Result<(FileManifestV3, ConversationId), NodeError> {
        if let Some(bytes) = super::sticker_media::snapshot(path, kind)? {
            let name = path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("");
            return self.stage_sticker_snapshot(name, &bytes, on_progress, on_sealed_chunk);
        }
        if path.is_dir() {
            let archive = crate::file::directory::pack(path)?;
            let name = crate::file::directory::archive_name(path)?;
            return self.stage_regular_file(
                archive.path(),
                FileKind::File,
                on_progress,
                Some((name, crate::file::directory::MIME)),
                on_sealed_chunk,
            );
        }
        self.stage_regular_file(path, kind, on_progress, None, on_sealed_chunk)
    }

    pub(super) fn stage_regular_file(
        &self,
        path: &Path,
        kind: FileKind,
        mut on_progress: impl FnMut(FileProgress),
        directory: Option<(String, &str)>,
        on_sealed_chunk: &mut dyn FnMut(u32, &[u8]),
    ) -> Result<(FileManifestV3, ConversationId), NodeError> {
        let file = std::fs::File::open(path).map_err(|e| NodeError::File(format!("open: {e}")))?;
        let size = file
            .metadata()
            .map_err(|e| NodeError::File(format!("stat file: {e}")))?
            .len();
        let name = directory.as_ref().map_or_else(
            || {
                path.file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "file".to_string())
            },
            |(name, _)| name.clone(),
        );
        let mime = directory.map_or_else(|| mime_from_name(&name), |(_, mime)| mime.to_string());

        let kind = encrypted_send_kind(kind, &mime, size);
        check_file_size(size, kind)?;

        // MFM3 carries one hash per chunk. Its existing positional wire format
        // must fit a sync frame, even when the declared file size is supported.
        // Estimate from an empty hash list before reading or staging any chunks.
        let prospective = FileManifestV3 {
            image_dimensions: None,
            v2: FileManifestV2 {
                name: name.clone(),
                size,
                mime: mime.clone(),
                checksum: [0; 32],
                file_key: [0; 32],
                file_nonce: [0; 8],
                file_conv: ConversationId::new([0; 32]),
                chunk_size: CHUNK_SIZE as u32,
                chunk_count: chunk_count_for(size),
                chunk_hashes: vec![],
            },
            kind,
        };
        let compact = compact_manifest_needed(&self.identity, &prospective)?;

        let key = FileKey::generate();
        let file_nonce = generate_file_nonce();
        let file_conv = crate::channel::new_channel_id();
        let chunk_count = chunk_count_for(size);

        let mut unpublished = UnpublishedFile::new(self, file_conv);
        let mut reader = BufReader::new(file);
        let mut whole = Sha256::new();
        let mut chunk_hashes: Vec<[u8; 32]> = if compact {
            Vec::new()
        } else {
            Vec::with_capacity(chunk_count as usize)
        };
        let mut image_dimensions = None;
        let mut buf = vec![0u8; CHUNK_SIZE];

        let mut staged_chain = ChunkChain::default();
        let mut batch = Vec::with_capacity(crate::eventlog::repository::STAGING_BATCH);
        let mut produce =
            |emit: &mut dyn FnMut(u32, Vec<u8>) -> Result<(), NodeError>| -> Result<(), NodeError> {
                for index in 0..chunk_count {
                    if self.runtime_work.is_closed() {
                        return Err(NodeError::File("participant runtime is stopping".into()));
                    }
                    let n = read_full(&mut reader, &mut buf)
                        .map_err(|e| NodeError::File(format!("read: {e}")))?;
                    let expected =
                        (size - u64::from(index) * CHUNK_SIZE as u64).min(CHUNK_SIZE as u64);
                    if n as u64 != expected {
                        return Err(NodeError::File("file size changed while preparing".into()));
                    }
                    let plain = &buf[..n];
                    if index == 0
                        && kind == FileKind::Media
                        && size <= super::media_store::INLINE_IMAGE_LIMIT
                        && !crate::file::sticker::is_sticker_name(&name)
                    {
                        image_dimensions = image_frame::display_dimensions(plain, &mime);
                    }
                    whole.update(plain);
                    if !compact {
                        chunk_hashes.push(chunk_hash(plain));
                    }
                    let sealed = seal_chunk_indexed(&key, &file_nonce, index, plain)
                        .map_err(|e| NodeError::File(format!("chunk seal: {e}")))?;
                    emit(index, sealed)?;
                }
                Ok(())
            };
        let mut persist = |index: u32, sealed: Vec<u8>| -> Result<(), NodeError> {
            if self.runtime_work.is_closed() {
                return Err(NodeError::File("participant runtime is stopping".into()));
            }
            on_sealed_chunk(index, &sealed);
            batch.push(sealed);
            if index == 0
                || batch.len() == crate::eventlog::repository::STAGING_BATCH
                || index + 1 == chunk_count
            {
                let first_done = index + 2 - batch.len() as u32;
                self.append_staged_chunks(file_conv, &mut batch, &mut staged_chain)?;
                for done in first_done..=index + 1 {
                    on_progress(FileProgress {
                        done,
                        total: chunk_count,
                    });
                }
            }
            Ok(())
        };
        if chunk_count > 256 {
            // Overlap sequential reads, hashing and sealing with durable batch writes.
            // Dropping rx on a consumer error also wakes a blocked producer.
            std::thread::scope(|scope| -> Result<(), NodeError> {
                let (tx, rx) = std::sync::mpsc::sync_channel(2);
                let producer = std::thread::Builder::new()
                    .name("attachment-reader".into())
                    .spawn_scoped(scope, move || {
                        produce(&mut |index, bytes| {
                            tx.send((index, bytes))
                                .map_err(|_| NodeError::File("attachment writer stopped".into()))
                        })
                    })
                    .map_err(|e| NodeError::File(format!("start attachment reader: {e}")))?;
                let stored = rx
                    .into_iter()
                    .try_for_each(|(index, bytes)| persist(index, bytes));
                let read = producer
                    .join()
                    .map_err(|_| NodeError::File("attachment reader stopped".into()))?;
                stored.and(read)
            })?;
        } else {
            produce(&mut persist)?;
        }

        if reader
            .get_ref()
            .metadata()
            .map_err(|e| NodeError::File(format!("stat source: {e}")))?
            .len()
            != size
            || read_full(&mut reader, &mut [0])
                .map_err(|e| NodeError::File(format!("read: {e}")))?
                != 0
        {
            return Err(NodeError::File("file size changed while preparing".into()));
        }

        {
            let mut delivery = self.delivery.lock().expect("delivery lock");
            let log = self.log.lock().expect("log lock");
            delivery.remember_staged_chain(file_conv, staged_chain, &log)?;
        }

        let manifest = FileManifestV3 {
            image_dimensions,
            v2: FileManifestV2 {
                name,
                size,
                mime,
                checksum: whole.finalize().into(),
                file_key: *key.as_bytes(),
                file_nonce,
                file_conv,
                chunk_size: CHUNK_SIZE as u32,
                chunk_count,
                chunk_hashes,
            },
            kind,
        };
        if kind == FileKind::Media {
            // The camera/import path may already have changed. Archive the exact
            // staged bytes before publishing the card or releasing its source.
            let prepared = self.prepare_chat_media(&outgoing_manifest(&manifest))?;
            self.media
                .publish_prepared(prepared)
                .map_err(|error| NodeError::File(format!("publish media: {error}")))?;
        }
        unpublished.retain();
        Ok((manifest, file_conv))
    }

    pub(in crate::node) fn validate_staged_protected_image(
        &self,
        manifest: &FileManifestV3,
    ) -> Result<(), NodeError> {
        let manifest = outgoing_manifest(manifest);
        if !super::media_store::automatic_inline_image(&manifest) {
            return Err(NodeError::InvalidInput(
                "protected media must be a supported raster image within 16 MiB".into(),
            ));
        }
        let first = self
            .chunk_ids(manifest.file_conv())?
            .next()
            .transpose()?
            .ok_or_else(|| NodeError::File("staged image unavailable".into()))?;
        let ciphertext = self.chunk_ciphertext(first)?;
        let bytes = open_chunk_for(&manifest, 0, &ciphertext)
            .map_err(|_| NodeError::File("staged image unavailable".into()))?;
        if !super::media_store::raster_signature_matches(manifest.mime(), &bytes) {
            return Err(NodeError::InvalidInput(
                "protected image signature differs from media type".into(),
            ));
        }
        Ok(())
    }

    fn file_is_protected(&self, file: ConversationId) -> Result<bool, NodeError> {
        Ok(self
            .files
            .lock()
            .expect("files lock")
            .manifest(file)?
            .is_some_and(|m| m.protection().is_some()))
    }

    fn reject_protected_file(&self, file: ConversationId) -> Result<(), NodeError> {
        if self.file_is_protected(file)? {
            return Err(NodeError::Authorization(
                "protected image requires an exact authorized reveal".into(),
            ));
        }
        Ok(())
    }

    /// Derived, ephemeral ordinary image bytes. Original storage and save remain unchanged.
    pub fn read_media_preview(&self, file_conv: ConversationId) -> Result<Vec<u8>, NodeError> {
        let check = || -> Result<crate::file::AnyManifest, NodeError> {
            let manifest = self
                .files
                .lock()
                .expect("files lock")
                .manifest(file_conv)?
                .ok_or_else(|| NodeError::File("unknown preview file".into()))?;
            if manifest.size() > super::media_store::INLINE_IMAGE_LIMIT
                || crate::file::sticker::is_sticker_name(manifest.name())
            {
                return Err(NodeError::File("preview input budget or type".into()));
            }
            if manifest.protection().is_some()
                || self.hidden_received_file(file_conv)?
                || matches!(
                    self.attachment_consent_status(file_conv)?,
                    Some(super::ReceiveDecision::Pending | super::ReceiveDecision::Declined)
                )
            {
                return Err(NodeError::Authorization("preview unavailable".into()));
            }
            Ok(manifest)
        };
        let manifest = check()?;
        let bytes = match self.read_media_checked(file_conv)? {
            Some(bytes) => bytes,
            None => self.read_file(file_conv)?,
        };
        let preview = bounded_static_preview(&bytes)?;
        self.check_attachment_recall(file_conv, None)?;
        if !same_file_transfer(&manifest, &check()?) {
            return Err(NodeError::Authorization("preview source changed".into()));
        }
        Ok(preview)
    }

    /// Read durable chat-media bytes for `file_conv` from the media store, for inline
    /// display. Returns `None` if no media is stored (e.g. a generic attachment, or media
    /// not yet received-complete). This is the DURABLE display path — distinct from
    /// [`Node::read_file`], which reassembles the transient chunks (gone after prune).
    pub fn read_media(&self, file_conv: ConversationId) -> Option<Vec<u8>> {
        self.read_media_checked(file_conv).unwrap_or_else(|error| {
            log::warn!("media read deferred: {error}");
            None
        })
    }

    pub fn read_media_checked(
        &self,
        file_conv: ConversationId,
    ) -> Result<Option<Vec<u8>>, NodeError> {
        // Cleanup retires manifest metadata before removing the encrypted blob.
        // Missing policy metadata must never turn a protected image into ordinary media.
        let Some(manifest) = self.files.lock().expect("files lock").manifest(file_conv)? else {
            return Ok(None);
        };
        if manifest.protection().is_some() || self.hidden_received_file(file_conv)? {
            return Ok(None);
        }
        self.check_attachment_recall(file_conv, None)?;
        let Some(bytes) = self.media.read(file_conv) else {
            return Ok(None);
        };
        if crate::file::sticker::is_sticker_name(manifest.name()) {
            if bytes.len() as u64 != manifest.size() || file_checksum(&bytes) != manifest.checksum()
            {
                return Ok(None);
            }
            if super::sticker_media::validate(manifest.name(), manifest.mime(), &bytes).is_err() {
                return Ok(None);
            }
        }
        self.check_attachment_recall(file_conv, None)?;
        Ok(Some(bytes))
    }

    /// Whether durable media bytes for `file_conv` exist (drives the UI's store-vs-chunk
    /// fallback). True only for media files that have been received-complete (or sent).
    pub fn has_media(&self, file_conv: ConversationId) -> bool {
        self.media.contains(file_conv)
    }

    pub fn media_migration_warning(&self) -> bool {
        self.media.migration_warning()
    }

    /// Receive-complete persist for MEDIA: if `file_conv` is a media file (image/video by
    /// name) we hold ALL chunks of but haven't yet copied into the durable media store,
    /// stream verified chunks into encrypted storage. After this the media is durable,
    /// so its transient chunks follow the existing reclamation policy. A no-op for a
    /// generic attachment (never stored) or an incomplete file. Returns true when it
    /// persists media or the completion/reclamation owner reports completion.
    /// Stored bytes are not rewritten; reclamation remains best-effort.
    pub(in crate::node) fn persist_media_if_complete(&self, file_conv: ConversationId) -> bool {
        // Decide media-vs-attachment by the sender's INTENT (manifest kind); for legacy
        // manifests with no kind, fall back to the filename heuristic. Only media is copied
        // to the durable store; an attachment keeps the chunks + manual-save flow.
        let manifest = {
            let files = self.files.lock().expect("files mutex not poisoned");
            match files.manifest(file_conv) {
                Ok(Some(manifest)) => manifest,
                Ok(None) => return false,
                Err(error) => {
                    log::warn!("media completion lookup deferred: {error}");
                    return false;
                }
            }
        };
        if !crate::node::media_store::manifest_is_media(&manifest) {
            return false; // attachment — never written to the media store
        }
        let locally_complete = match self.local_media_recovery_complete(file_conv) {
            Ok(complete) => complete,
            Err(error) => {
                log::warn!("media recovery lookup deferred: {error}");
                return false;
            }
        };
        if locally_complete {
            if let Err(error) = self.complete_sticker_aliases(file_conv) {
                log::warn!("sticker completion deferred: {error}");
                return false;
            }
            let pending = match self.pending_sticker_aliases(file_conv) {
                Ok(pending) => pending,
                Err(error) => {
                    log::warn!("sticker completion deferred: {error}");
                    return false;
                }
            };
            if !pending {
                return self
                    .commit_file_completion(file_conv, &[])
                    .unwrap_or_else(|error| {
                        log::warn!("media reclamation deferred: {error}");
                        false
                    });
            }
        }
        let candidates = match self.completion_candidates(file_conv) {
            Ok(candidates) => candidates,
            Err(error) => {
                log::warn!("media completion lookup deferred: {error}");
                return false;
            }
        };
        if let Err(error) = self.store_received_media(&manifest) {
            log::debug!("media persistence deferred: {error}");
            return false;
        }
        if let Err(error) = self.commit_file_completion(file_conv, &candidates) {
            log::warn!("media reclamation deferred: {error}");
            return false;
        }
        true
    }

    fn prepare_chat_media(
        &self,
        manifest: &AnyManifest,
    ) -> Result<super::media_store::PreparedMediaWrite, NodeError> {
        let file = manifest.file_conv();
        let mut reader = chunks::PlaintextChunks::new(self, manifest)?;
        let prepared = self
            .media
            .prepare_from_reader_if(file, manifest.name(), &mut reader, manifest.size(), || {
                if self.runtime_work.is_closed() {
                    return Err(std::io::Error::other("participant runtime is stopping"));
                }
                Ok(())
            })
            .map_err(|error| NodeError::File(format!("prepare media: {error}")))?;
        reader
            .finish()
            .map_err(|error| NodeError::File(format!("verify media: {error}")))?;
        Ok(prepared)
    }

    fn store_received_media(&self, manifest: &AnyManifest) -> Result<(), NodeError> {
        let file = manifest.file_conv();
        if self.expired_received_file(file)? {
            return Err(NodeError::File("file expired".into()));
        }
        if crate::file::sticker::is_sticker_name(manifest.name()) {
            // Sticker image admission has its own small established size cap.
            // Preserve that decoded-format check before publication.
            self.read_file_internal(file)?;
        }
        let prepared = self.prepare_chat_media(manifest)?;
        // File-row deletion and media maintenance use this same reference lock.
        // A changed/deleted accepted manifest cannot publish prepared bytes.
        let _rows = self.received_files.lock().expect("received files lock");
        let files = self.files.lock().expect("files lock");
        if files.manifest(file)?.as_ref() != Some(manifest) {
            return Err(NodeError::File(
                "file changed during media preparation".into(),
            ));
        }
        self.media
            .publish_prepared(prepared)
            .map_err(|error| NodeError::File(format!("publish media: {error}")))?;
        Ok(())
    }

    /// How many chunks of `file_conv` we hold vs. how many the manifest expects.
    /// `None` if the manifest hasn't synced yet. Drives resume + progress in the UI.
    pub fn file_progress(
        &self,
        file_conv: ConversationId,
    ) -> Result<Option<FileProgress>, NodeError> {
        let Some(manifest) = self.active_attachment_manifest(file_conv)? else {
            return Ok(None);
        };
        let mut progress = self.retained_attachment_progress(&manifest)?;
        if progress.done < progress.total
            && manifest.transfer_mode().is_encrypted()
            && self
                .managed_media_for_export(file_conv, &manifest)?
                .is_some()
        {
            progress.done = progress.total;
        }
        Ok(Some(progress))
    }

    pub(super) fn record_attachment_relay_notice(
        &self,
        file: ConversationId,
        notice: AttachmentRelayNotice,
    ) {
        let changed = self
            .attachment_relay_notices
            .lock()
            .expect("file relay notices lock")
            .record(file, notice, std::time::Instant::now());
        if changed {
            self.note_file_progress_change();
        }
    }

    /// Reuse the visible-file snapshot. Read bounded local metadata and never
    /// probe a relay or expose recipient identities to the renderer.
    pub fn attachment_card_status(
        &self,
        file: ConversationId,
    ) -> Result<Option<AttachmentCardStatus>, NodeError> {
        let Some(manifest) = self.active_attachment_manifest(file)? else {
            return Ok(None);
        };
        let transfer_mode = manifest.transfer_mode();
        let mut progress = self.retained_attachment_progress(&manifest)?;
        let mut ready = progress.done == progress.total;
        if !ready
            && (transfer_mode.is_encrypted() || manifest.protection().is_none())
            && self.managed_media_for_export(file, &manifest)?.is_some()
        {
            ready = true;
            if transfer_mode.is_encrypted() {
                progress.done = progress.total;
            }
        }

        // The policy belongs to a signed offer. The header supplies its
        // timestamp and message expiry without loading the manifest body again.
        let short_custody_deadline_ms = if transfer_mode != crate::file::TransferMode::Raw
            && manifest.size() > crate::postoffice::LARGE_ATTACHMENT_BYTES
        {
            let headers = self
                .received_files
                .lock()
                .expect("files lock")
                .file_headers(
                    &file,
                    None,
                    super::transcript_repository::TranscriptPageLimit::new(2, 1024)?,
                )?;
            let mut deadlines = headers.rows.iter().filter_map(|header| {
                crate::postoffice::short_attachment_deadline_ms(
                    manifest.size(),
                    header.wall_clock,
                    header.deadline,
                )
                .map(|deadline| {
                    if transfer_mode.is_encrypted() {
                        deadline / 1000 * 1000
                    } else {
                        deadline
                    }
                })
            });
            deadlines
                .next()
                .filter(|first| headers.next.is_none() && deadlines.all(|other| other == *first))
        } else {
            None
        };
        let book = self.files.lock().expect("files lock").clone();
        let author = Author::from_ed25519(self.identity.public().ed25519_pub);
        let (custody_confirmed, outgoing) = book.custody_dispatch_status(file, &author)?;
        let group_custody_pending = outgoing.is_some_and(|offer| self.group_custody_pending(offer));
        let receive_bytes_needed = if ready || outgoing.is_some() {
            0
        } else {
            self.receive_bytes_needed(&manifest, progress.done)
        };
        Ok(Some(AttachmentCardStatus {
            receive_bytes_needed,
            progress,
            ready: ready && manifest.protection().is_none(),
            transfer_mode,
            short_custody_deadline_ms,
            short_custody_elapsed: short_custody_deadline_ms
                .is_some_and(|deadline| deadline <= self.expiry_now()),
            custody_confirmed,
            group_custody_pending,
            relay_notice: self
                .attachment_relay_notices
                .lock()
                .expect("file relay notices lock")
                .get(file, std::time::Instant::now()),
        }))
    }

    pub(in crate::node) fn active_attachment_manifest(
        &self,
        file: ConversationId,
    ) -> Result<Option<AnyManifest>, NodeError> {
        if self.expired_received_file(file)? {
            return Ok(None);
        }
        Ok(self.files.lock().expect("files lock").manifest(file)?)
    }

    /// A retained count is a sequence cursor only for an intact original-author prefix.
    pub(in crate::node) fn signed_attachment_prefix(
        &self,
        file: ConversationId,
        author: Author,
        total: u32,
    ) -> Result<Option<(u32, Option<EventId>)>, LogError> {
        let log = self.log.lock().expect("log lock");
        let (count, last) = log.count_and_last_id(&file)?;
        if count > u64::from(total) || total == 0 {
            return Ok(None);
        }
        if count != 0 {
            let repo = log.repository()?;
            if !repo.history_sync_binding(&file)?.fresh_appends(count)
                || repo
                    .authored_header(&file, author, count)?
                    .is_none_or(|header| {
                        Some(header.id) != last || header.kind != EventKind::Message
                    })
            {
                return Ok(None);
            }
        }
        Ok(Some((count as u32, last)))
    }

    pub(super) fn retained_attachment_progress(
        &self,
        manifest: &AnyManifest,
    ) -> Result<FileProgress, LogError> {
        let file = manifest.file_conv();
        let total = manifest.chunk_count();
        let done = if manifest.transfer_mode().is_encrypted() {
            self.log
                .lock()
                .expect("log lock")
                .count_kind(&file, EventKind::Message)?
                .min(u64::from(total)) as u32
        } else {
            use super::session::raw_file::RawReceiveStore as _;
            let store = super::raw_receive_store::NodeRawReceiveStore::new(self.storage.clone());
            if store.completed_cache_available(&self.raw_receive_claims, file) {
                total
            } else {
                let bits = store.bitmap(file).unwrap_or_default();
                // Only publication can expose terminal progress.
                mesh_blob::bitmap::count(&bits, total).min(total.saturating_sub(1))
            }
        };
        Ok(FileProgress { done, total })
    }

    pub(in crate::node) fn migration_attachment_available(
        &self,
        card: &AnyManifest,
    ) -> Result<bool, NodeError> {
        let file = card.file_conv();
        if self.expired_received_file(file)?
            || matches!(
                self.attachment_consent_status(file)?,
                Some(super::ReceiveDecision::Pending | super::ReceiveDecision::Declined)
            )
        {
            return Ok(false);
        }
        let Some(active) = self.active_attachment_manifest(file)? else {
            return Ok(false);
        };
        if active.protection().is_some() || !same_file_transfer(card, &active) {
            return Ok(false);
        }
        self.file_ready_to_save(file)
    }

    /// The stopped profile owns these sources. Never commit a download or reclaim
    /// chunks during export. SnapshotWriter verifies the original length and hash.
    pub(in crate::node) fn copy_migration_attachment(
        &self,
        card: &AnyManifest,
        sink: &mut impl Write,
    ) -> Result<(), NodeError> {
        let file = card.file_conv();
        let io = |error: std::io::Error| NodeError::File(error.to_string());
        if !card.transfer_mode().is_encrypted()
            && let Some(path) =
                super::raw_receive_store::NodeRawReceiveStore::new(self.storage.clone())
                    .completed_cache_path(&self.raw_receive_claims, file)
        {
            let mut input = std::fs::File::open(path).map_err(io)?;
            if let Some(layout) = card.snapshot_layout() {
                layout.restore(&mut input, sink, || Ok(())).map_err(io)?;
            } else {
                std::io::copy(&mut input, sink).map_err(io)?;
            }
            return Ok(());
        }
        let chunks = self.chunk_ids(file)?;
        if chunks.total != u64::from(card.chunk_count()) {
            self.media.copy_decrypted(file, sink).map_err(io)?;
            return Ok(());
        }
        let mut source = chunks::PlaintextChunks::new(self, card)?;
        std::io::copy(&mut source, sink).map_err(io)?;
        source.finish().map_err(io)?;
        Ok(())
    }

    /// Whether a save can attempt current chunks or a retained managed-media copy.
    /// Historical exports alone do not imply that this node still holds the bytes.
    /// This bounded metadata/path check does not read content: save verifies the
    /// complete managed copy's size and checksum on the blocking export path.
    pub fn file_ready_to_save(&self, file_conv: ConversationId) -> Result<bool, NodeError> {
        let Some(manifest) = self.active_attachment_manifest(file_conv)? else {
            return Ok(false);
        };
        if manifest.protection().is_some() {
            return Ok(false);
        }
        let progress = self.retained_attachment_progress(&manifest)?;
        Ok(progress.done == progress.total
            || self
                .managed_media_for_export(file_conv, &manifest)?
                .is_some())
    }

    /// Sample once per visible batch, never once per chunk or completed card.
    pub fn attachment_volume_available(&self) -> Result<u64, LogError> {
        let missing_volume = || {
            std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "participant attachment volume unavailable",
            )
        };
        let storage = self
            .storage
            .participant_database()
            .ok_or_else(missing_volume)?;
        let directory = storage.storage_path().parent().ok_or_else(missing_volume)?;
        Ok(crate::storage::space::available_bytes(directory)?)
    }

    fn receive_bytes_needed(&self, manifest: &AnyManifest, done: u32) -> u64 {
        let remaining = u64::from(manifest.chunk_count().saturating_sub(done));
        if remaining == 0 {
            return 0;
        }
        let required = if manifest.transfer_mode().is_encrypted() {
            let payload = remaining
                .saturating_mul(u64::from(
                    manifest.chunk_size().unwrap_or(CHUNK_SIZE as u32),
                ))
                .min(manifest.size());
            let signed = estimated_signed_attachment_storage(payload, remaining);
            if super::media_store::manifest_is_media(manifest) {
                signed.saturating_add(super::media_store::encrypted_size(manifest.size()))
            } else {
                signed
            }
        } else {
            let store = super::raw_receive_store::NodeRawReceiveStore::new(self.storage.clone());
            store
                .unreserved_bytes(manifest)
                .saturating_add(u64::from(manifest.chunk_count()).div_ceil(8))
        };
        required.saturating_add(4 * 1024 * 1024)
    }

    /// Never hold consent or file book locks across filesystem I/O.
    pub(super) fn check_attachment_space(&self, manifest: &AnyManifest) -> Result<(), LogError> {
        let progress = self.retained_attachment_progress(manifest)?;
        let needed = self.receive_bytes_needed(manifest, progress.done);
        if needed > 0
            && let Err(error) =
                crate::storage::space::check(self.attachment_volume_available()?, needed)
        {
            self.note_file_progress_change();
            return Err(error.into());
        }
        Ok(())
    }

    pub(in crate::node) fn encrypted_attachment_receive_available(
        &self,
        file: ConversationId,
    ) -> Result<bool, LogError> {
        let manifest = self.files.lock().expect("files lock").manifest(file)?;
        let Some(manifest) = manifest else {
            return Ok(false);
        };
        if !manifest.transfer_mode().is_encrypted() {
            return Ok(true);
        }
        match self.check_attachment_space(&manifest) {
            Err(LogError::Io(e)) if e.kind() == std::io::ErrorKind::StorageFull => Ok(false),
            result => result.map(|()| true),
        }
    }

    /// Reassemble + verify a received file into its decrypted bytes (whole, in memory
    /// — used for inline image preview). Errors if the manifest is unknown, not all
    /// chunks have synced, or verification fails. For large files prefer
    /// [`Node::save_file`], which streams to disk.
    pub fn read_file(&self, file_conv: ConversationId) -> Result<Vec<u8>, NodeError> {
        self.reject_protected_file(file_conv)?;
        if self.history_hidden_through().is_some() && self.hidden_received_file(file_conv)? {
            return Err(NodeError::File("file expired".into()));
        }
        self.check_attachment_recall(file_conv, None)?;
        let bytes = self.read_file_internal(file_conv)?;
        self.check_attachment_recall(file_conv, None)?;
        Ok(bytes)
    }

    pub(in crate::node) fn read_file_internal(
        &self,
        file_conv: ConversationId,
    ) -> Result<Vec<u8>, NodeError> {
        if self.expired_received_file(file_conv)? {
            return Err(NodeError::File("file expired".into()));
        }
        let manifest = self
            .files
            .lock()
            .expect("files mutex not poisoned")
            .manifest(file_conv)?
            .ok_or_else(|| NodeError::File("unknown file".into()))?;
        if manifest.original_size() > super::media_store::MAX_INLINE_MEDIA_BYTES {
            return Err(NodeError::File(
                "file exceeds inline read budget; save it to disk".into(),
            ));
        }
        if let Some(layout) = manifest.snapshot_layout() {
            let store = super::raw_receive_store::NodeRawReceiveStore::new(self.storage.clone());
            let path = store
                .completed_cache_path(&self.raw_receive_claims, file_conv)
                .ok_or_else(|| NodeError::File("attachment snapshot unavailable".into()))?;
            let mut snapshot = std::fs::File::open(path)
                .map_err(|error| NodeError::File(format!("open attachment snapshot: {error}")))?;
            let mut bytes = Vec::new();
            layout
                .restore(&mut snapshot, &mut bytes, || Ok(()))
                .map_err(|error| NodeError::File(format!("restore attachment: {error}")))?;
            return Ok(bytes);
        }
        let chunks = self.chunk_ids(file_conv)?;
        if chunks.total != u64::from(manifest.chunk_count()) {
            return Err(NodeError::File(format!(
                "file incomplete: {}/{} chunks",
                chunks.total,
                manifest.chunk_count()
            )));
        }
        let mut out = Vec::new();
        for (i, id) in chunks.enumerate() {
            let ciphertext = self.chunk_ciphertext(id?)?;
            let plain = open_chunk_for(&manifest, i as u32, &ciphertext)
                .map_err(|e| NodeError::File(format!("open chunk {i}: {e}")))?;
            if (out.len() as u64).saturating_add(plain.len() as u64) > manifest.size() {
                return Err(NodeError::File("file size mismatch".into()));
            }
            out.extend_from_slice(&plain);
        }
        if out.len() as u64 != manifest.size() {
            return Err(NodeError::File("file size mismatch".into()));
        }
        if file_checksum(&out) != manifest.checksum() {
            return Err(NodeError::File("checksum mismatch".into()));
        }
        super::sticker_media::validate(manifest.name(), manifest.mime(), &out)?;
        Ok(out)
    }

    /// Save a received file into `dir`, deriving the filename from the (remote-supplied)
    /// manifest name. The name is sanitized — directory components stripped, traversal /
    /// absolute / drive prefixes rejected, OS-illegal chars legalized — and the final
    /// path is confirmed to stay within `dir`, de-duplicating with a `name (N).ext`
    /// counter so two saves never clobber. Returns the actual path written.
    ///
    /// This is the safe entry point for a directory-based "save to Downloads" flow:
    /// the caller supplies a TRUSTED directory and the file's own name is never trusted
    /// to escape it.
    pub fn save_file_into_dir(
        &self,
        file_conv: ConversationId,
        dir: &Path,
    ) -> Result<std::path::PathBuf, NodeError> {
        self.check_attachment_export(file_conv)?;
        let manifest = self
            .files
            .lock()
            .expect("files mutex not poisoned")
            .manifest(file_conv)?
            .ok_or_else(|| NodeError::File("unknown file".into()))?;
        if manifest.mime() == crate::file::directory::MIME {
            return crate::file::directory::save(self, file_conv, dir, &manifest);
        }
        let dest =
            crate::util::savename::safe_save_path(dir, manifest.name()).ok_or_else(|| {
                NodeError::File("could not place file safely within directory".into())
            })?;
        self.save_file_progress(file_conv, &dest, |_| {})?;
        Ok(dest)
    }

    /// Save a received file to `dest`, streaming chunk-by-chunk so the whole file is
    /// never buffered. Stages in the destination directory, verifying payload integrity on the
    /// way and the whole-file checksum at the end, then atomically renames into place.
    /// Legacy v1 chunks also stream; their whole-file checksum authenticates the result.
    pub fn save_file(&self, file_conv: ConversationId, dest: &Path) -> Result<(), NodeError> {
        self.save_file_progress(file_conv, dest, |_| {})
    }

    /// [`Node::save_file`] with a progress callback (one call per written chunk, plus a
    /// terminal `done == total`).
    pub fn save_file_progress(
        &self,
        file_conv: ConversationId,
        dest: &Path,
        on_progress: impl FnMut(FileProgress),
    ) -> Result<(), NodeError> {
        self.check_attachment_export(file_conv)?;
        self.save_file_progress_inner(file_conv, dest, on_progress, true)
    }

    /// Directory extraction must succeed before chunk reclamation. Keep the verified
    /// archive recoverable if disk space or archive validation fails afterward.
    pub(crate) fn save_directory_archive(
        &self,
        file_conv: ConversationId,
        dest: &Path,
    ) -> Result<(), NodeError> {
        self.save_file_progress_inner(file_conv, dest, |_| {}, false)
    }

    pub(crate) fn complete_directory_save(
        &self,
        file_conv: ConversationId,
    ) -> Result<(), NodeError> {
        let candidates = self.completion_candidates(file_conv)?;
        self.commit_file_completion(file_conv, &candidates)?;
        Ok(())
    }

    /// Revalidate the source of a failed export while excluding replacement.
    /// Persist a new download ticket before discarding its derived bytes.
    fn recover_damaged_plain_cache(
        &self,
        store: &super::raw_receive_store::NodeRawReceiveStore,
        manifest: &AnyManifest,
    ) -> Result<(), NodeError> {
        use super::raw_receive_store::RawReceiveTurn;
        let file = manifest.file_conv();
        let Some(repair) =
            RawReceiveTurn::try_acquire_repair(&self.raw_receive_claims, store, file)
        else {
            return Ok(());
        };
        let Some(source) = store.completed_path(file) else {
            return Ok(());
        };
        let mut body = std::fs::File::open(source)
            .map_err(|err| NodeError::File(format!("open retained attachment: {err}")))?;
        let mut checksum = Sha256::new();
        let length = std::io::copy(&mut body, &mut checksum)
            .map_err(|err| NodeError::File(format!("validate retained attachment: {err}")))?;
        drop(body);
        let actual: [u8; 32] = checksum.finalize().into();
        if length == manifest.size() && actual == manifest.checksum() {
            return Ok(());
        }

        self.files
            .lock()
            .expect("files lock")
            .request_download(file)?;
        let invalidated = repair.invalidate_damaged_cache();
        drop(repair);
        self.note_file_download_demand();
        self.note_file_progress_change();
        invalidated.map_err(|err| NodeError::File(format!("invalidate retained attachment: {err}")))
    }

    pub(in crate::node) fn stage_drive_attachment(
        &self,
        file: ConversationId,
        path: &Path,
    ) -> Result<(), NodeError> {
        self.check_attachment_export(file)?;
        self.save_file_progress_inner(file, path, |_| {}, false)
    }

    fn save_file_progress_inner(
        &self,
        file_conv: ConversationId,
        dest: &Path,
        mut on_progress: impl FnMut(FileProgress),
        commit_completion: bool,
    ) -> Result<(), NodeError> {
        let manifest = self
            .files
            .lock()
            .expect("files mutex not poisoned")
            .manifest(file_conv)?
            .ok_or_else(|| NodeError::File("unknown file".into()))?;

        let authorize = || self.check_attachment_recall(file_conv, None);
        let raw_store = (!manifest.transfer_mode().is_encrypted())
            .then(|| super::raw_receive_store::NodeRawReceiveStore::new(self.storage.clone()));
        if let Some(store) = raw_store
            && let Some(source) = store.completed_cache_path(&self.raw_receive_claims, file_conv)
        {
            let mut checksum_mismatch = false;
            let size = manifest.original_size();
            let published = publish_attachment_export(dest, size, authorize, |part| {
                if let Some(layout) = manifest.snapshot_layout() {
                    let mut reader =
                        std::fs::File::open(&source).map_err(|e| NodeError::File(e.to_string()))?;
                    let mut output = std::fs::OpenOptions::new()
                        .write(true)
                        .truncate(true)
                        .open(part)
                        .map_err(|e| NodeError::File(e.to_string()))?;
                    return layout
                        .restore(&mut reader, &mut output, || Ok(()))
                        .map_err(|e| {
                            checksum_mismatch = matches!(
                                e.kind(),
                                std::io::ErrorKind::InvalidData | std::io::ErrorKind::UnexpectedEof
                            );
                            export_io_error("restore attachment", e)
                        });
                }
                let length = std::fs::metadata(&source)
                    .map_err(|e| NodeError::File(format!("inspect retained attachment: {e}")))?
                    .len();
                if length != manifest.size() {
                    checksum_mismatch = true;
                    return Err(NodeError::File("raw file checksum mismatch".into()));
                }
                std::fs::copy(&source, part).map_err(|e| export_io_error("copy attachment", e))?;
                let mut file = std::fs::File::open(part)
                    .map_err(|e| NodeError::File(format!("open staged attachment: {e}")))?;
                let mut checksum = Sha256::new();
                std::io::copy(&mut file, &mut checksum)
                    .map_err(|e| NodeError::File(format!("hash staged attachment: {e}")))?;
                let actual: [u8; 32] = checksum.finalize().into();
                if actual != manifest.checksum() {
                    checksum_mismatch = true;
                    return Err(NodeError::File("raw file checksum mismatch".into()));
                }
                Ok(())
            });
            if checksum_mismatch {
                // A destination write can also corrupt the staged file. Only
                // discard the profile cache if the source independently fails.
                self.recover_damaged_plain_cache(&store, &manifest)?;
            }
            published?;
            let total = manifest.chunk_count();
            on_progress(FileProgress { done: total, total });
            return Ok(());
        }

        let total = manifest.chunk_count();
        let cards = if commit_completion {
            self.delivery
                .lock()
                .expect("delivery lock")
                .cards_for_file(file_conv)
        } else {
            Vec::new()
        };
        let mut chain = (!cards.is_empty()).then(ChunkChain::default);
        let chunk_ids = self.chunk_ids(file_conv)?;
        if chunk_ids.total != u64::from(total) {
            if self
                .managed_media_for_export(file_conv, &manifest)?
                .is_some()
            {
                publish_attachment_export(dest, manifest.original_size(), authorize, |part| {
                    let mut output = std::fs::File::create(part)
                        .map_err(|e| export_io_error("create staged attachment", e))?;
                    let mut checksum = Sha256::new();
                    let mut sink = ChecksumWriter {
                        output: &mut output,
                        checksum: &mut checksum,
                    };
                    self.media
                        .copy_decrypted(file_conv, &mut sink)
                        .map_err(|e| NodeError::File(format!("decrypt media: {e}")))?;
                    let actual: [u8; 32] = checksum.finalize().into();
                    if actual != manifest.original_checksum() {
                        return Err(NodeError::File("media checksum mismatch".into()));
                    }
                    Ok(())
                })?;
                on_progress(FileProgress { done: total, total });
                return Ok(());
            }
            return Err(NodeError::File(format!(
                "file incomplete: {}/{} chunks",
                chunk_ids.total, total
            )));
        }

        let legacy = matches!(manifest.unprotected(), AnyManifest::V1(_));
        // Hash the same verified plaintext stream, without a second file pass.
        // Only an open reader for a fixed-stride signed file needs this index.
        let playback = self.signed_downloads.export(file_conv).filter(|slot| {
            !slot.ready()
                && manifest.kind() == Some(FileKind::File)
                && manifest.protection().is_none()
                && manifest.snapshot_layout().is_none()
                && manifest.transfer_mode().is_encrypted()
                && !manifest.uses_verified_ranges()
                && manifest.chunk_size() == Some(CHUNK_SIZE as u32)
                && total as usize <= super::session::MAX_HAVE_IDS_TOTAL
        });
        let mut hashes = if playback.is_some() {
            Vec::with_capacity(total as usize)
        } else {
            Vec::new()
        };
        let mut exported = None;
        publish_attachment_export(dest, manifest.size(), authorize, |part| {
            let mut verifier =
                mesh_blob::BlobVerifier::new(total, manifest.size(), manifest.checksum())
                    .map_err(|error| NodeError::File(error.to_string()))?;
            let f = std::fs::File::options()
                .create(true)
                .truncate(true)
                .write(true)
                .read(playback.is_some())
                .open(part)
                .map_err(|e| export_io_error("create staged attachment", e))?;
            let mut writer = std::io::BufWriter::new(f);
            for (i, id) in chunk_ids.enumerate() {
                // file_event checks the retained content address and signature.
                // Use that same read for decryption and original-author ancestry.
                let event = self.file_event(id?)?;
                if event.kind != EventKind::Message {
                    return Err(NodeError::File("file chunk is no longer available".into()));
                }
                if let Some(proof) = &mut chain
                    && !proof.accept_signed_header(&event)
                {
                    chain = None;
                }
                let plain = open_chunk_for(&manifest, i as u32, &event.ciphertext)
                    .map_err(|e| NodeError::File(format!("open chunk {i}: {e}")))?;
                verifier
                    .push(i as u32, &plain)
                    .map_err(|error| NodeError::File(error.to_string()))?;
                if playback.is_some() {
                    hashes.push(crate::file::file_checksum(&plain));
                }
                writer
                    .write_all(&plain)
                    .map_err(|e| export_io_error(&format!("write chunk {i}"), e))?;
                on_progress(FileProgress {
                    done: i as u32 + 1,
                    total,
                });
            }
            verifier
                .finish()
                .map_err(|error| NodeError::File(error.to_string()))?;
            writer.flush().map_err(|e| export_io_error("flush", e))?;
            if playback.is_some() {
                exported = writer.into_inner().ok();
            }
            Ok(())
        })?;
        if let (Some(slot), Some(handle)) = (playback, exported)
            && let Some(binding) = file_transfer_fingerprint(&manifest)
        {
            slot.publish(handle, binding, hashes);
        }
        let personal_host =
            super::conversation::account_conversation_id(&self.account_id(), &self.account_id());
        let personal = self
            .delivery
            .lock()
            .expect("delivery lock not poisoned")
            .cards_for_file(file_conv)
            .iter()
            .any(|card| {
                card.conversation == personal_host
                    && card.destinations.is_empty()
                    && card.completion_binding.is_none()
            });
        if personal {
            self.media
                .store_from_path(file_conv, manifest.name(), dest)
                .map_err(|e| NodeError::File(format!("preserve personal file: {e}")))?;
        }
        // An export can race history publication. Only the media completion
        // owner may retire chunks while the encrypted archive is missing.
        if commit_completion
            && !legacy
            && (!super::media_store::manifest_is_media(&manifest) || self.media.contains(file_conv))
        {
            let candidates = chain
                .map(|proof| self.file_chain_candidates(cards, &proof))
                .unwrap_or_default();
            self.commit_file_completion(file_conv, &candidates)?;
        }
        Ok(())
    }
}

/// A fresh transfer scope has no recipients before its staging owner publishes it.
pub(in crate::node) struct UnpublishedFile<'a> {
    node: &'a Node,
    conversation: ConversationId,
    retained: bool,
}

impl<'a> UnpublishedFile<'a> {
    pub(in crate::node) fn new(node: &'a Node, conversation: ConversationId) -> Self {
        Self {
            node,
            conversation,
            retained: false,
        }
    }
    pub(in crate::node) fn retain(&mut self) {
        self.retained = true;
    }
}

impl Drop for UnpublishedFile<'_> {
    fn drop(&mut self) {
        if !self.retained {
            let queued = self
                .node
                .log
                .lock()
                .expect("event log mutex")
                .start_file_cleanup(self.conversation);
            if matches!(queued, Ok(true)) {
                let _ = self.node.finish_file_cleanup(self.conversation);
            }
            let _ = self.node.media.remove(self.conversation);
        }
    }
}

/// Read exactly `buf.len()` bytes, or fewer only at EOF (the final chunk). `BufReader`
/// can return short reads mid-stream, so loop until full or EOF.
fn read_full<R: Read>(reader: &mut R, buf: &mut [u8]) -> std::io::Result<usize> {
    let mut filled = 0;
    while filled < buf.len() {
        match reader.read(&mut buf[filled..]) {
            Ok(0) => break,
            Ok(n) => filled += n,
            Err(ref e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(filled)
}

/// Keep disk exhaustion distinguishable through IPC, including after admission.
pub(crate) fn export_io_error(action: &str, error: std::io::Error) -> NodeError {
    if error.kind() == std::io::ErrorKind::StorageFull {
        LogError::from(error).into()
    } else {
        NodeError::File(format!("{action}: {error}"))
    }
}

/// Publish verified bytes without borrowing or removing a sibling path chosen
/// by the caller. A failed adapter or publication drops only its own staging file.
fn publish_attachment_export(
    dest: &Path,
    size: u64,
    authorize: impl FnOnce() -> Result<(), NodeError>,
    write_verified: impl FnOnce(&Path) -> Result<(), NodeError>,
) -> Result<(), NodeError> {
    let directory = dest
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    crate::storage::space::require(directory, size).map_err(LogError::from)?;
    let part = tempfile::Builder::new()
        .prefix(".mesh-file-export-")
        .tempfile_in(directory)
        .map_err(|e| export_io_error("reserve staged attachment", e))?
        .into_temp_path();
    write_verified(&part)?;
    let staged = std::fs::OpenOptions::new()
        .write(true)
        .open(&part)
        .map_err(|e| NodeError::File(format!("open staged attachment: {e}")))?;
    if staged
        .metadata()
        .map_err(|e| NodeError::File(format!("inspect staged attachment: {e}")))?
        .len()
        != size
    {
        return Err(NodeError::File("file size mismatch".into()));
    }
    staged
        .sync_all()
        .map_err(|e| export_io_error("sync staged attachment", e))?;
    drop(staged);
    authorize()?;
    #[cfg(windows)]
    let published = {
        use super::raw_receive_store::windows_publication::{Publication, publish_temp};
        publish_temp(part, dest, Publication::Replace)
    };
    #[cfg(not(windows))]
    let published = part.persist(dest).map_err(|e| e.error);
    published.map_err(|e| export_io_error("publish attachment", e))?;
    super::media_store::sync_parent(dest).map_err(|e| export_io_error("sync directory", e))
}

/// Best-effort MIME from a file name's extension, for the manifest. The UI also has its own
/// fallback, but a correct manifest MIME lets a typed blob (and any future consumer) pick a
/// decoder. Unknown extensions stay `application/octet-stream`.
pub(in crate::node) fn mime_from_name(name: &str) -> String {
    if matches!(
        name,
        super::forwarding::IMAGE_RECORD | super::forwarding::VIDEO_RECORD
    ) {
        return super::forwarding::RECORD_MIME.to_owned();
    }
    if let Some(mime) = super::media_store::voice_mime(name) {
        return mime.to_owned();
    }
    let ext = name.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    let mime = match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        "avif" => "image/avif",
        "svg" => "image/svg+xml",
        "heic" => "image/heic",
        "heif" => "image/heif",
        "mp4" => "video/mp4",
        "mov" => "video/quicktime",
        "webm" => "video/webm",
        "m4v" => "video/x-m4v",
        "ogv" => "video/ogg",
        _ => "application/octet-stream",
    };
    mime.to_string()
}

#[cfg(test)]
mod mime_tests {
    use super::mime_from_name;

    #[test]
    fn encrypted_media_storage_boundaries() {
        use super::{
            FileKind::{File, Media},
            check_file_size, encrypted_send_kind,
        };
        for (mime, limit) in [("image/jpeg", 16_u64 << 20), ("video/mp4", 50_u64 << 20)] {
            assert_eq!(encrypted_send_kind(Media, mime, limit), Media);
            assert_eq!(encrypted_send_kind(Media, mime, limit + 1), Media);
            assert_eq!(encrypted_send_kind(File, mime, limit), File);
            let large = 20_u64 << 30;
            assert!(check_file_size(large, encrypted_send_kind(Media, mime, large)).is_ok());
            assert!(check_file_size(super::MAX_FILE_SIZE + 1, File).is_err());
        }
    }

    #[test]
    fn maps_known_extensions_and_falls_back() {
        assert_eq!(mime_from_name("clip.mp4"), "video/mp4");
        assert_eq!(mime_from_name("IMG_0001.MOV"), "video/quicktime"); // case-insensitive
        assert_eq!(mime_from_name("a.b.webm"), "video/webm");
        assert_eq!(mime_from_name("photo.png"), "image/png");
        assert_eq!(mime_from_name("IMG_0001.HEIC"), "image/heic");
        assert_eq!(mime_from_name("report.pdf"), "application/octet-stream");
        assert_eq!(mime_from_name("noext"), "application/octet-stream");
    }
}

#[cfg(test)]
mod export_publication_tests {
    use super::{NodeError, publish_attachment_export};

    fn allow_export() -> Result<(), NodeError> {
        Ok(())
    }

    #[test]
    fn withdrawal_before_publication_discards_only_the_staged_file() {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("saved");
        std::fs::write(&dest, b"old").unwrap();
        let staged = std::cell::Cell::new(false);
        let result = publish_attachment_export(
            &dest,
            3,
            || {
                assert!(staged.get());
                Err(NodeError::Authorization("withdrawn".into()))
            },
            |part| {
                std::fs::write(part, b"new").unwrap();
                staged.set(true);
                Ok(())
            },
        );
        assert!(matches!(result, Err(NodeError::Authorization(_))));
        assert_eq!(std::fs::read(dest).unwrap(), b"old");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn disk_full_during_export_preserves_previous_copy_and_error_kind() {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("saved");
        std::fs::write(&dest, b"old").unwrap();
        let error = publish_attachment_export(&dest, 6, allow_export, |part| {
            std::fs::write(part, b"new").unwrap();
            Err(super::export_io_error(
                "write",
                std::io::ErrorKind::StorageFull.into(),
            ))
        })
        .unwrap_err();
        assert!(
            matches!(error,NodeError::Log(super::LogError::Io(e)) if e.kind()==std::io::ErrorKind::StorageFull)
        );
        assert_eq!(std::fs::read(dest).unwrap(), b"old");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[cfg(windows)]
    #[test]
    fn attachment_publication_rejects_invalid_windows_destination() {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("file.bin");
        std::fs::write(&dest, b"previous export").unwrap();
        let invalid_dest = dir.path().join("file.bin\0invalid");
        assert!(
            publish_attachment_export(&invalid_dest, 6, allow_export, |part| {
                std::fs::write(part, b"export").unwrap();
                Ok(())
            })
            .is_err()
        );
        assert_eq!(std::fs::read(&dest).unwrap(), b"previous export");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[cfg(windows)]
    #[test]
    fn attachment_publication_replaces_long_windows_path() {
        let dir = tempfile::tempdir().unwrap();
        let parent = dir.path().join("長".repeat(130)).join("文".repeat(130));
        std::fs::create_dir_all(&parent).unwrap();
        let dest = parent.join("file.bin");
        std::fs::write(&dest, b"previous export").unwrap();
        publish_attachment_export(&dest, 6, allow_export, |part| {
            std::fs::write(part, b"export").unwrap();
            Ok(())
        })
        .unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), b"export");
        assert_eq!(std::fs::read_dir(&parent).unwrap().count(), 1);
    }

    #[test]
    fn attachment_publication_cleans_only_its_own_staging_on_failure() {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("file.bin");
        std::fs::write(&dest, b"previous export").unwrap();
        assert!(
            publish_attachment_export(&dest, 6, allow_export, |part| {
                std::fs::write(part, b"short").unwrap();
                Ok(())
            })
            .is_err()
        );
        assert_eq!(std::fs::read(&dest).unwrap(), b"previous export");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
        let rejected = publish_attachment_export(&dest, 6, allow_export, |part| {
            std::fs::write(part, b"failed").unwrap();
            Err(NodeError::File("injected adapter failure".into()))
        });
        assert!(rejected.is_err());
        assert_eq!(std::fs::read(&dest).unwrap(), b"previous export");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
        publish_attachment_export(&dest, 6, allow_export, |part| {
            std::fs::write(part, b"export").unwrap();
            Ok(())
        })
        .unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), b"export");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }
}

#[cfg(test)]
#[path = "personal_files_tests.rs"]
mod personal_files_tests;

pub(in crate::node) fn validate_protected_image_path(
    path: &Path,
    kind: FileKind,
) -> Result<(), NodeError> {
    if path
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(crate::file::sticker::is_sticker_name)
    {
        return Err(NodeError::InvalidInput(
            "protected stickers are unsupported".into(),
        ));
    }
    let mime = mime_from_name(
        path.file_name()
            .and_then(|name| name.to_str())
            .unwrap_or(""),
    );
    if kind != FileKind::Media
        || path.is_dir()
        || !mime.starts_with("image/")
        || std::fs::metadata(path).map_or(true, |m| m.len() > 16 * 1024 * 1024)
    {
        return Err(NodeError::InvalidInput(
            "protected media must be an image".into(),
        ));
    }
    let mut prefix = [0u8; 32];
    let mut input = std::fs::File::open(path)
        .map_err(|_| NodeError::InvalidInput("protected image is unavailable".into()))?;
    let n = input
        .read(&mut prefix)
        .map_err(|_| NodeError::InvalidInput("protected image is unavailable".into()))?;
    if !super::media_store::raster_signature_matches(&mime, &prefix[..n]) {
        return Err(NodeError::InvalidInput(
            "protected media must be a supported raster image".into(),
        ));
    }
    Ok(())
}

pub(in crate::node) fn protected_manifest_bytes(
    manifest: &FileManifestV3,
    protection: Option<MessageProtection>,
) -> Vec<u8> {
    let bytes = outgoing_manifest_bytes(manifest);
    match protection {
        Some(mode) => crate::file::manifest::protect_image_manifest(bytes, mode),
        None => bytes,
    }
}

#[cfg(test)]
mod indexed_file_payload_tests {
    use super::*;
    use crate::{
        discovery::Announce,
        eventlog::Event,
        identity::{account::Account, device::DeviceIdentity},
    };

    fn retained_file(directory: &Path, count: u32) -> (std::sync::Arc<Node>, ConversationId) {
        retained_file_with_size(
            directory,
            count,
            CHUNK_SIZE as u64 * u64::from(count),
            count,
        )
    }

    #[test]
    fn camera_media_archives_staged_bytes_even_if_source_changes() {
        let directory = tempfile::tempdir().unwrap();
        let (node, _) = retained_file(directory.path(), 1);
        let path = directory.path().join("video-1797224700248.MOV");
        let bytes = vec![7; CHUNK_SIZE];
        std::fs::write(&path, &bytes).unwrap();
        let (_, file) = node
            .stage_file(&path, FileKind::Media, |_| {
                std::fs::write(&path, vec![9; CHUNK_SIZE]).unwrap();
            })
            .unwrap();
        std::fs::remove_file(path).unwrap();
        assert_eq!(node.media.read(file).unwrap(), bytes);
    }

    #[test]
    fn camera_media_rejects_unavailable_history_before_publication() {
        let directory = tempfile::tempdir().unwrap();
        let (node, _) = retained_file(directory.path(), 1);
        let path = directory.path().join("camera.mp4");
        std::fs::write(&path, [7; 128]).unwrap();
        let root = node.media.root();
        std::fs::rename(&root, root.with_extension("offline")).unwrap();
        let before = node.log.lock().unwrap().conversations().unwrap();
        assert!(node.stage_file(&path, FileKind::Media, |_| {}).is_err());
        assert_eq!(node.log.lock().unwrap().conversations().unwrap(), before);
        let (_, file) = node.stage_file(&path, FileKind::File, |_| {}).unwrap();
        assert!(!node.media.contains(file));
    }

    #[test]
    fn changing_source_length_discards_unpublished_chunks() {
        let directory = tempfile::tempdir().unwrap();
        let (node, _) = retained_file(directory.path(), 1);
        let path = directory.path().join("mutable.bin");
        let before = node.log.lock().unwrap().conversations().unwrap();
        for resized in [0, CHUNK_SIZE * 4] {
            std::fs::write(&path, vec![5; CHUNK_SIZE * 3]).unwrap();
            let mut staged = 0;
            let result = node.stage_file(&path, FileKind::File, |progress| {
                staged = progress.done;
                if staged == 1 {
                    std::fs::OpenOptions::new()
                        .write(true)
                        .open(&path)
                        .unwrap()
                        .set_len(resized as u64)
                        .unwrap();
                }
            });
            assert!(
                matches!(result, Err(NodeError::File(reason)) if reason.contains("size changed"))
            );
            assert!((1..=3).contains(&staged));
            assert_eq!(node.log.lock().unwrap().conversations().unwrap(), before);
        }
    }

    fn retained_file_with_size(
        directory: &Path,
        count: u32,
        size: u64,
        retained: u32,
    ) -> (std::sync::Arc<Node>, ConversationId) {
        let data = vec![7; CHUNK_SIZE * retained as usize];
        retained_content(
            directory,
            count,
            size,
            &data,
            "retained.bin",
            "application/octet-stream",
        )
    }

    fn retained_content(
        directory: &Path,
        count: u32,
        size: u64,
        data: &[u8],
        name: &str,
        mime: &str,
    ) -> (std::sync::Arc<Node>, ConversationId) {
        let source = DeviceIdentity::generate();
        let proof = Announce::new_with_account(&source, &Account::generate(), "source", 4000);
        let (node, _, _) = super::super::test_support::node_with_files(
            directory,
            DeviceIdentity::generate(),
            Account::generate(),
            &proof,
        );
        let host = super::super::conversation::dm_conversation_id(
            &source.public(),
            &node.identity.public(),
        );
        let file = ConversationId::new([41; 32]);
        let manifest = crate::file::FileManifest {
            name: name.into(),
            size,
            mime: mime.into(),
            checksum: crate::file::file_checksum(data),
            file_key: [3; 32],
            file_conv: file,
            chunk_count: count,
        };
        let event = Event::new(
            &source,
            host,
            1,
            vec![],
            1,
            1,
            EventKind::FileManifest,
            crate::dm::seal(
                &source,
                &node.identity.public().x25519_pub,
                &manifest.encode(),
            )
            .unwrap(),
        );
        node.accept_manifest_event(
            &event,
            &proof,
            super::super::received_log::ReceivedEntry {
                event_id: event.id,
                conversation: host,
                from: source.user_id(),
                wall_clock: 1,
                plaintext: manifest.encode(),
            },
        )
        .unwrap();
        let mut previous = None;
        for (index, bytes) in data.chunks(CHUNK_SIZE).enumerate() {
            let chunk = Event::new(
                &source,
                file,
                index as u64 + 1,
                previous.into_iter().collect(),
                index as u64 + 1,
                1,
                EventKind::Message,
                crate::file::seal_chunk(&manifest.key(), bytes).unwrap(),
            );
            previous = Some(chunk.id);
            node.log.lock().unwrap().append(chunk).unwrap();
        }
        (node, file)
    }

    #[test]
    fn corrupt_plain_export_requeues_download_without_overwriting_destination() {
        use super::super::raw_receive_store::NodeRawReceiveStore;
        use super::super::session::raw_file::RawReceiveStore as _;

        let profile = tempfile::tempdir().unwrap();
        let downloads = tempfile::tempdir().unwrap();
        let source = DeviceIdentity::generate();
        let proof = Announce::new_with_account(&source, &Account::generate(), "source", 4000);
        let (node, _, _) = super::super::test_support::node_with_files(
            profile.path(),
            DeviceIdentity::generate(),
            Account::generate(),
            &proof,
        );
        node.set_attachment_global_auto(true).unwrap();
        let host = super::super::conversation::dm_conversation_id(
            &source.public(),
            &node.identity.public(),
        );
        let file = ConversationId::new([41; 32]);
        let data = b"verified bytes";
        let manifest = crate::file::FileManifestV6 {
            inner: FileManifestV4 {
                v3: FileManifestV3 {
                    v2: FileManifestV2 {
                        name: "retained.bin".into(),
                        size: data.len() as u64,
                        mime: "application/octet-stream".into(),
                        checksum: crate::file::file_checksum(data),
                        file_key: [3; 32],
                        file_nonce: [0; 8],
                        file_conv: file,
                        chunk_size: CHUNK_SIZE as u32,
                        chunk_count: 1,
                        chunk_hashes: vec![],
                    },
                    kind: FileKind::File,
                    image_dimensions: None,
                },
            }
            .encode(),
            mode: crate::file::TransferMode::PlainTcp,
        }
        .encode_verified_ranges(&source.public().ed25519_pub);
        let event = Event::new(
            &source,
            host,
            1,
            vec![],
            1,
            1,
            EventKind::FileManifest,
            crate::dm::seal(&source, &node.identity.public().x25519_pub, &manifest).unwrap(),
        );
        node.accept_manifest_event(
            &event,
            &proof,
            super::super::received_log::ReceivedEntry {
                event_id: event.id,
                conversation: host,
                from: source.user_id(),
                wall_clock: 1,
                plaintext: manifest,
            },
        )
        .unwrap();

        let store = NodeRawReceiveStore::new(node.storage.clone());
        std::fs::write(store.target_path(file).unwrap(), data).unwrap();
        store.finalize(file).unwrap();
        let cached = store.completed_path(file).unwrap();
        let book = node.files.lock().unwrap().clone();
        let old_download = book.claim_downloads().unwrap()[0];
        assert_eq!(old_download.file, file);
        book.finish_download(old_download).unwrap();
        assert!(book.claim_downloads().unwrap().is_empty());

        let unwritable = downloads.path().join("missing").join("retained.bin");
        assert!(node.save_file(file, &unwritable).is_err());
        assert!(node.file_ready_to_save(file).unwrap());
        assert!(book.claim_downloads().unwrap().is_empty());
        assert_eq!(std::fs::read(&cached).unwrap(), data);

        {
            use super::super::raw_receive_store::RawReceiveTurn;
            let _repair =
                RawReceiveTurn::try_acquire_repair(&node.raw_receive_claims, &store, file).unwrap();
            assert!(RawReceiveTurn::try_acquire(&node.raw_receive_claims, &store, file).is_none());
            assert!(!node.file_ready_to_save(file).unwrap());
        }
        assert!(node.file_ready_to_save(file).unwrap());

        let destination = downloads.path().join("retained.bin");
        std::fs::write(&destination, b"user data").unwrap();
        std::fs::write(&cached, vec![0; data.len()]).unwrap();
        assert!(
            matches!(node.save_file(file, &destination), Err(NodeError::File(message))
                if message.contains("checksum mismatch"))
        );
        assert_eq!(std::fs::read(&destination).unwrap(), b"user data");
        assert!(!cached.exists());
        assert!(!node.file_ready_to_save(file).unwrap());
        let recovered = book.claim_downloads().unwrap();
        assert_eq!(recovered.len(), 1);
        assert_eq!(recovered[0].file, file);
    }

    #[test]
    fn bounded_preview_enforces_current_receive_consent() {
        let directory = tempfile::tempdir().unwrap();
        let (node, file) = retained_file(directory.path(), 1);
        node.set_attachment_global_auto(false).unwrap();
        let image = image::DynamicImage::new_rgba8(20, 10);
        let mut bytes = std::io::Cursor::new(Vec::new());
        image.write_to(&mut bytes, image::ImageFormat::Png).unwrap();
        node.media
            .store_bytes(file, "preview.png", &bytes.into_inner())
            .unwrap();
        assert!(matches!(
            node.read_media_preview(file),
            Err(NodeError::Authorization(_))
        ));
        node.decide_attachment(file, true).unwrap();
        let preview = node.read_media_preview(file).unwrap();
        assert_eq!(image::load_from_memory(&preview).unwrap().width(), 20);
        node.decide_attachment(file, false).unwrap();
        assert!(matches!(
            node.read_media_preview(file),
            Err(NodeError::Authorization(_))
        ));
    }

    #[test]
    fn bounded_preview_rejects_over_budget_before_payload_reads() {
        let directory = tempfile::tempdir().unwrap();
        let size = 16 * 1024 * 1024 + 1;
        let (node, file) =
            retained_file_with_size(directory.path(), chunk_count_for(size), size, 0);
        let before = node
            .log
            .lock()
            .unwrap()
            .repository()
            .unwrap()
            .body_read_counts();
        assert!(node.read_media_preview(file).is_err());
        assert_eq!(
            node.log
                .lock()
                .unwrap()
                .repository()
                .unwrap()
                .body_read_counts(),
            before
        );
        assert!(
            node.read_media_preview(ConversationId::new([0; 32]))
                .is_err()
        );
    }

    #[tokio::test]
    async fn channel_file_send_prepares_changes_committed_during_staging() {
        let directory = tempfile::tempdir().unwrap();
        let (node, _) = retained_file(directory.path(), 1);
        let channel = node.create_channel("Before staging", vec![]).await.unwrap();
        let path = directory.path().join("staged.bin");
        std::fs::write(&path, b"staged content").unwrap();
        let writer = node.clone();
        let rows = crate::eventlog::sync::network::PreparationBudget::default().rows + 1;
        let file = node
            .send_file_channel_progress(channel, &path, FileKind::File, move |progress| {
                if progress.done == progress.total {
                    // The production progress callback runs after its chunk
                    // append released the log. Real signed owner controls now
                    // exceed one synchronous admission turn's row allowance.
                    for index in 0..rows {
                        writer
                            .append_event(
                                channel,
                                EventKind::ChannelRename,
                                format!("Staging change {index}").into_bytes(),
                            )
                            .unwrap();
                    }
                }
            })
            .await
            .expect("async file send must finish changed metadata after staging");
        assert_eq!(
            node.channels
                .lock()
                .unwrap()
                .state(&channel)
                .unwrap()
                .name(),
            format!("Staging change {}", rows - 1)
        );
        let log = node.log.lock().unwrap();
        assert_eq!(
            log.events(&channel)
                .unwrap()
                .iter()
                .filter(|event| event.kind == EventKind::FileManifest)
                .count(),
            1,
            "one staged invocation must commit exactly one manifest"
        );
        drop(log);
        assert!(node.file_progress(file).unwrap().unwrap().done > 0);
    }

    #[test]
    fn raw_progress_ignores_padding_and_waits_for_publication() {
        use super::super::raw_receive_store::NodeRawReceiveStore;
        use super::super::session::raw_file::RawReceiveStore as _;

        let directory = tempfile::tempdir().unwrap();
        let (node, file) = retained_file(directory.path(), 10);
        let manifest = AnyManifest::V6 {
            inner: Box::new(node.active_attachment_manifest(file).unwrap().unwrap()),
            mode: crate::file::TransferMode::PlainTcp,
            range_author: Some(node.identity.public().ed25519_pub),
            layout: None,
        };
        let store = NodeRawReceiveStore::new(node.storage.clone());
        for (bits, expected) in [([0x01, 0xfc], 1), ([0xff, 0x03], 9)] {
            store.save_bitmap(file, &bits).unwrap();
            let progress = node.retained_attachment_progress(&manifest).unwrap();
            assert_eq!((progress.done, progress.total), (expected, 10));
        }
    }

    #[test]
    fn indexed_file_progress_reads_metadata_without_chunk_payloads() {
        let directory = tempfile::tempdir().unwrap();
        let (node, file) = retained_file(directory.path(), 128);
        let before = node
            .log
            .lock()
            .unwrap()
            .repository()
            .unwrap()
            .body_read_counts();
        let progress = node.file_progress(file).unwrap().unwrap();
        assert_eq!((progress.done, progress.total), (128, 128));
        assert!(node.file_ready_to_save(file).unwrap());
        let after = node
            .log
            .lock()
            .unwrap()
            .repository()
            .unwrap()
            .body_read_counts();
        assert_eq!(
            after.1 - before.1,
            0,
            "progress observations cannot decode retained chunk bodies"
        );
    }

    #[test]
    fn indexed_file_save_id_selection_does_not_hydrate_chunks() {
        let directory = tempfile::tempdir().unwrap();
        let (node, file) = retained_file(directory.path(), 128);
        let before = node
            .log
            .lock()
            .unwrap()
            .repository()
            .unwrap()
            .body_read_counts();
        let ids = node.chunk_ids(file).unwrap();
        assert_eq!(ids.total, 128);
        let mut selected = 0;
        for id in ids {
            id.unwrap();
            selected += 1;
        }
        assert_eq!(selected, 128);
        let after = node
            .log
            .lock()
            .unwrap()
            .repository()
            .unwrap()
            .body_read_counts();
        assert_eq!(
            after.1 - before.1,
            0,
            "streaming save must select bounded identifiers before individual chunk bodies"
        );
    }

    #[test]
    fn indexed_file_chunk_cursor_rejects_changes_between_metadata_pages() {
        let directory = tempfile::tempdir().unwrap();
        let (node, file) = retained_file(directory.path(), 128);
        let mut ids = node.chunk_ids(file).unwrap();
        for _ in 0..32 {
            ids.next().unwrap().unwrap();
        }
        let appended = Event::new(
            &DeviceIdentity::generate(),
            file,
            1,
            vec![],
            10_000,
            1,
            EventKind::Message,
            vec![1],
        );
        node.log.lock().unwrap().append(appended).unwrap();
        assert!(matches!(
            ids.next().unwrap(),
            Err(NodeError::Log(LogError::StaleCursor))
        ));
        assert!(ids.next().is_none());
    }

    #[test]
    fn indexed_file_inline_budget_precedes_chunk_selection() {
        let directory = tempfile::tempdir().unwrap();
        let size = super::super::media_store::MAX_INLINE_MEDIA_BYTES + 1;
        let (node, file) =
            retained_file_with_size(directory.path(), chunk_count_for(size), size, 0);
        let before = node
            .log
            .lock()
            .unwrap()
            .repository()
            .unwrap()
            .body_read_counts();
        assert!(
            matches!(node.read_file(file),Err(NodeError::File(message)) if message.contains("inline read budget"))
        );
        assert_eq!(
            node.log
                .lock()
                .unwrap()
                .repository()
                .unwrap()
                .body_read_counts(),
            before
        );
    }

    // Run publication in another process so process exit skips every Rust destructor.
    // The parent retains the fixture identity across both independent restores.
    #[test]
    fn manual_export_process_exit_distinguishes_an_identical_preexisting_file() {
        use std::process::{Command, Stdio};
        const CUT: &str = "MESH_TEST_MANUAL_EXPORT_CUT";
        const EXIT_AT_CUT: i32 = 78;
        let reopen = |profile: &Path, ed, x, account| {
            let peer = Announce::new_with_account(
                &DeviceIdentity::generate(),
                &Account::generate(),
                "source",
                4000,
            );
            super::super::test_support::node_with_files(
                profile,
                DeviceIdentity::from_secret_bytes(ed, x),
                Account::from_secret_bytes(account),
                &peer,
            )
            .0
        };

        if std::env::var_os(CUT).is_some() {
            let (profile, destination, ed, x, account, id): (
                std::path::PathBuf,
                std::path::PathBuf,
                [u8; 32],
                [u8; 32],
                [u8; 32],
                [u8; 32],
            ) = serde_json::from_reader(std::io::stdin().lock()).unwrap();
            let node = reopen(&profile, ed, x, account);
            export::MANUAL_TEST_PHASE.set(Some(|phase| {
                if std::env::var(CUT).as_deref() == Ok(phase) {
                    std::process::exit(EXIT_AT_CUT);
                }
            }));
            node.save_manual_export_if(
                "alice",
                ManualExportSource::Attachment(ConversationId::new(id)),
                ManualExportDestination::SelectedFile(&destination),
                |_| {
                    if std::env::var(CUT).as_deref() == Ok("writing") {
                        std::process::exit(EXIT_AT_CUT);
                    }
                },
                |commit| commit(),
            )
            .unwrap();
            panic!("save returned without reaching the requested cut");
        }

        for phase in ["staging", "writing", "prepared", "renamed", "receipted"] {
            let profile = tempfile::tempdir().unwrap();
            let downloads = tempfile::tempdir().unwrap();
            let destination = downloads
                .path()
                .canonicalize()
                .unwrap()
                .join("selected.bin");
            let (node, file) = retained_file(profile.path(), 1);
            node.set_attachment_global_auto(true).unwrap();
            let (ed, x) = node.identity.secret_bytes();
            let account = node.account.secret_bytes();
            drop(node);
            let bytes = vec![7; CHUNK_SIZE];
            std::fs::write(&destination, &bytes).unwrap();
            let original = downloads.path().join("preexisting-object");
            std::fs::hard_link(&destination, &original).unwrap();

            let test_name = std::thread::current().name().unwrap().to_owned();
            let mut child = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", &test_name, "--nocapture"])
                .env(CUT, phase)
                .stdin(Stdio::piped())
                .spawn()
                .unwrap();
            serde_json::to_writer(
                child.stdin.take().unwrap(),
                &(
                    profile.path(),
                    &destination,
                    ed,
                    x,
                    account,
                    file.as_bytes(),
                ),
            )
            .unwrap();
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(90);
            let status = loop {
                if let Some(status) = child.try_wait().unwrap() {
                    break status;
                }
                if std::time::Instant::now() >= deadline {
                    let _ = child.kill();
                    child.wait().unwrap();
                    panic!("manual export never reached {phase}");
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            };
            assert_eq!(status.code(), Some(EXIT_AT_CUT), "{phase}");
            let after_exit = downloads.path().join("object-at-exit");
            std::fs::hard_link(&destination, &after_exit).unwrap();

            for _ in 0..2 {
                let node = reopen(profile.path(), ed, x, account);
                node.recover_manual_exports_if("alice", |commit| commit())
                    .unwrap();
                let receipts = node
                    .download_receipts("alice", &Default::default())
                    .unwrap();
                assert_eq!(
                    receipts.get(&hex::encode(file.as_bytes())).map(Path::new),
                    matches!(phase, "renamed" | "receipted").then_some(destination.as_path()),
                    "{phase}"
                );
                assert_eq!(std::fs::read(&destination).unwrap(), bytes);
            }
            assert_eq!(
                std::fs::read_dir(downloads.path()).unwrap().count(),
                3,
                "{phase}: staged plaintext was not retired"
            );
            // Both restores kept the same object at the selected name. The pre-existing
            // object was replaced exactly when the live publication had actually run.
            std::fs::write(&after_exit, b"identity probe").unwrap();
            assert_eq!(std::fs::read(&destination).unwrap(), b"identity probe");
            assert_eq!(
                std::fs::read(&original).unwrap() == b"identity probe",
                matches!(phase, "staging" | "writing" | "prepared")
            );
        }
    }

    #[test]
    fn manual_export_preserves_racing_destination_during_live_save() {
        let profile = tempfile::tempdir().unwrap();
        let (node, file) = retained_file(profile.path(), 1);
        node.decide_attachment(file, true).unwrap();
        for existed in [false, true] {
            let directory = tempfile::tempdir().unwrap();
            let destination = directory.path().join("chosen.bin");
            let original = directory.path().join("original.bin");
            if existed {
                std::fs::write(&destination, b"approved original").unwrap();
            }
            let mut raced = false;
            let result = node.save_manual_export_if(
                "alice",
                ManualExportSource::Attachment(file),
                ManualExportDestination::SelectedFile(&destination),
                |_| {
                    if !raced {
                        if existed {
                            std::fs::rename(&destination, &original).unwrap();
                        }
                        std::fs::write(&destination, b"unrelated arrival").unwrap();
                        raced = true;
                    }
                },
                |commit| commit(),
            );
            assert!(raced && result.is_err());
            node.recover_manual_exports_if("alice", |commit| commit())
                .unwrap();
            assert_eq!(std::fs::read(destination).unwrap(), b"unrelated arrival");
            if existed {
                assert_eq!(std::fs::read(original).unwrap(), b"approved original");
            }
            assert!(
                node.download_receipts("alice", &Default::default())
                    .unwrap()
                    .is_empty()
            );
            assert!(node.file_ready_to_save(file).unwrap());
        }
    }

    #[test]
    fn manual_export_older_recovery_cannot_resurrect_an_evicted_newer_receipt() {
        let profile = tempfile::tempdir().unwrap();
        let downloads = tempfile::tempdir().unwrap();
        let (node, file) = retained_file(profile.path(), 1);
        node.set_attachment_global_auto(true).unwrap();
        let first = downloads.path().join("first.bin");
        assert!(
            node.save_manual_export_if(
                "alice",
                ManualExportSource::Attachment(file),
                ManualExportDestination::SelectedFile(&first),
                |_| {},
                |commit| {
                    if first.exists() {
                        return Err(NodeError::Authorization("interrupted after publish".into()));
                    }
                    commit()
                }
            )
            .is_err()
        );
        let second = node
            .save_automatic_download("alice", file, downloads.path())
            .unwrap();
        let id = hex::encode(file.as_bytes());
        assert_eq!(
            node.download_receipts("alice", &Default::default())
                .unwrap()[&id],
            second.to_str().unwrap()
        );
        for i in 0..500u16 {
            let mut raw = [0; 32];
            raw[..2].copy_from_slice(&i.to_be_bytes());
            node.record_download_receipt("alice", ConversationId::new(raw), &second)
                .unwrap();
        }
        assert!(
            !node
                .download_receipts("alice", &Default::default())
                .unwrap()
                .contains_key(&id)
        );
        node.recover_manual_exports_if("alice", |commit| commit())
            .unwrap();
        assert!(
            !node
                .download_receipts("alice", &Default::default())
                .unwrap()
                .contains_key(&id)
        );
        assert_eq!(
            std::fs::read(&first).unwrap(),
            std::fs::read(&second).unwrap()
        );
        assert_eq!(std::fs::read_dir(downloads.path()).unwrap().count(), 2);
    }

    #[test]
    fn manual_export_restore_considers_later_rows_behind_unavailable_volumes_and_enforces_capacity()
    {
        let profile = tempfile::tempdir().unwrap();
        let roots = tempfile::tempdir().unwrap();
        let (node, file) = retained_file(profile.path(), 1);
        node.decide_attachment(file, true).unwrap();
        let id = hex::encode(file.as_bytes());
        for i in 0..16 {
            let parent = roots.path().join(format!("volume-{i}"));
            std::fs::create_dir(&parent).unwrap();
            let path = parent.join("saved");
            assert!(
                node.save_manual_export_if(
                    "owner",
                    ManualExportSource::Attachment(file),
                    ManualExportDestination::SelectedFile(&path),
                    |_| {},
                    |commit| {
                        if path.exists() {
                            return Err(NodeError::Authorization("save reply lost".into()));
                        }
                        commit()
                    }
                )
                .is_err()
            );
            if i < 15 {
                std::fs::rename(&parent, roots.path().join(format!("offline-{i}"))).unwrap();
            }
        }
        let blocked = roots.path().join("quota");
        let err = node
            .save_manual_export_if(
                "owner",
                ManualExportSource::Attachment(file),
                ManualExportDestination::SelectedFile(&blocked),
                |_| {},
                |c| c(),
            )
            .unwrap_err();
        assert!(err.to_string().contains("capacity"));
        assert!(!blocked.exists());
        node.recover_manual_exports_if("owner", |c| c()).unwrap();
        let last = roots.path().join("volume-15").join("saved");
        assert_eq!(
            node.download_receipts("owner", &Default::default())
                .unwrap()[&id],
            last.to_str().unwrap()
        );
        node.save_manual_export_if(
            "owner",
            ManualExportSource::Attachment(file),
            ManualExportDestination::SelectedFile(&blocked),
            |_| {},
            |c| c(),
        )
        .unwrap();
        for i in 0..15 {
            std::fs::rename(
                roots.path().join(format!("offline-{i}")),
                roots.path().join(format!("volume-{i}")),
            )
            .unwrap();
        }
        node.recover_manual_exports_if("owner", |c| c()).unwrap();
        assert_eq!(
            node.download_receipts("owner", &Default::default())
                .unwrap()[&id],
            blocked.to_str().unwrap()
        );
        for i in 0..16 {
            assert_eq!(
                std::fs::read_dir(roots.path().join(format!("volume-{i}")))
                    .unwrap()
                    .count(),
                1
            );
        }
    }

    #[test]
    fn manual_export_missing_ticket_preserves_source_and_rejects_recovery_commit() {
        let profile = tempfile::tempdir().unwrap();
        let downloads = tempfile::tempdir().unwrap();
        let (node, file) = retained_file(profile.path(), 1);
        node.decide_attachment(file, true).unwrap();
        let path = downloads.path().join("published.bin");
        let interrupted = node.save_manual_export_if(
            "owner",
            ManualExportSource::Attachment(file),
            ManualExportDestination::SelectedFile(&path),
            |_| {},
            |commit| {
                if path.exists() {
                    return Err(NodeError::Authorization("interrupted after publish".into()));
                }
                commit()
            },
        );
        assert!(matches!(
            interrupted,
            Err(NodeError::Authorization(reason)) if reason == "interrupted after publish"
        ));
        node.storage
            .database()
            .transaction(|c| {
                assert_eq!(c.execute("DELETE FROM download_receipt_tickets", [])?, 1);
                Ok(())
            })
            .unwrap();
        let failure = node
            .recover_manual_exports_if("owner", |c| c())
            .unwrap_err();
        assert!(
            failure
                .to_string()
                .contains("missing manual export receipt ticket")
        );
        assert_eq!(node.read_file(file).unwrap(), std::fs::read(path).unwrap());
        assert!(
            node.download_receipts("owner", &Default::default())
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn manual_export_legacy_automatic_receipt_backfills_once_and_preserves_explicit_save() {
        let profile = tempfile::tempdir().unwrap();
        let downloads = tempfile::tempdir().unwrap();
        let (node, file) = retained_file(profile.path(), 1);
        node.set_attachment_global_auto(true).unwrap();
        let old = node
            .save_automatic_download("alice", file, downloads.path())
            .unwrap();
        let legacy = || {
            node.storage.database().transaction(|db|{
            db.execute("DELETE FROM download_receipts",[])?;
            db.execute("UPDATE automatic_file_exports SET intent=json_remove(intent,'$.ordered_receipt')",[])?;
            Ok(())
        }).unwrap()
        };
        let id = hex::encode(file.as_bytes());
        legacy();
        node.save_automatic_download("alice", file, downloads.path())
            .unwrap();
        assert_eq!(
            node.download_receipts("alice", &Default::default())
                .unwrap()[&id],
            old.to_str().unwrap()
        );
        legacy();
        let explicit = downloads.path().join("latest");
        node.save_manual_export_if(
            "alice",
            ManualExportSource::Attachment(file),
            ManualExportDestination::SelectedFile(&explicit),
            |_| {},
            |commit| commit(),
        )
        .unwrap();
        node.save_automatic_download("alice", file, downloads.path())
            .unwrap();
        assert_eq!(
            node.download_receipts("alice", &Default::default())
                .unwrap()[&id],
            explicit.to_str().unwrap()
        );
    }

    #[test]
    fn manual_export_directory_marker_and_contents_are_verified_before_receipt() {
        let profile = tempfile::tempdir().unwrap();
        let source = tempfile::tempdir().unwrap();
        let outputs = tempfile::tempdir().unwrap();
        std::fs::write(source.path().join("file"), b"payload").unwrap();
        let archive = crate::file::directory::pack(source.path()).unwrap();
        let bytes = std::fs::read(archive.path()).unwrap();
        let (node, file) = retained_content(
            profile.path(),
            bytes.len().div_ceil(CHUNK_SIZE) as u32,
            bytes.len() as u64,
            &bytes,
            "folder.tar",
            crate::file::directory::MIME,
        );
        node.decide_attachment(file, true).unwrap();
        let folder = outputs.path().join("folder");
        let result = node.save_manual_export_if(
            "alice",
            ManualExportSource::Attachment(file),
            ManualExportDestination::Directory(outputs.path()),
            |_| {},
            |commit| {
                if folder.exists() {
                    return Err(NodeError::Authorization("stopped".into()));
                }
                commit()
            },
        );
        assert!(
            matches!(&result, Err(NodeError::Authorization(reason)) if reason=="stopped"),
            "{result:?}"
        );

        std::fs::write(folder.join("file"), b"changed").unwrap();
        node.recover_manual_exports_if("alice", |commit| commit())
            .unwrap();
        assert!(
            node.download_receipts("alice", &Default::default())
                .unwrap()
                .is_empty()
        );
        assert_eq!(std::fs::read(folder.join("file")).unwrap(), b"changed");
        let next = node
            .save_manual_export_if(
                "alice",
                ManualExportSource::Attachment(file),
                ManualExportDestination::Directory(outputs.path()),
                |_| {},
                |commit| commit(),
            )
            .unwrap();
        assert_ne!(next, folder);
        assert_eq!(std::fs::read(next.join("file")).unwrap(), b"payload");
        assert_eq!(std::fs::read_dir(next).unwrap().count(), 1);
    }

    #[test]
    fn automatic_export_native_receipts_merge_each_file_and_import_legacy_once() {
        let profile = tempfile::tempdir().unwrap();
        let (node, first) = retained_file(profile.path(), 1);
        let second = ConversationId::new([42; 32]);
        let dest = profile.path().join("actual.bin");
        let other = profile.path().join("other.bin");
        std::thread::scope(|s| {
            s.spawn(|| node.record_download_receipt("alice", first, &dest).unwrap());
            s.spawn(|| {
                node.record_download_receipt("alice", second, &other)
                    .unwrap()
            });
        });
        let first_id = hex::encode(first.as_bytes());
        let second_id = hex::encode(second.as_bytes());
        assert!(
            node.download_saved_time("alice", &first_id)
                .unwrap()
                .is_some()
        );
        assert!(
            node.download_saved_time("bob", &first_id)
                .unwrap()
                .is_none()
        );
        let mut legacy =
            std::collections::BTreeMap::from([(first_id.clone(), "old-destination".into())]);
        for i in 0..499 {
            legacy.insert(format!("legacy-{i}"), format!("/old/{i}"));
        }
        let saved = node.download_receipts("alice", &legacy).unwrap();
        assert_eq!(saved.len(), 500);
        assert_eq!(saved[&first_id], dest.to_str().unwrap());
        assert_eq!(saved[&second_id], other.to_str().unwrap());
        legacy.remove("legacy-0");
        legacy.insert("stale-browser-row".into(), "/wrong".into());
        assert_eq!(node.download_receipts("alice", &legacy).unwrap(), saved);
        assert!(
            node.download_receipts("bob", &Default::default())
                .unwrap()
                .is_empty()
        );
        assert!(
            node.record_download_receipt("alice", first, std::path::Path::new(""))
                .is_err()
        );
        assert_eq!(
            node.download_receipts("alice", &Default::default())
                .unwrap(),
            saved
        );
    }

    #[test]
    fn automatic_export_folder_recovery_validates_the_published_tree_and_keeps_failed_archives() {
        let source = tempfile::tempdir().unwrap();
        std::fs::write(source.path().join("report"), b"original").unwrap();
        std::fs::create_dir(source.path().join("empty")).unwrap();
        let archive = crate::file::directory::pack(source.path()).unwrap();
        let bytes = std::fs::read(archive.path()).unwrap();
        for valid in [true, false] {
            let data = if valid {
                bytes.as_slice()
            } else {
                b"invalid directory archive"
            };
            let profile = tempfile::tempdir().unwrap();
            let downloads = tempfile::tempdir().unwrap();
            let (node, file) = retained_content(
                profile.path(),
                data.len().div_ceil(CHUNK_SIZE) as u32,
                data.len() as u64,
                data,
                "folder.tar",
                crate::file::directory::MIME,
            );
            node.set_attachment_global_auto(true).unwrap();
            if valid {
                export::INTERRUPT.set(Some("renamed"));
            }
            assert!(
                node.save_automatic_download("alice", file, downloads.path())
                    .is_err()
            );
            let target = downloads.path().join("folder");
            if valid {
                assert_eq!(
                    node.save_automatic_download("alice", file, downloads.path())
                        .unwrap(),
                    target.canonicalize().unwrap()
                );
                assert!(target.join("empty").is_dir());
                std::fs::write(target.join("report"), b"modified").unwrap();
                assert!(
                    node.save_automatic_download("alice", file, downloads.path())
                        .is_err()
                );
                assert_eq!(std::fs::read(target.join("report")).unwrap(), b"modified");
            } else {
                assert!(!target.exists());
                assert_eq!(node.read_file(file).unwrap(), data);
            }
        }
    }

    #[test]
    fn automatic_export_preserves_tampered_staging_and_denied_publication() {
        let profile = tempfile::tempdir().unwrap();
        let downloads = tempfile::tempdir().unwrap();
        let (node, file) = retained_file(profile.path(), 1);
        node.set_attachment_global_auto(true).unwrap();
        export::INTERRUPT.set(Some("prepared"));
        assert!(
            node.save_automatic_download("alice", file, downloads.path())
                .is_err()
        );
        let staging = std::fs::read_dir(downloads.path())
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        let staged = staging.join("content");
        let original = std::fs::read(&staged).unwrap();
        std::fs::write(&staged, b"user edit").unwrap();
        assert!(
            node.save_automatic_download("alice", file, downloads.path())
                .is_err()
        );
        assert_eq!(std::fs::read(&staged).unwrap(), b"user edit");
        std::fs::write(&staged, original).unwrap();
        let checks = std::cell::Cell::new(0);
        let result = node.save_automatic_download_if("alice", file, downloads.path(), |commit| {
            checks.set(checks.get() + 1);
            if checks.get() == 2 {
                return Err(NodeError::Authorization("retired".into()));
            }
            commit()
        });
        assert!(matches!(result, Err(NodeError::Authorization(_))));
        assert!(!downloads.path().join("retained.bin").exists());
        assert!(staged.is_file());
    }

    #[test]
    fn automatic_export_recovers_each_durable_boundary_after_reopening() {
        for phase in ["planned", "prepared", "renamed", "published", "reclaimed"] {
            let profile = tempfile::tempdir().unwrap();
            let downloads = tempfile::tempdir().unwrap();
            let (node, file) = retained_file(profile.path(), 1);
            node.set_attachment_global_auto(true).unwrap();
            let (ed, x) = node.identity.secret_bytes();
            let account = node.account.secret_bytes();
            let proof = Announce::new_with_account(
                &DeviceIdentity::generate(),
                &Account::generate(),
                "source",
                4000,
            );
            export::INTERRUPT.set(Some(phase));
            assert!(
                node.save_automatic_download("alice", file, downloads.path())
                    .unwrap_err()
                    .to_string()
                    .contains("interrupted export")
            );
            let expected = downloads
                .path()
                .canonicalize()
                .unwrap()
                .join("retained.bin");
            drop(node);
            for _ in 0..2 {
                let (node, _, _) = super::super::test_support::node_with_files(
                    profile.path(),
                    DeviceIdentity::from_secret_bytes(ed, x),
                    Account::from_secret_bytes(account),
                    &proof,
                );
                assert_eq!(
                    node.save_automatic_download("alice", file, downloads.path())
                        .unwrap(),
                    expected,
                    "{phase}"
                );
                assert_eq!(std::fs::read_dir(downloads.path()).unwrap().count(), 1);
                assert_eq!(std::fs::read(&expected).unwrap(), vec![7; CHUNK_SIZE]);
            }
        }
    }

    #[test]
    fn automatic_export_rejects_racing_destination_and_changed_publication() {
        for phase in ["prepared", "renamed", "published"] {
            let profile = tempfile::tempdir().unwrap();
            let downloads = tempfile::tempdir().unwrap();
            let (node, file) = retained_file(profile.path(), 1);
            node.set_attachment_global_auto(true).unwrap();
            export::INTERRUPT.set(Some(phase));
            assert!(
                node.save_automatic_download("alice", file, downloads.path())
                    .is_err()
            );
            let target = downloads.path().join("retained.bin");
            std::fs::write(&target, b"user content").unwrap();
            assert!(
                node.save_automatic_download("alice", file, downloads.path())
                    .is_err()
            );
            assert_eq!(std::fs::read(target).unwrap(), b"user content");
            assert_eq!(node.read_file(file).unwrap(), vec![7; CHUNK_SIZE]);
        }
    }

    #[test]
    fn automatic_export_replays_receipt_without_new_destination() {
        let profile = tempfile::tempdir().unwrap();
        let downloads = tempfile::tempdir().unwrap();
        let (node, file) = retained_file(profile.path(), 1);
        node.set_attachment_global_auto(true).unwrap();
        std::fs::write(downloads.path().join("retained.bin"), b"earlier").unwrap();
        let path = node
            .save_automatic_download("alice", file, downloads.path())
            .unwrap();
        assert_eq!(path.file_name().unwrap(), "retained (1).bin");
        assert_eq!(
            node.save_automatic_download("alice", file, downloads.path())
                .unwrap(),
            path
        );
        assert_eq!(std::fs::read_dir(downloads.path()).unwrap().count(), 2);
        assert_eq!(
            std::fs::read(downloads.path().join("retained.bin")).unwrap(),
            b"earlier"
        );
    }

    #[test]
    fn indexed_file_legacy_save_streams_and_preserves_retained_chunks() {
        let directory = tempfile::tempdir().unwrap();
        let (node, file) = retained_file(directory.path(), 3);
        let destination = directory.path().join("export.bin");
        assert!(matches!(
            node.save_file(file, &destination),
            Err(NodeError::Authorization(_))
        ));
        assert!(!destination.exists());
        node.decide_attachment(file, true).unwrap();
        node.save_file(file, &destination).unwrap();
        assert_eq!(
            std::fs::read(&destination).unwrap(),
            vec![7; CHUNK_SIZE * 3]
        );
        assert_eq!(node.chunk_ids(file).unwrap().total, 3);
        assert!(!directory.path().join("export.bin.part").exists());
        assert_eq!(node.read_file(file).unwrap(), vec![7; CHUNK_SIZE * 3]);
    }

    #[test]
    fn indexed_file_streamed_media_verifies_checksum_before_publication() {
        let directory = tempfile::tempdir().unwrap();
        let (node, file) = retained_file(directory.path(), 3);
        let manifest = node.files.lock().unwrap().manifest(file).unwrap().unwrap();
        let mut invalid = manifest.clone();
        let AnyManifest::V1(value) = &mut invalid else {
            panic!("v1 fixture");
        };
        value.checksum = [0; 32];
        assert!(node.store_received_media(&invalid).is_err());
        assert!(!node.media.contains(file));
        node.store_received_media(&manifest).unwrap();
        assert_eq!(node.media.read(file).unwrap(), vec![7; CHUNK_SIZE * 3]);
    }

    #[test]
    fn indexed_file_media_preparation_cannot_resurrect_deleted_offer() {
        let directory = tempfile::tempdir().unwrap();
        let (node, file) = retained_file(directory.path(), 3);
        let manifest = node.files.lock().unwrap().manifest(file).unwrap().unwrap();
        let offer = node
            .files
            .lock()
            .unwrap()
            .offers(Some(file), None)
            .next()
            .unwrap()
            .unwrap();
        let deleting = node.clone();
        node.media.before_prepare_for_test(Box::new(move || {
            assert!(
                deleting
                    .delete_message(offer.parent, offer.event, false)
                    .unwrap()
                    > 0
            );
        }));
        assert!(node.store_received_media(&manifest).is_err());
        assert!(!node.media.contains(file));
        assert!(node.files.lock().unwrap().manifest(file).unwrap().is_none());
    }
}

#[cfg(test)]
mod bounded_preview_tests {
    #[test]
    fn preview_applies_jpeg_exif_orientation() {
        use image::ImageEncoder;
        let mut bytes = Vec::new();
        let mut encoder = image::codecs::jpeg::JpegEncoder::new(&mut bytes);
        // Little-endian TIFF: one SHORT Orientation entry, rotate 90 degrees clockwise.
        encoder
            .set_exif_metadata(vec![
                73, 73, 42, 0, 8, 0, 0, 0, 1, 0, 18, 1, 3, 0, 1, 0, 0, 0, 6, 0, 0, 0, 0, 0, 0, 0,
            ])
            .unwrap();
        encoder
            .encode(&[100; 3 * 20 * 10], 20, 10, image::ExtendedColorType::Rgb8)
            .unwrap();
        assert_eq!(
            super::image_frame::display_dimensions(&bytes, "image/jpeg"),
            Some([10, 20])
        );
        let source = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(source.path(), &bytes).unwrap();
        assert_eq!(
            super::Node::local_image_dimensions(source.path()),
            Some([10, 20])
        );
        let preview = super::bounded_static_preview(&bytes).unwrap();
        let image = image::load_from_memory(&preview).unwrap();
        assert_eq!((image.width(), image.height()), (10, 20));
    }

    #[test]
    fn local_image_dimensions_handles_png_and_invalid_sources() {
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("source");
        assert_eq!(super::Node::local_image_dimensions(&source), None);
        assert_eq!(super::Node::local_image_dimensions(directory.path()), None);
        std::fs::write(&source, b"not an image").unwrap();
        assert_eq!(super::Node::local_image_dimensions(&source), None);
        std::fs::write(&source, b"\x89PNG\r\n\x1a\n").unwrap();
        assert_eq!(super::Node::local_image_dimensions(&source), None);
        image::DynamicImage::new_rgba8(30, 15)
            .save_with_format(&source, image::ImageFormat::Png)
            .unwrap();
        assert_eq!(super::Node::local_image_dimensions(&source), Some([30, 15]));
    }

    #[test]
    fn preview_bounds_dimensions_preserves_alpha_and_rejects_excess_pixels() {
        let image = image::DynamicImage::new_rgba8(1600, 800);
        let mut encoded = std::io::Cursor::new(Vec::new());
        image
            .write_to(&mut encoded, image::ImageFormat::Png)
            .unwrap();
        let preview = super::bounded_static_preview(&encoded.into_inner()).unwrap();
        let decoded = image::load_from_memory(&preview).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (768, 384));
        assert_eq!(decoded.to_rgba8().get_pixel(0, 0).0[3], 0);
        assert!(super::preview_pixel_budget(4097, 4096).is_err());
        assert!(super::bounded_static_preview(b"invalid").is_err());
    }
}

fn preview_pixel_budget(width: u32, height: u32) -> Result<(), NodeError> {
    if width == 0 || height == 0 || u64::from(width) * u64::from(height) > 16 * 1024 * 1024 {
        return Err(NodeError::File("preview pixel budget".into()));
    }
    Ok(())
}

fn bounded_static_preview(bytes: &[u8]) -> Result<Vec<u8>, NodeError> {
    static_preview_at(bytes, 768, 16 * 1024 * 1024)
}

pub(in crate::node) fn static_preview_at(
    bytes: &[u8],
    edge: u32,
    limit: usize,
) -> Result<Vec<u8>, NodeError> {
    use image::ImageDecoder;
    let failed = |error: image::ImageError| NodeError::File(format!("preview decode: {error}"));
    if bytes.len() > limit {
        return Err(NodeError::File("preview input budget".into()));
    }
    let format = image::guess_format(bytes).map_err(failed)?;
    if !matches!(format, image::ImageFormat::Png | image::ImageFormat::Jpeg) {
        return Err(NodeError::File("unsupported static preview".into()));
    }
    // Keep APNG animation intact. Inspect only checked chunk lengths; never decode a frame.
    if format == image::ImageFormat::Png {
        let mut offset = 8usize;
        while let Some(header) = bytes.get(offset..offset.saturating_add(8)) {
            let length = u32::from_be_bytes(header[..4].try_into().unwrap()) as usize;
            if &header[4..8] == b"acTL" {
                return Ok(bytes.to_vec());
            }
            offset = offset
                .checked_add(length)
                .and_then(|value| value.checked_add(12))
                .ok_or_else(|| NodeError::File("invalid PNG length".into()))?;
        }
    }
    let mut reader = image::ImageReader::with_format(std::io::Cursor::new(bytes), format);
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(64 * 1024 * 1024);
    limits.max_image_width = Some(16 * 1024 * 1024);
    limits.max_image_height = Some(16 * 1024 * 1024);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().map_err(failed)?;
    let (width, height) = decoder.dimensions();
    preview_pixel_budget(width, height)?;
    if decoder.total_bytes() > 64 * 1024 * 1024 {
        return Err(NodeError::File("preview allocation budget".into()));
    }
    let orientation = decoder.orientation().map_err(failed)?;
    let mut decoded = image::DynamicImage::from_decoder(decoder).map_err(failed)?;
    decoded.apply_orientation(orientation);
    let thumbnail = decoded
        .thumbnail(decoded.width().min(edge), decoded.height().min(edge))
        .to_rgba8();
    let mut output = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(thumbnail)
        .write_to(&mut output, image::ImageFormat::Png)
        .map_err(failed)?;
    Ok(output.into_inner())
}
