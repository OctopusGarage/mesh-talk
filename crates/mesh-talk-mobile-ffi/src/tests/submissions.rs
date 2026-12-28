use super::*;

fn reopen(dir: &tempfile::TempDir) -> Arc<MobileSession> {
    MobileSession::open(dir.path().to_str().unwrap().into(), PASSWORD.into(), None).unwrap()
}

#[test]
fn an_unreadable_timer_file_cannot_turn_expiry_off_or_break_notes() {
    let dir = tempfile::tempdir().unwrap();
    let phone = create(&dir, "Alice");
    let me = phone.identity().unwrap();
    let path = phone
        .access(|s, _| {
            Ok(s.profile.directory.join(format!(
                "text-timers-{}-{}.log",
                me.account_id, me.device_id
            )))
        })
        .unwrap();
    let peer = "aa".repeat(16);
    assert_eq!(phone.text_expiry(peer.clone()).unwrap(), None);
    assert!(!path.exists());
    phone.lock().unwrap();
    std::fs::write(&path, b"truncated").unwrap();
    let phone = reopen(&dir);
    assert!(phone.text_expiry(peer).is_err());
    phone
        .send(me.account_id, "notes".into(), None, "a2".repeat(32))
        .unwrap();
    assert_eq!(std::fs::read(path).unwrap(), b"truncated");
    phone.lock().unwrap();
}

#[test]
fn pending_text_survives_a_replacement_draft_and_retries_only_its_own_body() {
    let dir = tempfile::tempdir().unwrap();
    let phone = create(&dir, "Alice");
    let own = phone.identity().unwrap().account_id;
    let request = "42".repeat(32);
    // Recreate death between preparing the action and Core's acceptance.
    phone
        .access(|s, _| s.prepare_text(&own, "first", None, &request, None))
        .unwrap();
    phone
        .save_draft(own.clone(), "second".into(), None)
        .unwrap();
    phone.lock().unwrap();
    let phone = reopen(&dir);
    let pending = phone.pending_send(own.clone()).unwrap().unwrap();
    assert_eq!(pending.text, "first");
    assert_eq!(pending.request_id, request);
    assert!(!pending.needs_review);
    assert_eq!(phone.draft(own.clone()).unwrap().text, "second");
    assert_eq!(
        phone.send(own.clone(), "changed".into(), None, request.clone()),
        Err(MobileError::Conflict)
    );
    assert_eq!(
        phone.send(own.clone(), "first".into(), None, "ff".repeat(32)),
        Err(MobileError::Conflict)
    );
    assert!(phone.discard_send(own.clone(), "ff".repeat(32)).is_err());
    let accepted = phone
        .send(own.clone(), "first".into(), None, request.clone())
        .unwrap();
    assert_eq!(
        phone
            .send(own.clone(), "first".into(), None, request)
            .unwrap(),
        accepted
    );
    assert!(phone.pending_send(own.clone()).unwrap().is_none());
    assert_eq!(phone.history(own.clone(), 10).unwrap().len(), 1);
    assert_eq!(phone.draft(own).unwrap().text, "second");
    phone.lock().unwrap();
}

#[test]
fn discarding_one_pending_text_never_clears_a_later_draft_even_with_identical_text() {
    let dir = tempfile::tempdir().unwrap();
    let phone = create(&dir, "Bob");
    let own = phone.identity().unwrap().account_id;
    let request = "09".repeat(32);
    phone
        .access(|s, _| s.prepare_text(&own, "body", None, &request, None))
        .unwrap();
    phone.save_draft(own.clone(), "body".into(), None).unwrap();
    phone.discard_send(own.clone(), request).unwrap();
    phone.lock().unwrap();
    let phone = reopen(&dir);
    assert!(phone.pending_send(own.clone()).unwrap().is_none());
    let next = phone.draft(own).unwrap();
    assert_eq!(next.text, "body");
    assert_eq!(next.pending_request, None);
    phone.lock().unwrap();
}
