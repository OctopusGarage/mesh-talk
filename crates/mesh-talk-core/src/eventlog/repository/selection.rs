//! Disposable participant authorization selections in encrypted runtime scratch.
//! Rows contain identities and scalar policy facts, never event bodies. The
//! exchange owner supplies its existing active-query limit. Idle node indexes
//! park their runtime permits under a separate bounded cache; SQL ownership and
//! authority checks remain unchanged. Legacy MAIN indices and retired runtime
//! work drain under one bounded allowance before another selection is admitted.
//! Restart reconstructs scratch; durable policy/classification remains in MAIN.
use super::network::{ExportCursor, HaveCursor, NetworkView};
use super::*;
use crate::eventlog::sync::network::{
    ExportPage, ExportPageBudget, FileAvailability, IdPageBudget, SyncPage,
};
use std::collections::HashSet;

mod export;
mod metadata;
mod preparation;
mod recent_history;
pub(crate) use preparation::{
    AncestryProgress, MAX_MESSAGE_RUN, MAX_RANK_RUN, RankPrefix, SelectionRow,
};
pub(crate) use recent_history::RecentCursor;

const STEP: usize = 512;
// Scratch membership may change without a committed source change. An
// absent owner row is stale even if the requested event is absent too.
macro_rules! live_selection_sql {
    ($projection:literal) => {
        concat!(
            "SELECT ",
            $projection,
            " FROM participant_work.participant_sync_views
             WHERE id=CAST(?1 AS BLOB) AND owner=CAST(?2 AS BLOB)
             AND domain=CAST(?3 AS BLOB) AND retired=0"
        )
    };
}
const LIVE_SELECTION_SQL: &str = live_selection_sql!("1");
const SELECTION_CHARGE_SQL: &str = live_selection_sql!(
    "(SELECT bytes FROM participant_work.participant_sync_cache_charge WHERE view=CAST(?1 AS BLOB))"
);
const SELECTED_EVENT_SQL: &str = live_selection_sql!(
    "EXISTS(SELECT 1 FROM participant_work.participant_sync_rows
     WHERE view=CAST(?1 AS BLOB) AND id=CAST(?4 AS BLOB))"
);
const SELECTED_AUTHOR_SQL: &str = live_selection_sql!(
    "EXISTS(SELECT 1 FROM participant_work.participant_sync_authors
     WHERE view=CAST(?1 AS BLOB) AND author=CAST(?4 AS BLOB))"
);
const UPLOAD_MEMBERSHIP_SQL: &str = live_selection_sql!(
    "EXISTS(SELECT 1 FROM participant_work.participant_sync_rows
     WHERE view=CAST(?1 AS BLOB) AND id=CAST(?4 AS BLOB) AND rank<CAST(?5 AS INTEGER) AND outgoing=1)"
);
// The unique author/sequence index covers this probe. Any match, including
// a hidden event or a different kind, still requires the full outgoing plan.
const CHUNK_WINDOW_PRESENT: &str = "SELECT EXISTS(SELECT 1 FROM retained_events
     WHERE domain=CAST(?1 AS BLOB) AND conversation=CAST(?2 AS BLOB)
       AND author=CAST(?3 AS BLOB) AND seq BETWEEN CAST(?4 AS BLOB) AND CAST(?5 AS BLOB))";

fn chunk_bounds(start: u32, count: u32) -> Result<(u64, u64), LogError> {
    if !(1..=32).contains(&count) || start.checked_add(count - 1).is_none() {
        return Err(LogError::InvalidPageBudget);
    }
    Ok((u64::from(start) + 1, u64::from(start) + u64::from(count)))
}

static CHUNK_HEADERS_SQL: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
    format!(
        "SELECT {HEADER_COLUMNS},length(body) FROM retained_events e
         WHERE domain=CAST(?2 AS BLOB) AND conversation=CAST(?3 AS BLOB)
           AND author=CAST(?4 AS BLOB) AND seq BETWEEN CAST(?5 AS BLOB) AND CAST(?6 AS BLOB)
           AND commit_ordinal<CAST(?7 AS INTEGER) AND EXISTS (
             SELECT 1 FROM participant_work.participant_sync_rows r
             WHERE r.view=CAST(?1 AS BLOB) AND r.id=e.id AND r.outgoing=1)"
    )
});
const DDL: &str = "
CREATE TABLE IF NOT EXISTS participant_sync_range_ids(view BLOB NOT NULL,lane BLOB NOT NULL,id BLOB NOT NULL CHECK(length(id)=32),PRIMARY KEY(view,lane,id)) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS participant_sync_range_nodes(view BLOB NOT NULL,lane BLOB NOT NULL,bits INTEGER NOT NULL,key BLOB NOT NULL,count INTEGER NOT NULL,digest BLOB NOT NULL,PRIMARY KEY(view,lane,bits,key)) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS participant_sync_views(
 id BLOB PRIMARY KEY CHECK(length(id)=16), owner BLOB NOT NULL CHECK(length(owner)=16),
 domain BLOB NOT NULL CHECK(length(domain)=16), retired INTEGER NOT NULL DEFAULT 0 CHECK(retired IN (0,1))
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS participant_sync_retired ON participant_sync_views(domain,retired,owner,id);
CREATE TABLE IF NOT EXISTS participant_sync_rows(
 view BLOB NOT NULL, id BLOB NOT NULL CHECK(length(id)=32), rank INTEGER NOT NULL CHECK(rank>=0),
 candidate INTEGER NOT NULL, selected INTEGER NOT NULL, own INTEGER NOT NULL,
 sibling INTEGER NOT NULL DEFAULT 0, outgoing INTEGER NOT NULL DEFAULT 0,
 PRIMARY KEY(view,id), UNIQUE(view,rank), FOREIGN KEY(view) REFERENCES participant_sync_views(id)
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS participant_sync_have(
 view BLOB NOT NULL, id BLOB NOT NULL CHECK(length(id)=32),
 PRIMARY KEY(view,id), FOREIGN KEY(view) REFERENCES participant_sync_views(id)
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS participant_sync_ancestors(
 view BLOB NOT NULL,id BLOB NOT NULL CHECK(length(id)=32),PRIMARY KEY(view,id),FOREIGN KEY(view) REFERENCES participant_sync_views(id)
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS participant_sync_departures(
 view BLOB NOT NULL,pass INTEGER NOT NULL,member TEXT NOT NULL,event BLOB NOT NULL CHECK(length(event)=32),PRIMARY KEY(view,pass,member,event),FOREIGN KEY(view) REFERENCES participant_sync_views(id)
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS participant_sync_authors(
 view BLOB NOT NULL,author BLOB NOT NULL CHECK(length(author)=32),PRIMARY KEY(view,author),FOREIGN KEY(view) REFERENCES participant_sync_views(id)
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS participant_sync_progress(
 view BLOB PRIMARY KEY,context BLOB NOT NULL,FOREIGN KEY(view) REFERENCES participant_sync_views(id)
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS participant_sync_receipts(
 view BLOB NOT NULL, id BLOB NOT NULL CHECK(length(id)=32),
 PRIMARY KEY(view,id), FOREIGN KEY(view) REFERENCES participant_sync_views(id)
) WITHOUT ROWID;";

struct SelectionAdmission(std::sync::Arc<std::sync::atomic::AtomicUsize>);
impl SelectionAdmission {
    fn acquire(
        counter: &std::sync::Arc<std::sync::atomic::AtomicUsize>,
        limit: usize,
    ) -> Result<Self, LogError> {
        use std::sync::atomic::Ordering;
        i64::try_from(limit).map_err(|_| LogError::InvalidPageBudget)?;
        let mut active = counter.load(Ordering::Acquire);
        loop {
            if active >= limit {
                return Err(LogError::AdmissionRejected(
                    "participant sync connection capacity exhausted".into(),
                ));
            }
            match counter.compare_exchange_weak(
                active,
                active + 1,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => break,
                Err(current) => active = current,
            }
        }
        Ok(Self(counter.clone()))
    }
}
impl Drop for SelectionAdmission {
    fn drop(&mut self) {
        let previous = self.0.fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
        debug_assert!(previous > 0);
    }
}

/// A range inventory uses its own prepared closure. A history publication
/// must qualify its saved export cursor against the bounded logical cut.
#[derive(Clone, Copy)]
pub(crate) enum UploadRankSource {
    Inventory,
    History { upper: u64 },
}

pub(crate) struct Selection {
    id: [u8; 16],
    domain: EventDomainId,
    owner: [u8; 16],
    database: RepositoryOwner,
    admission: Option<SelectionAdmission>,
    admission_counter: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    admission_limit: usize,
    // A scheduling hint from the committed export, never a membership decision.
    // The preparation owner serializes reset and export. Readers need no row data.
    outgoing_prefix: std::sync::atomic::AtomicU64,
}
impl Selection {
    fn admitted_id(&self) -> Result<&[u8], LogError> {
        self.admission.as_ref().ok_or(LogError::StaleCursor)?;
        Ok(self.id.as_slice())
    }

    pub(crate) fn outgoing_prefix(&self) -> u64 {
        self.outgoing_prefix
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    pub(crate) fn runtime_id(&self) -> [u8; 16] {
        self.id
    }

    pub(crate) fn range_index(&self, lane: u8) -> crate::eventlog::sync::range::sql::SqlIndex {
        crate::eventlog::sync::range::sql::SqlIndex::new(self.database.clone(), self.id, lane)
    }
    /// Idle derived indexes do not consume an active query permit.
    pub(crate) fn park(&mut self) {
        drop(self.admission.take());
    }
    pub(crate) fn activate(&mut self) -> Result<(), LogError> {
        if self.admission.is_none() {
            self.admission = Some(SelectionAdmission::acquire(
                &self.admission_counter,
                self.admission_limit,
            )?);
        }
        Ok(())
    }
}
impl Drop for Selection {
    fn drop(&mut self) {
        let retire = |c: &rusqlite::Transaction<'_>| {
            c.execute(
                "UPDATE participant_work.participant_sync_views SET retired=1 WHERE id=?1 AND owner=?2",
                params![self.id.as_slice(), self.owner.as_slice()],
            )?;
            Ok::<_, LogError>(())
        };
        let result = self.database.selection_work_transaction(|tx| {
            retire(tx)?;
            cleanup_on(tx, self.domain, self.owner, STEP)?.needs_follow_up(
                tx,
                self.domain,
                self.owner,
            )
        });
        // A failed delete rolls back the retirement marker too. Make one
        // independent attempt to leave the view visible to maintenance. A
        // faulted connection still rejects work until the scratch DB reopens.
        if result.is_err() {
            let _ = self.database.selection_work_transaction(retire);
        }
        // Only deferred reclamation needs another local turn. This must never
        // publish a network source change, and runs after the SQL guard retires.
        if !matches!(&result, Ok(false)) {
            self.database.maintenance_waker().notify();
        }
        if let Err(error) = result {
            log::warn!("participant sync selection cleanup deferred: {error}");
        }
    }
}
#[derive(Clone, Copy)]
enum SelectionStorage {
    LegacyMain,
    Runtime,
}
impl SelectionStorage {
    fn schema(self) -> &'static str {
        match self {
            Self::LegacyMain => "main",
            Self::Runtime => "participant_work",
        }
    }
}

fn initialize_selection_schema(c: &Connection, storage: SelectionStorage) -> Result<(), LogError> {
    for ddl in [DDL, export::DDL] {
        // These are closed schema identifiers, never protocol or user input.
        // Only declarations are qualified; foreign keys stay within that schema.
        c.execute_batch(&ddl.replace(
            "IF NOT EXISTS participant_sync_",
            &format!("IF NOT EXISTS {}.participant_sync_", storage.schema()),
        ))?;
    }
    if matches!(storage, SelectionStorage::Runtime) {
        initialize_runtime_charge(c)?;
    }
    Ok(())
}

/// The selection and range writers charge newly inserted rows in their
/// own transaction. Other tables use triggers. Charges survive deletes or
/// smaller contexts. MAIN schema and legacy authority are unchanged.
fn initialize_runtime_charge(c: &Connection) -> Result<(), LogError> {
    c.execute_batch("CREATE TABLE IF NOT EXISTS participant_work.participant_sync_cache_charge(view BLOB PRIMARY KEY, bytes INTEGER NOT NULL CHECK(typeof(bytes)='integer' AND bytes>=65536)) WITHOUT ROWID;
        CREATE TRIGGER IF NOT EXISTS participant_work.participant_sync_charge_view AFTER INSERT ON participant_sync_views BEGIN INSERT INTO participant_sync_cache_charge(view,bytes) VALUES(NEW.id,65536); END;")?;
    for (table, keys) in [
        ("have", "view,id"),
        ("ancestors", "view,id"),
        ("departures", "view,pass,member,event"),
        ("authors", "view,author"),
        ("export_work", "view"),
    ] {
        let predicate = keys
            .split(',')
            .map(|key| format!("{key}=NEW.{key}"))
            .collect::<Vec<_>>()
            .join(" AND ");
        c.execute_batch(&format!("CREATE TRIGGER IF NOT EXISTS participant_work.participant_sync_charge_{table} BEFORE INSERT ON participant_sync_{table} WHEN NOT EXISTS(SELECT 1 FROM participant_sync_{table} WHERE {predicate}) BEGIN UPDATE participant_sync_cache_charge SET bytes=bytes+256 WHERE view=NEW.view; END;"))?;
    }
    // BEFORE also covers INSERT OR REPLACE; UPSERT may conservatively charge a
    // growth twice, but must never omit a newly larger context.
    c.execute_batch("CREATE TRIGGER IF NOT EXISTS participant_work.participant_sync_charge_progress BEFORE INSERT ON participant_sync_progress WHEN NOT EXISTS(SELECT 1 FROM participant_sync_progress WHERE view=NEW.view) OR length(NEW.context)>(SELECT length(context) FROM participant_sync_progress WHERE view=NEW.view) BEGIN UPDATE participant_sync_cache_charge SET bytes=bytes+max(0,length(NEW.context)-coalesce((SELECT length(context) FROM participant_sync_progress WHERE view=NEW.view),-256)) WHERE view=NEW.view; END;")?;
    c.execute_batch("CREATE TRIGGER IF NOT EXISTS participant_work.participant_sync_charge_context AFTER UPDATE OF context ON participant_sync_progress WHEN length(NEW.context)>length(OLD.context) BEGIN UPDATE participant_sync_cache_charge SET bytes=bytes+length(NEW.context)-length(OLD.context) WHERE view=NEW.view; END;")?;
    Ok(())
}

/// Charge each new scalar row once. The table constraint rejects overflow
/// of the accumulated charge. Losing the counter must also abort the batch.
pub(in crate::eventlog) fn charge_selection_rows(
    tx: &rusqlite::Transaction<'_>,
    view: &[u8; 16],
    added: usize,
) -> Result<(), LogError> {
    if added == 0 {
        return Ok(());
    }
    let bytes = i64::try_from(added)
        .ok()
        .and_then(|n| n.checked_mul(256))
        .ok_or(LogError::RepositoryCounterExhausted)?;
    let charged = tx
        .prepare_cached(
            "UPDATE participant_work.participant_sync_cache_charge
             SET bytes=bytes+?1 WHERE view=?2",
        )?
        .execute(params![bytes, view.as_slice()])?;
    if charged != 1 {
        return Err(LogError::StaleCursor);
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Cleanup {
    Idle,
    Partial,
    RemovedView,
}

// Admission yields after any mutation. Maintenance only continues if there
// is work left, including another view or a different scratch schema.
impl Cleanup {
    fn needs_follow_up(
        self,
        c: &Connection,
        domain: EventDomainId,
        owner: [u8; 16],
    ) -> Result<bool, LogError> {
        match self {
            Self::Idle => Ok(false),
            Self::Partial => Ok(true),
            Self::RemovedView => cleanup_pending_on_connection(c, domain, owner),
        }
    }
}

#[cfg(test)]
thread_local! {
    pub(crate) static CLEANUP_PROBES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn cleanup_pending_on_connection(
    c: &Connection,
    domain: EventDomainId,
    owner: [u8; 16],
) -> Result<bool, LogError> {
    Ok(c.query_row("SELECT EXISTS(SELECT 1 FROM participant_work.participant_sync_views WHERE domain=?1 AND (retired=1 OR owner<>?2) UNION ALL SELECT 1 FROM main.participant_sync_views WHERE domain=?1 AND (retired=1 OR owner<>?2))", params![domain.0.as_slice(),owner.as_slice()], |r|r.get::<_,bool>(0))?)
}

fn cleanup_on(
    c: &Connection,
    domain: EventDomainId,
    owner: [u8; 16],
    limit: usize,
) -> Result<Cleanup, LogError> {
    cleanup_storage_on(c, SelectionStorage::Runtime, domain, owner, limit)
}

fn cleanup_pending_on(
    c: &Connection,
    domain: EventDomainId,
    owner: [u8; 16],
    limit: usize,
) -> Result<Cleanup, LogError> {
    // Legacy and live scratch retirement share one allowance. A large old
    // index yields between slices instead of blocking startup or being orphaned.
    match cleanup_storage_on(c, SelectionStorage::LegacyMain, domain, owner, limit)? {
        Cleanup::Idle => cleanup_on(c, domain, owner, limit),
        progress => Ok(progress),
    }
}

fn cleanup_storage_on(
    c: &Connection,
    storage: SelectionStorage,
    domain: EventDomainId,
    owner: [u8; 16],
    limit: usize,
) -> Result<Cleanup, LogError> {
    crate::eventlog::sync::network::scan_limit(limit)?;
    let schema = storage.schema();
    let id: Option<Vec<u8>> = c.query_row(&format!("SELECT id FROM {schema}.participant_sync_views WHERE domain=?1 AND (retired=1 OR owner<>?2) LIMIT 1"), params![domain.0.as_slice(),owner.as_slice()], |r|r.get(0)).optional()?;
    let Some(id) = id else {
        return Ok(Cleanup::Idle);
    };
    let mut remaining = limit;
    for (table, key) in [
        ("participant_sync_range_ids", "lane,id"),
        ("participant_sync_range_nodes", "lane,bits,key"),
        ("participant_sync_rows", "id"),
        ("participant_sync_have", "id"),
        ("participant_sync_receipts", "id"),
        ("participant_sync_ancestors", "id"),
        ("participant_sync_departures", "pass,member,event"),
        ("participant_sync_authors", "author"),
    ] {
        let removed = c.execute(&format!("DELETE FROM {schema}.{table} WHERE view=?1 AND ({key}) IN (SELECT {key} FROM {schema}.{table} WHERE view=?1 LIMIT ?2)"), params![&id, remaining as i64])?;
        remaining -= removed;
        if remaining == 0 {
            return Ok(Cleanup::Partial);
        }
    }
    if matches!(storage, SelectionStorage::Runtime) {
        remaining -= c.execute(
            "DELETE FROM participant_work.participant_sync_cache_charge WHERE view=?1",
            [&id],
        )?;
        if remaining == 0 {
            return Ok(Cleanup::Partial);
        }
    }
    for (table, key) in [
        ("participant_sync_export_work", "view"),
        ("participant_sync_progress", "view"),
    ] {
        remaining -= c.execute(
            &format!("DELETE FROM {schema}.{table} WHERE {key}=?1"),
            [&id],
        )?;
        if remaining == 0 {
            return Ok(Cleanup::Partial);
        }
    }
    // The final parent consumes the last available row even on an exact fit.
    c.execute(
        &format!("DELETE FROM {schema}.participant_sync_views WHERE id=?1"),
        [&id],
    )?;
    Ok(Cleanup::RemovedView)
}

impl EventRepository {
    #[cfg(test)]
    pub(crate) fn active_selection_count(&self) -> usize {
        self.selection_admission
            .load(std::sync::atomic::Ordering::Acquire)
    }
    #[cfg(test)]
    pub(crate) fn selection_counts(&self) -> Result<(usize, usize, usize), LogError> {
        self.database.read(|c| {
            Ok((
                c.query_row(
                    "SELECT count(*) FROM participant_work.participant_sync_views",
                    [],
                    |r| r.get::<_, i64>(0).map(|n| n as usize),
                )?,
                c.query_row(
                    "SELECT count(*) FROM participant_work.participant_sync_rows",
                    [],
                    |r| r.get::<_, i64>(0).map(|n| n as usize),
                )?,
                c.query_row(
                    "SELECT count(*) FROM participant_work.participant_sync_have",
                    [],
                    |r| r.get::<_, i64>(0).map(|n| n as usize),
                )?,
            ))
        })
    }
    pub(crate) fn initialize_selections(&self) -> Result<(), LogError> {
        self.database.transaction(|tx| {
            // Preserve the old schema for compatible readers; only its bounded
            // retirement path mutates these legacy MAIN tables now.
            initialize_selection_schema(tx, SelectionStorage::LegacyMain)?;
            tx.execute_batch(metadata::DDL)?;
            initialize_selection_schema(tx, SelectionStorage::Runtime)?;
            tx.execute(
                "INSERT OR IGNORE INTO participant_kind_scan VALUES(?1,-1)",
                [self.domain.0.as_slice()],
            )?;
            cleanup_pending_on(tx, self.domain, self.selection_owner, STEP).map(|_| ())
        })
    }
    pub(crate) fn cleanup_selections(&self) -> Result<bool, LogError> {
        // Empty maintenance is read-only. Installing the write guard would
        // expire cached SQL plans even when no selection needs reclamation.
        // A retirement after this observation is safe to defer to its owner or
        // the next bounded cleanup pass; this is not an authority decision.
        let pending = self.selection_cleanup_pending()?;
        if !pending {
            return Ok(false);
        }
        self.database.selection_work_transaction(|tx| {
            cleanup_pending_on(tx, self.domain, self.selection_owner, STEP)?.needs_follow_up(
                tx,
                self.domain,
                self.selection_owner,
            )
        })
    }
    pub(crate) fn selection_cleanup_pending(&self) -> Result<bool, LogError> {
        #[cfg(test)]
        CLEANUP_PROBES.set(CLEANUP_PROBES.get() + 1);
        self.database
            .read(|c| cleanup_pending_on_connection(c, self.domain, self.selection_owner))
    }
    pub(crate) fn activate_cached_selection(
        &self,
        selection: &mut Selection,
    ) -> Result<(), LogError> {
        if selection.owner != self.selection_owner
            || selection.domain != self.domain
            || !std::sync::Arc::ptr_eq(&selection.admission_counter, &self.selection_admission)
        {
            return Err(LogError::StaleCursor);
        }
        selection.activate()?;
        // Reacquiring an in-memory permit does not revive retired SQL work.
        self.database
            .read(|c| self.require_selection_on(c, selection))
    }

    /// Charge disposable IDs/scalar work, including variable checkpoint bytes.
    /// This indexed accounting runs only after preparation/export state changes.
    pub(crate) fn selection_cache_bytes(&self, selection: &Selection) -> Result<usize, LogError> {
        self.database.read(|c| {
            // The range index may still grow after preparation. Read the current
            // charge from the same snapshot that admits the live owner.
            let bytes = c
                .prepare_cached(SELECTION_CHARGE_SQL)?
                .query_row(
                    params![
                        selection.admitted_id()?,
                        self.selection_owner.as_slice(),
                        self.domain.0.as_slice()
                    ],
                    |row| row.get::<_, Option<i64>>(0),
                )
                .optional()?
                .ok_or(LogError::StaleCursor)?
                .ok_or(rusqlite::Error::QueryReturnedNoRows)?;
            usize::try_from(bytes).map_err(|_| LogError::RepositoryCounterExhausted)
        })
    }

    pub(crate) fn source_revision(&self) -> Result<i64, LogError> {
        self.database.read(|c| self.source_revision_on(c))
    }

    fn source_revision_on(&self, c: &Connection) -> Result<i64, LogError> {
        nonnegative(
            c.prepare_cached(
                "SELECT source_revision FROM event_domains WHERE domain=CAST(?1 AS BLOB)",
            )?
            .query_row([self.domain.0.as_slice()], |r| r.get(0))?,
        )
    }
    pub(crate) fn selected_have_page(
        &self,
        selection: &Selection,
        view: &NetworkView,
        after: Option<&HaveCursor>,
        budget: IdPageBudget,
    ) -> Result<SyncPage<EventId, HaveCursor>, LogError> {
        self.database.read(|c| {
            self.require_selection_on(c, selection)?;
            let mut page = self.network_have_page_on(c, view, after, budget)?;
            let mut stmt = c.prepare(
                "SELECT EXISTS(SELECT 1 FROM participant_work.participant_sync_rows WHERE view=?1 AND id=?2)",
            )?;
            let mut allowed = Vec::new();
            for id in page.items {
                if stmt.query_row(
                    params![selection.id.as_slice(), id.as_bytes().as_slice()],
                    |r| r.get::<_, bool>(0),
                )? {
                    allowed.push(id);
                }
            }
            page.items = allowed;
            Ok(page)
        })
    }
    fn require_selection_on(&self, c: &Connection, selection: &Selection) -> Result<(), LogError> {
        if !c.prepare_cached(LIVE_SELECTION_SQL)?.exists(params![
            selection.admitted_id()?,
            self.selection_owner.as_slice(),
            self.domain.0.as_slice()
        ])? {
            return Err(LogError::StaleCursor);
        }
        Ok(())
    }
    /// Exact signed file block lookup against a prepared outgoing selection.
    /// Availability and body replies use the same outgoing authorization.
    pub(crate) fn selected_file_chunk_header(
        &self,
        selection: &Selection,
        view: &NetworkView,
        author: Author,
        index: u32,
    ) -> Result<Option<EventHeader>, LogError> {
        Ok(self
            .selected_file_chunk_headers(selection, view, author, index, 1)?
            .pop()
            .flatten())
    }

    /// An empty underlying range cannot acquire outgoing rows by applying a
    /// selection. Capture its finite view under the same connection guard as
    /// file preflight. Never reuse the result across independent requests.
    pub(crate) fn file_availability(
        &self,
        file: &ConversationId,
        author: Author,
        start: u32,
        count: u32,
        supported: impl FnOnce(
            &EncryptedDatabase,
            &Connection,
            Option<CommittedSource>,
        ) -> Result<bool, LogError>,
    ) -> Result<FileAvailability<NetworkView>, LogError> {
        let (first, last) = chunk_bounds(start, count)?;
        self.database.read(|c| {
            let source = self.committed_source_on(c)?;
            if !supported(&self.database, c, source)? {
                return Ok(FileAvailability::Unsupported);
            }
            let Some(source) = source else {
                return Ok(FileAvailability::Select);
            };
            let present: bool = c.prepare_cached(CHUNK_WINDOW_PRESENT)?.query_row(
                params![
                    self.domain.0.as_slice(),
                    file.as_bytes().as_slice(),
                    author.ed25519_pub().as_slice(),
                    first.to_be_bytes().as_slice(),
                    last.to_be_bytes().as_slice(),
                ],
                |row| row.get(0),
            )?;
            if present {
                return Ok(FileAvailability::Select);
            }
            Ok(match self.open_view_at_source_on(c, file, source)? {
                Some(view) => FileAvailability::Empty(view),
                None => FileAvailability::Select,
            })
        })
    }

    /// The unique (domain, conversation, author, seq) key bounds the scan.
    /// A missing or unauthorized sequence leaves its own slot empty.
    pub(crate) fn selected_file_chunk_headers(
        &self,
        selection: &Selection,
        view: &NetworkView,
        author: Author,
        start: u32,
        count: u32,
    ) -> Result<Vec<Option<EventHeader>>, LogError> {
        let (first, last) = chunk_bounds(start, count)?;
        self.database.read(|c| {
            self.require_selection_on(c, selection)?;
            // Only the committed scope can be reused. The selection and
            // per-event outgoing flags live in independently mutable scratch.
            self.validate_committed_view_on(c, view, None)?;
            let mut statement = c.prepare_cached(&CHUNK_HEADERS_SQL)?;
            let mut rows = statement.query(params![
                selection.id.as_slice(),
                self.domain.0.as_slice(),
                view.binding.conversation.as_bytes().as_slice(),
                author.ed25519_pub().as_slice(),
                first.to_be_bytes().as_slice(),
                last.to_be_bytes().as_slice(),
                view.binding.cutoff,
            ])?;
            let mut headers: Vec<_> = (0..count).map(|_| None).collect();
            while let Some(row) = rows.next()? {
                #[cfg(test)]
                self.network_header_fetches
                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let header = read_header(row)?;
                if size(row, 12)? != size(row, 11)? {
                    return Err(corrupt("stored event length disagrees with body"));
                }
                if header.kind == EventKind::Message {
                    let slot = (header.seq - first) as usize;
                    headers[slot] = Some(header);
                }
            }
            Ok(headers)
        })
    }

    pub(crate) fn selected_export_page(
        &self,
        selection: &Selection,
        view: &NetworkView,
        have: &HashSet<EventId>,
        after: Option<&ExportCursor>,
        budget: ExportPageBudget,
    ) -> Result<ExportPage<ExportCursor>, LogError> {
        self.database.read(|c| {
            self.require_selection_on(c, selection)?;
            self.network_export_selected_on(c, view, have, after, budget, Some(&selection.id))
        })
    }

    /// Read only the finite selected rank suffix after the existing export
    /// closure worker has committed its outgoing flags. Gaps and rejected rows
    /// advance the cursor without loading bodies or replaying the old prefix.
    pub(crate) fn selected_upload_id_rank_page(
        &self,
        selection: &Selection,
        view: &NetworkView,
        after_rank: i64,
        source: UploadRankSource,
        budget: IdPageBudget,
        mut selected_rank: impl FnMut(i64),
    ) -> Result<(Vec<EventId>, i64, bool), LogError> {
        budget.validate()?;
        let upper = match source {
            UploadRankSource::Inventory => i64::MAX,
            UploadRankSource::History { upper } => {
                i64::try_from(upper).map_err(|_| LogError::RepositoryCounterExhausted)?
            }
        };
        if after_rank < -1 || after_rank >= upper.max(0) {
            return Err(LogError::StaleCursor);
        }
        self.database.read(|c| {
            self.require_selection_on(c, selection)?;
            self.validate_committed_view_on(c, view, None)?;
            if matches!(source, UploadRankSource::History { .. })
                && !Self::selected_export_complete_on(c, selection)?
            {
                return Err(LogError::StaleCursor);
            }
            let mut stmt=c.prepare_cached("SELECT id,rank,outgoing FROM participant_work.participant_sync_rows WHERE view=?1 AND rank>?2 AND rank<?3 ORDER BY rank LIMIT ?4")?;
            let mut rows=stmt.query(params![selection.id.as_slice(),after_rank,upper,crate::eventlog::sync::network::scan_limit(budget.examined)?])?;
            let mut ids=Vec::new();let mut examined=0;let mut cursor=after_rank;
            while let Some(row)=rows.next()? {
                if examined==budget.examined || ids.len()==budget.ids { return Ok((ids,cursor,false)); }
                cursor=nonnegative(row.get(1)?)?;
                if row.get::<_,bool>(2)? {
                    ids.push(EventId::new(blob(row,0)?));
                    selected_rank(cursor);
                }
                examined+=1;
            }
            Ok((ids,upper-1,true))
        })
    }

    pub(crate) fn selected_upload_contains(
        &self,
        selection: &Selection,
        view: &NetworkView,
        id: EventId,
        upper: u64,
    ) -> Result<bool, LogError> {
        let upper = i64::try_from(upper).map_err(|_| LogError::RepositoryCounterExhausted)?;
        self.database
            .read(|c| self.selected_upload_contains_on(c, selection, view, id, upper))
    }

    fn selected_upload_contains_on(
        &self,
        c: &Connection,
        selection: &Selection,
        view: &NetworkView,
        id: EventId,
        upper: i64,
    ) -> Result<bool, LogError> {
        let outgoing = c
            .prepare_cached(UPLOAD_MEMBERSHIP_SQL)?
            .query_row(
                params![
                    selection.admitted_id()?,
                    self.selection_owner.as_slice(),
                    self.domain.0.as_slice(),
                    id.as_bytes().as_slice(),
                    upper,
                ],
                |r| r.get::<_, bool>(0),
            )
            .optional()?
            .ok_or(LogError::StaleCursor)?;
        // Even a negative result must not outlive a changed capability.
        self.validate_committed_view_on(c, view, None)?;
        Ok(outgoing)
    }

    pub(crate) fn selected_upload_event(
        &self,
        selection: &Selection,
        view: &NetworkView,
        id: EventId,
        upper: u64,
        max_bytes: usize,
    ) -> Result<Option<Event>, LogError> {
        if max_bytes == 0 {
            return Err(LogError::InvalidPageBudget);
        }
        let upper = i64::try_from(upper).map_err(|_| LogError::RepositoryCounterExhausted)?;
        self.database.read(|c| {
            if !self.selected_upload_contains_on(c, selection, view, id, upper)? {
                return Ok(None);
            }
            #[cfg(test)]
            self.network_header_fetches
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            self.get_checked_on(c, &id, Some(view), |header| {
                if header.encoded_bytes > max_bytes {
                    return Err(LogError::PageBudgetTooSmall {
                        required: header.encoded_bytes,
                    });
                }
                Ok(())
            })?
            .map(Some)
            .ok_or_else(|| corrupt("selected upload body disappeared"))
        })
    }

    pub(crate) fn selected_upload_rank_page(
        &self,
        selection: &Selection,
        view: &NetworkView,
        after_rank: i64,
        anchors: &[EventId],
        upper: u64,
        budget: ExportPageBudget,
    ) -> Result<(Vec<Event>, i64, bool), LogError> {
        budget.validate()?;
        let upper = i64::try_from(upper).map_err(|_| LogError::RepositoryCounterExhausted)?;
        if after_rank < -1 || after_rank >= upper.max(0) {
            return Err(LogError::StaleCursor);
        }
        self.database.read(|c| {
            self.require_selection_on(c, selection)?;
            self.validate_committed_view_on(c, view, None)?;
            if anchors.len() > 32 { return Err(LogError::InvalidPageBudget); }
            let mut after_rank = after_rank;
            if !anchors.is_empty() {
                if after_rank != -1 { return Err(LogError::StaleCursor); }
                let mut first: Option<i64> = None;
                for id in anchors {
                    let rank: Option<i64> = c.query_row("SELECT rank FROM participant_work.participant_sync_rows WHERE view=?1 AND id=?2 AND outgoing=1 AND rank<?3", params![selection.id.as_slice(),id.as_bytes().as_slice(),upper], |r| r.get(0)).optional()?;
                    if let Some(rank) = rank { first = Some(first.map_or(rank, |old| old.min(rank))); }
                }
                after_rank = first.ok_or(LogError::StaleCursor)?.saturating_sub(budget.events as i64).max(-1);
            }
            let mut stmt = c.prepare_cached("SELECT id,rank,outgoing FROM participant_work.participant_sync_rows WHERE view=?1 AND rank>?2 AND rank<?3 ORDER BY rank LIMIT ?4")?;
            let mut rows = stmt.query(params![selection.id.as_slice(),after_rank,upper,crate::eventlog::sync::network::scan_limit(budget.examined)?])?;
            // Rank progress includes filtered rows and is independent of the byte budget.
            let mut page = Self::empty_export_page::<()>();
            let mut cursor = after_rank;
            while let Some(row) = rows.next()? {
                if page.examined == budget.examined || page.events.len() == budget.events {
                    return Ok((page.events, cursor, false));
                }
                let id = EventId::new(blob(row, 0)?);
                let rank = nonnegative(row.get(1)?)?;
                if row.get::<_, bool>(2)?
                    && !self.push_export_event_on(c, view, id, budget, &mut page)?
                {
                    return Ok((page.events, cursor, false));
                }
                page.examined += 1;
                cursor = rank;
            }
            Ok((page.events, upper - 1, true))
        })
    }
}

#[cfg(test)]
mod retirement_tests {
    use super::*;

    #[test]
    fn selection_retirement_wakes_local_cleanup_without_network_source_change() {
        use super::super::tests::{database, event};
        use crate::eventlog::sync::network::NetworkSyncStore;
        let directory = tempfile::tempdir().unwrap();
        let db = database(&directory);
        let repository = EventRepository::new(db.clone(), EventDomainId([1; 16])).unwrap();
        repository.initialize_selections().unwrap();
        let message = event(
            &crate::identity::device::DeviceIdentity::generate(),
            1,
            vec![],
            1,
            EventKind::Message,
        );
        repository.append(&message).unwrap();
        let view = NetworkSyncStore::open_view(&repository, &message.conversation_id).unwrap();
        let selection = repository.begin_selection(&view, 1, 512).unwrap().unwrap();
        let maintenance = db.subscribe_maintenance_changes();
        let source = db.subscribe_source_changes();
        drop(selection);
        assert!(!repository.selection_cleanup_pending().unwrap());
        assert!(
            !maintenance.has_changed().unwrap(),
            "completed cleanup woke maintenance"
        );
        assert!(!source.has_changed().unwrap());

        let selection = repository.begin_selection(&view, 1, 512).unwrap().unwrap();
        db.selection_work_transaction(|c| {
            for index in 0..STEP+1 {
                let mut id=[0xffu8;32];id[..8].copy_from_slice(&(index as u64).to_le_bytes());
                c.execute("INSERT INTO participant_work.participant_sync_rows(view,id,rank,candidate,selected,own) VALUES(?1,?2,?3,0,0,0)",params![selection.id.as_slice(),id.as_slice(),(index+10000) as i64])?;
            }
            Ok(())
        }).unwrap();
        let maintenance = db.subscribe_maintenance_changes();
        let source = db.subscribe_source_changes();
        drop(selection);
        assert!(maintenance.has_changed().unwrap());
        assert!(!source.has_changed().unwrap());
        assert!(repository.selection_cleanup_pending().unwrap());
        for _ in 0..8 {
            let more = repository.cleanup_selections().unwrap();
            assert_eq!(more, repository.selection_cleanup_pending().unwrap());
            if !more {
                break;
            }
        }
        assert!(!repository.selection_cleanup_pending().unwrap());
    }

    #[test]
    fn selection_retirement_recovers_when_cleanup_rolls_back() {
        use super::super::tests::{database, event};
        use crate::eventlog::sync::network::NetworkSyncStore;
        let directory = tempfile::tempdir().unwrap();
        let db = database(&directory);
        let repository = EventRepository::new(db.clone(), EventDomainId([1; 16])).unwrap();
        repository.initialize_selections().unwrap();
        let message = event(
            &crate::identity::device::DeviceIdentity::generate(),
            1,
            vec![],
            1,
            EventKind::Message,
        );
        repository.append(&message).unwrap();
        let view = NetworkSyncStore::open_view(&repository, &message.conversation_id).unwrap();
        let selection = repository.begin_selection(&view, 1, 512).unwrap().unwrap();
        db.transaction(|c| {
            c.execute_batch("CREATE TRIGGER participant_work.reject_view_delete BEFORE DELETE ON participant_sync_views BEGIN SELECT RAISE(ABORT,'injected cleanup failure'); END;")?;
            Ok(())
        }).unwrap();
        let maintenance = db.subscribe_maintenance_changes();
        let source = db.subscribe_source_changes();
        drop(selection);
        assert!(maintenance.has_changed().unwrap());
        assert!(!source.has_changed().unwrap());
        assert!(repository.selection_cleanup_pending().unwrap());
        assert_eq!(repository.active_selection_count(), 0);
        db.transaction(|c| {
            c.execute_batch("DROP TRIGGER participant_work.reject_view_delete")?;
            Ok(())
        })
        .unwrap();
        // Admission still yields after doing the final page of cleanup.
        assert!(repository.begin_selection(&view, 1, 512).unwrap().is_none());
        assert!(!repository.selection_cleanup_pending().unwrap());
        assert!(repository.begin_selection(&view, 1, 512).unwrap().is_some());
    }

    fn view_count_reprepares(db: &crate::storage::database::EncryptedDatabase) -> i32 {
        db.read(|c| {
            let mut statement =
                c.prepare_cached("SELECT count(*) FROM participant_work.participant_sync_views")?;
            let _: i64 = statement.query_row([], |r| r.get(0))?;
            Ok(statement.reset_status(rusqlite::StatementStatus::RePrepare))
        })
        .unwrap()
    }

    #[test]
    fn empty_selection_cleanup_preserves_cached_read_plans() {
        use super::super::tests::database;
        let directory = tempfile::tempdir().unwrap();
        let db = database(&directory);
        let repository = EventRepository::new(db.clone(), EventDomainId([1; 16])).unwrap();
        repository.initialize_selections().unwrap();
        assert_eq!(view_count_reprepares(&db), 0);
        // Positive control: authorizer changes really expire the retained VM.
        db.selection_work_transaction(|_| Ok(())).unwrap();
        assert!(view_count_reprepares(&db) > 0);
        for _ in 0..8 {
            assert!(!repository.cleanup_selections().unwrap());
        }
        assert_eq!(
            view_count_reprepares(&db),
            0,
            "empty recovery must not force fresh SQL compilation"
        );
    }

    #[test]
    fn exact_chunk_lookup_requires_outgoing_authority() {
        use super::super::tests::{database, event};
        use crate::eventlog::sync::network::NetworkSyncStore;
        let directory = tempfile::tempdir().unwrap();
        let repository =
            EventRepository::new(database(&directory), EventDomainId([1; 16])).unwrap();
        repository.initialize_selections().unwrap();
        let identity = crate::identity::device::DeviceIdentity::generate();
        let chunk = event(&identity, 1, vec![], 1, EventKind::Message);
        repository.append(&chunk).unwrap();
        let view = NetworkSyncStore::open_view(&repository, &chunk.conversation_id).unwrap();
        let selection = repository.begin_selection(&view, 1, 512).unwrap().unwrap();
        let lookup = || {
            repository
                .selected_file_chunk_header(&selection, &view, chunk.author, 0)
                .unwrap()
        };
        repository
            .database
            .selection_work_transaction(|c| {
                c.execute(
                    "INSERT INTO participant_work.participant_sync_rows
                 (view,id,rank,candidate,selected,own,outgoing) VALUES(?1,?2,0,1,1,0,0)",
                    params![selection.id.as_slice(), chunk.id.as_bytes().as_slice()],
                )?;
                Ok(())
            })
            .unwrap();
        assert!(lookup().is_none());
        repository.database.selection_work_transaction(|c| {
            c.execute(
                "UPDATE participant_work.participant_sync_rows SET outgoing=1 WHERE view=?1 AND id=?2",
                params![selection.id.as_slice(), chunk.id.as_bytes().as_slice()],
            )?;
            Ok(())
        }).unwrap();
        assert_eq!(lookup().unwrap().id, chunk.id);
        assert!(
            repository
                .selected_file_chunk_header(&selection, &view, chunk.author, 1)
                .unwrap()
                .is_none()
        );
        repository
            .database
            .transaction(|c| {
                c.execute(
                    "UPDATE event_conversations SET destructive_epoch=destructive_epoch+1",
                    [],
                )?;
                Ok(())
            })
            .unwrap();
        assert!(matches!(
            repository.selected_file_chunk_header(&selection, &view, chunk.author, 1),
            Err(LogError::StaleCursor)
        ));
    }

    #[test]
    fn chunk_window_reads_sparse_outgoing_headers_once_and_rechecks_retirement() {
        use super::super::tests::{database, event};
        use crate::eventlog::sync::network::NetworkSyncStore;
        use crate::storage::database::observations::READ_GUARDS;
        let directory = tempfile::tempdir().unwrap();
        let repository =
            EventRepository::new(database(&directory), EventDomainId([1; 16])).unwrap();
        repository.initialize_selections().unwrap();
        let identity = crate::identity::device::DeviceIdentity::generate();
        let chunks = [2, 3, 4, 33].map(|seq| {
            event(
                &identity,
                seq,
                vec![],
                seq,
                if seq == 4 {
                    EventKind::Edit
                } else {
                    EventKind::Message
                },
            )
        });
        for chunk in &chunks {
            repository.append(chunk).unwrap();
        }
        let view = NetworkSyncStore::open_view(&repository, &chunks[0].conversation_id).unwrap();
        let selection = repository.begin_selection(&view, 1, 512).unwrap().unwrap();
        repository
            .database
            .selection_work_transaction(|c| {
                for (rank, chunk) in (0_i64..).zip(&chunks) {
                    c.execute(
                        "INSERT INTO participant_work.participant_sync_rows
                    (view,id,rank,candidate,selected,own,outgoing) VALUES(?1,?2,?3,1,1,0,?4)",
                        params![
                            selection.id.as_slice(),
                            chunk.id.as_bytes().as_slice(),
                            rank,
                            rank != 1
                        ],
                    )?;
                }
                Ok(())
            })
            .unwrap();
        let lookup = |start, count| {
            repository.selected_file_chunk_headers(
                &selection,
                &view,
                chunks[0].author,
                start,
                count,
            )
        };
        // Membership includes selected rows excluded from outgoing transfer.
        assert!(
            repository
                .selected_contains(&selection, chunks[1].id)
                .unwrap()
        );
        // A signed availability request validates its live view before lookup.
        NetworkSyncStore::validate_view(&repository, &view).unwrap();
        let checked = repository.scope_query_count();
        let before = READ_GUARDS.get();
        let window = lookup(1, 32).unwrap();
        assert_eq!(READ_GUARDS.get() - before, 1);
        assert!(lookup(40, 32).unwrap().iter().all(Option::is_none));
        let statements = repository
            .database
            .read(|c| {
                use rusqlite::StatementStatus::{RePrepare, Run, Sort};
                let q = c.prepare_cached(&CHUNK_HEADERS_SQL)?;
                Ok((
                    q.get_status(Run),
                    q.get_status(RePrepare),
                    q.get_status(Sort),
                ))
            })
            .unwrap();
        assert_eq!(
            (repository.scope_query_count() - checked, statements),
            (0, (2, 0, 0)),
            "live windows need one indexed query each without repeated scope SQL"
        );
        assert_eq!(window.len(), 32);
        assert_eq!(window[0].as_ref().unwrap().id, chunks[0].id);
        assert!(window[1..31].iter().all(Option::is_none));
        assert_eq!(window[31].as_ref().unwrap().id, chunks[3].id);
        for (start, count) in [(0, 0), (0, 33), (u32::MAX, 2)] {
            assert!(matches!(
                lookup(start, count),
                Err(LogError::InvalidPageBudget)
            ));
        }
        repository
            .database
            .selection_work_transaction(|c| {
                c.execute(
                    "UPDATE participant_work.participant_sync_views SET retired=1 WHERE id=?1",
                    [selection.id.as_slice()],
                )?;
                Ok(())
            })
            .unwrap();
        assert!(matches!(lookup(1, 32), Err(LogError::StaleCursor)));
        let window = |start, count| {
            repository.file_availability(
                &chunks[0].conversation_id,
                chunks[0].author,
                start,
                count,
                |_, _, _| Ok(true),
            )
        };
        // Only raw absence can avoid outgoing selection, regardless of prior
        // selection retirement, event kind or an outbound denial.
        for (start, count) in [(0, 2), (2, 1), (3, 1), (1, 32)] {
            assert!(matches!(
                window(start, count).unwrap(),
                FileAvailability::Select
            ));
        }
        let checked = repository.scope_query_count();
        for (start, count) in [(0, 1), (4, 28), (33, 32)] {
            let FileAvailability::Empty(view) = window(start, count).unwrap() else {
                panic!("absent chunk range must have a fresh empty view");
            };
            repository.validate_view(&view).unwrap();
        }
        let queries = repository.scope_query_count() - checked;
        assert!(
            queries <= 1,
            "unchanged empty windows ran {queries} scope queries"
        );
        for (start, count) in [(0, 0), (0, 33), (u32::MAX, 2)] {
            assert!(matches!(
                window(start, count),
                Err(LogError::InvalidPageBudget)
            ));
        }
        repository
            .database
            .read(|c| {
                use rusqlite::StatementStatus::{FullscanStep, RePrepare, Run, Sort};
                let query = c.prepare_cached(CHUNK_WINDOW_PRESENT)?;
                assert_eq!(query.get_status(Run), 7);
                for counter in [FullscanStep, RePrepare, Sort] {
                    assert_eq!(query.get_status(counter), 0);
                }
                Ok(())
            })
            .unwrap();

        repository
            .begin_retirement(&chunks[0].conversation_id)
            .unwrap();
        assert!(matches!(window(4, 28), Err(LogError::ConversationRetiring)));
    }

    #[test]
    fn parked_selection_preserves_active_capacity_owner_and_quiet_checkout() {
        use super::super::tests::{database, event};
        use crate::eventlog::sync::network::NetworkSyncStore;
        use crate::storage::database::observations::READ_GUARDS;
        let directory = tempfile::tempdir().unwrap();
        let db = database(&directory);
        let repository = EventRepository::new(db.clone(), EventDomainId([1; 16])).unwrap();
        repository.initialize_selections().unwrap();
        let message = event(
            &crate::identity::device::DeviceIdentity::generate(),
            1,
            vec![],
            1,
            EventKind::Message,
        );
        repository.append(&message).unwrap();
        let view = NetworkSyncStore::open_view(&repository, &message.conversation_id).unwrap();
        let author = message.author;
        let mut first = repository.begin_selection(&view, 1, 512).unwrap().unwrap();
        assert_eq!(repository.active_selection_count(), 1);
        assert!(repository.begin_selection(&view, 1, 512).is_err());
        assert!(!repository.selection_has_author(&first, author).unwrap());
        repository.add_selection_author(&first, author).unwrap();
        repository.add_selection_author(&first, author).unwrap();
        let charge = repository.selection_cache_bytes(&first).unwrap();
        assert!(charge >= 64 * 1024);
        first.park();
        assert_eq!(repository.active_selection_count(), 0);
        assert!(matches!(
            repository.selected_contains(&first, message.id),
            Err(LogError::StaleCursor)
        ));
        assert!(matches!(
            repository.selection_has_author(&first, author),
            Err(LogError::StaleCursor)
        ));
        assert!(matches!(
            repository.add_selection_author(&first, author),
            Err(LogError::StaleCursor)
        ));
        assert!(matches!(
            repository.selection_cache_bytes(&first),
            Err(LogError::StaleCursor)
        ));
        let second = repository.begin_selection(&view, 1, 512).unwrap().unwrap();
        assert!(matches!(
            repository.activate_cached_selection(&mut first),
            Err(LogError::AdmissionRejected(_))
        ));
        assert!(!repository.selection_has_author(&second, author).unwrap());
        drop(second);
        // Selection write authorization expires unrelated prepared statements.
        // A read-only author lookup must leave an existing plan usable.
        view_count_reprepares(&db);
        let changes = db.read(|c| Ok(c.total_changes())).unwrap();
        let commits = db.successful_write_commits();
        let owner_checks = || {
            db.read(|c| {
                Ok(c.prepare_cached(LIVE_SELECTION_SQL)?
                    .get_status(rusqlite::StatementStatus::Run))
            })
            .unwrap()
        };
        let initial = owner_checks();
        for _ in 0..8 {
            repository.activate_cached_selection(&mut first).unwrap();
            assert_eq!(repository.active_selection_count(), 1);
            assert!(!repository.selected_contains(&first, message.id).unwrap());
            let before = READ_GUARDS.get();
            assert!(repository.selection_has_author(&first, author).unwrap());
            assert_eq!(
                READ_GUARDS.get() - before,
                1,
                "author lookup must use one read guard"
            );
            assert_eq!(repository.selection_cache_bytes(&first).unwrap(), charge);
            first.park();
        }
        assert_eq!(
            owner_checks() - initial,
            8,
            "only checkout needs a standalone owner check"
        );
        assert_eq!(db.read(|c| Ok(c.total_changes())).unwrap(), changes);
        assert_eq!(db.successful_write_commits(), commits);
        assert_eq!(view_count_reprepares(&db), 0);
        repository.activate_cached_selection(&mut first).unwrap();
        let other = EventRepository::new(db.clone(), EventDomainId([1; 16])).unwrap();
        let assert_stale = |repo: &EventRepository| {
            assert!(matches!(
                repo.selected_contains(&first, message.id),
                Err(LogError::StaleCursor)
            ));
            assert!(matches!(
                repo.selection_has_author(&first, author),
                Err(LogError::StaleCursor)
            ));
            assert!(matches!(
                repo.selection_cache_bytes(&first),
                Err(LogError::StaleCursor)
            ));
        };
        assert_stale(&other);
        db.selection_work_transaction(|c| {
            c.execute(
                "DELETE FROM participant_work.participant_sync_cache_charge WHERE view=?1",
                [first.id.as_slice()],
            )?;
            Ok(())
        })
        .unwrap();
        assert!(matches!(
            repository.selection_cache_bytes(&first),
            Err(LogError::Database(_))
        ));
        db.selection_work_transaction(|c| {
            c.execute(
                "UPDATE participant_work.participant_sync_views SET retired=1 WHERE id=?1",
                [first.id.as_slice()],
            )?;
            Ok(())
        })
        .unwrap();
        assert_stale(&repository);
        first.park();
        assert!(matches!(
            other.activate_cached_selection(&mut first),
            Err(LogError::StaleCursor)
        ));
        assert_eq!(other.active_selection_count(), 0);
        drop(first);
        assert_eq!(repository.active_selection_count(), 0);
    }

    #[test]
    fn legacy_and_runtime_selection_retirement_share_one_allowance() {
        let c = Connection::open_in_memory().unwrap();
        c.execute_batch("PRAGMA foreign_keys=ON; ATTACH DATABASE ':memory:' AS participant_work")
            .unwrap();
        initialize_selection_schema(&c, SelectionStorage::LegacyMain).unwrap();
        initialize_selection_schema(&c, SelectionStorage::Runtime).unwrap();
        let domain = EventDomainId([13; 16]);
        let current = [14u8; 16];
        for (schema, id, owner) in [
            ("main", [15u8; 16], [16u8; 16]),
            ("participant_work", [17u8; 16], current),
        ] {
            c.execute(
                &format!("INSERT INTO {schema}.participant_sync_views VALUES(?1,?2,?3,1)"),
                params![id.as_slice(), owner.as_slice(), domain.0.as_slice()],
            )
            .unwrap();
            for rank in 0..2u8 {
                c.execute(
                    &format!(
                        "INSERT INTO {schema}.participant_sync_rows VALUES(?1,?2,?3,1,1,0,0,0)"
                    ),
                    params![id.as_slice(), [rank; 32].as_slice(), rank],
                )
                .unwrap();
            }
        }
        let mut retired = 0;
        while retired < 7 {
            let before = c.total_changes();
            let progress = cleanup_pending_on(&c, domain, current, 2).unwrap();
            assert_ne!(progress, Cleanup::Idle);
            let removed = c.total_changes() - before;
            assert!(
                (1..=2).contains(&removed),
                "the two schemas share one row allowance"
            );
            retired += removed;
            assert_eq!(
                progress.needs_follow_up(&c, domain, current).unwrap(),
                retired < 7
            );
        }
        assert_eq!(retired, 7);
        let before = c.total_changes();
        assert_eq!(
            cleanup_pending_on(&c, domain, current, 2).unwrap(),
            Cleanup::Idle
        );
        assert_eq!(
            c.total_changes(),
            before,
            "completed migration and retirement are read-only"
        );
    }

    #[test]
    fn participant_selection_retirement_shares_one_limit_across_all_tables() {
        for limit in [1usize, 2, 5, 64] {
            let c = Connection::open_in_memory().unwrap();
            c.execute_batch("PRAGMA foreign_keys=ON;").unwrap();
            c.execute_batch("ATTACH DATABASE ':memory:' AS participant_work")
                .unwrap();
            initialize_selection_schema(&c, SelectionStorage::Runtime).unwrap();
            let domain = EventDomainId([3; 16]);
            let owner = [4; 16];
            let retired = [1u8; 16];
            let active = [2u8; 16];
            for (id, is_retired) in [(retired, true), (active, false)] {
                c.execute(
                    "INSERT INTO participant_work.participant_sync_views VALUES(?1,?2,?3,?4)",
                    params![
                        id.as_slice(),
                        owner.as_slice(),
                        domain.0.as_slice(),
                        is_retired
                    ],
                )
                .unwrap();
                for ordinal in 0..3i64 {
                    let event = [ordinal as u8; 32];
                    c.execute(
                        "INSERT INTO participant_work.participant_sync_rows VALUES(?1,?2,?3,1,1,0,0,0)",
                        params![id.as_slice(), event.as_slice(), ordinal],
                    )
                    .unwrap();
                    for table in [
                        "participant_work.participant_sync_have",
                        "participant_work.participant_sync_receipts",
                        "participant_work.participant_sync_ancestors",
                    ] {
                        c.execute(
                            &format!("INSERT INTO {table} VALUES(?1,?2)"),
                            params![id.as_slice(), event.as_slice()],
                        )
                        .unwrap();
                    }
                    c.execute(
                        "INSERT INTO participant_work.participant_sync_departures VALUES(?1,0,'member',?2)",
                        params![id.as_slice(), event.as_slice()],
                    )
                    .unwrap();
                    c.execute(
                        "INSERT INTO participant_work.participant_sync_authors VALUES(?1,?2)",
                        params![id.as_slice(), event.as_slice()],
                    )
                    .unwrap();
                }
                c.execute(
                    "INSERT INTO participant_work.participant_sync_export_work VALUES(?1,-1,NULL,0,0)",
                    [id.as_slice()],
                )
                .unwrap();
                c.execute(
                    "INSERT INTO participant_work.participant_sync_progress VALUES(?1,x'00')",
                    [id.as_slice()],
                )
                .unwrap();
            }
            // 18 child rows plus charge, export, progress, and parent: every
            // physical row, including final singleton cleanup, is charged.
            let mut remaining = 22u64;
            let mut turns = 0;
            while remaining > 0 {
                let before = c.total_changes();
                let progress = cleanup_on(&c, domain, owner, limit).unwrap();
                let removed = c.total_changes() - before;
                assert_eq!(removed, remaining.min(limit as u64));
                remaining -= removed;
                assert_eq!(
                    progress,
                    if remaining == 0 {
                        Cleanup::RemovedView
                    } else {
                        Cleanup::Partial
                    }
                );
                turns += 1;
                let exists: bool = c
                    .query_row(
                        "SELECT EXISTS(SELECT 1 FROM participant_work.participant_sync_views WHERE id=?1)",
                        [retired.as_slice()],
                        |r| r.get(0),
                    )
                    .unwrap();
                assert_eq!(exists, remaining != 0);
            }
            assert_eq!(turns, 22usize.div_ceil(limit));
            assert_eq!(cleanup_on(&c, domain, owner, limit).unwrap(), Cleanup::Idle);
            let mut retained = 0i64;
            for (table, key) in [
                ("participant_work.participant_sync_cache_charge", "view"),
                ("participant_work.participant_sync_rows", "view"),
                ("participant_work.participant_sync_have", "view"),
                ("participant_work.participant_sync_receipts", "view"),
                ("participant_work.participant_sync_ancestors", "view"),
                ("participant_work.participant_sync_departures", "view"),
                ("participant_work.participant_sync_authors", "view"),
                ("participant_work.participant_sync_export_work", "view"),
                ("participant_work.participant_sync_progress", "view"),
                ("participant_work.participant_sync_views", "id"),
            ] {
                retained += c
                    .query_row(
                        &format!("SELECT count(*) FROM {table} WHERE {key}=?1"),
                        [active.as_slice()],
                        |r| r.get::<_, i64>(0),
                    )
                    .unwrap();
            }
            assert_eq!(retained, 22, "an active view must never be retired");
        }
    }
}

#[cfg(test)]
mod sql_range_tests {
    use super::super::tests::{database, event};
    use super::*;
    use crate::eventlog::sync::{
        network::NetworkSyncStore,
        range::index::{Prefix, RangeIndex, RangeRead},
    };
    #[test]
    #[ignore = "focused encrypted range-index timing"]
    fn measure_sql_range_insert_pages() {
        use sha2::{Digest, Sha256};
        let ids: Vec<[u8; 32]> = (0..1024u64)
            .map(|n| Sha256::digest(n.to_be_bytes()).into())
            .collect();
        let directory = tempfile::tempdir().unwrap();
        let db = database(&directory);
        let repository = EventRepository::new(db.clone(), EventDomainId([1; 16])).unwrap();
        repository.initialize_selections().unwrap();
        let e = event(
            &crate::identity::device::DeviceIdentity::generate(),
            1,
            vec![],
            1,
            EventKind::Message,
        );
        repository.append(&e).unwrap();
        let view = repository.open_view(&e.conversation_id).unwrap();
        let selection = repository.begin_selection(&view, 1, 512).unwrap().unwrap();
        let mut sql = selection.range_index(0);
        let mut page_times = Vec::with_capacity(ids.len() / 32);
        let started = std::time::Instant::now();
        for page in ids.chunks(32) {
            let page_start = std::time::Instant::now();
            sql.insert_page(page, page.last() != ids.last()).unwrap();
            page_times.push(page_start.elapsed());
        }
        let elapsed = started.elapsed();
        println!("singleton hits {}", sql.take_singleton_hits());
        assert_eq!(sql.summary(Prefix::root()).unwrap().count, ids.len());
        page_times.sort_unstable();
        let p95 = page_times[(page_times.len() * 95).div_ceil(100) - 1];
        println!(
            "indexed {} IDs in {} us, page p95 {} us, max {} us",
            ids.len(),
            elapsed.as_micros(),
            p95.as_micros(),
            page_times.last().unwrap().as_micros()
        );
    }

    #[test]
    fn sql_range_reuses_singletons_past_the_first_byte_and_releases_scratch() {
        let directory = tempfile::tempdir().unwrap();
        let db = database(&directory);
        let repo = EventRepository::new(db, EventDomainId([1; 16])).unwrap();
        repo.initialize_selections().unwrap();
        let event = event(
            &crate::identity::device::DeviceIdentity::generate(),
            1,
            vec![],
            1,
            EventKind::Message,
        );
        repo.append(&event).unwrap();
        let view = repo.open_view(&event.conversation_id).unwrap();
        let selection = repo.begin_selection(&view, 1, 512).unwrap().unwrap();
        let mut sql = selection.range_index(0);
        let mut expected = crate::eventlog::sync::range::index::RangeIndex::default();
        let mut ids = Vec::new();
        for suffix in 0..4u8 {
            for first in 0..=255u8 {
                let mut id = [0; 32];
                id[0] = first;
                id[1] = suffix;
                ids.push(id);
            }
        }
        for page in ids.chunks(32) {
            sql.insert_page(page, true).unwrap();
            for id in page {
                expected.insert(*id);
            }
        }
        sql.take_singleton_hits();
        for &id in &ids {
            let prefix = Prefix::new(16, id).unwrap();
            assert_eq!(sql.summary(prefix).unwrap(), expected.summary(prefix));
        }
        assert_eq!(sql.take_singleton_hits(), ids.len());
        assert!(sql.insert_page(&[ids[0]], true).is_err());
        assert_eq!(
            sql.summary(Prefix::root()).unwrap(),
            expected.summary(Prefix::root())
        );
        let mut collision = ids[0];
        collision[1] = 4;
        sql.insert_page(&[collision], true).unwrap();
        expected.insert(collision);
        sql.take_singleton_hits();
        for id in [ids[0], collision] {
            let prefix = Prefix::new(16, id).unwrap();
            assert_eq!(sql.summary(prefix).unwrap(), expected.summary(prefix));
        }
        assert_eq!(sql.take_singleton_hits(), 1);
        sql.insert_page(&[], false).unwrap();
        assert_eq!(
            sql.summary(Prefix::root()).unwrap(),
            expected.summary(Prefix::root())
        );
        sql.take_singleton_hits();
        sql.summary(Prefix::new(16, collision).unwrap()).unwrap();
        assert_eq!(sql.take_singleton_hits(), 0);
    }

    #[test]
    fn sql_range_distinguishes_missing_nodes_from_retired_views_in_one_lookup() {
        let dir = tempfile::tempdir().unwrap();
        let db = database(&dir);
        let repo = EventRepository::new(db.clone(), EventDomainId([1; 16])).unwrap();
        repo.initialize_selections().unwrap();
        let signer = crate::identity::device::DeviceIdentity::generate();
        let message = event(&signer, 1, vec![], 1, EventKind::Message);
        repo.append(&message).unwrap();
        let view = repo.open_view(&message.conversation_id).unwrap();
        let selection = repo.begin_selection(&view, 1, 512).unwrap().unwrap();
        let mut sql = selection.range_index(0);
        let empty_lane = selection.range_index(1);
        let id = [7; 32];
        let absent = [8; 32];
        let leaf = Prefix::new(256, id).unwrap();
        let missing = Prefix::new(256, absent).unwrap();
        assert_eq!(sql.summary(leaf).unwrap().count, 0);
        assert!(!sql.contains(&id).unwrap());
        sql.insert_page(&[id], false).unwrap();
        assert_eq!(empty_lane.summary(leaf).unwrap().count, 0);
        assert!(!empty_lane.contains(&id).unwrap());

        sql.take_live_runs().unwrap();
        sql.take_lookup_runs().unwrap();
        for _ in 0..8 {
            assert_eq!(sql.summary(leaf).unwrap().count, 1);
            assert!(sql.contains(&id).unwrap());
            assert!(!sql.contains(&absent).unwrap());
        }
        assert_eq!(sql.take_live_runs().unwrap(), 24);
        assert_eq!(sql.take_lookup_runs().unwrap(), 0);
        assert_eq!(sql.summary(missing).unwrap().count, 0);
        let frame = || sql.frame([1; 32], [2; 32], Prefix::root());
        assert_eq!(frame().unwrap().singleton, Some(id));

        // Keep the matching rows in place so retirement cannot look like
        // an ordinary prefix miss, even on the compressed or empty paths.
        db.selection_work_transaction(|tx| {
            let changed = tx.execute(
                "UPDATE participant_work.participant_sync_views SET retired=1 WHERE id=?1",
                [selection.runtime_id().as_slice()],
            )?;
            assert_eq!(changed, 1);
            Ok(())
        })
        .unwrap();
        for prefix in [leaf, missing, Prefix::root()] {
            assert!(matches!(sql.summary(prefix), Err(LogError::StaleCursor)));
        }
        for key in [id, absent] {
            assert!(matches!(sql.contains(&key), Err(LogError::StaleCursor)));
        }
        assert!(matches!(frame(), Err(LogError::StaleCursor)));
    }

    #[test]
    fn sql_range_matches_canonical_tree_and_rolls_back_failed_pages() {
        let directory = tempfile::tempdir().unwrap();
        let db = database(&directory);
        let repository = EventRepository::new(db.clone(), EventDomainId([1; 16])).unwrap();
        repository.initialize_selections().unwrap();
        let e = event(
            &crate::identity::device::DeviceIdentity::generate(),
            1,
            vec![],
            1,
            EventKind::Message,
        );
        repository.append(&e).unwrap();
        let view = repository.open_view(&e.conversation_id).unwrap();
        let selection = repository.begin_selection(&view, 1, 512).unwrap().unwrap();
        let mut sql = selection.range_index(0);
        let mut memory = RangeIndex::default();
        let ids: Vec<_> = (0..65u64)
            .map(|n| {
                let mut id = [0; 32];
                // Alternate between extending the minimum and the maximum across pages.
                let value = if n % 2 == 0 { 32 - n / 2 } else { 33 + n / 2 };
                id[..8].copy_from_slice(&value.to_be_bytes());
                id
            })
            .collect();
        for page in ids.chunks(32) {
            sql.insert_page(page, true).unwrap();
            for id in page {
                memory.insert(*id);
            }
            assert_eq!(
                sql.summary(Prefix::root()).unwrap(),
                memory.summary(Prefix::root())
            );
        }
        mesh_replication::test_support::check_reader(
            &sql,
            &memory,
            &[
                Prefix::root(),
                Prefix::new(128, ids[0]).unwrap(),
                Prefix::new(256, ids[0]).unwrap(),
            ],
            &[ids[0], [255; 32]],
        )
        .unwrap();
        let prior = sql.summary(Prefix::root()).unwrap();
        let mut fresh = [9; 32];
        fresh[0] = 7;
        assert!(sql.insert_page(&[fresh, ids[0]], true).is_err());
        assert!(!sql.contains(&fresh).unwrap());
        assert_eq!(sql.summary(Prefix::root()).unwrap(), prior);
        sql.insert_page(&[fresh], true).unwrap();
        memory.insert(fresh);
        assert_eq!(
            sql.summary(Prefix::root()).unwrap(),
            memory.summary(Prefix::root())
        );
        // Shuffled page boundaries cross both existing and pending sibling paths.
        use sha2::{Digest, Sha256};
        for width in [32, 7, 2, 31] {
            let page: Vec<[u8; 32]> = (0..width)
                .map(|n| Sha256::digest([width, n]).into())
                .collect();
            sql.insert_page(&page, true).unwrap();
            for id in &page {
                memory.insert(*id);
            }
            for id in &page {
                for bits in [0, 1, 5, 8, 63, 254, 256] {
                    let p = Prefix::new(bits, *id).unwrap();
                    assert_eq!(sql.summary(p).unwrap(), memory.summary(p));
                }
            }
        }
        let prior = sql.summary(Prefix::root()).unwrap();
        assert!(sql.insert_page(&[[77; 32], [77; 32]], true).is_err());
        assert_eq!(sql.summary(Prefix::root()).unwrap(), prior);
        assert!(!sql.contains(&[77; 32]).unwrap());
        // A failed first page leaves the lane fresh. Retry with a shuffled
        // full page spanning both root branches and nested sibling pairs.
        let mut second = selection.range_index(1);
        assert!(second.insert_page(&[fresh, fresh], true).is_err());
        assert_eq!(second.revision(), 0);
        assert_eq!(second.summary(Prefix::root()).unwrap().count, 0);
        let page: Vec<_> = (0..32u8).map(|n| [n.reverse_bits(); 32]).collect();
        second.insert_page(&page, true).unwrap();
        let mut expected = RangeIndex::default();
        for id in &page {
            expected.insert(*id);
        }
        for id in page {
            for bits in 0..=5 {
                let p = Prefix::new(bits, id).unwrap();
                assert_eq!(second.summary(p).unwrap(), expected.summary(p));
            }
        }
        // A close predecessor cannot populate a right sibling. Mirror the
        // case for a close successor and check both compressed paths.
        for byte in [0u8, 255] {
            let mut sparse = selection.range_index(2);
            let ends = [[0; 32], [255; 32]];
            sparse.insert_page(&ends, true).unwrap();
            let mut adjacent = [byte; 32];
            adjacent[31] ^= 1;
            sparse.take_lookup_runs().unwrap();
            sparse.take_edge_runs().unwrap();
            sparse.insert_page(&[adjacent], false).unwrap();
            let runs = sparse.take_lookup_runs().unwrap();
            // One leaf lookup and one compressed sibling with its stored leaf.
            assert_eq!(runs, 3, "adjacent to {byte}");
            // The opposite extreme is both the nearest ID on its side
            // and the lane boundary. No extra edge reads are needed.
            assert_eq!(sparse.take_edge_runs().unwrap(), 0);
            let mut canonical = RangeIndex::default();
            for id in ends.into_iter().chain([adjacent]) {
                canonical.insert(id);
            }
            assert_eq!(
                sparse.summary(Prefix::root()).unwrap(),
                canonical.summary(Prefix::root())
            );
        }
        // The older ID 10 splits two runs of new IDs in the sorted page.
        let mut split = selection.range_index(4);
        let old = [0u8, 10, 255].map(|b| [b; 32]);
        let new = [11u8, 2, 12, 3, 1].map(|b| [b; 32]);
        split.insert_page(&old, true).unwrap();
        split.take_neighbor_runs().unwrap();
        split.insert_page(&new, false).unwrap();
        // Five successors and only the two run heads need a predecessor.
        assert_eq!(split.take_neighbor_runs().unwrap(), 7);
        let mut canonical = RangeIndex::default();
        for id in old.into_iter().chain(new) {
            canonical.insert(id);
        }
        assert_eq!(
            split.summary(Prefix::root()).unwrap(),
            canonical.summary(Prefix::root())
        );
        // An interior neighbor proves only one edge. Keep the far edge
        // even if the two IDs below that prefix share a long path.
        for mask in [0u8, 255] {
            let mut interior = selection.range_index(3);
            let old = [0u8, 64, 65, 255].map(|b| [b ^ mask; 32]);
            let new_id = [96 ^ mask; 32];
            interior.insert_page(&old, true).unwrap();
            interior.take_edge_runs().unwrap();
            interior.insert_page(&[new_id], false).unwrap();
            // One far edge and two edges at the shallower split.
            assert_eq!(interior.take_edge_runs().unwrap(), 3);
            let mut canonical = RangeIndex::default();
            for id in old.into_iter().chain([new_id]) {
                canonical.insert(id);
            }
            assert_eq!(
                interior.summary(Prefix::root()).unwrap(),
                canonical.summary(Prefix::root())
            );
        }
        drop(selection);
        assert!(sql.summary(Prefix::root()).is_err());
    }
    #[test]
    fn sql_range_exceeds_previous_memory_admission_without_index_reservations() {
        let directory = tempfile::tempdir().unwrap();
        let repository =
            EventRepository::new(database(&directory), EventDomainId([1; 16])).unwrap();
        repository.initialize_selections().unwrap();
        let e = event(
            &crate::identity::device::DeviceIdentity::generate(),
            1,
            vec![],
            1,
            EventKind::Message,
        );
        repository.append(&e).unwrap();
        let view = repository.open_view(&e.conversation_id).unwrap();
        let selection = repository.begin_selection(&view, 1, 512).unwrap().unwrap();
        let mut sql = selection.range_index(0);
        // Sequential IDs stress the maximum shared prefix, not just random shallow branches.
        for start in (0..32769u64).step_by(32) {
            let ids: Vec<_> = (start..(start + 32).min(32769))
                .map(|n| {
                    let mut id = [0; 32];
                    id[24..].copy_from_slice(&n.to_be_bytes());
                    id
                })
                .collect();
            sql.insert_page(&ids, true).unwrap();
        }
        assert_eq!(sql.summary(Prefix::root()).unwrap().count, 32769);
    }
}

#[cfg(test)]
mod sql_range_reset_tests {
    use super::super::tests::{database, event};
    use super::*;
    use crate::eventlog::sync::{
        network::NetworkSyncStore,
        range::{RangeBuild, RangeProgress},
    };
    #[test]
    fn sql_range_rebind_with_live_snapshot_preserves_binding_and_summary() {
        let directory = tempfile::tempdir().unwrap();
        let db = database(&directory);
        let repo = EventRepository::new(db, EventDomainId([1; 16])).unwrap();
        repo.initialize_selections().unwrap();
        let event = event(
            &crate::identity::device::DeviceIdentity::generate(),
            1,
            vec![],
            1,
            EventKind::Message,
        );
        repo.append(&event).unwrap();
        let view = repo.open_view(&event.conversation_id).unwrap();
        let selection = repo.begin_selection(&view, 1, 512).unwrap().unwrap();
        let mut build = RangeBuild::<usize>::default();
        build.bind_sql(selection.range_index(0)).unwrap();
        let baseline = build.retained_heap_bytes();
        let mut other = *event.id.as_bytes();
        other[0] ^= 128;
        let mut expected = crate::eventlog::sync::range::index::RangeIndex::default();
        expected.insert(*event.id.as_bytes());
        expected.insert(other);
        build
            .advance_with_page_limit(None, 1, |_, _| {
                Ok(SyncPage {
                    items: vec![event.id],
                    next: Some(1),
                    examined: 1,
                })
            })
            .unwrap();
        assert_eq!(build.retained_heap_bytes() - baseline, 256 * 65);
        build
            .advance(None, |after, _| {
                assert_eq!(after, Some(&1));
                Ok(SyncPage {
                    items: vec![EventId::new(other)],
                    next: None,
                    examined: 1,
                })
            })
            .unwrap();
        assert_eq!(build.retained_heap_bytes(), baseline);
        let snapshot = build.snapshot().unwrap();
        let before = snapshot
            .index()
            .summary(crate::eventlog::sync::range::index::Prefix::root())
            .unwrap();
        assert_eq!(
            before,
            expected.summary(crate::eventlog::sync::range::index::Prefix::root())
        );
        build.bind_sql(selection.range_index(0)).unwrap();
        assert!(matches!(
            build.bind_sql(selection.range_index(1)),
            Err(LogError::StaleCursor)
        ));
        assert_eq!(
            before,
            snapshot
                .index()
                .summary(crate::eventlog::sync::range::index::Prefix::root())
                .unwrap()
        );
    }
    #[test]
    fn sql_range_failed_builder_reuses_namespace_after_bounded_retirement() {
        let directory = tempfile::tempdir().unwrap();
        let db = database(&directory);
        let repo = EventRepository::new(db.clone(), EventDomainId([1; 16])).unwrap();
        repo.initialize_selections().unwrap();
        let event = event(
            &crate::identity::device::DeviceIdentity::generate(),
            1,
            vec![],
            1,
            EventKind::Message,
        );
        repo.append(&event).unwrap();
        let view = repo.open_view(&event.conversation_id).unwrap();
        let selection = repo.begin_selection(&view, 1, 512).unwrap().unwrap();
        let mut build = RangeBuild::<usize>::default();
        build.bind_sql(selection.range_index(0)).unwrap();
        assert!(matches!(
            build
                .advance(None, |after, budget| {
                    let start = after.copied().unwrap_or(0);
                    let end = start + budget.ids;
                    Ok(SyncPage {
                        items: (start..end)
                            .map(|n| {
                                let mut id = [0; 32];
                                id[..8].copy_from_slice(&(n as u64).to_be_bytes());
                                EventId::new(id)
                            })
                            .collect(),
                        next: Some(end),
                        examined: budget.ids,
                    })
                })
                .unwrap(),
            RangeProgress::More
        ));
        let count = || {
            db.read(|c|c.query_row("SELECT count(*) FROM participant_work.participant_sync_range_ids WHERE view=?1",[selection.id.as_slice()],|r|r.get::<_,i64>(0)).map_err(LogError::from)).unwrap()
        };
        assert_eq!(count(), 128);
        assert!(
            build
                .advance(None, |_, _| Err(LogError::StaleCursor))
                .is_err()
        );
        assert!(build.snapshot().is_none());
        let mut prior = count();
        let mut rebuilt = false;
        for _ in 0..8 {
            let result = build
                .advance(Some(0), |_, _| {
                    rebuilt = true;
                    Ok(SyncPage {
                        items: vec![],
                        next: None,
                        examined: 0,
                    })
                })
                .unwrap();
            let current = count();
            assert!(current <= prior);
            assert!(prior - current <= 128);
            prior = current;
            if rebuilt {
                assert!(matches!(result, RangeProgress::Ready { count: 0, .. }));
                break;
            }
        }
        assert!(rebuilt);
        assert_eq!(count(), 0);
    }
}

#[cfg(test)]
mod cache_charge_tests {
    use super::*;
    fn fixture() -> Connection {
        let c = Connection::open_in_memory().unwrap();
        c.execute_batch("ATTACH ':memory:' AS participant_work")
            .unwrap();
        initialize_selection_schema(&c, SelectionStorage::Runtime).unwrap();
        c.execute(
            "INSERT INTO participant_work.participant_sync_views(id,owner,domain) VALUES(?1,?2,?3)",
            params![
                [1u8; 16].as_slice(),
                [2u8; 16].as_slice(),
                [3u8; 16].as_slice()
            ],
        )
        .unwrap();
        c
    }
    fn charge(c: &Connection) -> i64 {
        c.query_row(
            "SELECT bytes FROM participant_work.participant_sync_cache_charge WHERE view=?1",
            [[1u8; 16].as_slice()],
            |r| r.get(0),
        )
        .unwrap()
    }
    #[test]
    fn cache_charge_is_indexed_scalar_and_conservative_across_context_growth_and_delete() {
        let c = fixture();
        assert_eq!(charge(&c), 65536);
        c.execute(
            "INSERT INTO participant_work.participant_sync_have VALUES(?1,?2)",
            params![[1u8; 16].as_slice(), [4u8; 32].as_slice()],
        )
        .unwrap();
        assert_eq!(charge(&c), 65536 + 256);
        c.execute(
            "INSERT OR REPLACE INTO participant_work.participant_sync_have VALUES(?1,?2)",
            params![[1u8; 16].as_slice(), [4u8; 32].as_slice()],
        )
        .unwrap();
        assert_eq!(
            charge(&c),
            65536 + 256,
            "replacing the same scalar row does not grow its charge"
        );
        c.execute(
            "INSERT INTO participant_work.participant_sync_progress VALUES(?1,zeroblob(10))",
            [[1u8; 16].as_slice()],
        )
        .unwrap();
        let initial = charge(&c);
        assert_eq!(initial, 65536 + 512 + 10);
        c.execute("UPDATE participant_work.participant_sync_progress SET context=zeroblob(100) WHERE view=?1",[[1u8;16].as_slice()]).unwrap();
        assert_eq!(charge(&c), initial + 90);
        c.execute("INSERT OR REPLACE INTO participant_work.participant_sync_progress VALUES(?1,zeroblob(1000))",[[1u8;16].as_slice()]).unwrap();
        assert!(charge(&c) >= 65536 + 512 + 1000);
        let prior = charge(&c);
        c.execute(
            "UPDATE participant_work.participant_sync_progress SET context=x'00' WHERE view=?1",
            [[1u8; 16].as_slice()],
        )
        .unwrap();
        c.execute(
            "DELETE FROM participant_work.participant_sync_have WHERE view=?1",
            [[1u8; 16].as_slice()],
        )
        .unwrap();
        assert_eq!(charge(&c), prior);
        let plan:String=c.query_row("EXPLAIN QUERY PLAN SELECT bytes FROM participant_work.participant_sync_cache_charge WHERE view=?1",[[1u8;16].as_slice()],|r|r.get(3)).unwrap();
        assert!(
            plan.contains("SEARCH") && plan.contains("PRIMARY KEY"),
            "{plan}"
        );
        assert!(!plan.contains("SCAN"), "{plan}");
    }
    #[test]
    fn cache_charge_covers_sql_range_rows_without_recharging_replaced_nodes() {
        use super::super::tests::{database, event};
        use crate::eventlog::sync::{network::NetworkSyncStore, range::index::RangeRead};
        let directory = tempfile::tempdir().unwrap();
        let db = database(&directory);
        let repo = EventRepository::new(db.clone(), EventDomainId([1; 16])).unwrap();
        repo.initialize_selections().unwrap();
        let event = event(
            &crate::identity::device::DeviceIdentity::generate(),
            1,
            vec![],
            1,
            EventKind::Message,
        );
        repo.append(&event).unwrap();
        let view = repo.open_view(&event.conversation_id).unwrap();
        let selection = repo.begin_selection(&view, 1, 512).unwrap().unwrap();
        let bytes = || repo.selection_cache_bytes(&selection).unwrap();
        let changes = || db.read(|c| Ok(c.total_changes())).unwrap();
        let stored = || {
            db.read(|c| {
                c.query_row(
                    "SELECT (SELECT count(*) FROM participant_work.participant_sync_range_ids WHERE view=?1)
                          + (SELECT count(*) FROM participant_work.participant_sync_range_nodes WHERE view=?1)",
                    [selection.id.as_slice()],
                    |row| row.get::<_, i64>(0).map(|n| usize::try_from(n).unwrap()),
                )
                .map_err(LogError::from)
            })
            .unwrap()
        };
        let base = bytes();
        let mut source = selection.range_index(0);
        let mut receiver = selection.range_index(1);
        let page: Vec<_> = (0..65u8).map(|n| [n.reverse_bits(); 32]).collect();
        let before = changes();
        source.insert_page(&[], true).unwrap();
        assert_eq!(changes(), before);
        source.insert_page(&page[..32], true).unwrap();
        let first = stored();
        assert_eq!(first, 95);
        assert_eq!(bytes(), base + 256 * first);
        assert_eq!(changes() - before, first as u64 + 1, "one charge per page");
        for part in [&page[32..64], &page[64..]] {
            source.insert_page(part, true).unwrap();
            assert_eq!(bytes(), base + 256 * stored());
        }
        receiver.insert_page(&page[..1], true).unwrap();
        let both = bytes();
        assert_eq!(both, base + 256 * stored());
        // The sorted page inserts this new ID before hitting the duplicate.
        let new = [1; 32];
        assert!(source.insert_page(&[new, page[1]], true).is_err());
        assert!(!source.contains(&new).unwrap());
        assert_eq!(bytes(), both);
        // Fail the final accounting write after inserting the page.
        let set_charge = |n: i64| {
            db.selection_work_transaction(|tx| {
                tx.execute(
                    "UPDATE participant_work.participant_sync_cache_charge SET bytes=?1 WHERE view=?2",
                    params![n, selection.id.as_slice()],
                )?;
                Ok(())
            })
            .unwrap();
        };
        set_charge(i64::MAX);
        let rows = stored();
        assert!(source.insert_page(&[new], true).is_err());
        assert_eq!(stored(), rows);
        assert!(!source.contains(&new).unwrap());
        set_charge(both as i64);
        source.insert_page(&[new], false).unwrap();
        assert_eq!(bytes(), both + 3 * 256);
        let peak = bytes();
        assert!(!source.clear_step().unwrap());
        assert_eq!(bytes(), peak);
        assert!(source.clear_step().unwrap());
        assert_eq!(bytes(), peak, "clearing a lane cannot refund a charge");
        source.insert_page(&page[..1], false).unwrap();
        assert_eq!(bytes(), peak + 2 * 256);
        assert!(receiver.contains(&page[0]).unwrap());
    }
    #[test]
    fn cache_charge_schema_is_runtime_only_and_retired_with_its_view() {
        let c = fixture();
        initialize_selection_schema(&c, SelectionStorage::LegacyMain).unwrap();
        let main:i64=c.query_row("SELECT count(*) FROM main.sqlite_master WHERE name LIKE 'participant_sync_charge_%' OR name='participant_sync_cache_charge'",[],|r|r.get(0)).unwrap();
        assert_eq!(main, 0);
        c.execute(
            "UPDATE participant_work.participant_sync_views SET retired=1 WHERE id=?1",
            [[1u8; 16].as_slice()],
        )
        .unwrap();
        let before = c.total_changes();
        assert_eq!(
            cleanup_on(&c, EventDomainId([3; 16]), [2; 16], 1).unwrap(),
            Cleanup::Partial
        );
        assert_eq!(c.total_changes() - before, 1);
        let charges: i64 = c
            .query_row(
                "SELECT count(*) FROM participant_work.participant_sync_cache_charge",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(charges, 0);
        let views: i64 = c
            .query_row(
                "SELECT count(*) FROM participant_work.participant_sync_views",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(
            views, 1,
            "one-row cleanup budget leaves the view for the next turn"
        );
    }
}

#[cfg(test)]
mod sdk_reader_contract_tests {
    use super::super::tests::{database, event};
    use super::*;
    use crate::eventlog::sync::{
        network::NetworkSyncStore,
        range::index::{RangeIndex, RangeRead},
    };
    use mesh_replication::{
        range::{Checkpoint, Prefix, Progress},
        reader::{self, PrepareError, ReaderLimits, ReaderSource},
    };

    #[tokio::test]
    async fn sdk_prepared_reader_uses_sql_snapshot_and_atomic_host_callback() {
        let directory = tempfile::tempdir().unwrap();
        let repository =
            EventRepository::new(database(&directory), EventDomainId([1; 16])).unwrap();
        repository.initialize_selections().unwrap();
        let signer = crate::identity::device::DeviceIdentity::generate();
        let first = event(&signer, 1, vec![], 1, EventKind::Message);
        let second = event(&signer, 2, vec![first.id], 2, EventKind::Message);
        repository.append(&first).unwrap();
        let view = repository.open_view(&first.conversation_id).unwrap();
        let selection = repository.begin_selection(&view, 1, 512).unwrap().unwrap();
        let mut local = selection.range_index(0);
        local.insert_page(&[*first.id.as_bytes()], true).unwrap();
        let mut remote = RangeIndex::default();
        remote.insert(*first.id.as_bytes());
        remote.insert(*second.id.as_bytes());
        let source = ReaderSource {
            scope: *first.conversation_id.as_bytes(),
            authority: [2; 32],
            view: [3; 32],
            revision: remote.revision(),
        };
        let checkpoint =
            Checkpoint::for_reader(source.scope, source.authority, &local, source.revision)
                .unwrap();
        let prepared = reader::prepare(
            &checkpoint,
            &local,
            source,
            ReaderLimits::default(),
            || true,
            async |p| Ok::<_, ()>(remote.frame(source.scope, source.view, p)),
        )
        .await
        .unwrap();
        assert_eq!(prepared.missing(), &[*second.id.as_bytes()]);
        let allowed = std::cell::Cell::new(false);
        let commit = || {
            repository.database.transaction(|tx| {
                assert!(!tx.is_autocommit());
                if !allowed.get() {
                    return Err(LogError::StaleCursor);
                }
                repository.append_on(tx, &second)?;
                Ok(())
            })
        };
        assert!(prepared.commit(|_| commit()).is_err());
        assert!(repository.get(&second.id).unwrap().is_none());
        assert_eq!(checkpoint.next_query(), Some(Prefix::root()));
        allowed.set(true);
        let prepared = reader::prepare(
            &checkpoint,
            &local,
            source,
            ReaderLimits::default(),
            || true,
            async |p| Ok::<_, ()>(remote.frame(source.scope, source.view, p)),
        )
        .await
        .unwrap();
        let (next, difference) = prepared.commit(|_| commit()).unwrap();
        assert_eq!(difference.progress, Progress::Complete);
        assert_eq!(repository.get(&second.id).unwrap(), Some(second));
        assert_eq!(
            local.summary(Prefix::root()).unwrap().count,
            1,
            "the selected index retains its finite cut"
        );
        drop(selection);
        assert!(matches!(
            reader::prepare(
                &next,
                &local,
                source,
                ReaderLimits::default(),
                || true,
                async |_| panic!("retired SQL selection cannot query")
            )
            .await,
            Err(PrepareError::<LogError, ()>::Read(LogError::StaleCursor))
        ));
    }
}
