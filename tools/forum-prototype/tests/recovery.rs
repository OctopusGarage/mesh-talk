//! One discussion and one account, with two pre-authorized test devices.
mod common;
use common::*;
use ed25519_dalek::Signer;
use rusqlite::{Connection, OptionalExtension, params};
use std::{collections::BTreeSet, path::Path, process::Command};
use tempfile::tempdir;

fn open(path: &Path) -> Connection {
    let db = Connection::open(path).unwrap();
    db.execute_batch(
        "PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL;
    CREATE TABLE IF NOT EXISTS ops(id BLOB UNIQUE,body BLOB NOT NULL);
    CREATE TABLE IF NOT EXISTS pending(intent TEXT PRIMARY KEY,id BLOB UNIQUE);
    CREATE TABLE IF NOT EXISTS idx(generation BLOB);
    INSERT INTO idx SELECT randomblob(16) WHERE NOT EXISTS(SELECT 1 FROM idx);",
    )
    .unwrap();
    db
}
fn history(db: &Connection) -> Vec<Op> {
    db.prepare("SELECT id,body FROM ops ORDER BY rowid")
        .unwrap()
        .query_map([], |r| {
            Ok(Op {
                id: r.get(0)?,
                body: r.get(1)?,
            })
        })
        .unwrap()
        .map(Result::unwrap)
        .collect()
}
fn heads(db: &Connection) -> BTreeSet<Id> {
    let mut h = BTreeSet::new();
    for op in history(db) {
        assert!(op.verify());
        for p in op.parents() {
            h.remove(&p);
        }
        h.insert(op.id);
    }
    h
}
fn liked(db: &Connection) -> bool {
    let h = heads(db);
    !h.is_empty()
        && history(db)
            .iter()
            .filter(|op| h.contains(&op.id))
            .all(|op| op.body[2] == 1)
}
fn admit(db: &Connection, op: &Op, cap: usize) -> Result<(), &'static str> {
    if !op.verify() {
        return Err("invalid");
    }
    let all = history(db);
    if all.iter().any(|a| a.id == op.id) {
        return Ok(());
    }
    if op.parents().any(|p| !all.iter().any(|a| a.id == p)) {
        return Err("missing");
    }
    if all.len() + usize::from(op.body[2]) >= cap {
        return Err("full");
    }
    db.execute("INSERT INTO ops VALUES(?1,?2)", params![op.id, op.body])
        .unwrap();
    Ok(())
}
fn act(
    db: &mut Connection,
    device: u8,
    intent: &str,
    on: bool,
    cap: usize,
    crash: &str,
) -> Result<Id, &'static str> {
    let tx = db.transaction().unwrap();
    if let Some(id) = tx
        .query_row("SELECT id FROM pending WHERE intent=?1", [intent], |r| {
            r.get::<_, Id>(0)
        })
        .optional()
        .unwrap()
    {
        return Ok(id);
    }
    let nonce: Vec<u8> = tx
        .query_row("SELECT randomblob(16)", [], |r| r.get(0))
        .unwrap();
    let mut body = vec![42, device, on as u8];
    body.extend(nonce);
    body.extend(heads(&tx).into_iter().flatten());
    let id = key(device).sign(&body).to_bytes();
    admit(&tx, &Op { id, body }, cap)?;
    tx.execute("INSERT INTO pending VALUES(?1,?2)", params![intent, id])
        .unwrap();
    if crash == "before" {
        std::process::exit(71)
    }
    tx.commit().unwrap();
    if crash == "after" {
        std::process::exit(72)
    }
    Ok(id)
}
fn write(db: &mut Connection, intent: &str, on: bool) -> Id {
    act(db, 1, intent, on, 64, "").unwrap()
}
fn cursor(db: &Connection) -> (Vec<u8>, i64) {
    db.query_row(
        "SELECT generation,(SELECT count(*) FROM ops) FROM idx",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
    .unwrap()
}
fn reconcile(a: &Connection, b: &Connection) {
    if cursor(a) != cursor(b) || heads(a) != heads(b) {
        for (src, dst) in [(a, b), (b, a)] {
            for op in history(src) {
                admit(dst, &op, 64).unwrap()
            }
        }
    }
    assert_eq!(heads(a), heads(b));
}

#[test]
fn r01_restart() {
    let dir = tempdir().unwrap();
    let p = dir.path().join("db");
    let id = write(&mut open(&p), "first", true);
    let db = open(&p);
    assert!(liked(&db));
    assert!(heads(&db).contains(&id));
}

#[test]
fn r02_r03_crash() {
    if let Ok(point) = std::env::var("FORUM_TEST_CRASH") {
        let mut db = open(Path::new(&std::env::var_os("FORUM_FIXTURE").unwrap()));
        act(&mut db, 1, "retry", true, 64, &point).unwrap();
        panic!("missing crash")
    }
    let dir = tempdir().unwrap();
    for (point, code, count) in [("before", 71, 0), ("after", 72, 1)] {
        let p = dir.path().join(point);
        let status = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "r02_r03_crash"])
            .env("FORUM_TEST_CRASH", point)
            .env("FORUM_FIXTURE", &p)
            .status()
            .unwrap();
        assert_eq!(status.code(), Some(code));
        let mut db = open(&p);
        let old = history(&db);
        assert_eq!(old.len(), count);
        assert_eq!(
            db.query_row("SELECT count(*) FROM pending", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            count as i64
        );
        let id = write(&mut db, "retry", true);
        if count == 1 {
            assert_eq!(id, old[0].id)
        }
        assert_eq!(history(&db).len(), 1);
        assert!(liked(&db));
    }
}

#[test]
fn r04_r05_new_device_and_old_device() {
    let dir = tempdir().unwrap();
    let mut old = open(&dir.path().join("old"));
    let mut new = open(&dir.path().join("new"));
    write(&mut old, "first", true);
    write(&mut old, "cancel", false);
    act(&mut new, 2, "offline", true, 64, "").unwrap();
    reconcile(&old, &new);
    assert!(!liked(&new));
    assert_eq!(heads(&old).len(), 2);
    act(&mut new, 2, "confirmed", true, 64, "").unwrap();
    reconcile(&new, &old);
    assert!(liked(&old));
}

#[test]
fn r06_r07_r09_r10_cloned_database() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("base");
    let clone = dir.path().join("clone");
    write(&mut open(&path), "initial", true);
    // Last connection closed before copying this disposable fixture.
    std::fs::copy(&path, &clone).unwrap();
    let mut a = open(&path);
    let mut b = open(&clone);
    std::thread::scope(|scope| {
        scope.spawn(|| write(&mut a, "cancel", false));
        scope.spawn(|| write(&mut b, "like", true));
    });
    assert_eq!(cursor(&a), cursor(&b));
    assert_ne!(heads(&a), heads(&b));
    reconcile(&a, &b);
    assert_eq!(heads(&a).len(), 2);
    assert!(!liked(&b));
    let old = heads(&b);
    b.execute("DROP TABLE idx", []).unwrap();
    drop(b);
    let mut b = open(&clone);
    assert_ne!(cursor(&a), cursor(&b));
    assert_eq!(heads(&b), old);
    write(&mut b, "reviewed", true);
    reconcile(&b, &a);
    assert!(liked(&a));
}

#[test]
fn r06_delayed_branch_and_invalid_input() {
    let dir = tempdir().unwrap();
    let mut a = open(&dir.path().join("a"));
    let b = open(&dir.path().join("b"));
    write(&mut a, "initial", true);
    write(&mut a, "cancel", false);
    let mut ops = history(&a);
    assert_eq!(admit(&b, &ops[1], 64), Err("missing"));
    reconcile(&a, &b);
    assert!(!liked(&b));
    ops[0].body[2] = 0;
    assert_eq!(admit(&b, &ops[0], 64), Err("invalid"));
}

#[test]
fn r14_reserved_slot() {
    let dir = tempdir().unwrap();
    let mut db = open(&dir.path().join("db"));
    act(&mut db, 1, "first", true, 2, "").unwrap();
    assert_eq!(act(&mut db, 1, "extra", true, 2, ""), Err("full"));
    act(&mut db, 1, "cancel", false, 2, "").unwrap();
    assert_eq!(act(&mut db, 1, "overflow", false, 2, ""), Err("full"));
    assert!(!liked(&db));
    assert_eq!(history(&db).len(), 2);
    act(&mut db, 1, "extra", true, 4, "").unwrap();
    assert!(liked(&db));
}

#[test]
fn r06_restored_copy_outpaces_delayed_cancellation() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("active");
    let snapshot = dir.path().join("snapshot");
    write(&mut open(&path), "initial", true);
    std::fs::copy(&path, &snapshot).unwrap();
    let mut original = open(&path);
    write(&mut original, "cancel", false);
    let carrier = open(&dir.path().join("carrier"));
    reconcile(&original, &carrier);
    drop(original);
    let mut restored = open(&snapshot);
    write(&mut restored, "another", false);
    write(&mut restored, "re-like", true);
    assert!(cursor(&restored).1 > cursor(&carrier).1);
    reconcile(&carrier, &restored);
    assert_eq!(heads(&restored).len(), 2);
    assert!(!liked(&restored));
    write(&mut restored, "after-review", true);
    reconcile(&restored, &carrier);
    assert!(liked(&carrier));
}
