use super::*;
use crate::{identity::account::Account, node::Node};
use std::path::Path;
use tokio::sync::mpsc;

mod relay;

pub(super) fn open(root: &Path) -> Arc<Node> {
    Node::open_with_account(
        DeviceIdentity::from_secret_bytes([9; 32], [6; 32]),
        Account::from_secret_bytes([7; 32]),
        Default::default(),
        mpsc::unbounded_channel().0,
        mpsc::unbounded_channel().0,
        mpsc::unbounded_channel().0,
        &root.join("events"),
        &root.join("sent"),
        "pw",
    )
    .unwrap()
}

#[test]
fn legacy_sharing_opt_in_and_legacy_writes_are_lan_only() {
    let root = tempfile::tempdir().unwrap();
    let node = open(root.path());
    let store = &node.forum_store;
    let legacy_write = |enabled| {
        store
            .write(|db| {
                db.execute(
                    "INSERT INTO nearby_forum_sharing VALUES(?1,?2,?3)
            ON CONFLICT(account,device) DO UPDATE SET enabled=excluded.enabled",
                    params![store.account, store.device, enabled],
                )?;
                Ok(())
            })
            .unwrap()
    };
    legacy_write(true);
    assert_eq!(store.sharing_scope().unwrap(), ForumSharingScope::Lan);
    store
        .set_sharing_scope(ForumSharingScope::AllEligible)
        .unwrap();
    assert_eq!(
        store.sharing_scope().unwrap(),
        ForumSharingScope::AllEligible
    );
    legacy_write(false);
    assert_eq!(store.sharing_scope().unwrap(), ForumSharingScope::Off);
    legacy_write(true);
    assert_eq!(store.sharing_scope().unwrap(), ForumSharingScope::Lan);
}

#[test]
fn author_reopens_and_serializes_edits_and_terminal_retries() {
    let root = tempfile::tempdir().unwrap();
    let node = open(root.path());
    let cert = node.account.certify(&node.identity.public().ed25519_pub);
    let store = &node.forum_store;
    assert_eq!(store.sharing_scope().unwrap(), ForumSharingScope::Off);
    let s = store.publish(&node.identity, &cert, "first").unwrap();
    assert_eq!(
        store
            .publish_with_id(&node.identity, &cert, s.post_id, "first")
            .unwrap(),
        s
    );
    assert!(
        store
            .publish_with_id(&node.identity, &cert, s.post_id, "conflict")
            .is_err()
    );
    store.set_sharing_scope(ForumSharingScope::Lan).unwrap();
    node.close_profile().unwrap();
    let node = open(root.path());
    let store = &node.forum_store;
    let cold_start = std::time::Instant::now();
    let (snapshot, more) = store.snapshot_page(0).unwrap();
    let elapsed = cold_start.elapsed();
    assert!(!more);
    assert_eq!(snapshot[0].summary, s);
    eprintln!("reopened author store, first snapshot, one original: {elapsed:?}");
    assert_eq!(store.sharing_scope().unwrap(), ForumSharingScope::Lan);
    assert_eq!(store.page(None).unwrap()[0].1, s);
    let edited = store
        .revise(&node.identity, &cert, s.post_id, 1, Some("updated"))
        .unwrap();
    assert_eq!(
        store
            .revise(&node.identity, &cert, s.post_id, 1, Some("updated"))
            .unwrap(),
        edited
    );
    assert!(
        store
            .revise(&node.identity, &cert, s.post_id, 1, Some("conflict"))
            .is_err()
    );
    let withdrawn = store
        .revise(&node.identity, &cert, s.post_id, 2, None)
        .unwrap();
    assert_eq!(
        store
            .revise(&node.identity, &cert, s.post_id, 2, None)
            .unwrap(),
        withdrawn
    );
    assert!(
        store
            .revise(&node.identity, &cert, s.post_id, 3, Some("revived"))
            .is_err()
    );
    assert!(
        store
            .publish_with_id(&node.identity, &cert, s.post_id, "first")
            .is_err()
    );
    assert!(store.page(None).unwrap().is_empty());
    assert!(store.record(s.post_id).unwrap().unwrap().0.withdrawn);
    assert!(store.snapshot().unwrap().is_empty());
    assert_eq!(store.changed(&[(s.post_id, 2)]).unwrap(), vec![withdrawn]);
    assert!(store.changed(&[(s.post_id, 3)]).unwrap().is_empty());
}

#[test]
fn cache_keeps_last_verified_body_until_withdrawal_and_never_serves_it() {
    let root = tempfile::tempdir().unwrap();
    let reader = open(root.path());
    let author = DeviceIdentity::generate();
    let account = Account::generate().public();
    let signer = Account::generate();
    let peer = author.public().ed25519_pub;
    let cert = signer.certify(&peer);
    let issuer = cert.account_ed25519_pub;
    let sign = |rev, body| signing::sign(&author, &cert, [1; 16], rev, 12, body).unwrap();
    let first = sign(1, Some("one"));
    let store = &reader.forum_store;
    assert!(
        store
            .cache(&peer, &account.ed25519_pub, &first, Some("one"))
            .is_err()
    );
    store.cache(&peer, &issuer, &first, None).unwrap();
    assert!(store.snapshot().unwrap()[0].body_revision.is_none());
    store.cache(&peer, &issuer, &first, Some("one")).unwrap();
    reader.close_profile().unwrap();
    let reader = open(root.path());
    let store = &reader.forum_store;
    let second = sign(2, Some("two"));
    store.cache(&peer, &issuer, &second, None).unwrap();
    let commits = reader.storage.database().successful_write_commits();
    store.cache(&peer, &issuer, &second, None).unwrap();
    assert_eq!(
        reader.storage.database().successful_write_commits(),
        commits
    );
    let mut tampered = second.clone();
    tampered.preview.push('!');
    assert!(store.cache(&peer, &issuer, &tampered, None).is_err());
    assert!(
        store
            .cache(
                &peer,
                &issuer,
                &signing::sign(&author, &cert, first.post_id, 2, 99, Some("conflict")).unwrap(),
                None
            )
            .is_err()
    );
    assert!(store.cache(&peer, &issuer, &second, Some("bad")).is_err());
    assert!(store.cache(&peer, &issuer, &first, Some("one")).is_err());
    let local = store
        .entry(&author.user_id(), first.post_id)
        .unwrap()
        .unwrap();
    assert_eq!(local.body.as_deref(), Some("one"));
    assert_eq!(local.body_revision, Some(1));
    assert_eq!(local.summary, second);
    store.cache(&peer, &issuer, &second, Some("two")).unwrap();
    assert_eq!(store.cached_ids(&peer).unwrap(), vec![([1; 16], 2)]);
    assert!(store.page(None).unwrap().is_empty());
    assert!(store.record(first.post_id).unwrap().is_none());
    let withdrawn = sign(3, None);
    store.cache(&peer, &issuer, &withdrawn, None).unwrap();
    assert!(
        store
            .entry(&author.user_id(), first.post_id)
            .unwrap()
            .is_none()
    );
    assert!(
        store
            .cache(&peer, &issuer, &sign(4, Some("revived")), Some("revived"))
            .is_err()
    );
}

#[test]
fn cache_reclaims_expired_and_over_budget_entries_on_insert() {
    let root = tempfile::tempdir().unwrap();
    let node = open(root.path());
    let store = &node.forum_store;
    let identity = DeviceIdentity::generate();
    let peer = identity.public().ed25519_pub;
    let cert = Account::generate().certify(&peer);
    let add = |id| {
        let s = signing::sign(&identity, &cert, [id; 16], 1, 10, Some("x")).unwrap();
        store
            .cache(&peer, &cert.account_ed25519_pub, &s, Some("x"))
            .unwrap();
    };
    add(1);
    store
        .write(|db| {
            db.execute("UPDATE nearby_forum_reader SET charge=16777216", [])?;
            Ok(())
        })
        .unwrap();
    add(2);
    assert_eq!(store.cached_ids(&peer).unwrap(), vec![([2; 16], 1)]);
    store
        .write(|db| {
            db.execute("UPDATE nearby_forum_reader SET accessed=0", [])?;
            Ok(())
        })
        .unwrap();
    add(3);
    assert_eq!(store.cached_ids(&peer).unwrap(), vec![([3; 16], 1)]);
}

#[test]
fn pagination_uses_stable_creation_sequence_and_bounds_author_writes() {
    let root = tempfile::tempdir().unwrap();
    let node = open(root.path());
    let store = &node.forum_store;
    let cert = node.account.certify(&node.identity.public().ed25519_pub);
    let publish = || store.publish(&node.identity, &cert, "x");
    let first = publish().unwrap();
    for _ in 0..32 {
        publish().unwrap();
    }
    let page = store.page(None).unwrap();
    assert_eq!(page.len(), 32);
    publish().unwrap();
    assert_eq!(
        store.page(Some(page.last().unwrap().0)).unwrap()[0].1,
        first
    );
    for _ in 34..129 {
        publish().unwrap();
    }
    let (first_page, more) = store.snapshot_page(0).unwrap();
    assert_eq!(first_page.len(), 128);
    assert!(more);
    let (last_page, more) = store.snapshot_page(128).unwrap();
    assert_eq!(last_page.len(), 1);
    assert_eq!(last_page[0].summary, first);
    assert!(!more);
    store
        .write(|db| {
            db.execute(
                "UPDATE nearby_forum_original SET charge=33554432 WHERE id=?1",
                [first.post_id],
            )?;
            Ok(())
        })
        .unwrap();
    assert!(publish().is_err());
    assert_eq!(
        store.record(first.post_id).unwrap().unwrap().1.as_deref(),
        Some("x")
    );
}

#[test]
fn summary_batch_commits_once_and_rolls_back_conflicts() {
    let root = tempfile::tempdir().unwrap();
    let reader = open(root.path());
    let store = &reader.forum_store;
    let author = DeviceIdentity::generate();
    let peer = author.public().ed25519_pub;
    let cert = Account::generate().certify(&peer);
    let sign = |id, rev, body| signing::sign(&author, &cert, [id; 16], rev, 1, Some(body)).unwrap();
    let batch = [sign(1, 1, "one"), sign(2, 1, "two")];
    store.initialize().unwrap();
    let db = reader.storage.database();
    let before = db.successful_write_commits();
    store
        .cache_summaries(&peer, &cert.account_ed25519_pub, &batch)
        .unwrap();
    assert_eq!(db.successful_write_commits(), before + 1);
    let conflict = [
        sign(1, 2, "edit"),
        signing::sign(&author, &cert, [2; 16], 1, 99, Some("different")).unwrap(),
    ];
    assert!(
        store
            .cache_summaries(&peer, &cert.account_ed25519_pub, &conflict)
            .is_err()
    );
    assert_eq!(
        store.cached_summary(&peer, [1; 16]).unwrap(),
        Some(batch[0].clone())
    );
    assert_eq!(
        store.cached_summary(&peer, [2; 16]).unwrap(),
        Some(batch[1].clone())
    );
}

#[test]
fn cache_index_capacity_evicts_least_recently_used_metadata() {
    let root = tempfile::tempdir().unwrap();
    let reader = open(root.path());
    let store = &reader.forum_store;
    let author = DeviceIdentity::generate();
    let peer = author.public().ed25519_pub;
    let cert = Account::generate().certify(&peer);
    let post = signing::sign(&author, &cert, [1; 16], 1, 1, Some("text")).unwrap();
    store
        .cache(&peer, &cert.account_ed25519_pub, &post, None)
        .unwrap();
    // Populate the quota metadata directly. Neither eviction nor index accounting
    // reads the serialized records for these synthetic keys.
    let oldest = cache_clock() - 60_000;
    store
        .write(|db| {
            db.execute(
                "WITH RECURSIVE numbers(n) AS (
                 VALUES(1) UNION ALL SELECT n+1 FROM numbers WHERE n<2047
             ) INSERT INTO nearby_forum_reader(
                 account,device,device_id,id,summary,revision,withdrawn,charge,accessed
             ) SELECT ?1,?2,?3,randomblob(16),x'',1,0,256,?4+1 FROM numbers",
                params![store.account, peer, author.user_id(), oldest],
            )?;
            db.execute(
                "UPDATE nearby_forum_reader SET accessed=?1 WHERE id=?2",
                params![oldest, post.post_id],
            )?;
            Ok(())
        })
        .unwrap();
    let newer = signing::sign(&author, &cert, [2; 16], 1, 1, Some("new")).unwrap();
    store
        .cache(&peer, &cert.account_ed25519_pub, &newer, None)
        .unwrap();
    assert_eq!(store.cached_ids(&peer).unwrap().len(), 2048);
    assert!(store.cached_summary(&peer, post.post_id).unwrap().is_none());
    assert_eq!(
        store.cached_summary(&peer, newer.post_id).unwrap(),
        Some(newer)
    );
}

#[test]
fn saved_versions_survive_cache_clear_restart_and_withdrawal() {
    let root = tempfile::tempdir().unwrap();
    let reader = open(root.path());
    let author = DeviceIdentity::generate();
    let account = Account::generate();
    let peer = author.public().ed25519_pub;
    let cert = account.certify(&peer);
    let account_id = cert.account_id();
    let issuer = cert.account_ed25519_pub;
    let id = [39; 16];
    let sign = |version, body| signing::sign(&author, &cert, id, version, 42, body).unwrap();
    let first = sign(1, Some("first"));
    let second = sign(2, Some("second"));
    let store = &reader.forum_store;
    store.cache(&peer, &issuer, &first, None).unwrap();
    store.bookmark(&author.user_id(), id).unwrap();
    assert!(
        store
            .saved_post(&account_id, id)
            .unwrap()
            .unwrap()
            .body
            .is_none()
    );
    store.cache(&peer, &issuer, &first, Some("first")).unwrap();
    store.clear_reader_cache().unwrap();
    assert!(store.snapshot().unwrap().is_empty());
    assert_eq!(store.cached_ids(&peer).unwrap(), vec![(id, 1)]);
    store.cache(&peer, &issuer, &second, None).unwrap();
    assert_eq!(
        store
            .saved_post(&account_id, id)
            .unwrap()
            .unwrap()
            .body
            .as_deref(),
        Some("first")
    );
    // Fill the reader budget before installing the larger saved revision.
    let filler = signing::sign(&author, &cert, [40; 16], 1, 42, Some("filler")).unwrap();
    store
        .cache(&peer, &issuer, &filler, Some("filler"))
        .unwrap();
    store
        .write(|db| {
            db.execute(
                "UPDATE nearby_forum_reader SET charge=16777216-
            (SELECT charge FROM nearby_forum_reader WHERE id=?1) WHERE id=?2",
                params![id, filler.post_id],
            )?;
            Ok(())
        })
        .unwrap();
    store
        .reconcile_saved(&peer, &issuer, &second, Some("second"), &[])
        .unwrap();
    assert!(store.reader_cache_bytes().unwrap() <= 16 * 1024 * 1024);
    assert_eq!(
        store
            .saved_post(&account_id, id)
            .unwrap()
            .unwrap()
            .body
            .as_deref(),
        Some("second")
    );
    reader.close_profile().unwrap();
    let reader = open(root.path());
    let store = &reader.forum_store;
    store.cache(&peer, &issuer, &sign(3, None), None).unwrap();
    store.clear_reader_cache().unwrap();
    let copy = store.saved_post(&account_id, id).unwrap().unwrap();
    assert!(copy.latest.withdrawn);
    store
        .cache(&peer, &issuer, &second, Some("second"))
        .unwrap();
    assert!(store.snapshot().unwrap().is_empty());
    assert!(
        store
            .saved_post(&account_id, id)
            .unwrap()
            .unwrap()
            .latest
            .withdrawn
    );
    assert_eq!(copy.body.as_deref(), Some("second"));
    assert!(store.cached_ids(&peer).unwrap().is_empty());
    store.remove_saved(&account_id, id).unwrap();
    assert!(store.saved_posts(0).unwrap().is_empty());
}

#[test]
fn forum_replica_legacy_checkpoint_missing_parent_and_terminal_reordering() {
    let root = tempfile::tempdir().unwrap();
    let source = open(root.path());
    let target_dir = tempfile::tempdir().unwrap();
    let dest = open(target_dir.path());
    let cert = source
        .account
        .certify(&source.identity.public().ed25519_pub);
    let id = [32; 16];
    // A pre-upgrade original can be at any revision with no causal journal.
    let legacy = signing::sign(&source.identity, &cert, id, 7, 10, Some("legacy")).unwrap();
    source
        .storage
        .database()
        .transaction(|db| {
            db.execute_batch(
                "CREATE TABLE nearby_forum_original (
            ordinal INTEGER PRIMARY KEY, account BLOB NOT NULL, device BLOB NOT NULL,
            id BLOB NOT NULL, revision INTEGER NOT NULL, summary BLOB NOT NULL,
            body TEXT, charge INTEGER NOT NULL, UNIQUE(account,device,id))",
            )?;
            db.execute(
                "INSERT INTO nearby_forum_original(account,device,id,revision,summary,body,charge)
                    VALUES(?1,?2,?3,7,?4,'legacy',512)",
                params![
                    source.forum_store.account,
                    source.forum_store.device,
                    id,
                    encode(&legacy)?
                ],
            )?;
            Ok(())
        })
        .unwrap();
    let (first, base, body) = source
        .forum_store
        .replica_record_after(&source.identity, 0)
        .unwrap()
        .unwrap();
    assert_eq!(base.summary, legacy);
    let peer = source.identity.public().ed25519_pub;
    let (_, first_hash) = dest
        .forum_store
        .merge_replica(
            &dest.identity,
            &base,
            body.as_deref(),
            &[],
            &peer,
            (first, [0; 32]),
        )
        .unwrap();

    source
        .nearby_write(Some(id), Some(7), Some("edit"))
        .unwrap();
    source
        .nearby_write(Some(id), Some(8), Some("later edit"))
        .unwrap();
    let (second, edit, body) = source
        .forum_store
        .replica_record_after(&source.identity, first)
        .unwrap()
        .unwrap();
    assert!(body.is_none());
    let (third, later, body) = source
        .forum_store
        .replica_record_after(&source.identity, second)
        .unwrap()
        .unwrap();
    assert!(
        dest.forum_store
            .merge_replica(
                &dest.identity,
                &later,
                body.as_deref(),
                &[],
                &peer,
                (third, first_hash)
            )
            .is_err()
    );
    let mut tampered = edit.clone();
    tampered.parents.clear();
    assert!(
        dest.forum_store
            .merge_replica(
                &dest.identity,
                &tampered,
                None,
                &[],
                &peer,
                (second, first_hash)
            )
            .is_err()
    );
    assert_eq!(dest.forum_store.replica_cursor(&peer).unwrap().0, first);
    dest.nearby_write(Some(id), Some(7), None).unwrap();
    let (_, second_hash) = dest
        .forum_store
        .merge_replica(
            &dest.identity,
            &edit,
            None,
            &[],
            &peer,
            (second, first_hash),
        )
        .unwrap();
    dest.forum_store
        .merge_replica(
            &dest.identity,
            &later,
            body.as_deref(),
            &[],
            &peer,
            (third, second_hash),
        )
        .unwrap();
    let (withdrawn, body) = dest.forum_store.record(id).unwrap().unwrap();
    assert!(withdrawn.withdrawn && body.is_none());
    assert_eq!(withdrawn.revision, 8);
    assert_eq!(
        dest.forum_store
            .changed_with_digest(&[(id, 9, later.summary.digest)])
            .unwrap(),
        vec![withdrawn]
    );
    let (_, hash) = dest.forum_store.replica_cursor(&peer).unwrap();
    assert!(
        source
            .forum_store
            .replica_cursor_valid(third, hash)
            .unwrap()
    );
    assert!(
        !source
            .forum_store
            .replica_cursor_valid(first, hash)
            .unwrap()
    );
}

#[test]
fn signed_image_cache_promotes_only_complete_versions_and_reclaims_last_reference() {
    use mesh_talk_protocol::forum::MARKDOWN_PREFIX;
    use sha2::{Digest, Sha256};
    let root = tempfile::tempdir().unwrap();
    let reader = open(root.path());
    let store = &reader.forum_store;
    let author = DeviceIdentity::generate();
    let peer = author.public().ed25519_pub;
    let cert = Account::generate().certify(&peer);
    let account = cert.account_ed25519_pub;
    let mut image = std::io::Cursor::new(Vec::new());
    image::DynamicImage::new_rgb8(1, 1)
        .write_to(&mut image, image::ImageFormat::Jpeg)
        .unwrap();
    let image = image.into_inner();
    let digest = hex::encode(Sha256::digest(&image));
    let make_body = |label: &str| {
        format!(
            "{MARKDOWN_PREFIX}{digest} {}\n\n{label} ![sample](mesh-image:{digest})",
            image.len()
        )
    };
    let first = make_body("first");
    let second = make_body("second");
    let id = [0x31; 16];
    let signed =
        |revision, body| signing::sign(&author, &cert, id, revision, 1, Some(body)).unwrap();
    let one = signed(1, &first);
    let two = signed(2, &second);
    store
        .cache_complete_body(&peer, &account, &one, &first, std::slice::from_ref(&image))
        .unwrap();
    store.bookmark(&author.user_id(), id).unwrap();
    assert!(
        store
            .set_saved_note(&cert.account_id(), id, "", "first")
            .unwrap()
    );
    assert!(
        !store
            .set_saved_note(&cert.account_id(), id, "", "obsolete")
            .unwrap()
    );
    for expected in [
        ("", Some((1, hex::encode(one.digest)))),
        ("first", Some((2, hex::encode(one.digest)))),
        ("first", Some((1, hex::encode(two.digest)))),
    ] {
        assert!(
            !store
                .remove_saved_if(&cert.account_id(), id, Some(expected))
                .unwrap()
        );
    }
    assert_eq!(
        store
            .saved_post(&cert.account_id(), id)
            .unwrap()
            .unwrap()
            .note,
        "first"
    );
    store
        .cache_summaries(&peer, &account, std::slice::from_ref(&two))
        .unwrap();
    let mut corrupt = image.clone();
    corrupt[0] ^= 1;
    assert!(
        store
            .cache_complete_body(&peer, &account, &two, &second, &[corrupt])
            .is_err()
    );
    assert!(
        store
            .cache_complete_body(&peer, &account, &two, &second, &[])
            .is_err()
    );
    let saved = || {
        store
            .saved_post(&cert.account_id(), id)
            .unwrap()
            .unwrap()
            .body
            .unwrap()
    };
    assert_eq!(saved(), first);
    store
        .cache_complete_body(&peer, &account, &two, &second, std::slice::from_ref(&image))
        .unwrap();
    assert_eq!(saved(), second);
    store.clear_reader_cache().unwrap();
    assert_eq!(store.replica_images(&saved()).unwrap(), vec![image]);
    assert!(
        store
            .remove_saved_if(
                &cert.account_id(),
                id,
                Some(("first", Some((2, hex::encode(two.digest)))))
            )
            .unwrap()
    );
    assert!(store.replica_images(&second).is_err());
}

#[test]
fn legacy_literal_envelope_stays_plain_in_reader_and_favorite_after_index_advances() {
    use mesh_talk_protocol::forum::{MARKDOWN_PREFIX, is_signed_markdown, signed_image_manifest};
    let root = tempfile::tempdir().unwrap();
    let reader = open(root.path());
    let store = &reader.forum_store;
    let author = DeviceIdentity::generate();
    let peer = author.public().ed25519_pub;
    let cert = Account::generate().certify(&peer);
    let body = format!("{MARKDOWN_PREFIX}{} 100\n\n# literal", "aa".repeat(32));
    let plain = signing::sign_content(&author, &cert, [5; 16], 1, 11, Some(&body), false).unwrap();
    let rich = signing::sign_content(&author, &cert, [5; 16], 1, 11, Some(&body), true).unwrap();
    assert_ne!(rich.digest, plain.digest);
    assert!(!is_signed_markdown(&plain, &body));
    assert_eq!(signed_image_manifest(&plain, &body), Some(vec![]));
    store
        .cache_complete_body(&peer, &cert.account_ed25519_pub, &plain, &body, &[])
        .unwrap();
    store.bookmark(&author.user_id(), plain.post_id).unwrap();
    let next = signing::sign(&author, &cert, [5; 16], 2, 11, Some("new")).unwrap();
    store
        .cache_summaries(&peer, &cert.account_ed25519_pub, &[next])
        .unwrap();
    let old = reader
        .nearby_favorite(&cert.account_id(), plain.post_id)
        .unwrap()
        .unwrap();
    assert!(!old.markdown && old.images.is_empty());
    assert_eq!(old.body.as_deref(), Some(body.as_str()));
    let cached = store
        .entry(&author.user_id(), plain.post_id)
        .unwrap()
        .unwrap();
    assert!(!cached.markdown);
    assert_eq!(cached.body.as_deref(), Some(body.as_str()));
}

#[test]
fn forum_workspace_reopens_and_orders_before_paging() {
    let root = tempfile::tempdir().unwrap();
    let node = open(root.path());
    node.nearby_replace_draft(None, Some(r#"{"text":"private"}"#))
        .unwrap();
    assert!(node.nearby_replace_draft(None, Some("{}")).is_err());
    assert!(
        node.nearby_replace_draft(None, Some(&"a".repeat(660000)))
            .is_err()
    );
    let author = DeviceIdentity::generate();
    let peer = author.public().ed25519_pub;
    let cert = Account::generate().certify(&peer);
    let entries = (1..=130)
        .map(|id| {
            signing::sign(
                &author,
                &cert,
                [id; 16],
                1,
                131 - u64::from(id),
                Some("entry"),
            )
            .unwrap()
        })
        .collect::<Vec<_>>();
    let mut expected = entries.clone();
    expected.sort_by_key(|s| std::cmp::Reverse((s.updated_at_ms, s.post_id)));
    for batch in entries.chunks(32) {
        node.forum_store
            .cache_summaries(&peer, &cert.account_ed25519_pub, batch)
            .unwrap();
    }
    node.nearby_write(None, None, Some("mine")).unwrap();
    node.nearby_mark_read(&cert.account_id(), [1; 16], 1)
        .unwrap();
    node.close_profile().unwrap();
    let reopened = open(root.path());
    let workspace = reopened.nearby_workspace().unwrap();
    assert_eq!(workspace.draft.as_deref(), Some(r#"{"text":"private"}"#));
    assert_eq!(
        workspace.seen,
        vec![(cert.account_id(), hex::encode([1; 16]), 1)]
    );
    let store = &reopened.forum_store;
    let (first, more) = store.board_page(0, true, Some(&cert.account_id())).unwrap();
    assert!(more);
    assert_eq!(first.len(), 128);
    assert_eq!(first[0].summary.post_id, expected[0].post_id);
    let (last, more) = store
        .board_page(128, true, Some(&cert.account_id()))
        .unwrap();
    assert!(!more);
    assert_eq!(last.len(), 2);
    assert_eq!(last[0].summary.post_id, expected[128].post_id);
    let id = expected[128].post_id;
    let (anchor, more) = store
        .board_selection(0, true, Some(&cert.account_id()), Some(id))
        .unwrap();
    assert!(!more);
    assert_eq!(anchor.len(), 1);
    assert_eq!(anchor[0].summary.post_id, id);
    assert!(
        store
            .board_selection(0, true, Some("another"), Some(id))
            .unwrap()
            .0
            .is_empty()
    );
    assert!(
        store
            .board_page(0, true, None)
            .unwrap()
            .0
            .iter()
            .any(|p| p.owned)
    );
    reopened
        .nearby_replace_draft(workspace.draft.as_deref(), None)
        .unwrap();
    assert!(reopened.nearby_workspace().unwrap().draft.is_none());
}

#[test]
fn forum_workspace_migrates_sharing_and_evicts_oldest_read_marker() {
    let root = tempfile::tempdir().unwrap();
    let node = open(root.path());
    let store = &node.forum_store;
    assert!(!store.hosting().unwrap());
    store.set_sharing_scope(ForumSharingScope::Lan).unwrap();
    node.nearby_write(None, None, Some("legacy")).unwrap();
    store
        .write(|db| {
            db.execute_batch(
                "DROP TABLE nearby_forum_hosting;
            UPDATE nearby_forum_original SET forum_updated=NULL,publisher=NULL,local_signer=NULL;",
            )?;
            workspace::initialize(db)?;
            db.execute(
                "WITH RECURSIVE ids(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM ids WHERE n<2048)
            INSERT INTO nearby_forum_seen(account,device,author,id,revision)
            SELECT ?1,?2,printf('author%d',n),zeroblob(16),1 FROM ids",
                params![store.account, store.device],
            )?;
            Ok(())
        })
        .unwrap();
    assert!(store.hosting().unwrap());
    store.set_hosting(false).unwrap();
    assert_eq!(store.page_for_reader(None, true).unwrap().len(), 1);
    store.mark_read("author1", [0; 16], 2).unwrap();
    store.mark_read("new", [1; 16], 1).unwrap();
    let (_, seen) = store.workspace().unwrap();
    assert_eq!(seen.len(), 2048);
    assert_eq!(seen[0].0, "author3");
    assert_eq!(seen[2046].2, 2);
    assert_eq!(seen[2047].0, "new");
}

#[test]
fn forum_disabling_carry_bounds_inactive_records() {
    let root = tempfile::tempdir().unwrap();
    let node = open(root.path());
    let store = &node.forum_store;
    store.write(|db| {
        let mut stmt = db.prepare("INSERT INTO nearby_forum_carry(account,device,author,id,enabled) VALUES(?1,?2,?3,?4,?5)")?;
        for n in 0u128..=2048 {
            stmt.execute(params![store.account,store.device,[7u8;32],n.to_be_bytes(),n==2048])?;
        }
        Ok(())
    }).unwrap();
    store
        .disable_carry(&[7; 32], 2048u128.to_be_bytes())
        .unwrap();
    let counts: (i64, i64) = store
        .read(|db| {
            Ok(db.query_row(
                "SELECT count(*),sum(enabled) FROM nearby_forum_carry",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?)
        })
        .unwrap();
    assert_eq!(counts, (2048, 0));
}
