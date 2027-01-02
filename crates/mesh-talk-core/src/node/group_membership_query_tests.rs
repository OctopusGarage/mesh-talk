//! Admission queries use current signed membership without hydrating messages.
use super::*;
use crate::eventlog::{Author, Event, EventKind};

fn append_messages(node: &Node, channel: crate::eventlog::ConversationId, count: usize) {
    let author = Author::from_ed25519(node.identity.public().ed25519_pub);
    let mut log = node.log.lock().unwrap();
    for _ in 0..count {
        let (parents, lamport) = log.prepare(&channel).unwrap();
        let sequence = log.next_sequence(&channel, &author).unwrap();
        log.append(Event::new(
            &node.identity,
            channel,
            sequence,
            parents,
            lamport,
            1,
            EventKind::Message,
            vec![7; 8192],
        ))
        .unwrap();
    }
}

#[tokio::test]
async fn batch_membership_checks_distinct_device_keys_with_one_checkpoint_read() {
    let root = tempfile::tempdir().unwrap();
    let (node, _) = super::tests::node(&root.path().join("owner"));
    let first = crate::identity::device::DeviceIdentity::generate().public();
    let second = crate::identity::device::DeviceIdentity::generate().public();
    let mut substituted = first.clone();
    substituted.x25519_pub = second.x25519_pub;
    let channel = node
        .create_channel("Shared", vec![first.clone(), second.clone()])
        .await
        .unwrap();
    crate::node::test_support::settle_group_metadata(&node, channel);
    let before = node.channel_checkpoints.state_hydrations();
    let key = |peer: &PublicIdentity| (peer.ed25519_pub, peer.x25519_pub);
    let mut remaining = [(&first, 1), (&second, 2), (&substituted, 3)]
        .map(|(peer, rank)| (key(peer), rank))
        .into_iter()
        .collect();
    let resolved_all = node
        .visit_shared_group_members(MembershipQuery::Remaining(&mut remaining))
        .unwrap();
    assert!(!resolved_all);
    assert_eq!(remaining, [(key(&substituted), 3)].into());
    assert_eq!(node.channel_checkpoints.state_hydrations() - before, 1);
}

#[tokio::test]
async fn membership_pages_stop_at_first_match_and_recheck_every_group_on_a_miss() {
    use crate::storage::database::observations::READ_GUARDS;
    let root = tempfile::tempdir().unwrap();
    let (node, _) = super::tests::node(&root.path().join("owner"));
    let peer = crate::identity::device::DeviceIdentity::generate().public();
    let other = crate::identity::device::DeviceIdentity::generate().public();
    for _ in 0..9 {
        let id = node
            .create_channel("Shared", vec![peer.clone()])
            .await
            .unwrap();
        crate::node::test_support::settle_group_metadata(&node, id);
    }
    let hydrations = || node.channel_checkpoints.state_hydrations();
    let before = (READ_GUARDS.get(), hydrations());
    assert!(node.group_member(&peer).unwrap());
    assert_eq!(
        (READ_GUARDS.get() - before.0, hydrations() - before.1),
        (1, 1)
    );

    let checks = || {
        use crate::node::channel::graph::REQUIRE_SOURCE_SQL;
        use crate::storage::profile::participant::event_ownership::CHECK_EVENT_OWNER_SQL;
        use rusqlite::StatementStatus;
        node.storage
            .database()
            .read(|c| {
                Ok((
                    c.prepare_cached(CHECK_EVENT_OWNER_SQL)?
                        .get_status(StatementStatus::Run),
                    c.prepare_cached(REQUIRE_SOURCE_SQL)?
                        .get_status(StatementStatus::Run),
                ))
            })
            .unwrap()
    };
    let start = checks();
    let before = (READ_GUARDS.get(), hydrations());
    for _ in 0..3 {
        assert!(!node.group_member(&other).unwrap());
    }
    let reads = READ_GUARDS.get() - before.0;
    eprintln!("three nine-group misses used {reads} reads");
    assert_eq!(hydrations() - before.1, 27, "no cached negative decision");
    assert_eq!(reads, 6, "one full page and one short tail per pass");
    let end = checks();
    assert_eq!(
        (end.0 - start.0, end.1 - start.1),
        (6, 27),
        "share the owner check while retaining each exact source check"
    );

    // A stale source in the middle must yield before inspecting later groups.
    let ids = node.channels.lock().unwrap().channel_ids();
    append_messages(&node, ids[4], 1);
    let before = hydrations();
    {
        let log = node.log.lock().unwrap();
        assert!(matches!(
            node.channel_checkpoints
                .visit_membership_page(
                    log.repository().unwrap(),
                    &ids,
                    &node.identity.public(),
                    &mut MembershipQuery::<()>::Device(&other),
                )
                .unwrap(),
            MembershipPage::Prepare(4)
        ));
    }
    assert_eq!(hydrations() - before, 4);
    for _ in 0..64 {
        match node.group_member(&other) {
            Ok(false) => break,
            Err(LogError::StaleCursor) => continue,
            result => panic!("unexpected membership during repair: {result:?}"),
        }
    }
    assert!(!node.group_member(&other).unwrap());

    let id = node
        .create_channel("Fresh", vec![other.clone()])
        .await
        .unwrap();
    crate::node::test_support::settle_group_metadata(&node, id);
    assert!(node.group_member(&other).unwrap());
}

#[tokio::test]
async fn current_group_membership_warm_queries_read_no_historical_bodies() {
    for count in [32, 128] {
        let root = tempfile::tempdir().unwrap();
        let (node, _) = super::tests::node(&root.path().join("alice"));
        let peer = crate::identity::device::DeviceIdentity::generate();
        let group = node
            .create_channel("Query", vec![peer.public()])
            .await
            .unwrap();
        append_messages(&node, group, count);
        crate::node::test_support::settle_group_metadata(&node, group);
        let before = node
            .log
            .lock()
            .unwrap()
            .repository()
            .unwrap()
            .body_read_counts();
        for _ in 0..3 {
            assert!(node.group_member(&peer.public()).unwrap());
        }
        assert_eq!(
            node.log
                .lock()
                .unwrap()
                .repository()
                .unwrap()
                .body_read_counts(),
            before,
            "ready admission must not re-read {count} historical Message bodies"
        );
    }
}

#[tokio::test]
async fn current_group_membership_unapplied_leave_fails_closed_and_advances_boundedly() {
    let root = tempfile::tempdir().unwrap();
    let (node, _) = super::tests::node(&root.path().join("alice"));
    let peer = crate::identity::device::DeviceIdentity::generate();
    let group = node
        .create_channel("Query", vec![peer.public()])
        .await
        .unwrap();
    crate::node::test_support::settle_group_metadata(&node, group);
    append_messages(&node, group, 128);
    let leave = {
        let log = node.log.lock().unwrap();
        let (parents, lamport) = log.prepare(&group).unwrap();
        Event::new(
            &peer,
            group,
            1,
            parents,
            lamport,
            1,
            EventKind::ChannelLeave,
            vec![],
        )
    };
    node.log.lock().unwrap().append(leave).unwrap();
    assert!(
        node.channels
            .lock()
            .unwrap()
            .state(&group)
            .unwrap()
            .members()
            .contains(&peer.public()),
        "fixture must retain the stale live-book grant"
    );
    let mut completed = false;
    for _ in 0..1024 {
        let before = node
            .log
            .lock()
            .unwrap()
            .repository()
            .unwrap()
            .body_read_counts();
        let result = node.group_member(&peer.public());
        let after = node
            .log
            .lock()
            .unwrap()
            .repository()
            .unwrap()
            .body_read_counts();
        assert!(
            after.0.saturating_sub(before.0) <= 64,
            "one pending membership turn must retain its preparation body-read budget"
        );
        match result {
            Ok(false) => {
                completed = true;
                break;
            }
            Err(LogError::StaleCursor) => {}
            Ok(true) => {
                panic!("unapplied signed leave must not authorize the stale live-book member")
            }
            Err(error) => panic!("membership preparation failed: {error}"),
        }
    }
    assert!(
        completed,
        "bounded membership turns must eventually consume the signed leave"
    );
    let before = node
        .log
        .lock()
        .unwrap()
        .repository()
        .unwrap()
        .body_read_counts();
    assert!(!node.group_member(&peer.public()).unwrap());
    assert_eq!(
        node.log
            .lock()
            .unwrap()
            .repository()
            .unwrap()
            .body_read_counts(),
        before
    );
}

#[tokio::test]
async fn group_voice_member_requires_the_exact_accepted_device() {
    let root = tempfile::tempdir().unwrap();
    let (node, _) = super::tests::node(&root.path().join("alice"));
    let (invitee, _) = super::tests::node(&root.path().join("bob"));
    let group = node
        .create_channel_invited("Voice", vec![invitee.identity.public()])
        .await
        .unwrap();
    let accepted_group = node
        .create_channel("Accepted voice", vec![invitee.identity.public()])
        .await
        .unwrap();
    crate::node::test_support::settle_group_metadata(&node, accepted_group);
    node.roster.lock().unwrap().update(
        &invitee.own_group_proof(),
        std::net::Ipv4Addr::LOCALHOST.into(),
        &node.user_id(),
    );
    crate::node::test_support::settle_group_metadata(&node, group);
    assert_eq!(
        node.group_voice_member(group, &node.user_id()).unwrap(),
        Some(node.account_id())
    );
    assert_eq!(
        node.group_voice_member(group, &invitee.user_id()).unwrap(),
        None
    );
    assert_eq!(
        node.group_voice_member(accepted_group, &invitee.user_id())
            .unwrap(),
        Some(invitee.account_id())
    );
    // Losing direct discovery does not revoke signed group membership.
    node.roster
        .lock()
        .unwrap()
        .forget(&invitee.identity.public());
    assert_eq!(
        node.group_voice_member(accepted_group, &invitee.user_id())
            .unwrap(),
        Some(invitee.account_id())
    );
    assert_eq!(
        node.group_voice_member(group, &invitee.user_id()).unwrap(),
        None
    );
    assert_eq!(
        node.group_voice_member(
            crate::eventlog::ConversationId::new([91; 32]),
            &node.user_id()
        )
        .unwrap(),
        None
    );
}
