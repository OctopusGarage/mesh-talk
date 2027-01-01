use super::*;
use crate::{
    eventlog::sync::network::NetworkSyncStore,
    postoffice::storage::role::inventory::preparation::DigestWorker,
    storage::profile::ProfileStorageLease,
};
use tokio::net::TcpListener;
pub(super) fn office(identity: DeviceIdentity) -> (tempfile::TempDir, IndexedPostOffice) {
    let root = tempfile::tempdir().unwrap();
    let office = IndexedPostOffice::open_with_lease(
        ProfileStorageLease::acquire(root.path()).unwrap(),
        &root.path().join("relay.log"),
        "pw",
        identity,
    )
    .unwrap();
    (root, office)
}
pub(super) fn opaque_event(seq: u64, author: &DeviceIdentity, receiver: &DeviceIdentity) -> Event {
    let inner = Event::new(
        author,
        ConversationId::new([42; 32]),
        seq,
        vec![],
        seq,
        seq,
        crate::eventlog::EventKind::Message,
        vec![42],
    );
    crate::postoffice::opaque::RelayMailbox::federated(author, &receiver.public())
        .unwrap()
        .wrap(&inner)
        .unwrap()
}
pub(super) fn prepare(office: &IndexedPostOffice) {
    let now = unix_now();
    office.state.request_preparation_at(now).unwrap();
    let mut worker = DigestWorker::default();
    for _ in 0..10000 {
        worker.step_at(&office.state, now).unwrap();
        if office.state.preparation_ready_at(now).unwrap() {
            return;
        }
    }
    panic!("preparation failed to finish");
}
#[tokio::test]
async fn trusted_sql_relays_reconcile_actual_opaque_events_over_tcp_noise() {
    let client_identity = DeviceIdentity::generate();
    let server_identity = DeviceIdentity::generate();
    let expected = server_identity.public();
    let (_a, mut a) = office(DeviceIdentity::generate());
    let (_b, mut b) = office(DeviceIdentity::generate());
    let author = DeviceIdentity::generate();
    let recipient = DeviceIdentity::generate();
    let first = opaque_event(1, &author, &recipient);
    let second = opaque_event(2, &author, &recipient);
    let mut ingress = a.subscribe_arrivals();
    a.ingest(first.clone()).unwrap();
    b.ingest(second.clone()).unwrap();
    prepare(&a);
    prepare(&b);
    let incoming = ingress.try_recv().unwrap();
    let mut realtime = a.subscribe_arrivals();
    let mut terminal = b.subscribe_arrivals();
    let changes = a.subscribe_changes();
    let scope = first.conversation_id;
    let before = a.mailbox_watch_snapshot(&[scope]).unwrap();
    let endpoint = IndexedRelayEndpoint::new(
        a.clone(),
        None,
        Some(IndexedRelayTrust::Pinned(Arc::new(HashSet::from([
            server_identity.user_id(),
        ])))),
    );
    let server_endpoint = IndexedRelayEndpoint::new(
        b.clone(),
        None,
        Some(IndexedRelayTrust::Pinned(Arc::new(HashSet::from([
            client_identity.public().user_id(),
        ])))),
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        for _ in 0..3 {
            let (stream, _) = listener.accept().await.unwrap();
            let channel = SecureChannel::accept(stream, &server_identity)
                .await
                .unwrap();
            server_endpoint
                .serve_connection(channel, None)
                .await
                .unwrap();
        }
    });
    let result = endpoint
        .sync_with_relay(addr, &client_identity, &expected)
        .await;
    if result.is_err() {
        server.abort();
    }
    assert_eq!(result.unwrap(), 1);
    // A live offer can arrive *after* reconciliation has already stored
    // this exact ID. It still needs one urgent turn at the exporter.
    assert!(terminal.try_recv().is_err());
    let outlet = b.live_outlet();
    outlet.replace(std::iter::once(*scope.as_bytes()));
    for _ in 0..2 {
        assert!(
            endpoint
                .offer_live_mail(addr, &client_identity, &expected, incoming)
                .await
                .unwrap()
        );
    }
    server.await.unwrap();
    let promoted = terminal.try_recv().unwrap();
    assert_eq!(promoted.id, first.id);
    assert_eq!(
        promoted.source,
        crate::postoffice::live::ArrivalSource::Federation
    );
    assert!(terminal.try_recv().is_err());
    assert!(a.durable_have(&second.conversation_id, &second.id).unwrap());
    assert!(b.durable_have(&first.conversation_id, &first.id).unwrap());
    // Repair wakes the cursor owner, but cannot evict a directed handoff
    // from the bounded broadcast even when the reader is busy.
    assert!(changes.has_changed().unwrap());
    assert!(a.mailbox_watch_snapshot(&[scope]).unwrap() != before);
    assert!(matches!(
        realtime.try_recv(),
        Err(tokio::sync::broadcast::error::TryRecvError::Empty)
    ));
    let next = opaque_event(3, &author, &recipient);
    a.ingest(next.clone()).unwrap();
    assert_eq!(realtime.try_recv().unwrap().id, next.id);
}
fn compatible_office() -> (tempfile::TempDir, IndexedPostOffice) {
    let (root, mut office) = office(DeviceIdentity::generate());
    office.state = Arc::new(
        crate::postoffice::storage::role::IndexedRelayState::from_profile(
            office.state.profile().clone(),
            crate::postoffice::storage::role::RelayAdmission::LegacyCompatible,
        )
        .unwrap(),
    );
    (root, office)
}
fn mailbox(n: u32) -> ConversationId {
    let mut key = [0; 32];
    key[..4].copy_from_slice(b"MTF3");
    key[28..].copy_from_slice(&n.to_be_bytes());
    ConversationId::new(key)
}
fn staged(n: u32) -> FederatedMailbox {
    FederatedMailbox {
        id: mailbox(n),
        digest: [1; 32],
        first_seen_secs: unix_now(),
    }
}
async fn channels() -> (SecureChannel<TcpStream>, SecureChannel<TcpStream>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (client, server) = tokio::join!(
        async {
            SecureChannel::connect(
                TcpStream::connect(addr).await.unwrap(),
                &DeviceIdentity::generate(),
                None,
            )
            .await
            .unwrap()
        },
        async {
            SecureChannel::accept(
                listener.accept().await.unwrap().0,
                &DeviceIdentity::generate(),
            )
            .await
            .unwrap()
        }
    );
    (client, server)
}
#[tokio::test]
async fn multipage_inventory_rotates_beyond_sixteen_actual_mailboxes() {
    let (_a, mut a) = compatible_office();
    let (_b, b) = compatible_office();
    let author = DeviceIdentity::generate();
    let mut ids = vec![];
    for n in 0..513 {
        let event = Event::new(
            &author,
            mailbox(n),
            1,
            vec![],
            1,
            1,
            crate::eventlog::EventKind::Message,
            vec![42],
        );
        ids.push((event.conversation_id, event.id));
        a.ingest(event).unwrap();
    }
    let client = DeviceIdentity::generate();
    let server = DeviceIdentity::generate();
    let expected = server.public();
    let endpoint = IndexedRelayEndpoint::new(a.clone(), None, None);
    let remote = IndexedRelayEndpoint::new(
        b.clone(),
        None,
        Some(IndexedRelayTrust::Pinned(Arc::new(HashSet::from([client
            .public()
            .user_id()])))),
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let task = tokio::spawn(async move {
        for _ in 0..2 {
            let channel = SecureChannel::accept(listener.accept().await.unwrap().0, &server)
                .await
                .unwrap();
            remote.serve_connection(channel, None).await.unwrap();
        }
    });
    for expected_count in [16, 32] {
        prepare(&a);
        prepare(&b);
        assert_eq!(
            endpoint
                .sync_with_relay(addr, &client, &expected)
                .await
                .unwrap(),
            16
        );
        let count = ids
            .iter()
            .filter(|(conv, id)| b.durable_have(conv, id).unwrap())
            .count();
        assert_eq!(count, expected_count);
    }
    task.await.unwrap();
    a.state.profile().database().read(|c| {
        let (pages,entries):(i64,i64)=c.query_row("SELECT local_pages,local_entries FROM relay_federation_sessions ORDER BY session_id LIMIT 1",[],|r|Ok((r.get(0)?,r.get(1)?)))?;
        assert_eq!((pages,entries),(2,513)); Ok(())
    }).unwrap();
}
#[tokio::test]
async fn sql_and_legacy_federation_preserve_wire_compatibility_both_directions() {
    for sql_requests in [true, false] {
        let (_root, mut sql) = office(DeviceIdentity::generate());
        let old_root = tempfile::tempdir().unwrap();
        let old = Arc::new(Mutex::new(
            PostOffice::open(
                &old_root.path().join("relay.log"),
                "pw",
                DeviceIdentity::generate(),
            )
            .unwrap(),
        ));
        let author = DeviceIdentity::generate();
        let recipient = DeviceIdentity::generate();
        let first = opaque_event(1, &author, &recipient);
        let second = opaque_event(2, &author, &recipient);
        sql.ingest(first.clone()).unwrap();
        old.lock().unwrap().accept(second.clone()).unwrap();
        prepare(&sql);
        let client = DeviceIdentity::generate();
        let server = DeviceIdentity::generate();
        let expected = server.public();
        let endpoint = IndexedRelayEndpoint::new(
            sql.clone(),
            None,
            Some(IndexedRelayTrust::Pinned(Arc::new(HashSet::from([client
                .public()
                .user_id()])))),
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let old_server = old.clone();
        let indexed_server = endpoint.clone();
        let task = tokio::spawn(async move {
            let mut channel = SecureChannel::accept(listener.accept().await.unwrap().0, &server)
                .await
                .unwrap();
            if sql_requests {
                let mut request = channel.recv().await.unwrap();
                if request == REQUEST_V5 {
                    drop(channel);
                    channel = SecureChannel::accept(listener.accept().await.unwrap().0, &server)
                        .await
                        .unwrap();
                    request = channel.recv().await.unwrap();
                }
                let session = Mutex::new(
                    send_inventory(&mut channel, &old_server, None, &request)
                        .await
                        .unwrap(),
                );
                while matches!(
                    crate::node::session::serve_one(&mut channel, &session)
                        .await
                        .unwrap(),
                    Served::Handled(_)
                ) {}
            } else {
                indexed_server
                    .serve_connection(channel, None)
                    .await
                    .unwrap();
            }
        });
        let count = if sql_requests {
            endpoint
                .sync_with_relay(addr, &client, &expected)
                .await
                .unwrap()
        } else {
            super::super::sync_with_relay(addr, &client, &expected, &old)
                .await
                .unwrap()
        };
        assert_eq!(count, 1);
        task.await.unwrap();
        assert!(
            sql.durable_have(&second.conversation_id, &second.id)
                .unwrap()
        );
        assert!(
            old.lock()
                .unwrap()
                .durable_have(&first.conversation_id, &first.id)
                .unwrap()
        );
    }
}
#[tokio::test]
async fn actual_wire_rejects_trailing_bytes_missing_terminal_and_frame_ceiling() {
    for case in 0..3 {
        let (_root, office) = office(DeviceIdentity::generate());
        let owner = SessionOwner::begin(
            office.state.profile().clone(),
            Direction::Inbound,
            unix_now(),
            Instant::now(),
        )
        .unwrap();
        let lease = owner.lease();
        let (mut tx, mut rx) = channels().await;
        let sender = tokio::spawn(async move {
            match case {
                0 => {
                    let mut bytes = encode_page(&[staged(1)], true).unwrap();
                    bytes.push(0);
                    tx.send(&bytes).await.unwrap();
                }
                1 => {
                    tx.send(&encode_page(&[staged(1)], false).unwrap())
                        .await
                        .unwrap();
                }
                _ => {
                    for _ in 0..256 {
                        if tx.send(&encode_page(&[], false).unwrap()).await.is_err() {
                            break;
                        }
                    }
                }
            }
        });
        assert!(receive_inventory(&mut rx, &lease).await.is_err());
        sender.await.unwrap();
        assert!(
            office
                .state
                .profile()
                .database()
                .read(|c| lease.validate_on(c, true))
                .is_err()
        );
        drop(owner);
        while crate::postoffice::storage::federation::cleanup_step(
            office.state.profile(),
            unix_now(),
        )
        .unwrap()
        {}
        office
            .state
            .profile()
            .database()
            .read(|c| {
                let rows: i64 = c.query_row(
                    "SELECT session_rows FROM relay_federation_runtime",
                    [],
                    |r| r.get(0),
                )?;
                assert_eq!(rows, 0);
                Ok(())
            })
            .unwrap();
    }
}
#[tokio::test]
async fn untrusted_inventory_is_rejected_before_any_preparation_or_presence() {
    let (_root, office) = office(DeviceIdentity::generate());
    let endpoint = IndexedRelayEndpoint::new(
        office.clone(),
        Some(FederationDirectory::new()),
        Some(IndexedRelayTrust::Pinned(Arc::new(HashSet::new()))),
    );
    let (mut client, server) = channels().await;
    client.send(REQUEST_V4).await.unwrap();
    let error = endpoint.serve_connection(server, None).await.unwrap_err();
    assert!(error.contains("not authorized"));
    office
        .state
        .profile()
        .database()
        .read(|c| {
            let phase: i64 =
                c.query_row("SELECT phase FROM relay_digest_preparation", [], |r| {
                    r.get(0)
                })?;
            let sessions: i64 = c.query_row(
                "SELECT session_rows FROM relay_federation_runtime",
                [],
                |r| r.get(0),
            )?;
            assert_eq!((phase, sessions), (0, 0));
            Ok(())
        })
        .unwrap();
}
async fn sync_once(
    client_office: &IndexedPostOffice,
    server_office: &IndexedPostOffice,
) -> Result<usize, String> {
    prepare(client_office);
    prepare(server_office);
    let client = DeviceIdentity::generate();
    let server = DeviceIdentity::generate();
    let expected = server.public();
    let endpoint = IndexedRelayEndpoint::new(client_office.clone(), None, None);
    let remote = IndexedRelayEndpoint::new(
        server_office.clone(),
        None,
        Some(IndexedRelayTrust::Pinned(Arc::new(HashSet::from([client
            .public()
            .user_id()])))),
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let task = tokio::spawn(async move {
        let channel = SecureChannel::accept(listener.accept().await.unwrap().0, &server)
            .await
            .unwrap();
        remote.serve_connection(channel, None).await
    });
    let result = endpoint.sync_with_relay(addr, &client, &expected).await;
    let _ = task.await.unwrap();
    result
}
#[tokio::test]
async fn pressure_recovery_stays_quiet_when_the_retained_set_fits_again() {
    use crate::postoffice::storage::role::maintenance::RelayMaintenanceBudget;
    let (_a, mut a) = office(DeviceIdentity::generate());
    let (_b, mut b) = office(DeviceIdentity::generate());
    assert!(a.enable_activity_observation());
    let now = unix_now();
    let author = DeviceIdentity::generate();
    let events = (0..5)
        .map(|_| opaque_event(1, &author, &DeviceIdentity::generate()))
        .collect::<Vec<_>>();
    for event in &events {
        a.state.record(event, now, None).unwrap();
        b.state.record(event, now, None).unwrap();
    }
    let cost = a.storage_observation().unwrap().retained_bytes / events.len() as u64;
    let set_budget = |office: &mut IndexedPostOffice, bytes| {
        Arc::get_mut(&mut office.state)
            .unwrap()
            .set_limits_for_test(100, 5, bytes, cost * 2)
            .unwrap();
    };
    let drain = |office: &mut IndexedPostOffice, retained: u64| {
        set_budget(office, cost * (retained + 2));
        assert!(office.state.next_work_at(now).unwrap().drain_requested);
        for _ in 0..20 {
            office
                .state
                .maintenance_step_at(now, RelayMaintenanceBudget::default())
                .unwrap();
            let work = office.state.next_work_at(now).unwrap();
            if !work.pending_retirement && !work.drain_requested {
                break;
            }
        }
        assert!(!office.state.next_work_at(now).unwrap().has_work());
        assert_eq!(
            office.storage_observation().unwrap().retained_count,
            retained
        );
    };
    // Each reduction evicts one more envelope. The other office still
    // offers it. A completed mailbox round is not a new custody receipt.
    for retired in 1..=3 {
        drain(&mut a, events.len() as u64 - retired as u64);
        let before = a.storage_observation().unwrap();
        assert_eq!(sync_once(&a, &b).await.unwrap(), retired);
        let after = a.storage_observation().unwrap();
        assert_eq!(after.next_commit, before.next_commit);
        assert_eq!(after.visibility, before.visibility);
        for event in &events[..retired] {
            assert!(!a.durable_have(&event.conversation_id, &event.id).unwrap());
            assert!(b.durable_have(&event.conversation_id, &event.id).unwrap());
        }
    }
    let churn = a.activity_observation().unwrap();
    assert_eq!((churn.pressure, churn.expired, churn.retired), (3, 0, 3));
    // The same admission order and pressure leave both offices with the
    // same suffix. Raising limits must not resurrect the evicted prefix.
    drain(&mut b, 2);
    for office in [&mut a, &mut b] {
        set_budget(office, cost * 8);
        office
            .state
            .maintenance_step_at(now, RelayMaintenanceBudget::default())
            .unwrap();
    }
    let settled = a.storage_observation().unwrap();
    for _ in 0..3 {
        assert!(!a.state.next_work_at(now).unwrap().drain_requested);
        assert_eq!(sync_once(&a, &b).await.unwrap(), 0);
    }
    let after = a.storage_observation().unwrap();
    assert_eq!(after.next_commit, settled.next_commit);
    assert_eq!(after.visibility, settled.visibility);
    assert_eq!(a.activity_observation().unwrap().pressure, churn.pressure);
    for (index, event) in events.iter().enumerate() {
        for office in [&a, &b] {
            assert_eq!(
                office
                    .durable_have(&event.conversation_id, &event.id)
                    .unwrap(),
                index >= 3
            );
        }
    }
}

#[tokio::test]
async fn short_attachment_wire_horizon_does_not_restart_an_equal_exchange() {
    use crate::postoffice::{SHORT_ATTACHMENT_AGE, opaque::RelayMailbox};
    let (_a, a) = office(DeviceIdentity::generate());
    let (_b, b) = office(DeviceIdentity::generate());
    let author = DeviceIdentity::generate();
    let recipient = DeviceIdentity::generate();
    let now = unix_now();
    let expires = now + SHORT_ATTACHMENT_AGE.as_secs() - 120;
    let inner = Event::new(
        &author,
        ConversationId::new([42; 32]),
        1,
        vec![],
        1,
        1,
        crate::eventlog::EventKind::Message,
        vec![42],
    );
    let event = RelayMailbox::short_attachment(
        &author,
        &recipient.public(),
        None,
        inner.conversation_id,
        expires,
    )
    .unwrap()
    .wrap(&inner)
    .unwrap();
    let id = event.conversation_id;
    a.state.record(&event, now, None).unwrap();
    b.state.record(&event, now - 60, None).unwrap();

    assert_eq!(sync_once(&a, &b).await.unwrap(), 0);
    assert_eq!(sync_once(&b, &a).await.unwrap(), 0);
    for (office, admitted) in [(&a, now), (&b, now - 60)] {
        assert_eq!(
            office
                .state
                .mailbox_metadata_at(&id, now)
                .unwrap()
                .unwrap()
                .first_seen,
            admitted
        );
        assert!(
            office
                .state
                .durable_have_at(&id, &event.id, expires - 1)
                .unwrap()
        );
        assert!(matches!(
            office.state.durable_have_at(&id, &event.id, expires),
            Err(LogError::RelayMailboxUnavailable)
        ));
    }
}

#[tokio::test]
async fn earlier_known_origin_invalidates_sent_snapshot_then_bounded_retry_converges() {
    let (_a, mut a) = office(DeviceIdentity::generate());
    let (_b, b) = office(DeviceIdentity::generate());
    let event = opaque_event(1, &DeviceIdentity::generate(), &DeviceIdentity::generate());
    let old = unix_now() - 60;
    a.ingest(event.clone()).unwrap();
    b.state.record(&event, old, None).unwrap();
    assert!(sync_once(&a, &b).await.unwrap_err().contains("stale"));
    assert_eq!(
        a.state
            .mailbox_metadata_at(&event.conversation_id, unix_now())
            .unwrap()
            .unwrap()
            .first_seen,
        old
    );
    assert_eq!(sync_once(&a, &b).await.unwrap(), 0);
    assert!(a.durable_have(&event.conversation_id, &event.id).unwrap());
    a.state
        .profile()
        .database()
        .read(|c| {
            let rows: i64 = c.query_row(
                "SELECT session_rows FROM relay_federation_runtime",
                [],
                |r| r.get(0),
            )?;
            assert_eq!(
                rows, 2,
                "failed attempt keeps charged staging until cleanup"
            );
            Ok(())
        })
        .unwrap();
}
#[tokio::test]
async fn rollback_cutoff_rejects_body_and_custody_after_known_origin_correction() {
    let (_a, a) = office(DeviceIdentity::generate());
    let (_b, b) = office(DeviceIdentity::generate());
    let event = opaque_event(1, &DeviceIdentity::generate(), &DeviceIdentity::generate());
    let expired = opaque_event(1, &DeviceIdentity::generate(), &DeviceIdentity::generate());
    let now = unix_now();
    a.state.record(&expired, now - 300, None).unwrap();
    a.state.record(&event, now, None).unwrap();
    b.state.record(&event, now - 200, None).unwrap();
    assert!(
        a.state
            .mailbox_metadata_at(
                &expired.conversation_id,
                now + MAX_RELAY_AGE.as_secs() - 100
            )
            .is_err()
    );
    assert!(sync_once(&a, &b).await.is_err());
    assert!(matches!(
        a.durable_have(&event.conversation_id, &event.id),
        Err(LogError::RelayMailboxUnavailable)
    ));
    assert!(a.open_view(&event.conversation_id).is_err());
    assert_eq!(
        a.state
            .mailbox_metadata(&event.conversation_id)
            .unwrap()
            .unwrap()
            .first_seen,
        now - 200
    );
}
#[tokio::test]
async fn actual_multihop_custody_preserves_oldest_origin() {
    let (_a, a) = office(DeviceIdentity::generate());
    let (_b, b) = office(DeviceIdentity::generate());
    let (_c, c) = office(DeviceIdentity::generate());
    let event = opaque_event(1, &DeviceIdentity::generate(), &DeviceIdentity::generate());
    let first = unix_now() - 200;
    a.state.record(&event, first, None).unwrap();
    assert_eq!(sync_once(&b, &a).await.unwrap(), 1);
    assert_eq!(sync_once(&c, &b).await.unwrap(), 1);
    for office in [&b, &c] {
        assert_eq!(
            office
                .state
                .mailbox_metadata_at(&event.conversation_id, unix_now())
                .unwrap()
                .unwrap()
                .first_seen,
            first
        );
        assert!(
            office
                .durable_have(&event.conversation_id, &event.id)
                .unwrap()
        );
    }
}
#[tokio::test]
async fn cache_overwrite_after_send_keeps_actual_selected_inventory_equality() {
    let (_root, mut office) = office(DeviceIdentity::generate());
    let author = DeviceIdentity::generate();
    let recipient = DeviceIdentity::generate();
    let first = opaque_event(1, &author, &recipient);
    let second = opaque_event(2, &author, &recipient);
    office.ingest(first.clone()).unwrap();
    prepare(&office);
    let client = DeviceIdentity::generate();
    let server = DeviceIdentity::generate();
    let expected = server.public();
    let endpoint = IndexedRelayEndpoint::new(office.clone(), None, None);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let changed = office.clone();
    let task = tokio::spawn(async move {
        let mut channel = SecureChannel::accept(listener.accept().await.unwrap().0, &server)
            .await
            .unwrap();
        assert_eq!(channel.recv().await.unwrap(), REQUEST_V4);
        receive_presence_pages(&mut channel, None, presence_limit(REQUEST_V4), true, true)
            .await
            .unwrap();
        let selected = receive_inventory_pages(&mut channel).await.unwrap();
        assert_eq!(selected.len(), 1);
        changed.state.record(&second, unix_now(), None).unwrap();
        prepare(&changed);
        send_inventory_pages(&mut channel, &selected).await.unwrap();
        send_presence_pages(&mut channel, None, presence_limit(REQUEST_V4), true, true)
            .await
            .unwrap();
    });
    assert_eq!(
        endpoint
            .sync_version(addr, &client, &expected, REQUEST_V4, None, Instant::now())
            .await
            .unwrap(),
        0
    );
    task.await.unwrap();
    assert_eq!(
        office
            .metadata(&office.open_view(&first.conversation_id).unwrap())
            .unwrap()
            .count,
        2
    );
}
#[tokio::test]
async fn full_inventory_sends_the_captured_digest_then_delivers_the_late_append() {
    use super::conditional_tests::{changes, pair_fixture_with_mailboxes, pair_round};
    let pair = pair_fixture_with_mailboxes(0);
    let author = DeviceIdentity::generate();
    let recipient = DeviceIdentity::generate();
    let first = opaque_event(1, &author, &recipient);
    let second = opaque_event(2, &author, &recipient);
    let now = unix_now();
    for endpoint in [&pair.local, &pair.remote] {
        endpoint.office.state.record(&first, now, None).unwrap();
        prepare(&endpoint.office);
    }
    let state = &pair.local.office.state;
    let view = state.inventory_view_at(now).unwrap();
    let expected = state.inventory_page_at(&view, None, 1, now).unwrap();
    let offered = state.conditional_inventory_stamp_at(now).unwrap().unwrap();
    {
        let owner = pair.local.begin_outbound(Instant::now()).unwrap();
        let (mut tx, mut rx) = channels().await;
        state.record(&second, now, None).unwrap();
        assert_eq!(state.conditional_inventory_stamp_at(now).unwrap(), None);
        assert!(
            pair.local
                .send_inventory(&mut tx, &owner.lease(), &view)
                .await
                .unwrap()
        );
        let received = receive_inventory_pages(&mut rx).await.unwrap();
        assert_eq!(received.len(), 1);
        assert_eq!(received[0].id, first.conversation_id);
        assert_eq!(received[0].digest, expected.entries[0].digest);
        assert_eq!(
            received[0].first_seen_secs,
            expected.entries[0].first_seen_secs
        );
    }
    let has_second = || {
        pair.remote
            .office
            .durable_have(&second.conversation_id, &second.id)
            .unwrap()
    };
    assert!(!has_second());
    prepare(&pair.local.office);
    assert_ne!(
        state.conditional_inventory_stamp_at(now).unwrap().unwrap(),
        offered
    );
    assert_eq!(pair_round(&pair).await.unwrap(), 1);
    assert!(has_second());
    prepare(&pair.remote.office);
    assert_eq!(pair_round(&pair).await.unwrap(), 0);
    let settled = changes(&pair.local) + changes(&pair.remote);
    assert_eq!(pair_round(&pair).await.unwrap(), 0);
    assert_eq!(changes(&pair.local) + changes(&pair.remote), settled);
}

#[tokio::test]
async fn retiring_mailbox_does_not_abort_other_federation_rounds() {
    use super::conditional_tests::{pair_fixture_with_mailboxes, pair_round};
    use crate::postoffice::storage::role::maintenance::RelayMaintenanceBudget;

    let mut pair = pair_fixture_with_mailboxes(0);
    let author = DeviceIdentity::generate();
    let mut recipients = [DeviceIdentity::generate(), DeviceIdentity::generate()];
    recipients.sort_by_key(|peer| *opaque_event(1, &author, peer).conversation_id.as_bytes());
    let now = unix_now();
    let first = opaque_event(1, &author, &recipients[0]);
    let second = opaque_event(2, &author, &recipients[0]);
    let healthy = opaque_event(1, &author, &recipients[1]);
    pair.local.office.state.record(&first, now, None).unwrap();
    for event in [&first, &second, &healthy] {
        pair.remote.office.state.record(event, now, None).unwrap();
    }
    // Pressure drops only the oldest envelope. Refuse a second deposit
    // while the first is the last envelope, so cleanup needs the resumable
    // mailbox finalizer. The second ID remains eligible after retirement.
    let state = Arc::get_mut(&mut pair.local.office.state).unwrap();
    state.set_limits_for_test(1, 0, 1 << 24, 0).unwrap();
    assert!(matches!(
        state.record(&second, now, None),
        Err(LogError::RelayCapacityUnavailable)
    ));
    state
        .maintenance_step_at(now, RelayMaintenanceBudget::tiny())
        .unwrap();
    assert!(state.next_work_at(now).unwrap().pending_retirement);
    state.set_limits_for_test(100, 0, 1 << 24, 0).unwrap();
    prepare(&pair.local.office);
    prepare(&pair.remote.office);
    assert_eq!(pair_round(&pair).await.unwrap(), 1);
    assert!(
        pair.local
            .office
            .durable_have(&healthy.conversation_id, &healthy.id)
            .unwrap()
    );
    let state = &pair.local.office.state;
    assert!(state.next_work_at(now).unwrap().pending_retirement);
    prepare(&pair.local.office);
    assert_eq!(pair_round(&pair).await.unwrap(), 0);
    assert!(state.next_work_at(now).unwrap().pending_retirement);
    // The omitted mailbox must still be compared once reclamation is done.
    for _ in 0..16 {
        if !state.next_work_at(now).unwrap().pending_retirement {
            break;
        }
        state
            .maintenance_step_at(now, RelayMaintenanceBudget::default())
            .unwrap();
    }
    assert!(!state.next_work_at(now).unwrap().pending_retirement);
    prepare(&pair.local.office);
    assert_eq!(pair_round(&pair).await.unwrap(), 1);
    assert!(
        !pair
            .local
            .office
            .durable_have(&first.conversation_id, &first.id)
            .unwrap()
    );
    assert!(
        pair.local
            .office
            .durable_have(&second.conversation_id, &second.id)
            .unwrap()
    );
}

#[tokio::test]
async fn reusable_exchange_defers_an_append_between_inventory_pages() {
    use super::conditional_tests::pair_fixture_with_mailboxes;
    use std::future::poll_fn;

    let pair = pair_fixture_with_mailboxes(0);
    let author = DeviceIdentity::generate();
    let mut mailboxes = std::array::from_fn::<_, 2, _>(|_| {
        let receiver = DeviceIdentity::generate();
        (opaque_event(1, &author, &receiver), receiver)
    });
    mailboxes.sort_by_key(|(event, _)| *event.conversation_id.as_bytes());
    let late = opaque_event(2, &author, &mailboxes[1].1);
    for endpoint in [&pair.local, &pair.remote] {
        for (event, _) in &mailboxes {
            endpoint
                .office
                .state
                .record(event, unix_now(), None)
                .unwrap();
        }
        prepare(&endpoint.office);
    }
    // Put the two eligible mailboxes in adjacent raw slices.
    pad_nonfederated_keys(&pair.local.office, IDS_PER_PAGE as u32 - 1);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let expected = pair.server.public();
    let remote = pair.remote.clone();
    let task = tokio::spawn(async move {
        let channel = SecureChannel::accept(listener.accept().await.unwrap().0, &pair.server)
            .await
            .unwrap();
        remote
            .serve_connection_checked(channel, None)
            .await
            .unwrap();
    });
    let mut connection = FederationConnection::default();
    let state = &pair.local.office.state;
    {
        let mut round = std::pin::pin!(pair.local.sync_with_relay_reusing(
            addr,
            &pair.client,
            &expected,
            &mut connection
        ));
        let mut appended = false;
        let result = poll_fn(|cx| {
            let result = round.as_mut().poll(cx);
            // Insert at the normal page yield, without racing the socket
            // or holding any guard across a poll.
            if !appended
                && state
                    .profile()
                    .database()
                    .read(|c| {
                        Ok(c.query_row(
                            "SELECT EXISTS(SELECT 1 FROM relay_federation_local_entries)",
                            [],
                            |r| r.get::<_, bool>(0),
                        )?)
                    })
                    .unwrap()
            {
                state.record(&late, unix_now(), None).unwrap();
                appended = true;
            }
            result
        })
        .await;
        assert!(appended);
        assert_eq!(result.unwrap(), 0);
    }
    let delivered = || {
        pair.remote
            .office
            .durable_have(&late.conversation_id, &late.id)
            .unwrap()
    };
    assert!(connection.is_connected() && connection.deferred_mailboxes());
    assert!(!delivered());
    prepare(&pair.local.office);
    assert_eq!(
        pair.local
            .sync_with_relay_reusing(addr, &pair.client, &expected, &mut connection)
            .await
            .unwrap(),
        1
    );
    assert!(delivered() && !connection.deferred_mailboxes());
    drop(connection);
    task.await.unwrap();
}

// Selector-only rows skipped before repository eligibility/body lookup.
fn pad_nonfederated_keys(office: &IndexedPostOffice, count: u32) {
    office.state.profile().database().transaction(|c| {
        let mut q=c.prepare("INSERT INTO relay_mailboxes(domain,conversation,first_seen,touched) VALUES(?1,?2,?3,?3)")?;
        let now = unix_now().to_be_bytes();
        for n in 0..count {
            let mut key=[0u8;32]; key[28..].copy_from_slice(&n.to_be_bytes());
            q.execute(rusqlite::params![crate::storage::profile::context::RELAY_ARRIVALS.as_slice(),key.as_slice(),now.as_slice()])?;
        } Ok(())
    }).unwrap();
}

#[tokio::test]
async fn three_hundred_raw_empty_slices_emit_one_actual_terminal_frame() {
    let (_root, mut office) = compatible_office();
    let signer = DeviceIdentity::generate();
    let event = Event::new(
        &signer,
        mailbox(1),
        1,
        vec![],
        1,
        1,
        crate::eventlog::EventKind::Message,
        vec![42],
    );
    office.ingest(event).unwrap();
    prepare(&office);
    pad_nonfederated_keys(&office, 300 * IDS_PER_PAGE as u32);
    let endpoint = IndexedRelayEndpoint::new(office.clone(), None, None);
    let owner = SessionOwner::begin(
        office.state.profile().clone(),
        Direction::Outbound,
        unix_now(),
        Instant::now(),
    )
    .unwrap();
    let lease = owner.lease();
    let view = office.state.inventory_view_at(unix_now()).unwrap();
    let (mut tx, mut rx) = channels().await;
    let receive = tokio::spawn(async move { decode_page(&rx.recv().await.unwrap()).unwrap() });
    assert!(
        !endpoint
            .send_inventory(&mut tx, &lease, &view)
            .await
            .unwrap()
    );
    let (entries, last) = receive.await.unwrap();
    assert_eq!(entries.len(), 1);
    assert!(last);
    office
        .state
        .profile()
        .database()
        .read(|c| {
            let row: (i64, i64) = c.query_row(
                "SELECT local_pages,local_framed_entries FROM relay_federation_sessions",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            assert_eq!(row, (1, 1));
            Ok(())
        })
        .unwrap();
}
#[tokio::test]
async fn global_staging_pressure_fails_actual_receive_without_partial_reservation() {
    let (_root, office) = office(DeviceIdentity::generate());
    let owner = SessionOwner::begin(
        office.state.profile().clone(),
        Direction::Inbound,
        unix_now(),
        Instant::now(),
    )
    .unwrap();
    let lease = owner.lease();
    office
        .state
        .profile()
        .database()
        .transaction(|c| {
            c.execute(
                "UPDATE relay_federation_runtime SET staged_rows=262144,staged_bytes=50332672",
                [],
            )?;
            Ok(())
        })
        .unwrap();
    let (mut tx, mut rx) = channels().await;
    tx.send(&encode_page(&[staged(1)], true).unwrap())
        .await
        .unwrap();
    assert!(matches!(
        receive_inventory(&mut rx, &lease).await.unwrap_err(),
        IndexedRelayError::Store(LogError::RelayCapacityUnavailable)
    ));
    office
        .state
        .profile()
        .database()
        .read(|c| {
            let row: (i64, i64) = c.query_row(
                "SELECT receive_pages,row_charge FROM relay_federation_sessions",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            assert_eq!(row, (0, 0));
            Ok(())
        })
        .unwrap();
}
#[tokio::test]
async fn one_endpoint_have_gate_is_shared_by_clones_and_actual_rounds() {
    let (_a, mut a) = office(DeviceIdentity::generate());
    let (_b, mut b) = office(DeviceIdentity::generate());
    let author = DeviceIdentity::generate();
    let recipient = DeviceIdentity::generate();
    let first = opaque_event(1, &author, &recipient);
    let second = opaque_event(2, &author, &recipient);
    a.ingest(first.clone()).unwrap();
    b.ingest(second.clone()).unwrap();
    prepare(&a);
    prepare(&b);
    let client = DeviceIdentity::generate();
    let server = DeviceIdentity::generate();
    let expected = server.public();
    let endpoint = IndexedRelayEndpoint::new(a.clone(), None, None);
    let clone = endpoint.clone();
    let mut permits: Vec<_> = (0..4).map(|_| clone.budget.try_admit().unwrap()).collect();
    assert!(endpoint.budget.try_admit().is_err());
    let remote = IndexedRelayEndpoint::new(
        b.clone(),
        None,
        Some(IndexedRelayTrust::Pinned(Arc::new(HashSet::from([client
            .public()
            .user_id()])))),
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let task = tokio::spawn(async move {
        for _ in 0..2 {
            let channel = SecureChannel::accept(listener.accept().await.unwrap().0, &server)
                .await
                .unwrap();
            let _ = remote.serve_connection(channel, None).await;
        }
    });
    assert!(
        endpoint
            .sync_with_relay(addr, &client, &expected)
            .await
            .unwrap_err()
            .contains("resources unavailable")
    );
    assert_eq!(
        a.state.federation_cursor(&expected),
        Some(first.conversation_id)
    );
    drop(permits.pop());
    prepare(&a);
    prepare(&b);
    assert_eq!(
        clone
            .sync_with_relay(addr, &client, &expected)
            .await
            .unwrap(),
        1
    );
    task.await.unwrap();
    assert!(a.durable_have(&second.conversation_id, &second.id).unwrap());
}
#[tokio::test]
async fn slow_trusted_inventory_cannot_renew_deadline_or_block_healthy_edge() {
    let (_root, office) = office(DeviceIdentity::generate());
    prepare(&office);
    let (mut slow, server) = channels().await;
    let slow_id = server.peer_identity().user_id();
    let healthy = DeviceIdentity::generate();
    let relay = DeviceIdentity::generate();
    let expected = relay.public();
    let endpoint = IndexedRelayEndpoint::new(
        office.clone(),
        None,
        Some(IndexedRelayTrust::Pinned(Arc::new(HashSet::from([
            slow_id,
            healthy.public().user_id(),
        ])))),
    );
    let slow_endpoint = endpoint.clone();
    let slow_task = tokio::spawn(async move { slow_endpoint.serve_connection(server, None).await });
    slow.send(REQUEST_V4).await.unwrap();
    send_presence_pages(&mut slow, None, presence_limit(REQUEST_V4), true, true)
        .await
        .unwrap();
    slow.send(&encode_page(&[staged(9)], false).unwrap())
        .await
        .unwrap();
    loop {
        let received: i64 = office
            .state
            .profile()
            .database()
            .read(|c| {
                Ok(c.query_row(
                    "SELECT COALESCE(sum(receive_pages),0) FROM relay_federation_sessions",
                    [],
                    |r| r.get(0),
                )?)
            })
            .unwrap();
        if received == 1 {
            break;
        }
        tokio::task::yield_now().await;
    }
    let (_healthy_root, healthy_office) = office_fixture_for_empty();
    prepare(&healthy_office);
    let outgoing = IndexedRelayEndpoint::new(healthy_office, None, None);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let healthy_endpoint = endpoint.clone();
    let healthy_task = tokio::spawn(async move {
        let channel = SecureChannel::accept(listener.accept().await.unwrap().0, &relay)
            .await
            .unwrap();
        healthy_endpoint.serve_connection(channel, None).await
    });
    assert_eq!(
        outgoing
            .sync_with_relay(addr, &healthy, &expected)
            .await
            .unwrap(),
        0
    );
    healthy_task.await.unwrap().unwrap();
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(29)).await;
    slow.send(&encode_page(&[], false).unwrap()).await.unwrap();
    tokio::task::yield_now().await;
    tokio::time::advance(Duration::from_secs(2)).await;
    assert!(
        slow_task
            .await
            .unwrap()
            .unwrap_err()
            .contains("deadline exceeded")
    );
    while crate::postoffice::storage::federation::cleanup_step(office.state.profile(), unix_now())
        .unwrap()
    {}
    office
        .state
        .profile()
        .database()
        .read(|c| {
            let rows: i64 = c.query_row(
                "SELECT session_rows FROM relay_federation_runtime",
                [],
                |r| r.get(0),
            )?;
            assert_eq!(rows, 0);
            Ok(())
        })
        .unwrap();
}
fn office_fixture_for_empty() -> (tempfile::TempDir, IndexedPostOffice) {
    office(DeviceIdentity::generate())
}
#[tokio::test]
async fn cancelling_actual_exchange_revokes_authority_and_cleanup_releases_charge() {
    let (_root, office) = office(DeviceIdentity::generate());
    prepare(&office);
    let (mut client, server) = channels().await;
    let endpoint = IndexedRelayEndpoint::new(
        office.clone(),
        None,
        Some(IndexedRelayTrust::Pinned(Arc::new(HashSet::from([server
            .peer_identity()
            .user_id()])))),
    );
    let task = tokio::spawn(async move { endpoint.serve_connection(server, None).await });
    client.send(REQUEST_V4).await.unwrap();
    send_presence_pages(&mut client, None, presence_limit(REQUEST_V4), true, true)
        .await
        .unwrap();
    client
        .send(&encode_page(&[staged(7)], false).unwrap())
        .await
        .unwrap();
    loop {
        let rows: i64 = office
            .state
            .profile()
            .database()
            .read(|c| {
                Ok(c.query_row(
                    "SELECT staged_rows FROM relay_federation_runtime",
                    [],
                    |r| r.get(0),
                )?)
            })
            .unwrap();
        if rows == 1 {
            break;
        }
        tokio::task::yield_now().await;
    }
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());
    while crate::postoffice::storage::federation::cleanup_step(office.state.profile(), unix_now())
        .unwrap()
    {}
    office
        .state
        .profile()
        .database()
        .read(|c| {
            let (rows, bytes): (i64, i64) = c.query_row(
                "SELECT staged_rows,staged_bytes FROM relay_federation_runtime",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            assert_eq!((rows, bytes), (0, 0));
            Ok(())
        })
        .unwrap();
}
#[tokio::test]
async fn invalid_approved_network_cannot_disclose_metadata_or_fall_back_to_pins() {
    use crate::postoffice::network::{NetworkMembership, NetworkPolicy, RelayNetwork};
    let (_a, a) = office(DeviceIdentity::generate());
    let (_b, b) = office(DeviceIdentity::generate());
    prepare(&a);
    let client = DeviceIdentity::generate();
    let server = DeviceIdentity::generate();
    let expected = server.public();
    let authority = DeviceIdentity::generate();
    let other_authority = DeviceIdentity::generate();
    let now = unix_now();
    let client_network = RelayNetwork::new(
        NetworkPolicy::new(authority.public().ed25519_pub),
        NetworkMembership::issue(
            &authority,
            &client.public().user_id(),
            now,
            Duration::from_secs(3600),
        )
        .unwrap(),
        &client.public(),
        now,
    )
    .unwrap();
    let server_network = RelayNetwork::new(
        NetworkPolicy::new(other_authority.public().ed25519_pub),
        NetworkMembership::issue(
            &other_authority,
            &server.public().user_id(),
            now,
            Duration::from_secs(3600),
        )
        .unwrap(),
        &server.public(),
        now,
    )
    .unwrap();
    let endpoint =
        IndexedRelayEndpoint::new(a, None, Some(IndexedRelayTrust::Network(client_network)));
    let remote = IndexedRelayEndpoint::new(
        b.clone(),
        Some(FederationDirectory::new()),
        Some(IndexedRelayTrust::Network(server_network)),
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let task = tokio::spawn(async move {
        let channel = SecureChannel::accept(listener.accept().await.unwrap().0, &server)
            .await
            .unwrap();
        assert!(remote.serve_connection(channel, None).await.is_err());
        // A retry would reconnect to this still-bound socket. No failed network
        // authorization may restart the legacy pin-only federation protocol.
        assert!(
            tokio::time::timeout(Duration::from_millis(50), listener.accept())
                .await
                .is_err()
        );
    });
    assert!(
        endpoint
            .sync_with_relay(addr, &client, &expected)
            .await
            .is_err()
    );
    task.await.unwrap();
    b.state
        .profile()
        .database()
        .read(|c| {
            let phase: i64 =
                c.query_row("SELECT phase FROM relay_digest_preparation", [], |r| {
                    r.get(0)
                })?;
            let rows: i64 = c.query_row(
                "SELECT session_rows FROM relay_federation_runtime",
                [],
                |r| r.get(0),
            )?;
            assert_eq!((phase, rows), (0, 0));
            Ok(())
        })
        .unwrap();
}

#[tokio::test]
async fn ordinary_opaque_client_uses_sql_endpoint_without_full_inventory_preparation() {
    let (_root, mut office) = office(DeviceIdentity::generate());
    let author = DeviceIdentity::generate();
    let recipient = DeviceIdentity::generate();
    let first = opaque_event(1, &author, &recipient);
    let second = opaque_event(2, &author, &recipient);
    office.ingest(first.clone()).unwrap();
    let endpoint = IndexedRelayEndpoint::new(office.clone(), None, None);
    let (mut client, server) = channels().await;
    let task = tokio::spawn(async move { endpoint.serve_connection(server, None).await });
    let mut log = crate::eventlog::EventLog::default();
    log.append(second.clone()).unwrap();
    let store = Mutex::new(log);
    request_round(&mut client, &store, first.conversation_id)
        .await
        .unwrap();
    drop(client);
    task.await.unwrap().unwrap();
    assert!(
        office
            .durable_have(&second.conversation_id, &second.id)
            .unwrap()
    );
    assert_eq!(store.lock().unwrap().get(&first.id), Some(&first));
    office
        .state
        .profile()
        .database()
        .read(|c| {
            let phase: i64 =
                c.query_row("SELECT phase FROM relay_digest_preparation", [], |r| {
                    r.get(0)
                })?;
            assert_eq!(
                phase, 0,
                "ordinary scoped sync never starts full inventory discovery"
            );
            Ok(())
        })
        .unwrap();
}

#[test]
fn preparation_miss_is_a_typed_local_outcome_before_version_negotiation() {
    let (_root, office) = office(DeviceIdentity::generate());
    let endpoint = IndexedRelayEndpoint::new(office, None, None);
    let error = endpoint.prepared().unwrap_err();
    assert_eq!(format!("{error:?}"), "PreparationPending");
}

#[tokio::test]
async fn local_commit_fault_before_connect_keeps_typed_primary_and_cannot_downgrade() {
    let (_root, office) = office(DeviceIdentity::generate());
    prepare(&office);
    office.state.profile().database().read(|c| {
        c.execute_batch("CREATE TEMP TABLE endpoint_fault_parent(id INTEGER PRIMARY KEY); CREATE TEMP TABLE endpoint_fault_child(id INTEGER REFERENCES endpoint_fault_parent(id) DEFERRABLE INITIALLY DEFERRED); CREATE TEMP TRIGGER endpoint_commit_fault AFTER INSERT ON relay_federation_sessions BEGIN INSERT INTO endpoint_fault_child VALUES(1); END;")?;Ok(())
    }).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = IndexedRelayEndpoint::new(office.clone(), None, None);
    let error = endpoint
        .sync_with_relay_checked(
            listener.local_addr().unwrap(),
            &DeviceIdentity::generate(),
            &DeviceIdentity::generate().public(),
        )
        .await
        .unwrap_err();
    assert!(!error.is_local_retry());
    assert!(matches!(
        error,
        IndexedRelayError::Store(LogError::Database(_))
    ));
    assert!(office.requires_reopen());
    assert!(
        tokio::time::timeout(Duration::from_millis(20), listener.accept())
            .await
            .is_err(),
        "local COMMIT failure must not open or retry any wire version"
    );
}

mod call_fixture;

#[tokio::test]
async fn relay_call_crosses_trusted_offices_and_only_registered_recipients_fetch_it() {
    for (network_mode, transit) in [(false, false), (true, false), (false, true), (true, true)] {
        call_fixture::with_site_services(
            network_mode,
            None,
            false,
            transit,
            async |[caller, callee], _| {
                let mut incoming = callee.take_call_signal_receiver().unwrap();
                let mut returning = caller.take_call_signal_receiver().unwrap();
                let offer = br#"{"kind":"offer"}"#;
                let answer = br#"{"kind":"answer"}"#;
                caller
                    .send_call_signal(&callee.user_id(), offer)
                    .await
                    .unwrap();
                callee.refresh_bridge_directory().await;
                let packet = incoming.try_recv().unwrap();
                assert_eq!(
                    (packet.from, packet.payload),
                    (caller.user_id(), offer.to_vec())
                );
                callee
                    .send_call_signal(&caller.user_id(), answer)
                    .await
                    .unwrap();
                caller.refresh_bridge_directory().await;
                let packet = returning.try_recv().unwrap();
                assert_eq!(
                    (packet.from, packet.payload),
                    (callee.user_id(), answer.to_vec())
                );
                caller
                    .send_call_signal(&callee.user_id(), offer)
                    .await
                    .unwrap();
                callee.set_relay_calls_enabled(false);
                callee.refresh_bridge_directory().await;
                assert!(incoming.try_recv().is_err());
                assert!(
                    caller
                        .send_call_signal(&callee.user_id(), offer)
                        .await
                        .is_err()
                );
            },
        )
        .await;
    }
}

#[tokio::test]
async fn turn_issuer_checks_the_noise_device_before_releasing_credentials() {
    let enrolled = DeviceIdentity::generate();
    let stranger = DeviceIdentity::generate();
    let signer = Arc::new(DeviceIdentity::generate());
    let (root, db) = office(DeviceIdentity::generate());
    let config = root.path().join("turn.json");
    std::fs::write(
        &config,
        serde_json::json!({
            "shared_secret":"abcdefghijklmnopqrstuvwxyz012345",
            "allowed_devices":[enrolled.public().user_id()],
            "urls":["turn:office.test:3478"]
        })
        .to_string(),
    )
    .unwrap();
    let endpoint = IndexedRelayEndpoint::new(db, None, None)
        .with_turn_issuer(&config)
        .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let expected = signer.public();
    let server = tokio::spawn(async move {
        for _ in 0..2 {
            let (stream, _) = listener.accept().await.unwrap();
            let channel = SecureChannel::accept(stream, &signer).await.unwrap();
            endpoint
                .serve_connection_checked(channel, None)
                .await
                .unwrap();
        }
    });
    for (device, allowed) in [(stranger, false), (enrolled, true)] {
        let stream = TcpStream::connect(address).await.unwrap();
        let mut channel = SecureChannel::connect(stream, &device, Some(&expected))
            .await
            .unwrap();
        channel
            .send(crate::postoffice::turn::REQUEST)
            .await
            .unwrap();
        let response = channel.recv().await.unwrap();
        if allowed {
            let json: serde_json::Value = serde_json::from_slice(&response).unwrap();
            assert_eq!(json[0]["urls"][0], "turn:office.test:3478");
            assert!(
                json[0]["username"]
                    .as_str()
                    .unwrap()
                    .ends_with(&device.public().user_id())
            );
        } else {
            assert_eq!(response, crate::postoffice::turn::DENIED);
        }
    }
    server.await.unwrap();
}

#[tokio::test]
async fn conference_office_enforces_noise_enrollment_and_control_socket_lifetime() {
    use crate::{
        postoffice::conference,
        voice_fanout::{self, Capability},
    };
    let enrolled = DeviceIdentity::generate();
    let stranger = DeviceIdentity::generate();
    let signer = Arc::new(DeviceIdentity::generate());
    let (root, db) = office(DeviceIdentity::generate());
    let config = root.path().join("conference.json");
    std::fs::write(
        &config,
        serde_json::json!({"bind_ip":"127.0.0.1","allowed_devices":[enrolled.user_id()]})
            .to_string(),
    )
    .unwrap();
    let endpoint = IndexedRelayEndpoint::new(db, None, None)
        .with_conference_config(&config)
        .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let expected = signer.public();
    let server = tokio::spawn(async move {
        for _ in 0..3 {
            let stream = listener.accept().await.unwrap().0;
            let channel = SecureChannel::accept(stream, &signer).await.unwrap();
            endpoint
                .serve_connection_checked(channel, None)
                .await
                .unwrap();
        }
    });
    let connect = async |device: &DeviceIdentity| {
        let stream = TcpStream::connect(addr).await.unwrap();
        SecureChannel::connect(stream, device, Some(&expected))
            .await
            .unwrap()
    };
    let request = |upstream| {
        let mut message = conference::PREFIX.to_vec();
        message.extend(
            serde_json::to_vec(&conference::Request {
                listeners: 1,
                upstream,
            })
            .unwrap(),
        );
        message
    };
    for (peer, req) in [
        (&stranger, request(None)),
        (
            &enrolled,
            request(Some(("127.0.0.1:1".parse().unwrap(), [0; 32]))),
        ),
    ] {
        let mut channel = connect(peer).await;
        channel.send(&req).await.unwrap();
        assert_eq!(channel.recv().await.unwrap(), conference::DENIED);
    }
    let mut channel = connect(&enrolled).await;
    channel.send(&request(None)).await.unwrap();
    let allocation: conference::Allocation =
        serde_json::from_slice(&channel.recv().await.unwrap()).unwrap();
    let socket = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
    socket.connect(allocation.addr).await.unwrap();
    let cap = Capability(allocation.listeners[0]);
    voice_fanout::bind_subscriber(&socket, &cap).await.unwrap();
    let packet = voice_fanout::publish_packet(
        &Capability(allocation.publisher),
        7,
        b"private conference audio",
    )
    .unwrap();
    socket.send(&packet).await.unwrap();
    let mut buf = [0; 256];
    let n = tokio::time::timeout(Duration::from_secs(2), socket.recv(&mut buf))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        voice_fanout::receive_packet(&cap, &buf[..n]),
        Some((7, b"private conference audio".as_slice()))
    );
    drop(channel);
    tokio::time::timeout(Duration::from_secs(2), server)
        .await
        .unwrap()
        .unwrap();
    tokio::net::UdpSocket::bind(allocation.addr)
        .await
        .expect("control EOF releases conference port");
}
