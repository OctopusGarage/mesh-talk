use super::*;
use crate::identity::account::Account;
use crate::identity::device::DeviceIdentity;

#[tokio::test]
async fn negotiated_directory_releases_after_round_limit_and_serves_one_shot_at_capacity() {
    use crate::transport::SecureChannel;
    let directory = Arc::new(Mutex::new(BridgeDirectory::default()));
    let slots = directory.lock().unwrap().reuse_slots.clone();
    let user = DeviceIdentity::generate();
    let office = DeviceIdentity::generate();
    let proof = Announce::new_with_account(&user, &Account::generate(), "participant", 47474);
    for saturated in [false, true] {
        let held = saturated.then(|| {
            slots
                .clone()
                .try_acquire_many_owned(MAX_REUSABLE_SESSIONS as u32)
                .unwrap()
        });
        let (client, server) = tokio::io::duplex(65536);
        let office_key = office.public();
        let (client, server) = tokio::join!(
            SecureChannel::connect_with_presence(client, &user, Some(&office_key), Some(&proof)),
            SecureChannel::accept(server, &office)
        );
        let mut client = client.unwrap();
        let mut server = server.unwrap();
        let request = registration_request(REQUEST_V7, &user, &office_key, false);
        let serving = async {
            let first = server.recv().await.unwrap();
            serve(&mut server, &directory, &first, Some(&office))
                .await
                .unwrap();
            drop(server);
        };
        let querying = async {
            let rounds = if saturated { 1 } else { MAX_SESSION_ROUNDS };
            for round in 1..=rounds {
                client.send(&request).await.unwrap();
                let mut snapshot = DirectoryResponse::new(office_key.clone());
                assert!(matches!(
                    snapshot.add_page(&client.recv().await.unwrap()),
                    Some(DirectoryProgress::Complete(_))
                ));
                assert_eq!(snapshot.negotiated_reuse(), round < rounds);
            }
            assert!(client.recv().await.is_err());
        };
        tokio::join!(serving, querying);
        drop(held);
        assert_eq!(slots.available_permits(), MAX_REUSABLE_SESSIONS);
    }
}

#[tokio::test]
async fn rejected_directory_registration_preserves_presence_origin_and_generation() {
    use crate::transport::SecureChannel;
    let directory = Arc::new(Mutex::new(BridgeDirectory::default()));
    directory.lock().unwrap().set_office_name("Office");
    let user = DeviceIdentity::generate();
    let office = DeviceIdentity::generate();
    let office_key = office.public();
    let proof = Announce::new_with_account(&user, &Account::generate(), "participant", 47474);
    let malformed = [REQUEST_V6, &[0, 0]].concat();
    let wrong_user = origin_request(&DeviceIdentity::generate(), &office_key, true);
    let mut previous_seen = None;
    let mut previous_origin = None;
    for (round, request) in [
        malformed.clone(),
        origin_request(&user, &office_key, true),
        malformed,
        wrong_user,
        origin_request(&user, &office_key, false),
    ]
    .into_iter()
    .enumerate()
    {
        let (outgoing, incoming) = tokio::io::duplex(MAX_PLAINTEXT * 2);
        let (client, server) = tokio::join!(
            SecureChannel::connect_with_presence(outgoing, &user, Some(&office_key), Some(&proof)),
            SecureChannel::accept(incoming, &office)
        );
        let mut client = client.unwrap();
        let mut server = server.unwrap();
        client.send(&request).await.unwrap();
        let first = server.recv().await.unwrap();
        serve(&mut server, &directory, &first, Some(&office))
            .await
            .unwrap();
        drop(server);
        let accepted = round == 1 || round == 4;
        assert_eq!(client.recv().await.is_ok(), accepted);
        let directory = directory.lock().unwrap();
        let seen = directory.members.get(&proof.user_id).map(|member| member.1);
        let origin = directory.origins.get(&proof.user_id).cloned();
        assert_eq!(*directory.changes.borrow(), [0, 1, 1, 1, 2][round]);
        if accepted {
            assert!(seen.is_some());
            assert_eq!(origin.is_some(), round == 1);
        } else {
            assert_eq!(seen, previous_seen);
            assert_eq!(origin, previous_origin);
        }
        previous_seen = seen;
        previous_origin = origin;
    }
}

#[tokio::test]
async fn encrypted_directory_keeps_valid_presence_when_optional_origin_expires() {
    let user = DeviceIdentity::generate();
    let office = DeviceIdentity::generate();
    let viewer = DeviceIdentity::generate();
    let now = unix_seconds_now();
    let consent = OriginConsent::new(&user, &office.public(), now - 1);
    let origin = RegistrationOrigin::new(&office, "Windows 10 office", consent).unwrap();
    let proof = Announce::new_with_account(&user, &Account::generate(), "Duncan", 47474);
    let entries = vec![FederatedPresenceWithOrigin {
        presence: FederatedPresence {
            announce: proof.clone(),
            expires_at_secs: now + 10,
        },
        origin: Some(origin),
        origin_hops: None,
    }];
    let mut frame = RESPONSE_V6.to_vec();
    frame.push(1);
    frame.extend(bincode::serialize(&(entries, None::<GatewayRoute>)).unwrap());
    let (outgoing, incoming) = tokio::io::duplex(MAX_PLAINTEXT * 2);
    let office_public = office.public();
    let (client, server) = tokio::join!(
        crate::transport::SecureChannel::connect(outgoing, &viewer, Some(&office_public)),
        crate::transport::SecureChannel::accept(incoming, &office)
    );
    let mut client = client.unwrap();
    let mut server = server.unwrap();
    let (sent, bytes) = tokio::join!(server.send(&frame), client.recv());
    sent.unwrap();
    let mut response = DirectoryResponse::new(office_public);
    assert!(response.add_page(&bytes.unwrap()).is_some());
    assert!(response.expiries[&proof.user_id].origin.is_none());
}

#[test]
fn changed_participant_key_replaces_ineligible_origin_even_with_shorter_expiry() {
    let office = DeviceIdentity::generate();
    let original = DeviceIdentity::generate();
    let (signing, _) = original.secret_bytes();
    let changed = DeviceIdentity::from_secret_bytes(signing, [7; 32]);
    let account = Account::generate();
    let now = Instant::now();
    let unix = unix_seconds_now();
    let old_proof = Announce::new_with_account(&original, &account, "Duncan", 47474);
    let new_proof = Announce::new_with_account(&changed, &account, "Duncan", 47474);
    let old_origin = RegistrationOrigin::new(
        &office,
        "Windows 10 office",
        OriginConsent::new(&original, &office.public(), unix + 14),
    )
    .unwrap();
    let new_origin = RegistrationOrigin::new(
        &office,
        "Windows 10 office",
        OriginConsent::new(&changed, &office.public(), unix + 10),
    )
    .unwrap();
    let mut target = BridgeDirectory::default();
    target
        .register(&original.public(), Some(&old_proof), true, now)
        .unwrap();
    target.import_with_origins(
        &[FederatedPresenceWithOrigin {
            presence: FederatedPresence {
                announce: old_proof,
                expires_at_secs: unix + 15,
            },
            origin: Some(old_origin),
            origin_hops: None,
        }],
        unix,
    );
    target
        .register(&changed.public(), Some(&new_proof), true, now)
        .unwrap();
    target.import_with_origins(
        &[FederatedPresenceWithOrigin {
            presence: FederatedPresence {
                announce: new_proof,
                expires_at_secs: unix + 15,
            },
            origin: Some(new_origin),
            origin_hops: None,
        }],
        unix,
    );
    assert!(
        target.export_with_origins(now, unix)[0]
            .origin
            .as_ref()
            .unwrap()
            .valid_for(&changed.public(), unix)
    );
}

#[test]
fn foreign_origin_survives_local_registration_and_unsigned_omission() {
    let now = Instant::now();
    let unix = unix_seconds_now();
    let user = DeviceIdentity::generate();
    let office = DeviceIdentity::generate();
    let forwarder = DeviceIdentity::generate();
    let proof = Announce::new_with_account(&user, &Account::generate(), "Duncan", 47474);
    let mut source = BridgeDirectory::default();
    source.set_office_name("Windows 10 office");
    source
        .register(&user.public(), Some(&proof), true, now)
        .unwrap();
    source.apply_origin_request(
        &origin_request_at(&user, &office.public(), true, unix),
        &user.public(),
        Some(&office),
        unix,
    );
    let exported = source.export_with_origins(now, unix);
    let mut target = BridgeDirectory::default();
    target.set_office_name("Mac office");
    target
        .register(&user.public(), Some(&proof), true, now)
        .unwrap();
    target.apply_origin_request(
        &origin_request(&user, &forwarder.public(), false),
        &user.public(),
        Some(&forwarder),
        unix,
    );
    target.import_with_origins(&exported, unix);
    assert_eq!(
        target.export_with_origins(now, unix)[0]
            .origin
            .as_ref()
            .unwrap()
            .office_user_id(),
        office.user_id()
    );
    target
        .register(&user.public(), Some(&proof), true, now)
        .unwrap();
    target.apply_origin_request(
        &origin_request(&user, &forwarder.public(), false),
        &user.public(),
        Some(&forwarder),
        unix,
    );
    let omission = vec![FederatedPresenceWithOrigin {
        presence: exported[0].presence.clone(),
        origin: None,
        origin_hops: None,
    }];
    target.import_with_origins(&omission, unix);
    assert_eq!(
        target.export_with_origins(now, unix)[0]
            .origin
            .as_ref()
            .unwrap()
            .office_user_id(),
        office.user_id()
    );
}

#[test]
fn origin_fixture_uses_one_clock_across_a_second_boundary() {
    let user = DeviceIdentity::generate();
    let office = DeviceIdentity::generate();
    let proof = Announce::new_with_account(&user, &Account::generate(), "Duncan", 47474);
    let mut directory = BridgeDirectory::default();
    directory.set_office_name("Fixture office");
    let now = Instant::now();
    directory
        .register(&user.public(), Some(&proof), true, now)
        .unwrap();
    // Crypto/request construction may cross a second after an earlier test
    // sample. A receiver cannot accept a lease outside its strict 15s bound.
    let before_construction = 100;
    let request_time = before_construction + 1;
    let request = origin_request_at(&user, &office.public(), true, request_time);
    assert!(!directory.apply_origin_request(
        &request,
        &user.public(),
        Some(&office),
        before_construction
    ));
    assert!(
        directory.export_with_origins(now, before_construction)[0]
            .origin
            .is_none()
    );
    assert!(directory.apply_origin_request(&request, &user.public(), Some(&office), request_time));
    let exported = directory.export_with_origins(now, request_time);
    let origin = exported[0].origin.as_ref().unwrap();
    assert_eq!(origin.expires_at_secs(), request_time + ORIGIN_LEASE_SECS);
    assert!(origin.valid_for(&user.public(), request_time));
    assert!(!origin.valid_for(&user.public(), request_time + ORIGIN_LEASE_SECS));
}

#[test]
fn origin_survives_forwarding_and_opt_out_removes_the_local_binding() {
    let now = Instant::now();
    let unix = unix_seconds_now();
    let user = DeviceIdentity::generate();
    let office = DeviceIdentity::generate();
    let proof = Announce::new_with_account(&user, &Account::generate(), "Duncan", 47474);
    let mut directory = BridgeDirectory::default();
    directory.set_office_name("Windows 10 office");
    let request = origin_request_at(&user, &office.public(), true, unix);
    directory
        .register(&user.public(), Some(&proof), true, now)
        .unwrap();
    assert!(directory.apply_origin_request(&request, &user.public(), Some(&office), unix));
    let exported = directory.export_with_origins(now, unix);
    let origin = exported[0].origin.as_ref().unwrap();
    assert_eq!(origin.office_name(), "Windows 10 office");
    assert!(origin.valid_for(&user.public(), unix));
    let deadline = origin.expires_at_secs();
    let mut forwarding = BridgeDirectory::default();
    forwarding.import_with_origins(&exported, unix);
    let mut next = BridgeDirectory::default();
    next.import_with_origins(&forwarding.export_with_origins(now, unix), unix);
    assert_eq!(
        next.export_with_origins(now, unix)[0]
            .origin
            .as_ref()
            .unwrap()
            .expires_at_secs(),
        deadline
    );
    directory
        .register(&user.public(), Some(&proof), true, now)
        .unwrap();
    assert!(directory.apply_origin_request(
        &origin_request(&user, &office.public(), false),
        &user.public(),
        Some(&office),
        unix
    ));
    assert!(directory.export_with_origins(now, unix)[0].origin.is_none());
    directory.import_with_origins(&exported, unix);
    assert!(
        directory.export_with_origins(now, unix)[0].origin.is_none(),
        "a federation loop cannot resurrect this office's withdrawn proof"
    );
    assert!(
        next.export_with_origins(now, deadline)
            .iter()
            .all(|entry| entry.origin.is_none())
    );
}

#[test]
fn legacy_queries_cannot_receive_optional_origin_metadata() {
    let user = DeviceIdentity::generate();
    let office = DeviceIdentity::generate();
    let viewer = DeviceIdentity::generate();
    let proof = Announce::new_with_account(&user, &Account::generate(), "Duncan", 47474);
    let viewer_proof = Announce::new_with_account(&viewer, &Account::generate(), "Viewer", 47475);
    let mut directory = BridgeDirectory::default();
    directory.set_office_name("Windows 10 office");
    directory
        .register(&user.public(), Some(&proof), true, Instant::now())
        .unwrap();
    directory.apply_origin_request(
        &origin_request(&user, &office.public(), true),
        &user.public(),
        Some(&office),
        unix_seconds_now(),
    );
    let peers = directory
        .register(&viewer.public(), Some(&viewer_proof), true, Instant::now())
        .unwrap();
    for request in [
        freshness_request().to_vec(),
        provenance_request().to_vec(),
        origin_request(&viewer, &office.public(), false),
    ] {
        let pages = directory.encode_snapshot(&request, &peers).unwrap();
        let mut response = DirectoryResponse::new(office.public());
        for page in pages {
            assert!(response.add_page(&page).is_some());
        }
        assert_eq!(
            response.expiries[&proof.user_id].origin.is_some(),
            request.starts_with(REQUEST_V6)
        );
        assert_eq!(
            response.expiries[&proof.user_id].origin_hops,
            if request == freshness_request() {
                None
            } else {
                Some(0)
            }
        );
        if request == provenance_request() {
            let pages = directory.encode_snapshot(&request, &peers).unwrap();
            let body = pages[0].strip_prefix(RESPONSE_V5).unwrap();
            let (entries, _): (Vec<FederatedPresenceSource>, Option<GatewayRoute>) =
                bincode::deserialize(&body[1..]).unwrap();
            assert!(
                entries
                    .iter()
                    .any(|entry| entry.presence.announce.user_id == proof.user_id
                        && entry.origin_hops == Some(0))
            );
        }
    }
}

#[test]
fn provenance_pages_reject_invalid_distances_and_mixed_versions() {
    let device = DeviceIdentity::generate();
    let proof = Announce::new_with_account(&device, &Account::generate(), "Stella", 1);
    let mut entry = FederatedPresenceSource {
        presence: FederatedPresence {
            announce: proof,
            expires_at_secs: unix_seconds_now() + 15,
        },
        origin_hops: Some(MAX_ORIGIN_HOPS + 1),
    };
    let frame = |entry: &FederatedPresenceSource, last| {
        let mut frame = Vec::from(RESPONSE_V5);
        frame.push(u8::from(last));
        frame.extend(
            bincode::serialize(&(vec![entry.clone()], Option::<GatewayRoute>::None)).unwrap(),
        );
        frame
    };
    let mut response = DirectoryResponse::new(device.public());
    assert!(response.add_page(&frame(&entry, true)).is_none());
    entry.origin_hops = Some(0);
    let mut response = DirectoryResponse::new(device.public());
    assert!(response.add_page(&frame(&entry, false)).is_some());
    let mut legacy = Vec::from(RESPONSE_V4);
    legacy.push(1);
    legacy
        .extend(bincode::serialize(&(vec![entry.presence], Option::<GatewayRoute>::None)).unwrap());
    assert!(response.add_page(&legacy).is_none());
}

#[test]
fn versioned_directory_preserves_distance_and_legacy_is_unknown() {
    let account = Account::generate();
    let device = DeviceIdentity::generate();
    let querying = DeviceIdentity::generate();
    let proof = Announce::new_with_account(&device, &account, "Stella", 47475);
    let query = Announce::new_with_account(&querying, &account, "Query", 47475);
    let mut directory = BridgeDirectory::default();
    directory
        .register(&device.public(), Some(&proof), true, Instant::now())
        .unwrap();
    let proofs = directory
        .register(&querying.public(), Some(&query), true, Instant::now())
        .unwrap();
    for request in [provenance_request(), freshness_request()] {
        let mut response = DirectoryResponse::new(DeviceIdentity::generate().public());
        for page in directory.encode_snapshot(request, &proofs).unwrap() {
            response.add_page(&page).unwrap();
        }
        let metadata = response.expiries.get(&proof.user_id).unwrap();
        assert_eq!(
            metadata.origin_hops,
            if request == provenance_request() {
                Some(0)
            } else {
                None
            }
        );
    }
    let mut legacy = BridgeDirectory::default();
    legacy.import_federated(
        &directory.export_federated(Instant::now(), unix_seconds_now()),
        unix_seconds_now(),
    );
    assert!(
        legacy
            .export_presence_sources(Instant::now(), unix_seconds_now())
            .iter()
            .all(|p| p.origin_hops.is_none())
    );
}

#[test]
fn origin_distance_survives_forwarding_without_extending_presence() {
    let account = crate::identity::account::Account::generate();
    let device = crate::identity::device::DeviceIdentity::generate();
    let proof = Announce::new_with_account(&device, &account, "Stella", 47475);
    let now = Instant::now();
    let unix = unix_seconds_now();
    let mut origin = BridgeDirectory::default();
    origin
        .register(&device.public(), Some(&proof), true, now)
        .unwrap();
    let original = origin.export_presence_sources(now, unix);
    assert_eq!(original[0].origin_hops, Some(0));
    let mut middle = BridgeDirectory::default();
    middle.import_presence_sources(&original, unix);
    let forwarded = middle.export_presence_sources(now, unix);
    assert_eq!(forwarded[0].origin_hops, Some(1));
    assert_eq!(
        forwarded[0].presence.expires_at_secs,
        original[0].presence.expires_at_secs
    );
    let mut last = BridgeDirectory::default();
    last.import_presence_sources(&forwarded, unix);
    assert_eq!(
        last.export_presence_sources(now, unix)[0].origin_hops,
        Some(2)
    );
    last.import_presence_sources(&original, unix);
    assert_eq!(
        last.export_presence_sources(now, unix)[0].origin_hops,
        Some(1)
    );
    assert!(
        last.export_presence_sources(now + TTL, unix + TTL.as_secs())
            .is_empty()
    );
}

#[test]
fn only_contiguous_imports_from_one_peer_can_skip_echo() {
    let mut directory = BridgeDirectory::default();
    let first = DeviceIdentity::generate().public();
    let second = DeviceIdentity::generate().public();
    let member = DeviceIdentity::generate();
    let local = DeviceIdentity::generate();
    let account = Account::generate();
    let now = unix_seconds_now();
    let mut entry = FederatedPresence {
        announce: Announce::new_with_account(&member, &account, "member", 47475),
        expires_at_secs: now + 10,
    };
    for peer in [&first, &first, &second] {
        directory.import_from(peer, |d| {
            d.import_federated(std::slice::from_ref(&entry), now)
        });
        entry.expires_at_secs += 1;
        if peer == &first {
            assert_eq!(
                directory.sole_import_source(0, *directory.changes.borrow()),
                Some(first.clone())
            );
        }
    }
    assert_eq!(directory.sole_import_source(0, 3), None);
    assert_eq!(directory.sole_import_source(2, 3), Some(second.clone()));
    let announcement = Announce::new_with_account(&local, &account, "local", 47476);
    directory
        .register(&local.public(), Some(&announcement), true, Instant::now())
        .unwrap();
    directory.import_from(&second, |d| {
        d.import_federated(std::slice::from_ref(&entry), now)
    });
    assert_eq!(*directory.changes.borrow(), 5);
    assert_eq!(
        directory.sole_import_source(3, 5),
        None,
        "a coalesced local registration must reach both relays"
    );
    assert_eq!(directory.sole_import_source(4, 5), Some(second));
}

#[test]
fn federated_duplicate_presence_is_quiet_but_newer_origin_wakes_subscribers() {
    let mut directory = BridgeDirectory::default();
    let mut first = directory.subscribe_changes();
    let second = directory.subscribe_changes();
    let now = unix_seconds_now();
    let proof = Announce::new_with_account(
        &DeviceIdentity::generate(),
        &Account::generate(),
        "member",
        47475,
    );
    let mut entry = FederatedPresence {
        announce: proof,
        expires_at_secs: now + 10,
    };
    directory.import_federated(&[entry.clone()], now);
    assert!(first.has_changed().unwrap());
    assert!(second.has_changed().unwrap());
    first.borrow_and_update();
    directory.import_federated(&[entry.clone()], now);
    assert!(
        !first.has_changed().unwrap(),
        "equal forwarded leases must not cause federation wake loops"
    );
    entry.expires_at_secs += 1;
    directory.import_federated(&[entry], now);
    assert!(first.has_changed().unwrap());
}

#[test]
fn directory_freshness_rejects_expired_and_out_of_budget_origin_lifetimes() {
    let now = unix_seconds_now();
    let entries: Vec<_> = [now.saturating_sub(1), now, now + 90, now + 7]
        .into_iter()
        .map(|expiry| FederatedPresence {
            announce: Announce::new_with_account(
                &DeviceIdentity::generate(),
                &Account::generate(),
                "Peer",
                1,
            ),
            expires_at_secs: expiry,
        })
        .collect();
    let valid_id = entries[3].announce.user_id.clone();
    let mut frame = Vec::from(RESPONSE_V4);
    frame.push(1);
    frame.extend_from_slice(&bincode::serialize(&(entries, Option::<GatewayRoute>::None)).unwrap());
    let mut response = DirectoryResponse::new(DeviceIdentity::generate().public());
    assert!(matches!(
        response.add_page(&frame),
        Some(DirectoryProgress::Complete(_))
    ));
    assert_eq!(
        response.expiries.len(),
        1,
        "unusable freshness may supply hints but never online evidence"
    );
    assert!(response.expiries.contains_key(&valid_id));
    assert!(
        response.expiries[&valid_id]
            .expires_at
            .saturating_duration_since(Instant::now())
            <= Duration::from_secs(7)
    );
}

#[test]
fn directory_response_cannot_mix_freshness_and_legacy_pages() {
    let mut frame = Vec::from(RESPONSE_V4);
    frame.push(0);
    frame.extend_from_slice(
        &bincode::serialize(&(
            Vec::<FederatedPresence>::new(),
            Option::<GatewayRoute>::None,
        ))
        .unwrap(),
    );
    let mut response = DirectoryResponse::new(DeviceIdentity::generate().public());
    assert!(matches!(
        response.add_page(&frame),
        Some(DirectoryProgress::More)
    ));
    let legacy = encode_response(&[]).unwrap();
    assert!(response.add_page(&legacy[0]).is_none());
}

#[test]
fn logged_out_directory_member_expires_within_twenty_seconds_across_federation() {
    let device = DeviceIdentity::generate();
    let proof = Announce::new_with_account(&device, &Account::generate(), "Messi10", 1);
    let observed = Instant::now();
    let unix_now = unix_seconds_now();
    let mut origin = BridgeDirectory::default();
    origin
        .register(&device.public(), Some(&proof), true, observed)
        .unwrap();
    assert!(origin.has_live_presence(observed, unix_now));
    assert!(!origin.has_live_presence(observed + TTL, unix_now + TTL.as_secs()));
    let exported = origin.export_federated(observed, unix_now);
    assert_eq!(exported[0].expires_at_secs, unix_now + 15);
    let mut relay = BridgeDirectory::default();
    relay.import_federated(&exported, unix_now);
    assert!(relay.has_live_presence(observed, unix_now));
    assert!(!relay.has_live_presence(observed + TTL, unix_now + TTL.as_secs()));
    let forwarded = relay.export_federated(observed + Duration::from_secs(10), unix_now + 10);
    assert_eq!(forwarded[0].expires_at_secs, unix_now + 15);
    relay.import_federated(&forwarded, unix_now + 14);
    assert!(
        relay
            .export_federated(observed + Duration::from_secs(20), unix_now + 20)
            .is_empty()
    );
    assert!(
        origin
            .export_federated(observed + Duration::from_secs(20), unix_now + 20)
            .is_empty()
    );
}

#[test]
fn deployed_forty_five_second_directory_proof_still_decodes_and_forwards() {
    let device = DeviceIdentity::generate();
    let proof = Announce::new_with_account(&device, &Account::generate(), "Legacy", 1);
    let now = unix_seconds_now();
    let origin = now + 45;
    let mut directory = BridgeDirectory::default();
    directory.import_federated(
        &[FederatedPresence {
            announce: proof.clone(),
            expires_at_secs: origin,
        }],
        now,
    );
    assert_eq!(
        directory.export_federated(Instant::now(), now)[0].expires_at_secs,
        origin
    );
    let pages = directory
        .encode_snapshot(freshness_request(), &[proof])
        .unwrap();
    let mut response = DirectoryResponse::new(DeviceIdentity::generate().public());
    for page in pages {
        assert!(response.add_page(&page).is_some());
    }
    assert_eq!(response.expiries.len(), 1);
}

#[test]
fn freshness_response_preserves_forwarded_origin_deadline() {
    let device = DeviceIdentity::generate();
    let proof = Announce::new_with_account(&device, &Account::generate(), "remote", 1);
    let now = unix_seconds_now();
    let deadline = now + 3;
    let mut directory = BridgeDirectory::default();
    directory.import_federated(
        &[FederatedPresence {
            announce: proof.clone(),
            expires_at_secs: deadline,
        }],
        now,
    );
    for _ in 0..2 {
        let pages = directory
            .encode_snapshot(freshness_request(), std::slice::from_ref(&proof))
            .unwrap();
        let mut response = DirectoryResponse::new(DeviceIdentity::generate().public());
        for page in pages {
            assert!(response.add_page(&page).is_some());
        }
        assert!(
            response.expiries[&proof.user_id]
                .expires_at
                .saturating_duration_since(Instant::now())
                <= Duration::from_secs(3)
        );
        assert_eq!(
            directory.export_federated(Instant::now(), now)[0].expires_at_secs,
            deadline
        );
    }
    let pages = directory
        .encode_snapshot(request(), std::slice::from_ref(&proof))
        .unwrap();
    let mut legacy = DirectoryResponse::new(DeviceIdentity::generate().public());
    for page in pages {
        assert!(legacy.add_page(&page).is_some());
    }
    assert!(
        legacy.expiries.is_empty(),
        "legacy introductions cannot prove origin freshness"
    );
    directory.import_federated(&[], deadline);
    assert!(
        directory
            .export_federated(Instant::now(), deadline)
            .is_empty()
    );
}

#[test]
fn legacy_directory_snapshots_keep_their_original_bound() {
    let account = Account::generate();
    let proofs: Vec<_> = (0..140)
        .map(|_| Announce::new_with_account(&DeviceIdentity::generate(), &account, "member", 47475))
        .collect();
    let relay = DeviceIdentity::generate();
    for request in [legacy_request(), gateway_request()] {
        let mut response = DirectoryResponse::new(relay.public());
        let mut count = None;
        for page in encode_for_request(request, &proofs, None).unwrap() {
            if let DirectoryProgress::Complete((members, _)) = response.add_page(&page).unwrap() {
                count = Some(members.len());
            }
        }
        assert_eq!(count, Some(LEGACY_MAX_MEMBERS));
    }
}

#[test]
fn modern_directory_registers_and_returns_more_than_128_members() {
    let account = Account::generate();
    let mut directory = BridgeDirectory::default();
    let now = Instant::now();
    let identities: Vec<_> = (0..130).map(|_| DeviceIdentity::generate()).collect();
    let mut snapshot = Vec::new();
    for identity in &identities {
        let proof = Announce::new_with_account(identity, &account, "member", 47475);
        snapshot = directory
            .register(&identity.public(), Some(&proof), true, now)
            .expect("a modern directory must not reject its 129th member");
    }
    assert_eq!(snapshot.len(), 129);
    let relay = DeviceIdentity::generate();
    let mut response = DirectoryResponse::new(relay.public());
    let mut complete = false;
    for page in encode_response_with_gateway(&snapshot, None).unwrap() {
        match response
            .add_page(&page)
            .expect("modern snapshot must decode beyond 128 entries")
        {
            DirectoryProgress::More => {}
            DirectoryProgress::Complete((members, _)) => {
                assert_eq!(members.len(), 129);
                complete = true;
            }
        }
    }
    assert!(complete);
}

#[test]
fn scalable_request_is_explicitly_versioned() {
    assert!(is_request(b"MTBD3Q"));
    assert_eq!(request(), b"MTBD3Q");
}

#[test]
fn response_assembly_rejects_conflicting_gateway_routes_across_pages() {
    let relay = DeviceIdentity::generate();
    let first_gateway = DeviceIdentity::generate();
    let second_gateway = DeviceIdentity::generate();
    let account = Account::generate();
    let first_proof =
        Announce::new_post_office_with_account(&first_gateway, &account, "first", 47475);
    let second_proof =
        Announce::new_post_office_with_account(&second_gateway, &account, "second", 47476);
    let first_route = (first_gateway.user_id(), 50001);
    let second_route = (second_gateway.user_id(), 50002);
    let first_page = frame_v2(&[first_proof], Some(&first_route), false).unwrap();
    let second_page = frame_v2(&[second_proof], Some(&second_route), true).unwrap();
    let mut response = DirectoryResponse::new(relay.public());

    assert!(matches!(
        response.add_page(&first_page),
        Some(DirectoryProgress::More)
    ));
    assert!(response.add_page(&second_page).is_none());
}

#[test]
fn directory_requests_distinguish_legacy_and_gateway_aware_clients() {
    assert!(is_request(b"MTBD1Q"));
    assert!(is_request(b"MTBD2Q"));
    assert_eq!(legacy_request(), b"MTBD1Q");
    assert_eq!(gateway_request(), b"MTBD2Q");
}

#[test]
fn only_authenticated_visible_self_presence_can_join() {
    let a = DeviceIdentity::generate();
    let b = DeviceIdentity::generate();
    let account = Account::generate();
    let proof = Announce::new_with_account(&a, &account, "A", 47475);
    let now = Instant::now();
    let mut directory = BridgeDirectory::default();
    assert!(
        directory
            .register(&b.public(), Some(&proof), true, now)
            .is_none()
    );
    assert!(
        directory
            .register(&a.public(), Some(&proof), false, now)
            .is_none()
    );
    assert_eq!(
        directory.register(&a.public(), Some(&proof), true, now),
        Some(Vec::new())
    );
    assert_eq!(
        directory
            .register(
                &b.public(),
                Some(&Announce::new_with_account(&b, &account, "B", 47476)),
                true,
                now
            )
            .unwrap(),
        vec![proof.clone()]
    );
    assert!(
        directory
            .register(&b.public(), None, true, now + TTL)
            .is_none()
    );
    assert!(directory.members.is_empty());
}

#[test]
fn federated_presence_expires_and_excludes_relay_identities() {
    let alice = DeviceIdentity::generate();
    let bob = DeviceIdentity::generate();
    let relay = DeviceIdentity::generate();
    let account = Account::generate();
    let proof = Announce::new_with_account(&alice, &account, "Alice", 47475);
    let relay_proof = Announce::new_post_office_with_account(&relay, &account, "Relay", 47476);
    let now = Instant::now();
    let unix_now = unix_seconds_now();
    let mut origin = BridgeDirectory::default();
    origin
        .register(&alice.public(), Some(&proof), true, now)
        .unwrap();
    let mut remote = BridgeDirectory::default();
    let snapshot = origin.export_federated(now, unix_now);
    assert_eq!(snapshot.len(), 1);
    remote.import_federated(&snapshot, unix_now);
    remote.import_federated(
        &[FederatedPresence {
            announce: relay_proof,
            expires_at_secs: unix_now + TTL.as_secs(),
        }],
        unix_now,
    );
    let bob_proof = Announce::new_with_account(&bob, &account, "Bob", 47477);
    let visible = remote
        .register(&bob.public(), Some(&bob_proof), true, now)
        .unwrap();
    assert_eq!(visible, vec![proof.clone()]);
    assert!(
        remote
            .export_federated(now, unix_now + 46)
            .iter()
            .all(|entry| entry.announce.user_id != proof.user_id)
    );
}

#[test]
fn post_office_cannot_register_as_a_directory_member() {
    let account = Account::generate();
    let relay = DeviceIdentity::generate();
    let proof = Announce::new_post_office_with_account(&relay, &account, "Relay", 47475);
    assert!(
        BridgeDirectory::default()
            .register(&relay.public(), Some(&proof), true, Instant::now())
            .is_none()
    );
}

#[test]
fn federation_export_keeps_local_members_when_remote_capacity_is_full() {
    let now = Instant::now();
    let unix_now = unix_seconds_now();
    let account = Account::generate();
    let mut directory = BridgeDirectory::default();
    for index in 0..MAX_MEMBERS {
        let identity = DeviceIdentity::generate();
        let announce =
            Announce::new_with_account(&identity, &account, format!("Remote {index}"), 47475);
        directory.remote_members.insert(
            announce.user_id.clone(),
            FederatedPresence {
                announce,
                expires_at_secs: unix_now + TTL.as_secs(),
            },
        );
    }
    let local = DeviceIdentity::generate();
    let proof = Announce::new_with_account(&local, &account, "Local", 47476);
    directory
        .register(&local.public(), Some(&proof), true, now)
        .unwrap();
    let exported = directory.export_federated(now, unix_now);
    assert_eq!(exported.len(), MAX_MEMBERS);
    assert!(
        exported
            .iter()
            .any(|entry| entry.announce.user_id == proof.user_id)
    );
}

#[test]
fn response_rejects_tampered_or_trailing_proofs() {
    let a = DeviceIdentity::generate();
    let proof = Announce::new_with_account(&a, &Account::generate(), "A", 47475);
    let encoded = encode_response(std::slice::from_ref(&proof)).unwrap();
    assert_eq!(encoded.len(), 1);
    assert_eq!(decode_response(&encoded[0]), Some((vec![proof], true)));
    let mut trailing = encoded[0].clone();
    trailing.push(0);
    assert!(decode_response(&trailing).is_none());
}

#[test]
fn encoder_omits_proofs_that_the_decoder_cannot_accept() {
    let identity = DeviceIdentity::generate();
    let unbound = Announce::new(&identity, "unbound", 47475);
    let encoded = encode_response(std::slice::from_ref(&unbound)).unwrap();
    assert_eq!(decode_response(&encoded[0]), Some((vec![], true)));
    let hub = Announce::new_post_office(&identity, "unbound hub", 47475);
    assert!(encode_response_with_gateway(&[hub], Some((identity.user_id(), 50000))).is_none());
}

#[test]
fn version_two_response_binds_gateway_port_to_a_signed_post_office_proof() {
    let identity = DeviceIdentity::generate();
    let proof =
        Announce::new_post_office_with_account(&identity, &Account::generate(), "hub", 47475);
    let route = (identity.user_id(), 50000);
    let pages =
        encode_response_with_gateway(std::slice::from_ref(&proof), Some(route.clone())).unwrap();
    assert_eq!(
        decode_response_with_gateway(&pages[0]),
        Some((vec![proof.clone()], Some(route), true))
    );
    assert!(encode_response_with_gateway(&[proof], Some(("a".repeat(32), 50000))).is_none());
}

#[test]
fn paged_response_places_gateway_port_with_its_signed_proof() {
    let account = Account::generate();
    let mut proofs: Vec<_> = (0..80)
        .map(|_| {
            Announce::new_with_account(
                &DeviceIdentity::generate(),
                &account,
                "long name".repeat(100),
                47475,
            )
        })
        .collect();
    let hub = DeviceIdentity::generate();
    let route = (hub.user_id(), 50000);
    proofs.push(Announce::new_post_office_with_account(
        &hub, &account, "hub", 47476,
    ));
    let pages = encode_response_with_gateway(&proofs, Some(route.clone())).unwrap();
    assert!(pages.len() > 1);
    let mut found = Vec::new();
    let mut previous_entries: Vec<Announce> = Vec::new();
    for page in pages {
        let (entries, gateway, last) = decode_response_with_gateway(&page).unwrap();
        assert_eq!(page, frame_v2(&entries, gateway.as_ref(), last).unwrap());
        if let Some(first) = entries.first()
            && !previous_entries.is_empty()
        {
            previous_entries.push(first.clone());
            let previous_route = previous_entries
                .iter()
                .any(|p| p.user_id == route.0)
                .then_some(&route);
            assert!(frame_v2(&previous_entries, previous_route, false).is_none());
        }
        previous_entries = entries.clone();
        if let Some(gateway) = gateway {
            assert_eq!(gateway, route);
            assert!(entries.iter().any(|entry| entry.user_id == hub.user_id()));
            found.push(gateway);
        }
    }
    assert_eq!(found.len(), 1);
}

#[test]
fn gateway_proof_is_shared_only_after_visible_self_registration() {
    let a = DeviceIdentity::generate();
    let e = DeviceIdentity::generate();
    let account = Account::generate();
    let a_proof = Announce::new_with_account(&a, &account, "A", 47475);
    let remote = Announce::new_post_office_with_account(&e, &account, "E", 47476);
    let gateway = Arc::new(Mutex::new(Some(GatewayProof {
        announce: remote.clone(),
        proxy_port: 50000,
    })));
    let mut directory = BridgeDirectory::with_gateway(Arc::clone(&gateway));
    let now = Instant::now();

    assert!(directory.register(&a.public(), None, true, now).is_none());
    assert!(
        directory
            .register(&a.public(), Some(&a_proof), false, now)
            .is_none()
    );
    assert_eq!(
        directory.register(&a.public(), Some(&a_proof), true, now),
        Some(vec![remote])
    );
    *gateway.lock().unwrap() = None;
    assert_eq!(
        directory.register(&a.public(), Some(&a_proof), true, now),
        Some(Vec::new())
    );
}

#[test]
fn a_full_directory_is_paged_without_losing_identities() {
    let account = Account::generate();
    let proofs: Vec<_> = (0..MAX_MEMBERS)
        .map(|_| {
            Announce::new_with_account(
                &DeviceIdentity::generate(),
                &account,
                "long name".repeat(100),
                47475,
            )
        })
        .collect();
    let mut encoded_entries = 0;
    let pages = encode_pages(&proofs, RESPONSE, None, |bytes, proof| {
        encoded_entries += 1;
        bincode::serialize_into(bytes, proof)
    })
    .unwrap();
    assert_eq!(encoded_entries, MAX_MEMBERS);
    assert!(pages.len() > 1);
    let mut decoded = Vec::new();
    for (i, page) in pages.iter().enumerate() {
        let (members, last) = decode_response(page).unwrap();
        assert_eq!(last, i == pages.len() - 1);
        decoded.extend(members);
    }
    decoded.sort_by(|a, b| a.user_id.cmp(&b.user_id));
    let mut expected = proofs;
    expected.sort_by(|a, b| a.user_id.cmp(&b.user_id));
    assert_eq!(decoded, expected);
}
