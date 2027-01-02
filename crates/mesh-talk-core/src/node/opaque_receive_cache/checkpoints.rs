//! Optional opaque protocol checkpoints and authenticated wrapper-ID hints.
//! Callers own envelope authentication and exact protocol-key construction.
use super::*;
use crate::node::opaque_relay::incremental::HISTORY_PUBLICATION_KEY_SUFFIX;
use crate::node::opaque_relay::incremental::{RETAINED_PREFIX_LIMIT, WRAPPER_PAGE_IDS};
use crate::storage::database::MainWriteStamp;
use crate::storage::work_summary::{self, WrapperLookup};
use rusqlite::OptionalExtension;

fn committed_revision(c: &Connection) -> Result<Option<MainWriteStamp>, LogError> {
    if c.is_autocommit() && c.path().is_some_and(|path| !path.is_empty()) {
        crate::storage::database::EncryptedDatabase::main_write_stamp_on(c)
    } else {
        Ok(None)
    }
}

const RETAINED_INNER_SQL: &str =
    "SELECT inner_id FROM opaque_retained_hints WHERE mailbox=?1 AND outer_id=?2";

const PROTECTED_USAGE_SQL: &str = "SELECT count(*),coalesce(sum(length(key)+length(value)),0) FROM opaque_checkpoints WHERE substr(key,-?1)<>?2";

// One aggregate per open profile. The read-only preflight may decline an
// optional publication. Only the guarded write transaction can admit it.
#[derive(Default)]
pub(super) struct ProtectedUsage {
    snapshot: std::cell::Cell<Option<(MainWriteStamp, i64, i64)>>,
}

impl ProtectedUsage {
    fn read(&self, c: &Connection) -> Result<(i64, i64), LogError> {
        let revision = committed_revision(c)?;
        if let Some((old, records, bytes)) = self.snapshot.get()
            && revision.is_some_and(|now| old.unchanged_since(&now))
        {
            return Ok((records, bytes));
        }
        let (records, bytes) = c.prepare_cached(PROTECTED_USAGE_SQL)?.query_row(
            params![
                HISTORY_PUBLICATION_KEY_SUFFIX.len() as i64,
                HISTORY_PUBLICATION_KEY_SUFFIX
            ],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        self.snapshot
            .set(revision.map(|stamp| (stamp, records, bytes)));
        Ok((records, bytes))
    }
}

// Runtime-only sealed hints, scoped to one profile connection. No authority
// or decoded payload is cached. Receipt and retention writers cannot
// change mappings. The mapping writer forgets its key and FIFO victims.
// An unclassified MAIN write invalidates both hits and misses.
// Keep the last full batch while filling the next, so one more key cannot
// discard an entire recently read page at the capacity boundary.
const WRAPPER_READ_LIMIT: usize = 512;
// Profile and consent lookups need two exact positions in one snapshot.
// UNION ALL preserves both positions even when the keys coincide.
const WRAPPER_PAIR_SQL: &str = "SELECT value,0 FROM opaque_wrapper_ids WHERE key=?1
                               UNION ALL SELECT value,1 FROM opaque_wrapper_ids WHERE key=?2";

#[derive(Default)]
pub(super) struct WrapperReads {
    pub(super) revision: Option<MainWriteStamp>,
    entries: std::collections::HashMap<Vec<u8>, Option<Vec<u8>>>,
    previous: std::collections::HashMap<Vec<u8>, Option<Vec<u8>>>,
    #[cfg(test)]
    queries: usize,
}

#[derive(Clone, Copy)]
enum WrapperPage {
    Indexed,
    Full,
    ColdTail,
}

fn wrapper_page_sql(page: WrapperPage) -> &'static str {
    use std::sync::LazyLock;
    static SLOTS: LazyLock<String> = LazyLock::new(|| {
        (0..WRAPPER_PAGE_IDS)
            .map(|index| format!("({index},?)"))
            .collect::<Vec<_>>()
            .join(",")
    });
    // Keep wanted outermost. Bind NULL for cached or unused slots.
    static INDEXED: LazyLock<String> = LazyLock::new(|| {
        format!(
            "WITH wanted(pos,k) AS (VALUES {slots})
             SELECT w.value, wanted.pos FROM wanted CROSS JOIN opaque_wrapper_ids w
             WHERE wanted.k IS NOT NULL AND w.key=wanted.k",
            slots = *SLOTS,
        )
    });
    // The caller can omit already authenticated IDs. Concurrent uploads can
    // also split a run or interleave two runs. Classify the endpoints once
    // per statement. A dense page need not touch the last key's index leaf.
    // Compare the scalar key outside the rowid subquery to avoid recompiling
    // the statement on each bind. No predicted row is trusted by position.
    fn dense(tail: bool) -> String {
        // All tail lengths share one statement. Bind the real endpoint
        // separately and skip the padding. Full pages need neither.
        let (filter, last, count) = if tail {
            (
                "wanted.k IS NOT NULL AND ",
                format!("?{}", WRAPPER_PAGE_IDS + 1),
                WRAPPER_PAGE_IDS + 2,
            )
        } else {
            ("", (WRAPPER_PAGE_IDS - 1).to_string(), WRAPPER_PAGE_IDS)
        };
        let verified = |candidate: &str| {
            format!(
                "(SELECT p.sequence FROM opaque_wrapper_ids p NOT INDEXED
                  WHERE p.sequence={candidate} AND p.key=wanted.k)"
            )
        };
        let first = "(SELECT sequence FROM opaque_wrapper_ids WHERE key=?1)";
        let forward = verified(&format!("{first}+wanted.pos"));
        let alternating = verified(&format!("{first}+2*wanted.pos"));
        let backward = verified(&format!(
            "(SELECT sequence-{last} FROM opaque_wrapper_ids WHERE key=?{count})+wanted.pos"
        ));
        // For a short split, try both ends. A wider or reversed span goes
        // straight to the index. All misses use the same snapshot.
        format!(
            "WITH wanted(pos,k) AS (VALUES {slots})
             SELECT w.value, wanted.pos FROM wanted CROSS JOIN opaque_wrapper_ids w NOT INDEXED
             WHERE {filter}w.sequence=coalesce(
               CASE (SELECT CASE
                 WHEN (SELECT z.key FROM opaque_wrapper_ids z NOT INDEXED
                       WHERE z.sequence=a.sequence+{last})=?{count} THEN 'dense'
                 ELSE (SELECT CASE
                   WHEN z.sequence=a.sequence+2*{last}
                     AND (SELECT b.key FROM opaque_wrapper_ids b NOT INDEXED
                          WHERE b.sequence=a.sequence+2)=?2 THEN 'alternating'
                   WHEN z.sequence BETWEEN a.sequence+{last}+1
                                      AND a.sequence+{last}+{WRAPPER_PAGE_IDS} THEN 'split'
                   END FROM opaque_wrapper_ids z WHERE z.key=?{count})
                 END FROM opaque_wrapper_ids a WHERE a.key=?1)
               WHEN 'dense' THEN {forward}
               WHEN 'alternating' THEN {alternating}
               WHEN 'split' THEN coalesce({forward},{backward})
               END,
               (SELECT sequence FROM opaque_wrapper_ids WHERE key=wanted.k))",
            slots = *SLOTS,
        )
    }
    static FULL: LazyLock<String> = LazyLock::new(|| dense(false));
    static TAIL: LazyLock<String> = LazyLock::new(|| dense(true));
    match page {
        WrapperPage::Indexed => &INDEXED,
        WrapperPage::Full => &FULL,
        WrapperPage::ColdTail => &TAIL,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum WrapperMode {
    All,
    ProfileFirst,
}

impl WrapperReads {
    // Forget before mutation. Even if a later statement rolls back, losing a
    // hit is harmless. Never publish speculative values from a writer.
    fn forget(&mut self, key: &[u8]) {
        self.entries.remove(key);
        self.previous.remove(key);
    }

    // An exact committed hit can finish a retry. A known absence or
    // different value still needs the ordinary checked write transaction.
    fn matches_committed(
        &self,
        c: &Connection,
        key: &[u8],
        value: &[u8],
    ) -> Result<Option<bool>, LogError> {
        let Some(stamp) = self.revision else {
            return Ok(None);
        };
        let Some(cached) = self.entries.get(key).or_else(|| self.previous.get(key)) else {
            return Ok(None);
        };
        Ok(committed_revision(c)?
            .filter(|now| stamp.unchanged_since(now))
            .map(|_| cached.as_deref() == Some(value)))
    }

    fn select(&mut self, c: &Connection, keys: &[&[u8]]) -> Result<Vec<Option<Vec<u8>>>, LogError> {
        self.select_page(c, keys, WrapperMode::All, &mut WrapperLookup::default())
    }

    fn select_page(
        &mut self,
        c: &Connection,
        keys: &[&[u8]],
        mode: WrapperMode,
        lookup: &mut WrapperLookup,
    ) -> Result<Vec<Option<Vec<u8>>>, LogError> {
        // This profile has one leased writer. TEMP session traffic and
        // participant scratch also advance total_changes. Neither can
        // change a sealed MAIN mapping. Never publish uncommitted hints.
        // A temporary MAIN can commit without flushing a page to disk.
        let revision = committed_revision(c)?;
        if !self
            .revision
            .zip(revision)
            .is_some_and(|(old, now)| old.unchanged_since(&now))
        {
            lookup.invalidated = !self.entries.is_empty() || !self.previous.is_empty();
            self.entries.clear();
            self.previous.clear();
            self.revision = revision;
        }
        if keys.len() > WRAPPER_PAGE_IDS || (mode == WrapperMode::ProfileFirst && keys.len() != 2) {
            return Err(invalid("opaque wrapper page limit"));
        }
        let mut missing = [None; WRAPPER_PAGE_IDS];
        let mut values = Vec::with_capacity(keys.len());
        let mut misses = 0;
        for (index, &key) in keys.iter().enumerate() {
            if let Some(value) = self.entries.get(key).or_else(|| self.previous.get(key)) {
                values.push(value.clone());
            } else {
                missing[index] = Some(key);
                misses += 1;
                values.push(None);
            }
        }
        if mode == WrapperMode::ProfileFirst && values[0].is_some() && missing[1].is_some() {
            // A cached Profile still needs live validation by the caller.
            values.truncate(1);
            return Ok(values);
        }
        if misses == 0 {
            return Ok(values);
        }
        lookup.queried = true;
        #[cfg(test)]
        {
            self.queries += 1;
        }
        if misses == 1 {
            let index = missing.iter().position(Option::is_some).expect("one miss");
            let mut query =
                c.prepare_cached("SELECT value FROM opaque_wrapper_ids WHERE key=?1")?;
            values[index] = WRAPPERS.read_value(&mut query, keys[index])?;
        } else {
            // Only try the extra rowid checks when enough cold keys can
            // benefit. Two misses on a longer page can occupy arbitrary slots.
            let page = match misses {
                WRAPPER_PAGE_IDS => WrapperPage::Full,
                7.. if misses == keys.len() => WrapperPage::ColdTail,
                _ => WrapperPage::Indexed,
            };
            let (sql, bindings) = if keys.len() == 2 {
                (WRAPPER_PAIR_SQL, &missing[..2])
            } else {
                (wrapper_page_sql(page), &missing[..])
            };
            let mut query = c.prepare_cached(sql)?;
            let mut rows = if matches!(page, WrapperPage::ColdTail) {
                for (slot, key) in bindings.iter().enumerate() {
                    query.raw_bind_parameter(slot + 1, key)?;
                }
                let last = keys.len() - 1;
                query.raw_bind_parameter(WRAPPER_PAGE_IDS + 1, last as i64)?;
                query.raw_bind_parameter(WRAPPER_PAGE_IDS + 2, keys[last])?;
                query.raw_query()
            } else {
                query.query(rusqlite::params_from_iter(bindings))?
            };
            while let Some(row) = rows.next()? {
                let index = usize::from(row.get::<_, u8>(1)?);
                values[index] = Some(WRAPPERS.checked_value(row)?);
                if mode == WrapperMode::ProfileFirst && index == 0 && values[1].is_none() {
                    // Drop the statement before stepping the consent arm.
                    // Both publication loops zip with this returned prefix,
                    // so a deferred slot cannot become a cached absence.
                    values.truncate(1);
                    break;
                }
            }
        }
        // Publish no partial page on SQL or blob validation failure.
        if revision.is_some() {
            for (key, value) in missing.into_iter().zip(&values) {
                let Some(key) = key else { continue };
                if self.entries.len() == WRAPPER_READ_LIMIT / 2 {
                    if self.entries.contains_key(key) {
                        continue; // Duplicate miss already inserted by this page.
                    }
                    self.previous.clear();
                    std::mem::swap(&mut self.previous, &mut self.entries);
                    // The discarded batch may contain hits from this page.
                    // Restore all displaced slots, including cached absences.
                    for (&key, value) in keys.iter().zip(&values) {
                        if !self.previous.contains_key(key) {
                            self.entries.insert(key.to_vec(), value.clone());
                        }
                    }
                    break;
                }
                self.entries.insert(key.to_vec(), value.clone());
            }
        }
        Ok(values)
    }
}

const MAX_KEY: usize = 256;
const CHECKPOINTS: Bucket = Bucket {
    table: "opaque_checkpoints",
    entries: 512,
    bytes: 8 * 1024 * 1024,
    value_limit: 16 * 1024,
};
// Completed send-only receipts declined by the primary bucket own this FIFO.
const PUBLICATIONS: Bucket = Bucket {
    table: "opaque_publication_reserve",
    entries: 128,
    bytes: 2 * 1024 * 1024,
    value_limit: 16 * 1024,
};
const RESERVE_SCHEMA: &str = "
CREATE TABLE opaque_publication_reserve(sequence INTEGER PRIMARY KEY,key BLOB NOT NULL UNIQUE CHECK(length(key) BETWEEN 1 AND 256),value BLOB NOT NULL CHECK(length(value)<=16384));
";

// Recovery can be interrupted most often when the completed FIFO is full.
// Keep just the signed ranks in a separate, independently optional FIFO.
const PREFIXES: Bucket = Bucket {
    table: "opaque_publication_prefixes",
    entries: 64,
    bytes: 128 * 1024,
    value_limit: 2 * 1024,
};
const PREFIX_SCHEMA: &str = "
CREATE TABLE opaque_publication_prefixes(sequence INTEGER PRIMARY KEY,key BLOB NOT NULL UNIQUE CHECK(length(key) BETWEEN 1 AND 256),value BLOB NOT NULL CHECK(length(value)<=2048));
";

pub(super) fn initialize_reserve(profile: &ProfileStorage) -> Result<(), LogError> {
    initialize_optional(profile, &PUBLICATIONS, RESERVE_SCHEMA)
}

pub(super) fn initialize_prefixes(profile: &ProfileStorage) -> Result<(), LogError> {
    initialize_optional(profile, &PREFIXES, PREFIX_SCHEMA)
}

fn initialize_optional(
    profile: &ProfileStorage,
    bucket: &Bucket,
    schema: &str,
) -> Result<(), LogError> {
    profile.database().transaction(|c| {
        let exists: bool = c.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name=?1)",
            [bucket.table],
            |r| r.get(0),
        )?;
        if !exists {
            c.execute_batch(schema)?;
            c.execute(
                "INSERT INTO opaque_checkpoint_usage VALUES(?1,0,0)",
                [bucket.table],
            )?;
        }
        crate::storage::profile::manifest::validate_ddl(c, schema)?;
        bucket.usage(c)?;
        Ok(())
    })
}

const WRAPPERS: Bucket = Bucket {
    table: "opaque_wrapper_ids",
    entries: 250_000,
    bytes: 64 * 1024 * 1024,
    value_limit: 256,
};
const SCHEMA: &str = "
CREATE TABLE opaque_checkpoints(sequence INTEGER PRIMARY KEY,key BLOB NOT NULL UNIQUE CHECK(length(key) BETWEEN 1 AND 256),value BLOB NOT NULL CHECK(length(value)<=16384));
CREATE TABLE opaque_wrapper_ids(sequence INTEGER PRIMARY KEY,key BLOB NOT NULL UNIQUE CHECK(length(key) BETWEEN 1 AND 256),value BLOB NOT NULL CHECK(length(value)<=256));
CREATE TABLE opaque_checkpoint_usage(bucket TEXT PRIMARY KEY,records INTEGER NOT NULL CHECK(records>=0),bytes INTEGER NOT NULL CHECK(bytes>=0)) WITHOUT ROWID;
";

struct Bucket {
    table: &'static str,
    entries: i64,
    bytes: i64,
    value_limit: usize,
}

#[derive(Clone, Copy)]
enum Admission<'a> {
    Fifo,
    PreferReserve,
    MoveLegacyPrefix(&'a [u8]),
}

pub(super) fn initialize(profile: &ProfileStorage) -> Result<(), LogError> {
    profile.database().transaction(|c| {
        let exists: bool = c.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='opaque_checkpoint_usage')",
            [],
            |r| r.get(0),
        )?;
        if !exists {
            c.execute_batch(SCHEMA)?;
            for bucket in [&CHECKPOINTS, &WRAPPERS] {
                c.execute(
                    "INSERT INTO opaque_checkpoint_usage VALUES(?1,0,0)",
                    [bucket.table],
                )?;
            }
        }
        crate::storage::profile::manifest::validate_ddl(c, SCHEMA)?;
        for bucket in [&CHECKPOINTS, &WRAPPERS] {
            bucket.usage(c)?;
        }
        Ok(())
    })
}

impl Bucket {
    fn key(&self, key: &[u8]) -> Result<(), LogError> {
        if key.is_empty() || key.len() > MAX_KEY {
            return Err(invalid("opaque cache key limit"));
        }
        Ok(())
    }
    fn usage(&self, c: &Connection) -> Result<(i64, i64), LogError> {
        let (records, bytes): (i64, i64) = c.query_row(
            "SELECT records,bytes FROM opaque_checkpoint_usage WHERE bucket=?1",
            [self.table],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        if !(0..=self.entries).contains(&records) || !(0..=self.bytes).contains(&bytes) {
            return Err(invalid("invalid opaque cache usage"));
        }
        Ok((records, bytes))
    }
    fn get_on(&self, c: &Connection, key: &[u8]) -> Result<Option<Vec<u8>>, LogError> {
        let sql = format!("SELECT value FROM {} WHERE key=?1", self.table);
        let mut statement = c.prepare_cached(&sql)?;
        self.read_value(&mut statement, key)
    }

    fn read_value(
        &self,
        statement: &mut rusqlite::Statement<'_>,
        key: &[u8],
    ) -> Result<Option<Vec<u8>>, LogError> {
        let mut rows = statement.query([key])?;
        let Some(row) = rows.next()? else {
            return Ok(None);
        };
        self.checked_value(row).map(Some)
    }

    fn checked_value(&self, row: &rusqlite::Row<'_>) -> Result<Vec<u8>, LogError> {
        let value = row
            .get_ref(0)?
            .as_blob()
            .map_err(|_| invalid("invalid opaque cache blob"))?;
        if value.len() > self.value_limit {
            return Err(invalid("opaque cache blob limit"));
        }
        Ok(value.to_vec())
    }
    /// Check scalar usage before looking up a replacement. No other row
    /// is needed to decide whether this bucket can avoid FIFO eviction.
    fn fits_without_eviction(
        &self,
        c: &Connection,
        key: &[u8],
        charge: i64,
    ) -> Result<bool, LogError> {
        let (records, bytes) = self.usage(c)?;
        if records < self.entries && bytes + charge <= self.bytes {
            return Ok(true);
        }
        let previous: Option<i64> = c
            .prepare_cached(&format!(
                "SELECT length(key)+length(value) FROM {} WHERE key=?1",
                self.table
            ))?
            .query_row([key], |row| row.get(0))
            .optional()?;
        Ok(previous.is_some_and(|old| old <= bytes && bytes - old + charge <= self.bytes))
    }

    fn preflight(
        &self,
        cache: &OpaqueReceiveCache,
        profile: &ProfileStorage,
        key: &[u8],
        value: &[u8],
        admission: Admission<'_>,
    ) -> Result<Option<bool>, LogError> {
        profile.database().read(|c| {
            if self.table == WRAPPERS.table
                && let Some(same) = cache
                    .wrapper_reads
                    .borrow()
                    .matches_committed(c, key, value)?
            {
                return Ok(same.then_some(true));
            }
            let existing: Option<(i64, bool)> = c
                .prepare_cached(&format!(
                    "SELECT length(key)+length(value),value=?2 FROM {} WHERE key=?1",
                    self.table
                ))?
                .query_row(params![key, value], |r| Ok((r.get(0)?, r.get(1)?)))
                .optional()?;
            if matches!(existing, Some((_, true)))
                && !matches!(admission, Admission::MoveLegacyPrefix(_))
            {
                return Ok(Some(true));
            }
            if self.table == CHECKPOINTS.table && key.ends_with(HISTORY_PUBLICATION_KEY_SUFFIX) {
                let (records, bytes) = self.usage(c)?;
                let previous = existing.map_or(0, |(charge, _)| charge);
                if previous < 0 || previous > bytes {
                    return Err(invalid("invalid opaque cache record charge"));
                }
                let charge = (key.len() + value.len()) as i64;
                if records + i64::from(existing.is_none()) > self.entries
                    || bytes - previous + charge > self.bytes
                {
                    // A nearly full receive store may have just one publication
                    // slot. Keep it when the completed receipt fits the reserve.
                    if matches!(admission, Admission::PreferReserve)
                        && PUBLICATIONS.fits_without_eviction(c, key, charge)?
                    {
                        return Ok(Some(false));
                    }
                    // At most 512 metadata rows; never fetch cached blobs. If all
                    // publication victims together cannot make room, installing
                    // a write authorizer would only expire unrelated SQL plans.
                    let (protected_records, protected_bytes) = cache.protected_usage.read(c)?;
                    if protected_records + 1 > self.entries || protected_bytes + charge > self.bytes
                    {
                        return Ok(Some(false));
                    }
                }
            }
            Ok(None)
        })
    }

    #[track_caller]
    fn transaction<T>(
        &self,
        cache: &OpaqueReceiveCache,
        profile: &ProfileStorage,
        operation: impl FnOnce(&rusqlite::Transaction<'_>) -> Result<T, LogError>,
    ) -> Result<T, LogError> {
        if self.table == WRAPPERS.table {
            // Release the RefCell borrow before the writer invalidates individual
            // keys. Only a successful commit can advance the remaining batch.
            let mut revision = cache.wrapper_reads.borrow().revision;
            let value = profile
                .database()
                .wrapper_mapping_transaction(&mut revision, operation)?;
            cache.wrapper_reads.borrow_mut().revision = revision;
            return Ok(value);
        }
        profile.database().mailbox_checkpoint_transaction(
            &mut cache.wrapper_reads.borrow_mut().revision,
            operation,
        )
    }

    // Keep the read-only probe at its own site. Attribute mutations to the
    // receipt, publication reserve or wrapper producer in host work summaries.
    #[track_caller]
    fn put(
        &self,
        cache: &OpaqueReceiveCache,
        key: &[u8],
        value: &[u8],
        admission: Admission<'_>,
    ) -> Result<bool, LogError> {
        self.key(key)?;
        if value.len() > self.value_limit {
            return Err(invalid("opaque cache blob limit"));
        }
        let profile = cache.checkpoint_profile()?;
        if let Some(result) = self.preflight(cache, profile, key, value, admission)? {
            return Ok(result);
        }
        // Validate the published barrier before entering the SQL guard. The
        // transaction still checks the exact value again; this preflight does
        // not own concurrent mutation.
        cache.checkpoint_source()?.check_write()?;
        self.transaction(cache, profile, |c| {
            let existing: Option<(i64,bool)> = c.query_row(&format!("SELECT length(key)+length(value),value=?2 FROM {} WHERE key=?1",self.table), params![key,value], |r| Ok((r.get(0)?,r.get(1)?))).optional()?;
            // A warmed poll is read-only, including FIFO metadata.
            if matches!(existing,Some((_,true))) && !matches!(admission, Admission::MoveLegacyPrefix(_)) { return Ok(true); }
            let original = self.usage(c)?;
            let (mut records,mut bytes) = original;
            let charge = (key.len()+value.len()) as i64;
            let previous = existing.map_or(0, |(bytes,_)| bytes);
            if previous < 0 || previous > bytes { return Err(invalid("invalid opaque cache record charge")); }
            bytes -= previous;
            let added = i64::from(existing.is_none());
            // Migrate an old signed MTIP1 only on later progress. Never
            // remove a completed receipt which replaced it in the meantime.
            if let Admission::MoveLegacyPrefix(old) = admission {
                if PUBLICATIONS.get_on(c, key)?.as_deref() != Some(old) {
                    return Ok(false);
                }
                PUBLICATIONS.remove_on(c, key)?;
            }
            if self.table == CHECKPOINTS.table && (records+added > self.entries || bytes+charge > self.bytes) {
                let publication = key.ends_with(HISTORY_PUBLICATION_KEY_SUFFIX);
                // Capacity may have changed since the read-only probe.
                if matches!(admission, Admission::PreferReserve)
                    && PUBLICATIONS.fits_without_eviction(c, key, charge)?
                {
                    return Ok(false);
                }
                // Plan before deleting. A publication can lack enough eligible
                // victims; declining its optional write must leave both existing
                // rows and usage counters untouched. Read at most 512 headers.
                let victims = {
                    let mut statement = c.prepare_cached("SELECT sequence,length(key)+length(value) FROM opaque_checkpoints WHERE key<>?1 AND (?2=0 OR substr(key,-?3)=?4) ORDER BY (substr(key,-?3)=?4) DESC,sequence LIMIT ?5")?;
                    let mut rows = statement.query(params![key,publication,HISTORY_PUBLICATION_KEY_SUFFIX.len() as i64,HISTORY_PUBLICATION_KEY_SUFFIX,self.entries])?;
                    let mut victims = Vec::new();
                    while records+added > self.entries || bytes+charge > self.bytes {
                        let Some(row) = rows.next()? else {
                            if publication { return Ok(false); }
                            return Err(invalid("inconsistent opaque cache capacity"));
                        };
                        let sequence: i64 = row.get(0)?;
                        let charged: i64 = row.get(1)?;
                        if records <= 0 || charged < 0 || charged > bytes { return Err(invalid("invalid opaque cache eviction charge")); }
                        records -= 1;
                        bytes -= charged;
                        victims.push(sequence);
                    }
                    victims
                };
                for sequence in victims {
                    c.execute("DELETE FROM opaque_checkpoints WHERE sequence=?1", [sequence])?;
                }
            }
            while records+added > self.entries || bytes+charge > self.bytes {
                let oldest = c.query_row(
                    &format!("SELECT sequence,length(key)+length(value),key FROM {} WHERE key<>?1 ORDER BY sequence LIMIT 1", self.table),
                    [key],
                    |row| {
                        if self.table == WRAPPERS.table {
                            // Same victim row, no additional lookup or retained key list.
                            let victim: Vec<u8> = row.get(2)?;
                            cache.wrapper_reads.borrow_mut().forget(&victim);
                        }
                        Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?))
                    },
                ).optional()?;
                let Some((sequence,charged)) = oldest else { return Err(invalid("inconsistent opaque cache capacity")); };
                if records <= 0 || charged < 0 || charged > bytes { return Err(invalid("invalid opaque cache eviction charge")); }
                c.execute(&format!("DELETE FROM {} WHERE sequence=?1",self.table), [sequence])?;
                records -= 1; bytes -= charged;
            }
            if self.table == WRAPPERS.table {
                cache.wrapper_reads.borrow_mut().forget(key);
            }
            if existing.is_some() {
                c.execute(&format!("UPDATE {} SET value=?2 WHERE key=?1",self.table), params![key,value])?;
            } else {
                c.execute(&format!("INSERT INTO {}(key,value) VALUES(?1,?2)",self.table), params![key,value])?;
            }
            // Equal-size replacements and balanced FIFO turnover keep the
            // same charge. Always finish cross-bucket cleanup below.
            if (records + added, bytes + charge) != original {
                c.execute("UPDATE opaque_checkpoint_usage SET records=?2,bytes=?3 WHERE bucket=?1", params![self.table,records+added,bytes+charge])?;
            }
            // A replacement can move in either direction as capacity changes.
            // Delete the old copy in this same transaction, so later FIFO
            // eviction cannot uncover an obsolete proof.
            if self.table == PUBLICATIONS.table {
                CHECKPOINTS.remove_on(c, key)?;
            } else if self.table == CHECKPOINTS.table && cache.publication_reserve_ready
                && key.ends_with(HISTORY_PUBLICATION_KEY_SUFFIX) {
                PUBLICATIONS.remove_on(c, key)?;
            }
            if cache.publication_prefixes_ready
                && (self.table == PUBLICATIONS.table || self.table == CHECKPOINTS.table)
                && key.ends_with(HISTORY_PUBLICATION_KEY_SUFFIX) {
                PREFIXES.remove_on(c, key)?;
            }
            Ok(true)
        })
    }
    fn contains_on(&self, c: &Connection, key: &[u8]) -> Result<bool, LogError> {
        Ok(c.prepare_cached(&format!(
            "SELECT EXISTS(SELECT 1 FROM {} WHERE key=?1)",
            self.table
        ))?
        .query_row([key], |row| row.get(0))?)
    }
    fn remove_on(&self, c: &Connection, key: &[u8]) -> Result<(), LogError> {
        let charge: Option<i64> = c
            .query_row(
                &format!(
                    "SELECT length(key)+length(value) FROM {} WHERE key=?1",
                    self.table
                ),
                [key],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(charge) = charge {
            let (records, bytes) = self.usage(c)?;
            if records <= 0 || charge < 0 || charge > bytes {
                return Err(invalid("invalid opaque cache removal charge"));
            }
            c.execute(&format!("DELETE FROM {} WHERE key=?1", self.table), [key])?;
            c.execute(
                "UPDATE opaque_checkpoint_usage SET records=?2,bytes=?3 WHERE bucket=?1",
                params![self.table, records - 1, bytes - charge],
            )?;
        }
        Ok(())
    }
}

type CheckpointLookup = Result<(Option<Vec<u8>>, bool), LogError>;

impl OpaqueReceiveCache {
    fn checkpoint_source(&self) -> Result<&PublishedHistorySource, LogError> {
        if !self.checkpoints_ready {
            return Err(invalid("opaque checkpoint cache unavailable"));
        }
        self.source
            .as_ref()
            .ok_or_else(|| invalid("opaque checkpoint owner unavailable"))
    }
    fn checkpoint_profile(&self) -> Result<&ProfileStorage, LogError> {
        let source = self.checkpoint_source()?;
        source.check_barrier()?;
        Ok(source.profile())
    }
    pub(in crate::node) fn get_checkpoint(&self, key: &[u8]) -> Result<Option<Vec<u8>>, LogError> {
        Ok(self.checkpoint_with_origin(key)?.0)
    }
    // The origin bit identifies a reserve hit. Older releases could keep
    // partially dispatched ranks there. All lookups share the same guard.
    pub(in crate::node) fn checkpoint_with_origin(&self, key: &[u8]) -> CheckpointLookup {
        CHECKPOINTS.key(key)?;
        self.checkpoint_profile()?
            .database()
            .read(|c| self.checkpoint_with_origin_on(c, key))
    }

    pub(in crate::node) fn mailbox_checkpoint(
        &self,
        log: &std::sync::Mutex<PersistentEventLog>,
        key: &[u8],
    ) -> Result<((i64, i64), CheckpointLookup), LogError> {
        // Validate the filesystem barrier before taking the log lock. A
        // missing optional store cannot relax the mandatory revision check.
        let profile = CHECKPOINTS.key(key).and_then(|_| self.checkpoint_profile());
        let log = log.lock().expect("log lock");
        let repo = log.repository()?;
        let profile = match profile {
            Ok(profile) => profile,
            Err(error) => return Ok((repo.mailbox_revisions()?, Err(error))),
        };
        let db = profile.database();
        let lookup = |c: &Connection| self.checkpoint_with_origin_on(c, key);
        if repo.uses_database(db) {
            return db.read_with_optional(|c| repo.current_mailbox_revisions_on(c), lookup);
        }
        let revisions = repo.mailbox_revisions()?;
        drop(log);
        Ok((revisions, db.read(lookup)))
    }

    fn checkpoint_with_origin_on(&self, c: &Connection, key: &[u8]) -> CheckpointLookup {
        // Both tables belong to this published profile. A primary error
        // must not fall through to potentially stale reserve data.
        let primary = CHECKPOINTS.get_on(c, key)?;
        if primary.is_none() && key.ends_with(HISTORY_PUBLICATION_KEY_SUFFIX) {
            if self.publication_reserve_ready
                && let Some(bytes) = PUBLICATIONS.get_on(c, key)?
            {
                return Ok((Some(bytes), true));
            }
            if self.publication_prefixes_ready {
                return Ok((PREFIXES.get_on(c, key)?, false));
            }
        }
        Ok((primary, false))
    }
    #[track_caller]
    pub(in crate::node) fn put_checkpoint(
        &self,
        key: &[u8],
        value: &[u8],
    ) -> Result<bool, LogError> {
        CHECKPOINTS.put(self, key, value, Admission::Fifo)
    }
    /// Only the signed, completed publication caller can retry a declined
    /// primary save in the reserve. General checkpoints retain their FIFO.
    #[track_caller]
    pub(in crate::node) fn put_completed_publication_primary(
        &self,
        key: &[u8],
        value: &[u8],
    ) -> Result<bool, LogError> {
        if !key.ends_with(HISTORY_PUBLICATION_KEY_SUFFIX) {
            return Err(invalid("expected publication checkpoint"));
        }
        let admission = if self.publication_reserve_ready {
            Admission::PreferReserve
        } else {
            Admission::Fifo
        };
        CHECKPOINTS.put(self, key, value, admission)
    }
    pub(in crate::node) fn remove_checkpoint(&self, key: &[u8]) -> Result<(), LogError> {
        CHECKPOINTS.key(key)?;
        let profile = self.checkpoint_profile()?;
        let publication = key.ends_with(HISTORY_PUBLICATION_KEY_SUFFIX);
        let buckets = [
            Some(&CHECKPOINTS),
            (publication && self.publication_reserve_ready).then_some(&PUBLICATIONS),
            (publication && self.publication_prefixes_ready).then_some(&PREFIXES),
        ];
        if !profile.database().read(|c| {
            for bucket in buckets.into_iter().flatten() {
                if bucket.contains_on(c, key)? {
                    return Ok(true);
                }
            }
            Ok(false)
        })? {
            return Ok(());
        }
        self.checkpoint_source()?.check_write()?;
        CHECKPOINTS.transaction(self, profile, |c| {
            for bucket in buckets.into_iter().flatten() {
                bucket.remove_on(c, key)?;
            }
            Ok(())
        })
    }
    pub(in crate::node) fn reserve_completed_publication(
        &self,
        key: &[u8],
        value: &[u8],
    ) -> Result<bool, LogError> {
        if !self.publication_reserve_ready || !key.ends_with(HISTORY_PUBLICATION_KEY_SUFFIX) {
            return Ok(false);
        }
        PUBLICATIONS.put(self, key, value, Admission::Fifo)
    }
    pub(in crate::node) fn reserve_interrupted_publication(
        &self,
        key: &[u8],
        value: &[u8],
        legacy: Option<&[u8]>,
    ) -> Result<bool, LogError> {
        if !self.publication_prefixes_ready || !key.ends_with(HISTORY_PUBLICATION_KEY_SUFFIX) {
            return Ok(false);
        }
        PREFIXES.put(
            self,
            key,
            value,
            legacy.map_or(Admission::Fifo, Admission::MoveLegacyPrefix),
        )
    }
    pub(in crate::node) fn get_wrapper_hint(
        &self,
        key: &[u8],
    ) -> Result<Option<Vec<u8>>, LogError> {
        WRAPPERS.key(key)?;
        self.checkpoint_profile()?.database().read(|c| {
            Ok(self
                .wrapper_reads
                .borrow_mut()
                .select(c, &[key])?
                .pop()
                .flatten())
        })
    }
    /// One selected history page shares a publication barrier and SQL read.
    /// The caller must still authenticate each optional mapping under its key.
    #[track_caller]
    pub(in crate::node) fn get_wrapper_hint_page(
        &self,
        keys: &[Vec<u8>],
    ) -> Result<Vec<Option<Vec<u8>>>, LogError> {
        self.wrapper_page(keys, WrapperMode::All)
    }

    /// A one-slot result defers consent until the Profile fails validation.
    #[track_caller]
    pub(in crate::node) fn get_semantic_hints(
        &self,
        keys: &[Vec<u8>; 2],
    ) -> Result<Vec<Option<Vec<u8>>>, LogError> {
        self.wrapper_page(keys, WrapperMode::ProfileFirst)
    }

    #[track_caller]
    fn wrapper_page(
        &self,
        keys: &[Vec<u8>],
        mode: WrapperMode,
    ) -> Result<Vec<Option<Vec<u8>>>, LogError> {
        if keys.len() > WRAPPER_PAGE_IDS {
            return Err(invalid("opaque wrapper page limit"));
        }
        let mut lookup = WrapperLookup::default();
        let mut slots: [&[u8]; WRAPPER_PAGE_IDS] = [&[]; WRAPPER_PAGE_IDS];
        for (slot, key) in slots.iter_mut().zip(keys) {
            WRAPPERS.key(key)?;
            *slot = key.as_slice();
        }
        let values = self.checkpoint_profile()?.database().read(|c| {
            self.wrapper_reads
                .borrow_mut()
                .select_page(c, &slots[..keys.len()], mode, &mut lookup)
        })?;
        work_summary::wrapper_page(
            mode == WrapperMode::ProfileFirst,
            lookup,
            values.len() < keys.len(),
        );
        Ok(values)
    }
    #[track_caller]
    pub(in crate::node) fn put_wrapper_hint(
        &self,
        key: &[u8],
        value: &[u8],
    ) -> Result<bool, LogError> {
        WRAPPERS.put(self, key, value, Admission::Fifo)
    }
    pub(in crate::node) fn session_epoch(&self) -> [u8; 16] {
        self.session
    }
    /// Resolve only this page's IDs; release the SQL guard before retained-log
    /// checks, since the event log can share the same profile connection.
    #[cfg(test)]
    pub(in crate::node) fn seen_selected(
        &self,
        mailbox: ConversationId,
        ids: &[EventId],
        log: &PersistentEventLog,
    ) -> Result<HashSet<EventId>, LogError> {
        let mut seen = self.session_seen_selected(mailbox, ids, log)?;
        seen.extend(self.retained_seen_selected(mailbox, ids, log)?);
        Ok(seen)
    }

    pub(in crate::node) fn session_seen_selected(
        &self,
        mailbox: ConversationId,
        ids: &[EventId],
        log: &PersistentEventLog,
    ) -> Result<HashSet<EventId>, LogError> {
        self.selected_hints(mailbox, ids, log, true)
    }

    pub(in crate::node) fn retained_seen_selected(
        &self,
        mailbox: ConversationId,
        ids: &[EventId],
        log: &PersistentEventLog,
    ) -> Result<HashSet<EventId>, LogError> {
        self.selected_hints(mailbox, ids, log, false)
    }

    /// Verify a bounded, consecutive prefix under fresh retained-log authority.
    /// Repair must still examine an explicit dependency to update its recipe.
    pub(in crate::node) fn retained_seen_prefix(
        &self,
        mailbox: ConversationId,
        ids: &[EventId],
        log: &PersistentEventLog,
        scope_hint: &mut Option<ConversationId>,
        required: Option<&HashSet<EventId>>,
    ) -> Result<usize, LogError> {
        let Some(source) = &self.source else {
            return Ok(0);
        };
        let mut inner_ids = [EventId::new([0; 32]); RETAINED_PREFIX_LIMIT];
        if ids.len() > inner_ids.len() {
            return Err(LogError::InvalidPageBudget);
        }
        let database = source.profile().database();
        let shared = log
            .repository()
            .ok()
            .filter(|repo| repo.uses_database(database));
        let count = database.read(|c| {
            let mut statement = c.prepare_cached(RETAINED_INNER_SQL)?;
            statement.raw_bind_parameter(1, mailbox.as_bytes().as_slice())?;
            let mut lookup = |outer: &EventId| -> Result<Option<EventId>, LogError> {
                statement.raw_bind_parameter(2, outer.as_bytes().as_slice())?;
                statement
                    .raw_query()
                    .next()?
                    .map(|row| id(row, 0))
                    .transpose()
                    .map(|id| id.filter(|inner| !required.is_some_and(|set| set.contains(inner))))
            };
            if let Some(repo) = shared {
                // A mapping may outlive the inner event. Stop at the first
                // gap instead of rereading the rest of a sliding window.
                return repo.retained_prefix_len_on(c, ids, scope_hint, |outer| {
                    let Some(inner) = lookup(outer)? else {
                        return Ok(None);
                    };
                    log.repository_for_read(&inner)?;
                    Ok(Some(inner))
                });
            }
            // Legacy logs and distinct owners must never nest read guards.
            for (index, outer) in ids.iter().enumerate() {
                let Some(inner) = lookup(outer)? else {
                    return Ok(index);
                };
                inner_ids[index] = inner;
            }
            Ok(ids.len())
        })?;
        if shared.is_some() || count == 0 {
            return Ok(count);
        }
        log.retained_prefix_len(&inner_ids[..count], scope_hint)
    }

    fn selected_hints(
        &self,
        mailbox: ConversationId,
        ids: &[EventId],
        log: &PersistentEventLog,
        session_only: bool,
    ) -> Result<HashSet<EventId>, LogError> {
        if ids.len() > 1500 {
            return Err(invalid("opaque selected hint page limit"));
        }
        let Some(profile) = &self.profile else {
            return Ok(HashSet::new());
        };
        if !session_only && self.source.is_none() {
            return Ok(HashSet::new());
        }
        let candidates = profile.database().read(|c| {
            let sql = if session_only {
                "SELECT inner_id FROM temp.opaque_runtime_session_hints WHERE mailbox=?1 AND outer_id=?2 AND session=?3"
            } else {
                "SELECT inner_id FROM opaque_retained_hints WHERE mailbox=?1 AND outer_id=?2"
            };
            let mut statement = c.prepare_cached(sql)?;
            let mut result = Vec::with_capacity(ids.len());
            for outer in ids {
                let mailbox = mailbox.as_bytes().as_slice();
                let id_bytes = outer.as_bytes().as_slice();
                let mut rows = if session_only {
                    statement.query(params![mailbox, id_bytes, self.session.as_slice()])?
                } else {
                    statement.query(params![mailbox, id_bytes])?
                };
                if let Some(row) = rows.next()? {
                    let inner = if session_only && matches!(row.get_ref(0)?, rusqlite::types::ValueRef::Null) {
                        None
                    } else {
                        Some(id(row,0)?)
                    };
                    result.push((*outer,inner));
                }
            }
            Ok(result)
        })?;
        let mut seen = HashSet::with_capacity(candidates.len());
        for (outer, inner) in candidates {
            if let Some(inner) = inner
                && !log.has(&inner)?
            {
                continue;
            }
            seen.insert(outer);
        }
        Ok(seen)
    }
}

impl OpaqueReceiveCache {
    /// Readiness remains visible even when an optional usage row cannot be read.
    pub(in crate::node) fn observation_readiness(&self) -> (bool, bool, bool) {
        (
            self.source.is_some(),
            self.checkpoints_ready,
            self.session_cleaned,
        )
    }
    /// Scalar counter rows only; no hint enumeration or schema initialization.
    pub(in crate::node) fn observe_usage(&self) -> Result<([i64; 7], bool), LogError> {
        let Some(profile) = &self.profile else {
            return Ok(([0; 7], self.session_cleaned));
        };
        profile.database().read(|c| {
            let (records, bytes): (i64, i64) = c.query_row(
                "SELECT records,bytes FROM opaque_hint_owner WHERE singleton=1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            let session: i64 = c.query_row(
                "SELECT records FROM temp.opaque_runtime_session_usage WHERE singleton=1",
                [],
                |r| r.get(0),
            )?;
            let checkpoint = CHECKPOINTS.usage(c)?;
            let wrappers = WRAPPERS.usage(c)?;
            Ok((
                [
                    records,
                    bytes,
                    session,
                    checkpoint.0,
                    checkpoint.1,
                    wrappers.0,
                    wrappers.1,
                ],
                self.session_cleaned,
            ))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::identity::{account::Account, device::DeviceIdentity};
    use crate::storage::profile::ProfileStorageLease;

    fn fixture() -> (
        tempfile::TempDir,
        Arc<ProfileStorage>,
        DeviceIdentity,
        Account,
        OpaqueReceiveCache,
    ) {
        let root = tempfile::tempdir().unwrap();
        let device = DeviceIdentity::generate();
        let account = Account::generate();
        let profile = ProfileStorage::open_participant(
            ProfileStorageLease::acquire(root.path()).unwrap(),
            &device.public(),
            &account.public(),
            &root.path().join("events"),
            &root.path().join("sent"),
            "pw",
        )
        .unwrap();
        profile.complete_participant("pw", None).unwrap();
        let cache = OpaqueReceiveCache::open(
            profile.clone(),
            &root.path().join("events"),
            "pw",
            &device.public(),
            &account.account_id(),
        );
        (root, profile, device, account, cache)
    }

    fn retained_pairs() -> Vec<(EventId, EventId)> {
        (0_u64..130)
            .map(|number| {
                let mut bytes = [0; 32];
                bytes[..8].copy_from_slice(&number.to_be_bytes());
                (EventId::new(bytes), EventId::new([9; 32]))
            })
            .collect()
    }

    fn assert_quiet_io(operation: impl FnOnce(&mut OpaqueReceiveCache)) {
        let (_root, profile, _device, _account, mut cache) = fixture();
        cache.put_checkpoint(b"checkpoint", b"sealed").unwrap();
        cache.put_wrapper_hint(b"wrapper", b"outer").unwrap();
        cache.remember(ConversationId::new([1; 32]), &retained_pairs());
        let changes = profile.database().read(|c| Ok(c.total_changes())).unwrap();
        crate::storage::profile::publication::tests::PARENT_SYNCS.with(|value| value.set(0));
        operation(&mut cache);
        assert_eq!(
            profile.database().read(|c| Ok(c.total_changes())).unwrap(),
            changes,
            "unchanged optional cache operations must not mutate SQL"
        );
        assert_eq!(
            crate::storage::profile::publication::tests::PARENT_SYNCS.with(|value| value.get()),
            0,
            "unchanged optional cache operations must not synchronize the parent directory"
        );
    }

    #[test]
    fn wrapper_reads_two_keys_skip_unused_page_slots() {
        use rusqlite::StatementStatus;
        let root = tempfile::tempdir().unwrap();
        let c = Connection::open(root.path().join("wrappers.db")).unwrap();
        c.execute_batch(SCHEMA).unwrap();
        c.execute_batch(
            "INSERT INTO opaque_wrapper_ids(key,value) VALUES(x'61',x'01'),(x'62',x'02'),(x'63','bad')",
        )
        .unwrap();
        // Compare the production selector with the same pair on the padded page.
        let keys: [&[u8]; 2] = [b"a", b"a"];
        let mut padded = [None; WRAPPER_PAGE_IDS];
        padded[..2].copy_from_slice(&keys.map(Some));
        let mut baseline = c.prepare(wrapper_page_sql(WrapperPage::Indexed)).unwrap();
        {
            let mut rows = baseline.query(rusqlite::params_from_iter(padded)).unwrap();
            assert!(rows.next().unwrap().is_some());
            assert!(rows.next().unwrap().is_some());
            assert!(rows.next().unwrap().is_none());
        }
        let mut reads = WrapperReads::default();
        assert_eq!(
            reads.select(&c, &keys).unwrap(),
            [Some(vec![1]), Some(vec![1])]
        );
        let steps = c
            .prepare_cached(WRAPPER_PAIR_SQL)
            .unwrap()
            .get_status(StatementStatus::VmStep);
        assert!(steps > 0 && steps < baseline.get_status(StatementStatus::VmStep));

        // Only positions 1 and 3 are cold. Keep both cached copies in place.
        let page: [&[u8]; 4] = [b"a", b"x", b"a", b"b"];
        for _ in 0..2 {
            assert_eq!(
                reads.select(&c, &page).unwrap(),
                [Some(vec![1]), None, Some(vec![1]), Some(vec![2])]
            );
        }
        assert_eq!(reads.queries, 2);
        let mut cold = WrapperReads::default();
        assert!(cold.select(&c, &[b"a", b"c"]).is_err());
        assert!(cold.entries.is_empty() && cold.previous.is_empty());
    }

    #[test]
    fn semantic_page_defers_consent_without_caching_an_absence_on_rotation() {
        use rusqlite::StatementStatus;
        let (_root, profile, _device, _account, cache) = fixture();
        let keys = [b"profile".to_vec(), b"consent".to_vec()];
        cache.put_wrapper_hint(&keys[0], b"p").unwrap();
        cache.put_wrapper_hint(&keys[1], b"c").unwrap();
        // Inserting the Profile rotates the cache. Neither publication loop
        // may infer a negative result for the unvisited second key.
        for i in 0..WRAPPER_READ_LIMIT / 2 {
            cache.get_wrapper_hint(&i.to_le_bytes()).unwrap();
        }
        let expected = Some(b"p".to_vec());
        let before = cache.wrapper_reads.borrow().queries;
        for _ in 0..2 {
            assert_eq!(
                cache.get_semantic_hints(&keys).unwrap(),
                std::slice::from_ref(&expected)
            );
        }
        assert_eq!(cache.wrapper_reads.borrow().queries, before + 1);
        profile
            .database()
            .read(|c| {
                let short = c
                    .prepare_cached(WRAPPER_PAIR_SQL)?
                    .get_status(StatementStatus::VmStep);
                let mut full = c.prepare(WRAPPER_PAIR_SQL)?;
                {
                    let mut rows = full.query(params![&keys[0], &keys[1]])?;
                    assert!(rows.next()?.is_some());
                    assert!(rows.next()?.is_some());
                    assert!(rows.next()?.is_none());
                }
                assert!(short > 0 && short < full.get_status(StatementStatus::VmStep));
                Ok(())
            })
            .unwrap();
        let consent = Some(b"c".to_vec());
        assert_eq!(
            cache.get_wrapper_hint_page(&keys).unwrap(),
            [expected, consent]
        );
        assert_eq!(cache.wrapper_reads.borrow().queries, before + 2);
    }

    #[test]
    fn wrapper_reads_reuse_exact_hits_and_misses_until_a_write() {
        let (_root, _profile, _device, _account, cache) = fixture();
        let keys = [b"a".to_vec(), b"b".to_vec()];
        cache.put_wrapper_hint(b"a", b"first").unwrap();
        let expected = vec![Some(b"first".to_vec()), None];
        assert_eq!(cache.get_wrapper_hint_page(&keys).unwrap(), expected);
        assert_eq!(cache.get_wrapper_hint(b"a").unwrap(), expected[0]);
        assert_eq!(cache.get_wrapper_hint(b"b").unwrap(), None);
        assert_eq!(cache.wrapper_reads.borrow().queries, 1);
        cache.put_wrapper_hint(b"a", b"next").unwrap();
        cache.put_wrapper_hint(b"b", b"new").unwrap();
        assert_eq!(
            cache.get_wrapper_hint_page(&keys).unwrap(),
            vec![Some(b"next".to_vec()), Some(b"new".to_vec())]
        );
        assert_eq!(cache.wrapper_reads.borrow().queries, 2);
        for n in 0..=WRAPPER_READ_LIMIT {
            cache.get_wrapper_hint(&n.to_le_bytes()).unwrap();
        }
        let reads = cache.wrapper_reads.borrow();
        assert!(reads.entries.len() + reads.previous.len() <= WRAPPER_READ_LIMIT);
    }

    #[test]
    fn wrapper_reads_survive_scratch_and_noop_but_refresh_on_committed_changes() {
        let (_root, profile, _device, _account, mut cache) = fixture();
        let keys = [b"a".to_vec(), b"missing".to_vec()];
        cache.put_wrapper_hint(b"a", b"first").unwrap();
        let expected = vec![Some(b"first".to_vec()), None];
        assert_eq!(cache.get_wrapper_hint_page(&keys).unwrap(), expected);
        cache.remember_session(ConversationId::new([7; 32]), &[EventId::new([8; 32])]);
        assert_eq!(cache.get_wrapper_hint_page(&keys).unwrap(), expected);
        assert_eq!(cache.wrapper_reads.borrow().queries, 1, "TEMP progress");
        profile
            .database()
            .transaction(|tx| {
                tx.execute("UPDATE opaque_wrapper_ids SET value=value WHERE 0", [])?;
                Ok(())
            })
            .unwrap();
        assert_eq!(cache.get_wrapper_hint_page(&keys).unwrap(), expected);
        assert_eq!(cache.wrapper_reads.borrow().queries, 1, "zero-row UPDATE");
        cache.put_wrapper_hint(b"missing", b"new").unwrap();
        assert_eq!(
            cache.get_wrapper_hint(b"missing").unwrap(),
            Some(b"new".to_vec())
        );
        assert_eq!(cache.wrapper_reads.borrow().queries, 2);
    }

    #[test]
    fn wrapper_reads_keep_hot_page_during_independent_mailbox_progress() {
        let (_root, profile, _device, _account, mut cache) = fixture();
        let keys: Vec<_> = (0u8..WRAPPER_PAGE_IDS as u8).map(|i| vec![i]).collect();
        let mut expected = vec![None; keys.len()];
        for i in (0..keys.len()).step_by(2) {
            assert!(cache.put_wrapper_hint(&keys[i], &[i as u8]).unwrap());
            expected[i] = Some(vec![i as u8]);
        }
        let mailbox = ConversationId::new([77; 32]);
        let read = |cache: &OpaqueReceiveCache| {
            assert_eq!(cache.get_wrapper_hint_page(&keys).unwrap(), expected);
        };
        read(&cache);
        let before = cache.wrapper_reads.borrow().queries;
        for i in 0u8..8 {
            let other = [99, i];
            cache.remember(mailbox, &[(EventId::new([i; 32]), EventId::new([88; 32]))]);
            read(&cache);
            assert!(cache.put_wrapper_hint(&other, b"new").unwrap());
            read(&cache);
            assert!(cache.put_wrapper_hint(&other, b"updated").unwrap());
            read(&cache);
        }
        let count = profile
            .database()
            .read(|c| {
                Ok(
                    c.query_row("SELECT count(*) FROM opaque_retained_hints", [], |r| {
                        r.get::<_, i64>(0)
                    })?,
                )
            })
            .unwrap();
        assert_eq!(count, 8);
        assert_eq!(cache.wrapper_reads.borrow().queries - before, 0);
    }

    #[test]
    fn wrapper_preflight_reuses_only_committed_hits_and_misses() {
        let (_root, profile, _device, _account, cache) = fixture();
        let db = profile.database();
        let runs = || {
            db.read(|c| {
                Ok(c.prepare_cached(
                    "SELECT length(key)+length(value),value=?2 FROM opaque_wrapper_ids WHERE key=?1"
                )?.reset_status(rusqlite::StatementStatus::Run))
            })
            .unwrap()
        };
        assert!(cache.put_wrapper_hint(b"a", b"one").unwrap());
        assert_eq!(runs(), 1);
        assert_eq!(
            cache.get_wrapper_hint(b"a").unwrap().as_deref(),
            Some(b"one".as_slice())
        );
        assert_eq!(cache.get_wrapper_hint(b"b").unwrap(), None);
        for _ in 0..8 {
            assert!(cache.put_wrapper_hint(b"a", b"one").unwrap());
        }
        assert!(cache.put_wrapper_hint(b"b", b"two").unwrap());
        assert!(cache.put_wrapper_hint(b"a", b"three").unwrap());
        assert_eq!(runs(), 0);
        assert_eq!(
            cache.get_wrapper_hint(b"b").unwrap().as_deref(),
            Some(b"two".as_slice())
        );
        assert_eq!(
            cache.get_wrapper_hint(b"a").unwrap().as_deref(),
            Some(b"three".as_slice())
        );
        // An outside update makes the previously equivalent retry necessary.
        db.transaction(|tx| {
            tx.execute(
                "UPDATE opaque_wrapper_ids SET value=?1 WHERE key=?2",
                params![b"changed", b"a"],
            )?;
            Ok(())
        })
        .unwrap();
        assert!(cache.put_wrapper_hint(b"a", b"three").unwrap());
        assert_eq!(runs(), 1);
        assert_eq!(
            cache.get_wrapper_hint(b"a").unwrap().as_deref(),
            Some(b"three".as_slice())
        );
    }

    #[test]
    fn wrapper_eviction_can_spend_the_exact_remaining_charge() {
        let (_root, _profile, _device, _account, cache) = fixture();
        let bucket = Bucket {
            entries: 1,
            ..WRAPPERS
        };
        assert!(bucket.put(&cache, b"a", b"first", Admission::Fifo).unwrap());
        assert!(
            bucket
                .put(&cache, b"b", b"second", Admission::Fifo)
                .unwrap()
        );
        assert_eq!(cache.get_wrapper_hint(b"a").unwrap(), None);
        assert_eq!(
            cache.get_wrapper_hint(b"b").unwrap().as_deref(),
            Some(b"second".as_slice())
        );
    }

    #[test]
    fn wrapper_writers_do_not_hide_prior_changes_or_learn_failed_evictions() {
        let (_root, profile, _device, _account, mut cache) = fixture();
        let db = profile.database();
        let bucket = Bucket {
            entries: 2,
            ..WRAPPERS
        };
        let put = |cache: &OpaqueReceiveCache, key: &[u8], value: &[u8]| {
            bucket.put(cache, key, value, Admission::Fifo)
        };
        assert!(put(&cache, b"a", b"first").unwrap());
        assert!(put(&cache, b"b", b"hot").unwrap());
        let read = |cache: &OpaqueReceiveCache, key: &[u8]| cache.get_wrapper_hint(key).unwrap();
        for (i, value) in [b"next".as_slice(), b"latest"].into_iter().enumerate() {
            assert!(read(&cache, b"a").is_some());
            db.transaction(|tx| {
                tx.execute(
                    "UPDATE opaque_wrapper_ids SET value=?1 WHERE key=?2",
                    params![value, b"a"],
                )?;
                Ok(())
            })
            .unwrap();
            if i == 0 {
                assert!(put(&cache, b"b", b"other").unwrap());
            } else {
                cache.remember(ConversationId::new([11; 32]), &retained_pairs()[..1]);
            }
            assert_eq!(read(&cache, b"a").as_deref(), Some(value));
        }
        // Eviction precedes insertion. An aborted INSERT must leave both
        // the victim and the previously observed absence readable as before.
        db.transaction(|tx| {
            tx.execute_batch(
                "CREATE TRIGGER fail_wrapper BEFORE INSERT ON opaque_wrapper_ids
                 BEGIN SELECT RAISE(ABORT,'injected mapping failure'); END;",
            )?;
            Ok(())
        })
        .unwrap();
        assert_eq!(read(&cache, b"a"), Some(b"latest".to_vec()));
        assert_eq!(read(&cache, b"c"), None);
        assert!(put(&cache, b"c", b"new").is_err());
        assert_eq!(read(&cache, b"a"), Some(b"latest".to_vec()));
        assert_eq!(read(&cache, b"c"), None);
        db.transaction(|tx| {
            tx.execute_batch("DROP TRIGGER fail_wrapper")?;
            Ok(())
        })
        .unwrap();
        assert!(put(&cache, b"c", b"new").unwrap());
        assert_eq!(read(&cache, b"a"), None);
        assert_eq!(read(&cache, b"c"), Some(b"new".to_vec()));
    }

    #[test]
    fn wrapper_fifo_forgets_only_victims_and_the_changed_slot() {
        let (_root, _profile, _device, _account, cache) = fixture();
        let bucket = Bucket {
            entries: 3,
            ..WRAPPERS
        };
        let put = |key: &[u8], value: &[u8]| {
            assert!(bucket.put(&cache, key, value, Admission::Fifo).unwrap());
        };
        put(b"a", b"A");
        put(b"b", b"B");
        put(b"c", b"C");
        let read = |key: &[u8]| cache.get_wrapper_hint(key).unwrap();
        assert_eq!(read(b"a"), Some(b"A".to_vec()));
        assert_eq!(read(b"b"), Some(b"B".to_vec()));
        assert_eq!(read(b"d"), None);
        assert_eq!(read(b"missing"), None);
        // Keep the victim, a surviving mapping and an absence in the older batch.
        for n in 0..WRAPPER_READ_LIMIT / 2 {
            assert_eq!(read(&n.to_be_bytes()), None);
        }
        assert!(
            cache
                .wrapper_reads
                .borrow()
                .previous
                .contains_key(&b"a"[..])
        );
        let before = cache.wrapper_reads.borrow().queries;
        put(b"d", b"D");
        assert_eq!(read(b"b"), Some(b"B".to_vec()));
        assert_eq!(read(b"missing"), None);
        let repeated = cache.wrapper_reads.borrow().queries - before;
        assert_eq!(read(b"a"), None);
        assert_eq!(read(b"d"), Some(b"D".to_vec()));
        put(b"b", b"replacement");
        assert_eq!(read(b"b"), Some(b"replacement".to_vec()));
        assert_eq!(repeated, 0);
    }

    #[test]
    fn wrapper_reads_reuse_hits_and_misses_across_receipt_updates() {
        let (_root, profile, _device, _account, cache) = fixture();
        let keys = [b"a".to_vec(), b"missing".to_vec()];
        cache.put_wrapper_hint(b"a", b"first").unwrap();
        let expected = vec![Some(b"first".to_vec()), None];
        assert_eq!(cache.get_wrapper_hint_page(&keys).unwrap(), expected);
        for i in 0_u8..8 {
            assert!(cache.put_checkpoint(b"receive", &[i]).unwrap());
            assert_eq!(cache.get_wrapper_hint_page(&keys).unwrap(), expected);
        }
        cache.remove_checkpoint(b"receive").unwrap();
        assert_eq!(cache.get_wrapper_hint_page(&keys).unwrap(), expected);
        assert_eq!(cache.wrapper_reads.borrow().queries, 1);

        // A later receipt must never conceal a prior ordinary write, even if
        // the wrapper has not been read since that write.
        profile
            .database()
            .transaction(|tx| {
                tx.execute(
                    "UPDATE opaque_wrapper_ids SET value=x'02' WHERE key=x'61'",
                    [],
                )?;
                Ok(())
            })
            .unwrap();
        cache.put_checkpoint(b"receive", b"next").unwrap();
        assert_eq!(cache.get_wrapper_hint(b"a").unwrap(), Some(vec![2]));
        cache.put_wrapper_hint(b"missing", b"new").unwrap();
        cache.remove_checkpoint(b"receive").unwrap();
        assert_eq!(
            cache.get_wrapper_hint(b"missing").unwrap(),
            Some(b"new".to_vec())
        );
    }

    #[test]
    fn wrapper_reads_bypass_temporary_main_without_pager_evidence() {
        for c in [
            Connection::open("").unwrap(),
            Connection::open_in_memory().unwrap(),
        ] {
            c.execute_batch(SCHEMA).unwrap();
            let mut reads = WrapperReads::default();
            assert_eq!(reads.select(&c, &[b"a"]).unwrap(), vec![None]);
            c.execute(
                "INSERT INTO opaque_wrapper_ids(key,value) VALUES(x'61',x'01')",
                [],
            )
            .unwrap();
            assert_eq!(reads.select(&c, &[b"a"]).unwrap(), vec![Some(vec![1])]);
            assert!(reads.entries.is_empty() && reads.previous.is_empty());
        }
    }

    #[test]
    fn wrapper_reads_never_publish_rolled_back_values() {
        let (_root, profile, _device, _account, cache) = fixture();
        cache.put_wrapper_hint(b"a", b"first").unwrap();
        assert_eq!(
            cache.get_wrapper_hint(b"a").unwrap(),
            Some(b"first".to_vec())
        );
        let result: Result<(), LogError> = profile.database().transaction(|tx| {
            tx.execute(
                "UPDATE opaque_wrapper_ids SET value=?1 WHERE key=?2",
                params![b"temporary", b"a"],
            )?;
            let mut reads = cache.wrapper_reads.borrow_mut();
            assert_eq!(
                reads.select(tx, &[b"a"])?,
                vec![Some(b"temporary".to_vec())]
            );
            assert!(reads.entries.is_empty() && reads.previous.is_empty());
            Err(invalid("roll back test mapping"))
        });
        assert!(result.is_err());
        assert_eq!(
            cache.get_wrapper_hint(b"a").unwrap(),
            Some(b"first".to_vec())
        );
        assert_eq!(cache.wrapper_reads.borrow().queries, 3);
    }

    #[test]
    fn wrapper_reads_keep_recent_page_across_capacity_boundary() {
        let (_root, _profile, _device, _account, cache) = fixture();
        cache.put_wrapper_hint(b"hot", b"sealed").unwrap();
        for n in 0..WRAPPER_READ_LIMIT - 1 {
            cache.get_wrapper_hint(&n.to_le_bytes()).unwrap();
        }
        let keys = [b"hot".to_vec(), b"absent".to_vec()];
        let expected = vec![Some(b"sealed".to_vec()), None];
        assert_eq!(cache.get_wrapper_hint_page(&keys).unwrap(), expected);
        let reads = cache.wrapper_reads.borrow().queries;
        assert_eq!(cache.get_wrapper_hint_page(&keys).unwrap(), expected);
        assert_eq!(cache.wrapper_reads.borrow().queries, reads);
        cache.put_wrapper_hint(b"hot", b"updated").unwrap();
        cache.put_wrapper_hint(b"absent", b"present").unwrap();
        assert_eq!(
            cache.get_wrapper_hint_page(&keys).unwrap(),
            vec![Some(b"updated".to_vec()), Some(b"present".to_vec())]
        );
        assert_eq!(cache.wrapper_reads.borrow().queries, reads + 1);
    }

    #[test]
    fn wrapper_reads_keep_older_hits_and_misses_in_the_rotating_page() {
        let (_root, _profile, _device, _account, cache) = fixture();
        cache.put_wrapper_hint(b"hot", b"sealed").unwrap();
        let mut keys = vec![b"hot".to_vec(), b"absent".to_vec()];
        cache.get_wrapper_hint_page(&keys).unwrap();
        for n in keys.len()..WRAPPER_READ_LIMIT {
            cache.get_wrapper_hint(&n.to_le_bytes()).unwrap();
        }
        keys.extend([b"new".to_vec(), b"hot".to_vec(), b"new".to_vec()]);
        let sealed = Some(b"sealed".to_vec());
        let expected = vec![sealed.clone(), None, None, sealed, None];
        assert_eq!(cache.get_wrapper_hint_page(&keys).unwrap(), expected);
        let queries = cache.wrapper_reads.borrow().queries;
        assert_eq!(cache.get_wrapper_hint_page(&keys).unwrap(), expected);
        let reads = cache.wrapper_reads.borrow();
        assert_eq!(reads.queries, queries);
        assert!(reads.entries.len() + reads.previous.len() <= WRAPPER_READ_LIMIT);
    }

    #[test]
    fn mixed_wrapper_page_preserves_positions_and_cached_misses_in_one_query() {
        let (_root, _profile, _device, _account, cache) = fixture();
        cache.put_wrapper_hint(b"b", b"two").unwrap();
        cache.put_wrapper_hint(b"a", b"one").unwrap();
        cache.put_wrapper_hint(b"c", b"three").unwrap();
        assert_eq!(cache.get_wrapper_hint(b"a").unwrap(), Some(b"one".to_vec()));
        assert_eq!(cache.get_wrapper_hint(b"x").unwrap(), None);
        let keys = b"bcaxbz"
            .iter()
            .cycle()
            .take(WRAPPER_PAGE_IDS)
            .map(|&b| vec![b])
            .collect::<Vec<_>>();
        let expected = keys
            .iter()
            .map(|key| match key[0] {
                b'a' => Some(b"one".to_vec()),
                b'b' => Some(b"two".to_vec()),
                b'c' => Some(b"three".to_vec()),
                _ => None,
            })
            .collect::<Vec<_>>();
        for _ in 0..2 {
            assert_eq!(cache.get_wrapper_hint_page(&keys).unwrap(), expected);
        }
        assert_eq!(cache.wrapper_reads.borrow().queries, 3);
        assert!(cache.get_wrapper_hint_page(&[]).unwrap().is_empty());
        assert!(
            cache
                .get_wrapper_hint_page(&vec![vec![1]; WRAPPER_PAGE_IDS + 1])
                .is_err()
        );
    }

    #[test]
    fn full_wrapper_page_checks_every_key_before_reusing_or_publishing() {
        for width in [7, WRAPPER_PAGE_IDS - 1, WRAPPER_PAGE_IDS] {
            check_wrapper_page_keys(width);
        }
    }

    fn check_wrapper_page_keys(width: usize) {
        let root = tempfile::tempdir().unwrap();
        let c = Connection::open(root.path().join("wrappers.db")).unwrap();
        c.execute_batch(SCHEMA).unwrap();
        let keys = (0..width as u8).map(|n| vec![n]).collect::<Vec<_>>();
        for key in &keys {
            c.execute(
                "INSERT INTO opaque_wrapper_ids(key,value) VALUES(?1,?1)",
                [key],
            )
            .unwrap();
        }
        let mut page = keys.iter().map(Vec::as_slice).collect::<Vec<_>>();
        let mut reads = WrapperReads::default();
        c.execute(
            "UPDATE opaque_wrapper_ids SET value='bad' WHERE key=?1",
            [page.last().unwrap()],
        )
        .unwrap();
        assert!(reads.select(&c, &page).is_err());
        assert!(reads.entries.is_empty() && reads.previous.is_empty());
        c.execute("UPDATE opaque_wrapper_ids SET value=key", [])
            .unwrap();
        // Endpoints still line up. One unrelated neighbor is malformed and
        // another is gone. Neither is evidence about the requested keys.
        c.execute(
            "UPDATE opaque_wrapper_ids SET value='bad' WHERE key=?1",
            [page[3]],
        )
        .unwrap();
        c.execute("DELETE FROM opaque_wrapper_ids WHERE key=?1", [page[4]])
            .unwrap();
        page.swap(1, 2);
        page[3] = page[2];
        let mut expected = page
            .iter()
            .map(|key| Some(key.to_vec()))
            .collect::<Vec<_>>();
        expected[4] = None;
        for _ in 0..2 {
            assert_eq!(reads.select(&c, &page).unwrap(), expected);
        }
        assert_eq!(reads.queries, 2);
        assert!(reads.entries.contains_key(page[4]));
        page.reverse();
        expected.reverse();
        for i in [0, width - 1] {
            let mut missing = page.clone();
            missing[i] = b"missing";
            let mut result = expected.clone();
            result[i] = None;
            assert_eq!(
                WrapperReads::default().select(&c, &missing).unwrap(),
                result
            );
        }
        assert_eq!(WrapperReads::default().select(&c, &page).unwrap(), expected);
    }

    #[test]
    fn split_wrapper_pages_recheck_each_prediction_before_publication() {
        let root = tempfile::tempdir().unwrap();
        let c = Connection::open(root.path().join("wrappers.db")).unwrap();
        c.execute_batch(SCHEMA).unwrap();
        let keys = (0..2 * WRAPPER_PAGE_IDS as u8)
            .map(|n| [n])
            .collect::<Vec<_>>();
        for key in &keys {
            c.execute(
                "INSERT INTO opaque_wrapper_ids(key,value) VALUES(?1,?1)",
                [key.as_slice()],
            )
            .unwrap();
        }
        for width in [7, WRAPPER_PAGE_IDS - 1, WRAPPER_PAGE_IDS] {
            for alternating in [false, true] {
                let mut page = (0..width)
                    .map(|i| {
                        let slot = if alternating {
                            2 * i
                        } else if i < width / 2 {
                            i
                        } else {
                            i + 2
                        };
                        keys[slot].as_slice()
                    })
                    .collect::<Vec<_>>();
                // The endpoints and second slot suggest a layout, but the
                // middle includes a moved key, a duplicate and an absence.
                page.swap(2, width - 2);
                page[3] = page[1];
                page[4] = b"missing";
                let mut expected = page.iter().map(|k| Some(k.to_vec())).collect::<Vec<_>>();
                expected[4] = None;
                let mut reads = WrapperReads::default();
                c.execute(
                    "UPDATE opaque_wrapper_ids SET value='bad' WHERE key=?1",
                    [page[width - 2]],
                )
                .unwrap();
                assert!(reads.select(&c, &page).is_err());
                assert!(reads.entries.is_empty() && reads.previous.is_empty());
                c.execute("UPDATE opaque_wrapper_ids SET value=key", [])
                    .unwrap();
                for _ in 0..2 {
                    assert_eq!(reads.select(&c, &page).unwrap(), expected);
                }
                assert_eq!(reads.queries, 2);
            }
        }
    }

    #[test]
    fn dense_wrapper_page_avoids_scattered_index_leaves() {
        use rusqlite::StatementStatus;
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("wrappers.db");
        let mut c = Connection::open(&path).unwrap();
        c.execute_batch("PRAGMA page_size=4096").unwrap();
        c.execute_batch(SCHEMA).unwrap();
        // Adjacent rowids, well-separated 64-byte keys in the unique index.
        let keys = (0..4096u32)
            .map(|n| {
                let mut key = vec![0; 64];
                key[..4].copy_from_slice(&((n * 251) % 4096).to_be_bytes());
                key
            })
            .collect::<Vec<_>>();
        let tx = c.transaction().unwrap();
        {
            let mut put = tx
                .prepare("INSERT INTO opaque_wrapper_ids(key,value) VALUES(?1,?1)")
                .unwrap();
            for key in &keys {
                put.execute([key]).unwrap();
            }
        }
        tx.commit().unwrap();
        drop(c);
        let measure = |page: &[Vec<u8>], production: bool| {
            let c = Connection::open(&path).unwrap();
            c.execute_batch("PRAGMA mmap_size=0").unwrap();
            let plan = match (production, page.len()) {
                (false, _) => WrapperPage::Indexed,
                (true, WRAPPER_PAGE_IDS) => WrapperPage::Full,
                (true, _) => WrapperPage::ColdTail,
            };
            let sql = wrapper_page_sql(plan);
            let keys = page.iter().map(Vec::as_slice).collect::<Vec<_>>();
            let query = c.prepare_cached(sql).unwrap();
            let extra = if matches!(plan, WrapperPage::ColdTail) {
                2
            } else {
                0
            };
            assert_eq!(query.parameter_count(), WRAPPER_PAGE_IDS + extra);
            drop(query);
            let misses = crate::storage::database::cache_misses_for_test(&c, || {
                if production {
                    let mut reads = WrapperReads::default();
                    let values = reads.select(&c, &keys).unwrap();
                    assert!(values.iter().map(Option::as_ref).eq(page.iter().map(Some)));
                    assert_eq!(reads.queries, 1);
                } else {
                    let mut indexed = c.prepare_cached(sql).unwrap();
                    let mut padded = [None; WRAPPER_PAGE_IDS];
                    for (slot, key) in padded.iter_mut().zip(page) {
                        *slot = Some(key.as_slice());
                    }
                    let mut rows = indexed.query(rusqlite::params_from_iter(padded)).unwrap();
                    let mut count = 0;
                    while let Some(row) = rows.next().unwrap() {
                        let index = usize::from(row.get::<_, u8>(1).unwrap());
                        assert_eq!(WRAPPERS.checked_value(row).unwrap(), page[index]);
                        count += 1;
                    }
                    assert_eq!(count, page.len());
                }
            });
            let query = c.prepare_cached(sql).unwrap();
            eprintln!(
                "wrapper page width={} production={production} misses={misses} steps={}",
                page.len(),
                query.get_status(StatementStatus::VmStep)
            );
            assert!(query.get_status(StatementStatus::VmStep) > 0);
            assert_eq!(query.get_status(StatementStatus::FullscanStep), 0);
            assert_eq!(query.get_status(StatementStatus::Sort), 0);
            assert_eq!(query.get_status(StatementStatus::AutoIndex), 0);
            // A dense page should leave the last key's separate index
            // leaf cold. A point lookup after the page exposes that cost.
            let tail = crate::storage::database::cache_misses_for_test(&c, || {
                c.query_row(
                    "SELECT sequence FROM opaque_wrapper_ids WHERE key=?1",
                    [page.last().unwrap()],
                    |_| Ok(()),
                )
                .unwrap();
            });
            drop(query);
            if production {
                // Use a fresh read cache on the same connection to force
                // another bind without disturbing the cold pager measurement.
                let mut reads = WrapperReads::default();
                let mut rebound = keys;
                if matches!(plan, WrapperPage::ColdTail) {
                    // Change the endpoint and padding on the same cached statement.
                    let width = if page.len() == 7 {
                        WRAPPER_PAGE_IDS - 1
                    } else {
                        7
                    };
                    rebound.resize(width, rebound[0]);
                }
                let values = reads.select(&c, &rebound).unwrap();
                assert!(
                    values
                        .iter()
                        .map(Option::as_deref)
                        .eq(rebound.iter().copied().map(Some))
                );
                assert_eq!(reads.queries, 1);
                let query = c.prepare_cached(sql).unwrap();
                assert_eq!(query.get_status(StatementStatus::RePrepare), 0);
            }
            (misses, tail)
        };
        let sparse = keys
            .iter()
            .step_by(211)
            .take(WRAPPER_PAGE_IDS)
            .cloned()
            .collect::<Vec<_>>();
        let check_savings = |page: &[Vec<u8>], layout: &str| {
            let width = page.len();
            let (indexed, _) = measure(page, false);
            let (misses, _) = measure(page, true);
            eprintln!("{layout} width={width} indexed={indexed} misses={misses}");
            assert!(
                misses < indexed,
                "{layout} width={width}: {misses} vs {indexed}"
            );
            if width >= WRAPPER_PAGE_IDS - 1 {
                assert!(
                    misses * 2 <= indexed,
                    "{layout} width={width}: {misses} vs {indexed}"
                );
            }
        };
        // A short last page can still have adjacent rowids and scattered keys.
        for width in [7, WRAPPER_PAGE_IDS - 1, WRAPPER_PAGE_IDS] {
            let mut page = keys[128..128 + width].to_vec();
            let (indexed, warm_tail) = measure(&page, false);
            let (dense, cold_tail) = measure(&page, true);
            assert!(
                dense * 2 <= indexed && indexed > 0,
                "{width} keys: {dense} vs {indexed}"
            );
            assert_eq!(warm_tail, 0);
            assert!(cold_tail > 0, "dense page already read the tail index leaf");
            page.reverse();
            let (indexed, _) = measure(&page, false);
            let (reversed, _) = measure(&page, true);
            assert!(reversed <= indexed + 2, "{reversed} vs {indexed}");
            let (indexed, _) = measure(&sparse[..width], false);
            let (scattered, _) = measure(&sparse[..width], true);
            assert!(scattered <= indexed + 2, "{scattered} vs {indexed}");
            // Omit a cached interior ID or let another upload interrupt
            // this page. A gap of width - 1 mimics alternating endpoints.
            for (cut, gap) in [
                (1, 1),
                (width / 2, 1),
                (width - 1, 1),
                (width / 2, width - 1),
                (width / 2, WRAPPER_PAGE_IDS),
            ] {
                let mut split = keys[128..128 + width].to_vec();
                split[cut..].clone_from_slice(&keys[128 + cut + gap..128 + width + gap]);
                check_savings(&split, &format!("split cut={cut} gap={gap}"));
            }
            let alternating = keys
                .iter()
                .skip(128)
                .step_by(2)
                .take(width)
                .cloned()
                .collect::<Vec<_>>();
            check_savings(&alternating, "alternating");
        }
    }

    #[test]
    fn malformed_wrapper_page_never_caches_partial_results() {
        let c = Connection::open_in_memory().unwrap();
        c.execute_batch(SCHEMA).unwrap();
        c.execute_batch(
            "INSERT INTO opaque_wrapper_ids(key,value) VALUES(x'61',x'01'),(x'62','bad')",
        )
        .unwrap();
        let mut reads = WrapperReads::default();
        assert!(reads.select(&c, &[b"a", b"b"]).is_err());
        assert!(reads.entries.is_empty());
        c.execute(
            "UPDATE opaque_wrapper_ids SET value=x'02' WHERE key=x'62'",
            [],
        )
        .unwrap();
        assert_eq!(
            reads.select(&c, &[b"a", b"b"]).unwrap(),
            vec![Some(vec![1]), Some(vec![2])]
        );
    }

    #[test]
    fn quiet_checkpoint_and_wrapper_reads_do_not_sync_parent() {
        assert_quiet_io(|cache| {
            assert_eq!(
                cache.get_checkpoint(b"checkpoint").unwrap(),
                Some(b"sealed".to_vec())
            );
            assert_eq!(cache.get_checkpoint(b"absent").unwrap(), None);
            assert_eq!(
                cache.get_wrapper_hint(b"wrapper").unwrap(),
                Some(b"outer".to_vec())
            );
            assert_eq!(cache.get_wrapper_hint(b"absent").unwrap(), None);
        });
    }

    #[test]
    fn quiet_duplicate_checkpoint_and_wrapper_puts_do_not_sync_parent() {
        assert_quiet_io(|cache| {
            assert!(cache.put_checkpoint(b"checkpoint", b"sealed").unwrap());
            assert!(cache.put_wrapper_hint(b"wrapper", b"outer").unwrap());
        });
    }

    #[test]
    fn quiet_missing_checkpoint_remove_does_not_sync_parent() {
        assert_quiet_io(|cache| cache.remove_checkpoint(b"absent").unwrap());
    }

    #[test]
    fn quiet_empty_receive_hints_do_not_sync_parent() {
        assert_quiet_io(|cache| cache.remember(ConversationId::new([1; 32]), &[]));
    }

    #[test]
    fn quiet_duplicate_bounded_receive_hints_do_not_sync_parent() {
        assert_quiet_io(|cache| cache.remember(ConversationId::new([1; 32]), &retained_pairs()));
    }

    #[test]
    fn changed_cache_sql_writes_do_not_republish_barrier() {
        let (_root, profile, _device, _account, cache) = fixture();
        let changes = profile.database().read(|c| Ok(c.total_changes())).unwrap();
        let commits = profile.database().successful_write_commits();
        crate::storage::profile::publication::tests::PARENT_SYNCS.with(|value| value.set(0));
        assert!(cache.put_checkpoint(b"checkpoint", b"old").unwrap());
        assert!(cache.put_checkpoint(b"checkpoint", b"new").unwrap());
        assert!(cache.put_wrapper_hint(b"wrapper", b"outer").unwrap());
        cache.remove_checkpoint(b"checkpoint").unwrap();
        assert_eq!(cache.get_checkpoint(b"checkpoint").unwrap(), None);
        assert_eq!(
            cache.get_wrapper_hint(b"wrapper").unwrap(),
            Some(b"outer".to_vec())
        );
        assert!(profile.database().read(|c| Ok(c.total_changes())).unwrap() > changes);
        assert!(profile.database().successful_write_commits() > commits);
        assert_eq!(
            crate::storage::profile::publication::tests::PARENT_SYNCS.with(|value| value.get()),
            0,
            "changed SQL rows must not republish an already durable unchanged directory entry"
        );
    }

    #[test]
    fn same_size_replacements_touch_only_payloads_and_keep_usage_exact() {
        let (_root, profile, _device, _account, cache) = fixture();
        let db = profile.database();
        let key = publication_key(7);
        let changes = || db.read(|c| Ok(c.total_changes())).unwrap();
        let usage = || {
            db.read(|c| {
                Ok([
                    CHECKPOINTS.usage(c)?,
                    WRAPPERS.usage(c)?,
                    PUBLICATIONS.usage(c)?,
                ])
            })
            .unwrap()
        };
        let put = |value: &[u8]| {
            assert!(cache.put_checkpoint(b"receipt", value).unwrap());
            assert!(cache.put_wrapper_hint(b"wrapper", value).unwrap());
            assert!(cache.reserve_completed_publication(&key, value).unwrap());
        };
        put(b"old");
        let initial = usage();
        let before = changes();
        put(b"new");
        assert_eq!(changes() - before, 3);
        assert_eq!(usage(), initial);
        assert_eq!(
            cache.get_checkpoint(b"receipt").unwrap().as_deref(),
            Some(b"new".as_slice())
        );
        assert_eq!(
            cache.get_wrapper_hint(b"wrapper").unwrap().as_deref(),
            Some(b"new".as_slice())
        );
        assert_eq!(
            cache.get_checkpoint(&key).unwrap().as_deref(),
            Some(b"new".as_slice())
        );
        let before = changes();
        put(b"new");
        assert_eq!(changes(), before);
        put(b"longer");
        assert_eq!(
            usage(),
            initial.map(|(records, bytes)| (records, bytes + 3))
        );
        put(b"old");
        assert_eq!(usage(), initial);
    }

    #[test]
    fn failed_checkpoint_sql_write_preserves_previous_value_and_retries_after_reopen() {
        let (root, profile, device, account, cache) = fixture();
        cache.put_checkpoint(b"checkpoint", b"old").unwrap();
        profile.database().transaction(|c| {
            // Abort after the payload update, so the usage and payload must both roll back.
            c.execute_batch("CREATE TEMP TRIGGER fail_checkpoint_usage BEFORE UPDATE ON opaque_checkpoint_usage BEGIN SELECT RAISE(ABORT,'injected checkpoint SQL failure'); END;")?;
            Ok(())
        }).unwrap();
        let commits = profile.database().successful_write_commits();
        let usage = profile.database().read(|c| CHECKPOINTS.usage(c)).unwrap();
        assert!(cache.put_checkpoint(b"checkpoint", b"resized").is_err());
        assert_eq!(profile.database().successful_write_commits(), commits);
        assert_eq!(
            cache.get_checkpoint(b"checkpoint").unwrap(),
            Some(b"old".to_vec())
        );
        assert_eq!(
            profile.database().read(|c| CHECKPOINTS.usage(c)).unwrap(),
            usage
        );
        drop(cache);
        drop(profile);
        let profile = ProfileStorage::open_participant(
            ProfileStorageLease::acquire(root.path()).unwrap(),
            &device.public(),
            &account.public(),
            &root.path().join("events"),
            &root.path().join("sent"),
            "pw",
        )
        .unwrap();
        profile.complete_participant("pw", None).unwrap();
        assert_eq!(
            profile
                .database()
                .read(|c| Ok(c.pragma_query_value(None, "synchronous", |r| r.get::<_, i64>(0))?))
                .unwrap(),
            2
        );
        let cache = OpaqueReceiveCache::open(
            profile.clone(),
            &root.path().join("events"),
            "pw",
            &device.public(),
            &account.account_id(),
        );
        assert_eq!(
            cache.get_checkpoint(b"checkpoint").unwrap(),
            Some(b"old".to_vec())
        );
        assert_eq!(
            profile.database().read(|c| CHECKPOINTS.usage(c)).unwrap(),
            usage
        );
        let commits = profile.database().successful_write_commits();
        assert!(cache.put_checkpoint(b"checkpoint", b"resized").unwrap());
        assert!(profile.database().successful_write_commits() > commits);
        assert_eq!(
            cache.get_checkpoint(b"checkpoint").unwrap(),
            Some(b"resized".to_vec())
        );
    }

    #[test]
    fn changed_barrier_rejects_reads_and_noops_before_sql_or_directory_sync() {
        for replace in [false, true] {
            let (root, profile, _device, _account, cache) = fixture();
            cache.put_checkpoint(b"checkpoint", b"sealed").unwrap();
            cache.put_wrapper_hint(b"wrapper", b"outer").unwrap();
            let path = OpaqueReceiveCache::path(&root.path().join("events"));
            if replace {
                let foreign = root.path().join("foreign-stub");
                std::fs::write(&foreign, [3; 54]).unwrap();
                std::fs::rename(foreign, &path).unwrap();
            } else {
                std::fs::write(&path, [4; 54]).unwrap();
            }
            let changes = profile.database().read(|c| Ok(c.total_changes())).unwrap();
            crate::storage::profile::publication::tests::PARENT_SYNCS.with(|value| value.set(0));
            assert!(cache.get_checkpoint(b"checkpoint").is_err());
            assert!(cache.get_checkpoint(b"absent").is_err());
            assert!(cache.get_wrapper_hint(b"wrapper").is_err());
            assert!(cache.put_checkpoint(b"checkpoint", b"sealed").is_err());
            assert!(cache.put_wrapper_hint(b"wrapper", b"outer").is_err());
            assert!(cache.put_checkpoint(b"checkpoint", b"changed").is_err());
            assert!(cache.put_wrapper_hint(b"wrapper", b"changed").is_err());
            assert!(cache.remove_checkpoint(b"checkpoint").is_err());
            assert!(cache.remove_checkpoint(b"absent").is_err());
            assert_eq!(
                profile.database().read(|c| Ok(c.total_changes())).unwrap(),
                changes
            );
            assert_eq!(
                crate::storage::profile::publication::tests::PARENT_SYNCS.with(|value| value.get()),
                0
            );
        }
    }

    #[test]
    fn checkpoint_roundtrip_restart_and_remove() {
        let (root, profile, device, account, cache) = fixture();
        assert!(
            cache
                .put_checkpoint(b"exact-key", b"sealed-checkpoint")
                .unwrap()
        );
        assert_eq!(
            cache.get_checkpoint(b"exact-key").unwrap(),
            Some(b"sealed-checkpoint".to_vec())
        );
        assert_eq!(cache.get_checkpoint(b"other-key").unwrap(), None);
        let epoch = cache.session_epoch();
        drop(cache);
        let cache = OpaqueReceiveCache::open(
            profile,
            &root.path().join("events"),
            "pw",
            &device.public(),
            &account.account_id(),
        );
        assert_eq!(
            cache.get_checkpoint(b"exact-key").unwrap(),
            Some(b"sealed-checkpoint".to_vec())
        );
        assert_ne!(cache.session_epoch(), epoch);
        cache.remove_checkpoint(b"exact-key").unwrap();
        assert_eq!(cache.get_checkpoint(b"exact-key").unwrap(), None);
    }

    #[test]
    fn checkpoint_limits_fifo_and_noop_write() {
        let (_root, profile, _device, _account, cache) = fixture();
        assert!(cache.put_checkpoint(&[0; 257], b"x").is_err());
        assert!(cache.put_checkpoint(b"x", &[0; 16385]).is_err());
        for n in 0u64..512 {
            assert!(cache.put_checkpoint(&n.to_be_bytes(), b"v").unwrap());
        }
        let changes = profile.database().read(|c| Ok(c.total_changes())).unwrap();
        assert!(cache.put_checkpoint(&0u64.to_be_bytes(), b"v").unwrap());
        assert_eq!(
            cache.get_checkpoint(&0u64.to_be_bytes()).unwrap(),
            Some(b"v".to_vec())
        );
        assert_eq!(
            profile.database().read(|c| Ok(c.total_changes())).unwrap(),
            changes
        );
        assert!(cache.put_checkpoint(&512u64.to_be_bytes(), b"v").unwrap());
        assert_eq!(
            profile.database().read(|c| Ok(c.total_changes())).unwrap() - changes,
            2,
            "one FIFO eviction and insert leave usage unchanged"
        );
        assert_eq!(cache.get_checkpoint(&0u64.to_be_bytes()).unwrap(), None);
        assert_eq!(
            cache.get_checkpoint(&1u64.to_be_bytes()).unwrap(),
            Some(b"v".to_vec())
        );
    }

    fn publication_key(sequence: u64) -> Vec<u8> {
        let mut key = sequence.to_be_bytes().to_vec();
        key.extend_from_slice(HISTORY_PUBLICATION_KEY_SUFFIX);
        key
    }

    #[test]
    fn publication_checkpoint_pressure_preserves_receive_progress_with_fixed_capacity() {
        let (_root, profile, _device, _account, cache) = fixture();
        assert!(cache.put_checkpoint(b"receive", b"cursor").unwrap());
        for n in 0..520 {
            assert!(
                cache
                    .put_checkpoint(&publication_key(n), b"publication")
                    .unwrap()
            );
        }
        assert_eq!(
            cache.get_checkpoint(b"receive").unwrap(),
            Some(b"cursor".to_vec()),
            "rebuildable publication hints must not evict receive progress"
        );
        assert!(cache.get_checkpoint(&publication_key(0)).unwrap().is_none());
        assert!(
            cache
                .get_checkpoint(&publication_key(519))
                .unwrap()
                .is_some()
        );
        let (count, bytes) = profile.database().read(|c| {
            Ok(c.query_row("SELECT records,bytes FROM opaque_checkpoint_usage WHERE bucket='opaque_checkpoints'", [], |r| Ok((r.get::<_,i64>(0)?,r.get::<_,i64>(1)?)))?)
        }).unwrap();
        assert_eq!(count, 512);
        assert!(bytes <= 8 * 1024 * 1024);
        let changes = profile.database().read(|c| Ok(c.total_changes())).unwrap();
        assert!(cache.put_checkpoint(b"receive", b"cursor").unwrap());
        assert_eq!(
            profile.database().read(|c| Ok(c.total_changes())).unwrap(),
            changes
        );
    }

    #[test]
    fn completed_publication_prefers_free_reserve_space_and_preserves_fifo_at_capacity() {
        let (_root, profile, _device, _account, mut cache) = fixture();
        let primary = publication_key(0);
        let incoming = publication_key(1);
        for n in 0u64..511 {
            assert!(cache.put_checkpoint(&n.to_be_bytes(), b"receive").unwrap());
        }
        assert!(
            cache
                .put_completed_publication_primary(&primary, b"old")
                .unwrap()
        );
        let changes = || profile.database().read(|c| Ok(c.total_changes())).unwrap();
        let before = changes();
        assert!(
            !cache
                .put_completed_publication_primary(&incoming, b"new")
                .unwrap()
        );
        assert_eq!(changes(), before);
        assert!(
            cache
                .reserve_completed_publication(&incoming, b"new")
                .unwrap()
        );
        for n in 2..=128 {
            assert!(
                cache
                    .reserve_completed_publication(&publication_key(n), b"other")
                    .unwrap()
            );
        }
        // An exact replacement can fit even with both buckets at their row limit.
        let before = changes();
        assert!(
            !cache
                .put_completed_publication_primary(&incoming, b"new")
                .unwrap()
        );
        assert!(
            cache
                .reserve_completed_publication(&incoming, b"new")
                .unwrap()
        );
        assert_eq!(changes(), before);
        assert_eq!(
            cache.get_checkpoint(&primary).unwrap(),
            Some(b"old".to_vec())
        );
        // Both completed buckets are full. Interrupted work must leave
        // them untouched until a completion can replace a publication.
        let next = publication_key(129);
        assert!(
            cache
                .reserve_interrupted_publication(&next, b"partial", None)
                .unwrap()
        );
        assert_eq!(
            cache.get_checkpoint(&next).unwrap(),
            Some(b"partial".to_vec())
        );
        assert!(cache.get_checkpoint(&primary).unwrap().is_some());
        assert!(
            cache
                .put_completed_publication_primary(&next, b"third")
                .unwrap()
        );
        assert!(cache.get_checkpoint(&primary).unwrap().is_none());
        assert_eq!(
            cache.get_checkpoint(&next).unwrap(),
            Some(b"third".to_vec())
        );
        assert_eq!(
            profile.database().read(|c| PREFIXES.usage(c)).unwrap(),
            (0, 0)
        );
        assert_eq!(
            cache.get_checkpoint(&incoming).unwrap(),
            Some(b"new".to_vec())
        );
        cache.remove_checkpoint(&incoming).unwrap();
        cache.publication_reserve_ready = false;
        assert!(
            cache
                .put_completed_publication_primary(&primary, b"again")
                .unwrap()
        );
        assert!(cache.get_checkpoint(&next).unwrap().is_none());
        assert_eq!(
            cache.get_checkpoint(&0u64.to_be_bytes()).unwrap(),
            Some(b"receive".to_vec())
        );
        assert_eq!(
            profile.database().read(|c| CHECKPOINTS.usage(c)).unwrap().0,
            512
        );
    }

    #[test]
    fn publication_reserve_reopens_and_reclaims_only_its_own_fifo() {
        let (root, profile, device, account, cache) = fixture();
        assert!(
            !cache
                .reserve_completed_publication(b"receive", b"bad")
                .unwrap()
        );
        for n in 0u64..512 {
            assert!(cache.put_checkpoint(&n.to_be_bytes(), b"receive").unwrap());
        }
        for n in 0..=128 {
            let key = publication_key(n);
            assert!(!cache.put_checkpoint(&key, b"proof").unwrap());
            assert!(cache.reserve_completed_publication(&key, b"proof").unwrap());
        }
        assert!(cache.get_checkpoint(&publication_key(0)).unwrap().is_none());
        assert_eq!(
            profile
                .database()
                .read(|c| PUBLICATIONS.usage(c))
                .unwrap()
                .0,
            128
        );
        drop(cache);
        drop(profile);
        let profile = ProfileStorage::open_participant(
            ProfileStorageLease::acquire(root.path()).unwrap(),
            &device.public(),
            &account.public(),
            &root.path().join("events"),
            &root.path().join("sent"),
            "pw",
        )
        .unwrap();
        profile.complete_participant("pw", None).unwrap();
        let cache = OpaqueReceiveCache::open(
            profile.clone(),
            &root.path().join("events"),
            "pw",
            &device.public(),
            &account.account_id(),
        );
        let key = publication_key(128);
        assert_eq!(cache.get_checkpoint(&key).unwrap(), Some(b"proof".to_vec()));
        assert_eq!(
            cache.get_checkpoint(&0u64.to_be_bytes()).unwrap(),
            Some(b"receive".to_vec())
        );
        assert_eq!(
            profile.database().read(|c| CHECKPOINTS.usage(c)).unwrap().0,
            512
        );
        cache.remove_checkpoint(&0u64.to_be_bytes()).unwrap();
        assert!(cache.put_checkpoint(&key, b"replacement").unwrap());
        assert!(
            profile
                .database()
                .read(|c| PUBLICATIONS.get_on(c, &key))
                .unwrap()
                .is_none()
        );
        assert_eq!(
            cache.get_checkpoint(&key).unwrap(),
            Some(b"replacement".to_vec())
        );
        cache.remove_checkpoint(&key).unwrap();
        assert!(cache.get_checkpoint(&key).unwrap().is_none());
    }

    #[test]
    fn interrupted_publications_evict_only_prefixes_and_promote_atomically() {
        let (_root, profile, _device, _account, mut cache) = fixture();
        let db = profile.database();
        let receipt = publication_key(1000);
        assert!(
            cache
                .reserve_completed_publication(&receipt, b"done")
                .unwrap()
        );
        assert!(
            !cache
                .reserve_interrupted_publication(b"receive", b"bad", None)
                .unwrap()
        );
        for n in 0..=64 {
            assert!(
                cache
                    .reserve_interrupted_publication(&publication_key(n), b"prefix", None)
                    .unwrap()
            );
        }
        assert_eq!(db.read(|c| PREFIXES.usage(c)).unwrap().0, 64);
        assert_eq!(cache.get_checkpoint(&publication_key(0)).unwrap(), None);
        assert_eq!(
            cache.get_checkpoint(&receipt).unwrap(),
            Some(b"done".to_vec())
        );
        let key = publication_key(1);
        assert_eq!(
            cache.get_checkpoint(&key).unwrap(),
            Some(b"prefix".to_vec())
        );
        let warmed = || {
            db.read(|c| {
            let mut s = c.prepare_cached("SELECT records FROM opaque_checkpoint_usage WHERE bucket='opaque_publication_prefixes'")?;
            let _: i64 = s.query_row([], |r| r.get(0))?;
            Ok(s.reset_status(rusqlite::StatementStatus::RePrepare))
        }).unwrap()
        };
        warmed();
        let commits = db.successful_write_commits();
        assert!(
            cache
                .reserve_interrupted_publication(&key, b"prefix", None)
                .unwrap()
        );
        assert_eq!(db.successful_write_commits(), commits);
        assert_eq!(warmed(), 0);
        db.transaction(|c| {
            c.execute_batch("CREATE TEMP TRIGGER fail_promotion BEFORE DELETE ON opaque_publication_prefixes BEGIN SELECT RAISE(ABORT,'injected'); END;")?;
            Ok(())
        }).unwrap();
        assert!(
            cache
                .reserve_completed_publication(&key, b"finished")
                .is_err()
        );
        assert_eq!(
            cache.get_checkpoint(&key).unwrap(),
            Some(b"prefix".to_vec())
        );
        assert_eq!(db.read(|c| PUBLICATIONS.usage(c)).unwrap().0, 1);
        db.transaction(|c| {
            c.execute_batch("DROP TRIGGER fail_promotion")?;
            Ok(())
        })
        .unwrap();
        assert!(
            cache
                .reserve_completed_publication(&key, b"finished")
                .unwrap()
        );
        assert_eq!(db.read(|c| PREFIXES.usage(c)).unwrap().0, 63);
        cache.remove_checkpoint(&key).unwrap();
        assert_eq!(cache.get_checkpoint(&key).unwrap(), None);
        cache.publication_prefixes_ready = false;
        assert!(
            !cache
                .reserve_interrupted_publication(&key, b"disabled", None)
                .unwrap()
        );
        assert_eq!(
            cache.get_checkpoint(&receipt).unwrap(),
            Some(b"done".to_vec())
        );
    }

    #[test]
    fn legacy_prefix_moves_only_if_the_validated_bytes_still_match() {
        let (_root, profile, _device, _account, cache) = fixture();
        let key = publication_key(3);
        assert!(
            cache
                .reserve_completed_publication(&key, b"legacy")
                .unwrap()
        );
        let (legacy, from_reserve) = cache.checkpoint_with_origin(&key).unwrap();
        assert!(from_reserve);
        assert!(
            !cache
                .reserve_interrupted_publication(&key, b"next", Some(b"different"))
                .unwrap()
        );
        assert_eq!(cache.get_checkpoint(&key).unwrap(), legacy);
        assert!(
            cache
                .reserve_interrupted_publication(&key, b"next", legacy.as_deref())
                .unwrap()
        );
        assert_eq!(
            profile.database().read(|c| PUBLICATIONS.usage(c)).unwrap(),
            (0, 0)
        );
        assert_eq!(
            cache.checkpoint_with_origin(&key).unwrap(),
            (Some(b"next".to_vec()), false)
        );
        cache.remove_checkpoint(&key).unwrap();
        assert_eq!(
            profile.database().read(|c| PREFIXES.usage(c)).unwrap(),
            (0, 0)
        );
    }

    #[test]
    fn publication_lookup_uses_one_guard_for_both_buckets() {
        use crate::storage::database::observations::READ_GUARDS;
        let (_root, _profile, _device, _account, cache) = fixture();
        let key = publication_key(4);
        let read = || {
            let before = READ_GUARDS.get();
            let result = cache.get_checkpoint(&key).unwrap();
            assert_eq!(READ_GUARDS.get() - before, 1);
            result
        };
        assert_eq!(read(), None);
        assert!(
            cache
                .reserve_interrupted_publication(&key, b"partial", None)
                .unwrap()
        );
        assert_eq!(read(), Some(b"partial".to_vec()));
        assert!(cache.reserve_completed_publication(&key, b"proof").unwrap());
        assert_eq!(read(), Some(b"proof".to_vec()));
        assert!(cache.put_checkpoint(&key, b"primary").unwrap());
        assert_eq!(read(), Some(b"primary".to_vec()));
    }

    #[test]
    fn mailbox_checkpoint_shares_only_the_exact_database_and_preserves_errors() {
        use crate::storage::database::observations::READ_GUARDS;
        let (_root, profile, _, _, cache) = fixture();
        let (_other, _foreign, _, _, other) = fixture();
        let log = std::sync::Mutex::new(PersistentEventLog::open_profile(profile, "pw").unwrap());
        let expected = log
            .lock()
            .unwrap()
            .repository()
            .unwrap()
            .mailbox_revisions()
            .unwrap();
        let key = publication_key(6);
        assert!(
            cache
                .reserve_completed_publication(&key, b"reserve")
                .unwrap()
        );
        assert!(other.put_checkpoint(&key, b"foreign").unwrap());
        for (owner, guards, bytes, reserve) in [
            (&cache, 1, b"reserve".as_slice(), true),
            (&other, 2, b"foreign".as_slice(), false),
        ] {
            let before = READ_GUARDS.get();
            let (revisions, record) = owner.mailbox_checkpoint(&log, &key).unwrap();
            assert_eq!(READ_GUARDS.get() - before, guards);
            assert_eq!(revisions, expected);
            assert_eq!(record.unwrap(), (Some(bytes.to_vec()), reserve));
        }
        let (revisions, record) = cache.mailbox_checkpoint(&log, &[]).unwrap();
        assert_eq!(revisions, expected);
        assert!(record.is_err());
    }

    #[test]
    fn malformed_primary_never_exposes_a_reserve_proof() {
        let (_root, profile, _device, _account, cache) = fixture();
        let key = publication_key(5);
        assert!(cache.reserve_completed_publication(&key, b"old").unwrap());
        profile
            .database()
            .transaction(|c| {
                c.execute(
                    "INSERT INTO opaque_checkpoints(key,value) VALUES(?1,'invalid')",
                    [key.as_slice()],
                )?;
                Ok(())
            })
            .unwrap();
        assert!(cache.get_checkpoint(&key).is_err());
        let log = std::sync::Mutex::new(PersistentEventLog::open_profile(profile, "pw").unwrap());
        assert!(cache.mailbox_checkpoint(&log, &key).unwrap().1.is_err());
    }

    #[test]
    fn publication_reserve_move_rolls_back_on_accounting_failure() {
        let (_root, profile, _device, _account, cache) = fixture();
        let key = publication_key(1);
        assert!(cache.reserve_completed_publication(&key, b"old").unwrap());
        profile.database().transaction(|c| {
            c.execute_batch("CREATE TEMP TRIGGER fail_move BEFORE UPDATE ON opaque_checkpoint_usage WHEN OLD.bucket='opaque_publication_reserve' BEGIN SELECT RAISE(ABORT,'injected'); END;")?;
            Ok(())
        }).unwrap();
        assert!(cache.put_checkpoint(&key, b"new").is_err());
        assert!(
            profile
                .database()
                .read(|c| CHECKPOINTS.get_on(c, &key))
                .unwrap()
                .is_none()
        );
        assert_eq!(cache.get_checkpoint(&key).unwrap(), Some(b"old".to_vec()));
        assert_eq!(
            profile.database().read(|c| PUBLICATIONS.usage(c)).unwrap(),
            (1, key.len() as i64 + 3)
        );
    }

    #[test]
    fn publication_refusal_scans_once_until_capacity_changes() {
        let (_root, profile, _device, _account, cache) = fixture();
        for n in 0u64..512 {
            assert!(cache.put_checkpoint(&n.to_be_bytes(), b"receive").unwrap());
        }
        let scans = || {
            profile
                .database()
                .read(|c| {
                    Ok(c.prepare_cached(PROTECTED_USAGE_SQL)?
                        .reset_status(rusqlite::StatementStatus::FullscanStep))
                })
                .unwrap()
        };
        assert!(!cache.put_checkpoint(&publication_key(0), b"first").unwrap());
        assert!(scans() > 0);
        for n in 1..16 {
            assert!(!cache.put_checkpoint(&publication_key(n), b"later").unwrap());
        }
        assert_eq!(scans(), 0);
        // Free a slot and fill it with a publication. Count pressure returns
        // but that slot is now reclaimable, unlike the original 512 rows.
        cache.remove_checkpoint(&0u64.to_be_bytes()).unwrap();
        assert!(cache.put_checkpoint(&publication_key(16), b"new").unwrap());
        assert!(cache.put_checkpoint(&publication_key(17), b"next").unwrap());
        assert!(
            cache
                .get_checkpoint(&publication_key(16))
                .unwrap()
                .is_none()
        );
        assert_eq!(
            cache.get_checkpoint(&1u64.to_be_bytes()).unwrap(),
            Some(b"receive".to_vec())
        );
        assert_eq!(
            cache.get_checkpoint(&publication_key(17)).unwrap(),
            Some(b"next".to_vec())
        );
    }

    #[test]
    fn publication_checkpoint_refusal_preserves_rows_and_usage_under_byte_pressure() {
        let (_root, profile, _device, _account, cache) = fixture();
        let value = vec![7; 16384];
        for n in 0u64..511 {
            assert!(cache.put_checkpoint(&n.to_be_bytes(), &value).unwrap());
        }
        assert!(cache.put_checkpoint(&publication_key(1), b"small").unwrap());
        let before=profile.database().read(|c| {
            Ok((c.total_changes(),c.query_row("SELECT records,bytes FROM opaque_checkpoint_usage WHERE bucket='opaque_checkpoints'", [], |r| Ok((r.get::<_,i64>(0)?,r.get::<_,i64>(1)?)))?))
        }).unwrap();
        let warmed_read = || {
            profile.database().read(|c| {
                let mut statement = c.prepare_cached("SELECT records FROM opaque_checkpoint_usage WHERE bucket='opaque_checkpoints'")?;
                let records: i64 = statement.query_row([], |r| r.get(0))?;
                Ok((records, statement.reset_status(rusqlite::StatementStatus::RePrepare)))
            }).unwrap()
        };
        assert_eq!(warmed_read().0, 512);
        assert!(
            !cache.put_checkpoint(&publication_key(2), &value).unwrap(),
            "publication must decline when its own victims cannot release enough bytes"
        );
        assert_eq!(
            warmed_read().1,
            0,
            "a refused optional hint must not invalidate unrelated prepared reads"
        );
        assert!(!cache.put_checkpoint(&publication_key(1), &value).unwrap());
        assert_eq!(
            warmed_read().1,
            0,
            "refused growth must also preserve prepared reads"
        );
        let after=profile.database().read(|c| {
            Ok((c.total_changes(),c.query_row("SELECT records,bytes FROM opaque_checkpoint_usage WHERE bucket='opaque_checkpoints'", [], |r| Ok((r.get::<_,i64>(0)?,r.get::<_,i64>(1)?)))?))
        }).unwrap();
        assert_eq!(
            after, before,
            "refusal must not partially evict or change accounting"
        );
        assert_eq!(
            cache.get_checkpoint(&publication_key(1)).unwrap(),
            Some(b"small".to_vec())
        );
        assert!(cache.get_checkpoint(&publication_key(2)).unwrap().is_none());
        assert_eq!(
            cache.get_checkpoint(&0u64.to_be_bytes()).unwrap(),
            Some(value.clone())
        );
        cache.remove_checkpoint(&0u64.to_be_bytes()).unwrap();
        assert!(cache.put_checkpoint(&publication_key(2), &value).unwrap());
        assert_eq!(
            cache.get_checkpoint(&publication_key(2)).unwrap(),
            Some(value)
        );
    }

    #[test]
    fn checkpoint_byte_eviction_and_wrapper_budget_are_independent() {
        let (_root, _profile, _device, _account, cache) = fixture();
        let value = vec![7; 16384];
        for n in 0u64..512 {
            assert!(cache.put_checkpoint(&n.to_be_bytes(), &value).unwrap());
        }
        assert_eq!(
            cache.get_checkpoint(&0u64.to_be_bytes()).unwrap(),
            None,
            "key bytes count against the 8 MiB budget"
        );
        assert!(
            cache
                .put_wrapper_hint(b"mailbox-inner", b"sealed-outer-id")
                .unwrap()
        );
        assert_eq!(
            cache.get_wrapper_hint(b"mailbox-inner").unwrap(),
            Some(b"sealed-outer-id".to_vec())
        );
        assert_eq!(cache.get_checkpoint(b"mailbox-inner").unwrap(), None);
    }

    #[test]
    fn foreign_and_changed_source_are_unavailable() {
        let (root, profile, device, _, cache) = fixture();
        assert!(cache.put_checkpoint(b"key", b"sealed").unwrap());
        let foreign = OpaqueReceiveCache::open(
            profile,
            &root.path().join("events"),
            "pw",
            &device.public(),
            "foreign",
        );
        assert!(foreign.get_checkpoint(b"key").is_err());
        std::fs::write(
            OpaqueReceiveCache::path(&root.path().join("events")),
            b"changed",
        )
        .unwrap();
        assert!(cache.get_checkpoint(b"key").is_err());
        assert!(cache.put_checkpoint(b"key", b"new").is_err());
    }
    #[test]
    fn incompatible_checkpoint_extension_preserves_login_and_old_hints() {
        let (root, profile, device, account, cache) = fixture();
        assert!(cache.put_checkpoint(b"key", b"sealed").unwrap());
        profile.database().transaction(|c| {
            c.execute_batch("DROP TABLE opaque_checkpoints; CREATE TABLE opaque_checkpoints(unrelated INTEGER)")?;
            Ok(())
        }).unwrap();
        drop(cache);
        let cache = OpaqueReceiveCache::open(
            profile,
            &root.path().join("events"),
            "pw",
            &device.public(),
            &account.account_id(),
        );
        assert!(
            cache.source.is_some(),
            "optional extension cannot disable the older receive owner"
        );
        assert!(cache.get_checkpoint(b"key").is_err());
    }

    #[test]
    fn retained_prefix_stops_mapping_reads_at_first_missing_event() {
        use crate::storage::database::observations::READ_GUARDS;
        use rusqlite::StatementStatus;

        let (_root, profile, _device, _account, mut cache) = fixture();
        let log = PersistentEventLog::open_profile(profile.clone(), "pw").unwrap();
        let mailbox = ConversationId::new([1; 32]);
        let pairs: [_; 16] = std::array::from_fn(|i| {
            (
                EventId::new([i as u8; 32]),
                EventId::new([32 + i as u8; 32]),
            )
        });
        cache.remember(mailbox, &pairs);
        let ids = pairs.map(|(outer, _)| outer);
        let take_runs = || {
            profile
                .database()
                .read(|c| {
                    Ok(c.prepare_cached(RETAINED_INNER_SQL)?
                        .reset_status(StatementStatus::Run))
                })
                .unwrap()
        };
        let stored: i64 = profile
            .database()
            .read(|c| {
                Ok(c.query_row(
                    "SELECT count(*) FROM opaque_retained_hints WHERE mailbox=?1",
                    [mailbox.as_bytes().as_slice()],
                    |row| row.get(0),
                )?)
            })
            .unwrap();
        assert_eq!(stored, 16);
        take_runs();
        let before = READ_GUARDS.get();
        let mut scope = None;
        // A compacted Profile can retain its mapping. Each semantic hit
        // consumes just that entry, leaving the suffix for the next turn.
        for start in 0..ids.len() - 1 {
            assert_eq!(
                cache
                    .retained_seen_prefix(mailbox, &ids[start..], &log, &mut scope, None)
                    .unwrap(),
                0
            );
        }
        let guards = READ_GUARDS.get() - before;
        assert_eq!(
            take_runs(),
            15,
            "eager suffix scans would execute 135 mapping reads"
        );
        assert_eq!(guards, 15, "share one profile guard per prefix");
    }

    #[test]
    fn retained_prefix_checks_each_consumed_event_and_its_repository() {
        use crate::eventlog::{Event, EventKind};

        let (_root, profile, device, _account, mut cache) = fixture();
        let mut log = PersistentEventLog::open_profile(profile, "pw").unwrap();
        let mailbox = ConversationId::new([1; 32]);
        let first = Event::new(
            &device,
            mailbox,
            1,
            vec![],
            1,
            0,
            EventKind::Message,
            vec![7],
        );
        let second = Event::new(
            &device,
            mailbox,
            2,
            vec![first.id],
            2,
            0,
            EventKind::Message,
            vec![8],
        );
        let [a, b, stale, unmapped] = [2, 3, 4, 5].map(|n| EventId::new([n; 32]));
        cache.remember(
            mailbox,
            &[
                (a, first.id),
                (b, second.id),
                (stale, EventId::new([9; 32])),
            ],
        );
        log.append_durable(first.clone()).unwrap();
        let fail = second.id;
        log.append_durable(second).unwrap();
        let prefix = |log: &PersistentEventLog, ids: &[EventId]| {
            cache.retained_seen_prefix(mailbox, ids, log, &mut None, None)
        };
        log.fail_read_for(Some(fail));
        // Stop before even reading a mapped dependency. The repair owner
        // needs the ordinary admission path and its declaration checks.
        assert_eq!(
            cache
                .retained_seen_prefix(
                    mailbox,
                    &[a, b],
                    &log,
                    &mut None,
                    Some(&HashSet::from([fail]))
                )
                .unwrap(),
            1
        );
        assert_eq!(prefix(&log, &[a, stale, b]).unwrap(), 1);
        assert_eq!(prefix(&log, &[a, unmapped, b]).unwrap(), 1);
        assert!(matches!(prefix(&log, &[a, b]), Err(LogError::Io(_))));
        log.fail_read_for(None);
        assert_eq!(prefix(&log, &[a, b, stale]).unwrap(), 2);
        assert_eq!(prefix(&log, &[a, b]).unwrap(), 2);

        // Same mappings, different owner. Only the supplied log proves retention.
        let (_other_root, other, ..) = fixture();
        let mut other_log = PersistentEventLog::open_profile(other, "pw").unwrap();
        assert_eq!(prefix(&other_log, &[a, b]).unwrap(), 0);
        other_log.append_durable(first).unwrap();
        assert_eq!(prefix(&other_log, &[a, b]).unwrap(), 1);
    }

    #[test]
    fn selected_hints_match_legacy_seen_without_enumerating_other_mailboxes() {
        let (_root, profile, device, _account, mut cache) = fixture();
        let mut log = PersistentEventLog::open_profile(profile, "pw").unwrap();
        let mailbox = ConversationId::new([1; 32]);
        let event = crate::eventlog::Event::new(
            &device,
            mailbox,
            1,
            vec![],
            1,
            0,
            crate::eventlog::EventKind::Message,
            vec![7],
        );
        let inner = event.id;
        let first = EventId::new([2; 32]);
        let control = EventId::new([3; 32]);
        let missing = EventId::new([4; 32]);
        log.append_durable(event).unwrap();
        cache.remember(mailbox, &[(first, inner), (missing, EventId::new([5; 32]))]);
        cache.remember_session(mailbox, &[control]);
        assert_eq!(
            cache
                .session_seen_selected(mailbox, &[first, control], &log)
                .unwrap(),
            HashSet::from([control])
        );
        let selected = [first, control, missing];
        assert_eq!(
            cache
                .retained_seen_selected(mailbox, &selected, &log)
                .unwrap(),
            HashSet::from([first])
        );

        assert_eq!(
            cache.seen_selected(mailbox, &selected, &log).unwrap(),
            cache.seen(mailbox, &log).unwrap()
        );
        assert!(cache.seen_selected(mailbox, &[first; 1501], &log).is_err());
        log.drop_conversation(&mailbox).unwrap();
        assert_eq!(
            cache.seen_selected(mailbox, &selected, &log).unwrap(),
            HashSet::from([control])
        );
    }
}
