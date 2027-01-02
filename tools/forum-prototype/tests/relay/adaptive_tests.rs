use super::*;
use exchange::partitioned::adaptive::{install, visit as adaptive};

fn attach(f: &mut Forum) -> Result<()> {
    install(&mut f.carrier)?;
    install(&mut f.reader)
}

fn reboot(mut f: Forum, count: u32) -> Forum {
    drop((f.carrier, f.reader));
    f.carrier = node(&f.dir, CARRIER);
    f.reader = node(&f.dir, READER);
    configure(&mut f.carrier, count);
    configure(&mut f.reader, count);
    f.carrier.share(true);
    f
}

fn changes(f: &Forum) -> [u64; 2] {
    [
        f.carrier.store.db.total_changes(),
        f.reader.store.db.total_changes(),
    ]
}

fn run_visit(f: &mut Forum) -> Result<Cost> {
    adaptive(&mut f.carrier, &mut f.reader, f.scope, None, |_, b| {
        b.to_vec()
    })
}

fn sample(label: &str, f: &mut Forum) -> Result<Cost> {
    let before = changes(f);
    let wal = file(f, READER).with_extension("db-wal");
    let t = Instant::now();
    let cost = adaptive(
        &mut f.carrier,
        &mut f.reader,
        f.scope,
        Some(&wal),
        |_, b| b.to_vec(),
    )?;
    let elapsed = t.elapsed();
    let after = changes(f);
    println!(
        "phase={label} us={} source_changes={} reader_changes={} {cost:?}",
        elapsed.as_micros(),
        after[0] - before[0],
        after[1] - before[1]
    );
    assert!(cost.max_frame <= FRAME && cost.max_turn <= TURN);
    Ok(cost)
}

fn summary_only(label: &str, f: &mut Forum) -> Result<()> {
    let before = changes(f);
    let c = sample(label, f)?;
    assert_eq!(
        (
            c.frames, c.indexed, c.listed, c.ids, c.lookups, c.bodies, c.proofs
        ),
        (1, 0, 0, 0, 0, 0, 0)
    );
    assert_eq!(changes(f), before);
    Ok(())
}

#[test]
#[ignore = "100,000 signed objects in two SQLite profiles"]
fn relay_adaptive_restart_and_private_cache() -> Result<()> {
    let count = 100_000;
    let (mut f, first) = seeded(count, 256)?;
    let src = file(&f, CARRIER);
    let dst = file(&f, READER);
    let base = checkpoint(&f.carrier, &src);
    attach(&mut f)?;
    let full = sample("initial", &mut f)?;
    assert_eq!(full.ids, count as usize);
    assert_eq!(full.bodies, count as usize);
    let file_bytes = checkpoint(&f.carrier, &src);
    println!(
        "source_db={file_bytes} source_growth={} reader_db={}",
        file_bytes - base,
        checkpoint(&f.reader, &dst)
    );
    let start = Instant::now();
    f = reboot(f, count);
    println!("open_both_us={}", start.elapsed().as_micros());
    summary_only("restart_both", &mut f)?;
    let before = changes(&f);
    let mut times = Vec::new();
    for _ in 0..100 {
        let start = Instant::now();
        let c = run_visit(&mut f)?;
        times.push(start.elapsed().as_nanos());
        assert_eq!(
            (c.frames, c.ids, c.indexed, c.listed, c.lookups),
            (1, 0, 0, 0, 0)
        );
    }
    assert_eq!(before, changes(&f));
    times.sort();
    println!("warm p50_ns={} p95_ns={}", times[49], times[94]);

    let (mut index, mut old) = (Directory::default(), Checkpoint::default());
    let baseline = measure("v2_reopen", &mut f, &mut index, &mut old)?;
    assert_eq!((baseline.ids, baseline.bodies), (count as usize, 0));
    let grant = f.carrier.store.grant()?.unwrap();
    let new = Object::comment(TOPIC, grant, WRITER, count, None, &[b'z'; 256]);
    f.carrier.store.apply(WRITER, std::slice::from_ref(&new))?;
    summary_only("private_fill", &mut f)?;
    let rebuilt = measure("v2_private_fill", &mut f, &mut index, &mut old)?;
    assert_eq!(rebuilt.indexed, count as usize);
    f.carrier.keep(new.id(), Keep::Private)?;
    summary_only("private_save", &mut f)?;
    assert!(!f.reader.store.has(live(new.id()))?);
    f.carrier.keep(new.id(), Keep::Relay)?;
    f = reboot(f, count);
    let added = sample("reopened_after_selection", &mut f)?;
    assert_eq!((added.bodies, added.proofs), (1, 0));
    assert!(added.indexed <= 960 && added.ids <= 960);
    assert!(f.reader.store.has(live(new.id()))?);
    f.carrier.keep(new.id(), Keep::Private)?;
    let stopped = sample("stop", &mut f)?;
    assert!(stopped.indexed <= 960 && stopped.bodies == 0);
    f.carrier.keep(new.id(), Keep::Cache)?;
    assert!(f.carrier.clear_cache()? > 0);
    summary_only("private_eviction", &mut f)?;
    f.writer.publish(&first)?;
    f.writer.publish(&first.control(WRITER))?;
    index.deletion(&mut f.carrier, &f.writer, f.scope, first.id())?;
    let deleted = sample("delete", &mut f)?;
    assert_eq!((deleted.proofs, deleted.bodies), (1, 0));
    assert!(deleted.indexed <= 960);
    assert!(f.reader.store.read(live(first.id()))?.is_none());
    assert!(f.reader.store.read(proof(first.id()))?.is_some());
    f = reboot(f, count);
    summary_only("after_delete", &mut f)?;
    let old = measure(
        "v2_after_delete",
        &mut f,
        &mut Directory::default(),
        &mut Checkpoint::default(),
    )?;
    assert_eq!((old.ids, old.bodies, old.proofs), (count as usize, 0, 0));
    verify_counters(&f.reader)?;
    verify_counters(&f.carrier)?;
    Ok(())
}

#[test]
#[ignore = "skewed selection from a large stream of valid comments"]
fn relay_adaptive_hot_bucket() -> Result<()> {
    let mut f = forum(0);
    let grant = f.carrier.store.grant()?.unwrap();
    let mut hot = Vec::new();
    // Select by one public routing byte. Keep the original signed IDs intact.
    for nonce in 0..400_000 {
        let o = Object::comment(TOPIC, grant, WRITER, nonce, None, b"prefix workload");
        if o.id()[0] == 0x7a {
            hot.push(o);
        }
        if hot.len() == 1000 {
            break;
        }
    }
    assert_eq!(hot.len(), 1000);
    let ids: Vec<_> = hot.iter().map(Object::id).collect();
    configure(&mut f.carrier, 1000);
    configure(&mut f.reader, 1000);
    f.carrier.store.apply(WRITER, &hot)?;
    f.carrier.store.keep_many(&ids[..960], Keep::Relay)?;
    f.carrier.share(true);
    attach(&mut f)?;
    let c = sample("at_limit", &mut f)?;
    assert_eq!((c.max_leaf, c.splits, c.bodies), (960, 0, 960));
    f.carrier.keep(ids[960], Keep::Relay)?;
    assert_eq!(
        sync(
            &mut f,
            &mut Directory::default(),
            &mut Checkpoint::default()
        )
        .unwrap_err(),
        Error::Full
    );
    let c = sample("first_split", &mut f)?;
    assert_eq!((c.splits, c.ids, c.bodies), (1, 961, 1));
    f.carrier.store.keep_many(&ids[961..], Keep::Relay)?;
    let c = sample("skewed", &mut f)?;
    assert_eq!((c.splits, c.ids, c.bodies), (1, 1000, 39));
    assert!(c.max_leaf <= 960);
    assert_eq!(count_live(&f.reader), 1000);
    f = reboot(f, 1000);
    summary_only("split_reopen", &mut f)?;
    f.writer.publish(&hot[0])?;
    f.writer.publish(&hot[0].control(WRITER))?;
    Directory::default().deletion(&mut f.carrier, &f.writer, f.scope, ids[0])?;
    let c = sample("split_delete", &mut f)?;
    assert_eq!((c.splits, c.proofs, c.bodies), (2, 1, 0));
    assert!(f.reader.store.read(live(ids[0]))?.is_none());
    f.carrier.store.keep_many(&ids[960..], Keep::Private)?;
    let merged = sample("merged", &mut f)?;
    assert_eq!((merged.splits, merged.bodies, merged.proofs), (0, 0, 0));
    assert_eq!(count_live(&f.reader), 999);
    assert!(f.reader.store.read(proof(ids[0]))?.is_some());
    assert_eq!(f.carrier.offers(f.scope)?.len(), 960);
    summary_only("merge_reopen", &mut reboot(f, 1000))?;
    Ok(())
}

#[test]
fn durable_reader_rechecks_lost_evidence_and_requires_fresh_permission() -> Result<()> {
    let (mut f, id) = selected();
    attach(&mut f)?;
    let mut stream = Vec::new();
    let first = adaptive(
        &mut f.carrier,
        &mut f.reader,
        f.scope,
        None,
        loopback(&mut stream),
    )?;
    assert_eq!((first.bodies, first.bytes), (1, stream.len()));
    let (old, want) = f.carrier.start(&f.reader, f.scope)?;
    f = reboot(f, 4);
    assert_eq!(
        f.carrier.release(&f.reader, old, &want).unwrap_err(),
        Error::Stale
    );
    summary_only("fresh_session", &mut f)?;
    f.carrier.share(false);
    assert_eq!(run_visit(&mut f).unwrap_err(), Error::Denied);
    f.carrier.share(true);
    f.reader.clear_cache()?;
    assert!(f.reader.store.read(live(id))?.is_none());
    f = reboot(f, 4);
    let recovered = run_visit(&mut f)?;
    assert_eq!(
        (recovered.indexed, recovered.ids, recovered.bodies),
        (0, 1, 1)
    );
    assert!(f.reader.store.has(live(id))?);
    summary_only("repaired", &mut f)?;
    Ok(())
}

#[test]
fn stale_or_corrupt_summary_cannot_acknowledge_a_different_source() -> Result<()> {
    let (mut f, id) = selected();
    attach(&mut f)?;
    run_visit(&mut f)?;
    f.reader
        .store
        .db
        .execute("UPDATE relay_cache SET payload=x'00' WHERE slot=1", [])?;
    let checked = run_visit(&mut f)?;
    assert_eq!((checked.ids, checked.bodies), (1, 0));
    f.carrier
        .store
        .db
        .execute("UPDATE relay_cache SET seal=zeroblob(32) WHERE slot=0", [])?;
    let rebuilt = run_visit(&mut f)?;
    assert_eq!((rebuilt.indexed, rebuilt.ids), (1, 0));
    install(&mut f.writer)?;
    let next = adaptive(&mut f.writer, &mut f.reader, f.scope, None, |_, b| {
        b.to_vec()
    })?;
    assert_eq!((next.ids, next.bodies), (1, 0));
    assert!(f.reader.store.has(live(id))?);
    let slots: u32 =
        f.reader
            .store
            .db
            .query_row("SELECT count(*) FROM relay_cache WHERE slot=1", [], |r| {
                r.get(0)
            })?;
    assert_eq!(slots, 1);
    Ok(())
}

#[test]
fn failures_do_not_consume_dirty_prefixes_or_publish_incomplete_coverage() -> Result<()> {
    let mut f = forum(4);
    f.carrier.share(true);
    attach(&mut f)?;
    run_visit(&mut f)?;
    let ids: Vec<_> = f.comments.iter().map(Object::id).collect();
    f.carrier.store.pins = 2;
    assert_eq!(
        f.carrier.store.keep_many(&ids, Keep::Relay),
        Err(Error::Full)
    );
    summary_only("rolled_back_selection", &mut f)?;
    f.carrier.store.pins = 4;
    f.carrier.store.keep_many(&ids, Keep::Relay)?;
    f.carrier.store.db.execute_batch(
        "CREATE TEMP TRIGGER stop_clear BEFORE DELETE ON relay_dirty
         BEGIN SELECT RAISE(ABORT,'index update failed'); END;",
    )?;
    assert_eq!(run_visit(&mut f).unwrap_err(), Error::Database);
    assert_eq!(count_live(&f.reader), 0);
    f.carrier
        .store
        .db
        .execute_batch("DROP TRIGGER stop_clear")?;
    f.reader.store.slots = 3;
    assert_eq!(run_visit(&mut f).unwrap_err(), Error::Full);
    let retained = count_live(&f.reader);
    assert!(retained > 0 && retained < 4);
    f = reboot(f, 4);
    f.reader.store.db.execute_batch(
        "CREATE TEMP TRIGGER stop_save BEFORE INSERT ON relay_cache WHEN new.slot=1
         BEGIN SELECT RAISE(ABORT,'receipt update failed'); END;",
    )?;
    assert_eq!(run_visit(&mut f).unwrap_err(), Error::Database);
    assert_eq!(count_live(&f.reader), 4);
    f = reboot(f, 4);
    let retry = run_visit(&mut f)?;
    assert_eq!((retry.indexed, retry.ids, retry.bodies), (0, 4, 0));
    summary_only("clean_retry", &mut f)?;
    Ok(())
}

#[test]
fn source_invalidation_tracks_public_visibility_and_terminal_evidence() -> Result<()> {
    let mut f = forum(3);
    let (a, b, c) = (f.comments[0].id(), f.comments[1].id(), f.comments[2].id());
    f.carrier.keep(a, Keep::Relay)?;
    f.carrier.share(true);
    attach(&mut f)?;
    assert_eq!(run_visit(&mut f)?.bodies, 1);
    f.carrier.keep(b, Keep::Private)?;
    f.carrier.clear_cache()?;
    summary_only("no_public_change", &mut f)?;
    assert!(!f.carrier.store.has(live(c))?);
    f.carrier.keep(a, Keep::Private)?;
    f.carrier.keep(b, Keep::Relay)?;
    f = reboot(f, 4);
    let swapped = run_visit(&mut f)?;
    assert_eq!((swapped.ids, swapped.bodies), (1, 1));
    assert!(f.reader.store.has(live(a))? && f.reader.store.has(live(b))?);
    f.writer.publish(&f.comments[1].control(WRITER))?;
    Directory::default().deletion(&mut f.carrier, &f.writer, f.scope, b)?;
    f = reboot(f, 4);
    let proof_only = run_visit(&mut f)?;
    assert_eq!((proof_only.proofs, proof_only.bodies), (1, 0));
    assert!(f.reader.store.read(live(b))?.is_none());
    assert!(f.reader.store.read(proof(b))?.is_some());
    summary_only("after_proof", &mut f)?;
    Ok(())
}

#[test]
fn source_withdrawal_invalidates_all_prefixes_and_closes_a_reopened_reader() -> Result<()> {
    let (mut f, _) = selected();
    attach(&mut f)?;
    run_visit(&mut f)?;
    f.author.publish(&f.post.control(AUTHOR))?;
    pull(&f.author, &mut f.carrier, POST, 1)?;
    f = reboot(f, 4);
    let c = run_visit(&mut f)?;
    assert_eq!((c.bodies, c.proofs), (0, 1));
    assert!(f.reader.store.closed()?);
    assert_eq!(run_visit(&mut f).unwrap_err(), Error::Denied);
    Ok(())
}

#[test]
fn known_replacements_survive_pressure_before_unseen_proofs() -> Result<()> {
    let mut f = forum(8);
    let mut ids: Vec<_> = f.comments.iter().map(Object::id).collect();
    ids.sort();
    let last = *ids.last().unwrap();
    f.carrier.keep(last, Keep::Relay)?;
    f.carrier.share(true);
    attach(&mut f)?;
    run_visit(&mut f)?;
    f.reader.store.slots = 2;
    for comment in &f.comments {
        f.writer.publish(&comment.control(WRITER))?;
    }
    install(&mut f.writer)?;
    let err = adaptive(&mut f.writer, &mut f.reader, f.scope, None, |_, b| {
        b.to_vec()
    })
    .unwrap_err();
    assert_eq!(err, Error::Full);
    assert!(f.reader.store.read(live(last))?.is_none());
    assert!(f.reader.store.read(proof(last))?.is_some());
    f = reboot(f, 8);
    let retry = adaptive(&mut f.writer, &mut f.reader, f.scope, None, |_, b| {
        b.to_vec()
    })?;
    assert_eq!((retry.proofs, retry.bodies), (7, 0));
    verify_counters(&f.reader)?;
    Ok(())
}

#[test]
fn repeated_subdivision_is_complete_even_with_long_shared_prefixes() -> Result<()> {
    let mut f = forum(0);
    f.carrier.share(true);
    attach(&mut f)?;
    // Synthetic IDs isolate range traversal. Both sides already hold the
    // fixture rows, so no synthetic packet can pass a signed admission path.
    for node in [&f.carrier, &f.reader] {
        node.store.db.execute_batch(
            "WITH RECURSIVE rows(n) AS (VALUES(0) UNION ALL SELECT n+1 FROM rows WHERE n<999)
             INSERT INTO objects(id,post,packet,authored)
             SELECT CAST(printf('%.8d',0) || printf('%024d',n) AS BLOB),0,x'',1 FROM rows;",
        )?;
    }
    let c = run_visit(&mut f)?;
    assert_eq!((c.ids, c.lookups, c.bodies), (1000, 1000, 0));
    assert!(c.splits > 50 && c.max_leaf <= 960 && c.max_frame <= FRAME);
    assert!(c.listed <= c.indexed + c.ids, "{c:?}");
    summary_only("deep_reopen", &mut reboot(f, 1000))?;
    Ok(())
}
