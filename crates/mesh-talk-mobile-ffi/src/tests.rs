mod appearance;
mod attachments;
mod contacts;
mod drive;
mod edit_profile;
mod favorites;
mod follow_ups;
mod forwarding;
mod linking;
mod offices;
mod paging;
mod recovery;
mod retention;
mod routed;
mod security;
mod sticker_library;
mod sticker_packs;
mod submissions;
mod switching;
use super::*;

const PASSWORD: &str = "a private test phrase";

#[test]
fn invalid_enrollment_never_touches_storage() {
    let dir = tempfile::tempdir().unwrap();
    for (name, pass) in [("  ", PASSWORD), ("Alice", ""), ("Alice", "123")] {
        assert!(matches!(
            MobileSession::open(
                dir.path().to_str().unwrap().into(),
                pass.into(),
                Some(name.into())
            ),
            Err(MobileError::InvalidInput)
        ));
    }
    assert_eq!(dir.path().read_dir().unwrap().count(), 0);
}

#[test]
fn detached_profile_retains_drafts_and_releases_event_observers() {
    struct Wake;
    impl MobileChanges for Wake {
        fn changed(&self) {}
        fn devices_changed(&self) {}
        fn files_changed(&self) {}
    }
    let dir = tempfile::tempdir().unwrap();
    let phone = create(&dir, "Mobile");
    let original = phone.identity().unwrap();
    let peer = "12".repeat(16);
    assert!(phone.rescan().is_err());
    assert!(phone.history(peer.clone(), 161).is_err());
    assert!(
        phone
            .save_draft("invalid".into(), "draft".into(), None)
            .is_err()
    );
    assert!(
        phone
            .save_draft(peer.clone(), "字".repeat(2800), None)
            .is_err()
    );
    let wake = Arc::new(Wake);
    for _ in 0..2 {
        phone
            .access(|state, runtime| {
                state.connect(runtime, 0)?;
                state.observe(wake.clone());
                Ok(())
            })
            .unwrap();
        assert!(phone.identity().unwrap().connected);
        phone
            .save_draft(peer.clone(), "offline draft".into(), None)
            .unwrap();
        phone.disconnect().unwrap();
        assert_eq!(Arc::strong_count(&wake), 1);
        assert_eq!(original, phone.identity().unwrap());
        assert_eq!(phone.draft(peer.clone()).unwrap().text, "offline draft");
    }
    phone.lock().unwrap();
}

fn create(dir: &tempfile::TempDir, name: &str) -> Arc<MobileSession> {
    MobileSession::open(
        dir.path().to_str().unwrap().into(),
        PASSWORD.into(),
        Some(name.into()),
    )
    .unwrap()
}

#[test]
fn unlock_never_creates_or_replaces_an_identity() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_str().unwrap().to_owned();
    let unlock = |password: &str| MobileSession::open(root.clone(), password.into(), None);
    assert!(matches!(unlock(PASSWORD), Err(MobileError::Profile)));
    assert_eq!(dir.path().read_dir().unwrap().count(), 0);
    let first = create(&dir, "Alice");
    let identity = first.identity().unwrap();
    assert!(!identity.connected);
    assert!(unlock(PASSWORD).is_err());
    assert!(MobileSession::open(root.clone(), PASSWORD.into(), Some("Bob".into())).is_err());
    first.lock().unwrap();
    assert!(matches!(first.identity(), Err(MobileError::Locked)));
    assert!(unlock("wrong password").is_err());
    let reopened = unlock(PASSWORD).unwrap();
    assert_eq!(identity, reopened.identity().unwrap());
    reopened.lock().unwrap();
    std::fs::remove_file(dir.path().join("profile/account.keystore")).unwrap();
    assert!(unlock(PASSWORD).is_err());
    assert!(!dir.path().join("profile/account.keystore").exists());
}

#[test]
fn conversation_retries_replies_and_reopen() {
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let alice = create(&a, "Same name");
    let bob = create(&b, "Same name");
    let alice_id = alice.identity().unwrap().account_id;
    let bob_id = bob.identity().unwrap().account_id;
    assert_ne!(alice_id, bob_id);
    assert!(
        alice
            .send(bob_id.clone(), "hello".into(), None, "aa".repeat(32))
            .is_err()
    );
    for phone in [&alice, &bob] {
        phone
            .access(|s, runtime| {
                assert!(s.node.physical_lan_only());
                // A loopback address is deliberately outside the physical LAN.
                s.node.initialize_physical_lan_only(false);
                s.connect(runtime, 0)
            })
            .unwrap();
    }
    // Establish a deterministic signed candidate without relying on Wi-Fi
    // multicast delivery on the build host. All messages still use real TCP.
    for (phone, peer) in [(&alice, &bob), (&bob, &alice)] {
        let announce = peer
            .access(|s, _| {
                Ok(s.node
                    .signed_announce(&s.name, s.lan.as_ref().unwrap().listen_tcp_port()))
            })
            .unwrap();
        phone
            .access(|s, _| {
                s.roster.lock().unwrap().update(
                    &announce,
                    std::net::Ipv4Addr::LOCALHOST.into(),
                    &s.node.user_id(),
                );
                Ok(())
            })
            .unwrap();
    }
    assert!(
        alice
            .inbox_page(true, None, None)
            .unwrap()
            .people
            .iter()
            .any(|p| p.account_id == bob_id && p.nearby)
    );
    let submit = |body: &str| alice.send(bob_id.clone(), body.into(), None, "ab".repeat(32));
    let accepted = submit("Hello from a phone").unwrap();
    // The Nearby read above primed the directory before the first send.
    // A local admission must make it searchable even without a reply.
    assert!(
        alice
            .search_targets(None)
            .unwrap()
            .people
            .iter()
            .any(|p| { p.account_id == bob_id && p.has_history })
    );
    assert_eq!(accepted, submit("Hello from a phone").unwrap());
    assert_eq!(submit("a different body"), Err(MobileError::Conflict));
    wait_for(|| bob.history(alice_id.clone(), 32).unwrap().len() == 1);
    let incoming = bob.history(alice_id.clone(), 32).unwrap().pop().unwrap();
    assert_eq!(incoming.text, "Hello from a phone");
    assert!(!incoming.mine);
    let count = |phone: &MobileSession, peer: &str| {
        phone
            .inbox()
            .unwrap()
            .people
            .into_iter()
            .find(|p| p.account_id == peer)
            .unwrap()
            .unread
    };
    assert_eq!(count(&bob, &alice_id), 1);
    assert_eq!(count(&bob, &alice_id), 1);
    let scope = bob.search_targets(None).unwrap();
    assert_eq!(scope.people.len(), 2);
    assert_eq!(scope.people[1].account_id, alice_id);
    assert_eq!(
        bob.find_messages(alice_id.clone(), "hello".into())
            .unwrap()
            .ids,
        std::slice::from_ref(&incoming.id)
    );
    assert_eq!(count(&alice, &bob_id), 0);
    assert!(bob.message_window(alice_id.clone(), None).unwrap().messages[0].unread);
    bob.mark_visible(bob_id.clone(), vec![incoming.id.clone()])
        .unwrap();
    bob.mark_visible(alice_id.clone(), vec!["ff".repeat(32)])
        .unwrap();
    assert_eq!(count(&bob, &alice_id), 1);
    bob.set_history_sync(false).unwrap();
    bob.mark_visible(alice_id.clone(), vec![incoming.id.clone()])
        .unwrap();
    assert_eq!(count(&bob, &alice_id), 0);
    bob.access(|s, _| {
        use mesh_talk_core::node::{AccountDocumentKey, DocumentConversation};
        assert!(
            s.node
                .account_document_meta(&AccountDocumentKey::ReadReceipt {
                    conversation: DocumentConversation::Account(alice_id.clone()),
                    message_id: incoming.id.clone(),
                })
                .is_none()
        );
        Ok(())
    })
    .unwrap();
    bob.send(
        alice_id.clone(),
        "Got it".into(),
        Some(incoming.id),
        "cd".repeat(32),
    )
    .unwrap();
    wait_for(|| {
        let rows = alice.history(bob_id.clone(), 32).unwrap();
        rows.len() == 2 && rows.iter().any(|row| row.mine && row.confirmed)
    });
    assert_eq!(count(&alice, &bob_id), 1);
    // Recreate the durable cut after admission and before draft cleanup.
    // A new process must resolve the receipt before offering a retry.
    alice
        .access(|s, _| {
            use mesh_talk_core::node::{AccountDocumentKey, DocumentConversation};
            let key = AccountDocumentKey::Draft {
                conversation: DocumentConversation::Account(bob_id.clone()),
            };
            let version = s.node.account_document_meta(&key).map(|m| m.version());
            let bytes = serde_json::to_vec(&serde_json::json!({
                "text": "Hello from a phone", "pending_request": "ab".repeat(32)
            }))
            .unwrap();
            s.node
                .put_account_document_if(key, bytes, version, |commit| commit())
                .unwrap();
            Ok(())
        })
        .unwrap();
    alice.lock().unwrap();
    bob.lock().unwrap();
    let reopened =
        MobileSession::open(a.path().to_str().unwrap().into(), PASSWORD.into(), None).unwrap();
    let rows = reopened.history(bob_id.clone(), 32).unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[1].text, "Got it");
    assert_eq!(rows[1].reply_to.as_deref(), Some(accepted.as_str()));
    assert!(reopened.draft(bob_id.clone()).unwrap().text.is_empty());
    assert!(
        reopened
            .inbox()
            .unwrap()
            .people
            .iter()
            .any(|p| p.account_id == bob_id && p.name == "Same name" && !p.nearby)
    );
    reopened.access(|s, runtime| s.connect(runtime, 0)).unwrap();
    assert_eq!(count(&reopened, &bob_id), 1);
    let reply = reopened
        .history(bob_id.clone(), 10)
        .unwrap()
        .into_iter()
        .find(|m| !m.mine)
        .unwrap();
    reopened
        .mark_visible(bob_id.clone(), vec![reply.id.clone()])
        .unwrap();
    assert_eq!(count(&reopened, &bob_id), 0);
    let retry = |id: &str| {
        reopened
            .send(
                bob_id.clone(),
                "Hello from a phone".into(),
                None,
                id.repeat(32),
            )
            .unwrap()
    };
    reopened
        .save_draft(bob_id.clone(), "Keep this draft".into(), None)
        .unwrap();
    assert_eq!(retry("ab"), accepted);
    assert_eq!(
        reopened.draft(bob_id.clone()).unwrap().text,
        "Keep this draft"
    );
    assert_eq!(reopened.history(bob_id.clone(), 32).unwrap().len(), 2);
    assert_ne!(retry("ef"), accepted);
    assert_eq!(reopened.history(bob_id.clone(), 32).unwrap().len(), 3);
    reopened.lock().unwrap();
}

#[track_caller]
fn wait_for(mut check: impl FnMut() -> bool) {
    let end = std::time::Instant::now() + std::time::Duration::from_secs(15);
    while !check() {
        assert!(
            std::time::Instant::now() < end,
            "timed out waiting for the participant to converge"
        );
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
}

#[test]
fn incomplete_login_store_never_falls_back_to_raw_profile_password() {
    let dir = tempfile::tempdir().unwrap();
    let phone = create(&dir, "Original phone");
    phone.lock().unwrap();
    std::fs::create_dir(dir.path().join("profile/login")).unwrap();
    assert!(
        MobileSession::open(dir.path().to_str().unwrap().into(), PASSWORD.into(), None).is_err()
    );
}
