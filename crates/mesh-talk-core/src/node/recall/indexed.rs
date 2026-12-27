//! Exact device-local recall facts. They remain independently published history
//! authority and never expire when their message body is erased.
use super::{RECALL_LOG_MAGIC, RecallMark};
use crate::node::transcript_repository::{RECALL_MARKS, publication::PublishedHistorySource};
use crate::{
    eventlog::{
        LogError,
        event::{ConversationId, EventId},
    },
    storage::{
        profile::{context::ProfileStorage, manifest},
        record_log::EncryptedRecordLog,
    },
};
use rusqlite::{Connection, OptionalExtension, params};
use std::{path::Path, sync::Arc};
const SCHEMA: &str = "CREATE TABLE recall_marks(conversation BLOB NOT NULL CHECK(length(conversation)=32),target BLOB NOT NULL CHECK(length(target)=32),clock BLOB NOT NULL CHECK(length(clock)=8),PRIMARY KEY(conversation,target)) WITHOUT ROWID;";
const WITHDRAWALS: &str = "
CREATE TABLE plain_recall_dispatch(file BLOB PRIMARY KEY CHECK(length(file)=32),expiry INTEGER NOT NULL) WITHOUT ROWID;
CREATE INDEX plain_recall_dispatch_expiry ON plain_recall_dispatch(expiry,file);
CREATE TABLE plain_recall_receipts(file BLOB NOT NULL REFERENCES plain_recall_dispatch(file) ON DELETE CASCADE,relay BLOB NOT NULL CHECK(length(relay)=32),PRIMARY KEY(file,relay)) WITHOUT ROWID;
";
pub(crate) struct IndexedRecallLog {
    source: PublishedHistorySource,
    revision: u64,
}
impl IndexedRecallLog {
    pub(crate) fn from_profile(
        profile: Arc<ProfileStorage>,
        path: &Path,
        password: &str,
    ) -> Result<Self, LogError> {
        profile.database().transaction(|c| {
            let registry: bool = c.query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='transcript_sources')",
                [],
                |r| r.get(0),
            )?;
            let imported = registry
                && c.query_row(
                    "SELECT EXISTS(SELECT 1 FROM transcript_sources WHERE kind=?1)",
                    [RECALL_MARKS],
                    |r| r.get::<_, bool>(0),
                )?;
            let present: bool = c.query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='recall_marks')",
                [],
                |r| r.get(0),
            )?;
            if !present && !imported {
                c.execute_batch(SCHEMA)?;
            }
            let withdrawals: bool = c.query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='plain_recall_dispatch')",
                [],
                |row| row.get(0),
            )?;
            if !withdrawals {
                c.execute_batch(WITHDRAWALS)?;
            }
            super::policy::initialize(c)?;
            manifest::validate_ddl(c, SCHEMA)?;
            manifest::validate_ddl(c, WITHDRAWALS)
        })?;
        let source = PublishedHistorySource::open(
            profile,
            path,
            password,
            RECALL_MARKS,
            |c, path, password| {
                let log = EncryptedRecordLog::<RecallMark>::open_with_visitor(
                    path,
                    password,
                    RECALL_LOG_MAGIC,
                    |mark| Self::install_on(c, &mark).map(|_| ()),
                )?;
                log.sync()
            },
        )?;
        let revision = source.profile().database().read(|c| {
            c.query_row(
                "SELECT revision FROM transcript_sources WHERE kind=?1",
                [RECALL_MARKS],
                |r| r.get::<_, i64>(0),
            )?
            .try_into()
            .map_err(|_| LogError::CorruptFile("invalid history counter".into()))
        })?;
        Ok(Self { source, revision })
    }
    pub(crate) fn install_on(c: &Connection, mark: &RecallMark) -> Result<bool, LogError> {
        let inserted = c.execute(
            "INSERT OR IGNORE INTO recall_marks VALUES(?1,?2,?3)",
            params![
                mark.conversation.as_bytes().as_slice(),
                mark.target.as_bytes().as_slice(),
                mark.wall_clock.to_be_bytes().as_slice()
            ],
        )? != 0;
        if inserted {
            c.execute("UPDATE transcript_sources SET record_count=record_count+1,revision=revision+1 WHERE kind=?1",[RECALL_MARKS])?;
        }
        Ok(inserted)
    }
    pub(crate) fn check_write(&self) -> Result<(), LogError> {
        self.source.check_write()
    }
    pub(crate) fn note_committed(&mut self, inserted: usize) {
        self.revision = self.revision.saturating_add(inserted as u64);
    }
    pub(crate) fn record(
        &mut self,
        conversation: ConversationId,
        target: EventId,
        wall_clock: u64,
    ) -> Result<(), LogError> {
        self.source.check_write()?;
        let inserted = self.source.profile().database().transaction(|c| {
            Self::install_on(
                c,
                &RecallMark {
                    conversation,
                    target,
                    wall_clock,
                },
            )
        })?;
        self.revision += u64::from(inserted);
        Ok(())
    }

    pub(crate) fn record_owned(
        &mut self,
        conversation: ConversationId,
        target: EventId,
        wall_clock: u64,
    ) -> Result<(), LogError> {
        self.source.check_write()?;
        let inserted = self.source.profile().database().transaction(|c| {
            let inserted = Self::install_on(c, &RecallMark { conversation, target, wall_clock })?;
            let body: Option<Vec<u8>> = c.prepare_cached(
                "SELECT b.plaintext FROM transcript_rows r JOIN transcript_bodies b ON b.ordinal=r.ordinal WHERE r.kind=?1 AND r.conversation=?2 AND r.row_key=?3",
            )?.query_row(
                params![crate::node::transcript_repository::FILES, conversation.as_bytes().as_slice(), target.as_bytes().as_slice()],
                |row| row.get(0),
            ).optional()?;
            if let Some(body) = body
                && let Some(manifest) = crate::node::files::validated_manifest(&body)
                    .filter(|value| value.uses_verified_ranges())
            {
                let horizon = wall_clock.saturating_add(crate::postoffice::plain_custody::MAX_AGE_MS);
                let expiry = crate::expiry::deadline(&body).map_or(horizon, |deadline| deadline.min(horizon));
                if expiry > crate::node::node::now_millis() {
                    let expiry = i64::try_from(expiry).map_err(|_| LogError::RepositoryCounterExhausted)?;
                    c.execute(
                        "INSERT OR IGNORE INTO plain_recall_dispatch VALUES(?1,?2)",
                        params![manifest.file_conv().as_bytes().as_slice(), expiry],
                    )?;
                }
            }
            Ok(inserted)
        })?;
        self.note_committed(usize::from(inserted));
        Ok(())
    }

    pub(super) fn withdrawals_for(
        &self,
        relay: &[u8; 32],
        now: u64,
    ) -> Result<Vec<(ConversationId, u64)>, LogError> {
        let now = i64::try_from(now).map_err(|_| LogError::RepositoryCounterExhausted)?;
        self.source.profile().database().read(|c| {
            let mut statement = c.prepare_cached(
                "SELECT d.file,d.expiry FROM plain_recall_dispatch d WHERE d.expiry>?1 AND NOT EXISTS(SELECT 1 FROM plain_recall_receipts a WHERE a.file=d.file AND a.relay=?2) ORDER BY d.expiry,d.file LIMIT 8",
            )?;
            let mut rows = statement.query(params![now, relay.as_slice()])?;
            let mut pending = Vec::new();
            while let Some(row) = rows.next()? {
                let file: Vec<u8> = row.get(0)?;
                let expiry: i64 = row.get(1)?;
                pending.push((
                    ConversationId::new(file.try_into().map_err(|_| LogError::CorruptFile("invalid plain recall file".into()))?),
                    u64::try_from(expiry).map_err(|_| LogError::CorruptFile("invalid plain recall expiry".into()))?,
                ));
            }
            Ok(pending)
        })
    }

    pub(super) fn acknowledge_withdrawal(
        &self,
        file: ConversationId,
        relay: &[u8; 32],
    ) -> Result<(), LogError> {
        self.source.profile().database().transaction(|c| {
            c.execute(
                "INSERT OR IGNORE INTO plain_recall_receipts SELECT file,?2 FROM plain_recall_dispatch WHERE file=?1",
                params![file.as_bytes().as_slice(), relay.as_slice()],
            )?;
            Ok(())
        })
    }

    /// Return whether any live notice can require a relay lookup. The recall
    /// owner serializes insertion with this observation and wakes the worker
    /// after a later commit. Never assume a live notice lacks a receipt.
    pub(super) fn prepare_withdrawals(&self, now: u64) -> Result<bool, LogError> {
        let now = i64::try_from(now).map_err(|_| LogError::RepositoryCounterExhausted)?;
        let database = self.source.profile().database();
        let (expired, live): (bool, bool) = database.read(|c| {
            Ok(c.prepare_cached(
                "SELECT EXISTS(SELECT 1 FROM plain_recall_dispatch WHERE expiry<=?1),
                        EXISTS(SELECT 1 FROM plain_recall_dispatch WHERE expiry>?1)",
            )?
            .query_row([now], |row| Ok((row.get(0)?, row.get(1)?)))?)
        })?;
        if expired {
            database.transaction(|c| {
                c.execute(
                    "DELETE FROM plain_recall_dispatch WHERE file IN (SELECT file FROM plain_recall_dispatch WHERE expiry<=?1 ORDER BY expiry,file LIMIT 16)",
                    [now],
                )?;
                Ok(())
            })?;
        }
        Ok(live)
    }
    pub(crate) fn contains(
        &self,
        conversation: ConversationId,
        id: EventId,
    ) -> Result<bool, LogError> {
        self.source
            .profile()
            .database()
            .read(|c| Self::contains_on(c, conversation, id))
    }
    fn contains_on(
        c: &Connection,
        conversation: ConversationId,
        id: EventId,
    ) -> Result<bool, LogError> {
        Ok(c.prepare_cached(
            "SELECT EXISTS(SELECT 1 FROM recall_marks WHERE conversation=?1 AND target=?2)",
        )?
        .query_row(
            rusqlite::params![conversation.as_bytes().as_slice(), id.as_bytes().as_slice()],
            |r| r.get(0),
        )?)
    }
    pub(in crate::node) fn contains_page(
        &self,
        conversation: ConversationId,
        ids: &[EventId],
    ) -> Result<Vec<bool>, LogError> {
        if ids.len() > crate::node::transcript_repository::MAX_PAGE_ROWS {
            return Err(LogError::InvalidPageBudget);
        }
        self.source.profile().database().read(|c| {
            ids.iter()
                .map(|&id| Self::contains_on(c, conversation, id))
                .collect()
        })
    }
    pub(crate) fn mark(
        &self,
        conversation: ConversationId,
        target: EventId,
    ) -> Result<Option<RecallMark>, LogError> {
        self.source.profile().database().read(|c| {
            let clock: Option<Vec<u8>> = c
                .query_row(
                    "SELECT clock FROM recall_marks WHERE conversation=?1 AND target=?2",
                    params![
                        conversation.as_bytes().as_slice(),
                        target.as_bytes().as_slice()
                    ],
                    |r| r.get(0),
                )
                .optional()?;
            clock
                .map(|clock| {
                    Ok(RecallMark {
                        conversation,
                        target,
                        wall_clock: u64::from_be_bytes(
                            clock.try_into().map_err(|_| {
                                LogError::CorruptFile("invalid recall clock".into())
                            })?,
                        ),
                    })
                })
                .transpose()
        })
    }
    pub(crate) fn revision(&self) -> u64 {
        self.revision
    }
    #[cfg(test)]
    pub(crate) fn len(&self) -> Result<u64, LogError> {
        self.source.profile().database().read(|c| {
            c.query_row(
                "SELECT record_count FROM transcript_sources WHERE kind=?1",
                [RECALL_MARKS],
                |r| r.get::<_, i64>(0),
            )?
            .try_into()
            .map_err(|_| LogError::CorruptFile("invalid history counter".into()))
        })
    }
    pub(crate) fn page(
        &self,
        conversation: Option<ConversationId>,
        after: Option<(ConversationId, EventId)>,
        limit: usize,
    ) -> Result<Vec<RecallMark>, LogError> {
        if !(1..=128).contains(&limit) {
            return Err(LogError::InvalidPageBudget);
        }
        self.source.profile().database().read(|c|{
            let scope=if conversation.is_some(){"conversation=?1 AND "}else{""};
            let query=format!("SELECT conversation,target,clock FROM recall_marks WHERE {scope}(conversation,target)>(?2,?3) ORDER BY conversation,target LIMIT ?4");
            let mut statement=c.prepare(&query)?;
            let mut rows=statement.query(params![conversation.map(|v|v.as_bytes().to_vec()),after.map_or(Vec::new(),|v|v.0.as_bytes().to_vec()),after.map_or(Vec::new(),|v|v.1.as_bytes().to_vec()),limit as i64])?;
            let mut result=Vec::new();
            while let Some(row)=rows.next()? {
                let bytes=|column|->Result<[u8;32],LogError>{row.get_ref(column)?.as_blob().map_err(|_|LogError::CorruptFile("invalid recall identifier".into()))?.try_into().map_err(|_|LogError::CorruptFile("invalid recall identifier width".into()))};
                let clock:[u8;8]=row.get_ref(2)?.as_blob().map_err(|_|LogError::CorruptFile("invalid recall clock".into()))?.try_into().map_err(|_|LogError::CorruptFile("invalid recall clock width".into()))?;
                result.push(RecallMark{conversation:ConversationId::new(bytes(0)?),target:EventId::new(bytes(1)?),wall_clock:u64::from_be_bytes(clock)});
            }Ok(result)
        })
    }
}

#[cfg(test)]
impl IndexedRecallLog {
    pub(crate) fn targets(&self, conversation: &ConversationId) -> Vec<EventId> {
        let mut cursor = None;
        let mut result = Vec::new();
        loop {
            let page = self
                .page(Some(*conversation), cursor, 128)
                .expect("fixture recall marks");
            if page.is_empty() {
                return result;
            }
            cursor = page.last().map(|m| (m.conversation, m.target));
            result.extend(page.into_iter().map(|m| m.target));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::identity::{account::Account, device::DeviceIdentity};
    use crate::storage::profile::ProfileStorageLease;
    #[test]
    fn withdrawal_turn_skips_empty_and_expired_queues_but_checks_live_relay_receipts() {
        let dir = tempfile::tempdir().unwrap();
        let profile = ProfileStorage::open_participant(
            ProfileStorageLease::acquire(dir.path()).unwrap(),
            &DeviceIdentity::generate().public(),
            &Account::generate().public(),
            &dir.path().join("messages.log"),
            &dir.path().join("sent.log"),
            "pw",
        )
        .unwrap();
        profile.complete_participant("pw", None).unwrap();
        let store =
            IndexedRecallLog::from_profile(profile.clone(), &dir.path().join("recalls.log"), "pw")
                .unwrap();
        assert!(!store.prepare_withdrawals(10).unwrap());
        let insert = |file: u8, expiry: i64| {
            profile
                .database()
                .transaction(|c| {
                    c.execute(
                        "INSERT INTO plain_recall_dispatch VALUES(?1,?2)",
                        params![[file; 32].as_slice(), expiry],
                    )?;
                    Ok(())
                })
                .unwrap();
        };
        insert(1, 10);
        insert(2, 11);
        assert!(store.prepare_withdrawals(10).unwrap());
        let file = ConversationId::new([2; 32]);
        store.acknowledge_withdrawal(file, &[3; 32]).unwrap();
        assert!(store.withdrawals_for(&[3; 32], 10).unwrap().is_empty());
        assert_eq!(store.withdrawals_for(&[4; 32], 10).unwrap(), [(file, 11)]);
        assert!(!store.prepare_withdrawals(11).unwrap());
        assert!(store.withdrawals_for(&[4; 32], 0).unwrap().is_empty());
        insert(5, 12);
        assert!(store.prepare_withdrawals(11).unwrap());
    }

    #[test]
    fn indexed_recall_migration_reopens_without_history_and_rolls_back_channel_mark() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("recalls.log");
        let conv = ConversationId::new([4; 32]);
        let mut legacy = super::super::RecallLog::open(&path, "pw").unwrap();
        for n in 0u64..260 {
            let mut key = [0; 32];
            key[24..].copy_from_slice(&n.to_be_bytes());
            legacy.record(conv, EventId::new(key), n).unwrap();
        }
        drop(legacy);
        let identity = DeviceIdentity::generate();
        let account = Account::generate();
        let open = || {
            let profile = ProfileStorage::open_participant(
                ProfileStorageLease::acquire(dir.path()).unwrap(),
                &identity.public(),
                &account.public(),
                &dir.path().join("messages.log"),
                &dir.path().join("sent.log"),
                "pw",
            )
            .unwrap();
            profile.complete_participant("pw", None).unwrap();
            profile
        };
        let profile = open();
        let mut store = IndexedRecallLog::from_profile(profile.clone(), &path, "pw").unwrap();
        assert_eq!(store.len().unwrap(), 260);
        store.record(conv, EventId::new([0; 32]), 999).unwrap();
        assert_eq!(store.len().unwrap(), 260);
        assert_eq!(store.page(Some(conv), None, 1).unwrap()[0].wall_clock, 0);
        let missing = RecallMark {
            conversation: conv,
            target: EventId::new([9; 32]),
            wall_clock: 77,
        };
        let result: Result<(), LogError> = profile.database().transaction(|c| {
            IndexedRecallLog::install_on(c, &missing)?;
            Err(LogError::CorruptFile(
                "injected channel transaction rollback".into(),
            ))
        });
        assert!(result.is_err());
        assert!(!store.contains(conv, missing.target).unwrap());
        drop(store);
        drop(profile);
        crate::storage::record_log::frame_observations::reset();
        let store = IndexedRecallLog::from_profile(open(), &path, "pw").unwrap();
        assert_eq!(
            crate::storage::record_log::frame_observations::maximum_capacity(),
            0
        );
        assert_eq!(store.len().unwrap(), 260);
        let mut cursor = None;
        let mut count = 0;
        loop {
            let page = store.page(Some(conv), cursor, 128).unwrap();
            if page.is_empty() {
                break;
            }
            assert!(page.len() <= 128);
            count += page.len();
            cursor = page.last().map(|m| (m.conversation, m.target));
        }
        assert_eq!(count, 260);
        assert!(
            !store
                .contains(ConversationId::new([5; 32]), EventId::new([0; 32]))
                .unwrap()
        );
        assert!(store.page(None, None, usize::MAX).is_err());
    }
}
