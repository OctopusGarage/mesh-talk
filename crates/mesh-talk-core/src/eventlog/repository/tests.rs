use super::pages::PageBudget;
use super::*;
use crate::{
    eventlog::{ConversationId, EventKind},
    identity::device::DeviceIdentity,
};
pub(super) fn event(
    identity: &DeviceIdentity,
    seq: u64,
    parents: Vec<EventId>,
    clock: u64,
    kind: EventKind,
) -> Event {
    Event::new(
        identity,
        ConversationId::new([1; 32]),
        seq,
        parents,
        clock,
        clock,
        kind,
        vec![42; 128],
    )
}
pub(super) fn database(dir: &tempfile::TempDir) -> Arc<EncryptedDatabase> {
    Arc::new(
        EncryptedDatabase::open(&dir.path().join("profile.db"), "password", b"profile").unwrap(),
    )
}

#[test]
fn original_file_head_survives_reopen_and_retires_with_exact_event() {
    let dir = tempfile::tempdir().unwrap();
    let domain = EventDomainId([1; 16]);
    let identity = DeviceIdentity::generate();
    let first = event(&identity, 1, vec![], 1, EventKind::Message);
    let last = event(&identity, 2, vec![first.id], 2, EventKind::Message);
    let repo = EventRepository::new(database(&dir), domain).unwrap();
    repo.append(&first).unwrap();
    repo.append(&last).unwrap();
    assert!(!repo.original_file_head_known(last.id).unwrap());
    repo.remember_original_file_head(last.conversation_id, last.author, 1, last.id)
        .unwrap();
    assert!(!repo.original_file_head_known(last.id).unwrap());
    repo.remember_original_file_head(last.conversation_id, last.author, 2, last.id)
        .unwrap();
    drop(repo);
    let repo = EventRepository::new(database(&dir), domain).unwrap();
    assert!(repo.original_file_head_known(last.id).unwrap());
    assert_eq!(repo.drop_conversation(&last.conversation_id).unwrap(), 2);
    assert!(!repo.original_file_head_known(last.id).unwrap());
}

#[test]
fn kind_probe_reuses_only_committed_scope_and_kind() {
    use std::sync::atomic::Ordering;
    let dir = tempfile::tempdir().unwrap();
    let db = database(&dir);
    let domain = EventDomainId([1; 16]);
    let repo = EventRepository::new(db.clone(), domain).unwrap();
    let writer = EventRepository::new(db.clone(), domain).unwrap();
    let identity = DeviceIdentity::generate();
    let root = event(&identity, 1, vec![], 1, EventKind::Message);
    let scope = root.conversation_id;
    let kind = EventKind::MembershipChange;
    let change = event(&identity, 2, vec![root.id], 2, kind);
    repo.append(&root).unwrap();
    let steps = || {
        db.read(|c| {
            Ok(c.prepare_cached(metadata::HAS_KIND_SQL)?
                .get_status(rusqlite::StatementStatus::VmStep))
        })
        .unwrap()
    };
    assert!(!repo.has_kind(&scope, kind).unwrap());
    let cold = steps();
    assert!(cold > 0);
    let checks = repo.scope_queries.load(Ordering::Relaxed);
    for _ in 0..32 {
        assert!(!repo.has_kind(&scope, kind).unwrap());
    }
    assert_eq!(repo.scope_queries.load(Ordering::Relaxed), checks);
    assert_eq!(steps(), cold);

    let busy = repo.last_kind_probe.lock().unwrap();
    assert!(!repo.has_kind(&scope, kind).unwrap());
    drop(busy);
    assert!(steps() > cold);
    assert!(repo.has_kind(&scope, EventKind::Message).unwrap());
    assert!(
        !repo
            .has_kind(&ConversationId::new([2; 32]), EventKind::Message)
            .unwrap()
    );
    assert!(!repo.has_kind(&scope, kind).unwrap());

    // The writer's uncommitted insert must be visible only inside its own
    // transaction. It must not replace the last committed negative result.
    let result = db.transaction(|c| {
        writer.append_on(c, &change)?;
        assert!(repo.has_kind_on(c, &scope, kind)?);
        assert!(
            !repo
                .last_kind_probe
                .lock()
                .unwrap()
                .as_ref()
                .unwrap()
                .present
        );
        Err::<(), _>(LogError::StaleCursor)
    });
    assert!(matches!(result, Err(LogError::StaleCursor)));
    assert!(!repo.has_kind(&scope, kind).unwrap());
    writer.append(&change).unwrap();
    assert!(repo.has_kind(&scope, kind).unwrap());
    let warm = steps();
    assert!(repo.has_kind(&scope, kind).unwrap());
    assert_eq!(steps(), warm);
    writer.begin_retirement(&scope).unwrap();
    assert!(matches!(
        repo.has_kind(&scope, kind),
        Err(LogError::ConversationRetiring)
    ));
}

#[test]
fn count_and_last_id_matches_clock_order_without_body_reads() {
    let dir = tempfile::tempdir().unwrap();
    let repository = EventRepository::new(database(&dir), EventDomainId([1; 16])).unwrap();
    let identity = DeviceIdentity::generate();
    let first = event(&identity, 1, vec![], 4, EventKind::Message);
    let tied = event(&identity, 2, vec![], 4, EventKind::Message);
    let older = event(&identity, 3, vec![], 1, EventKind::Message);
    let conv = first.conversation_id;
    assert_eq!(repository.count_and_last_id(&conv).unwrap(), (0, None));
    for item in [&first, &tied, &older] {
        repository.append(item).unwrap();
    }
    let before = repository.body_read_counts();
    for _ in 0..2 {
        assert_eq!(
            repository.count_and_last_id(&conv).unwrap(),
            (3, Some(first.id.max(tied.id)))
        );
    }
    assert_eq!(repository.body_read_counts(), before);
}

pub(super) fn body_header_runs(repo: &EventRepository) -> i32 {
    repo.database.read(|c| {
        Ok(c.prepare_cached(&format!("SELECT {HEADER_COLUMNS},length(body) FROM retained_events WHERE domain=?1 AND id=?2"))?
            .get_status(rusqlite::StatementStatus::Run))
    }).unwrap()
}

#[test]
fn repeated_event_point_reads_reuse_statements_and_keep_current_source_checks() {
    use rusqlite::StatementStatus;
    let dir = tempfile::tempdir().unwrap();
    let db = database(&dir);
    let domain = EventDomainId([1; 16]);
    let repository = EventRepository::new(db.clone(), domain).unwrap();
    let other = EventRepository::new(db.clone(), EventDomainId([2; 16])).unwrap();
    let identity = DeviceIdentity::generate();
    let first = event(&identity, 1, vec![], 1, EventKind::Message);
    let second = event(&identity, 2, vec![first.id], 2, EventKind::Message);
    repository.append(&first).unwrap();
    let sql = [
        "SELECT EXISTS(SELECT 1 FROM retained_events WHERE domain=?1 AND id=?2)".to_owned(),
        format!(
            "SELECT {HEADER_COLUMNS},length(body) FROM retained_events WHERE domain=?1 AND id=?2"
        ),
        "SELECT body FROM retained_events WHERE domain=?1 AND id=?2".to_owned(),
        "SELECT conversation FROM retained_events WHERE domain=?1 AND id=?2".to_owned(),
    ];
    db.read(|c| {
        c.flush_prepared_statement_cache();
        Ok(())
    })
    .unwrap();
    let commits = db.successful_write_commits();
    for _ in 0..4 {
        assert!(repository.has(&first.id).unwrap());
        assert_eq!(repository.get(&first.id).unwrap(), Some(first.clone()));
        assert!(!repository.has(&second.id).unwrap());
        assert_eq!(repository.get(&second.id).unwrap(), None);
    }
    let runs = db
        .read(|c| {
            sql.iter()
                .map(|sql| Ok(c.prepare_cached(sql)?.get_status(StatementStatus::Run)))
                .collect::<Result<Vec<_>, LogError>>()
        })
        .unwrap();
    assert_eq!(
        runs,
        [0, 8, 4, 8],
        "point reads must reuse their compiled queries without a second existence probe"
    );
    assert_eq!(
        db.successful_write_commits(),
        commits,
        "queries must remain read-only"
    );
    assert!(!other.has(&first.id).unwrap());
    assert_eq!(other.get(&first.id).unwrap(), None);
    repository.append(&second).unwrap();
    assert!(repository.has(&second.id).unwrap());
    assert_eq!(repository.get(&second.id).unwrap(), Some(second));
    db.transaction(|c| {
        c.execute_batch("ALTER TABLE retained_events RENAME TO held_events")?;
        Ok(())
    })
    .unwrap();
    assert!(repository.has(&first.id).is_err());
    assert!(repository.get(&first.id).is_err());
    db.transaction(|c| {
        c.execute_batch("ALTER TABLE held_events RENAME TO retained_events")?;
        Ok(())
    })
    .unwrap();
    assert_eq!(repository.get(&first.id).unwrap(), Some(first));
}

fn take_event_conversation_queries(repository: &EventRepository) -> i32 {
    repository
        .database
        .read(|c| {
            Ok(c.prepare_cached(
                "SELECT conversation FROM retained_events WHERE domain=?1 AND id=?2",
            )?
            .reset_status(rusqlite::StatementStatus::Run))
        })
        .unwrap()
}

#[test]
fn event_conversation_reuses_only_a_committed_active_event() {
    use crate::storage::database::observations::READ_GUARDS;
    use std::sync::atomic::Ordering;

    let dir = tempfile::tempdir().unwrap();
    let db = database(&dir);
    let domain = EventDomainId([1; 16]);
    let repo = EventRepository::new(db.clone(), domain).unwrap();
    let writer = EventRepository::new(db.clone(), domain).unwrap();
    let identity = DeviceIdentity::generate();
    let offer = event(&identity, 1, vec![], 1, EventKind::FileManifest);
    let scope = offer.conversation_id;
    writer.append(&offer).unwrap();
    let lookup = || repo.event_conversation(&offer.id);
    let checks = || repo.scope_queries.load(Ordering::Relaxed);
    let queries = || take_event_conversation_queries(&repo);
    let _ = queries();

    // Group consent resolves the parent, authenticates the retained event,
    // then rechecks its scope after the completion owner releases its guard.
    assert_eq!(lookup().unwrap(), Some(scope));
    assert_eq!(queries(), 1);
    let before = checks();
    assert_eq!(repo.get(&offer.id).unwrap().as_ref(), Some(&offer));
    assert_eq!(checks() - before, 1, "body reads still validate retirement");
    let before = checks();
    let guards = READ_GUARDS.get();
    assert_eq!(lookup().unwrap(), Some(scope));
    assert_eq!(READ_GUARDS.get() - guards, 1);
    assert_eq!(checks(), before);
    assert_eq!(queries(), 0);

    let missing = EventId::new([9; 32]);
    for _ in 0..2 {
        assert_eq!(repo.event_conversation(&missing).unwrap(), None);
    }
    assert_eq!(queries(), 2, "absence is never cached");
    let busy = repo.last_active_event.lock().unwrap();
    assert_eq!(lookup().unwrap(), Some(scope));
    drop(busy);
    assert_eq!(queries(), 1, "busy hints fall back to SQL");

    let result = db.transaction(|c| {
        writer.drop_conversation_on(c, &scope)?;
        assert_eq!(repo.event_conversation_on(c, &offer.id)?, None);
        Err::<(), _>(LogError::StaleCursor)
    });
    assert!(matches!(result, Err(LogError::StaleCursor)));
    assert_eq!(lookup().unwrap(), Some(scope));
    writer.drop_conversation(&scope).unwrap();
    assert_eq!(lookup().unwrap(), None);
    writer.append(&offer).unwrap();
    assert_eq!(lookup().unwrap(), Some(scope));
    writer.begin_retirement(&scope).unwrap();
    assert!(matches!(lookup(), Err(LogError::ConversationRetiring)));
}

#[test]
fn participant_ciphertext_prefix_resolves_the_live_scope_and_rowid_once() {
    let dir = tempfile::tempdir().unwrap();
    let repository = EventRepository::new(database(&dir), EventDomainId([1; 16])).unwrap();
    let message = event(
        &DeviceIdentity::generate(),
        1,
        vec![],
        1,
        EventKind::Message,
    );
    repository.append(&message).unwrap();
    let mut header = repository.header(&message.id).unwrap().unwrap();
    let lookups = || {
        repository
            .database
            .read(|c| {
                Ok(c.prepare_cached(
                    "SELECT conversation,rowid FROM retained_events WHERE domain=?1 AND id=?2",
                )?
                .reset_status(rusqlite::StatementStatus::Run))
            })
            .unwrap()
    };
    let _ = take_event_conversation_queries(&repository);
    let _ = lookups();
    let bodies = repository.body_read_counts();
    for _ in 0..8 {
        assert_eq!(
            repository.ciphertext_prefix(&header, 40).unwrap(),
            message.ciphertext[..40]
        );
    }
    assert_eq!(lookups(), 8);
    assert_eq!(take_event_conversation_queries(&repository), 0);
    assert_eq!(repository.body_read_counts(), bodies);

    repository
        .begin_retirement(&message.conversation_id)
        .unwrap();
    header.conversation = ConversationId::new([2; 32]);
    assert!(matches!(
        repository.ciphertext_prefix(&header, 40),
        Err(LogError::ConversationRetiring)
    ));
    header.id = EventId::new([9; 32]);
    assert!(matches!(
        repository.ciphertext_prefix(&header, 40),
        Err(LogError::StaleCursor)
    ));
}

#[test]
fn retained_prefix_reuses_active_scope_only_within_one_read() {
    use std::sync::atomic::Ordering;
    let dir = tempfile::tempdir().unwrap();
    let repository = EventRepository::new(database(&dir), EventDomainId([1; 16])).unwrap();
    let identity = DeviceIdentity::generate();
    let first = event(&identity, 1, vec![], 1, EventKind::Message);
    let second = event(&identity, 2, vec![first.id], 2, EventKind::Message);
    for e in [&first, &second] {
        repository.append(e).unwrap();
    }
    let third = Event::new(
        &identity,
        ConversationId::new([2; 32]),
        1,
        vec![],
        1,
        1,
        EventKind::Message,
        vec![7; 128],
    );
    repository.append(&third).unwrap();
    let missing = EventId::new([9; 32]);
    let mut hint = None;
    let scope_lookups = || take_event_conversation_queries(&repository);
    let _ = scope_lookups();
    assert_eq!(
        repository
            .retained_prefix_len(&[first.id], &mut hint)
            .unwrap(),
        1
    );
    assert_eq!(scope_lookups(), 1);
    assert_eq!(
        repository
            .retained_prefix_len(&[second.id], &mut hint)
            .unwrap(),
        1
    );
    assert_eq!(scope_lookups(), 0, "warm page must use the covering index");
    // Same connection, keys and index. Compare only the two membership
    // statements, excluding the independent retirement check.
    let batch = [second.id; 16];
    let previous_steps = repository
        .database
        .read(|c| {
            let mut prior = c.prepare(&format!("SELECT EXISTS({SELECT_SCOPED_RETAINED_ID})"))?;
            for id in batch {
                let found: bool = prior.query_row(
                    params![
                        repository.domain.0.as_slice(),
                        first.conversation_id.as_bytes().as_slice(),
                        id.as_bytes().as_slice()
                    ],
                    |row| row.get(0),
                )?;
                assert!(found);
            }
            c.prepare_cached(SELECT_SCOPED_RETAINED_ID)?
                .reset_status(rusqlite::StatementStatus::VmStep);
            Ok(prior.get_status(rusqlite::StatementStatus::VmStep))
        })
        .unwrap();
    assert_eq!(
        repository.retained_prefix_len(&batch, &mut hint).unwrap(),
        batch.len()
    );
    let steps = repository
        .database
        .read(|c| {
            Ok(c.prepare_cached(SELECT_SCOPED_RETAINED_ID)?
                .get_status(rusqlite::StatementStatus::VmStep))
        })
        .unwrap();
    println!("16 retained ID probes: {previous_steps} previous VM steps, {steps} current");
    assert!(steps > 0 && steps < previous_steps);
    repository.scope_queries.store(0, Ordering::Relaxed);
    assert_eq!(
        repository
            .retained_prefix_len(&[first.id, second.id, missing], &mut hint)
            .unwrap(),
        2
    );
    assert_eq!(repository.scope_queries.load(Ordering::Relaxed), 1);
    assert_eq!(
        repository
            .retained_prefix_len(&[first.id, third.id, second.id], &mut hint)
            .unwrap(),
        3
    );
    assert_eq!(hint, Some(first.conversation_id));
    repository.begin_retirement(&first.conversation_id).unwrap();
    assert!(matches!(
        repository.retained_prefix_len(&[second.id], &mut hint),
        Err(LogError::ConversationRetiring)
    ));
    assert_eq!(
        repository
            .retained_prefix_len(&[missing, first.id], &mut hint)
            .unwrap(),
        0
    );
    assert!(matches!(
        repository.retained_prefix_len(&[third.id, first.id], &mut hint),
        Err(LogError::ConversationRetiring)
    ));
}

#[test]
fn repeated_authenticated_reads_reuse_only_intrinsic_signature_proof() {
    let dir = tempfile::tempdir().unwrap();
    let db = database(&dir);
    let domain = EventDomainId([1; 16]);
    let repository = EventRepository::new(db.clone(), domain).unwrap();
    let message = event(
        &DeviceIdentity::generate(),
        1,
        vec![],
        1,
        EventKind::Message,
    );
    repository.append(&message).unwrap();
    let reads = repository.body_read_counts();
    let (_, signatures) = crate::eventlog::event::signature_observations::observe(|| {
        for _ in 0..4 {
            assert_eq!(repository.get(&message.id).unwrap(), Some(message.clone()));
        }
    });
    assert_eq!(
        signatures, 1,
        "one intrinsic signature proof for unchanged authenticated bytes"
    );
    assert_eq!(repository.body_read_counts().0 - reads.0, 4);

    // A warm proof never authenticates a different signature claiming this ID.
    let mut forged = message.clone();
    forged.sig[0] ^= 1;
    let replace = |event: &Event| {
        let bytes = bincode::serialize(event).unwrap();
        db.transaction(|c| {
            c.execute(
                "UPDATE retained_events SET body=?1 WHERE domain=?2 AND id=?3",
                params![bytes, domain.0.as_slice(), message.id.as_bytes().as_slice()],
            )?;
            Ok(())
        })
        .unwrap();
    };
    replace(&forged);
    let (_, signatures) = crate::eventlog::event::signature_observations::observe(|| {
        assert!(repository.get(&message.id).is_err());
        assert!(repository.get(&message.id).is_err());
    });
    assert_eq!(signatures, 2, "failed proofs must never enter the memo");
    let mut corrupt = message.clone();
    corrupt.ciphertext[0] ^= 1;
    replace(&corrupt);
    assert!(
        repository.get(&message.id).is_err(),
        "content integrity remains checked before a signature hit"
    );
    replace(&message);
    assert_eq!(repository.get(&message.id).unwrap(), Some(message.clone()));
    let other = EventRepository::new(db.clone(), EventDomainId([2; 16])).unwrap();
    assert!(other.get(&message.id).unwrap().is_none());
    drop(repository);
    let repository = EventRepository::new(db, domain).unwrap();
    let (_, signatures) = crate::eventlog::event::signature_observations::observe(|| {
        assert_eq!(repository.get(&message.id).unwrap(), Some(message.clone()));
    });
    assert_eq!(signatures, 1, "reopen must establish its own proof");
    repository
        .drop_conversation(&message.conversation_id)
        .unwrap();
    assert!(
        repository.get(&message.id).unwrap().is_none(),
        "a warm signature proof must not resurrect retired data"
    );
}

#[test]
fn intrinsic_signature_proof_capacity_requires_verification_after_eviction() {
    let dir = tempfile::tempdir().unwrap();
    let repository = EventRepository::new(database(&dir), EventDomainId([1; 16])).unwrap();
    let identity = DeviceIdentity::generate();
    let events = (1..=257)
        .map(|seq| event(&identity, seq, vec![], seq, EventKind::Message))
        .collect::<Vec<_>>();
    for event in &events {
        repository.append(event).unwrap();
    }
    for event in &events {
        assert_eq!(repository.get(&event.id).unwrap(), Some(event.clone()));
    }
    let (_, signatures) = crate::eventlog::event::signature_observations::observe(|| {
        assert_eq!(
            repository.get(&events[0].id).unwrap(),
            Some(events[0].clone())
        );
    });
    assert_eq!(
        signatures, 1,
        "bounded positive evidence must verify an evicted proof again"
    );
}
#[test]
fn bounded_selected_body_and_kind_count_admit_before_blob_fetch() {
    let dir = tempfile::tempdir().unwrap();
    let repository = EventRepository::new(database(&dir), EventDomainId([1; 16])).unwrap();
    let identity = DeviceIdentity::generate();
    let message = event(&identity, 1, vec![], 1, EventKind::Message);
    let profile = event(&identity, 2, vec![message.id], 2, EventKind::Profile);
    repository.append(&message).unwrap();
    repository.append(&profile).unwrap();
    let before = repository.body_read_counts();
    assert_eq!(
        repository
            .count_kind(&message.conversation_id, EventKind::Message)
            .unwrap(),
        1
    );
    assert_eq!(
        repository
            .count_kind(&message.conversation_id, EventKind::Delete)
            .unwrap(),
        0
    );
    let header = repository.header(&message.id).unwrap().unwrap();
    let required = header.stored_bytes * 3 + std::mem::size_of::<Event>();
    let scopes = repository.scope_query_count();
    assert!(
        matches!(repository.get_bounded(&message.id,required-1),Err(LogError::PageBudgetTooSmall{required:bytes}) if bytes==required)
    );
    assert_eq!(repository.scope_query_count() - scopes, 1);
    assert_eq!(repository.body_read_counts(), before);
    let scopes = repository.scope_query_count();
    assert_eq!(
        repository.get_bounded(&message.id, required).unwrap(),
        Some(message.clone())
    );
    assert_eq!(
        repository.scope_query_count() - scopes,
        1,
        "one live scope check per bounded body"
    );
    assert_eq!(repository.body_read_counts().1, before.1 + 1);
    let admitted = repository.body_read_counts();
    assert_eq!(
        repository
            .get_bounded(&EventId::new([0; 32]), required)
            .unwrap(),
        None
    );
    repository
        .begin_retirement(&message.conversation_id)
        .unwrap();
    assert!(matches!(
        repository.get_bounded(&message.id, required),
        Err(LogError::ConversationRetiring)
    ));
    assert_eq!(repository.body_read_counts(), admitted);
}
#[test]
fn retains_exact_event_across_reopen_without_cross_domain_leak() {
    let dir = tempfile::tempdir().unwrap();
    let db = database(&dir);
    let repository = EventRepository::new(db.clone(), EventDomainId([1; 16])).unwrap();
    let other = EventRepository::new(db, EventDomainId([2; 16])).unwrap();
    let e = event(
        &DeviceIdentity::generate(),
        1,
        vec![],
        1,
        EventKind::Message,
    );
    assert_eq!(repository.append(&e).unwrap(), AppendOutcome::Appended);
    assert_eq!(repository.get(&e.id).unwrap(), Some(e.clone()));
    assert!(other.get(&e.id).unwrap().is_none());
    assert_eq!(other.append(&e).unwrap(), AppendOutcome::Appended);
    drop(repository);
    drop(other);
    let reopened = EventRepository::new(database(&dir), EventDomainId([1; 16])).unwrap();
    assert_eq!(reopened.get(&e.id).unwrap(), Some(e.clone()));
    assert_eq!(reopened.append(&e).unwrap(), AppendOutcome::Duplicate);
}
#[test]
fn replay_across_reopen_preserves_exactly_one_copy_per_event() {
    let identities = [DeviceIdentity::generate(), DeviceIdentity::generate()];
    let events = identities.map(|author| event(&author, 1, vec![], 1, EventKind::Message));
    // Exhaust all three-delivery prefixes and both replay orders after restart.
    for prefix in 0usize..8 {
        for first in 0usize..2 {
            let dir = tempfile::tempdir().unwrap();
            let open = || EventRepository::new(database(&dir), EventDomainId([1; 16])).unwrap();
            let mut seen = [false; 2];
            let mut log = open();
            for index in 0..5 {
                if index == 3 {
                    drop(log);
                    log = open();
                }
                let which = if index < 3 {
                    (prefix >> index) & 1
                } else {
                    first ^ (index - 3)
                };
                let expected = if seen[which] {
                    AppendOutcome::Duplicate
                } else {
                    AppendOutcome::Appended
                };
                assert_eq!(
                    log.append(&events[which]).unwrap(),
                    expected,
                    "prefix={prefix} first={first} step={index}"
                );
                seen[which] = true;
            }
            drop(log);
            let log = open();
            assert_eq!(
                log.count_and_last_id(&events[0].conversation_id).unwrap().0,
                2
            );
            for item in &events {
                assert_eq!(log.get(&item.id).unwrap().as_ref(), Some(item));
            }
        }
    }
}

#[test]
fn invalid_duplicate_and_missing_parent_do_not_mutate() {
    let dir = tempfile::tempdir().unwrap();
    let db = database(&dir);
    let repository = EventRepository::new(db, EventDomainId([1; 16])).unwrap();
    let identity = DeviceIdentity::generate();
    let e = event(&identity, 1, vec![], 1, EventKind::Message);
    repository.append(&e).unwrap();
    let mut invalid = e.clone();
    invalid.sig[0] ^= 1;
    assert!(matches!(
        repository.append(&invalid),
        Err(LogError::BadSignature)
    ));
    let missing = event(
        &identity,
        2,
        vec![EventId::new([7; 32])],
        2,
        EventKind::Message,
    );
    assert!(matches!(
        repository.append(&missing),
        Err(LogError::MissingParents(_))
    ));
    assert!(repository.get(&missing.id).unwrap().is_none());
}
#[test]
fn component_schema_rejects_future_version_without_adopting_tables() {
    let dir = tempfile::tempdir().unwrap();
    let db = database(&dir);
    db.transaction(|tx| {
        tx.execute_batch(schema::SCHEMA.split(';').next().unwrap())?;
        tx.execute("INSERT INTO event_repository_schema VALUES(1,99)", [])?;
        Ok(())
    })
    .unwrap();
    assert!(matches!(
        EventRepository::new(db.clone(), EventDomainId([1; 16])),
        Err(LogError::IncompatibleEventSchema)
    ));
    db.read(|c| {
        let count: i64 = c.query_row(
            "SELECT count(*) FROM sqlite_master WHERE name='event_domains'",
            [],
            |r| r.get(0),
        )?;
        assert_eq!(count, 0);
        Ok(())
    })
    .unwrap();
}

#[test]
fn metadata_matches_pure_log_for_profile_branch_merge_and_maximum_clocks() {
    let dir = tempfile::tempdir().unwrap();
    let repository = EventRepository::new(database(&dir), EventDomainId([1; 16])).unwrap();
    let a = DeviceIdentity::generate();
    let b = DeviceIdentity::generate();
    let root = event(&a, 1, vec![], 7, EventKind::Message);
    let profile = event(&a, 2, vec![root.id], 2, EventKind::Profile);
    let branch = event(&b, 1, vec![root.id], 8, EventKind::ChannelReplica);
    let merge = event(
        &a,
        3,
        vec![profile.id, branch.id],
        1,
        EventKind::ChannelHistoryPolicy,
    );
    let max = event(
        &a,
        u64::MAX,
        vec![merge.id],
        u64::MAX,
        EventKind::ChannelAccountAuthority,
    );
    let mut oracle = super::super::EventLog::default();
    for e in [root, profile, branch, merge, max] {
        oracle.append(e.clone()).unwrap();
        repository.append(&e).unwrap();
        assert_eq!(
            repository.count(&e.conversation_id).unwrap(),
            oracle.events(&e.conversation_id).len() as u64
        );
        assert_eq!(
            repository.heads(&e.conversation_id).unwrap(),
            oracle.heads(&e.conversation_id)
        );
        assert_eq!(
            repository
                .authored_event(&e.conversation_id, &e.author, e.seq)
                .unwrap(),
            Some(e.clone())
        );
        assert_eq!(
            repository
                .author_max(&e.conversation_id, &e.author)
                .unwrap(),
            Some(e.seq)
        );
        assert_eq!(
            repository
                .metadata(&e.conversation_id)
                .unwrap()
                .unwrap()
                .max_lamport,
            oracle
                .events(&e.conversation_id)
                .iter()
                .map(|e| e.lamport)
                .max()
                .unwrap()
        );
    }
    let conv = ConversationId::new([1; 32]);
    let author = Author::from_ed25519(a.public().ed25519_pub);
    assert!(matches!(
        repository.next_sequence(&conv, &author),
        Err(LogError::SequenceExhausted)
    ));
    assert!(matches!(
        repository.prepare(&conv),
        Err(LogError::ClockExhausted)
    ));
    let metadata = repository.metadata(&conv).unwrap().unwrap();
    assert!(metadata.channel_v2 && metadata.channel_v3 && metadata.channel_v4);
}
#[test]
fn atomic_new_channel_batch_rolls_back_missing_parent_and_equivocation() {
    let dir = tempfile::tempdir().unwrap();
    let repository = EventRepository::new(database(&dir), EventDomainId([1; 16])).unwrap();
    let a = DeviceIdentity::generate();
    let root = event(&a, 1, vec![], 1, EventKind::Message);
    let missing = event(&a, 2, vec![EventId::new([99; 32])], 2, EventKind::Message);
    assert!(matches!(
        repository.append_channel_batch_atomic(&[root.clone(), missing]),
        Err(LogError::MissingParents(_))
    ));
    assert!(!repository.has(&root.id).unwrap());
    assert!(
        repository
            .metadata(&root.conversation_id)
            .unwrap()
            .is_none()
    );
    let fork = event(&a, 1, vec![root.id], 2, EventKind::Message);
    assert!(matches!(
        repository.append_channel_batch_atomic(&[root.clone(), fork]),
        Err(LogError::AuthorEquivocation { .. })
    ));
    let child = event(&a, 2, vec![root.id], 2, EventKind::Message);
    repository
        .append_channel_batch_atomic(&[root.clone(), root.clone(), child.clone()])
        .unwrap();
    assert_eq!(repository.count(&root.conversation_id).unwrap(), 2);
    assert_eq!(
        repository.heads(&root.conversation_id).unwrap(),
        vec![child.id]
    );
    assert!(repository.append_channel_batch_atomic(&[root]).is_err());
}
#[test]
fn fingerprint_is_exact_cached_persistently_and_reads_no_bodies() {
    let dir = tempfile::tempdir().unwrap();
    let db = database(&dir);
    let repository = EventRepository::new(db.clone(), EventDomainId([1; 16])).unwrap();
    let a = DeviceIdentity::generate();
    let events: Vec<_> = (1..=128)
        .rev()
        .map(|seq| event(&a, seq, vec![], seq % 3, EventKind::Message))
        .collect();
    repository.append_channel_batch_atomic(&events).unwrap();
    let conv = events[0].conversation_id;
    let expected = super::super::sync::fingerprint(events.iter().map(|e| e.id).collect());
    assert_eq!(
        repository.fingerprint_and_len(&conv).unwrap(),
        (expected, 128)
    );
    assert_eq!(
        repository
            .fingerprint_ids
            .load(std::sync::atomic::Ordering::Relaxed),
        128
    );
    repository.append(&events[0]).unwrap();
    assert_eq!(
        repository.fingerprint_and_len(&conv).unwrap(),
        (expected, 128)
    );
    assert_eq!(
        repository
            .fingerprint_ids
            .load(std::sync::atomic::Ordering::Relaxed),
        128
    );
    assert_eq!(
        repository
            .body_decodes
            .load(std::sync::atomic::Ordering::Relaxed),
        0
    );
    let unknown = ConversationId::new([8; 32]);
    assert_eq!(
        repository.fingerprint_and_len(&unknown).unwrap(),
        (super::super::sync::fingerprint(vec![]), 0)
    );
    assert!(repository.metadata(&unknown).unwrap().is_none());
    drop(repository);
    drop(db);
    let reopened = EventRepository::new(database(&dir), EventDomainId([1; 16])).unwrap();
    assert_eq!(
        reopened.fingerprint_and_len(&conv).unwrap(),
        (expected, 128)
    );
    assert_eq!(
        reopened
            .fingerprint_ids
            .load(std::sync::atomic::Ordering::Relaxed),
        0
    );
    assert_eq!(
        reopened
            .body_decodes
            .load(std::sync::atomic::Ordering::Relaxed),
        0
    );
}
#[test]
fn keyset_pages_bound_rows_bytes_and_decode_only_selected_bodies() {
    let dir = tempfile::tempdir().unwrap();
    let repository = EventRepository::new(database(&dir), EventDomainId([1; 16])).unwrap();
    let a = DeviceIdentity::generate();
    let events: Vec<_> = (1..=128)
        .map(|seq| event(&a, seq, vec![], seq % 3, EventKind::Message))
        .collect();
    repository.append_channel_batch_atomic(&events).unwrap();
    let conv = events[0].conversation_id;
    let mut expected = events.clone();
    expected.sort_by_key(|e| (e.lamport, e.id));
    let mut cursor = None;
    let mut got = Vec::new();
    loop {
        let page = repository
            .headers_page(
                &conv,
                cursor.as_ref(),
                PageBudget {
                    rows: 7,
                    bytes: 7 * std::mem::size_of::<EventHeader>(),
                },
            )
            .unwrap();
        assert!(page.items.len() <= 7);
        assert!(page.items.capacity() * std::mem::size_of::<EventHeader>() <= page.charged_bytes);
        assert_eq!(
            page.charged_bytes,
            page.items.len() * std::mem::size_of::<EventHeader>()
        );
        got.extend(page.items.iter().map(|h| h.id));
        cursor = page.next;
        if cursor.is_none() {
            break;
        }
    }
    assert_eq!(got, expected.iter().map(|e| e.id).collect::<Vec<_>>());
    assert_eq!(
        repository
            .body_decodes
            .load(std::sync::atomic::Ordering::Relaxed),
        0
    );
    let page = repository
        .events_page(
            &conv,
            None,
            PageBudget {
                rows: 1,
                bytes: 4096,
            },
        )
        .unwrap();
    assert_eq!(page.items, expected[..1]);
    assert_eq!(
        repository
            .body_decodes
            .load(std::sync::atomic::Ordering::Relaxed),
        1
    );
    let required = repository.events_page(&conv, None, PageBudget { rows: 1, bytes: 1 });
    assert!(matches!(required,Err(LogError::PageBudgetTooSmall{required}) if required>1));
    assert_eq!(
        repository
            .body_decodes
            .load(std::sync::atomic::Ordering::Relaxed),
        1
    );
    assert!(matches!(
        repository.headers_page(
            &conv,
            None,
            PageBudget {
                rows: 0,
                bytes: 1024
            }
        ),
        Err(LogError::InvalidPageBudget)
    ));
    let ids = repository
        .ids_page(&conv, None, PageBudget { rows: 2, bytes: 64 })
        .unwrap();
    assert_eq!(ids.items.len(), 2);
    assert_eq!(ids.charged_bytes, 64);
    let heads = repository
        .heads_page(&conv, None, PageBudget { rows: 2, bytes: 64 })
        .unwrap();
    assert_eq!(heads.items, ids.items);
    let conversations = repository
        .conversations_page(None, PageBudget::default())
        .unwrap();
    assert_eq!(conversations.items.len(), 1);
    assert_eq!(conversations.items[0].count, 128);
}
#[test]
fn cursors_bind_store_domain_conversation_order_and_revision() {
    let dir = tempfile::tempdir().unwrap();
    let db = database(&dir);
    let repository = EventRepository::new(db.clone(), EventDomainId([1; 16])).unwrap();
    let a = DeviceIdentity::generate();
    let root = event(&a, 1, vec![], 1, EventKind::Message);
    let child = event(&a, 2, vec![root.id], 2, EventKind::Message);
    repository
        .append_channel_batch_atomic(&[root.clone(), child.clone()])
        .unwrap();
    let page = repository
        .headers_page(
            &root.conversation_id,
            None,
            PageBudget {
                rows: 1,
                bytes: 4096,
            },
        )
        .unwrap();
    let cursor = page.next.unwrap();
    assert!(matches!(
        repository.ids_page(&root.conversation_id, Some(&cursor), PageBudget::default()),
        Err(LogError::StaleCursor)
    ));
    assert!(matches!(
        repository.headers_page(
            &ConversationId::new([9; 32]),
            Some(&cursor),
            PageBudget::default()
        ),
        Err(LogError::StaleCursor)
    ));
    let other = EventRepository::new(db, EventDomainId([2; 16])).unwrap();
    assert!(matches!(
        other.headers_page(&root.conversation_id, Some(&cursor), PageBudget::default()),
        Err(LogError::StaleCursor)
    ));
    let dir2 = tempfile::tempdir().unwrap();
    let other_store = EventRepository::new(database(&dir2), EventDomainId([1; 16])).unwrap();
    assert!(matches!(
        other_store.headers_page(&root.conversation_id, Some(&cursor), PageBudget::default()),
        Err(LogError::StaleCursor)
    ));
    repository.append(&child).unwrap(); // A true duplicate must not stale the cursor.
    assert_eq!(
        repository
            .headers_page(&root.conversation_id, Some(&cursor), PageBudget::default())
            .unwrap()
            .items
            .len(),
        1
    );
    repository
        .append(&event(&a, 3, vec![child.id], 3, EventKind::Profile))
        .unwrap();
    assert!(matches!(
        repository.headers_page(&root.conversation_id, Some(&cursor), PageBudget::default()),
        Err(LogError::StaleCursor)
    ));
}
#[test]
fn parent_edges_are_separately_budgeted_and_cross_conversation_parents_fail() {
    let dir = tempfile::tempdir().unwrap();
    let repository = EventRepository::new(database(&dir), EventDomainId([1; 16])).unwrap();
    let a = DeviceIdentity::generate();
    let roots: Vec<_> = (1..=64)
        .map(|seq| event(&a, seq, vec![], seq, EventKind::Message))
        .collect();
    repository.append_channel_batch_atomic(&roots).unwrap();
    let merge = event(
        &a,
        65,
        roots.iter().map(|e| e.id).collect(),
        65,
        EventKind::Profile,
    );
    repository.append(&merge).unwrap();
    assert_eq!(
        repository.header(&merge.id).unwrap().unwrap().parent_count,
        64
    );
    let mut cursor = None;
    let mut ids = Vec::new();
    loop {
        let page = repository
            .parent_ids_page(
                &merge.id,
                cursor.as_ref(),
                PageBudget { rows: 3, bytes: 96 },
            )
            .unwrap()
            .unwrap();
        ids.extend(page.items);
        cursor = page.next;
        if cursor.is_none() {
            break;
        }
    }
    assert_eq!(ids, merge.parents);
    assert_eq!(
        repository
            .body_decodes
            .load(std::sync::atomic::Ordering::Relaxed),
        0
    );
    // The allocation preflight must continue to accept complete many-parent
    // signed bodies, rather than imposing a new protocol parent cap.
    assert_eq!(repository.get(&merge.id).unwrap(), Some(merge.clone()));
    let other = Event::new(
        &a,
        ConversationId::new([2; 32]),
        1,
        vec![roots[0].id],
        1,
        1,
        EventKind::Message,
        vec![],
    );
    assert!(matches!(
        repository.append(&other),
        Err(LogError::MissingParents(_))
    ));
}

#[test]
fn missing_authoritative_schema_or_index_fails_reopen_without_repair() {
    for object in ["TABLE event_heads", "INDEX retained_events_ids"] {
        let dir = tempfile::tempdir().unwrap();
        let db = database(&dir);
        let repository = EventRepository::new(db.clone(), EventDomainId([1; 16])).unwrap();
        let root = event(
            &DeviceIdentity::generate(),
            1,
            vec![],
            1,
            EventKind::Message,
        );
        repository.append(&root).unwrap();
        db.read(|c| {
            c.execute_batch(&format!("DROP {object}"))?;
            Ok(())
        })
        .unwrap();
        drop(repository);
        assert!(
            EventRepository::new(db.clone(), EventDomainId([1; 16])).is_err(),
            "must reject missing {object}"
        );
        db.read(|c| {
            let count: i64 =
                c.query_row("SELECT count(*) FROM retained_events", [], |r| r.get(0))?;
            assert_eq!(count, 1);
            Ok(())
        })
        .unwrap();
    }
}
#[test]
fn indexed_selectors_have_covering_id_plan_and_no_temporary_sort() {
    let dir = tempfile::tempdir().unwrap();
    let db = database(&dir);
    EventRepository::new(db.clone(), EventDomainId([1; 16])).unwrap();
    db.read(|c| {
        let scoped = format!("EXPLAIN QUERY PLAN {SELECT_SCOPED_RETAINED_ID}");
        for sql in [
            scoped.as_str(),
            "EXPLAIN QUERY PLAN SELECT id FROM retained_events WHERE domain=?1 AND conversation=?2 ORDER BY id",
            "EXPLAIN QUERY PLAN SELECT id FROM retained_events WHERE domain=?1 AND conversation=?2 AND id>?3 ORDER BY id LIMIT 8",
        ] {
            let mut stmt=c.prepare(sql)?;let mut rows=if sql.contains("?3"){stmt.query(params![[1u8;16].as_slice(),[1u8;32].as_slice(),[0u8;32].as_slice()])?}else{stmt.query(params![[1u8;16].as_slice(),[1u8;32].as_slice()])?};
            let mut details=String::new();while let Some(row)=rows.next()? {details.push_str(&row.get::<_,String>(3)?);}
            assert!(details.contains("COVERING INDEX retained_events_ids"),"{details}");assert!(!details.contains("TEMP B-TREE"),"{details}");
        }
        Ok(())
    }).unwrap();
}
#[test]
fn malformed_accessed_data_is_error_and_unselected_corrupt_body_is_not_decoded() {
    let dir = tempfile::tempdir().unwrap();
    let db = database(&dir);
    let repository = EventRepository::new(db.clone(), EventDomainId([1; 16])).unwrap();
    let root = event(
        &DeviceIdentity::generate(),
        1,
        vec![],
        1,
        EventKind::Message,
    );
    repository.append(&root).unwrap();
    let mut bytes = bincode::serialize(&root).unwrap();
    let last = bytes.len() - 1;
    bytes[last] ^= 1;
    db.read(|c| {
        c.execute("UPDATE retained_events SET body=?1", [bytes])?;
        Ok(())
    })
    .unwrap();
    assert!(repository.header(&root.id).unwrap().is_some());
    assert_eq!(
        repository
            .fingerprint_and_len(&root.conversation_id)
            .unwrap()
            .1,
        1
    );
    assert_eq!(
        repository
            .body_decodes
            .load(std::sync::atomic::Ordering::Relaxed),
        0
    );
    assert!(repository.get(&root.id).is_err());
    db.read(|c| {
        c.execute_batch(
            "PRAGMA ignore_check_constraints=ON; UPDATE retained_events SET seq=x'00'",
        )?;
        Ok(())
    })
    .unwrap();
    assert!(repository.header(&root.id).is_err());
    db.read(|c| {
        c.execute_batch("UPDATE event_conversations SET revision=-1")?;
        Ok(())
    })
    .unwrap();
    assert!(repository.count(&root.conversation_id).is_err());
}
#[test]
fn transaction_failure_and_counter_exhaustion_preserve_all_admission_state() {
    let dir = tempfile::tempdir().unwrap();
    let db = database(&dir);
    let repository = EventRepository::new(db.clone(), EventDomainId([1; 16])).unwrap();
    let a = DeviceIdentity::generate();
    let root = event(&a, 1, vec![], 1, EventKind::Message);
    repository.append(&root).unwrap();
    let initial = repository.metadata(&root.conversation_id).unwrap();
    let hash = repository
        .fingerprint_and_len(&root.conversation_id)
        .unwrap();
    let child = event(&a, 2, vec![root.id], 2, EventKind::ChannelReplica);
    db.read(|c| {c.execute_batch("CREATE TRIGGER fail_admission BEFORE UPDATE ON event_domains BEGIN SELECT RAISE(ABORT,'injected failure'); END")?;Ok(())}).unwrap();
    assert!(repository.append(&child).is_err());
    assert!(!repository.has(&child.id).unwrap());
    assert_eq!(repository.metadata(&root.conversation_id).unwrap(), initial);
    assert_eq!(
        repository.heads(&root.conversation_id).unwrap(),
        vec![root.id]
    );
    assert_eq!(
        repository
            .author_max(&root.conversation_id, &root.author)
            .unwrap(),
        Some(1)
    );
    assert_eq!(
        repository
            .fingerprint_and_len(&root.conversation_id)
            .unwrap(),
        hash
    );
    db.read(|c| {
        c.execute_batch(
            "DROP TRIGGER fail_admission; UPDATE event_domains SET next_commit=9223372036854775807",
        )?;
        Ok(())
    })
    .unwrap();
    assert!(matches!(
        repository.append(&child),
        Err(LogError::RepositoryCounterExhausted)
    ));
    assert!(!repository.has(&child.id).unwrap());
    db.read(|c| {c.execute_batch("UPDATE event_domains SET next_commit=1; UPDATE event_conversations SET revision=9223372036854775807")?;Ok(())}).unwrap();
    assert!(matches!(
        repository.append(&child),
        Err(LogError::RepositoryCounterExhausted)
    ));
    assert!(!repository.has(&child.id).unwrap());
}
#[test]
fn unsigned_clock_range_and_one_oversize_progress_retry_preserve_signed_events() {
    let dir = tempfile::tempdir().unwrap();
    let repository = EventRepository::new(database(&dir), EventDomainId([1; 16])).unwrap();
    let a = DeviceIdentity::generate();
    let mut events: Vec<_> = [u64::MAX, 0, i64::MAX as u64, (i64::MAX as u64) + 1]
        .into_iter()
        .enumerate()
        .map(|(n, clock)| event(&a, n as u64, vec![], clock, EventKind::Message))
        .collect();
    events[1] = Event::new(
        &a,
        events[1].conversation_id,
        events[1].seq,
        vec![],
        0,
        0,
        EventKind::Message,
        vec![1; 16384],
    );
    repository.append_channel_batch_atomic(&events).unwrap();
    let conv = events[0].conversation_id;
    let page = repository
        .headers_page(&conv, None, PageBudget::default())
        .unwrap();
    assert_eq!(
        page.items.iter().map(|e| e.lamport).collect::<Vec<_>>(),
        vec![0, i64::MAX as u64, (i64::MAX as u64) + 1, u64::MAX]
    );
    let Err(LogError::PageBudgetTooSmall { required }) = repository.events_page(
        &conv,
        None,
        PageBudget {
            rows: 1,
            bytes: 1024,
        },
    ) else {
        panic!("oversized first event must not be fetched")
    };
    assert_eq!(
        repository
            .body_decodes
            .load(std::sync::atomic::Ordering::Relaxed),
        0
    );
    let page = repository
        .events_page(
            &conv,
            None,
            PageBudget {
                rows: 1,
                bytes: required,
            },
        )
        .unwrap();
    assert_eq!(page.items, vec![events[1].clone()]);
    assert_eq!(page.charged_bytes, required);
}

#[test]
fn other_domain_parent_and_invalid_content_leave_no_metadata() {
    let dir = tempfile::tempdir().unwrap();
    let db = database(&dir);
    let repository = EventRepository::new(db.clone(), EventDomainId([1; 16])).unwrap();
    let other = EventRepository::new(db, EventDomainId([2; 16])).unwrap();
    let a = DeviceIdentity::generate();
    let root = event(&a, 1, vec![], 1, EventKind::Message);
    repository.append(&root).unwrap();
    let child = event(&a, 2, vec![root.id], 2, EventKind::Message);
    assert!(
        matches!(other.append(&child),Err(LogError::MissingParents(ids)) if ids==vec![root.id])
    );
    assert!(other.metadata(&child.conversation_id).unwrap().is_none());
    let mut corrupt = child.clone();
    corrupt.ciphertext.push(1);
    assert!(matches!(
        repository.append(&corrupt),
        Err(LogError::CorruptId)
    ));
    let mut noncanonical = child;
    noncanonical.parents.push(root.id);
    assert!(matches!(
        repository.append(&noncanonical),
        Err(LogError::NonCanonical)
    ));
    assert_eq!(repository.count(&root.conversation_id).unwrap(), 1);
}
#[test]
fn byte_limited_body_prefix_and_zero_budgets_never_fetch_the_tail() {
    let dir = tempfile::tempdir().unwrap();
    let repository = EventRepository::new(database(&dir), EventDomainId([1; 16])).unwrap();
    let a = DeviceIdentity::generate();
    let events: Vec<_> = (1..=8)
        .map(|seq| event(&a, seq, vec![], seq, EventKind::Message))
        .collect();
    repository.append_channel_batch_atomic(&events).unwrap();
    let conv = events[0].conversation_id;
    let one = repository
        .header(&events[0].id)
        .unwrap()
        .unwrap()
        .stored_bytes
        * 3
        + std::mem::size_of::<Event>();
    let page = repository
        .events_page(
            &conv,
            None,
            PageBudget {
                rows: 8,
                bytes: one * 2,
            },
        )
        .unwrap();
    assert_eq!(page.items, events[..2]);
    assert_eq!(page.charged_bytes, one * 2);
    assert!(page.next.is_some());
    assert_eq!(
        repository
            .body_decodes
            .load(std::sync::atomic::Ordering::Relaxed),
        2
    );
    for budget in [
        PageBudget { rows: 0, bytes: 1 },
        PageBudget { rows: 1, bytes: 0 },
        PageBudget {
            rows: usize::MAX,
            bytes: 1,
        },
    ] {
        assert!(matches!(
            repository.events_page(&conv, None, budget),
            Err(LogError::InvalidPageBudget)
        ));
        assert!(matches!(
            repository.parent_ids_page(&events[0].id, None, budget),
            Err(LogError::InvalidPageBudget)
        ));
    }
    assert_eq!(
        repository
            .body_decodes
            .load(std::sync::atomic::Ordering::Relaxed),
        2
    );
    let id_page = repository
        .ids_page(&conv, None, PageBudget { rows: 3, bytes: 96 })
        .unwrap();
    assert_eq!(id_page.items.capacity() * 32, id_page.charged_bytes);

    let before = body_header_runs(&repository);
    let scopes = repository.scope_query_count();
    let full = repository
        .events_page(&conv, None, PageBudget::default())
        .unwrap();
    assert_eq!(full.items, events);
    assert_eq!(
        body_header_runs(&repository) - before,
        0,
        "the open page already selected each header"
    );
    assert_eq!(
        repository.scope_query_count() - scopes,
        2,
        "page binding and first live row"
    );
    let reads = repository.body_read_counts();
    repository.begin_retirement(&conv).unwrap();
    assert!(matches!(
        repository.events_page(&conv, None, PageBudget::default()),
        Err(LogError::ConversationRetiring)
    ));
    assert_eq!(repository.body_read_counts(), reads);
}

#[test]
fn stored_body_rejects_trailing_encoding_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let db = database(&dir);
    let repository = EventRepository::new(db.clone(), EventDomainId([1; 16])).unwrap();
    let root = event(
        &DeviceIdentity::generate(),
        1,
        vec![],
        1,
        EventKind::Message,
    );
    repository.append(&root).unwrap();
    let mut bytes = bincode::serialize(&root).unwrap();
    bytes.extend_from_slice(b"trailing garbage");
    db.read(|c| {
        c.execute(
            "UPDATE retained_events SET body=?1,stored_bytes=?2",
            params![bytes, bytes.len() as i64],
        )?;
        Ok(())
    })
    .unwrap();
    assert!(repository.get(&root.id).is_err());
}

#[test]
fn known_version_rejects_changed_types_nullability_keys_constraints_and_foreign_keys() {
    for (original, changed) in [
        (
            "singleton INTEGER PRIMARY KEY CHECK(singleton=1)",
            "singleton INTEGER PRIMARY KEY",
        ),
        ("version INTEGER NOT NULL", "version TEXT NOT NULL"),
        ("max_seq BLOB NOT NULL", "max_seq INTEGER NOT NULL"),
        ("max_seq BLOB NOT NULL", "max_seq BLOB"),
        (
            "PRIMARY KEY(domain,conversation,author)",
            "PRIMARY KEY(domain,conversation,author DESC)",
        ),
        (
            "PRIMARY KEY(domain,conversation,author)",
            "PRIMARY KEY(domain,conversation,author COLLATE NOCASE)",
        ),
        (", UNIQUE(domain,conversation,author,seq)", ""),
        (", UNIQUE(domain,commit_ordinal)", ""),
        (
            "CHECK(typeof(max_seq)='blob' AND length(max_seq)=8)",
            "CHECK(length(max_seq)>0)",
        ),
        (
            ",\n FOREIGN KEY(domain,conversation) REFERENCES event_conversations(domain,conversation)\n",
            "\n",
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let db = database(&dir);
        let ddl = schema::SCHEMA.replace(original, changed);
        assert_ne!(ddl, schema::SCHEMA, "fixture must change {original}");
        db.transaction(|tx| {
            tx.execute_batch(&ddl)?;
            Ok(())
        })
        .unwrap();
        let before: Vec<String> = db
            .read(|c| {
                let mut stmt =
                    c.prepare("SELECT sql FROM sqlite_master WHERE sql IS NOT NULL ORDER BY name")?;
                Ok(stmt
                    .query_map([], |r| r.get(0))?
                    .collect::<Result<_, _>>()?)
            })
            .unwrap();
        assert!(
            matches!(
                EventRepository::new(db.clone(), EventDomainId([1; 16])),
                Err(LogError::IncompatibleEventSchema)
            ),
            "must reject changed authority: {original}"
        );
        db.read(|c| {
            let mut stmt =
                c.prepare("SELECT sql FROM sqlite_master WHERE sql IS NOT NULL ORDER BY name")?;
            let after: Vec<String> = stmt
                .query_map([], |r| r.get(0))?
                .collect::<Result<_, _>>()?;
            assert_eq!(after, before);
            let domains: i64 =
                c.query_row("SELECT count(*) FROM event_domains", [], |r| r.get(0))?;
            assert_eq!(domains, 0);
            Ok(())
        })
        .unwrap();
    }
}
#[test]
fn bounded_version_vector_discovers_all_authors_gaps_and_full_range_maxima() {
    let dir = tempfile::tempdir().unwrap();
    let db = database(&dir);
    let repository = EventRepository::new(db.clone(), EventDomainId([1; 16])).unwrap();
    let other = EventRepository::new(db, EventDomainId([2; 16])).unwrap();
    let mut oracle = super::super::EventLog::default();
    let mut events = Vec::new();
    for sequences in [&[1, 7, 3][..], &[0, u64::MAX, 9][..], &[8, 4][..]] {
        let author = DeviceIdentity::generate();
        for &seq in sequences {
            events.push(event(&author, seq, vec![], seq, EventKind::Message));
        }
    }
    for e in &events {
        oracle.append(e.clone()).unwrap();
    }
    repository.append_channel_batch_atomic(&events).unwrap();
    let conv = events[0].conversation_id;
    let mut cursor = None;
    let mut maxima = std::collections::HashMap::new();
    loop {
        let page = repository
            .author_maxima_page(
                &conv,
                cursor.as_ref(),
                PageBudget {
                    rows: 1,
                    bytes: std::mem::size_of::<super::pages::AuthorMaximum>(),
                },
            )
            .unwrap();
        assert!(page.items.len() <= 1);
        for row in page.items {
            maxima.insert(row.author, row.max_seq);
        }
        cursor = page.next;
        if cursor.is_none() {
            break;
        }
    }
    assert_eq!(maxima, oracle.version_vector(&conv));
    assert_eq!(maxima.len(), 3);
    assert!(
        other
            .author_maxima_page(&conv, None, PageBudget::default())
            .unwrap()
            .items
            .is_empty()
    );
    let page = repository
        .author_maxima_page(
            &conv,
            None,
            PageBudget {
                rows: 1,
                bytes: 128,
            },
        )
        .unwrap();
    let cursor = page.next.unwrap();
    assert!(matches!(
        repository.ids_page(&conv, Some(&cursor), PageBudget::default()),
        Err(LogError::StaleCursor)
    ));
    assert!(matches!(
        repository.author_maxima_page(&conv, None, PageBudget { rows: 1, bytes: 1 }),
        Err(LogError::PageBudgetTooSmall { .. })
    ));
    assert_eq!(
        repository
            .body_decodes
            .load(std::sync::atomic::Ordering::Relaxed),
        0
    );
}
#[test]
fn another_conversation_append_preserves_conversation_cursor() {
    let dir = tempfile::tempdir().unwrap();
    let repository = EventRepository::new(database(&dir), EventDomainId([1; 16])).unwrap();
    let a = DeviceIdentity::generate();
    let root = event(&a, 1, vec![], 1, EventKind::Message);
    let child = event(&a, 2, vec![root.id], 2, EventKind::Message);
    repository
        .append_channel_batch_atomic(&[root.clone(), child.clone()])
        .unwrap();
    let page = repository
        .headers_page(
            &root.conversation_id,
            None,
            PageBudget {
                rows: 1,
                bytes: 4096,
            },
        )
        .unwrap();
    let cursor = page.next.unwrap();
    let other = Event::new(
        &a,
        ConversationId::new([2; 32]),
        1,
        vec![],
        1,
        1,
        EventKind::Message,
        vec![],
    );
    repository.append(&other).unwrap();
    assert_eq!(
        repository
            .headers_page(&root.conversation_id, Some(&cursor), PageBudget::default())
            .unwrap()
            .items[0]
            .id,
        child.id
    );
}
#[test]
fn oversized_metadata_arithmetic_errors_before_selecting_body() {
    let dir = tempfile::tempdir().unwrap();
    let db = database(&dir);
    let repository = EventRepository::new(db.clone(), EventDomainId([1; 16])).unwrap();
    let root = event(
        &DeviceIdentity::generate(),
        1,
        vec![],
        1,
        EventKind::Message,
    );
    repository.append(&root).unwrap();
    db.read(|c| {c.execute_batch("PRAGMA ignore_check_constraints=ON; UPDATE retained_events SET stored_bytes=9223372036854775807")?;Ok(())}).unwrap();
    assert!(matches!(
        repository.events_page(
            &root.conversation_id,
            None,
            PageBudget {
                rows: 1,
                bytes: usize::MAX
            }
        ),
        Err(LogError::RepositoryCounterExhausted)
    ));
    assert_eq!(
        repository
            .body_decodes
            .load(std::sync::atomic::Ordering::Relaxed),
        0
    );
}

#[test]
fn empty_channel_batch_is_noop_for_existing_and_unknown_conversations() {
    let dir = tempfile::tempdir().unwrap();
    let db = database(&dir);
    let repository = EventRepository::new(db.clone(), EventDomainId([1; 16])).unwrap();
    repository.append_channel_batch_atomic(&[]).unwrap();
    let a = DeviceIdentity::generate();
    let root = event(&a, 1, vec![], 1, EventKind::Message);
    repository.append(&root).unwrap();
    let before = repository.metadata(&root.conversation_id).unwrap();
    let hash = repository
        .fingerprint_and_len(&root.conversation_id)
        .unwrap();
    repository.append_channel_batch_atomic(&[]).unwrap();
    assert_eq!(repository.metadata(&root.conversation_id).unwrap(), before);
    assert_eq!(
        repository
            .fingerprint_and_len(&root.conversation_id)
            .unwrap(),
        hash
    );
    db.read(|c| {
        let next: i64 = c.query_row("SELECT next_commit FROM event_domains", [], |r| r.get(0))?;
        assert_eq!(next, 1);
        Ok(())
    })
    .unwrap();
}
#[test]
fn false_small_body_metadata_is_rejected_before_blob_fetch() {
    let dir = tempfile::tempdir().unwrap();
    let db = database(&dir);
    let repository = EventRepository::new(db.clone(), EventDomainId([1; 16])).unwrap();
    let a = DeviceIdentity::generate();
    let root = Event::new(
        &a,
        ConversationId::new([1; 32]),
        1,
        vec![],
        1,
        1,
        EventKind::Message,
        vec![1; 16384],
    );
    repository.append(&root).unwrap();
    db.read(|c| {
        c.execute_batch(
            "PRAGMA ignore_check_constraints=ON; UPDATE retained_events SET stored_bytes=1",
        )?;
        Ok(())
    })
    .unwrap();
    let before = repository.body_read_counts();
    assert!(matches!(
        repository.get_bounded(&root.id, usize::MAX),
        Err(LogError::CorruptFile(_))
    ));
    assert_eq!(repository.body_read_counts(), before);
    assert!(
        repository
            .events_page(
                &root.conversation_id,
                None,
                PageBudget {
                    rows: 1,
                    bytes: 1024
                }
            )
            .is_err()
    );
    assert_eq!(
        repository
            .body_decodes
            .load(std::sync::atomic::Ordering::Relaxed),
        0
    );
}

#[test]
fn known_version_preserves_ddl_token_boundaries_when_validating_column_authority() {
    let dir = tempfile::tempdir().unwrap();
    let db = database(&dir);
    let ddl = schema::SCHEMA.replace("max_seq BLOB NOT NULL", "max_seq BLOBNOTNULL");
    db.transaction(|tx| {
        tx.execute_batch(&ddl)?;
        Ok(())
    })
    .unwrap();
    db.read(|c| {
        let (kind,required):(String,i64)=c.query_row("SELECT type,\"notnull\" FROM pragma_table_info('event_author_max') WHERE name='max_seq'",[],|r|Ok((r.get(0)?,r.get(1)?)))?;
        assert_eq!((kind,required),("BLOBNOTNULL".into(),0));
        Ok(())
    }).unwrap();
    assert!(matches!(
        EventRepository::new(db.clone(), EventDomainId([1; 16])),
        Err(LogError::IncompatibleEventSchema)
    ));
    db.read(|c| {
        let domains: i64 = c.query_row("SELECT count(*) FROM event_domains", [], |r| r.get(0))?;
        assert_eq!(domains, 0);
        Ok(())
    })
    .unwrap();
}

fn assert_vector_length_rejected_before_event_decode(field: &str) {
    for matching_header in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let db = database(&dir);
        let repository = EventRepository::new(db.clone(), EventDomainId([1; 16])).unwrap();
        let root = event(
            &DeviceIdentity::generate(),
            1,
            vec![],
            1,
            EventKind::Message,
        );
        repository.append(&root).unwrap();
        // Derive each length-prefix position from the existing fixint types,
        // rather than baking Event's current field byte offsets into a fixture.
        let parent_offset =
            bincode::serialized_size(&(root.id, root.conversation_id, root.author, root.seq))
                .unwrap();
        let cipher_offset = bincode::serialized_size(&(
            root.id,
            root.conversation_id,
            root.author,
            root.seq,
            &root.parents,
            root.lamport,
            root.wall_clock,
            root.kind,
        ))
        .unwrap();
        let signature_offset = bincode::serialized_size(&(
            root.id,
            root.conversation_id,
            root.author,
            root.seq,
            &root.parents,
            root.lamport,
            root.wall_clock,
            root.kind,
            &root.ciphertext,
        ))
        .unwrap();
        let (offset, column) = match field {
            "parents" => (parent_offset, "parent_count"),
            "ciphertext" => (cipher_offset, "ciphertext_bytes"),
            "signature" => (signature_offset, "signature_bytes"),
            _ => unreachable!(),
        };
        let claimed = if matching_header { 4096_u64 } else { u64::MAX };
        let mut bytes = bincode::serialize(&root).unwrap();
        let prefix = bincode::serialize(&claimed).unwrap();
        let offset = offset as usize;
        bytes[offset..offset + prefix.len()].copy_from_slice(&prefix);
        db.read(|c| {
            c.execute("UPDATE retained_events SET body=?1", [bytes])?;
            if matching_header {
                c.execute(
                    &format!("UPDATE retained_events SET {column}=?1"),
                    [claimed as i64],
                )?;
            }
            Ok(())
        })
        .unwrap();
        assert!(
            repository
                .events_page(
                    &root.conversation_id,
                    None,
                    PageBudget {
                        rows: 1,
                        bytes: 4096
                    }
                )
                .is_err()
        );
        assert_eq!(
            repository
                .body_decodes
                .load(std::sync::atomic::Ordering::Relaxed),
            0,
            "{field}: corrupt length must fail before derived Event deserialization; matching_header={matching_header}"
        );
    }
}
#[test]
fn corrupt_parent_length_is_rejected_before_length_driven_allocation() {
    assert_vector_length_rejected_before_event_decode("parents");
}
#[test]
fn corrupt_ciphertext_length_is_rejected_before_length_driven_allocation() {
    assert_vector_length_rejected_before_event_decode("ciphertext");
}
#[test]
fn corrupt_signature_length_is_rejected_before_length_driven_allocation() {
    assert_vector_length_rejected_before_event_decode("signature");
}

#[test]
fn causal_order_work_is_persisted_in_encrypted_ordinary_tables() {
    let dir = tempfile::tempdir().unwrap();
    let db = database(&dir);
    let _repository = EventRepository::new(db.clone(), EventDomainId([1; 16])).unwrap();
    db.read(|c| {
        let count:i64 = c.query_row("SELECT count(*) FROM sqlite_master WHERE type='table' AND name IN ('event_order_jobs','event_order_work','event_order_rows','event_order_current')", [], |r|r.get(0))?;
        assert_eq!(count,4,"exact causal order needs persistent resumable encrypted work");
        Ok(())
    }).unwrap();
}

#[test]
fn maintenance_estimates_are_persisted_separately_from_stored_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let db = database(&dir);
    let repository = EventRepository::new(db.clone(), EventDomainId([1; 16])).unwrap();
    db.read(|c| {
        let columns: i64 = c.query_row("SELECT count(*) FROM pragma_table_info('event_domains') WHERE name IN ('estimated_bytes','source_revision')", [], |r|r.get(0))?;
        assert_eq!(columns,2,"maintenance requires durable estimated bytes and mutation revision");
        Ok(())
    }).unwrap();
    let identity = DeviceIdentity::generate();
    let root = event(&identity, 1, vec![], 1, EventKind::Message);
    let child = event(&identity, 2, vec![root.id], 2, EventKind::Profile);
    repository.append(&root).unwrap();
    repository.append(&child).unwrap();
    repository.append(&child).unwrap();
    db.read(|c| {
        let totals:(i64,i64,i64)=c.query_row("SELECT d.estimated_bytes,c.estimated_bytes,d.source_revision FROM event_domains d JOIN event_conversations c USING(domain) WHERE domain=?1", [[1u8;16].as_slice()],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?)))?;
        assert_eq!(totals,(800,800,2));
        Ok(())
    }).unwrap();
    assert_eq!(
        repository
            .body_decodes
            .load(std::sync::atomic::Ordering::Relaxed),
        0
    );
}

#[test]
fn maintenance_drop_is_scoped_atomic_and_recreate_cannot_reuse_cursor() {
    let dir = tempfile::tempdir().unwrap();
    let db = database(&dir);
    let repository = EventRepository::new(db.clone(), EventDomainId([1; 16])).unwrap();
    let other = EventRepository::new(db.clone(), EventDomainId([2; 16])).unwrap();
    let identity = DeviceIdentity::generate();
    let first = event(&identity, 1, vec![], 1, EventKind::Message);
    let second = event(&identity, 2, vec![first.id], 2, EventKind::Message);
    repository.append(&first).unwrap();
    repository.append(&second).unwrap();
    other.append(&first).unwrap();
    let cursor = repository
        .headers_page(
            &first.conversation_id,
            None,
            PageBudget {
                rows: 1,
                bytes: 4096,
            },
        )
        .unwrap()
        .next
        .unwrap();
    assert_eq!(
        repository
            .drop_conversation(&first.conversation_id)
            .unwrap(),
        2
    );
    assert_eq!(repository.count(&first.conversation_id).unwrap(), 0);
    assert_eq!(other.count(&first.conversation_id).unwrap(), 1);
    assert!(matches!(
        repository.headers_page(&first.conversation_id, Some(&cursor), PageBudget::default()),
        Err(LogError::StaleCursor)
    ));
    repository.append(&first).unwrap();
    repository.append(&second).unwrap();
    assert!(matches!(
        repository.headers_page(&first.conversation_id, Some(&cursor), PageBudget::default()),
        Err(LogError::StaleCursor)
    ));
    assert_eq!(
        repository
            .body_decodes
            .load(std::sync::atomic::Ordering::Relaxed),
        0
    );
}

#[test]
fn physical_domain_charge_tracks_append_duplicate_and_drop() {
    let dir = tempfile::tempdir().unwrap();
    let db = database(&dir);
    let repo = EventRepository::new(db.clone(), EventDomainId([1; 16])).unwrap();
    let e = event(
        &DeviceIdentity::generate(),
        1,
        vec![],
        1,
        EventKind::Message,
    );
    repo.append(&e).unwrap();
    repo.append(&e).unwrap();
    let charge = || {
        db.read(|c| {
            Ok(c.query_row(
                "SELECT event_count,estimated_bytes FROM event_domains WHERE domain=?1",
                [[1u8; 16].as_slice()],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)),
            )?)
        })
    };
    assert_eq!(charge().unwrap(), (1, 384));
    repo.drop_conversation(&e.conversation_id).unwrap();
    assert_eq!(charge().unwrap(), (0, 0));
}

#[test]
fn retirement_schema_has_explicit_lifecycle_and_durable_job_authority() {
    let dir = tempfile::tempdir().unwrap();
    let db = database(&dir);
    let _repo = EventRepository::new(db.clone(), EventDomainId([1; 16])).unwrap();
    db.read(|c| {
        let lifecycle: i64 = c.query_row(
            "SELECT count(*) FROM pragma_table_info('event_conversations') WHERE name='lifecycle'",
            [],
            |r| r.get(0),
        )?;
        assert_eq!(
            lifecycle, 1,
            "retirement must have an explicit indexed lifecycle"
        );
        let jobs: i64 = c.query_row(
            "SELECT count(*) FROM sqlite_master WHERE name='event_retirement_jobs'",
            [],
            |r| r.get(0),
        )?;
        assert_eq!(jobs, 1, "retirement progress must survive reopen");
        Ok(())
    })
    .unwrap();
}

#[test]
fn retirement_logical_visibility_precedes_physical_reclamation() {
    let dir = tempfile::tempdir().unwrap();
    let repo = EventRepository::new(database(&dir), EventDomainId([1; 16])).unwrap();
    let e = event(
        &DeviceIdentity::generate(),
        1,
        vec![],
        1,
        EventKind::Message,
    );
    repo.append(&e).unwrap();
    let ids = [e.id, e.id, EventId::new([0; 32])];
    let headers = repo.headers_by_id(&ids).unwrap();
    assert_eq!(headers.len(), 1);
    assert_eq!(headers[0].id, e.id);
    repo.database.transaction(|c| {
        c.execute("UPDATE event_conversations SET lifecycle=1,destructive_epoch=1,revision=2 WHERE domain=?1 AND conversation=?2", params![repo.domain.0.as_slice(),e.conversation_id.as_bytes().as_slice()])?;
        c.execute("INSERT INTO event_retirement_jobs(domain,conversation,store_uuid,epoch,revision) VALUES(?1,?2,?3,1,2)",params![repo.domain.0.as_slice(),e.conversation_id.as_bytes().as_slice(),repo.store_uuid.as_slice()])?;
        Ok(())
    }).unwrap();
    assert!(matches!(
        repo.headers_by_id(&ids),
        Err(LogError::ConversationRetiring)
    ));
    assert!(
        repo.get(&e.id).is_err(),
        "hidden bodies must be unavailable before physical deletion"
    );
    assert!(
        repo.append(&e).is_err(),
        "hidden duplicate must not qualify"
    );
    assert!(repo.metadata(&e.conversation_id).is_err());
}

#[test]
fn validated_growth_gate_blocks_without_mutation_and_never_runs_for_duplicates_or_invalid_events() {
    let dir = tempfile::tempdir().unwrap();
    let db = database(&dir);
    let repo = EventRepository::new(db.clone(), EventDomainId([1; 16])).unwrap();
    let identity = DeviceIdentity::generate();
    let e = event(&identity, 1, vec![], 1, EventKind::Message);
    let charge = db.read(|c| repo.domain_charge_on(c)).unwrap();
    let result = db
        .transaction(|c| {
            repo.append_with_gate_on(c, &e, |cost| {
                assert_eq!(cost, 384);
                Ok(AppendGate::Block("local resource"))
            })
        })
        .unwrap();
    assert!(matches!(result, GatedAppend::Blocked("local resource")));
    assert_eq!(db.read(|c| repo.domain_charge_on(c)).unwrap(), charge);
    assert!(repo.get(&e.id).unwrap().is_none());
    repo.append(&e).unwrap();
    let result = db
        .transaction(|c| {
            repo.append_with_gate_on(c, &e, |_| -> Result<AppendGate<()>, LogError> {
                panic!("duplicate must not reserve growth")
            })
        })
        .unwrap();
    assert!(matches!(
        result,
        GatedAppend::Accepted(AppendOutcome::Duplicate)
    ));
    let mut forged = e.clone();
    forged.sig[0] ^= 1;
    assert!(matches!(
        db.transaction(|c| repo.append_with_gate_on(
            c,
            &forged,
            |_| -> Result<AppendGate<()>, LogError> {
                panic!("invalid duplicate must not call growth gate")
            }
        )),
        Err(LogError::BadSignature)
    ));
    let missing = event(
        &identity,
        2,
        vec![EventId::new([9; 32])],
        2,
        EventKind::Message,
    );
    assert!(matches!(
        db.transaction(|c| repo.append_with_gate_on(
            c,
            &missing,
            |_| -> Result<AppendGate<()>, LogError> {
                panic!("missing parent must not call growth gate")
            }
        )),
        Err(LogError::MissingParents(_))
    ));
    let equiv = event(&identity, 1, vec![], 2, EventKind::Message);
    assert!(matches!(
        db.transaction(|c| repo.append_with_gate_on(
            c,
            &equiv,
            |_| -> Result<AppendGate<()>, LogError> {
                panic!("equivocation must not call growth gate")
            }
        )),
        Err(LogError::AuthorEquivocation { .. })
    ));
}

fn receive_profile(
    dir: &tempfile::TempDir,
) -> (
    Arc<crate::storage::profile::context::ProfileStorage>,
    EventRepository,
    DeviceIdentity,
    crate::identity::account::Account,
) {
    use crate::{
        identity::account::Account,
        storage::profile::{ProfileStorageLease, context::ProfileStorage},
    };
    let local = DeviceIdentity::generate();
    let account = Account::generate();
    let profile = ProfileStorage::open_participant(
        ProfileStorageLease::acquire(dir.path()).unwrap(),
        &local.public(),
        &account.public(),
        &dir.path().join("messages.log"),
        &dir.path().join("sent.log"),
        "password",
    )
    .unwrap();
    profile.complete_participant("password", None).unwrap();
    drop(crate::eventlog::PersistentEventLog::open_profile(profile.clone(), "password").unwrap());
    drop(
        crate::node::received_store::ReceivedStore::from_profile(
            profile.clone(),
            &dir.path().join("received.log"),
            "password",
        )
        .unwrap(),
    );
    let repository =
        EventRepository::from_profile(profile.clone(), EventDomainId(*b"MeshPartEventsV1"))
            .unwrap();
    (profile, repository, local, account)
}

#[test]
fn runtime_metadata_received_work_retries_fairly_and_reopens_without_body_reads() {
    let dir = tempfile::tempdir().unwrap();
    let (profile, repo, local, account) = receive_profile(&dir);
    let database = profile.database();
    let domain = EventDomainId(*b"MeshPartEventsV1");
    let peer = DeviceIdentity::generate();
    let mut events = Vec::new();
    for n in 0..257 {
        let item = event(&peer, n + 1, vec![], n, EventKind::Message);
        repo.append(&item).unwrap();
        events.push(item);
    }
    let conv = events[0].conversation_id;
    repo.initialize_receiving(
        Author::from_ed25519(local.public().ed25519_pub),
        &account.public(),
    )
    .unwrap();
    let first = repo
        .pending_receive_ids(conv, 128, 8 * 1024 * 1024)
        .unwrap();
    assert_eq!(first.len(), 128);
    let second = repo
        .pending_receive_ids(conv, 128, 8 * 1024 * 1024)
        .unwrap();
    assert_eq!(second.len(), 128);
    assert!(!second.iter().any(|id| first.contains(id)));
    let third = repo
        .pending_receive_ids(conv, 128, 8 * 1024 * 1024)
        .unwrap();
    assert_eq!(
        third[0], events[256].id,
        "an old unknown key cannot starve a later processable event"
    );
    database
        .transaction(|c| {
            c.execute(
                "INSERT INTO transcript_received_evidence VALUES(?1,?2)",
                params![
                    events[256].id.as_bytes().as_slice(),
                    conv.as_bytes().as_slice()
                ],
            )?;
            Ok(())
        })
        .unwrap();
    assert_eq!(repo.body_read_counts(), (0, 0));
    drop(repo);
    let reopened = EventRepository::from_profile(profile.clone(), domain).unwrap();
    reopened
        .initialize_receiving(
            Author::from_ed25519(local.public().ed25519_pub),
            &account.public(),
        )
        .unwrap();
    for _ in 0..4 {
        assert!(
            !reopened
                .pending_receive_ids(conv, 128, 8 * 1024 * 1024)
                .unwrap()
                .contains(&events[256].id)
        );
    }
    assert_eq!(reopened.body_read_counts(), (0, 0));
    assert!(matches!(
        reopened.pending_receive_ids(conv, usize::MAX, 1),
        Err(LogError::InvalidPageBudget)
    ));
    assert_eq!(reopened.body_read_counts(), (0, 0));
}

#[test]
fn runtime_metadata_dm_scope_filters_new_and_preexisting_non_dm_tickets() {
    use crate::node::{conversation, delivery_receipt};
    let dir = tempfile::tempdir().unwrap();
    let (profile, old, local, account) = receive_profile(&dir);
    let owner = Author::from_ed25519(local.public().ed25519_pub);
    let peer = DeviceIdentity::generate();
    let unrelated = event(&peer, 1, vec![], 1, EventKind::Message);
    old.append(&unrelated).unwrap();
    old.initialize_receiving(owner, &account.public()).unwrap();
    assert_eq!(
        old.pending_receive_ids(unrelated.conversation_id, 1, 8192)
            .unwrap(),
        [unrelated.id]
    );
    drop(old);
    let repo = EventRepository::from_profile(profile, EventDomainId(*b"MeshPartEventsV1")).unwrap();
    repo.initialize_scoped_receiving(
        owner,
        &account.public(),
        conversation::receives_device_pair_event,
    )
    .unwrap();
    let dm = conversation::dm_conversation_id(&local.public(), &peer.public());
    let receipt = delivery_receipt::delivery_conversation_id(&local.public(), &peer.public());
    let signed =
        |conv, seq, kind| Event::new(&peer, conv, seq, vec![], seq, seq, kind, vec![42; 32]);
    let message = signed(dm, 2, EventKind::Message);
    let action = signed(dm, 3, EventKind::React);
    let acknowledgment = signed(receipt, 4, EventKind::Message);
    let other_action = signed(receipt, 5, EventKind::React);
    let new_chunk = signed(unrelated.conversation_id, 6, EventKind::Message);
    for e in [
        &message,
        &action,
        &acknowledgment,
        &other_action,
        &new_chunk,
    ] {
        repo.append(e).unwrap();
    }
    let before = repo.body_read_counts();
    assert!(
        repo.pending_receive_ids(unrelated.conversation_id, 128, 1)
            .unwrap()
            .is_empty()
    );
    assert!(
        repo.pending_control_ids(receipt, 128, 1)
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        repo.pending_receive_ids(dm, 128, 8192).unwrap(),
        [message.id]
    );
    assert_eq!(
        repo.pending_control_ids(dm, 128, 8192).unwrap(),
        [action.id]
    );
    assert_eq!(
        repo.pending_receive_ids(receipt, 128, 8192).unwrap(),
        [acknowledgment.id]
    );
    super::receiving::take_receive_selection_work();
    assert!(
        repo.pending_receive_ids(unrelated.conversation_id, 128, 1)
            .unwrap()
            .is_empty()
    );
    assert_eq!(super::receiving::take_receive_selection_work(), (0, 0));
    assert_eq!(repo.body_read_counts(), before);
    assert!(repo.has(&unrelated.id).unwrap() && repo.has(&new_chunk.id).unwrap());
}

#[test]
fn runtime_metadata_quiet_receive_skips_queue_selection_and_observes_new_commits() {
    let directory = tempfile::tempdir().unwrap();
    let (_profile, repository, local, account) = receive_profile(&directory);
    repository
        .initialize_receiving(
            Author::from_ed25519(local.public().ed25519_pub),
            &account.public(),
        )
        .unwrap();
    let message = event(
        &DeviceIdentity::generate(),
        1,
        vec![],
        1,
        EventKind::Message,
    );
    let conv = message.conversation_id;
    super::receiving::take_receive_selection_work();
    assert!(
        repository
            .pending_receive_ids(conv, 1, 8192)
            .unwrap()
            .is_empty()
    );
    assert!(
        repository
            .pending_control_ids(conv, 1, 8192)
            .unwrap()
            .is_empty()
    );
    assert_eq!(super::receiving::take_receive_selection_work(), (0, 0));
    repository.append(&message).unwrap();
    assert!(
        repository
            .pending_control_ids(conv, 1, 8192)
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        repository.pending_receive_ids(conv, 1, 8192).unwrap(),
        vec![message.id]
    );
    assert!(super::receiving::take_receive_selection_work().0 > 0);
}

#[test]
fn receive_retry_overflow_preserves_eight_unchanged_pages() {
    let dir = tempfile::tempdir().unwrap();
    let (profile, repo, local, account) = receive_profile(&dir);
    let peer = DeviceIdentity::generate();
    let mut pages = Vec::new();
    for n in 1..=9 {
        let conv = ConversationId::new([n; 32]);
        let item = Event::new(
            &peer,
            conv,
            1,
            vec![],
            1,
            1,
            EventKind::Message,
            vec![n; 64],
        );
        repo.append(&item).unwrap();
        pages.push((conv, item.id));
    }
    repo.initialize_receiving(
        Author::from_ed25519(local.public().ed25519_pub),
        &account.public(),
    )
    .unwrap();
    let commits = profile.database().successful_write_commits();
    let reads = repo.body_read_counts();
    super::receiving::take_receive_selection_work();
    for expected in [9, 1, 1] {
        let mut selections = 0;
        for &(conv, id) in &pages {
            assert_eq!(repo.pending_receive_ids(conv, 128, 8192).unwrap(), [id]);
            selections += usize::from(super::receiving::take_receive_selection_work().0 > 0);
        }
        assert_eq!(
            selections, expected,
            "only overflow should rejoin event metadata"
        );
    }
    assert_eq!(profile.database().successful_write_commits(), commits);
    assert_eq!(repo.body_read_counts(), reads);
}

#[test]
fn receive_retry_rotates_when_the_remaining_bytes_cannot_fit_the_next_event() {
    for controls in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let (_profile, repo, local, account) = receive_profile(&dir);
        let peer = DeviceIdentity::generate();
        let conv = ConversationId::new([1; 32]);
        let kind = if controls {
            EventKind::React
        } else {
            EventKind::Message
        };
        let mut ids = Vec::new();
        for n in 1..=3 {
            let item = Event::new(&peer, conv, n, vec![], n, 1, kind, vec![1; 1024]);
            repo.append(&item).unwrap();
            ids.push(item.id);
        }
        repo.initialize_receiving(
            Author::from_ed25519(local.public().ed25519_pub),
            &account.public(),
        )
        .unwrap();
        let select = |bytes| {
            if controls {
                repo.pending_control_ids(conv, 128, bytes)
            } else {
                repo.pending_receive_ids(conv, 128, bytes)
            }
        };
        // Ask the selector for the exact single-event cost, including overhead.
        let reads = repo.body_read_counts();
        let Err(LogError::PageBudgetTooSmall { required }) = select(1) else {
            panic!("expected a one-event lower bound");
        };
        for &id in ids.iter().cycle().take(6) {
            assert_eq!(select(required).unwrap(), [id]);
        }
        assert_eq!(select(required * 3).unwrap(), ids);
        assert_eq!(repo.body_read_counts(), reads);
    }
}

#[test]
fn receive_retry_reuses_complete_ids_until_queue_evidence_changes() {
    let directory = tempfile::tempdir().unwrap();
    let (_profile, repo, local, account) = receive_profile(&directory);
    repo.initialize_receiving(
        Author::from_ed25519(local.public().ed25519_pub),
        &account.public(),
    )
    .unwrap();
    let remote = DeviceIdentity::generate();
    let message = event(&remote, 1, vec![], 1, EventKind::Message);
    let conv = message.conversation_id;
    repo.append(&message).unwrap();
    assert!(!repo.discover_receives().unwrap());
    assert_eq!(
        repo.pending_receive_ids(conv, 128, 8192).unwrap(),
        [message.id]
    );
    assert!(super::receiving::take_receive_selection_work().0 > 0);
    for _ in 0..4 {
        assert_eq!(
            repo.pending_receive_ids(conv, 128, 8192).unwrap(),
            [message.id]
        );
        assert_eq!(
            super::receiving::take_receive_selection_work(),
            (0, 0),
            "unchanged retry rejoined retained event metadata"
        );
    }
    assert!(matches!(
        repo.pending_receive_ids(conv, 128, 1),
        Err(LogError::PageBudgetTooSmall { .. })
    ));
    assert!(
        repo.pending_control_ids(conv, 128, 8192)
            .unwrap()
            .is_empty()
    );
    let next = event(&remote, 2, vec![message.id], 2, EventKind::Message);
    repo.append(&next).unwrap();
    assert_eq!(
        repo.pending_receive_ids(conv, 128, 8192).unwrap(),
        [message.id, next.id]
    );
    repo.complete_control(message.id).unwrap();
    assert_eq!(
        repo.pending_receive_ids(conv, 128, 8192).unwrap(),
        [next.id]
    );
    for limit in 1..=9 {
        assert_eq!(
            repo.pending_receive_ids(conv, limit, 8192).unwrap(),
            [next.id]
        );
    }
    super::receiving::take_receive_selection_work();
    assert_eq!(repo.pending_receive_ids(conv, 1, 8192).unwrap(), [next.id]);
    assert_eq!(
        super::receiving::take_receive_selection_work(),
        (0, 0),
        "other page limits must not evict this unchanged request"
    );
    assert_eq!(repo.pending_receive_ids(conv, 9, 8192).unwrap(), [next.id]);
    assert!(
        super::receiving::take_receive_selection_work().0 > 0,
        "an uncached limit must still run an indexed selection"
    );
}

#[test]
fn runtime_metadata_receive_selection_vm_work_is_independent_of_retained_history() {
    for controls in [false, true] {
        let mut measured = Vec::new();
        for count in [256, 1024] {
            let directory = tempfile::tempdir().unwrap();
            let (profile, repository, local, account) = receive_profile(&directory);
            // Authored retained history is not receive work. Keep one remote
            // candidate in the same conversation and leave statistics cold.
            for sequence in 1..=count {
                repository
                    .append(&event(
                        &local,
                        sequence,
                        vec![],
                        sequence,
                        EventKind::Message,
                    ))
                    .unwrap();
            }
            let pending = event(
                &DeviceIdentity::generate(),
                count + 1,
                vec![],
                count + 1,
                if controls {
                    EventKind::Delete
                } else {
                    EventKind::Message
                },
            );
            repository.append(&pending).unwrap();
            repository
                .initialize_receiving(
                    Author::from_ed25519(local.public().ed25519_pub),
                    &account.public(),
                )
                .unwrap();
            let pending_rows: i64 = profile
                .database()
                .read(|c| {
                    c.query_row(
                        "SELECT count(*) FROM participant_receive_pending WHERE domain=?1",
                        [repository.domain.0.as_slice()],
                        |row| row.get(0),
                    )
                    .map_err(LogError::from)
                })
                .unwrap();
            assert_eq!(pending_rows, 1);
            let before = repository.body_read_counts();
            let ids = if controls {
                repository.pending_control_ids(pending.conversation_id, 128, 8 * 1024 * 1024)
            } else {
                repository.pending_receive_ids(pending.conversation_id, 128, 8 * 1024 * 1024)
            }
            .unwrap();
            assert_eq!(ids, vec![pending.id]);
            assert_eq!(repository.body_read_counts(), before);
            measured.push(super::receiving::take_receive_selection_work());
        }
        // Count real bundled SQLite VM instructions, including rejected join
        // work; a LIMIT on returned rows cannot establish this bound.
        println!(
            "receive selection VM steps: controls={controls}, history256={}, history1024={}",
            measured[0].0, measured[1].0
        );
        assert!(
            measured.iter().all(|(steps, _)| *steps <= 512),
            "one pending receive must not scan the retained event domain"
        );
        assert!(
            measured.iter().all(|(_, sorts)| *sorts == 0),
            "pending receive order must come from its bounded queue index"
        );
        assert!(
            measured[1].0 <= measured[0].0 + 128,
            "retained history growth must not scale fixed pending selection work"
        );
    }
}

#[test]
fn runtime_metadata_receive_bootstrap_resumes_and_keeps_control_work_separate() {
    let dir = tempfile::tempdir().unwrap();
    let (profile, repo, local, account) = receive_profile(&dir);
    let database = profile.database();
    let domain = EventDomainId(*b"MeshPartEventsV1");
    let peer = DeviceIdentity::generate();
    let author = Author::from_ed25519(local.public().ed25519_pub);
    repo.initialize_receiving(author, &account.public())
        .unwrap();
    for n in 0..257 {
        repo.append(&event(&peer, n + 1, vec![], n, EventKind::Message))
            .unwrap();
    }
    let control = event(&peer, 258, vec![], 258, EventKind::Delete);
    repo.append(&control).unwrap();
    assert!(repo.discover_receives().unwrap());
    // A crash after a committed migration page must resume the unfinished scan.
    database
        .transaction(|c| {
            c.execute(
                "UPDATE participant_receive_scan SET initialized=0 WHERE domain=?1",
                [domain.0.as_slice()],
            )?;
            Ok(())
        })
        .unwrap();
    drop(repo);
    let repo = EventRepository::from_profile(profile.clone(), domain).unwrap();
    repo.initialize_receiving(author, &account.public())
        .unwrap();
    let (after, through) = repo.bootstrap_control_position().unwrap();
    assert_eq!(after, -1);
    assert!(through >= 257);
    assert_eq!(
        repo.pending_control_ids(control.conversation_id, 1, 4096)
            .unwrap(),
        vec![control.id]
    );
    assert_eq!(
        repo.pending_receive_ids(control.conversation_id, 128, 8 * 1024 * 1024)
            .unwrap()
            .len(),
        128
    );
    repo.advance_control_bootstrap(through).unwrap();
    repo.complete_control(control.id).unwrap();
    let late = event(&peer, 259, vec![], 259, EventKind::Delete);
    repo.append(&late).unwrap();
    drop(repo);
    let repo = EventRepository::from_profile(profile.clone(), domain).unwrap();
    repo.initialize_receiving(author, &account.public())
        .unwrap();
    assert_eq!(
        repo.bootstrap_control_position().unwrap(),
        (through, through)
    );
    assert_eq!(
        repo.pending_control_ids(control.conversation_id, 1, 4096)
            .unwrap(),
        vec![late.id]
    );
    assert_eq!(repo.body_read_counts(), (0, 0));
}

#[test]
fn runtime_metadata_oversized_receive_cannot_starve_later_valid_event() {
    let dir = tempfile::tempdir().unwrap();
    let (_profile, repo, local, account) = receive_profile(&dir);
    let peer = DeviceIdentity::generate();
    let oversized = Event::new(
        &peer,
        ConversationId::new([1; 32]),
        1,
        vec![],
        1,
        1,
        EventKind::Message,
        vec![1; 262_145],
    );
    let later = event(&peer, 2, vec![], 2, EventKind::Message);
    repo.append(&oversized).unwrap();
    repo.append(&later).unwrap();
    let mut parents = Vec::new();
    for n in 0..1025 {
        let parent = event(&local, n + 1, vec![], n, EventKind::Message);
        repo.append(&parent).unwrap();
        parents.push(parent.id);
    }
    let wide = event(&peer, 3, parents, 1027, EventKind::Message);
    repo.append(&wide).unwrap();
    repo.initialize_receiving(
        Author::from_ed25519(local.public().ed25519_pub),
        &account.public(),
    )
    .unwrap();
    assert_eq!(
        repo.pending_receive_ids(later.conversation_id, 3, 4096)
            .unwrap(),
        vec![later.id]
    );
    let retry = repo
        .pending_receive_ids(later.conversation_id, 3, 8 * 1024 * 1024)
        .unwrap();
    assert!(
        retry.contains(&oversized.id),
        "a byte-budget defer must preserve later eligibility"
    );
    assert!(
        retry.contains(&wide.id),
        "valid events with 1025 parents remain eligible"
    );
    assert!(matches!(
        repo.pending_receive_ids(later.conversation_id, 1, 1),
        Err(LogError::PageBudgetTooSmall { .. })
    ));
    assert_eq!(
        repo.pending_receive_ids(later.conversation_id, 3, 8 * 1024 * 1024)
            .unwrap()
            .len(),
        3
    );
    assert_eq!(repo.body_read_counts(), (0, 0));
}

#[test]
fn unresolved_complete_receive_pages_preserve_tickets_but_partial_pages_rotate() {
    for controls in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let (profile, repo, local, account) = receive_profile(&dir);
        let peer = DeviceIdentity::generate();
        let kind = if controls {
            EventKind::React
        } else {
            EventKind::Message
        };
        let mut items = Vec::new();
        for n in 0..3 {
            let item = Event::new(
                &peer,
                ConversationId::new([1; 32]),
                n + 1,
                vec![],
                n + 1,
                1,
                kind,
                vec![1; if n == 0 { 262_145 } else { 64 }],
            );
            repo.append(&item).unwrap();
            items.push(item);
        }
        let conv = items[0].conversation_id;
        repo.initialize_receiving(
            Author::from_ed25519(local.public().ed25519_pub),
            &account.public(),
        )
        .unwrap();
        let select = |limit, bytes| {
            if controls {
                repo.pending_control_ids(conv, limit, bytes)
            } else {
                repo.pending_receive_ids(conv, limit, bytes)
            }
        };
        let database = profile.database();
        let before = database.read(|c| Ok(c.total_changes())).unwrap();
        let commits = database.successful_write_commits();
        let reads = repo.body_read_counts();
        for limit in [3, 128].into_iter().cycle().take(8) {
            assert_eq!(
                select(limit, 4096).unwrap(),
                vec![items[1].id, items[2].id],
                "oversized first row cannot exclude later affordable rows in a complete page"
            );
            assert_eq!(
                select(limit, 8 * 1024 * 1024).unwrap(),
                items.iter().map(|item| item.id).collect::<Vec<_>>(),
                "deferred oversized rows remain eligible with a sufficient budget"
            );
        }
        assert_eq!(
            database.read(|c| Ok(c.total_changes())).unwrap(),
            before,
            "rotating every unresolved row preserves relative order and must not mutate durable tickets"
        );
        assert_eq!(database.successful_write_commits(), commits);
        assert_eq!(repo.body_read_counts(), reads);
        assert!(matches!(
            select(1, 1),
            Err(LogError::PageBudgetTooSmall { .. })
        ));
        assert_eq!(
            select(1, 4096).unwrap(),
            vec![items[1].id],
            "an oversized partial turn must still rotate before the next attempt"
        );
        assert_eq!(select(1, 4096).unwrap(), vec![items[2].id]);
        assert_eq!(select(1, 8 * 1024 * 1024).unwrap(), vec![items[0].id]);
        assert_eq!(repo.body_read_counts(), reads);
    }
}

fn downgrade_event_schema_fixture(db: &EncryptedDatabase) {
    db.transaction(|c| {
        let sql: String = c.query_row(
            "SELECT sql FROM sqlite_master WHERE name='retained_events'",
            [],
            |r| r.get(0),
        )?;
        assert!(sql.contains("kind BETWEEN 0 AND 19"));
        c.execute_batch("PRAGMA writable_schema=ON")?;
        c.execute(
            "UPDATE sqlite_master SET sql=?1 WHERE name='retained_events'",
            [sql.replace("kind BETWEEN 0 AND 19", "kind BETWEEN 0 AND 18")],
        )?;
        c.execute("UPDATE event_repository_schema SET version=1", [])?;
        let version: i64 = c.pragma_query_value(None, "schema_version", |r| r.get(0))?;
        c.pragma_update(None, "schema_version", version + 1)?;
        c.execute_batch("PRAGMA writable_schema=RESET")?;
        c.flush_prepared_statement_cache();
        Ok(())
    })
    .unwrap();
}

#[test]
fn indexed_event_v5_upgrade_preserves_payload_pages_and_foreign_keys() {
    let dir = tempfile::tempdir().unwrap();
    let db = database(&dir);
    let domain = EventDomainId([1; 16]);
    let repo = EventRepository::new(db.clone(), domain).unwrap();
    let author = DeviceIdentity::generate();
    let parent = event(&author, 1, vec![], 1, EventKind::Message);
    let child = event(&author, 2, vec![parent.id], 2, EventKind::Message);
    repo.append(&parent).unwrap();
    repo.append(&child).unwrap();
    downgrade_event_schema_fixture(&db);
    let root: i64 = db
        .read(|c| {
            Ok(c.query_row(
                "SELECT rootpage FROM sqlite_master WHERE name='retained_events'",
                [],
                |r| r.get(0),
            )?)
        })
        .unwrap();
    drop(repo);
    EventRepository::validate_existing_domain(&db, domain).unwrap();
    let reopened = EventRepository::new(db.clone(), domain).unwrap();
    assert_eq!(reopened.body_read_counts(), (0, 0));
    let after: i64 = db
        .read(|c| {
            Ok(c.query_row(
                "SELECT rootpage FROM sqlite_master WHERE name='retained_events'",
                [],
                |r| r.get(0),
            )?)
        })
        .unwrap();
    assert_eq!(
        root, after,
        "schema-only upgrade must preserve the retained payload b-tree"
    );
    assert_eq!(reopened.get(&child.id).unwrap(), Some(child.clone()));
    let old_view = crate::eventlog::sync::network::NetworkSyncStore::open_view(
        &reopened,
        &child.conversation_id,
    )
    .unwrap();
    let metadata = event(&author, 3, vec![child.id], 3, EventKind::ChannelMetadata);
    reopened.append(&metadata).unwrap();
    assert!(matches!(
        crate::eventlog::sync::network::NetworkSyncStore::validate_view(&reopened, &old_view),
        Err(LogError::StaleCursor)
    ));
    assert!(
        reopened
            .has_kind(&metadata.conversation_id, EventKind::ChannelMetadata)
            .unwrap()
    );
    let view = crate::eventlog::sync::network::NetworkSyncStore::open_view(
        &reopened,
        &metadata.conversation_id,
    )
    .unwrap();
    assert!(
        crate::eventlog::sync::network::NetworkSyncStore::metadata(&reopened, &view)
            .unwrap()
            .channel_v5
    );
    db.read(|c| {
        assert!(
            c.prepare("PRAGMA foreign_key_check")?
                .query([])?
                .next()?
                .is_none()
        );
        Ok(())
    })
    .unwrap();
}

#[test]
fn indexed_event_v5_upgrade_failure_rolls_back_and_retries() {
    for cut in [
        "event-schema-v2-before-commit",
        "event-schema-v2-after-cookie",
    ] {
        let dir = tempfile::tempdir().unwrap();
        let db = database(&dir);
        let domain = EventDomainId([1; 16]);
        let repo = EventRepository::new(db.clone(), domain).unwrap();
        let source = event(
            &DeviceIdentity::generate(),
            1,
            vec![],
            1,
            EventKind::Message,
        );
        repo.append(&source).unwrap();
        downgrade_event_schema_fixture(&db);
        drop(repo);
        crate::storage::profile::publication::tests::CUT.with(|p| p.replace(Some(cut)));
        assert!(EventRepository::validate_existing_domain(&db, domain).is_err());
        db.read(|c| {
            let version: i64 =
                c.query_row("SELECT version FROM event_repository_schema", [], |r| {
                    r.get(0)
                })?;
            assert_eq!(version, 1);
            let writable: i64 = c.pragma_query_value(None, "writable_schema", |r| r.get(0))?;
            assert_eq!(writable, 0);
            let sql: String = c.query_row(
                "SELECT sql FROM sqlite_master WHERE name='retained_events'",
                [],
                |r| r.get(0),
            )?;
            assert!(sql.contains("kind BETWEEN 0 AND 18"));
            Ok(())
        })
        .unwrap();
        EventRepository::validate_existing_domain(&db, domain).unwrap();
        let reopened = EventRepository::new(db, domain).unwrap();
        assert_eq!(reopened.get(&source.id).unwrap(), Some(source.clone()));
        drop(reopened);
        let reopened = EventRepository::new(database(&dir), domain).unwrap();
        assert_eq!(reopened.get(&source.id).unwrap(), Some(source));
    }
}

#[test]
fn indexed_event_v5_upgrade_rejects_weakened_legacy_schema() {
    let dir = tempfile::tempdir().unwrap();
    let db = database(&dir);
    let domain = EventDomainId([1; 16]);
    let repo = EventRepository::new(db.clone(), domain).unwrap();
    downgrade_event_schema_fixture(&db);
    drop(repo);
    db.transaction(|c| {
        c.execute_batch("DROP INDEX retained_events_kind_author; CREATE INDEX retained_events_kind_author ON retained_events(domain,conversation,kind)")?;Ok(())
    }).unwrap();
    assert!(matches!(
        EventRepository::validate_existing_domain(&db, domain),
        Err(LogError::IncompatibleEventSchema)
    ));
    let version: i64 = db
        .read(|c| {
            Ok(
                c.query_row("SELECT version FROM event_repository_schema", [], |r| {
                    r.get(0)
                })?,
            )
        })
        .unwrap();
    assert_eq!(version, 1);
}

#[test]
fn indexed_custody_retry_cursor_wraps_once_without_reading_bodies() {
    let dir = tempfile::tempdir().unwrap();
    let db = database(&dir);
    let repository = EventRepository::new(db, EventDomainId([1; 16])).unwrap();
    let author = DeviceIdentity::generate();
    let first = event(&author, 1, vec![], 1, EventKind::Message);
    let last = event(&author, 2, vec![], u64::MAX, EventKind::Message);
    let other = event(
        &DeviceIdentity::generate(),
        1,
        vec![],
        2,
        EventKind::Message,
    );
    let profile = event(&author, 3, vec![], 3, EventKind::Profile);
    let file = event(&author, 4, vec![], 4, EventKind::FileManifest);
    let mut reference = crate::eventlog::EventLog::default();
    for row in [&first, &last, &other, &profile, &file] {
        repository.append(row).unwrap();
        reference.append(row.clone()).unwrap();
    }
    for cursor in [
        None,
        Some((0, EventId::new([0; 32]))),
        Some((first.lamport, first.id)),
        Some((last.lamport, last.id)),
        Some((u64::MAX, EventId::new([255; 32]))),
    ] {
        for limit in [0, 1, 2, 8] {
            assert_eq!(
                repository
                    .message_keys_after(first.conversation_id, first.author, cursor, limit)
                    .unwrap(),
                reference.message_keys_after(first.conversation_id, first.author, cursor, limit)
            );
        }
    }
    assert_eq!(repository.body_read_counts(), (0, 0));
    assert_eq!(
        repository
            .message_keys_after(
                first.conversation_id,
                first.author,
                Some((last.lamport, last.id)),
                2
            )
            .unwrap(),
        vec![(first.lamport, first.id), (file.lamport, file.id)],
        "file records share the same bounded fair cursor without including controls or other authors"
    );
    assert_eq!(
        repository
            .message_keys_after(
                first.conversation_id,
                first.author,
                Some((last.lamport, last.id)),
                1
            )
            .unwrap(),
        vec![(first.lamport, first.id)],
        "a failed final custody attempt must not permanently starve retry"
    );
}

#[test]
fn runtime_metadata_receive_account_migration_preserves_exact_evidence_and_warm_cursor() {
    let dir = tempfile::tempdir().unwrap();
    let (profile, repository, local, account) = receive_profile(&dir);
    let peer = DeviceIdentity::generate();
    let author = Author::from_ed25519(local.public().ed25519_pub);
    let message = event(&peer, 1, vec![], 1, EventKind::Message);
    let control = event(&peer, 2, vec![], 2, EventKind::Delete);
    repository.append(&message).unwrap();
    repository.append(&control).unwrap();
    profile
        .database()
        .transaction(|c| {
            c.execute_batch(super::receiving::LEGACY_RECEIVE_SCHEMA)?;
            c.execute(
                "INSERT INTO participant_receive_scan VALUES(?1,?2,1,3,1,1,1)",
                params![
                    repository.domain.0.as_slice(),
                    author.ed25519_pub().as_slice()
                ],
            )?;
            c.execute(
                "INSERT INTO participant_receive_pending VALUES(?1,?2,?3,1,0)",
                params![
                    repository.domain.0.as_slice(),
                    message.id.as_bytes().as_slice(),
                    message.conversation_id.as_bytes().as_slice()
                ],
            )?;
            c.execute(
                "INSERT INTO participant_control_processed VALUES(?1,?2)",
                params![
                    repository.domain.0.as_slice(),
                    control.id.as_bytes().as_slice()
                ],
            )?;
            Ok(())
        })
        .unwrap();
    repository
        .initialize_receiving(author, &account.public())
        .unwrap();
    assert_eq!(
        repository
            .pending_receive_ids(message.conversation_id, 1, 4096)
            .unwrap(),
        vec![message.id]
    );
    assert!(
        repository
            .pending_control_ids(control.conversation_id, 1, 4096)
            .unwrap()
            .is_empty()
    );
    let through = repository.bootstrap_control_position().unwrap().1;
    repository.advance_control_bootstrap(through).unwrap();
    drop(repository);
    let repository =
        EventRepository::from_profile(profile.clone(), EventDomainId(*b"MeshPartEventsV1"))
            .unwrap();
    // A warm constructor must not rediscover already scanned metadata, even if
    // all INSERT attempts would have been harmless duplicates.
    profile.database().transaction(|c| { c.execute_batch("CREATE TEMP TRIGGER no_warm_receive_scan BEFORE INSERT ON participant_receive_pending BEGIN SELECT RAISE(ABORT,'warm metadata replay'); END;")?;Ok(()) }).unwrap();
    repository
        .initialize_receiving(author, &account.public())
        .unwrap();
    assert_eq!(
        repository.bootstrap_control_position().unwrap(),
        (through, through)
    );
    assert_eq!(
        repository
            .pending_receive_ids(message.conversation_id, 1, 4096)
            .unwrap(),
        vec![message.id]
    );
    assert_eq!(repository.body_read_counts(), (0, 0));
}

#[test]
fn runtime_metadata_receive_control_bootstrap_qualifies_account_before_page() {
    use crate::storage::profile::participant::{finish_adoption, prepare_adoption};
    let dir = tempfile::tempdir().unwrap();
    let (profile, repository, local, account) = receive_profile(&dir);
    let peer = DeviceIdentity::generate();
    let author = Author::from_ed25519(local.public().ed25519_pub);
    for sequence in 1..=129 {
        repository
            .append(&event(&peer, sequence, vec![], sequence, EventKind::React))
            .unwrap();
    }
    repository
        .initialize_receiving(author, &account.public())
        .unwrap();
    let original_position = repository.bootstrap_control_position().unwrap();
    assert_eq!(
        repository
            .bootstrap_control_headers(original_position.0, original_position.1)
            .unwrap()
            .len(),
        128
    );
    let next = crate::identity::account::Account::generate().public();
    prepare_adoption(profile.database(), &account.public(), &next).unwrap();
    finish_adoption(profile.database(), &next).unwrap();
    let next_control = event(&peer, 130, vec![], 130, EventKind::Delete);
    repository.append(&next_control).unwrap();
    let current = EventRepository::from_profile(profile.clone(), repository.domain).unwrap();
    current.initialize_receiving(author, &next).unwrap();
    let (after, through) = current.bootstrap_control_position().unwrap();
    let page = current.bootstrap_control_headers(after, through).unwrap();
    assert_eq!(
        page.len(),
        1,
        "other accounts' controls must not occupy the bounded bootstrap page"
    );
    assert_eq!(page[0].header.id, next_control.id);
    assert!(matches!(
        repository.bootstrap_control_position(),
        Err(LogError::StaleCursor)
    ));
    prepare_adoption(profile.database(), &next, &account.public()).unwrap();
    finish_adoption(profile.database(), &account.public()).unwrap();
    let returned = EventRepository::from_profile(profile.clone(), repository.domain).unwrap();
    returned
        .initialize_receiving(author, &account.public())
        .unwrap();
    assert_eq!(
        returned.bootstrap_control_position().unwrap(),
        original_position
    );
    let first = returned
        .bootstrap_control_headers(original_position.0, original_position.1)
        .unwrap();
    let last = returned
        .bootstrap_control_headers(first.last().unwrap().ordinal, original_position.1)
        .unwrap();
    assert_eq!(first.len(), 128);
    assert_eq!(last.len(), 1);
    assert_ne!(last[0].header.id, next_control.id);
    assert_eq!(returned.body_read_counts(), (0, 0));
}

#[test]
fn profile_publication_lookup_distinguishes_absent_and_incompatible_schema() {
    let dir = tempfile::tempdir().unwrap();
    let db = database(&dir);
    let repo = EventRepository::new(db.clone(), EventDomainId([1; 16])).unwrap();
    assert!(repo.profile_publication_id(&[7; 32]).unwrap().is_none());
    db.transaction(|c| {
        c.execute_batch("CREATE VIEW profile_publication_hints AS SELECT 1 AS sequence")?;
        Ok(())
    })
    .unwrap();
    assert!(repo.profile_publication_id(&[7; 32]).is_err());
    db.transaction(|c| {
        c.execute_batch("DROP VIEW profile_publication_hints; CREATE TABLE profile_publication_hints(sequence INTEGER)")?;
        Ok(())
    }).unwrap();
    assert!(repo.profile_publication_id(&[7; 32]).is_err());
}

#[test]
fn profile_publication_preserves_only_settled_offers_under_exact_writes() {
    let dir = tempfile::tempdir().unwrap();
    let db = database(&dir);
    let repo = EventRepository::new(db.clone(), EventDomainId([1; 16])).unwrap();
    let identity = DeviceIdentity::generate();
    let stamp = || db.work_hint_stamp().unwrap().unwrap();
    let publish = |seq: u64| {
        let next = event(&identity, seq, vec![], seq, EventKind::Profile);
        repo.append_profile_publication(&next, &[1; 32]).unwrap();
        assert_eq!(
            repo.profile_publication_id(&[1; 32]).unwrap(),
            Some(next.id)
        );
    };
    let cold = stamp();
    publish(1);
    let initial = stamp();
    assert!(
        !cold.settled_offers_unchanged_since(&initial),
        "schema creation"
    );
    let changes = db.subscribe_source_changes();
    publish(2);
    publish(3);
    let warm = stamp();
    assert!(changes.has_changed().unwrap());
    assert!(!initial.unchanged_since(&warm));
    assert!(initial.settled_offers_unchanged_since(&warm));

    // No observation separates this ordinary source append and the publication.
    let ordinary = event(&identity, 4, vec![], 4, EventKind::Message);
    assert!(
        repo.append_profile_publication(&ordinary, &[1; 32])
            .is_err()
    );
    repo.append(&ordinary).unwrap();
    publish(5);
    assert!(!warm.settled_offers_unchanged_since(&stamp()));

    db.transaction(|c| {
        c.execute_batch(
            "CREATE TABLE side_effect(value INTEGER);
            CREATE TEMP TRIGGER profile_side_effect AFTER INSERT ON retained_events
            BEGIN INSERT INTO side_effect VALUES (1); END;",
        )?;
        Ok(())
    })
    .unwrap();
    let before = stamp();
    publish(6);
    assert_eq!(
        db.read(|c| Ok(
            c.query_row("SELECT count(*) FROM side_effect", [], |row| row
                .get::<_, i64>(0))?
        ))
        .unwrap(),
        1
    );
    assert!(
        !before.settled_offers_unchanged_since(&stamp()),
        "trigger effect"
    );
    db.transaction(|c| {
        c.execute_batch("DROP TRIGGER profile_side_effect")?;
        Ok(())
    })
    .unwrap();
    let recovered = stamp();
    publish(7);
    assert!(recovered.settled_offers_unchanged_since(&stamp()));
    drop(repo);
    drop(db);
    let reopened = database(&dir).work_hint_stamp().unwrap().unwrap();
    assert!(!recovered.settled_offers_unchanged_since(&reopened));
}

#[test]
fn profile_publication_provenance_rolls_back_with_failed_hint_and_bounds_eviction() {
    let dir = tempfile::tempdir().unwrap();
    let db = database(&dir);
    let repo = EventRepository::new(db.clone(), EventDomainId([1; 16])).unwrap();
    let identity = DeviceIdentity::generate();
    let first = event(&identity, 1, vec![], 1, EventKind::Profile);
    repo.append_profile_publication(&first, &[9; 32]).unwrap();
    let next = event(&identity, 2, vec![], 2, EventKind::Profile);
    let source = repo.source_revision().unwrap();
    db.transaction(|c| {
        c.execute_batch("CREATE TEMP TRIGGER fail_profile_publication_hint BEFORE INSERT ON profile_publication_hints BEGIN SELECT RAISE(ABORT,'injected publication hint failure'); END;")?; Ok(())
    }).unwrap();
    assert!(repo.append_profile_publication(&next, &[8; 32]).is_err());
    assert!(!repo.has(&next.id).unwrap());
    assert_eq!(repo.source_revision().unwrap(), source);
    assert!(repo.profile_publication_id(&[8; 32]).unwrap().is_none());
    db.transaction(|c| {
        c.execute_batch("DROP TRIGGER fail_profile_publication_hint;")?;
        for value in 0u64..1023 {
            let mut key = [255u8; 32]; key[..8].copy_from_slice(&value.to_be_bytes());
            c.execute("INSERT INTO profile_publication_hints(domain,publication,event_id) VALUES(?1,?2,?3)", params![[1u8;16].as_slice(), key.as_slice(), first.id.as_bytes().as_slice()])?;
        }
        Ok(())
    }).unwrap();
    repo.append_profile_publication(&next, &[8; 32]).unwrap();
    assert_eq!(
        repo.profile_publication_id(&[8; 32]).unwrap(),
        Some(next.id)
    );
    assert!(repo.profile_publication_id(&[9; 32]).unwrap().is_none());
    assert!(
        repo.has(&first.id).unwrap(),
        "optional reference eviction never deletes canonical history"
    );
    assert_eq!(
        db.read(|c| Ok(c.query_row(
            "SELECT count(*) FROM profile_publication_hints",
            [],
            |r| r.get::<_, i64>(0)
        )?))
        .unwrap(),
        1024
    );
}

#[test]
fn authenticated_receipt_retirement_marker_preserves_ordinary_receive_work_and_owner() {
    use crate::storage::profile::participant::{finish_adoption, prepare_adoption};
    let dir = tempfile::tempdir().unwrap();
    let (profile, repo, local, account) = receive_profile(&dir);
    repo.initialize_receiving(
        Author::from_ed25519(local.public().ed25519_pub),
        &account.public(),
    )
    .unwrap();
    let peer = DeviceIdentity::generate();
    let receipt = event(&peer, 1, vec![], 1, EventKind::Message);
    let ordinary = event(&peer, 2, vec![], 2, EventKind::Message);
    repo.append(&receipt).unwrap();
    repo.append(&ordinary).unwrap();
    // A host-completed receipt may precede bounded discovery. The exact marker
    // must survive delayed discovery without creating transcript evidence.
    repo.complete_control(receipt.id).unwrap();
    assert_eq!(
        repo.pending_receive_ids(receipt.conversation_id, 128, 8 * 1024 * 1024)
            .unwrap(),
        vec![ordinary.id]
    );
    let evidence: i64 = profile
        .database()
        .read(|c| {
            Ok(c.query_row(
                "SELECT count(*) FROM transcript_received_evidence WHERE id=?1",
                [receipt.id.as_bytes().as_slice()],
                |r| r.get(0),
            )?)
        })
        .unwrap();
    assert_eq!(
        evidence, 0,
        "receipt processing cannot fabricate a received chat row"
    );
    let later = event(&peer, 3, vec![], 3, EventKind::Message);
    repo.append(&later).unwrap();
    assert!(
        repo.pending_receive_ids(later.conversation_id, 128, 8 * 1024 * 1024)
            .unwrap()
            .contains(&later.id)
    );
    repo.complete_control(later.id).unwrap();
    assert_eq!(
        repo.pending_receive_ids(later.conversation_id, 128, 8 * 1024 * 1024)
            .unwrap(),
        vec![ordinary.id]
    );
    let absent = EventId::new([93; 32]);
    assert!(repo.complete_control(absent).is_err());
    let fk = profile.database().transaction(|c| {
        c.execute(
            "INSERT INTO participant_control_processed VALUES(?1,?2)",
            rusqlite::params![repo.domain.0.as_slice(), absent.as_bytes().as_slice()],
        )?;
        Ok(())
    });
    assert!(
        fk.is_err(),
        "completed scheduling evidence must remain foreign-key bound to retained events"
    );
    let next = crate::identity::account::Account::generate().public();
    prepare_adoption(profile.database(), &account.public(), &next).unwrap();
    finish_adoption(profile.database(), &next).unwrap();
    assert!(
        matches!(
            repo.complete_control(ordinary.id),
            Err(LogError::StaleCursor)
        ),
        "stale participant owner cannot complete another account's pending work"
    );
}

// Test-only observation of actual SQLite statement preparation. Callbacks are
// installed outside selection-work writes and share the same guarded lifetime.
struct RepositoryReadCompiles<'a> {
    database: &'a EncryptedDatabase,
    count: Option<Box<std::sync::atomic::AtomicUsize>>,
}
type ReadCompileObserver = unsafe extern "C" fn(
    *mut std::ffi::c_void,
    std::ffi::c_int,
    *const std::ffi::c_char,
    *const std::ffi::c_char,
    *const std::ffi::c_char,
    *const std::ffi::c_char,
) -> std::ffi::c_int;
impl<'a> RepositoryReadCompiles<'a> {
    fn install(database: &'a EncryptedDatabase) -> Self {
        Self::install_with(database, export_membership_compile)
    }
    fn install_with(database: &'a EncryptedDatabase, callback: ReadCompileObserver) -> Self {
        let count = Box::new(std::sync::atomic::AtomicUsize::new(0));
        database
            .read(|c| {
                // SAFETY: the database guard owns the live handle. The boxed
                // callback context remains stable until Drop unregisters it.
                let rc = unsafe {
                    rusqlite::ffi::sqlite3_set_authorizer(
                        c.handle(),
                        Some(callback),
                        (&*count as *const std::sync::atomic::AtomicUsize)
                            .cast_mut()
                            .cast(),
                    )
                };
                assert_eq!(rc, rusqlite::ffi::SQLITE_OK);
                Ok(())
            })
            .unwrap();
        Self {
            database,
            count: Some(count),
        }
    }
    fn reset(&self) {
        self.count
            .as_ref()
            .unwrap()
            .store(0, std::sync::atomic::Ordering::Relaxed);
    }
    fn count(&self) -> usize {
        self.count
            .as_ref()
            .unwrap()
            .load(std::sync::atomic::Ordering::Relaxed)
    }
}
impl Drop for RepositoryReadCompiles<'_> {
    fn drop(&mut self) {
        let result = self.database.read(|c| {
            // SAFETY: remove the callback under its connection guard before
            // releasing the boxed userdata, including assertion unwinding.
            let rc = unsafe {
                rusqlite::ffi::sqlite3_set_authorizer(c.handle(), None, std::ptr::null_mut())
            };
            assert_eq!(rc, rusqlite::ffi::SQLITE_OK);
            Ok(())
        });
        if result.is_err() {
            Box::leak(self.count.take().unwrap());
        }
    }
}
unsafe extern "C" fn export_membership_compile(
    userdata: *mut std::ffi::c_void,
    action: std::ffi::c_int,
    table: *const std::ffi::c_char,
    column: *const std::ffi::c_char,
    _database: *const std::ffi::c_char,
    _view: *const std::ffi::c_char,
) -> std::ffi::c_int {
    if action == rusqlite::ffi::SQLITE_READ && !table.is_null() && !column.is_null() {
        // SAFETY: SQLite provides live C strings and install retains this exact
        // stable atomic for the entire registered callback lifetime.
        let (table, column, count) = unsafe {
            (
                std::ffi::CStr::from_ptr(table).to_bytes(),
                std::ffi::CStr::from_ptr(column).to_bytes(),
                &*userdata.cast::<std::sync::atomic::AtomicUsize>(),
            )
        };
        if table == b"participant_sync_rows" && column == b"outgoing" {
            count.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
    }
    rusqlite::ffi::SQLITE_OK
}

#[test]
fn peer_known_export_ids_skip_sql_membership_and_preserve_unknown_authority() {
    use super::selection::SelectionRow;
    use crate::eventlog::sync::network::{ExportPageBudget, NetworkSyncStore, PreparationBudget};
    use std::collections::HashSet;
    let directory = tempfile::tempdir().unwrap();
    let db = database(&directory);
    let repository = EventRepository::new(db.clone(), EventDomainId([1; 16])).unwrap();
    repository.initialize_selections().unwrap();
    let signer = DeviceIdentity::generate();
    let events: Vec<_> = (1..=64)
        .map(|sequence| event(&signer, sequence, vec![], sequence, EventKind::Message))
        .collect();
    for event in &events {
        repository.append(event).unwrap();
    }
    let conversation = events[0].conversation_id;
    let view = NetworkSyncStore::open_view(&repository, &conversation).unwrap();
    let selection = repository.begin_selection(&view, 2, 128).unwrap().unwrap();
    let rows: Vec<_> = events
        .iter()
        .enumerate()
        .map(|(rank, event)| SelectionRow {
            header: repository.header(&event.id).unwrap().unwrap(),
            rank: rank as i64,
            candidate: rank != 63,
            selected: rank != 63,
            own: true,
            receipt: false,
        })
        .collect();
    repository
        .save_selection_batch(&selection, &view, &rows, b"export-membership-regression")
        .unwrap();
    let preparation = PreparationBudget::default();
    while !repository
        .reset_selected_export_step(&selection, &view, preparation)
        .unwrap()
        .ready
    {}
    while !repository
        .selected_export_step(&selection, &view, false, false, preparation)
        .unwrap()
        .ready
    {}
    let budget = ExportPageBudget {
        examined: 16,
        events: 16,
        encoded_bytes: 1024 * 1024,
        allocated_bytes: 4 * 1024 * 1024,
    };
    let all: HashSet<_> = events.iter().map(|event| event.id).collect();
    let observer = RepositoryReadCompiles::install(&db);
    let before = repository.body_read_counts();
    let mut after = None;
    let mut examined = 0;
    loop {
        let page = repository
            .selected_export_page(&selection, &view, &all, after.as_ref(), budget)
            .unwrap();
        assert!(page.events.is_empty());
        examined += page.examined;
        after = page.next;
        if after.is_none() {
            break;
        }
    }
    assert_eq!(
        examined, 64,
        "skipped peer-known IDs must retain bounded cursor accounting"
    );
    assert_eq!(
        repository.body_read_counts(),
        before,
        "peer-known IDs cannot hydrate payloads"
    );
    assert_eq!(
        observer.count(),
        0,
        "peer-known raw IDs must not prepare any outgoing-membership SQL"
    );
    observer.reset();
    let mut partial = all.clone();
    partial.remove(&events[0].id);
    partial.remove(&events[63].id);
    let before = repository.body_read_counts();
    let mut after = None;
    let mut exported = Vec::new();
    loop {
        let page = repository
            .selected_export_page(&selection, &view, &partial, after.as_ref(), budget)
            .unwrap();
        exported.extend(page.events);
        after = page.next;
        if after.is_none() {
            break;
        }
    }
    assert_eq!(
        exported,
        vec![events[0].clone()],
        "unknown allowed event must export; unknown denied row must remain withheld"
    );
    assert_eq!(
        repository.body_read_counts().0 - before.0,
        1,
        "only the unknown allowed payload may be hydrated"
    );
    assert!(
        observer.count() > 0,
        "unknown IDs must still execute fresh SQL selection authorization"
    );
    eprintln!(
        "known_export_sql known_membership_preparations=0 known_body_reads=0 examined={examined} unknown_membership_preparations={} unknown_body_reads={}",
        observer.count(),
        repository.body_read_counts().0 - before.0
    );
    let invalid = ExportPageBudget {
        examined: 0,
        ..budget
    };
    assert!(matches!(
        repository.selected_export_page(&selection, &view, &all, None, invalid),
        Err(LogError::InvalidPageBudget)
    ));
    drop(observer);
    let foreign = EventRepository::new(db.clone(), repository.domain).unwrap();
    assert!(
        matches!(
            foreign.selected_export_page(&selection, &view, &all, None, budget),
            Err(LogError::StaleCursor)
        ),
        "even all-known input must reject a foreign selection owner"
    );
    repository.drop_conversation(&conversation).unwrap();
    assert!(
        matches!(
            repository.selected_export_page(&selection, &view, &all, None, budget),
            Err(LogError::StaleCursor)
        ),
        "even all-known input must reject a destructively stale source view"
    );
}

unsafe extern "C" fn scalar_revision_compile(
    userdata: *mut std::ffi::c_void,
    action: std::ffi::c_int,
    table: *const std::ffi::c_char,
    _column: *const std::ffi::c_char,
    _database: *const std::ffi::c_char,
    _view: *const std::ffi::c_char,
) -> std::ffi::c_int {
    if action == rusqlite::ffi::SQLITE_READ && !table.is_null() {
        // SAFETY: SQLite supplies a live C string. The shared observer guard
        // retains this stable boxed atomic until unregistering the callback.
        let (table, count) = unsafe {
            (
                std::ffi::CStr::from_ptr(table).to_bytes(),
                &*userdata.cast::<std::sync::atomic::AtomicUsize>(),
            )
        };
        if matches!(
            table,
            b"event_domains"
                | b"participant_kind_scan"
                | b"participant_policy_revisions"
                | b"participant_destructive_revisions"
                | b"participant_semantic_compaction_revisions"
        ) {
            count.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
    }
    rusqlite::ffi::SQLITE_OK
}

#[test]
fn hot_scalar_revision_statements_reuse_compilation_and_keep_values_fresh() {
    let directory = tempfile::tempdir().unwrap();
    let db = database(&directory);
    let repository = EventRepository::new(db.clone(), EventDomainId([1; 16])).unwrap();
    repository.initialize_selections().unwrap();
    let signer = DeviceIdentity::generate();
    let first = event(&signer, 1, vec![], 1, EventKind::Message);
    repository.append(&first).unwrap();
    let observer = RepositoryReadCompiles::install_with(&db, scalar_revision_compile);
    let read = || {
        (
            repository.source_revision().unwrap(),
            repository.raw_policy_revisions().unwrap().unwrap(),
            repository.receive_repair_revision().unwrap(),
        )
    };
    let bodies = repository.body_read_counts();
    let baseline = read();
    let compiled = observer.count();
    assert!(compiled > 0, "observe real first-pass SQL preparation");
    for _ in 0..100 {
        assert_eq!(read(), baseline);
    }
    eprintln!(
        "scalar_revision_sql first_pass_read_preparations={compiled} after_100_repeat_preparations={}",
        observer.count()
    );
    assert_eq!(
        observer.count(),
        compiled,
        "same four scalar queries must reuse their compiled statements"
    );
    assert_eq!(repository.body_read_counts(), bodies);
    // Only normal profile transactions occur under this test observer. The
    // production selection-work authorizer is never replaced during its work.
    let second = event(&signer, 2, vec![first.id], 2, EventKind::Message);
    repository.append(&second).unwrap();
    let appended = read();
    assert!(appended.0 > baseline.0);
    assert!(appended.1[EventKind::Message as usize] > baseline.1[EventKind::Message as usize]);
    assert_eq!(appended.2, baseline.2);
    let control = event(&signer, 3, vec![second.id], 3, EventKind::Delete);
    repository.append(&control).unwrap();
    let controlled = read();
    assert!(controlled.0 > appended.0);
    assert!(controlled.1[EventKind::Delete as usize] > appended.1[EventKind::Delete as usize]);
    repository
        .drop_conversation(&first.conversation_id)
        .unwrap();
    let destroyed = read();
    assert!(destroyed.0 > controlled.0);
    assert!(
        destroyed.2 > controlled.2,
        "real destructive publication must remain visible through the cached VM"
    );
    db.transaction(|c| {
        c.execute("INSERT INTO participant_semantic_compaction_revisions(domain,counter) VALUES(?1,?2) ON CONFLICT(domain) DO UPDATE SET counter=excluded.counter",params![repository.domain.0.as_slice(),destroyed.2+1])?;
        Ok(())
    }).unwrap();
    assert!(
        repository.receive_repair_revision().is_err(),
        "fresh corrupt compaction classification cannot reuse an old result"
    );
    drop(observer);
}
