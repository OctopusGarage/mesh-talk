use super::*;

const BODY: &str = "same text";

fn offer(
    store: &ForumStore,
    key: &DeviceIdentity,
    cert: &DeviceCertificate,
    id: [u8; 16],
    rev: u64,
) -> ForumSummary {
    let s = signing::sign(key, cert, id, rev, 42, Some(BODY)).unwrap();
    store
        .accept_carry(&s, &key.sign(&carry::permission(&s)), "first")
        .unwrap();
    store
        .cache(
            &cert.device_ed25519_pub,
            &cert.account_ed25519_pub,
            &s,
            Some(BODY),
        )
        .unwrap();
    s
}

fn ticket(store: &ForumStore, id: [u8; 16]) -> [u8; 16] {
    ticket_if_present(store, id).unwrap()
}

fn select(
    store: &ForumStore,
    key: &DeviceIdentity,
    s: &ForumSummary,
    token: [u8; 16],
) -> Result<()> {
    store.choose_carry(
        &key.user_id(),
        s.post_id,
        s.revision,
        true,
        Some(token),
        |_| true,
    )
}

#[test]
fn identical_text_needs_new_consent_and_provider_changes_do_not() {
    let root = tempfile::tempdir().unwrap();
    let node = open(root.path());
    let store = &node.forum_store;
    let key = DeviceIdentity::generate();
    let account = Account::generate();
    let cert = account.certify(&key.public().ed25519_pub);
    let id = [42; 16];
    let v1 = offer(store, &key, &cert, id, 1);
    let reviewed = ticket(store, id);
    select(store, &key, &v1, reviewed).unwrap();
    let epoch = store.relay_epoch();
    select(store, &key, &v1, reviewed).unwrap();
    store
        .accept_carry(&v1, &key.sign(&carry::permission(&v1)), "second")
        .unwrap();
    assert_eq!(store.relay_epoch(), epoch);
    assert_eq!(store.carry_offers(&node.identity).unwrap().len(), 1);
    assert!(store.saved_posts(0).unwrap()[0].1);
    let v2 = offer(store, &key, &cert, id, 2);
    assert_eq!(v1.digest, v2.digest);
    assert!(
        store
            .admit_relay(epoch, || panic!("old send admitted"))
            .is_none()
    );
    assert!(store.carry_offers(&node.identity).unwrap().is_empty());
    assert!(
        store
            .carried_body(&cert.account_ed25519_pub, id, &v1.digest)
            .unwrap()
            .is_none()
    );
    assert!(!store.saved_posts(0).unwrap()[0].1);
    assert!(!store.saved_carry_enabled(&v2).unwrap());
    assert_eq!(store.snapshot().unwrap()[0].carry, Some(false));
    assert!(select(store, &key, &v2, reviewed).is_err());
    select(store, &key, &v2, ticket(store, id)).unwrap();

    // A certified sibling can attest the same revision and digest.
    let sibling = DeviceIdentity::generate();
    let other = account.certify(&sibling.public().ed25519_pub);
    let replacement = offer(store, &sibling, &other, id, 2);
    assert_eq!(replacement.digest, v2.digest);
    assert!(store.carry_offers(&node.identity).unwrap().is_empty());
    let token = ticket(store, id);
    select(store, &sibling, &replacement, token).unwrap();
    let epoch = store.relay_epoch();
    store.disable_carry(&cert.account_ed25519_pub, id).unwrap();
    assert!(select(store, &sibling, &replacement, token).is_err());
    select(store, &sibling, &replacement, ticket(store, id)).unwrap();
    assert!(store.admit_relay(epoch, || ()).is_none());
    store.remove_saved(&cert.account_id(), id).unwrap();
    assert!(store.carry_offers(&node.identity).unwrap().is_empty());
    assert!(ticket_if_present(store, id).is_none());
}

fn ticket_if_present(store: &ForumStore, id: [u8; 16]) -> Option<[u8; 16]> {
    store
        .snapshot()
        .unwrap()
        .into_iter()
        .find(|e| e.summary.post_id == id)
        .unwrap()
        .carry_ticket
}

#[test]
fn relay_failure_rolls_back_private_save_and_does_not_consume_review() {
    let root = tempfile::tempdir().unwrap();
    let node = open(root.path());
    let store = &node.forum_store;
    let key = DeviceIdentity::generate();
    let cert = Account::generate().certify(&key.public().ed25519_pub);
    let id = [2; 16];
    let s = signing::sign(&key, &cert, id, 1, 42, Some(BODY)).unwrap();
    store
        .accept_carry(&s, &key.sign(&carry::permission(&s)), "provider")
        .unwrap();
    let token = ticket(store, id);
    assert!(select(store, &key, &s, token).is_err());
    assert!(store.saved_posts(0).unwrap().is_empty());
    store
        .cache(
            &cert.device_ed25519_pub,
            &cert.account_ed25519_pub,
            &s,
            Some(BODY),
        )
        .unwrap();
    let calls = std::cell::Cell::new(0);
    assert!(
        store
            .choose_carry(&key.user_id(), id, 1, true, Some(token), |_| {
                calls.set(calls.get() + 1);
                calls.get() == 1
            })
            .is_err()
    );
    assert_eq!(calls.get(), 2);
    assert!(store.saved_posts(0).unwrap().is_empty());
    assert!(store.carry_offers(&node.identity).unwrap().is_empty());
    select(store, &key, &s, token).unwrap();
    store.clear_reader_cache().unwrap();
    node.close_profile().unwrap();
    let node = open(root.path());
    let store = &node.forum_store;
    assert_eq!(store.carry_offers(&node.identity).unwrap().len(), 1);
    store.disable_carry(&cert.account_ed25519_pub, id).unwrap();
    assert_eq!(
        store
            .saved_post(&cert.account_id(), id)
            .unwrap()
            .unwrap()
            .body
            .as_deref(),
        Some(BODY)
    );
    assert!(store.carry_offers(&node.identity).unwrap().is_empty());
}

#[test]
fn upgrade_preserves_author_permission_and_private_copy_but_pauses_legacy_reader() {
    let root = tempfile::tempdir().unwrap();
    let node = open(root.path());
    let store = &node.forum_store;
    let key = DeviceIdentity::generate();
    let cert = Account::generate().certify(&key.public().ed25519_pub);
    let id = [3; 16];
    let s = offer(store, &key, &cert, id, 1);
    store.bookmark(&key.user_id(), id).unwrap();
    node.nearby_write(Some([4; 16]), Some(0), Some("original"))
        .unwrap();
    node.nearby_choose_carry(&node.user_id(), [4; 16], 1, true)
        .unwrap();
    store
        .write(|db| {
            db.execute_batch(
                "DROP VIEW nearby_forum_selected;
            DROP TRIGGER nearby_forum_new_permission;
            DROP TRIGGER nearby_forum_drop_permission;
            DROP TRIGGER nearby_forum_legacy_choice;
            DROP TRIGGER nearby_forum_change_permission;
            DROP TRIGGER nearby_forum_change_selection;
            DROP TABLE nearby_forum_relay;
            UPDATE nearby_forum_carry SET enabled=1 WHERE author<>account;",
            )?;
            Ok(())
        })
        .unwrap();
    node.close_profile().unwrap();
    let node = open(root.path());
    let store = &node.forum_store;
    let offers = store.carry_offers(&node.identity).unwrap();
    assert_eq!(offers.len(), 1);
    assert_eq!(offers[0].0.post_id, [4; 16]);
    assert_eq!(
        store
            .saved_post(&cert.account_id(), id)
            .unwrap()
            .unwrap()
            .body
            .as_deref(),
        Some(BODY)
    );
    assert!(!store.saved_carry_enabled(&s).unwrap());
    select(store, &key, &s, ticket(store, id)).unwrap();
    assert_eq!(store.carry_offers(&node.identity).unwrap().len(), 2);
    store
        .read(|db| {
            assert_eq!(
                db.query_row(
                    "SELECT sum(enabled) FROM nearby_forum_carry WHERE author<>account",
                    [],
                    |r| r.get::<_, i64>(0)
                )?,
                0
            );
            Ok(())
        })
        .unwrap();
}

#[test]
fn originals_and_selected_copies_share_slots_and_reclaim_only_withdrawals() {
    let root = tempfile::tempdir().unwrap();
    let node = open(root.path());
    let store = &node.forum_store;
    let key = DeviceIdentity::generate();
    let cert = Account::generate().certify(&key.public().ed25519_pub);
    let first = offer(store, &key, &cert, [77; 16], 1);
    select(store, &key, &first, ticket(store, first.post_id)).unwrap();
    for idx in 1..mesh_talk_protocol::forum::PAGE_SIZE {
        let id = [idx as u8; 16];
        node.nearby_write(Some(id), Some(0), Some("original"))
            .unwrap();
        node.nearby_choose_carry(&node.user_id(), id, 1, true)
            .unwrap();
    }
    let extra = offer(store, &key, &cert, [78; 16], 1);
    let token = ticket(store, extra.post_id);
    assert!(select(store, &key, &extra, token).is_err());
    assert!(
        store
            .saved_post(&cert.account_id(), extra.post_id)
            .unwrap()
            .is_none()
    );
    assert!(store.saved_carry_enabled(&first).unwrap());
    let closing = signing::sign(&key, &cert, first.post_id, 2, 42, None).unwrap();
    store
        .accept_carry(&closing, &key.sign(&carry::permission(&closing)), "first")
        .unwrap();
    assert!(store.saved_carry_enabled(&closing).unwrap());
    assert!(
        store
            .carried_body(&cert.account_ed25519_pub, first.post_id, &first.digest)
            .unwrap()
            .is_none()
    );
    select(store, &key, &extra, token).unwrap();
    let offers = store.carry_offers(&node.identity).unwrap();
    assert_eq!(offers.len(), mesh_talk_protocol::forum::PAGE_SIZE);
    assert!(offers.iter().all(|(s, _)| s.post_id != first.post_id));
    assert!(store.saved_carry_enabled(&extra).unwrap());
    assert_eq!(
        store
            .saved_post(&cert.account_id(), first.post_id)
            .unwrap()
            .unwrap()
            .body
            .as_deref(),
        Some(BODY)
    );
}

#[test]
fn lost_managed_image_removes_the_entire_copy_from_serving() {
    use sha2::{Digest, Sha256};
    let root = tempfile::tempdir().unwrap();
    let node = open(root.path());
    let store = &node.forum_store;
    let key = DeviceIdentity::generate();
    let cert = Account::generate().certify(&key.public().ed25519_pub);
    let mut jpeg = std::io::Cursor::new(Vec::new());
    image::DynamicImage::new_rgb8(2, 2)
        .write_to(&mut jpeg, image::ImageFormat::Jpeg)
        .unwrap();
    let jpeg = jpeg.into_inner();
    let digest: [u8; 32] = Sha256::digest(&jpeg).into();
    let body = format!(
        "{}{} {}\n\nphoto",
        mesh_talk_protocol::forum::MARKDOWN_PREFIX,
        hex::encode(digest),
        jpeg.len()
    );
    let s = signing::sign(&key, &cert, [9; 16], 1, 42, Some(&body)).unwrap();
    store
        .accept_carry(&s, &key.sign(&carry::permission(&s)), "one")
        .unwrap();
    store
        .cache_complete_body(
            &cert.device_ed25519_pub,
            &cert.account_ed25519_pub,
            &s,
            &body,
            &[jpeg],
        )
        .unwrap();
    select(store, &key, &s, ticket(store, s.post_id)).unwrap();
    assert!(store.saved_carry_enabled(&s).unwrap());
    store
        .write(|db| {
            db.execute(
                "DELETE FROM nearby_forum_image_use WHERE digest=?1",
                [digest],
            )?;
            Ok(())
        })
        .unwrap();
    assert!(!store.saved_carry_enabled(&s).unwrap());
    assert!(!store.saved_posts(0).unwrap()[0].1);
    assert!(store.carry_offers(&node.identity).unwrap().is_empty());
    assert!(
        store
            .carried_body(&cert.account_ed25519_pub, s.post_id, &s.digest)
            .unwrap()
            .is_none()
    );
    assert!(
        store
            .carried_image(&cert.account_ed25519_pub, s.post_id, &s.digest, &digest, 0)
            .unwrap()
            .is_none()
    );
    assert!(select(store, &key, &s, ticket(store, s.post_id)).is_err());
}
