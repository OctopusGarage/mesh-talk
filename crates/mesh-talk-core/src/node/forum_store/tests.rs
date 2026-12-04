use super::*;
use crate::{identity::account::Account, node::Node};
use std::path::Path;
use tokio::sync::mpsc;

fn open(root: &Path) -> Arc<Node> {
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
fn author_reopens_and_serializes_edits_and_terminal_retries() {
    let root = tempfile::tempdir().unwrap();
    let node = open(root.path());
    let cert = node.account.certify(&node.identity.public().ed25519_pub);
    let store = &node.forum_store;
    assert!(!store.sharing().unwrap());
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
    store.set_sharing(true).unwrap();
    node.close_profile().unwrap();
    let node = open(root.path());
    let store = &node.forum_store;
    let cold_start = std::time::Instant::now();
    let (snapshot, more) = store.snapshot_page(0).unwrap();
    let elapsed = cold_start.elapsed();
    assert!(!more);
    assert_eq!(snapshot[0].summary, s);
    eprintln!("reopened author store, first snapshot, one original: {elapsed:?}");
    assert!(store.sharing().unwrap());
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
            .cache(&peer, &issuer, &sign(2, Some("conflict")), None)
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
    let conflict = [sign(1, 2, "edit"), sign(2, 1, "different")];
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
