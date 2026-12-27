use super::*;

#[test]
fn merged_text_is_one_independent_record_with_exact_paged_snapshot_and_mode() {
    let dir = tempfile::tempdir().unwrap();
    let phone = create(&dir, "Alice");
    let own = phone.identity().unwrap().account_id;
    let ids: Vec<_> = (1..=12)
        .map(|i| {
            phone
                .send(own.clone(), format!("Line {i}"), None, format!("{i:064x}"))
                .unwrap()
        })
        .collect();
    let request = ForwardSelection {
        operation_id: phone.forward_operation_id("cd".repeat(32)).unwrap(),
        source: own.clone(),
        anchor: Some(ids[0].clone()),
        message_ids: ids.iter().rev().cloned().collect(),
        destination: own.clone(),
        merged: true,
    };
    for _ in 0..2 {
        assert_eq!(phone.forward_text(request.clone()).unwrap().accepted, 1);
    }
    let mut changed = request.clone();
    changed.merged = false;
    assert!(matches!(
        phone.forward_text(changed),
        Err(MobileError::Conflict)
    ));
    let mut history = phone.history(own.clone(), 20).unwrap();
    assert_eq!(history.len(), 13);
    let card = history.pop().unwrap();
    assert_eq!(card.forwarded_count, 12);
    assert!(card.text.is_empty());
    let mut nested = request;
    nested.operation_id = phone.forward_operation_id("fe".repeat(32)).unwrap();
    nested.message_ids = vec![card.id.clone()];
    assert!(phone.forward_text(nested).is_err());
    phone.recall_text(own.clone(), ids[0].clone()).unwrap();
    let read = |offset| phone.forwarded_record(own.clone(), card.id.clone(), offset);
    let first = read(0).unwrap();
    assert_eq!(first.total, 12);
    assert_eq!(first.lines.len(), 10);
    assert_eq!(first.lines[0].text.as_deref(), Some("Line 1"));
    assert_eq!(read(10).unwrap().lines[1].text.as_deref(), Some("Line 12"));
    assert!(read(12).is_err());
    assert!(
        phone
            .forwarded_record("0a".repeat(16), card.id.clone(), 0)
            .is_err()
    );
    assert!(
        phone
            .forwarded_record(own.clone(), ids[1].clone(), 0)
            .is_err()
    );
    phone.lock().unwrap();
    assert!(matches!(read(0), Err(MobileError::Locked)));
}

#[test]
fn forward_text_retries_by_operation_across_restart_without_taking_the_draft() {
    let dir = tempfile::tempdir().unwrap();
    let phone = create(&dir, "Alice");
    let own = phone.identity().unwrap().account_id;
    let mut ids = Vec::new();
    for i in 1..=2 {
        ids.push(
            phone
                .send(own.clone(), format!("Note {i}"), None, format!("{i:064x}"))
                .unwrap(),
        );
    }
    phone
        .save_draft(own.clone(), "Do not submit".into(), Some(ids[0].clone()))
        .unwrap();
    let request = ForwardSelection {
        operation_id: phone.forward_operation_id("ab".repeat(32)).unwrap(),
        merged: false,
        source: own.clone(),
        anchor: Some(ids[0].clone()),
        message_ids: ids.iter().rev().cloned().collect(),
        destination: own.clone(),
    };
    let outcome = phone.forward_text(request.clone()).unwrap();
    assert_eq!(
        (outcome.accepted, outcome.pending, outcome.failed),
        (2, 0, 0)
    );
    phone.lock().unwrap();
    assert!(matches!(
        phone.forward_text(request.clone()),
        Err(MobileError::Locked)
    ));
    let phone =
        MobileSession::open(dir.path().to_str().unwrap().into(), PASSWORD.into(), None).unwrap();
    assert_eq!(phone.forward_text(request.clone()).unwrap().accepted, 2);
    let mut changed = request.clone();
    changed.message_ids.pop();
    assert!(matches!(
        phone.forward_text(changed),
        Err(MobileError::Conflict)
    ));
    let page = phone.history(own.clone(), 20).unwrap();
    assert_eq!(
        page.iter().map(|m| m.text.as_str()).collect::<Vec<_>>(),
        ["Note 1", "Note 2", "Note 1", "Note 2"]
    );
    assert_ne!(page[0].id, page[2].id);
    assert_ne!(page[1].id, page[3].id);
    let draft = phone.draft(own.clone()).unwrap();
    assert_eq!(draft.text, "Do not submit");
    assert_eq!(draft.reply_to.as_ref(), Some(&ids[0]));
    phone.recall_text(own.clone(), ids[0].clone()).unwrap();
    let mut stale = request;
    stale.operation_id = phone.forward_operation_id("cd".repeat(32)).unwrap();
    assert!(phone.forward_text(stale).is_err());
    let page = phone.history(own, 20).unwrap();
    assert_eq!(page.len(), 4);
    assert!(page[0].recalled);
    assert_eq!(page[2].text, "Note 1");
    phone.lock().unwrap();
}

#[test]
fn forwarding_rejects_foreign_operations_missing_rows_and_draft_only_destinations() {
    let dir = tempfile::tempdir().unwrap();
    let other_dir = tempfile::tempdir().unwrap();
    let phone = create(&dir, "Alice");
    let other = create(&other_dir, "Bob");
    let own = phone.identity().unwrap().account_id;
    let id = phone
        .send(own.clone(), "Notes".into(), None, "11".repeat(32))
        .unwrap();
    let target = other.identity().unwrap().account_id;
    phone
        .save_draft(target.clone(), "draft".into(), None)
        .unwrap();
    let mut request = ForwardSelection {
        operation_id: other.forward_operation_id("12".repeat(32)).unwrap(),
        merged: false,
        source: own.clone(),
        anchor: None,
        message_ids: vec![id.clone()],
        destination: own.clone(),
    };
    assert!(phone.forward_text(request.clone()).is_err());
    assert!(phone.forward_operation_id("bad".into()).is_err());
    request.operation_id = phone.forward_operation_id("21".repeat(32)).unwrap();
    request.destination = target.clone();
    assert!(phone.forward_text(request.clone()).is_err());
    request.destination = "ab".repeat(32);
    assert!(phone.forward_text(request.clone()).is_err());
    request.destination = own.clone();
    for ids in [
        vec![],
        vec![id.clone(); 2],
        vec![id.clone(), "ff".repeat(32)],
        vec![id.clone(); 50],
    ] {
        request.message_ids = ids;
        assert!(phone.forward_text(request.clone()).is_err());
    }
    assert_eq!(phone.history(own, 10).unwrap().len(), 1);
    assert!(phone.history(target.clone(), 10).unwrap().is_empty());
    assert_eq!(phone.draft(target).unwrap().text, "draft");
    phone.lock().unwrap();
    other.lock().unwrap();
}
