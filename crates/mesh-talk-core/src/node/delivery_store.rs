//! Encrypted delivery transaction journal and immutable outbox metadata.

mod file_card_codec;
mod group_file;
mod retained_requests;
pub use retained_requests::REQUEST_RETRY_WINDOW_DAYS;
#[cfg(test)]
use retained_requests::REQUEST_RETRY_WINDOW_MS;
pub(crate) use retained_requests::RequestRecord;
use retained_requests::RetainedRequests;
mod group_invitation;
mod group_legacy_leave;
mod group_message;
mod group_message_action;
mod group_owner_control;
mod group_self_control;
pub(in crate::node) use group_file::GroupFileWitness;

use super::account_group::operations::journal::OperationReference;
use super::dm_envelope::DmEnvelope;
use super::dm_ratchet::{DmRatchet, PreparedRatchet};
use super::receive_waits::ReceiveWaits;
use super::received_log::{ReceivedEntry, ReceivedLog};
use super::sentlog::SentEntry;
#[cfg(test)]
use super::sentlog::SentLog;
use crate::eventlog::LogError;
use crate::eventlog::event::{ConversationId, Event, EventId, EventKind};
use crate::eventlog::persist::PersistentEventLog;
use crate::identity::device::PublicIdentity;
use crate::storage::record_log::EncryptedRecordLog;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashSet, VecDeque};
use std::io::Read;
use std::path::{Path, PathBuf};

/// The delivery journal installs only these durable projections. Standalone
/// encrypted-log fixtures and profile-backed runtime stores share this write
/// boundary; neither exposes a historical collection through it.
pub(crate) trait DeliverySentProjection {
    fn record_durable(&mut self, entry: &SentEntry) -> Result<(), LogError>;
}
pub(crate) trait DeliveryReceivedProjection {
    fn record_durable(&mut self, entry: &ReceivedEntry) -> Result<(), LogError>;
    fn record_manifest(
        &mut self,
        entry: &ReceivedEntry,
        _original: Option<&Event>,
        _metadata: Option<&super::reception_effects::ReceptionMetadata>,
    ) -> Result<(), LogError> {
        self.record_durable(entry)
    }
    fn record_manifest_scopes(
        &mut self,
        entry: &ReceivedEntry,
        original: Option<&Event>,
        scopes: &[&Event],
    ) -> Result<(), LogError> {
        let _ = scopes;
        self.record_manifest(entry, original, None)
    }
    fn record_incoming(
        &mut self,
        original: &Event,
        entry: &ReceivedEntry,
        owner: Option<(&PublicIdentity, &str)>,
        received_at: u64,
    ) -> Result<(), LogError>;
}
#[cfg(test)]
impl DeliverySentProjection for SentLog {
    fn record_durable(&mut self, entry: &SentEntry) -> Result<(), LogError> {
        SentLog::record_durable(self, entry)
    }
}
impl DeliverySentProjection for super::sent_store::SentStore {
    fn record_durable(&mut self, entry: &SentEntry) -> Result<(), LogError> {
        Self::record_durable(self, entry)
    }
}
impl DeliveryReceivedProjection for ReceivedLog {
    fn record_durable(&mut self, entry: &ReceivedEntry) -> Result<(), LogError> {
        ReceivedLog::record_durable(self, entry)
    }
    fn record_incoming(
        &mut self,
        _: &Event,
        entry: &ReceivedEntry,
        _: Option<(&PublicIdentity, &str)>,
        _: u64,
    ) -> Result<(), LogError> {
        self.record_durable(entry)
    }
}
impl DeliveryReceivedProjection for super::received_store::ReceivedStore {
    fn record_durable(&mut self, entry: &ReceivedEntry) -> Result<(), LogError> {
        Self::record_durable(self, entry)
    }
    fn record_manifest(
        &mut self,
        entry: &ReceivedEntry,
        original: Option<&Event>,
        metadata: Option<&super::reception_effects::ReceptionMetadata>,
    ) -> Result<(), LogError> {
        self.record_file_with_reception(entry, original, metadata)
    }
    fn record_manifest_scopes(
        &mut self,
        entry: &ReceivedEntry,
        original: Option<&Event>,
        scopes: &[&Event],
    ) -> Result<(), LogError> {
        self.record_file_with_scopes(entry, original, None, scopes)
    }
    fn record_incoming(
        &mut self,
        original: &Event,
        entry: &ReceivedEntry,
        owner: Option<(&PublicIdentity, &str)>,
        received_at: u64,
    ) -> Result<(), LogError> {
        let (device, account) =
            owner.ok_or_else(|| invalid("incoming transcript requires bound delivery owner"))?;
        let metadata = super::reception_effects::ReceptionMetadata::for_incoming(
            original,
            entry,
            device,
            account,
            received_at,
        );
        self.record_durable_with_reception(entry, &metadata)
    }
}
pub(crate) type GroupOperationCompletion<'a> =
    dyn FnMut(&OperationReference, &[Event]) -> Result<(), LogError> + 'a;

const JOURNAL_MAGIC: &[u8; 6] = b"MTDTX1";
const OUTBOX_MAGIC: &[u8; 6] = b"MTDOB1";
const HEADER_BYTES: u64 = 22;
const FRAME_OVERHEAD: u64 = 32; // length + nonce + AES-GCM tag

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeliveryStatus {
    Awaiting,
    Delivered,
}

/// Ciphertext plus the immutable, full destination binding. A legacy public SDK
/// recipient may have no account proof; such a destination cannot issue receipts.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct DeliveryDestination {
    pub(crate) device: PublicIdentity,
    pub(crate) account: Option<String>,
    pub(crate) event: Event,
    pub(crate) receipt_eligible: bool,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct OutgoingDelivery {
    pub(crate) logical_id: EventId,
    pub(crate) sender_account: String,
    pub(crate) recipient_account: Option<String>,
    pub(crate) conversation: ConversationId,
    pub(crate) wall_clock: u64,
    pub(crate) destinations: Vec<DeliveryDestination>,
}

impl OutgoingDelivery {
    fn extends(&self, previous: &Self) -> bool {
        self.logical_id == previous.logical_id
            && self.conversation == previous.conversation
            && self.wall_clock == previous.wall_clock
            && self.sender_account == previous.sender_account
            && self.recipient_account == previous.recipient_account
            && self.destinations.len() == previous.destinations.len() + 1
            && self.destinations.starts_with(&previous.destinations)
            && self
                .destinations
                .last()
                .is_some_and(|d| d.receipt_eligible && d.account == self.recipient_account)
    }

    fn belongs_to(&self, own: &PublicIdentity, account: &str) -> bool {
        self.sender_account == account
            && self
                .destinations
                .iter()
                .all(|d| d.event.author.ed25519_pub() == &own.ed25519_pub)
    }

    fn has_transport_work(&self) -> bool {
        !self.destinations.is_empty()
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ReceiptDelivery {
    pub(crate) logical_id: EventId,
    pub(crate) original_event_id: EventId,
    pub(crate) conversation: ConversationId,
    pub(crate) wall_clock: u64,
    pub(crate) destination: DeliveryDestination,
}

impl ReceiptDelivery {
    fn belongs_to(&self, own: &PublicIdentity) -> bool {
        self.destination.event.author.ed25519_pub() == &own.ed25519_pub
            && self.destination.event.conversation_id
                == super::delivery_receipt::delivery_conversation_id(own, &self.destination.device)
    }
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct ControlBinding {
    pub device: PublicIdentity,
    pub account: Option<String>,
}

/// Process-local publication of receipt authorization reconstructed from the
/// delivery owner. Callers hold the Node's index mutex for reads and mutations;
/// the revision and bindings therefore become visible together. Map mutation
/// stays behind this interface so cancellation and recovery cannot omit it.
pub(in crate::node) struct DeliveryControlIndex {
    bindings: std::collections::HashMap<EventId, ControlBinding>,
    revision: u64,
    // A new receipt can only grant access in its own device-pair scope.
    // Retirements, replacements and overflow conservatively fence all views.
    view_floor: u64,
    view_revisions: std::collections::HashMap<ConversationId, u64>,
}
impl DeliveryControlIndex {
    pub(in crate::node) fn new(
        bindings: std::collections::HashMap<EventId, ControlBinding>,
    ) -> Self {
        Self {
            bindings,
            revision: 0,
            view_floor: 0,
            view_revisions: Default::default(),
        }
    }
    pub(in crate::node) fn get(&self, id: &EventId) -> Option<&ControlBinding> {
        self.bindings.get(id)
    }
    pub(in crate::node) fn revision(&self) -> u64 {
        self.revision
    }
    const VIEW_SCOPES: usize = 32;

    pub(in crate::node) fn view_revision(&self, scope: &ConversationId) -> u64 {
        self.view_revisions
            .get(scope)
            .copied()
            .unwrap_or(self.view_floor)
    }

    fn invalidate_views(&mut self) {
        self.view_floor = self.revision;
        self.view_revisions.clear();
    }

    pub(in crate::node) fn insert(
        &mut self,
        own: &PublicIdentity,
        id: EventId,
        binding: ControlBinding,
    ) {
        if self.bindings.get(&id) == Some(&binding) {
            return;
        }
        let scope = super::delivery_receipt::delivery_conversation_id(own, &binding.device);
        self.revision = self.revision.wrapping_add(1);
        if self.bindings.insert(id, binding).is_some()
            || (self.view_revisions.len() == Self::VIEW_SCOPES
                && !self.view_revisions.contains_key(&scope))
        {
            self.invalidate_views();
        } else {
            self.view_revisions.insert(scope, self.revision);
        }
    }
    pub(in crate::node) fn replace(
        &mut self,
        bindings: std::collections::HashMap<EventId, ControlBinding>,
    ) {
        if self.bindings != bindings {
            self.bindings = bindings;
            self.revision = self.revision.wrapping_add(1);
            self.invalidate_views();
        }
    }
}

#[cfg(test)]
mod control_index_tests {
    use super::*;

    #[test]
    fn new_receipts_only_invalidate_their_pair_until_rebind_or_overflow() {
        use crate::identity::device::DeviceIdentity;
        let own = DeviceIdentity::generate().public();
        let unrelated = ConversationId::new([0; 32]);
        let mut index = DeliveryControlIndex::new(Default::default());
        let make_binding = || ControlBinding {
            device: DeviceIdentity::generate().public(),
            account: None,
        };
        let mut scopes = Vec::new();
        for i in 0..DeliveryControlIndex::VIEW_SCOPES {
            let id = EventId::new([i as u8; 32]);
            let binding = make_binding();
            let scope =
                super::super::delivery_receipt::delivery_conversation_id(&own, &binding.device);
            let before = index.revision();
            index.insert(&own, id, binding.clone());
            index.insert(&own, id, binding);
            assert_eq!(index.revision(), before + 1);
            assert_eq!(index.view_revision(&unrelated), 0);
            scopes.push((scope, index.revision()));
        }
        for (scope, revision) in &scopes {
            assert_eq!(index.view_revision(scope), *revision);
        }
        let id = EventId::new([255; 32]);
        index.insert(&own, id, make_binding());
        assert!(index.view_revisions.is_empty());
        let floor = index.revision();
        assert_eq!(index.view_revision(&unrelated), floor);
        for (scope, _) in &scopes {
            assert_eq!(index.view_revision(scope), floor);
        }
        index.insert(&own, id, make_binding());
        assert_eq!(index.view_revision(&unrelated), floor + 1);
    }

    #[test]
    fn equal_replacement_is_quiet_while_retirement_and_aba_invalidate() {
        let id = EventId::new([7; 32]);
        let binding = ControlBinding {
            device: crate::identity::device::DeviceIdentity::generate().public(),
            account: Some("account".into()),
        };
        let rows = std::collections::HashMap::from([(id, binding.clone())]);
        let mut index = DeliveryControlIndex::new(rows.clone());
        let initial = index.revision();
        index.replace(rows);
        assert_eq!(
            index.revision(),
            initial,
            "unchanged authority is not a new generation"
        );
        index.replace(Default::default());
        assert_ne!(
            index.revision(),
            initial,
            "retirement must revoke old selections"
        );
        let retired = index.revision();
        index.insert(
            &crate::identity::device::DeviceIdentity::generate().public(),
            id,
            binding,
        );
        assert_ne!(
            index.revision(),
            retired,
            "restoration must invalidate the empty selection"
        );
        let restored = index.revision();
        index.replace(Default::default());
        assert_ne!(index.revision(), restored);
        let empty = index.revision();
        index.replace(Default::default());
        assert_eq!(index.revision(), empty);
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct CompletedDelivery {
    #[serde(skip)]
    pub(crate) timing: Option<DeliveryTiming>,
    #[serde(skip)]
    pub(crate) additional: Vec<DeliveryTiming>,
    pub(crate) logical_id: EventId,
    pub(crate) conversation: ConversationId,
    pub(crate) wall_clock: u64,
    pub(crate) recipient_account: Option<String>,
    pub(crate) remaining: Vec<DeliveryReference>,
}

/// Only unfinished transport work survives delivery confirmation. Ciphertext
/// remains in the immutable event log, not duplicated in completed statuses.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct DeliveryReference {
    pub(crate) device: PublicIdentity,
    pub(crate) account: Option<String>,
    pub(crate) event_id: EventId,
    pub(crate) receipt_eligible: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeliveryTiming {
    pub confirmed_at: u64,
    pub receipt_received_at: u64,
}

impl From<&OutgoingDelivery> for CompletedDelivery {
    fn from(message: &OutgoingDelivery) -> Self {
        Self {
            timing: None,
            additional: Vec::new(),
            logical_id: message.logical_id,
            conversation: message.conversation,
            wall_clock: message.wall_clock,
            recipient_account: message.recipient_account.clone(),
            remaining: message
                .destinations
                .iter()
                .map(|d| DeliveryReference {
                    device: d.device.clone(),
                    account: d.account.clone(),
                    event_id: d.event.id,
                    receipt_eligible: d.receipt_eligible,
                })
                .collect(),
        }
    }
}

/// Bounded immutable chunk work and retained fanout scopes, without file keys.
#[derive(Clone, PartialEq, Eq, Serialize)]
pub(crate) struct FileCard {
    pub(crate) id: EventId,
    pub(crate) conversation: ConversationId,
    pub(crate) wall_clock: u64,
    pub(crate) file_conversation: ConversationId,
    pub(crate) final_chunk: Option<EventId>,
    pub(crate) chunk_count: u32,
    pub(crate) transfer_mode: crate::file::TransferMode,
    pub(crate) destinations: Vec<FileDestination>,
    pub(crate) completion_binding: Option<FileCompletionBinding>,
}

impl FileCard {
    pub(crate) fn incoming(
        original: &Event,
        received: &ReceivedEntry,
        manifest: &crate::file::AnyManifest,
        binding: FileCompletionBinding,
    ) -> Self {
        Self {
            id: original.id,
            conversation: received.conversation,
            wall_clock: received.wall_clock,
            file_conversation: manifest.file_conv(),
            chunk_count: manifest.chunk_count(),
            transfer_mode: manifest.transfer_mode(),
            final_chunk: None,
            destinations: vec![],
            completion_binding: Some(binding),
        }
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct FileCompletionBinding {
    pub(crate) source: PublicIdentity,
    pub(crate) certificate: Option<crate::identity::account::DeviceCertificate>,
    pub(crate) owner_account: String,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct FileDestination {
    pub(crate) binding: DeliveryReference,
    pub(crate) active: bool,
}

impl FileDestination {
    pub(super) fn retains_progress(&self, destination: EventId) -> bool {
        self.active && self.binding.event_id == destination
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
struct CompletedReceipt {
    logical_id: EventId,
    original_event_id: EventId,
    receipt_event_id: EventId,
    conversation: ConversationId,
    wall_clock: u64,
    destination_account: Option<String>,
}

impl From<&ReceiptDelivery> for CompletedReceipt {
    fn from(receipt: &ReceiptDelivery) -> Self {
        Self {
            logical_id: receipt.logical_id,
            original_event_id: receipt.original_event_id,
            receipt_event_id: receipt.destination.event.id,
            conversation: receipt.conversation,
            wall_clock: receipt.wall_clock,
            destination_account: receipt.destination.account.clone(),
        }
    }
}

/// Contains plaintext and previous/next ratchet secrets. Deliberately no Debug or
/// Clone. Kept only in the small encrypted journal until every sidecar is synced.
#[derive(Serialize, Deserialize)]
pub(crate) enum DeliveryTransaction {
    Outgoing {
        message: OutgoingDelivery,
        sent: SentEntry,
        ratchets: Vec<PreparedRatchet>,
    },
    Incoming {
        sender: PublicIdentity,
        original: Box<Event>,
        ratchet: PreparedRatchet,
        received: Box<ReceivedEntry>,
        receipt: Option<Box<ReceiptDelivery>>,
    },
    OutgoingManifest {
        message: OutgoingDelivery,
        received: Box<ReceivedEntry>,
        file: FileCard,
    },
    IncomingManifest {
        sender: PublicIdentity,
        original: Box<Event>,
        received: Box<ReceivedEntry>,
        receipt: Option<Box<ReceiptDelivery>>,
        file: FileCard,
    },
    Requested {
        request: RequestRecord,
        transaction: Box<DeliveryTransaction>,
    },
    ChannelOutgoing {
        events: Vec<Event>,
        sent: SentEntry,
        senders: Vec<(u64, Vec<u8>)>,
    },
    ChannelControl {
        events: Vec<Event>,
    },
    GroupRequested {
        operation: OperationReference,
        transaction: Box<DeliveryTransaction>,
    },
    // Append-only: existing bincode enum discriminants and tuple shapes remain
    // readable, including GroupRequested records from earlier desktop builds.
    AccountOwnerControl {
        input: super::channels::owner_control::OwnerControlInput,
        witness: super::channels::owner_control::OwnerControlWitness,
        events: Vec<Event>,
    },
    ChannelMessageAction {
        input: super::message_actions::MessageActionInput,
        witness: super::message_actions::MessageActionWitness,
        events: Vec<Event>,
        recall: Option<super::recall::RecallMark>,
    },
    AccountGroupFile {
        witness: Box<GroupFileWitness>,
        transaction: Box<DeliveryTransaction>,
    },
    AccountSelfControl {
        input: super::channels::account_self_control::AccountSelfControlInput,
        witness: super::channels::account_self_control::AccountSelfControlWitness,
        events: Vec<Event>,
    },
    AccountInvitation {
        input: super::channels::account_invitation::InvitationInput,
        witness: super::channels::account_invitation::InvitationWitness,
        transaction: Box<DeliveryTransaction>,
    },
    // Append-only: preserve every released WAL discriminant and witness layout.
    LegacyMemberLeave {
        witness: super::channels::account_self_control::LegacyMemberLeaveWitness,
        events: Vec<Event>,
    },
    AccountDeviceCopy(Box<DeliveryTransaction>),
}

impl DeliveryTransaction {
    pub(super) fn outgoing_expiry(&self) -> Option<(&OutgoingDelivery, u64, bool)> {
        let (message, plaintext, manifest) = match self.body() {
            Self::Outgoing { message, sent, .. } => (message, &sent.plaintext, false),
            Self::OutgoingManifest {
                message, received, ..
            } => (message, &received.plaintext, true),
            _ => return None,
        };
        let envelope = super::dm_envelope::DmEnvelope::decode_ref(plaintext);
        let deadline = crate::expiry::deadline(
            envelope
                .as_ref()
                .map_or(plaintext.as_slice(), |value| value.body),
        )?;
        Some((message, deadline, manifest || envelope.is_some()))
    }

    pub(crate) fn body(&self) -> &Self {
        match self {
            Self::AccountDeviceCopy(transaction)
            | Self::Requested { transaction, .. }
            | Self::GroupRequested { transaction, .. }
            | Self::AccountGroupFile { transaction, .. }
            | Self::AccountInvitation { transaction, .. } => transaction.body(),
            _ => self,
        }
    }
    fn request(&self) -> Option<&RequestRecord> {
        match self {
            Self::Requested { request, .. } => Some(request),
            Self::GroupRequested { transaction, .. }
            | Self::AccountGroupFile { transaction, .. }
            | Self::AccountInvitation { transaction, .. } => transaction.request(),
            _ => None,
        }
    }

    pub(crate) fn group_operation(&self) -> Option<&OperationReference> {
        match self {
            Self::GroupRequested { operation, .. } => Some(operation),
            Self::Requested { transaction, .. }
            | Self::AccountGroupFile { transaction, .. }
            | Self::AccountInvitation { transaction, .. } => transaction.group_operation(),
            _ => None,
        }
    }

    fn file_binding(&self) -> Option<&GroupFileWitness> {
        match self {
            Self::AccountGroupFile { witness, .. } => Some(witness),
            Self::Requested { transaction, .. } | Self::GroupRequested { transaction, .. } => {
                transaction.file_binding()
            }
            _ => None,
        }
    }

    fn invitation_binding(
        &self,
    ) -> Option<(
        &super::channels::account_invitation::InvitationInput,
        &super::channels::account_invitation::InvitationWitness,
        &DeliveryTransaction,
    )> {
        match self {
            Self::AccountInvitation {
                input,
                witness,
                transaction,
            } => Some((input, witness, transaction)),
            Self::Requested { transaction, .. } | Self::GroupRequested { transaction, .. } => {
                transaction.invitation_binding()
            }
            _ => None,
        }
    }

    pub(crate) fn id(&self) -> EventId {
        if let Some((_, _, Self::ChannelOutgoing { events, .. })) = self.invitation_binding()
            && let Some(invitation) = events.first()
        {
            return invitation.id;
        }
        match self.body() {
            Self::AccountDeviceCopy(_)
            | Self::Requested { .. }
            | Self::GroupRequested { .. }
            | Self::AccountGroupFile { .. }
            | Self::AccountInvitation { .. } => unreachable!(),
            Self::ChannelOutgoing { events, .. }
            | Self::ChannelControl { events }
            | Self::AccountSelfControl { events, .. }
            | Self::LegacyMemberLeave { events, .. }
            | Self::AccountOwnerControl { events, .. }
            | Self::ChannelMessageAction { events, .. } => {
                events.last().expect("channel effect").id
            }
            Self::Outgoing { message, .. } | Self::OutgoingManifest { message, .. } => {
                message.logical_id
            }
            Self::Incoming { original, .. } | Self::IncomingManifest { original, .. } => {
                original.id
            }
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct DeliveryLimits {
    pub(crate) messages: usize,
    pub(crate) receipts: usize,
    pub(crate) completed: usize,
    pub(crate) completed_receipts: usize,
    pub(crate) transactions: usize,
    pub(crate) destinations: usize,
    pub(crate) journal_bytes: u64,
    pub(crate) outbox_bytes: u64,
    pub(crate) payload_bytes: usize,
}

impl Default for DeliveryLimits {
    fn default() -> Self {
        Self {
            messages: 10_000,
            receipts: 10_000,
            completed: 100_000,
            completed_receipts: 100_000,
            transactions: 32,
            destinations: 64,
            journal_bytes: 8 * 1024 * 1024,
            outbox_bytes: 64 * 1024 * 1024,
            payload_bytes: 256 * 1024,
        }
    }
}

impl DeliveryLimits {
    fn max_outbox_records(&self) -> usize {
        self.messages
            .saturating_mul(3)
            .saturating_add(self.receipts.saturating_mul(3))
            .saturating_add(self.completed.saturating_mul(2))
            .saturating_add(self.completed_receipts.saturating_mul(2))
            .saturating_add(self.completed_receipts.saturating_mul(3))
            .saturating_add(
                self.messages
                    .saturating_mul(self.destinations)
                    .saturating_mul(2),
            )
            .max(1)
    }
}

#[derive(Serialize, Deserialize)]
enum OutboxRecord {
    Message(OutgoingDelivery),
    Receipt(Box<ReceiptDelivery>),
    Delivered(CompletedDelivery),
    FinishedReceipt(CompletedReceipt),
    Cancel(ConversationId, EventId),
    RetireDestination(EventId, EventId),
    FinishedBoundReceipt(CompletedReceipt, PublicIdentity),
    FileCard(FileCard),
    RetireFileDestination(EventId, EventId),
    ErasedFile(ConversationId, EventId),
    FileComplete(EventId, EventId),
    Request(RequestRecord),
    TimedDelivery(CompletedDelivery, DeliveryTiming),
    TimedRetirement(EventId, EventId, DeliveryTiming),
    DeliveryHistory(CompletedDelivery, DeliveryTiming, Vec<DeliveryTiming>),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum SendTrigger {
    Accepted,
    PeerOnline,
    // One ordinary admission after a live payload exhausted its local socket wait.
    RetryPayload,
    // One additional bounded batch per admitted direct attempt. Neither
    // continuation rearms itself or acquires interactive priority.
    ContinuePayload,
    ContinueReceipt,
    RelayRecovery,
}

impl SendTrigger {
    pub(super) fn continuation(self, fresh_hold: bool) -> Option<Self> {
        match (self, fresh_hold) {
            (
                Self::Accepted | Self::PeerOnline | Self::RetryPayload | Self::ContinuePayload,
                true,
            ) => Some(Self::ContinueReceipt),
            (Self::Accepted | Self::PeerOnline | Self::RetryPayload, false) => {
                Some(Self::ContinuePayload)
            }
            _ => None,
        }
    }
}

/// One volatile deadline per unconfirmed recipient envelope. The durable message
/// rebuilds it after restart; a receipt, cancellation or exact custody removes it.
#[derive(Default)]
struct MailboxRetries {
    due: BTreeSet<(std::time::Instant, EventId)>,
    events: BTreeMap<EventId, (std::time::Instant, std::time::Duration)>,
}

impl MailboxRetries {
    fn schedule(&mut self, event: EventId, now: std::time::Instant, delay: std::time::Duration) {
        let deadline = now + delay;
        self.events.insert(event, (deadline, delay));
        self.due.insert((deadline, event));
    }

    fn remove(&mut self, event: EventId) {
        if let Some((deadline, _)) = self.events.remove(&event) {
            self.due.remove(&(deadline, event));
        }
    }
}

type RetryIndexKey = ([u8; 32], [u8; 32], u64, EventId);

struct OnlineRetryScan {
    start: std::ops::Bound<RetryIndexKey>,
    end: RetryIndexKey,
}

const RETRY_WINDOW_MS: u64 = 10 * 24 * 60 * 60 * 1000;

// A missing announcement differs from a signed device without an account.
#[derive(PartialEq)]
struct ReceiptAuthor {
    author: [u8; 32],
    binding: Option<(PublicIdentity, Option<String>)>,
}

struct ReceiptTarget {
    logical: EventId,
    original: EventId,
    owner: Option<EventId>,
}

/// One owner per profile, protected by the Node's delivery transaction guard.
/// The append-only outbox contains no plaintext or historical ratchet keys.
/// Completing a transaction rewrites only the small secret journal, not the
/// potentially large outbox. The outbox compacts only at its byte/record bound.
pub(crate) struct DeliveryStore {
    profile: Option<(EncryptedRecordLog<DeliveryProfile>, DeliveryProfile)>,
    journal: EncryptedRecordLog<DeliveryTransaction>,
    outbox: EncryptedRecordLog<OutboxRecord>,
    journal_path: PathBuf,
    outbox_path: PathBuf,
    pending: Vec<DeliveryTransaction>,
    expiry_changes: tokio::sync::watch::Sender<()>,
    requests: RetainedRequests,
    messages: BTreeMap<EventId, OutgoingDelivery>,
    completed: BTreeMap<EventId, CompletedDelivery>,
    pending_accounts: BTreeSet<(String, u64, EventId)>,
    retry_by_device: BTreeSet<RetryIndexKey>,
    online_scans: VecDeque<OnlineRetryScan>,
    ready_destinations: BTreeMap<EventId, SendTrigger>,
    // Volatile subset of the bounded ready map. Never promote restored history.
    first_attempts: BTreeSet<EventId>,
    mailbox_retries: MailboxRetries,
    #[cfg(test)]
    active_work: BTreeSet<EventId>,
    work_events: BTreeMap<EventId, EventId>,
    #[cfg(test)]
    destination_cursors: BTreeMap<EventId, EventId>,
    completed_receipts: BTreeMap<EventId, CompletedReceipt>,
    completed_receipt_devices: BTreeMap<EventId, PublicIdentity>,
    receipts: BTreeMap<EventId, ReceiptDelivery>,
    receipt_events: BTreeMap<EventId, EventId>,
    receipt_scopes: BTreeMap<([u8; 32], EventId), BTreeSet<EventId>>,
    files: BTreeMap<EventId, FileCard>,
    active_files: BTreeSet<(EventId, EventId)>,
    file_completions: BTreeMap<EventId, EventId>,
    completion_index: BTreeMap<([u8; 32], EventId), BTreeSet<EventId>>,
    file_conversations: BTreeMap<[u8; 32], BTreeSet<EventId>>,
    erased_files: BTreeSet<([u8; 32], EventId)>,
    erased_manifest_events: BTreeSet<EventId>,
    limits: DeliveryLimits,
    outbox_records: usize,
    needs_sync: bool,
    deferred_profile_binding: bool,
    deferred_receipts: ReceiveWaits<ReceiptAuthor, Option<ReceiptTarget>>,
    // Covers only the installed messages and receipts of this in-memory replay.
    // Insertions extend or invalidate it. Removals preserve it. WAL intents
    // remain independently qualified before each recovery.
    validated_outbox_owner: Option<(PublicIdentity, String)>,
    // Bounded local hints. The WAL remains independently verifiable after
    // eviction, restart, or a revision change in the staged conversation.
    staged_chains: VecDeque<(
        ConversationId,
        super::files::ChunkChain,
        crate::eventlog::repository::network::HistorySyncBinding,
    )>,
    #[cfg(test)]
    outbox_owner_scans: usize,
    #[cfg(test)]
    record_validations: std::cell::Cell<usize>,
    #[cfg(test)]
    pending_file_scans: std::cell::Cell<usize>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
struct DeliveryProfile {
    device: PublicIdentity,
    account: String,
    adoption: Option<String>,
}

impl DeliveryStore {
    /// Reproduce an imported legacy card whose optional completion proof was
    /// never reserved, without changing its retained manifest or ciphertext.
    #[cfg(test)]
    pub(crate) fn omit_file_completion_binding_for_test(
        &mut self,
        conversation: ConversationId,
    ) -> usize {
        let mut omitted = 0;
        for file in self.files.values_mut() {
            if file.file_conversation == conversation && file.completion_binding.take().is_some() {
                omitted += 1;
            }
        }
        omitted
    }

    #[cfg(test)]
    pub(crate) fn fail_outbox_appends_for_test(&mut self, enabled: bool) -> std::io::Result<()> {
        self.outbox.fail_appends_for_test(enabled)
    }

    #[cfg(test)]
    pub(crate) fn fail_journal_appends_for_test(&mut self, enabled: bool) -> std::io::Result<()> {
        self.journal.fail_appends_for_test(enabled)
    }

    #[cfg(test)]
    pub(crate) fn bind_profile(
        &mut self,
        log_path: &Path,
        password: &str,
        own: &PublicIdentity,
        account: &str,
    ) -> Result<(), LogError> {
        self.bind_profile_authorized(log_path, password, own, account, None, true)
            .map(|_| ())
    }

    pub(crate) fn bind_profile_authorized(
        &mut self,
        log_path: &Path,
        password: &str,
        own: &PublicIdentity,
        account: &str,
        previous_account: Option<&str>,
        legacy_bootstrap: bool,
    ) -> Result<Option<String>, LogError> {
        let mut path = log_path.as_os_str().to_os_string();
        path.push(".delivery-owner");
        let accepted = !self.pending.is_empty()
            || !self.cancellation_rows().is_empty()
            || !self.files.is_empty()
            || !self.erased_files.is_empty();
        if !Path::new(&path).try_exists()? && accepted {
            return Err(invalid("missing delivery profile binding"));
        }
        preflight(Path::new(&path), 4096, 1)?;
        let (mut file, entries) =
            EncryptedRecordLog::<DeliveryProfile>::open(Path::new(&path), password, b"MTDOWN")?;
        let expected = DeliveryProfile {
            device: own.clone(),
            account: account.to_owned(),
            adoption: None,
        };
        if entries.is_empty() && accepted {
            return Err(invalid("missing delivery profile binding"));
        }
        if entries.iter().any(|p| {
            !valid_account(&p.account) || p.adoption.as_deref().is_some_and(|a| !valid_account(a))
        }) {
            return Err(invalid("invalid delivery profile binding"));
        }
        let previous = entries
            .first()
            .filter(|entry| entry.account != account)
            .map(|entry| entry.account.clone());
        if entries.is_empty() {
            file.append_durable(&expected)?;
        } else if entries.len() != 1 || entries[0].device != *own {
            return Err(invalid("delivery store belongs to another profile"));
        } else if entries[0] != expected {
            // A trusted local account adoption is supported for the same full
            // device only after secret intents are resolved. Old account work
            // loses network/status eligibility; accepted history is retained.
            if entries[0].account != account {
                if (!legacy_bootstrap && previous_account != Some(entries[0].account.as_str()))
                    || entries[0].adoption.as_deref() != Some(account)
                {
                    return Err(invalid("unprepared delivery account change"));
                }
                if !self.pending.is_empty() {
                    return Err(invalid("recover old account delivery before adoption"));
                }
                if entries[0].adoption.as_deref() != Some(account)
                    && !self.cancellation_rows().is_empty()
                {
                    return Err(invalid("prepare old account delivery before adoption"));
                }
                for (conversation, id, _) in self.cancellation_rows() {
                    self.cancel(conversation, id)?;
                }
            }
            if legacy_bootstrap && previous.is_some() {
                // Keep the old exact-device intent recoverable until SQL
                // metadata durably records its legacy previous-account ID.
                self.deferred_profile_binding = true;
            } else {
                file.rewrite(std::slice::from_ref(&expected))?;
            }
        }
        file.sync()?;
        self.profile = Some((file, expected));
        Ok(previous)
    }

    pub(crate) fn finish_profile_binding(&mut self) -> Result<(), LogError> {
        if self.deferred_profile_binding {
            let (file, profile) = self
                .profile
                .as_mut()
                .ok_or_else(|| invalid("delivery owner is unbound"))?;
            file.rewrite(std::slice::from_ref(profile))?;
            file.sync()?;
            self.deferred_profile_binding = false;
        }
        Ok(())
    }

    pub(crate) fn prepare_profile_adoption(&mut self, account: &str) -> Result<(), LogError> {
        if !valid_account(account) {
            return Err(invalid("invalid delivery adoption account"));
        }
        if !self.pending.is_empty() {
            return Err(invalid("recover delivery before account adoption"));
        }
        let (file, profile) = self
            .profile
            .as_mut()
            .ok_or_else(|| invalid("delivery owner is unbound"))?;
        let mut prepared = profile.clone();
        prepared.adoption = Some(account.to_owned());
        file.rewrite(std::slice::from_ref(&prepared))?;
        file.sync()?;
        *profile = prepared;
        Ok(())
    }

    pub(crate) fn cancel_profile_adoption(&mut self) -> Result<(), LogError> {
        let (file, profile) = self
            .profile
            .as_mut()
            .ok_or_else(|| invalid("delivery owner is unbound"))?;
        let mut restored = profile.clone();
        restored.adoption = None;
        file.rewrite(std::slice::from_ref(&restored))?;
        file.sync()?;
        *profile = restored;
        Ok(())
    }

    pub(crate) fn control_ids(&self) -> std::collections::HashMap<EventId, ControlBinding> {
        self.receipts
            .values()
            .map(|r| {
                (
                    r.destination.event.id,
                    ControlBinding {
                        device: r.destination.device.clone(),
                        account: r.destination.account.clone(),
                    },
                )
            })
            .chain(self.completed_receipts.values().filter_map(|r| {
                self.completed_receipt_devices
                    .get(&r.original_event_id)
                    .map(|device| {
                        (
                            r.receipt_event_id,
                            ControlBinding {
                                device: device.clone(),
                                account: r.destination_account.clone(),
                            },
                        )
                    })
            }))
            .collect()
    }
    /// Local replay is independent of current network permissions. Bind accepted
    /// state to this profile before installing any saved ratchet transition.
    pub(crate) fn validate_owner(
        &mut self,
        own: &PublicIdentity,
        account: &str,
    ) -> Result<(), LogError> {
        if !self
            .validated_outbox_owner
            .as_ref()
            .is_some_and(|(device, id)| device == own && id == account)
        {
            #[cfg(test)]
            {
                self.outbox_owner_scans += 1;
            }
            if self.messages.values().any(|m| !m.belongs_to(own, account))
                || self.receipts.values().any(|r| !r.belongs_to(own))
            {
                return Err(invalid("delivery store belongs to another profile"));
            }
            self.validated_outbox_owner = Some((own.clone(), account.to_owned()));
        }
        for tx in &self.pending {
            let valid = match tx.body() {
                DeliveryTransaction::AccountDeviceCopy(_)
                | DeliveryTransaction::Requested { .. }
                | DeliveryTransaction::GroupRequested { .. }
                | DeliveryTransaction::AccountGroupFile { .. }
                | DeliveryTransaction::AccountInvitation { .. } => unreachable!(),
                DeliveryTransaction::ChannelOutgoing { events, .. }
                | DeliveryTransaction::ChannelControl { events } => events
                    .iter()
                    .all(|e| e.author.ed25519_pub() == &own.ed25519_pub),
                DeliveryTransaction::AccountSelfControl {
                    witness, events, ..
                } => {
                    witness.own.public() == *own
                        && witness.own.account_id().as_deref() == Some(account)
                        && events
                            .iter()
                            .all(|event| event.author.ed25519_pub() == &own.ed25519_pub)
                }
                DeliveryTransaction::LegacyMemberLeave { witness, events } => {
                    witness.own.public() == *own
                        && witness.own.account_id().as_deref() == Some(account)
                        && events
                            .iter()
                            .all(|event| event.author.ed25519_pub() == &own.ed25519_pub)
                }
                DeliveryTransaction::AccountOwnerControl {
                    witness, events, ..
                } => {
                    witness.own.public() == *own
                        && witness.own.account_id().as_deref() == Some(account)
                        && events
                            .iter()
                            .all(|event| event.author.ed25519_pub() == &own.ed25519_pub)
                }
                DeliveryTransaction::ChannelMessageAction {
                    witness, events, ..
                } => {
                    witness.own.public() == *own
                        && witness.own.account_id().as_deref() == Some(account)
                        && events
                            .iter()
                            .all(|event| event.author.ed25519_pub() == &own.ed25519_pub)
                }
                DeliveryTransaction::Outgoing { message, .. } => message.belongs_to(own, account),
                DeliveryTransaction::OutgoingManifest {
                    message, received, ..
                } => {
                    message.belongs_to(own, account)
                        && (message.has_transport_work() || received.from == own.user_id())
                }
                DeliveryTransaction::Incoming {
                    sender,
                    original,
                    received,
                    receipt,
                    ..
                } => {
                    let route_valid = if received.plaintext.starts_with(b"MTDE1") {
                        DmEnvelope::decode(&received.plaintext).is_some_and(|e| {
                            e.route.sender_account == account
                                || e.route.recipient_account == account
                        })
                    } else {
                        received.conversation == original.conversation_id
                            && received.from == sender.user_id()
                    };
                    original.conversation_id == super::conversation::dm_conversation_id(own, sender)
                        && sender.ed25519_pub != own.ed25519_pub
                        && route_valid
                        && receipt.as_ref().is_none_or(|r| r.belongs_to(own))
                }
                DeliveryTransaction::IncomingManifest {
                    sender,
                    original,
                    received,
                    receipt,
                    ..
                } => {
                    original.conversation_id == super::conversation::dm_conversation_id(own, sender)
                        && sender.ed25519_pub != own.ed25519_pub
                        && received.from == sender.user_id()
                        && receipt.as_ref().is_none_or(|r| r.belongs_to(own))
                }
            };
            let group_valid = tx.group_operation().is_none_or(|operation| {
                operation.executor.device == *own
                    && operation
                        .origin
                        .account_cert
                        .as_ref()
                        .is_some_and(|certificate| {
                            crate::identity::account::AccountPublic {
                                ed25519_pub: certificate.account_ed25519_pub,
                            }
                            .account_id()
                                == account
                        })
            });
            if !valid || !group_valid {
                return Err(invalid("delivery transaction belongs to another profile"));
            }
        }
        Ok(())
    }
    #[cfg(test)]
    pub(crate) fn open(dir: &Path, password: &str) -> Result<Self, LogError> {
        Self::open_with_limits(dir, password, DeliveryLimits::default())
    }

    #[cfg(test)]
    pub(crate) fn open_with_limits(
        dir: &Path,
        password: &str,
        limits: DeliveryLimits,
    ) -> Result<Self, LogError> {
        Self::open_paths(
            dir.join("delivery-transactions.log"),
            dir.join("delivery-outbox.log"),
            password,
            limits,
        )
    }

    pub(crate) fn open_for_log(log_path: &Path, password: &str) -> Result<Self, LogError> {
        let mut journal = log_path.as_os_str().to_os_string();
        journal.push(".delivery-transactions");
        let mut outbox = log_path.as_os_str().to_os_string();
        outbox.push(".delivery-outbox");
        Self::open_paths(
            journal.into(),
            outbox.into(),
            password,
            DeliveryLimits::default(),
        )
    }

    fn open_paths(
        journal_path: PathBuf,
        outbox_path: PathBuf,
        password: &str,
        limits: DeliveryLimits,
    ) -> Result<Self, LogError> {
        if limits.journal_bytes < HEADER_BYTES || limits.outbox_bytes < HEADER_BYTES {
            return Err(invalid("delivery file capacity"));
        }
        preflight(&journal_path, limits.journal_bytes, limits.transactions)?;
        let max_records = limits.max_outbox_records();
        preflight(&outbox_path, limits.outbox_bytes, max_records)?;
        // The journal and outbox have separate file ownership. Complete
        // both opens under the startup owner before cross-file replay.
        let open_journal = || EncryptedRecordLog::open(&journal_path, password, JOURNAL_MAGIC);
        let open_outbox = || EncryptedRecordLog::open(&outbox_path, password, OUTBOX_MAGIC);
        let ((journal, pending), (outbox, records)) =
            if journal_path.is_file() && outbox_path.is_file() {
                let (journal, outbox) = std::thread::scope(|scope| {
                    let outbox = scope.spawn(open_outbox);
                    let journal = open_journal();
                    (journal, outbox.join())
                });
                let outbox = outbox.unwrap_or_else(|panic| std::panic::resume_unwind(panic));
                (journal?, outbox?)
            } else {
                (open_journal()?, open_outbox()?)
            };
        let mut store = Self {
            profile: None,
            journal,
            outbox,
            journal_path,
            outbox_path,
            pending: Vec::new(),
            expiry_changes: tokio::sync::watch::channel(()).0,
            requests: RetainedRequests::default(),
            messages: BTreeMap::new(),
            completed: BTreeMap::new(),
            pending_accounts: BTreeSet::new(),
            retry_by_device: BTreeSet::new(),
            online_scans: VecDeque::new(),
            ready_destinations: BTreeMap::new(),
            first_attempts: BTreeSet::new(),
            mailbox_retries: MailboxRetries::default(),
            #[cfg(test)]
            active_work: BTreeSet::new(),
            work_events: BTreeMap::new(),
            #[cfg(test)]
            destination_cursors: BTreeMap::new(),
            completed_receipts: BTreeMap::new(),
            completed_receipt_devices: BTreeMap::new(),
            receipts: BTreeMap::new(),
            receipt_events: BTreeMap::new(),
            receipt_scopes: BTreeMap::new(),
            files: BTreeMap::new(),
            active_files: BTreeSet::new(),
            file_completions: BTreeMap::new(),
            completion_index: BTreeMap::new(),
            file_conversations: BTreeMap::new(),
            erased_files: BTreeSet::new(),
            erased_manifest_events: BTreeSet::new(),
            limits,
            outbox_records: records.len(),
            needs_sync: false,
            deferred_profile_binding: false,
            deferred_receipts: ReceiveWaits::new(),
            validated_outbox_owner: None,
            staged_chains: VecDeque::new(),
            #[cfg(test)]
            outbox_owner_scans: 0,
            #[cfg(test)]
            record_validations: std::cell::Cell::new(0),
            #[cfg(test)]
            pending_file_scans: std::cell::Cell::new(0),
        };
        for record in records {
            store.validate_record(&record)?;
            store.apply_record(record)?;
        }
        let mut ids = HashSet::new();
        for tx in pending {
            store.validate_transaction(&tx)?;
            if let Some(record) = metadata_for(&tx) {
                store.record_installed(&record)?;
            }
            if !ids.insert(tx.id()) {
                return Err(invalid("duplicate delivery intent"));
            }
            store.pending.push(tx);
            store.queue_accepted_transaction();
        }
        store.check_counts(None)?;
        Ok(store)
    }

    /// Preflight may run before detached ratchet preparation. `begin` also checks
    /// exact serialized size before touching any durable ratchet or history.
    pub(crate) fn check_capacity(
        &self,
        destinations: usize,
        estimated_bytes: u64,
    ) -> Result<(), LogError> {
        if destinations > self.limits.destinations
            || self.pending.len() >= self.limits.transactions
            || self
                .journal_path
                .metadata()?
                .len()
                .saturating_add(estimated_bytes)
                .saturating_add(FRAME_OVERHEAD)
                > self.limits.journal_bytes
        {
            return Err(invalid("delivery capacity exhausted"));
        }
        Ok(())
    }

    /// Verify the exact prepared control against existing journal/count budgets
    /// before its source reports acceptance. This reserves no sequence or I/O.
    pub(in crate::node) fn preflight_group_control_transaction(
        &self,
        transaction: &DeliveryTransaction,
        log: &PersistentEventLog,
    ) -> Result<(), LogError> {
        self.validate_transaction(transaction)?;
        let DeliveryTransaction::AccountOwnerControl {
            input,
            witness,
            events,
        } = transaction.body()
        else {
            return Err(invalid("owner control preflight requires a bound effect"));
        };
        let [event] = events.as_slice() else {
            return Err(invalid("invalid owner control effect count"));
        };
        if let Some(operation) = transaction.group_operation() {
            group_owner_control::validate_parent_view(operation, input, witness, event, log)?;
        } else {
            group_owner_control::validate_direct_parent_view(input, witness, event, log)?;
        }
        self.check_counts(Some(transaction))?;
        let bytes =
            bincode::serialized_size(transaction).map_err(|_| invalid("delivery encoding"))?;
        self.check_capacity(1, bytes)
    }

    pub(in crate::node) fn preflight_group_self_control_transaction(
        &self,
        tx: &DeliveryTransaction,
        log: &PersistentEventLog,
    ) -> Result<(), LogError> {
        self.validate_transaction(tx)?;
        let DeliveryTransaction::AccountSelfControl {
            input,
            witness,
            events,
        } = tx.body()
        else {
            return Err(invalid("self-control preflight requires a bound effect"));
        };
        let [event] = events.as_slice() else {
            return Err(invalid("invalid self-control effect count"));
        };
        if let Some(operation) = tx.group_operation() {
            group_self_control::validate_parent_view(operation, *input, witness, event, log)?;
        } else {
            group_self_control::validate_direct_parent_view(*input, witness, event, log)?;
        }
        self.check_counts(Some(tx))?;
        let bytes = bincode::serialized_size(tx).map_err(|_| invalid("delivery encoding"))?;
        self.check_capacity(1, bytes)
    }

    pub(in crate::node) fn preflight_legacy_member_leave_transaction(
        &self,
        tx: &DeliveryTransaction,
        log: &PersistentEventLog,
    ) -> Result<(), LogError> {
        self.validate_transaction(tx)?;
        let DeliveryTransaction::LegacyMemberLeave { witness, events } = tx.body() else {
            return Err(invalid("legacy leave preflight requires a bound effect"));
        };
        let [event] = events.as_slice() else {
            return Err(invalid("invalid legacy leave effect count"));
        };
        group_legacy_leave::validate_parent_view(tx.group_operation(), witness, event, log)?;
        self.check_counts(Some(tx))?;
        let bytes = bincode::serialized_size(tx).map_err(|_| invalid("delivery encoding"))?;
        self.check_capacity(1, bytes)
    }

    /// Confirm private payload binding using the source identity before replay
    /// publishes any action. The saved causal view owns the recipient set.
    pub(in crate::node) fn validate_message_action_transaction(
        &self,
        tx: &DeliveryTransaction,
        log: &PersistentEventLog,
        identity: &crate::identity::device::DeviceIdentity,
    ) -> Result<(), LogError> {
        let DeliveryTransaction::ChannelMessageAction {
            input,
            witness,
            events,
            recall,
        } = tx.body()
        else {
            return Ok(());
        };
        self.validate_transaction(tx)?;
        let operation = tx
            .group_operation()
            .ok_or_else(|| invalid("message action operation binding required"))?;
        let request = tx
            .request()
            .ok_or_else(|| invalid("message action request binding required"))?;
        let [event] = events.as_slice() else {
            return Err(invalid("invalid message action effect count"));
        };
        let recipients = group_message_action::validate_parent_view(
            operation,
            request,
            input,
            witness,
            event,
            recall.as_ref(),
            log,
        )?;
        super::message_actions::validate_self_payload(identity, input, witness, event, &recipients)
            .map_err(|_| invalid("message action private payload binding failed"))
    }

    pub(in crate::node) fn preflight_group_message_action(
        &self,
        tx: &DeliveryTransaction,
        log: &PersistentEventLog,
        identity: &crate::identity::device::DeviceIdentity,
    ) -> Result<(), LogError> {
        if !matches!(tx.body(), DeliveryTransaction::ChannelMessageAction { .. }) {
            return Err(invalid("message action preflight requires a bound effect"));
        }
        self.validate_message_action_transaction(tx, log, identity)?;
        self.check_counts(Some(tx))?;
        let bytes = bincode::serialized_size(tx).map_err(|_| invalid("delivery encoding"))?;
        self.check_capacity(1, bytes)
    }

    /// Validate the retained original preparation and ready local ciphertext
    /// against the saved causal membership before any file effect is published.
    pub(in crate::node) fn validate_group_file_transaction(
        &self,
        tx: &DeliveryTransaction,
        log: &PersistentEventLog,
    ) -> Result<(), LogError> {
        let Some(witness) = tx.file_binding() else {
            return Ok(());
        };
        self.validate_transaction(tx)?;
        let operation = tx
            .group_operation()
            .ok_or_else(|| invalid("group file operation binding required"))?;
        let request = tx
            .request()
            .ok_or_else(|| invalid("group file request binding required"))?;
        group_file::validate_parent_view(
            operation,
            request,
            witness,
            tx.body(),
            log,
            |file, author, count| self.staged_chain_current(log, file, author, count),
        )?;
        if witness.payload.native_asset_fingerprint().is_some() {
            let descriptor = witness
                .payload
                .descriptor
                .as_ref()
                .ok_or_else(|| invalid("file preparation missing"))?;
            let manifest = super::files::validated_manifest(&descriptor.manifest)
                .ok_or_else(|| invalid("native file manifest missing"))?;
            let directory = self
                .journal_path
                .parent()
                .ok_or_else(|| invalid("native file profile directory missing"))?;
            super::raw_receive_store::NodeRawReceiveStore::open_replica_in(directory, &manifest)
                .map_err(LogError::from)?;
        }
        Ok(())
    }

    pub(in crate::node) fn preflight_group_file_transaction(
        &self,
        tx: &DeliveryTransaction,
        log: &PersistentEventLog,
    ) -> Result<(), LogError> {
        if tx.file_binding().is_none() {
            return Err(invalid("group file preflight requires a bound preparation"));
        }
        self.validate_group_file_transaction(tx, log)?;
        self.check_counts(Some(tx))?;
        let bytes = bincode::serialized_size(tx).map_err(|_| invalid("delivery encoding"))?;
        self.check_capacity(1, bytes)
    }

    pub(in crate::node) fn validate_group_invitation_transaction(
        &self,
        tx: &DeliveryTransaction,
        log: &PersistentEventLog,
    ) -> Result<(), LogError> {
        let Some((input, witness, body)) = tx.invitation_binding() else {
            return Ok(());
        };
        self.validate_transaction(tx)?;
        if let Some(operation) = tx.group_operation() {
            let request = tx
                .request()
                .ok_or_else(|| invalid("invitation request binding required"))?;
            group_invitation::validate_parent_view(operation, request, input, witness, body, log)?;
        } else {
            group_invitation::validate_direct_parent_view(input, witness, body, log)?;
        }
        Ok(())
    }

    pub(in crate::node) fn preflight_group_invitation_transaction(
        &self,
        tx: &DeliveryTransaction,
        log: &PersistentEventLog,
    ) -> Result<(), LogError> {
        if tx.invitation_binding().is_none() {
            return Err(invalid("invitation preflight requires a bound preparation"));
        }
        self.validate_group_invitation_transaction(tx, log)?;
        self.check_counts(Some(tx))?;
        let bytes = bincode::serialized_size(tx).map_err(|_| invalid("delivery encoding"))?;
        self.check_capacity(1, bytes)
    }

    /// Success is the durable acceptance point. Return the same id to callers
    /// even if subsequent installation needs recovery. No network is eligible
    /// until recovery succeeds; local errors must never discard this intent.
    pub(crate) fn begin(&mut self, tx: DeliveryTransaction) -> Result<EventId, LogError> {
        self.sync_replacement()?;
        self.validate_transaction(&tx)?;
        if let Some(request) = tx.request() {
            if request.message_id != tx.id() {
                return Err(invalid("invalid request binding"));
            }
            if let Some(existing) = self.request(&request.request_id) {
                if existing != request {
                    return Err(invalid("conflicting request binding"));
                }
            } else if self.request_capacity_exhausted(request.accepted_at_ms) {
                return Err(invalid("message request capacity exhausted"));
            }
        }
        if let DeliveryTransaction::OutgoingManifest { message, .. } = tx.body() {
            self.outgoing_manifest_author(message)?;
        }
        if let Some(existing) = self
            .pending
            .iter()
            .find(|existing| existing.id() == tx.id())
        {
            if bincode::serialize(existing).map_err(|_| invalid("delivery encoding"))?
                != bincode::serialize(&tx).map_err(|_| invalid("delivery encoding"))?
            {
                return Err(invalid("conflicting delivery intent"));
            }
            self.journal.sync()?;
            return Ok(tx.id());
        }
        if !matches!(tx, DeliveryTransaction::AccountDeviceCopy(_))
            && matches!(tx.body(), DeliveryTransaction::Outgoing { message, .. } | DeliveryTransaction::OutgoingManifest { message, .. } if self.messages.contains_key(&message.logical_id) || self.completed.contains_key(&message.logical_id))
        {
            return Err(invalid("delivery message already installed"));
        }
        self.check_counts(Some(&tx))?;
        if let DeliveryTransaction::OutgoingManifest { file, .. }
        | DeliveryTransaction::IncomingManifest { file, .. } = tx.body()
        {
            self.check_file_slot(file)?;
        }
        let bytes = bincode::serialized_size(&tx).map_err(|_| invalid("delivery encoding"))?;
        let destinations = match tx.body() {
            DeliveryTransaction::Outgoing { message, .. }
            | DeliveryTransaction::OutgoingManifest { message, .. } => message.destinations.len(),
            _ => 1,
        };
        self.check_capacity(destinations, bytes)?;
        let id = tx.id();
        let has_expiry = tx.outgoing_expiry().is_some();
        self.pending.push(tx);
        // Stage the reservation only under the owner lock. On any pre-WAL
        // failure remove it again; it is never visible as accepted work.
        let reservation = (|| {
            if let Some(request) = self.pending.last().and_then(|t| t.request()).cloned() {
                self.ensure_outbox_space(&OutboxRecord::Request(request))?;
            }
            if let Some(record) = metadata_for(self.pending.last().expect("staged reservation")) {
                self.record_installed(&record)?;
                self.ensure_outbox_space(&record)?;
            } else if let DeliveryTransaction::IncomingManifest { file, .. }
            | DeliveryTransaction::OutgoingManifest { file, .. } =
                self.pending.last().expect("staged reservation")
            {
                self.ensure_outbox_space(&OutboxRecord::FileCard(file.clone()))?;
            }
            self.journal
                .append_durable(self.pending.last().expect("staged reservation"))
        })();
        if let Err(error) = reservation {
            self.pending.pop();
            return Err(error);
        }
        self.queue_accepted_transaction();
        if has_expiry {
            self.expiry_changes.send_replace(());
        }
        Ok(id)
    }

    fn request_capacity_exhausted(&self, now: u64) -> bool {
        let pending = self
            .pending
            .iter()
            .filter(|tx| tx.request().is_some())
            .count();
        self.requests.capacity_exhausted(now, pending)
    }

    pub(crate) fn request(&self, id: &[u8; 32]) -> Option<&RequestRecord> {
        self.pending
            .iter()
            .find_map(|t| t.request().filter(|r| &r.request_id == id))
            .or_else(|| self.requests.record(id))
            .filter(|record| record.live_at(super::node::now_millis()))
    }

    /// Journal commits are separate from the indexed profile database.
    pub(in crate::node) fn subscribe_expiry_changes(&self) -> tokio::sync::watch::Receiver<()> {
        self.expiry_changes.subscribe()
    }

    pub(crate) fn pending_transactions(&self) -> &[DeliveryTransaction] {
        &self.pending
    }

    /// Installed direct delivery work only. Avoid scanning a large outbox for diagnostics.
    pub(crate) fn diagnostic_backlog(&self) -> (usize, Option<u64>) {
        let count = self.messages.len();
        let oldest = if count <= 1024 {
            self.messages
                .values()
                .map(|message| message.wall_clock)
                .min()
        } else {
            None
        };
        (count, oldest)
    }

    pub(crate) fn status(&self, id: EventId) -> Option<DeliveryStatus> {
        if self.completed.contains_key(&id) {
            return Some(DeliveryStatus::Delivered);
        }
        self.messages.get(&id).map(|_| DeliveryStatus::Awaiting).or_else(|| {
            self.pending.iter().any(|tx| matches!(tx.body(), DeliveryTransaction::Outgoing { message, .. } | DeliveryTransaction::OutgoingManifest { message, .. } if message.logical_id == id))
                .then_some(DeliveryStatus::Awaiting)
        })
    }

    pub(crate) fn status_in(
        &self,
        conversation: ConversationId,
        id: EventId,
    ) -> Option<DeliveryStatus> {
        let in_scope = self.messages.get(&id).is_some_and(|m| m.conversation == conversation)
            || self.completed.get(&id).is_some_and(|m| m.conversation == conversation)
            || self.pending.iter().any(|tx| matches!(tx.body(), DeliveryTransaction::Outgoing { message, .. } | DeliveryTransaction::OutgoingManifest { message, .. } if message.logical_id == id && message.conversation == conversation));
        in_scope.then(|| self.status(id)).flatten()
    }

    pub(crate) fn cancellation_rows(&self) -> Vec<(ConversationId, EventId, u64)> {
        self.messages
            .values()
            .map(|m| (m.conversation, m.logical_id, m.wall_clock))
            .chain(
                self.completed
                    .values()
                    .map(|m| (m.conversation, m.logical_id, m.wall_clock)),
            )
            .chain(
                self.receipts
                    .values()
                    .map(|m| (m.conversation, m.logical_id, m.wall_clock)),
            )
            .chain(
                self.completed_receipts
                    .values()
                    .map(|m| (m.conversation, m.logical_id, m.wall_clock)),
            )
            .chain(
                self.files
                    .values()
                    .filter(|file| file.destinations.iter().any(|d| d.active))
                    .map(|file| (file.conversation, file.id, file.wall_clock)),
            )
            .collect()
    }

    /// Replay strictly in journal order. Ratchets cannot be used for unrelated
    /// operations while an earlier intent is incomplete. Locks are acquired by
    /// the caller in delivery → ratchet → log → received/sent order; no awaits.
    #[cfg(test)]
    pub(crate) fn recover_next(
        &mut self,
        ratchet: &mut DmRatchet,
        log: &mut PersistentEventLog,
        sent: &mut impl DeliverySentProjection,
        received: &mut impl DeliveryReceivedProjection,
    ) -> Result<Option<EventId>, LogError> {
        self.recover_next_with_files(ratchet, log, sent, received, None)
    }

    #[cfg(test)]
    pub(crate) fn recover_next_with_files(
        &mut self,
        ratchet: &mut DmRatchet,
        log: &mut PersistentEventLog,
        sent: &mut impl DeliverySentProjection,
        received: &mut impl DeliveryReceivedProjection,
        files: Option<&mut dyn DeliveryReceivedProjection>,
    ) -> Result<Option<EventId>, LogError> {
        self.recover_next_with_channels(ratchet, log, sent, received, files, None)
    }

    #[cfg(test)]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn recover_next_with_channels(
        &mut self,
        ratchet: &mut DmRatchet,
        log: &mut PersistentEventLog,
        sent: &mut impl DeliverySentProjection,
        received: &mut impl DeliveryReceivedProjection,
        files: Option<&mut dyn DeliveryReceivedProjection>,
        channel_senders: Option<&mut super::channel_senders::ChannelSenderStore>,
    ) -> Result<Option<EventId>, LogError> {
        self.recover_next_with_group_operations(
            ratchet,
            log,
            sent,
            received,
            files,
            channel_senders,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn recover_next_with_group_operations(
        &mut self,
        ratchet: &mut DmRatchet,
        log: &mut PersistentEventLog,
        sent: &mut impl DeliverySentProjection,
        received: &mut impl DeliveryReceivedProjection,
        files: Option<&mut dyn DeliveryReceivedProjection>,
        channel_senders: Option<&mut super::channel_senders::ChannelSenderStore>,
        mut completion: Option<&mut GroupOperationCompletion<'_>>,
    ) -> Result<Option<EventId>, LogError> {
        self.sync_replacement()?;
        let Some(tx) = self.pending.first() else {
            return Ok(None);
        };
        if tx.group_operation().is_some() && completion.is_none() {
            return Err(invalid("group control recovery adapter required"));
        }
        let id = tx.id();
        // The host syncs causal parents before begin. Re-sync before replay as
        // well, including the original incoming event and receipt's parents.
        log.sync()?;
        self.validate_group_file_transaction(tx, log)?;
        self.validate_group_invitation_transaction(tx, log)?;
        match tx.body() {
            DeliveryTransaction::AccountDeviceCopy(_)
            | DeliveryTransaction::Requested { .. }
            | DeliveryTransaction::GroupRequested { .. }
            | DeliveryTransaction::AccountGroupFile { .. }
            | DeliveryTransaction::AccountInvitation { .. } => {
                unreachable!()
            }
            DeliveryTransaction::ChannelMessageAction {
                input,
                witness,
                events,
                recall,
            } => {
                let operation = tx
                    .group_operation()
                    .ok_or_else(|| invalid("message action operation binding required"))?;
                let request = tx
                    .request()
                    .ok_or_else(|| invalid("message action request binding required"))?;
                let [event] = events.as_slice() else {
                    return Err(invalid("invalid message action effect count"));
                };
                let (_, profile) = self
                    .profile
                    .as_ref()
                    .ok_or_else(|| invalid("message action profile binding required"))?;
                if profile.device != witness.own.public()
                    || witness.own.account_id().as_deref() != Some(profile.account.as_str())
                {
                    return Err(invalid("message action belongs to another profile"));
                }
                group_message_action::validate_parent_view(
                    operation,
                    request,
                    input,
                    witness,
                    event,
                    recall.as_ref(),
                    log,
                )?;
                log.append_durable(event.clone())?;
            }
            DeliveryTransaction::ChannelControl { events } => {
                for event in events {
                    log.append_durable(event.clone())?;
                }
            }
            DeliveryTransaction::LegacyMemberLeave { witness, events } => {
                let [event] = events.as_slice() else {
                    return Err(invalid("invalid legacy leave effect count"));
                };
                group_legacy_leave::validate_parent_view(
                    tx.group_operation(),
                    witness,
                    event,
                    log,
                )?;
                log.append_durable(event.clone())?;
            }
            DeliveryTransaction::AccountSelfControl {
                input,
                witness,
                events,
            } => {
                let [event] = events.as_slice() else {
                    return Err(invalid("invalid self-control effect count"));
                };
                if let Some(operation) = tx.group_operation() {
                    group_self_control::validate_parent_view(
                        operation, *input, witness, event, log,
                    )?;
                } else {
                    group_self_control::validate_direct_parent_view(*input, witness, event, log)?;
                }
                log.append_durable(event.clone())?;
            }
            DeliveryTransaction::AccountOwnerControl {
                input,
                witness,
                events,
            } => {
                let [event] = events.as_slice() else {
                    return Err(invalid("invalid owner control effect count"));
                };
                let (_, profile) = self
                    .profile
                    .as_ref()
                    .ok_or_else(|| invalid("owner control profile binding required"))?;
                if profile.device != witness.own.public()
                    || witness.own.account_id().as_deref() != Some(profile.account.as_str())
                {
                    return Err(invalid("owner control belongs to another profile"));
                }
                if let Some(operation) = tx.group_operation() {
                    group_owner_control::validate_parent_view(
                        operation, input, witness, event, log,
                    )?;
                } else {
                    group_owner_control::validate_direct_parent_view(input, witness, event, log)?;
                }
                log.append_durable(event.clone())?;
            }
            DeliveryTransaction::ChannelOutgoing {
                events,
                sent: entry,
                senders,
            } => {
                channel_senders
                    .ok_or_else(|| invalid("channel recovery adapter required"))?
                    .put_durable(&entry.conversation, senders)?;
                for event in events {
                    log.append_durable(event.clone())?;
                }
                if events.last().is_some_and(|e| e.kind == EventKind::Message) {
                    sent.record_durable(entry)?;
                } else if let Some(event) = events.last()
                    && event.kind == EventKind::FileManifest
                {
                    files
                        .ok_or_else(|| invalid("file recovery adapter required"))?
                        .record_manifest(
                            &ReceivedEntry {
                                event_id: event.id,
                                conversation: entry.conversation,
                                from: event.author.user_id(),
                                wall_clock: entry.wall_clock,
                                plaintext: entry.plaintext.clone(),
                            },
                            Some(event),
                            None,
                        )?;
                }
            }
            DeliveryTransaction::Outgoing {
                message,
                sent: entry,
                ratchets,
            } => {
                for prepared in ratchets {
                    ratchet.commit_prepared(prepared)?;
                }
                for destination in
                    &message.destinations[message.destinations.len() - ratchets.len()..]
                {
                    log.append_durable(destination.event.clone())?;
                }
                sent.record_durable(entry)?;
            }
            DeliveryTransaction::Incoming {
                original,
                ratchet: prepared,
                received: entry,
                receipt,
                ..
            } => {
                ratchet.commit_prepared(prepared)?;
                log.append_durable((**original).clone())?;
                received.record_incoming(
                    original,
                    entry,
                    self.profile
                        .as_ref()
                        .map(|(_, p)| (&p.device, p.account.as_str())),
                    // The signed acceptance clock survives WAL recovery.
                    receipt
                        .as_ref()
                        .map_or_else(super::node::now_millis, |r| r.destination.event.wall_clock),
                )?;
                // Persist/schedule the receipt only after plaintext durability.
                if let Some(receipt) = receipt {
                    log.append_durable(receipt.destination.event.clone())?;
                }
            }
            DeliveryTransaction::OutgoingManifest {
                message,
                received,
                file,
            } => {
                let author = self.outgoing_manifest_author(message)?;
                if received.from != author.user_id() {
                    return Err(invalid("invalid outgoing manifest recovery author"));
                }
                if file.transfer_mode.is_encrypted() {
                    self.validate_staged_file(file, log, &author)?;
                }
                for destination in &message.destinations {
                    log.append_durable(destination.event.clone())?;
                }
                files
                    .ok_or_else(|| invalid("file recovery adapter required"))?
                    .record_manifest_scopes(
                        received,
                        message
                            .destinations
                            .iter()
                            .find(|destination| destination.event.id == received.event_id)
                            .map(|destination| &destination.event),
                        &message
                            .destinations
                            .iter()
                            .map(|destination| &destination.event)
                            .collect::<Vec<_>>(),
                    )?;
            }
            DeliveryTransaction::IncomingManifest {
                original,
                received,
                file,
                receipt,
                ..
            } => {
                log.append_durable((**original).clone())?;
                let own_device = self.profile.as_ref().is_some_and(|(_, owner)| {
                    original.author.ed25519_pub() == &owner.device.ed25519_pub
                        || file
                            .completion_binding
                            .as_ref()
                            .and_then(|binding| binding.certificate.as_ref())
                            .is_some_and(|certificate| {
                                certificate.verify()
                                    && &certificate.device_ed25519_pub
                                        == original.author.ed25519_pub()
                                    && certificate.account_id() == owner.account
                            })
                });
                let metadata = super::reception_effects::ReceptionMetadata {
                    from_device: original.author.user_id(),
                    received_at: receipt
                        .as_ref()
                        .map_or_else(super::node::now_millis, |r| r.destination.event.wall_clock),
                    arrival_kind: super::reception_effects::ArrivalKind::Live,
                    own_device,
                    batch_id: None,
                    batch_complete: true,
                    batch_size: 1,
                    reception_only: false,
                };
                files
                    .ok_or_else(|| invalid("file recovery adapter required"))?
                    .record_manifest(received, Some(original), Some(&metadata))?;
            }
        }
        if let DeliveryTransaction::OutgoingManifest { file, .. }
        | DeliveryTransaction::IncomingManifest { file, .. } = self.pending[0].body()
        {
            self.install_record(OutboxRecord::FileCard(file.clone()))?;
        }
        if let DeliveryTransaction::IncomingManifest {
            receipt: Some(receipt),
            ..
        } = self.pending[0].body()
        {
            log.append_durable(receipt.destination.event.clone())?;
        }
        if let Some(record) = metadata_for(&self.pending[0]) {
            self.install_record(record)?;
        }
        if let Some(request) = self.pending[0].request().cloned() {
            self.install_record(OutboxRecord::Request(request))?;
        }
        if let Some(operation) = self.pending[0].group_operation() {
            let events = match self.pending[0].body() {
                DeliveryTransaction::ChannelControl { events }
                | DeliveryTransaction::ChannelOutgoing { events, .. }
                | DeliveryTransaction::AccountSelfControl { events, .. }
                | DeliveryTransaction::LegacyMemberLeave { events, .. }
                | DeliveryTransaction::AccountOwnerControl { events, .. }
                | DeliveryTransaction::ChannelMessageAction { events, .. } => events,
                _ => return Err(invalid("invalid group operation recovery effects")),
            };
            // The durable source result is a required sidecar. Keep the exact
            // transaction pending until that owner confirms its own sync.
            let complete = completion
                .as_mut()
                .ok_or_else(|| invalid("group control recovery adapter required"))?;
            complete(operation, events)?;
        }
        // Rewrite commits before sync; update the live index even if the final
        // directory sync fails, and prohibit further mutations until it retries.
        let kept = &self.pending[1..];
        self.journal.rewrite(kept)?;
        self.pending.remove(0);
        self.needs_sync = true;
        self.sync_replacement()?;
        Ok(Some(id))
    }

    /// Caller authenticates a receipt against exact immutable destination events
    /// before invoking this method. Network presence or relay acceptance never
    /// invokes it. The durable record precedes the status index update.
    #[cfg(test)]
    pub(crate) fn mark_delivered(&mut self, id: EventId) -> Result<(), LogError> {
        self.sync_replacement()?;
        if self.completed.contains_key(&id) {
            return self.outbox.sync();
        }
        if !self.pending.is_empty() {
            return Err(invalid("recover delivery before confirming"));
        }
        let Some(message) = self.messages.get(&id) else {
            return Err(invalid("unknown delivery message"));
        };
        let mut completed = CompletedDelivery::from(message);
        completed.remaining.clear();
        completed.recipient_account = None;
        self.install_record(OutboxRecord::Delivered(completed))
    }

    #[cfg(test)]
    pub(crate) fn mark_delivered_for(
        &mut self,
        id: EventId,
        original: EventId,
    ) -> Result<(), LogError> {
        self.confirm_destination(id, original, None)
    }

    pub(crate) fn confirm_destination(
        &mut self,
        id: EventId,
        original: EventId,
        timing: Option<DeliveryTiming>,
    ) -> Result<(), LogError> {
        self.sync_replacement()?;
        if !self.pending.is_empty() {
            return Err(invalid("recover delivery before confirming"));
        }
        if let Some(existing) = self.completed.get(&id) {
            if let Some(time) = timing
                && existing.timing.is_some()
                && existing.additional.len() < 7
                && existing
                    .remaining
                    .iter()
                    .any(|d| d.event_id == original && d.receipt_eligible)
            {
                return self.install_record(OutboxRecord::TimedRetirement(id, original, time));
            }
            return self.retire_destination(id, original);
        }
        let message = self
            .messages
            .get(&id)
            .ok_or_else(|| invalid("unknown delivery message"))?;
        if !message
            .destinations
            .iter()
            .any(|d| d.event.id == original && d.receipt_eligible)
        {
            return Err(invalid("unknown confirmed destination"));
        }
        let mut completed = CompletedDelivery::from(message);
        completed.remaining.retain(|d| d.event_id != original);
        if completed.remaining.is_empty() {
            completed.recipient_account = None;
        }
        if let Some(time) = timing {
            return self.install_record(OutboxRecord::TimedDelivery(completed, time));
        }
        self.install_record(OutboxRecord::Delivered(completed))
    }

    /// Only exact authenticated durable remote-have proofs may retire transport
    /// references. Session success alone never calls this method.
    pub(crate) fn retire_destination(
        &mut self,
        id: EventId,
        original: EventId,
    ) -> Result<(), LogError> {
        self.sync_replacement()?;
        if !self.pending.is_empty() {
            return Err(invalid("recover delivery before retiring destination"));
        }
        let completed = self
            .completed
            .get(&id)
            .ok_or_else(|| invalid("unknown completed delivery"))?;
        if !completed.remaining.iter().any(|d| d.event_id == original) {
            return self.outbox.sync();
        }
        self.install_record(OutboxRecord::RetireDestination(id, original))
    }

    /// Read only after recovered durable outbox publication. Completed targets
    /// can shrink through retirement but cannot acquire new originals.
    pub(crate) fn completed_delivery(&self, id: EventId) -> Option<&CompletedDelivery> {
        if self.needs_sync || !self.pending.is_empty() {
            return None;
        }
        self.completed.get(&id)
    }

    pub(crate) fn completed_work(&self, id: EventId) -> Option<&CompletedDelivery> {
        self.completed.get(&id).filter(|m| !m.remaining.is_empty())
    }

    #[cfg(test)]
    pub(crate) fn retry_completed_after(
        &self,
        cursor: Option<EventId>,
        limit: usize,
    ) -> Vec<CompletedDelivery> {
        if self.needs_sync || !self.pending.is_empty() {
            return Vec::new();
        }
        let start = cursor.map_or(std::ops::Bound::Unbounded, std::ops::Bound::Excluded);
        self.completed
            .range((start, std::ops::Bound::Unbounded))
            .filter(|(_, m)| !m.remaining.is_empty())
            .take(limit.min(64))
            .map(|(_, m)| m.clone())
            .collect()
    }

    /// The host decides whether authenticated direct sync or durable relay
    /// transfer completed retry work. Retains the exact original→receipt id so
    /// restart cannot generate a new receipt for an already saved message.
    pub(crate) fn finish_receipt(
        &mut self,
        conversation: ConversationId,
        original_event_id: EventId,
    ) -> Result<(), LogError> {
        self.sync_replacement()?;
        if !self.pending.is_empty() {
            return Err(invalid("recover delivery before completing receipt"));
        }
        if self
            .completed_receipts
            .get(&original_event_id)
            .is_some_and(|receipt| receipt.conversation == conversation)
        {
            return self.outbox.sync();
        }
        let receipt = self
            .receipts
            .values()
            .find(|r| r.original_event_id == original_event_id && r.conversation == conversation)
            .ok_or_else(|| invalid("unknown delivery receipt"))?;
        self.install_record(OutboxRecord::FinishedBoundReceipt(
            CompletedReceipt::from(receipt),
            receipt.destination.device.clone(),
        ))
    }

    pub(crate) fn has_receipt_for(
        &self,
        conversation: ConversationId,
        original_event_id: EventId,
    ) -> bool {
        self.completed_receipts.get(&original_event_id).is_some_and(|r| r.conversation == conversation)
            || self.receipt_events.get(&original_event_id).and_then(|id| self.receipts.get(id)).is_some_and(|r| r.conversation == conversation)
            || self.pending.iter().any(|tx| matches!(tx.body(), DeliveryTransaction::Incoming { receipt: Some(r), .. } | DeliveryTransaction::IncomingManifest { receipt: Some(r), .. } if r.original_event_id == original_event_id && r.conversation == conversation))
    }

    pub(crate) fn message(&self, id: EventId) -> Option<&OutgoingDelivery> {
        self.messages.get(&id)
    }

    pub(super) fn defer_retained_receipt(
        &mut self,
        retained: &crate::eventlog::repository::VerifiedRetainedEvent,
        proof: Option<&crate::discovery::Announce>,
        opened: Option<&super::delivery_receipt::OpenedReceipt>,
    ) {
        if self.needs_sync || !self.pending.is_empty() {
            return;
        }
        let event = retained.event();
        let author = *event.author.ed25519_pub();
        let conversation = event.conversation_id;
        let binding = proof.map(|p| (p.public(), p.account_id()));
        let target = opened.map(|r| ReceiptTarget {
            logical: r.logical_id(),
            original: r.original_event_id(),
            owner: self.logical_for_original(r.original_event_id()),
        });
        self.deferred_receipts.remember(
            conversation,
            event.id,
            ReceiptAuthor { author, binding },
            target,
        );
    }

    // Resolve the author once per selected receipt conversation. This can
    // only suppress retries. Every fresh attempt reads its own current proof.
    pub(super) fn refresh_receipt_waits(
        &mut self,
        conversation: ConversationId,
        lookup: impl FnOnce(&[u8; 32]) -> Option<crate::discovery::Announce>,
    ) {
        let ready = !self.needs_sync && self.pending.is_empty();
        self.deferred_receipts.refresh(
            conversation,
            |scope| {
                ready
                    && scope.binding == lookup(&scope.author).map(|p| (p.public(), p.account_id()))
            },
            |key| {
                key.as_ref().is_none_or(|target| {
                    self.work_events.get(&target.original).copied() == target.owner
                })
            },
        );
    }

    pub(super) fn receipt_waits_for_input(
        &self,
        conversation: ConversationId,
        id: EventId,
    ) -> bool {
        self.deferred_receipts.binding(conversation, id).is_some()
    }

    pub(crate) fn logical_for_original(&self, original: EventId) -> Option<EventId> {
        self.work_events.get(&original).copied()
    }

    pub(crate) fn file_cards(&self) -> impl Iterator<Item = &FileCard> {
        self.files.values()
    }

    pub(crate) fn file_card(&self, id: EventId) -> Option<&FileCard> {
        self.files.get(&id)
    }

    pub(crate) fn retain_incoming_group_file(&mut self, file: FileCard) -> Result<(), LogError> {
        if !file.destinations.is_empty() || file.completion_binding.is_none() {
            return Err(invalid("invalid incoming group file reservation"));
        }
        // An exact installed binding already owns its slot. Keep the live
        // erasure check and retry any outstanding durability work.
        if self.check_file_slot(&file)? {
            return self.outbox.sync();
        }
        self.install_record(OutboxRecord::FileCard(file))
    }

    pub(crate) fn complete_file(
        &mut self,
        card: EventId,
        final_chunk: EventId,
    ) -> Result<(), LogError> {
        self.install_record(OutboxRecord::FileComplete(card, final_chunk))
    }

    pub(crate) fn has_completed_transfer(
        &self,
        conversation: ConversationId,
        final_chunk: EventId,
    ) -> bool {
        self.completion_index
            .get(&(*conversation.as_bytes(), final_chunk))
            .is_some_and(|ids| !ids.is_empty())
    }

    pub(crate) fn completed_files(
        &self,
        conversation: ConversationId,
        final_chunk: EventId,
    ) -> Vec<FileCard> {
        self.completion_index
            .get(&(*conversation.as_bytes(), final_chunk))
            .into_iter()
            .flatten()
            .filter_map(|id| self.files.get(id))
            .cloned()
            .collect()
    }

    pub(crate) fn file_completed(&self, id: EventId) -> bool {
        self.file_completion(id).is_some()
    }

    pub(crate) fn file_completion(&self, id: EventId) -> Option<EventId> {
        self.file_completions.get(&id).copied()
    }

    pub(crate) fn cards_for_file(&self, conversation: ConversationId) -> Vec<FileCard> {
        self.file_conversations
            .get(conversation.as_bytes())
            .into_iter()
            .flatten()
            .filter_map(|id| self.files.get(id))
            .cloned()
            .collect()
    }

    fn remove_file_completion(&mut self, id: EventId) {
        if let Some(final_chunk) = self.file_completions.remove(&id)
            && let Some(file) = self.files.get(&id)
        {
            let key = (*file.file_conversation.as_bytes(), final_chunk);
            if let Some(ids) = self.completion_index.get_mut(&key) {
                ids.remove(&id);
                if ids.is_empty() {
                    self.completion_index.remove(&key);
                }
            }
        }
    }

    pub(crate) fn file_erasures(&self) -> impl Iterator<Item = (ConversationId, EventId)> + '_ {
        self.erased_files
            .iter()
            .map(|(conversation, id)| (ConversationId::new(*conversation), *id))
    }
    pub(crate) fn file_erased(&self, conversation: ConversationId, original: EventId) -> bool {
        self.erased_files
            .contains(&(*conversation.as_bytes(), original))
    }

    /// Signed manifest IDs include their actual wire conversation. UI account
    /// aliases may change after account adoption, but the erased event cannot.
    pub(crate) fn manifest_event_erased(&self, original: EventId) -> bool {
        self.erased_manifest_events.contains(&original)
    }

    /// Validate the entire requested batch before any visibility tombstone commits.
    /// Existing cards already reserve their slot; legacy aliases need new slots.
    pub(crate) fn file_erasure_needs_slot(
        &self,
        conversation: ConversationId,
        id: EventId,
    ) -> bool {
        !self.file_erased(conversation, id)
            && !self
                .files
                .get(&id)
                .is_some_and(|file| file.conversation == conversation)
    }
    pub(crate) fn check_file_erasure_count(&self, additional: usize) -> Result<(), LogError> {
        if additional > 0
            && self
                .files
                .len()
                .saturating_add(self.erased_files.len())
                .saturating_add(additional)
                > self.limits.completed_receipts
        {
            return Err(invalid("file erasure capacity exhausted"));
        }
        Ok(())
    }
    pub(crate) fn check_file_erasure_capacity(
        &self,
        targets: impl IntoIterator<Item = (ConversationId, EventId)>,
    ) -> Result<(), LogError> {
        let additional: BTreeSet<_> = targets
            .into_iter()
            .filter(|(conversation, original)| {
                !self.file_erased(*conversation, *original)
                    && !self
                        .files
                        .get(original)
                        .is_some_and(|file| file.conversation == *conversation)
            })
            .map(|(conversation, original)| (*conversation.as_bytes(), original))
            .collect();
        if !additional.is_empty()
            && self
                .files
                .len()
                .saturating_add(self.erased_files.len())
                .saturating_add(additional.len())
                > self.limits.completed_receipts
        {
            return Err(invalid("file erasure capacity exhausted"));
        }
        Ok(())
    }

    pub(crate) fn erase_file(
        &mut self,
        conversation: ConversationId,
        original: EventId,
    ) -> Result<bool, LogError> {
        if self.file_erased(conversation, original) {
            return Ok(false);
        }
        self.check_file_erasure_capacity(std::iter::once((conversation, original)))?;
        self.install_record(OutboxRecord::ErasedFile(conversation, original))?;
        Ok(true)
    }

    pub(crate) fn next_file_destination(
        &self,
        cursor: Option<(EventId, EventId)>,
    ) -> Option<(FileCard, FileDestination)> {
        if self.needs_sync || !self.pending.is_empty() {
            return None;
        }
        let start = cursor.map_or(std::ops::Bound::Unbounded, std::ops::Bound::Excluded);
        let (id, original) = *self
            .active_files
            .range((start, std::ops::Bound::Unbounded))
            .next()
            .or_else(|| self.active_files.first())?;
        let file = self.files.get(&id)?;
        let destination = file
            .destinations
            .iter()
            .find(|d| d.binding.event_id == original)?
            .clone();
        Some((file.clone(), destination))
    }

    pub(crate) fn contains_file_destination(
        &self,
        id: EventId,
        original: EventId,
        device: &PublicIdentity,
        account: &Option<String>,
    ) -> bool {
        self.files.get(&id).is_some_and(|file| {
            file.destinations.iter().any(|d| {
                d.active
                    && d.binding.event_id == original
                    && d.binding.device == *device
                    && d.binding.account == *account
            })
        })
    }

    pub(crate) fn retire_file_destination(
        &mut self,
        id: EventId,
        original: EventId,
    ) -> Result<(), LogError> {
        self.install_record(OutboxRecord::RetireFileDestination(id, original))
    }

    /// Returns true only for an identical installed card. A pending
    /// reservation consumes capacity but still needs installation.
    fn check_file_slot(&self, file: &FileCard) -> Result<bool, LogError> {
        let rejected = || invalid("file card capacity or binding rejected");
        if self.file_erased(file.conversation, file.id) {
            return Err(rejected());
        }
        if let Some(existing) = self.files.get(&file.id) {
            return (existing == file).then_some(true).ok_or_else(rejected);
        }
        // Each pending transaction can reserve at most one distinct file.
        // Only count those IDs exactly when the upper bound reaches the limit.
        let occupied = self.files.len().saturating_add(self.erased_files.len());
        if occupied.saturating_add(self.pending.len()) < self.limits.completed_receipts {
            return Ok(false);
        }
        #[cfg(test)]
        self.pending_file_scans
            .set(self.pending_file_scans.get() + 1);
        let pending_slots = self
            .pending
            .iter()
            .filter_map(|tx| match tx.body() {
                DeliveryTransaction::OutgoingManifest { file, .. }
                | DeliveryTransaction::IncomingManifest { file, .. }
                    if !self.files.contains_key(&file.id) =>
                {
                    Some(file.id)
                }
                _ => None,
            })
            .collect::<HashSet<_>>();
        if !pending_slots.contains(&file.id)
            && occupied.saturating_add(pending_slots.len()) >= self.limits.completed_receipts
        {
            return Err(rejected());
        }
        Ok(false)
    }

    pub(in crate::node) fn remember_staged_chain(
        &mut self,
        file: ConversationId,
        chain: super::files::ChunkChain,
        log: &PersistentEventLog,
    ) -> Result<(), LogError> {
        let Ok(repository) = log.repository() else {
            return Ok(());
        };
        let binding = repository.history_sync_binding(&file)?;
        if binding.fresh_appends(chain.count)
            && log.count_and_last_id(&file)? == (chain.count, chain.last)
        {
            if chain.count > super::session::MAX_HAVE_IDS_TOTAL as u64
                && let (Some(author), Some(head)) = (chain.source, chain.last)
            {
                repository.remember_original_file_head(file, author, chain.count, head)?;
            }
            if self.staged_chains.len() == 8 {
                self.staged_chains.pop_front();
            }
            self.staged_chains.push_back((file, chain, binding));
        }
        Ok(())
    }

    pub(in crate::node) fn staged_chain_current(
        &self,
        log: &PersistentEventLog,
        file: ConversationId,
        author: crate::eventlog::Author,
        count: u64,
    ) -> Result<bool, LogError> {
        let Some((_, _, binding)) = self.staged_chains.iter().find(|(conversation, chain, _)| {
            *conversation == file && chain.count == count && chain.source == Some(author)
        }) else {
            return Ok(false);
        };
        Ok(log.repository()?.history_sync_binding(&file)? == *binding)
    }

    pub(crate) fn validate_staged_file(
        &self,
        file: &FileCard,
        log: &PersistentEventLog,
        author: &crate::eventlog::Author,
    ) -> Result<(), LogError> {
        let (count, last) = log.count_and_last_id(&file.file_conversation)?;
        if count != u64::from(file.chunk_count) || last != file.final_chunk {
            return Err(invalid("invalid immutable file chunk count"));
        }
        if self.staged_chain_current(log, file.file_conversation, *author, count)? {
            return Ok(());
        }
        let mut chain = super::files::ChunkChain::default();
        // project_events pages signed bodies. Its unit projection retains no payloads.
        let mut valid = true;
        log.project_events(&file.file_conversation, |event| {
            valid = valid && &event.author == author && chain.accept(&event);
        })?;
        if !valid || chain.count != count || chain.last != last {
            return Err(invalid("invalid immutable file chunk ancestry"));
        }
        Ok(())
    }

    fn outgoing_manifest_author(
        &self,
        message: &OutgoingDelivery,
    ) -> Result<crate::eventlog::Author, LogError> {
        if let Some(first) = message.destinations.first() {
            return Ok(first.event.author);
        }
        let (_, owner) = self
            .profile
            .as_ref()
            .ok_or_else(|| invalid("delivery owner is unbound"))?;
        if message.sender_account != owner.account
            || message.recipient_account.as_deref() != Some(owner.account.as_str())
            || message.conversation
                != super::conversation::account_conversation_id(&owner.account, &owner.account)
        {
            return Err(invalid("invalid personal file owner"));
        }
        Ok(crate::eventlog::Author::from_ed25519(
            owner.device.ed25519_pub,
        ))
    }

    /// Build the immutable local File card, history row and fanout as one
    /// transaction. The store owns their shared identity and chunk binding;
    /// callers only prepare the signed destination events.
    pub(crate) fn prepare_outgoing_manifest(
        &self,
        message: OutgoingDelivery,
        plaintext: Vec<u8>,
        log: &PersistentEventLog,
    ) -> Result<DeliveryTransaction, LogError> {
        let manifest = super::files::validated_manifest(&plaintext)
            .ok_or_else(|| invalid("invalid file manifest"))?;
        self.validate_message(&message)?;
        let author = self.outgoing_manifest_author(&message)?;
        let file = FileCard {
            id: message.logical_id,
            conversation: message.conversation,
            wall_clock: message.wall_clock,
            file_conversation: manifest.file_conv(),
            final_chunk: log.count_and_last_id(&manifest.file_conv())?.1,
            chunk_count: manifest.chunk_count(),
            transfer_mode: manifest.transfer_mode(),
            destinations: message
                .destinations
                .iter()
                .map(|destination| FileDestination {
                    binding: DeliveryReference {
                        device: destination.device.clone(),
                        account: destination.account.clone(),
                        event_id: destination.event.id,
                        receipt_eligible: destination.receipt_eligible,
                    },
                    active: true,
                })
                .collect(),
            completion_binding: None,
        };
        // Raw mode keeps chunk data in the original source file, not the event log,
        // so there is no staged chunk ancestry to validate here.
        if file.transfer_mode.is_encrypted() {
            self.validate_staged_file(&file, log, &author)?;
        }
        let received = Box::new(ReceivedEntry {
            event_id: message.logical_id,
            conversation: message.conversation,
            from: author.user_id(),
            wall_clock: message.wall_clock,
            plaintext,
        });
        Ok(DeliveryTransaction::OutgoingManifest {
            message,
            received,
            file,
        })
    }

    fn queue_accepted_transaction(&mut self) {
        if let DeliveryTransaction::Outgoing { message, .. }
        | DeliveryTransaction::OutgoingManifest { message, .. } =
            self.pending.last().expect("accepted transaction").body()
        {
            let copy = matches!(
                self.pending.last(),
                Some(DeliveryTransaction::AccountDeviceCopy(_))
            );
            let first = if copy {
                message.destinations.len() - 1
            } else {
                0
            };
            for destination in &message.destinations[first..] {
                self.ready_destinations.insert(
                    destination.event.id,
                    if copy {
                        SendTrigger::PeerOnline
                    } else {
                        self.first_attempts.insert(destination.event.id);
                        SendTrigger::Accepted
                    },
                );
            }
        }
    }

    pub(crate) fn has_first_attempt(&self, id: EventId) -> bool {
        self.messages.get(&id).is_some_and(|m| {
            m.destinations
                .iter()
                .any(|d| self.ready_destinations.get(&d.event.id) == Some(&SendTrigger::Accepted))
        }) || self.completed.get(&id).is_some_and(|m| {
            m.remaining
                .iter()
                .any(|d| self.ready_destinations.get(&d.event_id) == Some(&SendTrigger::Accepted))
        })
    }

    pub(super) fn destination_limit_reached(&self, message: &OutgoingDelivery) -> bool {
        message.destinations.len() >= self.limits.destinations
    }

    pub(super) fn next_account_retry(
        &self,
        account: &str,
        observed: u64,
        after: Option<(u64, EventId)>,
    ) -> Option<(u64, EventId)> {
        use std::ops::Bound::{Excluded, Included};
        let cutoff = super::node::now_millis().saturating_sub(RETRY_WINDOW_MS);
        if cutoff > observed {
            return None;
        }
        let start = after.filter(|p| p.0 >= cutoff).map_or(
            Included((account.to_owned(), cutoff, EventId::new([0; 32]))),
            |(clock, id)| Excluded((account.to_owned(), clock, id)),
        );
        self.pending_accounts
            .range((
                start,
                Included((account.to_owned(), observed, EventId::new([255; 32]))),
            ))
            .next()
            .map(|(_, clock, id)| (*clock, *id))
    }

    pub(super) fn queue_recent_repair(&mut self, peer: &PublicIdentity, now: u64) -> bool {
        let key = |time, byte| {
            (
                peer.ed25519_pub,
                peer.x25519_pub,
                time,
                EventId::new([byte; 32]),
            )
        };
        let start = key(now.saturating_sub(RETRY_WINDOW_MS), 0);
        let mut scheduled = false;
        for entry in self
            .retry_by_device
            .range(start..=key(now, 255))
            .rev()
            .take(16)
        {
            self.ready_destinations
                .entry(entry.3)
                .and_modify(|trigger| {
                    // New direct demand supersedes mailbox work and bounded
                    // continuations. Preserve interactive first sends.
                    if !matches!(*trigger, SendTrigger::Accepted | SendTrigger::PeerOnline) {
                        *trigger = SendTrigger::PeerOnline;
                    }
                })
                .or_insert(SendTrigger::PeerOnline);
            scheduled = true;
        }
        scheduled
    }

    pub(crate) fn queue_online_retries(
        &mut self,
        peers: &[(PublicIdentity, u64)],
        now_ms: u64,
    ) -> bool {
        use std::ops::Bound::Included;
        let cutoff = now_ms.saturating_sub(RETRY_WINDOW_MS);
        let mut scheduled = false;
        for (peer, observed_ms) in peers {
            if *observed_ms < cutoff {
                continue;
            }
            let first = (
                peer.ed25519_pub,
                peer.x25519_pub,
                cutoff,
                EventId::new([0; 32]),
            );
            let last = (
                peer.ed25519_pub,
                peer.x25519_pub,
                *observed_ms,
                EventId::new([255; 32]),
            );
            if self.retry_by_device.range(first..=last).next().is_some() {
                self.online_scans
                    .retain(|scan| scan.end.0 != last.0 || scan.end.1 != last.1);
                self.online_scans.push_back(OnlineRetryScan {
                    start: Included(first),
                    end: last,
                });
                scheduled = true;
            }
        }
        scheduled
    }

    pub(super) fn mailbox_retry_deadline(&self) -> Option<std::time::Instant> {
        self.mailbox_retries
            .due
            .first()
            .map(|(deadline, _)| *deadline)
    }

    pub(super) fn mailbox_held(&mut self, event: EventId) {
        self.mailbox_retries.remove(event);
        if self.ready_destinations.get(&event) == Some(&SendTrigger::RelayRecovery) {
            self.first_attempts.remove(&event);
            self.ready_destinations.remove(&event);
        }
    }

    pub(super) fn admit_mailbox_retries(&mut self, office_returned: bool, now: std::time::Instant) {
        let cutoff = super::node::now_millis().saturating_sub(RETRY_WINDOW_MS);
        let batch: Vec<_> = self
            .mailbox_retries
            .due
            .iter()
            .take_while(|(deadline, _)| office_returned || *deadline <= now)
            .take(16)
            .map(|(_, event)| *event)
            .collect();
        for event in batch {
            let (_, delay) = self.mailbox_retries.events[&event];
            self.mailbox_retries.remove(event);
            if self
                .work_events
                .get(&event)
                .and_then(|id| {
                    self.messages
                        .get(id)
                        .map(|m| m.wall_clock)
                        .or_else(|| self.completed.get(id).map(|m| m.wall_clock))
                })
                .is_some_and(|clock| clock >= cutoff)
            {
                self.ready_destinations
                    .entry(event)
                    .or_insert(SendTrigger::RelayRecovery);
                self.mailbox_retries.schedule(
                    event,
                    now,
                    (delay * 2).min(std::time::Duration::from_secs(60)),
                );
            }
        }
    }

    fn refill_online_retries(&mut self, cutoff: u64) {
        use std::ops::Bound::{Excluded, Included};
        while self.ready_destinations.is_empty()
            && let Some(mut scan) = self.online_scans.pop_front()
        {
            let first = (scan.end.0, scan.end.1, cutoff, EventId::new([0; 32]));
            if first > scan.end {
                continue;
            }
            if matches!(scan.start, Included(key) | Excluded(key) if key < first) {
                scan.start = Included(first);
            }
            let mut count = 0;
            for key in self
                .retry_by_device
                .range((scan.start, Included(scan.end)))
                .take(16)
            {
                self.ready_destinations
                    .entry(key.3)
                    .or_insert(SendTrigger::PeerOnline);
                scan.start = Excluded(*key);
                count += 1;
            }
            if count == 16 {
                self.online_scans.push_back(scan);
            }
        }
    }

    fn first_attempt_cursor(&self, cursor: Option<EventId>) -> Option<EventId> {
        let start = cursor.map_or(std::ops::Bound::Unbounded, std::ops::Bound::Excluded);
        self.first_attempts
            .range((start, std::ops::Bound::Unbounded))
            .next()
            .or_else(|| self.first_attempts.first())
            .copied()
    }

    #[cfg(test)]
    pub(crate) fn next_ready_destination(
        &mut self,
        cursor: Option<EventId>,
        now_ms: u64,
    ) -> Option<(EventId, DeliveryReference, SendTrigger)> {
        self.select_ready_destination(cursor, now_ms, true)
    }

    pub(super) fn select_ready_destination(
        &mut self,
        cursor: Option<EventId>,
        now_ms: u64,
        prefer_first: bool,
    ) -> Option<(EventId, DeliveryReference, SendTrigger)> {
        if self.needs_sync || !self.pending.is_empty() {
            return None;
        }
        let start = cursor.map_or(std::ops::Bound::Unbounded, std::ops::Bound::Excluded);
        loop {
            self.refill_online_retries(now_ms.saturating_sub(RETRY_WINDOW_MS));
            let (&event, &trigger) = prefer_first
                .then(|| self.first_attempt_cursor(cursor))
                .flatten()
                .and_then(|event| self.ready_destinations.get_key_value(&event))
                .or_else(|| {
                    self.ready_destinations
                        .range((start, std::ops::Bound::Unbounded))
                        .next()
                        .or_else(|| self.ready_destinations.first_key_value())
                })?;
            if let Some(&id) = self.work_events.get(&event) {
                let cutoff = now_ms.saturating_sub(RETRY_WINDOW_MS);
                if let Some(m) = self.messages.get(&id).filter(|m| m.wall_clock >= cutoff)
                    && let Some(d) = m.destinations.iter().find(|d| d.event.id == event)
                {
                    return Some((
                        id,
                        DeliveryReference {
                            device: d.device.clone(),
                            account: d.account.clone(),
                            event_id: event,
                            receipt_eligible: d.receipt_eligible,
                        },
                        trigger,
                    ));
                }
                if let Some(m) = self.completed.get(&id).filter(|m| m.wall_clock >= cutoff)
                    && let Some(d) = m.remaining.iter().find(|d| d.event_id == event)
                {
                    return Some((id, d.clone(), trigger));
                }
            }
            self.first_attempts.remove(&event);
            self.ready_destinations.remove(&event);
        }
    }

    pub(crate) fn restore_interrupted_destination(&mut self, event: EventId, trigger: SendTrigger) {
        if self.work_events.contains_key(&event) {
            if trigger == SendTrigger::Accepted {
                self.first_attempts.insert(event);
                self.ready_destinations.insert(event, trigger);
            } else {
                let pending = self.ready_destinations.entry(event).or_insert(trigger);
                // A direct retry already includes the relay pass. A mailbox timer
                // firing during the claimed attempt must not suppress that dial.
                if trigger == SendTrigger::RetryPayload && *pending == SendTrigger::RelayRecovery {
                    *pending = trigger;
                }
            }
        }
    }

    pub(crate) fn claim_destination(&mut self, event: EventId, trigger: SendTrigger) -> bool {
        if self.ready_destinations.get(&event) != Some(&trigger) {
            return false;
        }
        self.first_attempts.remove(&event);
        self.ready_destinations.remove(&event);
        true
    }

    #[cfg(test)]
    /// A single owned destination, selected by a stable two-dimensional cursor.
    /// This never copies the other ciphertexts in a fanout message.
    pub(crate) fn next_destination(
        &mut self,
        cursor: Option<EventId>,
    ) -> Option<(EventId, DeliveryReference)> {
        if self.needs_sync || !self.pending.is_empty() {
            return None;
        }
        let start = cursor.map_or(std::ops::Bound::Unbounded, std::ops::Bound::Excluded);
        let id = *self
            .active_work
            .range((start, std::ops::Bound::Unbounded))
            .next()
            .or_else(|| self.active_work.first())?;
        let references = if let Some(m) = self.messages.get(&id) {
            m.destinations
                .iter()
                .map(|d| DeliveryReference {
                    device: d.device.clone(),
                    account: d.account.clone(),
                    event_id: d.event.id,
                    receipt_eligible: d.receipt_eligible,
                })
                .collect::<Vec<_>>()
        } else {
            self.completed.get(&id)?.remaining.clone()
        };
        let reference = references
            .iter()
            .filter(|d| {
                self.destination_cursors
                    .get(&id)
                    .is_none_or(|c| d.event_id > *c)
            })
            .min_by_key(|d| d.event_id)
            .or_else(|| references.iter().min_by_key(|d| d.event_id))?
            .clone();
        self.destination_cursors.insert(id, reference.event_id);
        Some((id, reference))
    }

    pub(crate) fn contains_destination(&self, id: EventId, event: EventId) -> bool {
        self.messages
            .get(&id)
            .is_some_and(|m| m.destinations.iter().any(|d| d.event.id == event))
            || self
                .completed
                .get(&id)
                .is_some_and(|m| m.remaining.iter().any(|d| d.event_id == event))
    }

    pub(crate) fn contains_work_event(&self, event: EventId) -> bool {
        self.receipts.contains_key(&event) || self.work_events.contains_key(&event)
    }

    /// Owned bounded snapshots release the delivery lock before transport awaits.
    #[cfg(test)]
    pub(crate) fn retry_messages(&self, limit: usize) -> Vec<OutgoingDelivery> {
        self.retry_messages_after(None, limit)
    }

    #[cfg(test)]
    pub(crate) fn retry_messages_after(
        &self,
        cursor: Option<EventId>,
        limit: usize,
    ) -> Vec<OutgoingDelivery> {
        if self.needs_sync || !self.pending.is_empty() {
            return Vec::new();
        }
        let start = cursor.map_or(std::ops::Bound::Unbounded, std::ops::Bound::Excluded);
        self.messages
            .range((start, std::ops::Bound::Unbounded))
            .map(|(_, message)| message)
            .take(limit.min(64))
            .cloned()
            .collect()
    }

    pub(crate) fn retry_receipts(&self, limit: usize) -> Vec<ReceiptDelivery> {
        self.retry_receipts_after(None, limit)
    }

    pub(crate) fn retry_receipts_after(
        &self,
        cursor: Option<EventId>,
        limit: usize,
    ) -> Vec<ReceiptDelivery> {
        if self.needs_sync || !self.pending.is_empty() {
            return Vec::new();
        }
        let start = cursor.map_or(std::ops::Bound::Unbounded, std::ops::Bound::Excluded);
        self.receipts
            .range((start, std::ops::Bound::Unbounded))
            .map(|(_, receipt)| receipt)
            .take(limit.min(64))
            .cloned()
            .collect()
    }

    /// Called inside the same guard after pending recovery and before local
    /// history deletion. Cancels related immutable retry/status metadata. The
    /// host must retain its emitted/erasure bookkeeping to prevent re-decrypt.
    pub(crate) fn cancel(
        &mut self,
        conversation: ConversationId,
        id: EventId,
    ) -> Result<bool, LogError> {
        self.sync_replacement()?;
        if !self.pending.is_empty() {
            return Err(invalid("recover delivery before erasing history"));
        }
        if !self
            .messages
            .get(&id)
            .is_some_and(|m| m.conversation == conversation)
            && !self
                .completed
                .get(&id)
                .is_some_and(|m| m.conversation == conversation)
            && !self
                .receipt_scopes
                .contains_key(&(*conversation.as_bytes(), id))
        {
            self.outbox.sync()?;
            return Ok(false);
        }
        self.install_record(OutboxRecord::Cancel(conversation, id))?;
        Ok(true)
    }

    pub(crate) fn sync_replacement(&mut self) -> Result<(), LogError> {
        if self.needs_sync {
            self.journal.sync()?;
            self.outbox.sync()?;
            self.needs_sync = false;
        }
        Ok(())
    }

    fn install_record(&mut self, record: OutboxRecord) -> Result<(), LogError> {
        self.validate_record(&record)?;
        if self.record_installed(&record)? {
            return self.outbox.sync();
        }
        self.ensure_outbox_space(&record)?;
        self.outbox.append_durable(&record)?;
        self.outbox_records += 1;
        self.apply_record(record)
    }

    fn record_installed(&self, record: &OutboxRecord) -> Result<bool, LogError> {
        match record {
            OutboxRecord::Request(request) => self.requests.installed(request),
            OutboxRecord::FileComplete(id, final_chunk) => {
                if self
                    .files
                    .get(id)
                    .is_none_or(|file| file.completion_binding.is_none())
                {
                    return Err(invalid("file completion binding unavailable"));
                }
                match self.file_completions.get(id) {
                    Some(existing) if existing != final_chunk => {
                        Err(invalid("conflicting file completion"))
                    }
                    Some(_) => Ok(true),
                    None => Ok(false),
                }
            }
            OutboxRecord::FileCard(file) => {
                if let Some(existing) = self.files.get(&file.id) {
                    if existing != file {
                        return Err(invalid("conflicting immutable file card"));
                    }
                    return Ok(true);
                }
                Ok(false)
            }
            OutboxRecord::RetireFileDestination(id, original) => {
                if !self.files.get(id).is_some_and(|file| {
                    file.destinations
                        .iter()
                        .any(|d| d.binding.event_id == *original)
                }) {
                    return Err(invalid("unknown file destination"));
                }
                Ok(!self.active_files.contains(&(*id, *original)))
            }
            OutboxRecord::ErasedFile(conversation, original) => {
                Ok(self.file_erased(*conversation, *original))
            }
            OutboxRecord::FinishedBoundReceipt(receipt, device) => {
                if let Some(existing) = self
                    .completed_receipt_devices
                    .get(&receipt.original_event_id)
                {
                    if existing != device {
                        return Err(invalid("conflicting completed receipt device"));
                    }
                    return self.record_installed(&OutboxRecord::FinishedReceipt(receipt.clone()));
                }
                Ok(false)
            }
            OutboxRecord::Message(message) => match self.messages.get(&message.logical_id) {
                Some(existing) if message.extends(existing) => Ok(false),
                Some(existing) if existing != message => {
                    Err(invalid("conflicting delivery metadata"))
                }
                Some(_) => Ok(true),
                None => Ok(false),
            },
            OutboxRecord::Receipt(receipt) => {
                match self.receipts.get(&receipt.destination.event.id) {
                    Some(existing) if existing != receipt.as_ref() => {
                        Err(invalid("conflicting receipt metadata"))
                    }
                    Some(_) => Ok(true),
                    None => {
                        if let Some(completed) =
                            self.completed_receipts.get(&receipt.original_event_id)
                        {
                            if *completed != CompletedReceipt::from(receipt.as_ref()) {
                                return Err(invalid("conflicting completed receipt metadata"));
                            }
                            return Ok(true);
                        }
                        if self.receipt_events.contains_key(&receipt.original_event_id) {
                            return Err(invalid("duplicate original receipt metadata"));
                        }
                        Ok(false)
                    }
                }
            }
            OutboxRecord::Delivered(message)
            | OutboxRecord::TimedDelivery(message, _)
            | OutboxRecord::DeliveryHistory(message, _, _) => {
                match self.completed.get(&message.logical_id) {
                    Some(existing) if existing != message => {
                        Err(invalid("conflicting completed delivery metadata"))
                    }
                    Some(_) => Ok(true),
                    None => Ok(false),
                }
            }
            OutboxRecord::FinishedReceipt(receipt) => {
                match self.completed_receipts.get(&receipt.original_event_id) {
                    Some(existing) if existing != receipt => {
                        Err(invalid("conflicting completed receipt metadata"))
                    }
                    Some(_) => Ok(true),
                    None => Ok(false),
                }
            }
            _ => Ok(false),
        }
    }

    fn apply_record(&mut self, record: OutboxRecord) -> Result<(), LogError> {
        if self.record_installed(&record)? {
            return Ok(());
        }
        let additional = match &record {
            OutboxRecord::DeliveryHistory(_, _, times) if times.len() <= 7 => times.clone(),
            OutboxRecord::DeliveryHistory(..) => return Err(invalid("too many delivery clocks")),
            _ => Vec::new(),
        };
        let timing = match &record {
            OutboxRecord::TimedDelivery(_, time)
            | OutboxRecord::TimedRetirement(_, _, time)
            | OutboxRecord::DeliveryHistory(_, time, _) => Some(*time),
            _ => None,
        };
        let changed = match &record {
            OutboxRecord::Message(m) => Some(m.logical_id),
            OutboxRecord::Delivered(m)
            | OutboxRecord::TimedDelivery(m, _)
            | OutboxRecord::DeliveryHistory(m, _, _) => Some(m.logical_id),
            OutboxRecord::TimedRetirement(id, _, _)
            | OutboxRecord::RetireDestination(id, _)
            | OutboxRecord::Cancel(_, id) => Some(*id),
            _ => None,
        };
        if let Some(id) = changed {
            // A changed completion or destination can make the very next
            // queued receipt relevant, including within this same receive turn.
            self.deferred_receipts.retain_targets(|key| {
                key.as_ref()
                    .is_none_or(|target| target.logical != id && target.owner != Some(id))
            });
            if let Some(m) = self.messages.get(&id) {
                if let Some(account) = &m.recipient_account
                    && m.conversation
                        == super::conversation::account_conversation_id(&m.sender_account, account)
                    && m.destinations
                        .first()
                        .is_some_and(|d| d.event.kind == EventKind::Message)
                {
                    self.pending_accounts
                        .remove(&(account.clone(), m.wall_clock, id));
                }
                for d in &m.destinations {
                    self.retry_by_device.remove(&(
                        d.device.ed25519_pub,
                        d.device.x25519_pub,
                        m.wall_clock,
                        d.event.id,
                    ));
                    self.work_events.remove(&d.event.id);
                }
            }
            if let Some(m) = self.completed.get(&id) {
                for d in &m.remaining {
                    self.retry_by_device.remove(&(
                        d.device.ed25519_pub,
                        d.device.x25519_pub,
                        m.wall_clock,
                        d.event_id,
                    ));
                    self.work_events.remove(&d.event_id);
                }
            }
            #[cfg(test)]
            self.active_work.remove(&id);
        }
        match record {
            OutboxRecord::Request(request) => self.requests.install(request),
            OutboxRecord::FileComplete(id, final_chunk) => {
                let file = self
                    .files
                    .get(&id)
                    .ok_or_else(|| invalid("unknown completed file"))?;
                self.completion_index
                    .entry((*file.file_conversation.as_bytes(), final_chunk))
                    .or_default()
                    .insert(id);
                self.file_completions.insert(id, final_chunk);
            }
            OutboxRecord::FileCard(file) => {
                self.check_file_slot(&file)?;
                self.file_conversations
                    .entry(*file.file_conversation.as_bytes())
                    .or_default()
                    .insert(file.id);
                for destination in &file.destinations {
                    if destination.active {
                        self.active_files
                            .insert((file.id, destination.binding.event_id));
                    }
                }
                self.files.insert(file.id, file);
            }
            OutboxRecord::RetireFileDestination(id, original) => {
                if let Some(file) = self.files.get_mut(&id)
                    && let Some(destination) = file
                        .destinations
                        .iter_mut()
                        .find(|d| d.binding.event_id == original)
                {
                    destination.active = false;
                }
                self.active_files.remove(&(id, original));
            }
            OutboxRecord::ErasedFile(conversation, original) => {
                self.apply_record(OutboxRecord::Cancel(conversation, original))?;
                if self
                    .files
                    .get(&original)
                    .is_some_and(|file| file.conversation == conversation)
                {
                    let file = self.files.remove(&original).expect("checked file");
                    if let Some(ids) = self
                        .file_conversations
                        .get_mut(file.file_conversation.as_bytes())
                    {
                        ids.remove(&original);
                        if ids.is_empty() {
                            self.file_conversations
                                .remove(file.file_conversation.as_bytes());
                        }
                    }
                    for destination in file.destinations {
                        self.active_files
                            .remove(&(original, destination.binding.event_id));
                    }
                }
                self.erased_files
                    .insert((*conversation.as_bytes(), original));
                self.erased_manifest_events.insert(original);
            }
            OutboxRecord::Message(message) => {
                if self.completed.contains_key(&message.logical_id) {
                    return Err(invalid("completed delivery cannot regress"));
                }
                if self
                    .validated_outbox_owner
                    .as_ref()
                    .is_some_and(|(own, account)| !message.belongs_to(own, account))
                {
                    self.validated_outbox_owner = None;
                }
                let known = self
                    .messages
                    .get(&message.logical_id)
                    .map_or(0, |m| m.destinations.len());
                if message.wall_clock >= super::node::now_millis().saturating_sub(RETRY_WINDOW_MS) {
                    for d in message.destinations.iter().skip(known).filter(|d| {
                        d.receipt_eligible
                            && d.event.kind == EventKind::Message
                            && d.account.is_some()
                            && d.account == message.recipient_account
                    }) {
                        self.mailbox_retries.schedule(
                            d.event.id,
                            std::time::Instant::now(),
                            std::time::Duration::from_secs(3),
                        );
                    }
                }
                self.messages.insert(message.logical_id, message);
            }
            OutboxRecord::Receipt(receipt) => {
                self.index_receipt(
                    receipt.conversation,
                    receipt.logical_id,
                    receipt.original_event_id,
                );
                self.receipt_events
                    .insert(receipt.original_event_id, receipt.destination.event.id);
                if self
                    .validated_outbox_owner
                    .as_ref()
                    .is_some_and(|(own, _)| !receipt.belongs_to(own))
                {
                    self.validated_outbox_owner = None;
                }
                self.receipts.insert(receipt.destination.event.id, *receipt);
            }
            OutboxRecord::Delivered(completed)
            | OutboxRecord::TimedDelivery(completed, _)
            | OutboxRecord::DeliveryHistory(completed, _, _) => {
                if let Some(message) = self.messages.get(&completed.logical_id) {
                    let expected = CompletedDelivery::from(message);
                    if expected.conversation != completed.conversation
                        || expected.wall_clock != completed.wall_clock
                        || (!completed.remaining.is_empty()
                            && expected.recipient_account != completed.recipient_account)
                        || completed
                            .remaining
                            .iter()
                            .any(|d| !expected.remaining.contains(d))
                    {
                        return Err(invalid("conflicting completed delivery metadata"));
                    }
                }
                if let Some(message) = self.messages.get(&completed.logical_id) {
                    for destination in &message.destinations {
                        if !completed
                            .remaining
                            .iter()
                            .any(|d| d.event_id == destination.event.id)
                        {
                            self.mailbox_retries.remove(destination.event.id);
                            self.first_attempts.remove(&destination.event.id);
                            self.ready_destinations.remove(&destination.event.id);
                        }
                    }
                } else if !self.files.contains_key(&completed.logical_id)
                    && completed.wall_clock
                        >= super::node::now_millis().saturating_sub(RETRY_WINDOW_MS)
                {
                    // A compacted outbox starts with completed references, without the
                    // original Message record that normally arms each mailbox retry.
                    for d in &completed.remaining {
                        if d.receipt_eligible
                            && d.account.is_some()
                            && d.account == completed.recipient_account
                        {
                            self.mailbox_retries.schedule(
                                d.event_id,
                                std::time::Instant::now(),
                                std::time::Duration::from_secs(3),
                            );
                        }
                    }
                }
                self.messages.remove(&completed.logical_id);
                let mut completed = completed;
                completed.timing = timing;
                completed.additional = additional;
                self.completed.insert(completed.logical_id, completed);
            }
            OutboxRecord::TimedRetirement(id, event, _)
            | OutboxRecord::RetireDestination(id, event) => {
                let completed = self
                    .completed
                    .get_mut(&id)
                    .ok_or_else(|| invalid("unknown completed delivery"))?;
                self.mailbox_retries.remove(event);
                self.first_attempts.remove(&event);
                self.ready_destinations.remove(&event);
                if let Some(time) = timing
                    && completed.additional.len() < 7
                    && completed
                        .remaining
                        .iter()
                        .any(|d| d.event_id == event && d.receipt_eligible)
                {
                    completed.additional.push(time);
                }
                completed.remaining.retain(|d| d.event_id != event);
                if completed.remaining.is_empty() {
                    completed.recipient_account = None;
                }
            }
            OutboxRecord::FinishedBoundReceipt(completed, device) => {
                let original = completed.original_event_id;
                self.apply_record(OutboxRecord::FinishedReceipt(completed))?;
                self.completed_receipt_devices.insert(original, device);
            }
            OutboxRecord::FinishedReceipt(completed) => {
                if let Some(receipt) = self.receipts.get(&completed.receipt_event_id)
                    && CompletedReceipt::from(receipt) != completed
                {
                    return Err(invalid("conflicting completed receipt metadata"));
                }
                self.receipts.remove(&completed.receipt_event_id);
                self.receipt_events.remove(&completed.original_event_id);
                self.index_receipt(
                    completed.conversation,
                    completed.logical_id,
                    completed.original_event_id,
                );
                self.completed_receipts
                    .insert(completed.original_event_id, completed);
            }
            OutboxRecord::Cancel(conversation, id) => {
                if self
                    .files
                    .get(&id)
                    .is_some_and(|file| file.conversation == conversation)
                {
                    self.remove_file_completion(id);
                }
                if let Some(file) = self
                    .files
                    .get_mut(&id)
                    .filter(|file| file.conversation == conversation)
                {
                    file.completion_binding = None;
                    for destination in &mut file.destinations {
                        destination.active = false;
                        self.active_files
                            .remove(&(id, destination.binding.event_id));
                    }
                }
                if self
                    .messages
                    .get(&id)
                    .is_some_and(|m| m.conversation == conversation)
                    && let Some(message) = self.messages.remove(&id)
                {
                    for d in message.destinations {
                        self.mailbox_retries.remove(d.event.id);
                        self.first_attempts.remove(&d.event.id);
                        self.ready_destinations.remove(&d.event.id);
                    }
                }
                if self
                    .completed
                    .get(&id)
                    .is_some_and(|m| m.conversation == conversation)
                    && let Some(message) = self.completed.remove(&id)
                {
                    for d in message.remaining {
                        self.mailbox_retries.remove(d.event_id);
                        self.first_attempts.remove(&d.event_id);
                        self.ready_destinations.remove(&d.event_id);
                    }
                }
                let originals = self
                    .receipt_scopes
                    .get(&(*conversation.as_bytes(), id))
                    .cloned()
                    .unwrap_or_default();
                for original in originals {
                    let active = self
                        .receipt_events
                        .remove(&original)
                        .and_then(|ack| self.receipts.remove(&ack));
                    let completed = self.completed_receipts.remove(&original);
                    self.completed_receipt_devices.remove(&original);
                    let binding = active
                        .map(|r| (r.conversation, r.logical_id))
                        .or_else(|| completed.map(|r| (r.conversation, r.logical_id)));
                    if let Some((scope, logical)) = binding {
                        for key in [(*scope.as_bytes(), logical), (*scope.as_bytes(), original)] {
                            if let Some(ids) = self.receipt_scopes.get_mut(&key) {
                                ids.remove(&original);
                                if ids.is_empty() {
                                    self.receipt_scopes.remove(&key);
                                }
                            }
                        }
                    }
                }
            }
        }
        if let Some(id) = changed {
            if let Some(m) = self.messages.get(&id) {
                if let Some(account) = &m.recipient_account
                    && m.conversation
                        == super::conversation::account_conversation_id(&m.sender_account, account)
                    && m.destinations
                        .first()
                        .is_some_and(|d| d.event.kind == EventKind::Message)
                {
                    self.pending_accounts
                        .insert((account.clone(), m.wall_clock, id));
                }
                for d in &m.destinations {
                    self.retry_by_device.insert((
                        d.device.ed25519_pub,
                        d.device.x25519_pub,
                        m.wall_clock,
                        d.event.id,
                    ));
                    self.work_events.insert(d.event.id, id);
                }
            }
            if let Some(m) = self.completed.get(&id) {
                for d in &m.remaining {
                    self.retry_by_device.insert((
                        d.device.ed25519_pub,
                        d.device.x25519_pub,
                        m.wall_clock,
                        d.event_id,
                    ));
                    self.work_events.insert(d.event_id, id);
                }
            }
            #[cfg(test)]
            if self
                .messages
                .get(&id)
                .is_some_and(OutgoingDelivery::has_transport_work)
                || self.completed_work(id).is_some()
            {
                self.active_work.insert(id);
            } else {
                self.destination_cursors.remove(&id);
            }
        }
        if self.messages.len() > self.limits.messages
            || self.receipts.len() > self.limits.receipts
            || self.completed.len() > self.limits.completed
            || self.completed_receipts.len() > self.limits.completed_receipts
            || self.files.len().saturating_add(self.erased_files.len())
                > self.limits.completed_receipts
        {
            return Err(invalid("delivery capacity exhausted"));
        }
        Ok(())
    }

    fn index_receipt(&mut self, conversation: ConversationId, logical: EventId, original: EventId) {
        for key in [
            (*conversation.as_bytes(), logical),
            (*conversation.as_bytes(), original),
        ] {
            self.receipt_scopes.entry(key).or_default().insert(original);
        }
    }

    fn ensure_outbox_space(&mut self, record: &OutboxRecord) -> Result<(), LogError> {
        let mut size = bincode::serialized_size(record)
            .map_err(|_| invalid("delivery encoding"))?
            .saturating_add(FRAME_OVERHEAD);
        // Each accepted row already reserves its cancellation record. A valid
        // cancellation releases at least this much future debt; avoid scanning
        // every other row during a local bulk erase. Compaction still handles
        // physical byte/record thresholds through the ordinary fallback below.
        if let OutboxRecord::Cancel(conversation, id) = record {
            let valid_scope = self
                .messages
                .get(id)
                .is_some_and(|m| m.conversation == *conversation)
                || self
                    .completed
                    .get(id)
                    .is_some_and(|m| m.conversation == *conversation)
                || self
                    .receipt_scopes
                    .contains_key(&(*conversation.as_bytes(), *id));
            if valid_scope
                && !self.needs_sync
                && self.pending.is_empty()
                && self.outbox_path.metadata()?.len().saturating_add(size)
                    <= self.limits.outbox_bytes
                && self.outbox_records.saturating_add(1) <= self.limits.max_outbox_records()
            {
                return Ok(());
            }
        }
        // A reserved completion consumes its own future slot. Only exact live
        // bindings qualify: imported legacy rows have no reservation to spend.
        let erased_card = match record {
            OutboxRecord::ErasedFile(conversation, id) => self
                .files
                .get(id)
                .filter(|file| file.conversation == *conversation),
            _ => None,
        };
        let retired_work = match record {
            OutboxRecord::RetireFileDestination(id, original) => {
                usize::from(self.active_files.contains(&(*id, *original)))
            }
            _ => 0,
        };
        let file_debt = self
            .files
            .len()
            .saturating_sub(usize::from(erased_card.is_some()));
        let completion_debt = self
            .files
            .values()
            .filter(|file| {
                file.completion_binding.is_some()
                    && !self.file_completions.contains_key(&file.id)
                    && erased_card.is_none_or(|erased| erased.id != file.id)
                    && !matches!(record, OutboxRecord::FileComplete(id, _) if *id == file.id)
            })
            .count();
        let work_debt = self
            .active_files
            .len()
            .saturating_sub(retired_work)
            .saturating_sub(erased_card.map_or(0, |file| {
                file.destinations.iter().filter(|d| d.active).count()
            }));
        let mut reserved_records = 1usize;
        for request in self.pending.iter().filter_map(|t| t.request()) {
            let metadata = OutboxRecord::Request(request.clone());
            if !matches!(record, OutboxRecord::Request(current) if current.request_id == request.request_id)
                && !self.record_installed(&metadata)?
            {
                size = size
                    .saturating_add(
                        bincode::serialized_size(&metadata)
                            .map_err(|_| invalid("request encoding"))?,
                    )
                    .saturating_add(FRAME_OVERHEAD);
                reserved_records = reserved_records.saturating_add(1);
            }
        }
        reserved_records = reserved_records
            .saturating_add(file_debt)
            .saturating_add(completion_debt)
            .saturating_add(work_debt);
        if let OutboxRecord::FileCard(file) = record {
            reserved_records = reserved_records
                .saturating_add(file.destinations.len())
                .saturating_add(1 + usize::from(file.completion_binding.is_some()));
        }
        for tx in &self.pending {
            if let DeliveryTransaction::OutgoingManifest { file, .. }
            | DeliveryTransaction::IncomingManifest { file, .. } = tx.body()
            {
                let pending_file = OutboxRecord::FileCard(file.clone());
                if !self.record_installed(&pending_file)?
                    && !matches!(record, OutboxRecord::FileCard(current) if current.id == file.id)
                {
                    size = size.saturating_add(
                        bincode::serialized_size(&pending_file)
                            .map_err(|_| invalid("delivery encoding"))?
                            .saturating_add(FRAME_OVERHEAD),
                    );
                    reserved_records = reserved_records.saturating_add(1);
                    size = size.saturating_add(
                        100 + (file.destinations.len() as u64).saturating_mul(100)
                            + u64::from(file.completion_binding.is_some()) * 100,
                    );
                    reserved_records = reserved_records.saturating_add(
                        1 + file.destinations.len()
                            + usize::from(file.completion_binding.is_some()),
                    );
                }
            }
            if let Some(pending_record) = metadata_for(tx) {
                if same_metadata_key(record, &pending_record)
                    || self.record_installed(&pending_record)?
                {
                    continue;
                }
                size = size.saturating_add(
                    bincode::serialized_size(&pending_record)
                        .map_err(|_| invalid("delivery encoding"))?
                        .saturating_add(FRAME_OVERHEAD),
                );
                reserved_records = reserved_records.saturating_add(1);
            }
        }
        // Accepted work always retains room for status completion and local
        // cancellation, even at the configured byte cap. This is logical
        // capacity reservation; filesystem failures still surface normally.
        let delivered_size = bincode::serialized_size(&OutboxRecord::TimedDelivery(
            CompletedDelivery {
                timing: None,
                additional: Vec::new(),
                logical_id: EventId::new([0; 32]),
                conversation: ConversationId::new([0; 32]),
                wall_clock: 0,
                recipient_account: None,
                remaining: Vec::new(),
            },
            DeliveryTiming {
                confirmed_at: 0,
                receipt_received_at: 0,
            },
        ))
        .map_err(|_| invalid("delivery encoding"))?
        .saturating_add(FRAME_OVERHEAD);
        let cancel_size = bincode::serialized_size(&OutboxRecord::Cancel(
            ConversationId::new([0; 32]),
            EventId::new([0; 32]),
        ))
        .map_err(|_| invalid("delivery encoding"))?
        .saturating_add(FRAME_OVERHEAD);
        let finished_size =
            bincode::serialized_size(&OutboxRecord::FinishedReceipt(CompletedReceipt {
                logical_id: EventId::new([0; 32]),
                original_event_id: EventId::new([0; 32]),
                receipt_event_id: EventId::new([0; 32]),
                conversation: ConversationId::new([0; 32]),
                wall_clock: 0,
                destination_account: Some("0".repeat(32)),
            }))
            .map_err(|_| invalid("delivery encoding"))?
            .saturating_add(FRAME_OVERHEAD)
            .saturating_add(64);
        let mut messages: BTreeMap<EventId, DeliveryStatus> = self
            .messages
            .keys()
            .map(|id| (*id, DeliveryStatus::Awaiting))
            .collect();
        messages.extend(
            self.completed
                .keys()
                .map(|id| (*id, DeliveryStatus::Delivered)),
        );
        let mut receipts: BTreeMap<EventId, &ReceiptDelivery> = self
            .receipts
            .iter()
            .map(|(id, receipt)| (*id, receipt))
            .collect();
        let mut completed_receipts: BTreeMap<EventId, &CompletedReceipt> = self
            .completed_receipts
            .iter()
            .map(|(id, receipt)| (*id, receipt))
            .collect();
        for tx in &self.pending {
            match tx.body() {
                DeliveryTransaction::Outgoing { message, .. }
                | DeliveryTransaction::OutgoingManifest { message, .. }
                    if message.has_transport_work() =>
                {
                    messages
                        .entry(message.logical_id)
                        .or_insert(DeliveryStatus::Awaiting);
                }
                DeliveryTransaction::Incoming {
                    receipt: Some(receipt),
                    ..
                }
                | DeliveryTransaction::IncomingManifest {
                    receipt: Some(receipt),
                    ..
                } => {
                    receipts
                        .entry(receipt.destination.event.id)
                        .or_insert(receipt.as_ref());
                }
                _ => {}
            }
        }
        match record {
            OutboxRecord::Message(message) => {
                messages
                    .entry(message.logical_id)
                    .or_insert(DeliveryStatus::Awaiting);
            }
            OutboxRecord::Receipt(receipt) => {
                receipts
                    .entry(receipt.destination.event.id)
                    .or_insert(receipt.as_ref());
            }
            OutboxRecord::Delivered(message)
            | OutboxRecord::TimedDelivery(message, _)
            | OutboxRecord::DeliveryHistory(message, _, _) => {
                messages.insert(message.logical_id, DeliveryStatus::Delivered);
            }
            OutboxRecord::FinishedReceipt(receipt)
            | OutboxRecord::FinishedBoundReceipt(receipt, _) => {
                receipts.remove(&receipt.receipt_event_id);
                completed_receipts.insert(receipt.original_event_id, receipt);
            }
            OutboxRecord::Cancel(conversation, id) => {
                if self
                    .messages
                    .get(id)
                    .is_some_and(|m| m.conversation == *conversation)
                    || self
                        .completed
                        .get(id)
                        .is_some_and(|m| m.conversation == *conversation)
                {
                    messages.remove(id);
                }
                receipts.retain(|_, receipt| {
                    receipt.conversation != *conversation
                        || (receipt.logical_id != *id && receipt.original_event_id != *id)
                });
                completed_receipts.retain(|_, receipt| {
                    receipt.conversation != *conversation
                        || (receipt.logical_id != *id && receipt.original_event_id != *id)
                });
            }
            OutboxRecord::TimedRetirement(..)
            | OutboxRecord::RetireDestination(_, _)
            | OutboxRecord::FileCard(_)
            | OutboxRecord::RetireFileDestination(_, _)
            | OutboxRecord::FileComplete(_, _)
            | OutboxRecord::ErasedFile(_, _)
            | OutboxRecord::Request(_) => {}
        }
        let future_bytes = messages
            .values()
            .map(|status| {
                if *status == DeliveryStatus::Awaiting {
                    delivered_size + cancel_size
                } else {
                    cancel_size
                }
            })
            .sum::<u64>()
            .saturating_add((cancel_size + finished_size).saturating_mul(receipts.len() as u64))
            .saturating_add(cancel_size.saturating_mul(completed_receipts.len() as u64));
        let retire_size = bincode::serialized_size(&OutboxRecord::TimedRetirement(
            EventId::new([0; 32]),
            EventId::new([0; 32]),
            DeliveryTiming {
                confirmed_at: 0,
                receipt_received_at: 0,
            },
        ))
        .map_err(|_| invalid("delivery encoding"))?
        .saturating_add(FRAME_OVERHEAD);
        let mut work: BTreeMap<EventId, (bool, Vec<DeliveryReference>)> = self
            .messages
            .values()
            .map(|m| (m.logical_id, (true, CompletedDelivery::from(m).remaining)))
            .collect();
        work.extend(
            self.completed
                .values()
                .filter(|m| !m.remaining.is_empty())
                .map(|m| (m.logical_id, (false, m.remaining.clone()))),
        );
        for tx in &self.pending {
            if let DeliveryTransaction::Outgoing { message, .. }
            | DeliveryTransaction::OutgoingManifest { message, .. } = tx.body()
                && message.has_transport_work()
            {
                work.entry(message.logical_id)
                    .or_insert_with(|| (true, CompletedDelivery::from(message).remaining));
            }
        }
        match record {
            OutboxRecord::Message(m) => {
                work.insert(m.logical_id, (true, CompletedDelivery::from(m).remaining));
            }
            OutboxRecord::Delivered(m)
            | OutboxRecord::TimedDelivery(m, _)
            | OutboxRecord::DeliveryHistory(m, _, _) => {
                work.insert(m.logical_id, (false, m.remaining.clone()));
            }
            OutboxRecord::TimedRetirement(id, event, _)
            | OutboxRecord::RetireDestination(id, event) => {
                if let Some((_, refs)) = work.get_mut(id) {
                    refs.retain(|r| r.event_id != *event);
                }
            }
            OutboxRecord::Cancel(_, id) if !messages.contains_key(id) => {
                work.remove(id);
            }
            _ => {}
        }
        let mut fanout_bytes = 0u64;
        for (awaiting, refs) in work.values() {
            if *awaiting && refs.len() > 1 {
                // Initial confirmation contains compact remaining refs plus the
                // recipient account; reserve the worst case before acceptance.
                fanout_bytes = fanout_bytes
                    .saturating_add(
                        bincode::serialized_size(refs).map_err(|_| invalid("delivery encoding"))?,
                    )
                    .saturating_add(48);
            }
            let retire_count = if *awaiting {
                refs.len().saturating_sub(1)
            } else {
                refs.len()
            };
            fanout_bytes =
                fanout_bytes.saturating_add(retire_size.saturating_mul(retire_count as u64));
        }
        size = size
            .saturating_add(future_bytes)
            .saturating_add(fanout_bytes);
        // Every live card reserves permanent erasure and each chunk destination
        // reserves retirement. Tombstones never expire or get evicted.
        size = size
            .saturating_add((file_debt as u64).saturating_mul(100))
            .saturating_add((completion_debt as u64).saturating_mul(100))
            .saturating_add((work_debt as u64).saturating_mul(100));
        if let OutboxRecord::FileCard(file) = record {
            size = size.saturating_add(
                100 + (file.destinations.len() as u64).saturating_mul(100)
                    + u64::from(file.completion_binding.is_some()) * 100,
            );
        }
        let max_records = self.limits.max_outbox_records();
        if self.outbox_path.metadata()?.len().saturating_add(size) <= self.limits.outbox_bytes
            && self.outbox_records.saturating_add(reserved_records) <= max_records
        {
            return Ok(());
        }
        let mut snapshot = Vec::new();
        snapshot.extend(self.requests.snapshot().map(OutboxRecord::Request));
        snapshot.extend(self.files.values().cloned().map(OutboxRecord::FileCard));
        snapshot.extend(
            self.file_completions
                .iter()
                .map(|(id, final_chunk)| OutboxRecord::FileComplete(*id, *final_chunk)),
        );
        snapshot.extend(
            self.erased_files
                .iter()
                .map(|(conv, id)| OutboxRecord::ErasedFile(ConversationId::new(*conv), *id)),
        );
        snapshot.extend(self.messages.values().cloned().map(OutboxRecord::Message));
        snapshot.extend(self.completed.values().cloned().map(|m| match m.timing {
            Some(t) if !m.additional.is_empty() => {
                OutboxRecord::DeliveryHistory(m.clone(), t, m.additional)
            }
            Some(t) => OutboxRecord::TimedDelivery(m, t),
            None => OutboxRecord::Delivered(m),
        }));
        snapshot.extend(self.completed_receipts.values().map(|r| {
            self.completed_receipt_devices
                .get(&r.original_event_id)
                .map_or_else(
                    || OutboxRecord::FinishedReceipt(r.clone()),
                    |device| OutboxRecord::FinishedBoundReceipt(r.clone(), device.clone()),
                )
        }));
        snapshot.extend(
            self.receipts
                .values()
                .cloned()
                .map(Box::new)
                .map(OutboxRecord::Receipt),
        );
        let mut compact_size = HEADER_BYTES;
        for record in &snapshot {
            compact_size = compact_size.saturating_add(
                bincode::serialized_size(record)
                    .map_err(|_| invalid("delivery encoding"))?
                    .saturating_add(FRAME_OVERHEAD),
            );
        }
        if compact_size.saturating_add(size) > self.limits.outbox_bytes
            || snapshot.len().saturating_add(reserved_records) > max_records
        {
            return Err(invalid("delivery outbox capacity exhausted"));
        }
        self.outbox.rewrite(&snapshot)?;
        self.outbox_records = snapshot.len();
        self.needs_sync = true;
        self.sync_replacement()
    }

    fn check_counts(&self, additional: Option<&DeliveryTransaction>) -> Result<(), LogError> {
        let mut messages: HashSet<EventId> = self.messages.keys().copied().collect();
        let mut receipts: HashSet<EventId> = self.receipts.keys().copied().collect();
        let mut file_slots: HashSet<EventId> = self.files.keys().copied().collect();
        let mut file_work: HashSet<EventId> = self.active_files.iter().map(|(id, _)| *id).collect();
        for tx in self.pending.iter().chain(additional) {
            if let DeliveryTransaction::OutgoingManifest { file, .. }
            | DeliveryTransaction::IncomingManifest { file, .. } = tx.body()
            {
                file_slots.insert(file.id);
                if file.destinations.iter().any(|d| d.active) {
                    file_work.insert(file.id);
                }
            }
            match tx.body() {
                DeliveryTransaction::Outgoing { message, .. }
                | DeliveryTransaction::OutgoingManifest { message, .. }
                    if message.has_transport_work() =>
                {
                    messages.insert(message.logical_id);
                }
                DeliveryTransaction::Incoming {
                    receipt: Some(receipt),
                    ..
                }
                | DeliveryTransaction::IncomingManifest {
                    receipt: Some(receipt),
                    ..
                } => {
                    receipts.insert(receipt.destination.event.id);
                }
                _ => {}
            }
        }
        let completed_work = self
            .completed
            .values()
            .filter(|m| !m.remaining.is_empty())
            .count();
        let mut work_ids = messages.clone();
        work_ids.extend(
            self.completed
                .values()
                .filter(|m| !m.remaining.is_empty())
                .map(|m| m.logical_id),
        );
        work_ids.extend(file_work);
        if messages.len().saturating_add(completed_work) > self.limits.messages
            || work_ids.len() > self.limits.messages
            || file_slots.len().saturating_add(self.erased_files.len())
                > self.limits.completed_receipts
            || receipts.len() > self.limits.receipts
            || messages.len().saturating_add(self.completed.len()) > self.limits.completed
            || receipts.len().saturating_add(self.completed_receipts.len())
                > self.limits.completed_receipts
            || self.pending.len() + usize::from(additional.is_some()) > self.limits.transactions
        {
            return Err(invalid("delivery capacity exhausted"));
        }
        Ok(())
    }

    fn validate_record(&self, record: &OutboxRecord) -> Result<(), LogError> {
        #[cfg(test)]
        self.record_validations
            .set(self.record_validations.get() + 1);
        match record {
            OutboxRecord::FileCard(file) => {
                let mut ids = HashSet::new();
                let mut devices = HashSet::new();
                if file.file_conversation == file.conversation
                    || file.completion_binding.as_ref().is_some_and(|binding| {
                        !valid_account(&binding.owner_account)
                            || binding.certificate.as_ref().is_some_and(|cert| {
                                !cert.verify()
                                    || cert.device_ed25519_pub != binding.source.ed25519_pub
                            })
                    })
                    || file.chunk_count == 0
                    || file.destinations.len() > self.limits.destinations
                    || (!file.destinations.is_empty()
                        && file.final_chunk.is_none()
                        && file.transfer_mode.is_encrypted())
                    || file.destinations.iter().any(|d| {
                        !ids.insert(d.binding.event_id)
                            || !devices.insert(d.binding.device.ed25519_pub)
                            || d.binding
                                .account
                                .as_deref()
                                .is_some_and(|a| !valid_account(a))
                    })
                {
                    return Err(invalid("invalid immutable file metadata"));
                }
                Ok(())
            }
            OutboxRecord::Message(message) => self.validate_message(message),
            OutboxRecord::Receipt(receipt) => self.validate_destination(&receipt.destination),
            OutboxRecord::Delivered(completed)
            | OutboxRecord::TimedDelivery(completed, _)
            | OutboxRecord::DeliveryHistory(completed, _, _) => {
                let mut ids = HashSet::new();
                if completed.remaining.len() > self.limits.destinations
                    || completed
                        .recipient_account
                        .as_deref()
                        .is_some_and(|a| !valid_account(a))
                    || completed.remaining.iter().any(|r| {
                        !ids.insert(r.event_id)
                            || r.account.as_deref().is_some_and(|a| !valid_account(a))
                            || (r.receipt_eligible
                                && (r.account.is_none()
                                    || r.account != completed.recipient_account))
                    })
                {
                    return Err(invalid("invalid remaining fanout references"));
                }
                Ok(())
            }
            OutboxRecord::FinishedReceipt(receipt)
            | OutboxRecord::FinishedBoundReceipt(receipt, _) => {
                if receipt
                    .destination_account
                    .as_deref()
                    .is_none_or(|a| !valid_account(a))
                {
                    return Err(invalid("invalid completed receipt binding"));
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }

    fn validate_destination(&self, destination: &DeliveryDestination) -> Result<(), LogError> {
        if !matches!(
            destination.event.kind,
            EventKind::Message | EventKind::FileManifest
        ) || destination.event.ciphertext.len() > self.limits.payload_bytes
            || destination.event.parents.len() > 1024
            || !destination.event.verify_integrity()
            || !destination.event.verify_signature()
            || destination
                .account
                .as_deref()
                .is_some_and(|a| !valid_account(a))
            || (destination.receipt_eligible && destination.account.is_none())
        {
            return Err(invalid("invalid immutable delivery event"));
        }
        Ok(())
    }

    fn validate_message(&self, message: &OutgoingDelivery) -> Result<(), LogError> {
        if !valid_account(&message.sender_account)
            || message
                .recipient_account
                .as_deref()
                .is_some_and(|a| !valid_account(a))
            || (message.destinations.is_empty()
                && (message.recipient_account.as_deref() != Some(message.sender_account.as_str())
                    || message.conversation
                        != super::conversation::account_conversation_id(
                            &message.sender_account,
                            &message.sender_account,
                        )))
            || message.destinations.len() > self.limits.destinations
        {
            return Err(invalid("invalid delivery destinations"));
        }
        let mut devices = HashSet::new();
        let mut events = HashSet::new();
        let Some(first) = message.destinations.first() else {
            // Local account history needs no synthetic device event or ratchet.
            return Ok(());
        };
        let first_author = first.event.author;
        for destination in &message.destinations {
            self.validate_destination(destination)?;
            let author = destination.event.author.ed25519_pub();
            let mut pair = [*author, destination.device.ed25519_pub];
            pair.sort();
            let expected = super::conversation::dm_conversation_id(
                &PublicIdentity {
                    ed25519_pub: pair[0],
                    x25519_pub: [0; 32],
                },
                &PublicIdentity {
                    ed25519_pub: pair[1],
                    x25519_pub: [0; 32],
                },
            );
            if destination.event.author != first_author
                || *author == destination.device.ed25519_pub
                || destination.event.conversation_id != expected
                || !devices.insert(destination.device.ed25519_pub)
                || !events.insert(destination.event.id)
                || destination.event.wall_clock != message.wall_clock
                || (destination.receipt_eligible
                    && destination.account != message.recipient_account)
                || (destination.account.as_deref() == Some(message.sender_account.as_str())
                    && destination.receipt_eligible)
                || (message.recipient_account.is_some()
                    && destination.account != message.recipient_account
                    && destination.account.as_deref() != Some(message.sender_account.as_str()))
            {
                return Err(invalid("invalid delivery event binding"));
            }
        }
        Ok(())
    }

    fn validate_transaction(&self, tx: &DeliveryTransaction) -> Result<(), LogError> {
        if let DeliveryTransaction::AccountDeviceCopy(inner) = tx {
            let DeliveryTransaction::Outgoing {
                message,
                sent,
                ratchets,
            } = inner.as_ref()
            else {
                return Err(invalid("invalid account copy"));
            };
            if !self
                .messages
                .get(&message.logical_id)
                .is_some_and(|previous| message.extends(previous) || message == previous)
                || DmEnvelope::decode_ref(&sent.plaintext).is_none()
                || ratchets.len() != 1
            {
                return Err(invalid("unbound account copy"));
            }
            self.validate_message(message)?;
            let mut tail = message.clone();
            tail.destinations = vec![
                tail.destinations
                    .pop()
                    .ok_or_else(|| invalid("missing account destination"))?,
            ];
            return self.validate_outgoing_message(&tail, sent, ratchets);
        }
        if let Some((input, witness, body)) = tx.invitation_binding() {
            if self.profile.as_ref().is_some_and(|(_, profile)| {
                profile.device != witness.own.public()
                    || witness.own.account_id().as_deref() != Some(profile.account.as_str())
            }) {
                return Err(invalid("invitation belongs to another profile"));
            }
            group_invitation::validate_direct(input, witness, body)?;
        }
        // A file binding is executable only inside its original account/request
        // wrappers. Never treat a bare file wrapper as an ordinary local send.
        if tx.file_binding().is_some() && tx.group_operation().is_none() {
            return Err(invalid("group file requires original operation binding"));
        }
        if let Some(operation) = tx.group_operation() {
            self.validate_group_operation(tx, operation)?;
        }

        match tx.body() {
            DeliveryTransaction::AccountDeviceCopy(_)
            | DeliveryTransaction::Requested { .. }
            | DeliveryTransaction::GroupRequested { .. }
            | DeliveryTransaction::AccountGroupFile { .. }
            | DeliveryTransaction::AccountInvitation { .. } => {
                unreachable!()
            }
            DeliveryTransaction::ChannelMessageAction { .. } => {
                if tx.group_operation().is_none() || tx.request().is_none() {
                    Err(invalid(
                        "message action requires original operation binding",
                    ))
                } else {
                    Ok(())
                }
            }
            DeliveryTransaction::LegacyMemberLeave { witness, events } => {
                let [event] = events.as_slice() else {
                    return Err(invalid("invalid legacy leave effect count"));
                };
                if self.profile.as_ref().is_some_and(|(_, profile)| {
                    profile.device != witness.own.public()
                        || witness.own.account_id().as_deref() != Some(profile.account.as_str())
                }) {
                    return Err(invalid("legacy departure belongs to another profile"));
                }
                group_legacy_leave::validate_common(None, witness, event)
            }
            DeliveryTransaction::AccountSelfControl {
                input,
                witness,
                events,
            } => {
                let [event] = events.as_slice() else {
                    return Err(invalid("invalid self-control effect count"));
                };
                if self.profile.as_ref().is_some_and(|(_, profile)| {
                    profile.device != witness.own.public()
                        || witness.own.account_id().as_deref() != Some(profile.account.as_str())
                }) {
                    return Err(invalid("self-control belongs to another profile"));
                }
                group_self_control::validate_direct(*input, witness, event)
            }
            DeliveryTransaction::AccountOwnerControl {
                input,
                witness,
                events,
            } => {
                let [event] = events.as_slice() else {
                    return Err(invalid("invalid owner control effect count"));
                };
                if self.profile.as_ref().is_some_and(|(_, profile)| {
                    profile.device != witness.own.public()
                        || witness.own.account_id().as_deref() != Some(profile.account.as_str())
                }) {
                    return Err(invalid("owner control belongs to another profile"));
                }
                group_owner_control::validate_direct(input, witness, event)
            }
            DeliveryTransaction::ChannelControl { events } => {
                let operation = tx
                    .group_operation()
                    .ok_or_else(|| invalid("group control requires operation binding"))?;
                let [event] = events.as_slice() else {
                    return Err(invalid("invalid group control effect count"));
                };
                let control = super::channels::SimpleControl::from_event(event)
                    .ok_or_else(|| invalid("invalid group control payload"))?;
                let effect = match control {
                    super::channels::SimpleControl::Rename(name) => {
                        super::AccountGroupOperation::Rename { name }
                    }
                    super::channels::SimpleControl::HistoryPolicy(policy) => {
                        super::AccountGroupOperation::SetHistoryPolicy { policy }
                    }
                    super::channels::SimpleControl::Dissolve => {
                        super::AccountGroupOperation::Dissolve
                    }
                };
                if effect.kind() != operation.kind
                    || event.conversation_id != operation.group
                    || event.author.ed25519_pub() != &operation.executor.device.ed25519_pub
                    || event.seq == 0
                    || event.lamport == 0
                    || event.parents.is_empty()
                    || !event.verify_signed_event()
                    || !super::session::event_fits_frame(event)
                    || super::account_group::operations::journal::operation_digest(
                        event.conversation_id,
                        &effect,
                    ) != operation.digest
                {
                    return Err(invalid("invalid group control transaction"));
                }
                Ok(())
            }
            DeliveryTransaction::ChannelOutgoing {
                events,
                sent,
                senders,
            } => self.validate_channel_outgoing(events, sent, senders),
            DeliveryTransaction::OutgoingManifest {
                message,
                received,
                file,
            } => self.validate_outgoing_manifest(message, received, file),
            DeliveryTransaction::IncomingManifest {
                sender,
                original,
                received,
                receipt,
                file,
            } => self.validate_incoming_manifest(
                sender,
                original,
                received,
                receipt.as_deref(),
                file,
            ),
            DeliveryTransaction::Outgoing {
                message,
                sent,
                ratchets,
            } => self.validate_outgoing_message(message, sent, ratchets),
            DeliveryTransaction::Incoming {
                sender,
                original,
                ratchet,
                received,
                receipt,
            } => self.validate_incoming_message(
                sender,
                original,
                ratchet,
                received,
                receipt.as_deref(),
            ),
        }
    }

    fn validate_group_operation(
        &self,
        tx: &DeliveryTransaction,
        operation: &OperationReference,
    ) -> Result<(), LogError> {
        let Some(certificate) = operation.origin.account_cert.as_ref() else {
            return Err(invalid("group operation has no account binding"));
        };
        let DeliveryTransaction::GroupRequested { transaction, .. } = tx else {
            return Err(invalid("invalid group operation wrapper"));
        };
        let DeliveryTransaction::Requested {
            request,
            transaction,
        } = transaction.as_ref()
        else {
            return Err(invalid("invalid group operation request wrapper"));
        };
        let event = match transaction.as_ref() {
            DeliveryTransaction::ChannelControl { events } => {
                if operation.executor.role != super::AccountGroupRole::Owner {
                    return Err(invalid("invalid group control source role"));
                }
                match events.as_slice() {
                    [event] => event,
                    _ => return Err(invalid("invalid group control effect count")),
                }
            }
            DeliveryTransaction::ChannelOutgoing { events, sent, .. } => {
                group_message::validate(operation, request, transaction)?;
                if sent.plaintext.len() > self.limits.payload_bytes {
                    return Err(invalid("group message payload exceeds limit"));
                }
                events
                    .last()
                    .ok_or_else(|| invalid("missing group message effect"))?
            }
            DeliveryTransaction::AccountGroupFile {
                witness,
                transaction,
            } => {
                group_file::validate_bound(operation, request, witness, transaction)?;
                let DeliveryTransaction::ChannelOutgoing { events, sent, .. } =
                    transaction.as_ref()
                else {
                    return Err(invalid("invalid group file effect kind"));
                };
                if sent.plaintext.len() > self.limits.payload_bytes {
                    return Err(invalid("group file payload exceeds limit"));
                }
                events
                    .last()
                    .ok_or_else(|| invalid("missing group file effect"))?
            }
            DeliveryTransaction::AccountInvitation {
                input,
                witness,
                transaction,
            } => {
                group_invitation::validate_bound(operation, request, input, witness, transaction)?;
                let DeliveryTransaction::ChannelOutgoing { events, .. } = transaction.as_ref()
                else {
                    return Err(invalid("invalid invitation effect kind"));
                };
                events
                    .first()
                    .ok_or_else(|| invalid("missing invitation effect"))?
            }
            DeliveryTransaction::LegacyMemberLeave { witness, events } => {
                let [event] = events.as_slice() else {
                    return Err(invalid("invalid legacy leave effect count"));
                };
                group_legacy_leave::validate_common(Some(operation), witness, event)?;
                event
            }
            DeliveryTransaction::AccountSelfControl {
                input,
                witness,
                events,
            } => {
                let [event] = events.as_slice() else {
                    return Err(invalid("invalid self-control effect count"));
                };
                group_self_control::validate_bound(operation, *input, witness, event)?;
                event
            }
            DeliveryTransaction::AccountOwnerControl {
                input,
                witness,
                events,
            } => {
                let [event] = events.as_slice() else {
                    return Err(invalid("invalid owner control effect count"));
                };
                group_owner_control::validate_bound(operation, input, witness, event)?;
                event
            }
            DeliveryTransaction::ChannelMessageAction {
                input,
                witness,
                events,
                recall,
            } => {
                let [event] = events.as_slice() else {
                    return Err(invalid("invalid message action effect count"));
                };
                group_message_action::validate_bound(
                    operation,
                    request,
                    input,
                    witness,
                    event,
                    recall.as_ref(),
                )?;
                event
            }
            _ => return Err(invalid("invalid group operation effect kind")),
        };
        if !operation.valid(&certificate.account_ed25519_pub)
            || self.profile.as_ref().is_some_and(|(_, owner)| {
                owner.device != operation.executor.device
                    || owner.account
                        != crate::identity::account::AccountPublic {
                            ed25519_pub: certificate.account_ed25519_pub,
                        }
                        .account_id()
            })
            || request.request_id != *operation.id.as_bytes()
            || request.digest != operation.digest
            || request.message_id != event.id
            || request.destination
                != super::outgoing_message::MessageDestination::Channel(operation.group)
        {
            return Err(invalid("invalid group operation transaction binding"));
        }
        Ok(())
    }

    fn validate_channel_outgoing(
        &self,
        events: &[Event],
        sent: &SentEntry,
        senders: &[(u64, Vec<u8>)],
    ) -> Result<(), LogError> {
        let Some(last) = events.last() else {
            return Err(invalid("invalid channel transaction"));
        };
        let requires_invitation = events.len() > 2
            || senders.is_empty()
            || !matches!(
                last.kind,
                EventKind::Message | EventKind::FileManifest | EventKind::KeyRotation
            );
        if (requires_invitation && !super::join_history::valid_invitation_transaction(events))
            || last.conversation_id != sent.conversation
            || last.seq != sent.seq
            || (last.kind == EventKind::FileManifest
                && super::files::validated_manifest(&sent.plaintext).is_none())
            || events.iter().any(|e| {
                !e.verify_signature()
                    || !e.verify_integrity()
                    || !super::session::event_fits_frame(e)
            })
            || senders.iter().any(|(_, bytes)| {
                crate::channel::sender_key::SenderKey::deserialize(bytes).is_none()
            })
        {
            return Err(invalid("invalid channel transaction"));
        }
        Ok(())
    }

    fn validate_outgoing_manifest(
        &self,
        message: &OutgoingDelivery,
        received: &ReceivedEntry,
        file: &FileCard,
    ) -> Result<(), LogError> {
        self.validate_message(message)?;
        self.validate_record(&OutboxRecord::FileCard(file.clone()))?;
        let manifest = super::files::validated_manifest(&received.plaintext)
            .ok_or_else(|| invalid("invalid file manifest"))?;
        // On disk, pending transactions are decoded before profile binding.
        // Admission and replay require the bound owner; validate_owner also
        // checks this plaintext author before any projection on startup.
        let expected_from = if let Some(first) = message.destinations.first() {
            first.event.author.user_id()
        } else if self.profile.is_some() {
            self.outgoing_manifest_author(message)?.user_id()
        } else {
            received.from.clone()
        };
        if message
            .destinations
            .first()
            .is_some_and(|first| message.logical_id != first.event.id)
            || file.completion_binding.is_some()
            || file.id != message.logical_id
            || file.conversation != message.conversation
            || file.wall_clock != message.wall_clock
            || file.file_conversation != manifest.file_conv()
            || file.chunk_count != manifest.chunk_count()
            || file.destinations.len() != message.destinations.len()
            || file
                .destinations
                .iter()
                .zip(&message.destinations)
                .any(|(f, d)| {
                    !f.active
                        || f.binding.event_id != d.event.id
                        || f.binding.device != d.device
                        || f.binding.account != d.account
                        || f.binding.receipt_eligible != d.receipt_eligible
                })
            || received.event_id != message.logical_id
            || received.conversation != message.conversation
            || received.wall_clock != message.wall_clock
            || received.from != expected_from
            || message.destinations.iter().any(|d| {
                d.event.kind != EventKind::FileManifest
                    || !super::session::event_fits_frame(&d.event)
            })
            || received.plaintext.len() > self.limits.payload_bytes
        {
            return Err(invalid("invalid outgoing manifest transaction"));
        }
        Ok(())
    }

    fn validate_incoming_manifest(
        &self,
        sender: &PublicIdentity,
        original: &Event,
        received: &ReceivedEntry,
        receipt: Option<&ReceiptDelivery>,
        file: &FileCard,
    ) -> Result<(), LogError> {
        self.validate_record(&OutboxRecord::FileCard(file.clone()))?;
        let manifest = super::files::validated_manifest(&received.plaintext)
            .ok_or_else(|| invalid("invalid file manifest"))?;
        if original.kind != EventKind::FileManifest
            || file.completion_binding.as_ref().is_none_or(|binding| {
                binding.source != *sender
                    || self
                        .profile
                        .as_ref()
                        .is_some_and(|(_, owner)| binding.owner_account != owner.account)
            })
            || file.id != original.id
            || file.conversation != received.conversation
            || file.wall_clock != received.wall_clock
            || file.file_conversation != manifest.file_conv()
            || file.chunk_count != manifest.chunk_count()
            || !file.destinations.is_empty()
            || file.final_chunk.is_some()
            || !original.verify_integrity()
            || !original.verify_signature()
            || original.author.ed25519_pub() != &sender.ed25519_pub
            || !super::session::event_fits_frame(original)
            || received.event_id != original.id
            || received.wall_clock != original.wall_clock
            || received.from != sender.user_id()
            || received.plaintext.len() > self.limits.payload_bytes
        {
            return Err(invalid("invalid incoming manifest transaction"));
        }
        if let Some(receipt) = receipt {
            self.validate_destination(&receipt.destination)?;
            if receipt.destination.event.kind != EventKind::Message
                || receipt.original_event_id != original.id
                || receipt.logical_id != original.id
                || receipt.destination.device != *sender
                || receipt.destination.receipt_eligible
                || receipt.destination.account.is_none()
                || receipt.conversation != received.conversation
                || receipt.wall_clock != received.wall_clock
            {
                return Err(invalid("invalid manifest receipt binding"));
            }
        }
        Ok(())
    }

    fn validate_outgoing_message(
        &self,
        message: &OutgoingDelivery,
        sent: &SentEntry,
        ratchets: &[PreparedRatchet],
    ) -> Result<(), LogError> {
        self.validate_message(message)?;
        if message
            .destinations
            .iter()
            .any(|d| d.event.kind != EventKind::Message)
        {
            return Err(invalid("invalid message transaction kind"));
        }
        if sent.conversation != message.conversation
            || sent.wall_clock != message.wall_clock
            || sent.plaintext.len() > self.limits.payload_bytes
            || ratchets.len() != message.destinations.len()
        {
            return Err(invalid("invalid outgoing transaction"));
        }
        if let Some(envelope) = DmEnvelope::decode(&sent.plaintext) {
            if envelope.msg_id != *message.logical_id.as_bytes()
                || envelope.route.sender_account != message.sender_account
                || Some(envelope.route.recipient_account.as_str())
                    != message.recipient_account.as_deref()
                || message.conversation
                    != super::conversation::account_conversation_id(
                        &envelope.route.sender_account,
                        &envelope.route.recipient_account,
                    )
            {
                return Err(invalid("invalid outgoing logical binding"));
            }
        } else if message.destinations.len() != 1
            || message.logical_id != message.destinations[0].event.id
            || message.conversation != message.destinations[0].event.conversation_id
            || sent.seq != message.destinations[0].event.seq
        {
            return Err(invalid("invalid legacy delivery binding"));
        }
        for (prepared, destination) in ratchets.iter().zip(&message.destinations) {
            validate_prepared(
                prepared,
                &destination.device.user_id(),
                self.limits.payload_bytes,
            )?;
        }
        Ok(())
    }

    fn validate_incoming_message(
        &self,
        sender: &PublicIdentity,
        original: &Event,
        ratchet: &PreparedRatchet,
        received: &ReceivedEntry,
        receipt: Option<&ReceiptDelivery>,
    ) -> Result<(), LogError> {
        if original.kind != EventKind::Message
            || !original.verify_integrity()
            || !original.verify_signature()
            || original.author.ed25519_pub() != &sender.ed25519_pub
            || original.ciphertext.len() > self.limits.payload_bytes
            || original.parents.len() > 1024
            || received.event_id != original.id
            || received.wall_clock != original.wall_clock
            || received.plaintext.len() > self.limits.payload_bytes
            || received.from.len() > 64
        {
            return Err(invalid("invalid incoming transaction"));
        }
        let key = if ratchet.peer == super::dm_ratchet::sent_copy_key(sender) {
            let env = DmEnvelope::decode(&received.plaintext)
                .ok_or_else(|| invalid("missing sent copy envelope"))?;
            if env.route.sender_account == env.route.recipient_account
                || !env.body.starts_with(b"MTB1")
            {
                return Err(invalid("invalid sent copy"));
            }
            super::dm_ratchet::sent_copy_key(sender)
        } else {
            sender.user_id()
        };
        validate_prepared(ratchet, &key, self.limits.payload_bytes)?;
        let logical_id = match DmEnvelope::decode(&received.plaintext) {
            Some(envelope) => {
                if received.from != envelope.route.sender_account
                    || received.conversation
                        != super::conversation::account_conversation_id(
                            &envelope.route.sender_account,
                            &envelope.route.recipient_account,
                        )
                {
                    return Err(invalid("invalid incoming account history binding"));
                }
                EventId::new(envelope.msg_id)
            }
            None => {
                if received.from != original.author.user_id()
                    || received.conversation != original.conversation_id
                {
                    return Err(invalid("invalid incoming legacy history binding"));
                }
                original.id
            }
        };
        if let Some(receipt) = receipt {
            self.validate_destination(&receipt.destination)?;
            if receipt.original_event_id != original.id
                || receipt.logical_id != logical_id
                || receipt.destination.device != *sender
                || receipt.destination.receipt_eligible
                || receipt.destination.account.is_none()
                || receipt.destination.event.conversation_id == original.conversation_id
                || receipt.conversation != received.conversation
                || receipt.wall_clock != received.wall_clock
            {
                return Err(invalid("invalid receipt transaction binding"));
            }
        }
        Ok(())
    }
}

fn metadata_for(tx: &DeliveryTransaction) -> Option<OutboxRecord> {
    match tx.body() {
        DeliveryTransaction::AccountDeviceCopy(_)
        | DeliveryTransaction::Requested { .. }
        | DeliveryTransaction::GroupRequested { .. }
        | DeliveryTransaction::AccountGroupFile { .. }
        | DeliveryTransaction::AccountInvitation { .. } => {
            unreachable!()
        }
        DeliveryTransaction::ChannelOutgoing { .. }
        | DeliveryTransaction::ChannelControl { .. }
        | DeliveryTransaction::AccountSelfControl { .. }
        | DeliveryTransaction::LegacyMemberLeave { .. }
        | DeliveryTransaction::AccountOwnerControl { .. }
        | DeliveryTransaction::ChannelMessageAction { .. } => None,
        DeliveryTransaction::Outgoing { message, .. }
        | DeliveryTransaction::OutgoingManifest { message, .. } => {
            // A personal message with no known siblings has no transport work.
            // The WAL projects it into sent history without retaining an outbox
            // row or reserving remote delivery capacity indefinitely.
            message
                .has_transport_work()
                .then(|| OutboxRecord::Message(message.clone()))
        }
        DeliveryTransaction::Incoming { receipt, .. }
        | DeliveryTransaction::IncomingManifest { receipt, .. } => {
            receipt.clone().map(OutboxRecord::Receipt)
        }
    }
}

fn same_metadata_key(a: &OutboxRecord, b: &OutboxRecord) -> bool {
    match (a, b) {
        (OutboxRecord::Message(a), OutboxRecord::Message(b)) => a.logical_id == b.logical_id,
        (OutboxRecord::Receipt(a), OutboxRecord::Receipt(b)) => {
            a.destination.event.id == b.destination.event.id
        }
        _ => false,
    }
}

fn valid_account(account: &str) -> bool {
    account.len() == 32 && account.bytes().all(|b| b.is_ascii_hexdigit())
}

fn validate_prepared(
    prepared: &PreparedRatchet,
    expected_key: &str,
    max_bytes: usize,
) -> Result<(), LogError> {
    if prepared.peer != expected_key
        || prepared.state.len() > max_bytes
        || crate::ratchet::RatchetState::deserialize(&prepared.state).is_none()
    {
        return Err(invalid("invalid delivery ratchet transition"));
    }
    Ok(())
}

fn invalid(message: &str) -> LogError {
    LogError::CorruptFile(message.to_owned())
}

/// Bound bytes and record count before generic replay allocates/decrypts. This is
/// a trusted profile file owned by a single Node, not a concurrently writable path.
fn preflight(path: &Path, max_bytes: u64, max_records: usize) -> Result<(), LogError> {
    let mut file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e.into()),
    };
    let bytes = file.metadata()?.len();
    if bytes > max_bytes {
        return Err(invalid("delivery file exceeds capacity"));
    }
    let mut header = [0u8; 22];
    if file.read_exact(&mut header).is_err() {
        return Err(invalid("delivery file missing header"));
    }
    let mut consumed = HEADER_BYTES;
    let mut records = 0;
    while consumed.saturating_add(4) <= bytes {
        let mut prefix = [0; 4];
        file.read_exact(&mut prefix)?;
        let length = u32::from_be_bytes(prefix) as u64;
        consumed = consumed.saturating_add(4);
        if consumed.saturating_add(length) > bytes {
            break;
        } // recoverable torn tail
        records += 1;
        if records > max_records {
            return Err(invalid("delivery replay record capacity"));
        }
        std::io::copy(&mut file.by_ref().take(length), &mut std::io::sink())?;
        consumed += length;
    }
    Ok(())
}

#[cfg(test)]
#[path = "delivery_store_tests.rs"]
mod tests;
