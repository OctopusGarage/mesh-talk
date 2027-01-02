//! Exercise the same encrypted participant writer as a verified inbound page.
//! Every fixture owns a disposable profile. Never resize a user's database.
use super::*;
use std::path::Path;
mod scale;

fn keys(index: u32) -> (DeviceIdentity, Account) {
    // Use the same distinct actors in both fan-out layouts. Each actor is
    // also the supplier, so no carrier can hit its own quota first.
    let seed = |tag: u8| {
        let mut bytes = [tag; 32];
        bytes[..4].copy_from_slice(&index.to_le_bytes());
        bytes
    };
    let key = DeviceIdentity::from_secret_bytes(seed(1), seed(2));
    let account = Account::from_secret_bytes(seed(3));
    (key, account)
}

fn actor_page(grant: &Grant, index: u32) -> Import {
    let (key, account) = keys(index);
    let record = signed(
        &key,
        &account,
        grant,
        Action::Vote {
            liked: true,
            parents: vec![],
        },
    );
    let actor = account.public().ed25519_pub;
    packet(
        Source {
            grant: grant.id(),
            actor,
            sender: actor,
            device: key.public().ed25519_pub,
        },
        Cursor::default(),
        vec![record],
    )
}

fn disk_full(error: &LogError) -> bool {
    let mut cause: Option<&(dyn std::error::Error + 'static)> = Some(error);
    while let Some(err) = cause {
        if let Some(driver) = err.downcast_ref::<rusqlite::Error>() {
            return driver.sqlite_error_code() == Some(rusqlite::ErrorCode::DiskFull);
        }
        cause = err.source();
    }
    false
}

fn recover(root: &Path, grant: &Grant, page: &Import, accepted: u32) {
    // SQLITE_FULL can force an automatic rollback. Reopen even if SQLite
    // already retired the transaction and the profile owner failed closed.
    let node = open(root);
    let store = &node.forum_store;
    let likes = || {
        store
            .discussion_snapshot(grant.post)
            .unwrap()
            .unwrap()
            .known_likes
    };
    assert_eq!(likes(), accepted);
    assert_eq!(store.peer_since(page.source).unwrap().0, Cursor::default());
    assert_eq!(
        store
            .peer_need(page.source, page.expected, &page.page)
            .unwrap(),
        page.needed
    );
    assert_eq!(
        store.merge_peer(page, || true).unwrap(),
        (page.page.tip, true)
    );
    assert_eq!(likes(), accepted + 1);
    assert_eq!(store.peer_since(page.source).unwrap().0, page.page.tip);
    assert!(store.merge_peer(page, || true).is_err());
    assert_eq!(likes(), accepted + 1);
}

#[cfg(target_os = "macos")]
fn exhaust_volume(root: &Path) -> tempfile::NamedTempFile {
    use std::io::{ErrorKind, Write};
    // Only the rehearsal script's dedicated small disk image. Even if a
    // larger drive is passed by mistake, never write more than 49 MiB.
    use std::os::unix::fs::MetadataExt;
    let volume = root.parent().unwrap();
    assert_ne!(
        volume.metadata().unwrap().dev(),
        volume.parent().unwrap().metadata().unwrap().dev()
    );
    assert!(volume.join(".forum-test-volume").is_file());
    let mut fill = tempfile::NamedTempFile::new_in(root).unwrap();
    for _ in 0..49 * 16 {
        if let Err(error) = fill.write_all(&[0x5a; 65536]) {
            assert_eq!(error.kind(), ErrorKind::StorageFull);
            // Consume tail fragments left after a failed block allocation.
            for _ in 0..16 {
                if let Err(error) = fill.write_all(&[0x5a; 4096]) {
                    assert_eq!(error.kind(), ErrorKind::StorageFull);
                    return fill;
                }
            }
            break;
        }
    }
    panic!("expected ENOSPC on isolated test volume");
}

#[test]
fn sqlite_full_withholds_receipt_and_retries_after_reopen() {
    #[cfg(target_os = "macos")]
    let volume = std::env::var_os("MESH_TALK_FORUM_FULL_VOLUME");
    #[cfg(not(target_os = "macos"))]
    let volume: Option<std::ffi::OsString> = None;
    let root = match &volume {
        Some(dir) => tempfile::tempdir_in(dir).unwrap(),
        None => tempfile::tempdir().unwrap(),
    };
    let node = open(root.path());
    let grant = create(&node, 1);
    let store = &node.forum_store;
    let first = actor_page(&grant, 0);
    store.merge_peer(&first, || true).unwrap();
    #[cfg(target_os = "macos")]
    let filler = volume.as_ref().map(|_| exhaust_volume(root.path()));
    if volume.is_none() {
        store
            .read(|db| {
                let pages: i64 = db.query_row("PRAGMA main.page_count", [], |r| r.get(0))?;
                let limit: i64 =
                    db.query_row(&format!("PRAGMA main.max_page_count={pages}"), [], |r| {
                        r.get(0)
                    })?;
                assert_eq!(limit, pages);
                Ok(())
            })
            .unwrap();
    }
    let mut signal = store.discussion_views.subscribe();
    for index in 1..=256 {
        let next = actor_page(&grant, index);
        signal.borrow_and_update();
        if let Err(error) = store.merge_peer(&next, || true) {
            assert!(disk_full(&error), "{error:?}");
            assert!(!signal.has_changed().unwrap());
            #[cfg(target_os = "macos")]
            drop(filler);
            drop(node);
            recover(root.path(), &grant, &next, index);
            println!(
                "forum_p5 phase=disk_full isolated_volume={} previous={index} recovered=1",
                volume.is_some()
            );
            return;
        }
    }
    panic!("encrypted database did not reach its test page limit");
}

#[test]
fn unchanged_carried_prefix_requires_complete_matching_evidence_without_a_checkpoint() {
    let root = tempfile::tempdir().unwrap();
    let node = open(root.path());
    let grant = create(&node, 1);
    let store = &node.forum_store;
    let page = actor_page(&grant, 1);
    store.merge_peer(&page, || true).unwrap();
    // A different carrier has no receipt. The local actor journal can
    // establish exact short coverage without inserting another checkpoint.
    let source = Source {
        sender: [83; 32],
        device: [84; 32],
        ..page.source
    };
    assert_eq!(store.peer_since(source).unwrap().0, Cursor::default());
    let tip = page.page.tip;
    let before = store.storage.database().successful_write_commits();
    assert!(store.has_carried_prefix(source, tip).unwrap());
    let mut divergent = tip;
    divergent.prefix[0] ^= 1;
    assert!(!store.has_carried_prefix(source, divergent).unwrap());
    assert_eq!(store.storage.database().successful_write_commits(), before);
    store
        .write(|db| {
            db.execute(
                "DELETE FROM forum_action WHERE account=?1 AND id=?2",
                params![store.account, page.needed[0]],
            )?;
            Ok(())
        })
        .unwrap();
    assert!(!store.has_carried_prefix(source, tip).unwrap());

    let key = DeviceIdentity::generate();
    let actor = Account::generate();
    let comment = signed(
        &key,
        &actor,
        &grant,
        Action::Comment {
            reply_to: None,
            digest: Sha256::digest(b"late").into(),
        },
    );
    let source = Source {
        actor: actor.public().ed25519_pub,
        ..source
    };
    let tip = Cursor::default().next(comment.id()).unwrap();
    merge(store, &comment, None).unwrap();
    assert!(!store.has_carried_prefix(source, tip).unwrap());
    merge(store, &comment, Some("late")).unwrap();
    assert!(store.has_carried_prefix(source, tip).unwrap());
}
