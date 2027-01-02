use super::*;

#[test]
fn a_late_foreign_parent_cannot_block_removal_of_a_known_reply() {
    let root = tempfile::tempdir().unwrap();
    let node = open(root.path());
    let s = &node.forum_store;
    let g = create(&node, 1);
    let other = create(&node, 2);
    let (parent, _) = pair(&other, 3);
    let refer = Some(parent.header().id());
    let (reply, removal) = reply_pair(&g, 4, refer);
    let id = reply.header().id();
    s.import_selective([19; 32], &reply, || true).unwrap();
    choice(s, &g, id, Retention::Relay);
    s.import_selective([20; 32], &parent, || true).unwrap();
    let page = s.selective_comments(g.post, &g.id(), None).unwrap();
    assert_eq!(page.comments.len(), 1);
    assert_eq!(page.comments[0].reply_to, refer);
    assert!(page.comments[0].parent.is_none());
    let (late, _) = reply_pair(&g, 5, refer);
    let before = usage(s);
    assert!(s.import_selective([21; 32], &late, || true).is_err());
    assert_eq!(usage(s), before);
    assert!(s.import_selective([22; 32], &removal, || true).unwrap());
    assert!(!s.import_selective([23; 32], &reply, || true).unwrap());
    assert_eq!(
        s.selective_item(g.post, g.id(), id).unwrap().evidence,
        removal
    );
    assert_eq!(s.selective_exports(&g, |_| true).unwrap(), vec![id]);
    assert_eq!(s.trim_selective(|| true).unwrap(), 1);
    s.stop_selective(g.id(), id, false, || true).unwrap();
    assert!(s.selective_exports(&g, |_| true).unwrap().is_empty());
    assert!(!s.import_selective([24; 32], &reply, || true).unwrap());
}

#[test]
fn local_removal_failure_cannot_republish_a_body_after_reopen() {
    let root = tempfile::tempdir().unwrap();
    let node = open(root.path());
    let s = &node.forum_store;
    let g = create(&node, 1);
    s.choose_selective(g.post, g.id(), true, false, || true)
        .unwrap();
    let comment = DiscussionIntent::Comment {
        reply_to: None,
        text: "authored".into(),
    };
    let target = s
        .write_selective(&node.identity, &cert(&node), &g, [1; 16], &comment, |_| {
            true
        })
        .unwrap();
    let deletion = DiscussionIntent::Delete { target };
    s.write(|db| {
        db.execute_batch(
            "CREATE TEMP TRIGGER fail_receipt BEFORE INSERT ON forum_selective_intent
             BEGIN SELECT RAISE(ABORT,'receipt write failed'); END;",
        )?;
        Ok(())
    })
    .unwrap();
    let before = usage(s);
    assert!(
        s.write_selective(&node.identity, &cert(&node), &g, [2; 16], &deletion, |_| {
            true
        })
        .is_err()
    );
    assert_eq!(usage(s), before);
    node.close_profile().unwrap();
    let node = open(root.path());
    let s = &node.forum_store;
    let request = HistoryRequest {
        post: g.post,
        grant: g.id(),
        cursor: Cursor::default(),
    };
    assert!(s.selective_history(&request).is_err());
    assert!(
        s.write_selective(&node.identity, &cert(&node), &g, [3; 16], &comment, |_| {
            true
        })
        .is_err()
    );
    let retry = || {
        s.write_selective(&node.identity, &cert(&node), &g, [2; 16], &deletion, |_| {
            true
        })
        .unwrap()
    };
    let event = retry();
    assert_eq!(retry(), event);
    let (_, history) = s.selective_history(&request).unwrap();
    assert_eq!(history.entries.len(), 2);
    assert!(
        history
            .entries
            .iter()
            .all(|(_, item)| item.deletion().unwrap().id() == event)
    );
}

#[test]
fn sqlite_full_rolls_back_the_item_and_all_charges_then_retries_after_reopen() {
    let root = tempfile::tempdir().unwrap();
    let node = open(root.path());
    let s = &node.forum_store;
    let g = create(&node, 1);
    let (first, _) = pair(&g, 0);
    let sender = [91; 32];
    s.import_selective(sender, &first, || true).unwrap();
    s.write(|db| {
        let pages: i64 = db.query_row("PRAGMA main.page_count", [], |r| r.get(0))?;
        let limit: i64 = db.query_row(&format!("PRAGMA main.max_page_count={pages}"), [], |r| {
            r.get(0)
        })?;
        assert_eq!(limit, pages);
        Ok(())
    })
    .unwrap();
    let mut signal = s.discussion_views.subscribe();
    for index in 1..=128 {
        let (next, _) = pair(&g, index);
        let before = usage(s);
        signal.borrow_and_update();
        if let Err(error) = s.import_selective(sender, &next, || true) {
            let mut cause: Option<&(dyn std::error::Error + 'static)> = Some(&error);
            let driver = loop {
                let e = cause.expect("expected SQLite error");
                if let Some(driver) = e.downcast_ref::<rusqlite::Error>() {
                    break driver;
                }
                cause = e.source();
            };
            assert_eq!(
                driver.sqlite_error_code(),
                Some(rusqlite::ErrorCode::DiskFull)
            );
            assert!(!signal.has_changed().unwrap());
            drop(node);
            let node = open(root.path());
            let s = &node.forum_store;
            assert_eq!(usage(s), before);
            assert!(
                s.selective_item(g.post, g.id(), next.header().id())
                    .is_err()
            );
            assert!(!s.import_selective(sender, &first, || true).unwrap());
            assert!(s.import_selective(sender, &next, || true).unwrap());
            return;
        }
    }
    panic!("SQLite never reached its test page limit");
}

#[test]
fn blocked_history_does_not_restore_a_known_body_or_advance_progress() {
    let root = tempfile::tempdir().unwrap();
    let node = open(root.path());
    let s = &node.forum_store;
    let g = create(&node, 1);
    s.choose_selective(g.post, g.id(), true, false, || true)
        .unwrap();
    let key = &node.identity;
    let signer = cert(&node);
    let text = "body";
    let live = |nonce| Evidence::Live {
        header: g
            .issue_record(
                key,
                signer.clone(),
                [nonce; 16],
                Action::Comment {
                    reply_to: None,
                    digest: Sha256::digest(text.as_bytes()).into(),
                },
            )
            .unwrap(),
        text: text.into(),
    };
    let first = live(1);
    let target = first.header().id();
    let source = [12; 32];
    let req = HistoryRequest {
        post: g.post,
        grant: g.id(),
        cursor: Cursor::default(),
    };
    let page = HistoryPage {
        grant: g.id(),
        base: req.cursor,
        entries: vec![(target, first.clone())],
    };
    assert!(
        s.merge_selective_history(source, &req, &page, || true)
            .unwrap()
    );
    let req = HistoryRequest {
        cursor: s.selective_progress(g.id(), source).unwrap(),
        ..req
    };
    let deletion = g
        .issue_record(key, signer.clone(), [3; 16], Action::Delete { target })
        .unwrap();
    let second = live(2);
    let proof = Evidence::Removed {
        header: first.header().clone(),
        deletion: Box::new(deletion.clone()),
    };
    let page = HistoryPage {
        grant: g.id(),
        base: req.cursor,
        entries: vec![
            (second.header().id(), second.clone()),
            (deletion.id(), proof.clone()),
        ],
    };
    s.write(|db| {
        db.execute(
            "UPDATE forum_usage SET used=67108864-reserved WHERE account=?1",
            [s.account],
        )?;
        Ok(())
    })
    .unwrap();
    assert!(
        s.merge_selective_history(source, &req, &page, || true)
            .is_err()
    );
    assert_eq!(s.selective_progress(g.id(), source).unwrap(), req.cursor);
    assert_eq!(
        s.selective_item(g.post, g.id(), target).unwrap().evidence,
        proof
    );
    assert!(
        s.selective_item(g.post, g.id(), second.header().id())
            .is_err()
    );
    s.write(|db| {
        db.execute(
            "UPDATE forum_usage SET used=used-16777216 WHERE account=?1",
            [s.account],
        )?;
        Ok(())
    })
    .unwrap();
    assert!(
        s.merge_selective_history(source, &req, &page, || true)
            .unwrap()
    );
    assert_eq!(s.selective_progress(g.id(), source).unwrap().ordinal, 3);
}
