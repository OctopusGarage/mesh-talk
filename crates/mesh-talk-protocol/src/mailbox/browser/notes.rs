//! A narrowly scoped, directional permission. Only the two named phones
//! can exchange one sealed nickname journal for these grant generations.
use crate::device::DeviceIdentity;
use sha2::{Digest, Sha256};
pub const DOMAIN: &str = "mesh-talk-contact-notes-v1";

pub fn notes_slot(scope: &str) -> String {
    let hash = Sha256::digest(scope.as_bytes());
    format!("4d544633{}", hex::encode(&hash[..28]))
}

/// Return the authorized writer. Both hosts recheck device exclusions for
/// both participants at the actual read/write boundary.
#[cfg_attr(
    all(target_arch = "wasm32", target_os = "unknown"),
    wasm_bindgen::prelude::wasm_bindgen
)]
pub fn notes_writer(
    now: u64,
    account: &str,
    requester: &str,
    mailbox: &str,
    write: bool,
    permit: &str,
    proof: &str,
) -> Option<String> {
    if permit.len() > 512 {
        return None;
    }
    let (scope, through) = permit.rsplit_once('\n')?;
    let end = through.parse::<u64>().ok()?;
    let parts: Vec<_> = scope.split('\n').collect();
    let [DOMAIN, owner, writer, wx, wgen, reader, rx, rgen] = parts.as_slice() else {
        return None;
    };
    if *owner != account
        || writer == reader
        || end <= now
        || end > now.saturating_add(86400)
        || requester != if write { *writer } else { *reader }
        || [owner, writer, wx, reader, rx]
            .iter()
            .any(|v| v.len() != 64 || !super::lower_hex(v))
        || [*wgen, *rgen]
            .into_iter()
            .any(|v| !v.parse::<u64>().is_ok_and(|n| n > 0 && n.to_string() == v))
        || notes_slot(scope) != mailbox
    {
        return None;
    }
    let (mut key, mut signature) = ([0; 32], [0; 64]);
    hex::decode_to_slice(account, &mut key).ok()?;
    hex::decode_to_slice(proof, &mut signature).ok()?;
    DeviceIdentity::verify(&key, permit.as_bytes(), &signature).then(|| writer.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::account::Account;
    #[test]
    fn notes_permit_is_bound_to_account_direction_epoch_and_slot() {
        let root = Account::generate();
        let owner = hex::encode(root.public().ed25519_pub);
        let a = "11".repeat(32);
        let b = "22".repeat(32);
        let scope = format!(
            "{DOMAIN}\n{owner}\n{a}\n{}\n1\n{b}\n{}\n2",
            "33".repeat(32),
            "44".repeat(32)
        );
        let slot = notes_slot(&scope);
        let signed = format!("{scope}\n200");
        let proof = hex::encode(root.sign(signed.as_bytes()));
        let check = |now, account: &str, device: &str, mailbox: &str, write, body: &str| {
            notes_writer(now, account, device, mailbox, write, body, &proof)
        };
        assert_eq!(
            check(100, &owner, &a, &slot, true, &signed),
            Some(a.clone())
        );
        assert_eq!(
            check(100, &owner, &b, &slot, false, &signed),
            Some(a.clone())
        );
        assert!(check(100, &owner, &b, &slot, true, &signed).is_none());
        assert!(check(100, &a, &b, &slot, false, &signed).is_none());
        assert!(check(100, &owner, &a, &b, true, &signed).is_none());
        assert!(check(200, &owner, &b, &slot, false, &signed).is_none());
        assert!(
            check(
                100,
                &owner,
                &b,
                &slot,
                false,
                &signed.replace("\n2\n", "\n3\n")
            )
            .is_none()
        );
    }
}
