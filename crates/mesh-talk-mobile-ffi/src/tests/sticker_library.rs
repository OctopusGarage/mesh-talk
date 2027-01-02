use super::attachments::{SUN_STICKER, sticker_png};
use super::*;
use mesh_talk_core::node::AccountDocumentKey;

#[test]
fn saved_sticker_reopens_without_history_and_never_sends_a_stale_selection() {
    let dir = tempfile::tempdir().unwrap();
    let phone = create(&dir, "Stickers");
    let own = phone.identity().unwrap().account_id;
    let bytes = sticker_png();
    let upload = phone
        .begin_file(own.clone(), SUN_STICKER.into(), true)
        .unwrap();
    upload.write_chunk(bytes.clone()).unwrap();
    phone.submit_file(upload).unwrap();
    let message = phone.history(own.clone(), 1).unwrap().remove(0);
    let selection = phone
        .save_chat_sticker(own.clone(), message.id.clone())
        .unwrap();
    assert_eq!(
        selection.hash,
        "4ff6ab670a58c14270e034e2090d9a432caa263a14e0a25785386b0c12f880b5"
    );
    let again = phone
        .save_chat_sticker(own.clone(), message.id.clone())
        .unwrap();
    assert_eq!(again, selection);
    let window = phone.message_window(own.clone(), None).unwrap();
    phone
        .clear_local_history(own.clone(), window.history_revision, message.id.clone())
        .unwrap();
    assert!(phone.save_chat_sticker(own.clone(), message.id).is_err());
    let page = phone.saved_stickers(0).unwrap();
    assert_eq!(page.items.as_slice(), std::slice::from_ref(&selection));
    assert!(!page.more && !page.sync_enabled);
    assert!(phone.saved_stickers(u32::MAX).is_err());
    phone.lock().unwrap();
    assert!(phone.saved_sticker(selection.clone()).is_err());
    let phone =
        MobileSession::open(dir.path().display().to_string(), PASSWORD.into(), None).unwrap();
    let artwork = phone.saved_sticker(selection.clone()).unwrap();
    assert_eq!(artwork.bytes, bytes);
    assert_eq!(artwork.card.label.as_deref(), Some("早安"));
    assert!(
        phone
            .tag_sticker(selection.clone(), "hidden\u{202e}label".into())
            .is_err()
    );
    let old = phone
        .begin_saved_sticker(own.clone(), selection.clone())
        .unwrap();
    let current = phone
        .tag_sticker(selection.clone(), "Morning".into())
        .unwrap();
    assert!(phone.submit_file(old).is_err());
    assert!(phone.history(own.clone(), 1).unwrap().is_empty());
    assert!(phone.remove_sticker(selection.clone()).is_err());
    assert!(phone.saved_sticker(selection.clone()).is_err());
    assert_eq!(phone.saved_sticker(current.clone()).unwrap().tag, "Morning");
    assert!(phone.begin_saved_sticker(own.clone(), selection).is_err());
    phone
        .save_draft(own.clone(), "keep draft".into(), None)
        .unwrap();
    let stream = phone
        .begin_saved_sticker(own.clone(), current.clone())
        .unwrap();
    phone.submit_file(stream).unwrap();
    let sent = phone.history(own.clone(), 1).unwrap().remove(0);
    assert_eq!(
        phone
            .attachment_preview(own.clone(), sent.id.clone())
            .unwrap(),
        bytes
    );
    assert_eq!(
        sent.attachment.unwrap().sticker.unwrap().label.as_deref(),
        Some("早安")
    );
    assert_eq!(phone.draft(own.clone()).unwrap().text, "keep draft");
    let key = AccountDocumentKey::CustomizationPack {
        pack_id: format!(".sticker-v1-{}", current.hash),
    };
    phone
        .access(|s, _| {
            let doc = s.node.account_document(&key).unwrap().unwrap();
            let mut parts = doc.payload().splitn(2, |b| *b == b'\n');
            let header: serde_json::Value = serde_json::from_slice(parts.next().unwrap()).unwrap();
            assert_eq!(header["hash"], current.hash);
            assert_eq!(header["name"], SUN_STICKER);
            assert_eq!(header["tag"], "Morning");
            assert_eq!(header["size"], bytes.len());
            assert_eq!(parts.next().unwrap(), bytes);
            Ok(())
        })
        .unwrap();
    phone.remove_sticker(current.clone()).unwrap();
    assert!(phone.saved_stickers(0).unwrap().items.is_empty());
    assert!(phone.saved_sticker(current.clone()).is_err());
    assert_eq!(phone.attachment_preview(own, sent.id).unwrap(), bytes);
    phone.lock().unwrap();
}

#[test]
fn desktop_sticker_records_preserve_rank_reject_malformed_data_and_readd_after_removal() {
    let dir = tempfile::tempdir().unwrap();
    let phone = create(&dir, "Portable");
    let hash = "4ff6ab670a58c14270e034e2090d9a432caa263a14e0a25785386b0c12f880b5";
    let make = |rank: f64, name: &str, tag: &str| {
        let mut record = serde_json::to_vec(&serde_json::json!({
            "name":name,"mime":"image/png","size":sticker_png().len(),
            "hash":hash,"rank":rank,"tag":tag
        }))
        .unwrap();
        record.push(b'\n');
        record.extend(sticker_png());
        record
    };
    let original = make(123.25, SUN_STICKER, "Clouds");
    let mut bad = original.clone();
    *bad.last_mut().unwrap() ^= 1;
    for record in [
        bad,
        make(0., SUN_STICKER, ""),
        make(42., "image.png", ""),
        make(1., SUN_STICKER, "a  b"),
        vec![0; 1024],
    ] {
        assert!(phone.import_sticker(record).is_err());
    }
    let first = phone.import_sticker(original.clone()).unwrap();
    assert_eq!(first.hash, hash);
    assert_eq!(phone.import_sticker(original.clone()).unwrap(), first);
    let exported = phone.export_sticker(first.clone()).unwrap();
    let header: serde_json::Value =
        serde_json::from_slice(exported.split(|b| *b == b'\n').next().unwrap()).unwrap();
    assert_eq!(header["rank"], 123.25);
    phone.remove_sticker(first.clone()).unwrap();
    let restored = phone.import_sticker(original).unwrap();
    assert_ne!(first, restored);
    assert!(phone.remove_sticker(first).is_err());
    phone.lock().unwrap();
}

#[test]
fn personal_saves_strip_only_the_exact_desktop_origin_in_all_four_formats() {
    let dir = tempfile::tempdir().unwrap();
    let phone = create(&dir, "Catalog");
    let own = phone.identity().unwrap().account_id;
    let vectors: std::collections::BTreeMap<String, [String; 2]> =
        serde_json::from_str(include_str!("sticker_origin.json")).unwrap();
    assert_eq!(vectors.len(), 4);
    for (format, [art, wire]) in vectors {
        let original = hex::decode(art).unwrap();
        let encoded = hex::decode(wire).unwrap();
        let ext = if format == "jpeg" { "jpg" } else { &format };
        let name = SUN_STICKER.replace(".png", &format!(".{ext}"));
        let upload = phone.begin_file(own.clone(), name, true).unwrap();
        upload.write_chunk(encoded.clone()).unwrap();
        phone.submit_file(upload).unwrap();
        let id = phone.history(own.clone(), 1).unwrap().remove(0).id;
        let item = phone.save_chat_sticker(own.clone(), id.clone()).unwrap();
        let saved = phone.saved_sticker(item).unwrap();
        assert_eq!(
            saved.bytes, original,
            "personal {format} should contain only original artwork"
        );
        assert_eq!(phone.attachment_preview(own.clone(), id).unwrap(), encoded);
    }
    phone.lock().unwrap();
}

#[test]
fn sticker_pages_skip_archives_and_tombstones_without_opening_unselected_bodies() {
    let dir = tempfile::tempdir().unwrap();
    let phone = create(&dir, "Pages");
    phone
        .access(|s, _| {
            let put = |pack_id: String| {
                s.node
                    .put_account_document_if(
                        AccountDocumentKey::CustomizationPack { pack_id },
                        vec![1, 2, 3],
                        None,
                        |commit| commit(),
                    )
                    .unwrap()
            };
            put("ordinary_pack".into());
            for index in 0..66 {
                // Intentionally unreadable records must not break the directory.
                let meta = put(format!(".sticker-v1-{index:064x}"));
                if index < 45 {
                    s.node
                        .remove_account_document_if(
                            meta.key.clone(),
                            Some(meta.version()),
                            |commit| commit(),
                        )
                        .unwrap();
                }
            }
            Ok(())
        })
        .unwrap();
    let page = phone.saved_stickers(0).unwrap();
    let last = phone.saved_stickers(20).unwrap();
    assert_eq!(page.items.len(), 20);
    assert!(page.more);
    assert!(!last.more);
    assert_eq!(last.items.len(), 1);
    let keys: std::collections::HashSet<_> = page
        .items
        .iter()
        .chain(&last.items)
        .map(|item| &item.hash)
        .collect();
    assert_eq!(keys.len(), 21);
    let item = last.items[0].clone();
    assert!(phone.saved_sticker(item.clone()).is_err());
    phone.remove_sticker(item).unwrap();
    assert!(!phone.saved_stickers(0).unwrap().more);
    phone.lock().unwrap();
}
