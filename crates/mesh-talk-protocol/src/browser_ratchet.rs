//! The browser keeps private keys in Web Crypto. Only authenticated header
//! bytes, public counters and protocol limits cross this binding.
use mesh_e2ee::ratchet::{Header, state};
use wasm_bindgen::prelude::wasm_bindgen;

#[wasm_bindgen]
pub fn ratchet_max_gap() -> u32 {
    state::MAX_SKIP
}

#[wasm_bindgen]
pub fn ratchet_skipped_capacity() -> usize {
    state::MAX_SKIPPED_TOTAL
}

#[wasm_bindgen]
pub fn ratchet_header(public_key: &[u8], previous: u32, number: u32) -> Option<Vec<u8>> {
    Some(
        Header {
            ratchet_pub: public_key.try_into().ok()?,
            pn: previous,
            n: number,
        }
        .encode(),
    )
}

/// Require the entire canonical header, even when a prefix would decode.
#[wasm_bindgen]
pub fn ratchet_counters(header: &[u8]) -> Option<Vec<u32>> {
    let parsed = Header::decode(header)?;
    Some(vec![parsed.pn, parsed.n])
}
