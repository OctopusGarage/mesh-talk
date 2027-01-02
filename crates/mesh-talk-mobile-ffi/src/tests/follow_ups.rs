use super::*;

#[test]
fn follow_ups_reopen_without_text_and_complete_after_history_disappears() {
    let dir = tempfile::tempdir().unwrap();
    let phone = create(&dir, "Later");
    let me = phone.identity().unwrap().account_id;
    let send = |k: u32| {
        phone
            .send(
                me.clone(),
                format!("A private follow-up {k}"),
                None,
                format!("{k:064x}"),
            )
            .unwrap()
    };
    let first = send(77);
    let second = send(78);
    let make = |message: String| FollowUpRef {
        target: me.clone(),
        message_id: message,
    };
    let mark = make(first);
    assert!(phone.follow_ups(0).unwrap().items.is_empty());
    assert!(!phone.follow_up_status(mark.clone()).unwrap());
    assert!(phone.set_follow_up(make("ab".repeat(32)), true).is_err());
    assert!(phone.set_follow_up(make("0".repeat(64)), false).is_err());
    phone.set_follow_up(mark.clone(), true).unwrap();
    phone.set_follow_up(make(second.clone()), true).unwrap();
    phone.set_follow_up(mark.clone(), true).unwrap();
    let page = phone.follow_ups(0).unwrap();
    assert_eq!(page.items.len(), 2);
    assert_eq!(page.items[0].reference.message_id, second);
    assert_eq!(
        page.items[1].preview.as_deref(),
        Some("A private follow-up 77")
    );
    assert_eq!(
        phone
            .follow_up_target(mark.clone())
            .unwrap()
            .person
            .unwrap()
            .account_id,
        me
    );
    assert!(phone.follow_up_status(mark.clone()).unwrap());
    phone.lock().unwrap();
    let phone =
        MobileSession::open(dir.path().display().to_string(), PASSWORD.into(), None).unwrap();
    assert!(phone.follow_up_status(mark.clone()).unwrap());
    let rev = phone
        .message_window(me.clone(), None)
        .unwrap()
        .history_revision;
    phone
        .clear_local_history(me.clone(), rev, second.clone())
        .unwrap();
    assert!(phone.follow_up_target(mark.clone()).is_err());
    let missing = phone.follow_ups(0).unwrap();
    assert_eq!(missing.items.len(), 2);
    assert!(missing.items.iter().all(|item| item.preview.is_none()));
    phone.set_follow_up(mark.clone(), false).unwrap();
    assert!(phone.set_follow_up(mark, true).is_err());
    phone.set_follow_up(make(second), false).unwrap();
    assert!(phone.follow_ups(0).unwrap().items.is_empty());
    phone.lock().unwrap();
}

#[test]
fn follow_ups_bound_each_page_and_reject_an_unreadable_store() {
    let dir = tempfile::tempdir().unwrap();
    let phone = create(&dir, "Marker");
    let me = phone.identity().unwrap();
    for i in 1..=21u32 {
        let message_id = phone
            .send(
                me.account_id.clone(),
                format!("Task {i}"),
                None,
                format!("{i:064x}"),
            )
            .unwrap();
        phone
            .set_follow_up(
                FollowUpRef {
                    target: me.account_id.clone(),
                    message_id,
                },
                true,
            )
            .unwrap();
    }
    let first = phone.follow_ups(0).unwrap();
    assert_eq!(first.items.len(), 20);
    assert!(first.more);
    let end = phone.follow_ups(20).unwrap();
    assert_eq!(end.items.len(), 1);
    assert_eq!(end.items[0].preview.as_deref(), Some("Task 1"));
    assert!(!end.more);
    assert!(phone.follow_ups(u32::MAX).is_err());
    let path = phone.access(|s, _| Ok(s.follow_up_path())).unwrap();
    phone.lock().unwrap();
    let stored = std::fs::read(&path).unwrap();
    assert!(!stored.windows(5).any(|part| part == b"Task "));
    std::fs::write(&path, b"truncated").unwrap();
    let phone =
        MobileSession::open(dir.path().display().to_string(), PASSWORD.into(), None).unwrap();
    assert!(phone.follow_ups(0).is_err());
    assert!(
        phone
            .set_follow_up(end.items[0].reference.clone(), false)
            .is_err()
    );
    assert_eq!(std::fs::read(&path).unwrap(), b"truncated");
    phone.lock().unwrap();
}
