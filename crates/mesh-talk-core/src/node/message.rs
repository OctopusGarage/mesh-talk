//! The chat-message envelope. A `kind = Message` event's plaintext is a framed
//! `MessageBody` (text + optional `reply_to`) rather than raw bytes, so a reply can
//! reference its parent. Backward-compatible: anything not starting with the magic
//! (or not decoding) is treated as a legacy raw-text message (`reply_to = None`).

use crate::eventlog::event::EventId;
use base64::Engine;
use bincode::Options;
use serde::{Deserialize, Serialize};

/// Frames a structured body so it's distinguishable from legacy raw-text plaintext.
/// `MTB1` is the v1 framing (magic only, no version byte): `MTB1 ‖ bincode(body)`.
const MSG_MAGIC: &[u8] = b"MTB1";

/// Magic for the versioned framing: `MTB2 ‖ version(u8) ‖ bincode(body)`. Emitted only
/// when a field beyond the `MTB1` layout is set (today: an animated-sticker reference), so
/// plain text/replies keep shipping as `MTB1` and old peers keep parsing those verbatim.
const MSG_MAGIC_V2: &[u8] = b"MTB2";
const MSG_MAGIC_V3: &[u8] = b"MTB3";
const MTB3_V_FORWARDED_COLLECTION: u8 = 1;
const FORWARDED_UPGRADE_NOTICE: &[u8] = b"This message requires a newer Mesh Talk version to view";
/// `MTB2` body version that carries the optional `sticker` field (text + reply_to + sticker).
const MTB2_V_STICKER: u8 = 1;

pub use crate::protection::MessageProtection;

#[derive(Serialize, Deserialize)]
struct ProtectedWire {
    protection: MessageProtection,
    text: String,
    reply_to: Option<EventId>,
}

fn protected_wire(bytes: &[u8]) -> Option<ProtectedWire> {
    opts()
        .with_limit(bytes.len() as u64)
        .reject_trailing_bytes()
        .deserialize(bytes.strip_prefix(b"MTPR1")?)
        .ok()
}

/// The chat-message body. `text` is the message (or, for a sticker, the fallback emoji
/// char); `reply_to` is the parent for a threaded reply; `sticker` is an animated-sticker
/// id (an emoji codepoint string like `1f602`) sent by reference — both peers bundle the
/// same set, and `text` carries the emoji char so a peer without that sticker still shows
/// something.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ForwardedAttachmentSnapshot {
    pub name: String,
    pub mime: String,
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ForwardedMessageSnapshot {
    pub sender_id: String,
    pub sender_name: String,
    pub wall_clock: u64,
    pub text: String,
    pub sticker: Option<String>,
    pub attachment: Option<ForwardedAttachmentSnapshot>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ForwardedCollection {
    pub title: String,
    #[serde(deserialize_with = "forwarded_messages")]
    pub messages: Vec<ForwardedMessageSnapshot>,
}

fn forwarded_messages<'de, D: serde::Deserializer<'de>>(
    decoder: D,
) -> Result<Vec<ForwardedMessageSnapshot>, D::Error> {
    use serde::de::{Error, SeqAccess, Visitor};
    struct Messages;
    impl<'de> Visitor<'de> for Messages {
        type Value = Vec<ForwardedMessageSnapshot>;
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("1 to 100 forwarded messages")
        }
        fn visit_seq<A: SeqAccess<'de>>(self, mut rows: A) -> Result<Self::Value, A::Error> {
            if rows
                .size_hint()
                .is_some_and(|count| !(1..=100).contains(&count))
            {
                return Err(A::Error::custom("Invalid forwarded message count"));
            }
            let mut messages = Vec::new();
            while let Some(row) = rows.next_element::<ForwardedMessageSnapshot>()? {
                if messages.len() == 100
                    || row.sender_name.len() > 256
                    || row.text.len() > 256 * 1024
                    || row.wall_clock > 8_640_000_000_000_000
                    || row.attachment.as_ref().is_some_and(|a| {
                        a.name.len() > 255
                            || a.mime.len() > 255
                            || a.name.to_ascii_lowercase().ends_with(".mtchat")
                            || a.mime == super::forwarding::RECORD_MIME
                    })
                {
                    return Err(A::Error::custom("Invalid forwarded message"));
                }
                messages.push(row);
            }
            if messages.is_empty() {
                return Err(A::Error::custom("Empty forwarded collection"));
            }
            Ok(messages)
        }
    }
    decoder.deserialize_seq(Messages)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MessageBody {
    pub protection: Option<MessageProtection>,
    pub text: Vec<u8>,
    pub reply_to: Option<EventId>,
    pub sticker: Option<String>,
    pub forwarded: Option<ForwardedCollection>,
}

/// `MTB1` wire body — the original 2-field layout. Kept BYTE-IDENTICAL (its own struct, in
/// declaration order) so plain text/reply messages encode exactly as deployed v0.1.0 expects.
#[derive(Serialize, Deserialize)]
struct WireV1 {
    text: Vec<u8>,
    reply_to: Option<EventId>,
}

/// `MTB2` v1 wire body — adds `sticker`. Positional bincode: never reorder these fields.
#[derive(Serialize, Deserialize)]
struct WireV2 {
    text: Vec<u8>,
    reply_to: Option<EventId>,
    sticker: Option<String>,
}

fn opts() -> impl Options {
    bincode::DefaultOptions::new().with_fixint_encoding()
}

impl MessageBody {
    pub fn new(text: Vec<u8>, reply_to: Option<EventId>) -> Self {
        MessageBody {
            text,
            reply_to,
            sticker: None,
            protection: None,
            forwarded: None,
        }
    }

    pub fn forwarded_collection(collection: ForwardedCollection) -> Self {
        Self {
            protection: None,
            text: Vec::new(),
            reply_to: None,
            sticker: None,
            forwarded: Some(collection),
        }
    }

    /// A sticker message: `sticker_id` is the emoji codepoint id; `fallback` is the emoji
    /// char bytes shown if the recipient lacks that bundled sticker.
    pub fn sticker(sticker_id: String, fallback: Vec<u8>) -> Self {
        MessageBody {
            text: fallback,
            reply_to: None,
            sticker: Some(sticker_id),
            protection: None,
            forwarded: None,
        }
    }

    /// Construct a body whose default projection conceals text.
    pub fn protected(
        text: Vec<u8>,
        reply_to: Option<EventId>,
        protection: MessageProtection,
    ) -> Self {
        Self {
            text,
            reply_to,
            sticker: None,
            protection: Some(protection),
            forwarded: None,
        }
    }

    /// Encode the sealed plaintext. A sticker message ships as `MTB2 ‖ 1 ‖ bincode(WireV2)`;
    /// ordinary text ships as `MTB1 ‖ bincode(WireV1)` (unchanged on the wire).
    /// Protected text uses an outer zero-deadline sentinel, `MTPR1` and a bounded
    /// positional envelope with base64 content; legacy raw fallbacks stay opaque.
    // CROSS-VERSION NOTE: a sticker is framed as MTB2, which only sticker-aware peers (this
    // version onward) decode; a pre-sticker peer falls through to raw text and shows the
    // framing bytes rather than the `text` emoji fallback. MTB1 uses reject_trailing_bytes,
    // so the id can't be smuggled into an MTB1 frame old peers tolerate, and shipped old
    // decoders can't be changed. A graceful downgrade (send the emoji as plain MTB1 text to
    // peers that don't advertise sticker support) needs capability negotiation in the
    // announce — deferred; the steady state on this LAN app is all peers updated together.
    pub fn encode(&self) -> Vec<u8> {
        if let Some(collection) = &self.forwarded {
            let mut out = Vec::new();
            out.extend_from_slice(MSG_MAGIC_V3);
            out.push(MTB3_V_FORWARDED_COLLECTION);
            out.extend(
                opts()
                    .serialize(collection)
                    .expect("forwarded collection serializes"),
            );
            return out;
        }
        if let Some(protection) = self.protection {
            let body = opts()
                .serialize(&ProtectedWire {
                    protection,
                    text: base64::engine::general_purpose::STANDARD.encode(&self.text),
                    reply_to: self.reply_to,
                })
                .expect("protected body serializes");
            let mut wire = b"MTEX1\0\0\0\0\0\0\0\0MTPR1".to_vec();
            wire.extend(body);
            return wire;
        }
        if self.sticker.is_some() {
            let body = opts()
                .serialize(&WireV2 {
                    text: self.text.clone(),
                    reply_to: self.reply_to,
                    sticker: self.sticker.clone(),
                })
                .expect("message body serializes");
            let mut out = Vec::with_capacity(MSG_MAGIC_V2.len() + 1 + body.len());
            out.extend_from_slice(MSG_MAGIC_V2);
            out.push(MTB2_V_STICKER);
            out.extend_from_slice(&body);
            out
        } else {
            let body = opts()
                .serialize(&WireV1 {
                    text: self.text.clone(),
                    reply_to: self.reply_to,
                })
                .expect("message body serializes");
            let mut out = Vec::with_capacity(MSG_MAGIC.len() + body.len());
            out.extend_from_slice(MSG_MAGIC);
            out.extend_from_slice(&body);
            out
        }
    }

    /// Recover a body from sealed-then-opened plaintext.
    ///
    /// Accepts, in order:
    /// 1. `MTB1 ‖ bincode(WireV1)` — plain text / reply (the common case).
    /// 2. `MTB2 ‖ version(u8) ‖ bincode(body)` — versioned; v1 carries `sticker`. An
    ///    unknown version or an undecodable body falls through to raw text.
    /// 3. Anything else — a legacy raw-text message.
    pub fn decode(bytes: &[u8]) -> MessageBody {
        let mut body = Self::decode_revealed(bytes);
        if body.protection.is_some() {
            body.text.clear();
        }
        body
    }

    pub(in crate::node) fn decode_revealed(bytes: &[u8]) -> MessageBody {
        let protected = bytes.starts_with(b"MTEX1\0\0\0\0\0\0\0\0");
        let Some((_, bytes)) = crate::expiry::split(bytes) else {
            return MessageBody::new(Vec::new(), None);
        };
        if protected {
            let Some(body) = protected_wire(bytes) else {
                return MessageBody::new(Vec::new(), None);
            };
            return match base64::engine::general_purpose::STANDARD.decode(&body.text) {
                Ok(text) => MessageBody::protected(text, body.reply_to, body.protection),
                Err(_) => MessageBody::new(Vec::new(), None),
            };
        }
        if let Some(rest) = bytes.strip_prefix(MSG_MAGIC) {
            if let Ok(b) = opts().reject_trailing_bytes().deserialize::<WireV1>(rest) {
                return MessageBody {
                    text: b.text,
                    reply_to: b.reply_to,
                    sticker: None,
                    protection: None,
                    forwarded: None,
                };
            }
        } else if let Some(rest) = bytes.strip_prefix(MSG_MAGIC_V2)
            && let Some((&version, body)) = rest.split_first()
            && version == MTB2_V_STICKER
            && let Ok(b) = opts().reject_trailing_bytes().deserialize::<WireV2>(body)
        {
            return MessageBody {
                text: b.text,
                reply_to: b.reply_to,
                sticker: b.sticker,
                protection: None,
                forwarded: None,
            };
        } else if let Some(rest) = bytes.strip_prefix(MSG_MAGIC_V3)
            && let Some((&version, body)) = rest.split_first()
            && version == MTB3_V_FORWARDED_COLLECTION
            && bytes.len() <= crate::transport::MAX_FRAME
            && let Ok(collection) = opts()
                .with_limit(body.len() as u64)
                .reject_trailing_bytes()
                .deserialize::<ForwardedCollection>(body)
            && collection.title.len() <= 512
        {
            return MessageBody::forwarded_collection(collection);
        }
        // Never expose an unknown MTB3 frame as raw text. Older clients must show a
        // readable upgrade notice instead of rendering binary framing as chat content.
        if bytes.starts_with(MSG_MAGIC_V3) {
            return MessageBody::new(FORWARDED_UPGRADE_NOTICE.to_vec(), None);
        }
        MessageBody {
            text: bytes.to_vec(),
            reply_to: None,
            sticker: None,
            protection: None,
            forwarded: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn protected_magic_without_reserved_sentinel_preserves_legacy_raw_text() {
        for text in [b"MTPR status".as_slice(), b"MTPR1 ordinary text"] {
            assert_eq!(MessageBody::decode(text).text, text);
            assert_eq!(MessageBody::decode(text).protection, None);
            let expiring = crate::expiry::wrap(text, Some(1_700_000_300_000));
            assert_eq!(MessageBody::decode(&expiring).text, text);
        }
        let framed =
            MessageBody::protected(b"secret".to_vec(), None, MessageProtection::Click).encode();
        let bare = &framed[13..];
        assert_eq!(MessageBody::decode(bare).text, bare);
        assert_eq!(MessageBody::decode(bare).protection, None);
        assert_eq!(MessageBody::decode_revealed(bare).text, bare);
        let expiring = crate::expiry::wrap(bare, Some(1_700_000_300_000));
        assert_eq!(MessageBody::decode(&expiring).text, bare);
        assert_eq!(MessageBody::decode(&expiring).protection, None);
    }

    #[test]
    fn ordinary_expiry_cannot_expose_nested_protected_framing() {
        let protected =
            MessageBody::protected(b"secret".to_vec(), None, MessageProtection::Click).encode();
        // Malicious peers can construct a frame that wrap() deliberately never emits.
        let mut wire = b"MTEX1".to_vec();
        wire.extend_from_slice(&1_700_000_300_000u64.to_le_bytes());
        wire.extend_from_slice(&protected);
        assert!(MessageBody::decode(&wire).text.is_empty());
        assert!(MessageBody::decode_revealed(&wire).text.is_empty());
    }

    #[test]
    fn malformed_protection_fails_closed_without_raw_fallback() {
        let encoded =
            MessageBody::protected(b"secret".to_vec(), None, MessageProtection::Click).encode();
        for end in 5..encoded.len() {
            assert!(MessageBody::decode(&encoded[..end]).text.is_empty());
        }
        for offset in [13, 17, 18] {
            let mut corrupt = encoded.clone();
            corrupt[offset] = 255;
            assert!(MessageBody::decode(&corrupt).text.is_empty());
        }
        let wrapped = crate::expiry::wrap(&encoded, Some(1_700_000_300_000));
        // Deployed expiry-aware peers inspect exactly one deadline: always zero.
        assert_eq!(u64::from_le_bytes(wrapped[5..13].try_into().unwrap()), 0);
        assert!(!String::from_utf8_lossy(&wrapped).contains("secret"));
        let legacy_decode = |wire: &[u8]| -> Vec<u8> {
            let rest = wire.strip_prefix(b"MTEX1").unwrap();
            let deadline = u64::from_le_bytes(rest[..8].try_into().unwrap());
            if deadline == 0 {
                Vec::new()
            } else {
                rest[8..].to_vec()
            }
        };
        assert!(legacy_decode(&encoded).is_empty());
        assert!(legacy_decode(&wrapped).is_empty());
        let mut invalid_base64 = b"MTEX1\0\0\0\0\0\0\0\0MTPR1".to_vec();
        invalid_base64.extend(
            opts()
                .serialize(&ProtectedWire {
                    protection: MessageProtection::Click,
                    text: "###".into(),
                    reply_to: None,
                })
                .unwrap(),
        );
        assert!(MessageBody::decode(&invalid_base64).text.is_empty());
        let mut nested = b"MTEX1\0\0\0\0\0\0\0\0".repeat(5000);
        nested.extend_from_slice(&encoded);
        assert!(MessageBody::decode(&nested).text.is_empty());
    }

    #[test]
    fn protected_content_is_redacted_and_legacy_expiry_fails_closed() {
        let encoded =
            MessageBody::protected(b"secret".to_vec(), None, MessageProtection::Authenticate)
                .encode();
        let decoded = MessageBody::decode(&encoded);
        assert!(decoded.text.is_empty());
        assert_eq!(decoded.protection, Some(MessageProtection::Authenticate));
        assert_eq!(MessageBody::decode_revealed(&encoded).text, b"secret");
        // The deployed decoder rejects a zero deadline before raw-text fallback.
        assert_eq!(&encoded[..5], b"MTEX1");
        assert_eq!(u64::from_le_bytes(encoded[5..13].try_into().unwrap()), 0);
        let wrapped = crate::expiry::wrap(&encoded, Some(1_700_000_300_000));
        assert!(MessageBody::decode(&wrapped).text.is_empty());
        assert_eq!(MessageBody::decode_revealed(&wrapped).text, b"secret");
        assert_eq!(crate::expiry::deadline(&wrapped), Some(1_700_000_300_000));
    }

    #[test]
    fn round_trips_with_and_without_reply() {
        let plain = MessageBody::new(b"hello".to_vec(), None);
        assert_eq!(MessageBody::decode(&plain.encode()), plain);
        let reply = MessageBody::new(b"yes!".to_vec(), Some(EventId::new([7u8; 32])));
        assert_eq!(MessageBody::decode(&reply.encode()), reply);
    }

    #[test]
    fn expiring_wrapper_decodes_the_inner_message() {
        let body = MessageBody::new(b"private".to_vec(), None);
        let wire = crate::expiry::wrap(&body.encode(), Some(1_700_000_300_000));
        assert_eq!(MessageBody::decode(&wire), body);
    }

    #[test]
    fn legacy_raw_text_decodes_as_textonly() {
        // A pre-envelope message (raw UTF-8, no magic) still opens.
        let body = MessageBody::decode(b"just raw text");
        assert_eq!(body.text, b"just raw text");
        assert_eq!(body.reply_to, None);
    }

    #[test]
    fn current_encoding_matches_golden_bytes() {
        // Pins the MTB1 wire layout. Reordering/adding a field, or changing the
        // bincode config, breaks these — protecting already-deployed v0.1.0 peers.
        let with_reply = MessageBody::new(b"hi".to_vec(), Some(EventId::new([7u8; 32])));
        assert_eq!(
            hex::encode(with_reply.encode()),
            "4d54423102000000000000006869\
01\
0707070707070707070707070707070707070707070707070707070707070707"
        );
        let no_reply = MessageBody::new(b"hi".to_vec(), None);
        assert_eq!(
            hex::encode(no_reply.encode()),
            "4d5442310200000000000000686900"
        );
        // Decode round-trip on the golden inputs.
        assert_eq!(MessageBody::decode(&with_reply.encode()), with_reply);
        assert_eq!(MessageBody::decode(&no_reply.encode()), no_reply);
    }

    #[test]
    fn sticker_round_trips_via_mtb2() {
        // A sticker ships as MTB2 v1 with the codepoint id + an emoji-char fallback.
        let s = MessageBody::sticker("1f602".to_string(), "😂".as_bytes().to_vec());
        let decoded = MessageBody::decode(&s.encode());
        assert_eq!(decoded, s);
        assert_eq!(decoded.sticker.as_deref(), Some("1f602"));
        assert_eq!(decoded.text, "😂".as_bytes());
        // A plain text message stays MTB1 (no sticker, byte-compatible with v0.1.0).
        assert!(s.encode().starts_with(b"MTB2"));
        assert!(
            MessageBody::new(b"hi".to_vec(), None)
                .encode()
                .starts_with(b"MTB1")
        );
    }

    #[test]
    fn forwarded_collection_round_trips_via_mtb3() {
        let body = MessageBody::forwarded_collection(ForwardedCollection {
            title: "聊天记录".into(),
            messages: vec![ForwardedMessageSnapshot {
                sender_id: "alice".into(),
                sender_name: "Alice".into(),
                wall_clock: 42,
                text: "hello".into(),
                sticker: None,
                attachment: None,
            }],
        });
        let encoded = body.encode();
        assert!(encoded.starts_with(b"MTB3"));
        assert_eq!(MessageBody::decode(&encoded), body);
    }

    #[test]
    fn forwarded_collection_enforces_receive_limits() {
        let row = ForwardedMessageSnapshot {
            sender_id: "a".into(),
            sender_name: "Alice".into(),
            wall_clock: 42,
            text: "hello".into(),
            sticker: None,
            attachment: None,
        };
        let decode = |messages| {
            MessageBody::decode(
                &MessageBody::forwarded_collection(ForwardedCollection {
                    title: "History".into(),
                    messages,
                })
                .encode(),
            )
            .forwarded
        };
        assert!(decode(vec![row.clone(); 100]).is_some());
        assert!(decode(vec![row.clone(); 101]).is_none());
        assert!(decode(Vec::new()).is_none());
        let mut nested = row;
        nested.attachment = Some(ForwardedAttachmentSnapshot {
            name: "nested.MTCHAT".into(),
            mime: "application/octet-stream".into(),
            bytes: vec![1],
        });
        assert!(decode(vec![nested]).is_none());
    }

    #[test]
    fn unknown_mtb3_shows_upgrade_notice_instead_of_binary_garbage() {
        let mut encoded = MSG_MAGIC_V3.to_vec();
        encoded.push(99);
        encoded.extend_from_slice(b"future-forwarded-payload");
        let decoded = MessageBody::decode(&encoded);
        assert_eq!(decoded.text, FORWARDED_UPGRADE_NOTICE);
        assert!(decoded.forwarded.is_none());
    }

    #[test]
    fn unknown_or_garbage_mtb2_falls_back_to_raw() {
        // An unknown MTB2 version, or a v1 frame whose body doesn't decode, must not panic
        // and must fall back to raw text rather than dropping the message.
        let mut unknown_version = b"MTB2".to_vec();
        unknown_version.push(99u8);
        unknown_version.extend_from_slice(b"whatever");
        assert_eq!(MessageBody::decode(&unknown_version).text, unknown_version);

        let mut bad_v1_body = b"MTB2".to_vec();
        bad_v1_body.push(1u8); // version 1, but not a valid WireV2 bincode
        bad_v1_body.extend_from_slice(b"\xff\xff");
        let body = MessageBody::decode(&bad_v1_body);
        assert_eq!(body.text, bad_v1_body);
        assert_eq!(body.sticker, None);
    }

    #[test]
    fn text_that_starts_like_magic_but_isnt_a_body_falls_back() {
        // Bytes beginning with the magic but not a valid body are treated as raw.
        let mut bytes = MSG_MAGIC.to_vec();
        bytes.extend_from_slice(&[0xFF, 0xFF]); // not a valid MessageBody encoding
        let body = MessageBody::decode(&bytes);
        assert_eq!(body.text, bytes);
        assert_eq!(body.reply_to, None);
    }
}
