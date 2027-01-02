use super::*;
use mesh_talk_core::{
    discovery::Announce, identity::device::DeviceIdentity, node::run_relay_accept_loop,
    postoffice::PostOffice,
};
use std::{
    net::Ipv4Addr,
    sync::{Arc, Mutex},
};

pub(super) fn introduce(phone: &MobileSession, proof: &Announce) {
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
    assert!(bob.set_office_policy(download.clone()).is_err());
    alice.set_office_policy(download.clone()).unwrap();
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
    alice.set_office_policy(upload.clone()).unwrap();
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

pub(super) fn serve_call_office(
    runtime: &tokio::runtime::Runtime,
    id: Arc<DeviceIdentity>,
    listener: tokio::net::TcpListener,
    endpoint: mesh_talk_core::postoffice::federation::IndexedRelayEndpoint,
) -> tokio::task::JoinHandle<()> {
    use mesh_talk_core::transport::SecureChannel;
    runtime.spawn(async move {
        let mut children = tokio::task::JoinSet::new();
        loop {
            tokio::select! {
                inbound=listener.accept()=>{
                    let office=endpoint.clone();
                    let id=id.clone();
                    children.spawn(async move {
                        if let Ok(channel)=SecureChannel::accept(inbound.unwrap().0,&id).await {
                            let _=office.serve_tcp_connection_checked(channel,&id).await;
                        }
                    });
                }
                Some(child)=children.join_next()=>child.unwrap(),
            }
        }
    })
}

#[test]
fn call_ice_requires_an_explicit_office_and_current_session_at_consumption() {
    use mesh_talk_core::{
        postoffice::{IndexedPostOffice, federation::IndexedRelayEndpoint},
        storage::profile::ProfileStorageLease,
    };
    let dir = tempfile::tempdir().unwrap();
    let root = tempfile::tempdir().unwrap();
    let phone = create(&dir, "Phone");
    phone.access(|s, runtime| s.connect(runtime, 0)).unwrap();
    let caller = phone.identity().unwrap().device_id;
    let runtime = new_runtime().unwrap();
    let listener = runtime
        .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
        .unwrap();
    let id = Arc::new(DeviceIdentity::generate());
    let announce =
        Announce::new_post_office(&id, "Test office", listener.local_addr().unwrap().port());
    let issuer = announce.user_id.clone();
    introduce(&phone, &announce);
    let upload = OfficePolicy {
        enabled: true,
        send: true,
        ..Default::default()
    };
    let pinned = OfficePolicy {
        call_issuers: vec![issuer.clone()],
        ..upload.clone()
    };
    let signaling = OfficePolicy {
        receive: true,
        introductions: true,
        call_signals: true,
        ..upload.clone()
    };
    assert!(phone.set_office_policy(signaling.clone()).is_err());
    assert!(phone.set_office_policy(pinned.clone()).is_err());
    assert!(phone.begin_call_ice().unwrap().is_none());
    phone.set_routed_discovery(true).unwrap();
    introduce(&phone, &announce);
    for missing in [
        OfficePolicy {
            send: false,
            ..signaling.clone()
        },
        OfficePolicy {
            receive: false,
            ..signaling.clone()
        },
        OfficePolicy {
            introductions: false,
            ..signaling.clone()
        },
    ] {
        assert!(phone.set_office_policy(missing).is_err());
    }
    assert!(
        phone
            .set_office_policy(signaling.clone())
            .unwrap()
            .offices
            .call_signals
    );
    assert!(phone.begin_call_ice().unwrap().is_none());
    // Choosing an ICE issuer never opts in to conference fanout. An
    // independent conference choice also grants no TURN request.
    assert!(
        phone
            .set_office_policy(OfficePolicy {
                conference_host: Some(issuer.clone()),
                ..pinned.clone()
            })
            .is_err()
    );
    assert!(
        phone
            .set_office_policy(OfficePolicy {
                conference_host: Some("ab".repeat(16)),
                ..signaling.clone()
            })
            .is_err()
    );
    let conference = OfficePolicy {
        conference_host: Some(issuer.clone()),
        ..signaling.clone()
    };
    assert_eq!(
        phone.set_office_policy(conference.clone()).unwrap().offices,
        conference
    );
    assert!(phone.begin_call_ice().unwrap().is_none());
    phone.set_office_policy(upload.clone()).unwrap();
    assert!(phone.begin_call_ice().unwrap().is_none());
    for invalid in [
        vec!["bad".into()],
        vec!["ab".repeat(16)],
        vec![issuer.clone(), issuer.clone()],
    ] {
        assert!(
            phone
                .set_office_policy(OfficePolicy {
                    call_issuers: invalid,
                    ..upload.clone()
                })
                .is_err()
        );
    }
    assert!(
        phone
            .set_office_policy(OfficePolicy {
                send: false,
                ..pinned.clone()
            })
            .is_err()
    );
    let office = IndexedPostOffice::open_with_lease(
        ProfileStorageLease::acquire(root.path()).unwrap(),
        &root.path().join("relay.log"),
        "pw",
        DeviceIdentity::generate(),
    )
    .unwrap();
    let path = root.path().join("issuer.json");
    std::fs::write(
        &path,
        serde_json::json!({
            "urls":["turn:127.0.0.1:3478?transport=udp"],
            "shared_secret":"local-test-only-issuer-not-used-for-production",
            "allowed_devices":[caller]
        })
        .to_string(),
    )
    .unwrap();
    let endpoint = IndexedRelayEndpoint::new(office, None, None)
        .with_turn_issuer(&path)
        .unwrap();
    let task = serve_call_office(&runtime, id, listener, endpoint);
    phone.set_office_policy(pinned.clone()).unwrap();
    let first = phone.begin_call_ice().unwrap().unwrap();
    first.wait_for_reply().unwrap();
    let foreign = tempfile::tempdir().unwrap();
    let other = create(&foreign, "Other");
    assert!(other.finish_call_ice(first.clone()).is_err());
    other.lock().unwrap();
    phone.set_office_policy(upload.clone()).unwrap();
    phone.set_office_policy(pinned.clone()).unwrap();
    assert!(phone.finish_call_ice(first).is_err());
    let next = phone.begin_call_ice().unwrap().unwrap();
    next.wait_for_reply().unwrap();
    let reply = phone.finish_call_ice(next.clone()).unwrap();
    assert_eq!(reply.len(), 1);
    assert_eq!(reply[0].urls, ["turn:127.0.0.1:3478?transport=udp"]);
    assert!(reply[0].username.as_ref().is_some_and(|v| !v.is_empty()));
    assert!(reply[0].credential.as_ref().is_some_and(|v| !v.is_empty()));
    assert!(phone.finish_call_ice(next).is_err());
    let canceled = phone.begin_call_ice().unwrap().unwrap();
    canceled.cancel();
    assert!(phone.finish_call_ice(canceled).is_err());
    phone
        .set_office_policy(OfficePolicy {
            call_issuers: pinned.call_issuers,
            ..conference
        })
        .unwrap();
    let pending = phone.begin_call_ice().unwrap().unwrap();
    phone.set_routed_discovery(false).unwrap();
    assert!(phone.identity().unwrap().offices.call_issuers.is_empty());
    assert!(!phone.identity().unwrap().offices.call_signals);
    assert!(phone.identity().unwrap().offices.conference_host.is_none());
    assert!(pending.wait_for_reply().is_err());
    assert!(phone.finish_call_ice(pending).is_err());
    assert!(phone.begin_call_ice().unwrap().is_none());
    phone.disconnect().unwrap();
    assert!(phone.begin_call_ice().is_err());
    phone.lock().unwrap();
    task.abort();
}

#[test]
fn office_call_invitations_require_a_separate_grant_and_a_live_directory() {
    use mesh_talk_core::{
        identity::account::Account, node::run_federated_relay_accept_loop_with_directory,
        postoffice::federation::FederationDirectory,
    };
    use std::collections::HashSet;

    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let caller = create(&a, "Caller");
    let callee = create(&b, "Callee");
    let runtime = new_runtime().unwrap();
    let listener = runtime
        .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
        .unwrap();
    let id = DeviceIdentity::generate();
    let office = Announce::new_post_office_with_account(
        &id,
        &Account::generate(),
        "Office",
        listener.local_addr().unwrap().port(),
    );
    let (ed, x) = id.secret_bytes();
    let relay = Arc::new(Mutex::new(
        PostOffice::open(&dir.path().join("office.log"), "pw", id).unwrap(),
    ));
    let job = runtime.spawn(run_federated_relay_accept_loop_with_directory(
        DeviceIdentity::from_secret_bytes(ed, x),
        listener,
        relay,
        Arc::new(HashSet::new()),
        FederationDirectory::new(),
    ));
    let directory = OfficePolicy {
        enabled: true,
        send: true,
        receive: true,
        introductions: true,
        ..Default::default()
    };
    let allow = OfficePolicy {
        call_signals: true,
        ..directory.clone()
    };
    for phone in [&caller, &callee] {
        phone.access(|s, r| s.connect(r, 0)).unwrap();
        phone.set_routed_discovery(true).unwrap();
        introduce(phone, &office);
        phone.set_office_policy(directory.clone()).unwrap();
    }
    let peer = callee.identity().unwrap();
    let me = caller.identity().unwrap();
    let refresh = |phone: &MobileSession| {
        phone
            .access(|s, r| {
                r.block_on(s.node.refresh_bridge_directory());
                Ok(())
            })
            .unwrap()
    };
    let admitted = |phone: &MobileSession, device: &str| {
        phone
            .access(|s, _| {
                let row = s.roster.lock().unwrap().get(device).cloned();
                Ok(row.map(|p| {
                    assert!(!p.has_direct_route());
                    s.node.has_relay_call_route(&p)
                }))
            })
            .unwrap()
    };
    wait_for(|| {
        refresh(&callee);
        refresh(&caller);
        admitted(&caller, &peer.device_id).is_some()
    });
    let invite = || {
        caller
            .begin_call_signal(
                peer.account_id.clone(),
                peer.device_id.clone(),
                "call-through-office".into(),
                DirectSignal::Offer {
                    sdp: "v=0\r\n".into(),
                    video: false,
                    acknowledge: true,
                    select_before_media: true,
                    whiteboard: true,
                },
            )
            .unwrap()
            .finish()
    };
    assert_eq!(admitted(&caller, &peer.device_id), Some(false));
    assert!(invite().is_err());
    for phone in [&caller, &callee] {
        phone.set_office_policy(allow.clone()).unwrap();
        assert!(phone.begin_call_ice().unwrap().is_none());
    }
    // Core waits two clock-skew intervals after consent before leasing.
    // Refresh through the live directory until both signed routes are usable.
    wait_for(|| {
        std::thread::sleep(std::time::Duration::from_millis(200));
        refresh(&callee);
        refresh(&caller);
        admitted(&caller, &peer.device_id) == Some(true)
            && admitted(&callee, &me.device_id) == Some(true)
    });
    invite().unwrap();
    wait_for(|| {
        refresh(&callee);
        callee.inbox().unwrap().call_signals.iter().any(|s| {
            s.device == me.device_id
                && s.account == me.account_id
                && s.call_id == "call-through-office"
                && matches!(s.signal, DirectSignal::Offer { .. })
        })
    });
    caller.set_office_policy(directory).unwrap();
    assert_ne!(admitted(&caller, &peer.device_id), Some(true));
    assert!(caller.history(peer.account_id, 4).unwrap().is_empty());
    assert!(callee.history(me.account_id, 4).unwrap().is_empty());
    caller.lock().unwrap();
    callee.lock().unwrap();
    job.abort();
}
