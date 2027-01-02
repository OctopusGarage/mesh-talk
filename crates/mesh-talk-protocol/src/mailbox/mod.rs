//! Pairwise, opaque envelopes carried by the existing signed relay log.
//! The relay sees a pseudonymous mailbox and a signed alert disposition, never
//! the signed inner event. Direct peer sync continues to use the inner event.

use crate::device::{DeviceIdentity, PublicIdentity};
use crate::legacy_event::{Author, ConversationId, Event, EventId, EventKind};
use aes_gcm::aead::{Aead, Payload};
use aes_gcm::{Aes256Gcm, KeyInit, Nonce};
use bincode::Options;
use hkdf::Hkdf;
use sha2::Sha256;
use zeroize::Zeroize;

pub mod browser;
pub mod outbox;
pub mod peer;
mod segments;
const DOMAIN: &[u8] = b"mesh-talk-post-office-opaque-v2";
const FEDERATED_DOMAIN: &[u8] = b"mesh-talk-post-office-opaque-v3";
const FEDERATED_ID_PREFIX: &[u8; 4] = b"MTF3";
pub const SHORT_LOCAL_PREFIX: &[u8; 8] = b"MTShortL";
pub const SHORT_FEDERATED_PREFIX: &[u8; 8] = b"MTF3Shrt";
// The high timestamp bytes are reserved to disambiguate legacy random locators.
pub const SHORT_ATTACHMENT_MAX_EXPIRY: u64 = (1 << 40) - 1;
const BUCKETS: [usize; 6] = [512, 2048, 8192, 32768, 57344, 61440];
/// Largest serialized signed event representable in a deployed mailbox envelope.
pub const MAX_INNER_BYTES: usize = BUCKETS[5] - 4;
const LEGACY_MAX_PLAINTEXT: usize = 65_519;
const _: () = assert!(BUCKETS[5] + 28 + 1024 < LEGACY_MAX_PLAINTEXT);

/// A new text author can request quiet return mail inside its authenticated
/// MTDE1 logical id. Old authors keep the original receipt and envelope.
/// These bytes never replace an event id, a key, or a nonce.
pub const QUIET_RECEIPT_REQUEST: &[u8; 8] = b"MTQuiet1";

/// The delivery-control family reserves the first 32 bytes for framing.
/// Both retain the zero vector length at 32..40 for legacy sealed boxes.
pub const DELIVERY_FRAME: [u8; 40] =
    *b"mesh-talk-dm-delivery-v1\x01\x00\0\0\0\0\0\0\0\0\0\0\0\0\0\0";
pub const QUIET_DELIVERY_FRAME: [u8; 40] = {
    let mut frame = DELIVERY_FRAME;
    frame[25] = 1;
    frame
};

/// The opaque envelope has no logical clock. Reserve exactly one signed
/// value for suppressing a user-visible notification, never custody or sync.
const QUIET: u64 = u64::from_le_bytes(*b"MTQ1\0\0\0\0");

fn quiet_eligible(id: &ConversationId) -> bool {
    RelayMailbox::is_federated_id(id) && RelayMailbox::short_expiry(id).is_none()
}

fn disposition(id: &ConversationId, inner: &Event, segment: bool) -> u64 {
    if !segment
        && quiet_eligible(id)
        && inner.kind == EventKind::Message
        && inner.ciphertext.starts_with(&QUIET_DELIVERY_FRAME)
    {
        QUIET
    } else {
        0
    }
}

/// Cheap wire-shape gate for a production relay. It cannot prove that a client
/// actually encrypted the bytes, but blocks old clear-header event formats.
pub fn envelope_shape(event: &Event) -> bool {
    event.kind == EventKind::Message
        && event.parents.is_empty()
        && (event.lamport == 0
            || (event.lamport == QUIET && quiet_eligible(&event.conversation_id)))
        && event.wall_clock == 0
        && event.ciphertext.len() >= 28
        && BUCKETS.contains(&(event.ciphertext.len() - 28))
        && event.seq
            == u64::from_le_bytes(event.ciphertext[..8].try_into().expect("length checked"))
}

#[derive(Debug)]
pub enum MailboxError {
    InvalidPeer,
    InvalidEnvelope,
    TooLarge,
}

impl std::fmt::Display for MailboxError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}

impl std::error::Error for MailboxError {}

/// Both devices derive the same relay-specific mailbox from their static DH.
/// The relay sees a stable opaque mailbox and authenticated connection identities.
pub struct RelayMailbox {
    id: ConversationId,
    key: [u8; 32],
    nonce_key: [u8; 32],
    signer: DeviceIdentity,
    short_file: Option<ConversationId>,
}

impl RelayMailbox {
    pub fn new(
        me: &DeviceIdentity,
        other: &PublicIdentity,
        relay: &PublicIdentity,
    ) -> Result<Self, MailboxError> {
        Self::derive(me, other, Some(relay), None)
    }

    /// A pairwise mailbox whose ciphertext can be reconciled by any relay in
    /// the federation. The signed inner event remains readable only by peers.
    pub fn federated(me: &DeviceIdentity, other: &PublicIdentity) -> Result<Self, MailboxError> {
        Self::derive(me, other, None, None)
    }

    pub fn is_federated_id(id: &ConversationId) -> bool {
        id.as_bytes().starts_with(FEDERATED_ID_PREFIX)
    }

    /// Isolate a file's body from ordinary mailbox retention. The locator
    /// exposes the expiry, but its file binding and identities are secret.
    pub fn short_attachment(
        me: &DeviceIdentity,
        other: &PublicIdentity,
        relay: Option<&PublicIdentity>,
        file: ConversationId,
        expires_secs: u64,
    ) -> Result<Self, MailboxError> {
        if expires_secs > SHORT_ATTACHMENT_MAX_EXPIRY {
            return Err(MailboxError::InvalidEnvelope);
        }
        Self::derive(me, other, relay, Some((file, expires_secs)))
    }

    pub fn short_expiry(id: &ConversationId) -> Option<u64> {
        let bytes = id.as_bytes();
        if !bytes.starts_with(SHORT_LOCAL_PREFIX) && !bytes.starts_with(SHORT_FEDERATED_PREFIX) {
            return None;
        }
        let expiry = u64::from_be_bytes(bytes[8..16].try_into().expect("fixed locator"));
        (expiry <= SHORT_ATTACHMENT_MAX_EXPIRY).then_some(expiry)
    }

    fn derive(
        me: &DeviceIdentity,
        other: &PublicIdentity,
        relay: Option<&PublicIdentity>,
        short: Option<(ConversationId, u64)>,
    ) -> Result<Self, MailboxError> {
        let mut material = [0u8; 160];
        Self::derive_material(me, other, relay, short, &mut material)?;
        let mut prefix: [u8; 32] = material[..32].try_into().expect("fixed locator");
        let id = if let Some((_, expiry)) = short {
            prefix[..8].copy_from_slice(if relay.is_some() {
                SHORT_LOCAL_PREFIX
            } else {
                SHORT_FEDERATED_PREFIX
            });
            prefix[8..16].copy_from_slice(&expiry.to_be_bytes());
            ConversationId::new(prefix)
        } else {
            Self::id_from_prefix(prefix, relay.is_none())
        };
        let key = material[32..64].try_into().unwrap();
        let nonce_key = material[64..96].try_into().unwrap();
        let signer = DeviceIdentity::from_secret_bytes(
            material[96..128].try_into().unwrap(),
            material[128..160].try_into().unwrap(),
        );
        material.zeroize();
        Ok(Self {
            id,
            key,
            nonce_key,
            signer,
            short_file: short.map(|(file, _)| file),
        })
    }

    /// Derive just the public mailbox locator for a watch subscription.
    pub fn derive_id(
        me: &DeviceIdentity,
        other: &PublicIdentity,
        relay: Option<&PublicIdentity>,
    ) -> Result<ConversationId, MailboxError> {
        let mut prefix = [0; 32];
        Self::derive_material(me, other, relay, None, &mut prefix)?;
        Ok(Self::id_from_prefix(prefix, relay.is_none()))
    }

    fn id_from_prefix(mut prefix: [u8; 32], federated: bool) -> ConversationId {
        if federated {
            prefix[..4].copy_from_slice(FEDERATED_ID_PREFIX);
        }
        ConversationId::new(prefix)
    }

    fn derive_material<const N: usize>(
        me: &DeviceIdentity,
        other: &PublicIdentity,
        relay: Option<&PublicIdentity>,
        short: Option<(ConversationId, u64)>,
        material: &mut [u8; N],
    ) -> Result<(), MailboxError> {
        let me_public = me.public();
        if me_public == *other {
            return Err(MailboxError::InvalidPeer);
        }
        let (first, second) = if (me_public.x25519_pub, me_public.ed25519_pub)
            < (other.x25519_pub, other.ed25519_pub)
        {
            (&me_public, other)
        } else {
            (other, &me_public)
        };
        let mut context = Vec::with_capacity(DOMAIN.len() + 160);
        context.extend_from_slice(if relay.is_some() {
            DOMAIN
        } else {
            FEDERATED_DOMAIN
        });
        context.extend_from_slice(&first.x25519_pub);
        context.extend_from_slice(&first.ed25519_pub);
        context.extend_from_slice(&second.x25519_pub);
        context.extend_from_slice(&second.ed25519_pub);
        if let Some(relay) = relay {
            context.extend_from_slice(&relay.ed25519_pub);
        }
        if let Some((file, expiry)) = short {
            context.extend_from_slice(b"\0short-attachment-v1");
            context.extend_from_slice(file.as_bytes());
            context.extend_from_slice(&expiry.to_be_bytes());
        }
        me.foundation_identity()
            .derive_peer_key(&other.x25519_pub, Some(&context), b"mailbox-keys", material)
            .map_err(|_| MailboxError::InvalidPeer)
    }

    pub fn id(&self) -> ConversationId {
        self.id
    }

    fn nonce_for(&self, id: &EventId, segment: bool) -> [u8; 12] {
        let hk = Hkdf::<Sha256>::new(Some(&self.nonce_key), id.as_bytes());
        let mut nonce = [0; 12];
        hk.expand(
            if segment {
                b"segment-nonce-v1"
            } else {
                b"event-nonce"
            },
            &mut nonce,
        )
        .expect("fixed HKDF output length");
        nonce
    }

    fn valid_inner_scope(&self, inner: &Event) -> bool {
        self.short_file
            .is_none_or(|file| inner.conversation_id == file && inner.kind == EventKind::Message)
    }

    pub fn wrap(&self, inner: &Event) -> Result<Event, MailboxError> {
        if !self.valid_inner_scope(inner) {
            return Err(MailboxError::InvalidEnvelope);
        }
        self.wrap_record(inner, false)
    }

    fn wrap_record(&self, inner: &Event, segment: bool) -> Result<Event, MailboxError> {
        if !inner.verify_signed_event() {
            return Err(MailboxError::InvalidEnvelope);
        }
        let mut serialized =
            bincode::serialize(inner).map_err(|_| MailboxError::InvalidEnvelope)?;
        if serialized.len() > MAX_INNER_BYTES {
            serialized.zeroize();
            return Err(MailboxError::TooLarge);
        }
        let bucket = BUCKETS
            .iter()
            .copied()
            .find(|size| serialized.len() + 4 <= *size)
            .ok_or(MailboxError::TooLarge)?;
        let mut plaintext = vec![0u8; bucket];
        plaintext[..4].copy_from_slice(&(serialized.len() as u32).to_le_bytes());
        plaintext[4..4 + serialized.len()].copy_from_slice(&serialized);
        serialized.zeroize();
        let nonce = self.nonce_for(&inner.id, segment);
        let cipher = Aes256Gcm::new_from_slice(&self.key).expect("valid key length");
        let aead_nonce = Nonce::try_from(nonce.as_slice()).expect("valid nonce length");
        let encrypted = cipher.encrypt(
            &aead_nonce,
            Payload {
                msg: &plaintext,
                aad: self.id.as_bytes(),
            },
        );
        plaintext.zeroize();
        let ciphertext = encrypted.map_err(|_| MailboxError::InvalidEnvelope)?;
        let mut body = Vec::with_capacity(12 + ciphertext.len());
        body.extend_from_slice(&nonce);
        body.extend_from_slice(&ciphertext);
        let seq = u64::from_le_bytes(nonce[..8].try_into().unwrap());
        Ok(Event::new(
            &self.signer,
            self.id,
            seq,
            vec![],
            disposition(&self.id, inner, segment),
            0,
            EventKind::Message,
            body,
        ))
    }

    pub fn open(&self, outer: &Event) -> Result<Event, MailboxError> {
        let inner = self.open_record(outer, false)?;
        self.valid_inner_scope(&inner)
            .then_some(inner)
            .ok_or(MailboxError::InvalidEnvelope)
    }

    fn open_record(&self, outer: &Event, segment: bool) -> Result<Event, MailboxError> {
        if outer.conversation_id != self.id
            || outer.author != Author::from_ed25519(self.signer.public().ed25519_pub)
            || !envelope_shape(outer)
            || !outer.verify_signed_event()
        {
            return Err(MailboxError::InvalidEnvelope);
        }
        let nonce: [u8; 12] = outer.ciphertext[..12].try_into().unwrap();
        let cipher = Aes256Gcm::new_from_slice(&self.key).expect("valid key length");
        let aead_nonce = Nonce::try_from(nonce.as_slice()).expect("valid nonce length");
        let mut plaintext = cipher
            .decrypt(
                &aead_nonce,
                Payload {
                    msg: &outer.ciphertext[12..],
                    aad: self.id.as_bytes(),
                },
            )
            .map_err(|_| MailboxError::InvalidEnvelope)?;
        if !BUCKETS.contains(&plaintext.len()) {
            plaintext.zeroize();
            return Err(MailboxError::InvalidEnvelope);
        }
        let length = u32::from_le_bytes(
            plaintext[..4]
                .try_into()
                .map_err(|_| MailboxError::InvalidEnvelope)?,
        ) as usize;
        if length > MAX_INNER_BYTES
            || length + 4 > plaintext.len()
            || plaintext[4 + length..].iter().any(|byte| *byte != 0)
        {
            plaintext.zeroize();
            return Err(MailboxError::InvalidEnvelope);
        }
        let result: Result<Event, _> = bincode::DefaultOptions::new()
            .with_fixint_encoding()
            .with_limit(MAX_INNER_BYTES as u64)
            .reject_trailing_bytes()
            .deserialize(&plaintext[4..4 + length]);
        plaintext.zeroize();
        let inner = result.map_err(|_| MailboxError::InvalidEnvelope)?;
        if outer.lamport != disposition(&self.id, &inner, segment)
            || self.nonce_for(&inner.id, segment) != nonce
            || !inner.verify_signed_event()
        {
            return Err(MailboxError::InvalidEnvelope);
        }
        Ok(inner)
    }
}

impl Drop for RelayMailbox {
    fn drop(&mut self) {
        self.key.zeroize();
        self.nonce_key.zeroize();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::legacy_event::{ConversationId, EventKind};

    #[test]
    fn legacy_federated_locator_can_share_the_short_prefix() {
        let mut id = [255; 32];
        id[..8].copy_from_slice(SHORT_FEDERATED_PREFIX);
        let id = ConversationId::new(id);
        assert!(RelayMailbox::is_federated_id(&id));
        assert_eq!(RelayMailbox::short_expiry(&id), None);
    }

    #[test]
    fn short_attachment_mailbox_is_bound_to_file_expiry_and_pair() {
        let sender = DeviceIdentity::generate();
        let receiver = DeviceIdentity::generate();
        let relay = DeviceIdentity::generate();
        let file = ConversationId::new([14; 32]);
        let expires = 1_900_000_000;
        for post_office in [Some(relay.public()), None] {
            let scope = RelayMailbox::short_attachment(
                &sender,
                &receiver.public(),
                post_office.as_ref(),
                file,
                expires,
            )
            .unwrap();
            let receive = RelayMailbox::short_attachment(
                &receiver,
                &sender.public(),
                post_office.as_ref(),
                file,
                expires,
            )
            .unwrap();
            let different = RelayMailbox::short_attachment(
                &receiver,
                &sender.public(),
                post_office.as_ref(),
                file,
                expires + 1,
            )
            .unwrap();
            let other_file = RelayMailbox::short_attachment(
                &receiver,
                &sender.public(),
                post_office.as_ref(),
                ConversationId::new([15; 32]),
                expires,
            )
            .unwrap();
            let chunk = Event::new(
                &sender,
                file,
                1,
                vec![],
                1,
                2,
                EventKind::Message,
                b"body".to_vec(),
            );
            let outer = scope.wrap(&chunk).unwrap();
            assert!(envelope_shape(&outer));
            assert_eq!(
                RelayMailbox::short_expiry(&outer.conversation_id),
                Some(expires)
            );
            assert_eq!(
                RelayMailbox::is_federated_id(&outer.conversation_id),
                post_office.is_none()
            );
            assert_eq!(receive.open(&outer).unwrap(), chunk);
            assert!(different.open(&outer).is_err());
            assert!(other_file.open(&outer).is_err());
            assert!(
                !outer
                    .conversation_id
                    .as_bytes()
                    .windows(16)
                    .any(|bytes| bytes == [14; 16])
            );
        }
    }

    #[test]
    fn signed_disposition_must_match_the_sealed_control() {
        let alice = DeviceIdentity::generate();
        let bob = DeviceIdentity::generate();
        let out = RelayMailbox::federated(&alice, &bob.public()).unwrap();
        let inbound = RelayMailbox::federated(&bob, &alice.public()).unwrap();
        for (marker, expected, opposite) in
            [(DELIVERY_FRAME, 0, QUIET), (QUIET_DELIVERY_FRAME, QUIET, 0)]
        {
            let inner = Event::new(
                &alice,
                ConversationId::new([5; 32]),
                1,
                vec![],
                1,
                2,
                EventKind::Message,
                marker.to_vec(),
            );
            let original = out.wrap(&inner).unwrap();
            assert_eq!(original.lamport, expected);
            assert_eq!(inbound.open(&original).unwrap(), inner);
            // Even a mailbox signer cannot change the meaning of an inner
            // device-signed event for the receiving application.
            let relabelled = Event::new(
                &out.signer,
                out.id(),
                original.seq,
                vec![],
                opposite,
                0,
                EventKind::Message,
                original.ciphertext,
            );
            assert!(envelope_shape(&relabelled) && relabelled.verify_signed_event());
            assert!(inbound.open(&relabelled).is_err());
        }
    }

    #[test]
    fn relay_envelope_is_stable_and_hides_inner_headers() {
        let alice = DeviceIdentity::generate();
        let bob = DeviceIdentity::generate();
        let relay = DeviceIdentity::generate();
        let event = Event::new(
            &alice,
            ConversationId::new([7; 32]),
            1,
            vec![],
            1,
            123_456_789,
            EventKind::MembershipChange,
            b"secret channel and member names".to_vec(),
        );
        let from_alice = RelayMailbox::new(&alice, &bob.public(), &relay.public()).unwrap();
        let from_bob = RelayMailbox::new(&bob, &alice.public(), &relay.public()).unwrap();
        let outer = from_alice.wrap(&event).unwrap();
        let slightly_longer = Event::new(
            &alice,
            event.conversation_id,
            2,
            vec![],
            2,
            123_456_790,
            EventKind::MembershipChange,
            b"secret channel and member names!".to_vec(),
        );
        assert_eq!(
            outer.ciphertext.len(),
            from_alice.wrap(&slightly_longer).unwrap().ciphertext.len()
        );
        assert_eq!(outer, from_alice.wrap(&event).unwrap());
        assert_eq!(outer.conversation_id, from_bob.id());
        assert_eq!(outer.kind, EventKind::Message);
        assert_eq!(outer.wall_clock, 0);
        assert_eq!(outer.parents, Vec::new());
        assert_ne!(outer.author.ed25519_pub(), &alice.public().ed25519_pub);
        assert_eq!(from_bob.open(&outer).unwrap(), event);
        let wire = bincode::serialize(&outer).unwrap();
        assert!(
            !wire
                .windows(b"secret channel and member names".len())
                .any(|w| w == b"secret channel and member names")
        );
        assert!(!wire.windows(32).any(|w| w == bob.public().ed25519_pub));
        assert!(!wire.windows(32).any(|w| w == bob.public().x25519_pub));
        assert!(
            RelayMailbox::new(&relay, &alice.public(), &bob.public())
                .unwrap()
                .open(&outer)
                .is_err()
        );
        let other_relay = DeviceIdentity::generate();
        assert!(
            RelayMailbox::new(&bob, &alice.public(), &other_relay.public())
                .unwrap()
                .open(&outer)
                .is_err()
        );
        let mut tampered = outer.clone();
        tampered.ciphertext[12] ^= 1;
        assert!(from_bob.open(&tampered).is_err());
        let mut forged_inner = event;
        forged_inner.sig[0] ^= 1;
        assert!(from_alice.wrap(&forged_inner).is_err());
    }

    #[test]
    fn mailbox_key_profiles_match_independent_vectors() {
        use sha2::Digest;
        let alice = DeviceIdentity::from_secret_bytes([1; 32], [2; 32]);
        let bob = DeviceIdentity::from_secret_bytes([3; 32], [4; 32]);
        let relay = DeviceIdentity::from_secret_bytes([5; 32], [6; 32]).public();
        for (relay, expected_digest) in [
            (
                Some(&relay),
                "5209c72e014fec7dc0d4327eee71e3f3037fee6e8a9f390256d2a9a58f11ccb8",
            ),
            (
                None,
                "841c55f97b0a8863ba0c94ec5e4507ba3943977bf01561998b12d9106645df39",
            ),
        ] {
            let mut material = [0; 160];
            RelayMailbox::derive_material(&alice, &bob.public(), relay, None, &mut material)
                .unwrap();
            assert_eq!(hex::encode(Sha256::digest(material)), expected_digest);
        }
    }

    #[test]
    fn mailbox_is_scoped_to_the_recipient_pair_and_relay() {
        let alice = DeviceIdentity::generate();
        let bob = DeviceIdentity::generate();
        let carol = DeviceIdentity::generate();
        let relay_a = DeviceIdentity::generate();
        let relay_b = DeviceIdentity::generate();
        let event = Event::new(
            &alice,
            ConversationId::new([9; 32]),
            7,
            vec![],
            42,
            123_456,
            EventKind::MembershipChange,
            b"private group membership".to_vec(),
        );

        let alice_bob = RelayMailbox::new(&alice, &bob.public(), &relay_a.public()).unwrap();
        let bob_alice = RelayMailbox::new(&bob, &alice.public(), &relay_a.public()).unwrap();
        let alice_carol = RelayMailbox::new(&alice, &carol.public(), &relay_a.public()).unwrap();
        let other_relay = RelayMailbox::new(&alice, &bob.public(), &relay_b.public()).unwrap();
        let wrapped = alice_bob.wrap(&event).unwrap();

        for relay in [Some(relay_a.public()), None] {
            let full = if let Some(relay) = &relay {
                RelayMailbox::new(&alice, &bob.public(), relay)
            } else {
                RelayMailbox::federated(&alice, &bob.public())
            }
            .unwrap();
            assert_eq!(
                RelayMailbox::derive_id(&bob, &alice.public(), relay.as_ref()).unwrap(),
                full.id()
            );
            assert!(RelayMailbox::derive_id(&alice, &alice.public(), relay.as_ref()).is_err());
            let mut invalid = bob.public();
            invalid.x25519_pub = [0; 32];
            assert!(RelayMailbox::derive_id(&alice, &invalid, relay.as_ref()).is_err());
        }
        assert_eq!(alice_bob.id(), bob_alice.id());
        assert_ne!(alice_bob.id(), alice_carol.id());
        assert_ne!(alice_bob.id(), other_relay.id());
        assert_eq!(bob_alice.open(&wrapped).unwrap(), event);
        assert!(alice_carol.open(&wrapped).is_err());
        assert!(other_relay.open(&wrapped).is_err());
        assert!(envelope_shape(&wrapped));
        assert!(!envelope_shape(&event));
    }

    #[test]
    fn federated_mailbox_is_shared_across_relays_but_private_to_pair() {
        let alice = DeviceIdentity::generate();
        let bob = DeviceIdentity::generate();
        let carol = DeviceIdentity::generate();
        let relay_a = DeviceIdentity::generate();
        let relay_b = DeviceIdentity::generate();
        let event = Event::new(
            &alice,
            ConversationId::new([11; 32]),
            1,
            vec![],
            1,
            42,
            EventKind::Message,
            b"encrypted inner event".to_vec(),
        );
        let sent = RelayMailbox::federated(&alice, &bob.public()).unwrap();
        let received = RelayMailbox::federated(&bob, &alice.public()).unwrap();
        let other_pair = RelayMailbox::federated(&alice, &carol.public()).unwrap();
        let outer = sent.wrap(&event).unwrap();

        let wire = bincode::serialize(&outer).unwrap();
        assert!(browser::verify_envelope(&wire, sent.id().as_bytes()));
        assert!(!browser::verify_envelope(&wire, other_pair.id().as_bytes()));
        assert!(!browser::verify_envelope(
            &wire[..wire.len() - 1],
            sent.id().as_bytes()
        ));
        let mut corrupt = wire.clone();
        corrupt[0] ^= 1;
        assert!(!browser::verify_envelope(&corrupt, sent.id().as_bytes()));
        corrupt = wire;
        corrupt.push(0);
        assert!(!browser::verify_envelope(&corrupt, sent.id().as_bytes()));

        assert_eq!(sent.id(), received.id());
        assert_eq!(received.open(&outer).unwrap(), event);
        assert_ne!(sent.id(), other_pair.id());
        assert_ne!(
            sent.id(),
            RelayMailbox::new(&alice, &bob.public(), &relay_a.public())
                .unwrap()
                .id()
        );
        assert_ne!(
            sent.id(),
            RelayMailbox::new(&alice, &bob.public(), &relay_b.public())
                .unwrap()
                .id()
        );
        assert!(RelayMailbox::is_federated_id(&sent.id()));
        assert!(!RelayMailbox::is_federated_id(
            &RelayMailbox::new(&alice, &bob.public(), &relay_a.public())
                .unwrap()
                .id()
        ));
    }

    #[test]
    fn oversized_inner_event_cannot_bypass_the_relay_frame_limit() {
        let alice = DeviceIdentity::generate();
        let bob = DeviceIdentity::generate();
        let relay = DeviceIdentity::generate();
        let mailbox = RelayMailbox::new(&alice, &bob.public(), &relay.public()).unwrap();
        let oversized = Event::new(
            &alice,
            ConversationId::new([3; 32]),
            1,
            vec![],
            1,
            1,
            EventKind::Message,
            vec![0; MAX_INNER_BYTES],
        );

        assert!(matches!(
            mailbox.wrap(&oversized),
            Err(MailboxError::TooLarge)
        ));
    }
}

/// Bounded spool admission and retention thresholds.
pub mod capacity;

/// Bounded compatibility frames for mailbox delta and body retrieval.
pub mod rpc;

/// Finite mailbox delta selection.
pub mod delta;

/// Authorized mailbox delta request dispatch.
pub mod service;

/// Durable bounded spool for mailbox hosts.
#[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
pub mod spool;

/// Budgeted mailbox retrieval with atomic cursor acknowledgement.
pub mod client;

pub mod watch;
