use super::*;
use crate::{
    channel::ChannelMeta,
    eventlog::{event::EventKind, persist::PersistentEventLog},
    identity::{account::Account, device::DeviceIdentity},
    node::{
        received_log::ReceivedEntry,
        received_store::ReceivedStore,
        reception_effects::{ArrivalKind, ReceptionEffects, ReceptionMetadata},
    },
    storage::profile::ProfileStorageLease,
};

#[test]
fn metadata_page_skips_unrelated_conversations() {
    use rusqlite::StatementStatus;

    let fixture = Fixture::new(0);
    fixture.project();
    let db = fixture.store.profile.database();
    db.transaction(|c| {
        let updated = c.execute(
            "UPDATE channel_current SET known_local=0 WHERE channel=?1",
            [fixture.channel.as_bytes().as_slice()],
        )?;
        assert_eq!(updated, 1);
        let mut insert = c.prepare(
            "INSERT INTO event_conversations(domain,conversation,revision,event_count,
             stored_bytes,max_lamport,v2_count,v3_count,v4_count)
             VALUES (?1,?2,0,0,0,zeroblob(8),0,0,0)",
        )?;
        for n in 0..2048u64 {
            let mut id = [0u8; 32];
            id[24..].copy_from_slice(&n.to_be_bytes());
            insert.execute(params![b"MeshPartEventsV1".as_slice(), id.as_slice()])?;
        }
        Ok(())
    })
    .unwrap();

    for after in [None, Some(fixture.channel)] {
        let page = fixture.store.metadata_page(after, false).unwrap();
        let ids: Vec<_> = page.iter().map(ChannelState::id).collect();
        if after.is_none() {
            assert_eq!(ids, [fixture.channel]);
        } else {
            assert!(ids.is_empty());
        }
        db.read(|c| {
            let stmt = c.prepare_cached(METADATA_PAGE)?;
            assert!(stmt.reset_status(StatementStatus::VmStep) < 200);
            assert_eq!(stmt.reset_status(StatementStatus::Sort), 0);
            Ok(())
        })
        .unwrap();
    }
}

#[test]
fn archived_metadata_short_tail_needs_no_empty_query() {
    use rusqlite::StatementStatus;

    let fixture = Fixture::new(0);
    let store = &fixture.store;
    let db = store.profile.database();
    let runs = || {
        db.read(|c| {
            Ok(c.prepare_cached(METADATA_PAGE)?
                .reset_status(StatementStatus::Run))
        })
        .unwrap()
    };
    let sender = fixture.sender.public();
    let mut expected = Vec::new();
    for (count, queries) in [(0, 1), (1, 1), (32, 2), (33, 2)] {
        db.transaction(|c| {
            while expected.len() < count {
                let id = ConversationId::new([128 + expected.len() as u8; 32]);
                c.execute(
                    "INSERT INTO event_conversations(domain,conversation,revision,event_count,
                     stored_bytes,max_lamport,v2_count,v3_count,v4_count)
                     VALUES (?1,?2,0,0,0,zeroblob(8),0,0,0)",
                    params![b"MeshPartEventsV1".as_slice(), id.as_bytes().as_slice()],
                )?;
                let state = ChannelState::from_meta(
                    id,
                    ChannelMeta {
                        name: "archive".into(),
                        members: vec![sender.clone()],
                        epoch: 0,
                        owner: sender.user_id(),
                    },
                );
                ChannelCheckpointStore::install_current_on(
                    c,
                    &state,
                    [1; 16],
                    0,
                    0,
                    &store.account,
                    false,
                )?;
                expected.push(id);
            }
            Ok(())
        })
        .unwrap();
        runs();
        let mut ids = Vec::new();
        store
            .visit_archived_metadata(|state| ids.push(state.id()))
            .unwrap();
        assert_eq!(ids, expected);
        assert_eq!(runs(), queries, "archive length {count}");
    }
}

pub(super) struct Fixture {
    _directory: tempfile::TempDir,
    pub(super) me: DeviceIdentity,
    sender: DeviceIdentity,
    account: Account,
    pub(super) store: ChannelCheckpointStore,
    pub(super) log: PersistentEventLog,
    received: ReceivedStore,
    pub(super) channel: ConversationId,
    genesis: EventId,
    messages: Vec<Event>,
}
impl Fixture {
    pub(super) fn new(count: usize) -> Self {
        Self::with_ciphertext(count, |_, bytes| bytes)
    }
    fn with_ciphertext(count: usize, transform: impl FnMut(usize, Vec<u8>) -> Vec<u8>) -> Self {
        Self::with_payload_size(count, 0, transform)
    }
    fn with_payload_size(
        count: usize,
        body_len: usize,
        transform: impl FnMut(usize, Vec<u8>) -> Vec<u8>,
    ) -> Self {
        Self::with_payload_size_membership(count, body_len, transform, true)
    }
    fn with_payload_size_membership(
        count: usize,
        body_len: usize,
        mut transform: impl FnMut(usize, Vec<u8>) -> Vec<u8>,
        include_local: bool,
    ) -> Self {
        let directory = tempfile::tempdir().unwrap();
        let me = DeviceIdentity::generate();
        let sender = DeviceIdentity::generate();
        let account = Account::generate();
        let profile = ProfileStorage::open_participant(
            ProfileStorageLease::acquire(directory.path()).unwrap(),
            &me.public(),
            &account.public(),
            &directory.path().join("messages.log"),
            &directory.path().join("sent.log"),
            "pw",
        )
        .unwrap();
        profile.complete_participant("pw", None).unwrap();
        let log = PersistentEventLog::open_profile(profile.clone(), "pw").unwrap();
        let received = ReceivedStore::from_profile(
            profile.clone(),
            &directory.path().join("received.log"),
            "pw",
        )
        .unwrap();
        ReceptionEffects::open(profile.clone()).unwrap();
        let store = ChannelCheckpointStore::open(profile).unwrap();
        let repository = log.repository().unwrap();
        repository.initialize_ancestry().unwrap();
        let channel = ConversationId::new([17; 32]);
        let meta = ChannelMeta {
            name: "checkpoint".into(),
            members: if include_local {
                vec![sender.public(), me.public()]
            } else {
                vec![sender.public()]
            },
            epoch: 0,
            owner: sender.public().user_id(),
        };
        let genesis = Event::new(
            &sender,
            channel,
            1,
            vec![],
            1,
            1,
            EventKind::MembershipChange,
            meta.encode(),
        );
        repository.append(&genesis).unwrap();
        let mut state = ChannelState::from_meta(channel, meta.clone());
        state.set_identity(sender.public().user_id());
        let keys = crate::node::channel::seal_keys_for(
            &sender,
            &meta.members,
            &state.my_sender_distribution(),
            0,
        )
        .unwrap();
        let rotation = Event::new(
            &sender,
            channel,
            2,
            vec![genesis.id],
            2,
            2,
            EventKind::KeyRotation,
            keys.encode(),
        );
        repository.append(&rotation).unwrap();
        let mut parent = rotation.id;
        let mut messages = Vec::new();
        for n in 0..count {
            let body = if body_len == 0 {
                format!("message {n}").into_bytes()
            } else {
                vec![42; body_len]
            };
            let event = Event::new(
                &sender,
                channel,
                n as u64 + 3,
                vec![parent],
                n as u64 + 3,
                n as u64 + 3,
                EventKind::Message,
                transform(n, state.seal_sender_message(&body).unwrap()),
            );
            repository.append(&event).unwrap();
            parent = event.id;
            messages.push(event);
        }
        Self {
            _directory: directory,
            me,
            sender,
            account,
            store,
            log,
            received,
            channel,
            genesis: genesis.id,
            messages,
        }
    }
    pub(super) fn project(&self) {
        // Projection now admits one canonical header per turn. The receive-gap
        // fixture intentionally exceeds MAX_SKIP, so setup's progress guard
        // must scale with its signed rows rather than assuming batched replay.
        let turn_limit = 1024 + 4 * (self.messages.len() + 2);
        let mut turns = 0;
        while !self
            .store
            .project_step(self.log.repository().unwrap(), &self.me, self.channel)
            .unwrap()
        {
            turns += 1;
            assert!(turns < turn_limit, "channel fixture projection stalled");
        }
    }
    fn row(&self, index: usize, prepared: &PreparedChannelReceive) -> ReceivedEntry {
        ReceivedEntry {
            event_id: self.messages[index].id,
            conversation: self.channel,
            from: self.sender.public().user_id(),
            wall_clock: self.messages[index].wall_clock,
            plaintext: prepared.plaintext().to_vec(),
        }
    }
}

#[test]
fn channel_warm_open_does_not_rewrite_already_retired_query_index() {
    let fixture = Fixture::new(1);
    let profile = fixture.store.profile.clone();
    profile
        .database()
        .transaction(|c| {
            for index in 0..1025u64 {
                let mut job = [0; 16];
                job[..8].copy_from_slice(&index.to_le_bytes());
                c.execute(
                    "INSERT INTO channel_projection_queries VALUES(?1,?2,?3)",
                    params![
                        job.as_slice(),
                        fixture.channel.as_bytes().as_slice(),
                        i64::from(index != 1024)
                    ],
                )?;
            }
            Ok(())
        })
        .unwrap();
    let warm = ChannelCheckpointStore::open(profile.clone()).unwrap();
    assert_eq!(
        profile
            .database()
            .read(|c| Ok(c.query_row(
                "SELECT count(*) FROM channel_projection_queries WHERE retired=1",
                [],
                |r| r.get::<_, i64>(0)
            )?))
            .unwrap(),
        1025,
        "opening still retires abandoned runtime queries"
    );
    let before = profile.database().main_write_stamp().unwrap().unwrap();
    let changes = profile.database().read(|c| Ok(c.total_changes())).unwrap();
    let again = ChannelCheckpointStore::open(profile.clone()).unwrap();
    assert_eq!(
        profile.database().read(|c| Ok(c.total_changes())).unwrap(),
        changes,
        "already-retired rows must not be matched by another initialization"
    );
    assert!(
        before.unchanged_since(&profile.database().main_write_stamp().unwrap().unwrap()),
        "warm validation must not dirty the retired/job index"
    );
    drop((warm, again));
}

#[test]
fn channel_completed_query_drop_does_not_rewrite_retirement() {
    let fixture = Fixture::new(1);
    fixture.project();
    let source = fixture
        .store
        .source_binding(fixture.channel)
        .unwrap()
        .unwrap();
    let query = fixture.store.start_decision_query(&source).unwrap();
    // Completion can retire the persisted row before its final runtime lease
    // drops. Releasing that lease is not another logical state transition.
    let db = fixture.store.profile.database();
    db.transaction(|c| {
        c.execute(
            "UPDATE channel_projection_queries SET retired=1 WHERE job=?1",
            [query.job().as_slice()],
        )?;
        Ok(())
    })
    .unwrap();
    let before = db.main_write_stamp().unwrap().unwrap();
    let changes = db.read(|c| Ok(c.total_changes())).unwrap();
    drop(query);
    assert_eq!(db.read(|c| Ok(c.total_changes())).unwrap(), changes);
    assert!(
        before.unchanged_since(&db.main_write_stamp().unwrap().unwrap()),
        "dropping already-completed query facts must not rewrite their indexed status"
    );
}

#[test]
fn channel_indexed_authority_tail_and_warm_turns_read_no_historical_bodies() {
    for count in [8, 256] {
        let fixture = Fixture::new(count);
        let db = fixture.store.profile.database();
        db.transaction(|c| {
            c.execute_batch(
                "CREATE TEMP TABLE predicate_writes(n INTEGER);
                INSERT INTO predicate_writes VALUES(0);
                CREATE TEMP TRIGGER count_predicates AFTER INSERT ON channel_decision_answers
                BEGIN UPDATE predicate_writes SET n=n+1; END;",
            )?;
            Ok(())
        })
        .unwrap();
        fixture.project();
        let writes: i64 = db
            .read(|c| Ok(c.query_row("SELECT n FROM predicate_writes", [], |r| r.get(0))?))
            .unwrap();
        assert_eq!(
            writes, 0,
            "single-turn channel predicates need no persisted answers"
        );
        let repository = fixture.log.repository().unwrap();
        // Genesis and initial rotation are the only decoded bodies, regardless
        // of history length. Header admission does not fetch message ciphertext.
        assert_eq!(repository.body_read_counts(), (2, 2));
        let Ok(page) = fixture.store.current_page(None) else {
            panic!("current channel page must be readable");
        };
        let Some(state) = page.into_iter().next() else {
            panic!("current channel page must contain the selected channel");
        };
        assert!(
            state.name() == "checkpoint",
            "current channel name must match"
        );
        assert!(state.is_member(&fixture.me.public().user_id()));
        let warm = ChannelCheckpointStore::open(fixture.store.profile.clone()).unwrap();
        for _ in 0..4 {
            assert!(
                warm.project_step(repository, &fixture.me, fixture.channel)
                    .unwrap()
            );
        }
        assert_eq!(repository.body_read_counts(), (2, 2));
        let last = fixture.messages.last().unwrap();
        let event = Event::new(
            &fixture.sender,
            fixture.channel,
            count as u64 + 3,
            vec![last.id],
            count as u64 + 3,
            count as u64 + 3,
            EventKind::Message,
            vec![1],
        );
        repository.append(&event).unwrap();
        fixture.project();
        assert_eq!(repository.body_read_counts(), (2, 2));
    }
}

#[test]
fn channel_checkpoint_transaction_rollback_preserves_key_body_and_receipt_eligibility() {
    let mut fixture = Fixture::new(3);
    fixture.project();
    let prepared = fixture
        .store
        .prepare_receive(&fixture.messages[0])
        .unwrap()
        .unwrap();
    let row = fixture.row(0, &prepared);
    let metadata = ReceptionMetadata {
        from_device: fixture.sender.public().user_id(),
        received_at: 88,
        arrival_kind: ArrivalKind::Live,
        own_device: false,
        batch_id: None,
        batch_complete: true,
        batch_size: 1,
        reception_only: false,
    };
    let failed: Result<(), LogError> = fixture.store.profile.database().transaction(|c| {
        assert!(ChannelCheckpointStore::install_receive_on(c, &prepared)?);
        assert!(ReceivedStore::install_channel_on(c, &row, Some(&metadata))?);
        Err(invalid("injected rollback after all channel writes"))
    });
    assert!(failed.is_err());
    assert!(fixture.received.entry(row.event_id).unwrap().is_none());
    let retry = fixture
        .store
        .prepare_receive(&fixture.messages[0])
        .unwrap()
        .unwrap();
    assert_eq!(retry.plaintext(), prepared.plaintext());
    assert!(
        fixture
            .store
            .commit_message(&retry, &mut fixture.received, &row, Some(&metadata))
            .unwrap()
    );
    assert!(
        !fixture
            .store
            .commit_message(&retry, &mut fixture.received, &row, Some(&metadata))
            .unwrap()
    );
    assert!(
        fixture
            .store
            .prepare_receive(&fixture.messages[0])
            .unwrap()
            .is_none()
    );
    assert_eq!(
        fixture
            .received
            .entry(row.event_id)
            .unwrap()
            .unwrap()
            .plaintext,
        row.plaintext
    );
}

#[test]
fn channel_late_control_generation_preserves_consumed_holes_and_rejects_old_candidate() {
    let mut fixture = Fixture::new(3);
    fixture.project();
    let first = fixture
        .store
        .prepare_receive(&fixture.messages[0])
        .unwrap()
        .unwrap();
    let row = fixture.row(0, &first);
    fixture
        .store
        .commit_message(&first, &mut fixture.received, &row, None)
        .unwrap();
    let stale = fixture
        .store
        .prepare_receive(&fixture.messages[2])
        .unwrap()
        .unwrap();
    let rename = Event::new(
        &fixture.sender,
        fixture.channel,
        1000,
        vec![fixture.genesis],
        2,
        2,
        EventKind::ChannelRename,
        b"renamed".to_vec(),
    );
    fixture.log.repository().unwrap().append(&rename).unwrap();
    let row = fixture.row(2, &stale);
    assert!(matches!(
        fixture
            .store
            .commit_message(&stale, &mut fixture.received, &row, None),
        Err(LogError::StaleCursor)
    ));
    fixture.project();
    assert_eq!(
        fixture.store.current_page(None).unwrap()[0].name(),
        "renamed"
    );
    assert!(
        fixture
            .store
            .prepare_receive(&fixture.messages[0])
            .unwrap()
            .is_none()
    );
    let third = fixture
        .store
        .prepare_receive(&fixture.messages[2])
        .unwrap()
        .unwrap();
    let row = fixture.row(2, &third);
    fixture
        .store
        .commit_message(&third, &mut fixture.received, &row, None)
        .unwrap();
    let skipped = fixture
        .store
        .prepare_receive(&fixture.messages[1])
        .unwrap()
        .unwrap();
    assert_eq!(skipped.plaintext(), b"message 1");
    let row = fixture.row(1, &skipped);
    fixture
        .store
        .commit_message(&skipped, &mut fixture.received, &row, None)
        .unwrap();
    assert!(
        fixture
            .store
            .prepare_receive(&fixture.messages[2])
            .unwrap()
            .is_none()
    );
}

#[test]
fn settled_channel_projection_checks_one_current_order_and_reopens_dirty_work() {
    use crate::eventlog::sync::network::PreparationBudget;
    use crate::storage::database::observations::READ_GUARDS;
    let f = Fixture::new(0);
    f.project();
    let repository = f.log.repository().unwrap();
    let step = || f.store.project_step(repository, &f.me, f.channel).unwrap();
    let database = f.store.profile.database();
    assert!(step());
    let before = READ_GUARDS.get();
    for _ in 0..8 {
        assert!(step());
    }
    let reads = READ_GUARDS.get() - before;
    eprintln!("eight settled projections used {reads} reads");
    assert_eq!(reads, 8);
    let other = Fixture::new(0);
    assert!(matches!(
        f.store
            .project_step(other.log.repository().unwrap(), &f.me, f.channel),
        Err(LogError::StaleCursor)
    ));
    // Even a ready projection must validate the reducer budget.
    assert!(matches!(
        f.store.project_step_with_budget(
            repository,
            &f.me,
            f.channel,
            PreparationBudget {
                bytes: 1,
                ..PreparationBudget::default()
            }
        ),
        Err(LogError::InvalidPageBudget)
    ));

    let key = f.channel.as_bytes().as_slice();
    database
        .transaction(|c| {
            c.execute("INSERT INTO channel_dirty VALUES(?1)", [key])?;
            Ok(())
        })
        .unwrap();
    let before = READ_GUARDS.get();
    assert!(step());
    assert_eq!(
        READ_GUARDS.get() - before,
        1,
        "reuse the checked order for cleanup"
    );
    assert!(
        !database
            .read(|c| Ok(c.query_row(
                "SELECT EXISTS(SELECT 1 FROM channel_dirty WHERE channel=?1)",
                [key],
                |r| r.get::<_, bool>(0),
            )?))
            .unwrap()
    );
    let before = READ_GUARDS.get();
    assert!(step());
    assert_eq!(READ_GUARDS.get() - before, 1);
}

#[test]
fn empty_message_turn_rechecks_each_work_queue_and_the_source() {
    use crate::storage::database::observations::READ_GUARDS;
    let f = Fixture::new(0);
    f.project();
    let channel = f.channel;
    let store = &f.store;
    let db = store.profile.database();
    store.finish_runtime(channel, None).unwrap();
    let source = store.source_binding(channel).unwrap().unwrap();
    let idle = || {
        let (_, current, idle) = store
            .current_state_and_idle(channel, true)
            .unwrap()
            .unwrap();
        assert!(current == source);
        idle
    };
    // The signed key rotation can wake a receiver chain even without a
    // message. Run its actual owner before measuring the settled case.
    let turn = store
        .prepare_message_turn(f.log.repository().unwrap(), channel)
        .unwrap();
    assert!(!turn.more_work && turn.candidates.is_empty());
    let before = READ_GUARDS.get();
    for _ in 0..8 {
        assert!(idle());
    }
    assert_eq!(READ_GUARDS.get() - before, 8);
    // A live continuation must run even with all persisted queues empty.
    assert!(
        !store
            .current_state_and_idle(channel, false)
            .unwrap()
            .unwrap()
            .2
    );
    store.queue_runtime(channel).unwrap();
    assert!(!idle());
    store.finish_runtime(channel, None).unwrap();

    let key = channel.as_bytes().as_slice();
    let check = |table: &str, insert: &str, values: &[&dyn rusqlite::ToSql]| {
        db.transaction(|c| {
            assert_eq!(c.execute(insert, values)?, 1);
            Ok(())
        })
        .unwrap();
        assert!(!idle(), "{table} must still reach its owner");
        db.transaction(|c| {
            c.execute(&format!("DELETE FROM {table} WHERE channel=?1"), [key])?;
            Ok(())
        })
        .unwrap();
        assert!(idle());
    };
    check(
        "channel_recall_wakes",
        "INSERT INTO channel_recall_wakes VALUES(?1,zeroblob(32))",
        params![key],
    );
    check(
        "channel_retry_chains",
        "INSERT INTO channel_retry_chains VALUES(?1,'retry',zeroblob(8),?2,1,0)",
        params![key, EventKind::Message as i64],
    );
    check(
        "channel_history_pending",
        "INSERT INTO channel_history_pending(job,channel,event,rank)
         SELECT source_job,channel,zeroblob(32),1 FROM channel_current WHERE channel=?1",
        params![key],
    );
    check("channel_reception_batches",
        "INSERT INTO channel_reception_batches
         SELECT owner_account,channel,0,zeroblob(32),zeroblob(0) FROM channel_current WHERE channel=?1", params![key]);
    for kind in [EventKind::Message, EventKind::Delete] {
        check(
            "channel_pending",
            "INSERT INTO channel_pending(channel,event,ordinal,reason,author,kind,admitted)
             VALUES(?1,zeroblob(32),1,0,'author',?2,1)",
            params![key, kind as i64],
        );
    }
    // Rejected releases remain indexed. Only a greater rank in this job
    // reopens the scan, even if a control changed after the rejection.
    let job = source.job.as_slice();
    db.transaction(|c| {
        c.execute(
            "INSERT INTO channel_history_scan VALUES(?1,?2,3,1)",
            params![job, key],
        )?;
        c.execute(
            "INSERT INTO channel_history_pending VALUES(?1,?2,zeroblob(32),1,2)",
            params![job, key],
        )?;
        Ok(())
    })
    .unwrap();
    assert!(idle());
    db.transaction(|c| {
        c.execute(
            "INSERT INTO channel_history_pending VALUES(?1,?2,?3,2,-1)",
            params![job, key, [1_u8; 32].as_slice()],
        )?;
        Ok(())
    })
    .unwrap();
    assert!(!idle());
    f.log
        .repository()
        .unwrap()
        .drop_conversation(&channel)
        .unwrap();
    assert!(matches!(
        store.current_state_and_idle(channel, true),
        Ok(None) | Err(LogError::StaleCursor)
    ));
    assert!(matches!(
        store.check_source(&source),
        Err(LogError::StaleCursor)
    ));
}

#[test]
fn channel_pending_failure_is_dormant_until_receiver_key_material_changes() {
    let fixture = Fixture::new(130);
    fixture.project();
    // Use a correct signed event with authenticated sender header but invalid
    // AEAD. Repeated unchanged work must not reopen the body.
    let mut wire = fixture.messages[0].ciphertext.clone();
    *wire.last_mut().unwrap() ^= 1;
    let last = fixture.messages.last().unwrap();
    let bad = Event::new(
        &fixture.sender,
        fixture.channel,
        2000,
        vec![last.id],
        2000,
        2000,
        EventKind::Message,
        wire,
    );
    fixture.log.repository().unwrap().append(&bad).unwrap();
    fixture.project();
    assert!(fixture.store.prepare_receive(&bad).unwrap().is_none());
    assert!(
        fixture
            .store
            .pending_page(fixture.channel, EventKind::Message)
            .unwrap()
            .ids
            .len()
            <= 64
    );
    let dormant: (i64, i64) = fixture
        .store
        .profile
        .database()
        .read(|c| {
            c.query_row(
                "SELECT reason,attempt_revision FROM channel_pending WHERE channel=?1 AND event=?2",
                params![
                    fixture.channel.as_bytes().as_slice(),
                    bad.id.as_bytes().as_slice()
                ],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .map_err(Into::into)
        })
        .unwrap();
    assert_eq!(dormant, (1, 0));
    let before = fixture.log.repository().unwrap().body_read_counts();
    for _ in 0..5 {
        let page = fixture
            .store
            .pending_page(fixture.channel, EventKind::Message)
            .unwrap();
        assert!(!page.ids.contains(&bad.id));
        assert!(page.ids.len() <= 64);
    }
    assert_eq!(fixture.log.repository().unwrap().body_read_counts(), before);
}

#[test]
fn channel_batch_terminal_is_durable_after_source_deletion_and_owner_reopen() {
    let mut fixture = Fixture::new(2);
    fixture.project();
    for index in 0..2 {
        let prepared = fixture
            .store
            .prepare_receive(&fixture.messages[index])
            .unwrap()
            .unwrap();
        let entry = fixture.row(index, &prepared);
        let metadata = ReceptionMetadata {
            from_device: fixture.sender.public().user_id(),
            received_at: 80 + index as u64,
            arrival_kind: ArrivalKind::CatchUp,
            own_device: false,
            batch_id: None,
            batch_complete: false,
            batch_size: 0,
            reception_only: false,
        };
        let published = fixture
            .store
            .commit_reception(&prepared, &mut fixture.received, &entry, metadata, true)
            .unwrap()
            .unwrap();
        assert_eq!(published.batch_size, index + 1);
        assert!(!published.batch_complete);
        for (complete, size) in [(true, published.batch_size), (false, 0)] {
            let invalid = ReceptionMetadata {
                batch_complete: complete,
                batch_size: size,
                ..published.clone()
            };
            assert!(
                fixture
                    .store
                    .profile
                    .database()
                    .transaction(|c| {
                        ChannelCheckpointStore::install_batch_on(
                            c,
                            &prepared,
                            ChannelReceptionRole::Message,
                            &invalid,
                        )
                    })
                    .is_err()
            );
        }
    }
    fixture
        .received
        .remove_where(|entry| entry.event_id == fixture.messages[1].id)
        .unwrap();
    let reopened = ChannelCheckpointStore::open(fixture.store.profile.clone()).unwrap();
    let (template, terminal) = reopened.finish_batch(fixture.channel).unwrap().unwrap();
    assert_eq!(template, fixture.messages[1].id);
    assert!(terminal.reception_only && terminal.batch_complete);
    assert_eq!(terminal.batch_size, 2);
    assert!(reopened.finish_batch(fixture.channel).unwrap().is_none());
    let count: i64 = fixture
        .store
        .profile
        .database()
        .read(|c| {
            c.query_row(
                "SELECT COUNT(*) FROM reception_identities WHERE kind=4",
                [],
                |r| r.get(0),
            )
            .map_err(Into::into)
        })
        .unwrap();
    assert_eq!(count, 1);
}

#[test]
fn channel_discovery_cursor_includes_first_commit_and_resumes_without_body_reads() {
    let fixture = Fixture::new(256);
    assert!(
        fixture
            .store
            .discover_step(fixture.log.repository().unwrap())
            .unwrap()
    );
    let cursor: i64 = fixture
        .store
        .profile
        .database()
        .read(|c| {
            c.query_row("SELECT ordinal FROM channel_source_scan", [], |r| r.get(0))
                .map_err(Into::into)
        })
        .unwrap();
    assert_eq!(cursor, 127);
    let dirty: bool = fixture
        .store
        .profile
        .database()
        .read(|c| {
            c.query_row(
                "SELECT EXISTS(SELECT 1 FROM channel_dirty WHERE channel=?1)",
                [fixture.channel.as_bytes().as_slice()],
                |r| r.get(0),
            )
            .map_err(Into::into)
        })
        .unwrap();
    assert!(dirty);
    while fixture
        .store
        .discover_step(fixture.log.repository().unwrap())
        .unwrap()
    {}
    let warm = ChannelCheckpointStore::open(fixture.store.profile.clone()).unwrap();
    assert!(
        !warm
            .discover_step(fixture.log.repository().unwrap())
            .unwrap()
    );
    assert_eq!(fixture.log.repository().unwrap().body_read_counts(), (0, 0));
}

#[test]
fn channel_indexed_authority_keeps_retired_grant_facts_after_checkpoint_reload() {
    use crate::{
        discovery::Announce,
        node::channel_account_authority::{AccountAuthorityControl, AccountGrant},
    };
    let fixture = Fixture::new(3);
    fixture.project();
    let owner_account = Account::generate();
    let owner = Announce::new_with_account(&fixture.sender, &owner_account, "owner", 1);
    let member = Announce::new_with_account(&fixture.me, &fixture.account, "member", 1);
    let grants = vec![
        AccountGrant {
            incarnation: [1; 16],
            pending: false,
            original: owner.clone(),
            membership_event: fixture.genesis,
            acceptance_event: None,
        },
        AccountGrant {
            incarnation: [2; 16],
            pending: false,
            original: member.clone(),
            membership_event: fixture.genesis,
            acceptance_event: None,
        },
    ];
    let initial = AccountAuthorityControl {
        version: 1,
        previous: None,
        issuer: owner.clone(),
        owner_account: owner_account.public().ed25519_pub,
        grants: grants.clone(),
        revoked: Vec::new(),
        legacy_bindings: vec![owner.clone(), member.clone()],
        account_signature: Vec::new(),
    };
    let initial = Event::new(
        &fixture.sender,
        fixture.channel,
        2000,
        vec![fixture.messages[2].id],
        2000,
        2000,
        EventKind::ChannelAccountAuthority,
        initial.signed_encode(fixture.channel, &owner_account),
    );
    fixture.log.repository().unwrap().append(&initial).unwrap();
    fixture.project();
    let remove = AccountAuthorityControl {
        version: 1,
        previous: Some(initial.id),
        issuer: owner,
        owner_account: owner_account.public().ed25519_pub,
        grants: vec![grants[0].clone()],
        revoked: vec![grants[1].id().unwrap()],
        legacy_bindings: Vec::new(),
        account_signature: Vec::new(),
    };
    let remove = Event::new(
        &fixture.sender,
        fixture.channel,
        2001,
        vec![initial.id],
        2001,
        2001,
        EventKind::ChannelAccountAuthority,
        remove.signed_encode(fixture.channel, &owner_account),
    );
    fixture.log.repository().unwrap().append(&remove).unwrap();
    fixture.project();
    let before = fixture.log.repository().unwrap().body_read_counts();
    let reopened = ChannelCheckpointStore::open(fixture.store.profile.clone()).unwrap();
    let current = reopened
        .published_projection(fixture.channel)
        .unwrap()
        .unwrap();
    assert!(
        current
            .authority
            .account_grant(&fixture.account.public().ed25519_pub)
            .is_none()
    );
    assert!(
        current
            .authority
            .has_revocation(&fixture.account.public().ed25519_pub)
            .unwrap()
    );
    assert_eq!(
        current
            .authority
            .try_registered_account(&fixture.me.public(), &member)
            .unwrap(),
        Some(fixture.account.public().ed25519_pub)
    );
    assert_eq!(
        current
            .authority
            .revocation_page(&fixture.account.public().ed25519_pub, None)
            .unwrap()
            .events,
        vec![remove.id]
    );
    assert!(current.is_authorized(remove.id).unwrap());
    assert_eq!(fixture.log.repository().unwrap().body_read_counts(), before);
    let tail = Event::new(
        &fixture.sender,
        fixture.channel,
        2002,
        vec![remove.id],
        2002,
        2002,
        EventKind::Message,
        vec![1],
    );
    fixture.log.repository().unwrap().append(&tail).unwrap();
    assert!(matches!(
        current.is_authorized(remove.id),
        Err(LogError::StaleCursor)
    ));
    // Reacquisition after the real owner projects the new epoch must recover
    // the exact authorization; the stale cut itself never becomes authority.
    fixture.project();
    let refreshed = reopened
        .published_projection(fixture.channel)
        .unwrap()
        .unwrap();
    assert!(refreshed.is_authorized(remove.id).unwrap());
}

#[test]
fn channel_ancestry_wide_frontier_is_exact_without_decoding_bodies() {
    let fixture = Fixture::new(1);
    let repository = fixture.log.repository().unwrap();
    let mut parents = Vec::new();
    for seq in 100..1125 {
        let event = Event::new(
            &fixture.sender,
            fixture.channel,
            seq,
            vec![],
            1,
            seq,
            EventKind::Message,
            vec![1],
        );
        repository.append(&event).unwrap();
        parents.push(event.id);
    }
    let target = Event::new(
        &fixture.sender,
        fixture.channel,
        2000,
        parents.clone(),
        0,
        0,
        EventKind::Message,
        vec![2],
    );
    repository.append(&target).unwrap();
    assert!(
        repository
            .descends_from(fixture.channel, target.id, parents[0])
            .unwrap()
    );
    assert!(
        repository
            .descends_from(fixture.channel, target.id, parents[1024])
            .unwrap()
    );
    assert!(
        !repository
            .descends_from(fixture.channel, target.id, fixture.genesis)
            .unwrap()
    );
    let selection = repository
        .select_ancestors(fixture.channel, target.id)
        .unwrap()
        .unwrap();
    let mut count = 0;
    let mut after = -1;
    loop {
        let page = repository
            .ancestor_headers_page(&selection, after, 64)
            .unwrap();
        assert!(page.items.len() <= 64);
        for (_, header) in page.items {
            assert!(parents.contains(&header.id));
            count += 1;
        }
        let Some(next) = page.next else {
            break;
        };
        after = next;
    }
    assert_eq!(count, 1025);
    assert_eq!(repository.body_read_counts(), (0, 0));
}

#[test]
fn channel_receive_preview_preserves_atomic_sequential_chain_progress() {
    let mut fixture = Fixture::new(3);
    fixture.project();
    let first = fixture
        .store
        .prepare_receive(&fixture.messages[0])
        .unwrap()
        .unwrap();
    let second = fixture
        .store
        .prepare_receive_following(&fixture.messages[1], &first)
        .unwrap()
        .unwrap();
    assert_eq!(first.plaintext(), b"message 0");
    assert_eq!(second.plaintext(), b"message 1");
    let first_row = fixture.row(0, &first);
    let second_row = fixture.row(1, &second);
    // Preview is private: the second CAS cannot publish before its predecessor.
    assert!(matches!(
        fixture
            .store
            .commit_message(&second, &mut fixture.received, &second_row, None),
        Err(LogError::StaleCursor)
    ));
    assert!(
        fixture
            .received
            .entry(fixture.messages[1].id)
            .unwrap()
            .is_none()
    );
    assert!(
        fixture
            .store
            .commit_message(&first, &mut fixture.received, &first_row, None)
            .unwrap()
    );
    assert!(
        fixture
            .store
            .commit_message(&second, &mut fixture.received, &second_row, None)
            .unwrap()
    );
    assert_eq!(
        fixture
            .received
            .entry(fixture.messages[0].id)
            .unwrap()
            .unwrap()
            .plaintext,
        b"message 0"
    );
    assert_eq!(
        fixture
            .received
            .entry(fixture.messages[1].id)
            .unwrap()
            .unwrap()
            .plaintext,
        b"message 1"
    );
    assert!(
        fixture
            .store
            .prepare_receive(&fixture.messages[2])
            .unwrap()
            .is_some()
    );
}

#[test]
fn channel_pending_retries_receive_a_turn_while_new_ciphertexts_remain() {
    let fixture = Fixture::new(130);
    fixture.project();
    // An installed rotation can wake an earlier failed ciphertext even while
    // new arrivals keep the unattempted selector nonempty.
    let generation = fixture
        .log
        .repository()
        .unwrap()
        .order_generation(
            &fixture.channel,
            crate::eventlog::repository::order::CausalOrder::Logical,
        )
        .unwrap()
        .unwrap();
    fixture
        .store
        .note_attempt(
            &fixture.messages[0],
            Some(0),
            -1,
            generation.job,
            generation.source_revision,
            None,
        )
        .unwrap();
    let first = fixture
        .store
        .pending_page(fixture.channel, EventKind::Message)
        .unwrap();
    assert_eq!(first.ids.len(), 64);
    assert!(!first.ids.contains(&fixture.messages[0].id));
    let second = fixture
        .store
        .pending_page(fixture.channel, EventKind::Message)
        .unwrap();
    assert!(
        second.ids.contains(&fixture.messages[0].id),
        "new arrivals must not starve a woken receiver chain"
    );
    assert_eq!(fixture.log.repository().unwrap().body_read_counts(), (2, 2));
}

#[test]
fn channel_message_preview_is_bounded_and_does_not_publish_plaintext() {
    let fixture = Fixture::new(130);
    fixture.project();
    let repository = fixture.log.repository().unwrap();
    let before = repository.body_read_counts();
    let page = fixture
        .store
        .prepare_message_turn(repository, fixture.channel)
        .unwrap();
    assert_eq!(page.candidates.len(), 2);
    assert!(page.more_work);
    assert_eq!(page.candidates[0].event_id(), fixture.messages[0].id);
    assert_eq!(page.candidates[1].event_id(), fixture.messages[1].id);
    assert_eq!(
        page.candidates[0].author(),
        fixture.sender.public().user_id()
    );
    assert_eq!(
        page.candidates[0].wall_clock(),
        fixture.messages[0].wall_clock
    );
    assert_eq!(repository.body_read_counts(), (before.0 + 2, before.1 + 2));
    assert!(
        fixture
            .received
            .entry(fixture.messages[0].id)
            .unwrap()
            .is_none()
    );
    assert!(
        fixture
            .store
            .prepare_receive(&fixture.messages[0])
            .unwrap()
            .is_some()
    );
}

#[test]
fn channel_warm_open_rejects_weakened_owned_selector_schema() {
    let fixture = Fixture::new(1);
    fixture.project();
    fixture.store.profile.database().transaction(|c| {
        c.execute_batch("DROP INDEX channel_pending_retry; CREATE INDEX channel_pending_retry ON channel_pending(channel,event);")?;
        Ok(())
    }).unwrap();
    assert!(matches!(
        ChannelCheckpointStore::open(fixture.store.profile.clone()),
        Err(LogError::CorruptFile(_))
    ));
}

#[test]
fn channel_projection_checkpoint_retires_already_projected_discovery() {
    let fixture = Fixture::new(130);
    fixture.project();
    let repository = fixture.log.repository().unwrap();
    while fixture.store.discover_step(repository).unwrap() {}
    assert_eq!(fixture.store.next_dirty().unwrap(), Some(fixture.channel));
    let before = repository.body_read_counts();
    assert!(
        fixture
            .store
            .project_step(repository, &fixture.me, fixture.channel)
            .unwrap()
    );
    assert_eq!(fixture.store.next_dirty().unwrap(), None);
    assert_eq!(repository.body_read_counts(), before);
}

#[test]
fn channel_projection_checkpoint_canonical_boundaries_use_exact_metadata() {
    let fixture = Fixture::new(1);
    fixture.project();
    assert!(
        fixture
            .store
            .canonical_state(fixture.channel, fixture.genesis, false)
            .unwrap()
            .is_none()
    );
    assert_eq!(
        fixture
            .store
            .canonical_state(fixture.channel, fixture.genesis, true)
            .unwrap()
            .unwrap()
            .name(),
        "checkpoint"
    );
    let rename = Event::new(
        &fixture.sender,
        fixture.channel,
        100,
        vec![fixture.genesis],
        2,
        2,
        EventKind::ChannelRename,
        b"renamed".to_vec(),
    );
    fixture.log.repository().unwrap().append(&rename).unwrap();
    assert!(matches!(
        fixture
            .store
            .canonical_state(fixture.channel, rename.id, true),
        Err(LogError::StaleCursor)
    ));
    fixture.project();
    let before = fixture.log.repository().unwrap().body_read_counts();
    assert_eq!(
        fixture
            .store
            .canonical_state(fixture.channel, rename.id, false)
            .unwrap()
            .unwrap()
            .name(),
        "checkpoint"
    );
    assert_eq!(
        fixture
            .store
            .canonical_state(fixture.channel, rename.id, true)
            .unwrap()
            .unwrap()
            .name(),
        "renamed"
    );
    // Canonical prefix differs from causal ancestry: the concurrent rename is
    // earlier than this message in Kahn order, although it is not its ancestor.
    assert_eq!(
        fixture
            .store
            .canonical_state(fixture.channel, fixture.messages[0].id, false)
            .unwrap()
            .unwrap()
            .name(),
        "renamed"
    );
    assert_eq!(fixture.log.repository().unwrap().body_read_counts(), before);
}

#[test]
fn channel_ancestor_selection_excludes_concurrent_prefix_and_pages_headers_only() {
    let fixture = Fixture::new(130);
    fixture.project();
    let repository = fixture.log.repository().unwrap();
    let rename = Event::new(
        &fixture.sender,
        fixture.channel,
        1000,
        vec![fixture.genesis],
        2,
        2,
        EventKind::ChannelRename,
        b"concurrent".to_vec(),
    );
    repository.append(&rename).unwrap();
    fixture.project();
    let before = repository.body_read_counts();
    let target = fixture.messages.last().unwrap();
    let selection = repository
        .select_ancestors(fixture.channel, target.id)
        .unwrap()
        .unwrap();
    let mut ids = Vec::new();
    let mut after = -1;
    loop {
        let page = repository
            .ancestor_headers_page(&selection, after, 16)
            .unwrap();
        assert!(page.items.len() <= 16);
        ids.extend(page.items.into_iter().map(|(_, header)| header.id));
        let Some(next) = page.next else {
            break;
        };
        assert!(next > after && next - after <= 16);
        after = next;
    }
    assert_eq!(ids.len(), 131);
    assert!(ids.contains(&fixture.genesis));
    assert!(!ids.contains(&rename.id));
    assert!(!ids.contains(&target.id));
    let tail = Event::new(
        &fixture.sender,
        fixture.channel,
        1001,
        vec![target.id],
        1001,
        1001,
        EventKind::Message,
        vec![1],
    );
    repository.append(&tail).unwrap();
    assert!(matches!(
        repository.ancestor_headers_page(&selection, -1, 16),
        Err(LogError::StaleCursor)
    ));
    assert_eq!(repository.body_read_counts(), before);
}

#[test]
fn channel_discarded_plaintext_consumes_exactly_without_body_or_receipt() {
    let mut fixture = Fixture::new(1);
    fixture.project();
    let candidate = fixture
        .store
        .prepare_receive(&fixture.messages[0])
        .unwrap()
        .unwrap();
    let entry = fixture.row(0, &candidate);
    let metadata = ReceptionMetadata {
        from_device: entry.from.clone(),
        received_at: 9,
        arrival_kind: ArrivalKind::Live,
        own_device: false,
        batch_id: None,
        batch_complete: true,
        batch_size: 1,
        reception_only: false,
    };
    assert!(
        fixture
            .store
            .commit_reception(&candidate, &mut fixture.received, &entry, metadata, false)
            .unwrap()
            .is_none()
    );
    assert!(fixture.received.processed(entry.event_id).unwrap());
    assert!(!fixture.received.contains(entry.event_id).unwrap());
    let reopened = ChannelCheckpointStore::open(fixture.store.profile.clone()).unwrap();
    assert!(
        reopened
            .prepare_receive(&fixture.messages[0])
            .unwrap()
            .is_none()
    );
    let effects: i64 = fixture
        .store
        .profile
        .database()
        .read(|c| {
            c.query_row("SELECT COUNT(*) FROM reception_identities", [], |r| {
                r.get(0)
            })
            .map_err(Into::into)
        })
        .unwrap();
    assert_eq!(effects, 0);
}

#[test]
fn channel_causal_checkpoint_excludes_unobserved_owner_transfer_and_reuses_warm_state() {
    let fixture = Fixture::new(130);
    let repository = fixture.log.repository().unwrap();
    let transfer = Event::new(
        &fixture.sender,
        fixture.channel,
        1000,
        vec![fixture.genesis],
        2,
        2,
        EventKind::ChannelOwnerTransfer,
        fixture.me.user_id().into_bytes(),
    );
    repository.append(&transfer).unwrap();
    fixture.project();
    let target = fixture.messages.last().unwrap().id;
    assert_eq!(
        fixture
            .store
            .canonical_state(fixture.channel, target, false)
            .unwrap()
            .unwrap()
            .owner(),
        fixture.me.user_id()
    );
    let before = repository.body_read_counts();
    let causal = fixture
        .store
        .causal_state(repository, &fixture.me, fixture.channel, target)
        .unwrap()
        .unwrap();
    assert_eq!(causal.owner(), fixture.sender.user_id());
    assert_eq!(
        repository.body_read_counts(),
        (before.0 + 1, before.1 + 1),
        "only the selected genesis control is decoded"
    );
    let warm = ChannelCheckpointStore::open(fixture.store.profile.clone()).unwrap();
    let before = repository.body_read_counts();
    assert_eq!(
        warm.causal_state(repository, &fixture.me, fixture.channel, target)
            .unwrap()
            .unwrap()
            .owner(),
        fixture.sender.user_id()
    );
    assert_eq!(repository.body_read_counts(), before);
    let tail = Event::new(
        &fixture.sender,
        fixture.channel,
        1001,
        vec![target],
        1001,
        1001,
        EventKind::Message,
        vec![1],
    );
    repository.append(&tail).unwrap();
    fixture.project();
    let before = repository.body_read_counts();
    assert_eq!(
        fixture
            .store
            .causal_state(repository, &fixture.me, fixture.channel, target)
            .unwrap()
            .unwrap()
            .owner(),
        fixture.sender.user_id()
    );
    assert_eq!(
        repository.body_read_counts(),
        before,
        "safe-tail appends cannot change an old event's ancestors"
    );
}

#[test]
fn channel_batch_roles_complete_independently_with_body_free_file_terminal() {
    let mut fixture = Fixture::new(1);
    fixture.project();
    let candidate = fixture
        .store
        .prepare_receive(&fixture.messages[0])
        .unwrap()
        .unwrap();
    let entry = fixture.row(0, &candidate);
    let metadata = ReceptionMetadata {
        from_device: entry.from.clone(),
        received_at: 9,
        arrival_kind: ArrivalKind::CatchUp,
        own_device: false,
        batch_id: None,
        batch_complete: false,
        batch_size: 1,
        reception_only: false,
    };
    assert!(
        fixture
            .store
            .profile
            .database()
            .transaction(|c| ChannelCheckpointStore::prepare_batch_on(
                c,
                &candidate,
                ChannelReceptionRole::File,
                metadata.clone()
            ))
            .is_err()
    );
    fixture
        .store
        .commit_reception(
            &candidate,
            &mut fixture.received,
            &entry,
            metadata.clone(),
            true,
        )
        .unwrap();
    // Restore a separately committed file batch without requiring its template
    // body. Terminal identity is scoped by its independent file: batch key.
    let mut file_metadata = metadata;
    file_metadata.batch_id = Some(format!("file:{}", entry.event_id.to_hex()));
    file_metadata.batch_size = 3;
    fixture
        .store
        .profile
        .database()
        .transaction(|c| {
            c.execute(
                "INSERT INTO channel_reception_batches VALUES(?1,?2,1,?3,?4)",
                params![
                    fixture.store.account.as_slice(),
                    fixture.channel.as_bytes().as_slice(),
                    entry.event_id.as_bytes().as_slice(),
                    bincode::serialize(&file_metadata).unwrap()
                ],
            )?;
            Ok(())
        })
        .unwrap();
    let (_, message) = fixture
        .store
        .finish_batch(fixture.channel)
        .unwrap()
        .unwrap();
    assert_eq!(message.batch_size, 1);
    assert!(message.batch_id.unwrap().starts_with("message:"));
    assert!(
        fixture
            .store
            .finish_batch(fixture.channel)
            .unwrap()
            .is_none()
    );
    let (_, file) = fixture
        .store
        .finish_file_batch(fixture.channel)
        .unwrap()
        .unwrap();
    assert_eq!(file.batch_size, 3);
    assert_eq!(file.batch_id, file_metadata.batch_id);
    assert!(file.reception_only && file.batch_complete);
    assert!(
        fixture
            .store
            .finish_file_batch(fixture.channel)
            .unwrap()
            .is_none()
    );
}

#[test]
fn channel_stalled_authentication_does_not_reopen_on_each_valid_receive() {
    for count in [8, 128] {
        let mut fixture = Fixture::new(3);
        let mut parent = fixture.messages[2].id;
        let mut failures = Vec::new();
        for n in 0..count {
            let mut ciphertext = fixture.messages[0].ciphertext.clone();
            *ciphertext.last_mut().unwrap() ^= 1;
            let event = Event::new(
                &fixture.sender,
                fixture.channel,
                n + 6,
                vec![parent],
                n + 6,
                n + 6,
                EventKind::Message,
                ciphertext,
            );
            fixture.log.repository().unwrap().append(&event).unwrap();
            parent = event.id;
            failures.push(event);
        }
        fixture.project();
        for event in &failures {
            assert!(fixture.store.prepare_receive(event).unwrap().is_none());
        }
        let before = fixture.log.repository().unwrap().body_read_counts();
        let mut consumed = 0;
        loop {
            let turn = fixture
                .store
                .prepare_message_turn(fixture.log.repository().unwrap(), fixture.channel)
                .unwrap();
            for candidate in turn.candidates {
                let index = fixture
                    .messages
                    .iter()
                    .position(|event| event.id == candidate.event_id())
                    .unwrap();
                let row = fixture.row(index, &candidate);
                fixture
                    .store
                    .commit_message(&candidate, &mut fixture.received, &row, None)
                    .unwrap();
                consumed += 1;
            }
            if !turn.more_work {
                break;
            }
        }
        assert_eq!(consumed, 3);
        assert_eq!(
            fixture.log.repository().unwrap().body_read_counts(),
            (before.0 + 3, before.1 + 3),
            "ordinary chain progress reopened {count} immutable authentication failures"
        );
    }
}

#[test]
fn channel_gap_retry_waits_until_the_skip_bound_can_admit_it() {
    let mut fixture = Fixture::new(1003);
    fixture.project();
    let target = fixture.messages[1002].id;
    assert!(
        fixture
            .store
            .prepare_receive(&fixture.messages[1002])
            .unwrap()
            .is_none()
    );
    let first = fixture
        .store
        .prepare_receive(&fixture.messages[0])
        .unwrap()
        .unwrap();
    let row = fixture.row(0, &first);
    fixture
        .store
        .commit_message(&first, &mut fixture.received, &row, None)
        .unwrap();
    fixture
        .store
        .pending_page(fixture.channel, EventKind::Message)
        .unwrap();
    let retry = fixture
        .store
        .pending_page(fixture.channel, EventKind::Message)
        .unwrap();
    assert!(
        !retry.ids.contains(&target),
        "one step still leaves a gap larger than MAX_SKIP"
    );
    let second = fixture
        .store
        .prepare_receive(&fixture.messages[1])
        .unwrap()
        .unwrap();
    let row = fixture.row(1, &second);
    fixture
        .store
        .commit_message(&second, &mut fixture.received, &row, None)
        .unwrap();
    fixture
        .store
        .pending_page(fixture.channel, EventKind::Message)
        .unwrap();
    let retry = fixture
        .store
        .pending_page(fixture.channel, EventKind::Message)
        .unwrap();
    assert!(
        retry.ids.contains(&target),
        "eligible gaps must receive a retry turn despite fresh work"
    );
    let last = fixture
        .store
        .prepare_receive(&fixture.messages[1002])
        .unwrap()
        .unwrap();
    let row = fixture.row(1002, &last);
    fixture
        .store
        .commit_message(&last, &mut fixture.received, &row, None)
        .unwrap();
    assert_eq!(
        fixture.received.entry(target).unwrap().unwrap().plaintext,
        b"message 1002"
    );
}

#[test]
fn channel_malformed_header_commits_exact_discovery_evidence() {
    let mut fixture = Fixture::new(0);
    let event = Event::new(
        &fixture.sender,
        fixture.channel,
        3,
        vec![fixture.log.heads(&fixture.channel).unwrap()[0]],
        3,
        3,
        EventKind::Message,
        vec![1],
    );
    fixture.log.append(event.clone()).unwrap();
    fixture.project();
    fixture.received.check_publication().unwrap();
    fixture.store.profile.database().transaction(|c| {
        c.execute_batch("CREATE TEMP TRIGGER reject_discard_evidence BEFORE INSERT ON transcript_received_evidence BEGIN SELECT RAISE(ABORT,'injected discard evidence failure'); END;")?;
        Ok(())
    }).unwrap();
    assert!(fixture.store.prepare_receive(&event).is_err());
    assert!(!fixture.received.processed(event.id).unwrap());
    fixture
        .store
        .profile
        .database()
        .transaction(|c| {
            assert!(!ChannelCheckpointStore::processed_on(
                c,
                fixture.channel,
                event.id
            )?);
            c.execute_batch("DROP TRIGGER reject_discard_evidence;")?;
            Ok(())
        })
        .unwrap();
    assert!(fixture.store.prepare_receive(&event).unwrap().is_none());
    assert!(
        fixture.received.processed(event.id).unwrap(),
        "definitive channel discard must also retire generic discovery"
    );
    assert!(fixture.received.entry(event.id).unwrap().is_none());
}

#[test]
fn channel_message_preview_bounds_failed_backlogs_and_retains_single_candidate() {
    for failures in [128, 512] {
        let mut fixture = Fixture::with_ciphertext(failures + 2, |n, mut bytes| {
            if n > 0 && n <= failures {
                *bytes.last_mut().unwrap() ^= 1;
            }
            bytes
        });
        fixture.project();
        let repository = fixture.log.repository().unwrap();
        let before = repository.body_read_counts();
        let turn = fixture
            .store
            .prepare_message_turn(repository, fixture.channel)
            .unwrap();
        let after = repository.body_read_counts();
        assert!(
            after.0 - before.0 <= 64,
            "one preview decoded {} bodies from {failures} failed rows",
            after.0 - before.0
        );
        assert!(
            turn.candidates.is_empty(),
            "a lone preview cannot be classified before the remaining work is examined"
        );
        assert!(turn.more_work);
        assert!(!fixture.received.contains(fixture.messages[0].id).unwrap());
        let mut turns = 1;
        let candidates = loop {
            let before = repository.body_read_counts();
            let turn = fixture
                .store
                .prepare_message_turn(repository, fixture.channel)
                .unwrap();
            assert!(repository.body_read_counts().0 - before.0 <= 64);
            turns += 1;
            assert!(turns < 32);
            if !turn.candidates.is_empty() {
                break turn.candidates;
            }
            assert!(turn.more_work);
        };
        assert_eq!(candidates.len(), 2);
        assert_eq!(candidates[0].event_id(), fixture.messages[0].id);
        assert_eq!(candidates[1].event_id(), fixture.messages[failures + 1].id);
        for candidate in candidates {
            let index = if candidate.event_id() == fixture.messages[0].id {
                0
            } else {
                failures + 1
            };
            let row = fixture.row(index, &candidate);
            let metadata = ReceptionMetadata {
                from_device: row.from.clone(),
                received_at: 42,
                arrival_kind: ArrivalKind::CatchUp,
                own_device: false,
                batch_id: None,
                batch_complete: true,
                batch_size: 1,
                reception_only: false,
            };
            let committed = fixture
                .store
                .commit_reception(&candidate, &mut fixture.received, &row, metadata, true)
                .unwrap()
                .unwrap();
            assert_eq!(committed.arrival_kind, ArrivalKind::CatchUp);
        }
        let terminal = fixture
            .store
            .finish_batch(fixture.channel)
            .unwrap()
            .unwrap()
            .1;
        assert_eq!(terminal.batch_size, 2);
        assert!(
            fixture
                .store
                .finish_batch(fixture.channel)
                .unwrap()
                .is_none()
        );
    }
}

#[test]
fn channel_message_preview_admits_two_maximum_charge_rows() {
    let base = Fixture::new(1);
    let base_bytes = base
        .log
        .repository()
        .unwrap()
        .header(&base.messages[0].id)
        .unwrap()
        .unwrap()
        .stored_bytes;
    let limit = super::super::CHANNEL_PENDING_BYTES;
    let body_len = (limit - 1024) / 4 - base_bytes + b"message 0".len();
    let fixture = Fixture::with_payload_size(2, body_len, |_, bytes| bytes);
    fixture.project();
    for event in &fixture.messages {
        let header = fixture
            .log
            .repository()
            .unwrap()
            .header(&event.id)
            .unwrap()
            .unwrap();
        assert_eq!(
            header.stored_bytes * 4 + 1024,
            limit,
            "fixture must exercise the exact existing per-row admission boundary"
        );
    }
    let turn = fixture
        .store
        .prepare_message_turn(fixture.log.repository().unwrap(), fixture.channel)
        .unwrap();
    assert_eq!(
        turn.candidates.len(),
        2,
        "two legal maximum-charge rows cannot indefinitely defer the first candidate"
    );
    assert!(
        turn.candidates
            .iter()
            .all(|candidate| candidate.plaintext().len() == body_len)
    );
}

#[test]
fn channel_legacy_causal_cut_resumes_without_hydrating_message_history() {
    let fixture = Fixture::new(300);
    fixture.project();
    let repository = fixture.log.repository().unwrap();
    let before = repository.body_read_counts();
    let selection = repository
        .start_ancestor_selection(fixture.channel, fixture.messages.last().unwrap().id)
        .unwrap()
        .unwrap();
    assert!(
        !repository.ancestor_selection_step(&selection).unwrap(),
        "one bounded turn cannot drain a 300-event ancestor graph"
    );
    let id = selection.id();
    drop(selection);
    let selection = repository.resume_ancestor_selection(id).unwrap().unwrap();
    let mut turns = 1;
    while !repository.ancestor_selection_step(&selection).unwrap() {
        turns += 1;
        assert!(turns < 10);
    }
    assert!(turns >= 2);
    let mut after = -1;
    let mut count = 0;
    loop {
        let page = repository
            .ancestor_headers_page(&selection, after, 64)
            .unwrap();
        count += page.items.len();
        let Some(next) = page.next else {
            break;
        };
        after = next;
    }
    assert_eq!(count, 301);
    assert_eq!(repository.body_read_counts(), before);
    repository.retire_ancestor_selection(id).unwrap();
    assert!(repository.resume_ancestor_selection(id).unwrap().is_none());
}

#[test]
fn channel_indexed_legacy_parent_cut_rebuild_preserves_account_lifetime_and_lease() {
    use crate::{
        discovery::Announce,
        node::channel_account_authority::{AccountAuthorityControl, AccountGrant},
    };
    let fixture = Fixture::new(0);
    let repository = fixture.log.repository().unwrap();
    let owner_account = Account::generate();
    let grants: Vec<_> = [
        (&fixture.sender, &owner_account, 1),
        (&fixture.me, &fixture.account, 2),
    ]
    .into_iter()
    .map(|(device, account, n)| AccountGrant {
        incarnation: [n; 16],
        pending: false,
        original: Announce::new_with_account(device, account, "legacy", 1),
        membership_event: fixture.genesis,
        acceptance_event: None,
    })
    .collect();
    let control = AccountAuthorityControl {
        version: 1,
        previous: None,
        issuer: Announce::new_with_account(&fixture.sender, &owner_account, "owner", 1),
        owner_account: owner_account.public().ed25519_pub,
        legacy_bindings: grants.iter().map(|grant| grant.original.clone()).collect(),
        grants,
        revoked: vec![],
        account_signature: vec![],
    };
    let authority = Event::new(
        &fixture.sender,
        fixture.channel,
        3,
        vec![fixture.genesis],
        3,
        3,
        EventKind::ChannelAccountAuthority,
        control.signed_encode(fixture.channel, &owner_account),
    );
    repository.append(&authority).unwrap();
    fixture.project();
    assert!(
        fixture
            .store
            .current_state(fixture.channel)
            .unwrap()
            .unwrap()
            .is_member(&fixture.me.user_id())
    );
    let departure = Event::new(
        &fixture.me,
        fixture.channel,
        1,
        vec![fixture.genesis],
        4,
        4,
        EventKind::ChannelLeave,
        vec![],
    );
    repository.append(&departure).unwrap();
    fixture.project();
    let projection = fixture
        .store
        .published_projection(fixture.channel)
        .unwrap()
        .unwrap();
    assert_eq!(projection.ownership, Some(authority.id));
    assert!(
        !projection
            .state
            .as_ref()
            .unwrap()
            .is_member(&fixture.me.user_id())
    );
    assert!(projection.pending_departure(&fixture.me.user_id()).unwrap());
    assert!(projection.is_authorized(departure.id).unwrap());
    let basis = fixture
        .store
        .causal_projection_basis(repository, fixture.channel, &[authority.id, departure.id])
        .unwrap()
        .unwrap();
    assert!(basis.contains_event(departure.id).unwrap());
    assert!(
        !basis
            .state
            .as_ref()
            .unwrap()
            .is_member(&fixture.me.user_id())
    );
    let held = basis.authority.clone();
    drop(basis);
    let owner_grant = control
        .grants
        .iter()
        .find(|grant| grant.id().unwrap().account_pub == owner_account.public().ed25519_pub)
        .unwrap()
        .id()
        .unwrap();
    assert_eq!(
        held.try_grant_origin(owner_grant).unwrap(),
        Some(authority.id)
    );
    assert!(
        fixture
            .store
            .profile
            .database()
            .read(|c| c
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM channel_projection_queries WHERE retired=0)",
                    [],
                    |r| r.get::<_, bool>(0)
                )
                .map_err(Into::into))
            .unwrap(),
        "moved authority retains its causal fact lease"
    );
    let profile = fixture.store.profile.clone();
    drop(held);
    drop(fixture.store);
    assert!(
        !profile
            .database()
            .read(|c| c
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM channel_projection_queries WHERE retired=0)",
                    [],
                    |r| r.get::<_, bool>(0)
                )
                .map_err(Into::into))
            .unwrap(),
        "the last authority and completed-cut owner retires the causal query"
    );
    let before = repository.body_read_counts();
    let warm = ChannelCheckpointStore::open(profile).unwrap();
    assert!(
        warm.project_step(repository, &fixture.me, fixture.channel)
            .unwrap()
    );
    assert!(
        !warm
            .current_state(fixture.channel)
            .unwrap()
            .unwrap()
            .is_member(&fixture.me.user_id())
    );
    assert_eq!(
        repository.body_read_counts(),
        before,
        "unchanged warm authority does not decode historical controls"
    );
}

#[test]
fn channel_receiver_and_source_handles_stay_stale_after_account_returns() {
    use crate::storage::profile::participant::{finish_adoption, prepare_adoption};
    let mut fixture = Fixture::new(1);
    fixture.project();
    let source = fixture
        .store
        .source_binding(fixture.channel)
        .unwrap()
        .unwrap();
    let prepared = fixture
        .store
        .prepare_receive(&fixture.messages[0])
        .unwrap()
        .unwrap();
    let next = Account::generate();
    let database = fixture.store.profile.database();
    let captured = database
        .read(|c| {
            fixture
                .store
                .visible_local_state_on(c, fixture.channel, fixture.messages[0].id, |_| true)
        })
        .unwrap()
        .unwrap()
        .projection
        .unwrap();
    prepare_adoption(database, &fixture.account.public(), &next.public()).unwrap();
    finish_adoption(database, &next.public()).unwrap();
    prepare_adoption(database, &next.public(), &fixture.account.public()).unwrap();
    finish_adoption(database, &fixture.account.public()).unwrap();

    assert!(matches!(
        fixture.store.restore_visible_projection(captured),
        Err(LogError::StaleCursor)
    ));
    assert!(
        matches!(
            fixture.store.check_source(&source),
            Err(LogError::StaleCursor)
        ),
        "returning to the same account must not revive a captured source handle"
    );
    assert!(matches!(
        fixture.store.prepare_receive(&fixture.messages[0]),
        Err(LogError::StaleCursor)
    ));
    assert!(
        matches!(
            database.transaction(|c| ChannelCheckpointStore::install_receive_on(c, &prepared)),
            Err(LogError::StaleCursor)
        ),
        "the static consuming transaction must reject an earlier account lifetime"
    );
    assert!(
        fixture
            .received
            .entry(fixture.messages[0].id)
            .unwrap()
            .is_none()
    );
    let current = ChannelCheckpointStore::open(fixture.store.profile.clone()).unwrap();
    assert!(
        matches!(current.check_source(&source), Err(LogError::StaleCursor)),
        "a new owner must also reject a source captured before adoption"
    );
    let prepared = current
        .prepare_receive(&fixture.messages[0])
        .unwrap()
        .unwrap();
    let entry = ReceivedEntry {
        conversation: fixture.channel,
        event_id: prepared.event_id(),
        wall_clock: prepared.wall_clock(),
        from: prepared.author().to_owned(),
        plaintext: prepared.plaintext().to_vec(),
    };
    assert!(
        current
            .commit_message(&prepared, &mut fixture.received, &entry, None)
            .unwrap()
    );
    assert_eq!(
        fixture
            .received
            .entry(entry.event_id)
            .unwrap()
            .unwrap()
            .plaintext,
        b"message 0"
    );
}

#[test]
fn channel_projection_control_does_not_drain_historical_ancestry_in_one_turn() {
    let fixture = Fixture::new(600);
    let repository = fixture.log.repository().unwrap();
    let leave = Event::new(
        &fixture.me,
        fixture.channel,
        1,
        vec![fixture.genesis],
        2,
        2,
        EventKind::ChannelLeave,
        vec![],
    );
    repository.append(&leave).unwrap();
    fixture.project();
    let change = Event::new(
        &fixture.sender,
        fixture.channel,
        603,
        vec![fixture.messages.last().unwrap().id],
        603,
        603,
        EventKind::MembershipChange,
        ChannelMeta {
            name: "concurrent leave".into(),
            members: vec![fixture.sender.public(), fixture.me.public()],
            epoch: 1,
            owner: fixture.sender.user_id(),
        }
        .encode(),
    );
    repository.append(&change).unwrap();
    let mut complete = false;
    for _ in 0..256 {
        let before = repository.ancestry_vertex_reads();
        complete = fixture
            .store
            .project_step(repository, &fixture.me, fixture.channel)
            .unwrap();
        let examined = repository.ancestry_vertex_reads() - before;
        assert!(
            examined <= 64,
            "one actual channel projection turn traversed {examined} historical vertices"
        );
        if complete {
            break;
        }
    }
    assert!(
        complete,
        "bounded authority work must eventually publish its exact decision"
    );
    let state = fixture
        .store
        .current_state(fixture.channel)
        .unwrap()
        .unwrap();
    assert!(
        !state.is_member(&fixture.me.user_id()),
        "the unobserved signed leave must still block resurrection"
    );
}

#[test]
fn channel_causal_query_yields_exact_work_and_preserves_strict_ancestry() {
    use super::causal::{CausalProjectionQuery, CausalProjectionStep};
    use crate::eventlog::sync::network::PreparationBudget;
    fn send<T: Send>() {}
    send::<CausalProjectionQuery>();
    send::<crate::node::channel::ChannelMembershipProjection>();
    let fixture = Fixture::new(128);
    let repository = fixture.log.repository().unwrap();
    let target = fixture.messages.last().unwrap().id;
    assert!(
        matches!(
            fixture
                .store
                .start_causal_projection(fixture.channel, &[target], false),
            Err(LogError::StaleCursor)
        ),
        "unfinished canonical legacy discovery cannot authorize a causal query"
    );
    fixture.project();
    fixture
        .store
        .start_causal_projection(fixture.channel, &[target; 256], true)
        .unwrap();
    assert!(matches!(
        fixture
            .store
            .start_causal_projection(fixture.channel, &[target; 257], true),
        Err(LogError::InvalidPageBudget)
    ));
    let mut query = fixture
        .store
        .start_causal_projection(fixture.channel, &[target], false)
        .unwrap();
    let budget = PreparationBudget {
        rows: 8,
        edges: 16,
        bytes: 32 * 1024,
    };
    let before = repository.body_read_counts();
    let mut pending = 0;
    let mut ready = None;
    for _ in 0..4096 {
        let step = fixture
            .store
            .causal_projection_step(repository, &mut query, budget)
            .unwrap();
        let work = match step {
            CausalProjectionStep::Pending(work) => {
                pending += 1;
                work
            }
            CausalProjectionStep::Ready { projection, work } => {
                ready = projection;
                work
            }
        };
        assert!(
            work.rows <= budget.rows && work.edges <= budget.edges && work.bytes <= budget.bytes,
            "preparation must stay within the caller row, edge and byte budgets"
        );
        if ready.is_some() {
            break;
        }
    }
    assert!(pending > 16, "the signed ancestor prefix must yield");
    let ready = ready.expect("finite strict ancestor preparation completes");
    assert!(
        ready
            .state
            .as_ref()
            .unwrap()
            .members()
            .contains(&fixture.sender.public())
    );
    assert!(
        ready
            .state
            .as_ref()
            .unwrap()
            .members()
            .contains(&fixture.me.public())
    );
    fixture.store.check_causal_projection(&query).unwrap();
    assert!(
        !ready
            .historical
            .as_ref()
            .unwrap()
            .contains_event(target)
            .unwrap(),
        "the queried event itself is excluded"
    );
    let reads = repository.body_read_counts();
    assert_eq!(
        reads.0 - before.0,
        1,
        "only the genesis membership control is decoded, not retained message bodies"
    );
}

#[test]
fn channel_owner_query_preserves_later_unobserved_ownership_loss() {
    use crate::eventlog::sync::network::PreparationBudget;
    use crate::node::join_history::indexed::{
        IndexedView, OwnerAuthorizationQuery, OwnerAuthorizationStep,
    };
    fn send<T: Send>() {}
    send::<OwnerAuthorizationQuery>();
    for observed in [false, true] {
        let fixture = Fixture::new(0);
        let repository = fixture.log.repository().unwrap();
        let publication = Event::new(
            &fixture.sender,
            fixture.channel,
            3,
            vec![fixture.genesis],
            3,
            3,
            EventKind::ChannelRename,
            b"publication".to_vec(),
        );
        repository.append(&publication).unwrap();
        let transfer = Event::new(
            &fixture.sender,
            fixture.channel,
            4,
            vec![if observed {
                publication.id
            } else {
                fixture.genesis
            }],
            4,
            4,
            EventKind::ChannelOwnerTransfer,
            fixture.me.user_id().into_bytes(),
        );
        repository.append(&transfer).unwrap();
        fixture.project();
        let source = fixture
            .store
            .source_binding(fixture.channel)
            .unwrap()
            .unwrap();
        let view = IndexedView::new(&fixture.store, repository, &fixture.me, source);
        let mut query = view
            .start_owner_authorization(&repository.header(&publication.id).unwrap().unwrap())
            .unwrap();
        let budget = PreparationBudget {
            rows: 8,
            edges: 16,
            bytes: 32 * 1024,
        };
        let mut result = None;
        for _ in 0..512 {
            let work = match view.owner_authorized_step(&mut query, budget).unwrap() {
                OwnerAuthorizationStep::Pending(work) => work,
                OwnerAuthorizationStep::Ready {
                    authorized,
                    before,
                    work,
                } => {
                    assert_eq!(before.is_some(), authorized);
                    if let Some(before) = before {
                        assert_eq!(before.owner(), fixture.sender.user_id());
                    }
                    result = Some(authorized);
                    work
                }
            };
            assert!(
                work.rows <= budget.rows
                    && work.edges <= budget.edges
                    && work.bytes <= budget.bytes,
                "preparation must stay within the caller row, edge and byte budgets"
            );
            if result.is_some() {
                break;
            }
        }
        assert_eq!(
            result,
            Some(observed),
            "only an observed publication survives later owner loss"
        );
    }
}

#[test]
fn channel_decision_restarts_stale_ancestry_after_safe_append() {
    use crate::eventlog::{
        repository::order::{CausalOrder, OrderReadiness, OrderWorkBudget},
        sync::network::PreparationBudget,
    };
    use crate::node::channel::graph::{
        AuthorityGraph,
        preparing::{DecisionBinding, PreparingGraph},
    };
    let fixture = Fixture::new(2);
    fixture.project();
    let repository = fixture.log.repository().unwrap();
    let before = repository
        .order_generation(&fixture.channel, CausalOrder::Logical)
        .unwrap()
        .unwrap();
    let event = fixture.messages[0].id;
    let open = |revision| {
        PreparingGraph::open(
            fixture.store.profile.clone(),
            repository,
            DecisionBinding {
                job: before.job,
                source_job: before.job,
                revision,
                channel: fixture.channel,
                event,
            },
            PreparationBudget::default(),
        )
        .unwrap()
    };
    let old = open(before.source_revision);
    for _ in 0..32 {
        if old.prepare().unwrap() {
            break;
        }
    }
    assert!(!old.descends(event, fixture.genesis).unwrap());
    assert!(old.pending());
    let selection: Vec<u8> = fixture
        .store
        .profile
        .database()
        .read(|c| {
            c.query_row(
                "SELECT selection FROM channel_decision_work WHERE job=?1 AND channel=?2",
                params![before.job.as_slice(), fixture.channel.as_bytes().as_slice()],
                |row| row.get(0),
            )
            .map_err(Into::into)
        })
        .unwrap();
    let id: [u8; 16] = selection.clone().try_into().unwrap();
    let tail = Event::new(
        &fixture.sender,
        fixture.channel,
        1001,
        vec![fixture.messages.last().unwrap().id],
        1001,
        1001,
        EventKind::Message,
        vec![1],
    );
    repository.append(&tail).unwrap();
    for _ in 0..128 {
        if repository
            .order_step(
                &fixture.channel,
                CausalOrder::Logical,
                OrderWorkBudget::default(),
            )
            .unwrap()
            .readiness
            == OrderReadiness::Ready
        {
            break;
        }
    }
    let current = repository
        .order_generation(&fixture.channel, CausalOrder::Logical)
        .unwrap()
        .unwrap();
    assert_eq!(current.job, before.job);
    assert!(current.source_revision > before.source_revision);
    assert!(matches!(
        repository.resume_ancestor_selection(id),
        Err(LogError::StaleCursor)
    ));
    assert!(matches!(old.prepare(), Err(LogError::StaleCursor)));
    let fresh = open(current.source_revision);
    assert!(
        !fresh
            .prepare()
            .expect("a current decision must release its obsolete child query")
    );
    assert!(fresh.work().rows > 0 && fresh.work().rows <= PreparationBudget::default().rows);
    assert!(fresh.work().bytes > 0 && fresh.work().bytes <= PreparationBudget::default().bytes);
    let (cleared, retired): (bool, bool) = fixture.store.profile.database().read(|c| {
        Ok((c.query_row("SELECT selection IS NULL AND child IS NULL AND ancestor IS NULL FROM channel_decision_work WHERE job=?1 AND channel=?2",
            params![before.job.as_slice(), fixture.channel.as_bytes().as_slice()], |row| row.get(0))?,
            c.query_row("SELECT retired FROM event_ancestry_queries WHERE query=?1", [selection.as_slice()], |row| row.get(0))?))
    }).unwrap();
    assert!(cleared && retired);
    for (child, ancestor, expected) in [
        (event, fixture.genesis, true),
        (fixture.genesis, event, false),
    ] {
        let mut observed = None;
        for _ in 0..128 {
            let turn = open(current.source_revision);
            if !turn.prepare().unwrap() {
                continue;
            }
            let answer = turn.descends(child, ancestor).unwrap();
            if !turn.pending() {
                observed = Some(answer);
                break;
            }
        }
        assert_eq!(
            observed,
            Some(expected),
            "repair must recompute genuine ancestry"
        );
    }
    // An already-pending graph suppresses writes; a fresh stale capture must
    // still fail its source guard before it can publish an answer.
    old.save_predicate(b"late", None, Some(true)).unwrap();
    assert!(matches!(
        open(before.source_revision).save_predicate(b"late", None, Some(true)),
        Err(LogError::StaleCursor)
    ));
    let published: bool = fixture.store.profile.database().read(|c| {
        c.query_row("SELECT EXISTS(SELECT 1 FROM channel_decision_answers WHERE job=?1 AND channel=?2 AND key=?3)",
            params![before.job.as_slice(), fixture.channel.as_bytes().as_slice(), b"late".as_slice()], |row| row.get(0)).map_err(Into::into)
    }).unwrap();
    assert!(!published);
}

#[test]
fn channel_decision_missing_ancestry_recomputes_without_an_answer() {
    use crate::eventlog::sync::network::PreparationBudget;
    use crate::node::channel::graph::{AuthorityGraph, preparing::PreparingGraph};
    for partial_cleanup in [false, true] {
        let (fixture, binding, id) =
            pending_channel_decision_fixture(if partial_cleanup { 520 } else { 2 });
        let repository = fixture.log.repository().unwrap();
        if partial_cleanup {
            let selection = repository.resume_ancestor_selection(id).unwrap().unwrap();
            let mut marks = 0i64;
            for _ in 0..16 {
                let step = repository
                    .ancestor_selection_step_with_budget(
                        &selection,
                        crate::eventlog::repository::order::OrderWorkBudget {
                            vertices: 128,
                            edges: 512,
                            bytes: 128 * 1024,
                        },
                    )
                    .unwrap();
                marks = fixture
                    .store
                    .profile
                    .database()
                    .read(|c| {
                        c.query_row(
                            "SELECT COUNT(*) FROM event_ancestry_marks WHERE query=?1",
                            [id.as_slice()],
                            |row| row.get(0),
                        )
                        .map_err(Into::into)
                    })
                    .unwrap();
                assert!(!step.complete, "the interrupted walk must still be pending");
                if marks > 512 {
                    break;
                }
            }
            assert!(marks > 512, "real ancestry must exceed one cleanup chunk");
        }
        repository.retire_ancestor_selection(id).unwrap();
        let remaining: i64 = fixture
            .store
            .profile
            .database()
            .read(|c| {
                c.query_row(
                    "SELECT COUNT(*) FROM event_ancestry_marks WHERE query=?1",
                    [id.as_slice()],
                    |row| row.get(0),
                )
                .map_err(Into::into)
            })
            .unwrap();
        assert_eq!(remaining > 0, partial_cleanup);
        let retired_without_metadata: bool = fixture.store.profile.database().read(|c| {
        c.query_row("SELECT EXISTS(SELECT 1 FROM event_ancestry_queries WHERE query=?1 AND retired=1) AND NOT EXISTS(SELECT 1 FROM event_ancestry_selection WHERE query=?1)", [id.as_slice()], |row| row.get(0)).map_err(Into::into)
    }).unwrap();
        assert_eq!(retired_without_metadata, partial_cleanup);
        assert!(repository.resume_ancestor_selection(id).unwrap().is_none());
        let repaired = PreparingGraph::open(
            fixture.store.profile.clone(),
            repository,
            binding,
            PreparationBudget {
                rows: 1,
                edges: 1,
                bytes: 256,
            },
        )
        .unwrap();
        assert!(!repaired.prepare().unwrap());
        assert_eq!((repaired.work().rows, repaired.work().bytes), (1, 256));
        let mut observed = None;
        for _ in 0..128 {
            let turn = PreparingGraph::open(
                fixture.store.profile.clone(),
                repository,
                binding,
                PreparationBudget::default(),
            )
            .unwrap();
            if !turn.prepare().unwrap() {
                continue;
            }
            let answer = turn.descends(binding.event, fixture.genesis).unwrap();
            if !turn.pending() {
                observed = Some(answer);
                break;
            }
        }
        assert_eq!(
            observed,
            Some(true),
            "missing scratch cannot become false ancestry evidence"
        );
    }
}

#[test]
fn channel_decision_stale_ancestry_repair_preserves_query_scope() {
    use crate::eventlog::sync::network::PreparationBudget;
    use crate::node::channel::graph::preparing::PreparingGraph;
    for (column, length) in [
        ("store_uuid", 16),
        ("domain", 16),
        ("conversation", 32),
        ("job", 16),
        ("conversation", 1),
    ] {
        let (fixture, binding, id) = pending_channel_decision_fixture(2);
        let repository = fixture.log.repository().unwrap();
        fixture.store.profile.database().transaction(|c| {
            c.execute(&format!("UPDATE event_ancestry_selection SET {column}=zeroblob({length}) WHERE query=?1"), [id.as_slice()])?;
            Ok(())
        }).unwrap();
        let rejected = |error: LogError| matches!(error, LogError::StaleCursor);
        assert!(
            repository
                .resume_ancestor_selection(id)
                .is_err_and(rejected)
        );
        let graph = PreparingGraph::open(
            fixture.store.profile.clone(),
            repository,
            binding,
            PreparationBudget::default(),
        )
        .unwrap();
        assert!(
            graph.prepare().is_err_and(rejected),
            "a mismatched {column} is not a repairable child"
        );
        let (selection, retired): (Vec<u8>, bool) = fixture
            .store
            .profile
            .database()
            .read(|c| {
                Ok((
                    c.query_row(
                        "SELECT selection FROM channel_decision_work WHERE job=?1 AND channel=?2",
                        params![
                            binding.job.as_slice(),
                            binding.channel.as_bytes().as_slice()
                        ],
                        |row| row.get(0),
                    )?,
                    c.query_row(
                        "SELECT retired FROM event_ancestry_queries WHERE query=?1",
                        [id.as_slice()],
                        |row| row.get(0),
                    )?,
                ))
            })
            .unwrap();
        assert_eq!(selection, id);
        assert!(
            !retired,
            "a stale caller must not retire another query scope"
        );
    }
}

#[test]
fn channel_decision_stale_ancestry_reset_rolls_back_retirement_on_lost_update() {
    use crate::eventlog::{
        repository::order::{CausalOrder, OrderReadiness, OrderWorkBudget},
        sync::network::PreparationBudget,
    };
    use crate::node::channel::graph::preparing::PreparingGraph;
    let (fixture, mut binding, id) = pending_channel_decision_fixture(2);
    let repository = fixture.log.repository().unwrap();
    repository
        .append(&Event::new(
            &fixture.sender,
            fixture.channel,
            1001,
            vec![fixture.messages.last().unwrap().id],
            1001,
            1001,
            EventKind::Message,
            vec![1],
        ))
        .unwrap();
    for _ in 0..128 {
        if repository
            .order_step(
                &fixture.channel,
                CausalOrder::Logical,
                OrderWorkBudget::default(),
            )
            .unwrap()
            .readiness
            == OrderReadiness::Ready
        {
            break;
        }
    }
    let current = repository
        .order_generation(&fixture.channel, CausalOrder::Logical)
        .unwrap()
        .unwrap();
    assert_eq!(current.job, binding.source_job);
    binding.revision = current.source_revision;
    fixture.store.profile.database().transaction(|c| {
        c.execute_batch("CREATE TEMP TRIGGER block_decision_reset BEFORE UPDATE OF selection ON channel_decision_work WHEN NEW.selection IS NULL BEGIN SELECT RAISE(IGNORE); END;")?;
        Ok(())
    }).unwrap();
    let graph = PreparingGraph::open(
        fixture.store.profile.clone(),
        repository,
        binding,
        PreparationBudget::default(),
    )
    .unwrap();
    assert!(matches!(graph.prepare(), Err(LogError::StaleCursor)));
    let (selection, retired): (Vec<u8>, bool) = fixture
        .store
        .profile
        .database()
        .read(|c| {
            Ok((
                c.query_row(
                    "SELECT selection FROM channel_decision_work WHERE job=?1 AND channel=?2",
                    params![
                        binding.job.as_slice(),
                        binding.channel.as_bytes().as_slice()
                    ],
                    |row| row.get(0),
                )?,
                c.query_row(
                    "SELECT retired FROM event_ancestry_queries WHERE query=?1",
                    [id.as_slice()],
                    |row| row.get(0),
                )?,
            ))
        })
        .unwrap();
    assert_eq!(selection, id);
    assert!(
        !retired,
        "a rejected pointer update must roll back child retirement"
    );
    fixture
        .store
        .profile
        .database()
        .transaction(|c| {
            c.execute_batch("DROP TRIGGER block_decision_reset;")?;
            Ok(())
        })
        .unwrap();
    assert!(
        !graph.prepare().unwrap(),
        "releasing the veto must permit the bounded reset"
    );
}

fn pending_channel_decision_fixture(
    count: usize,
) -> (
    Fixture,
    crate::node::channel::graph::preparing::DecisionBinding,
    [u8; 16],
) {
    use crate::eventlog::sync::network::PreparationBudget;
    use crate::node::channel::graph::{
        AuthorityGraph,
        preparing::{DecisionBinding, PreparingGraph},
    };
    let fixture = Fixture::new(count);
    fixture.project();
    let source = fixture
        .store
        .source_binding(fixture.channel)
        .unwrap()
        .unwrap();
    let binding = DecisionBinding {
        job: source.job,
        source_job: source.job,
        revision: source.revision,
        channel: fixture.channel,
        event: fixture.messages[count - 2].id,
    };
    let graph = PreparingGraph::open(
        fixture.store.profile.clone(),
        fixture.log.repository().unwrap(),
        binding,
        PreparationBudget::default(),
    )
    .unwrap();
    let mut ready = false;
    for _ in 0..32 {
        if graph.prepare().unwrap() {
            ready = true;
            break;
        }
    }
    assert!(ready);
    assert!(!graph.descends(binding.event, fixture.genesis).unwrap());
    assert!(graph.pending());
    let selection: Vec<u8> = fixture
        .store
        .profile
        .database()
        .read(|c| {
            c.query_row(
                "SELECT selection FROM channel_decision_work WHERE job=?1 AND channel=?2",
                params![
                    binding.job.as_slice(),
                    binding.channel.as_bytes().as_slice()
                ],
                |row| row.get(0),
            )
            .map_err(Into::into)
        })
        .unwrap();
    drop(graph);
    (fixture, binding, selection.try_into().unwrap())
}

#[test]
fn channel_decision_replay_flushes_only_when_suspended_and_rechecks_ownership() {
    use crate::eventlog::sync::network::PreparationBudget;
    use crate::node::channel::graph::{
        AuthorityGraph, PredicateProgress,
        preparing::{DecisionBinding, PreparingGraph},
    };
    let fixture = Fixture::new(2);
    fixture.project();
    let source = fixture
        .store
        .source_binding(fixture.channel)
        .unwrap()
        .unwrap();
    let open = |event| {
        PreparingGraph::open(
            fixture.store.profile.clone(),
            fixture.log.repository().unwrap(),
            DecisionBinding {
                job: source.job,
                source_job: source.job,
                revision: source.revision,
                channel: fixture.channel,
                event,
            },
            PreparationBudget {
                rows: 1,
                ..Default::default()
            },
        )
        .unwrap()
    };
    let id = fixture.messages[0].id;
    let initial = open(id);
    for _ in 0..16 {
        if initial.prepare().unwrap() {
            break;
        }
    }
    let graph = open(id).for_replay();
    let db = fixture.store.profile.database();
    let changes = || db.read(|c| Ok(c.total_changes())).unwrap();
    let before = changes();
    graph
        .save_predicate(b"cursor", Some(b"first"), None)
        .unwrap();
    graph
        .save_predicate(b"cursor", Some(b"last"), None)
        .unwrap();
    graph.save_predicate(b"done", None, Some(false)).unwrap();
    assert!(matches!(
        graph.predicate(b"done").unwrap(),
        PredicateProgress::Complete(false)
    ));
    assert!(!graph.suspend_if_pending().unwrap());
    assert_eq!(changes(), before);
    assert!(graph.admit_fact(256).unwrap());
    assert!(!graph.admit_fact(256).unwrap());
    db.transaction(|c| {
        c.execute_batch("CREATE TEMP TRIGGER reject_flush BEFORE INSERT ON channel_decision_answers WHEN NEW.key=x'646f6e65' BEGIN SELECT RAISE(ABORT,'test'); END;")?;
        Ok(())
    }).unwrap();
    assert!(graph.suspend_if_pending().is_err());
    let resumed = open(id);
    assert!(matches!(
        resumed.predicate(b"cursor").unwrap(),
        PredicateProgress::Scan(None)
    ));
    db.transaction(|c| {
        c.execute_batch("DROP TRIGGER reject_flush")?;
        Ok(())
    })
    .unwrap();
    assert!(graph.suspend_if_pending().unwrap());
    assert!(
        matches!(resumed.predicate(b"cursor").unwrap(), PredicateProgress::Scan(Some(v)) if v==b"last")
    );
    assert!(matches!(
        resumed.predicate(b"done").unwrap(),
        PredicateProgress::Complete(false)
    ));
    let stale = open(id).for_replay();
    stale.save_predicate(b"local", None, Some(true)).unwrap();
    let next = open(fixture.messages[1].id);
    for _ in 0..16 {
        if next.prepare().unwrap() {
            break;
        }
    }
    assert!(matches!(
        stale.predicate(b"local"),
        Err(LogError::StaleCursor)
    ));
    assert!(stale.admit_fact(256).unwrap());
    assert!(!stale.admit_fact(256).unwrap());
    assert!(matches!(
        stale.suspend_if_pending(),
        Err(LogError::StaleCursor)
    ));
    assert!(matches!(
        next.predicate(b"local").unwrap(),
        PredicateProgress::Scan(None)
    ));
}

#[test]
fn channel_decision_replacement_rejects_old_predicate_publication() {
    use crate::eventlog::sync::network::PreparationBudget;
    use crate::node::channel::graph::{AuthorityGraph, preparing::PreparingGraph};
    let fixture = Fixture::new(2);
    fixture.project();
    let repository = fixture.log.repository().unwrap();
    let source = fixture
        .store
        .source_binding(fixture.channel)
        .unwrap()
        .unwrap();
    let first = PreparingGraph::open(
        fixture.store.profile.clone(),
        repository,
        crate::node::channel::graph::preparing::DecisionBinding {
            job: source.job,
            source_job: source.job,
            revision: source.revision,
            channel: fixture.channel,
            event: fixture.messages[0].id,
        },
        PreparationBudget::default(),
    )
    .unwrap();
    while !first.prepare().unwrap() {}
    first
        .save_predicate(b"predicate", None, Some(true))
        .unwrap();
    let next = PreparingGraph::open(
        fixture.store.profile.clone(),
        repository,
        crate::node::channel::graph::preparing::DecisionBinding {
            job: source.job,
            source_job: source.job,
            revision: source.revision,
            channel: fixture.channel,
            event: fixture.messages[1].id,
        },
        PreparationBudget::default(),
    )
    .unwrap();
    let db = fixture.store.profile.database();
    db.transaction(|c| {
        c.execute_batch("CREATE TEMP TRIGGER skip_decision_replacement BEFORE UPDATE OF event ON channel_decision_work BEGIN SELECT RAISE(IGNORE); END;")?;
        Ok(())
    }).unwrap();
    assert!(matches!(next.prepare(), Err(LogError::StaleCursor)));
    assert!(matches!(
        first.predicate(b"predicate").unwrap(),
        crate::node::channel::graph::PredicateProgress::Complete(true)
    ));
    db.transaction(|c| {
        c.execute_batch("DROP TRIGGER skip_decision_replacement")?;
        Ok(())
    })
    .unwrap();
    let changes = || db.read(|c| Ok(c.total_changes())).unwrap();
    let before = changes();
    assert!(next.prepare().unwrap());
    // One retired answer and a single in-place reset of the same job key.
    assert_eq!(changes() - before, 2);
    assert!(
        matches!(
            first.save_predicate(b"predicate", None, Some(true)),
            Err(LogError::StaleCursor)
        ),
        "an old private reducer must not contaminate the next event's answers"
    );
    assert!(matches!(
        first.predicate(b"predicate"),
        Err(LogError::StaleCursor)
    ));
    assert!(matches!(
        next.predicate(b"predicate").unwrap(),
        crate::node::channel::graph::PredicateProgress::Scan(None)
    ));
    next.save_predicate(b"predicate", None, Some(false))
        .unwrap();
    fixture
        .store
        .profile
        .database()
        .transaction(|c| next.complete_on(c))
        .unwrap();
    assert!(
        matches!(
            next.save_predicate(b"late", None, Some(true)),
            Err(LogError::StaleCursor)
        ),
        "a completed decision is immutable"
    );
}

#[test]
fn visible_projection_shares_capture_and_rechecks_the_published_row() {
    use crate::node::channel::projection_facts::LOAD_PROJECTION_SQL;
    use crate::storage::database::observations::READ_GUARDS;
    use rusqlite::StatementStatus;

    let fixture = Fixture::new(1);
    fixture.project();
    let store = &fixture.store;
    let db = store.profile.database();
    let visible = |capture| {
        db.read(|c| {
            store.visible_local_state_on(c, fixture.channel, fixture.messages[0].id, |_| capture)
        })
        .unwrap()
        .unwrap()
    };
    let runs = |sql: &str| {
        db.read(|c| Ok(c.prepare_cached(sql)?.reset_status(StatementStatus::Run)))
            .unwrap()
    };
    let _ = runs(current::VISIBLE_STATE_SQL);
    let _ = runs(current::VISIBLE_PUBLICATION_SQL);
    let _ = runs(LOAD_PROJECTION_SQL);
    assert!(visible(false).projection.is_none());
    assert_eq!(runs(current::VISIBLE_STATE_SQL), 1);
    assert_eq!(runs(current::VISIBLE_PUBLICATION_SQL), 0);
    assert_eq!(runs(LOAD_PROJECTION_SQL), 0, "page hit needs no reducer");
    let _ = runs(current::PUBLISHED_PROJECTION_SQL);
    let _ = runs(current::CHECK_SOURCE_SQL);
    let source_sql = crate::node::channel::graph::REQUIRE_SOURCE_SQL;
    let _ = runs(source_sql);
    let before = READ_GUARDS.get();
    let captured = visible(true).projection.unwrap();
    assert_eq!(READ_GUARDS.get() - before, 1);
    store.restore_visible_projection(captured).unwrap();
    assert_eq!(
        READ_GUARDS.get() - before,
        2,
        "capture first, then validate the source on the last member page"
    );
    assert_eq!(runs(current::PUBLISHED_PROJECTION_SQL), 1);
    assert_eq!(runs(current::VISIBLE_PUBLICATION_SQL), 1);
    assert_eq!(runs(current::VISIBLE_STATE_SQL), 0);
    assert_eq!(runs(LOAD_PROJECTION_SQL), 1);
    assert_eq!(runs(current::CHECK_SOURCE_SQL), 1);
    assert_eq!(
        runs(source_sql),
        3,
        "visibility, capture and the final member page"
    );

    let foreign = Fixture::new(1);
    let captured = visible(true).projection.unwrap();
    assert!(matches!(
        foreign.store.restore_visible_projection(captured),
        Err(LogError::StaleCursor)
    ));

    // The graph still contains this job. Losing only the publication must
    // nevertheless invalidate the captured rows after we released the guard.
    let captured = visible(true).projection.unwrap();
    db.transaction(|c| {
        assert_eq!(
            c.execute(
                "DELETE FROM channel_current WHERE channel=?1",
                [fixture.channel.as_bytes().as_slice()]
            )?,
            1
        );
        Ok(())
    })
    .unwrap();
    assert!(matches!(
        store.restore_visible_projection(captured),
        Err(LogError::StaleCursor)
    ));
}

#[test]
fn channel_canonical_readiness_does_not_publish_history_before_recall_attempt() {
    let fixture = Fixture::new(1);
    assert!(!fixture.store.history_read_ready(fixture.channel).unwrap());
    assert!(matches!(
        fixture
            .store
            .content_visible(fixture.channel, fixture.messages[0].id),
        Err(LogError::StaleCursor)
    ));
    fixture.project();
    assert!(fixture.store.history_read_ready(fixture.channel).unwrap());
    let target = fixture.messages[0].id;
    let recall = Event::new(
        &fixture.sender,
        fixture.channel,
        4,
        vec![target],
        4,
        4,
        EventKind::Delete,
        vec![0],
    );
    fixture.log.repository().unwrap().append(&recall).unwrap();
    assert!(!fixture.store.history_read_ready(fixture.channel).unwrap());
    fixture.project();
    assert!(
        fixture
            .store
            .source_binding(fixture.channel)
            .unwrap()
            .is_some()
    );
    assert!(
        matches!(
            fixture.store.content_visible(fixture.channel, target),
            Err(LogError::StaleCursor)
        ),
        "canonical readiness exposed history while an admitted recall had not been attempted"
    );
    assert!(matches!(
        fixture
            .store
            .profile
            .database()
            .read(|c| fixture.store.visible_local_state_on(
                c,
                fixture.channel,
                target,
                |_| panic!("blocked history opened a projection"),
            )),
        Err(LogError::StaleCursor)
    ));
    let before = fixture.log.repository().unwrap().body_read_counts();
    let source = fixture
        .store
        .source_binding(fixture.channel)
        .unwrap()
        .unwrap();
    // Unknown target identities keep their exact retry, but do not indefinitely
    // block unrelated readable history after the first authorization attempt.
    fixture
        .store
        .defer_recall(&source, recall.id, Some(target))
        .unwrap();
    assert!(fixture.store.history_read_ready(fixture.channel).unwrap());
    assert!(
        fixture
            .store
            .content_visible(fixture.channel, target)
            .unwrap()
    );
    fixture
        .store
        .profile
        .database()
        .transaction(|c| recall::wake_on(c, fixture.channel, target))
        .unwrap();
    assert!(!fixture.store.history_read_ready(fixture.channel).unwrap());
    assert_eq!(
        fixture.store.recall_page(&source).unwrap().ids,
        vec![recall.id]
    );
    assert!(!fixture.store.history_read_ready(fixture.channel).unwrap());
    fixture
        .store
        .defer_recall(&source, recall.id, None)
        .unwrap();
    assert!(fixture.store.history_read_ready(fixture.channel).unwrap());
    assert_eq!(fixture.log.repository().unwrap().body_read_counts(), before);
}

#[test]
fn channel_logical_retirement_reclaims_orphan_facts_in_bounded_turns() {
    let fixture = Fixture::new(257);
    fixture.project();
    let counts = || {
        fixture
            .store
            .profile
            .database()
            .read(|c| {
                let facts: i64 = c.query_row(
                    "SELECT count(*) FROM channel_event_authority WHERE channel=?1",
                    [fixture.channel.as_bytes().as_slice()],
                    |r| r.get(0),
                )?;
                let current: i64 = c.query_row(
                    "SELECT count(*) FROM channel_current WHERE channel=?1",
                    [fixture.channel.as_bytes().as_slice()],
                    |r| r.get(0),
                )?;
                let retained: i64 = c.query_row(
                    "SELECT count(*) FROM retained_events WHERE domain=?1 AND conversation=?2",
                    params![
                        b"MeshPartEventsV1".as_slice(),
                        fixture.channel.as_bytes().as_slice()
                    ],
                    |r| r.get(0),
                )?;
                let receivers: i64 = c.query_row(
                    "SELECT count(*) FROM channel_receivers WHERE channel=?1",
                    [fixture.channel.as_bytes().as_slice()],
                    |r| r.get(0),
                )?;
                Ok((facts, current, retained, receivers))
            })
            .unwrap()
    };
    let initial = counts();
    assert!(initial.0 >= 257);
    fixture
        .log
        .repository()
        .unwrap()
        .begin_retirement(&fixture.channel)
        .unwrap();
    let reads = fixture.log.repository().unwrap().body_read_counts();
    let mut turns = 0;
    loop {
        let work = fixture.store.retire_orphan_step(7).unwrap();
        assert!(work <= 7, "retirement exceeded caller row budget");
        if work == 0 {
            break;
        }
        turns += 1;
        assert!(
            turns < 2000,
            "retirement did not finish without another channel read"
        );
    }
    let final_counts = counts();
    assert_eq!((final_counts.0, final_counts.1), (0, 0));
    assert_eq!(
        final_counts.2, initial.2,
        "derived cleanup must not replace event retirement"
    );
    assert_eq!(
        final_counts.3, initial.3,
        "consumed receiver state is not disposable projection data"
    );
    assert_eq!(fixture.log.repository().unwrap().body_read_counts(), reads);
    assert!(turns > 257 / 7);
}

#[test]
fn channel_legacy_scan_amortizes_ordinary_prefix_commits_and_stays_quiet_when_ready() {
    use crate::eventlog::{
        repository::order::{CausalOrder, OrderReadiness, OrderWorkBudget},
        sync::network::PreparationBudget,
    };
    for count in [128, 256] {
        let fixture = Fixture::new(count);
        let repository = fixture.log.repository().unwrap();
        for _ in 0..20 * (count + 2) {
            if repository
                .order_step(
                    &fixture.channel,
                    CausalOrder::Logical,
                    OrderWorkBudget::default(),
                )
                .unwrap()
                .readiness
                == OrderReadiness::Ready
            {
                break;
            }
        }
        let generation = repository
            .order_generation(&fixture.channel, CausalOrder::Logical)
            .unwrap()
            .expect("canonical fixture order must be ready");
        let database = fixture.store.profile.database();
        let scan_rank = || {
            database.read(|c| {
            c.query_row("SELECT COALESCE((SELECT next_rank FROM channel_legacy_scan WHERE job=?1 AND channel=?2),0)",
                params![generation.job.as_slice(), fixture.channel.as_bytes().as_slice()], |r| r.get::<_, i64>(0))
                .map_err(LogError::from)
        }).unwrap()
        };
        let budget = PreparationBudget::default();
        // Complete the two control-header classifications before measuring the
        // ordinary prefix. No canonical reducer decision has run yet.
        for _ in 0..count + 2 {
            if scan_rank() >= 2 {
                break;
            }
            fixture
                .store
                .project_step_with_budget(repository, &fixture.me, fixture.channel, budget)
                .unwrap();
        }
        let initial_rank = scan_rank();
        assert!(initial_rank >= 2 && initial_rank < generation.count as i64);
        let before_reads = repository.body_read_counts();
        let before_commits = database.successful_write_commits();
        let mut largest_prefix = 0;
        let mut finished = false;
        for _ in 0..count + 2 {
            let before = scan_rank();
            if before == generation.count as i64 {
                finished = true;
                break;
            }
            let step = fixture
                .store
                .project_step_with_budget(repository, &fixture.me, fixture.channel, budget)
                .unwrap();
            assert!(
                step.rows <= budget.rows
                    && step.edges <= budget.edges
                    && step.bytes <= budget.bytes
            );
            let after = scan_rank();
            assert!(
                after > before,
                "ordinary prefix scan must make durable progress"
            );
            largest_prefix = largest_prefix.max(after - before);
        }
        assert!(
            finished,
            "legacy header scan must finish before reducer replay"
        );
        assert_eq!(
            repository.body_read_counts(),
            before_reads,
            "legacy classification must not open message bodies"
        );
        let remaining = usize::try_from(generation.count as i64 - initial_rank).unwrap();
        let page_commits = remaining.div_ceil(budget.rows) + 1;
        let commits = database.successful_write_commits() - before_commits;
        assert!(
            commits <= page_commits,
            "{count} ordinary messages: legacy prefix scan used {commits} durable commits, expected at most {page_commits} bounded-page commits"
        );
        assert!(
            largest_prefix > 1,
            "a default turn must scan multiple ordinary headers"
        );
        fixture.project();
        let ready_reads = repository.body_read_counts();
        let ready_commits = database.successful_write_commits();
        let ready_changes = || database.read(|c| Ok(c.total_changes())).unwrap();
        let changes = ready_changes();
        for _ in 0..4 {
            let step = fixture
                .store
                .project_step_with_budget(repository, &fixture.me, fixture.channel, budget)
                .unwrap();
            assert!(step.ready);
            assert_eq!((step.rows, step.edges, step.bytes), (0, 0, 0));
        }
        assert_eq!(
            ready_changes(),
            changes,
            "unchanged completed scopes must not rewrite derived state"
        );
        assert_eq!(database.successful_write_commits(), ready_commits);
        assert_eq!(repository.body_read_counts(), ready_reads);
    }
}

#[test]
fn channel_legacy_departure_yields_a_charged_two_row_remainder() {
    use crate::eventlog::sync::network::PreparationBudget;
    let f = Fixture::new(0);
    f.project();
    let (parents, lamport) = f.log.prepare(&f.channel).unwrap();
    let leave = Event::new(
        &f.me,
        f.channel,
        1,
        parents,
        lamport,
        3,
        EventKind::ChannelLeave,
        vec![],
    );
    let repository = f.log.repository().unwrap();
    repository.append(&leave).unwrap();
    let budget = PreparationBudget {
        rows: 2,
        ..Default::default()
    };
    let mut yielded = false;
    for _ in 0..128 {
        let step = f
            .store
            .project_step_with_budget(repository, &f.me, f.channel, budget)
            .unwrap();
        assert!(
            step.rows <= budget.rows && step.edges <= budget.edges && step.bytes <= budget.bytes
        );
        let retained: bool = f.store.profile.database().read(|c| {
            c.query_row("SELECT EXISTS(SELECT 1 FROM channel_legacy_scan WHERE channel=?1 AND next_rank=2)",
                [f.channel.as_bytes().as_slice()], |r|r.get(0)).map_err(LogError::from)
        }).unwrap();
        if !step.ready
            && step.rows == 1
            && step.bytes == std::mem::size_of::<crate::eventlog::repository::EventHeader>()
            && retained
        {
            yielded = true;
            break;
        }
    }
    assert!(
        yielded,
        "a valid two-row remainder must yield after its charged departure header"
    );
    f.project();
    assert!(
        f.store
            .published_projection(f.channel)
            .unwrap()
            .unwrap()
            .is_authorized(leave.id)
            .unwrap(),
        "yielding must preserve the exact signed departure for its later complete allowance"
    );
}

#[test]
fn indexed_book_preserves_acceptance_retry_ticket_and_sender_position() {
    let fixture = Fixture::new(0);
    let repository = fixture.log.repository().unwrap();
    let channel = ConversationId::new([29; 32]);
    let own = fixture.me.user_id();
    let mut meta = ChannelMeta {
        name: "acceptance checkpoint".into(),
        members: vec![fixture.sender.public(), fixture.me.public()],
        epoch: 0,
        owner: fixture.sender.user_id(),
    };
    let invitation = Event::new(
        &fixture.sender,
        channel,
        1,
        vec![],
        1,
        1,
        EventKind::MembershipChange,
        meta.encode_invitation(),
    );
    repository.append(&invitation).unwrap();
    let project = || {
        for _ in 0..1024 {
            if fixture
                .store
                .project_step(repository, &fixture.me, channel)
                .unwrap()
            {
                return fixture.store.current_state(channel).unwrap().unwrap();
            }
        }
        panic!("acceptance fixture projection did not settle");
    };
    let mut book = crate::node::channel::ChannelBook::new();
    book.install_indexed_state(project());
    assert!(book.state(&channel).unwrap().pending_invite());
    assert!(book.pending_acceptances(&own).is_empty());
    let sent_before = {
        let state = book.state_mut(&channel).unwrap();
        let mut sender = crate::channel::sender_key::SenderKey::generate();
        let (_, mut message_key) = sender.try_ratchet().unwrap();
        zeroize::Zeroize::zeroize(&mut message_key);
        state.import_my_sender(0, sender);
        state.export_my_senders()
    };
    let acceptance = Event::new(
        &fixture.me,
        channel,
        1,
        vec![invitation.id],
        2,
        2,
        EventKind::ChannelAccept,
        Vec::new(),
    );
    repository.append(&acceptance).unwrap();
    let canonical = project();
    assert!(canonical.accepted_event_id() == Some(acceptance.id));
    let expected_members = canonical.members().to_vec();
    book.install_indexed_state(canonical);
    let installed = book.state(&channel).unwrap();
    assert!(installed.accepted_event_id() == Some(acceptance.id));
    assert!(!installed.pending_invite());
    assert!(installed.export_my_senders() == sent_before);
    assert!(book.pending_acceptances(&own) == vec![(channel, expected_members)]);

    // A fresh invitation clears the old local cutoff and retry ticket. Its new
    // epoch also retires the prior sender, preserving the indexed key policy.
    meta.members = vec![fixture.sender.public()];
    meta.epoch = 1;
    let removal = Event::new(
        &fixture.sender,
        channel,
        2,
        vec![acceptance.id],
        3,
        3,
        EventKind::MembershipChange,
        meta.encode(),
    );
    repository.append(&removal).unwrap();
    meta.members.push(fixture.me.public());
    meta.epoch = 2;
    let reinvitation = Event::new(
        &fixture.sender,
        channel,
        3,
        vec![removal.id],
        4,
        4,
        EventKind::MembershipChange,
        meta.encode_invitation(),
    );
    repository.append(&reinvitation).unwrap();
    let canonical = project();
    assert!(canonical.pending_invite());
    assert!(canonical.accepted_event_id().is_none());
    book.install_indexed_state(canonical);
    let installed = book.state(&channel).unwrap();
    assert!(installed.pending_invite());
    assert!(installed.accepted_event_id().is_none());
    assert!(installed.export_my_senders().is_empty());
    assert!(book.pending_acceptances(&own).is_empty());
}

#[test]
fn runtime_completion_hands_off_only_removed_work_with_a_remaining_lane() {
    let fixture = Fixture::new(0);
    let first = fixture.channel;
    let second = ConversationId::new([33; 32]);
    let absent = ConversationId::new([44; 32]);
    assert!(fixture.store.next_runtime(None).unwrap().is_none());
    fixture.store.queue_runtime(first).unwrap();
    fixture.store.queue_runtime(second).unwrap();
    assert!(!fixture.store.finish_runtime(absent, None).unwrap());
    assert!(fixture.store.finish_runtime(first, None).unwrap());
    assert_eq!(
        fixture.store.next_runtime(None).unwrap().map(|row| row.0),
        Some(second)
    );
    assert!(!fixture.store.finish_runtime(first, None).unwrap());
    assert!(!fixture.store.finish_runtime(second, None).unwrap());
    assert!(fixture.store.next_runtime(None).unwrap().is_none());
    assert!(!fixture.store.finish_runtime(second, None).unwrap());
}

#[test]
fn channel_legacy_scan_rejects_cursor_beyond_actual_source_before_body_reads() {
    use crate::eventlog::{
        repository::order::{CausalOrder, OrderReadiness, OrderWorkBudget},
        sync::network::PreparationBudget,
    };
    let fixture = Fixture::new(2);
    let repository = fixture.log.repository().unwrap();
    for _ in 0..128 {
        if repository
            .order_step(
                &fixture.channel,
                CausalOrder::Logical,
                OrderWorkBudget::default(),
            )
            .unwrap()
            .readiness
            == OrderReadiness::Ready
        {
            break;
        }
    }
    let generation = repository
        .order_generation(&fixture.channel, CausalOrder::Logical)
        .unwrap()
        .expect("fixture order must be ready before cursor corruption");
    let next = i64::try_from(generation.count).unwrap() + 1;
    fixture
        .store
        .profile
        .database()
        .transaction(|c| {
            c.execute(
                "INSERT INTO channel_legacy_scan VALUES(?1,?2,?3,0)",
                params![
                    generation.job.as_slice(),
                    fixture.channel.as_bytes().as_slice(),
                    next
                ],
            )?;
            Ok(())
        })
        .unwrap();
    let before = repository.body_read_counts();
    assert!(matches!(
        fixture.store.project_step_with_budget(
            repository,
            &fixture.me,
            fixture.channel,
            PreparationBudget::default(),
        ),
        Err(LogError::StaleCursor)
    ));
    assert_eq!(repository.body_read_counts(), before);
}

#[test]
fn channel_hot_source_queries_reuse_prepared_vms_and_read_fresh_state() {
    use crate::node::channel::{graph, projection_facts};
    use crate::storage::profile::participant::event_ownership;
    use rusqlite::StatementStatus;

    let fixture = Fixture::new(1);
    fixture.project();
    let source = fixture
        .store
        .source_binding(fixture.channel)
        .unwrap()
        .unwrap();
    let database = fixture.store.profile.database();
    let owner = database
        .read(|c| event_ownership::capture_event_owner_on(c, &fixture.account.public()))
        .unwrap();
    // Remove fixture preparation from the measured window. Observe SQLite's
    // real VM run counts without executing the observing statements ourselves.
    database
        .read(|c| {
            c.flush_prepared_statement_cache();
            Ok(())
        })
        .unwrap();
    let missing = ConversationId::new([239; 32]);
    let mut stamp = None;
    for _ in 0..4 {
        let binding = fixture
            .store
            .source_binding(fixture.channel)
            .unwrap()
            .unwrap();
        assert!(fixture.store.source_binding(missing).unwrap().is_none());
        use crate::storage::database::observations::READ_GUARDS;
        let before = READ_GUARDS.get();
        let (_, paired) = fixture
            .store
            .current_state_with_source(fixture.channel)
            .unwrap()
            .unwrap();
        assert!(paired == binding);
        assert_eq!(READ_GUARDS.get() - before, 1, "state and publication");
        assert!(fixture.store.current_state(missing).unwrap().is_none());
        let current = fixture.store.control_stamp(&binding).unwrap();
        assert_eq!(*stamp.get_or_insert(current), current);
        let before = READ_GUARDS.get();
        assert!(
            fixture
                .store
                .published_projection(fixture.channel)
                .unwrap()
                .is_some()
        );
        assert_eq!(
            READ_GUARDS.get() - before,
            2,
            "capture first, then validate the source on the last member page"
        );
        let before = READ_GUARDS.get();
        assert!(
            fixture
                .store
                .published_projection(missing)
                .unwrap()
                .is_none()
        );
        assert_eq!(READ_GUARDS.get() - before, 1, "missing publication");
        database
            .read(|c| {
                graph::require_source_on(c, source.channel, source.job, source.revision)?;
                graph::require_source_prefix_on(c, source.channel, source.job, source.revision)?;
                assert!(matches!(
                    graph::require_source_on(c, missing, source.job, source.revision),
                    Err(LogError::StaleCursor)
                ));
                event_ownership::check_event_owner_on(c, &owner)
            })
            .unwrap();
    }
    let revision_runs = database
        .read(|c| {
            Ok(c.prepare_cached(
                crate::node::channel_account_authority::AuthorityHistory::SOURCE_REVISION_SQL,
            )?
            .get_status(StatementStatus::Run))
        })
        .unwrap();
    assert_eq!(
        revision_runs, 0,
        "published binding already includes the revision"
    );
    for _ in 0..4 {
        projection_facts::ProjectionFacts::load(
            fixture.store.profile.clone(),
            source.job,
            source.channel,
        )
        .unwrap();
    }
    let runs = database
        .read(|c| {
            [
                graph::REQUIRE_SOURCE_SQL,
                graph::REQUIRE_SOURCE_PREFIX_SQL,
                event_ownership::CHECK_EVENT_OWNER_SQL,
                current::PUBLISHED_PROJECTION_SQL,
                projection_facts::LOAD_PROJECTION_SQL,
                crate::node::channel_account_authority::AuthorityHistory::SOURCE_REVISION_SQL,
                current::CHECK_SOURCE_SQL,
                current::CONTROL_RANK_SQL,
                current::CURRENT_STATE_SQL,
            ]
            .into_iter()
            .map(|sql| {
                let statement = c.prepare_cached(sql)?;
                Ok((
                    statement.get_status(StatementStatus::Run),
                    statement.get_status(StatementStatus::RePrepare),
                ))
            })
            .collect::<Result<Vec<_>, LogError>>()
        })
        .unwrap();

    let (observed, control, ready) = fixture.store.history_send_status(fixture.channel).unwrap();
    assert!(observed == source);
    assert_eq!(Some(control), stamp);
    assert_eq!(ready, None);
    assert!(matches!(
        fixture.store.history_send_status(missing),
        Err(LogError::StaleCursor)
    ));

    // An ordinary append invalidates exact current authority immediately even
    // when the same compiled query has just returned a positive result.
    let captured = database
        .read(|c| {
            fixture
                .store
                .visible_local_state_on(c, fixture.channel, fixture.messages[0].id, |_| true)
        })
        .unwrap()
        .unwrap()
        .projection
        .unwrap();
    let rename = Event::new(
        &fixture.sender,
        fixture.channel,
        100,
        vec![fixture.genesis],
        100,
        100,
        EventKind::ChannelRename,
        b"fresh title".to_vec(),
    );
    fixture.log.repository().unwrap().append(&rename).unwrap();
    assert!(
        matches!(
            fixture.store.restore_visible_projection(captured),
            Err(LogError::StaleCursor)
        ),
        "an append after capture must invalidate the canonical source"
    );
    assert!(matches!(
        fixture.store.published_projection(fixture.channel),
        Err(LogError::StaleCursor)
    ));
    let decoded = fixture.store.state_hydrations();
    assert!(matches!(
        fixture.store.current_state(fixture.channel),
        Err(LogError::StaleCursor)
    ));
    assert_eq!(fixture.store.state_hydrations(), decoded);
    assert!(matches!(
        fixture.store.control_stamp(&source),
        Err(LogError::StaleCursor)
    ));
    assert!(matches!(
        fixture.store.history_send_status(fixture.channel),
        Err(LogError::StaleCursor)
    ));
    fixture.project();
    let renamed = fixture
        .store
        .source_binding(fixture.channel)
        .unwrap()
        .unwrap();
    assert!(fixture.store.control_stamp(&renamed).unwrap() > stamp.unwrap());
    let (state, paired) = fixture
        .store
        .current_state_with_source(fixture.channel)
        .unwrap()
        .unwrap();
    assert_eq!(state.name(), "fresh title");
    assert!(paired == renamed && paired != source);

    // Reusing bytecode must not revive an event owner after A -> B -> A.
    use crate::storage::profile::participant::{finish_adoption, prepare_adoption};
    let next = Account::generate();
    prepare_adoption(database, &fixture.account.public(), &next.public()).unwrap();
    finish_adoption(database, &next.public()).unwrap();
    prepare_adoption(database, &next.public(), &fixture.account.public()).unwrap();
    finish_adoption(database, &fixture.account.public()).unwrap();
    assert!(matches!(
        database.read(|c| event_ownership::check_event_owner_on(c, &owner)),
        Err(LogError::StaleCursor)
    ));
    assert!(matches!(
        fixture.store.current_state(fixture.channel),
        Err(LogError::StaleCursor)
    ));
    assert!(matches!(
        fixture.store.control_stamp(&renamed),
        Err(LogError::StaleCursor)
    ));
    assert!(matches!(
        fixture.store.history_send_status(fixture.channel),
        Err(LogError::StaleCursor)
    ));
    let current_owner = database
        .read(|c| event_ownership::capture_event_owner_on(c, &fixture.account.public()))
        .unwrap();
    database
        .read(|c| event_ownership::check_event_owner_on(c, &current_owner))
        .unwrap();

    assert_eq!(
        runs[5],
        (4, 0),
        "one source query per independently loaded reducer"
    );
    assert_eq!(
        runs[6],
        (4, 0),
        "only independently supplied sources need a second binding lookup"
    );
    // One statement per stamp, still one covering seek per control kind.
    assert_eq!(runs[7], (4, 0));
    assert_eq!(runs[8], (8, 0), "four local hits and four missing states");
    assert_eq!(runs[3], (16, 0), "only explicit bindings and projections");
    // Report all owners together: uncached Connection::query_row leaves each
    // observer with a newly compiled, never-run VM (zero), rather than >=4.
    assert!(
        runs.iter()
            .all(|(executions, recompilations)| *executions >= 4 && *recompilations == 0),
        "hot owner (VM executions, recompilations): {runs:?}"
    );
}

#[test]
fn channel_completed_causal_cut_reuses_facts_without_sql_writes() {
    let fixture = Fixture::new(130);
    fixture.project();
    let repository = fixture.log.repository().unwrap();
    let target = fixture.messages.last().unwrap().id;
    let first = fixture
        .store
        .causal_projection(repository, fixture.channel, target)
        .unwrap()
        .unwrap();
    assert_eq!(
        first.state.as_ref().unwrap().owner(),
        fixture.sender.user_id()
    );
    assert!(!first.contains_event(target).unwrap());
    let changes = || {
        fixture
            .store
            .profile
            .database()
            .read(|c| Ok(c.total_changes()))
            .unwrap()
    };
    let before = changes();
    for _ in 0..3 {
        let repeated = fixture
            .store
            .causal_projection(repository, fixture.channel, target)
            .unwrap()
            .unwrap();
        assert_eq!(
            repeated.state.as_ref().unwrap().owner(),
            fixture.sender.user_id()
        );
        assert!(!repeated.contains_event(target).unwrap());
    }
    assert_eq!(
        changes(),
        before,
        "unchanged historical membership must reuse its completed leased facts without rebuilding or retiring SQL selections"
    );
}

#[test]
fn channel_completed_causal_cut_distinguishes_roots_and_account_lifetime() {
    use crate::storage::profile::participant::{finish_adoption, prepare_adoption};
    let fixture = Fixture::new(3);
    fixture.project();
    let repository = fixture.log.repository().unwrap();
    let target = fixture.messages.last().unwrap().id;
    let excluded = fixture
        .store
        .causal_projection(repository, fixture.channel, target)
        .unwrap()
        .unwrap();
    let included = fixture
        .store
        .causal_projection_basis(repository, fixture.channel, &[target])
        .unwrap()
        .unwrap();
    assert!(!excluded.contains_event(target).unwrap());
    assert!(included.contains_event(target).unwrap());
    assert!(matches!(
        fixture
            .store
            .causal_projection_basis(repository, fixture.channel, &[]),
        Err(LogError::InvalidPageBudget)
    ));
    assert!(matches!(
        fixture
            .store
            .causal_projection_basis(repository, fixture.channel, &[target; 257]),
        Err(LogError::InvalidPageBudget)
    ));
    let database = fixture.store.profile.database();
    let next = Account::generate();
    prepare_adoption(database, &fixture.account.public(), &next.public()).unwrap();
    finish_adoption(database, &next.public()).unwrap();
    prepare_adoption(database, &next.public(), &fixture.account.public()).unwrap();
    finish_adoption(database, &fixture.account.public()).unwrap();
    assert!(
        matches!(
            fixture
                .store
                .causal_projection(repository, fixture.channel, target),
            Err(LogError::StaleCursor)
        ),
        "returning to the account must not revive an earlier completed causal owner"
    );
}

#[test]
fn channel_completed_causal_cut_eviction_preserves_borrowed_lease() {
    let fixture = Fixture::new(12);
    fixture.project();
    let repository = fixture.log.repository().unwrap();
    let first_target = fixture.messages[0].id;
    let held = fixture
        .store
        .causal_projection_basis(repository, fixture.channel, &[first_target])
        .unwrap()
        .unwrap();
    for message in &fixture.messages[1..9] {
        let cut = fixture
            .store
            .causal_projection_basis(repository, fixture.channel, &[message.id])
            .unwrap()
            .unwrap();
        assert!(cut.contains_event(message.id).unwrap());
    }
    let active = || {
        fixture
            .store
            .profile
            .database()
            .read(|c| {
                c.query_row(
                    "SELECT COUNT(*) FROM channel_projection_queries WHERE retired=0",
                    [],
                    |r| r.get::<_, i64>(0),
                )
                .map_err(Into::into)
            })
            .unwrap()
    };
    assert_eq!(
        active(),
        9,
        "eight cache owners plus the borrowed evicted cut"
    );
    assert!(
        held.contains_event(first_target).unwrap(),
        "eviction cannot destroy borrowed historical facts"
    );
    drop(held);
    assert_eq!(active(), 8, "last borrowed owner retires the evicted cut");
}

#[test]
fn channel_completed_causal_cut_rechecks_source_and_retirement() {
    let fixture = Fixture::new(3);
    fixture.project();
    let repository = fixture.log.repository().unwrap();
    let target = fixture.messages.last().unwrap().id;
    let held = fixture
        .store
        .causal_projection_basis(repository, fixture.channel, &[target])
        .unwrap()
        .unwrap();
    let tail = Event::new(
        &fixture.sender,
        fixture.channel,
        100,
        vec![target],
        100,
        100,
        EventKind::Message,
        vec![1],
    );
    repository.append(&tail).unwrap();
    fixture.project();
    assert!(matches!(
        held.contains_event(target),
        Err(LogError::StaleCursor)
    ));
    let current = fixture
        .store
        .causal_projection_basis(repository, fixture.channel, &[target])
        .unwrap()
        .unwrap();
    assert!(current.contains_event(target).unwrap());
    let changes = fixture
        .store
        .profile
        .database()
        .read(|c| Ok(c.total_changes()))
        .unwrap();
    let same = fixture
        .store
        .causal_projection_basis(repository, fixture.channel, &[target, target])
        .unwrap()
        .unwrap();
    assert!(same.contains_event(target).unwrap());
    assert_eq!(
        fixture
            .store
            .profile
            .database()
            .read(|c| Ok(c.total_changes()))
            .unwrap(),
        changes,
        "equivalent normalized roots reuse the current generation"
    );
    let transfer = Event::new(
        &fixture.sender,
        fixture.channel,
        101,
        vec![fixture.genesis],
        2,
        2,
        EventKind::ChannelOwnerTransfer,
        fixture.me.user_id().into_bytes(),
    );
    repository.append(&transfer).unwrap();
    fixture.project();
    assert!(matches!(
        current.contains_event(target),
        Err(LogError::StaleCursor)
    ));
    let reordered = fixture
        .store
        .causal_projection_basis(repository, fixture.channel, &[target])
        .unwrap()
        .unwrap();
    assert_eq!(
        reordered.state.as_ref().unwrap().owner(),
        fixture.sender.user_id(),
        "the historical parent cut cannot borrow an unobserved canonical ownership transfer"
    );
    repository.begin_retirement(&fixture.channel).unwrap();
    assert!(
        matches!(
            fixture
                .store
                .causal_projection_basis(repository, fixture.channel, &[target]),
            Err(LogError::ConversationRetiring)
        ),
        "retirement cannot return a cached membership projection"
    );
}

#[test]
fn channel_completed_causal_cut_failed_construction_remains_retryable() {
    let fixture = Fixture::new(3);
    fixture.project();
    let repository = fixture.log.repository().unwrap();
    let target = fixture.messages.last().unwrap().id;
    let database = fixture.store.profile.database();
    database.transaction(|c| { c.execute_batch("CREATE TEMP TRIGGER fail_causal_cut BEFORE INSERT ON channel_projection_queries BEGIN SELECT RAISE(ABORT,'causal cut failure'); END;")?; Ok(()) }).unwrap();
    assert!(
        fixture
            .store
            .causal_projection_basis(repository, fixture.channel, &[target])
            .is_err()
    );
    database
        .transaction(|c| {
            c.execute_batch("DROP TRIGGER fail_causal_cut")?;
            Ok(())
        })
        .unwrap();
    let recovered = fixture
        .store
        .causal_projection_basis(repository, fixture.channel, &[target])
        .unwrap()
        .unwrap();
    assert!(recovered.contains_event(target).unwrap());
    let changes = database.read(|c| Ok(c.total_changes())).unwrap();
    let same = fixture
        .store
        .causal_projection_basis(repository, fixture.channel, &[target])
        .unwrap()
        .unwrap();
    assert!(same.contains_event(target).unwrap());
    assert_eq!(database.read(|c| Ok(c.total_changes())).unwrap(), changes);
}

#[test]
fn runtime_scheduling_keeps_work_hints_and_quiet_cached_plans_but_reopen_invalidates() {
    let fixture = Fixture::new(0);
    let db = fixture.store.profile.database();
    let before = db.work_hint_stamp().unwrap();
    let raw = db.main_write_stamp().unwrap().unwrap();
    fixture.store.queue_runtime(fixture.channel).unwrap();
    assert!(!raw.unchanged_since(&db.main_write_stamp().unwrap().unwrap()));
    assert_eq!(db.work_hint_stamp().unwrap(), before);
    let prepare = |reset| {
        db.read(|c| {
            let mut q = c.prepare_cached("SELECT count(*) FROM channel_runtime_work")?;
            let _: i64 = q.query_row([], |r| r.get(0))?;
            Ok(if reset {
                q.reset_status(rusqlite::StatementStatus::RePrepare)
            } else {
                q.get_status(rusqlite::StatementStatus::RePrepare)
            })
        })
        .unwrap()
    };
    prepare(true);
    for _ in 0..8 {
        fixture.store.queue_runtime(fixture.channel).unwrap();
    }
    assert_eq!(prepare(false), 0, "queued no-ops cannot expire cached SQL");
    fixture.store.finish_runtime(fixture.channel, None).unwrap();
    assert_eq!(db.work_hint_stamp().unwrap(), before);
    prepare(true);
    for _ in 0..8 {
        assert!(!fixture.store.finish_runtime(fixture.channel, None).unwrap());
    }
    assert_eq!(
        prepare(false),
        0,
        "absent completions cannot expire cached SQL"
    );
    fixture.project();
    fixture.store.finish_runtime(fixture.channel, None).unwrap();
    let source = fixture
        .store
        .source_binding(fixture.channel)
        .unwrap()
        .unwrap();
    let owner_runs = || {
        use crate::storage::profile::participant::event_ownership::CHECK_EVENT_OWNER_SQL;
        db.read(|c| {
            Ok(c.prepare_cached(CHECK_EVENT_OWNER_SQL)?
                .get_status(rusqlite::StatementStatus::Run))
        })
        .unwrap()
    };
    let before_runs = owner_runs();
    for _ in 0..8 {
        assert!(
            !fixture
                .store
                .finish_runtime(fixture.channel, Some(&source))
                .unwrap()
        );
    }
    assert_eq!(
        owner_runs() - before_runs,
        8,
        "one account check per quiet completion"
    );
    let mut stale = source;
    stale.revision += 1;
    assert!(matches!(
        fixture.store.finish_runtime(fixture.channel, Some(&stale)),
        Err(LogError::StaleCursor)
    ));
    let before_reopen = db.work_hint_stamp().unwrap();
    fixture.store.begin_runtime_reopen().unwrap();
    assert_ne!(
        db.work_hint_stamp().unwrap(),
        before_reopen,
        "runtime owner/source changes remain conservative fences"
    );
}

#[test]
fn completed_nonlocal_metadata_demand_stays_read_only_until_membership_changes() {
    let fixture = Fixture::with_payload_size_membership(0, 0, |_, bytes| bytes, false);
    fixture.project();
    let store = &fixture.store;
    let db = store.profile.database();
    assert!(store.current_state(fixture.channel).unwrap().is_none());
    assert!(store.source_binding(fixture.channel).unwrap().is_some());
    let known: bool = db
        .read(|c| {
            Ok(c.query_row(
                "SELECT known_local FROM channel_current WHERE channel=?1",
                [fixture.channel.as_bytes().as_slice()],
                |row| row.get(0),
            )?)
        })
        .unwrap();
    assert!(
        !known,
        "the signed fixture must establish real negative local membership"
    );
    store.finish_runtime(fixture.channel, None).unwrap();
    let before = db.read(|c| Ok(c.total_changes())).unwrap();
    for _ in 0..8 {
        store.queue_metadata_runtime(fixture.channel).unwrap();
        store.finish_runtime(fixture.channel, None).unwrap();
    }
    assert_eq!(
        db.read(|c| Ok(c.total_changes())).unwrap(),
        before,
        "completed nonlocal projection must not recreate and delete metadata demand"
    );
    assert!(store.current_state(fixture.channel).unwrap().is_none());

    let membership = Event::new(
        &fixture.sender,
        fixture.channel,
        3,
        fixture.log.heads(&fixture.channel).unwrap(),
        3,
        3,
        EventKind::MembershipChange,
        ChannelMeta {
            name: "now a local member".into(),
            members: vec![fixture.sender.public(), fixture.me.public()],
            epoch: 1,
            owner: fixture.sender.user_id(),
        }
        .encode(),
    );
    fixture
        .log
        .repository()
        .unwrap()
        .append(&membership)
        .unwrap();
    store.queue_metadata_runtime(fixture.channel).unwrap();
    assert!(
        store.next_runtime(None).unwrap().is_some(),
        "a new signed membership must invalidate negative scheduling evidence"
    );
    fixture.project();
    assert!(store.current_state(fixture.channel).unwrap().is_some());
    for _ in 0..128 {
        if store
            .prepare_presentation_step(
                fixture.log.repository().unwrap(),
                &fixture.me,
                fixture.channel,
                crate::eventlog::sync::network::PreparationBudget::default(),
            )
            .unwrap()
            .ready
        {
            store.finish_runtime(fixture.channel, None).unwrap();
            return;
        }
    }
    panic!("new local membership presentation did not complete");
}

#[test]
fn nonlocal_metadata_gate_preserves_stale_source_and_owner_recovery() {
    let fixture = Fixture::with_payload_size_membership(0, 0, |_, bytes| bytes, false);
    fixture.project();
    let store = &fixture.store;
    let db = store.profile.database();
    store.finish_runtime(fixture.channel, None).unwrap();
    db.transaction(|c| {
        c.execute(
            "UPDATE channel_current SET source_revision=source_revision+1 WHERE channel=?1",
            [fixture.channel.as_bytes().as_slice()],
        )?;
        Ok(())
    })
    .unwrap();
    store.queue_metadata_runtime(fixture.channel).unwrap();
    assert!(
        store.next_runtime(None).unwrap().is_some(),
        "a stale source must retain repair demand instead of claiming negative readiness"
    );
    store.finish_runtime(fixture.channel, None).unwrap();
    db.transaction(|c| {
        c.execute(
            "UPDATE participant_event_ownership SET generation=generation+1 WHERE singleton=1",
            [],
        )?;
        Ok(())
    })
    .unwrap();
    let before = db.read(|c| Ok(c.total_changes())).unwrap();
    assert!(matches!(
        store.queue_metadata_runtime(fixture.channel),
        Err(LogError::StaleCursor)
    ));
    assert_eq!(
        db.read(|c| Ok(c.total_changes())).unwrap(),
        before,
        "retired owner must not suppress or recreate replacement work"
    );
}

#[test]
fn absent_conversation_metadata_demand_is_read_only_and_later_membership_recovers() {
    let fixture = Fixture::new(0);
    let channel = ConversationId::new([84; 32]);
    let store = &fixture.store;
    let db = store.profile.database();
    let repository = fixture.log.repository().unwrap();
    assert!(repository.metadata(&channel).unwrap().is_none());
    assert!(store.current_state(channel).unwrap().is_none());
    let before = db.read(|c| Ok(c.total_changes())).unwrap();
    for _ in 0..8 {
        store.queue_metadata_runtime(channel).unwrap();
        store.finish_runtime(channel, None).unwrap();
    }
    assert_eq!(
        db.read(|c| Ok(c.total_changes())).unwrap(),
        before,
        "absent source and absent checkpoint must not recreate and delete metadata demand"
    );

    // The negative scheduling read cannot consume existing receiver ownership.
    store.queue_runtime(channel).unwrap();
    store.queue_metadata_runtime(channel).unwrap();
    assert!(
        db.read(|c| Ok(c.query_row(
            "SELECT EXISTS(SELECT 1 FROM channel_runtime_work WHERE channel=?1)",
            [channel.as_bytes().as_slice()],
            |r| r.get::<_, bool>(0),
        )?))
        .unwrap()
    );
    store.finish_runtime(channel, None).unwrap();

    // A later signed append owns its normal source wake. The source scanner
    // commits dirty demand, receiver demand and its ordinal together.
    let mut changes = db.subscribe_source_changes();
    let _ = *changes.borrow_and_update();
    let genesis = Event::new(
        &fixture.sender,
        channel,
        1,
        vec![],
        1,
        1,
        EventKind::MembershipChange,
        ChannelMeta {
            name: "new retained source".into(),
            members: vec![fixture.sender.public(), fixture.me.public()],
            epoch: 0,
            owner: fixture.sender.user_id(),
        }
        .encode(),
    );
    repository.append(&genesis).unwrap();
    assert!(
        changes.has_changed().unwrap(),
        "real append must preserve the source invalidation"
    );
    for _ in 0..128 {
        if !store.discover_step(repository).unwrap() {
            break;
        }
    }
    assert!(
        db.read(|c| Ok(c.query_row(
            "SELECT EXISTS(SELECT 1 FROM channel_runtime_work WHERE channel=?1)",
            [channel.as_bytes().as_slice()],
            |r| r.get::<_, bool>(0),
        )?))
        .unwrap(),
        "source discovery must recover demand after the earlier empty read"
    );
    for _ in 0..128 {
        if store
            .project_step(repository, &fixture.me, channel)
            .unwrap()
        {
            assert!(store.current_state(channel).unwrap().is_some());
            return;
        }
    }
    panic!("new membership source did not project");
}

#[test]
fn absent_metadata_gate_preserves_retirement_cleanup_and_retired_owner_errors() {
    let fixture = Fixture::new(0);
    fixture.project();
    let store = &fixture.store;
    let db = store.profile.database();
    store.finish_runtime(fixture.channel, None).unwrap();
    fixture
        .log
        .repository()
        .unwrap()
        .drop_conversation(&fixture.channel)
        .unwrap();
    store.queue_metadata_runtime(fixture.channel).unwrap();
    assert!(
        db.read(|c| Ok(c.query_row(
            "SELECT EXISTS(SELECT 1 FROM channel_runtime_work WHERE channel=?1)",
            [fixture.channel.as_bytes().as_slice()],
            |r| r.get::<_, bool>(0),
        )?))
        .unwrap(),
        "retired source/checkpoint is cleanup, not an absent never-created conversation"
    );
    let absent = ConversationId::new([85; 32]);
    db.transaction(|c| {
        c.execute(
            "UPDATE participant_event_ownership SET generation=generation+1 WHERE singleton=1",
            [],
        )?;
        Ok(())
    })
    .unwrap();
    let before = db.read(|c| Ok(c.total_changes())).unwrap();
    assert!(matches!(
        store.queue_metadata_runtime(absent),
        Err(LogError::StaleCursor)
    ));
    assert_eq!(db.read(|c| Ok(c.total_changes())).unwrap(), before);
}
