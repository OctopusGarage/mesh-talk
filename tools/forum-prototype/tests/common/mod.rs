use ed25519_dalek::{Signature, SigningKey};
pub type Id = [u8; 64];
#[derive(Clone)]
pub struct Op {
    pub id: Id,
    pub body: Vec<u8>,
}
pub fn key(device: u8) -> SigningKey {
    SigningKey::from_bytes(&[device; 32])
}
impl Op {
    // Fixed test domain, device, desired state, random operation nonce, parent signatures.
    pub fn verify(&self) -> bool {
        self.body.len() >= 19
            && (self.body.len() - 19).is_multiple_of(64)
            && self.body[0] == 42
            && matches!(self.body[1], 1 | 2)
            && self.body[2] <= 1
            && key(self.body[1])
                .verifying_key()
                .verify_strict(&self.body, &Signature::from_bytes(&self.id))
                .is_ok()
    }
    pub fn parents(&self) -> impl Iterator<Item = Id> + '_ {
        self.body[19..].as_chunks::<64>().0.iter().copied()
    }
}
