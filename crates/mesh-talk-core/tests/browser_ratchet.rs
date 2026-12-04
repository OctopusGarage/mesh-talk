//! Native and browser implementations exchange fresh session keys on each run.
use mesh_talk_core::{
    eventlog::Event,
    identity::{
        account::Account,
        device::{DeviceIdentity, PublicIdentity},
    },
    node::{DmEnvelope, MessageBody},
    ratchet::Header,
};
use std::{
    io::{BufRead, BufReader, Write},
    process::{Command, Stdio},
};

#[test]
fn browser_and_native_exchange_authenticated_dm_bytes() {
    let desktop = DeviceIdentity::generate();
    let account = Account::generate().account_id();
    let recipient = Account::generate().account_id();
    let config = serde_json::json!({"account":account, "peer":{"public":desktop.public(), "account":recipient}});
    let mut child = Command::new("node")
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../scripts/validation/pwa-ratchet-peer.mjs"
        ))
        .arg(config.to_string())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut line = String::new();
    BufReader::new(child.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    let message: serde_json::Value = serde_json::from_str(&line).unwrap();
    let phone: PublicIdentity = serde_json::from_value(message.clone()).unwrap();
    let event: Event =
        bincode::deserialize(&hex::decode(message["event"].as_str().unwrap()).unwrap()).unwrap();
    let outer: Event =
        bincode::deserialize(&hex::decode(message["outer"].as_str().unwrap()).unwrap()).unwrap();
    let mailbox =
        mesh_talk_core::postoffice::opaque::RelayMailbox::federated(&desktop, &phone).unwrap();
    assert_eq!(mailbox.open(&outer).unwrap().id, event.id);
    assert_eq!(mailbox.wrap(&event).unwrap(), outer);
    assert!(event.is_canonical() && event.verify_integrity() && event.verify_signature());
    assert_eq!(event.author.ed25519_pub(), &phone.ed25519_pub);
    use sha2::{Digest, Sha256};
    let mut keys = [desktop.public().ed25519_pub, phone.ed25519_pub];
    keys.sort();
    let pair_id = Sha256::new()
        .chain_update(b"mesh-talk-dm-conversation-v1")
        .chain_update(keys[0])
        .chain_update(keys[1])
        .finalize();
    assert_eq!(event.conversation_id.as_bytes()[..], pair_id[..]);
    let mut root = [0; 32];
    desktop
        .foundation_identity()
        .derive_peer_key(&phone.x25519_pub, None, b"MeshTalk-DM-Root", &mut root)
        .unwrap();
    let mut session = desktop.foundation_identity().init_ratchet_responder(&root);
    let split = 2 + u16::from_be_bytes(event.ciphertext[..2].try_into().unwrap()) as usize;
    let header = Header::decode(&event.ciphertext[2..split]).unwrap();
    let plain = session
        .ratchet_decrypt(&header, &event.ciphertext[split..])
        .unwrap();
    let env = DmEnvelope::decode(&plain).unwrap();
    assert_eq!(env.route.sender_account, account);
    assert_eq!(env.route.recipient_account, recipient);
    assert_eq!(MessageBody::decode(&env.body).text, b"hello from the phone");
    let replies = ["reply one", "reply two"].map(|text| {
        let (header, ct) = session.ratchet_encrypt(text.as_bytes()).unwrap();
        let header = header.encode();
        hex::encode([&(header.len() as u16).to_be_bytes()[..], &header, &ct].concat())
    });
    writeln!(
        child.stdin.take().unwrap(),
        "{}",
        serde_json::to_string(&replies).unwrap()
    )
    .unwrap();
    assert!(child.wait().unwrap().success());
}
