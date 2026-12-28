use super::*;

fn reopen(dir: &tempfile::TempDir) -> Result<Arc<MobileSession>> {
    MobileSession::open(dir.path().to_str().unwrap().into(), PASSWORD.into(), None)
}

#[test]
fn phone_retention_is_private_durable_and_hides_old_content_before_cleanup() {
    let dir = tempfile::tempdir().unwrap();
    let phone = create(&dir, "Notes");
    let me = phone.identity().unwrap().account_id;
    assert_eq!(phone.history_storage().unwrap().seconds, 0);
    assert_eq!(phone.maintain_history().unwrap(), None);
    let id = phone
        .send(me.clone(), "orchard".into(), None, "83".repeat(32))
        .unwrap();
    phone.favorite_text(me.clone(), id.clone()).unwrap();
    phone.save_draft(me.clone(), "later".into(), None).unwrap();
    phone.set_history_retention(0, 86400).unwrap();
    let status = phone.history_storage().unwrap();
    assert_eq!(status.seconds, 86400);
    assert!(status.profile_bytes.is_some_and(|bytes| bytes > 0));
    assert!(!status.cleanup_pending);
    assert!(
        phone
            .maintain_history()
            .unwrap()
            .is_some_and(|wait| wait > 0 && wait <= 3_600_000)
    );
    let row = phone
        .message_window(me.clone(), None)
        .unwrap()
        .messages
        .remove(0);
    assert!(row.expires_in_ms.is_none());
    assert!(
        row.retained_for_ms
            .is_some_and(|ms| ms > 0 && ms <= 86_400_000)
    );
    assert_eq!(
        phone
            .copy_messages(me.clone(), None, vec![id.clone()])
            .unwrap(),
        vec!["orchard"]
    );
    assert_eq!(
        phone.set_history_retention(0, 1),
        Err(MobileError::Conflict)
    );
    phone.lock().unwrap();
    let phone = reopen(&dir).unwrap();
    assert_eq!(phone.history_storage().unwrap().seconds, 86400);
    phone.set_history_retention(86400, 1).unwrap();
    wait_for(|| {
        phone
            .message_window(me.clone(), None)
            .unwrap()
            .messages
            .is_empty()
    });
    assert!(
        phone
            .find_messages(me.clone(), "orchard".into())
            .unwrap()
            .ids
            .is_empty()
    );
    assert!(phone.copy_messages(me.clone(), None, vec![id]).is_err());
    phone.set_history_retention(1, 0).unwrap();
    assert_eq!(phone.maintain_history().unwrap(), None);
    phone.lock().unwrap();
    let phone = reopen(&dir).unwrap();
    assert!(
        phone
            .message_window(me.clone(), None)
            .unwrap()
            .messages
            .is_empty()
    );
    assert_eq!(phone.draft(me.clone()).unwrap().text, "later");
    assert_eq!(phone.favorites(String::new(), 0).unwrap().items.len(), 1);
    phone
        .send(me.clone(), "after".into(), None, "87".repeat(32))
        .unwrap();
    let page = phone.message_window(me, None).unwrap();
    assert_eq!(page.messages.len(), 1);
    assert!(page.messages[0].retained_for_ms.is_none());
    phone.lock().unwrap();
}

#[test]
fn phone_retention_cannot_publish_or_apply_a_failed_edit_or_open_an_unreadable_policy() {
    let dir = tempfile::tempdir().unwrap();
    let phone = create(&dir, "Alice");
    let me = phone.identity().unwrap();
    let path = phone
        .access(|s, _| {
            Ok(s.profile.directory.join(format!(
                "history-policy-{}-{}.log",
                me.account_id, me.device_id
            )))
        })
        .unwrap();
    assert!(!path.exists());
    let stage = path.with_extension("upgrading");
    std::fs::create_dir(&stage).unwrap();
    assert!(phone.set_history_retention(0, 1).is_err());
    assert_eq!(phone.history_storage().unwrap().seconds, 0);
    assert_eq!(phone.maintain_history().unwrap(), None);
    std::fs::remove_dir(&stage).unwrap();
    phone.set_history_retention(0, 60).unwrap();
    phone.lock().unwrap();
    std::fs::write(&path, b"broken").unwrap();
    assert!(reopen(&dir).is_err());
    assert_eq!(std::fs::read(path).unwrap(), b"broken");
}
