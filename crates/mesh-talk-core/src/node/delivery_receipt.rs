//! Authenticated automatic DM delivery confirmation, separate from chat messages.
//!
//! Preparing this metadata does NOT prove local plaintext durability. The host
//! must journal it with the detached receive transition and durably install the
//! received plaintext before publishing the receipt. Likewise, authenticating a
//! receipt does NOT persist its event or update delivery status. The host must
//! durably save the control event and serialize status updates with its delivery
//! store. Duplicate proofs are expected; the store owns idempotency.
//!
//! Uses the existing sealed-box crypto: metadata is encrypted and authenticated,
//! but has no forward secrecy. Contains no message text. Historical proofs must
//! come from the host's trusted directory; current privacy authorization is an
//! additional host check, never a permission granted by this module.

use super::conversation::{account_conversation_id, dm_conversation_id};
use super::delivery_store::{CompletedDelivery, OutgoingDelivery};
use super::dm_envelope::DmEnvelope;
use super::received_log::ReceivedEntry;
use crate::discovery::Announce;
use crate::dm::DmError;
use crate::eventlog::{ConversationId, Event, EventId, EventKind};
use crate::identity::device::{DeviceIdentity, PublicIdentity};
use bincode::Options;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

const DOMAIN: &[u8; 24] = b"mesh-talk-dm-delivery-v1";
const VERSION: u8 = 1;
const MAX_RECEIPT_PLAINTEXT: usize = 512;
const MAX_RECEIPT_WIRE: usize = 1024;
const MAX_DM_PLAINTEXT: usize = 256 * 1024;
const MAX_PARENTS: usize = 1024;
pub(super) use mesh_talk_protocol::mailbox::{
    DELIVERY_FRAME as RECEIPT_FRAME, QUIET_DELIVERY_FRAME, QUIET_RECEIPT_REQUEST,
};

pub(super) const RECEIPT_FRAMES: &[&[u8]] = &[&RECEIPT_FRAME, &QUIET_DELIVERY_FRAME];

// MTDE1 logical IDs are shared by all copies and retries. A recall grant
// owns the first 16 bytes. Keep its value and 96 random bits per grant.
// Neither request marker authorizes recall or proves delivery.
const GRANTED_REQUEST: &[u8; 4] = b"MTG1";

pub(super) fn new_text_id(grant: Option<[u8; 16]>) -> [u8; 32] {
    let mut id = super::node::random_msg_id();
    if let Some(grant) = grant {
        id[..16].copy_from_slice(&grant);
        id[16..20].copy_from_slice(GRANTED_REQUEST);
    } else {
        id[..8].copy_from_slice(QUIET_RECEIPT_REQUEST);
    }
    id
}

fn unframe(wire: &[u8]) -> Option<&[u8]> {
    RECEIPT_FRAMES
        .iter()
        .find_map(|marker| wire.strip_prefix(*marker))
}

#[cfg(test)]
fn frame_receipt(sealed: Vec<u8>) -> Vec<u8> {
    framed(sealed, &RECEIPT_FRAME)
}

fn framed(sealed: Vec<u8>, marker: &[u8; 40]) -> Vec<u8> {
    let mut framed = Vec::with_capacity(marker.len() + sealed.len());
    framed.extend_from_slice(marker);
    framed.extend_from_slice(&sealed);
    framed
}

/// Only Ed25519 keys determine scope, like the DM pair. Full Ed25519/X25519
/// identities are independently bound inside the receipt and by signed proofs.
pub(crate) fn delivery_conversation_id(a: &PublicIdentity, b: &PublicIdentity) -> ConversationId {
    delivery_conversation_id_from_ed25519(&a.ed25519_pub, &b.ed25519_pub)
}

pub(super) fn delivery_conversation_id_from_ed25519(a: &[u8; 32], b: &[u8; 32]) -> ConversationId {
    let mut pair = [*a, *b];
    pair.sort();
    let mut hash = Sha256::new();
    hash.update(DOMAIN);
    hash.update(pair[0]);
    hash.update(pair[1]);
    ConversationId::new(hash.finalize().into())
}

/// Versioned, bounded metadata. Fields remain private so normal callers prepare
/// it from validated original receive metadata rather than arbitrary claims.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ReceiptPayload {
    version: u8,
    domain: [u8; 24],
    original_kind: EventKind,
    original_conversation: ConversationId,
    original_event_id: EventId,
    logical_id: EventId,
    original_wall_clock: u64,
    sender_device: PublicIdentity,
    recipient_device: PublicIdentity,
    sender_account: String,
    recipient_account: String,
    confirmed_at: u64,
}

impl ReceiptPayload {
    /// `accepted` must be the actual plaintext opened from `original` by the
    /// host's detached ratchet decryption, not an imported history/backfill row.
    /// Preparation happens before the durable receive transaction; publication
    /// happens only after it. Own-account self-sync never produces a receipt.
    pub(crate) fn prepare(
        recipient_device: &PublicIdentity,
        recipient_account: &str,
        sender_proof: &Announce,
        original: &Event,
        accepted: &ReceivedEntry,
        confirmed_at: u64,
    ) -> Option<Self> {
        if !sender_proof.verify() || !valid_account(recipient_account) {
            return None;
        }
        let sender_account = sender_proof.account_id()?;
        let sender_device = sender_proof.public();
        if !valid_account(&sender_account)
            || sender_account == recipient_account
            || sender_device.ed25519_pub == recipient_device.ed25519_pub
            || !valid_signed_message(original)
            || original.author.ed25519_pub() != &sender_device.ed25519_pub
            || original.conversation_id != dm_conversation_id(&sender_device, recipient_device)
            || accepted.event_id != original.id
            || accepted.wall_clock != original.wall_clock
            || accepted.plaintext.len() > MAX_DM_PLAINTEXT
        {
            return None;
        }
        let logical_id = if original.kind == EventKind::FileManifest {
            let manifest = super::files::validated_manifest(&accepted.plaintext)?;
            if manifest.file_conv() == original.conversation_id
                || accepted.from != sender_device.user_id()
                || (accepted.conversation != original.conversation_id
                    && accepted.conversation
                        != account_conversation_id(&sender_account, recipient_account))
            {
                return None;
            }
            original.id
        } else if let Some(body) = accepted.plaintext.strip_prefix(b"MTDE1") {
            // A malformed framed envelope must never fall back to legacy routing.
            let envelope: DmEnvelope = bincode::DefaultOptions::new()
                .with_fixint_encoding()
                .with_limit(MAX_DM_PLAINTEXT as u64)
                .reject_trailing_bytes()
                .deserialize(body)
                .ok()?;
            if envelope.route.sender_account != sender_account
                || envelope.route.recipient_account != recipient_account
                || accepted.from != sender_account
                || accepted.conversation
                    != account_conversation_id(&sender_account, recipient_account)
            {
                return None;
            }
            EventId::new(envelope.msg_id)
        } else {
            if accepted.from != sender_device.user_id()
                || accepted.conversation != original.conversation_id
            {
                return None;
            }
            original.id
        };
        Some(Self {
            version: VERSION,
            domain: *DOMAIN,
            original_kind: original.kind,
            original_conversation: original.conversation_id,
            original_event_id: original.id,
            logical_id,
            original_wall_clock: original.wall_clock,
            sender_device,
            recipient_device: recipient_device.clone(),
            sender_account,
            recipient_account: recipient_account.to_owned(),
            confirmed_at,
        })
    }

    pub(crate) fn conversation(&self) -> ConversationId {
        delivery_conversation_id(&self.sender_device, &self.recipient_device)
    }

    pub(crate) fn confirmed_at(&self) -> u64 {
        self.confirmed_at
    }

    pub(crate) fn seal(&self, recipient: &DeviceIdentity) -> Result<Vec<u8>, DmError> {
        if recipient.public() != self.recipient_device {
            return Err(DmError::Encrypt);
        }
        let frame = if self.requests_quiet() {
            &QUIET_DELIVERY_FRAME
        } else {
            &RECEIPT_FRAME
        };
        crate::dm::seal(recipient, &self.sender_device.x25519_pub, &self.encode()?)
            .map(|sealed| framed(sealed, frame))
    }

    fn requests_quiet(&self) -> bool {
        let id = self.logical_id.as_bytes();
        self.original_kind == EventKind::Message
            && self.logical_id != self.original_event_id
            && (id.starts_with(QUIET_RECEIPT_REQUEST) || &id[16..20] == GRANTED_REQUEST)
    }

    fn encode(&self) -> Result<Vec<u8>, DmError> {
        if !self.valid_structure() {
            return Err(DmError::Serialization("invalid delivery receipt".into()));
        }
        bincode::DefaultOptions::new()
            .with_fixint_encoding()
            .with_limit(MAX_RECEIPT_PLAINTEXT as u64)
            .serialize(self)
            .map_err(|_| DmError::Serialization("delivery receipt encoding".into()))
    }

    fn decode(bytes: &[u8]) -> Option<Self> {
        if bytes.len() > MAX_RECEIPT_PLAINTEXT {
            return None;
        }
        let payload: Self = bincode::DefaultOptions::new()
            .with_fixint_encoding()
            .with_limit(MAX_RECEIPT_PLAINTEXT as u64)
            .reject_trailing_bytes()
            .deserialize(bytes)
            .ok()?;
        payload.valid_structure().then_some(payload)
    }

    fn valid_structure(&self) -> bool {
        self.version == VERSION
            && self.domain == *DOMAIN
            && matches!(
                self.original_kind,
                EventKind::Message | EventKind::FileManifest
            )
            && (self.original_kind != EventKind::FileManifest
                || self.logical_id == self.original_event_id)
            && valid_account(&self.sender_account)
            && valid_account(&self.recipient_account)
            && self.sender_account != self.recipient_account
            && self.sender_device.ed25519_pub != self.recipient_device.ed25519_pub
            && self.original_conversation
                == dm_conversation_id(&self.sender_device, &self.recipient_device)
    }
}

/// A proof bound to an awaiting immutable outgoing destination. Only this module
/// can construct it. It asserts authentication, not local persistence or a new
/// state transition; exact replays return the same logical/event identifiers.
pub(crate) struct AuthenticatedReceipt {
    logical_id: EventId,
    original_event_id: EventId,
    confirmed_at: u64,
}

impl AuthenticatedReceipt {
    pub(crate) fn logical_id(&self) -> EventId {
        self.logical_id
    }

    pub(crate) fn original_event_id(&self) -> EventId {
        self.original_event_id
    }

    pub(crate) fn confirmed_at(&self) -> u64 {
        self.confirmed_at
    }
}

/// Authenticated metadata for an outbox lookup, NOT a delivery confirmation.
/// Bind it to the exact immutable outgoing record before updating status.
pub(crate) struct OpenedReceipt {
    payload: ReceiptPayload,
}

impl OpenedReceipt {
    pub(crate) fn logical_id(&self) -> EventId {
        self.payload.logical_id
    }

    pub(crate) fn original_event_id(&self) -> EventId {
        self.payload.original_event_id
    }

    /// Scheduling only: a fully opened control cannot affect a completed
    /// account message once its claimed original is outside remaining work.
    /// This does not authenticate that original or grant delivery/custody.
    pub(crate) fn irrelevant_to_completed(&self, completed: &CompletedDelivery) -> bool {
        let payload = &self.payload;
        payload.original_kind == EventKind::Message
            && payload.logical_id == completed.logical_id
            && completed.conversation
                == account_conversation_id(&payload.sender_account, &payload.recipient_account)
            && completed.wall_clock == payload.original_wall_clock
            && !completed
                .remaining
                .iter()
                .any(|reference| reference.event_id == payload.original_event_id)
    }

    pub(crate) fn authenticate(&self, message: &OutgoingDelivery) -> Option<AuthenticatedReceipt> {
        let payload = &self.payload;
        if message.sender_account != payload.sender_account
            || message.recipient_account.as_deref() != Some(payload.recipient_account.as_str())
            || (payload.original_kind == EventKind::Message
                && message.logical_id != payload.logical_id)
        {
            return None;
        }
        let destination = message.destinations.iter().find(|destination| {
            destination.receipt_eligible
                && destination.device == payload.recipient_device
                && destination.account.as_deref() == Some(payload.recipient_account.as_str())
                && destination.event.id == payload.original_event_id
        })?;
        let original = &destination.event;
        if !valid_signed_message(original)
            || original.author.ed25519_pub() != &payload.sender_device.ed25519_pub
            || original.conversation_id != payload.original_conversation
            || original.kind != payload.original_kind
            || original.wall_clock != message.wall_clock
            || original.wall_clock != payload.original_wall_clock
        {
            return None;
        }
        // Raw sends use their immutable event id; account sends have one logical
        // history route shared by their per-device ciphertexts.
        if message.conversation == original.conversation_id {
            if message.logical_id != original.id || message.destinations.len() != 1 {
                return None;
            }
        } else if message.conversation
            != account_conversation_id(&payload.sender_account, &payload.recipient_account)
        {
            return None;
        }
        Some(AuthenticatedReceipt {
            logical_id: message.logical_id,
            original_event_id: payload.original_event_id,
            confirmed_at: payload.confirmed_at,
        })
    }
}

#[derive(Clone, Copy)]
pub(in crate::node) enum ReceiptSource<'a> {
    Incoming(&'a Event),
    Retained(&'a crate::eventlog::repository::VerifiedRetainedEvent),
}

impl<'a> ReceiptSource<'a> {
    pub(in crate::node) fn event(self) -> &'a Event {
        match self {
            Self::Incoming(event) => event,
            Self::Retained(retained) => retained.event(),
        }
    }

    fn authenticated_body(self) -> bool {
        match self {
            Self::Incoming(event) => event.verify_signed_event(),
            Self::Retained(_) => true,
        }
    }
}

/// The caller supplies its own actual account and a trusted historical/current
/// target proof, and separately checks current privacy authorization. Full proof
/// equality rejects account rebinding and X25519 substitution. A post office
/// transporting the event never becomes the confirming principal.
pub(crate) fn open_receipt(
    sender: &DeviceIdentity,
    sender_account: &str,
    target_proof: &Announce,
    event: &Event,
) -> Option<OpenedReceipt> {
    open_receipt_source(
        sender,
        sender_account,
        target_proof,
        ReceiptSource::Incoming(event),
    )
}

pub(in crate::node) fn open_receipt_source(
    sender: &DeviceIdentity,
    sender_account: &str,
    target_proof: &Announce,
    source: ReceiptSource<'_>,
) -> Option<OpenedReceipt> {
    let event = source.event();
    let target = target_proof.public();
    let own_device = sender.public();
    if event.kind != EventKind::Message
        || !valid_account(sender_account)
        || event.author.ed25519_pub() != &target.ed25519_pub
        || event.parents.len() > MAX_PARENTS
        || !valid_sealed_wire(&event.ciphertext)
        || event.conversation_id != delivery_conversation_id(&own_device, &target)
        || !target_proof.verify()
        || !source.authenticated_body()
    {
        return None;
    }
    let target_account = target_proof.account_id()?;
    if !valid_account(&target_account) || target_account == sender_account {
        return None;
    }
    let wire = unframe(&event.ciphertext)?;
    let plaintext = crate::dm::open(sender, &target.x25519_pub, wire).ok()?;
    let payload = ReceiptPayload::decode(&plaintext)?;
    if (event.ciphertext.starts_with(&QUIET_DELIVERY_FRAME) && !payload.requests_quiet())
        || payload.sender_device != own_device
        || payload.recipient_device != target
        || payload.sender_account != sender_account
        || payload.recipient_account != target_account
        || payload.confirmed_at != event.wall_clock
    {
        return None;
    }
    Some(OpenedReceipt { payload })
}

fn valid_account(account: &str) -> bool {
    account.len() == 32
        && account
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// Parse the existing sealed-box type under a small byte budget before its
/// general-purpose opener. This preserves its strict, fixed-int wire format
/// after its receipt-only marker, without changing ordinary DM crypto.
pub(in crate::node) fn valid_sealed_wire(wire: &[u8]) -> bool {
    if wire.len() > MAX_RECEIPT_WIRE {
        return false;
    }
    let Some(wire) = unframe(wire) else {
        return false;
    };
    let Ok(envelope) = bincode::DefaultOptions::new()
        .with_fixint_encoding()
        .with_limit(MAX_RECEIPT_WIRE as u64)
        .reject_trailing_bytes()
        .deserialize::<crate::dm::SealedEnvelope>(wire)
    else {
        return false;
    };
    // AES-GCM has a 16-byte authentication tag. The opened metadata has its own
    // tighter 512-byte budget and strict decoder.
    (16..=MAX_RECEIPT_PLAINTEXT + 16).contains(&envelope.ciphertext.len())
}

/// Metadata prefilter for indexed history selection. A possible match still
/// requires the normal complete, authenticated Event and sealed-wire parser.
pub(in crate::node) fn possible_sealed_wire_length(length: usize) -> bool {
    // The strict fixed-int decoder above permits no padding. Even an empty
    // payload carries the marker, ephemeral key, Vec length and tag.
    const MIN_WIRE: usize = RECEIPT_FRAME.len() + 32 + 8 + 16;
    (MIN_WIRE..=MIN_WIRE + MAX_RECEIPT_PLAINTEXT).contains(&length)
}
pub(in crate::node) fn possible_sealed_wire(length: usize, prefix: &[u8]) -> bool {
    possible_sealed_wire_length(length) && RECEIPT_FRAMES.contains(&prefix)
}

fn valid_signed_message(event: &Event) -> bool {
    matches!(event.kind, EventKind::Message | EventKind::FileManifest)
        && event.ciphertext.len() <= MAX_DM_PLAINTEXT
        && event.parents.len() <= MAX_PARENTS
        && event.verify_signed_event()
}

#[cfg(test)]
#[path = "delivery_receipt_tests.rs"]
mod tests;
