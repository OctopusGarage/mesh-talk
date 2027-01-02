//! Search regressions live beside the search implementation so unrelated node
//! features can evolve without editing the large shared node test file.

use super::*;
use crate::discovery::announce::Announce;
use crate::discovery::roster::Roster;
use crate::identity::device::DeviceIdentity;
use crate::node::{DmEnvelope, MessageBody, MessageProtection};
use std::net::{IpAddr, Ipv4Addr};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::mpsc;

// Authored controls invalidate the canonical source. Drive the same bounded
// projection turns as the runtime before asserting the settled search result.
fn settle_channel_reads(node: &Node, channel: crate::eventlog::ConversationId) {
    for _ in 0..256 {
        if matches!(
            node.channel_checkpoints.source_binding(channel),
            Ok(Some(_))
        ) {
            node.process_channel_recalls(channel).unwrap();
            assert!(
                node.channel_checkpoints
                    .history_read_ready(channel)
                    .unwrap()
            );
            return;
        }
        let log = node.log.lock().unwrap();
        node.channel_checkpoints
            .project_step(log.repository().unwrap(), &node.identity, channel)
            .unwrap();
    }
    panic!("finite channel checkpoint did not settle");
}

#[tokio::test]
async fn search_finds_a_sent_dm_by_keyword() {
    let me = DeviceIdentity::generate();
    let peer = DeviceIdentity::generate();
    let dir = tempfile::tempdir().unwrap();
    let roster = Arc::new(Mutex::new(Roster::default()));
    roster.lock().unwrap().update(
        &Announce::new(&peer, "Peer", 1),
        IpAddr::V4(Ipv4Addr::LOCALHOST),
        &me.public().user_id(),
    );
    let account = crate::identity::account::Account::generate();
    roster.lock().unwrap().update(
        &Announce::new_with_account(&peer, &account, "Peer", 1),
        IpAddr::V4(Ipv4Addr::LOCALHOST),
        &me.public().user_id(),
    );
    let original_roster = roster.clone();
    let (dm, _a) = mpsc::unbounded_channel();
    let (ch, _b) = mpsc::unbounded_channel();
    let (f, _c) = mpsc::unbounded_channel();
    let node = Node::open(
        me,
        roster,
        dm,
        ch,
        f,
        &dir.path().join("m.log"),
        &dir.path().join("m-sent.log"),
        "pw",
    )
    .unwrap();

    // No peer is reachable (port 1), but send_dm still records to the sidecar.
    let peer_uid = peer.public().user_id();
    let _ = node.send_dm(&peer_uid, b"lunch at noon tomorrow").await; // delivery fails; sidecar written
    let hits = node.search("NOON").unwrap();
    assert_eq!(hits.len(), 1);
    assert!(hits[0].from_me);
    assert_eq!(hits[0].label, "Peer");
    assert_eq!(hits[0].target, peer_uid);
    assert_eq!(
        hits[0].account_id.as_deref(),
        Some(account.account_id().as_str())
    );
    original_roster.lock().unwrap().evict_stale(Duration::ZERO);
    assert!(original_roster.lock().unwrap().peers().is_empty());
    let offline_hits = node.search("NOON").unwrap();
    assert_eq!(offline_hits.len(), 1);
    assert_eq!(node.search_recent("NOON").unwrap().hits.len(), 1);
    assert_eq!(offline_hits[0].target, peer_uid);
    assert_eq!(
        offline_hits[0].account_id.as_deref(),
        Some(account.account_id().as_str())
    );
    original_roster.lock().unwrap().update(
        &Announce::new_post_office_with_account(&peer, &account, "Relay", 1),
        IpAddr::V4(Ipv4Addr::LOCALHOST),
        &node.user_id(),
    );
    assert!(node.search("NOON").unwrap().is_empty());
    assert!(node.search_recent("NOON").unwrap().hits.is_empty());
    assert!(node.search("   ").unwrap().is_empty());
    assert!(node.search("absent-keyword").unwrap().is_empty());
}

#[test]
fn search_finds_account_message_after_contact_goes_offline() {
    use crate::node::DmEnvelope;
    use crate::node::conversation::account_conversation_id;

    let dir = tempfile::tempdir().unwrap();
    let (dm, _dm_rx) = mpsc::unbounded_channel();
    let (ch, _ch_rx) = mpsc::unbounded_channel();
    let (file, _file_rx) = mpsc::unbounded_channel();
    let node = Node::open(
        DeviceIdentity::generate(),
        Arc::new(Mutex::new(Roster::default())),
        dm,
        ch,
        file,
        &dir.path().join("messages.log"),
        &dir.path().join("sent.log"),
        "pw",
    )
    .unwrap();
    let own = node.account_id();
    let contact = "a".repeat(32);
    let conversation = account_conversation_id(&own, &contact);
    let message = DmEnvelope::new(
        own,
        contact.clone(),
        [7; 32],
        MessageBody::new(b"offline project notes".to_vec(), None).encode(),
    );
    node.sentlog
        .lock()
        .unwrap()
        .record(conversation, 1, 1, &message.encode())
        .unwrap();

    assert_eq!(node.known_account_ids().unwrap(), vec![contact.clone()]);
    let hits = node.search("PROJECT").unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].target, contact);
    assert_eq!(hits[0].text, b"offline project notes");
    assert_eq!(node.search_recent("PROJECT").unwrap().hits.len(), 1);
}

#[test]
fn search_does_not_present_a_relay_only_account_as_a_contact() {
    use crate::node::DmEnvelope;
    use crate::node::conversation::account_conversation_id;

    let dir = tempfile::tempdir().unwrap();
    let me = DeviceIdentity::generate();
    let relay = DeviceIdentity::generate();
    let relay_account = crate::identity::account::Account::generate();
    let roster = Arc::new(Mutex::new(Roster::default()));
    roster.lock().unwrap().update(
        &Announce::new_post_office_with_account(&relay, &relay_account, "Relay", 1),
        IpAddr::V4(Ipv4Addr::LOCALHOST),
        &me.public().user_id(),
    );
    let (dm, _dm_rx) = mpsc::unbounded_channel();
    let (ch, _ch_rx) = mpsc::unbounded_channel();
    let (file, _file_rx) = mpsc::unbounded_channel();
    let node = Node::open(
        me,
        roster,
        dm,
        ch,
        file,
        &dir.path().join("messages.log"),
        &dir.path().join("sent.log"),
        "pw",
    )
    .unwrap();
    let own = node.account_id();
    let relay_id = relay_account.account_id();
    let message = DmEnvelope::new(
        own.clone(),
        relay_id.clone(),
        [8; 32],
        MessageBody::new(b"relay diagnostic token".to_vec(), None).encode(),
    );
    node.sentlog
        .lock()
        .unwrap()
        .record(
            account_conversation_id(&own, &relay_id),
            1,
            1,
            &message.encode(),
        )
        .unwrap();

    assert!(node.known_account_ids().unwrap().contains(&relay_id));
    assert!(node.search("diagnostic").unwrap().is_empty());
    assert!(node.search_recent("diagnostic").unwrap().hits.is_empty());

    // A durable proof may still describe the same device as an ordinary peer
    // while its current signed announcement advertises the relay role.
    node.configure_privacy(
        dir.path(),
        "pw",
        &node.signed_announce("Me", 1),
        Arc::new(crate::discovery::DiscoveryVisibility::new(true)),
    )
    .unwrap();
    node.privacy
        .state
        .write()
        .unwrap()
        .as_mut()
        .unwrap()
        .proofs
        .record(&Announce::new_with_account(
            &relay,
            &relay_account,
            "Former contact",
            1,
        ))
        .unwrap();
    assert!(node.search("diagnostic").unwrap().is_empty());
    assert!(node.search_recent("diagnostic").unwrap().hits.is_empty());
}

#[tokio::test]
async fn search_excludes_recalled_account_text() {
    use crate::eventlog::event::EventId;
    use crate::node::DmEnvelope;
    use crate::node::conversation::account_conversation_id;

    let dir = tempfile::tempdir().unwrap();
    let (dm, _) = mpsc::unbounded_channel();
    let (ch, _) = mpsc::unbounded_channel();
    let (file, _) = mpsc::unbounded_channel();
    let node = Node::open(
        DeviceIdentity::generate(),
        Arc::new(Mutex::new(Roster::default())),
        dm,
        ch,
        file,
        &dir.path().join("messages.log"),
        &dir.path().join("sent.log"),
        "pw",
    )
    .unwrap();
    let own = node.account_id();
    let contact = "b".repeat(32);
    let conv = account_conversation_id(&own, &contact);
    let recalled = EventId::new([1; 32]);
    let now = crate::node::node::now_millis();
    for (seq, id, text) in [
        (1, recalled, b"withdrawn account text".as_slice()),
        (
            2,
            EventId::new([2; 32]),
            b"retained account text".as_slice(),
        ),
    ] {
        let message = DmEnvelope::new(
            own.clone(),
            contact.clone(),
            *id.as_bytes(),
            MessageBody::new(text.to_vec(), None).encode(),
        );
        node.sentlog
            .lock()
            .unwrap()
            .record(conv, seq, now, &message.encode())
            .unwrap();
    }
    assert_eq!(node.search("account text").unwrap().len(), 2);
    node.recall_account(&contact, recalled).await.unwrap();
    assert!(node.search("withdrawn").unwrap().is_empty());
    assert!(node.search_recent("withdrawn").unwrap().hits.is_empty());
    assert_eq!(node.search("retained").unwrap().len(), 1);
}

#[tokio::test]
async fn search_excludes_recalled_channel_text() {
    let dir = tempfile::tempdir().unwrap();
    let (dm, _) = mpsc::unbounded_channel();
    let (ch, _) = mpsc::unbounded_channel();
    let (file, _) = mpsc::unbounded_channel();
    let node = Node::open(
        DeviceIdentity::generate(),
        Arc::new(Mutex::new(Roster::default())),
        dm,
        ch,
        file,
        &dir.path().join("messages.log"),
        &dir.path().join("sent.log"),
        "pw",
    )
    .unwrap();
    let channel = node.create_channel("project", vec![]).await.unwrap();
    node.send_channel_message(channel, b"withdrawn channel text")
        .await
        .unwrap();
    node.send_channel_message(channel, b"retained channel text")
        .await
        .unwrap();
    let recalled = node
        .channel_history(channel, 10)
        .unwrap()
        .into_iter()
        .find(|entry| entry.text == b"withdrawn channel text")
        .unwrap()
        .id;
    assert_eq!(node.search("channel text").unwrap().len(), 2);
    node.recall_channel(channel, recalled).await.unwrap();
    settle_channel_reads(&node, channel);
    assert!(node.search("withdrawn").unwrap().is_empty());
    assert!(node.search_recent("withdrawn").unwrap().hits.is_empty());
    assert_eq!(node.search("retained").unwrap().len(), 1);
}

fn recent_search_node(dir: &std::path::Path) -> Arc<Node> {
    recent_search_node_with_identity(dir, DeviceIdentity::generate())
}

fn recent_search_node_with_identity(dir: &std::path::Path, identity: DeviceIdentity) -> Arc<Node> {
    let (dm, _) = mpsc::unbounded_channel();
    let (channel, _) = mpsc::unbounded_channel();
    let (file, _) = mpsc::unbounded_channel();
    Node::open(
        identity,
        Arc::new(Mutex::new(Roster::default())),
        dm,
        channel,
        file,
        &dir.join("messages.log"),
        &dir.join("sent.log"),
        "pw",
    )
    .unwrap()
}

#[test]
fn recent_search_distinguishes_equal_account_text_and_deduplicates_sibling_copies() {
    use crate::eventlog::event::EventId;
    use crate::node::DmEnvelope;

    let dir = tempfile::tempdir().unwrap();
    let node = recent_search_node(dir.path());
    let own = node.account_id();
    let contact = "a".repeat(32);
    let conversation = account_conversation_id(&own, &contact);
    let body = MessageBody::new(b"identical project notes".to_vec(), None).encode();
    for index in 1..=2 {
        let envelope = DmEnvelope::new(own.clone(), contact.clone(), [index; 32], body.clone());
        node.sentlog
            .lock()
            .unwrap()
            .record(conversation, u64::from(index), 42, &envelope.encode())
            .unwrap();
        // A sibling copy has a transport ID distinct from the logical ID.
        node.received
            .lock()
            .unwrap()
            .record(
                conversation,
                own.clone(),
                42,
                &envelope.encode(),
                EventId::new([index + 10; 32]),
            )
            .unwrap();
    }
    let response = node.search_recent("PROJECT").unwrap();
    assert_eq!(response.per_conversation_limit, 2000);
    assert_eq!(response.hits.len(), 2);
    let history = node.account_history(&contact, 10).unwrap();
    for (hit, expected) in response.hits.iter().zip(history.iter().rev()) {
        assert_eq!(
            hit.reference,
            SearchReference::Account {
                account_id: contact.clone(),
                message_id: Some(expected.id)
            }
        );
        assert!(hit.hit.from_me);
        assert_eq!(hit.hit.target, contact);
        assert_eq!(hit.hit.text, b"identical project notes");
    }
}

#[tokio::test]
async fn recent_search_channel_reference_matches_history_and_excludes_recall() {
    let dir = tempfile::tempdir().unwrap();
    let node = recent_search_node(dir.path());
    let channel = node.create_channel("project", vec![]).await.unwrap();
    node.send_channel_message(channel, b"canonical channel token")
        .await
        .unwrap();
    let id = node.channel_history(channel, 10).unwrap()[0].id;
    let response = node.search_recent("channel token").unwrap();
    assert_eq!(response.hits.len(), 1);
    assert_eq!(
        response.hits[0].reference,
        SearchReference::Channel {
            channel_id: channel,
            message_id: Some(id)
        }
    );
    node.recall_channel(channel, id).await.unwrap();
    settle_channel_reads(&node, channel);
    assert!(node.search_recent("channel token").unwrap().hits.is_empty());
}

#[tokio::test]
async fn recent_search_recovered_channel_send_preserves_original_id() {
    use crate::eventlog::event::EventId;

    let dir = tempfile::tempdir().unwrap();
    let node = recent_search_node(dir.path());
    let channel = node.create_channel("archive", vec![]).await.unwrap();
    let plaintext = MessageBody::new(b"recovered archive token".to_vec(), None).encode();
    node.sentlog
        .lock()
        .unwrap()
        .record(channel, 900, 42, &plaintext)
        .unwrap();
    let entry = node.sentlog.lock().unwrap().entries(&channel)[0].clone();
    let original = EventId::new([99; 32]);
    node.recovered_sent_ids
        .lock()
        .unwrap()
        .as_mut()
        .unwrap()
        .record(&entry, original)
        .unwrap();
    assert_eq!(node.channel_history(channel, 10).unwrap()[0].id, original);
    assert_eq!(
        node.search_recent("archive token").unwrap().hits[0].reference,
        SearchReference::Channel {
            channel_id: channel,
            message_id: Some(original)
        }
    );
}

#[test]
fn recent_search_legacy_receive_is_device_scoped_and_unresolved_send_is_unavailable() {
    use crate::eventlog::event::EventId;

    let dir = tempfile::tempdir().unwrap();
    let node = recent_search_node(dir.path());
    let peer = DeviceIdentity::generate();
    node.roster.lock().unwrap().update(
        &Announce::new_with_account(
            &peer,
            &crate::identity::account::Account::generate(),
            "Legacy",
            1,
        ),
        IpAddr::V4(Ipv4Addr::LOCALHOST),
        &node.user_id(),
    );
    let conversation = dm_conversation_id(&node.identity.public(), &peer.public());
    let body = MessageBody::new(b"legacy token".to_vec(), None).encode();
    let received_id = EventId::new([17; 32]);
    node.received
        .lock()
        .unwrap()
        .record(conversation, peer.user_id(), 10, &body, received_id)
        .unwrap();
    node.sentlog
        .lock()
        .unwrap()
        .record(conversation, 999, 20, &body)
        .unwrap();
    let response = node.search_recent("legacy token").unwrap();
    assert_eq!(response.hits.len(), 2);
    assert_eq!(
        response.hits[0].reference,
        SearchReference::LegacyDevice {
            device_id: peer.user_id(),
            message_id: None
        }
    );
    assert_eq!(
        response.hits[1].reference,
        SearchReference::LegacyDevice {
            device_id: peer.user_id(),
            message_id: Some(received_id)
        }
    );
}

#[test]
fn recent_search_reports_recent_window_and_does_not_find_older_match() {
    use crate::node::DmEnvelope;

    let dir = tempfile::tempdir().unwrap();
    let node = recent_search_node(dir.path());
    let own = node.account_id();
    let contact = "b".repeat(32);
    let conversation = account_conversation_id(&own, &contact);
    for index in 0..=2000u64 {
        let mut id = [1; 32];
        id[..8].copy_from_slice(&index.to_le_bytes());
        let text = if index == 0 {
            b"older needle".as_slice()
        } else {
            b"recent row".as_slice()
        };
        let envelope = DmEnvelope::new(
            own.clone(),
            contact.clone(),
            id,
            MessageBody::new(text.to_vec(), None).encode(),
        );
        node.sentlog
            .lock()
            .unwrap()
            .record(conversation, index, index, &envelope.encode())
            .unwrap();
    }
    let response = node.search_recent("needle").unwrap();
    assert_eq!(response.per_conversation_limit, 2000);
    assert!(response.hits.is_empty());
    assert_eq!(node.search_recent("recent row").unwrap().hits.len(), 2000);
    assert!(node.search_recent("  ").unwrap().hits.is_empty());
}

#[test]
fn recent_search_excludes_expired_account_plaintext() {
    use crate::node::DmEnvelope;

    let dir = tempfile::tempdir().unwrap();
    let node = recent_search_node(dir.path());
    let own = node.account_id();
    let contact = "c".repeat(32);
    let conversation = account_conversation_id(&own, &contact);
    let envelope = DmEnvelope::new(
        own,
        contact,
        [11; 32],
        crate::expiry::wrap(
            &MessageBody::new(b"expired token".to_vec(), None).encode(),
            Some(1),
        ),
    );
    node.sentlog
        .lock()
        .unwrap()
        .record(conversation, 1, 1, &envelope.encode())
        .unwrap();
    assert!(node.search_recent("expired token").unwrap().hits.is_empty());
}

#[tokio::test]
async fn recent_search_includes_durably_accepted_message_before_sidecar_recovery() {
    let dir = tempfile::tempdir().unwrap();
    let node = recent_search_node(dir.path());
    let peer = DeviceIdentity::generate();
    let account = crate::identity::account::Account::generate();
    node.roster.lock().unwrap().update(
        &Announce::new_with_account(&peer, &account, "Peer", 1),
        IpAddr::V4(Ipv4Addr::LOCALHOST),
        &node.user_id(),
    );
    node.sentlog
        .lock()
        .unwrap()
        .fail_appends_for_test(true)
        .unwrap();
    let id = node
        .enqueue_to_account(&account.account_id(), b"accepted WAL token", None)
        .await
        .unwrap();
    assert_eq!(
        node.delivery.lock().unwrap().pending_transactions().len(),
        1
    );
    assert_eq!(
        node.account_history(&account.account_id(), 10).unwrap()[0].id,
        id
    );
    let response = node.search_recent("WAL token").unwrap();
    assert_eq!(response.hits.len(), 1);
    assert_eq!(
        response.hits[0].reference,
        SearchReference::Account {
            account_id: account.account_id(),
            message_id: Some(id)
        }
    );
    node.sentlog
        .lock()
        .unwrap()
        .fail_appends_for_test(false)
        .unwrap();
}

#[test]
fn search_context_selects_exact_old_account_id_and_bounded_canonical_neighbors() {
    use crate::{eventlog::event::EventId, node::DmEnvelope};
    let dir = tempfile::tempdir().unwrap();
    let node = recent_search_node(dir.path());
    let own = node.account_id();
    let contact = "d".repeat(32);
    let conversation = account_conversation_id(&own, &contact);
    for index in 1..=600u64 {
        let mut id = [1; 32];
        id[..8].copy_from_slice(&index.to_le_bytes());
        let envelope = DmEnvelope::new(
            own.clone(),
            contact.clone(),
            id,
            MessageBody::new(b"equal text".to_vec(), None).encode(),
        );
        node.sentlog
            .lock()
            .unwrap()
            .record(conversation, index, index, &envelope.encode())
            .unwrap();
    }
    let history = node.account_history(&contact, usize::MAX).unwrap();
    let reference = SearchReference::Account {
        account_id: contact.clone(),
        message_id: Some(history[50].id),
    };
    let context = node.search_context(&reference).unwrap().unwrap();
    let selected = node
        .search_selected(&[
            SearchReference::Account {
                account_id: contact.clone(),
                message_id: Some(history[88].id),
            },
            SearchReference::Account {
                account_id: "e".repeat(32),
                message_id: Some(history[50].id),
            },
            reference.clone(),
        ])
        .unwrap();
    assert_eq!(selected[0].as_ref().unwrap().id, history[88].id);
    assert!(selected[1].is_none());
    assert_eq!(selected[2].as_ref().unwrap().id, history[50].id);
    assert!(node.search_selected(&vec![reference.clone(); 21]).is_err());
    assert_eq!(context.newer_entries, 549);
    assert_eq!(context.messages.len(), 51);
    assert_eq!(
        context.messages.iter().map(|e| e.id).collect::<Vec<_>>(),
        history[25..76].iter().map(|e| e.id).collect::<Vec<_>>()
    );
    assert!(context.messages.iter().all(|e| e.recalled_text.is_none()));
    for message_id in [
        None,
        Some(EventId::new([0; 32])),
        Some(EventId::new([99; 32])),
    ] {
        assert!(
            node.search_context(&SearchReference::Account {
                account_id: contact.clone(),
                message_id
            })
            .unwrap()
            .is_none()
        );
    }
    assert!(
        node.search_context(&SearchReference::Account {
            account_id: "e".repeat(32),
            message_id: Some(history[50].id)
        })
        .unwrap()
        .is_none()
    );
}

#[test]
fn account_activity_preserves_input_order_and_skips_expired_newer_rows() {
    use crate::node::DmEnvelope;
    let dir = tempfile::tempdir().unwrap();
    let node = recent_search_node(dir.path());
    let own = node.account_id();
    let first = "c".repeat(32);
    let second = "a".repeat(32);
    let now = node.expiry_now();
    for (index, peer, clock) in [
        (1u8, &first, now - 50),
        (2, &second, now - 80),
        (3, &second, now),
    ] {
        let body = MessageBody::new(b"activity".to_vec(), None).encode();
        let body = if index == 3 {
            crate::expiry::wrap(&body, Some(1))
        } else {
            body
        };
        let envelope = DmEnvelope::new(own.clone(), peer.clone(), [index; 32], body);
        node.sentlog
            .lock()
            .unwrap()
            .record(
                account_conversation_id(&own, peer),
                u64::from(index),
                clock,
                &envelope.encode(),
            )
            .unwrap();
    }
    assert_eq!(
        node.account_activity_ms(&[second.clone(), first.clone(), "e".repeat(32), second])
            .unwrap(),
        [now - 80, now - 50, 0, now - 80],
    );
    assert!(node.account_activity_ms(&vec![first; 129]).is_err());
}

#[tokio::test]
async fn search_context_rejects_recall_and_expiry_and_scrubs_neighbor_recalled_text() {
    use crate::{eventlog::event::EventId, node::DmEnvelope};
    let dir = tempfile::tempdir().unwrap();
    let node = recent_search_node(dir.path());
    let own = node.account_id();
    let contact = "c".repeat(32);
    let conversation = account_conversation_id(&own, &contact);
    for index in 1..=3u8 {
        let body = MessageBody::new(b"secret".to_vec(), None).encode();
        let body = if index == 3 {
            crate::expiry::wrap(&body, Some(1))
        } else {
            body
        };
        let envelope = DmEnvelope::new(own.clone(), contact.clone(), [index; 32], body);
        node.sentlog
            .lock()
            .unwrap()
            .record(
                conversation,
                u64::from(index),
                crate::node::node::now_millis(),
                &envelope.encode(),
            )
            .unwrap();
    }
    node.recall_account(&contact, EventId::new([1; 32]))
        .await
        .unwrap();
    for index in [1, 3] {
        assert!(
            node.search_context(&SearchReference::Account {
                account_id: contact.clone(),
                message_id: Some(EventId::new([index; 32]))
            })
            .unwrap()
            .is_none()
        );
    }
    let matches = node
        .search_recent_account_where(&contact, "secret", 10, |_| true)
        .unwrap();
    assert!(
        node.search_recent_account_where(&contact, "secret", 10, |_| false)
            .unwrap()
            .hits
            .is_empty()
    );
    assert_eq!(matches.hits.len(), 1);
    assert_eq!(
        matches.hits[0].reference,
        SearchReference::Account {
            account_id: contact.clone(),
            message_id: Some(EventId::new([2; 32])),
        }
    );
    // A recalled anchor still has an ordered tombstone for paging. It
    // grants no body or edit access, and search above still rejects it.
    let page = node
        .account_history_window(&contact, EventId::new([1; 32]))
        .unwrap()
        .unwrap();
    assert_eq!(page.messages.len(), 2);
    assert!(page.messages[0].recalled);
    assert!(page.messages[0].text.is_empty());
    assert!(page.messages.iter().all(|e| e.recalled_text.is_none()));
    assert!(
        node.account_history_window(&contact, EventId::new([3; 32]))
            .unwrap()
            .is_none()
    );
    let context = node
        .search_context(&SearchReference::Account {
            account_id: contact,
            message_id: Some(EventId::new([2; 32])),
        })
        .unwrap()
        .unwrap();
    assert!(context.messages.iter().any(|e| e.recalled));
    assert!(context.messages.iter().all(|e| e.recalled_text.is_none()));
}

#[test]
fn search_context_preserves_legacy_namespace_after_verified_account_binding() {
    use crate::eventlog::event::EventId;
    let dir = tempfile::tempdir().unwrap();
    let node = recent_search_node(dir.path());
    let peer = DeviceIdentity::generate();
    let account = crate::identity::account::Account::generate();
    node.roster.lock().unwrap().update(
        &Announce::new_with_account(&peer, &account, "Legacy", 1),
        IpAddr::V4(Ipv4Addr::LOCALHOST),
        &node.user_id(),
    );
    let conversation = dm_conversation_id(&node.identity.public(), &peer.public());
    let id = EventId::new([17; 32]);
    node.received
        .lock()
        .unwrap()
        .record(
            conversation,
            peer.user_id(),
            10,
            &MessageBody::new(b"legacy".to_vec(), None).encode(),
            id,
        )
        .unwrap();
    assert_eq!(
        node.search_context(&SearchReference::LegacyDevice {
            device_id: peer.user_id(),
            message_id: Some(id)
        })
        .unwrap()
        .unwrap()
        .messages[0]
            .text,
        b"legacy"
    );
    assert!(
        node.search_context(&SearchReference::Account {
            account_id: account.account_id(),
            message_id: Some(id)
        })
        .unwrap()
        .is_none()
    );
    node.roster.lock().unwrap().update(
        &Announce::new_post_office_with_account(&peer, &account, "Relay", 1),
        IpAddr::V4(Ipv4Addr::LOCALHOST),
        &node.user_id(),
    );
    assert!(
        node.search_context(&SearchReference::LegacyDevice {
            device_id: peer.user_id(),
            message_id: Some(id)
        })
        .unwrap()
        .is_none()
    );
}

#[tokio::test]
async fn search_context_channel_uses_canonical_exact_identity() {
    let dir = tempfile::tempdir().unwrap();
    let node = recent_search_node(dir.path());
    let channel = node.create_channel("context", vec![]).await.unwrap();
    for _ in 0..3 {
        node.send_channel_message(channel, b"duplicate")
            .await
            .unwrap();
    }
    let history = node.channel_history(channel, 10).unwrap();
    let reference = SearchReference::Channel {
        channel_id: channel,
        message_id: Some(history[1].id),
    };
    assert_eq!(
        node.search_context(&reference)
            .unwrap()
            .unwrap()
            .messages
            .iter()
            .map(|e| e.id)
            .collect::<Vec<_>>(),
        history.iter().map(|e| e.id).collect::<Vec<_>>()
    );
    let selected = || {
        node.search_selected(std::slice::from_ref(&reference))
            .unwrap()
            .pop()
            .unwrap()
            .unwrap()
    };
    assert_eq!(selected().id, history[1].id);
    node.recall_channel(channel, history[1].id).await.unwrap();
    settle_channel_reads(&node, channel);
    assert!(node.search_context(&reference).unwrap().is_none());
    let tombstone = selected();
    assert!(tombstone.recalled && tombstone.text.is_empty() && tombstone.recalled_text.is_none());
    let window = node
        .channel_history_window(channel, history[1].id)
        .unwrap()
        .unwrap();
    let anchor = &window.messages[1];
    assert_eq!(anchor.id, history[1].id);
    assert!(anchor.recalled && anchor.text.is_empty() && anchor.recalled_text.is_none());
    let other = node.create_channel("other", vec![]).await.unwrap();
    node.send_channel_message(other, b"duplicate")
        .await
        .unwrap();
    let matches = node
        .search_recent_channel_where(channel, "DuPliCate", 10, |_| true)
        .unwrap();
    assert_eq!(matches.hits.len(), 2);
    assert!(matches.hits.iter().all(|hit| {
        matches!(hit.reference, SearchReference::Channel { channel_id, message_id: Some(id) }
            if channel_id == channel && id != history[1].id)
    }));
    let selected = node
        .search_recent_channel_where(channel, "duplicate", 1, |entry| entry.id == history[0].id)
        .unwrap();
    assert_eq!(selected.hits.len(), 1);
    assert_eq!(
        selected.hits[0].reference,
        SearchReference::Channel {
            channel_id: channel,
            message_id: Some(history[0].id),
        }
    );
    let projected = node
        .search_recent_conversation(
            &MessageDestination::Channel(channel),
            "SuNrIsE",
            1,
            |entry| {
                assert!(!entry.recalled);
                (entry.id == history[0].id).then(|| SearchText::Label("Sunrise 🌅".into()))
            },
        )
        .unwrap();
    assert_eq!(projected.hits.len(), 1);
    assert_eq!(projected.hits[0].reference, selected.hits[0].reference);
    assert_eq!(projected.hits[0].hit.text, "Sunrise 🌅".as_bytes());
    assert!(node.search_recent("Sunrise").unwrap().hits.is_empty());
    // Sent rows and equal text in another group never prove a local arrival.
    assert_eq!(
        node.retained_message_arrivals(&[
            (
                crate::node::MessageDestination::Channel(channel),
                history[0].id
            ),
            (
                crate::node::MessageDestination::Channel(other),
                history[0].id
            ),
        ])
        .unwrap(),
        [false, false]
    );
    assert!(
        node.channel_history_window(other, history[1].id)
            .unwrap()
            .is_none()
    );
}

#[test]
fn recent_search_preserves_expiry_deadline_from_canonical_history() {
    use crate::node::DmEnvelope;
    let dir = tempfile::tempdir().unwrap();
    let node = recent_search_node(dir.path());
    let own = node.account_id();
    let contact = "b".repeat(32);
    let deadline = crate::node::node::now_millis() + 60_000;
    let envelope = DmEnvelope::new(
        own.clone(),
        contact.clone(),
        [42; 32],
        crate::expiry::wrap(
            &MessageBody::new(b"expiring token".to_vec(), None).encode(),
            Some(deadline),
        ),
    );
    node.sentlog
        .lock()
        .unwrap()
        .record(
            account_conversation_id(&own, &contact),
            1,
            crate::node::node::now_millis(),
            &envelope.encode(),
        )
        .unwrap();
    assert_eq!(
        node.search_recent("expiring token").unwrap().hits[0].expires_at_ms,
        Some(deadline)
    );
}

#[test]
fn canonical_projection_decodes_only_selected_rows_for_recent_and_exact_context() {
    use crate::node::DmEnvelope;
    let dir = tempfile::tempdir().unwrap();
    let node = recent_search_node(dir.path());
    let own = node.account_id();
    let contact = "a".repeat(32);
    let conversation = account_conversation_id(&own, &contact);
    for index in 1..=128u64 {
        let mut id = [1; 32];
        id[..8].copy_from_slice(&index.to_be_bytes());
        let envelope = DmEnvelope::new(
            own.clone(),
            contact.clone(),
            id,
            MessageBody::new(vec![b'x'; 8192], None).encode(),
        );
        node.sentlog
            .lock()
            .unwrap()
            .record(conversation, index, index, &envelope.encode())
            .unwrap();
    }
    super::super::queries::reset_projection_decodes();
    let recent = node.account_history(&contact, 3).unwrap();
    assert_eq!(recent.len(), 3);
    assert_eq!(super::super::queries::projection_decodes(), 3);
    let mut middle = [1; 32];
    middle[..8].copy_from_slice(&64u64.to_be_bytes());
    super::super::queries::reset_projection_decodes();
    let context = node
        .search_context(&SearchReference::Account {
            account_id: contact,
            message_id: Some(EventId::new(middle)),
        })
        .unwrap()
        .unwrap();
    assert_eq!(context.messages.len(), 51);
    assert_eq!(context.newer_entries, 64);
    assert_eq!(super::super::queries::projection_decodes(), 51);
}

#[test]
fn recent_search_global_limit_matches_full_order_across_conversations() {
    use crate::node::DmEnvelope;
    let dir = tempfile::tempdir().unwrap();
    let node = recent_search_node(dir.path());
    let own = node.account_id();
    for (peer, times) in [("a".repeat(32), [9, 1, 5]), ("b".repeat(32), [7, 10, 5])] {
        for (index, time) in times.into_iter().enumerate() {
            let envelope = DmEnvelope::new(
                own.clone(),
                peer.clone(),
                [index as u8 + 1; 32],
                MessageBody::new(b"bounded token".to_vec(), None).encode(),
            );
            node.sentlog
                .lock()
                .unwrap()
                .record(
                    account_conversation_id(&own, &peer),
                    index as u64,
                    time,
                    &envelope.encode(),
                )
                .unwrap();
        }
    }
    let all = node.search_recent("token").unwrap();
    assert_eq!(all.hits.len(), 6);
    for limit in 0..=all.hits.len() + 1 {
        let limited = node.search_recent_limited("token", limit).unwrap();
        assert_eq!(
            limited
                .hits
                .iter()
                .map(|hit| (&hit.reference, hit.hit.wall_clock))
                .collect::<Vec<_>>(),
            all.hits
                .iter()
                .take(limit)
                .map(|hit| (&hit.reference, hit.hit.wall_clock))
                .collect::<Vec<_>>(),
            "global prefix must preserve equal-timestamp ordering at limit {limit}"
        );
    }
}

#[tokio::test]
async fn channel_projection_decodes_only_selected_rows_and_preserves_exact_context() {
    let dir = tempfile::tempdir().unwrap();
    let node = recent_search_node(dir.path());
    let channel = node.create_channel("retained", vec![]).await.unwrap();
    let body = MessageBody::new(vec![b'x'; 8192], None).encode();
    for index in 1..=128u64 {
        let mut id = [1; 32];
        id[..8].copy_from_slice(&index.to_be_bytes());
        node.received
            .lock()
            .unwrap()
            .record(channel, "peer".to_string(), index, &body, EventId::new(id))
            .unwrap();
    }
    super::super::queries::reset_projection_decodes();
    let recent = node.channel_history(channel, 3).unwrap();
    assert_eq!(recent.len(), 3);
    assert_eq!(super::super::queries::projection_decodes(), 3);
    let mut middle = [1; 32];
    middle[..8].copy_from_slice(&64u64.to_be_bytes());
    super::super::queries::reset_projection_decodes();
    let context = node
        .search_context(&SearchReference::Channel {
            channel_id: channel,
            message_id: Some(EventId::new(middle)),
        })
        .unwrap()
        .unwrap();
    assert_eq!(context.messages.len(), 51);
    assert_eq!(context.newer_entries, 64);
    assert_eq!(super::super::queries::projection_decodes(), 51);
}

#[test]
fn borrowed_account_envelope_validation_matches_owned_decoder() {
    let envelope = crate::node::DmEnvelope::new(
        "sender".to_string(),
        "recipient".to_string(),
        [9; 32],
        vec![0, 255, 127, 42],
    );
    let encoded = envelope.encode();
    let mut variants = (0..=encoded.len())
        .map(|len| encoded[..len].to_vec())
        .collect::<Vec<_>>();
    let mut trailing = encoded.clone();
    trailing.push(0);
    variants.push(trailing);
    for index in 0..encoded.len() {
        let mut changed = encoded.clone();
        changed[index] ^= 0xff;
        variants.push(changed);
    }
    variants.push(vec![0; 256 * 1024 + 1]);
    for wire in variants {
        let owned = crate::node::DmEnvelope::decode(&wire);
        let borrowed = crate::node::DmEnvelope::decode_ref(&wire);
        assert_eq!(owned.is_some(), borrowed.is_some());
        if let (Some(owned), Some(borrowed)) = (owned, borrowed) {
            assert_eq!(owned.msg_id, borrowed.msg_id);
            assert_eq!(owned.body, borrowed.body);
        }
    }
}

#[test]
fn device_history_keeps_envelope_deadline_metadata_for_legacy_stored_rows() {
    let dir = tempfile::tempdir().unwrap();
    let node = recent_search_node(dir.path());
    let peer = DeviceIdentity::generate();
    let conversation = dm_conversation_id(&node.identity.public(), &peer.public());
    let deadline = crate::node::node::now_millis() + 60_000;
    let envelope = crate::node::DmEnvelope::new(
        "sender".into(),
        "recipient".into(),
        [9; 32],
        crate::expiry::wrap(
            &MessageBody::new(b"retained".to_vec(), None).encode(),
            Some(deadline),
        ),
    );
    node.received
        .lock()
        .unwrap()
        .record(
            conversation,
            peer.user_id(),
            1,
            &envelope.encode(),
            EventId::new([9; 32]),
        )
        .unwrap();
    let history = node.dm_history(&peer.public(), 1).unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].expires_at_ms, Some(deadline));
}

#[test]
fn bounded_history_with_authenticated_peer_recall_never_clones_retained_plaintext() {
    use crate::eventlog::event::{Event, EventKind};
    use crate::node::dm_envelope::{DmEnvelope, RecallEnvelope};
    let dir = tempfile::tempdir().unwrap();
    let node = recent_search_node(dir.path());
    let peer = DeviceIdentity::generate();
    let peer_account = crate::identity::account::Account::generate();
    let account_id = peer_account.account_id();
    node.roster.lock().unwrap().update(
        &Announce::new_with_account(&peer, &peer_account, "Peer", 1),
        IpAddr::V4(Ipv4Addr::LOCALHOST),
        &node.user_id(),
    );
    let own = node.account_id();
    let conversation = account_conversation_id(&own, &account_id);
    for index in 1..=128u64 {
        for incoming in [false, true] {
            let mut id = [if incoming { 2 } else { 1 }; 32];
            id[..8].copy_from_slice(&index.to_be_bytes());
            let envelope = DmEnvelope::new(
                if incoming {
                    account_id.clone()
                } else {
                    own.clone()
                },
                if incoming {
                    own.clone()
                } else {
                    account_id.clone()
                },
                id,
                MessageBody::new(vec![b'x'; 8192], None).encode(),
            )
            .encode();
            if incoming {
                node.received
                    .lock()
                    .unwrap()
                    .record(
                        conversation,
                        account_id.clone(),
                        index,
                        &envelope,
                        EventId::new(id),
                    )
                    .unwrap();
            } else {
                node.sentlog
                    .lock()
                    .unwrap()
                    .record(conversation, index, index, &envelope)
                    .unwrap();
            }
        }
    }
    let mut target = [2; 32];
    target[..8].copy_from_slice(&64u64.to_be_bytes());
    let claim = RecallEnvelope::new(account_id.clone(), own, target).encode();
    let sealed = crate::dm::seal(&peer, &node.identity.public().x25519_pub, &claim).unwrap();
    let delete = Event::new(
        &peer,
        dm_conversation_id(&node.identity.public(), &peer.public()),
        1,
        vec![],
        1,
        129,
        EventKind::Delete,
        sealed,
    );
    node.log.lock().unwrap().append(delete).unwrap();
    super::super::received_log::reset_history_clone_bytes();
    let history = node.account_history(&account_id, 3).unwrap();
    assert_eq!(history.len(), 3);
    assert_eq!(
        super::super::received_log::history_clone_bytes(),
        0,
        "peer recall author verification must not clone retained sent/received bodies"
    );
    assert!(
        node.recalled_targets_account(&account_id)
            .unwrap()
            .contains(&EventId::new(target))
    );
    let mut neighbor = [2; 32];
    neighbor[..8].copy_from_slice(&65u64.to_be_bytes());
    super::super::received_log::reset_history_clone_bytes();
    let context = node
        .search_context(&SearchReference::Account {
            account_id,
            message_id: Some(EventId::new(neighbor)),
        })
        .unwrap()
        .unwrap();
    assert_eq!(context.messages.len(), 51);
    assert!(
        context
            .messages
            .iter()
            .any(|entry| entry.id == EventId::new(target)
                && entry.recalled
                && entry.text.is_empty())
    );
    assert_eq!(super::super::received_log::history_clone_bytes(), 0);
}

#[test]
fn canonical_dedup_keeps_earliest_clock_copy_despite_reverse_insertion() {
    use crate::node::DmEnvelope;
    let dir = tempfile::tempdir().unwrap();
    let node = recent_search_node(dir.path());
    let own = node.account_id();
    let contact = "a".repeat(32);
    let conversation = account_conversation_id(&own, &contact);
    for (clock, text) in [
        (100, b"later copy".as_slice()),
        (1, b"first canonical copy".as_slice()),
    ] {
        let envelope = DmEnvelope::new(
            contact.clone(),
            own.clone(),
            [7; 32],
            MessageBody::new(text.to_vec(), None).encode(),
        );
        node.received
            .lock()
            .unwrap()
            .record(
                conversation,
                contact.clone(),
                clock,
                &envelope.encode(),
                EventId::new([clock as u8; 32]),
            )
            .unwrap();
    }
    let history = node.account_history(&contact, 1).unwrap();
    assert_eq!(history[0].wall_clock, 1);
    assert_eq!(history[0].text, b"first canonical copy");
}

#[test]
fn malformed_nested_protection_is_absent_from_history_search_and_context() {
    use crate::node::DmEnvelope;

    let dir = tempfile::tempdir().unwrap();
    let node = recent_search_node(dir.path());
    let own = node.account_id();
    let contact = "a".repeat(32);
    let id = EventId::new([7; 32]);
    let protected =
        MessageBody::protected(b"secret".to_vec(), None, MessageProtection::Click).encode();
    let mut malformed = b"MTEX1".to_vec();
    malformed.extend_from_slice(&u64::MAX.to_le_bytes());
    malformed.extend_from_slice(&protected);
    let envelope = DmEnvelope::new(contact.clone(), own.clone(), [7; 32], malformed);
    node.received
        .lock()
        .unwrap()
        .record(
            account_conversation_id(&own, &contact),
            contact.clone(),
            1,
            &envelope.encode(),
            id,
        )
        .unwrap();

    let history = node.account_history(&contact, 10).unwrap();
    assert_eq!(history.len(), 1);
    assert!(history[0].text.is_empty());
    for query in ["MTPR1", "MTEX1", "c2VjcmV0", "secret"] {
        assert!(node.search(query).unwrap().is_empty());
        assert!(node.search_recent(query).unwrap().hits.is_empty());
    }
    let reference = SearchReference::Account {
        account_id: contact,
        message_id: Some(id),
    };
    let context = node.search_context(&reference).unwrap().unwrap();
    assert_eq!(context.messages.len(), 1);
    assert!(context.messages[0].text.is_empty());
    assert!(
        node.protected_message_content(&reference)
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn protected_channel_exact_reveal_excludes_search_context_recall_and_wrong_namespace() {
    let dir = tempfile::tempdir().unwrap();
    let node = recent_search_node(dir.path());
    let channel = node.create_channel("protected", vec![]).await.unwrap();
    let other = node.create_channel("other", vec![]).await.unwrap();
    let id = node
        .enqueue_protected_channel_message_reply_expiring_if(
            channel,
            b"private token",
            None,
            None,
            MessageProtection::Click,
            |accept| accept(),
        )
        .unwrap();
    let reference = SearchReference::Channel {
        channel_id: channel,
        message_id: Some(id),
    };
    let history = node.channel_history(channel, 10).unwrap();
    assert_eq!(history[0].protection, Some(MessageProtection::Click));
    assert!(history[0].text.is_empty());
    assert!(node.search("private").unwrap().is_empty());
    assert!(node.search_recent("private").unwrap().hits.is_empty());
    assert!(
        node.search_context(&reference).unwrap().unwrap().messages[0]
            .text
            .is_empty()
    );
    assert_eq!(
        node.protected_message_content(&reference).unwrap(),
        Some((MessageProtection::Click, b"private token".to_vec()))
    );
    assert!(
        node.protected_message_content(&SearchReference::Channel {
            channel_id: other,
            message_id: Some(id)
        })
        .unwrap()
        .is_none()
    );
    assert!(
        node.protected_message_content(&SearchReference::Channel {
            channel_id: channel,
            message_id: None
        })
        .unwrap()
        .is_none()
    );
    node.recall_channel(channel, id).await.unwrap();
    settle_channel_reads(&node, channel);
    assert!(
        node.protected_message_content(&reference)
            .unwrap()
            .is_none()
    );
    assert!(
        node.channel_history(channel, 10).unwrap()[0]
            .recalled_text
            .is_none()
    );
}

#[tokio::test]
async fn protected_channel_retains_redaction_and_exact_content_after_restart_and_snapshot() {
    let dir = tempfile::tempdir().unwrap();
    let node = recent_search_node(dir.path());
    let secret = node.identity.secret_bytes();
    let channel = node
        .create_channel("persistent protected", vec![])
        .await
        .unwrap();
    let id = node
        .enqueue_protected_channel_message_reply_expiring_if(
            channel,
            b"retained secret",
            None,
            None,
            MessageProtection::Authenticate,
            |accept| accept(),
        )
        .unwrap();
    let reference = SearchReference::Channel {
        channel_id: channel,
        message_id: Some(id),
    };
    let mut snapshot = Vec::new();
    node.write_recovery_snapshot(&mut snapshot, 100).unwrap();
    let mut retained = None;
    crate::recovery::snapshot::read_snapshot(std::io::Cursor::new(snapshot), |record| {
        if let crate::recovery::snapshot::SnapshotRecordV1::SentDm {
            message_id,
            plaintext,
            ..
        } = record
            && message_id == *id.as_bytes()
        {
            assert!(MessageBody::decode(&plaintext).text.is_empty());
            assert_eq!(
                MessageBody::decode_revealed(&plaintext).text,
                b"retained secret"
            );
            retained = Some(plaintext);
        }
        Ok(())
    })
    .unwrap();
    assert!(retained.is_some());
    drop(node);
    let (dm, _) = mpsc::unbounded_channel();
    let (ch, _) = mpsc::unbounded_channel();
    let (file, _) = mpsc::unbounded_channel();
    let reopened = Node::open(
        DeviceIdentity::from_secret_bytes(secret.0, secret.1),
        Arc::new(Mutex::new(Roster::default())),
        dm,
        ch,
        file,
        &dir.path().join("messages.log"),
        &dir.path().join("sent.log"),
        "pw",
    )
    .unwrap();
    let history = reopened.channel_history(channel, 10).unwrap();
    assert_eq!(history[0].id, id);
    assert_eq!(history[0].protection, Some(MessageProtection::Authenticate));
    assert!(history[0].text.is_empty());
    assert_eq!(
        reopened.protected_message_content(&reference).unwrap(),
        Some((MessageProtection::Authenticate, b"retained secret".to_vec()))
    );
}

#[tokio::test]
async fn protected_images_require_exact_reveal_and_block_ordinary_bytes_and_exports() {
    let dir = tempfile::tempdir().unwrap();
    let node = recent_search_node(dir.path());
    let image = dir.path().join("sensitive-name.png");
    let bytes = b"\x89PNG\r\n\x1a\nprotected image pixels";
    std::fs::write(&image, bytes).unwrap();
    let channel = node
        .create_channel("protected image", vec![])
        .await
        .unwrap();
    let (id, file) = node
        .enqueue_protected_file_channel_progress_expiring_if(
            channel,
            &image,
            crate::file::FileKind::Media,
            |_| {},
            None,
            MessageProtection::Authenticate,
            |accept| accept(),
        )
        .await
        .unwrap();
    let reference = SearchReference::Channel {
        channel_id: channel,
        message_id: Some(id),
    };
    let entry = &node.channel_history(channel, 10).unwrap()[0];
    assert_eq!(entry.protection, Some(MessageProtection::Authenticate));
    assert!(!entry.file.as_ref().unwrap().name.contains("sensitive"));
    {
        let book = node.files.lock().unwrap();
        let manifest = book.manifest(file).unwrap().unwrap();
        assert!(!book.accepts(manifest.unprotected()).unwrap());
        let downgraded = crate::file::AnyManifest::Protected {
            protection: MessageProtection::Click,
            inner: Box::new(manifest.unprotected().clone()),
        };
        assert!(!book.accepts(&downgraded).unwrap());
        assert!(!crate::node::files::same_file_transfer(
            &manifest,
            manifest.unprotected()
        ));
    }
    {
        let rows = node.received_files.lock().unwrap();
        let wire = &rows.entries_ref(&channel)[0].plaintext;
        assert!(crate::file::FileManifestV3::decode(wire).is_none());
        assert!(crate::file::FileManifest::decode(wire).is_none());
        for length in 0..wire.len() {
            assert!(crate::node::files::validated_manifest(&wire[..length]).is_none());
        }
        let mut invalid = wire.clone();
        invalid[3] = b'9';
        assert!(crate::node::files::validated_manifest(&invalid).is_none());
        let mut invalid = wire.clone();
        invalid[4] = 255;
        assert!(crate::node::files::validated_manifest(&invalid).is_none());
    }
    assert!(node.read_media(file).is_none());
    assert!(node.read_file(file).is_err());
    assert!(!node.file_ready_to_save(file).unwrap());
    let output = dir.path().join("export.png");
    assert!(node.save_file(file, &output).is_err());
    assert!(!output.exists());
    assert!(node.save_file_into_dir(file, dir.path()).is_err());
    assert_eq!(
        node.protected_image_protection(&reference).unwrap(),
        Some(MessageProtection::Authenticate)
    );
    assert_eq!(
        node.protected_image_content(&reference).unwrap(),
        Some((MessageProtection::Authenticate, bytes.to_vec()))
    );
    assert!(
        node.protected_message_content(&reference)
            .unwrap()
            .is_none()
    );
    let wrong = node.create_channel("wrong", vec![]).await.unwrap();
    assert!(
        node.protected_image_content(&SearchReference::Channel {
            channel_id: wrong,
            message_id: Some(id)
        })
        .unwrap()
        .is_none()
    );
    assert!(node.recall_account(&"a".repeat(32), id).await.is_err());
    let (ordinary_id, _) = node
        .enqueue_file_channel_progress_expiring_if(
            channel,
            &image,
            crate::file::FileKind::File,
            |_| {},
            None,
            |accept| accept(),
        )
        .await
        .unwrap();
    node.recall_channel(channel, ordinary_id).await.unwrap();
    let foreign_author = DeviceIdentity::generate();
    let foreign = crate::eventlog::Event::new(
        &foreign_author,
        channel,
        1,
        vec![],
        1,
        crate::node::node::now_millis(),
        crate::eventlog::EventKind::FileManifest,
        vec![],
    );
    node.log.lock().unwrap().append(foreign.clone()).unwrap();
    assert!(node.recall_channel(channel, foreign.id).await.is_err());
    node.recall_channel(channel, id).await.unwrap();
    settle_channel_reads(&node, channel);
    assert!(node.protected_image_content(&reference).unwrap().is_none());
    let (account_id, account_file) = node
        .enqueue_protected_file_to_account_progress_expiring_if(
            &node.account_id(),
            &image,
            crate::file::FileKind::Media,
            |_| {},
            None,
            MessageProtection::Click,
            |accept| accept(),
        )
        .await
        .unwrap();
    let account_reference = SearchReference::Account {
        account_id: node.account_id(),
        message_id: Some(account_id),
    };
    assert!(node.read_media(account_file).is_none());
    assert_eq!(
        node.protected_image_content(&account_reference).unwrap(),
        Some((MessageProtection::Click, bytes.to_vec()))
    );
    let video = dir.path().join("video.mp4");
    std::fs::write(&video, b"video").unwrap();
    assert!(
        node.enqueue_protected_file_channel_progress_expiring_if(
            channel,
            &video,
            crate::file::FileKind::Media,
            |_| {},
            None,
            MessageProtection::Click,
            |accept| accept()
        )
        .await
        .is_err()
    );
    assert!(
        node.enqueue_protected_file_to_account_progress_expiring_if(
            &node.account_id(),
            &image,
            crate::file::FileKind::File,
            |_| {},
            None,
            MessageProtection::Click,
            |accept| accept()
        )
        .await
        .is_err()
    );
}

#[tokio::test]
async fn protected_image_without_manifest_never_uses_ordinary_media_read() {
    let dir = tempfile::tempdir().unwrap();
    let node = recent_search_node(dir.path());
    let path = dir.path().join("private.png");
    let bytes = b"\x89PNG\r\n\x1a\nprivate image";
    std::fs::write(&path, bytes).unwrap();
    let (_, file) = node
        .enqueue_protected_file_to_account_progress_expiring_if(
            &node.account_id(),
            &path,
            crate::file::FileKind::Media,
            |_| {},
            None,
            MessageProtection::Authenticate,
            |accept| accept(),
        )
        .await
        .unwrap();
    // Lifecycle cleanup retires the manifest before deleting the encrypted blob.
    // Model that intermediate state without relying on scheduler timing.
    node.storage
        .database()
        .transaction(|c| {
            c.execute(
                "DELETE FROM file_book_offers WHERE file=?1",
                [file.as_bytes().as_slice()],
            )?;
            Ok(())
        })
        .unwrap();
    assert_eq!(node.media.read(file), Some(bytes.to_vec()));
    assert!(node.read_media(file).is_none());
}

#[tokio::test]
async fn protected_image_retains_policy_and_exact_bytes_after_restart() {
    let dir = tempfile::tempdir().unwrap();
    let node = recent_search_node(dir.path());
    let secret = node.identity.secret_bytes();
    let image = dir.path().join("original.png");
    let bytes = b"\x89PNG\r\n\x1a\npersistent pixels";
    std::fs::write(&image, bytes).unwrap();
    let account = node.account_id();
    let (id, file) = node
        .enqueue_protected_file_to_account_progress_expiring_if(
            &account,
            &image,
            crate::file::FileKind::Media,
            |_| {},
            None,
            MessageProtection::Click,
            |accept| accept(),
        )
        .await
        .unwrap();
    let reference = SearchReference::Account {
        account_id: account.clone(),
        message_id: Some(id),
    };
    drop(node);
    let (dm, _) = mpsc::unbounded_channel();
    let (ch, _) = mpsc::unbounded_channel();
    let (files, _) = mpsc::unbounded_channel();
    let node = Node::open(
        DeviceIdentity::from_secret_bytes(secret.0, secret.1),
        Arc::new(Mutex::new(Roster::default())),
        dm,
        ch,
        files,
        &dir.path().join("messages.log"),
        &dir.path().join("sent.log"),
        "pw",
    )
    .unwrap();
    assert_eq!(
        node.account_history(&account, 10).unwrap()[0].protection,
        Some(MessageProtection::Click)
    );
    assert!(node.read_media(file).is_none());
    assert!(node.read_file(file).is_err());
    assert_eq!(
        node.protected_image_content(&reference).unwrap(),
        Some((MessageProtection::Click, bytes.to_vec()))
    );
    node.recall_account(&account, id).await.unwrap();
    assert!(node.protected_image_content(&reference).unwrap().is_none());
}

#[tokio::test]
async fn protected_image_expiry_hides_explicit_and_ordinary_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let mut node = recent_search_node(dir.path());
    let image = dir.path().join("image.png");
    std::fs::write(&image, b"\x89PNG\r\n\x1a\nimage").unwrap();
    let deadline = crate::node::node::now_millis() + 300_000;
    let (id, file) = node
        .enqueue_protected_file_to_account_progress_expiring_if(
            &node.account_id(),
            &image,
            crate::file::FileKind::Media,
            |_| {},
            Some(deadline),
            MessageProtection::Authenticate,
            |accept| accept(),
        )
        .await
        .unwrap();
    let reference = SearchReference::Account {
        account_id: node.account_id(),
        message_id: Some(id),
    };
    assert!(node.protected_image_content(&reference).unwrap().is_some());
    Arc::get_mut(&mut node).unwrap().expiry_clock_start = (std::time::Instant::now(), deadline + 1);
    assert!(node.protected_image_content(&reference).unwrap().is_none());
    assert!(
        node.protected_image_protection(&reference)
            .unwrap()
            .is_none()
    );
    assert!(node.read_media(file).is_none());
    assert!(node.read_file(file).is_err());
}

#[test]
fn indexed_runtime_recent_history_fetches_only_selected_bodies_after_reopen() {
    use crate::identity::account::Account;
    use crate::node::conversation::account_conversation_id;
    use crate::node::transcript_repository::take_header_reads_for_test;
    let dir = tempfile::tempdir().unwrap();
    let identity = DeviceIdentity::generate();
    let secrets = identity.secret_bytes();
    let account = Account::generate();
    let peer = "a".repeat(32);
    let conversation = account_conversation_id(&account.account_id(), &peer);
    let open = || {
        let (dm, _) = mpsc::unbounded_channel();
        let (channel, _) = mpsc::unbounded_channel();
        let (file, _) = mpsc::unbounded_channel();
        Node::open_with_account(
            DeviceIdentity::from_secret_bytes(secrets.0, secrets.1),
            Account::from_secret_bytes(account.secret_bytes()),
            Arc::new(Mutex::new(Roster::default())),
            dm,
            channel,
            file,
            &dir.path().join("messages.log"),
            &dir.path().join("sent.log"),
            "pw",
        )
        .unwrap()
    };
    let node = open();
    for n in 1u64..=512 {
        let mut id = [0; 32];
        id[24..].copy_from_slice(&n.to_be_bytes());
        let body = MessageBody::new(vec![b'x'; 16 * 1024], None).encode();
        let envelope = DmEnvelope::new(account.account_id(), peer.clone(), id, body).encode();
        let mut sent = node.sentlog.lock().unwrap();
        sent.record(conversation, n, n, &envelope).unwrap();
        sent.record(ConversationId::new([77; 32]), n, n, &vec![b'z'; 32 * 1024])
            .unwrap();
    }
    let page = node.account_history(&peer, 50).unwrap();
    assert_eq!(page.len(), 50);
    assert_eq!(node.sentlog.lock().unwrap().body_reads(), 50);
    assert_eq!(page.first().unwrap().wall_clock, 463);
    assert_eq!(page.last().unwrap().wall_clock, 512);
    let generation = |node: &Node| {
        node.storage
            .database()
            .read(|c| {
                Ok(c.query_row(
                    "SELECT job FROM history_order_jobs WHERE conversation=?1",
                    [conversation.as_bytes().as_slice()],
                    |r| r.get::<_, Vec<u8>>(0),
                )?)
            })
            .unwrap()
    };
    let first = generation(&node);
    drop(node);
    let reopened = open();
    assert_eq!(
        reopened.sentlog.lock().unwrap().body_reads(),
        0,
        "ordinary startup must not hydrate transcript history"
    );
    assert_eq!(reopened.received.lock().unwrap().body_reads(), 0);
    assert_eq!(reopened.received_files.lock().unwrap().body_reads(), 0);
    take_header_reads_for_test();
    let commits = reopened.storage.database().successful_write_commits();
    assert_eq!(reopened.account_history(&peer, 50).unwrap(), page);
    assert_eq!(take_header_reads_for_test(), 0);
    assert_eq!(
        reopened.storage.database().successful_write_commits(),
        commits
    );
    assert_eq!(reopened.sentlog.lock().unwrap().body_reads(), 50);
    assert_eq!(
        generation(&reopened),
        first,
        "unchanged recent reads reuse persisted ranks"
    );
}

#[test]
fn indexed_runtime_recent_history_reuses_metadata_prefix_after_ordinary_append() {
    use crate::node::conversation::account_conversation_id;
    use crate::node::transcript_repository::take_header_reads_for_test;
    for retained in [128, 512] {
        let dir = tempfile::tempdir().unwrap();
        let node = recent_search_node(dir.path());
        let peer = "a".repeat(32);
        let conversation = account_conversation_id(&node.account_id(), &peer);
        let append = |sequence: u64, clock: u64| {
            let mut id = [91; 32];
            id[24..].copy_from_slice(&sequence.to_be_bytes());
            let plaintext = DmEnvelope::new(
                node.account_id(),
                peer.clone(),
                id,
                MessageBody::new(vec![b'x'; 4096], None).encode(),
            )
            .encode();
            node.sentlog
                .lock()
                .unwrap()
                .record(conversation, sequence, clock, &plaintext)
                .unwrap();
        };
        for sequence in 1..=retained {
            append(sequence, sequence);
        }
        assert_eq!(node.account_history(&peer, 50).unwrap().len(), 50);
        take_header_reads_for_test();
        append(retained + 1, retained + 1);
        let recent = node.account_history(&peer, 50).unwrap();
        let examined = take_header_reads_for_test();
        assert_eq!(recent.len(), 50);
        assert_eq!(recent.first().unwrap().wall_clock, retained - 48);
        assert_eq!(recent.last().unwrap().wall_clock, retained + 1);
        assert!(
            examined <= 16,
            "one ordinary append must not rescan {retained} historical metadata rows (examined {examined})"
        );
        append(retained + 2, 0);
        let reordered = node.account_history(&peer, retained as usize + 2).unwrap();
        assert_eq!(reordered.len(), retained as usize + 2);
        assert_eq!(reordered.first().unwrap().wall_clock, 0);
        assert_eq!(reordered.last().unwrap().wall_clock, retained + 1);
        let mut deleted = [91; 32];
        deleted[24..].copy_from_slice(&1u64.to_be_bytes());
        node.delete_account_message(&peer, EventId::new(deleted))
            .unwrap();
        let erased = node.account_history(&peer, retained as usize + 2).unwrap();
        assert_eq!(erased.len(), retained as usize + 1);
        assert!(erased.iter().all(|row| row.id != EventId::new(deleted)));
    }
}

#[test]
fn account_ever_history_preserves_verified_route_less_legacy_transcripts() {
    use crate::eventlog::event::EventId;
    for source in ["sent", "received", "files"] {
        let dir = tempfile::tempdir().unwrap();
        let node = recent_search_node(dir.path());
        configure_ever_history_privacy(&node, dir.path());
        let peer = DeviceIdentity::generate();
        let account = crate::identity::account::Account::generate();
        let empty_peer = DeviceIdentity::generate();
        let empty_account = crate::identity::account::Account::generate();
        for (device, account) in [(&peer, &account), (&empty_peer, &empty_account)] {
            node.roster.lock().unwrap().update(
                &Announce::new_with_account(device, account, "Legacy", 1),
                IpAddr::V4(Ipv4Addr::LOCALHOST),
                &node.user_id(),
            );
        }
        let requested = vec![account.account_id(), empty_account.account_id()];
        assert!(
            node.accounts_with_ever_history(&requested)
                .unwrap()
                .is_empty(),
            "verified account binding alone is not history"
        );
        let conversation = dm_conversation_id(&node.identity.public(), &peer.public());
        if source == "files" {
            node.cached_peer_snapshot().unwrap();
            node.roster.lock().unwrap().evict_stale(Duration::ZERO);
            assert!(
                node.roster.lock().unwrap().peers().is_empty(),
                "first legacy file can arrive without a live candidate"
            );
        }
        let body = if source == "files" {
            crate::file::FileManifest {
                name: "legacy.bin".into(),
                size: 1,
                mime: "application/octet-stream".into(),
                checksum: [1; 32],
                file_key: [2; 32],
                file_conv: crate::eventlog::ConversationId::new([3; 32]),
                chunk_count: 1,
            }
            .encode()
        } else {
            MessageBody::new(b"legacy".to_vec(), None).encode()
        };
        match source {
            "sent" => node
                .sentlog
                .lock()
                .unwrap()
                .record(conversation, 1, 10, &body)
                .unwrap(),
            "received" => node
                .received
                .lock()
                .unwrap()
                .record(
                    conversation,
                    peer.user_id(),
                    10,
                    &body,
                    EventId::new([17; 32]),
                )
                .unwrap(),
            _ => node
                .received_files
                .lock()
                .unwrap()
                .record(
                    conversation,
                    peer.user_id(),
                    10,
                    &body,
                    EventId::new([17; 32]),
                )
                .unwrap(),
        }
        let reads = (
            node.sentlog.lock().unwrap().body_reads(),
            node.received.lock().unwrap().body_reads(),
            node.received_files.lock().unwrap().body_reads(),
        );
        let history = node.accounts_with_ever_history(&requested).unwrap();
        assert_eq!(
            (
                node.sentlog.lock().unwrap().body_reads(),
                node.received.lock().unwrap().body_reads(),
                node.received_files.lock().unwrap().body_reads()
            ),
            reads,
            "legacy classification must not hydrate bodies"
        );
        assert!(
            history.contains(&account.account_id()),
            "{source} route-less device-pair history belongs to its verified human account"
        );
        assert!(!history.contains(&empty_account.account_id()));
        let known = node.contact_history_account_ids(&[]).unwrap();
        assert!(
            known.contains(&account.account_id()),
            "{source} legacy history supplies its own contact candidate even offline"
        );
        assert!(!known.contains(&empty_account.account_id()));
        node.sentlog.lock().unwrap().remove_where(|_| true).unwrap();
        node.received
            .lock()
            .unwrap()
            .remove_where(|_| true)
            .unwrap();
        node.received_files
            .lock()
            .unwrap()
            .remove_where(|_| true)
            .unwrap();
        assert!(
            node.accounts_with_ever_history(&requested)
                .unwrap()
                .contains(&account.account_id()),
            "{source} history stays protected after clear"
        );
        node.cached_peer_snapshot().unwrap();
        node.roster.lock().unwrap().update(
            &Announce::new_post_office_with_account(&peer, &account, "Relay", 1),
            IpAddr::V4(Ipv4Addr::LOCALHOST),
            &node.user_id(),
        );
        assert!(
            !node
                .accounts_with_ever_history(&requested)
                .unwrap()
                .contains(&account.account_id()),
            "live relay role masks historical human proof"
        );
        let secret = node.identity.secret_bytes();
        drop(node);
        let reopened = recent_search_node_with_identity(
            dir.path(),
            DeviceIdentity::from_secret_bytes(secret.0, secret.1),
        );
        configure_ever_history_privacy(&reopened, dir.path());
        assert!(reopened.roster.lock().unwrap().peers().is_empty());
        assert!(
            reopened
                .accounts_with_ever_history(&requested)
                .unwrap()
                .contains(&account.account_id()),
            "{source} cached offline proof still attributes cleared legacy history after restart"
        );
        assert!(
            !reopened
                .known_account_ids()
                .unwrap()
                .contains(&account.account_id()),
            "generic account enumeration keeps its original namespace contract"
        );
        let known = reopened.contact_history_account_ids(&[]).unwrap();
        assert!(
            known.contains(&account.account_id()),
            "offline positive legacy history must create a roster candidate"
        );
        assert!(
            !known.contains(&empty_account.account_id()),
            "cached account binding alone is not a history contact"
        );
    }
}

#[test]
fn account_ever_history_sparse_desktop_bounds_one_roster_observation() {
    use crate::storage::database::observations::READ_GUARDS;
    let dir = tempfile::tempdir().unwrap();
    let node = recent_search_node(dir.path());
    let candidates: Vec<_> = (0..83 * 128).map(|n| format!("{n:032x}")).collect();
    let before = READ_GUARDS.get();
    let found = node.contact_history_account_ids(&candidates).unwrap();
    let guards = READ_GUARDS.get() - before;
    assert!(found.is_empty());
    assert_eq!(guards, 4, "two empty pages each validate their source");

    // Commits after the empty observation must be visible on both pages.
    let own = node.account_id();
    let across_pages = [candidates[0].clone(), candidates.last().unwrap().clone()];
    for account in &across_pages {
        let message = DmEnvelope::new(
            own.clone(),
            account.clone(),
            [8; 32],
            MessageBody::new(b"recent".to_vec(), None).encode(),
        );
        node.sentlog
            .lock()
            .unwrap()
            .record(
                account_conversation_id(&own, account),
                1,
                1,
                &message.encode(),
            )
            .unwrap();
    }
    assert_eq!(
        node.contact_history_account_ids(&candidates).unwrap(),
        std::collections::HashSet::from(across_pages)
    );
}

#[test]
fn account_ever_history_attributes_recovery_origins_in_bounded_metadata_batches() {
    use super::super::queries::take_contact_history_keys;
    use crate::eventlog::{Author, event::EventId};
    use crate::storage::work_summary::LAST_SITE;
    use std::collections::HashSet;
    let dir = tempfile::tempdir().unwrap();
    let origins: Vec<_> = (0..64).map(|_| DeviceIdentity::generate()).collect();
    let (mut origin_log, _) = crate::storage::record_log::EncryptedRecordLog::<[u8; 32]>::open(
        &dir.path().join("recovery-origin.log"),
        "pw",
        b"MTORIG",
    )
    .unwrap();
    for origin in &origins {
        origin_log
            .append_durable(&origin.public().ed25519_pub)
            .unwrap();
    }
    drop(origin_log);
    let node = recent_search_node(dir.path());
    configure_ever_history_privacy(&node, dir.path());
    assert_eq!(node.recovery_origins.len(), 64);
    assert_eq!(
        node.recovery_origins.last(),
        Some(&Author::from_ed25519(
            origins.last().unwrap().public().ed25519_pub
        ))
    );
    let mut requested = Vec::new();
    let mut last_peer = None;
    for _ in 0..3 {
        let peer = DeviceIdentity::generate();
        let account = crate::identity::account::Account::generate();
        node.roster.lock().unwrap().update(
            &Announce::new_with_account(&peer, &account, "Recovered", 1),
            IpAddr::V4(Ipv4Addr::LOCALHOST),
            &node.user_id(),
        );
        requested.push(account.account_id());
        last_peer = Some(peer);
    }
    let positive = requested.last().unwrap().clone();
    let peer = last_peer.unwrap();
    let conversation = dm_conversation_id(&origins.last().unwrap().public(), &peer.public());
    node.received
        .lock()
        .unwrap()
        .record(
            conversation,
            peer.user_id(),
            1,
            &MessageBody::new(b"recovered legacy".to_vec(), None).encode(),
            EventId::new([9; 32]),
        )
        .unwrap();
    for index in 3..130 {
        requested.push(format!("{index:032x}"));
    }
    let result = node.accounts_with_ever_history(&requested).unwrap();
    let explicit = LAST_SITE.take().expect("explicit account history lookup");
    assert_eq!(explicit.file(), file!());
    assert_eq!(result, std::collections::HashSet::from([positive.clone()]));
    node.cached_peer_snapshot().unwrap();
    node.received
        .lock()
        .unwrap()
        .remove_where(|_| true)
        .unwrap();
    let secret = node.identity.secret_bytes();
    drop(node);
    let reopened = recent_search_node_with_identity(
        dir.path(),
        DeviceIdentity::from_secret_bytes(secret.0, secret.1),
    );
    configure_ever_history_privacy(&reopened, dir.path());
    assert!(reopened.roster.lock().unwrap().peers().is_empty());
    assert_eq!(
        reopened.accounts_with_ever_history(&requested).unwrap(),
        std::collections::HashSet::from([positive.clone()])
    );
    // One peer already has a durable account route, one is deleted, and the
    // last is discoverable only through its cleared, offline legacy history.
    let own = reopened.account_id();
    let message = DmEnvelope::new(
        own.clone(),
        requested[0].clone(),
        [8; 32],
        MessageBody::new(b"account".to_vec(), None).encode(),
    );
    reopened
        .sentlog
        .lock()
        .unwrap()
        .record(
            account_conversation_id(&own, &requested[0]),
            1,
            1,
            &message.encode(),
        )
        .unwrap();
    let durable: HashSet<_> = reopened.known_account_ids().unwrap().into_iter().collect();
    assert_eq!(durable, HashSet::from([requested[0].clone()]));
    let mut deleted = HashSet::from([requested[1].clone()]);
    take_contact_history_keys();
    let legacy = reopened.contact_history_account_ids(&[]).unwrap();
    let roster = LAST_SITE.take().expect("roster history lookup");
    assert_eq!(roster.file(), file!());
    assert_ne!(roster.line(), explicit.line());
    assert_eq!(legacy, HashSet::from([positive.clone()]));
    assert_eq!(take_contact_history_keys(), 3 * 65);
    let additional = |deleted: &HashSet<String>| {
        reopened
            .additional_contact_history_account_ids(
                requested[..2].iter().map(String::as_str),
                &durable,
                deleted,
            )
            .unwrap()
    };
    assert_eq!(additional(&deleted), legacy);
    assert_eq!(take_contact_history_keys(), 65);
    deleted.insert(positive.clone());
    assert!(additional(&deleted).is_empty());
    assert_eq!(take_contact_history_keys(), 0);
    // The exclusions apply only to this observation, including for other hosts.
    assert_eq!(reopened.contact_history_account_ids(&[]).unwrap(), legacy);
    take_contact_history_keys();
    reopened
        .account_documents
        .lock()
        .unwrap()
        .call_accounts
        .extend(requested[..3].iter().cloned());
    // Known and deleted accounts stay excluded even with call history.
    assert!(additional(&deleted).is_empty());
    deleted.remove(&positive);
    let calls = reopened
        .additional_contact_history_account_ids(
            requested[..3].iter().map(String::as_str),
            &durable,
            &deleted,
        )
        .unwrap();
    assert_eq!(calls, legacy);
    assert_eq!(
        take_contact_history_keys(),
        0,
        "no canonical or legacy probes for calls"
    );
    assert_eq!(
        reopened
            .accounts_with_ever_history(&requested[..3])
            .unwrap(),
        requested[..3]
            .iter()
            .cloned()
            .collect::<std::collections::HashSet<_>>()
    );
    assert_eq!(take_contact_history_keys(), 0);
    reopened
        .account_documents
        .lock()
        .unwrap()
        .call_accounts
        .clear();
    assert_eq!(additional(&deleted), legacy);
    assert_eq!(
        take_contact_history_keys(),
        65,
        "call evidence is observation-local"
    );
    // Clearing calls removes only the call-only account. The sent message
    // and the recovered legacy transcript both still establish history.
    assert_eq!(
        reopened
            .accounts_with_ever_history(&requested[..3])
            .unwrap(),
        HashSet::from([requested[0].clone(), positive])
    );
    assert!(take_contact_history_keys() >= 3);

    // One cleared legacy conversation among 162 peers and 65 local authors.
    // No canonical candidates: this isolates the offline device-pair expansion.
    use crate::storage::database::observations::READ_GUARDS;
    for _ in 3..162 {
        let peer = DeviceIdentity::generate();
        let account = crate::identity::account::Account::generate();
        assert!(
            reopened
                .roster
                .lock()
                .unwrap()
                .update(
                    &Announce::new_with_account(&peer, &account, "Sparse", 1),
                    IpAddr::V4(Ipv4Addr::LOCALHOST),
                    &reopened.user_id(),
                )
                .accepted()
        );
    }
    let before = READ_GUARDS.get();
    assert_eq!(reopened.contact_history_account_ids(&[]).unwrap(), legacy);
    let guards = READ_GUARDS.get() - before;
    assert_eq!(guards, 3, "sample, exact confirmation, source validation");
    assert_eq!(LAST_SITE.take().unwrap().file(), file!());
    // An incomplete prefix set must never hide the cleared legacy match.
    reopened.storage.database().transaction(|c| {
        let mut put = c.prepare(
            "INSERT INTO transcript_conversations(kind,conversation,record_count,body_bytes,revision) VALUES(?1,?2,0,0,1)"
        )?;
        for i in 1..=128u8 {
            put.execute(rusqlite::params![super::super::transcript_repository::SENT, &[i; 32]])?;
        }
        Ok(())
    }).unwrap();
    take_contact_history_keys();
    let before = READ_GUARDS.get();
    assert_eq!(reopened.contact_history_account_ids(&[]).unwrap(), legacy);
    assert_eq!(
        READ_GUARDS.get() - before,
        1 + (162_usize * 65).div_ceil(128)
    );
    assert_eq!(take_contact_history_keys(), 162 * 65);
}

fn configure_ever_history_privacy(node: &Node, directory: &std::path::Path) {
    node.configure_privacy(
        directory,
        "pw",
        &node.signed_announce("Me", 1),
        Arc::new(crate::discovery::DiscoveryVisibility::new(true)),
    )
    .unwrap();
}

#[test]
fn account_ever_history_attributes_certified_sibling_legacy_file_history() {
    use crate::eventlog::{ConversationId, event::EventId};
    let dir = tempfile::tempdir().unwrap();
    let node = recent_search_node(dir.path());
    configure_ever_history_privacy(&node, dir.path());
    let sibling = DeviceIdentity::generate();
    node.account_devices
        .lock()
        .unwrap()
        .insert(crate::node::account_devices::AccountDevice {
            public: sibling.public(),
            certificate: node.account.certify(&sibling.public().ed25519_pub),
        })
        .unwrap();
    let peer = DeviceIdentity::generate();
    let account = crate::identity::account::Account::generate();
    let empty_peer = DeviceIdentity::generate();
    let empty_account = crate::identity::account::Account::generate();
    for (device, account) in [(&peer, &account), (&empty_peer, &empty_account)] {
        node.roster.lock().unwrap().update(
            &Announce::new_with_account(device, account, "File peer", 1),
            IpAddr::V4(Ipv4Addr::LOCALHOST),
            &node.user_id(),
        );
    }
    node.cached_peer_snapshot().unwrap();
    node.roster.lock().unwrap().evict_stale(Duration::ZERO);
    let requested = vec![account.account_id(), empty_account.account_id()];
    assert!(
        node.accounts_with_ever_history(&requested)
            .unwrap()
            .is_empty()
    );
    let conversation = dm_conversation_id(&sibling.public(), &peer.public());
    let manifest = crate::file::FileManifest {
        name: "sibling.bin".into(),
        size: 1,
        mime: "application/octet-stream".into(),
        checksum: [1; 32],
        file_key: [2; 32],
        file_conv: ConversationId::new([3; 32]),
        chunk_count: 1,
    }
    .encode();
    node.received_files
        .lock()
        .unwrap()
        .record(
            conversation,
            sibling.user_id(),
            1,
            &manifest,
            EventId::new([8; 32]),
        )
        .unwrap();
    assert_eq!(
        node.accounts_with_ever_history(&requested).unwrap(),
        std::collections::HashSet::from([account.account_id()]),
        "a certified own sibling's legacy file host is attributable history"
    );
    node.received_files
        .lock()
        .unwrap()
        .remove_where(|_| true)
        .unwrap();
    let secret = node.identity.secret_bytes();
    drop(node);
    let reopened = recent_search_node_with_identity(
        dir.path(),
        DeviceIdentity::from_secret_bytes(secret.0, secret.1),
    );
    configure_ever_history_privacy(&reopened, dir.path());
    assert_eq!(
        reopened.accounts_with_ever_history(&requested).unwrap(),
        std::collections::HashSet::from([account.account_id()])
    );
    let known = reopened.contact_history_account_ids(&[]).unwrap();
    assert!(known.contains(&account.account_id()));
    assert!(!known.contains(&empty_account.account_id()));
}
