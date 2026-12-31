use super::*;
use crate::identity::{account::Account, device::DeviceIdentity};
use crate::postoffice::{IndexedPostOffice, federation::IndexedRelayEndpoint};
use crate::storage::profile::ProfileStorageLease;

use crate::transport::SecureChannel;
async fn connect(
    node: &Node,
    relay: &DeviceIdentity,
    office: IndexedPostOffice,
) -> (
    SecureChannel<tokio::net::TcpStream>,
    tokio::task::JoinHandle<()>,
) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let keys = relay.secret_bytes();
    let endpoint = IndexedRelayEndpoint::new(office, None, None);
    let task = tokio::spawn(async move {
        let identity = DeviceIdentity::from_secret_bytes(keys.0, keys.1);
        let (socket, _) = listener.accept().await.unwrap();
        let channel = SecureChannel::accept(socket, &identity).await.unwrap();
        endpoint
            .serve_connection_checked(channel, None)
            .await
            .unwrap();
    });
    let socket = tokio::net::TcpStream::connect(address).await.unwrap();
    let channel = SecureChannel::connect(socket, &node.identity, Some(&relay.public()))
        .await
        .unwrap();
    (channel, task)
}
async fn join(task: tokio::task::JoinHandle<()>) {
    tokio::time::timeout(std::time::Duration::from_secs(10), task)
        .await
        .expect("relay owner did not close")
        .unwrap();
}

#[tokio::test]
async fn phone_mailbox_without_presence_imports_once_after_restart() {
    use crate::eventlog::sync::network::NetworkSyncStore;
    use crate::node::{
        AccountDevice, SyncCategory, conversation::dm_conversation_id, dm_envelope::DmEnvelope,
        message::MessageBody,
    };
    let dir = tempfile::tempdir().unwrap();
    let relay_dir = tempfile::tempdir().unwrap();
    let account = Account::generate();
    let secret = account.secret_bytes();
    let identity = DeviceIdentity::generate();
    let keys = identity.secret_bytes();
    let phone = DeviceIdentity::generate();
    let proof = crate::discovery::Announce::new_with_account(
        &DeviceIdentity::generate(),
        &Account::generate(),
        "Peer",
        47475,
    );
    let open = || {
        let (node, _, _) = super::super::test_support::node_with_files(
            dir.path(),
            DeviceIdentity::from_secret_bytes(keys.0, keys.1),
            Account::from_secret_bytes(secret),
            &proof,
        );
        node.set_post_office_enabled(true);
        node.set_post_office_permissions(false, true);
        node.set_bridge_discovery_enabled(true);
        node
    };
    let pc = open();
    pc.account_devices
        .lock()
        .unwrap()
        .insert(AccountDevice {
            public: phone.public(),
            certificate: account.certify(&phone.public().ed25519_pub),
        })
        .unwrap();
    let pc_public = pc.identity.public();
    drop(pc);
    let contact = "d".repeat(32);
    let body = DmEnvelope::new(
        account.account_id(),
        contact.clone(),
        [7; 32],
        MessageBody::new(b"sent on phone".to_vec(), None).encode(),
    )
    .encode();
    let phone_dir = tempfile::tempdir().unwrap();
    let (sender, _, _) = super::super::test_support::node_with_files(
        phone_dir.path(),
        phone,
        Account::from_secret_bytes(secret),
        &proof,
    );
    let wire = sender
        .dm_ratchet
        .lock()
        .unwrap()
        .encrypt(&sender.identity, &pc_public, &body)
        .unwrap();
    let event = Event::new(
        &sender.identity,
        dm_conversation_id(&pc_public, &sender.identity.public()),
        1,
        vec![],
        1,
        100,
        EventKind::Message,
        wire,
    );
    let mailbox = RelayMailbox::federated(&sender.identity, &pc_public).unwrap();
    let mut office = IndexedPostOffice::open_with_lease(
        ProfileStorageLease::acquire(relay_dir.path()).unwrap(),
        &relay_dir.path().join("relay.log"),
        "pw",
        DeviceIdentity::generate(),
    )
    .unwrap();
    office.ingest(mailbox.wrap(&event).unwrap()).unwrap();
    let other = sender.identity.public();
    drop(sender);
    let relay = DeviceIdentity::generate();
    let pc = open();
    assert!(pc.historical_author(&other.ed25519_pub).is_none());
    assert!(pc.certified_sibling(&other));
    // A local overrun before the GET must leave the entry for the next
    // connection, without doing network work on an expired turn.
    pc.set_device_sync_category(SyncCategory::History, true)
        .unwrap();
    let before = office.state.body_read_counts();
    let (mut stalled, task) = connect(&pc, &relay, office.clone()).await;
    let allowance = std::time::Duration::from_secs(5);
    // The first incremental turn yields before any bytes leave the socket.
    // Expiring while parked here must not cool down the relay.
    {
        let budget = DrainBudget::new(allowance);
        budget.set_phase(DrainPhase::History);
        let mut attempt =
            std::pin::pin!(budget.run(pc.receive_sibling_history(&mut stalled, &other, &budget)));
        assert!(futures_util::poll!(&mut attempt).is_pending());
        assert_eq!(budget.phase(), DrainPhase::Turn);
        tokio::time::pause();
        tokio::time::advance(allowance).await;
        tokio::time::resume();
        assert!(matches!(attempt.await, Err(DrainExpiry::LocalTurn)));
    }
    let budget = DrainBudget::new(allowance);
    incremental::EXPIRE_PREPARATION.set(Some(DrainPhase::Entry));
    let result = pc
        .receive_sibling_history(&mut stalled, &other, &budget)
        .await;
    drop(stalled);
    join(task).await;
    assert_eq!(incremental::EXPIRE_PREPARATION.get(), None);
    assert_eq!(budget.phase(), DrainPhase::Entry);
    assert_eq!(
        office.state.body_read_counts(),
        before,
        "expired sibling GET"
    );
    assert!(matches!(
        result,
        Err(crate::node::session::SessionError::ResourceUnavailable)
    ));
    let (mut client, server) = connect(&pc, &relay, office).await;
    for enabled in [false, true, true] {
        pc.set_device_sync_category(SyncCategory::History, enabled)
            .unwrap();
        let budget = DrainBudget::new(allowance);
        let initial = *budget.idle.lock().unwrap();
        pc.receive_sibling_history(&mut client, &other, &budget)
            .await
            .unwrap();
        assert_eq!(*budget.idle.lock().unwrap(), initial);
        let history = pc.account_history(&contact, 10).unwrap();
        assert_eq!(history.len(), usize::from(enabled));
    }
    drop(client);
    join(server).await;
}

#[tokio::test]
async fn incremental_unfinished_upload_survives_fifth_scope_pressure() {
    Box::pin(tokio::time::timeout(std::time::Duration::from_secs(90), async {
        let directory = tempfile::tempdir().unwrap();
        let remote = DeviceIdentity::generate();
        let proof = crate::discovery::Announce::new_with_account(
            &remote, &Account::generate(), "Remote", 47475);
        let (node, _, _) = super::super::test_support::node_with_files(
            directory.path(), DeviceIdentity::generate(), Account::generate(), &proof);
        node.cached_peer_snapshot_async().await.unwrap();
        node.set_post_office_permissions(true, true);
        let conversation = super::super::conversation::dm_conversation_id(
            &node.identity.public(), &remote.public());
        let mut expected_inner = std::collections::BTreeSet::new();
        for seq in 1..=128 {
            let event = Event::new(
                &node.identity, conversation, seq, vec![], seq, 0,
                EventKind::Message, vec![7; 32],
            );
            expected_inner.insert(event.id);
            node.log.lock().unwrap().append_durable(event).unwrap();
        }
        let roots: Vec<_> = (0..5).map(|_| tempfile::tempdir().unwrap()).collect();
        let relays: Vec<_> = roots.iter().map(|root| {
            let relay = DeviceIdentity::generate();
            let office = IndexedPostOffice::open_with_lease(
                ProfileStorageLease::acquire(root.path()).unwrap(),
                &root.path().join("relay.log"), "pw", DeviceIdentity::generate(),
            ).unwrap();
            (relay, office)
        }).collect();
        // End each real round at the same bounded preparation boundary. Source
        // and authority stay unchanged, unlike the invalidated-partial control.
        for (relay, office) in relays.iter().take(4) {
            let (mut channel, task) = connect(&node, relay, office.clone()).await;
            let mailbox = RelayMailbox::federated(&node.identity, &remote.public()).unwrap();
            let mut progress = OpaqueMailboxProgress::new(
                &relay.public(), &remote.public(), Some(conversation), mailbox);
            for _ in 0..2 {
                assert!(!node.advance_opaque_mailbox(&mut channel, &mut progress).await.unwrap());
            }
            assert!(office.mailbox_delta_page(&progress.mailbox.id(), None, 128).unwrap().ids.is_empty());
            drop(progress);
            drop(channel);
            join(task).await;
        }
        let database = node.storage.database();
        let active_ids = || database.read(|c| {
            let mut q = c.prepare("SELECT id FROM participant_work.participant_sync_views WHERE retired=0 ORDER BY id")?;
            Ok(q.query_map([], |r| r.get::<_, Vec<u8>>(0))?.collect::<Result<Vec<_>, _>>()?)
        }).unwrap();
        let unfinished = active_ids();
        assert_eq!(unfinished.len(), 4, "fixture must own four unfinished SQL selections");
        // Observe actual selection creation, even if later cleanup deletes the
        // original row. This connection-local fixture records no SQL payloads.
        database.read(|c| {
            c.execute_batch("CREATE TEMP TABLE observed_upload_creations(id BLOB PRIMARY KEY);
                CREATE TEMP TRIGGER observe_upload_creation AFTER INSERT ON participant_work.participant_sync_views
                BEGIN INSERT INTO observed_upload_creations VALUES(NEW.id); END;")?;
            Ok(())
        }).unwrap();
        let creations = || database.read(|c| Ok(c.query_row(
            "SELECT count(*) FROM temp.observed_upload_creations", [], |r| r.get::<_, i64>(0))?)).unwrap();
        let changes = database.read(|c| Ok(c.total_changes())).unwrap();
        let commits = database.successful_write_commits();
        let (relay, office) = &relays[4];
        let (mut channel, task) = connect(&node, relay, office.clone()).await;
        let mailbox = RelayMailbox::federated(&node.identity, &remote.public()).unwrap();
        let mut progress = OpaqueMailboxProgress::new(
            &relay.public(), &remote.public(), Some(conversation), mailbox);
        let admission = node.advance_opaque_mailbox(&mut channel, &mut progress).await;
        drop(progress);
        drop(channel);
        join(task).await;
        assert!(matches!(admission, Err(crate::node::session::SessionError::ResourceUnavailable)),
            "fifth scope must defer rather than evict unchanged unfinished preparation: {admission:?}");
        assert_eq!(active_ids(), unfinished, "pressure must preserve admitted SQL selection identities");
        assert_eq!(creations(), 0, "pressure must not create replacement selections");
        assert_eq!(database.read(|c| Ok(c.total_changes())).unwrap(), changes,
            "deferred admission must not write retirement or replacement rows");
        assert_eq!(database.successful_write_commits(), commits);

        // Receiving is independent of the four unfinished history owners.
        // A fresh authenticated consent echo exercises GET and real Decision
        // processing without mutating those captured history/authority inputs.
        let (relay, office) = &relays[4];
        let mailbox = RelayMailbox::federated(&node.identity, &remote.public()).unwrap();
        let consent = super::super::file_consent::Decision {
            file: ConversationId::new([219; 32]),
            manifest: EventId::new([220; 32]),
            sender: remote.public(),
            recipient: node.identity.public(),
            sender_account: proof.account_id(),
            recipient_account: node.account_id(),
            decision: crate::node::ReceiveDecision::Accepted,
            completion: None,
        }.event(&node.identity, 1).unwrap();
        let outer = mailbox.wrap(&consent).unwrap();
        let outer_id = outer.id;
        crate::eventlog::sync::network::NetworkSyncStore::ingest(&mut office.clone(), outer).unwrap();
        let reads = office.state.body_read_counts();
        let receive_mailbox_id = mailbox.id();
        let (mut channel, task) = connect(&node, relay, office.clone()).await;
        let received = node.opaque_mailbox_round_confirmed(&mut channel, &remote.public(),
            None, mailbox, None, MailboxIntent::Duplex).await;
        drop(channel);
        join(task).await;
        assert!(received.is_ok(), "protected uploads must not starve receive-only GET: {received:?}");
        assert_ne!(office.state.body_read_counts(), reads, "receive-only round must perform actual GET");
        assert!(node.consent_transport_seen(receive_mailbox_id, outer_id, &remote.public()).unwrap(),
            "receive-only GET must authenticate and process its Decision");
        assert!(!node.log.lock().unwrap().has(&consent.id).unwrap(),
            "transport classification must not manufacture retained custody");
        assert_eq!(active_ids(), unfinished, "receive processing must preserve four history selection owners");
        assert_eq!(creations(), 0, "receive-only admission must not construct HistoryUpload selections");

        // Two receive owners may be active; a third must defer until cancellation
        // releases a lane. No unbounded ephemeral fallback is acceptable.
        let mut receiving = Vec::new();
        for (relay, office) in relays.iter().take(2) {
            let (mut channel, task) = connect(&node, relay, office.clone()).await;
            let mailbox = RelayMailbox::federated(&node.identity, &remote.public()).unwrap();
            let mut progress = OpaqueMailboxProgress::new(&relay.public(), &remote.public(), None, mailbox);
            assert!(!node.advance_opaque_mailbox(&mut channel, &mut progress).await.unwrap());
            receiving.push((progress, channel, task));
        }
        let (relay, office) = &relays[2];
        let (mut channel, task) = connect(&node, relay, office.clone()).await;
        let mailbox = RelayMailbox::federated(&node.identity, &remote.public()).unwrap();
        let mut progress = OpaqueMailboxProgress::new(&relay.public(), &remote.public(), None, mailbox);
        let saturated = node.advance_opaque_mailbox(&mut channel, &mut progress).await;
        drop(progress);
        drop(channel);
        join(task).await;
        assert!(matches!(saturated, Err(crate::node::session::SessionError::ResourceUnavailable)),
            "a third busy receive scope must respect the two-owner bound: {saturated:?}");
        let (cancelled, channel, task) = receiving.pop().unwrap();
        drop(cancelled);
        drop(channel);
        join(task).await;
        let (mut channel, task) = connect(&node, relay, office.clone()).await;
        let mailbox = RelayMailbox::federated(&node.identity, &remote.public()).unwrap();
        let mut progress = OpaqueMailboxProgress::new(&relay.public(), &remote.public(), None, mailbox);
        assert!(!node.advance_opaque_mailbox(&mut channel, &mut progress).await.unwrap(),
            "cancelled receive work must release admission capacity");
        drop(progress);
        drop(channel);
        join(task).await;
        for (progress, channel, task) in receiving {
            drop(progress);
            drop(channel);
            join(task).await;
        }
        assert_eq!(active_ids(), unfinished);
        assert_eq!(creations(), 0);

        let (relay, office) = &relays[0];
        let (mut channel, task) = connect(&node, relay, office.clone()).await;
        let mailbox = RelayMailbox::federated(&node.identity, &remote.public()).unwrap();
        let mut progress = OpaqueMailboxProgress::new(
            &relay.public(), &remote.public(), Some(conversation), mailbox);
        assert!(!node.advance_opaque_mailbox(&mut channel, &mut progress).await.unwrap());
        assert_eq!(active_ids(), unfinished, "reacquisition must resume the same SQL cursor owner");
        let mut complete = false;
        for _ in 0..4096 {
            if node.advance_opaque_mailbox(&mut channel, &mut progress).await.unwrap() {
                complete = true;
                break;
            }
        }
        assert!(complete, "admitted work must finish under bounded continuation");
        assert_eq!(creations(), 0, "resuming unchanged work must not restart preparation");
        let mailbox_id = progress.mailbox.id();
        drop(progress);
        drop(channel);
        join(task).await;
        assert_eq!(office.mailbox_delta_page(&mailbox_id, None, 256).unwrap().ids.len(), 128);

        // A completed owner is now reclaimable; no fifth resident slot is needed.
        let (relay, office) = &relays[4];
        let (mut channel, task) = connect(&node, relay, office.clone()).await;
        let mailbox = RelayMailbox::federated(&node.identity, &remote.public()).unwrap();
        let mailbox_id = mailbox.id();
        node.opaque_mailbox_round_confirmed(&mut channel, &remote.public(),
            Some(conversation), mailbox, None, MailboxIntent::Duplex).await.unwrap();
        drop(channel);
        join(task).await;
        let page = office.mailbox_delta_page(&mailbox_id, None, 256).unwrap();
        assert_eq!(page.ids.len(), 129,
            "fifth relay must retain exactly 128 uploaded history wrappers plus its seeded consent wrapper");
        assert!(page.ids.contains(&outer_id), "receiving must not remove the relay's seeded consent wrapper");
        assert!(page.complete);
        let decoder = RelayMailbox::federated(&node.identity, &remote.public()).unwrap();
        let mut actual_inner = std::collections::BTreeSet::new();
        for ids in page.ids.chunks(32) {
            for outer in office.mailbox_delta_events(&mailbox_id, &page.cursor, ids,
                crate::transport::MAX_PLAINTEXT - 2048).unwrap()
            {
                actual_inner.insert(decoder.open(&outer).unwrap().id);
            }
        }
        expected_inner.insert(consent.id);
        assert_eq!(actual_inner, expected_inner,
            "fifth relay must contain every exact history event and the seeded consent, without substitutes");
        assert_eq!(creations(), 0, "the fifth scope must reuse the completed exact-principal selection");
        assert!((4..=6).contains(&node.opaque_upload_cache.lock().unwrap().observed_len()),
            "four history owners and at most two receive owners must remain bounded");
    })).await.expect("bounded upload admission failed to make progress");
}

#[tokio::test]
async fn incremental_receive_imported_identity_cursor_survives_reopen() {
    use crate::eventlog::sync::network::NetworkSyncStore;
    let directory = tempfile::tempdir().unwrap();
    let source = tempfile::tempdir().unwrap();
    let relay_directory = tempfile::tempdir().unwrap();
    let identity = DeviceIdentity::generate();
    let keys = identity.secret_bytes();
    let account = Account::generate();
    let account_key = account.secret_bytes();
    let remote = DeviceIdentity::generate();
    let remote_account = Account::generate();
    let proof =
        crate::discovery::Announce::new_with_account(&remote, &remote_account, "Remote", 47475);
    let recipient =
        crate::discovery::Announce::new_with_account(&identity, &account, "Recipient", 47476);
    let (sender, _, _) = super::super::test_support::node_with_files(
        source.path(),
        remote,
        remote_account,
        &recipient,
    );
    let (node, _, _) =
        super::super::test_support::node_with_files(directory.path(), identity, account, &proof);
    node.cached_peer_snapshot_async().await.unwrap();
    let path = source.path().join("identity.bin");
    std::fs::write(&path, b"durable identity cursor").unwrap();
    let (card, _) = sender
        .enqueue_file_to_account(&node.account_id(), &path, crate::file::FileKind::File)
        .await
        .unwrap();
    let original = sender
        .delivery
        .lock()
        .unwrap()
        .message(card)
        .unwrap()
        .destinations[0]
        .event
        .clone();
    node.log
        .lock()
        .unwrap()
        .append_durable(original.clone())
        .unwrap();
    node.process_file_events(original.conversation_id);
    let bundle = sender.file_message_identity_bundle(card).unwrap().unwrap();
    assert!(
        node.file_message_identities
            .lock()
            .unwrap()
            .bundle(original.id)
            .unwrap()
            .is_none()
    );
    node.set_post_office_permissions(false, true);
    let relay = DeviceIdentity::generate();
    let mailbox = RelayMailbox::federated(&node.identity, &proof.public()).unwrap();
    let mut office = IndexedPostOffice::open_with_lease(
        ProfileStorageLease::acquire(relay_directory.path()).unwrap(),
        &relay_directory.path().join("relay.log"),
        "pw",
        DeviceIdentity::generate(),
    )
    .unwrap();
    office.ingest(mailbox.wrap(&bundle).unwrap()).unwrap();
    let key = bincode::serialize(&(
        relay.public(),
        proof.public(),
        mailbox.id(),
        Option::<ConversationId>::None,
    ))
    .unwrap();
    exchange_receive_only(&node, office.clone(), &relay, &proof.public()).await;
    assert_eq!(
        node.file_message_identities
            .lock()
            .unwrap()
            .bundle(original.id)
            .unwrap()
            .unwrap(),
        bundle
    );
    assert!(!node.log.lock().unwrap().has(&bundle.id).unwrap());
    let cursor = node.mailbox_receive_cursor_for_test(&key, mailbox.id());
    assert!(cursor.is_some_and(|after| after > 0));
    let reads = office.state.body_read_counts();
    drop(node);
    let (node, _, _) = super::super::test_support::node_with_files(
        directory.path(),
        DeviceIdentity::from_secret_bytes(keys.0, keys.1),
        Account::from_secret_bytes(account_key),
        &proof,
    );
    node.cached_peer_snapshot_async().await.unwrap();
    node.set_post_office_permissions(false, true);
    assert_eq!(
        node.mailbox_receive_cursor_for_test(&key, mailbox.id()),
        cursor,
        "a fully imported durable identity must preserve receive progress across reopen"
    );
    exchange_receive_only(&node, office.clone(), &relay, &proof.public()).await;
    assert_eq!(
        office.state.body_read_counts(),
        reads,
        "resuming an imported identity cursor must not GET its control again"
    );
    assert!(!node.log.lock().unwrap().has(&bundle.id).unwrap());

    // A legacy active exchange must retain semantic progress even when the
    // optional durable cache is disabled. The identity owner remains durable.
    std::fs::write(
        directory.path().join("events.log.opaque-receive"),
        b"unavailable optional cache",
    )
    .unwrap();
    *node.opaque_receive_cache.lock().unwrap() =
        super::super::opaque_receive_cache::OpaqueReceiveCache::open(
            node.storage.clone(),
            &directory.path().join("events.log"),
            "pw",
            &node.identity.public(),
            &node.account_id(),
        );
    assert!(
        node.opaque_receive_cache
            .lock()
            .unwrap()
            .get_wrapper_hint(b"disabled-cache-probe")
            .is_err(),
        "fixture must disable optional durable hints"
    );
    let relay_keys = relay.secret_bytes();
    let endpoint = IndexedRelayEndpoint::new(office.clone(), None, None);
    let (client, server) = tokio::io::duplex(256 * 1024);
    let task = tokio::spawn(async move {
        let identity = DeviceIdentity::from_secret_bytes(relay_keys.0, relay_keys.1);
        let channel = crate::transport::SecureChannel::accept(server, &identity)
            .await
            .unwrap();
        endpoint
            .serve_connection_checked(channel, None)
            .await
            .unwrap();
    });
    let mut channel =
        crate::transport::SecureChannel::connect(client, &node.identity, Some(&relay.public()))
            .await
            .unwrap();
    let mut progress = OpaqueMailboxProgress::new(
        &relay.public(),
        &proof.public(),
        None,
        RelayMailbox::federated(&node.identity, &proof.public()).unwrap(),
    );
    progress.incremental = incremental::Mode::Legacy;
    let outer_id = mailbox.wrap(&bundle).unwrap().id;
    let mut classified_reads = None;
    let mut complete = false;
    for _ in 0..16 {
        complete = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            node.advance_opaque_mailbox(&mut channel, &mut progress),
        )
        .await
        .expect("legacy control exchange must remain bounded")
        .unwrap();
        if progress.processed_events.get(&outer_id) == Some(&ProcessedWrapper::DurableSemantic) {
            classified_reads.get_or_insert_with(|| office.state.body_read_counts());
        }
        if complete {
            break;
        }
    }
    drop(channel);
    tokio::time::timeout(std::time::Duration::from_secs(5), task)
        .await
        .unwrap()
        .unwrap();
    assert!(
        complete,
        "legacy semantic progress must not pin its receive page"
    );
    assert_eq!(
        Some(office.state.body_read_counts()),
        classified_reads,
        "classified semantic control must not be fetched again within the legacy exchange"
    );
    assert!(!node.log.lock().unwrap().has(&bundle.id).unwrap());
    assert!(
        node.opaque_receive_cache
            .lock()
            .unwrap()
            .retained_seen_selected(mailbox.id(), &[outer_id], &node.log.lock().unwrap())
            .unwrap()
            .is_empty(),
        "semantic progress must never establish retained custody"
    );
}

#[tokio::test]
async fn incremental_receive_exact_consent_mapping_survives_reopen() {
    assert_consent_mapping_survives_reopen(ConsentCase::Peer).await;
}

#[tokio::test]
async fn incremental_receive_own_consent_mapping_survives_reopen() {
    assert_consent_mapping_survives_reopen(ConsentCase::Own).await;
}

#[tokio::test]
async fn incremental_receive_mixed_unknown_control_keeps_restart_repair() {
    assert_consent_mapping_survives_reopen(ConsentCase::Mixed).await;
}

#[tokio::test]
async fn incremental_receive_failed_consent_hint_keeps_restart_repair() {
    assert_consent_mapping_survives_reopen(ConsentCase::FailedHint).await;
}

#[tokio::test]
async fn incremental_receive_shared_manifest_reuses_only_the_exact_device_decision() {
    assert_consent_mapping_survives_reopen(ConsentCase::SharedManifest).await;
}

#[derive(Clone, Copy)]
enum ConsentCase {
    Peer,
    Own,
    Mixed,
    FailedHint,
    SharedManifest,
}

async fn assert_consent_mapping_survives_reopen(case: ConsentCase) {
    let own = matches!(
        case,
        ConsentCase::Own | ConsentCase::Mixed | ConsentCase::FailedHint
    );
    let unknown = matches!(case, ConsentCase::Mixed);
    let cache_failure = matches!(case, ConsentCase::FailedHint);
    use crate::eventlog::sync::network::NetworkSyncStore;
    use crate::node::work_observation::{OrderWorkObserver, RetainedOrigin};
    let observe = |node: &mut std::sync::Arc<Node>| {
        std::sync::Arc::get_mut(node)
            .unwrap()
            .order_work_observation = Some(OrderWorkObserver::for_test());
    };
    let hits = |node: &Node, origin| {
        node.order_work_observation
            .as_ref()
            .unwrap()
            .lock()
            .unwrap()
            .retained_hits(origin)
    };
    let directory = tempfile::tempdir().unwrap();
    let relay_directory = tempfile::tempdir().unwrap();
    let identity = DeviceIdentity::generate();
    let keys = identity.secret_bytes();
    let account = Account::generate();
    let account_key = account.secret_bytes();
    let remote = DeviceIdentity::generate();
    let remote_account = Account::generate();
    let proof =
        crate::discovery::Announce::new_with_account(&remote, &remote_account, "Remote", 47475);
    let (mut node, _, _) =
        super::super::test_support::node_with_files(directory.path(), identity, account, &proof);
    observe(&mut node);
    node.cached_peer_snapshot_async().await.unwrap();
    node.set_post_office_permissions(false, true);
    let relay = DeviceIdentity::generate();
    let mut office = IndexedPostOffice::open_with_lease(
        ProfileStorageLease::acquire(relay_directory.path()).unwrap(),
        &relay_directory.path().join("relay.log"),
        "pw",
        DeviceIdentity::generate(),
    )
    .unwrap();
    let mailbox = RelayMailbox::federated(&node.identity, &remote.public()).unwrap();
    let payload = super::super::file_consent::Decision {
        file: ConversationId::new([181; 32]),
        manifest: EventId::new([182; 32]),
        sender: if own {
            remote.public()
        } else {
            node.identity.public()
        },
        recipient: if own {
            node.identity.public()
        } else {
            remote.public()
        },
        sender_account: Some(if own {
            remote_account.public().account_id()
        } else {
            node.account_id()
        }),
        recipient_account: if own {
            node.account_id()
        } else {
            remote_account.public().account_id()
        },
        decision: crate::node::ReceiveDecision::Accepted,
        completion: None,
    };
    let event = payload
        .event(if own { &node.identity } else { &remote }, 1)
        .unwrap();
    if !own {
        // The exact durable application fact exists independently of raw log retention.
        node.file_consent
            .lock()
            .unwrap()
            .receive_control(event.clone())
            .unwrap();
    }
    let other_recipient = if matches!(case, ConsentCase::SharedManifest) {
        let other = DeviceIdentity::generate();
        let mut decision = payload.clone();
        decision.recipient = other.public();
        decision.recipient_account = Account::generate().account_id();
        decision.decision = crate::node::ReceiveDecision::Declined;
        let mut store = node.file_consent.lock().unwrap();
        assert!(
            store
                .receive_control(decision.event(&other, 1).unwrap())
                .unwrap()
        );
        assert!(
            store.received_control(payload.manifest).unwrap().is_none(),
            "the manifest alone cannot identify either signed decision"
        );
        Some(other.public())
    } else {
        None
    };
    let outer = mailbox.wrap(&event).unwrap();
    let outer_id = outer.id;
    office.ingest(outer).unwrap();
    let mut unqualified = None;
    if unknown {
        let mut missing = payload.clone();
        missing.sender = node.identity.public();
        missing.recipient = remote.public();
        missing.sender_account = Some(node.account_id());
        missing.recipient_account = remote_account.account_id();
        missing.manifest = EventId::new([184; 32]);
        let wrapper = mailbox.wrap(&missing.event(&remote, 1).unwrap()).unwrap();
        unqualified = Some(wrapper.id);
        office.ingest(wrapper).unwrap();
        // An unqualified control followed by two fully retained batches.
        let conv = super::super::conversation::dm_conversation_id(
            &node.identity.public(),
            &remote.public(),
        );
        let mut previous = None;
        let mut hints = Vec::new();
        for sequence in 1..=32 {
            let event = Event::new(
                &remote,
                conv,
                sequence,
                previous.into_iter().collect(),
                sequence,
                0,
                EventKind::Message,
                vec![7; 128],
            );
            previous = Some(event.id);
            let wrapper = mailbox.wrap(&event).unwrap();
            hints.push((wrapper.id, event.id));
            office.ingest(wrapper).unwrap();
            node.log.lock().unwrap().append_durable(event).unwrap();
        }
        node.opaque_receive_cache
            .lock()
            .unwrap()
            .remember(mailbox.id(), &hints);
    }
    let key = bincode::serialize(&(
        relay.public(),
        remote.public(),
        mailbox.id(),
        Option::<ConversationId>::None,
    ))
    .unwrap();
    if cache_failure {
        node.storage.database().transaction(|c| {
            c.execute_batch("CREATE TRIGGER fail_consent_hint_insert BEFORE INSERT ON opaque_wrapper_ids BEGIN SELECT RAISE(FAIL,'consent hint unavailable'); END")?;
            Ok(())
        }).unwrap();
    }
    let before = office.state.body_read_counts();
    exchange_receive_only(&node, office.clone(), &relay, &remote.public()).await;
    if unknown {
        assert_eq!(hits(&node, RetainedOrigin::Missing), (32, 32));
    }
    let classified = office.state.body_read_counts();
    assert_ne!(
        classified, before,
        "first classification must perform authenticated GET"
    );
    assert!(!node.log.lock().unwrap().has(&event.id).unwrap());
    let cursor = node.mailbox_receive_cursor_for_test(&key, mailbox.id());
    assert!(cursor.is_some_and(|after| after > 0));
    exchange_receive_only(&node, office.clone(), &relay, &remote.public()).await;
    assert_eq!(
        office.state.body_read_counts(),
        classified,
        "fresh operation must reuse classification"
    );
    if cache_failure {
        node.storage
            .database()
            .transaction(|c| {
                c.execute_batch("DROP TRIGGER fail_consent_hint_insert")?;
                Ok(())
            })
            .unwrap();
    }
    if unknown {
        node.write_legacy_session_receipt_for_test(&key, mailbox.id());
    }
    drop(node);
    let reopen = || {
        super::super::test_support::node_with_files(
            directory.path(),
            DeviceIdentity::from_secret_bytes(keys.0, keys.1),
            Account::from_secret_bytes(account_key),
            &proof,
        )
        .0
    };
    if unknown {
        let mut legacy = reopen();
        observe(&mut legacy);
        legacy.cached_peer_snapshot_async().await.unwrap();
        legacy.set_post_office_permissions(false, true);
        exchange_receive_only(&legacy, office.clone(), &relay, &remote.public()).await;
        assert_eq!(
            hits(&legacy, RetainedOrigin::SessionExpired),
            (32, 32),
            "legacy fallback must recover the full prefix"
        );
        assert_eq!(office.state.body_read_counts().0, classified.0 + 1);
    }
    let classified = office.state.body_read_counts();
    let mut node = reopen();
    observe(&mut node);
    node.cached_peer_snapshot_async().await.unwrap();
    node.set_post_office_permissions(false, true);
    let reopened = node.mailbox_receive_cursor_for_test(&key, mailbox.id());
    if let Some(id) = unqualified {
        let held = node.opaque_body_requests.hold_body(mailbox.id(), id);
        let interrupted =
            exchange_receive_result(&node, office.clone(), &relay, &remote.public()).await;
        assert!(matches!(
            interrupted,
            Err(super::super::session::SessionError::ResourceUnavailable)
        ));
        assert_eq!(office.state.body_read_counts(), classified);
        assert_eq!(
            node.mailbox_receive_cursor_for_test(&key, mailbox.id()),
            cursor
        );
        drop(held);
    }
    exchange_receive_only(&node, office.clone(), &relay, &remote.public()).await;
    assert_eq!(
        hits(&node, RetainedOrigin::Delta),
        (0, 0),
        "one session-only control must not replay the retained history on restart"
    );
    assert_eq!(reopened, cursor);
    let after = office.state.body_read_counts();
    assert_eq!(
        after.0 - classified.0,
        usize::from(unknown || cache_failure),
        "only unqualified or unrecorded controls require a new authenticated GET"
    );
    exchange_receive_only(&node, office.clone(), &relay, &remote.public()).await;
    assert_eq!(office.state.body_read_counts(), after, "no hot replay");
    assert!(!node.log.lock().unwrap().has(&event.id).unwrap());
    assert!(
        node.opaque_receive_cache
            .lock()
            .unwrap()
            .retained_seen_selected(mailbox.id(), &[outer_id], &node.log.lock().unwrap(),)
            .unwrap()
            .is_empty(),
        "consent classification must never grant retained custody"
    );
    if let Some(other) = other_recipient {
        assert!(
            !node
                .consent_transport_seen(mailbox.id(), outer_id, &other)
                .unwrap(),
            "a different recipient's current decision must not cover this wrapper"
        );
    }
    let database = node.storage.database();
    let changes = database.read(|c| Ok(c.total_changes())).unwrap();
    let commits = database.successful_write_commits();
    let reads = node
        .log
        .lock()
        .unwrap()
        .repository()
        .unwrap()
        .body_read_counts();
    for _ in 0..8 {
        assert!(
            node.consent_transport_seen(mailbox.id(), outer_id, &remote.public())
                .unwrap()
        );
    }
    assert_eq!(database.read(|c| Ok(c.total_changes())).unwrap(), changes);
    assert_eq!(database.successful_write_commits(), commits);
    assert_eq!(
        node.log
            .lock()
            .unwrap()
            .repository()
            .unwrap()
            .body_read_counts(),
        reads
    );
    let before_cleanup = office.state.body_read_counts();
    // Attachment reclamation invalidates traversal, but does not erase
    // authenticated consent or Profile processing facts.
    for (byte, chunks) in [(185, 1), (186, 65)] {
        let file = ConversationId::new([byte; 32]);
        for _ in 0..chunks {
            node.append_event(file, EventKind::Message, vec![0; 64])
                .unwrap();
        }
        let mut log = node.log.lock().unwrap();
        let before = log.repository().unwrap().receive_repair_revision().unwrap();
        let queued = log.start_file_cleanup(file).unwrap();
        assert_eq!(queued, chunks > 64);
        drop(log);
        if queued {
            node.finish_file_cleanup(file).unwrap();
        }
        assert!(
            node.log
                .lock()
                .unwrap()
                .repository()
                .unwrap()
                .receive_repair_revision()
                .unwrap()
                > before
        );
        assert!(
            node.consent_transport_seen(mailbox.id(), outer_id, &remote.public())
                .unwrap()
        );
    }
    if !unknown {
        exchange_receive_only(&node, office.clone(), &relay, &remote.public()).await;
        assert_eq!(
            office.state.body_read_counts(),
            before_cleanup,
            "cleanup must not cause another control GET"
        );
    }
    let mut hint_key = b"consent-v1".to_vec();
    hint_key.extend_from_slice(&node.account.public().ed25519_pub);
    hint_key.extend_from_slice(mailbox.id().as_bytes());
    hint_key.extend_from_slice(outer_id.as_bytes());
    let saved = node
        .opaque_receive_cache
        .lock()
        .unwrap()
        .get_wrapper_hint(&hint_key)
        .unwrap()
        .unwrap();
    node.opaque_receive_cache
        .lock()
        .unwrap()
        .put_wrapper_hint(&hint_key, b"corrupt")
        .unwrap();
    assert!(
        !node
            .consent_transport_seen(mailbox.id(), outer_id, &remote.public())
            .unwrap()
    );
    node.opaque_receive_cache
        .lock()
        .unwrap()
        .put_wrapper_hint(&hint_key, &saved)
        .unwrap();
    database
        .transaction(|c| {
            c.execute(
                "UPDATE participant_profile SET account=?1 WHERE singleton=1",
                [[199u8; 32].as_slice()],
            )?;
            Ok(())
        })
        .unwrap();
    assert!(matches!(
        node.consent_transport_seen(mailbox.id(), outer_id, &remote.public()),
        Err(LogError::StaleCursor)
    ));
    database
        .transaction(|c| {
            c.execute(
                "UPDATE participant_profile SET account=?1 WHERE singleton=1",
                [node.account.public().ed25519_pub.as_slice()],
            )?;
            Ok(())
        })
        .unwrap();
    database
        .transaction(|c| {
            c.execute_batch(
                "ALTER TABLE file_consent_received RENAME TO unavailable_consent_received",
            )?;
            Ok(())
        })
        .unwrap();
    assert!(
        node.consent_transport_seen(mailbox.id(), outer_id, &remote.public())
            .is_err(),
        "authoritative failure cannot acknowledge an own echo either"
    );
    database
        .transaction(|c| {
            c.execute_batch(
                "ALTER TABLE unavailable_consent_received RENAME TO file_consent_received",
            )?;
            Ok(())
        })
        .unwrap();
    if own {
        let mut malformed_identity = payload.clone();
        malformed_identity.sender = node.identity.public();
        malformed_identity.recipient.x25519_pub[0] ^= 1;
        let other = malformed_identity.event(&node.identity, 1).unwrap();
        let other_outer = EventId::new([183; 32]);
        node.remember_consent_transport(mailbox.id(), other_outer, &other, &remote.public())
            .unwrap();
        assert!(
            !node
                .consent_transport_seen(mailbox.id(), other_outer, &remote.public())
                .unwrap(),
            "same Ed key with a different recipient X key is not an own echo"
        );
    } else {
        node.file_consent
            .lock()
            .unwrap()
            .receive_control(payload.event(&remote, 2).unwrap())
            .unwrap();
        assert!(
            !node
                .consent_transport_seen(mailbox.id(), outer_id, &remote.public())
                .unwrap(),
            "supersession is not exact evidence"
        );
        database
            .transaction(|c| {
                c.execute(
                    "DELETE FROM file_consent_received WHERE manifest=?1",
                    [payload.manifest.as_bytes().as_slice()],
                )?;
                Ok(())
            })
            .unwrap();
        assert!(
            !node
                .consent_transport_seen(mailbox.id(), outer_id, &remote.public())
                .unwrap()
        );
    }
    let ordinary = ConversationId::new([184; 32]);
    node.append_event(ordinary, EventKind::Message, vec![0; 64])
        .unwrap();
    node.log
        .lock()
        .unwrap()
        .repository()
        .unwrap()
        .drop_conversation(&ordinary)
        .unwrap();
    assert!(
        !node
            .consent_transport_seen(mailbox.id(), outer_id, &remote.public())
            .unwrap(),
        "real destruction invalidates own classifications too"
    );
}

#[tokio::test]
async fn incremental_receive_profile_compaction_does_not_resurrect_retired_leaves() {
    use crate::eventlog::sync::network::NetworkSyncStore;
    let directory = tempfile::tempdir().unwrap();
    let relay_directory = tempfile::tempdir().unwrap();
    let identity = DeviceIdentity::generate();
    let keys = identity.secret_bytes();
    let account = Account::generate();
    let account_key = account.secret_bytes();
    let remote = DeviceIdentity::generate();
    let remote_account = Account::generate();
    let proof =
        crate::discovery::Announce::new_with_account(&remote, &remote_account, "Remote", 47475);
    let (node, _, _) =
        super::super::test_support::node_with_files(directory.path(), identity, account, &proof);
    node.cached_peer_snapshot_async().await.unwrap();
    node.set_post_office_permissions(false, true);
    let relay = DeviceIdentity::generate();
    let mut office = IndexedPostOffice::open_with_lease(
        ProfileStorageLease::acquire(relay_directory.path()).unwrap(),
        &relay_directory.path().join("relay.log"),
        "pw",
        DeviceIdentity::generate(),
    )
    .unwrap();
    let conversation =
        super::super::conversation::dm_conversation_id(&node.identity.public(), &remote.public());
    let mailbox = RelayMailbox::federated(&node.identity, &remote.public()).unwrap();
    let mut profiles = Vec::new();
    for revision in 1..=12 {
        let payload = super::super::profile::ProfilePayload::new(&remote_account, None, revision);
        let event = Event::new(
            &remote,
            conversation,
            revision,
            vec![],
            revision,
            0,
            EventKind::Profile,
            crate::dm::seal(
                &remote,
                &node.identity.public().x25519_pub,
                &payload.encode(),
            )
            .unwrap(),
        );
        office.ingest(mailbox.wrap(&event).unwrap()).unwrap();
        profiles.push(event.id);
    }
    exchange_receive_only(&node, office.clone(), &relay, &remote.public()).await;
    assert!(
        profiles
            .iter()
            .all(|id| node.log.lock().unwrap().has(id).unwrap())
    );
    let key = bincode::serialize(&(
        relay.public(),
        remote.public(),
        mailbox.id(),
        Option::<ConversationId>::None,
    ))
    .unwrap();
    let checkpoint = node
        .opaque_receive_cache
        .lock()
        .unwrap()
        .get_checkpoint(&key)
        .unwrap();
    assert!(
        checkpoint.is_some(),
        "first drain must have a durable receipt"
    );
    let warm_reads = office.state.body_read_counts();
    exchange_receive_only(&node, office.clone(), &relay, &remote.public()).await;
    assert_eq!(
        office.state.body_read_counts(),
        warm_reads,
        "unchanged warm receipt must skip GET"
    );

    let binding = || {
        let log = node.log.lock().unwrap();
        let repository = log.repository().unwrap();
        (
            repository.destructive_policy_revision().unwrap(),
            repository.source_revision().unwrap(),
        )
    };
    let mut observations = Vec::new();
    for cycle in 0..2 {
        let before = binding();
        let dropped = node
            .log
            .lock()
            .unwrap()
            .compact_superseded_profiles(&conversation)
            .unwrap();
        if cycle == 0 {
            assert_eq!(
                dropped, 10,
                "fixture must compact at least eight obsolete valid profile leaves"
            );
        }
        let compacted = binding();
        let absent: Vec<_> = profiles
            .iter()
            .copied()
            .filter(|id| !node.log.lock().unwrap().has(id).unwrap())
            .collect();
        assert_eq!(absent.len(), 10);
        if dropped != 0 {
            assert!(
                compacted.0 > before.0,
                "real compaction must advance global destructive authority"
            );
        }
        let reads_before = office.state.body_read_counts();
        exchange_receive_only(&node, office.clone(), &relay, &remote.public()).await;
        let reads_after = office.state.body_read_counts();
        let resurrected = absent
            .iter()
            .filter(|id| node.log.lock().unwrap().has(id).unwrap())
            .count();
        let retained = profiles
            .iter()
            .filter(|id| node.log.lock().unwrap().has(id).unwrap())
            .count();
        let after = binding();
        observations.push((
            cycle,
            dropped,
            before,
            compacted,
            after,
            reads_before,
            reads_after,
            retained,
            resurrected,
        ));
    }
    // Maintenance in another conversation must not invalidate this mailbox's
    // receive coverage through a participant-global destructive revision.
    let unrelated = ConversationId::new([93; 32]);
    let mut unrelated_ids = Vec::new();
    for revision in 1..=12 {
        let payload = super::super::profile::ProfilePayload::new(&remote_account, None, revision);
        let event = Event::new(
            &remote,
            unrelated,
            revision,
            vec![],
            revision,
            0,
            EventKind::Profile,
            crate::dm::seal(
                &remote,
                &node.identity.public().x25519_pub,
                &payload.encode(),
            )
            .unwrap(),
        );
        unrelated_ids.push(event.id);
        node.log.lock().unwrap().append(event).unwrap();
    }
    assert!(
        node.log
            .lock()
            .unwrap()
            .compact_superseded_profiles(&unrelated)
            .unwrap()
            >= 10
    );
    assert_eq!(
        unrelated_ids
            .iter()
            .filter(|id| !node.log.lock().unwrap().has(id).unwrap())
            .count(),
        10,
        "the unrelated scope must actually compact ten Profiles"
    );
    let unrelated_before = office.state.body_read_counts();
    exchange_receive_only(&node, office.clone(), &relay, &remote.public()).await;
    let unrelated_after = office.state.body_read_counts();
    drop(node);
    let (node, _, _) = super::super::test_support::node_with_files(
        directory.path(),
        DeviceIdentity::from_secret_bytes(keys.0, keys.1),
        Account::from_secret_bytes(account_key),
        &proof,
    );
    node.cached_peer_snapshot_async().await.unwrap();
    node.set_post_office_permissions(false, true);
    let restart_before = office.state.body_read_counts();
    exchange_receive_only(&node, office.clone(), &relay, &remote.public()).await;
    let restart_after = office.state.body_read_counts();
    assert_eq!(
        restart_before, restart_after,
        "the unchanged fixed remote set must remain quiet after reopening"
    );
    assert_eq!(
        unrelated_before, unrelated_after,
        "Profile maintenance in an unrelated conversation must preserve mailbox coverage"
    );
    println!(
        "profile compaction replay observations (no payloads or identifiers): {observations:?}"
    );
    assert!(
        observations.iter().all(
            |(_, _, _, _, _, before, after, _, resurrected)| before == after && *resurrected == 0
        ),
        "routine compaction must not re-fetch and resurrect the same superseded profiles: {observations:?}"
    );
}

#[tokio::test]
async fn incremental_receive_late_child_recovers_compacted_profile_parent_after_restart() {
    assert_late_profile_parent_recovery(0).await;
}

#[tokio::test]
async fn incremental_receive_late_child_recovers_without_optional_parent_mapping() {
    assert_late_profile_parent_recovery(1).await;
}

#[tokio::test]
async fn incremental_receive_late_child_recovers_when_optional_hint_writes_fail() {
    assert_late_profile_parent_recovery(2).await;
}

#[tokio::test]
async fn incremental_receive_parent_repair_fences_send_only_generation_change() {
    assert_late_profile_parent_recovery(3).await;
}

#[tokio::test]
async fn incremental_receive_parent_repair_skips_unopenable_opaque_wrapper() {
    assert_late_profile_parent_recovery(4).await;
}

async fn assert_late_profile_parent_recovery(cache_mode: u8) {
    use crate::eventlog::sync::network::NetworkSyncStore;
    let directory = tempfile::tempdir().unwrap();
    let relay_directory = tempfile::tempdir().unwrap();
    let identity = DeviceIdentity::generate();
    let keys = identity.secret_bytes();
    let account = Account::generate();
    let account_key = account.secret_bytes();
    let remote = DeviceIdentity::generate();
    let remote_account = Account::generate();
    let proof =
        crate::discovery::Announce::new_with_account(&remote, &remote_account, "Remote", 47475);
    let (node, _, _) =
        super::super::test_support::node_with_files(directory.path(), identity, account, &proof);
    node.cached_peer_snapshot_async().await.unwrap();
    node.set_post_office_permissions(false, true);
    let relay = DeviceIdentity::generate();
    let mut office = IndexedPostOffice::open_with_lease(
        ProfileStorageLease::acquire(relay_directory.path()).unwrap(),
        &relay_directory.path().join("relay.log"),
        "pw",
        DeviceIdentity::generate(),
    )
    .unwrap();
    let conversation =
        super::super::conversation::dm_conversation_id(&node.identity.public(), &remote.public());
    let mailbox = RelayMailbox::federated(&node.identity, &remote.public()).unwrap();
    let foreign = if cache_mode == 4 {
        let event = Event::new(
            &DeviceIdentity::generate(),
            mailbox.id(),
            0,
            vec![],
            0,
            0,
            EventKind::Message,
            vec![0; 540],
        );
        assert!(crate::postoffice::opaque::envelope_shape(&event));
        assert!(mailbox.open(&event).is_err());
        office.ingest(event.clone()).unwrap();
        Some(event.id)
    } else {
        None
    };
    let mut profiles = Vec::new();
    for revision in 1..=12 {
        let payload = super::super::profile::ProfilePayload::new(&remote_account, None, revision);
        let event = Event::new(
            &remote,
            conversation,
            revision,
            vec![],
            revision,
            0,
            EventKind::Profile,
            crate::dm::seal(
                &remote,
                &node.identity.public().x25519_pub,
                &payload.encode(),
            )
            .unwrap(),
        );
        office.ingest(mailbox.wrap(&event).unwrap()).unwrap();
        profiles.push(event.id);
    }
    exchange_receive_only(&node, office.clone(), &relay, &remote.public()).await;
    assert!(
        profiles
            .iter()
            .all(|id| node.log.lock().unwrap().has(id).unwrap())
    );
    let key = bincode::serialize(&(
        relay.public(),
        remote.public(),
        mailbox.id(),
        Option::<ConversationId>::None,
    ))
    .unwrap();
    let checkpoint = node
        .opaque_receive_cache
        .lock()
        .unwrap()
        .get_checkpoint(&key)
        .unwrap();
    assert!(
        checkpoint.is_some(),
        "first drain must have a durable receipt"
    );
    assert_eq!(
        node.log
            .lock()
            .unwrap()
            .compact_superseded_profiles(&conversation)
            .unwrap(),
        10
    );
    let parent = profiles
        .iter()
        .copied()
        .find(|id| !node.log.lock().unwrap().has(id).unwrap())
        .expect("fixture must delete the future child's parent");
    let mut wrapper_key = b"wrapper-v1".to_vec();
    wrapper_key.extend_from_slice(mailbox.id().as_bytes());
    wrapper_key.extend_from_slice(parent.as_bytes());
    assert!(
        node.opaque_receive_cache
            .lock()
            .unwrap()
            .get_wrapper_hint(&wrapper_key)
            .unwrap()
            .is_some(),
        "the selected-GET recovery fixture must have a persisted wrapper mapping"
    );
    if cache_mode != 0 {
        assert!(
            node.opaque_receive_cache
                .lock()
                .unwrap()
                .put_wrapper_hint(&wrapper_key, b"unavailable optional hint")
                .unwrap()
        );
    }
    let node = if cache_mode == 4 {
        // Normal receive classified the foreign wrapper only for this runtime.
        // Preserve that valid cursor so this control exercises fallback rather
        // than intentionally triggering a cold session-only replay.
        node
    } else {
        drop(node);
        let (node, _, _) = super::super::test_support::node_with_files(
            directory.path(),
            DeviceIdentity::from_secret_bytes(keys.0, keys.1),
            Account::from_secret_bytes(account_key),
            &proof,
        );
        node
    };
    node.cached_peer_snapshot_async().await.unwrap();
    node.set_post_office_permissions(false, true);
    if cache_mode == 2 {
        node.storage.database().transaction(|c| {
            c.execute_batch("CREATE TRIGGER fail_optional_receipt_insert BEFORE INSERT ON opaque_checkpoints BEGIN SELECT RAISE(ABORT,'optional receipt unavailable'); END;
                CREATE TRIGGER fail_optional_receipt_update BEFORE UPDATE ON opaque_checkpoints BEGIN SELECT RAISE(ABORT,'optional receipt unavailable'); END;
                CREATE TRIGGER fail_optional_wrapper_insert BEFORE INSERT ON opaque_wrapper_ids BEGIN SELECT RAISE(ABORT,'optional wrapper hint unavailable'); END;
                CREATE TRIGGER fail_optional_wrapper_update BEFORE UPDATE ON opaque_wrapper_ids BEGIN SELECT RAISE(ABORT,'optional wrapper hint unavailable'); END;")?;
            Ok(())
        }).unwrap();
    }
    // Make compaction capable of deleting the recovered old parent in the
    // interval before its child is installed. The hook exercises that exact
    // competing owner without scheduler timing assumptions.
    for revision in 20..28 {
        let payload = super::super::profile::ProfilePayload::new(&remote_account, None, revision);
        let event = Event::new(
            &remote,
            conversation,
            revision,
            vec![],
            revision,
            0,
            EventKind::Profile,
            crate::dm::seal(
                &remote,
                &node.identity.public().x25519_pub,
                &payload.encode(),
            )
            .unwrap(),
        );
        node.log.lock().unwrap().append(event).unwrap();
    }
    let parent_recoveries = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counted = parent_recoveries.clone();
    let weak = std::sync::Arc::downgrade(&node);
    *node.account_client_test_hook.lock().unwrap() = Some(std::sync::Arc::new(move |_, stage| {
        if stage == "mailbox_parent_recovered" {
            let node = weak.upgrade().unwrap();
            if cache_mode == 3 && counted.load(std::sync::atomic::Ordering::Relaxed) == 0 {
                node.set_post_office_permissions(true, true);
            }
            assert_eq!(
                node.drain_profile_compaction().unwrap(),
                None,
                "active parent-to-child recovery must exclude the real compactor"
            );
            assert!(node.log.lock().unwrap().has(&parent).unwrap());
            counted.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
    }));
    let child = Event::new(
        &remote,
        conversation,
        13,
        vec![parent],
        13,
        0,
        EventKind::Message,
        vec![13; 128],
    );
    office.ingest(mailbox.wrap(&child).unwrap()).unwrap();
    if cache_mode == 3 {
        let stale = exchange_receive_result(&node, office.clone(), &relay, &remote.public()).await;
        assert!(
            matches!(
                stale,
                Err(super::super::session::SessionError::Store(
                    LogError::StaleCursor
                ))
            ),
            "changing only send authority must fence the old active repair State"
        );
        assert!(!node.log.lock().unwrap().has(&child.id).unwrap());
        node.set_post_office_permissions(false, true);
    }
    let result = exchange_receive_result(&node, office.clone(), &relay, &remote.public()).await;
    assert!(
        result.is_ok(),
        "an unrelated unopenable opaque wrapper must not abort the finite parent repair: {result:?}"
    );
    if let Some(foreign) = foreign {
        assert!(!node.log.lock().unwrap().has(&foreign).unwrap());
        let sealed = node
            .opaque_receive_cache
            .lock()
            .unwrap()
            .get_checkpoint(&key)
            .unwrap()
            .unwrap();
        let sealed: (Vec<u8>, Vec<u8>) = bincode::deserialize(&sealed).unwrap();
        let saved: (
            Option<mesh_talk_protocol::mailbox::rpc::MailboxCursor>,
            Vec<EventId>,
            i64,
            i64,
            [u8; 16],
            bool,
        ) = bincode::deserialize(&sealed.0).unwrap();
        assert!(
            saved.5,
            "an unopenable wrapper is session-only transport classification, never durable admission"
        );
    }

    assert!(
        node.log.lock().unwrap().has(&parent).unwrap(),
        "a newly observed causal dependency must recover its compacted parent"
    );
    assert!(
        node.log.lock().unwrap().has(&child.id).unwrap(),
        "preserving the receive cursor must not strand a child whose earlier parent was compacted"
    );
    assert!(
        parent_recoveries.load(std::sync::atomic::Ordering::Relaxed) > 0,
        "the causal-repair compactor interleaving must actually run"
    );
    *node.account_client_test_hook.lock().unwrap() = None;
    let recovered_reads = office.state.body_read_counts();
    exchange_receive_only(&node, office.clone(), &relay, &remote.public()).await;
    assert_eq!(
        office.state.body_read_counts(),
        recovered_reads,
        "a recovered dependency must not trigger another unchanged-mailbox replay"
    );
}

#[tokio::test]
async fn incremental_receive_cancelled_parent_repair_resumes_after_node_restart() {
    assert_cancelled_parent_repair_progress(false, false, false, 0).await;
}

#[tokio::test]
async fn incremental_receive_cancelled_parent_repair_resumes_when_checkpoint_writes_fail() {
    assert_cancelled_parent_repair_progress(true, false, false, 0).await;
}

#[tokio::test]
async fn incremental_receive_cancelled_wide_parent_repair_protects_partial_parents() {
    assert_cancelled_parent_repair_progress(true, true, false, 0).await;
}

#[tokio::test]
async fn incremental_receive_cancelled_repair_recovers_backward_ancestor_without_hint_writes() {
    assert_cancelled_parent_repair_progress(true, false, true, 0).await;
}

#[tokio::test]
async fn incremental_receive_repair_progress_budget_excludes_held_initial_metadata() {
    assert_cancelled_parent_repair_progress(true, false, true, 1).await;
}

#[tokio::test]
async fn incremental_receive_repair_progress_deadline_cancels_held_body() {
    assert_cancelled_parent_repair_progress(true, false, true, 2).await;
}

async fn assert_cancelled_parent_repair_progress(
    checkpoint_writes_fail: bool,
    wide: bool,
    nested: bool,
    control: u8,
) {
    use crate::eventlog::sync::network::NetworkSyncStore;
    let directory = tempfile::tempdir().unwrap();
    let relay_directory = tempfile::tempdir().unwrap();
    let identity = DeviceIdentity::generate();
    let keys = identity.secret_bytes();
    let account = Account::generate();
    let account_key = account.secret_bytes();
    let remote = DeviceIdentity::generate();
    let remote_account = Account::generate();
    let proof =
        crate::discovery::Announce::new_with_account(&remote, &remote_account, "Remote", 47475);
    let (mut node, _, _) =
        super::super::test_support::node_with_files(directory.path(), identity, account, &proof);
    node.cached_peer_snapshot_async().await.unwrap();
    node.set_post_office_permissions(false, true);
    let relay = DeviceIdentity::generate();
    let mut office = IndexedPostOffice::open_with_lease(
        ProfileStorageLease::acquire(relay_directory.path()).unwrap(),
        &relay_directory.path().join("relay.log"),
        "pw",
        DeviceIdentity::generate(),
    )
    .unwrap();
    let conversation =
        super::super::conversation::dm_conversation_id(&node.identity.public(), &remote.public());
    let mailbox = RelayMailbox::federated(&node.identity, &remote.public()).unwrap();
    let mut profiles = Vec::new();
    for revision in 1..=12 {
        let payload = super::super::profile::ProfilePayload::new(&remote_account, None, revision);
        let event = Event::new(
            &remote,
            conversation,
            revision,
            if nested && revision == 2 {
                vec![profiles[0]]
            } else {
                vec![]
            },
            revision,
            0,
            EventKind::Profile,
            crate::dm::seal(
                &remote,
                &node.identity.public().x25519_pub,
                &payload.encode(),
            )
            .unwrap(),
        );
        office.ingest(mailbox.wrap(&event).unwrap()).unwrap();
        profiles.push(event.id);
    }
    exchange_receive_only(&node, office.clone(), &relay, &remote.public()).await;
    assert!(
        profiles
            .iter()
            .all(|id| node.log.lock().unwrap().has(id).unwrap())
    );
    assert_eq!(
        node.log
            .lock()
            .unwrap()
            .compact_superseded_profiles(&conversation)
            .unwrap(),
        if nested { 9 } else { 10 }
    );
    if nested {
        for revision in 13..=20 {
            let payload =
                super::super::profile::ProfilePayload::new(&remote_account, None, revision);
            let event = Event::new(
                &remote,
                conversation,
                revision,
                vec![],
                revision,
                0,
                EventKind::Profile,
                crate::dm::seal(
                    &remote,
                    &node.identity.public().x25519_pub,
                    &payload.encode(),
                )
                .unwrap(),
            );
            office.ingest(mailbox.wrap(&event).unwrap()).unwrap();
        }
        exchange_receive_only(&node, office.clone(), &relay, &remote.public()).await;
        assert_eq!(
            node.log
                .lock()
                .unwrap()
                .compact_superseded_profiles(&conversation)
                .unwrap(),
            9
        );
        assert!(
            !node.log.lock().unwrap().has(&profiles[0]).unwrap(),
            "the earlier Profile ancestor must have become compactable after its child was compacted"
        );
        let mut key = b"wrapper-v1".to_vec();
        key.extend_from_slice(mailbox.id().as_bytes());
        key.extend_from_slice(profiles[0].as_bytes());
        assert!(
            node.opaque_receive_cache
                .lock()
                .unwrap()
                .put_wrapper_hint(&key, b"unavailable optional ancestor mapping")
                .unwrap()
        );
    }
    let parent = profiles[if nested { 1 } else { 9 }];
    assert!(
        !node.log.lock().unwrap().has(&parent).unwrap(),
        "the required Profile must be late in the finite relay prefix and compacted locally"
    );
    let mut wrapper_key = b"wrapper-v1".to_vec();
    wrapper_key.extend_from_slice(mailbox.id().as_bytes());
    wrapper_key.extend_from_slice(parent.as_bytes());
    assert!(
        node.opaque_receive_cache
            .lock()
            .unwrap()
            .put_wrapper_hint(&wrapper_key, b"unavailable optional parent mapping")
            .unwrap()
    );
    if wide {
        for id in &profiles[..10] {
            let mut key = b"wrapper-v1".to_vec();
            key.extend_from_slice(mailbox.id().as_bytes());
            key.extend_from_slice(id.as_bytes());
            assert!(
                node.opaque_receive_cache
                    .lock()
                    .unwrap()
                    .put_wrapper_hint(&key, b"unavailable optional parent mapping")
                    .unwrap()
            );
        }
    }
    let child = Event::new(
        &remote,
        conversation,
        if nested { 21 } else { 13 },
        if wide {
            profiles[..10].to_vec()
        } else {
            vec![parent]
        },
        if nested { 21 } else { 13 },
        0,
        EventKind::Message,
        vec![13; 128],
    );
    office.ingest(mailbox.wrap(&child).unwrap()).unwrap();
    if checkpoint_writes_fail {
        node.storage.database().transaction(|c| {
            c.execute_batch("CREATE TRIGGER fail_repair_checkpoint_insert BEFORE INSERT ON opaque_checkpoints BEGIN SELECT RAISE(ABORT,'optional receipt unavailable'); END;
                CREATE TRIGGER fail_repair_checkpoint_update BEFORE UPDATE ON opaque_checkpoints BEGIN SELECT RAISE(ABORT,'optional receipt unavailable'); END;")?;
            Ok(())
        }).unwrap();
    }
    if nested {
        node.storage.database().transaction(|c| {
            c.execute_batch("CREATE TRIGGER fail_repair_wrapper_insert BEFORE INSERT ON opaque_wrapper_ids BEGIN SELECT RAISE(ABORT,'optional wrapper hint unavailable'); END;
                CREATE TRIGGER fail_repair_wrapper_update BEFORE UPDATE ON opaque_wrapper_ids BEGIN SELECT RAISE(ABORT,'optional wrapper hint unavailable'); END;")?;
            Ok(())
        }).unwrap();
    }
    let frontier = std::sync::Arc::new(Mutex::new(Vec::<Option<(i64, usize)>>::new()));
    let attach_frontier = |node: &Node| {
        let frontier = frontier.clone();
        *node.account_client_test_hook.lock().unwrap() =
            Some(std::sync::Arc::new(move |_, stage| {
                if stage == "mailbox_repair_rewind" {
                    frontier.lock().unwrap().push(None);
                } else if let Some(numbers) = stage.strip_prefix("mailbox_repair_frontier ") {
                    let mut numbers = numbers.split_whitespace();
                    let after = numbers.next().unwrap().parse().unwrap();
                    let offset = numbers.next().unwrap().parse().unwrap();
                    frontier.lock().unwrap().push(Some((after, offset)));
                }
            }));
    };
    attach_frontier(&node);
    let before = office.state.body_read_counts();
    let mut cancelled = 0;
    let mut delivered = false;
    let mut attempts = Vec::new();
    for attempt in 0..if nested { 32 } else { 16 } {
        let attempt_before = office.state.body_read_counts();
        let completed = exchange_receive_with_cancellation(
            &node,
            office.clone(),
            &relay,
            &remote.public(),
            std::time::Duration::from_millis(120),
            if attempt == 0 { control } else { 0 },
        )
        .await;
        attempts.push((completed, attempt_before, office.state.body_read_counts()));
        let completed = completed.0;
        if attempt == 0 && control != 0 {
            let observation = &attempts[0].0;
            assert!(
                observation.1,
                "controlled attempt must admit exact repair body work: {observation:?}"
            );
            if control == 2 {
                assert!(
                    !completed,
                    "held repair body must be cancelled by the actual deadline"
                );
                assert!(
                    observation.3,
                    "server must hold the admitted repair request"
                );
            }
        }
        if !completed {
            cancelled += 1;
        }
        delivered = node.log.lock().unwrap().has(&child.id).unwrap();
        if delivered {
            break;
        }
        if wide {
            assert_eq!(
                node.drain_profile_compaction().unwrap(),
                None,
                "the active runtime job must protect earlier parents between watchdog attempts"
            );
        }
        if !checkpoint_writes_fail {
            // Drop all operation/runtime caches: signed finite scan progress
            // must survive a real participant reopen in the same account.
            drop(node);
            (node, _, _) = super::super::test_support::node_with_files(
                directory.path(),
                DeviceIdentity::from_secret_bytes(keys.0, keys.1),
                Account::from_secret_bytes(account_key),
                &proof,
            );
            node.cached_peer_snapshot_async().await.unwrap();
            node.set_post_office_permissions(false, true);
            attach_frontier(&node);
        }
    }
    let mut previous = None;
    let mut advanced = 0;
    for step in frontier.lock().unwrap().iter().copied() {
        if let Some(step) = step {
            assert!(
                previous.is_none_or(|prior| step > prior),
                "saved repair frontier must strictly advance between justified rewinds: {step:?} after {previous:?}"
            );
            previous = Some(step);
            advanced += 1;
        } else {
            previous = None;
        }
    }
    assert!(
        advanced > 0,
        "watchdog recovery must produce observed saved frontier progress"
    );
    assert!(
        cancelled > 0,
        "the fixture must cancel an admitted real mailbox round"
    );
    assert!(
        office.state.body_read_counts().0 - before.0 >= 2,
        "the cancelled attempts must reach body admission rather than fail during setup"
    );
    assert!(
        delivered,
        "repeated deadline cancellation must advance the finite repair prefix; restarting from zero strands a recoverable late parent; attempts={attempts:?}, frontier_tail={:?}",
        frontier
            .lock()
            .unwrap()
            .iter()
            .rev()
            .take(12)
            .collect::<Vec<_>>()
    );
    assert!(node.log.lock().unwrap().has(&parent).unwrap());
}

// Exercise cancellation of admitted repair work with delayed real responses.
// Setup has its own watchdog; this phase fixture does not model the production
// five-second watchdog's complete operation budget.
async fn exchange_receive_with_cancellation(
    node: &Node,
    office: IndexedPostOffice,
    relay: &DeviceIdentity,
    peer: &PublicIdentity,
    deadline: std::time::Duration,
    control: u8,
) -> (bool, bool, usize, bool) {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    let admitted = std::sync::Arc::new(AtomicBool::new(false));
    let admission = std::sync::Arc::new(tokio::sync::Notify::new());
    let previous_hook = node.account_client_test_hook.lock().unwrap().clone();
    let saved_hook = previous_hook.clone();
    let body_admitted = admitted.clone();
    let body_admission = admission.clone();
    *node.account_client_test_hook.lock().unwrap() =
        Some(std::sync::Arc::new(move |peer, stage| {
            if stage == "mailbox_repair_body_admitted" {
                body_admitted.store(true, Ordering::SeqCst);
                body_admission.notify_one();
            }
            if let Some(hook) = &saved_hook {
                hook(peer, stage);
            }
        }));
    let metadata_entered = std::sync::Arc::new(tokio::sync::Notify::new());
    let release = std::sync::Arc::new(tokio::sync::Notify::new());
    let requests = std::sync::Arc::new(AtomicUsize::new(0));
    let held = std::sync::Arc::new(AtomicBool::new(false));
    let server_admitted = admitted.clone();
    let server_entered = metadata_entered.clone();
    let server_release = release.clone();
    let server_requests = requests.clone();
    let server_held = held.clone();
    let keys = relay.secret_bytes();
    let (client, server) = tokio::io::duplex(256 * 1024);
    let mut task = tokio::spawn(async move {
        let identity = DeviceIdentity::from_secret_bytes(keys.0, keys.1);
        let mut channel = crate::transport::SecureChannel::accept(server, &identity)
            .await
            .unwrap();
        let store = Mutex::new(office);
        let budget = super::super::session::RemoteHaveBudget::default();
        let mut authorized = None;
        while let Ok(bytes) = channel.recv().await {
            if bytes.starts_with(b"MTOM1") {
                let index = server_requests.fetch_add(1, Ordering::SeqCst);
                if control == 1 && index == 0 {
                    server_entered.notify_one();
                    server_release.notified().await;
                } else if control == 2 && server_admitted.load(Ordering::SeqCst) {
                    server_held.store(true, Ordering::SeqCst);
                    server_release.notified().await;
                }
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
            if crate::postoffice::mailbox_service::serve(
                &mut channel,
                &store,
                &bytes,
                &budget,
                &mut authorized,
            )
            .await
            .is_err()
            {
                break;
            }
        }
    });
    let connected = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        crate::transport::SecureChannel::connect(client, &node.identity, Some(&relay.public())),
    )
    .await;
    let mut channel = match connected {
        Ok(Ok(channel)) => channel,
        failure => {
            task.abort();
            let _ = task.await;
            *node.account_client_test_hook.lock().unwrap() = previous_hook;
            panic!("repair fixture Noise setup failed: {:?}", failure.err());
        }
    };
    let mailbox = RelayMailbox::federated(&node.identity, peer).unwrap();
    // An explicit request-arrival signal controls the initial metadata hold.
    let metadata_release = release.clone();
    let controller = tokio::spawn(async move {
        if control == 1
            && tokio::time::timeout(
                std::time::Duration::from_secs(5),
                metadata_entered.notified(),
            )
            .await
            .is_ok()
        {
            tokio::time::sleep(std::time::Duration::from_millis(160)).await;
            metadata_release.notify_one();
        }
    });
    let mut setup_expired = false;
    let result = {
        let round = node.opaque_mailbox_round(&mut channel, peer, None, mailbox);
        tokio::pin!(round);
        let setup = tokio::time::timeout(std::time::Duration::from_secs(5), async {
            tokio::select! {
                result = &mut round => Some(result),
                _ = admission.notified() => None,
            }
        })
        .await;
        match setup {
            Ok(Some(result)) => Ok(result),
            Ok(None) => tokio::time::timeout(deadline, &mut round).await,
            Err(error) => {
                setup_expired = true;
                Err(error)
            }
        }
    };
    // The scoped pinned round is dropped before releasing or joining the server.
    controller.await.unwrap();
    release.notify_one();
    drop(channel);
    let joined = tokio::time::timeout(std::time::Duration::from_secs(5), &mut task).await;
    if joined.is_err() {
        task.abort();
        let _ = task.await;
    }
    *node.account_client_test_hook.lock().unwrap() = previous_hook;
    joined.expect("relay cleanup watchdog").unwrap();
    assert!(
        !setup_expired,
        "repair fixture setup watchdog expired before exact body admission"
    );
    let completed = match result {
        Ok(Ok(_)) => true,
        Ok(Err(error)) => panic!("repair failed outside deadline cancellation: {error}"),
        Err(_) => false,
    };
    (
        completed,
        admitted.load(Ordering::SeqCst),
        requests.load(Ordering::SeqCst),
        held.load(Ordering::SeqCst),
    )
}

#[tokio::test]
async fn incremental_receive_processed_profile_transport_mapping_survives_fresh_operation_and_reopen()
 {
    assert_semantic_transport_mapping_reuse(false).await;
}

#[tokio::test]
async fn incremental_receive_own_profile_transport_mapping_survives_fresh_operation_and_reopen() {
    assert_semantic_transport_mapping_reuse(true).await;
}

async fn assert_semantic_transport_mapping_reuse(own: bool) {
    use crate::eventlog::sync::network::NetworkSyncStore;
    let directory = tempfile::tempdir().unwrap();
    let relay_directory = tempfile::tempdir().unwrap();
    let identity = DeviceIdentity::generate();
    let keys = identity.secret_bytes();
    let account = Account::generate();
    let account_key = account.secret_bytes();
    let remote = DeviceIdentity::generate();
    let remote_account = Account::generate();
    let proof =
        crate::discovery::Announce::new_with_account(&remote, &remote_account, "Remote", 47475);
    let (node, _, _) =
        super::super::test_support::node_with_files(directory.path(), identity, account, &proof);
    node.cached_peer_snapshot_async().await.unwrap();
    node.set_post_office_permissions(false, true);
    let relay = DeviceIdentity::generate();
    let mut office = IndexedPostOffice::open_with_lease(
        ProfileStorageLease::acquire(relay_directory.path()).unwrap(),
        &relay_directory.path().join("relay.log"),
        "pw",
        DeviceIdentity::generate(),
    )
    .unwrap();
    let conversation =
        super::super::conversation::dm_conversation_id(&node.identity.public(), &remote.public());
    let mailbox = RelayMailbox::federated(&node.identity, &remote.public()).unwrap();
    let (author, author_account, recipient) = if own {
        (&node.identity, &node.account, remote.public())
    } else {
        (&remote, &remote_account, node.identity.public())
    };
    let payload = super::super::profile::ProfilePayload::new(author_account, None, 1);
    let event = Event::new(
        author,
        conversation,
        1,
        vec![],
        1,
        0,
        EventKind::Profile,
        crate::dm::seal(author, &recipient.x25519_pub, &payload.encode()).unwrap(),
    );
    let outer = mailbox.wrap(&event).unwrap();
    let outer_id = outer.id;
    office.ingest(outer).unwrap();
    if !own {
        // Exact durable presentation evidence may outlive its raw Profile.
        node.profile_receive_work
            .lock()
            .unwrap()
            .complete(event.id)
            .unwrap();
    }
    let key = bincode::serialize(&(
        relay.public(),
        remote.public(),
        mailbox.id(),
        Option::<ConversationId>::None,
    ))
    .unwrap();
    let first_reads = office.state.body_read_counts();
    exchange_receive_only(&node, office.clone(), &relay, &remote.public()).await;
    let classified_reads = office.state.body_read_counts();
    assert_ne!(
        classified_reads, first_reads,
        "first classification must authenticate a real GET"
    );
    assert!(!node.log.lock().unwrap().has(&event.id).unwrap());
    assert!(
        node.opaque_receive_cache
            .lock()
            .unwrap()
            .retained_seen_selected(mailbox.id(), &[outer_id], &node.log.lock().unwrap(),)
            .unwrap()
            .is_empty(),
        "semantic classification must not advertise retained HAVE or custody"
    );
    // Exact semantic reads are quiet and fail closed on absent facts or a
    // corrupt optional mapping. Neither condition can become retained HAVE.
    let database = node.storage.database();
    let changes = database.read(|c| Ok(c.total_changes())).unwrap();
    let commits = database.successful_write_commits();
    let processed_steps = || {
        node.profile_receive_work
            .lock()
            .unwrap()
            .processed_statement_steps()
    };
    let before = processed_steps();
    for _ in 0..8 {
        assert!(node.semantic_profile_seen(mailbox.id(), outer_id).unwrap());
    }
    if own {
        assert_eq!(
            processed_steps(),
            before,
            "a local echo has no receive fact"
        );
    } else {
        assert!(
            processed_steps() > before,
            "a foreign profile needs its exact fact"
        );
    }
    assert_eq!(database.read(|c| Ok(c.total_changes())).unwrap(), changes);
    assert_eq!(database.successful_write_commits(), commits);
    if !own {
        database
            .transaction(|c| {
                c.execute(
                    "DELETE FROM profile_receive_processed WHERE id=?1",
                    [event.id.as_bytes().as_slice()],
                )?;
                Ok(())
            })
            .unwrap();
        assert!(!node.semantic_profile_seen(mailbox.id(), outer_id).unwrap());
        node.profile_receive_work
            .lock()
            .unwrap()
            .complete(event.id)
            .unwrap();
    }
    let mut semantic_key = b"semantic-profile-v1".to_vec();
    semantic_key.extend_from_slice(&node.account.public().ed25519_pub);
    semantic_key.extend_from_slice(mailbox.id().as_bytes());
    semantic_key.extend_from_slice(outer_id.as_bytes());
    let saved = node
        .opaque_receive_cache
        .lock()
        .unwrap()
        .get_wrapper_hint(&semantic_key)
        .unwrap()
        .unwrap();
    node.opaque_receive_cache
        .lock()
        .unwrap()
        .put_wrapper_hint(&semantic_key, b"corrupt semantic mapping")
        .unwrap();
    assert!(!node.semantic_profile_seen(mailbox.id(), outer_id).unwrap());
    node.opaque_receive_cache
        .lock()
        .unwrap()
        .put_wrapper_hint(&semantic_key, &saved)
        .unwrap();
    let saved_account = node.account.public().ed25519_pub;
    database
        .transaction(|c| {
            c.execute(
                "UPDATE participant_profile SET account=?1 WHERE singleton=1",
                [[199u8; 32].as_slice()],
            )?;
            Ok(())
        })
        .unwrap();
    assert!(matches!(
        node.semantic_profile_seen(mailbox.id(), outer_id),
        Err(LogError::StaleCursor)
    ));
    database
        .transaction(|c| {
            c.execute(
                "UPDATE participant_profile SET account=?1 WHERE singleton=1",
                [saved_account.as_slice()],
            )?;
            Ok(())
        })
        .unwrap();
    database.transaction(|c| {
        c.execute_batch("CREATE TEMP TRIGGER fail_semantic_hint BEFORE INSERT ON opaque_wrapper_ids BEGIN SELECT RAISE(ABORT,'optional semantic hint unavailable'); END;")?;
        Ok(())
    }).unwrap();
    let uncached_outer = EventId::new([197; 32]);
    node.remember_semantic_profile(mailbox.id(), uncached_outer, event.id, own)
        .unwrap();
    assert!(
        !node
            .semantic_profile_seen(mailbox.id(), uncached_outer)
            .unwrap()
    );
    database
        .transaction(|c| {
            c.execute_batch("DROP TRIGGER fail_semantic_hint")?;
            Ok(())
        })
        .unwrap();
    node.opaque_receive_cache
        .lock()
        .unwrap()
        .remove_checkpoint(&key)
        .unwrap();
    exchange_receive_only(&node, office.clone(), &relay, &remote.public()).await;
    assert_eq!(
        office.state.body_read_counts(),
        classified_reads,
        "a fresh operation must reuse exact durable semantic classification without GET"
    );
    node.opaque_receive_cache
        .lock()
        .unwrap()
        .remove_checkpoint(&key)
        .unwrap();
    drop(node);
    let (node, _, _) = super::super::test_support::node_with_files(
        directory.path(),
        DeviceIdentity::from_secret_bytes(keys.0, keys.1),
        Account::from_secret_bytes(account_key),
        &proof,
    );
    node.cached_peer_snapshot_async().await.unwrap();
    node.set_post_office_permissions(false, true);
    exchange_receive_only(&node, office.clone(), &relay, &remote.public()).await;
    assert_eq!(
        office.state.body_read_counts(),
        classified_reads,
        "relogin must reuse successful semantic classification without GET"
    );
    assert!(!node.log.lock().unwrap().has(&event.id).unwrap());
    assert!(
        node.opaque_receive_cache
            .lock()
            .unwrap()
            .retained_seen_selected(mailbox.id(), &[outer_id], &node.log.lock().unwrap(),)
            .unwrap()
            .is_empty(),
        "reopened semantic mapping must remain outside retained HAVE/custody"
    );

    let cleanup = || {
        let file = ConversationId::new([187; 32]);
        node.append_event(file, EventKind::Message, vec![0; 64])
            .unwrap();
        assert!(!node.log.lock().unwrap().start_file_cleanup(file).unwrap());
    };
    cleanup();
    assert!(node.semantic_profile_seen(mailbox.id(), outer_id).unwrap());
    exchange_receive_only(&node, office.clone(), &relay, &remote.public()).await;
    assert_eq!(office.state.body_read_counts(), classified_reads);

    // Real retained-history deletion must revoke the new semantic shortcut,
    // even when the exact presentation fact itself remains durable.
    let ordinary = ConversationId::new([196; 32]);
    node.log
        .lock()
        .unwrap()
        .append(Event::new(
            &node.identity,
            ordinary,
            1,
            vec![],
            1,
            0,
            EventKind::Message,
            vec![1],
        ))
        .unwrap();
    let before_delete = node
        .log
        .lock()
        .unwrap()
        .repository()
        .unwrap()
        .receive_repair_revision()
        .unwrap();
    node.log
        .lock()
        .unwrap()
        .repository()
        .unwrap()
        .drop_conversation(&ordinary)
        .unwrap();
    assert!(
        node.log
            .lock()
            .unwrap()
            .repository()
            .unwrap()
            .receive_repair_revision()
            .unwrap()
            > before_delete
    );
    // A second cleanup must not bridge the unrelated deletion.
    cleanup();
    assert!(!node.semantic_profile_seen(mailbox.id(), outer_id).unwrap());
    let reads_before_repair = office.state.body_read_counts();
    exchange_receive_only(&node, office.clone(), &relay, &remote.public()).await;
    assert_ne!(
        office.state.body_read_counts(),
        reads_before_repair,
        "real deletion must force GET before reclassifying semantic transport progress"
    );
    assert!(!node.log.lock().unwrap().has(&event.id).unwrap());

    // A new authenticated semantic event still finishes its real GET exchange
    // when optional mapping publication fails; reopen must retry that GET.
    let (author, author_account, recipient) = if own {
        (&node.identity, &node.account, remote.public())
    } else {
        (&remote, &remote_account, node.identity.public())
    };
    let payload = super::super::profile::ProfilePayload::new(author_account, None, 2);
    let next = Event::new(
        author,
        conversation,
        2,
        vec![],
        2,
        0,
        EventKind::Profile,
        crate::dm::seal(author, &recipient.x25519_pub, &payload.encode()).unwrap(),
    );
    let next_outer = mailbox.wrap(&next).unwrap();
    let next_outer_id = next_outer.id;
    office.ingest(next_outer).unwrap();
    if !own {
        node.profile_receive_work
            .lock()
            .unwrap()
            .complete(next.id)
            .unwrap();
    }
    node.storage.database().transaction(|c| {
        c.execute_batch("CREATE TEMP TRIGGER fail_semantic_transport_insert BEFORE INSERT ON opaque_wrapper_ids BEGIN SELECT RAISE(ABORT,'optional semantic transport insert unavailable'); END;")?;
        Ok(())
    }).unwrap();
    let reads_before_failure = office.state.body_read_counts();
    exchange_receive_only(&node, office.clone(), &relay, &remote.public()).await;
    assert_ne!(office.state.body_read_counts(), reads_before_failure);
    assert!(
        !node
            .semantic_profile_seen(mailbox.id(), next_outer_id)
            .unwrap()
    );
    assert!(!node.log.lock().unwrap().has(&next.id).unwrap());
    node.storage
        .database()
        .transaction(|c| {
            c.execute_batch("DROP TRIGGER fail_semantic_transport_insert")?;
            Ok(())
        })
        .unwrap();
    node.opaque_receive_cache
        .lock()
        .unwrap()
        .remove_checkpoint(&key)
        .unwrap();
    drop(node);
    let (node, _, _) = super::super::test_support::node_with_files(
        directory.path(),
        DeviceIdentity::from_secret_bytes(keys.0, keys.1),
        Account::from_secret_bytes(account_key),
        &proof,
    );
    node.cached_peer_snapshot_async().await.unwrap();
    node.set_post_office_permissions(false, true);
    let retry_reads = office.state.body_read_counts();
    exchange_receive_only(&node, office.clone(), &relay, &remote.public()).await;
    assert_ne!(
        office.state.body_read_counts(),
        retry_reads,
        "missing optional mapping must fall back to a successful GET after reopen"
    );
    assert!(
        node.semantic_profile_seen(mailbox.id(), next_outer_id)
            .unwrap()
    );
    assert!(
        node.opaque_receive_cache
            .lock()
            .unwrap()
            .retained_seen_selected(
                mailbox.id(),
                &[outer_id, next_outer_id],
                &node.log.lock().unwrap(),
            )
            .unwrap()
            .is_empty(),
        "repair and cache failure must never manufacture retained custody"
    );
}

#[tokio::test]
async fn incremental_receive_compacted_profiles_survive_missing_checkpoint() {
    assert_profile_semantic_replay(0).await;
}

#[tokio::test]
async fn incremental_receive_compacted_profiles_survive_corrupt_checkpoint() {
    assert_profile_semantic_replay(1).await;
}

#[tokio::test]
async fn incremental_receive_compacted_profiles_survive_relay_store_reset() {
    assert_profile_semantic_replay(2).await;
}

#[tokio::test]
async fn incremental_receive_unknown_profile_with_older_sequence_is_not_suppressed() {
    assert_profile_semantic_replay(3).await;
}

#[tokio::test]
async fn incremental_receive_compacted_own_profiles_survive_missing_checkpoint() {
    assert_profile_semantic_replay(4).await;
}

#[tokio::test]
async fn incremental_receive_compacted_undiscovered_profiles_survive_missing_checkpoint() {
    assert_profile_semantic_replay(5).await;
}

async fn assert_profile_semantic_replay(mode: u8) {
    use crate::eventlog::sync::network::NetworkSyncStore;
    let directory = tempfile::tempdir().unwrap();
    let relay_directory = tempfile::tempdir().unwrap();
    let identity = DeviceIdentity::generate();
    let keys = identity.secret_bytes();
    let account = Account::generate();
    let account_key = account.secret_bytes();
    let remote = DeviceIdentity::generate();
    let remote_account = Account::generate();
    let proof =
        crate::discovery::Announce::new_with_account(&remote, &remote_account, "Remote", 47475);
    let (node, _, _) =
        super::super::test_support::node_with_files(directory.path(), identity, account, &proof);
    node.cached_peer_snapshot_async().await.unwrap();
    node.set_post_office_permissions(false, true);
    let relay = DeviceIdentity::generate();
    let mut office = IndexedPostOffice::open_with_lease(
        ProfileStorageLease::acquire(relay_directory.path()).unwrap(),
        &relay_directory.path().join("relay.log"),
        "pw",
        DeviceIdentity::generate(),
    )
    .unwrap();
    let conversation =
        super::super::conversation::dm_conversation_id(&node.identity.public(), &remote.public());
    let mailbox = RelayMailbox::federated(&node.identity, &remote.public()).unwrap();
    if mode == 5 {
        // A direct synchronization batch can append more than one discovery
        // page before its single profile reception pass. Keep the profiles
        // behind one full page of unrelated committed events.
        let unrelated = ConversationId::new([94; 32]);
        for revision in 1..=128 {
            node.log
                .lock()
                .unwrap()
                .append(Event::new(
                    &remote,
                    unrelated,
                    revision,
                    vec![],
                    revision,
                    0,
                    EventKind::Message,
                    vec![1],
                ))
                .unwrap();
        }
    }
    let mut profiles = Vec::new();
    for revision in 1..=12 {
        let (author, author_account, recipient) = if mode == 4 {
            (&node.identity, &node.account, remote.public())
        } else {
            (&remote, &remote_account, node.identity.public())
        };
        // Preserve the ordinary maintenance byte threshold despite the backlog.
        let avatar = (mode == 5).then(|| vec![42; 1024]);
        let payload = super::super::profile::ProfilePayload::new(author_account, avatar, revision);
        let event = Event::new(
            author,
            conversation,
            revision,
            vec![],
            revision,
            0,
            EventKind::Profile,
            crate::dm::seal(author, &recipient.x25519_pub, &payload.encode()).unwrap(),
        );
        if mode == 4 || mode == 5 {
            // Model retained historical outgoing profiles or a direct-sync
            // batch, independently of the optional relay receipt cache.
            node.log.lock().unwrap().append(event.clone()).unwrap();
        }
        office.ingest(mailbox.wrap(&event).unwrap()).unwrap();
        profiles.push(event);
    }
    exchange_receive_only(&node, office.clone(), &relay, &remote.public()).await;
    if mode == 4 || mode == 5 {
        node.process_profile_events(conversation);
    }
    assert!(
        profiles
            .iter()
            .all(|event| node.log.lock().unwrap().has(&event.id).unwrap())
    );
    let key = bincode::serialize(&(
        relay.public(),
        remote.public(),
        mailbox.id(),
        Option::<ConversationId>::None,
    ))
    .unwrap();
    let checkpoint = node
        .opaque_receive_cache
        .lock()
        .unwrap()
        .get_checkpoint(&key)
        .unwrap();
    assert!(
        checkpoint.is_some(),
        "first drain must have a durable receipt"
    );
    assert_eq!(
        node.log
            .lock()
            .unwrap()
            .compact_superseded_profiles(&conversation)
            .unwrap(),
        10
    );
    let retired: Vec<_> = profiles
        .iter()
        .map(|event| event.id)
        .filter(|id| !node.log.lock().unwrap().has(id).unwrap())
        .collect();
    assert_eq!(retired.len(), 10);
    let replacement_directory = tempfile::tempdir().unwrap();
    match mode {
        0 | 4 | 5 => node
            .opaque_receive_cache
            .lock()
            .unwrap()
            .remove_checkpoint(&key)
            .unwrap(),
        1 => assert!(
            node.opaque_receive_cache
                .lock()
                .unwrap()
                .put_checkpoint(&key, b"corrupt checkpoint")
                .unwrap()
        ),
        2 => {
            office = IndexedPostOffice::open_with_lease(
                ProfileStorageLease::acquire(replacement_directory.path()).unwrap(),
                &replacement_directory.path().join("relay.log"),
                "pw",
                DeviceIdentity::generate(),
            )
            .unwrap();
            for event in &profiles {
                office.ingest(mailbox.wrap(event).unwrap()).unwrap();
            }
        }
        3 => {}
        _ => unreachable!(),
    }
    // Real reopen retains the account-scoped semantic processing facts while
    // discarding runtime-only wrapper hints and operation state.
    drop(node);
    let (node, _, _) = super::super::test_support::node_with_files(
        directory.path(),
        DeviceIdentity::from_secret_bytes(keys.0, keys.1),
        Account::from_secret_bytes(account_key),
        &proof,
    );
    node.cached_peer_snapshot_async().await.unwrap();
    node.set_post_office_permissions(false, true);
    if mode == 3 {
        let payload = super::super::profile::ProfilePayload::new(&remote_account, None, 13);
        let unknown = Event::new(
            &remote,
            conversation,
            0,
            vec![],
            13,
            0,
            EventKind::Profile,
            crate::dm::seal(
                &remote,
                &node.identity.public().x25519_pub,
                &payload.encode(),
            )
            .unwrap(),
        );
        assert!(!profiles.iter().any(|event| event.id == unknown.id));
        office.ingest(mailbox.wrap(&unknown).unwrap()).unwrap();
        exchange_receive_only(&node, office, &relay, &remote.public()).await;
        assert!(
            node.log.lock().unwrap().has(&unknown.id).unwrap(),
            "an exact-ID processing fact must not suppress an unknown older-sequence Profile"
        );
        return;
    }
    let before = node
        .log
        .lock()
        .unwrap()
        .repository()
        .unwrap()
        .source_revision()
        .unwrap();
    exchange_receive_only(&node, office.clone(), &relay, &remote.public()).await;
    assert!(
        retired
            .iter()
            .all(|id| !node.log.lock().unwrap().has(id).unwrap()),
        "loss of optional transport hints must not resurrect semantically handled Profile bodies"
    );
    assert_eq!(
        node.log
            .lock()
            .unwrap()
            .repository()
            .unwrap()
            .source_revision()
            .unwrap(),
        before,
        "semantic replay must not append raw events or request new compaction"
    );
    let warm_reads = office.state.body_read_counts();
    exchange_receive_only(&node, office.clone(), &relay, &remote.public()).await;
    assert_eq!(
        office.state.body_read_counts(),
        warm_reads,
        "the new checkpoint must make the repaired fixed relay scope quiet"
    );
}

#[tokio::test]
async fn incremental_receive_revocation_preserves_unhandled_page_for_restore() {
    use crate::eventlog::sync::network::NetworkSyncStore;
    let directory = tempfile::tempdir().unwrap();
    let relay_directory = tempfile::tempdir().unwrap();
    let remote = DeviceIdentity::generate();
    let proof = crate::discovery::Announce::new_with_account(
        &remote,
        &Account::generate(),
        "Remote",
        47475,
    );
    let (node, _, _) = super::super::test_support::node_with_files(
        directory.path(),
        DeviceIdentity::generate(),
        Account::generate(),
        &proof,
    );
    node.cached_peer_snapshot_async().await.unwrap();
    node.set_post_office_permissions(false, true);
    let relay = DeviceIdentity::generate();
    let mut office = IndexedPostOffice::open_with_lease(
        ProfileStorageLease::acquire(relay_directory.path()).unwrap(),
        &relay_directory.path().join("relay.log"),
        "pw",
        DeviceIdentity::generate(),
    )
    .unwrap();
    let conversation =
        super::super::conversation::dm_conversation_id(&node.identity.public(), &remote.public());
    let mailbox = RelayMailbox::federated(&node.identity, &remote.public()).unwrap();
    let mut inner_ids = Vec::new();
    for sequence in 1..=2 {
        let event = Event::new(
            &remote,
            conversation,
            sequence,
            vec![],
            sequence,
            0,
            EventKind::Message,
            vec![sequence as u8; 128],
        );
        inner_ids.push(event.id);
        office.ingest(mailbox.wrap(&event).unwrap()).unwrap();
    }
    assert_eq!(
        office
            .mailbox_delta_page(&mailbox.id(), None, 64)
            .unwrap()
            .ids
            .len(),
        2
    );
    let key = bincode::serialize(&(
        relay.public(),
        remote.public(),
        mailbox.id(),
        Option::<ConversationId>::None,
    ))
    .unwrap();
    let endpoint = IndexedRelayEndpoint::new(office, None, None);
    let keys = relay.secret_bytes();
    let (client, server) = tokio::io::duplex(256 * 1024);
    let task = tokio::spawn(async move {
        let identity = DeviceIdentity::from_secret_bytes(keys.0, keys.1);
        let channel = crate::transport::SecureChannel::accept(server, &identity)
            .await
            .unwrap();
        endpoint
            .serve_connection_checked(channel, None)
            .await
            .unwrap();
    });
    let mut channel =
        crate::transport::SecureChannel::connect(client, &node.identity, Some(&relay.public()))
            .await
            .unwrap();
    let mut progress = OpaqueMailboxProgress::new(&relay.public(), &remote.public(), None, mailbox);
    assert!(
        !node
            .advance_opaque_mailbox(&mut channel, &mut progress)
            .await
            .unwrap()
    );
    assert!(
        !node
            .advance_opaque_mailbox(&mut channel, &mut progress)
            .await
            .unwrap()
    );
    let received = || {
        inner_ids
            .iter()
            .filter(|id| node.log.lock().unwrap().has(id).unwrap())
            .count()
    };
    assert_eq!(received(), 1, "fixture must pause inside a two-ID page");
    let before = node
        .opaque_receive_cache
        .lock()
        .unwrap()
        .get_checkpoint(&key)
        .unwrap();
    assert!(
        before.is_none(),
        "partial pages must not checkpoint their cursor"
    );
    node.set_post_office_permissions(false, false);
    let interrupted = node
        .advance_opaque_mailbox(&mut channel, &mut progress)
        .await;
    assert!(
        matches!(
            interrupted,
            Err(super::super::session::SessionError::Store(
                LogError::AdmissionRejected(_)
            ))
        ),
        "disabled receive must interrupt the page with an admission rejection"
    );
    assert_eq!(received(), 1);
    assert_eq!(
        node.opaque_receive_cache
            .lock()
            .unwrap()
            .get_checkpoint(&key)
            .unwrap(),
        before,
        "an unhandled ID cannot advance the saved cursor"
    );
    node.set_post_office_permissions(false, true);
    let mut done = false;
    for _ in 0..8 {
        if node
            .advance_opaque_mailbox(&mut channel, &mut progress)
            .await
            .unwrap()
        {
            done = true;
            break;
        }
    }
    assert!(done, "restored receive must finish its retained page");
    assert_eq!(
        received(),
        2,
        "the ID interrupted by revocation must be retried"
    );
    drop(channel);
    task.await.unwrap();
}

// Receive-only fixtures intentionally omit history upload: their signed DM
// bodies exercise storage/DAG admission rather than a live ratchet session.
async fn exchange_receive_only(
    node: &Node,
    office: IndexedPostOffice,
    relay: &DeviceIdentity,
    peer: &PublicIdentity,
) {
    exchange_receive_result(node, office, relay, peer)
        .await
        .unwrap();
}

async fn exchange_receive_result(
    node: &Node,
    office: IndexedPostOffice,
    relay: &DeviceIdentity,
    peer: &PublicIdentity,
) -> Result<Vec<(EventId, EventId)>, super::super::session::SessionError> {
    let keys = relay.secret_bytes();
    let endpoint = IndexedRelayEndpoint::new(office, None, None);
    let (client, server) = tokio::io::duplex(256 * 1024);
    let task = tokio::spawn(async move {
        let identity = DeviceIdentity::from_secret_bytes(keys.0, keys.1);
        let channel = crate::transport::SecureChannel::accept(server, &identity)
            .await
            .unwrap();
        endpoint
            .serve_connection_checked(channel, None)
            .await
            .unwrap();
    });
    let mut channel =
        crate::transport::SecureChannel::connect(client, &node.identity, Some(&relay.public()))
            .await
            .unwrap();
    let mailbox = RelayMailbox::federated(&node.identity, peer).unwrap();
    let result = node
        .opaque_mailbox_round(&mut channel, peer, None, mailbox)
        .await;
    drop(channel);
    task.await.unwrap();
    result
}

#[tokio::test]
async fn incremental_receive_skips_only_exact_recent_direct_wrappers() {
    use crate::eventlog::sync::network::NetworkSyncStore;
    let directory = tempfile::tempdir().unwrap();
    let relay_directory = tempfile::tempdir().unwrap();
    let remote = DeviceIdentity::generate();
    let proof = crate::discovery::Announce::new_with_account(
        &remote,
        &Account::generate(),
        "Direct source",
        47475,
    );
    let (node, _, _) = super::super::test_support::node_with_files(
        directory.path(),
        DeviceIdentity::generate(),
        Account::generate(),
        &proof,
    );
    node.cached_peer_snapshot_async().await.unwrap();
    node.set_post_office_permissions(false, true);
    let relay = DeviceIdentity::generate();
    let mut office = IndexedPostOffice::open_with_lease(
        ProfileStorageLease::acquire(relay_directory.path()).unwrap(),
        &relay_directory.path().join("relay.log"),
        "pw",
        DeviceIdentity::generate(),
    )
    .unwrap();
    let conversation =
        super::super::conversation::dm_conversation_id(&node.identity.public(), &remote.public());
    let mailbox = RelayMailbox::federated(&node.identity, &remote.public()).unwrap();
    let direct = Event::new(
        &remote,
        conversation,
        1,
        vec![],
        1,
        0,
        EventKind::Message,
        vec![42; 48 * 1024],
    );
    let missing = Event::new(
        &remote,
        conversation,
        2,
        vec![direct.id],
        2,
        0,
        EventKind::Message,
        vec![43; 48 * 1024],
    );
    let direct_outer = mailbox.wrap(&direct).unwrap();
    office.ingest(direct_outer.clone()).unwrap();
    office.ingest(mailbox.wrap(&missing).unwrap()).unwrap();
    node.log
        .lock()
        .unwrap()
        .append_durable(direct.clone())
        .unwrap();
    node.remember_direct_attachment_chunks([
        (direct.author, direct.id),
        // A missing or evicted body cannot certify the mailbox record.
        (missing.author, missing.id),
    ]);
    let before = office.state.body_read_counts();
    exchange_receive_only(&node, office.clone(), &relay, &remote.public()).await;
    let after = office.state.body_read_counts();
    assert_eq!(
        after.0 - before.0,
        1,
        "only the absent body needs a relay GET"
    );
    assert!(node.log.lock().unwrap().has(&missing.id).unwrap());
    assert!(
        node.opaque_receive_cache
            .lock()
            .unwrap()
            .retained_seen_selected(mailbox.id(), &[direct_outer.id], &node.log.lock().unwrap())
            .unwrap()
            .contains(&direct_outer.id),
        "the standard retained hint must record the exact authenticated wrapper"
    );

    // The durable proof is always checked again even after an exact match.
    node.log
        .lock()
        .unwrap()
        .drop_conversation(&conversation)
        .unwrap();
    exchange_receive_only(&node, office.clone(), &relay, &remote.public()).await;
    assert!(office.state.body_read_counts().0 > after.0);
    assert!(node.log.lock().unwrap().has(&direct.id).unwrap());
}

async fn assert_expired_preparation(
    node: &Node,
    relay: &DeviceIdentity,
    office: &IndexedPostOffice,
    remote: &PublicIdentity,
    expected: DrainPhase,
) {
    let before = office.state.body_read_counts();
    // Exhaust the idle budget during local work, before a body GET.
    let (mut channel, task) = connect(node, relay, office.clone()).await;
    let budget = DrainBudget::new(std::time::Duration::from_secs(5));
    incremental::EXPIRE_PREPARATION.set(Some(expected));
    let result = node
        .opaque_mailbox_round_confirmed_observing(
            &mut channel,
            remote,
            None,
            RelayMailbox::federated(&node.identity, remote).unwrap(),
            None,
            MailboxIntent::Duplex,
            RoundObservation::Drain(&budget, None),
        )
        .await;
    drop(channel);
    join(task).await;
    assert_eq!(
        office.state.body_read_counts(),
        before,
        "expired local preparation sent a GET"
    );
    assert!(matches!(
        result,
        Err(crate::node::session::SessionError::ResourceUnavailable)
    ));
    assert_eq!(budget.phase(), expected);
}

async fn assert_completed_drain_expiry(
    node: &Node,
    channel: &mut SecureChannel<tokio::net::TcpStream>,
    remote: &PublicIdentity,
) {
    // Use the already drained mailbox. Arm the hook after admission so
    // Receipt exercises the final save, not the initial checkpoint load.
    for phase in [DrainPhase::Control, DrainPhase::Receipt, DrainPhase::Delta] {
        let mut progress = OpaqueMailboxProgress::new(
            channel.peer_identity(),
            remote,
            None,
            RelayMailbox::federated(&node.identity, remote).unwrap(),
        );
        let budget = DrainBudget::new(std::time::Duration::from_secs(5));
        let observe = RoundObservation::Drain(&budget, None);
        assert_eq!(
            node.advance_incremental_mailbox(channel, &mut progress, &|| true, observe)
                .await
                .unwrap(),
            Some(false)
        );
        incremental::EXPIRE_PREPARATION.set(Some(phase));
        assert_eq!(
            node.advance_incremental_mailbox(channel, &mut progress, &|| true, observe)
                .await
                .unwrap(),
            Some(true),
            "a completed mailbox must not be retried"
        );
        assert_eq!(incremental::EXPIRE_PREPARATION.get(), None);
        // Only a continuation observes expiry. An overdue delta response
        // must not become local pressure during the subsequent empty turn.
        budget.begin_turn();
        let expected = if phase == DrainPhase::Delta {
            DrainExpiry::Stalled
        } else {
            DrainExpiry::LocalTurn
        };
        assert_eq!(budget.run(async {}).await, Err(expected));
    }
}

#[tokio::test]
async fn incremental_receive_batches_retained_prefix_and_fetches_new_tail() {
    retained_prefix_exchange(32, Tail::StaleHint).await;
}

// Each forced expiry advances the runtime clock past its original value.
// The relay computes first-frame deadlines from std::time, so start a fresh
// clock for the empty mailbox and advance it only after the last connection.
#[tokio::test]
async fn incremental_receive_batches_retained_prefix_and_preserves_completed_drain() {
    retained_prefix_exchange(32, Tail::None).await;
    retained_prefix_exchange(2, Tail::None).await;
}

#[tokio::test]
async fn incremental_receive_reuses_probed_miss_only_under_exact_body_claim() {
    retained_prefix_exchange(15, Tail::StaleHint).await;
    retained_prefix_exchange(1, Tail::MissingHints(1)).await;
    retained_prefix_exchange(0, Tail::MissingHints(2)).await;
}

enum Tail {
    None,
    MissingHints(usize),
    StaleHint,
}

async fn retained_prefix_exchange(retained: u64, tail: Tail) {
    use crate::eventlog::sync::network::NetworkSyncStore;
    let missing = match tail {
        Tail::None => 0,
        Tail::MissingHints(n) => n,
        Tail::StaleHint => 1,
    };
    let directory = tempfile::tempdir().unwrap();
    let relay_directory = tempfile::tempdir().unwrap();
    let remote = DeviceIdentity::generate();
    let proof = crate::discovery::Announce::new_with_account(
        &remote,
        &Account::generate(),
        "Remote",
        47475,
    );
    let (node, _, _) = super::super::test_support::node_with_files(
        directory.path(),
        DeviceIdentity::generate(),
        Account::generate(),
        &proof,
    );
    node.cached_peer_snapshot_async().await.unwrap();
    node.set_post_office_permissions(false, true);
    let relay = DeviceIdentity::generate();
    let mut office = IndexedPostOffice::open_with_lease(
        ProfileStorageLease::acquire(relay_directory.path()).unwrap(),
        &relay_directory.path().join("relay.log"),
        "pw",
        DeviceIdentity::generate(),
    )
    .unwrap();
    let conversation =
        super::super::conversation::dm_conversation_id(&node.identity.public(), &remote.public());
    let mailbox = RelayMailbox::federated(&node.identity, &remote.public()).unwrap();
    let mut previous = None;
    let mut hints = Vec::new();
    let mut tail_id = None;
    for sequence in 1..=retained + missing as u64 {
        let event = Event::new(
            &remote,
            conversation,
            sequence,
            previous.into_iter().collect(),
            sequence,
            0,
            EventKind::Message,
            vec![7; 128],
        );
        previous = Some(event.id);
        let wrapper = mailbox.wrap(&event).unwrap();
        if sequence == retained + 1 {
            tail_id = Some(wrapper.id);
        }
        if sequence <= retained || matches!(tail, Tail::StaleHint) {
            hints.push((wrapper.id, event.id));
        }
        office.ingest(wrapper).unwrap();
        if sequence <= retained {
            node.log.lock().unwrap().append_durable(event).unwrap();
        }
    }
    node.opaque_receive_cache
        .lock()
        .unwrap()
        .remember(mailbox.id(), &hints);
    let before = office.state.body_read_counts();
    incremental::RECEIVE_ENTRY_CALLS.with(|calls| calls.set(0));
    if missing == 0 {
        // A whole page can advance through retained hints, without a body GET.
        // Repeating the same drain with an empty delta must not renew it.
        for (changed, send) in [(true, false), (false, false), (false, true)] {
            if send {
                node.set_post_office_permissions(true, true);
            }
            let (mut channel, task) = connect(&node, &relay, office.clone()).await;
            let budget = DrainBudget::new(std::time::Duration::from_secs(30));
            let initial = *budget.idle.lock().unwrap();
            node.opaque_mailbox_round_confirmed_observing(
                &mut channel,
                &remote.public(),
                None,
                RelayMailbox::federated(&node.identity, &remote.public()).unwrap(),
                None,
                MailboxIntent::Duplex,
                RoundObservation::Drain(&budget, None),
            )
            .await
            .unwrap();
            let expected = if send {
                DrainPhase::Receipt
            } else {
                DrainPhase::Control
            };
            assert_eq!(budget.phase(), expected);
            if send && retained == 2 {
                assert_completed_drain_expiry(&node, &mut channel, &remote.public()).await;
            }
            drop(channel);
            join(task).await;
            assert_eq!(
                *budget.idle.lock().unwrap() > initial,
                changed,
                "only a verified nonempty retained prefix renews the idle deadline"
            );
        }
        assert_eq!(office.state.body_read_counts(), before);
        assert_eq!(
            incremental::RECEIVE_ENTRY_CALLS.with(std::cell::Cell::get),
            0,
            "retained batches must not fall through to individual receipt processing"
        );
        return;
    }
    if retained < 16 {
        let owner = node
            .opaque_body_requests
            .hold_body(mailbox.id(), tail_id.unwrap());
        let result = exchange_receive_result(&node, office.clone(), &relay, &remote.public()).await;
        assert!(matches!(
            result,
            Err(super::super::session::SessionError::ResourceUnavailable)
        ));
        assert_eq!(office.state.body_read_counts(), before);
        drop(owner);
    }
    if retained == 32 {
        for phase in [DrainPhase::Lease, DrainPhase::Receipt, DrainPhase::Control] {
            assert_expired_preparation(&node, &relay, &office, &remote.public(), phase).await;
        }
    }
    assert_expired_preparation(&node, &relay, &office, &remote.public(), DrainPhase::Entry).await;
    assert!(!node.log.lock().unwrap().has(&previous.unwrap()).unwrap());
    incremental::RECEIVE_ENTRY_CALLS.with(|calls| calls.set(0));
    incremental::SCALAR_RETAINED_READS.set(0);
    exchange_receive_only(&node, office.clone(), &relay, &remote.public()).await;
    assert_eq!(
        incremental::SCALAR_RETAINED_READS.get(),
        match tail {
            Tail::StaleHint if retained == 32 => 2,
            Tail::MissingHints(2) => 1,
            _ => 0,
        },
        "only an unprobed singleton needs a fresh hint and retained-log read"
    );
    assert!(node.log.lock().unwrap().has(&previous.unwrap()).unwrap());
    let after = office.state.body_read_counts();
    assert_eq!(
        after.0 - before.0,
        missing,
        "only missing events need relay bodies"
    );
    assert_eq!(
        incremental::RECEIVE_ENTRY_CALLS.with(std::cell::Cell::get),
        missing,
        "only missing events need individual receipt processing"
    );
    exchange_receive_only(&node, office.clone(), &relay, &remote.public()).await;
    assert_eq!(office.state.body_read_counts(), after);
}

#[tokio::test]
async fn incremental_receive_paces_unchanged_rejection_without_consuming_pending() {
    use crate::eventlog::sync::network::NetworkSyncStore;
    let directory = tempfile::tempdir().unwrap();
    let relay_directory = tempfile::tempdir().unwrap();
    let identity = DeviceIdentity::generate();
    let account = Account::generate();
    let remote = DeviceIdentity::generate();
    let proof = crate::discovery::Announce::new_with_account(
        &remote,
        &Account::generate(),
        "Remote",
        47475,
    );
    let (node, _, _) =
        super::super::test_support::node_with_files(directory.path(), identity, account, &proof);
    node.cached_peer_snapshot_async().await.unwrap();
    node.set_post_office_permissions(false, true);
    let relay = DeviceIdentity::generate();
    let mut office = IndexedPostOffice::open_with_lease(
        ProfileStorageLease::acquire(relay_directory.path()).unwrap(),
        &relay_directory.path().join("relay.log"),
        "pw",
        DeviceIdentity::generate(),
    )
    .unwrap();
    let mailbox = RelayMailbox::federated(&node.identity, &remote.public()).unwrap();
    let rejected = Event::new(
        &remote,
        ConversationId::new([42; 32]),
        1,
        vec![],
        1,
        0,
        EventKind::Message,
        vec![1; 128],
    );
    let wrapper = mailbox.wrap(&rejected).unwrap();
    let outer = wrapper.id;
    office.ingest(wrapper).unwrap();
    let proof_public = remote.public();
    let drain = || exchange_receive_only(&node, office.clone(), &relay, &proof_public);
    drain().await;
    let first = office.state.body_read_counts().0;
    assert!(
        first >= 2,
        "initial GET and first pending retry must both run"
    );
    drain().await;
    assert_eq!(office.state.body_read_counts().0, first);
    assert!(!node.log.lock().unwrap().has(&rejected.id).unwrap());
    node.set_post_office_permissions(false, false);
    node.set_post_office_permissions(false, true);
    assert_expired_preparation(&node, &relay, &office, &proof_public, DrainPhase::Retry).await;
    drain().await;
    assert!(
        office.state.body_read_counts().0 > first,
        "policy change must retry the pending ID"
    );
    let next = office.state.body_read_counts().0;
    // Age only the scheduling hints. The real relay derives its first-frame
    // deadline from std::time and must stay on the same clock as the socket.
    let age = |seconds| {
        node.opaque_upload_cache
            .lock()
            .unwrap()
            .age_rejections(std::time::Duration::from_secs(seconds));
    };
    age(31);
    let owner = node.opaque_body_requests.hold_body(mailbox.id(), outer);
    drain().await;
    assert_eq!(
        office.state.body_read_counts().0,
        next,
        "a competing retry must not refetch the rejected body"
    );
    drop(owner);
    drain().await;
    assert!(
        office.state.body_read_counts().0 > next,
        "the deferred retry must remain due after cancellation"
    );
    for delay in [60, 120, 240, 300, 300] {
        let before = office.state.body_read_counts().0;
        age(delay - 15);
        drain().await;
        assert_eq!(office.state.body_read_counts().0, before, "delay={delay}");
        age(16);
        drain().await;
        assert!(office.state.body_read_counts().0 > before, "delay={delay}");
    }
    // A sparse wake runs immediately without resetting an unchanged streak.
    let before = office.state.body_read_counts().0;
    age(601);
    drain().await;
    let sparse = office.state.body_read_counts().0;
    assert!(sparse > before);
    age(31);
    drain().await;
    assert_eq!(office.state.body_read_counts().0, sparse);
    // A new policy must interrupt even the longest wait, then start at 30 s.
    let before = office.state.body_read_counts().0;
    node.set_post_office_permissions(false, false);
    node.set_post_office_permissions(false, true);
    drain().await;
    let fresh = office.state.body_read_counts().0;
    assert!(fresh > before);
    age(31);
    drain().await;
    assert!(office.state.body_read_counts().0 > fresh);
    assert!(!node.log.lock().unwrap().has(&rejected.id).unwrap());
}

#[tokio::test]
async fn incremental_receive_repair_skips_retained_prefix_and_keeps_pending_child_across_restart() {
    use crate::eventlog::sync::network::NetworkSyncStore;
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };

    let directory = tempfile::tempdir().unwrap();
    let relay_directory = tempfile::tempdir().unwrap();
    let remote = DeviceIdentity::generate();
    let peer = remote.public();
    let proof = crate::discovery::Announce::new_with_account(
        &remote,
        &Account::generate(),
        "Remote",
        47475,
    );
    let keys = DeviceIdentity::generate().secret_bytes();
    let account = Account::generate().secret_bytes();
    let reopen = || {
        super::super::test_support::node_with_files(
            directory.path(),
            DeviceIdentity::from_secret_bytes(keys.0, keys.1),
            Account::from_secret_bytes(account),
            &proof,
        )
        .0
    };
    let node = reopen();
    node.cached_peer_snapshot_async().await.unwrap();
    node.set_post_office_permissions(false, true);
    let relay = DeviceIdentity::generate();
    let mut office = IndexedPostOffice::open_with_lease(
        ProfileStorageLease::acquire(relay_directory.path()).unwrap(),
        &relay_directory.path().join("relay.log"),
        "pw",
        DeviceIdentity::generate(),
    )
    .unwrap();
    let conversation =
        super::super::conversation::dm_conversation_id(&node.identity.public(), &peer);
    let mailbox = RelayMailbox::federated(&node.identity, &peer).unwrap();
    let message = |seq, parents| {
        Event::new(
            &remote,
            conversation,
            seq,
            parents,
            seq,
            0,
            EventKind::Message,
            vec![7; 128],
        )
    };
    let gap = message(18, vec![]);
    let late = message(19, vec![]);
    let child = message(20, vec![gap.id, late.id]);
    // The child starts repair before ordinary receipt processing reaches the gap.
    office.ingest(mailbox.wrap(&child).unwrap()).unwrap();
    let mut hints = Vec::new();
    for seq in 1..=17 {
        let event = message(seq, vec![]);
        let outer = mailbox.wrap(&event).unwrap();
        hints.push((outer.id, event.id));
        node.log.lock().unwrap().append_durable(event).unwrap();
        office.ingest(outer).unwrap();
    }
    // The second prefix has one retained event followed by a stale mapping.
    let outer = mailbox.wrap(&gap).unwrap();
    hints.push((outer.id, gap.id));
    office.ingest(outer).unwrap();
    node.opaque_receive_cache
        .lock()
        .unwrap()
        .remember(mailbox.id(), &hints);
    let recovered = Arc::new(AtomicBool::new(false));
    let observed = recovered.clone();
    *node.account_client_test_hook.lock().unwrap() = Some(Arc::new(move |_, stage| {
        if stage == "mailbox_parent_recovered" {
            observed.store(true, Ordering::Relaxed);
        }
    }));
    let before = office.state.body_read_counts().0;
    exchange_receive_only(&node, office.clone(), &relay, &peer).await;
    let reads = office.state.body_read_counts().0 - before;
    eprintln!("repair body reads: {reads}");
    assert!(
        recovered.load(Ordering::Relaxed),
        "repair itself must recover the gap"
    );
    // Allow the incoming child, its scan and retry, a scalar tail and the gap.
    assert!(
        (2..=5).contains(&reads),
        "unexpected body fetches during repair: {reads}"
    );
    assert!(node.log.lock().unwrap().has(&gap.id).unwrap());
    assert!(!node.log.lock().unwrap().has(&child.id).unwrap());
    drop(node);

    let node = reopen();
    node.cached_peer_snapshot_async().await.unwrap();
    node.set_post_office_permissions(false, true);
    let before = office.state.body_read_counts().0;
    exchange_receive_only(&node, office.clone(), &relay, &peer).await;
    let reads = office.state.body_read_counts().0 - before;
    eprintln!("repair body reads: {reads}");
    assert!(
        (1..=2).contains(&reads),
        "only the pending child needs rechecking: {reads}"
    );
    assert!(!node.log.lock().unwrap().has(&child.id).unwrap());
    let quiet = office.state.body_read_counts();
    exchange_receive_only(&node, office.clone(), &relay, &peer).await;
    assert_eq!(office.state.body_read_counts(), quiet);

    office.ingest(mailbox.wrap(&late).unwrap()).unwrap();
    exchange_receive_only(&node, office, &relay, &peer).await;
    assert!(node.log.lock().unwrap().has(&late.id).unwrap());
    assert!(node.log.lock().unwrap().has(&child.id).unwrap());
}

#[tokio::test]
async fn incremental_receive_restart_preserves_child_pending_and_repairs_missing_inner() {
    use crate::eventlog::sync::network::NetworkSyncStore;
    let directory = tempfile::tempdir().unwrap();
    let relay_directory = tempfile::tempdir().unwrap();
    let identity = DeviceIdentity::generate();
    let keys = identity.secret_bytes();
    let account = Account::generate();
    let account_key = account.secret_bytes();
    let remote = DeviceIdentity::generate();
    let proof = crate::discovery::Announce::new_with_account(
        &remote,
        &Account::generate(),
        "Remote",
        47475,
    );
    let (node, _, _) =
        super::super::test_support::node_with_files(directory.path(), identity, account, &proof);
    node.cached_peer_snapshot_async().await.unwrap();
    node.set_post_office_permissions(false, true);
    let relay = DeviceIdentity::generate();
    let mut office = IndexedPostOffice::open_with_lease(
        ProfileStorageLease::acquire(relay_directory.path()).unwrap(),
        &relay_directory.path().join("relay.log"),
        "pw",
        DeviceIdentity::generate(),
    )
    .unwrap();
    let conversation =
        super::super::conversation::dm_conversation_id(&node.identity.public(), &remote.public());
    let mailbox = RelayMailbox::federated(&node.identity, &remote.public()).unwrap();
    let parent = Event::new(
        &remote,
        conversation,
        1,
        vec![],
        1,
        0,
        EventKind::Message,
        vec![1; 128],
    );
    let child = Event::new(
        &remote,
        conversation,
        2,
        vec![parent.id],
        2,
        0,
        EventKind::Message,
        vec![2; crate::file::CHUNK_SIZE],
    );
    let child_outer = mailbox.wrap(&child).unwrap();
    office.ingest(child_outer.clone()).unwrap();
    exchange_receive_only(&node, office.clone(), &relay, &remote.public()).await;
    assert!(
        !node.log.lock().unwrap().has(&child.id).unwrap(),
        "child must remain pending while its parent is absent"
    );
    let key = bincode::serialize(&(
        relay.public(),
        remote.public(),
        mailbox.id(),
        Option::<ConversationId>::None,
    ))
    .unwrap();
    let receipt = node
        .opaque_receive_cache
        .lock()
        .unwrap()
        .get_checkpoint(&key)
        .unwrap()
        .expect("completed receive page must persist its pending IDs");
    let sealed: (Vec<u8>, Vec<u8>) = bincode::deserialize(&receipt).unwrap();
    let saved: (
        Option<mesh_talk_protocol::mailbox::rpc::MailboxCursor>,
        Vec<EventId>,
        i64,
        i64,
        [u8; 16],
        bool,
    ) = bincode::deserialize(&sealed.0).unwrap();
    assert!(saved.0.is_some());
    assert_eq!(
        saved.1,
        vec![child_outer.id],
        "restart recovery requires the exact deferred wrapper ID"
    );
    assert!(
        !saved.5,
        "a missing-parent deferral is durable rather than session-only progress"
    );
    for _ in 0..3 {
        let before = office.state.body_read_counts();
        exchange_receive_only(&node, office.clone(), &relay, &remote.public()).await;
        let after = office.state.body_read_counts();
        assert_eq!(
            after.0 - before.0,
            0,
            "unchanged blocked work must not download the same child again"
        );
    }
    drop(node);
    let (node, _, _) = super::super::test_support::node_with_files(
        directory.path(),
        DeviceIdentity::from_secret_bytes(keys.0, keys.1),
        Account::from_secret_bytes(account_key),
        &proof,
    );
    node.cached_peer_snapshot_async().await.unwrap();
    node.set_post_office_permissions(false, true);
    let before = office.state.body_read_counts();
    exchange_receive_only(&node, office.clone(), &relay, &remote.public()).await;
    assert!(
        (1..=2).contains(&(office.state.body_read_counts().0 - before.0)),
        "cold restart may reacquire one finite repair, while preserving the main receive cursor"
    );
    let before = office.state.body_read_counts();
    exchange_receive_only(&node, office.clone(), &relay, &remote.public()).await;
    assert_eq!(
        office.state.body_read_counts().0 - before.0,
        0,
        "the new hot owner must park an unchanged pending child before body reads"
    );
    // A parent arriving while the blocked retry finishes cannot be absorbed
    // into a newer quiet baseline. Its next drain must retry the saved child.
    node.opaque_upload_cache
        .lock()
        .unwrap()
        .clear_receive_repair_leases();
    let installed = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let did_install = installed.clone();
    let weak = std::sync::Arc::downgrade(&node);
    let arriving_parent = parent.clone();
    *node.account_client_test_hook.lock().unwrap() = Some(std::sync::Arc::new(move |_, phase| {
        if phase == "mailbox_repair_before_quiet"
            && !did_install.swap(true, std::sync::atomic::Ordering::SeqCst)
        {
            weak.upgrade()
                .unwrap()
                .log
                .lock()
                .unwrap()
                .append_durable(arriving_parent.clone())
                .unwrap();
        }
    }));
    exchange_receive_only(&node, office.clone(), &relay, &remote.public()).await;
    *node.account_client_test_hook.lock().unwrap() = None;
    assert!(installed.load(std::sync::atomic::Ordering::SeqCst));
    exchange_receive_only(&node, office.clone(), &relay, &remote.public()).await;
    assert!(
        node.log.lock().unwrap().has(&child.id).unwrap(),
        "local parent arrival during completion must release the blocked child"
    );
    node.log
        .lock()
        .unwrap()
        .drop_conversation(&conversation)
        .unwrap();
    exchange_receive_only(&node, office.clone(), &relay, &remote.public()).await;
    assert!(!node.log.lock().unwrap().has(&child.id).unwrap());
    let quiet_before_remote_append = office.state.body_read_counts();
    exchange_receive_only(&node, office.clone(), &relay, &remote.public()).await;
    assert_eq!(
        office.state.body_read_counts(),
        quiet_before_remote_append,
        "remote parent arrival must be tested against a currently quiet pending child"
    );
    office.ingest(mailbox.wrap(&parent).unwrap()).unwrap();
    exchange_receive_only(&node, office.clone(), &relay, &remote.public()).await;
    assert!(node.log.lock().unwrap().has(&parent.id).unwrap());
    assert!(
        node.log.lock().unwrap().has(&child.id).unwrap(),
        "the saved cursor excludes the old child; its durable pending ID must retry it after the new parent arrives"
    );
    node.log
        .lock()
        .unwrap()
        .drop_conversation(&conversation)
        .unwrap();
    assert!(!node.log.lock().unwrap().has(&child.id).unwrap());
    exchange_receive_only(&node, office, &relay, &remote.public()).await;
    assert!(node.log.lock().unwrap().has(&parent.id).unwrap());
    assert!(
        node.log.lock().unwrap().has(&child.id).unwrap(),
        "retained wrapper hints cannot suppress recovery of genuinely missing inner events"
    );
}

#[tokio::test]
async fn incremental_receive_rejects_corrupt_or_unsigned_modified_checkpoint_after_restart() {
    use crate::eventlog::sync::network::NetworkSyncStore;
    for tampered_body in [false, true] {
        let directory = tempfile::tempdir().unwrap();
        let relay_directory = tempfile::tempdir().unwrap();
        let identity = DeviceIdentity::generate();
        let keys = identity.secret_bytes();
        let account = Account::generate();
        let account_key = account.secret_bytes();
        let remote = DeviceIdentity::generate();
        let proof = crate::discovery::Announce::new_with_account(
            &remote,
            &Account::generate(),
            "Remote",
            47475,
        );
        let (node, _, _) = super::super::test_support::node_with_files(
            directory.path(),
            identity,
            account,
            &proof,
        );
        node.cached_peer_snapshot_async().await.unwrap();
        node.set_post_office_permissions(false, true);
        let relay = DeviceIdentity::generate();
        let mut office = IndexedPostOffice::open_with_lease(
            ProfileStorageLease::acquire(relay_directory.path()).unwrap(),
            &relay_directory.path().join("relay.log"),
            "pw",
            DeviceIdentity::generate(),
        )
        .unwrap();
        let conversation = super::super::conversation::dm_conversation_id(
            &node.identity.public(),
            &remote.public(),
        );
        let mailbox = RelayMailbox::federated(&node.identity, &remote.public()).unwrap();
        let parent = Event::new(
            &remote,
            conversation,
            1,
            vec![],
            1,
            0,
            EventKind::Message,
            vec![1; 128],
        );
        let child = Event::new(
            &remote,
            conversation,
            2,
            vec![parent.id],
            2,
            0,
            EventKind::Message,
            vec![2; 128],
        );
        let child_outer = mailbox.wrap(&child).unwrap();
        office.ingest(child_outer.clone()).unwrap();
        exchange_receive_only(&node, office.clone(), &relay, &remote.public()).await;
        assert!(!node.log.lock().unwrap().has(&child.id).unwrap());
        let key = bincode::serialize(&(
            relay.public(),
            remote.public(),
            mailbox.id(),
            Option::<ConversationId>::None,
        ))
        .unwrap();
        let original = node
            .opaque_receive_cache
            .lock()
            .unwrap()
            .get_checkpoint(&key)
            .unwrap()
            .expect("fixture must persist a signed pending checkpoint");
        let invalid = if tampered_body {
            // Preserve a structurally valid completed cursor and all local owner
            // bindings, but erase its pending child without signing the edit.
            // Accepting this blob would fetch only the new parent and lose child.
            let mut sealed: (Vec<u8>, Vec<u8>) = bincode::deserialize(&original).unwrap();
            let mut receipt: (
                Option<mesh_talk_protocol::mailbox::rpc::MailboxCursor>,
                Vec<EventId>,
                i64,
                i64,
                [u8; 16],
                bool,
            ) = bincode::deserialize(&sealed.0).unwrap();
            assert!(receipt.0.is_some());
            assert_eq!(receipt.1, vec![child_outer.id]);
            assert!(!receipt.5);
            receipt.1.clear();
            sealed.0 = bincode::serialize(&receipt).unwrap();
            bincode::serialize(&sealed).unwrap()
        } else {
            b"corrupt optional checkpoint".to_vec()
        };
        assert_ne!(invalid, original);
        assert!(
            node.opaque_receive_cache
                .lock()
                .unwrap()
                .put_checkpoint(&key, &invalid)
                .unwrap()
        );
        drop(node);
        office.ingest(mailbox.wrap(&parent).unwrap()).unwrap();
        let (node, _, _) = super::super::test_support::node_with_files(
            directory.path(),
            DeviceIdentity::from_secret_bytes(keys.0, keys.1),
            Account::from_secret_bytes(account_key),
            &proof,
        );
        node.cached_peer_snapshot_async().await.unwrap();
        node.set_post_office_permissions(false, true);
        exchange_receive_only(&node, office, &relay, &remote.public()).await;
        assert!(node.log.lock().unwrap().has(&parent.id).unwrap());
        assert!(
            node.log.lock().unwrap().has(&child.id).unwrap(),
            "invalid optional checkpoint must fall back to the retained mailbox: tampered_body={tampered_body}"
        );
        assert_ne!(
            node.opaque_receive_cache
                .lock()
                .unwrap()
                .get_checkpoint(&key)
                .unwrap()
                .unwrap(),
            invalid,
            "successful reconciliation must replace the rejected optional hint"
        );
    }
}

#[tokio::test]
async fn incremental_receive_multi_child_keeps_original_local_repair_baseline() {
    use crate::eventlog::sync::network::NetworkSyncStore;
    let directory = tempfile::tempdir().unwrap();
    let relay_directory = tempfile::tempdir().unwrap();
    let identity = DeviceIdentity::generate();
    let account = Account::generate();
    let remote = DeviceIdentity::generate();
    let proof = crate::discovery::Announce::new_with_account(
        &remote,
        &Account::generate(),
        "Remote",
        47475,
    );
    let (node, _, _) =
        super::super::test_support::node_with_files(directory.path(), identity, account, &proof);
    node.cached_peer_snapshot_async().await.unwrap();
    node.set_post_office_permissions(false, true);
    let relay = DeviceIdentity::generate();
    let mut office = IndexedPostOffice::open_with_lease(
        ProfileStorageLease::acquire(relay_directory.path()).unwrap(),
        &relay_directory.path().join("relay.log"),
        "pw",
        DeviceIdentity::generate(),
    )
    .unwrap();
    let conversation =
        super::super::conversation::dm_conversation_id(&node.identity.public(), &remote.public());
    let mailbox = RelayMailbox::federated(&node.identity, &remote.public()).unwrap();
    let parent = Event::new(
        &remote,
        conversation,
        1,
        vec![],
        1,
        0,
        EventKind::Message,
        vec![1; 128],
    );
    let other_parent = Event::new(
        &remote,
        conversation,
        2,
        vec![],
        2,
        0,
        EventKind::Message,
        vec![2; 128],
    );
    let child = Event::new(
        &remote,
        conversation,
        3,
        vec![parent.id],
        3,
        0,
        EventKind::Message,
        vec![3; 128],
    );
    let other_child = Event::new(
        &remote,
        conversation,
        4,
        vec![other_parent.id],
        4,
        0,
        EventKind::Message,
        vec![4; 128],
    );
    office.ingest(mailbox.wrap(&child).unwrap()).unwrap();
    office.ingest(mailbox.wrap(&other_child).unwrap()).unwrap();
    exchange_receive_only(&node, office.clone(), &relay, &remote.public()).await;
    assert!(!node.log.lock().unwrap().has(&child.id).unwrap());
    node.opaque_upload_cache
        .lock()
        .unwrap()
        .clear_receive_repair_leases();
    let installed = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let did_install = installed.clone();
    let weak = std::sync::Arc::downgrade(&node);
    *node.account_client_test_hook.lock().unwrap() = Some(std::sync::Arc::new(move |_, phase| {
        if phase == "mailbox_repair_before_quiet"
            && !did_install.swap(true, std::sync::atomic::Ordering::SeqCst)
        {
            weak.upgrade()
                .unwrap()
                .log
                .lock()
                .unwrap()
                .append_durable(parent.clone())
                .unwrap();
        }
    }));
    exchange_receive_only(&node, office.clone(), &relay, &remote.public()).await;
    *node.account_client_test_hook.lock().unwrap() = None;
    assert!(installed.load(std::sync::atomic::Ordering::SeqCst));
    exchange_receive_only(&node, office.clone(), &relay, &remote.public()).await;
    assert!(
        node.log.lock().unwrap().has(&child.id).unwrap(),
        "a later blocked child cannot absorb an earlier child's arriving parent into quiet work"
    );
    assert!(!node.log.lock().unwrap().has(&other_child.id).unwrap());
}

#[tokio::test]
async fn incremental_receive_completed_media_replay_keeps_repair_epoch_and_restores_missing_bytes()
{
    for size in [1024, crate::file::CHUNK_SIZE + 1024] {
        check_completed_media_replay(size).await;
    }
}

async fn check_completed_media_replay(size: usize) {
    use super::super::test_support::node_with_files;
    use crate::discovery::Announce;
    use crate::eventlog::sync::network::NetworkSyncStore;

    let ad = tempfile::tempdir().unwrap();
    let bd = tempfile::tempdir().unwrap();
    let rd = tempfile::tempdir().unwrap();
    let alice = DeviceIdentity::generate();
    let bob = DeviceIdentity::generate();
    let aa = Account::generate();
    let bob_account = Account::generate();
    let ap = Announce::new_with_account(&alice, &aa, "Alice", 47475);
    let bp = Announce::new_with_account(&bob, &bob_account, "Bob", 47476);
    let (a, _, _) = node_with_files(ad.path(), alice, aa, &bp);
    let (b, _, _) = node_with_files(bd.path(), bob, bob_account, &ap);
    a.cached_peer_snapshot_async().await.unwrap();
    b.cached_peer_snapshot_async().await.unwrap();
    b.set_post_office_permissions(false, true);
    let relay = DeviceIdentity::generate();
    let mut office = IndexedPostOffice::open_with_lease(
        ProfileStorageLease::acquire(rd.path()).unwrap(),
        &rd.path().join("relay.log"),
        "pw",
        DeviceIdentity::generate(),
    )
    .unwrap();
    let peer = a.identity.public();
    let mailbox = RelayMailbox::federated(&b.identity, &peer).unwrap();
    let path = ad.path().join("preview.png");
    let mut bytes = vec![6; size];
    bytes[..8].copy_from_slice(b"\x89PNG\r\n\x1a\n");
    std::fs::write(&path, &bytes).unwrap();
    let (id, file) = a
        .enqueue_file_to_account(&b.account_id(), &path, crate::file::FileKind::Media)
        .await
        .unwrap();
    let manifest = a.delivery.lock().unwrap().message(id).unwrap().destinations[0]
        .event
        .clone();
    b.log
        .lock()
        .unwrap()
        .append_durable(manifest.clone())
        .unwrap();
    b.process_file_events(manifest.conversation_id);
    let chunks = a.log.lock().unwrap().events(&file).unwrap();
    assert_eq!(chunks.len(), size.div_ceil(crate::file::CHUNK_SIZE));
    for chunk in &chunks {
        office.ingest(mailbox.wrap(chunk).unwrap()).unwrap();
    }
    let epoch = || {
        b.log
            .lock()
            .unwrap()
            .repository()
            .unwrap()
            .receive_repair_revision()
            .unwrap()
    };
    // The first admission may invalidate its own page when completion retires the chunks.
    let first = exchange_receive_result(&b, office.clone(), &relay, &peer).await;
    assert!(
        matches!(
            first,
            Ok(_)
                | Err(super::super::session::SessionError::Store(
                    LogError::StaleCursor
                ))
        ),
        "{first:?}"
    );
    assert_eq!(b.read_media(file).unwrap(), bytes);
    assert!(b.has_verified_file_completion(file));
    assert!(b.log.lock().unwrap().events(&file).unwrap().is_empty());
    let completed = epoch();
    let (mut channel, task) = connect(&b, &relay, office.clone()).await;
    let replay = b
        .opaque_mailbox_round(&mut channel, &peer, None, mailbox)
        .await;
    drop(channel);
    join(task).await;
    assert_eq!(
        epoch(),
        completed,
        "replayed media must not be inserted and pruned again"
    );
    replay.unwrap();
    let reads = office.state.body_read_counts();
    exchange_receive_only(&b, office.clone(), &relay, &peer).await;
    assert_eq!(office.state.body_read_counts(), reads);
    assert!(b.log.lock().unwrap().events(&file).unwrap().is_empty());

    b.media.remove(file).unwrap();
    let other = ConversationId::new([172; 32]);
    b.append_event(other, EventKind::Message, vec![0; 64])
        .unwrap();
    b.log.lock().unwrap().drop_conversation(&other).unwrap();
    let restored = exchange_receive_result(&b, office.clone(), &relay, &peer).await;
    assert!(
        matches!(
            restored,
            Ok(_)
                | Err(super::super::session::SessionError::Store(
                    LogError::StaleCursor
                ))
        ),
        "{restored:?}"
    );
    assert_eq!(b.read_media(file).unwrap(), bytes);
    exchange_receive_only(&b, office, &relay, &peer).await;
}
