use super::*;

// A labelled desktop v2 marker for an uninstalled pack and a 1x1 PNG.
pub(super) const SUN_STICKER: &str = "mt-sticker-v2-cGFjazpmbG93ZXI6c3VuCvCflrzvuI8K5pep5a6J.png";
pub(super) fn sticker_png() -> Vec<u8> {
    hex::decode("89504e470d0a1a0a0000000d49484452000000010000000108060000001f15c4890000000d49444154789c63f8cfc0f01f00050001ff89993d1d0000000049454e44ae426082").unwrap()
}

#[test]
fn sticker_playback_returns_only_composited_frames_for_a_complete_image() {
    let apng = hex::decode("89504e470d0a1a0a0000000d494844520000000200000002080600000072b60d2400000009704859730000000100000001004f25c4d6000000086163544c0000000200000001848aa3e60000001a6663544c0000000000000002000000020000000000000000000100050000e3089b3d0000001149444154789c63f8cfc0f01f8419600c0047ca07f967596eb70000001a6663544c0000000100000002000000020000000000000000000100050000787b71e9000000146664415400000002789c636060f8ff1f82a10c003fd207f9d600c14d0000000049454e44ae426082").unwrap();
    let frames = crate::sticker_animation(apng.clone()).unwrap();
    assert_eq!(frames.len(), 2);
    assert_eq!(frames[0].delay_ms, 200);
    assert_eq!(frames[1].width, 2);
    assert_eq!(frames[1].height, 2);
    assert_eq!(&frames[1].rgba[..4], &[0, 0, 255, 255]);
    assert!(crate::sticker_animation(sticker_png()).unwrap().is_empty());
    assert!(crate::sticker_animation(apng[..apng.len() - 28].to_vec()).is_err());
}

#[test]
fn sticker_cards_use_compatible_labels_and_only_verified_media() {
    let dir = tempfile::tempdir().unwrap();
    let phone = create(&dir, "Phone");
    let own = phone.identity().unwrap().account_id;
    let bytes = sticker_png();
    let phone_name = SUN_STICKER;
    let pack_name = "mt-sticker-v2-cGFjazpza3k6c3RhcgrirZAKTW9ybmluZy9zdGFy.png";
    let legacy = "mt-sticker-v1-cGFjazpza3k6c3RhcgrirZA.png";
    phone
        .save_draft(own.clone(), "still editing".into(), None)
        .unwrap();
    let send = |name: &str, image: &[u8]| {
        let upload = phone.begin_file(own.clone(), name.into(), true).unwrap();
        upload.write_chunk(image.to_vec()).unwrap();
        phone.submit_file(upload)
    };
    assert!(
        phone
            .begin_file(own.clone(), phone_name.into(), false)
            .is_err()
    );
    assert!(
        phone
            .begin_file(own.clone(), "mt-sticker-v1-../../a.png".into(), true)
            .is_err()
    );
    assert!(
        phone
            .begin_protected_image(
                own.clone(),
                phone_name.into(),
                crate::chat::Protection::Authenticate
            )
            .is_err()
    );
    let large = phone
        .begin_file(own.clone(), phone_name.into(), true)
        .unwrap();
    for _ in 0..12 {
        large.write_chunk(vec![1; 256 * 1024]).unwrap();
    }
    assert!(large.write_chunk(vec![1]).is_err());
    assert!(phone.submit_file(large).is_err());
    assert!(send(phone_name, b"not a sticker").is_err());
    assert!(phone.history(own.clone(), 1).unwrap().is_empty());
    for (name, fallback, label, suggested) in [
        (phone_name, "🖼️", Some("早安"), "早安.png"),
        (pack_name, "⭐", Some("Morning/star"), "Morning_star.png"),
        (legacy, "⭐", None, "sticker.png"),
    ] {
        send(name, &bytes).unwrap();
        let row = phone.history(own.clone(), 1).unwrap().pop().unwrap();
        assert!(row.text.is_empty() && row.unavailable);
        let card = row.attachment.unwrap();
        let sticker = card.sticker.unwrap();
        assert_eq!(sticker.fallback, fallback);
        assert_eq!(sticker.label.as_deref(), label);
        assert_eq!(card.name, suggested);
        assert!(card.media && card.encrypted);
        let matches = phone.find_messages(own.clone(), fallback.into()).unwrap();
        assert_eq!(matches.ids.first(), Some(&row.id));
        if let Some(label) = label {
            let query = format!(" {} {fallback} ", label.to_uppercase());
            assert_eq!(
                phone.find_messages(own.clone(), query).unwrap().ids,
                std::slice::from_ref(&row.id)
            );
        }
        assert_eq!(
            phone
                .attachment_preview(own.clone(), row.id.clone())
                .unwrap(),
            bytes
        );
        assert!(
            phone
                .copy_messages(own.clone(), None, vec![row.id])
                .is_err()
        );
    }
    assert_eq!(phone.draft(own.clone()).unwrap().text, "still editing");
    let card = phone.history(own.clone(), 1).unwrap().pop().unwrap();
    let find = |query: &str| phone.find_messages(own.clone(), query.into()).unwrap().ids;
    assert_eq!(find("⭐").len(), 2);
    assert_eq!(find("MoRNI").len(), 1);
    for hidden in ["mt-sticker", ".png", "pack:sky", "still editing"] {
        assert!(find(hidden).is_empty());
    }
    let page = phone.message_window(own.clone(), None).unwrap();
    phone
        .clear_local_history(own.clone(), page.history_revision, card.id.clone())
        .unwrap();
    assert!(find("早安").is_empty());
    assert!(find("⭐").is_empty());
    assert!(phone.attachment_preview(own.clone(), card.id).is_err());
    phone.lock().unwrap();
}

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

#[test]
fn folder_upload_preserves_the_desktop_archive_and_rejects_incomplete_trees() {
    let dir = tempfile::tempdir().unwrap();
    let phone = create(&dir, "Folder");
    let own = phone.identity().unwrap().account_id;
    let begin = |count| phone.begin_folder(own.clone(), "Field trip".into(), count);
    assert!(begin(513).is_err());
    assert!(
        phone
            .begin_folder(own.clone(), "../escape".into(), 1)
            .is_err()
    );
    for components in [
        vec!["..", "escape"],
        vec!["a/b"],
        vec!["/abs"],
        vec!["bad\\name"],
        vec!["."],
        vec!["a"; 17],
    ] {
        let transfer = begin(1).unwrap();
        let path = components.into_iter().map(String::from).collect();
        assert!(transfer.folder_entry(path, false, None).is_err());
        assert!(phone.submit_file(transfer).is_err());
    }
    let partial = begin(2).unwrap();
    partial
        .folder_entry(vec!["missing".into()], false, Some(8))
        .unwrap();
    partial.write_chunk(vec![1, 2, 3]).unwrap();
    assert!(partial.finish_entry().is_err());
    assert!(phone.submit_file(partial).is_err());

    let duplicate = begin(2).unwrap();
    duplicate
        .folder_entry(vec!["one".into()], false, Some(0))
        .unwrap();
    duplicate.finish_entry().unwrap();
    assert!(
        duplicate
            .folder_entry(vec!["one".into()], false, None)
            .is_err()
    );
    assert!(phone.submit_file(duplicate).is_err());
    let partial = begin(2).unwrap();
    partial
        .folder_entry(vec!["folder".into()], true, None)
        .unwrap();
    partial.finish_entry().unwrap();
    assert!(phone.submit_file(partial).is_err());
    assert!(phone.history(own.clone(), 8).unwrap().is_empty());

    let upload = begin(4).unwrap();
    upload
        .folder_entry(vec!["photos".into()], true, None)
        .unwrap();
    upload.finish_entry().unwrap();
    upload
        .folder_entry(vec!["photos".into(), "notes.txt".into()], false, None)
        .unwrap();
    upload.write_chunk(b"field report".to_vec()).unwrap();
    upload.finish_entry().unwrap();
    upload
        .folder_entry(vec!["empty.txt".into()], false, Some(0))
        .unwrap();
    upload.finish_entry().unwrap();
    upload
        .folder_entry(vec!["unused".into()], true, None)
        .unwrap();
    upload.finish_entry().unwrap();
    phone.submit_file(upload).unwrap();
    let row = phone.history(own.clone(), 2).unwrap().pop().unwrap();
    let card = row.attachment.unwrap();
    assert_eq!(card.mime, "application/x-mesh-talk-directory-tar");
    assert_eq!(card.name, "Field trip.tar");
    assert!(card.encrypted && !card.media);
    let file = phone.export_file(own.clone(), row.id).unwrap();
    let archive = file.read_chunk().unwrap();
    assert!(file.read_chunk().unwrap().is_empty());
    assert_eq!(archive.len() as u64, card.size);
    for expected in ["photos/notes.txt", "field report", "empty.txt", "unused"] {
        assert!(
            archive
                .windows(expected.len())
                .any(|part| part == expected.as_bytes())
        );
    }
    drop(file);
    let empty = phone.begin_folder(own.clone(), "Blank".into(), 0).unwrap();
    phone.submit_file(empty).unwrap();
    let empty = phone
        .history(own.clone(), 4)
        .unwrap()
        .into_iter()
        .find(|row| {
            row.attachment
                .as_ref()
                .is_some_and(|file| file.name == "Blank.tar")
        })
        .unwrap();
    assert!(empty.attachment.unwrap().encrypted);
    let revoked = begin(1).unwrap();
    revoked
        .folder_entry(vec!["partial".into()], false, None)
        .unwrap();
    phone.lock().unwrap();
    assert!(revoked.write_chunk(vec![1]).is_err());
    assert!(revoked.finish_entry().is_err());
}

#[test]
fn transfer_pages_keep_exact_boundaries_and_exclude_protected_material() {
    let dir = tempfile::tempdir().unwrap();
    let phone = create(&dir, "Transfers");
    let own = phone.identity().unwrap().account_id;
    phone
        .save_draft(own.clone(), "Unsent".into(), None)
        .unwrap();
    for n in 0..11 {
        let upload = phone
            .begin_file(own.clone(), format!("entry-{n}.bin"), false)
            .unwrap();
        upload.write_chunk(vec![n; 16]).unwrap();
        phone.submit_file(upload).unwrap();
    }
    let photo = phone
        .begin_protected_image(
            own.clone(),
            "secret.png".into(),
            crate::chat::Protection::Authenticate,
        )
        .unwrap();
    photo.write_chunk(sticker_png()).unwrap();
    phone.submit_file(photo).unwrap();
    assert!(
        phone
            .transfer_page(own.clone(), None)
            .unwrap()
            .refresh_after_ms
            .is_none()
    );
    phone.set_history_retention(0, 86400).unwrap();
    let first = phone.transfer_page(own.clone(), None).unwrap();
    assert!(
        first
            .refresh_after_ms
            .is_some_and(|n| n > 0 && n <= 86400000)
    );
    assert_eq!(first.items.len(), 8);
    let anchor = first.before.unwrap();
    assert_eq!(anchor, first.items.last().unwrap().id);
    let second = phone.transfer_page(own.clone(), Some(anchor)).unwrap();
    assert_eq!(second.items.len(), 3);
    assert!(second.before.is_none());
    let expected: std::collections::BTreeSet<_> =
        (0..11).map(|n| format!("entry-{n}.bin")).collect();
    let mut seen = std::collections::BTreeSet::new();
    for row in first.items.into_iter().chain(second.items) {
        assert!(row.mine && row.delivery.is_none() && row.status.unwrap().ready);
        assert!(seen.insert(row.card.name));
    }
    assert_eq!(seen, expected);
    assert!(
        phone
            .transfer_page(own.clone(), Some("ee".repeat(32)))
            .is_err()
    );
    assert_eq!(phone.draft(own.clone()).unwrap().text, "Unsent");
    phone.lock().unwrap();
    assert!(phone.transfer_page(own, None).is_err());
}

#[test]
fn verified_ranges_do_not_move_exports_or_outlive_the_phone() {
    let root = tempfile::tempdir().unwrap();
    let phone = create(&root, "Reader");
    let own = phone.identity().unwrap().account_id;
    let input = phone
        .begin_file(own.clone(), "clip.mp4".into(), false)
        .unwrap();
    assert!(input.read_range(0, 4).is_err());
    let block = vec![41; 256 * 1024];
    input.write_chunk(block.clone()).unwrap();
    input.write_chunk(vec![31, 32, 33]).unwrap();
    phone.submit_file(input).unwrap();
    let row = phone.history(own.clone(), 1).unwrap().pop().unwrap();
    assert_eq!(row.attachment.unwrap().mime, "video/mp4");
    let stream = phone.export_file(own, row.id).unwrap();
    let boundary = block.len() as u64;
    assert!(stream.read_range(0, 0).is_err());
    assert!(stream.read_range(0, 256 * 1024 + 1).is_err());
    assert!(stream.read_range(u64::MAX, 1).is_err());
    assert_eq!(
        stream.read_range(boundary - 1, 6).unwrap(),
        [41, 31, 32, 33]
    );
    assert!(stream.read_range(boundary + 3, 4).unwrap().is_empty());
    assert_eq!(stream.read_chunk().unwrap(), block);
    assert_eq!(stream.read_range(0, 2).unwrap(), [41; 2]);
    assert_eq!(stream.read_chunk().unwrap(), [31, 32, 33]);
    phone.lock().unwrap();
    assert!(stream.read_range(0, 1).is_err());
}
