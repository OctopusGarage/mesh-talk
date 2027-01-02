//! Derived filename inventory on the existing profile connection. The encrypted
//! file remains the byte authority; stale locators never imply readable bytes.
use super::{ConversationId, invalid};
use crate::{
    eventlog::LogError,
    storage::profile::{context::ProfileStorage, manifest},
};
use rusqlite::{Connection, OptionalExtension, params};
use std::{
    path::Path,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
const GC_RECHECK: Duration =
    Duration::from_secs(crate::node::participant_runtime::FILE_REPAIR_INTERVAL_SECS);
const SCHEMA:&str="
CREATE TABLE media_namespaces(id INTEGER PRIMARY KEY,locator TEXT NOT NULL,owner TEXT NOT NULL,imported INTEGER NOT NULL CHECK(imported IN(0,1)),revision INTEGER NOT NULL CHECK(typeof(revision)='integer' AND revision>=0),entries INTEGER NOT NULL CHECK(typeof(entries)='integer' AND entries>=0),gc_active INTEGER NOT NULL CHECK(gc_active IN(0,1)),gc_through INTEGER NOT NULL CHECK(gc_through>=0),gc_requested INTEGER NOT NULL CHECK(gc_requested>=0),gc_after TEXT,UNIQUE(locator,owner));
CREATE TABLE media_files(namespace INTEGER NOT NULL REFERENCES media_namespaces(id),name TEXT NOT NULL CHECK(length(CAST(name AS BLOB)) BETWEEN 1 AND 255),file BLOB NOT NULL CHECK(length(file)=32),legacy INTEGER NOT NULL CHECK(legacy IN(0,1)),partial INTEGER NOT NULL CHECK(partial IN(0,1)),revision INTEGER NOT NULL CHECK(typeof(revision)='integer' AND revision>0),PRIMARY KEY(namespace,name)) WITHOUT ROWID;
CREATE INDEX media_file_ids ON media_files(namespace,file,name);
CREATE INDEX media_legacy_files ON media_files(namespace,name) WHERE legacy=1;
";
// With cold or skewed statistics SQLite can otherwise walk every filename
// in the namespace to satisfy ORDER BY, even on a missing file ID.
const EXACT_FILE_PAGE: &str = "SELECT name,file,legacy,partial,revision
    FROM media_files INDEXED BY media_file_ids
    WHERE namespace=CAST(?1 AS INTEGER) AND file=CAST(?2 AS BLOB)
    AND name>coalesce(?3,'') ORDER BY name LIMIT 32";

fn io(error: LogError) -> std::io::Error {
    std::io::Error::other(error)
}
#[derive(Clone, Debug)]
pub(super) struct MediaEntry {
    pub name: String,
    pub file: ConversationId,
    pub legacy: bool,
    pub partial: bool,
    pub revision: i64,
}
fn entry(row: &rusqlite::Row<'_>) -> Result<MediaEntry, LogError> {
    let file: Vec<u8> = row.get(1)?;
    let value = MediaEntry {
        name: row.get(0)?,
        file: ConversationId::new(
            file.try_into()
                .map_err(|_| LogError::CorruptFile("invalid media locator ID".into()))?,
        ),
        legacy: row.get(2)?,
        partial: row.get(3)?,
        revision: row.get(4)?,
    };
    validate_locator(&value.name, value.file, value.partial)?;
    Ok(value)
}
fn validate_locator(name: &str, file: ConversationId, partial: bool) -> Result<(), LogError> {
    let mut components = Path::new(name).components();
    if !matches!(components.next(), Some(std::path::Component::Normal(_)))
        || components.next().is_some()
        || name.contains('/')
        || name.contains('\\')
        || (partial && !name.ends_with(".part"))
    {
        return Err(LogError::CorruptFile("invalid media filename".into()));
    }
    let original = if partial {
        &name[..name.len() - 5]
    } else {
        name
    };
    let stem = Path::new(original)
        .file_stem()
        .and_then(|value| value.to_str())
        .ok_or_else(|| LogError::CorruptFile("invalid media filename".into()))?;
    let mut bytes = [0; 32];
    if stem.len() != 64
        || hex::decode_to_slice(stem, &mut bytes).is_err()
        || bytes != *file.as_bytes()
    {
        return Err(LogError::CorruptFile(
            "media filename identity mismatch".into(),
        ));
    }
    Ok(())
}
pub(super) struct MediaIndex {
    profile: Arc<ProfileStorage>,
    namespace: i64,
    limit: Option<usize>,
    idle_gc: Mutex<Option<(u64, Instant)>>,
}
impl MediaIndex {
    pub(super) fn open(
        profile: Arc<ProfileStorage>,
        dir: &Path,
        owner: &str,
        limit: Option<usize>,
    ) -> std::io::Result<Self> {
        let canonical = std::fs::canonicalize(dir)?;
        let relative = canonical
            .strip_prefix(profile.root())
            .map_err(|_| invalid("media directory is outside its profile"))?;
        let locator = relative
            .to_str()
            .ok_or_else(|| invalid("media directory is not UTF-8"))?;
        let namespace=profile.database().transaction(|c|{
   let present:bool=c.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='media_namespaces')",[],|r|r.get(0))?;
   if !present{c.execute_batch(SCHEMA)?;}
   manifest::validate_ddl(c,SCHEMA)?;
   c.execute("INSERT OR IGNORE INTO media_namespaces(locator,owner,imported,revision,entries,gc_active,gc_through,gc_requested) VALUES(?1,?2,0,0,0,0,0,0)",params![locator,owner])?;
   Ok(c.query_row("SELECT id FROM media_namespaces WHERE locator=?1 AND owner=?2",params![locator,owner],|r|r.get(0))?)
  }).map_err(io)?;
        Ok(Self {
            profile,
            namespace,
            limit,
            idle_gc: Mutex::new(None),
        })
    }
    pub(super) fn imported(&self) -> std::io::Result<bool> {
        self.profile
            .database()
            .read(|c| {
                Ok(c.query_row(
                    "SELECT imported FROM media_namespaces WHERE id=?1",
                    [self.namespace],
                    |r| r.get(0),
                )?)
            })
            .map_err(io)
    }
    pub(super) fn finish_import(&self) -> std::io::Result<()> {
        self.profile
            .database()
            .transaction(|c| {
                c.execute(
                    "UPDATE media_namespaces SET imported=1 WHERE id=?1",
                    [self.namespace],
                )?;
                Ok(())
            })
            .map_err(io)
    }
    pub(super) fn revision(&self) -> std::io::Result<i64> {
        self.profile
            .database()
            .read(|c| {
                Ok(c.query_row(
                    "SELECT revision FROM media_namespaces WHERE id=?1",
                    [self.namespace],
                    |r| r.get(0),
                )?)
            })
            .map_err(io)
    }
    fn increment_on(&self, c: &Connection) -> Result<i64, LogError> {
        c.query_row("UPDATE media_namespaces SET revision=revision+1 WHERE id=?1 AND revision<9223372036854775807 RETURNING revision",[self.namespace],|r|r.get(0)).optional()?.ok_or(LogError::RepositoryCounterExhausted)
    }
    /// Reserve a locator before publication. A failed write leaves retryable
    /// metadata and preserves the prior plaintext eligibility, if any.
    pub(super) fn register(
        &self,
        name: &str,
        file: ConversationId,
        partial: bool,
        legacy: Option<bool>,
    ) -> std::io::Result<()> {
        self.profile
            .database()
            .media_locator_transaction(|c| self.register_on(c, name, file, partial, legacy))
            .map_err(io)
    }

    /// A streamed publication needs both locators before opening the part.
    /// Rejecting the second reservation must also release the first one.
    pub(super) fn reserve_stream(
        &self,
        name: &str,
        part: &str,
        file: ConversationId,
    ) -> std::io::Result<()> {
        self.profile
            .database()
            .media_locator_transaction(|c| {
                self.register_on(c, name, file, false, None)?;
                self.register_on(c, part, file, true, Some(false))
            })
            .map_err(io)
    }

    fn register_on(
        &self,
        c: &Connection,
        name: &str,
        file: ConversationId,
        partial: bool,
        legacy: Option<bool>,
    ) -> Result<(), LogError> {
        validate_locator(name, file, partial)?;
        let old: Option<bool> = c
            .query_row(
                "SELECT legacy FROM media_files WHERE namespace=?1 AND name=?2",
                params![self.namespace, name],
                |r| r.get(0),
            )
            .optional()?;
        if old.is_none() {
            let limit = i64::try_from(self.limit.unwrap_or(i64::MAX as usize))
                .map_err(|_| LogError::InvalidPageBudget)?;
            if c.execute(
                "UPDATE media_namespaces SET entries=entries+1 WHERE id=?1 AND entries<?2",
                params![self.namespace, limit],
            )? != 1
            {
                return Err(LogError::AdmissionRejected(
                    "media directory entry limit".into(),
                ));
            }
        }
        let revision = self.increment_on(c)?;
        c.execute(
            "INSERT INTO media_files VALUES(?1,?2,?3,?4,?5,?6)
             ON CONFLICT(namespace,name) DO UPDATE SET file=excluded.file,legacy=excluded.legacy,
             partial=excluded.partial,revision=excluded.revision",
            params![
                self.namespace,
                name,
                file.as_bytes().as_slice(),
                legacy.or(old).unwrap_or(false),
                partial,
                revision
            ],
        )?;
        Ok(())
    }

    pub(super) fn complete(&self, name: &str) -> std::io::Result<()> {
        self.profile
            .database()
            .media_locator_transaction(|c| self.complete_on(c, name))
            .map_err(io)
    }

    /// Only after the rename and parent sync. On failure the two locators
    /// remain recoverable together, including legacy migration state.
    pub(super) fn complete_stream(&self, name: &str, part: &str) -> std::io::Result<()> {
        self.profile
            .database()
            .media_locator_transaction(|c| {
                self.complete_on(c, name)?;
                self.remove_on(c, part, None)
            })
            .map_err(io)
    }

    fn complete_on(&self, c: &Connection, name: &str) -> Result<(), LogError> {
        c.execute(
            "UPDATE media_files SET legacy=0 WHERE namespace=?1 AND name=?2 AND legacy=1",
            params![self.namespace, name],
        )?;
        Ok(())
    }

    pub(super) fn remove(&self, name: &str, expected: Option<i64>) -> std::io::Result<()> {
        self.profile
            .database()
            .media_locator_transaction(|c| self.remove_on(c, name, expected))
            .map_err(io)
    }

    fn remove_on(&self, c: &Connection, name: &str, expected: Option<i64>) -> Result<(), LogError> {
        let count = c.execute(
            "DELETE FROM media_files WHERE namespace=?1 AND name=?2 AND (?3 IS NULL OR revision=?3)",
            params![self.namespace, name, expected],
        )?;
        if count != 0 {
            self.increment_on(c)?;
            c.execute(
                "UPDATE media_namespaces SET entries=entries-?2 WHERE id=?1",
                params![self.namespace, count as i64],
            )?;
        }
        Ok(())
    }
    #[track_caller]
    pub(super) fn exact(
        &self,
        file: ConversationId,
        after: Option<&str>,
    ) -> std::io::Result<Vec<MediaEntry>> {
        self.profile
            .database()
            .read(|c| {
                #[cfg(test)]
                super::PRESENCE_READS.set(super::PRESENCE_READS.get() + 1);
                let mut query = c.prepare_cached(EXACT_FILE_PAGE)?;
                let mut rows =
                    query.query(params![self.namespace, file.as_bytes().as_slice(), after])?;
                let mut page = Vec::new();
                while let Some(row) = rows.next()? {
                    page.push(entry(row)?);
                }
                Ok(page)
            })
            .map_err(io)
    }
    /// Fetch a bounded set of locators. Never infer absence from a truncated page.
    #[track_caller]
    pub(super) fn presence_page(
        &self,
        files: &[ConversationId],
    ) -> std::io::Result<Option<Vec<MediaEntry>>> {
        self.profile
            .database()
            .read(|c| {
                #[cfg(test)]
                super::PRESENCE_READS.set(super::PRESENCE_READS.get() + 1);
                let mut query = c.prepare_cached(PRESENCE_PAGE)?;
                query.raw_bind_parameter(1, self.namespace)?;
                for i in 0..super::PRESENCE_BATCH {
                    query.raw_bind_parameter(
                        i + 2,
                        files.get(i).map(|file| file.as_bytes().as_slice()),
                    )?;
                }
                let mut rows = query.raw_query();
                let mut entries = Vec::new();
                while let Some(row) = rows.next()? {
                    if entries.len() == super::PRESENCE_BATCH {
                        return Ok(None);
                    }
                    entries.push(entry(row)?);
                }
                Ok(Some(entries))
            })
            .map_err(io)
    }

    pub(super) fn page(
        &self,
        after: Option<&str>,
        revision: Option<i64>,
    ) -> std::io::Result<Vec<MediaEntry>> {
        self.profile.database().read(|c|{
   if let Some(revision)=revision {let current:i64=c.query_row("SELECT revision FROM media_namespaces WHERE id=?1",[self.namespace],|r|r.get(0))?;if current!=revision{return Err(LogError::StaleCursor);}}
   let prior:Option<Vec<u8>>=if let Some(after)=after {
       Some(c.query_row("SELECT file FROM media_files WHERE namespace=?1 AND name=?2",params![self.namespace,after],|row|row.get(0)).optional()?.ok_or(LogError::StaleCursor)?)
   } else {None};
   let seek=if prior.is_some(){"AND (file,name)>(?2,?3)"}else{"AND ?2 IS NULL AND ?3 IS NULL"};
   let mut query=c.prepare(&format!("SELECT name,file,legacy,partial,revision FROM media_files INDEXED BY media_file_ids WHERE namespace=?1 {seek} ORDER BY file,name LIMIT 32"))?;
   let mut rows=query.query(params![self.namespace,prior,after])?;let mut page=Vec::new();while let Some(row)=rows.next()?{page.push(entry(row)?);}Ok(page)
  }).map_err(io)
    }
    /// Cleanup deletes its own cursor row, so seek by the immutable name value
    /// rather than resolving the previous row as export pagination requires.
    pub(super) fn prune_page(&self, after: Option<&str>) -> std::io::Result<Vec<MediaEntry>> {
        self.profile.database().read(|c| {
            let mut query = c.prepare("SELECT name,file,legacy,partial,revision FROM media_files WHERE namespace=?1 AND name>coalesce(?2,'') ORDER BY name LIMIT 32")?;
            let mut rows = query.query(params![self.namespace, after])?;
            let mut page = Vec::new();
            while let Some(row) = rows.next()? {
                page.push(entry(row)?);
            }
            Ok(page)
        }).map_err(io)
    }
    pub(super) fn has_legacy(&self) -> std::io::Result<bool> {
        self.profile
            .database()
            .read(|c| {
                Ok(c.query_row(
                    "SELECT EXISTS(SELECT 1 FROM media_files WHERE namespace=?1 AND legacy=1)",
                    [self.namespace],
                    |r| r.get(0),
                )?)
            })
            .map_err(io)
    }
    pub(super) fn unchanged(&self, entry: &MediaEntry) -> std::io::Result<bool> {
        self.profile.database().read(|c|Ok(c.query_row("SELECT EXISTS(SELECT 1 FROM media_files WHERE namespace=?1 AND name=?2 AND revision=?3)",params![self.namespace,entry.name,entry.revision],|r|r.get(0))?)).map_err(io)
    }
    /// Startup and offline favorite removal request a new cutoff. This
    /// ordinary profile transaction invalidates idle hints in every handle.
    pub(super) fn schedule_gc(&self) -> std::io::Result<()> {
        self.profile.database().transaction(|c|{c.execute("UPDATE media_namespaces SET gc_requested=revision,gc_through=CASE WHEN gc_active=0 THEN revision ELSE gc_through END,gc_after=CASE WHEN gc_active=0 THEN NULL ELSE gc_after END,gc_active=1 WHERE id=?1",[self.namespace])?;Ok(())}).map_err(io)
    }
    /// None means inactive. A live but empty page still needs a durable
    /// completion. Retain neither deletion authority nor an active cursor.
    fn observe_gc<T>(
        &self,
        read: impl FnOnce(&Connection) -> Result<Option<T>, LogError>,
    ) -> std::io::Result<Option<T>> {
        let db = self.profile.database();
        let prior = self.idle_gc.try_lock().ok().and_then(|hint| *hint);
        if let Some((epoch, observed)) = prior
            && observed.elapsed() < GC_RECHECK
            && db.with_source_epoch(epoch, || ()).is_some()
        {
            return Ok(None);
        }
        // Never hold the hint while waiting on the database. A racing
        // writer makes the pre-read epoch stale, even through another handle.
        let stamp = (db.source_epoch(), Instant::now());
        let result = db.read(read);
        if let Ok(mut hint) = self.idle_gc.try_lock() {
            *hint = matches!(result, Ok(None)).then_some(stamp);
        }
        result.map_err(io)
    }
    pub(super) fn gc_page(&self) -> std::io::Result<Option<Vec<MediaEntry>>> {
        self.observe_gc(|c|{
   let (active,after):(bool,Option<String>)=c.query_row("SELECT gc_active,gc_after FROM media_namespaces WHERE id=?1",[self.namespace],|r|Ok((r.get(0)?,r.get(1)?)))?;
   if !active{return Ok(None);}
   // Limit scanned metadata, including post-cutoff rows, before filtering.
   let mut query=c.prepare("SELECT name,file,legacy,partial,revision FROM media_files WHERE namespace=?1 AND name>coalesce(?2,'') ORDER BY name LIMIT 32")?;
   let mut rows=query.query(params![self.namespace,after])?;let mut page=Vec::new();
   while let Some(row)=rows.next()?{let item=entry(row)?;page.push(item);}
   Ok(Some(page))
  })
    }
    pub(super) fn gc_eligible(&self, entry: &MediaEntry) -> std::io::Result<bool> {
        self.profile.database().read(|c|Ok(c.query_row("SELECT EXISTS(SELECT 1 FROM media_namespaces n JOIN media_files f ON f.namespace=n.id WHERE n.id=?1 AND n.gc_active=1 AND f.name=?2 AND f.revision=?3 AND f.revision<=n.gc_through)",params![self.namespace,entry.name,entry.revision],|r|r.get(0))?)).map_err(io)
    }
    pub(super) fn advance_gc(&self, after: Option<&str>) -> std::io::Result<()> {
        self.profile.database().transaction(|c|{
  if let Some(after)=after{c.execute("UPDATE media_namespaces SET gc_after=?2 WHERE id=?1 AND gc_active=1",params![self.namespace,after])?;}else{c.execute("UPDATE media_namespaces SET gc_active=(gc_requested>gc_through),gc_through=gc_requested,gc_after=NULL WHERE id=?1 AND gc_active=1",[self.namespace])?;}Ok(())
 }).map_err(io)
    }
    pub(super) fn gc_pending(&self) -> std::io::Result<bool> {
        self.observe_gc(|c| {
            let active: bool = c.query_row(
                "SELECT gc_active FROM media_namespaces WHERE id=?1",
                [self.namespace],
                |r| r.get(0),
            )?;
            Ok(active.then_some(()))
        })
        .map(|work| work.is_some())
    }
}

// Keep a single statement shape for short tails. Bind unused slots to NULL.
const PRESENCE_PAGE: &str = "SELECT name,file,legacy,partial,revision
    FROM media_files INDEXED BY media_file_ids
    WHERE namespace=CAST(?1 AS INTEGER) AND file IN (
        ?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,
        ?18,?19,?20,?21,?22,?23,?24,?25,?26,?27,?28,?29,?30,?31,?32,?33)
    LIMIT 33";

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::StatementStatus;

    #[test]
    fn idle_gc_rechecks_after_repair_or_another_handle_schedules_work() {
        let directory = tempfile::tempdir().unwrap();
        let profile = super::super::tests::indexed_profile(directory.path());
        let open = || MediaIndex::open(profile.clone(), directory.path(), "owner", None).unwrap();
        let index = open();
        let writer = open();
        assert!(index.gc_page().unwrap().is_none());
        for _ in 0..32 {
            assert!(
                index
                    .observe_gc::<()>(|_| panic!("idle SQL"))
                    .unwrap()
                    .is_none()
            );
        }
        index.idle_gc.lock().unwrap().as_mut().unwrap().1 -= GC_RECHECK;
        assert!(
            index
                .observe_gc::<()>(|_| Err(LogError::StaleCursor))
                .is_err()
        );
        assert!(index.idle_gc.lock().unwrap().is_none());
        assert!(!index.gc_pending().unwrap());
        writer.schedule_gc().unwrap();
        assert!(index.gc_pending().unwrap());
        assert!(index.gc_page().unwrap().unwrap().is_empty());
        index.advance_gc(None).unwrap();
        assert!(!index.gc_pending().unwrap());
    }

    #[test]
    fn exact_file_page_seeks_past_unrelated_names_without_statistics() -> rusqlite::Result<()> {
        let c = Connection::open_in_memory()?;
        c.execute_batch(SCHEMA)?;
        c.execute_batch(
            "INSERT INTO media_namespaces VALUES(1,'test','test',1,1,2048,0,0,0,NULL);
             WITH RECURSIVE ids(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM ids WHERE n<2048)
             INSERT INTO media_files SELECT 1,printf('%04d',n),zeroblob(32),0,0,1 FROM ids;",
        )?;
        let mut query = c.prepare_cached(EXACT_FILE_PAGE)?;
        for analyze in [false, true] {
            if analyze {
                c.execute_batch("ANALYZE")?;
            }
            let mut presence = c.prepare_cached(PRESENCE_PAGE)?;
            assert_eq!(presence.parameter_count(), super::super::PRESENCE_BATCH + 1);
            presence.raw_bind_parameter(1, 1)?;
            for i in 2..=presence.parameter_count() {
                presence.raw_bind_parameter(i, [i as u8; 32])?;
            }
            assert!(presence.raw_query().next()?.is_none());
            assert_eq!(presence.reset_status(StatementStatus::Sort), 0);
            assert!(presence.reset_status(StatementStatus::VmStep) < 1500);
            for after in [None, Some("0020")] {
                let mut rows = query.query(params![1, &[7u8; 32], after])?;
                assert!(rows.next()?.is_none());
                drop(rows);
                assert!(query.reset_status(StatementStatus::VmStep) < 100);
                assert_eq!(query.reset_status(StatementStatus::Sort), 0);
            }
            let names = query
                .query_map(params![1, &[0u8; 32], "2010"], |row| {
                    row.get::<_, String>(0)
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            assert_eq!(names.len(), 32);
            assert_eq!(names[0], "2011");
            assert_eq!(names[31], "2042");
            assert!(query.reset_status(StatementStatus::VmStep) < 1000);
            assert_eq!(query.reset_status(StatementStatus::Sort), 0);
        }
        Ok(())
    }
}
