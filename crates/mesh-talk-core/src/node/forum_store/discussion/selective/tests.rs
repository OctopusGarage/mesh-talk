use super::*;
use crate::identity::account::Account;
use crate::node::forum_store::tests::open;
use mesh_talk_protocol::forum::discussion::selective::HistoryRequest;
mod management;
mod recovery;
mod transfer;

fn cert(n: &crate::node::Node) -> DeviceCertificate {
    n.account.certify(&n.identity.public().ed25519_pub)
}

fn create(n: &crate::node::Node, tag: u8) -> SelectiveGrant {
    let s = &n.forum_store;
    let post = s
        .publish_with_grant(
            &n.identity,
            &cert(n),
            [tag; 16],
            "post",
            &[],
            (false, Some(Publication::Selective(Audience::Lan)), || true),
        )
        .unwrap();
    s.selective_snapshot((&post).into()).unwrap().unwrap().grant
}

fn pair(g: &SelectiveGrant, tag: u8) -> (Evidence, Evidence) {
    reply_pair(g, tag, None)
}

fn reply_pair(g: &SelectiveGrant, tag: u8, reply_to: Option<Id>) -> (Evidence, Evidence) {
    let key = DeviceIdentity::generate();
    let signer = Account::generate().certify(&key.public().ed25519_pub);
    let text = format!("comment {tag}");
    let header = g
        .issue_record(
            &key,
            signer.clone(),
            [tag; 16],
            Action::Comment {
                reply_to,
                digest: Sha256::digest(text.as_bytes()).into(),
            },
        )
        .unwrap();
    let deletion = g
        .issue_record(
            &key,
            signer,
            [tag; 16],
            Action::Delete {
                target: header.id(),
            },
        )
        .unwrap();
    (
        Evidence::Live {
            header: header.clone(),
            text,
        },
        Evidence::Removed {
            header,
            deletion: Box::new(deletion),
        },
    )
}

fn choice(s: &ForumStore, g: &SelectiveGrant, id: Id, retention: Retention) {
    let reviewed = s.selective_item(g.post, g.id(), id).unwrap();
    s.retain_selective(g.post, g.id(), id, reviewed.generation, retention, || true)
        .unwrap();
}

fn usage(s: &ForumStore) -> (i64, i64, i64) {
    s.read(|db| {
        Ok(db.query_row(
            "SELECT used,reserved,
        (SELECT coalesce(sum(used),0) FROM forum_sender_usage WHERE account=?1)
        FROM forum_usage WHERE account=?1",
            [s.account],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?)
    })
    .unwrap()
}

#[test]
fn publication_conflict_and_downgrade_are_isolated() {
    let root = tempfile::tempdir().unwrap();
    let node = open(root.path());
    let s = &node.forum_store;
    let key = &node.identity;
    let signer = cert(&node);
    let policy = Policy {
        audience: Audience::Lan,
        comments: true,
    };
    assert!(
        s.publish_with_grant(
            key,
            &signer,
            [1; 16],
            "post",
            &[],
            (false, Some(Publication::Selective(Audience::Lan)), || false)
        )
        .is_err()
    );
    assert!(s.record([1; 16]).unwrap().is_none());
    let g = create(&node, 1);
    assert_eq!(create(&node, 1), g);
    let original = s.record(g.post.id).unwrap().unwrap().0;
    assert!(
        s.publish_with_policy(
            key,
            &signer,
            g.post.id,
            "post",
            &[],
            (false, Some(policy), || true)
        )
        .is_err()
    );
    assert!(
        s.join_discussion(&Grant::issue(key, &original, policy).unwrap(), || true)
            .is_err()
    );
    assert!(s.discussion_snapshot(g.post).unwrap().is_none());
    let old = s
        .publish_with_policy(
            key,
            &signer,
            [2; 16],
            "legacy",
            &[],
            (false, Some(policy), || true),
        )
        .unwrap();
    let replacement = SelectiveGrant::issue(key, &old, Audience::Lan).unwrap();
    assert!(s.join_selective(&replacement, || true).is_err());
    let legacy = s.discussion_snapshot((&old).into()).unwrap().unwrap().grant;
    s.choose_discussion(
        &legacy.id(),
        DiscussionChoices {
            participate: true,
            advertise: true,
            carry: true,
        },
        || true,
    )
    .unwrap();
    s.write_discussion(
        key,
        &signer,
        legacy.id(),
        [11; 16],
        &DiscussionIntent::Vote {
            liked: true,
            reviewed: vec![],
        },
        || true,
    )
    .unwrap();
    assert!(s.selective_snapshot(legacy.post).unwrap().is_none());
    s.choose_selective(g.post, g.id(), true, true, || true)
        .unwrap();
    assert!(s.selective_exports(&g, |_| true).unwrap().is_empty());
    assert!(s.history_page(&g.id(), Cursor::default()).is_err());
    assert_eq!(
        s.offer_candidates(None)
            .unwrap()
            .iter()
            .map(|r| r.0)
            .collect::<Vec<_>>(),
        vec![legacy.id()]
    );
    s.revise(key, &signer, g.post.id, 1, Some("edit")).unwrap();
    assert_eq!(s.selective_snapshot(g.post).unwrap().unwrap().grant, g);
    let conflict = SelectiveGrant::issue(key, &original, Audience::AllEligible).unwrap();
    assert!(s.selective_enabled().unwrap());
    assert_eq!(
        s.join_selective(&conflict, || true).unwrap(),
        DiscussionState::Conflict
    );
    assert!(!s.selective_enabled().unwrap());
    assert!(
        s.import_selective([3; 32], &pair(&g, 1).0, || true)
            .is_err()
    );
    s.revise(key, &signer, g.post.id, 2, None).unwrap();
    assert_eq!(
        s.selective_snapshot(g.post).unwrap().unwrap().state,
        DiscussionState::Closed
    );
    assert_eq!(
        s.discussion_snapshot(legacy.post)
            .unwrap()
            .unwrap()
            .known_likes,
        1
    );
}

#[test]
fn deletion_is_terminal_and_replays_do_not_charge_suppliers() {
    let root = tempfile::tempdir().unwrap();
    let node = open(root.path());
    let s = &node.forum_store;
    let g = create(&node, 2);
    let other = create(&node, 3);
    let (live, proof) = pair(&g, 1);
    let id = live.header().id();
    assert!(s.import_selective([1; 32], &proof, || true).unwrap());
    let usage_after = usage(s);
    for sender in 2..12 {
        assert!(!s.import_selective([sender; 32], &live, || true).unwrap());
        assert!(!s.import_selective([sender; 32], &proof, || true).unwrap());
    }
    assert_eq!(usage(s), usage_after);
    assert_eq!(
        s.selective_item(g.post, g.id(), id).unwrap().evidence,
        proof
    );
    assert!(s.selective_item(other.post, other.id(), id).is_err());
    let (live, proof) = pair(&g, 2);
    let target = live.header().id();
    assert!(s.import_selective([2; 32], &live, || true).unwrap());
    assert!(s.selective_exports(&g, |_| true).unwrap().is_empty());
    choice(s, &g, target, Retention::Relay);
    assert_eq!(s.selective_exports(&g, |_| true).unwrap(), vec![target]);
    assert!(s.selective_exports(&g, |_| false).unwrap().is_empty());
    let old = s.selective_item(g.post, g.id(), target).unwrap();
    choice(s, &g, target, Retention::Saved);
    assert!(s.selective_exports(&g, |_| true).unwrap().is_empty());
    assert!(
        s.retain_selective(
            g.post,
            g.id(),
            target,
            old.generation,
            Retention::Relay,
            || true
        )
        .is_err()
    );
    choice(s, &g, target, Retention::Relay);
    assert!(s.import_selective([3; 32], &proof, || true).unwrap());
    let terminal = s.selective_item(g.post, g.id(), target).unwrap();
    assert_eq!(terminal.evidence, proof);
    assert_eq!(terminal.retention, Retention::Relay);
    assert_eq!(s.trim_selective(|| true).unwrap(), 0);
    node.close_profile().unwrap();
    let node = open(root.path());
    let s = &node.forum_store;
    assert_eq!(
        s.selective_item(g.post, g.id(), target).unwrap().evidence,
        proof
    );
    assert!(!s.import_selective([4; 32], &live, || true).unwrap());
    assert_eq!(s.selective_exports(&g, |_| true).unwrap(), vec![target]);
    s.revise(&node.identity, &cert(&node), g.post.id, 1, None)
        .unwrap();
    assert!(s.import_selective([2; 32], &live, || true).is_err());
    assert!(s.selective_item(g.post, g.id(), id).is_err());
    assert!(s.selective_exports(&g, |_| true).is_err());
    s.stop_selective(g.id(), target, false, || true).unwrap();
    s.stop_selective(g.id(), target, true, || true).unwrap();
    let after = usage(s);
    s.stop_selective(g.id(), target, true, || true).unwrap();
    assert_eq!(usage(s), after);
}

#[test]
fn local_intents_reject_votes_and_foreign_parents_and_recover_after_rollback() {
    let root = tempfile::tempdir().unwrap();
    let n = open(root.path());
    let s = &n.forum_store;
    let first = create(&n, 1);
    let second = create(&n, 2);
    let write = |g: &SelectiveGrant, i: u8, input: &DiscussionIntent| {
        s.write_selective(&n.identity, &cert(&n), g, [i; 16], input, |_| true)
    };
    let comment = |reply_to| DiscussionIntent::Comment {
        reply_to,
        text: "hello".into(),
    };
    assert!(write(&first, 1, &comment(None)).is_err());
    for g in [&first, &second] {
        s.choose_selective(g.post, g.id(), true, false, || true)
            .unwrap();
    }
    assert!(
        write(
            &first,
            1,
            &DiscussionIntent::Vote {
                liked: true,
                reviewed: vec![]
            }
        )
        .is_err()
    );
    let before = usage(s);
    s.write(|db| {
        db.execute_batch(
            "CREATE TEMP TRIGGER abort_receipt BEFORE INSERT ON forum_selective_intent
            BEGIN SELECT RAISE(ABORT,'failed receipt'); END;",
        )?;
        Ok(())
    })
    .unwrap();
    assert!(write(&first, 1, &comment(None)).is_err());
    assert_eq!(usage(s), before);
    s.write(|db| {
        db.execute_batch("DROP TRIGGER abort_receipt")?;
        Ok(())
    })
    .unwrap();
    let parent = write(&first, 1, &comment(None)).unwrap();
    assert_eq!(s.selective_exports(&first, |_| true).unwrap(), vec![parent]);
    assert_eq!(write(&first, 1, &comment(None)).unwrap(), parent);
    assert!(write(&second, 2, &comment(Some(parent))).is_err());
    assert!(write(&second, 1, &comment(None)).is_err());
    let reply = write(&first, 2, &comment(Some(parent))).unwrap();
    let page = || s.selective_comments(first.post, &first.id(), None).unwrap();
    let reply_parent = || {
        page()
            .comments
            .into_iter()
            .find(|row| row.id == reply)
            .unwrap()
            .parent
            .unwrap()
    };
    assert_eq!(reply_parent().excerpt.as_deref(), Some("hello"));
    let deletion = DiscussionIntent::Delete { target: parent };
    let removed = write(&first, 3, &deletion).unwrap();
    assert_eq!(write(&first, 3, &deletion).unwrap(), removed);
    assert!(reply_parent().deleted && reply_parent().excerpt.is_none());
    assert!(
        page()
            .comments
            .iter()
            .any(|row| row.id == parent && row.deleted && row.text.is_none())
    );
    assert!(
        s.selective_item(first.post, first.id(), reply)
            .unwrap()
            .evidence
            .deletion()
            .is_none()
    );
    let request = HistoryRequest {
        grant: first.id(),
        post: first.post,
        cursor: Cursor::default(),
    };
    let (_, page) = s.selective_history(&request).unwrap();
    assert_eq!(page.entries.len(), 3);
    assert_eq!(page.entries[0].0, parent);
    assert_eq!(page.entries[0].1, page.entries[2].1);
    assert!(page.entries[0].1.deletion().is_some());
    let mut fake = page.clone();
    if let Evidence::Removed { header, .. } = &mut fake.entries[0].1 {
        header.action = Action::Vote {
            liked: true,
            parents: vec![],
        };
    }
    assert!(
        s.merge_selective_history([88; 32], &request, &fake, || true)
            .is_err()
    );
    assert!(
        s.merge_selective_history([88; 32], &request, &page, || false)
            .is_err()
    );
    assert_eq!(
        s.selective_progress(first.id(), [88; 32]).unwrap(),
        Cursor::default()
    );
    assert!(
        !s.merge_selective_history([88; 32], &request, &page, || true)
            .unwrap()
    );
    assert_eq!(
        s.selective_progress(first.id(), [88; 32]).unwrap().ordinal,
        3
    );
    assert!(
        s.merge_selective_history([88; 32], &request, &page, || true)
            .is_err()
    );
}

#[test]
fn reclamation_restore_and_reserved_removal_survive_storage_pressure() {
    let root = tempfile::tempdir().unwrap();
    let n = open(root.path());
    let s = &n.forum_store;
    let g = create(&n, 3);
    let before = usage(s);
    let (live, proof) = pair(&g, 4);
    let target = live.header().id();
    s.import_selective([4; 32], &live, || true).unwrap();
    assert_eq!(s.trim_selective(|| true).unwrap(), 1);
    assert_eq!(usage(s), before);
    s.import_selective([5; 32], &live, || true).unwrap();
    choice(s, &g, target, Retention::Relay);
    assert_eq!(s.trim_selective(|| true).unwrap(), 0);
    s.choose_selective(g.post, g.id(), true, true, || true)
        .unwrap();
    s.retire_selective_exports().unwrap();
    let view = s.selective_snapshot(g.post).unwrap().unwrap();
    assert!(view.paused && !view.participate && !view.advertise);
    assert!(s.selective_exports(&g, |_| true).is_err());
    assert_eq!(
        s.selective_item(g.post, g.id(), target).unwrap().retention,
        Retention::Saved
    );
    s.write(|db| {
        db.execute(
            "UPDATE forum_usage SET used=67108864-reserved WHERE account=?1",
            [s.account],
        )?;
        Ok(())
    })
    .unwrap();
    assert!(
        s.import_selective([5; 32], &pair(&g, 5).0, || true)
            .is_err()
    );
    assert!(s.import_selective([6; 32], &proof, || true).unwrap());
    assert_eq!(
        s.selective_item(g.post, g.id(), target).unwrap().evidence,
        proof
    );
    assert_eq!(usage(s).1, before.1);
}

#[test]
fn failed_removal_stops_exports_and_does_not_acknowledge_a_proof() {
    let root = tempfile::tempdir().unwrap();
    let n = open(root.path());
    let s = &n.forum_store;
    let g = create(&n, 7);
    let (live, proof) = pair(&g, 8);
    let id = live.header().id();
    s.import_selective([7; 32], &live, || true).unwrap();
    choice(s, &g, id, Retention::Relay);
    let before = usage(s);
    s.write(|db| {
        db.execute_batch(
            "CREATE TEMP TRIGGER fail_deletion BEFORE UPDATE OF deletion ON forum_selective_item
            BEGIN SELECT RAISE(ABORT,'no space'); END;",
        )?;
        Ok(())
    })
    .unwrap();
    assert!(s.import_selective([8; 32], &proof, || true).is_err());
    assert_eq!(usage(s), before);
    assert!(s.selective_snapshot(g.post).unwrap().unwrap().paused);
    assert_eq!(s.selective_item(g.post, g.id(), id).unwrap().evidence, live);
    n.close_profile().unwrap();
    let n = open(root.path());
    let s = &n.forum_store;
    assert!(s.selective_exports(&g, |_| true).is_err());
    assert!(s.import_selective([8; 32], &proof, || true).unwrap());
    assert_eq!(s.selective_exports(&g, |_| true).unwrap(), vec![id]);
    assert_eq!(
        s.selective_item(g.post, g.id(), id).unwrap().evidence,
        proof
    );
}
