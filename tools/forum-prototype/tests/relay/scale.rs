//! Release-mode experiments opt in to large disposable SQLite profiles.
use super::*;
use exchange::{
    TURN,
    partitioned::{Checkpoint, Cost, Directory, visit},
};
use std::{
    path::{Path, PathBuf},
    time::Instant,
};

fn file(f: &Forum, device: Device) -> PathBuf {
    f.dir.path().join(format!("{}-{}.db", device.0, device.1))
}

fn checkpoint(n: &Node, path: &Path) -> u64 {
    let busy: i64 = n
        .store
        .db
        .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| r.get(0))
        .unwrap();
    assert_eq!(busy, 0);
    path.metadata().unwrap().len()
}

fn configure(n: &mut Node, count: u32) {
    n.store.slots = count + 4;
    n.store.pins = count + 1;
}

fn verify_counters(n: &Node) -> Result<()> {
    let ok: bool = n.store.db.query_row(
        "SELECT used=(SELECT count(*) FROM objects)+(SELECT count(*) FROM proofs WHERE NOT post)
         AND pinned=(SELECT count(*) FROM objects WHERE saved) FROM profile",
        [],
        |r| r.get(0),
    )?;
    assert!(ok);
    Ok(())
}

fn count_live(n: &Node) -> u32 {
    n.store
        .db
        .query_row("SELECT count(*) FROM objects WHERE NOT post", [], |r| {
            r.get(0)
        })
        .unwrap()
}

fn measure(
    label: &str,
    f: &mut Forum,
    index: &mut Directory,
    peer: &mut Checkpoint,
) -> Result<Cost> {
    let wal = file(f, READER).with_extension("db-wal");
    let before = f.reader.store.db.total_changes();
    let start = Instant::now();
    let c = visit(
        &f.carrier,
        &mut f.reader,
        f.scope,
        index,
        peer,
        Some(&wal),
        |_, b| b.to_vec(),
    )?;
    println!(
        "phase={label} us={} mutations={} {c:?}",
        start.elapsed().as_micros(),
        f.reader.store.db.total_changes() - before
    );
    assert!(c.max_frame <= FRAME && c.max_turn <= TURN);
    Ok(c)
}

fn seeded(count: u32, size: usize) -> Result<(Forum, Object)> {
    let mut f = forum(0);
    let grant = f.carrier.store.grant()?.unwrap();
    let src = file(&f, CARRIER);
    let wal = src.with_extension("db-wal");
    configure(&mut f.carrier, count);
    configure(&mut f.reader, count);
    let base = checkpoint(&f.carrier, &src);
    let mut high_wal = 0;
    let mut packet_bytes = 0;
    let mut first = None;
    let mut start = Instant::now();
    println!("case items={count} payload={size}");
    for from in (0..count).step_by(128) {
        let mut batch = Vec::new();
        for nonce in from..count.min(from + 128) {
            let mut body = vec![b'a'; size];
            body[..4].copy_from_slice(&nonce.to_le_bytes());
            let comment = Object::comment(TOPIC, grant, WRITER, nonce, None, &body);
            if first.is_none() {
                first = Some(comment.clone());
            }
            packet_bytes += encode(&comment).len();
            batch.push(comment);
        }
        f.carrier.store.apply(WRITER, &batch)?;
        let selected: Vec<_> = batch.iter().map(Object::id).collect();
        f.carrier.store.keep_many(&selected, Keep::Relay)?;
        high_wal = high_wal.max(wal.metadata().unwrap().len());
    }
    let seed_us = start.elapsed().as_micros();
    let first = first.unwrap();
    let bytes = checkpoint(&f.carrier, &src);
    verify_counters(&f.carrier)?;
    println!("seed us={seed_us} base={base} packets={packet_bytes} file={bytes} wal={high_wal}");
    drop(f.carrier);
    start = Instant::now();
    f.carrier = node(&f.dir, CARRIER);
    configure(&mut f.carrier, count);
    f.carrier.share(true);
    println!("source_open_us={}", start.elapsed().as_micros());
    Ok((f, first))
}

fn run(count: u32, size: usize) -> Result<()> {
    let (mut f, first) = seeded(count, size)?;
    let grant = f.carrier.store.grant()?.unwrap();
    let dst = file(&f, READER);
    let mut start;
    let mut index = Directory::default();
    let mut peer = Checkpoint::default();
    let full = measure("full", &mut f, &mut index, &mut peer)?;
    assert_eq!(
        (full.ids, full.bodies, full.indexed),
        (count as usize, count as usize, count as usize)
    );
    assert_eq!(count_live(&f.reader), count);
    let disk = checkpoint(&f.reader, &dst);
    println!("reader_file={disk}");
    let before = (
        f.carrier.store.db.total_changes(),
        f.reader.store.db.total_changes(),
    );
    let mut times = Vec::new();
    let mut summary = 0;
    for _ in 0..100 {
        start = Instant::now();
        let c = visit(
            &f.carrier,
            &mut f.reader,
            f.scope,
            &mut index,
            &mut peer,
            None,
            |_, b| b.to_vec(),
        )?;
        times.push(start.elapsed().as_nanos());
        assert_eq!(
            (
                c.frames, c.indexed, c.listed, c.ids, c.lookups, c.bodies, c.proofs
            ),
            (1, 0, 0, 0, 0, 0, 0)
        );
        summary = c.bytes;
    }
    times.sort();
    assert_eq!(
        before,
        (
            f.carrier.store.db.total_changes(),
            f.reader.store.db.total_changes()
        )
    );
    println!(
        "warm bytes={summary} p50_ns={} p95_ns={} mutations=0",
        times[49], times[94]
    );

    // A reader already holding every row still has to fit the original ID list.
    start = Instant::now();
    let flat = pull(&f.carrier, &mut f.reader, f.scope, 1);
    println!("flat us={} {flat:?}", start.elapsed().as_micros());
    if count >= 10_000 {
        assert_eq!(flat.unwrap_err(), Error::Full);
    } else {
        assert_eq!(flat?.bodies, 0);
    }
    let extra = Object::comment(TOPIC, grant, WRITER, count, None, &vec![b'z'; size]);
    f.carrier
        .store
        .apply(WRITER, std::slice::from_ref(&extra))?;
    // A private cache fill needs no publication. Rebuild here deliberately,
    // then measure just the user's change of consent.
    let cached = measure("cached", &mut f, &mut index, &mut peer)?;
    assert_eq!((cached.ids, cached.bodies), (0, 0));
    start = Instant::now();
    index.choose(&mut f.carrier, f.scope, extra.id(), Keep::Relay)?;
    println!("select_us={}", start.elapsed().as_micros());
    let added = measure("add", &mut f, &mut index, &mut peer)?;
    assert_eq!((added.bodies, added.proofs), (1, 0));
    assert!(added.indexed <= 960 && added.ids <= 960);
    assert!(f.reader.store.has(live(extra.id()))?);
    index.choose(&mut f.carrier, f.scope, extra.id(), Keep::Private)?;
    let stopped = measure("stop", &mut f, &mut index, &mut peer)?;
    assert_eq!((stopped.bodies, stopped.proofs), (0, 0));
    assert!(f.reader.store.has(live(extra.id()))?);

    f.writer.publish(&first)?;
    f.writer.publish(&first.control(WRITER))?;
    index.deletion(&mut f.carrier, &f.writer, f.scope, first.id())?;
    let deleted = measure("delete", &mut f, &mut index, &mut peer)?;
    assert_eq!((deleted.bodies, deleted.proofs), (0, 1));
    assert!(f.reader.store.read(live(first.id()))?.is_none());
    assert!(f.reader.store.read(proof(first.id()))?.is_some());
    drop(f.reader);
    start = Instant::now();
    f.reader = node(&f.dir, READER);
    configure(&mut f.reader, count);
    println!("reader_open_us={}", start.elapsed().as_micros());
    let recheck = measure("reopen", &mut f, &mut index, &mut peer)?;
    assert_eq!(
        (recheck.ids, recheck.bodies, recheck.proofs),
        (count as usize, 0, 0)
    );
    verify_counters(&f.reader)?;
    verify_counters(&f.carrier)?;
    Ok(())
}

#[test]
#[ignore = "large temporary WAL databases, run in release mode"]
fn relay_scale_matrix() -> Result<()> {
    for (count, size) in [(1_000, 256), (10_000, 256), (10_000, 4096), (100_000, 256)] {
        run(count, size)?;
    }
    Ok(())
}

#[path = "adaptive_tests.rs"]
mod adaptive_tests;

#[path = "multisource_tests.rs"]
mod multisource_tests;

fn sync(f: &mut Forum, index: &mut Directory, peer: &mut Checkpoint) -> Result<Cost> {
    visit(
        &f.carrier,
        &mut f.reader,
        f.scope,
        index,
        peer,
        None,
        |_, b| b.to_vec(),
    )
}

#[test]
fn partitioned_loopback_retains_only_selected_objects_and_repairs_eviction() -> Result<()> {
    let mut f = forum(8);
    let ids: Vec<_> = f.comments.iter().map(Object::id).collect();
    f.carrier.store.keep_many(&ids[..6], Keep::Relay)?;
    f.carrier.keep(ids[7], Keep::Private)?;
    f.carrier.share(true);
    let (mut index, mut peer) = (Directory::default(), Checkpoint::default());
    let mut stream = Vec::new();
    let c = visit(
        &f.carrier,
        &mut f.reader,
        f.scope,
        &mut index,
        &mut peer,
        None,
        loopback(&mut stream),
    )?;
    assert_eq!((c.bytes, c.ids, c.bodies), (stream.len(), 6, 6));
    for id in &ids[6..] {
        assert!(!stream.windows(32).any(|w| w == id));
        assert!(!f.reader.store.has(live(*id))?);
    }
    let before = f.reader.store.db.total_changes();
    let c = sync(&mut f, &mut index, &mut peer)?;
    assert_eq!((c.frames, c.indexed, c.ids, c.bodies), (1, 0, 0, 0));
    assert_eq!(f.reader.store.db.total_changes(), before);
    index.choose(&mut f.carrier, f.scope, ids[5], Keep::Private)?;
    index.choose(&mut f.carrier, f.scope, ids[7], Keep::Relay)?;
    assert_eq!(sync(&mut f, &mut index, &mut peer)?.bodies, 1);
    f.carrier.share(false);
    assert_eq!(
        sync(&mut f, &mut index, &mut peer).unwrap_err(),
        Error::Denied
    );
    f.carrier.share(true);
    assert_eq!(sync(&mut f, &mut index, &mut peer)?.bodies, 0);
    assert_eq!(f.reader.clear_cache()?, 8);
    let repaired = sync(&mut f, &mut index, &mut peer)?;
    assert_eq!((repaired.ids, repaired.bodies), (6, 6));
    assert!(f.reader.store.has(live(ids[7]))?);
    assert!(!f.reader.store.has(live(ids[5]))?);
    verify_counters(&f.reader)?;
    Ok(())
}

#[test]
fn interrupted_catalog_does_not_acknowledge_missing_rows_or_skip_replacements() -> Result<()> {
    let mut f = forum(12);
    let mut ids: Vec<_> = f.comments.iter().map(Object::id).collect();
    ids.sort();
    f.carrier.store.keep_many(&ids, Keep::Relay)?;
    f.carrier.share(true);
    let (mut index, mut peer) = (Directory::default(), Checkpoint::default());
    let mut interrupted = false;
    let result = visit(
        &f.carrier,
        &mut f.reader,
        f.scope,
        &mut index,
        &mut peer,
        None,
        |to_reader, b| {
            if !interrupted && to_reader && b.len() == 8200 {
                interrupted = true;
                let mut forged = b.to_vec();
                forged[10] ^= 1;
                forged
            } else {
                b.to_vec()
            }
        },
    );
    assert!(interrupted);
    assert_eq!(result.unwrap_err(), Error::Invalid);
    assert_eq!(count_live(&f.reader), 0);
    f.reader.store.slots = 4;
    assert_eq!(
        sync(&mut f, &mut index, &mut peer).unwrap_err(),
        Error::Full
    );
    let retained = count_live(&f.reader);
    assert!(retained > 0 && retained <= 3);
    f.reader.store.slots = 13;
    assert_eq!(
        sync(&mut f, &mut index, &mut peer)?.bodies,
        12 - retained as usize
    );

    let removed = f.comments.iter().find(|o| o.id() == ids[11]).unwrap();
    f.writer.publish(&removed.control(WRITER))?;
    index.deletion(&mut f.carrier, &f.writer, f.scope, ids[11])?;
    let c = sync(&mut f, &mut index, &mut peer)?;
    assert_eq!((c.proofs, c.bodies), (1, 0));
    assert!(f.reader.store.read(live(ids[11]))?.is_none());
    assert!(f.reader.store.read(proof(ids[11]))?.is_some());
    verify_counters(&f.carrier)?;
    verify_counters(&f.reader)?;
    Ok(())
}

#[test]
fn failed_selection_batch_rolls_back_counters_and_publication() -> Result<()> {
    let mut f = forum(3);
    let ids: Vec<_> = f.comments.iter().map(Object::id).collect();
    f.carrier.share(true);
    f.carrier.store.pins = 2;
    assert_eq!(
        f.carrier.store.keep_many(&ids, Keep::Relay),
        Err(Error::Full)
    );
    assert!(f.carrier.offers(f.scope)?.is_empty());
    verify_counters(&f.carrier)?;
    f.carrier.store.keep_many(&ids[1..], Keep::Relay)?;
    assert_eq!(f.carrier.offers(f.scope)?.len(), 2);
    verify_counters(&f.carrier)?;
    Ok(())
}

#[test]
fn partitioned_withdrawal_stops_pending_body_transfer() -> Result<()> {
    let (mut f, id) = selected();
    let (mut index, mut peer) = (Directory::default(), Checkpoint::default());
    f.author.publish(&f.post.control(AUTHOR))?;
    pull(&f.author, &mut f.carrier, POST, 1)?;
    let c = sync(&mut f, &mut index, &mut peer)?;
    assert_eq!((c.bodies, c.proofs), (0, 1));
    assert!(f.reader.store.closed()?);
    assert!(!f.reader.store.has(live(id))?);
    assert_eq!(
        sync(&mut f, &mut index, &mut peer).unwrap_err(),
        Error::Denied
    );
    verify_counters(&f.reader)?;
    Ok(())
}

#[test]
#[ignore = "1,000 disposable supplier profiles, run in release mode"]
fn relay_scale_fanout() -> Result<()> {
    let mut f = forum(1);
    let id = f.comments[0].id();
    let mut other = joined(&f.dir, &f.author, Device(5, 1));
    let mut progress = Checkpoint::default();
    let mut bytes = [0usize; 2];
    let mut bodies = [0usize; 2];
    let mut after_first = [0u64; 2];
    let mut disk = [0u64; 2];
    let paths = [file(&f, READER), file(&f, other.store.device)];
    for i in 0..1_000 {
        let dir = tempfile::tempdir().unwrap();
        let device = Device(10 + (i / 250) as u8, 1 + (i % 250) as u8);
        let mut source = joined(&dir, &f.author, device);
        pull(&f.writer, &mut source, f.scope, 0)?;
        source.keep(id, Keep::Relay)?;
        source.share(true);
        let flat = pull(&source, &mut f.reader, f.scope, 1)?;
        let split = visit(
            &source,
            &mut other,
            f.scope,
            &mut Directory::default(),
            &mut progress,
            None,
            |_, b| b.to_vec(),
        )?;
        bytes[0] += flat.bytes;
        bytes[1] += split.bytes;
        bodies[0] += flat.bodies;
        bodies[1] += split.bodies;
        let changes = [
            f.reader.store.db.total_changes(),
            other.store.db.total_changes(),
        ];
        if i == 0 {
            after_first = changes;
            disk = [
                checkpoint(&f.reader, &paths[0]),
                checkpoint(&other, &paths[1]),
            ];
        } else {
            assert_eq!(changes, after_first);
        }
    }
    assert_eq!(bodies, [1, 1]);
    assert_eq!(f.reader.sources(id, 1), 32);
    assert_eq!(f.reader.sources(id, 61), 0);
    for (i, reader) in [&f.reader, &other].into_iter().enumerate() {
        assert_eq!(count_live(reader), 1);
        assert_eq!(checkpoint(reader, &paths[i]), disk[i]);
    }
    println!(
        "1000 suppliers, flat then partitioned: bytes={bytes:?} bodies={bodies:?} reader_file={disk:?}"
    );
    Ok(())
}

#[test]
fn broken_turn_handoff_refetches_only_uncommitted_bodies() -> Result<()> {
    let mut f = forum(0);
    let grant = f.carrier.store.grant()?.unwrap();
    let objects: Vec<_> = (0..70)
        .map(|nonce| Object::comment(TOPIC, grant, WRITER, nonce, None, &[1; 4096]))
        .collect();
    f.carrier.store.apply(WRITER, &objects)?;
    f.carrier.store.keep_many(
        &objects.iter().map(Object::id).collect::<Vec<_>>(),
        Keep::Relay,
    )?;
    f.carrier.share(true);
    let (mut index, mut peer) = (Directory::default(), Checkpoint::default());
    let mut cut = false;
    let result = visit(
        &f.carrier,
        &mut f.reader,
        f.scope,
        &mut index,
        &mut peer,
        None,
        |to_reader, b| {
            if to_reader && decode::<exchange::Ticket>(b).is_ok() {
                cut = true;
                return Vec::new();
            }
            b.to_vec()
        },
    );
    assert!(cut);
    assert_eq!(result.unwrap_err(), Error::Invalid);
    let retained = count_live(&f.reader) as usize;
    assert!((1..70).contains(&retained));
    assert_eq!(sync(&mut f, &mut index, &mut peer)?.bodies, 70 - retained);
    assert_eq!(sync(&mut f, &mut index, &mut peer)?.frames, 1);
    verify_counters(&f.reader)?;
    Ok(())
}

#[test]
fn oversized_partition_cannot_claim_a_truncated_directory() -> Result<()> {
    let mut f = forum(0);
    f.carrier.share(true);
    let (mut index, mut peer) = (Directory::default(), Checkpoint::default());
    // Synthetic keys force one prefix over its limit. The sentinel must stop
    // publication before any packet is read, decoded or sent.
    f.carrier.store.db.execute_batch(
        "WITH RECURSIVE rows(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM rows WHERE n<961)
        INSERT INTO objects(id,post,packet,authored)
        SELECT CAST(printf('%032d',n) AS BLOB),0,x'',1 FROM rows;",
    )?;
    let mut emitted = 0;
    let e = visit(
        &f.carrier,
        &mut f.reader,
        f.scope,
        &mut index,
        &mut peer,
        None,
        |_, b| {
            emitted += b.len();
            b.to_vec()
        },
    );
    assert_eq!(e.unwrap_err(), Error::Full);
    assert_eq!(emitted, 0);
    assert_eq!(count_live(&f.reader), 0);
    Ok(())
}
