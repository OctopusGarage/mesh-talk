use super::*;
use crate::{discovery::Announce, identity::account::Account};
use tokio::net::TcpListener;

#[test]
fn phone_page_matches_federated_accounts_without_extending_an_origin_or_listing_strangers() {
    use mesh_talk_protocol::mailbox::browser::availability::availability_reference;
    let directory = FederationDirectory::new();
    let now = unix_now();
    let viewer = Account::generate();
    let first = Account::generate();
    let second = Account::generate();
    let pending = Account::generate();
    let announce = |account: &Account| {
        Announce::new_with_account(&DeviceIdentity::generate(), account, "directory", 47474)
    };
    let proof = |account, until| FederatedPresence {
        announce: announce(account),
        expires_at_secs: until,
    };
    directory.shared().lock().unwrap().import_federated(
        &[
            proof(&first, now + 6),
            proof(&first, now + 12),
            proof(&second, now + 10),
            proof(&Account::generate(), now + 14),
            proof(&pending, now - 1),
        ],
        now,
    );
    let owner = hex::encode(viewer.public().ed25519_pub);
    let tags = [&first, &second, &pending]
        .into_iter()
        .map(|a| availability_reference(&owner, &a.account_id(), now + 600))
        .collect();
    let lookup = directory.participant_page(&owner, now + 600, &tags);
    assert_eq!(lookup.len(), 2);
    let self_only = HashSet::from([availability_reference(
        &owner,
        &viewer.account_id(),
        now + 600,
    )]);
    assert!(
        directory
            .participant_page(&owner, now + 600, &self_only)
            .is_empty()
    );
    let (_, page) = directory.register_phone_page(
        announce(&viewer),
        now + 13,
        "",
        None,
        Some((now + 600, &tags)),
    );
    let by_account: HashMap<_, _> = page
        .into_iter()
        .map(|p| (p.announce.account_id().unwrap(), p.expires_at_secs))
        .collect();
    assert_eq!(
        by_account,
        HashMap::from([
            (first.account_id(), now + 12),
            (second.account_id(), now + 10)
        ])
    );
    for (account, end) in [
        (&viewer, now - 1),
        (&viewer, now + 610),
        (&pending, now + 600),
    ] {
        assert!(
            directory
                .register_phone_page(announce(account), now + 13, "", None, Some((end, &tags)))
                .1
                .is_empty()
        );
    }
}

#[test]
fn bounded_federation_exports_reuse_the_mailbox_page() {
    use crate::eventlog::EventKind;
    let dir = tempfile::tempdir().unwrap();
    let mut office = PostOffice::open(
        &dir.path().join("relay.log"),
        "pw",
        DeviceIdentity::generate(),
    )
    .unwrap();
    let author = DeviceIdentity::generate();
    let conversation = ConversationId::new([1; 32]);
    let mut expected = Vec::new();
    for seq in 1..=16 {
        let event = Event::new(
            &author,
            conversation,
            seq,
            vec![],
            seq,
            0,
            EventKind::Message,
            vec![7; 32 * 1024],
        );
        expected.push(event.id);
        office.accept(event).unwrap();
    }
    let store = Arc::new(Mutex::new(office));
    let session = FederationStore::new(&store, vec![]);
    let have = HashSet::from([expected.remove(0)]);
    for max_frames in [0, 1, 2, 4] {
        let page = session
            .events_excluding_bounded(&conversation, &have, MAX_PLAINTEXT, max_frames)
            .unwrap();
        assert_eq!(
            page.iter().map(|event| event.id).collect::<Vec<_>>(),
            expected[..max_frames]
        );
    }
    assert_eq!(
        store
            .lock()
            .unwrap()
            .log
            .sync_metadata_observations(&conversation)
            .1,
        0,
        "federation pages must not export every retained ciphertext first"
    );
}

#[tokio::test]
async fn idle_federation_probes_reuse_metadata_over_loopback() {
    use crate::eventlog::{EventKind, store::EventLog};
    use crate::node::session::{Served, request_round, serve_one};
    use crate::postoffice::opaque::RelayMailbox;
    use tokio::net::TcpStream;

    tokio::time::timeout(Duration::from_secs(5), async {
        let dir = tempfile::tempdir().unwrap();
        let identity = DeviceIdentity::generate();
        let sender = DeviceIdentity::generate();
        let recipient = DeviceIdentity::generate();
        let mailbox = RelayMailbox::federated(&sender, &recipient.public()).unwrap();
        let event = mailbox
            .wrap(&Event::new(
                &sender,
                ConversationId::new([1; 32]),
                1,
                vec![],
                1,
                0,
                EventKind::Message,
                vec![7; 32 * 1024],
            ))
            .unwrap();
        let expected = (crate::eventlog::sync::fingerprint(vec![event.id]), 1);
        let (ed, x) = identity.secret_bytes();
        let store = Arc::new(Mutex::new(
            PostOffice::open(
                &dir.path().join("relay.log"),
                "pw",
                DeviceIdentity::from_secret_bytes(ed, x),
            )
            .unwrap(),
        ));
        store.lock().unwrap().accept(event.clone()).unwrap();
        let mut log = EventLog::default();
        log.append(event).unwrap();
        let requester = Mutex::new(log);
        let session = Mutex::new(FederationStore::new(&store, vec![]));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let public = identity.public();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut channel = SecureChannel::accept(stream, &identity).await.unwrap();
            let mut probes = 0;
            while let Served::Handled(_) = serve_one(&mut channel, &session).await.unwrap() {
                probes += 1;
            }
            probes
        });
        let stream = TcpStream::connect(address).await.unwrap();
        let mut channel = SecureChannel::connect(stream, &sender, Some(&public))
            .await
            .unwrap();
        for _ in 0..8 {
            let report = request_round(&mut channel, &requester, mailbox.id())
                .await
                .unwrap();
            assert_eq!(report.applied, 0);
        }
        drop(channel);
        assert_eq!(
            server.await.unwrap(),
            8,
            "idle sessions send only fingerprint probes"
        );
        assert_eq!(
            store
                .lock()
                .unwrap()
                .log
                .sync_metadata_observations(&mailbox.id()),
            (Some(expected), 0),
            "federation must reuse mailbox metadata without exporting ciphertext",
        );
    })
    .await
    .expect("idle federation probes must complete");
}

#[tokio::test]
async fn signed_origin_negotiation_preserves_deployed_v3_presence_layout() {
    let office = DeviceIdentity::generate();
    let user = DeviceIdentity::generate();
    let viewer = DeviceIdentity::generate();
    let proof = Announce::new_with_account(&user, &Account::generate(), "Duncan", 47474);
    let mut directory = BridgeDirectory::default();
    directory.set_office_name("Windows 10 office");
    directory
        .register(&user.public(), Some(&proof), true, Instant::now())
        .unwrap();
    let request = crate::node::bridge_directory::origin_request(&user, &office.public(), true);
    assert!(directory.apply_origin_request(&request, &user.public(), Some(&office), unix_now()));
    let directory = Arc::new(Mutex::new(directory));
    let (client, server) = tokio::io::duplex(MAX_PLAINTEXT * 2);
    let expected = office.public();
    let (client, server) = tokio::join!(
        SecureChannel::connect(client, &viewer, Some(&expected)),
        SecureChannel::accept(server, &office)
    );
    let mut client = client.unwrap();
    let mut server = server.unwrap();
    for request in [REQUEST_V3, REQUEST_V4] {
        send_presence_pages(
            &mut server,
            Some(&directory),
            presence_limit(request),
            true,
            request == REQUEST_V4,
        )
        .await
        .unwrap();
        let bytes = client.recv().await.unwrap();
        if request == REQUEST_V3 {
            let body = bytes.strip_prefix(ROUTED_PRESENCE_FRAME).unwrap();
            let entries: Vec<FederatedPresenceSource> = bincode::DefaultOptions::new()
                .with_fixint_encoding()
                .reject_trailing_bytes()
                .deserialize(&body[1..])
                .unwrap();
            assert_eq!(entries[0].presence.announce.user_id, user.user_id());
            assert_eq!(entries[0].origin_hops, Some(0));
        } else {
            let (entries, last) = decode_origin_page(&bytes).unwrap();
            assert!(last);
            assert_eq!(entries[0].origin_hops, Some(0));
            assert_eq!(
                entries[0]
                    .origin
                    .as_ref()
                    .unwrap()
                    .current_for(&user.public(), unix_now())
                    .unwrap()
                    .office_name(),
                "Windows 10 office"
            );
        }
    }
}

#[test]
fn forwarding_a_verified_origin_rechecks_lease_without_repeating_signatures() {
    use crate::node::discovery_origin::{
        ORIGIN_SIGNATURE_CHECKS, OriginConsent, RegistrationOrigin,
    };
    let user = DeviceIdentity::generate();
    let office = DeviceIdentity::generate();
    let now = unix_now();
    let consent = OriginConsent::new(&user, &office.public(), now + 10);
    let origin = RegistrationOrigin::new(&office, "Office", consent).unwrap();
    let entry = FederatedPresenceWithOrigin {
        presence: FederatedPresence {
            announce: Announce::new_with_account(&user, &Account::generate(), "Peer", 47474),
            expires_at_secs: now + 12,
        },
        origin: Some(origin.clone()),
        origin_hops: Some(0),
    };
    let frame = encode_origin_page(&[entry], true).unwrap();
    let before = ORIGIN_SIGNATURE_CHECKS.get();
    let (entries, _) = decode_origin_page(&frame).unwrap();
    assert_eq!(ORIGIN_SIGNATURE_CHECKS.get() - before, 2);
    let mut directory = BridgeDirectory::default();
    directory.import_verified_origins(&entries, now);
    let observed = Instant::now();
    for _ in 0..8 {
        let exported = directory.export_with_origins(observed, now + 9);
        assert_eq!(exported[0].origin.as_ref(), Some(&origin));
    }
    assert!(
        directory.export_with_origins(observed, now + 10)[0]
            .origin
            .is_none()
    );
    assert_eq!(ORIGIN_SIGNATURE_CHECKS.get() - before, 2);
}

#[test]
fn expired_optional_origin_does_not_discard_federated_presence() {
    let user = DeviceIdentity::generate();
    let office = DeviceIdentity::generate();
    let now = unix_now();
    let consent =
        crate::node::discovery_origin::OriginConsent::new(&user, &office.public(), now - 1);
    let origin = crate::node::discovery_origin::RegistrationOrigin::new(
        &office,
        "Windows 10 office",
        consent,
    )
    .unwrap();
    let proof = Announce::new_with_account(&user, &Account::generate(), "Duncan", 47474);
    let entries = vec![FederatedPresenceWithOrigin {
        presence: FederatedPresence {
            announce: proof,
            expires_at_secs: now + 10,
        },
        origin: Some(origin),
        origin_hops: Some(0),
    }];
    let (decoded, last) = decode_origin_page(&encode_origin_page(&entries, true).unwrap()).unwrap();
    assert!(last);
    assert_eq!(decoded.len(), 1);
    assert!(decoded[0].origin.is_none());
}

#[tokio::test]
async fn federation_inventory_write_releases_a_backpressured_peer() {
    let a = DeviceIdentity::generate();
    let b = DeviceIdentity::generate();
    let (client, server) = tokio::io::duplex(64);
    let expected = b.public();
    let (outgoing, incoming) = tokio::join!(
        SecureChannel::connect(client, &a, Some(&expected)),
        SecureChannel::accept(server, &b),
    );
    let mut outgoing = outgoing.unwrap();
    let _incoming = incoming.unwrap(); // authenticated peer stops reading
    let page = FederatedMailbox {
        id: ConversationId::new([3; 32]),
        digest: [1; 32],
        first_seen_secs: unix_now(),
    };
    tokio::time::pause();
    let task = tokio::spawn(async move { send_inventory_pages(&mut outgoing, &[page]).await });
    tokio::task::yield_now().await;
    tokio::time::advance(Duration::from_secs(31)).await;
    let result = tokio::time::timeout(Duration::from_secs(1), task).await;
    assert!(
        result.is_ok(),
        "authenticated backpressure must have a write deadline"
    );
    assert!(result.unwrap().unwrap().is_err());
}

#[tokio::test]
async fn failed_noise_handshake_does_not_repeat_as_legacy_federation() {
    let temp = tempfile::tempdir().unwrap();
    let local = Arc::new(Mutex::new(
        PostOffice::open(&temp.path().join("relay"), "pw", DeviceIdentity::generate()).unwrap(),
    ));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let seen = count.clone();
    let server = tokio::spawn(async move {
        loop {
            let (stream, _) = listener.accept().await.unwrap();
            seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            drop(stream);
        }
    });
    assert!(
        sync_with_relay(
            addr,
            &DeviceIdentity::generate(),
            &DeviceIdentity::generate().public(),
            &local
        )
        .await
        .is_err()
    );
    assert_eq!(count.load(std::sync::atomic::Ordering::SeqCst), 1);
    server.abort();
}

#[tokio::test]
async fn complete_federation_exchange_has_one_deadline() {
    let temp = tempfile::tempdir().unwrap();
    let local = Arc::new(Mutex::new(
        PostOffice::open(&temp.path().join("relay"), "pw", DeviceIdentity::generate()).unwrap(),
    ));
    let identity = DeviceIdentity::generate();
    let remote = DeviceIdentity::generate();
    let expected = remote.public();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (accepted, ready) = tokio::sync::oneshot::channel();
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut channel = SecureChannel::accept(stream, &remote).await.unwrap();
        assert_eq!(channel.recv().await.unwrap(), REQUEST_V4);
        accepted.send(()).unwrap();
        std::future::pending::<()>().await;
    });
    let task =
        tokio::spawn(async move { sync_with_relay(addr, &identity, &expected, &local).await });
    ready.await.unwrap();
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(31)).await;
    let result = tokio::time::timeout(Duration::from_secs(1), task).await;
    server.abort();
    assert!(
        result.is_ok(),
        "transport and compatibility phases must share one deadline"
    );
    assert!(result.unwrap().unwrap().is_err());
}

#[test]
fn dropping_sessions_with_unknown_inventory_never_persists_hints() {
    use crate::postoffice::opaque::RelayMailbox;

    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("relay.log");
    let store = Arc::new(Mutex::new(
        PostOffice::open(&path, "pw", DeviceIdentity::generate()).unwrap(),
    ));
    let before = std::fs::read(path.with_extension("retention")).unwrap();
    let sender = DeviceIdentity::generate();
    for _ in 0..16 {
        let recipient = DeviceIdentity::generate();
        let mailbox = RelayMailbox::federated(&sender, &recipient.public()).unwrap();
        let session = FederationStore::new(
            &store,
            vec![FederatedMailbox {
                id: mailbox.id(),
                digest: [0; 32],
                first_seen_secs: unix_now() - 60,
            }],
        );
        assert_eq!(session.arrivals.len(), 1);
        drop(session);
    }
    assert!(store.lock().unwrap().first_seen.is_empty());
    assert_eq!(
        std::fs::read(path.with_extension("retention")).unwrap(),
        before
    );
}

#[test]
fn session_arrivals_are_committed_only_with_valid_events_and_survive_restart() {
    use crate::eventlog::event::EventKind;
    use crate::postoffice::opaque::RelayMailbox;

    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("relay.log");
    let identity = DeviceIdentity::generate();
    let (ed, x) = identity.secret_bytes();
    let store = Arc::new(Mutex::new(PostOffice::open(&path, "pw", identity).unwrap()));
    store.lock().unwrap().require_opaque_envelopes();
    let before = std::fs::read(path.with_extension("retention")).unwrap();
    let sender = DeviceIdentity::generate();
    let recipient = DeviceIdentity::generate();
    let mailbox = RelayMailbox::federated(&sender, &recipient.public()).unwrap();
    let inner = Event::new(
        &sender,
        ConversationId::new([1; 32]),
        1,
        vec![],
        1,
        0,
        EventKind::Message,
        b"queued".to_vec(),
    );
    let event = mailbox.wrap(&inner).unwrap();
    let origin = unix_now() - 10 * 24 * 60 * 60;
    let inventory = vec![FederatedMailbox {
        id: mailbox.id(),
        digest: [0; 32],
        first_seen_secs: origin,
    }];
    store
        .lock()
        .unwrap()
        .adopt_federated_arrivals(&inventory, SystemTime::now())
        .unwrap();
    let mut session = FederationStore::new(&store, inventory);
    assert_eq!(
        std::fs::read(path.with_extension("retention")).unwrap(),
        before
    );
    let mut forged = event.clone();
    forged.sig[0] ^= 1;
    for _ in 0..8 {
        assert!(matches!(
            session.ingest(forged.clone()),
            Err(LogError::BadSignature)
        ));
    }
    assert_eq!(
        std::fs::read(path.with_extension("retention")).unwrap(),
        before
    );
    assert!(store.lock().unwrap().first_seen.is_empty());
    assert_eq!(
        session.ingest(event.clone()).unwrap(),
        AppendOutcome::Appended
    );
    let accepted = std::fs::read(path.with_extension("retention")).unwrap();
    assert_eq!(
        session.ingest(event.clone()).unwrap(),
        AppendOutcome::Duplicate
    );
    assert_eq!(
        std::fs::read(path.with_extension("retention")).unwrap(),
        accepted
    );
    drop(session);
    drop(store);
    let reopened = PostOffice::open(&path, "pw", DeviceIdentity::from_secret_bytes(ed, x)).unwrap();
    assert!(reopened.has(&event.id));
    assert_eq!(reopened.first_seen.get(&mailbox.id()), Some(&origin));
    let mut reopened = reopened;
    reopened
        .prune_expired_at(UNIX_EPOCH + Duration::from_secs(origin) + MAX_RELAY_AGE)
        .unwrap();
    assert!(!reopened.has(&event.id));
}

#[test]
fn session_origin_survives_concurrent_first_custody_and_duplicate_ingest() {
    use crate::eventlog::event::EventKind;
    use crate::postoffice::opaque::RelayMailbox;

    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("relay.log");
    let identity = DeviceIdentity::generate();
    let (ed, x) = identity.secret_bytes();
    let store = Arc::new(Mutex::new(PostOffice::open(&path, "pw", identity).unwrap()));
    let sender = DeviceIdentity::generate();
    let recipient = DeviceIdentity::generate();
    let mailbox = RelayMailbox::federated(&sender, &recipient.public()).unwrap();
    let inner = Event::new(
        &sender,
        ConversationId::new([1; 32]),
        1,
        vec![],
        1,
        0,
        EventKind::Message,
        b"concurrent custody".to_vec(),
    );
    let event = mailbox.wrap(&inner).unwrap();
    let origin = unix_now() - 10 * 24 * 60 * 60;
    let mut session = FederationStore::new(
        &store,
        vec![FederatedMailbox {
            id: mailbox.id(),
            digest: [0; 32],
            first_seen_secs: origin,
        }],
    );
    assert_eq!(
        store.lock().unwrap().ingest(event.clone()).unwrap(),
        AppendOutcome::Appended
    );
    assert!(store.lock().unwrap().first_seen[&mailbox.id()] > origin);
    assert_eq!(
        session.ingest(event.clone()).unwrap(),
        AppendOutcome::Duplicate
    );
    assert_eq!(store.lock().unwrap().first_seen[&mailbox.id()], origin);
    let accepted = std::fs::read(path.with_extension("retention")).unwrap();
    assert_eq!(
        session.ingest(event.clone()).unwrap(),
        AppendOutcome::Duplicate
    );
    assert_eq!(
        std::fs::read(path.with_extension("retention")).unwrap(),
        accepted
    );
    drop(session);
    drop(store);
    let mut reopened =
        PostOffice::open(&path, "pw", DeviceIdentity::from_secret_bytes(ed, x)).unwrap();
    assert_eq!(reopened.first_seen[&mailbox.id()], origin);
    reopened
        .prune_expired_at(UNIX_EPOCH + Duration::from_secs(origin) + MAX_RELAY_AGE)
        .unwrap();
    assert!(!reopened.has(&event.id));
}

#[test]
fn session_rejects_an_origin_that_expired_after_inventory() {
    use crate::eventlog::event::EventKind;
    use crate::postoffice::opaque::RelayMailbox;

    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("relay.log");
    let store = Arc::new(Mutex::new(
        PostOffice::open(&path, "pw", DeviceIdentity::generate()).unwrap(),
    ));
    let before = std::fs::read(path.with_extension("retention")).unwrap();
    let sender = DeviceIdentity::generate();
    let recipient = DeviceIdentity::generate();
    let mailbox = RelayMailbox::federated(&sender, &recipient.public()).unwrap();
    let inner = Event::new(
        &sender,
        ConversationId::new([1; 32]),
        1,
        vec![],
        1,
        0,
        EventKind::Message,
        b"expired".to_vec(),
    );
    let event = mailbox.wrap(&inner).unwrap();
    let mut session = FederationStore::new(
        &store,
        vec![FederatedMailbox {
            id: mailbox.id(),
            digest: [0; 32],
            first_seen_secs: unix_now() - MAX_RELAY_AGE.as_secs(),
        }],
    );
    assert!(session.ingest(event.clone()).is_err());
    assert!(!store.lock().unwrap().has(&event.id));
    assert_eq!(
        std::fs::read(path.with_extension("retention")).unwrap(),
        before
    );
}

#[tokio::test]
async fn legacy_peer_fallback_preserves_the_original_presence_bound() {
    let temp = tempfile::tempdir().unwrap();
    let a = DeviceIdentity::generate();
    let b = DeviceIdentity::generate();
    let expected = b.public();
    let (ae, ax) = a.secret_bytes();
    let (be, bx) = b.secret_bytes();
    let local = Arc::new(Mutex::new(
        PostOffice::open(
            &temp.path().join("a"),
            "pw",
            DeviceIdentity::from_secret_bytes(ae, ax),
        )
        .unwrap(),
    ));
    let remote = Arc::new(Mutex::new(
        PostOffice::open(&temp.path().join("b"), "pw", b).unwrap(),
    ));
    let source = FederationDirectory::new();
    let target = FederationDirectory::new();
    let account = Account::generate();
    for _ in 0..130 {
        let member = DeviceIdentity::generate();
        let proof = Announce::new_with_account(&member, &account, "member", 47475);
        source
            .0
            .lock()
            .unwrap()
            .register(&member.public(), Some(&proof), true, Instant::now())
            .unwrap();
    }
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let learned = target.clone();
    let server = tokio::spawn(async move {
        let identity = DeviceIdentity::from_secret_bytes(be, bx);
        let (stream, _) = listener.accept().await.unwrap();
        let mut newest = SecureChannel::accept(stream, &identity).await.unwrap();
        assert_eq!(newest.recv().await.unwrap(), REQUEST_V4);
        drop(newest);
        let (stream, _) = listener.accept().await.unwrap();
        let mut first = SecureChannel::accept(stream, &identity).await.unwrap();
        assert_eq!(first.recv().await.unwrap(), REQUEST_V3);
        drop(first);
        let (stream, _) = listener.accept().await.unwrap();
        let mut second = SecureChannel::accept(stream, &identity).await.unwrap();
        assert_eq!(second.recv().await.unwrap(), REQUEST_V2);
        drop(second); // Simulate a pre-v2 endpoint rejecting the new request.
        let (stream, _) = listener.accept().await.unwrap();
        let mut legacy = SecureChannel::accept(stream, &identity).await.unwrap();
        assert_eq!(legacy.recv().await.unwrap(), REQUEST);
        send_inventory(&mut legacy, &remote, Some(&target.0), REQUEST)
            .await
            .unwrap();
    });
    source
        .sync_with_relay(address, &a, &expected, &local)
        .await
        .unwrap();
    server.await.unwrap();
    assert_eq!(
        learned
            .0
            .lock()
            .unwrap()
            .export_federated(Instant::now(), unix_now())
            .len(),
        crate::node::bridge_directory::LEGACY_MAX_MEMBERS
    );
}

#[tokio::test]
async fn modern_federation_carries_presence_beyond_legacy_128() {
    let temp = tempfile::tempdir().unwrap();
    let a = DeviceIdentity::generate();
    let b = DeviceIdentity::generate();
    let (be, bx) = b.secret_bytes();
    let expected = b.public();
    let local = Arc::new(Mutex::new(
        PostOffice::open(
            &temp.path().join("a"),
            "pw",
            DeviceIdentity::from_secret_bytes(a.secret_bytes().0, a.secret_bytes().1),
        )
        .unwrap(),
    ));
    let remote = Arc::new(Mutex::new(
        PostOffice::open(&temp.path().join("b"), "pw", b).unwrap(),
    ));
    let source = FederationDirectory::new();
    let target = FederationDirectory::new();
    let account = Account::generate();
    for _ in 0..130 {
        let member = DeviceIdentity::generate();
        let proof = Announce::new_with_account(&member, &account, "member", 47475);
        source
            .0
            .lock()
            .unwrap()
            .register(&member.public(), Some(&proof), true, Instant::now())
            .unwrap();
    }
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(
        crate::node::postbox::run_federated_relay_accept_loop_with_directory(
            DeviceIdentity::from_secret_bytes(be, bx),
            listener,
            remote,
            Arc::new(HashSet::from([a.user_id()])),
            target.clone(),
        ),
    );
    let result = source.sync_with_relay(address, &a, &expected, &local).await;
    server.abort();
    result.expect("modern peers must negotiate a bounded presence snapshot above 128");
    let imported = *target.subscribe_changes().borrow();
    assert_eq!(
        target.sole_import_source(0, imported),
        Some(a.public()),
        "every imported page must be attributed to the authenticated sending relay"
    );
    assert_eq!(
        target
            .0
            .lock()
            .unwrap()
            .export_federated(Instant::now(), unix_now())
            .len(),
        130
    );
}

#[test]
fn public_announcement_exchange_preserves_expiry_and_rejects_unverified_pages() {
    let source = FederationDirectory::new();
    let destination = FederationDirectory::new();
    let now = unix_now();
    let proof = FederatedPresence {
        announce: Announce::new_with_account(
            &DeviceIdentity::generate(),
            &Account::generate(),
            "test",
            443,
        ),
        expires_at_secs: now + 12,
    };
    assert!(source.merge_public_announcements(std::slice::from_ref(&proof)));
    assert!(destination.merge_public_announcements(&source.public_announcements()));
    assert!(source.merge_public_announcements(&destination.public_announcements()));
    let mut older = proof.clone();
    older.expires_at_secs -= 4;
    assert!(source.merge_public_announcements(&[older]));
    let live = source.public_announcements();
    assert_eq!(live.len(), 1);
    assert_eq!(live[0].expires_at_secs, proof.expires_at_secs);
    let empty = FederationDirectory::new();
    let mut tampered = proof.clone();
    tampered.announce.name.push('!');
    assert!(!empty.merge_public_announcements(&[proof.clone(), tampered]));
    assert!(!empty.merge_public_announcements(&vec![proof.clone(); 33]));
    let mut long = proof.clone();
    long.expires_at_secs += 80;
    assert!(!empty.merge_public_announcements(&[long]));
    let mut expired = proof;
    expired.expires_at_secs = now - 1;
    assert!(empty.merge_public_announcements(&[expired]));
    assert!(empty.public_announcements().is_empty());
}
