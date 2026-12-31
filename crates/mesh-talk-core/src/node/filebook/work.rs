//! Durable bounded download scheduling. New validated offers enqueue in their
//! transaction; policy changes scan only metadata and completion uses exact ACKs.
use super::indexed::{IndexedFileBook, active, blob, invalid};
use crate::eventlog::{ConversationId, EventId, LogError};
use crate::storage::profile::{context::ProfileStorage, participant::event_ownership};
use rusqlite::{Connection, params};
use std::sync::Arc;

pub(super) const SCHEMA:&str="
CREATE TABLE file_download_scan(account BLOB PRIMARY KEY CHECK(length(account)=32),policy BLOB CHECK(policy IS NULL OR length(policy)=8),after_file BLOB CHECK(after_file IS NULL OR length(after_file)=32),done INTEGER NOT NULL CHECK(done IN(0,1)),next_ticket INTEGER NOT NULL CHECK(typeof(next_ticket)='integer' AND next_ticket>0)) WITHOUT ROWID;
CREATE TABLE file_download_pending(account BLOB NOT NULL CHECK(length(account)=32),file BLOB NOT NULL CHECK(length(file)=32),ticket INTEGER NOT NULL CHECK(typeof(ticket)='integer' AND ticket>0),revision INTEGER NOT NULL CHECK(typeof(revision)='integer' AND revision>0),PRIMARY KEY(account,file),FOREIGN KEY(account,file) REFERENCES file_book_bindings(account,file)) WITHOUT ROWID;
CREATE INDEX file_download_tickets ON file_download_pending(account,ticket,file);
";
#[derive(Clone, Copy)]
pub(crate) struct FileDownload {
    pub file: ConversationId,
    pub revision: i64,
}
pub(in crate::node) struct DownloadTurn {
    pub frontier: i64,
    pub jobs: Vec<FileDownload>,
    pub has_more: bool,
}

pub(in crate::node) struct DownloadSchedule {
    pub pending: bool,
    pub preparing: bool,
}

const DOWNLOAD_BATCH: usize = 8;
const SCAN_PAGE: usize = 128;

// Cast the parameters, leaving the indexed columns bare. On the bundled
// SQLite build these range and LIMIT bindings otherwise recompile on each run.
pub(super) const SCAN_FILES_SQL: &str =
    "SELECT b.file FROM file_book_bindings b JOIN file_download_scan s ON s.account=b.account
     WHERE b.account=CAST(?1 AS BLOB) AND b.offers>0 AND s.done=0 AND b.file>coalesce(s.after_file,x'')
     ORDER BY b.file LIMIT CAST(?2 AS INTEGER)";
pub(super) const PAGE_TICKETS_SQL: &str = "SELECT ticket,file,revision FROM file_download_pending
     WHERE account=CAST(?1 AS BLOB) AND ticket>=CAST(?2 AS INTEGER) AND ticket<CAST(?3 AS INTEGER)
     ORDER BY ticket,file LIMIT CAST(?4 AS INTEGER)";
pub(super) const CLAIM_FILES_SQL: &str = "SELECT file,revision FROM file_download_pending
     WHERE account=CAST(?1 AS BLOB) ORDER BY ticket,file LIMIT CAST(?2 AS INTEGER)";

// Reserve a contiguous range in the transaction that installs the rows.
// The schema rejects a non-integer or overflowed next_ticket.
fn reserve_tickets(
    c: &Connection,
    account: &[u8; 32],
    count: usize,
) -> Result<std::ops::Range<i64>, LogError> {
    let count = i64::try_from(count).map_err(|_| invalid("invalid ticket count"))?;
    let end: i64 = c
        .prepare_cached(
            "UPDATE file_download_scan SET next_ticket=next_ticket+?2
             WHERE account=?1 RETURNING next_ticket",
        )?
        .query_row(params![account.as_slice(), count], |row| row.get(0))?;
    Ok(end - count..end)
}

pub(super) fn enqueue_on(c: &Connection, file: ConversationId) -> Result<(), LogError> {
    enqueue(c, &active(c)?, &[file], false)
}

fn enqueue(
    c: &Connection,
    account: &[u8; 32],
    files: &[ConversationId],
    refresh_ticket: bool,
) -> Result<(), LogError> {
    if files.is_empty() {
        return Ok(());
    }
    let tickets = reserve_tickets(c, account, files.len())?;
    let mut insert = c.prepare_cached(
        "INSERT INTO file_download_pending VALUES(?1,?2,?3,1) ON CONFLICT(account,file)
         DO UPDATE SET revision=revision+1,ticket=CASE WHEN ?4 THEN excluded.ticket ELSE file_download_pending.ticket END",
    )?;
    for (file, ticket) in files.iter().zip(tickets) {
        insert.execute(params![
            account.as_slice(),
            file.as_bytes().as_slice(),
            ticket,
            refresh_ticket
        ])?;
    }
    Ok(())
}

impl IndexedFileBook {
    pub(crate) fn request_download(&self, file: ConversationId) -> Result<(), LogError> {
        self.profile.database().transaction(|c| {
            self.check(c)?;
            let live: bool = c.query_row(
                "SELECT EXISTS(SELECT 1 FROM file_book_bindings WHERE account=?1 AND file=?2 AND offers>0)",
                params![self.account.as_slice(), file.as_bytes().as_slice()],
                |r| r.get(0),
            )?;
            if live {
                enqueue(c, &self.account, &[file], true)?;
            }
            Ok(())
        })
    }

    /// The consent transaction already checked the active owner. Both handles
    /// must belong to that same profile and account incarnation.
    pub(in crate::node) fn check_download_owner(
        &self,
        profile: &Arc<ProfileStorage>,
        owner: &event_ownership::ParticipantEventOwner,
    ) -> Result<(), LogError> {
        if !Arc::ptr_eq(profile, &self.profile) || self.receive_owner.as_ref() != Some(owner) {
            return Err(LogError::StaleCursor);
        }
        Ok(())
    }

    /// A decision affects exactly the file bound to this live offer. Advance
    /// the scan marker only if it already covered the preceding policy.
    /// An unstarted scan, a missed preference change or a partial page keeps
    /// its own recovery path. The decision and new ticket commit together.
    pub(in crate::node) fn queue_decision_on(
        &self,
        c: &Connection,
        file: ConversationId,
        event: EventId,
        previous: u64,
    ) -> Result<(), LogError> {
        let account = self.account.as_slice();
        let live: bool = c.prepare_cached(
            "SELECT EXISTS(SELECT 1 FROM file_book_offers WHERE account=?1 AND event=?2 AND file=?3)",
        )?.query_row(params![account,event.as_bytes().as_slice(),file.as_bytes().as_slice()], |r| r.get(0))?;
        if !live {
            return Err(LogError::StaleCursor);
        }
        enqueue(c, &self.account, &[file], true)?;
        c.prepare_cached("UPDATE file_download_scan SET policy=?1 WHERE account=?2 AND policy=?3")?
            .execute(params![
                (previous + 1).to_be_bytes().as_slice(),
                account,
                previous.to_be_bytes().as_slice()
            ])?;
        Ok(())
    }

    pub(in crate::node) fn request_download_scan_on(
        &self,
        c: &Connection,
        generation: u64,
    ) -> Result<(), LogError> {
        c.execute(
            "UPDATE file_download_scan SET policy=?1,after_file=NULL,done=0
             WHERE account=?2 AND policy IS NOT ?1",
            params![generation.to_be_bytes().as_slice(), self.account.as_slice()],
        )?;
        Ok(())
    }

    /// Capture the demand frontier after discovery and before ticket rotation.
    /// No manifest reads, consent decisions or network waits inside this turn.
    pub(in crate::node) fn begin_download_turn_on(
        &self,
        c: &Connection,
        generation: u64,
    ) -> Result<DownloadTurn, LogError> {
        let frontier = self.discover_downloads_on(c, generation)?;
        let (jobs, has_more) = self.claim_downloads_on(c)?;
        Ok(DownloadTurn {
            frontier,
            jobs,
            has_more,
        })
    }

    #[cfg(test)]
    pub(super) fn begin_download_turn(&self, generation: u64) -> Result<DownloadTurn, LogError> {
        self.profile.database().transaction(|c| {
            self.check(c)?;
            self.begin_download_turn_on(c, generation)
        })
    }

    #[cfg(test)]
    pub(crate) fn discover_downloads(&self, generation: u64) -> Result<(), LogError> {
        self.profile.database().transaction(|c| {
            self.check(c)?;
            self.discover_downloads_on(c, generation).map(|_| ())
        })
    }

    fn discover_downloads_on(&self, c: &Connection, generation: u64) -> Result<i64, LogError> {
        let (complete, frontier): (bool, i64) = c
            .prepare_cached(
                "SELECT policy IS ?2 AND done=1, next_ticket
                 FROM file_download_scan WHERE account=?1",
            )?
            .query_row(
                params![self.account.as_slice(), generation.to_be_bytes().as_slice()],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?;
        if complete {
            return Ok(frontier);
        }
        self.request_download_scan_on(c, generation)?;
        let files = {
            let mut statement = c.prepare_cached(SCAN_FILES_SQL)?;
            let mut rows = statement.query(params![self.account.as_slice(), SCAN_PAGE as i64])?;
            let mut files = Vec::new();
            while let Some(row) = rows.next()? {
                files.push(ConversationId::new(blob(row, 0)?));
            }
            files
        };
        enqueue(c, &self.account, &files, false)?;
        Ok(c.query_row(
            "UPDATE file_download_scan SET after_file=coalesce(?1,after_file),done=?2
             WHERE account=?3 RETURNING next_ticket",
            params![
                files.last().map(|file| file.as_bytes().as_slice()),
                files.len() < SCAN_PAGE,
                self.account.as_slice()
            ],
            |row| row.get(0),
        )?)
    }

    /// Observe both scheduling decisions against the same account and snapshot.
    /// Only the scan cursors can make progress without a sender or a key.
    pub(in crate::node) fn download_schedule(&self) -> Result<DownloadSchedule, LogError> {
        self.profile.database().read(|c| {
            self.check(c)?;
            Ok(c.prepare_cached(
                "SELECT EXISTS(SELECT 1 FROM file_download_scan WHERE account=?1 AND done=0)
                     OR EXISTS(SELECT 1 FROM retained_events WHERE domain=?2 AND commit_ordinal>
                         COALESCE((SELECT after_commit FROM file_receive_scan WHERE account=?1),-1)),
                        EXISTS(SELECT 1 FROM file_download_pending WHERE account=?1)
                     OR EXISTS(SELECT 1 FROM file_receive_pending WHERE account=?1)",
            )?.query_row(
                params![self.account.as_slice(), event_ownership::DOMAIN.as_slice()],
                |row| {
                    let preparing: bool = row.get(0)?;
                    let queued: bool = row.get(1)?;
                    Ok(DownloadSchedule { preparing, pending: preparing || queued })
                },
            )?)
        })
    }

    pub(crate) fn download_ticket_frontier(&self) -> Result<i64, LogError> {
        self.profile.database().read(|c| {
            self.check(c)?;
            Ok(c.query_row(
                "SELECT next_ticket FROM file_download_scan WHERE account=?1",
                [self.account.as_slice()],
                |row| row.get(0),
            )?)
        })
    }

    /// Read a bounded page of one demand observation without rotating tickets.
    /// The returned cursor advances only over examined tickets.
    pub(crate) fn download_ticket_page(
        &self,
        start: i64,
        end: i64,
    ) -> Result<(Vec<FileDownload>, i64), LogError> {
        self.profile.database().read(|c| {
            self.check(c)?;
            let mut statement = c.prepare_cached(PAGE_TICKETS_SQL)?;
            let mut rows = statement.query(params![
                self.account.as_slice(),
                start,
                end,
                DOWNLOAD_BATCH as i64
            ])?;
            let mut jobs = Vec::with_capacity(DOWNLOAD_BATCH);
            let mut next = start;
            while let Some(row) = rows.next()? {
                next = row.get::<_, i64>(0)?.saturating_add(1);
                jobs.push(FileDownload {
                    file: ConversationId::new(blob(row, 1)?),
                    revision: row.get(2)?,
                });
            }
            if jobs.len() < DOWNLOAD_BATCH {
                next = end;
            }
            Ok((jobs, next))
        })
    }

    #[cfg(test)]
    pub(crate) fn claim_downloads(&self) -> Result<Vec<FileDownload>, LogError> {
        self.profile.database().transaction(|c| {
            self.check(c)?;
            self.claim_downloads_on(c).map(|(jobs, _)| jobs)
        })
    }

    fn claim_downloads_on(&self, c: &Connection) -> Result<(Vec<FileDownload>, bool), LogError> {
        let mut selected = Vec::new();
        let mut has_more = false;
        {
            let mut statement = c.prepare_cached(CLAIM_FILES_SQL)?;
            let mut rows = statement.query(params![
                self.account.as_slice(),
                (DOWNLOAD_BATCH + 1) as i64
            ])?;
            while let Some(row) = rows.next()? {
                let work = FileDownload {
                    file: ConversationId::new(blob(row, 0)?),
                    revision: row.get(1)?,
                };
                // Validate the lookahead too, but never grow the returned page for it.
                if selected.len() == DOWNLOAD_BATCH {
                    has_more = true;
                    break;
                }
                selected.push(work);
            }
        }
        // Rotate only if the lookahead row proves another file is waiting.
        if has_more {
            let tickets = reserve_tickets(c, &self.account, selected.len())?;
            let mut update = c.prepare_cached(
                "UPDATE file_download_pending SET ticket=?1 WHERE account=?2 AND file=?3",
            )?;
            for (work, ticket) in selected.iter().zip(tickets) {
                update.execute(params![
                    ticket,
                    self.account.as_slice(),
                    work.file.as_bytes().as_slice()
                ])?;
            }
        }
        Ok((selected, has_more))
    }

    pub(crate) fn finish_download(&self, work: FileDownload) -> Result<(), LogError> {
        if work.revision < 1 {
            return Err(invalid("invalid download acknowledgement"));
        }
        self.profile.database().transaction(|c| {
            self.check(c)?;
            c.execute(
                "DELETE FROM file_download_pending WHERE account=?1 AND file=?2 AND revision=?3",
                params![
                    self.account.as_slice(),
                    work.file.as_bytes().as_slice(),
                    work.revision
                ],
            )?;
            Ok(())
        })
    }
}
