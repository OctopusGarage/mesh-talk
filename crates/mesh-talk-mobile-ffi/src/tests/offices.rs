use super::*;
use mesh_talk_core::{
    discovery::Announce, identity::device::DeviceIdentity, node::run_relay_accept_loop,
    postoffice::PostOffice,
};
use std::{
    net::Ipv4Addr,
    sync::{Arc, Mutex},
};

fn introduce(phone: &MobileSession, proof: &Announce) {
    phone
        .access(|s, _| {
            s.roster
                .lock()
                .unwrap()
                .update(proof, Ipv4Addr::LOCALHOST.into(), &s.node.user_id());
            Ok(())
        })
        .unwrap();
}

#[test]
fn independent_office_permissions_hold_mail_for_an_offline_recipient_without_confirming_delivery() {
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let alice = create(&a, "Alice");
    let bob = create(&b, "Bob");
    let runtime = new_runtime().unwrap();
    let listener = runtime
        .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
        .unwrap();
    let identity = DeviceIdentity::generate();
    let secret = identity.secret_bytes();
    let office = Announce::new_post_office(
        &identity,
        "Local office",
        listener.local_addr().unwrap().port(),
    );
    let store = Arc::new(Mutex::new(
        PostOffice::open(&dir.path().join("relay"), "pw", identity).unwrap(),
    ));
    let job = runtime.spawn(run_relay_accept_loop(
        DeviceIdentity::from_secret_bytes(secret.0, secret.1),
        listener,
        store.clone(),
    ));
    let sender = alice.identity().unwrap().account_id;
    let recipient = bob.identity().unwrap().account_id;
    let connect = |phone: &MobileSession| {
        phone
            .access(|s, runtime| {
                s.node.initialize_physical_lan_only(false);
                s.connect(runtime, 0)?;
                Ok(s.node
                    .signed_announce(&s.name, s.lan.as_ref().unwrap().listen_tcp_port()))
            })
            .unwrap()
    };
    let proof = connect(&alice);
    let offline_port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let offline = bob
        .access(|s, _| Ok(s.node.signed_announce(&s.name, offline_port)))
        .unwrap();
    introduce(&alice, &offline);
    introduce(&alice, &office);
    assert_eq!(alice.available_offices().unwrap().len(), 1);
    assert_eq!(alice.identity().unwrap().offices, OfficePolicy::default());
    let upload = OfficePolicy {
        enabled: true,
        send: true,
        ..Default::default()
    };
    let download = OfficePolicy {
        enabled: true,
        receive: true,
        ..Default::default()
    };
    assert!(bob.set_office_policy(download).is_err());
    alice.set_office_policy(download).unwrap();
    let id = alice
        .send(
            recipient.clone(),
            "Meet tomorrow".into(),
            None,
            "9b".repeat(32),
        )
        .unwrap();
    let card = || {
        alice
            .history(recipient.clone(), 4)
            .unwrap()
            .into_iter()
            .find(|m| m.id == id)
            .unwrap()
    };
    let flush = || {
        alice
            .access(|s, runtime| {
                runtime.block_on(
                    s.node
                        .flush_delivery(mesh_talk_core::eventlog::EventId::new(
                            hex::decode(&id).unwrap().try_into().unwrap(),
                        )),
                );
                Ok(())
            })
            .unwrap()
    };
    flush();
    assert!(!card().in_custody);
    assert!(store.lock().unwrap().federated_mailboxes().is_empty());
    alice.set_office_policy(upload).unwrap();
    flush();
    wait_for(|| card().in_custody);
    assert!(!card().confirmed);
    assert!(card().in_custody);
    alice.lock().unwrap();
    connect(&bob);
    introduce(&bob, &proof);
    introduce(&bob, &office);
    bob.set_office_policy(upload).unwrap();
    bob.access(|s, runtime| {
        runtime.block_on(s.node.drain_from_post_office());
        Ok(())
    })
    .unwrap();
    assert!(bob.history(sender.clone(), 4).unwrap().is_empty());
    bob.set_office_policy(download).unwrap();
    let before = bob.contact_verification(sender.clone()).unwrap();
    assert_eq!(before.devices, std::slice::from_ref(&proof.user_id));
    assert!(before.verified.is_none());
    bob.access(|s, runtime| {
        runtime.block_on(s.node.drain_from_post_office());
        Ok(())
    })
    .unwrap();
    assert!(bob.history(sender.clone(), 4).unwrap().is_empty());
    assert!(
        bob.change_verification(sender.clone(), None, Some(office.user_id.clone()))
            .is_err()
    );
    bob.change_verification(sender.clone(), None, Some(proof.user_id.clone()))
        .unwrap();
    wait_for(|| {
        bob.history(sender.clone(), 4)
            .unwrap()
            .iter()
            .any(|m| m.id == id && m.text == "Meet tomorrow" && !m.mine)
    });
    assert_eq!(bob.history(sender.clone(), 4).unwrap().len(), 1);
    bob.disconnect().unwrap();
    assert_eq!(bob.identity().unwrap().offices, OfficePolicy::default());
    assert!(bob.available_offices().is_err());
    let saved = bob.contact_verification(sender.clone()).unwrap();
    assert_eq!(saved.verified, Some(proof.user_id.clone()));
    assert!(saved.devices.is_empty());
    assert!(bob.change_verification(sender.clone(), None, None).is_err());
    bob.change_verification(sender.clone(), saved.verified, None)
        .unwrap();
    bob.lock().unwrap();
    let reopened =
        MobileSession::open(b.path().display().to_string(), PASSWORD.into(), None).unwrap();
    assert!(
        reopened
            .contact_verification(sender)
            .unwrap()
            .verified
            .is_none()
    );
    reopened.lock().unwrap();
    job.abort();
    let _ = runtime.block_on(job);
}

#[test]
fn damaged_verification_records_never_grant_recovery_or_destroy_local_history() {
    let dir = tempfile::tempdir().unwrap();
    let phone = create(&dir, "Phone");
    let own = phone.identity().unwrap().account_id;
    phone
        .save_draft(own.clone(), "Local draft".into(), None)
        .unwrap();
    let path = phone
        .access(|s, _| Ok(s.profile.directory.join(format!("verification-{own}.log"))))
        .unwrap();
    phone.lock().unwrap();
    let damaged = b"unreadable trust table";
    std::fs::write(&path, damaged).unwrap();
    let opened =
        MobileSession::open(dir.path().display().to_string(), PASSWORD.into(), None).unwrap();
    assert_eq!(opened.draft(own).unwrap().text, "Local draft");
    assert!(matches!(
        opened.contact_verification("12".repeat(16)),
        Err(MobileError::Profile)
    ));
    assert!(
        opened
            .change_verification("12".repeat(16), None, Some("47".repeat(32)))
            .is_err()
    );
    opened.lock().unwrap();
    assert_eq!(std::fs::read(path).unwrap(), damaged);
}
