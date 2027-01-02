pub mod device;
pub use mesh_replication::session;
pub mod account;
pub mod discovery;
pub mod forum;
#[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
pub mod group_voice;
pub mod legacy_event;
pub mod legacy_round;
pub mod legacy_wire;
pub mod mailbox;
pub mod plain_custody;

#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
mod browser_ratchet;

const IDENTITY: mesh_identity::profile::IdentityProfile = mesh_identity::profile::IdentityProfile {
    account_domain: b"mesh-talk-account-v1",
    device_domain: b"mesh-talk-id-v1",
    certificate_domain: b"mesh-talk-device-cert-v1",
};

#[test]
fn identity_profile_preserves_wire_domains() {
    let key = [7; 32];
    assert_eq!(
        account::AccountPublic { ed25519_pub: key }.account_id(),
        "7ecb4f605a1284f6bda738121e59a27d"
    );
    assert_eq!(
        device::PublicIdentity::user_id_from(&key),
        "4ac84abde062c9660910f2731c3e4c80"
    );
    let issuer = account::Account::generate();
    let cert = issuer.certify(&key);
    let mut original = b"mesh-talk-device-cert-v1".to_vec();
    original.extend_from_slice(&issuer.public().ed25519_pub);
    original.extend_from_slice(&key);
    assert_eq!(cert.signature, issuer.sign(&original));
    let foreign = mesh_identity::account::Account::generate().certify(&key);
    assert!(!account::DeviceCertificate::decode(&foreign.encode()).is_some_and(|c| c.verify()));
}
