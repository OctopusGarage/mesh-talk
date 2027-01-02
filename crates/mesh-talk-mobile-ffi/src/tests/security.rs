use super::*;

fn user(dir: &tempfile::TempDir) -> Arc<MobileSession> {
    MobileSession::register(
        dir.path().display().to_string(),
        "alice".into(),
        PASSWORD.into(),
        "Alice".into(),
    )
    .unwrap()
}
fn editor(phone: &MobileSession) -> Arc<MobileSecurity> {
    phone
        .security_editor(phone.identity().unwrap().account_id)
        .unwrap()
}

#[test]
fn interrupted_rekey_follows_the_keystore_and_never_admits_the_old_device_slot() {
    let next = "new account password";
    for replaced in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().display().to_string();
        let phone = user(&dir);
        phone.set_history_sync(true).unwrap();
        let before = phone.identity().unwrap();
        let flow = editor(&phone);
        let old = phone
            .verify_device_unlock(flow.clone(), PASSWORD.into())
            .unwrap();
        let state = phone.state.lock().unwrap().take().unwrap();
        let _enter = phone.runtime.enter();
        let mut target = String::new();
        let result = state.node.rekey_account_if(
            &state.profile.directory.join("account.keystore"),
            &state.password,
            |id| {
                target = id.to_owned();
                state.record_rekey(id, next, &flow).unwrap();
                if !replaced {
                    return Err(mesh_talk_core::node::NodeError::Authorization(
                        "interrupted".into(),
                    ));
                }
                Ok(())
            },
        );
        assert_eq!(result.is_ok(), replaced);
        state.retire(&phone.runtime, false).unwrap();
        drop(_enter);
        let pending = dir.path().join("profile/account-rekey.log");
        assert!(
            !std::fs::read(&pending)
                .unwrap()
                .windows(next.len())
                .any(|s| s == next.as_bytes())
        );
        let login = |password: &str| {
            MobileSession::sign_in(root.clone(), "alice".into(), password.into(), None)
        };
        let reopened = if replaced {
            assert!(login(PASSWORD).is_err());
            assert!(matches!(
                MobileSession::sign_in_on_device(
                    root.clone(),
                    "alice".into(),
                    next.into(),
                    None,
                    old,
                ),
                Err(MobileError::Conflict)
            ));
            let fresh = login(next).unwrap();
            assert_eq!(fresh.identity().unwrap().account_id, target);
            fresh
        } else {
            let original = login(PASSWORD).unwrap();
            assert_eq!(original.identity().unwrap(), before);
            original
        };
        assert!(!pending.exists());
        assert_eq!(reopened.identity().unwrap().device_id, before.device_id);
        assert!(reopened.device_overview().unwrap().history_enabled);
        reopened.lock().unwrap();
        assert!(login(if replaced { PASSWORD } else { next }).is_err());
        login(if replaced { next } else { PASSWORD })
            .unwrap()
            .lock()
            .unwrap();
    }
}

#[test]
fn local_rekey_requires_the_right_editor_and_current_factor_then_retires_the_old_account() {
    let dir = tempfile::tempdir().unwrap();
    let phone = user(&dir);
    let root = dir.path().display().to_string();
    let me = phone.identity().unwrap();
    let next = "a different and private passphrase";
    let flow = editor(&phone);
    let setup = phone
        .begin_authenticator(flow.clone(), PASSWORD.into())
        .unwrap();
    let proof = flow.test_code();
    phone.confirm_authenticator(flow, proof).unwrap();
    let stale = editor(&phone);
    let active = editor(&phone);
    let replace = |flow, current: &str, replacement: &str, proof| {
        phone.rekey_account(
            flow,
            me.account_id.clone(),
            current.into(),
            replacement.into(),
            proof,
        )
    };
    let recovery = || Some(setup.recovery_codes[0].clone());
    assert!(replace(stale, PASSWORD, next, recovery()).is_err());
    assert!(replace(active.clone(), "wrong", next, recovery()).is_err());
    assert!(replace(active.clone(), PASSWORD, PASSWORD, recovery()).is_err());
    assert!(matches!(
        replace(active.clone(), PASSWORD, next, None),
        Err(MobileError::SecondFactor)
    ));
    assert_eq!(phone.identity().unwrap(), me);
    assert_eq!(phone.security_status().unwrap().recovery_remaining, 10);
    let new_id = replace(active, PASSWORD, next, recovery()).unwrap();
    assert_ne!(new_id, me.account_id);
    assert!(matches!(phone.identity(), Err(MobileError::Locked)));
    let login = |password: &str, proof| {
        MobileSession::sign_in(root.clone(), "alice".into(), password.into(), proof)
    };
    assert!(login(PASSWORD, None).is_err());
    assert!(matches!(login(next, None), Err(MobileError::SecondFactor)));
    assert!(matches!(
        login(next, recovery()),
        Err(MobileError::SecondFactor)
    ));
    let reopened = login(next, Some(setup.recovery_codes[1].clone())).unwrap();
    let after = reopened.identity().unwrap();
    assert_eq!(after.account_id, new_id);
    assert_eq!(after.device_id, me.device_id);
    assert_eq!(after.display_name, me.display_name);
    assert_eq!(after.login_name, me.login_name);
    assert!(!after.connected);
    assert!(reopened.device_overview().unwrap().siblings.is_empty());
}

#[test]
fn live_session_return_rechecks_credentials_and_never_reopens_a_retired_session() {
    let dir = tempfile::tempdir().unwrap();
    let phone = user(&dir);
    let unlock = |password: &str, proof: Option<String>| {
        phone.verify_messaging_return(password.into(), proof)
    };
    unlock(PASSWORD, None).unwrap();
    let flow = editor(&phone);
    let setup = phone
        .begin_authenticator(flow.clone(), PASSWORD.into())
        .unwrap();
    let proof = flow.test_code();
    phone.confirm_authenticator(flow, proof).unwrap();
    let recovery = || Some(setup.recovery_codes[0].clone());
    assert!(unlock("wrong", recovery()).is_err());
    assert!(matches!(
        unlock(PASSWORD, None),
        Err(MobileError::SecondFactor)
    ));
    unlock(PASSWORD, recovery()).unwrap();
    assert!(unlock(PASSWORD, recovery()).is_err());
    phone.lock().unwrap();
    assert!(matches!(unlock(PASSWORD, None), Err(MobileError::Locked)));
}

#[test]
fn device_unlock_rechecks_the_local_login_and_never_replaces_a_second_factor() {
    let dir = tempfile::tempdir().unwrap();
    let phone = user(&dir);
    let original = editor(&phone);
    assert!(
        phone
            .verify_device_unlock(original.clone(), "wrong".into())
            .is_err()
    );
    let mut wrong_revision = phone
        .verify_device_unlock(original.clone(), PASSWORD.into())
        .unwrap();
    let flow = editor(&phone);
    assert!(
        phone
            .verify_device_unlock(original, PASSWORD.into())
            .is_err()
    );
    let setup = phone
        .begin_authenticator(flow.clone(), PASSWORD.into())
        .unwrap();
    let proof = flow.test_code();
    phone.confirm_authenticator(flow, proof).unwrap();
    let binding = phone
        .verify_device_unlock(editor(&phone), PASSWORD.into())
        .unwrap();
    wrong_revision.revision = binding.revision.wrapping_add(1);
    phone.lock().unwrap();
    let open = |expected, password: &str, proof| {
        MobileSession::sign_in_on_device(
            dir.path().display().to_string(),
            "alice".into(),
            password.into(),
            proof,
            expected,
        )
    };
    let recovery = || Some(setup.recovery_codes[0].clone());
    let mut other_account = binding.clone();
    other_account.account_id.push('0');
    let mut other_phone = binding.clone();
    other_phone.device_id.push('0');
    for stale in [wrong_revision, other_account, other_phone] {
        assert!(matches!(
            open(stale, PASSWORD, recovery()),
            Err(MobileError::Conflict)
        ));
    }
    assert!(open(binding.clone(), "wrong", recovery()).is_err());
    assert!(matches!(
        open(binding.clone(), PASSWORD, None),
        Err(MobileError::SecondFactor)
    ));
    let unlocked = open(binding, PASSWORD, recovery()).unwrap();
    assert_eq!(unlocked.security_status().unwrap().recovery_remaining, 9);
}

#[test]
fn setup_requires_fresh_credentials_and_never_survives_cancel_replacement_or_lock() {
    let dir = tempfile::tempdir().unwrap();
    let phone = user(&dir);
    assert!(!phone.security_status().unwrap().enabled);
    assert!(phone.security_editor("ab".repeat(16)).is_err());
    let flow = editor(&phone);
    assert!(
        phone
            .begin_authenticator(flow.clone(), "wrong".into())
            .is_err()
    );
    let setup = phone
        .begin_authenticator(flow.clone(), PASSWORD.into())
        .unwrap();
    assert_eq!(setup.manual_seed.len(), 32);
    assert_eq!(setup.recovery_codes.len(), 10);
    assert!(!phone.security_status().unwrap().enabled);
    let code = flow.test_code();
    flow.cancel();
    assert!(phone.confirm_authenticator(flow, code).is_err());

    let old = editor(&phone);
    phone
        .begin_authenticator(old.clone(), PASSWORD.into())
        .unwrap();
    let proof = old.test_code();
    let current = editor(&phone);
    assert!(phone.confirm_authenticator(old, proof).is_err());
    phone
        .begin_authenticator(current.clone(), PASSWORD.into())
        .unwrap();
    let code = current.test_code();
    phone.lock().unwrap();
    let reopened = MobileSession::sign_in(
        dir.path().display().to_string(),
        "alice".into(),
        PASSWORD.into(),
        None,
    )
    .unwrap();
    assert!(reopened.confirm_authenticator(current, code).is_err());
    assert!(!reopened.security_status().unwrap().enabled);
}

#[test]
fn activation_consumes_proof_and_recovery_is_local_and_durable() {
    let dir = tempfile::tempdir().unwrap();
    let phone = user(&dir);
    let flow = editor(&phone);
    let setup = phone
        .begin_authenticator(flow.clone(), PASSWORD.into())
        .unwrap();
    assert!(
        phone
            .confirm_authenticator(flow.clone(), "invalid".into())
            .is_err()
    );
    let code = flow.test_code();
    let status = phone
        .confirm_authenticator(flow.clone(), code.clone())
        .unwrap();
    assert!(status.enabled && !status.sync_pending);
    assert_eq!(status.recovery_remaining, 10);
    assert!(phone.confirm_authenticator(flow, code.clone()).is_err());
    assert!(
        phone
            .begin_authenticator(editor(&phone), PASSWORD.into())
            .is_err()
    );
    phone.lock().unwrap();
    let open = |proof| {
        MobileSession::sign_in(
            dir.path().display().to_string(),
            "alice".into(),
            PASSWORD.into(),
            proof,
        )
    };
    assert!(matches!(open(None), Err(MobileError::SecondFactor)));
    assert!(matches!(open(Some(code)), Err(MobileError::SecondFactor)));
    let recovery = setup.recovery_codes[0].clone();
    let reopened = open(Some(recovery.clone())).unwrap();
    assert_eq!(reopened.security_status().unwrap().recovery_remaining, 9);
    reopened.lock().unwrap();
    assert!(matches!(
        open(Some(recovery)),
        Err(MobileError::SecondFactor)
    ));
    let phone = open(Some(setup.recovery_codes[1].clone())).unwrap();
    let next = setup.recovery_codes[2].clone();
    assert!(
        phone
            .disable_authenticator(editor(&phone), "wrong".into(), next.clone())
            .is_err()
    );
    assert!(phone.security_status().unwrap().enabled);
    let status = phone
        .disable_authenticator(editor(&phone), PASSWORD.into(), next)
        .unwrap();
    assert!(!status.enabled && !status.sync_pending);
    phone.lock().unwrap();
    assert!(!open(None).unwrap().security_status().unwrap().enabled);
}

#[test]
fn expired_or_failed_reauthentication_invalidates_an_earlier_setup() {
    let dir = tempfile::tempdir().unwrap();
    let phone = user(&dir);
    let flow = editor(&phone);
    phone
        .begin_authenticator(flow.clone(), PASSWORD.into())
        .unwrap();
    let code = flow.test_code();
    assert!(
        phone
            .begin_authenticator(flow.clone(), "incorrect".into())
            .is_err()
    );
    assert!(phone.confirm_authenticator(flow.clone(), code).is_err());
    phone
        .begin_authenticator(flow.clone(), PASSWORD.into())
        .unwrap();
    let proof = flow.test_code();
    flow.expire_for_test();
    assert!(phone.confirm_authenticator(flow, proof).is_err());
    assert!(!phone.security_status().unwrap().enabled);
}

#[test]
fn password_only_upgrade_is_explicit_and_keeps_the_offline_identity() {
    let dir = tempfile::tempdir().unwrap();
    let phone = create(&dir, "First phone");
    let before = phone.identity().unwrap();
    let grant = editor(&phone);
    assert!(
        phone
            .add_login(grant.clone(), "alice".into(), "bad".into())
            .is_err()
    );
    assert!(!dir.path().join("profile/login").exists());
    grant.cancel();
    assert!(
        phone
            .add_login(grant, "alice".into(), PASSWORD.into())
            .is_err()
    );
    let after = phone
        .add_login(editor(&phone), "alice".into(), PASSWORD.into())
        .unwrap();
    assert_eq!(after.account_id, before.account_id);
    assert_eq!(after.device_id, before.device_id);
    assert_eq!(after.login_name.as_deref(), Some("alice"));
    assert!(!phone.security_status().unwrap().enabled);
    phone.lock().unwrap();
    let root = dir.path().display().to_string();
    assert!(MobileSession::open(root.clone(), PASSWORD.into(), None).is_err());
    let reopened = MobileSession::sign_in(root, "alice".into(), PASSWORD.into(), None).unwrap();
    assert_eq!(reopened.identity().unwrap(), after);
}
