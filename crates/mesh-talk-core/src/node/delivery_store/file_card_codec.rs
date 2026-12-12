//! Compatibility for the two unversioned file card layouts in MTDOB1 and MTDTX1.
//! A card terminates its authenticated frame, including inside transaction wrappers.
//! Keep this property when adding variants. Future formats need a distinct tag.
use super::{ConversationId, EventId, FileCard, FileCompletionBinding, FileDestination};
use crate::file::TransferMode;
use bincode::Options;
use serde::de::{Deserialize, Deserializer, Error, SeqAccess, Visitor};
use std::fmt;

type Destinations = Vec<FileDestination>;
type Binding = Option<FileCompletionBinding>;
type Tail = (TransferMode, Destinations, Binding);

// The store admits 64 destinations. Even a full set of device references and
// the optional certificate fit well below this per-card scratch bound.
const MAX_TAIL: usize = 64 * 1024;

struct CardTail;

impl<'de> Visitor<'de> for CardTail {
    type Value = Tail;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a complete delivery file card suffix")
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Tail, A::Error> {
        // The SDK supplies one authenticated bincode slice. Its tuple decoder
        // reports end of slice as an error, not None. Reading u8 has no invalid
        // bit patterns. Require an exact parse of the entire collected suffix.
        let mut bytes = Vec::new();
        while let Ok(Some(byte)) = seq.next_element::<u8>() {
            if bytes.len() == MAX_TAIL {
                return Err(A::Error::custom("oversized file card"));
            }
            bytes.push(byte);
        }
        let codec = bincode::DefaultOptions::new()
            .with_fixint_encoding()
            .with_limit(MAX_TAIL as u64)
            .reject_trailing_bytes();
        let count_fits = |offset: usize| {
            bytes.get(offset..offset + 8).is_some_and(|b| {
                u64::from_le_bytes(b.try_into().unwrap())
                    <= super::DeliveryLimits::default().destinations as u64
            })
        };
        let current = count_fits(4)
            .then(|| codec.deserialize::<Tail>(&bytes).ok())
            .flatten();
        let legacy = count_fits(0)
            .then(|| codec.deserialize::<(Destinations, Binding)>(&bytes).ok())
            .flatten();
        match (current, legacy) {
            (Some(tail), None) => Ok(tail),
            (None, Some((destinations, binding))) => {
                Ok((TransferMode::Encrypted, destinations, binding))
            }
            _ => Err(A::Error::custom("invalid or ambiguous file card")),
        }
    }
}

struct Suffix(Tail);

impl<'de> Deserialize<'de> for Suffix {
    fn deserialize<D: Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        de.deserialize_tuple(MAX_TAIL + 1, CardTail).map(Self)
    }
}

impl<'de> Deserialize<'de> for FileCard {
    fn deserialize<D: Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        let (
            id,
            conversation,
            wall_clock,
            file_conversation,
            final_chunk,
            chunk_count,
            Suffix((transfer_mode, destinations, completion_binding)),
        ) = <(
            EventId,
            ConversationId,
            u64,
            ConversationId,
            Option<EventId>,
            u32,
            Suffix,
        )>::deserialize(de)?;
        Ok(Self {
            id,
            conversation,
            wall_clock,
            file_conversation,
            final_chunk,
            chunk_count,
            transfer_mode,
            destinations,
            completion_binding,
        })
    }
}
