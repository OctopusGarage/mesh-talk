//! Exercise the participant service, including its roster wake, with real TCP
//! endpoints. No discovery broadcasts, post office, WebView or manual retry.
use mesh_talk_core::{
    discovery::{DiscoveryVisibility, Roster},
    identity::device::DeviceIdentity,
    node::{DriveAction::*, DriveEntry, DriveSource, Node, OptionalFeature},
};
use std::{
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{net::TcpListener, sync::mpsc::unbounded_channel, time::sleep};

fn open(
    root: &Path,
    identity: DeviceIdentity,
    roster: &Arc<Mutex<Roster>>,
    port: u16,
) -> Arc<Node> {
    let node = Node::open(
        identity,
        roster.clone(),
        unbounded_channel().0,
        unbounded_channel().0,
        unbounded_channel().0,
        &root.join("events.log"),
        &root.join("sent.log"),
        "pw",
    )
    .unwrap();
    node.configure_privacy(
        root,
        "pw",
        &node.signed_announce("peer", port),
        Arc::new(DiscoveryVisibility::new(true)),
    )
    .unwrap();
    node
}

async fn wait_for(label: &str, ready: impl Fn() -> bool) {
    tokio::time::timeout(Duration::from_secs(20), async {
        while !ready() {
            sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect(label);
}

// Account fanout can still occupy the direct service after local membership
// becomes readable. Require a successful authenticated listing of the exact
// publication before using the route. An empty or failed page proves nothing.
async fn visible(reader: &Node, host: &Node, group: &str, id: &str) -> Vec<DriveEntry> {
    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            if let Ok(page) = reader
                .drive_browse_scope(&host.account_id(), &host.user_id(), 0, Some(group.into()))
                .await
                && page.entries.iter().any(|entry| entry.id == id)
            {
                return page.entries;
            }
            sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .expect("authenticated group publication")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn offline_group_host_reopens_and_acknowledges_exact_withdrawal() {
    let alice_root = tempfile::tempdir().unwrap();
    let bob_root = tempfile::tempdir().unwrap();
    let alice_roster = Arc::new(Mutex::new(Roster::default()));
    let bob_roster = Arc::new(Mutex::new(Roster::default()));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let other = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let a_port = listener.local_addr().unwrap().port();
    let b_port = other.local_addr().unwrap().port();
    let identity = || DeviceIdentity::from_secret_bytes([16; 32], [19; 32]);
    let alice = open(
        alice_root.path(),
        DeviceIdentity::generate(),
        &alice_roster,
        a_port,
    );
    let bob = open(bob_root.path(), identity(), &bob_roster, b_port);
    let ip = "127.0.0.1".parse().unwrap();
    let peer = bob.signed_announce("Bob", b_port);
    bob_roster
        .lock()
        .unwrap()
        .update(&alice.signed_announce("Alice", a_port), ip, &bob.user_id());
    alice_roster
        .lock()
        .unwrap()
        .update(&peer, ip, &alice.user_id());
    let mut servers = tokio::task::JoinSet::new();
    servers.spawn(alice.clone().run_accept_loop(listener));
    let host = servers.spawn(bob.clone().run_accept_loop(other));
    let channel = alice
        .create_channel("Group", vec![peer.public()])
        .await
        .unwrap();
    wait_for("accepted membership", || {
        bob.channel_owner_account_id(channel).is_some()
            && bob.channel_can_send(channel).unwrap_or(false)
    })
    .await;

    let group = hex::encode(channel.as_bytes());
    let path = alice_root.path().join("independent.txt");
    std::fs::write(&path, b"same bytes").unwrap();
    let publish = || ArchiveImport {
        group: group.clone(),
        path: path.clone(),
    };
    let list = |node: &Node| {
        node.drive(
            ArchiveList {
                group: group.clone(),
                offset: 0,
            },
            |commit| commit(),
        )
        .unwrap()
    };
    alice.drive(publish(), |commit| commit()).unwrap();
    let publication = list(&alice).entries.remove(0).id;
    let entry = visible(&bob, &alice, &group, &publication)
        .await
        .into_iter()
        .find(|item| item.id == publication)
        .unwrap();
    let destination = bob_root.path().join("retained.txt");
    let origin = bob
        .drive_fetch_source(
            DriveSource {
                source: alice.account_id(),
                device: alice.user_id(),
                id: entry.id.clone(),
                revision: entry.revision,
            },
            vec![],
            entry.sha256,
            &destination,
            |commit| commit(),
        )
        .await
        .unwrap();
    bob.set_optional_feature(OptionalFeature::DriveSharing, false);
    bob.drive_archive_retain(&group, &destination, &origin, |commit| commit())
        .unwrap();
    let local = list(&bob).archive_waiting.remove(0);
    let withdraw = |id: String| ArchiveWithdraw {
        group: group.clone(),
        id,
    };
    assert!(
        bob.drive(withdraw(local.clone()), |commit| commit())
            .is_err()
    );
    bob.drive(publish(), |commit| commit()).unwrap();
    bob.set_optional_feature(OptionalFeature::DriveSharing, true);
    wait_for("registration", || {
        !list(&alice).archive_hosts.is_empty() && list(&bob).archive_waiting.is_empty()
    })
    .await;

    let served = visible(&alice, &bob, &group, &local).await;
    let independent = served
        .iter()
        .find(|item| item.name == "independent.txt")
        .unwrap()
        .id
        .clone();
    assert!(
        alice
            .drive(withdraw(entry.id.clone()), |_| Err(
                mesh_talk_core::node::NodeError::RequestConflict
            ))
            .is_err()
    );
    assert_eq!(list(&alice).entries.len(), 1);

    // Stop the actual listener. Removing an announcement alone cannot model
    // going offline because authenticated traffic can restore a live route.
    host.abort();
    assert!(
        servers
            .join_next()
            .await
            .unwrap()
            .unwrap_err()
            .is_cancelled()
    );
    wait_for("release host handles", || Arc::strong_count(&bob) == 1).await;
    bob.close_profile().unwrap();
    alice_roster.lock().unwrap().forget(&peer.public());
    alice
        .drive(
            ArchiveWithdraw {
                group: group.clone(),
                id: entry.id,
            },
            |commit| commit(),
        )
        .unwrap();
    let receipt = || serde_json::to_value(list(&alice)).unwrap()["archive_hosts"][0].clone();
    assert!(list(&alice).entries.is_empty());
    assert_eq!(receipt()["confirmed"], false);

    let next = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = next.local_addr().unwrap().port();
    let bob = open(bob_root.path(), identity(), &bob_roster, port);
    assert_eq!(list(&bob).entries.len(), 2);
    servers.spawn(bob.clone().run_accept_loop(next));
    alice_roster
        .lock()
        .unwrap()
        .update(&bob.signed_announce("Bob", port), ip, &alice.user_id());
    // Do not read Alice's inventory while waiting. It can trigger a retry.
    wait_for("reconnect removal", || list(&bob).entries.len() == 1).await;
    wait_for("host acknowledgement", || receipt()["confirmed"] == true).await;
    assert_eq!(receipt()["device"], bob.user_id());
    assert_eq!(list(&bob).entries[0].name, "independent.txt");
    assert_eq!(std::fs::read(&destination).unwrap(), b"same bytes");
    let served = visible(&alice, &bob, &group, &independent).await;
    assert!(!served.iter().any(|item| item.id == local));

    // Re-publishing the same bytes creates a different identity. Finishing a
    // stale download must still follow the old withdrawal, never the new ID.
    alice.drive(publish(), |commit| commit()).unwrap();
    assert_ne!(list(&alice).entries[0].id, origin.id);
    bob.set_optional_feature(OptionalFeature::DriveSharing, false);
    bob.drive_archive_retain(&group, &destination, &origin, |commit| commit())
        .unwrap();
    assert_eq!(list(&bob).archive_waiting.len(), 1);
    bob.set_optional_feature(OptionalFeature::DriveSharing, true);
    wait_for("late registration", || list(&bob).archive_links.is_empty()).await;
    assert_eq!(list(&bob).entries.len(), 1);
    assert_eq!(list(&bob).entries[0].name, "independent.txt");
    servers.shutdown().await;
}
