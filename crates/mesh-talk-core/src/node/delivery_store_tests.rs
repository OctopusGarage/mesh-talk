use super::*;

#[test]
fn incoming_file_wal_reserves_completion_and_erase_exactly_once_at_tight_cap() {
    let dir = tempfile::tempdir().unwrap();
    let source = DeviceIdentity::generate();
    let owner = DeviceIdentity::generate();
    let account = crate::identity::account::Account::generate();
    let conversation =
        super::super::conversation::dm_conversation_id(&source.public(), &owner.public());
    let manifest = crate::file::FileManifest {
        name: "empty.txt".into(),
        size: 0,
        mime: "text/plain".into(),
        checksum: crate::file::file_checksum(&[]),
        file_key: [3; 32],
        file_conv: ConversationId::new([73; 32]),
        chunk_count: 1,
    };
    let original = Event::new(
        &source,
        conversation,
        1,
        vec![],
        1,
        1,
        EventKind::FileManifest,
        crate::dm::seal(&source, &owner.public().x25519_pub, &manifest.encode()).unwrap(),
    );
    let card = FileCard {
        id: original.id,
        conversation,
        wall_clock: 1,
        file_conversation: manifest.file_conv,
        final_chunk: None,
        chunk_count: 1,
        transfer_mode: crate::file::TransferMode::Encrypted,
        destinations: vec![],
        completion_binding: Some(FileCompletionBinding {
            source: source.public(),
            certificate: Some(account.certify(&source.public().ed25519_pub)),
            owner_account: account.account_id(),
        }),
    };
    let limits = DeliveryLimits {
        outbox_bytes: HEADER_BYTES
            + bincode::serialized_size(&OutboxRecord::FileCard(card.clone())).unwrap()
            + FRAME_OVERHEAD
            + 200,
        ..DeliveryLimits::default()
    };
    let mut store = DeliveryStore::open_with_limits(dir.path(), "pw", limits).unwrap();
    store
        .begin(DeliveryTransaction::IncomingManifest {
            sender: source.public(),
            original: Box::new(original.clone()),
            received: Box::new(ReceivedEntry {
                event_id: original.id,
                conversation,
                from: source.user_id(),
                wall_clock: 1,
                plaintext: manifest.encode(),
            }),
            receipt: None,
            file: card.clone(),
        })
        .unwrap();
    drop(store);
    let mut store = DeliveryStore::open_with_limits(dir.path(), "pw", limits).unwrap();
    let mut log = PersistentEventLog::open(&dir.path().join("events"), "pw").unwrap();
    let mut ratchet =
        DmRatchet::new(RatchetSessions::open(&dir.path().join("sessions"), "pw").unwrap());
    let mut sent = SentLog::open(&dir.path().join("sent"), "pw").unwrap();
    let mut received = ReceivedLog::open(&dir.path().join("received"), "pw").unwrap();
    let mut files = ReceivedLog::open(&dir.path().join("files"), "pw").unwrap();
    store
        .recover_next_with_files(
            &mut ratchet,
            &mut log,
            &mut sent,
            &mut received,
            Some(&mut files),
        )
        .unwrap();
    let final_chunk = EventId::new([74; 32]);
    store.complete_file(card.id, final_chunk).unwrap();
    drop(store);
    let mut store = DeliveryStore::open_with_limits(dir.path(), "pw", limits).unwrap();
    assert_eq!(
        store.completed_files(manifest.file_conv, final_chunk).len(),
        1
    );
    store.erase_file(conversation, card.id).unwrap();
    assert!(
        store
            .completed_files(manifest.file_conv, final_chunk)
            .is_empty()
    );
}

#[test]
fn verified_file_completion_spends_reserved_bytes_after_reopen_and_erases_its_index() {
    let dir = tempfile::tempdir().unwrap();
    let source = DeviceIdentity::generate();
    let account = crate::identity::account::Account::generate();
    let card = FileCard {
        id: EventId::new([71; 32]),
        conversation: ConversationId::new([72; 32]),
        wall_clock: 1,
        file_conversation: ConversationId::new([73; 32]),
        final_chunk: None,
        chunk_count: 1,
        transfer_mode: crate::file::TransferMode::Encrypted,
        destinations: vec![],
        completion_binding: Some(FileCompletionBinding {
            source: source.public(),
            certificate: Some(account.certify(&source.public().ed25519_pub)),
            owner_account: account.account_id(),
        }),
    };
    let final_chunk = EventId::new([74; 32]);
    let limits = DeliveryLimits {
        outbox_bytes: HEADER_BYTES
            + bincode::serialized_size(&OutboxRecord::FileCard(card.clone())).unwrap()
            + FRAME_OVERHEAD
            + 200,
        ..DeliveryLimits::default()
    };
    let mut store = DeliveryStore::open_with_limits(dir.path(), "pw", limits).unwrap();
    store
        .install_record(OutboxRecord::FileCard(card.clone()))
        .unwrap();
    drop(store);
    let mut store = DeliveryStore::open_with_limits(dir.path(), "pw", limits).unwrap();
    store.complete_file(card.id, final_chunk).unwrap();
    assert!(
        store
            .complete_file(card.id, EventId::new([75; 32]))
            .is_err()
    );
    drop(store);
    let mut store = DeliveryStore::open_with_limits(dir.path(), "pw", limits).unwrap();
    assert_eq!(
        store
            .completed_files(card.file_conversation, final_chunk)
            .len(),
        1
    );
    assert!(
        store
            .completed_files(card.file_conversation, EventId::new([75; 32]))
            .is_empty()
    );
    store.erase_file(card.conversation, card.id).unwrap();
    drop(store);
    let store = DeliveryStore::open_with_limits(dir.path(), "pw", limits).unwrap();
    assert!(
        store
            .completed_files(card.file_conversation, final_chunk)
            .is_empty()
    );
    assert!(store.manifest_event_erased(card.id));
}

#[test]
fn completion_compaction_keeps_live_aliases_and_erased_alias_stays_suppressed() {
    let dir = tempfile::tempdir().unwrap();
    let source = DeviceIdentity::generate();
    let account = crate::identity::account::Account::generate();
    let mut card = FileCard {
        id: EventId::new([71; 32]),
        conversation: ConversationId::new([72; 32]),
        wall_clock: 1,
        file_conversation: ConversationId::new([73; 32]),
        final_chunk: None,
        chunk_count: 1,
        transfer_mode: crate::file::TransferMode::Encrypted,
        destinations: vec![],
        completion_binding: Some(FileCompletionBinding {
            source: source.public(),
            certificate: Some(account.certify(&source.public().ed25519_pub)),
            owner_account: account.account_id(),
        }),
    };
    let bytes =
        bincode::serialized_size(&OutboxRecord::FileCard(card.clone())).unwrap() + FRAME_OVERHEAD;
    let limits = DeliveryLimits {
        outbox_bytes: HEADER_BYTES + bytes * 2 + 500,
        ..DeliveryLimits::default()
    };
    let first = card.id;
    let final_chunk = EventId::new([74; 32]);
    let mut store = DeliveryStore::open_with_limits(dir.path(), "pw", limits).unwrap();
    store
        .install_record(OutboxRecord::FileCard(card.clone()))
        .unwrap();
    store.complete_file(first, final_chunk).unwrap();
    card.id = EventId::new([75; 32]);
    let second = card.id;
    store
        .install_record(OutboxRecord::FileCard(card.clone()))
        .unwrap();
    store.complete_file(second, final_chunk).unwrap();
    store.erase_file(card.conversation, first).unwrap();
    card.id = EventId::new([76; 32]);
    let third = card.id;
    store
        .install_record(OutboxRecord::FileCard(card.clone()))
        .unwrap();
    assert!(
        store.outbox_records < 6,
        "new live alias requires snapshot compaction at this byte cap"
    );
    store.complete_file(third, final_chunk).unwrap();
    drop(store);
    let mut store = DeliveryStore::open_with_limits(dir.path(), "pw", limits).unwrap();
    assert!(store.manifest_event_erased(first));
    assert_eq!(
        store
            .completed_files(card.file_conversation, final_chunk)
            .len(),
        2
    );
    store.erase_file(card.conversation, second).unwrap();
    drop(store);
    let store = DeliveryStore::open_with_limits(dir.path(), "pw", limits).unwrap();
    assert_eq!(
        store
            .completed_files(card.file_conversation, final_chunk)
            .len(),
        1
    );
    assert_eq!(
        store.completed_files(card.file_conversation, final_chunk)[0].id,
        third
    );
}

#[test]
fn completion_binding_rejects_certificate_for_other_source_before_acceptance() {
    let dir = tempfile::tempdir().unwrap();
    let source = DeviceIdentity::generate();
    let other = DeviceIdentity::generate();
    let account = crate::identity::account::Account::generate();
    let card = FileCard {
        id: EventId::new([71; 32]),
        conversation: ConversationId::new([72; 32]),
        wall_clock: 1,
        file_conversation: ConversationId::new([73; 32]),
        final_chunk: None,
        chunk_count: 1,
        transfer_mode: crate::file::TransferMode::Encrypted,
        destinations: vec![],
        completion_binding: Some(FileCompletionBinding {
            source: source.public(),
            certificate: Some(account.certify(&other.public().ed25519_pub)),
            owner_account: account.account_id(),
        }),
    };
    let mut store =
        DeliveryStore::open_with_limits(dir.path(), "pw", DeliveryLimits::default()).unwrap();
    assert!(
        store
            .install_record(OutboxRecord::FileCard(card.clone()))
            .is_err()
    );
    assert!(store.file_card(card.id).is_none());
}

#[test]
fn accepted_file_erasure_uses_reserved_bytes_at_tight_cap_after_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let card = FileCard {
        id: EventId::new([81; 32]),
        conversation: ConversationId::new([82; 32]),
        wall_clock: 1,
        file_conversation: ConversationId::new([83; 32]),
        final_chunk: None,
        chunk_count: 1,
        transfer_mode: crate::file::TransferMode::Encrypted,
        destinations: Vec::new(),
        completion_binding: None,
    };
    let bytes = HEADER_BYTES
        + bincode::serialized_size(&OutboxRecord::FileCard(card.clone())).unwrap()
        + FRAME_OVERHEAD
        + 100;
    let limits = DeliveryLimits {
        outbox_bytes: bytes,
        ..DeliveryLimits::default()
    };
    let mut store = DeliveryStore::open_with_limits(dir.path(), "pw", limits).unwrap();
    store
        .install_record(OutboxRecord::FileCard(card.clone()))
        .unwrap();
    drop(store);
    let mut store = DeliveryStore::open_with_limits(dir.path(), "pw", limits).unwrap();
    assert!(store.erase_file(card.conversation, card.id).unwrap());
    drop(store);
    let store = DeliveryStore::open_with_limits(dir.path(), "pw", limits).unwrap();
    assert!(store.file_erased(card.conversation, card.id));
    assert!(store.file_card(card.id).is_none());
}

#[test]
fn file_retirement_spends_only_its_reserved_slot_and_keeps_erasure_reserve() {
    let dir = tempfile::tempdir().unwrap();
    let original = EventId::new([85; 32]);
    let card = FileCard {
        id: EventId::new([81; 32]),
        conversation: ConversationId::new([82; 32]),
        wall_clock: 1,
        file_conversation: ConversationId::new([83; 32]),
        final_chunk: Some(EventId::new([84; 32])),
        chunk_count: 1,
        transfer_mode: crate::file::TransferMode::Encrypted,
        destinations: vec![FileDestination {
            active: true,
            binding: DeliveryReference {
                device: DeviceIdentity::generate().public(),
                account: None,
                event_id: original,
                receipt_eligible: true,
            },
        }],
        completion_binding: None,
    };
    let bytes = HEADER_BYTES
        + bincode::serialized_size(&OutboxRecord::FileCard(card.clone())).unwrap()
        + FRAME_OVERHEAD
        + 200;
    let limits = DeliveryLimits {
        outbox_bytes: bytes,
        ..DeliveryLimits::default()
    };
    let mut store = DeliveryStore::open_with_limits(dir.path(), "pw", limits).unwrap();
    store
        .install_record(OutboxRecord::FileCard(card.clone()))
        .unwrap();
    store.retire_file_destination(card.id, original).unwrap();
    assert!(store.next_file_destination(None).is_none());
    assert_eq!(store.file_card(card.id).unwrap().destinations.len(), 1);
    assert!(store.erase_file(card.conversation, card.id).unwrap());
    drop(store);
    let store = DeliveryStore::open_with_limits(dir.path(), "pw", limits).unwrap();
    assert!(store.file_erased(card.conversation, card.id));
}

#[test]
fn tight_receipt_capacity_reserves_full_binding_and_indexed_cancel_before_acceptance() {
    let dir = tempfile::tempdir().unwrap();
    let tx = incoming(dir.path());
    let receipt = match &tx {
        DeliveryTransaction::Incoming {
            receipt: Some(r), ..
        } => r.as_ref().clone(),
        _ => unreachable!(),
    };
    let metadata = bincode::serialized_size(&OutboxRecord::Receipt(Box::new(receipt.clone())))
        .unwrap()
        + FRAME_OVERHEAD;
    let finished = bincode::serialized_size(&OutboxRecord::FinishedReceipt(
        CompletedReceipt::from(&receipt),
    ))
    .unwrap()
        + FRAME_OVERHEAD;
    let cancel = bincode::serialized_size(&OutboxRecord::Cancel(
        receipt.conversation,
        receipt.logical_id,
    ))
    .unwrap()
        + FRAME_OVERHEAD;
    let old_bound = HEADER_BYTES + metadata + finished + cancel;
    let mut tight = DeliveryStore::open_with_limits(
        dir.path(),
        "pw",
        DeliveryLimits {
            outbox_bytes: old_bound,
            ..DeliveryLimits::default()
        },
    )
    .unwrap();
    assert!(
        tight
            .begin(bincode::deserialize(&bincode::serialize(&tx).unwrap()).unwrap())
            .is_err(),
        "full destination identity must be reserved before acceptance"
    );
    assert!(tight.pending_transactions().is_empty());
    drop(tight);
    let limits = DeliveryLimits {
        outbox_bytes: old_bound + 64,
        ..DeliveryLimits::default()
    };
    let mut store = DeliveryStore::open_with_limits(dir.path(), "pw", limits).unwrap();
    store.begin(tx).unwrap();
    let mut log = PersistentEventLog::open(&dir.path().join("events"), "pw").unwrap();
    let mut ratchet =
        DmRatchet::new(RatchetSessions::open(&dir.path().join("sessions"), "pw").unwrap());
    let mut sent = SentLog::open(&dir.path().join("sent"), "pw").unwrap();
    let mut received = ReceivedLog::open(&dir.path().join("received"), "pw").unwrap();
    store
        .recover_next(&mut ratchet, &mut log, &mut sent, &mut received)
        .unwrap();
    store
        .finish_receipt(receipt.conversation, receipt.original_event_id)
        .unwrap();
    drop(store);
    let mut store = DeliveryStore::open_with_limits(dir.path(), "pw", limits).unwrap();
    store
        .cancel(receipt.conversation, receipt.logical_id)
        .unwrap();
    assert!(store.outbox_path.metadata().unwrap().len() <= old_bound + 64);
    assert!(store.receipt_scopes.is_empty() && store.completed_receipt_devices.is_empty());
}

#[test]
fn receipt_scope_cancellation_handles_queued_completed_raw_and_reused_logical_ids_after_restart() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = DeliveryStore::open(dir.path(), "pw").unwrap();
    let base = match incoming(dir.path()) {
        DeliveryTransaction::Incoming {
            receipt: Some(r), ..
        } => *r,
        _ => unreachable!(),
    };
    let signer = DeviceIdentity::from_secret_bytes([3; 32], [4; 32]);
    let logical = EventId::new([71; 32]);
    let left = ConversationId::new([61; 32]);
    let right = ConversationId::new([62; 32]);
    let mut rows = Vec::new();
    for number in 0..192u64 {
        let mut row = base.clone();
        let mut original = [0; 32];
        original[..8].copy_from_slice(&number.to_le_bytes());
        row.original_event_id = EventId::new(original);
        row.conversation = if number < 128 { left } else { right };
        row.logical_id = if number % 3 == 0 {
            row.original_event_id
        } else {
            logical
        };
        row.destination.event = Event::new(
            &signer,
            base.destination.event.conversation_id,
            number + 1,
            vec![],
            number + 1,
            101,
            EventKind::Message,
            number.to_le_bytes().to_vec(),
        );
        store
            .install_record(OutboxRecord::Receipt(Box::new(row.clone())))
            .unwrap();
        if number % 2 == 0 {
            store
                .finish_receipt(row.conversation, row.original_event_id)
                .unwrap();
        }
        rows.push(row);
    }
    drop(store);
    let mut store = DeliveryStore::open(dir.path(), "pw").unwrap();
    store.cancel(left, logical).unwrap();
    for row in &rows {
        let erased = row.conversation == left && row.logical_id == logical;
        assert_eq!(
            store.has_receipt_for(row.conversation, row.original_event_id),
            !erased
        );
    }
    for row in &rows {
        store
            .cancel(row.conversation, row.original_event_id)
            .unwrap();
    }
    assert!(
        store.receipts.is_empty()
            && store.completed_receipts.is_empty()
            && store.completed_receipt_devices.is_empty()
    );
    assert!(store.receipt_events.is_empty() && store.receipt_scopes.is_empty());
    drop(store);
    let store = DeliveryStore::open(dir.path(), "pw").unwrap();
    assert!(store.cancellation_rows().is_empty() && store.control_ids().is_empty());
    assert!(store.receipt_events.is_empty() && store.receipt_scopes.is_empty());
}

#[test]
fn unchanged_outbox_owner_skips_rewalk_and_rechecks_foreign_rows_and_journal() {
    let dir = tempfile::tempdir().unwrap();
    let own = DeviceIdentity::from_secret_bytes([1; 32], [2; 32]).public();
    let other = DeviceIdentity::from_secret_bytes([3; 32], [4; 32]).public();
    let account = "a".repeat(32);
    let mut store = DeliveryStore::open(dir.path(), "pw").unwrap();
    for id in [7, 8, 9] {
        store
            .install_record(metadata_for(&outgoing(dir.path(), id)).unwrap())
            .unwrap();
        store.validate_owner(&own, &account).unwrap();
    }
    for _ in 0..8 {
        store.validate_owner(&own, &account).unwrap();
    }
    assert_eq!(store.outbox_owner_scans, 1);
    assert!(store.validate_owner(&other, &account).is_err());
    assert!(store.validate_owner(&own, &"b".repeat(32)).is_err());
    drop(store);
    let mut store = DeliveryStore::open(dir.path(), "pw").unwrap();
    store.validate_owner(&own, &account).unwrap();
    assert_eq!(store.outbox_owner_scans, 1);
    let foreign = incoming(dir.path());
    let DeliveryTransaction::Incoming {
        receipt: Some(receipt),
        ..
    } = &foreign
    else {
        unreachable!()
    };
    store
        .install_record(OutboxRecord::Receipt(receipt.clone()))
        .unwrap();
    assert!(store.validate_owner(&own, &account).is_err());
    assert_eq!(store.outbox_owner_scans, 2);
    store
        .finish_receipt(receipt.conversation, receipt.original_event_id)
        .unwrap();
    store.validate_owner(&own, &account).unwrap();
    store.begin(foreign).unwrap();
    assert!(store.validate_owner(&own, &account).is_err());
    assert_eq!(store.outbox_owner_scans, 3);
}

#[test]
fn account_dm_mailbox_retry_rebuilds_pending_backs_off_and_retires() {
    let dir = tempfile::tempdir().unwrap();
    let tx = outgoing_at(dir.path(), 7, None, super::super::node::now_millis());
    let DeliveryTransaction::Outgoing { message, .. } = &tx else {
        unreachable!()
    };
    let id = message.logical_id;
    let original = message.destinations[0].event.id;
    let mut store = DeliveryStore::open(dir.path(), "pw").unwrap();
    store.install_record(metadata_for(&tx).unwrap()).unwrap();
    drop(store);
    let mut store = DeliveryStore::open(dir.path(), "pw").unwrap();
    let first = store.mailbox_retry_deadline().unwrap();
    store.admit_mailbox_retries(false, first - std::time::Duration::from_millis(1));
    assert!(store.ready_destinations.is_empty());
    store.admit_mailbox_retries(false, first);
    assert_eq!(store.ready_destinations.len(), 1);
    assert!(store.claim_destination(original, SendTrigger::RelayRecovery));
    assert_eq!(
        store.mailbox_retry_deadline().unwrap() - first,
        std::time::Duration::from_secs(6)
    );
    store.admit_mailbox_retries(true, first);
    assert_eq!(
        store.ready_destinations.get(&original),
        Some(&SendTrigger::RelayRecovery)
    );
    store.mailbox_held(original);
    assert!(store.ready_destinations.is_empty());
    assert!(store.mailbox_retry_deadline().is_none());
    assert!(store.contains_destination(id, original));
    store
        .confirm_destination(
            id,
            original,
            Some(DeliveryTiming {
                confirmed_at: 45,
                receipt_received_at: 60,
            }),
        )
        .unwrap();
    drop(store);
    let store = DeliveryStore::open(dir.path(), "pw").unwrap();
    assert_eq!(
        store.completed_delivery(id).unwrap().timing,
        Some(DeliveryTiming {
            confirmed_at: 45,
            receipt_received_at: 60
        })
    );
    assert!(store.mailbox_retry_deadline().is_none());
}

#[test]
fn account_dm_mailbox_retry_survives_sibling_confirmation() {
    let dir = tempfile::tempdir().unwrap();
    let mut tx = outgoing_with_fanout_at(dir.path(), 7, super::super::node::now_millis());
    let DeliveryTransaction::Outgoing { message, .. } = &mut tx else {
        unreachable!()
    };
    message.destinations[1].account = message.recipient_account.clone();
    message.destinations[1].receipt_eligible = true;
    let id = message.logical_id;
    let desktop = message.destinations[0].event.id;
    let phone = message.destinations[1].event.id;
    let mut store = DeliveryStore::open(dir.path(), "pw").unwrap();
    store.install_record(metadata_for(&tx).unwrap()).unwrap();
    let first = DeliveryTiming {
        confirmed_at: 100,
        receipt_received_at: 150,
    };
    store.confirm_destination(id, desktop, Some(first)).unwrap();
    drop(store);
    let mut store = DeliveryStore::open(dir.path(), "pw").unwrap();
    store.admit_mailbox_retries(true, std::time::Instant::now());
    assert!(store.claim_destination(phone, SendTrigger::RelayRecovery));
    assert!(!store.claim_destination(desktop, SendTrigger::RelayRecovery));
    store.outbox_records = store.limits.max_outbox_records();
    store
        .ensure_outbox_space(&OutboxRecord::Cancel(account_conv(), id))
        .unwrap();
    drop(store);
    let mut store = DeliveryStore::open(dir.path(), "pw").unwrap();
    store.admit_mailbox_retries(true, std::time::Instant::now());
    assert!(store.claim_destination(phone, SendTrigger::RelayRecovery));
    assert!(!store.claim_destination(desktop, SendTrigger::RelayRecovery));
    let later = DeliveryTiming {
        confirmed_at: 90,
        receipt_received_at: 160,
    };
    store.confirm_destination(id, phone, Some(later)).unwrap();
    store.confirm_destination(id, phone, Some(first)).unwrap();
    drop(store);
    let mut store = DeliveryStore::open(dir.path(), "pw").unwrap();
    let completed = store.completed_delivery(id).unwrap();
    assert_eq!(completed.timing, Some(first));
    assert_eq!(completed.additional, vec![later]);
    store.retire_destination(id, phone).unwrap();
    assert!(store.mailbox_retry_deadline().is_none());
}

#[test]
fn accepted_destination_precedes_repair_and_interruption_restores_exact_trigger() {
    let dir = tempfile::tempdir().unwrap();
    let now = super::super::node::now_millis();
    let mut store = DeliveryStore::open(dir.path(), "pw").unwrap();
    let tx = outgoing_at(dir.path(), 7, None, now);
    store.install_record(metadata_for(&tx).unwrap()).unwrap();
    let DeliveryTransaction::Outgoing { message, .. } = tx else {
        unreachable!()
    };
    let event = message.destinations[0].event.id;
    store.restore_interrupted_destination(event, SendTrigger::RelayRecovery);
    store.restore_interrupted_destination(event, SendTrigger::Accepted);
    assert_eq!(
        store.next_ready_destination(None, now).unwrap().2,
        SendTrigger::Accepted
    );
    assert!(!store.claim_destination(event, SendTrigger::RelayRecovery));
    assert!(store.claim_destination(event, SendTrigger::Accepted));
    assert!(store.first_attempts.is_empty());
    store.restore_interrupted_destination(event, SendTrigger::RelayRecovery);
    assert_eq!(
        store.next_ready_destination(None, now).unwrap().2,
        SendTrigger::RelayRecovery
    );
    store.restore_interrupted_destination(event, SendTrigger::RetryPayload);
    assert!(store.claim_destination(event, SendTrigger::RetryPayload));
    store.restore_interrupted_destination(event, SendTrigger::ContinueReceipt);
    store.restore_interrupted_destination(event, SendTrigger::RetryPayload);
    assert!(store.claim_destination(event, SendTrigger::ContinueReceipt));
    assert!(store.first_attempts.is_empty());
}

#[test]
fn overlay_reply_retries_are_paced_bounded_and_revision_scoped() {
    let first = SendTrigger::Accepted.after_overlay_failure(7).unwrap();
    assert!(first.paced());
    assert_eq!(first.after_overlay_failure(8), None);
    let second = first.after_overlay_failure(7).unwrap();
    assert!(second.paced());
    let third = second.after_overlay_failure(7).unwrap();
    let fourth = third.after_overlay_failure(7).unwrap();
    assert_eq!(third.after_overlay_failure(8), None);
    assert_eq!(fourth.after_overlay_failure(7), None);
    assert_eq!(
        second.continuation(true),
        Some(SendTrigger::ContinueReceipt)
    );
    for other in [
        SendTrigger::RelayRecovery,
        SendTrigger::ContinueReceipt,
        SendTrigger::ContinuePayload,
    ] {
        assert_eq!(other.after_overlay_failure(7), None);
    }
}

#[test]
fn overlay_recovery_waits_out_blackouts_and_retires_with_the_original() {
    use std::time::{Duration, Instant};
    let dir = tempfile::tempdir().unwrap();
    let clock = super::super::node::now_millis();
    let tx = outgoing_at(dir.path(), 7, None, clock);
    let DeliveryTransaction::Outgoing { message, .. } = &tx else {
        unreachable!()
    };
    let id = message.logical_id;
    let event = message.destinations[0].event.id;
    let mut store = DeliveryStore::open(dir.path(), "pw").unwrap();
    store.install_record(metadata_for(&tx).unwrap()).unwrap();
    let mut now = Instant::now();
    let mut trigger = SendTrigger::Accepted;
    for seconds in [0, 0, 20, 45] {
        trigger = trigger.after_overlay_failure(7).unwrap();
        assert!(store.schedule_overlay_retry(event, trigger, now));
        let due = now + Duration::from_secs(seconds);
        if seconds > 0 {
            assert_eq!(
                store.admit_overlay_retries(false, due - Duration::from_millis(1)),
                Some(due)
            );
            assert!(store.next_ready_destination(None, clock).is_none());
        }
        assert_eq!(store.admit_overlay_retries(false, due), None);
        assert!(store.claim_destination(event, trigger));
        now = due;
    }
    assert!(trigger.after_overlay_failure(7).is_none());
    assert!(store.schedule_overlay_retry(event, trigger, now));
    store.mailbox_held(event);
    assert_eq!(store.admit_overlay_retries(false, now), None);
    assert!(store.next_ready_destination(None, clock).is_none());
    assert!(store.schedule_overlay_retry(event, trigger, now));
    assert!(store.queue_overlay_repair(&message.destinations[0].device, clock, 8));
    assert_eq!(store.admit_overlay_retries(false, now), None);
    let rebound = SendTrigger::OverlayRetry {
        revision: 8,
        attempt: 0,
    };
    assert!(!store.claim_destination(event, trigger));
    assert!(store.claim_destination(event, rebound));
    let delayed = SendTrigger::OverlayRetry {
        revision: 8,
        attempt: 3,
    };
    assert!(store.schedule_overlay_retry(event, delayed, now));
    store.confirm_destination(id, event, None).unwrap();
    assert_eq!(store.admit_overlay_retries(false, now), None);
    assert!(!store.schedule_overlay_retry(event, trigger, now));
    assert!(store.next_ready_destination(None, clock).is_none());
}

#[test]
fn online_retry_recent_repair_is_device_scoped_newest_first_and_bounded() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = DeliveryStore::open(dir.path(), "pw").unwrap();
    let bob = DeviceIdentity::from_secret_bytes([3; 32], [4; 32]).public();
    let now = RETRY_WINDOW_MS + 100;
    for n in 1..=20 {
        store.retry_by_device.insert((
            bob.ed25519_pub,
            bob.x25519_pub,
            now - u64::from(n),
            EventId::new([n; 32]),
        ));
    }
    assert!(!store.queue_recent_repair(&DeviceIdentity::generate().public(), now));
    assert!(!store.queue_recent_repair(&bob, now + RETRY_WINDOW_MS));
    let first = EventId::new([1; 32]);
    let relay = EventId::new([2; 32]);
    store
        .ready_destinations
        .insert(first, SendTrigger::Accepted);
    store
        .ready_destinations
        .insert(relay, SendTrigger::RelayRecovery);
    assert!(store.queue_recent_repair(&bob, now));
    store.mailbox_held(relay);
    assert_eq!(store.ready_destinations[&relay], SendTrigger::PeerOnline);
    assert_eq!(store.ready_destinations[&first], SendTrigger::Accepted);
    assert_eq!(store.ready_destinations.len(), 16);
    assert!(
        store
            .ready_destinations
            .contains_key(&EventId::new([1; 32]))
    );
    assert!(
        !store
            .ready_destinations
            .contains_key(&EventId::new([17; 32]))
    );
    store.ready_destinations.clear();
    store
        .ready_destinations
        .insert(first, SendTrigger::Accepted);
    assert!(!store.queue_overlay_repair(&DeviceIdentity::generate().public(), now, 1));
    assert!(!store.queue_overlay_repair(&bob, now + RETRY_WINDOW_MS, 1));
    assert!(store.queue_overlay_repair(&bob, now, 1));
    assert!(store.queue_overlay_repair(&bob, now, 2));
    // An independent binding change is fresh demand even if a previous
    // mailbox attempt reports custody before this turn can start.
    store.mailbox_held(relay);
    assert_eq!(store.ready_destinations.len(), 16);
    assert_eq!(store.ready_destinations[&first], SendTrigger::Accepted);
    assert_eq!(
        store.ready_destinations[&relay],
        SendTrigger::OverlayRetry {
            revision: 2,
            attempt: 0
        }
    );
    assert!(!store.claim_destination(
        relay,
        SendTrigger::OverlayRetry {
            revision: 1,
            attempt: 0
        }
    ));
}

#[test]
fn online_retry_requires_matching_edge_and_includes_exact_ten_day_boundary() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = DeliveryStore::open(dir.path(), "pw").unwrap();
    store
        .install_record(metadata_for(&outgoing_with_own_fanout(dir.path(), 7)).unwrap())
        .unwrap();
    drop(store);
    let mut store = DeliveryStore::open(dir.path(), "pw").unwrap();
    let bob = DeviceIdentity::from_secret_bytes([3; 32], [4; 32]).public();
    let now = 100 + RETRY_WINDOW_MS;
    assert!(store.next_ready_destination(None, now).is_none());
    store.queue_online_retries(&[(DeviceIdentity::generate().public(), now)], now);
    assert!(store.next_ready_destination(None, now).is_none());
    store.queue_online_retries(&[(bob.clone(), now)], now);
    let (id, first, trigger) = store.next_ready_destination(None, now).unwrap();
    assert_eq!(first.device, bob);
    assert_eq!(trigger, SendTrigger::PeerOnline);
    assert!(store.claim_destination(first.event_id, trigger));
    assert!(store.next_ready_destination(None, now).is_none());
    store.queue_online_retries(&[(bob.clone(), now)], now);
    assert!(store.next_ready_destination(None, now + 1).is_none());
    store.queue_online_retries(&[(bob, now + 1)], now + 1);
    assert!(store.next_ready_destination(None, now + 1).is_none());
    assert!(store.contains_destination(id, first.event_id));
    store.mark_delivered_for(id, first.event_id).unwrap();
    assert!(!store.contains_destination(id, first.event_id));
}

#[test]
fn worker_rotates_messages_and_destinations_and_rebuilds_sparse_work_after_restart() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = DeliveryStore::open(dir.path(), "pw").unwrap();
    for id in [7, 8] {
        store
            .install_record(metadata_for(&outgoing_with_own_fanout(dir.path(), id)).unwrap())
            .unwrap();
    }
    let mut cursor = None;
    let mut destinations = BTreeMap::new();
    let mut seen = BTreeMap::<EventId, Vec<EventId>>::new();
    for expected in [7, 8, 7, 8] {
        let (id, destination) = store.next_destination(cursor).unwrap();
        assert_eq!(id, EventId::new([expected; 32]));
        seen.entry(id).or_default().push(destination.event_id);
        destinations.insert(id, destination.event_id);
        cursor = Some(id);
    }
    assert!(seen.values().all(|v| v[0] != v[1]));
    let original = store.message(EventId::new([7; 32])).unwrap().destinations[0]
        .event
        .id;
    store
        .mark_delivered_for(EventId::new([7; 32]), original)
        .unwrap();
    drop(store);
    let mut store = DeliveryStore::open(dir.path(), "pw").unwrap();
    assert_eq!(store.active_work.len(), 2);
    assert_eq!(store.work_events.len(), 3);
    assert!(!store.contains_work_event(original));
    store.cancel(account_conv(), EventId::new([8; 32])).unwrap();
    assert_eq!(store.active_work.len(), 1);
    assert_eq!(store.work_events.len(), 1);
    let (id, reference) = store.next_destination(None).unwrap();
    store.retire_destination(id, reference.event_id).unwrap();
    drop(store);
    let mut store = DeliveryStore::open(dir.path(), "pw").unwrap();
    assert!(store.next_destination(None).is_none());
    assert!(store.active_work.is_empty() && store.work_events.is_empty());
}

#[test]
fn old_compact_receipt_keeps_dedup_but_only_new_bound_record_can_project_after_restart() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = DeliveryStore::open(dir.path(), "pw").unwrap();
    let tx = incoming(dir.path());
    let receipt = match tx {
        DeliveryTransaction::Incoming {
            receipt: Some(r), ..
        } => *r,
        _ => unreachable!(),
    };
    store
        .install_record(OutboxRecord::Receipt(Box::new(receipt.clone())))
        .unwrap();
    store
        .install_record(OutboxRecord::FinishedReceipt(CompletedReceipt::from(
            &receipt,
        )))
        .unwrap();
    drop(store);
    let mut store = DeliveryStore::open(dir.path(), "pw").unwrap();
    assert!(store.has_receipt_for(receipt.conversation, receipt.original_event_id));
    assert!(
        !store
            .control_ids()
            .contains_key(&receipt.destination.event.id)
    );
    store
        .install_record(OutboxRecord::FinishedBoundReceipt(
            CompletedReceipt::from(&receipt),
            receipt.destination.device.clone(),
        ))
        .unwrap();
    drop(store);
    let mut store = DeliveryStore::open(dir.path(), "pw").unwrap();
    assert_eq!(
        store.control_ids()[&receipt.destination.event.id].device,
        receipt.destination.device
    );
    store
        .cancel(receipt.conversation, receipt.original_event_id)
        .unwrap();
    assert!(store.control_ids().is_empty() && store.completed_receipt_devices.is_empty());
}

fn outgoing_with_own_fanout(dir: &std::path::Path, n: u8) -> DeliveryTransaction {
    outgoing_with_fanout_at(dir, n, 100)
}

fn outgoing_with_fanout_at(dir: &std::path::Path, n: u8, clock: u64) -> DeliveryTransaction {
    let mut tx = outgoing_at(dir, n, None, clock);
    if let DeliveryTransaction::Outgoing {
        message,
        sent,
        ratchets,
    } = &mut tx
    {
        let alice = DeviceIdentity::from_secret_bytes([1; 32], [2; 32]);
        let other = DeviceIdentity::from_secret_bytes([5; 32], [6; 32]);
        let ratchet = DmRatchet::new(RatchetSessions::open(&dir.join("sessions"), "pw").unwrap());
        let (wire, prepared) = ratchet
            .prepare_encrypt(&alice, &other.public(), &sent.plaintext)
            .unwrap();
        message.destinations.push(DeliveryDestination {
            device: other.public(),
            account: Some(message.sender_account.clone()),
            receipt_eligible: false,
            event: Event::new(
                &alice,
                dm_conversation_id(&alice.public(), &other.public()),
                1,
                vec![],
                1,
                message.wall_clock,
                EventKind::Message,
                wire,
            ),
        });
        ratchets.push(prepared);
    }
    tx
}

#[test]
fn confirmed_fanout_refs_reserve_bytes_and_work_slot_until_exact_retirement() {
    let dir = tempfile::tempdir().unwrap();
    let tx = outgoing_with_own_fanout(dir.path(), 7);
    let (metadata, minimal) = match &tx {
        DeliveryTransaction::Outgoing { message, .. } => {
            let mut minimal = CompletedDelivery::from(message);
            minimal.remaining.clear();
            minimal.recipient_account = None;
            (
                bincode::serialized_size(&metadata_for(&tx).unwrap()).unwrap() + FRAME_OVERHEAD,
                bincode::serialized_size(&OutboxRecord::Delivered(minimal)).unwrap()
                    + FRAME_OVERHEAD,
            )
        }
        _ => unreachable!(),
    };
    let cancel =
        bincode::serialized_size(&OutboxRecord::Cancel(account_conv(), EventId::new([7; 32])))
            .unwrap()
            + FRAME_OVERHEAD;
    let mut tight = DeliveryStore::open_with_limits(
        dir.path(),
        "pw",
        DeliveryLimits {
            outbox_bytes: HEADER_BYTES + metadata + minimal + cancel,
            ..DeliveryLimits::default()
        },
    )
    .unwrap();
    assert!(
        tight.begin(tx).is_err(),
        "compact remaining references need reserved confirmation/retirement bytes"
    );
    assert!(tight.pending_transactions().is_empty());
    drop(tight);
    let mut store = DeliveryStore::open_with_limits(
        dir.path(),
        "pw",
        DeliveryLimits {
            messages: 1,
            ..DeliveryLimits::default()
        },
    )
    .unwrap();
    let live = outgoing_with_own_fanout(dir.path(), 7);
    let (original, own_copy) = match &live {
        DeliveryTransaction::Outgoing { message, .. } => (
            message.destinations[0].event.id,
            message.destinations[1].event.id,
        ),
        _ => unreachable!(),
    };
    store.begin(live).unwrap();
    let mut log = PersistentEventLog::open(&dir.path().join("events"), "pw").unwrap();
    let mut ratchet =
        DmRatchet::new(RatchetSessions::open(&dir.path().join("sessions"), "pw").unwrap());
    let mut sent = SentLog::open(&dir.path().join("sent"), "pw").unwrap();
    let mut received = ReceivedLog::open(&dir.path().join("received"), "pw").unwrap();
    store
        .recover_next(&mut ratchet, &mut log, &mut sent, &mut received)
        .unwrap();
    store
        .mark_delivered_for(EventId::new([7; 32]), original)
        .unwrap();
    assert_eq!(
        store.status(EventId::new([7; 32])),
        Some(DeliveryStatus::Delivered)
    );
    assert_eq!(
        store
            .completed_work(EventId::new([7; 32]))
            .unwrap()
            .remaining[0]
            .event_id,
        own_copy
    );
    assert!(
        store.begin(outgoing(dir.path(), 8)).is_err(),
        "completed unfinished fanout must count against work capacity"
    );
    drop(store);
    let mut store = DeliveryStore::open_with_limits(
        dir.path(),
        "pw",
        DeliveryLimits {
            messages: 1,
            ..DeliveryLimits::default()
        },
    )
    .unwrap();
    assert_eq!(store.retry_completed_after(None, 8).len(), 1);
    store
        .retire_destination(EventId::new([7; 32]), own_copy)
        .unwrap();
    assert_eq!(
        store.status(EventId::new([7; 32])),
        Some(DeliveryStatus::Delivered)
    );
    assert!(store.completed_work(EventId::new([7; 32])).is_none());
    assert!(store.begin(outgoing(dir.path(), 8)).is_ok());
}

#[test]
fn conflicting_queued_or_completed_receipt_rejects_before_durable_intent() {
    for completed in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let mut store = DeliveryStore::open(dir.path(), "pw").unwrap();
        let tx = incoming(dir.path());
        let mut conflict: DeliveryTransaction =
            bincode::deserialize(&bincode::serialize(&tx).unwrap()).unwrap();
        if let DeliveryTransaction::Incoming {
            receipt: Some(receipt),
            ..
        } = &mut conflict
        {
            let bob = DeviceIdentity::from_secret_bytes([3; 32], [4; 32]);
            let old = &receipt.destination.event;
            receipt.destination.event = Event::new(
                &bob,
                old.conversation_id,
                old.seq + 1,
                vec![old.id],
                old.lamport + 1,
                102,
                old.kind,
                b"different encrypted receipt".to_vec(),
            );
        }
        store.begin(tx).unwrap();
        let mut log = PersistentEventLog::open(&dir.path().join("events"), "pw").unwrap();
        let mut ratchet =
            DmRatchet::new(RatchetSessions::open(&dir.path().join("sessions"), "pw").unwrap());
        let mut sent = SentLog::open(&dir.path().join("sent"), "pw").unwrap();
        let mut received = ReceivedLog::open(&dir.path().join("received"), "pw").unwrap();
        store
            .recover_next(&mut ratchet, &mut log, &mut sent, &mut received)
            .unwrap();
        if completed {
            let receipt = store.retry_receipts(1)[0].clone();
            store
                .finish_receipt(receipt.conversation, receipt.original_event_id)
                .unwrap();
        }
        let state_before = std::fs::read(dir.path().join("sessions")).unwrap();
        let received_before = std::fs::read(dir.path().join("received")).unwrap();
        let journal_before = std::fs::read(dir.path().join("delivery-transactions.log")).unwrap();
        assert!(
            store.begin(conflict).is_err(),
            "conflicting receipt must reject before WAL acceptance"
        );
        assert!(store.pending_transactions().is_empty());
        assert_eq!(
            std::fs::read(dir.path().join("sessions")).unwrap(),
            state_before
        );
        assert_eq!(
            std::fs::read(dir.path().join("received")).unwrap(),
            received_before
        );
        assert_eq!(
            std::fs::read(dir.path().join("delivery-transactions.log")).unwrap(),
            journal_before
        );
        drop(store);
        assert!(
            DeliveryStore::open(dir.path(), "pw")
                .unwrap()
                .pending_transactions()
                .is_empty()
        );
    }
}

#[test]
fn malformed_incoming_history_routing_and_receipt_ids_reject_before_install() {
    for case in 0..8 {
        let dir = tempfile::tempdir().unwrap();
        let mut store = DeliveryStore::open(dir.path(), "pw").unwrap();
        let mut tx = incoming_body(dir.path(), case < 5);
        if let DeliveryTransaction::Incoming {
            received,
            receipt: Some(receipt),
            ..
        } = &mut tx
        {
            match case {
                0 | 5 => received.from = "f".repeat(32),
                1 | 6 => {
                    received.conversation = ConversationId::new([99; 32]);
                    receipt.conversation = received.conversation;
                }
                2 | 7 => receipt.logical_id = EventId::new([99; 32]),
                3 => receipt.conversation = ConversationId::new([99; 32]),
                4 => receipt.wall_clock += 1,
                _ => unreachable!(),
            }
        }
        let before = std::fs::read(dir.path().join("sessions")).unwrap();
        assert!(
            store.begin(tx).is_err(),
            "malformed history/receipt binding case {case} must reject before WAL acceptance"
        );
        assert!(store.pending_transactions().is_empty());
        assert_eq!(std::fs::read(dir.path().join("sessions")).unwrap(), before);
        drop(store);
        assert!(
            DeliveryStore::open(dir.path(), "pw")
                .unwrap()
                .pending_transactions()
                .is_empty()
        );
    }
}
use crate::eventlog::event::{ConversationId, EventKind};
use crate::identity::device::DeviceIdentity;
use crate::node::{
    conversation::dm_conversation_id, dm_envelope::DmEnvelope, ratchet_sessions::RatchetSessions,
};

fn account_conv() -> ConversationId {
    crate::node::conversation::account_conversation_id(&"a".repeat(32), &"b".repeat(32))
}

fn outgoing(dir: &std::path::Path, n: u8) -> DeliveryTransaction {
    outgoing_with_deadline(dir, n, None)
}

fn outgoing_with_deadline(
    dir: &std::path::Path,
    n: u8,
    deadline: Option<u64>,
) -> DeliveryTransaction {
    outgoing_at(dir, n, deadline, 100)
}

fn outgoing_at(
    dir: &std::path::Path,
    n: u8,
    deadline: Option<u64>,
    wall_clock: u64,
) -> DeliveryTransaction {
    let alice = DeviceIdentity::from_secret_bytes([1; 32], [2; 32]);
    let bob = DeviceIdentity::from_secret_bytes([3; 32], [4; 32]);
    let ratchet = DmRatchet::new(RatchetSessions::open(&dir.join("sessions"), "pw").unwrap());
    let body = DmEnvelope::new(
        "a".repeat(32),
        "b".repeat(32),
        [n; 32],
        crate::expiry::wrap(b"private body", deadline),
    )
    .encode();
    let (wire, prepared) = ratchet
        .prepare_encrypt(&alice, &bob.public(), &body)
        .unwrap();
    let event = Event::new(
        &alice,
        dm_conversation_id(&alice.public(), &bob.public()),
        1,
        vec![],
        1,
        wall_clock,
        EventKind::Message,
        wire,
    );
    DeliveryTransaction::Outgoing {
        message: OutgoingDelivery {
            logical_id: EventId::new([n; 32]),
            sender_account: "a".repeat(32),
            recipient_account: Some("b".repeat(32)),
            conversation: account_conv(),
            wall_clock,
            destinations: vec![DeliveryDestination {
                device: bob.public(),
                account: Some("b".repeat(32)),
                event,
                receipt_eligible: true,
            }],
        },
        sent: SentEntry {
            conversation: account_conv(),
            seq: 1,
            wall_clock,
            plaintext: body,
        },
        ratchets: vec![prepared],
    }
}

#[test]
fn outbox_capacity_reserves_metadata_for_every_accepted_intent() {
    let dir = tempfile::tempdir().unwrap();
    let first = outgoing(dir.path(), 7);
    let metadata_size =
        bincode::serialized_size(&metadata_for(&first).unwrap()).unwrap() + FRAME_OVERHEAD;
    let marker_size = bincode::serialized_size(&OutboxRecord::TimedDelivery(
        CompletedDelivery {
            timing: None,
            additional: Vec::new(),
            logical_id: EventId::new([7; 32]),
            conversation: account_conv(),
            wall_clock: 100,
            recipient_account: None,
            remaining: Vec::new(),
        },
        DeliveryTiming {
            confirmed_at: 0,
            receipt_received_at: 0,
        },
    ))
    .unwrap()
        + FRAME_OVERHEAD;
    let cancel_size =
        bincode::serialized_size(&OutboxRecord::Cancel(account_conv(), EventId::new([7; 32])))
            .unwrap()
            + FRAME_OVERHEAD;
    let mut store = DeliveryStore::open_with_limits(
        dir.path(),
        "pw",
        DeliveryLimits {
            outbox_bytes: HEADER_BYTES + metadata_size + marker_size + cancel_size + 1,
            ..DeliveryLimits::default()
        },
    )
    .unwrap();
    store.begin(first).unwrap();
    assert!(
        store.begin(outgoing(dir.path(), 8)).is_err(),
        "accepted intents must reserve their eventual outbox bytes"
    );
    assert_eq!(store.status(EventId::new([8; 32])), None);
    assert_eq!(store.pending_transactions().len(), 1);
}

#[test]
fn tight_capacity_reserves_completion_and_cancel_and_reuses_freed_slot() {
    let dir = tempfile::tempdir().unwrap();
    let first = outgoing(dir.path(), 7);
    let metadata_size =
        bincode::serialized_size(&metadata_for(&first).unwrap()).unwrap() + FRAME_OVERHEAD;
    let marker_size = bincode::serialized_size(&OutboxRecord::TimedDelivery(
        CompletedDelivery {
            timing: None,
            additional: Vec::new(),
            logical_id: EventId::new([7; 32]),
            conversation: account_conv(),
            wall_clock: 100,
            recipient_account: None,
            remaining: Vec::new(),
        },
        DeliveryTiming {
            confirmed_at: 0,
            receipt_received_at: 0,
        },
    ))
    .unwrap()
        + FRAME_OVERHEAD;
    let cancel_size =
        bincode::serialized_size(&OutboxRecord::Cancel(account_conv(), EventId::new([7; 32])))
            .unwrap()
            + FRAME_OVERHEAD;
    let limits = DeliveryLimits {
        messages: 1,
        outbox_bytes: HEADER_BYTES + metadata_size + marker_size + cancel_size,
        ..DeliveryLimits::default()
    };
    let mut store = DeliveryStore::open_with_limits(dir.path(), "pw", limits).unwrap();
    store.begin(first).unwrap();
    let mut log = PersistentEventLog::open(&dir.path().join("events"), "pw").unwrap();
    let mut ratchet =
        DmRatchet::new(RatchetSessions::open(&dir.path().join("sessions"), "pw").unwrap());
    let mut sent = SentLog::open(&dir.path().join("sent"), "pw").unwrap();
    let mut received = ReceivedLog::open(&dir.path().join("received"), "pw").unwrap();
    store
        .recover_next(&mut ratchet, &mut log, &mut sent, &mut received)
        .unwrap();
    store.mark_delivered(EventId::new([7; 32])).unwrap();
    store.cancel(account_conv(), EventId::new([7; 32])).unwrap();
    assert_eq!(store.status(EventId::new([7; 32])), None);
    store.begin(outgoing(dir.path(), 8)).unwrap();
    assert_eq!(
        store.status(EventId::new([8; 32])),
        Some(DeliveryStatus::Awaiting)
    );
}

#[test]
fn capacity_rejects_intent_when_completion_marker_headroom_is_missing() {
    let dir = tempfile::tempdir().unwrap();
    let first = outgoing(dir.path(), 7);
    let metadata_size =
        bincode::serialized_size(&metadata_for(&first).unwrap()).unwrap() + FRAME_OVERHEAD;
    let mut store = DeliveryStore::open_with_limits(
        dir.path(),
        "pw",
        DeliveryLimits {
            outbox_bytes: HEADER_BYTES + metadata_size,
            ..DeliveryLimits::default()
        },
    )
    .unwrap();
    assert!(
        store.begin(first).is_err(),
        "accepted messages must retain delivered/cancel headroom"
    );
    assert!(store.pending_transactions().is_empty());
}

#[test]
fn replay_rejects_pending_metadata_conflict_before_recovery() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = DeliveryStore::open(dir.path(), "pw").unwrap();
    let tx = outgoing(dir.path(), 7);
    store.install_record(metadata_for(&tx).unwrap()).unwrap();
    let mut conflict: DeliveryTransaction =
        bincode::deserialize(&bincode::serialize(&tx).unwrap()).unwrap();
    if let DeliveryTransaction::Outgoing { message, sent, .. } = &mut conflict {
        let alice = DeviceIdentity::from_secret_bytes([1; 32], [2; 32]);
        let old = &message.destinations[0].event;
        message.destinations[0].event = Event::new(
            &alice,
            old.conversation_id,
            old.seq,
            old.parents.clone(),
            old.lamport,
            101,
            old.kind,
            old.ciphertext.clone(),
        );
        message.wall_clock = 101;
        sent.wall_clock = 101;
    }
    store.journal.append_durable(&conflict).unwrap();
    drop(store);
    assert!(
        DeliveryStore::open(dir.path(), "pw").is_err(),
        "pending metadata must match any previously installed commit"
    );
}

#[test]
fn retry_cursor_pages_past_earlier_awaiting_work_without_eviction() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = DeliveryStore::open(dir.path(), "pw").unwrap();
    for id in [7, 8, 9] {
        store
            .install_record(metadata_for(&outgoing(dir.path(), id)).unwrap())
            .unwrap();
    }
    let first = store.retry_messages_after(None, 1);
    assert_eq!(first[0].logical_id, EventId::new([7; 32]));
    let second = store.retry_messages_after(Some(first[0].logical_id), 1);
    assert_eq!(second[0].logical_id, EventId::new([8; 32]));
    assert_eq!(
        store.retry_messages_after(Some(EventId::new([8; 32])), 2)[0].logical_id,
        EventId::new([9; 32])
    );
    assert!(
        store
            .retry_messages_after(Some(EventId::new([9; 32])), 2)
            .is_empty()
    );
    assert_eq!(store.retry_messages(64).len(), 3);
}

#[test]
fn deleting_received_logical_id_does_not_cancel_other_conversation_outbound() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = DeliveryStore::open(dir.path(), "pw").unwrap();
    store
        .install_record(metadata_for(&outgoing(dir.path(), 7)).unwrap())
        .unwrap();
    store
        .install_record(metadata_for(&incoming(dir.path())).unwrap())
        .unwrap();
    let receipt_conversation = store.retry_receipts(1)[0].conversation;
    store
        .cancel(receipt_conversation, EventId::new([7; 32]))
        .unwrap();
    assert_eq!(
        store.status(EventId::new([7; 32])),
        Some(DeliveryStatus::Awaiting),
        "incoming erasure must be scoped to its history conversation"
    );
}

#[test]
fn delivered_status_frees_awaiting_slot_and_compacts_without_ciphertext() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = DeliveryStore::open_with_limits(
        dir.path(),
        "pw",
        DeliveryLimits {
            messages: 1,
            ..DeliveryLimits::default()
        },
    )
    .unwrap();
    store
        .install_record(metadata_for(&outgoing(dir.path(), 7)).unwrap())
        .unwrap();
    store.mark_delivered(EventId::new([7; 32])).unwrap();
    assert!(
        store.message(EventId::new([7; 32])).is_none(),
        "completed delivery should retain only history metadata"
    );
    store.outbox_records = store.limits.max_outbox_records();
    store
        .ensure_outbox_space(&OutboxRecord::Cancel(account_conv(), EventId::new([7; 32])))
        .unwrap();
    let (_, compacted) = EncryptedRecordLog::<OutboxRecord>::open(
        &dir.path().join("delivery-outbox.log"),
        "pw",
        OUTBOX_MAGIC,
    )
    .unwrap();
    assert_eq!(compacted.len(), 1);
    assert!(
        matches!(compacted[0], OutboxRecord::Delivered(_)),
        "completed snapshot must not retain full signed-event ciphertext"
    );
    store.begin(outgoing(dir.path(), 8)).unwrap();
    assert_eq!(
        store.status(EventId::new([7; 32])),
        Some(DeliveryStatus::Delivered)
    );
    drop(store);
    let store = DeliveryStore::open(dir.path(), "pw").unwrap();
    assert_eq!(
        store.status(EventId::new([7; 32])),
        Some(DeliveryStatus::Delivered)
    );
    assert_eq!(
        store.status(EventId::new([8; 32])),
        Some(DeliveryStatus::Awaiting)
    );
}

#[test]
fn bounded_replay_rejects_file_bytes_and_record_count_before_install() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = DeliveryStore::open(dir.path(), "pw").unwrap();
    store.begin(outgoing(dir.path(), 7)).unwrap();
    store.begin(outgoing(dir.path(), 8)).unwrap();
    drop(store);
    assert!(
        DeliveryStore::open_with_limits(
            dir.path(),
            "pw",
            DeliveryLimits {
                transactions: 1,
                ..DeliveryLimits::default()
            }
        )
        .is_err()
    );
    let path = dir.path().join("delivery-transactions.log");
    let size = std::fs::metadata(&path).unwrap().len();
    assert!(
        DeliveryStore::open_with_limits(
            dir.path(),
            "pw",
            DeliveryLimits {
                journal_bytes: size - 1,
                ..DeliveryLimits::default()
            }
        )
        .is_err()
    );
    let store = DeliveryStore::open(dir.path(), "pw").unwrap();
    assert_eq!(store.pending_transactions().len(), 2);
}

#[test]
fn torn_secret_journal_tail_is_repaired_before_new_durable_append() {
    use std::io::Write;
    let dir = tempfile::tempdir().unwrap();
    let mut store = DeliveryStore::open(dir.path(), "pw").unwrap();
    store.begin(outgoing(dir.path(), 7)).unwrap();
    drop(store);
    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .open(dir.path().join("delivery-transactions.log"))
        .unwrap();
    file.write_all(&100u32.to_be_bytes()).unwrap();
    file.write_all(&[0; 5]).unwrap();
    drop(file);
    let mut store = DeliveryStore::open(dir.path(), "pw").unwrap();
    store.begin(outgoing(dir.path(), 8)).unwrap();
    drop(store);
    let store = DeliveryStore::open(dir.path(), "pw").unwrap();
    assert_eq!(
        store
            .pending_transactions()
            .iter()
            .map(DeliveryTransaction::id)
            .collect::<Vec<_>>(),
        vec![EventId::new([7; 32]), EventId::new([8; 32])]
    );
}

#[test]
fn malformed_signed_event_is_rejected_before_intent_or_ratchet_advancement() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = DeliveryStore::open(dir.path(), "pw").unwrap();
    let mut tx = outgoing(dir.path(), 7);
    let before = std::fs::read(dir.path().join("sessions")).unwrap();
    if let DeliveryTransaction::Outgoing { message, .. } = &mut tx {
        message.destinations[0].event.sig[0] ^= 1;
    }
    assert!(store.begin(tx).is_err());
    assert!(store.pending_transactions().is_empty());
    assert_eq!(std::fs::read(dir.path().join("sessions")).unwrap(), before);
}

#[test]
fn finished_receipt_frees_retry_slot_and_remembers_exact_original_after_restart() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = DeliveryStore::open_with_limits(
        dir.path(),
        "pw",
        DeliveryLimits {
            receipts: 1,
            ..DeliveryLimits::default()
        },
    )
    .unwrap();
    store
        .install_record(metadata_for(&incoming(dir.path())).unwrap())
        .unwrap();
    let receipt = store.retry_receipts(1)[0].clone();
    store
        .finish_receipt(receipt.conversation, receipt.original_event_id)
        .unwrap();
    store
        .finish_receipt(receipt.conversation, receipt.original_event_id)
        .unwrap();
    assert!(store.retry_receipts(1).is_empty());
    assert!(store.has_receipt_for(receipt.conversation, receipt.original_event_id));
    store
        .install_record(metadata_for(&incoming(dir.path())).unwrap())
        .unwrap();
    assert_eq!(store.retry_receipts(1).len(), 1);
    drop(store);
    let mut store = DeliveryStore::open(dir.path(), "pw").unwrap();
    assert!(store.has_receipt_for(receipt.conversation, receipt.original_event_id));
    assert!(!store.has_receipt_for(account_conv(), receipt.original_event_id));
    assert_eq!(store.retry_receipts(1).len(), 1);
    store
        .cancel(receipt.conversation, receipt.original_event_id)
        .unwrap();
    assert!(!store.has_receipt_for(receipt.conversation, receipt.original_event_id));
    assert_eq!(store.retry_receipts(1).len(), 1);
}

#[test]
fn crash_after_metadata_before_secret_scrub_replays_without_duplicate_history() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = DeliveryStore::open(dir.path(), "pw").unwrap();
    store.begin(outgoing(dir.path(), 7)).unwrap();
    let mut log = PersistentEventLog::open(&dir.path().join("events"), "pw").unwrap();
    let mut ratchet =
        DmRatchet::new(RatchetSessions::open(&dir.path().join("sessions"), "pw").unwrap());
    let mut sent = SentLog::open(&dir.path().join("sent"), "pw").unwrap();
    let mut received = ReceivedLog::open(&dir.path().join("received"), "pw").unwrap();
    store.journal.fail_replacements_for_test(true);
    assert!(
        store
            .recover_next(&mut ratchet, &mut log, &mut sent, &mut received)
            .is_err()
    );
    assert_eq!(store.pending_transactions().len(), 1);
    assert_eq!(sent.entries(&account_conv()).len(), 1);
    let outbox_bytes = std::fs::metadata(dir.path().join("delivery-outbox.log"))
        .unwrap()
        .len();
    drop(store);
    drop(ratchet);
    let mut store = DeliveryStore::open(dir.path(), "pw").unwrap();
    let mut ratchet =
        DmRatchet::new(RatchetSessions::open(&dir.path().join("sessions"), "pw").unwrap());
    store
        .recover_next(&mut ratchet, &mut log, &mut sent, &mut received)
        .unwrap();
    assert_eq!(sent.entries(&account_conv()).len(), 1);
    assert_eq!(
        std::fs::metadata(dir.path().join("delivery-outbox.log"))
            .unwrap()
            .len(),
        outbox_bytes
    );
    assert!(store.pending_transactions().is_empty());
    assert_eq!(store.retry_messages(1).len(), 1);
}

#[test]
fn cancellation_requires_recovery_and_removes_status_and_retry_after_restart() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = DeliveryStore::open(dir.path(), "pw").unwrap();
    store.begin(outgoing(dir.path(), 7)).unwrap();
    assert!(store.cancel(account_conv(), EventId::new([7; 32])).is_err());
    let mut log = PersistentEventLog::open(&dir.path().join("events"), "pw").unwrap();
    let mut ratchet =
        DmRatchet::new(RatchetSessions::open(&dir.path().join("sessions"), "pw").unwrap());
    let mut sent = SentLog::open(&dir.path().join("sent"), "pw").unwrap();
    let mut received = ReceivedLog::open(&dir.path().join("received"), "pw").unwrap();
    store
        .recover_next(&mut ratchet, &mut log, &mut sent, &mut received)
        .unwrap();
    store.cancel(account_conv(), EventId::new([7; 32])).unwrap();
    drop(store);
    let store = DeliveryStore::open(dir.path(), "pw").unwrap();
    assert_eq!(store.status(EventId::new([7; 32])), None);
    assert!(store.retry_messages(8).is_empty());
}

fn incoming(dir: &std::path::Path) -> DeliveryTransaction {
    incoming_body(dir, true)
}

fn incoming_body(dir: &std::path::Path, account_envelope: bool) -> DeliveryTransaction {
    let alice = DeviceIdentity::from_secret_bytes([1; 32], [2; 32]);
    let bob = DeviceIdentity::from_secret_bytes([3; 32], [4; 32]);
    let mut sender =
        DmRatchet::new(RatchetSessions::open(&dir.join("sender.sessions"), "pw").unwrap());
    let receiver = DmRatchet::new(RatchetSessions::open(&dir.join("sessions"), "pw").unwrap());
    let body = if account_envelope {
        DmEnvelope::new(
            "c".repeat(32),
            "d".repeat(32),
            [7; 32],
            b"received private body".to_vec(),
        )
        .encode()
    } else {
        b"received private body".to_vec()
    };
    let wire = sender.encrypt(&alice, &bob.public(), &body).unwrap();
    let (plaintext, ratchet) = receiver
        .prepare_decrypt(&bob, &alice.public(), &wire)
        .unwrap();
    let original = Event::new(
        &alice,
        dm_conversation_id(&alice.public(), &bob.public()),
        1,
        vec![],
        1,
        100,
        EventKind::Message,
        wire,
    );
    let receipt = Event::new(
        &bob,
        ConversationId::new([8; 32]),
        1,
        vec![],
        1,
        101,
        EventKind::Message,
        b"encrypted metadata".to_vec(),
    );
    DeliveryTransaction::Incoming {
        sender: alice.public(),
        original: Box::new(original.clone()),
        ratchet,
        received: Box::new(ReceivedEntry {
            event_id: original.id,
            conversation: if account_envelope {
                crate::node::conversation::account_conversation_id(&"c".repeat(32), &"d".repeat(32))
            } else {
                original.conversation_id
            },
            from: if account_envelope {
                "c".repeat(32)
            } else {
                alice.public().user_id()
            },
            wall_clock: 100,
            plaintext,
        }),
        receipt: Some(Box::new(ReceiptDelivery {
            logical_id: if account_envelope {
                EventId::new([7; 32])
            } else {
                original.id
            },
            original_event_id: original.id,
            conversation: if account_envelope {
                crate::node::conversation::account_conversation_id(&"c".repeat(32), &"d".repeat(32))
            } else {
                original.conversation_id
            },
            wall_clock: original.wall_clock,
            destination: DeliveryDestination {
                device: alice.public(),
                account: Some(if account_envelope {
                    "c".repeat(32)
                } else {
                    "a".repeat(32)
                }),
                event: receipt,
                receipt_eligible: false,
            },
        })),
    }
}

#[test]
fn receive_work_survives_restart_and_receipt_waits_for_durable_history() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = DeliveryStore::open(dir.path(), "pw").unwrap();
    let tx = incoming(dir.path());
    let id = tx.id();
    store.begin(tx).unwrap();
    assert!(store.retry_receipts(1).is_empty());
    drop(store);
    let mut store = DeliveryStore::open(dir.path(), "pw").unwrap();
    let mut log = PersistentEventLog::open(&dir.path().join("events"), "pw").unwrap();
    let mut ratchet =
        DmRatchet::new(RatchetSessions::open(&dir.path().join("sessions"), "pw").unwrap());
    let mut sent = SentLog::open(&dir.path().join("sent"), "pw").unwrap();
    let mut received = ReceivedLog::open(&dir.path().join("received"), "pw").unwrap();
    store
        .recover_next(&mut ratchet, &mut log, &mut sent, &mut received)
        .unwrap();
    let receipt = &store.retry_receipts(1)[0];
    assert_eq!(receipt.original_event_id, id);
    assert_eq!(received.entries(&receipt.conversation).len(), 1);
    assert!(store.pending_transactions().is_empty());
    drop(store);
    assert_eq!(
        DeliveryStore::open(dir.path(), "pw")
            .unwrap()
            .retry_receipts(1)
            .len(),
        1
    );
}

#[cfg(unix)]
#[test]
fn receive_history_write_failure_keeps_intent_and_never_queues_receipt() {
    let dir = tempfile::tempdir().unwrap();
    let receive_dir = dir.path().join("receive-dir");
    let moved = dir.path().join("moved");
    std::fs::create_dir(&receive_dir).unwrap();
    let mut store = DeliveryStore::open(dir.path(), "pw").unwrap();
    store.begin(incoming(dir.path())).unwrap();
    let mut log = PersistentEventLog::open(&dir.path().join("events"), "pw").unwrap();
    let mut ratchet =
        DmRatchet::new(RatchetSessions::open(&dir.path().join("sessions"), "pw").unwrap());
    let mut sent = SentLog::open(&dir.path().join("sent"), "pw").unwrap();
    let mut received = ReceivedLog::open(&receive_dir.join("received"), "pw").unwrap();
    std::fs::rename(&receive_dir, &moved).unwrap();
    assert!(
        store
            .recover_next(&mut ratchet, &mut log, &mut sent, &mut received)
            .is_err()
    );
    assert_eq!(store.pending_transactions().len(), 1);
    assert!(store.retry_receipts(1).is_empty());
    std::fs::rename(&moved, &receive_dir).unwrap();
    drop(store);
    drop(ratchet);
    let mut store = DeliveryStore::open(dir.path(), "pw").unwrap();
    let mut ratchet =
        DmRatchet::new(RatchetSessions::open(&dir.path().join("sessions"), "pw").unwrap());
    store
        .recover_next(&mut ratchet, &mut log, &mut sent, &mut received)
        .unwrap();
    assert_eq!(store.retry_receipts(1).len(), 1);
}

#[test]
fn durable_intent_is_awaiting_and_reopens_before_install() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = DeliveryStore::open(dir.path(), "pw").unwrap();
    store.begin(outgoing(dir.path(), 7)).unwrap();
    assert_eq!(
        store.status(EventId::new([7; 32])),
        Some(DeliveryStatus::Awaiting)
    );
    assert!(
        store.retry_messages(8).is_empty(),
        "network waits for local install"
    );
    assert_eq!(store.pending_transactions().len(), 1);
    drop(store);
    let store = DeliveryStore::open(dir.path(), "pw").unwrap();
    assert_eq!(
        store.status(EventId::new([7; 32])),
        Some(DeliveryStatus::Awaiting)
    );
    assert_eq!(store.pending_transactions()[0].id(), EventId::new([7; 32]));
}

#[test]
fn recovery_installs_once_scrubs_secrets_and_keeps_exact_retry_event() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = DeliveryStore::open(dir.path(), "pw").unwrap();
    let tx = outgoing(dir.path(), 7);
    let exact = match &tx {
        DeliveryTransaction::Outgoing { message, .. } => message.destinations[0].event.clone(),
        _ => unreachable!(),
    };
    store.begin(tx).unwrap();
    let mut log = PersistentEventLog::open(&dir.path().join("events"), "pw").unwrap();
    let mut ratchet =
        DmRatchet::new(RatchetSessions::open(&dir.path().join("sessions"), "pw").unwrap());
    let mut sent = SentLog::open(&dir.path().join("sent"), "pw").unwrap();
    let mut received = ReceivedLog::open(&dir.path().join("received"), "pw").unwrap();
    assert_eq!(
        store
            .recover_next(&mut ratchet, &mut log, &mut sent, &mut received)
            .unwrap(),
        Some(EventId::new([7; 32]))
    );
    assert_eq!(
        store
            .recover_next(&mut ratchet, &mut log, &mut sent, &mut received)
            .unwrap(),
        None
    );
    assert_eq!(sent.entries(&account_conv()).len(), 1);
    assert_eq!(log.get(&exact.id).unwrap(), Some(exact.clone()));
    assert_eq!(
        std::fs::metadata(dir.path().join("delivery-transactions.log"))
            .unwrap()
            .len(),
        22
    );
    drop(store);
    let mut store = DeliveryStore::open(dir.path(), "pw").unwrap();
    assert!(store.pending_transactions().is_empty());
    assert_eq!(store.retry_messages(1)[0].destinations[0].event, exact);
    store.mark_delivered(EventId::new([7; 32])).unwrap();
    store.mark_delivered(EventId::new([7; 32])).unwrap();
    assert!(store.retry_messages(1).is_empty());
    drop(store);
    assert_eq!(
        DeliveryStore::open(dir.path(), "pw")
            .unwrap()
            .status(EventId::new([7; 32])),
        Some(DeliveryStatus::Delivered)
    );
}

#[test]
fn capacity_and_conflicts_reject_before_ratchet_install() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = DeliveryStore::open_with_limits(
        dir.path(),
        "pw",
        DeliveryLimits {
            messages: 1,
            ..DeliveryLimits::default()
        },
    )
    .unwrap();
    let tx = outgoing(dir.path(), 7);
    let mut conflict: DeliveryTransaction =
        bincode::deserialize(&bincode::serialize(&tx).unwrap()).unwrap();
    store.begin(tx).unwrap();
    let before = std::fs::read(dir.path().join("sessions")).unwrap();
    assert!(store.begin(outgoing(dir.path(), 8)).is_err());
    if let DeliveryTransaction::Outgoing { sent, .. } = &mut conflict {
        sent.wall_clock = 99;
    }
    assert!(store.begin(conflict).is_err());
    assert_eq!(std::fs::read(dir.path().join("sessions")).unwrap(), before);
    assert_eq!(store.pending_transactions().len(), 1);
    assert!(
        DeliveryStore::open_with_limits(
            dir.path(),
            "pw",
            DeliveryLimits {
                journal_bytes: 22,
                ..DeliveryLimits::default()
            }
        )
        .is_err()
    );
}

#[test]
fn legacy_device_transaction_preserves_optional_certified_account_binding() {
    for certified in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let alice = DeviceIdentity::from_secret_bytes([1; 32], [2; 32]);
        let bob = DeviceIdentity::from_secret_bytes([3; 32], [4; 32]);
        let ratchet =
            DmRatchet::new(RatchetSessions::open(&dir.path().join("sessions"), "pw").unwrap());
        let (wire, prepared) = ratchet
            .prepare_encrypt(&alice, &bob.public(), b"legacy body")
            .unwrap();
        let conv = dm_conversation_id(&alice.public(), &bob.public());
        let event = Event::new(&alice, conv, 1, vec![], 1, 100, EventKind::Message, wire);
        let id = event.id;
        let account = certified.then(|| "b".repeat(32));
        let tx = DeliveryTransaction::Outgoing {
            message: OutgoingDelivery {
                logical_id: id,
                sender_account: "a".repeat(32),
                recipient_account: account.clone(),
                conversation: conv,
                wall_clock: 100,
                destinations: vec![DeliveryDestination {
                    device: bob.public(),
                    account: account.clone(),
                    event,
                    receipt_eligible: certified,
                }],
            },
            sent: SentEntry {
                conversation: conv,
                seq: 1,
                wall_clock: 100,
                plaintext: b"legacy body".to_vec(),
            },
            ratchets: vec![prepared],
        };
        let mut store = DeliveryStore::open(dir.path(), "pw").unwrap();
        store.begin(tx).unwrap();
        drop(store);
        let store = DeliveryStore::open(dir.path(), "pw").unwrap();
        assert_eq!(store.status(id), Some(DeliveryStatus::Awaiting));
        match &store.pending_transactions()[0] {
            DeliveryTransaction::Outgoing { message, .. } => {
                assert_eq!(message.destinations[0].account, account)
            }
            _ => unreachable!(),
        }
    }
}

#[test]
fn expiry_watch_only_wakes_after_expiring_delivery_is_committed() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = DeliveryStore::open(dir.path(), "pw").unwrap();
    let changes = store.subscribe_expiry_changes();
    store.begin(outgoing(dir.path(), 5)).unwrap();
    assert!(!changes.has_changed().unwrap());
    store
        .begin(outgoing_with_deadline(dir.path(), 7, Some(200)))
        .unwrap();
    assert!(changes.has_changed().unwrap());
}

#[cfg(unix)]
#[test]
fn failed_durable_intent_does_not_install_or_publish_status() {
    let dir = tempfile::tempdir().unwrap();
    let parent = dir.path().join("profile");
    let moved = dir.path().join("moved");
    let mut store = DeliveryStore::open(&parent, "pw").unwrap();
    let changes = store.subscribe_expiry_changes();
    let tx = outgoing_with_deadline(&parent, 7, Some(200));
    std::fs::rename(&parent, &moved).unwrap();
    assert!(store.begin(tx).is_err());
    assert!(!changes.has_changed().unwrap());
    assert_eq!(store.status(EventId::new([7; 32])), None);
    std::fs::rename(&moved, &parent).unwrap();
    drop(store);
    assert!(
        DeliveryStore::open(&parent, "pw")
            .unwrap()
            .pending_transactions()
            .is_empty()
    );
}

#[test]
fn request_ledger_expires_without_evicting_live_retry_keys() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = DeliveryStore::open(dir.path(), "pw").unwrap();
    let now = super::super::node::now_millis();
    let mut request = RequestRecord {
        request_id: [4; 32],
        digest: [5; 32],
        destination: super::super::MessageDestination::Account("b".repeat(32)),
        message_id: EventId::new([9; 32]),
        accepted_at_ms: now - 8 * 24 * 60 * 60 * 1000,
    };
    store
        .install_record(OutboxRecord::Request(request.clone()))
        .unwrap();
    assert!(store.request(&request.request_id).is_none());
    request.accepted_at_ms = now;
    request.message_id = EventId::new([10; 32]);
    store
        .install_record(OutboxRecord::Request(request.clone()))
        .unwrap();
    assert_eq!(
        store.request(&request.request_id).unwrap().message_id,
        request.message_id
    );
    drop(store);
    let store = DeliveryStore::open(dir.path(), "pw").unwrap();
    assert_eq!(
        store.request(&request.request_id).unwrap().message_id,
        request.message_id
    );
}

#[test]
fn request_ledger_replay_preserves_live_neighbors_after_expired_key_reuse() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = DeliveryStore::open(dir.path(), "pw").unwrap();
    let now = super::super::node::now_millis();
    let expired = RequestRecord {
        request_id: [1; 32],
        digest: [2; 32],
        destination: super::super::MessageDestination::Account("a".repeat(32)),
        message_id: EventId::new([3; 32]),
        accepted_at_ms: now - REQUEST_RETRY_WINDOW_MS,
    };
    let live = RequestRecord {
        request_id: [4; 32],
        accepted_at_ms: now - 1,
        ..expired.clone()
    };
    let reused = RequestRecord {
        message_id: EventId::new([5; 32]),
        accepted_at_ms: now,
        ..expired.clone()
    };
    for record in [expired, live.clone(), reused.clone()] {
        store.install_record(OutboxRecord::Request(record)).unwrap();
    }
    drop(store);
    let store = DeliveryStore::open(dir.path(), "pw").unwrap();
    for expected in [live, reused] {
        assert_eq!(
            store.request(&expected.request_id).unwrap().message_id,
            expected.message_id
        );
    }
    assert_eq!(store.requests.snapshot().len(), 2);
}

#[test]
#[ignore = "local timing evidence for retained request history"]
fn request_ledger_install_cost_at_history_limits() {
    for rows in [10_000u32, 100_000] {
        let dir = tempfile::tempdir().unwrap();
        let mut store = DeliveryStore::open(dir.path(), "pw").unwrap();
        let now = super::super::node::now_millis();
        let mut record = RequestRecord {
            request_id: [0; 32],
            digest: [0; 32],
            destination: super::super::MessageDestination::Account("a".repeat(32)),
            message_id: EventId::new([1; 32]),
            accepted_at_ms: now,
        };
        for index in 0..rows - 1 {
            record.request_id[..4].copy_from_slice(&index.to_be_bytes());
            store
                .apply_record(OutboxRecord::Request(record.clone()))
                .unwrap();
        }
        for expiry_wave in [false, true] {
            record.request_id = [if expiry_wave { 9 } else { 8 }; 32];
            if expiry_wave {
                record.accepted_at_ms += REQUEST_RETRY_WINDOW_MS;
            }
            let started = std::time::Instant::now();
            assert!(!store.request_capacity_exhausted(record.accepted_at_ms));
            store
                .install_record(OutboxRecord::Request(record.clone()))
                .unwrap();
            eprintln!(
                "request rows={rows} expiry_wave={expiry_wave} install={:?}",
                started.elapsed()
            );
            assert_eq!(
                store.requests.snapshot().len(),
                if expiry_wave { 1 } else { rows as usize }
            );
        }
    }
}

#[test]
fn personal_message_without_destinations_does_not_starve_remote_work() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = DeliveryStore::open(dir.path(), "pw").unwrap();
    let personal = personal_message_transaction(dir.path());
    let metadata = match &personal {
        DeliveryTransaction::Outgoing { message, .. } => OutboxRecord::Message(message.clone()),
        _ => unreachable!(),
    };
    store.validate_transaction(&personal).unwrap();
    // Exercise the persisted outbox index directly; WAL recovery has separate
    // Node-level coverage, including live and reopened projection failures.
    store.install_record(metadata).unwrap();
    let remote = outgoing(dir.path(), 8);
    let remote_metadata = metadata_for(&remote).unwrap();
    store.validate_transaction(&remote).unwrap();
    store.install_record(remote_metadata).unwrap();
    assert_eq!(
        store.next_destination(None).unwrap().0,
        EventId::new([8; 32])
    );
    drop(store);
    let mut store = DeliveryStore::open(dir.path(), "pw").unwrap();
    assert_eq!(
        store.next_destination(None).unwrap().0,
        EventId::new([8; 32])
    );
}

#[test]
fn request_ledger_capacity_rejects_before_new_wal_acceptance() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = DeliveryStore::open(dir.path(), "pw").unwrap();
    let now = super::super::node::now_millis();
    let template = RequestRecord {
        request_id: [0; 32],
        digest: [5; 32],
        destination: super::super::MessageDestination::Account("b".repeat(32)),
        message_id: EventId::new([9; 32]),
        accepted_at_ms: now,
    };
    for index in 0u32..100_000 {
        let mut row = template.clone();
        row.request_id[..4].copy_from_slice(&index.to_be_bytes());
        store.apply_record(OutboxRecord::Request(row)).unwrap();
    }
    let transaction = outgoing(dir.path(), 19);
    let request = RequestRecord {
        request_id: [255; 32],
        message_id: transaction.id(),
        ..template
    };
    let error = store
        .begin(DeliveryTransaction::Requested {
            request,
            transaction: Box::new(transaction),
        })
        .unwrap_err();
    assert!(error.to_string().contains("request capacity exhausted"));
    assert!(store.pending_transactions().is_empty());
    assert_eq!(store.requests.snapshot().len(), 100_000);
    assert!(store.request_capacity_exhausted(now + REQUEST_RETRY_WINDOW_MS - 1));
    assert!(!store.request_capacity_exhausted(now + REQUEST_RETRY_WINDOW_MS));
}

#[test]
fn request_envelopes_preserve_legacy_transaction_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let old = outgoing(dir.path(), 21);
    let bytes = bincode::serialize(&old).unwrap();
    assert_eq!(&bytes[..4], &0u32.to_le_bytes());
    let decoded: DeliveryTransaction = bincode::deserialize(&bytes).unwrap();
    assert_eq!(bincode::serialize(&decoded).unwrap(), bytes);
    let incoming = incoming(dir.path());
    let bytes = bincode::serialize(&incoming).unwrap();
    assert_eq!(&bytes[..4], &1u32.to_le_bytes());
    let decoded: DeliveryTransaction = bincode::deserialize(&bytes).unwrap();
    assert_eq!(bincode::serialize(&decoded).unwrap(), bytes);
}

#[test]
fn empty_destinations_remain_invalid_for_remote_messages() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = DeliveryStore::open(dir.path(), "pw").unwrap();
    let mut tx = outgoing(dir.path(), 7);
    if let DeliveryTransaction::Outgoing {
        message, ratchets, ..
    } = &mut tx
    {
        message.destinations.clear();
        ratchets.clear();
    }
    assert!(store.begin(tx).is_err());
    assert!(store.pending_transactions().is_empty());
}

#[test]
fn personal_message_empty_destinations_require_logical_envelope_binding() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = DeliveryStore::open(dir.path(), "pw").unwrap();
    let mut tx = outgoing(dir.path(), 7);
    if let DeliveryTransaction::Outgoing {
        message,
        sent,
        ratchets,
    } = &mut tx
    {
        message.recipient_account = Some(message.sender_account.clone());
        message.conversation = super::super::conversation::account_conversation_id(
            &message.sender_account,
            &message.sender_account,
        );
        message.destinations.clear();
        ratchets.clear();
        sent.conversation = message.conversation;
        sent.plaintext = b"legacy plaintext is not an account envelope".to_vec();
    }
    assert!(store.begin(tx).is_err());
    assert!(store.pending_transactions().is_empty());
}

fn personal_message_transaction(dir: &std::path::Path) -> DeliveryTransaction {
    let mut personal = outgoing(dir, 7);
    if let DeliveryTransaction::Outgoing {
        message,
        sent,
        ratchets,
    } = &mut personal
    {
        message.recipient_account = Some(message.sender_account.clone());
        message.conversation = super::super::conversation::account_conversation_id(
            &message.sender_account,
            &message.sender_account,
        );
        message.destinations.clear();
        ratchets.clear();
        sent.conversation = message.conversation;
        sent.plaintext = DmEnvelope::new(
            message.sender_account.clone(),
            message.sender_account.clone(),
            [7; 32],
            b"note".to_vec(),
        )
        .encode();
    }
    personal
}

#[test]
fn personal_message_failed_wal_append_does_not_accept_work() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = DeliveryStore::open(dir.path(), "pw").unwrap();
    let tx = personal_message_transaction(dir.path());
    store.validate_transaction(&tx).unwrap();
    store.journal.fail_appends_for_test(true).unwrap();
    assert!(store.begin(tx).is_err());
    assert!(store.pending_transactions().is_empty());
    assert_eq!(store.status(EventId::new([7; 32])), None);
    store.journal.fail_appends_for_test(false).unwrap();
    drop(store);
    let store = DeliveryStore::open(dir.path(), "pw").unwrap();
    assert!(store.pending_transactions().is_empty());
    assert_eq!(store.status(EventId::new([7; 32])), None);
}

#[test]
fn personal_message_does_not_consume_remote_delivery_capacity() {
    let dir = tempfile::tempdir().unwrap();
    let limits = DeliveryLimits {
        messages: 0,
        completed: 0,
        outbox_bytes: HEADER_BYTES,
        ..DeliveryLimits::default()
    };
    let mut store = DeliveryStore::open_with_limits(dir.path(), "pw", limits).unwrap();
    let tx = personal_message_transaction(dir.path());
    store
        .begin(tx)
        .expect("local notes do not reserve remote delivery slots or outbox bytes");
    drop(store);
    let store = DeliveryStore::open_with_limits(dir.path(), "pw", limits).unwrap();
    assert_eq!(store.pending_transactions().len(), 1);
}

#[test]
fn personal_message_can_be_saved_with_a_full_remote_delivery_queue() {
    let dir = tempfile::tempdir().unwrap();
    let limits = DeliveryLimits {
        messages: 1,
        ..DeliveryLimits::default()
    };
    let mut store = DeliveryStore::open_with_limits(dir.path(), "pw", limits).unwrap();
    let remote = outgoing(dir.path(), 8);
    store
        .install_record(metadata_for(&remote).unwrap())
        .unwrap();
    let personal = personal_message_transaction(dir.path());
    store
        .begin(personal)
        .expect("a full remote queue must not block local history");
    let mut log = PersistentEventLog::open(&dir.path().join("events"), "pw").unwrap();
    let mut ratchet =
        DmRatchet::new(RatchetSessions::open(&dir.path().join("sessions"), "pw").unwrap());
    let mut sent = SentLog::open(&dir.path().join("sent"), "pw").unwrap();
    let mut received = ReceivedLog::open(&dir.path().join("received"), "pw").unwrap();
    store
        .recover_next(&mut ratchet, &mut log, &mut sent, &mut received)
        .unwrap();
    assert!(store.pending_transactions().is_empty());
    assert_eq!(store.status(EventId::new([7; 32])), None);
    assert_eq!(
        sent.entries(&super::super::conversation::account_conversation_id(
            &"a".repeat(32),
            &"a".repeat(32)
        ))
        .len(),
        1
    );
    assert_eq!(
        store.next_destination(None).unwrap().0,
        EventId::new([8; 32])
    );
    drop(store);
    let mut store = DeliveryStore::open_with_limits(dir.path(), "pw", limits).unwrap();
    assert_eq!(store.status(EventId::new([7; 32])), None);
    assert_eq!(
        store.next_destination(None).unwrap().0,
        EventId::new([8; 32])
    );
}

#[test]
fn pending_personal_message_does_not_reserve_remote_status_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let remote = outgoing(dir.path(), 8);
    let metadata_size =
        bincode::serialized_size(&metadata_for(&remote).unwrap()).unwrap() + FRAME_OVERHEAD;
    let marker_size = bincode::serialized_size(&OutboxRecord::TimedDelivery(
        CompletedDelivery {
            timing: None,
            additional: Vec::new(),
            logical_id: EventId::new([8; 32]),
            conversation: account_conv(),
            wall_clock: 100,
            recipient_account: None,
            remaining: Vec::new(),
        },
        DeliveryTiming {
            confirmed_at: 0,
            receipt_received_at: 0,
        },
    ))
    .unwrap()
        + FRAME_OVERHEAD;
    let cancel_size =
        bincode::serialized_size(&OutboxRecord::Cancel(account_conv(), EventId::new([8; 32])))
            .unwrap()
            + FRAME_OVERHEAD;
    let limits = DeliveryLimits {
        outbox_bytes: HEADER_BYTES + metadata_size + marker_size + cancel_size,
        ..DeliveryLimits::default()
    };
    let mut store = DeliveryStore::open_with_limits(dir.path(), "pw", limits).unwrap();
    store
        .begin(personal_message_transaction(dir.path()))
        .unwrap();
    drop(store);
    let mut store = DeliveryStore::open_with_limits(dir.path(), "pw", limits).unwrap();
    store
        .begin(remote)
        .expect("a pending local projection must not reserve remote status bytes");
    assert_eq!(store.pending_transactions().len(), 2);
}

struct GroupControlFixture {
    dir: tempfile::TempDir,
    owner: DeviceIdentity,
    origin: DeviceIdentity,
    account: crate::identity::account::Account,
    reference: super::OperationReference,
    genesis: Event,
    effect: Event,
}

fn group_control_fixture() -> GroupControlFixture {
    use crate::node::{
        AccountGroupExecution, AccountGroupOperation, AccountGroupOperationId,
        AccountGroupOperationKind, AccountGroupRole, AccountGroupSource, AuthorityExpectation,
        MembershipLifetime,
    };
    use sha2::{Digest, Sha256};
    let dir = tempfile::tempdir().unwrap();
    let owner = DeviceIdentity::generate();
    let origin = DeviceIdentity::generate();
    let account = crate::identity::account::Account::generate();
    let group = ConversationId::new([0x81; 32]);
    let genesis = Event::new(
        &owner,
        group,
        1,
        vec![],
        1,
        1,
        EventKind::MembershipChange,
        crate::channel::ChannelMeta {
            name: "Control WAL before".into(),
            members: vec![owner.public()],
            epoch: 0,
            owner: owner.user_id(),
        }
        .encode(),
    );
    let rename = Event::new(
        &owner,
        group,
        2,
        vec![genesis.id],
        2,
        2,
        EventKind::ChannelRename,
        b"Control WAL after".to_vec(),
    );
    let operation = AccountGroupOperation::Rename {
        name: "Control WAL after".into(),
    };
    let mut digest = Sha256::new();
    digest.update(b"mesh-talk-account-group-operation-body-v1");
    digest.update(group.as_bytes());
    digest.update(serde_json::to_vec(&operation).unwrap());
    let mut reference = super::OperationReference {
        id: AccountGroupOperationId::for_origin(&origin.public(), [0x82; 16]),
        group,
        kind: AccountGroupOperationKind::Rename,
        digest: digest.finalize().into(),
        origin: crate::discovery::Announce::new_with_account(
            &origin,
            &account,
            "Operation origin",
            9,
        ),
        executor: AccountGroupSource {
            device: owner.public(),
            role: AccountGroupRole::Owner,
            lifetime: MembershipLifetime {
                member: owner.public(),
                membership: genesis.id,
                acceptance: None,
            },
            authority: AuthorityExpectation {
                authority: None,
                epoch: 0,
            },
            execution: AccountGroupExecution::Local,
        },
        signature: Vec::new(),
    };
    reference.signature = origin.sign(&reference.message()).to_vec();
    assert!(reference.valid(&account.public().ed25519_pub));
    GroupControlFixture {
        dir,
        owner,
        origin,
        account,
        reference,
        genesis,
        effect: rename,
    }
}

fn group_control_transaction(fixture: &GroupControlFixture, event: Event) -> DeliveryTransaction {
    DeliveryTransaction::GroupRequested {
        operation: fixture.reference.clone(),
        transaction: Box::new(DeliveryTransaction::Requested {
            request: RequestRecord {
                request_id: *fixture.reference.id.as_bytes(),
                digest: fixture.reference.digest,
                destination: crate::node::MessageDestination::Channel(fixture.reference.group),
                message_id: event.id,
                accepted_at_ms: crate::node::node::now_millis(),
            },
            transaction: Box::new(DeliveryTransaction::ChannelControl {
                events: vec![event],
            }),
        }),
    }
}

fn group_control_store(fixture: &GroupControlFixture) -> DeliveryStore {
    let mut store = DeliveryStore::open(fixture.dir.path(), "pw").unwrap();
    store
        .bind_profile(
            &fixture.dir.path().join("events"),
            "pw",
            &fixture.owner.public(),
            &fixture.account.account_id(),
        )
        .unwrap();
    store
}

#[test]
fn typed_rename_control_enters_the_bound_effect_wal() {
    let fixture = group_control_fixture();
    let mut store = group_control_store(&fixture);
    let mut log = PersistentEventLog::open(&fixture.dir.path().join("events"), "pw").unwrap();
    log.append_durable(fixture.genesis.clone()).unwrap();
    store
        .begin(group_control_transaction(&fixture, fixture.effect.clone()))
        .expect("the narrow owner-signed rename batch must have a durable effect WAL");
    assert!(
        log.get(&fixture.effect.id).unwrap().is_none(),
        "WAL admission does not publish the effect"
    );
    assert_eq!(store.pending_transactions()[0].id(), fixture.effect.id);
    drop(store);
    let store = group_control_store(&fixture);
    assert_eq!(store.pending_transactions().len(), 1);
    assert_eq!(store.pending_transactions()[0].id(), fixture.effect.id);
}

#[test]
fn preexisting_group_request_bincode_bytes_remain_compatible() {
    let fixture = group_control_fixture();
    let transaction = group_control_transaction(&fixture, fixture.effect.clone());
    let DeliveryTransaction::GroupRequested {
        operation,
        transaction: inner,
    } = &transaction
    else {
        unreachable!();
    };
    let DeliveryTransaction::Requested {
        request,
        transaction: effect,
    } = inner.as_ref()
    else {
        unreachable!();
    };
    let DeliveryTransaction::ChannelControl { events } = effect.as_ref() else {
        unreachable!();
    };
    // These are the published pre-extension enum discriminants and field
    // sequence, independent of the current DeliveryTransaction serializer.
    let mut legacy = 7u32.to_le_bytes().to_vec();
    legacy.extend(bincode::serialize(operation).unwrap());
    legacy.extend(4u32.to_le_bytes());
    legacy.extend(bincode::serialize(request).unwrap());
    legacy.extend(6u32.to_le_bytes());
    legacy.extend(bincode::serialize(events).unwrap());
    assert_eq!(bincode::serialize(&transaction).unwrap(), legacy);
    let decoded = bincode::deserialize::<DeliveryTransaction>(&legacy).unwrap();
    let mut store = group_control_store(&fixture);
    store.begin(decoded).unwrap();
    drop(store);
    let reopened = group_control_store(&fixture);
    assert_eq!(reopened.pending_transactions().len(), 1);
    assert_eq!(reopened.pending_transactions()[0].id(), fixture.effect.id);
}

#[test]
fn group_control_without_completion_adapter_does_not_install_or_retire() {
    let fixture = group_control_fixture();
    let mut store = group_control_store(&fixture);
    let mut log = PersistentEventLog::open(&fixture.dir.path().join("events"), "pw").unwrap();
    log.append_durable(fixture.genesis.clone()).unwrap();
    store
        .begin(group_control_transaction(&fixture, fixture.effect.clone()))
        .unwrap();
    let mut ratchet =
        DmRatchet::new(RatchetSessions::open(&fixture.dir.path().join("sessions"), "pw").unwrap());
    let mut sent = SentLog::open(&fixture.dir.path().join("sent"), "pw").unwrap();
    let mut received = ReceivedLog::open(&fixture.dir.path().join("received"), "pw").unwrap();
    assert!(
        store
            .recover_next(&mut ratchet, &mut log, &mut sent, &mut received)
            .is_err()
    );
    assert!(log.get(&fixture.effect.id).unwrap().is_none());
    assert_eq!(store.pending_transactions().len(), 1);
    assert!(sent.entries(&fixture.reference.group).is_empty());
}

#[test]
fn failed_group_completion_keeps_exact_effect_for_restart_retry() {
    let fixture = group_control_fixture();
    let mut store = group_control_store(&fixture);
    let mut log = PersistentEventLog::open(&fixture.dir.path().join("events"), "pw").unwrap();
    log.append_durable(fixture.genesis.clone()).unwrap();
    store
        .begin(group_control_transaction(&fixture, fixture.effect.clone()))
        .unwrap();
    let mut ratchet =
        DmRatchet::new(RatchetSessions::open(&fixture.dir.path().join("sessions"), "pw").unwrap());
    let mut sent = SentLog::open(&fixture.dir.path().join("sent"), "pw").unwrap();
    let mut received = ReceivedLog::open(&fixture.dir.path().join("received"), "pw").unwrap();
    let terminal_path = fixture.dir.path().join("source-terminal");
    let (mut terminal, _): (EncryptedRecordLog<Vec<EventId>>, _) =
        EncryptedRecordLog::open(&terminal_path, "pw", b"MTTEST").unwrap();
    terminal.fail_appends_for_test(true).unwrap();
    let mut complete = |reference: &super::OperationReference, events: &[Event]| {
        assert_eq!(reference.id, fixture.reference.id);
        let ids: Vec<_> = events.iter().map(|event| event.id).collect();
        assert_eq!(ids, vec![fixture.effect.id]);
        terminal.append_durable(&ids)
    };
    assert!(
        store
            .recover_next_with_group_operations(
                &mut ratchet,
                &mut log,
                &mut sent,
                &mut received,
                None,
                None,
                Some(&mut complete)
            )
            .is_err()
    );
    assert!(
        log.get(&fixture.effect.id).unwrap().is_some(),
        "the terminal callback runs only after the exact effect is durable"
    );
    assert_eq!(store.pending_transactions().len(), 1);
    assert_eq!(store.pending_transactions()[0].id(), fixture.effect.id);
    assert!(sent.entries(&fixture.reference.group).is_empty());
    drop((store, log, ratchet, sent, received, terminal));
    let mut store = group_control_store(&fixture);
    let mut log = PersistentEventLog::open(&fixture.dir.path().join("events"), "pw").unwrap();
    let mut ratchet =
        DmRatchet::new(RatchetSessions::open(&fixture.dir.path().join("sessions"), "pw").unwrap());
    let mut sent = SentLog::open(&fixture.dir.path().join("sent"), "pw").unwrap();
    let mut received = ReceivedLog::open(&fixture.dir.path().join("received"), "pw").unwrap();
    let (mut terminal, rows): (EncryptedRecordLog<Vec<EventId>>, _) =
        EncryptedRecordLog::open(&terminal_path, "pw", b"MTTEST").unwrap();
    assert!(rows.is_empty());
    let mut complete = |reference: &super::OperationReference, events: &[Event]| {
        assert_eq!(reference.id, fixture.reference.id);
        terminal.append_durable(&events.iter().map(|event| event.id).collect())
    };
    assert_eq!(
        store
            .recover_next_with_group_operations(
                &mut ratchet,
                &mut log,
                &mut sent,
                &mut received,
                None,
                None,
                Some(&mut complete)
            )
            .unwrap(),
        Some(fixture.effect.id)
    );
    assert!(store.pending_transactions().is_empty());
    assert_eq!(
        log.events(&fixture.reference.group)
            .unwrap()
            .iter()
            .filter(|event| event.kind == EventKind::ChannelRename)
            .count(),
        1
    );
    assert_eq!(
        log.next_sequence(
            &fixture.reference.group,
            &crate::eventlog::Author::from_ed25519(fixture.owner.public().ed25519_pub)
        )
        .unwrap(),
        3
    );
    drop(terminal);
    let (_, rows): (EncryptedRecordLog<Vec<EventId>>, _) =
        EncryptedRecordLog::open(&terminal_path, "pw", b"MTTEST").unwrap();
    assert_eq!(rows, vec![vec![fixture.effect.id]]);
}

#[test]
fn group_control_rejects_wrong_kind_binding_and_malformed_name() {
    let fixture = group_control_fixture();
    let mut store = group_control_store(&fixture);
    for count in [0, 2] {
        let mut transaction = group_control_transaction(&fixture, fixture.effect.clone());
        if let DeliveryTransaction::GroupRequested { transaction, .. } = &mut transaction
            && let DeliveryTransaction::Requested { transaction, .. } = transaction.as_mut()
            && let DeliveryTransaction::ChannelControl { events } = transaction.as_mut()
        {
            *events = vec![fixture.effect.clone(); count];
        }
        assert!(store.begin(transaction).is_err());
    }
    let other = DeviceIdentity::generate();
    let group = fixture.reference.group;
    let invalid_events = [
        Event::new(
            &fixture.owner,
            group,
            2,
            vec![fixture.genesis.id],
            2,
            2,
            EventKind::ChannelLeave,
            Vec::new(),
        ),
        Event::new(
            &other,
            group,
            2,
            vec![fixture.genesis.id],
            2,
            2,
            EventKind::ChannelRename,
            b"Control WAL after".to_vec(),
        ),
        Event::new(
            &fixture.owner,
            ConversationId::new([0x84; 32]),
            2,
            vec![],
            2,
            2,
            EventKind::ChannelRename,
            b"Control WAL after".to_vec(),
        ),
        Event::new(
            &fixture.owner,
            group,
            2,
            vec![fixture.genesis.id],
            2,
            2,
            EventKind::ChannelRename,
            b"  ".to_vec(),
        ),
        Event::new(
            &fixture.owner,
            group,
            2,
            vec![fixture.genesis.id],
            2,
            2,
            EventKind::ChannelRename,
            b" padded ".to_vec(),
        ),
        Event::new(
            &fixture.owner,
            group,
            2,
            vec![fixture.genesis.id],
            2,
            2,
            EventKind::ChannelRename,
            vec![0xff],
        ),
        Event::new(
            &fixture.owner,
            group,
            2,
            vec![fixture.genesis.id],
            2,
            2,
            EventKind::ChannelRename,
            vec![b'a'; 16 * 1024 + 1],
        ),
    ];
    let wrong_name = Event::new(
        &fixture.owner,
        group,
        2,
        vec![fixture.genesis.id],
        2,
        2,
        EventKind::ChannelRename,
        b"A different valid name".to_vec(),
    );
    assert!(
        store
            .begin(group_control_transaction(&fixture, wrong_name))
            .is_err()
    );
    let mut wrong_source = group_control_transaction(&fixture, fixture.effect.clone());
    if let DeliveryTransaction::GroupRequested { operation, .. } = &mut wrong_source {
        operation.executor.device.x25519_pub[0] ^= 1;
        operation.signature = fixture.origin.sign(&operation.message()).to_vec();
        assert!(operation.valid(&fixture.account.public().ed25519_pub));
    }
    assert!(store.begin(wrong_source).is_err());
    let other_account = crate::identity::account::Account::generate();
    let mut wrong_account = group_control_transaction(&fixture, fixture.effect.clone());
    if let DeliveryTransaction::GroupRequested { operation, .. } = &mut wrong_account {
        operation.origin = crate::discovery::Announce::new_with_account(
            &fixture.origin,
            &other_account,
            "Other account",
            9,
        );
        operation.signature = fixture.origin.sign(&operation.message()).to_vec();
        assert!(operation.valid(&other_account.public().ed25519_pub));
    }
    assert!(store.begin(wrong_account).is_err());
    for event in invalid_events {
        assert!(
            store
                .begin(group_control_transaction(&fixture, event))
                .is_err()
        );
    }
    assert!(
        store
            .begin(DeliveryTransaction::ChannelControl {
                events: vec![fixture.effect.clone()]
            })
            .is_err()
    );
    assert!(store.pending_transactions().is_empty());
}

#[test]
fn group_control_rejects_a_different_inner_logical_operation_id() {
    let fixture = group_control_fixture();
    let mut store = group_control_store(&fixture);
    let mut transaction = group_control_transaction(&fixture, fixture.effect.clone());
    if let DeliveryTransaction::GroupRequested { transaction, .. } = &mut transaction
        && let DeliveryTransaction::Requested { request, .. } = transaction.as_mut()
    {
        request.request_id = [0xfe; 32];
    }
    assert!(
        store.begin(transaction).is_err(),
        "the exact original logical ID must bind both durable request owners"
    );
    assert!(store.pending_transactions().is_empty());
}

fn simple_control_fixture(
    operation: crate::node::AccountGroupOperation,
    kind: EventKind,
    payload: Vec<u8>,
) -> GroupControlFixture {
    let mut fixture = group_control_fixture();
    fixture.reference.kind = operation.kind();
    fixture.reference.digest = crate::node::account_group::operations::journal::operation_digest(
        fixture.reference.group,
        &operation,
    );
    fixture.reference.signature = fixture.origin.sign(&fixture.reference.message()).to_vec();
    assert!(
        fixture
            .reference
            .valid(&fixture.account.public().ed25519_pub)
    );
    fixture.effect = Event::new(
        &fixture.owner,
        fixture.reference.group,
        2,
        vec![fixture.genesis.id],
        2,
        2,
        kind,
        payload,
    );
    fixture
}

#[test]
fn typed_history_policy_control_enters_the_bound_effect_wal() {
    let policy = crate::channel::HistoryPolicy::LastTen;
    let fixture = simple_control_fixture(
        crate::node::AccountGroupOperation::SetHistoryPolicy { policy },
        EventKind::ChannelHistoryPolicy,
        crate::node::join_history::encode_policy(policy),
    );
    let mut store = group_control_store(&fixture);
    store
        .begin(group_control_transaction(&fixture, fixture.effect.clone()))
        .expect("a signed exact history-policy effect must enter its bound recovery WAL");
    drop(store);
    assert_eq!(
        group_control_store(&fixture).pending_transactions().len(),
        1
    );
}

#[test]
fn typed_dissolve_control_enters_the_bound_effect_wal() {
    let fixture = simple_control_fixture(
        crate::node::AccountGroupOperation::Dissolve,
        EventKind::ChannelDissolve,
        Vec::new(),
    );
    let mut store = group_control_store(&fixture);
    store
        .begin(group_control_transaction(&fixture, fixture.effect.clone()))
        .expect("a signed exact dissolution effect must enter its bound recovery WAL");
    drop(store);
    assert_eq!(
        group_control_store(&fixture).pending_transactions().len(),
        1
    );
}

#[test]
fn group_control_rejects_malformed_policy_and_nonempty_dissolution() {
    let policy = crate::channel::HistoryPolicy::LastTen;
    let canonical = crate::node::join_history::encode_policy(policy);
    let mut trailing = canonical.clone();
    trailing.push(0);
    for payload in [Vec::new(), vec![0xff; 4], trailing] {
        let fixture = simple_control_fixture(
            crate::node::AccountGroupOperation::SetHistoryPolicy { policy },
            EventKind::ChannelHistoryPolicy,
            payload,
        );
        let mut store = group_control_store(&fixture);
        assert!(
            store
                .begin(group_control_transaction(&fixture, fixture.effect.clone()))
                .is_err()
        );
        assert!(store.pending_transactions().is_empty());
    }
    let fixture = simple_control_fixture(
        crate::node::AccountGroupOperation::Dissolve,
        EventKind::ChannelDissolve,
        vec![0],
    );
    let mut store = group_control_store(&fixture);
    assert!(
        store
            .begin(group_control_transaction(&fixture, fixture.effect.clone()))
            .is_err()
    );
    assert!(store.pending_transactions().is_empty());
}

#[test]
fn group_control_rejects_valid_payload_bound_to_another_kind_or_digest() {
    let policy = crate::channel::HistoryPolicy::LastTen;
    for operation in [
        crate::node::AccountGroupOperation::Dissolve,
        crate::node::AccountGroupOperation::SetHistoryPolicy {
            policy: crate::channel::HistoryPolicy::default(),
        },
    ] {
        let fixture = simple_control_fixture(
            operation,
            EventKind::ChannelHistoryPolicy,
            crate::node::join_history::encode_policy(policy),
        );
        let mut store = group_control_store(&fixture);
        assert!(
            store
                .begin(group_control_transaction(&fixture, fixture.effect.clone()))
                .is_err()
        );
        assert!(store.pending_transactions().is_empty());
    }
}

#[test]
fn group_control_requires_exact_original_request_wrappers() {
    let fixture = group_control_fixture();
    let canonical = || group_control_transaction(&fixture, fixture.effect.clone());
    let DeliveryTransaction::GroupRequested {
        operation,
        transaction,
    } = canonical()
    else {
        unreachable!()
    };
    let DeliveryTransaction::Requested {
        request,
        transaction: body,
    } = *transaction
    else {
        unreachable!()
    };
    let malformed = [
        DeliveryTransaction::Requested {
            request: request.clone(),
            transaction: Box::new(DeliveryTransaction::GroupRequested {
                operation: operation.clone(),
                transaction: body,
            }),
        },
        DeliveryTransaction::GroupRequested {
            operation: operation.clone(),
            transaction: Box::new(DeliveryTransaction::ChannelControl {
                events: vec![fixture.effect.clone()],
            }),
        },
        DeliveryTransaction::GroupRequested {
            operation,
            transaction: Box::new(canonical()),
        },
        DeliveryTransaction::GroupRequested {
            operation: fixture.reference.clone(),
            transaction: Box::new(DeliveryTransaction::Requested {
                request: request.clone(),
                transaction: Box::new(DeliveryTransaction::Requested {
                    request,
                    transaction: Box::new(DeliveryTransaction::ChannelControl {
                        events: vec![fixture.effect.clone()],
                    }),
                }),
            }),
        },
    ];
    let mut store = group_control_store(&fixture);
    for transaction in malformed {
        assert!(store.begin(transaction).is_err());
        assert!(store.pending_transactions().is_empty());
    }
}

#[test]
fn duplicate_group_file_reservation_does_not_resync_confirmed_outbox() {
    use crate::storage::record_log::sync_observations;
    let directory = tempfile::tempdir().unwrap();
    let source = DeviceIdentity::generate();
    let account = crate::identity::account::Account::generate();
    let card = FileCard {
        id: EventId::new([71; 32]),
        conversation: ConversationId::new([72; 32]),
        wall_clock: 1,
        file_conversation: ConversationId::new([73; 32]),
        final_chunk: None,
        chunk_count: 1,
        transfer_mode: crate::file::TransferMode::Encrypted,
        destinations: vec![],
        completion_binding: Some(FileCompletionBinding {
            source: source.public(),
            certificate: Some(account.certify(&source.public().ed25519_pub)),
            owner_account: account.account_id(),
        }),
    };
    let mut store =
        DeliveryStore::open_with_limits(directory.path(), "pw", DeliveryLimits::default()).unwrap();
    store.retain_incoming_group_file(card.clone()).unwrap();
    let records = store.outbox_records;
    let validations = store.record_validations.get();
    sync_observations::reset();
    for _ in 0..4 {
        store.retain_incoming_group_file(card.clone()).unwrap();
    }
    assert_eq!(store.outbox_records, records);
    assert_eq!(
        store.record_validations.get(),
        validations,
        "an identical durable file card must not revalidate its immutable certificate"
    );
    assert!(store.file_card(card.id) == Some(&card));
    assert_eq!(
        sync_observations::counts(),
        (0, 0),
        "an already durable immutable reservation must not flush its outbox again"
    );
    drop(store);
    let mut store =
        DeliveryStore::open_with_limits(directory.path(), "pw", DeliveryLimits::default()).unwrap();
    assert!(store.file_card(card.id) == Some(&card));
    let validations = store.record_validations.get();
    store.retain_incoming_group_file(card.clone()).unwrap();
    assert_eq!(store.record_validations.get(), validations);

    let mut conflicting = card.clone();
    conflicting
        .completion_binding
        .as_mut()
        .unwrap()
        .certificate
        .as_mut()
        .unwrap()
        .signature[0] ^= 1;
    assert!(
        store
            .retain_incoming_group_file(conflicting.clone())
            .is_err()
    );
    assert!(store.file_card(card.id) == Some(&card));

    // Equality must not grant a different immutable card the original's proof.
    conflicting.id = EventId::new([74; 32]);
    assert!(store.retain_incoming_group_file(conflicting).is_err());
    assert_eq!(store.file_cards().count(), 1);
    store.erase_file(card.conversation, card.id).unwrap();
    assert!(store.retain_incoming_group_file(card).is_err());
}

#[tokio::test]
async fn retained_receipt_waits_for_original_then_authenticates_again() {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    let f = super::super::delivery_runtime_tests::ReceiptRetirementFixture::new(false).await;
    let dir = tempfile::tempdir().unwrap();
    let message = {
        let mut store = f.sender.delivery.lock().unwrap();
        let message = store.message(f.logical).unwrap().clone();
        *store = DeliveryStore::open(dir.path(), "pw").unwrap();
        message
    };
    f.sender
        .log
        .lock()
        .unwrap()
        .append_durable(f.receipt.clone())
        .unwrap();
    let opens = Arc::new(AtomicUsize::new(0));
    let count = opens.clone();
    *f.sender.account_client_test_hook.lock().unwrap() = Some(Arc::new(move |_, phase| {
        if phase == "delivery_receipt_open" {
            count.fetch_add(1, Ordering::SeqCst);
        }
    }));
    for _ in 0..4 {
        f.sender.emit_new_messages(f.receipt.conversation_id);
    }
    assert_eq!(opens.load(Ordering::SeqCst), 1);
    assert_eq!(f.pending(), vec![f.receipt.id]);
    assert_eq!(f.sender.delivery_status(f.logical), None);
    f.sender
        .delivery
        .lock()
        .unwrap()
        .install_record(OutboxRecord::Message(message))
        .unwrap();
    f.sender.emit_new_messages(f.receipt.conversation_id);
    assert_eq!(opens.load(Ordering::SeqCst), 2);
    assert!(f.pending().is_empty());
    assert_eq!(
        f.sender.delivery_status(f.logical),
        Some(DeliveryStatus::Delivered)
    );
}

#[test]
fn legacy_file_cards_reopen_without_rewriting_the_outbox() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("delivery-outbox.log");
    let peer = DeviceIdentity::generate();
    let dest = FileDestination {
        binding: DeliveryReference {
            device: peer.public(),
            account: None,
            event_id: EventId::new([3; 32]),
            receipt_eligible: true,
        },
        active: true,
    };
    // Frozen pre-transfer-mode bincode layout, including the outbox enum tag.
    let legacy = (
        7u32,
        EventId::new([1; 32]),
        ConversationId::new([2; 32]),
        1u64,
        ConversationId::new([4; 32]),
        Some(EventId::new([5; 32])),
        1u32,
        vec![dest.clone()],
        None::<FileCompletionBinding>,
    );
    let mut log = EncryptedRecordLog::open(&path, "pw", OUTBOX_MAGIC)
        .unwrap()
        .0;
    log.append_durable(&legacy).unwrap();
    drop(log);
    let before = std::fs::read(&path).unwrap();
    let store =
        DeliveryStore::open_with_limits(dir.path(), "pw", DeliveryLimits::default()).unwrap();
    let file = &store.files[&legacy.1];
    assert!(file.transfer_mode.is_encrypted());
    assert!(file.destinations == [dest]);
    assert_eq!(std::fs::read(&path).unwrap(), before);

    // A normal append must coexist with the old frame without a bulk migration.
    let mut direct = file.clone();
    direct.id = EventId::new([6; 32]);
    direct.file_conversation = ConversationId::new([7; 32]);
    direct.destinations[0].binding.event_id = EventId::new([8; 32]);
    direct.final_chunk = None;
    direct.transfer_mode = crate::file::TransferMode::PlainTcp;
    let mut store = store;
    store
        .install_record(OutboxRecord::FileCard(direct.clone()))
        .unwrap();
    drop(store);
    let mixed = std::fs::read(&path).unwrap();
    assert!(mixed.starts_with(&before));
    let store = DeliveryStore::open(dir.path(), "pw").unwrap();
    assert!(store.files[&legacy.1].transfer_mode.is_encrypted());
    assert!(store.files[&direct.id] == direct);
    assert_eq!(std::fs::read(&path).unwrap(), mixed);
}

#[test]
fn file_card_compatibility_preserves_modes_and_rejects_malformed_suffixes() {
    use crate::file::TransferMode;
    let source = DeviceIdentity::generate();
    let account = crate::identity::account::Account::generate();
    let mut card = FileCard {
        id: EventId::new([21; 32]),
        conversation: ConversationId::new([22; 32]),
        wall_clock: 1,
        file_conversation: ConversationId::new([23; 32]),
        final_chunk: None,
        chunk_count: 1,
        transfer_mode: TransferMode::Encrypted,
        destinations: vec![],
        completion_binding: Some(FileCompletionBinding {
            source: source.public(),
            certificate: Some(account.certify(&source.public().ed25519_pub)),
            owner_account: account.account_id(),
        }),
    };
    let header = (
        card.id,
        card.conversation,
        card.wall_clock,
        card.file_conversation,
        card.final_chunk,
        card.chunk_count,
    );
    let legacy =
        bincode::serialize(&(header, &card.destinations, &card.completion_binding)).unwrap();
    assert!(bincode::deserialize::<FileCard>(&legacy).unwrap() == card);
    for mode in [
        TransferMode::Encrypted,
        TransferMode::Raw,
        TransferMode::PlainTcp,
    ] {
        card.transfer_mode = mode;
        let mut bytes = bincode::serialize(&card).unwrap();
        assert!(bincode::deserialize::<FileCard>(&bytes).unwrap() == card);
        assert!(bincode::deserialize::<FileCard>(&bytes[..bytes.len() - 1]).is_err());
        bytes.push(0);
        assert!(bincode::deserialize::<FileCard>(&bytes).is_err());
    }
    let invalid =
        bincode::serialize(&(header, 42u32, &card.destinations, &card.completion_binding)).unwrap();
    assert!(bincode::deserialize::<FileCard>(&invalid).is_err());
}

#[test]
fn legacy_manifest_in_transaction_keeps_completion_binding() {
    let source = DeviceIdentity::generate();
    let conversation = ConversationId::new([51; 32]);
    let event = Event::new(
        &source,
        conversation,
        1,
        vec![],
        1,
        1,
        EventKind::FileManifest,
        vec![],
    );
    let received = ReceivedEntry {
        event_id: event.id,
        conversation,
        from: source.user_id(),
        wall_clock: 1,
        plaintext: vec![],
    };
    let binding = Some(FileCompletionBinding {
        source: source.public(),
        certificate: None,
        owner_account: "a".repeat(32),
    });
    let legacy = (
        event.id,
        conversation,
        1u64,
        ConversationId::new([53; 32]),
        None::<EventId>,
        1u32,
        Vec::<FileDestination>::new(),
        &binding,
    );
    // IncomingManifest is variant 3.
    let bytes = bincode::serialize(&(
        3u32,
        source.public(),
        &event,
        received,
        None::<ReceiptDelivery>,
        legacy,
    ))
    .unwrap();
    let tx: DeliveryTransaction = bincode::deserialize(&bytes).unwrap();
    let DeliveryTransaction::IncomingManifest { file, .. } = tx else {
        panic!("wrong transaction")
    };
    assert!(file.transfer_mode.is_encrypted());
    assert!(file.completion_binding == binding);
}
