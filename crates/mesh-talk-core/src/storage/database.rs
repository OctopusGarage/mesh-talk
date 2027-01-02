//! SQLCipher connection owner for profile-local indexed stores.
//! Domain tables and bounded query rules belong to their individual stores.
use crate::eventlog::LogError;
use rusqlite::{Connection, OpenFlags, Transaction};
use std::{
    fs::OpenOptions,
    path::{Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};
use zeroize::Zeroizing;

mod observation;
pub(crate) use observation::ReadinessReason;
#[cfg(test)]
pub(crate) use observation::with_work_observation_for_test;
mod query_scratch;
mod selection_work;
mod work_clock;
pub(crate) use work_clock::WorkStamp;
mod page_observation;
pub(crate) use page_observation::snapshot as observe_page_writes;

#[cfg(test)]
pub(crate) fn cache_misses_for_test(c: &Connection, work: impl FnOnce()) -> u64 {
    let sample = page_observation::CacheSample::read(c).unwrap();
    work();
    sample.delta(c).unwrap().1
}

// Part of the on-disk key format; prevents SQLCipher raw-key syntax bypass.
const PASSPHRASE_DOMAIN: &str = "mesh-talk:profile-indexed-database:v1:";
const APPLICATION_ID: i64 = 0x4d544442;
const SCHEMA_VERSION: i64 = 1;
// This is a per-connection page-cache budget, not a bound on process memory.
const PAGE_CACHE_KIB: i64 = 4096;
// Fixed VM bound separate from the page cache. Inventory, session authority,
// maintenance and network selectors share this connection; 16 entries thrash
// across a warmed exchange even when no retained data changes.
const PREPARED_STATEMENTS: usize = 64;
const WAL_CHECKPOINT_PAGES: i64 = 256;
const JOURNAL_BYTES: i64 = 4 * 1024 * 1024;
#[cfg(any(test, feature = "fast-test-kdf"))]
const KDF_ITERATIONS: i64 = 1;
#[cfg(not(any(test, feature = "fast-test-kdf")))]
const KDF_ITERATIONS: i64 = 600_000;

#[derive(Debug)]
struct DatabaseStateError(&'static str);
impl std::fmt::Display for DatabaseStateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}
impl std::error::Error for DatabaseStateError {}
fn invalid(message: &'static str) -> LogError {
    LogError::Database(Box::new(DatabaseStateError(message)))
}

#[derive(Debug)]
struct DatabaseContext {
    operation: &'static str,
    source: LogError,
}
impl std::fmt::Display for DatabaseContext {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.operation, self.source)
    }
}
impl std::error::Error for DatabaseContext {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.source)
    }
}
fn context(operation: &'static str, source: rusqlite::Error) -> LogError {
    LogError::Database(Box::new(DatabaseContext {
        operation,
        source: source.into(),
    }))
}

/// Both causes are retained when transaction recovery itself fails. The
/// enclosing Database error and owner's fault flag remain authoritative even
/// when the original operation returned an ordinary admission outcome.
#[derive(Debug)]
struct RollbackFailure {
    operation: LogError,
    rollback: LogError,
}
impl std::fmt::Display for RollbackFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "database rollback failed after {}: {}",
            self.operation, self.rollback
        )
    }
}
impl std::error::Error for RollbackFailure {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.operation)
    }
}

/// Freelist-page work cap, not a CPU, IO, lock-time or filesystem-byte cap.
#[derive(Debug, Clone, Copy)]
pub(crate) struct PhysicalReclaimBudget(u32);
impl PhysicalReclaimBudget {
    pub(crate) fn new(pages: u32) -> Result<Self, LogError> {
        if !(1..=64).contains(&pages) {
            return Err(invalid("physical reclamation budget must be 1..=64 pages"));
        }
        Ok(Self(pages))
    }
}
impl Default for PhysicalReclaimBudget {
    fn default() -> Self {
        Self::new(64).expect("fixed positive physical reclamation budget")
    }
}

/// Scalar SQL page observations. Neither the logical domain charge nor actual
/// main/WAL filesystem usage: WAL readers may delay main-file truncation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PhysicalStats {
    pub page_size: u64,
    pub page_count: u64,
    pub freelist_count: u64,
}
impl PhysicalStats {
    pub(crate) fn read_on(c: &Connection) -> Result<Self, LogError> {
        require_incremental_vacuum(c)?;
        let scalar = |name| -> Result<u64, LogError> {
            let value: i64 = c.pragma_query_value(None, name, |r| r.get(0))?;
            u64::try_from(value).map_err(|_| invalid("negative physical page observation"))
        };
        // SQLCipher's page_size handler returns cipher_page_size as TEXT,
        // unlike SQLite's integer page_count/freelist_count pragmas.
        let page_size: String = c.pragma_query_value(None, "page_size", |r| r.get(0))?;
        let stats = Self {
            page_size: page_size
                .parse::<u64>()
                .map_err(|_| invalid("invalid physical page size"))?,
            page_count: scalar("page_count")?,
            freelist_count: scalar("freelist_count")?,
        };
        if stats.page_size == 0 || stats.freelist_count > stats.page_count {
            return Err(invalid("invalid physical page observations"));
        }
        stats
            .page_size
            .checked_mul(stats.page_count)
            .ok_or_else(|| invalid("physical page estimate overflow"))?;
        Ok(stats)
    }
}
#[derive(Debug, Clone, Copy)]
pub(crate) struct PhysicalReclaimProgress {
    pub before: PhysicalStats,
    pub after: PhysicalStats,
    /// Successful engine iterations consumed through SQLITE_DONE. Returned only
    /// after the owning transaction commits; late errors cannot claim progress.
    pub yielded_steps: u32,
}
fn require_incremental_vacuum(c: &Connection) -> Result<(), LogError> {
    let mode: i64 = c.pragma_query_value(None, "auto_vacuum", |r| r.get(0))?;
    if mode != 2 {
        return Err(invalid(
            "encrypted database requires incremental auto_vacuum mode (2)",
        ));
    }
    Ok(())
}

/// PASSIVE may transfer a historical WAL backlog: this has no page-work cap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PassiveCheckpointProgress {
    NoWal,
    Frames { log: u64, checkpointed: u64 },
}
impl PassiveCheckpointProgress {
    pub(crate) fn complete(self) -> bool {
        match self {
            Self::NoWal => true,
            Self::Frames { log, checkpointed } => log == checkpointed,
        }
    }
}

/// Runtime evidence for the profile's one leased writer connection. A MAIN
/// no-op transaction can advance its file version without writing any page.
/// This is not a multi-writer change detector or persistent revision.
#[derive(Clone, Copy, Default)]
pub(crate) struct MainWriteStamp {
    version: u32,
    writes: i32,
}
impl MainWriteStamp {
    pub(crate) fn unchanged_since(&self, current: &Self) -> bool {
        self.version == current.version || self.writes == current.writes
    }
}

#[derive(Clone)]
pub(crate) struct MaintenanceWake(tokio::sync::watch::Sender<u64>);
impl MaintenanceWake {
    pub(crate) fn notify(&self) {
        self.0
            .send_modify(|revision| *revision = revision.wrapping_add(1));
    }
}

/// Short-lived evidence from the single leased MAIN connection. The source
/// epoch also invalidates ordinary writes that leave the file version unchanged.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct CommittedSource {
    epoch: u64,
    main_version: u32,
}

pub(crate) struct EncryptedDatabase {
    connection: Mutex<work_clock::OwnedConnection>,
    path: PathBuf,
    faulted: AtomicBool,
    source_epoch: AtomicU64,
    session_progress_epoch: AtomicU64,
    source_changes: tokio::sync::watch::Sender<u64>,
    maintenance_changes: tokio::sync::watch::Sender<u64>,
    write_observer: Option<Mutex<observation::Observer>>,
    #[cfg(test)]
    successful_write_commits: std::sync::atomic::AtomicUsize,
}
impl EncryptedDatabase {
    pub(crate) fn storage_path(&self) -> &Path {
        &self.path
    }
    /// An ambiguous commit or fatal driver failure requires a fresh owner.
    pub(crate) fn requires_reopen(&self) -> bool {
        self.faulted.load(Ordering::Acquire) || self.connection.is_poisoned()
    }
    pub(crate) fn open(path: &Path, password: &str, binding: &[u8]) -> Result<Self, LogError> {
        if password.is_empty() {
            return Err(invalid("database password must not be empty"));
        }
        if binding.is_empty() {
            return Err(invalid("database owner binding must not be empty"));
        }
        // SQLite NOFOLLOW also rejects symlinked ancestors (e.g. macOS /var).
        // Resolve the parent only; never resolve or follow the database leaf.
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let leaf = path
            .file_name()
            .ok_or_else(|| invalid("database path must name a regular file"))?;
        let path = std::fs::canonicalize(parent)?.join(leaf);
        let created = prepare_private_regular_file(&path)?;
        let flags = OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_NO_MUTEX
            | OpenFlags::SQLITE_OPEN_NOFOLLOW;
        let mut connection = Connection::open_with_flags(&path, flags)
            .map_err(|e| context("open encrypted connection", e))?;
        #[cfg(test)]
        observations::CONNECTION_OPENS.with(|count| count.set(count.get() + 1));
        let passphrase = Zeroizing::new(format!("{PASSPHRASE_DOMAIN}{password}"));
        assign_key(&mut connection, passphrase.as_bytes())?;
        drop(passphrase);
        // Do not touch the schema before configuring the key and its KDF.
        let cipher: String = connection
            .query_row("PRAGMA cipher_version", [], |r| r.get(0))
            .map_err(|e| context("verify cipher availability", e))?;
        if cipher.is_empty() {
            return Err(invalid("SQLCipher is unavailable"));
        }

        connection
            .execute_batch("PRAGMA cipher_compatibility = 4")
            .map_err(|e| context("configure cipher compatibility", e))?;
        connection
            .execute_batch(&format!("PRAGMA kdf_iter = {KDF_ITERATIONS}"))
            .map_err(|e| context("configure key derivation", e))?;
        connection.pragma_update(None, "foreign_keys", "ON")?;
        let foreign_keys: i64 =
            connection.pragma_query_value(None, "foreign_keys", |r| r.get(0))?;
        if foreign_keys != 1 {
            return Err(invalid(
                "encrypted database requires foreign key enforcement",
            ));
        }
        connection.busy_timeout(Duration::from_secs(5))?;
        connection.pragma_update(None, "temp_store", "MEMORY")?;
        connection.pragma_update(None, "cache_size", -PAGE_CACHE_KIB)?;
        connection.set_prepared_statement_cache_capacity(PREPARED_STATEMENTS);
        connection.pragma_update(None, "mmap_size", 0)?;
        connection.pragma_update(None, "synchronous", "FULL")?;
        // Validate provenance before changing the journal mode of an existing DB.
        let tx = connection
            .transaction()
            .map_err(|e| context("begin database transaction", e))?;
        let version: i64 = tx.pragma_query_value(None, "user_version", |r| r.get(0))?;
        let application: i64 = tx.pragma_query_value(None, "application_id", |r| r.get(0))?;
        // Never infer that an existing empty file is safe to initialize: it may
        // be truncated history or an interrupted initialization needing recovery.
        if created && version == 0 && application == 0 {
            let tables: i64 =
                tx.query_row("SELECT count(*) FROM sqlite_master", [], |r| r.get(0))?;
            if tables != 0 {
                return Err(invalid("unrecognized database schema"));
            }
            // Pointer maps must exist before the first domain/metadata table.
            // Only an exclusively created file is eligible for initialization.
            tx.pragma_update(None, "auto_vacuum", 2)?;
            require_incremental_vacuum(&tx)?;
            tx.execute_batch(
                "CREATE TABLE mesh_database_metadata (
                singleton INTEGER PRIMARY KEY CHECK(singleton = 1),
                owner_binding BLOB NOT NULL,
                store_uuid BLOB NOT NULL CHECK(length(store_uuid) = 16)
            )",
            )?;
            tx.execute(
                "INSERT INTO mesh_database_metadata VALUES (1, ?1, ?2)",
                rusqlite::params![binding, uuid::Uuid::new_v4().as_bytes().as_slice()],
            )?;
            tx.pragma_update(None, "application_id", APPLICATION_ID)?;
            tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
        } else if version != SCHEMA_VERSION || application != APPLICATION_ID {
            return Err(invalid(
                "incompatible database application or schema version",
            ));
        }
        let (owner, store_uuid): (Vec<u8>, Vec<u8>) = tx.query_row(
            "SELECT owner_binding, store_uuid FROM mesh_database_metadata WHERE singleton = 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        if owner != binding || uuid::Uuid::from_slice(&store_uuid).is_err() {
            return Err(invalid(
                "database owner binding or store identity does not match",
            ));
        }
        // Authenticate provenance and owner first on warm open. Never repair a
        // known authority with NONE/FULL, VACUUM, or a replacement empty store.
        require_incremental_vacuum(&tx)?;
        tx.commit()?;
        let journal: String =
            connection.pragma_update_and_check(None, "journal_mode", "WAL", |r| r.get(0))?;
        if !journal.eq_ignore_ascii_case("wal") {
            return Err(invalid("encrypted database requires WAL mode"));
        }
        connection.pragma_update(None, "wal_autocheckpoint", WAL_CHECKPOINT_PAGES)?;
        connection.pragma_update(None, "journal_size_limit", JOURNAL_BYTES)?;
        query_scratch::initialize(&connection)?;
        let write_observer = observation::from_env();
        if write_observer.is_some() {
            page_observation::install(&mut connection);
        }
        Ok(Self {
            connection: Mutex::new(work_clock::OwnedConnection::new(connection)),
            path,
            faulted: AtomicBool::new(false),
            source_epoch: AtomicU64::new(0),
            session_progress_epoch: AtomicU64::new(0),
            source_changes: tokio::sync::watch::channel(0).0,
            maintenance_changes: tokio::sync::watch::channel(0).0,
            write_observer,
            #[cfg(test)]
            successful_write_commits: std::sync::atomic::AtomicUsize::new(0),
        })
    }
    pub(crate) fn work_observation_enabled(&self) -> bool {
        self.write_observer.is_some()
    }
    pub(crate) fn observe_readiness(&self, mask: u16) {
        if let Some(observer) = &self.write_observer
            && let Some(snapshot) = observation::record_readiness(observer, mask)
        {
            log::info!("{snapshot}");
        }
    }
    #[cfg(test)]
    pub(crate) fn readiness_counts_for_test(&self) -> Option<[u64; 16]> {
        self.write_observer
            .as_ref()
            .map(|observer| observer.lock().unwrap().readiness_for_test())
    }

    pub(crate) fn physical_stats(&self) -> Result<PhysicalStats, LogError> {
        self.read(PhysicalStats::read_on)
    }

    /// One known-main-file stat on the maintenance owner's first inspection.
    /// This detects a WAL-committed truncation after restart without a history
    /// walk or unconditional checkpoint of ordinary pending appends.
    pub(crate) fn main_file_exceeds_page_estimate(&self) -> Result<bool, LogError> {
        self.read(|c| {
            let stats = PhysicalStats::read_on(c)?;
            let estimate = stats
                .page_size
                .checked_mul(stats.page_count)
                .ok_or_else(|| invalid("physical page estimate overflow"))?;
            Ok(std::fs::metadata(&self.path)?.len() > estimate)
        })
    }

    /// One background completion attempt; never waits for readers, never loops
    /// or truncates the WAL. Engine checkpoint work is not limited by the
    /// reclamation page budget. Partial progress remains an explicit outcome.
    pub(crate) fn passive_checkpoint(&self) -> Result<PassiveCheckpointProgress, LogError> {
        self.read(|c| {
            #[cfg(test)]
            observations::PASSIVE_ATTEMPTS
                .with(|v| v.borrow_mut().push(tokio::time::Instant::now()));
            let (busy, log, checkpointed): (i64, i64, i64) = c
                .query_row("PRAGMA main.wal_checkpoint(PASSIVE)", [], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?))
                })
                .map_err(|e| context("passive physical checkpoint", e))?;
            if busy == 1 {
                return Err(context(
                    "passive physical checkpoint",
                    rusqlite::Error::SqliteFailure(
                        rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_BUSY),
                        Some(format!(
                            "checkpoint busy={busy}, log={log}, checkpointed={checkpointed}"
                        )),
                    ),
                ));
            }
            if busy != 0 {
                return Err(invalid("invalid passive checkpoint busy observation"));
            }
            if log == -1 && checkpointed == -1 {
                return Ok(PassiveCheckpointProgress::NoWal);
            }
            let log = u64::try_from(log)
                .map_err(|_| invalid("negative passive checkpoint log observation"))?;
            let checkpointed = u64::try_from(checkpointed)
                .map_err(|_| invalid("negative passive checkpoint completion observation"))?;
            if checkpointed > log {
                return Err(invalid("invalid passive checkpoint frame observations"));
            }
            Ok(PassiveCheckpointProgress::Frames { log, checkpointed })
        })
    }

    pub(crate) fn reclaim_pages(
        &self,
        budget: PhysicalReclaimBudget,
    ) -> Result<PhysicalReclaimProgress, LogError> {
        let before = self.physical_stats()?;
        if before.freelist_count == 0 {
            return Ok(PhysicalReclaimProgress {
                before,
                after: before,
                yielded_steps: 0,
            });
        }
        #[cfg(test)]
        {
            observations::VACUUM_ATTEMPTS
                .with(|v| v.borrow_mut().push(tokio::time::Instant::now()));
            if observations::FORCE_BUSY.with(|v| v.get()) {
                return Err(context(
                    "incremental vacuum fixture contention",
                    rusqlite::Error::SqliteFailure(
                        rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_BUSY),
                        None,
                    ),
                ));
            }
        }
        self.transaction(|tx| reclaim_pages_on(tx, budget))
    }

    /// Checked durability boundary for manifest-directed archive reclamation.
    pub(crate) fn checkpoint(&self) -> Result<(), LogError> {
        self.read(|c| {
            let (busy, log, checkpointed): (i64, i64, i64) =
                c.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?))
                })?;
            if busy != 0 || log != 0 || checkpointed != 0 {
                return Err(context(
                    "checkpoint profile publication",
                    rusqlite::Error::SqliteFailure(
                        rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_BUSY),
                        None,
                    ),
                ));
            }
            Ok(())
        })
    }
    /// Retire the connection before relocating its main file. A successful
    /// TRUNCATE checkpoint has no retained frames; neither busy nor incomplete
    /// results authorize publishing the main file without its WAL.
    pub(crate) fn checkpoint_and_close(self) -> Result<(), LogError> {
        if self.faulted.load(Ordering::Acquire) {
            return Err(invalid("database connection faulted; reopen required"));
        }
        let connection = self
            .connection
            .into_inner()
            .map_err(|_| invalid("database connection mutex poisoned"))?;
        let (busy, log, checkpointed): (i64, i64, i64) = connection
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })
            .map_err(|error| context("truncate database WAL", error))?;
        if busy != 0 {
            // SQLite reports checkpoint contention as a result row, not an
            // execution error. Preserve its typed busy meaning for callers.
            return Err(context(
                "truncate database WAL",
                rusqlite::Error::SqliteFailure(
                    rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_BUSY),
                    Some(format!(
                        "checkpoint busy={busy}, log={log}, checkpointed={checkpointed}"
                    )),
                ),
            ));
        }
        if log != 0 || checkpointed != 0 {
            return Err(invalid(
                "truncate database WAL returned incomplete frame counts",
            ));
        }
        connection
            .into_connection()
            .close()
            .map_err(|(_connection, error)| context("close encrypted connection", error))
    }
    fn checked_operation<T>(&self, result: Result<T, LogError>) -> Result<T, LogError> {
        if result.as_ref().err().is_some_and(fatal_database_error) {
            self.faulted.store(true, Ordering::Release);
        }
        result
    }
    /// Coalesced invalidation only, never commit authority or a delivery cursor.
    /// Restricted derived transactions cannot feed their own receive loop.
    pub(crate) fn subscribe_source_changes(&self) -> tokio::sync::watch::Receiver<u64> {
        self.source_changes.subscribe()
    }
    pub(crate) fn committed_source_on(
        &self,
        c: &Connection,
    ) -> Result<Option<CommittedSource>, LogError> {
        if !c.is_autocommit() {
            return Ok(None);
        }
        Ok(
            EncryptedDatabase::main_data_version_on(c)?.map(|main_version| CommittedSource {
                epoch: self.source_epoch(),
                main_version,
            }),
        )
    }
    pub(crate) fn source_epoch(&self) -> u64 {
        self.source_epoch.load(Ordering::Acquire)
    }

    /// Cheap rejection of stale evidence on this owner. A matching writer
    /// epoch cannot validate MAIN or exclude an in-flight commit. Callers
    /// must still compare committed_source_on under the connection guard.
    pub(crate) fn source_advanced_since(&self, observed: CommittedSource) -> bool {
        self.source_epoch() != observed.epoch
    }

    /// Only for coalescing an early notification on this leased owner.
    /// Check the writer fence without waiting or calling SQLite. A regular
    /// turn still observes MAIN, including changes outside the source tables.
    pub(crate) fn unchanged_source_for_wake(&self, observed: CommittedSource) -> bool {
        self.with_source_epoch(observed.epoch, || ()).is_some()
    }

    /// Order a bounded, storage-free handoff against source commits. A busy,
    /// retired or changed owner must retry rather than publish an old snapshot.
    pub(crate) fn with_source_epoch<T>(
        &self,
        epoch: u64,
        handoff: impl FnOnce() -> T,
    ) -> Option<T> {
        let _connection = self.connection.try_lock().ok()?;
        if self.faulted.load(Ordering::Acquire) || self.source_epoch() != epoch {
            return None;
        }
        Some(handoff())
    }

    /// Retained local maintenance demand, separate from network source evidence.
    pub(crate) fn maintenance_waker(&self) -> MaintenanceWake {
        MaintenanceWake(self.maintenance_changes.clone())
    }
    pub(crate) fn subscribe_maintenance_changes(&self) -> tokio::sync::watch::Receiver<u64> {
        self.maintenance_changes.subscribe()
    }

    #[track_caller]
    pub(crate) fn read<T>(
        &self,
        operation: impl FnOnce(&Connection) -> Result<T, LogError>,
    ) -> Result<T, LogError> {
        let waiting = super::work_summary::Measurement::begin();
        let connection = self
            .connection
            .lock()
            .map_err(|_| invalid("database connection mutex poisoned"))?;
        if self.faulted.load(Ordering::Acquire) {
            return Err(invalid("database connection faulted; reopen required"));
        }
        let measurement = waiting.map(super::work_summary::Measurement::acquired);
        let cache_before = measurement
            .as_ref()
            .filter(|m| m.observe_pager())
            .and_then(|_| page_observation::CacheSample::read(&connection));
        #[cfg(test)]
        observations::READ_GUARDS.set(observations::READ_GUARDS.get() + 1);
        let before = connection.total_changes();
        let result = self.checked_operation(operation(&connection));
        let rows = connection.total_changes().saturating_sub(before);
        let changed = rows != 0;
        if changed {
            self.source_epoch.fetch_add(1, Ordering::Release);
        }
        let cache = cache_before.and_then(|before| before.delta(&connection));
        let release = measurement
            .as_ref()
            .map(super::work_summary::Measurement::releasing);
        drop(connection);
        // Legacy read closures can perform auto-committed writes, even before
        // returning an error. Conservatively invalidate rather than lose them.
        if changed {
            self.source_changes
                .send_modify(|revision| *revision = revision.wrapping_add(1));
        }
        if let (Some(measurement), Some(release)) = (measurement, release) {
            measurement.finish(rows, (!changed).then_some(0), None, release, cache, changed);
        }
        result
    }
    /// Read two values under one connection guard. Only a successful first
    /// read permits the optional lookup. A failed lookup remains distinct from
    /// a miss and still faults the connection on a fatal database error.
    #[track_caller]
    pub(crate) fn read_with_optional<T, U>(
        &self,
        required: impl FnOnce(&Connection) -> Result<T, LogError>,
        optional: impl FnOnce(&Connection) -> Result<U, LogError>,
    ) -> Result<(T, Result<U, LogError>), LogError> {
        self.read(|c| {
            let value = required(c)?;
            Ok((value, self.checked_operation(optional(c))))
        })
    }

    /// Runtime-only MAIN file version, including this connection's writes but
    /// excluding unrelated TEMP work. Compare only within this open owner and a
    /// finite hint lifetime. Unsupported backends supply no unchanged evidence.
    #[cfg(test)]
    fn main_data_version(&self) -> Result<Option<u32>, LogError> {
        self.read(Self::main_data_version_on)
    }
    pub(crate) fn main_data_version_on(connection: &Connection) -> Result<Option<u32>, LogError> {
        let mut version = 0u32;
        // SAFETY: read holds the connection mutex and its live handle;
        // "main" is static/NUL-terminated and this opcode writes exactly
        // one u32 to the valid aligned output pointer. No pointer escapes.
        let result = unsafe {
            rusqlite::ffi::sqlite3_file_control(
                connection.handle(),
                c"main".as_ptr(),
                rusqlite::ffi::SQLITE_FCNTL_DATA_VERSION,
                (&mut version as *mut u32).cast(),
            )
        };
        match result {
            rusqlite::ffi::SQLITE_OK => Ok(Some(version)),
            rusqlite::ffi::SQLITE_NOTFOUND => Ok(None),
            code => Err(context(
                "read main data version",
                rusqlite::Error::SqliteFailure(rusqlite::ffi::Error::new(code), None),
            )),
        }
    }

    /// Raw page/version evidence is retained for storage regression tests.
    #[cfg(test)]
    pub(crate) fn main_write_stamp(&self) -> Result<Option<MainWriteStamp>, LogError> {
        self.read(Self::main_write_stamp_on)
    }
    pub(crate) fn main_write_stamp_on(
        connection: &Connection,
    ) -> Result<Option<MainWriteStamp>, LogError> {
        let Some(version) = Self::main_data_version_on(connection)? else {
            return Ok(None);
        };
        Ok(Self::pager_writes(connection)?.map(|writes| MainWriteStamp { version, writes }))
    }

    fn pager_writes(connection: &Connection) -> Result<Option<i32>, LogError> {
        let (mut writes, mut high) = (0, 0);
        // SAFETY: the guarded handle stays live; this read-only opcode
        // writes two aligned ints and does not reset either counter.
        let result = unsafe {
            rusqlite::ffi::sqlite3_db_status(
                connection.handle(),
                rusqlite::ffi::SQLITE_DBSTATUS_CACHE_WRITE,
                &mut writes,
                &mut high,
                0,
            )
        };
        match result {
            rusqlite::ffi::SQLITE_OK => Ok(Some(writes)),
            rusqlite::ffi::SQLITE_ERROR | rusqlite::ffi::SQLITE_NOTFOUND => Ok(None),
            code => Err(context(
                "read pager write count",
                rusqlite::Error::SqliteFailure(rusqlite::ffi::Error::new(code), None),
            )),
        }
    }
    /// Exact-owner runtime work evidence. Default writes, including writes made
    /// through read closures, remain conservative invalidations. Unknown evidence
    /// disables reuse; the normal database fault fence is never bypassed.
    pub(crate) fn work_hint_stamp(&self) -> Result<Option<WorkStamp>, LogError> {
        let mut connection = self
            .connection
            .lock()
            .map_err(|_| invalid("database connection mutex poisoned"))?;
        if self.faulted.load(Ordering::Acquire) {
            return Err(invalid("database connection faulted; reopen required"));
        }
        let stamp = self.checked_operation(Self::main_write_stamp_on(&connection))?;
        Ok(connection.observe_work(stamp))
    }

    /// Successful write transactions through this owner, excluding reads and rollbacks.
    #[cfg(test)]
    pub(crate) fn successful_write_commits(&self) -> usize {
        self.successful_write_commits.load(Ordering::Relaxed)
    }

    #[track_caller]
    pub(crate) fn transaction<T>(
        &self,
        operation: impl FnOnce(&Transaction<'_>) -> Result<T, LogError>,
    ) -> Result<T, LogError> {
        self.transaction_with_purpose(None, operation)
    }
    /// Disposable participant selection tables only. SQLite rejects writes to
    /// every other table, including trigger/cached-statement writes. This is work
    /// scheduling evidence, never permission, custody or a business commit token.
    #[track_caller]
    pub(crate) fn selection_work_transaction<T>(
        &self,
        operation: impl FnOnce(&Transaction<'_>) -> Result<T, LogError>,
    ) -> Result<T, LogError> {
        self.transaction_with_purpose(Some(selection_work::Purpose::Selection), operation)
    }
    /// Only for suppressing a repeated TEMP hint write on this open owner.
    /// MAIN pager counters cannot see another session changing TEMP rows.
    pub(crate) fn session_progress_stamp(&self) -> Option<(u64, u64)> {
        let hints = self.session_progress_epoch.load(Ordering::Acquire);
        let source = self.source_epoch();
        (!self.requires_reopen() && hints != u64::MAX && source != u64::MAX)
            .then_some((hints, source))
    }

    /// Only TEMP receive progress and its usage count. Durable checkpoint
    /// commits cannot change either table and keep exact comparisons warm.
    #[track_caller]
    pub(crate) fn session_progress_transaction<T>(
        &self,
        operation: impl FnOnce(&Transaction<'_>) -> Result<T, LogError>,
    ) -> Result<T, LogError> {
        self.transaction_with_purpose(Some(selection_work::Purpose::SessionProgress), operation)
    }

    /// One keyed wrapper write, including any FIFO victims. The mapping
    /// owner must forget every affected key before installing the new stamp.
    #[track_caller]
    pub(crate) fn wrapper_mapping_transaction<T>(
        &self,
        wrapper_revision: &mut Option<MainWriteStamp>,
        operation: impl FnOnce(&Transaction<'_>) -> Result<T, LogError>,
    ) -> Result<T, LogError> {
        self.commit_mailbox_hint(
            selection_work::Purpose::WrapperMapping,
            wrapper_revision,
            operation,
        )
    }

    /// Append-only retained bindings and their usage fields. No wrapper writes.
    #[track_caller]
    pub(crate) fn retained_hint_transaction<T>(
        &self,
        wrapper_revision: &mut Option<MainWriteStamp>,
        operation: impl FnOnce(&Transaction<'_>) -> Result<T, LogError>,
    ) -> Result<T, LogError> {
        self.commit_mailbox_hint(
            selection_work::Purpose::RetainedHint,
            wrapper_revision,
            operation,
        )
    }

    /// Direct checkpoint writes cannot change any wrapper mapping.
    #[track_caller]
    pub(crate) fn mailbox_checkpoint_transaction<T>(
        &self,
        wrapper_revision: &mut Option<MainWriteStamp>,
        operation: impl FnOnce(&Transaction<'_>) -> Result<T, LogError>,
    ) -> Result<T, LogError> {
        self.commit_mailbox_hint(
            selection_work::Purpose::MailboxCheckpoint,
            wrapper_revision,
            operation,
        )
    }

    // The same leased connection observes both sides of this commit. An
    // earlier write, an unavailable stamp or a failed commit cannot teach
    // the reader that an unrelated mapping is still current.
    #[track_caller]
    fn commit_mailbox_hint<T>(
        &self,
        purpose: selection_work::Purpose,
        wrapper_revision: &mut Option<MainWriteStamp>,
        operation: impl FnOnce(&Transaction<'_>) -> Result<T, LogError>,
    ) -> Result<T, LogError> {
        let (value, before, after) = self.commit_with_stamps(Some(purpose), operation)?;
        *wrapper_revision = match (*wrapper_revision, before) {
            (Some(old), Some(prior)) if old.unchanged_since(&prior) => after,
            _ => None,
        };
        Ok(value)
    }
    /// Checkpoint only the next discovery position. Signed decisions and
    /// file bindings still advance the ordinary work and source clocks.
    #[track_caller]
    pub(crate) fn offer_scan_transaction<T>(
        &self,
        operation: impl FnOnce(&Transaction<'_>) -> Result<T, LogError>,
    ) -> Result<T, LogError> {
        self.transaction_with_purpose(Some(selection_work::Purpose::OfferScan), operation)
    }
    /// The encrypted filename inventory can change independently of consent,
    /// transcript identity and membership. Media observers still get a fresh
    /// source epoch and notification after each changed commit.
    #[track_caller]
    pub(crate) fn media_locator_transaction<T>(
        &self,
        operation: impl FnOnce(&Transaction<'_>) -> Result<T, LogError>,
    ) -> Result<T, LogError> {
        self.transaction_with_purpose(Some(selection_work::Purpose::MediaLocator), operation)
    }
    /// Only derived reaction pages and decoded facts. Reaction events, account
    /// ownership and schema changes must still publish ordinary source changes.
    #[track_caller]
    pub(crate) fn reaction_query_transaction<T>(
        &self,
        operation: impl FnOnce(&Transaction<'_>) -> Result<T, LogError>,
    ) -> Result<T, LogError> {
        self.transaction_with_purpose(Some(selection_work::Purpose::ReactionQuery), operation)
    }
    /// A source commit, even when only the consent offer comparison survives.
    #[track_caller]
    pub(crate) fn profile_publication(
        &self,
        publication: crate::eventlog::repository::ProfilePublication<'_>,
    ) -> Result<crate::eventlog::AppendOutcome, LogError> {
        self.transaction_with_purpose(Some(selection_work::Purpose::ProfilePublication), |tx| {
            publication.apply(tx)
        })
    }

    /// Intermediate profile scan progress has a local continuation. It cannot
    /// publish a source revision, alter request eligibility or remove events.
    #[track_caller]
    pub(crate) fn profile_scan_transaction<T>(
        &self,
        operation: impl FnOnce(&Transaction<'_>) -> Result<T, LogError>,
    ) -> Result<T, LogError> {
        self.transaction_with_purpose(Some(selection_work::Purpose::ProfileScan), operation)
    }
    /// Channel queue scheduling only; source, account and generation tables
    /// remain ordinary conservative work fences. This never grants authority.
    #[track_caller]
    pub(crate) fn channel_scheduling_transaction<T>(
        &self,
        operation: impl FnOnce(&Transaction<'_>) -> Result<T, LogError>,
    ) -> Result<T, LogError> {
        self.transaction_with_purpose(Some(selection_work::Purpose::ChannelScheduling), operation)
    }
    #[track_caller]
    fn transaction_with_purpose<T>(
        &self,
        purpose: Option<selection_work::Purpose>,
        operation: impl FnOnce(&Transaction<'_>) -> Result<T, LogError>,
    ) -> Result<T, LogError> {
        self.commit_with_stamps(purpose, operation)
            .map(|(value, _, _)| value)
    }

    #[track_caller]
    fn commit_with_stamps<T>(
        &self,
        purpose: Option<selection_work::Purpose>,
        operation: impl FnOnce(&Transaction<'_>) -> Result<T, LogError>,
    ) -> Result<(T, Option<MainWriteStamp>, Option<MainWriteStamp>), LogError> {
        let waiting = super::work_summary::Measurement::begin();
        let mut connection = self
            .connection
            .lock()
            .map_err(|_| invalid("database connection mutex poisoned"))?;
        if self.faulted.load(Ordering::Acquire) {
            return Err(invalid("database connection faulted; reopen required"));
        }
        let measurement = waiting.map(super::work_summary::Measurement::acquired);
        let cache_before = measurement
            .as_ref()
            .filter(|m| m.observe_pager())
            .and_then(|_| page_observation::CacheSample::read(&connection));
        let pages_before = measurement
            .as_ref()
            .and_then(|_| Self::pager_writes(&connection).ok().flatten());
        // Observe prior default writes before acknowledging this derived slice.
        // Both observations and the transaction share this exclusive guard.
        let mut before = None;
        if purpose.is_some() {
            before = self.checked_operation(Self::main_write_stamp_on(&connection))?;
            connection.observe_work(before);
        }
        let work_guard = purpose
            .map(|purpose| selection_work::Guard::install(&connection, purpose))
            .transpose()?;
        let tx = self.checked_operation(
            connection
                .transaction()
                .map_err(|e| context("begin database transaction", e)),
        )?;
        let changes_before = tx.total_changes();
        let result = self.checked_operation(operation(&tx));
        let committing = measurement.as_ref().map(|_| std::time::Instant::now());
        match result {
            Ok(value) => match tx.commit() {
                Ok(()) => {
                    let commit = committing.map(|started| started.elapsed());
                    // Serialize invalidation with commit, before even the fallible
                    // pager observation. A zero-row attempt keeps warm evidence.
                    if matches!(purpose, Some(selection_work::Purpose::SessionProgress))
                        && connection.total_changes() != changes_before
                    {
                        let epoch = self.session_progress_epoch.load(Ordering::Relaxed);
                        self.session_progress_epoch
                            .store(epoch.saturating_add(1), Ordering::Release);
                    }
                    // A failed post-commit observation disables reuse. Deliver
                    // any required source notification before reporting it.
                    let mut after = None;
                    let observation_error = if purpose.is_some() {
                        let stamp = self.checked_operation(Self::main_write_stamp_on(&connection));
                        let observed = stamp.as_ref().ok().copied().flatten();
                        after = observed;
                        if matches!(purpose, Some(selection_work::Purpose::ProfilePublication)) {
                            if work_guard
                                .as_ref()
                                .is_some_and(selection_work::Guard::isolated_profile_append)
                            {
                                connection.observe_profile_append(observed);
                            } else {
                                connection.observe_work(observed);
                            }
                        } else {
                            connection.acknowledge_derived(observed);
                        }
                        stamp.err()
                    } else {
                        None
                    };
                    // Restore unrestricted default authority BEFORE unlocking or logging.
                    drop(work_guard);

                    #[cfg(test)]
                    if connection.total_changes() != changes_before {
                        self.successful_write_commits
                            .fetch_add(1, Ordering::Relaxed);
                    }
                    let rows = connection.total_changes().saturating_sub(changes_before);
                    let pages = pages_before.and_then(|before| {
                        let after = Self::pager_writes(&connection).ok()??;
                        u64::try_from(after.checked_sub(before)?).ok()
                    });
                    let source_changed = rows != 0
                        && matches!(
                            purpose,
                            None | Some(
                                selection_work::Purpose::MediaLocator
                                    | selection_work::Purpose::ProfilePublication
                            )
                        );
                    if source_changed {
                        self.source_epoch.fetch_add(1, Ordering::Release);
                    }
                    // Observation/logging never retain the durable connection owner.
                    let cache = cache_before.and_then(|before| before.delta(&connection));
                    let release = measurement
                        .as_ref()
                        .map(super::work_summary::Measurement::releasing);
                    drop(connection);
                    if source_changed {
                        self.source_changes
                            .send_modify(|revision| *revision = revision.wrapping_add(1));
                    }
                    if let (Some(measurement), Some(release)) = (measurement, release) {
                        measurement.finish(rows, pages, commit, release, cache, source_changed);
                    }
                    if let Some(error) = observation_error {
                        return Err(error);
                    }
                    if let Some(observer) = &self.write_observer
                        && let Some(snapshot) = observation::record(
                            observer,
                            observation::Site::caller(std::panic::Location::caller()),
                            rows,
                        )
                    {
                        // Existing native work-observation target remains visible
                        // in release builds whose general log level is WARN.
                        // This explicitly requested observer must remain usable
                        // when release builds compile general INFO macros out.
                        let metadata = log::Metadata::builder()
                            .level(log::Level::Info)
                            .target(crate::storage::SQL_WORK_TARGET)
                            .build();
                        let logger = log::logger();
                        if logger.enabled(&metadata) {
                            logger.log(
                                &log::Record::builder()
                                    .metadata(metadata)
                                    .args(format_args!("{snapshot}"))
                                    .build(),
                            );
                        }
                    }
                    Ok((value, before, after))
                }
                Err(error) => {
                    self.faulted.store(true, Ordering::Release);
                    Err(error.into())
                }
            },
            Err(error) => match tx.rollback() {
                Ok(()) => Err(error),
                Err(rollback) => {
                    self.faulted.store(true, Ordering::Release);
                    Err(LogError::Database(Box::new(RollbackFailure {
                        operation: error,
                        rollback: rollback.into(),
                    })))
                }
            },
        }
    }
}

fn reclaim_pages_on(
    c: &Connection,
    budget: PhysicalReclaimBudget,
) -> Result<PhysicalReclaimProgress, LogError> {
    let before = PhysicalStats::read_on(c)?;
    if before.freelist_count == 0 {
        return Ok(PhysicalReclaimProgress {
            before,
            after: before,
            yielded_steps: 0,
        });
    }
    #[cfg(test)]
    observations::VACUUM_STATEMENTS.with(|n| n.set(n.get() + 1));
    let mut statement = c
        .prepare(&format!("PRAGMA main.incremental_vacuum({})", budget.0))
        .map_err(|error| context("prepare incremental vacuum", error))?;
    let mut yielded_steps = 0;
    {
        let mut rows = statement
            .query([])
            .map_err(|error| context("start incremental vacuum", error))?;
        // Bundled SQLite emits a zero-column ROW after EACH IncrVacuum opcode.
        // execute_batch steps just once; exhaust Rows without reading columns or
        // collecting results so every iteration AND late error reaches the owner.
        while rows
            .next()
            .map_err(|error| context("step incremental vacuum", error))?
            .is_some()
        {
            yielded_steps += 1;
            #[cfg(test)]
            if observations::INTERRUPT_AFTER.with(|n| {
                if n.get() == Some(yielded_steps) {
                    n.set(None);
                    true
                } else {
                    false
                }
            }) {
                c.get_interrupt_handle().interrupt();
            }
        }
    }
    #[cfg(test)]
    observations::VACUUM_VM_STEPS
        .with(|n| n.set(statement.get_status(rusqlite::StatementStatus::VmStep)));
    Ok(PhysicalReclaimProgress {
        before,
        after: PhysicalStats::read_on(c)?,
        yielded_steps,
    })
}

/// Shared driver-source classification for retryable local SQLite contention.
/// A faulted owner must still reject admission even when this returns true.
pub(crate) fn database_busy(error: &LogError) -> bool {
    let mut source: Option<&(dyn std::error::Error + 'static)> = Some(error);
    while let Some(error) = source {
        if let Some(driver) = error.downcast_ref::<rusqlite::Error>() {
            return matches!(
                driver.sqlite_error_code(),
                Some(rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked)
            );
        }
        source = error.source();
    }
    false
}

fn fatal_database_error(error: &LogError) -> bool {
    let mut source: Option<&(dyn std::error::Error + 'static)> = Some(error);
    while let Some(error) = source {
        if let Some(driver) = error.downcast_ref::<rusqlite::Error>() {
            return matches!(
                driver.sqlite_error_code(),
                Some(
                    rusqlite::ErrorCode::DatabaseCorrupt
                        | rusqlite::ErrorCode::NotADatabase
                        | rusqlite::ErrorCode::SystemIoFailure
                )
            );
        }
        source = error.source();
    }
    false
}

// rusqlite 0.41 validates extension pragma names against pragma_pragma_list,
// which excludes SQLCipher pragmas and would also access schema before keying.
// Keep key bytes out of SQL by using the same native API as SQLCipher's key pragma.
fn assign_key(connection: &mut Connection, password: &[u8]) -> Result<(), LogError> {
    let length =
        i32::try_from(password.len()).map_err(|_| invalid("database passphrase is too long"))?;
    // SAFETY: connection is live and exclusively borrowed during initialization;
    // the slice remains valid for its explicit checked byte length. sqlite3_key
    // copies the key bytes before returning and does not retain the Rust pointer.
    let result = unsafe {
        rusqlite::ffi::sqlite3_key(connection.handle(), password.as_ptr().cast(), length)
    };
    if result != rusqlite::ffi::SQLITE_OK {
        return Err(context(
            "configure database key",
            rusqlite::Error::SqliteFailure(rusqlite::ffi::Error::new(result), None),
        ));
    }
    Ok(())
}

fn prepare_private_regular_file(path: &Path) -> Result<bool, LogError> {
    let mut options = OpenOptions::new();
    options.read(true).write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let (file, created) = match options.open(path) {
        Ok(file) => (file, true),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            if !std::fs::symlink_metadata(path)?.file_type().is_file() {
                return Err(invalid("database path must be a regular file"));
            }
            let mut existing = OpenOptions::new();
            existing.read(true).write(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                existing.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
            }
            (existing.open(path)?, false)
        }
        Err(error) => return Err(error.into()),
    };
    if !file.metadata()?.is_file() {
        return Err(invalid("database path must be a regular file"));
    }
    Ok(created)
}

// Actual successful SQLite connection opens, isolated to each test thread.
// This measures resource ownership, not production password-derivation timing.
#[cfg(test)]
pub(crate) mod observations {
    thread_local! {
        pub static PASSIVE_ATTEMPTS: std::cell::RefCell<Vec<tokio::time::Instant>> = const {std::cell::RefCell::new(Vec::new())};
        pub static INTERRUPT_AFTER: std::cell::Cell<Option<u32>> = const {std::cell::Cell::new(None)};
        pub static FORCE_BUSY: std::cell::Cell<bool> = const {std::cell::Cell::new(false)};
        pub static VACUUM_ATTEMPTS: std::cell::RefCell<Vec<tokio::time::Instant>> = const {std::cell::RefCell::new(Vec::new())};
        pub static VACUUM_STATEMENTS: std::cell::Cell<usize> = const {std::cell::Cell::new(0)};
        pub static VACUUM_VM_STEPS: std::cell::Cell<i32> = const {std::cell::Cell::new(0)};
        pub static READ_GUARDS: std::cell::Cell<usize> = const {std::cell::Cell::new(0)};
        pub static CONNECTION_OPENS: std::cell::Cell<usize> = const {std::cell::Cell::new(0)};
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::OptionalExtension;
    use std::fs;
    const PASSWORD: &str = "quote'\"; secret password";
    const BINDING: &[u8] = b"profile owner";
    const SECRET: &str = "unique private transcript content 852189";
    #[test]
    fn pager_write_observation_does_not_reset_the_database_counter() {
        let dir = tempfile::tempdir().unwrap();
        let db = create(&dir.path().join("work.db"));
        let writes = || db.read(EncryptedDatabase::pager_writes).unwrap().unwrap();
        let before = writes();
        assert_eq!(before, writes());
        db.transaction(|tx| {
            tx.execute("INSERT INTO messages(body) VALUES('test')", [])?;
            Ok(())
        })
        .unwrap();
        let after = writes();
        assert!(after > before);
        assert_eq!(after, writes());
    }
    fn create(path: &Path) -> EncryptedDatabase {
        let db = EncryptedDatabase::open(path, PASSWORD, BINDING).unwrap();
        db.transaction(|tx| {
            tx.execute_batch("CREATE TABLE messages(body TEXT NOT NULL); CREATE INDEX messages_body ON messages(body)")
                .unwrap();
            tx.execute("INSERT INTO messages VALUES (?1)", [SECRET])
                .unwrap();
            Ok(())
        })
        .unwrap();
        db
    }
    fn body(db: &EncryptedDatabase) -> String {
        db.read(|c| {
            Ok(c.query_row("SELECT body FROM messages", [], |r| r.get(0))
                .unwrap())
        })
        .unwrap()
    }
    fn selection_fixture(directory: &tempfile::TempDir) -> EncryptedDatabase {
        let db = create(&directory.path().join("profile.db"));
        db.transaction(|c| {
            c.execute_batch("CREATE TABLE participant_sync_progress(view INTEGER PRIMARY KEY,context TEXT NOT NULL)")?;
            Ok(())
        }).unwrap();
        db
    }
    #[test]
    fn work_hint_stamp_excludes_only_guarded_selection_work_and_catches_prior_default_writes() {
        let directory = tempfile::tempdir().unwrap();
        let db = selection_fixture(&directory);
        db.transaction(|c| {
            c.execute_batch("CREATE TEMP TABLE selection_observations(n INTEGER); INSERT INTO selection_observations VALUES(0); CREATE TEMP TRIGGER observe_selection_work AFTER INSERT ON main.participant_sync_progress BEGIN UPDATE selection_observations SET n=n+1; END")?;
            Ok(())
        }).unwrap();
        let before = db.work_hint_stamp().unwrap().unwrap();
        let raw = db.main_write_stamp().unwrap().unwrap();
        db.selection_work_transaction(|c| {
            c.execute(
                "INSERT INTO participant_sync_progress VALUES(1,'first')",
                [],
            )?;
            Ok(())
        })
        .unwrap();
        assert!(
            !raw.unchanged_since(&db.main_write_stamp().unwrap().unwrap()),
            "fixture must really write MAIN pages"
        );
        assert_eq!(db.work_hint_stamp().unwrap(), Some(before));
        assert_eq!(
            db.read(|c| Ok(
                c.query_row("SELECT n FROM selection_observations", [], |r| r
                    .get::<_, i64>(0))?
            ))
            .unwrap(),
            1,
            "TEMP-only observation must remain available inside guarded work"
        );
        // A default mutation must be observed before acknowledging later query
        // work, including legacy mutation paths using a read closure.
        db.read(|c| {
            c.execute("UPDATE messages SET body='changed'", [])?;
            Ok(())
        })
        .unwrap();
        db.selection_work_transaction(|c| {
            c.execute("UPDATE participant_sync_progress SET context='second'", [])?;
            Ok(())
        })
        .unwrap();
        assert_ne!(db.work_hint_stamp().unwrap(), Some(before));
        assert_eq!(body(&db), "changed");
        let other = tempfile::tempdir().unwrap();
        assert_ne!(
            selection_fixture(&other).work_hint_stamp().unwrap(),
            db.work_hint_stamp().unwrap(),
            "owner lifetimes cannot reuse work evidence"
        );
        db.faulted.store(true, Ordering::Release);
        assert!(db.work_hint_stamp().is_err());
    }
    #[test]
    fn mailbox_checkpoint_rejects_wrapper_writes_and_retries_after_rollback() {
        let directory = tempfile::tempdir().unwrap();
        let db = selection_fixture(&directory);
        db.transaction(|c| {
            c.execute_batch(
                "CREATE TABLE opaque_checkpoints(key TEXT PRIMARY KEY,value TEXT);
                CREATE TABLE opaque_wrapper_ids(key TEXT PRIMARY KEY,value TEXT);
                INSERT INTO opaque_wrapper_ids VALUES ('id','first');",
            )?;
            Ok(())
        })
        .unwrap();
        const REPLACE: &str = "UPDATE opaque_wrapper_ids SET value=?1";
        db.read(|c| {
            c.prepare_cached(REPLACE)?.execute(["first"])?;
            Ok(())
        })
        .unwrap();
        let mut revision = db.main_write_stamp().unwrap();
        assert!(
            db.mailbox_checkpoint_transaction(&mut revision, |tx| {
                tx.execute(
                    "INSERT INTO opaque_checkpoints VALUES ('mailbox','cursor')",
                    [],
                )?;
                tx.prepare_cached(REPLACE)?.execute(["wrong"])?;
                Ok(())
            })
            .is_err()
        );
        db.read(|c| {
            assert_eq!(
                c.query_row("SELECT count(*) FROM opaque_checkpoints", [], |r| r
                    .get::<_, i64>(0))?,
                0
            );
            c.execute_batch(
                "CREATE TEMP TRIGGER remove_receipt AFTER INSERT ON opaque_checkpoints
                BEGIN DELETE FROM opaque_checkpoints; END",
            )?;
            Ok(())
        })
        .unwrap();
        assert!(
            db.mailbox_checkpoint_transaction(&mut revision, |tx| {
                tx.execute(
                    "INSERT INTO opaque_checkpoints VALUES ('mailbox','retry')",
                    [],
                )?;
                Ok(())
            })
            .is_err()
        );
        db.read(|c| {
            assert_eq!(
                c.query_row("SELECT value FROM opaque_wrapper_ids", [], |r| r
                    .get::<_, String>(0))?,
                "first"
            );
            c.execute_batch(
                "DROP TRIGGER remove_receipt;
                CREATE TEMP TABLE opaque_checkpoints(key TEXT, value TEXT)",
            )?;
            Ok(())
        })
        .unwrap();
        assert!(
            db.mailbox_checkpoint_transaction(&mut revision, |tx| {
                tx.execute(
                    "INSERT INTO opaque_checkpoints VALUES ('shadow','invalid')",
                    [],
                )?;
                Ok(())
            })
            .is_err()
        );
        db.mailbox_checkpoint_transaction(&mut revision, |tx| {
            tx.execute(
                "INSERT INTO main.opaque_checkpoints VALUES ('mailbox','retry')",
                [],
            )?;
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn transport_hint_work_has_a_closed_table_boundary_and_preserves_authority_fences() {
        let directory = tempfile::tempdir().unwrap();
        let db = selection_fixture(&directory);
        db.transaction(|c| {
            c.execute_batch("CREATE TABLE opaque_checkpoints(key TEXT PRIMARY KEY,value TEXT); CREATE TABLE opaque_wrapper_ids(key TEXT PRIMARY KEY,value TEXT); CREATE TABLE opaque_checkpoint_usage(bucket TEXT PRIMARY KEY,records INTEGER,bytes INTEGER); CREATE TABLE opaque_publication_prefixes(key TEXT PRIMARY KEY,value TEXT)")?;
            Ok(())
        }).unwrap();
        let before = db.work_hint_stamp().unwrap().unwrap();
        let raw = db.main_write_stamp().unwrap().unwrap();
        db.mailbox_checkpoint_transaction(&mut None, |c| {
            c.execute(
                "INSERT INTO opaque_checkpoints VALUES('mailbox','cursor')",
                [],
            )?;
            c.execute(
                "INSERT INTO opaque_publication_prefixes VALUES('mailbox','ranks')",
                [],
            )?;
            c.execute(
                "INSERT INTO opaque_checkpoint_usage VALUES('checkpoint',1,12)",
                [],
            )?;
            Ok(())
        })
        .unwrap();
        db.wrapper_mapping_transaction(&mut None, |c| {
            c.execute("INSERT INTO opaque_wrapper_ids VALUES('inner','outer')", [])?;
            Ok(())
        })
        .unwrap();
        assert!(!raw.unchanged_since(&db.main_write_stamp().unwrap().unwrap()));
        assert_eq!(db.work_hint_stamp().unwrap(), Some(before));
        // Neither closed purpose may acquire the other's table authority.
        assert!(
            db.selection_work_transaction(|c| {
                c.execute("DELETE FROM opaque_publication_prefixes", [])?;
                Ok(())
            })
            .is_err()
        );
        assert!(
            db.selection_work_transaction(|c| {
                c.execute("DELETE FROM opaque_checkpoints", [])?;
                Ok(())
            })
            .is_err()
        );
        assert!(
            db.mailbox_checkpoint_transaction(&mut None, |c| {
                c.execute(
                    "INSERT INTO participant_sync_progress VALUES(1,'forbidden')",
                    [],
                )?;
                Ok(())
            })
            .is_err()
        );
        // Cached SQL and trigger side effects retain the business-table fence.
        db.read(|c| {
            c.prepare_cached("UPDATE messages SET body=?1")?
                .execute([SECRET])?;
            Ok(())
        })
        .unwrap();
        assert!(
            db.mailbox_checkpoint_transaction(&mut None, |c| {
                c.execute("UPDATE opaque_checkpoints SET value='uncommitted'", [])?;
                c.prepare_cached("UPDATE messages SET body=?1")?
                    .execute(["forbidden"])?;
                Ok(())
            })
            .is_err()
        );
        assert_eq!(body(&db), SECRET);
        assert_eq!(
            db.read(|c| Ok(c
                .query_row("SELECT value FROM opaque_checkpoints", [], |r| r
                    .get::<_, String>(0))?))
                .unwrap(),
            "cursor"
        );
        db.transaction(|c| {
            c.execute_batch("CREATE TRIGGER hint_cannot_change_authority AFTER UPDATE ON opaque_checkpoints BEGIN UPDATE messages SET body='triggered'; END")?;
            Ok(())
        }).unwrap();
        assert!(
            db.mailbox_checkpoint_transaction(&mut None, |c| {
                c.execute("UPDATE opaque_checkpoints SET value='forbidden'", [])?;
                Ok(())
            })
            .is_err()
        );
        assert_eq!(body(&db), SECRET);
        let prior = db.work_hint_stamp().unwrap().unwrap();
        db.transaction(|c| {
            c.execute("UPDATE messages SET body='real change'", [])?;
            Ok(())
        })
        .unwrap();
        db.wrapper_mapping_transaction(&mut None, |c| {
            c.execute("DELETE FROM opaque_wrapper_ids", [])?;
            Ok(())
        })
        .unwrap();
        assert_ne!(db.work_hint_stamp().unwrap(), Some(prior));
        assert_eq!(body(&db), "real change");
    }
    #[test]
    fn wrapper_and_retention_writers_reject_cross_table_and_indirect_changes() {
        let directory = tempfile::tempdir().unwrap();
        let db = selection_fixture(&directory);
        db.transaction(|tx| {
            tx.execute_batch(
                "CREATE TABLE opaque_wrapper_ids(key TEXT PRIMARY KEY,value TEXT);
                 CREATE TABLE opaque_retained_hints(id INTEGER);
                 CREATE TABLE opaque_hint_owner(identity TEXT, records INTEGER, bytes INTEGER);
                 CREATE TABLE opaque_checkpoint_usage(bucket TEXT, records INTEGER, bytes INTEGER);
                 INSERT INTO opaque_wrapper_ids VALUES('target','before'),('other','unchanged');
                 INSERT INTO opaque_hint_owner VALUES('owner',0,0);
                 INSERT INTO opaque_checkpoint_usage VALUES('wrapper',0,0);",
            )?;
            Ok(())
        })
        .unwrap();
        let mut revision = db.main_write_stamp().unwrap();
        for sql in [
            "INSERT INTO opaque_retained_hints VALUES(1)",
            "UPDATE opaque_hint_owner SET bytes=1",
            "UPDATE opaque_wrapper_ids SET key='moved' WHERE key='target'",
            "UPDATE opaque_checkpoint_usage SET bucket='changed'",
            "UPDATE messages SET body='changed'",
        ] {
            assert!(
                db.wrapper_mapping_transaction(&mut revision, |tx| {
                    tx.prepare_cached(sql)?.execute([])?;
                    Ok(())
                })
                .is_err(),
                "{sql}"
            );
        }
        for sql in [
            "UPDATE opaque_wrapper_ids SET value='forbidden'",
            "DELETE FROM opaque_retained_hints",
            "UPDATE opaque_checkpoint_usage SET records=1",
            "UPDATE messages SET body='changed'",
        ] {
            assert!(
                db.retained_hint_transaction(&mut revision, |tx| {
                    tx.prepare_cached(sql)?.execute([])?;
                    Ok(())
                })
                .is_err(),
                "{sql}"
            );
        }
        db.transaction(|tx| {
            tx.execute_batch(
                "CREATE TRIGGER rewrite_another AFTER UPDATE ON opaque_wrapper_ids
                 BEGIN UPDATE opaque_wrapper_ids SET value='side effect' WHERE key='other'; END;
                 CREATE TEMP TRIGGER rewrite_retained AFTER INSERT ON main.opaque_retained_hints
                 BEGIN UPDATE opaque_wrapper_ids SET value='side effect' WHERE key='other'; END;",
            )?;
            Ok(())
        })
        .unwrap();
        assert!(
            db.wrapper_mapping_transaction(&mut revision, |tx| {
                tx.execute(
                    "UPDATE opaque_wrapper_ids SET value='after' WHERE key='target'",
                    [],
                )?;
                Ok(())
            })
            .is_err()
        );
        assert!(
            db.retained_hint_transaction(&mut revision, |tx| {
                tx.execute("INSERT INTO opaque_retained_hints VALUES(1)", [])?;
                Ok(())
            })
            .is_err()
        );
        db.transaction(|tx| {
            tx.execute_batch(
                "DROP TRIGGER rewrite_another;
                 DROP TRIGGER rewrite_retained;
                 CREATE TEMP TABLE opaque_wrapper_ids(key TEXT, value TEXT);
                 CREATE TEMP TABLE opaque_retained_hints(id INTEGER);",
            )?;
            Ok(())
        })
        .unwrap();
        assert!(
            db.wrapper_mapping_transaction(&mut revision, |tx| {
                tx.execute("INSERT INTO opaque_wrapper_ids VALUES('temp','shadow')", [])?;
                Ok(())
            })
            .is_err()
        );
        assert!(
            db.retained_hint_transaction(&mut revision, |tx| {
                tx.execute("INSERT INTO opaque_retained_hints VALUES(1)", [])?;
                Ok(())
            })
            .is_err()
        );
        db.read(|c| {
            let changed: i64 = c.query_row(
                "SELECT (SELECT count(*) FROM main.opaque_retained_hints)
                     + (SELECT count(*) FROM main.opaque_wrapper_ids WHERE value NOT IN ('before','unchanged'))",
                [], |row| row.get(0)
            )?;
            assert_eq!(changed, 0);
            Ok(())
        }).unwrap();
    }

    #[test]
    fn session_progress_has_a_private_temp_write_clock() {
        let directory = tempfile::tempdir().unwrap();
        let db = selection_fixture(&directory);
        db.transaction(|c| {
            c.execute_batch(
                "CREATE TABLE opaque_checkpoints(value INTEGER);
                 CREATE TEMP TABLE scratch(value INTEGER);
                 CREATE TEMP TABLE opaque_runtime_session_hints(value INTEGER);
                 CREATE TEMP TABLE opaque_runtime_session_usage(records INTEGER);
                 INSERT INTO opaque_runtime_session_hints VALUES(1);
                 INSERT INTO opaque_runtime_session_usage VALUES(1);",
            )?;
            Ok(())
        })
        .unwrap();
        let source = db.work_hint_stamp().unwrap().unwrap();
        let initial = db.session_progress_stamp().unwrap();
        const CHANGE: &str = "UPDATE temp.opaque_runtime_session_hints SET value=?1";
        db.session_progress_transaction(|c| {
            c.prepare_cached(CHANGE)?.execute([2])?;
            c.execute("UPDATE temp.opaque_runtime_session_usage SET records=2", [])?;
            Ok(())
        })
        .unwrap();
        let warm = db.session_progress_stamp().unwrap();
        assert_ne!(warm, initial);
        db.mailbox_checkpoint_transaction(&mut None, |c| {
            c.execute("INSERT INTO opaque_checkpoints VALUES(1)", [])?;
            Ok(())
        })
        .unwrap();
        db.session_progress_transaction(|c| {
            c.execute("DELETE FROM temp.opaque_runtime_session_hints WHERE 0", [])?;
            Ok(())
        })
        .unwrap();
        assert_eq!(db.session_progress_stamp(), Some(warm));
        assert_eq!(db.work_hint_stamp().unwrap(), Some(source));
        assert!(
            db.mailbox_checkpoint_transaction(&mut None, |c| {
                c.prepare_cached(CHANGE)?.execute([3])?;
                Ok(())
            })
            .is_err()
        );
        assert!(
            db.selection_work_transaction(|c| {
                c.execute("DELETE FROM temp.opaque_runtime_session_usage", [])?;
                Ok(())
            })
            .is_err()
        );
        for forbidden in ["DELETE FROM opaque_checkpoints", "DELETE FROM temp.scratch"] {
            assert!(
                db.session_progress_transaction(|c| {
                    c.execute(CHANGE, [4])?;
                    c.execute(forbidden, [])?;
                    Ok(())
                })
                .is_err()
            );
        }
        assert_eq!(db.session_progress_stamp(), Some(warm));
        db.transaction(|c| {
            c.execute_batch(
                "CREATE TEMP TRIGGER cross_clock AFTER UPDATE ON main.opaque_checkpoints
                 BEGIN DELETE FROM opaque_runtime_session_hints; END",
            )?;
            Ok(())
        })
        .unwrap();
        assert!(
            db.mailbox_checkpoint_transaction(&mut None, |c| {
                c.execute("UPDATE opaque_checkpoints SET value=2", [])?;
                Ok(())
            })
            .is_err()
        );
        let before = db.session_progress_stamp().unwrap();
        db.transaction(|c| {
            assert_eq!(
                c.query_row(
                    "SELECT value FROM temp.opaque_runtime_session_hints",
                    [],
                    |r| r.get::<_, i64>(0)
                )?,
                2
            );
            c.execute(CHANGE, [5])?;
            Ok(())
        })
        .unwrap();
        assert_ne!(db.session_progress_stamp(), Some(before));
    }

    #[test]
    fn retained_transport_hints_preserve_work_stamp_and_cannot_change_identity() {
        let directory = tempfile::tempdir().unwrap();
        let db = selection_fixture(&directory);
        db.transaction(|c| {
            c.execute_batch(
                "CREATE TABLE opaque_retained_hints(id INTEGER);
                 CREATE TABLE opaque_hint_owner(identity TEXT,records INTEGER,bytes INTEGER);
                 INSERT INTO opaque_hint_owner VALUES('original',0,0)",
            )?;
            Ok(())
        })
        .unwrap();
        let stamp = db.work_hint_stamp().unwrap();
        db.retained_hint_transaction(&mut None, |c| {
            c.execute("INSERT INTO opaque_retained_hints VALUES(1)", [])?;
            c.execute("UPDATE opaque_hint_owner SET records=1,bytes=64", [])?;
            Ok(())
        })
        .unwrap();
        assert_eq!(db.work_hint_stamp().unwrap(), stamp);
        assert!(
            db.retained_hint_transaction(&mut None, |c| {
                c.execute("UPDATE opaque_hint_owner SET identity='replacement'", [])?;
                Ok(())
            })
            .is_err()
        );
    }

    #[test]
    fn channel_scheduling_guard_preserves_business_owner_and_cross_purpose_fences() {
        let directory = tempfile::tempdir().unwrap();
        let db = selection_fixture(&directory);
        db.transaction(|c| {
            c.execute_batch("CREATE TABLE channel_runtime_work(channel TEXT PRIMARY KEY,opened INTEGER,reopening INTEGER); CREATE TABLE channel_runtime_owner(value INTEGER); INSERT INTO channel_runtime_owner VALUES(1)")?;
            Ok(())
        }).unwrap();
        let before = db.work_hint_stamp().unwrap();
        db.channel_scheduling_transaction(|c| {
            c.execute("INSERT INTO channel_runtime_work VALUES('a',1,0)", [])?;
            Ok(())
        })
        .unwrap();
        assert_eq!(db.work_hint_stamp().unwrap(), before);
        for sql in [
            "UPDATE channel_runtime_owner SET value=2",
            "INSERT INTO participant_sync_progress VALUES(1,'denied')",
            "CREATE TABLE forbidden(value INTEGER)",
        ] {
            assert!(
                db.channel_scheduling_transaction(|c| {
                    c.execute_batch(sql)?;
                    Ok(())
                })
                .is_err()
            );
        }
        assert!(
            db.selection_work_transaction(|c| {
                c.execute("DELETE FROM channel_runtime_work", [])?;
                Ok(())
            })
            .is_err()
        );
        assert!(
            db.mailbox_checkpoint_transaction(&mut None, |c| {
                c.execute("DELETE FROM channel_runtime_work", [])?;
                Ok(())
            })
            .is_err()
        );
        db.read(|c| {
            c.prepare_cached("UPDATE messages SET body=?1")?
                .execute([SECRET])?;
            Ok(())
        })
        .unwrap();
        assert!(
            db.channel_scheduling_transaction(|c| {
                c.execute("DELETE FROM channel_runtime_work", [])?;
                c.prepare_cached("UPDATE messages SET body=?1")?
                    .execute(["denied"])?;
                Ok(())
            })
            .is_err()
        );
        assert_eq!(body(&db), SECRET);
        assert_eq!(
            db.read(|c| Ok(
                c.query_row("SELECT count(*) FROM channel_runtime_work", [], |r| r
                    .get::<_, i64>(0))?
            ))
            .unwrap(),
            1
        );
        db.transaction(|c| { c.execute_batch("CREATE TRIGGER scheduling_cannot_mutate_owner AFTER DELETE ON channel_runtime_work BEGIN UPDATE channel_runtime_owner SET value=2; END")?; Ok(()) }).unwrap();
        assert!(
            db.channel_scheduling_transaction(|c| {
                c.execute("DELETE FROM channel_runtime_work", [])?;
                Ok(())
            })
            .is_err()
        );
        let prior = db.work_hint_stamp().unwrap();
        db.transaction(|c| {
            c.execute("UPDATE channel_runtime_owner SET value=3", [])?;
            Ok(())
        })
        .unwrap();
        db.channel_scheduling_transaction(|_| Ok(())).unwrap();
        assert_ne!(db.work_hint_stamp().unwrap(), prior);
    }

    #[test]
    fn media_locator_guard_preserves_source_wakes_and_rejects_unrelated_writes() {
        let directory = tempfile::tempdir().unwrap();
        let db = selection_fixture(&directory);
        db.transaction(|c| {
            c.execute_batch(
                "CREATE TABLE media_namespaces(id INTEGER PRIMARY KEY,owner TEXT,entries INTEGER,revision INTEGER);
                 INSERT INTO media_namespaces VALUES(1,'owner',0,0);
                 CREATE TABLE media_files(id INTEGER PRIMARY KEY,legacy INTEGER);
                 CREATE TRIGGER mutate AFTER INSERT ON media_files
                 BEGIN UPDATE media_namespaces SET revision=100; END;
                 CREATE TEMP TABLE unrelated(id INTEGER);",
            )?;
            c.prepare_cached("UPDATE messages SET body=?1")?.execute([SECRET])?;
            Ok(())
        }).unwrap();
        let baseline = db.work_hint_stamp().unwrap().unwrap();
        let epoch = db.source_epoch();
        let changes = db.subscribe_source_changes();
        for sql in [
            "INSERT INTO media_files VALUES(1,0)",
            "UPDATE media_namespaces SET owner='other'",
            "DELETE FROM media_namespaces",
            "INSERT INTO participant_sync_progress VALUES(1,'forbidden')",
            "INSERT INTO temp.unrelated VALUES(1)",
        ] {
            assert!(
                db.media_locator_transaction(|c| {
                    c.execute("UPDATE media_namespaces SET entries=1", [])?;
                    c.execute(sql, [])?;
                    Ok(())
                })
                .is_err(),
                "{sql}"
            );
        }
        assert!(
            db.media_locator_transaction(|c| {
                c.prepare_cached("UPDATE messages SET body=?1")?
                    .execute(["forbidden"])?;
                Ok(())
            })
            .is_err()
        );
        assert_eq!(body(&db), SECRET);
        assert!(!changes.has_changed().unwrap());
        assert_eq!(db.source_epoch(), epoch);
        db.media_locator_transaction(|c| {
            assert_eq!(
                c.execute(
                    "UPDATE media_namespaces SET revision=1 WHERE entries=0 AND revision=0",
                    []
                )?,
                1
            );
            Ok(())
        })
        .unwrap();
        assert!(changes.has_changed().unwrap());
        assert_eq!(db.source_epoch(), epoch + 1);
        assert_eq!(db.work_hint_stamp().unwrap(), Some(baseline));
        // A subsequent locator update cannot absorb a preceding business change.
        db.transaction(|c| {
            c.execute("UPDATE messages SET body='changed'", [])?;
            Ok(())
        })
        .unwrap();
        db.media_locator_transaction(|c| {
            c.execute("UPDATE media_namespaces SET revision=2", [])?;
            Ok(())
        })
        .unwrap();
        assert_ne!(db.work_hint_stamp().unwrap(), Some(baseline));
    }

    #[test]
    fn reaction_query_guard_rejects_cached_and_indirect_source_writes() {
        let directory = tempfile::tempdir().unwrap();
        let db = selection_fixture(&directory);
        db.transaction(|c| {
            c.execute_batch(
                "CREATE TABLE reaction_query_state(id INTEGER PRIMARY KEY);
                CREATE TRIGGER leak AFTER INSERT ON reaction_query_state
                BEGIN UPDATE messages SET body='triggered'; END",
            )?;
            c.prepare_cached("UPDATE messages SET body=?1")?
                .execute([SECRET])?;
            Ok(())
        })
        .unwrap();
        let changes = db.subscribe_source_changes();
        for sql in [
            "INSERT INTO reaction_query_state VALUES(1)",
            "INSERT INTO participant_sync_progress VALUES(1,'forbidden')",
        ] {
            assert!(
                db.reaction_query_transaction(|c| {
                    c.execute(sql, [])?;
                    Ok(())
                })
                .is_err()
            );
        }
        assert!(
            db.reaction_query_transaction(|c| {
                c.prepare_cached("UPDATE messages SET body=?1")?
                    .execute(["forbidden"])?;
                Ok(())
            })
            .is_err()
        );
        assert_eq!(body(&db), SECRET);
        assert!(!changes.has_changed().unwrap());
        db.transaction(|c| {
            c.execute("UPDATE messages SET body='restored'", [])?;
            Ok(())
        })
        .unwrap();
        assert!(changes.has_changed().unwrap());
        assert_eq!(body(&db), "restored");
    }

    #[test]
    fn selection_work_guard_rejects_cached_business_writes_and_trigger_side_effects() {
        let directory = tempfile::tempdir().unwrap();
        let db = selection_fixture(&directory);
        // Warm the exact SQL before installing the guard: statement caches must
        // not bypass table ownership when SQLite reparses under authorization.
        db.read(|c| {
            c.prepare_cached("UPDATE messages SET body=?1")?
                .execute([SECRET])?;
            Ok(())
        })
        .unwrap();
        assert!(
            db.selection_work_transaction(|c| {
                c.execute(
                    "INSERT INTO participant_sync_progress VALUES(1,'uncommitted')",
                    [],
                )?;
                c.prepare_cached("UPDATE messages SET body=?1")?
                    .execute(["forbidden"])?;
                Ok(())
            })
            .is_err()
        );
        assert_eq!(body(&db), SECRET);
        assert_eq!(
            db.read(|c| Ok(c.query_row(
                "SELECT count(*) FROM participant_sync_progress",
                [],
                |r| r.get::<_, i64>(0)
            )?))
            .unwrap(),
            0,
            "the whole mixed transaction must roll back"
        );
        db.transaction(|c| {
            c.execute_batch("INSERT INTO participant_sync_progress VALUES(1,'original'); CREATE TRIGGER query_cannot_change_authority AFTER UPDATE ON participant_sync_progress BEGIN UPDATE messages SET body='triggered'; END")?;
            Ok(())
        }).unwrap();
        assert!(
            db.selection_work_transaction(|c| {
                c.execute(
                    "UPDATE participant_sync_progress SET context='forbidden'",
                    [],
                )?;
                Ok(())
            })
            .is_err()
        );
        assert_eq!(body(&db), SECRET);
        // Ordinary business authority is restored after both failures.
        db.transaction(|c| {
            c.execute("UPDATE participant_sync_progress SET context='allowed'", [])?;
            Ok(())
        })
        .unwrap();
        assert_eq!(body(&db), "triggered");
        assert!(db.work_hint_stamp().is_ok());
    }
    #[test]
    fn failed_selection_slice_keeps_rollback_and_restores_default_authority() {
        let directory = tempfile::tempdir().unwrap();
        let db = selection_fixture(&directory);
        assert!(matches!(
            db.selection_work_transaction::<()>(|c| {
                c.execute(
                    "INSERT INTO participant_sync_progress VALUES(1,'uncommitted')",
                    [],
                )?;
                Err(LogError::InvalidPageBudget)
            }),
            Err(LogError::InvalidPageBudget)
        ));
        assert_eq!(
            db.read(|c| Ok(c.query_row(
                "SELECT count(*) FROM participant_sync_progress",
                [],
                |r| r.get::<_, i64>(0)
            )?))
            .unwrap(),
            0
        );
        db.transaction(|c| {
            c.execute("UPDATE messages SET body='after rollback'", [])?;
            Ok(())
        })
        .unwrap();
        assert_eq!(body(&db), "after rollback");
    }

    #[test]
    fn main_data_version_ignores_temp_and_reads_but_detects_owner_commits() {
        let directory = tempfile::tempdir().unwrap();
        let db = create(&directory.path().join("profile.db"));
        let before = db.main_data_version().unwrap().unwrap();
        let stamp = db.main_write_stamp().unwrap().unwrap();
        let commits = db.successful_write_commits();
        assert_eq!(body(&db), SECRET);
        assert_eq!(db.main_data_version().unwrap(), Some(before));
        assert_eq!(db.successful_write_commits(), commits);
        db.transaction(|connection| {
            connection.execute_batch("CREATE TEMP TABLE version_probe(value INTEGER); INSERT INTO version_probe VALUES(1),(2),(3)")?;
            Ok(())
        }).unwrap();
        assert_eq!(db.main_data_version().unwrap(), Some(before));
        assert!(stamp.unchanged_since(&db.main_write_stamp().unwrap().unwrap()));
        for sql in [
            "UPDATE messages SET body=body WHERE 0",
            "UPDATE version_probe SET value=value+1; UPDATE messages SET body=body WHERE 0",
        ] {
            db.transaction(|connection| {
                connection.execute_batch(sql)?;
                Ok(())
            })
            .unwrap();
            assert!(
                stamp.unchanged_since(&db.main_write_stamp().unwrap().unwrap()),
                "no-op MAIN and unrelated TEMP work must not invalidate unchanged data: {sql}"
            );
        }
        assert_ne!(
            db.main_data_version().unwrap(),
            Some(before),
            "raw MAIN versions advance even without changed pages"
        );
        // An indexed same-value UPDATE can really dirty index pages. Keep
        // conservative invalidation rather than treating SQL text as no-op evidence.
        db.transaction(|connection| {
            connection.execute("UPDATE messages SET body=body", [])?;
            Ok(())
        })
        .unwrap();
        assert!(!stamp.unchanged_since(&db.main_write_stamp().unwrap().unwrap()));
        let stamp = db.main_write_stamp().unwrap().unwrap();
        db.transaction(|connection| {
            connection.execute("UPDATE messages SET body='changed'", [])?;
            Ok(())
        })
        .unwrap();
        assert_ne!(db.main_data_version().unwrap(), Some(before));
        assert_eq!(body(&db), "changed");
        assert!(!stamp.unchanged_since(&db.main_write_stamp().unwrap().unwrap()));
        db.faulted.store(true, Ordering::Release);
        assert!(
            db.main_data_version().is_err() && db.main_write_stamp().is_err(),
            "a hint read cannot bypass the database fault fence"
        );
    }
    #[test]
    fn source_notifications_exclude_reads_rollbacks_and_derived_work() {
        let root = tempfile::tempdir().unwrap();
        let db = selection_fixture(&root);
        let mut changes = db.subscribe_source_changes();
        let before = db.source_epoch();
        let committed = db.read(|c| db.committed_source_on(c)).unwrap().unwrap();
        db.read(|c| Ok(c.query_row("SELECT count(*) FROM messages", [], |r| r.get::<_, i64>(0))?))
            .unwrap();
        db.transaction(|_| Ok(())).unwrap();
        let failed: Result<(), LogError> = db.transaction(|tx| {
            tx.execute("INSERT INTO messages VALUES ('rolled back')", [])?;
            Err(LogError::StaleCursor)
        });
        assert!(failed.is_err());
        db.selection_work_transaction(|tx| {
            tx.execute(
                "INSERT INTO participant_sync_progress VALUES (1,'selection')",
                [],
            )?;
            Ok(())
        })
        .unwrap();
        assert!(!changes.has_changed().unwrap());
        assert_eq!(db.with_source_epoch(before, || "current"), Some("current"));
        assert!(!db.source_advanced_since(committed));
        assert!(db.unchanged_source_for_wake(committed));
        db.transaction(|tx| {
            tx.execute("INSERT INTO messages VALUES ('committed')", [])?;
            assert_eq!(db.with_source_epoch(before, || "stale"), None);
            assert!(!db.unchanged_source_for_wake(committed));
            Ok(())
        })
        .unwrap();
        assert!(db.source_advanced_since(committed));
        assert!(!db.unchanged_source_for_wake(committed));
        assert_eq!(db.with_source_epoch(before, || "stale"), None);
        assert_eq!(
            db.with_source_epoch(db.source_epoch(), || "current"),
            Some("current")
        );
        assert!(changes.has_changed().unwrap());
        let _ = *changes.borrow_and_update();
        let committed = db.read(|c| db.committed_source_on(c)).unwrap().unwrap();
        db.read(|c| {
            c.execute("UPDATE messages SET body='read closure write'", [])?;
            Ok(())
        })
        .unwrap();
        assert!(changes.has_changed().unwrap());
        assert!(!db.unchanged_source_for_wake(committed));
        let committed = db.read(|c| db.committed_source_on(c)).unwrap().unwrap();
        db.faulted.store(true, Ordering::Release);
        assert!(!db.unchanged_source_for_wake(committed));
    }

    #[test]
    fn write_commit_observation_excludes_reads_and_rollbacks() {
        let root = tempfile::tempdir().unwrap();
        let db = create(&root.path().join("profile.db"));
        let before = db.successful_write_commits();
        db.transaction(|tx| {
            let _: i64 = tx.query_row("SELECT count(*) FROM messages", [], |r| r.get(0))?;
            Ok(())
        })
        .unwrap();
        let failed: Result<(), LogError> = db.transaction(|tx| {
            tx.execute("INSERT INTO messages VALUES ('rolled back')", [])?;
            Err(LogError::StaleCursor)
        });
        assert!(matches!(failed, Err(LogError::StaleCursor)));
        assert_eq!(db.successful_write_commits(), before);
        db.transaction(|tx| {
            tx.execute("INSERT INTO messages VALUES ('one')", [])?;
            tx.execute("INSERT INTO messages VALUES ('two')", [])?;
            Ok(())
        })
        .unwrap();
        assert_eq!(db.successful_write_commits(), before + 1);
    }

    #[test]
    fn opt_in_write_observation_excludes_reads_rollbacks_and_private_values() {
        let root = tempfile::tempdir().unwrap();
        let mut db = create(&root.path().join("profile.db"));
        db.write_observer = Some(Mutex::new(observation::Observer::new(
            std::time::Instant::now(),
        )));
        db.transaction(|tx| {
            let _: i64 = tx.query_row("SELECT count(*) FROM messages", [], |r| r.get(0))?;
            Ok(())
        })
        .unwrap();
        let failed: Result<(), LogError> = db.transaction(|tx| {
            tx.execute("INSERT INTO messages VALUES (?1)", [SECRET])?;
            Err(LogError::StaleCursor)
        });
        assert!(matches!(failed, Err(LogError::StaleCursor)));
        assert_eq!(
            db.write_observer.as_ref().unwrap().lock().unwrap().totals(),
            (0, 0)
        );
        db.transaction(|tx| {
            tx.execute("INSERT INTO messages VALUES (?1)", [SECRET])?;
            tx.execute("INSERT INTO messages VALUES (?1)", [PASSWORD])?;
            Ok(())
        })
        .unwrap();
        let mut observed = db.write_observer.as_ref().unwrap().lock().unwrap();
        assert_eq!(observed.totals(), (1, 2));
        let output = observed.snapshot_for_test().to_string();
        assert!(output.contains("database.rs:"));
        assert!(!output.contains(SECRET));
        assert!(!output.contains(PASSWORD));
    }

    #[test]
    fn contended_observation_does_not_block_a_durable_transaction() {
        let root = tempfile::tempdir().unwrap();
        let mut db = create(&root.path().join("profile.db"));
        db.write_observer = Some(Mutex::new(observation::Observer::new(
            std::time::Instant::now(),
        )));
        let db = std::sync::Arc::new(db);
        let observer = db.write_observer.as_ref().unwrap().lock().unwrap();
        let (send, receive) = std::sync::mpsc::channel();
        let worker = db.clone();
        let task = std::thread::spawn(move || {
            let result = worker.transaction(|tx| {
                tx.execute("INSERT INTO messages VALUES ('new')", [])?;
                Ok(())
            });
            send.send(result.is_ok()).unwrap();
        });
        let result = receive.recv_timeout(Duration::from_secs(1));
        drop(observer);
        task.join().unwrap();
        assert_eq!(result, Ok(true));
        assert_eq!(
            db.read(|c| Ok(
                c.query_row("SELECT count(*) FROM messages", [], |r| r.get::<_, i64>(0))?
            ))
            .unwrap(),
            2
        );
    }

    #[test]
    fn fresh_and_warm_database_require_incremental_vacuum() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("profile.db");
        let db = create(&path);
        assert_eq!(
            db.read(|c| Ok(c.pragma_query_value(None, "auto_vacuum", |r| r.get::<_, i64>(0))?))
                .unwrap(),
            2
        );
        assert!(root.path().join("profile.db-wal").exists());
        drop(db);
        let db = EncryptedDatabase::open(&path, PASSWORD, BINDING).unwrap();
        assert_eq!(body(&db), SECRET);
        assert_eq!(
            db.read(|c| Ok(c.pragma_query_value(None, "auto_vacuum", |r| r.get::<_, i64>(0))?))
                .unwrap(),
            2
        );
    }

    #[test]
    fn warm_nonincremental_authority_is_rejected_without_repair() {
        for mode in [0, 1] {
            let root = tempfile::tempdir().unwrap();
            let path = root.path().join("profile.db");
            let db = create(&path);
            // Fixture conversion only: production warm open must never VACUUM.
            db.read(|c| {
                c.pragma_update(None, "auto_vacuum", mode)?;
                c.execute_batch("VACUUM")?;
                assert_eq!(
                    c.pragma_query_value(None, "auto_vacuum", |r| r.get::<_, i64>(0))?,
                    mode
                );
                Ok(())
            })
            .unwrap();
            db.checkpoint_and_close().unwrap();
            let bytes = fs::read(&path).unwrap();
            let result = EncryptedDatabase::open(&path, PASSWORD, BINDING);
            assert!(result.is_err(), "accepted unsupported vacuum mode {mode}");
            assert_eq!(fs::read(&path).unwrap(), bytes);
        }
    }

    fn free_body_pages(db: &EncryptedDatabase) {
        db.transaction(|c| {
            c.execute_batch("CREATE TABLE disposable(body BLOB NOT NULL)")?;
            for _ in 0..48 {
                c.execute("INSERT INTO disposable VALUES(zeroblob(8192))", [])?;
            }
            c.execute("INSERT INTO disposable VALUES(zeroblob(2097152))", [])?;
            c.execute("DELETE FROM disposable", [])?;
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn physical_reclamation_drives_multiple_rows_and_continues_after_reopen() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("profile.db");
        let db = create(&path);
        free_body_pages(&db);
        let before = db.physical_stats().unwrap();
        assert!(before.freelist_count > 128);
        for pages in [1, 8, 64] {
            let started = std::time::Instant::now();
            let progress = db
                .reclaim_pages(PhysicalReclaimBudget::new(pages).unwrap())
                .unwrap();
            let elapsed = started.elapsed();
            let vm_steps = observations::VACUUM_VM_STEPS.with(|v| v.get());
            assert_eq!(progress.yielded_steps, pages);
            assert_eq!(
                progress.before.freelist_count - progress.after.freelist_count,
                u64::from(pages)
            );
            assert!(progress.after.page_count < progress.before.page_count);
            assert_eq!(body(&db), SECRET);
            println!(
                "pages={pages}, elapsed={elapsed:?}, vm_steps={vm_steps}, progress={progress:?}"
            );
            assert!(vm_steps > i32::try_from(pages).unwrap());
        }
        let continuation = db.physical_stats().unwrap();
        drop(db);
        let db = EncryptedDatabase::open(&path, PASSWORD, BINDING).unwrap();
        assert_eq!(db.physical_stats().unwrap(), continuation);
        let resumed = db.reclaim_pages(PhysicalReclaimBudget::default()).unwrap();
        assert_eq!(resumed.yielded_steps, 64);
        assert_eq!(body(&db), SECRET);
        db.read(|c| {
            assert!(
                c.query_row("PRAGMA foreign_key_check", [], |_| Ok(()))
                    .optional()?
                    .is_none()
            );
            Ok(())
        })
        .unwrap();
        for entry in [path.clone(), root.path().join("profile.db-wal")] {
            let bytes = fs::read(&entry).unwrap();
            assert!(!bytes.windows(SECRET.len()).any(|w| w == SECRET.as_bytes()));
            println!(
                "{}: {} bytes",
                entry.file_name().unwrap().to_string_lossy(),
                bytes.len()
            );
        }
    }

    #[test]
    fn physical_busy_operation_preserves_source_and_retries_without_fault() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("profile.db");
        let db = create(&path);
        free_body_pages(&db);
        let before = db.physical_stats().unwrap();
        let contender = EncryptedDatabase::open(&path, PASSWORD, BINDING).unwrap();
        contender
            .read(|c| {
                c.execute_batch("BEGIN IMMEDIATE")?;
                Ok(())
            })
            .unwrap();
        db.read(|c| {
            c.busy_timeout(Duration::ZERO)?;
            Ok(())
        })
        .unwrap();
        let error = db
            .reclaim_pages(PhysicalReclaimBudget::default())
            .unwrap_err();
        assert!(
            database_busy(&error),
            "actual driver contention must retain source: {error}"
        );
        assert!(!db.requires_reopen());
        assert_eq!(db.physical_stats().unwrap(), before);
        contender
            .read(|c| {
                c.execute_batch("ROLLBACK")?;
                Ok(())
            })
            .unwrap();
        assert_eq!(
            db.reclaim_pages(PhysicalReclaimBudget::default())
                .unwrap()
                .yielded_steps,
            64
        );
    }

    #[test]
    fn passive_checkpoint_distinguishes_no_wal_and_partial_reader_progress() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("profile.db");
        let db = create(&path);
        db.checkpoint().unwrap();
        db.read(|c| {
            c.pragma_update(None, "journal_mode", "DELETE")?;
            Ok(())
        })
        .unwrap();
        assert_eq!(
            db.passive_checkpoint().unwrap(),
            PassiveCheckpointProgress::NoWal
        );
        db.read(|c| {
            c.pragma_update(None, "journal_mode", "WAL")?;
            Ok(())
        })
        .unwrap();
        let reader = EncryptedDatabase::open(&path, PASSWORD, BINDING).unwrap();
        reader
            .read(|c| {
                c.execute_batch("BEGIN")?;
                Ok(())
            })
            .unwrap();
        assert_eq!(body(&reader), SECRET);
        db.transaction(|c| {
            c.execute("INSERT INTO messages VALUES('pending')", [])?;
            Ok(())
        })
        .unwrap();
        let partial = db.passive_checkpoint().unwrap();
        assert!(
            !partial.complete(),
            "busy flag zero must not hide reader-pinned frames: {partial:?}"
        );
        reader
            .read(|c| {
                c.execute_batch("ROLLBACK")?;
                Ok(())
            })
            .unwrap();
        assert!(db.passive_checkpoint().unwrap().complete());
    }

    #[test]
    fn wal_reclamation_does_not_promise_immediate_main_file_shrink() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("profile.db");
        let db = create(&path);
        free_body_pages(&db);
        db.checkpoint().unwrap();
        let reader = EncryptedDatabase::open(&path, PASSWORD, BINDING).unwrap();
        reader
            .read(|c| {
                c.execute_batch("BEGIN")?;
                Ok(())
            })
            .unwrap();
        assert_eq!(body(&reader), SECRET);
        let main_before = fs::metadata(&path).unwrap().len();
        let progress = db.reclaim_pages(PhysicalReclaimBudget::default()).unwrap();
        assert_eq!(progress.yielded_steps, 64);
        assert!(progress.after.page_count < progress.before.page_count);
        assert_eq!(fs::metadata(&path).unwrap().len(), main_before);
        let wal = fs::metadata(root.path().join("profile.db-wal"))
            .unwrap()
            .len();
        assert!(wal > 0);
        db.read(|c| {
            c.busy_timeout(Duration::ZERO)?;
            Ok(())
        })
        .unwrap();
        assert!(database_busy(&db.checkpoint().unwrap_err()));
        assert_eq!(body(&reader), SECRET);
        println!(
            "pinned reader: SQL pages {} -> {}; main unchanged {main_before} bytes, WAL {wal} bytes",
            progress.before.page_count, progress.after.page_count
        );
        reader
            .read(|c| {
                c.execute_batch("ROLLBACK")?;
                Ok(())
            })
            .unwrap();
        drop(reader);
        drop(db);
        let reopened = EncryptedDatabase::open(&path, PASSWORD, BINDING).unwrap();
        assert_eq!(reopened.physical_stats().unwrap(), progress.after);
        assert_eq!(body(&reopened), SECRET);
    }

    #[test]
    fn incremental_vacuum_late_interrupt_is_not_false_committed_progress() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("profile.db");
        let db = create(&path);
        free_body_pages(&db);
        let before = db.physical_stats().unwrap();
        observations::INTERRUPT_AFTER.with(|n| n.set(Some(1)));
        let error = db
            .reclaim_pages(PhysicalReclaimBudget::new(8).unwrap())
            .unwrap_err();
        let mut cause: Option<&(dyn std::error::Error + 'static)> = Some(&error);
        let mut interrupted = false;
        while let Some(error) = cause {
            if let Some(driver) = error.downcast_ref::<rusqlite::Error>() {
                interrupted |=
                    driver.sqlite_error_code() == Some(rusqlite::ErrorCode::OperationInterrupted);
            }
            cause = error.source();
        }
        assert!(
            interrupted,
            "late SQLITE_INTERRUPT must retain source: {error}"
        );
        // SQLite rolls back interrupted write transactions. The owner's failed
        // explicit rollback still faults the handle and preserves both causes.
        assert!(db.requires_reopen());
        drop(db);
        let reopened = EncryptedDatabase::open(&path, PASSWORD, BINDING).unwrap();
        assert_eq!(reopened.physical_stats().unwrap(), before);
        assert_eq!(body(&reopened), SECRET);
        assert_eq!(
            reopened
                .reclaim_pages(PhysicalReclaimBudget::new(8).unwrap())
                .unwrap()
                .yielded_steps,
            8
        );
    }

    #[test]
    fn incremental_vacuum_commit_failure_uses_existing_fault_boundary() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("profile.db");
        let db = create(&path);
        free_body_pages(&db);
        let result = db.transaction(|c| {
            let progress = reclaim_pages_on(c, PhysicalReclaimBudget::new(8)?)?;
            assert_eq!(progress.yielded_steps, 8);
            c.execute_batch("COMMIT")?;
            Ok(progress)
        });
        assert!(
            result.is_err(),
            "owner COMMIT failure cannot return successful progress"
        );
        assert!(db.requires_reopen());
        drop(db);
        assert_eq!(
            body(&EncryptedDatabase::open(&path, PASSWORD, BINDING).unwrap()),
            SECRET
        );
    }

    #[test]
    fn physical_budget_rejects_zero_and_excess_and_idle_does_no_vacuum() {
        assert!(PhysicalReclaimBudget::new(0).is_err());
        assert!(PhysicalReclaimBudget::new(65).is_err());
        let root = tempfile::tempdir().unwrap();
        let db = create(&root.path().join("profile.db"));
        let before = db.physical_stats().unwrap();
        assert_eq!(before.freelist_count, 0);
        let changes = db.read(|c| Ok(c.total_changes())).unwrap();
        observations::VACUUM_STATEMENTS.with(|n| n.set(0));
        let progress = db.reclaim_pages(PhysicalReclaimBudget::default()).unwrap();
        assert_eq!(progress.yielded_steps, 0);
        assert_eq!(progress.before, before);
        assert_eq!(progress.after, before);
        assert_eq!(db.read(|c| Ok(c.total_changes())).unwrap(), changes);
        assert_eq!(observations::VACUUM_STATEMENTS.with(|n| n.get()), 0);
    }

    #[test]
    fn checked_close_preserves_encrypted_wal_rows_after_relocation() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("profile.db");
        let db = create(&path);
        assert!(
            fs::metadata(dir.path().join("profile.db-wal"))
                .unwrap()
                .len()
                > 0
        );
        db.checkpoint_and_close().unwrap();
        let relocated = dir.path().join("relocated.db");
        fs::rename(&path, &relocated).unwrap();
        let reopened = EncryptedDatabase::open(&relocated, PASSWORD, BINDING).unwrap();
        assert_eq!(body(&reopened), SECRET);
        reopened.checkpoint_and_close().unwrap();
    }
    #[test]
    fn checked_close_refuses_reader_snapshot_and_preserves_sqlite_source() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("profile.db");
        let db = create(&path);
        let reader = EncryptedDatabase::open(&path, PASSWORD, BINDING).unwrap();
        reader
            .read(|c| {
                c.execute_batch("BEGIN")?;
                Ok(())
            })
            .unwrap();
        assert_eq!(body(&reader), SECRET);
        db.transaction(|tx| {
            tx.execute("INSERT INTO messages VALUES ('new committed row')", [])?;
            Ok(())
        })
        .unwrap();
        db.read(|c| {
            c.busy_timeout(Duration::ZERO)?;
            Ok(())
        })
        .unwrap();
        let error = db.checkpoint_and_close().unwrap_err();
        let mut source: Option<&(dyn std::error::Error + 'static)> = Some(&error);
        let mut busy = false;
        while let Some(error) = source {
            if let Some(error) = error.downcast_ref::<rusqlite::Error>() {
                busy = error.sqlite_error_code() == Some(rusqlite::ErrorCode::DatabaseBusy);
            }
            source = error.source();
        }
        assert!(
            busy,
            "checkpoint must retain a typed SQLite busy source: {error}"
        );
        assert!(path.exists());
        assert!(dir.path().join("profile.db-wal").exists());
        reader
            .read(|c| {
                c.execute_batch("ROLLBACK")?;
                Ok(())
            })
            .unwrap();
        reader.checkpoint_and_close().unwrap();
        let reopened = EncryptedDatabase::open(&path, PASSWORD, BINDING).unwrap();
        assert_eq!(
            reopened
                .read(|c| Ok(
                    c.query_row("SELECT count(*) FROM messages", [], |r| r.get::<_, i64>(0))?
                ))
                .unwrap(),
            2
        );
    }
    #[test]
    fn checked_close_preserves_checkpoint_driver_error_source() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("profile.db");
        let db = create(&path);
        db.read(|c| {
            c.execute_batch("BEGIN IMMEDIATE; UPDATE messages SET body = body")?;
            Ok(())
        })
        .unwrap();
        let error = db.checkpoint_and_close().unwrap_err();
        let mut source: Option<&(dyn std::error::Error + 'static)> = Some(&error);
        let mut locked = false;
        while let Some(error) = source {
            if let Some(error) = error.downcast_ref::<rusqlite::Error>() {
                locked = error.sqlite_error_code() == Some(rusqlite::ErrorCode::DatabaseLocked);
            }
            source = error.source();
        }
        assert!(
            locked,
            "checkpoint must retain its actual driver error: {error}"
        );
        assert_eq!(
            body(&EncryptedDatabase::open(&path, PASSWORD, BINDING).unwrap()),
            SECRET
        );
    }

    #[test]
    fn checked_close_refuses_faulted_and_poisoned_handles() {
        let dir = tempfile::tempdir().unwrap();
        let db = create(&dir.path().join("faulted.db"));
        db.faulted.store(true, Ordering::Release);
        assert!(db.checkpoint_and_close().is_err());
        let db = create(&dir.path().join("poisoned.db"));
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = db.connection.lock().unwrap();
            panic!("poison connection");
        }));
        assert!(db.checkpoint_and_close().is_err());
    }
    #[test]
    fn encrypted_roundtrip_cipher_and_wal() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("profile.db");
        let db = create(&path);
        db.read(|c| {
            let cipher: String = c
                .query_row("PRAGMA cipher_version", [], |r| r.get(0))
                .unwrap();
            assert!(!cipher.is_empty());
            let provider: String = c
                .query_row("PRAGMA cipher_provider", [], |r| r.get(0))
                .unwrap();
            assert_eq!(provider, "openssl");
            let kdf: String = c
                .query_row("PRAGMA cipher_kdf_algorithm", [], |r| r.get(0))
                .unwrap();
            assert_eq!(kdf, "PBKDF2_HMAC_SHA512");
            println!("SQLCipher {cipher}; crypto provider {provider}; KDF {kdf}");
            Ok(())
        })
        .unwrap();
        for path in [&path, &dir.path().join("profile.db-wal")] {
            let bytes = fs::read(path).unwrap();
            assert!(!bytes.windows(SECRET.len()).any(|w| w == SECRET.as_bytes()));
            assert!(!bytes.starts_with(b"SQLite format 3"));
        }
        drop(db);
        assert_eq!(
            body(&EncryptedDatabase::open(&path, PASSWORD, BINDING).unwrap()),
            SECRET
        );
    }
    #[test]
    fn wrong_key_binding_and_newer_schema_preserve_data() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("profile.db");
        drop(create(&path));
        assert!(EncryptedDatabase::open(&path, "wrong", BINDING).is_err());
        assert!(EncryptedDatabase::open(&path, PASSWORD, b"other owner").is_err());
        let db = EncryptedDatabase::open(&path, PASSWORD, BINDING).unwrap();
        assert_eq!(body(&db), SECRET);
        db.read(|c| {
            c.pragma_update(None, "user_version", 2).unwrap();
            Ok(())
        })
        .unwrap();
        drop(db);
        let original = fs::read(&path).unwrap();
        assert!(EncryptedDatabase::open(&path, PASSWORD, BINDING).is_err());
        assert_eq!(fs::read(&path).unwrap(), original);
    }
    #[test]
    fn failed_transaction_rolls_back_and_remains_usable() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("profile.db");
        let db = create(&path);
        let result: Result<(), LogError> = db.transaction(|tx| {
            tx.execute("UPDATE messages SET body = 'discarded'", [])
                .unwrap();
            Err(LogError::CorruptFile("caller rejected write".into()))
        });
        assert!(result.is_err());
        assert_eq!(body(&db), SECRET);
        db.transaction(|tx| {
            tx.execute("UPDATE messages SET body = ?1", [SECRET])?;
            Ok(())
        })
        .unwrap();
        drop(db);
        assert_eq!(
            body(&EncryptedDatabase::open(&path, PASSWORD, BINDING).unwrap()),
            SECRET
        );
    }
    #[test]
    fn disposable_selection_scratch_has_file_backing_and_bounded_page_cache() {
        let directory = tempfile::tempdir().unwrap();
        let db = create(&directory.path().join("profile.db"));
        db.read(|connection| {
            let temporary: i64 =
                connection.pragma_query_value(None, "temp_store", |row| row.get(0))?;
            assert_eq!(
                temporary, 2,
                "opaque session hints and other TEMP owners must remain memory-only"
            );
            let main: String = connection.query_row(
                "SELECT file FROM pragma_database_list WHERE name='main'",
                [],
                |row| row.get(0),
            )?;
            let scratch: String = connection.query_row(
                "SELECT file FROM pragma_database_list WHERE name='participant_work'",
                [],
                |row| row.get(0),
            )?;
            assert_eq!(
                scratch, "",
                "the native temporary pager has an unnamed attached file"
            );
            assert!(
                !main.is_empty(),
                "durable MAIN must retain its original named backing"
            );
            let cache: i64 =
                connection.query_row("PRAGMA participant_work.cache_size", [], |row| row.get(0))?;
            assert_eq!(
                cache, -8192,
                "attached scratch page cache has an explicit 8 MiB target"
            );
            connection.execute_batch("PRAGMA participant_work.mmap_size=0")?;
            let mut mmap = connection.prepare("PRAGMA participant_work.mmap_size")?;
            let mut rows = mmap.query([])?;
            if let Some(row) = rows.next()? {
                assert_eq!(
                    row.get::<_, i64>(0)?,
                    0,
                    "an opened scratch pager must not use mmap"
                );
            }
            drop(rows);
            drop(mmap);
            let journal: String =
                connection
                    .query_row("PRAGMA participant_work.journal_mode", [], |row| row.get(0))?;
            assert_eq!(
                journal, "memory",
                "scratch slices need real rollback; journal OFF is not permitted"
            );
            let scratch_sync: i64 =
                connection
                    .query_row("PRAGMA participant_work.synchronous", [], |row| row.get(0))?;
            assert_eq!(
                scratch_sync, 0,
                "discardable scratch must not force durable syncs"
            );
            let durability: i64 =
                connection.pragma_query_value(None, "synchronous", |row| row.get(0))?;
            assert_eq!(durability, 2, "business MAIN durability must remain FULL");
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn connection_has_explicit_operational_budgets() {
        let dir = tempfile::tempdir().unwrap();
        let db =
            EncryptedDatabase::open(&dir.path().join("profile.db"), PASSWORD, BINDING).unwrap();
        db.read(|c| {
            for (name, expected) in [
                ("foreign_keys", 1),
                ("auto_vacuum", 2),
                ("cache_size", -4096),
                ("mmap_size", 0),
                ("temp_store", 2),
                ("synchronous", 2),
                ("wal_autocheckpoint", 256),
                ("journal_size_limit", 4194304),
                ("busy_timeout", 5000),
            ] {
                let actual: i64 = c.pragma_query_value(None, name, |r| r.get(0)).unwrap();
                assert_eq!(actual, expected, "{name}");
            }
            let iterations: String = c.query_row("PRAGMA kdf_iter", [], |r| r.get(0)).unwrap();
            assert_eq!(iterations, "1");
            let mode: String = c
                .pragma_query_value(None, "journal_mode", |r| r.get(0))
                .unwrap();
            assert_eq!(mode, "wal");
            Ok(())
        })
        .unwrap();
    }
    #[test]
    fn corruption_and_foreign_application_are_errors() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("profile.db");
        let db = create(&path);
        db.read(|c| {
            c.pragma_update(None, "application_id", 42).unwrap();
            Ok(())
        })
        .unwrap();
        drop(db);
        assert!(EncryptedDatabase::open(&path, PASSWORD, BINDING).is_err());
        let corrupt = dir.path().join("corrupt.db");
        fs::write(&corrupt, b"corrupt database bytes").unwrap();
        assert!(EncryptedDatabase::open(&corrupt, PASSWORD, BINDING).is_err());
        assert_eq!(fs::read(&corrupt).unwrap(), b"corrupt database bytes");
    }
    #[test]
    fn poisoned_connection_fails_closed() {
        let dir = tempfile::tempdir().unwrap();
        let db =
            EncryptedDatabase::open(&dir.path().join("profile.db"), PASSWORD, BINDING).unwrap();
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _: Result<(), LogError> = db.transaction(|_| panic!("simulated caller panic"));
        }));
        assert!(db.read(|_| Ok(())).is_err());
        assert!(db.transaction(|_| Ok(())).is_err());
    }
    #[test]
    fn d_regression_failed_rollback_preserves_primary_database_error() {
        use std::error::Error;
        for primary in [
            LogError::Database(Box::new(std::io::Error::other("primary write failure"))),
            LogError::AdmissionRejected("ordinary policy rejection".into()),
        ] {
            let root = tempfile::tempdir().unwrap();
            let db = create(&root.path().join("profile.db"));
            let expected = primary.to_string();
            let result: Result<(), LogError> = db.transaction(|c| {
                c.execute_batch("ROLLBACK")?;
                Err(primary)
            });
            let error = result.unwrap_err();
            assert!(db.requires_reopen());
            let LogError::Database(cause) = &error else {
                panic!("rollback failure cannot remain an ordinary outcome")
            };
            let both = cause.downcast_ref::<RollbackFailure>().unwrap();
            assert_eq!(both.operation.to_string(), expected);
            assert!(matches!(both.rollback, LogError::Database(_)));
            assert_eq!(both.source().unwrap().to_string(), expected);
            assert!(error.to_string().contains(&expected));
            assert!(error.to_string().contains("rollback failed"));
        }
    }
    #[test]
    fn failed_commit_and_rollback_fault_the_connection() {
        for statement in ["COMMIT", "ROLLBACK"] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("profile.db");
            let db = create(&path);
            let result = db.transaction(|tx| {
                tx.execute_batch(statement).unwrap();
                if statement == "ROLLBACK" {
                    Err(LogError::CorruptFile("aborted".into()))
                } else {
                    Ok(())
                }
            });
            assert!(result.is_err());
            assert!(db.read(|_| Ok(())).is_err());
            assert!(db.transaction(|_| Ok(())).is_err());
            drop(db);
            assert_eq!(
                body(&EncryptedDatabase::open(&path, PASSWORD, BINDING).unwrap()),
                SECRET
            );
        }
    }
    #[test]
    fn empty_password_never_creates_plaintext_database() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("profile.db");
        assert!(EncryptedDatabase::open(&path, "", BINDING).is_err());
        assert!(!path.exists());
    }
    #[test]
    fn hex_shaped_password_is_a_passphrase_not_a_raw_key() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("profile.db");
        let password = format!("x'{}'", "42".repeat(32));
        let db = EncryptedDatabase::open(&path, &password, BINDING).unwrap();
        drop(db);
        drop(EncryptedDatabase::open(&path, &password, BINDING).unwrap());
        let mut raw = Connection::open(&path).unwrap();
        assign_key(&mut raw, password.as_bytes()).unwrap();
        raw.execute_batch("PRAGMA cipher_compatibility = 4")
            .unwrap();
        raw.execute_batch(&format!("PRAGMA kdf_iter = {KDF_ITERATIONS}"))
            .unwrap();
        assert!(
            raw.query_row("SELECT count(*) FROM sqlite_master", [], |r| r
                .get::<_, i64>(0))
                .is_err(),
            "user password bypassed the password KDF"
        );
    }
    #[test]
    fn empty_binding_never_creates_database() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("profile.db");
        assert!(EncryptedDatabase::open(&path, PASSWORD, b"").is_err());
        assert!(!path.exists());
    }
    #[test]
    fn optional_read_keeps_failure_and_connection_fault_boundaries() {
        let dir = tempfile::tempdir().unwrap();
        let db = create(&dir.path().join("profile.db"));
        let required = db.read_with_optional::<(), ()>(
            |_| Err(LogError::StaleCursor),
            |_| panic!("lookup without authority"),
        );
        assert!(matches!(required, Err(LogError::StaleCursor)));
        let (_, hint) = db
            .read_with_optional::<_, ()>(|_| Ok(1), |_| Err(LogError::InvalidPageBudget))
            .unwrap();
        assert!(matches!(hint, Err(LogError::InvalidPageBudget)));
        let (value, hint) = db
            .read_with_optional::<_, ()>(
                |_| Ok(2),
                |_| {
                    Err(context(
                        "optional read",
                        rusqlite::Error::SqliteFailure(
                            rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_CORRUPT),
                            None,
                        ),
                    ))
                },
            )
            .unwrap();
        assert_eq!(value, 2);
        assert!(hint.is_err());
        assert!(db.read(|_| Ok(())).is_err());
    }

    #[test]
    fn fatal_query_corruption_faults_the_connection() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("profile.db");
        let db = create(&path);
        db.read(|c| {
            c.execute_batch("PRAGMA writable_schema=ON; UPDATE sqlite_master SET rootpage=2147483647 WHERE name='messages'; PRAGMA writable_schema=RESET")?;
            Ok(())
        }).unwrap();
        let result = db
            .read(|c| Ok(c.query_row("SELECT body FROM messages", [], |r| r.get::<_, String>(0))?));
        assert!(result.is_err());
        assert!(db.read(|_| Ok(())).is_err());
        assert!(db.transaction(|_| Ok(())).is_err());
    }
    #[test]
    fn embedded_nul_password_is_not_truncated() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("profile.db");
        drop(EncryptedDatabase::open(&path, "passphrase\0suffix", BINDING).unwrap());
        assert!(EncryptedDatabase::open(&path, "passphrase", BINDING).is_err());
        drop(EncryptedDatabase::open(&path, "passphrase\0suffix", BINDING).unwrap());
    }
    #[test]
    fn checked_begin_result_faults_only_fatal_storage_errors() {
        for (code, fatal) in [
            (rusqlite::ffi::SQLITE_IOERR, true),
            (rusqlite::ffi::SQLITE_CORRUPT, true),
            (rusqlite::ffi::SQLITE_NOTADB, true),
            (rusqlite::ffi::SQLITE_BUSY, false),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("profile.db");
            let db = create(&path);
            // BEGIN IO failures are VFS/platform-dependent. Exercise the same
            // checked result boundary with the exact driver codes it receives.
            let error = context(
                "begin database transaction",
                rusqlite::Error::SqliteFailure(rusqlite::ffi::Error::new(code), None),
            );
            let result = db.checked_operation::<()>(Err(error));
            assert!(result.is_err());
            assert_eq!(db.read(|_| Ok(())).is_err(), fatal);
            assert_eq!(db.transaction(|_| Ok(())).is_err(), fatal);
        }
    }
    fn assert_existing_empty_preserved(encrypted: bool) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("profile.db");
        if encrypted {
            let mut external = Connection::open(&path).unwrap();
            let passphrase = Zeroizing::new(format!("{PASSPHRASE_DOMAIN}{PASSWORD}"));
            assign_key(&mut external, passphrase.as_bytes()).unwrap();
            external
                .execute_batch("PRAGMA cipher_compatibility = 4")
                .unwrap();
            external
                .execute_batch(&format!("PRAGMA kdf_iter = {KDF_ITERATIONS}"))
                .unwrap();
            external
                .execute_batch("CREATE TABLE discarded(x); DROP TABLE discarded")
                .unwrap();
        } else {
            fs::write(&path, []).unwrap();
        }
        let original = fs::read(&path).unwrap();
        assert!(
            EncryptedDatabase::open(&path, PASSWORD, BINDING).is_err(),
            "adopted an existing empty database: encrypted={encrypted}"
        );
        assert_eq!(fs::read(&path).unwrap(), original);
    }
    #[test]
    fn preexisting_zero_byte_file_is_preserved() {
        assert_existing_empty_preserved(false);
    }
    #[test]
    fn preexisting_encrypted_empty_schema_is_preserved() {
        assert_existing_empty_preserved(true);
    }
    #[test]
    fn rejects_nonregular_database_path() {
        let dir = tempfile::tempdir().unwrap();
        assert!(EncryptedDatabase::open(dir.path(), PASSWORD, BINDING).is_err());
    }
    #[cfg(unix)]
    #[test]
    fn private_new_file_and_reject_symlink() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("profile.db");
        drop(create(&path));
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let link = dir.path().join("link.db");
        symlink(&path, &link).unwrap();
        assert!(EncryptedDatabase::open(&link, PASSWORD, BINDING).is_err());
        assert_eq!(
            body(&EncryptedDatabase::open(&path, PASSWORD, BINDING).unwrap()),
            SECRET
        );
    }
}

#[cfg(test)]
mod publication_checkpoint_tests {
    use super::*;
    #[test]
    fn publication_checkpoint_retries_busy_snapshot_without_closing_owner() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("profile.db");
        let db = EncryptedDatabase::open(&path, "pw", b"fixture").unwrap();
        db.transaction(|tx|{tx.execute_batch("CREATE TABLE values_for_checkpoint(value INTEGER);INSERT INTO values_for_checkpoint VALUES(1)")?;Ok(())}).unwrap();
        let reader = EncryptedDatabase::open(&path, "pw", b"fixture").unwrap();
        reader
            .read(|c| {
                c.execute_batch("BEGIN")?;
                let _: i64 =
                    c.query_row("SELECT value FROM values_for_checkpoint", [], |r| r.get(0))?;
                Ok(())
            })
            .unwrap();
        db.transaction(|tx| {
            tx.execute("INSERT INTO values_for_checkpoint VALUES(2)", [])?;
            Ok(())
        })
        .unwrap();
        db.read(|c| {
            c.busy_timeout(Duration::ZERO)?;
            Ok(())
        })
        .unwrap();
        assert!(db.checkpoint().is_err());
        let count: i64 = db
            .read(|c| {
                Ok(
                    c.query_row("SELECT count(*) FROM values_for_checkpoint", [], |r| {
                        r.get(0)
                    })?,
                )
            })
            .unwrap();
        assert_eq!(count, 2);
        reader
            .read(|c| {
                c.execute_batch("ROLLBACK")?;
                Ok(())
            })
            .unwrap();
        drop(reader);
        db.checkpoint().unwrap();
        db.checkpoint_and_close().unwrap();
    }
}
