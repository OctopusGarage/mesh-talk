use super::*;
use crate::{
    eventlog::{EventId, LogError, event::ConversationId},
    identity::device::PublicIdentity,
    node::media_store::{LocatorPage, MediaStamp, MediaStore, PRESENCE_BATCH},
    storage::record_log::EncryptedRecordLog,
};
use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    ops::Bound,
    path::Path,
};
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NotePayload {
    #[serde(default, rename = "protected")]
    _protected: bool,
    title: String,
    body: String,
    updated: u64,
    pinned: bool,
    state: String,
    clock: BTreeMap<String, u64>,
}
fn valid_note(payload: &[u8], writer: &str) -> bool {
    serde_json::from_slice::<NotePayload>(payload).is_ok_and(|n| {
        n.title.chars().count() <= 200
            && n.updated <= 9_007_199_254_740_991
            && (matches!(n.state.as_str(), "active" | "trash")
                || (n.state == "deleted" && n.body.is_empty() && n.title.is_empty() && !n.pinned))
            && n.clock.len() <= 128
            && !n.clock.contains_key(writer)
            && n.clock
                .iter()
                .all(|(id, v)| hex(id, 32) && (1..=9_007_199_254_740_991).contains(v))
    })
}

const MAX_NOTE_KEYS: usize = 256;
const MAX_ORDINARY_KEYS: usize = 4096;
const MAX_MESSAGE_KEYS: usize = 65536;
const MAX_REFERENCE_KEYS: usize = 4096;
const MAX_PRESENTATION_KEYS: usize = 4096;
const MAX_GROUP_CONTROL_KEYS: usize = 4096;
const MAX_GROUP_OPERATION_KEYS: usize = 4096;
const MAX_OPERATION_LIVE: u64 = 32 * 1024 * 1024;
// Read receipts have no blobs; each other retained key owns at most one blob.
const MAX_OWNED_BLOBS: usize = MAX_ORDINARY_KEYS
    + MAX_MESSAGE_KEYS
    + MAX_REFERENCE_KEYS
    + MAX_GROUP_CONTROL_KEYS
    + MAX_GROUP_OPERATION_KEYS
    + MAX_NOTE_KEYS
    + 3 * MAX_PRESENTATION_KEYS;
// Include key.salt and one replacement/partial blob interrupted before cleanup.
const MAX_MEDIA_ENTRIES: usize = MAX_OWNED_BLOBS + 2;
const MAX_LIVE: u64 = 128 * 1024 * 1024;
// These are local encrypted-index limits, independent of document wire quotas.
const MAX_LOCAL_ROW: usize = 12 * 1024 * 1024;
pub(in crate::node) const MAX_LOCAL_FRONTIER: usize = 131_072;
const MAX_LOCAL_RECEIPTS: usize = 32 * 1024 * 1024;
const MAX_COMPACT_INDEX: usize = 112 * 1024 * 1024;
const INDEX_HEADER: usize = 6 + crate::storage::encryption::SALT_SIZE;
// bincode Vec length, frame length, nonce, and AES-GCM tag.
const INDEX_FRAME: usize = 8 + 4 + crate::storage::encryption::NONCE_SIZE + 16;

/// Never serialized into a wire metadata header or accepted from a remote merge.
#[derive(Clone, Serialize, Deserialize)]
struct LocalPublicationReceipt {
    version: u8,
    account_public: [u8; 32],
    source: PublicIdentity,
    group: [u8; 32],
    revision: u64,
    content_hash: [u8; 32],
    frontier_hex: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    draft_lifetime: Option<super::super::account_group::MembershipLifetime>,
}
impl LocalPublicationReceipt {
    fn matches(&self, meta: &AccountDocumentMeta, source: &PublicIdentity) -> bool {
        self.account_public == meta.account_public
            && self.source == *source
            && self.revision == meta.revision
            && self.content_hash == meta.content_hash
            && !meta.tombstone
            && match &meta.key {
                AccountDocumentKey::Draft {
                    conversation: DocumentConversation::Channel(channel),
                } => {
                    self.version == 2
                        && self.draft_lifetime.is_some()
                        && *channel == hex::encode(self.group)
                        && meta.writer_device == source.user_id()
                }
                AccountDocumentKey::GroupControl {
                    channel,
                    source_device,
                }
                | AccountDocumentKey::GroupInventory {
                    channel,
                    source_device,
                } => {
                    self.version == 1
                        && self.draft_lifetime.is_none()
                        && *channel == hex::encode(self.group)
                        && *source_device == source.user_id()
                        && meta.writer_device == *source_device
                }
                _ => false,
            }
    }

    fn frontier(&self) -> Option<Vec<EventId>> {
        if self.frontier_hex.is_empty()
            || !self.frontier_hex.len().is_multiple_of(64)
            || self.frontier_hex.len() > MAX_LOCAL_FRONTIER * 64
        {
            return None;
        }
        let bytes = hex::decode(&self.frontier_hex).ok()?;
        let ids: Vec<_> = bytes
            .as_chunks::<32>()
            .0
            .iter()
            .map(|bytes| EventId::new(*bytes))
            .collect();
        ids.windows(2).all(|pair| pair[0] < pair[1]).then_some(ids)
    }
}
#[derive(Serialize, Deserialize)]
struct LocalIndexRow {
    #[serde(flatten)]
    meta: AccountDocumentMeta,
    #[serde(
        default,
        rename = "_local_group_publication",
        skip_serializing_if = "Option::is_none"
    )]
    receipt: Option<serde_json::Value>,
    #[serde(
        default,
        rename = "_local_inventory_source_authenticated",
        skip_serializing_if = "is_false"
    )]
    source_authenticated: bool,
}
fn is_false(value: &bool) -> bool {
    !*value
}
struct RetainedPublicationReceipt {
    receipt: LocalPublicationReceipt,
    encoded_len: usize,
    row_len: usize,
}
fn encode_row(
    meta: &AccountDocumentMeta,
    receipt: Option<&LocalPublicationReceipt>,
    source_authenticated: bool,
) -> Result<Vec<u8>, LogError> {
    if receipt.is_none() && !source_authenticated {
        return serde_json::to_vec(meta).map_err(|_| corrupt());
    }
    serde_json::to_vec(&LocalIndexRow {
        meta: meta.clone(),
        receipt: receipt
            .map(serde_json::to_value)
            .transpose()
            .map_err(|_| corrupt())?,
        source_authenticated,
    })
    .map_err(|_| corrupt())
}
const MAX_INTRINSIC_CACHE_ENTRIES: usize = 128;
const MAX_INTRINSIC_CACHE_BYTES: usize = 2 * 1024 * 1024;

enum IntrinsicBody {
    Inventory(Box<super::inventory::GroupInventoryReference>),
    ControlHead(Box<crate::node::account_group::wire::GroupControlHead>),
}
struct IntrinsicCacheEntry {
    meta: AccountDocumentMeta,
    body: IntrinsicBody,
    charge: usize,
}

// Native current-thread command tests measure the synchronous projection caller,
// excluding LocalMaintenance's independently owned blocking-pool reads.
#[cfg(feature = "fast-test-kdf")]
thread_local! {
    static INVENTORY_BODY_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

// Caller scheduling qualification only: no payload, permission or custody.
// Direct get() always reads and verifies durable bytes. A matching file
// observation cannot renew the deadline for a complete integrity check.
struct OperationPublication {
    meta: AccountDocumentMeta,
    projection: [u8; 32],
    input: Option<[u8; 32]>,
    repair_at: std::time::Instant,
    checked_file: Option<CheckedOperationFile>,
}

struct CheckedOperationFile {
    stamp: MediaStamp,
    verify_at: std::time::Instant,
}

const OPERATION_BODY_CHECK: std::time::Duration = std::time::Duration::from_secs(30 * 60);
const MAX_OPERATION_PUBLICATIONS: usize = 128;
const OPERATION_PUBLICATION_REPAIR: std::time::Duration = std::time::Duration::from_secs(5 * 60);

pub(in crate::node) struct AccountDocumentStore {
    operation_publications: BTreeMap<AccountDocumentKey, OperationPublication>,
    // Account-scoped presentation facts only; never memoize live authorization.
    intrinsic_cache: BTreeMap<AccountDocumentKey, IntrinsicCacheEntry>,
    intrinsic_cache_bytes: usize,
    #[cfg(test)]
    body_reads: std::sync::atomic::AtomicUsize,
    #[cfg(test)]
    buffered_bytes: std::sync::atomic::AtomicUsize,
    #[cfg(test)]
    pub(super) inventory_body_validations: usize,
    file: EncryptedRecordLog<Vec<u8>>,
    media: MediaStore,
    current: BTreeMap<AccountDocumentKey, AccountDocumentMeta>,
    pub(in crate::node) call_accounts: BTreeSet<String>,
    pub(super) personal_pending: BTreeSet<DocumentConversation>,
    pub(super) personal_floors:
        BTreeMap<DocumentConversation, (AccountDocumentMeta, super::personal::PersonalControl)>,
    pub(super) personal_applied: BTreeSet<super::personal::AppliedKey>,
    pub(super) personal_archive_digest: [u8; 32],
    pub(super) personal:
        BTreeMap<AccountDocumentKey, (AccountDocumentMeta, super::personal::PersonalControl)>,
    account: [u8; 32],
    records: usize,
    journal_bytes: usize,
    counts: [usize; super::DOMAIN_COUNT],
    live_bytes: u64,
    operation_keys: usize,
    operation_bytes: u64,
    digest_xor: [[u8; 32]; super::DOMAIN_COUNT],
    incomplete: BTreeSet<AccountDocumentKey>,
    local_receipts: BTreeMap<AccountDocumentKey, RetainedPublicationReceipt>,
    // Bounded by current inventory keys; never exported in document metadata.
    inventory_source_floors: BTreeSet<AccountDocumentKey>,
    receipt_bytes: usize,
    index_bytes: usize,
    #[cfg(test)]
    receipt_limit: usize,
}
fn metadata_hash(meta: &AccountDocumentMeta) -> [u8; 32] {
    let mut hash = Sha256::new();
    hash.update(meta.message());
    hash.finalize().into()
}
fn corrupt() -> LogError {
    LogError::CorruptFile("invalid account document storage".into())
}
/// Narrow common recovery reads to one contiguous key variant. These empty
/// fields are ordering sentinels only. Never persist or transmit them.
/// GroupControl and DeviceHostname each span disjoint variants and still need
/// the full suffix, as does a caller resuming from a foreign key.
fn exchange_bounds(
    domain: AccountDocumentDomain,
    after: Option<&AccountDocumentKey>,
) -> (Bound<AccountDocumentKey>, Bound<AccountDocumentKey>) {
    use AccountDocumentDomain as Domain;
    use AccountDocumentKey as Key;
    use std::ops::Bound::{Excluded, Included, Unbounded};
    let suffix = || (after.cloned().map_or(Unbounded, Excluded), Unbounded);
    if after.is_some_and(|key| key.domain() != domain) {
        return suffix();
    }
    if domain == Domain::DeviceInfo {
        return (
            after.cloned().map_or_else(
                || {
                    Included(Key::DeviceInfo {
                        device_id: String::new(),
                    })
                },
                Excluded,
            ),
            Unbounded,
        );
    }
    let conversation = || DocumentConversation::Account(String::new());
    let receipts = || Key::ReadReceipt {
        conversation: conversation(),
        message_id: String::new(),
    };
    let packs = || Key::CustomizationPack {
        pack_id: String::new(),
    };
    let avatars = || Key::AvatarOverride {
        target: conversation(),
    };
    let (first, next) = match domain {
        Domain::Draft => (
            Key::Draft {
                conversation: conversation(),
            },
            receipts(),
        ),
        Domain::ReadReceipt => (receipts(), packs()),
        Domain::CustomizationPack => (packs(), avatars()),
        Domain::AvatarOverride => (
            avatars(),
            Key::DmReaction {
                peer_account: String::new(),
                target: String::new(),
                actor_account: String::new(),
                emoji: String::new(),
            },
        ),
        Domain::GroupInventory => (
            Key::GroupInventory {
                channel: String::new(),
                source_device: String::new(),
            },
            Key::DeviceHostname {
                device_id: String::new(),
            },
        ),
        Domain::PublicProfile => (
            Key::PublicProfile {
                account: String::new(),
                source_device: String::new(),
            },
            Key::GroupActivity {
                channel: String::new(),
                source_device: String::new(),
            },
        ),
        _ => return suffix(),
    };
    (
        after.cloned().map_or(Included(first), Excluded),
        Excluded(next),
    )
}

fn scope_contains(
    key: &AccountDocumentKey,
    domain: AccountDocumentDomain,
    operations: bool,
    legacy: bool,
    personal: bool,
) -> bool {
    key.domain() == domain
        && match key {
            AccountDocumentKey::ConversationPersonal { .. } => personal,
            AccountDocumentKey::GroupOperation { .. } => operations,
            AccountDocumentKey::GroupLegacyOperation { .. } => operations && legacy,
            _ => true,
        }
}

impl AccountDocumentStore {
    #[cfg(test)]
    pub(in crate::node) fn open(
        dir: &Path,
        password: &str,
        account: &[u8; 32],
    ) -> Result<Self, LogError> {
        Self::open_inner(None, dir, password, account)
    }
    /// Authenticate the legacy owner before the first shared SQL publication.
    /// Warm opens already retain that publication and avoid this migration-only
    /// validation pass, including its standalone blob inventory.
    pub(in crate::node) fn authenticate_legacy(
        profile: &crate::storage::profile::context::ProfileStorage,
        dir: &Path,
        password: &str,
        account: &[u8; 32],
    ) -> Result<(), LogError> {
        if profile.participant_database().is_none() {
            drop(Self::open_inner(None, dir, password, account)?);
        }
        Ok(())
    }
    pub(in crate::node) fn open_profile(
        profile: std::sync::Arc<crate::storage::profile::context::ProfileStorage>,
        dir: &Path,
        password: &str,
        account: &[u8; 32],
    ) -> Result<Self, LogError> {
        Self::open_inner(Some(profile), dir, password, account)
    }
    fn open_inner(
        profile: Option<std::sync::Arc<crate::storage::profile::context::ProfileStorage>>,
        dir: &Path,
        password: &str,
        account: &[u8; 32],
    ) -> Result<Self, LogError> {
        let id = crate::identity::account::AccountPublic {
            ed25519_pub: *account,
        }
        .account_id();
        let scoped =
            zeroize::Zeroizing::new(format!("mesh-talk-account-documents-v1:{id}:{password}"));
        let path = dir.join(format!("account-documents-{id}.log"));
        match std::fs::symlink_metadata(&path) {
            Ok(m) if !m.is_file() || m.len() > 128 * 1024 * 1024 => return Err(corrupt()),
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(LogError::Io(e)),
        }
        let (file, rows): (_, Vec<Vec<u8>>) = EncryptedRecordLog::open(&path, &scoped, b"MTADO1")?;
        let blob_root = dir.join(format!("account-document-blobs-{id}"));
        for path in [&blob_root, &blob_root.join("media")] {
            match std::fs::symlink_metadata(path) {
                Ok(m) if !m.is_dir() => return Err(corrupt()),
                Ok(_) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(LogError::Io(e)),
            }
        }
        // This namespace belongs exclusively to account documents. Other media
        // stores keep their own recovery policy and are never scanned here.
        if profile.is_none() {
            match std::fs::read_dir(blob_root.join("media")) {
                Ok(entries) => {
                    for (i, entry) in entries.enumerate() {
                        if i >= MAX_MEDIA_ENTRIES {
                            return Err(corrupt());
                        }
                        let entry = entry.map_err(LogError::Io)?;
                        if entry.file_type().map_err(LogError::Io)?.is_file()
                            && entry.file_name().to_str().is_some_and(|name| {
                                name.strip_suffix(".bin.part")
                                    .is_some_and(|stem| hex(stem, 64))
                            })
                        {
                            std::fs::remove_file(entry.path()).map_err(LogError::Io)?;
                        }
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(LogError::Io(e)),
            }
        }
        let indexed = profile.is_some();
        let media = match profile {
            Some(profile) => {
                MediaStore::open_profile(profile, &blob_root, &scoped, &id, Some(MAX_MEDIA_ENTRIES))
            }
            None => MediaStore::open(&blob_root, &scoped, &id),
        }
        .map_err(LogError::Io)?;
        let journal_bytes =
            INDEX_HEADER + rows.iter().map(|r| r.len() + INDEX_FRAME).sum::<usize>();
        let mut store = Self {
            operation_publications: BTreeMap::new(),
            intrinsic_cache: BTreeMap::new(),
            intrinsic_cache_bytes: 0,
            #[cfg(test)]
            inventory_body_validations: 0,
            #[cfg(test)]
            body_reads: std::sync::atomic::AtomicUsize::new(0),
            #[cfg(test)]
            buffered_bytes: std::sync::atomic::AtomicUsize::new(0),
            file,
            media,
            current: BTreeMap::new(),
            call_accounts: BTreeSet::new(),
            personal: BTreeMap::new(),
            personal_pending: BTreeSet::new(),
            personal_floors: BTreeMap::new(),
            personal_applied: BTreeSet::new(),
            personal_archive_digest: [0; 32],
            account: *account,
            records: rows.len(),
            journal_bytes,
            counts: [0; super::DOMAIN_COUNT],
            live_bytes: 0,
            operation_keys: 0,
            operation_bytes: 0,
            digest_xor: [[0; 32]; super::DOMAIN_COUNT],
            incomplete: BTreeSet::new(),
            local_receipts: BTreeMap::new(),
            inventory_source_floors: BTreeSet::new(),
            receipt_bytes: 0,
            index_bytes: INDEX_HEADER,
            #[cfg(test)]
            receipt_limit: MAX_LOCAL_RECEIPTS,
        };
        for bytes in rows {
            if bytes.len() > MAX_LOCAL_ROW {
                return Err(corrupt());
            }
            let row: LocalIndexRow = serde_json::from_slice(&bytes).map_err(|_| corrupt())?;
            if bytes.len() > 8192
                && (row.receipt.is_none()
                    || !matches!(
                        row.meta.key,
                        AccountDocumentKey::GroupControl { .. }
                            | AccountDocumentKey::GroupInventory { .. }
                    ))
            {
                return Err(corrupt());
            }
            store.validate(&row.meta)?;
            let receipt = row
                .receipt
                .and_then(|value| serde_json::from_value::<LocalPublicationReceipt>(value).ok())
                .filter(|receipt| {
                    receipt.matches(&row.meta, &receipt.source)
                        && (receipt.version == 2 || receipt.frontier().is_some())
                });
            if row.source_authenticated
                && !matches!(row.meta.key, AccountDocumentKey::GroupInventory { .. })
            {
                return Err(corrupt());
            }
            let same = store.current.get(&row.meta.key) == Some(&row.meta);
            let newer = store
                .current
                .get(&row.meta.key)
                .is_none_or(|old| old.order() < row.meta.order());
            let local_repair = same
                && (receipt.is_some() && !store.local_receipts.contains_key(&row.meta.key)
                    || row.source_authenticated
                        && !store.inventory_source_floors.contains(&row.meta.key));
            if newer || local_repair {
                // Local auxiliary state may be durably repaired without changing
                // the public signed metadata. Replay must retain that same-head
                // receipt/floor, and cannot erase an already retained receipt.
                let receipt = if same {
                    receipt.or_else(|| {
                        store
                            .local_receipts
                            .get(&row.meta.key)
                            .map(|retained| retained.receipt.clone())
                    })
                } else {
                    receipt
                };
                store.install_record(row.meta, receipt, row.source_authenticated);
            }
        }
        store.verify_open_documents()?;
        if indexed {
            store.media.schedule_gc().map_err(LogError::Io)?;
        } else {
            store
                .media
                .prune_unreferenced(&store.live())
                .map_err(LogError::Io)?;
        }

        Ok(store)
    }
    pub(in crate::node) fn media_maintenance_pending(&self) -> Result<bool, LogError> {
        self.media.gc_pending().map_err(LogError::Io)
    }
    /// Caller holds this document owner while a bounded physical cleanup turn
    /// checks its current references and removes orphaned bytes.
    pub(in crate::node) fn maintain_media(&self) -> Result<(), LogError> {
        self.media
            .gc_step(|file| {
                Ok(self.current.values().any(|meta| {
                    !meta.tombstone && meta.content_len > 0 && meta.content_hash == *file.as_bytes()
                }))
            })
            .map_err(LogError::Io)
    }
    #[cfg(test)]
    pub(super) fn operation_file_for_test(&self, hash: [u8; 32]) -> std::path::PathBuf {
        self.media.path(ConversationId::new(hash)).unwrap()
    }
    #[cfg(test)]
    pub(super) fn remove_blob_for_test(&self, hash: [u8; 32]) {
        self.media.remove(ConversationId::new(hash)).unwrap();
    }
    #[cfg(test)]
    pub(in crate::node) fn fail_index_for_test(&mut self, fail: bool) {
        self.file.fail_appends_for_test(fail).unwrap();
    }
    #[cfg(test)]
    pub(super) fn publication_budget_for_test(&mut self, limit: usize) {
        self.receipt_limit = limit;
    }
    #[cfg(test)]
    pub(super) fn compact_next_for_test(&mut self) {
        self.records = self.current.len().saturating_mul(2).saturating_add(32);
    }
    pub(super) fn operation_publication_unchanged(
        &mut self,
        meta: Option<&AccountDocumentMeta>,
        projection: [u8; 32],
        verified: Option<[u8; 32]>,
    ) -> bool {
        let Some(meta) = meta else {
            return false;
        };
        if verified != Some(meta.content_hash) || meta.tombstone {
            self.operation_publications.remove(&meta.key);
            return false;
        }
        let Some(entry) = self.operation_publications.get_mut(&meta.key) else {
            return false;
        };
        if entry.meta != *meta || entry.projection != projection {
            return false;
        }
        let now = std::time::Instant::now();
        if now < entry.repair_at {
            return true;
        }
        if let Some(file) = &entry.checked_file
            && now < file.verify_at
            && self
                .media
                .publication_stamp(ConversationId::new(meta.content_hash))
                .as_ref()
                == Some(&file.stamp)
        {
            entry.repair_at = (now + OPERATION_PUBLICATION_REPAIR).min(file.verify_at);
            return true;
        }
        // A failed read or repair cannot revive the previous observation.
        entry.checked_file = None;
        false
    }

    /// Called after materializing the live projection. Only a previously
    /// verified, identical head can skip parsing on a due full read. Its
    /// entire durable blob must still pass authentication, length and hash.
    pub(super) fn operation_head_matches(
        &mut self,
        meta: Option<&AccountDocumentMeta>,
        projection: [u8; 32],
        verified: Option<[u8; 32]>,
        decode_projection: impl FnOnce(AccountDocument) -> Option<[u8; 32]>,
    ) -> bool {
        let Some(meta) = meta else { return false };
        if self.operation_publication_unchanged(Some(meta), projection, verified) {
            return true;
        }

        // Missing verification and tombstones retire the entry in the check
        // above. A cold or replaced head must establish its projection first.
        let known = self
            .operation_publications
            .get(&meta.key)
            .is_some_and(|entry| entry.meta == *meta && entry.projection == projection);
        if !known {
            if self
                .get(&meta.key)
                .ok()
                .flatten()
                .and_then(decode_projection)
                != Some(projection)
            {
                return false;
            }
            self.remember_operation_publication(meta.clone(), projection);
            return true;
        }

        let before = if matches!(meta.key, AccountDocumentKey::GroupOperation { .. }) {
            self.media
                .publication_stamp(ConversationId::new(meta.content_hash))
        } else {
            None
        };
        if self.check_document_content(meta, None, None).is_err() {
            return false;
        }
        self.remember_checked_operation(meta, projection, before);
        true
    }

    pub(super) fn operation_publication_input_unchanged(
        &mut self,
        meta: Option<&AccountDocumentMeta>,
        input: [u8; 32],
        verified: Option<[u8; 32]>,
    ) -> bool {
        let projection = meta
            .and_then(|meta| self.operation_publications.get(&meta.key))
            .filter(|entry| entry.input == Some(input))
            .map(|entry| entry.projection);
        projection.is_some_and(|projection| {
            self.operation_publication_unchanged(meta, projection, verified)
        })
    }
    /// Attach only the before/after stable input to an already validated head.
    /// Updating qualification never renews the owner's sparse repair deadline.
    pub(super) fn qualify_operation_publication(
        &mut self,
        meta: &AccountDocumentMeta,
        input: Option<[u8; 32]>,
    ) {
        if let Some(entry) = self.operation_publications.get_mut(&meta.key)
            && entry.meta == *meta
        {
            entry.input = input;
        }
    }
    pub(super) fn remember_operation_publication(
        &mut self,
        meta: AccountDocumentMeta,
        projection: [u8; 32],
    ) {
        if !matches!(
            meta.key,
            AccountDocumentKey::GroupOperation { .. }
                | AccountDocumentKey::GroupLegacyOperation { .. }
        ) {
            return;
        }
        if !self.operation_publications.contains_key(&meta.key)
            && self.operation_publications.len() >= MAX_OPERATION_PUBLICATIONS
            && let Some(oldest) = self
                .operation_publications
                .iter()
                .min_by_key(|(_, entry)| entry.repair_at)
                .map(|(key, _)| key.clone())
        {
            self.operation_publications.remove(&oldest);
        }
        self.operation_publications.insert(
            meta.key.clone(),
            OperationPublication {
                meta,
                projection,
                input: None,
                repair_at: std::time::Instant::now() + OPERATION_PUBLICATION_REPAIR,
                checked_file: None,
            },
        );
    }

    /// Only a successful read of an unchanged own frame gets here. Require
    /// the same locator and regular file on both sides of that verified read.
    fn remember_checked_operation(
        &mut self,
        meta: &AccountDocumentMeta,
        projection: [u8; 32],
        before: Option<MediaStamp>,
    ) {
        self.remember_operation_publication(meta.clone(), projection);
        if let Some(stamp) = before
            && self
                .media
                .publication_stamp(ConversationId::new(meta.content_hash))
                .as_ref()
                == Some(&stamp)
            && let Some(entry) = self.operation_publications.get_mut(&meta.key)
        {
            entry.checked_file = Some(CheckedOperationFile {
                stamp,
                verify_at: std::time::Instant::now() + OPERATION_BODY_CHECK,
            });
        }
    }

    #[cfg(test)]
    pub(super) fn operation_body_deadline_for_test(
        &self,
        key: &AccountDocumentKey,
    ) -> Option<std::time::Instant> {
        Some(
            self.operation_publications
                .get(key)?
                .checked_file
                .as_ref()?
                .verify_at,
        )
    }

    #[cfg(test)]
    pub(super) fn due_operation_file_checks_for_test(&mut self) {
        for entry in self.operation_publications.values_mut() {
            entry.repair_at = std::time::Instant::now();
        }
    }
    #[cfg(test)]
    pub(super) fn expire_operation_publications_for_test(&mut self) {
        self.due_operation_file_checks_for_test();
        for entry in self.operation_publications.values_mut() {
            if let Some(file) = entry.checked_file.as_mut() {
                file.verify_at = entry.repair_at;
            }
        }
    }
    pub(super) fn note_versions(&self, note_id: &str) -> Vec<DocumentVersion> {
        let start = AccountDocumentKey::PrivateNote {
            note_id: note_id.to_owned(),
            source_device: String::new(),
        };
        self.current
            .range(start..)
            .take_while(|(key, _)| {
                matches!(key, AccountDocumentKey::PrivateNote { note_id: id, .. } if id == note_id)
            })
            .map(|(_, meta)| meta.version())
            .collect()
    }
    pub(super) fn meta(&self, key: &AccountDocumentKey) -> Option<AccountDocumentMeta> {
        self.current.get(key).cloned()
    }
    /// Recheck a local publication under the store lock. The caller must have
    /// read or committed its bytes in this turn. Metadata alone cannot prove them.
    pub(super) fn inventory_still_current(&self, meta: &AccountDocumentMeta) -> bool {
        matches!(meta.key, AccountDocumentKey::GroupInventory { .. })
            && !meta.tombstone
            && self.current.get(&meta.key) == Some(meta)
            && !self.incomplete.contains(&meta.key)
    }
    // Grant payloads are certified at merge. Listing needs only current signed
    // heads, including phones enrolled on another desktop.
    pub(in crate::node) fn granted_phone_ids(&self) -> Vec<String> {
        let first = AccountDocumentKey::PhoneGrant {
            device_id: String::new(),
        };
        self.current
            .range(first..)
            .map_while(|(key, meta)| match key {
                AccountDocumentKey::PhoneGrant { device_id } => Some((device_id, meta)),
                _ => None,
            })
            .filter(|(_, meta)| !meta.tombstone)
            .map(|(id, _)| id.clone())
            .collect()
    }

    pub(super) fn reaction_metadata_page(
        &self,
        peer: &str,
        target: &str,
        after: Option<&AccountDocumentKey>,
    ) -> Result<Vec<AccountDocumentMeta>, LogError> {
        use std::ops::Bound::{Excluded, Included, Unbounded};
        let first = AccountDocumentKey::DmReaction {
            peer_account: peer.into(),
            target: target.into(),
            actor_account: String::new(),
            emoji: String::new(),
        };
        if after.is_some_and(|key| !matches!(key, AccountDocumentKey::DmReaction {peer_account, target: selected, ..} if peer_account==peer && selected==target)) {
            return Err(LogError::InvalidPageBudget);
        }
        let lower = after.map_or(Included(&first), Excluded);
        let mut out = Vec::new();
        let mut bytes = 0usize;
        for (key, meta) in self.current.range((lower, Unbounded)) {
            if !matches!(key, AccountDocumentKey::DmReaction {peer_account, target: selected, ..} if peer_account==peer && selected==target)
            {
                break;
            }
            let required = (meta.content_len as usize)
                .checked_mul(3)
                .and_then(|n| n.checked_add(1024))
                .ok_or(LogError::RepositoryCounterExhausted)?;
            if out.len() == 64 || bytes + required > 8 * 1024 * 1024 {
                if out.is_empty() {
                    return Err(LogError::PageBudgetTooSmall { required });
                }
                break;
            }
            bytes += required;
            out.push(meta.clone());
        }
        Ok(out)
    }
    pub(super) fn recent_calls(
        &self,
        peer: &str,
        limit: usize,
        since: u64,
    ) -> Result<Vec<AccountDocument>, LogError> {
        self.recent_call_keys(peer, since)
            .take(limit)
            .filter_map(|key| self.get(key).transpose())
            .collect()
    }

    pub(super) fn recent_call_keys(
        &self,
        peer: &str,
        since: u64,
    ) -> impl Iterator<Item = &AccountDocumentKey> {
        let floor = self
            .personal_floors
            .get(&DocumentConversation::Account(peer.into()))
            .map(|(meta, _)| hex::encode(meta.content_hash));
        let bound = |started_ms| AccountDocumentKey::CallHistory {
            peer_account: peer.into(),
            floor: floor.clone(),
            started_ms,
            call_id: String::new(),
        };
        self.current
            .range(bound(since)..bound(u64::MAX))
            .rev()
            .filter(|(_, meta)| !meta.tombstone)
            .map(|(key, _)| key)
    }
    pub(super) fn list(
        &self,
        domain: AccountDocumentDomain,
        after: Option<&AccountDocumentKey>,
        limit: usize,
    ) -> Vec<AccountDocumentMeta> {
        self.list_exchange_scope(domain, after, limit, true, true, true)
    }
    #[cfg(test)]
    pub(super) fn list_scope(
        &self,
        domain: AccountDocumentDomain,
        after: Option<&AccountDocumentKey>,
        limit: usize,
        include_operations: bool,
    ) -> Vec<AccountDocumentMeta> {
        self.list_operation_scope(domain, after, limit, include_operations, false)
    }
    #[cfg(test)]
    pub(super) fn list_operation_scope(
        &self,
        domain: AccountDocumentDomain,
        after: Option<&AccountDocumentKey>,
        limit: usize,
        include_operations: bool,
        include_legacy: bool,
    ) -> Vec<AccountDocumentMeta> {
        self.list_exchange_scope(
            domain,
            after,
            limit,
            include_operations,
            include_legacy,
            false,
        )
    }
    pub(super) fn list_exchange_scope(
        &self,
        domain: AccountDocumentDomain,
        after: Option<&AccountDocumentKey>,
        limit: usize,
        include_operations: bool,
        include_legacy: bool,
        include_personal: bool,
    ) -> Vec<AccountDocumentMeta> {
        self.exchange_rows(
            domain,
            after,
            include_operations,
            include_legacy,
            include_personal,
        )
        .take(limit.min(64))
        .cloned()
        .collect()
    }

    fn exchange_rows<'a>(
        &'a self,
        domain: AccountDocumentDomain,
        after: Option<&'a AccountDocumentKey>,
        include_operations: bool,
        include_legacy: bool,
        include_personal: bool,
    ) -> impl Iterator<Item = &'a AccountDocumentMeta> {
        self.current
            .range(exchange_bounds(domain, after))
            .map(|(_, meta)| meta)
            .filter(move |meta| {
                scope_contains(
                    &meta.key,
                    domain,
                    include_operations,
                    include_legacy,
                    include_personal,
                )
            })
    }

    /// A matching access-only digest makes these role rows redundant, not
    /// unauthorized. Filter them before page limits while preserving key order.
    pub(super) fn list_operation_patch(
        &self,
        after: Option<&AccountDocumentKey>,
        limit: usize,
        include_legacy: bool,
        include_personal: bool,
        known_roles: [u8; 32],
    ) -> Vec<AccountDocumentMeta> {
        let roles_known = known_roles != [0; 32]
            && known_roles == self.digest_scope(AccountDocumentDomain::GroupControl, false);
        self.exchange_rows(
            AccountDocumentDomain::GroupControl,
            after,
            true,
            include_legacy,
            include_personal,
        )
        .filter(|meta| !roles_known || !matches!(meta.key, AccountDocumentKey::GroupControl { .. }))
        .take(limit.min(64))
        .cloned()
        .collect()
    }
    pub(super) fn has_device_info(&self) -> bool {
        self.counts[AccountDocumentDomain::DeviceInfo as usize] != 0
    }
    pub(super) fn has_private_notes(&self) -> bool {
        self.counts[AccountDocumentDomain::PrivateNote as usize] != 0
    }
    pub(super) fn has_recall_agreements(&self) -> bool {
        self.counts[AccountDocumentDomain::RecallAgreement as usize] != 0
    }
    pub(super) fn digest(&self, domain: AccountDocumentDomain) -> [u8; 32] {
        if !self.incomplete.is_empty()
            && self
                .incomplete
                .range(exchange_bounds(domain, None))
                .any(|key| key.domain() == domain)
        {
            return [0; 32];
        }
        let index = domain as usize;
        let mut hash = Sha256::new();
        hash.update(b"mesh-talk-account-document-index-v1");
        hash.update([domain.digest_discriminator()]);
        hash.update(self.digest_xor[index]);
        hash.update((self.counts[index] as u64).to_be_bytes());
        hash.finalize().into()
    }
    pub(super) fn digest_scope(
        &self,
        domain: AccountDocumentDomain,
        include_operations: bool,
    ) -> [u8; 32] {
        self.digest_operation_scope(domain, include_operations, false)
    }
    pub(super) fn digest_operation_scope(
        &self,
        domain: AccountDocumentDomain,
        include_operations: bool,
        include_legacy: bool,
    ) -> [u8; 32] {
        self.digest_exchange_scope(domain, include_operations, include_legacy, false)
    }
    pub(super) fn digest_exchange_scope(
        &self,
        domain: AccountDocumentDomain,
        include_operations: bool,
        include_legacy: bool,
        include_personal: bool,
    ) -> [u8; 32] {
        if domain != AccountDocumentDomain::GroupControl
            || (include_operations && include_legacy && include_personal)
        {
            return self.digest(domain);
        }
        if self.incomplete.iter().any(|key| {
            scope_contains(
                key,
                domain,
                include_operations,
                include_legacy,
                include_personal,
            )
        }) {
            return [0; 32];
        }
        let mut xor = [0; 32];
        let mut count = 0u64;
        for meta in self.current.values().filter(|meta| {
            scope_contains(
                &meta.key,
                domain,
                include_operations,
                include_legacy,
                include_personal,
            )
        }) {
            count += 1;
            for (byte, part) in xor.iter_mut().zip(metadata_hash(meta)) {
                *byte ^= part;
            }
        }
        let mut hash = Sha256::new();
        hash.update(b"mesh-talk-account-document-index-v1");
        hash.update([domain.digest_discriminator()]);
        hash.update(xor);
        hash.update(count.to_be_bytes());
        hash.finalize().into()
    }
    pub(super) fn legacy_operation_rows(&self) -> Vec<AccountDocumentMeta> {
        self.current
            .values()
            .filter(|meta| matches!(meta.key, AccountDocumentKey::GroupLegacyOperation { .. }))
            .take(MAX_GROUP_OPERATION_KEYS)
            .cloned()
            .collect()
    }
    pub(super) fn operation_rows(&self) -> Vec<AccountDocumentMeta> {
        self.current
            .values()
            .filter(|meta| matches!(meta.key, AccountDocumentKey::GroupOperation { .. }))
            .take(MAX_GROUP_OPERATION_KEYS)
            .cloned()
            .collect()
    }
    pub(super) fn list_custody(
        &self,
        start: &AccountDocumentKey,
        channel: &str,
        event: &str,
    ) -> Vec<AccountDocumentMeta> {
        self.current.range(start.clone()..).take_while(|(key, _)| matches!(key, AccountDocumentKey::ChannelCustody { channel: c, event: e, .. } if c == channel && e == event)).take(4096).map(|(_, meta)| meta.clone()).collect()
    }
    pub(super) fn inventory_channel_rows(&self, channel: &str) -> Vec<AccountDocumentMeta> {
        let start = AccountDocumentKey::GroupInventory {
            channel: channel.to_owned(),
            source_device: String::new(),
        };
        self.current.range(start..).take_while(|(key, _)| matches!(key, AccountDocumentKey::GroupInventory { channel: id, .. } if id == channel)).take(MAX_REFERENCE_KEYS).map(|(_, meta)| meta.clone()).collect()
    }
    // Listing and recovery use the same ordered range. Borrow candidates
    // so a physical local group can be excluded before cloning metadata.
    pub(super) fn inventory_rows(&self) -> impl Iterator<Item = &AccountDocumentMeta> {
        self.exchange_rows(
            AccountDocumentDomain::GroupInventory,
            None,
            false,
            false,
            false,
        )
        .take(MAX_REFERENCE_KEYS)
    }
    pub(super) fn group_control_rows(&self, channel: &str) -> Vec<AccountDocumentMeta> {
        let start = AccountDocumentKey::GroupControl {
            channel: channel.to_owned(),
            source_device: String::new(),
        };
        self.current.range(start..)
            .take_while(|(key, _)| matches!(key, AccountDocumentKey::GroupControl { channel: id, .. } if id == channel))
            .take(MAX_GROUP_CONTROL_KEYS).map(|(_, meta)| meta.clone()).collect()
    }
    #[cfg(test)]
    fn install(&mut self, meta: AccountDocumentMeta) {
        self.install_record(meta, None, false);
    }
    fn install_record(
        &mut self,
        meta: AccountDocumentMeta,
        receipt: Option<LocalPublicationReceipt>,
        source_authenticated: bool,
    ) {
        if let AccountDocumentKey::CallHistory { peer_account, .. } = &meta.key {
            self.call_accounts.insert(peer_account.clone());
        }

        if let Some(old) = self.current.get(&meta.key) {
            let row_len = self.local_receipts.get(&meta.key).map_or_else(
                || {
                    encode_row(old, None, self.inventory_source_floors.contains(&meta.key))
                        .expect("metadata serializes")
                        .len()
                },
                |old| old.row_len,
            );
            self.index_bytes -= row_len + INDEX_FRAME;
        }
        if let Some(old) = self.local_receipts.remove(&meta.key) {
            self.receipt_bytes -= old.encoded_len;
        }
        if source_authenticated {
            self.inventory_source_floors.insert(meta.key.clone());
        }
        let row_len = encode_row(
            &meta,
            receipt.as_ref(),
            self.inventory_source_floors.contains(&meta.key),
        )
        .expect("local metadata serializes")
        .len();
        self.index_bytes += row_len + INDEX_FRAME;
        if let Some(receipt) = receipt {
            let encoded_len = serde_json::to_vec(&receipt)
                .expect("local receipt serializes")
                .len();
            self.receipt_bytes += encoded_len;
            self.local_receipts.insert(
                meta.key.clone(),
                RetainedPublicationReceipt {
                    receipt,
                    encoded_len,
                    row_len,
                },
            );
        }
        if matches!(
            meta.key,
            AccountDocumentKey::GroupOperation { .. }
                | AccountDocumentKey::GroupLegacyOperation { .. }
        ) {
            if let Some(old) = self.current.get(&meta.key) {
                if !old.tombstone {
                    self.operation_bytes -= u64::from(old.content_len);
                }
            } else {
                self.operation_keys += 1;
            }
            if !meta.tombstone {
                self.operation_bytes += u64::from(meta.content_len);
            }
        }
        let index = meta.key.domain() as usize;
        if let Some(old) = self.current.get(&meta.key) {
            let old_hash = metadata_hash(old);
            for (byte, part) in self.digest_xor[index].iter_mut().zip(old_hash) {
                *byte ^= part;
            }
            if !old.tombstone {
                self.live_bytes -= u64::from(old.content_len);
            }
        } else {
            self.counts[index] += 1;
        }
        let new_hash = metadata_hash(&meta);
        for (byte, part) in self.digest_xor[index].iter_mut().zip(new_hash) {
            *byte ^= part;
        }
        if !meta.tombstone {
            self.live_bytes += u64::from(meta.content_len);
        }
        self.incomplete.remove(&meta.key);
        self.current.insert(meta.key.clone(), meta);
    }
    fn remove_intrinsic_cache(&mut self, key: &AccountDocumentKey) {
        if let Some(entry) = self.intrinsic_cache.remove(key) {
            self.intrinsic_cache_bytes -= entry.charge;
        }
    }

    fn cache_inventory_reference(
        &mut self,
        meta: AccountDocumentMeta,
        reference: super::inventory::GroupInventoryReference,
        payload_len: usize,
    ) {
        // Decoded strings/collections plus their encoded representation, with
        // serialized metadata and a conservative fixed allocation allowance.
        let charge = payload_len
            .saturating_mul(2)
            .saturating_add(serde_json::to_vec(&meta).map_or(usize::MAX, |bytes| bytes.len()))
            .saturating_add(1024);
        self.cache_intrinsic(meta, IntrinsicBody::Inventory(Box::new(reference)), charge);
    }

    fn cache_intrinsic(&mut self, meta: AccountDocumentMeta, body: IntrinsicBody, charge: usize) {
        self.remove_intrinsic_cache(&meta.key);
        if charge > MAX_INTRINSIC_CACHE_BYTES {
            return;
        }
        while self.intrinsic_cache.len() >= MAX_INTRINSIC_CACHE_ENTRIES
            || self.intrinsic_cache_bytes.saturating_add(charge) > MAX_INTRINSIC_CACHE_BYTES
        {
            let Some(key) = self.intrinsic_cache.keys().next().cloned() else {
                break;
            };
            self.remove_intrinsic_cache(&key);
        }
        self.intrinsic_cache_bytes += charge;
        self.intrinsic_cache
            .insert(meta.key.clone(), IntrinsicCacheEntry { meta, body, charge });
    }

    pub(super) fn inventory_reference(
        &mut self,
        meta: &AccountDocumentMeta,
    ) -> Option<super::inventory::GroupInventoryReference> {
        self.read_inventory_reference(meta).ok().flatten()
    }

    pub(super) fn read_inventory_reference(
        &mut self,
        meta: &AccountDocumentMeta,
    ) -> Result<Option<super::inventory::GroupInventoryReference>, LogError> {
        // Always read and verify the durable blob before considering a memo.
        let document = match self.get(&meta.key) {
            Ok(Some(document)) if document.meta == *meta => document,
            other => {
                self.remove_intrinsic_cache(&meta.key);
                return other.map(|_| None);
            }
        };
        if let Some(entry) = self
            .intrinsic_cache
            .get(&meta.key)
            .filter(|entry| entry.meta == *meta)
            && let IntrinsicBody::Inventory(reference) = &entry.body
        {
            return Ok(Some(reference.as_ref().clone()));
        }
        self.remove_intrinsic_cache(&meta.key);
        #[cfg(test)]
        {
            self.inventory_body_validations += 1;
        }
        let Ok(reference) = serde_json::from_slice(document.payload()) else {
            return Ok(None);
        };
        if !super::inventory::valid_reference(meta, &reference) {
            return Ok(None);
        }
        self.cache_inventory_reference(meta.clone(), reference.clone(), document.payload().len());
        Ok(Some(reference))
    }

    pub(super) fn control_head(
        &mut self,
        meta: &AccountDocumentMeta,
        expected_account: &[u8; 32],
    ) -> Option<crate::node::account_group::wire::GroupControlHead> {
        let document = match self.get(&meta.key) {
            Ok(Some(document))
                if document.meta == *meta && meta.account_public == *expected_account =>
            {
                document
            }
            _ => {
                self.remove_intrinsic_cache(&meta.key);
                return None;
            }
        };
        if let Some(entry) = self
            .intrinsic_cache
            .get(&meta.key)
            .filter(|entry| entry.meta == *meta)
            && let IntrinsicBody::ControlHead(head) = &entry.body
        {
            return Some((**head).clone());
        }
        self.remove_intrinsic_cache(&meta.key);
        let head = crate::node::account_group::wire::GroupControlHead::decode(
            document.payload(),
            expected_account,
        )?;
        if !super::group_control::valid_head(meta, &head) {
            return None;
        }
        // Only signed intrinsic facts enter the memo. The caller attaches a
        // fresh private publication frontier to its owned clone after retrieval.
        debug_assert!(head.access.local_frontier.is_empty());
        let charge = head
            .allocation_charge()
            .saturating_add(
                serde_json::to_vec(meta).map_or(usize::MAX, |bytes| bytes.len().saturating_mul(2)),
            )
            .saturating_add(1024);
        self.cache_intrinsic(
            meta.clone(),
            IntrinsicBody::ControlHead(Box::new(head.clone())),
            charge,
        );
        Some(head)
    }

    #[cfg(test)]
    pub(in crate::node) fn body_read_count(&self) -> usize {
        self.body_reads.load(std::sync::atomic::Ordering::Relaxed)
    }

    #[cfg(test)]
    pub(super) fn buffered_document_bytes(&self) -> usize {
        self.buffered_bytes
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    #[cfg(feature = "fast-test-kdf")]
    pub(super) fn inventory_body_read_count(&self) -> usize {
        INVENTORY_BODY_READS.with(|reads| reads.get())
    }

    // The journal already authenticated the keys. The map stays private
    // until all derived indexes have been restored and no page is retained.
    fn verify_open_documents(&mut self) -> Result<(), LogError> {
        let current = std::mem::take(&mut self.current);
        let mut pending = current.values().filter(|meta| !meta.tombstone);
        let mut verified = HashSet::new();
        let mut archive_changed = false;
        let mut batch = Vec::with_capacity(PRESENCE_BATCH);
        let mut files = Vec::with_capacity(PRESENCE_BATCH);
        loop {
            batch.clear();
            files.clear();
            for meta in pending.by_ref() {
                let custody = matches!(meta.key, AccountDocumentKey::ChannelCustody { .. })
                    && meta.content_len != 0;
                let blob = (meta.content_hash, meta.content_len);
                if custody && verified.contains(&blob) {
                    continue;
                }
                if meta.content_len != 0 {
                    files.push(ConversationId::new(meta.content_hash));
                }
                batch.push((meta, custody, blob));
                if batch.len() == PRESENCE_BATCH {
                    break;
                }
            }
            if batch.is_empty() {
                break;
            }
            let page = self.media.unique_locators(&files);
            for &(meta, custody, blob) in &batch {
                // A prior row in this page may have verified the same custody bytes.
                if custody && verified.contains(&blob) {
                    continue;
                }
                let result = self.read_document(meta, page.as_ref());
                if matches!(meta.key, AccountDocumentKey::ConversationPersonal { .. }) {
                    // Personal history floors must fail closed on unreadable bytes.
                    let doc = result?;
                    if let Some(control) = super::personal::decode(meta, doc.payload()) {
                        archive_changed |= self.restore_personal_control(meta.clone(), control);
                    }
                } else if result.is_err() {
                    self.incomplete.insert(meta.key.clone());
                } else if custody && verified.len() < 256 {
                    verified.insert(blob);
                }
            }
        }
        self.current = current;
        if archive_changed {
            self.refresh_personal_archive_digest();
        }
        Ok(())
    }

    #[track_caller]
    pub(super) fn get(
        &self,
        key: &AccountDocumentKey,
    ) -> Result<Option<AccountDocument>, LogError> {
        self.get_with_locators(key, None)
    }

    /// Hints for one display row only. Each read below still selects the live
    /// key. A replacement with a different hash cannot use the old locator.
    pub(in crate::node) fn custody_locators(
        &self,
        observations: &[AccountDocumentMeta],
    ) -> Option<LocatorPage> {
        debug_assert!(observations.len() <= PRESENCE_BATCH);
        let files: Vec<_> = observations
            .iter()
            .filter(|meta| !meta.tombstone && meta.content_len != 0)
            .map(|meta| ConversationId::new(meta.content_hash))
            .collect();
        self.media.unique_locators(&files)
    }

    #[track_caller]
    pub(super) fn get_with_locators(
        &self,
        key: &AccountDocumentKey,
        page: Option<&LocatorPage>,
    ) -> Result<Option<AccountDocument>, LogError> {
        let Some(meta) = self.current.get(key).filter(|m| !m.tombstone) else {
            return Ok(None);
        };
        self.read_document(meta, page).map(Some)
    }

    #[track_caller]
    fn read_document(
        &self,
        meta: &AccountDocumentMeta,
        page: Option<&LocatorPage>,
    ) -> Result<AccountDocument, LogError> {
        let mut bytes = zeroize::Zeroizing::new(Vec::new());
        self.check_document_content(meta, page, Some(&mut bytes))?;
        #[cfg(test)]
        self.buffered_bytes
            .fetch_add(bytes.len(), std::sync::atomic::Ordering::Relaxed);
        Ok(AccountDocument {
            meta: meta.clone(),
            payload: std::mem::take(&mut *bytes),
        })
    }

    /// Both forms validate the entire selected blob, including the final EOF.
    /// Verification alone retains no payload across media chunks.
    #[track_caller]
    fn check_document_content(
        &self,
        meta: &AccountDocumentMeta,
        page: Option<&LocatorPage>,
        bytes: Option<&mut Vec<u8>>,
    ) -> Result<(), LogError> {
        struct Bounded<'a> {
            bytes: Option<&'a mut Vec<u8>>,
            remaining: usize,
            hash: Sha256,
        }
        impl std::io::Write for Bounded<'_> {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                self.remaining = self.remaining.checked_sub(bytes.len()).ok_or_else(|| {
                    std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        "oversized account document blob",
                    )
                })?;
                self.hash.update(bytes);
                if let Some(output) = &mut self.bytes {
                    output.extend_from_slice(bytes);
                }
                Ok(bytes.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let mut output = Bounded {
            bytes,
            remaining: meta.content_len as usize,
            hash: content_hasher(),
        };
        if meta.content_len != 0 {
            #[cfg(test)]
            self.body_reads
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            #[cfg(feature = "fast-test-kdf")]
            if matches!(meta.key, AccountDocumentKey::GroupInventory { .. }) {
                INVENTORY_BODY_READS.with(|reads| reads.set(reads.get() + 1));
            }
            self.media
                .copy_from_page(ConversationId::new(meta.content_hash), &mut output, page)
                .map_err(LogError::Io)?;
        }
        if output.remaining != 0 || <[u8; 32]>::from(output.hash.finalize()) != meta.content_hash {
            return Err(corrupt());
        }
        Ok(())
    }
    pub(super) fn put(
        &mut self,
        account: &Account,
        writer: String,
        key: AccountDocumentKey,
        payload: &[u8],
        expected: Option<&DocumentVersion>,
        removed: bool,
    ) -> Result<AccountDocumentMeta, NodeError> {
        self.put_with_local_draft(account, writer, key, payload, expected, removed, None)
    }
    pub(super) fn put_local_group_draft(
        &mut self,
        account: &Account,
        source: &PublicIdentity,
        key: AccountDocumentKey,
        payload: &[u8],
        expected: Option<&DocumentVersion>,
        lifetime: &super::super::account_group::MembershipLifetime,
    ) -> Result<AccountDocumentMeta, NodeError> {
        self.put_with_local_draft(
            account,
            source.user_id(),
            key,
            payload,
            expected,
            false,
            Some((source, lifetime)),
        )
    }
    #[allow(clippy::too_many_arguments)]
    fn put_with_local_draft(
        &mut self,
        account: &Account,
        writer: String,
        key: AccountDocumentKey,
        payload: &[u8],
        expected: Option<&DocumentVersion>,
        removed: bool,
        local_draft: Option<(
            &PublicIdentity,
            &super::super::account_group::MembershipLifetime,
        )>,
    ) -> Result<AccountDocumentMeta, NodeError> {
        if account.public().ed25519_pub != self.account
            || key.is_private_control()
            || !key.valid()
            || payload.len() > key.limit()
            || !hex(&writer, 32)
            || (removed && matches!(key, AccountDocumentKey::ReadReceipt { .. }))
        {
            return Err(invalid());
        }
        let old = self.current.get(&key);
        if old.map(AccountDocumentMeta::version).as_ref() != expected {
            return Err(NodeError::InvalidInput("account document changed".into()));
        }
        let revision = old
            .map_or(0, |m| m.revision)
            .checked_add(1)
            .ok_or_else(invalid)?
            .max(super::super::node::now_millis());
        let meta = AccountDocumentMeta::new(account, writer, key, revision, payload, removed);
        let receipt = if let Some((source, lifetime)) = local_draft {
            let AccountDocumentKey::Draft {
                conversation: DocumentConversation::Channel(channel),
            } = &meta.key
            else {
                return Err(invalid());
            };
            let group: [u8; 32] = hex::decode(channel)
                .ok()
                .and_then(|bytes| bytes.try_into().ok())
                .ok_or_else(invalid)?;
            let receipt = LocalPublicationReceipt {
                version: 2,
                account_public: self.account,
                source: source.clone(),
                group,
                revision: meta.revision,
                content_hash: meta.content_hash,
                frontier_hex: String::new(),
                draft_lifetime: Some(lifetime.clone()),
            };
            if !receipt.matches(&meta, source) {
                return Err(invalid());
            }
            Some(receipt)
        } else {
            None
        };
        self.merge_record(meta.clone(), payload, receipt)
            .map_err(NodeError::Log)?;
        Ok(meta)
    }
    pub(super) fn local_draft_lifetime(
        &self,
        meta: &AccountDocumentMeta,
        source: &PublicIdentity,
    ) -> Option<super::super::account_group::MembershipLifetime> {
        let receipt = &self.local_receipts.get(&meta.key)?.receipt;
        (receipt.version == 2 && receipt.matches(meta, source))
            .then(|| receipt.draft_lifetime.clone())
            .flatten()
    }
    pub(super) fn group_control_payload_fits(
        &self,
        key: &AccountDocumentKey,
        bytes: usize,
    ) -> bool {
        let old = self.current.get(key);
        (old.is_some()
            || self.counts[AccountDocumentDomain::GroupControl as usize]
                .saturating_sub(self.operation_keys)
                < MAX_GROUP_CONTROL_KEYS)
            && self
                .live_bytes
                .saturating_sub(
                    old.filter(|meta| !meta.tombstone)
                        .map_or(0, |meta| u64::from(meta.content_len)),
                )
                .saturating_add(bytes as u64)
                <= MAX_LIVE
    }
    pub(super) fn operation_payload_fits(&self, key: &AccountDocumentKey, bytes: usize) -> bool {
        let old = self
            .current
            .get(key)
            .filter(|meta| !meta.tombstone)
            .map_or(0, |meta| u64::from(meta.content_len));
        (self.current.contains_key(key) || self.operation_keys < MAX_GROUP_OPERATION_KEYS)
            && self
                .operation_bytes
                .saturating_sub(old)
                .saturating_add(bytes as u64)
                <= MAX_OPERATION_LIVE
            && self
                .live_bytes
                .saturating_sub(old)
                .saturating_add(bytes as u64)
                <= MAX_LIVE
    }
    pub(in crate::node) fn merge(
        &mut self,
        meta: AccountDocumentMeta,
        payload: &[u8],
    ) -> Result<bool, LogError> {
        self.merge_record(meta, payload, None)
    }
    /// A signed head (including a revocation) supersedes the legacy row.
    /// This scheduling check says nothing about live holder authority or bytes.
    pub(super) fn custody_migrated(&self, key: &AccountDocumentKey) -> bool {
        matches!(key, AccountDocumentKey::ChannelCustody { .. })
            && self.current.contains_key(key)
            && !self.incomplete.contains(key)
    }

    pub(super) fn has_readable_custody_payload(
        &self,
        key: &AccountDocumentKey,
        expected: &[u8],
    ) -> bool {
        matches!(key, AccountDocumentKey::ChannelCustody { .. })
            && !self.incomplete.contains(key)
            && self.get(key).is_ok_and(|document| {
                document.is_some_and(|document| document.payload() == expected)
            })
    }

    pub(super) fn merge_local_group_control(
        &mut self,
        meta: AccountDocumentMeta,
        payload: &[u8],
        frontier: Vec<EventId>,
    ) -> Result<bool, LogError> {
        let head =
            crate::node::account_group::wire::GroupControlHead::decode(payload, &self.account)
                .ok_or_else(corrupt)?;
        self.merge_local_publication(
            meta,
            payload,
            frontier,
            head.proof.public(),
            *head.group.as_bytes(),
            head.access.complete_frontier,
        )
    }
    pub(super) fn merge_local_group_inventory(
        &mut self,
        meta: AccountDocumentMeta,
        payload: &[u8],
        frontier: Vec<EventId>,
    ) -> Result<bool, LogError> {
        let (source, group, complete) =
            super::inventory::local_publication(payload, &self.account).ok_or_else(corrupt)?;
        self.merge_local_publication(meta, payload, frontier, source, *group.as_bytes(), complete)
    }
    fn merge_local_publication(
        &mut self,
        meta: AccountDocumentMeta,
        payload: &[u8],
        frontier: Vec<EventId>,
        source: PublicIdentity,
        group: [u8; 32],
        complete: bool,
    ) -> Result<bool, LogError> {
        let receipt = if complete {
            None
        } else {
            if frontier.is_empty() || frontier.len() > MAX_LOCAL_FRONTIER {
                return Err(corrupt());
            }
            let receipt = LocalPublicationReceipt {
                version: 1,
                draft_lifetime: None,
                account_public: self.account,
                source: source.clone(),
                group,
                revision: meta.revision,
                content_hash: meta.content_hash,
                frontier_hex: frontier.iter().map(EventId::to_hex).collect(),
            };
            if !receipt.matches(&meta, &source) || receipt.frontier().as_ref() != Some(&frontier) {
                return Err(corrupt());
            }
            Some(receipt)
        };
        self.merge_record(meta, payload, receipt)
    }
    pub(super) fn local_publication_frontier(
        &self,
        meta: &AccountDocumentMeta,
        source: &PublicIdentity,
    ) -> Option<Vec<EventId>> {
        let retained = self.local_receipts.get(&meta.key)?;
        retained
            .receipt
            .matches(meta, source)
            .then(|| retained.receipt.frontier())
            .flatten()
    }
    fn merge_record(
        &mut self,
        meta: AccountDocumentMeta,
        payload: &[u8],
        receipt: Option<LocalPublicationReceipt>,
    ) -> Result<bool, LogError> {
        self.validate(&meta)?;
        if matches!(meta.key, AccountDocumentKey::PrivateNote { .. })
            && !valid_note(payload, &meta.writer_device)
        {
            return Err(corrupt());
        }
        if matches!(meta.key, AccountDocumentKey::CallHistory { .. })
            && !meta.tombstone
            && !CallSummary::valid_payload(payload)
        {
            return Err(corrupt());
        }
        if matches!(meta.key, AccountDocumentKey::ConversationPersonal { .. })
            && self.current.get(&meta.key).is_some_and(|old| old != &meta)
        {
            return Err(corrupt());
        }
        if meta.key.is_private_control()
            && !match meta.key {
                AccountDocumentKey::ConversationPersonal { .. } => {
                    super::personal::decode(&meta, payload).is_some()
                }
                AccountDocumentKey::PublicProfile { .. } => {
                    super::public_profile::valid_payload(&meta, payload)
                }
                AccountDocumentKey::GroupActivity { .. } => {
                    super::group_activity::valid_payload(&meta, payload)
                }
                AccountDocumentKey::GroupLegacyOperation { .. } => {
                    crate::node::account_group::operations::legacy_wire::valid_payload(
                        &meta, payload,
                    )
                }
                AccountDocumentKey::GroupOperation { .. } => {
                    crate::node::account_group::operations::valid_payload(&meta, payload)
                }
                AccountDocumentKey::GroupControl { .. } => {
                    super::group_control::valid_payload(&meta, payload)
                }
                AccountDocumentKey::PhoneGateway { .. } | AccountDocumentKey::PhoneGrant { .. } => {
                    super::phone_gateways::valid_payload(&meta, payload)
                }
                AccountDocumentKey::DeviceInfo { .. } => {
                    super::device_info::valid_payload(&meta, payload)
                }
                AccountDocumentKey::DeviceHostname { .. } => {
                    super::device_hostname::valid_payload(&meta, payload)
                }
                AccountDocumentKey::GroupInventory { .. } => {
                    super::inventory::valid_payload(&meta, payload)
                }
                AccountDocumentKey::ChannelCustody { .. } => {
                    super::custody::valid_payload(&meta, payload)
                }
                AccountDocumentKey::RecallAgreement { .. } => {
                    crate::node::recall::policy::valid_fact(&meta, payload)
                }
                _ => super::controls::valid_payload(&meta, payload),
            }
        {
            return Err(corrupt());
        }
        if (!meta.tombstone
            && (payload.len() != meta.content_len as usize
                || content_hash(payload) != meta.content_hash))
            || (meta.tombstone && !payload.is_empty())
        {
            return Err(corrupt());
        }
        if let Some(old) = self
            .current
            .get(&meta.key)
            .filter(|old| old.order() >= meta.order())
        {
            // An ordinary import intentionally cannot carry a source's private
            // recovery receipt. The real source can reconstruct it from its
            // exact validated public view without changing the signed head.
            let recovering_local_receipt =
                old == &meta && receipt.is_some() && !self.local_receipts.contains_key(&meta.key);
            if !recovering_local_receipt {
                if old == &meta
                    && !meta.tombstone
                    && (self.incomplete.contains(&meta.key) || self.get(&meta.key).is_err())
                {
                    self.media
                        .store_bytes(
                            ConversationId::new(meta.content_hash),
                            "document.bin",
                            payload,
                        )
                        .map_err(LogError::Io)?;
                    self.incomplete.remove(&meta.key);
                    return Ok(true);
                }
                return Ok(false);
            }
        }
        let inventory = matches!(meta.key, AccountDocumentKey::GroupInventory { .. });
        let source_authenticated =
            inventory && !meta.tombstone && super::inventory::source_authenticated(payload);
        let old_floor = self.inventory_source_floors.contains(&meta.key);
        if inventory && !meta.tombstone && !source_authenticated {
            if old_floor {
                return Err(corrupt());
            }
            if self
                .current
                .get(&meta.key)
                .is_some_and(|old| !old.tombstone)
            {
                match self.get(&meta.key) {
                    Ok(Some(old)) if super::inventory::source_authenticated(old.payload()) => {
                        return Err(corrupt());
                    }
                    Err(_) => return Err(corrupt()),
                    _ => {}
                }
            }
        }
        let source_authenticated = old_floor || source_authenticated;
        let bytes = encode_row(&meta, receipt.as_ref(), source_authenticated)?;
        let old_receipt = self.local_receipts.get(&meta.key);
        let receipt_len = receipt
            .as_ref()
            .map(|receipt| serde_json::to_vec(receipt).map(|bytes| bytes.len()))
            .transpose()
            .map_err(|_| corrupt())?
            .unwrap_or(0);
        let old_row_len = self
            .current
            .get(&meta.key)
            .map(|old| {
                old_receipt.map_or_else(
                    || encode_row(old, None, old_floor).map(|bytes| bytes.len()),
                    |old| Ok(old.row_len),
                )
            })
            .transpose()?
            .unwrap_or(0);
        let index_bytes = self
            .index_bytes
            .saturating_sub(if self.current.contains_key(&meta.key) {
                old_row_len + INDEX_FRAME
            } else {
                0
            })
            .saturating_add(bytes.len() + INDEX_FRAME);
        let receipt_bytes = self
            .receipt_bytes
            .saturating_sub(old_receipt.map_or(0, |old| old.encoded_len))
            .saturating_add(receipt_len);
        let receipt_limit = MAX_LOCAL_RECEIPTS;
        #[cfg(test)]
        let receipt_limit = receipt_limit.min(self.receipt_limit);
        if bytes.len()
            > if receipt.is_some() {
                MAX_LOCAL_ROW
            } else {
                8192
            }
            || receipt_bytes > receipt_limit
            || index_bytes > MAX_COMPACT_INDEX
        {
            // Never orphan a retained incomplete head by evicting its receipt.
            return Err(corrupt());
        }
        if meta.content_len > 0 && !meta.tombstone {
            self.media
                .store_bytes(
                    ConversationId::new(meta.content_hash),
                    "document.bin",
                    payload,
                )
                .map_err(LogError::Io)?;
        }
        let old_hash = self
            .current
            .get(&meta.key)
            .filter(|m| !m.tombstone && m.content_len > 0)
            .map(|m| m.content_hash);
        let commit = (|| {
            if self.records >= self.current.len().saturating_mul(2).saturating_add(32)
                || self.journal_bytes + bytes.len() + INDEX_FRAME > 120 * 1024 * 1024
            {
                let rows: Result<Vec<_>, _> = self
                    .current
                    .values()
                    .map(|meta| {
                        encode_row(
                            meta,
                            self.local_receipts
                                .get(&meta.key)
                                .map(|retained| &retained.receipt),
                            self.inventory_source_floors.contains(&meta.key),
                        )
                    })
                    .collect();
                let rows = rows.map_err(|_| corrupt())?;
                self.file.rewrite(&rows)?;
                self.records = self.current.len();
                self.journal_bytes =
                    INDEX_HEADER + rows.iter().map(|r| r.len() + INDEX_FRAME).sum::<usize>();
            }
            self.file.append_durable(&bytes)
        })();
        if let Err(error) = commit {
            if !self
                .live()
                .contains(&ConversationId::new(meta.content_hash))
            {
                let _ = self.media.remove(ConversationId::new(meta.content_hash));
            }
            return Err(error);
        }
        self.remove_intrinsic_cache(&meta.key);
        self.journal_bytes += bytes.len() + INDEX_FRAME;
        self.records += 1;
        if let Some(control) = super::personal::decode(&meta, payload) {
            self.index_personal_control(meta.clone(), control);
        }
        if let AccountDocumentKey::GroupOperation { channel, .. }
        | AccountDocumentKey::GroupControl { channel, .. }
        | AccountDocumentKey::GroupLegacyOperation { channel, .. } = &meta.key
        {
            let conversation = DocumentConversation::Channel(channel.clone());
            let first = AccountDocumentKey::ConversationPersonal {
                conversation: conversation.clone(),
                action_id: String::new(),
            };
            if self
                .personal
                .range(first..)
                .next()
                .is_some_and(|(_, (_, c))| c.conversation == conversation)
            {
                self.personal_pending.insert(conversation);
            }
        }
        self.install_record(meta, receipt, source_authenticated);
        if let Some(old_hash) = old_hash
            && !self.live().contains(&ConversationId::new(old_hash))
        {
            let _ = self.media.remove(ConversationId::new(old_hash));
        }
        Ok(true)
    }
    fn validate(&self, meta: &AccountDocumentMeta) -> Result<(), LogError> {
        if !meta.valid(&self.account) {
            return Err(corrupt());
        }
        let presentation = matches!(
            meta.key,
            AccountDocumentKey::PublicProfile { .. } | AccountDocumentKey::GroupActivity { .. }
        );
        let seen = matches!(meta.key, AccountDocumentKey::ReadReceipt { .. });
        let custody = matches!(meta.key, AccountDocumentKey::ChannelCustody { .. });
        let reference = matches!(meta.key, AccountDocumentKey::GroupInventory { .. });
        let operation = matches!(
            meta.key,
            AccountDocumentKey::GroupOperation { .. }
                | AccountDocumentKey::GroupLegacyOperation { .. }
        );
        let group_control = matches!(
            meta.key,
            AccountDocumentKey::GroupControl { .. }
                | AccountDocumentKey::ConversationPersonal { .. }
        );
        let call = matches!(meta.key, AccountDocumentKey::CallHistory { .. });
        let note = matches!(meta.key, AccountDocumentKey::PrivateNote { .. });
        let count = if note || presentation || call {
            self.counts[meta.key.domain() as usize]
        } else if operation {
            self.operation_keys
        } else if group_control {
            self.counts[AccountDocumentDomain::GroupControl as usize]
                .saturating_sub(self.operation_keys)
        } else if reference {
            self.counts[AccountDocumentDomain::GroupInventory as usize]
        } else if custody {
            self.counts[AccountDocumentDomain::ChannelCustody as usize]
        } else if seen {
            self.counts[AccountDocumentDomain::ReadReceipt as usize]
        } else {
            self.counts.iter().sum::<usize>()
                - self.counts[AccountDocumentDomain::ReadReceipt as usize]
                - self.counts[AccountDocumentDomain::ChannelCustody as usize]
                - self.counts[AccountDocumentDomain::GroupInventory as usize]
                - self.counts[AccountDocumentDomain::GroupControl as usize]
                - self.counts[AccountDocumentDomain::PublicProfile as usize]
                - self.counts[AccountDocumentDomain::GroupActivity as usize]
                - self.counts[AccountDocumentDomain::PrivateNote as usize]
                - self.counts[AccountDocumentDomain::CallHistory as usize]
        };
        if !self.current.contains_key(&meta.key)
            && count
                >= if note {
                    MAX_NOTE_KEYS
                } else if presentation || call {
                    MAX_PRESENTATION_KEYS
                } else if operation {
                    MAX_GROUP_OPERATION_KEYS
                } else if group_control {
                    MAX_GROUP_CONTROL_KEYS
                } else if reference {
                    MAX_REFERENCE_KEYS
                } else if seen || custody {
                    MAX_MESSAGE_KEYS
                } else {
                    MAX_ORDINARY_KEYS
                }
        {
            return Err(corrupt());
        }
        let previous = self
            .current
            .get(&meta.key)
            .filter(|m| !m.tombstone)
            .map_or(0, |m| u64::from(m.content_len));
        let bytes = self.live_bytes - previous
            + if meta.tombstone {
                0
            } else {
                u64::from(meta.content_len)
            };
        if operation
            && self
                .operation_bytes
                .saturating_sub(previous)
                .saturating_add(if meta.tombstone {
                    0
                } else {
                    u64::from(meta.content_len)
                })
                > MAX_OPERATION_LIVE
        {
            return Err(corrupt());
        }
        if bytes > MAX_LIVE {
            return Err(corrupt());
        }
        Ok(())
    }
    fn live(&self) -> HashSet<ConversationId> {
        self.current
            .values()
            .filter(|m| !m.tombstone && m.content_len > 0)
            .map(|m| ConversationId::new(m.content_hash))
            .collect()
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn access_publication_reads_local_control_once_per_turn_and_rechecks_repair() {
        let dir = tempfile::tempdir().unwrap();
        let node = super::super::tests::node(&dir.path().join("node"), &Account::generate());
        let owner = super::super::tests::node(&dir.path().join("owner"), &Account::generate());
        let group =
            super::super::tests::group_inventory_legacy_fixture(&owner, &node, "Local control");
        node.publish_account_group_access_for(group);
        let key = AccountDocumentKey::GroupControl {
            channel: hex::encode(group.as_bytes()),
            source_device: node.user_id(),
        };
        let document = node
            .account_documents
            .lock()
            .unwrap()
            .get(&key)
            .unwrap()
            .unwrap();
        let blob = ConversationId::new(document.meta.content_hash);
        let check = |failed| {
            let before = node.account_documents.lock().unwrap().body_read_count();
            let turn = node.publish_account_group_access(&mut None);
            assert_eq!(turn.is_failed(), failed);
            assert!(!turn.is_pending());
            let store = node.account_documents.lock().unwrap();
            assert_eq!(store.meta(&key).as_ref(), Some(&document.meta));
            assert_eq!(store.body_read_count() - before, 1);
        };
        check(false);
        node.account_documents
            .lock()
            .unwrap()
            .remove_blob_for_test(document.meta.content_hash);
        check(true);
        let replace = |bytes: &[u8]| {
            let store = node.account_documents.lock().unwrap();
            store
                .media
                .store_bytes(blob, "document.bin", bytes)
                .unwrap();
        };
        replace(&vec![0; document.payload().len()]);
        check(true);
        node.account_documents
            .lock()
            .unwrap()
            .remove_blob_for_test(document.meta.content_hash);
        replace(document.payload());
        check(false);
    }

    #[test]
    fn control_memo_checks_durable_bytes_and_shares_inventory_budget() {
        use crate::node::account_group::wire::{GroupControlHead, control_head_body_validations};
        let dir = tempfile::tempdir().unwrap();
        let account = Account::generate();
        let public = account.public().ed25519_pub;
        let node = super::super::tests::node(&dir.path().join("node"), &account);
        let owner = super::super::tests::node(&dir.path().join("owner"), &Account::generate());
        let group =
            super::super::tests::group_inventory_legacy_fixture(&owner, &node, "Mixed memo");
        node.publish_account_group_access_for(group);
        let inventory = super::super::tests::group_inventory_source_document(&node, group);
        let reference: super::super::inventory::GroupInventoryReference =
            serde_json::from_slice(inventory.payload()).unwrap();
        let mut store = node.account_documents.lock().unwrap();
        let meta = store
            .group_control_rows(&hex::encode(group.as_bytes()))
            .into_iter()
            .find(|row| row.writer_device == node.user_id())
            .unwrap();
        let document = store.get(&meta.key).unwrap().unwrap();
        let head = store.control_head(&meta, &public).unwrap();
        let before = control_head_body_validations();
        assert!(store.control_head(&meta, &public).is_some());
        assert_eq!(control_head_body_validations(), before);
        assert!(store.control_head(&meta, &[0; 32]).is_none());
        assert!(!store.intrinsic_cache.contains_key(&meta.key));
        assert!(store.control_head(&meta, &public).is_some());
        store.remove_blob_for_test(meta.content_hash);
        assert!(store.control_head(&meta, &public).is_none());
        assert!(!store.intrinsic_cache.contains_key(&meta.key));
        let blob = ConversationId::new(meta.content_hash);
        store
            .media
            .store_bytes(blob, "document.bin", document.payload())
            .unwrap();
        assert!(store.control_head(&meta, &public).is_some());
        store.media.remove(blob).unwrap();
        store
            .media
            .store_bytes(blob, "document.bin", &vec![0; document.payload().len()])
            .unwrap();
        assert!(store.control_head(&meta, &public).is_none());
        assert!(!store.intrinsic_cache.contains_key(&meta.key));
        store.media.remove(blob).unwrap();
        store
            .media
            .store_bytes(blob, "document.bin", document.payload())
            .unwrap();
        assert!(store.control_head(&meta, &public).is_some());
        store.intrinsic_cache.clear();
        store.intrinsic_cache_bytes = 0;
        for i in 0..MAX_INTRINSIC_CACHE_ENTRIES + 2 {
            let mut row = meta.clone();
            if i % 2 == 0 {
                row.key = AccountDocumentKey::GroupControl {
                    channel: format!("{i:064x}"),
                    source_device: node.user_id(),
                };
                store.cache_intrinsic(
                    row,
                    IntrinsicBody::ControlHead(Box::new(head.clone())),
                    head.allocation_charge() + 1024,
                );
            } else {
                row.key = AccountDocumentKey::GroupInventory {
                    channel: format!("{i:064x}"),
                    source_device: node.user_id(),
                };
                store.cache_inventory_reference(row, reference.clone(), inventory.payload().len());
            }
        }
        assert_eq!(store.intrinsic_cache.len(), MAX_INTRINSIC_CACHE_ENTRIES);
        assert!(
            store
                .intrinsic_cache
                .values()
                .any(|entry| matches!(&entry.body, IntrinsicBody::ControlHead(_)))
        );
        assert!(
            store
                .intrinsic_cache
                .values()
                .any(|entry| matches!(&entry.body, IntrinsicBody::Inventory(_)))
        );
        assert!(store.intrinsic_cache_bytes <= MAX_INTRINSIC_CACHE_BYTES);
        // Force aggregate byte eviction with both types below the per-entry
        // limit. Count bound alone would permit all these entries.
        store.intrinsic_cache.clear();
        store.intrinsic_cache_bytes = 0;
        for i in 0..4 {
            let mut row = meta.clone();
            row.key = AccountDocumentKey::GroupControl {
                channel: format!("{i:064x}"),
                source_device: node.user_id(),
            };
            store.cache_intrinsic(
                row,
                IntrinsicBody::ControlHead(Box::new(head.clone())),
                MAX_INTRINSIC_CACHE_BYTES / 3,
            );
        }
        store.cache_inventory_reference(
            inventory.meta.clone(),
            reference,
            inventory.payload().len(),
        );
        assert!(store.intrinsic_cache.len() < 5);
        assert!(store.intrinsic_cache_bytes <= MAX_INTRINSIC_CACHE_BYTES);
        assert_eq!(
            store.intrinsic_cache_bytes,
            store
                .intrinsic_cache
                .values()
                .map(|entry| entry.charge)
                .sum::<usize>()
        );
        let mut expanded = head.clone();
        let original = expanded.allocation_charge();
        expanded.proof.name.reserve(8192);
        expanded.access.controls[0].ciphertext.reserve(8192);
        expanded
            .access
            .observation
            .sources
            .push(crate::node::account_group::wire::BoundSource {
                source: expanded.access.source.clone(),
                proof: expanded.proof.clone(),
            });
        assert!(expanded.allocation_charge() >= original + 16384);
        // Synthetic capacity tests admission only, without accepting this value
        // as a valid signed head or bypassing the real read/decoder path.
        expanded.access.controls[0]
            .ciphertext
            .reserve(MAX_INTRINSIC_CACHE_BYTES);
        let charge = expanded.allocation_charge() + 1024;
        assert!(charge > MAX_INTRINSIC_CACHE_BYTES);
        store.cache_intrinsic(
            meta.clone(),
            IntrinsicBody::ControlHead(Box::new(expanded)),
            charge,
        );
        assert!(!store.intrinsic_cache.contains_key(&meta.key));
        assert!(store.intrinsic_cache_bytes <= MAX_INTRINSIC_CACHE_BYTES);
        assert!(head.allocation_charge() >= std::mem::size_of::<GroupControlHead>());
        let mut access = head.access.clone();
        access.complete_frontier = false;
        let replacement =
            GroupControlHead::new(&node.identity, group, meta.revision + 1, head.proof, access);
        let payload = replacement.encode();
        let next = AccountDocumentMeta::new(
            &account,
            node.user_id(),
            meta.key.clone(),
            replacement.revision,
            &payload,
            false,
        );
        let frontier = vec![EventId::new([7; 32])];
        store
            .merge_local_group_control(next.clone(), &payload, frontier.clone())
            .unwrap();
        assert!(!store.intrinsic_cache.contains_key(&meta.key));
        assert!(store.control_head(&meta, &public).is_none());
        assert!(
            store
                .control_head(&next, &public)
                .unwrap()
                .access
                .local_frontier
                .is_empty()
        );
        drop(store);
        assert_eq!(
            node.group_control_heads(group)
                .into_iter()
                .find(|head| head.proof.public() == node.identity.public())
                .unwrap()
                .access
                .local_frontier,
            frontier
        );
        let mut store = node.account_documents.lock().unwrap();
        store.local_receipts.remove(&meta.key);
        drop(store);
        assert!(
            node.group_control_heads(group)
                .into_iter()
                .find(|head| head.proof.public() == node.identity.public())
                .unwrap()
                .access
                .local_frontier
                .is_empty()
        );
        let mut store = node.account_documents.lock().unwrap();
        let tombstone = AccountDocumentMeta::new(
            &account,
            node.user_id(),
            meta.key.clone(),
            replacement.revision + 1,
            &[],
            true,
        );
        // Group-control removal is a signed unavailable head, never an empty
        // tombstone. Rejected writes must retain the accepted head and memo.
        assert!(store.merge(tombstone, &[]).is_err());
        assert_eq!(store.meta(&meta.key).as_ref(), Some(&next));
        assert!(store.control_head(&next, &public).is_some());
        assert!(store.intrinsic_cache.contains_key(&meta.key));
    }

    #[test]
    fn operation_repair_checks_every_chunk_without_buffering_the_old_head() {
        let dir = tempfile::tempdir().unwrap();
        let account = Account::generate();
        let mut store =
            AccountDocumentStore::open(dir.path(), "pw", &account.public().ed25519_pub).unwrap();
        // Store-level fixture. The real ordinary and legacy publishers exercise
        // signed frames separately. Include several chunks and a short tail.
        let payload = vec![17; 400 * 1024 + 13];
        let meta = AccountDocumentMeta::new(
            &account,
            "00".repeat(16),
            AccountDocumentKey::GroupOperation {
                channel: "01".repeat(32),
                source_device: "00".repeat(16),
            },
            1,
            &payload,
            false,
        );
        let blob = ConversationId::new(meta.content_hash);
        store.current.insert(meta.key.clone(), meta.clone());
        store
            .media
            .store_bytes(blob, "document.bin", &payload)
            .unwrap();
        let projection = [3; 32];
        store.remember_operation_publication(meta.clone(), projection);
        let matches = |store: &mut AccountDocumentStore| {
            store.operation_head_matches(Some(&meta), projection, Some(meta.content_hash), |_| {
                panic!("the verified head already has an exact projection")
            })
        };
        store.expire_operation_publications_for_test();
        let before = store.body_read_count();
        assert!(matches(&mut store));
        assert!(matches(&mut store));
        assert_eq!(store.body_read_count() - before, 1);
        assert_eq!(store.buffered_document_bytes(), 0);
        assert_eq!(store.get(&meta.key).unwrap().unwrap().payload(), payload);
        assert_eq!(store.buffered_document_bytes(), payload.len());

        let mut wrong = payload.clone();
        *wrong.last_mut().unwrap() ^= 1;
        let larger = vec![17; payload.len() + 1];
        for replacement in [&wrong[..], &payload[..payload.len() - 1], &larger[..]] {
            store.media.remove(blob).unwrap();
            store
                .media
                .store_bytes(blob, "document.bin", replacement)
                .unwrap();
            store.expire_operation_publications_for_test();
            let before = store.body_read_count();
            assert!(!matches(&mut store));
            assert!(
                !matches(&mut store),
                "failure cannot renew a repair deadline"
            );
            assert_eq!(store.body_read_count() - before, 2, "one read per repair");
        }
        store.media.remove(blob).unwrap();
        store
            .media
            .store_bytes(blob, "document.bin", &payload)
            .unwrap();
        assert!(matches(&mut store));
        assert_eq!(store.buffered_document_bytes(), payload.len());
    }

    #[test]
    fn operation_publication_eviction_expiry_and_reopen_restore_normal_work() {
        let dir = tempfile::tempdir().unwrap();
        let account = Account::generate();
        let mut store =
            AccountDocumentStore::open(dir.path(), "pw", &account.public().ed25519_pub).unwrap();
        let make = |n| {
            AccountDocumentMeta::new(
                &account,
                "00".repeat(16),
                AccountDocumentKey::GroupOperation {
                    channel: format!("{n:064x}"),
                    source_device: "00".repeat(16),
                },
                1,
                b"metadata-only qualification",
                false,
            )
        };
        let first = make(0);
        store.remember_operation_publication(first.clone(), [1; 32]);
        store.qualify_operation_publication(&first, Some([3; 32]));
        let deadline = store.operation_publications[&first.key].repair_at;
        assert!(store.operation_publication_input_unchanged(
            Some(&first),
            [3; 32],
            Some(first.content_hash)
        ));
        assert!(!store.operation_publication_input_unchanged(
            Some(&first),
            [4; 32],
            Some(first.content_hash)
        ));
        assert!(store.operation_publication_unchanged(
            Some(&first),
            [1; 32],
            Some(first.content_hash)
        ));
        assert_eq!(
            store.operation_publications[&first.key].repair_at, deadline,
            "hits cannot renew the repair deadline"
        );
        assert!(!store.operation_publication_unchanged(
            Some(&first),
            [2; 32],
            Some(first.content_hash)
        ));
        let mut changed = first.clone();
        changed.revision += 1;
        assert!(!store.operation_publication_unchanged(
            Some(&changed),
            [1; 32],
            Some(first.content_hash)
        ));
        assert!(!store.operation_publication_input_unchanged(
            Some(&changed),
            [3; 32],
            Some(first.content_hash)
        ));
        assert!(!store.operation_publication_input_unchanged(Some(&first), [3; 32], None));
        assert!(!store.operation_publication_unchanged(Some(&first), [1; 32], None));
        store.remember_operation_publication(first.clone(), [1; 32]);
        store.qualify_operation_publication(&first, Some([3; 32]));
        for n in 1..=MAX_OPERATION_PUBLICATIONS {
            store.remember_operation_publication(make(n), [1; 32]);
        }
        assert!(
            !store.operation_publication_unchanged(Some(&first), [1; 32], Some(first.content_hash)),
            "eviction must require normal publication work"
        );
        assert!(!store.operation_publication_input_unchanged(
            Some(&first),
            [3; 32],
            Some(first.content_hash)
        ));
        assert_eq!(
            store.operation_publications.len(),
            MAX_OPERATION_PUBLICATIONS
        );
        let last = make(MAX_OPERATION_PUBLICATIONS);
        store.qualify_operation_publication(&last, Some([3; 32]));
        store.expire_operation_publications_for_test();
        assert!(!store.operation_publication_input_unchanged(
            Some(&last),
            [3; 32],
            Some(last.content_hash)
        ));
        assert!(!store.operation_publication_unchanged(
            Some(&last),
            [1; 32],
            Some(last.content_hash)
        ));
        drop(store);
        let mut reopened =
            AccountDocumentStore::open(dir.path(), "pw", &account.public().ed25519_pub).unwrap();
        assert!(!reopened.operation_publication_input_unchanged(
            Some(&last),
            [3; 32],
            Some(last.content_hash)
        ));
        assert!(!reopened.operation_publication_unchanged(
            Some(&last),
            [1; 32],
            Some(last.content_hash)
        ));
    }

    #[test]
    fn inventory_cache_bounds_replacement_and_oversized_entries() {
        let dir = tempfile::tempdir().unwrap();
        let account = Account::generate();
        let node = super::super::tests::node(&dir.path().join("node"), &account);
        let owner = super::super::tests::node(&dir.path().join("owner"), &Account::generate());
        let group =
            super::super::tests::group_inventory_legacy_fixture(&owner, &node, "Cache bounds");
        let document = super::super::tests::group_inventory_source_document(&node, group);
        let key = document.meta.key.clone();
        let reference: super::super::inventory::GroupInventoryReference =
            serde_json::from_slice(document.payload()).unwrap();
        let mut store =
            AccountDocumentStore::open(dir.path(), "pw", &account.public().ed25519_pub).unwrap();
        store
            .merge(document.meta.clone(), document.payload())
            .unwrap();
        assert!(store.inventory_reference(&document.meta).is_some());
        assert!(store.inventory_reference(&document.meta).is_some());
        assert_eq!(store.inventory_body_validations, 1);
        let newer = AccountDocumentMeta::new(
            &account,
            node.user_id(),
            key.clone(),
            document.meta.revision + 1,
            document.payload(),
            false,
        );
        store.merge(newer.clone(), document.payload()).unwrap();
        assert!(store.intrinsic_cache.is_empty());
        assert!(store.inventory_reference(&newer).is_some());
        assert_eq!(store.inventory_body_validations, 2);
        assert!(
            store.inventory_reference(&document.meta).is_none(),
            "stale row metadata cannot use a current cached body"
        );
        store.intrinsic_cache.clear();
        store.intrinsic_cache_bytes = 0;
        for i in 0..MAX_INTRINSIC_CACHE_ENTRIES + 1 {
            let mut meta = document.meta.clone();
            meta.key = AccountDocumentKey::GroupInventory {
                channel: format!("{i:064x}"),
                source_device: node.user_id(),
            };
            store.cache_inventory_reference(meta, reference.clone(), document.payload().len());
        }
        assert_eq!(store.intrinsic_cache.len(), MAX_INTRINSIC_CACHE_ENTRIES);
        assert!(store.intrinsic_cache_bytes <= MAX_INTRINSIC_CACHE_BYTES);
        store.intrinsic_cache.clear();
        store.intrinsic_cache_bytes = 0;
        // Three individually cacheable entries cannot exceed the aggregate budget.
        for i in 0..3 {
            let mut meta = document.meta.clone();
            meta.key = AccountDocumentKey::GroupInventory {
                channel: format!("{i:064x}"),
                source_device: node.user_id(),
            };
            store.cache_inventory_reference(meta, reference.clone(), MAX_INTRINSIC_CACHE_BYTES / 5);
        }
        assert_eq!(store.intrinsic_cache.len(), 2);
        assert!(store.intrinsic_cache_bytes <= MAX_INTRINSIC_CACHE_BYTES);
        let mut replacement = document.meta.clone();
        store.cache_inventory_reference(replacement.clone(), reference.clone(), 10);
        replacement.revision += 1;
        replacement.content_hash = [9; 32];
        store.cache_inventory_reference(replacement.clone(), reference.clone(), 20);
        assert_eq!(store.intrinsic_cache.get(&key).unwrap().meta, replacement);
        assert_eq!(
            store.intrinsic_cache_bytes,
            store
                .intrinsic_cache
                .values()
                .map(|entry| entry.charge)
                .sum::<usize>()
        );
        store.cache_inventory_reference(replacement, reference, MAX_INTRINSIC_CACHE_BYTES);
        assert!(!store.intrinsic_cache.contains_key(&key));
        assert_eq!(
            store.intrinsic_cache_bytes,
            store
                .intrinsic_cache
                .values()
                .map(|entry| entry.charge)
                .sum::<usize>()
        );
    }

    #[test]
    fn legacy_child_rows_are_negotiated_before_digest_paging_and_share_operation_quota() {
        let dir = tempfile::tempdir().unwrap();
        let account = Account::generate();
        let node = super::super::tests::node(&dir.path().join("node"), &account);
        let writer = node.user_id();
        let mut store =
            AccountDocumentStore::open(dir.path(), "pw", &account.public().ed25519_pub).unwrap();
        let control = AccountDocumentKey::GroupControl {
            channel: "a".repeat(64),
            source_device: writer.clone(),
        };
        let ordinary = AccountDocumentKey::GroupOperation {
            channel: "a".repeat(64),
            source_device: writer.clone(),
        };
        let group = ConversationId::new([0xaa; 32]);
        let genesis = crate::eventlog::Event::new(
            &node.identity,
            group,
            1,
            vec![],
            1,
            1,
            crate::eventlog::EventKind::MembershipChange,
            crate::channel::ChannelMeta {
                name: "Negotiated document fixture".into(),
                members: vec![node.identity.public()],
                epoch: 0,
                owner: writer.clone(),
            }
            .encode(),
        );
        node.log.lock().unwrap().append(genesis).unwrap();
        node.process_channel(group);
        super::super::tests::settle_group_metadata(&node, group);
        node.publish_account_group_access(&mut None);
        let document = node.account_document(&control).unwrap().unwrap();
        store
            .merge(document.meta.clone(), document.payload())
            .unwrap();
        let payload = crate::node::account_group::operations::wire::OperationFrame::new(
            &node,
            ConversationId::new([0xaa; 32]),
            1,
            crate::node::account_group::operations::wire::OperationProjection::default(),
        )
        .encode();
        store
            .merge(
                AccountDocumentMeta::new(
                    &account,
                    writer.clone(),
                    ordinary.clone(),
                    1,
                    &payload,
                    false,
                ),
                &payload,
            )
            .unwrap();
        let before = store.digest_scope(AccountDocumentDomain::GroupControl, true);
        let legacy = AccountDocumentKey::GroupLegacyOperation {
            channel: "a".repeat(64),
            source_device: writer.clone(),
        };
        store
            .merge(
                AccountDocumentMeta::new(&account, writer.clone(), legacy.clone(), 1, &[], true),
                &[],
            )
            .unwrap();
        assert_eq!(
            store.operation_keys, 2,
            "ordinary and child projections share their existing key quota"
        );
        assert_eq!(
            store.digest_scope(AccountDocumentDomain::GroupControl, true),
            before,
            "an old operation peer must compare only its negotiated scope"
        );
        assert_ne!(
            store.digest_operation_scope(AccountDocumentDomain::GroupControl, true, true),
            before
        );
        assert_eq!(
            store
                .list_scope(AccountDocumentDomain::GroupControl, None, 64, true)
                .len(),
            2
        );
        assert!(
            store
                .list_operation_scope(
                    AccountDocumentDomain::GroupControl,
                    Some(&ordinary),
                    1,
                    true,
                    false
                )
                .is_empty()
        );
        let page = store.list_operation_scope(
            AccountDocumentDomain::GroupControl,
            Some(&ordinary),
            1,
            true,
            true,
        );
        assert_eq!(page.len(), 1);
        assert_eq!(page[0].key, legacy);
        assert!(
            store
                .list_operation_scope(
                    AccountDocumentDomain::GroupControl,
                    Some(&legacy),
                    1,
                    true,
                    true
                )
                .is_empty()
        );
        store.operation_keys = MAX_GROUP_OPERATION_KEYS;
        let blocked = AccountDocumentKey::GroupLegacyOperation {
            channel: "b".repeat(64),
            source_device: writer.clone(),
        };
        assert!(
            store
                .merge(
                    AccountDocumentMeta::new(&account, writer, blocked, 1, &[], true),
                    &[]
                )
                .is_err()
        );
    }
    fn historical_appended_domain_digest(meta: &AccountDocumentMeta) -> [u8; 32] {
        let mut hash = Sha256::new();
        hash.update(b"mesh-talk-account-document-index-v1");
        // Both pre-merge implementations independently appended their domain at8.
        hash.update([8]);
        hash.update(metadata_hash(meta));
        hash.update(1u64.to_be_bytes());
        hash.finalize().into()
    }
    #[test]
    fn device_hostname_digest_preserves_exact_premerge_byte_eight() {
        let dir = tempfile::tempdir().unwrap();
        let node = super::super::tests::node(dir.path(), &Account::generate());
        node.set_device_hostname(Some("private host")).unwrap();
        let store = node.account_documents.lock().unwrap();
        let meta = store
            .meta(&AccountDocumentKey::DeviceHostname {
                device_id: node.user_id(),
            })
            .unwrap();
        assert_eq!(AccountDocumentDomain::DeviceHostname as usize, 8);
        assert_eq!(
            store.digest(AccountDocumentDomain::DeviceHostname),
            historical_appended_domain_digest(&meta)
        );
    }
    #[tokio::test]
    async fn group_control_digest_preserves_exact_premerge_byte_eight_at_new_index() {
        let dir = tempfile::tempdir().unwrap();
        let node = super::super::tests::node(dir.path(), &Account::generate());
        let group = node
            .create_channel("digest compatibility", vec![])
            .await
            .unwrap();
        node.publish_account_group_access_for(group);
        let store = node.account_documents.lock().unwrap();
        let meta = store
            .meta(&AccountDocumentKey::GroupControl {
                channel: hex::encode(group.as_bytes()),
                source_device: node.user_id(),
            })
            .unwrap();
        assert_eq!(AccountDocumentDomain::GroupControl as usize, 9);
        let expected = historical_appended_domain_digest(&meta);
        assert_eq!(store.digest(AccountDocumentDomain::GroupControl), expected);
        assert_eq!(
            store.digest_scope(AccountDocumentDomain::GroupControl, false),
            expected
        );
    }

    #[test]
    fn indexed_document_open_batches_locators_and_rechecks_live_bytes() {
        use crate::identity::device::DeviceIdentity;
        use crate::node::media_store::PRESENCE_READS;
        use crate::storage::profile::{ProfileStorageLease, context::ProfileStorage};
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let account = Account::generate();
        let profile = ProfileStorage::open_participant(
            ProfileStorageLease::acquire(root).unwrap(),
            &DeviceIdentity::generate().public(),
            &account.public(),
            &root.join("events.log"),
            &root.join("sent.log"),
            "pw",
        )
        .unwrap();
        profile.complete_participant("pw", None).unwrap();
        let open = || {
            AccountDocumentStore::open_profile(
                profile.clone(),
                root,
                "pw",
                &account.public().ed25519_pub,
            )
            .unwrap()
        };
        let mut store = open();
        let mut rows = Vec::new();
        for i in 0..65 {
            let payload = format!("draft {i}");
            let meta = AccountDocumentMeta::new(
                &account,
                "a".repeat(32),
                AccountDocumentKey::Draft {
                    conversation: DocumentConversation::Account(format!("{i:032x}")),
                },
                1,
                payload.as_bytes(),
                false,
            );
            assert!(store.merge(meta.clone(), payload.as_bytes()).unwrap());
            rows.push(meta);
        }
        drop(store);
        PRESENCE_READS.set(0);
        let store = open();
        assert_eq!(PRESENCE_READS.get(), 3);
        assert_eq!(store.body_read_count(), 65);
        assert!(store.incomplete.is_empty());
        let meta = &rows[1];
        let path = store
            .media
            .path(ConversationId::new(meta.content_hash))
            .unwrap();
        std::fs::write(&path, b"damaged").unwrap();
        assert!(store.get(&meta.key).is_err());
        drop(store);
        let mut store = open();
        assert_eq!(store.incomplete.len(), 1);
        assert!(store.incomplete.contains(&meta.key));
        store.merge(meta.clone(), b"draft 1").unwrap();
        drop(store);
        let store = open();
        assert!(store.incomplete.is_empty());
        assert_eq!(store.get(&meta.key).unwrap().unwrap().payload(), b"draft 1");
    }

    #[test]
    fn personal_reopen_reads_once_and_preserves_the_archive_cut() {
        let dir = tempfile::tempdir().unwrap();
        let account = Account::generate();
        let node = super::super::tests::node(dir.path(), &account);
        for peer in ["a", "b", "c"] {
            node.delete_account_contact_if(
                &account.account_id(),
                &peer.repeat(32),
                true,
                |commit| commit(),
            )
            .unwrap();
        }
        let store = node.account_documents.lock().unwrap();
        let digest = store.personal_archive_digest;
        let count = store
            .current
            .values()
            .filter(|meta| !meta.tombstone && meta.content_len > 0)
            .count();
        assert_ne!(digest, [0; 32]);
        let personal = store.personal.len();
        assert!(personal >= 3);
        let path = store
            .media
            .path(ConversationId::new(
                store.personal.values().next().unwrap().0.content_hash,
            ))
            .unwrap();
        drop(store);
        drop(node);
        let open = || AccountDocumentStore::open(dir.path(), "pw", &account.public().ed25519_pub);
        let store = open().unwrap();
        assert_eq!(store.body_read_count(), count);
        assert_eq!(store.personal.len(), personal);
        assert_eq!(store.personal_archive_digest, digest);
        drop(store);
        std::fs::remove_file(path).unwrap();
        assert!(open().is_err());
    }

    #[test]
    fn account_document_index_reopen_counts_physical_encrypted_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let account = Account::generate();
        let path = dir
            .path()
            .join(format!("account-documents-{}.log", account.account_id()));
        let open =
            || AccountDocumentStore::open(dir.path(), "pw", &account.public().ed25519_pub).unwrap();
        let check = |store: &AccountDocumentStore| {
            assert_eq!(
                store.journal_bytes as u64,
                std::fs::metadata(&path).unwrap().len(),
                "index budget must count physical encrypted bytes after reopen or compaction"
            );
        };
        let mut store = open();
        check(&store);
        drop(store);
        store = open();
        check(&store);
        for revision in 1..=4 {
            if revision == 4 {
                store.compact_next_for_test();
            }
            let payload = format!("draft revision {revision}");
            let meta = AccountDocumentMeta::new(
                &account,
                "a".repeat(32),
                AccountDocumentKey::Draft {
                    conversation: DocumentConversation::Account("b".repeat(32)),
                },
                revision,
                payload.as_bytes(),
                false,
            );
            assert!(store.merge(meta, payload.as_bytes()).unwrap());
            check(&store);
            drop(store);
            store = open();
            check(&store);
        }
    }

    #[test]
    fn ordinary_index_rows_remain_exact_raw_metadata_json() {
        let account = Account::generate();
        let meta = AccountDocumentMeta::new(
            &account,
            "a".repeat(32),
            AccountDocumentKey::Draft {
                conversation: DocumentConversation::Account("b".repeat(32)),
            },
            1,
            b"private draft",
            false,
        );
        let raw = serde_json::to_vec(&meta).unwrap();
        assert!(encode_row(&meta, None, false).unwrap() == raw);
        let row: LocalIndexRow = serde_json::from_slice(&raw).unwrap();
        assert!(row.meta == meta && row.receipt.is_none());
        // Match the storage owner's actual bincode/encrypted frame shape.
        assert_eq!(
            bincode::serialized_size(&raw).unwrap() as usize + 4 + 12 + 16,
            raw.len() + INDEX_FRAME
        );
    }
    #[test]
    fn local_publication_frontier_accepts_exact_limit_and_rejects_empty_or_larger_replacements() {
        use crate::node::account_group::wire::GroupControlHead;
        let dir = tempfile::tempdir().unwrap();
        let account = Account::generate();
        let node = super::super::tests::node(&dir.path().join("source"), &account);
        let source = node.identity.public();
        let group = ConversationId::new([23; 32]);
        let genesis = crate::eventlog::Event::new(
            &node.identity,
            group,
            1,
            vec![],
            1,
            1,
            crate::eventlog::EventKind::MembershipChange,
            crate::channel::ChannelMeta {
                name: "Local publication index boundary".into(),
                members: vec![source.clone()],
                epoch: 0,
                owner: source.user_id(),
            }
            .encode(),
        );
        node.log.lock().unwrap().append_durable(genesis).unwrap();
        node.process_channel(group);
        super::super::tests::settle_group_metadata(&node, group);
        node.publish_account_group_access_for(group);
        let mut head = node
            .group_control_heads(group)
            .into_iter()
            .find(|head| head.proof.public() == source)
            .unwrap();
        // A conservative partial publication retains the authentic role and
        // bounded public anchors. Only its private receipt exercises the limit.
        head.access.complete_frontier = false;
        let key = AccountDocumentKey::GroupControl {
            channel: hex::encode(group.as_bytes()),
            source_device: source.user_id(),
        };
        let publication = |revision| {
            let signed = GroupControlHead::new(
                &node.identity,
                group,
                revision,
                head.proof.clone(),
                head.access.clone(),
            );
            let payload = signed.encode();
            let meta = AccountDocumentMeta::new(
                &account,
                source.user_id(),
                key.clone(),
                revision,
                &payload,
                false,
            );
            assert!(super::super::group_control::valid_payload(&meta, &payload));
            (meta, payload)
        };
        // Local receipt IDs are storage-boundary input, not imported public
        // events or additional authority. They remain distinct and sorted.
        let frontier: Vec<_> = (1..=MAX_LOCAL_FRONTIER)
            .map(|index| {
                let mut bytes = [0; 32];
                bytes[..8].copy_from_slice(&(index as u64).to_be_bytes());
                EventId::new(bytes)
            })
            .collect();
        let (meta, payload) = publication(1);
        let mut store =
            AccountDocumentStore::open(dir.path(), "pw", &account.public().ed25519_pub).unwrap();
        assert!(
            store
                .merge_local_group_control(meta.clone(), &payload, frontier.clone())
                .unwrap()
        );
        assert_eq!(
            store.local_publication_frontier(&meta, &source).as_ref(),
            Some(&frontier)
        );
        drop(store);
        let mut store =
            AccountDocumentStore::open(dir.path(), "pw", &account.public().ed25519_pub).unwrap();
        assert_eq!(
            store.local_publication_frontier(&meta, &source).as_ref(),
            Some(&frontier)
        );
        let mut over_limit = frontier.clone();
        let mut last = [0; 32];
        last[..8].copy_from_slice(&((MAX_LOCAL_FRONTIER + 1) as u64).to_be_bytes());
        over_limit.push(EventId::new(last));
        for (index, invalid) in [Vec::new(), over_limit].into_iter().enumerate() {
            let (replacement, payload) = publication(2 + index as u64);
            assert!(
                store
                    .merge_local_group_control(replacement, &payload, invalid)
                    .is_err()
            );
            assert_eq!(store.meta(&key).as_ref(), Some(&meta));
            assert_eq!(
                store.local_publication_frontier(&meta, &source).as_ref(),
                Some(&frontier)
            );
        }
    }

    #[test]
    fn publication_receipts_bind_exact_metadata_and_reject_invalid_frontiers() {
        let account = Account::generate();
        let device = DeviceIdentity::generate().public();
        let meta = AccountDocumentMeta::new(
            &account,
            device.user_id(),
            AccountDocumentKey::GroupControl {
                channel: hex::encode([1; 32]),
                source_device: device.user_id(),
            },
            9,
            b"signed head placeholder for local record scope",
            false,
        );
        let receipt = LocalPublicationReceipt {
            version: 1,
            draft_lifetime: None,
            account_public: meta.account_public,
            source: device.clone(),
            group: [1; 32],
            revision: meta.revision,
            content_hash: meta.content_hash,
            frontier_hex: hex::encode([2; 32]),
        };
        assert!(receipt.matches(&meta, &device));
        assert_eq!(receipt.frontier().unwrap(), vec![EventId::new([2; 32])]);
        for field in 0..6 {
            let mut wrong = receipt.clone();
            match field {
                0 => wrong.account_public[0] ^= 1,
                1 => wrong.source.x25519_pub[0] ^= 1,
                2 => wrong.group[0] ^= 1,
                3 => wrong.revision += 1,
                4 => wrong.content_hash[0] ^= 1,
                _ => wrong.version += 1,
            }
            assert!(!wrong.matches(&meta, &device));
        }
        for frontier in [
            String::new(),
            "00".into(),
            hex::encode([2; 32]).repeat(2),
            "00".repeat((MAX_LOCAL_FRONTIER + 1) * 32),
        ] {
            let mut wrong = receipt.clone();
            wrong.frontier_hex = frontier;
            assert!(wrong.frontier().is_none());
        }
        let ordinary = encode_row(&meta, None, false).unwrap();
        let augmented = encode_row(&meta, Some(&receipt), false).unwrap();
        assert!(augmented.len() > ordinary.len());
        let parsed: LocalIndexRow = serde_json::from_slice(&augmented).unwrap();
        assert!(parsed.meta == meta && parsed.receipt.is_some());
    }
    #[test]
    fn group_control_quota_is_separate_and_existing_heads_can_advance_at_capacity() {
        let dir = tempfile::tempdir().unwrap();
        let account = Account::generate();
        let mut store =
            AccountDocumentStore::open(dir.path(), "pw", &account.public().ed25519_pub).unwrap();
        let writer = "a".repeat(32);
        let key = AccountDocumentKey::GroupControl {
            channel: "1".repeat(64),
            source_device: writer.clone(),
        };
        let meta = AccountDocumentMeta::new(&account, writer.clone(), key.clone(), 1, &[], false);
        store.counts[AccountDocumentDomain::Draft as usize] = MAX_ORDINARY_KEYS;
        store.counts[AccountDocumentDomain::ReadReceipt as usize] = MAX_MESSAGE_KEYS;
        store.counts[AccountDocumentDomain::ChannelCustody as usize] = MAX_MESSAGE_KEYS;
        store.counts[AccountDocumentDomain::GroupInventory as usize] = MAX_REFERENCE_KEYS;
        assert!(store.validate(&meta).is_ok());
        store.counts[AccountDocumentDomain::GroupControl as usize] = MAX_GROUP_CONTROL_KEYS;
        assert!(store.validate(&meta).is_err());
        store.counts[AccountDocumentDomain::GroupControl as usize] -= 1;
        store.install(meta);
        let updated = AccountDocumentMeta::new(&account, writer, key, 2, &[], false);
        assert!(
            store.validate(&updated).is_ok(),
            "a head revision must not allocate a new document key"
        );
    }
    #[test]
    fn group_inventory_quota_is_independent_and_bounded() {
        let dir = tempfile::tempdir().unwrap();
        let account = Account::generate();
        let mut store =
            AccountDocumentStore::open(dir.path(), "pw", &account.public().ed25519_pub).unwrap();
        let writer = "a".repeat(32);
        let key = AccountDocumentKey::GroupInventory {
            channel: "1".repeat(64),
            source_device: writer.clone(),
        };
        let meta = AccountDocumentMeta::new(&account, writer, key, 1, &[], true);
        store.counts[AccountDocumentDomain::Draft as usize] = MAX_ORDINARY_KEYS;
        store.counts[AccountDocumentDomain::ReadReceipt as usize] = MAX_MESSAGE_KEYS;
        store.counts[AccountDocumentDomain::ChannelCustody as usize] = MAX_MESSAGE_KEYS;
        store.counts[AccountDocumentDomain::GroupControl as usize] = MAX_GROUP_CONTROL_KEYS;
        assert!(
            store.validate(&meta).is_ok(),
            "other domains must not exhaust reference quota"
        );
        store.counts[AccountDocumentDomain::GroupInventory as usize] = MAX_REFERENCE_KEYS;
        assert!(store.validate(&meta).is_err());
        assert_eq!(
            MAX_OWNED_BLOBS,
            MAX_ORDINARY_KEYS
                + MAX_MESSAGE_KEYS
                + MAX_REFERENCE_KEYS
                + MAX_GROUP_CONTROL_KEYS
                + MAX_GROUP_OPERATION_KEYS
                + MAX_NOTE_KEYS
                + 3 * MAX_PRESENTATION_KEYS
        );
    }

    #[test]
    fn channel_custody_quota_is_independent_and_blob_scan_accepts_legal_history() {
        let dir = tempfile::tempdir().unwrap();
        let account = Account::generate();
        let mut store =
            AccountDocumentStore::open(dir.path(), "pw", &account.public().ed25519_pub).unwrap();
        let key = AccountDocumentKey::ChannelCustody {
            channel: "1".repeat(64),
            event: "2".repeat(64),
            holder: "3".repeat(32),
        };
        let meta = AccountDocumentMeta::new(&account, "a".repeat(32), key, 1, &[], true);
        store.counts[AccountDocumentDomain::Draft as usize] = MAX_ORDINARY_KEYS;
        store.counts[AccountDocumentDomain::ReadReceipt as usize] = MAX_MESSAGE_KEYS;
        assert!(
            store.validate(&meta).is_ok(),
            "other domains cannot exhaust custody capacity"
        );
        store.counts[AccountDocumentDomain::ChannelCustody as usize] = MAX_MESSAGE_KEYS;
        assert!(
            store.validate(&meta).is_err(),
            "custody must retain its own finite cap"
        );
        drop(store);
        let media = dir
            .path()
            .join(format!("account-document-blobs-{}", account.account_id()))
            .join("media");
        // Legal histories can exceed the former arbitrary 8192-directory-entry
        // limit. Magic-prefixed orphans avoid triggering unrelated plaintext migration.
        for index in 0..8193 {
            std::fs::write(media.join(format!("{index:064x}.bin")), b"MTMEDIA1").unwrap();
        }
        assert!(
            AccountDocumentStore::open(dir.path(), "pw", &account.public().ed25519_pub).is_ok()
        );
    }

    #[test]
    fn recovery_ranges_preserve_cursors_gaps_and_incomplete_digests() {
        use AccountDocumentDomain as Domain;
        use AccountDocumentKey as Key;
        let dir = tempfile::tempdir().unwrap();
        let account = Account::generate();
        let mut store =
            AccountDocumentStore::open(dir.path(), "pw", &account.public().ed25519_pub).unwrap();
        let peer = "a".repeat(32);
        let group = "c".repeat(64);
        let keys = [
            Key::Draft {
                conversation: DocumentConversation::Channel(group.clone()),
            },
            Key::ReadReceipt {
                conversation: DocumentConversation::Account(peer.clone()),
                message_id: "m1".into(),
            },
            Key::ReadReceipt {
                conversation: DocumentConversation::Channel(group.clone()),
                message_id: "m2".into(),
            },
            Key::CustomizationPack {
                pack_id: "pack-1".into(),
            },
            Key::AvatarOverride {
                target: DocumentConversation::Channel(group.clone()),
            },
            Key::DmReaction {
                peer_account: peer.clone(),
                target: "d".repeat(64),
                actor_account: peer.clone(),
                emoji: "x".into(),
            },
            Key::ChannelCustody {
                channel: group.clone(),
                event: "e".repeat(64),
                holder: peer.clone(),
            },
            Key::GroupInventory {
                channel: group.clone(),
                source_device: peer.clone(),
            },
            Key::GroupInventory {
                channel: "d".repeat(64),
                source_device: peer.clone(),
            },
            Key::DeviceHostname {
                device_id: peer.clone(),
            },
            Key::GroupControl {
                channel: group.clone(),
                source_device: peer.clone(),
            },
            Key::PublicProfile {
                account: peer.clone(),
                source_device: peer.clone(),
            },
            Key::GroupActivity {
                channel: group.clone(),
                source_device: peer.clone(),
            },
            Key::GroupLegacyOperation {
                channel: group,
                source_device: peer.clone(),
            },
            Key::PhoneGrant { device_id: peer },
        ];
        let payload = |key: &Key| -> &'static [u8] {
            match key {
                Key::Draft { .. } => b"draft",
                Key::AvatarOverride { .. } => b"avatar",
                _ => &[],
            }
        };
        for key in &keys {
            store.install(AccountDocumentMeta::new(
                &account,
                "a".repeat(32),
                key.clone(),
                1,
                payload(key),
                key.domain() == Domain::CustomizationPack,
            ));
        }
        for domain in [
            Domain::Draft,
            Domain::ReadReceipt,
            Domain::CustomizationPack,
            Domain::AvatarOverride,
            Domain::GroupInventory,
            Domain::PublicProfile,
            Domain::DeviceHostname,
            Domain::GroupControl,
        ] {
            for after in std::iter::once(None).chain(keys.iter().map(Some)) {
                let expected: Vec<_> = store
                    .current
                    .values()
                    .filter(|m| m.key.domain() == domain && after.is_none_or(|key| &m.key > key))
                    .cloned()
                    .collect();
                assert_eq!(store.list(domain, after, 64), expected);
            }
        }
        let inventory: Vec<_> = store.inventory_rows().cloned().collect();
        assert_eq!(inventory.len(), 2);
        assert_eq!(
            store
                .current
                .range(exchange_bounds(Domain::GroupInventory, None))
                .count(),
            2
        );
        assert_eq!(inventory, store.list(Domain::GroupInventory, None, 64));
        let first = store.list(Domain::ReadReceipt, None, 1);
        assert_eq!(first[0].key, keys[1]);
        let last = store.list(Domain::ReadReceipt, Some(&first[0].key), 1);
        assert_eq!(last[0].key, keys[2]);
        assert!(
            store
                .list(Domain::ReadReceipt, Some(&last[0].key), 1)
                .is_empty()
        );
        // Only signed metadata was installed. Let the real open path discover
        // both missing blobs on opposite sides of the receipt and pack ranges.
        let draft = store.digest(Domain::Draft);
        let avatar = store.digest(Domain::AvatarOverride);
        let receipts = store.digest(Domain::ReadReceipt);
        let packs = store.digest(Domain::CustomizationPack);
        for digest in [draft, avatar, receipts, packs] {
            assert_ne!(digest, [0; 32]);
        }
        store.verify_open_documents().unwrap();
        assert_eq!(store.incomplete.len(), 2);
        assert_eq!(store.digest(Domain::Draft), [0; 32]);
        assert_eq!(store.digest(Domain::AvatarOverride), [0; 32]);
        assert_eq!(store.digest(Domain::ReadReceipt), receipts);
        assert_eq!(store.digest(Domain::CustomizationPack), packs);

        let repair = |store: &mut AccountDocumentStore, key: &Key| {
            let meta = store.current[key].clone();
            assert!(store.merge(meta, payload(key)).unwrap());
        };
        repair(&mut store, &keys[0]);
        assert_eq!(store.digest(Domain::Draft), draft);
        assert_eq!(store.digest(Domain::AvatarOverride), [0; 32]);
        repair(&mut store, &keys[4]);
        assert_eq!(store.digest(Domain::AvatarOverride), avatar);
        assert!(store.incomplete.is_empty());
    }

    #[test]
    fn ordinary_and_seen_metadata_caps_are_independent_and_never_evict_rows() {
        let dir = tempfile::tempdir().unwrap();
        let account = Account::generate();
        let mut store =
            AccountDocumentStore::open(dir.path(), "pw", &account.public().ed25519_pub).unwrap();
        for i in 0..4096 {
            let key = AccountDocumentKey::Draft {
                conversation: DocumentConversation::Account(format!("{i:032x}")),
            };
            store.install(AccountDocumentMeta::new(
                &account,
                "a".repeat(32),
                key,
                1,
                &[],
                true,
            ));
        }
        let new = AccountDocumentKey::Draft {
            conversation: DocumentConversation::Account("f".repeat(32)),
        };
        assert!(
            store
                .put(&account, "a".repeat(32), new, b"x", None, false)
                .is_err()
        );
        for i in 0..65536 {
            let key = AccountDocumentKey::ReadReceipt {
                conversation: DocumentConversation::Account("f".repeat(32)),
                message_id: format!("message-{i}"),
            };
            store.install(AccountDocumentMeta::new(
                &account,
                "a".repeat(32),
                key,
                1,
                &[],
                false,
            ));
        }
        let key = AccountDocumentKey::ReadReceipt {
            conversation: DocumentConversation::Account("f".repeat(32)),
            message_id: "another".into(),
        };
        assert!(
            store
                .put(&account, "a".repeat(32), key, &[], None, false)
                .is_err()
        );
        assert_eq!(store.current.len(), 4096 + 65536);
        // Count candidates before scope filtering, including empty domains.
        let range = |domain| store.current.range(exchange_bounds(domain, None));
        assert_eq!(range(AccountDocumentDomain::Draft).count(), 4096);
        assert_eq!(range(AccountDocumentDomain::ReadReceipt).count(), 65536);
        assert_eq!(range(AccountDocumentDomain::CustomizationPack).count(), 0);
        assert_eq!(range(AccountDocumentDomain::AvatarOverride).count(), 0);
        assert_eq!(range(AccountDocumentDomain::GroupInventory).count(), 0);
        assert_eq!(store.inventory_rows().count(), 0);
        let first = store.list(AccountDocumentDomain::ReadReceipt, None, 1);
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].key.domain(), AccountDocumentDomain::ReadReceipt);
    }
    #[test]
    fn payload_and_aggregate_live_asset_budget_reject_without_overwriting() {
        let dir = tempfile::tempdir().unwrap();
        let account = Account::generate();
        let mut store =
            AccountDocumentStore::open(dir.path(), "pw", &account.public().ed25519_pub).unwrap();
        let mut payload = vec![3; 12 * 1024 * 1024];
        let first = store
            .put(
                &account,
                "a".repeat(32),
                AccountDocumentKey::CustomizationPack {
                    pack_id: "pack-0".into(),
                },
                &payload,
                None,
                false,
            )
            .unwrap();
        // The budget counts logical bytes per live key, including shared blobs.
        // Seed valid signed rows referencing the real maximum-size blob instead
        // of encrypting another 108 MiB just to establish the admission boundary.
        for i in 1..10 {
            let mut meta = first.clone();
            meta.key = AccountDocumentKey::CustomizationPack {
                pack_id: format!("pack-{i}"),
            };
            meta.signature = account.sign(&meta.message()).to_vec();
            store.validate(&meta).unwrap();
            store.install(meta);
        }
        assert_eq!(store.live_bytes, 120 * 1024 * 1024);
        let tail = AccountDocumentMeta::new(
            &account,
            "a".repeat(32),
            AccountDocumentKey::CustomizationPack {
                pack_id: "pack-tail".into(),
            },
            1,
            &vec![4; 8 * 1024 * 1024],
            false,
        );
        store.validate(&tail).unwrap();
        store.install(tail);
        assert_eq!(store.live_bytes, MAX_LIVE);
        let one_byte_over = AccountDocumentMeta::new(
            &account,
            "a".repeat(32),
            AccountDocumentKey::CustomizationPack {
                pack_id: "one-byte-over".into(),
            },
            1,
            b"x",
            false,
        );
        assert!(store.validate(&one_byte_over).is_err());
        let before_rows = store.current.clone();
        let before = store.digest(AccountDocumentDomain::CustomizationPack);
        let key = AccountDocumentKey::CustomizationPack {
            pack_id: "overflow".into(),
        };
        assert!(
            store
                .put(&account, "a".repeat(32), key.clone(), &payload, None, false)
                .is_err()
        );
        assert!(store.meta(&key).is_none());
        assert_eq!(store.current, before_rows);
        assert_eq!(store.live_bytes, MAX_LIVE);
        assert_eq!(
            store.digest(AccountDocumentDomain::CustomizationPack),
            before
        );
        payload.push(0);
        assert!(
            store
                .put(&account, "a".repeat(32), key, &payload, None, false)
                .is_err()
        );
        assert!(
            store
                .put(
                    &account,
                    "a".repeat(32),
                    AccountDocumentKey::AvatarOverride {
                        target: DocumentConversation::Account("a".repeat(32))
                    },
                    &vec![0; 1024 * 1024 + 1],
                    None,
                    false
                )
                .is_err()
        );
        assert_eq!(store.current, before_rows);
        assert_eq!(store.live_bytes, MAX_LIVE);
        assert_eq!(
            store.digest(AccountDocumentDomain::CustomizationPack),
            before
        );
        let retained = store.get(&first.key).unwrap().unwrap();
        assert!(
            retained.payload.as_slice() == &payload[..payload.len() - 1],
            "failed admissions must preserve the persisted maximum-size payload"
        );
    }
    #[test]
    fn startup_cleans_only_document_orphans_and_managed_partial_files() {
        let dir = tempfile::tempdir().unwrap();
        let account = Account::generate();
        let store =
            AccountDocumentStore::open(dir.path(), "pw", &account.public().ed25519_pub).unwrap();
        let hash = [7; 32];
        store
            .media
            .store_bytes(ConversationId::new(hash), "document.bin", b"unpublished")
            .unwrap();
        let own = dir
            .path()
            .join(format!("account-document-blobs-{}", account.account_id()))
            .join("media");
        let partial = own.join(format!("{}.bin.part", "a".repeat(64)));
        std::fs::write(&partial, b"interrupted ciphertext").unwrap();
        let unrelated = dir.path().join("unrelated-media");
        std::fs::write(&unrelated, b"preserve").unwrap();
        drop(store);
        let store =
            AccountDocumentStore::open(dir.path(), "pw", &account.public().ed25519_pub).unwrap();
        assert!(store.media.path(ConversationId::new(hash)).is_none());
        assert!(!partial.exists());
        assert_eq!(std::fs::read(unrelated).unwrap(), b"preserve");
    }
}
