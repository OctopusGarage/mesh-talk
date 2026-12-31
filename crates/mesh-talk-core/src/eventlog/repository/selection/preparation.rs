//! Resumable participant selection writes. Every call has a finite row/edge
//! budget; current policy state belongs to the caller, selected identities here.
use super::*;

// Fixed-key lookups bind typed expressions so STAT4 can reuse the plan
// across ranks and edges. Keep the indexed columns bare and policy live.
macro_rules! parents {
    ($table:literal) => {concat!(
        "SELECT p.parent,EXISTS(SELECT 1 FROM participant_work.", $table,
        " a WHERE a.view=CAST(?3 AS BLOB) AND a.id=p.parent) FROM retained_event_parents p ",
        "WHERE p.domain=CAST(?1 AS BLOB) AND p.child=CAST(?2 AS BLOB) AND p.parent>COALESCE(CAST(?4 AS BLOB),x'') ORDER BY p.parent LIMIT CAST(?5 AS INTEGER)"
    )};
}
fn parents_sql(receipts_only: bool) -> &'static str {
    if receipts_only {
        parents!("participant_sync_receipts")
    } else {
        parents!("participant_sync_rows")
    }
}

const RETAINED_BEFORE_CUTOFF: &str =
    "SELECT EXISTS(SELECT 1 FROM retained_events WHERE domain=CAST(?1 AS BLOB)
     AND conversation=CAST(?2 AS BLOB) AND id=CAST(?3 AS BLOB)
     AND commit_ordinal<CAST(?4 AS INTEGER))";

static RANK_HEADER_SQL: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
    let columns = HEADER_COLUMNS
        .split(',')
        .map(|name| format!("e.{name}"))
        .collect::<Vec<_>>()
        .join(",");
    format!(
        "SELECT {columns},e.commit_ordinal,r.rank,e.rowid FROM event_order_rows r LEFT JOIN retained_events e ON e.domain=CAST(?1 AS BLOB) AND e.id=r.id WHERE r.job=CAST(?2 AS BLOB) AND r.rank>=CAST(?3 AS INTEGER) AND r.rank<=CAST(?4 AS INTEGER) ORDER BY r.rank"
    )
});

pub(crate) const MAX_RANK_RUN: usize = 32;
pub(crate) const MAX_MESSAGE_RUN: usize = 16;

// The view is shared by all eight tuples. Anonymous parameters consume
// five fresh bindings per row, in the original input order.
const INSERT_WIDTH: usize = 8;
const _: () = assert!(MAX_MESSAGE_RUN.is_multiple_of(INSERT_WIDTH));
const INSERT_ROW: &str = "INSERT OR IGNORE INTO participant_work.participant_sync_rows
    (view,id,rank,candidate,selected,own) VALUES(?1,?2,?3,?4,?5,?6)";
const INSERT_ROWS: &str = "INSERT OR IGNORE INTO participant_work.participant_sync_rows
    (view,id,rank,candidate,selected,own) VALUES
    (?1,?,?,?,?,?), (?1,?,?,?,?,?), (?1,?,?,?,?,?), (?1,?,?,?,?,?),
    (?1,?,?,?,?,?), (?1,?,?,?,?,?), (?1,?,?,?,?,?), (?1,?,?,?,?,?)";

/// A single bounded read of the current row. The rank cache retains
/// neither SQLite locations nor body bytes.
pub(crate) struct RankPrefix<'a> {
    repo: &'a EventRepository,
    connection: &'a Connection,
    header: &'a EventHeader,
    rowid: Option<i64>,
    committed: Option<CommittedSource>,
    excluded: &'a mut Option<(CommittedSource, &'static [&'static [u8]])>,
}

impl RankPrefix<'_> {
    /// Compare all protocol variants with one bounded BLOB read. Reuse a
    /// mismatch only for the very same marker set and committed version.
    pub(crate) fn matches_any(self, markers: &'static [&'static [u8]]) -> Result<bool, LogError> {
        let length = markers.first().map_or(0, |m| m.len());
        if length == 0
            || length > 64
            || length > self.header.ciphertext_bytes
            || markers.iter().any(|m| m.len() != length)
        {
            return Err(LogError::InvalidPageBudget);
        }
        if let Some(version) = self.committed
            && *self.excluded == Some((version, markers))
        {
            return Ok(false);
        }
        let rowid = match self.rowid {
            Some(rowid) => rowid,
            None => self
                .repo
                .visible_event_rowid_on(self.connection, &self.header.id)?,
        };
        let mut buffer = [0; 64];
        let output = &mut buffer[..length];
        self.repo
            .read_ciphertext_prefix_on(self.connection, self.header, rowid, output)?;
        if markers.contains(&&*output) {
            return Ok(true);
        }
        *self.excluded = self.committed.map(|version| (version, markers));
        Ok(false)
    }
}

impl EventHeader {
    /// Only content rows that cannot change the selection reducer for
    /// subsequent ranks. Receipt and parent checks remain independent.
    pub(crate) fn is_batchable_content(&self) -> bool {
        matches!(
            self.kind,
            EventKind::Message
                | EventKind::Edit
                | EventKind::Delete
                | EventKind::React
                | EventKind::ReadMarker
                | EventKind::FileManifest
                | EventKind::Profile
        )
    }
}

const _: () = assert!(MAX_MESSAGE_RUN == 16);
// Drive one exact seek per input slot, including repeated IDs. The unique
// (domain, id) key permits exactly one match per retained slot. Padding
// cannot match and a gap anywhere rejects the entire transaction.
const RETAINED_PAGE: &str = "WITH input(id) AS (VALUES
    (?4),(?5),(?6),(?7),(?8),(?9),(?10),(?11),
    (?12),(?13),(?14),(?15),(?16),(?17),(?18),(?19))
    SELECT count(*) FROM input CROSS JOIN retained_events AS e INDEXED BY retained_events_ids
    WHERE input.id IS NOT NULL AND e.domain=CAST(?1 AS BLOB)
      AND e.conversation=CAST(?2 AS BLOB) AND e.id=input.id
      AND e.commit_ordinal<CAST(?3 AS INTEGER)";

// SQL row order need not match rank order. A second edge for any slot
// invalidates the whole page.
const RUN_PARENTS_SQL: &str = "WITH input(slot,child) AS (VALUES
    (0,?3),(1,?4),(2,?5),(3,?6),(4,?7),(5,?8),(6,?9),(7,?10),
    (8,?11),(9,?12),(10,?13),(11,?14),(12,?15),(13,?16),(14,?17),(15,?18))
    SELECT input.slot,p.parent,EXISTS(
      SELECT 1 FROM participant_work.participant_sync_rows a
      WHERE a.view=CAST(?2 AS BLOB) AND a.id=p.parent)
    FROM input CROSS JOIN retained_event_parents p
    WHERE input.child IS NOT NULL AND p.domain=CAST(?1 AS BLOB) AND p.child=input.child
    LIMIT 17";

pub(crate) struct SelectionRow {
    pub header: EventHeader,
    pub rank: i64,
    pub candidate: bool,
    pub selected: bool,
    pub own: bool,
    pub receipt: bool,
}
#[derive(Default)]
pub(crate) struct ParentStep {
    pub after: Option<EventId>,
    pub examined: usize,
    pub closed: bool,
    pub complete: bool,
}
impl EventRepository {
    /// `None` means one retirement page was drained. The asynchronous session
    /// yields before retrying; cancelled history cannot grow beside a new view.
    pub(crate) fn begin_selection(
        &self,
        view: &NetworkView,
        max_views: usize,
        rows: usize,
    ) -> Result<Option<Selection>, LogError> {
        crate::eventlog::sync::network::scan_limit(rows)?;
        let pending = self.selection_cleanup_pending()?;
        if pending
            && self.database.selection_work_transaction(|c| {
                cleanup_pending_on(c, self.domain, self.selection_owner, rows)
            })? != Cleanup::Idle
        {
            return Ok(None);
        }
        let admission = SelectionAdmission::acquire(&self.selection_admission, max_views)?;
        let selection = Selection {
            id: *uuid::Uuid::new_v4().as_bytes(),
            domain: self.domain,
            owner: self.selection_owner,
            database: self.database.clone(),
            admission: Some(admission),
            admission_counter: self.selection_admission.clone(),
            admission_limit: max_views,
            outgoing_prefix: Default::default(),
        };
        self.database.selection_work_transaction(|c| {
            self.validate_network_on(c, view)?;
            c.execute(
                "INSERT INTO participant_work.participant_sync_views(id,owner,domain) VALUES(?1,?2,?3)",
                params![
                    selection.id.as_slice(),
                    self.selection_owner.as_slice(),
                    self.domain.0.as_slice()
                ],
            )?;
            Ok(())
        })?;
        Ok(Some(selection))
    }
    pub(crate) fn selected_contains(
        &self,
        selection: &Selection,
        id: EventId,
    ) -> Result<bool, LogError> {
        self.database.read(|c| {
            self.require_selection_on(c, selection)?;
            c.query_row(
                "SELECT EXISTS(SELECT 1 FROM participant_work.participant_sync_rows WHERE view=?1 AND id=?2)",
                params![selection.id.as_slice(), id.as_bytes().as_slice()],
                |r| r.get(0),
            )
            .map_err(Into::into)
        })
    }
    /// Parent count is not an admission limit. A legal event with more parents
    /// resumes from this edge cursor, without allocating its complete parent Vec.
    pub(crate) fn selection_parents_step(
        &self,
        selection: &Selection,
        view: &NetworkView,
        event: EventId,
        after: Option<EventId>,
        (receipts_only, pending): (bool, &[SelectionRow]),
        edges: usize,
    ) -> Result<ParentStep, LogError> {
        let limit = crate::eventlog::sync::network::scan_limit(edges)?;
        self.database.read(|c| {
            self.validate_committed_view_on(c, view, None)?;
            self.selection_parents_on(
                c,
                selection,
                event,
                after,
                (receipts_only, pending),
                (edges, limit),
            )
        })
    }

    fn selection_parents_on(
        &self,
        c: &Connection,
        selection: &Selection,
        event: EventId,
        after: Option<EventId>,
        (receipts_only, pending): (bool, &[SelectionRow]),
        (edges, limit): (usize, i64),
    ) -> Result<ParentStep, LogError> {
        self.require_selection_on(c, selection)?;
        // Cache only the two statement shapes. Each execution checks
        // this view and the current transaction's selected parents.
        let mut stmt = c.prepare_cached(parents_sql(receipts_only))?;
        let mut rows = stmt.query(params![
            self.domain.0.as_slice(),
            event.as_bytes().as_slice(),
            selection.id.as_slice(),
            after.map(|id| *id.as_bytes()),
            limit
        ])?;
        let mut result = ParentStep {
            closed: true,
            ..Default::default()
        };
        while let Some(row) = rows.next()? {
            if result.examined == edges {
                return Ok(result);
            }
            result.after = Some(EventId::new(blob(row, 0)?));
            result.examined += 1;
            if !row.get::<_, bool>(1)?
                && !pending.iter().any(|accepted| {
                    accepted.header.id == result.after.expect("examined parent")
                        && (!receipts_only || accepted.receipt)
                })
            {
                result.closed = false;
                result.complete = true;
                return Ok(result);
            }
        }
        result.complete = true;
        Ok(result)
    }
    pub(crate) fn selected_ids_page(
        &self,
        selection: &Selection,
        after: Option<EventId>,
        rows: usize,
    ) -> Result<Vec<EventId>, LogError> {
        let limit = i64::try_from(rows)
            .ok()
            .filter(|n| *n > 0)
            .ok_or(LogError::InvalidPageBudget)?;
        self.database.read(|c| {
            self.require_selection_on(c,selection)?;
            let mut stmt=c.prepare("SELECT id FROM participant_work.participant_sync_rows WHERE view=?1 AND id>COALESCE(?2,x'') ORDER BY id LIMIT ?3")?;
            let mut result=Vec::new();let mut rows=stmt.query(params![selection.id.as_slice(),after.map(|id|*id.as_bytes()),limit])?;
            while let Some(row)=rows.next()? {result.push(EventId::new(blob(row,0)?));}
            Ok(result)
        })
    }
}

#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
pub(crate) struct AncestryProgress {
    pub rank: i64,
    pub parent_after: Option<EventId>,
}
impl EventRepository {
    #[cfg(test)]
    pub(crate) fn selection_rank_header(
        &self,
        view: &NetworkView,
        job: [u8; 16],
        rank: i64,
        require_finite_prefix: bool,
    ) -> Result<Option<EventHeader>, LogError> {
        Ok(self
            .selection_rank_run(view, job, rank, 1, require_finite_prefix, |_, _| Ok(false))?
            .1)
    }

    /// The visitor may classify immutable fields and read one bounded prefix
    /// through the supplied handle. It must not acquire locks or reenter storage.
    /// Return the count and first unconsumed header.
    pub(crate) fn selection_rank_run(
        &self,
        view: &NetworkView,
        job: [u8; 16],
        start: i64,
        limit: usize,
        require_finite_prefix: bool,
        consume: impl FnMut(EventHeader, RankPrefix<'_>) -> Result<bool, LogError>,
    ) -> Result<(usize, Option<EventHeader>), LogError> {
        self.database.read(|c| {
            self.rank_run_on(c, view, job, (start, limit), require_finite_prefix, consume)
        })
    }

    /// Read consecutive content headers within one step. An unresolved
    /// single parent can still be admitted by an earlier row in this run.
    /// Body-dependent rows and wider DAGs keep the resumable scalar path.
    /// The predicate is pure and may not acquire locks or reenter storage.
    pub(crate) fn selection_rank_and_parents(
        &self,
        view: &NetworkView,
        job: [u8; 16],
        (rank, finite, limit): (i64, bool, usize),
        selection: &Selection,
        (pending, edges): (&[SelectionRow], usize),
        mut defer_parents: impl FnMut(&EventHeader, RankPrefix<'_>) -> Result<bool, LogError>,
    ) -> Result<Vec<(EventHeader, Option<ParentStep>)>, LogError> {
        if !(1..=MAX_MESSAGE_RUN).contains(&limit) || limit > edges {
            return Err(LogError::InvalidPageBudget);
        }
        self.database.read(|c| {
            let mut run = Vec::new();
            let mut deferred = false;
            let (_, boundary) =
                self.rank_run_on(c, view, job, (rank, limit), finite, |header, prefix| {
                    let batchable =
                        limit > 1 && header.is_batchable_content() && header.parent_count <= 1;
                    if !batchable && !run.is_empty() {
                        return Ok(false);
                    }
                    deferred = defer_parents(&header, prefix)?;
                    if !batchable || deferred {
                        return Ok(false);
                    }
                    if run.is_empty() {
                        run.reserve_exact(limit);
                    }
                    run.push((header, None));
                    Ok(true)
                })?;
            if run.len() < limit && boundary.is_none() {
                return Err(LogError::StaleCursor);
            }
            if run.is_empty() {
                let header = boundary.ok_or(LogError::StaleCursor)?;
                let parents = if deferred {
                    None
                } else {
                    let limit = crate::eventlog::sync::network::scan_limit(edges)?;
                    Some(self.selection_parents_on(
                        c,
                        selection,
                        header.id,
                        None,
                        (false, pending),
                        (edges, limit),
                    )?)
                };
                return Ok(vec![(header, parents)]);
            }
            // Membership on disk is stable under this guard. Only the caller
            // can decide whether a preceding message passes live policy.
            self.require_selection_on(c, selection)?;
            // Keep small runs on the scalar plan to avoid padding and
            // scanning a full slot table for a short suffix.
            if run.len() >= 8 {
                let mut args = [None; MAX_MESSAGE_RUN + 2];
                args[0] = Some(self.domain.0.as_slice());
                args[1] = Some(selection.id.as_slice());
                for (slot, (header, _)) in args[2..].iter_mut().zip(&run) {
                    *slot = Some(header.id.as_bytes().as_slice());
                }
                let mut stmt = c.prepare_cached(RUN_PARENTS_SQL)?;
                let mut rows = stmt.query(rusqlite::params_from_iter(args))?;
                while let Some(row) = rows.next()? {
                    let (_, step) = run
                        .get_mut(row.get::<_, usize>(0)?)
                        .ok_or(LogError::StaleCursor)?;
                    if step.is_some() {
                        return Err(LogError::StaleCursor);
                    }
                    let id = EventId::new(blob(row, 1)?);
                    *step = Some(ParentStep {
                        after: Some(id),
                        examined: 1,
                        closed: row.get::<_, bool>(2)? || pending.iter().any(|r| r.header.id == id),
                        complete: true,
                    });
                }
                for (header, step) in &mut run {
                    let step = step.get_or_insert_with(|| ParentStep {
                        closed: true,
                        complete: true,
                        ..Default::default()
                    });
                    if step.examined != header.parent_count {
                        return Err(LogError::StaleCursor);
                    }
                }
                return Ok(run);
            }
            let mut stmt = c.prepare_cached(parents_sql(false))?;
            for (header, parents) in &mut run {
                let mut step = ParentStep {
                    complete: true,
                    closed: true,
                    ..Default::default()
                };
                let mut rows = stmt.query(params![
                    self.domain.0.as_slice(),
                    header.id.as_bytes().as_slice(),
                    selection.id.as_slice(),
                    Option::<[u8; 32]>::None,
                    2i64
                ])?;
                if let Some(row) = rows.next()? {
                    let id = EventId::new(blob(row, 0)?);
                    step.after = Some(id);
                    step.examined = 1;
                    step.closed =
                        row.get::<_, bool>(1)? || pending.iter().any(|row| row.header.id == id);
                    if rows.next()?.is_some() {
                        return Err(LogError::StaleCursor);
                    }
                }
                if header.parent_count != step.examined {
                    return Err(LogError::StaleCursor);
                }
                *parents = Some(step);
            }
            Ok(run)
        })
    }

    fn rank_run_on(
        &self,
        c: &Connection,
        view: &NetworkView,
        job: [u8; 16],
        (start, limit): (i64, usize),
        require_finite_prefix: bool,
        mut skip: impl FnMut(EventHeader, RankPrefix<'_>) -> Result<bool, LogError>,
    ) -> Result<(usize, Option<EventHeader>), LogError> {
        if start < 0 || !(1..=MAX_RANK_RUN).contains(&limit) {
            return Err(LogError::InvalidPageBudget);
        }
        let end = start
            .checked_add(limit as i64 - 1)
            .ok_or(LogError::InvalidPageBudget)?;
        #[cfg(test)]
        self.rank_header_reads
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let (committed, _) = self.validated_view_source_on(c, view, Some(job))?;
        const SLOTS: usize = 256;
        let epoch = self.database.source_epoch();
        // The run is shorter than the slot ring, so filling a miss cannot
        // displace a later rank in this run. Never wait on the cache.
        let slot = |rank: i64| (rank as usize ^ usize::from(job[0])) % SLOTS;
        let cached = |slots: &[Option<RankedHeader>], offset: usize| {
            let rank = start + offset as i64;
            let index = slot(rank);
            slots
                .get(index)?
                .as_ref()
                .filter(|entry| {
                    entry.job == job && entry.rank == rank && entry.source_epoch == epoch
                })
                .map(|_| index)
        };
        let mut skipped = |entry: &mut RankedHeader, rowid| -> Result<bool, LogError> {
            if require_finite_prefix && entry.commit >= view.binding.cutoff {
                return Err(LogError::StaleCursor);
            }
            // The joined row was just read for this domain. Only the exact
            // conversation validated above can use its rowid directly.
            if entry.header.conversation != view.binding.conversation {
                return Err(LogError::StaleCursor);
            }
            skip(
                entry.header,
                RankPrefix {
                    repo: self,
                    connection: c,
                    header: &entry.header,
                    rowid,
                    committed,
                    excluded: &mut entry.excluded_prefix,
                },
            )
        };
        let mut offset = 0;
        let mut slots = self.rank_headers.try_lock().ok();
        let mut scan_end = limit;
        if let Some(slots) = slots.as_deref_mut() {
            while offset < limit
                && let Some(index) = cached(slots, offset)
            {
                let entry = slots[index].as_mut().ok_or(LogError::StaleCursor)?;
                if !skipped(entry, None)? {
                    return Ok((offset, Some(entry.header)));
                }
                offset += 1;
            }
            if offset == limit {
                return Ok((limit, None));
            }
            // Probe only cache keys here. Visit headers in order, including
            // cutoff and control boundaries. Keep one SQL range across holes.
            while scan_end > offset + 1 && cached(slots, scan_end - 1).is_some() {
                scan_end -= 1;
            }
        }
        let mut statement = c.prepare_cached(&RANK_HEADER_SQL)?;
        let mut rows = statement.query(params![
            self.domain.0.as_slice(),
            job.as_slice(),
            start + offset as i64,
            end - (limit - scan_end) as i64
        ])?;
        while offset < scan_end {
            let Some(row) = rows.next()? else {
                if scan_end < limit {
                    // A known higher rank rules out a normal end of history.
                    return Err(LogError::StaleCursor);
                }
                return Ok((offset, None));
            };
            let rank = start + offset as i64;
            if row.get::<_, i64>(13)? != rank {
                return Err(LogError::StaleCursor);
            }
            #[cfg(test)]
            self.network_header_fetches
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let mut entry = RankedHeader {
                job,
                rank,
                source_epoch: epoch,
                commit: nonnegative(row.get(12)?)?,
                header: read_header(row)?,
                excluded_prefix: None,
            };
            let consumed = skipped(&mut entry, Some(row.get(14)?))?;
            if let Some(slots) = slots.as_mut() {
                if slots.is_empty() {
                    slots.resize(SLOTS, None);
                }
                slots[slot(rank)] = Some(entry);
            }
            if !consumed {
                return Ok((offset, Some(entry.header)));
            }
            offset += 1;
        }
        if let Some(mut slots) = slots {
            for offset in scan_end..limit {
                let index = cached(&slots, offset).ok_or(LogError::StaleCursor)?;
                let entry = slots[index].as_mut().ok_or(LogError::StaleCursor)?;
                if !skipped(entry, None)? {
                    return Ok((offset, Some(entry.header)));
                }
            }
        }
        Ok((limit, None))
    }
    pub(in crate::eventlog::repository) fn require_selection_order_on(
        &self,
        c: &Connection,
        view: &NetworkView,
        job: [u8; 16],
    ) -> Result<(), LogError> {
        let valid: bool = c.prepare_cached("SELECT EXISTS(SELECT 1 FROM event_order_current o JOIN event_conversations e ON e.domain=o.domain AND e.conversation=o.conversation WHERE o.domain=?1 AND o.conversation=?2 AND o.order_kind=0 AND o.job=?3 AND o.source_revision=e.revision AND e.lifecycle=0)")?.query_row(
            params![self.domain.0.as_slice(), view.binding.conversation.as_bytes().as_slice(), job.as_slice()],
            |row| row.get(0),
        )?;
        if !valid {
            return Err(LogError::StaleCursor);
        }
        Ok(())
    }
    pub(crate) fn clear_selection_marks_step(
        &self,
        selection: &Selection,
        rows: usize,
    ) -> Result<usize, LogError> {
        let rows = crate::eventlog::sync::network::scan_limit(rows)? - 1;
        self.database.selection_work_transaction(|c|{self.require_selection_on(c,selection)?;Ok(c.execute("DELETE FROM participant_work.participant_sync_ancestors WHERE view=?1 AND id IN (SELECT id FROM participant_work.participant_sync_ancestors WHERE view=?1 LIMIT ?2)",params![selection.id.as_slice(),rows])?)})
    }
    pub(crate) fn mark_selection_ancestors(
        &self,
        selection: &Selection,
        ids: &[EventId],
    ) -> Result<(), LogError> {
        self.database.selection_work_transaction(|c| {
            self.require_selection_on(c, selection)?;
            let mut stmt = c.prepare(
                "INSERT OR IGNORE INTO participant_work.participant_sync_ancestors VALUES(?1,?2)",
            )?;
            for id in ids {
                stmt.execute(params![selection.id.as_slice(), id.as_bytes().as_slice()])?;
            }
            Ok(())
        })
    }
    pub(crate) fn selection_is_ancestor(
        &self,
        selection: &Selection,
        id: EventId,
    ) -> Result<bool, LogError> {
        self.database.read(|c| {
            self.require_selection_on(c, selection)?;
            c.query_row(
                "SELECT EXISTS(SELECT 1 FROM participant_work.participant_sync_ancestors WHERE view=?1 AND id=?2)",
                params![selection.id.as_slice(), id.as_bytes().as_slice()],
                |r| r.get(0),
            )
            .map_err(Into::into)
        })
    }
    /// Reverse canonical order visits a marked child before every parent. The
    /// cursor includes the current parent's key so arbitrarily wide vertices
    /// cannot exceed a turn's edge budget.
    pub(crate) fn selection_ancestors_step(
        &self,
        selection: &Selection,
        view: &NetworkView,
        job: [u8; 16],
        progress: &mut AncestryProgress,
        budget: crate::eventlog::sync::network::PreparationBudget,
    ) -> Result<crate::eventlog::sync::network::PreparationStep, LogError> {
        budget.validate()?;
        budget.rows_for_bytes(64)?;
        let (next,step)=self.database.selection_work_transaction(|c| {
            self.require_selection_on(c,selection)?;self.validate_network_on(c,view)?;self.require_selection_order_on(c,view,job)?;
            let mut next=*progress;let mut step=crate::eventlog::sync::network::PreparationStep::default();
            while next.rank>=0 && step.rows<budget.rows && step.edges<budget.edges && step.bytes+64<=budget.bytes {
                let (id,marked):(Vec<u8>,bool)=c.query_row("SELECT id,EXISTS(SELECT 1 FROM participant_work.participant_sync_ancestors a WHERE a.view=?3 AND a.id=r.id) FROM event_order_rows r WHERE job=?1 AND rank=?2",params![job.as_slice(),next.rank,selection.id.as_slice()],|r|Ok((r.get(0)?,r.get(1)?)))?;
                if marked {
                    let limit=(budget.edges-step.edges).min((budget.bytes-step.bytes)/64);
                    if limit==0 {break;}
                    let mut stmt=c.prepare("SELECT parent FROM retained_event_parents WHERE domain=?1 AND child=?2 AND parent>COALESCE(?3,x'') ORDER BY parent LIMIT ?4")?;
                    let parents=stmt.query_map(params![self.domain.0.as_slice(),id,next.parent_after.map(|id|*id.as_bytes()),limit as i64],|r|r.get::<_,Vec<u8>>(0))?.collect::<Result<Vec<_>,_>>()?;
                    for parent in &parents {c.execute("INSERT OR IGNORE INTO participant_work.participant_sync_ancestors VALUES(?1,?2)",params![selection.id.as_slice(),parent])?;}
                    step.edges+=parents.len();step.bytes+=parents.len()*64;
                    if parents.len()==limit {next.parent_after=parents.last().map(|id|id.as_slice().try_into().map(EventId::new).map_err(|_|corrupt("invalid ancestor id"))).transpose()?;continue;}
                }
                next.rank-=1;next.parent_after=None;step.rows+=1;step.bytes+=32;
            }
            step.ready=next.rank<0;
            Ok((next,step))
        })?;
        *progress = next;
        Ok(step)
    }
    pub(crate) fn selection_departure(
        &self,
        selection: &Selection,
        pass: i64,
        member: &str,
        event: EventId,
    ) -> Result<(), LogError> {
        self.database.selection_work_transaction(|c| {
            self.require_selection_on(c, selection)?;
            c.execute(
                "INSERT OR IGNORE INTO participant_work.participant_sync_departures VALUES(?1,?2,?3,?4)",
                params![
                    selection.id.as_slice(),
                    pass,
                    member,
                    event.as_bytes().as_slice()
                ],
            )?;
            Ok(())
        })
    }
    pub(crate) fn selection_departure_page(
        &self,
        selection: &Selection,
        pass: i64,
        member: &str,
        after: Option<EventId>,
        limit: usize,
    ) -> Result<Vec<(EventId, bool)>, LogError> {
        let limit = crate::eventlog::sync::network::scan_limit(limit)? - 1;
        self.database.read(|c| {
            self.require_selection_on(c,selection)?;
            let mut stmt=c.prepare("SELECT event,EXISTS(SELECT 1 FROM participant_work.participant_sync_ancestors a WHERE a.view=d.view AND a.id=d.event) FROM participant_work.participant_sync_departures d WHERE view=?1 AND pass=?2 AND member=?3 AND event>COALESCE(?4,x'') ORDER BY event LIMIT ?5")?;
            let mut rows=stmt.query(params![selection.id.as_slice(),pass,member,after.map(|id|*id.as_bytes()),limit])?;let mut result=Vec::new();
            while let Some(row)=rows.next()?{result.push((EventId::new(blob(row,0)?),row.get(1)?));}Ok(result)
        })
    }
    pub(crate) fn add_selection_author(
        &self,
        selection: &Selection,
        author: Author,
    ) -> Result<(), LogError> {
        self.database.selection_work_transaction(|c| {
            self.require_selection_on(c, selection)?;
            c.execute(
                "INSERT OR IGNORE INTO participant_work.participant_sync_authors VALUES(?1,?2)",
                params![selection.id.as_slice(), author.ed25519_pub().as_slice()],
            )?;
            Ok(())
        })
    }

    pub(crate) fn selection_has_author(
        &self,
        selection: &Selection,
        author: Author,
    ) -> Result<bool, LogError> {
        self.database.read(|c| {
            self.require_selection_on(c, selection)?;
            c.prepare_cached(
                "SELECT EXISTS(SELECT 1 FROM participant_work.participant_sync_authors WHERE view=CAST(?1 AS BLOB) AND author=CAST(?2 AS BLOB))",
            )?
            .query_row(
                params![selection.id.as_slice(), author.ed25519_pub().as_slice()],
                |r| r.get(0),
            )
            .map_err(Into::into)
        })
    }

    pub(crate) fn clear_selected_rows_step(
        &self,
        selection: &Selection,
        limit: usize,
    ) -> Result<usize, LogError> {
        let limit = crate::eventlog::sync::network::scan_limit(limit)? - 1;
        self.database.selection_work_transaction(|c|{self.require_selection_on(c,selection)?;Ok(c.execute("DELETE FROM participant_work.participant_sync_rows WHERE view=?1 AND id IN (SELECT id FROM participant_work.participant_sync_rows WHERE view=?1 LIMIT ?2)",params![selection.id.as_slice(),limit])?)})
    }
}

impl EventRepository {
    pub(crate) fn save_selection_progress(
        &self,
        selection: &Selection,
        view: &NetworkView,
        context: &[u8],
    ) -> Result<(), LogError> {
        self.save_selection_batch(selection, view, &[], context)
    }

    fn require_retained_page_on(
        &self,
        c: &Connection,
        view: &NetworkView,
        page: &[SelectionRow],
    ) -> Result<(), LogError> {
        let binding = &view.binding;
        if page
            .iter()
            .any(|row| row.header.conversation != binding.conversation)
        {
            return Err(LogError::StaleCursor);
        }
        let domain = self.domain.0.as_slice();
        let conversation = binding.conversation.as_bytes().as_slice();
        if page.len() < 8 {
            // A short tail costs less than filling and scanning the slot table.
            let mut stmt = c.prepare_cached(RETAINED_BEFORE_CUTOFF)?;
            for row in page {
                let args = params![
                    domain,
                    conversation,
                    row.header.id.as_bytes().as_slice(),
                    binding.cutoff
                ];
                if !stmt.query_row(args, |r| r.get::<_, bool>(0))? {
                    return Err(LogError::StaleCursor);
                }
            }
            return Ok(());
        }
        let mut args: [&dyn rusqlite::ToSql; MAX_MESSAGE_RUN + 3] =
            [&None::<i64>; MAX_MESSAGE_RUN + 3];
        args[0] = &domain;
        args[1] = &conversation;
        args[2] = &binding.cutoff;
        for (slot, row) in args[3..].iter_mut().zip(page) {
            *slot = row.header.id.as_bytes();
        }
        let matches: usize = c
            .prepare_cached(RETAINED_PAGE)?
            .query_row(&args[..], |r| r.get(0))?;
        if matches != page.len() {
            return Err(LogError::StaleCursor);
        }
        Ok(())
    }

    /// Publish one bounded admission turn and its resume cursor together. The
    /// caller's policy checks remain authoritative; this owner fences retention,
    /// scope and incarnation again before making any buffered decisions durable.
    pub(crate) fn save_selection_batch(
        &self,
        selection: &Selection,
        view: &NetworkView,
        rows: &[SelectionRow],
        context: &[u8],
    ) -> Result<(), LogError> {
        self.database.selection_work_transaction(|c| {
            self.require_selection_on(c, selection)?;
            self.validate_network_on(c, view)?;
            if !rows.is_empty() {
                // This is the only writer for both tables. An existing ID
                // can gain a receipt, so count the two inserts independently.
                let mut added = 0;
                let key = selection.id.as_slice();
                // Use one statement shape per turn. An incomplete final group
                // uses scalar bindings throughout to avoid padding or compiling both.
                let grouped = rows.len().is_multiple_of(INSERT_WIDTH);
                let mut insert = c.prepare_cached(if grouped { INSERT_ROWS } else { INSERT_ROW })?;
                let mut receipts = None;
                for page in rows.chunks(MAX_MESSAGE_RUN) {
                    self.require_retained_page_on(c, view, page)?;
                    if grouped {
                        for block in page.as_chunks::<INSERT_WIDTH>().0 {
                            let mut args: [&dyn rusqlite::ToSql; 1 + 5 * INSERT_WIDTH] =
                                [&key; 1 + 5 * INSERT_WIDTH];
                            for (fields, row) in args[1..].as_chunks_mut::<5>().0.iter_mut().zip(block) {
                                *fields = [
                                    row.header.id.as_bytes(),
                                    &row.rank,
                                    &row.candidate,
                                    &row.selected,
                                    &row.own,
                                ];
                            }
                            added += insert.execute(&args[..])?;
                        }
                    } else {
                        for row in page {
                            added += insert.execute(params![
                                key,
                                row.header.id.as_bytes().as_slice(),
                                row.rank,
                                row.candidate,
                                row.selected,
                                row.own,
                            ])?;
                        }
                    }
                    for row in page.iter().filter(|row| row.receipt) {
                        if receipts.is_none() {
                            receipts = Some(c.prepare_cached(
                                "INSERT OR IGNORE INTO participant_work.participant_sync_receipts VALUES(?1,?2)",
                            )?);
                        }
                        added += receipts.as_mut().expect("prepared receipt").execute(
                            params![key, row.header.id.as_bytes().as_slice()],
                        )?;
                    }
                }
                charge_selection_rows(c, &selection.id, added)?;
            }
            // Repeated observation of the same selected page must not publish
            // another durable cursor. Authority/source checks above still run.
            c.prepare_cached(
                "INSERT INTO participant_work.participant_sync_progress VALUES(?1,?2)
                 ON CONFLICT(view) DO UPDATE SET context=excluded.context
                 WHERE participant_work.participant_sync_progress.context IS NOT excluded.context",
            )?.execute(params![selection.id.as_slice(), context])?;
            Ok(())
        })
    }
    pub(crate) fn selection_progress(
        &self,
        selection: &Selection,
        view: &NetworkView,
    ) -> Result<Option<Vec<u8>>, LogError> {
        self.database.read(|c| {
            self.require_selection_on(c, selection)?;
            self.validate_network_on(c, view)?;
            c.query_row(
                "SELECT context FROM participant_work.participant_sync_progress WHERE view=?1",
                [selection.id.as_slice()],
                |r| r.get(0),
            )
            .optional()
            .map_err(Into::into)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::eventlog::repository::tests::{database, event};
    use crate::eventlog::sync::network::NetworkSyncStore;
    use crate::identity::device::DeviceIdentity;

    #[test]
    fn parent_pages_reuse_view_checks_but_observe_membership_and_retirement() {
        use std::sync::atomic::Ordering;

        let directory = tempfile::tempdir().unwrap();
        let db = database(&directory);
        let repo = EventRepository::new(db.clone(), EventDomainId([1; 16])).unwrap();
        repo.initialize_selections().unwrap();
        let author = DeviceIdentity::generate();
        let root = event(&author, 1, vec![], 1, EventKind::Message);
        let child = event(&author, 2, vec![root.id], 2, EventKind::Message);
        repo.append(&root).unwrap();
        repo.append(&child).unwrap();
        let view = repo.open_view(&root.conversation_id).unwrap();
        let selection = repo.begin_selection(&view, 4, 128).unwrap().unwrap();
        let parents = |receipts| {
            repo.selection_parents_step(&selection, &view, child.id, None, (receipts, &[]), 1)
        };
        repo.validate_view(&view).unwrap();
        repo.scope_queries.store(0, Ordering::Relaxed);
        for _ in 0..128 {
            let step = parents(false).unwrap();
            assert_eq!(step.examined, 1);
            assert!(!step.closed);
        }
        assert_eq!(repo.scope_queries.load(Ordering::Relaxed), 0);
        db.selection_work_transaction(|c| {
            c.execute(
                "INSERT INTO participant_work.participant_sync_rows(view,id,rank,candidate,selected,own)
                 VALUES(?1,?2,0,1,1,0)",
                params![selection.id.as_slice(), root.id.as_bytes().as_slice()],
            )?;
            Ok(())
        }).unwrap();
        assert!(parents(false).unwrap().closed);
        assert!(!parents(true).unwrap().closed);
        assert_eq!(repo.scope_queries.load(Ordering::Relaxed), 0);

        let other = repo.begin_selection(&view, 4, 128).unwrap().unwrap();
        db.selection_work_transaction(|c| {
            c.execute(
                "UPDATE participant_work.participant_sync_views SET retired=1 WHERE id=?1",
                [selection.id.as_slice()],
            )?;
            Ok(())
        })
        .unwrap();
        assert!(matches!(parents(false), Err(LogError::StaleCursor)));
        repo.begin_retirement(&root.conversation_id).unwrap();
        assert!(matches!(
            repo.selection_parents_step(&other, &view, child.id, None, (false, &[]), 1),
            Err(LogError::StaleCursor | LogError::ConversationRetiring)
        ));
    }

    #[test]
    fn selection_retention_checks_are_bounded_and_preserve_the_resume_point() {
        use rusqlite::StatementStatus::Run;
        let directory = tempfile::tempdir().unwrap();
        let db = database(&directory);
        let repo = EventRepository::new(db.clone(), EventDomainId([1; 16])).unwrap();
        repo.initialize_selections().unwrap();
        let author = DeviceIdentity::generate();
        let mut rows = Vec::new();
        for seq in 1..=128 {
            let item = event(&author, seq, vec![], seq, EventKind::Message);
            repo.append(&item).unwrap();
            rows.push(SelectionRow {
                header: repo.header(&item.id).unwrap().unwrap(),
                rank: seq as i64 - 1,
                candidate: seq % 3 != 0,
                selected: seq % 5 == 0,
                own: seq % 7 == 0,
                receipt: seq % 2 == 1,
            });
        }
        let view = repo.open_view(&rows[0].header.conversation).unwrap();
        let selection = repo.begin_selection(&view, 4, 128).unwrap().unwrap();
        let save =
            |batch: &[SelectionRow]| repo.save_selection_batch(&selection, &view, batch, b"after");
        let counts = || {
            db.read(|c| {
                c.query_row(
                    "SELECT (SELECT count(*) FROM participant_work.participant_sync_rows WHERE view=?1),
                            (SELECT count(*) FROM participant_work.participant_sync_receipts WHERE view=?1)",
                    [selection.id.as_slice()],
                    |r| Ok((r.get::<_, usize>(0)?, r.get::<_, usize>(1)?)),
                ).map_err(Into::into)
            }).unwrap()
        };
        repo.save_selection_progress(&selection, &view, b"before")
            .unwrap();
        let late = event(&author, 129, vec![], 129, EventKind::Message);
        repo.append(&late).unwrap();
        let charge = || repo.selection_cache_bytes(&selection).unwrap();
        let changes = || db.read(|c| Ok(c.total_changes())).unwrap();
        let base = charge();
        // Fail after a full page, both in the short tail and in a second full page.
        for width in [17, 32] {
            let original = rows[16].header;
            for rejected in [
                EventHeader {
                    id: EventId::new([0; 32]),
                    ..original
                },
                EventHeader {
                    conversation: ConversationId::new([2; 32]),
                    ..original
                },
                repo.header(&late.id).unwrap().unwrap(),
            ] {
                rows[16].header = rejected;
                assert!(matches!(save(&rows[..width]), Err(LogError::StaleCursor)));
                assert_eq!(counts(), (0, 0));
                assert_eq!(charge(), base);
                assert_eq!(
                    repo.selection_progress(&selection, &view)
                        .unwrap()
                        .as_deref(),
                    Some(b"before".as_slice())
                );
            }
            rows[16].header = original;
        }
        let scalar_runs = || {
            db.read(|c| Ok(c.prepare_cached(RETAINED_BEFORE_CUTOFF)?.get_status(Run)))
                .unwrap()
        };
        let page_runs = || {
            db.read(|c| Ok(c.prepare_cached(RETAINED_PAGE)?.get_status(Run)))
                .unwrap()
        };
        // A failed charge must roll back both sets of IDs and the resume cursor.
        let set_charge = |bytes: i64| {
            db.selection_work_transaction(|tx| {
                tx.execute(
                    "UPDATE participant_work.participant_sync_cache_charge SET bytes=?1 WHERE view=?2",
                    params![bytes, selection.id.as_slice()],
                )?;
                Ok(())
            })
            .unwrap();
        };
        set_charge(i64::MAX);
        assert!(save(&rows[..17]).is_err());
        assert_eq!(counts(), (0, 0));
        assert_eq!(
            repo.selection_progress(&selection, &view)
                .unwrap()
                .as_deref(),
            Some(b"before".as_slice())
        );
        set_charge(base as i64);
        let inserts = |sql: &str| {
            db.read(|c| Ok(c.prepare_cached(sql)?.get_status(Run)))
                .unwrap()
        };
        let scalar_before = inserts(INSERT_ROW);
        let grouped_before = inserts(INSERT_ROWS);
        let initial_pages = page_runs();
        let initial_changes = changes();
        let before = scalar_runs();
        save(&rows).unwrap();
        assert_eq!(inserts(INSERT_ROWS) - grouped_before, 16);
        assert_eq!(inserts(INSERT_ROW), scalar_before);
        db.read(|c| {
            let mut stmt = c.prepare(
                "SELECT id,rank,candidate,selected,own FROM participant_work.participant_sync_rows
                 WHERE view=?1 ORDER BY rank",
            )?;
            let mut stored = stmt.query([selection.id.as_slice()])?;
            for row in &rows {
                let item = stored.next()?.unwrap();
                assert_eq!(item.get::<_, [u8; 32]>(0)?, *row.header.id.as_bytes());
                assert_eq!(item.get::<_, i64>(1)?, row.rank);
                assert_eq!(item.get::<_, bool>(2)?, row.candidate);
                assert_eq!(item.get::<_, bool>(3)?, row.selected);
                assert_eq!(item.get::<_, bool>(4)?, row.own);
            }
            assert!(stored.next()?.is_none());
            Ok(())
        })
        .unwrap();
        assert_eq!(counts(), (128, 64));
        assert_eq!(charge(), base + (128 + 64) * 256);
        // The shorter progress value needs no additional context charge.
        assert_eq!(changes() - initial_changes, 128 + 64 + 1 + 1);
        let saved_changes = changes();
        assert_eq!(page_runs() - initial_pages, 8);
        assert_eq!(
            scalar_runs() - before,
            0,
            "full pages should never issue per-ID retention queries"
        );
        let saved = rows[1].header;
        rows[1].header = rows[0].header;
        save(&rows[..8]).unwrap();
        rows[1].header = saved;
        save(&rows[..7]).unwrap();
        assert_eq!(inserts(INSERT_ROW) - scalar_before, 7);
        assert_eq!(
            changes(),
            saved_changes,
            "a retry must not write or recharge"
        );
        assert_eq!(charge(), base + (128 + 64) * 256);
        assert_eq!(page_runs() - initial_pages, 9);
        assert_eq!(scalar_runs() - before, 7);
        assert_eq!(counts(), (128, 64));
        // A new receipt can arrive for an already selected ID.
        rows[1].receipt = true;
        save(&rows[..8]).unwrap();
        assert_eq!(changes() - saved_changes, 2);
        assert_eq!(counts(), (128, 65));
        assert_eq!(charge(), base + (128 + 65) * 256);
        assert_eq!(
            repo.selection_progress(&selection, &view)
                .unwrap()
                .as_deref(),
            Some(b"after".as_slice())
        );
    }

    #[test]
    fn unchanged_selection_resume_preserves_authority_without_durable_writes() {
        let directory = tempfile::tempdir().unwrap();
        let database = database(&directory);
        let repository = EventRepository::new(database.clone(), EventDomainId([1; 16])).unwrap();
        repository.initialize_selections().unwrap();
        let author = DeviceIdentity::generate();
        let root = event(&author, 1, vec![], 1, EventKind::Message);
        repository.append(&root).unwrap();
        let view = repository.open_view(&root.conversation_id).unwrap();
        let selection = repository.begin_selection(&view, 4, 128).unwrap().unwrap();
        repository
            .save_selection_progress(&selection, &view, b"selected-page")
            .unwrap();
        let changes = database.read(|c| Ok(c.total_changes())).unwrap();
        let commits = database.successful_write_commits();
        for _ in 0..8 {
            repository
                .save_selection_progress(&selection, &view, b"selected-page")
                .unwrap();
        }
        assert_eq!(
            database.read(|c| Ok(c.total_changes())).unwrap(),
            changes,
            "an unchanged resume cursor is observation, not a durable mutation"
        );
        assert_eq!(database.successful_write_commits(), commits);
        repository
            .save_selection_progress(&selection, &view, b"next-page")
            .unwrap();
        assert_eq!(
            repository.selection_progress(&selection, &view).unwrap(),
            Some(b"next-page".to_vec())
        );
        assert_eq!(database.successful_write_commits(), commits + 1);
        // A same-value shortcut must still reject a retired selection.
        database
            .transaction(|c| {
                c.execute(
                    "UPDATE participant_work.participant_sync_views SET retired=1 WHERE id=?1",
                    [selection.id.as_slice()],
                )?;
                Ok(())
            })
            .unwrap();
        let changes = database.read(|c| Ok(c.total_changes())).unwrap();
        assert!(matches!(
            repository.save_selection_progress(&selection, &view, b"next-page"),
            Err(LogError::StaleCursor)
        ));
        assert_eq!(database.read(|c| Ok(c.total_changes())).unwrap(), changes);
    }
}

#[test]
fn selection_lookup_plans_reuse_indexed_statements() {
    use crate::eventlog::repository::{
        order::CausalOrder,
        tests::{database, event},
    };
    use crate::eventlog::sync::network::NetworkSyncStore;
    use crate::{eventlog::EventKind, identity::device::DeviceIdentity};
    use rusqlite::StatementStatus::{RePrepare, Run};
    let directory = tempfile::tempdir().unwrap();
    let db = database(&directory);
    let repo = EventRepository::new(db.clone(), EventDomainId([1; 16])).unwrap();
    repo.initialize_selections().unwrap();
    let author = DeviceIdentity::generate();
    let mut parents = vec![];
    let mut ids = vec![];
    for seq in 1..=32 {
        let message = event(&author, seq, parents, seq, EventKind::Message);
        repo.append(&message).unwrap();
        parents = vec![message.id];
        ids.push(message.id);
    }
    let conv = crate::eventlog::ConversationId::new([1; 32]);
    let kind = CausalOrder::Logical;
    repo.ensure_order(&conv, kind).unwrap();
    for _ in 0..32 {
        if repo.order_generation(&conv, kind).unwrap().is_some() {
            break;
        }
        repo.order_step(&conv, kind, Default::default()).unwrap();
    }
    let job = repo.order_generation(&conv, kind).unwrap().unwrap().job;
    db.transaction(|c| {
        c.execute_batch(
            "ANALYZE event_order_rows; ANALYZE retained_events; ANALYZE retained_event_parents",
        )?;
        Ok(())
    })
    .unwrap();
    db.read(|c| {
        let mut counts = vec![];
        for (i, sql) in [
            RANK_HEADER_SQL.as_str(),
            parents_sql(false),
            parents_sql(true),
            RETAINED_BEFORE_CUTOFF,
        ]
        .into_iter()
        .enumerate()
        {
            for rank in 1..ids.len() {
                let mut stmt = c.prepare_cached(sql)?;
                let child = ids[rank].as_bytes().as_slice();
                let domain = repo.domain.0.as_slice();
                let key = job.as_slice();
                let position = rank as i64;
                let header_args = params![domain, key, position, position];
                let after = (rank % 2 == 0).then_some([0u8; 32]);
                let limit = position + 1;
                let edge_args = params![domain, child, key, after, limit];
                let cutoff = if rank % 2 == 0 { i64::MAX } else { 0 };
                let retained_args = params![domain, conv.as_bytes().as_slice(), child, cutoff];
                let args = match i {
                    0 => header_args,
                    3 => retained_args,
                    _ => edge_args,
                };
                if rank == 1 {
                    let mut plan = c.prepare(&format!("EXPLAIN QUERY PLAN {sql}"))?;
                    let details = plan
                        .query_map(args, |r| r.get::<_, String>(3))?
                        .collect::<Result<Vec<_>, _>>()?
                        .join(" ");
                    assert!(
                        details.contains("SEARCH")
                            && !details.replace("SCAN CONSTANT ROW", "").contains("SCAN")
                            && !details.contains("TEMP B-TREE"),
                        "{details}"
                    );
                }
                let mut rows = stmt.query(args)?;
                let row = rows.next()?.unwrap();
                if i == 0 {
                    assert_eq!(read_header(row)?.id, ids[rank]);
                } else if i == 3 {
                    assert_eq!(row.get::<_, bool>(0)?, cutoff > 0);
                } else {
                    assert_eq!(EventId::new(blob(row, 0)?), ids[rank - 1]);
                }
                assert!(rows.next()?.is_none());
            }
            counts.push(c.prepare_cached(sql)?.get_status(RePrepare));
        }
        assert_eq!(counts, [0; 4]);
        let mut page = c.prepare_cached(RETAINED_PAGE)?;
        let domain = repo.domain.0.as_slice();
        let conversation = conv.as_bytes().as_slice();
        let (pages, remainder) = ids.as_chunks::<MAX_MESSAGE_RUN>();
        assert!(remainder.is_empty());
        assert_eq!(pages.len(), 2);
        for (chunk, cutoff) in pages.iter().zip([0, i64::MAX]) {
            let mut args: [&dyn rusqlite::ToSql; MAX_MESSAGE_RUN + 3] =
                [&cutoff; MAX_MESSAGE_RUN + 3];
            args[0] = &domain;
            args[1] = &conversation;
            for (slot, id) in args[3..].iter_mut().zip(chunk) {
                *slot = id.as_bytes();
            }
            let count: usize = page.query_row(&args[..], |r| r.get(0))?;
            assert_eq!(count, if cutoff == 0 { 0 } else { MAX_MESSAGE_RUN });
            let plan = c
                .prepare(&format!("EXPLAIN QUERY PLAN {RETAINED_PAGE}"))?
                .query_map(&args[..], |r| r.get::<_, String>(3))?
                .collect::<Result<Vec<_>, _>>()?
                .join(" ");
            assert!(
                plan.contains("SEARCH e USING INDEX retained_events_ids")
                    && plan.contains("id=?")
                    && !plan.contains("TEMP B-TREE"),
                "{plan}"
            );
        }
        assert_eq!(page.get_status(RePrepare), 0);
        Ok(())
    })
    .unwrap();

    let view = repo.open_view(&conv).unwrap();
    let selection = repo.begin_selection(&view, 4, 128).unwrap().unwrap();
    let read = |width, pending: &[SelectionRow]| {
        repo.selection_rank_and_parents(
            &view,
            job,
            (0, true, width),
            &selection,
            (pending, width),
            |_, _| Ok(false),
        )
    };
    let runs = || {
        db.read(|c| Ok(c.prepare_cached(RUN_PARENTS_SQL)?.get_status(Run)))
            .unwrap()
    };
    for (width, expected) in [(7, 0), (8, 1), (16, 2)] {
        let page = read(width, &[]).unwrap();
        assert_eq!(page.len(), width);
        assert_eq!(runs(), expected);
        for (i, (header, step)) in page.iter().enumerate() {
            assert_eq!(header.id, ids[i]);
            let step = step.as_ref().unwrap();
            assert!(step.complete);
            assert_eq!(step.closed, i == 0);
            assert_eq!(step.examined, usize::from(i != 0));
            assert_eq!(step.after, i.checked_sub(1).map(|n| ids[n]));
        }
    }
    db.read(|c| {
        let mut args = [None; MAX_MESSAGE_RUN + 2];
        args[0] = Some(repo.domain.0.as_slice());
        args[1] = Some(selection.id.as_slice());
        for (slot, id) in args[2..].iter_mut().zip(&ids) {
            *slot = Some(id.as_bytes().as_slice());
        }
        let mut plan = c.prepare(&format!("EXPLAIN QUERY PLAN {RUN_PARENTS_SQL}"))?;
        let details = plan
            .query_map(rusqlite::params_from_iter(args), |r| r.get::<_, String>(3))?
            .collect::<Result<Vec<_>, _>>()?
            .join(" ");
        assert!(
            details.contains("SEARCH p ")
                && details.contains("child=?")
                && details.contains("SEARCH a ")
                && details.contains("id=?")
                && !details.contains("TEMP B-TREE"),
            "{details}"
        );
        assert_eq!(c.prepare_cached(RUN_PARENTS_SQL)?.get_status(RePrepare), 0);
        Ok(())
    })
    .unwrap();
    let root = [SelectionRow {
        header: repo
            .selection_rank_header(&view, job, 0, true)
            .unwrap()
            .unwrap(),
        rank: 0,
        candidate: true,
        selected: true,
        own: false,
        receipt: false,
    }];
    let closed = |pending: &[SelectionRow]| {
        let page = read(8, pending).unwrap();
        assert!(!page[2].1.as_ref().unwrap().closed);
        page[1].1.as_ref().unwrap().closed
    };
    assert!(closed(&root));
    assert!(!closed(&[]));
    repo.save_selection_batch(&selection, &view, &root, b"progress")
        .unwrap();
    assert!(closed(&[]));

    // A second edge for one slot must never stand in for a missing edge
    // elsewhere, even when the total number of returned rows is unchanged.
    db.transaction(|c| {
        let domain = repo.domain.0.as_slice();
        let child = ids[15].as_bytes().as_slice();
        assert_eq!(
            c.execute(
                "DELETE FROM retained_event_parents WHERE domain=?1 AND child=?2",
                params![domain, child]
            )?,
            1
        );
        Ok(())
    })
    .unwrap();
    assert!(matches!(read(16, &[]), Err(LogError::StaleCursor)));
    db.transaction(|c| {
        assert_eq!(
            c.execute(
                "INSERT INTO retained_event_parents(domain,child,parent,child_commit)
            SELECT domain,child,?3,child_commit FROM retained_event_parents
            WHERE domain=?1 AND child=?2",
                params![
                    repo.domain.0.as_slice(),
                    ids[6].as_bytes().as_slice(),
                    ids[0].as_bytes().as_slice()
                ]
            )?,
            1
        );
        Ok(())
    })
    .unwrap();
    assert!(matches!(read(8, &[]), Err(LogError::StaleCursor)));
    assert!(matches!(read(16, &[]), Err(LogError::StaleCursor)));
}
