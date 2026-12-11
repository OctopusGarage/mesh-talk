//! Two ordinary opaque records carry a signed event that fits a direct frame
//! but exceeds the largest deployed padding bucket. The encrypted head names
//! the exact tail. Both records stay within the deployed relay shape.
use super::*;

const PART: usize = 32768;
const HEAD: &[u8] = b"MTSG1H";
const TAIL: &[u8] = b"MTSG1T";

impl RelayMailbox {
    fn segment(&self, tag: &[u8], reference: EventId, bytes: &[u8]) -> Result<Event, MailboxError> {
        let body = [tag, reference.as_bytes(), bytes].concat();
        let carrier = Event::new(
            &self.signer,
            self.id,
            0,
            vec![],
            0,
            0,
            EventKind::Message,
            body,
        );
        self.wrap_record(&carrier, true)
    }

    /// Returns the tail followed by the head, in publication order.
    pub fn segment_event(&self, event: &Event) -> Result<[Event; 2], MailboxError> {
        let size = bincode::serialized_size(event).map_err(|_| MailboxError::InvalidEnvelope)?;
        if size <= MAX_INNER_BYTES as u64 || size > LEGACY_MAX_PLAINTEXT as u64 {
            return Err(MailboxError::TooLarge);
        }
        if !self.valid_inner_scope(event)
            || !event.is_canonical()
            || !event.verify_integrity()
            || !event.verify_signature()
        {
            return Err(MailboxError::InvalidEnvelope);
        }
        let bytes = bincode::serialize(event).map_err(|_| MailboxError::InvalidEnvelope)?;
        let tail = self.segment(TAIL, event.id, &bytes[PART..])?;
        let head = self.segment(HEAD, tail.id, &bytes[..PART])?;
        Ok([tail, head])
    }

    fn segment_body<'a>(&self, carrier: &'a Event, tag: &[u8]) -> Option<(EventId, &'a [u8])> {
        if carrier.conversation_id != self.id
            || carrier.author != Author::from_ed25519(self.signer.public().ed25519_pub)
        {
            return None;
        }
        let (id, data) = carrier.ciphertext.strip_prefix(tag)?.split_at_checked(32)?;
        Some((EventId::new(id.try_into().ok()?), data))
    }

    pub fn segment_tail_id(&self, outer: &Event) -> Option<EventId> {
        // A fixed-size head occupies the 56 KiB padding bucket.
        if outer.ciphertext.len() != BUCKETS[4] + 28 {
            return None;
        }
        let opened = self.open_record(outer, true).ok()?;
        self.segment_body(&opened, HEAD)
            .filter(|(_, bytes)| bytes.len() == PART)
            .map(|(id, _)| id)
    }

    pub fn assemble_event(&self, head: &Event, tail: &Event) -> Result<Event, MailboxError> {
        let opened = self.open_record(head, true)?;
        let (expected, prefix) = self
            .segment_body(&opened, HEAD)
            .ok_or(MailboxError::InvalidEnvelope)?;
        if prefix.len() != PART || tail.id != expected {
            return Err(MailboxError::InvalidEnvelope);
        }
        let opened_tail = self.open_record(tail, true)?;
        let (original, suffix) = self
            .segment_body(&opened_tail, TAIL)
            .ok_or(MailboxError::InvalidEnvelope)?;
        let len = prefix.len() + suffix.len();
        if !(MAX_INNER_BYTES + 1..=LEGACY_MAX_PLAINTEXT).contains(&len) {
            return Err(MailboxError::TooLarge);
        }
        let event: Event = bincode::DefaultOptions::new()
            .with_fixint_encoding()
            .with_limit(LEGACY_MAX_PLAINTEXT as u64)
            .reject_trailing_bytes()
            .deserialize(&[prefix, suffix].concat())
            .map_err(|_| MailboxError::InvalidEnvelope)?;
        if !self.valid_inner_scope(&event)
            || event.id != original
            || !event.is_canonical()
            || !event.verify_integrity()
            || !event.verify_signature()
        {
            return Err(MailboxError::InvalidEnvelope);
        }
        Ok(event)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn segmented_event_preserves_original_and_rejects_partial_or_mixed_records() {
        let sender = DeviceIdentity::generate();
        let recipient = DeviceIdentity::generate();
        let relay = DeviceIdentity::generate();
        let outgoing = RelayMailbox::new(&sender, &recipient.public(), &relay.public()).unwrap();
        let incoming = RelayMailbox::new(&recipient, &sender.public(), &relay.public()).unwrap();
        let make = |byte| {
            Event::new(
                &sender,
                ConversationId::new([7; 32]),
                3,
                vec![],
                1,
                1,
                EventKind::Message,
                vec![byte; 62_000],
            )
        };
        let original = make(1);
        let [tail, head] = outgoing.segment_event(&original).unwrap();
        assert_eq!(incoming.segment_tail_id(&head), Some(tail.id));
        assert!(envelope_shape(&head) && envelope_shape(&tail));
        assert!(incoming.open(&head).is_err() && incoming.open(&tail).is_err());
        assert_eq!(incoming.assemble_event(&head, &tail).unwrap(), original);
        assert_eq!(
            outgoing.segment_event(&original).unwrap(),
            [tail.clone(), head.clone()]
        );
        assert!(incoming.assemble_event(&head, &head).is_err());
        let [other, _] = outgoing.segment_event(&make(2)).unwrap();
        assert!(incoming.assemble_event(&head, &other).is_err());
        let mut tampered = tail;
        tampered.ciphertext[20] ^= 1;
        assert!(incoming.assemble_event(&head, &tampered).is_err());
    }
}
