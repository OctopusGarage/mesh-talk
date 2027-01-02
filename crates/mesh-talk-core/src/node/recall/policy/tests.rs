use super::*;
use crate::{
    discovery::Announce,
    identity::{account::Account, device::DeviceIdentity},
};
fn policy_db() -> Connection {
    let db = Connection::open_in_memory().unwrap();
    initialize(&db).unwrap();
    // The shared text/file predicate also prepares its signed-parent lookup.
    db.execute_batch(
        "CREATE TABLE retained_event_parents(domain BLOB, child BLOB, parent BLOB);
        CREATE TABLE retained_events(domain BLOB,id BLOB,conversation BLOB);
        CREATE TABLE file_identity_aliases(manifest BLOB,host BLOB,logical BLOB);",
    )
    .unwrap();
    db
}
#[test]
fn stopped_round_is_terminal_even_when_events_arrive_out_of_order() {
    let connection = policy_db();
    let a = "a".repeat(32);
    let b = "b".repeat(32);
    let mut control = Control {
        route: DmRoute {
            sender_account: a.clone(),
            recipient_account: b.clone(),
        },
        round: 1,
        proposal: [1; 16],
        proposer: a.clone(),
        action: RecallDecision::Cancel,
        wall: 3000,
    };
    let host = control.host();

    assert!(control.valid(&a, &b));
    assert!(!control.valid(&b, &a));
    assert!(apply(&connection, &control).unwrap());
    control.action = RecallDecision::Request;
    assert!(apply(&connection, &control).unwrap());
    assert!(!apply(&connection, &control).unwrap());
    control.action = RecallDecision::Accept;
    assert!(!control.valid(&a, &b));
    control.route = DmRoute {
        sender_account: b.clone(),
        recipient_account: a.clone(),
    };
    assert!(control.valid(&b, &a));
    apply(&connection, &control).unwrap();
    control.route = DmRoute {
        sender_account: a.clone(),
        recipient_account: b.clone(),
    };
    control.action = RecallDecision::Enable;
    apply(&connection, &control).unwrap();
    let mut id = [0; 32];
    id[..16].copy_from_slice(&control.grant());
    assert!(!eligible(&connection, host, EventId::new(id), true, false, 3000).unwrap());
    let policy = current(&connection, host).unwrap().unwrap().view(&a);
    assert!(!policy.enabled && !policy.pending);
}
#[test]
fn account_decisions_converge_under_duplicate_accept_and_stop_reordering() {
    let a = "a".repeat(32);
    let b = "b".repeat(32);
    let request = Control {
        route: DmRoute {
            sender_account: a.clone(),
            recipient_account: b.clone(),
        },
        round: 1,
        proposal: [8; 16],
        proposer: a.clone(),
        action: RecallDecision::Request,
        wall: 100,
    };
    let accept = Control {
        route: DmRoute {
            sender_account: b.clone(),
            recipient_account: a.clone(),
        },
        action: RecallDecision::Accept,
        wall: 200,
        ..request.clone()
    };
    let other = Control {
        wall: 240,
        ..accept.clone()
    };
    let confirm = Control {
        action: RecallDecision::Enable,
        wall: 250,
        ..request.clone()
    };
    let stop = Control {
        action: RecallDecision::Stop,
        wall: 400,
        ..request.clone()
    };
    assert_eq!(accept.grant(), other.grant());
    let host = request.host();
    let mut id = [0; 32];
    id[..16].copy_from_slice(&accept.grant());
    let premature = Control {
        wall: 150,
        ..confirm.clone()
    };
    let c = policy_db();
    for fact in [&request, &premature, &accept] {
        apply(&c, fact).unwrap();
    }
    assert!(!current(&c, host).unwrap().unwrap().view(&a).enabled);
    assert!(!eligible(&c, host, EventId::new(id), true, false, 170).unwrap());
    assert!(!eligible(&c, host, EventId::new(id), true, false, 300).unwrap());
    // A later generation can be stopped first while an earlier stop is in transit.
    let earlier = Control {
        round: 2,
        wall: 400,
        ..stop.clone()
    };
    let later = Control {
        round: 3,
        wall: 600,
        ..stop.clone()
    };
    for stops in [[&earlier, &later], [&later, &earlier]] {
        let c = policy_db();
        for fact in [&request, &accept, &confirm].into_iter().chain(stops) {
            apply(&c, fact).unwrap();
        }
        assert!(!eligible(&c, host, EventId::new(id), true, false, 500).unwrap());
        assert!(eligible(&c, host, EventId::new(id), true, false, 300).unwrap());
    }
    for order in [
        [&request, &accept, &other, &confirm, &stop],
        [&stop, &confirm, &other, &accept, &request],
    ] {
        let c = policy_db();
        for f in order {
            apply(&c, f).unwrap();
        }
        assert!(!current(&c, host).unwrap().unwrap().view(&a).enabled);
        // A sibling can submit a different proposal for this generation.
        // A late copy must inherit the account-wide stop, in either order.
        let mut concurrent = request.clone();
        concurrent.proposal = [9; 16];
        for fact in [&request, &accept, &confirm] {
            apply(
                &c,
                &Control {
                    proposal: concurrent.proposal,
                    ..fact.clone()
                },
            )
            .unwrap();
        }
        let mut other_id = [0; 32];
        other_id[..16].copy_from_slice(&concurrent.grant());
        assert!(eligible(&c, host, EventId::new(other_id), true, false, 300).unwrap());
        assert!(!eligible(&c, host, EventId::new(other_id), true, false, 401).unwrap());
        assert!(!current(&c, host).unwrap().unwrap().view(&a).enabled);
        let logical = EventId::new([13; 32]);
        let alias = [14u8; 32];
        let parent = EventId::new([15; 32]);
        let device = ConversationId::new([16; 32]);
        let domain = b"MeshPartEventsV1".as_slice();
        c.execute(
            "INSERT INTO file_identity_aliases VALUES(?1,?2,?3)",
            params![
                alias.as_slice(),
                host.as_bytes().as_slice(),
                logical.as_bytes().as_slice()
            ],
        )
        .unwrap();
        c.execute(
            "INSERT INTO retained_events VALUES(?1,?2,?3)",
            params![domain, alias.as_slice(), device.as_bytes().as_slice()],
        )
        .unwrap();
        c.execute(
            "INSERT INTO retained_event_parents VALUES(?1,?2,?3)",
            params![domain, alias.as_slice(), parent.as_bytes().as_slice()],
        )
        .unwrap();
        link(&c, &confirm, ConversationId::new([17; 32]), parent).unwrap();
        assert!(!eligible(&c, host, logical, true, true, 300).unwrap());
        link(&c, &confirm, device, parent).unwrap();
        for (sent, allowed) in [
            (249, false),
            (250, true),
            (399, true),
            (400, false),
            (401, false),
        ] {
            assert_eq!(
                eligible(&c, host, logical, true, true, sent).unwrap(),
                allowed
            );
            assert_eq!(
                eligible(&c, host, EventId::new(id), true, false, sent).unwrap(),
                allowed
            );
        }
    }
}
use std::sync::Arc;
use tokio::net::TcpListener;
async fn pair() -> (
    tempfile::TempDir,
    Arc<Node>,
    Arc<Node>,
    Account,
    TcpListener,
    TcpListener,
) {
    let dir = tempfile::tempdir().unwrap();
    let a = DeviceIdentity::generate();
    let b = DeviceIdentity::generate();
    let alice = Account::generate();
    let linked = Account::from_secret_bytes(alice.secret_bytes());
    let bob = Account::generate();
    let la = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let lb = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let pa = Announce::new_with_account(&a, &alice, "a", la.local_addr().unwrap().port());
    let pb = Announce::new_with_account(&b, &bob, "b", lb.local_addr().unwrap().port());
    let (mut a, _, _) =
        crate::node::test_support::node_with_files(&dir.path().join("a"), a, alice, &pb);
    std::sync::Arc::get_mut(&mut a).unwrap().expiry_clock_start = (
        std::time::Instant::now(),
        crate::node::node::now_millis() + 180_000,
    );
    let (mut b, _, _) =
        crate::node::test_support::node_with_files(&dir.path().join("b"), b, bob, &pa);
    std::sync::Arc::get_mut(&mut b).unwrap().expiry_clock_start = (
        std::time::Instant::now(),
        crate::node::node::now_millis() + 180_000,
    );
    for (n, path, p) in [(&a, "a", &pa), (&b, "b", &pb)] {
        n.configure_privacy(
            &dir.path().join(path),
            "pw",
            p,
            std::sync::Arc::new(crate::discovery::DiscoveryVisibility::new(true)),
        )
        .unwrap();
    }
    (dir, a, b, linked, la, lb)
}

#[tokio::test]
async fn offline_cancel_beats_accept_and_offline_stop_closes_the_grant() {
    for active in [false, true] {
        let (_dir, a, b, _, la, lb) = pair().await;
        let addr_a = la.local_addr().unwrap();
        let addr_b = lb.local_addr().unwrap();
        let mut tasks = tokio::task::JoinSet::new();
        tasks.spawn(a.clone().run_accept_loop(la));
        tasks.spawn(b.clone().run_accept_loop(lb));
        let peer = b.account_id();
        let own = a.account_id();
        a.set_dm_recall_policy_if(&peer, RecallDecision::Request, None, |commit| commit())
            .await
            .unwrap();
        let offer = b.dm_recall_policy(&own).unwrap();
        assert!(offer.incoming);
        if active {
            b.set_dm_recall_policy_if(
                &own,
                RecallDecision::Accept,
                offer.revision.as_deref(),
                |commit| commit(),
            )
            .await
            .unwrap();
            assert!(b.dm_recall_policy(&own).unwrap().enabled);
        }
        tasks.shutdown().await;
        let action = if active {
            RecallDecision::Stop
        } else {
            RecallDecision::Cancel
        };
        a.set_dm_recall_policy_if(
            &peer,
            action,
            a.dm_recall_policy(&peer).unwrap().revision.as_deref(),
            |commit| commit(),
        )
        .await
        .unwrap();
        if !active {
            b.set_dm_recall_policy_if(
                &own,
                RecallDecision::Accept,
                offer.revision.as_deref(),
                |commit| commit(),
            )
            .await
            .unwrap();
            assert!(b.dm_recall_policy(&own).unwrap().confirming);
        }
        let id = b.enqueue_to_account(&own, b"offline", None).await.unwrap();
        tasks.spawn(
            a.clone()
                .run_accept_loop(TcpListener::bind(addr_a).await.unwrap()),
        );
        tasks.spawn(
            b.clone()
                .run_accept_loop(TcpListener::bind(addr_b).await.unwrap()),
        );
        b.flush_delivery(id).await;
        let reply = a.enqueue_to_account(&peer, b"reply", None).await.unwrap();
        a.flush_delivery(reply).await;
        for (node, other) in [(&a, &peer), (&b, &own)] {
            let policy = node.dm_recall_policy(other).unwrap();
            assert!(!policy.enabled && !policy.pending);
            let rows = node.account_history(other, 10).unwrap();
            assert!(!rows.iter().find(|r| r.id == id).unwrap().unlimited_recall);
        }
        assert!(b.recall_account(&own, id).await.is_err());
        tasks.shutdown().await;
    }
}
#[tokio::test]
async fn private_agreement_needs_peer_and_does_not_retroactively_change_messages() {
    let (dir, a, b, linked, la, lb) = pair().await;
    use crate::node::account_documents::tests::{node, pull_document_cycle};
    let sibling = node(&dir.path().join("linked"), &linked);
    sibling
        .set_device_sync_category(crate::node::SyncCategory::History, false)
        .unwrap();
    let mut tasks = tokio::task::JoinSet::new();
    tasks.spawn(a.clone().run_accept_loop(la));
    tasks.spawn(b.clone().run_accept_loop(lb));
    let peer = b.account_id();
    let before = a.enqueue_to_account(&peer, b"before", None).await.unwrap();
    assert!(before.as_bytes().starts_with(b"MTQuiet1"));
    a.flush_delivery(before).await;
    a.set_dm_recall_policy_if(&peer, RecallDecision::Request, None, |commit| commit())
        .await
        .unwrap();
    let offer = a.dm_recall_policy(&peer).unwrap();
    assert!(offer.pending && !offer.incoming);
    assert!(
        a.set_dm_recall_policy_if(
            &peer,
            RecallDecision::Accept,
            offer.revision.as_deref(),
            |commit| commit()
        )
        .await
        .is_err()
    );
    let remote = b.dm_recall_policy(&a.account_id()).unwrap();
    assert!(remote.incoming);
    b.set_dm_recall_policy_if(
        &a.account_id(),
        RecallDecision::Accept,
        remote.revision.as_deref(),
        |commit| commit(),
    )
    .await
    .unwrap();
    let active = a.dm_recall_policy(&peer).unwrap();
    assert!(active.enabled);
    pull_document_cycle(&a, &sibling, &linked).await;
    assert_eq!(sibling.dm_recall_policy(&peer).unwrap(), active);
    let id = EventId::new(sibling.dm_message_id(&peer).unwrap());
    assert_eq!(&id.as_bytes()[16..20], b"MTG1");
    assert!(
        sibling
            .unlimited_recall(
                account_conversation_id(&linked.account_id(), &peer),
                id,
                true,
                false,
                crate::node::node::now_millis()
            )
            .unwrap()
    );
    let during = a.enqueue_to_account(&peer, b"during", None).await.unwrap();
    assert_eq!(&during.as_bytes()[..20], &id.as_bytes()[..20]);
    assert_ne!(during, id);
    a.flush_delivery(during).await;
    a.set_dm_recall_policy_if(
        &peer,
        RecallDecision::Stop,
        active.revision.as_deref(),
        |commit| commit(),
    )
    .await
    .unwrap();
    pull_document_cycle(&a, &sibling, &linked).await;
    assert_eq!(
        sibling.dm_recall_policy(&peer).unwrap(),
        a.dm_recall_policy(&peer).unwrap()
    );
    let after = a.enqueue_to_account(&peer, b"after", None).await.unwrap();
    assert!(after.as_bytes().starts_with(b"MTQuiet1"));
    a.flush_delivery(after).await;
    for (node, other) in [(&a, &b), (&b, &a)] {
        let policy = node.dm_recall_policy(&other.account_id()).unwrap();
        assert!(!policy.enabled);
        assert_eq!(
            policy
                .changes
                .iter()
                .map(|entry| entry.1)
                .collect::<Vec<_>>(),
            [false, true]
        );
        let rows = node.account_history(&other.account_id(), 10).unwrap();
        assert_eq!(
            rows.iter().map(|r| r.unlimited_recall).collect::<Vec<_>>(),
            [false, true, false]
        );
    }
    let rows = a.account_history(&peer, 10).unwrap();
    assert!(a.recall_account(&peer, rows[0].id).await.is_err());
    assert!(a.recall_account(&peer, rows[2].id).await.is_err());
    assert!(
        !b.permits_observed_recall(&a.account_id(), rows[0].id, rows[0].wall_clock + 180_000)
            .unwrap()
    );
    assert!(
        b.permits_observed_recall(&a.account_id(), rows[1].id, rows[1].wall_clock + 180_000)
            .unwrap()
    );
    a.recall_account(&peer, rows[1].id).await.unwrap();
    assert!(a.account_history(&peer, 10).unwrap()[1].recalled);

    // A device's retention cutoff also hides a negotiated recall tombstone.
    // A saved search reference must not reopen a message past the same cutoff.
    let reference = crate::node::search::SearchReference::Account {
        account_id: peer.clone(),
        message_id: Some(rows[2].id),
    };
    assert!(a.search_context(&reference).unwrap().is_some());
    let through = rows.iter().map(|row| row.wall_clock).max().unwrap();
    a.set_local_history_policy(0, through);
    assert!(a.account_history(&peer, 10).unwrap().is_empty());
    assert!(a.search_context(&reference).unwrap().is_none());
    assert!(a.search_recent("after").unwrap().hits.is_empty());
    assert!(
        b.account_history(&a.account_id(), 10)
            .unwrap()
            .iter()
            .any(|row| row.id == rows[2].id)
    );
}

#[tokio::test]
async fn route_less_cancellation_is_retried_only_for_the_certified_peer() {
    let (_dir, a, b, _, _, _) = pair().await;
    let own = a.account_id();
    let peer = b.account_id();
    let control = Control {
        route: DmRoute {
            sender_account: own.clone(),
            recipient_account: peer,
        },
        round: 1,
        proposal: [73; 16],
        proposer: own,
        action: RecallDecision::Cancel,
        wall: crate::node::node::now_millis(),
    };
    let mut fact = Fact::new(&a, control);
    a.publish_fact(&fact, &[]).unwrap();
    let pending = || a.recall_pending.load(std::sync::atomic::Ordering::Acquire);
    assert!(pending());
    let foreign = Announce::new_with_account(
        &DeviceIdentity::generate(),
        &Account::generate(),
        "other",
        1,
    );
    a.retry_recall_publications(&foreign).unwrap();
    assert!(pending());
    let proof = Announce::new_with_account(&b.identity, &b.account, "b", 1);
    a.retry_recall_publications(&proof).unwrap();
    assert!(!pending());
    fact.control.wall += 1;
    assert!(Fact::decode(&serde_json::to_vec(&fact).unwrap(), &b.account_id()).is_none());
}

#[tokio::test]
async fn recovery_confirms_only_still_open_accepted_requests() {
    for (live, cancelled) in [(false, false), (false, true), (true, false), (true, true)] {
        let (_dir, a, b, _, _, _) = pair().await;
        let own = a.account_id();
        let peer = b.account_id();
        let request = Control {
            route: DmRoute {
                sender_account: own.clone(),
                recipient_account: peer.clone(),
            },
            round: 1,
            proposal: [1; 16],
            proposer: own.clone(),
            action: RecallDecision::Request,
            wall: crate::node::node::now_millis(),
        };
        let accept = Control {
            route: DmRoute {
                sender_account: peer.clone(),
                recipient_account: own,
            },
            action: RecallDecision::Accept,
            ..request.clone()
        };
        let cancel = Control {
            action: RecallDecision::Cancel,
            ..request.clone()
        };
        for fact in [
            Fact::new(&a, request),
            Fact::new(&b, accept),
            Fact::new(&a, cancel),
        ]
        .into_iter()
        .take(if cancelled { 3 } else { 2 })
        {
            let bytes = serde_json::to_vec(&fact).unwrap();
            a.save_fact(&fact, &bytes).unwrap();
            if live {
                a.import_recall_fact(&bytes).unwrap();
            }
            assert!(!a.dm_recall_policy(&peer).unwrap().enabled);
        }
        if live {
            a.resume_recall_confirmations().unwrap();
        } else {
            a.recover_recall_facts().unwrap();
        }
        let recovered = a.dm_recall_policy(&peer).unwrap();
        assert_eq!(recovered.enabled, !cancelled);
        assert!(!recovered.pending);
        a.recover_recall_facts().unwrap();
        assert_eq!(a.dm_recall_policy(&peer).unwrap(), recovered);
    }
}
