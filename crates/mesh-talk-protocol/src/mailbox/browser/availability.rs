//! Account consent and short-lived device proofs for the presence directory.
//! A mailbox certificate alone never authorizes disclosure.
use crate::device::DeviceIdentity;
use sha2::{Digest, Sha256};

pub const MAX_INTERESTS: usize = 64;
const GRANT: &str = "mesh-talk-availability-grant-v1";
const LEASE: &str = "mesh-talk-availability-lease-v1";

fn key(value: &str) -> bool {
    value.len() == 64 && super::lower_hex(value)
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

pub fn grant_text(
    owner: &str,
    device: &str,
    generation: &str,
    through: u64,
    audience: &str,
    rights: &str,
) -> String {
    format!("{GRANT}\n{owner}\n{device}\n{generation}\n{through}\n{audience}\n{rights}")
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
