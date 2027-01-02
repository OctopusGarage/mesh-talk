use super::*;
use crate::node::forum_store::carry;

fn reviewed(s: &ForumStore) -> (SelectiveGrant, RelayChange) {
    let key = DeviceIdentity::generate();
    let cert = Account::generate().certify(&key.public().ed25519_pub);
    let post = signing::sign(&key, &cert, [1; 16], 1, 42, Some("shared post")).unwrap();
    let grant = SelectiveGrant::issue(&key, &post, Audience::Lan).unwrap();
    s.accept_carry(&post, &key.sign(&carry::permission(&post)), "first")
        .unwrap();
    s.cache(
        &cert.device_ed25519_pub,
        &cert.account_ed25519_pub,
        &post,
        Some("shared post"),
    )
    .unwrap();
    s.join_selective(&grant, || true).unwrap();
    let (comment, _) = pair(&grant, 3);
    s.import_selective([7; 32], &comment, || true).unwrap();
    let choice = PostSelection {
        device: key.user_id(),
        revision: 1,
        ticket: s.snapshot().unwrap()[0].carry_ticket.unwrap(),
    };
    assert_eq!(s.review_post_bytes(grant.post, &choice).unwrap(), 11);
    (
        grant,
        RelayChange {
            target: comment.header().id(),
            intent: [5; 16],
            expected: Retention::Cached,
            generation: s.relay_epoch(),
            desired: Retention::Relay,
            also_post: Some(choice),
        },
    )
}

#[test]
fn paired_relay_rolls_back_a_late_write_failure_and_rejects_changed_reviews() {
    let root = tempfile::tempdir().unwrap();
    let node = open(root.path());
    let s = &node.forum_store;
    let (g, mut change) = reviewed(s);
    let before = usage(s);
    s.write(|db| {
        db.execute_batch(
            "CREATE TEMP TRIGGER fail_pair BEFORE INSERT ON forum_selective_receipt
        BEGIN SELECT RAISE(ABORT,'no space for receipt'); END;",
        )?;
        Ok(())
    })
    .unwrap();
    let apply = |input: &RelayChange| s.apply_relay_change(g.post, g.id(), input, |_| true);
    let err = apply(&change).unwrap_err();
    // The profile removes SQL text from driver errors. The extended code
    // distinguishes the injected trigger from an earlier admission failure.
    let driver = std::error::Error::source(&err).and_then(|e| e.downcast_ref::<rusqlite::Error>());
    assert!(
        matches!(driver, Some(rusqlite::Error::SqliteFailure(code, _))
            if code.extended_code == rusqlite::ffi::SQLITE_CONSTRAINT_TRIGGER),
        "expected the receipt trigger to abort the transaction, got {err:?}"
    );
    s.write(|db| {
        db.execute_batch("DROP TRIGGER fail_pair")?;
        Ok(())
    })
    .unwrap();
    assert_eq!(usage(s), before);
    assert!(s.saved_posts(0).unwrap().is_empty());
    assert!(s.carry_offers(&node.identity).unwrap().is_empty());
    assert!(s.relay_entries(false, None, |_| true).unwrap().is_empty());
    assert!(apply(&change).is_err());
    change.generation = s.relay_epoch();
    change.also_post.as_mut().unwrap().ticket = [0; 16];
    assert!(apply(&change).is_err());
    assert_eq!(usage(s), before);
    change.also_post = None;
    change.generation = s.relay_epoch();
    assert!(apply(&change).unwrap());
    assert!(s.saved_posts(0).unwrap().is_empty());
    assert_eq!(
        s.selective_exports(&g, |_| true).unwrap(),
        vec![change.target]
    );
}

#[test]
fn paired_relay_survives_restart_and_both_stops_are_independent() {
    let root = tempfile::tempdir().unwrap();
    let node = open(root.path());
    let s = &node.forum_store;
    let (g, change) = reviewed(s);
    assert!(
        s.apply_relay_change(g.post, g.id(), &change, |_| true)
            .unwrap()
    );
    let after = usage(s);
    assert!(
        !s.apply_relay_change(g.post, g.id(), &change, |_| true)
            .unwrap()
    );
    let mut mismatch = change.clone();
    mismatch.also_post = None;
    assert!(
        s.apply_relay_change(g.post, g.id(), &mismatch, |_| true)
            .is_err()
    );
    assert_eq!(usage(s), after);
    assert_eq!(
        s.selective_comments(g.post, &g.id(), None)
            .unwrap()
            .comments[0]
            .retention,
        Retention::Relay
    );
    s.clear_reader_cache().unwrap();
    assert_eq!(s.trim_selective(|| true).unwrap(), 0);
    node.close_profile().unwrap();
    let node = open(root.path());
    let s = &node.forum_store;
    let list = s.relay_entries(false, None, |_| false).unwrap();
    assert_eq!(list.len(), 1);
    assert!(list[0].paused && list[0].preview.is_none() && list[0].relay);
    let old = s.relay_epoch();
    s.retire_choice(g.id(), Some(change.target), old, false, || true)
        .unwrap();
    assert!(
        s.retire_choice(g.id(), Some(change.target), old, true, || true)
            .is_err()
    );
    assert!(
        !s.apply_relay_change(g.post, g.id(), &change, |_| true)
            .unwrap()
    );
    assert_eq!(
        s.selective_item(g.post, g.id(), change.target)
            .unwrap()
            .retention,
        Retention::Saved
    );
    assert_eq!(s.carry_offers(&node.identity).unwrap().len(), 1);
    choice(s, &g, change.target, Retention::Relay);
    s.disable_carry(&g.post.author, g.post.id).unwrap();
    assert!(s.carry_offers(&node.identity).unwrap().is_empty());
    assert_eq!(
        s.selective_exports(&g, |_| true).unwrap(),
        vec![change.target]
    );
    s.retire_choice(g.id(), Some(change.target), s.relay_epoch(), true, || true)
        .unwrap();
    assert_eq!(s.trim_selective(|| true).unwrap(), 1);
    assert!(s.relay_entries(false, None, |_| true).unwrap().is_empty());
    assert_eq!(s.saved_posts(0).unwrap().len(), 1);
}

#[test]
fn management_can_retire_consent_after_closure_without_revealing_text() {
    let root = tempfile::tempdir().unwrap();
    let node = open(root.path());
    let s = &node.forum_store;
    let g = create(&node, 2);
    s.choose_selective(g.post, g.id(), true, true, || true)
        .unwrap();
    s.revise(&node.identity, &cert(&node), g.post.id, 1, None)
        .unwrap();
    let list = s.relay_entries(true, None, |_| false).unwrap();
    assert!(list[0].participate && list[0].advertise && list[0].preview.is_none());
    s.retire_choice(g.id(), None, s.relay_epoch(), false, || true)
        .unwrap();
    assert!(s.relay_entries(true, None, |_| true).unwrap().is_empty());
    assert!(!s.selective_enabled().unwrap());
}

#[test]
fn management_pages_by_pin_and_replaced_receipts_cannot_revive_stopped_choices() {
    let root = tempfile::tempdir().unwrap();
    let node = open(root.path());
    let s = &node.forum_store;
    let g = create(&node, 1);
    let mut ids = Vec::new();
    for tag in 1..=PAGE_SIZE + 2 {
        let (item, _) = pair(&g, tag as u8);
        s.import_selective([8; 32], &item, || true).unwrap();
        let id = item.header().id();
        choice(s, &g, id, Retention::Saved);
        ids.push(id);
    }
    ids.sort();
    let first = s.relay_entries(false, None, |_| true).unwrap();
    assert_eq!(first.len(), PAGE_SIZE + 1);
    assert!(first.iter().all(|r| r.preview.is_some() && !r.relay));
    let second = s
        .relay_entries(false, Some((g.id(), ids[PAGE_SIZE - 1])), |_| true)
        .unwrap();
    let scanned = first
        .iter()
        .take(PAGE_SIZE)
        .chain(&second)
        .map(|r| r.target.unwrap())
        .collect::<Vec<_>>();
    assert_eq!(scanned, ids);
    let mut select = RelayChange {
        target: ids[0],
        generation: s.relay_epoch(),
        intent: [1; 16],
        expected: Retention::Saved,
        desired: Retention::Relay,
        also_post: None,
    };
    let apply = |input: &RelayChange| s.apply_relay_change(g.post, g.id(), input, |_| true);
    let old = select.clone();
    assert!(apply(&select).unwrap());
    s.retire_choice(g.id(), Some(ids[0]), s.relay_epoch(), false, || true)
        .unwrap();
    select.target = ids[1];
    select.intent = [2; 16];
    select.generation = s.relay_epoch();
    assert!(apply(&select).unwrap());
    assert!(apply(&old).is_err());
    assert_eq!(s.selective_exports(&g, |_| true).unwrap(), vec![ids[1]]);
    assert_eq!(s.trim_selective(|| true).unwrap(), 0);
}

#[test]
fn retired_board_cannot_commit_a_paired_choice_after_the_last_actor_check() {
    use std::cell::Cell;
    let root = tempfile::tempdir().unwrap();
    let node = open(root.path());
    let s = &node.forum_store;
    let (g, change) = reviewed(s);
    let before = usage(s);
    let actor_seen = Cell::new(false);
    let result = s.apply_relay_change(g.post, g.id(), &change, |actor| {
        actor == g.post.author || !actor_seen.replace(true)
    });
    assert!(actor_seen.get() && result.is_err());
    assert_eq!(usage(s), before);
    assert!(s.relay_entries(false, None, |_| true).unwrap().is_empty());
    assert!(s.saved_posts(0).unwrap().is_empty());
    assert!(s.carry_offers(&node.identity).unwrap().is_empty());
}
