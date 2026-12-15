//! Native and browser implementations exchange fresh session keys on each run.
use mesh_talk_core::{
    eventlog::{Event, EventKind},
    identity::{
        account::Account,
        device::{DeviceIdentity, PublicIdentity},
    },
    node::{DmEnvelope, MessageBody, MessageProtection},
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
    let mut output = BufReader::new(child.stdout.take().unwrap());
    output.read_line(&mut line).unwrap();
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
    let sticker = MessageBody::sticker("1f602".into(), "😂".as_bytes().to_vec()).encode();
    let mut malformed = sticker.clone();
    malformed.pop();
    let mut unknown = sticker.clone();
    unknown[4] = 99;
    let expiring = [b"MTEX1".as_slice(), &100_u64.to_le_bytes(), &sticker].concat();
    let bodies = [
        sticker,
        MessageBody::new(b"reply two".to_vec(), Some(event.id)).encode(),
        MessageBody::protected(b"private".to_vec(), None, MessageProtection::Click).encode(),
        unknown,
        malformed,
        expiring,
        MessageBody::new(b"next message".to_vec(), None).encode(),
    ];
    let mut replies = Vec::new();
    let mut parents = Vec::new();
    for (index, body) in bodies.into_iter().enumerate() {
        let seq = index as u64 + 1;
        let envelope = DmEnvelope::new(recipient.clone(), account.clone(), [seq as u8; 32], body);
        let (header, ct) = session.ratchet_encrypt(&envelope.encode()).unwrap();
        let header = header.encode();
        let ciphertext = [&(header.len() as u16).to_be_bytes()[..], &header, &ct].concat();
        let reply = Event::new(
            &desktop,
            event.conversation_id,
            seq,
            parents,
            seq,
            90,
            EventKind::Message,
            ciphertext,
        );
        parents = vec![reply.id];
        replies.push(hex::encode(bincode::serialize(&reply).unwrap()));
    }
    // Independent first sends use a different DH chain from the replies above.
    // Exercise the native initiator and compare the browser's choice to native IDs.
    let mut crossed = mesh_talk_core::ratchet::init_alice(&root, &phone.x25519_pub);
    let first = DmEnvelope::new(
        recipient,
        account,
        [42; 32],
        MessageBody::new(b"native first".to_vec(), None).encode(),
    );
    let (header, body) = crossed.ratchet_encrypt(&first.encode()).unwrap();
    let header = header.encode();
    let initial = Event::new(
        &desktop,
        event.conversation_id,
        1,
        vec![],
        1,
        90,
        EventKind::Message,
        [&(header.len() as u16).to_be_bytes()[..], &header, &body].concat(),
    );
    replies.push(hex::encode(bincode::serialize(&initial).unwrap()));
    writeln!(
        child.stdin.take().unwrap(),
        "{}",
        serde_json::to_string(&replies).unwrap()
    )
    .unwrap();
    line.clear();
    output.read_line(&mut line).unwrap();
    let answer: serde_json::Value = serde_json::from_str(&line).unwrap();
    let desktop_initiates = desktop.public().user_id() < phone.user_id();
    assert_eq!(answer["changedDirection"], desktop_initiates);
    let bytes = hex::decode(answer["event"].as_str().unwrap()).unwrap();
    let replacement: Event = bincode::deserialize(&bytes).unwrap();
    assert!(replacement.verify_signature() && replacement.verify_integrity());
    let split = 2 + u16::from_be_bytes(replacement.ciphertext[..2].try_into().unwrap()) as usize;
    let header = Header::decode(&replacement.ciphertext[2..split]).unwrap();
    let receiver = if desktop_initiates {
        &mut crossed
    } else {
        &mut session
    };
    let reopened = receiver
        .ratchet_decrypt(&header, &replacement.ciphertext[split..])
        .unwrap();
    assert_eq!(reopened, plain);
    assert!(child.wait().unwrap().success());
}
