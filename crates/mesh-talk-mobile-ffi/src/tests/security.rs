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
