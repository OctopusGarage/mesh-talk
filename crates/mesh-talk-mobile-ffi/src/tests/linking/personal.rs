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

#[test]
fn authenticator_changes_use_private_access_and_leave_both_history_choices_alone() {
    let first = tempfile::tempdir().unwrap();
    let second = tempfile::tempdir().unwrap();
    let owner = create(&first, "Alice");
    let source = visible(&owner);
    let code = owner
        .start_linking_with_sync("alice".into(), PASSWORD.into(), true)
        .unwrap();
    join(&attempt(&second, &source), &source, &code, false).unwrap();
    let phone = sign_in(&second, "alice", PASSWORD).unwrap();
    let account = owner.identity().unwrap().account_id;
    let editor = owner.security_editor(account.clone()).unwrap();
    let setup = owner
        .begin_authenticator(editor.clone(), PASSWORD.into())
        .unwrap();
    let proof = editor.test_code();
    let status = owner.confirm_authenticator(editor, proof).unwrap();
    assert!(status.enabled && !status.sync_pending);
    assert!(owner.device_overview().unwrap().history_enabled);
    assert!(!phone.security_status().unwrap().enabled);
    visible(&phone);
    observe(&owner, &phone);
    observe(&phone, &owner);
    wait_for(|| phone.security_status().unwrap().enabled);
    assert!(!phone.device_overview().unwrap().history_enabled);
    phone.lock().unwrap();
    assert!(matches!(
        sign_in(&second, "alice", PASSWORD),
        Err(MobileError::SecondFactor)
    ));
    let phone = MobileSession::sign_in(
        root(&second),
        "alice".into(),
        PASSWORD.into(),
        Some(setup.recovery_codes[0].clone()),
    )
    .unwrap();
    assert_eq!(phone.security_status().unwrap().recovery_remaining, 9);
    assert_eq!(owner.security_status().unwrap().recovery_remaining, 10);
    let flow = phone.security_editor(account).unwrap();
    let status = phone
        .disable_authenticator(flow, PASSWORD.into(), setup.recovery_codes[1].clone())
        .unwrap();
    assert!(!status.enabled && !status.sync_pending);
    visible(&phone);
    observe(&owner, &phone);
    observe(&phone, &owner);
    wait_for(|| !owner.security_status().unwrap().enabled);
    assert!(owner.device_overview().unwrap().history_enabled);
    assert!(!phone.device_overview().unwrap().history_enabled);
    owner.lock().unwrap();
    phone.lock().unwrap();
    for dir in [&first, &second] {
        let opened = sign_in(dir, "alice", PASSWORD).unwrap();
        assert!(!opened.security_status().unwrap().enabled);
        opened.lock().unwrap();
    }
}

#[test]
fn committed_local_policy_survives_a_missing_publication_and_retries_only_after_reauthentication() {
    let dir = tempfile::tempdir().unwrap();
    let phone = create(&dir, "Travel");
    visible(&phone);
    phone
        .start_linking("alice".into(), PASSWORD.into())
        .unwrap();
    phone.stop_linking().unwrap();
    phone.disconnect().unwrap();
    let id = phone.identity().unwrap().account_id;
    let flow = phone.security_editor(id.clone()).unwrap();
    let setup = phone
        .begin_authenticator(flow.clone(), PASSWORD.into())
        .unwrap();
    flow.commit_local_for_test(&phone);
    assert!(phone.security_status().unwrap().sync_pending);
    phone.lock().unwrap();
    assert!(matches!(
        sign_in(&dir, "alice", PASSWORD),
        Err(MobileError::SecondFactor)
    ));
    let phone = MobileSession::sign_in(
        root(&dir),
        "alice".into(),
        PASSWORD.into(),
        Some(setup.recovery_codes[0].clone()),
    )
    .unwrap();
    let flow = phone.security_editor(id.clone()).unwrap();
    assert!(
        phone
            .retry_security_sync(flow.clone(), "wrong".into())
            .is_err()
    );
    assert!(phone.security_status().unwrap().sync_pending);
    let current = phone.retry_security_sync(flow, PASSWORD.into()).unwrap();
    assert!(current.enabled && !current.sync_pending);
    assert_eq!(current.recovery_remaining, 9);
    phone.lock().unwrap();
    let opened = MobileSession::sign_in(
        root(&dir),
        "alice".into(),
        PASSWORD.into(),
        Some(setup.recovery_codes[1].clone()),
    )
    .unwrap();
    assert!(!opened.security_status().unwrap().sync_pending);
}
