use super::*;

// Exercise the real participant tasks, without sharing a database or relying
// on multicast between test processes.
fn observe(observer: &MobileSession, peer: &MobileSession) {
    let announce = peer
        .access(|s, _| {
            Ok(s.node
                .signed_announce(&s.name, s.lan.as_ref().unwrap().listen_tcp_port()))
        })
        .unwrap();
    observer
        .access(|s, _| {
            s.roster.lock().unwrap().update(
                &announce,
                Ipv4Addr::LOCALHOST.into(),
                &s.node.user_id(),
            );
            Ok(())
        })
        .unwrap();
}

#[test]
fn linked_devices_reconcile_offline_edits_without_history_or_a_second_save() {
    let first = tempfile::tempdir().unwrap();
    let second = tempfile::tempdir().unwrap();
    let owner = create(&first, "Alice");
    let source = visible(&owner);
    let code = owner
        .start_linking_with_sync("alice".into(), PASSWORD.into(), true)
        .unwrap();
    join(&attempt(&second, &source), &source, &code, false).unwrap();
    let phone = sign_in(&second, "alice", PASSWORD).unwrap();
    let stale = owner.my_profile().unwrap();
    let mut edit = phone.my_profile().unwrap();
    edit.display_name = "Name from phone".into();
    edit.bio = "Saved while disconnected".into();
    let saved = phone.save_my_profile(edit).unwrap();
    owner
        .set_appearance(
            saved.account_id.clone(),
            AppearanceField::Language,
            Some("ja".into()),
        )
        .unwrap();
    assert!(!phone.device_overview().unwrap().history_enabled);
    assert_eq!(phone.appearance().unwrap().language, None);
    visible(&phone);
    observe(&owner, &phone);
    observe(&phone, &owner);

    wait_for(|| owner.my_profile().unwrap() == saved);
    wait_for(|| phone.appearance().unwrap().language.as_deref() == Some("ja"));
    owner.inbox().unwrap();
    assert_eq!(owner.identity().unwrap().display_name, saved.display_name);
    assert_eq!(owner.save_my_profile(stale), Err(MobileError::Conflict));
    owner.lock().unwrap();
    phone.lock().unwrap();

    let reopened = sign_in(&second, "alice", PASSWORD).unwrap();
    assert_eq!(reopened.my_profile().unwrap(), saved);
    assert_eq!(
        reopened.appearance().unwrap().language.as_deref(),
        Some("ja")
    );
    assert!(!reopened.device_overview().unwrap().history_enabled);
    reopened.lock().unwrap();
}

#[test]
fn online_edits_reach_a_different_account_without_a_new_announcement() {
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let alice = create(&a, "Alice");
    let bob = create(&b, "Bob");
    visible(&alice);
    visible(&bob);
    observe(&alice, &bob);
    observe(&bob, &alice);
    let mut edit = alice.my_profile().unwrap();
    let account = edit.account_id.clone();
    let received = || {
        bob.access(|s, _| Ok(s.node.account_profile(&account).unwrap()))
            .unwrap()
    };
    wait_for(|| received().is_some());
    edit.display_name = "Alicia".into();
    edit.bio = "A new bio".into();
    alice.save_my_profile(edit).unwrap();
    wait_for(|| received().is_some_and(|p| p.display_name == "Alicia" && p.bio == "A new bio"));
    alice.lock().unwrap();
    bob.lock().unwrap();
}
