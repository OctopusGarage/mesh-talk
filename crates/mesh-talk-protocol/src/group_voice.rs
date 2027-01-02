//! Native codec for the desktop group-voice-3 WebCrypto profile.
//! Scope and listener come from authenticated meeting state. Track material
//! belongs to one in-memory publication or one receiver admission.
use aws_lc_rs::{
    aead::{self, Aad, LessSafeKey, Nonce, UnboundKey},
    agreement::{self, ECDH_P256, PrivateKey},
    error::Unspecified,
    key_wrap::{AES_256, AesKek, KeyWrap},
    rand::{SecureRandom, SystemRandom},
    signature::{self, EcdsaKeyPair, KeyPair},
};
use hkdf::Hkdf;
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use zeroize::Zeroizing;

pub const SAMPLES: usize = 160;
const TAG: usize = 16;
const SIGNATURE: usize = 64;
pub const WIRE_BYTES: usize = SIGNATURE + SAMPLES + TAG;

#[derive(Clone)]
pub struct TrackScope(String);

impl TrackScope {
    pub fn new(group: &str, meeting: &str, stream: &str) -> Self {
        Self(serde_json::to_string(&[group, meeting, stream]).expect("JSON string array"))
    }
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct WrappedTrack {
    pub sender_key: String,
    pub wrapped_key: String,
    pub public_key: String,
}

fn point(raw: &str) -> Result<[u8; 65], Unspecified> {
    if !raw.starts_with("04") || raw.bytes().any(|byte| byte.is_ascii_uppercase()) {
        return Err(Unspecified);
    }
    let mut out = [0; 65];
    hex::decode_to_slice(raw, &mut out).map_err(|_| Unspecified)?;
    Ok(out)
}

fn wrapping_key(
    local: &PrivateKey,
    remote: &str,
    scope: &TrackScope,
    listener: &str,
    keys: &WrappedTrack,
    receiver: &str,
) -> Result<AesKek, Unspecified> {
    let peer = agreement::UnparsedPublicKey::new(&ECDH_P256, point(remote)?);
    let info = serde_json::to_vec(&[
        scope.0.as_str(),
        listener,
        &keys.sender_key,
        receiver,
        &keys.public_key,
    ])
    .map_err(|_| Unspecified)?;
    agreement::agree(local, peer, Unspecified, |secret| {
        let mut derived = Zeroizing::new([0; 32]);
        Hkdf::<Sha256>::new(Some(b"mesh-talk/group-voice-3/track-key"), secret)
            .expand(&info, derived.as_mut())
            .map_err(|_| Unspecified)?;
        AesKek::new(&AES_256, derived.as_ref())
    })
}

fn cipher(key: &[u8]) -> Result<LessSafeKey, Unspecified> {
    Ok(LessSafeKey::new(UnboundKey::new(&aead::AES_256_GCM, key)?))
}

fn nonce(n: u32) -> Nonce {
    let mut bytes = [0u8; 12];
    bytes[8..].copy_from_slice(&n.to_be_bytes());
    Nonce::assume_unique_for_key(bytes)
}

pub struct TrackReceiver(PrivateKey);

impl TrackReceiver {
    pub fn new() -> Result<Self, Unspecified> {
        PrivateKey::generate(&ECDH_P256).map(Self)
    }

    pub fn public_key(&self) -> Result<String, Unspecified> {
        Ok(hex::encode(self.0.compute_public_key()?.as_ref()))
    }

    pub fn accept(
        &self,
        scope: TrackScope,
        listener: &str,
        keys: &WrappedTrack,
    ) -> Result<TrackDecoder, Unspecified> {
        let verify = signature::UnparsedPublicKey::new(
            &signature::ECDSA_P256_SHA256_FIXED,
            point(&keys.public_key)?,
        );
        let k = wrapping_key(
            &self.0,
            &keys.sender_key,
            &scope,
            listener,
            keys,
            &self.public_key()?,
        )?;
        let mut wrapped = [0u8; 40];
        hex::decode_to_slice(&keys.wrapped_key, &mut wrapped).map_err(|_| Unspecified)?;
        let mut secret = Zeroizing::new([0u8; 40]);
        let unwrapped = k.unwrap(&wrapped, secret.as_mut())?;
        Ok(TrackDecoder {
            scope,
            verify,
            cipher: cipher(unwrapped)?,
        })
    }
}

pub struct TrackDecoder {
    scope: TrackScope,
    verify: signature::UnparsedPublicKey<[u8; 65]>,
    cipher: LessSafeKey,
}

impl TrackDecoder {
    pub fn open(&self, n: u32, wire: &[u8]) -> Result<[u8; SAMPLES], Unspecified> {
        if wire.len() != WIRE_BYTES {
            return Err(Unspecified);
        }
        let (signature, encrypted) = wire.split_at(SIGNATURE);
        self.verify.verify(encrypted, signature)?;
        let mut body = [0u8; SAMPLES + TAG];
        body.copy_from_slice(encrypted);
        self.cipher
            .open_in_place(nonce(n), Aad::from(self.scope.0.as_bytes()), &mut body)?
            .try_into()
            .map_err(|_| Unspecified)
    }
}

pub struct TrackPublisher {
    scope: TrackScope,
    signing: EcdsaKeyPair,
    secret: Zeroizing<[u8; 32]>,
    cipher: LessSafeKey,
    last: Option<u32>,
}

impl TrackPublisher {
    pub fn new(scope: TrackScope) -> Result<Self, Unspecified> {
        let mut secret = Zeroizing::new([0u8; 32]);
        SystemRandom::new().fill(secret.as_mut())?;
        let signing = EcdsaKeyPair::generate(&signature::ECDSA_P256_SHA256_FIXED_SIGNING)?;
        Ok(Self {
            scope,
            signing,
            cipher: cipher(secret.as_ref())?,
            secret,
            last: None,
        })
    }

    pub fn grant(&self, listener: &str, receiver: &str) -> Result<WrappedTrack, Unspecified> {
        let ephemeral = PrivateKey::generate(&ECDH_P256)?;
        let mut keys = WrappedTrack {
            sender_key: hex::encode(ephemeral.compute_public_key()?.as_ref()),
            public_key: hex::encode(self.signing.public_key().as_ref()),
            wrapped_key: String::new(),
        };
        let k = wrapping_key(&ephemeral, receiver, &self.scope, listener, &keys, receiver)?;
        keys.wrapped_key = hex::encode(k.wrap(self.secret.as_ref(), &mut [0; 40])?);
        Ok(keys)
    }

    pub fn seal(&mut self, n: u32, audio: &[u8; SAMPLES]) -> Result<[u8; WIRE_BYTES], Unspecified> {
        if self.last.is_some_and(|last| n <= last) {
            return Err(Unspecified);
        }
        self.last = Some(n);
        let mut wire = [0; WIRE_BYTES];
        let (signature, body) = wire.split_at_mut(SIGNATURE);
        body[..SAMPLES].copy_from_slice(audio);
        let tag = self.cipher.seal_in_place_separate_tag(
            nonce(n),
            Aad::from(self.scope.0.as_bytes()),
            &mut body[..SAMPLES],
        )?;
        body[SAMPLES..].copy_from_slice(tag.as_ref());
        signature.copy_from_slice(self.signing.sign(&SystemRandom::new(), body)?.as_ref());
        Ok(wire)
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    fn receiver() -> TrackReceiver {
        TrackReceiver(
            agreement::PrivateKey::from_private_key(&agreement::ECDH_P256, &[7; 32]).unwrap(),
        )
    }

    fn scope() -> TrackScope {
        TrackScope::new(&"1".repeat(64), "room-7", "stream-2")
    }

    const LISTENER: &str = "33333333333333333333333333333333";

    #[test]
    fn desktop_wrap_and_audio_open_only_in_the_approved_scope() {
        // Generated by wrapVoiceKey and sealVoiceFrame in distribution.ts.
        let raw: serde_json::Value = serde_json::from_str(r#"{"senderKey":"04009d163a0841bc81a786244dfa02e1deeeba17e7becf9ed37dcc173d4bb38ea368165990f4f4ac0110b309a2133d4a0e681bf35d98fe1bd5b94858fcb6f49a21","wrappedKey":"df71eb7684f4eb2acd865f8b932bf96b6129db0b4401e8f3a06128409bc9adbd3e01806c629e2b41","publicKey":"045f23a93ec008ffbe2f6f62cb47cb547fc0911fa832c5f5ab909c70cf7d699ba01022ee53bb62c2caa5fe1f8bb20b56b3196fb07bd29e8bd9e9827a7f3125d276","frame":"303da8317fbc350afc546ecf0cff05d02ec08492844252bf9d5456d83678d6108a466b3ab145a12fed964dce7dbe8933834894118be6127d30cb8df5021cd8e4c38a0ebeed5fd128535e1ee5003b8da25abe50bdecdab6f4f936d40e8b42f7d817795d53e57a0320de50176bec506d0f9370415c30b24a80139769a7fdd4965a634686d5a243a4bdd880bd6c37702a95e604773f7339a3fadbd4fdc511cafc7f5f51ea7cdfa568256f86e5a553322c1aae28ab39f0d3769b3e6bf49250393a2afe48db36042c7df88b8321beb7c530f3b5badff7d64c00de68a4a365b21aa1a6276fa95f48a054116ec940d70d4bf6c9"}"#).unwrap();
        let wire = hex::decode(raw["frame"].as_str().unwrap()).unwrap();
        let keys: WrappedTrack = serde_json::from_value(raw).unwrap();
        let receiver = receiver();
        let key = receiver.accept(scope(), LISTENER, &keys).unwrap();
        assert_eq!(
            key.open(513, &wire).unwrap(),
            std::array::from_fn(|x| x as u8)
        );
        assert!(key.open(514, &wire).is_err());
        assert!(key.open(513, &wire[..239]).is_err());
        assert!(receiver.accept(scope(), &"4".repeat(32), &keys).is_err());
        let other = TrackScope::new(&"1".repeat(64), "room-8", "stream-2");
        assert!(receiver.accept(other, LISTENER, &keys).is_err());
        let mut stale = wire;
        stale[16] ^= 1;
        assert!(key.open(513, &stale).is_err());
    }

    #[test]
    fn independent_publications_have_fresh_keys_and_never_repeat_a_frame_number() {
        let receiver = receiver();
        let public = receiver.public_key().unwrap();
        let mut publisher = TrackPublisher::new(scope()).unwrap();
        let keys = publisher.grant(LISTENER, &public).unwrap();
        let second = publisher.grant(LISTENER, &public).unwrap();
        assert_ne!(keys.sender_key, second.sender_key);
        assert_ne!(keys.wrapped_key, second.wrapped_key);
        assert_eq!(keys.public_key, second.public_key);
        assert!(publisher.grant(LISTENER, &"0".repeat(130)).is_err());
        let key = receiver.accept(scope(), LISTENER, &keys).unwrap();
        let frame = std::array::from_fn(|n| n as u8);
        let wire = publisher.seal(513, &frame).unwrap();
        assert_eq!(key.open(513, &wire).unwrap(), frame);
        assert!(publisher.seal(513, &frame).is_err());
        assert!(publisher.seal(510, &frame).is_err());
        let foreign = TrackReceiver::new().unwrap();
        assert!(foreign.accept(scope(), LISTENER, &keys).is_err());
        let mut next = TrackPublisher::new(scope()).unwrap();
        assert!(key.open(513, &next.seal(513, &frame).unwrap()).is_err());
    }
}
