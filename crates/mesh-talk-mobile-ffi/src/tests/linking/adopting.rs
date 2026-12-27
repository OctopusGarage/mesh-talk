//! Same local user and device. Only the explicitly confirmed account may change.
use super::*;

const PREVIOUS_PASSWORD: &str = "previous phone credential";

fn expose(owner: &MobileSession, phone: &MobileSession) -> PhoneIdentity {
    let source = owner.identity().unwrap();
    let announce = owner
        .access(|s, _| {
            Ok(s.node
                .signed_announce(&s.name, s.lan.as_ref().unwrap().listen_tcp_port()))
        })
        .unwrap();
    phone
        .access(|s, rt| {
            if s.lan.is_none() {
                s.node.initialize_physical_lan_only(false);
                s.connect(rt, 0)?;
            }
            s.roster.lock().unwrap().update(
                &announce,
                Ipv4Addr::LOCALHOST.into(),
                &s.node.user_id(),
            );
            Ok(())
        })
        .unwrap();
    source
}

fn named(dir: &TempDir, alias: &str, password: &str) -> Arc<MobileSession> {
    MobileSession::register(root(dir), alias.into(), password.into(), alias.into()).unwrap()
}

fn select(phone: &MobileSession, target: &PhoneIdentity) -> Result<Arc<MobileAccountSwitch>> {
    phone.prepare_account_switch(target.account_id.clone(), target.device_id.clone())
}

#[test]
fn switching_local_user_adopts_only_the_confirmed_account_and_retires_the_previous_session() {
    let source_dir = tempfile::tempdir().unwrap();
    let local_dir = tempfile::tempdir().unwrap();
    let source = named(&source_dir, "alice", PASSWORD);
    let _source = visible(&source);
    let other = named(&local_dir, "bob", PREVIOUS_PASSWORD);
    let other_id = other.identity().unwrap();
    other.lock().unwrap();
    let phone = named(&local_dir, "travel", PREVIOUS_PASSWORD);
    let before = phone.identity().unwrap();
    let local_user = phone
        .access(|s, _| Ok(s.profile.directory.clone()))
        .unwrap();
    let recipient = "88".repeat(16);
    phone
        .save_draft(recipient.clone(), "Only the previous account".into(), None)
        .unwrap();
    phone.set_history_sync(false).unwrap();
    assert!(phone.switch_sources().is_err());
    let target = expose(&source, &phone);
    let candidates = phone.switch_sources().unwrap();
    assert_eq!(candidates.len(), 1);
    assert_eq!(candidates[0].device_id, target.device_id);
    assert_eq!(candidates[0].account_id, target.account_id);
    assert!(
        phone
            .prepare_account_switch(before.account_id.clone(), target.device_id.clone())
            .is_err()
    );
    let attempt = select(&phone, &target).unwrap();
    let code = source
        .start_linking_with_sync("alice".into(), PASSWORD.into(), true)
        .unwrap();
    let alias = phone
        .switch_account(
            attempt,
            before.account_id.clone(),
            PREVIOUS_PASSWORD.into(),
            code,
        )
        .unwrap();
    assert_eq!(alias, "alice");
    assert_eq!(phone.identity(), Err(MobileError::Locked));
    source.lock().unwrap();
    assert!(sign_in(&local_dir, "travel", PREVIOUS_PASSWORD).is_err());
    assert!(sign_in(&local_dir, "alice", PREVIOUS_PASSWORD).is_err());
    let joined = sign_in(&local_dir, "alice", PASSWORD).unwrap();
    let after = joined.identity().unwrap();
    assert_eq!(after.account_id, target.account_id);
    assert_eq!(after.device_id, before.device_id);
    assert_ne!(after.device_id, target.device_id);
    assert_eq!(after.display_name, target.display_name);
    assert!(!after.connected);
    assert_eq!(
        joined
            .access(|s, _| Ok(s.profile.directory.clone()))
            .unwrap(),
        local_user
    );
    assert_eq!(joined.draft(recipient).unwrap().text, "");
    let settings = joined.device_overview().unwrap();
    assert!(!settings.history_enabled && !settings.contacts_enabled);
    assert_eq!(settings.siblings.len(), 1);
    joined.lock().unwrap();
    assert_eq!(
        sign_in(&local_dir, "bob", PREVIOUS_PASSWORD)
            .unwrap()
            .identity()
            .unwrap(),
        other_id
    );
    assert_eq!(
        sign_in(&local_dir, "alice", PASSWORD)
            .unwrap()
            .identity()
            .unwrap(),
        after
    );
}

#[test]
fn canceled_or_stale_switch_never_spends_a_code_or_replaces_the_login() {
    let source_dir = tempfile::tempdir().unwrap();
    let local_dir = tempfile::tempdir().unwrap();
    let source = named(&source_dir, "alice", PASSWORD);
    let _source = visible(&source);
    let phone = named(&local_dir, "travel", PREVIOUS_PASSWORD);
    let before = phone.identity().unwrap();
    let target = expose(&source, &phone);
    let code = source
        .start_linking("alice".into(), PASSWORD.into())
        .unwrap();
    let canceled = select(&phone, &target).unwrap();
    canceled.cancel();
    assert!(
        phone
            .switch_account(
                canceled,
                before.account_id.clone(),
                PREVIOUS_PASSWORD.into(),
                code.clone()
            )
            .is_err()
    );
    phone.lock().unwrap();
    for (id, password) in [
        (&before.account_id, "incorrect password"),
        (&target.account_id, PREVIOUS_PASSWORD),
    ] {
        let current = sign_in(&local_dir, "travel", PREVIOUS_PASSWORD).unwrap();
        expose(&source, &current);
        let attempt = select(&current, &target).unwrap();
        assert!(
            current
                .switch_account(attempt, id.clone(), password.into(), code.clone())
                .is_err()
        );
        current.lock().unwrap();
    }
    let current = sign_in(&local_dir, "travel", PREVIOUS_PASSWORD).unwrap();
    expose(&source, &current);
    let attempt = select(&current, &target).unwrap();
    current.disconnect().unwrap();
    expose(&source, &current);
    assert!(
        current
            .switch_account(
                attempt,
                before.account_id.clone(),
                PREVIOUS_PASSWORD.into(),
                code.clone()
            )
            .is_err()
    );
    current.lock().unwrap();
    assert!(source.device_overview().unwrap().invitation_active);
    source.lock().unwrap();
    assert_eq!(
        sign_in(&local_dir, "travel", PREVIOUS_PASSWORD)
            .unwrap()
            .identity()
            .unwrap(),
        before
    );
}

#[test]
fn source_alias_collision_keeps_both_local_users_intact() {
    let source_dir = tempfile::tempdir().unwrap();
    let local_dir = tempfile::tempdir().unwrap();
    let source = named(&source_dir, "alice", PASSWORD);
    let _source = visible(&source);
    let other = named(&local_dir, "alice", PREVIOUS_PASSWORD);
    let other_id = other.identity().unwrap();
    other.lock().unwrap();
    let phone = named(&local_dir, "travel", PREVIOUS_PASSWORD);
    let before = phone.identity().unwrap();
    let target = expose(&source, &phone);
    let attempt = select(&phone, &target).unwrap();
    let code = source
        .start_linking("alice".into(), PASSWORD.into())
        .unwrap();
    assert_eq!(
        phone.switch_account(
            attempt,
            before.account_id.clone(),
            PREVIOUS_PASSWORD.into(),
            code
        ),
        Err(MobileError::AccountExists)
    );
    phone.lock().unwrap();
    source.lock().unwrap();
    assert_eq!(
        sign_in(&local_dir, "alice", PREVIOUS_PASSWORD)
            .unwrap()
            .identity()
            .unwrap(),
        other_id
    );
    assert_eq!(
        sign_in(&local_dir, "travel", PREVIOUS_PASSWORD)
            .unwrap()
            .identity()
            .unwrap(),
        before
    );
}

#[test]
fn interrupted_keystore_adoption_requires_the_new_login_and_its_factor() {
    let source_dir = tempfile::tempdir().unwrap();
    let source = named(&source_dir, "alice", PASSWORD);
    let _source = visible(&source);
    source
        .access(|s, _| {
            let record = serde_json::json!({
                "version": 1, "login_name": "alice", "password": PASSWORD,
                "security": {"version": 1, "generation": 1, "totp": {
                    "secret": vec![42u8; 20], "recovery_hashes": []
                }}
            });
            s.node
                .publish_account_access_if(serde_json::to_vec(&record).unwrap(), |commit| commit())
                .unwrap();
            Ok(())
        })
        .unwrap();
    for legacy in [false, true] {
        let local_dir = tempfile::tempdir().unwrap();
        let phone = if legacy {
            MobileSession::open(
                root(&local_dir),
                PREVIOUS_PASSWORD.into(),
                Some("original".into()),
            )
            .unwrap()
        } else {
            named(&local_dir, "travel", PREVIOUS_PASSWORD)
        };
        let target = expose(&source, &phone);
        let before = phone.identity().unwrap();
        let attempt = select(&phone, &target).unwrap();
        let code = source
            .start_linking("alice".into(), PASSWORD.into())
            .unwrap();
        let mut old = phone.state.lock().unwrap().take().unwrap();
        let _enter = phone.runtime.enter();
        old.commit_switch(
            &phone.runtime,
            &attempt,
            &before.account_id,
            PREVIOUS_PASSWORD,
            &code,
        )
        .unwrap();
        // Process death after the keystore change, before login convergence.
        old.retire(&phone.runtime, false).unwrap();
        drop(_enter);
        assert!(
            MobileSession::register(
                root(&local_dir),
                "alice".into(),
                PASSWORD.into(),
                "race".into()
            )
            .is_err()
        );
        if legacy {
            assert!(MobileSession::open(root(&local_dir), PREVIOUS_PASSWORD.into(), None).is_err());
        } else {
            assert!(sign_in(&local_dir, "travel", PREVIOUS_PASSWORD).is_err());
        }
        assert!(sign_in(&local_dir, "alice", PREVIOUS_PASSWORD).is_err());
        assert!(matches!(
            sign_in(&local_dir, "alice", PASSWORD),
            Err(MobileError::SecondFactor)
        ));
        assert!(matches!(
            sign_in(&local_dir, "alice", PASSWORD),
            Err(MobileError::SecondFactor)
        ));
    }
}

#[test]
fn interrupted_before_the_keystore_changed_keeps_the_local_account() {
    let dir = tempfile::tempdir().unwrap();
    let phone = named(&dir, "travel", PREVIOUS_PASSWORD);
    let before = phone.identity().unwrap();
    phone
        .access(|s, _| s.record_switch(&"55".repeat(16), 1))
        .unwrap();
    phone.lock().unwrap();
    let reopened = sign_in(&dir, "travel", PREVIOUS_PASSWORD).unwrap();
    assert_eq!(reopened.identity().unwrap(), before);
    reopened.lock().unwrap();
    named(&dir, "alice", PASSWORD).lock().unwrap();
}

#[test]
fn another_local_user_with_the_same_target_account_blocks_the_switch_before_redeeming() {
    let source_dir = tempfile::tempdir().unwrap();
    let local_dir = tempfile::tempdir().unwrap();
    let owner = named(&source_dir, "alice", PASSWORD);
    let source = visible(&owner);
    let first = owner
        .start_linking("alice".into(), PASSWORD.into())
        .unwrap();
    join(&attempt(&local_dir, &source), &source, &first, false).unwrap();
    let active = named(&local_dir, "travel", PREVIOUS_PASSWORD);
    let target = expose(&owner, &active);
    let current = active.identity().unwrap();
    owner
        .start_linking("alice".into(), PASSWORD.into())
        .unwrap();
    assert!(matches!(
        select(&active, &target),
        Err(MobileError::AccountExists)
    ));
    assert!(owner.device_overview().unwrap().invitation_active);
    assert_eq!(active.identity().unwrap(), current);
    active.lock().unwrap();
    owner.lock().unwrap();
    assert_eq!(
        sign_in(&local_dir, "alice", PASSWORD)
            .unwrap()
            .identity()
            .unwrap()
            .account_id,
        target.account_id
    );
}

#[test]
fn a_conflicting_local_factor_policy_cannot_strand_the_user_after_adoption() {
    let source_dir = tempfile::tempdir().unwrap();
    let local_dir = tempfile::tempdir().unwrap();
    let owner = named(&source_dir, "alice", PASSWORD);
    let _source = visible(&owner);
    let phone = named(&local_dir, "travel", PREVIOUS_PASSWORD);
    let before = phone.identity().unwrap();
    phone
        .access(|s, _| {
            let record = serde_json::json!({
                "version":1, "login_name":"travel", "password":PREVIOUS_PASSWORD,
                "security":{"version":1,"generation":3,"totp":null},
            });
            s.node
                .publish_account_access_if(serde_json::to_vec(&record).unwrap(), |commit| commit())
                .unwrap();
            Ok(())
        })
        .unwrap();
    let target = expose(&owner, &phone);
    let code = owner
        .start_linking("alice".into(), PASSWORD.into())
        .unwrap();
    let attempt = select(&phone, &target).unwrap();
    assert_eq!(
        phone.switch_account(
            attempt,
            before.account_id.clone(),
            PREVIOUS_PASSWORD.into(),
            code
        ),
        Err(MobileError::Conflict)
    );
    owner.lock().unwrap();
    assert_eq!(
        sign_in(&local_dir, "travel", PREVIOUS_PASSWORD)
            .unwrap()
            .identity()
            .unwrap(),
        before
    );
}
