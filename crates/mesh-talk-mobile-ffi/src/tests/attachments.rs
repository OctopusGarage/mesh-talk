use super::*;

#[test]
fn protected_image_staging_freezes_policy_and_never_falls_back_to_ordinary_media() {
    use crate::chat::Protection;
    let dir = tempfile::tempdir().unwrap();
    let phone = create(&dir, "Phone");
    let own = phone.identity().unwrap().account_id;
    let mode = Protection::Authenticate;
    let upload = |name: &str| {
        phone
            .begin_protected_image(own.clone(), name.into(), mode)
            .unwrap()
    };
    phone
        .save_draft(own.clone(), "unsent".into(), None)
        .unwrap();
    let invalid = upload("wrong.png");
    invalid.write_chunk(b"not an image".to_vec()).unwrap();
    assert!(phone.submit_file(invalid).is_err());
    assert!(phone.history(own.clone(), 4).unwrap().is_empty());

    let limit = upload("large.png");
    for _ in 0..64 {
        limit.write_chunk(vec![3; 256 * 1024]).unwrap();
    }
    assert!(limit.write_chunk(vec![5]).is_err());
    assert!(phone.submit_file(limit).is_err());
    assert!(phone.history(own.clone(), 4).unwrap().is_empty());

    let upload = upload("photo.png");
    let bytes = b"\x89PNG\r\n\x1a\nlocal photo";
    upload.write_chunk(bytes.to_vec()).unwrap();
    phone.submit_file(upload).unwrap();
    let row = phone.history(own.clone(), 1).unwrap().pop().unwrap();
    assert!(row.text.is_empty() && row.unavailable && row.attachment.is_none());
    assert_eq!(row.protection, Some(mode));
    assert!(phone.export_file(own.clone(), row.id.clone()).is_err());
    assert!(
        phone
            .reveal_message(own.clone(), row.id.clone(), None)
            .is_err()
    );
    let hidden = phone
        .reveal_message(own.clone(), row.id, Some(PASSWORD.into()))
        .unwrap();
    assert!(hidden.image);
    assert_eq!(hidden.body, bytes);
    let viewed = phone.message_window(own.clone(), None).unwrap();
    let id = viewed.messages[0].id.clone();
    phone
        .clear_local_history(own.clone(), viewed.history_revision, id.clone())
        .unwrap();
    assert!(
        phone
            .message_window(own.clone(), None)
            .unwrap()
            .messages
            .is_empty()
    );
    assert!(matches!(
        phone.reveal_message(own.clone(), id, Some(PASSWORD.into())),
        Err(MobileError::Unavailable)
    ));
    assert_eq!(phone.draft(own).unwrap().text, "unsent");
    phone.lock().unwrap();
}

#[test]
fn encrypted_voice_media_keeps_the_exact_card_and_the_unsubmitted_text() {
    let dir = tempfile::tempdir().unwrap();
    let phone = create(&dir, "Phone");
    let own = phone.identity().unwrap().account_id;
    phone
        .save_draft(own.clone(), "not the caption".into(), None)
        .unwrap();
    let name = "voice-note-4s.m4a";
    let upload = phone.begin_file(own.clone(), name.into(), true).unwrap();
    let bytes = b"0000ftypM4A synthetic media";
    upload.write_chunk(bytes.to_vec()).unwrap();
    phone.submit_file(upload).unwrap();
    let message = phone.history(own.clone(), 1).unwrap().pop().unwrap();
    let card = message.attachment.unwrap();
    assert_eq!(card.name, name);
    assert_eq!(card.mime, "audio/mp4");
    assert!(card.media && card.encrypted && !card.forwardable);
    let read = phone.export_file(own.clone(), message.id).unwrap();
    assert_eq!(read.read_chunk().unwrap(), bytes);
    assert!(read.read_chunk().unwrap().is_empty());
    assert_eq!(phone.draft(own).unwrap().text, "not the caption");
}

#[test]
fn personal_file_survives_offline_restart_and_cancelled_export_without_spending_a_draft() {
    let dir = tempfile::tempdir().unwrap();
    let phone = create(&dir, "Phone");
    let own = phone.identity().unwrap().account_id;
    phone
        .save_draft(own.clone(), "Still writing".into(), None)
        .unwrap();
    assert!(
        phone
            .begin_file(own.clone(), "../unsafe".into(), false)
            .is_err()
    );
    let upload = phone
        .begin_file(own.clone(), "Notes.pdf".into(), false)
        .unwrap();
    assert!(matches!(
        phone.begin_file(own.clone(), "Second.pdf".into(), false),
        Err(MobileError::Busy)
    ));
    let bytes = vec![42u8; 256 * 1024];
    upload.write_chunk(bytes.clone()).unwrap();
    upload.write_chunk(b"tail".to_vec()).unwrap();
    phone.submit_file(upload.clone()).unwrap();
    assert!(phone.submit_file(upload.clone()).is_err());
    drop(upload);
    let rows = phone.history(own.clone(), 10).unwrap();
    assert_eq!(rows.len(), 1);
    let card = rows[0].attachment.as_ref().unwrap();
    assert_eq!(card.name, "Notes.pdf");
    assert_eq!(card.size, bytes.len() as u64 + 4);
    assert!(card.encrypted && !card.media);
    let id = rows[0].id.clone();
    assert!(phone.export_file("ab".repeat(16), id.clone()).is_err());
    let interrupted = phone.export_file(own.clone(), id.clone()).unwrap();
    assert_eq!(interrupted.read_chunk().unwrap(), bytes);
    interrupted.cancel();
    assert!(interrupted.read_chunk().is_err());
    drop(interrupted);
    phone.lock().unwrap();
    let reopened =
        MobileSession::open(dir.path().display().to_string(), PASSWORD.into(), None).unwrap();
    let snapshot = reopened.attachment_status(own.clone(), id.clone()).unwrap();
    assert!(snapshot.ready);
    let export = reopened.export_file(own.clone(), id).unwrap();
    assert_eq!(export.read_chunk().unwrap(), bytes);
    assert_eq!(export.read_chunk().unwrap(), b"tail");
    assert!(export.read_chunk().unwrap().is_empty());
    assert_eq!(reopened.draft(own).unwrap().text, "Still writing");
    reopened.lock().unwrap();
    assert!(export.read_chunk().is_err());
}

#[test]
fn file_admission_rejects_cancel_replacement_and_unknown_recipients() {
    let dir = tempfile::tempdir().unwrap();
    let phone = create(&dir, "A");
    let own = phone.identity().unwrap().account_id;
    assert!(
        phone
            .begin_file("01".repeat(16), "no.txt".into(), false)
            .is_err()
    );
    let upload = phone
        .begin_file(own.clone(), "a.txt".into(), false)
        .unwrap();
    upload.write_chunk(vec![1]).unwrap();
    assert!(upload.write_chunk(vec![0; 256 * 1024 + 1]).is_err());
    assert!(phone.submit_file(upload.clone()).is_err());
    upload.cancel();
    assert!(upload.write_chunk(vec![1]).is_err());
    assert!(phone.submit_file(upload.clone()).is_err());
    drop(upload);
    let stale = phone
        .begin_file(own.clone(), "b.txt".into(), false)
        .unwrap();
    stale.write_chunk(vec![2]).unwrap();
    phone.lock().unwrap();
    assert!(stale.write_chunk(vec![3]).is_err());
    let fresh =
        MobileSession::open(dir.path().display().to_string(), PASSWORD.into(), None).unwrap();
    assert!(fresh.submit_file(stale).is_err());
    assert!(fresh.history(own, 8).unwrap().is_empty());
    fresh.lock().unwrap();
}
