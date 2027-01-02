use super::*;
use crate::identity::{account::Account, device::DeviceIdentity};
use crate::postoffice::{IndexedPostOffice, federation::IndexedRelayEndpoint};
use crate::storage::profile::ProfileStorageLease;

async fn exchange(
    node: &Node,
    office: IndexedPostOffice,
    relay: &DeviceIdentity,
    peer: &PublicIdentity,
    conversation: ConversationId,
) {
    // This fixture explicitly selects the federated mailbox and therefore
    // exercises the same bridge permission required by production routing.
    node.set_bridge_discovery_enabled(true);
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
    let confirm = node
        .log
        .lock()
        .unwrap()
        .repository()
        .unwrap()
        .authored_header(
            &conversation,
            crate::eventlog::Author::from_ed25519(node.identity.public().ed25519_pub),
            1,
        )
        .unwrap()
        .map(|header| header.id);
    let uploaded = node
        .opaque_mailbox_round_confirmed(
            &mut channel,
            peer,
            Some(conversation),
            mailbox,
            confirm,
            MailboxIntent::Duplex,
        )
        .await
        .unwrap();
    if let Some(first) = confirm {
        assert!(
            uploaded.iter().any(|(inner, _)| *inner == first),
            "exact custody target must survive bounded recent results, including old targets beyond 64 events"
        );
    }
    drop(channel);
    task.await.unwrap();
}

#[tokio::test]
async fn incremental_pending_consent_without_publication_stays_quiet_until_decision_changes() {
    use crate::{
        discovery::Announce, eventlog::sync::network::NetworkSyncStore, file::FileManifest,
    };
    use std::sync::Arc;
    let directory = tempfile::tempdir().unwrap();
    let relay_directory = tempfile::tempdir().unwrap();
    let sender = DeviceIdentity::generate();
    let proof = Announce::new_with_account(&sender, &Account::generate(), "Sender", 47475);
    let (node, _, _) = super::super::test_support::node_with_files(
        directory.path(),
        DeviceIdentity::generate(),
        Account::generate(),
        &proof,
    );
    node.set_bridge_discovery_enabled(true);
    node.set_attachment_global_auto(false).unwrap();
    node.cached_peer_snapshot_async().await.unwrap();
    let unrelated = DeviceIdentity::generate().public();
    node.append_profile_publication(&unrelated, b"initial", None)
        .unwrap();
    let conversation =
        super::super::conversation::dm_conversation_id(&sender.public(), &node.identity.public());
    let mut offers = Vec::new();
    for index in 1..=8u8 {
        let manifest = FileManifest {
            name: "empty.txt".into(),
            size: 0,
            mime: "text/plain".into(),
            checksum: crate::file::file_checksum(&[]),
            file_key: [3; 32],
            file_conv: ConversationId::new([index; 32]),
            chunk_count: 1,
        };
        let original = Event::new(
            &sender,
            conversation,
            u64::from(index),
            vec![],
            u64::from(index),
            1,
            EventKind::FileManifest,
            crate::dm::seal(
                &sender,
                &node.identity.public().x25519_pub,
                &manifest.encode(),
            )
            .unwrap(),
        );
        offers.push((manifest.file_conv, original.id));
        node.accept_manifest_event(
            &original,
            &proof,
            super::super::received_log::ReceivedEntry {
                event_id: original.id,
                conversation,
                from: sender.user_id(),
                wall_clock: 1,
                plaintext: manifest.encode(),
            },
        )
        .unwrap();
    }
    assert!(
        node.file_consent_events(&sender.public())
            .unwrap()
            .is_empty()
    );
    // Missing retained evidence is unqualified, and a failed canonical read
    // remains an error rather than becoming no-control scheduling knowledge.
    assert!(
        node.prepare_file_consent_controls(
            &sender.public(),
            &[(ConversationId::new([99; 32]), EventId::new([99; 32]))],
            false,
        )
        .unwrap()
        .is_empty()
    );
    node.log.lock().unwrap().fail_read_for(Some(offers[0].1));
    let failed = node.prepare_file_consent_controls(&sender.public(), &offers, false);
    node.log.lock().unwrap().fail_read_for(None);
    assert!(failed.is_err());
    assert_eq!(
        node.opaque_upload_cache
            .lock()
            .unwrap()
            .observed_control_hints(),
        0
    );
    let qualified = node
        .prepare_file_consent_controls(&sender.public(), &offers, false)
        .unwrap();
    assert_eq!(
        qualified.len(),
        offers.len(),
        "the same exact offers recover after read admission returns"
    );
    assert!(qualified.iter().all(|outcome| matches!(
        outcome,
        super::super::file_consent::ConsentControlOutcome::PendingNoPublishedControl(..)
    )));
    let relay = DeviceIdentity::generate();
    let office = IndexedPostOffice::open_with_lease(
        ProfileStorageLease::acquire(relay_directory.path()).unwrap(),
        &relay_directory.path().join("relay.log"),
        "pw",
        DeviceIdentity::generate(),
    )
    .unwrap();
    // Mutate real policy after the helper returns. It must not learn a
    // no-control result across even an off/on transition with the same value.
    incremental::CONTROL_SCOPE_READS.with(|reads| reads.set(0));
    let changed = Arc::new(std::sync::atomic::AtomicBool::new(false));
    *node.account_client_test_hook.lock().unwrap() = Some(Arc::new({
        let changed = changed.clone();
        let weak = Arc::downgrade(&node);
        move |_, phase| {
            if phase == "pending_controls_checked"
                && !changed.swap(true, std::sync::atomic::Ordering::SeqCst)
            {
                let node = weak.upgrade().unwrap();
                node.set_attachment_global_auto(true).unwrap();
                node.set_attachment_global_auto(false).unwrap();
            }
        }
    }));
    counted_scope_exchange(
        &node,
        office.clone(),
        &relay,
        &sender.public(),
        conversation,
        true,
        None,
    )
    .await;
    *node.account_client_test_hook.lock().unwrap() = None;
    assert!(changed.load(std::sync::atomic::Ordering::SeqCst));
    assert_eq!(
        incremental::CONTROL_SCOPE_READS.with(|reads| reads.get()),
        2,
        "one scope must bracket preparation with a fresh check before admission"
    );
    assert_eq!(
        node.opaque_upload_cache
            .lock()
            .unwrap()
            .observed_control_hints(),
        0,
        "changed scope after a qualified empty result must prevent hint admission"
    );
    // Warm the real mailbox and any one-time discovery checkpoint. This is a
    // fixed setup allowance, not retry-until-success or a warmed policy mock.
    for _ in 0..2 {
        counted_scope_exchange(
            &node,
            office.clone(),
            &relay,
            &sender.public(),
            conversation,
            true,
            None,
        )
        .await;
    }
    for (_, manifest) in &offers {
        assert!(
            node.file_consent
                .lock()
                .unwrap()
                .published_control_with_decision(*manifest)
                .unwrap()
                .is_none()
        );
    }
    // Advancing another peer's durable discovery cursor must not make us
    // reopen the eight already-qualified offers in this mailbox.
    let database = node.storage.database();
    let commits = database.successful_write_commits();
    node.file_consent
        .lock()
        .unwrap()
        .advance_offer_scan(&relay.public().ed25519_pub, 0, 1)
        .unwrap();
    assert_eq!(database.successful_write_commits(), commits + 1);
    node.append_profile_publication(&unrelated, b"updated", None)
        .unwrap();
    super::super::file_consent::offered_observations::reset();
    incremental::CONTROL_SCOPE_READS.with(|reads| reads.set(0));
    let (_, custody, _) = counted_scope_exchange(
        &node,
        office.clone(),
        &relay,
        &sender.public(),
        conversation,
        true,
        None,
    )
    .await;
    assert_eq!(
        incremental::CONTROL_SCOPE_READS.with(|reads| reads.get()),
        1,
        "a nonempty page still needs current scope evidence to reuse pending hints"
    );
    assert_eq!(
        super::super::file_consent::offered_observations::count(),
        0,
        "fully checked pending offers with no published control must not repeat preparation under unchanged inputs"
    );
    assert_eq!(
        custody, 0,
        "no-control scheduling evidence is not relay custody"
    );
    for (_, manifest) in &offers {
        assert!(
            node.file_consent
                .lock()
                .unwrap()
                .published_control_with_decision(*manifest)
                .unwrap()
                .is_none()
        );
    }

    // Mixed page with an unpublished pending prefix. The previous signed
    // acceptance has never reached this relay. Reverse it between discovery
    // and selection, before the first upload (no prior HAVE to force a recheck).
    let (last_file, last_manifest) = offers[7];
    node.decide_attachment(last_file, true).unwrap();
    let old = node
        .direct_file_consent_control(&sender.public(), last_file, last_manifest)
        .unwrap()
        .unwrap();
    assert_eq!(
        super::super::file_consent::Decision::open(&old)
            .unwrap()
            .decision,
        crate::node::ReceiveDecision::Accepted
    );
    let reversed = Arc::new(std::sync::atomic::AtomicBool::new(false));
    *node.account_client_test_hook.lock().unwrap() = Some(Arc::new({
        let reversed = reversed.clone();
        let weak = Arc::downgrade(&node);
        move |_, phase| {
            if phase == "consent_controls_prepared"
                && !reversed.swap(true, std::sync::atomic::Ordering::SeqCst)
            {
                weak.upgrade()
                    .unwrap()
                    .decide_attachment(last_file, false)
                    .unwrap();
            }
        }
    }));
    counted_scope_exchange(
        &node,
        office.clone(),
        &relay,
        &sender.public(),
        conversation,
        true,
        None,
    )
    .await;
    *node.account_client_test_hook.lock().unwrap() = None;
    assert!(reversed.load(std::sync::atomic::Ordering::SeqCst));
    let mailbox = RelayMailbox::federated(&node.identity, &sender.public()).unwrap();
    let (fresh, decision) = node
        .file_consent
        .lock()
        .unwrap()
        .published_control_with_decision(last_manifest)
        .unwrap()
        .unwrap();
    assert_eq!(decision.decision, crate::node::ReceiveDecision::Declined);
    for (event, expected) in [(&old, false), (&fresh, true)] {
        assert_eq!(
            NetworkSyncStore::durable_have(
                &office,
                &mailbox.id(),
                &mailbox.wrap(event).unwrap().id,
            )
            .unwrap(),
            expected
        );
    }
    // Freeze local receive mutations so this real append changes only the
    // remote mailbox. Seven unpublished offers and one confirmed refusal
    // share the same author and discovery page.
    node.set_post_office_permissions(true, false);
    for _ in 0..2 {
        counted_scope_exchange(
            &node,
            office.clone(),
            &relay,
            &sender.public(),
            conversation,
            true,
            None,
        )
        .await;
    }
    // A single expired pending offer ahead of the refusal must not
    // force the still-confirmed refusal back through full preparation.
    for (ordinal, expected_checks) in [(99, 0), (100, 1)] {
        if expected_checks == 1 {
            node.expire_pending_consent_for_test(offers[0]);
        }
        let before = office
            .mailbox_delta_page(&mailbox.id(), None, 64)
            .unwrap()
            .cursor;
        assert!(before.first_seen.is_some());
        let extra = Event::new(
            &sender,
            conversation,
            ordinal,
            vec![],
            ordinal,
            1,
            EventKind::Message,
            crate::dm::seal(&sender, &node.identity.public().x25519_pub, b"same mailbox").unwrap(),
        );
        let mut writer = office.clone();
        NetworkSyncStore::ingest(&mut writer, mailbox.wrap(&extra).unwrap()).unwrap();
        let after = office
            .mailbox_delta_page(&mailbox.id(), None, 64)
            .unwrap()
            .cursor;
        assert!(before.accepts(&after));
        assert!(before.revision < after.revision && before.after < after.after);
        super::super::file_consent::offered_observations::reset();
        let (_, probes, _) = recorded_scope_exchange(
            &node,
            office.clone(),
            &relay,
            &sender.public(),
            conversation,
            true,
            None,
            MailboxIntent::Duplex,
        )
        .await;
        assert_eq!(
            super::super::file_consent::offered_observations::count(),
            expected_checks
        );
        let confirmed = (mailbox.id(), mailbox.wrap(&fresh).unwrap().id, true);
        assert_eq!(
            probes.iter().filter(|&&probe| probe == confirmed).count(),
            1
        );
    }
    node.set_post_office_permissions(true, true);

    // Restore a quiet hint for the direct-request check below.
    counted_scope_exchange(
        &node,
        office.clone(),
        &relay,
        &sender.public(),
        conversation,
        true,
        None,
    )
    .await;

    // Direct requests explicitly include Pending and must bypass a quiet
    // background hint, performing the original current-offer checks.
    let (file, manifest) = offers[0];
    super::super::file_consent::offered_observations::reset();
    let pending = node
        .direct_file_consent_control(&sender.public(), file, manifest)
        .unwrap()
        .expect("direct include_pending must remain available");
    assert_eq!(
        super::super::file_consent::Decision::open(&pending)
            .unwrap()
            .decision,
        crate::node::ReceiveDecision::Pending,
    );
    assert_eq!(super::super::file_consent::offered_observations::count(), 1);
    counted_scope_exchange(
        &node,
        office.clone(),
        &relay,
        &sender.public(),
        conversation,
        true,
        None,
    )
    .await;
    assert!(NetworkSyncStore::durable_have(
        &office, &mailbox.id(), &mailbox.wrap(&pending).unwrap().id,
    ).unwrap(), "a newly published Pending control invalidates the no-control hint");

    // A real user decision changes the same offer. Its exact replacement must
    // reach actual relay custody on the next ordinary round, without a timer.
    node.decide_attachment(file, false).unwrap();
    counted_scope_exchange(
        &node,
        office.clone(),
        &relay,
        &sender.public(),
        conversation,
        true,
        None,
    )
    .await;
    let (declined, decision) = node
        .file_consent
        .lock()
        .unwrap()
        .published_control_with_decision(manifest)
        .unwrap()
        .unwrap();
    assert_eq!(decision.decision, crate::node::ReceiveDecision::Declined);
    assert_ne!(declined.id, pending.id);
    assert!(
        NetworkSyncStore::durable_have(
            &office,
            &mailbox.id(),
            &mailbox.wrap(&declined).unwrap().id,
        )
        .unwrap(),
        "the current explicit refusal must not inherit a pending scheduling hint"
    );
}

#[tokio::test]
async fn incremental_mailbox_revalidates_only_the_selected_consent_offer() {
    Box::pin(assert_incremental_consent_offer_selection(false)).await;
}

#[tokio::test]
async fn unrelated_relay_mailbox_keeps_send_only_consent_quiet() {
    Box::pin(assert_incremental_consent_offer_selection(true)).await;
}

async fn assert_incremental_consent_offer_selection(send_only: bool) {
    use crate::{
        discovery::Announce, eventlog::sync::network::NetworkSyncStore, file::FileManifest,
    };
    let directory = tempfile::tempdir().unwrap();
    let relay_directory = tempfile::tempdir().unwrap();
    let sender = DeviceIdentity::generate();
    let proof = Announce::new_with_account(&sender, &Account::generate(), "Sender", 47475);
    let (node, _, _) = super::super::test_support::node_with_files(
        directory.path(),
        DeviceIdentity::generate(),
        Account::generate(),
        &proof,
    );
    node.set_bridge_discovery_enabled(true);
    if send_only {
        // Exercise the production send-only delta path: every fresh adapter
        // supplies prior=None, even when its outgoing completion is qualified.
        node.set_post_office_permissions(true, false);
    }
    node.set_attachment_global_auto(true).unwrap();
    node.cached_peer_snapshot_async().await.unwrap();
    let unrelated = DeviceIdentity::generate().public();
    node.append_profile_publication(&unrelated, b"initial", None)
        .unwrap();
    let conversation =
        super::super::conversation::dm_conversation_id(&sender.public(), &node.identity.public());
    for index in 1..=8u8 {
        let manifest = FileManifest {
            name: "empty.txt".into(),
            size: 0,
            mime: "text/plain".into(),
            checksum: crate::file::file_checksum(&[]),
            file_key: [3; 32],
            file_conv: ConversationId::new([index; 32]),
            chunk_count: 1,
        };
        let original = Event::new(
            &sender,
            conversation,
            u64::from(index),
            vec![],
            u64::from(index),
            1,
            EventKind::FileManifest,
            crate::dm::seal(
                &sender,
                &node.identity.public().x25519_pub,
                &manifest.encode(),
            )
            .unwrap(),
        );
        node.accept_manifest_event(
            &original,
            &proof,
            super::super::received_log::ReceivedEntry {
                event_id: original.id,
                conversation,
                from: sender.user_id(),
                wall_clock: 1,
                plaintext: manifest.encode(),
            },
        )
        .unwrap();
    }
    let mut expected = node.file_consent_events(&sender.public()).unwrap();
    assert_eq!(
        expected.len(),
        8,
        "all eight actual controls must be eligible"
    );
    let relay = DeviceIdentity::generate();
    let office = IndexedPostOffice::open_with_lease(
        ProfileStorageLease::acquire(relay_directory.path()).unwrap(),
        &relay_directory.path().join("relay.log"),
        "pw",
        DeviceIdentity::generate(),
    )
    .unwrap();
    super::super::file_consent::offered_observations::reset();
    counted_scope_exchange(
        &node,
        office.clone(),
        &relay,
        &sender.public(),
        conversation,
        true,
        None,
    )
    .await;
    let checks = super::super::file_consent::offered_observations::count();
    let mailbox = RelayMailbox::federated(&node.identity, &sender.public()).unwrap();
    for control in &expected {
        let wrapper = mailbox.wrap(control).unwrap();
        assert!(
            NetworkSyncStore::durable_have(&office, &mailbox.id(), &wrapper.id).unwrap(),
            "every current signed consent control must reach actual relay custody"
        );
    }
    assert_eq!(
        checks,
        expected.len(),
        "admit each signed control once, without preparing the whole page before selection"
    );
    // The first completed exchange may publish its final receive checkpoint.
    // One unchanged round establishes stable local/remote control evidence.
    counted_scope_exchange(
        &node,
        office.clone(),
        &relay,
        &sender.public(),
        conversation,
        true,
        None,
    )
    .await;
    node.storage.participant_database().unwrap().transaction(|connection| {
            connection.execute_batch("CREATE TEMP TABLE quiet_consent_probe(value INTEGER); INSERT INTO quiet_consent_probe VALUES(1),(2),(3); UPDATE main.participant_profile SET singleton=singleton WHERE 0")?;
        Ok(())
    }).unwrap();
    // Another real sync operation may build and retire a disposable SQL
    // selection while retained history and authorization remain unchanged.
    // Its bookkeeping must not invalidate confirmed consent work evidence.
    {
        let store = node.sync_store(&sender.public());
        let guarded = store.lock().unwrap();
        let view = NetworkSyncStore::open_view(&*guarded, &conversation).unwrap();
        let mut ready = false;
        for _ in 0..128 {
            if NetworkSyncStore::prepare_view_step(
                &*guarded,
                &view,
                crate::eventlog::sync::network::PreparationBudget::default(),
            )
            .unwrap()
            .ready
            {
                ready = true;
                break;
            }
        }
        assert!(ready, "real independent selection must finish preparation");
        drop(view);
    }
    // An independent mailbox may durably advance its transport checkpoint.
    // That is not a consent policy/source mutation for this settled mailbox.
    assert!(
        node.opaque_receive_cache
            .lock()
            .unwrap()
            .put_checkpoint(b"independent-mailbox-progress", b"transport-progress")
            .unwrap()
    );
    // Scheduling a separate channel and retiring its queue entry changes no
    // retained source or consent authority for this settled mailbox.
    let scheduling_only = ConversationId::new([0xe7; 32]);
    node.channel_checkpoints
        .queue_runtime(scheduling_only)
        .unwrap();
    node.channel_checkpoints
        .finish_runtime(scheduling_only, None)
        .unwrap();
    super::super::file_consent::offered_observations::reset();
    let (_, custody, _) = counted_scope_exchange(
        &node,
        office.clone(),
        &relay,
        &sender.public(),
        conversation,
        true,
        None,
    )
    .await;
    assert_eq!(
        super::super::file_consent::offered_observations::count(),
        0,
        "unchanged confirmed consent controls must not rehydrate historical offers on every mailbox poll"
    );
    assert_eq!(
        custody, 0,
        "unchanged control evidence must not repeat per-event HAVE requests"
    );
    if !send_only {
        // Age only local scheduling metadata after the real Noise exchange has
        // proved all eight signed controls are in durable relay custody.
        assert_eq!(
            node.age_quiet_consent_hints_for_test(std::time::Duration::from_secs(75)),
            expected.len()
        );
        // Publishing unrelated encrypted bytes changes the locator inventory,
        // but no policy, offer, completion or signed control in this mailbox.
        let database = node.storage.participant_database().unwrap();
        let stamp = database.work_hint_stamp().unwrap().unwrap();
        let writes = database.successful_write_commits();
        let changes = database.subscribe_source_changes();
        node.media
            .store_bytes(
                ConversationId::new([0xd3; 32]),
                "unrelated.png",
                b"unrelated",
            )
            .unwrap();
        let published = database.successful_write_commits() - writes;
        assert!(changes.has_changed().unwrap());
        let unchanged = database.work_hint_stamp().unwrap() == Some(stamp);
        let reads = crate::storage::database::observations::READ_GUARDS.get();
        super::super::file_consent::offered_observations::reset();
        let (_, custody, _) = counted_scope_exchange(
            &node,
            office.clone(),
            &relay,
            &sender.public(),
            conversation,
            true,
            None,
        )
        .await;
        let selections = super::super::file_consent::offered_observations::count();
        let guards = crate::storage::database::observations::READ_GUARDS.get() - reads;
        eprintln!(
            "unrelated media commits={published} unchanged={unchanged} guards={guards} selections={selections} custody={custody}"
        );
        assert_eq!(
            selections, 0,
            "confirmed controls must stay quiet at 75 seconds"
        );
        assert!(unchanged);
        assert_eq!(published, 2);
        assert_eq!(
            custody, 0,
            "unchanged confirmed controls must not repeat HAVE before sparse repair"
        );
        let before = database.work_hint_stamp().unwrap().unwrap();
        let changes = database.subscribe_source_changes();
        node.append_profile_publication(&unrelated, b"updated", None)
            .unwrap();
        assert!(changes.has_changed().unwrap());
        assert_ne!(database.work_hint_stamp().unwrap(), Some(before));
        super::super::file_consent::offered_observations::reset();
        let (_, custody, _) = counted_scope_exchange(
            &node,
            office.clone(),
            &relay,
            &sender.public(),
            conversation,
            true,
            None,
        )
        .await;
        assert_eq!(
            (
                super::super::file_consent::offered_observations::count(),
                custody
            ),
            (0, 0),
            "a local profile append must not reopen confirmed attachment controls"
        );
        // Continue from the original check time. A quiet read must not renew it:
        // 75 + 226 seconds crosses the finite 300-second repair deadline.
        super::super::file_consent::signature_observations::reset();
        assert_eq!(
            node.age_quiet_consent_hints_for_test(std::time::Duration::from_secs(226)),
            expected.len()
        );
        super::super::file_consent::offered_observations::reset();
        let (_, custody, _) = counted_scope_exchange(
            &node,
            office.clone(),
            &relay,
            &sender.public(),
            conversation,
            true,
            None,
        )
        .await;
        assert_eq!(
            super::super::file_consent::offered_observations::count(),
            expected.len(),
            "301-second sparse repair must recheck each offer exactly once on a positive HAVE"
        );
        assert_eq!(
            super::super::file_consent::signature_observations::count(),
            0,
            "queuing unchanged verified controls must not verify their signatures again"
        );
        assert!(
            custody >= expected.len(),
            "expired scheduling evidence must resume actual per-control HAVE"
        );
        // The profile append above required a fresh producer observation.
        // Run the next hour against an unchanged local source and real relay.
        let mut history = Vec::new();
        let mut guards = 0;
        for _ in 0..12 {
            assert_eq!(
                node.age_quiet_consent_hints_for_test(std::time::Duration::from_secs(301)),
                expected.len()
            );
            super::super::file_consent::offered_observations::reset();
            let reads = crate::storage::database::observations::READ_GUARDS.get();
            let (_, probes, uploads) = counted_scope_exchange(
                &node,
                office.clone(),
                &relay,
                &sender.public(),
                conversation,
                true,
                None,
            )
            .await;
            guards += crate::storage::database::observations::READ_GUARDS.get() - reads;
            assert!(uploads.is_empty());
            history.push((
                super::super::file_consent::offered_observations::count(),
                probes,
            ));
        }
        eprintln!("stable encrypted consent hour guards={guards} history={history:?}");
        assert_eq!(
            guards, 168,
            "four baseline reads per turn plus five per due offer"
        );
        for (i, counts) in history.into_iter().enumerate() {
            let due = if matches!(i, 0 | 2 | 6) {
                expected.len()
            } else {
                0
            };
            assert_eq!(counts, (due, due), "five-minute turn {}", i + 1);
        }
    }
    if send_only {
        assert!(!node.relay_receive_allowed(&relay.public()));
        assert!(node.relay_send_allowed(&relay.public()));
        let before = office
            .mailbox_delta_page(&mailbox.id(), None, 64)
            .unwrap()
            .cursor;
        let other_sender = DeviceIdentity::generate();
        let other_recipient = DeviceIdentity::generate();
        let other_mailbox =
            RelayMailbox::federated(&other_sender, &other_recipient.public()).unwrap();
        let other_before = office
            .mailbox_delta_page(&other_mailbox.id(), None, 64)
            .unwrap()
            .cursor;
        assert_ne!(other_mailbox.id(), mailbox.id());
        let inner = Event::new(
            &other_sender,
            ConversationId::new([0xc1; 32]),
            1,
            vec![],
            1,
            1,
            EventKind::Message,
            crate::dm::seal(
                &other_sender,
                &other_recipient.public().x25519_pub,
                b"unrelated mailbox fixture",
            )
            .unwrap(),
        );
        let wrapper = other_mailbox.wrap(&inner).unwrap();
        let mut relay_writer = office.clone();
        NetworkSyncStore::ingest(&mut relay_writer, wrapper.clone()).unwrap();
        assert!(NetworkSyncStore::durable_have(&office, &other_mailbox.id(), &wrapper.id).unwrap());
        let after = office
            .mailbox_delta_page(&mailbox.id(), None, 64)
            .unwrap()
            .cursor;
        assert_eq!(after.store_uuid, before.store_uuid);
        assert_eq!(after.conversation, before.conversation);
        assert_eq!(after.epoch, before.epoch);
        assert_eq!(after.first_seen, before.first_seen);
        assert_eq!(after.revision, before.revision);
        assert_eq!(
            after.after, before.after,
            "unrelated mailbox writes cannot advance this mailbox's checkpoint"
        );
        let other_after = office
            .mailbox_delta_page(&other_mailbox.id(), None, 64)
            .unwrap()
            .cursor;
        assert!(
            other_after.after > other_before.after,
            "the mailbox that received the real wrapper must advance"
        );
        super::super::file_consent::offered_observations::reset();
        let writes = node.storage.database().successful_write_commits();
        let (_, custody, _) = counted_scope_exchange(
            &node,
            office.clone(),
            &relay,
            &sender.public(),
            conversation,
            true,
            None,
        )
        .await;
        assert_eq!(
            super::super::file_consent::offered_observations::count(),
            0,
            "an unrelated relay mailbox must not rehydrate the eight settled consent offers"
        );
        assert_eq!(
            custody, 0,
            "unrelated mailbox traffic cannot repay settled control HAVE"
        );
        assert_eq!(
            node.storage.database().successful_write_commits(),
            writes,
            "unrelated relay traffic must not rewrite local selection or checkpoint progress"
        );

        // Drain and conversation scopes must not borrow each other's hints.
        let drain = || async {
            let (mut channel, task) = connect_recording_relay(&node, office.clone(), &relay).await;
            let peer = sender.public();
            let mailbox = RelayMailbox::federated(&node.identity, &peer).unwrap();
            node.opaque_mailbox_round_confirmed(
                &mut channel,
                &peer,
                None,
                mailbox,
                None,
                MailboxIntent::Duplex,
            )
            .await
            .unwrap();
            drop(channel);
            task.await.unwrap().1
        };
        assert_eq!(drain().await.len(), expected.len());
        assert!(drain().await.is_empty());
        // Growth in A requires real custody probes. Local source and
        // authorization inputs remain unchanged during these probes.
        let growth = |seq| {
            Event::new(
                &sender,
                conversation,
                seq,
                vec![],
                seq,
                1,
                EventKind::Message,
                crate::dm::seal(
                    &sender,
                    &node.identity.public().x25519_pub,
                    b"same mailbox growth",
                )
                .unwrap(),
            )
        };
        NetworkSyncStore::ingest(&mut relay_writer, mailbox.wrap(&growth(99)).unwrap()).unwrap();
        let same = office
            .mailbox_delta_page(&mailbox.id(), None, 64)
            .unwrap()
            .cursor;
        assert!(same.revision > after.revision && same.after > after.after);
        super::super::file_consent::offered_observations::reset();
        let expected_ids: Vec<_> = expected
            .iter()
            .map(|control| mailbox.wrap(control).unwrap().id)
            .collect();
        // Neither a short window nor an out-of-order reply may certify
        // even the valid prefix. The next connection must retry all eight.
        for fault in [WindowReply::Truncated, WindowReply::Duplicate] {
            confirmed_consent_drain(
                &node,
                office.clone(),
                &relay,
                &sender.public(),
                &expected_ids,
                fault,
            )
            .await;
        }
        // Invalidate only the in-memory session comparisons before each
        // run. Both connections still find all eight durable wrappers.
        use crate::storage::database::observations::READ_GUARDS;
        let cold_progress = |salt| {
            node.opaque_receive_cache
                .lock()
                .unwrap()
                .remember_session(other_mailbox.id(), &[EventId::new([salt; 32])]);
            READ_GUARDS.get()
        };
        let start = cold_progress(0xf1);
        let probes = confirmed_consent_drain(
            &node,
            office.clone(),
            &relay,
            &sender.public(),
            &expected_ids,
            WindowReply::Stored,
        )
        .await;
        let window_reads = READ_GUARDS.get() - start;
        assert_eq!(super::super::file_consent::offered_observations::count(), 0);
        for control in &expected {
            let confirmed = (mailbox.id(), mailbox.wrap(control).unwrap().id, true);
            assert_eq!(
                probes.iter().filter(|&&probe| probe == confirmed).count(),
                1
            );
        }
        assert!(
            drain().await.is_empty(),
            "the next drain must reuse the complete window"
        );
        NetworkSyncStore::ingest(&mut relay_writer, mailbox.wrap(&growth(100)).unwrap()).unwrap();
        // A watch delta can coalesce the new append with the just-finished
        // positive rechecks. It must not move their confirmed floors. A full
        // drain of this exact same revision still has to probe all eight.
        let coalesced = confirmed_consent_drain(
            &node,
            office.clone(),
            &relay,
            &sender.public(),
            &expected_ids,
            WindowReply::WatchDelta,
        )
        .await;
        assert!(coalesced.is_empty());
        assert_eq!(super::super::file_consent::offered_observations::count(), 0);
        let start = cold_progress(0xf2);
        confirmed_consent_drain(
            &node,
            office.clone(),
            &relay,
            &sender.public(),
            &expected_ids,
            WindowReply::SingleRequest,
        )
        .await;
        let serial_reads = READ_GUARDS.get() - start;
        // Both peers run on this test thread and serve the same requests.
        // Eight cold TEMP comparisons now share one read callback.
        println!(
            "consent drain read callbacks (both peers) serial={serial_reads} window={window_reads}"
        );
        assert!(serial_reads >= window_reads + 7);
        assert!(drain().await.is_empty());
        // The conversation scope still needs its own independent probes.
        let (_, conversation_probes, _) = recorded_scope_exchange(
            &node,
            office.clone(),
            &relay,
            &sender.public(),
            conversation,
            true,
            None,
            MailboxIntent::Duplex,
        )
        .await;
        for control in &expected {
            let confirmed = (mailbox.id(), mailbox.wrap(control).unwrap().id, true);
            assert_eq!(
                conversation_probes
                    .iter()
                    .filter(|&&p| p == confirmed)
                    .count(),
                1
            );
        }
        // A positive probe moves the offer's floor once. Later exchanges
        // with that same revision need neither local preparation nor HAVE.
        let (_, repeated, _) = recorded_scope_exchange(
            &node,
            office.clone(),
            &relay,
            &sender.public(),
            conversation,
            true,
            None,
            MailboxIntent::Duplex,
        )
        .await;
        for control in &expected {
            let outer = mailbox.wrap(control).unwrap().id;
            assert!(!repeated.iter().any(|&(_, id, _)| id == outer));
        }
        assert_eq!(super::super::file_consent::offered_observations::count(), 0);
        NetworkSyncStore::ingest(&mut relay_writer, mailbox.wrap(&growth(101)).unwrap()).unwrap();
        confirmed_consent_drain(
            &node,
            office.clone(),
            &relay,
            &sender.public(),
            &expected_ids,
            WindowReply::TwoMissing,
        )
        .await;
        assert_eq!(super::super::file_consent::offered_observations::count(), 2);
        assert!(
            drain().await.is_empty(),
            "no repeated probes after both repairs"
        );
        NetworkSyncStore::ingest(&mut relay_writer, mailbox.wrap(&growth(102)).unwrap()).unwrap();
        confirmed_consent_drain(
            &node,
            office.clone(),
            &relay,
            &sender.public(),
            &expected_ids,
            WindowReply::ReplaceDuringRepair,
        )
        .await;
        node.set_attachment_global_auto(true).unwrap();
        expected = node.file_consent_events(&sender.public()).unwrap();
    }
    let replacement_directory = tempfile::tempdir().unwrap();
    let replacement_office = IndexedPostOffice::open_with_lease(
        ProfileStorageLease::acquire(replacement_directory.path()).unwrap(),
        &replacement_directory.path().join("relay.log"),
        "pw",
        DeviceIdentity::generate(),
    )
    .unwrap();
    super::super::file_consent::offered_observations::reset();
    counted_scope_exchange(
        &node,
        replacement_office.clone(),
        &relay,
        &sender.public(),
        conversation,
        true,
        None,
    )
    .await;
    assert!(
        super::super::file_consent::offered_observations::count() > 0,
        "a replacement store behind the same relay identity must not inherit control confirmation"
    );
    for control in &expected {
        assert!(
            NetworkSyncStore::durable_have(
                &replacement_office,
                &mailbox.id(),
                &mailbox.wrap(control).unwrap().id
            )
            .unwrap()
        );
    }
    node.set_attachment_global_auto(false).unwrap();
    super::super::file_consent::offered_observations::reset();
    counted_scope_exchange(
        &node,
        office.clone(),
        &relay,
        &sender.public(),
        conversation,
        true,
        None,
    )
    .await;
    assert!(
        super::super::file_consent::offered_observations::count() > 0,
        "a changed local consent policy must bypass quiet control evidence immediately"
    );
    for control in node.file_consent_events(&sender.public()).unwrap() {
        assert!(
            NetworkSyncStore::durable_have(
                &office,
                &mailbox.id(),
                &mailbox.wrap(&control).unwrap().id
            )
            .unwrap()
        );
    }
    node.set_attachment_global_auto(true).unwrap();
    expected = node.file_consent_events(&sender.public()).unwrap();
    // Head admission must not read or freeze the next offer. A local read
    // failure leaves that offer available, and a later policy change must
    // be observed when it is finally selected.
    {
        use super::super::file_consent::{ConsentControlOutcome, Decision};
        let mut queue = expected[..2]
            .iter()
            .map(|event| {
                let decision = Decision::open(event).unwrap();
                (decision.file, decision.manifest)
            })
            .collect::<Vec<_>>();
        let later = queue[1];
        node.log.lock().unwrap().fail_read_for(Some(later.1));
        let head = node
            .next_file_consent_control(&sender.public(), &mut queue, 2)
            .unwrap();
        assert!(
            matches!(head.as_slice(), [ConsentControlOutcome::EncryptedDecision(event, _)] if event.id == expected[0].id)
        );
        assert_eq!(queue, vec![later]);
        assert!(
            node.next_file_consent_control(&sender.public(), &mut queue, 1)
                .is_err()
        );
        assert_eq!(queue, vec![later]);
        node.log.lock().unwrap().fail_read_for(None);
        node.set_attachment_global_auto(false).unwrap();
        let next = node
            .next_file_consent_control(&sender.public(), &mut queue, 1)
            .unwrap();
        assert!(
            matches!(next.as_slice(), [ConsentControlOutcome::Prepared(event, offer)] if *offer == later && event.id != expected[1].id)
        );
        assert!(queue.is_empty());
        node.set_attachment_global_auto(true).unwrap();
        expected = node.file_consent_events(&sender.public()).unwrap();
    }
    let mut progress = OpaqueMailboxProgress::new(
        &relay.public(),
        &sender.public(),
        Some(conversation),
        mailbox,
    );
    let selected = node
        .legacy_opaque_controls(
            &mut progress,
            &|| true,
            SelectedOpaqueControl::from_prepared,
        )
        .unwrap()
        .remove(&expected[0].id)
        .expect("the queued control must refer to this exact signed decision");
    assert_eq!(
        node.selected_opaque_control(&progress, &selected, &|| true)
            .unwrap()
            .unwrap()
            .id,
        selected.id,
    );
    assert!(
        node.selected_opaque_control(&progress, &selected, &|| false)
            .unwrap()
            .is_none()
    );
    node.set_attachment_global_auto(false).unwrap();
    assert!(
        node.selected_opaque_control(&progress, &selected, &|| true)
            .unwrap()
            .is_none(),
        "a newly signed decision must not be sent under an old queued control ID"
    );
    let decision = super::super::file_consent::Decision::open(&expected[0]).unwrap();
    let replacement = node
        .file_consent_controls(
            &sender.public(),
            &[(decision.file, decision.manifest)],
            false,
        )
        .unwrap()
        .pop()
        .unwrap();
    assert_ne!(replacement.id, selected.id);
    let replacement =
        SelectedOpaqueControl::from_prepared(replacement, Some((decision.file, decision.manifest)));
    assert!(
        node.selected_opaque_control(&progress, &replacement, &|| true)
            .unwrap()
            .is_some()
    );
    node.delivery
        .lock()
        .unwrap()
        .erase_file(conversation, decision.manifest)
        .unwrap();
    assert!(
        node.selected_opaque_control(&progress, &replacement, &|| true)
            .unwrap()
            .is_none(),
        "erasing an offer must revoke its already queued control"
    );
    let other_decision = super::super::file_consent::Decision::open(&expected[1]).unwrap();
    let other = node
        .file_consent_controls(
            &sender.public(),
            &[(other_decision.file, other_decision.manifest)],
            false,
        )
        .unwrap()
        .pop()
        .unwrap();
    let other = SelectedOpaqueControl::from_prepared(
        other,
        Some((other_decision.file, other_decision.manifest)),
    );
    assert!(
        node.selected_opaque_control(&progress, &other, &|| true)
            .unwrap()
            .is_some()
    );
    node.configure_privacy(
        directory.path(),
        "pw",
        &node.signed_announce("Local", 47474),
        std::sync::Arc::new(crate::discovery::DiscoveryVisibility::new(true)),
    )
    .unwrap();
    let relay_account = Account::generate();
    let relay_proof = crate::discovery::Announce::new_post_office_with_account(
        &relay,
        &relay_account,
        "Relay",
        47476,
    );
    node.roster
        .lock()
        .unwrap()
        .update(&relay_proof, "127.0.0.1".parse().unwrap(), &node.user_id());
    node.cached_peer_snapshot_async().await.unwrap();
    node.set_allowed(&relay_account.account_id(), true)
        .await
        .unwrap();
    node.set_allowed(&proof.account_id().unwrap(), true)
        .await
        .unwrap();
    node.set_invisible(true).await.unwrap();
    assert!(node.relay_send_allowed(&relay.public()));
    assert!(
        node.selected_opaque_control(&progress, &other, &|| true)
            .unwrap()
            .is_some()
    );
    node.set_allowed(&proof.account_id().unwrap(), false)
        .await
        .unwrap();
    assert!(node.relay_send_allowed(&relay.public()));
    assert!(
        node.selected_opaque_control(&progress, &other, &|| true)
            .unwrap()
            .is_none(),
        "current account revocation must deny queued controls"
    );
}

#[tokio::test]
async fn file_dispatch_sends_only_the_requested_manifest_identity() {
    use crate::eventlog::sync::network::NetworkSyncStore;

    let directory = tempfile::tempdir().unwrap();
    let remote = DeviceIdentity::generate();
    let account = Account::generate();
    let proof = crate::discovery::Announce::new_with_account(&remote, &account, "Remote", 47475);
    let (node, _, _) = super::super::test_support::node_with_files(
        directory.path(),
        DeviceIdentity::generate(),
        Account::generate(),
        &proof,
    );
    node.cached_peer_snapshot_async().await.unwrap();
    let relay_directory = tempfile::tempdir().unwrap();
    let relay = DeviceIdentity::generate();
    let office = IndexedPostOffice::open_with_lease(
        ProfileStorageLease::acquire(relay_directory.path()).unwrap(),
        &relay_directory.path().join("relay.log"),
        "pw",
        DeviceIdentity::generate(),
    )
    .unwrap();
    let mailbox = RelayMailbox::new(&node.identity, &remote.public(), &relay.public()).unwrap();
    let mut files = Vec::new();
    for name in ["current", "other", "tail"] {
        if name == "tail" {
            // Put the last manifest beyond the first upload page. The
            // first two repairs must not publish these later messages.
            for index in 0..incremental::WRAPPER_PAGE_IDS {
                node.enqueue_to_account(
                    &account.account_id(),
                    format!("later {index}").as_bytes(),
                    None,
                )
                .await
                .unwrap();
            }
        }
        let path = directory.path().join(name);
        std::fs::write(&path, name).unwrap();
        let (card, file) = node
            .enqueue_file_to_account(&account.account_id(), &path, crate::file::FileKind::File)
            .await
            .unwrap();
        let manifest = node
            .delivery
            .lock()
            .unwrap()
            .file_card(card)
            .unwrap()
            .destinations[0]
            .binding
            .event_id;
        let bundle = node
            .file_message_identity_bundle(manifest)
            .unwrap()
            .unwrap();
        files.push((file, manifest, mailbox.wrap(&bundle).unwrap().id));
    }
    let (file, manifest, identity) = files[0];
    // A failed decision read can be transient. Neither initial discovery
    // nor admission of the selected identity may treat failure as "absent".
    // A fresh round below must still send this exact identity.
    for reject_at in [1, 2] {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let checks = AtomicUsize::new(0);
        let mut attempt = OpaqueMailboxProgress::new_file_dispatch(
            &relay.public(),
            &remote.public(),
            file,
            RelayMailbox::new(&node.identity, &remote.public(), &relay.public()).unwrap(),
            Some((file, manifest)),
        );
        let (mut channel, server) = connect_recording_relay(&node, office.clone(), &relay).await;
        // Negotiation is a separate turn and never consults the file guard.
        assert!(
            !node
                .advance_opaque_mailbox(&mut channel, &mut attempt)
                .await
                .unwrap()
        );
        let result = node
            .advance_opaque_mailbox_if(&mut channel, &mut attempt, &|| {
                checks.fetch_add(1, Ordering::Relaxed) + 1 != reject_at
            })
            .await;
        assert_eq!(
            checks.load(Ordering::Relaxed),
            reject_at,
            "must abort at the first denial"
        );
        assert!(
            matches!(
                result,
                Err(crate::node::session::SessionError::UnexpectedMessage)
            ),
            "unexpected turn result: {result:?}"
        );
        assert!(attempt.uploaded().is_empty());
        assert!(!office.durable_have(&mailbox.id(), &identity).unwrap());
        drop(channel);
        server.await.unwrap();
    }
    let mut progress = OpaqueMailboxProgress::new_file_dispatch(
        &relay.public(),
        &remote.public(),
        file,
        mailbox,
        Some((file, manifest)),
    );
    let (mut channel, server) = connect_recording_relay(&node, office.clone(), &relay).await;
    let lookups = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    *node.account_client_test_hook.lock().unwrap() = Some(std::sync::Arc::new({
        let lookups = lookups.clone();
        move |_, phase| {
            if phase == "guarded_file_identity_lookup" {
                lookups.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
        }
    }));
    while !node
        .advance_opaque_mailbox(&mut channel, &mut progress)
        .await
        .unwrap()
    {}
    *node.account_client_test_hook.lock().unwrap() = None;
    assert_eq!(lookups.load(std::sync::atomic::Ordering::Relaxed), 1);
    let ids = office
        .mailbox_delta_page(&progress.mailbox.id(), None, 64)
        .unwrap()
        .ids;
    assert!(
        ids.contains(&identity),
        "receiver needs the selected file identity"
    );
    assert!(
        !ids.contains(&files[1].2),
        "dispatch selected an unrelated file identity"
    );
    drop(channel);
    server.await.unwrap();
    drop(progress);

    // All three manifests are in this DM. Force a fresh local selection, leaving
    // only the signed completion and the wrapper mappings between rounds.
    let dm =
        super::super::conversation::dm_conversation_id(&node.identity.public(), &remote.public());
    let replacement_dir = tempfile::tempdir().unwrap();
    let replacement = IndexedPostOffice::open_with_lease(
        ProfileStorageLease::acquire(replacement_dir.path()).unwrap(),
        &replacement_dir.path().join("relay.log"),
        "pw",
        DeviceIdentity::generate(),
    )
    .unwrap();
    // Request the last manifest so both causal predecessors are required.
    let (file, manifest, _) = files[2];
    // Interrupt the DM page after acknowledging a neighbor. Its rank must
    // survive the reconnect as well as the later eviction of the hot view.
    let open = || {
        let mailbox = RelayMailbox::new(&node.identity, &remote.public(), &relay.public()).unwrap();
        OpaqueMailboxProgress::new_file_dispatch(
            &relay.public(),
            &remote.public(),
            dm,
            mailbox,
            Some((file, manifest)),
        )
    };
    let mut interrupted = open();
    let (mut channel, server) = connect_recording_relay(&node, office.clone(), &relay).await;
    for _ in 0..128 {
        assert!(
            !node
                .advance_opaque_mailbox(&mut channel, &mut interrupted)
                .await
                .unwrap()
        );
        if interrupted
            .uploaded()
            .iter()
            .any(|&(id, _)| files[..2].iter().any(|&(_, neighbor, _)| id == neighbor))
        {
            break;
        }
    }
    let mut first: HashMap<_, _> = interrupted.uploaded().iter().copied().collect();
    let (prefix, suffix) = (files[0].1, files[1].1);
    assert!(first.contains_key(&prefix));
    assert!(!first.contains_key(&suffix));
    drop(interrupted);
    drop(channel);
    server.await.unwrap();
    for (round, store) in [office.clone(), office, replacement]
        .into_iter()
        .enumerate()
    {
        if round != 0 {
            node.opaque_upload_cache.lock().unwrap().clear();
            node.privacy
                .projection_revision
                .fetch_add(1, Ordering::SeqCst);
        }
        let mut progress = open();
        let (mut channel, server) = connect_recording_relay(&node, store, &relay).await;
        while !node
            .advance_opaque_mailbox(&mut channel, &mut progress)
            .await
            .unwrap()
        {}
        drop(channel);
        let (_, probes) = server.await.unwrap();
        let selected: HashMap<_, _> = progress.uploaded().iter().copied().collect();
        if round == 0 {
            assert!(!selected.contains_key(&prefix));
            assert!(!probes.iter().any(|&(_, id, _)| id == first[&prefix]));
            assert!(selected.contains_key(&suffix));
            first.extend(selected);
            assert!(first.contains_key(&manifest));
        } else if round == 1 {
            assert_eq!(selected.get(&manifest), Some(&first[&manifest]));
            for neighbor in [prefix, suffix] {
                assert!(!selected.contains_key(&neighbor));
                assert!(!probes.iter().any(|&(_, id, _)| id == first[&neighbor]));
            }
            assert!(
                probes
                    .iter()
                    .any(|&(_, id, held)| id == first[&manifest] && held)
            );
        } else {
            // Same relay key, new storage incarnation. Recover both predecessors.
            for &(_, id, _) in &files {
                assert_eq!(selected.get(&id), Some(&first[&id]));
                assert!(
                    probes
                        .iter()
                        .any(|&(_, outer, held)| outer == first[&id] && !held)
                );
            }
        }
    }

    // Change stores again. A repair of an older manifest must stop at its
    // own rank. The same DM can later request the next file without another
    // append, and a finished prefix must never qualify that new target.
    let empty_dir = tempfile::tempdir().unwrap();
    let empty = IndexedPostOffice::open_with_lease(
        ProfileStorageLease::acquire(empty_dir.path()).unwrap(),
        &empty_dir.path().join("relay.log"),
        "pw",
        DeviceIdentity::generate(),
    )
    .unwrap();
    let mut repeated = Vec::new();
    for (turn, target) in [0, 1, 1, 2, 0, 1, 2, 2].into_iter().enumerate() {
        if turn == 2 || turn >= 4 {
            node.opaque_upload_cache.lock().unwrap().clear();
        }
        if turn == 7 {
            // An unrelated deletion invalidates the completion. Cancel before
            // the new stream learns the relay binding, then start again.
            let unrelated = ConversationId::new([0xe6; 32]);
            {
                let mut log = node.log.lock().unwrap();
                log.append_durable(Event::new(
                    &node.identity,
                    unrelated,
                    1,
                    vec![],
                    1,
                    0,
                    EventKind::Message,
                    vec![3; 32],
                ))
                .unwrap();
                log.drop_conversation(&unrelated).unwrap();
            }
            let mut interrupted = open();
            let (mut channel, server) = connect_recording_relay(&node, empty.clone(), &relay).await;
            assert!(
                !node
                    .advance_opaque_mailbox(&mut channel, &mut interrupted)
                    .await
                    .unwrap()
            );
            drop(interrupted);
            drop(channel);
            assert!(server.await.unwrap().1.is_empty());
        }
        let mailbox = RelayMailbox::new(&node.identity, &remote.public(), &relay.public()).unwrap();
        let scope = mailbox.id();
        let mut progress = OpaqueMailboxProgress::new_file_dispatch(
            &relay.public(),
            &remote.public(),
            dm,
            mailbox,
            Some((files[target].0, files[target].1)),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let (client, accepted) =
            tokio::join!(tokio::net::TcpStream::connect(address), listener.accept());
        let client = client.unwrap();
        let (socket, _) = accepted.unwrap();
        client.set_nodelay(true).unwrap();
        socket.set_nodelay(true).unwrap();
        let (mut channel, server) =
            record_relay_session(&node, empty.clone(), &relay, client, socket).await;
        while !node
            .advance_opaque_mailbox(&mut channel, &mut progress)
            .await
            .unwrap()
        {}
        drop(channel);
        let (_, probes) = server.await.unwrap();
        if turn >= 4 {
            let history: Vec<_> = probes
                .iter()
                .filter_map(|&(_, id, held)| {
                    first.values().any(|&old| old == id).then_some((id, held))
                })
                .collect();
            if turn == 7 {
                assert!(history.contains(&(first[&manifest], true)));
            }
            repeated.push((history.len(), progress.uploaded().len()));
            continue;
        }
        if target < 2 {
            assert_eq!(progress.uploaded().len(), usize::from(turn != 2));
        } else {
            assert!(progress.uploaded().len() > incremental::WRAPPER_PAGE_IDS);
        }
        for (index, &(_, id, _)) in files.iter().enumerate() {
            let outer = first[&id];
            assert_eq!(
                empty.durable_have(&scope, &outer).unwrap(),
                index <= target,
                "unexpected DM coverage on turn {turn} at rank {index}"
            );
            let replies: Vec<_> = probes
                .iter()
                .filter_map(|&(_, key, held)| (key == outer).then_some(held))
                .collect();
            if index == target && turn != 2 {
                // A known wrapper may first miss. The upload must always
                // obtain its own durable positive acknowledgement.
                assert!(matches!(replies.as_slice(), [true] | [false, true]));
            } else {
                assert!(
                    replies.is_empty(),
                    "unexpected DM probes on turn {turn} at rank {index}"
                );
            }
        }
    }
    // Switching back to an acknowledged target costs nothing. After a local
    // epoch change only the requested manifest needs fresh confirmation.
    assert_eq!(repeated, [(0, 0), (0, 0), (0, 0), (1, 1)]);
}

#[tokio::test]
async fn incremental_selected_identity_control_rechecks_current_binding() {
    let directory = tempfile::tempdir().unwrap();
    let remote = DeviceIdentity::generate();
    let remote_account = Account::generate();
    let proof =
        crate::discovery::Announce::new_with_account(&remote, &remote_account, "Remote", 47475);
    let (node, _, _) = super::super::test_support::node_with_files(
        directory.path(),
        DeviceIdentity::generate(),
        Account::generate(),
        &proof,
    );
    node.cached_peer_snapshot_async().await.unwrap();
    let source = directory.path().join("identity-control.bin");
    std::fs::write(&source, b"selected identity control").unwrap();
    let (card, _) = node
        .enqueue_file_to_account(
            &remote_account.account_id(),
            &source,
            crate::file::FileKind::File,
        )
        .await
        .unwrap();
    let bundle = node.file_message_identity_bundle(card).unwrap().unwrap();
    let selected = SelectedOpaqueControl::from_prepared(bundle.clone(), None);
    let SelectedOpaqueControlKind::Identity(references) = &selected.kind else {
        panic!("fixture must exercise the selected identity descriptor branch");
    };
    assert!(!references.is_empty());
    let relay = DeviceIdentity::generate();
    let mailbox = RelayMailbox::new(&node.identity, &remote.public(), &relay.public()).unwrap();
    let progress = OpaqueMailboxProgress::new(
        &relay.public(),
        &remote.public(),
        Some(bundle.conversation_id),
        mailbox,
    );
    // The first lookup may have minted the sender's bundle. Read its
    // persisted bytes once before measuring a repeated relay selection.
    assert_eq!(
        node.file_message_identity_bundle(card).unwrap(),
        Some(bundle.clone())
    );
    let before = super::super::file_message_identity::verification_count();
    let current = node
        .selected_opaque_control(&progress, &selected, &|| true)
        .unwrap()
        .unwrap();
    let verifications = super::super::file_message_identity::verification_count() - before;
    assert_eq!(current.id, bundle.id);
    assert_eq!(current.ciphertext, bundle.ciphertext);
    assert!(
        node.selected_opaque_control(&progress, &selected, &|| false)
            .unwrap()
            .is_none()
    );

    node.configure_privacy(
        directory.path(),
        "pw",
        &node.signed_announce("Local", 47474),
        std::sync::Arc::new(crate::discovery::DiscoveryVisibility::new(true)),
    )
    .unwrap();
    let relay_account = Account::generate();
    let relay_proof = crate::discovery::Announce::new_post_office_with_account(
        &relay,
        &relay_account,
        "Relay",
        47476,
    );
    node.roster
        .lock()
        .unwrap()
        .update(&relay_proof, "127.0.0.1".parse().unwrap(), &node.user_id());
    node.cached_peer_snapshot_async().await.unwrap();
    node.set_allowed(&relay_account.account_id(), true)
        .await
        .unwrap();
    node.set_allowed(&remote_account.account_id(), true)
        .await
        .unwrap();
    node.set_invisible(true).await.unwrap();
    assert!(node.relay_send_allowed(&relay.public()));
    assert!(
        node.selected_opaque_control(&progress, &selected, &|| true)
            .unwrap()
            .is_some()
    );
    node.set_allowed(&remote_account.account_id(), false)
        .await
        .unwrap();
    assert!(node.relay_send_allowed(&relay.public()));
    assert!(
        node.selected_opaque_control(&progress, &selected, &|| true)
            .unwrap()
            .is_none()
    );
    node.set_allowed(&remote_account.account_id(), true)
        .await
        .unwrap();
    assert!(
        node.selected_opaque_control(&progress, &selected, &|| true)
            .unwrap()
            .is_some()
    );

    // Every alias must lose its current grant; one surviving alias still authorizes this bundle.
    for (_, manifest) in references {
        let parent = node
            .log
            .lock()
            .unwrap()
            .event_conversation(manifest)
            .unwrap()
            .unwrap();
        node.delivery
            .lock()
            .unwrap()
            .erase_file(parent, *manifest)
            .unwrap();
        assert!(node.delivery.lock().unwrap().file_erased(parent, *manifest));
    }
    assert!(
        node.selected_opaque_control(&progress, &selected, &|| true)
            .unwrap()
            .is_none()
    );

    // The queued descriptor is not authority: current persisted corruption and
    // read failures must remain visible even after successful preparation.
    node.storage
        .database()
        .transaction(|c| {
            c.execute("UPDATE file_identity_bodies SET signature=zeroblob(64)", [])?;
            Ok(())
        })
        .unwrap();
    assert!(
        node.selected_opaque_control(&progress, &selected, &|| true)
            .is_err()
    );
    node.storage
        .database()
        .transaction(|c| {
            c.execute(
                "UPDATE file_identity_bodies SET signature=?1",
                [&bundle.sig],
            )?;
            Ok(())
        })
        .unwrap();
    assert!(
        node.selected_opaque_control(&progress, &selected, &|| true)
            .unwrap()
            .is_none(),
        "restoring the immutable proof must not restore erased current grants"
    );
    node.storage
        .database()
        .transaction(|c| {
            c.execute_batch("DROP TABLE file_identity_bodies")?;
            Ok(())
        })
        .unwrap();
    assert!(
        node.selected_opaque_control(&progress, &selected, &|| true)
            .is_err()
    );
    assert_eq!(
        verifications, 0,
        "an already verified, byte-identical bundle needs no second signature check"
    );
}

#[tokio::test]
async fn incremental_mailbox_warm_history_does_not_fetch_old_bodies() {
    for count in [32, 128] {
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
        let relay = DeviceIdentity::generate();
        let office = IndexedPostOffice::open_with_lease(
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
        let mut previous = None;
        for seq in 1..=count {
            let event = Event::new(
                &node.identity,
                conversation,
                seq,
                previous.into_iter().collect(),
                seq,
                0,
                EventKind::Message,
                vec![7; if seq <= 12 { 62_000 } else { 8192 }],
            );
            previous = Some(event.id);
            node.log.lock().unwrap().append_durable(event).unwrap();
        }
        loop {
            if node
                .log
                .lock()
                .unwrap()
                .repository()
                .unwrap()
                .prepare_kind_metadata_step(
                    crate::eventlog::sync::network::PreparationBudget::default(),
                )
                .unwrap()
                .ready
            {
                break;
            }
        }
        exchange(
            &node,
            office.clone(),
            &relay,
            &remote.public(),
            conversation,
        )
        .await;
        let mailbox = RelayMailbox::federated(&node.identity, &remote.public()).unwrap();
        assert!(
            !office
                .mailbox_delta_page(&mailbox.id(), None, 64)
                .unwrap()
                .ids
                .is_empty(),
            "fixture must actually upload history"
        );
        let view =
            crate::eventlog::sync::network::NetworkSyncStore::open_view(&office, &mailbox.id())
                .unwrap();
        assert_eq!(
            crate::eventlog::sync::network::NetworkSyncStore::metadata(&office, &view)
                .unwrap()
                .count,
            count + 12,
            "initial exchange must place every historical wrapper in custody"
        );
        let before = node
            .log
            .lock()
            .unwrap()
            .repository()
            .unwrap()
            .body_read_counts();
        exchange(
            &node,
            office.clone(),
            &relay,
            &remote.public(),
            conversation,
        )
        .await;
        assert_eq!(
            node.log
                .lock()
                .unwrap()
                .repository()
                .unwrap()
                .body_read_counts(),
            before,
            "unchanged sync must not read or decode historical event bodies; history={count}"
        );
        let tail = Event::new(
            &node.identity,
            conversation,
            count + 1,
            previous.into_iter().collect(),
            count + 1,
            0,
            EventKind::Message,
            vec![8; 8192],
        );
        let tail_outer = mailbox.wrap(&tail).unwrap().id;
        node.log.lock().unwrap().append_durable(tail).unwrap();
        exchange(
            &node,
            office.clone(),
            &relay,
            &remote.public(),
            conversation,
        )
        .await;
        let after = node
            .log
            .lock()
            .unwrap()
            .repository()
            .unwrap()
            .body_read_counts();
        assert!(
            after.0 - before.0 <= 8 && after.1 - before.1 <= 8,
            "one append must fetch only bounded new bodies: before={before:?}, after={after:?}, history={count}"
        );
        assert!(
            crate::eventlog::sync::network::NetworkSyncStore::durable_have(
                &office,
                &mailbox.id(),
                &tail_outer
            )
            .unwrap(),
            "tail must reach durable custody"
        );
        exchange(&node, office, &relay, &remote.public(), conversation).await;
        assert_eq!(
            node.log
                .lock()
                .unwrap()
                .repository()
                .unwrap()
                .body_read_counts(),
            after,
            "the next unchanged round must again be bodyless"
        );
    }
}

#[tokio::test]
async fn incremental_mailbox_invalidated_partial_upload_rebuilds_after_cancellation() {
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
    let relay = DeviceIdentity::generate();
    let office = IndexedPostOffice::open_with_lease(
        ProfileStorageLease::acquire(relay_directory.path()).unwrap(),
        &relay_directory.path().join("relay.log"),
        "pw",
        DeviceIdentity::generate(),
    )
    .unwrap();
    let conversation =
        super::super::conversation::dm_conversation_id(&node.identity.public(), &remote.public());
    for seq in 1..=128 {
        node.log
            .lock()
            .unwrap()
            .append_durable(Event::new(
                &node.identity,
                conversation,
                seq,
                vec![],
                seq,
                0,
                EventKind::Message,
                vec![7; 32],
            ))
            .unwrap();
    }
    let keys = relay.secret_bytes();
    let endpoint = IndexedRelayEndpoint::new(office.clone(), None, None);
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
    let mailbox = RelayMailbox::federated(&node.identity, &remote.public()).unwrap();
    let mut progress = OpaqueMailboxProgress::new(
        &relay.public(),
        &remote.public(),
        Some(conversation),
        mailbox,
    );
    // Negotiate, then admit one bounded preparation turn of a larger history.
    for _ in 0..2 {
        assert!(
            !node
                .advance_opaque_mailbox(&mut channel, &mut progress)
                .await
                .unwrap()
        );
    }
    assert!(
        office
            .mailbox_delta_page(&progress.mailbox.id(), None, 64)
            .unwrap()
            .ids
            .is_empty()
    );
    node.privacy
        .generation
        .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    drop(progress);
    drop(channel);
    task.await.unwrap();
    exchange(
        &node,
        office.clone(),
        &relay,
        &remote.public(),
        conversation,
    )
    .await;
    let mailbox = RelayMailbox::federated(&node.identity, &remote.public()).unwrap();
    let page = office.mailbox_delta_page(&mailbox.id(), None, 256).unwrap();
    assert_eq!(
        page.ids.len(),
        128,
        "a stale partial cache must not pin future rounds"
    );
    assert!(page.complete);
}

// Observe decoded requests at the actual Noise server boundary, before the
// production mailbox dispatcher handles them. No synthetic custody answers.
async fn counted_scope_exchange(
    node: &Node,
    office: IndexedPostOffice,
    relay: &DeviceIdentity,
    peer: &PublicIdentity,
    conversation: ConversationId,
    federated: bool,
    confirm: Option<EventId>,
) -> (usize, usize, Vec<(EventId, EventId)>) {
    counted_scope_exchange_with_intent(
        node,
        office,
        relay,
        peer,
        conversation,
        federated,
        confirm,
        MailboxIntent::Duplex,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn counted_scope_exchange_with_intent(
    node: &Node,
    office: IndexedPostOffice,
    relay: &DeviceIdentity,
    peer: &PublicIdentity,
    conversation: ConversationId,
    federated: bool,
    confirm: Option<EventId>,
    intent: MailboxIntent,
) -> (usize, usize, Vec<(EventId, EventId)>) {
    let (frames, probes, uploaded) = recorded_scope_exchange(
        node,
        office,
        relay,
        peer,
        conversation,
        federated,
        confirm,
        intent,
    )
    .await;
    (frames, probes.len(), uploaded)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum WindowReply {
    WatchDelta,
    SingleRequest,
    Stored,
    Truncated,
    Duplicate,
    TwoMissing,
    ReplaceDuringRepair,
}

async fn confirmed_consent_drain(
    node: &std::sync::Arc<Node>,
    office: IndexedPostOffice,
    relay: &DeviceIdentity,
    peer: &PublicIdentity,
    expected: &[EventId],
    reply: WindowReply,
) -> Vec<(ConversationId, EventId, bool)> {
    use crate::node::session::{self, durable_have_query_for_test, durable_have_response_for_test};
    use crate::transport::SecureChannel;
    use mesh_talk_protocol::legacy_wire::SyncWire;
    use tokio::net::{TcpListener, TcpStream};
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let keys = relay.secret_bytes();
    let targets = expected.to_vec();
    let local = node.clone();
    let task = tokio::spawn(async move {
        let identity = DeviceIdentity::from_secret_bytes(keys.0, keys.1);
        let (socket, _) = listener.accept().await.unwrap();
        let mut channel = SecureChannel::accept(socket, &identity).await.unwrap();
        let store = Mutex::new(office);
        let budget = crate::node::session::RemoteHaveBudget::default();
        let mut authorized = None;
        let mut requests = Vec::new();
        let mut uploads = Vec::new();
        while let Ok(bytes) = channel.recv().await {
            if let Some((conversation, id)) = durable_have_query_for_test(&bytes)
                && targets.contains(&id)
            {
                requests.push(id);
                let (event_id, stored) = match (reply, requests.len()) {
                    (WindowReply::Truncated, 8) => break,
                    (WindowReply::Duplicate, 8) => (requests[6], true),
                    (WindowReply::TwoMissing | WindowReply::ReplaceDuringRepair, 2 | 6) => {
                        (id, false)
                    }
                    _ => (id, true),
                };
                if !stored || event_id != id {
                    let frame = SyncWire::DurableHaveResponse {
                        conversation,
                        event_id,
                        stored,
                    };
                    channel
                        .send(&session::encode(&frame).unwrap())
                        .await
                        .unwrap();
                    continue;
                }
            } else if let Ok(SyncWire::Followup(batch)) = session::decode(&bytes) {
                uploads.extend(batch.events.iter().map(|event| event.id));
                if reply == WindowReply::ReplaceDuringRepair && uploads.len() == 1 {
                    // Change both decisions before acknowledging the first
                    // repair. The second ID must never authorize its old body.
                    local.set_attachment_global_auto(false).unwrap();
                }
            }
            crate::postoffice::mailbox_service::serve(
                &mut channel,
                &store,
                &bytes,
                &budget,
                &mut authorized,
            )
            .await
            .unwrap();
        }
        if reply == WindowReply::WatchDelta {
            assert_eq!(requests.len(), 0, "old controls on an append burst");
            assert!(uploads.is_empty());
        } else if reply == WindowReply::ReplaceDuringRepair {
            assert_eq!(requests.len(), 9);
            assert_eq!(uploads, [requests[1]]);
            assert_eq!(requests[8], requests[1]);
        } else if reply == WindowReply::TwoMissing {
            // Each actual upload still requires its own durable receipt.
            assert_eq!(requests.len(), 10);
            assert_eq!(uploads, [requests[1], requests[5]]);
            assert_eq!(&requests[8..], uploads.as_slice());
        } else {
            assert_eq!(requests.len(), 8);
            assert!(uploads.is_empty());
        }
    });
    let mut channel = SecureChannel::connect(
        TcpStream::connect(addr).await.unwrap(),
        &node.identity,
        Some(&relay.public()),
    )
    .await
    .unwrap();
    // A generic secure channel has no transport window opt-in.
    if reply != WindowReply::SingleRequest {
        node.guard_channel(
            &mut channel,
            node.privacy
                .generation
                .load(std::sync::atomic::Ordering::SeqCst),
        );
    }
    let trace = std::sync::Arc::new(Mutex::new((Vec::new(), Vec::new())));
    let seen = trace.clone();
    let expected = expected.to_vec();
    channel.set_test_frame_observer(std::sync::Arc::new(move |sent, bytes| {
        let mut seen = seen.lock().unwrap();
        if sent {
            if let Some((_, outer)) = durable_have_query_for_test(bytes)
                && expected.contains(&outer)
            {
                seen.0.push(true);
            }
        } else if let Some(reply) = durable_have_response_for_test(bytes)
            && expected.contains(&reply.1)
        {
            seen.0.push(false);
            seen.1.push(reply);
        }
    }));
    let mailbox = RelayMailbox::federated(&node.identity, peer).unwrap();
    incremental::CONTROL_SCOPE_READS.with(|n| n.set(0));
    let budget = DrainBudget::new(std::time::Duration::from_secs(30));
    let idle = *budget.idle.lock().unwrap();
    let attempt = node.opaque_mailbox_round_confirmed_observing(
        &mut channel,
        peer,
        None,
        mailbox,
        None,
        MailboxIntent::Duplex,
        RoundObservation::Drain(
            &budget,
            (reply == WindowReply::WatchDelta).then_some(&|_| {}),
        ),
    );
    let result = budget.run(attempt).await.unwrap();
    assert_eq!(
        *budget.idle.lock().unwrap(),
        idle,
        "control work cannot renew a drain"
    );
    drop(channel);
    task.await.unwrap();
    let mut trace = trace.lock().unwrap();
    if matches!(reply, WindowReply::Truncated | WindowReply::Duplicate) {
        assert!(result.is_err());
        assert_eq!(incremental::CONTROL_SCOPE_READS.with(|n| n.get()), 9);
        return Vec::new();
    }
    result.unwrap();
    if reply == WindowReply::WatchDelta {
        assert!(trace.0.is_empty());
        assert_eq!(incremental::CONTROL_SCOPE_READS.with(|n| n.get()), 1);
        return std::mem::take(&mut trace.1);
    }
    if reply == WindowReply::SingleRequest {
        assert_eq!(trace.0, [true, false].repeat(8));
        assert_eq!(incremental::CONTROL_SCOPE_READS.with(|n| n.get()), 17);
        return std::mem::take(&mut trace.1);
    }
    let mut order = [vec![true; 8], vec![false; 8]].concat();
    let repairs = match reply {
        WindowReply::TwoMissing => 2,
        WindowReply::ReplaceDuringRepair => 1,
        _ => 0,
    };
    for _ in 0..repairs {
        order.extend([true, false]);
    }
    assert_eq!(trace.0, order);
    assert_eq!(
        incremental::CONTROL_SCOPE_READS.with(|n| n.get()),
        10 + repairs
    );
    std::mem::take(&mut trace.1)
}

async fn connect_recording_relay(
    node: &Node,
    office: IndexedPostOffice,
    relay: &DeviceIdentity,
) -> (
    crate::transport::SecureChannel<tokio::io::DuplexStream>,
    tokio::task::JoinHandle<(usize, Vec<(ConversationId, EventId, bool)>)>,
) {
    let (client, server) = tokio::io::duplex(256 * 1024);
    record_relay_session(node, office, relay, client, server).await
}

async fn record_relay_session<
    IO: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
>(
    node: &Node,
    office: IndexedPostOffice,
    relay: &DeviceIdentity,
    client: IO,
    server: IO,
) -> (
    crate::transport::SecureChannel<IO>,
    tokio::task::JoinHandle<(usize, Vec<(ConversationId, EventId, bool)>)>,
) {
    let keys = relay.secret_bytes();
    let task = tokio::spawn(async move {
        let identity = DeviceIdentity::from_secret_bytes(keys.0, keys.1);
        let mut channel = crate::transport::SecureChannel::accept(server, &identity)
            .await
            .unwrap();
        let store = Mutex::new(office);
        let budget = crate::node::session::RemoteHaveBudget::default();
        let mut authorized = None;
        let mut frames = 0;
        let mut custody = Vec::new();
        while let Ok(bytes) = channel.recv().await {
            frames += 1;
            if let Some((mailbox, outer)) =
                crate::node::session::durable_have_query_for_test(&bytes)
            {
                let held = crate::eventlog::sync::network::NetworkSyncStore::durable_have(
                    &*store.lock().unwrap(),
                    &mailbox,
                    &outer,
                )
                .unwrap();
                custody.push((mailbox, outer, held));
            }
            crate::postoffice::mailbox_service::serve(
                &mut channel,
                &store,
                &bytes,
                &budget,
                &mut authorized,
            )
            .await
            .unwrap();
        }
        (frames, custody)
    });
    let channel =
        crate::transport::SecureChannel::connect(client, &node.identity, Some(&relay.public()))
            .await
            .unwrap();
    (channel, task)
}

#[allow(clippy::too_many_arguments)]
async fn recorded_scope_exchange(
    node: &Node,
    office: IndexedPostOffice,
    relay: &DeviceIdentity,
    peer: &PublicIdentity,
    conversation: ConversationId,
    federated: bool,
    confirm: Option<EventId>,
    intent: MailboxIntent,
) -> (
    usize,
    Vec<(ConversationId, EventId, bool)>,
    Vec<(EventId, EventId)>,
) {
    let (mut channel, task) = connect_recording_relay(node, office, relay).await;
    let mailbox = if federated {
        RelayMailbox::federated(&node.identity, peer).unwrap()
    } else {
        RelayMailbox::new(&node.identity, peer, &relay.public()).unwrap()
    };
    let uploaded = node
        .opaque_mailbox_round_confirmed(&mut channel, peer, Some(conversation), mailbox, confirm, intent)
        .await
        .unwrap_or_else(|error| {
            panic!("counted scope exchange failed: federated={federated} confirm={confirm:?} conversation={conversation:?} error={error:?}")
        });
    if let Some(inner) = confirm {
        for (_, outer) in uploaded.iter().filter(|(id, _)| *id == inner) {
            assert!(
                crate::node::session::request_durable_have(
                    &mut channel,
                    if federated {
                        RelayMailbox::federated(&node.identity, peer).unwrap().id()
                    } else {
                        RelayMailbox::new(&node.identity, peer, &relay.public())
                            .unwrap()
                            .id()
                    },
                    *outer
                )
                .await
                .unwrap(),
                "exact target requires fresh server custody evidence"
            );
        }
    }
    drop(channel);
    let (frames, custody) = task.await.unwrap();
    (frames, custody, uploaded)
}

#[tokio::test]
async fn incremental_mailbox_six_scope_rotation_stays_metadata_and_network_quiet() {
    for count in [32, 128] {
        eprintln!("six-scope phase=prepare count={count}");
        let directory = tempfile::tempdir().unwrap();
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
        node.set_bridge_discovery_enabled(true);
        let conversation = super::super::conversation::dm_conversation_id(
            &node.identity.public(),
            &remote.public(),
        );
        let mut previous = None;
        for seq in 1..=count {
            let event = Event::new(
                &node.identity,
                conversation,
                seq,
                previous.into_iter().collect(),
                seq,
                0,
                EventKind::Message,
                vec![7; 8192],
            );
            previous = Some(event.id);
            node.log.lock().unwrap().append_durable(event).unwrap();
        }
        while
            !node
                .log
                .lock()
                .unwrap()
                .repository()
                .unwrap()
                .prepare_kind_metadata_step(
                    crate::eventlog::sync::network::PreparationBudget::default(),
                )
                .unwrap()
                .ready
        {}
        let relay_directories: Vec<_> = (0..3).map(|_| tempfile::tempdir().unwrap()).collect();
        let relays: Vec<_> = relay_directories
            .iter()
            .map(|root| {
                let identity = DeviceIdentity::generate();
                let office = IndexedPostOffice::open_with_lease(
                    ProfileStorageLease::acquire(root.path()).unwrap(),
                    &root.path().join("relay.log"),
                    "pw",
                    DeviceIdentity::generate(),
                )
                .unwrap();
                (identity, office)
            })
            .collect();
        // Three relays, two protocol mailbox scopes each: actual production
        // scope amplification exceeds the four heavyweight view slots.
        for (relay, office) in &relays {
            for federated in [false, true] {
                counted_scope_exchange(
                    &node,
                    office.clone(),
                    relay,
                    &remote.public(),
                    conversation,
                    federated,
                    None,
                )
                .await;
                let mailbox = if federated {
                    RelayMailbox::federated(&node.identity, &remote.public()).unwrap()
                } else {
                    RelayMailbox::new(&node.identity, &remote.public(), &relay.public()).unwrap()
                };
                use crate::eventlog::sync::network::NetworkSyncStore;
                let view = office.open_view(&mailbox.id()).unwrap();
                assert_eq!(
                    office.metadata(&view).unwrap().count,
                    count,
                    "every warmed scope must actually contain the entire historical prefix"
                );
            }
        }
        let bodies = node
            .log
            .lock()
            .unwrap()
            .repository()
            .unwrap()
            .body_read_counts();
        for _ in 0..2 {
            incremental::HISTORY_METADATA_ROWS.with(|rows| rows.set(0));
            incremental::CONTROL_SCOPE_READS.with(|reads| reads.set(0));
            let mut frames = 0;
            let mut custody = 0;
            for (relay, office) in &relays {
                for federated in [false, true] {
                    let observed = counted_scope_exchange(
                        &node,
                        office.clone(),
                        relay,
                        &remote.public(),
                        conversation,
                        federated,
                        None,
                    )
                    .await;
                    frames += observed.0;
                    custody += observed.1;
                }
            }
            assert_eq!(
                custody, 0,
                "quiet scope rotation must not replay history custody probes"
            );
            assert_eq!(
                incremental::CONTROL_SCOPE_READS.with(|reads| reads.get()),
                0,
                "duplex mailboxes without consent offers need no control scope"
            );
            assert_eq!(
                incremental::HISTORY_METADATA_ROWS.with(|rows| rows.get()),
                0,
                "quiet scope rotation must not prepare or enumerate historical selections"
            );
            assert!(
                frames <= 24,
                "quiet scopes require only bounded protocol probes"
            );
            assert_eq!(
                node.log
                    .lock()
                    .unwrap()
                    .repository()
                    .unwrap()
                    .body_read_counts(),
                bodies,
                "quiet scope rotation must stay bodyless"
            );
        }
        // A compact completion has no selected view. Exact old targets still
        // use the existing Principal/export owner, independently of recent64.
        let first = node
            .log
            .lock()
            .unwrap()
            .repository()
            .unwrap()
            .authored_header(
                &conversation,
                crate::eventlog::Author::from_ed25519(node.identity.public().ed25519_pub),
                1,
            )
            .unwrap()
            .unwrap()
            .id;
        let (relay, office) = &relays[0];
        // Keep the six completed receipts. The first of 128 messages is
        // outside their 64 targets, and no hot or parked plan can help it.
        node.displace_history_uploads_for_test();
        drop(node.take_prepared_sync_views());
        incremental::HISTORY_METADATA_ROWS.set(0);
        eprintln!("six-scope phase=first-old-target-confirmation count={count}");
        let known = counted_scope_exchange(
            &node,
            office.clone(),
            relay,
            &remote.public(),
            conversation,
            false,
            Some(first),
        )
        .await;
        assert_eq!(known.1, 1, "old target needs one fresh exact custody query");
        assert!(known.2.iter().any(|(inner, _)| *inner == first));
        assert_eq!(
            node.log
                .lock()
                .unwrap()
                .repository()
                .unwrap()
                .body_read_counts(),
            bodies,
            "a signed target wrapper hint avoids reading its payload"
        );
        let first_rows = incremental::HISTORY_METADATA_ROWS.get();
        assert_eq!(first_rows > 0, count > 64, "cold exact target preparation");
        incremental::HISTORY_METADATA_ROWS.set(0);
        // Each relay still owes a fresh HAVE. The same recipient and local
        // history need only the one export above, even on this first rotation.
        for (scope_relay, (relay, office)) in relays.iter().enumerate() {
            for federated in [false, true] {
                eprintln!(
                    "six-scope phase=qualified-old-target-rotation count={count} relay={scope_relay} federated={federated}"
                );
                let observed = counted_scope_exchange(
                    &node,
                    office.clone(),
                    relay,
                    &remote.public(),
                    conversation,
                    federated,
                    Some(first),
                )
                .await;
                assert_eq!(observed.1, 1);
                assert!(observed.2.iter().any(|(inner, _)| *inner == first));
            }
        }
        assert_eq!(
            incremental::HISTORY_METADATA_ROWS.get(),
            0,
            "repeated selection across three relays, first rows={first_rows}, count={count}"
        );
        for _ in 0..2 {
            incremental::HISTORY_METADATA_ROWS.with(|rows| rows.set(0));
            for (relay, office) in &relays {
                for federated in [false, true] {
                    let observed = counted_scope_exchange(
                        &node,
                        office.clone(),
                        relay,
                        &remote.public(),
                        conversation,
                        federated,
                        Some(first),
                    )
                    .await;
                    assert_eq!(
                        observed.1, 1,
                        "each qualified target still needs one fresh custody probe"
                    );
                    assert!(observed.2.iter().any(|(inner, _)| *inner == first));
                }
            }
            assert_eq!(
                incremental::HISTORY_METADATA_ROWS.with(|rows| rows.get()),
                0,
                "repeated qualified targets must not rebuild evicted historical selections"
            );
            assert_eq!(
                node.log
                    .lock()
                    .unwrap()
                    .repository()
                    .unwrap()
                    .body_read_counts(),
                bodies,
                "qualified target rotation must not read historical payloads"
            );
        }
        let mailbox = RelayMailbox::new(&node.identity, &remote.public(), &relay.public()).unwrap();
        // Keep completed upload evidence, but remove its optional target memo
        // and evict the live view to exercise only exact selected-body recovery.
        let checkpoint_key = bincode::serialize(&(
            relay.public(),
            remote.public(),
            mailbox.id(),
            Some(conversation),
        ))
        .unwrap();
        node.clear_mailbox_targets_for_test(&checkpoint_key);
        for (relay, office) in &relays {
            for federated in [false, true] {
                if relay.public() == relays[0].0.public() && !federated {
                    continue;
                }
                counted_scope_exchange(
                    &node,
                    office.clone(),
                    relay,
                    &remote.public(),
                    conversation,
                    federated,
                    None,
                )
                .await;
            }
        }
        let mut hint_key = b"wrapper-v1".to_vec();
        hint_key.extend_from_slice(mailbox.id().as_bytes());
        hint_key.extend_from_slice(first.as_bytes());
        node.opaque_receive_cache
            .lock()
            .unwrap()
            .put_wrapper_hint(&hint_key, b"invalid-signature")
            .unwrap();
        // A corrupted durable hint only exercises body recovery once the
        // independently authenticated in-memory mappings are cold too.
        node.opaque_upload_cache
            .lock()
            .unwrap()
            .clear_history_wrappers();
        let missing = counted_scope_exchange(
            &node,
            office.clone(),
            relay,
            &remote.public(),
            conversation,
            false,
            Some(first),
        )
        .await;
        assert_eq!(missing.1, 1);
        let after = node
            .log
            .lock()
            .unwrap()
            .repository()
            .unwrap()
            .body_read_counts();
        assert_eq!(
            (after.0 - bodies.0, after.1 - bodies.1),
            (1, 1),
            "missing target hint must fetch exactly one selected body"
        );
        let late = Event::new(
            &node.identity,
            conversation,
            count + 1,
            vec![],
            count + 1,
            0,
            EventKind::Message,
            vec![9; 128],
        );
        let absent = late.id;
        node.remember_wrapper_id(mailbox.id(), absent, first);
        let rejected = counted_scope_exchange(
            &node,
            office.clone(),
            relay,
            &remote.public(),
            conversation,
            false,
            Some(absent),
        )
        .await;
        assert!(
            !rejected.2.iter().any(|(inner, _)| *inner == absent),
            "a valid hint cannot authorize an unselected target"
        );
        assert_eq!(rejected.1, 0);
        assert_eq!(
            node.log
                .lock()
                .unwrap()
                .repository()
                .unwrap()
                .body_read_counts(),
            after
        );
        // Missing target lookup is also a quiet query. Warm each exact mailbox
        // once, then rotate beyond the four heavy view owners without rescanning.
        for (relay, office) in &relays {
            for federated in [false, true] {
                let rejected = counted_scope_exchange(
                    &node,
                    office.clone(),
                    relay,
                    &remote.public(),
                    conversation,
                    federated,
                    Some(absent),
                )
                .await;
                assert_eq!(rejected.1, 0);
                assert!(!rejected.2.iter().any(|(inner, _)| *inner == absent));
            }
        }
        incremental::HISTORY_METADATA_ROWS.with(|rows| rows.set(0));
        let negative_sql = (
            node.storage
                .database()
                .read(|c| Ok(c.total_changes()))
                .unwrap(),
            node.storage.database().successful_write_commits(),
        );
        for _ in 0..2 {
            for (relay, office) in &relays {
                for federated in [false, true] {
                    let rejected = counted_scope_exchange(
                        &node,
                        office.clone(),
                        relay,
                        &remote.public(),
                        conversation,
                        federated,
                        Some(absent),
                    )
                    .await;
                    assert_eq!(rejected.1, 0);
                    assert!(!rejected.2.iter().any(|(inner, _)| *inner == absent));
                }
            }
        }
        assert_eq!(
            incremental::HISTORY_METADATA_ROWS.with(|rows| rows.get()),
            0,
            "unchanged negative membership lookup must not rebuild historical selections"
        );
        assert_eq!(
            (
                node.storage
                    .database()
                    .read(|c| Ok(c.total_changes()))
                    .unwrap(),
                node.storage.database().successful_write_commits()
            ),
            negative_sql,
            "qualified negative queries must not persist optional runtime evidence or rewrite selections"
        );
        // A destructive remote fence invalidates the compact completion even
        // when all payloads happen to remain durable (no body work required).
        office.state.profile().database().transaction(|c| {
            c.execute("UPDATE event_conversations SET destructive_epoch=destructive_epoch+1 WHERE domain=?1 AND conversation=?2",
                rusqlite::params![crate::storage::profile::context::RELAY_EVENTS.0.as_slice(), mailbox.id().as_bytes().as_slice()])?;
            Ok(())
        }).unwrap();
        let reset = counted_scope_exchange(
            &node,
            office.clone(),
            relay,
            &remote.public(),
            conversation,
            false,
            None,
        )
        .await;
        assert!(
            reset.1 >= count as usize,
            "remote destructive reset must requalify history custody"
        );
        let quiet = counted_scope_exchange(
            &node,
            office.clone(),
            relay,
            &remote.public(),
            conversation,
            false,
            None,
        )
        .await;
        assert_eq!(quiet.1, 0);
        // Replacing the relay database under the same authenticated endpoint
        // must refill its mailbox rather than trusting the old store UUID.
        let replacement_root = tempfile::tempdir().unwrap();
        let replacement = IndexedPostOffice::open_with_lease(
            ProfileStorageLease::acquire(replacement_root.path()).unwrap(),
            &replacement_root.path().join("relay.log"),
            "pw",
            DeviceIdentity::generate(),
        )
        .unwrap();
        counted_scope_exchange(
            &node,
            replacement.clone(),
            relay,
            &remote.public(),
            conversation,
            false,
            None,
        )
        .await;
        use crate::eventlog::sync::network::NetworkSyncStore;
        let view = replacement.open_view(&mailbox.id()).unwrap();
        assert_eq!(
            replacement.metadata(&view).unwrap().count,
            count,
            "replaced remote store must actually regain the complete prefix"
        );
        let quiet = counted_scope_exchange(
            &node,
            replacement.clone(),
            relay,
            &remote.public(),
            conversation,
            false,
            None,
        )
        .await;
        assert_eq!(quiet.1, 0);
        // Negative membership is version-qualified, never permanent. The exact
        // previously absent target becomes selectable when its source arrives.
        // The earlier negative test deliberately signed a false wrapper mapping.
        // Retire that fixture poison so this phase isolates source invalidation;
        // an invalid optional hint must use the normal exact-body fallback.
        let mut late_hint = b"wrapper-v1".to_vec();
        late_hint.extend_from_slice(mailbox.id().as_bytes());
        late_hint.extend_from_slice(absent.as_bytes());
        node.opaque_receive_cache
            .lock()
            .unwrap()
            .put_wrapper_hint(&late_hint, b"invalid-signature")
            .unwrap();
        node.log.lock().unwrap().append_durable(late).unwrap();
        let recovered = counted_scope_exchange(
            &node,
            replacement,
            relay,
            &remote.public(),
            conversation,
            false,
            Some(absent),
        )
        .await;
        assert!(
            recovered.2.iter().any(|(inner, _)| *inner == absent),
            "new source must invalidate old negative membership evidence"
        );
        // Send-only clients must qualify remote custody without consuming the
        // incoming receive cursor or requiring the incoming finite drain.
        node.set_post_office_permissions(true, false);
        for (relay, office) in &relays {
            for federated in [false, true] {
                counted_scope_exchange(
                    &node,
                    office.clone(),
                    relay,
                    &remote.public(),
                    conversation,
                    federated,
                    None,
                )
                .await;
            }
        }
        for (relay, office) in &relays {
            for federated in [false, true] {
                let observed = counted_scope_exchange(
                    &node,
                    office.clone(),
                    relay,
                    &remote.public(),
                    conversation,
                    federated,
                    None,
                )
                .await;
                assert_eq!(observed.1, 0, "send-only completion survives view eviction");
            }
        }
    }
}

#[tokio::test]
async fn cancelled_ready_history_confirmation_releases_unrelated_scope_capacity() {
    use crate::{discovery::Announce, eventlog::sync::network::NetworkSyncStore};
    use std::time::{Duration, Instant};

    let directory = tempfile::tempdir().unwrap();
    let recipient = DeviceIdentity::generate();
    let peer = recipient.public();
    let proof = Announce::new_with_account(&recipient, &Account::generate(), "Recipient", 9);
    let (node, _, _) = super::super::test_support::node_with_files(
        directory.path(),
        DeviceIdentity::generate(),
        Account::generate(),
        &proof,
    );
    node.set_bridge_discovery_enabled(true);
    let conversation =
        super::super::conversation::dm_conversation_id(&node.identity.public(), &peer);
    let event = Event::new(
        &node.identity,
        conversation,
        1,
        vec![],
        1,
        0,
        EventKind::Message,
        vec![7; 32],
    );
    let inner = event.id;
    node.log.lock().unwrap().append_durable(event).unwrap();
    let relays: Vec<_> = (0..3).map(|_| DeviceIdentity::generate()).collect();
    let scopes = [(0, false), (0, true), (1, false), (1, true), (2, false)];
    // Open all durable stores before measuring the unfinished-capacity window.
    let roots: Vec<_> = (0..10).map(|_| tempfile::tempdir().unwrap()).collect();
    let offices: Vec<_> = roots
        .iter()
        .map(|root| {
            IndexedPostOffice::open_with_lease(
                ProfileStorageLease::acquire(root.path()).unwrap(),
                &root.path().join("relay.log"),
                "pw",
                DeviceIdentity::generate(),
            )
            .unwrap()
        })
        .collect();
    let mut outers = Vec::new();
    for (index, &(relay, federated)) in scopes.iter().enumerate() {
        let published = tokio::time::timeout(
            Duration::from_secs(5),
            counted_scope_exchange_with_intent(
                &node,
                offices[index].clone(),
                &relays[relay],
                &peer,
                conversation,
                federated,
                None,
                MailboxIntent::HistoryPublication,
            ),
        )
        .await
        .expect("initial publication deadline");
        outers.push(published.2.iter().find(|(id, _)| *id == inner).unwrap().1);
    }
    // All five compact completions survive this single cold-owner transition.
    let retired = std::mem::take(&mut *node.opaque_upload_cache.lock().unwrap());
    drop(retired);
    let mut preparation_rows = Vec::new();
    let started = Instant::now();
    for (index, &(relay, federated)) in scopes[..4].iter().enumerate() {
        // Each sample starts without a selection borrowed from an earlier scope.
        drop(node.take_prepared_sync_views());
        let relay = &relays[relay];
        let mailbox = if federated {
            RelayMailbox::federated(&node.identity, &peer).unwrap()
        } else {
            RelayMailbox::new(&node.identity, &peer, &relay.public()).unwrap()
        };
        let mailbox_id = mailbox.id();
        let outer = outers[index];
        // Alternate between a compact membership hit and an evicted pair.
        // Both cases need the same ready export to repair the missing target.
        if federated {
            let mut key =
                bincode::serialize(&(relay.public(), peer.clone(), mailbox_id, Some(conversation)))
                    .unwrap();
            key.extend_from_slice(incremental::HISTORY_PUBLICATION_KEY_SUFFIX);
            node.clear_mailbox_targets_for_test(&key);
        }
        incremental::HISTORY_METADATA_ROWS.set(0);
        let office = offices[index + 5].clone();
        assert!(!office.durable_have(&mailbox_id, &outer).unwrap());
        let keys = relay.secret_bytes();
        let (client, server) = tokio::io::duplex(256 * 1024);
        let (entered, admitted) = tokio::sync::oneshot::channel();
        let mut task = tokio::spawn(async move {
            let identity = DeviceIdentity::from_secret_bytes(keys.0, keys.1);
            let mut channel = crate::transport::SecureChannel::accept(server, &identity)
                .await
                .map_err(|error| format!("server handshake: {error:?}"))?;
            let store = Mutex::new(office);
            let budget = crate::node::session::RemoteHaveBudget::default();
            let mut authorized = None;
            let mut exact_queries = 0;
            while let Ok(bytes) = channel.recv().await {
                if crate::node::session::durable_have_query_for_test(&bytes)
                    == Some((mailbox_id, outer))
                {
                    exact_queries += 1;
                    if exact_queries == 2 {
                        // The first HAVE was answered by the actual empty store.
                        // This second HAVE is emitted by upload_history_event
                        // only after a ready selected export supplied its body.
                        entered.send(()).map_err(|_| "admission observer closed")?;
                        return match tokio::time::timeout(Duration::from_secs(5), channel.recv())
                            .await
                        {
                            Ok(Err(_)) => Ok(()),
                            Ok(Ok(_)) => Err("cancelled client sent another request".into()),
                            Err(_) => Err("cancelled client transport did not retire".into()),
                        };
                    }
                }
                crate::postoffice::mailbox_service::serve(
                    &mut channel,
                    &store,
                    &bytes,
                    &budget,
                    &mut authorized,
                )
                .await
                .map_err(|error| format!("mailbox dispatcher: {error:?}"))?;
            }
            Err::<(), String>("client closed before the ready repair request".into())
        });
        let mut channel = tokio::time::timeout(
            Duration::from_secs(5),
            crate::transport::SecureChannel::connect(client, &node.identity, Some(&relay.public())),
        )
        .await
        .expect("client handshake deadline")
        .unwrap();
        let mut round = Box::pin(node.opaque_mailbox_round_confirmed(
            &mut channel,
            &peer,
            Some(conversation),
            mailbox,
            Some(inner),
            MailboxIntent::HistoryPublication,
        ));
        let admission = tokio::time::timeout(Duration::from_secs(5), async {
            tokio::select! {
                result = &mut round => Err(format!("repair returned before its hold: {result:?}")),
                result = admitted => result.map_err(|_| "repair admission closed".to_owned()),
            }
        })
        .await;
        // Drop the actual operation while its ready repair is on the wire.
        // Retire its transport and server before inspecting any fixture result.
        drop(round);
        drop(channel);
        let retirement = tokio::time::timeout(Duration::from_secs(5), &mut task).await;
        if retirement.is_err() {
            task.abort();
            let _ = task.await;
        }
        admission.expect("ready repair admission deadline").unwrap();
        retirement
            .expect("server retirement deadline")
            .unwrap()
            .unwrap();
        preparation_rows.push(incremental::HISTORY_METADATA_ROWS.get());
    }
    assert!(preparation_rows[0] > 0);
    assert_eq!(
        preparation_rows,
        vec![preparation_rows[0]; 4],
        "membership resolution and repair must share one prepared export"
    );
    assert!(
        started.elapsed() < Duration::from_secs(20),
        "cancellations must leave time to test within the 30-second protection window"
    );
    // A fifth real scope must acquire capacity immediately; expiry is not the
    // recovery mechanism. Its selected target also proves the exchange finished.
    let fifth = tokio::time::timeout(
        Duration::from_secs(5),
        counted_scope_exchange_with_intent(
            &node,
            offices[9].clone(),
            &relays[2],
            &peer,
            conversation,
            false,
            Some(inner),
            MailboxIntent::HistoryPublication,
        ),
    )
    .await
    .expect("unrelated fifth scope must not wait for unfinished protection expiry");
    assert!(fifth.2.contains(&(inner, outers[4])));
    assert!(started.elapsed() < Duration::from_secs(30));
}

#[tokio::test]
async fn history_publication_legacy_confirmation_keeps_ordinary_custody_failure() {
    use crate::{discovery::Announce, eventlog::sync::network::NetworkSyncStore};
    use futures_util::FutureExt;
    let directory = tempfile::tempdir().unwrap();
    let recipient = DeviceIdentity::generate();
    let proof = Announce::new_with_account(&recipient, &Account::generate(), "Recipient", 9);
    let (node, _, _) = super::super::test_support::node_with_files(
        directory.path(),
        DeviceIdentity::generate(),
        Account::generate(),
        &proof,
    );
    let conversation = super::super::conversation::dm_conversation_id(
        &node.identity.public(),
        &recipient.public(),
    );
    let event = Event::new(
        &node.identity,
        conversation,
        1,
        vec![],
        1,
        0,
        EventKind::Message,
        vec![7; 32],
    );
    let inner = event.id;
    let relay = DeviceIdentity::generate();
    let mailbox = RelayMailbox::new(&node.identity, &recipient.public(), &relay.public()).unwrap();
    let mailbox_id = mailbox.id();
    let outer = mailbox.wrap(&event).unwrap().id;
    node.log.lock().unwrap().append_durable(event).unwrap();
    let original_root = tempfile::tempdir().unwrap();
    let original = IndexedPostOffice::open_with_lease(
        ProfileStorageLease::acquire(original_root.path()).unwrap(),
        &original_root.path().join("relay.log"),
        "pw",
        DeviceIdentity::generate(),
    )
    .unwrap();
    let replacement_root = tempfile::tempdir().unwrap();
    let replacement = IndexedPostOffice::open_with_lease(
        ProfileStorageLease::acquire(replacement_root.path()).unwrap(),
        &replacement_root.path().join("relay.log"),
        "pw",
        DeviceIdentity::generate(),
    )
    .unwrap();
    let keys = relay.secret_bytes();
    let (client, server) = tokio::io::duplex(256 * 1024);
    let task = tokio::spawn(async move {
        let identity = DeviceIdentity::from_secret_bytes(keys.0, keys.1);
        let mut channel = crate::transport::SecureChannel::accept(server, &identity)
            .await
            .unwrap();
        let store = Mutex::new(original);
        let budget = crate::node::session::RemoteHaveBudget::default();
        // The actual first probe reaches the ordinary protocol handler, which
        // negotiates unsupported without forcing the client's internal mode.
        assert!(matches!(
            crate::node::session::serve_one_budgeted(&mut channel, &store, &budget)
                .await
                .unwrap(),
            crate::node::session::Served::Handled(_)
        ));
        let mut replacement = Some(replacement);
        let mut retired = false;
        while let Ok(bytes) = channel.recv().await {
            if crate::node::session::durable_have_query_for_test(&bytes)
                == Some((mailbox_id, outer))
            {
                let mut store = store.lock().unwrap();
                assert!(store.durable_have(&mailbox_id, &outer).unwrap());
                *store = replacement.take().expect("one exact custody query");
                assert!(!store.durable_have(&mailbox_id, &outer).unwrap());
                retired = true;
            }
            crate::node::session::serve_wire_bytes_budgeted(&mut channel, &store, &bytes, &budget)
                .await
                .unwrap();
        }
        retired
    });
    let mut channel =
        crate::transport::SecureChannel::connect(client, &node.identity, Some(&relay.public()))
            .await
            .unwrap();
    // Catch a regression panic so this fixture still retires its actual server.
    let result = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        std::panic::AssertUnwindSafe(node.opaque_mailbox_round_confirmed(
            &mut channel,
            &recipient.public(),
            Some(conversation),
            mailbox,
            Some(inner),
            MailboxIntent::HistoryPublication,
        ))
        .catch_unwind(),
    )
    .await;
    let held = if matches!(&result, Ok(Ok(Ok(_)))) {
        Some(
            tokio::time::timeout(
                std::time::Duration::from_secs(5),
                crate::node::session::request_durable_have(&mut channel, mailbox_id, outer),
            )
            .await,
        )
    } else {
        None
    };
    drop(channel);
    let retired = task.await.unwrap();
    let uploaded = result
        .expect("legacy round deadline")
        .expect("legacy confirmation must not panic")
        .expect("ordinary legacy publication");
    assert!(uploaded.contains(&(inner, outer)));
    assert!(
        retired,
        "the real stored target must disappear at the exact HAVE"
    );
    assert!(
        !held.unwrap().unwrap().unwrap(),
        "legacy dispatch is not current custody"
    );
}

#[tokio::test]
async fn history_publication_confirmation_rejects_source_change_during_positive_have() {
    use crate::{discovery::Announce, eventlog::sync::network::NetworkSyncStore};
    for federated in [false, true] {
        let directory = tempfile::tempdir().unwrap();
        let recipient = DeviceIdentity::generate();
        let proof = Announce::new_with_account(&recipient, &Account::generate(), "Recipient", 9);
        let (node, _, _) = super::super::test_support::node_with_files(
            directory.path(),
            DeviceIdentity::generate(),
            Account::generate(),
            &proof,
        );
        node.set_bridge_discovery_enabled(true);
        let conversation = super::super::conversation::dm_conversation_id(
            &node.identity.public(),
            &recipient.public(),
        );
        let event = Event::new(
            &node.identity,
            conversation,
            1,
            vec![],
            1,
            0,
            EventKind::Message,
            vec![7; 32],
        );
        let inner = event.id;
        node.log.lock().unwrap().append_durable(event).unwrap();
        let relay = DeviceIdentity::generate();
        let relay_root = tempfile::tempdir().unwrap();
        let office = IndexedPostOffice::open_with_lease(
            ProfileStorageLease::acquire(relay_root.path()).unwrap(),
            &relay_root.path().join("relay.log"),
            "pw",
            DeviceIdentity::generate(),
        )
        .unwrap();
        let first = counted_scope_exchange_with_intent(
            &node,
            office.clone(),
            &relay,
            &recipient.public(),
            conversation,
            federated,
            None,
            MailboxIntent::HistoryPublication,
        )
        .await;
        let outer = first.2.iter().find(|(id, _)| *id == inner).unwrap().1;
        let mailbox = if federated {
            RelayMailbox::federated(&node.identity, &recipient.public()).unwrap()
        } else {
            RelayMailbox::new(&node.identity, &recipient.public(), &relay.public()).unwrap()
        };
        let mailbox_id = mailbox.id();
        assert!(office.durable_have(&mailbox_id, &outer).unwrap());
        let before = node
            .sync_store(&recipient.public())
            .lock()
            .unwrap()
            .history_sync_stamp(&conversation)
            .unwrap()
            .expect("known source stamp");
        let generation = node.privacy.generation.load(Ordering::SeqCst);
        let keys = relay.secret_bytes();
        let (client, server) = tokio::io::duplex(256 * 1024);
        let (entered, admitted) = tokio::sync::oneshot::channel();
        let (release, released) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(async move {
            let identity = DeviceIdentity::from_secret_bytes(keys.0, keys.1);
            let mut channel = crate::transport::SecureChannel::accept(server, &identity)
                .await
                .unwrap();
            let store = Mutex::new(office);
            let budget = crate::node::session::RemoteHaveBudget::default();
            let mut authorized = None;
            let mut hold = Some((entered, released));
            while let Ok(bytes) = channel.recv().await {
                if crate::node::session::durable_have_query_for_test(&bytes)
                    == Some((mailbox_id, outer))
                    && let Some((entered, released)) = hold.take()
                {
                    assert!(
                        store
                            .lock()
                            .unwrap()
                            .durable_have(&mailbox_id, &outer)
                            .unwrap()
                    );
                    entered.send(()).unwrap();
                    tokio::time::timeout(std::time::Duration::from_secs(5), released)
                        .await
                        .unwrap()
                        .unwrap();
                    assert!(
                        store
                            .lock()
                            .unwrap()
                            .durable_have(&mailbox_id, &outer)
                            .unwrap()
                    );
                }
                // The production dispatcher returns the real positive HAVE;
                // neither the response nor durable custody is fabricated.
                crate::postoffice::mailbox_service::serve(
                    &mut channel,
                    &store,
                    &bytes,
                    &budget,
                    &mut authorized,
                )
                .await
                .unwrap();
            }
            hold.is_none()
        });
        let mut channel =
            crate::transport::SecureChannel::connect(client, &node.identity, Some(&relay.public()))
                .await
                .unwrap();
        let mutate = async {
            tokio::time::timeout(std::time::Duration::from_secs(5), admitted)
                .await
                .unwrap()
                .unwrap();
            let fresh = Event::new(
                &node.identity,
                conversation,
                2,
                vec![inner],
                2,
                0,
                EventKind::Message,
                vec![8; 32],
            );
            node.log.lock().unwrap().append_durable(fresh).unwrap();
            let after = node
                .sync_store(&recipient.public())
                .lock()
                .unwrap()
                .history_sync_stamp(&conversation)
                .unwrap()
                .expect("changed known source stamp");
            assert_ne!(before, after);
            assert_eq!(node.privacy.generation.load(Ordering::SeqCst), generation);
            release.send(()).unwrap();
        };
        let recipient_public = recipient.public();
        let round = node.opaque_mailbox_round_confirmed(
            &mut channel,
            &recipient_public,
            Some(conversation),
            mailbox,
            Some(inner),
            MailboxIntent::HistoryPublication,
        );
        let result = tokio::time::timeout(std::time::Duration::from_secs(10), async {
            tokio::join!(round, mutate).0
        })
        .await;
        drop(channel);
        let held = task.await.unwrap();
        assert!(
            held,
            "must hold the exact real positive HAVE before changing source"
        );
        assert!(
            matches!(
                result.unwrap(),
                Err(crate::node::session::SessionError::Store(
                    LogError::StaleCursor
                ))
            ),
            "source replacement while HAVE is pending must reject the old selection"
        );
    }
}

#[tokio::test]
async fn settled_history_publication_does_not_refill_replaced_relay_without_a_target() {
    use crate::{discovery::Announce, eventlog::sync::network::NetworkSyncStore};
    for federated in [false, true] {
        let directory = tempfile::tempdir().unwrap();
        let recipient = DeviceIdentity::generate();
        let proof = Announce::new_with_account(&recipient, &Account::generate(), "Recipient", 9);
        let (node, _, _) = super::super::test_support::node_with_files(
            directory.path(),
            DeviceIdentity::generate(),
            Account::generate(),
            &proof,
        );
        node.set_bridge_discovery_enabled(true);
        let conversation = super::super::conversation::dm_conversation_id(
            &node.identity.public(),
            &recipient.public(),
        );
        let mut messages = Vec::new();
        for sequence in 1..=3 {
            let event = Event::new(
                &node.identity,
                conversation,
                sequence,
                messages.last().copied().into_iter().collect(),
                sequence,
                0,
                EventKind::Message,
                vec![7; 512],
            );
            messages.push(event.id);
            node.log.lock().unwrap().append_durable(event).unwrap();
        }
        let relay = DeviceIdentity::generate();
        let original_root = tempfile::tempdir().unwrap();
        let original = IndexedPostOffice::open_with_lease(
            ProfileStorageLease::acquire(original_root.path()).unwrap(),
            &original_root.path().join("relay.log"),
            "pw",
            DeviceIdentity::generate(),
        )
        .unwrap();
        incremental::COMPLETION_STAMP_READS.with(|reads| reads.set(0));
        incremental::CONTROL_SCOPE_READS.with(|reads| reads.set(0));
        let first = counted_scope_exchange_with_intent(
            &node,
            original.clone(),
            &relay,
            &recipient.public(),
            conversation,
            federated,
            None,
            MailboxIntent::HistoryPublication,
        )
        .await;
        let mailbox = if federated {
            RelayMailbox::federated(&node.identity, &recipient.public()).unwrap()
        } else {
            RelayMailbox::new(&node.identity, &recipient.public(), &relay.public()).unwrap()
        };
        for id in &messages {
            let outer = first.2.iter().find(|(inner, _)| inner == id).unwrap().1;
            assert!(original.durable_have(&mailbox.id(), &outer).unwrap());
        }
        assert_eq!(
            incremental::COMPLETION_STAMP_READS.with(|reads| reads.replace(0)),
            1
        );
        let (_, probes, uploaded) = counted_scope_exchange_with_intent(
            &node,
            original.clone(),
            &relay,
            &recipient.public(),
            conversation,
            federated,
            None,
            MailboxIntent::HistoryPublication,
        )
        .await;
        assert_eq!(probes, 0);
        assert!(uploaded.is_empty());
        assert_eq!(
            incremental::COMPLETION_STAMP_READS.with(|reads| reads.get()),
            0
        );
        assert_eq!(
            incremental::CONTROL_SCOPE_READS.with(|reads| reads.get()),
            0
        );
        let retired = std::mem::take(&mut *node.opaque_upload_cache.lock().unwrap());
        drop(retired);
        let replacement_root = tempfile::tempdir().unwrap();
        let replacement = IndexedPostOffice::open_with_lease(
            ProfileStorageLease::acquire(replacement_root.path()).unwrap(),
            &replacement_root.path().join("relay.log"),
            "pw",
            DeviceIdentity::generate(),
        )
        .unwrap();
        counted_scope_exchange_with_intent(
            &node,
            replacement.clone(),
            &relay,
            &recipient.public(),
            conversation,
            federated,
            None,
            MailboxIntent::HistoryPublication,
        )
        .await;
        for id in &messages {
            let outer = first.2.iter().find(|(inner, _)| inner == id).unwrap().1;
            assert!(
                !replacement.durable_have(&mailbox.id(), &outer).unwrap(),
                "relay replacement is not a request to refill acknowledged source history"
            );
        }
        // The server answers the exact target's real HAVE, then closes before
        // accepting a repair. Failure cannot become a successful confirmation.
        let missing_outer = first
            .2
            .iter()
            .find(|(inner, _)| *inner == messages[0])
            .unwrap()
            .1;
        let relay_keys = relay.secret_bytes();
        let failed_store = replacement.clone();
        let mailbox_id = mailbox.id();
        let (client, server) = tokio::io::duplex(256 * 1024);
        let failure = tokio::spawn(async move {
            let identity = DeviceIdentity::from_secret_bytes(relay_keys.0, relay_keys.1);
            let mut channel = crate::transport::SecureChannel::accept(server, &identity)
                .await
                .unwrap();
            let store = Mutex::new(failed_store);
            let budget = crate::node::session::RemoteHaveBudget::default();
            let mut authorized = None;
            while let Ok(bytes) = channel.recv().await {
                let target = crate::node::session::durable_have_query_for_test(&bytes)
                    == Some((mailbox_id, missing_outer));
                crate::postoffice::mailbox_service::serve(
                    &mut channel,
                    &store,
                    &bytes,
                    &budget,
                    &mut authorized,
                )
                .await
                .unwrap();
                if target {
                    assert!(
                        !store
                            .lock()
                            .unwrap()
                            .durable_have(&mailbox_id, &missing_outer)
                            .unwrap()
                    );
                    return;
                }
            }
            panic!("the explicit target must require an actual fresh HAVE");
        });
        let mut channel =
            crate::transport::SecureChannel::connect(client, &node.identity, Some(&relay.public()))
                .await
                .unwrap();
        let failed = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            node.opaque_mailbox_round_confirmed(
                &mut channel,
                &recipient.public(),
                Some(conversation),
                if federated {
                    RelayMailbox::federated(&node.identity, &recipient.public()).unwrap()
                } else {
                    RelayMailbox::new(&node.identity, &recipient.public(), &relay.public()).unwrap()
                },
                Some(messages[0]),
                MailboxIntent::HistoryPublication,
            ),
        )
        .await
        .unwrap();
        assert!(failed.is_err());
        drop(channel);
        failure.await.unwrap();
        assert!(
            !replacement
                .durable_have(&mailbox.id(), &missing_outer)
                .unwrap()
        );
        let requested = counted_scope_exchange_with_intent(
            &node,
            replacement.clone(),
            &relay,
            &recipient.public(),
            conversation,
            federated,
            Some(messages[0]),
            MailboxIntent::HistoryPublication,
        )
        .await;
        let outer = requested
            .2
            .iter()
            .find(|(inner, _)| *inner == messages[0])
            .unwrap()
            .1;
        assert!(replacement.durable_have(&mailbox.id(), &outer).unwrap());
        for id in &messages[1..] {
            let outer = first.2.iter().find(|(inner, _)| inner == id).unwrap().1;
            assert!(
                !replacement.durable_have(&mailbox.id(), &outer).unwrap(),
                "explicit confirmation must not restore unrelated historical messages"
            );
        }
        let absent = EventId::new([0xff; 32]);
        let rejected = counted_scope_exchange_with_intent(
            &node,
            replacement.clone(),
            &relay,
            &recipient.public(),
            conversation,
            federated,
            Some(absent),
            MailboxIntent::HistoryPublication,
        )
        .await;
        assert!(!rejected.2.iter().any(|(inner, _)| *inner == absent));
        // The replacement above changed remote incarnation after the local
        // upload entry was evicted. Repeat both exact negative membership and
        // selected-target lookup; only the selected target needs fresh custody.
        for target in [absent, messages[0]] {
            for repeat in 0..2 {
                incremental::HISTORY_METADATA_ROWS.with(|rows| rows.set(0));
                let repeated = counted_scope_exchange_with_intent(
                    &node,
                    replacement.clone(),
                    &relay,
                    &recipient.public(),
                    conversation,
                    federated,
                    Some(target),
                    MailboxIntent::HistoryPublication,
                )
                .await;
                if target == absent {
                    assert!(!repeated.2.iter().any(|(inner, _)| *inner == absent));
                    assert_eq!(
                        repeated.1, 0,
                        "unselected target must not invent wrapper custody"
                    );
                } else {
                    assert!(repeated.2.iter().any(|(inner, _)| *inner == target));
                    assert_eq!(
                        repeated.1, 2,
                        "selected target requires the production exact HAVE and independent fixture HAVE"
                    );
                }
                if repeat == 1 {
                    assert_eq!(
                        incremental::HISTORY_METADATA_ROWS.with(|rows| rows.get()),
                        0,
                        "same target after eviction and relay replacement must not repeat local preparation: federated={federated} target={target:?}"
                    );
                }
            }
        }
        // Privacy changes invalidate local membership qualification as well as
        // current network admission, even when the target and relay are stable.
        node.privacy
            .generation
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        incremental::HISTORY_METADATA_ROWS.with(|rows| rows.set(0));
        let requalified = counted_scope_exchange_with_intent(
            &node,
            replacement.clone(),
            &relay,
            &recipient.public(),
            conversation,
            federated,
            Some(messages[0]),
            MailboxIntent::HistoryPublication,
        )
        .await;
        assert!(requalified.2.iter().any(|(inner, _)| *inner == messages[0]));
        assert!(
            incremental::HISTORY_METADATA_ROWS.with(|rows| rows.get()) > 0,
            "changed privacy generation must requalify the selected source"
        );
        let event = Event::new(
            &node.identity,
            conversation,
            4,
            vec![*messages.last().unwrap()],
            4,
            0,
            EventKind::Message,
            vec![8; 512],
        );
        let fresh = event.id;
        node.log.lock().unwrap().append_durable(event).unwrap();
        let changed = counted_scope_exchange_with_intent(
            &node,
            replacement.clone(),
            &relay,
            &recipient.public(),
            conversation,
            federated,
            Some(fresh),
            MailboxIntent::HistoryPublication,
        )
        .await;
        let outer = changed
            .2
            .iter()
            .find(|(inner, _)| *inner == fresh)
            .unwrap()
            .1;
        assert!(
            replacement.durable_have(&mailbox.id(), &outer).unwrap(),
            "a changed local selection must still publish new messages"
        );
    }
}

#[tokio::test]
async fn control_history_reuses_the_local_selection_across_mailboxes() {
    use crate::{eventlog::sync::network::NetworkSyncStore, node::channels::ControlReplayTargets};
    let (_dir, node, remote, _, _) = cold_history(0);
    node.cached_peer_snapshot_async().await.unwrap();
    let peer = remote.public();
    let conversation = node
        .create_channel("Control history", vec![peer.clone()])
        .await
        .unwrap();
    node.await_channel_metadata(conversation).await.unwrap();
    let message = node
        .enqueue_channel_message_reply_expiring_if(conversation, b"hello", None, None, |commit| {
            commit()
        })
        .unwrap();
    node.await_channel_metadata(conversation).await.unwrap();

    let root = tempfile::tempdir().unwrap();
    let office = IndexedPostOffice::open_with_lease(
        ProfileStorageLease::acquire(root.path()).unwrap(),
        &root.path().join("relay.log"),
        "pw",
        DeviceIdentity::generate(),
    )
    .unwrap();
    let relay = DeviceIdentity::generate();
    let budget = ControlHistoryBudget::default();
    let database = node.storage.database();
    database.read(|c| {
        c.execute_batch("CREATE TEMP TABLE control_preparations(view BLOB);
            CREATE TEMP TRIGGER observe_control_row AFTER INSERT ON participant_work.participant_sync_rows
            BEGIN INSERT INTO control_preparations VALUES(NEW.view); END;")?;
        Ok(())
    }).unwrap();
    let preparations = || {
        database
            .read(|c| {
                Ok(
                    c.query_row("SELECT count(*) FROM control_preparations", [], |r| {
                        r.get::<_, i64>(0)
                    })?,
                )
            })
            .unwrap()
    };
    let mut first = None;
    let mut expected = message;
    for turn in 0..4 {
        let mailbox = if turn == 1 {
            RelayMailbox::federated(&node.identity, &peer).unwrap()
        } else {
            RelayMailbox::new(&node.identity, &peer, &relay.public()).unwrap()
        };
        if turn == 3 {
            expected = node
                .enqueue_channel_message_reply_expiring_if(
                    conversation,
                    b"new",
                    None,
                    None,
                    |commit| commit(),
                )
                .unwrap();
            node.await_channel_metadata(conversation).await.unwrap();
        }
        let scope = mailbox.id();
        let replay = ControlReplayTargets::new(&budget, std::slice::from_ref(&peer));
        let (mut channel, task) = connect_recording_relay(&node, office.clone(), &relay).await;
        let result = node
            .opaque_mailbox_round_confirmed_observing(
                &mut channel,
                &peer,
                Some(conversation),
                mailbox,
                None,
                MailboxIntent::HistoryPublication,
                RoundObservation::ControlReplay(&replay),
            )
            .await
            .unwrap();
        drop(channel);
        task.await.unwrap();
        if turn == 2 {
            assert!(
                result.selected.is_empty(),
                "the donor must retain its receipt"
            );
            assert_eq!(Some(preparations()), first);
            continue;
        }
        let outer = result
            .selected
            .iter()
            .find(|(id, _)| *id == expected)
            .unwrap()
            .1;
        assert!(NetworkSyncStore::durable_have(&office, &scope, &outer).unwrap());
        if turn == 3 {
            assert!(!result.selected.iter().any(|(id, _)| *id == message));
            continue;
        }
        let count = preparations();
        assert!(count > 0);
        assert_eq!(
            count,
            *first.get_or_insert(count),
            "second mailbox rebuilt the local selection"
        );
    }
}

#[tokio::test]
async fn history_publication_relay_eviction_reuses_the_exact_ready_selection() {
    use crate::{discovery::Announce, eventlog::sync::network::NetworkSyncStore};
    let directory = tempfile::tempdir().unwrap();
    let recipient = DeviceIdentity::generate();
    let proof = Announce::new_with_account(&recipient, &Account::generate(), "Recipient", 9);
    let (node, _, _) = super::super::test_support::node_with_files(
        directory.path(),
        DeviceIdentity::generate(),
        Account::generate(),
        &proof,
    );
    node.configure_privacy(
        directory.path(),
        "pw",
        &node.own_group_proof(),
        std::sync::Arc::new(crate::discovery::DiscoveryVisibility::new(true)),
    )
    .unwrap();
    let other = DeviceIdentity::generate();
    let account = Account::generate();
    let refresh = |name| {
        let proof = Announce::new_with_account(&other, &account, name, 7);
        node.remember_peer(&proof.public(), Some(&proof), "127.0.0.2".parse().unwrap())
            .unwrap();
    };
    refresh("original");
    node.set_bridge_discovery_enabled(true);
    node.cached_peer_snapshot_async().await.unwrap();
    let conversation = node
        .create_channel("Relay history retirement", vec![recipient.public()])
        .await
        .unwrap();
    let mut messages = Vec::new();
    for _ in 0..32 {
        node.await_channel_metadata(conversation).await.unwrap();
        messages.push(
            node.enqueue_channel_message_reply_expiring_if(
                conversation,
                &[b'h'; 1024],
                None,
                None,
                |commit| commit(),
            )
            .unwrap(),
        );
    }
    node.await_channel_metadata(conversation).await.unwrap();
    let database = node.storage.database();
    let selection_ids = || {
        database
            .read(|connection| {
                let mut statement = connection
                    .prepare("SELECT id FROM participant_work.participant_sync_views WHERE retired=0 ORDER BY id")?;
                let rows = statement.query_map([], |row| row.get::<_, Vec<u8>>(0))?;
                Ok(rows.collect::<Result<Vec<_>, _>>()?)
            })
            .unwrap()
    };
    let roots: Vec<_> = (0..6).map(|_| tempfile::tempdir().unwrap()).collect();
    let relays: Vec<_> = roots
        .iter()
        .map(|root| {
            let relay = DeviceIdentity::generate();
            let office = IndexedPostOffice::open_with_lease(
                ProfileStorageLease::acquire(root.path()).unwrap(),
                &root.path().join("relay.log"),
                "pw",
                DeviceIdentity::generate(),
            )
            .unwrap();
            (relay, office)
        })
        .collect();
    let mut before_eviction = Vec::new();
    let mut prior_wrappers = Vec::new();
    for (index, (relay, office)) in relays.iter().enumerate() {
        if index == 4 {
            before_eviction = selection_ids();
            assert_eq!(
                before_eviction.len(),
                4,
                "actual hot history budget is four"
            );
        }
        if index == 5 {
            // The fifth office exercises an unchanged eviction. Rotate again
            // after a third device changes its proof. Even with the same
            // local SQL selection, every remote wrapper needs fresh custody.
            assert_eq!(selection_ids(), before_eviction);
            refresh("renamed");
        }
        let mailbox = RelayMailbox::federated(&node.identity, &recipient.public()).unwrap();
        assert!(
            office
                .mailbox_delta_page(&mailbox.id(), None, 64)
                .unwrap()
                .ids
                .is_empty()
        );
        // Each relay is new and has no completed upload proof. The fifth actual
        // admission must retire an old UploadEntry outside its cache guard.
        incremental::HISTORY_HINT_BATCHES.with(|batches| batches.set(0));
        let (_, custody_probes, uploaded) = recorded_scope_exchange(
            &node,
            office.clone(),
            relay,
            &recipient.public(),
            conversation,
            true,
            None,
            MailboxIntent::HistoryPublication,
        )
        .await;
        incremental::HISTORY_HINT_BATCHES.with(|batches| {
            assert!(
                (1..=3).contains(&batches.get()),
                "32 messages plus channel metadata should use at most three retained-hint batches"
            );
        });
        for outer in &prior_wrappers {
            assert_eq!(
                custody_probes
                    .iter()
                    .filter(|probe| **probe == (mailbox.id(), *outer, false))
                    .count(),
                1,
                "each previously cached message needs exactly one probe before repair",
            );
        }
        prior_wrappers.clear();
        for id in &messages {
            let outer = uploaded.iter().find(|(inner, _)| inner == id).unwrap().1;
            prior_wrappers.push(outer);
            assert!(NetworkSyncStore::durable_have(office, &mailbox.id(), &outer).unwrap());
        }
    }
    assert_eq!(
        selection_ids(),
        before_eviction,
        "a fresh relay must reuse the retired exact-principal SQL identities instead of rebuilding them"
    );
}

#[tokio::test]
async fn history_publication_legacy_round_never_qualifies_quiet() {
    let root = tempfile::tempdir().unwrap();
    let relay_root = tempfile::tempdir().unwrap();
    let recipient = DeviceIdentity::generate();
    let proof = crate::discovery::Announce::new_with_account(
        &recipient,
        &Account::generate(),
        "Recipient",
        9,
    );
    let (node, _, _) = super::super::test_support::node_with_files(
        root.path(),
        DeviceIdentity::generate(),
        Account::generate(),
        &proof,
    );
    node.set_profile_display_name("Publisher").unwrap();
    let peer = node
        .profile_fanout_targets()
        .into_iter()
        .find(|p| p.public == recipient.public())
        .unwrap();
    let conversation = node
        .prepare_current_profile_delivery(&peer)
        .unwrap()
        .unwrap();
    let relay = DeviceIdentity::generate();
    let office = IndexedPostOffice::open_with_lease(
        ProfileStorageLease::acquire(relay_root.path()).unwrap(),
        &relay_root.path().join("relay.log"),
        "pw",
        DeviceIdentity::generate(),
    )
    .unwrap();
    for _ in 0..2 {
        let keys = relay.secret_bytes();
        let server_store = office.clone();
        let (client, server) = tokio::io::duplex(256 * 1024);
        let owner = tokio::spawn(async move {
            let identity = DeviceIdentity::from_secret_bytes(keys.0, keys.1);
            let mut channel = crate::transport::SecureChannel::accept(server, &identity)
                .await
                .unwrap();
            let store = Mutex::new(server_store);
            let budget = crate::node::session::RemoteHaveBudget::default();
            while matches!(
                crate::node::session::serve_one_budgeted(&mut channel, &store, &budget).await,
                Ok(crate::node::session::Served::Handled(_))
            ) {}
        });
        let mut channel =
            crate::transport::SecureChannel::connect(client, &node.identity, Some(&relay.public()))
                .await
                .unwrap();
        let (_, observation, proofs) = node
            .observe_history_publication(
                &mut channel,
                &recipient.public(),
                conversation,
                RoundObservation::Publication(&Default::default(), None),
            )
            .await
            .unwrap();
        drop(channel);
        owner.await.unwrap();
        assert_ne!(
            observation,
            PublicationObservation::QualifiedUnchanged,
            "legacy completion carries no qualified local source proof"
        );
        assert!(proofs.is_empty());
    }
}

#[tokio::test]
async fn confirmed_target_asks_each_unchanged_mailbox_once() {
    let directory = tempfile::tempdir().unwrap();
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
    node.set_bridge_discovery_enabled(true);
    let conversation =
        super::super::conversation::dm_conversation_id(&node.identity.public(), &remote.public());

    let relay = DeviceIdentity::generate();
    let root = tempfile::tempdir().unwrap();
    let office = IndexedPostOffice::open_with_lease(
        ProfileStorageLease::acquire(root.path()).unwrap(),
        &root.path().join("relay.log"),
        "pw",
        DeviceIdentity::generate(),
    )
    .unwrap();
    let event = Event::new(
        &node.identity,
        conversation,
        1,
        Vec::new(),
        1,
        0,
        EventKind::Message,
        vec![9],
    );
    let target = event.id;
    node.log.lock().unwrap().append_durable(event).unwrap();
    while !node
        .log
        .lock()
        .unwrap()
        .repository()
        .unwrap()
        .prepare_kind_metadata_step(crate::eventlog::sync::network::PreparationBudget::default())
        .unwrap()
        .ready
    {}
    let mut scopes = Vec::new();
    for federated in [false, true] {
        let (_, _, selected) = recorded_scope_exchange(
            &node,
            office.clone(),
            &relay,
            &remote.public(),
            conversation,
            federated,
            None,
            MailboxIntent::HistoryPublication,
        )
        .await;
        let outer = selected
            .iter()
            .find(|(inner, _)| *inner == target)
            .unwrap()
            .1;
        let mailbox = if federated {
            RelayMailbox::federated(&node.identity, &remote.public()).unwrap()
        } else {
            RelayMailbox::new(&node.identity, &remote.public(), &relay.public()).unwrap()
        };
        scopes.push((mailbox.id(), outer, true));
    }
    let (mut channel, task) = connect_recording_relay(&node, office.clone(), &relay).await;
    let stamps = || {
        node.sync_store(&remote.public())
            .lock()
            .unwrap()
            .qualification_counts()
            .0
    };
    let before = stamps();
    assert!(
        node.confirm_history_relay_custody(&mut channel, &remote.public(), conversation, target)
            .await
            .unwrap()
    );
    // Per mailbox: completion, exact target source and both sides of HAVE.
    assert_eq!(stamps() - before, 4 * scopes.len());
    drop(channel);
    let (_, probes) = task.await.unwrap();
    assert_eq!(
        probes, scopes,
        "one fresh positive answer per mailbox must suffice for the exact caller"
    );

    // A relayed-only recipient can see the federated copy from another office.
    {
        let mut roster = node.roster.lock().unwrap();
        *roster = Default::default();
        roster.update_relayed(&proof, "127.0.0.1:47479".parse().unwrap(), &node.user_id());
        assert!(!roster.get(&proof.user_id).unwrap().has_direct_route());
    }
    let (mut channel, task) = connect_recording_relay(&node, office, &relay).await;
    assert!(
        node.confirm_history_relay_custody(&mut channel, &remote.public(), conversation, target)
            .await
            .unwrap()
    );
    drop(channel);
    let (_, probes) = task.await.unwrap();
    scopes.reverse();
    assert_eq!(
        probes, scopes,
        "cross-site copy must precede office-local compatibility work"
    );
}

fn cold_history(
    count: u64,
) -> (
    tempfile::TempDir,
    std::sync::Arc<Node>,
    DeviceIdentity,
    ConversationId,
    Option<EventId>,
) {
    let directory = tempfile::tempdir().unwrap();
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
    node.set_bridge_discovery_enabled(true);
    let conversation =
        super::super::conversation::dm_conversation_id(&node.identity.public(), &remote.public());
    let mut previous = None;
    for seq in 1..=count {
        let event = Event::new(
            &node.identity,
            conversation,
            seq,
            previous.into_iter().collect(),
            seq,
            0,
            EventKind::Message,
            vec![7; 8192],
        );
        previous = Some(event.id);
        node.log.lock().unwrap().append_durable(event).unwrap();
    }
    while !node
        .log
        .lock()
        .unwrap()
        .repository()
        .unwrap()
        .prepare_kind_metadata_step(crate::eventlog::sync::network::PreparationBudget::default())
        .unwrap()
        .ready
    {}
    (directory, node, remote, conversation, previous)
}

#[tokio::test(start_paused = true)]
async fn control_history_budget_repair_expires_without_resetting_either_lane() {
    use tokio::time::{Duration, Instant, advance};
    let recovery = ControlHistoryBudget::background();
    let sibling = recovery.new_attempt();
    let start = Instant::now();
    let page = incremental::WRAPPER_PAGE_IDS;
    for _ in 0..2 {
        recovery.admit(HistoryBatch::Selected(page)).unwrap();
        sibling.admit_probes(page, page).unwrap();
    }
    assert!(sibling.new_attempt().admit_probes(1, 1).is_err());
    assert!(
        recovery
            .new_attempt()
            .admit(HistoryBatch::Selected(1))
            .is_err()
    );
    advance(ControlHistoryBudget::WINDOW).await;
    // Acknowledged work enables a burst shared by both workers. Stagger
    // reservations so they outlive the upload that granted the burst.
    sibling.note_upload();
    for i in 1..=4 {
        advance(Duration::from_secs(1)).await;
        recovery.admit(HistoryBatch::Selected(page)).unwrap();
        sibling.admit_probes(page, page).unwrap();
        assert_eq!(recovery.window.lock().unwrap().selected.len(), i * page);
    }
    let early = recovery.new_attempt();
    assert!(early.admit_probes(2, 1).is_err());
    let due = start + Duration::from_secs(63);
    assert_eq!(early.refused_at(), Some(due));
    assert_eq!(recovery.resume_at(), Some(due));
    advance(Duration::from_secs(26)).await;
    // Once quiet, the next page needs three old pages to expire. A new
    // attempt cannot erase reservations or revive an already refused one.
    let selection = sibling.new_attempt();
    let probes = recovery.new_attempt();
    assert!(
        selection
            .admit(HistoryBatch::DensePage {
                prior_rows: 0,
                following: 16
            })
            .is_err()
    );
    assert!(probes.admit_probes(2, page).is_err());
    assert_eq!(selection.refused_at(), Some(due));
    assert_eq!(probes.refused_at(), Some(due));
    advance(Duration::from_secs(3)).await;
    assert!(probes.blocked());
    assert!(!recovery.new_attempt().blocked());
    recovery
        .new_attempt()
        .admit(HistoryBatch::Selected(page))
        .unwrap();
    sibling.new_attempt().admit_probes(page, page).unwrap();
    assert!(sibling.new_attempt().admit_probes(1, 1).is_err());
}

#[tokio::test(start_paused = true)]
async fn control_history_budget_keeps_a_usable_release_before_the_repair_deadline() {
    use tokio::time::{Duration, Instant, advance};
    let budget = ControlHistoryBudget::background();
    let start = Instant::now();
    let page = incremental::WRAPPER_PAGE_IDS;
    budget.admit(HistoryBatch::Selected(page)).unwrap();
    advance(Duration::from_millis(200)).await;
    budget.note_upload();
    advance(Duration::from_millis(100)).await;
    for _ in 0..3 {
        budget.admit(HistoryBatch::Selected(page)).unwrap();
    }
    let refused = budget.new_attempt();
    assert!(
        refused
            .admit(HistoryBatch::DensePage {
                prior_rows: 0,
                following: page
            })
            .is_err()
    );
    assert_eq!(
        refused.refused_at(),
        Some(start + ControlHistoryBudget::WINDOW)
    );
    advance(Duration::from_millis(29_700)).await;
    budget
        .new_attempt()
        .admit(HistoryBatch::Selected(page))
        .unwrap();
    assert!(refused.blocked());

    let account = ControlHistoryBudget::background();
    let sibling = account.new_attempt();
    account.admit(HistoryBatch::Selected(2 * page)).unwrap();
    assert!(sibling.admit(HistoryBatch::Selected(page)).is_err());
    assert!(account.new_attempt().blocked());
    account.note_upload();
    assert!(sibling.blocked());
    assert!(!account.new_attempt().blocked());
    account
        .new_attempt()
        .admit(HistoryBatch::Selected(page))
        .unwrap();
}

#[tokio::test(start_paused = true)]
async fn control_history_budget_shares_sliding_limits_without_partial_windows() {
    let first = ControlHistoryBudget::default();
    let other = first.clone();
    let limit = ControlHistoryBudget::LIMIT;
    first.admit_probes(8, 0).unwrap();
    tokio::time::advance(std::time::Duration::from_secs(1)).await;
    other.admit_probes(limit - 9, 0).unwrap();
    assert!(first.admit_probes(2, 0).is_err());
    assert_eq!(other.window.lock().unwrap().probes.len(), limit - 1);
    // No window reset at an arbitrary wall-clock boundary. Only the first
    // eight reservations become reusable after the next 29 seconds.
    tokio::time::advance(std::time::Duration::from_secs(29)).await;
    assert!(other.resume_at().is_none());
    other.admit_probes(8, 0).unwrap();
    assert!(first.admit_probes(2, 0).is_err());
    tokio::time::advance(std::time::Duration::from_secs(1)).await;
    first.admit_probes(2, 0).unwrap();
}

#[tokio::test(start_paused = true)]
async fn control_history_budget_waits_for_the_unfinished_selection_only_after_refusal() {
    use tokio::time::{Duration, Instant, advance};
    for (remaining, seconds) in [(0, 30), (1, 30), (8, 31)] {
        let budget = ControlHistoryBudget::default();
        let start = Instant::now();
        budget.admit(HistoryBatch::Selected(1)).unwrap();
        budget.admit_probes(2, 1).unwrap();
        advance(Duration::from_secs(1)).await;
        budget.admit(HistoryBatch::Selected(63)).unwrap();
        // A full selection window must allow the probes already paid for.
        budget.admit_probes(55, 16).unwrap();
        let attempt = budget.new_attempt();
        assert!(attempt.admit_probes(8, remaining).is_err());
        let due = start + Duration::from_secs(seconds);
        assert_eq!(attempt.refused_at(), Some(due));
        assert_eq!(budget.resume_at(), Some(due));
        {
            let w = budget.window.lock().unwrap();
            assert_eq!((w.selected.len(), w.probes.len()), (64, 57));
        }
        advance(ControlHistoryBudget::WINDOW - Duration::from_secs(1)).await;
        assert_eq!(budget.new_attempt().blocked(), seconds == 31);
        if seconds == 31 {
            advance(Duration::from_secs(1)).await;
        }
        assert!(!budget.new_attempt().blocked());
        assert!(attempt.blocked(), "the refused attempt cannot revive");
    }
}

#[tokio::test(start_paused = true)]
async fn control_history_budget_coalesces_only_whole_nearby_pages_at_saturation() {
    use tokio::time::{Duration, Instant, advance};
    let page = incremental::WRAPPER_PAGE_IDS;
    for (gap_ms, following, paid, delay_ms) in [
        (200, 3 * page, 64, 400), // No rolling extension to 600 ms.
        (500, page, 64, 500),
        (501, page, 64, 0),
        (100, page - 1, 64, 0),
        (100, 3 * page, 63, 0),
    ] {
        let budget = ControlHistoryBudget::default();
        let first = Instant::now() + ControlHistoryBudget::WINDOW;
        let gap = Duration::from_millis(gap_ms);
        for rows in [page, page, page, paid - 3 * page] {
            budget.admit(HistoryBatch::Selected(rows)).unwrap();
            advance(gap).await;
        }
        let sibling = budget.new_attempt();
        let attempt = budget.new_attempt();
        assert!(
            attempt
                .admit(HistoryBatch::DensePage {
                    prior_rows: 0,
                    following
                })
                .is_err()
        );
        let due = first + Duration::from_millis(delay_ms);
        assert_eq!(attempt.refused_at(), Some(due));
        assert_eq!(budget.resume_at(), Some(due));
        assert_eq!(budget.window.lock().unwrap().selected.len(), paid);
        // An already admitted sibling still owns its actual reservation.
        assert!(sibling.admit(HistoryBatch::Selected(page)).is_err());
        assert_eq!(sibling.refused_at(), Some(first));
        assert_eq!(attempt.refused_at(), Some(due));
        advance(due - Instant::now()).await;
        assert!(!budget.new_attempt().blocked());
        assert!(attempt.blocked());
    }
}

#[tokio::test(start_paused = true)]
async fn control_history_budget_resumes_nearby_dense_pages_on_one_stream() {
    use crate::node::channels::ControlReplayTargets;
    use tokio::time::{Duration, Instant, advance};
    let page = incremental::WRAPPER_PAGE_IDS;
    let count = 4 * page;
    let (_directory, node, remote, conversation, _) = cold_history(count as u64);
    let root = tempfile::tempdir().unwrap();
    let office = IndexedPostOffice::open_with_lease(
        ProfileStorageLease::acquire(root.path()).unwrap(),
        &root.path().join("relay.log"),
        "pw",
        DeviceIdentity::generate(),
    )
    .unwrap();
    let peer = remote.public();
    let (_, _, pairs) = recorded_scope_exchange(
        &node,
        office.clone(),
        &DeviceIdentity::generate(),
        &peer,
        conversation,
        true,
        None,
        MailboxIntent::HistoryPublication,
    )
    .await;
    assert_eq!(pairs.len(), count);
    let relay = DeviceIdentity::generate();
    let budget = ControlHistoryBudget::default();
    let gap = Duration::from_millis(150);
    for _ in 0..4 {
        budget.admit(HistoryBatch::Selected(page)).unwrap();
        budget.admit_probes(page, page).unwrap();
        advance(gap).await;
    }
    let due = Instant::now() + ControlHistoryBudget::WINDOW - gap;
    for turn in 0..2 {
        let recovery = ControlReplayTargets::account_turn(&budget, 0);
        assert!(!recovery.history.blocked());
        let (mut channel, task) = connect_recording_relay(&node, office.clone(), &relay).await;
        let mailbox = RelayMailbox::federated(&node.identity, &peer).unwrap();
        let scope = mailbox.id();
        let result = node
            .opaque_mailbox_round_confirmed_observing(
                &mut channel,
                &peer,
                Some(conversation),
                mailbox,
                None,
                MailboxIntent::HistoryPublication,
                RoundObservation::ControlReplay(&recovery),
            )
            .await;
        drop(channel);
        let (_, observed) = task.await.unwrap();
        if turn == 0 {
            assert!(matches!(
                result,
                Err(crate::node::session::SessionError::ResourceUnavailable)
            ));
            assert!(observed.is_empty());
            assert_eq!(recovery.history.refused_at(), Some(due));
            advance(due - Instant::now() - gap).await;
            assert!(budget.new_attempt().blocked());
            advance(gap).await;
        } else {
            result.unwrap();
            let expected: Vec<_> = pairs
                .iter()
                .map(|&(_, outer)| (scope, outer, true))
                .collect();
            assert_eq!(observed, expected);
        }
    }
}

#[tokio::test(start_paused = true)]
async fn control_history_budget_waits_before_reconnecting_for_the_unfinished_page() {
    use crate::node::channels::ControlReplayTargets;
    use tokio::time::{Duration, advance};
    let (_directory, node, remote, conversation, _) = cold_history(55);
    let root = tempfile::tempdir().unwrap();
    let office = IndexedPostOffice::open_with_lease(
        ProfileStorageLease::acquire(root.path()).unwrap(),
        &root.path().join("relay.log"),
        "pw",
        DeviceIdentity::generate(),
    )
    .unwrap();
    let peer = remote.public();
    recorded_scope_exchange(
        &node,
        office.clone(),
        &DeviceIdentity::generate(),
        &peer,
        conversation,
        true,
        None,
        MailboxIntent::HistoryPublication,
    )
    .await;
    let relay = DeviceIdentity::generate();
    let budget = ControlHistoryBudget::default();
    // Eight slots expire first, enough for the interrupted suffix alone.
    budget.admit(HistoryBatch::Selected(8)).unwrap();
    budget.admit_probes(8, 8).unwrap();
    let second = Duration::from_secs(1);
    advance(second).await;
    budget.admit(HistoryBatch::Selected(8)).unwrap();
    budget.admit_probes(16, 8).unwrap();
    let mut checked = HashSet::new();
    for (turn, expected) in [40, 15, 0].into_iter().enumerate() {
        let replay = ControlReplayTargets::new(&budget, std::slice::from_ref(&peer));
        assert!(!replay.history.blocked());
        let (mut channel, task) = connect_recording_relay(&node, office.clone(), &relay).await;
        let result = node
            .opaque_mailbox_round_confirmed_observing(
                &mut channel,
                &peer,
                Some(conversation),
                RelayMailbox::federated(&node.identity, &peer).unwrap(),
                None,
                MailboxIntent::HistoryPublication,
                RoundObservation::ControlReplay(&replay),
            )
            .await;
        drop(channel);
        let (_, probes) = task.await.unwrap();
        assert_eq!(probes.len(), expected);
        for (_, outer, held) in probes {
            assert!(held && checked.insert(outer));
        }
        if turn == 0 {
            assert!(matches!(
                result,
                Err(crate::node::session::SessionError::ResourceUnavailable)
            ));
            // At second 30 both the next HAVE batch and the old suffix
            // fit. A dense retry would reselect ranks 40..55 in one page.
            advance(ControlHistoryBudget::WINDOW - second).await;
            assert!(budget.new_attempt().blocked());
            advance(second).await;
        } else {
            assert!(result.is_ok());
        }
    }
    assert_eq!(checked.len(), 55);
}

#[tokio::test(start_paused = true)]
async fn control_history_budget_reserves_one_pair_for_cold_and_cached_segment_repairs() {
    use crate::node::session::{SessionError, durable_have_response_for_test};

    let (_directory, mut node, remote, conversation, _) = cold_history(0);
    std::sync::Arc::get_mut(&mut node)
        .unwrap()
        .order_work_observation =
        Some(crate::node::work_observation::OrderWorkObserver::for_test());
    let peer = remote.public();
    let event = Event::new(
        &node.identity,
        conversation,
        1,
        vec![],
        1,
        0,
        EventKind::Message,
        vec![7; 62_000],
    );
    let mailbox = RelayMailbox::federated(&node.identity, &peer).unwrap();
    let [tail, head] = mailbox.segment_event(&event).unwrap().map(|part| part.id);
    node.log.lock().unwrap().append_durable(event).unwrap();

    // Later offices share only the immutable wrapper shape. All start empty.
    use crate::storage::work_summary::DbOwner;
    for owner in [DbOwner::Control, DbOwner::Control, DbOwner::Account] {
        let root = tempfile::tempdir().unwrap();
        let office = IndexedPostOffice::open_with_lease(
            ProfileStorageLease::acquire(root.path()).unwrap(),
            &root.path().join("relay.log"),
            "pw",
            DeviceIdentity::generate(),
        )
        .unwrap();
        let relay = DeviceIdentity::generate();
        let budget = ControlHistoryBudget::default();
        let replay =
            crate::node::channels::ControlReplayTargets::new(&budget, std::slice::from_ref(&peer));
        for (available, revoke) in [(1, false), (2, true), (2, false)] {
            budget
                .admit_probes(ControlHistoryBudget::LIMIT - available, 0)
                .unwrap();
            let (mut channel, task) = connect_recording_relay(&node, office.clone(), &relay).await;
            if revoke {
                let source = node.clone();
                channel.set_test_frame_observer(std::sync::Arc::new(move |sent, bytes| {
                    if !sent && durable_have_response_for_test(bytes).is_some() {
                        source.privacy.generation.fetch_add(1, Ordering::SeqCst);
                    }
                }));
            }
            let result = owner
                .scope(node.opaque_mailbox_round_confirmed_observing(
                    &mut channel,
                    &peer,
                    Some(conversation),
                    RelayMailbox::federated(&node.identity, &peer).unwrap(),
                    None,
                    MailboxIntent::HistoryPublication,
                    RoundObservation::ControlReplay(&replay),
                ))
                .await;
            drop(channel);
            let (_, probes) = task.await.unwrap();
            let stored = office
                .mailbox_delta_page(&mailbox.id(), None, 64)
                .unwrap()
                .ids;
            if available == 1 {
                assert!(matches!(result, Err(SessionError::ResourceUnavailable)));
                assert!(probes.is_empty() && stored.is_empty());
            } else if revoke {
                assert!(matches!(
                    result,
                    Err(SessionError::Store(LogError::StaleCursor))
                ));
                assert_eq!(probes, [(mailbox.id(), tail, false)]);
                assert!(stored.is_empty());
            } else {
                result.unwrap();
                // Each negative existence probe must be followed by exactly
                // one upload and its positive durable acknowledgement. The
                // wire opcode is shared. The latter confirms a new write.
                assert_eq!(
                    probes,
                    [
                        (mailbox.id(), tail, false),
                        (mailbox.id(), tail, true),
                        (mailbox.id(), head, false),
                        (mailbox.id(), head, true),
                    ]
                );
                assert_eq!(
                    budget.window.lock().unwrap().probes.len(),
                    ControlHistoryBudget::LIMIT
                );
                assert_eq!(stored.len(), 2);
            }
            tokio::time::advance(ControlHistoryBudget::WINDOW).await;
        }
    }
    // Each office saw a revoked probe followed by a retry and two
    // confirmed parts. Sharing the same federated wrappers is not a resend.
    let observer = node
        .order_work_observation
        .as_ref()
        .unwrap()
        .lock()
        .unwrap();
    assert_eq!(observer.replay_counts(), (6, 2, 4, 0));
    assert_eq!(observer.account_counts(), (3, 1, 2, 0, 3, 0));
}

#[tokio::test(start_paused = true)]
async fn control_history_budget_limits_account_recovery_even_with_a_confirmation_target() {
    let (_directory, node, remote, conversation, target) = cold_history(7);
    let root = tempfile::tempdir().unwrap();
    let office = IndexedPostOffice::open_with_lease(
        ProfileStorageLease::acquire(root.path()).unwrap(),
        &root.path().join("relay.log"),
        "pw",
        DeviceIdentity::generate(),
    )
    .unwrap();
    let peer = remote.public();
    let relay = DeviceIdentity::generate();
    let live = DeviceIdentity::generate();
    let budget = ControlHistoryBudget::default();
    budget.exhaust_selection_for_test();
    let recovery = crate::node::channels::ControlReplayTargets::account_turn(&budget, 0);
    for (index, (route, mode)) in [
        (&relay, RoundObservation::ControlReplay(&recovery)),
        (&live, RoundObservation::None),
        (&relay, RoundObservation::ControlReplay(&recovery)),
    ]
    .into_iter()
    .enumerate()
    {
        if index == 2 {
            tokio::time::advance(ControlHistoryBudget::WINDOW).await;
        }
        let (mut channel, task) = connect_recording_relay(&node, office.clone(), route).await;
        let mailbox = RelayMailbox::new(&node.identity, &peer, &route.public()).unwrap();
        let scope = mailbox.id();
        let result = node
            .opaque_mailbox_round_confirmed_observing(
                &mut channel,
                &peer,
                Some(conversation),
                mailbox,
                target,
                MailboxIntent::HistoryPublication,
                mode,
            )
            .await;
        drop(channel);
        let (_, observed) = task.await.unwrap();
        let stored = office.mailbox_delta_page(&scope, None, 64).unwrap().ids;
        if index == 0 {
            assert!(matches!(
                result,
                Err(crate::node::session::SessionError::ResourceUnavailable)
            ));
            assert!(observed.is_empty() && stored.is_empty());
        } else {
            let result = result.unwrap();
            assert!(result.confirmed);
            assert_eq!(stored.len(), 7);
            let (_, outer) = result
                .selected
                .iter()
                .find(|(id, _)| Some(*id) == target)
                .unwrap();
            assert!(observed.contains(&(scope, *outer, true)));
        }
    }
}

#[tokio::test(start_paused = true)]
async fn interleaved_control_replays_share_preparation_but_keep_independent_receipts() {
    use crate::node::channels::ControlReplayTargets;
    use crate::storage::database::observations::READ_GUARDS;
    let page = incremental::WRAPPER_PAGE_IDS;
    let count = 2 * page + 7;
    let (_directory, node, remote, conversation, previous) = cold_history(count as u64);
    let root = tempfile::tempdir().unwrap();
    let office = IndexedPostOffice::open_with_lease(
        ProfileStorageLease::acquire(root.path()).unwrap(),
        &root.path().join("relay.log"),
        "pw",
        DeviceIdentity::generate(),
    )
    .unwrap();
    let peer = remote.public();
    let (_, _, pairs) = recorded_scope_exchange(
        &node,
        office.clone(),
        &DeviceIdentity::generate(),
        &peer,
        conversation,
        true,
        None,
        MailboxIntent::HistoryPublication,
    )
    .await;
    assert_eq!(pairs.len(), count);
    let routes = [DeviceIdentity::generate(), DeviceIdentity::generate()];
    let mut metadata_rows = Vec::new();
    let mut reads = Vec::new();
    for turn in 0..4 {
        for (index, relay) in routes.iter().enumerate() {
            let budget = ControlHistoryBudget::default();
            budget
                .admit(HistoryBatch::Selected(ControlHistoryBudget::LIMIT - page))
                .unwrap();
            let recovery = if index == 0 {
                ControlReplayTargets::account_turn(&budget, 0)
            } else {
                ControlReplayTargets::new(&budget, std::slice::from_ref(&peer))
            };
            let (mut channel, task) = connect_recording_relay(&node, office.clone(), relay).await;
            let mailbox = RelayMailbox::federated(&node.identity, &peer).unwrap();
            let scope = mailbox.id();
            incremental::HISTORY_METADATA_ROWS.set(0);
            let before = READ_GUARDS.get();
            let result = node
                .opaque_mailbox_round_confirmed_observing(
                    &mut channel,
                    &peer,
                    Some(conversation),
                    mailbox,
                    None,
                    MailboxIntent::HistoryPublication,
                    RoundObservation::ControlReplay(&recovery),
                )
                .await;
            metadata_rows.push(incremental::HISTORY_METADATA_ROWS.get());
            reads.push(READ_GUARDS.get() - before);
            drop(channel);
            let (_, observed) = task.await.unwrap();
            let expected: Vec<_> = pairs
                .iter()
                .skip(turn * page)
                .take(page)
                .map(|&(_, outer)| (scope, outer, true))
                .collect();
            assert_eq!(observed, expected, "route {index}, turn {turn}");
            if turn < 2 {
                assert!(matches!(
                    result,
                    Err(crate::node::session::SessionError::ResourceUnavailable)
                ));
            } else {
                result.unwrap();
            }
        }
        tokio::time::advance(ControlHistoryBudget::WINDOW).await;
    }
    // Full dense pages need no speculative lookahead on either route.
    eprintln!("metadata rows {metadata_rows:?}, loopback read guards {reads:?}");
    for (turn, pair) in metadata_rows.as_chunks::<2>().0.iter().enumerate() {
        let limit = count.saturating_sub(turn * page).min(page);
        assert!(
            pair.iter().all(|&rows| rows <= limit),
            "turn {turn}, rows {pair:?}"
        );
    }

    // Extending one sender's cut must leave the other sender's selection
    // usable. Each must discover the append without replaying old wrappers.
    let next = count as u64 + 1;
    let event = Event::new(
        &node.identity,
        conversation,
        next,
        previous.into_iter().collect(),
        next,
        0,
        EventKind::Message,
        vec![8; 8192],
    );
    let appended = event.id;
    node.log.lock().unwrap().append_durable(event).unwrap();
    for relay in &routes {
        let (_, probes, selected) = recorded_scope_exchange(
            &node,
            office.clone(),
            relay,
            &peer,
            conversation,
            true,
            None,
            MailboxIntent::HistoryPublication,
        )
        .await;
        assert!(selected.iter().any(|(inner, _)| *inner == appended));
        assert!(
            probes
                .iter()
                .all(|(_, outer, _)| !pairs.iter().any(|(_, old)| old == outer))
        );
    }
}

#[tokio::test(start_paused = true)]
async fn control_history_budget_keeps_a_parked_page_across_unrelated_route_refreshes() {
    use crate::{discovery::Announce, node::channels::ControlReplayTargets};
    let page = incremental::WRAPPER_PAGE_IDS;
    let count = 3 * page + 7;
    let (directory, node, remote, conversation, _) = cold_history(count as u64);
    node.configure_privacy(
        directory.path(),
        "pw",
        &node.signed_announce("Local", 47474),
        std::sync::Arc::new(crate::discovery::DiscoveryVisibility::new(true)),
    )
    .unwrap();
    let other = DeviceIdentity::generate();
    let account = Account::generate();
    let record = |device: &DeviceIdentity, name, port| {
        node.privacy
            .state
            .write()
            .unwrap()
            .as_mut()
            .unwrap()
            .proofs
            .record(&Announce::new_with_account(device, &account, name, port))
            .unwrap();
    };
    record(&other, "Other", 9);
    let root = tempfile::tempdir().unwrap();
    let office = IndexedPostOffice::open_with_lease(
        ProfileStorageLease::acquire(root.path()).unwrap(),
        &root.path().join("relay.log"),
        "pw",
        DeviceIdentity::generate(),
    )
    .unwrap();
    let peer = remote.public();
    let (_, _, pairs) = recorded_scope_exchange(
        &node,
        office.clone(),
        &DeviceIdentity::generate(),
        &peer,
        conversation,
        true,
        None,
        MailboxIntent::HistoryPublication,
    )
    .await;
    assert_eq!(pairs.len(), count);
    let relay = DeviceIdentity::generate();
    let mut rows = Vec::new();
    let stamp = || {
        node.sync_store(&peer)
            .lock()
            .unwrap()
            .history_sync_stamp(&conversation)
            .unwrap()
            .unwrap()
    };
    use crate::storage::database::observations::READ_GUARDS;
    let mut work = Vec::new();
    let changes = || {
        node.storage
            .database()
            .read(|c| Ok(c.total_changes()))
            .unwrap()
    };
    for turn in 0..11 {
        if turn == 5 {
            let before = stamp();
            record(&other, "Renamed", 11);
            assert_ne!(stamp(), before, "persisted V3 must still observe the port");
        }
        if turn == 6 {
            // The previous pass already checked one unrelated change. An
            // entire journal of NEW changes is still covered after eviction.
            node.displace_history_uploads_for_test();
            for port in 12..=43 {
                record(&other, "Renamed", port);
            }
        }
        if turn >= 8 {
            // A cold completion and a cold local selection are independent.
            // At turn 8 the complete SQL plan survived displacement. Reload
            // the replacement from storage without either cache on turn 9.
            node.opaque_upload_cache.lock().unwrap().clear();
            if turn >= 9 {
                drop(node.take_prepared_sync_views());
            }
            if turn == 10 {
                record(&other, "Renamed", 44);
            }
        }
        if (1..=3).contains(&turn) {
            // Change a route on either side of parking. A new device on the
            // third interruption must still force a new authorization pass.
            let before = stamp();
            if turn == 2 {
                record(&other, "Renamed", 10);
            }
            node.displace_history_uploads_for_test();
            match turn {
                1 => record(&other, "Renamed", 9),
                3 => record(&DeviceIdentity::generate(), "New", 9),
                _ => {}
            }
            assert_ne!(before, stamp(), "the full certificate must stay exact");
        }
        let budget = ControlHistoryBudget::default();
        budget
            .admit(HistoryBatch::Selected(ControlHistoryBudget::LIMIT - page))
            .unwrap();
        let replay = ControlReplayTargets::account_turn(&budget, 0);
        let (mut channel, task) = connect_recording_relay(&node, office.clone(), &relay).await;
        let mailbox = RelayMailbox::federated(&node.identity, &peer).unwrap();
        let scope = mailbox.id();
        incremental::HISTORY_METADATA_ROWS.set(0);
        incremental::COMPLETION_STAMP_READS.set(0);
        let writes = changes();
        let guards = READ_GUARDS.get();
        let result = node
            .opaque_mailbox_round_confirmed_observing(
                &mut channel,
                &peer,
                Some(conversation),
                mailbox,
                None,
                MailboxIntent::HistoryPublication,
                RoundObservation::ControlReplay(&replay),
            )
            .await;
        work.push((
            incremental::COMPLETION_STAMP_READS.get(),
            READ_GUARDS.get() - guards,
            changes() - writes,
        ));
        rows.push(incremental::HISTORY_METADATA_ROWS.get());
        drop(channel);
        let (_, probes) = task.await.unwrap();
        let expected: Vec<_> = pairs
            .iter()
            .skip(turn * page)
            .take(page)
            .map(|&(_, id)| (scope, id, true))
            .collect();
        assert_eq!(probes, expected, "turn {turn}, metadata {rows:?}");
        if turn < 3 {
            assert!(matches!(
                result,
                Err(crate::node::session::SessionError::ResourceUnavailable)
            ));
        } else {
            result.unwrap();
        }
        tokio::time::advance(ControlHistoryBudget::WINDOW).await;
    }
    eprintln!(
        "parked history metadata rows {rows:?}, replacement checks, read guards, SQL changes {work:?}"
    );
    assert_eq!(&rows[..3], &[page; 3], "each eligible page exactly once");
    assert!(rows[3] >= count, "new device must requalify history");
    assert_eq!(rows[4], 0, "completed retry");
    assert_eq!(work[5].0, 0, "no replacement check on a route refresh");
    assert_eq!(work[5].2, 0, "leave the receipt untouched");
    assert!(
        work[5].1 <= work[4].1,
        "no extra database guards on a route refresh: {work:?}"
    );
    assert_eq!(rows[5], 0, "unrelated port must not restart a warm replay");
    assert_eq!(rows[6], 0, "a displaced warm receipt needs no metadata");
    assert_eq!(work[6], work[4], "a displaced retry stays settled");
    assert_eq!(rows[7], 0, "no further changes after advancing the check");
    assert_eq!(work[7], work[4], "no new evidence to publish");
    assert_eq!(rows[8], 0, "the parked local plan was requalified");
    assert_eq!(work[8].0, 1, "a cold V3 mismatch must check replacement");
    assert!(work[8].2 > 0, "publish a fresh exact receipt");
    assert_eq!(rows[9], 0, "the persisted replacement matches this cut");
    assert_eq!(work[9].0, 0, "no second replacement on cold reload");
    assert_eq!(work[9].2, 0, "the unchanged receipt stays clean");
    assert!(
        rows[10] >= count,
        "a changed cold V3 without a local plan must requalify all rows"
    );
    assert_eq!(work[10].0, 1, "check the cold replacement independently");
}

#[tokio::test(start_paused = true)]
async fn control_history_replay_keeps_confirmation_and_authority_checks_after_a_route_change() {
    use crate::{discovery::Announce, node::channels::ControlReplayTargets};
    let (directory, node, remote, conversation, target) = cold_history(9);
    node.configure_privacy(
        directory.path(),
        "pw",
        &node.signed_announce("Local", 47474),
        std::sync::Arc::new(crate::discovery::DiscoveryVisibility::new(true)),
    )
    .unwrap();
    let other = DeviceIdentity::generate();
    let account = Account::generate();
    let record = |device: &DeviceIdentity, port| {
        node.privacy
            .state
            .write()
            .unwrap()
            .as_mut()
            .unwrap()
            .proofs
            .record(&Announce::new_with_account(device, &account, "Other", port))
            .unwrap();
    };
    record(&other, 9);
    let peer = remote.public();
    let root = tempfile::tempdir().unwrap();
    let relay = DeviceIdentity::generate();
    let office = IndexedPostOffice::open_with_lease(
        ProfileStorageLease::acquire(root.path()).unwrap(),
        &root.path().join("relay.log"),
        "pw",
        DeviceIdentity::generate(),
    )
    .unwrap();
    let mut rows = Vec::new();
    let mut replacements = Vec::new();
    let mut appended = None;
    for turn in 0..7 {
        let confirm = (turn == 2).then_some(target.unwrap());
        match turn {
            1 => record(&other, 10),
            3 => record(&DeviceIdentity::generate(), 9),
            4 => {
                // The change journal cannot certify an arbitrarily long gap.
                for port in 11..=43 {
                    record(&other, port);
                }
            }
            5 => {
                record(&other, 44);
                let next = Event::new(
                    &node.identity,
                    conversation,
                    10,
                    vec![target.unwrap()],
                    10,
                    0,
                    EventKind::Message,
                    vec![7; 32],
                );
                appended = Some(next.id);
                node.log.lock().unwrap().append_durable(next).unwrap();
            }
            _ => {}
        }
        let (mut channel, task) = connect_recording_relay(&node, office.clone(), &relay).await;
        let mailbox = RelayMailbox::new(&node.identity, &peer, &relay.public()).unwrap();
        let budget = ControlHistoryBudget::default();
        let replay = ControlReplayTargets::account_turn(&budget, 0);
        incremental::HISTORY_METADATA_ROWS.set(0);
        incremental::COMPLETION_STAMP_READS.set(0);
        let result = node
            .opaque_mailbox_round_confirmed_observing(
                &mut channel,
                &peer,
                Some(conversation),
                mailbox,
                confirm,
                MailboxIntent::HistoryPublication,
                RoundObservation::ControlReplay(&replay),
            )
            .await
            .unwrap();
        replacements.push(incremental::COMPLETION_STAMP_READS.get());
        rows.push(incremental::HISTORY_METADATA_ROWS.get());
        drop(channel);
        let (_, probes) = task.await.unwrap();
        assert!(!result.quiet && result.proofs.is_empty());
        if turn == 1 {
            assert!(result.selected.is_empty() && probes.is_empty());
        } else if turn == 2 {
            assert!(result.confirmed);
            assert!(probes.iter().any(|(_, _, present)| *present));
        } else if turn == 5 {
            assert!(result.selected.iter().any(|(id, _)| Some(*id) == appended));
        }
        tokio::time::advance(ControlHistoryBudget::WINDOW).await;
    }
    assert!(rows[0] >= 9);
    assert_eq!(rows[1], 0, "background route refresh");
    assert_eq!(replacements[1], 0, "no background replacement");
    assert!(
        replacements[2..=4].iter().all(|n| *n > 0),
        "checks {replacements:?}, metadata {rows:?}"
    );
    assert!(rows[5] > 0, "an append still requires work");
    assert_eq!(rows[6], 0, "settled after upload");
}

#[tokio::test(start_paused = true)]
async fn account_budget_resumes_without_repeating_the_same_priority_probe() {
    use crate::node::channels::ControlReplayTargets;
    let page = incremental::WRAPPER_PAGE_IDS;
    let count = 3 * page + 3;
    let (_directory, node, remote, conversation, _) = cold_history(count as u64);
    let root = tempfile::tempdir().unwrap();
    let office = IndexedPostOffice::open_with_lease(
        ProfileStorageLease::acquire(root.path()).unwrap(),
        &root.path().join("relay.log"),
        "pw",
        DeviceIdentity::generate(),
    )
    .unwrap();
    let peer = remote.public();
    // Populate the federated mailbox through another relay. All subsequent
    // probes are hits, with no previous completion for the measured endpoint.
    let (_, _, pairs) = recorded_scope_exchange(
        &node,
        office.clone(),
        &DeviceIdentity::generate(),
        &peer,
        conversation,
        true,
        None,
        MailboxIntent::HistoryPublication,
    )
    .await;
    assert_eq!(pairs.len(), count);
    let relay = DeviceIdentity::generate();
    let budget = ControlHistoryBudget::default();
    for turn in 0..4 {
        // Leave one ordinary page available per stream. Both priority
        // targets lie in the final page.
        budget
            .admit(HistoryBatch::Selected(ControlHistoryBudget::LIMIT - page))
            .unwrap();
        let recovery = ControlReplayTargets::account_turn(&budget, 0);
        let target = pairs[count - 1 - turn / 2];
        let (mut channel, task) = connect_recording_relay(&node, office.clone(), &relay).await;
        let mailbox = RelayMailbox::federated(&node.identity, &peer).unwrap();
        let scope = mailbox.id();
        let result = node
            .opaque_mailbox_round_confirmed_observing(
                &mut channel,
                &peer,
                Some(conversation),
                mailbox,
                Some(target.0),
                MailboxIntent::HistoryPublication,
                RoundObservation::ControlReplay(&recovery),
            )
            .await;
        drop(channel);
        let (_, observed) = task.await.unwrap();
        let mut expected = Vec::new();
        if turn == 0 || turn == 2 {
            expected.push((scope, target.1, true));
        }
        expected.extend(
            pairs
                .iter()
                .skip(turn * page)
                .take(page)
                .map(|&(_, outer)| (scope, outer, true)),
        );
        if turn == 3 {
            // Ordinary rank and final custody both require fresh evidence.
            expected.push((scope, target.1, true));
            assert!(result.unwrap().confirmed);
        } else {
            assert!(matches!(
                result,
                Err(crate::node::session::SessionError::ResourceUnavailable)
            ));
        }
        assert_eq!(observed, expected, "turn {turn}");
        tokio::time::advance(ControlHistoryBudget::WINDOW).await;
    }
}

#[tokio::test(start_paused = true)]
async fn control_history_budget_reopens_after_confirmed_prefix_without_claiming_completion() {
    assert_history_budget_continuation(HistoryRetry::Reopen).await;
    assert_history_budget_continuation(HistoryRetry::ReopenAfterUpload).await;
}

#[tokio::test(start_paused = true)]
async fn control_history_budget_paces_only_long_dense_continuations() {
    use tokio::time::{Duration, Instant, advance};
    let page = incremental::WRAPPER_PAGE_IDS;
    let long_page = || HistoryBatch::DensePage {
        prior_rows: (2 * ControlHistoryBudget::LIMIT) as u64,
        following: page,
    };
    let budget = ControlHistoryBudget::background();
    let start = Instant::now();
    let waiting = budget.new_attempt();
    waiting
        .check_batch(long_page(), HistoryCheck::Preview { wrote: false })
        .unwrap();
    // The other worker can still take the entire page. Its actual
    // admission makes both a fresh preflight and the original grant fail.
    budget.admit(long_page()).unwrap();
    let preflight = budget.new_attempt();
    assert!(
        preflight
            .check_batch(long_page(), HistoryCheck::Preview { wrote: false })
            .is_err()
    );
    assert_eq!(
        preflight.refused_at(),
        Some(start + ControlHistoryBudget::WINDOW)
    );
    assert!(waiting.admit(long_page()).is_err());
    assert_eq!(waiting.refused_at(), preflight.refused_at());
    budget.admit_probes(page, page).unwrap();
    let refused = budget.new_attempt();
    assert!(refused.admit(long_page()).is_err());
    assert_eq!(
        refused.refused_at(),
        Some(start + ControlHistoryBudget::WINDOW)
    );
    // Complete the reserved probe pair without reducing the response window.
    budget.admit_probes(2, page).unwrap();
    budget.admit(HistoryBatch::Selected(page)).unwrap();
    budget.note_upload();
    assert!(!budget.new_attempt().blocked());
    assert!(refused.blocked());
    budget.admit(long_page()).unwrap();
    budget.admit(long_page()).unwrap();

    // Reservations survive a rate drop. Wait for the last whole page,
    // even if an earlier page could fit at the previous repair rate.
    let recovery = ControlHistoryBudget::background();
    recovery.note_upload();
    for _ in 0..4 {
        advance(Duration::from_secs(1)).await;
        recovery.admit(long_page()).unwrap();
    }
    let sibling = recovery.new_attempt();
    assert!(sibling.admit(long_page()).is_err());
    assert_eq!(sibling.refused_at(), Some(start + Duration::from_secs(34)));
    advance(ControlHistoryBudget::WINDOW).await;
    let next = recovery.new_attempt();
    assert!(!next.blocked());
    next.admit(long_page()).unwrap();
    assert!(next.admit(long_page()).is_err());

    let standard = ControlHistoryBudget::default();
    for _ in 0..4 {
        standard.admit(long_page()).unwrap();
    }
}

#[tokio::test(start_paused = true)]
async fn control_history_budget_combines_simultaneous_middle_page_limits() {
    use tokio::time::{Instant, advance};

    let worker = ControlHistoryBudget::background();
    let page = incremental::WRAPPER_PAGE_IDS;
    let window = ControlHistoryBudget::WINDOW;
    let dense = |prior_rows| HistoryBatch::DensePage {
        prior_rows,
        following: 2 * page,
    };
    for _ in 0..16 {
        let turn = worker.new_attempt();
        turn.admit(dense(0)).unwrap();
        turn.admit_probes(page, page).unwrap();
        turn.note_held_page();
        advance(window).await;
    }

    // Two groups passed preflight before either worker reserved a page.
    let start = Instant::now();
    let winner = worker.new_attempt();
    let other = worker.new_attempt();
    assert!(!winner.blocked());
    assert!(!other.blocked());
    winner.admit(dense(page as u64)).unwrap();
    winner.admit_probes(page, page).unwrap();
    winner.note_held_page();
    assert!(other.admit(dense(page as u64)).is_err());
    assert_eq!(worker.resume_at(), Some(start + window));
    assert_eq!(other.refused_at(), Some(start + 2 * window));
    assert_eq!(other.held_retry_at(), Some(start + 2 * window));

    // A concurrent direct failure still needs the ordinary release.
    other.keep_ordinary_retry();
    assert_eq!(other.refused_at(), Some(start + window));
    advance(window).await;
    let fresh = worker.new_attempt();
    assert!(!fresh.blocked());
    fresh.admit(dense(0)).unwrap();
    fresh.admit_probes(page, page).unwrap();
    advance(window).await;
    let retry = worker.new_attempt();
    retry.admit(dense(page as u64)).unwrap();
    retry.admit_probes(page, page).unwrap();
}

#[tokio::test(start_paused = true)]
async fn control_history_budget_spaces_middle_pages_across_rotating_held_groups() {
    use tokio::time::{Instant, advance};
    let worker = ControlHistoryBudget::background();
    let page = incremental::WRAPPER_PAGE_IDS;
    let window = ControlHistoryBudget::WINDOW;
    let middle = || HistoryBatch::DensePage {
        prior_rows: page as u64,
        following: 2 * page,
    };
    let first = || HistoryBatch::DensePage {
        prior_rows: 0,
        following: 2 * page,
    };
    // Sixteen independent groups, each with just one acknowledged page.
    for _ in 0..16 {
        let turn = worker.new_attempt();
        turn.admit(first()).unwrap();
        turn.admit_probes(page, page).unwrap();
        turn.note_held_page();
        advance(window).await;
    }
    let start = Instant::now();
    let first_turn = worker.new_attempt();
    first_turn
        .check_batch(middle(), HistoryCheck::Preview { wrote: false })
        .unwrap();
    first_turn.admit(middle()).unwrap();
    first_turn.admit_probes(page, page).unwrap();
    first_turn.note_held_page();
    assert!(
        first_turn
            .check_batch(middle(), HistoryCheck::Preview { wrote: false })
            .is_err()
    );
    assert_eq!(worker.resume_at(), Some(start + window));
    assert_eq!(first_turn.held_retry_at(), Some(start + 2 * window));

    advance(window).await;
    let other = worker.new_attempt();
    assert!(!other.blocked());
    assert!(other.admit(middle()).is_err());
    assert_eq!(other.held_retry_at(), Some(start + 2 * window));
    other.keep_ordinary_retry();
    assert_eq!(other.held_retry_at(), None);
    assert_eq!(other.refused_at(), Some(start + 2 * window));
    assert_eq!(worker.resume_at(), None);
    // Neither another worker nor an unrelated first page, short tail
    // or confirmation should inherit a slow middle page's deadline.
    ControlHistoryBudget::background().admit(middle()).unwrap();
    let fresh = worker.new_attempt();
    fresh
        .admit(HistoryBatch::DensePage {
            prior_rows: page as u64,
            following: page,
        })
        .unwrap();
    fresh.admit(first()).unwrap();
    fresh.admit_probes(2, page).unwrap();
    advance(window).await;
    let ready = worker.new_attempt();
    ready.admit(middle()).unwrap();
    ready.note_held_page();
    advance(window).await;
    assert!(worker.new_attempt().admit(middle()).is_err());
    // A steady fifteen-minute series alternates grants and refusals.
    // Try from another group on every ordinary release.
    let mut grants = 0;
    for _ in 0..30 {
        advance(window).await;
        let attempt = worker.new_attempt();
        if attempt.admit(middle()).is_ok() {
            attempt.admit_probes(page, page).unwrap();
            attempt.note_held_page();
            grants += 1;
        } else {
            assert_eq!(attempt.held_retry_at(), Some(Instant::now() + window));
        }
    }
    assert_eq!(grants, 15);
    worker.note_upload();
    worker.new_attempt().admit(middle()).unwrap();
}

#[tokio::test(start_paused = true)]
async fn control_history_budget_parks_only_held_background_continuations() {
    use tokio::time::{Instant, advance};
    let window = ControlHistoryBudget::WINDOW;
    let page = incremental::WRAPPER_PAGE_IDS;
    let preview = |wrote| HistoryCheck::Preview { wrote };
    for (rows, following, check, previous_upload, held) in [
        (255, page + 1, preview(false), 0, false),
        (256, page, preview(false), 0, false),
        (256, page + 1, preview(false), 0, true),
        (256, page + 1, preview(true), 0, false),
        (256, page + 1, HistoryCheck::Reserve, 0, false),
        (256, page + 1, preview(false), 59, false),
        (256, page + 1, preview(false), 60, true),
    ] {
        let budget = ControlHistoryBudget::background();
        if previous_upload != 0 {
            budget.note_upload();
            advance(std::time::Duration::from_secs(previous_upload)).await;
        }
        let first = budget.new_attempt();
        first.admit(HistoryBatch::Selected(page)).unwrap();
        let shared = Instant::now() + window;
        assert!(
            first
                .check_batch(
                    HistoryBatch::DensePage {
                        prior_rows: rows,
                        following
                    },
                    check
                )
                .is_err()
        );
        assert_eq!(budget.resume_at(), Some(shared));
        assert_eq!(
            first.refused_at(),
            Some(if held { shared + window } else { shared })
        );
        let sibling = budget.new_attempt();
        assert!(sibling.blocked());
        assert_eq!(sibling.refused_at(), Some(shared));
        first.keep_ordinary_retry();
        assert_eq!(first.refused_at(), Some(shared));
        assert!(first.held_retry_at().is_none());
        advance(window).await;
        let next = budget.new_attempt();
        assert!(!next.blocked());
        next.note_upload();
        next.admit(HistoryBatch::Selected(ControlHistoryBudget::LIMIT))
            .unwrap();
    }
    assert_history_budget_continuation(HistoryRetry::HeldBacklog).await;
}

#[tokio::test(start_paused = true)]
async fn control_history_budget_visits_a_long_held_prefix_once() {
    assert_history_budget_continuation(HistoryRetry::LongBackground).await;
}

#[tokio::test(start_paused = true)]
async fn control_history_budget_paces_held_rows_but_keeps_upload_capacity() {
    assert_history_budget_continuation(HistoryRetry::Background).await;
    assert_history_budget_continuation(HistoryRetry::BackgroundUpload).await;
}

#[tokio::test(start_paused = true)]
async fn control_history_budget_resumes_without_reprobing_or_certifying_a_partial_page() {
    assert_history_budget_continuation(HistoryRetry::Control).await;
    assert_history_budget_continuation(HistoryRetry::Profile).await;
    assert_history_budget_continuation(HistoryRetry::AccountHandoff).await;
    assert_history_budget_continuation(HistoryRetry::RelayRotation).await;
}

#[tokio::test(start_paused = true)]
async fn control_history_budget_paces_sustained_held_pages_across_groups() {
    use tokio::time::{Instant, advance};
    let worker = ControlHistoryBudget::background();
    let window = ControlHistoryBudget::WINDOW;
    // Each exchange uses a different cold history of 71 rows. No group
    // alone reaches 128. Two groups together confirm eight full pages.
    for turns in [&[32, 32, 7, 0][..], &[32, 32, 7, 0], &[16, 16, 16, 23, 0]] {
        assert_history_budget_continuation(HistoryRetry::Rotating(worker.new_attempt(), turns))
            .await;
        advance(window).await;
    }

    // The last full page and the terminal seven share a window. An
    // inactive worker recovers its initial pace without a timer.
    let limit = |budget: &ControlHistoryBudget, after| {
        budget.window.lock().unwrap().pace.selection_limit(
            Instant::now() + after,
            &HistoryBatch::DensePage {
                prior_rows: 16,
                following: 32,
            },
        )
    };
    assert_eq!(limit(&worker, window), 16);
    assert_eq!(limit(&worker, 2 * window), 32);
    assert_eq!(limit(&ControlHistoryBudget::background(), window), 32);
    worker.note_upload();
    assert_eq!(limit(&worker, std::time::Duration::ZERO), 64);
    assert_eq!(limit(&worker, window), 32);
}

enum HistoryRetry {
    Rotating(ControlHistoryBudget, &'static [usize]),
    Background,
    LongBackground,
    HeldBacklog,
    BackgroundUpload,
    Reopen,
    ReopenAfterUpload,
    Control,
    Profile,
    AccountHandoff,
    RelayRotation,
}

async fn assert_history_budget_continuation(retry: HistoryRetry) {
    use crate::eventlog::sync::network::NetworkSyncStore;

    // Fill the completed-publication reserve through its normal writer. These
    // opaque fixtures have distinct keys outside the real exchange's scope.
    let reserved = || {
        (0u64..128).map(|slot| {
            let value = slot.to_be_bytes();
            let mut key = value.to_vec();
            key.extend_from_slice(incremental::HISTORY_PUBLICATION_KEY_SUFFIX);
            (key, value)
        })
    };
    let limit = ControlHistoryBudget::LIMIT;
    let total = match retry {
        HistoryRetry::LongBackground => 2 * limit + 3 * incremental::WRAPPER_PAGE_IDS + 7,
        HistoryRetry::HeldBacklog => 4 * limit + 3 * incremental::WRAPPER_PAGE_IDS + 7,
        _ => limit + 7,
    };
    let (directory, mut node, remote, conversation, last) = cold_history(total as u64);
    if matches!(retry, HistoryRetry::ReopenAfterUpload) {
        let cache = node.opaque_receive_cache.lock().unwrap();
        for (key, value) in reserved() {
            assert!(cache.reserve_completed_publication(&key, &value).unwrap());
        }
    }
    let root = tempfile::tempdir().unwrap();
    let mut office = IndexedPostOffice::open_with_lease(
        ProfileStorageLease::acquire(root.path()).unwrap(),
        &root.path().join("relay.log"),
        "pw",
        DeviceIdentity::generate(),
    )
    .unwrap();
    let peer = remote.public();
    if matches!(
        retry,
        HistoryRetry::ReopenAfterUpload | HistoryRetry::BackgroundUpload
    ) {
        // Establish the mailbox incarnation but leave the entire initial
        // budget for real uploads. Acknowledgements must survive reopening.
        let mailbox = RelayMailbox::federated(&node.identity, &peer).unwrap();
        let event = node
            .log
            .lock()
            .unwrap()
            .get(&last.unwrap())
            .unwrap()
            .unwrap();
        office.ingest(mailbox.wrap(&event).unwrap()).unwrap();
    } else {
        // The second office knows the wrappers but has no local completion.
        recorded_scope_exchange(
            &node,
            office.clone(),
            &DeviceIdentity::generate(),
            &peer,
            conversation,
            true,
            None,
            MailboxIntent::HistoryPublication,
        )
        .await;
    }
    let relay = DeviceIdentity::generate();
    let budget = match &retry {
        HistoryRetry::Rotating(worker, _) => worker.clone(),
        HistoryRetry::Background
        | HistoryRetry::LongBackground
        | HistoryRetry::HeldBacklog
        | HistoryRetry::BackgroundUpload => ControlHistoryBudget::background(),
        _ => ControlHistoryBudget::default(),
    };
    let account = ControlHistoryBudget::default();
    let mut checked = HashSet::new();
    let mut metadata_rows = Vec::new();
    let mut read_guards = Vec::new();
    let turns: &[usize] = match &retry {
        HistoryRetry::Rotating(_, turns) => turns,
        HistoryRetry::Background => &[32, 32, 7, 0],
        HistoryRetry::LongBackground => &[32, 32, 32, 32, 16, 16, 23, 0],
        HistoryRetry::HeldBacklog => &[
            32, 32, 32, 32, 16, 16, 16, 16, 16, 16, 16, 16, 16, 16, 23, 0,
        ],
        _ => &[limit, 7, 0],
    };
    for (turn, &expected) in turns.iter().enumerate() {
        use crate::node::channels::ControlReplayTargets;
        let handoff = matches!(retry, HistoryRetry::AccountHandoff) && turn == 1;
        let replay = if handoff {
            // Independent allowance, same exclusive mailbox progress. The
            // second sender must probe only the seven remaining wrappers.
            assert!(budget.resume_at().is_some());
            ControlReplayTargets::account_turn(&account, 0)
        } else {
            ControlReplayTargets::new(&budget, std::slice::from_ref(&peer))
        };
        let mode = if matches!(retry, HistoryRetry::Profile) {
            RoundObservation::Publication(&replay.history, None)
        } else {
            RoundObservation::ControlReplay(&replay)
        };
        let (mut channel, task) = connect_recording_relay(&node, office.clone(), &relay).await;
        use crate::storage::database::observations::READ_GUARDS;
        incremental::HISTORY_METADATA_ROWS.set(0);
        let before = READ_GUARDS.get();
        let result = node
            .opaque_mailbox_round_confirmed_observing(
                &mut channel,
                &peer,
                Some(conversation),
                RelayMailbox::federated(&node.identity, &peer).unwrap(),
                None,
                MailboxIntent::HistoryPublication,
                mode,
            )
            .await;
        metadata_rows.push(incremental::HISTORY_METADATA_ROWS.get());
        read_guards.push(READ_GUARDS.get() - before);
        drop(channel);
        let (_, observed) = task.await.unwrap();
        assert_eq!(observed.len(), expected);
        for (_, outer, held) in observed {
            assert!(
                held && checked.insert(outer),
                "a prior acknowledged row was probed again"
            );
        }
        let interrupted = turn + 2 < turns.len();
        if interrupted {
            assert!(matches!(
                result,
                Err(crate::node::session::SessionError::ResourceUnavailable)
            ));
            let release = budget.resume_at().unwrap();
            let quiet =
                matches!(retry, HistoryRetry::HeldBacklog) && matches!(checked.len(), 256 | 272);
            assert_eq!(
                replay.history.held_retry_at(),
                quiet.then_some(release + ControlHistoryBudget::WINDOW)
            );
            assert_eq!(
                replay.history.refused_at(),
                Some(if quiet {
                    release + ControlHistoryBudget::WINDOW
                } else {
                    release
                })
            );
            if matches!(
                retry,
                HistoryRetry::Reopen | HistoryRetry::ReopenAfterUpload
            ) {
                let proof = node
                    .roster
                    .lock()
                    .unwrap()
                    .historical_announcement(&peer)
                    .unwrap()
                    .clone();
                let secret = node.identity.secret_bytes();
                let account = Account::from_secret_bytes(node.account.secret_bytes());
                drop(node);
                (node, _, _) = super::super::test_support::node_with_files(
                    directory.path(),
                    DeviceIdentity::from_secret_bytes(secret.0, secret.1),
                    account,
                    &proof,
                );
                node.set_bridge_discovery_enabled(true);
                // Check before the next stream can finish this publication.
                // A partial prefix must not displace any completed receipt.
                if matches!(retry, HistoryRetry::ReopenAfterUpload) {
                    let cache = node.opaque_receive_cache.lock().unwrap();
                    for (key, value) in reserved() {
                        assert_eq!(
                            cache.get_checkpoint(&key).unwrap().as_deref(),
                            Some(value.as_slice())
                        );
                    }
                }
            }
            if matches!(retry, HistoryRetry::RelayRotation) {
                // Retire all hot entries, then publish the very same history
                // through another authenticated endpoint. It needs its own
                // checks and cannot consume this relay's partial selection.
                node.displace_history_uploads_for_test();
                let (_, other, _) = recorded_scope_exchange(
                    &node,
                    office.clone(),
                    &DeviceIdentity::generate(),
                    &peer,
                    conversation,
                    true,
                    None,
                    MailboxIntent::HistoryPublication,
                )
                .await;
                assert_eq!(other.len(), total);
                assert!(other.iter().all(|(_, _, held)| *held));
            }
        } else {
            assert!(result.is_ok());
        }
        if let Some(at) = replay.history.held_retry_at() {
            tokio::time::sleep_until(at).await;
        } else if handoff || (interrupted && !matches!(retry, HistoryRetry::AccountHandoff)) {
            tokio::time::advance(ControlHistoryBudget::WINDOW).await;
        }
    }
    assert_eq!(checked.len(), total);
    if matches!(
        retry,
        HistoryRetry::LongBackground | HistoryRetry::HeldBacklog | HistoryRetry::Rotating(..)
    ) {
        eprintln!("long held history metadata {metadata_rows:?}, read guards {read_guards:?}");
        assert_eq!(
            metadata_rows.iter().sum::<usize>(),
            total,
            "a rejected page was selected twice on an unchanged history"
        );
    }
}

#[tokio::test]
async fn cached_history_miss_shares_the_body_read_admission() {
    use crate::node::session::{SessionError, durable_have_response_for_test};
    use crate::storage::database::observations::READ_GUARDS;
    use std::sync::{Arc, OnceLock};

    for size in [128, 62_000] {
        let (_dir, node, remote, conversation, _) = cold_history(0);
        let peer = remote.public();
        let event = Event::new(
            &node.identity,
            conversation,
            1,
            vec![],
            1,
            0,
            EventKind::Message,
            vec![7; size],
        );
        let inner = event.id;
        node.log.lock().unwrap().append_durable(event).unwrap();
        // Learn the wrapper on one office. A different office still needs the body.
        for warm in [false, true] {
            let root = tempfile::tempdir().unwrap();
            let office = IndexedPostOffice::open_with_lease(
                ProfileStorageLease::acquire(root.path()).unwrap(),
                &root.path().join("relay.log"),
                "pw",
                DeviceIdentity::generate(),
            )
            .unwrap();
            let relay = DeviceIdentity::generate();
            for revoke in [true, false] {
                if !warm && revoke {
                    continue;
                }
                let (mut channel, task) =
                    connect_recording_relay(&node, office.clone(), &relay).await;
                let checks = Arc::new(OnceLock::new());
                if warm {
                    let source = node.clone();
                    let recipient = peer.clone();
                    let first_miss = OnceLock::new();
                    let measured = checks.clone();
                    channel.set_test_frame_observer(Arc::new(move |sent, bytes| {
                        let count = || {
                            (
                                source
                                    .sync_store(&recipient)
                                    .lock()
                                    .unwrap()
                                    .qualification_counts()
                                    .1,
                                READ_GUARDS.get(),
                            )
                        };
                        if !sent
                            && matches!(durable_have_response_for_test(bytes), Some((_, _, false)))
                        {
                            first_miss.get_or_init(count);
                            if revoke {
                                source.privacy.generation.fetch_add(1, Ordering::SeqCst);
                            }
                        } else if sent && let Some(&before) = first_miss.get() {
                            measured.get_or_init(|| {
                                let after = count();
                                (after.0 - before.0, after.1 - before.1)
                            });
                        }
                    }));
                }
                let result = node
                    .opaque_mailbox_round_confirmed(
                        &mut channel,
                        &peer,
                        Some(conversation),
                        RelayMailbox::federated(&node.identity, &peer).unwrap(),
                        None,
                        MailboxIntent::HistoryPublication,
                    )
                    .await;
                drop(channel);
                let (_, probes) = task.await.unwrap();
                if revoke {
                    assert!(matches!(
                        result,
                        Err(SessionError::Store(LogError::StaleCursor))
                    ));
                    assert!(checks.get().is_none(), "no frame after a stale miss");
                    assert!(matches!(probes.as_slice(), [(_, _, false)]));
                    continue;
                }
                assert!(result.unwrap().iter().any(|(id, _)| *id == inner));
                if warm {
                    let (views, guards) = *checks.get().expect("miss followed by upload");
                    eprintln!("history repair size={size} views={views} guards={guards}");
                    // One view on entry, one body read, one view after local wrapping.
                    // A segmented repair retains separate admission for each part.
                    let expected = if size == 128 { 2 } else { 3 };
                    assert_eq!(views, expected);
                    assert_eq!(guards, expected + 1);
                    assert_eq!(probes.len(), if size == 128 { 2 } else { 4 });
                    for &[(scope, id, held), confirmation] in probes.as_chunks::<2>().0 {
                        assert!(!held);
                        assert_eq!(confirmation, (scope, id, true));
                    }
                }
            }
        }
    }
}

#[tokio::test]
async fn file_dispatch_segment_probes_recheck_each_reply_before_progress() {
    use crate::eventlog::sync::network::NetworkSyncStore;
    use crate::node::session::{SessionError, durable_have_response_for_test};

    let (_directory, node, remote, conversation, _) = cold_history(0);
    let peer = remote.public();
    let event = Event::new(
        &node.identity,
        conversation,
        1,
        vec![],
        1,
        0,
        EventKind::Message,
        vec![7; 62_000],
    );
    let inner = event.id;
    let mailbox = RelayMailbox::federated(&node.identity, &peer).unwrap();
    let [tail, head] = mailbox.segment_event(&event).unwrap();
    node.log.lock().unwrap().append_durable(event).unwrap();

    // Only the immutable envelope shape is shared across these relays.
    for (intent, held) in [
        (MailboxIntent::FileDispatch, 2),
        (MailboxIntent::FileDispatch, 1),
        (MailboxIntent::FileDispatch, 0),
        (MailboxIntent::HistoryPublication, 1),
        (MailboxIntent::HistoryPublication, 0),
        (MailboxIntent::Duplex, 1),
        (MailboxIntent::Duplex, 0),
    ] {
        let root = tempfile::tempdir().unwrap();
        let mut office = IndexedPostOffice::open_with_lease(
            ProfileStorageLease::acquire(root.path()).unwrap(),
            &root.path().join("relay.log"),
            "pw",
            DeviceIdentity::generate(),
        )
        .unwrap();
        let relay = DeviceIdentity::generate();
        if held == 2 {
            recorded_scope_exchange(
                &node,
                office.clone(),
                &relay,
                &peer,
                conversation,
                true,
                None,
                MailboxIntent::HistoryPublication,
            )
            .await;
        } else if held == 1 {
            office.ingest(tail.clone()).unwrap();
        }

        // Invalidate a positive tail before the head, then exercise the last
        // reply on each path (positive head, missing head or missing tail).
        let attempts = match held {
            2 => vec![Some(tail.id), Some(head.id), None],
            1 => vec![Some(head.id), None],
            _ => vec![Some(tail.id), None],
        };
        for revoke in attempts {
            let (mut channel, task) = connect_recording_relay(&node, office.clone(), &relay).await;
            if let Some(target) = revoke {
                let source = node.clone();
                channel.set_test_frame_observer(std::sync::Arc::new(move |sent, bytes| {
                    if !sent
                        && durable_have_response_for_test(bytes)
                            .is_some_and(|(_, part, _)| part == target)
                    {
                        source.privacy.generation.fetch_add(1, Ordering::SeqCst);
                    }
                }));
            }
            incremental::HISTORY_PROBE_CHECKS.set(0);
            let result = node
                .opaque_mailbox_round_confirmed(
                    &mut channel,
                    &peer,
                    Some(conversation),
                    RelayMailbox::federated(&node.identity, &peer).unwrap(),
                    None,
                    intent,
                )
                .await;
            drop(channel);
            let (_, probes) = task.await.unwrap();
            let first = (mailbox.id(), tail.id, held > 0);
            let second = (mailbox.id(), head.id, held == 2);
            if let Some(part) = revoke {
                assert!(matches!(
                    result,
                    Err(SessionError::Store(LogError::StaleCursor))
                ));
                if part == tail.id {
                    assert_eq!(probes, [first]);
                } else {
                    assert_eq!(probes, [first, second]);
                }
                // A positive reply needs its own view check. For a miss
                // the selected body reader rejects the stale view directly.
                let positive = probes.last().unwrap().2;
                assert_eq!(
                    incremental::HISTORY_PROBE_CHECKS.get(),
                    probes.len() + usize::from(positive)
                );
                assert_eq!(
                    office.durable_have(&mailbox.id(), &tail.id).unwrap(),
                    held > 0
                );
                assert_eq!(
                    office.durable_have(&mailbox.id(), &head.id).unwrap(),
                    held == 2
                );
            } else {
                assert!(result.unwrap().contains(&(inner, head.id)));
                // Query each part once. Only a newly written part needs a
                // second HAVE, the positive acknowledgement of that write.
                let mut expected = Vec::new();
                for (mailbox, part, present) in [first, second] {
                    expected.push((mailbox, part, present));
                    if !present {
                        expected.push((mailbox, part, true));
                    }
                }
                assert_eq!(probes, expected);
                if held == 2 {
                    assert_eq!(incremental::HISTORY_PROBE_CHECKS.get(), 3);
                }
                for part in [tail.id, head.id] {
                    assert!(office.durable_have(&mailbox.id(), &part).unwrap());
                }
            }
        }
    }
}

#[tokio::test]
async fn cold_publication_bounds_tcp_probe_windows_and_repairs_missing_rows() {
    use crate::node::session::{durable_have_query_for_test, durable_have_response_for_test};
    use crate::transport::SecureChannel;
    use tokio::net::{TcpListener, TcpStream};

    let (_directory, node, remote, conversation, _) = cold_history(32);
    let root = tempfile::tempdir().unwrap();
    let office = IndexedPostOffice::open_with_lease(
        ProfileStorageLease::acquire(root.path()).unwrap(),
        &root.path().join("relay.log"),
        "pw",
        DeviceIdentity::generate(),
    )
    .unwrap();
    // A second relay has no local dispatch prefix. The wrapper cache is
    // shared across federated offices, but custody is independent.
    let (_, _, expected) = recorded_scope_exchange(
        &node,
        office.clone(),
        &DeviceIdentity::generate(),
        &remote.public(),
        conversation,
        true,
        None,
        MailboxIntent::HistoryPublication,
    )
    .await;
    assert_eq!(expected.len(), 32);
    let empty_root = tempfile::tempdir().unwrap();
    let empty = IndexedPostOffice::open_with_lease(
        ProfileStorageLease::acquire(empty_root.path()).unwrap(),
        &empty_root.path().join("relay.log"),
        "pw",
        DeviceIdentity::generate(),
    )
    .unwrap();
    // Populate a separate relay with alternating gaps in real envelopes.
    let partial_root = tempfile::tempdir().unwrap();
    let mut partial = IndexedPostOffice::open_with_lease(
        ProfileStorageLease::acquire(partial_root.path()).unwrap(),
        &partial_root.path().join("relay.log"),
        "pw",
        DeviceIdentity::generate(),
    )
    .unwrap();
    let scope = RelayMailbox::federated(&node.identity, &remote.public())
        .unwrap()
        .id();
    let page = office.mailbox_delta_page(&scope, None, 64).unwrap();
    let wrappers: Vec<_> = expected
        .iter()
        .skip(1)
        .step_by(2)
        .map(|&(_, outer)| outer)
        .collect();
    for ids in wrappers.chunks(1) {
        for event in office
            .mailbox_delta_events(&scope, &page.cursor, ids, crate::transport::MAX_PLAINTEXT)
            .unwrap()
        {
            crate::eventlog::sync::network::NetworkSyncStore::ingest(&mut partial, event).unwrap();
        }
    }
    for (store, stored) in [(office, 32), (empty, 0), (partial, 16)] {
        let present = stored == 32;
        assert_eq!(
            store
                .mailbox_delta_page(&scope, None, 64)
                .unwrap()
                .ids
                .len(),
            stored
        );
        let relay = DeviceIdentity::generate();
        let public = relay.public();
        #[derive(Clone, Copy, PartialEq, Eq)]
        enum Fault {
            Duplicate,
            Revoke,
            ChangeSource,
        }
        for fault in [Fault::Duplicate, Fault::Revoke, Fault::ChangeSource]
            .into_iter()
            .filter(|_| present)
        {
            // All three failures must leave even the first rank pending.
            let bad_store = Mutex::new(store.clone());
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let keys = relay.secret_bytes();
            let task = tokio::spawn(async move {
                let relay = DeviceIdentity::from_secret_bytes(keys.0, keys.1);
                let (socket, _) = listener.accept().await.unwrap();
                let mut channel = SecureChannel::accept(socket, &relay).await.unwrap();
                let budget = crate::node::session::RemoteHaveBudget::default();
                let mut authorized = None;
                loop {
                    let bytes = channel.recv().await.unwrap();
                    let first = durable_have_query_for_test(&bytes).is_some();
                    crate::postoffice::mailbox_service::serve(
                        &mut channel,
                        &bad_store,
                        &bytes,
                        &budget,
                        &mut authorized,
                    )
                    .await
                    .unwrap();
                    if first {
                        // Receive the rest of this bounded window before closing
                        // so an unread request cannot cause a TCP reset.
                        for _ in 1..8 {
                            let next = channel.recv().await.unwrap();
                            assert!(durable_have_query_for_test(&next).is_some());
                            if fault == Fault::ChangeSource {
                                crate::postoffice::mailbox_service::serve(
                                    &mut channel,
                                    &bad_store,
                                    &next,
                                    &budget,
                                    &mut authorized,
                                )
                                .await
                                .unwrap();
                            }
                        }
                        if fault != Fault::Duplicate {
                            break;
                        }
                        crate::postoffice::mailbox_service::serve(
                            &mut channel,
                            &bad_store,
                            &bytes,
                            &budget,
                            &mut authorized,
                        )
                        .await
                        .unwrap();
                        break;
                    }
                }
            });
            let mut channel = SecureChannel::connect(
                TcpStream::connect(addr).await.unwrap(),
                &node.identity,
                Some(&public),
            )
            .await
            .unwrap();
            node.guard_channel(&mut channel, node.privacy.generation.load(Ordering::SeqCst));
            let generation = node.privacy.generation.load(Ordering::SeqCst);
            let replies = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let received = replies.clone();
            let source = node.clone();
            channel.set_test_frame_observer(std::sync::Arc::new(move |sent, bytes| {
                if sent || durable_have_response_for_test(bytes).is_none() {
                    return;
                }
                let count = received.fetch_add(1, Ordering::SeqCst) + 1;
                match (fault, count) {
                    (Fault::Revoke, 1) => source.set_post_office_permissions(false, true),
                    (Fault::ChangeSource, 8) => {
                        // Invalidate just the database view after the last reply.
                        let control = Event::new(
                            &source.identity,
                            ConversationId::new([217; 32]),
                            1,
                            vec![],
                            1,
                            0,
                            EventKind::ChannelReplica,
                            vec![0],
                        );
                        source.log.lock().unwrap().append_durable(control).unwrap();
                    }
                    _ => {}
                }
            }));
            incremental::HISTORY_PROBE_CHECKS.set(0);
            let mailbox = RelayMailbox::federated(&node.identity, &remote.public()).unwrap();
            let result = tokio::time::timeout(
                std::time::Duration::from_secs(5),
                node.opaque_mailbox_round_confirmed(
                    &mut channel,
                    &remote.public(),
                    Some(conversation),
                    mailbox,
                    None,
                    MailboxIntent::HistoryPublication,
                ),
            )
            .await;
            drop(channel);
            task.await.unwrap();
            if fault == Fault::ChangeSource {
                assert_eq!(replies.load(Ordering::SeqCst), 8);
                assert_eq!(generation, node.privacy.generation.load(Ordering::SeqCst));
                assert_eq!(incremental::HISTORY_PROBE_CHECKS.get(), 9);
                assert!(
                    matches!(
                        result,
                        Ok(Err(crate::node::session::SessionError::Store(
                            crate::eventlog::LogError::StaleCursor
                        )))
                    ),
                    "stale window: {result:?}"
                );
                continue;
            }
            assert_eq!(
                incremental::HISTORY_PROBE_CHECKS.get(),
                8,
                "no commit check on an aborted window"
            );
            if fault == Fault::Revoke {
                assert_eq!(replies.load(Ordering::SeqCst), 1);
                assert!(!node.relay_send_allowed(&public));
                node.set_post_office_permissions(true, true);
            }
            assert!(matches!(
                result,
                Ok(Err(crate::node::session::SessionError::UnexpectedMessage))
            ));
        }
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let endpoint = IndexedRelayEndpoint::new(store.clone(), None, None);
        let task = tokio::spawn(async move {
            let (socket, _) = listener.accept().await.unwrap();
            socket.set_nodelay(true).unwrap();
            let channel = SecureChannel::accept(socket, &relay).await.unwrap();
            endpoint
                .serve_connection_checked(channel, None)
                .await
                .unwrap();
        });
        let socket = TcpStream::connect(addr).await.unwrap();
        socket.set_nodelay(true).unwrap();
        let mut channel = SecureChannel::connect(socket, &node.identity, Some(&public))
            .await
            .unwrap();
        node.guard_channel(&mut channel, node.privacy.generation.load(Ordering::SeqCst));
        let trace = std::sync::Arc::new(Mutex::new(Vec::new()));
        let observed = trace.clone();
        let queries = std::sync::Arc::new(Mutex::new(Vec::new()));
        let sent_ids = queries.clone();
        channel.set_test_frame_observer(std::sync::Arc::new(move |sent, bytes| {
            if sent && let Some((_, id)) = durable_have_query_for_test(bytes) {
                sent_ids.lock().unwrap().push(id);
            }
            if (sent && durable_have_query_for_test(bytes).is_some())
                || (!sent && durable_have_response_for_test(bytes).is_some())
            {
                observed.lock().unwrap().push(sent);
            }
        }));
        let mailbox = RelayMailbox::federated(&node.identity, &remote.public()).unwrap();
        incremental::HISTORY_PROBE_CHECKS.set(0);
        incremental::PROBE_WINDOW_LOOKUPS.set(0);
        let before = crate::storage::database::observations::READ_GUARDS.get();
        let selected = node
            .opaque_mailbox_round_confirmed(
                &mut channel,
                &remote.public(),
                Some(conversation),
                mailbox,
                None,
                MailboxIntent::HistoryPublication,
            )
            .await
            .unwrap();
        drop(channel);
        task.await.unwrap();
        assert_eq!(selected, expected);
        assert_eq!(
            store
                .mailbox_delta_page(&scope, None, 64)
                .unwrap()
                .ids
                .len(),
            32
        );
        let trace = trace.lock().unwrap();
        let windows = trace
            .split(|sent| !sent)
            .map(|run| run.len())
            .filter(|n| *n > 0)
            .collect::<Vec<_>>();
        let reads = crate::storage::database::observations::READ_GUARDS.get() - before;
        let queries = queries.lock().unwrap();
        eprintln!(
            "stored={stored} probe windows={windows:?} queries={} checks={} guards={reads}",
            queries.len(),
            incremental::HISTORY_PROBE_CHECKS.get()
        );
        for &(_, id) in &expected {
            let n = queries.iter().filter(|&&seen| seen == id).count();
            if stored == 32 {
                assert_eq!(n, 1);
            } else if !wrappers.contains(&id) || stored == 0 {
                assert_eq!(
                    n, 2,
                    "a miss must receive a fresh confirmation after upload"
                );
            } else {
                assert!((1..=2).contains(&n), "one recheck at most after a gap");
            }
        }
        assert!(windows.iter().all(|&n| n <= 8));
        assert_eq!(
            incremental::PROBE_WINDOW_LOOKUPS.get(),
            windows.iter().filter(|&&size| size > 1).count(),
            "known misses cannot form another request window",
        );
        if present {
            assert_eq!(windows.iter().sum::<usize>(), 32);
            assert_eq!(
                incremental::HISTORY_PROBE_CHECKS.get(),
                32 + windows.len(),
                "one fresh check per outgoing request and one per complete reply window",
            );
            assert!(
                windows.len() <= 5,
                "old rows must not each wait a round trip"
            );
        }
    }
}

#[tokio::test]
async fn contact_profile_reuses_paused_history_without_taking_its_cursor() {
    use crate::node::channels::ControlReplayTargets;
    use crate::storage::database::observations::READ_GUARDS;
    let (_directory, node, remote, conversation, _) = cold_history(71);
    let peer = node.routing_peer(&remote.public().user_id()).unwrap();
    node.set_profile_display_name("Publisher").unwrap();
    let prepared = node.prepare_current_profile(&peer).unwrap().unwrap();
    let ids = prepared.contact.unwrap();
    let root = tempfile::tempdir().unwrap();
    let office = IndexedPostOffice::open_with_lease(
        ProfileStorageLease::acquire(root.path()).unwrap(),
        &root.path().join("relay.log"),
        "pw",
        DeviceIdentity::generate(),
    )
    .unwrap();
    let relay = DeviceIdentity::generate();
    let page = incremental::WRAPPER_PAGE_IDS;
    let limit = ControlHistoryBudget::default();
    limit
        .admit(HistoryBatch::Selected(ControlHistoryBudget::LIMIT - page))
        .unwrap();
    let recovery = ControlReplayTargets::account_turn(&limit, 0);
    let mailbox = RelayMailbox::new(&node.identity, &peer.public, &relay.public()).unwrap();
    let (mut channel, task) = connect_recording_relay(&node, office.clone(), &relay).await;
    let partial = node
        .opaque_mailbox_round_confirmed_observing(
            &mut channel,
            &peer.public,
            Some(conversation),
            mailbox,
            None,
            MailboxIntent::HistoryPublication,
            RoundObservation::ControlReplay(&recovery),
        )
        .await;
    drop(channel);
    let (_, prefix) = task.await.unwrap();
    assert!(matches!(
        partial,
        Err(crate::node::session::SessionError::ResourceUnavailable)
    ));
    assert!(recovery.history.refused_at().is_some());
    assert!(!prefix.is_empty());

    let other = DeviceIdentity::generate();
    let (mut channel, task) = connect_recording_relay(&node, office.clone(), &other).await;
    incremental::HISTORY_METADATA_ROWS.set(0);
    let before = READ_GUARDS.get();
    let (selected, observation, proofs) = node
        .observe_history_publication(
            &mut channel,
            &peer.public,
            conversation,
            RoundObservation::Publication(&ControlHistoryBudget::default(), Some(&ids)),
        )
        .await
        .unwrap();
    let rows = incremental::HISTORY_METADATA_ROWS.get();
    let guards = READ_GUARDS.get() - before;
    drop(channel);
    task.await.unwrap();
    assert_eq!(observation, PublicationObservation::SelectedResults);
    assert!(proofs.is_empty());
    assert_eq!(
        selected.iter().map(|&(id, _)| id).collect::<Vec<_>>(),
        ids.ids().collect::<Vec<_>>().repeat(2)
    );
    eprintln!("profile publication rows={rows} guards={guards}");

    let (_, resumed, selected) = recorded_scope_exchange(
        &node,
        office,
        &relay,
        &peer.public,
        conversation,
        false,
        None,
        MailboxIntent::HistoryPublication,
    )
    .await;
    assert_eq!(selected.len(), 71 + ids.len() - page);
    assert!(
        resumed
            .iter()
            .all(|(_, id, _)| prefix.iter().all(|(_, seen, _)| seen != id))
    );
    assert_eq!(rows, 2 * (ids.len() + 1), "only a sample for each mailbox");
}

#[tokio::test]
async fn profile_publication_targets_only_current_records_in_both_long_mailboxes() {
    let (_directory, node, remote, conversation, old) = cold_history(71);
    let peer = node.routing_peer(&remote.public().user_id()).unwrap();
    node.set_profile_display_name("Publisher").unwrap();
    let root = tempfile::tempdir().unwrap();
    let relay = DeviceIdentity::generate();
    let office = IndexedPostOffice::open_with_lease(
        ProfileStorageLease::acquire(root.path()).unwrap(),
        &root.path().join("relay.log"),
        "pw",
        DeviceIdentity::generate(),
    )
    .unwrap();
    let history = ControlHistoryBudget::default();
    let mut previous_status = None;
    for turn in 0..3 {
        if turn > 0 {
            let text = (turn == 1).then(|| crate::node::StatusText {
                emoji: "☕".into(),
                preset: None,
                name: "Coffee".into(),
                message: String::new(),
            });
            node.set_personal_status("Publisher".into(), text).unwrap();
        }
        let prepared = node.prepare_current_profile(&peer).unwrap().unwrap();
        let ids = prepared.contact.unwrap();
        assert_eq!(ids.len(), if turn == 0 { 2 } else { 3 });
        if turn != 0 {
            assert_ne!(ids.status, previous_status);
        }
        previous_status = ids.status;
        let expected: Vec<_> = ids.ids().collect();
        let direct = node.contact_profile_records(&peer, prepared).unwrap();
        assert_eq!(
            direct.iter().map(|record| record.id).collect::<Vec<_>>(),
            expected
        );
        let (mut channel, task) = connect_recording_relay(&node, office.clone(), &relay).await;
        let (selected, observation, proofs) = node
            .observe_history_publication(
                &mut channel,
                &peer.public,
                conversation,
                RoundObservation::Publication(&history.new_attempt(), Some(&ids)),
            )
            .await
            .unwrap();
        drop(channel);
        let (_, probes) = task.await.unwrap();
        assert_eq!(observation, PublicationObservation::SelectedResults);
        assert!(proofs.is_empty());
        assert_eq!(
            selected.iter().map(|(id, _)| *id).collect::<Vec<_>>(),
            expected.repeat(2)
        );
        assert!(
            probes
                .iter()
                .all(|(_, outer, _)| selected.iter().any(|(_, sent)| outer == sent))
        );
        assert!(history.resume_at().is_none());
    }
    // Profile delivery did not acknowledge a single ordinary DM rank.
    for federated in [false, true] {
        let (_, _, selected) = recorded_scope_exchange(
            &node,
            office.clone(),
            &relay,
            &peer.public,
            conversation,
            federated,
            None,
            MailboxIntent::HistoryPublication,
        )
        .await;
        assert!(selected.iter().any(|(id, _)| Some(*id) == old));
    }
}

#[tokio::test]
async fn profile_publication_preserves_older_cursor_without_reporting_false_success() {
    let (_directory, node, remote, conversation, _) = cold_history(19);
    let peer = node.routing_peer(&remote.public().user_id()).unwrap();
    let relay = DeviceIdentity::generate();
    let root = tempfile::tempdir().unwrap();
    let office = IndexedPostOffice::open_with_lease(
        ProfileStorageLease::acquire(root.path()).unwrap(),
        &root.path().join("relay.log"),
        "pw",
        DeviceIdentity::generate(),
    )
    .unwrap();
    let partial = ControlHistoryBudget::default();
    partial
        .admit(HistoryBatch::Selected(ControlHistoryBudget::LIMIT - 16))
        .unwrap();
    let mailbox = || RelayMailbox::federated(&node.identity, &peer.public).unwrap();
    let (mut channel, task) = connect_recording_relay(&node, office.clone(), &relay).await;
    let result = node
        .opaque_mailbox_round_confirmed_observing(
            &mut channel,
            &peer.public,
            Some(conversation),
            mailbox(),
            None,
            MailboxIntent::HistoryPublication,
            RoundObservation::Publication(&partial, None),
        )
        .await;
    drop(channel);
    task.await.unwrap();
    assert!(partial.refused_at().is_some() && result.is_err());
    assert_eq!(
        office
            .mailbox_delta_page(&mailbox().id(), None, 64)
            .unwrap()
            .ids
            .len(),
        16
    );
    node.set_profile_display_name("Publisher").unwrap();
    let ready = node.prepare_current_profile(&peer).unwrap().unwrap();
    let ids = ready.contact.unwrap();
    for attempt in 0..2 {
        let (mut channel, task) = connect_recording_relay(&node, office.clone(), &relay).await;
        let result = node
            .opaque_mailbox_round_confirmed_observing(
                &mut channel,
                &peer.public,
                Some(conversation),
                mailbox(),
                None,
                MailboxIntent::HistoryPublication,
                RoundObservation::Publication(&Default::default(), Some(&ids)),
            )
            .await;
        drop(channel);
        task.await.unwrap();
        match result {
            Ok(round) => {
                assert!(
                    ids.ids()
                        .all(|id| round.selected.iter().any(|(inner, _)| *inner == id))
                );
                return;
            }
            Err(crate::node::session::SessionError::NoProgress) if attempt == 0 => {}
            Err(error) => panic!("unexpected profile publication failure: {error:?}"),
        }
    }
    panic!("the current profile must remain publishable after the older cursor finishes");
}

#[tokio::test]
async fn federated_target_precedes_cold_history_without_advancing_the_prefix() {
    let count = 33;
    let (_directory, node, remote, conversation, previous) = cold_history(count);
    let target = previous.unwrap();
    let relay = DeviceIdentity::generate();
    let root = tempfile::tempdir().unwrap();
    let office = IndexedPostOffice::open_with_lease(
        ProfileStorageLease::acquire(root.path()).unwrap(),
        &root.path().join("relay.log"),
        "pw",
        DeviceIdentity::generate(),
    )
    .unwrap();
    let mailbox = RelayMailbox::federated(&node.identity, &remote.public()).unwrap();
    let (_, probes, selected) = recorded_scope_exchange(
        &node,
        office.clone(),
        &relay,
        &remote.public(),
        conversation,
        true,
        Some(target),
        MailboxIntent::HistoryPublication,
    )
    .await;
    let page = office.mailbox_delta_page(&mailbox.id(), None, 64).unwrap();
    assert!(page.complete);
    assert_eq!(page.ids.len(), count as usize);
    assert_eq!(selected.len(), count as usize);
    let outer = selected
        .iter()
        .find(|(inner, _)| *inner == target)
        .unwrap()
        .1;
    assert_eq!(
        page.ids.iter().position(|id| *id == outer),
        Some(0),
        "the fresh notification must not wait for two old pages"
    );
    assert_eq!(
        selected.last(),
        Some(&(target, outer)),
        "canonical publication still ends at the actual tail"
    );
    assert!(
        probes
            .iter()
            .any(|&(scope, id, held)| scope == mailbox.id() && id == outer && held)
    );
    let (frames, _, _) = recorded_scope_exchange(
        &node,
        office,
        &relay,
        &remote.public(),
        conversation,
        true,
        None,
        MailboxIntent::HistoryPublication,
    )
    .await;
    assert!(frames < 10, "a settled publication replayed old history");
}

#[tokio::test]
async fn cancelled_early_target_keeps_the_first_ordinary_history_row_pending() {
    let (_directory, node, remote, conversation, target) = cold_history(19);
    let relay = DeviceIdentity::generate();
    let root = tempfile::tempdir().unwrap();
    let office = IndexedPostOffice::open_with_lease(
        ProfileStorageLease::acquire(root.path()).unwrap(),
        &root.path().join("relay.log"),
        "pw",
        DeviceIdentity::generate(),
    )
    .unwrap();
    let mailbox = RelayMailbox::federated(&node.identity, &remote.public()).unwrap();
    let mailbox_id = mailbox.id();
    let mut progress = OpaqueMailboxProgress::new_history_publication(
        &relay.public(),
        &remote.public(),
        conversation,
        mailbox,
    );
    let (mut channel, task) = connect_recording_relay(&node, office.clone(), &relay).await;
    assert!(
        !node
            .advance_opaque_mailbox(&mut channel, &mut progress)
            .await
            .unwrap()
    );
    let incremental::Mode::Active(state) = &mut progress.incremental else {
        panic!("expected modern exchange");
    };
    state.priority_target = target;
    for _ in 0..128 {
        assert!(
            !node
                .advance_opaque_mailbox(&mut channel, &mut progress)
                .await
                .unwrap()
        );
        if progress.acknowledged_new_upload() {
            break;
        }
    }
    assert!(progress.acknowledged_new_upload());
    assert!(progress.uploaded.is_empty());
    drop(progress);
    drop(channel);
    task.await.unwrap();
    let first = office.mailbox_delta_page(&mailbox_id, None, 64).unwrap();
    assert_eq!(first.ids.len(), 1);
    let (_, _, selected) = recorded_scope_exchange(
        &node,
        office.clone(),
        &relay,
        &remote.public(),
        conversation,
        true,
        None,
        MailboxIntent::HistoryPublication,
    )
    .await;
    assert!(selected.contains(&(target.unwrap(), first.ids[0])));
    assert_eq!(
        office
            .mailbox_delta_page(&mailbox_id, None, 64)
            .unwrap()
            .ids
            .len(),
        19
    );
}

#[tokio::test]
async fn history_publication_reuses_the_extended_selection_after_relay_eviction() {
    use crate::eventlog::sync::network::NetworkSyncStore;
    let count = 8;
    let (_directory, node, remote, conversation, previous) = cold_history(count);
    let peer = remote.public();
    let mailbox = RelayMailbox::federated(&node.identity, &peer).unwrap();
    let tail = Event::new(
        &node.identity,
        conversation,
        count + 1,
        previous.into_iter().collect(),
        count + 1,
        0,
        EventKind::Message,
        vec![8; 8192],
    );
    for original in [true, false] {
        let root = tempfile::tempdir().unwrap();
        let relay = DeviceIdentity::generate();
        let office = IndexedPostOffice::open_with_lease(
            ProfileStorageLease::acquire(root.path()).unwrap(),
            &root.path().join("relay.log"),
            "pw",
            DeviceIdentity::generate(),
        )
        .unwrap();
        let publish = || {
            recorded_scope_exchange(
                &node,
                office.clone(),
                &relay,
                &peer,
                conversation,
                true,
                None,
                MailboxIntent::HistoryPublication,
            )
        };
        if original {
            assert_eq!(publish().await.2.len(), count as usize);
            node.log
                .lock()
                .unwrap()
                .append_durable(tail.clone())
                .unwrap();
        } else {
            node.displace_history_uploads_for_test();
        }
        incremental::HISTORY_METADATA_ROWS.set(0);
        let (_, probes, selected) = publish().await;
        assert!(selected.iter().any(|(id, _)| *id == tail.id));
        if original {
            assert!(incremental::HISTORY_METADATA_ROWS.get() < count as usize);
            continue;
        }
        // Only the local selection survives. Every wrapper still needs
        // independent confirmation and storage at the new office.
        assert_eq!(selected.len(), count as usize + 1);
        for (_, outer) in &selected {
            assert!(probes.contains(&(mailbox.id(), *outer, false)));
            assert!(office.durable_have(&mailbox.id(), outer).unwrap());
        }
        assert_eq!(
            incremental::HISTORY_METADATA_ROWS.get(),
            selected.len(),
            "only the new office's ID page should be read"
        );
    }
}

#[tokio::test]
async fn append_after_confirmed_history_counts_exact_old_mailbox_probes() {
    let count = 72;
    let (_directory, node, remote, conversation, previous) = cold_history(count);
    let relay_directories: Vec<_> = (0..3).map(|_| tempfile::tempdir().unwrap()).collect();
    let relays: Vec<_> = relay_directories
        .iter()
        .map(|root| {
            let identity = DeviceIdentity::generate();
            let office = IndexedPostOffice::open_with_lease(
                ProfileStorageLease::acquire(root.path()).unwrap(),
                &root.path().join("relay.log"),
                "pw",
                DeviceIdentity::generate(),
            )
            .unwrap();
            (identity, office)
        })
        .collect();

    let mut accepted = Vec::new();
    for (relay, office) in &relays {
        for federated in [false, true] {
            recorded_scope_exchange(
                &node,
                office.clone(),
                relay,
                &remote.public(),
                conversation,
                federated,
                None,
                MailboxIntent::HistoryPublication,
            )
            .await;
            let mailbox = if federated {
                RelayMailbox::federated(&node.identity, &remote.public()).unwrap()
            } else {
                RelayMailbox::new(&node.identity, &remote.public(), &relay.public()).unwrap()
            };
            let mut cursor = None;
            let mut ids = std::collections::HashSet::new();
            loop {
                let page = office
                    .mailbox_delta_page(&mailbox.id(), cursor.as_ref(), 64)
                    .unwrap();
                ids.extend(page.ids);
                if page.complete {
                    break;
                }
                cursor = Some(page.cursor);
            }
            assert_eq!(ids.len(), count as usize);
            accepted.push(ids);
        }
    }
    let event = Event::new(
        &node.identity,
        conversation,
        count + 1,
        previous.into_iter().collect(),
        count + 1,
        0,
        EventKind::Message,
        vec![8; 8192],
    );
    let new_id = event.id;
    node.log.lock().unwrap().append_durable(event).unwrap();
    let mut repeat = Vec::new();
    for (index, (relay, office)) in relays.iter().enumerate() {
        for federated in [false, true] {
            let (frames, probes, selected) = recorded_scope_exchange(
                &node,
                office.clone(),
                relay,
                &remote.public(),
                conversation,
                federated,
                None,
                MailboxIntent::HistoryPublication,
            )
            .await;
            assert!(selected.iter().any(|(inner, _)| *inner == new_id));
            let old = &accepted[2 * index + usize::from(federated)];
            let repeated = probes
                .iter()
                .filter(|(_, outer, held)| *held && old.contains(outer))
                .count();
            assert!(frames < 10, "adding one message used {frames} frames");
            repeat.push(repeated);
        }
    }
    assert_eq!(
        repeat,
        vec![0; 6],
        "adding a single message should not recheck confirmed old wrappers on any of the six unchanged mailboxes"
    );

    // An independent event with an earlier priority replaces canonical ranks.
    // The old watermark must not skip this newly inserted historical row.
    use crate::eventlog::sync::network::NetworkSyncStore;
    let reordered = Event::new(
        &node.identity,
        conversation,
        count + 2,
        vec![],
        0,
        0,
        EventKind::Message,
        vec![3],
    );
    let (relay, office) = &relays[0];
    let mailbox = RelayMailbox::new(&node.identity, &remote.public(), &relay.public()).unwrap();
    let outer = mailbox.wrap(&reordered).unwrap().id;
    node.log.lock().unwrap().append_durable(reordered).unwrap();
    assert!(!office.durable_have(&mailbox.id(), &outer).unwrap());
    recorded_scope_exchange(
        &node,
        office.clone(),
        relay,
        &remote.public(),
        conversation,
        false,
        None,
        MailboxIntent::HistoryPublication,
    )
    .await;
    assert!(office.durable_have(&mailbox.id(), &outer).unwrap());
}

#[tokio::test]
async fn interrupted_publication_keeps_contiguous_dispatch_across_append() {
    check_interrupted_publication(false).await;
}

#[tokio::test]
async fn interrupted_publication_preserves_ranks_when_append_precedes_resume() {
    check_interrupted_publication(true).await;
}

async fn check_interrupted_publication(append_while_interrupted: bool) {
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
    let (node, _, _) = super::super::test_support::node_with_files(
        directory.path(),
        DeviceIdentity::generate(),
        Account::generate(),
        &proof,
    );
    let relay = DeviceIdentity::generate();
    let office = IndexedPostOffice::open_with_lease(
        ProfileStorageLease::acquire(relay_directory.path()).unwrap(),
        &relay_directory.path().join("relay.log"),
        "pw",
        DeviceIdentity::generate(),
    )
    .unwrap();
    let conversation =
        super::super::conversation::dm_conversation_id(&node.identity.public(), &peer);
    let mut previous = None;
    let mut append = |seq| {
        let event = Event::new(
            &node.identity,
            conversation,
            seq,
            previous.into_iter().collect(),
            seq,
            0,
            EventKind::Message,
            vec![9; 128],
        );
        previous = Some(event.id);
        node.log.lock().unwrap().append_durable(event).unwrap();
        previous.unwrap()
    };
    let publish = || {
        recorded_scope_exchange(
            &node,
            office.clone(),
            &relay,
            &peer,
            conversation,
            false,
            None,
            MailboxIntent::HistoryPublication,
        )
    };
    // Establish a nonempty authenticated mailbox before splitting the next page.
    let first = append(1);
    assert!(publish().await.2.iter().any(|pair| pair.0 == first));
    for seq in 2..=37 {
        append(seq);
    }
    let mailbox = RelayMailbox::new(&node.identity, &peer, &relay.public()).unwrap();
    let mailbox_id = mailbox.id();
    let mut progress = OpaqueMailboxProgress::new_history_publication(
        &relay.public(),
        &peer,
        conversation,
        mailbox,
    );
    let (mut channel, task) = connect_recording_relay(&node, office.clone(), &relay).await;
    for _ in 0..128 {
        assert!(
            !node
                .advance_opaque_mailbox(&mut channel, &mut progress)
                .await
                .unwrap()
        );
        if progress.uploaded.len() == 19 {
            break;
        }
    }
    assert_eq!(progress.uploaded.len(), 19);
    drop(progress);
    drop(channel);
    task.await.unwrap();
    let acknowledged = office
        .mailbox_delta_page(&mailbox_id, None, 64)
        .unwrap()
        .ids;
    assert_eq!(acknowledged.len(), 20);
    let added = append_while_interrupted.then(|| append(38));
    let (_, probes, _) = publish().await;
    assert!(probes.iter().all(|(_, id, _)| !acknowledged.contains(id)));
    if let Some(added) = added {
        // Completing the old finite cut cannot settle the concurrent append.
        assert_eq!(
            office
                .mailbox_delta_page(&mailbox_id, None, 64)
                .unwrap()
                .ids
                .len(),
            37
        );
        let (_, probes, selected) = publish().await;
        assert!(selected.iter().any(|pair| pair.0 == added));
        assert!(probes.iter().all(|(_, id, _)| !acknowledged.contains(id)));
    }
    let old = office
        .mailbox_delta_page(&mailbox_id, None, 64)
        .unwrap()
        .ids;
    assert_eq!(old.len(), if append_while_interrupted { 38 } else { 37 });
    // Only the signed completion survives. The wrapper cache can still find
    // old IDs, making accidental per-event HAVE requests visible on the wire.
    node.opaque_upload_cache.lock().unwrap().clear();
    let new_id = append(old.len() as u64 + 1);
    let (_, probes, selected) = publish().await;
    assert!(selected.iter().any(|pair| pair.0 == new_id));
    assert_eq!(
        office
            .mailbox_delta_page(&mailbox_id, None, 64)
            .unwrap()
            .ids
            .len(),
        old.len() + 1
    );
    assert_eq!(
        probes
            .iter()
            .filter(|(_, outer, _)| old.contains(outer))
            .count(),
        0
    );
}

#[tokio::test]
async fn sparse_history_publication_reuses_only_acknowledged_selections() {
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
    let (node, _, _) = super::super::test_support::node_with_files(
        directory.path(),
        DeviceIdentity::generate(),
        Account::generate(),
        &proof,
    );
    let relay = DeviceIdentity::generate();
    let office = IndexedPostOffice::open_with_lease(
        ProfileStorageLease::acquire(relay_directory.path()).unwrap(),
        &relay_directory.path().join("relay.log"),
        "pw",
        DeviceIdentity::generate(),
    )
    .unwrap();
    let conversation =
        super::super::conversation::dm_conversation_id(&node.identity.public(), &peer);
    node.configure_privacy(
        directory.path(),
        "pw",
        &node.signed_announce("Local", 47474),
        std::sync::Arc::new(crate::discovery::DiscoveryVisibility::new(true)),
    )
    .unwrap();
    let relay_account = Account::generate();
    let relay_proof = crate::discovery::Announce::new_post_office_with_account(
        &relay,
        &relay_account,
        "Relay",
        47476,
    );
    node.roster
        .lock()
        .unwrap()
        .update(&relay_proof, "127.0.0.1".parse().unwrap(), &node.user_id());
    node.cached_peer_snapshot_async().await.unwrap();
    node.set_allowed(&relay_account.account_id(), true)
        .await
        .unwrap();
    node.set_allowed(&proof.account_id().unwrap(), true)
        .await
        .unwrap();
    node.set_invisible(true).await.unwrap();
    assert!(node.relay_send_allowed(&relay.public()));
    // The first rank has an unrelated author. It is excluded until privacy changes.
    let excluded = Event::new(
        &DeviceIdentity::generate(),
        conversation,
        1,
        vec![],
        1,
        0,
        EventKind::Message,
        vec![7; 32],
    );
    let excluded_id = excluded.id;
    node.log.lock().unwrap().append_durable(excluded).unwrap();
    let mut previous = None;
    let mut append = |seq| {
        let event = Event::new(
            &node.identity,
            conversation,
            seq,
            previous.into_iter().collect(),
            seq,
            0,
            EventKind::Message,
            vec![9; 128],
        );
        previous = Some(event.id);
        node.log.lock().unwrap().append_durable(event).unwrap();
        previous.unwrap()
    };
    let publish = || {
        recorded_scope_exchange(
            &node,
            office.clone(),
            &relay,
            &peer,
            conversation,
            false,
            None,
            MailboxIntent::HistoryPublication,
        )
    };
    for seq in 2..=49 {
        append(seq);
    }
    let (_, _, first) = publish().await;
    assert_eq!(first.len(), 48);
    let mailbox = RelayMailbox::new(&node.identity, &peer, &relay.public())
        .unwrap()
        .id();
    let old = office.mailbox_delta_page(&mailbox, None, 64).unwrap().ids;
    assert_eq!(old.len(), 48);
    node.opaque_upload_cache.lock().unwrap().clear();
    // An unrelated deletion invalidates authority, but leaves this order intact.
    let unrelated = ConversationId::new([0xe6; 32]);
    {
        let mut log = node.log.lock().unwrap();
        log.append_durable(Event::new(
            &node.identity,
            unrelated,
            1,
            vec![],
            1,
            0,
            EventKind::Message,
            vec![3; 32],
        ))
        .unwrap();
        log.drop_conversation(&unrelated).unwrap();
    }
    let added = append(50);
    // Interrupt the first requalification after negotiation and checkpoint
    // load, before this stream can inspect the current remote binding.
    let mut interrupted = OpaqueMailboxProgress::new_history_publication(
        &relay.public(),
        &peer,
        conversation,
        RelayMailbox::new(&node.identity, &peer, &relay.public()).unwrap(),
    );
    let (mut channel, task) = connect_recording_relay(&node, office.clone(), &relay).await;
    assert!(
        !node
            .advance_opaque_mailbox(&mut channel, &mut interrupted)
            .await
            .unwrap()
    );
    drop(interrupted);
    drop(channel);
    let (_, interrupted_probes) = task.await.unwrap();
    assert!(interrupted_probes.is_empty());
    let (_, probes, selected) = publish().await;
    assert!(selected.iter().any(|pair| pair.0 == added));
    assert_eq!(
        office
            .mailbox_delta_page(&mailbox, None, 64)
            .unwrap()
            .ids
            .len(),
        49
    );
    assert_eq!(
        probes
            .iter()
            .filter(|(_, outer, _)| old.contains(outer))
            .count(),
        0,
        "an excluded rank must not force repeated HAVE for previously dispatched pages"
    );
    // An ordinary append still reuses the renewed signed proof.
    node.opaque_upload_cache.lock().unwrap().clear();
    let next = append(51);
    let (_, probes, selected) = publish().await;
    assert!(selected.iter().any(|pair| pair.0 == next));
    assert!(!probes.iter().any(|(_, outer, _)| old.contains(outer)));
    let (_, confirmed, _) = recorded_scope_exchange(
        &node,
        office.clone(),
        &relay,
        &peer,
        conversation,
        false,
        Some(first[0].0),
        MailboxIntent::HistoryPublication,
    )
    .await;
    assert!(confirmed.iter().any(|(_, id, _)| *id == first[0].1));

    // The excluded first rank keeps the publication sparse. Split a second
    // page on an established mailbox so the new stream sees the same binding.
    let batch: Vec<_> = (52..=75).map(&mut append).collect();
    let mut progress = OpaqueMailboxProgress::new_history_publication(
        &relay.public(),
        &peer,
        conversation,
        RelayMailbox::new(&node.identity, &peer, &relay.public()).unwrap(),
    );
    let (mut channel, task) = connect_recording_relay(&node, office.clone(), &relay).await;
    for _ in 0..128 {
        assert!(
            !node
                .advance_opaque_mailbox(&mut channel, &mut progress)
                .await
                .unwrap()
        );
        if progress.uploaded.len() == 19 {
            break;
        }
    }
    let accepted = std::mem::take(&mut progress.uploaded);
    assert!(
        accepted
            .iter()
            .map(|pair| pair.0)
            .eq(batch[..19].iter().copied())
    );
    drop(progress);
    drop(channel);
    task.await.unwrap();
    let (_, probes, resumed) = publish().await;
    assert!(
        resumed
            .iter()
            .map(|pair| pair.0)
            .eq(batch[19..].iter().copied())
    );
    assert!(
        !probes
            .iter()
            .any(|(_, outer, _)| accepted.iter().any(|pair| pair.1 == *outer))
    );

    // Only the signed checkpoint survives. It must cover both streams and
    // the older selection while leaving the excluded rank available below.
    node.opaque_upload_cache.lock().unwrap().clear();
    let added = append(76);
    let (_, probes, selected) = publish().await;
    assert_eq!(selected.len(), 1);
    assert_eq!(selected[0].0, added);
    assert!(!probes.iter().any(|(_, outer, _)| {
        old.contains(outer) || accepted.iter().chain(&resumed).any(|pair| pair.1 == *outer)
    }));
    node.set_invisible(false).await.unwrap();
    node.opaque_upload_cache.lock().unwrap().clear();
    let (_, _, revealed) = publish().await;
    assert!(revealed.iter().any(|pair| pair.0 == excluded_id));
}
