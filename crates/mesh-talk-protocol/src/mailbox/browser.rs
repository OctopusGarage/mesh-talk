//! Portable binding for the v3 outer mailbox check. No storage or host keys.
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
