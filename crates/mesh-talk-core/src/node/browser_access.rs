//! A browser proves possession of its enrolled signing key for each lookup.
//! Outstanding challenges belong to the lifetime of this gateway listener.
use super::Node;
use crate::discovery::Announce;
use crate::identity::device::{DeviceIdentity, PublicIdentity};
use rand_core::{OsRng, RngCore};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub struct BrowserAccess {
    node: Arc<Node>,
    challenges: Mutex<HashMap<[u8; 32], Instant>>,
}

impl BrowserAccess {
    pub fn new(node: Arc<Node>) -> Self {
        Self {
            node,
            challenges: Mutex::new(HashMap::new()),
        }
    }

    pub fn node(&self) -> &Node {
        &self.node
    }

    /// Echo a fresh client nonce in a gateway-signed challenge so a changed
    /// address cannot solicit the phone's identity or intended recipient.
    pub fn challenge(&self, client: &[u8; 32]) -> Option<([u8; 32], [u8; 64])> {
        let now = Instant::now();
        let mut nonce = [0; 32];
        OsRng.fill_bytes(&mut nonce);
        {
            let mut pending = self.challenges.lock().expect("browser challenges");
            pending.retain(|_, expires| *expires > now);
            if pending.len() >= 256 {
                return None;
            }
            pending.insert(nonce, now + Duration::from_secs(30));
        }
        let signed = [b"mesh-talk-browser-challenge-v1".as_slice(), client, &nonce].concat();
        Some((nonce, self.node.identity.sign(&signed)))
    }

    /// The signed target is a device fingerprint. Expose only an exact, policy-
    /// eligible native proof. A lookup grants no network route or message access.
    pub async fn recipient(
        &self,
        device: &PublicIdentity,
        nonce: [u8; 32],
        target: [u8; 16],
        signature: [u8; 64],
    ) -> Result<Option<Announce>, super::NodeError> {
        let denied = || super::NodeError::Authorization("browser lookup denied".into());
        let expires = self
            .challenges
            .lock()
            .expect("browser challenges")
            .remove(&nonce)
            .ok_or_else(denied)?;
        if expires <= Instant::now() {
            return Err(denied());
        }
        let source = self.node.identity.public();
        let signed = [
            b"mesh-talk-browser-recipient-v1".as_slice(),
            &source.ed25519_pub,
            &nonce,
            &target,
        ]
        .concat();
        if !DeviceIdentity::verify(&device.ed25519_pub, &signed, &signature) {
            return Err(denied());
        }
        let _transition = self.node.privacy.gate.read().await;
        if !self
            .node
            .account_devices
            .lock()
            .expect("account devices")
            .is_certified_device(device, &self.node.account_id())
        {
            return Err(denied());
        }
        Ok(self
            .node
            .historical_identity_proof(&hex::encode(target))
            .filter(|p| {
                !p.post_office
                    && p.account_cert.is_some()
                    && p.verify()
                    && self.node.known_account_allowed(&p.public())
                    && self.node.personal_peer_allowed(&p.public(), Some(p))
            }))
    }
}
