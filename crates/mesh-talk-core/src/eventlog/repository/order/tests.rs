use super::super::tests::{database, event};
use super::*;
use crate::identity::device::DeviceIdentity;
fn stable_history_inputs() -> combined::HistoryInputStamp<'static> {
    combined::HistoryInputStamp {
        visibility: b"stable",
        file_offers: 0,
        file_identities: 0,
    }
}
fn tiny() -> OrderWorkBudget {
    OrderWorkBudget {
        vertices: 1,
        edges: 1,
        bytes: 256,
    }
}
fn finish(repo: &EventRepository, conv: &ConversationId, kind: CausalOrder) {
    for _ in 0..20000 {
        let step = repo.order_step(conv, kind, tiny()).unwrap();
        assert!(step.seeded + step.ranked + step.cleaned <= 1);
        assert!(step.edges <= 1);
        assert!(step.charged_bytes <= 256);
        if step.readiness == OrderReadiness::Ready {
            return;
        }
    }
    panic!("bounded order did not complete");
}
fn ids(repo: &EventRepository, conv: &ConversationId, kind: CausalOrder) -> Vec<EventId> {
    let mut cursor = None;
    let mut ids = Vec::new();
    loop {
        let OrderReadState::Ready(page) = repo
            .causal_headers_page(
                conv,
                kind,
                cursor.as_ref(),
                pages::PageBudget {
                    rows: 2,
                    bytes: 4096,
                },
            )
            .unwrap()
        else {
            panic!("order pending")
        };
        ids.extend(page.items.into_iter().map(|h| h.id));
        cursor = page.next;
        if cursor.is_none() {
            return ids;
        }
    }
}
#[test]
fn elapsed_order_slice_commits_progress_and_resumes_without_partial_publication() {
    let dir = tempfile::tempdir().unwrap();
    let repo = EventRepository::new(database(&dir), EventDomainId([1; 16])).unwrap();
    let identity = DeviceIdentity::generate();
    let a = event(&identity, 1, vec![], 100, EventKind::Message);
    let b = event(&identity, 2, vec![a.id], 1, EventKind::Message);
    let conv = a.conversation_id;
    for e in [&a, &b] {
        repo.append(e).unwrap();
    }
    let kind = CausalOrder::Logical;
    let step = repo
        .database
        .transaction(|c| repo.order_step_on(c, &conv, kind, OrderWorkBudget::default(), || true))
        .unwrap();
    assert_eq!(step.seeded, 1);
    assert_eq!(step.readiness, OrderReadiness::Pending);
    assert!(repo.order_generation(&conv, kind).unwrap().is_none());
    finish(&repo, &conv, kind);
    assert_eq!(ids(&repo, &conv, kind), vec![a.id, b.id]);
}

#[test]
fn exact_causal_generations_match_kahn_with_inverted_clocks_and_safe_tail() {
    let dir = tempfile::tempdir().unwrap();
    let repo = EventRepository::new(database(&dir), EventDomainId([1; 16])).unwrap();
    let identity = DeviceIdentity::generate();
    let a = event(&identity, 1, vec![], 100, EventKind::Message);
    let b = event(&identity, 2, vec![a.id], 1, EventKind::Message);
    let profile = event(&identity, 3, vec![], 200, EventKind::Profile);
    let mut all = vec![a, b, profile];
    let conv = all[0].conversation_id;
    for e in &all {
        repo.append(e).unwrap();
    }
    assert!(matches!(
        repo.causal_headers_page(
            &conv,
            CausalOrder::Logical,
            None,
            pages::PageBudget::default()
        )
        .unwrap(),
        OrderReadState::Pending
    ));
    finish(&repo, &conv, CausalOrder::Logical);
    assert_eq!(
        ids(&repo, &conv, CausalOrder::Logical),
        crate::eventlog::order::ordered_ids(&all.iter().collect::<Vec<_>>(), &[], true)
    );
    // Previous final rank is Profile 200. Then inverted child leaves last below max.
    let child = event(&identity, 4, vec![all[2].id], 0, EventKind::Message);
    repo.append(&child).unwrap();
    all.push(child);
    finish(&repo, &conv, CausalOrder::Logical);
    let cursor = match repo
        .causal_headers_page(
            &conv,
            CausalOrder::Logical,
            None,
            pages::PageBudget {
                rows: 1,
                bytes: 4096,
            },
        )
        .unwrap()
    {
        OrderReadState::Ready(p) => p.next.unwrap(),
        _ => panic!(),
    };
    let late = event(&identity, 5, vec![], 50, EventKind::Message);
    repo.append(&late).unwrap();
    all.push(late);
    assert!(matches!(
        repo.causal_headers_page(
            &conv,
            CausalOrder::Logical,
            Some(&cursor),
            pages::PageBudget::default()
        ),
        Err(LogError::StaleCursor)
    ));
    assert!(matches!(
        repo.causal_headers_page(
            &conv,
            CausalOrder::Logical,
            None,
            pages::PageBudget::default()
        )
        .unwrap(),
        OrderReadState::Pending
    ));
    finish(&repo, &conv, CausalOrder::Logical);
    assert_eq!(
        ids(&repo, &conv, CausalOrder::Logical),
        crate::eventlog::order::ordered_ids(&all.iter().collect::<Vec<_>>(), &[], true)
    );
    // Above every prior vertex: direct rank append with zero order maintenance.
    let tail = event(&identity, 6, vec![all[3].id], 201, EventKind::Message);
    repo.append(&tail).unwrap();
    all.push(tail);
    assert_eq!(
        ids(&repo, &conv, CausalOrder::Logical),
        crate::eventlog::order::ordered_ids(&all.iter().collect::<Vec<_>>(), &[], true)
    );
    assert_eq!(
        repo.body_decodes.load(std::sync::atomic::Ordering::Relaxed),
        0
    );
}
#[test]
fn published_generation_observes_committed_source_and_retirement() {
    use crate::eventlog::sync::network::NetworkSyncStore;
    use rusqlite::StatementStatus::Run;
    use std::sync::atomic::Ordering;
    let dir = tempfile::tempdir().unwrap();
    let repo = EventRepository::new(database(&dir), EventDomainId([1; 16])).unwrap();
    repo.initialize_selections().unwrap();
    let signer = DeviceIdentity::generate();
    let first = event(&signer, 1, vec![], 1, EventKind::Message);
    let conv = first.conversation_id;
    repo.append(&first).unwrap();
    finish(&repo, &conv, CausalOrder::Logical);
    repo.scope_queries.store(0, Ordering::Relaxed);
    let first_order = repo
        .order_generation(&conv, CausalOrder::Logical)
        .unwrap()
        .unwrap();
    for _ in 0..15 {
        assert_eq!(
            repo.order_generation(&conv, CausalOrder::Logical).unwrap(),
            Some(first_order)
        );
    }
    assert_eq!(
        repo.scope_queries.load(Ordering::Relaxed),
        1,
        "unchanged order repeatedly queried scope"
    );
    let view = repo.open_view(&conv).unwrap();
    let validate = |generation| {
        repo.network_authority_revisions_with(
            network::AuthorityRead::View(&view, Some(generation)),
            |_, _, _| Ok(()),
        )
    };
    let read_metadata_runs = || {
        repo.database
            .read(|c| {
                let sql = format!(
                    "SELECT {} FROM event_conversations WHERE domain=?1 AND conversation=?2",
                    metadata::METADATA_COLUMNS
                );
                Ok(c.prepare_cached(&sql)?.reset_status(Run))
            })
            .unwrap()
    };
    let second = event(&signer, 2, vec![first.id], 2, EventKind::Message);
    repo.append(&second).unwrap();
    // An append makes both the view and order cold. The finite view keeps
    // its cutoff but order validation must see the new count and revision.
    repo.metadata(&conv).unwrap();
    assert!(read_metadata_runs() > 0);
    repo.scope_queries.store(0, Ordering::Relaxed);
    for _ in 0..16 {
        validate(first_order).unwrap();
    }
    assert_eq!(
        (
            repo.scope_queries.load(Ordering::Relaxed),
            read_metadata_runs()
        ),
        (1, 0),
        "a cold order must share the freshly validated view metadata"
    );
    let appended = repo
        .order_generation(&conv, CausalOrder::Logical)
        .unwrap()
        .unwrap();
    assert_eq!(appended.job, first_order.job);
    assert_eq!(appended.count, 2);
    assert!(matches!(
        validate(OrderGeneration {
            count: 3,
            ..appended
        }),
        Err(LogError::StaleCursor)
    ));
    // A warm view contributes no current metadata if the order cache is cold.
    *repo.published_order.lock().unwrap() = None;
    repo.scope_queries.store(0, Ordering::Relaxed);
    validate(first_order).unwrap();
    assert_eq!(
        (
            repo.scope_queries.load(Ordering::Relaxed),
            read_metadata_runs()
        ),
        (1, 1),
        "a missing order without fresh metadata needs the ordinary lookup"
    );
    // Directory and access checks share raw inputs, with one real metadata
    // query on a cold observation and none on the next fifteen checks.
    let selected = || repo.ordered_selection_source(conv);
    for _ in 0..16 {
        let (revision, current) = selected().unwrap();
        assert_eq!(revision, appended.source_revision);
        assert_eq!(current.unwrap().generation, appended);
    }
    assert_eq!(read_metadata_runs(), 1);

    // DDL invalidates MAIN without a row write. A missing index must be
    // reported even if the same order is still published.
    let schema = |sql: &str| {
        repo.database
            .transaction(|c| {
                c.execute_batch(sql)?;
                Ok(())
            })
            .unwrap()
    };
    schema("ALTER TABLE participant_kind_revisions RENAME TO missing_kinds");
    assert!(selected().is_err());
    schema("ALTER TABLE missing_kinds RENAME TO participant_kind_revisions");
    assert_eq!(selected().unwrap().1.unwrap().generation, appended);

    // An earlier independent event withdraws the published order. Even
    // after rebuilding it, the old job no longer authorizes this view.
    let late = event(&signer, 3, vec![], 0, EventKind::Message);
    repo.append(&late).unwrap();
    assert!(matches!(validate(appended), Err(LogError::StaleCursor)));
    assert!(selected().unwrap().1.is_none());
    finish(&repo, &conv, CausalOrder::Logical);
    assert!(matches!(validate(appended), Err(LogError::StaleCursor)));
    let rebuilt = repo
        .order_generation(&conv, CausalOrder::Logical)
        .unwrap()
        .unwrap();
    assert_ne!(rebuilt.job, appended.job);
    assert_eq!(selected().unwrap().1.unwrap().generation, rebuilt);
    validate(rebuilt).unwrap();
    repo.begin_retirement(&conv).unwrap();
    assert!(matches!(selected(), Err(LogError::ConversationRetiring)));
    assert!(matches!(validate(rebuilt), Err(LogError::StaleCursor)));
    assert!(matches!(
        repo.order_generation(&conv, CausalOrder::Logical),
        Err(LogError::ConversationRetiring)
    ));
}

#[test]
fn group_selection_reuses_one_publication_page_without_hiding_source_changes() {
    use rusqlite::StatementStatus::Run;
    let dir = tempfile::tempdir().unwrap();
    let repo = EventRepository::new(database(&dir), EventDomainId([1; 16])).unwrap();
    repo.initialize_selections().unwrap();
    let signer = DeviceIdentity::generate();
    let groups: Vec<_> = (1..=17).map(|n| ConversationId::new([n; 32])).collect();
    for &group in &groups {
        let control = Event::new(
            &signer,
            group,
            1,
            vec![],
            1,
            1,
            EventKind::ChannelLeave,
            vec![],
        );
        repo.append(&control).unwrap();
        finish(&repo, &group, CausalOrder::Logical);
    }
    let runs = || {
        repo.database
            .read(|c| {
                let sql = format!(
                    "SELECT {} FROM event_conversations WHERE domain=?1 AND conversation=?2",
                    metadata::METADATA_COLUMNS
                );
                Ok(c.prepare_cached(&sql)?.reset_status(Run))
            })
            .unwrap()
    };
    let selected = |group| {
        let (revision, selection) = repo.ordered_selection_source(group).unwrap();
        let selection = selection.expect("complete logical order");
        assert_eq!(selection.generation.source_revision, revision);
        selection.generation
    };
    let before = repo.body_read_counts();
    // Local maintenance walks the same sorted slice first for group control,
    // then for directory publication. A one-entry cache misses every group.
    let page = &groups[..16];
    runs();
    let expected: Vec<_> = page.iter().copied().map(selected).collect();
    let cold = runs();
    for (&group, generation) in page.iter().zip(&expected) {
        assert_eq!(selected(group), *generation);
    }
    let warm = runs();
    selected(groups[16]);
    for (&group, generation) in page[1..].iter().zip(&expected[1..]) {
        assert_eq!(selected(group), *generation);
    }
    let displaced = runs();
    assert_eq!(selected(groups[0]), expected[0]);
    let evicted = runs();
    assert_eq!(repo.body_read_counts(), before);
    assert_eq!((cold, warm, displaced, evicted), (16, 0, 1, 1));
    {
        let slot = repo.selection_page.lock().unwrap();
        let page = slot.as_ref().unwrap();
        assert_eq!(page.entries.len(), 16);
        let bytes = std::mem::size_of_val(page)
            + page.entries.capacity() * std::mem::size_of::<(ConversationId, OrderedSelection)>();
        assert!(bytes <= 8192, "selection page uses {bytes} bytes");
    }

    // A derived table may have a separate owner. Read the source on the
    // repository connection and the row on its own connection, in that order.
    let other_dir = tempfile::tempdir().unwrap();
    let other = database(&other_dir);
    other
        .transaction(|c| {
            c.execute_batch(
                "CREATE TABLE local_receipt(value INTEGER); INSERT INTO local_receipt VALUES(7)",
            )?;
            Ok(())
        })
        .unwrap();
    let value: i64 = repo
        .read_with_ordered_selection(&other, groups[0], |c, revision, selection| {
            assert_eq!(revision, expected[0].source_revision);
            assert_eq!(selection.unwrap().generation, expected[0]);
            Ok(c.query_row("SELECT value FROM local_receipt", [], |row| row.get(0))?)
        })
        .unwrap();
    assert_eq!(value, 7);

    // A source write invalidates all old observations. Relearning one group
    // must not accidentally advance the other fifteen to the new source.
    repo.begin_retirement(&groups[7]).unwrap();
    assert_eq!(selected(groups[1]), expected[1]);
    assert!(matches!(
        repo.ordered_selection_source(groups[7]),
        Err(LogError::ConversationRetiring)
    ));
    assert_eq!(selected(groups[2]), expected[2]);
}

#[test]
fn rank_header_and_first_parent_page_share_one_guard_with_live_selection() {
    use crate::eventlog::sync::network::NetworkSyncStore;
    use crate::storage::database::observations::READ_GUARDS;
    let dir = tempfile::tempdir().unwrap();
    let repo = EventRepository::new(database(&dir), EventDomainId([1; 16])).unwrap();
    repo.initialize_selections().unwrap();
    let author = DeviceIdentity::generate();
    let root = event(&author, 1, vec![], 1, EventKind::Message);
    let child = event(&author, 2, vec![root.id], 2, EventKind::Message);
    repo.append(&root).unwrap();
    repo.append(&child).unwrap();
    let conv = root.conversation_id;
    repo.ensure_order(&conv, CausalOrder::Logical).unwrap();
    finish(&repo, &conv, CausalOrder::Logical);
    let job = repo
        .order_generation(&conv, CausalOrder::Logical)
        .unwrap()
        .unwrap()
        .job;
    let view = repo.open_view(&conv).unwrap();
    let selection = repo.begin_selection(&view, 4, 128).unwrap().unwrap();
    let before = READ_GUARDS.get();
    let header = repo
        .selection_rank_header(&view, job, 1, true)
        .unwrap()
        .unwrap();
    let old = repo
        .selection_parents_step(&selection, &view, header.id, None, (false, &[]), 1)
        .unwrap();
    assert_eq!(READ_GUARDS.get() - before, 2);
    assert!(!old.closed);
    let before = READ_GUARDS.get();
    let (header, parents) = repo
        .selection_rank_and_parents(&view, job, (1, true, 1), &selection, (&[], 1), |_, _| {
            Ok(false)
        })
        .unwrap()
        .pop()
        .unwrap();
    assert_eq!(READ_GUARDS.get() - before, 1);
    assert_eq!(header.id, child.id);
    let page = parents.unwrap();
    assert_eq!(
        (page.closed, page.examined, page.after),
        (old.closed, old.examined, old.after)
    );
    let accepted = super::super::selection::SelectionRow {
        header: repo
            .selection_rank_header(&view, job, 0, true)
            .unwrap()
            .unwrap(),
        rank: 0,
        candidate: true,
        selected: true,
        own: true,
        receipt: false,
    };
    let (_, page) = repo
        .selection_rank_and_parents(
            &view,
            job,
            (1, true, 1),
            &selection,
            (&[accepted], 1),
            |_, _| Ok(false),
        )
        .unwrap()
        .pop()
        .unwrap();
    assert!(page.unwrap().closed);
    let (_, page) = repo
        .selection_rank_and_parents(&view, job, (1, true, 1), &selection, (&[], 1), |_, _| {
            Ok(true)
        })
        .unwrap()
        .pop()
        .unwrap();
    assert!(page.is_none());
    let prefix = repo
        .selection_rank_and_parents(&view, job, (0, true, 2), &selection, (&[], 2), |h, _| {
            Ok(h.id == child.id)
        })
        .unwrap();
    assert_eq!(prefix.len(), 1);
    assert_eq!(prefix[0].0.id, root.id);
    assert!(prefix[0].1.as_ref().unwrap().closed);
    repo.begin_retirement(&conv).unwrap();
    assert!(matches!(
        repo.selection_rank_and_parents(&view, job, (0, true, 2), &selection, (&[], 2), |_, _| Ok(
            false
        )),
        Err(LogError::StaleCursor | LogError::ConversationRetiring)
    ));
    assert!(matches!(
        repo.selection_rank_and_parents(&view, job, (1, true, 1), &selection, (&[], 1), |_, _| Ok(
            false
        )),
        Err(LogError::StaleCursor | LogError::ConversationRetiring)
    ));
}

#[test]
fn rank_header_run_charges_one_guard_and_stops_before_control_work() {
    use crate::eventlog::sync::network::NetworkSyncStore;
    use std::sync::atomic::Ordering;
    let dir = tempfile::tempdir().unwrap();
    let repo = EventRepository::new(database(&dir), EventDomainId([1; 16])).unwrap();
    let author = DeviceIdentity::generate();
    let mut ids = Vec::new();
    for seq in 1..=35 {
        let kind = if seq == 34 {
            EventKind::ChannelLeave
        } else {
            EventKind::Message
        };
        let item = event(
            &author,
            seq,
            ids.last().copied().into_iter().collect(),
            seq,
            kind,
        );
        repo.append(&item).unwrap();
        ids.push(item.id);
    }
    let conv = ConversationId::new([1; 32]);
    repo.ensure_order(&conv, CausalOrder::Logical).unwrap();
    finish(&repo, &conv, CausalOrder::Logical);
    let job = repo
        .order_generation(&conv, CausalOrder::Logical)
        .unwrap()
        .unwrap()
        .job;
    let view = repo.open_view(&conv).unwrap();
    let run = |start, limit| {
        repo.selection_rank_run(&view, job, start, limit, true, |header, _| {
            Ok(header.kind == EventKind::Message)
        })
    };
    let reads = || repo.rank_header_reads.swap(0, Ordering::Relaxed);
    reads();
    // A later page may be warm when a peer resumes at an earlier rank.
    assert_eq!(run(1, 31).unwrap(), (31, None));
    assert_eq!(reads(), 1);
    let warm = repo.network_header_fetches.load(Ordering::Relaxed);
    assert_eq!(run(0, 32).unwrap(), (32, None));
    assert_eq!(reads(), 1);
    let fetched = repo.network_header_fetches.load(Ordering::Relaxed);
    assert_eq!(
        fetched - warm,
        1,
        "reloaded a warm suffix after a cold rank"
    );
    for rank in 0..32 {
        assert_eq!(
            repo.selection_rank_header(&view, job, rank, true)
                .unwrap()
                .unwrap()
                .id,
            ids[rank as usize]
        );
    }
    assert_eq!(reads(), 32);
    assert_eq!(repo.network_header_fetches.load(Ordering::Relaxed), fetched);
    // Begin warm, then cross into a cold range. Do not read past a control.
    let (skipped, control) = run(31, 4).unwrap();
    assert_eq!(skipped, 2);
    assert_eq!(control.unwrap().id, ids[33]);
    assert_eq!(
        repo.network_header_fetches.load(Ordering::Relaxed) - fetched,
        2
    );
    assert_eq!(reads(), 1);
    assert_eq!(run(34, 1).unwrap(), (1, None));
    assert!(run(0, 0).is_err());
    assert!(run(0, 33).is_err());
    assert!(run(i64::MAX, 2).is_err());
    assert!(run(-1, 1).is_err());
    repo.database
        .transaction(|c| {
            assert_eq!(
                c.execute(
                    "DELETE FROM event_order_rows WHERE job=?1 AND rank=4",
                    [job.as_slice()]
                )?,
                1
            );
            Ok(())
        })
        .unwrap();
    // The missing row is the last cold rank before a known suffix.
    assert_eq!(run(5, 3).unwrap(), (3, None));
    assert!(matches!(run(0, 8), Err(LogError::StaleCursor)));
    repo.begin_retirement(&conv).unwrap();
    assert!(run(0, 32).is_err());
}

#[test]
fn rank_header_reuse_rechecks_finite_cutoff_and_current_order() {
    use crate::eventlog::sync::network::NetworkSyncStore;
    use std::sync::atomic::Ordering;
    let dir = tempfile::tempdir().unwrap();
    let repo = EventRepository::new(database(&dir), EventDomainId([1; 16])).unwrap();
    let author = DeviceIdentity::generate();
    let first = event(&author, 1, vec![], 1, EventKind::Message);
    let conv = first.conversation_id;
    repo.append(&first).unwrap();
    let old_view = repo.open_view(&conv).unwrap();
    let second = event(&author, 2, vec![first.id], 2, EventKind::Message);
    repo.append(&second).unwrap();
    repo.ensure_order(&conv, CausalOrder::Logical).unwrap();
    finish(&repo, &conv, CausalOrder::Logical);
    let job = repo
        .order_generation(&conv, CausalOrder::Logical)
        .unwrap()
        .unwrap()
        .job;
    let current = repo.open_view(&conv).unwrap();
    repo.validate_view(&current).unwrap();
    // Plain view validation cannot attest to a particular logical order.
    assert!(matches!(
        repo.selection_rank_header(&current, [0; 16], 1, true),
        Err(LogError::StaleCursor)
    ));
    repo.scope_queries.store(0, Ordering::Relaxed);
    let before = repo.network_header_fetches.load(Ordering::Relaxed);
    for _ in 0..5 {
        let header = repo
            .selection_rank_header(&current, job, 1, true)
            .unwrap()
            .unwrap();
        assert_eq!(header.id, second.id);
    }
    repo.validate_view(&current).unwrap();
    assert_eq!(repo.scope_queries.load(Ordering::Relaxed), 1);
    assert_eq!(
        repo.network_header_fetches.load(Ordering::Relaxed) - before,
        1,
        "stable rank repeatedly loaded the retained event row"
    );
    assert!(matches!(
        repo.selection_rank_header(&old_view, job, 1, true),
        Err(LogError::StaleCursor)
    ));
    assert_eq!(
        repo.selection_rank_header(&old_view, job, 1, false)
            .unwrap()
            .unwrap()
            .id,
        second.id
    );
    assert!(matches!(
        repo.selection_rank_header(&current, [0; 16], 1, true),
        Err(LogError::StaleCursor)
    ));
    assert!(
        repo.selection_rank_header(&current, job, 2, true)
            .unwrap()
            .is_none()
    );
    // A safe append can share the job but cannot expand the earlier finite view.
    for _ in 0..2 {
        assert!(matches!(
            repo.selection_rank_run(&old_view, job, 0, 2, true, |_, _| Ok(true)),
            Err(LogError::StaleCursor)
        ));
    }
    let other = Event::new(
        &author,
        ConversationId::new([9; 32]),
        1,
        vec![],
        1,
        1,
        EventKind::Message,
        vec![0; 8],
    );
    repo.append(&other).unwrap();
    let before = repo.network_header_fetches.load(Ordering::Relaxed);
    assert_eq!(
        repo.selection_rank_header(&current, job, 1, true)
            .unwrap()
            .unwrap()
            .id,
        second.id
    );
    assert_eq!(
        repo.network_header_fetches.load(Ordering::Relaxed) - before,
        1,
        "a durable source change must force a new header read"
    );
    repo.database
        .transaction(|c| {
            c.execute(
                "DELETE FROM event_order_current WHERE job=?1",
                [job.as_slice()],
            )?;
            Ok(())
        })
        .unwrap();
    assert!(matches!(
        repo.selection_rank_header(&current, job, 1, true),
        Err(LogError::StaleCursor)
    ));
}

#[test]
fn safe_writers_do_not_restart_dirty_base_and_publish_current_order() {
    let dir = tempfile::tempdir().unwrap();
    let repo = EventRepository::new(database(&dir), EventDomainId([1; 16])).unwrap();
    let identity = DeviceIdentity::generate();
    let mut all = Vec::new();
    for n in 1..=128 {
        let e = event(&identity, n, vec![], n, EventKind::Message);
        repo.append(&e).unwrap();
        all.push(e);
    }
    let conv = all[0].conversation_id;
    repo.ensure_order(&conv, CausalOrder::Logical).unwrap();
    let mut published = false;
    for n in 129..=2000 {
        let e = event(&identity, n, vec![all[0].id], n, EventKind::Message);
        repo.append(&e).unwrap();
        all.push(e);
        // Small base work, enough tail throughput to catch the producer.
        let step = repo
            .order_step(
                &conv,
                CausalOrder::Logical,
                OrderWorkBudget {
                    vertices: 4,
                    edges: 2,
                    bytes: 1024,
                },
            )
            .unwrap();
        assert!(step.seeded + step.ranked + step.cleaned <= 4 && step.edges <= 2);
        if step.readiness == OrderReadiness::Ready {
            published = true;
            break;
        }
    }
    assert!(
        published,
        "safe writes must not starve generation publication"
    );
    assert_eq!(
        ids(&repo, &conv, CausalOrder::Logical),
        crate::eventlog::order::ordered_ids(&all.iter().collect::<Vec<_>>(), &[], true)
    );
    assert_eq!(
        repo.body_decodes.load(std::sync::atomic::Ordering::Relaxed),
        0
    );
}
#[test]
fn fanout_drain_is_bounded_resumable_across_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let identity = DeviceIdentity::generate();
    let repo = EventRepository::new(database(&dir), EventDomainId([1; 16])).unwrap();
    let root = event(&identity, 1, vec![], 100, EventKind::Message);
    let mut all = vec![root];
    for n in 2..=130 {
        all.push(event(&identity, n, vec![all[0].id], 1, EventKind::Message));
    }
    for e in &all {
        repo.append(e).unwrap();
    }
    let conv = all[0].conversation_id;
    let mut saw_edge = false;
    for _ in 0..1000 {
        let step = repo
            .order_step(&conv, CausalOrder::Logical, tiny())
            .unwrap();
        if step.edges == 1 {
            saw_edge = true;
            break;
        }
    }
    assert!(saw_edge);
    drop(repo);
    let repo = EventRepository::new(database(&dir), EventDomainId([1; 16])).unwrap();
    finish(&repo, &conv, CausalOrder::Logical);
    assert_eq!(
        ids(&repo, &conv, CausalOrder::Logical),
        crate::eventlog::order::ordered_ids(&all.iter().collect::<Vec<_>>(), &[], true)
    );
    assert_eq!(
        repo.body_decodes.load(std::sync::atomic::Ordering::Relaxed),
        0
    );
}
#[test]
fn logical_wall_generations_and_domains_are_independent() {
    let dir = tempfile::tempdir().unwrap();
    let db = database(&dir);
    let repo = EventRepository::new(db.clone(), EventDomainId([1; 16])).unwrap();
    let other = EventRepository::new(db, EventDomainId([2; 16])).unwrap();
    let identity = DeviceIdentity::generate();
    let conv = ConversationId::new([1; 32]);
    let a = Event::new(
        &identity,
        conv,
        1,
        vec![],
        1,
        100,
        EventKind::Message,
        vec![1],
    );
    let b = Event::new(
        &identity,
        conv,
        2,
        vec![],
        100,
        1,
        EventKind::Message,
        vec![2],
    );
    for e in [&a, &b] {
        repo.append(e).unwrap();
        other.append(e).unwrap();
    }
    finish(&repo, &conv, CausalOrder::Logical);
    finish(&repo, &conv, CausalOrder::WallClock);
    assert_eq!(ids(&repo, &conv, CausalOrder::Logical), vec![a.id, b.id]);
    assert_eq!(ids(&repo, &conv, CausalOrder::WallClock), vec![b.id, a.id]);
    assert!(matches!(
        other
            .causal_headers_page(
                &conv,
                CausalOrder::Logical,
                None,
                pages::PageBudget::default()
            )
            .unwrap(),
        OrderReadState::Pending
    ));
    let unknown = ConversationId::new([99; 32]);
    assert!(
        matches!(repo.causal_headers_page(&unknown,CausalOrder::Logical,None,pages::PageBudget::default()).unwrap(),OrderReadState::Ready(p) if p.items.is_empty())
    );
}
#[test]
fn causal_body_pages_preflight_bytes_and_bind_read_kind() {
    let dir = tempfile::tempdir().unwrap();
    let db = database(&dir);
    let repo = EventRepository::new(db, EventDomainId([1; 16])).unwrap();
    let identity = DeviceIdentity::generate();
    let a = event(&identity, 1, vec![], 1, EventKind::Message);
    let b = Event::new(
        &identity,
        a.conversation_id,
        2,
        vec![],
        2,
        2,
        EventKind::Message,
        vec![3; 65536],
    );
    repo.append(&a).unwrap();
    repo.append(&b).unwrap();
    finish(&repo, &a.conversation_id, CausalOrder::Logical);
    assert!(matches!(
        repo.causal_bodies_page(
            &a.conversation_id,
            CausalOrder::Logical,
            None,
            pages::PageBudget { rows: 1, bytes: 1 }
        ),
        Err(LogError::PageBudgetTooSmall { .. })
    ));
    assert_eq!(
        repo.body_decodes.load(std::sync::atomic::Ordering::Relaxed),
        0
    );
    let budget = pages::PageBudget {
        rows: 1,
        bytes: 4096,
    };
    let OrderReadState::Ready(page) = repo
        .causal_bodies_page(&a.conversation_id, CausalOrder::Logical, None, budget)
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(page.items, vec![a.clone()]);
    assert!(page.charged_bytes <= 4096);
    assert_eq!(
        repo.body_decodes.load(std::sync::atomic::Ordering::Relaxed),
        1
    );
    let cursor = page.next.unwrap();
    assert!(matches!(
        repo.causal_headers_page(
            &a.conversation_id,
            CausalOrder::Logical,
            Some(&cursor),
            budget
        ),
        Err(LogError::StaleCursor)
    ));
    assert!(matches!(
        repo.causal_bodies_page(
            &a.conversation_id,
            CausalOrder::Logical,
            Some(&cursor),
            budget
        ),
        Err(LogError::PageBudgetTooSmall { .. })
    ));
    assert_eq!(
        repo.body_decodes.load(std::sync::atomic::Ordering::Relaxed),
        1
    );
}
#[test]
fn edge_failure_rolls_back_decrement_and_persisted_cursor() {
    let dir = tempfile::tempdir().unwrap();
    let db = database(&dir);
    let repo = EventRepository::new(db.clone(), EventDomainId([1; 16])).unwrap();
    let identity = DeviceIdentity::generate();
    let a = event(&identity, 1, vec![], 100, EventKind::Message);
    let b = event(&identity, 2, vec![a.id], 1, EventKind::Message);
    repo.append(&a).unwrap();
    repo.append(&b).unwrap();
    // Seed both and pop root without enough bytes to drain the edge.
    repo.order_step(
        &a.conversation_id,
        CausalOrder::Logical,
        OrderWorkBudget {
            vertices: 3,
            edges: 1,
            bytes: 384,
        },
    )
    .unwrap();
    db.transaction(|c|{c.execute_batch("CREATE TRIGGER order_fail BEFORE UPDATE OF child_after ON event_order_jobs WHEN NEW.child_after>=0 BEGIN SELECT RAISE(ABORT,'injected order cursor failure'); END")?;Ok(())}).unwrap();
    assert!(
        repo.order_step(&a.conversation_id, CausalOrder::Logical, tiny())
            .is_err()
    );
    db.read(|c|{
        let (degree,cursor):(i64,i64)=c.query_row("SELECT w.remaining_degree,j.child_after FROM event_order_work w JOIN event_order_jobs j ON j.job=w.job WHERE w.id=?1",[b.id.as_bytes().as_slice()],|r|Ok((r.get(0)?,r.get(1)?)))?;
        assert_eq!((degree,cursor),(1,-1));Ok(())
    }).unwrap();
    db.transaction(|c| {
        c.execute_batch("DROP TRIGGER order_fail")?;
        Ok(())
    })
    .unwrap();
    finish(&repo, &a.conversation_id, CausalOrder::Logical);
    assert_eq!(
        ids(&repo, &a.conversation_id, CausalOrder::Logical),
        vec![a.id, b.id]
    );
}
#[test]
fn corrupt_remaining_degree_is_local_error_and_never_publishes_partial_order() {
    let dir = tempfile::tempdir().unwrap();
    let db = database(&dir);
    let repo = EventRepository::new(db.clone(), EventDomainId([1; 16])).unwrap();
    let e = event(
        &DeviceIdentity::generate(),
        1,
        vec![],
        1,
        EventKind::Message,
    );
    repo.append(&e).unwrap();
    repo.order_step(
        &e.conversation_id,
        CausalOrder::Logical,
        OrderWorkBudget {
            vertices: 1,
            edges: 1,
            bytes: 128,
        },
    )
    .unwrap();
    db.transaction(|c| {
        c.execute("UPDATE event_order_work SET remaining_degree=1", [])?;
        Ok(())
    })
    .unwrap();
    assert!(matches!(
        repo.order_step(&e.conversation_id, CausalOrder::Logical, tiny()),
        Err(LogError::CorruptFile(_))
    ));
    assert!(matches!(
        repo.causal_headers_page(
            &e.conversation_id,
            CausalOrder::Logical,
            None,
            pages::PageBudget::default()
        )
        .unwrap(),
        OrderReadState::Pending
    ));
}
#[test]
fn obsolete_cleanup_is_paced_and_repeated_unsafe_writes_do_not_spawn_jobs() {
    let dir = tempfile::tempdir().unwrap();
    let db = database(&dir);
    let repo = EventRepository::new(db.clone(), EventDomainId([1; 16])).unwrap();
    let identity = DeviceIdentity::generate();
    let mut all = Vec::new();
    for n in 1..=16 {
        let e = event(&identity, n, vec![], 1000 + n, EventKind::Message);
        repo.append(&e).unwrap();
        all.push(e);
    }
    let conv = all[0].conversation_id;
    repo.order_step(
        &conv,
        CausalOrder::Logical,
        OrderWorkBudget {
            vertices: 8,
            edges: 1,
            bytes: 1024,
        },
    )
    .unwrap();
    for n in 17..=32 {
        let e = event(&identity, n, vec![], 1000 - n, EventKind::Message);
        repo.append(&e).unwrap();
        all.push(e);
        repo.ensure_order(&conv, CausalOrder::Logical).unwrap();
    }
    db.read(|c| {
        assert_eq!(
            c.query_row("SELECT count(*) FROM event_order_jobs", [], |r| r
                .get::<_, i64>(0))?,
            1
        );
        Ok(())
    })
    .unwrap();
    let step = repo
        .order_step(&conv, CausalOrder::Logical, tiny())
        .unwrap();
    assert_eq!(step.cleaned, 1);
    finish(&repo, &conv, CausalOrder::Logical);
    assert_eq!(
        ids(&repo, &conv, CausalOrder::Logical),
        crate::eventlog::order::ordered_ids(&all.iter().collect::<Vec<_>>(), &[], true)
    );
}
#[test]
fn sparse_order_seeks_skip_unrelated_commits_before_and_after_analyze() {
    use rusqlite::StatementStatus::{RePrepare, Sort, VmStep};
    let dir = tempfile::tempdir().unwrap();
    let db = database(&dir);
    let domain = EventDomainId([1; 16]);
    let repo = EventRepository::new(db.clone(), domain).unwrap();
    let identity = DeviceIdentity::generate();
    let sparse = ConversationId::new([2; 32]);
    let make = |seq| {
        Event::new(
            &identity,
            sparse,
            seq,
            vec![],
            seq,
            seq,
            EventKind::Message,
            vec![],
        )
    };
    let first = make(1);
    let last = make(2);
    let (start, end) = db
        .transaction(|c| {
            repo.append_on(c, &first)?;
            for seq in 1..=128 {
                repo.append_on(c, &event(&identity, seq, vec![], seq, EventKind::Message))?;
            }
            repo.append_on(c, &last)?;
            Ok(c.query_row(
                "SELECT min(commit_ordinal),max(commit_ordinal) FROM retained_events
             WHERE domain=?1 AND conversation=?2",
                params![domain.0.as_slice(), sparse.as_bytes().as_slice()],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)),
            )?)
        })
        .unwrap();
    assert_eq!(end - start, 129);
    for analyzed in [false, true] {
        if analyzed {
            db.transaction(|c| {
                c.execute_batch("ANALYZE retained_events")?;
                Ok(())
            })
            .unwrap();
        }
        db.read(|c| {
            let logical = engine::seed_sql(CausalOrder::Logical);
            let wall = engine::seed_sql(CausalOrder::WallClock);
            for sql in [logical.as_str(), wall.as_str(), engine::TAIL_SQL] {
                let mut stmt = c.prepare(sql)?;
                let n = stmt.parameter_count();
                for (after, cutoff, expected) in [
                    (start, end, Some(last.id)),
                    (start, end - 1, None),
                    (end, end, None),
                    (-1, end, Some(first.id)),
                ] {
                    if n == 3 && cutoff != end {
                        continue;
                    }
                    let args = params![
                        domain.0.as_slice(),
                        sparse.as_bytes().as_slice(),
                        after,
                        cutoff
                    ];
                    let got = stmt
                        .query_row(&args[..n], |row| row.get::<_, [u8; 32]>(0))
                        .optional()?;
                    assert_eq!(got, expected.map(|id| *id.as_bytes()));
                    let steps = stmt.reset_status(VmStep);
                    assert!(steps < 64, "{sql}: {steps} steps, analyzed={analyzed}");
                    assert_eq!(stmt.get_status(Sort), 0);
                    assert_eq!(stmt.get_status(RePrepare), 0);
                }
            }
            Ok(())
        })
        .unwrap();
    }
}

#[test]
fn ready_selection_and_cutoff_edges_use_indexes_without_temp_sort() {
    let dir = tempfile::tempdir().unwrap();
    let db = database(&dir);
    let _repo = EventRepository::new(db.clone(), EventDomainId([1; 16])).unwrap();
    db.read(|c|{
        for sql in ["EXPLAIN QUERY PLAN SELECT id FROM event_order_work WHERE job=zeroblob(16) AND status=0 AND remaining_degree=0 ORDER BY priority,id LIMIT 1", "EXPLAIN QUERY PLAN SELECT child,child_commit FROM retained_event_parents WHERE domain=zeroblob(16) AND parent=zeroblob(32) AND child_commit>0 AND child_commit<=100 ORDER BY child_commit,child LIMIT 1"] {
            let mut stmt=c.prepare(sql)?;let mut rows=stmt.query([])?;let mut indexed=false;
            while let Some(row)=rows.next()? {let detail:String=row.get(3)?;assert!(!detail.contains("TEMP B-TREE"),"{detail}");indexed|=detail.contains("COVERING INDEX");}
            assert!(indexed);
        }Ok(())
    }).unwrap();
}

#[test]
fn ties_multiple_conversations_and_continued_safe_append_preserve_canonical_order() {
    let dir = tempfile::tempdir().unwrap();
    let db = database(&dir);
    let repo = EventRepository::new(db.clone(), EventDomainId([1; 16])).unwrap();
    let other = EventRepository::new(db, EventDomainId([2; 16])).unwrap();
    let identity = DeviceIdentity::generate();
    let mut all = Vec::new();
    for n in 1..=16 {
        let e = event(&identity, n, vec![], 7, EventKind::Message);
        repo.append(&e).unwrap();
        all.push(e);
    }
    let conv = all[0].conversation_id;
    let merge = event(
        &identity,
        17,
        all.iter().map(|e| e.id).collect(),
        0,
        EventKind::Message,
    );
    repo.append(&merge).unwrap();
    all.push(merge);
    finish(&repo, &conv, CausalOrder::Logical);
    let cursor = match repo
        .causal_headers_page(
            &conv,
            CausalOrder::Logical,
            None,
            pages::PageBudget {
                rows: 1,
                bytes: 4096,
            },
        )
        .unwrap()
    {
        OrderReadState::Ready(p) => p.next.unwrap(),
        _ => panic!(),
    };
    let separate = Event::new(
        &identity,
        ConversationId::new([2; 32]),
        1,
        vec![],
        0,
        0,
        EventKind::Message,
        vec![],
    );
    repo.append(&separate).unwrap();
    assert!(matches!(
        repo.causal_headers_page(
            &conv,
            CausalOrder::Logical,
            Some(&cursor),
            pages::PageBudget::default()
        )
        .unwrap(),
        OrderReadState::Ready(_)
    ));
    assert!(matches!(
        other.causal_headers_page(
            &conv,
            CausalOrder::Logical,
            Some(&cursor),
            pages::PageBudget::default()
        ),
        Err(LogError::StaleCursor)
    ));
    assert!(matches!(
        repo.causal_headers_page(
            &conv,
            CausalOrder::WallClock,
            Some(&cursor),
            pages::PageBudget::default()
        ),
        Err(LogError::StaleCursor)
    ));
    assert_eq!(
        ids(&repo, &conv, CausalOrder::Logical),
        crate::eventlog::order::ordered_ids(&all.iter().collect::<Vec<_>>(), &[], true)
    );
    for n in 18..=48 {
        let e = event(
            &identity,
            n,
            vec![all[(n as usize) % all.len()].id],
            n,
            if n % 2 == 0 {
                EventKind::Profile
            } else {
                EventKind::Message
            },
        );
        repo.append(&e).unwrap();
        all.push(e);
        assert_eq!(
            ids(&repo, &conv, CausalOrder::Logical),
            crate::eventlog::order::ordered_ids(&all.iter().collect::<Vec<_>>(), &[], true)
        );
    }
}
#[test]
fn missing_owned_order_index_is_not_healed_on_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let db = database(&dir);
    let repo = EventRepository::new(db.clone(), EventDomainId([1; 16])).unwrap();
    db.transaction(|c| {
        c.execute_batch("DROP INDEX event_order_ready")?;
        Ok(())
    })
    .unwrap();
    drop(repo);
    assert!(matches!(
        EventRepository::new(db.clone(), EventDomainId([1; 16])),
        Err(LogError::IncompatibleEventSchema)
    ));
    db.read(|c| {
        assert!(!c.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='event_order_ready')",
            [],
            |r| r.get::<_, bool>(0)
        )?);
        Ok(())
    })
    .unwrap();
}

#[test]
fn ensure_and_step_reject_missing_current_generation_as_local_corruption() {
    let dir = tempfile::tempdir().unwrap();
    let db = database(&dir);
    let repo = EventRepository::new(db.clone(), EventDomainId([1; 16])).unwrap();
    let e = event(
        &DeviceIdentity::generate(),
        1,
        vec![],
        1,
        EventKind::Message,
    );
    repo.append(&e).unwrap();
    finish(&repo, &e.conversation_id, CausalOrder::Logical);
    db.transaction(|c| {
        c.execute("DELETE FROM event_order_current", [])?;
        Ok(())
    })
    .unwrap();
    assert!(matches!(
        repo.ensure_order(&e.conversation_id, CausalOrder::Logical),
        Err(LogError::CorruptFile(_))
    ));
    assert!(matches!(
        repo.order_step(&e.conversation_id, CausalOrder::Logical, tiny()),
        Err(LogError::CorruptFile(_))
    ));
}

#[test]
fn causal_page_rejects_missing_ready_binding_as_local_corruption() {
    let dir = tempfile::tempdir().unwrap();
    let db = database(&dir);
    let repo = EventRepository::new(db.clone(), EventDomainId([1; 16])).unwrap();
    let e = event(
        &DeviceIdentity::generate(),
        1,
        vec![],
        1,
        EventKind::Message,
    );
    repo.append(&e).unwrap();
    finish(&repo, &e.conversation_id, CausalOrder::Logical);
    db.transaction(|c| {
        c.execute("DELETE FROM event_order_current", [])?;
        Ok(())
    })
    .unwrap();
    assert!(matches!(
        repo.causal_headers_page(
            &e.conversation_id,
            CausalOrder::Logical,
            None,
            pages::PageBudget::default()
        ),
        Err(LogError::CorruptFile(_))
    ));
}

#[test]
fn deep_chain_steps_charge_actual_work_and_resume_mid_chain_after_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let mut repo = EventRepository::new(database(&dir), EventDomainId([1; 16])).unwrap();
    let identity = DeviceIdentity::generate();
    let mut all: Vec<Event> = Vec::new();
    for seq in 1..=128 {
        let parents = all.last().map(|e| vec![e.id]).unwrap_or_default();
        // Alternating priorities cannot shortcut the actual multi-level ancestry.
        let clock = if seq % 2 == 0 { seq } else { 1000 - seq };
        let e = event(&identity, seq, parents, clock, EventKind::Message);
        repo.append(&e).unwrap();
        all.push(e);
    }
    let conv = all[0].conversation_id;
    let budget = OrderWorkBudget {
        vertices: 1,
        edges: 1,
        bytes: 192,
    };
    let mut seeded = 0;
    let mut ranked = 0;
    let mut edges = 0;
    let mut reopened = false;
    let mut published = false;
    for _ in 0..1024 {
        let step = repo
            .order_step(&conv, CausalOrder::Logical, budget)
            .unwrap();
        assert!(step.seeded + step.ranked + step.cleaned <= 1);
        assert!(step.edges <= 1);
        assert_eq!(step.cleaned, 0);
        assert_eq!(
            step.charged_bytes,
            128 * (step.seeded + step.ranked) + 64 * step.edges
        );
        assert!(step.charged_bytes <= budget.bytes);
        assert_eq!(
            repo.body_decodes.load(std::sync::atomic::Ordering::Relaxed),
            0
        );
        seeded += step.seeded;
        ranked += step.ranked;
        edges += step.edges;
        if edges == 64 && !reopened {
            let before = repo
                .database
                .read(|c| {
                    let job = repo.order_job(c, &conv, CausalOrder::Logical)?.unwrap();
                    Ok((job.id, job.seeded, job.next_rank, job.pop, job.child_after))
                })
                .unwrap();
            assert_eq!((before.1, before.2), (128, 64));
            assert!(before.3.is_some());
            assert!(before.4 >= 0);
            drop(repo);
            repo = EventRepository::new(database(&dir), EventDomainId([1; 16])).unwrap();
            let after = repo
                .database
                .read(|c| {
                    let job = repo.order_job(c, &conv, CausalOrder::Logical)?.unwrap();
                    Ok((job.id, job.seeded, job.next_rank, job.pop, job.child_after))
                })
                .unwrap();
            assert_eq!(after, before);
            reopened = true;
        }
        if step.readiness == OrderReadiness::Ready {
            published = true;
            break;
        }
    }
    assert!(reopened && published);
    assert_eq!((seeded, ranked, edges), (128, 128, 127));
    assert_eq!(
        ids(&repo, &conv, CausalOrder::Logical),
        crate::eventlog::order::ordered_ids(&all.iter().collect::<Vec<_>>(), &[], true)
    );
    assert_eq!(
        repo.body_decodes.load(std::sync::atomic::Ordering::Relaxed),
        0
    );
}

#[test]
fn inverted_wall_ancestry_repairs_with_safe_tail_while_logical_order_stays_ready() {
    let dir = tempfile::tempdir().unwrap();
    let repo = EventRepository::new(database(&dir), EventDomainId([1; 16])).unwrap();
    let identity = DeviceIdentity::generate();
    let conv = ConversationId::new([1; 32]);
    let parent = Event::new(
        &identity,
        conv,
        1,
        vec![],
        1,
        100,
        EventKind::Message,
        vec![],
    );
    let child = Event::new(
        &identity,
        conv,
        2,
        vec![parent.id],
        2,
        1,
        EventKind::Message,
        vec![],
    );
    let mut all = vec![parent, child];
    for e in &all {
        repo.append(e).unwrap();
    }
    for kind in [CausalOrder::Logical, CausalOrder::WallClock] {
        finish(&repo, &conv, kind);
    }
    assert_eq!(
        ids(&repo, &conv, CausalOrder::WallClock),
        vec![all[0].id, all[1].id]
    );
    let late = Event::new(
        &identity,
        conv,
        3,
        vec![],
        3,
        50,
        EventKind::Message,
        vec![],
    );
    repo.append(&late).unwrap();
    all.push(late);
    assert_eq!(
        ids(&repo, &conv, CausalOrder::Logical),
        crate::eventlog::order::ordered_ids(&all.iter().collect::<Vec<_>>(), &[], true)
    );
    assert!(matches!(
        repo.causal_headers_page(
            &conv,
            CausalOrder::WallClock,
            None,
            pages::PageBudget::default()
        )
        .unwrap(),
        OrderReadState::Pending
    ));
    // Finish only obsolete cleanup, leaving the new closed base private.
    let mut base_job = None;
    for _ in 0..32 {
        let step = repo
            .order_step(&conv, CausalOrder::WallClock, tiny())
            .unwrap();
        assert_eq!(step.readiness, OrderReadiness::Pending);
        let candidate = repo
            .database
            .read(|c| {
                Ok(repo
                    .order_job(c, &conv, CausalOrder::WallClock)?
                    .filter(|j| j.base_count == 3 && j.phase == SEED)
                    .map(|j| j.id))
            })
            .unwrap();
        if candidate.is_some() {
            base_job = candidate;
            break;
        }
    }
    let base_job = base_job.expect("wall repair must reach its new immutable base");
    let mut published = false;
    for seq in 4..=32 {
        let e = Event::new(
            &identity,
            conv,
            seq,
            vec![all[1].id],
            seq,
            200 + seq,
            EventKind::Message,
            vec![],
        );
        repo.append(&e).unwrap();
        all.push(e);
        let step = repo
            .order_step(
                &conv,
                CausalOrder::WallClock,
                OrderWorkBudget {
                    vertices: 3,
                    edges: 1,
                    bytes: 512,
                },
            )
            .unwrap();
        assert!(step.seeded + step.ranked + step.cleaned <= 3 && step.edges <= 1);
        assert_eq!(
            step.charged_bytes,
            128 * (step.seeded + step.ranked + step.cleaned) + 64 * step.edges
        );
        assert!(step.charged_bytes <= 512);
        let job = repo
            .database
            .read(|c| {
                let job = repo.order_job(c, &conv, CausalOrder::WallClock)?.unwrap();
                Ok((job.id, job.base_count, job.count))
            })
            .unwrap();
        assert_eq!(job, (base_job, 3, all.len() as i64));
        assert_eq!(
            ids(&repo, &conv, CausalOrder::Logical),
            crate::eventlog::order::ordered_ids(&all.iter().collect::<Vec<_>>(), &[], true)
        );
        assert_eq!(
            repo.body_decodes.load(std::sync::atomic::Ordering::Relaxed),
            0
        );
        if step.readiness == OrderReadiness::Ready {
            published = true;
            break;
        }
    }
    assert!(
        published,
        "safe wall-clock writers must permit current publication"
    );
    let wall = ids(&repo, &conv, CausalOrder::WallClock);
    assert_eq!(&wall[..3], &[all[2].id, all[0].id, all[1].id]);
    assert_eq!(
        wall,
        crate::eventlog::order::ordered_ids(&all.iter().collect::<Vec<_>>(), &[], false)
    );
    // Both exact generations now append directly, without another work step.
    let seq = all.len() as u64 + 1;
    let e = Event::new(
        &identity,
        conv,
        seq,
        vec![all[1].id],
        seq,
        1000,
        EventKind::Profile,
        vec![],
    );
    repo.append(&e).unwrap();
    all.push(e);
    for kind in [CausalOrder::Logical, CausalOrder::WallClock] {
        assert_eq!(
            ids(&repo, &conv, kind),
            crate::eventlog::order::ordered_ids(
                &all.iter().collect::<Vec<_>>(),
                &[],
                kind == CausalOrder::Logical
            )
        );
    }
    assert_eq!(
        repo.body_decodes.load(std::sync::atomic::Ordering::Relaxed),
        0
    );
}

#[test]
fn obsolete_job_cleanup_and_foreign_key_checks_do_not_scan_current_generations() {
    let dir = tempfile::tempdir().unwrap();
    let db = database(&dir);
    let _repo = EventRepository::new(db.clone(), EventDomainId([1; 16])).unwrap();
    db.read(|c| {
        let cipher: String = c.query_row("PRAGMA cipher_version", [], |r| r.get(0))?;
        assert!(!cipher.is_empty());
        assert_eq!(
            c.query_row("PRAGMA foreign_keys", [], |r| r.get::<_, i64>(0))?,
            1
        );
        let mut scans = Vec::new();
        let mut indexed_current_lookups = 0;
        for sql in [
            "EXPLAIN QUERY PLAN DELETE FROM event_order_current WHERE job=zeroblob(16)",
            "EXPLAIN QUERY PLAN DELETE FROM event_order_jobs WHERE job=zeroblob(16)",
        ] {
            let mut stmt = c.prepare(sql)?;
            let mut rows = stmt.query([])?;
            let mut indexed_current = false;
            while let Some(row) = rows.next()? {
                let detail: String = row.get(3)?;
                println!("SQLCipher {cipher}: {sql}: {detail}");
                if detail.contains("event_order_current") {
                    if detail.contains("SCAN ") {
                        scans.push(detail.clone());
                    }
                    indexed_current |= detail.contains("SEARCH ") && detail.contains("job=");
                }
            }
            indexed_current_lookups += usize::from(indexed_current);
        }
        assert!(
            scans.is_empty(),
            "cleanup must not scan unrelated current generations: {scans:?}"
        );
        assert_eq!(
            indexed_current_lookups, 2,
            "both explicit deletion and parent FK checks need indexed job lookups"
        );
        Ok(())
    })
    .unwrap();
}

#[test]
fn durable_rank_resume_accepts_only_the_same_published_prefix() {
    let dir = tempfile::tempdir().unwrap();
    let repo = EventRepository::new(database(&dir), EventDomainId([1; 16])).unwrap();
    let identity = DeviceIdentity::generate();
    let first = event(&identity, 1, vec![], 100, EventKind::Message);
    let conv = first.conversation_id;
    repo.append(&first).unwrap();
    finish(&repo, &conv, CausalOrder::Logical);
    let before = repo
        .order_generation(&conv, CausalOrder::Logical)
        .unwrap()
        .unwrap();
    let tail = event(&identity, 2, vec![first.id], 101, EventKind::Message);
    repo.append(&tail).unwrap();
    let after = repo
        .order_generation(&conv, CausalOrder::Logical)
        .unwrap()
        .unwrap();
    assert_eq!(before.job, after.job);
    assert!(after.source_revision > before.source_revision);
    let OrderReadState::Ready(page) = repo
        .causal_headers_after_rank(
            &conv,
            CausalOrder::Logical,
            before.job,
            0,
            pages::PageBudget::default(),
        )
        .unwrap()
    else {
        panic!("safe tail should remain ready")
    };
    assert_eq!(
        page.items.iter().map(|h| h.id).collect::<Vec<_>>(),
        vec![tail.id]
    );
    let OrderReadState::Ready(empty) = repo
        .causal_headers_after_rank(
            &conv,
            CausalOrder::Logical,
            before.job,
            1,
            pages::PageBudget::default(),
        )
        .unwrap()
    else {
        panic!()
    };
    assert!(empty.items.is_empty());
    let late = event(&identity, 3, vec![], 1, EventKind::Message);
    repo.append(&late).unwrap();
    assert!(
        repo.order_generation(&conv, CausalOrder::Logical)
            .unwrap()
            .is_none()
    );
    assert!(matches!(
        repo.causal_headers_after_rank(
            &conv,
            CausalOrder::Logical,
            before.job,
            1,
            pages::PageBudget::default()
        ),
        Err(LogError::StaleCursor)
    ));
    finish(&repo, &conv, CausalOrder::Logical);
    assert_ne!(
        before.job,
        repo.order_generation(&conv, CausalOrder::Logical)
            .unwrap()
            .unwrap()
            .job
    );
    assert!(matches!(
        repo.causal_headers_after_rank(
            &conv,
            CausalOrder::Logical,
            before.job,
            1,
            pages::PageBudget::default()
        ),
        Err(LogError::StaleCursor)
    ));
    assert_eq!(
        repo.body_decodes.load(std::sync::atomic::Ordering::Relaxed),
        0
    );
}
#[test]
fn commit_discovery_is_bounded_metadata_and_advances_across_retirement() {
    let dir = tempfile::tempdir().unwrap();
    let repo = EventRepository::new(database(&dir), EventDomainId([1; 16])).unwrap();
    let identity = DeviceIdentity::generate();
    for n in 1..=140 {
        repo.append(&event(&identity, n, vec![], n, EventKind::Profile))
            .unwrap();
    }
    let page = repo.committed_headers_page(None, 128).unwrap();
    assert_eq!(page.len(), 128);
    assert!(page.iter().all(|h| h.active));
    let last = page.last().unwrap().ordinal;
    let conv = page[0].header.conversation;
    repo.begin_retirement(&conv).unwrap();
    let tail = repo.committed_headers_page(Some(last), 128).unwrap();
    assert_eq!(tail.len(), 12);
    assert!(tail.iter().all(|h| !h.active && h.ordinal > last));
    assert!(
        repo.committed_headers_page(Some(tail.last().unwrap().ordinal), 128)
            .unwrap()
            .is_empty()
    );
    assert!(matches!(
        repo.committed_headers_page(None, 129),
        Err(LogError::InvalidPageBudget)
    ));
    assert_eq!(
        repo.body_decodes.load(std::sync::atomic::Ordering::Relaxed),
        0
    );
}

#[test]
fn runtime_metadata_combined_history_keeps_delayed_parent_order_and_reuses_unchanged_ranks() {
    let dir = tempfile::tempdir().unwrap();
    let repo = EventRepository::new(database(&dir), EventDomainId([2; 16])).unwrap();
    let author = DeviceIdentity::generate();
    let parent = event(&author, 1, vec![], 100, EventKind::Message);
    let control = event(&author, 2, vec![parent.id], 1, EventKind::KeyRotation);
    let child = event(&author, 3, vec![control.id], 2, EventKind::Message);
    let signed = vec![parent, control, child];
    let conv = signed[0].conversation_id;
    for event in &signed {
        repo.append(event).unwrap();
    }
    finish(&repo, &conv, CausalOrder::WallClock);
    repo.initialize_history_order().unwrap();
    let generation = repo
        .history_generation(
            &conv,
            b"revision 1",
            0,
            repo.order_generation(&conv, CausalOrder::WallClock)
                .unwrap(),
        )
        .unwrap();
    let archive = [
        (EventId::new([21; 32]), 0),
        (EventId::new([22; 32]), 50),
        (EventId::new([23; 32]), 101),
    ];
    let mut visible = vec![(signed[0].id, 100), (signed[2].id, 2)];
    visible.extend(archive);
    for (ordinal, (id, clock)) in visible.iter().enumerate() {
        repo.history_add(
            &conv,
            generation.job,
            combined::HistorySelector {
                id: *id,
                clock: *clock,
                source_kind: 2,
                ordinal: ordinal as i64 + 1,
                priority: 2,
                sequence: 0,
                charged_bytes: 400,
            },
            None,
        )
        .unwrap();
    }
    let mut ready = repo.history_order_step(generation.job).unwrap();
    while !ready.ready {
        ready = repo.history_order_step(generation.job).unwrap();
    }
    let expected =
        crate::eventlog::order::ordered_ids(&signed.iter().collect::<Vec<_>>(), &archive, false)
            .into_iter()
            .filter(|id| visible.iter().any(|(candidate, _)| candidate == id))
            .collect::<Vec<_>>();
    let selected = repo
        .history_selectors(ready.job, 0, ready.count, 4096)
        .unwrap();
    assert_eq!(
        selected.iter().map(|row| row.id).collect::<Vec<_>>(),
        expected
    );
    let warm = repo
        .history_generation(
            &conv,
            b"revision 1",
            0,
            repo.order_generation(&conv, CausalOrder::WallClock)
                .unwrap(),
        )
        .unwrap();
    assert!(warm.ready);
    assert_eq!(warm.job, ready.job);
    assert_eq!(repo.body_read_counts(), (0, 0));
    assert!(matches!(
        repo.history_selectors(ready.job, 0, ready.count, 100),
        Err(LogError::PageBudgetTooSmall { .. })
    ));
    assert_eq!(repo.body_read_counts(), (0, 0));
}

#[test]
fn history_selectors_reject_retired_unready_and_incomplete_derived_ranges() {
    let dir = tempfile::tempdir().unwrap();
    let db = database(&dir);
    let repo = EventRepository::new(db.clone(), EventDomainId([2; 16])).unwrap();
    let conversation = ConversationId::new([29; 32]);
    repo.initialize_history_order().unwrap();
    let pending = repo
        .history_generation(&conversation, b"original", 0, None)
        .unwrap();
    assert!(matches!(
        repo.history_selectors(pending.job, 0, 1, 4096),
        Err(LogError::StaleCursor)
    ));
    for n in 0..3 {
        repo.history_add(
            &conversation,
            pending.job,
            combined::HistorySelector {
                id: EventId::new([n + 1; 32]),
                clock: u64::from(n),
                source_kind: 2,
                ordinal: i64::from(n) + 1,
                priority: 2,
                sequence: 0,
                charged_bytes: 4,
            },
            None,
        )
        .unwrap();
    }
    let mut ready = repo.history_order_step(pending.job).unwrap();
    while !ready.ready {
        ready = repo.history_order_step(pending.job).unwrap();
    }
    let recent = repo
        .history_selectors_since(ready.job, 0, 3, 4, Some(2))
        .unwrap();
    assert_eq!(recent.len(), 1);
    assert_eq!(recent[0].clock, 2);
    assert!(
        repo.history_selectors_since(ready.job, 0, 3, 1, Some(3))
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        repo.history_selectors(ready.job, 0, 3, 12).unwrap().len(),
        3
    );
    assert!(
        repo.history_selectors(ready.job, 1, 1, 1)
            .unwrap()
            .is_empty()
    );
    assert!(matches!(
        repo.history_selectors(ready.job, 0, 3, 11),
        Err(LogError::PageBudgetTooSmall { required: 12 })
    ));
    db.transaction(|c| {
        assert_eq!(
            c.execute(
                "DELETE FROM history_order_candidates WHERE job=?1 AND id=?2",
                params![ready.job.as_slice(), [2u8; 32].as_slice()]
            )?,
            1
        );
        Ok(())
    })
    .unwrap();
    // A nonempty joined page with a middle gap is invalid too; checking only
    // empty pages would silently omit this selected real rank.
    assert!(matches!(
        repo.history_selectors(ready.job, 0, 3, 4096),
        Err(LogError::CorruptFile(_))
    ));
    assert!(matches!(
        repo.history_selectors(ready.job, 1, 2, 4096),
        Err(LogError::CorruptFile(_))
    ));
    let next = repo
        .history_generation(&conversation, b"replacement", 0, None)
        .unwrap();
    assert_ne!(next.job, ready.job);
    assert!(matches!(
        repo.history_selectors(ready.job, 0, 1, 4096),
        Err(LogError::StaleCursor)
    ));
    assert!(matches!(
        repo.history_selectors(next.job, 0, 1, 4096),
        Err(LogError::StaleCursor)
    ));
    assert!(
        repo.history_selectors(ready.job, 0, 0, 1)
            .unwrap()
            .is_empty()
    );
    assert!(matches!(
        repo.history_selectors(next.job, 0, 0, 0),
        Err(LogError::InvalidPageBudget)
    ));
}

#[test]
fn runtime_metadata_interrupted_history_retirement_cannot_reuse_partial_ready_generation() {
    let dir = tempfile::tempdir().unwrap();
    let db = database(&dir);
    let repo = EventRepository::new(db.clone(), EventDomainId([2; 16])).unwrap();
    let conv = ConversationId::new([27; 32]);
    repo.initialize_history_order().unwrap();
    let generation = repo
        .history_generation(&conv, b"original visibility", 0, None)
        .unwrap();
    let populate = |repo: &EventRepository, job| {
        for n in 0u64..300 {
            let mut id = [0; 32];
            id[..8].copy_from_slice(&n.to_be_bytes());
            repo.history_add(
                &conv,
                job,
                combined::HistorySelector {
                    id: EventId::new(id),
                    clock: n / 3,
                    source_kind: 2,
                    ordinal: n as i64 + 1,
                    priority: 2,
                    sequence: 0,
                    charged_bytes: 1,
                },
                None,
            )
            .unwrap();
        }
        loop {
            if repo.history_order_step(job).unwrap().ready {
                break;
            }
        }
    };
    populate(&repo, generation.job);
    db.transaction(|c| {
        c.execute_batch("CREATE TEMP TRIGGER interrupt_history_retirement BEFORE DELETE ON history_order_candidates WHEN (SELECT count(*) FROM history_order_rows WHERE job=OLD.job)<129 BEGIN SELECT RAISE(ABORT,'interrupted retirement'); END;")?;
        Ok(())
    }).unwrap();
    assert!(
        repo.history_generation(&conv, b"changed visibility", 0, None)
            .is_err()
    );
    db.transaction(|c| {
        let remaining: i64 =
            c.query_row("SELECT count(*) FROM history_order_rows", [], |r| r.get(0))?;
        assert_eq!(
            remaining, 172,
            "first bounded cleanup transaction committed before the failure"
        );
        c.execute_batch("DROP TRIGGER interrupt_history_retirement")?;
        Ok(())
    })
    .unwrap();
    drop(repo);
    drop(db);
    let repo = EventRepository::new(database(&dir), EventDomainId([2; 16])).unwrap();
    repo.initialize_history_order().unwrap();
    let resumed = repo
        .history_generation(&conv, b"original visibility", 0, None)
        .unwrap();
    assert!(
        !resumed.ready,
        "a reverted visibility token must not resurrect partially retired ranks"
    );
    assert_ne!(resumed.job, generation.job);
    populate(&repo, resumed.job);
    let ready = repo
        .history_generation(&conv, b"original visibility", 0, None)
        .unwrap();
    assert_eq!(ready.count, 300);
    for start in (0..300).step_by(128) {
        let rows = repo
            .history_selectors(ready.job, start, (start + 128).min(300), 4096)
            .unwrap();
        let end = (start + 128).min(300);
        assert_eq!(rows.len(), end - start);
        for (n, row) in (start..end).zip(rows) {
            assert_eq!(row.clock, n as u64 / 3);
            assert_eq!(&row.id.as_bytes()[..8], &(n as u64).to_be_bytes());
        }
    }
    assert_eq!(repo.body_read_counts(), (0, 0));
}

#[test]
fn runtime_metadata_combined_history_append_failure_and_expiry_never_publish_partial_prefix() {
    let dir = tempfile::tempdir().unwrap();
    let db = database(&dir);
    let repo = EventRepository::new(db.clone(), EventDomainId([2; 16])).unwrap();
    let conv = ConversationId::new([77; 32]);
    repo.initialize_history_order().unwrap();
    let row = |n, clock| combined::HistorySelector {
        id: EventId::new([n; 32]),
        clock,
        source_kind: 2,
        ordinal: i64::from(n),
        priority: 2,
        sequence: 0,
        charged_bytes: 1,
    };
    let ready = |job| {
        loop {
            let generation = repo.history_order_step(job).unwrap();
            if generation.ready {
                return generation;
            }
        }
    };
    let first = repo.history_generation(&conv, b"one", 0, None).unwrap();
    repo.history_add(&conv, first.job, row(1, 10), Some(20))
        .unwrap();
    ready(first.job);
    repo.history_finish_inputs(&conv, first.job, stable_history_inputs(), [1, 0, 0], 0)
        .unwrap();

    let commits = db.successful_write_commits();
    let epoch = db.source_epoch();
    repo.history_finish_inputs(&conv, first.job, stable_history_inputs(), [1, 0, 0], 0)
        .unwrap();
    assert_eq!(db.successful_write_commits(), commits);
    assert_eq!(db.source_epoch(), epoch);

    let (append, prefix) = repo
        .history_append_generation(&conv, b"two", stable_history_inputs(), 0, None, None)
        .unwrap()
        .unwrap();
    assert_eq!(append.job, first.job);
    assert!(!append.ready);
    db.transaction(|c| {
        c.execute_batch("CREATE TEMP TRIGGER reject_history_append BEFORE INSERT ON history_order_candidates WHEN NEW.ordinal=3 BEGIN SELECT RAISE(ABORT,'append interrupted'); END;")?;
        Ok(())
    }).unwrap();
    assert!(
        repo.history_add_page(
            &conv,
            append.job,
            Some(prefix),
            &[(row(2, 30), None), (row(3, 40), None)]
        )
        .is_err()
    );
    db.read(|c| {
        let count: i64 = c.query_row(
            "SELECT count(*) FROM history_order_candidates WHERE job=?1 AND ordinal>1",
            [append.job.as_slice()],
            |r| r.get(0),
        )?;
        assert_eq!(count, 0, "a failed page must roll back earlier candidates");
        Ok(())
    })
    .unwrap();
    assert!(
        repo.history_append_generation(
            &conv,
            b"one",
            combined::HistoryInputStamp {
                visibility: b"stable",
                file_offers: 0,
                file_identities: 0
            },
            0,
            None,
            None
        )
        .unwrap()
        .is_none(),
        "reverting the source token cannot expose an interrupted append"
    );
    db.transaction(|c| {
        c.execute_batch("DROP TRIGGER reject_history_append")?;
        Ok(())
    })
    .unwrap();
    drop(repo);
    drop(db);

    let db = database(&dir);
    let repo = EventRepository::new(db.clone(), EventDomainId([2; 16])).unwrap();
    repo.initialize_history_order().unwrap();
    let rebuilt = repo.history_generation(&conv, b"one", 0, None).unwrap();
    assert!(!rebuilt.ready);
    assert_ne!(rebuilt.job, first.job);
    db.transaction(|c| {
        c.execute_batch(
            "CREATE TEMP TABLE deadline_updates(value BLOB);
             CREATE TEMP TRIGGER observe_deadline_update AFTER UPDATE OF next_deadline
             ON history_order_jobs BEGIN INSERT INTO deadline_updates VALUES(NEW.next_deadline); END;",
        )?;
        Ok(())
    })
    .unwrap();
    repo.history_add_page(
        &conv,
        rebuilt.job,
        None,
        &[
            (row(1, 10), Some(40)),
            (row(2, 11), Some(20)),
            (row(3, 12), Some(30)),
        ],
    )
    .unwrap();
    db.transaction(|c| {
        let mut updates = c.prepare("SELECT value FROM deadline_updates")?;
        let values = updates
            .query_map([], |row| row.get::<_, Vec<u8>>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        assert_eq!(values, vec![20u64.to_be_bytes().to_vec()]);
        Ok(())
    })
    .unwrap();
    while !repo.history_order_step(rebuilt.job).unwrap().ready {}
    repo.history_finish_inputs(&conv, rebuilt.job, stable_history_inputs(), [1, 0, 0], 0)
        .unwrap();
    assert!(
        repo.history_append_generation(
            &conv,
            b"one",
            combined::HistoryInputStamp {
                visibility: b"stable",
                file_offers: 0,
                file_identities: 0
            },
            20,
            None,
            None
        )
        .unwrap()
        .is_none()
    );
    let expired = repo.history_generation(&conv, b"one", 20, None).unwrap();
    assert_ne!(expired.job, rebuilt.job);
    assert_eq!(repo.history_order_step(expired.job).unwrap().count, 0);
    assert_eq!(repo.body_read_counts(), (0, 0));
}
#[test]
fn runtime_metadata_combined_history_prefix_reuses_signed_tail_and_rejects_retarget_or_late_parent()
{
    let dir = tempfile::tempdir().unwrap();
    let repo = EventRepository::new(database(&dir), EventDomainId([2; 16])).unwrap();
    let author = DeviceIdentity::generate();
    let original = event(&author, 1, vec![], 100, EventKind::Message);
    let conv = original.conversation_id;
    repo.append(&original).unwrap();
    finish(&repo, &conv, CausalOrder::WallClock);
    repo.initialize_history_order().unwrap();
    let candidate = |id, clock, ordinal| combined::HistorySelector {
        id,
        clock,
        source_kind: 2,
        ordinal,
        priority: 2,
        sequence: 0,
        charged_bytes: 1,
    };
    let first = repo
        .history_generation(
            &conv,
            b"one",
            0,
            repo.order_generation(&conv, CausalOrder::WallClock)
                .unwrap(),
        )
        .unwrap();
    repo.history_add(&conv, first.job, candidate(original.id, 100, 1), None)
        .unwrap();
    while !repo.history_order_step(first.job).unwrap().ready {}
    repo.history_finish_inputs(&conv, first.job, stable_history_inputs(), [0, 1, 0], 0)
        .unwrap();
    let tail = event(&author, 2, vec![original.id], 101, EventKind::Message);
    repo.append(&tail).unwrap();
    finish(&repo, &conv, CausalOrder::WallClock);
    let signed = repo
        .order_generation(&conv, CausalOrder::WallClock)
        .unwrap();
    let (append, prefix) = repo
        .history_append_generation(&conv, b"two", stable_history_inputs(), 0, signed, None)
        .unwrap()
        .unwrap();
    assert_eq!(append.job, first.job);
    assert!(
        repo.history_add_page(
            &conv,
            append.job,
            Some(prefix),
            &[(candidate(tail.id, 101, 2), None)]
        )
        .unwrap()
    );
    let archive = EventId::new([9; 32]);
    assert!(
        repo.history_add_page(
            &conv,
            append.job,
            Some(prefix),
            &[(candidate(archive, 102, 3), None)]
        )
        .unwrap()
    );
    while !repo.history_order_step(append.job).unwrap().ready {}
    assert_eq!(
        repo.history_selectors(append.job, 0, 3, 4096)
            .unwrap()
            .iter()
            .map(|r| r.id)
            .collect::<Vec<_>>(),
        [original.id, tail.id, archive]
    );
    repo.history_finish_inputs(&conv, append.job, stable_history_inputs(), [0, 3, 0], 0)
        .unwrap();
    let (retarget, prefix) = repo
        .history_append_generation(&conv, b"retarget", stable_history_inputs(), 0, signed, None)
        .unwrap()
        .unwrap();
    let mut replacement = candidate(archive, 0, 4);
    replacement.priority = 1;
    assert!(
        !repo
            .history_add_page(&conv, retarget.job, Some(prefix), &[(replacement, None)])
            .unwrap(),
        "an earlier winning archive selector must rebuild its rank"
    );
    assert!(
        !repo
            .history_generation(&conv, b"retarget", 0, signed)
            .unwrap()
            .ready
    );
    // A later signed child with an inverted wall clock changes the signed job,
    // invalidating the combined prefix even when no transcript body changed.
    let late = event(&author, 3, vec![tail.id], 2, EventKind::Message);
    repo.append(&late).unwrap();
    finish(&repo, &conv, CausalOrder::WallClock);
    assert_ne!(
        signed.unwrap().job,
        repo.order_generation(&conv, CausalOrder::WallClock)
            .unwrap()
            .unwrap()
            .job
    );
    assert_eq!(repo.body_read_counts(), (0, 0));
}
