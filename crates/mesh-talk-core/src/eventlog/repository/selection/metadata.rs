//! Raw kind revisions are independent of admitted channel authority: rejected
//! competing controls still invalidate policy preparation and raw frontiers.
use super::*;
use crate::eventlog::sync::network::{PreparationBudget, PreparationStep};

const PROJECTION_REVISIONS: &str = "SELECT e.source_revision,
    CASE WHEN d.domain IS NULL THEN 0 ELSE d.revision END
    FROM event_domains e LEFT JOIN participant_destructive_revisions d ON d.domain=e.domain
    WHERE e.domain=CAST(?1 AS BLOB)";

const MAILBOX_REVISIONS: &str =
    "SELECT coalesce(d.revision,0),coalesce(p.counter,0),e.source_revision
    FROM event_domains e
    LEFT JOIN participant_destructive_revisions d ON d.domain=e.domain
    LEFT JOIN participant_semantic_compaction_revisions p ON p.domain=e.domain
    WHERE e.domain=CAST(?1 AS BLOB)";

const CUSTODY_KINDS: &str = "SELECT kind = ?3, ordinal FROM participant_kind_revisions
    WHERE domain=?1 AND conversation=?2 AND kind IN (?3,?4)";

pub(super) const DDL: &str = "
CREATE TABLE IF NOT EXISTS participant_kind_scan(
 domain BLOB PRIMARY KEY CHECK(length(domain)=16),ordinal INTEGER NOT NULL CHECK(ordinal>=-1)
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS participant_kind_revisions(
 domain BLOB NOT NULL,conversation BLOB NOT NULL,kind INTEGER NOT NULL,ordinal INTEGER NOT NULL,
 PRIMARY KEY(domain,conversation,kind)
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS participant_policy_revisions(
 domain BLOB NOT NULL,kind INTEGER NOT NULL,ordinal INTEGER NOT NULL,PRIMARY KEY(domain,kind)
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS participant_destructive_revisions(
 domain BLOB PRIMARY KEY CHECK(length(domain)=16),
 revision INTEGER NOT NULL CHECK(typeof(revision)='integer' AND revision>=0)
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS participant_semantic_compaction_revisions(
 domain BLOB PRIMARY KEY CHECK(length(domain)=16),
 counter INTEGER NOT NULL CHECK(typeof(counter)='integer' AND counter>=0)
) WITHOUT ROWID;
CREATE TRIGGER IF NOT EXISTS participant_policy_destructive_update
AFTER UPDATE OF destructive_epoch,lifecycle ON event_conversations
WHEN NEW.destructive_epoch<>OLD.destructive_epoch OR NEW.lifecycle<>OLD.lifecycle BEGIN
 INSERT INTO participant_destructive_revisions VALUES(NEW.domain,1)
 ON CONFLICT(domain) DO UPDATE SET revision=participant_destructive_revisions.revision+1;
END;
CREATE TRIGGER IF NOT EXISTS participant_kind_revision_insert AFTER INSERT ON retained_events BEGIN
 INSERT INTO participant_kind_revisions(domain,conversation,kind,ordinal) VALUES(NEW.domain,NEW.conversation,NEW.kind,NEW.commit_ordinal)
 ON CONFLICT(domain,conversation,kind) DO UPDATE SET ordinal=max(ordinal,excluded.ordinal);
 INSERT INTO participant_policy_revisions VALUES(NEW.domain,NEW.kind,NEW.commit_ordinal)
 ON CONFLICT(domain,kind) DO UPDATE SET ordinal=max(ordinal,excluded.ordinal);
 UPDATE participant_kind_scan SET ordinal=NEW.commit_ordinal WHERE domain=NEW.domain AND ordinal=NEW.commit_ordinal-1;
END;";
/// One pair per repository and meaning. Called under the leased connection.
/// Never wait on a hint or hold its mutex across SQL.
fn revision_pair(
    cache: &RevisionPairCache,
    committed: Option<CommittedSource>,
    read: impl FnOnce() -> Result<(i64, i64), LogError>,
) -> Result<(i64, i64), LogError> {
    let Some(current) = committed else {
        return read();
    };
    if let Ok(last) = cache.try_lock()
        && let Some((source, pair)) = *last
        && current == source
    {
        return Ok(pair);
    }
    let pair = read()?;
    if let Ok(mut last) = cache.try_lock() {
        *last = Some((current, pair));
    }
    Ok(pair)
}

impl EventRepository {
    /// A notification before the next account maintenance turn may reuse
    /// the last committed pair. Only the leased writer changes these source
    /// revisions. Copy the hint before trying its writer fence, never holding
    /// the cache lock across storage access.
    pub(crate) fn projection_revisions_for_wake(&self) -> Result<(i64, i64), LogError> {
        let hint = self
            .projection_revisions
            .try_lock()
            .ok()
            .and_then(|slot| *slot);
        if let Some((observed, pair)) = hint
            && self.database.unchanged_source_for_wake(observed)
        {
            return Ok(pair);
        }
        self.projection_revisions()
    }

    /// Scheduling only. Display and account maintenance require the raw
    /// destructive revision, including classified profile compactions.
    pub(crate) fn projection_revisions(&self) -> Result<(i64, i64), LogError> {
        self.database.read(|c| {
            revision_pair(
                &self.projection_revisions,
                self.committed_source_on(c)?,
                || {
                    let (source, destructive) = c
                        .prepare_cached(PROJECTION_REVISIONS)?
                        .query_row([self.domain.0.as_slice()], |row| {
                            Ok((row.get(0)?, row.get(1)?))
                        })?;
                    Ok((nonnegative(source)?, nonnegative(destructive)?))
                },
            )
        })
    }

    /// A file's authorization can depend on another conversation. The source
    /// owner advances this stamp at logical retirement or destructive rewrite,
    /// before physical deletion; ordinary appends leave finite views usable.
    pub(crate) fn destructive_policy_revision(&self) -> Result<i64, LogError> {
        self.database
            .read(|c| self.destructive_policy_revision_on(c))
    }
    fn destructive_policy_revision_on(&self, c: &Connection) -> Result<i64, LogError> {
        let revision: Option<i64> = c
            .prepare_cached(
                "SELECT revision FROM participant_destructive_revisions WHERE domain=?1",
            )?
            .query_row([self.domain.0.as_slice()], |row| row.get(0))
            .optional()?;
        nonnegative(revision.unwrap_or(0))
    }
    /// Incoming traversal survives classified Profile leaf retirement.
    /// Reuse the receipt's committed observation, including both counter
    /// checks. Each view still verifies its own physical destructive epoch.
    pub(crate) fn receive_repair_revision(&self) -> Result<i64, LogError> {
        self.mailbox_revisions().map(|(repair, _)| repair)
    }
    /// Called exactly once after each affected conversation's destructive epoch
    /// update in the SAME Profile publication transaction. This classifies the
    /// trigger's increment; affected scopes retain their raw epoch invalidation.
    pub(crate) fn record_profile_compaction_on(&self, c: &Connection) -> Result<(), LogError> {
        // Raw repository users (including relays) need not initialize participant
        // selections. Only an entirely absent registry permits this no-op;
        // partially missing initialized metadata must fail closed.
        let initialized: bool = c.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name IN ('participant_kind_scan','participant_kind_revisions','participant_policy_revisions','participant_destructive_revisions','participant_semantic_compaction_revisions'))",
            [],
            |row| row.get(0),
        )?;
        if !initialized {
            return Ok(());
        }
        let (destructive, classified) = self.compaction_revisions_on(c)?;
        let next = advance(classified)?;
        if next > destructive {
            return Err(corrupt(
                "Profile compaction classification exceeds destructive revision",
            ));
        }
        c.execute(
            "INSERT INTO participant_semantic_compaction_revisions(domain,counter) VALUES(?1,?2) ON CONFLICT(domain) DO UPDATE SET counter=excluded.counter",
            params![self.domain.0.as_slice(), next],
        )?;
        Ok(())
    }
    pub(in crate::eventlog::repository) fn compaction_revisions_on(
        &self,
        c: &Connection,
    ) -> Result<(i64, i64), LogError> {
        // One SQLite snapshot observes both sides of the partition, including
        // concurrent publication. Legacy databases start with no classified row.
        let (destructive, classified): (i64, i64) = c.prepare_cached(
            "SELECT coalesce((SELECT revision FROM participant_destructive_revisions WHERE domain=CAST(?1 AS BLOB)),0),coalesce((SELECT counter FROM participant_semantic_compaction_revisions WHERE domain=CAST(?1 AS BLOB)),0)",
        )?.query_row([self.domain.0.as_slice()], |row| Ok((row.get(0)?, row.get(1)?)))?;
        Self::check_compaction_revisions(destructive, classified)
    }

    /// A pending mailbox retry depends on both revisions at the same snapshot.
    pub(crate) fn mailbox_revisions(&self) -> Result<(i64, i64), LogError> {
        self.database.read(|c| self.current_mailbox_revisions_on(c))
    }

    pub(crate) fn current_mailbox_revisions_on(
        &self,
        c: &Connection,
    ) -> Result<(i64, i64), LogError> {
        self.mailbox_revisions_on(c, self.committed_source_on(c)?)
    }

    // Mailbox repair and network authority both exclude classified profile
    // compactions. A receipt lookup must not force policy-index preparation.
    fn mailbox_revisions_on(
        &self,
        c: &Connection,
        committed: Option<CommittedSource>,
    ) -> Result<(i64, i64), LogError> {
        revision_pair(&self.mailbox_revisions, committed, || {
            let (raw, classified, source): (i64, i64, i64) =
                c.prepare_cached(MAILBOX_REVISIONS)?
                    .query_row([self.domain.0.as_slice()], |row| {
                        Ok((row.get(0)?, row.get(1)?, row.get(2)?))
                    })?;
            let (raw, classified) = Self::check_compaction_revisions(raw, classified)?;
            Ok((raw - classified, nonnegative(source)?))
        })
    }

    fn check_compaction_revisions(
        destructive: i64,
        classified: i64,
    ) -> Result<(i64, i64), LogError> {
        nonnegative(destructive)?;
        nonnegative(classified)?;
        if classified > destructive {
            return Err(corrupt(
                "Profile compaction classification exceeds destructive revision",
            ));
        }
        Ok((destructive, classified))
    }
    pub(crate) fn prepare_kind_metadata_step(
        &self,
        budget: PreparationBudget,
    ) -> Result<PreparationStep, LogError> {
        budget.validate()?;
        let row_bytes = std::mem::size_of::<CommittedHeader>();
        let limit = budget.rows.min(budget.bytes / row_bytes);
        if limit == 0 {
            return Err(LogError::PageBudgetTooSmall {
                required: row_bytes,
            });
        }
        self.database.transaction(|c| {
            let after:i64=c.query_row("SELECT ordinal FROM participant_kind_scan WHERE domain=?1",[self.domain.0.as_slice()],|r|r.get(0))?;
            let cutoff:i64=c.query_row("SELECT next_commit FROM event_domains WHERE domain=?1",[self.domain.0.as_slice()],|r|r.get(0))?;
            let mut statement=c.prepare("SELECT commit_ordinal,conversation,kind FROM retained_events INDEXED BY retained_events_domain_commits WHERE domain=?1 AND commit_ordinal>?2 ORDER BY commit_ordinal LIMIT ?3")?;
            let rows=statement.query_map(params![self.domain.0.as_slice(),after,limit as i64],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,Vec<u8>>(1)?,r.get::<_,i64>(2)?)))?.collect::<Result<Vec<_>,_>>()?;
            for (ordinal,conversation,kind) in &rows {
                c.execute("INSERT INTO participant_kind_revisions VALUES(?1,?2,?3,?4) ON CONFLICT(domain,conversation,kind) DO UPDATE SET ordinal=max(ordinal,excluded.ordinal)",params![self.domain.0.as_slice(),conversation,kind,ordinal])?;
                c.execute("INSERT INTO participant_policy_revisions VALUES(?1,?2,?3) ON CONFLICT(domain,kind) DO UPDATE SET ordinal=max(ordinal,excluded.ordinal)",params![self.domain.0.as_slice(),kind,ordinal])?;
            }
            let next=if rows.len()<limit {cutoff-1} else {rows.last().expect("nonempty metadata page").0};
            c.execute("UPDATE participant_kind_scan SET ordinal=?2 WHERE domain=?1 AND ordinal<>?2",params![self.domain.0.as_slice(),next])?;
            Ok(PreparationStep{ready:next>=cutoff-1,rows:rows.len(),bytes:rows.len()*row_bytes,edges:0})
        })
    }
    /// Fixed size and bodyless. A cold derived index must first advance through
    /// bounded metadata turns; it never masquerades as an empty control history.
    pub(crate) fn raw_kind_revisions(
        &self,
        conversation: ConversationId,
    ) -> Result<Option<[i64; 32]>, LogError> {
        self.database
            .read(|c| self.raw_kind_revisions_on(c, conversation))
    }

    fn raw_kind_revisions_on(
        &self,
        c: &Connection,
        conversation: ConversationId,
    ) -> Result<Option<[i64; 32]>, LogError> {
        let ready: bool = c
            .prepare_cached(
                "SELECT s.ordinal>=d.next_commit-1 FROM participant_kind_scan s
                 JOIN event_domains d ON d.domain=s.domain WHERE s.domain=?1",
            )?
            .query_row([self.domain.0.as_slice()], |r| r.get(0))?;
        if !ready {
            return Ok(None);
        }
        let mut revisions = [-1; 32];
        let mut stmt = c.prepare_cached(
            "SELECT kind,ordinal FROM participant_kind_revisions WHERE domain=?1 AND conversation=?2 ORDER BY kind",
        )?;
        let mut rows = stmt.query(params![
            self.domain.0.as_slice(),
            conversation.as_bytes().as_slice()
        ])?;
        while let Some(row) = rows.next()? {
            let kind = usize::try_from(row.get::<_, i64>(0)?)
                .map_err(|_| corrupt("invalid event kind revision"))?;
            *revisions
                .get_mut(kind)
                .ok_or_else(|| corrupt("unsupported event kind revision"))? =
                nonnegative(row.get(1)?)?;
        }
        Ok(Some(revisions))
    }

    /// The directory and authorization frontiers use different subsets of
    /// these raw inputs. Check MAIN and the leased writer on every use and
    /// retain only a fully published observation. A missing order or a
    /// partial index must be retried even without another event append.
    pub(crate) fn ordered_selection_source(
        &self,
        conversation: ConversationId,
    ) -> Result<(i64, Option<OrderedSelection>), LogError> {
        self.database
            .read(|c| self.ordered_selection_source_on(c, conversation))
    }

    /// Read a derived row alongside its source when they share one lease.
    /// For separate owners, release the repository before taking the other
    /// connection. The callback must only use the supplied connection.
    #[track_caller]
    pub(crate) fn read_with_ordered_selection<T>(
        &self,
        database: &EncryptedDatabase,
        conversation: ConversationId,
        read: impl FnOnce(&Connection, i64, Option<OrderedSelection>) -> Result<T, LogError>,
    ) -> Result<T, LogError> {
        if !self.uses_database(database) {
            let (revision, selection) = self.ordered_selection_source(conversation)?;
            return database.read(|c| read(c, revision, selection));
        }
        database.read(|c| {
            let (revision, selection) = self.ordered_selection_source_on(c, conversation)?;
            read(c, revision, selection)
        })
    }

    fn ordered_selection_source_on(
        &self,
        c: &Connection,
        conversation: ConversationId,
    ) -> Result<(i64, Option<OrderedSelection>), LogError> {
        let committed = self.committed_source_on(c)?;
        if let Some(source) = committed
            && let Ok(page) = self.selection_page.try_lock()
            && let Some(page) = page.as_ref()
            && page.source == source
            && let Some((_, selection)) = page.entries.iter().find(|(id, _)| *id == conversation)
        {
            return Ok((selection.generation.source_revision, Some(*selection)));
        }
        let metadata = self.metadata_on(c, &conversation)?;
        let Some(kinds) = self.raw_kind_revisions_on(c, conversation)? else {
            return Ok((metadata.map_or(0, |m| m.revision), None));
        };
        let Some(metadata) = metadata else {
            return Ok((0, None));
        };
        let Some(generation) = self.published_order_on(
            c,
            &conversation,
            order::CausalOrder::Logical,
            committed,
            Some(metadata),
        )?
        else {
            return Ok((metadata.revision, None));
        };
        let selection = OrderedSelection {
            generation,
            kinds,
            destructive: self.destructive_policy_revision_on(c)?,
        };
        if let Some(source) = committed
            && let Ok(mut slot) = self.selection_page.try_lock()
        {
            let page = slot.get_or_insert_with(|| SelectionPage {
                source,
                entries: std::collections::VecDeque::with_capacity(SELECTION_PAGE_SIZE),
            });
            if page.source != source {
                page.entries.clear();
                page.source = source;
            }
            if page.entries.len() == SELECTION_PAGE_SIZE {
                page.entries.pop_front();
            }
            page.entries.push_back((conversation, selection));
        }
        Ok((metadata.revision, Some(selection)))
    }
    // Explicit BLOB expressions keep STAT4 from recompiling these fixed lookups
    // when the statement cache clears and rebinds the same typed domain.
    pub(crate) fn raw_policy_revisions(&self) -> Result<Option<[i64; 32]>, LogError> {
        self.database.read(|c| self.raw_policy_revisions_on(c))
    }

    fn raw_policy_revisions_on(&self, c: &Connection) -> Result<Option<[i64; 32]>, LogError> {
        let ready: bool = c.prepare_cached(
            "SELECT s.ordinal>=d.next_commit-1 FROM participant_kind_scan s JOIN event_domains d ON d.domain=s.domain WHERE s.domain=CAST(?1 AS BLOB)"
        )?.query_row([self.domain.0.as_slice()], |r| r.get(0))?;
        if !ready {
            return Ok(None);
        }
        let mut revisions = [-1; 32];
        let mut stmt = c.prepare_cached(
            "SELECT kind,ordinal FROM participant_policy_revisions WHERE domain=CAST(?1 AS BLOB) ORDER BY kind",
        )?;
        let mut rows = stmt.query([self.domain.0.as_slice()])?;
        while let Some(row) = rows.next()? {
            let kind = usize::try_from(row.get::<_, i64>(0)?)
                .map_err(|_| corrupt("invalid policy kind revision"))?;
            *revisions
                .get_mut(kind)
                .ok_or_else(|| corrupt("unsupported policy kind revision"))? =
                nonnegative(row.get(1)?)?;
        }
        Ok(Some(revisions))
    }

    /// Capture the repository part of a network observation in one read guard.
    /// A missing kind-index watermark is still unknown authorization evidence.
    pub(crate) fn network_authority_revisions(
        &self,
    ) -> Result<(i64, i64, Option<[i64; 32]>), LogError> {
        self.database
            .read(|c| self.authority_revisions_on(c, self.committed_source_on(c)?))
    }

    /// Read a companion revision under this same connection and commit stamp.
    /// The observer must check database identity and use only the supplied
    /// connection. It cannot acquire another owner lock or reenter storage.
    #[track_caller]
    pub(crate) fn network_authority_revisions_with<T>(
        &self,
        read: network::AuthorityRead<'_>,
        observe: impl FnOnce(
            &EncryptedDatabase,
            &Connection,
            Option<CommittedSource>,
        ) -> Result<T, LogError>,
    ) -> Result<
        (
            NetworkAuthorityRevisions,
            T,
            Option<network::HistorySyncBinding>,
        ),
        LogError,
    > {
        self.database.read(|c| {
            let committed = if let network::AuthorityRead::View(view, generation) = read {
                let (source, checked) = self.validated_view_source_on(c, view, None)?;
                if let Some(captured) = generation {
                    let current = self.published_order_on(
                        c,
                        &view.binding.conversation,
                        order::CausalOrder::Logical,
                        source,
                        checked,
                    )?;
                    if !current.is_some_and(|order| {
                        order.job == captured.job && order.count >= captured.count
                    }) {
                        return Err(LogError::StaleCursor);
                    }
                }
                source
            } else {
                self.committed_source_on(c)?
            };
            let authority = self.authority_revisions_on(c, committed)?;
            let companion = observe(&self.database, c, committed)?;
            let binding = match read {
                network::AuthorityRead::History(conversation) if authority.2.is_some() => {
                    Some(self.cached_history_binding_on(c, conversation, committed)?)
                }
                _ => None,
            };
            Ok((authority, companion, binding))
        })
    }

    fn authority_revisions_on(
        &self,
        c: &Connection,
        committed: Option<CommittedSource>,
    ) -> Result<NetworkAuthorityRevisions, LogError> {
        if let Some(committed) = committed
            && let Ok(last) = self.network_revisions.try_lock()
            && let Some(snapshot) = last.as_ref()
            && snapshot.committed == committed
        {
            return Ok(snapshot.revisions);
        }
        let (repair, source) = self.mailbox_revisions_on(c, committed)?;
        let revisions = (source, repair, self.raw_policy_revisions_on(c)?);
        if let Some(committed) = committed
            && let Ok(mut last) = self.network_revisions.try_lock()
        {
            *last = Some(NetworkRevisionSnapshot {
                committed,
                revisions,
                custody: None,
            });
        }
        Ok(revisions)
    }

    /// Scheduling only. Bound the number of primary-key lookups per wake.
    /// Larger sets and cold indexes keep the existing conservative invalidation.
    pub(crate) fn custody_work_revisions(
        &self,
        groups: &[ConversationId],
    ) -> Result<(i64, i64, Option<[i64; 32]>), LogError> {
        const MAX_SCOPED_GROUPS: usize = 16;
        if groups.len() > MAX_SCOPED_GROUPS {
            return self.network_authority_revisions();
        }
        self.database.read(|c| {
            let committed = self.committed_source_on(c)?;
            let (source, destructive, mut controls) = self.authority_revisions_on(c, committed)?;
            if let Some(kinds) = &mut controls {
                let message = EventKind::Message as usize;
                let manifest = EventKind::FileManifest as usize;
                if let Some(version) = committed
                    && let Ok(last) = self.network_revisions.try_lock()
                    && let Some(snapshot) = last.as_ref()
                    && snapshot.committed == version
                    && let Some((ids, maxima)) = &snapshot.custody
                    && ids.as_ref() == groups
                {
                    [kinds[message], kinds[manifest]] = *maxima;
                    return Ok((source, destructive, controls));
                }
                kinds[message] = -1;
                kinds[manifest] = -1;
                let mut statement = c.prepare_cached(CUSTODY_KINDS)?;
                for group in groups {
                    let mut rows = statement.query(params![
                        self.domain.0.as_slice(),
                        group.as_bytes().as_slice(),
                        message as i64,
                        manifest as i64
                    ])?;
                    while let Some(row) = rows.next()? {
                        let kind = if row.get::<_, bool>(0)? {
                            message
                        } else {
                            manifest
                        };
                        let ordinal = nonnegative(row.get(1)?)?;
                        kinds[kind] = kinds[kind].max(ordinal);
                    }
                }
                if let Some(version) = committed
                    && let Ok(mut last) = self.network_revisions.try_lock()
                    && let Some(snapshot) = last.as_mut()
                    && snapshot.committed == version
                {
                    snapshot.custody = Some((groups.into(), [kinds[message], kinds[manifest]]));
                }
            }
            Ok((source, destructive, controls))
        })
    }

    /// The fixed-int Event layout belongs to the repository codec. This bounded
    /// slice is a classification hint only; a matching control is still fetched
    /// and fully authenticated by get(). No ordinary message body is decoded.
    pub(crate) fn ciphertext_prefix(
        &self,
        header: &EventHeader,
        length: usize,
    ) -> Result<Vec<u8>, LogError> {
        if length > 64 {
            return Err(LogError::InvalidPageBudget);
        }
        self.database.read(|c| {
            let rowid = self.visible_event_rowid_on(c, &header.id)?;
            let mut prefix = vec![0; length.min(header.ciphertext_bytes)];
            self.read_ciphertext_prefix_on(c, header, rowid, &mut prefix)?;
            Ok(prefix)
        })
    }

    // The caller resolved this exact event's scope and rowid under this guard.
    pub(super) fn read_ciphertext_prefix_on(
        &self,
        c: &Connection,
        header: &EventHeader,
        rowid: i64,
        prefix: &mut [u8],
    ) -> Result<(), LogError> {
        if prefix.len() > 64 || prefix.len() > header.ciphertext_bytes {
            return Err(LogError::InvalidPageBudget);
        }
        // The codec's fixed-int prefix is 140 bytes plus its parent IDs.
        // sqlite3_blob_read reads only this bounded slice; SQL substr would
        // first materialize the complete overflow BLOB in SQLite's VM.
        let offset = header
            .parent_count
            .checked_mul(32)
            .and_then(|n| n.checked_add(140))
            .ok_or(LogError::RepositoryCounterExhausted)?;
        let body = c.blob_open("main", "retained_events", "body", rowid, true)?;
        if body.len() == header.stored_bytes {
            body.read_at_exact(prefix, offset)?;
        } else {
            if body
                .len()
                .checked_sub(8)
                .and_then(|n| n.checked_add(header.ciphertext_bytes))
                != Some(header.stored_bytes)
            {
                return Err(corrupt("stored event length disagrees with body"));
            }
            let mut extent = [0; 8];
            body.read_at_exact(&mut extent, offset)?;
            self.read_extent(c, header, u64::from_le_bytes(extent), prefix)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::eventlog::repository::pages::PageBudget;
    use crate::identity::device::DeviceIdentity;

    use crate::eventlog::repository::{
        maintenance::{MaintenanceState, ProfileMaintenanceToken},
        tests::{database, event},
    };

    #[test]
    fn idle_projection_revisions_skip_unchanged_sql_and_follow_append_and_retirement() {
        use crate::storage::database::observations::READ_GUARDS;
        let directory = tempfile::tempdir().unwrap();
        let db = database(&directory);
        let repository = EventRepository::new(db.clone(), EventDomainId([1; 16])).unwrap();
        repository.initialize_selections().unwrap();
        let steps = || {
            db.read(|c| {
                Ok(c.prepare_cached(PROJECTION_REVISIONS)?
                    .get_status(rusqlite::StatementStatus::VmStep))
            })
            .unwrap()
        };
        let check = || {
            let expected = (
                repository.source_revision().unwrap(),
                repository.destructive_policy_revision().unwrap(),
            );
            // The first wake is cold or follows a real source change.
            let guards = READ_GUARDS.get();
            assert_eq!(
                repository.projection_revisions_for_wake().unwrap(),
                expected
            );
            assert_eq!(READ_GUARDS.get() - guards, 1);
            for _ in 0..32 {
                assert_eq!(
                    repository.projection_revisions_for_wake().unwrap(),
                    expected
                );
            }
            assert_eq!(READ_GUARDS.get() - guards, 1);
            // A busy hint must take the regular observed path without
            // waiting on the cache while holding the connection.
            let busy = repository.projection_revisions.lock().unwrap();
            assert_eq!(
                repository.projection_revisions_for_wake().unwrap(),
                expected
            );
            assert_eq!(READ_GUARDS.get() - guards, 2);
            drop(busy);
            assert_eq!(repository.projection_revisions().unwrap(), expected);
            let before = steps();
            assert!(before > 0);
            for _ in 0..32 {
                assert_eq!(repository.projection_revisions().unwrap(), expected);
            }
            assert_eq!(steps(), before);
            expected
        };
        let empty = check();
        let first = event(
            &DeviceIdentity::generate(),
            1,
            vec![],
            1,
            EventKind::Message,
        );
        repository.append(&first).unwrap();
        let appended = check();
        assert!(appended.0 > empty.0);
        assert_eq!(appended.1, empty.1);
        repository
            .drop_conversation(&first.conversation_id)
            .unwrap();
        assert!(check().1 > appended.1);
    }

    #[test]
    fn idle_resource_kind_metadata_terminal_is_read_only_and_appends_advance() {
        let directory = tempfile::tempdir().unwrap();
        let db = database(&directory);
        let repository = EventRepository::new(db.clone(), EventDomainId([1; 16])).unwrap();
        repository.initialize_selections().unwrap();
        let budget = PreparationBudget::default();
        assert!(repository.prepare_kind_metadata_step(budget).unwrap().ready);
        let changes = db.read(|c| Ok(c.total_changes())).unwrap();
        let commits = db.successful_write_commits();
        for _ in 0..8 {
            let step = repository.prepare_kind_metadata_step(budget).unwrap();
            assert!(step.ready);
            assert_eq!(step.rows, 0);
        }
        assert_eq!(db.read(|c| Ok(c.total_changes())).unwrap(), changes);
        assert_eq!(db.successful_write_commits(), commits);
        let author = DeviceIdentity::generate();
        let appended = event(&author, 1, vec![], 1, EventKind::Message);
        repository.append(&appended).unwrap();
        assert!(repository.prepare_kind_metadata_step(budget).unwrap().ready);
        assert!(
            repository
                .raw_kind_revisions(appended.conversation_id)
                .unwrap()
                .unwrap()[EventKind::Message as usize]
                >= 0
        );
        let revisions = repository.network_authority_revisions().unwrap();
        let read_steps = || {
            db.read(|c| {
            let statement = c.prepare_cached("SELECT kind,ordinal FROM participant_policy_revisions WHERE domain=CAST(?1 AS BLOB) ORDER BY kind")?;
            Ok(statement.get_status(rusqlite::StatementStatus::VmStep))
        }).unwrap()
        };
        let first_steps = read_steps();
        assert!(first_steps > 0);
        for _ in 0..16 {
            assert_eq!(repository.network_authority_revisions().unwrap(), revisions);
        }
        assert_eq!(
            read_steps(),
            first_steps,
            "unchanged policy revisions reran the SQL query"
        );
        let other = ConversationId::new([2; 32]);
        let message_slot = EventKind::Message as usize;
        let work = |groups: &[ConversationId]| repository.custody_work_revisions(groups).unwrap().2;
        assert_eq!(work(&[other]).unwrap()[message_slot], -1);
        assert!(work(&[appended.conversation_id]).unwrap()[message_slot] >= 0);
        let steps = || {
            db.read(|c| {
                Ok(c.prepare_cached(CUSTODY_KINDS)?
                    .get_status(rusqlite::StatementStatus::VmStep))
            })
            .unwrap()
        };
        let before = steps();
        assert!(before > 0);
        for _ in 0..16 {
            assert!(work(&[appended.conversation_id]).unwrap()[message_slot] >= 0);
            assert_eq!(repository.network_authority_revisions().unwrap(), revisions);
        }
        assert_eq!(
            steps(),
            before,
            "unchanged groups repeated the custody scan"
        );
        assert_eq!(work(&[other]).unwrap()[message_slot], -1);
        assert!(steps() > before);
        assert_eq!(repository.network_authority_revisions().unwrap(), revisions);
        let many: Vec<_> = (2..=18)
            .map(|byte| ConversationId::new([byte; 32]))
            .collect();
        assert_eq!(
            work(&many),
            repository.network_authority_revisions().unwrap().2
        );
        db.transaction(|c| {
            c.execute("DELETE FROM participant_kind_scan", [])?;
            Ok(())
        })
        .unwrap();
        assert!(repository.prepare_kind_metadata_step(budget).is_err());
        db.transaction(|c| {
            c.execute(
                "INSERT INTO participant_kind_scan(domain,ordinal) VALUES(?1,-1)",
                [repository.domain.0.as_slice()],
            )?;
            Ok(())
        })
        .unwrap();
        assert!(
            work(&[other]).is_none(),
            "a cold index needs the source fallback"
        );
        let recovered = repository.prepare_kind_metadata_step(budget).unwrap();
        assert!(recovered.ready);
        assert_eq!(recovered.rows, 1);
        assert!(
            repository
                .raw_kind_revisions(appended.conversation_id)
                .unwrap()
                .is_some()
        );
    }

    fn profile_snapshot(repository: &EventRepository) -> ProfileMaintenanceToken {
        let identity = DeviceIdentity::generate();
        let conversation = ConversationId::new([1; 32]);
        for seq in 1..=12 {
            repository
                .append(&event(&identity, seq, vec![], seq, EventKind::Profile))
                .unwrap();
        }
        repository
            .request_profile_maintenance(&conversation)
            .unwrap();
        let token = repository.begin_profile_maintenance().unwrap();
        for _ in 0..100 {
            if repository
                .step_profile_maintenance(token, PageBudget::default())
                .unwrap()
                .state
                == MaintenanceState::Ready
            {
                return token;
            }
        }
        panic!("profile snapshot did not finish");
    }

    #[test]
    fn participant_receive_repair_revision_shares_only_committed_mailbox_reads() {
        let directory = tempfile::tempdir().unwrap();
        let db = database(&directory);
        let domain = EventDomainId([1; 16]);
        let repository = EventRepository::new(db.clone(), domain).unwrap();
        repository.initialize_selections().unwrap();
        let writer = EventRepository::new(db.clone(), domain).unwrap();
        let steps = || {
            db.read(|c| {
                Ok(c.prepare_cached(MAILBOX_REVISIONS)?
                    .get_status(rusqlite::StatementStatus::VmStep))
            })
            .unwrap()
        };
        let repair = repository.receive_repair_revision().unwrap();
        let cold = steps();
        assert!(
            cold > 0,
            "a repair-only read must populate the shared binding"
        );
        let empty = repository.mailbox_revisions().unwrap();
        assert_eq!(repair, empty.0);
        // Loading network policy after a receipt must not reread its binding.
        let authority = repository.network_authority_revisions().unwrap();
        assert_eq!((authority.1, authority.0), empty);
        for _ in 0..32 {
            assert_eq!(repository.receive_repair_revision().unwrap(), repair);
            assert_eq!(repository.mailbox_revisions().unwrap(), empty);
        }
        assert_eq!(steps(), cold);
        let busy = repository.mailbox_revisions.lock().unwrap();
        assert_eq!(repository.receive_repair_revision().unwrap(), repair);
        let busy_repair = steps();
        assert!(busy_repair > cold);
        assert_eq!(repository.mailbox_revisions().unwrap(), empty);
        drop(busy);
        assert!(steps() > busy_repair);

        // The same lease can have more than one repository handle. A write
        // through the other handle invalidates both cached observations.
        let first = event(
            &DeviceIdentity::generate(),
            1,
            vec![],
            1,
            EventKind::Message,
        );
        writer.append(&first).unwrap();
        let authority = repository.network_authority_revisions().unwrap();
        assert!(authority.0 > empty.1);
        let after = steps();
        assert!(after > 0);
        let appended = (empty.0, authority.0);
        assert_eq!(repository.mailbox_revisions().unwrap(), appended);
        assert_eq!(steps(), after);
        writer.drop_conversation(&first.conversation_id).unwrap();
        let retired = repository.receive_repair_revision().unwrap();
        assert!(retired > appended.0);
        assert_eq!(repository.mailbox_revisions().unwrap().0, retired);
    }

    #[test]
    fn participant_receive_repair_revision_reads_uncommitted_rows_without_caching_them() {
        let directory = tempfile::tempdir().unwrap();
        let db = database(&directory);
        let domain = EventDomainId([1; 16]);
        let repository = EventRepository::new(db.clone(), domain).unwrap();
        repository.initialize_selections().unwrap();
        let original = repository.mailbox_revisions().unwrap();
        let rolled_back = db.transaction(|c| {
            c.execute(
                "INSERT INTO participant_destructive_revisions VALUES(?1,1)
                 ON CONFLICT(domain) DO UPDATE SET revision=revision+1",
                [domain.0.as_slice()],
            )?;
            let observed = repository.committed_source_on(c)?;
            assert!(observed.is_none());
            assert_eq!(
                repository.mailbox_revisions_on(c, observed)?,
                (original.0 + 1, original.1)
            );
            assert_eq!(
                repository
                    .mailbox_revisions
                    .lock()
                    .unwrap()
                    .as_ref()
                    .unwrap()
                    .1,
                original
            );
            Err::<(), _>(LogError::StaleCursor)
        });
        assert!(matches!(rolled_back, Err(LogError::StaleCursor)));
        assert_eq!(repository.mailbox_revisions().unwrap(), original);
    }

    #[test]
    fn participant_receive_repair_revision_survives_profile_compaction_and_reopen() {
        let directory = tempfile::tempdir().unwrap();
        let domain = EventDomainId([1; 16]);
        let repository = EventRepository::new(database(&directory), domain).unwrap();
        repository.initialize_selections().unwrap();
        let token = profile_snapshot(&repository);
        let repair = repository.receive_repair_revision().unwrap();
        assert_eq!(repository.mailbox_revisions().unwrap().0, repair);
        let destructive = repository.destructive_policy_revision().unwrap();
        assert_eq!(
            repository.apply_profile_maintenance(token).unwrap().dropped,
            10
        );
        assert_eq!(
            repository.destructive_policy_revision().unwrap(),
            destructive + 1
        );
        assert_eq!(
            repository.receive_repair_revision().unwrap(),
            repair,
            "semantic Profile compaction preserves incoming traversal coverage"
        );
        let compacted = repository.mailbox_revisions().unwrap();
        assert_eq!(compacted, (repair, repository.source_revision().unwrap()));
        assert_eq!(
            repository.projection_revisions().unwrap().1,
            destructive + 1
        );
        drop(repository);
        let database = database(&directory);
        EventRepository::validate_existing_domain(&database, domain).unwrap();
        let reopened = EventRepository::new(database, domain).unwrap();
        reopened.initialize_selections().unwrap();
        assert_eq!(
            reopened.destructive_policy_revision().unwrap(),
            destructive + 1
        );
        assert_eq!(reopened.mailbox_revisions().unwrap(), compacted);
        assert_eq!(reopened.receive_repair_revision().unwrap(), repair);
        assert_eq!(reopened.count(&ConversationId::new([1; 32])).unwrap(), 2);
    }

    #[test]
    fn participant_receive_repair_revision_preserves_real_erase_and_append_semantics() {
        let directory = tempfile::tempdir().unwrap();
        let repository =
            EventRepository::new(database(&directory), EventDomainId([1; 16])).unwrap();
        repository.initialize_selections().unwrap();
        let identity = DeviceIdentity::generate();
        let first = event(&identity, 1, vec![], 1, EventKind::Message);
        let repair = repository.receive_repair_revision().unwrap();
        let check_binding = || {
            let expected = (
                repository.receive_repair_revision().unwrap(),
                repository.source_revision().unwrap(),
            );
            assert_eq!(repository.mailbox_revisions().unwrap(), expected);
        };
        check_binding();
        repository.append(&first).unwrap();
        check_binding();
        assert_eq!(repository.receive_repair_revision().unwrap(), repair);
        repository
            .drop_conversation(&first.conversation_id)
            .unwrap();
        check_binding();
        let erased = repository.receive_repair_revision().unwrap();
        assert!(
            erased > repair,
            "real retained-history erasure requires repair"
        );
        assert_eq!(erased, repository.destructive_policy_revision().unwrap());
    }

    #[test]
    fn participant_receive_repair_revision_profile_failure_rolls_back_before_retry() {
        let directory = tempfile::tempdir().unwrap();
        let database = database(&directory);
        let repository = EventRepository::new(database.clone(), EventDomainId([1; 16])).unwrap();
        repository.initialize_selections().unwrap();
        let token = profile_snapshot(&repository);
        let repair = repository.receive_repair_revision().unwrap();
        let destructive = repository.destructive_policy_revision().unwrap();
        database.transaction(|c| {
            c.execute_batch("CREATE TEMP TRIGGER fail_classified_compaction BEFORE DELETE ON retained_events BEGIN SELECT RAISE(ABORT,'injected classified compaction failure'); END;")?;
            Ok(())
        }).unwrap();
        assert!(repository.apply_profile_maintenance(token).is_err());
        assert_eq!(
            repository.destructive_policy_revision().unwrap(),
            destructive
        );
        assert_eq!(repository.receive_repair_revision().unwrap(), repair);
        assert_eq!(repository.count(&ConversationId::new([1; 32])).unwrap(), 12);
        database
            .transaction(|c| {
                c.execute_batch("DROP TRIGGER fail_classified_compaction")?;
                Ok(())
            })
            .unwrap();
        assert_eq!(
            repository.apply_profile_maintenance(token).unwrap().dropped,
            10
        );
        assert_eq!(
            repository.destructive_policy_revision().unwrap(),
            destructive + 1
        );
        assert_eq!(repository.receive_repair_revision().unwrap(), repair);
    }

    #[test]
    fn participant_receive_repair_revision_classifies_each_conversation_and_scopes_domain() {
        let directory = tempfile::tempdir().unwrap();
        let database = database(&directory);
        let repository = EventRepository::new(database.clone(), EventDomainId([1; 16])).unwrap();
        let other_domain = EventRepository::new(database, EventDomainId([2; 16])).unwrap();
        repository.initialize_selections().unwrap();
        other_domain.initialize_selections().unwrap();
        let identity = DeviceIdentity::generate();
        for conversation in [ConversationId::new([1; 32]), ConversationId::new([2; 32])] {
            for seq in 1..=12 {
                repository
                    .append(&Event::new(
                        &identity,
                        conversation,
                        seq,
                        vec![],
                        seq,
                        seq,
                        EventKind::Profile,
                        vec![42; 128],
                    ))
                    .unwrap();
            }
            repository
                .request_profile_maintenance(&conversation)
                .unwrap();
        }
        let token = repository.begin_profile_maintenance().unwrap();
        for turn in 0..100 {
            let progress = repository
                .step_profile_maintenance(token, PageBudget::default())
                .unwrap();
            if progress.state == MaintenanceState::Ready {
                break;
            }
            assert!(turn < 99, "multi-conversation snapshot did not finish");
        }
        assert_eq!(
            repository.apply_profile_maintenance(token).unwrap().dropped,
            20
        );
        assert_eq!(repository.destructive_policy_revision().unwrap(), 2);
        assert_eq!(repository.receive_repair_revision().unwrap(), 0);
        for conversation in [ConversationId::new([1; 32]), ConversationId::new([2; 32])] {
            assert_eq!(
                repository
                    .conversation_destructive_epoch(&conversation)
                    .unwrap(),
                1
            );
            assert_eq!(
                other_domain
                    .conversation_destructive_epoch(&conversation)
                    .unwrap(),
                0
            );
        }
        assert_eq!(other_domain.destructive_policy_revision().unwrap(), 0);
        assert_eq!(other_domain.receive_repair_revision().unwrap(), 0);
        repository
            .drop_conversation(&ConversationId::new([1; 32]))
            .unwrap();
        let raw = repository.destructive_policy_revision().unwrap();
        assert!(raw > 2);
        assert_eq!(repository.receive_repair_revision().unwrap(), raw - 2);
        assert_eq!(other_domain.receive_repair_revision().unwrap(), 0);
        assert!(
            repository
                .conversation_destructive_epoch(&ConversationId::new([1; 32]))
                .unwrap()
                > 1
        );
        assert_eq!(
            repository
                .conversation_destructive_epoch(&ConversationId::new([2; 32]))
                .unwrap(),
            1
        );
        repository
            .append(&Event::new(
                &identity,
                ConversationId::new([2; 32]),
                13,
                vec![],
                13,
                13,
                EventKind::Profile,
                vec![42; 128],
            ))
            .unwrap();
        assert_eq!(
            repository
                .conversation_destructive_epoch(&ConversationId::new([2; 32]))
                .unwrap(),
            1
        );
    }

    #[test]
    fn participant_receive_repair_revision_legacy_migration_preserves_prior_destruction() {
        let directory = tempfile::tempdir().unwrap();
        let domain = EventDomainId([1; 16]);
        let db = database(&directory);
        let repository = EventRepository::new(db.clone(), domain).unwrap();
        repository.initialize_selections().unwrap();
        let row = event(
            &DeviceIdentity::generate(),
            1,
            vec![],
            1,
            EventKind::Message,
        );
        repository.append(&row).unwrap();
        repository.drop_conversation(&row.conversation_id).unwrap();
        let raw = repository.destructive_policy_revision().unwrap();
        assert!(raw > 0);
        db.transaction(|c| {
            c.execute_batch("DROP TABLE participant_semantic_compaction_revisions")?;
            Ok(())
        })
        .unwrap();
        drop(repository);
        drop(db);
        let db = database(&directory);
        EventRepository::validate_existing_domain(&db, domain).unwrap();
        let repository = EventRepository::new(db, domain).unwrap();
        repository.initialize_selections().unwrap();
        assert_eq!(repository.receive_repair_revision().unwrap(), raw);
        let token = profile_snapshot(&repository);
        assert_eq!(
            repository.apply_profile_maintenance(token).unwrap().dropped,
            10
        );
        assert_eq!(repository.destructive_policy_revision().unwrap(), raw + 1);
        assert_eq!(repository.receive_repair_revision().unwrap(), raw);
    }

    #[test]
    fn participant_receive_repair_revision_bare_repository_compaction_needs_no_registry() {
        let directory = tempfile::tempdir().unwrap();
        let repository =
            EventRepository::new(database(&directory), EventDomainId([1; 16])).unwrap();
        let token = profile_snapshot(&repository);
        assert_eq!(
            repository.apply_profile_maintenance(token).unwrap().dropped,
            10
        );
        repository.database.read(|c| {
            let exists: bool = c.query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='participant_semantic_compaction_revisions')",
                [], |row| row.get(0),
            )?;
            assert!(!exists, "raw repository compaction does not create participant metadata");
            Ok(())
        }).unwrap();
    }

    #[test]
    fn participant_receive_repair_revision_partial_registry_fails_closed() {
        for missing in [
            "participant_semantic_compaction_revisions",
            "participant_destructive_revisions",
        ] {
            let directory = tempfile::tempdir().unwrap();
            let repository =
                EventRepository::new(database(&directory), EventDomainId([1; 16])).unwrap();
            repository.initialize_selections().unwrap();
            repository.mailbox_revisions().unwrap();
            repository.network_authority_revisions().unwrap();
            repository
                .database
                .transaction(|c| {
                    c.execute_batch(&format!("DROP TABLE {missing}"))?;
                    Ok(())
                })
                .unwrap();
            assert!(repository.receive_repair_revision().is_err());
            assert!(repository.mailbox_revisions().is_err());
            assert!(repository.network_authority_revisions().is_err());
            assert!(
                repository
                    .database
                    .transaction(|c| repository.record_profile_compaction_on(c))
                    .is_err()
            );
        }
    }

    #[test]
    fn participant_receive_repair_revision_rejects_invalid_classified_counts() {
        use rusqlite::types::Value;
        for invalid in [
            Value::Integer(-1),
            Value::Integer(2),
            Value::Real(0.5),
            Value::Text("invalid".into()),
        ] {
            let directory = tempfile::tempdir().unwrap();
            let repository =
                EventRepository::new(database(&directory), EventDomainId([1; 16])).unwrap();
            repository.initialize_selections().unwrap();
            repository.mailbox_revisions().unwrap();
            repository.network_authority_revisions().unwrap();
            repository
                .database
                .transaction(|c| {
                    c.execute(
                        "INSERT INTO participant_destructive_revisions VALUES(?1,1)",
                        [repository.domain.0.as_slice()],
                    )?;
                    c.execute_batch("PRAGMA ignore_check_constraints=ON")?;
                    c.execute(
                        "INSERT INTO participant_semantic_compaction_revisions VALUES(?1,?2)",
                        params![repository.domain.0.as_slice(), invalid],
                    )?;
                    c.execute_batch("PRAGMA ignore_check_constraints=OFF")?;
                    Ok(())
                })
                .unwrap();
            assert!(repository.receive_repair_revision().is_err());
            assert!(repository.mailbox_revisions().is_err());
            assert!(repository.network_authority_revisions().is_err());
            assert!(
                repository
                    .database
                    .transaction(|c| repository.record_profile_compaction_on(c))
                    .is_err()
            );
            assert_eq!(repository.destructive_policy_revision().unwrap(), 1);
        }
    }

    #[test]
    fn participant_receive_repair_revision_exhaustion_rolls_back_profile_publication() {
        let directory = tempfile::tempdir().unwrap();
        let repository =
            EventRepository::new(database(&directory), EventDomainId([1; 16])).unwrap();
        repository.initialize_selections().unwrap();
        let token = profile_snapshot(&repository);
        repository
            .database
            .transaction(|c| {
                c.execute(
                    "INSERT INTO participant_destructive_revisions VALUES(?1,?2)",
                    params![repository.domain.0.as_slice(), i64::MAX],
                )?;
                c.execute(
                    "INSERT INTO participant_semantic_compaction_revisions VALUES(?1,?2)",
                    params![repository.domain.0.as_slice(), i64::MAX],
                )?;
                Ok(())
            })
            .unwrap();
        assert!(matches!(
            repository
                .database
                .transaction(|c| repository.record_profile_compaction_on(c)),
            Err(LogError::RepositoryCounterExhausted)
        ));
        assert!(repository.apply_profile_maintenance(token).is_err());
        assert_eq!(repository.destructive_policy_revision().unwrap(), i64::MAX);
        assert_eq!(repository.receive_repair_revision().unwrap(), 0);
        assert_eq!(repository.count(&ConversationId::new([1; 32])).unwrap(), 12);
    }

    #[test]
    fn participant_ciphertext_prefix_reads_exact_slice_after_large_parent_vectors() {
        let directory = tempfile::tempdir().unwrap();
        let repository = EventRepository::new(
            super::super::super::tests::database(&directory),
            EventDomainId([1; 16]),
        )
        .unwrap();
        let identity = DeviceIdentity::generate();
        let conversation = ConversationId::new([1; 32]);
        let mut parents = Vec::new();
        for seq in 1..=1025 {
            let event = Event::new(
                &identity,
                conversation,
                seq,
                vec![],
                seq,
                0,
                EventKind::Message,
                vec![],
            );
            repository.append(&event).unwrap();
            parents.push(event.id);
        }
        for (index, count) in [0, 257, 1025].into_iter().enumerate() {
            let body = Event::new(
                &identity,
                conversation,
                2000 + index as u64,
                parents[..count].to_vec(),
                2000 + index as u64,
                0,
                EventKind::Message,
                (0..64).collect(),
            );
            repository.append(&body).unwrap();
            let header = repository.header(&body.id).unwrap().unwrap();
            let before = repository.body_read_counts();
            assert_eq!(
                repository.ciphertext_prefix(&header, 40).unwrap(),
                body.ciphertext[..40]
            );
            assert_eq!(
                repository.ciphertext_prefix(&header, 64).unwrap(),
                body.ciphertext
            );
            assert!(matches!(
                repository.ciphertext_prefix(&header, 65),
                Err(LogError::InvalidPageBudget)
            ));
            assert_eq!(
                repository.body_read_counts(),
                before,
                "incremental BLOB reads do not fetch/decode the full Event"
            );
            assert_eq!(
                repository.get(&body.id).unwrap().unwrap(),
                body,
                "classification never mutates the signed source"
            );
        }
    }

    #[test]
    fn participant_kind_metadata_backfill_counts_rejected_controls_without_body_reads() {
        let directory = tempfile::tempdir().unwrap();
        let repository = EventRepository::new(
            super::super::super::tests::database(&directory),
            EventDomainId([1; 16]),
        )
        .unwrap();
        let identity = DeviceIdentity::generate();
        let conversation = ConversationId::new([1; 32]);
        for seq in 1..=33 {
            let event = Event::new(
                &identity,
                conversation,
                seq,
                vec![],
                seq,
                0,
                EventKind::ChannelAccountAuthority,
                vec![255; 2048],
            );
            repository.append(&event).unwrap();
        }
        repository.initialize_selections().unwrap();
        assert!(
            repository
                .raw_kind_revisions(conversation)
                .unwrap()
                .is_none()
        );
        let before = repository.body_read_counts();
        let mut examined = 0;
        loop {
            let step = repository
                .prepare_kind_metadata_step(PreparationBudget {
                    rows: 7,
                    edges: 7,
                    bytes: 4096,
                })
                .unwrap();
            assert!(step.rows <= 7);
            examined += step.rows;
            if step.ready {
                break;
            }
        }
        assert_eq!(examined, 33);
        let stamp = repository
            .raw_kind_revisions(conversation)
            .unwrap()
            .unwrap();
        assert_eq!(
            stamp[EventKind::ChannelAccountAuthority as usize],
            32,
            "raw revisions include semantically rejected signed controls"
        );
        let ordinary = Event::new(
            &identity,
            conversation,
            34,
            vec![],
            34,
            0,
            EventKind::Message,
            vec![1],
        );
        repository.append(&ordinary).unwrap();
        assert_eq!(
            repository
                .raw_kind_revisions(conversation)
                .unwrap()
                .unwrap()[EventKind::ChannelAccountAuthority as usize],
            32
        );
        assert!(
            repository
                .prepare_kind_metadata_step(PreparationBudget::default())
                .unwrap()
                .ready
        );
        assert_eq!(repository.body_read_counts(), before);
    }
}
