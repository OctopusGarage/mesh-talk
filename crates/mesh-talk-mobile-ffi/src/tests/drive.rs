use super::*;

impl DriveItem {
    fn key(&self) -> DriveRevision {
        DriveRevision {
            id: self.id.clone(),
            revision: self.revision,
        }
    }
}

fn page(phone: &MobileSession, parent: &str) -> PersonalDrive {
    phone
        .drive_page(parent.into(), String::new(), 0, false)
        .unwrap()
}

fn put(phone: &MobileSession, parent: &str, name: &str, bytes: &[u8]) {
    let job = phone
        .begin_drive_import(parent.into(), name.into(), Some(bytes.len() as u64))
        .unwrap();
    for chunk in bytes.chunks(256 * 1024) {
        job.write_chunk(chunk.to_vec()).unwrap();
    }
    phone.store_drive_upload(job).unwrap();
}

#[test]
fn drive_import_is_independent_of_history_and_bound_to_the_reviewed_revision() {
    let dir = tempfile::tempdir().unwrap();
    let phone = create(&dir, "One");
    let own = phone.identity().unwrap().account_id;
    phone.save_draft(own.clone(), "draft".into(), None).unwrap();
    phone
        .drive_change(DriveEdit::Folder {
            parent: String::new(),
            name: "Private".into(),
        })
        .unwrap();
    let folder = page(&phone, "").items.remove(0);
    assert!(folder.folder);
    let body = vec![37; 256 * 1024 + 7];
    put(&phone, &folder.id, "行程.md", &body);
    let view = page(&phone, &folder.id);
    assert_eq!(view.trail[0].name, "Private");
    assert_eq!(view.bytes, body.len() as u64);
    assert_eq!(view.items.len(), 1);
    let selected = phone
        .drive_page(String::new(), "行程".into(), 0, false)
        .unwrap()
        .items
        .remove(0);
    assert_eq!(selected.parent, folder.id);
    let old = selected.key();
    phone
        .drive_change(DriveEdit::Rename {
            file: old.clone(),
            name: "Plan.md".into(),
        })
        .unwrap();
    assert!(
        phone
            .drive_change(DriveEdit::Trash { file: old.clone() })
            .is_err()
    );
    assert!(phone.export_drive_item(old).is_err());
    assert!(
        phone
            .drive_change(DriveEdit::Trash { file: folder.key() })
            .is_err()
    );
    assert!(phone.history(own.clone(), 10).unwrap().is_empty());
    assert_eq!(phone.draft(own).unwrap().text, "draft");
    phone.lock().unwrap();

    let phone =
        MobileSession::open(dir.path().display().to_string(), PASSWORD.into(), None).unwrap();
    let file = page(&phone, &folder.id).items.remove(0);
    assert_eq!(file.name, "Plan.md");
    let reader = phone.export_drive_item(file.key()).unwrap();
    assert_eq!(reader.read_chunk().unwrap(), &body[..256 * 1024]);
    assert_eq!(reader.read_chunk().unwrap(), &body[256 * 1024..]);
    assert!(reader.read_chunk().unwrap().is_empty());
    phone.lock().unwrap();
    assert!(reader.read_chunk().is_err());
}

#[test]
fn drive_rejects_short_input_bad_names_cross_account_handles_and_wrong_destinations() {
    let one = tempfile::tempdir().unwrap();
    let two = tempfile::tempdir().unwrap();
    let a = create(&one, "A");
    let b = create(&two, "B");
    let own = a.identity().unwrap().account_id;
    for name in ["../unsafe", "NUL.txt", ".", "a/b", "x\\y", "file "] {
        assert!(
            a.begin_drive_import(String::new(), name.into(), None)
                .is_err()
        );
    }
    assert!(
        a.begin_drive_import(String::new(), "Huge".into(), Some(129 << 20))
            .is_err()
    );
    let job = a
        .begin_drive_import(String::new(), "Short".into(), Some(4))
        .unwrap();
    assert!(a.begin_file(own.clone(), "other".into(), false).is_err());
    job.write_chunk(b"abc".to_vec()).unwrap();
    assert!(a.store_drive_upload(job).is_err());
    let job = a
        .begin_drive_import(String::new(), "Wrong".into(), None)
        .unwrap();
    job.write_chunk(vec![1]).unwrap();
    assert!(b.store_drive_upload(job.clone()).is_err());
    assert!(a.submit_file(job).is_err());
    let chat = a.begin_file(own, "Hi".into(), false).unwrap();
    chat.write_chunk(vec![2]).unwrap();
    assert!(a.store_drive_upload(chat).is_err());
    let job = a
        .begin_drive_import(String::new(), "Cancelled".into(), Some(1))
        .unwrap();
    job.write_chunk(vec![3]).unwrap();
    job.cancel();
    assert!(a.store_drive_upload(job).is_err());
    let job = a
        .begin_drive_import(String::new(), "Overflow".into(), Some(1))
        .unwrap();
    assert!(job.write_chunk(vec![1, 2]).is_err());
    assert!(a.store_drive_upload(job).is_err());
    assert!(page(&a, "").items.is_empty());
    assert!(page(&b, "").items.is_empty());
}

#[test]
fn drive_moves_keep_trash_restore_and_purge_bound_to_the_selected_file() {
    let dir = tempfile::tempdir().unwrap();
    let phone = create(&dir, "Me");
    phone
        .drive_change(DriveEdit::Folder {
            parent: String::new(),
            name: "A".into(),
        })
        .unwrap();
    let folder = page(&phone, "").items.remove(0);
    put(&phone, "", "B", b"bytes");
    let entry = page(&phone, "")
        .items
        .into_iter()
        .find(|i| !i.folder)
        .unwrap();
    phone
        .drive_change(DriveEdit::Move {
            file: entry.key(),
            parent: folder.id.clone(),
        })
        .unwrap();
    let file = page(&phone, &folder.id).items.remove(0);
    let trash = || {
        phone
            .drive_page(String::new(), String::new(), 0, true)
            .unwrap()
            .items
            .remove(0)
    };
    phone
        .drive_change(DriveEdit::Trash { file: file.key() })
        .unwrap();
    assert!(page(&phone, &folder.id).items.is_empty());
    let removed = trash();
    assert!(phone.export_drive_item(removed.key()).is_err());
    phone
        .drive_change(DriveEdit::Restore {
            file: removed.key(),
        })
        .unwrap();
    let restored = page(&phone, &folder.id).items.remove(0);
    assert!(
        phone
            .drive_change(DriveEdit::Purge {
                file: removed.key()
            })
            .is_err()
    );
    phone
        .drive_change(DriveEdit::Trash {
            file: restored.key(),
        })
        .unwrap();
    phone
        .drive_change(DriveEdit::Purge {
            file: trash().key(),
        })
        .unwrap();
    assert_eq!(page(&phone, "").bytes, 0);
}

#[test]
fn drive_tree_and_chat_import_revalidate_before_publishing_any_entry() {
    let dir = tempfile::tempdir().unwrap();
    let phone = create(&dir, "Files");
    assert!(
        phone
            .begin_drive_folder(String::new(), "Many".into(), 256)
            .is_err()
    );
    let partial = phone
        .begin_drive_folder(String::new(), "Partial".into(), 2)
        .unwrap();
    partial
        .folder_entry(vec!["empty".into()], true, None)
        .unwrap();
    partial.finish_entry().unwrap();
    assert!(phone.store_drive_upload(partial).is_err());
    assert!(page(&phone, "").items.is_empty());

    let tree = phone
        .begin_drive_folder(String::new(), "Inbox".into(), 2)
        .unwrap();
    tree.folder_entry(vec!["empty".into()], true, None).unwrap();
    tree.finish_entry().unwrap();
    tree.folder_entry(vec!["report".into()], false, Some(3))
        .unwrap();
    tree.write_chunk(b"pdf".to_vec()).unwrap();
    tree.finish_entry().unwrap();
    phone.store_drive_upload(tree).unwrap();
    let inbox = page(&phone, "").items.remove(0);
    assert_eq!(page(&phone, &inbox.id).items.len(), 2);

    let own = phone.identity().unwrap().account_id;
    let job = phone
        .begin_file(own.clone(), "Photo.pdf".into(), false)
        .unwrap();
    job.write_chunk(b"test".to_vec()).unwrap();
    phone.submit_file(job).unwrap();
    let row = phone.history(own.clone(), 1).unwrap().remove(0);
    assert!(
        phone
            .save_attachment_to_drive("ff".repeat(16), row.id.clone())
            .is_err()
    );
    phone
        .save_attachment_to_drive(own.clone(), row.id.clone())
        .unwrap();
    let window = phone.message_window(own.clone(), None).unwrap();
    phone
        .clear_local_history(own.clone(), window.history_revision, row.id.clone())
        .unwrap();
    assert!(phone.save_attachment_to_drive(own, row.id).is_err());
    let saved = page(&phone, "")
        .items
        .into_iter()
        .find(|entry| !entry.folder)
        .unwrap();
    assert_eq!(
        phone
            .export_drive_item(saved.key())
            .unwrap()
            .read_chunk()
            .unwrap(),
        b"test"
    );
}
