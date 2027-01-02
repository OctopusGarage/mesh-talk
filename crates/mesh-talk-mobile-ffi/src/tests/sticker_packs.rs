use super::*;
use mesh_talk_core::node::AccountDocumentKey;

pub(super) fn market(id: &str) -> Vec<u8> {
    std::fs::read(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join(format!("../../site/market/packs/{id}.zip")),
    )
    .unwrap()
}

pub(super) fn checked(phone: &MobileSession, bytes: Vec<u8>) -> Arc<MobileStickerPack> {
    let pack = phone.review_sticker_pack(bytes).unwrap();
    for index in 0..pack.details().count {
        pack.check_member(index).unwrap();
    }
    pack
}

#[test]
fn desktop_pack_is_reviewed_installed_and_sent_without_a_publisher() {
    let dir = tempfile::tempdir().unwrap();
    let phone = create(&dir, "Cats");
    let own = phone.identity().unwrap().account_id;
    let bytes = market("cats");
    let pack = phone.review_sticker_pack(bytes.clone()).unwrap();
    let info = pack.details();
    assert_eq!(info.id, "cats");
    assert_eq!(info.name, "Cat Stickers");
    assert_eq!(info.version, "1.0.0");
    assert_eq!(info.count, 45);
    assert!(!info.replaces);
    assert!(phone.sticker_pack_ids().unwrap().is_empty());
    assert!(phone.install_sticker_pack(pack.clone()).is_err());
    assert!(pack.check_member(99).is_err());
    for index in 0..info.count {
        pack.check_member(index).unwrap();
    }
    phone.install_sticker_pack(pack.clone()).unwrap();
    assert!(phone.install_sticker_pack(pack).is_err());
    let key = AccountDocumentKey::CustomizationPack {
        pack_id: "cats".into(),
    };
    phone
        .access(|s, _| {
            assert_eq!(
                s.node.account_document(&key).unwrap().unwrap().payload(),
                bytes
            );
            Ok(())
        })
        .unwrap();
    phone.lock().unwrap();
    let phone =
        MobileSession::open(dir.path().display().to_string(), PASSWORD.into(), None).unwrap();
    assert_eq!(phone.sticker_pack_ids().unwrap(), ["cats"]);
    assert!(phone.saved_stickers(0).unwrap().items.is_empty());
    let current = phone.open_sticker_pack("cats".into()).unwrap();
    assert!(phone.pack_sticker(current.clone(), 45).is_err());
    let art = phone.pack_sticker(current.clone(), 0).unwrap();
    assert_eq!(art.card.label.as_deref(), Some("Cool cat"));
    assert_eq!(art.card.fallback, "😎");
    let tx = phone
        .begin_pack_sticker(own.clone(), current.clone(), 0)
        .unwrap();
    assert!(tx.write_chunk(vec![1]).is_err());
    assert!(phone.submit_file(tx).is_err());
    let tx = phone
        .begin_pack_sticker(own.clone(), current.clone(), 0)
        .unwrap();
    phone.submit_file(tx).unwrap();
    let row = phone.history(own.clone(), 1).unwrap().remove(0);
    let saved = phone
        .save_chat_sticker(own.clone(), row.id.clone())
        .unwrap();
    let tx = phone
        .begin_pack_sticker(own.clone(), current.clone(), 1)
        .unwrap();
    let update = checked(&phone, bytes.clone());
    assert!(update.details().replaces);
    phone.remove_sticker_pack(current.clone()).unwrap();
    assert!(phone.install_sticker_pack(update).is_err());
    assert!(phone.submit_file(tx).is_err());
    assert!(phone.pack_sticker(current.clone(), 0).is_err());
    assert_eq!(phone.attachment_preview(own, row.id).unwrap(), art.bytes);
    assert_eq!(phone.saved_sticker(saved).unwrap().bytes, art.bytes);
    let restore = checked(&phone, bytes);
    assert!(!restore.details().replaces);
    phone.install_sticker_pack(restore).unwrap();
    assert!(phone.remove_sticker_pack(current).is_err());
}

#[test]
fn animated_desktop_archive_and_retired_session() {
    let dir = tempfile::tempdir().unwrap();
    let phone = create(&dir, "Animated");
    let pack = checked(&phone, market("google-noto"));
    assert_eq!(pack.details().count, 40);
    phone.install_sticker_pack(pack).unwrap();
    let active = phone.open_sticker_pack("google-noto".into()).unwrap();
    let first = phone.pack_sticker(active.clone(), 0).unwrap();
    assert_eq!(first.card.label.as_deref(), Some("Celebration"));
    assert!(sticker_animation(first.bytes).unwrap().len() > 1);
    phone.lock().unwrap();
    let reopened =
        MobileSession::open(dir.path().display().to_string(), PASSWORD.into(), None).unwrap();
    assert!(reopened.pack_sticker(active.clone(), 0).is_err());
    assert!(reopened.remove_sticker_pack(active).is_err());
    assert!(reopened.open_sticker_pack("google-noto".into()).is_ok());
}

fn make_zip(manifest: &[u8], entries: &[(&str, &[u8])]) -> Vec<u8> {
    use std::io::{Cursor, Write};
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for (name, bytes) in std::iter::once(("manifest.json", manifest)).chain(entries.iter().copied())
    {
        writer.start_file(name, options).unwrap();
        writer.write_all(bytes).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

#[test]
fn bad_archives_and_other_appearance_documents_never_install() {
    let dir = tempfile::tempdir().unwrap();
    let phone = create(&dir, "Review");
    let image = super::attachments::sticker_png();
    let name = "images/cat.png";
    let manifest = r#"{"format":1,"id":"cats","name":"Cats","version":"1.0.0","kind":"sticker","stickers":[{"id":"calm","label":"静下心","fallback":"🙂","file":"images/cat.png"}]}"#;
    let create_zip = |text: &str| make_zip(text.as_bytes(), &[(name, &image)]);
    for invalid in [
        vec![0; 12 * 1024 * 1024 + 1],
        make_zip(
            manifest.as_bytes(),
            &[(name, &image), ("images/unused.png", &image)],
        ),
        make_zip(manifest.as_bytes(), &[("images/../cat.png", &image)]),
        make_zip(
            manifest.as_bytes(),
            &[(name, &image), ("credits.json", b"!")],
        ),
        make_zip(manifest.as_bytes(), &[(name, &image), ("notes.txt", b"?")]),
        make_zip(
            manifest.as_bytes(),
            &[(name, &[1; 8]), ("credits.json", &vec![0; 65537])],
        ),
        create_zip(&manifest.replace("cats", "light")),
        create_zip(&manifest.replace("cats", ".sticker-v1-bad")),
        create_zip(&manifest.replace("1.0.0", "latest")),
        create_zip(&manifest.replace("sticker\"", "theme\"")),
        create_zip(&manifest.replace("静下心", "Bad\\u202e")),
        create_zip(&manifest.replace("🙂", "123456789")),
        create_zip(&manifest.replace("calm", "wrong.id")),
    ] {
        assert!(phone.review_sticker_pack(invalid).is_err());
    }
    let mut broken = create_zip(manifest);
    let at = broken
        .windows(name.len())
        .position(|chunk| chunk == name.as_bytes())
        .unwrap();
    broken[at + 7] = b'x';
    assert!(phone.review_sticker_pack(broken).is_err());
    let pack = phone
        .review_sticker_pack(make_zip(manifest.as_bytes(), &[(name, b"bad image")]))
        .unwrap();
    assert!(pack.check_member(0).is_err());
    assert!(phone.install_sticker_pack(pack).is_err());
    let verified = checked(&phone, create_zip(manifest));
    let key = AccountDocumentKey::CustomizationPack {
        pack_id: "cats".into(),
    };
    phone
        .access(|s, _| {
            s.node
                .put_account_document_if(key.clone(), b"other kind".to_vec(), None, |commit| {
                    commit()
                })
                .unwrap();
            Ok(())
        })
        .unwrap();
    assert!(phone.install_sticker_pack(verified).is_err());
    assert!(phone.review_sticker_pack(create_zip(manifest)).is_err());
    assert!(phone.open_sticker_pack("cats".into()).is_err());
    phone
        .access(|s, _| {
            assert_eq!(
                s.node.account_document(&key).unwrap().unwrap().payload(),
                b"other kind"
            );
            Ok(())
        })
        .unwrap();
}
