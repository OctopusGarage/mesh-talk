use super::*;

fn reopen(dir: &tempfile::TempDir) -> Arc<MobileSession> {
    MobileSession::open(dir.path().to_str().unwrap().into(), PASSWORD.into(), None).unwrap()
}

#[test]
fn protected_composer_retains_mode_and_receipt_on_a_failed_send() {
    use crate::chat::Protection;
    let dir = tempfile::tempdir().unwrap();
    let phone = create(&dir, "Notes");
    let own = phone.identity().unwrap().account_id;
    let text = "private draft".to_owned();
    let request = "ab".repeat(32);
    let mode = Protection::Authenticate;
    phone
        .save_composer(own.clone(), text.clone(), None, Some(mode))
        .unwrap();
    phone.lock().unwrap();
    let phone = reopen(&dir);
    let draft = phone.draft(own.clone()).unwrap();
    assert_eq!(draft.text, text);
    assert_eq!(draft.protection, Some(mode));
    let attempt = |protection, parent| {
        phone.send_protected(
            own.clone(),
            text.clone(),
            parent,
            request.clone(),
            None,
            protection,
        )
    };
    // The missing reply is refused by Core after staging. There is only
    // one retry owner, the protected draft. No ordinary pending bubble.
    assert!(attempt(mode, Some("ee".repeat(32))).is_err());
    assert!(phone.pending_send(own.clone()).unwrap().is_none());
    let failed = phone.draft(own.clone()).unwrap();
    assert_eq!(failed.text, text);
    assert_eq!(failed.protection, Some(mode));
    assert_eq!(failed.pending_request.as_ref(), Some(&request));
    assert!(attempt(Protection::Click, None).is_err());
    phone
        .save_composer(own.clone(), text.clone(), None, Some(mode))
        .unwrap();
    let next = "ad".repeat(32);
    let submit = |protection| {
        phone.send_protected(
            own.clone(),
            text.clone(),
            None,
            next.clone(),
            None,
            protection,
        )
    };
    let id = submit(mode).unwrap();
    assert!(phone.draft(own.clone()).unwrap().text.is_empty());
    phone
        .save_composer(own.clone(), "later".into(), None, Some(Protection::Click))
        .unwrap();
    assert_eq!(submit(mode).unwrap(), id);
    assert!(submit(Protection::Click).is_err());
    assert!(phone.send(own.clone(), text.clone(), None, next).is_err());
    let later = phone.draft(own.clone()).unwrap();
    assert_eq!(later.text, "later");
    assert_eq!(later.protection, Some(Protection::Click));
    let rows = phone.history(own.clone(), 4).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].protection, Some(mode));
    assert!(rows[0].text.is_empty());
    assert_eq!(
        phone
            .reveal_message(own, id, Some(PASSWORD.into()))
            .unwrap()
            .body,
        text.as_bytes()
    );
    phone.lock().unwrap();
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
