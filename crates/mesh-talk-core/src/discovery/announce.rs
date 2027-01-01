//! Compatibility exports for signed discovery announcements.

#[cfg(test)]
pub(crate) use mesh_talk_protocol::discovery::announce::verification_observations;
pub use mesh_talk_protocol::discovery::announce::{Announce, decode, encode};

/// Compare contents only after each proof has independently passed admission.
/// The outer signature can differ across signers of identical bytes. Keep the
/// stored signed record intact. Never use this for verification cache hits.
pub(crate) fn same_verified_contents(a: &Announce, b: &Announce) -> bool {
    let Announce {
        user_id,
        ed25519_pub,
        x25519_pub,
        name,
        tcp_port,
        post_office,
        account_cert,
        sig: _,
    } = a;
    *user_id == b.user_id
        && *ed25519_pub == b.ed25519_pub
        && *x25519_pub == b.x25519_pub
        && *name == b.name
        && *tcp_port == b.tcp_port
        && *post_office == b.post_office
        && *account_cert == b.account_cert
}
