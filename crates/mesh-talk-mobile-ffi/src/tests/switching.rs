use super::*;
use tempfile::TempDir;

const OTHER_PASSWORD: &str = "another private test phrase";

fn path(dir: &TempDir) -> String {
    dir.path().to_str().unwrap().to_owned()
}

fn register(dir: &TempDir, name: &str, password: &str) -> Result<Arc<MobileSession>> {
    MobileSession::register(
        path(dir),
        name.into(),
        password.into(),
        "Shared nickname".into(),
    )
}

fn sign_in(dir: &TempDir, name: &str, password: &str) -> Result<Arc<MobileSession>> {
    MobileSession::sign_in(path(dir), name.into(), password.into(), None)
}

#[test]
fn switching_users_keeps_one_writer_and_separates_conversations_and_drafts() {
    let dir = tempfile::tempdir().unwrap();
    let peer = "39".repeat(16);
    let alice = register(&dir, "alice", PASSWORD).unwrap();
    let original = alice.identity().unwrap();
    alice
        .save_draft(peer.clone(), "Alice draft".into(), None)
        .unwrap();
    alice
        .send(
            original.account_id.clone(),
            "Alice note".into(),
            None,
            "47".repeat(32),
        )
        .unwrap();
    assert!(register(&dir, "bob", OTHER_PASSWORD).is_err());
    alice.lock().unwrap();
    let bob = register(&dir, "bob", OTHER_PASSWORD).unwrap();
    let other = bob.identity().unwrap();
    assert_ne!(original.account_id, other.account_id);
    assert_ne!(original.device_id, other.device_id);
    assert!(bob.draft(peer.clone()).unwrap().text.is_empty());
    assert!(
        bob.history(original.account_id.clone(), 10)
            .unwrap()
            .is_empty()
    );
    assert!(
        bob.history(other.account_id.clone(), 10)
            .unwrap()
            .is_empty()
    );
    bob.save_draft(peer.clone(), "Bob draft".into(), None)
        .unwrap();
    assert!(sign_in(&dir, "alice", PASSWORD).is_err());
    assert!(matches!(alice.inbox(), Err(MobileError::Locked)));
    bob.lock().unwrap();
    assert!(register(&dir, "alice", OTHER_PASSWORD).is_err());
    assert!(sign_in(&dir, "bob", PASSWORD).is_err());
    assert!(sign_in(&dir, "alice", OTHER_PASSWORD).is_err());
    let alice = sign_in(&dir, "alice", PASSWORD).unwrap();
    assert_eq!(alice.identity().unwrap(), original);
    assert_eq!(alice.draft(peer.clone()).unwrap().text, "Alice draft");
    assert_eq!(
        alice.history(original.account_id, 10).unwrap()[0].text,
        "Alice note"
    );
    alice.lock().unwrap();
    let bob = sign_in(&dir, "bob", OTHER_PASSWORD).unwrap();
    assert_eq!(bob.identity().unwrap(), other);
    assert_eq!(bob.draft(peer).unwrap().text, "Bob draft");
    bob.lock().unwrap();
}

#[test]
fn a_legacy_password_only_user_can_coexist_with_a_named_user() {
    let dir = tempfile::tempdir().unwrap();
    let old = create(&dir, "Original");
    let original = old.identity().unwrap();
    old.lock().unwrap();
    let second = register(&dir, "bob", OTHER_PASSWORD).unwrap();
    let other = second.identity().unwrap();
    second.lock().unwrap();
    assert!(!dir.path().join("profile/login").exists());
    assert!(MobileSession::open(path(&dir), OTHER_PASSWORD.into(), None).is_err());
    let old = MobileSession::open(path(&dir), PASSWORD.into(), None).unwrap();
    assert_eq!(old.identity().unwrap(), original);
    old.lock().unwrap();
    assert_eq!(
        sign_in(&dir, "bob", OTHER_PASSWORD)
            .unwrap()
            .identity()
            .unwrap(),
        other
    );
}

#[test]
fn updated_alias_routes_to_the_original_store_and_keeps_its_old_name_reserved() {
    let dir = tempfile::tempdir().unwrap();
    register(&dir, "alice", PASSWORD).unwrap().lock().unwrap();
    let bob = register(&dir, "bob", OTHER_PASSWORD).unwrap();
    let original = bob.identity().unwrap();
    let updated = "a new shared login password";
    bob.access(|s, _| {
        let record = serde_json::json!({
            "version": 1, "login_name": "robert", "password": updated
        });
        s.node
            .publish_account_access_if(serde_json::to_vec(&record).unwrap(), |commit| commit())
            .unwrap();
        Ok(())
    })
    .unwrap();
    bob.inbox().unwrap();
    bob.lock().unwrap();
    assert!(register(&dir, "robert", PASSWORD).is_err());
    assert!(register(&dir, "bob", PASSWORD).is_err());
    assert!(sign_in(&dir, "bob", OTHER_PASSWORD).is_err());
    let reopened = sign_in(&dir, "robert", updated).unwrap();
    assert_eq!(reopened.identity().unwrap().device_id, original.device_id);
    reopened.lock().unwrap();
    assert_ne!(
        sign_in(&dir, "alice", PASSWORD)
            .unwrap()
            .identity()
            .unwrap()
            .account_id,
        original.account_id
    );
}

#[test]
fn an_unreadable_neighbor_blocks_additions_but_does_not_lock_out_a_healthy_user() {
    let dir = tempfile::tempdir().unwrap();
    let first = register(&dir, "alice", PASSWORD).unwrap();
    let id = first.identity().unwrap();
    first.lock().unwrap();
    let others = dir.path().join("profiles");
    std::fs::create_dir(&others).unwrap();
    let damage = others.join("da7c5f35-9731-4319-aaef-bd5b23eed040");
    std::fs::write(&damage, b"incomplete").unwrap();
    assert!(register(&dir, "bob", OTHER_PASSWORD).is_err());
    assert_eq!(
        sign_in(&dir, "alice", PASSWORD)
            .unwrap()
            .identity()
            .unwrap(),
        id
    );
    assert_eq!(std::fs::read(&damage).unwrap(), b"incomplete");
}

#[test]
fn a_damaged_original_login_never_falls_back_to_password_only_or_blocks_other_users() {
    let dir = tempfile::tempdir().unwrap();
    register(&dir, "alice", PASSWORD).unwrap().lock().unwrap();
    let bob = register(&dir, "bob", OTHER_PASSWORD).unwrap();
    let id = bob.identity().unwrap();
    bob.lock().unwrap();
    let damage = dir.path().join("profile/login");
    std::fs::remove_dir_all(&damage).unwrap();
    std::fs::write(&damage, b"incomplete").unwrap();
    let options = local_profiles(path(&dir)).unwrap();
    assert!(options.named && !options.legacy);
    assert!(MobileSession::open(path(&dir), PASSWORD.into(), None).is_err());
    assert!(register(&dir, "alice", OTHER_PASSWORD).is_err());
    let reopened = sign_in(&dir, "bob", OTHER_PASSWORD).unwrap();
    assert_eq!(reopened.identity().unwrap(), id);
    assert_eq!(std::fs::read(&damage).unwrap(), b"incomplete");
}

#[test]
fn device_preferences_are_separate_from_account_identity_and_other_local_users() {
    let dir = tempfile::tempdir().unwrap();
    let phone = register(&dir, "alice", PASSWORD).unwrap();
    let before = phone.identity().unwrap();
    assert_eq!(
        phone.rename_device("no\nname".into(), true),
        Err(MobileError::InvalidInput)
    );
    assert_eq!(
        phone.rename_device("界".repeat(43), true),
        Err(MobileError::InvalidInput)
    );
    phone
        .rename_device("  Travel phone  ".into(), true)
        .unwrap();
    phone
        .access(|s, _| {
            assert_eq!(
                s.node.device_hostnames().unwrap()[&before.device_id],
                "Travel phone"
            );
            assert_eq!(
                s.node
                    .account_display_name(&before.account_id)
                    .unwrap()
                    .as_ref(),
                Some(&before.display_name)
            );
            Ok(())
        })
        .unwrap();
    for (category, enabled) in [
        (SyncOption::History, false),
        (SyncOption::Attachments, true),
        (SyncOption::Profile, false),
        (SyncOption::Appearance, true),
        (SyncOption::Contacts, true),
    ] {
        phone.set_sync_category(category, enabled).unwrap();
    }
    assert_eq!(phone.identity().unwrap(), before);
    phone.lock().unwrap();
    assert_eq!(
        phone.set_sync_category(SyncOption::Contacts, false),
        Err(MobileError::Locked)
    );
    let other = register(&dir, "bob", OTHER_PASSWORD).unwrap();
    let theirs = other.device_overview().unwrap();
    assert!(theirs.history_enabled && theirs.profile_enabled);
    assert!(!theirs.share_label && theirs.device_label.is_empty());
    assert!(!theirs.contacts_enabled && !theirs.appearance_enabled && !theirs.attachments_enabled);
    other.lock().unwrap();
    let reopened = sign_in(&dir, "alice", PASSWORD).unwrap();
    let mine = reopened.device_overview().unwrap();
    assert_eq!(mine.device_label, "Travel phone");
    assert!(
        mine.share_label
            && mine.contacts_enabled
            && mine.attachments_enabled
            && mine.appearance_enabled
    );
    assert!(!mine.history_enabled && !mine.profile_enabled);
    reopened.rename_device("".into(), false).unwrap();
    let reset = reopened.device_overview().unwrap();
    assert!(!reset.share_label && reset.device_label.is_empty());
    assert_eq!(reopened.identity().unwrap(), before);
}
