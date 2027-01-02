//! Unsigned comparison model. Each writer has a serial, gap-free history.
use rusqlite::Connection;
use tempfile::tempdir;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct State {
    writer: usize,
    version: [u64; 2],
    liked: bool,
}
impl State {
    fn dominates(self, other: Self) -> bool {
        self.version != other.version
            && self.version.iter().zip(other.version).all(|(x, y)| *x >= y)
    }
}
#[derive(Default)]
struct Replica {
    heads: Vec<State>,
    conflict: bool,
}
impl Replica {
    fn receive(&mut self, new: State) {
        if self.conflict || self.heads.contains(&new) {
            return;
        }
        if self
            .heads
            .iter()
            .any(|h| h.writer == new.writer && h.version[new.writer] == new.version[new.writer])
        {
            self.conflict = true;
            return;
        }
        if self.heads.iter().any(|h| h.dominates(new)) {
            return;
        }
        self.heads.retain(|h| !new.dominates(*h));
        self.heads.push(new);
    }
    fn vote(&self) -> Option<bool> {
        (!self.conflict && !self.heads.is_empty()).then(|| self.heads.iter().all(|s| s.liked))
    }
}

#[test]
fn r08_detectable_fork() {
    let mut r = Replica::default();
    let a = State {
        writer: 0,
        version: [101, 0],
        liked: false,
    };
    r.receive(a);
    r.receive(a);
    assert_eq!(r.vote(), Some(false));
    r.receive(State { liked: true, ..a });
    assert_eq!(r.vote(), None);
    r.receive(State {
        version: [102, 0],
        liked: true,
        ..a
    });
    assert_eq!(r.vote(), None);
}

#[test]
fn r11_reopens() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("writers");
    Connection::open(&path)
        .unwrap()
        .execute_batch("CREATE TABLE writers(id BLOB PRIMARY KEY)")
        .unwrap();
    let mut refused = 0;
    for _ in 0..10_000 {
        let db = Connection::open(&path).unwrap();
        let n = db
            .execute(
                "INSERT INTO writers SELECT randomblob(16) WHERE (SELECT count(*) FROM writers)<64",
                [],
            )
            .unwrap();
        refused += 1 - n;
    }
    assert_eq!(refused, 9936);
    let db = Connection::open(&path).unwrap();
    let bytes: i64 = db
        .query_row("SELECT sum(length(id)+8) FROM writers", [], |r| r.get(0))
        .unwrap();
    assert_eq!(bytes, 1536);
    eprintln!("R11 10000 opens, {refused} refused, {bytes} logical coordinate bytes");
}

#[test]
fn r12_million_serial_updates() {
    let mut r = Replica::default();
    let mut history = Vec::with_capacity(1_000_000);
    for i in 1..=1_000_000 {
        let s = State {
            writer: 0,
            version: [i, 0],
            liked: i % 2 == 1,
        };
        history.push(s);
        r.receive(s);
        assert_eq!(r.heads.len(), 1);
        assert_eq!(r.heads.last(), history.last());
    }
    for s in history.iter().rev() {
        r.receive(*s)
    }
    assert_eq!(r.vote(), Some(false));
    eprintln!(
        "R12 raw Rust state bytes: history {}, compact {}",
        std::mem::size_of_val(history.as_slice()),
        std::mem::size_of_val(r.heads.as_slice())
    );
}

#[test]
fn r13_compact_then_replay() {
    for cut in 0..32 {
        for a in 1..=32 {
            for b in 1..=32 {
                let old = State {
                    writer: 0,
                    version: [cut + a, 0],
                    liked: false,
                };
                let fork = State {
                    writer: 1,
                    version: [cut, b],
                    liked: true,
                };
                // Reusing the old coordinate silently loses the cancellation.
                if b > a {
                    let mut broken = Replica::default();
                    broken.receive(old);
                    broken.receive(State {
                        writer: 0,
                        version: [cut + b, 0],
                        liked: true,
                    });
                    assert_eq!(broken.vote(), Some(true));
                }
                for order in [[old, fork], [fork, old]] {
                    let mut r = Replica::default();
                    for s in order {
                        r.receive(s)
                    }
                    assert_eq!(r.heads.len(), 2);
                    assert_eq!(r.vote(), Some(false));
                    let reviewed = State {
                        writer: 1,
                        version: [cut + a, b + 1],
                        liked: true,
                    };
                    r.receive(reviewed);
                    r.receive(old);
                    r.receive(fork);
                    assert_eq!(r.heads, [reviewed]);
                    assert_eq!(r.vote(), Some(true));
                }
            }
        }
    }
}
