//! Track-local authenticated UDP envelopes. Control grants carry the 32-byte
//! key over the existing private signaling channel. Only a hash selector and
//! HMAC are visible on the UDP wire.
use rand_core::{OsRng, RngCore};
use ring::{digest, hmac};
use serde::{Deserialize, Serialize};
use std::io;
use zeroize::Zeroize;

pub const MAX_MEDIA_BYTES: usize = 1200;
const MAGIC: &[u8; 4] = b"MVF1";
const HEADER: usize = 4 + 1 + 16;
const TAG: usize = 32;
pub(super) const MAX_PACKET: usize = HEADER + 9 + MAX_MEDIA_BYTES + TAG;
pub(super) const BIND: u8 = 1;
pub(super) const CHALLENGE: u8 = 2;
pub(super) const RESPONSE: u8 = 3;
pub(super) const READY: u8 = 4;
pub(super) const PUBLISH: u8 = 5;
pub(super) const MEDIA: u8 = 6;
pub(super) const PROBE: u8 = 7;
pub(super) const PROOF: u8 = 8;

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Capability(pub [u8; 32]);

impl std::fmt::Debug for Capability {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Capability([redacted])")
    }
}

impl Capability {
    pub(super) fn random() -> Self {
        let mut bytes = [0; 32];
        OsRng.fill_bytes(&mut bytes);
        Self(bytes)
    }
    pub(super) fn selector(&self) -> [u8; 16] {
        digest::digest(&digest::SHA256, &self.0).as_ref()[..16]
            .try_into()
            .unwrap()
    }
    fn key(&self) -> hmac::Key {
        hmac::Key::new(hmac::HMAC_SHA256, &self.0)
    }
}

fn start(bytes: &mut Vec<u8>, kind: u8) {
    bytes.clear();
    bytes.extend_from_slice(MAGIC);
    bytes.push(kind);
    bytes.resize(HEADER, 0);
}

pub(super) fn sign(bytes: &mut [u8], key: &Capability, selector: &[u8; 16]) {
    bytes[5..HEADER].copy_from_slice(selector);
    let (message, tag) = bytes.split_at_mut(bytes.len() - TAG);
    tag.copy_from_slice(hmac::sign(&key.key(), message).as_ref());
}

pub(super) fn envelope(key: &Capability, kind: u8, data: &[u8]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(HEADER + data.len() + TAG);
    start(&mut bytes, kind);
    bytes.extend_from_slice(data);
    bytes.resize(bytes.len() + TAG, 0);
    sign(&mut bytes, key, &key.selector());
    bytes
}

pub(super) fn header(packet: &[u8]) -> Option<(u8, [u8; 16])> {
    if !(HEADER + TAG..=MAX_PACKET).contains(&packet.len()) || !packet.starts_with(MAGIC) {
        return None;
    }
    Some((packet[4], packet[5..HEADER].try_into().ok()?))
}

pub(super) fn verified<'a>(key: &Capability, kind: u8, packet: &'a [u8]) -> Option<&'a [u8]> {
    if header(packet)? != (kind, key.selector()) {
        return None;
    }
    let (message, tag) = packet.split_at(packet.len() - TAG);
    hmac::verify(&key.key(), message, tag).ok()?;
    Some(&message[HEADER..])
}

/// Send to the address in the authenticated subscription grant.
pub fn bind_request(key: &Capability) -> Vec<u8> {
    envelope(key, BIND, &[0; 16])
}
/// Echo the relay's unpredictable challenge from the receiving socket.
pub fn bind_response(key: &Capability, challenge: &[u8]) -> Option<Vec<u8>> {
    let nonce = verified(key, CHALLENGE, challenge)?;
    (nonce.len() == 16).then(|| envelope(key, RESPONSE, nonce))
}
pub fn bind_ready(key: &Capability, packet: &[u8]) -> bool {
    verified(key, READY, packet).is_some_and(|data| data.is_empty())
}

pub(super) fn prepare_media(bytes: &mut Vec<u8>, kind: u8, hops: u8, seq: u64, sealed: &[u8]) {
    start(bytes, kind);
    bytes.push(hops);
    bytes.extend_from_slice(&seq.to_be_bytes());
    bytes.extend_from_slice(sealed);
    bytes.resize(bytes.len() + TAG, 0);
}

/// The track generation owns the monotonic sequence space.
pub fn publish_packet(key: &Capability, sequence: u64, sealed: &[u8]) -> io::Result<Vec<u8>> {
    if sealed.is_empty() || sealed.len() > MAX_MEDIA_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid media size",
        ));
    }
    let mut bytes = Vec::with_capacity(HEADER + 9 + sealed.len() + TAG);
    prepare_media(&mut bytes, PUBLISH, 0, sequence, sealed);
    sign(&mut bytes, key, &key.selector());
    Ok(bytes)
}

pub(super) fn fields(data: &[u8]) -> Option<(u8, u64, &[u8])> {
    if !(10..=9 + MAX_MEDIA_BYTES).contains(&data.len()) {
        return None;
    }
    Some((
        data[0],
        u64::from_be_bytes(data[1..9].try_into().ok()?),
        &data[9..],
    ))
}

/// Verify forwarding provenance. Endpoints independently authenticate and open
/// the sealed frame and enforce the track's sequence window before playback.
pub fn receive_packet<'a>(key: &Capability, packet: &'a [u8]) -> Option<(u64, &'a [u8])> {
    let (hops, seq, sealed) = fields(verified(key, MEDIA, packet)?)?;
    (1..=super::MAX_HOPS)
        .contains(&hops)
        .then_some((seq, sealed))
}

impl Drop for Capability {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}
