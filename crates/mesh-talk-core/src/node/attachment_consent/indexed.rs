//! Current receive policy and exact offer decisions on the participant connection.
//! The single legacy file is published once; every decision remains account-local.
use super::{MAGIC, ReceiveClass, ReceiveDecision, Record};
use crate::{
    eventlog::{ConversationId, EventId, LogError},
    identity::account::AccountPublic,
    node::{
        filebook::{DownloadTurn, indexed::IndexedFileBook},
        transcript_repository::{ATTACHMENT_CONSENT, publication::PublishedHistorySource},
    },
    storage::{
        profile::{
            context::ProfileStorage,
            participant::event_ownership::{self, ParticipantEventOwner},
        },
        record_log::EncryptedRecordLog,
    },
};
use rusqlite::{Connection, OptionalExtension, params};
use std::{path::Path, sync::Arc};

pub(in crate::node) struct PublicationPolicy {
    pub(in crate::node) generation: u64,
    pub(in crate::node) decision: ReceiveDecision,
    pub(in crate::node) action_sequence: u64,
}

// Keep the original contact table as a read-only upgrade baseline after
// legacy import. A private edit (including reset to NULL) shadows it only
// in DMs. No contact enumeration or history rewrite is needed at startup.
const SCOPE_SCHEMA: &str = "
CREATE TABLE attachment_direct_policy(account TEXT NOT NULL REFERENCES attachment_policy_state(account),contact TEXT NOT NULL CHECK(length(contact)=32),auto INTEGER CHECK(auto IN(0,1)),PRIMARY KEY(account,contact)) WITHOUT ROWID;
CREATE TABLE attachment_group_policy(account TEXT NOT NULL REFERENCES attachment_policy_state(account),channel BLOB NOT NULL CHECK(length(channel)=32),auto INTEGER NOT NULL CHECK(auto IN(0,1)),PRIMARY KEY(account,channel)) WITHOUT ROWID;
CREATE TABLE attachment_auto_limits(account TEXT PRIMARY KEY REFERENCES attachment_policy_state(account),max_mib INTEGER NOT NULL CHECK(max_mib IN(10,50,100,500))) WITHOUT ROWID;
";
// A pause is a closed receive gate with an exact action sequence. A
// previous build sees a closed gate. A later accept or decline, including
// from an older build, supersedes the marker without reviving it.
const PAUSE_SCHEMA: &str = "
CREATE TABLE attachment_download_pauses(account TEXT NOT NULL,event BLOB NOT NULL CHECK(length(event)=32),sequence INTEGER NOT NULL CHECK(typeof(sequence)='integer' AND sequence>0),PRIMARY KEY(account,event),FOREIGN KEY(account,event) REFERENCES attachment_offer_decisions(account,event) ON DELETE CASCADE) WITHOUT ROWID;
";
const VIDEO_SCHEMA: &str = "CREATE TABLE attachment_video_policy(account TEXT PRIMARY KEY REFERENCES attachment_policy_state(account),auto INTEGER NOT NULL CHECK(auto IN(0,1))) WITHOUT ROWID;";
const SCHEMA: &str = "
CREATE TABLE attachment_policy_state(account TEXT PRIMARY KEY REFERENCES participant_account_namespaces(account_id),global_auto INTEGER NOT NULL CHECK(global_auto IN(0,1)),generation INTEGER NOT NULL CHECK(typeof(generation)='integer' AND generation>=0),next_sequence INTEGER NOT NULL CHECK(typeof(next_sequence)='integer' AND next_sequence>=0)) WITHOUT ROWID;
CREATE TABLE attachment_contact_policy(account TEXT NOT NULL REFERENCES attachment_policy_state(account),contact TEXT NOT NULL CHECK(length(contact)=32),auto INTEGER NOT NULL CHECK(auto IN(0,1)),PRIMARY KEY(account,contact)) WITHOUT ROWID;
CREATE TABLE attachment_offer_decisions(account TEXT NOT NULL REFERENCES attachment_policy_state(account),event BLOB NOT NULL CHECK(length(event)=32),accepted INTEGER NOT NULL CHECK(accepted IN(0,1)),sequence INTEGER NOT NULL CHECK(typeof(sequence)='integer' AND sequence>0),PRIMARY KEY(account,event),UNIQUE(account,sequence)) WITHOUT ROWID;
";
fn invalid(message: &str) -> LogError {
    LogError::CorruptFile(message.into())
}
fn active_on(c: &Connection) -> Result<AccountPublic, LogError> {
    let account: Vec<u8> = c.query_row(
        "SELECT account FROM participant_profile WHERE singleton=1",
        [],
        |r| r.get(0),
    )?;
    Ok(AccountPublic {
        ed25519_pub: account
            .try_into()
            .map_err(|_| invalid("invalid attachment policy account"))?,
    })
}
fn initialize_account_on(c: &Connection, account: &str) -> Result<(), LogError> {
    c.execute(
        "INSERT OR IGNORE INTO attachment_policy_state VALUES(?1,0,0,0)",
        [account],
    )?;
    Ok(())
}
fn put_on(c: &Connection, account: &str, record: Record) -> Result<(), LogError> {
    if let Record::Contact { account, .. } = &record
        && (account.len() != 32 || !account.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        return Err(LogError::Serialization("invalid account id".into()));
    }
    initialize_account_on(c, account)?;
    if c.execute("UPDATE attachment_policy_state SET generation=generation+1 WHERE account=?1 AND generation<9223372036854775807",[account])?!=1 { return Err(LogError::RepositoryCounterExhausted); }
    match record {
        Record::Global(auto) => {
            c.execute(
                "UPDATE attachment_policy_state SET global_auto=?2 WHERE account=?1",
                params![account, auto],
            )?;
        }
        Record::Contact {
            account: contact,
            auto: Some(auto),
        } => {
            c.execute("INSERT INTO attachment_contact_policy VALUES(?1,?2,?3) ON CONFLICT(account,contact) DO UPDATE SET auto=excluded.auto",params![account,contact,auto])?;
        }
        Record::Contact {
            account: contact,
            auto: None,
        } => {
            c.execute(
                "DELETE FROM attachment_contact_policy WHERE account=?1 AND contact=?2",
                params![account, contact],
            )?;
        }
        Record::File { event, accept } => {
            let sequence:Option<i64>=c.query_row("UPDATE attachment_policy_state SET next_sequence=next_sequence+1 WHERE account=?1 AND next_sequence<9223372036854775807 RETURNING next_sequence",[account],|r|r.get(0)).optional()?;
            let sequence = sequence.ok_or(LogError::RepositoryCounterExhausted)?;
            c.execute("INSERT INTO attachment_offer_decisions VALUES(?1,?2,?3,?4) ON CONFLICT(account,event) DO UPDATE SET accepted=excluded.accepted,sequence=excluded.sequence",params![account,event.as_bytes().as_slice(),accept,sequence])?;
        }
    }
    Ok(())
}

pub(crate) struct IndexedAttachmentConsent {
    source: PublishedHistorySource,
    owner: Option<ParticipantEventOwner>,
}
impl IndexedAttachmentConsent {
    pub(crate) fn authenticate_legacy(
        profile: &ProfileStorage,
        path: &Path,
        password: &str,
    ) -> Result<(), LogError> {
        PublishedHistorySource::authenticate_legacy::<Record>(
            profile,
            path,
            password,
            ATTACHMENT_CONSENT,
            MAGIC,
        )
    }
    pub(crate) fn from_profile(
        profile: Arc<ProfileStorage>,
        path: &Path,
        password: &str,
    ) -> Result<Self, LogError> {
        profile.database().transaction(|c| {
            let present: bool = c.query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='attachment_policy_state')",
                [],
                |r| r.get(0),
            )?;
            let registry: bool = c.query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='auxiliary_history_sources')",
                [],
                |r| r.get(0),
            )?;
            let imported = registry
                && c.query_row(
                    "SELECT EXISTS(SELECT 1 FROM auxiliary_history_sources WHERE kind=?1)",
                    [ATTACHMENT_CONSENT],
                    |r| r.get::<_, bool>(0),
                )?;
            if !present && !imported {
                c.execute_batch(SCHEMA)?;
            }
            crate::storage::profile::manifest::validate_ddl(c, SCHEMA)?;
            if !c.table_exists(None, "attachment_download_pauses")? {
                c.execute_batch(PAUSE_SCHEMA)?;
            }
            crate::storage::profile::manifest::validate_ddl(c, PAUSE_SCHEMA)?;
            if !c.table_exists(None, "attachment_video_policy")? {
                c.execute_batch(VIDEO_SCHEMA)?;
            }
            crate::storage::profile::manifest::validate_ddl(c, VIDEO_SCHEMA)?;
            if !c.table_exists(None, "attachment_direct_policy")? {
                c.execute_batch(SCOPE_SCHEMA)?;
            }
            crate::storage::profile::manifest::validate_ddl(c, SCOPE_SCHEMA)
        })?;
        let source = PublishedHistorySource::open(
            profile,
            path,
            password,
            ATTACHMENT_CONSENT,
            |c, path, password| {
                let mut namespace = None;
                let log = EncryptedRecordLog::<Record>::open_with_visitor(
                    path,
                    password,
                    MAGIC,
                    |record| {
                        if namespace.is_none() {
                            namespace = Some(event_ownership::legacy_source_namespace_on(
                                c,
                                "attachment consent",
                            )?);
                        }
                        put_on(
                            c,
                            namespace.as_deref().expect("resolved legacy namespace"),
                            record,
                        )
                    },
                )?;
                log.sync()
            },
        )?;
        let mut store = Self {
            source,
            owner: None,
        };
        // Bootstrap migration precedes the existing adoption publication. It may
        // import old facts, but only the final recapture can expose new effects.
        store.capture(true)?;
        Ok(store)
    }
    fn capture(&mut self, migration: bool) -> Result<(), LogError> {
        self.owner = self.source.profile().database().transaction(|c| {
            let active = active_on(c)?;
            initialize_account_on(c, &active.account_id())?;
            match event_ownership::capture_event_owner_on(c, &active) {
                Ok(owner) => Ok(Some(owner)),
                Err(LogError::StaleCursor) if migration => Ok(None),
                Err(error) => Err(error),
            }
        })?;
        Ok(())
    }
    pub(crate) fn recapture(&mut self) -> Result<(), LogError> {
        self.capture(false)
    }
    fn check_on<'a>(&'a self, c: &Connection) -> Result<&'a ParticipantEventOwner, LogError> {
        let owner = self.owner.as_ref().ok_or(LogError::StaleCursor)?;
        event_ownership::check_event_owner_on(c, owner)?;
        Ok(owner)
    }
    fn write(&mut self, record: Record) -> Result<(), LogError> {
        self.source.check_write()?;
        self.source.profile().database().transaction(|c| {
            let owner = self.check_on(c)?;
            put_on(c, &owner.namespace(), record)
        })
    }
    fn generation_on(c: &Connection, owner: &ParticipantEventOwner) -> Result<u64, LogError> {
        let value: i64 = c
            .prepare_cached("SELECT generation FROM attachment_policy_state WHERE account=?1")?
            .query_row([owner.namespace()], |r| r.get(0))?;
        u64::try_from(value).map_err(|_| invalid("invalid attachment policy generation"))
    }

    #[cfg(test)]
    pub(crate) fn generation(&self) -> Result<u64, LogError> {
        self.source
            .profile()
            .database()
            .read(|c| Self::generation_on(c, self.check_on(c)?))
    }
    fn video_auto_on(c: &Connection, owner: &ParticipantEventOwner) -> Result<bool, LogError> {
        Ok(
            c.prepare_cached("SELECT auto FROM attachment_video_policy WHERE account=?1")?
                .query_row([owner.namespace()], |row| row.get(0))
                .optional()?
                .unwrap_or(true),
        )
    }

    pub(super) fn video_auto(&self) -> Result<bool, LogError> {
        self.source
            .profile()
            .database()
            .read(|c| Self::video_auto_on(c, self.check_on(c)?))
    }

    fn change_preference(
        &self,
        apply: impl FnOnce(&Connection, &str) -> Result<(), LogError>,
    ) -> Result<(), LogError> {
        self.source.check_write()?;
        self.source.profile().database().transaction(|c| {
            let owner = self.check_on(c)?;
            let account = owner.namespace();
            if c.execute("UPDATE attachment_policy_state SET generation=generation+1 WHERE account=?1 AND generation<9223372036854775807", [&account])? != 1 {
                return Err(LogError::RepositoryCounterExhausted);
            }
            apply(c, &account)
        })
    }

    pub(super) fn set_video_auto(&mut self, auto: bool) -> Result<(), LogError> {
        self.change_preference(|c, account| {
            c.execute("INSERT INTO attachment_video_policy VALUES(?1,?2) ON CONFLICT(account) DO UPDATE SET auto=excluded.auto", params![account,auto])?;
            Ok(())
        })
    }

    pub(super) fn group_auto(&self, group: ConversationId) -> Result<Option<bool>, LogError> {
        self.source.profile().database().read(|c| {
            let owner = self.check_on(c)?;
            Ok(c.query_row(
                "SELECT auto FROM attachment_group_policy WHERE account=?1 AND channel=?2",
                params![owner.namespace(), group.as_bytes().as_slice()],
                |row| row.get(0),
            )
            .optional()?)
        })
    }

    pub(super) fn set_group_auto(
        &mut self,
        group: ConversationId,
        auto: Option<bool>,
    ) -> Result<(), LogError> {
        self.change_preference(|c, account| {
            let id = group.as_bytes().as_slice();
            if let Some(auto) = auto {
                c.execute("INSERT INTO attachment_group_policy VALUES(?1,?2,?3) ON CONFLICT(account,channel) DO UPDATE SET auto=excluded.auto",params![account,id,auto])?;
            } else {
                c.execute("DELETE FROM attachment_group_policy WHERE account=?1 AND channel=?2",params![account,id])?;
            }
            Ok(())
        })
    }

    pub(super) fn auto_limit(&self) -> Result<Option<u32>, LogError> {
        self.source.profile().database().read(|c| {
            let owner = self.check_on(c)?;
            Ok(c.query_row(
                "SELECT max_mib FROM attachment_auto_limits WHERE account=?1",
                [owner.namespace()],
                |row| row.get(0),
            )
            .optional()?)
        })
    }

    pub(super) fn set_auto_limit(&mut self, mib: Option<u32>) -> Result<(), LogError> {
        if !matches!(mib, None | Some(10 | 50 | 100 | 500)) {
            return Err(LogError::Serialization(
                "invalid attachment size limit".into(),
            ));
        }
        self.change_preference(|c, account| {
            if let Some(mib) = mib {
                c.execute("INSERT INTO attachment_auto_limits VALUES(?1,?2) ON CONFLICT(account) DO UPDATE SET max_mib=excluded.max_mib",params![account,mib])?;
            } else {
                c.execute("DELETE FROM attachment_auto_limits WHERE account=?1",[account])?;
            }
            Ok(())
        })
    }

    pub(crate) fn global_auto(&self) -> Result<bool, LogError> {
        self.source.profile().database().read(|c| {
            let owner = self.check_on(c)?;
            Ok(c.query_row(
                "SELECT global_auto FROM attachment_policy_state WHERE account=?1",
                [owner.namespace()],
                |r| r.get(0),
            )?)
        })
    }
    pub(crate) fn contact_auto(&self, contact: &str) -> Result<Option<bool>, LogError> {
        self.source.profile().database().read(|c| {
            let owner = self.check_on(c)?;
            Ok(c.query_row(
                "SELECT CASE WHEN d.contact IS NULL THEN old.auto ELSE d.auto END
                 FROM attachment_policy_state p
                 LEFT JOIN attachment_contact_policy old ON old.account=p.account AND old.contact=?2
                 LEFT JOIN attachment_direct_policy d ON d.account=p.account AND d.contact=?2
                 WHERE p.account=?1",
                params![owner.namespace(), contact],
                |row| row.get(0),
            )?)
        })
    }

    fn automatic_on(
        c: &Connection,
        owner: &ParticipantEventOwner,
        class: ReceiveClass,
        contact: &str,
    ) -> Result<bool, LogError> {
        let group = match class {
            ReceiveClass::Automatic => return Ok(true),
            ReceiveClass::Video { group } | ReceiveClass::Attachment { group, .. } => group,
        };
        // One indexed snapshot for a single authenticated offer. An inherited
        // group retains old "ask" restrictions, never an old automatic grant.
        let (global, preference, video, limit): (bool, Option<bool>, bool, Option<u32>) =
            c.prepare_cached("SELECT p.global_auto,
                CASE WHEN ?3 IS NULL THEN CASE WHEN d.contact IS NULL THEN old.auto ELSE d.auto END
                     WHEN g.auto IS NOT NULL THEN g.auto
                     WHEN old.auto=0 THEN 0 END,
                COALESCE(v.auto,1), l.max_mib
             FROM attachment_policy_state p
             LEFT JOIN attachment_contact_policy old ON old.account=p.account AND old.contact=?2
             LEFT JOIN attachment_direct_policy d ON d.account=p.account AND d.contact=?2 AND ?3 IS NULL
             LEFT JOIN attachment_group_policy g ON g.account=p.account AND g.channel=?3
             LEFT JOIN attachment_video_policy v ON v.account=p.account
             LEFT JOIN attachment_auto_limits l ON l.account=p.account
             WHERE p.account=?1")?.query_row(params![owner.namespace(),contact,group.as_ref().map(|g|g.as_bytes().as_slice())], |r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?)))?;
        Ok(match class {
            ReceiveClass::Automatic => true,
            ReceiveClass::Video { .. } => video && preference != Some(false),
            ReceiveClass::Attachment { size, .. } => {
                preference.unwrap_or(global)
                    && limit.is_none_or(|mib| size <= u64::from(mib) * 1024 * 1024)
            }
        })
    }

    pub(in crate::node) fn resolve(
        &self,
        class: ReceiveClass,
        explicit: Option<ReceiveDecision>,
        contact: &str,
    ) -> Result<ReceiveDecision, LogError> {
        class.resolve_with(explicit, || {
            self.source
                .profile()
                .database()
                .read(|c| Self::automatic_on(c, self.check_on(c)?, class, contact))
        })
    }

    #[cfg(test)]
    pub(crate) fn decision(&self, event: EventId) -> Result<Option<(bool, i64)>, LogError> {
        self.source.profile().database().read(|c|{
            let owner=self.check_on(c)?;
            Ok(c.query_row("SELECT accepted,sequence FROM attachment_offer_decisions WHERE account=?1 AND event=?2",params![owner.namespace(),event.as_bytes().as_slice()],|r|Ok((r.get(0)?,r.get(1)?))).optional()?)
        })
    }
    // Fixed typed keys keep STAT4 from recompiling the same lookup for
    // every offer. Bind the current account and file again on every call.
    const FILE_DECISION_SQL: &str = "
        SELECT d.accepted,d.sequence,EXISTS(
            SELECT 1 FROM attachment_download_pauses p
            WHERE p.account=d.account AND p.event=d.event AND p.sequence=d.sequence
        ) FROM attachment_offer_decisions d
        WHERE d.account=CAST(?1 AS TEXT) AND d.sequence=(
            SELECT MAX(d.sequence) FROM file_book_offers o
            JOIN attachment_offer_decisions d ON d.account=CAST(?1 AS TEXT) AND d.event=o.event
            WHERE o.account=CAST(?2 AS BLOB) AND o.file=CAST(?3 AS BLOB)
        )";

    /// MAX is a scalar aggregate over exact indexed joins; it never constructs
    /// an alias list or a sort proportional to retained file history.
    fn file_decision_on(
        c: &Connection,
        owner: &ParticipantEventOwner,
        file: ConversationId,
    ) -> Result<Option<(ReceiveDecision, u64)>, LogError> {
        let decision: Option<(bool, i64, bool)> = c
            .prepare_cached(Self::FILE_DECISION_SQL)?
            .query_row(
                params![
                    owner.namespace(),
                    owner.account().as_slice(),
                    file.as_bytes().as_slice()
                ],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        decision
            .map(|(accepted, sequence, paused)| {
                let state = if paused {
                    ReceiveDecision::Pending
                } else {
                    ReceiveDecision::from_accept(accepted)
                };
                u64::try_from(sequence)
                    .map(|sequence| (state, sequence))
                    .map_err(|_| invalid("invalid attachment decision sequence"))
            })
            .transpose()
    }

    pub(crate) fn file_decision(
        &self,
        file: ConversationId,
    ) -> Result<Option<ReceiveDecision>, LogError> {
        self.source.profile().database().read(|c| {
            Ok(Self::file_decision_on(c, self.check_on(c)?, file)?.map(|(decision, _)| decision))
        })
    }

    #[cfg(test)]
    pub(in crate::node) fn publication_policy(
        &self,
        file: ConversationId,
        class: ReceiveClass,
        contact: &str,
    ) -> Result<PublicationPolicy, LogError> {
        self.with_publication_policy(file, class, contact, |_, _, _| Ok(()))
            .map(|(policy, ())| policy)
    }

    /// The companion read must use this connection and match its checked
    /// participant and profile. Publication still fences the generation at commit.
    pub(in crate::node) fn with_publication_policy<T>(
        &self,
        file: ConversationId,
        class: ReceiveClass,
        contact: &str,
        read: impl FnOnce(&Connection, &ProfileStorage, &ParticipantEventOwner) -> Result<T, LogError>,
    ) -> Result<(PublicationPolicy, T), LogError> {
        self.source.profile().database().read(|c| {
            let owner = self.check_on(c)?;
            let generation = Self::generation_on(c, owner)?;
            let explicit = Self::file_decision_on(c, owner, file)?;
            let decision = class.resolve_with(explicit.map(|(decision, _)| decision), || {
                Self::automatic_on(c, owner, class, contact)
            })?;
            let policy = PublicationPolicy {
                generation,
                decision,
                action_sequence: explicit.map_or(0, |(_, sequence)| sequence),
            };
            Ok((policy, read(c, self.source.profile(), owner)?))
        })
    }

    pub(crate) fn set_global_auto(&mut self, auto: bool) -> Result<(), LogError> {
        self.write(Record::Global(auto))
    }
    pub(crate) fn set_contact_auto(
        &mut self,
        account: &str,
        auto: Option<bool>,
    ) -> Result<(), LogError> {
        if account.len() != 32 || !account.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(LogError::Serialization("invalid account id".into()));
        }
        self.change_preference(|c, owner| {
            // Only a legacy row needs a NULL shadow after a reset.
            if auto.is_none() && !c.query_row("SELECT EXISTS(SELECT 1 FROM attachment_contact_policy WHERE account=?1 AND contact=?2)",params![owner,account], |row|row.get::<_,bool>(0))? {
                c.execute("DELETE FROM attachment_direct_policy WHERE account=?1 AND contact=?2",params![owner,account])?;
            } else {
                c.execute("INSERT INTO attachment_direct_policy VALUES(?1,?2,?3) ON CONFLICT(account,contact) DO UPDATE SET auto=excluded.auto",params![owner,account,auto])?;
            }
            Ok(())
        })
    }
    // Read the policy and consume its cursor on one connection. An old turn
    // must never reset the cursor after a concurrent single-file decision.
    fn with_download_policy<T>(
        &self,
        book: &IndexedFileBook,
        operation: impl FnOnce(&Connection, &ParticipantEventOwner, u64) -> Result<T, LogError>,
    ) -> Result<T, LogError> {
        let profile = self.source.profile();
        profile.database().transaction(|c| {
            let owner = self.check_on(c)?;
            book.check_download_owner(profile, owner)?;
            operation(c, owner, Self::generation_on(c, owner)?)
        })
    }

    pub(in crate::node) fn begin_download_turn(
        &self,
        book: &IndexedFileBook,
    ) -> Result<DownloadTurn, LogError> {
        self.with_download_policy(book, |c, _, generation| {
            book.begin_download_turn_on(c, generation)
        })
    }

    pub(super) fn request_download_scan(&self, book: &IndexedFileBook) -> Result<(), LogError> {
        self.with_download_policy(book, |c, _, generation| {
            book.request_download_scan_on(c, generation)
        })
    }

    pub(super) fn decide_download(
        &mut self,
        book: &IndexedFileBook,
        file: ConversationId,
        event: EventId,
        decision: ReceiveDecision,
    ) -> Result<(), LogError> {
        self.source.check_write()?;
        self.with_download_policy(book, |c, owner, previous| {
            let account = owner.namespace();
            let accept = decision == ReceiveDecision::Accepted;
            put_on(c, &account, Record::File { event, accept })?;
            let args = params![account, event.as_bytes().as_slice()];
            if decision == ReceiveDecision::Pending {
                c.execute(
                    "INSERT OR REPLACE INTO attachment_download_pauses(account,event,sequence)
                     SELECT account,event,sequence FROM attachment_offer_decisions WHERE account=?1 AND event=?2",
                    args,
                )?;
            } else {
                c.execute("DELETE FROM attachment_download_pauses WHERE account=?1 AND event=?2", args)?;
            }
            book.queue_decision_on(c, file, event, previous)
        })
    }

    #[cfg(test)]
    pub(crate) fn decide(&mut self, event: EventId, accept: bool) -> Result<(), LogError> {
        self.write(Record::File { event, accept })
    }
    #[cfg(test)]
    pub(crate) fn status(
        &self,
        event: EventId,
        contact: &str,
    ) -> Result<ReceiveDecision, LogError> {
        self.resolve(
            ReceiveClass::Attachment {
                group: None,
                size: 1,
            },
            self.decision(event)?
                .map(|(accepted, _)| ReceiveDecision::from_accept(accepted)),
            contact,
        )
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::{
        identity::{account::Account, device::DeviceIdentity},
        storage::profile::{ProfileStorageLease, participant},
    };
    pub(in crate::node::attachment_consent) fn profile(
        root: &Path,
        device: &DeviceIdentity,
        account: &Account,
    ) -> Arc<ProfileStorage> {
        let profile = ProfileStorage::open_participant(
            ProfileStorageLease::acquire(root).unwrap(),
            &device.public(),
            &account.public(),
            &root.join("messages.log"),
            &root.join("sent.log"),
            "pw",
        )
        .unwrap();
        profile.complete_participant("pw", None).unwrap();
        drop(
            crate::eventlog::persist::PersistentEventLog::open_profile(profile.clone(), "pw")
                .unwrap(),
        );
        profile
    }
    #[test]
    fn scoped_receive_migration_preserves_old_asks_and_never_extends_private_grants() {
        use ReceiveDecision::{Accepted, Pending};
        let root = tempfile::tempdir().unwrap();
        let profile = profile(
            root.path(),
            &DeviceIdentity::generate(),
            &Account::generate(),
        );
        let path = root.path().join("consent.log");
        let sender = "a".repeat(32);
        let other = "b".repeat(32);
        let channel = ConversationId::new([7; 32]);
        let group = ReceiveClass::Attachment {
            group: Some(channel),
            size: 1,
        };
        let dm = ReceiveClass::Attachment {
            group: None,
            size: 1,
        };
        let mut legacy = super::super::AttachmentConsent::open(&path, "pw").unwrap();
        legacy.set_contact_auto(&sender, Some(true)).unwrap();
        legacy.set_contact_auto(&other, Some(false)).unwrap();
        drop(legacy);
        let open = || IndexedAttachmentConsent::from_profile(profile.clone(), &path, "pw").unwrap();
        let mut store = open();
        assert_eq!(store.resolve(dm, None, &sender).unwrap(), Accepted);
        assert_eq!(store.resolve(group, None, &sender).unwrap(), Pending);
        assert_eq!(store.group_auto(channel).unwrap(), None);
        store.set_contact_auto(&sender, None).unwrap();
        assert_eq!(store.resolve(dm, None, &sender).unwrap(), Pending);
        store.set_global_auto(true).unwrap();
        store.set_contact_auto(&other, Some(true)).unwrap();
        assert_eq!(store.resolve(dm, None, &other).unwrap(), Accepted);
        assert_eq!(store.resolve(group, None, &other).unwrap(), Pending);
        assert_eq!(
            store
                .resolve(
                    ReceiveClass::Video {
                        group: Some(channel)
                    },
                    None,
                    &other
                )
                .unwrap(),
            Pending
        );
        store.set_group_auto(channel, Some(true)).unwrap();
        assert_eq!(store.resolve(group, None, &other).unwrap(), Accepted);
        let second = ReceiveClass::Attachment {
            group: Some(ConversationId::new([8; 32])),
            size: 1,
        };
        assert_eq!(store.resolve(second, None, &other).unwrap(), Pending);
        drop(store);
        let mut store = open();
        assert_eq!(store.contact_auto(&sender).unwrap(), None);
        assert_eq!(store.group_auto(channel).unwrap(), Some(true));
        store.set_group_auto(channel, None).unwrap();
        assert_eq!(store.resolve(group, None, &other).unwrap(), Pending);
    }

    #[test]
    fn scoped_receive_size_limit_is_inclusive_and_independent_of_media_and_exact_actions() {
        use ReceiveDecision::{Accepted, Declined, Pending};
        let root = tempfile::tempdir().unwrap();
        let profile = profile(
            root.path(),
            &DeviceIdentity::generate(),
            &Account::generate(),
        );
        let path = root.path().join("consent.log");
        let sender = "a".repeat(32);
        let mut store =
            IndexedAttachmentConsent::from_profile(profile.clone(), &path, "pw").unwrap();
        assert_eq!(store.auto_limit().unwrap(), None);
        store.set_global_auto(true).unwrap();
        store.set_contact_auto(&sender, Some(true)).unwrap();
        store
            .set_group_auto(ConversationId::new([2; 32]), Some(true))
            .unwrap();
        store.set_auto_limit(Some(10)).unwrap();
        let generation = store.generation().unwrap();
        assert!(store.set_auto_limit(Some(11)).is_err());
        assert_eq!(store.generation().unwrap(), generation);
        drop(store);
        let mut store = IndexedAttachmentConsent::from_profile(profile, &path, "pw").unwrap();
        assert_eq!(store.auto_limit().unwrap(), Some(10));
        for group in [None, Some(ConversationId::new([2; 32]))] {
            let at = ReceiveClass::Attachment {
                group,
                size: 10 << 20,
            };
            let over = ReceiveClass::Attachment {
                group,
                size: (10 << 20) + 1,
            };
            assert_eq!(store.resolve(at, None, &sender).unwrap(), Accepted);
            assert_eq!(store.resolve(over, None, &sender).unwrap(), Pending);
            assert_eq!(
                store.resolve(over, Some(Accepted), &sender).unwrap(),
                Accepted
            );
            assert_eq!(
                store.resolve(at, Some(Declined), &sender).unwrap(),
                Declined
            );
            assert_eq!(
                store
                    .resolve(ReceiveClass::Video { group }, None, &sender)
                    .unwrap(),
                Accepted
            );
        }
        store.set_auto_limit(None).unwrap();
        assert_eq!(store.auto_limit().unwrap(), None);
    }

    #[test]
    fn indexed_attachment_policy_preserves_accounts_and_stale_generations() {
        let root = tempfile::tempdir().unwrap();
        let device = DeviceIdentity::generate();
        let a = Account::generate();
        let b = Account::generate();
        let profile = profile(root.path(), &device, &a);
        let path = root.path().join("consent.log");
        let event = EventId::new([1; 32]);
        let contact = "a".repeat(32);
        let mut old = IndexedAttachmentConsent::from_profile(profile.clone(), &path, "pw").unwrap();
        assert!(old.video_auto().unwrap());
        let group = ConversationId::new([3; 32]);
        old.set_group_auto(group, Some(true)).unwrap();
        old.set_auto_limit(Some(50)).unwrap();
        old.set_video_auto(false).unwrap();
        old.set_global_auto(true).unwrap();
        old.set_contact_auto(&contact, Some(false)).unwrap();
        old.decide(event, false).unwrap();
        let generation = old.generation().unwrap();
        participant::prepare_adoption(profile.database(), &a.public(), &b.public()).unwrap();
        participant::finish_adoption(profile.database(), &b.public()).unwrap();
        let mut other =
            IndexedAttachmentConsent::from_profile(profile.clone(), &path, "pw").unwrap();
        assert_eq!(other.group_auto(group).unwrap(), None);
        assert_eq!(other.auto_limit().unwrap(), None);
        assert!(other.video_auto().unwrap());
        assert!(!other.global_auto().unwrap());
        assert_eq!(other.contact_auto(&contact).unwrap(), None);
        assert_eq!(
            other.status(event, &contact).unwrap(),
            ReceiveDecision::Pending
        );
        other.decide(event, true).unwrap();
        assert!(matches!(
            old.publication_policy(
                ConversationId::new([1; 32]),
                ReceiveClass::Attachment {
                    group: None,
                    size: 1
                },
                &contact
            ),
            Err(LogError::StaleCursor)
        ));
        assert!(matches!(
            old.decide(event, true),
            Err(LogError::StaleCursor)
        ));
        participant::prepare_adoption(profile.database(), &b.public(), &a.public()).unwrap();
        participant::finish_adoption(profile.database(), &a.public()).unwrap();
        let resumed = IndexedAttachmentConsent::from_profile(profile, &path, "pw").unwrap();
        assert_eq!(resumed.generation().unwrap(), generation);
        assert_eq!(resumed.group_auto(group).unwrap(), Some(true));
        assert_eq!(resumed.auto_limit().unwrap(), Some(50));
        assert!(!resumed.video_auto().unwrap());
        assert!(resumed.global_auto().unwrap());
        assert_eq!(resumed.contact_auto(&contact).unwrap(), Some(false));
        assert_eq!(
            resumed.status(event, &contact).unwrap(),
            ReceiveDecision::Declined
        );
        assert!(matches!(old.global_auto(), Err(LogError::StaleCursor)));
        assert!(matches!(
            other.decide(event, false),
            Err(LogError::StaleCursor)
        ));
    }
    #[test]
    fn file_decision_reuses_the_plan_across_missing_offers() {
        use rusqlite::StatementStatus;
        let root = tempfile::tempdir().unwrap();
        let peer = DeviceIdentity::generate();
        let proof =
            crate::discovery::Announce::new_with_account(&peer, &Account::generate(), "Peer", 9);
        let (node, _, _) = crate::node::test_support::node_with_files(
            root.path(),
            DeviceIdentity::generate(),
            Account::generate(),
            &proof,
        );
        let policy = node.attachment_consent.lock().unwrap();
        let db = node.storage.database();
        db.read(|c| {
            c.flush_prepared_statement_cache();
            Ok(())
        })
        .unwrap();
        for key in 1..=8 {
            assert_eq!(
                policy
                    .file_decision(ConversationId::new([key; 32]))
                    .unwrap(),
                None
            );
        }
        db.read(|c| {
            let query = c.prepare_cached(IndexedAttachmentConsent::FILE_DECISION_SQL)?;
            assert_eq!(query.get_status(StatementStatus::Run), 8);
            assert_eq!(query.get_status(StatementStatus::RePrepare), 0);
            assert_eq!(query.get_status(StatementStatus::FullscanStep), 0);
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn indexed_attachment_policy_failed_write_keeps_decision_and_generation() {
        let root = tempfile::tempdir().unwrap();
        let device = DeviceIdentity::generate();
        let account = Account::generate();
        let profile = profile(root.path(), &device, &account);
        let path = root.path().join("consent.log");
        let mut consent =
            IndexedAttachmentConsent::from_profile(profile.clone(), &path, "pw").unwrap();
        let event = EventId::new([2; 32]);
        consent.decide(event, false).unwrap();
        let generation = consent.generation().unwrap();
        profile.database().transaction(|c|{c.execute_batch("CREATE TRIGGER fail_attachment_decision BEFORE UPDATE ON attachment_offer_decisions BEGIN SELECT RAISE(ABORT,'injected consent failure'); END")?;Ok(())}).unwrap();
        assert!(consent.decide(event, true).is_err());
        assert_eq!(consent.generation().unwrap(), generation);
        assert_eq!(
            consent.decision(event).unwrap().map(|(value, _)| value),
            Some(false)
        );
        profile
            .database()
            .transaction(|c| {
                c.execute_batch("DROP TRIGGER fail_attachment_decision")?;
                Ok(())
            })
            .unwrap();
        consent.decide(event, true).unwrap();
        assert_eq!(consent.generation().unwrap(), generation + 1);
        drop(consent);
        let reopened = IndexedAttachmentConsent::from_profile(profile, &path, "pw").unwrap();
        assert_eq!(
            reopened.status(event, &"a".repeat(32)).unwrap(),
            ReceiveDecision::Accepted
        );
    }
    #[test]
    fn indexed_attachment_import_rejects_ambiguous_accounts_and_preserves_source() {
        let root = tempfile::tempdir().unwrap();
        let device = DeviceIdentity::generate();
        let a = Account::generate();
        let b = Account::generate();
        let profile = profile(root.path(), &device, &a);
        let path = root.path().join("consent.log");
        let mut legacy = super::super::AttachmentConsent::open(&path, "pw").unwrap();
        legacy.set_global_auto(true).unwrap();
        drop(legacy);
        let original = std::fs::read(&path).unwrap();
        participant::prepare_adoption(profile.database(), &a.public(), &b.public()).unwrap();
        participant::finish_adoption(profile.database(), &b.public()).unwrap();
        assert!(
            matches!(IndexedAttachmentConsent::from_profile(profile.clone(),&path,"pw"),Err(LogError::CorruptFile(error)) if error.contains("ownership is unavailable"))
        );
        assert_eq!(std::fs::read(&path).unwrap(), original);
        let count: i64 = profile
            .database()
            .read(|c| {
                Ok(
                    c.query_row("SELECT count(*) FROM attachment_offer_decisions", [], |r| {
                        r.get(0)
                    })?,
                )
            })
            .unwrap();
        assert_eq!(count, 0);
        // Retrying must preserve the ownership error, never turn it into empty state.
        let empty =
            IndexedAttachmentConsent::from_profile(profile, &root.path().join("consent.log"), "pw");
        assert!(
            empty.is_err(),
            "an existing ambiguous source must not become an empty successful policy"
        );
    }
    #[test]
    fn indexed_attachment_empty_legacy_source_needs_no_guessed_owner() {
        let root = tempfile::tempdir().unwrap();
        let device = DeviceIdentity::generate();
        let first = Account::generate();
        let second = Account::generate();
        let profile = profile(root.path(), &device, &first);
        participant::prepare_adoption(profile.database(), &first.public(), &second.public())
            .unwrap();
        participant::finish_adoption(profile.database(), &second.public()).unwrap();
        let policy =
            IndexedAttachmentConsent::from_profile(profile, &root.path().join("consent.log"), "pw")
                .unwrap();
        assert!(!policy.global_auto().unwrap());
        assert_eq!(policy.generation().unwrap(), 0);
        assert_eq!(policy.decision(EventId::new([9; 32])).unwrap(), None);
    }

    #[test]
    fn indexed_attachment_import_keeps_authenticated_previous_owner() {
        let root = tempfile::tempdir().unwrap();
        let device = DeviceIdentity::generate();
        let previous = Account::generate();
        let current = Account::generate();
        let path = root.path().join("consent.log");
        let event = EventId::new([3; 32]);
        let mut legacy = super::super::AttachmentConsent::open(&path, "pw").unwrap();
        legacy.set_global_auto(true).unwrap();
        legacy.decide(event, false).unwrap();
        drop(legacy);
        let profile = ProfileStorage::open_participant(
            ProfileStorageLease::acquire(root.path()).unwrap(),
            &device.public(),
            &current.public(),
            &root.path().join("messages.log"),
            &root.path().join("sent.log"),
            "pw",
        )
        .unwrap();
        profile
            .complete_participant("pw", Some(&previous.account_id()))
            .unwrap();
        let mut consent =
            IndexedAttachmentConsent::from_profile(profile.clone(), &path, "pw").unwrap();
        assert!(matches!(consent.global_auto(), Err(LogError::StaleCursor)));
        drop(
            crate::eventlog::persist::PersistentEventLog::open_profile(profile.clone(), "pw")
                .unwrap(),
        );
        participant::finish_adoption(profile.database(), &current.public()).unwrap();
        consent.recapture().unwrap();
        assert!(!consent.global_auto().unwrap());
        assert_eq!(consent.decision(event).unwrap(), None);
        participant::prepare_adoption(profile.database(), &current.public(), &previous.public())
            .unwrap();
        participant::finish_adoption(profile.database(), &previous.public()).unwrap();
        let old = IndexedAttachmentConsent::from_profile(profile, &path, "pw").unwrap();
        assert!(old.global_auto().unwrap());
        assert_eq!(
            old.status(event, &"a".repeat(32)).unwrap(),
            ReceiveDecision::Declined
        );
    }
}
