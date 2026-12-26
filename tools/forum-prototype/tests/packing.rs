//! Lossless local encoding. Never send positional references to another replica.
mod common;
use common::*;
use ed25519_dalek::{Signer, SigningKey};
use rusqlite::{Connection, params};
use std::{path::Path, time::Instant};

fn open(path: &Path) -> Connection {
    let db = Connection::open(path).unwrap();
    db.execute_batch(
        "PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL;
        PRAGMA cache_size=-8192; PRAGMA wal_autocheckpoint=1000;",
    )
    .unwrap();
    db
}
fn create(db: &Connection) {
    db.execute_batch(
        "CREATE TABLE raw(pos INTEGER PRIMARY KEY,id BLOB UNIQUE NOT NULL,body BLOB NOT NULL)",
    )
    .unwrap();
}
fn event(key: &SigningKey, i: u64, on: bool, parents: &[Id]) -> Op {
    let mut body = vec![42, 1, u8::from(on)];
    body.extend(u128::from(i).to_le_bytes());
    for p in parents {
        body.extend(p);
    }
    Op {
        id: key.sign(&body).to_bytes(),
        body,
    }
}
fn read(db: &Connection, packed: bool, pos: i64) -> Op {
    let sql = if packed {
        "SELECT p.id,p.body,p.linked,q.id FROM packed p LEFT JOIN packed q ON q.pos=p.pos-1 WHERE p.pos=?1"
    } else {
        "SELECT id,body,0,NULL FROM raw WHERE pos=?1"
    };
    db.query_row(sql, [pos], |r| {
        let mut op = Op {
            id: r.get(0)?,
            body: r.get(1)?,
        };
        if r.get::<_, bool>(2)? {
            op.body.extend(r.get::<_, Id>(3)?);
        }
        Ok(op)
    })
    .unwrap()
}
// The source is already admitted. Reconstruct, compare and verify before retiring it.
fn pack(db: &mut Connection, abort: bool) -> Result<(), &'static str> {
    let tx = db.transaction().unwrap();
    tx.execute_batch(
        "CREATE TABLE packed(pos INTEGER PRIMARY KEY,id BLOB UNIQUE NOT NULL,
        body BLOB NOT NULL,linked INTEGER NOT NULL CHECK(linked IN (0,1)));
        INSERT INTO packed
        SELECT p.pos,p.id,CASE WHEN length(p.body)=83 AND substr(p.body,20)=q.id
        THEN substr(p.body,1,19) ELSE p.body END,
        COALESCE(length(p.body)=83 AND substr(p.body,20)=q.id,0)
        FROM raw p LEFT JOIN raw q ON q.pos=p.pos-1 ORDER BY p.pos;",
    )
    .unwrap();
    {
        let mut stmt=tx.prepare("SELECT p.pos,p.id,p.body,p.linked,r.id,r.body FROM packed p JOIN raw r USING(pos) ORDER BY p.pos").unwrap();
        let mut rows = stmt.query([]).unwrap();
        let mut prev = None;
        let mut count = 0i64;
        while let Some(r) = rows.next().unwrap() {
            count += 1;
            let mut op = Op {
                id: r.get(1).unwrap(),
                body: r.get(2).unwrap(),
            };
            if r.get::<_, bool>(3).unwrap() {
                let (pos, id): (i64, Id) = prev.ok_or("no predecessor")?;
                if r.get::<_, i64>(0).unwrap() != pos + 1 {
                    return Err("gap");
                }
                op.body.extend(id);
            }
            if op.id != r.get::<_, Id>(4).unwrap()
                || op.body != r.get::<_, Vec<u8>>(5).unwrap()
                || !op.verify()
            {
                return Err("invalid");
            }
            prev = Some((r.get::<_, i64>(0).unwrap(), op.id));
        }
        if count
            != tx
                .query_row("SELECT count(*) FROM raw", [], |r| r.get::<_, i64>(0))
                .unwrap()
        {
            return Err("missing");
        }
    }
    tx.execute_batch("DROP TABLE raw").unwrap();
    if abort {
        return Err("interrupted");
    }
    tx.commit().unwrap();
    Ok(())
}
fn size(path: &Path, label: &str, t: Instant) {
    let wal = path.with_extension("db-wal");
    eprintln!(
        "{label}: {:?} db={} wal={}",
        t.elapsed(),
        path.metadata().unwrap().len(),
        wal.metadata().map_or(0, |m| m.len())
    );
}
fn checkpoint(db: &Connection) {
    let busy: i64 = db
        .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| r.get(0))
        .unwrap();
    assert_eq!(busy, 0);
}
fn run(n: u64) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("graph.db");
    let mut db = open(&path);
    create(&db);
    let key = key(1);
    let start = Instant::now();
    let mut last = None;
    let mut max_wal = 0;
    for first in (0..n).step_by(1000) {
        let tx = db.transaction().unwrap();
        {
            let mut insert = tx
                .prepare("INSERT INTO raw(id,body) VALUES(?1,?2)")
                .unwrap();
            for i in first..(first + 1000).min(n) {
                let op = event(&key, i, i % 2 == 0, last.as_slice());
                insert.execute(params![op.id, op.body]).unwrap();
                last = Some(op.id);
            }
        }
        tx.commit().unwrap();
        max_wal = max_wal.max(path.with_extension("db-wal").metadata().unwrap().len());
    }
    checkpoint(&db);
    eprintln!("rows={n} maximum sampled ingest WAL={max_wal}");
    size(&path, "ingest", start);
    let t = Instant::now();
    pack(&mut db, false).unwrap();
    size(&path, "verified pack commit", t);
    checkpoint(&db);
    let t = Instant::now();
    db.execute_batch("VACUUM").unwrap();
    size(&path, "vacuum commit", t);
    checkpoint(&db);
    size(&path, "reclaimed", t);
    drop(db);
    let t = Instant::now();
    let db = open(&path);
    let tip = read(&db, true, n as i64);
    assert_eq!(Some(tip.id), last);
    assert!(tip.verify());
    size(&path, "reopen + verify tip", t);
    assert_eq!(
        db.query_row("SELECT count(*) FROM packed", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        n as i64
    );
    for pos in [1, n / 2, n - 1, n] {
        let op = read(&db, true, pos as i64);
        assert!(op.verify());
        assert_eq!(
            db.query_row("SELECT pos FROM packed WHERE id=?1", [op.id], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            pos as i64
        );
    }
}

#[test]
fn small_roundtrip() {
    run(12)
}
#[test]
#[ignore = "one million signed SQLite rows, run in release mode"]
fn million_signed() {
    run(1_000_000)
}

use std::collections::{BTreeMap, BTreeSet};

// A local projection can forget superseded bodies if it remembers every admitted ID.
// Never accept a retired ID from another replica as proof of a missing predecessor.
#[derive(Default)]
struct Projection {
    seen: BTreeSet<Id>,
    live: BTreeMap<Id, Op>,
}
impl Projection {
    fn accept(&mut self, op: &Op) -> Result<(), &'static str> {
        if !op.verify() {
            return Err("invalid");
        }
        self.accept_verified(op)
    }
    fn accept_verified(&mut self, op: &Op) -> Result<(), &'static str> {
        if self.seen.contains(&op.id) {
            return Ok(());
        }
        if !op.parents().all(|p| self.seen.contains(&p)) {
            return Err("missing");
        }
        for parent in op.parents() {
            self.live.remove(&parent);
        }
        self.seen.insert(op.id);
        self.live.insert(op.id, op.clone());
        Ok(())
    }
    fn check(&self, full: &[&Op]) {
        let covered: BTreeSet<_> = full.iter().flat_map(|op| op.parents()).collect();
        let expected: BTreeMap<_, _> = full
            .iter()
            .filter(|op| !covered.contains(&op.id))
            .map(|op| (op.id, op.body[2]))
            .collect();
        assert_eq!(
            expected,
            self.live.iter().map(|(id, op)| (*id, op.body[2])).collect()
        );
    }
}
fn insert(db: &Connection, op: &Op) {
    db.execute(
        "INSERT INTO raw(id,body) VALUES(?1,?2)",
        params![op.id, op.body],
    )
    .unwrap();
}
#[test]
fn fork_merge_replay_and_new_replica() {
    let key = key(1);
    let root = event(&key, 0, true, &[]);
    let cancel = event(&key, 1, false, &[root.id]);
    let stale = event(&key, 2, true, &[root.id]);
    let reviewed = event(&key, 3, true, &[cancel.id, stale.id]);
    let delayed = event(&key, 4, false, &[root.id]);
    let ops = [&root, &cancel, &stale, &reviewed];
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("fork.db");
    let mut db = open(&path);
    create(&db);
    for op in ops {
        insert(&db, op)
    }
    pack(&mut db, false).unwrap();
    drop(db);
    let db = open(&path);
    let mut peer = Projection::default();
    for (i, expected) in ops.iter().enumerate() {
        let restored = read(&db, true, i as i64 + 1);
        assert_eq!(restored.body, expected.body);
        peer.accept(&restored).unwrap();
        peer.check(&ops[..=i]);
    }
    // A heads-only export fails to bootstrap a fresh peer.
    let mut empty = Projection::default();
    assert_eq!(empty.accept(&peer.live[&reviewed.id]), Err("missing"));
    for op in ops.into_iter().rev() {
        peer.accept(op).unwrap();
        peer.check(&ops);
    }
    peer.accept(&delayed).unwrap();
    peer.check(&[&root, &cancel, &stale, &reviewed, &delayed]);
    assert!(peer.live.values().any(|op| op.body[2] == 0));
}
#[test]
fn failed_pack_preserves_source() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("failure.db");
    let mut db = open(&path);
    create(&db);
    let root = event(&key(1), 1, true, &[]);
    insert(&db, &root);
    assert_eq!(pack(&mut db, true), Err("interrupted"));
    drop(db);
    let mut db = open(&path);
    assert_eq!(read(&db, false, 1).id, root.id);
    let mut corrupt = event(&key(1), 2, false, &[root.id]);
    corrupt.body[2] = 1;
    insert(&db, &corrupt);
    assert_eq!(pack(&mut db, false), Err("invalid"));
    assert_eq!(read(&db, false, 2).body, corrupt.body);
}

#[test]
fn every_four_event_graph_and_delivery_order() {
    // Generate every subset of earlier operations as parents; include redundant edges.
    let k = key(1);
    let mut checked = 0;
    for edges in 0u32..64 {
        let mut ops = Vec::<Op>::new();
        for i in 0..4 {
            let offset = i * (i - 1) / 2;
            let parents: Vec<_> = (0..i)
                .filter(|j| edges & (1 << (offset + j)) != 0)
                .map(|j| ops[j as usize].id)
                .collect();
            ops.push(event(&k, i as u64, i % 2 == 0, &parents));
        }
        let mut db = Connection::open_in_memory().unwrap();
        create(&db);
        for op in &ops {
            insert(&db, op);
        }
        pack(&mut db, false).unwrap();
        let decoded: Vec<_> = (1..=4).map(|pos| read(&db, true, pos)).collect();
        for (raw, restored) in ops.iter().zip(&decoded) {
            assert_eq!(raw.id, restored.id);
            assert_eq!(raw.body, restored.body);
            assert!(restored.verify());
        }
        for a in 0..4 {
            for b in 0..4 {
                for c in 0..4 {
                    if a == b || b == c || a == c {
                        continue;
                    }
                    let order = [a, b, c, 6 - a - b - c];
                    let mut replica = Projection::default();
                    let mut full = Vec::new();
                    // Retry missing parents until the bounded graph drains.
                    for _ in 0..4 {
                        for i in order {
                            let op = &decoded[i];
                            if replica.seen.contains(&op.id) {
                                continue;
                            }
                            match replica.accept_verified(op) {
                                Ok(()) => {
                                    full.push(&ops[i]);
                                    replica.check(&full);
                                }
                                Err("missing") => {}
                                other => panic!("{other:?}"),
                            }
                        }
                    }
                    assert_eq!(full.len(), 4);
                    checked += 1;
                }
            }
        }
    }
    assert_eq!(checked, 1536);
}
