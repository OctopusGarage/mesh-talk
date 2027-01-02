use super::*;
use mesh_talk_protocol::forum::discussion::selective::relay::{Kind, PAGE_IDS, Page};
use rusqlite::StatementStatus;

#[test]
fn private_saves_do_not_expand_empty_relay_seeks() {
    use super::super::relay::{RELAY_ENABLED, RELAY_OFFERS, RELAY_PAGE};
    let root = tempfile::tempdir().unwrap();
    let node = open(root.path());
    let s = &node.forum_store;
    let g = create(&node, 1);
    s.choose_selective(g.post, g.id(), true, true, || true)
        .unwrap();
    let id = g.id();
    s.write(|db| {
        // Synthetic private rows exercise index selection only.
        db.execute(
            "WITH RECURSIVE seq(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM seq WHERE n<4096)
          INSERT INTO forum_selective_item(account,grant_id,id,actor,header,body,cost,reserve)
          SELECT ?1,?2,randomblob(32),?3,x'00','',0,0 FROM seq",
            params![s.account, id, [4u8; 32]],
        )?;
        db.execute(
            "INSERT INTO forum_selective_pin SELECT account,?2,grant_id,id,0
          FROM forum_selective_item WHERE account=?1",
            params![s.account, s.device],
        )?;
        for analyzed in [false, true] {
            if analyzed {
                db.execute_batch("ANALYZE")?;
            }
            for (sql, args) in [
                (RELAY_ENABLED, params![s.account, s.device]),
                (RELAY_OFFERS, params![s.account, s.device, 256]),
                (
                    RELAY_PAGE,
                    params![s.account, id, s.device, true, [0u8; 32], 257],
                ),
            ] {
                let mut statement = db.prepare(sql)?;
                let mut rows = statement.query(args)?;
                while rows.next()?.is_some() {}
                drop(rows);
                let steps = statement.get_status(StatementStatus::VmStep);
                assert!(steps < 500, "analyzed={analyzed}, steps={steps}, sql={sql}");
                assert_eq!(statement.get_status(StatementStatus::Sort), 0);
            }
        }
        Ok(())
    })
    .unwrap();
}

async fn queued(store: &ForumStore) -> bool {
    tokio::select! {
        biased;
        _ = store.selective_work.notified() => true,
        _ = std::future::ready(()) => false,
    }
}

#[tokio::test]
async fn linked_history_stays_private_and_duplicate_closures_still_require_a_signature() {
    let root = tempfile::tempdir().unwrap();
    let node = open(root.path());
    let s = &node.forum_store;
    let g = create(&node, 1);
    let sibling = DeviceIdentity::generate();
    let signer = node.account.certify(&sibling.public().ed25519_pub);
    let text = "linked comment".to_owned();
    let header = g
        .issue_record(
            &sibling,
            signer,
            [2; 16],
            Action::Comment {
                reply_to: None,
                digest: Sha256::digest(text.as_bytes()).into(),
            },
        )
        .unwrap();
    let request = HistoryRequest {
        post: g.post,
        grant: g.id(),
        cursor: Cursor::default(),
    };
    let page = HistoryPage {
        grant: g.id(),
        base: request.cursor,
        entries: vec![(header.id(), Evidence::Live { header, text })],
    };
    assert!(
        s.merge_selective_history(sibling.public().ed25519_pub, &request, &page, || true)
            .unwrap()
    );
    assert!(!queued(s).await);
    assert!(s.selective_exports(&g, |_| true).unwrap().is_empty());
    let mut proof = s
        .revise(&node.identity, &cert(&node), g.post.id, 1, None)
        .unwrap();
    assert!(
        s.accept_selective_closure(&g, &proof, false, || true)
            .is_ok()
    );
    proof.signature[0] ^= 1;
    assert!(
        s.accept_selective_closure(&g, &proof, false, || true)
            .is_err()
    );
}

#[tokio::test]
async fn cache_private_save_and_failed_selection_never_wake_the_network() {
    let root = tempfile::tempdir().unwrap();
    let node = open(root.path());
    let s = &node.forum_store;
    assert!(!s.selective_enabled().unwrap());
    let g = create(&node, 1);
    s.choose_selective(g.post, g.id(), false, true, || true)
        .unwrap();
    assert!(!s.selective_enabled().unwrap());
    let (body, removal) = pair(&g, 1);
    let id = body.header().id();
    assert!(
        s.import_selective_if([19; 32], &body, true, || true)
            .is_err()
    );
    s.import_selective([19; 32], &body, || true).unwrap();
    choice(s, &g, id, Retention::Saved);
    s.stop_selective(g.id(), id, true, || true).unwrap();
    let calls = std::cell::Cell::new(0);
    assert!(
        s.retain_selective(
            g.post,
            g.id(),
            id,
            s.relay_epoch(),
            Retention::Relay,
            || {
                calls.set(calls.get() + 1);
                calls.get() == 1
            }
        )
        .is_err()
    );
    assert!(!queued(s).await);
    assert!(!s.selective_enabled().unwrap());
    assert!(s.selective_exports(&g, |_| true).unwrap().is_empty());

    choice(s, &g, id, Retention::Relay);
    assert!(queued(s).await);
    assert!(s.selective_enabled().unwrap());
    choice(s, &g, id, Retention::Relay);
    assert!(!s.import_selective([20; 32], &body, || true).unwrap());
    assert!(!queued(s).await);
    assert!(
        s.import_selective_if([20; 32], &removal, true, || true)
            .unwrap()
    );
    assert!(queued(s).await);
    assert_eq!(
        s.relay_page(&g, Some(Kind::Removals), None, PAGE_IDS, |_| true)
            .unwrap()
            .page
            .ids,
        vec![id]
    );
    s.stop_selective(g.id(), id, false, || true).unwrap();
    assert!(queued(s).await);
    assert!(!s.selective_enabled().unwrap());
}

#[test]
fn known_live_targets_take_priority_and_terminal_targets_are_never_requested() {
    let root = tempfile::tempdir().unwrap();
    let node = open(root.path());
    let s = &node.forum_store;
    let g = create(&node, 1);
    let mut rows: Vec<_> = (1..=7).map(|i| pair(&g, i)).collect();
    rows.sort_by_key(|(item, _)| item.header().id());
    let mut page = Page {
        kind: Kind::Replacements,
        ids: rows.iter().map(|(item, _)| item.header().id()).collect(),
    };
    s.import_selective([18; 32], &rows[0].1, || true).unwrap();
    s.import_selective([18; 32], &rows[6].0, || true).unwrap();
    assert_eq!(s.relay_need(&g, &page, false).unwrap(), vec![6]);
    s.import_selective([18; 32], &rows[6].1, || true).unwrap();
    assert!(s.relay_need(&g, &page, false).unwrap().is_empty());
    for kind in [Kind::Removals, Kind::Live] {
        page.kind = kind;
        assert_eq!(s.relay_need(&g, &page, false).unwrap(), vec![1, 2, 3, 4]);
    }
}

#[test]
fn a_fully_filtered_prefix_has_only_a_supplier_local_continuation() {
    let root = tempfile::tempdir().unwrap();
    let node = open(root.path());
    let s = &node.forum_store;
    let g = create(&node, 1);
    let (body, _) = pair(&g, 1);
    let id = body.header().id();
    let visible = body.header().signer.account_ed25519_pub;
    s.import_selective([19; 32], &body, || true).unwrap();
    choice(s, &g, id, Retention::Relay);
    // Index-only fixture: no synthetic header may ever be opened or sent.
    let mut key = [0u8; 32];
    s.write(|db| {
        for i in 1..=2*PAGE_IDS {
            key[30..].copy_from_slice(&(i as u16).to_be_bytes());
            db.execute("INSERT INTO forum_selective_item(account,grant_id,id,actor,header,body,cost,reserve)
              VALUES(?1,?2,?3,?4,x'00','',0,0)", params![s.account,g.id(),key,[4u8;32]])?;
            db.execute("INSERT INTO forum_selective_pin VALUES(?1,?2,?3,?4,1)",params![s.account,s.device,g.id(),key])?;
        }
        Ok(())
    }).unwrap();
    let first = s
        .relay_page(&g, Some(Kind::Live), None, PAGE_IDS, |actor| {
            actor == visible
        })
        .unwrap();
    assert!(first.page.ids.is_empty());
    assert_eq!(first.next, Some(key));
    let last = s
        .relay_page(&g, Some(Kind::Live), first.next, PAGE_IDS, |actor| {
            actor == visible
        })
        .unwrap();
    assert_eq!(last.page.ids, vec![id]);
    assert_eq!(last.next, None);
    assert_eq!(
        s.relay_items(&g, &last.page, &[0], |actor| actor == visible)
            .unwrap(),
        vec![body]
    );
}
