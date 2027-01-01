use super::*;

use crate::identity::{account::Account, device::DeviceIdentity};
use crate::node::{
    received_log::{ReceivedEntry, ReceivedLog},
    received_store::ReceivedStore,
    sent_store::SentStore,
    sentlog::{SentEntry, SentLog},
};
use crate::storage::{
    profile::{ProfileStorageLease, context::ProfileStorage},
    record_log::EncryptedRecordLog,
};
use std::sync::Arc;

fn conv(n: u8) -> ConversationId {
    ConversationId::new([n; 32])
}
fn profile(root: &Path, identity: &DeviceIdentity, account: &Account) -> Arc<ProfileStorage> {
    let profile = ProfileStorage::open_participant(
        ProfileStorageLease::acquire(root).unwrap(),
        &identity.public(),
        &account.public(),
        &root.join("messages.log"),
        &root.join("sent.log"),
        "pw",
    )
    .unwrap();
    profile.complete_participant("pw", None).unwrap();
    profile
}
fn sent(seq: u64) -> SentEntry {
    SentEntry {
        conversation: conv(1),
        seq,
        wall_clock: seq,
        plaintext: vec![42; 4096],
    }
}
fn received(n: u8) -> ReceivedEntry {
    ReceivedEntry {
        event_id: EventId::new([n; 32]),
        conversation: conv(1),
        from: "alice".into(),
        wall_clock: u64::from(n),
        plaintext: vec![42; 4096],
    }
}

#[test]
fn auxiliary_sources_recover_each_barrier_without_changing_transcript_schema() {
    use publication::PublishedHistorySource;
    for kind in [16, 17, 18] {
        let dir = tempfile::tempdir().unwrap();
        let identity = DeviceIdentity::generate();
        let account = Account::generate();
        let owner = profile(dir.path(), &identity, &account);
        initialize(&owner).unwrap();
        let path = dir.path().join("auxiliary.log");
        let (mut legacy, _) = EncryptedRecordLog::<u64>::open(&path, "pw", b"MTAUX1").unwrap();
        legacy.append(&7).unwrap();
        drop(legacy);
        publication::fail_at(Some("transcript-imported"));
        let mut imported = 0;
        let result =
            PublishedHistorySource::open(owner.clone(), &path, "pw", kind, |_, path, password| {
                let (_, records) = EncryptedRecordLog::<u64>::open(path, password, b"MTAUX1")?;
                assert_eq!(records, [7]);
                imported += 1;
                Ok(())
            });
        publication::fail_at(None);
        assert!(result.is_err());
        assert_eq!(
            imported, 1,
            "auxiliary source {kind} must enter the shared publisher"
        );
        drop(owner);
        let owner = profile(dir.path(), &identity, &account);
        let source = PublishedHistorySource::open(owner.clone(), &path, "pw", kind, |_, _, _| {
            panic!("published auxiliary source must not replay legacy rows")
        })
        .unwrap();
        source.check_write().unwrap();
        owner
            .database()
            .read(|c| manifest::validate_ddl(c, SCHEMA))
            .unwrap();
        assert!(EncryptedRecordLog::<u64>::open(&path, "pw", b"MTAUX1").is_err());
    }
}

#[test]
fn initial_history_barrier_sync_failure_requires_retry_before_publication() {
    use publication::PublishedHistorySource;
    let dir = tempfile::tempdir().unwrap();
    let identity = DeviceIdentity::generate();
    let account = Account::generate();
    let owner = profile(dir.path(), &identity, &account);
    let path = dir.path().join("custody.log");
    let (mut legacy, _) = EncryptedRecordLog::<u64>::open(&path, "pw", b"MTAUX1").unwrap();
    legacy.append(&7).unwrap();
    drop(legacy);
    crate::storage::profile::publication::tests::PARENT_SYNCS.with(|value| value.set(0));
    crate::storage::profile::publication::tests::CUT
        .with(|value| *value.borrow_mut() = Some("parent-sync"));
    let result = PublishedHistorySource::open(
        owner.clone(),
        &path,
        "pw",
        CHANNEL_CUSTODY,
        |_, path, password| {
            let (_, records) = EncryptedRecordLog::<u64>::open(path, password, b"MTAUX1")?;
            assert_eq!(records, [7]);
            Ok(())
        },
    );
    crate::storage::profile::publication::tests::CUT.with(|value| *value.borrow_mut() = None);
    assert!(
        result.is_err(),
        "an unsynchronized first barrier must not produce a published owner"
    );
    assert!(
        crate::storage::profile::publication::tests::PARENT_SYNCS.with(|value| value.get()) > 0
    );
    assert_eq!(
        owner
            .database()
            .read(|c| Ok(c.query_row(
                "SELECT published FROM auxiliary_history_sources WHERE kind=?1",
                [CHANNEL_CUSTODY],
                |r| r.get::<_, i64>(0)
            )?))
            .unwrap(),
        0
    );
    assert!(
        EncryptedRecordLog::<u64>::open(&path, "pw", b"MTAUX1").is_err(),
        "the renamed downgrade barrier must already reject a legacy writer"
    );
    drop(owner);
    let owner = profile(dir.path(), &identity, &account);
    crate::storage::profile::publication::tests::PARENT_SYNCS.with(|value| value.set(0));
    let source =
        PublishedHistorySource::open(owner.clone(), &path, "pw", CHANNEL_CUSTODY, |_, _, _| {
            panic!("a committed import must not replay after failed directory synchronization")
        })
        .unwrap();
    assert!(
        crate::storage::profile::publication::tests::PARENT_SYNCS.with(|value| value.get()) > 0,
        "publication retry must synchronize the existing exact barrier before SQL marks it published"
    );
    assert_eq!(
        owner
            .database()
            .read(|c| Ok(c.query_row(
                "SELECT published FROM auxiliary_history_sources WHERE kind=?1",
                [CHANNEL_CUSTODY],
                |r| r.get::<_, i64>(0)
            )?))
            .unwrap(),
        1
    );
    source.check_barrier().unwrap();
}

#[test]
fn runtime_leaf_gap_revisions_survive_warm_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let identity = DeviceIdentity::generate();
    let account = Account::generate();
    let path = dir.path().join("sent.log");
    let owner = profile(dir.path(), &identity, &account);
    let mut store = SentStore::from_profile(owner.clone(), &path, "pw").unwrap();
    store.record_durable(&sent(1)).unwrap();
    let conversation_revision = store.conversation_revision(&conv(1)).unwrap();
    let revision = store.revision();
    assert_ne!(revision, 0);
    store.remove_where(|_| true).unwrap();
    let empty_revision = store.conversation_revision(&conv(1)).unwrap();
    assert!(empty_revision > conversation_revision);
    assert!(store.conversation_page(None, 128).unwrap().is_empty());
    let removed_revision = store.revision();
    let rewritten = store.rewrite_revision();
    drop(store);
    drop(owner);
    crate::storage::record_log::frame_observations::reset();
    let owner = profile(dir.path(), &identity, &account);
    let mut store = SentStore::from_profile(owner, &path, "pw").unwrap();
    assert_eq!(store.revision(), removed_revision);
    assert_eq!(store.rewrite_revision(), rewritten);
    assert_eq!(
        store.conversation_revision(&conv(1)).unwrap(),
        empty_revision
    );
    assert_eq!(store.body_reads(), 0);
    assert_eq!(
        crate::storage::record_log::frame_observations::maximum_capacity(),
        0
    );
    store.record_durable(&sent(2)).unwrap();
    assert!(store.revision() > removed_revision);
    assert!(store.conversation_revision(&conv(1)).unwrap() > empty_revision);
}

#[test]
fn runtime_leaf_gap_recovered_ids_do_not_replay_on_warm_open() {
    use crate::node::recovered_sent_ids::{IndexedRecoveredSentIds, RecoveredSentIds};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("recovery-sent-ids.log");
    let mut store = RecoveredSentIds::open(&path, "pw").unwrap();
    for seq in 0..256 {
        store.record(&sent(seq), EventId::new([7; 32])).unwrap();
    }
    drop(store);
    let identity = DeviceIdentity::generate();
    let account = Account::generate();
    let owner = profile(dir.path(), &identity, &account);
    let mut store = IndexedRecoveredSentIds::from_profile(owner.clone(), &path, "pw").unwrap();
    store.record(&sent(255), EventId::new([7; 32])).unwrap();
    assert!(store.record(&sent(255), EventId::new([8; 32])).is_err());
    drop(store);
    drop(owner);
    crate::storage::record_log::frame_observations::reset();
    let owner = profile(dir.path(), &identity, &account);
    let store = IndexedRecoveredSentIds::from_profile(owner.clone(), &path, "pw").unwrap();
    assert_eq!(
        store.id_for(&sent(255)).unwrap(),
        Some(EventId::new([7; 32]))
    );
    assert_eq!(
        crate::storage::record_log::frame_observations::maximum_capacity(),
        0
    );
    let mut transcript =
        SentStore::from_profile(owner, &dir.path().join("sent.log"), "pw").unwrap();
    transcript.record_durable(&sent(255)).unwrap();
    let header = transcript
        .header_scan_page(None, None, TranscriptPageLimit::default())
        .unwrap()
        .rows
        .remove(0);
    assert_eq!(
        store.id_for_header(&header).unwrap(),
        Some(EventId::new([7; 32]))
    );
    assert_eq!(transcript.body_reads(), 0);
}

#[test]
fn transcript_point_reads_report_the_calling_operation() {
    use crate::storage::work_summary::LAST_SITE;
    let dir = tempfile::tempdir().unwrap();
    let owner = profile(
        dir.path(),
        &DeviceIdentity::generate(),
        &Account::generate(),
    );
    let mut outgoing =
        SentStore::from_profile(owner.clone(), &dir.path().join("sent.log"), "pw").unwrap();
    let mut incoming =
        ReceivedStore::from_profile(owner, &dir.path().join("received.log"), "pw").unwrap();
    outgoing.record_durable(&sent(2)).unwrap();
    incoming.record_durable(&received(3)).unwrap();
    let id = received(3).event_id;
    let mut lines = std::collections::HashSet::new();
    let mut check = || {
        let site = LAST_SITE.take().expect("measured database call");
        assert_eq!(site.file(), file!());
        assert!(
            lines.insert(site.line()),
            "distinct callers must stay distinct"
        );
    };
    LAST_SITE.set(None);
    assert_eq!(outgoing.entry(&conv(1), 2).unwrap(), Some(sent(2)));
    check();
    assert!(outgoing.account_entry(&conv(1), [7; 32]).unwrap().is_none());
    check();
    assert_eq!(incoming.entry(id).unwrap(), Some(received(3)));
    check();
    assert!(incoming.entry_in(&conv(2), id).unwrap().is_none());
    check();
}

#[test]
fn metadata_pages_select_keys_before_exact_ordinal_body_fetch() {
    let dir = tempfile::tempdir().unwrap();
    let identity = DeviceIdentity::generate();
    let account = Account::generate();
    let owner = profile(dir.path(), &identity, &account);
    let mut store =
        SentStore::from_profile(owner.clone(), &dir.path().join("sent.log"), "pw").unwrap();
    let received =
        ReceivedStore::from_profile(owner, &dir.path().join("received.log"), "pw").unwrap();
    for seq in 1..=6 {
        store.record_durable(&sent(seq)).unwrap();
    }
    let page = store
        .header_page(
            Some(&conv(1)),
            None,
            TranscriptPageLimit::new(128, 512).unwrap(),
            true,
        )
        .unwrap();
    assert_eq!(
        page.rows.iter().map(|h| h.sequence).collect::<Vec<_>>(),
        vec![6, 5]
    );
    assert_eq!(store.body_reads(), 0);
    let older = store
        .header_page(
            Some(&conv(1)),
            page.next,
            TranscriptPageLimit::new(128, 512).unwrap(),
            true,
        )
        .unwrap();
    assert_eq!(
        older.rows.iter().map(|h| h.sequence).collect::<Vec<_>>(),
        vec![4, 3]
    );
    let header = &page.rows[0];
    assert_eq!(
        header.plaintext_sha256,
        <[u8; 32]>::from(Sha256::digest(&sent(6).plaintext))
    );
    assert_eq!(store.row_by_ordinal(header.ordinal).unwrap(), Some(sent(6)));
    assert!(received.row_by_ordinal(header.ordinal).unwrap().is_none());
    assert_eq!(store.body_reads(), 1);
    assert_eq!(received.body_reads(), 0);
    for limit in [
        TranscriptPageLimit {
            rows: usize::MAX,
            bytes: 1,
        },
        TranscriptPageLimit { rows: 1, bytes: 0 },
    ] {
        assert!(store.header_page(None, None, limit, false).is_err());
        assert!(store.header_scan_page(None, None, limit).is_err());
    }
    assert!(
        store
            .header_scan_page(None, None, TranscriptPageLimit::new(1, 255).unwrap())
            .is_err()
    );
    assert_eq!(store.body_reads(), 1);
}

#[test]
fn metadata_page_misses_seek_past_concentrated_history() -> rusqlite::Result<()> {
    use rusqlite::StatementStatus::{RePrepare, Sort, VmStep};
    let c = Connection::open_in_memory()?;
    c.execute_batch(SCHEMA)?;
    c.execute_batch(
        "INSERT INTO transcript_sources(kind,locator,stub,raw_size,raw_hash,published)
         VALUES(3,x'03',zeroblob(54),0,zeroblob(32),1);
         WITH RECURSIVE ids(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM ids WHERE n<2048)
         INSERT INTO transcript_rows(kind,conversation,row_key,clock,sequence,sender_bytes,
             body_bytes,plaintext_sha256,file_conversation,sender,route_present)
         SELECT 3,zeroblob(32),CAST(printf('%032d',n) AS BLOB),zeroblob(8),zeroblob(8),
             1,0,zeroblob(32),zeroblob(32),'a',0 FROM ids;",
    )?;
    for analyze in [false, true] {
        if analyze {
            c.execute_batch("ANALYZE")?;
        }
        for (sql, kind, scope) in [
            (&*pages::ALL_HEADERS_SQL, RECEIVED, None),
            (&*pages::FILE_HEADERS_SQL, FILES, Some([1_u8; 32])),
            (&*pages::CONVERSATION_HEADERS_SQL, FILES, Some([2_u8; 32])),
        ] {
            let mut query = c.prepare(sql)?;
            for (after, limit) in [(0, 2), (0, 129), (2047, 129)] {
                assert!(!query.exists(params![
                    kind,
                    scope.as_ref().map(|id| id.as_slice()),
                    after,
                    limit
                ])?);
                // An ordinal range walk is not counted as a full table scan.
                assert!(query.reset_status(VmStep) < 100, "{sql}, analyze={analyze}");
                assert_eq!(query.reset_status(Sort), 0);
                assert_eq!(query.reset_status(RePrepare), 0);
            }
        }
    }
    Ok(())
}

#[test]
fn file_selector_is_scoped_metadata_and_deleted_ordinals_cascade() {
    let dir = tempfile::tempdir().unwrap();
    let identity = DeviceIdentity::generate();
    let account = Account::generate();
    let owner = profile(dir.path(), &identity, &account);
    let mut files = ReceivedStore::file_cards_from_profile(
        owner.clone(),
        &dir.path().join("received_files.log"),
        "pw",
    )
    .unwrap();
    let mut messages =
        ReceivedStore::from_profile(owner.clone(), &dir.path().join("received.log"), "pw").unwrap();
    let manifest = crate::file::FileManifest {
        name: "sample.bin".into(),
        size: 1,
        mime: "application/octet-stream".into(),
        checksum: [1; 32],
        file_key: [2; 32],
        file_conv: conv(9),
        chunk_count: 1,
    }
    .encode();
    let mut row = received(1);
    row.plaintext = manifest;
    files.record_durable(&row).unwrap();
    row.conversation = conv(2);
    files.record_file_alias_durable(&row).unwrap();
    messages.record_durable(&row).unwrap();
    files.record_durable(&received(2)).unwrap();
    owner
        .database()
        .read(|c| {
            c.flush_prepared_statement_cache();
            Ok(())
        })
        .unwrap();
    let page = files
        .file_headers(&conv(9), None, TranscriptPageLimit::new(1, 256).unwrap())
        .unwrap();
    assert_eq!(page.rows.len(), 1);
    assert_eq!(page.rows[0].conversation, conv(1));
    assert_eq!(page.rows[0].file_conversation, Some(conv(9)));
    let ordinal = page.rows[0].ordinal;
    let tail = files
        .file_headers(&conv(9), page.next, TranscriptPageLimit::default())
        .unwrap();
    assert_eq!(tail.rows.len(), 1);
    assert_eq!(tail.rows[0].conversation, conv(2));
    let limit = TranscriptPageLimit::new(1, 256).unwrap();
    assert!(
        files
            .file_headers(&conv(8), None, limit)
            .unwrap()
            .rows
            .is_empty()
    );
    for scope in [None, Some(conv(1))] {
        let row = files.header_scan_page(scope.as_ref(), None, limit).unwrap();
        assert_eq!(row.rows[0].ordinal, ordinal);
        let empty = files
            .header_scan_page(scope.as_ref(), Some(i64::MAX), limit)
            .unwrap();
        assert!(empty.rows.is_empty());
    }
    owner
        .database()
        .read(|c| {
            use rusqlite::StatementStatus::{FullscanStep, RePrepare, Run, Sort, VmStep};
            for (sql, runs) in [
                (&*pages::FILE_HEADERS_SQL, 3),
                (&*pages::CONVERSATION_HEADERS_SQL, 2),
                (&*pages::ALL_HEADERS_SQL, 2),
            ] {
                let q = c.prepare_cached(sql)?;
                assert_eq!(q.get_status(Run), runs, "{sql}");
                assert_eq!(q.get_status(RePrepare), 0, "{sql}");
                assert_eq!(q.get_status(Sort), 0, "{sql}");
                assert_eq!(q.get_status(FullscanStep), 0, "{sql}");
                assert!(q.get_status(VmStep) < 150 * runs, "{sql}");
            }
            Ok(())
        })
        .unwrap();
    assert_eq!(files.body_reads(), 0);
    let manifests = files
        .authored_manifest_page("alice", None, TranscriptPageLimit::default())
        .unwrap();
    assert_eq!(manifests.rows.len(), 2);
    assert!(manifests.next.is_none());
    assert_eq!(manifests.rows[0], (ordinal, row.event_id, conv(9)));
    let other = files
        .authored_manifest_page("bob", None, TranscriptPageLimit::new(1, 256).unwrap())
        .unwrap();
    assert!(other.rows.is_empty());
    assert_eq!(
        other.next,
        Some(ordinal),
        "skipped senders advance the bounded cursor"
    );
    assert_eq!(
        files.body_reads(),
        0,
        "discovery must not hydrate file cards"
    );

    assert_eq!(
        messages
            .header_scan_page(None, None, TranscriptPageLimit::default())
            .unwrap()
            .rows[0]
            .file_conversation,
        None
    );
    assert!(
        messages
            .file_headers(&conv(9), None, TranscriptPageLimit::default())
            .is_err()
    );
    owner.database().transaction(|c| {
        c.execute_batch("CREATE TABLE test_file_projection(ordinal INTEGER PRIMARY KEY REFERENCES transcript_rows(ordinal) ON DELETE CASCADE)")?;
        c.execute("INSERT INTO test_file_projection VALUES(?1)",[ordinal])?;
        Ok(())
    }).unwrap();
    files
        .remove_where(|row| row.conversation == conv(1))
        .unwrap();
    assert!(files.row_by_ordinal(ordinal).unwrap().is_none());
    assert_eq!(
        owner
            .database()
            .read(|c| Ok(
                c.query_row("SELECT count(*) FROM test_file_projection", [], |r| r
                    .get::<_, i64>(0))?
            ))
            .unwrap(),
        0
    );
    assert_eq!(
        files
            .file_headers(&conv(9), None, TranscriptPageLimit::default())
            .unwrap()
            .rows
            .len(),
        1
    );
}

#[test]
fn recovered_source_restarts_each_publication_boundary_without_replay() {
    use crate::node::recovered_sent_ids::{IndexedRecoveredSentIds, RecoveredSentIds};
    for point in [
        "transcript-imported",
        "transcript-barrier",
        "transcript-published",
    ] {
        let dir = tempfile::tempdir().unwrap();
        let identity = DeviceIdentity::generate();
        let account = Account::generate();
        let path = dir.path().join("recovery-sent-ids.log");
        let mut legacy = RecoveredSentIds::open(&path, "pw").unwrap();
        legacy.record(&sent(1), EventId::new([8; 32])).unwrap();
        drop(legacy);
        let owner = profile(dir.path(), &identity, &account);
        publication::fail_at(Some(point));
        assert!(IndexedRecoveredSentIds::from_profile(owner.clone(), &path, "pw").is_err());
        publication::fail_at(None);
        drop(owner);
        crate::storage::record_log::frame_observations::reset();
        let owner = profile(dir.path(), &identity, &account);
        let store = IndexedRecoveredSentIds::from_profile(owner, &path, "pw").unwrap();
        assert_eq!(store.id_for(&sent(1)).unwrap(), Some(EventId::new([8; 32])));
        assert_eq!(
            crate::storage::record_log::frame_observations::maximum_capacity(),
            0
        );
    }
}

#[test]
fn channel_install_commits_body_evidence_and_effect_together() {
    use crate::node::reception_effects::{ArrivalKind, ReceptionEffects, ReceptionMetadata};
    let dir = tempfile::tempdir().unwrap();
    let identity = DeviceIdentity::generate();
    let account = Account::generate();
    let owner = profile(dir.path(), &identity, &account);
    let mut rows =
        ReceivedStore::from_profile(owner.clone(), &dir.path().join("received.log"), "pw").unwrap();
    let mut suppression =
        crate::node::account_suppression::IndexedAccountSuppression::from_profile(
            owner.clone(),
            &dir.path().join("account-suppression.log"),
            "pw",
        )
        .unwrap();
    let effects = ReceptionEffects::open(owner.clone()).unwrap();
    assert!(
        !owner
            .database()
            .read(|c| Ok(c.query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='retained_events')",
                [],
                |row| row.get::<_, bool>(0),
            )?))
            .unwrap(),
        "plaintext reception must not require a raw-event repository"
    );
    let metadata = ReceptionMetadata {
        from_device: "alice".into(),
        received_at: 55,
        arrival_kind: ArrivalKind::Live,
        own_device: false,
        batch_id: None,
        batch_complete: true,
        batch_size: 1,
        reception_only: false,
    };
    let row = received(10);
    rows.check_write().unwrap();
    let reached_injection = std::cell::Cell::new(false);
    let failed: Result<(), LogError> = owner.database().transaction(|c| {
        assert!(ReceivedStore::install_channel_on(c, &row, Some(&metadata))?);
        reached_injection.set(true);
        Err(std::io::Error::other("checkpoint installation failed").into())
    });
    assert!(
        reached_injection.get(),
        "an earlier SQL error cannot qualify the intended rollback injection"
    );
    assert!(failed.is_err());
    assert!(!rows.contains(row.event_id).unwrap());
    assert!(!rows.processed(row.event_id).unwrap());
    assert_eq!(effects.head().unwrap().sequence, 0);
    assert_eq!(rows.revision(), 0);
    let inserted = owner
        .database()
        .transaction(|c| ReceivedStore::install_channel_on(c, &row, Some(&metadata)))
        .unwrap();
    rows.note_channel_commit(usize::from(inserted));
    assert_eq!(
        effects
            .received_via(row.conversation, row.event_id)
            .unwrap(),
        None
    );
    assert_eq!(rows.revision(), 1);
    assert_eq!(effects.head().unwrap().sequence, 1);
    assert!(rows.processed(row.event_id).unwrap());
    let inserted = owner
        .database()
        .transaction(|c| ReceivedStore::install_channel_on(c, &row, Some(&metadata)))
        .unwrap();
    rows.note_channel_commit(usize::from(inserted));
    assert_eq!(rows.revision(), 1);
    assert_eq!(effects.head().unwrap().sequence, 1);
    suppression
        .suppress(conv(1), EventId::new([11; 32]))
        .unwrap();
    assert!(
        !owner
            .database()
            .transaction(|c| ReceivedStore::install_channel_on(c, &received(11), Some(&metadata)))
            .unwrap()
    );
    assert!(!rows.contains(EventId::new([11; 32])).unwrap());
    assert_eq!(effects.head().unwrap().sequence, 1);
    rows.remove_where(|_| true).unwrap();
    assert!(!rows.contains(row.event_id).unwrap());
    assert!(rows.processed(row.event_id).unwrap());
    let sender = publication::PublishedHistorySource::open(
        owner,
        &dir.path().join("channel.senders"),
        "pw",
        CHANNEL_SENDERS,
        |_, _, _| Ok(()),
    )
    .unwrap();
    sender.check_write().unwrap();
}

#[test]
fn history_data_counts_published_legacy_transcripts_without_reading_bodies() {
    let dir = tempfile::tempdir().unwrap();
    let sent_path = dir.path().join("sent.log");
    let received_path = dir.path().join("received.log");
    let mut legacy_sent = SentLog::open(&sent_path, "pw").unwrap();
    legacy_sent.record_durable(&sent(1)).unwrap();
    drop(legacy_sent);
    let mut legacy_received = ReceivedLog::open(&received_path, "pw").unwrap();
    legacy_received.record_durable(&received(2)).unwrap();
    drop(legacy_received);
    let owner = profile(
        dir.path(),
        &DeviceIdentity::generate(),
        &Account::generate(),
    );
    let sent = SentStore::from_profile(owner.clone(), &sent_path, "pw").unwrap();
    let received = ReceivedStore::from_profile(owner.clone(), &received_path, "pw").unwrap();
    assert!(TranscriptRepository::history_data_bytes(&owner).is_err());
    let files = ReceivedStore::file_cards_from_profile(
        owner.clone(),
        &dir.path().join("received_files.log"),
        "pw",
    )
    .unwrap();
    assert_eq!(
        TranscriptRepository::history_data_bytes(&owner).unwrap(),
        8192
    );
    assert_eq!(
        (sent.body_reads(), received.body_reads(), files.body_reads()),
        (0, 0, 0)
    );
}

#[test]
fn ordinary_reopen_does_not_decode_historical_bodies() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sent.log");
    let identity = DeviceIdentity::generate();
    let account = Account::generate();
    let mut legacy = SentLog::open(&path, "pw").unwrap();
    for seq in 0..64 {
        legacy.record_durable(&sent(seq)).unwrap();
    }
    drop(legacy);
    let owner = profile(dir.path(), &identity, &account);
    let store = SentStore::from_profile(owner.clone(), &path, "pw").unwrap();
    assert_eq!(store.count(None).unwrap(), 64);
    drop(store);
    drop(owner);
    crate::storage::record_log::frame_observations::reset();
    let owner = profile(dir.path(), &identity, &account);
    let store = SentStore::from_profile(owner, &path, "pw").unwrap();
    assert_eq!(
        crate::storage::record_log::frame_observations::maximum_capacity(),
        0
    );
    assert_eq!(store.body_reads(), 0);
    assert_eq!(
        store.usage().unwrap(),
        TranscriptUsage {
            records: 64,
            body_bytes: 64 * 4096
        }
    );
    assert_eq!(store.body_reads(), 0);
    let page = store
        .page(
            Some(&conv(1)),
            None,
            TranscriptPageLimit::new(8, 8192).unwrap(),
        )
        .unwrap();
    assert_eq!(page.rows.len(), 2);
    assert_eq!(store.body_reads(), 2);
    assert!(page.next.is_some());
    let next = store
        .page(
            Some(&conv(1)),
            page.next,
            TranscriptPageLimit::new(8, 8192).unwrap(),
        )
        .unwrap();
    assert_eq!(next.rows[0].seq, 2);
}

#[test]
fn received_lookup_alias_and_conflicts_remain_exact() {
    let dir = tempfile::tempdir().unwrap();
    let identity = DeviceIdentity::generate();
    let account = Account::generate();
    let owner = profile(dir.path(), &identity, &account);
    let mut rows =
        ReceivedStore::from_profile(owner.clone(), &dir.path().join("received.log"), "pw").unwrap();
    let original = received(1);
    rows.record_durable(&original).unwrap();
    rows.record_durable(&original).unwrap();
    let mut alias = original.clone();
    alias.conversation = conv(2);
    assert!(rows.record_durable(&alias).is_err());
    assert_eq!(
        rows.entry(original.event_id).unwrap(),
        Some(original.clone())
    );
    let mut files = ReceivedStore::file_cards_from_profile(
        owner.clone(),
        &dir.path().join("received_files.log"),
        "pw",
    )
    .unwrap();
    files.record_durable(&original).unwrap();
    files.record_file_alias_durable(&alias).unwrap();
    files.record_file_alias_durable(&alias).unwrap();
    assert_eq!(files.count(None).unwrap(), 2);
    let candidates = [conv(2), conv(9), conv(1), conv(1)];
    let before = files.body_reads();
    let mut matched = files.populated_file_hosts(&candidates).unwrap();
    matched.sort_by_key(|host| *host.as_bytes());
    assert_eq!(matched, [conv(1), conv(2)]);
    assert_eq!(files.body_reads(), before);
    assert!(
        files
            .populated_file_hosts(&[conv(1); MAX_PAGE_ROWS + 1])
            .is_err()
    );

    // Alternate hits and misses on the same statements. A cached VM can
    // still recompile after each bind even when its run count is correct.
    let mut other = received(2);
    other.conversation = conv(3);
    files.record_durable(&other).unwrap();
    owner
        .database()
        .read(|c| {
            c.flush_prepared_statement_cache();
            Ok(())
        })
        .unwrap();
    for _ in 0..2 {
        assert_eq!(
            files.entry(original.event_id).unwrap().as_ref(),
            Some(&original)
        );
        assert_eq!(files.entry(other.event_id).unwrap().as_ref(), Some(&other));
        assert!(files.entry(EventId::new([99; 32])).unwrap().is_none());
        assert_eq!(
            files
                .entry_in(&conv(2), original.event_id)
                .unwrap()
                .as_ref(),
            Some(&alias)
        );
        assert!(
            files
                .entry_in(&conv(3), original.event_id)
                .unwrap()
                .is_none()
        );
    }
    owner
        .database()
        .read(|c| {
            use rusqlite::StatementStatus::{RePrepare, Run, Sort, VmStep};
            for (scoped, runs) in [(false, 6), (true, 4)] {
                let sql = header_lookup_sql(scoped);
                let q = c.prepare_cached(sql)?;
                assert_eq!(q.get_status(Run), runs, "{sql}");
                assert_eq!(q.get_status(RePrepare), 0, "{sql}");
                assert_eq!(q.get_status(Sort), 0, "{sql}");
                assert!(q.get_status(VmStep) < 100 * runs, "{sql}");
            }
            Ok(())
        })
        .unwrap();

    alias.from = "mallory".into();
    assert!(files.record_file_alias_durable(&alias).is_err());
    assert_eq!(
        files
            .remove_where(|row| row.conversation == conv(1))
            .unwrap(),
        1
    );
    assert_eq!(files.populated_file_hosts(&candidates).unwrap(), [conv(2)]);
    assert_eq!(
        files
            .entry(original.event_id)
            .unwrap()
            .unwrap()
            .conversation,
        conv(2)
    );
}

#[test]
fn migration_conflict_rolls_back_and_preserves_legacy_source() {
    let dir = tempfile::tempdir().unwrap();
    let identity = DeviceIdentity::generate();
    let account = Account::generate();
    let path = dir.path().join("sent.log");
    let (mut legacy, _) = EncryptedRecordLog::<SentEntry>::open(&path, "pw", b"MTSENT").unwrap();
    legacy.append_durable(&sent(1)).unwrap();
    let mut conflict = sent(1);
    conflict.plaintext = vec![99];
    legacy.append_durable(&conflict).unwrap();
    drop(legacy);
    let original = std::fs::read(&path).unwrap();
    let owner = profile(dir.path(), &identity, &account);
    assert!(SentStore::from_profile(owner.clone(), &path, "pw").is_err());
    assert_eq!(std::fs::read(&path).unwrap(), original);
    assert!(
        owner
            .database()
            .read(|c| Ok(
                c.query_row("SELECT count(*) FROM transcript_rows", [], |r| r
                    .get::<_, i64>(0))?
            ))
            .unwrap()
            == 0
    );
}

#[test]
fn independently_interrupted_publication_recovers_without_history_replay() {
    for point in [
        "transcript-imported",
        "transcript-barrier",
        "transcript-published",
    ] {
        let dir = tempfile::tempdir().unwrap();
        let identity = DeviceIdentity::generate();
        let account = Account::generate();
        let path = dir.path().join("sent.log");
        let mut legacy = SentLog::open(&path, "pw").unwrap();
        legacy.record_durable(&sent(1)).unwrap();
        drop(legacy);
        let owner = profile(dir.path(), &identity, &account);
        publication::fail_at(Some(point));
        assert!(SentStore::from_profile(owner.clone(), &path, "pw").is_err());
        publication::fail_at(None);
        drop(owner);
        crate::storage::record_log::frame_observations::reset();
        let owner = profile(dir.path(), &identity, &account);
        let mut reopened = SentStore::from_profile(owner.clone(), &path, "pw").unwrap();
        assert_eq!(
            crate::storage::record_log::frame_observations::maximum_capacity(),
            0
        );
        assert_eq!(reopened.count(None).unwrap(), 1);
        assert!(SentLog::open(&path, "pw").is_err());
        reopened.record_durable(&sent(2)).unwrap();
        let receive_path = dir.path().join("received.log");
        let mut receive_legacy = ReceivedLog::open(&receive_path, "pw").unwrap();
        receive_legacy.record_durable(&received(1)).unwrap();
        drop(receive_legacy);
        let receives = ReceivedStore::from_profile(owner, &receive_path, "pw").unwrap();
        assert_eq!(receives.count(None).unwrap(), 1);
    }
}

#[test]
fn page_rejects_oversized_row_before_fetching_payload() {
    let dir = tempfile::tempdir().unwrap();
    let identity = DeviceIdentity::generate();
    let account = Account::generate();
    let owner = profile(dir.path(), &identity, &account);
    let mut store = SentStore::from_profile(owner, &dir.path().join("sent.log"), "pw").unwrap();
    store.record_durable(&sent(1)).unwrap();
    assert!(
        store
            .page(None, None, TranscriptPageLimit::new(1, 4095).unwrap())
            .is_err()
    );
    assert_eq!(store.body_reads(), 0);
}

#[test]
fn bounded_removal_and_usage_survive_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let identity = DeviceIdentity::generate();
    let account = Account::generate();
    let owner = profile(dir.path(), &identity, &account);
    let path = dir.path().join("sent.log");
    let mut store = SentStore::from_profile(owner.clone(), &path, "pw").unwrap();
    for seq in 0..300 {
        store.record_durable(&sent(seq)).unwrap();
    }
    assert_eq!(store.remove_where(|row| row.seq % 2 == 0).unwrap(), 150);
    assert_eq!(
        store.usage().unwrap(),
        TranscriptUsage {
            records: 150,
            body_bytes: 150 * 4096
        }
    );
    drop(store);
    drop(owner);
    let owner = profile(dir.path(), &identity, &account);
    let store = SentStore::from_profile(owner, &path, "pw").unwrap();
    assert_eq!(store.count(None).unwrap(), 150);
    assert_eq!(store.body_reads(), 0);
    assert!(store.entry(&conv(1), 0).unwrap().is_none());
    assert!(store.entry(&conv(1), 1).unwrap().is_some());
}

#[test]
fn exact_suppression_is_disk_backed_and_export_pages_resume() {
    use crate::node::account_suppression::IndexedAccountSuppression;
    let dir = tempfile::tempdir().unwrap();
    let identity = DeviceIdentity::generate();
    let account = Account::generate();
    let owner = profile(dir.path(), &identity, &account);
    let path = dir.path().join("account-suppression.log");
    let mut store = IndexedAccountSuppression::from_profile(owner.clone(), &path, "pw").unwrap();
    for n in 0u16..300 {
        let mut id = [0; 32];
        id[..2].copy_from_slice(&n.to_be_bytes());
        store.suppress(conv(1), EventId::new(id)).unwrap();
    }
    assert_eq!(store.len().unwrap(), 300);
    assert_eq!(store.marker_bytes().unwrap(), 300 * 64);
    drop(store);
    drop(owner);
    crate::storage::record_log::frame_observations::reset();
    let owner = profile(dir.path(), &identity, &account);
    let store = IndexedAccountSuppression::from_profile(owner, &path, "pw").unwrap();
    assert_eq!(
        crate::storage::record_log::frame_observations::maximum_capacity(),
        0
    );
    let first = store.page(None, 128).unwrap();
    assert_eq!(first.len(), 128);
    let second = store.page(first.last().copied(), 128).unwrap();
    assert_eq!(second.len(), 128);
    let third = store.page(second.last().copied(), 128).unwrap();
    assert_eq!(third.len(), 44);
    assert!(store.contains(first[0].0, first[0].1).unwrap());
    assert!(!store.contains(conv(2), first[0].1).unwrap());
}

#[test]
fn received_membership_and_deadline_selection_do_not_fetch_plaintext() {
    let dir = tempfile::tempdir().unwrap();
    let identity = DeviceIdentity::generate();
    let account = Account::generate();
    let owner = profile(dir.path(), &identity, &account);
    let path = dir.path().join("received.log");
    let mut store = ReceivedStore::from_profile(owner, &path, "pw").unwrap();
    for n in 1..100 {
        store.record_durable(&received(n)).unwrap();
    }
    let mut expiry = received(200);
    expiry.plaintext = crate::expiry::wrap(b"secret", Some(1000));
    store.record_durable(&expiry).unwrap();
    assert!(store.contains(expiry.event_id).unwrap());
    assert!(!store.contains(EventId::new([201; 32])).unwrap());
    assert!(store.deadline_page(Some(999), None, 16).unwrap().is_empty());
    let due = store.deadline_page(Some(1000), None, 16).unwrap();
    assert_eq!(due.len(), 1);
    assert_eq!(due[0].event_id, Some(expiry.event_id));
    assert_eq!(due[0].cursor.deadline, 1000);
    assert_eq!(store.body_reads(), 0);
}

#[test]
fn delete_failure_rolls_back_rows_and_metadata_together() {
    let dir = tempfile::tempdir().unwrap();
    let identity = DeviceIdentity::generate();
    let account = Account::generate();
    let owner = profile(dir.path(), &identity, &account);
    let path = dir.path().join("sent.log");
    let mut store = SentStore::from_profile(owner.clone(), &path, "pw").unwrap();
    store.record_durable(&sent(1)).unwrap();
    store.record_durable(&sent(2)).unwrap();
    owner.database().transaction(|c| {c.execute_batch("CREATE TRIGGER fail_transcript_delete BEFORE DELETE ON transcript_rows WHEN OLD.ordinal=2 BEGIN SELECT RAISE(ABORT,'injected delete failure'); END;")?;Ok(())}).unwrap();
    assert!(store.remove_where(|_| true).is_err());
    assert_eq!(
        store.usage().unwrap(),
        TranscriptUsage {
            records: 2,
            body_bytes: 8192
        }
    );
    assert!(store.entry(&conv(1), 1).unwrap().is_some());
    owner
        .database()
        .transaction(|c| {
            c.execute_batch("DROP TRIGGER fail_transcript_delete")?;
            Ok(())
        })
        .unwrap();
    assert_eq!(store.remove_where(|_| true).unwrap(), 2);
    assert_eq!(
        store.usage().unwrap(),
        TranscriptUsage {
            records: 0,
            body_bytes: 0
        }
    );
}

#[test]
fn sent_logical_keys_and_unsigned_history_order_survive_restart() {
    use crate::node::dm_envelope::DmEnvelope;
    let dir = tempfile::tempdir().unwrap();
    let identity = DeviceIdentity::generate();
    let account = Account::generate();
    let owner = profile(dir.path(), &identity, &account);
    let path = dir.path().join("sent.log");
    let mut store = SentStore::from_profile(owner.clone(), &path, "pw").unwrap();
    let mut first = sent(7);
    first.wall_clock = u64::MAX;
    first.plaintext = DmEnvelope::new("a".into(), "b".into(), [1; 32], b"one".to_vec()).encode();
    let mut second = first.clone();
    second.wall_clock = 1;
    second.plaintext = DmEnvelope::new("a".into(), "b".into(), [2; 32], b"two".to_vec()).encode();
    store.record_durable(&first).unwrap();
    store.record_durable(&second).unwrap();
    let mut conflict = first.clone();
    conflict.seq = 8;
    assert!(store.record_durable(&conflict).is_err());
    drop(store);
    drop(owner);
    let owner = profile(dir.path(), &identity, &account);
    let store = SentStore::from_profile(owner, &path, "pw").unwrap();
    let page = store
        .page(
            Some(&conv(1)),
            None,
            TranscriptPageLimit::new(1, 4096).unwrap(),
        )
        .unwrap();
    assert_eq!(page.rows, vec![second]);
    let next = store
        .page(Some(&conv(1)), page.next, TranscriptPageLimit::default())
        .unwrap();
    assert_eq!(next.rows, vec![first.clone()]);
    assert_eq!(store.account_entry(&conv(1), [1; 32]).unwrap(), Some(first));
}

#[test]
fn divergent_unpublished_legacy_source_is_preserved_and_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let identity = DeviceIdentity::generate();
    let account = Account::generate();
    let owner = profile(dir.path(), &identity, &account);
    let path = dir.path().join("sent.log");
    let mut legacy = SentLog::open(&path, "pw").unwrap();
    legacy.record_durable(&sent(1)).unwrap();
    drop(legacy);
    publication::fail_at(Some("transcript-imported"));
    assert!(SentStore::from_profile(owner.clone(), &path, "pw").is_err());
    publication::fail_at(None);
    let mut legacy = SentLog::open(&path, "pw").unwrap();
    legacy.record_durable(&sent(2)).unwrap();
    drop(legacy);
    let bytes = std::fs::read(&path).unwrap();
    assert!(SentStore::from_profile(owner, &path, "pw").is_err());
    assert_eq!(std::fs::read(&path).unwrap(), bytes);
}

#[test]
fn recent_sparse_history_selects_last_keys_before_fetching_large_bodies() {
    let dir = tempfile::tempdir().unwrap();
    let identity = DeviceIdentity::generate();
    let account = Account::generate();
    let path = dir.path().join("sent.log");
    let (mut legacy, _) = EncryptedRecordLog::<SentEntry>::open(&path, "pw", b"MTSENT").unwrap();
    for seq in 0..1024 {
        let row = SentEntry {
            conversation: if seq % 97 == 0 { conv(1) } else { conv(2) },
            seq,
            wall_clock: seq,
            plaintext: vec![17; 32 * 1024],
        };
        legacy.append(&row).unwrap();
    }
    legacy.sync().unwrap();
    drop(legacy);
    let owner = profile(dir.path(), &identity, &account);
    let store = SentStore::from_profile(owner.clone(), &path, "pw").unwrap();
    drop(store);
    drop(owner);
    let owner = profile(dir.path(), &identity, &account);
    let store = SentStore::from_profile(owner, &path, "pw").unwrap();
    assert_eq!(store.body_reads(), 0);
    let limit = TranscriptPageLimit::new(3, 3 * 32 * 1024).unwrap();
    let newest = store.recent_page(Some(&conv(1)), None, limit).unwrap();
    assert_eq!(
        newest.rows.iter().map(|row| row.seq).collect::<Vec<_>>(),
        vec![970, 873, 776]
    );
    assert_eq!(store.body_reads(), 3);
    let older = store
        .recent_page(Some(&conv(1)), newest.next, limit)
        .unwrap();
    assert_eq!(
        older.rows.iter().map(|row| row.seq).collect::<Vec<_>>(),
        vec![679, 582, 485]
    );
    assert_eq!(store.body_reads(), 6);
}

#[test]
fn review_gap_invalid_page_budgets_fail_before_body_reads_or_panics() {
    let dir = tempfile::tempdir().unwrap();
    let identity = DeviceIdentity::generate();
    let account = Account::generate();
    let owner = profile(dir.path(), &identity, &account);
    let mut store = SentStore::from_profile(owner, &dir.path().join("sent.log"), "pw").unwrap();
    store.record_durable(&sent(1)).unwrap();
    for (rows, bytes) in [
        (0, 4096),
        (129, 4096),
        (1, 0),
        (1, MAX_PAGE_BYTES + 1),
        (usize::MAX, usize::MAX),
    ] {
        for order in 0..3 {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let limit = TranscriptPageLimit { rows, bytes };
                match order {
                    0 => store.page(None, None, limit).map(|page| page.rows.len()),
                    1 => store
                        .recent_page(None, None, limit)
                        .map(|page| page.rows.len()),
                    _ => store
                        .scan_page(None, None, limit)
                        .map(|page| page.rows.len()),
                }
            }));
            assert!(
                result.is_ok(),
                "invalid budget panicked for order {order}, rows {rows}, bytes {bytes}"
            );
            assert!(
                result.unwrap().is_err(),
                "invalid budget accepted for order {order}, rows {rows}, bytes {bytes}"
            );
            assert_eq!(store.body_reads(), 0);
        }
    }
}

#[test]
fn review_gap_source_append_after_import_preserves_original_and_rolls_back() {
    let dir = tempfile::tempdir().unwrap();
    let identity = DeviceIdentity::generate();
    let account = Account::generate();
    let path = dir.path().join("sent.log");
    let (mut legacy, _) = EncryptedRecordLog::<SentEntry>::open(&path, "pw", b"MTSENT").unwrap();
    legacy.append_durable(&sent(1)).unwrap();
    drop(legacy);
    let owner = profile(dir.path(), &identity, &account);
    let mut changed_bytes = Vec::new();
    let result = TranscriptRepository::open(
        owner.clone(),
        &path,
        "pw",
        SENT,
        |c, read_path, password| {
            let writer = EncryptedRecordLog::<SentEntry>::open_with_visitor(
                read_path,
                password,
                b"MTSENT",
                |entry| {
                    let mut key = vec![0];
                    key.extend(entry.seq.to_be_bytes());
                    TranscriptRepository::put_on(
                        c,
                        SENT,
                        entry.conversation,
                        &key,
                        entry.wall_clock,
                        entry.seq,
                        "",
                        &entry.plaintext,
                        false,
                        false,
                    )?;
                    Ok(())
                },
            )?;
            drop(writer);
            let (mut concurrent, _) =
                EncryptedRecordLog::<SentEntry>::open(&path, password, b"MTSENT")?;
            concurrent.append_durable(&sent(2))?;
            drop(concurrent);
            changed_bytes = std::fs::read(&path)?;
            Ok(())
        },
    );
    assert!(
        result.is_err(),
        "an appended source record was published without being imported"
    );
    assert_eq!(std::fs::read(&path).unwrap(), changed_bytes);
    let count = owner
        .database()
        .read(|c| {
            Ok(
                c.query_row("SELECT count(*) FROM transcript_rows", [], |row| {
                    row.get::<_, i64>(0)
                })?,
            )
        })
        .unwrap();
    assert_eq!(count, 0);
}

#[test]
fn interrupted_snapshot_import_preserves_original_torn_tail_until_publication() {
    use std::io::Write;
    let dir = tempfile::tempdir().unwrap();
    let identity = DeviceIdentity::generate();
    let account = Account::generate();
    let owner = profile(dir.path(), &identity, &account);
    let path = dir.path().join("sent.log");
    let (mut legacy, _) = EncryptedRecordLog::<SentEntry>::open(&path, "pw", b"MTSENT").unwrap();
    legacy.append_durable(&sent(1)).unwrap();
    drop(legacy);
    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .open(&path)
        .unwrap();
    file.write_all(&[0, 0, 4, 0, 1, 2]).unwrap();
    file.sync_all().unwrap();
    drop(file);
    let original = std::fs::read(&path).unwrap();
    publication::fail_at(Some("transcript-imported"));
    assert!(SentStore::from_profile(owner.clone(), &path, "pw").is_err());
    publication::fail_at(None);
    assert_eq!(std::fs::read(&path).unwrap(), original);
    let reopened = SentStore::from_profile(owner, &path, "pw").unwrap();
    assert_eq!(reopened.count(None).unwrap(), 1);
    assert_eq!(reopened.entry(&conv(1), 1).unwrap(), Some(sent(1)));
}

#[test]
fn interrupted_fresh_import_keeps_absent_source_and_restarts_without_replay() {
    let dir = tempfile::tempdir().unwrap();
    let identity = DeviceIdentity::generate();
    let account = Account::generate();
    let owner = profile(dir.path(), &identity, &account);
    let path = dir.path().join("sent.log");
    publication::fail_at(Some("transcript-imported"));
    assert!(SentStore::from_profile(owner.clone(), &path, "pw").is_err());
    publication::fail_at(None);
    assert!(!path.exists());
    crate::storage::record_log::frame_observations::reset();
    let reopened = SentStore::from_profile(owner, &path, "pw").unwrap();
    assert_eq!(reopened.count(None).unwrap(), 0);
    assert_eq!(
        crate::storage::record_log::frame_observations::maximum_capacity(),
        0
    );
    assert!(SentLog::open(&path, "pw").is_err());
}

#[test]
fn preflight_authenticates_without_publication_and_warm_reads_no_frames() {
    use publication::PublishedHistorySource;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sent.log");
    let mut legacy = SentLog::open(&path, "pw").unwrap();
    legacy.record_durable(&sent(1)).unwrap();
    drop(legacy);
    let original = std::fs::read(&path).unwrap();
    let identity = DeviceIdentity::generate();
    let account = Account::generate();
    let owner = ProfileStorage::open_participant(
        ProfileStorageLease::acquire(dir.path()).unwrap(),
        &identity.public(),
        &account.public(),
        &dir.path().join("messages.log"),
        &path,
        "pw",
    )
    .unwrap();
    assert!(owner.participant_database().is_none());
    assert!(
        PublishedHistorySource::authenticate_legacy_with::<SentEntry>(
            &owner,
            &path,
            "pw",
            SENT,
            b"MTSENT",
            |_| Err(invalid("rejected semantic source"))
        )
        .is_err()
    );
    assert_eq!(std::fs::read(&path).unwrap(), original);

    assert!(
        PublishedHistorySource::authenticate_legacy::<SentEntry>(
            &owner, &path, "wrong", SENT, b"MTSENT"
        )
        .is_err()
    );
    PublishedHistorySource::authenticate_legacy::<SentEntry>(&owner, &path, "pw", SENT, b"MTSENT")
        .unwrap();
    assert!(owner.participant_database().is_none());
    assert_eq!(std::fs::read(&path).unwrap(), original);
    owner.complete_participant("pw", None).unwrap();
    let store = SentStore::from_profile(owner.clone(), &path, "pw").unwrap();
    drop(store);
    crate::storage::record_log::frame_observations::reset();
    PublishedHistorySource::authenticate_legacy::<SentEntry>(&owner, &path, "pw", SENT, b"MTSENT")
        .unwrap();
    assert_eq!(
        crate::storage::record_log::frame_observations::maximum_capacity(),
        0
    );
    std::fs::write(&path, original).unwrap();
    assert!(
        PublishedHistorySource::authenticate_legacy::<SentEntry>(
            &owner, &path, "pw", SENT, b"MTSENT"
        )
        .is_err()
    );
}

#[test]
fn runtime_metadata_account_routes_use_first_envelope_metadata_and_zero_warm_body_reads() {
    let dir = tempfile::tempdir().unwrap();
    let identity = DeviceIdentity::generate();
    let account = Account::generate();
    let owner = profile(dir.path(), &identity, &account);
    let path = dir.path().join("sent.log");
    let mut store = SentStore::from_profile(owner.clone(), &path, "pw").unwrap();
    for n in 0..257 {
        store.record_durable(&sent(n)).unwrap();
    }
    let own = account.account_id();
    let peer = "a".repeat(32);
    let mut row = sent(300);
    row.plaintext =
        crate::node::DmEnvelope::new(own.clone(), peer.clone(), [19; 32], b"body".to_vec())
            .encode();
    store.record_durable(&row).unwrap();
    let mut later = sent(301);
    later.plaintext =
        crate::node::DmEnvelope::new(own.clone(), "b".repeat(32), [20; 32], b"later".to_vec())
            .encode();
    store.record_durable(&later).unwrap();
    let routes = store.account_routes_page(None, 128).unwrap();
    assert_eq!(routes.len(), 1);
    assert_eq!(routes[0].1.as_ref().unwrap().recipient_account, peer);
    assert_eq!(store.body_reads(), 0);
    drop(store);
    drop(owner);
    let owner = profile(dir.path(), &identity, &account);
    let mut store = SentStore::from_profile(owner, &path, "pw").unwrap();
    assert_eq!(store.account_routes_page(None, 128).unwrap(), routes);
    assert_eq!(store.body_reads(), 0);
    let first = store
        .header_scan_page(None, Some(257), TranscriptPageLimit::default())
        .unwrap()
        .rows[0]
        .ordinal;
    assert_eq!(store.remove_ordinals(&[first]).unwrap(), 1);
    let promoted = store.account_routes_page(None, 128).unwrap();
    assert_eq!(
        promoted[0].1.as_ref().unwrap().recipient_account,
        "b".repeat(32)
    );
    let mut cursor = None;
    loop {
        let page = store
            .header_scan_page(None, cursor, TranscriptPageLimit::default())
            .unwrap();
        if page.rows.is_empty() {
            break;
        }
        let ordinals: Vec<_> = page
            .rows
            .iter()
            .filter(|h| h.logical_id.is_some())
            .map(|h| h.ordinal)
            .collect();
        cursor = page.rows.last().map(|h| h.ordinal);
        store.remove_ordinals(&ordinals).unwrap();
    }
    assert!(store.account_routes_page(None, 128).unwrap().is_empty());
    assert_eq!(store.body_reads(), 0);
}

#[test]
fn runtime_metadata_suppressed_receive_installs_exact_evidence_without_a_body() {
    let dir = tempfile::tempdir().unwrap();
    let identity = DeviceIdentity::generate();
    let account = Account::generate();
    let owner = profile(dir.path(), &identity, &account);
    let mut rows =
        ReceivedStore::from_profile(owner.clone(), &dir.path().join("received.log"), "pw").unwrap();
    let mut suppression =
        crate::node::account_suppression::IndexedAccountSuppression::from_profile(
            owner,
            &dir.path().join("account-suppression.log"),
            "pw",
        )
        .unwrap();
    let row = received(71);
    suppression
        .suppress(row.conversation, row.event_id)
        .unwrap();
    rows.record_durable(&row).unwrap();
    assert!(!rows.contains(row.event_id).unwrap());
    assert!(
        rows.processed(row.event_id).unwrap(),
        "an erased signed event must leave exact processing evidence"
    );
    assert_eq!(rows.revision(), 0);
    assert_eq!(rows.body_reads(), 0);
}

#[test]
fn channel_consumed_evidence_is_atomic_and_survives_restart_without_body() {
    let dir = tempfile::tempdir().unwrap();
    let identity = DeviceIdentity::generate();
    let account = Account::generate();
    let owner = profile(dir.path(), &identity, &account);
    let path = dir.path().join("received.log");
    let store = ReceivedStore::from_profile(owner.clone(), &path, "pw").unwrap();
    let id = EventId::new([91; 32]);
    let host = conv(9);
    let result: Result<(), LogError> = owner.database().transaction(|c| {
        ReceivedStore::install_evidence_on(c, host, id)?;
        Err(invalid("injected receiver rollback"))
    });
    assert!(result.is_err());
    assert!(!store.processed(id).unwrap());
    owner
        .database()
        .transaction(|c| ReceivedStore::install_evidence_on(c, host, id))
        .unwrap();
    assert!(store.processed(id).unwrap());
    assert_eq!(store.usage().unwrap().records, 0);
    drop(store);
    drop(owner);
    let store =
        ReceivedStore::from_profile(profile(dir.path(), &identity, &account), &path, "pw").unwrap();
    assert!(store.processed(id).unwrap());
    assert_eq!(store.usage().unwrap().records, 0);
    assert_eq!(store.body_reads(), 0);
}

#[test]
fn warm_metadata_reads_reuse_statements_and_observe_current_rows() {
    use rusqlite::StatementStatus;
    let dir = tempfile::tempdir().unwrap();
    let identity = DeviceIdentity::generate();
    let account = Account::generate();
    let owner = profile(dir.path(), &identity, &account);
    let path = dir.path().join("sent.log");
    let mut writer = SentStore::from_profile(owner.clone(), &path, "pw").unwrap();
    writer.record_durable(&sent(1)).unwrap();
    let repository = TranscriptRepository::open(owner.clone(), &path, "pw", SENT, |_, _, _| {
        panic!("published history must not be imported again")
    })
    .unwrap();
    let mut key = vec![0];
    key.extend(1u64.to_be_bytes());
    owner
        .database()
        .read(|c| {
            c.flush_prepared_statement_cache();
            Ok(())
        })
        .unwrap();
    let before = owner.database().read(|c| Ok(c.total_changes())).unwrap();
    for _ in 0..4 {
        for scope in [None, Some(conv(1)), Some(conv(2))] {
            let page = repository
                .header_scan_page(
                    scope.as_ref(),
                    None,
                    TranscriptPageLimit::new(1, 256).unwrap(),
                )
                .unwrap();
            assert_eq!(page.rows.len(), usize::from(scope != Some(conv(2))));
            owner
                .database()
                .read(|c| {
                    let header =
                        TranscriptRepository::find_header_on(c, SENT, scope.as_ref(), &key)?;
                    assert_eq!(header.is_some(), scope != Some(conv(2)));
                    Ok(())
                })
                .unwrap();
        }
    }
    assert_eq!(repository.body_reads(), 0);
    assert_eq!(
        owner.database().read(|c| Ok(c.total_changes())).unwrap(),
        before
    );
    let runs = owner
        .database()
        .read(|c| {
            let mut runs = Vec::new();
            for scoped in [false, true] {
                let scan = if scoped {
                    &*pages::CONVERSATION_HEADERS_SQL
                } else {
                    &*pages::ALL_HEADERS_SQL
                };
                for sql in [scan.as_str(), header_lookup_sql(scoped)] {
                    runs.push(c.prepare_cached(sql)?.get_status(StatementStatus::Run));
                }
            }
            Ok(runs)
        })
        .unwrap();
    assert_eq!(
        runs,
        [4, 4, 8, 8],
        "warm reads must retain the executed SQLite VMs"
    );
    // Reusing a program must not cache its results or retain old parameter values.
    let mut second = sent(2);
    second.conversation = conv(2);
    writer.record_durable(&second).unwrap();
    let current = repository
        .header_scan_page(
            Some(&conv(2)),
            None,
            TranscriptPageLimit::new(1, 256).unwrap(),
        )
        .unwrap();
    assert_eq!(current.rows.len(), 1);
    assert_eq!(current.rows[0].sequence, 2);
    writer.remove_ordinals(&[current.rows[0].ordinal]).unwrap();
    assert!(
        repository
            .header_scan_page(
                Some(&conv(2)),
                None,
                TranscriptPageLimit::new(1, 256).unwrap()
            )
            .unwrap()
            .rows
            .is_empty()
    );
    owner
        .database()
        .read(|c| {
            c.execute_batch("ALTER TABLE transcript_rows ADD COLUMN cache_recovery_probe INTEGER")?;
            Ok(())
        })
        .unwrap();
    assert_eq!(
        repository
            .header_scan_page(
                Some(&conv(1)),
                None,
                TranscriptPageLimit::new(1, 256).unwrap()
            )
            .unwrap()
            .rows
            .len(),
        1
    );
    assert_eq!(repository.body_reads(), 0);

    let existing = repository
        .header_scan_page(Some(&conv(1)), None, TranscriptPageLimit::default())
        .unwrap()
        .rows[0]
        .ordinal;
    let removed = current.rows[0].ordinal;
    owner
        .database()
        .read(|c| {
            c.flush_prepared_statement_cache();
            Ok(())
        })
        .unwrap();
    for _ in 0..4 {
        let row = repository.row_by_ordinal(existing).unwrap().unwrap();
        assert_eq!(row.header.sequence, 1);
        assert!(repository.row_by_ordinal(removed).unwrap().is_none());
    }
    assert_eq!(repository.body_reads(), 4);
    let ordinal_statement =
        format!("SELECT {HEADER_COLUMNS} FROM transcript_rows WHERE kind=?1 AND ordinal=?2");
    let runs = owner
        .database()
        .read(|c| {
            Ok([
                c.prepare_cached(&ordinal_statement)?
                    .get_status(StatementStatus::Run),
                c.prepare_cached(
                    "SELECT sender,plaintext FROM transcript_bodies WHERE ordinal=?1",
                )?
                .get_status(StatementStatus::Run),
            ])
        })
        .unwrap();
    assert_eq!(runs, [8, 4], "point reads must reuse both SQL programs");
}

#[test]
fn phone_history_rechecks_misses_after_commit_and_schema_failure() {
    let dir = tempfile::tempdir().unwrap();
    let owner = profile(
        dir.path(),
        &DeviceIdentity::generate(),
        &Account::generate(),
    );
    let mut store =
        SentStore::from_profile(owner.clone(), &dir.path().join("sent.log"), "pw").unwrap();
    let keys: Vec<_> = (1..=128).map(conv).collect();
    let runs = |width| {
        owner
            .database()
            .read(|c| {
                Ok(c.prepare_cached(metadata::history_lookup_sql(width))?
                    .reset_status(rusqlite::StatementStatus::Run))
            })
            .unwrap()
    };
    let history = PhoneHistory::new(owner.clone());
    let read = |keys: &[ConversationId]| history.checked_page(|page| page.read(keys));
    let _ = runs(128);
    assert!(read(&keys).unwrap().is_empty());
    assert_eq!(runs(128), 1);
    for _ in 0..7 {
        assert!(read(&keys).unwrap().is_empty());
    }
    assert_eq!(
        runs(128),
        0,
        "an unchanged phone refresh must not repeat the index query"
    );
    let passes = std::cell::Cell::new(0);
    let current = history
        .checked_page(|page| -> Result<_, LogError> {
            passes.set(passes.get() + 1);
            let result = page.read(&keys)?;
            if passes.get() == 1 {
                assert!(result.is_empty());
                store.record_durable(&sent(1)).unwrap();
            }
            Ok(result)
        })
        .unwrap();
    assert_eq!(
        passes.get(),
        2,
        "discard the provisional negative page once"
    );
    assert_eq!(current, std::collections::HashSet::from([conv(1)]));
    assert_eq!(runs(128), 1);
    // The replay learned 127 misses. Only the positive key needs a new probe.
    let _ = runs(1);
    assert_eq!(
        read(&keys).unwrap(),
        std::collections::HashSet::from([conv(1)])
    );
    assert_eq!(runs(1), 1);
    assert_eq!(runs(128), 0);
    assert!(read(&keys[1..]).unwrap().is_empty());
    assert_eq!(runs(1), 0);
    assert_eq!(runs(128), 0);
    owner
        .database()
        .transaction(|c| {
            c.execute_batch(
                "ALTER TABLE transcript_conversations RENAME TO unavailable_conversations",
            )?;
            Ok(())
        })
        .unwrap();
    assert!(history.checked_page(|page| page.read(&keys[1..])).is_err());
    assert!(read(&keys[1..]).is_err());
    owner
        .database()
        .transaction(|c| {
            c.execute_batch(
                "ALTER TABLE unavailable_conversations RENAME TO transcript_conversations",
            )?;
            Ok(())
        })
        .unwrap();
    assert!(
        history
            .checked_page(|page| page.read(&keys[1..]))
            .unwrap()
            .is_empty()
    );
    assert!(
        history
            .checked_page(|page| page.read(&[conv(2); 129]))
            .is_err()
    );
    assert!(read(&[conv(2); 129]).is_err());

    // A commit already visible before selection must not cause a second
    // traversal of the directory. Only a racing change needs a retry.
    store
        .record_durable(&SentEntry {
            conversation: conv(2),
            ..sent(2)
        })
        .unwrap();
    passes.set(0);
    let current = history
        .checked_page(|page| {
            passes.set(passes.get() + 1);
            page.read(&keys[1..])
        })
        .unwrap();
    assert_eq!(passes.get(), 1);
    assert_eq!(current, std::collections::HashSet::from([conv(2)]));
}

fn phone_miss_keys() -> Vec<ConversationId> {
    (0..1024_u32)
        .map(|n| {
            let mut bytes = [0; 32];
            bytes[..4].copy_from_slice(&n.to_le_bytes());
            ConversationId::new(bytes)
        })
        .collect()
}

#[test]
fn phone_history_sparse_page_avoids_rebinding_every_absent_batch() {
    use crate::storage::database::observations::READ_GUARDS;
    let dir = tempfile::tempdir().unwrap();
    let owner = profile(
        dir.path(),
        &DeviceIdentity::generate(),
        &Account::generate(),
    );
    let mut store =
        SentStore::from_profile(owner.clone(), &dir.path().join("sent.log"), "pw").unwrap();
    store.record_durable(&sent(1)).unwrap();
    let history = PhoneHistory::new(owner.clone());
    let keys = phone_miss_keys();
    let runs = || {
        owner
            .database()
            .read(|c| {
                Ok(c.prepare_cached(metadata::history_lookup_sql(128))?
                    .reset_status(rusqlite::StatementStatus::Run))
            })
            .unwrap()
    };
    let refresh = || {
        let _ = runs();
        let before = READ_GUARDS.get();
        history
            .checked_page(|page| -> Result<(), LogError> {
                for batch in keys.chunks(128) {
                    assert!(page.read(batch)?.is_empty());
                }
                Ok(())
            })
            .unwrap();
        (READ_GUARDS.get() - before, runs())
    };
    let cold = refresh();
    let warm = refresh();
    eprintln!("sparse phone history (guards, exact lookups) cold={cold:?}, warm={warm:?}");
    assert_eq!(cold, (4, 2));
    assert_eq!(warm, (1, 0));
}

#[test]
fn phone_history_sparse_page_survives_unrelated_writes_without_replaying_batches() {
    use crate::storage::database::observations::READ_GUARDS;
    let dir = tempfile::tempdir().unwrap();
    let owner = profile(
        dir.path(),
        &DeviceIdentity::generate(),
        &Account::generate(),
    );
    let mut store =
        SentStore::from_profile(owner.clone(), &dir.path().join("sent.log"), "pw").unwrap();
    store.record_durable(&sent(1)).unwrap();
    let history = PhoneHistory::new(owner.clone());
    let keys: Vec<_> = (0..12_544_u32)
        .map(|n| {
            let mut id = [0; 32];
            id[..4].copy_from_slice(&n.to_le_bytes());
            ConversationId::new(id)
        })
        .collect();
    let mut passes = 0;
    let before = READ_GUARDS.get();
    history
        .checked_page(|page| -> Result<(), LogError> {
            passes += 1;
            for (i, batch) in keys.chunks(128).enumerate() {
                assert!(page.read(batch)?.is_empty());
                if passes == 1 && matches!(i, 3 | 65) {
                    owner.database().transaction(|c| {
                        c.execute(
                            "UPDATE transcript_conversations SET revision=revision+1",
                            [],
                        )?;
                        Ok(())
                    })?;
                }
            }
            Ok(())
        })
        .unwrap();
    let guards = READ_GUARDS.get() - before;
    assert_eq!((passes, guards), (1, 4));
}

#[test]
fn phone_history_rejects_same_prefix_replacement_during_page() {
    let dir = tempfile::tempdir().unwrap();
    let owner = profile(
        dir.path(),
        &DeviceIdentity::generate(),
        &Account::generate(),
    );
    let _store =
        SentStore::from_profile(owner.clone(), &dir.path().join("sent.log"), "pw").unwrap();
    let keys = phone_miss_keys();
    let replacement = keys[319];
    let mut prior = *replacement.as_bytes();
    prior[31] ^= 1;
    // A cleared conversation still qualifies. Replacing it preserves both
    // the cardinality and every four-byte prefix in the sampled index.
    owner.database().transaction(|c| {
        c.execute(
            "INSERT INTO transcript_conversations(kind,conversation,record_count,body_bytes,revision) VALUES(?1,?2,0,0,1)",
            params![SENT, prior.as_slice()],
        )?;
        Ok(())
    }).unwrap();
    let history = PhoneHistory::new(owner.clone());
    let mut passes = 0;
    let found = history
        .checked_page(|page| -> Result<_, LogError> {
            passes += 1;
            assert!(page.read(&keys[..128])?.is_empty());
            assert!(page.read(&keys[128..256])?.is_empty());
            let matches = page.read(&keys[256..320])?;
            if passes == 1 {
                assert!(matches.is_empty());
                owner.database().transaction(|c| {
                    c.execute(
                        "UPDATE transcript_conversations SET conversation=?1 WHERE kind=?2",
                        params![replacement.as_bytes().as_slice(), SENT],
                    )?;
                    Ok(())
                })?;
            }
            Ok(matches)
        })
        .unwrap();
    assert_eq!(passes, 2);
    assert_eq!(found, std::collections::HashSet::from([replacement]));
}

#[test]
fn phone_history_sparse_index_checks_possible_hits_and_rejects_late_changes() {
    let dir = tempfile::tempdir().unwrap();
    let owner = profile(
        dir.path(),
        &DeviceIdentity::generate(),
        &Account::generate(),
    );
    let mut store =
        SentStore::from_profile(owner.clone(), &dir.path().join("sent.log"), "pw").unwrap();
    store.record_durable(&sent(1)).unwrap();
    let history = PhoneHistory::new(owner.clone());
    let read_runs = |sql: &str| {
        owner
            .database()
            .read(|c| {
                Ok(c.prepare_cached(sql)?
                    .reset_status(rusqlite::StatementStatus::Run))
            })
            .unwrap()
    };
    let _ = read_runs(metadata::PHONE_HISTORY_KEYS);
    let _ = read_runs(metadata::history_lookup_sql(2));
    let passes = std::cell::Cell::new(0);
    let mut collision = [1; 32];
    collision[31] = 2;
    let mixed = [conv(1), ConversationId::new(collision)];
    let keys = phone_miss_keys();
    let result = history
        .checked_page(|page| -> Result<_, LogError> {
            passes.set(passes.get() + 1);
            for batch in keys[..512].chunks(128) {
                assert!(page.read(batch)?.is_empty());
            }
            assert_eq!(
                page.read(&mixed)?,
                std::collections::HashSet::from([conv(1)])
            );
            let latest = page.read(&[conv(2)])?;
            if passes.get() == 1 {
                assert!(latest.is_empty());
                assert_eq!(read_runs(metadata::PHONE_HISTORY_KEYS), 1);
                assert_eq!(read_runs(metadata::history_lookup_sql(2)), 1);
                store
                    .record_durable(&SentEntry {
                        conversation: conv(2),
                        ..sent(2)
                    })
                    .unwrap();
            }
            Ok(latest)
        })
        .unwrap();
    assert_eq!(passes.get(), 2);
    assert_eq!(result, std::collections::HashSet::from([conv(2)]));
    assert_eq!(
        read_runs(metadata::PHONE_HISTORY_KEYS),
        1,
        "one comparison at validation and no sample on the fallback"
    );
}

#[test]
fn phone_history_final_sample_is_checked_even_without_a_following_batch() {
    let dir = tempfile::tempdir().unwrap();
    let owner = profile(
        dir.path(),
        &DeviceIdentity::generate(),
        &Account::generate(),
    );
    let mut store =
        SentStore::from_profile(owner.clone(), &dir.path().join("sent.log"), "pw").unwrap();
    let history = PhoneHistory::new(owner.clone());
    let mut keys = phone_miss_keys();
    keys[319] = conv(1);
    let mut passes = 0;
    let result = history
        .checked_page(|page| -> Result<_, LogError> {
            passes += 1;
            assert!(page.read(&keys[..128])?.is_empty());
            assert!(page.read(&keys[128..256])?.is_empty());
            let tail = page.read(&keys[256..320])?;
            if passes == 1 {
                assert!(tail.is_empty());
                store.record_durable(&sent(1)).unwrap();
            }
            Ok(tail)
        })
        .unwrap();
    assert_eq!(passes, 2);
    assert_eq!(result, std::collections::HashSet::from([conv(1)]));
}

#[test]
fn phone_history_full_index_sample_never_hides_the_tail() {
    let dir = tempfile::tempdir().unwrap();
    let owner = profile(
        dir.path(),
        &DeviceIdentity::generate(),
        &Account::generate(),
    );
    let _store =
        SentStore::from_profile(owner.clone(), &dir.path().join("sent.log"), "pw").unwrap();
    // Cleared conversations still count. Keep the positive key past LIMIT.
    owner.database().transaction(|c| {
        let mut put = c.prepare(
            "INSERT INTO transcript_conversations(kind,conversation,record_count,body_bytes,revision) VALUES(?1,?2,0,0,1)"
        )?;
        for i in 1..=129 {
            put.execute(params![SENT,conv(i).as_bytes().as_slice()])?;
        }
        Ok(())
    }).unwrap();
    let keys = phone_miss_keys();
    let history = PhoneHistory::new(owner.clone());
    let result = history
        .checked_page(|page| -> Result<_, LogError> {
            for batch in keys.chunks(128) {
                assert!(page.read(batch)?.is_empty());
            }
            page.read(&[conv(129)])
        })
        .unwrap();
    assert_eq!(result, std::collections::HashSet::from([conv(129)]));
    owner
        .database()
        .read(|c| {
            let stmt = c.prepare_cached(metadata::PHONE_HISTORY_KEYS)?;
            assert_eq!(stmt.reset_status(rusqlite::StatementStatus::Run), 1);
            assert_eq!(
                stmt.reset_status(rusqlite::StatementStatus::FullscanStep),
                0
            );
            assert_eq!(stmt.reset_status(rusqlite::StatementStatus::Sort), 0);
            Ok(())
        })
        .unwrap();
}

#[test]
fn phone_history_bounds_negative_keys_across_sparse_pages() {
    let dir = tempfile::tempdir().unwrap();
    let owner = profile(
        dir.path(),
        &DeviceIdentity::generate(),
        &Account::generate(),
    );
    let _store =
        SentStore::from_profile(owner.clone(), &dir.path().join("sent.log"), "pw").unwrap();
    let history = PhoneHistory::new(owner.clone());
    let runs = || {
        owner
            .database()
            .read(|c| {
                Ok(c.prepare_cached(metadata::history_lookup_sql(128))?
                    .reset_status(rusqlite::StatementStatus::Run))
            })
            .unwrap()
    };
    let keys: Vec<_> = (0..8320_u64)
        .map(|n| {
            let mut id = [0; 32];
            id[..8].copy_from_slice(&n.to_le_bytes());
            ConversationId::new(id)
        })
        .collect();
    let _ = runs();
    let (batches, remainder) = keys.as_chunks::<128>();
    assert!(remainder.is_empty());
    for batch in batches {
        assert!(
            history
                .checked_page(|page| page.read(batch))
                .unwrap()
                .is_empty()
        );
    }
    assert_eq!(runs(), 65);
    for batch in batches {
        assert!(
            history
                .checked_page(|page| page.read(batch))
                .unwrap()
                .is_empty()
        );
    }
    assert_eq!(runs(), 1, "the 65th batch exceeds the bounded memo");
    // Another gateway has no shared answers, even for the same profile.
    let fresh = PhoneHistory::new(owner.clone());
    assert!(
        fresh
            .checked_page(|page| page.read(&keys[..128]))
            .unwrap()
            .is_empty()
    );
    assert_eq!(runs(), 1);
}

#[test]
fn ever_history_roster_sample_rejects_stale_exclusions() {
    let dir = tempfile::tempdir().unwrap();
    let owner = profile(
        dir.path(),
        &DeviceIdentity::generate(),
        &Account::generate(),
    );
    let mut store =
        SentStore::from_profile(owner.clone(), &dir.path().join("sent.log"), "pw").unwrap();
    let sample = || HistoryPrefixes::for_roster(&owner).unwrap();
    let empty = sample().unwrap();
    assert!(empty.is_empty());
    assert!(!empty.may_contain(&conv(1)));
    store.record_durable(&sent(1)).unwrap();
    assert!(!empty.still_current(&owner).unwrap());

    let mut bytes = [1; 32];
    bytes[31] = 2;
    let collision = ConversationId::new(bytes);
    let current = sample().unwrap();
    assert!(current.may_contain(&conv(1)));
    assert!(current.may_contain(&collision));
    assert_eq!(
        ever_history_conversations(&owner, &[collision, conv(1)]).unwrap(),
        std::collections::HashSet::from([conv(1)])
    );
    assert!(current.still_current(&owner).unwrap());
    // A full sample cannot prove absence, even at the exact row limit.
    owner.database().transaction(|c| {
        let mut put = c.prepare(
            "INSERT INTO transcript_conversations(kind,conversation,record_count,body_bytes,revision) VALUES(?1,?2,0,0,1)"
        )?;
        for i in 2..=128 {
            put.execute(params![SENT,conv(i).as_bytes().as_slice()])?;
        }
        Ok(())
    }).unwrap();
    assert!(sample().is_none());
}

#[test]
fn ever_history_batches_reuse_plans_without_reusing_keys_or_answers() {
    let dir = tempfile::tempdir().unwrap();
    let owner = profile(
        dir.path(),
        &DeviceIdentity::generate(),
        &Account::generate(),
    );
    let mut sent_store =
        SentStore::from_profile(owner.clone(), &dir.path().join("sent.log"), "pw").unwrap();
    let mut received_store =
        ReceivedStore::from_profile(owner.clone(), &dir.path().join("received.log"), "pw").unwrap();
    let read = |keys: &[ConversationId]| ever_history_conversations(&owner, keys).unwrap();
    assert!(read(&[]).is_empty());
    assert!(read(&[conv(1)]).is_empty());
    sent_store.record_durable(&sent(1)).unwrap();
    received_store.record_durable(&received(2)).unwrap();
    let expected = std::collections::HashSet::from([conv(1)]);
    assert_eq!(read(&[conv(1)]), expected);
    let mut keys = [conv(2); 128];
    keys[127] = conv(1);
    let runs = || {
        owner
            .database()
            .read(|c| {
                Ok(c.prepare_cached(metadata::history_lookup_sql(128))?
                    .reset_status(rusqlite::StatementStatus::Run))
            })
            .unwrap()
    };
    let _ = runs();
    assert_eq!(read(&keys), expected);
    assert!(read(&keys[..65]).is_empty());
    assert_eq!(read(&keys), expected);
    assert_eq!(runs(), 3, "one cached statement serves both widths");
    owner
        .database()
        .read(|c| {
            let mut plan = c.prepare(&format!(
                "EXPLAIN QUERY PLAN {}",
                metadata::history_lookup_sql(128)
            ))?;
            let details = plan
                .query_map(
                    rusqlite::params_from_iter(keys.iter().map(|id| id.as_bytes().as_slice())),
                    |row| row.get::<_, String>(3),
                )?
                .collect::<Result<Vec<_>, _>>()?;
            assert!(
                details
                    .iter()
                    .any(|line| line.contains("SEARCH transcript_conversations")
                        && line.contains("kind=?")
                        && line.contains("conversation=?")),
                "{details:?}"
            );
            assert!(
                !details.iter().any(|line| line.contains("TEMP B-TREE")),
                "{details:?}"
            );
            Ok(())
        })
        .unwrap();
    for n in 1..=128 {
        assert!(read(&[conv(2); 128][..n]).is_empty());
    }
}

#[test]
fn ever_history_metadata_survives_clear_for_sent_received_and_files() {
    let dir = tempfile::tempdir().unwrap();
    let identity = DeviceIdentity::generate();
    let account = Account::generate();
    let owner = profile(dir.path(), &identity, &account);
    let mut sent =
        SentStore::from_profile(owner.clone(), &dir.path().join("sent.log"), "pw").unwrap();
    let mut received =
        ReceivedStore::from_profile(owner.clone(), &dir.path().join("received.log"), "pw").unwrap();
    let mut files = ReceivedStore::file_cards_from_profile(
        owner.clone(),
        &dir.path().join("received_files.log"),
        "pw",
    )
    .unwrap();
    assert!(
        ever_history_conversations(&owner, &[conv(1), conv(2), conv(3)])
            .unwrap()
            .is_empty()
    );
    sent.record_durable(&super::tests::sent(1)).unwrap();
    let mut row = super::tests::received(2);
    row.conversation = conv(2);
    received.record_durable(&row).unwrap();
    row.conversation = conv(3);
    files.record_durable(&row).unwrap();
    let reads = (sent.body_reads(), received.body_reads(), files.body_reads());
    assert_eq!(
        ever_history_conversations(&owner, &[conv(1), conv(2), conv(3)])
            .unwrap()
            .len(),
        3
    );
    assert_eq!(
        (sent.body_reads(), received.body_reads(), files.body_reads()),
        reads
    );
    sent.remove_where(|_| true).unwrap();
    received.remove_where(|_| true).unwrap();
    files.remove_where(|_| true).unwrap();
    drop((sent, received, files));
    drop(owner);
    let owner = profile(dir.path(), &identity, &account);
    let result = ever_history_conversations(&owner, &[conv(1), conv(2), conv(3), conv(4)]).unwrap();
    assert_eq!(result.len(), 3);
    assert!(!result.contains(&conv(4)));
    assert!(ever_history_conversations(&owner, &[conv(1); 129]).is_err());
    owner
        .database()
        .transaction(|connection| {
            connection.execute_batch(
                "ALTER TABLE transcript_conversations RENAME TO unavailable_conversations",
            )?;
            Ok(())
        })
        .unwrap();
    assert!(
        ever_history_conversations(&owner, &[conv(1)]).is_err(),
        "unavailable history metadata must not become false absence"
    );
    owner
        .database()
        .transaction(|connection| {
            connection.execute_batch(
                "ALTER TABLE unavailable_conversations RENAME TO transcript_conversations",
            )?;
            Ok(())
        })
        .unwrap();
    assert!(
        ever_history_conversations(&owner, &[conv(1)])
            .unwrap()
            .contains(&conv(1))
    );
}

#[test]
fn event_mark_pages_rebind_keys_and_recheck_each_owner() {
    use crate::node::{account_suppression::IndexedAccountSuppression, recall::IndexedRecallLog};
    use rusqlite::StatementStatus::Run;

    let dir = tempfile::tempdir().unwrap();
    let owner = profile(
        dir.path(),
        &DeviceIdentity::generate(),
        &Account::generate(),
    );
    let mut deleted = IndexedAccountSuppression::from_profile(
        owner.clone(),
        &dir.path().join("account-suppression.log"),
        "pw",
    )
    .unwrap();
    let mut recalled =
        IndexedRecallLog::from_profile(owner.clone(), &dir.path().join("recalls.log"), "pw")
            .unwrap();
    let a = EventId::new([4; 32]);
    let b = EventId::new([5; 32]);
    let host = conv(1);
    let keys = [a, b, a, b];
    let site = || {
        crate::storage::work_summary::LAST_SITE
            .take()
            .unwrap()
            .file()
    };
    assert!(deleted.contains_page(host, &[]).unwrap().is_empty());
    assert!(matches!(
        recalled.contains_page(host, &[b; MAX_PAGE_ROWS + 1]),
        Err(LogError::InvalidPageBudget)
    ));
    deleted.suppress(host, a).unwrap();
    recalled.record(host, b, 1).unwrap();
    assert_eq!(
        deleted.contains_page(host, &keys).unwrap(),
        [true, false, true, false]
    );
    assert!(site().ends_with("account_suppression.rs"));
    assert_eq!(
        recalled.contains_page(host, &keys).unwrap(),
        [false, true, false, true]
    );
    assert!(site().replace('\\', "/").ends_with("recall/indexed.rs"));
    assert_eq!(
        deleted.contains_page(conv(2), &keys[..3]).unwrap(),
        [false; 3]
    );
    assert_eq!(
        recalled.contains_page(host, &[b, b, a]).unwrap(),
        [true, true, false]
    );
    // Three and four keys must use the same statement exactly once per page.
    owner
        .database()
        .read(|c| {
            for (table, key) in [("transcript_suppression", "id"), ("recall_marks", "target")] {
                let columns = (2..=5)
                    .map(|slot| {
                        format!(
                            "EXISTS(SELECT 1 FROM {table} WHERE conversation=?1 AND {key}=?{slot})"
                        )
                    })
                    .collect::<Vec<_>>();
                let statement = c.prepare_cached(&format!("SELECT {}", columns.join(",")))?;
                assert_eq!(statement.get_status(Run), 2);
            }
            Ok(())
        })
        .unwrap();
    recalled.record(host, a, 2).unwrap();
    assert_eq!(recalled.contains_page(host, &keys).unwrap(), [true; 4]);
    assert_eq!(
        deleted.contains_page(host, &[b; MAX_PAGE_ROWS]).unwrap(),
        vec![false; MAX_PAGE_ROWS]
    );
    deleted.suppress(host, b).unwrap();
    assert_eq!(
        deleted.contains_page(host, &[b; MAX_PAGE_ROWS]).unwrap(),
        vec![true; MAX_PAGE_ROWS]
    );
}
