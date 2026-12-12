//! Plain attachment custody control frames. Payload bytes use the native file protocol.
use crate::account::Account;
use crate::device::{DeviceIdentity, PublicIdentity};
use bincode::Options;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

const MAGIC: &[u8; 4] = b"MPC2";
const DOMAIN: &[u8] = b"mesh-talk/plain-attachment-custody/v1\0";
const WITHDRAWAL_DOMAIN: &[u8] = b"mesh-talk/plain-attachment-withdrawal/v1\0";
const MAX_CONTROL_BYTES: usize = 40 * 1024;
const MAX_MANIFEST_BYTES: usize = 32 * 1024;

/// A publisher authorizes one relay to serve an exact file to one device.
/// The manifest independently binds the original signer of the range index.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Grant {
    pub file: [u8; 32],
    pub manifest: Vec<u8>,
    pub publisher: PublicIdentity,
    pub revoker: [u8; 32],
    pub recipient: PublicIdentity,
    pub relay: PublicIdentity,
    pub expires_at_ms: u64,
    signature: Vec<u8>,
}

impl Grant {
    pub fn issue(
        publisher: &DeviceIdentity,
        account: &Account,
        recipient: PublicIdentity,
        relay: PublicIdentity,
        file: [u8; 32],
        manifest: Vec<u8>,
        expires_at_ms: u64,
    ) -> Option<Self> {
        let mut grant = Self {
            file,
            manifest,
            publisher: publisher.public(),
            revoker: account.public().ed25519_pub,
            recipient,
            relay,
            expires_at_ms,
            signature: Vec::new(),
        };
        grant.signature = publisher.sign(&grant.signable()?).to_vec();
        Some(grant)
    }

    fn signable(&self) -> Option<Vec<u8>> {
        if self.manifest.is_empty() || self.manifest.len() > MAX_MANIFEST_BYTES {
            return None;
        }
        let mut bytes = DOMAIN.to_vec();
        bincode::DefaultOptions::new()
            .with_fixint_encoding()
            .serialize_into(
                &mut bytes,
                &(
                    self.file,
                    &self.manifest,
                    &self.publisher,
                    self.revoker,
                    &self.recipient,
                    &self.relay,
                    self.expires_at_ms,
                ),
            )
            .ok()?;
        Some(bytes)
    }

    pub fn id(&self) -> [u8; 32] {
        Sha256::digest(&self.signature).into()
    }

    pub fn manifest_digest(&self) -> [u8; 32] {
        Sha256::digest(&self.manifest).into()
    }

    pub fn verify(&self, relay: &PublicIdentity, now_ms: u64, max_age_ms: u64) -> bool {
        let Ok(signature) = self.signature.as_slice().try_into() else {
            return false;
        };
        if &self.relay != relay
            || self.expires_at_ms <= now_ms
            || self.expires_at_ms > now_ms.saturating_add(max_age_ms)
        {
            return false;
        }
        self.signable().is_some_and(|bytes| {
            DeviceIdentity::verify(&self.publisher.ed25519_pub, &bytes, signature)
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Withdrawal {
    pub account: [u8; 32],
    pub file: [u8; 32],
    pub expires_at_ms: u64,
    signature: Vec<u8>,
}

impl Withdrawal {
    pub fn issue(account: &Account, file: [u8; 32], expires_at_ms: u64) -> Self {
        let mut withdrawal = Self {
            account: account.public().ed25519_pub,
            file,
            expires_at_ms,
            signature: Vec::new(),
        };
        withdrawal.signature = account.sign(&withdrawal.signable()).to_vec();
        withdrawal
    }

    fn signable(&self) -> Vec<u8> {
        [
            WITHDRAWAL_DOMAIN,
            &self.account,
            &self.file,
            &self.expires_at_ms.to_be_bytes(),
        ]
        .concat()
    }

    pub fn verify(&self, now_ms: u64, max_age_ms: u64) -> bool {
        let Ok(signature) = self.signature.as_slice().try_into() else {
            return false;
        };
        self.expires_at_ms > now_ms
            && self.expires_at_ms <= now_ms.saturating_add(max_age_ms)
            && DeviceIdentity::verify(&self.account, &self.signable(), signature)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Frame {
    Reserve(Box<Grant>),
    Fetch {
        file: [u8; 32],
        manifest_digest: [u8; 32],
    },
    Admitted,
    Unavailable,
    Held,
    Withdraw(Box<Withdrawal>),
    Withdrawn,
}

pub fn is_custody_control(bytes: &[u8]) -> bool {
    bytes.starts_with(MAGIC)
}

pub fn encode(frame: &Frame) -> Option<Vec<u8>> {
    let mut bytes = MAGIC.to_vec();
    bincode::DefaultOptions::new()
        .with_fixint_encoding()
        .with_limit(MAX_CONTROL_BYTES as u64)
        .serialize_into(&mut bytes, frame)
        .ok()?;
    (bytes.len() <= MAX_CONTROL_BYTES).then_some(bytes)
}

pub fn decode(bytes: &[u8]) -> Option<Frame> {
    if bytes.len() > MAX_CONTROL_BYTES {
        return None;
    }
    bincode::DefaultOptions::new()
        .with_fixint_encoding()
        .with_limit(MAX_CONTROL_BYTES as u64)
        .reject_trailing_bytes()
        .deserialize(bytes.strip_prefix(MAGIC)?)
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grant_binds_relay_recipient_manifest_and_bounded_lifetime() {
        let publisher = DeviceIdentity::generate();
        let recipient = DeviceIdentity::generate().public();
        let relay = DeviceIdentity::generate().public();
        let account = Account::generate();
        let mut grant = Grant::issue(
            &publisher,
            &account,
            recipient,
            relay.clone(),
            [1; 32],
            vec![2],
            200,
        )
        .unwrap();
        assert!(grant.verify(&relay, 100, 100));
        assert!(!grant.verify(&relay, 100, 99));
        assert!(!grant.verify(&relay, 200, 100));
        assert!(!grant.verify(&publisher.public(), 100, 100));
        let bytes = encode(&Frame::Reserve(Box::new(grant.clone()))).unwrap();
        let Some(Frame::Reserve(decoded)) = decode(&bytes) else {
            panic!("expected a reserve request");
        };
        assert_eq!(*decoded, grant);
        grant.recipient.ed25519_pub[0] ^= 1;
        assert!(!grant.verify(&relay, 100, 100));
        let mut withdrawal = Withdrawal::issue(&account, grant.file, 200);
        assert_eq!(withdrawal.account, grant.revoker);
        assert!(withdrawal.verify(100, 100));
        withdrawal.file[0] ^= 1;
        assert!(!withdrawal.verify(100, 100));
    }
}
