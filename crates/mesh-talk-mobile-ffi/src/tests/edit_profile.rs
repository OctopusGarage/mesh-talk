use super::*;

#[test]
fn signed_profile_changes_survive_reopen_and_a_stale_editor_cannot_replace_another_devices_update()
{
    let dir = tempfile::tempdir().unwrap();
    let active = create(&dir, "Alice");
    let old = active.my_profile().unwrap();
    assert_eq!(old.display_name, "Alice");
    assert!(old.bio.is_empty());
    assert!(old.avatar.is_none());
    let mut edit = old.clone();
    edit.display_name = "  林小雨 ☀️  ".into();
    edit.bio = "First line\nSecond line".into();
    let jpeg = "data:image/jpeg;base64,/9j/AA==";
    edit.avatar = Some(jpeg.into());
    let saved = active.save_my_profile(edit).unwrap();
    assert_eq!(saved.display_name, "林小雨 ☀️");
    assert_ne!(old.version, saved.version);
    assert_eq!(active.identity().unwrap().display_name, saved.display_name);
    assert_eq!(active.save_my_profile(saved.clone()).unwrap(), saved);
    assert_eq!(active.save_my_profile(old), Err(MobileError::Conflict));
    active
        .access(|s, _| {
            s.node.set_account_display_name("Edited elsewhere").unwrap();
            Ok(())
        })
        .unwrap();
    assert_eq!(
        active.save_my_profile(saved.clone()),
        Err(MobileError::Conflict)
    );
    active.lock().unwrap();
    let reopened =
        MobileSession::open(dir.path().display().to_string(), PASSWORD.into(), None).unwrap();
    let mut current = reopened.my_profile().unwrap();
    assert_eq!(current.display_name, "Edited elsewhere");
    assert_eq!(current.bio, saved.bio);
    assert_eq!(current.avatar.as_deref(), Some(jpeg));
    assert_eq!(current.account_id, saved.account_id);
    current.avatar = None;
    assert_eq!(reopened.save_my_profile(current).unwrap().avatar, None);
    reopened.lock().unwrap();
    let again =
        MobileSession::open(dir.path().display().to_string(), PASSWORD.into(), None).unwrap();
    assert!(again.my_profile().unwrap().avatar.is_none());
}

#[test]
fn invalid_profile_updates_leave_the_whole_signed_record_untouched() {
    let dir = tempfile::tempdir().unwrap();
    let active = create(&dir, "Alice");
    let before = active.my_profile().unwrap();
    for change in [
        MyProfile {
            account_id: "ff".repeat(16),
            ..before.clone()
        },
        MyProfile {
            display_name: "a".repeat(51),
            ..before.clone()
        },
        MyProfile {
            display_name: " \n".into(),
            ..before.clone()
        },
        MyProfile {
            bio: "界".repeat(683),
            ..before.clone()
        },
        MyProfile {
            avatar: Some("data:image/svg+xml;base64,PHN2Zz4=".into()),
            ..before.clone()
        },
        MyProfile {
            avatar: Some("data:image/png;base64,/9j/AA==".into()),
            ..before.clone()
        },
        MyProfile {
            avatar: Some("data:image/jpeg;base64,/9j/".to_owned() + &"AAAA".repeat(12288)),
            ..before.clone()
        },
    ] {
        assert!(active.save_my_profile(change).is_err());
        assert_eq!(active.my_profile().unwrap(), before);
    }
    let saved = active
        .save_my_profile(MyProfile {
            bio: "x".repeat(2048),
            ..before
        })
        .unwrap();
    assert_eq!(saved.bio.len(), 2048);
}
