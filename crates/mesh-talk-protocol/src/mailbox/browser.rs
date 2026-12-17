//! Portable mailbox and device certificate checks. No storage or host keys.
use crate::{
    legacy_event::Event,
    mailbox::{RelayMailbox, envelope_shape},
};
use bincode::Options;

/// Validate the untrusted outer event only. Admission still requires a grant.
#[cfg_attr(
    all(target_arch = "wasm32", target_os = "unknown"),
    wasm_bindgen::prelude::wasm_bindgen
)]
pub fn verify_envelope(wire: &[u8], mailbox: &[u8]) -> bool {
    const LIMIT: usize = 65_519;
    if wire.len() > LIMIT || mailbox.len() != 32 {
        return false;
    }
    let Ok(event) = bincode::DefaultOptions::new()
        .with_fixint_encoding()
        .with_limit(LIMIT as u64)
        .reject_trailing_bytes()
        .deserialize::<Event>(wire)
    else {
        return false;
    };
    event.conversation_id.as_bytes() == mailbox
        && RelayMailbox::is_federated_id(&event.conversation_id)
        && envelope_shape(&event)
        && event.verify_integrity()
        && event.verify_signature()
}

/// Verify account ownership only. The host still checks the authenticated
/// request, account policy, mailbox grant and device revocation.
#[cfg_attr(
    all(target_arch = "wasm32", target_os = "unknown"),
    wasm_bindgen::prelude::wasm_bindgen
)]
pub fn verify_certificate(account: &[u8], device: &[u8], signature: &[u8]) -> bool {
    let (Ok(account_ed25519_pub), Ok(device_ed25519_pub), Ok(signature)) =
        (account.try_into(), device.try_into(), signature.try_into())
    else {
        return false;
    };
    crate::account::DeviceCertificate {
        account_ed25519_pub,
        device_ed25519_pub,
        signature,
    }
    .verify()
}

#[cfg(test)]
mod tests {
    use super::verify_certificate;
    use crate::{account::Account, device::DeviceIdentity};

    #[test]
    fn certificate_binds_both_keys_and_requires_exact_lengths() {
        let device = DeviceIdentity::generate().public().ed25519_pub;
        let cert = Account::generate().certify(&device);
        let account = cert.account_ed25519_pub;
        let signature = cert.signature;
        assert!(verify_certificate(&account, &device, &signature));
        assert!(!verify_certificate(&device, &account, &signature));
        assert!(!verify_certificate(&account[..31], &device, &signature));
        assert!(!verify_certificate(&account, &device[..31], &signature));
        assert!(!verify_certificate(&account, &device, &signature[..63]));
        assert!(!verify_certificate(&account, &device, &[0; 65]));
        assert!(!verify_certificate(&account, &device, &[0; 64]));
    }
}
