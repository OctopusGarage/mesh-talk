use super::*;
use exchange::partitioned::adaptive::{
    self,
    multisource::{self as multi, Mode, Report, Session},
};

fn run(
    source: &mut Node,
    reader: &mut Node,
    scope: Scope,
    session: &mut Session,
    now: u64,
) -> Result<Report> {
    let r = multi::visit(source, reader, scope, session, now, |_, b| b.to_vec())?;
    assert!(r.cost.max_turn <= TURN && r.cost.max_frame <= FRAME);
    Ok(r)
}

fn retained(n: &Node) -> Result<(u32, u32, u32)> {
    Ok(n.store.db.query_row(
        "SELECT count(*),count(parts),coalesce(sum(length(parts)),0) FROM relay_sets",
        [],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?)
}

#[test]
#[ignore = "1,000 independent senders with one shared signed comment"]
fn relay_multi_fanout() -> Result<()> {
    let mut f = forum(1);
    let id = f.comments[0].id();
    let mut simple = joined(&f.dir, &f.author, Device(5, 1));
    let mut previous = joined(&f.dir, &f.author, Device(6, 1));
    adaptive::install(&mut previous)?;
    multi::install(&mut f.reader)?;
    let path = file(&f, READER);
    let mut session = Session::default();
    let mut bytes = [0usize; 3];
    let mut bodies = [0usize; 3];
    let mut initial = [0u64; 2];
    let mut disk = 0;
    for i in 0..1000 {
        let dir = tempfile::tempdir().unwrap();
        let mut source = joined(
            &dir,
            &f.author,
            Device(10 + (i / 250) as u8, 1 + (i % 250) as u8),
        );
        pull(&f.writer, &mut source, f.scope, 0)?;
        source.keep(id, Keep::Relay)?;
        source.share(true);
        multi::install(&mut source)?;
        let flat = pull(&source, &mut simple, f.scope, 1)?;
        let result = run(&mut source, &mut f.reader, f.scope, &mut session, 1)?;
        let old = adaptive::visit(&mut source, &mut previous, f.scope, None, |_, b| b.to_vec())?;
        assert_eq!(result.mode, Mode::Inline);
        for (n, (size, count)) in [
            (flat.bytes, flat.bodies),
            (old.bytes, old.bodies),
            (result.cost.bytes, result.cost.bodies),
        ]
        .into_iter()
        .enumerate()
        {
            bytes[n] += size;
            bodies[n] += count;
        }
        if i == 0 {
            disk = checkpoint(&f.reader, &path);
            initial = [
                previous.store.db.total_changes(),
                f.reader.store.db.total_changes(),
            ];
        }
    }
    let writes = [
        previous.store.db.total_changes() - initial[0],
        f.reader.store.db.total_changes() - initial[1],
    ];
    println!(
        "fanout=1000 bytes(flat,phase3,phase4)={bytes:?} bodies={bodies:?} after_first_changes(phase3,phase4)={writes:?} db={disk}"
    );
    assert_eq!(bodies, [1; 3]);
    assert_eq!(writes, [999, 0]);
    assert!(bytes[2] <= bytes[0] && bytes[2] < bytes[1]);
    assert_eq!(retained(&f.reader)?, (0, 0, 0));
    assert_eq!(session.lists(), 0);
    assert_eq!(f.reader.sources(id, 1), 32);
    assert_eq!(f.reader.sources(id, 61), 0);
    assert_eq!(count_live(&f.reader), 1);
    assert_eq!(checkpoint(&f.reader, &path), disk);
    Ok(())
}

fn comments(grant: Id, count: u32) -> Vec<Object> {
    (0..count)
        .map(|n| Object::comment(TOPIC, grant, WRITER, n, None, &[42; 256]))
        .collect()
}

fn seed(n: &mut Node, items: &[Object]) -> Result<Vec<Id>> {
    configure(n, items.len() as u32);
    for batch in items.chunks(128) {
        n.store.apply(WRITER, batch)?;
    }
    Ok(items.iter().map(Object::id).collect())
}

#[test]
#[ignore = "measure cold and repeated catalog traffic around both cutoffs"]
fn relay_multi_thresholds() -> Result<()> {
    let mut f = forum(0);
    let grant = f.carrier.store.grant()?.unwrap();
    let items = comments(grant, 1024);
    let ids = seed(&mut f.carrier, &items)?;
    seed(&mut f.reader, &items)?;
    let mut previous = joined(&f.dir, &f.author, Device(5, 1));
    seed(&mut previous, &items)?;
    multi::install(&mut f.carrier)?;
    multi::install(&mut f.reader)?;
    adaptive::install(&mut previous)?;
    f.carrier.share(true);
    let mut last = 0;
    for count in [
        1, 4, 5, 16, 64, 128, 247, 248, 249, 256, 512, 960, 961, 1024,
    ] {
        f.carrier.store.keep_many(&ids[last..count], Keep::Relay)?;
        last = count;
        let mut session = Session::default();
        let flat = pull(&f.carrier, &mut previous, f.scope, 0)?;
        previous
            .store
            .db
            .execute("DELETE FROM relay_cache WHERE slot=1", [])?;
        let third = adaptive::visit(&mut f.carrier, &mut previous, f.scope, None, |_, b| {
            b.to_vec()
        })?;
        f.reader.store.db.execute("DELETE FROM relay_sets", [])?;
        let current = run(&mut f.carrier, &mut f.reader, f.scope, &mut session, 1)?;
        let before = f.reader.store.db.total_changes();
        let warm = run(&mut f.carrier, &mut f.reader, f.scope, &mut session, 2)?;
        assert_eq!(f.reader.store.db.total_changes(), before);
        assert_eq!(warm.hit, count > multi::INLINE);
        assert_eq!((current.cost.bodies, warm.cost.bodies), (0, 0));
        assert_eq!(current.cost.ids, count);
        if count <= 960 {
            assert!(current.cost.bytes <= 250 + count * 33);
            assert!(current.cost.frames <= 3);
        } else {
            assert!(current.cost.bytes <= 9_000 + count * 32);
            assert!(current.cost.frames <= 7);
        }
        assert_eq!(warm.cost.frames, 1);
        assert_eq!(warm.cost.indexed, 0);
        println!(
            "size={count} mode={:?} flat={} phase3={} cold={} repeat={} ids={} repeat_lookups={}",
            current.mode,
            flat.bytes,
            third.bytes,
            current.cost.bytes,
            warm.cost.bytes,
            current.cost.ids,
            warm.cost.lookups
        );
    }
    Ok(())
}

fn enable(f: &mut Forum) -> Result<Session> {
    for n in [&mut f.writer, &mut f.carrier, &mut f.reader] {
        multi::install(n)?;
    }
    f.carrier.share(true);
    Ok(Session::default())
}

#[test]
fn inline_only_discloses_currently_shared_rows_over_loopback() -> Result<()> {
    let mut f = forum(3);
    let mut session = enable(&mut f)?;
    let public = f.comments[0].id();
    let hidden = f.comments[1].id();
    f.carrier.keep(public, Keep::Relay)?;
    f.carrier.keep(hidden, Keep::Private)?;
    let mut bytes = Vec::new();
    let first = multi::visit(
        &mut f.carrier,
        &mut f.reader,
        f.scope,
        &mut session,
        1,
        loopback(&mut bytes),
    )?;
    assert_eq!(
        (first.mode, first.cost.ids, first.cost.bodies),
        (Mode::Inline, 1, 1)
    );
    assert!(
        !bytes
            .windows(32)
            .any(|id| id == hidden || id == f.comments[2].id())
    );
    assert_eq!(f.reader.sources(public, 1), 1);
    assert_eq!(count_live(&f.reader), 1);
    f.carrier.keep(public, Keep::Private)?;
    let stopped = run(&mut f.carrier, &mut f.reader, f.scope, &mut session, 2)?;
    assert_eq!((stopped.cost.frames, stopped.cost.ids), (1, 0));
    assert_eq!(f.reader.sources(public, 2), 0);
    assert!(f.reader.store.read(live(public))?.is_some());
    assert_eq!(retained(&f.reader)?, (0, 0, 0));
    Ok(())
}

#[test]
fn identical_short_list_reuses_ids_but_rechecks_local_rows_and_permission() -> Result<()> {
    let mut f = forum(6);
    let mut s = enable(&mut f)?;
    let ids: Vec<_> = f.comments.iter().map(Object::id).collect();
    f.carrier.store.keep_many(&ids, Keep::Relay)?;
    let mut corrupt = false;
    let err = multi::visit(
        &mut f.writer,
        &mut f.reader,
        f.scope,
        &mut s,
        0,
        |to_reader, b| {
            let mut data = b.to_vec();
            if to_reader && b.len() == 8 + 6 * 33 {
                corrupt = true;
                data[8] ^= 1;
            }
            data
        },
    )
    .unwrap_err();
    assert!(corrupt);
    assert_eq!(err, Error::Invalid);
    assert_eq!((s.lists(), count_live(&f.reader)), (0, 0));
    let first = run(&mut f.writer, &mut f.reader, f.scope, &mut s, 1)?;
    assert_eq!((first.mode, first.cost.bodies), (Mode::Compact, 6));
    let second = run(&mut f.carrier, &mut f.reader, f.scope, &mut s, 2)?;
    assert!(second.hit);
    assert_eq!(
        (second.cost.frames, second.cost.ids, second.cost.bodies),
        (1, 0, 0)
    );
    assert_eq!(f.reader.sources(ids[0], 2), 2);
    f.carrier.share(false);
    assert_eq!(
        run(&mut f.carrier, &mut f.reader, f.scope, &mut s, 3).unwrap_err(),
        Error::Denied
    );
    assert_eq!(f.reader.sources(ids[0], 3), 1);
    f.reader.disconnect(WRITER);
    assert_eq!(f.reader.sources(ids[0], 3), 0);
    f.carrier.share(true);
    let rebound = run(&mut f.carrier, &mut f.reader, f.scope, &mut s, 4)?;
    assert!(!rebound.hit);
    assert_eq!(s.lists(), 1);
    // Simulate a storage-only eviction without changing the session.
    f.reader.store.clear_cache()?;
    let repaired = run(&mut f.writer, &mut f.reader, f.scope, &mut s, 5)?;
    assert!(repaired.hit);
    assert_eq!((repaired.cost.ids, repaired.cost.bodies), (0, 6));
    assert_eq!(retained(&f.reader)?, (0, 0, 0));
    Ok(())
}

#[test]
fn compact_pressure_applies_known_deletions_before_new_proofs() -> Result<()> {
    let mut f = forum(8);
    let mut s = enable(&mut f)?;
    let id = f.comments.iter().map(Object::id).max().unwrap();
    f.carrier.keep(id, Keep::Relay)?;
    run(&mut f.carrier, &mut f.reader, f.scope, &mut s, 1)?;
    f.reader.store.slots = 2;
    for c in &f.comments {
        f.writer.publish(&c.control(WRITER))?;
    }
    assert_eq!(
        run(&mut f.writer, &mut f.reader, f.scope, &mut s, 2).unwrap_err(),
        Error::Full
    );
    assert_eq!(s.lists(), 0);
    assert!(f.reader.store.read(live(id))?.is_none());
    assert!(f.reader.store.has(proof(id))?);
    configure(&mut f.reader, 8);
    let retry = run(&mut f.writer, &mut f.reader, f.scope, &mut s, 3)?;
    assert_eq!((retry.cost.proofs, retry.cost.bodies), (7, 0));
    let stale = run(&mut f.carrier, &mut f.reader, f.scope, &mut s, 4)?;
    assert_eq!((stale.cost.bodies, f.reader.sources(id, 4)), (0, 0));
    verify_counters(&f.reader)
}

#[test]
fn mode_changes_keep_local_evidence_separate_from_direct_availability() -> Result<()> {
    let mut f = forum(0);
    let mut s = enable(&mut f)?;
    let items = comments(f.carrier.store.grant()?.unwrap(), 250);
    let ids = seed(&mut f.carrier, &items)?;
    configure(&mut f.reader, 250);
    f.carrier.store.keep_many(&ids[..248], Keep::Relay)?;
    let first = run(&mut f.carrier, &mut f.reader, f.scope, &mut s, 1)?;
    assert_eq!((first.mode, first.cost.bodies), (Mode::Compact, 248));

    f.carrier.keep(ids[248], Keep::Relay)?;
    let invalid = multi::visit(
        &mut f.carrier,
        &mut f.reader,
        f.scope,
        &mut s,
        2,
        |to_reader, b| {
            let mut data = b.to_vec();
            if to_reader && b.len() == 8 + 249 * 33 {
                data[8] ^= 1;
            }
            data
        },
    );
    assert_eq!(invalid.unwrap_err(), Error::Invalid);
    assert_eq!(retained(&f.reader)?, (0, 0, 0));
    assert_eq!(count_live(&f.reader), 248);
    let cold = run(&mut f.carrier, &mut f.reader, f.scope, &mut s, 3)?;
    assert_eq!(
        (cold.mode, cold.cost.bodies, cold.cost.ids),
        (Mode::Partitioned, 1, 249)
    );
    assert!(cold.cost.bytes < 10_000);
    assert_eq!(f.reader.sources(ids[0], 3), 0);
    assert_eq!(retained(&f.reader)?, (1, 1, 16_400));

    f.carrier.keep(ids[248], Keep::Private)?;
    let small = run(&mut f.carrier, &mut f.reader, f.scope, &mut s, 4)?;
    assert!(small.hit && small.mode == Mode::Compact);
    assert_eq!(f.reader.sources(ids[248], 4), 0);
    assert_eq!(count_live(&f.reader), 249);
    f.carrier.keep(ids[248], Keep::Relay)?;
    drop(f.reader);
    f.reader = node(&f.dir, READER);
    configure(&mut f.reader, 250);
    s.watch = Some(ids[248]);
    let again = run(&mut f.carrier, &mut f.reader, f.scope, &mut s, 5)?;
    assert!(again.hit);
    assert_eq!((again.cost.frames, again.cost.ids, s.lists()), (3, 0, 0));
    assert_eq!(f.reader.sources(ids[248], 5), 1);
    s.watch = Some(ids[249]);
    let private = run(&mut f.carrier, &mut f.reader, f.scope, &mut s, 6)?;
    assert_eq!(private.cost.frames, 1);
    assert_eq!(f.reader.sources(ids[248], 6), 0);
    s.watch = Some(ids[0]);
    f.writer.publish(&items[0])?;
    f.writer.publish(&items[0].control(WRITER))?;
    Directory::default().deletion(&mut f.carrier, &f.writer, f.scope, ids[0])?;
    let deletion = run(&mut f.carrier, &mut f.reader, f.scope, &mut s, 7)?;
    assert_eq!(
        (deletion.mode, deletion.cost.proofs, deletion.cost.bodies),
        (Mode::Partitioned, 1, 0)
    );
    assert!(f.reader.store.has(proof(ids[0]))?);
    assert!(f.reader.store.read(live(ids[0]))?.is_none());
    assert_eq!(f.reader.sources(ids[0], 7), 0);
    assert_eq!(retained(&f.reader)?, (1, 1, 16_400));
    f.reader
        .store
        .db
        .execute("UPDATE relay_sets SET check_sum=zeroblob(32)", [])?;
    let repaired = run(&mut f.carrier, &mut f.reader, f.scope, &mut s, 8)?;
    assert!(!repaired.hit);
    assert_eq!(
        (
            repaired.cost.ids,
            repaired.cost.bodies,
            repaired.cost.proofs
        ),
        (249, 0, 0)
    );
    assert!(run(&mut f.carrier, &mut f.reader, f.scope, &mut s, 9)?.hit);
    f.reader.keep(ids[1], Keep::Private)?;
    f.reader.clear_cache()?;
    assert_eq!(retained(&f.reader)?, (0, 0, 0));
    let refill = run(&mut f.carrier, &mut f.reader, f.scope, &mut s, 10)?;
    assert_eq!((refill.cost.bodies, refill.cost.proofs), (247, 0));
    f.author.publish(&f.post.control(AUTHOR))?;
    pull(&f.author, &mut f.carrier, POST, 11)?;
    let withdrawal = run(&mut f.carrier, &mut f.reader, f.scope, &mut s, 12)?;
    assert_eq!((withdrawal.mode, withdrawal.cost.proofs), (Mode::Inline, 1));
    assert!(f.reader.store.closed()?);
    assert_eq!(retained(&f.reader)?, (0, 0, 0));
    assert_eq!(
        run(&mut f.carrier, &mut f.reader, f.scope, &mut s, 13).unwrap_err(),
        Error::Denied
    );
    verify_counters(&f.reader)
}

#[test]
fn short_catalog_churn_is_bounded_without_writes_per_peer() -> Result<()> {
    let mut f = forum(40);
    let mut s = enable(&mut f)?;
    pull(&f.writer, &mut f.reader, f.scope, 0)?;
    let before = f.reader.store.db.total_changes();
    for (i, c) in f.comments.iter().enumerate() {
        f.carrier.keep(c.id(), Keep::Relay)?;
        let r = run(&mut f.carrier, &mut f.reader, f.scope, &mut s, i as u64)?;
        assert_eq!(r.cost.bodies, 0);
        assert_eq!(s.lists(), (i + 1).saturating_sub(multi::INLINE).min(32));
    }
    let ids: Vec<_> = f.comments.iter().map(Object::id).collect();
    f.carrier.store.keep_many(&ids, Keep::Private)?;
    let mut hits = 0;
    for id in ids {
        f.carrier.keep(id, Keep::Relay)?;
        let r = run(&mut f.carrier, &mut f.reader, f.scope, &mut s, 45)?;
        hits += usize::from(r.hit);
    }
    assert_eq!((hits, s.lists()), (32, 32));
    assert_eq!(f.reader.store.db.total_changes(), before);
    assert_eq!(retained(&f.reader)?, (0, 0, 0));
    Ok(())
}

fn supplier(f: &Forum, device: Device, items: &[Object]) -> Result<Node> {
    let mut n = joined(&f.dir, &f.author, device);
    let ids = seed(&mut n, items)?;
    n.store.keep_many(&ids, Keep::Relay)?;
    n.share(true);
    multi::install(&mut n)?;
    Ok(n)
}

#[test]
#[ignore = "40 overlapping catalogs, a duplicate and a reader restart"]
fn relay_multi_rotation() -> Result<()> {
    let mut f = forum(0);
    let mut s = enable(&mut f)?;
    let all = comments(f.reader.store.grant()?.unwrap(), 296);
    configure(&mut f.reader, 296);
    let mut previous = joined(&f.dir, &f.author, Device(5, 1));
    seed(&mut previous, &all)?;
    adaptive::install(&mut previous)?;
    let mut cold = [0usize; 3];
    for i in 0..40 {
        let items = [&all[..256], &all[256 + i..257 + i]].concat();
        let mut src = supplier(&f, Device(9, i as u8 + 1), &items)?;
        let first = run(&mut src, &mut f.reader, f.scope, &mut s, 1)?;
        assert_eq!(first.mode, Mode::Partitioned);
        assert_eq!(first.cost.bodies, if i == 0 { 257 } else { 1 });
        cold[0] += first.cost.bytes;
        cold[1] += first.cost.ids;
        cold[2] += first.cost.bodies;
        if i == 0 {
            let before = f.reader.store.db.total_changes();
            let mut same = supplier(&f, Device(8, 1), &items)?;
            let duplicate = run(&mut same, &mut f.reader, f.scope, &mut s, 2)?;
            assert!(duplicate.hit);
            assert_eq!(
                (
                    duplicate.cost.frames,
                    duplicate.cost.ids,
                    duplicate.cost.bodies
                ),
                (1, 0, 0)
            );
            assert_eq!(retained(&f.reader)?, (1, 1, 16_400));
            assert_eq!(f.reader.store.db.total_changes(), before);
            let id = items[0].id();
            assert_eq!(f.reader.sources(id, 2), 0);
            s.watch = Some(id);
            let observed = run(&mut same, &mut f.reader, f.scope, &mut s, 3)?;
            assert_eq!((observed.cost.frames, f.reader.sources(id, 3)), (3, 1));
            same.share(false);
            assert_eq!(
                run(&mut same, &mut f.reader, f.scope, &mut s, 4).unwrap_err(),
                Error::Denied
            );
            assert_eq!(f.reader.sources(id, 4), 0);
            s.watch = None;
            println!(
                "duplicate bytes={} with_watch={}",
                duplicate.cost.bytes, observed.cost.bytes
            );
        }
    }
    assert_eq!(cold[2], 296);
    assert_eq!(count_live(&f.reader), 296);
    assert_eq!(retained(&f.reader)?, (32, 4, 65_600));
    let path = file(&f, READER);
    let disk = checkpoint(&f.reader, &path);
    drop(f.reader);
    f.reader = node(&f.dir, READER);
    configure(&mut f.reader, 296);
    s = Session::default();
    let before = [
        previous.store.db.total_changes(),
        f.reader.store.db.total_changes(),
    ];
    let mut bytes = [0usize; 2];
    let mut ids = [0usize; 2];
    let mut hits = 0;
    for i in 1..=40 {
        let mut source = node(&f.dir, Device(9, i));
        source.share(true);
        let old = adaptive::visit(&mut source, &mut previous, f.scope, None, |_, b| b.to_vec())?;
        let current = run(&mut source, &mut f.reader, f.scope, &mut s, 5)?;
        assert_eq!(
            (old.bodies, current.cost.bodies, current.cost.indexed),
            (0, 0, 0)
        );
        hits += usize::from(current.hit);
        bytes[0] += old.bytes;
        bytes[1] += current.cost.bytes;
        ids[0] += old.ids;
        ids[1] += current.cost.ids;
    }
    let writes = [
        previous.store.db.total_changes() - before[0],
        f.reader.store.db.total_changes() - before[1],
    ];
    println!(
        "rotation=40 cold(bytes,ids,bodies)={cold:?} after_restart hits={hits} bytes(phase3,phase4)={bytes:?} ids={ids:?} row_changes={writes:?} db={disk}"
    );
    assert_eq!((hits, writes), (32, [40, 0]));
    assert!(bytes[1] < bytes[0] && ids[1] < ids[0]);
    assert_eq!(retained(&f.reader)?, (32, 4, 65_600));
    assert_eq!(checkpoint(&f.reader, &path), disk);
    verify_counters(&f.reader)
}

#[test]
#[ignore = "two matching 10k catalogs followed by changes at just one source"]
fn relay_multi_large() -> Result<()> {
    let mut f = forum(0);
    let mut s = enable(&mut f)?;
    let items = comments(f.reader.store.grant()?.unwrap(), 10_001);
    configure(&mut f.reader, 10_001);
    let mut a = supplier(&f, Device(7, 1), &items[..10_000])?;
    let mut b = supplier(&f, Device(8, 2), &items)?;
    let extra = items.last().unwrap().id();
    b.keep(extra, Keep::Private)?;
    let first = run(&mut a, &mut f.reader, f.scope, &mut s, 1)?;
    assert_eq!((first.cost.ids, first.cost.bodies), (10_000, 10_000));
    let same = run(&mut b, &mut f.reader, f.scope, &mut s, 2)?;
    assert!(same.hit);
    assert_eq!(
        (same.cost.ids, same.cost.bodies, same.cost.frames),
        (0, 0, 1)
    );
    b.keep(extra, Keep::Relay)?;
    let update = run(&mut b, &mut f.reader, f.scope, &mut s, 3)?;
    assert_eq!(update.cost.bodies, 1);
    assert!(update.cost.ids < 960 && update.cost.indexed < 960);
    assert!(run(&mut a, &mut f.reader, f.scope, &mut s, 4)?.hit);
    s.watch = Some(extra);
    let missing = run(&mut a, &mut f.reader, f.scope, &mut s, 5)?;
    assert!(missing.hit);
    assert_eq!(f.reader.sources(extra, 5), 0);
    let found = run(&mut b, &mut f.reader, f.scope, &mut s, 6)?;
    assert_eq!(f.reader.sources(extra, 6), 1);
    assert!(found.hit);
    assert!(f.reader.store.read(live(extra))?.is_some());
    assert_eq!(count_live(&f.reader), 10_001);
    println!(
        "large=10000 first_bytes={} turns={} second_bytes={} second_indexed={} extra_bytes={} extra_ids={} watched_bytes={}",
        first.cost.bytes,
        first.cost.turns,
        same.cost.bytes,
        same.cost.indexed,
        update.cost.bytes,
        update.cost.ids,
        found.cost.bytes
    );
    verify_counters(&f.reader)
}

#[test]
fn packed_pages_reject_incomplete_ranges_and_subdivide_hot_prefixes() -> Result<()> {
    let mut f = forum(0);
    let mut s = enable(&mut f)?;
    // Inventory-only fixture. Both profiles already have these synthetic
    // IDs, so no unsigned body is ever requested or admitted.
    for n in [&f.carrier, &f.reader] {
        n.store.db.execute_batch(
            "WITH RECURSIVE rows(n) AS (VALUES(0) UNION ALL SELECT n+1 FROM rows WHERE n<962)
             INSERT INTO objects(id,post,packet,authored)
             SELECT CAST((CASE n WHEN 0 THEN 'a' WHEN 962 THEN 'z' ELSE 'm' END)
                     || printf('%04d%027d',n,n) AS BLOB),0,x'',1 FROM rows;",
        )?;
    }
    // The first bounded reply contains only the one ID preceding the hot prefix.
    let mut damaged = false;
    let err = multi::visit(
        &mut f.carrier,
        &mut f.reader,
        f.scope,
        &mut s,
        0,
        |incoming, b| {
            let mut wire = b.to_vec();
            if incoming && b.len() == 2 + 8 + 32 {
                damaged = true;
                wire[41] ^= 1;
            }
            wire
        },
    )
    .unwrap_err();
    assert!(damaged);
    assert_eq!(err, Error::Invalid);
    assert_eq!(retained(&f.reader)?, (0, 0, 0));
    let fixed = run(&mut f.carrier, &mut f.reader, f.scope, &mut s, 1)?;
    assert!(fixed.cost.splits > 0);
    assert_eq!((fixed.cost.ids, fixed.cost.bodies), (963, 0));
    let warm = run(&mut f.carrier, &mut f.reader, f.scope, &mut s, 2)?;
    assert!(warm.hit);
    assert_eq!((warm.cost.frames, warm.cost.ids), (1, 0));
    Ok(())
}
