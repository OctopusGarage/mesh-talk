use super::super::exchange::{Evidence, Inventory};
use super::*;
mod limits;

fn packet(source: Source, base: Cursor, records: Vec<Record>) -> Import {
    let ids = records.iter().map(Record::id).collect::<Vec<_>>();
    let tip = ids
        .iter()
        .fold(base, |cursor, id| cursor.next(*id).unwrap());
    Import {
        source,
        expected: base,
        repair: None,
        page: Inventory {
            base,
            tip,
            ids: ids.clone(),
            priority: vec![],
        },
        needed: ids,
        rows: records
            .into_iter()
            .map(|record| Evidence {
                record,
                body: None,
                counterpart: None,
            })
            .collect(),
    }
}

#[test]
fn invalid_incomplete_and_aborted_pages_preserve_durable_coverage() {
    let root = tempfile::tempdir().unwrap();
    let n = open(root.path());
    let g = create(&n, 1);
    let s = &n.forum_store;
    let key = DeviceIdentity::generate();
    let actor = Account::generate();
    let source = Source {
        grant: g.id(),
        actor: actor.public().ed25519_pub,
        sender: actor.public().ed25519_pub,
        device: key.public().ed25519_pub,
    };
    let first = signed(
        &key,
        &actor,
        &g,
        Action::Vote {
            liked: true,
            parents: vec![],
        },
    );
    let cancel = signed(
        &key,
        &actor,
        &g,
        Action::Vote {
            liked: false,
            parents: vec![first.id()],
        },
    );
    let initial = Cursor::default();
    let check_empty = || {
        assert_eq!(s.peer_since(source).unwrap(), (initial, None));
        let view = s.discussion_snapshot(g.post).unwrap().unwrap();
        assert_eq!((view.known_likes, view.unresolved), (0, 0));
    };
    let mut invalid = packet(source, initial, vec![first.clone(), cancel.clone()]);
    invalid.rows[1].record.nonce[0] ^= 1;
    assert!(s.merge_peer(&invalid, || true).is_err());
    check_empty();
    let mut truncated = packet(source, initial, vec![first.clone()]);
    truncated.rows.clear();
    assert!(s.merge_peer(&truncated, || true).is_err());
    check_empty();
    let gap = packet(source, initial, vec![cancel.clone()]);
    assert!(s.merge_peer(&gap, || true).is_err());
    check_empty();
    let forged = signed(
        &key,
        &Account::generate(),
        &g,
        Action::Vote {
            liked: true,
            parents: vec![],
        },
    );
    assert!(
        s.merge_peer(&packet(source, initial, vec![forged]), || true)
            .is_err()
    );
    check_empty();
    let page = packet(source, initial, vec![first.clone()]);
    let allowed = std::cell::Cell::new(true);
    assert!(s.merge_peer(&page, || allowed.replace(false)).is_err());
    check_empty();
    // A full profile cannot admit the positive page or its receipt.
    s.write(|db| {
        db.execute(
            "UPDATE forum_usage SET used=used+?1 WHERE account=?2",
            params![56 * 1024 * 1024, s.account],
        )?;
        Ok(())
    })
    .unwrap();
    assert!(s.merge_peer(&page, || true).is_err());
    check_empty();
    s.write(|db| {
        db.execute(
            "UPDATE forum_usage SET used=used-?1 WHERE account=?2",
            params![56 * 1024 * 1024, s.account],
        )?;
        Ok(())
    })
    .unwrap();
    let (cursor, _) = s.merge_peer(&page, || true).unwrap();
    assert_eq!(s.peer_since(source).unwrap().0, cursor);
    assert!(s.merge_peer(&page, || true).is_err());
    assert_eq!(
        s.discussion_snapshot(g.post).unwrap().unwrap().known_likes,
        1
    );
    let (end, _) = s
        .merge_peer(&packet(source, cursor, vec![cancel]), || true)
        .unwrap();
    assert_eq!(end.ordinal, 2);
    assert_eq!(
        s.discussion_snapshot(g.post).unwrap().unwrap().known_likes,
        0
    );
    // Losing a checkpoint (even after a lost receipt) requests only missing ID bytes.
    s.write(|db| {
        db.execute("DELETE FROM forum_peer_cursor", [])?;
        Ok(())
    })
    .unwrap();
    assert!(s.peer_need(source, initial, &page.page).unwrap().is_empty());
    assert_eq!(
        s.inventory(&g.id(), &s.account, initial, None).unwrap().ids,
        Vec::<Id>::new()
    );
}

#[test]
fn direct_export_is_pinned_and_author_withdrawal_precedes_late_rows() {
    let root = tempfile::tempdir().unwrap();
    let n = open(root.path());
    let g = create(&n, 1);
    let s = &n.forum_store;
    let api = n.discussion_session().unwrap();
    let id = api
        .write(
            g.post,
            [1; 16],
            &DiscussionIntent::Comment {
                reply_to: None,
                text: "private after delete".into(),
            },
        )
        .unwrap();
    let page = s
        .inventory(&g.id(), &s.account, Cursor::default(), None)
        .unwrap();
    assert!(
        s.export_evidence(&g.id(), &s.account, &page, &[[1; 32]])
            .is_err()
    );
    assert!(
        s.export_evidence(&g.id(), &s.account, &page, &[id, id])
            .is_err()
    );
    api.write(g.post, [2; 16], &DiscussionIntent::Delete { target: id })
        .unwrap();
    let rows = s
        .export_evidence(&g.id(), &s.account, &page, &[id])
        .unwrap();
    assert!(rows[0].counterpart.is_some() && rows[0].body.is_none());
    let cert = n.account.certify(&n.identity.public().ed25519_pub);
    let created = s.record(g.post.id).unwrap().unwrap().0.created_at_ms;
    let other = signing::sign(&n.identity, &cert, [4; 16], 2, created, None).unwrap();
    assert!(s.accept_closure(&g.id(), &other, || true).is_err());
    let closed = signing::sign(&n.identity, &cert, g.post.id, 2, created, None).unwrap();
    assert!(s.accept_closure(&g.id(), &closed, || false).is_err());
    assert_eq!(
        api.snapshot(g.post).unwrap().unwrap().state,
        DiscussionState::Active
    );
    api.set_choices(
        g.post,
        DiscussionChoices {
            carry: true,
            ..ENABLED
        },
    )
    .unwrap();
    let api = n.discussion_session().unwrap();
    s.accept_closure(&g.id(), &closed, || true).unwrap();
    assert_eq!(
        api.snapshot(g.post).unwrap().unwrap().state,
        DiscussionState::Closed
    );
    assert!(
        s.export_evidence(&g.id(), &s.account, &page, &[id])
            .is_err()
    );
    assert!(s.offer_candidates(None).unwrap().is_empty());
    assert!(s.exchange_enabled().unwrap());
    assert_eq!(
        s.exchange_access(&g.id()).unwrap().unwrap().closure,
        Some(closed)
    );
    api.set_choices(g.post, DiscussionChoices::default())
        .unwrap();
    assert!(!s.exchange_enabled().unwrap());
    assert!(s.exchange_access(&g.id()).unwrap().is_none());
}

#[test]
fn carried_actor_identity_coverage_and_sender_budget_are_independent() {
    let dir = tempfile::tempdir().unwrap();
    let node = open(dir.path());
    let g = create(&node, 3);
    let store = &node.forum_store;
    let signer = Account::generate();
    let key = DeviceIdentity::generate();
    let source = Source {
        grant: g.id(),
        actor: signer.public().ed25519_pub,
        sender: [7; 32],
        device: [8; 32],
    };
    let base = Cursor::default();
    let action = Action::Vote {
        liked: true,
        parents: vec![],
    };
    let op = signed(&key, &signer, &g, action.clone());
    let impostor = signed(&key, &Account::generate(), &g, action.clone());
    assert!(
        store
            .merge_peer(&packet(source, base, vec![impostor]), || true)
            .is_err()
    );
    let page = packet(source, base, vec![op.clone()]);
    let (tip, changed) = store.merge_peer(&page, || true).unwrap();
    assert!(changed);
    assert_eq!(store.peer_since(source).unwrap().0, tip);
    for sender in [source.actor, [9; 32]] {
        let other = Source { sender, ..source };
        assert_eq!(store.peer_since(other).unwrap().0, base);
        assert!(store.peer_need(other, base, &page.page).unwrap().is_empty());
        let mut replay = packet(other, base, vec![op.clone()]);
        replay.rows.clear();
        replay.needed.clear();
        assert_eq!(store.merge_peer(&replay, || true).unwrap(), (tip, false));
    }
    store
        .write(|db| {
            db.execute(
                "UPDATE forum_sender_usage SET used=8388608 WHERE sender=?1",
                [source.sender],
            )?;
            Ok(())
        })
        .unwrap();
    let another = Account::generate();
    let alternate = Source {
        actor: another.public().ed25519_pub,
        device: [11; 32],
        ..source
    };
    let fresh = signed(&key, &another, &g, action);
    let mut page = packet(alternate, base, vec![fresh]);
    assert!(store.merge_peer(&page, || true).is_err());
    assert_eq!(store.peer_since(alternate).unwrap().0, base);
    assert_eq!(
        store
            .discussion_snapshot(g.post)
            .unwrap()
            .unwrap()
            .known_likes,
        1
    );
    page.source.sender = [10; 32];
    assert!(store.merge_peer(&page, || true).unwrap().1);
    assert_eq!(
        store
            .discussion_snapshot(g.post)
            .unwrap()
            .unwrap()
            .known_likes,
        2
    );
}

#[test]
fn carried_history_rebuilds_parent_first_and_cannot_enter_own_export() {
    let dir = tempfile::tempdir().unwrap();
    let node = open(dir.path());
    let g = create(&node, 4);
    let store = &node.forum_store;
    let signer = Account::generate();
    let key = DeviceIdentity::generate();
    let actor = signer.public().ed25519_pub;
    let grant = g.id();
    let first = signed(
        &key,
        &signer,
        &g,
        Action::Vote {
            liked: true,
            parents: vec![],
        },
    );
    let cancel = signed(
        &key,
        &signer,
        &g,
        Action::Vote {
            liked: false,
            parents: vec![first.id()],
        },
    );
    merge(store, &cancel, None).unwrap();
    merge(store, &first, None).unwrap();
    let base = Cursor::default();
    assert!(store.inventory(&grant, &actor, base, None).is_err());
    assert!(store.carried_streams(&grant, &[5; 32], None).is_err());
    let choices = DiscussionChoices {
        carry: true,
        ..ENABLED
    };
    store.choose_discussion(&grant, choices, || true).unwrap();
    let page = store.inventory(&grant, &actor, base, None).unwrap();
    assert_eq!(page.ids, [first.id(), cancel.id()]);
    // Simulate pre-carry storage, where only local records had an export order.
    store
        .write(|db| {
            db.execute("DELETE FROM forum_journal", [])?;
            Ok(())
        })
        .unwrap();
    assert_eq!(
        store.carried_streams(&grant, &[5; 32], None).unwrap(),
        (vec![(actor, page.tip)], false)
    );
    assert_eq!(store.inventory(&grant, &actor, base, None).unwrap(), page);
    assert!(
        store
            .carried_streams(&grant, &actor, None)
            .unwrap()
            .0
            .is_empty()
    );
    assert!(
        store
            .inventory(&grant, &store.account, base, None)
            .unwrap()
            .ids
            .is_empty()
    );
    assert!(store.history_page(&grant, base).unwrap().records.is_empty());
    assert_eq!(
        store
            .export_evidence(&grant, &actor, &page, &page.ids)
            .unwrap()[1]
            .record,
        cancel
    );
    store.choose_discussion(&grant, ENABLED, || true).unwrap();
    assert!(
        store
            .export_evidence(&grant, &actor, &page, &page.ids)
            .is_err()
    );
}
