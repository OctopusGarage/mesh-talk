use super::*;
use std::time::Duration;

async fn start(
    base: &Path,
    owner: &str,
    port: u16,
) -> (
    NodeRuntime,
    tokio::sync::mpsc::UnboundedReceiver<ReceivedDm>,
) {
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let rt = NodeRuntime::start(
        base,
        owner,
        owner,
        "pw",
        port,
        move |dm| {
            let _ = tx.send(dm);
        },
        |_| {},
        |_| {},
        |_| {},
        |_| {},
    )
    .await
    .unwrap();
    (rt, rx)
}

#[tokio::test]
async fn manual_allow_publishes_private_route_without_online_presence() {
    let dir = tempfile::tempdir().unwrap();
    let (alice, mut arx) = start(dir.path(), "alice", 0).await;
    let (bob, _) = start(dir.path(), "bob", 0).await;
    alice.set_invisible(true).await.unwrap();
    let bob_announcement = bob.node.signed_announce("Bob", bob.listen_tcp_port());
    alice.roster.lock().unwrap().update(
        &bob_announcement,
        std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST),
        alice.user_id(),
    );
    assert!(bob.peer_public(alice.user_id()).is_none());
    alice.set_allowed(bob.account_id(), true).await.unwrap();
    assert!(
        bob.peers()
            .iter()
            .all(|p| p.public.user_id() != alice.user_id()),
        "an allowed account must not see invisible Alice online"
    );
    assert!(bob.peer_public(alice.user_id()).is_some());
    // Authorization alone cannot initiate a new connection to an invisible peer.
    alice.set_invisible(false).await.unwrap();
    let proof = alice.node.signed_announce("Alice", alice.listen_tcp_port());
    bob.roster
        .lock()
        .unwrap()
        .update(&proof, "127.0.0.1".parse().unwrap(), bob.user_id());
    bob.send_dm(alice.user_id(), b"first message is the return message")
        .await
        .unwrap();
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(3), arx.recv())
            .await
            .unwrap()
            .unwrap()
            .text,
        b"first message is the return message"
    );
}

#[tokio::test]
async fn public_runtime_can_still_send_to_legacy_discovered_peer_without_account_proof() {
    let dir = tempfile::tempdir().unwrap();
    let (alice, _) = start(dir.path(), "alice", 0).await;
    let (bob, mut brx) = start(dir.path(), "bob", 0).await;
    // Isolate this seeded legacy discovery fixture from live interface scans:
    // policy/admission stays public, only ambient UDP advertisements are muted.
    for runtime in [&alice, &bob] {
        let visibility = runtime
            .node
            .privacy
            .state
            .read()
            .unwrap()
            .as_ref()
            .unwrap()
            .visibility
            .clone();
        visibility.set_public(false).await;
    }
    let legacy =
        crate::discovery::Announce::new(&bob.node.identity, "Legacy Bob", bob.listen_tcp_port());
    alice.roster.lock().unwrap().update(
        &legacy,
        std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST),
        alice.user_id(),
    );
    alice
        .send_dm(bob.user_id(), b"public legacy compatible")
        .await
        .unwrap();
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(3), brx.recv())
            .await
            .unwrap()
            .unwrap()
            .text,
        b"public legacy compatible"
    );
    assert!(
        alice.privacy_snapshot().allowed_accounts.is_empty(),
        "unverified legacy presence must never become an account grant"
    );
}

#[tokio::test]
async fn both_invisible_runtimes_restart_with_pinned_routes_and_return_dm() {
    let dir = tempfile::tempdir().unwrap();
    // A shared discovery port can deliver the unicast to Bob instead of Alice.
    // Ambient multicast can then win with a LAN IP, leaving loopback a *new*
    // explicit endpoint rather than the cached route this test must exercise.
    let (alice, _) = start(dir.path(), "alice", 0).await;
    alice.set_invisible(true).await.unwrap();
    let (bob, mut brx) = start(dir.path(), "bob", 0).await;
    assert_ne!(alice.discovery_port(), bob.discovery_port());
    // Verified LAN presence is received passively while Alice is invisible.
    let bob_announcement = bob.node.signed_announce("Bob", bob.listen_tcp_port());
    let loopback = std::net::Ipv4Addr::LOCALHOST;
    let bob_endpoint = std::net::SocketAddr::from((loopback, bob.listen_tcp_port()));
    let udp = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
    udp.send_to(
        &crate::discovery::announce::encode(&bob_announcement),
        (loopback, alice.discovery_port()),
    )
    .await
    .unwrap();
    tokio::time::timeout(Duration::from_secs(3), async {
        while !alice
            .roster
            .lock()
            .unwrap()
            .get(bob.user_id())
            .is_some_and(|peer| {
                peer.public == bob_announcement.public() && peer.addr == bob_endpoint
            })
        {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("Alice must discover Bob's signed loopback endpoint before sending");
    alice.send_dm(bob.user_id(), b"first").await.unwrap();
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(3), brx.recv())
            .await
            .unwrap()
            .unwrap()
            .text,
        b"first"
    );
    bob.set_allowed(alice.account_id(), true).await.unwrap();
    bob.set_invisible(true).await.unwrap();
    let ports = (alice.listen_tcp_port(), bob.listen_tcp_port());
    let ids = (alice.user_id().to_owned(), bob.user_id().to_owned());
    // Join cancelled producers so pinned listener ports are released before restart.
    alice.stop().await;
    bob.stop().await;
    let (alice, mut arx) = start(dir.path(), "alice", 0).await;
    let (bob, _) = start(dir.path(), "bob", 0).await;
    assert_eq!((alice.listen_tcp_port(), bob.listen_tcp_port()), ports);
    assert!(alice.privacy_snapshot().invisible && bob.privacy_snapshot().invisible);
    assert!(alice.peer_public(&ids.1).is_some());
    assert!(bob.peer_public(&ids.0).is_some());
    alice.roster.lock().unwrap().evict_stale(Duration::ZERO);
    bob.roster.lock().unwrap().evict_stale(Duration::ZERO);
    assert!(alice.peers().is_empty() && bob.peers().is_empty());
    let alice_public = alice.node.identity.public();
    let alice_endpoint = std::net::SocketAddr::from((loopback, ports.0));
    assert!(
        bob.node
            .cached_routing_peers()
            .iter()
            .any(|peer| peer.public == alice_public && peer.addr == alice_endpoint),
        "Bob must retain Alice's exact loopback endpoint across restart"
    );
    assert!(
        !bob.node
            .has_live_presence(&alice_public, std::time::Instant::now())
    );
    assert!(
        bob.node
            .privacy_dial(alice_endpoint, &alice_public)
            .await
            .is_err()
    );
    assert!(
        tokio::time::timeout(Duration::from_millis(100), arx.recv())
            .await
            .is_err()
    );
    alice.set_invisible(false).await.unwrap();
    let proof = alice.node.signed_announce("Alice", ports.0);
    bob.roster
        .lock()
        .unwrap()
        .update(&proof, loopback.into(), bob.user_id());
    assert!(
        bob.node
            .has_live_presence(&alice_public, std::time::Instant::now())
    );
    bob.send_dm(&ids.0, b"after both restart").await.unwrap();
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(3), arx.recv())
            .await
            .unwrap()
            .unwrap()
            .text,
        b"after both restart"
    );
    alice.stop().await;
    bob.stop().await;
}

#[tokio::test]
async fn offline_cached_route_is_not_fresh_online_presence_after_restart() {
    let dir = tempfile::tempdir().unwrap();
    let (alice, _) = start(dir.path(), "alice", 0).await;
    let (bob, _) = start(dir.path(), "bob", 0).await;
    alice.set_invisible(true).await.unwrap();
    let proof = bob.node.signed_announce("Bob", bob.listen_tcp_port());
    alice.roster.lock().unwrap().update(
        &proof,
        std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST),
        alice.user_id(),
    );
    alice.set_allowed(bob.account_id(), true).await.unwrap();
    let bob_id = bob.user_id().to_owned();
    // Cancellation requests do not release a profile still owned by workers.
    // Join both runtimes before reopening Alice with Bob genuinely offline.
    alice.stop().await;
    bob.stop().await;
    let (alice, _) = start(dir.path(), "alice", 0).await;
    assert!(
        alice.peers().iter().all(|p| p.public.user_id() != bob_id),
        "cached route falsely refreshed offline presence"
    );
    alice.stop().await;
}

#[tokio::test]
async fn pinned_private_probe_keeps_routes_without_online_presence_or_new_grants() {
    let dir = tempfile::tempdir().unwrap();
    let (mut alice, _) = start(dir.path(), "alice", 0).await;
    let (bob, _) = start(dir.path(), "bob", 0).await;
    let proof = bob.node.signed_announce("Bob", bob.listen_tcp_port());
    alice.roster.lock().unwrap().update(
        &proof,
        std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST),
        alice.user_id(),
    );
    alice.set_allowed(bob.account_id(), true).await.unwrap();
    bob.set_allowed(alice.account_id(), true).await.unwrap();
    alice.set_invisible(true).await.unwrap();
    bob.set_invisible(true).await.unwrap();
    // Isolate this explicit probe from discovery, accept/delivery, and periodic
    // probes. Join producers and admitted children without closing admission.
    for task in &alice.participant.tasks {
        task.abort();
    }
    for task in std::mem::take(&mut alice.participant.tasks) {
        let _ = task.await;
    }
    alice.node.runtime_work.drain().await;
    let policy = alice.privacy_snapshot();
    let conversations = alice.node.log.lock().unwrap().conversations().unwrap();
    alice.roster.lock().unwrap().evict_stale(Duration::ZERO);
    alice.node.probe_private_routes().await;
    let visible = alice
        .peers()
        .iter()
        .any(|p| p.public.user_id() == bob.user_id());
    let routable = alice.peer_public(bob.user_id()).is_some();
    let after_probe_policy = alice.privacy_snapshot();
    let after_probe_conversations = alice.node.log.lock().unwrap().conversations().unwrap();
    bob.stop().await;
    alice.node.runtime_work.drain().await;
    alice.roster.lock().unwrap().evict_stale(Duration::ZERO);
    alice.node.probe_private_routes().await;
    alice.node.runtime_work.drain().await;
    let absent = alice.peers().is_empty();
    alice.stop().await;
    assert!(
        !visible,
        "private probes must not expose invisible Bob as online"
    );
    assert!(routable);
    assert_eq!(after_probe_policy, policy);
    assert_eq!(after_probe_conversations, conversations);
    assert!(absent, "failed probes must not refresh cached presence");
}

#[tokio::test]
async fn explicit_contact_can_accept_verified_remote_rekey_without_transferring_permissions() {
    let dir = tempfile::tempdir().unwrap();
    let (alice, _) = start(dir.path(), "alice", 0).await;
    let (bob, mut brx) = start(dir.path(), "bob", 0).await;
    let proof = bob.node.signed_announce("Bob", bob.listen_tcp_port());
    alice.roster.lock().unwrap().update(
        &proof,
        std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST),
        alice.user_id(),
    );
    let old = bob.account_id().to_owned();
    alice
        .send_to_account(&old, b"before rekey", None)
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(3), brx.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(
        alice
            .account_history(&old, 100)
            .unwrap()
            .iter()
            .any(|e| e.text == b"before rekey")
    );
    let public = bob.node.identity.public();
    let new = bob.rekey_account().unwrap();
    // Reopening requires retirement of actual workers and their storage lease;
    // dropping the runtime only requests cancellation.
    bob.stop().await;
    let (bob, mut brx) = start(dir.path(), "bob", 0).await;
    assert_eq!(bob.node.identity.public(), public);
    assert_eq!(bob.account_id(), new);
    let new_proof = bob
        .node
        .signed_announce("Rekeyed Bob", bob.listen_tcp_port());
    alice.roster.lock().unwrap().update(
        &new_proof,
        std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST),
        alice.user_id(),
    );
    assert!(
        alice
            .privacy_snapshot()
            .allowed_accounts
            .iter()
            .any(|a| a.id == old)
    );
    assert!(
        !alice
            .privacy_snapshot()
            .allowed_accounts
            .iter()
            .any(|a| a.id == new)
    );
    assert!(
        alice
            .node
            .privacy_dial(
                (std::net::Ipv4Addr::LOCALHOST, bob.listen_tcp_port()).into(),
                &public
            )
            .await
            .is_err(),
        "background authentication must remain sticky"
    );
    alice
        .send_to_account(&new, b"explicit contact after rekey", None)
        .await
        .unwrap();
    let received = tokio::time::timeout(Duration::from_secs(3), brx.recv()).await;
    if received.is_err() {
        let accepted = alice.account_history(&new, 100).ok().and_then(|rows| {
            rows.into_iter()
                .find(|row| row.from_me && row.text == b"explicit contact after rekey")
        });
        let outgoing = accepted.as_ref().and_then(|row| {
            let delivery = alice.node.delivery.lock().unwrap();
            delivery.message(row.id).map(|message| {
                (
                    delivery.status(row.id),
                    message
                        .destinations
                        .iter()
                        .map(|destination| destination.event.id)
                        .collect::<Vec<_>>(),
                )
            })
        });
        let custody = outgoing.as_ref().map(|(_, ids)| {
            ids.iter()
                .map(|id| {
                    let held = bob
                        .node
                        .log
                        .lock()
                        .unwrap()
                        .get(id)
                        .map(|row| row.is_some());
                    let processed = bob.node.received.lock().unwrap().processed(*id);
                    (held, processed)
                })
                .collect::<Vec<_>>()
        });
        let route_current = alice.node.routing_peer(bob.user_id()).is_some_and(|peer| {
            peer.account_id.as_deref() == Some(new.as_str())
                && peer.addr.port() == bob.listen_tcp_port()
        });
        let binding_current = alice
            .node
            .privacy
            .state
            .read()
            .unwrap()
            .as_ref()
            .is_some_and(|state| {
                state.proofs.account_for(&public).as_deref() == Some(new.as_str())
            });
        let receiver_proof_current = bob
            .node
            .historical_author(&alice.node.identity.public().ed25519_pub)
            .is_some_and(|proof| proof.account_id().as_deref() == Some(alice.account_id()));
        let receiver_author_allowed = bob
            .node
            .known_account_allowed(&alice.node.identity.public());
        eprintln!(
            "explicit rekey receive failure: accepted={} delivery={:?} custody={custody:?} route_current={route_current} binding_current={binding_current} receiver_proof_current={receiver_proof_current} receiver_author_allowed={receiver_author_allowed}",
            accepted.is_some(),
            outgoing.as_ref().map(|row| row.0)
        );
    }
    assert_eq!(
        received.unwrap().unwrap().text,
        b"explicit contact after rekey"
    );
    assert!(
        alice
            .privacy_snapshot()
            .allowed_accounts
            .iter()
            .any(|a| a.id == new)
    );
    assert!(
        alice
            .privacy_snapshot()
            .allowed_accounts
            .iter()
            .any(|a| a.id == old)
    );
    assert!(
        alice
            .account_history(&old, 100)
            .unwrap()
            .iter()
            .all(|e| e.text != b"explicit contact after rekey")
    );
    assert!(
        alice
            .account_history(&new, 100)
            .unwrap()
            .iter()
            .all(|e| e.text != b"before rekey")
    );
}

#[tokio::test]
async fn private_probe_rounds_do_not_starve_a_live_peer_after_eight_stalled_routes() {
    let dir = tempfile::tempdir().unwrap();
    // Fixed keys guarantee nine routes sort before Bob, without an unbounded
    // search for identities below a randomly generated live fingerprint.
    let mut identities: Vec<_> = (1..=10)
        .map(|i| crate::identity::device::DeviceIdentity::from_secret_bytes([i; 32], [i + 32; 32]))
        .collect();
    identities.sort_by_key(|device| device.public().user_id());
    let bob_identity = identities.pop().unwrap();
    crate::identity::keystore::save(
        &dir.path().join("accounts/bob/identity.keystore"),
        "pw",
        &bob_identity,
    )
    .unwrap();
    let (bob, _) = start(dir.path(), "bob", 0).await;
    let live_id = bob.user_id().to_owned();
    // Explicitly owned SDK Alice has no automatic runtime probe competing
    // with this fixture's two rounds or their cursor assertions.
    let (tx, _) = tokio::sync::mpsc::unbounded_channel();
    let (ctx, _) = tokio::sync::mpsc::unbounded_channel();
    let (ftx, _) = tokio::sync::mpsc::unbounded_channel();
    let alice = Node::open(
        crate::identity::device::DeviceIdentity::generate(),
        Arc::new(Mutex::new(Roster::default())),
        tx,
        ctx,
        ftx,
        &dir.path().join("alice-messages.log"),
        &dir.path().join("alice-sent.log"),
        "pw",
    )
    .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    alice
        .configure_privacy(
            dir.path(),
            "pw",
            &alice.signed_announce("Alice", listener.local_addr().unwrap().port()),
            Arc::new(crate::discovery::DiscoveryVisibility::new(true)),
        )
        .unwrap();
    let accept = tokio::spawn(alice.clone().run_accept_loop(listener));
    let account = crate::identity::account::Account::generate();
    let mut stalled = Vec::new();
    let mut proofs = Vec::new();
    for device in identities {
        assert!(device.public().user_id() < live_id);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        proofs.push(crate::discovery::Announce::new_with_account(
            &device,
            &account,
            "Stalled",
            listener.local_addr().unwrap().port(),
        ));
        stalled.push(listener);
    }
    proofs.push(bob.node.signed_announce("Live Bob", bob.listen_tcp_port()));
    {
        let mut state = alice.privacy.state.write().unwrap();
        let state = state.as_mut().unwrap();
        for proof in &proofs {
            state
                .policy
                .grant(
                    &proof.account_id().unwrap(),
                    &proof.name,
                    super::super::PermissionSource::Manual,
                )
                .unwrap();
            state.proofs.record(proof).unwrap();
            state
                .routes
                .record(
                    &proof.public(),
                    std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST),
                )
                .unwrap();
        }
    }
    // A legitimate policy operation delays the honest responder beyond the
    // old fixture's 300ms deadline. Fair selection must not require instant auth.
    let delayed_gate = bob.node.privacy.gate.clone();
    let mut delayed_responder = Some(delayed_gate.write().await);
    for proof in &proofs {
        alice.observe_directory_for_test(proof);
    }
    assert_eq!(
        alice
            .privacy
            .route_probe_cursor
            .load(std::sync::atomic::Ordering::Relaxed),
        0
    );
    // Each expired round launches only its two admitted children. Queued routes
    // retain their turn rather than being skipped by the canceled round.
    for launched in [2, 4, 6, 8] {
        alice
            .probe_private_routes_with_budget(Duration::from_millis(300))
            .await;
        assert_eq!(
            alice
                .privacy
                .route_probe_cursor
                .load(std::sync::atomic::Ordering::Relaxed),
            launched,
        );
    }
    assert!(
        alice
            .roster
            .lock()
            .unwrap()
            .get(&live_id)
            .is_some_and(|peer| !peer.has_direct_route())
    );
    {
        let round =
            alice.probe_private_routes_with_budget(super::super::transport::HANDSHAKE_TIMEOUT);
        tokio::pin!(round);
        let release = tokio::time::sleep(Duration::from_millis(400));
        tokio::pin!(release);
        tokio::time::timeout(Duration::from_secs(12), async {
            loop {
                tokio::select! {
                    _ = &mut release, if delayed_responder.is_some() => drop(delayed_responder.take()),
                    _ = &mut round => break,
                    _ = tokio::time::sleep(Duration::from_millis(20)) => {
                        if alice.roster.lock().unwrap().get(&live_id).is_some_and(|peer| peer.has_direct_route()) { break; }
                    }
                }
            }
        }).await.expect("live peer did not complete pinned authentication within the production probe deadline");
        // Dropping the pending round cancels the other stalled child probes.
    }
    let launched = alice
        .privacy
        .route_probe_cursor
        .load(std::sync::atomic::Ordering::Relaxed);
    // The live tenth route may finish and free a worker before this observer
    // sees its roster update. Further queued work is valid up to this round's
    // eight-device bound; expired rounds above still require exactly two starts.
    assert!(
        (10..=16).contains(&launched),
        "live route must be admitted without exceeding the bounded round: {launched} starts"
    );
    assert!(
        alice
            .roster
            .lock()
            .unwrap()
            .get(&live_id)
            .is_some_and(|peer| peer.has_direct_route()),
        "later live route was starved by the same first eight stalled devices"
    );
    accept.abort();
    drop(stalled);
}

#[tokio::test]
async fn private_file_transfer_requires_manifest_scope_and_background_pull_does_not_grant() {
    let dir = tempfile::tempdir().unwrap();
    let (alice, _) = start(dir.path(), "alice", 0).await;
    let (bob, _) = start(dir.path(), "bob", 0).await;
    bob.node.set_attachment_global_auto(true).unwrap();
    let aa = alice.node.signed_announce("Alice", alice.listen_tcp_port());
    let bob_announcement = bob.node.signed_announce("Bob", bob.listen_tcp_port());
    for (receiver, announcement) in [(&alice, &bob_announcement), (&bob, &aa)] {
        receiver.roster.lock().unwrap().update(
            announcement,
            std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST),
            receiver.user_id(),
        );
    }
    bob.set_allowed(alice.account_id(), true).await.unwrap();
    alice.set_invisible(true).await.unwrap();
    bob.set_invisible(true).await.unwrap();
    let path = dir.path().join("sample.txt");
    std::fs::write(&path, b"private attachment bytes").unwrap();
    let file = alice
        .node
        .send_file_dm(bob.user_id(), &path, crate::file::FileKind::File)
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            bob.node.pull_pending_files().await;
            if bob.node.read_file(file).is_ok() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("private file transfer did not complete within the test deadline");
    assert_eq!(
        bob.node.read_file(file).unwrap(),
        b"private attachment bytes"
    );
    // A different file conversation is not automatically authorized merely
    // because the same allowed peer owns it.
    use crate::eventlog::sync::SyncStore;
    let unrelated = crate::eventlog::ConversationId::new([78; 32]);
    let event = crate::eventlog::Event::new(
        &alice.node.identity,
        unrelated,
        1,
        vec![],
        1,
        0,
        crate::eventlog::EventKind::Message,
        b"unrelated chunk".to_vec(),
    );
    alice.node.log.lock().unwrap().append(event).unwrap();
    assert!(
        alice
            .node
            .sync_store(&bob.node.identity.public())
            .lock()
            .unwrap()
            .event_ids(&unrelated)
            .unwrap()
            .is_empty()
    );
    alice.set_allowed(bob.account_id(), false).await.unwrap();
    let snapshot = alice.privacy_snapshot();
    alice.node.pull_pending_files().await;
    assert_eq!(alice.privacy_snapshot(), snapshot);
}

// One certified discovery observation, with the original six-second budget and
// at most two probes at the original zero/five-second cuts.
async fn discover_certified_peer(
    stage: &str,
    from: &NodeRuntime,
    (target_user, target_account, target_port): (&str, &str, u16),
    target_trace: Option<&crate::discovery::service::RoutedDiscovery>,
) -> Result<(), String> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(6);
    let watermark = from.participant.discovery_trace().trace_watermark();
    let endpoint = ([127, 0, 0, 1], target_port).into();
    let mut probes = 0;
    let mut last_probe = Ok(());
    let mut last_cache_error = None;
    let mut next_probe = tokio::time::Instant::now();
    let discovered = tokio::time::timeout_at(deadline, async {
        loop {
            if tokio::time::Instant::now() >= deadline {
                return false;
            }
            if probes < 2 && tokio::time::Instant::now() >= next_probe {
                probes += 1;
                last_probe = from
                    .probe_endpoint(endpoint)
                    .await
                    .map_err(|e| e.to_string());
                // Keep the original zero/five-second cadence. QueryTracker
                // retains independent (source IP, nonce) challenges for five seconds.
                next_probe = tokio::time::Instant::now() + Duration::from_secs(5);
            }
            if tokio::time::Instant::now() >= deadline {
                return false;
            }
            let cached = from.node.cached_peer_snapshot_async().await;
            let fresh = from
                .participant
                .discovery_trace()
                .fresh_certified_probe_since(watermark, endpoint, target_user, target_account);
            let ready = match cached {
                Ok(peers) => {
                    fresh
                        && peers.iter().any(|peer| {
                            peer.public.user_id() == target_user
                                && peer.account_id.as_deref() == Some(target_account)
                        })
                }
                Err(error) => {
                    last_cache_error = Some(error.to_string());
                    false
                }
            };
            if tokio::time::Instant::now() >= deadline {
                return false;
            }
            if ready {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await;
    if matches!(discovered, Ok(true)) && tokio::time::Instant::now() < deadline {
        return Ok(());
    }
    let roster_count = from.roster.lock().unwrap().peers().len();
    Err(format!(
        "{stage}: certified peer discovery timed out; source_udp={}; target_udp={target_port}; probes={probes}; last_probe={last_probe:?}; cache_error={last_cache_error:?}; roster_count={}; source_trace={:?}; target_trace={:?}",
        from.discovery_port(),
        roster_count,
        from.participant.discovery_trace().trace_snapshot(),
        target_trace.map(|trace| trace.trace_snapshot()),
    ))
}

async fn discover(stage: &str, from: &NodeRuntime, target: &NodeRuntime) -> Result<(), String> {
    discover_certified_peer(
        stage,
        from,
        (
            target.user_id(),
            target.account_id(),
            target.discovery_port(),
        ),
        Some(target.participant.discovery_trace()),
    )
    .await
}

// The successful startup path performs no await after launching producers.
// On a current-thread host, aborting these named tasks immediately therefore
// precedes their first poll; the per-instance counter qualifies that boundary.
async fn start_explicit_discovery_runtime(
    base: &Path,
    owner: &str,
) -> (
    NodeRuntime,
    tokio::sync::mpsc::UnboundedReceiver<ReceivedDm>,
) {
    assert_eq!(
        tokio::runtime::Handle::current().runtime_flavor(),
        tokio::runtime::RuntimeFlavor::CurrentThread
    );
    let reservation = crate::transport::net::discovery_socket(0).unwrap();
    let (mut runtime, messages) =
        start(base, owner, reservation.local_addr().unwrap().port()).await;
    runtime.participant.discovery_trace().enable_trace();
    let report = runtime
        .participant
        .retire_ambient_discovery_for_test()
        .await;
    drop(reservation);
    if report.first_polls != 0
        || report.removed != 3
        || report.joined != 3
        || !report.failures.is_empty()
    {
        let cleanup = runtime.stop_for_storage().await.close();
        panic!(
            "explicit discovery ambient retirement failed: {report:?}; runtime cleanup={cleanup:?}"
        );
    }
    (runtime, messages)
}

#[tokio::test]
async fn explicit_certified_discovery_retires_ambient_producers_before_first_poll() {
    let dir = tempfile::tempdir().unwrap();
    let (source, _) = start_explicit_discovery_runtime(dir.path(), "explicit-source").await;
    let (target, mut target_messages) =
        start_explicit_discovery_runtime(dir.path(), "explicit-target").await;
    let discovered = discover("isolated explicit certified discovery", &source, &target).await;
    let sent = source
        .send_to_account(
            target.account_id(),
            b"explicit listener and TCP remain active",
            None,
        )
        .await;
    let received = tokio::time::timeout(Duration::from_secs(6), target_messages.recv()).await;
    let source_polls = source.participant.ambient_discovery_first_polls();
    let target_polls = target.participant.ambient_discovery_first_polls();
    target.stop_for_storage().await.close().unwrap();
    source.stop_for_storage().await.close().unwrap();
    let reservation = crate::transport::net::discovery_socket(0).unwrap();
    let (mut ordinary, _) = start(
        dir.path(),
        "ordinary-ambient",
        reservation.local_addr().unwrap().port(),
    )
    .await;
    drop(reservation);
    let ordinary_polled = tokio::time::timeout(Duration::from_secs(6), async {
        while ordinary.participant.ambient_discovery_first_polls() != 3 {
            tokio::task::yield_now().await;
        }
    })
    .await;
    let ordinary_retired = ordinary
        .participant
        .retire_ambient_discovery_for_test()
        .await;
    ordinary.stop_for_storage().await.close().unwrap();
    discovered.unwrap();
    sent.unwrap();
    assert_eq!(
        received.unwrap().unwrap().text,
        b"explicit listener and TCP remain active"
    );
    assert_eq!(source_polls, 0);
    assert_eq!(target_polls, 0);
    assert!(
        ordinary_polled.is_ok(),
        "ordinary ambient producers must actually be polled"
    );
    assert_eq!(ordinary_retired.first_polls, 3);
    assert_eq!(ordinary_retired.removed, 3);
    assert_eq!(ordinary_retired.joined, 3);
    assert!(ordinary_retired.failures.is_empty(), "{ordinary_retired:?}");
}

#[tokio::test]
async fn certified_discovery_requires_a_fresh_reply_despite_cached_peer() {
    let dir = tempfile::tempdir().unwrap();
    let start_reserved =
        async |owner: &str| start_explicit_discovery_runtime(dir.path(), owner).await;
    let (source, _) = start_reserved("fresh-source").await;
    let (target, _) = start_reserved("fresh-target").await;
    let warm = discover("warm real certified cache", &source, &target).await;
    let target_user = target.user_id().to_owned();
    let target_account = target.account_id().to_owned();
    let target_port = target.discovery_port();
    target.stop_for_storage().await.close().unwrap();
    let cached = source.node.cached_peer_snapshot_async().await.unwrap();
    let cache_present = cached.iter().any(|peer| {
        peer.public.user_id() == target_user
            && peer.account_id.as_deref() == Some(target_account.as_str())
    });
    let stopped = discover_certified_peer(
        "stopped target",
        &source,
        (&target_user, &target_account, target_port),
        None,
    )
    .await;
    let (target, _) = start_reserved("fresh-target").await;
    let same_identity = target.user_id() == target_user && target.account_id() == target_account;
    let recovered = discover("fresh reply after restart", &source, &target).await;
    target.stop_for_storage().await.close().unwrap();
    source.stop_for_storage().await.close().unwrap();
    warm.unwrap();
    assert!(
        cache_present,
        "real UDP must establish the certified cached peer"
    );
    assert!(
        stopped.is_err(),
        "cached peer must not impersonate a fresh query response"
    );
    assert!(
        same_identity,
        "restart must retain the target device and account"
    );
    recovered.unwrap();
}

#[tokio::test]
async fn pairing_previously_known_foreign_device_survives_both_runtime_restarts() {
    let dir = tempfile::tempdir().unwrap();
    let start_reserved =
        async |owner: &str| start_explicit_discovery_runtime(dir.path(), owner).await;
    let (alice, _) = start_reserved("pair-owner").await;
    let (bob, _) = start_reserved("pair-joiner").await;
    let alice_id = alice.user_id().to_owned();
    let bob_id = bob.user_id().to_owned();
    let account = alice.account_id().to_owned();
    assert_ne!(account, bob.account_id());
    discover("before pairing: owner learns joiner", &alice, &bob)
        .await
        .unwrap();
    discover("before pairing: joiner learns owner", &bob, &alice)
        .await
        .unwrap();
    // Force the prior account proof to durable storage before explicit pairing.
    alice.handle().cached_peer_snapshot_async().await.unwrap();
    let code = alice.start_linking();
    let pairing_target = bob
        .roster
        .lock()
        .unwrap()
        .get(&alice_id)
        .cloned()
        .expect("discovery established the certified pairing target");
    let linked = bob.link_device(&alice_id, &code).await;
    assert!(
        linked.is_ok(),
        "known-peer pairing failed: result={linked:?}; linker_user_id={alice_id}; joiner_user_id={bob_id}; certified_account={:?}; roster_target={}; routes={:?}; linker_tcp={}; linker_udp={}; joiner_tcp={}; joiner_udp={}",
        pairing_target.account_id,
        pairing_target.addr,
        pairing_target.routes,
        alice.listen_tcp_port(),
        alice.discovery_port(),
        bob.listen_tcp_port(),
        bob.discovery_port(),
    );
    assert_eq!(linked.unwrap(), account);
    bob.stop().await;
    alice.stop().await;
    let (alice, _) = start_reserved("pair-owner").await;
    let (bob, _) = start_reserved("pair-joiner").await;
    assert_eq!(bob.user_id(), bob_id);
    assert_eq!(bob.account_id(), account);
    discover("after restart: owner learns adopted joiner", &alice, &bob)
        .await
        .unwrap();
    discover("after restart: adopted joiner learns owner", &bob, &alice)
        .await
        .unwrap();
    let (contact, _) = start_reserved("pair-contact").await;
    // Bob and this new contact model separate machines but share 127.0.0.1.
    // Alice's ResponseBudget admits only one query response per source IP per
    // second. Let Bob's response window expire before the contact's first query,
    // so its unchanged six-second deadline covers an eligible challenge.
    tokio::time::sleep(Duration::from_secs(1)).await;
    discover("after restart: contact learns owner", &contact, &alice)
        .await
        .unwrap();
    contact
        .send_to_account(&account, b"after both restarts", None)
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            if bob
                .account_history(contact.account_id(), 10)
                .unwrap()
                .iter()
                .any(|entry| entry.text == b"after both restarts")
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(40)).await;
        }
    })
    .await
    .expect("ongoing certified sibling history synchronization");
    contact.stop().await;
    bob.stop().await;
    alice.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bounded_runtime_automatically_delivers_text_and_sticker_after_recipient_cold_restart() {
    bounded_runtime_cold_recovery_case(false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bounded_runtime_private_reply_survives_public_peer_cold_restart_and_manual_regrant() {
    bounded_runtime_cold_recovery_case(true).await;
}

async fn bounded_runtime_cold_recovery_case(public_regrant: bool) {
    use crate::eventlog::EventId;
    use crate::node::delivery_observation::DeliveryObservationKind;
    use crate::node::delivery_store::DeliveryStatus;
    use futures_util::FutureExt;

    async fn start_bounded(base: &Path, owner: &str) -> NodeRuntime {
        // A cold public fixture launches privately until its named ambient
        // producers retire. This changes startup generation before traffic,
        // never the CLI's cached receipt channels after cold recovery.
        let lease = {
            let directory = base.join("accounts").join(owner);
            let lease = crate::storage::profile::ProfileStorageLease::acquire(&directory).unwrap();
            crate::node::privacy::PrivacyPolicy::open(&directory.join("privacy.policy"), "pw")
                .unwrap()
                .set_invisible(true)
                .unwrap();
            lease
        };
        let reserve = crate::transport::net::discovery_socket(0).unwrap();
        let port = reserve.local_addr().unwrap().port();
        drop(reserve);
        let startup = crate::node::RuntimeStartup::bounded(RuntimeConfig {
            base_dir: base,
            account_id: owner,
            display_name: owner,
            password: "pw",
            discovery_port: port,
            post_office_enabled: false,
            candidate_source: None,
        })
        .with_lease(lease);
        let mut runtime = NodeRuntime::start_owned(startup, |_| Ok(()), |launch| launch(owner))
            .await
            .unwrap();
        assert!(runtime.privacy_snapshot().invisible);
        let retired = runtime
            .participant
            .retire_ambient_discovery_for_test()
            .await;
        assert_eq!(retired.removed, 3);
        assert_eq!(retired.joined, 3);
        assert!(
            retired.failures.is_empty(),
            "named ambient discovery must retire before public loopback traffic"
        );
        runtime.set_invisible(false).await.unwrap();
        assert!(!runtime.privacy_snapshot().invisible);
        runtime
    }
    async fn received_and_confirmed(
        source: &NodeRuntime,
        target: &NodeRuntime,
        id: EventId,
        text: &[u8],
        sticker: Option<&str>,
    ) {
        // Wait on the sender's durable receipt before opening transcript bodies.
        // Repeated history reads compete with the sync work this fixture measures.
        super::super::delivery_runtime_tests::observe_durable_delivery(&source.node, id).await;
        loop {
            let present = match target.account_history(source.account_id(), 20) {
                Ok(history) => {
                    let rows = history
                        .iter()
                        .filter(|entry| entry.id == id)
                        .collect::<Vec<_>>();
                    assert!(rows.len() <= 1, "accepted original ID must not duplicate");
                    rows.first().is_some_and(|entry| {
                        assert_eq!(entry.text, text);
                        assert_eq!(entry.sticker.as_deref(), sticker);
                        !entry.from_me
                    })
                }
                Err(NodeError::Log(LogError::StaleCursor)) => false,
                Err(error) => panic!("bounded receiver history observation failed: {error}"),
            };
            if present {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    let trace = Arc::new(std::sync::Mutex::new(std::collections::VecDeque::new()));
    let trace_started = std::time::Instant::now();
    let install_trace = |runtime: &NodeRuntime, index: usize| {
        let trace = trace.clone();
        *runtime.node.account_client_test_hook.lock().unwrap() = Some(Arc::new(move |_, phase| {
            if !phase.starts_with("delivery_") && !phase.starts_with("range_prepare_") {
                return;
            }
            let mut trace = trace.lock().unwrap();
            if trace.len() == 256 {
                trace.pop_front();
            }
            trace.push_back((trace_started.elapsed().as_millis(), index, phase));
        }));
    };
    let root = tempfile::tempdir().unwrap();
    // Hidden handshakes withdraw presence even for explicitly allowed
    // contacts. Both cases need genuine rediscovery for new connections.
    // Keep the peers visible on loopback only after retiring LAN discovery.
    for owner in ["sender", "recipient"] {
        std::fs::create_dir_all(root.path().join("accounts").join(owner)).unwrap();
    }
    let mut sender = None;
    let mut recipient = None;
    let result = std::panic::AssertUnwindSafe(async {
        sender = Some(start_bounded(root.path(), "sender").await);
        recipient = Some(start_bounded(root.path(), "recipient").await);
        let a = sender.as_ref().unwrap();
        let b = recipient.as_ref().unwrap();
        install_trace(a, 0);
        install_trace(b, 1);
        let a_proof = a.node.signed_announce("sender", a.listen_tcp_port());
        let b_proof = b.node.signed_announce("recipient", b.listen_tcp_port());
        for (runtime, proof) in [(a, &b_proof), (b, &a_proof)] {
            runtime.roster.lock().unwrap().update(
                proof,
                std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST),
                runtime.user_id(),
            );
            runtime.node.cached_peer_snapshot().unwrap();
        }
        if !public_regrant {
            a.node.set_allowed(b.account_id(), true).await.unwrap();
            b.node.set_allowed(a.account_id(), true).await.unwrap();
        }
        let recipient_account = b.account_id().to_owned();
        let recipient_device = b.user_id().to_owned();
        let old_port = b.listen_tcp_port();
        let old_node = Arc::downgrade(&b.node);
        // Keep the original shared deadline. Fixed phase labels distinguish
        // ratchet setup from the additional payload checks without exposing IDs
        // or message contents in hosted failure output.
        let mut establishment_phase = "first enqueue";
        let mut establishment_id = None;
        let mut establishment_index = 0;
        let establishment_started = std::time::Instant::now();
        let mut establishment_completions = Vec::new();
        let established = tokio::time::timeout(Duration::from_secs(8), async {
            let first = a.node.enqueue_to_account(&recipient_account, b"before restart", None).await.unwrap();
            establishment_id = Some(first);
            establishment_phase = "first receipt";
            received_and_confirmed(a, b, first, b"before restart", None).await;
            establishment_completions.push(("first", establishment_started.elapsed().as_millis()));
            establishment_phase = "reply enqueue";
            establishment_index = 1;
            establishment_id = None;
            let reply = b.node.enqueue_to_account(a.account_id(), b"established reply", None).await.unwrap();
            establishment_id = Some(reply);
            establishment_phase = "reply receipt";
            received_and_confirmed(b, a, reply, b"established reply", None).await;
            establishment_completions.push(("reply", establishment_started.elapsed().as_millis()));
            for (index, (label, body)) in [("unicode", "你好 🌍 café".as_bytes().to_vec()), ("multiline", b"first\nsecond\nthird".to_vec()), ("long unicode", "mesh消息🙂 ".repeat(300).into_bytes())].into_iter().enumerate() {
                establishment_index = index + 2;
                establishment_phase = label;
                establishment_id = None;
                let id = a.node.enqueue_to_account(&recipient_account, &body, None).await.unwrap();
                establishment_id = Some(id);
                received_and_confirmed(a, b, id, &body, None).await;
                establishment_completions.push((label, establishment_started.elapsed().as_millis()));
            }
        }).await;
        let establishment_status = if established.is_err() {
            establishment_id.and_then(|id| {
                let source = if establishment_index == 1 { b } else { a };
                source.node.delivery_status(id)
            })
        } else {
            None
        };
        let establishment_received = if established.is_err() {
            establishment_id.map(|id| {
                let (source, target) = if establishment_index == 1 { (b, a) } else { (a, b) };
                target.account_history(source.account_id(), 20)
                    .map(|rows| rows.iter().any(|row| row.id == id))
                    .map_err(|_| "history observation unavailable")
            })
        } else { None };
        let establishment_trace = established.is_err().then(|| trace.lock().unwrap().clone());
        assert!(established.is_ok(), "full bounded runtimes must establish bidirectional persisted ratchets: exchange={establishment_index}, phase={establishment_phase}, enqueued={}, delivery={establishment_status:?}, received={establishment_received:?}, completed_ms={establishment_completions:?}, trace={establishment_trace:?}", establishment_id.is_some());

        recipient.take().unwrap().stop().await;
        assert!(old_node.upgrade().is_none(), "full old receiver runtime must release its Node");
        let profile = root.path().join("accounts/recipient");
        drop(crate::storage::profile::ProfileStorageLease::acquire(&profile).unwrap());
        // The real stable-listener fallback chooses a new TCP port while the
        // old endpoint is reserved but has no protocol server.
        let old_listener = crate::node::bind_dual_stack_listener(old_port).await.unwrap();
        let text_id = a.node.enqueue_to_account(&recipient_account, b"queued after close", None).await.unwrap();
        let sticker_id = a.node.enqueue_sticker_to_account(&recipient_account, "1f44b", b"wave after close").await.unwrap();
        let file_path = root.path().join("offline-receipt-file.txt");
        let file_bytes = b"outbound custody fixture original\n";
        std::fs::write(&file_path, file_bytes).unwrap();
        let (file_id, file_conversation) = a.node.enqueue_file_to_account(
            &recipient_account, &file_path, crate::file::FileKind::File,
        ).await.unwrap();
        let ids = [text_id, sticker_id, file_id];
        assert_eq!(ids.into_iter().collect::<std::collections::BTreeSet<_>>().len(), 3);
        let originals = {
            let store = a.node.delivery.lock().unwrap();
            ids.map(|id| {
                assert_eq!(store.status(id), Some(DeliveryStatus::Awaiting));
                let message = store.message(id).unwrap();
                assert_eq!(message.destinations.len(), 1);
                message.destinations[0].event.id
            })
        };
        recipient = Some(start_bounded(root.path(), "recipient").await);
        let b = recipient.as_ref().unwrap();
        install_trace(b, 2);
        let public_generation = b.node.privacy.generation.load(std::sync::atomic::Ordering::SeqCst);
        assert_eq!(b.account_id(), recipient_account);
        assert_eq!(b.user_id(), recipient_device);
        assert_ne!(b.listen_tcp_port(), old_port);
        let fresh = b.node.signed_announce("recipient", b.listen_tcp_port());
        assert!(fresh.verify());
        // Publish the actual signed replacement route once. The wait below
        // does not call peers(), flush, transfer, or explicit reconciliation.
        a.roster.lock().unwrap().update(&fresh, std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST), a.user_id());
        let recovered = tokio::time::timeout(Duration::from_secs(8), async {
            received_and_confirmed(a, b, ids[0], b"queued after close", None).await;
            received_and_confirmed(a, b, ids[1], b"wave after close", Some("1f44b")).await;
            // Delivered confirms durable recipient manifest custody, not an
            // attachment approval, chunk download, export, or read receipt.
            received_and_confirmed(a, b, ids[2], b"", None).await;
            let history = b.account_history(a.account_id(), 20).unwrap();
            let card = history.iter().find(|entry| entry.id == file_id).unwrap();
            let file = card.file.as_ref().expect("original file ID retains manifest metadata");
            assert_eq!(file.file_conv, file_conversation);
            assert_eq!(file.name, "offline-receipt-file.txt");
            assert_eq!(file.size, file_bytes.len() as u64);
            assert!(!file.media);
        }).await;
        let evidence = recovered.is_err().then(|| originals.map(|id| {
            let held = { b.node.log.lock().unwrap().get(&id).map(|event| event.is_some()) };
            let processed = { b.node.received.lock().unwrap().processed(id) };
            (held, processed)
        }));
        let sender_evidence = recovered.is_err().then(|| {
            // A private projection includes message IDs. Failure diagnostics
            // retain only fixed status labels for these three fixture messages.
            let mut labels = [("unknown", "unknown"); 3];
            for ((_, status, observation), label) in a.node
                .account_delivery_observations(&recipient_account, &ids)
                .into_iter()
                .zip(labels.iter_mut())
            {
                *label = (
                    match status {
                        DeliveryStatus::Awaiting => "awaiting",
                        DeliveryStatus::Delivered => "delivered",
                    },
                    match observation.map(|item| item.kind) {
                        Some(DeliveryObservationKind::Attempting) => "attempting",
                        Some(DeliveryObservationKind::RetryScheduled) => "retry_scheduled",
                        Some(DeliveryObservationKind::EmbeddedRetryScheduled) => "embedded_retry_scheduled",
                        Some(DeliveryObservationKind::EmbeddedRetryPaused) => "embedded_retry_paused",
                        Some(DeliveryObservationKind::AwaitingReceipt) => "awaiting_receipt",
                        None => "unknown",
                    },
                );
            }
            labels
        });
        let recovery_trace = recovered.is_err().then(|| trace.lock().unwrap().clone());
        assert!(recovered.is_ok(), "full runtime cold recovery failed: sender(status,last-attempt)={sender_evidence:?}; receiver(ciphertext-held,plaintext-processed)={evidence:?}; trace={recovery_trace:?}");
        if !public_regrant {
            drop(old_listener);
            return;
        }
        assert!(!a.privacy_snapshot().invisible && !b.privacy_snapshot().invisible);
        assert_eq!(b.node.privacy.generation.load(std::sync::atomic::Ordering::SeqCst), public_generation);
        // Native hidden-contacts sends one additional GUI -> CLI message after
        // all three receipts, before its GUI visibility/regrant sequence.
        // Match the native plaintext-only boundary: a receipt can still be
        // in flight when the GUI changes its privacy generation.
        tokio::time::timeout(Duration::from_secs(60), async {
            let id = a.node.enqueue_to_account(b.account_id(), b"before privacy cut", None).await.unwrap();
            loop {
                if b.account_history(a.account_id(), 20).unwrap().iter().any(|row|
                    row.id == id && !row.from_me && row.text == b"before privacy cut"
                ) { break; }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }).await.expect("the original pre-privacy GUI message must reach the cold CLI");
        assert_eq!(b.node.privacy.generation.load(std::sync::atomic::Ordering::SeqCst), public_generation);
        a.set_invisible(true).await.unwrap();
        assert!(a.privacy_snapshot().invisible);
        assert!(!b.privacy_snapshot().invisible, "CLI must remain public with its post-cold receipt sessions");
        a.node.set_allowed(b.account_id(), false).await.unwrap();
        assert!(!a.privacy_snapshot().allowed_accounts.iter().any(|grant| grant.id == b.account_id()));
        assert_eq!(b.node.privacy.generation.load(std::sync::atomic::Ordering::SeqCst), public_generation);
        let private_reply = b"private reply after manual regrant";
        let private_recovered = tokio::time::timeout(Duration::from_secs(60), async {
            // Observe the committed grant concurrently with best-effort presence
            // publication, matching the native UI's acceptance boundary.
            let (grant, ()) = tokio::join!(
                a.node.set_allowed(b.account_id(), true),
                async {
                    loop {
                        if a.privacy_snapshot().allowed_accounts.iter().any(|grant| {
                            grant.id == b.account_id()
                                && grant.source == crate::node::privacy::PermissionSource::Manual
                        }) { break; }
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                    assert!(a.node.known_account_allowed(&b.node.identity.public()));
                    b.node.send_to_account(a.account_id(), private_reply, None).await.unwrap();
                    let accepted = loop {
                        match b.account_history(a.account_id(), 20) {
                            Ok(history) => {
                                let rows = history.iter().filter(|row| row.from_me && row.text == private_reply).collect::<Vec<_>>();
                                assert_eq!(rows.len(), 1, "one original private reply must be locally accepted");
                                break rows[0].id;
                            }
                            Err(NodeError::Log(LogError::StaleCursor)) => tokio::time::sleep(Duration::from_millis(10)).await,
                            Err(_) => panic!("CLI accepted reply history observation failed"),
                        }
                    };
                    received_and_confirmed(b, a, accepted, private_reply, None).await;
                }
            );
            grant.expect("manual grant must commit through its owning policy method");
        }).await;
        let return_route_current = b.node.routing_peer(a.user_id()).is_some_and(|peer| {
            peer.public == a.node.identity.public()
                && peer.account_id.as_deref() == Some(a.account_id())
                && peer.addr.port() == a.listen_tcp_port()
        });
        let reply_accepted = b.account_history(a.account_id(), 20).is_ok_and(|rows| rows.iter().any(|row| row.from_me && row.text == private_reply));
        let reply_received = a.account_history(b.account_id(), 20).is_ok_and(|rows| rows.iter().any(|row| !row.from_me && row.text == private_reply));
        assert_eq!(b.node.privacy.generation.load(std::sync::atomic::Ordering::SeqCst), public_generation);
        if private_recovered.is_err() {
            let history = b.account_history(a.account_id(), 20).unwrap();
            let id = history.iter().find(|row| row.from_me && row.text == private_reply).unwrap().id;
            let event_id = b.node.delivery.lock().unwrap().message(id).unwrap().destinations[0].event.id;
            let held = a.node.log.lock().unwrap().get(&event_id).unwrap().is_some();
            let processed = a.node.received.lock().unwrap().processed(event_id).unwrap();
            let proof_current = a.node.historical_author(&b.node.identity.public().ed25519_pub).is_some_and(|proof| proof.account_id().as_deref() == Some(b.account_id()));
            let author_allowed = a.node.known_account_allowed(&b.node.identity.public());
            eprintln!("private-reply boundary ciphertext_held={held} processed={processed} author_proof_current={proof_current} author_allowed={author_allowed} delivery_status={:?}", b.node.delivery_status(id));
        }
        assert!(private_recovered.is_ok(), "authorized private reply did not recover: return_route_current={return_route_current} locally_accepted={reply_accepted} receiver_plaintext={reply_received}");
        drop(old_listener);
    }).catch_unwind().await;
    let mut cleanup_failure = None;
    for runtime in [recipient.take(), sender.take()].into_iter().flatten() {
        let stopped = std::panic::AssertUnwindSafe(runtime.stop())
            .catch_unwind()
            .await;
        if cleanup_failure.is_none() {
            cleanup_failure = stopped.err();
        }
    }
    if let Err(error) = result {
        std::panic::resume_unwind(error);
    }
    if let Some(error) = cleanup_failure {
        std::panic::resume_unwind(error);
    }
}
