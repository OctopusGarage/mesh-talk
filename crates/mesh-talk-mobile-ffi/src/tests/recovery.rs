use super::*;
use crate::recovery::{MobileArchive, new_archive_key};
use tempfile::TempDir;

#[test]
fn a_desktop_archive_without_a_signed_name_opens_offline_after_restore() {
    use mesh_talk_core::{
        identity::{account_keystore, keystore},
        node::Node,
        recovery::key::RecoveryKey,
    };
    let first = tempfile::tempdir().unwrap();
    let second = tempfile::tempdir().unwrap();
    let mut data = Vec::new();
    let key = RecoveryKey::generate();
    let account = {
        let runtime = new_runtime().unwrap();
        let _enter = runtime.enter();
        keystore::load_or_create(&first.path().join("identity.keystore"), PASSWORD).unwrap();
        account_keystore::load_or_create(&first.path().join("account.keystore"), PASSWORD).unwrap();
        let source = Node::open_recovery_profile(first.path(), PASSWORD).unwrap();
        let account = source.account_id();
        assert!(source.account_display_name(&account).unwrap().is_none());
        source
            .write_encrypted_recovery_archive(&mut data, &key, 123)
            .unwrap();
        source.close_profile().unwrap();
        account
    };
    let incoming = upload(&second, &data);
    let info = incoming.inspect(key.display()).unwrap();
    assert_eq!(info.created_ms, 123);
    assert_eq!(info.account_id, account);
    incoming.restore("remote".into(), PASSWORD.into()).unwrap();
    let user =
        MobileSession::sign_in(root(&second), "remote".into(), PASSWORD.into(), None).unwrap();
    let me = user.identity().unwrap();
    assert_eq!(me.display_name, "remote");
    assert_eq!(me.account_id, account);
    assert!(!me.connected);
    user.lock().unwrap();
}

#[test]
fn abandoned_restore_is_removed_only_after_releasing_the_installation_lease() {
    let target = tempfile::tempdir().unwrap();
    let stage = target.path().join(".mobile-archive-work");
    let lease = profiles::PhoneStore::acquire(target.path()).unwrap();
    std::fs::create_dir_all(stage.join("profile")).unwrap();
    std::fs::write(stage.join("unfinished"), b"temporary").unwrap();
    std::fs::write(target.path().join("neighbor"), b"unrelated").unwrap();
    assert!(!local_profiles(root(&target)).unwrap().any());
    assert!(stage.exists());
    drop(lease);
    assert!(!local_profiles(root(&target)).unwrap().any());
    assert!(!stage.exists());
    assert!(target.path().join("neighbor").is_file());
}

fn root(dir: &TempDir) -> String {
    dir.path().display().to_string()
}

fn upload(dir: &TempDir, bytes: &[u8]) -> Arc<MobileArchive> {
    let archive = MobileArchive::begin(root(dir)).unwrap();
    for piece in bytes.chunks(777) {
        archive.write_chunk(piece.to_vec()).unwrap();
    }
    archive
}

fn collect(archive: &MobileArchive) -> Vec<u8> {
    let mut data = Vec::new();
    loop {
        let bytes = archive.read_chunk().unwrap();
        if bytes.is_empty() {
            return data;
        }
        data.extend(bytes);
    }
}

#[test]
fn authenticated_backup_recovers_the_account_on_a_fresh_device_without_replacing_another_user() {
    let first = tempfile::tempdir().unwrap();
    let second = tempfile::tempdir().unwrap();
    let phone = MobileSession::register(
        root(&first),
        "alice".into(),
        PASSWORD.into(),
        "Alice".into(),
    )
    .unwrap();
    let me = phone.identity().unwrap();
    let own = me.account_id.clone();
    let text = "hilltop observation";
    let sent = phone
        .send(own.clone(), text.into(), None, "cf".repeat(32))
        .unwrap();
    let editor = phone.security_editor(own.clone()).unwrap();
    let setup = phone
        .begin_authenticator(editor.clone(), PASSWORD.into())
        .unwrap();
    phone
        .confirm_authenticator(editor.clone(), editor.test_code())
        .unwrap();
    let backup = MobileArchive::begin(root(&first)).unwrap();
    let key = new_archive_key();
    let create = |password: &str, proof| {
        backup.prepare(
            Some("alice".into()),
            password.into(),
            proof,
            key.clone(),
            false,
        )
    };
    assert!(create(PASSWORD, None).is_err());
    phone.lock().unwrap();
    assert!(create("wrong password", None).is_err());
    assert!(matches!(
        create(PASSWORD, None),
        Err(MobileError::SecondFactor)
    ));
    assert!(backup.read_chunk().is_err());
    let info = create(PASSWORD, Some(setup.recovery_codes[0].clone())).unwrap();
    assert_eq!(info.account_id, own);
    assert_eq!(info.messages, 1);
    let bytes = collect(&backup);
    assert_eq!(info.bytes as usize, bytes.len());
    assert!(!bytes.windows(text.len()).any(|w| w == text.as_bytes()));
    backup.rewind().unwrap();
    assert_eq!(collect(&backup), bytes);
    assert!(backup.write_chunk(vec![5]).is_err());
    assert!(backup.restore("other".into(), PASSWORD.into()).is_err());
    let other = MobileSession::register(root(&second), "bob".into(), PASSWORD.into(), "Bob".into())
        .unwrap();
    let bob = other.identity().unwrap();
    other.lock().unwrap();
    let restore = upload(&second, &bytes);
    assert!(restore.restore("alice".into(), PASSWORD.into()).is_err());
    assert!(restore.inspect(new_archive_key()).is_err());
    assert!(restore.inspect("invalid".into()).is_err());
    assert_eq!(restore.inspect(key.clone()).unwrap().account_id, own);
    assert!(restore.write_chunk(vec![1]).is_err());
    assert!(matches!(
        restore.restore("bob".into(), PASSWORD.into()),
        Err(MobileError::AccountExists)
    ));
    assert!(restore.restore("alice".into(), "short".into()).is_err());
    let next = "separate password";
    let device = restore.restore("alice".into(), next.into()).unwrap();
    assert_ne!(device, me.device_id);
    assert!(restore.restore("again".into(), next.into()).is_err());
    assert!(MobileSession::sign_in(root(&second), "alice".into(), PASSWORD.into(), None).is_err());
    let recovered =
        MobileSession::sign_in(root(&second), "alice".into(), next.into(), None).unwrap();
    assert_eq!(recovered.identity().unwrap().account_id, own);
    assert_eq!(recovered.identity().unwrap().device_id, device);
    let history = recovered.history(own.clone(), 5).unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].text, text);
    assert_eq!(history[0].id, sent);
    recovered.lock().unwrap();
    let replay = upload(&second, &bytes);
    replay.inspect(key).unwrap();
    assert!(matches!(
        replay.restore("another".into(), next.into()),
        Err(MobileError::AccountExists)
    ));
    let other = MobileSession::sign_in(root(&second), "bob".into(), PASSWORD.into(), None).unwrap();
    assert_eq!(other.identity().unwrap().account_id, bob.account_id);
    assert!(!other.identity().unwrap().connected);
    other.lock().unwrap();
}

#[test]
fn truncated_or_cancelled_archive_never_publishes_a_profile() {
    let source = tempfile::tempdir().unwrap();
    let target = tempfile::tempdir().unwrap();
    let phone = create(&source, "Alice");
    phone.lock().unwrap();
    let key = new_archive_key();
    let export = MobileArchive::begin(root(&source)).unwrap();
    export
        .prepare(None, PASSWORD.into(), None, key.clone(), true)
        .unwrap();
    let bytes = collect(&export);
    let damaged = upload(&target, &bytes[..bytes.len() - 1]);
    assert!(damaged.inspect(key.clone()).is_err());
    assert!(damaged.restore("alice".into(), PASSWORD.into()).is_err());
    let interrupted = upload(&target, &bytes);
    assert!(interrupted.inspect(key.clone()).unwrap().migration);
    interrupted.cancel();
    assert!(matches!(
        interrupted.restore("alice".into(), PASSWORD.into()),
        Err(MobileError::Locked)
    ));
    assert!(!local_profiles(root(&target)).unwrap().any());
    let complete = upload(&target, &bytes);
    complete.inspect(key).unwrap();
    complete.restore("alice".into(), PASSWORD.into()).unwrap();
    assert!(local_profiles(root(&target)).unwrap().named);
    let empty = MobileArchive::begin(root(&source)).unwrap();
    assert!(empty.write_chunk(vec![]).is_err());
    assert!(empty.write_chunk(vec![0; 256 * 1024 + 1]).is_err());
}
