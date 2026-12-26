//! Loopback signaling and per-office TURN issuance for isolated browser acceptance.
use super::*;
use crate::node::Node;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, BufReader};

#[tokio::test]
async fn group_voice_relay_call_checks_membership_at_both_sites() {
    with_sites(false, None, async |[host, guest], _| {
        let group = host.install_voice_group_for_test(&guest, true);
        let absent_at_guest = host.install_voice_group_for_test(&guest, false);
        let packet = |group: ConversationId, kind: &str| {
            serde_json::json!({
                "protocol": if kind == "track" { "group-voice-3" } else { "group-voice-1" }, "group": hex::encode(group.as_bytes()),
                "meeting": "live-test", "kind": kind,
            })
            .to_string()
            .into_bytes()
        };
        let mut guest_inbox = guest.take_call_signal_receiver().unwrap();
        let mut host_inbox = host.take_call_signal_receiver().unwrap();
        let target = guest.user_id();
        assert!(
            host.send_call_signal(&target, &packet(ConversationId::new([99; 32]), "announce"))
                .await
                .is_err()
        );
        assert!(
            host.send_call_signal(&target, &packet(group, "unknown"))
                .await
                .is_err()
        );
        host.send_call_signal(&target, &packet(absent_at_guest, "announce"))
            .await
            .unwrap();
        guest.refresh_bridge_directory().await;
        assert!(guest_inbox.try_recv().is_err());
        for kind in ["announce", "track", "leave"] {
            let payload = packet(group, kind);
            host.send_call_signal(&target, &payload).await.unwrap();
            guest.refresh_bridge_directory().await;
            let received = guest_inbox.try_recv().unwrap();
            assert_eq!((received.from, received.payload), (host.user_id(), payload));
        }
        let join = packet(group, "join");
        guest
            .send_call_signal(&host.user_id(), &join)
            .await
            .unwrap();
        host.refresh_bridge_directory().await;
        let received = host_inbox.try_recv().unwrap();
        assert_eq!((received.from, received.payload), (guest.user_id(), join));
    })
    .await;
}

#[derive(Deserialize)]
pub(super) struct TurnSite {
    url: String,
    secret: String,
}

impl TurnSite {
    fn install(
        self,
        endpoint: IndexedRelayEndpoint,
        dir: &std::path::Path,
        device: &DeviceIdentity,
    ) -> IndexedRelayEndpoint {
        let path = dir.join("issuer.json");
        std::fs::write(&path, json!({"urls":[self.url], "shared_secret":self.secret, "allowed_devices":[device.user_id()]}).to_string()).unwrap();
        endpoint.with_turn_issuer(&path).unwrap()
    }
}

use crate::discovery::Announce;
use crate::identity::account::Account;

// An attachment can invalidate the inventory before negotiation or during
// the conditional exchange. Both peers must keep serving in either case.
fn inventory_changed(error: &IndexedRelayError) -> bool {
    matches!(
        error,
        IndexedRelayError::PreparationPending | IndexedRelayError::Store(LogError::StaleCursor)
    )
}

async fn sync_fixture_inventory(
    linked: bool,
    mut exchange: impl AsyncFnMut() -> Result<usize, IndexedRelayError>,
) -> Result<usize, IndexedRelayError> {
    for _ in 0..2 {
        match exchange().await {
            Err(ref error) if linked && inventory_changed(error) => continue,
            result => return result,
        }
    }
    exchange().await
}

#[tokio::test]
async fn relay_call_fixture_retries_only_transient_inventory_misses() {
    let mut attempts = 0;
    let result = sync_fixture_inventory(true, async || {
        attempts += 1;
        if attempts == 1 {
            return Err(IndexedRelayError::PreparationPending);
        }
        if attempts == 2 {
            return Err(IndexedRelayError::Store(LogError::StaleCursor));
        }
        Ok(7)
    })
    .await;
    assert_eq!(result.unwrap(), 7);
    assert_eq!(attempts, 3);
    for (linked, pending, expected) in [(true, true, 3), (false, true, 1), (true, false, 1)] {
        let mut attempts = 0;
        let result = sync_fixture_inventory(linked, async || {
            attempts += 1;
            Err(if pending {
                IndexedRelayError::PreparationPending
            } else {
                IndexedRelayError::UnsupportedVersion
            })
        })
        .await;
        assert!(result.is_err());
        assert_eq!(attempts, expected);
    }
}

async fn listen(
    endpoint: IndexedRelayEndpoint,
    identity: Arc<DeviceIdentity>,
    concurrent_delivery: bool,
    linked: bool,
) -> (SocketAddr, tokio::task::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let task = tokio::spawn(async move {
        let mut sessions = tokio::task::JoinSet::new();
        loop {
            tokio::select! {
                incoming = listener.accept() => {
                    let socket = incoming.unwrap().0;
                    let endpoint = endpoint.clone();
                    let identity = identity.clone();
                    sessions.spawn(async move {
                        let channel = SecureChannel::accept(socket,&identity).await.unwrap();
                        // Direct delivery can win and cancel the competing upload.
                        // Keep the test office alive for subsequent authenticated calls.
                        match endpoint.serve_tcp_connection_checked(channel,&identity).await {
                            Err(IndexedRelayError::Transport(crate::transport::TransportError::Io(io)))
                                if concurrent_delivery && io.kind() == std::io::ErrorKind::UnexpectedEof => {}
                            // The requester owns bounded retries for inventory churn.
                            Err(ref error) if linked && inventory_changed(error) => {}
                            result => result.unwrap(),
                        }
                    });
                }
                Some(done) = sessions.join_next() => done.unwrap(),
            }
        }
    });
    (addr, task)
}
fn participant(
    path: &std::path::Path,
    id: DeviceIdentity,
    office: &DeviceIdentity,
    addr: SocketAddr,
) -> (Arc<Node>, Arc<Mutex<crate::discovery::Roster>>, Announce) {
    let proof =
        Announce::new_post_office_with_account(office, &Account::generate(), "office", addr.port());
    participant_with_office(path, id, proof, addr)
}

fn participant_with_office(
    path: &std::path::Path,
    id: DeviceIdentity,
    office_proof: Announce,
    addr: SocketAddr,
) -> (Arc<Node>, Arc<Mutex<crate::discovery::Roster>>, Announce) {
    participant_for_account(path, id, office_proof, addr, Account::generate())
}

fn participant_for_account(
    path: &std::path::Path,
    id: DeviceIdentity,
    office_proof: Announce,
    addr: SocketAddr,
    account: Account,
) -> (Arc<Node>, Arc<Mutex<crate::discovery::Roster>>, Announce) {
    let own = Announce::new_with_account(&id, &account, "participant", 1);
    let roster = Arc::new(Mutex::new(crate::discovery::Roster::default()));
    roster
        .lock()
        .unwrap()
        .update(&office_proof, addr.ip(), &id.user_id());
    let node = crate::node::Node::open_with_account(
        id,
        account,
        roster.clone(),
        tokio::sync::mpsc::unbounded_channel().0,
        tokio::sync::mpsc::unbounded_channel().0,
        tokio::sync::mpsc::unbounded_channel().0,
        &path.join("events.log"),
        &path.join("sent.log"),
        "pw",
    )
    .unwrap();
    node.configure_privacy(
        path,
        "pw",
        &own,
        Arc::new(crate::discovery::DiscoveryVisibility::default()),
    )
    .unwrap();
    node.set_bridge_discovery_enabled(true);
    node.set_relay_calls_enabled(true);
    (node, roster, office_proof)
}

#[tokio::test]
async fn turn_issuer_discovered_during_call_setup_can_issue_the_first_credential() {
    let issuer = Arc::new(DeviceIdentity::generate());
    let device = DeviceIdentity::generate();
    let (root, store) = office(DeviceIdentity::generate());
    let site = TurnSite {
        url: "turn:127.0.0.1:3478?transport=udp".into(),
        secret: "test-site-credential-secret-at-least-32-bytes".into(),
    };
    let endpoint = site.install(
        IndexedRelayEndpoint::new(store, None, None),
        root.path(),
        &device,
    );
    let (addr, server) = listen(endpoint, issuer.clone(), false, false).await;
    let client = tempfile::tempdir().unwrap();
    let (node, roster, _) = participant(client.path(), device, &DeviceIdentity::generate(), addr);
    let office_id = issuer.user_id();
    let grant = node.call_turn_credentials(&office_id);
    tokio::pin!(grant);
    assert!(
        tokio::time::timeout(Duration::from_millis(10), &mut grant)
            .await
            .is_err()
    );
    let proof = Announce::new_post_office_with_account(
        &issuer,
        &Account::generate(),
        "issuer",
        addr.port(),
    );
    roster
        .lock()
        .unwrap()
        .update(&proof, addr.ip(), &node.user_id());
    let credential = tokio::time::timeout(Duration::from_secs(3), grant)
        .await
        .unwrap()
        .unwrap();
    assert!(credential.contains("turn:127.0.0.1:3478"));
    server.abort();
}

pub(super) async fn with_sites(
    network_mode: bool,
    turn: Option<[TurnSite; 2]>,
    run: impl AsyncFnOnce([Arc<Node>; 2], [String; 2]),
) {
    with_site_services(network_mode, turn, false, false, run).await;
}

pub(super) async fn with_site_services(
    network_mode: bool,
    turn: Option<[TurnSite; 2]>,
    conference: bool,
    transit: bool,
    run: impl AsyncFnOnce([Arc<Node>; 2], [String; 2]),
) {
    let west = Arc::new(DeviceIdentity::generate());
    let east = Arc::new(DeviceIdentity::generate());
    let (west_root, wstore) = office(DeviceIdentity::generate());
    let (east_root, estore) = office(DeviceIdentity::generate());
    prepare(&wstore);
    prepare(&estore);
    let authority = DeviceIdentity::generate();
    let make = |store, own: &DeviceIdentity, peer: &DeviceIdentity| {
        use crate::postoffice::network::{NetworkMembership, NetworkPolicy, RelayNetwork};
        let trust = if network_mode {
            let now = unix_now();
            let policy = NetworkPolicy::new(authority.public().ed25519_pub);
            let member = NetworkMembership::issue(
                &authority,
                &own.user_id(),
                now,
                Duration::from_secs(86400),
            )
            .unwrap();
            IndexedRelayTrust::Network(
                RelayNetwork::new(policy, member, &own.public(), now).unwrap(),
            )
        } else {
            IndexedRelayTrust::Pinned(Arc::new(HashSet::from([peer.user_id()])))
        };
        IndexedRelayEndpoint::new(store, Some(FederationDirectory::new()), Some(trust))
    };
    let west_device = DeviceIdentity::generate();
    let east_device = DeviceIdentity::generate();
    let middle = Arc::new(DeviceIdentity::generate());
    let mut west_endpoint = make(wstore, &west, if transit { &middle } else { &east });
    let mut east_endpoint = make(estore, &east, if transit { &middle } else { &west });
    let hub = if transit {
        let (root, store) = office(DeviceIdentity::generate());
        prepare(&store);
        let mut endpoint = make(store, &middle, &west);
        if !network_mode {
            endpoint.trust = Some(IndexedRelayTrust::Pinned(Arc::new(HashSet::from([
                west.user_id(),
                east.user_id(),
            ]))));
        }
        let (addr, task) = listen(endpoint.clone(), middle.clone(), false, false).await;
        Some((root, endpoint, addr, task))
    } else {
        None
    };
    if conference {
        for (endpoint, root, device) in [
            (&mut west_endpoint, &west_root, &west_device),
            (&mut east_endpoint, &east_root, &east_device),
        ] {
            let path = root.path().join("fanout.json");
            std::fs::write(&path,json!({"bind_ip":"127.0.0.1","allowed_devices":[device.user_id()],"upstream_ips":["127.0.0.1"]}).to_string()).unwrap();
            *endpoint = endpoint.clone().with_conference_config(&path).unwrap();
        }
    }
    let browser = turn.is_some();
    if let Some([a, b]) = turn {
        west_endpoint = a.install(west_endpoint, west_root.path(), &west_device);
        east_endpoint = b.install(east_endpoint, east_root.path(), &east_device);
    }
    let linked = browser && std::env::var("MESH_TEST_LINKED_VIEW").as_deref() == Ok("1");
    let (waddr, wserver) = listen(west_endpoint.clone(), west.clone(), linked, linked).await;
    let (eaddr, eserver) = listen(east_endpoint.clone(), east.clone(), false, linked).await;
    let client_a = tempfile::tempdir().unwrap();
    let client_b = tempfile::tempdir().unwrap();
    let (left, right) = if linked {
        let account = Account::generate();
        let other = Account::from_secret_bytes_with_created_at(
            account.secret_bytes(),
            account.created_at_ms(),
        )
        .unwrap();
        let a = Announce::new_post_office_with_account(
            &west,
            &Account::generate(),
            "office",
            waddr.port(),
        );
        let b = Announce::new_post_office_with_account(
            &east,
            &Account::generate(),
            "office",
            eaddr.port(),
        );
        (
            participant_for_account(client_a.path(), west_device, a, waddr, account),
            participant_for_account(client_b.path(), east_device, b, eaddr, other),
        )
    } else {
        (
            participant(client_a.path(), west_device, &west, waddr),
            participant(client_b.path(), east_device, &east, eaddr),
        )
    };
    let (caller, west_roster, west_proof) = left;
    let (callee, east_roster, east_proof) = right;
    if linked {
        caller.link_view_fixture_peer(&callee);
        callee.link_view_fixture_peer(&caller);
    }
    if browser {
        // Let both real consent epochs age beyond the clock-skew guard.
        tokio::time::sleep(Duration::from_secs(5)).await;
    } else {
        caller.settle_relay_call_clock_for_test();
        callee.settle_relay_call_clock_for_test();
    }
    let refresh = async || {
        for (roster, proof, addr, local) in [
            (&west_roster, &west_proof, waddr, &caller),
            (&east_roster, &east_proof, eaddr, &callee),
        ] {
            roster
                .lock()
                .unwrap()
                .update(proof, addr.ip(), &local.user_id());
        }
        caller.refresh_bridge_directory().await;
        callee.refresh_bridge_directory().await;
        // This fixture runs no daemon digest worker. A concurrent attachment
        // can dirty either inventory, including during the first exchange.
        let links = if let Some((_, hub, addr, _)) = &hub {
            vec![
                (hub, &middle, waddr, &west_endpoint, &west),
                (hub, &middle, eaddr, &east_endpoint, &east),
                (&west_endpoint, &west, *addr, hub, &middle),
                (&east_endpoint, &east, *addr, hub, &middle),
            ]
        } else {
            vec![
                (&west_endpoint, &west, eaddr, &east_endpoint, &east),
                (&east_endpoint, &east, waddr, &west_endpoint, &west),
            ]
        };
        for (source, identity, addr, target, peer) in links {
            sync_fixture_inventory(linked, async || {
                if linked {
                    prepare(&source.office);
                    prepare(&target.office);
                }
                source
                    .sync_with_relay_checked(addr, identity, &peer.public())
                    .await
            })
            .await
            .unwrap();
        }
        caller.refresh_bridge_directory().await;
        callee.refresh_bridge_directory().await;
    };
    refresh().await;
    for (roster, peer, local) in [
        (&west_roster, &callee, &caller),
        (&east_roster, &caller, &callee),
    ] {
        let introduced = roster.lock().unwrap().get(&peer.user_id()).unwrap().clone();
        assert!(!introduced.has_direct_route());
        assert!(local.has_relay_call_route(&introduced));
    }
    let mut work = Box::pin(run(
        [caller.clone(), callee.clone()],
        [west.user_id(), east.user_id()],
    ));
    if browser {
        // Browser startup, negotiation and a blocked call can outlast a registration.
        // Refresh signed local-office observations and both directory directions
        // throughout the run with the normal SDK admission and expiry rules.
        let interval = crate::discovery::roster::PUBLIC_PRESENCE_TTL / 3;
        let upkeep = async {
            loop {
                tokio::time::sleep(interval).await;
                refresh().await;
            }
        };
        tokio::select! {
            () = &mut work => {},
            () = upkeep => unreachable!(),
        }
    } else {
        work.await;
    }
    if let Some((_, _, _, task)) = hub {
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
    }
    wserver.abort();
    eserver.abort();
    assert!(wserver.await.unwrap_err().is_cancelled());
    assert!(eserver.await.unwrap_err().is_cancelled());
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum Request {
    CheckLinkedTraffic,
    CreateGroup,
    Member {
        site: usize,
        group: String,
        device: String,
    },
    Ice {
        site: usize,
    },
    Signal {
        site: usize,
        target: String,
        payload: String,
    },
}

fn reply(result: Value) {
    use std::io::Write;
    println!("\nmesh-call {result}");
    std::io::stdout().flush().unwrap();
}

#[tokio::test]
#[ignore = "stdio host for the opt-in dual TURN browser acceptance scenario"]
async fn browser_turn_signaling_host() {
    if let Ok(offices) = std::env::var("MESH_TEST_LIVE_OFFICES") {
        live_offices::serve(&offices).await;
        return;
    }
    let Ok(config) = std::env::var("MESH_TEST_TURN_SITES") else {
        return;
    };
    with_sites(
        false,
        Some(serde_json::from_str(&config).unwrap()),
        serve_browser,
    )
    .await;
}

async fn serve_browser(nodes: [Arc<Node>; 2], offices: [String; 2]) {
    let mut inboxes = nodes
        .each_ref()
        .map(|n| n.take_call_signal_receiver().unwrap());
    reply(json!(nodes.each_ref().map(|n| n.user_id())));
    let mut input = BufReader::new(tokio::io::stdin()).lines();
    while let Some(line) = input.next_line().await.unwrap() {
        match serde_json::from_str::<Request>(&line).unwrap() {
            Request::CheckLinkedTraffic => {
                assert_eq!(nodes[0].account_id(), nodes[1].account_id());
                Box::pin(nodes[0].check_linked_view_traffic()).await;
                reply(json!(true));
            }
            Request::CreateGroup => {
                let group = nodes[0].install_voice_group_for_test(&nodes[1], true);
                reply(json!(hex::encode(group.as_bytes())));
            }
            Request::Member {
                site,
                group,
                device,
            } => {
                let mut id = [0; 32];
                hex::decode_to_slice(group, &mut id).unwrap();
                reply(json!(
                    nodes[site]
                        .group_voice_member(ConversationId::new(id), &device)
                        .unwrap()
                ));
            }
            Request::Ice { site } => {
                let servers = nodes[site]
                    .call_turn_credentials(&offices[site])
                    .await
                    .expect("pinned office grants a credential");
                reply(serde_json::from_str(&servers).unwrap());
            }
            Request::Signal {
                site,
                target,
                payload,
            } => {
                let receiver = 1 - site;
                assert_eq!(target, nodes[receiver].user_id());
                nodes[site]
                    .send_call_signal(&target, payload.as_bytes())
                    .await
                    .unwrap();
                // Trigger the recipient's normal directory refresh explicitly. The
                // browser fixture owns when this SDK scheduling boundary runs.
                let signal = tokio::time::timeout(Duration::from_secs(20), async {
                    loop {
                        nodes[receiver].refresh_bridge_directory().await;
                        if let Ok(signal) = inboxes[receiver].try_recv() {
                            break signal;
                        }
                        tokio::time::sleep(Duration::from_secs(1)).await;
                    }
                })
                .await
                .expect("authenticated relay signal");

                assert_eq!(signal.from, nodes[site].user_id());
                assert_eq!(signal.payload, payload.as_bytes());
                reply(
                    json!({"from":signal.from,"payload":String::from_utf8(signal.payload).unwrap()}),
                );
            }
        }
    }
}

mod live_offices;

#[tokio::test]
async fn conference_offices_discover_enrolled_local_sites_and_cascade_to_a_directory_only_member() {
    use crate::node::{ConferenceHost, ConferenceMode, ConferenceScope};
    with_site_services(false, None, true, false, async |[west, east], [w, e]| {
        let group = west.install_voice_group_for_test(&east, true);
        assert_eq!(west.conference_offices(group, None).await, vec![w.clone()]);
        assert_eq!(east.conference_offices(group, None).await, vec![e.clone()]);
        let (lock, _) = tokio::sync::watch::channel(());
        let scope = ConferenceScope {
            group,
            meeting: "conference".into(),
            stream: format!("{}.{}", west.user_id(), uuid::Uuid::new_v4()),
        };
        let root = west
            .open_conference(
                scope.clone(),
                ConferenceHost {
                    host: w,
                    listeners: vec![east.user_id()],
                    upstream: None,
                },
                lock.subscribe(),
            )
            .await
            .unwrap();
        let remote = &root.subscribers[&east.user_id()];
        let publisher = west
            .connect_conference(
                scope.clone(),
                &root.publisher,
                ConferenceMode::Publish,
                lock.subscribe(),
                |_, _, _| {},
            )
            .await
            .unwrap();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let connect = async |ticket: &str| {
            let tx = tx.clone();
            east.connect_conference(
                scope.clone(),
                ticket,
                ConferenceMode::Subscribe,
                lock.subscribe(),
                move |_, seq, bytes| {
                    let _ = tx.send((seq, bytes.to_vec()));
                },
            )
            .await
            .unwrap()
        };
        let direct = connect(remote).await;
        west.send_conference(&publisher, 1, b"cross site").unwrap();
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(2), rx.recv())
                .await
                .unwrap(),
            Some((1, b"cross site".to_vec()))
        );
        east.disconnect_conference(&direct);
        let branch = east
            .open_conference(
                scope.clone(),
                ConferenceHost {
                    host: e,
                    listeners: vec![east.user_id()],
                    upstream: Some(remote.clone()),
                },
                lock.subscribe(),
            )
            .await
            .unwrap();
        let _listener = connect(&branch.subscribers[&east.user_id()]).await;
        west.send_conference(&publisher, 2, b"cross site once")
            .unwrap();
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(2), rx.recv())
                .await
                .unwrap(),
            Some((2, b"cross site once".to_vec()))
        );
        west.set_post_office_permissions(false, true);
        assert!(west.send_conference(&publisher, 3, b"revoked").is_err());
        assert!(west.conference_offices(group, None).await.is_empty());
        east.set_post_office_permissions(true, false);
        let denied = east
            .connect_conference(
                scope.clone(),
                remote,
                ConferenceMode::Subscribe,
                lock.subscribe(),
                |_, _, _| {},
            )
            .await;
        assert!(denied.is_err());
    })
    .await;
}
