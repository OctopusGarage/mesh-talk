//! Optional transfer hints. Persistent inner-event evidence is rechecked only
//! for the active mailbox; session-only progress never survives a restart.
use crate::eventlog::{ConversationId, EventId, LogError, persist::PersistentEventLog};
use crate::identity::device::PublicIdentity;
use crate::node::transcript_repository::{
    OPAQUE_RECEIVE_HINTS, publication::PublishedHistorySource,
};
use crate::storage::{profile::context::ProfileStorage, record_log::EncryptedRecordLog};
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::Arc,
};

mod checkpoints;

const MAGIC: &[u8; 6] = b"MTORC1";
const MAX_BYTES: u64 = 64 * 1024 * 1024;
const MAX_ENTRIES: usize = 250_000;

#[derive(Serialize, Deserialize)]
struct Record {
    device: PublicIdentity,
    account: String,
    mailbox: ConversationId,
    outer: EventId,
    inner: EventId,
}

const SCHEMA: &str = "
CREATE TABLE opaque_hint_owner(singleton INTEGER PRIMARY KEY CHECK(singleton=1),ed25519 BLOB NOT NULL CHECK(length(ed25519)=32),x25519 BLOB NOT NULL CHECK(length(x25519)=32),account TEXT NOT NULL,records INTEGER NOT NULL DEFAULT 0 CHECK(records>=0),bytes INTEGER NOT NULL DEFAULT 0 CHECK(bytes>=0));
CREATE TABLE opaque_retained_hints(mailbox BLOB NOT NULL CHECK(length(mailbox)=32),outer_id BLOB NOT NULL CHECK(length(outer_id)=32),inner_id BLOB NOT NULL CHECK(length(inner_id)=32),PRIMARY KEY(mailbox,outer_id)) WITHOUT ROWID;
CREATE TABLE opaque_session_hints(mailbox BLOB NOT NULL CHECK(length(mailbox)=32),outer_id BLOB NOT NULL CHECK(length(outer_id)=32),session BLOB NOT NULL CHECK(length(session)=16),inner_id BLOB CHECK(inner_id IS NULL OR length(inner_id)=32),PRIMARY KEY(mailbox,outer_id)) WITHOUT ROWID;
CREATE INDEX opaque_session_epochs ON opaque_session_hints(session,mailbox,outer_id);
CREATE TABLE opaque_session_usage(singleton INTEGER PRIMARY KEY CHECK(singleton=1),records INTEGER NOT NULL DEFAULT 0 CHECK(records>=0));
";

// Runtime progress is deliberately volatile. Keep the deployed main schema for
// compatibility, but never renew session-only hints in its durable WAL.
const SESSION_SCHEMA: &str = "
CREATE TEMP TABLE IF NOT EXISTS opaque_runtime_session_hints(mailbox BLOB NOT NULL CHECK(length(mailbox)=32),outer_id BLOB NOT NULL CHECK(length(outer_id)=32),session BLOB NOT NULL CHECK(length(session)=16),inner_id BLOB CHECK(inner_id IS NULL OR length(inner_id)=32),PRIMARY KEY(mailbox,outer_id)) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS temp.opaque_runtime_session_epochs ON opaque_runtime_session_hints(session,mailbox,outer_id);
CREATE TEMP TABLE IF NOT EXISTS opaque_runtime_session_usage(singleton INTEGER PRIMARY KEY CHECK(singleton=1),records INTEGER NOT NULL DEFAULT 0 CHECK(records>=0));
INSERT OR IGNORE INTO temp.opaque_runtime_session_usage(singleton) VALUES(1);
";

const RETAINED_PAGE: usize = 128;
const SESSION_PAGE: usize = 128;
const RECORDED_GROUPS: usize = 32;
const RECORDED_LIMIT: usize = RETAINED_PAGE * RECORDED_GROUPS;

// Only confirmed append-only keys from this open profile. The tag groups
// consecutive admissions so one overflow costs one bounded eviction, not
// another preflight of every mailbox. No second copy of the keys is kept.
#[derive(Default)]
struct RecordedHints {
    keys: HashMap<(ConversationId, EventId), u8>,
    group: u8,
    rotation: u32,
}

impl RecordedHints {
    fn insert(&mut self, mailbox: ConversationId, outer: EventId) {
        // The caller supplies a confirmed key currently absent from the set.
        if self.keys.len() == RECORDED_LIMIT {
            // FIFO can evict exactly the next page on every sweep. Advance
            // by the golden ratio and fold high and low bits so the victim
            // sequence does not repeat after one pass over the groups.
            self.rotation = self.rotation.wrapping_add(0x9e37_79b9);
            const { assert!(RECORDED_GROUPS == 32) };
            self.group = ((self.rotation >> 27) ^ (self.rotation & 31)) as u8;
            self.keys.retain(|_, tag| *tag != self.group);
            debug_assert_eq!(self.keys.len(), RECORDED_LIMIT - RETAINED_PAGE);
        } else if self.keys.len().is_multiple_of(RETAINED_PAGE) {
            self.group = (self.keys.len() / RETAINED_PAGE) as u8;
        }
        let old = self.keys.insert((mailbox, outer), self.group);
        debug_assert!(old.is_none());
    }
}

// Exact TEMP comparisons can rotate in singletons or pages. Each key owns one
// slot, with no second copy of the keys or heap allocation for a victim list.
#[derive(Default)]
struct SessionComparisons {
    stamp: Option<(u64, u64)>,
    slots: HashMap<(ConversationId, EventId, Option<EventId>), u8>,
    // A set bit names one live slot. Each group contains 16 consecutive slots.
    occupied: u128,
    rotation: u32,
}

impl SessionComparisons {
    fn covers(
        &mut self,
        stamp: Option<(u64, u64)>,
        mailbox: ConversationId,
        page: &[(EventId, Option<EventId>)],
    ) -> bool {
        if self.stamp != stamp {
            self.slots.clear();
            self.occupied = 0;
            self.rotation = 0;
            self.stamp = stamp;
        }
        stamp.is_some()
            && page
                .iter()
                .all(|&(outer, inner)| self.slots.contains_key(&(mailbox, outer, inner)))
    }

    fn admit(&mut self, mailbox: ConversationId, mut page: Vec<(EventId, Option<EventId>)>) {
        const { assert!(SESSION_PAGE == u128::BITS as usize) };
        let key = |(outer, inner)| (mailbox, outer, inner);
        if self.slots.len() + page.len() > SESSION_PAGE {
            // Count distinct new bindings. Never displace an existing hit
            // needed by the just-validated page, even when the page overlaps.
            page.sort_unstable();
            page.dedup();
            let mut protected = 0u128;
            page.retain(|&pair| {
                if let Some(&slot) = self.slots.get(&key(pair)) {
                    protected |= 1 << slot;
                    false
                } else {
                    true
                }
            });
            if self.slots.len() + page.len() > SESSION_PAGE {
                // Retire consecutive admissions together. Rotate the start as
                // in RecordedHints to avoid evicting the next ordered page.
                self.rotation = self.rotation.wrapping_add(0x9e37_79b9);
                let start = ((self.rotation >> 29) ^ (self.rotation & 7)) * 16;
                for offset in (0..u128::BITS).step_by(16) {
                    let group = u128::from(u16::MAX).rotate_left(start + offset);
                    self.occupied &= !(group & !protected);
                    if self.occupied.count_zeros() as usize >= page.len() {
                        break;
                    }
                }
                self.slots
                    .retain(|_, slot| self.occupied & (1 << *slot) != 0);
            }
        }
        for pair in page {
            let slot = self.occupied.trailing_ones() as u8;
            let index = self.slots.entry(key(pair)).or_insert(slot);
            self.occupied |= 1 << *index;
        }
    }
}

pub(super) struct OpaqueReceiveCache {
    profile: Option<Arc<ProfileStorage>>,
    source: Option<PublishedHistorySource>,
    session: [u8; 16],
    record_bytes: u64,
    session_cleaned: bool,
    // One open run. Only a successful exact TEMP read admits an entry.
    // Never used by seen(), delivery, consent, retention or HAVE selection.
    confirmed_progress: SessionComparisons,
    checkpoints_ready: bool,
    publication_reserve_ready: bool,
    publication_prefixes_ready: bool,
    // Append-only SQL keys, scoped to this open owner. This only suppresses
    // duplicate inserts, never a retention check, a relay probe or delivery.
    recorded: RecordedHints,
    #[cfg(test)]
    retained_preflights: usize,
    #[cfg(test)]
    retained_preflight_keys: usize,
    protected_usage: checkpoints::ProtectedUsage,
    wrapper_reads: std::cell::RefCell<checkpoints::WrapperReads>,
}

impl OpaqueReceiveCache {
    fn path(log_path: &Path) -> PathBuf {
        let mut path = log_path.as_os_str().to_os_string();
        path.push(".opaque-receive");
        path.into()
    }

    /// A corrupt/foreign optional legacy cache remains untouched and cannot
    /// prevent login. Session progress remains available independently.
    pub(super) fn open(
        profile: Arc<ProfileStorage>,
        log_path: &Path,
        password: &str,
        device: &PublicIdentity,
        account: &str,
    ) -> Self {
        let session = *uuid::Uuid::new_v4().as_bytes();
        let mut owner = Self {
            profile: None,
            source: None,
            session,
            record_bytes: 0,
            session_cleaned: false,
            confirmed_progress: SessionComparisons::default(),
            checkpoints_ready: false,
            publication_reserve_ready: false,
            publication_prefixes_ready: false,
            recorded: RecordedHints::default(),
            #[cfg(test)]
            retained_preflights: 0,
            #[cfg(test)]
            retained_preflight_keys: 0,
            protected_usage: Default::default(),
            wrapper_reads: Default::default(),
        };
        if let Err(error) = Self::initialize(&profile) {
            log::debug!("opaque receive hints unavailable: {error}");
            return owner;
        }
        owner.profile = Some(profile.clone());
        let zero = [0; 32];
        let record = Record {
            device: device.clone(),
            account: account.to_owned(),
            mailbox: ConversationId::new(zero),
            outer: EventId::new(zero),
            inner: EventId::new(zero),
        };
        owner.record_bytes = bincode::serialized_size(&record).expect("fixed cache record") + 32;
        match Self::publish(profile, log_path, password, device, account) {
            Ok(source) => owner.source = Some(source),
            Err(error) => log::debug!("opaque receive cache unavailable: {error}"),
        }
        if let Some(source) = &owner.source {
            match checkpoints::initialize(source.profile()) {
                Ok(()) => {
                    owner.checkpoints_ready = true;
                    owner.publication_reserve_ready =
                        checkpoints::initialize_reserve(source.profile()).is_ok();
                    owner.publication_prefixes_ready =
                        checkpoints::initialize_prefixes(source.profile()).is_ok();
                }
                Err(error) => log::debug!("opaque checkpoint cache unavailable: {error}"),
            }
        }
        owner
    }

    fn initialize(profile: &ProfileStorage) -> Result<(), LogError> {
        profile.database().transaction(|c| {
            let exists: bool = c.query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='opaque_hint_owner')",
                [],
                |r| r.get(0),
            )?;
            if !exists {
                c.execute_batch(SCHEMA)?;
                c.execute("INSERT INTO opaque_session_usage(singleton) VALUES(1)", [])?;
            }
            crate::storage::profile::manifest::validate_ddl(c, SCHEMA)?;
            let temp_store: i64 = c.pragma_query_value(None, "temp_store", |row| row.get(0))?;
            if temp_store != 2 {
                return Err(invalid(
                    "runtime hints require memory-backed temporary storage",
                ));
            }
            c.execute_batch(SESSION_SCHEMA)?;
            Ok(())
        })
    }

    fn publish(
        profile: Arc<ProfileStorage>,
        log_path: &Path,
        password: &str,
        device: &PublicIdentity,
        account: &str,
    ) -> Result<PublishedHistorySource, LogError> {
        let source = PublishedHistorySource::open(
            profile,
            &OpaqueReceiveCache::path(log_path),
            password,
            OPAQUE_RECEIVE_HINTS,
            |c, path, password| {
                if std::fs::metadata(path).is_ok_and(|metadata| metadata.len() > MAX_BYTES) {
                    return Err(invalid("opaque receive cache byte limit"));
                }
                c.execute("INSERT INTO opaque_hint_owner(singleton,ed25519,x25519,account) VALUES(1,?1,?2,?3)", params![device.ed25519_pub.as_slice(),device.x25519_pub.as_slice(),account])?;
                let mut records = 0;
                let log = EncryptedRecordLog::<Record>::open_with_visitor(
                    path,
                    password,
                    MAGIC,
                    |record| {
                        records += 1;
                        if records > MAX_ENTRIES {
                            return Err(invalid("opaque receive cache entry limit"));
                        }
                        if record.device != *device || record.account != account {
                            return Err(invalid("opaque receive cache owner mismatch"));
                        }
                        let bytes =
                            bincode::serialized_size(&record).expect("fixed cache record") + 32;
                        if !Self::put_page_on(
                            c,
                            record.mailbox,
                            std::iter::once((record.outer, record.inner)),
                            &[record.outer.as_bytes()],
                            bytes,
                        )? {
                            return Err(invalid("opaque receive cache byte limit"));
                        }
                        Ok(())
                    },
                )?;
                log.sync()
            },
        )?;
        let matches = source.profile().database().read(|c| {
            Ok(c.query_row("SELECT ed25519=?1 AND x25519=?2 AND account=?3 FROM opaque_hint_owner WHERE singleton=1",params![device.ed25519_pub.as_slice(),device.x25519_pub.as_slice(),account],|r|r.get::<_,bool>(0))?)
        })?;
        if !matches {
            return Err(invalid("opaque receive cache owner mismatch"));
        }
        Ok(source)
    }

    fn retained_page_present(
        c: &Connection,
        mailbox: ConversationId,
        ids: &[&[u8; 32]],
    ) -> Result<bool, LogError> {
        debug_assert!((1..=RETAINED_PAGE).contains(&ids.len()));
        let placeholders = vec!["?"; ids.len()].join(",");
        let mut statement = c.prepare_cached(&format!(
            "SELECT count(*) FROM opaque_retained_hints WHERE mailbox=? AND outer_id IN ({placeholders})"
        ))?;
        let bindings = std::iter::once(mailbox.as_bytes().as_slice())
            .chain(ids.iter().map(|id| id.as_slice()));
        let retained: i64 =
            statement.query_row(rusqlite::params_from_iter(bindings), |row| row.get(0))?;
        Ok(retained == ids.len() as i64)
    }

    // Keep input order for first bindings and the prefix that fits. The
    // sorted, distinct preflight ids only establish page completeness.
    fn put_page_on(
        c: &Connection,
        mailbox: ConversationId,
        pairs: impl Iterator<Item = (EventId, EventId)>,
        ids: &[&[u8; 32]],
        bytes: u64,
    ) -> Result<bool, LogError> {
        let (mut count, mut charged): (i64, i64) = c.query_row(
            "SELECT records,bytes FROM opaque_hint_owner WHERE singleton=1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let bytes =
            i64::try_from(bytes).map_err(|_| invalid("opaque hint record exceeds SQL range"))?;
        let mut insert = c.prepare_cached(
            "INSERT INTO opaque_retained_hints VALUES(?1,?2,?3) ON CONFLICT(mailbox,outer_id) DO NOTHING",
        )?;
        let initial = count;
        let mut complete = true;
        for (outer, inner) in pairs {
            if count >= MAX_ENTRIES as i64 || charged.saturating_add(bytes) > MAX_BYTES as i64 {
                // Remaining keys can all be duplicates. Check once against
                // this transaction, including the prefix just inserted.
                complete = Self::retained_page_present(c, mailbox, ids)?;
                break;
            }
            if insert.execute(params![
                mailbox.as_bytes().as_slice(),
                outer.as_bytes().as_slice(),
                inner.as_bytes().as_slice()
            ])? == 1
            {
                count += 1;
                charged += bytes;
            }
        }
        if count != initial
            && c.execute(
                "UPDATE opaque_hint_owner SET records=?1,bytes=?2 WHERE singleton=1",
                [count, charged],
            )? != 1
        {
            return Err(invalid("missing opaque hint owner"));
        }
        Ok(complete)
    }

    /// Materialization is confined to one active protocol round and the
    /// existing mailbox ID budget. Ordinary open reads no hint rows.
    pub(super) fn seen(
        &self,
        mailbox: ConversationId,
        log: &PersistentEventLog,
    ) -> Result<HashSet<EventId>, LogError> {
        let Some(profile) = &self.profile else {
            return Ok(HashSet::new());
        };
        let mut seen = HashSet::new();
        let mut after: Option<EventId> = None;
        loop {
            let page = profile.database().read(|c| {
                let mut statement = c.prepare_cached("SELECT outer_id,inner_id FROM temp.opaque_runtime_session_hints WHERE mailbox=?1 AND outer_id>?2 AND session=?3 ORDER BY outer_id LIMIT 128")?;
                let mut rows = statement.query(params![mailbox.as_bytes().as_slice(),after.as_ref().map(|id|id.as_bytes().as_slice()).unwrap_or(&[]),self.session.as_slice()])?;
                let mut result = Vec::with_capacity(128);
                while let Some(row) = rows.next()? { let inner = if matches!(row.get_ref(1)?, rusqlite::types::ValueRef::Null) { None } else { Some(id(row,1)?) };
                    result.push((id(row, 0)?, inner)); }
                Ok(result)
            })?;
            if page.is_empty() {
                break;
            }
            for (outer, inner) in page {
                after = Some(outer);
                if match inner {
                    Some(inner) => log.has(&inner)?,
                    None => true,
                } {
                    seen.insert(outer);
                }
            }
        }
        if self.source.is_none() {
            return Ok(seen);
        }
        after = None;
        while seen.len() < MAX_ENTRIES {
            let page = profile.database().read(|c| {
                let mut statement = c.prepare_cached("SELECT outer_id,inner_id FROM opaque_retained_hints WHERE mailbox=?1 AND outer_id>?2 ORDER BY outer_id LIMIT 128")?;
                let mut rows = statement.query(params![mailbox.as_bytes().as_slice(),after.as_ref().map(|id|id.as_bytes().as_slice()).unwrap_or(&[])])?;
                let mut result = Vec::with_capacity(128);
                while let Some(row) = rows.next()? { result.push((id(row,0)?,id(row,1)?)); }
                Ok(result)
            })?;
            if page.is_empty() {
                break;
            }
            for (outer, inner) in page {
                after = Some(outer);
                if log.has(&inner)? {
                    seen.insert(outer);
                }
                if seen.len() == MAX_ENTRIES {
                    break;
                }
            }
        }
        Ok(seen)
    }

    pub(super) fn remember(&mut self, mailbox: ConversationId, pairs: &[(EventId, EventId)]) {
        if pairs.is_empty() {
            return;
        }
        let persisted: Result<bool, LogError> = if let Some(source) = &self.source {
            (|| {
                for page in pairs.chunks(RETAINED_PAGE) {
                    source.check_barrier()?;
                    // A mixed page needs SQL only for keys not yet confirmed
                    // by this append-only owner. Keep the barrier above even
                    // when every key is warm.
                    let mut ids: Vec<_> = page
                        .iter()
                        .filter(|(outer, _)| !self.recorded.keys.contains_key(&(mailbox, *outer)))
                        .map(|(outer, _)| outer.as_bytes())
                        .collect();
                    if ids.is_empty() {
                        continue;
                    }
                    ids.sort_unstable();
                    ids.dedup();
                    #[cfg(test)]
                    {
                        self.retained_preflights += 1;
                        self.retained_preflight_keys += ids.len();
                    }
                    let unchanged = source
                        .profile()
                        .database()
                        .read(|c| Self::retained_page_present(c, mailbox, &ids))?;
                    if !unchanged {
                        // Parent synchronization stays outside the shared SQL guard.
                        source.check_write()?;
                        let cold = page.iter().copied().filter(|(outer, _)| {
                            !self.recorded.keys.contains_key(&(mailbox, *outer))
                        });
                        let complete = source.profile().database().retained_hint_transaction(
                            &mut self.wrapper_reads.get_mut().revision,
                            |c| Self::put_page_on(c, mailbox, cold, &ids, self.record_bytes),
                        )?;
                        if !complete {
                            return Ok(false);
                        }
                    }
                    // Only a complete page can supply new confirmations.
                    let overflow = self.recorded.keys.len() + ids.len() > RECORDED_LIMIT;
                    for outer in ids {
                        self.recorded.insert(mailbox, EventId::new(*outer));
                    }
                    if overflow {
                        // Rotation can evict hits or the just-admitted prefix.
                        // It frees one full page, so restoring this page's
                        // missing keys cannot trigger a second rotation.
                        for &(outer, _) in page {
                            if !self.recorded.keys.contains_key(&(mailbox, outer)) {
                                self.recorded.insert(mailbox, outer);
                            }
                        }
                    }
                }
                Ok(true)
            })()
        } else {
            Ok(false)
        };
        if let Err(error) = &persisted {
            log::debug!("opaque receive hint write deferred: {error}");
        }
        if !matches!(persisted, Ok(true)) {
            self.remember_progress(
                mailbox,
                pairs.iter().map(|(outer, inner)| (*outer, Some(*inner))),
            );
        }
    }

    pub(super) fn remember_session(&mut self, mailbox: ConversationId, ids: &[EventId]) {
        self.remember_progress(mailbox, ids.iter().map(|id| (*id, None)));
    }

    fn remember_progress(
        &mut self,
        mailbox: ConversationId,
        mut progress: impl Iterator<Item = (EventId, Option<EventId>)>,
    ) {
        let Some(profile) = &self.profile else {
            return;
        };
        loop {
            let page: Vec<_> = progress.by_ref().take(SESSION_PAGE).collect();
            if page.is_empty() {
                break;
            }
            // Once old-session cleanup is complete, a bounded exact read can
            // avoid a no-op transaction and authorizer-induced SQL reprepare.
            // A miss or read failure retains the original transactional recheck.
            if self.session_cleaned {
                // Capture before the read. A commit racing the read or its
                // admission makes this stamp cold on the next call.
                let stamp = profile.database().session_progress_stamp();
                if self.confirmed_progress.covers(stamp, mailbox, &page) {
                    continue;
                }
                let unchanged = profile.database().read(|c| {
                    let mut statement = c.prepare_cached("SELECT EXISTS(SELECT 1 FROM temp.opaque_runtime_session_hints WHERE mailbox=?1 AND outer_id=?2 AND session=?3 AND inner_id IS ?4)")?;
                    for (outer, inner) in &page {
                        if !statement.query_row(params![mailbox.as_bytes().as_slice(), outer.as_bytes().as_slice(), self.session.as_slice(), inner.as_ref().map(|id| id.as_bytes().as_slice())], |row| row.get::<_, bool>(0))? {
                            return Ok(false);
                        }
                    }
                    Ok(true)
                });
                if matches!(unchanged, Ok(true)) {
                    if stamp.is_some() {
                        self.confirmed_progress.admit(mailbox, page);
                    }
                    continue;
                }
            }
            let result = profile.database().session_progress_transaction(|c| {
                // Retire a bounded batch of another run's optional hints.
                let removed = if self.session_cleaned { 0 } else {
                    c.execute("DELETE FROM temp.opaque_runtime_session_hints WHERE (mailbox,outer_id) IN (SELECT mailbox,outer_id FROM temp.opaque_runtime_session_hints WHERE session<?1 UNION ALL SELECT mailbox,outer_id FROM temp.opaque_runtime_session_hints WHERE session>?1 LIMIT 128)", [self.session.as_slice()])?
                };
                if removed != 0 {
                    c.execute("UPDATE temp.opaque_runtime_session_usage SET records=records-?1 WHERE singleton=1", [removed as i64])?;
                }
                let mut count: i64 = c.query_row("SELECT records FROM temp.opaque_runtime_session_usage WHERE singleton=1", [], |r| r.get(0))?;
                let initial_count = count;
                for (outer, inner) in page {
                    let args = params![mailbox.as_bytes().as_slice(), outer.as_bytes().as_slice(), self.session.as_slice(), inner.as_ref().map(|id|id.as_bytes().as_slice())];
                    let updated = c.execute("UPDATE temp.opaque_runtime_session_hints SET session=?3,inner_id=?4 WHERE mailbox=?1 AND outer_id=?2 AND (session IS NOT ?3 OR inner_id IS NOT ?4)", args)?;
                    if updated != 0 || count >= MAX_ENTRIES as i64 { continue; }
                    let inserted = c.execute("INSERT INTO temp.opaque_runtime_session_hints VALUES(?1,?2,?3,?4) ON CONFLICT(mailbox,outer_id) DO NOTHING", args)?;
                    count += inserted as i64;
                }
                if count != initial_count {
                    c.execute("UPDATE temp.opaque_runtime_session_usage SET records=?1 WHERE singleton=1", [count])?;
                }
                Ok(removed == 0)
            });
            match result {
                Ok(cleaned) => self.session_cleaned |= cleaned,
                Err(error) => {
                    log::debug!("opaque session hint write deferred: {error}");
                    break;
                }
            }
        }
    }
}

fn id(row: &rusqlite::Row<'_>, index: usize) -> Result<EventId, LogError> {
    let value = row
        .get_ref(index)?
        .as_blob()
        .map_err(|_| invalid("invalid opaque hint key"))?;
    Ok(EventId::new(
        value
            .try_into()
            .map_err(|_| invalid("invalid opaque hint key"))?,
    ))
}
fn invalid(message: &str) -> LogError {
    LogError::CorruptFile(message.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::eventlog::{Event, EventKind};
    use crate::identity::{account::Account, device::DeviceIdentity};
    use crate::storage::profile::ProfileStorageLease;

    fn profile(root: &Path, device: &DeviceIdentity, account: &Account) -> Arc<ProfileStorage> {
        let profile = ProfileStorage::open_participant(
            ProfileStorageLease::acquire(root).unwrap(),
            &device.public(),
            &account.public(),
            &root.join("events"),
            &root.join("sent"),
            "pw",
        )
        .unwrap();
        profile.complete_participant("pw", None).unwrap();
        profile
    }
    fn id(n: u64) -> EventId {
        let mut id = [0; 32];
        id[..8].copy_from_slice(&n.to_be_bytes());
        EventId::new(id)
    }
    fn event(identity: &DeviceIdentity) -> Event {
        Event::new(
            identity,
            ConversationId::new([1; 32]),
            1,
            vec![],
            1,
            0,
            EventKind::Message,
            vec![7],
        )
    }
    fn legacy(path: &Path, device: &PublicIdentity, account: &str, count: u64, inner: EventId) {
        let (mut log, _) =
            EncryptedRecordLog::<Record>::open(&OpaqueReceiveCache::path(path), "pw", MAGIC)
                .unwrap();
        for n in 0..count {
            log.append(&Record {
                device: device.clone(),
                account: account.into(),
                mailbox: ConversationId::new([1; 32]),
                outer: id(n),
                inner,
            })
            .unwrap();
        }
        log.sync().unwrap();
    }

    #[test]
    fn temp_session_progress_does_not_wake_source_but_admitted_history_still_does() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("events");
        let device = DeviceIdentity::generate();
        let account = Account::generate();
        let owner = profile(root.path(), &device, &account);
        let mut log = PersistentEventLog::open_profile(owner.clone(), "pw").unwrap();
        let mailbox = ConversationId::new([1; 32]);
        let mut old = OpaqueReceiveCache::open(
            owner.clone(),
            &path,
            "pw",
            &device.public(),
            &account.account_id(),
        );
        old.remember_session(mailbox, &[id(1)]);
        drop(old);
        let mut cache = OpaqueReceiveCache::open(
            owner.clone(),
            &path,
            "pw",
            &device.public(),
            &account.account_id(),
        );
        let mut source = owner.database().subscribe_source_changes();
        let stamp = owner.database().work_hint_stamp().unwrap();
        cache.remember_session(mailbox, &[id(2)]);
        assert_eq!(cache.seen(mailbox, &log).unwrap(), HashSet::from([id(2)]));
        assert!(
            !source.has_changed().unwrap(),
            "TEMP session progress/retired-session cleanup must not manufacture source changes"
        );
        assert_eq!(owner.database().work_hint_stamp().unwrap(), stamp);
        // First cleanup removed another session, so one further turn must
        // establish actual zero-cleanup completion before the read-only gate.
        cache.remember_session(mailbox, &[id(2)]);
        assert!(cache.session_cleaned);
        assert!(!source.has_changed().unwrap());
        let admitted = event(&device);
        let inner = admitted.id;
        log.append_durable(admitted).unwrap();
        assert!(
            source.has_changed().unwrap(),
            "real admitted history must retain source notification"
        );
        let _ = *source.borrow_and_update();
        cache.remember_progress(mailbox, std::iter::once((id(2), Some(inner))));
        assert!(
            !source.has_changed().unwrap(),
            "changed TEMP inner binding remains derived progress"
        );
        assert!(cache.seen(mailbox, &log).unwrap().contains(&id(2)));
        log.drop_conversation(&mailbox).unwrap();
        assert!(
            source.has_changed().unwrap(),
            "real source retirement must still wake observers"
        );
        assert!(
            cache.seen(mailbox, &log).unwrap().is_empty(),
            "a TEMP hint cannot invent retained inner history"
        );
    }

    #[test]
    fn unchanged_cleaned_session_progress_preserves_cached_statement_and_row_counts() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("events");
        let device = DeviceIdentity::generate();
        let account = Account::generate();
        let owner = profile(root.path(), &device, &account);
        let mut cache = OpaqueReceiveCache::open(
            owner.clone(),
            &path,
            "pw",
            &device.public(),
            &account.account_id(),
        );
        let mailbox = ConversationId::new([1; 32]);
        cache.remember_session(mailbox, &[id(2)]);
        assert!(cache.session_cleaned);
        let counters = || {
            owner
                .database()
                .read(|c| {
                    let mut statement = c.prepare_cached(
                        "SELECT records FROM temp.opaque_runtime_session_usage WHERE singleton=1",
                    )?;
                    let records: i64 = statement.query_row([], |row| row.get(0))?;
                    Ok((
                        c.total_changes(),
                        statement.get_status(rusqlite::StatementStatus::RePrepare),
                        records,
                    ))
                })
                .unwrap()
        };
        use crate::storage::database::observations::READ_GUARDS;
        let before = counters();
        let source = owner.database().subscribe_source_changes();
        let guards = READ_GUARDS.get();
        for _ in 0..16 {
            cache.remember_session(mailbox, &[id(2)]);
        }
        assert_eq!(
            READ_GUARDS.get() - guards,
            1,
            "first exact confirmation only"
        );
        let after = counters();
        assert_eq!(
            after, before,
            "an unchanged cleaned page must neither mutate rows nor expire/reprepare cached SQL"
        );
        assert!(!source.has_changed().unwrap());
        // A changed value must reach the guarded transaction and remain
        // observable to the preflight on the next call.
        cache.remember_progress(mailbox, std::iter::once((id(2), Some(id(55)))));
        assert_eq!(owner.database().read(|c| Ok(c.query_row(
            "SELECT inner_id FROM temp.opaque_runtime_session_hints WHERE mailbox=?1 AND outer_id=?2 AND session=?3",
            params![mailbox.as_bytes().as_slice(), id(2).as_bytes().as_slice(), cache.session.as_slice()],
            |row| row.get::<_, Vec<u8>>(0))?)).unwrap(), id(55).as_bytes().to_vec());
        let changed = counters();
        assert!(changed.0 > after.0);
        assert!(
            changed.1 > after.1,
            "genuine hint mutation must still install the closed transaction guard"
        );
    }

    #[test]
    fn session_progress_rotates_without_rechecking_the_entire_working_set() {
        use crate::storage::database::observations::READ_GUARDS;
        let root = tempfile::tempdir().unwrap();
        let device = DeviceIdentity::generate();
        let account = Account::generate();
        let owner = profile(root.path(), &device, &account);
        let mut cache = OpaqueReceiveCache::open(
            owner.clone(),
            &root.path().join("events"),
            "pw",
            &device.public(),
            &account.account_id(),
        );
        let ids: Vec<_> = (0..256).map(id).collect();
        let mut counts = Vec::new();
        for (n, width, budget) in [
            (128, 1, 0),
            (129, 1, 32),
            (136, 8, 4),
            (230, 1, 180),
            (256, 1, 192),
            (256, 8, 24),
        ] {
            let mailbox = ConversationId::new([counts.len() as u8; 32]);
            let pages = &ids[..n];
            // Finish the actual TEMP writes before measuring duplicate observations.
            cache.remember_session(mailbox, pages);
            let stamp = owner.database().session_progress_stamp().unwrap();
            let mut sweep = || {
                let before = READ_GUARDS.get();
                for page in pages.chunks(width) {
                    cache.remember_session(mailbox, page);
                    assert!(cache.confirmed_progress.slots.len() <= SESSION_PAGE);
                }
                READ_GUARDS.get() - before
            };
            let _cold = sweep();
            counts.push((n, width, budget, [sweep(), sweep(), sweep(), sweep()]));
            assert_eq!(owner.database().session_progress_stamp(), Some(stamp));
        }
        assert!(
            counts
                .iter()
                .all(|(_, _, budget, passes)| passes.iter().all(|n| n <= budget)),
            "working set, page size, maximum read guards and observed sweeps: {counts:?}"
        );
    }

    #[test]
    fn session_progress_keeps_mixed_page_and_does_not_charge_duplicates() {
        use crate::storage::database::observations::READ_GUARDS;
        let root = tempfile::tempdir().unwrap();
        let device = DeviceIdentity::generate();
        let account = Account::generate();
        let owner = profile(root.path(), &device, &account);
        let mut cache = OpaqueReceiveCache::open(
            owner,
            &root.path().join("events"),
            "pw",
            &device.public(),
            &account.account_id(),
        );
        let mailbox = ConversationId::new([9; 32]);
        let ids: Vec<_> = (0..130).map(id).collect();
        cache.remember_session(mailbox, &ids);
        cache.remember_session(mailbox, &ids[..127]);
        let mixed = [ids[0], ids[127], ids[127], ids[0]];
        cache.remember_session(mailbox, &mixed);
        assert_eq!(cache.confirmed_progress.slots.len(), SESSION_PAGE);
        let before = READ_GUARDS.get();
        cache.remember_session(mailbox, &ids[..128]);
        assert_eq!(READ_GUARDS.get(), before);
        for page in [&ids[1..129], &ids[2..130], &ids[..128]] {
            cache.remember_session(mailbox, page);
            let before = READ_GUARDS.get();
            cache.remember_session(mailbox, page);
            assert_eq!(READ_GUARDS.get(), before);
            assert_eq!(cache.confirmed_progress.slots.len(), SESSION_PAGE);
        }
    }

    #[test]
    fn session_progress_rotation_keeps_exact_slots_across_partial_pages_and_wrap() {
        let stamp = Some((3, 5));
        let mut compared = SessionComparisons::default();
        let first = ConversationId::new([1; 32]);
        let second = ConversationId::new([2; 32]);
        assert!(!compared.covers(stamp, first, &[(id(0), None)]));
        compared.rotation = u32::MAX;
        let mut seen = HashSet::new();
        for (mailbox, start, length) in [
            (first, 0, 113),
            (second, 0, 32),
            (first, 77, 127),
            (first, 112, 64),
            (second, 0, 128),
            (second, 64, 128),
        ] {
            let page: Vec<_> = (start..start + length)
                .map(|n| (id(n), (n % 2 == 0).then(|| id(n + 1))))
                .collect();
            seen.extend(page.iter().map(|&(outer, inner)| (mailbox, outer, inner)));
            compared.admit(mailbox, page.clone());
            assert!(compared.covers(stamp, mailbox, &page));
            assert!(compared.slots.len() <= SESSION_PAGE);
            assert!(compared.slots.keys().all(|k| seen.contains(k)));
            let bits = compared
                .slots
                .values()
                .fold(0u128, |mask, &slot| mask | (1 << slot));
            assert_eq!(bits, compared.occupied);
            assert_eq!(bits.count_ones() as usize, compared.slots.len());
        }
        assert!(!compared.covers(stamp, first, &[(id(65), None)]));
        assert!(!compared.covers(stamp, second, &[(id(64), None)]));
        assert!(compared.covers(stamp, second, &[(id(64), Some(id(65)))]));
        assert!(!compared.covers(None, second, &[(id(64), Some(id(65)))]));
        assert!(compared.slots.is_empty());
        assert_eq!(compared.occupied, 0);
    }

    #[test]
    fn session_progress_rechecks_after_another_run_retires_the_same_key() {
        use crate::storage::database::observations::READ_GUARDS;
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("events");
        let device = DeviceIdentity::generate();
        let account = Account::generate();
        let owner = profile(root.path(), &device, &account);
        let log = PersistentEventLog::open_profile(owner.clone(), "pw").unwrap();
        let open = || {
            OpaqueReceiveCache::open(
                owner.clone(),
                &path,
                "pw",
                &device.public(),
                &account.account_id(),
            )
        };
        let mailbox = ConversationId::new([1; 32]);
        let ids: Vec<_> = (0..SESSION_PAGE as u64).map(id).collect();
        let mut first = open();
        first.remember_session(mailbox, &ids);
        first.remember_session(mailbox, &ids);
        assert_eq!(first.confirmed_progress.slots.len(), SESSION_PAGE);
        for revision in 1..=8 {
            assert!(first.put_checkpoint(b"checkpoint", &[revision]).unwrap());
            assert!(first.put_wrapper_hint(b"wrapper", &[revision]).unwrap());
            let guards = READ_GUARDS.get();
            first.remember_session(mailbox, &ids);
            assert_eq!(READ_GUARDS.get(), guards, "unrelated MAIN progress");
        }
        let mut second = open();
        second.remember_session(mailbox, &ids[..1]);
        assert!(first.seen(mailbox, &log).unwrap().is_empty());
        first.remember_session(mailbox, &ids[..1]);
        assert_eq!(first.seen(mailbox, &log).unwrap(), HashSet::from([ids[0]]));
        assert!(second.seen(mailbox, &log).unwrap().is_empty());
        // A nullable binding change must invalidate the previous confirmation.
        first.remember_session(mailbox, &ids[..1]);
        first.remember_progress(mailbox, std::iter::once((ids[0], Some(id(999)))));
        assert!(first.seen(mailbox, &log).unwrap().is_empty());
        first.remember_session(mailbox, &ids[..1]);
        assert_eq!(first.seen(mailbox, &log).unwrap(), HashSet::from([ids[0]]));
    }

    #[test]
    fn runtime_only_session_hints_do_not_write_persistent_hint_tables() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("events");
        let device = DeviceIdentity::generate();
        let account = Account::generate();
        let owner = profile(root.path(), &device, &account);
        let log = PersistentEventLog::open_profile(owner.clone(), "pw").unwrap();
        let mailbox = ConversationId::new([17; 32]);
        let outer = id(321);
        let mut cache = OpaqueReceiveCache::open(
            owner.clone(),
            &path,
            "pw",
            &device.public(),
            &account.account_id(),
        );
        owner.database().transaction(|c| {
            c.execute_batch("CREATE TEMP TRIGGER runtime_hints_no_disk_insert BEFORE INSERT ON main.opaque_session_hints BEGIN SELECT RAISE(ABORT,'runtime-only hint attempted a persistent insert'); END;
                CREATE TEMP TRIGGER runtime_hints_no_disk_update BEFORE UPDATE ON main.opaque_session_hints BEGIN SELECT RAISE(ABORT,'runtime-only hint attempted a persistent update'); END;
                CREATE TEMP TRIGGER runtime_hints_no_disk_delete BEFORE DELETE ON main.opaque_session_hints BEGIN SELECT RAISE(ABORT,'runtime-only hint attempted a persistent delete'); END;
                CREATE TEMP TRIGGER runtime_usage_no_disk_update BEFORE UPDATE ON main.opaque_session_usage BEGIN SELECT RAISE(ABORT,'runtime-only usage attempted a persistent update'); END;")?;
            Ok(())
        }).unwrap();
        cache.remember_session(mailbox, &[outer]);
        assert!(
            cache.seen(mailbox, &log).unwrap().contains(&outer),
            "session progress must remain available without writing persistent hint tables"
        );
        assert!(
            cache
                .seen_selected(mailbox, &[outer], &log)
                .unwrap()
                .contains(&outer)
        );
        assert!(
            cache
                .retained_seen_selected(mailbox, &[outer], &log)
                .unwrap()
                .is_empty()
        );
        assert!(
            !log.has(&outer).unwrap(),
            "runtime hints cannot establish retained custody"
        );
        let reopened =
            OpaqueReceiveCache::open(owner, &path, "pw", &device.public(), &account.account_id());
        assert!(
            !reopened.seen(mailbox, &log).unwrap().contains(&outer),
            "a new runtime cannot inherit old session-only progress"
        );
    }

    #[test]
    fn runtime_session_hint_failure_rolls_back_cleanup_and_recovers() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("events");
        let device = DeviceIdentity::generate();
        let account = Account::generate();
        let owner = profile(root.path(), &device, &account);
        let log = PersistentEventLog::open_profile(owner.clone(), "pw").unwrap();
        let mailbox = ConversationId::new([18; 32]);
        let mut old = OpaqueReceiveCache::open(
            owner.clone(),
            &path,
            "pw",
            &device.public(),
            &account.account_id(),
        );
        old.remember_session(mailbox, &[id(1)]);
        let mut current = OpaqueReceiveCache::open(
            owner.clone(),
            &path,
            "pw",
            &device.public(),
            &account.account_id(),
        );
        owner.database().read(|c| {
            c.execute_batch("CREATE TEMP TRIGGER fail_runtime_session_insert BEFORE INSERT ON temp.opaque_runtime_session_hints BEGIN SELECT RAISE(ABORT,'injected runtime cache failure'); END;")?;
            Ok(())
        }).unwrap();
        current.remember_session(mailbox, &[id(2)]);
        assert!(
            current
                .seen_selected(mailbox, &[id(2)], &log)
                .unwrap()
                .is_empty()
        );
        assert!(
            old.seen_selected(mailbox, &[id(1)], &log)
                .unwrap()
                .contains(&id(1)),
            "failed insertion must roll back prior-session cleanup too"
        );
        assert_eq!(
            owner
                .database()
                .read(|c| Ok(c.query_row(
                    "SELECT records FROM temp.opaque_runtime_session_usage WHERE singleton=1",
                    [],
                    |r| r.get::<_, i64>(0)
                )?))
                .unwrap(),
            1
        );
        owner
            .database()
            .read(|c| {
                c.execute_batch("DROP TRIGGER temp.fail_runtime_session_insert")?;
                Ok(())
            })
            .unwrap();
        current.remember_session(mailbox, &[id(2)]);
        assert!(
            current
                .seen_selected(mailbox, &[id(2)], &log)
                .unwrap()
                .contains(&id(2))
        );
        assert!(
            old.seen_selected(mailbox, &[id(1)], &log)
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            owner
                .database()
                .read(|c| Ok(c.query_row(
                    "SELECT records FROM temp.opaque_runtime_session_usage WHERE singleton=1",
                    [],
                    |r| r.get::<_, i64>(0)
                )?))
                .unwrap(),
            1
        );
    }

    #[test]
    fn runtime_session_hints_reject_disk_backed_temp_storage_and_recover() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("events");
        let device = DeviceIdentity::generate();
        let account = Account::generate();
        let owner = profile(root.path(), &device, &account);
        let log = PersistentEventLog::open_profile(owner.clone(), "pw").unwrap();
        let mailbox = ConversationId::new([19; 32]);
        let _initial = OpaqueReceiveCache::open(
            owner.clone(),
            &path,
            "pw",
            &device.public(),
            &account.account_id(),
        );
        owner
            .database()
            .read(|c| {
                c.pragma_update(None, "temp_store", "FILE")?;
                Ok(())
            })
            .unwrap();
        let mut disabled = OpaqueReceiveCache::open(
            owner.clone(),
            &path,
            "pw",
            &device.public(),
            &account.account_id(),
        );
        disabled.remember_session(mailbox, &[id(3)]);
        assert!(
            disabled
                .seen_selected(mailbox, &[id(3)], &log)
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            owner
                .database()
                .read(|c| Ok(c.query_row(
                    "SELECT count(*) FROM main.opaque_session_hints",
                    [],
                    |r| r.get::<_, i64>(0)
                )?))
                .unwrap(),
            0,
            "unsupported TEMP configuration must not fall back to durable session writes"
        );
        owner
            .database()
            .read(|c| {
                c.pragma_update(None, "temp_store", "MEMORY")?;
                Ok(())
            })
            .unwrap();
        let mut recovered =
            OpaqueReceiveCache::open(owner, &path, "pw", &device.public(), &account.account_id());
        recovered.remember_session(mailbox, &[id(3)]);
        assert!(
            recovered
                .seen_selected(mailbox, &[id(3)], &log)
                .unwrap()
                .contains(&id(3))
        );
    }

    #[test]
    fn repeated_nonempty_session_progress_has_no_sql_writes() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("events");
        let device = DeviceIdentity::generate();
        let account = Account::generate();
        let owner = profile(root.path(), &device, &account);
        let mut log = PersistentEventLog::open_profile(owner.clone(), "pw").unwrap();
        let event = event(&device);
        let mailbox = event.conversation_id;
        let inner = event.id;
        log.append_durable(event).unwrap();
        let mut cache = OpaqueReceiveCache::open(
            owner.clone(),
            &path,
            "pw",
            &device.public(),
            &account.account_id(),
        );
        let mut observations = Vec::new();
        for count in [1, 32, 128] {
            let ids: Vec<_> = (0..count).map(id).collect();
            for retained in [false, true] {
                let remember = |cache: &mut OpaqueReceiveCache| {
                    if retained {
                        cache.remember_progress(
                            mailbox,
                            ids.iter().map(|outer| (*outer, Some(inner))),
                        );
                    } else {
                        cache.remember_session(mailbox, &ids);
                    }
                };
                remember(&mut cache);
                assert!(cache.session_cleaned);
                let before = owner.database().read(|c| Ok(c.total_changes())).unwrap();
                let commits = owner.database().successful_write_commits();
                for _ in 0..3 {
                    remember(&mut cache);
                }
                observations.push((
                    count,
                    retained,
                    owner.database().read(|c| Ok(c.total_changes())).unwrap() - before,
                    owner.database().successful_write_commits() - commits,
                ));
                let seen = cache.seen(mailbox, &log).unwrap();
                assert!(ids.iter().all(|outer| seen.contains(outer)));
            }
        }
        assert!(
            observations
                .iter()
                .all(|(_, _, changes, commits)| (*changes, *commits) == (0, 0)),
            "identical current-session hints must change no SQL rows or write commits: {observations:?}"
        );
    }

    #[test]
    fn session_progress_preserves_nullable_evidence_cleanup_and_capacity() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("events");
        let device = DeviceIdentity::generate();
        let account = Account::generate();
        let owner = profile(root.path(), &device, &account);
        let mut log = PersistentEventLog::open_profile(owner.clone(), "pw").unwrap();
        let event = event(&device);
        let mailbox = event.conversation_id;
        let inner = event.id;
        let outer = id(1000);
        let mut cache = OpaqueReceiveCache::open(
            owner.clone(),
            &path,
            "pw",
            &device.public(),
            &account.account_id(),
        );
        cache.remember_progress(mailbox, [(outer, Some(inner))].into_iter());
        assert!(cache.seen(mailbox, &log).unwrap().is_empty());
        cache.remember_session(mailbox, &[outer]);
        assert_eq!(cache.seen(mailbox, &log).unwrap(), HashSet::from([outer]));
        cache.remember_progress(mailbox, [(outer, Some(inner))].into_iter());
        assert!(cache.seen(mailbox, &log).unwrap().is_empty());
        log.append_durable(event).unwrap();
        assert_eq!(cache.seen(mailbox, &log).unwrap(), HashSet::from([outer]));

        let mut old_session = cache.session;
        old_session[0] ^= 1;
        owner
            .database()
            .transaction(|c| {
                for n in 0..129 {
                    c.execute(
                        "INSERT INTO temp.opaque_runtime_session_hints VALUES(?1,?2,?3,NULL)",
                        params![
                            mailbox.as_bytes().as_slice(),
                            id(n).as_bytes().as_slice(),
                            old_session.as_slice()
                        ],
                    )?;
                }
                c.execute(
                    "UPDATE temp.opaque_runtime_session_usage SET records=records+129 WHERE singleton=1",
                    [],
                )?;
                Ok(())
            })
            .unwrap();
        cache.session_cleaned = false;
        for expected in [2, 1, 1] {
            cache.remember_session(mailbox, &[outer]);
            let (actual, charged): (i64, i64) = owner
                .database()
                .read(|c| {
                    Ok((
                        c.query_row("SELECT count(*) FROM temp.opaque_runtime_session_hints", [], |r| {
                            r.get(0)
                        })?,
                        c.query_row(
                            "SELECT records FROM temp.opaque_runtime_session_usage WHERE singleton=1",
                            [],
                            |r| r.get(0),
                        )?,
                    ))
                })
                .unwrap();
            assert_eq!((actual, charged), (expected, expected));
        }
        assert!(cache.session_cleaned);

        // Exercise the existing quota decision without constructing 250,000 hints.
        owner
            .database()
            .transaction(|c| {
                c.execute(
                    "UPDATE temp.opaque_runtime_session_usage SET records=?1 WHERE singleton=1",
                    [MAX_ENTRIES as i64],
                )?;
                Ok(())
            })
            .unwrap();
        cache.remember_progress(
            mailbox,
            [(outer, Some(id(9999))), (id(1001), None)].into_iter(),
        );
        assert!(
            cache.seen(mailbox, &log).unwrap().is_empty(),
            "existing evidence must still update at capacity"
        );
        let (actual, charged): (i64, i64) =
            owner
                .database()
                .read(|c| {
                    Ok((
                    c.query_row("SELECT count(*) FROM temp.opaque_runtime_session_hints", [], |r| {
                        r.get(0)
                    })?,
                    c.query_row(
                        "SELECT records FROM temp.opaque_runtime_session_usage WHERE singleton=1",
                        [],
                        |r| r.get(0),
                    )?,
                ))
                })
                .unwrap();
        assert_eq!((actual, charged), (1, MAX_ENTRIES as i64));
        cache.remember_session(mailbox, &[outer]);
        assert_eq!(cache.seen(mailbox, &log).unwrap(), HashSet::from([outer]));
    }

    #[test]
    fn warm_open_keeps_hints_on_disk() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("events");
        let device = DeviceIdentity::generate();
        let account = Account::generate();
        let event = event(&device);
        let mailbox = event.conversation_id;
        legacy(
            &path,
            &device.public(),
            &account.account_id(),
            512,
            event.id,
        );
        let owner = profile(root.path(), &device, &account);
        let mut log = PersistentEventLog::open_profile(owner.clone(), "pw").unwrap();
        log.append_durable(event).unwrap();
        let mut cache = OpaqueReceiveCache::open(
            owner.clone(),
            &path,
            "pw",
            &device.public(),
            &account.account_id(),
        );
        assert_eq!(cache.seen(mailbox, &log).unwrap().len(), 512);
        cache.remember_session(mailbox, &[id(600)]);
        assert!(cache.seen(mailbox, &log).unwrap().contains(&id(600)));
        drop(cache);
        drop(log);
        drop(owner);
        crate::storage::record_log::frame_observations::reset();
        let owner = profile(root.path(), &device, &account);
        let log = PersistentEventLog::open_profile(owner.clone(), "pw").unwrap();
        let cache =
            OpaqueReceiveCache::open(owner, &path, "pw", &device.public(), &account.account_id());
        assert_eq!(
            crate::storage::record_log::frame_observations::maximum_capacity(),
            0,
            "warm open must not decrypt historical transfer hints"
        );
        let seen = cache.seen(mailbox, &log).unwrap();
        assert_eq!(seen.len(), 512);
        assert!(
            !seen.contains(&id(600)),
            "transient wrapper progress must not survive restart"
        );
        assert_eq!(log.repository().unwrap().body_read_counts(), (0, 0));
    }

    #[test]
    fn retained_hint_rotation_keeps_alternating_mailboxes_warm() {
        let root = tempfile::tempdir().unwrap();
        let device = DeviceIdentity::generate();
        let account = Account::generate();
        let owner = profile(root.path(), &device, &account);
        let mut cache = OpaqueReceiveCache::open(
            owner.clone(),
            &root.path().join("events"),
            "pw",
            &device.public(),
            &account.account_id(),
        );
        let mailboxes = [ConversationId::new([1; 32]), ConversationId::new([2; 32])];
        // Adjacent pages reuse outer IDs under different mailboxes.
        let pages: Vec<_> = (0..64)
            .map(|page| {
                let start = (page / 2) * 128;
                (
                    mailboxes[page as usize % 2],
                    (start..start + 128)
                        .map(|n| (id(n), id(n + 1)))
                        .collect::<Vec<_>>(),
                )
            })
            .collect();
        let sweep = |cache: &mut OpaqueReceiveCache, limit: usize| {
            let before = (cache.retained_preflights, cache.retained_preflight_keys);
            for (mailbox, page) in &pages[..limit] {
                cache.remember(*mailbox, page);
                assert!(cache.recorded.keys.len() <= 4096);
            }
            (
                cache.retained_preflights - before.0,
                cache.retained_preflight_keys - before.1,
            )
        };
        assert_eq!(sweep(&mut cache, 32), (32, 4096));
        assert_eq!(sweep(&mut cache, 32), (0, 0));
        assert_eq!(sweep(&mut cache, 33), (1, 128));
        let count = || {
            owner
                .database()
                .read(|c| {
                    Ok(
                        c.query_row("SELECT count(*) FROM opaque_retained_hints", [], |r| {
                            r.get::<_, i64>(0)
                        })?,
                    )
                })
                .unwrap()
        };
        assert_eq!(count(), 4224);
        let observed: Vec<_> = (0..4).map(|_| sweep(&mut cache, 33)).collect();
        println!("33-page replay (preflights, keys): {observed:?}");
        assert!(
            observed
                .iter()
                .all(|&(pages, keys)| pages <= 3 && keys <= 384),
            "replaying one extra page discarded confirmed keys: {observed:?}"
        );
        assert_eq!(count(), 4224);
        // Even a working set twice as large must not evict every next page.
        sweep(&mut cache, 64);
        for _ in 0..3 {
            let (reads, keys) = sweep(&mut cache, 64);
            assert!(reads < 64 && keys < 8192);
        }
        assert_eq!(count(), 8192);
    }

    #[test]
    fn retained_hint_rotation_keeps_the_just_confirmed_mixed_page_warm() {
        let root = tempfile::tempdir().unwrap();
        let device = DeviceIdentity::generate();
        let account = Account::generate();
        let owner = profile(root.path(), &device, &account);
        let mut cache = OpaqueReceiveCache::open(
            owner,
            &root.path().join("events"),
            "pw",
            &device.public(),
            &account.account_id(),
        );
        let mailbox = ConversationId::new([1; 32]);
        let bindings: Vec<_> = (0..=RECORDED_LIMIT as u64)
            .map(|n| (id(n), id(n + 1)))
            .collect();
        let (warm, new) = bindings.split_at(RECORDED_LIMIT - 1);
        cache.remember(mailbox, warm);
        assert_eq!(cache.recorded.keys.len(), RECORDED_LIMIT - 1);

        // Cover every possible victim group. Two new keys cross the boundary
        // mid-page, and a repeated key must not consume another slot.
        let mut page: Vec<_> = warm.iter().step_by(RETAINED_PAGE).copied().collect();
        page.extend_from_slice(new);
        page.push(new[0]);
        let keys = cache.retained_preflight_keys;
        cache.remember(mailbox, &page);
        assert_eq!(cache.retained_preflight_keys - keys, 2);
        assert!(cache.recorded.keys.len() <= RECORDED_LIMIT);
        let reads = cache.retained_preflights;
        cache.remember(mailbox, &page);
        assert_eq!(cache.retained_preflights, reads);
    }

    #[test]
    fn hints_require_retained_inner_and_exact_owner() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("events");
        let device = DeviceIdentity::generate();
        let account = Account::generate();
        let owner = profile(root.path(), &device, &account);
        let mut log = PersistentEventLog::open_profile(owner.clone(), "pw").unwrap();
        let event = event(&device);
        let mailbox = event.conversation_id;
        let mut cache = OpaqueReceiveCache::open(
            owner.clone(),
            &path,
            "pw",
            &device.public(),
            &account.account_id(),
        );
        cache.remember(mailbox, &[(id(10), event.id)]);
        let reads = cache.retained_preflights;
        cache.remember(mailbox, &[(id(10), event.id)]);
        assert_eq!(cache.retained_preflights, reads);
        cache.remember(ConversationId::new([91; 32]), &[(id(10), event.id)]);
        assert_eq!(cache.retained_preflights, reads + 1);
        // A single new key must not make an otherwise warm page cold.
        // Simulate unrelated warm entries with one free slot left.
        for n in 100..4193 {
            cache.recorded.insert(mailbox, id(n));
        }
        assert_eq!(cache.recorded.keys.len(), 4095);
        let keys = cache.retained_preflight_keys;
        let mixed = [(id(10), event.id), (id(12), event.id), (id(12), event.id)];
        cache.remember(mailbox, &mixed);
        assert_eq!(cache.retained_preflight_keys, keys + 1);
        assert_eq!(cache.recorded.keys.len(), 4096);
        cache.remember(mailbox, &mixed);
        assert_eq!(cache.retained_preflights, reads + 2);
        cache.remember(mailbox, &[(id(13), event.id)]);
        assert_eq!(
            cache.recorded.keys.len(),
            4096 - 128 + 1,
            "evict one group only on actual overflow"
        );
        assert!(cache.seen(mailbox, &log).unwrap().is_empty());
        log.append_durable(event).unwrap();
        assert!(cache.seen(mailbox, &log).unwrap().contains(&id(10)));
        assert!(cache.seen(mailbox, &log).unwrap().contains(&id(12)));
        for (device, account) in [
            (device.public(), "foreign-account".to_string()),
            (DeviceIdentity::generate().public(), account.account_id()),
        ] {
            let mut foreign =
                OpaqueReceiveCache::open(owner.clone(), &path, "pw", &device, &account);
            assert!(foreign.source.is_none());
            assert!(foreign.seen(mailbox, &log).unwrap().is_empty());
            foreign.remember_session(mailbox, &[id(11)]);
            assert!(
                foreign.seen(mailbox, &log).unwrap().contains(&id(11)),
                "optional cache failure must retain session progress"
            );
        }
        assert!(cache.seen(mailbox, &log).unwrap().contains(&id(10)));
    }

    #[test]
    fn corrupt_or_foreign_legacy_cache_is_preserved_without_publication() {
        for corrupt in [false, true] {
            let root = tempfile::tempdir().unwrap();
            let path = root.path().join("events");
            let device = DeviceIdentity::generate();
            let account = Account::generate();
            let legacy_account = if corrupt {
                account.account_id()
            } else {
                "foreign".to_owned()
            };
            legacy(&path, &device.public(), &legacy_account, 1, id(10));
            let cache_path = OpaqueReceiveCache::path(&path);
            let mut bytes = std::fs::read(&cache_path).unwrap();
            if corrupt {
                *bytes.last_mut().unwrap() ^= 1;
                std::fs::write(&cache_path, &bytes).unwrap();
            }
            let owner = profile(root.path(), &device, &account);
            let cache = OpaqueReceiveCache::open(
                owner.clone(),
                &path,
                "pw",
                &device.public(),
                &account.account_id(),
            );
            assert!(cache.source.is_none());
            assert_eq!(std::fs::read(&cache_path).unwrap(), bytes);
            let (rows, sources): (i64, i64) = owner
                .database()
                .read(|c| {
                    Ok((
                        c.query_row("SELECT count(*) FROM opaque_retained_hints", [], |r| {
                            r.get(0)
                        })?,
                        c.query_row(
                            "SELECT count(*) FROM transcript_sources WHERE kind=?1",
                            [OPAQUE_RECEIVE_HINTS],
                            |r| r.get(0),
                        )?,
                    ))
                })
                .unwrap();
            assert_eq!((rows, sources), (0, 0));
        }
    }

    #[test]
    fn unavailable_persistent_hints_keep_retryable_session_progress() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("events");
        let device = DeviceIdentity::generate();
        let account = Account::generate();
        let owner = profile(root.path(), &device, &account);
        let mut log = PersistentEventLog::open_profile(owner.clone(), "pw").unwrap();
        let event = event(&device);
        let mailbox = event.conversation_id;
        let inner = event.id;
        log.append_durable(event).unwrap();
        std::fs::write(OpaqueReceiveCache::path(&path), b"corrupt optional cache").unwrap();
        let mut cache =
            OpaqueReceiveCache::open(owner, &path, "pw", &device.public(), &account.account_id());
        assert!(cache.source.is_none());
        cache.remember(mailbox, &[(id(10), inner)]);
        assert!(
            cache.seen(mailbox, &log).unwrap().contains(&id(10)),
            "optional-cache failure cannot pin repeated payload rounds"
        );
        log.drop_conversation(&mailbox).unwrap();
        assert!(
            cache.seen(mailbox, &log).unwrap().is_empty(),
            "session hints must also depend on retained inner events"
        );
    }

    fn retained_bindings(owner: &ProfileStorage) -> Vec<(EventId, EventId)> {
        owner
            .database()
            .read(|c| {
                let mut statement = c.prepare(
                    "SELECT outer_id,inner_id FROM opaque_retained_hints ORDER BY outer_id",
                )?;
                let mut rows = statement.query([])?;
                let mut bindings = Vec::new();
                while let Some(row) = rows.next()? {
                    bindings.push((super::id(row, 0)?, super::id(row, 1)?));
                }
                Ok(bindings)
            })
            .unwrap()
    }

    #[test]
    fn retained_hint_page_charges_only_new_bindings_once() {
        let root = tempfile::tempdir().unwrap();
        let device = DeviceIdentity::generate();
        let account = Account::generate();
        let owner = profile(root.path(), &device, &account);
        let mut cache = OpaqueReceiveCache::open(
            owner.clone(),
            &root.path().join("events"),
            "pw",
            &device.public(),
            &account.account_id(),
        );
        let mailbox = ConversationId::new([1; 32]);
        cache.remember(mailbox, &[(id(1), id(11))]);
        cache.recorded = RecordedHints::default();
        let counters = || -> (u64, u64, u64) {
            owner
                .database()
                .read(|c| {
                    Ok(c.query_row(
                        "SELECT records,bytes FROM opaque_hint_owner WHERE singleton=1",
                        [],
                        |row| Ok((c.total_changes(), row.get(0)?, row.get(1)?)),
                    )?)
                })
                .unwrap()
        };
        let before = counters();
        let page = [
            (id(1), id(99)),
            (id(3), id(33)),
            (id(3), id(99)),
            (id(2), id(22)),
        ];
        cache.remember(mailbox, &page);
        let after = counters();
        assert_eq!(
            after,
            (before.0 + 3, 3, 3 * cache.record_bytes),
            "two new bindings and exactly one owner update"
        );
        assert_eq!(
            retained_bindings(&owner),
            [(id(1), id(11)), (id(2), id(22)), (id(3), id(33))]
        );
        cache.remember(mailbox, &page);
        assert_eq!(counters(), after);
    }

    #[test]
    fn retained_hint_page_commits_ordered_prefix_and_rolls_back_failed_charge() {
        let root = tempfile::tempdir().unwrap();
        let device = DeviceIdentity::generate();
        let account = Account::generate();
        let owner = profile(root.path(), &device, &account);
        let mut cache = OpaqueReceiveCache::open(
            owner.clone(),
            &root.path().join("events"),
            "pw",
            &device.public(),
            &account.account_id(),
        );
        let mailbox = ConversationId::new([1; 32]);
        let db = owner.database();
        let usage = || -> (u64, u64, u64) {
            db.read(|c| {
                Ok(c.query_row(
                    "SELECT records,bytes,(SELECT records FROM temp.opaque_runtime_session_usage)
                     FROM opaque_hint_owner WHERE singleton=1",
                    [],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )?)
            })
            .unwrap()
        };
        db.transaction(|c| {
            c.execute_batch(
                "CREATE TEMP TRIGGER reject_hint_charge BEFORE UPDATE OF records ON opaque_hint_owner
                 BEGIN SELECT RAISE(ABORT,'injected'); END;",
            )?;
            Ok(())
        })
        .unwrap();
        cache.remember(mailbox, &[(id(1), id(11)), (id(2), id(22))]);
        assert_eq!(usage(), (0, 0, 2));
        assert!(retained_bindings(&owner).is_empty());
        assert!(cache.recorded.keys.is_empty());

        db.transaction(|c| {
            c.execute_batch("DROP TRIGGER reject_hint_charge")?;
            c.execute(
                "UPDATE opaque_hint_owner SET bytes=?1",
                [MAX_BYTES - cache.record_bytes],
            )?;
            Ok(())
        })
        .unwrap();
        // The last free slot can satisfy an entire page with trailing duplicates.
        cache.remember(mailbox, &[(id(7), id(77)), (id(7), id(99))]);
        assert_eq!(usage(), (1, MAX_BYTES, 2));
        assert!(cache.recorded.keys.contains_key(&(mailbox, id(7))));

        db.transaction(|c| {
            c.execute(
                "UPDATE opaque_hint_owner SET records=?1,bytes=?2",
                params![MAX_ENTRIES as i64 - 1, cache.record_bytes],
            )?;
            Ok(())
        })
        .unwrap();
        cache.recorded = RecordedHints::default();
        cache.remember(
            mailbox,
            &[(id(7), id(99)), (id(9), id(99)), (id(3), id(33))],
        );
        assert_eq!(usage(), (MAX_ENTRIES as u64, 2 * cache.record_bytes, 5));
        assert_eq!(
            retained_bindings(&owner),
            [(id(7), id(77)), (id(9), id(99))]
        );
        assert!(
            cache.recorded.keys.is_empty(),
            "partial page must stay cold"
        );
    }

    #[test]
    fn duplicate_or_failed_writes_never_invent_received_evidence() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("events");
        let device = DeviceIdentity::generate();
        let account = Account::generate();
        let owner = profile(root.path(), &device, &account);
        let mut log = PersistentEventLog::open_profile(owner.clone(), "pw").unwrap();
        let event = event(&device);
        let inner = event.id;
        let mailbox = event.conversation_id;
        log.append_durable(event).unwrap();
        let mut cache = OpaqueReceiveCache::open(
            owner.clone(),
            &path,
            "pw",
            &device.public(),
            &account.account_id(),
        );
        cache.remember(mailbox, &[(id(10), inner)]);
        cache.remember(mailbox, &[(id(10), inner)]);
        assert_eq!(cache.seen(mailbox, &log).unwrap().len(), 1);
        owner.database().transaction(|c| { c.execute_batch("CREATE TEMP TRIGGER reject_opaque_hint BEFORE INSERT ON opaque_retained_hints BEGIN SELECT RAISE(ABORT,'injected'); END;")?; Ok(()) }).unwrap();
        cache.remember(mailbox, &[(id(11), inner)]);
        assert_eq!(
            cache.seen(mailbox, &log).unwrap(),
            HashSet::from([id(10), id(11)])
        );
        owner
            .database()
            .transaction(|c| {
                c.execute_batch("DROP TRIGGER reject_opaque_hint")?;
                c.execute("UPDATE opaque_hint_owner SET bytes=?1", [MAX_BYTES as i64])?;
                Ok(())
            })
            .unwrap();
        cache.remember(mailbox, &[(id(12), inner)]);
        assert_eq!(
            cache.seen(mailbox, &log).unwrap(),
            HashSet::from([id(10), id(11), id(12)])
        );
        let fresh = OpaqueReceiveCache::open(
            owner.clone(),
            &path,
            "pw",
            &device.public(),
            &account.account_id(),
        );
        assert_eq!(
            fresh.seen(mailbox, &log).unwrap(),
            HashSet::from([id(10)]),
            "failed durable writes only establish this run's progress"
        );
    }
}
