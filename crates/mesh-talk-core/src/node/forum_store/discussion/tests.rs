mod exchange;
use super::super::tests::open;
use super::*;
use crate::identity::account::Account;
use crate::node::Node;

const POLICY: Policy = Policy {
    audience: Audience::Lan,
    comments: true,
};
const ENABLED: DiscussionChoices = DiscussionChoices {
    participate: true,
    advertise: true,
    carry: false,
};

fn create(n: &Arc<Node>, id: u8) -> Grant {
    n.set_forum_host_guard(|| true);
    let api = n.discussion_session().unwrap();
    let post = api.publish([id; 16], "hello", &[], false, POLICY).unwrap();
    let view = api.snapshot(post).unwrap().unwrap();
    assert_eq!(view.choices, DiscussionChoices::default());
    api.set_choices(post, ENABLED).unwrap();
    assert!(api.snapshot(post).is_err());
    view.grant
}
fn vote(liked: bool, parents: Vec<Id>) -> DiscussionIntent {
    DiscussionIntent::Vote {
        liked,
        reviewed: parents,
    }
}
fn merge(store: &ForumStore, op: &Record, text: Option<&str>) -> Result<()> {
    store.write(|db| store.admit_record(db, op, text, None))
}
fn signed(key: &DeviceIdentity, acct: &Account, g: &Grant, action: Action) -> Record {
    Record::issue(
        key,
        acct.certify(&key.public().ed25519_pub),
        g,
        *uuid::Uuid::new_v4().as_bytes(),
        action,
    )
    .unwrap()
}

#[test]
fn grant_is_atomic_opt_in_and_withdrawal_is_terminal() {
    let root = tempfile::tempdir().unwrap();
    let n = open(root.path());
    n.set_forum_host_guard(|| true);
    let api = n.discussion_session().unwrap();
    n.nearby_write(Some([7; 16]), Some(0), Some("old")).unwrap();
    assert!(api.publish([7; 16], "old", &[], false, POLICY).is_err());
    let s = &n.forum_store;
    let cert = n.account.certify(&n.identity.public().ed25519_pub);
    assert!(
        s.publish_with_policy(
            &n.identity,
            &cert,
            [2; 16],
            "fail",
            &[],
            (false, Some(POLICY), || false)
        )
        .is_err()
    );
    assert!(s.record([2; 16]).unwrap().is_none());
    let post = api.publish([2; 16], "hello", &[], false, POLICY).unwrap();
    assert_eq!(
        api.publish(post.id, "hello", &[], false, POLICY).unwrap(),
        post
    );
    let first = api.snapshot(post).unwrap().unwrap().grant;
    assert!(api.write(post, [1; 16], &vote(true, vec![])).is_err());
    assert!(s.offer_candidates(None).unwrap().is_empty());
    assert!(
        api.publish(
            post.id,
            "hello",
            &[],
            false,
            Policy {
                comments: false,
                ..POLICY
            }
        )
        .is_err()
    );
    n.nearby_write(Some(post.id), Some(1), Some("edit"))
        .unwrap();
    assert_eq!(api.snapshot(post).unwrap().unwrap().grant, first);
    let edited = s.record(post.id).unwrap().unwrap().0;
    assert!(first.matches(&edited));
    n.nearby_write(Some(post.id), Some(2), None).unwrap();
    assert_eq!(
        api.snapshot(post).unwrap().unwrap().state,
        DiscussionState::Closed
    );
    assert!(api.set_choices(post, ENABLED).is_err());
    assert!(api.write(post, [2; 16], &vote(true, vec![])).is_err());
}

#[test]
fn verified_reader_rejects_forged_or_conflicting_grants_and_remembers_closure() {
    let root = tempfile::tempdir().unwrap();
    let n = open(root.path());
    let store = &n.forum_store;
    let key = DeviceIdentity::generate();
    let cert = Account::generate().certify(&key.public().ed25519_pub);
    let s = signing::sign(&key, &cert, [1; 16], 1, 3, Some("original")).unwrap();
    let grant = Grant::issue(&key, &s, POLICY).unwrap();
    let join = |g: &Grant| store.join_discussion(g, || true);
    assert!(join(&grant).is_err());
    let add = |s: &ForumSummary| {
        store.cache(&cert.device_ed25519_pub, &cert.account_ed25519_pub, s, None)
    };
    add(&s).unwrap();
    let mut fake = grant.clone();
    fake.policy.comments = false;
    assert!(join(&fake).is_err());
    assert_eq!(join(&grant).unwrap(), DiscussionState::Active);
    let conflict = Grant::issue(
        &key,
        &s,
        Policy {
            comments: false,
            ..POLICY
        },
    )
    .unwrap();
    assert_eq!(join(&conflict).unwrap(), DiscussionState::Conflict);
    assert_eq!(join(&grant).unwrap(), DiscussionState::Conflict);
    assert!(
        store
            .choose_discussion(&grant.id(), ENABLED, || true)
            .is_err()
    );
    add(&signing::sign(&key, &cert, [1; 16], 2, 3, None).unwrap()).unwrap();
    store.clear_reader_cache().unwrap();
    add(&s).unwrap();
    assert_eq!(join(&grant).unwrap(), DiscussionState::Closed);
}

#[test]
fn cloned_writer_unseen_cancel_and_reviewed_relike_survive_restart() {
    let root = tempfile::tempdir().unwrap();
    let n = open(root.path());
    let g = create(&n, 1);
    let api = n.discussion_session().unwrap();
    let l1 = api.write(g.post, [1; 16], &vote(true, vec![])).unwrap();
    assert_eq!(api.write(g.post, [1; 16], &vote(true, vec![])).unwrap(), l1);
    assert!(api.write(g.post, [1; 16], &vote(false, vec![])).is_err());
    assert!(api.write(g.post, [1; 16], &vote(false, vec![l1])).is_err());
    let cancel = api.write(g.post, [2; 16], &vote(false, vec![l1])).unwrap();
    // A clone of the same device can outpace the restored database ordinal.
    let mut tip = l1;
    for _ in 0..3 {
        let fork = signed(
            &n.identity,
            &n.account,
            &g,
            Action::Vote {
                liked: true,
                parents: vec![tip],
            },
        );
        merge(&n.forum_store, &fork, None).unwrap();
        tip = fork.id();
    }
    let mut heads = vec![cancel, tip];
    heads.sort();
    let v = api.snapshot(g.post).unwrap().unwrap();
    assert_eq!(
        (v.my_heads, v.known_likes, v.my_vote),
        (heads.clone(), 0, Some(false))
    );
    assert!(api.write(g.post, [3; 16], &vote(true, vec![tip])).is_err());
    let yes = vote(true, heads);
    let id = api.write(g.post, [3; 16], &yes).unwrap();
    n.nearby_clear_cache().unwrap();
    n.close_profile().unwrap();
    let reopened = open(root.path());
    reopened.set_forum_host_guard(|| true);
    let api = reopened.discussion_session().unwrap();
    assert_eq!(api.write(g.post, [3; 16], &yes).unwrap(), id);
    let v = api.snapshot(g.post).unwrap().unwrap();
    assert_eq!(
        (v.my_heads, v.known_likes, v.choices),
        (vec![id], 1, ENABLED)
    );
    assert!(!reopened.nearby_sharing().unwrap());
}

#[test]
fn restored_profile_reusing_a_journal_position_cannot_hide_an_unlike() {
    let root = tempfile::tempdir().unwrap();
    // Model restoration by replaying a common signed prefix into a second
    // encrypted profile using the same fixture identity and a separate lease.
    let live = open(&root.path().join("live"));
    let restored = open(&root.path().join("restored"));
    let receiver = open(&root.path().join("receiver"));
    let grant = create(&live, 1);
    let id = grant.id();
    let source = live.identity.public().ed25519_pub;
    let original = live.forum_store.record(grant.post.id).unwrap().unwrap().0;
    let writer = live.discussion_session().unwrap();
    let first = writer
        .write(grant.post, [1; 16], &vote(true, vec![]))
        .unwrap();
    let pull = |from: &ForumStore, to: &ForumStore| {
        let expected = to.history_progress(&id, &source).unwrap();
        let page = from.history_page(&id, expected).unwrap();
        to.merge_history(&id, &source, expected, &page, || true)
            .unwrap();
        page.base
    };
    for node in [&restored, &receiver] {
        node.set_forum_host_guard(|| true);
        let store = &node.forum_store;
        store
            .write(|db| store.install_grant(db, &grant, &original))
            .unwrap();
        pull(&live.forum_store, store);
    }
    let cancel = writer
        .write(grant.post, [2; 16], &vote(false, vec![first]))
        .unwrap();
    let store = &receiver.forum_store;
    assert_eq!(pull(&live.forum_store, store).ordinal, 1);
    let previous = store.history_progress(&id, &source).unwrap();
    restored
        .discussion_session()
        .unwrap()
        .set_choices(grant.post, ENABLED)
        .unwrap();
    let branch = restored
        .discussion_session()
        .unwrap()
        .write(grant.post, [3; 16], &vote(true, vec![first]))
        .unwrap();
    assert_eq!(pull(&restored.forum_store, store), Cursor::default());
    let next = store.history_progress(&id, &source).unwrap();
    assert_eq!((previous.ordinal, next.ordinal), (2, 2));
    assert_ne!(previous.prefix, next.prefix);
    let view = store.discussion_snapshot(grant.post).unwrap().unwrap();
    let mut heads = vec![cancel, branch];
    heads.sort();
    assert_eq!(
        (view.my_heads, view.my_vote, view.known_likes),
        (heads, Some(false), 0)
    );
    assert_eq!(pull(&restored.forum_store, store), next);
    assert_eq!(pull(&live.forum_store, store), Cursor::default());
    assert_eq!(store.history_progress(&id, &source).unwrap(), previous);
}

#[test]
fn missing_edges_fail_closed_and_repair_only_their_actor() {
    let root = tempfile::tempdir().unwrap();
    let n = open(root.path());
    let g = create(&n, 1);
    let api = n.discussion_session().unwrap();
    let s = &n.forum_store;
    let first = api.write(g.post, [1; 16], &vote(true, vec![])).unwrap();
    let other = DeviceIdentity::generate();
    let fork = signed(
        &other,
        &n.account,
        &g,
        Action::Vote {
            liked: true,
            parents: vec![first],
        },
    );
    let tail = signed(
        &other,
        &n.account,
        &g,
        Action::Vote {
            liked: true,
            parents: vec![fork.id()],
        },
    );
    let account = Account::generate();
    let foreign = signed(
        &other,
        &account,
        &g,
        Action::Vote {
            liked: true,
            parents: vec![],
        },
    );
    let mut forged = tail.clone();
    forged.signer = foreign.signer.clone();
    assert!(merge(s, &forged, None).is_err());
    assert_eq!(api.snapshot(g.post).unwrap().unwrap().known_likes, 1);
    merge(s, &tail, None).unwrap();
    merge(s, &foreign, None).unwrap();
    // With no privacy context the reader sees only its own account. The
    // merge invariants below concern all actors in the materialized store.
    let visible = api.snapshot(g.post).unwrap().unwrap();
    assert_eq!((visible.known_likes, visible.unresolved), (0, 1));
    assert!(visible.own_gap);
    let v = s.discussion_snapshot(g.post).unwrap().unwrap();
    assert_eq!((v.known_likes, v.unresolved, v.my_vote), (1, 1, None));
    assert!(
        api.write(g.post, [3; 16], &vote(true, vec![first]))
            .is_err()
    );
    merge(s, &fork, None).unwrap();
    merge(s, &tail, None).unwrap();
    let v = s.discussion_snapshot(g.post).unwrap().unwrap();
    assert!(!v.own_gap);
    assert_eq!(
        (v.known_likes, v.unresolved, v.my_heads),
        (2, 0, vec![tail.id()])
    );
    let invalid = signed(
        &other,
        &account,
        &g,
        Action::Vote {
            liked: false,
            parents: vec![first],
        },
    );
    assert!(merge(s, &invalid, None).is_err());
    let again = signed(
        &other,
        &n.account,
        &g,
        Action::Vote {
            liked: false,
            parents: vec![tail.id()],
        },
    );
    let fake = signed(
        &other,
        &account,
        &g,
        Action::Vote {
            liked: false,
            parents: vec![again.id()],
        },
    );
    merge(s, &fake, None).unwrap();
    merge(s, &again, None).unwrap();
    let v = s.discussion_snapshot(g.post).unwrap().unwrap();
    assert_eq!(
        (v.known_likes, v.unresolved, v.my_vote),
        (1, 0, Some(false))
    );
}

#[test]
fn restricted_vote_count_marks_the_first_truncated_window() {
    let root = tempfile::tempdir().unwrap();
    let node = open(root.path());
    let grant = create(&node, 1);
    let store = &node.forum_store;
    let mut view = store.discussion_snapshot(grant.post).unwrap().unwrap();
    for (range, truncated) in [(0..256u16, false), (256..257, true)] {
        store
            .write(|db| {
                for n in range {
                    let mut actor = [0u8; 32];
                    actor[..2].copy_from_slice(&n.to_be_bytes());
                    db.execute(
                        "INSERT INTO forum_actor(account,grant_id,actor,liked) VALUES(?1,?2,?3,1)",
                        params![store.account, grant.id(), actor],
                    )?;
                }
                Ok(())
            })
            .unwrap();
        store
            .visible_votes(&mut view, |actor| actor[1] < 10)
            .unwrap();
        assert_eq!((view.known_likes, view.partial), (10, truncated));
    }
}

#[test]
fn deletion_before_header_replay_and_independent_reply() {
    let root = tempfile::tempdir().unwrap();
    let n = open(root.path());
    let g = create(&n, 1);
    let s = &n.forum_store;
    let parent = signed(
        &n.identity,
        &n.account,
        &g,
        Action::Comment {
            reply_to: None,
            digest: Sha256::digest(b"original").into(),
        },
    );
    let key = DeviceIdentity::generate();
    let account = Account::generate();
    let reply = signed(
        &key,
        &account,
        &g,
        Action::Comment {
            reply_to: Some(parent.id()),
            digest: Sha256::digest(b"reply").into(),
        },
    );
    let delete = Action::Delete {
        target: parent.id(),
    };
    let wrong = signed(&key, &account, &g, delete.clone());
    let mut changes = s.discussion_views.subscribe();
    merge(s, &reply, Some("reply")).unwrap();
    assert!(changes.has_changed().unwrap());
    changes.borrow_and_update();
    let early = s.discussion_comments(&g.id(), None).unwrap();
    assert_eq!(early.comments[0].reply_to, Some(parent.id()));
    assert!(early.comments[0].parent.is_none());
    merge(s, &signed(&n.identity, &n.account, &g, delete), None).unwrap();
    changes.borrow_and_update();
    assert!(merge(s, &parent, Some("fake")).is_err());
    assert!(!changes.has_changed().unwrap());
    merge(s, &parent, None).unwrap();
    assert!(merge(s, &wrong, None).is_err());
    merge(s, &parent, Some("original")).unwrap();
    let view = s.discussion_comments(&g.id(), None).unwrap().comments;
    let context = view
        .iter()
        .find(|row| row.id == reply.id())
        .unwrap()
        .parent
        .as_ref()
        .unwrap();
    assert!(context.deleted && context.excerpt.is_none());
    assert_eq!(view.len(), 2);
    assert!(
        view.iter()
            .any(|v| v.id == parent.id() && v.deleted && v.text.is_none())
    );
    assert!(
        view.iter()
            .any(|v| v.reply_to == Some(parent.id()) && v.text.as_deref() == Some("reply"))
    );
}

#[test]
fn comment_reply_and_deletion_converge_in_every_delivery_order() {
    let root = tempfile::tempdir().unwrap();
    let n = open(root.path());
    let grant = create(&n, 1);
    let store = &n.forum_store;
    let other = DeviceIdentity::generate();
    let account = Account::generate();
    for order in [
        [0, 1, 2],
        [0, 2, 1],
        [1, 0, 2],
        [1, 2, 0],
        [2, 0, 1],
        [2, 1, 0],
    ] {
        let parent = signed(
            &n.identity,
            &n.account,
            &grant,
            Action::Comment {
                reply_to: None,
                digest: Sha256::digest(b"parent").into(),
            },
        );
        let reply = signed(
            &other,
            &account,
            &grant,
            Action::Comment {
                reply_to: Some(parent.id()),
                digest: Sha256::digest(b"reply").into(),
            },
        );
        let deletion = signed(
            &n.identity,
            &n.account,
            &grant,
            Action::Delete {
                target: parent.id(),
            },
        );
        let records = [
            (&parent, Some("parent")),
            (&reply, Some("reply")),
            (&deletion, None),
        ];
        for index in order {
            let (record, body) = records[index];
            merge(store, record, body).unwrap();
        }
        let changes = store.discussion_views.subscribe();
        merge(store, &parent, Some("parent")).unwrap();
        assert!(!changes.has_changed().unwrap(), "replay after {order:?}");
        let rows = store
            .discussion_comments(&grant.id(), None)
            .unwrap()
            .comments;
        let original = rows.iter().find(|row| row.id == parent.id()).unwrap();
        assert!(original.deleted && original.text.is_none(), "{order:?}");
        let child = rows.iter().find(|row| row.id == reply.id()).unwrap();
        assert_eq!(child.text.as_deref(), Some("reply"), "{order:?}");
        let context = child.parent.as_ref().unwrap();
        assert!(context.deleted && context.excerpt.is_none(), "{order:?}");
    }
}

#[test]
fn failed_intent_and_sibling_progress_roll_back_together() {
    let root = tempfile::tempdir().unwrap();
    let n = open(root.path());
    let g = create(&n, 1);
    let s = &n.forum_store;
    let api = n.discussion_session().unwrap();
    s.write(|db| {
        db.execute_batch(
            "CREATE TEMP TRIGGER fail_insert BEFORE INSERT ON forum_journal
             BEGIN SELECT RAISE(ABORT,'fault'); END;",
        )?;
        Ok(())
    })
    .unwrap();
    let input = vote(true, vec![]);
    assert!(api.write(g.post, [1; 16], &input).is_err());
    assert_eq!(api.snapshot(g.post).unwrap().unwrap().known_likes, 0);
    s.write(|db| {
        db.execute_batch("DROP TRIGGER fail_insert")?;
        Ok(())
    })
    .unwrap();
    let root_id = api.write(g.post, [1; 16], &input).unwrap();
    let page = s
        .history_page(
            &g.id(),
            Cursor {
                ordinal: 1,
                prefix: [9; 32],
            },
        )
        .unwrap();
    assert_eq!(page.base, Cursor::default());
    assert_eq!(page.records.len(), 1);
    let op = signed(
        &n.identity,
        &n.account,
        &g,
        Action::Vote {
            liked: false,
            parents: vec![root_id],
        },
    );
    let page = History {
        base: Cursor::default(),
        records: vec![(op, None)],
    };
    let source = [4; 32];
    let apply = |allowed| s.merge_history(&g.id(), &source, Cursor::default(), &page, || allowed);
    assert!(apply(false).is_err());
    assert_eq!(
        s.history_progress(&g.id(), &source).unwrap(),
        Cursor::default()
    );
    assert_eq!(api.snapshot(g.post).unwrap().unwrap().known_likes, 1);
    apply(true).unwrap();
    assert_eq!(s.history_progress(&g.id(), &source).unwrap().ordinal, 1);
    assert_eq!(api.snapshot(g.post).unwrap().unwrap().known_likes, 0);
    assert!(apply(true).is_err());
}

#[test]
fn full_store_still_allows_reversal_and_recovers_on_retry() {
    let root = tempfile::tempdir().unwrap();
    let n = open(root.path());
    let grant = create(&n, 1);
    let s = &n.forum_store;
    let session = n.discussion_session().unwrap();
    let first = session
        .write(grant.post, [1; 16], &vote(true, vec![]))
        .unwrap();
    let fill = |bytes: i64| {
        s.write(|db| {
            db.execute(
                "UPDATE forum_usage SET used=used+?1 WHERE account=?2",
                params![bytes, s.account],
            )?;
            Ok(())
        })
        .unwrap()
    };
    let room = s
        .read(|db| {
            Ok(db.query_row(
                "SELECT 64*1024*1024-used-reserved FROM forum_usage WHERE account=?1",
                [s.account],
                |r| r.get::<_, i64>(0),
            )?)
        })
        .unwrap();
    fill(room);
    let comment = DiscussionIntent::Comment {
        reply_to: None,
        text: "later".into(),
    };
    assert!(session.write(grant.post, [2; 16], &comment).is_err());
    assert_eq!(
        session.snapshot(grant.post).unwrap().unwrap().known_likes,
        1
    );
    session
        .write(grant.post, [3; 16], &vote(false, vec![first]))
        .unwrap();
    assert_eq!(
        session.snapshot(grant.post).unwrap().unwrap().known_likes,
        0
    );
    fill(-room);
    let posted = session.write(grant.post, [2; 16], &comment).unwrap();
    session
        .write(
            grant.post,
            [4; 16],
            &DiscussionIntent::Delete { target: posted },
        )
        .unwrap();
    assert!(session.comments(grant.post, None).unwrap()[0].deleted);
}

#[test]
fn carried_withdrawal_after_private_cache_cleanup_stops_offers() {
    let dir = tempfile::tempdir().unwrap();
    let node = open(dir.path());
    let s = &node.forum_store;
    let key = DeviceIdentity::generate();
    let device = key.public().ed25519_pub;
    let cert = Account::generate().certify(&device);
    let live = signing::sign(&key, &cert, [8; 16], 1, 3, Some("original")).unwrap();
    s.cache(&device, &cert.account_ed25519_pub, &live, Some("original"))
        .unwrap();
    let grant = Grant::issue(&key, &live, POLICY).unwrap();
    s.join_discussion(&grant, || true).unwrap();
    s.choose_discussion(
        &grant.id(),
        DiscussionChoices {
            carry: true,
            ..ENABLED
        },
        || true,
    )
    .unwrap();
    s.clear_reader_cache().unwrap();
    assert_eq!(s.offer_candidates(None).unwrap().len(), 1);
    let withdrawal = signing::sign(&key, &cert, [8; 16], 2, 3, None).unwrap();
    assert!(s.accept_carry(&withdrawal, &[0; 64], "provider").is_err());
    assert_eq!(s.offer_candidates(None).unwrap().len(), 1);
    let mut bytes = b"mesh-talk/allow-redistribution/v1\0".to_vec();
    bytes.extend_from_slice(&withdrawal.signature);
    s.accept_carry(&withdrawal, &key.sign(&bytes), "provider")
        .unwrap();
    assert!(s.offer_candidates(None).unwrap().is_empty());
    assert_eq!(
        s.discussion_snapshot(grant.post).unwrap().unwrap().state,
        DiscussionState::Closed
    );
}

#[test]
fn lock_cycle_retires_the_original_authority() {
    let root = tempfile::tempdir().unwrap();
    let n = open(root.path());
    let (changed, permission) = tokio::sync::watch::channel(());
    n.set_discussion_authorization(Some(permission));
    let g = create(&n, 1);
    let session = n.discussion_session().unwrap();
    changed.send_replace(());
    changed.send_replace(());
    assert!(session.write(g.post, [3; 16], &vote(true, vec![])).is_err());
    let new = n.discussion_session().unwrap();
    assert_eq!(new.snapshot(g.post).unwrap().unwrap().known_likes, 0);
    drop(changed);
    assert!(new.snapshot(g.post).is_err());
}

#[test]
fn hidden_comment_window_keeps_its_continuation_and_rollback_is_silent() {
    let root = tempfile::tempdir().unwrap();
    let n = open(root.path());
    let g = create(&n, 8);
    let s = &n.forum_store;
    let actor = Account::generate();
    let key = DeviceIdentity::generate();
    let op = || {
        signed(
            &key,
            &actor,
            &g,
            Action::Comment {
                reply_to: None,
                digest: Sha256::digest(b"private").into(),
            },
        )
    };
    let api = n.discussion_session().unwrap();
    let mut changes = api.subscribe_views();
    let first = op();
    let failed: Result<()> = s.write(|db| {
        s.admit_record(db, &first, Some("private"), None)?;
        Err(LogError::CorruptId)
    });
    assert!(failed.is_err());
    assert!(!changes.has_changed().unwrap());
    for _ in 0..=PAGE_SIZE {
        merge(s, &op(), Some("private")).unwrap();
    }
    changes.borrow_and_update();
    // The store fixture has no personal privacy context for foreign accounts.
    let hidden = api.comment_page(g.post, None).unwrap();
    assert!(hidden.comments.is_empty());
    assert!(hidden.next.is_some());
    let last = api.comment_page(g.post, hidden.next).unwrap();
    assert!(last.comments.is_empty() && last.next.is_none());
    assert!(!changes.has_changed().unwrap());
}
