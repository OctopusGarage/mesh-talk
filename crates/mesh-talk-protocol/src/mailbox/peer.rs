//! Single-hop client custody. A helper cannot authorize a deposit on the
//! recipient's behalf, even if it knows the pair's mailbox locator.
use crate::device::{DeviceIdentity, PublicIdentity};
use crate::legacy_event::{ConversationId, Event, EventId};
use bincode::Options;
use serde::{Deserialize, Serialize};

pub const PREFIX: &[u8] = b"MT-PeerMailbox-1\0";
pub const LEASE_SECONDS: u64 = 72 * 3600;
#[derive(Clone, Serialize, Deserialize, Debug, PartialEq, Eq)]
pub struct Grant {
    pub sender: PublicIdentity,
    pub recipient: PublicIdentity,
    pub helper: PublicIdentity,
    pub scope: ConversationId,
    pub until: u64,
}
#[derive(Clone, Serialize, Deserialize)]
pub struct Permit {
    pub grant: Grant,
    signature: Vec<u8>,
}
impl Grant {
    fn bytes(&self) -> Vec<u8> {
        bincode::serialize(&(b"mesh-talk-peer-mailbox-grant-v1", self)).expect("fixed-size grant")
    }
    pub fn sign(self, key: &DeviceIdentity) -> Permit {
        let signature = key.sign(&self.bytes()).to_vec();
        Permit {
            grant: self,
            signature,
        }
    }
}
impl Permit {
    pub fn valid(&self, now: u64) -> bool {
        let g = &self.grant;
        g.until > now
            && g.until <= now.saturating_add(LEASE_SECONDS)
            && g.sender.ed25519_pub != g.recipient.ed25519_pub
            && g.helper.ed25519_pub != g.recipient.ed25519_pub
            && g.helper.ed25519_pub != g.sender.ed25519_pub
            && self
                .signature
                .as_slice()
                .try_into()
                .is_ok_and(|sig| DeviceIdentity::verify(&g.recipient.ed25519_pub, &g.bytes(), sig))
    }
}
#[derive(Serialize, Deserialize)]
pub enum Frame {
    Register(Permit),
    Probe {
        recipient: String,
        scope: ConversationId,
    },
    Granted(Permit),
    Deposit {
        scope: ConversationId,
        recipient: String,
        envelope: Box<Event>,
    },
    Fetch {
        scope: ConversationId,
        after: Option<EventId>,
    },
    Envelope(Box<Event>),
    Acknowledge {
        scope: ConversationId,
        id: EventId,
    },
    Revoke {
        scope: ConversationId,
    },
    Empty,
    Held,
    Renew,
}
fn codec() -> impl Options {
    bincode::DefaultOptions::new()
        .with_fixint_encoding()
        .with_limit(64_000)
        .reject_trailing_bytes()
}
impl Frame {
    pub fn encode(&self) -> Option<Vec<u8>> {
        let mut bytes = PREFIX.to_vec();
        codec().serialize_into(&mut bytes, self).ok()?;
        Some(bytes)
    }
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        let body = bytes.strip_prefix(PREFIX)?;
        if body.len() > 64_000 {
            return None;
        }
        codec().deserialize(body).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn peer_mailbox_permit_binds_all_keys_scope_and_expiration() {
        let key = DeviceIdentity::generate();
        let g = Grant {
            sender: DeviceIdentity::generate().public(),
            recipient: key.public(),
            helper: DeviceIdentity::generate().public(),
            scope: ConversationId::new([1; 32]),
            until: 100 + LEASE_SECONDS,
        };
        let permit = g.clone().sign(&key);
        assert!(permit.valid(100));
        assert!(!permit.valid(99));
        assert!(!permit.valid(g.until));
        assert!(!g.clone().sign(&DeviceIdentity::generate()).valid(100));
        let mut altered = permit.clone();
        altered.grant.scope = ConversationId::new([2; 32]);
        assert!(!altered.valid(100));
        let mut altered = permit.clone();
        std::mem::swap(&mut altered.grant.sender, &mut altered.grant.helper);
        assert!(!altered.valid(100));
        let mut bytes = Frame::Granted(permit).encode().unwrap();
        assert!(matches!(Frame::decode(&bytes),Some(Frame::Granted(p)) if p.valid(100)));
        bytes.push(0);
        assert!(Frame::decode(&bytes).is_none());
        assert!(Frame::decode(&bytes[..9]).is_none());
    }
}
