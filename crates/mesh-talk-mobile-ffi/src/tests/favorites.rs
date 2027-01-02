use super::*;

#[test]
fn group_favorites_are_atomic_ordered_and_notes_follow_logical_ids() {
    let dir = tempfile::tempdir().unwrap();
    let phone = create(&dir, "Alice");
    let own = phone.identity().unwrap().account_id;
    let send = |i: u32| {
        phone
            .send(own.clone(), format!("Note {i}"), None, format!("{i:064x}"))
            .unwrap()
    };
    let first = send(1);
    let middle = send(2);
    let last = send(3);
    let save = |ids| phone.favorite_messages(own.clone(), None, ids);
    assert!(save(vec![]).is_err());
    assert!(save(vec![first.clone(); 2]).is_err());
    assert!(save(vec![first.clone(), "42".repeat(32)]).is_err());
    assert!(phone.favorites("".into(), 0).unwrap().items.is_empty());
    save(vec![last.clone(), first.clone()]).unwrap();
    save(vec![first.clone(), last.clone()]).unwrap();
    let mut page = phone.favorites("".into(), 0).unwrap();
    assert_eq!(page.items.len(), 1);
    let card = page.items.pop().unwrap();
    assert_eq!(card.messages.len(), 2);
    assert_eq!(card.messages[0].message_id, first);
    assert_eq!(card.messages[1].message_id, last);
    let edit = |key: String, text: &str| {
        phone.edit_favorite(
            card.version.clone(),
            "Weekend".into(),
            String::new(),
            [(key, text.to_owned())].into(),
        )
    };
    assert!(edit(middle, "Unrelated").is_err());
    assert!(edit(last.clone(), &"字".repeat(1001)).is_err());
    edit(last.clone(), "Pick up groceries").unwrap();
    assert!(edit(first, "Outdated").is_err());
    let saved = phone
        .favorites("Weekend".into(), 0)
        .unwrap()
        .items
        .pop()
        .unwrap();
    assert_eq!(saved.notes[&last], "Pick up groceries");
    phone.lock().unwrap();
}

#[test]
fn offline_favorites_recheck_the_source_and_reject_stale_edits_and_deletion() {
    let dir = tempfile::tempdir().unwrap();
    let phone = create(&dir, "Alice");
    let own = phone.identity().unwrap().account_id;
    let id = phone
        .send(own.clone(), "Packing list".into(), None, "05".repeat(32))
        .unwrap();
    assert!(phone.favorite_text("b1".repeat(16), id.clone()).is_err());
    assert!(phone.favorite_text(own.clone(), "ae".repeat(32)).is_err());
    phone.favorite_text(own.clone(), id.clone()).unwrap();
    phone.favorite_text(own.clone(), id).unwrap();
    let page = phone.favorites("LIST".into(), 0).unwrap();
    assert_eq!(page.items.len(), 1);
    assert!(!page.more);
    assert_eq!(page.items[0].messages[0].text, "Packing list");
    let saved = &page.items[0];
    phone
        .edit_favorite(
            saved.version.clone(),
            "Trip".into(),
            "August".into(),
            Default::default(),
        )
        .unwrap();
    assert!(
        phone
            .edit_favorite(
                saved.version.clone(),
                "Old".into(),
                "".into(),
                Default::default()
            )
            .is_err()
    );
    assert!(phone.remove_favorite(saved.version.clone()).is_err());
    phone.lock().unwrap();
    let phone =
        MobileSession::open(dir.path().to_str().unwrap().into(), PASSWORD.into(), None).unwrap();
    let item = phone
        .favorites("august".into(), 0)
        .unwrap()
        .items
        .pop()
        .unwrap();
    assert_eq!(item.title, "Trip");
    assert!(phone.favorites("x".repeat(201), 0).is_err());
    phone.remove_favorite(item.version).unwrap();
    assert!(phone.favorites(String::new(), 0).unwrap().items.is_empty());
    assert_eq!(phone.history(own, 1).unwrap().len(), 1);
    phone.lock().unwrap();
}

#[test]
fn favorite_files_outlive_local_history_and_recheck_the_exact_selection() {
    let dir = tempfile::tempdir().unwrap();
    let phone = create(&dir, "Photos");
    let own = phone.identity().unwrap().account_id;
    let bytes = attachments::sticker_png();
    let upload = phone
        .begin_file(own.clone(), "Sample.png".into(), true)
        .unwrap();
    upload.write_chunk(bytes.clone()).unwrap();
    phone.submit_file(upload).unwrap();
    let id = phone.history(own.clone(), 1).unwrap().pop().unwrap().id;
    assert!(
        phone
            .favorite_attachment("ab".repeat(16), id.clone())
            .is_err()
    );
    assert!(phone.favorite_text(own.clone(), id.clone()).is_err());
    phone.favorite_attachment(own.clone(), id.clone()).unwrap();
    let saved = phone
        .favorites("Sample".into(), 0)
        .unwrap()
        .items
        .pop()
        .unwrap();
    let line = &saved.messages[0];
    assert!(!line.unavailable && line.text.is_empty());
    let file = line.attachment.as_ref().unwrap();
    assert_eq!(file.name, "Sample.png");
    assert!(!file.forwardable);
    let mut selected = FavoriteAttachmentRef {
        query: "Sample".into(),
        offset: 0,
        version: saved.version.clone(),
        message_id: id.clone(),
    };
    assert!(
        phone
            .favorite_attachment_status(selected.clone())
            .unwrap()
            .ready
    );
    let bad = FavoriteAttachmentRef {
        message_id: "ab".repeat(32),
        ..selected.clone()
    };
    assert!(phone.export_favorite_file(bad).is_err());
    let skipped = FavoriteAttachmentRef {
        offset: 16,
        ..selected.clone()
    };
    assert!(phone.export_favorite_file(skipped).is_err());
    let rev = phone
        .message_window(own.clone(), None)
        .unwrap()
        .history_revision;
    phone
        .clear_local_history(own.clone(), rev, id.clone())
        .unwrap();
    assert!(phone.export_file(own, id).is_err());
    phone.lock().unwrap();
    let phone =
        MobileSession::open(dir.path().display().to_string(), PASSWORD.into(), None).unwrap();
    let export = phone.export_favorite_file(selected.clone()).unwrap();
    assert_eq!(export.read_chunk().unwrap(), bytes);
    assert!(matches!(
        phone.export_favorite_file(selected.clone()),
        Err(MobileError::Busy)
    ));
    drop(export);
    phone
        .edit_favorite(
            selected.version.clone(),
            "Saved".into(),
            String::new(),
            Default::default(),
        )
        .unwrap();
    assert!(phone.export_favorite_file(selected.clone()).is_err());
    selected.version = phone
        .favorites("Sample".into(), 0)
        .unwrap()
        .items
        .pop()
        .unwrap()
        .version;
    phone.remove_favorite(selected.version.clone()).unwrap();
    assert!(phone.export_favorite_file(selected).is_err());
    phone.lock().unwrap();
}
