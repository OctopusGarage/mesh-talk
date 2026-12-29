//! Account consent and short-lived device proofs for the presence directory.
//! Account grants and voluntary device participation have distinct signed domains.
use crate::device::DeviceIdentity;
use sha2::{Digest, Sha256};

pub const MAX_INTERESTS: usize = 64;
const GRANT: &str = "mesh-talk-availability-grant-v1";
const PARTICIPANT: &str = "mesh-talk-directory-participant-v2";
const LEASE: &str = "mesh-talk-availability-lease-v1";

fn key(value: &str) -> bool {
    value.len() == 64 && super::lower_hex(value)
}

/// The public directory carries the same certified announcement as native
/// federation. The adapter passes the two device keys, issuer, certificate
/// signature and announcement signature in that order. Lease and carrier
/// authorization are checked separately by the receiving office.
#[cfg_attr(
    all(target_arch = "wasm32", target_os = "unknown"),
    wasm_bindgen::prelude::wasm_bindgen
)]
pub fn verify_directory_announcement(id: &str, name: &str, port: u16, proof: &[u8]) -> bool {
    use crate::{account::DeviceCertificate, discovery::announce::Announce};
    if id.len() != 32 || name.len() > 1024 || proof.len() != 224 {
        return false;
    }
    let device = proof[..32].try_into().expect("checked length");
    Announce {
        user_id: id.into(),
        ed25519_pub: device,
        x25519_pub: proof[32..64].try_into().expect("checked length"),
        name: name.into(),
        tcp_port: port,
        post_office: false,
        account_cert: Some(DeviceCertificate {
            account_ed25519_pub: proof[64..96].try_into().expect("checked length"),
            device_ed25519_pub: device,
            signature: proof[96..160].try_into().expect("checked length"),
        }),
        sig: proof[160..].to_vec(),
    }
    .valid_presence()
}

/// Rotating reference for an authorized audience. An operator with the
/// admitted account keys can correlate interests. Never include profile data.
#[cfg_attr(
    all(target_arch = "wasm32", target_os = "unknown"),
    wasm_bindgen::prelude::wasm_bindgen
)]
pub fn availability_reference(owner: &str, viewer: &str, through: u64) -> String {
    hex::encode(Sha256::digest(format!(
        "mesh-talk-availability-audience-v1\n{owner}\n{viewer}\n{through}"
    )))
}

/// Match a public participant by the same account id stored in an existing
/// verified phone roster. Private account grants keep their v1 references.
#[cfg_attr(
    all(target_arch = "wasm32", target_os = "unknown"),
    wasm_bindgen::prelude::wasm_bindgen
)]
pub fn participant_reference(owner: &str, viewer_key: &str, through: u64) -> String {
    let mut bytes = [0; 32];
    if hex::decode_to_slice(viewer_key, &mut bytes).is_err() {
        return String::new();
    }
    availability_reference(owner, &crate::IDENTITY.account_id(&bytes), through)
}

pub fn grant_text(
    owner: &str,
    device: &str,
    generation: &str,
    through: u64,
    audience: &str,
    rights: &str,
) -> String {
    let domain = if rights == "dps" { PARTICIPANT } else { GRANT };
    format!("{domain}\n{owner}\n{device}\n{generation}\n{through}\n{audience}\n{rights}")
}

/// Explicit opt-in to public discovery by a certified device. A device
/// signature is never valid in place of a private account grant. A host
/// must separately authorize the caller and check live device revocations.
#[cfg_attr(
    all(target_arch = "wasm32", target_os = "unknown"),
    wasm_bindgen::prelude::wasm_bindgen
)]
pub fn verify_participant(now: u64, input: &str, proof: &str) -> bool {
    if input.len() > 320 || proof.len() != 256 || !super::lower_hex(proof) {
        return false;
    }
    let fields: Vec<_> = input.split('\n').collect();
    let [PARTICIPANT, owner, device, "1", through, audience, "dps"] = fields.as_slice() else {
        return false;
    };
    if !key(owner)
        || !key(device)
        || !key(audience)
        || !valid_signed_number(through)
        || !through
            .parse::<u64>()
            .is_ok_and(|end| end > now && end <= now.saturating_add(86400))
    {
        return false;
    }
    let (cert, signature) = proof.split_at(128);
    let (Ok(account), Ok(phone), Ok(cert)) =
        (hex::decode(owner), hex::decode(device), hex::decode(cert))
    else {
        return false;
    };
    super::verify_certificate(&account, &phone, &cert) && verify(device, input, signature)
}

fn valid_signed_number(value: &str) -> bool {
    value
        .parse::<u64>()
        .is_ok_and(|n| n > 0 && n < (1 << 53) && n.to_string() == value)
}

fn verify(key: &str, message: &str, proof: &str) -> bool {
    let (mut public, mut signature) = ([0; 32], [0; 64]);
    hex::decode_to_slice(key, &mut public).is_ok()
        && hex::decode_to_slice(proof, &mut signature).is_ok()
        && DeviceIdentity::verify(&public, message.as_bytes(), &signature)
}

/// The host separately checks its current account, device and denial policy.
#[cfg_attr(
    all(target_arch = "wasm32", target_os = "unknown"),
    wasm_bindgen::prelude::wasm_bindgen
)]
pub fn verify_availability_grant(now: u64, input: &str, proof: &str) -> bool {
    if input.len() > 320 {
        return false;
    }
    let fields: Vec<_> = input.split('\n').collect();
    let [GRANT, owner, device, generation, through, audience, rights] = fields.as_slice() else {
        return false;
    };
    key(owner)
        && key(device)
        && key(audience)
        && valid_signed_number(generation)
        && valid_signed_number(through)
        && through
            .parse::<u64>()
            .is_ok_and(|end| end > now && end <= now.saturating_add(86400))
        && matches!(*rights, "p" | "s" | "ps")
        && verify(owner, input, proof)
}

#[cfg_attr(
    all(target_arch = "wasm32", target_os = "unknown"),
    wasm_bindgen::prelude::wasm_bindgen
)]
pub fn verify_availability_lease(now: u64, input: &str, proof: &str) -> bool {
    if input.len() > 384 {
        return false;
    }
    let fields: Vec<_> = input.split('\n').collect();
    let [
        LEASE,
        owner,
        device,
        generation,
        through,
        session,
        sequence,
        expires,
    ] = fields.as_slice()
    else {
        return false;
    };
    key(owner)
        && key(device)
        && key(session)
        && [generation, through, sequence, expires]
            .iter()
            .all(|v| valid_signed_number(v))
        && through.parse::<u64>().is_ok_and(|end| {
            end <= now.saturating_add(86400)
                && expires.parse::<u64>().is_ok_and(|until| {
                    until <= end
                        && super::presence_update(now, until, None, 0)
                            == super::PresenceUpdate::Replace
                })
        })
        && verify(device, input, proof)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::account::Account;
    #[test]
    fn voluntary_discovery_requires_both_certificate_and_scoped_device_signature() {
        let owner = Account::generate();
        let phone = DeviceIdentity::generate();
        let peer = Account::generate();
        let device = phone.public().ed25519_pub;
        let root = hex::encode(owner.public().ed25519_pub);
        let tag = participant_reference(&root, &hex::encode(peer.public().ed25519_pub), 124);
        assert_eq!(tag, availability_reference(&root, &peer.account_id(), 124));
        let input = grant_text(&root, &hex::encode(device), "1", 124, &tag, "dps");
        let sig = hex::encode(phone.sign(input.as_bytes()));
        let proof = format!("{}{sig}", hex::encode(owner.certify(&device).signature));
        assert!(verify_participant(100, &input, &proof));
        assert!(!verify_participant(124, &input, &proof));
        assert!(!verify_availability_grant(100, &input, &proof));
        assert!(!verify_participant(
            100,
            &input.replace(&tag, &"bb".repeat(32)),
            &proof
        ));
        assert!(!verify_participant(
            100,
            &input,
            &format!("{}{sig}", hex::encode(peer.certify(&device).signature))
        ));
        assert!(!verify_participant(100, &input, &sig));
    }
    #[test]
    fn presence_needs_an_audience_specific_grant_and_a_live_device() {
        let account = Account::generate();
        let phone = DeviceIdentity::generate();
        let owner = hex::encode(account.public().ed25519_pub);
        let device = hex::encode(phone.public().ed25519_pub);
        let viewer = "aa".repeat(32);
        let audience = availability_reference(&owner, &viewer, 200);
        let grant = grant_text(&owner, &device, "2", 200, &audience, "ps");
        let signature = hex::encode(account.sign(grant.as_bytes()));
        assert!(verify_availability_grant(100, &grant, &signature));
        for invalid in [
            grant.replace(&audience, &viewer),
            grant.replace("ps", "p"),
            grant.replace("\n2\n", "\n1\n"),
        ] {
            assert!(!verify_availability_grant(100, &invalid, &signature));
        }
        assert!(!verify_availability_grant(200, &grant, &signature));
        let lease = format!("{LEASE}\n{owner}\n{device}\n2\n200\n{viewer}\n1\n115");
        let signed = hex::encode(phone.sign(lease.as_bytes()));
        assert!(verify_availability_lease(100, &lease, &signed));
        assert!(!verify_availability_lease(99, &lease, &signed));
        assert!(!verify_availability_lease(115, &lease, &signed));
        assert!(!verify_availability_lease(
            100,
            &lease.replace("\n1\n", "\n2\n"),
            &signed
        ));
        assert!(!verify_availability_lease(100, &lease, &signature));
    }
}
