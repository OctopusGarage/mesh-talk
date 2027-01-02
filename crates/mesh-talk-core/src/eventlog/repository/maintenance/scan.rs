//! Durable bounded snapshot collection and abandoned candidate cleanup.
use super::*;
use crate::storage::work_summary::{Activity, activity, activity_count};

// Keep the two cursor shapes stable across rows. Only the prepared programs
// are reused. Each step reads the current job and request bound in its transaction.
const FIRST_PROFILE: &str = "SELECT id,author,lamport,ciphertext_bytes,parent_count,commit_ordinal,
      EXISTS(SELECT 1 FROM retained_event_parents p WHERE p.domain=e.domain AND p.parent=e.id)
    FROM retained_events AS e INDEXED BY retained_events_kind_author
    WHERE domain=CAST(?1 AS BLOB) AND conversation=CAST(?2 AS BLOB) AND kind=8
      AND ?3 IS NULL AND ?4 IS NULL AND ?5 IS NULL
    ORDER BY author,lamport,id LIMIT ?6";
pub(super) const NEXT_PROFILE: &str =
    "SELECT id,author,lamport,ciphertext_bytes,parent_count,commit_ordinal,
      EXISTS(SELECT 1 FROM retained_event_parents p WHERE p.domain=e.domain AND p.parent=e.id)
    FROM retained_events AS e INDEXED BY retained_events_kind_author
    WHERE domain=CAST(?1 AS BLOB) AND conversation=CAST(?2 AS BLOB) AND kind=8
      AND (author,lamport,id)>(CAST(?3 AS BLOB),CAST(?4 AS BLOB),CAST(?5 AS BLOB))
    ORDER BY author,lamport,id LIMIT ?6";

// Keep SQLite's temporary keyset bounded even for explicit compaction with
// a large caller budget. Each key is an exact seek within this job.
pub(super) const DELETE_STALE_CANDIDATES: &str = "DELETE FROM event_profile_candidates
     WHERE job=CAST(?1 AS BLOB) AND (conversation,id) IN (
       SELECT conversation,id FROM event_profile_candidates
       WHERE job=CAST(?1 AS BLOB) ORDER BY conversation,id LIMIT ?2
     )";

// A requested conversation's total includes all its possible candidates,
// including protected, referenced and post-cut events. The last row is an
// overflow sentinel. A partial list can never justify skipping selection.
const REQUEST_WINDOW: i64 = 32;
pub(super) const REQUEST_COSTS: &str = "SELECT s.estimated_bytes, s.lifecycle, b.through_commit
     FROM event_profile_requests r
     LEFT JOIN event_conversations s ON s.domain=r.domain AND s.conversation=r.conversation
     LEFT JOIN event_profile_request_bounds b ON b.domain=r.domain AND b.conversation=r.conversation
     WHERE r.domain=?1 ORDER BY r.conversation LIMIT ?2";

impl EventRepository {
    // Leave smaller jobs on the ordinary cleanup path. A stale candidate
    // count only decides whether to try this proof. It cannot establish it.
    pub(super) fn can_defer_rebuild_on(
        &self,
        c: &Connection,
        total: i64,
        candidates: i64,
    ) -> Result<bool, LogError> {
        if candidates < MIN_PROFILE_CANDIDATES {
            return Ok(false);
        }
        let mut remaining = minimum_profile_bytes(total);
        let mut statement = c.prepare_cached(REQUEST_COSTS)?;
        let mut rows = statement.query(params![self.domain.0.as_slice(), REQUEST_WINDOW])?;
        let mut seen = 0;
        while let Some(row) = rows.next()? {
            seen += 1;
            if seen == REQUEST_WINDOW
                || row.get::<_, Option<i64>>(1)? != Some(0)
                || row.get::<_, Option<i64>>(2)?.is_none()
            {
                return Ok(false);
            }
            let cost = nonnegative(row.get(0)?)?;
            if cost >= remaining {
                return Ok(false);
            }
            remaining -= cost;
        }
        Ok(seen > 0)
    }

    /// Re-evaluate under the final guard. A retirement can reduce the total
    /// byte charge even without advancing the source revision again.
    pub(crate) fn profile_scan_status(&self) -> Result<ProfileScanStatus, LogError> {
        self.database.read(|c| {
            let mut stmt = c.prepare_cached(
                "SELECT d.source_revision,d.estimated_bytes,j.source_revision,j.complete,j.candidate_count,
                    EXISTS(SELECT 1 FROM event_profile_requests r WHERE r.domain=d.domain)
                 FROM event_domains d LEFT JOIN event_profile_jobs j ON j.domain=d.domain WHERE d.domain=?1"
            )?;
            let mut rows = stmt.query([self.domain.0.as_slice()])?;
            let row = rows.next()?.ok_or_else(|| corrupt("profile maintenance domain missing"))?;
            let revision = nonnegative(row.get(0)?)?;
            let total = nonnegative(row.get(1)?)?;
            if let Some(selected) = row.get::<_, Option<i64>>(2)? {
                if nonnegative(selected)? > revision {
                    return Err(corrupt("invalid profile job revision"));
                }
                if !row.get::<_, bool>(3)? {
                    return Ok(ProfileScanStatus::Retry);
                }
                if selected != revision {
                    let staged = nonnegative(row.get(4)?)?;
                    if !self.profile_request_bounds_ready_on(c)?
                        || !self.can_defer_rebuild_on(c, total, staged)?
                    {
                        return Ok(ProfileScanStatus::Retry);
                    }
                }
            }
            Ok(if row.get(5)? {
                ProfileScanStatus::Waiting
            } else {
                ProfileScanStatus::Idle
            })
        })
    }
}

impl MaintenanceProgress {
    fn record_committed_scan(&self) {
        for (cause, count) in [
            (Activity::ProfileScanStale, self.stale_removed),
            (Activity::ProfileScanHeaders, self.headers_examined),
            (Activity::ProfileScanStaged, self.staged),
        ] {
            if count != 0 {
                activity_count(cause, count as u64);
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ScanScope {
    Full,
    Checkpoint,
}

fn validate_scan_budget(budget: PageBudget) -> Result<(), LogError> {
    if budget.rows == 0 || budget.bytes == 0 || i64::try_from(budget.rows).is_err() {
        return Err(LogError::InvalidPageBudget);
    }
    if budget.bytes < WORK_BYTES {
        return Err(LogError::PageBudgetTooSmall {
            required: WORK_BYTES,
        });
    }
    Ok(())
}

impl EventRepository {
    /// Queue only currently retained active Profile sources from one discovery
    /// page, including our own author. Presentation entitlement is independent.
    pub(crate) fn request_discovered_profile_maintenance(
        &self,
        headers: &[CommittedHeader],
    ) -> Result<(), LogError> {
        if headers.len() > 128 {
            return Err(LogError::InvalidPageBudget);
        }
        if !headers
            .iter()
            .any(|row| row.active && row.header.kind == EventKind::Profile)
        {
            return Ok(());
        }
        let owner = self.receiving_owner()?;
        self.database.transaction(|c| {
            crate::storage::profile::participant::event_ownership::check_event_owner_on(c, &owner)?;
            let mut conversations = std::collections::HashMap::new();
            for row in headers {
                if !row.active || row.header.kind != EventKind::Profile {
                    continue;
                }
                let retained: bool = c.prepare_cached(
                    "SELECT EXISTS(SELECT 1 FROM retained_events e JOIN event_conversations s ON s.domain=e.domain AND s.conversation=e.conversation WHERE e.domain=?1 AND e.id=?2 AND e.commit_ordinal=?3 AND e.conversation=?4 AND e.kind=?5 AND s.lifecycle=0)"
                )?.query_row(params![self.domain.0.as_slice(), row.header.id.as_bytes().as_slice(), row.ordinal, row.header.conversation.as_bytes().as_slice(), EventKind::Profile as i64], |r| r.get(0))?;
                if retained {
                    let processed = c.query_row("SELECT EXISTS(SELECT 1 FROM profile_receive_processed WHERE account=?1 AND id=?2)", params![owner.account().as_slice(),row.header.id.as_bytes().as_slice()], |r|r.get::<_,bool>(0))?;
                    if !processed { conversations.entry(row.header.conversation).and_modify(|cut: &mut i64| *cut=(*cut).max(row.ordinal)).or_insert(row.ordinal); }
                }
            }
            for (conversation,cut) in conversations { self.request_profile_maintenance_through_on(c,&conversation,cut)?; }
            Ok(())
        })
    }
    /// Pending requests remain durable across snapshot invalidation and failed
    /// application. A duplicate request does not invalidate an active snapshot.
    pub(crate) fn request_profile_maintenance(
        &self,
        conv: &ConversationId,
    ) -> Result<(), LogError> {
        self.database
            .transaction(|c| self.request_profile_maintenance_on(c, conv))
    }
    fn request_profile_maintenance_on(
        &self,
        c: &Connection,
        conv: &ConversationId,
    ) -> Result<(), LogError> {
        let through = self.latest_profile_request_cut_on(c)?;
        self.request_profile_maintenance_through_on(c, conv, through)
    }
    /// O(1) snapshot binding. Stale candidates are removed by subsequent bounded
    /// steps before the replacement snapshot starts; begin never bulk-cleans.
    pub(crate) fn begin_profile_maintenance(&self) -> Result<ProfileMaintenanceToken, LogError> {
        self.database
            .transaction(|c| self.begin_profile_maintenance_on(c).map(|(token, _)| token))
    }
    fn begin_profile_maintenance_on(
        &self,
        c: &Connection,
    ) -> Result<(ProfileMaintenanceToken, i64), LogError> {
        // At most one legacy request gets a conservative bound before the token.
        self.migrate_profile_request_bounds_on(c)?;
        let (revision, total) = self.domain_maintenance_on(c)?;
        let existing = c
            .prepare_cached("SELECT job FROM event_profile_jobs WHERE domain=?1")?
            .query_row([self.domain.0.as_slice()], |r| r.get::<_, Vec<u8>>(0))
            .optional()?;
        let job = if let Some(job) = existing {
            job.try_into()
                .map_err(|_| corrupt("invalid profile job id"))?
        } else {
            let job = *uuid::Uuid::new_v4().as_bytes();
            c.execute("INSERT INTO event_profile_jobs(job,domain,source_revision,candidate_count,candidate_bytes,complete) VALUES(?1,?2,?3,0,0,0)",params![job.as_slice(),self.domain.0.as_slice(),revision])?;
            job
        };
        Ok((
            ProfileMaintenanceToken {
                store_uuid: self.store_uuid,
                domain: self.domain,
                job,
                revision,
            },
            total,
        ))
    }

    /// A completed negative result is reusable only at the current revision.
    /// Check the job, scratch and migration under this same connection guard.
    pub(crate) fn begin_profile_turn(&self) -> Result<ProfileStart, LogError> {
        let mut deferred = false;
        let start = self.database.transaction(|c| {
            let (token, total) = self.begin_profile_maintenance_on(c)?;
            let Some(job) = self.profile_job(c, token)? else {
                return Err(corrupt("profile job missing after begin"));
            };
            if !self.profile_request_bounds_ready_on(c)? {
                return Ok(ProfileStart::Full(token));
            }
            if job.revision != token.revision
                && job.complete
                && self.can_defer_rebuild_on(c, total, job.count)?
            {
                check_profile_leaves(c, token.job.as_slice())?;
                deferred = true;
                return Ok(ProfileStart::Quiet);
            }
            if job.revision != token.revision || (!job.complete && job.conversation.is_some()) {
                return Ok(ProfileStart::Checkpoint(token));
            }
            if job.complete && job.below_apply_threshold(total) {
                check_profile_leaves(c, token.job.as_slice())?;
                return Ok(ProfileStart::Quiet);
            }
            Ok(ProfileStart::Full(token))
        })?;
        if deferred {
            activity(Activity::ProfileScanDeferred);
        }
        Ok(start)
    }

    pub(super) fn profile_job(
        &self,
        c: &Connection,
        token: ProfileMaintenanceToken,
    ) -> Result<Option<ProfileJob>, LogError> {
        if token.store_uuid != self.store_uuid
            || token.domain != self.domain
            || token.revision != self.domain_maintenance_on(c)?.0
        {
            return Ok(None);
        }
        let mut stmt=c.prepare_cached("SELECT source_revision,conversation,after_author,after_clock,after_id,candidate_count,candidate_bytes,complete FROM event_profile_jobs WHERE job=?1 AND domain=?2")?;
        let mut rows = stmt.query(params![token.job.as_slice(), self.domain.0.as_slice()])?;
        let Some(row) = rows.next()? else {
            return Ok(None);
        };
        let job = ProfileJob {
            revision: nonnegative(row.get(0)?)?,
            conversation: optional_blob(row, 1)?,
            author: optional_blob(row, 2)?,
            clock: optional_blob(row, 3)?,
            id: optional_blob(row, 4)?,
            count: nonnegative(row.get(5)?)?,
            bytes: nonnegative(row.get(6)?)?,
            complete: row.get(7)?,
        };
        if job.revision > token.revision
            || job.author.is_some() != job.clock.is_some()
            || job.author.is_some() != job.id.is_some()
            || (job.author.is_some() && job.conversation.is_none())
        {
            return Err(corrupt("invalid maintenance snapshot state"));
        }
        Ok(Some(job))
    }
    /// Each examined profile (including referenced leaves), conversation change,
    /// snapshot reset and removed stale candidate consumes one row and 512 bytes.
    /// SQLite's fixed cache and constant statement/cursor scratch are separate.
    pub(crate) fn step_profile_maintenance(
        &self,
        token: ProfileMaintenanceToken,
        budget: PageBudget,
    ) -> Result<MaintenanceProgress, LogError> {
        validate_scan_budget(budget)?;
        let page = self
            .database
            .transaction(|c| self.step_profile_maintenance_on(c, token, budget, ScanScope::Full))?;
        page.record_committed_scan();
        Ok(page)
    }

    /// Only an intermediate scan or stale cleanup page can commit here.
    /// Return false before any mutation at a request or migration boundary.
    /// The ordinary path then validates the token again in its own transaction.
    pub(crate) fn checkpoint_profile_scan(
        &self,
        token: ProfileMaintenanceToken,
        budget: PageBudget,
    ) -> Result<bool, LogError> {
        validate_scan_budget(budget)?;
        let page = self.database.profile_scan_transaction(|c| {
            self.step_profile_maintenance_on(c, token, budget, ScanScope::Checkpoint)
        })?;
        page.record_committed_scan();
        Ok(page.examined != 0)
    }

    fn step_profile_maintenance_on(
        &self,
        c: &Connection,
        token: ProfileMaintenanceToken,
        budget: PageBudget,
        scope: ScanScope,
    ) -> Result<MaintenanceProgress, LogError> {
        let mut progress = MaintenanceProgress {
            state: MaintenanceState::Pending,
            examined: 0,
            charged_bytes: 0,
            candidates: 0,
            candidate_bytes: 0,
            stale_removed: 0,
            headers_examined: 0,
            staged: 0,
        };
        // Foreign or stale work has no authority even to advance migration.
        let Some(current) = self.profile_job(c, token)? else {
            progress.state = MaintenanceState::Stale;
            return Ok(progress);
        };
        // Validate the fixed-size scratch before migration can consume the
        // caller quantum; corruption must not be hidden by bootstrap progress.
        check_profile_leaves(c, token.job.as_slice())?;
        // Qualify legacy requests before any candidate generation. The durable
        // cursor advances independently of candidate resets, one indexed row at
        // a time, so initialization never repeatedly rebuilds partial snapshots.
        let mut ready = self.profile_request_bounds_ready_on(c)?;
        while !ready
            && progress.examined < budget.rows
            && budget.bytes - progress.charged_bytes >= WORK_BYTES
        {
            if scope == ScanScope::Checkpoint {
                return Ok(progress);
            }
            self.migrate_profile_request_bounds_on(c)?;
            ready = self.profile_request_bounds_ready_on(c)?;
            progress.examined += 1;
            progress.charged_bytes += WORK_BYTES;
            if self.domain_maintenance_on(c)?.0 != token.revision {
                progress.state = MaintenanceState::Stale;
                return Ok(progress);
            }
        }
        if !ready {
            return Ok(progress);
        }
        let mut initial = (progress.examined == 0).then_some(current);
        while progress.examined < budget.rows && budget.bytes - progress.charged_bytes >= WORK_BYTES
        {
            let job = if let Some(job) = initial.take() {
                job
            } else if let Some(job) = self.profile_job(c, token)? {
                job
            } else {
                progress.state = MaintenanceState::Stale;
                return Ok(progress);
            };
            let job_id = token.job.as_slice();
            if job.revision != token.revision {
                let limit = (budget.rows - progress.examined)
                    .min((budget.bytes - progress.charged_bytes) / WORK_BYTES)
                    .min(32);
                let removed = c
                    .prepare_cached(DELETE_STALE_CANDIDATES)?
                    .execute(params![job_id, limit as i64])?;
                if removed != 0 {
                    progress.stale_removed += removed;
                    progress.examined += removed;
                    progress.charged_bytes += removed * WORK_BYTES;
                    if scope == ScanScope::Checkpoint {
                        return Ok(progress);
                    }
                    continue;
                }
                // Reset only after an empty seek. It consumes a separate unit.
                clear_profile_leaves(c, job_id)?;
                c.execute("UPDATE event_profile_jobs SET source_revision=?2,conversation=NULL,after_author=NULL,after_clock=NULL,after_id=NULL,candidate_count=0,candidate_bytes=0,complete=0 WHERE job=?1",params![job_id,token.revision])?;
            } else if job.complete {
                progress.state = MaintenanceState::Ready;
                progress.candidates = job.count as u64;
                progress.candidate_bytes = job.bytes as u64;
                return Ok(progress);
            } else if let Some(conv) = job.conversation {
                self.require_active_on(c, &ConversationId::new(conv))?;
                let Some(through) = self.profile_request_bound_on(c, &conv)? else {
                    if scope == ScanScope::Checkpoint {
                        return Ok(progress);
                    }
                    self.restart_profile_request_bounds_on(c)?;
                    progress.state = MaintenanceState::Stale;
                    return Ok(progress);
                };
                let limit = (budget.rows - progress.examined)
                    .min((budget.bytes - progress.charged_bytes) / WORK_BYTES);
                let (examined, staged) = self.scan_profile_run(c, token, job, through, limit)?;
                if examined != 0 {
                    progress.headers_examined += examined;
                    progress.staged += staged;
                    progress.examined += examined;
                    progress.charged_bytes += examined * WORK_BYTES;
                    if scope == ScanScope::Checkpoint {
                        return Ok(progress);
                    }
                    continue;
                }
                if scope == ScanScope::Checkpoint {
                    return Ok(progress);
                }
                self.advance_profile_conversation(c, token, Some(conv))?;
            } else if scope == ScanScope::Checkpoint {
                return Ok(progress);
            } else {
                self.advance_profile_conversation(c, token, None)?;
            }
            progress.examined += 1;
            progress.charged_bytes += WORK_BYTES;
        }
        let Some(job) = self.profile_job(c, token)? else {
            progress.state = MaintenanceState::Stale;
            return Ok(progress);
        };
        if job.revision == token.revision {
            progress.candidates = job.count as u64;
            progress.candidate_bytes = job.bytes as u64;
            if job.complete {
                progress.state = MaintenanceState::Ready
            }
        }
        Ok(progress)
    }
    // The query, candidate inserts and cursor update share one transaction.
    // Only the last author's two protected leaves cross a page boundary.
    fn scan_profile_run(
        &self,
        c: &Connection,
        token: ProfileMaintenanceToken,
        mut job: ProfileJob,
        through: i64,
        limit: usize,
    ) -> Result<(usize, usize), LogError> {
        let conv = job
            .conversation
            .ok_or_else(|| corrupt("missing profile conversation"))?;
        let job_id = token.job.as_slice();
        let mut stmt = c.prepare_cached(if job.author.is_some() {
            NEXT_PROFILE
        } else {
            FIRST_PROFILE
        })?;
        let mut rows = stmt.query(params![
            self.domain.0.as_slice(),
            conv.as_slice(),
            job.author.as_ref().map(|v| v.as_slice()),
            job.clock.as_ref().map(|v| v.as_slice()),
            job.id.as_ref().map(|v| v.as_slice()),
            limit as i64
        ])?;
        let mut examined = 0;
        let mut staged = 0;
        let mut leaves = std::collections::VecDeque::with_capacity(2);
        let mut leaves_changed = false;
        while let Some(row) = rows.next()? {
            let id = blob::<32>(row, 0)?;
            let author = blob::<32>(row, 1)?;
            let clock = blob::<8>(row, 2)?;
            let estimate = estimated_cost(size(row, 3)?, size(row, 4)?)?;
            if job.author != Some(author) {
                leaves.clear();
                leaves_changed = true;
            } else if examined == 0 {
                // Scratch cardinality was checked before migration. Never
                // admit a future leaf ahead of the committed cursor.
                let mut previous = c.prepare_cached(
                    "SELECT lamport,id,estimated_bytes FROM event_profile_leaves WHERE job=?1 ORDER BY lamport,id LIMIT 3",
                )?;
                let mut saved = previous.query([job_id])?;
                while let Some(leaf) = saved.next()? {
                    let key = (blob::<8>(leaf, 0)?, blob::<32>(leaf, 1)?);
                    if leaves.len() == 2 || Some(key) > job.clock.zip(job.id) {
                        return Err(corrupt("invalid profile leaf checkpoint"));
                    }
                    leaves.push_back((key.0, key.1, nonnegative(leaf.get(2)?)?));
                }
            }
            let referenced: bool = row.get(6)?;
            // Late replay advances the cursor but cannot expand eligibility.
            if nonnegative(row.get(5)?)? <= through && !referenced {
                if leaves.len() == 2 {
                    let (_, old, cost) = leaves.pop_front().expect("two protected leaves");
                    staged += 1;
                    job.count = advance(job.count)?;
                    job.bytes = checked_total(job.bytes, cost)?;
                    c.prepare_cached(
                        "INSERT INTO event_profile_candidates VALUES(?1,?2,?3,?4,?5)",
                    )?
                    .execute(params![
                        job_id,
                        conv.as_slice(),
                        old.as_slice(),
                        author.as_slice(),
                        cost
                    ])?;
                }
                leaves.push_back((clock, id, estimate));
                leaves_changed = true;
            }
            job.author = Some(author);
            job.clock = Some(clock);
            job.id = Some(id);
            examined += 1;
        }
        if examined == 0 {
            return Ok((0, 0));
        }
        if leaves_changed {
            clear_profile_leaves(c, job_id)?;
            for (clock, id, cost) in leaves {
                c.prepare_cached("INSERT INTO event_profile_leaves VALUES(?1,?2,?3,?4)")?
                    .execute(params![job_id, clock.as_slice(), id.as_slice(), cost])?;
            }
        }
        c.prepare_cached("UPDATE event_profile_jobs SET after_author=?2,after_clock=?3,after_id=?4,candidate_count=?5,candidate_bytes=?6 WHERE job=?1")?
            .execute(params![job_id, job.author.as_ref().map(|v| v.as_slice()),
                    job.clock.as_ref().map(|v| v.as_slice()),
                    job.id.as_ref().map(|v| v.as_slice()), job.count, job.bytes])?;
        Ok((examined, staged))
    }
    fn advance_profile_conversation(
        &self,
        c: &Connection,
        token: ProfileMaintenanceToken,
        after: Option<[u8; 32]>,
    ) -> Result<(), LogError> {
        if let Some(conversation) = after {
            let candidates:bool=c.query_row("SELECT EXISTS(SELECT 1 FROM event_profile_candidates WHERE job=?1 AND conversation=?2)",params![token.job.as_slice(),conversation.as_slice()],|r|r.get(0))?;
            if !candidates {
                // This exhausted conversation has no snapshot candidates. Keep
                // candidate-bearing requests through publication: deleting old
                // children can expose superseded parents on the next pass.
                c.execute(
                    DELETE_REQUEST,
                    params![self.domain.0.as_slice(), conversation.as_slice()],
                )?;
            }
        }
        let filter = if after.is_some() {
            "AND conversation>?2"
        } else {
            "AND ?2 IS NULL"
        };
        let next:Option<Vec<u8>>=c.query_row(&format!("SELECT conversation FROM event_profile_requests WHERE domain=?1 {filter} ORDER BY conversation LIMIT 1"),params![self.domain.0.as_slice(),after.as_ref().map(|v|v.as_slice())],|r|r.get(0)).optional()?;
        let next = next
            .map(|v| {
                v.try_into()
                    .map_err(|_| corrupt("invalid requested conversation"))
            })
            .transpose()?;
        let next: Option<[u8; 32]> = next;
        if let Some(conversation) = next
            && self.profile_request_bound_on(c, &conversation)?.is_none()
        {
            let through = self.latest_profile_request_cut_on(c)?;
            self.request_profile_maintenance_through_on(
                c,
                &ConversationId::new(conversation),
                through,
            )?;
            self.restart_profile_request_bounds_on(c)?;
            // The revision advance makes this old token stale. Do not mark the
            // remaining unqualified requests complete or consume their demand.
            return Ok(());
        }
        clear_profile_leaves(c, token.job.as_slice())?;
        c.execute("UPDATE event_profile_jobs SET conversation=?2,after_author=NULL,after_clock=NULL,after_id=NULL,complete=?3 WHERE job=?1",params![token.job.as_slice(),next.as_ref().map(|v|v.as_slice()),next.is_none()])?;
        Ok(())
    }
}
