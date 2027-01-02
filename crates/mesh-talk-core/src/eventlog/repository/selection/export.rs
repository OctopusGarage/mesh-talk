//! Have closure resumes both the selected vertex and its parent edge. Cursor and
//! flags commit together, so cancellation/failure cannot publish partial output.
use super::*;
use crate::eventlog::sync::network::{PreparationBudget, PreparationStep};
pub(super) const DDL:&str="
CREATE TABLE IF NOT EXISTS participant_sync_export_work(
 view BLOB PRIMARY KEY,rank INTEGER NOT NULL,parent_after BLOB,sibling_closed INTEGER NOT NULL,own_closed INTEGER NOT NULL,
 FOREIGN KEY(view) REFERENCES participant_sync_views(id)
) WITHOUT ROWID;";
const PUBLISH_EXPORT: &str = "UPDATE participant_work.participant_sync_export_work
    SET rank=?2,parent_after=?3,sibling_closed=?4,own_closed=?5 WHERE view=?1";

impl EventRepository {
    pub(crate) fn reset_selected_export_step(
        &self,
        selection: &Selection,
        view: &NetworkView,
        budget: PreparationBudget,
    ) -> Result<PreparationStep, LogError> {
        budget.validate()?;
        let limit = budget.rows_for(32)?;
        // A reset can change every outgoing flag. Even a failed reset may
        // discard this hint. Only a fresh committed pass rebuilds it.
        selection
            .outgoing_prefix
            .store(0, std::sync::atomic::Ordering::Relaxed);
        self.database.selection_work_transaction(|c| {
            self.require_selection_on(c,selection)?;self.validate_network_on(c,view)?;
            let deleted=c.execute("DELETE FROM participant_work.participant_sync_have WHERE view=?1 AND id IN (SELECT id FROM participant_work.participant_sync_have WHERE view=?1 LIMIT ?2)",params![selection.id.as_slice(),limit as i64])?;
            if deleted==0 {c.execute("INSERT INTO participant_work.participant_sync_export_work VALUES(?1,-1,NULL,1,1) ON CONFLICT(view) DO UPDATE SET rank=-1,parent_after=NULL,sibling_closed=1,own_closed=1",[selection.id.as_slice()])?;}
            Ok(PreparationStep{ready:deleted==0,rows:deleted,bytes:deleted*32,edges:0})
        })
    }
    pub(crate) fn stage_selected_have(
        &self,
        selection: &Selection,
        view: &NetworkView,
        ids: &[EventId],
    ) -> Result<(), LogError> {
        self.database.selection_work_transaction(|c| {
            self.require_selection_on(c, selection)?;
            self.validate_network_on(c, view)?;
            let mut stmt = c.prepare(
                "INSERT OR IGNORE INTO participant_work.participant_sync_have VALUES(?1,?2)",
            )?;
            for id in ids {
                stmt.execute(params![selection.id.as_slice(), id.as_bytes().as_slice()])?;
            }
            Ok(())
        })
    }
    // Call after checking the selection owner and source on this connection.
    // A missing cursor must propagate the storage error even for a ready view.
    pub(super) fn selected_export_complete_on(
        c: &Connection,
        selection: &Selection,
    ) -> Result<bool, LogError> {
        let mut statement = c.prepare_cached(
            "SELECT NOT EXISTS(SELECT 1 FROM participant_work.participant_sync_rows r WHERE r.view=w.view AND r.rank>w.rank) FROM participant_work.participant_sync_export_work w WHERE w.view=?1",
        )?;
        Ok(statement.query_row([selection.id.as_slice()], |r| r.get::<_, bool>(0))?)
    }

    // Without a parent closure each outgoing flag depends only on its own
    // candidate. Stream the bounded rank range once, then publish precisely
    // those flags under the same selection transaction. Ranks can have gaps.
    fn independent_export_page(
        c: &Connection,
        key: &[u8],
        after: i64,
        mut prefix: u64,
        limit: usize,
    ) -> Result<(PreparationStep, u64), LogError> {
        let mut scan = c.prepare(
            "SELECT id,rank,candidate,selected,own FROM participant_work.participant_sync_rows
             WHERE view=CAST(?1 AS BLOB) AND rank>CAST(?2 AS INTEGER)
             ORDER BY rank LIMIT CAST(?3 AS INTEGER)",
        )?;
        let mut last = after;
        let mut count = 0;
        {
            let mut rows = scan.query(params![key, after, limit as i64])?;
            while let Some(row) = rows.next()? {
                // Keep the scalar path's decoding checks before publishing.
                row.get::<_, [u8; 32]>(0)?;
                last = row.get(1)?;
                let candidate = row.get::<_, bool>(2)?;
                row.get::<_, bool>(3)?;
                row.get::<_, bool>(4)?;
                if candidate && u64::try_from(last) == Ok(prefix) {
                    prefix += 1;
                }
                count += 1;
            }
        }
        if count != 0 {
            let mut update = c.prepare(
                "UPDATE participant_work.participant_sync_rows
                 SET sibling=(candidate<>0),outgoing=(candidate<>0)
                 WHERE view=CAST(?1 AS BLOB)
                   AND rank>CAST(?2 AS INTEGER) AND rank<=CAST(?3 AS INTEGER)
                   AND (sibling<>(candidate<>0) OR outgoing<>(candidate<>0))",
            )?;
            update.execute(params![key, after, last])?;
            c.execute(
                PUBLISH_EXPORT,
                params![key, last, None::<[u8; 32]>, true, true],
            )?;
            #[cfg(test)]
            record_export_runs(&scan, None, &update);
        }
        // A full page needs the usual terminal check on the next turn.
        Ok((
            PreparationStep {
                ready: count < limit,
                rows: count,
                bytes: count * 64,
                edges: 0,
            },
            prefix,
        ))
    }

    pub(crate) fn selected_export_step(
        &self,
        selection: &Selection,
        view: &NetworkView,
        sibling_closure: bool,
        own_closure: bool,
        budget: PreparationBudget,
    ) -> Result<PreparationStep, LogError> {
        budget.validate()?;
        let limit = budget.rows_for(64)?;
        // Completed preparation is observation, not derived work. Installing
        // the write authorizer even for a no-op expires every cached SQL VM.
        // Validate the live selection/source and its actual cursor under the
        // same database lock; a missing cursor remains a storage error.
        let complete = self.database.read(|c| {
            self.require_selection_on(c, selection)?;
            self.validate_network_on(c, view)?;
            Self::selected_export_complete_on(c, selection)
        })?;
        if complete {
            return Ok(PreparationStep {
                ready: true,
                ..PreparationStep::default()
            });
        }
        // Another owner may change state after the preflight; the write path
        // independently revalidates and rereads progress before publishing it.
        let (step, prefix) = self.database.selection_work_transaction(|c| {
            self.require_selection_on(c, selection)?;
            self.validate_network_on(c, view)?;
            let mut prefix = selection.outgoing_prefix();
            let key = selection.id.as_slice();
            let (mut after, mut edge_after, mut sibling_closed, mut own_closed):
                (i64, Option<[u8; 32]>, bool, bool) = c.query_row(
                "SELECT rank,parent_after,sibling_closed,own_closed
                 FROM participant_work.participant_sync_export_work WHERE view=?1",
                [key],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )?;
            // Small budgets cost less with the existing point statements.
            if limit >= 8 && !sibling_closure && !own_closure {
                return Self::independent_export_page(c, key, after, prefix, limit);
            }
            let original = (after, edge_after, sibling_closed, own_closed);
            // The selection authorizer changes at transaction boundaries. Keep
            // these programs local and rebind each rank under this guard. As
            // in selection preparation, cast parameters for stable STAT4 plans.
            let mut next = c.prepare(
                "SELECT id,rank,candidate,selected,own FROM participant_work.participant_sync_rows
                 WHERE view=CAST(?1 AS BLOB) AND rank>CAST(?2 AS INTEGER) ORDER BY rank LIMIT 1",
            )?;
            let mut parents = None;
            let mut update = c.prepare(
                "UPDATE participant_work.participant_sync_rows SET sibling=?3,outgoing=?4
                 WHERE view=CAST(?1 AS BLOB) AND id=CAST(?2 AS BLOB) AND (sibling<>?3 OR outgoing<>?4)",
            )?;
            let mut step = PreparationStep::default();
            while step.rows < budget.rows && step.edges < budget.edges && step.bytes + 64 <= budget.bytes {
                let row: Option<([u8; 32], i64, bool, bool, bool)> = next
                    .query_row(params![key, after], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))
                    .optional()?;
                let Some((id, rank, candidate, selected, own)) = row else {
                    step.ready = true;
                    break;
                };
                if candidate && (sibling_closure || own_closure) {
                    let limit = (budget.edges - step.edges).min((budget.bytes - step.bytes) / 64);
                    if parents.is_none() {
                        parents = Some(c.prepare(
                            "SELECT p.parent,
                             EXISTS(SELECT 1 FROM participant_work.participant_sync_have h
                                    WHERE h.view=CAST(?3 AS BLOB) AND h.id=p.parent),
                             COALESCE((SELECT sibling FROM participant_work.participant_sync_rows r
                                       WHERE r.view=CAST(?3 AS BLOB) AND r.id=p.parent AND r.rank<CAST(?4 AS INTEGER)),0),
                             COALESCE((SELECT outgoing FROM participant_work.participant_sync_rows r
                                       WHERE r.view=CAST(?3 AS BLOB) AND r.id=p.parent AND r.rank<CAST(?4 AS INTEGER)),0)
                             FROM retained_event_parents p WHERE p.domain=CAST(?1 AS BLOB)
                               AND p.child=CAST(?2 AS BLOB) AND p.parent>COALESCE(CAST(?5 AS BLOB),x'')
                             ORDER BY p.parent LIMIT CAST(?6 AS INTEGER)",
                        )?);
                    }
                    let mut rows = parents.as_mut().expect("prepared parent lookup").query(
                        params![self.domain.0.as_slice(), id, key, rank, edge_after, limit as i64],
                    )?;
                    let mut examined = 0;
                    while let Some(row) = rows.next()? {
                        // Validate every column even after an earlier parent
                        // excluded this row or the receiver already has it.
                        let parent = row.get::<_, [u8; 32]>(0)?;
                        let have = row.get::<_, bool>(1)?;
                        let sibling = row.get::<_, bool>(2)?;
                        let outgoing = row.get::<_, bool>(3)?;
                        sibling_closed &= have || sibling;
                        own_closed &= have || outgoing;
                        edge_after = Some(parent);
                        examined += 1;
                    }
                    step.edges += examined;
                    step.bytes += examined * 64;
                    if examined == limit {
                        continue;
                    }
                }
                let sibling = candidate && (!sibling_closure || selected && sibling_closed);
                let outgoing = sibling && (!own_closure || own && own_closed);
                update.execute(params![key, id, sibling, outgoing])?;
                if outgoing && u64::try_from(rank) == Ok(prefix) {
                    prefix += 1;
                }
                after = rank;
                edge_after = None;
                sibling_closed = true;
                own_closed = true;
                step.rows += 1;
                step.bytes += 64;
            }
            // Terminal polling retains fresh selection/source checks above but
            // has no new cursor to publish, for either network consumer.
            if original != (after, edge_after, sibling_closed, own_closed) {
                c.execute(
                    PUBLISH_EXPORT,
                    params![key, after, edge_after, sibling_closed, own_closed],
                )?;
            }
            #[cfg(test)]
            record_export_runs(&next, parents.as_ref(), &update);
            Ok((step, prefix))
        })?;
        selection
            .outgoing_prefix
            .store(prefix, std::sync::atomic::Ordering::Relaxed);
        Ok(step)
    }
}

#[cfg(test)]
fn record_export_runs(
    scan: &rusqlite::Statement<'_>,
    parents: Option<&rusqlite::Statement<'_>>,
    update: &rusqlite::Statement<'_>,
) {
    use rusqlite::StatementStatus::{RePrepare, Run};
    EXPORT_RUNS.set(
        [Some(scan), parents, Some(update)]
            .map(|stmt| stmt.map(|s| (s.get_status(Run), s.get_status(RePrepare)))),
    );
}

#[cfg(test)]
thread_local! {
    static EXPORT_RUNS: std::cell::Cell<[Option<(i32, i32)>; 3]> = const { std::cell::Cell::new([None; 3]) };
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::eventlog::repository::tests::{database, event};
    use crate::eventlog::sync::network::NetworkSyncStore;
    use crate::identity::device::DeviceIdentity;

    #[test]
    fn upload_body_revalidates_its_exact_scope_under_the_header_cursor() {
        let directory = tempfile::tempdir().unwrap();
        let db = database(&directory);
        let repo = EventRepository::new(db.clone(), EventDomainId([1; 16])).unwrap();
        let signer = DeviceIdentity::generate();
        let root = event(&signer, 1, vec![], 1, EventKind::Message);
        repo.append(&root).unwrap();
        let other = Event::new(
            &signer,
            ConversationId::new([2; 32]),
            1,
            vec![],
            1,
            1,
            EventKind::Message,
            vec![7],
        );
        repo.append(&other).unwrap();
        let view = repo.open_view(&root.conversation_id).unwrap();
        repo.validate_view(&view).unwrap();
        let load = |id| db.read(|c| repo.get_checked_on(c, &id, Some(&view), |_| Ok(())));
        assert_eq!(load(root.id).unwrap().unwrap().id, root.id);
        let before = repo.body_read_counts();
        assert!(matches!(load(other.id), Err(LogError::CorruptFile(_))));

        // Even an uncommitted change invalidates the warm view. Rollback
        // makes the original body readable again under the same lease.
        let result = db.transaction(|c| {
            c.execute(
                "UPDATE event_conversations SET destructive_epoch=destructive_epoch+1",
                [],
            )?;
            repo.get_checked_on(c, &root.id, Some(&view), |_| Ok(()))
        });
        assert!(matches!(result, Err(LogError::StaleCursor)));
        assert_eq!(repo.body_read_counts(), before);
        assert_eq!(load(root.id).unwrap().unwrap().id, root.id);
        repo.begin_retirement(&root.conversation_id).unwrap();
        let before = repo.body_read_counts();
        assert!(matches!(load(root.id), Err(LogError::StaleCursor)));
        assert_eq!(repo.body_read_counts(), before);
    }

    #[test]
    fn upload_pages_share_committed_facts_but_recheck_selection_and_capabilities() {
        use std::sync::atomic::Ordering;

        let directory = tempfile::tempdir().unwrap();
        let db = database(&directory);
        let repo = EventRepository::new(db.clone(), EventDomainId([1; 16])).unwrap();
        repo.initialize_selections().unwrap();
        let author = DeviceIdentity::generate();
        let root = event(&author, 1, vec![], 1, EventKind::Message);
        repo.append(&root).unwrap();
        let view = repo.open_view(&root.conversation_id).unwrap();
        let mut selection = repo.begin_selection(&view, 4, 128).unwrap().unwrap();
        db.selection_work_transaction(|c| {
            let key = selection.id.as_slice();
            c.execute(
                "INSERT INTO participant_work.participant_sync_rows(view,id,rank,candidate,selected,own,outgoing)
                 VALUES(?1,?2,0,1,1,1,1)",
                params![key, root.id.as_bytes().as_slice()],
            )?;
            c.execute(
                "INSERT INTO participant_work.participant_sync_export_work VALUES(?1,0,NULL,1,1)",
                [key],
            )?;
            Ok(())
        }).unwrap();
        selection.park();
        assert!(matches!(
            repo.selected_upload_contains(&selection, &view, root.id, 1),
            Err(LogError::StaleCursor)
        ));
        selection.activate().unwrap();
        let ids = || {
            repo.selected_upload_id_rank_page(
                &selection,
                &view,
                -1,
                UploadRankSource::History { upper: 1 },
                IdPageBudget {
                    ids: 1,
                    examined: 1,
                },
                |_| {},
            )
        };
        let contains = || repo.selected_upload_contains(&selection, &view, root.id, 1);
        let body = || repo.selected_upload_event(&selection, &view, root.id, 1, 4096);
        let page = || {
            repo.selected_upload_rank_page(
                &selection,
                &view,
                -1,
                &[],
                1,
                ExportPageBudget {
                    examined: 1,
                    events: 1,
                    encoded_bytes: 4096,
                    allocated_bytes: 16384,
                },
            )
        };
        repo.validate_view(&view).unwrap();
        repo.scope_queries.store(0, Ordering::Relaxed);
        let checks = || {
            db.read(|c| {
                Ok(c.prepare_cached(LIVE_SELECTION_SQL)?
                    .get_status(rusqlite::StatementStatus::Run))
            })
            .unwrap()
        };
        let membership_runs = || {
            db.read(|c| {
                Ok(c.prepare_cached(UPLOAD_MEMBERSHIP_SQL)?
                    .get_status(rusqlite::StatementStatus::Run))
            })
            .unwrap()
        };
        let before = checks();
        let before_membership = membership_runs();
        assert!(contains().unwrap());
        assert!(body().unwrap().is_some());
        assert!(
            !repo
                .selected_upload_contains(&selection, &view, root.id, 0)
                .unwrap()
        );
        assert_eq!(
            checks() - before,
            0,
            "exact upload queries must inline the live selection check"
        );
        assert_eq!(membership_runs() - before_membership, 3);
        let header_runs = || crate::eventlog::repository::tests::body_header_runs(&repo);
        let before_headers = header_runs();
        for _ in 0..8 {
            assert_eq!(ids().unwrap().0, vec![root.id]);
            assert!(contains().unwrap());
            assert_eq!(body().unwrap().unwrap().id, root.id);
            assert_eq!(page().unwrap().0[0].id, root.id);
        }
        assert_eq!(
            header_runs() - before_headers,
            16,
            "one header per point or ranked body"
        );
        // Scratch can change independently of the committed MAIN source.
        db.selection_work_transaction(|c| {
            c.execute(
                "UPDATE participant_work.participant_sync_rows SET outgoing=0 WHERE view=?1",
                [selection.id.as_slice()],
            )?;
            Ok(())
        })
        .unwrap();
        assert!(ids().unwrap().0.is_empty());
        assert!(!contains().unwrap());
        assert!(body().unwrap().is_none());
        assert!(page().unwrap().0.is_empty());
        assert_eq!(repo.scope_queries.load(Ordering::Relaxed), 0);

        // Scratch retirement alone must produce stale, not false.
        for retired in [true, false] {
            db.selection_work_transaction(|c| {
                c.execute(
                    "UPDATE participant_work.participant_sync_views SET retired=?1 WHERE id=?2",
                    params![retired, selection.id.as_slice()],
                )?;
                Ok(())
            })
            .unwrap();
            if retired {
                assert!(matches!(contains(), Err(LogError::StaleCursor)));
                assert!(matches!(body(), Err(LogError::StaleCursor)));
            }
        }
        assert!(!contains().unwrap());
        repo.append(&event(
            &author,
            2,
            vec![root.id],
            2,
            EventKind::ChannelMetadata,
        ))
        .unwrap();
        assert!(matches!(ids(), Err(LogError::StaleCursor)));
        assert!(matches!(contains(), Err(LogError::StaleCursor)));
        assert!(matches!(body(), Err(LogError::StaleCursor)));
        assert!(matches!(page(), Err(LogError::StaleCursor)));
    }

    #[test]
    fn export_reuses_statements_and_resumes_at_each_parent() {
        let directory = tempfile::tempdir().unwrap();
        let db = database(&directory);
        let repo = EventRepository::new(db.clone(), EventDomainId([1; 16])).unwrap();
        repo.initialize_selections().unwrap();
        let author = DeviceIdentity::generate();
        let mut events: Vec<_> = (1..=15)
            .map(|n| event(&author, n, vec![], n, EventKind::Message))
            .collect();
        let mut parents = [events[0].id, events[1].id];
        parents.sort();
        events.push(event(&author, 16, parents.to_vec(), 16, EventKind::Message));
        for e in &events {
            repo.append(e).unwrap();
        }
        db.transaction(|c| {
            c.execute_batch("ANALYZE retained_event_parents")?;
            Ok(())
        })
        .unwrap();
        let view = repo.open_view(&events[0].conversation_id).unwrap();
        let selection = repo.begin_selection(&view, 4, 128).unwrap().unwrap();
        let rows: Vec<_> = events
            .iter()
            .enumerate()
            .map(|(rank, e)| SelectionRow {
                header: repo.header(&e.id).unwrap().unwrap(),
                rank: rank as i64,
                candidate: true,
                selected: e.id != parents[0],
                own: true,
                receipt: false,
            })
            .collect();
        repo.save_selection_batch(&selection, &view, &rows, b"export")
            .unwrap();
        let budget = PreparationBudget::default();
        let reset = || {
            assert!(
                repo.reset_selected_export_step(&selection, &view, budget)
                    .unwrap()
                    .ready
            )
        };
        let run = |b| repo.selected_export_step(&selection, &view, true, true, b);
        let outgoing = |i: usize| {
            repo.selected_upload_contains(&selection, &view, events[i].id, 16)
                .unwrap()
        };
        reset();
        let first = run(PreparationBudget { rows: 14, ..budget }).unwrap();
        assert_eq!((first.rows, first.edges), (14, 0));
        // Each actual VM ran once per rank without a single recompile.
        assert_eq!(EXPORT_RUNS.get(), [Some((14, 0)); 3]);
        assert!(outgoing(13));
        assert!(!outgoing(14));

        // The first parent already excludes the child. Still decode the second
        // parent and roll back the preceding rank if its flags are malformed.
        let corrupt = |bad: bool| {
            db.selection_work_transaction(|c| {
                let changed = c.execute(
                    "UPDATE participant_work.participant_sync_rows
                     SET outgoing=CASE WHEN ?3 THEN 'invalid' ELSE 1 END
                     WHERE view=?1 AND id=?2",
                    params![
                        selection.id.as_slice(),
                        parents[1].as_bytes().as_slice(),
                        bad
                    ],
                )?;
                assert_eq!(changed, 1);
                Ok(())
            })
            .unwrap()
        };
        corrupt(true);
        let before = selection.outgoing_prefix();
        assert!(matches!(run(budget), Err(LogError::Database(_))));
        assert_eq!(selection.outgoing_prefix(), before);
        assert!(!outgoing(14));
        corrupt(false);
        let one = PreparationBudget { edges: 1, ..budget };
        let page = run(one).unwrap();
        assert_eq!((page.rows, page.edges, page.bytes), (1, 1, 128));
        let page = run(one).unwrap();
        assert_eq!((page.rows, page.edges, page.bytes), (0, 1, 64));
        let end = run(one).unwrap();
        assert!(end.ready);
        assert_eq!((end.rows, end.edges), (1, 0));
        assert!(outgoing(14));
        assert!(!outgoing(15));
        // The signed parent with the smaller ID is unselected. No later
        // outgoing row can close the resulting gap.
        assert_eq!(
            selection.outgoing_prefix(),
            u64::from(events[0].id != parents[0])
        );

        reset();
        assert_eq!(selection.outgoing_prefix(), 0);
        assert!(
            repo.selected_export_step(&selection, &view, false, false, budget)
                .unwrap()
                .ready
        );
        assert_eq!(EXPORT_RUNS.get(), [Some((1, 0)), None, Some((1, 0))]);
        assert!(outgoing(15));
        assert_eq!(selection.outgoing_prefix(), 16);
        reset();
        assert_eq!(selection.outgoing_prefix(), 0);
    }

    #[test]
    fn independent_export_bounds_sparse_ranks_and_publishes_only_validated_flags() {
        let directory = tempfile::tempdir().unwrap();
        let db = database(&directory);
        let repo = EventRepository::new(db.clone(), EventDomainId([1; 16])).unwrap();
        repo.initialize_selections().unwrap();
        let signer = DeviceIdentity::generate();
        let root = event(&signer, 1, vec![], 1, EventKind::Message);
        repo.append(&root).unwrap();
        let view = repo.open_view(&root.conversation_id).unwrap();
        let selection = repo.begin_selection(&view, 4, 128).unwrap().unwrap();
        let other = repo.begin_selection(&view, 4, 128).unwrap().unwrap();
        let key = selection.id.as_slice();
        let budget = PreparationBudget::default();
        db.selection_work_transaction(|c| {
            for id in [key, other.id.as_slice()] {
                for rank in [0_i64, 1, 4, 5, 9, 11, 12, 17, 25, 31] {
                    c.execute(
                        "INSERT INTO participant_work.participant_sync_rows
                         (view,id,rank,candidate,selected,own,sibling,outgoing)
                         VALUES (?1,?2,?3,?4,0,0,?5,?5)",
                        params![id, [rank as u8; 32], rank, rank != 4, rank == 4],
                    )?;
                }
            }
            Ok(())
        })
        .unwrap();
        let flags = |id: &[u8]| {
            db.read(|c| {
                let mut stmt = c.prepare(
                    "SELECT rank,sibling,outgoing FROM participant_work.participant_sync_rows
                     WHERE view=?1 AND (sibling<>0 OR outgoing<>0) ORDER BY rank",
                )?;
                Ok(stmt
                    .query_map([id], |r| {
                        assert!(r.get::<_, bool>(1)? && r.get::<_, bool>(2)?);
                        r.get::<_, i64>(0)
                    })?
                    .collect::<rusqlite::Result<Vec<_>>>()?)
            })
            .unwrap()
        };
        let run = |budget| repo.selected_export_step(&selection, &view, false, false, budget);
        let reset = || {
            assert!(
                repo.reset_selected_export_step(&selection, &view, budget)
                    .unwrap()
                    .ready
            );
        };
        reset();
        let first = run(PreparationBudget {
            bytes: 191,
            ..budget
        })
        .unwrap();
        assert_eq!(
            (first.rows, first.bytes, first.edges, first.ready),
            (2, 128, 0, false)
        );
        assert_eq!(selection.outgoing_prefix(), 2);
        assert_eq!(flags(key), [0, 1, 4]);
        let set_bad = |bad: bool| {
            db.selection_work_transaction(|c| {
                c.execute(
                    "UPDATE participant_work.participant_sync_rows
                     SET own=CASE WHEN ?2 THEN 'malformed' ELSE 0 END
                     WHERE view=?1 AND rank=5",
                    params![key, bad],
                )?;
                Ok(())
            })
            .unwrap()
        };
        set_bad(true);
        assert!(matches!(run(budget), Err(LogError::Database(_))));
        assert_eq!(flags(key), [0, 1, 4]);
        assert_eq!(selection.outgoing_prefix(), 2);
        set_bad(false);
        let next = run(PreparationBudget { rows: 2, ..budget }).unwrap();
        assert_eq!((next.rows, next.ready), (2, false));
        assert_eq!(flags(key), [0, 1, 5]);
        let last = run(budget).unwrap();
        assert_eq!((last.rows, last.ready), (6, true));
        assert_eq!(selection.outgoing_prefix(), 2);
        assert_eq!(flags(key), [0, 1, 5, 9, 11, 12, 17, 25, 31]);
        assert_eq!(flags(other.id.as_slice()), [4]);
        reset();
        // A page ends at the last visited rank, even across holes. Rebuild
        // the first eight rows and leave the unvisited tail untouched.
        db.selection_work_transaction(|c| {
            c.execute(
                "UPDATE participant_work.participant_sync_rows SET sibling=0,outgoing=0 WHERE view=?1",
                [key],
            )?;
            Ok(())
        })
        .unwrap();
        let bounded = run(PreparationBudget {
            bytes: 8 * 64 + 63,
            ..budget
        })
        .unwrap();
        assert_eq!(
            (bounded.rows, bounded.ready, bounded.bytes),
            (8, false, 512)
        );
        assert_eq!(flags(key), [0, 1, 5, 9, 11, 12, 17]);
        assert_eq!(selection.outgoing_prefix(), 2);
        assert!(run(budget).unwrap().ready);
        assert_eq!(flags(key), [0, 1, 5, 9, 11, 12, 17, 25, 31]);
        reset();
        let changes = || db.read(|c| Ok(c.total_changes())).unwrap();
        let before = changes();
        let exact = run(PreparationBudget { rows: 10, ..budget }).unwrap();
        assert_eq!((exact.rows, exact.ready), (10, false));
        assert!(run(budget).unwrap().ready);
        assert_eq!(changes() - before, 1, "only the export cursor changed");
    }
}
