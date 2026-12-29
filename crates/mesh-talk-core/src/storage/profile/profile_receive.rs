//! Exact profile receive discovery and retry facts, independent of UI delivery.
use crate::{
    eventlog::{
        LogError,
        event::{Author, ConversationId, EventId},
        repository::CommittedHeader,
    },
    storage::profile::context::ProfileStorage,
};
use rusqlite::{Connection, OptionalExtension, params};
use std::sync::{Arc, Mutex};

mod retry;
type PendingRetryRow = ((i64, EventId), Candidate);
const ACTIVE_ACCOUNT_SQL: &str = "SELECT account FROM participant_profile WHERE singleton=1";
// Only a matching owner can probe the fact. Return the live account too so a
// stale handle or corrupt account cannot look like an unprocessed event.
const PROCESSED_SQL: &str = "SELECT account, CASE WHEN account=?1 THEN
    EXISTS(SELECT 1 FROM profile_receive_processed WHERE account=?1 AND id=?2)
    ELSE 0 END FROM participant_profile WHERE singleton=1";
const SCHEMA: &str = "CREATE TABLE profile_receive_scan(account BLOB PRIMARY KEY CHECK(length(account)=32), after_commit INTEGER CHECK(after_commit IS NULL OR after_commit>=0), next_ticket INTEGER NOT NULL CHECK(next_ticket>0));
CREATE TABLE profile_receive_pending(account BLOB NOT NULL CHECK(length(account)=32), id BLOB NOT NULL CHECK(length(id)=32), conversation BLOB NOT NULL CHECK(length(conversation)=32), ticket INTEGER NOT NULL CHECK(ticket>0), PRIMARY KEY(account,id));
CREATE INDEX profile_receive_retry ON profile_receive_pending(account,ticket);
CREATE TABLE profile_receive_processed(account BLOB NOT NULL CHECK(length(account)=32), id BLOB NOT NULL CHECK(length(id)=32), PRIMARY KEY(account,id));";
const MAINTENANCE_BOOTSTRAP_SCHEMA: &str = "CREATE TABLE profile_receive_maintenance_bootstrap(account BLOB PRIMARY KEY CHECK(length(account)=32))";
const SCOPED_RETRY_INDEX: &str = "CREATE INDEX profile_receive_conversation_retry ON profile_receive_pending(account,conversation,ticket,id)";
/// Shared by receive-work startup and authorized source retirement. The exact
/// processed fact means presentation terminal or superseded-source retirement;
/// it never certifies retained custody or a newly admitted event.
pub(crate) fn ensure_schema_on(c: &Connection) -> Result<(), LogError> {
    let present: bool = c.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='profile_receive_scan')",
        [],
        |r| r.get(0),
    )?;
    if !present {
        c.execute_batch(SCHEMA)?;
    }
    // Additive migration also runs for profiles whose receive tables predate
    // conversation-scoped retries. Keep canonical DDL validation for both opens
    // and the compaction owner's shared schema initialization.
    let indexed: bool = c.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='profile_receive_conversation_retry')",
        [], |r| r.get(0),
    )?;
    if !indexed {
        c.execute_batch(SCOPED_RETRY_INDEX)?;
    }
    let bootstrapped: bool = c.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='profile_receive_maintenance_bootstrap')",
        [], |r| r.get(0),
    )?;
    if !bootstrapped {
        c.execute_batch(MAINTENANCE_BOOTSTRAP_SCHEMA)?;
    }
    super::manifest::validate_ddl(c, MAINTENANCE_BOOTSTRAP_SCHEMA)?;
    super::manifest::validate_ddl(c, SCHEMA)?;
    super::manifest::validate_ddl(c, SCOPED_RETRY_INDEX)
}

impl ProfileStorage {
    /// Called once before a maintenance deletion loop. Nonparticipant domains
    /// have no account-scoped presentation work to retire.
    pub(crate) fn ensure_profile_receive_on(
        &self,
        c: &Connection,
        domain: crate::eventlog::repository::EventDomainId,
    ) -> Result<bool, LogError> {
        if domain.0 != *b"MeshPartEventsV1" {
            return Ok(false);
        }
        self.check_participant_account_on(c)?;
        ensure_schema_on(c)?;
        Ok(true)
    }

    /// Only authorized profile compaction calls this, immediately before the
    /// selected source deletion in the same transaction. Attribution comes from
    /// the source's committed ownership interval, never the current account.
    pub(crate) fn record_compacted_on(
        &self,
        c: &Connection,
        domain: crate::eventlog::repository::EventDomainId,
        id: EventId,
        commit_ordinal: i64,
    ) -> Result<(), LogError> {
        if domain.0 != *b"MeshPartEventsV1" {
            return Ok(());
        }
        self.check_participant_account_on(c)?;
        let namespace =
            super::participant::event_ownership::participant_event_namespace_on(c, commit_ordinal)?;
        let account: Option<Vec<u8>> = c
            .query_row(
                "SELECT account FROM participant_account_namespaces WHERE account_id=?1",
                [namespace],
                |r| r.get(0),
            )
            .optional()?
            .flatten();
        // Legacy namespaces may have no authenticated public account. Do not
        // invent that missing identity from the current owner or a short ID.
        let Some(account) = account else {
            return Ok(());
        };
        if account.len() != 32 {
            return Err(invalid("invalid profile retirement account"));
        }
        c.execute(
            "INSERT OR IGNORE INTO profile_receive_processed VALUES(?1,?2)",
            params![account.as_slice(), id.as_bytes().as_slice()],
        )?;
        c.execute(
            "DELETE FROM profile_receive_pending WHERE account=?1 AND id=?2",
            params![account.as_slice(), id.as_bytes().as_slice()],
        )?;
        Ok(())
    }
}
fn invalid(message: &str) -> LogError {
    LogError::CorruptFile(message.into())
}
fn decode_account(bytes: Vec<u8>) -> Result<[u8; 32], LogError> {
    bytes
        .try_into()
        .map_err(|_| invalid("invalid profile receive account"))
}
fn active(c: &Connection) -> Result<[u8; 32], LogError> {
    decode_account(
        c.prepare_cached(ACTIVE_ACCOUNT_SQL)?
            .query_row([], |r| r.get(0))?,
    )
}
pub(crate) struct ProfileReceiveWork {
    profile: Arc<ProfileStorage>,
    account: [u8; 32],
    rotation: Mutex<retry::Rotation>,
}
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Candidate {
    pub id: EventId,
    pub conversation: ConversationId,
}
impl ProfileReceiveWork {
    pub fn open(profile: Arc<ProfileStorage>) -> Result<Self, LogError> {
        let account = profile.database().transaction(|c| {
            ensure_schema_on(c)?;
            let account = active(c)?;
            c.execute(
                "INSERT OR IGNORE INTO profile_receive_scan VALUES(?1,NULL,1)",
                [account.as_slice()],
            )?;
            // Earlier receive cursors did not certify maintenance demand. Replay
            // only bounded headers once per account, preserving exact facts and
            // pending tickets so historical payloads are never replayed.
            if c.execute(
                "INSERT OR IGNORE INTO profile_receive_maintenance_bootstrap VALUES(?1)",
                [account.as_slice()],
            )? != 0
            {
                c.execute(
                    "UPDATE profile_receive_scan SET after_commit=NULL WHERE account=?1",
                    [account.as_slice()],
                )?;
            }
            Ok(account)
        })?;
        Ok(Self {
            profile,
            account,
            rotation: Mutex::default(),
        })
    }
    fn check(&self, c: &Connection) -> Result<(), LogError> {
        if active(c)? != self.account {
            return Err(LogError::StaleCursor);
        }
        Ok(())
    }
    pub fn after(&self) -> Result<Option<i64>, LogError> {
        self.profile.database().read(|c| {
            self.check(c)?;
            Ok(c.query_row(
                "SELECT after_commit FROM profile_receive_scan WHERE account=?1",
                [self.account.as_slice()],
                |r| r.get(0),
            )?)
        })
    }
    /// Capture one finite retry sweep without consuming another callback's cursor.
    pub(crate) fn retry_upper(&self) -> Result<Option<(i64, EventId)>, LogError> {
        self.profile.database().read(|c| {
            self.check(c)?;
            let row: Option<(i64,Vec<u8>)> = c.query_row("SELECT ticket,id FROM profile_receive_pending WHERE account=?1 ORDER BY ticket DESC,id DESC LIMIT 1", [self.account.as_slice()], |row| Ok((row.get(0)?,row.get(1)?))).optional()?;
            row.map(|(ticket,id)| {
                if ticket<=0 { return Err(invalid("invalid profile retry ticket")); }
                Ok((ticket,EventId::new(id.try_into().map_err(|_| invalid("invalid profile retry id"))?)))
            }).transpose()
        })
    }
    pub(crate) fn retry_page(
        &self,
        after: (i64, EventId),
        through: (i64, EventId),
    ) -> Result<Vec<PendingRetryRow>, LogError> {
        self.profile.database().read(|c| {
            self.check(c)?;
            let mut statement = c.prepare_cached("SELECT ticket,id,conversation FROM profile_receive_pending WHERE account=?1 AND (ticket,id)>(?2,?3) AND (ticket,id)<=(?4,?5) ORDER BY ticket,id LIMIT 16")?;
            let rows = statement.query_map(params![self.account.as_slice(),after.0,after.1.as_bytes().as_slice(),through.0,through.1.as_bytes().as_slice()], |row| Ok((row.get::<_,i64>(0)?,row.get::<_,Vec<u8>>(1)?,row.get::<_,Vec<u8>>(2)?)))?;
            let mut result = Vec::with_capacity(16);
            for row in rows {
                let (ticket,id,conversation) = row?;
                if ticket<=0 { return Err(invalid("invalid profile retry ticket")); }
                let id = EventId::new(id.try_into().map_err(|_| invalid("invalid profile retry id"))?);
                result.push(((ticket,id),Candidate { id, conversation: ConversationId::new(conversation.try_into().map_err(|_| invalid("invalid profile retry conversation"))?) }));
            }
            Ok(result)
        })
    }
    /// A verified local Profile echo has no incoming presentation fact.
    /// Its classification still belongs to the current account.
    pub(crate) fn check_local_echo_owner(&self) -> Result<(), LogError> {
        self.profile.database().read(|c| self.check(c))
    }
    /// Exact account-scoped presentation terminal or authorized superseded-source
    /// retirement fact; never retained custody or new event admission.
    pub fn processed(&self, id: EventId) -> Result<bool, LogError> {
        self.profile.database().read(|c| {
            let (account, processed) = c.prepare_cached(PROCESSED_SQL)?.query_row(
                params![self.account.as_slice(), id.as_bytes().as_slice()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            if decode_account(account)? != self.account {
                return Err(LogError::StaleCursor);
            }
            Ok(processed)
        })
    }
    #[cfg(test)]
    pub(crate) fn processed_statement_steps(&self) -> i32 {
        self.profile
            .database()
            .read(|c| {
                Ok(c.prepare_cached(PROCESSED_SQL)?
                    .get_status(rusqlite::StatementStatus::VmStep))
            })
            .unwrap()
    }
    pub fn discover(
        &self,
        after: Option<i64>,
        headers: &[CommittedHeader],
        own: Author,
    ) -> Result<(), LogError> {
        if headers.len() > 128
            || after.is_some_and(|n| n < 0)
            || headers
                .windows(2)
                .any(|pair| pair[0].ordinal >= pair[1].ordinal)
            || headers
                .first()
                .is_some_and(|row| row.ordinal <= after.unwrap_or(-1))
        {
            return Err(LogError::InvalidPageBudget);
        }
        self.profile.database().transaction(|c| {
            self.check(c)?;
            let (current,mut ticket):(Option<i64>,i64)=c.query_row("SELECT after_commit,next_ticket FROM profile_receive_scan WHERE account=?1",[self.account.as_slice()],|r|Ok((r.get(0)?,r.get(1)?)))?;
            if current!=after {return Err(LogError::StaleCursor);}
            for row in headers {
                if !row.active || row.header.kind!=crate::eventlog::event::EventKind::Profile || row.header.author==own {continue;}
                let inserted=c.execute("INSERT OR IGNORE INTO profile_receive_pending SELECT ?1,?2,?3,?4 WHERE NOT EXISTS(SELECT 1 FROM profile_receive_processed WHERE account=?1 AND id=?2)",params![self.account.as_slice(),row.header.id.as_bytes().as_slice(),row.header.conversation.as_bytes().as_slice(),ticket])?;
                if inserted!=0 {ticket=ticket.checked_add(1).ok_or_else(||invalid("profile retry ticket exhausted"))?;}
            }
            if let Some(last)=headers.last() {c.execute("UPDATE profile_receive_scan SET after_commit=?1,next_ticket=?2 WHERE account=?3",params![last.ordinal,ticket,self.account.as_slice()])?;}
            Ok(())
        })
    }
    /// Select a fixed fair page without changing durable work. Admission tickets
    /// remain immutable; only this account handle's bounded runtime cursor moves.
    #[cfg(test)]
    pub fn candidates(&self) -> Result<Vec<Candidate>, LogError> {
        self.candidates_for(None)
    }
    /// Scoped callbacks and global recovery have independent bounded cursors.
    /// Cursor eviction/reopen only repeats checks; exact pending facts remain SQL-owned.
    pub fn candidates_for(
        &self,
        conversation: Option<ConversationId>,
    ) -> Result<Vec<Candidate>, LogError> {
        // Lock order: receive owner -> runtime rotation -> database. No callback,
        // network work or await occurs while these short read guards are held.
        let mut rotation = self
            .rotation
            .lock()
            .map_err(|_| invalid("profile retry cursor poisoned"))?;
        let after = rotation.current(conversation);
        let (result, last) = self.profile.database().read(|c| {
            self.check(c)?;
            let mut result = Vec::with_capacity(16);
            let mut last = None;
            for wrap in [false, true] {
                if result.len() == 16 { break; }
                let query = match (conversation.is_some(), wrap) {
                    (false, false) => "SELECT id,conversation,ticket FROM profile_receive_pending WHERE account=?1 AND (ticket,id)>(?2,?3) ORDER BY ticket,id LIMIT ?4",
                    (false, true) => "SELECT id,conversation,ticket FROM profile_receive_pending WHERE account=?1 AND (ticket,id)<=(?2,?3) ORDER BY ticket,id LIMIT ?4",
                    (true, false) => "SELECT id,conversation,ticket FROM profile_receive_pending WHERE account=?1 AND conversation=?2 AND (ticket,id)>(?3,?4) ORDER BY ticket,id LIMIT ?5",
                    (true, true) => "SELECT id,conversation,ticket FROM profile_receive_pending WHERE account=?1 AND conversation=?2 AND (ticket,id)<=(?3,?4) ORDER BY ticket,id LIMIT ?5",
                };
                let mut statement = c.prepare_cached(query)?;
                let limit = (16 - result.len()) as i64;
                let mut rows = if let Some(conversation) = conversation.as_ref() {
                    statement.query(params![self.account.as_slice(), conversation.as_bytes().as_slice(), after.0, after.1.as_slice(), limit])?
                } else {
                    statement.query(params![self.account.as_slice(), after.0, after.1.as_slice(), limit])?
                };
                while let Some(row) = rows.next()? {
                    let id: [u8; 32] = row.get::<_, Vec<u8>>(0)?.try_into().map_err(|_| invalid("invalid profile retry id"))?;
                    let conversation: [u8; 32] = row.get::<_, Vec<u8>>(1)?.try_into().map_err(|_| invalid("invalid profile retry conversation"))?;
                    let ticket: i64 = row.get(2)?;
                    if ticket <= 0 { return Err(invalid("invalid profile retry ticket")); }
                    result.push(Candidate { id: EventId::new(id), conversation: ConversationId::new(conversation) });
                    last = Some((ticket, id));
                }
            }
            Ok((result, last))
        })?;
        if let Some(last) = last {
            rotation.advance(conversation, last);
        }
        Ok(result)
    }
    /// Call only after durable current-profile installation or definitive
    /// authenticated rejection. There is no second authoritative payload WAL.
    pub fn complete(&self, id: EventId) -> Result<(), LogError> {
        self.profile.database().transaction(|c| {
            self.check(c)?;
            c.execute(
                "INSERT OR IGNORE INTO profile_receive_processed VALUES(?1,?2)",
                params![self.account.as_slice(), id.as_bytes().as_slice()],
            )?;
            c.execute(
                "DELETE FROM profile_receive_pending WHERE account=?1 AND id=?2",
                params![self.account.as_slice(), id.as_bytes().as_slice()],
            )?;
            Ok(())
        })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        eventlog::{event::EventKind, repository::EventHeader},
        identity::{account::Account, device::DeviceIdentity},
        storage::profile::ProfileStorageLease,
    };
    #[test]
    fn maintenance_bootstrap_resets_legacy_cursor_once_and_preserves_exact_work() {
        let (_dir, work, own) = fixture();
        let page = headers();
        work.discover(None, &page, own).unwrap();
        work.complete(page[0].header.id).unwrap();
        let db = work.profile.database();
        let ticket: i64 = db
            .read(|c| {
                Ok(
                    c.query_row("SELECT next_ticket FROM profile_receive_scan", [], |r| {
                        r.get(0)
                    })?,
                )
            })
            .unwrap();
        db.transaction(|c| {
            c.execute("DELETE FROM profile_receive_maintenance_bootstrap", [])?;
            c.execute_batch("CREATE TEMP TRIGGER fail_bootstrap_reset BEFORE UPDATE OF after_commit ON profile_receive_scan BEGIN SELECT RAISE(ABORT,'bootstrap reset failure'); END;")?;
            Ok(())
        }).unwrap();
        assert!(ProfileReceiveWork::open(work.profile.clone()).is_err());
        assert_eq!(work.after().unwrap(), Some(80));
        let markers: i64 = db
            .read(|c| {
                Ok(c.query_row(
                    "SELECT count(*) FROM profile_receive_maintenance_bootstrap",
                    [],
                    |r| r.get(0),
                )?)
            })
            .unwrap();
        assert_eq!(markers, 0, "reset and marker must commit atomically");
        db.transaction(|c| {
            c.execute_batch("DROP TRIGGER fail_bootstrap_reset")?;
            Ok(())
        })
        .unwrap();
        let upgraded = ProfileReceiveWork::open(work.profile.clone()).unwrap();
        assert_eq!(upgraded.after().unwrap(), None);
        assert!(upgraded.processed(page[0].header.id).unwrap());
        upgraded.discover(None, &page, own).unwrap();
        let counts: (i64, i64) = db
            .read(|c| {
                Ok((
                    c.query_row("SELECT count(*) FROM profile_receive_pending", [], |r| {
                        r.get(0)
                    })?,
                    c.query_row("SELECT next_ticket FROM profile_receive_scan", [], |r| {
                        r.get(0)
                    })?,
                ))
            })
            .unwrap();
        assert_eq!(counts, (79, ticket));
        let reopened = ProfileReceiveWork::open(work.profile.clone()).unwrap();
        assert_eq!(reopened.after().unwrap(), Some(80));
    }

    #[test]
    fn blocked_profile_retry_rotation_is_read_only_and_reopen_preserves_pending() {
        let (_dir, work, own) = fixture();
        work.discover(None, &headers(), own).unwrap();
        let db = work.profile.database();
        let changes = db.read(|c| Ok(c.total_changes())).unwrap();
        let commits = db.successful_write_commits();
        let stamp = db.main_write_stamp().unwrap().unwrap();
        let mut seen = std::collections::HashSet::new();
        // No completion: this models candidates blocked by an unavailable
        // author or policy. Fair scheduling is not new durable business state.
        for _ in 0..8 {
            let page = work.candidates().unwrap();
            assert!(page.len() <= 16);
            seen.extend(page.into_iter().map(|candidate| candidate.id));
        }
        assert_eq!(
            seen.len(),
            headers().len(),
            "blocked prefixes cannot starve later work"
        );
        assert_eq!(
            db.read(|c| Ok(c.total_changes())).unwrap(),
            changes,
            "retry scheduling without progress must not rewrite durable tickets"
        );
        assert_eq!(db.successful_write_commits(), commits);
        assert!(
            stamp.unchanged_since(&db.main_write_stamp().unwrap().unwrap()),
            "blocked retry selection must not dirty MAIN pages"
        );
        let reopened = ProfileReceiveWork::open(work.profile.clone()).unwrap();
        let mut recovered = std::collections::HashSet::new();
        for _ in 0..8 {
            recovered.extend(reopened.candidates().unwrap().into_iter().map(|row| row.id));
        }
        assert_eq!(
            recovered, seen,
            "runtime cursor reset cannot lose pending facts"
        );
    }

    #[test]
    fn scoped_retries_are_bounded_fair_and_global_recovery_keeps_other_work() {
        let (_dir, work, own) = fixture();
        let mut page = headers();
        let a = ConversationId::new([41; 32]);
        let b = ConversationId::new([42; 32]);
        for (n, row) in page.iter_mut().enumerate() {
            row.header.conversation = if n < 40 { a } else { b };
        }
        work.discover(None, &page, own).unwrap();
        let first = work.candidates_for(Some(b)).unwrap();
        let second = work.candidates_for(Some(b)).unwrap();
        assert_eq!(first.len(), 16);
        assert_eq!(second.len(), 16);
        assert!(first.iter().chain(&second).all(|row| row.conversation == b));
        assert!(second.iter().all(|row| !first.contains(row)));
        let global = work.candidates().unwrap();
        assert_eq!(global.len(), 16);
        assert!(global.iter().all(|row| row.conversation == a));
        let db = work.profile.database();
        let changes = db.read(|c| Ok(c.total_changes())).unwrap();
        let commits = db.successful_write_commits();
        assert!(
            work.candidates_for(Some(ConversationId::new([99; 32])))
                .unwrap()
                .is_empty()
        );
        assert_eq!(db.read(|c| Ok(c.total_changes())).unwrap(), changes);
        assert_eq!(db.successful_write_commits(), commits);
    }

    #[test]
    fn scoped_retry_index_migrates_existing_tables_without_replaying_bodies_or_facts() {
        let dir = tempfile::tempdir().unwrap();
        let identity = DeviceIdentity::generate();
        let profile = open_storage(&dir, &identity, &Account::generate());
        let repo =
            crate::eventlog::repository::EventRepository::from_profile(profile.clone(), DOMAIN)
                .unwrap();
        append_profiles(&repo);
        let work = ProfileReceiveWork::open(profile).unwrap();
        work.discover(
            None,
            &repo.committed_headers_page(None, 128).unwrap(),
            Author::from_ed25519(identity.public().ed25519_pub),
        )
        .unwrap();
        let before_after = work.after().unwrap();
        assert!(before_after.is_some());
        assert_eq!(repo.committed_headers_page(None, 128).unwrap().len(), 12);
        let first = work.candidates().unwrap();
        work.complete(first[0].id).unwrap();
        let profile = work.profile.clone();
        profile
            .database()
            .transaction(|c| {
                c.execute_batch("DROP INDEX profile_receive_conversation_retry")?;
                Ok(())
            })
            .unwrap();
        drop(work);
        let work = ProfileReceiveWork::open(profile).unwrap();
        assert_eq!(work.after().unwrap(), before_after);
        assert_eq!(repo.committed_headers_page(None, 128).unwrap().len(), 12);
        assert_eq!(fact_count(&work.profile, &work.account), 1);
        assert!(work.processed(first[0].id).unwrap());
        let plan: String = work.profile.database().read(|c| {
            Ok(c.query_row("EXPLAIN QUERY PLAN SELECT id,conversation FROM profile_receive_pending WHERE account=?1 AND conversation=?2 ORDER BY ticket LIMIT 16", params![work.account.as_slice(), [1u8;32].as_slice()], |r|r.get(3))?)
        }).unwrap();
        assert!(
            plan.contains("COVERING INDEX profile_receive_conversation_retry"),
            "{plan}"
        );
        let count: i64 = work
            .profile
            .database()
            .read(|c| {
                Ok(c.query_row(
                    "SELECT count(*) FROM profile_receive_pending WHERE account=?1",
                    [work.account.as_slice()],
                    |r| r.get(0),
                )?)
            })
            .unwrap();
        assert_eq!(count, 11);
        assert_eq!(work.candidates().unwrap().len(), 11);
        assert_eq!(
            repo.body_read_counts(),
            (0, 0),
            "migration and pending selection remain metadata-only"
        );
    }

    #[test]
    fn scoped_retry_index_rejects_incompatible_existing_definition() {
        let (_dir, work, _) = fixture();
        work.profile.database().transaction(|c| {
            c.execute_batch("DROP INDEX profile_receive_conversation_retry; CREATE INDEX profile_receive_conversation_retry ON profile_receive_pending(account,id)")?; Ok(())
        }).unwrap();
        assert!(ProfileReceiveWork::open(work.profile.clone()).is_err());
    }

    #[test]
    fn scoped_read_and_completion_failures_preserve_retry_and_owner_fences() {
        let (_dir, work, own) = fixture();
        let page = headers();
        let conv = page[0].header.conversation;
        work.discover(None, &page, own).unwrap();
        work.profile.database().transaction(|c| { c.execute_batch("CREATE TEMP VIEW profile_receive_pending AS SELECT account,id,conversation,-1 AS ticket FROM main.profile_receive_pending")?; Ok(()) }).unwrap();
        assert!(work.candidates_for(Some(conv)).is_err());
        work.profile
            .database()
            .transaction(|c| {
                c.execute_batch("DROP VIEW temp.profile_receive_pending")?;
                Ok(())
            })
            .unwrap();
        let first = work.candidates_for(Some(conv)).unwrap();
        assert_eq!(first[0].id, page[0].header.id);
        work.profile.database().transaction(|c| { c.execute_batch("CREATE TEMP TRIGGER fail_profile_completion BEFORE DELETE ON profile_receive_pending BEGIN SELECT RAISE(ABORT,'injected completion failure'); END;")?; Ok(()) }).unwrap();
        assert!(work.complete(first[0].id).is_err());
        assert!(!work.processed(first[0].id).unwrap());
        work.profile
            .database()
            .transaction(|c| {
                c.execute_batch("DROP TRIGGER fail_profile_completion")?;
                Ok(())
            })
            .unwrap();
        work.complete(first[0].id).unwrap();
        assert!(work.processed(first[0].id).unwrap());
        let replacement = Account::generate();
        work.profile
            .database()
            .transaction(|c| {
                c.execute(
                    "UPDATE participant_profile SET account=?1 WHERE singleton=1",
                    [replacement.public().ed25519_pub.as_slice()],
                )?;
                Ok(())
            })
            .unwrap();
        assert!(matches!(
            work.candidates_for(Some(conv)),
            Err(LogError::StaleCursor)
        ));
    }

    fn fixture() -> (tempfile::TempDir, ProfileReceiveWork, Author) {
        let dir = tempfile::tempdir().unwrap();
        let identity = DeviceIdentity::generate();
        let account = Account::generate();
        let profile = ProfileStorage::open_participant(
            ProfileStorageLease::acquire(dir.path()).unwrap(),
            &identity.public(),
            &account.public(),
            &dir.path().join("events"),
            &dir.path().join("sent"),
            "pw",
        )
        .unwrap();
        profile.complete_participant("pw", None).unwrap();
        (
            dir,
            ProfileReceiveWork::open(profile).unwrap(),
            Author::from_ed25519(identity.public().ed25519_pub),
        )
    }
    fn headers() -> Vec<CommittedHeader> {
        let author = Author::from_ed25519(DeviceIdentity::generate().public().ed25519_pub);
        (1..=80)
            .map(|n| CommittedHeader {
                ordinal: n,
                active: true,
                header: EventHeader {
                    id: EventId::new([n as u8; 32]),
                    conversation: ConversationId::new([1; 32]),
                    author,
                    seq: n as u64,
                    lamport: n as u64,
                    wall_clock: n as u64,
                    kind: EventKind::Profile,
                    parent_count: 0,
                    encoded_bytes: 128,
                    ciphertext_bytes: 64,
                    signature_bytes: 64,
                    stored_bytes: 256,
                },
            })
            .collect()
    }
    #[test]
    fn empty_profile_retry_polling_does_not_write_and_later_work_still_rotates() {
        let (_dir, work, own) = fixture();
        let database = work.profile.database();
        let changes = database.read(|c| Ok(c.total_changes())).unwrap();
        let commits = database.successful_write_commits();
        for _ in 0..8 {
            work.discover(work.after().unwrap(), &[], own).unwrap();
            assert!(work.candidates().unwrap().is_empty());
        }
        assert_eq!(
            database.read(|c| Ok(c.total_changes())).unwrap(),
            changes,
            "empty profile polling must not update the durable retry ticket"
        );
        assert_eq!(database.successful_write_commits(), commits);
        work.discover(None, &headers(), own).unwrap();
        let first = work.candidates().unwrap();
        let second = work.candidates().unwrap();
        assert_eq!(first.len(), 16);
        assert_eq!(second.len(), 16);
        assert!(second.iter().all(|row| !first.contains(row)));
    }

    #[test]
    fn bounded_retry_selection_rotates_and_exact_completion_survives_reopen() {
        let (_dir, work, own) = fixture();
        work.discover(None, &headers(), own).unwrap();
        assert_eq!(work.after().unwrap(), Some(80));
        let first = work.candidates().unwrap();
        assert_eq!(first.len(), 16);
        work.complete(first[0].id).unwrap();
        let profile = work.profile.clone();
        drop(work);
        let work = ProfileReceiveWork::open(profile).unwrap();
        let second = work.candidates().unwrap();
        assert_eq!(second.len(), 16);
        // Restart may repeat an unfinished check; only genuine completion is
        // durable. Fair rotation within the reopened lifetime remains required.
        assert!(second.iter().all(|row| row.id != first[0].id));
        assert!(work.processed(first[0].id).unwrap());
        let third = work.candidates().unwrap();
        assert!(third.iter().all(|row| !second.contains(row)));
        let mut seen = std::collections::HashSet::new();
        for _ in 0..5 {
            seen.extend(work.candidates().unwrap().into_iter().map(|row| row.id));
        }
        assert_eq!(seen.len(), 79);
        assert!(!seen.contains(&first[0].id));
    }
    #[test]
    fn processed_lookup_checks_owner_and_fact_in_one_statement() {
        use rusqlite::StatementStatus;

        let (_dir, work, _) = fixture();
        let id = EventId::new([1; 32]);
        work.complete(id).unwrap();
        let db = work.profile.database();
        let runs = |sql: &str| {
            db.read(|c| Ok(c.prepare_cached(sql)?.reset_status(StatementStatus::Run)))
                .unwrap()
        };
        runs(ACTIVE_ACCOUNT_SQL);
        runs(PROCESSED_SQL);
        for _ in 0..2 {
            work.check_local_echo_owner().unwrap();
            assert!(work.processed(id).unwrap());
            assert!(!work.processed(EventId::new([2; 32])).unwrap());
        }
        assert_eq!(
            runs(ACTIVE_ACCOUNT_SQL),
            2,
            "only local echoes need a separate owner lookup"
        );
        assert_eq!(runs(PROCESSED_SQL), 4);

        db.transaction(|c| {
            c.execute_batch("CREATE TEMP VIEW participant_profile AS SELECT 1 AS singleton, zeroblob(1) AS account")?;
            Ok(())
        })
        .unwrap();
        assert!(matches!(work.processed(id), Err(LogError::CorruptFile(_))));
        db.transaction(|c| {
            c.execute_batch("DROP VIEW temp.participant_profile")?;
            Ok(())
        })
        .unwrap();
        assert!(work.processed(id).unwrap());
    }
    #[test]
    fn exact_processed_fact_survives_same_account_reopen_without_matching_other_ids() {
        let (_dir, work, own) = fixture();
        work.discover(None, &headers(), own).unwrap();
        let id = EventId::new([1; 32]);
        let other = EventId::new([2; 32]);
        assert!(!work.processed(id).unwrap());
        work.complete(id).unwrap();
        assert!(work.processed(id).unwrap());
        assert!(!work.processed(other).unwrap());
        let profile = work.profile.clone();
        drop(work);
        let work = ProfileReceiveWork::open(profile).unwrap();
        assert!(work.processed(id).unwrap());
        assert!(!work.processed(other).unwrap());
    }
    #[test]
    fn discovery_failure_rolls_back_cursor_and_pending_and_retries_exactly() {
        let (_dir, work, own) = fixture();
        work.profile.database().transaction(|c| {
            c.execute_batch("CREATE TRIGGER fail_profile_discovery BEFORE INSERT ON profile_receive_pending WHEN NEW.ticket=20 BEGIN SELECT RAISE(ABORT,'injected profile discovery failure'); END;")?;
            Ok(())
        }).unwrap();
        assert!(work.discover(None, &headers(), own).is_err());
        assert_eq!(work.after().unwrap(), None);
        assert!(work.candidates().unwrap().is_empty());
        work.profile
            .database()
            .transaction(|c| {
                c.execute_batch("DROP TRIGGER fail_profile_discovery")?;
                Ok(())
            })
            .unwrap();
        work.discover(None, &headers(), own).unwrap();
        assert_eq!(work.after().unwrap(), Some(80));
        assert_eq!(work.candidates().unwrap().len(), 16);
        assert!(matches!(
            work.discover(None, &headers(), own),
            Err(LogError::StaleCursor)
        ));
    }
    #[test]
    fn retired_and_own_metadata_advance_discovery_without_scheduling_bodies() {
        let (_dir, work, own) = fixture();
        let mut page = headers();
        for (n, row) in page.iter_mut().enumerate() {
            if n % 2 == 0 {
                row.active = false;
            } else {
                row.header.author = own;
            }
        }
        work.discover(None, &page, own).unwrap();
        assert_eq!(work.after().unwrap(), Some(80));
        assert!(work.candidates().unwrap().is_empty());
    }
    #[test]
    fn account_authority_change_fences_old_work_and_keeps_prior_pending_namespace() {
        let (_dir, work, own) = fixture();
        work.discover(None, &headers(), own).unwrap();
        let account = Account::generate();
        work.profile
            .database()
            .transaction(|c| {
                c.execute(
                    "UPDATE participant_profile SET account=?1 WHERE singleton=1",
                    [account.public().ed25519_pub.as_slice()],
                )?;
                Ok(())
            })
            .unwrap();
        assert!(matches!(work.after(), Err(LogError::StaleCursor)));
        assert!(matches!(
            work.processed(EventId::new([1; 32])),
            Err(LogError::StaleCursor)
        ));
        assert!(matches!(
            work.complete(EventId::new([1; 32])),
            Err(LogError::StaleCursor)
        ));
        let replacement = ProfileReceiveWork::open(work.profile.clone()).unwrap();
        assert_eq!(replacement.after().unwrap(), None);
        assert!(replacement.candidates().unwrap().is_empty());
        let retained: i64 = work
            .profile
            .database()
            .read(|c| {
                Ok(c.query_row(
                    "SELECT COUNT(*) FROM profile_receive_pending WHERE account=?1",
                    [work.account.as_slice()],
                    |r| r.get(0),
                )?)
            })
            .unwrap();
        assert_eq!(retained, 80);
    }
    const DOMAIN: crate::eventlog::repository::EventDomainId =
        crate::eventlog::repository::EventDomainId(*b"MeshPartEventsV1");

    fn open_storage(
        dir: &tempfile::TempDir,
        identity: &DeviceIdentity,
        account: &Account,
    ) -> Arc<ProfileStorage> {
        let profile = ProfileStorage::open_participant(
            ProfileStorageLease::acquire(dir.path()).unwrap(),
            &identity.public(),
            &account.public(),
            &dir.path().join("events"),
            &dir.path().join("sent"),
            "pw",
        )
        .unwrap();
        profile.complete_participant("pw", None).unwrap();
        drop(crate::eventlog::PersistentEventLog::open_profile(profile.clone(), "pw").unwrap());
        profile
    }

    fn append_profiles(repo: &crate::eventlog::repository::EventRepository) -> Vec<EventId> {
        let author = DeviceIdentity::generate();
        (1..=12)
            .map(|seq| {
                let event = crate::eventlog::Event::new(
                    &author,
                    ConversationId::new([1; 32]),
                    seq,
                    vec![],
                    seq,
                    seq,
                    EventKind::Profile,
                    vec![42; 128],
                );
                repo.append(&event).unwrap();
                event.id
            })
            .collect()
    }

    fn prepare_compaction(
        repo: &crate::eventlog::repository::EventRepository,
    ) -> crate::eventlog::repository::maintenance::ProfileMaintenanceToken {
        use crate::eventlog::repository::{maintenance::MaintenanceState, pages::PageBudget};
        repo.request_profile_maintenance(&ConversationId::new([1; 32]))
            .unwrap();
        let token = repo.begin_profile_maintenance().unwrap();
        for _ in 0..100 {
            if repo
                .step_profile_maintenance(
                    token,
                    PageBudget {
                        rows: 16,
                        bytes: 8192,
                    },
                )
                .unwrap()
                .state
                == MaintenanceState::Ready
            {
                return token;
            }
        }
        panic!("profile compaction did not finish");
    }

    fn fact_count(profile: &ProfileStorage, account: &[u8; 32]) -> i64 {
        profile
            .database()
            .read(|c| {
                Ok(c.query_row(
                    "SELECT count(*) FROM profile_receive_processed WHERE account=?1",
                    [account.as_slice()],
                    |r| r.get(0),
                )?)
            })
            .unwrap()
    }

    #[test]
    fn compaction_before_receive_work_open_persists_exact_retirement_across_reopen() {
        use crate::eventlog::repository::EventRepository;
        let dir = tempfile::tempdir().unwrap();
        let identity = DeviceIdentity::generate();
        let account = Account::generate();
        let profile = open_storage(&dir, &identity, &account);
        let repo = EventRepository::from_profile(profile.clone(), DOMAIN).unwrap();
        let ids = append_profiles(&repo);
        let token = prepare_compaction(&repo);
        assert_eq!(repo.apply_profile_maintenance(token).unwrap().dropped, 10);
        assert_eq!(repo.body_read_counts(), (0, 0));
        let work = ProfileReceiveWork::open(profile.clone()).unwrap();
        for id in &ids[..10] {
            assert!(!repo.has(id).unwrap());
            assert!(work.processed(*id).unwrap());
        }
        for id in &ids[10..] {
            assert!(!work.processed(*id).unwrap());
        }
        drop(work);
        drop(repo);
        drop(profile);
        let profile = open_storage(&dir, &identity, &account);
        let work = ProfileReceiveWork::open(profile).unwrap();
        for id in &ids[..10] {
            assert!(work.processed(*id).unwrap());
        }
        assert!(!work.processed(EventId::new([99; 32])).unwrap());
    }

    #[test]
    fn deletion_failure_rolls_back_retirement_and_exact_pending_removal() {
        use crate::eventlog::repository::EventRepository;
        let dir = tempfile::tempdir().unwrap();
        let profile = open_storage(&dir, &DeviceIdentity::generate(), &Account::generate());
        let repo = EventRepository::from_profile(profile.clone(), DOMAIN).unwrap();
        let ids = append_profiles(&repo);
        let work = ProfileReceiveWork::open(profile.clone()).unwrap();
        profile.database().transaction(|c| {
            for (n,id) in ids.iter().enumerate() {
                c.execute("INSERT INTO profile_receive_pending VALUES(?1,?2,?3,?4)",
                    params![work.account.as_slice(),id.as_bytes().as_slice(),[1u8;32].as_slice(),n as i64+1])?;
            }
            // The delete must observe its just-written retirement fact. Raising
            // here tests rollback across the actual fact + selected-delete seam.
            c.execute_batch("CREATE TEMP TRIGGER fail_retired_delete BEFORE DELETE ON retained_events WHEN EXISTS(SELECT 1 FROM profile_receive_processed WHERE id=OLD.id) BEGIN SELECT RAISE(ABORT,'injected selected deletion failure'); END;")?;
            Ok(())
        }).unwrap();
        let token = prepare_compaction(&repo);
        assert!(repo.apply_profile_maintenance(token).is_err());
        assert_eq!(fact_count(&profile, &work.account), 0);
        for id in &ids {
            assert!(repo.has(id).unwrap());
        }
        let pending = || {
            profile
                .database()
                .read(|c| {
                    Ok(
                        c.query_row("SELECT count(*) FROM profile_receive_pending", [], |r| {
                            r.get::<_, i64>(0)
                        })?,
                    )
                })
                .unwrap()
        };
        assert_eq!(pending(), 12);
        profile
            .database()
            .transaction(|c| {
                c.execute_batch("DROP TRIGGER fail_retired_delete")?;
                Ok(())
            })
            .unwrap();
        assert_eq!(repo.apply_profile_maintenance(token).unwrap().dropped, 10);
        assert_eq!(pending(), 2);
        assert_eq!(fact_count(&profile, &work.account), 10);
    }

    #[test]
    fn adoption_compaction_attributes_old_sources_to_a_and_fences_stale_context() {
        use crate::{
            eventlog::repository::EventRepository,
            storage::profile::participant::{finish_adoption, prepare_adoption},
        };
        let dir = tempfile::tempdir().unwrap();
        let identity = DeviceIdentity::generate();
        let a = Account::generate();
        let b = Account::generate();
        let profile = open_storage(&dir, &identity, &a);
        let repo = EventRepository::from_profile(profile.clone(), DOMAIN).unwrap();
        let ids = append_profiles(&repo);
        let work = ProfileReceiveWork::open(profile.clone()).unwrap();
        profile
            .database()
            .transaction(|c| {
                c.execute(
                    "INSERT INTO profile_receive_pending VALUES(?1,?2,?3,1)",
                    params![
                        a.public().ed25519_pub.as_slice(),
                        ids[0].as_bytes().as_slice(),
                        [1u8; 32].as_slice()
                    ],
                )?;
                Ok(())
            })
            .unwrap();
        prepare_adoption(profile.database(), &a.public(), &b.public()).unwrap();
        finish_adoption(profile.database(), &b.public()).unwrap();
        profile
            .database()
            .transaction(|c| {
                c.execute(
                    "INSERT INTO profile_receive_pending VALUES(?1,?2,?3,1)",
                    params![
                        b.public().ed25519_pub.as_slice(),
                        ids[0].as_bytes().as_slice(),
                        [1u8; 32].as_slice()
                    ],
                )?;
                Ok(())
            })
            .unwrap();
        let token = prepare_compaction(&repo);
        assert!(matches!(
            repo.apply_profile_maintenance(token),
            Err(LogError::StaleCursor)
        ));
        for id in &ids {
            assert!(repo.has(id).unwrap());
        }
        assert_eq!(fact_count(&profile, &a.public().ed25519_pub), 0);
        drop(work);
        drop(repo);
        drop(profile);
        let profile = open_storage(&dir, &identity, &b);
        let repo = EventRepository::from_profile(profile.clone(), DOMAIN).unwrap();
        let token = prepare_compaction(&repo);
        assert_eq!(repo.apply_profile_maintenance(token).unwrap().dropped, 10);
        assert_eq!(fact_count(&profile, &a.public().ed25519_pub), 10);
        assert_eq!(fact_count(&profile, &b.public().ed25519_pub), 0);
        let pending: i64 = profile
            .database()
            .read(|c| {
                Ok(c.query_row(
                    "SELECT count(*) FROM profile_receive_pending WHERE account=?1 AND id=?2",
                    params![
                        a.public().ed25519_pub.as_slice(),
                        ids[0].as_bytes().as_slice()
                    ],
                    |r| r.get(0),
                )?)
            })
            .unwrap();
        assert_eq!(pending, 0);
        let b_pending: i64 = profile
            .database()
            .read(|c| {
                Ok(c.query_row(
                    "SELECT count(*) FROM profile_receive_pending WHERE account=?1 AND id=?2",
                    params![
                        b.public().ed25519_pub.as_slice(),
                        ids[0].as_bytes().as_slice()
                    ],
                    |r| r.get(0),
                )?)
            })
            .unwrap();
        assert_eq!(
            b_pending, 1,
            "retiring A's source must not clear B's pending key"
        );
        let work = ProfileReceiveWork::open(profile).unwrap();
        assert!(!work.processed(ids[0]).unwrap());
    }

    #[test]
    fn wrong_domain_bare_fixture_and_privacy_deletion_create_no_retirement_fact() {
        use crate::eventlog::repository::{EventDomainId, EventRepository};
        let dir = tempfile::tempdir().unwrap();
        let account = Account::generate();
        let profile = open_storage(&dir, &DeviceIdentity::generate(), &account);
        let work = ProfileReceiveWork::open(profile.clone()).unwrap();
        EventRepository::initialize_unpublished_domain(profile.database(), EventDomainId([7; 16]))
            .unwrap();
        let wrong = EventRepository::from_profile(profile.clone(), EventDomainId([7; 16])).unwrap();
        append_profiles(&wrong);
        let token = prepare_compaction(&wrong);
        assert_eq!(wrong.apply_profile_maintenance(token).unwrap().dropped, 10);
        assert_eq!(fact_count(&profile, &work.account), 0);
        let repo = EventRepository::from_profile(profile.clone(), DOMAIN).unwrap();
        append_profiles(&repo);
        assert_eq!(
            repo.drop_conversation(&ConversationId::new([1; 32]))
                .unwrap(),
            12
        );
        assert_eq!(fact_count(&profile, &work.account), 0);
        let bare_dir = tempfile::tempdir().unwrap();
        let db = Arc::new(
            crate::storage::database::EncryptedDatabase::open(
                &bare_dir.path().join("bare.db"),
                "pw",
                b"fixture",
            )
            .unwrap(),
        );
        let bare = EventRepository::new(db.clone(), DOMAIN).unwrap();
        append_profiles(&bare);
        let token = prepare_compaction(&bare);
        assert_eq!(bare.apply_profile_maintenance(token).unwrap().dropped, 10);
        let present: bool = db
            .read(|c| {
                Ok(c.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='profile_receive_processed')",
            [],|r|r.get(0))?)
            })
            .unwrap();
        assert!(!present);
    }
    #[test]
    fn unresolved_legacy_source_namespace_does_not_guess_the_current_account() {
        use crate::{
            eventlog::repository::EventRepository,
            storage::profile::participant::{finish_adoption, prepare_adoption},
        };
        let dir = tempfile::tempdir().unwrap();
        let identity = DeviceIdentity::generate();
        let a = Account::generate();
        let b = Account::generate();
        let profile = open_storage(&dir, &identity, &a);
        let repo = EventRepository::from_profile(profile.clone(), DOMAIN).unwrap();
        append_profiles(&repo);
        prepare_adoption(profile.database(), &a.public(), &b.public()).unwrap();
        finish_adoption(profile.database(), &b.public()).unwrap();
        drop(repo);
        drop(profile);
        let profile = open_storage(&dir, &identity, &b);
        profile
            .database()
            .transaction(|c| {
                c.execute(
                    "UPDATE participant_account_namespaces SET account=NULL WHERE account_id=?1",
                    [a.public().account_id()],
                )?;
                Ok(())
            })
            .unwrap();
        let repo = EventRepository::from_profile(profile.clone(), DOMAIN).unwrap();
        let token = prepare_compaction(&repo);
        assert_eq!(repo.apply_profile_maintenance(token).unwrap().dropped, 10);
        assert_eq!(fact_count(&profile, &a.public().ed25519_pub), 0);
        assert_eq!(fact_count(&profile, &b.public().ed25519_pub), 0);
    }
}
