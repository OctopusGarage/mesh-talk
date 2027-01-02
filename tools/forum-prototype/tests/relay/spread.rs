//! Stage five. A contact trace determines who can meet. Only successful
//! signed transfers into a peer's own SQLite file count as delivery.
use super::*;
use exchange::partitioned::adaptive::multisource::{self, Session};

#[path = "survival.rs"]
mod survival;
#[path = "spread_tests.rs"]
mod tests;
#[path = "spread_trials.rs"]
mod trials;

const ARTICLE: usize = 0;
const COMMENT: usize = 1;
const BOTH: [bool; 2] = [true, true];
const NEITHER: [bool; 2] = [false, false];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Arrival {
    round: usize,
    hops: usize,
}

struct Peer {
    node: Node,
    session: Session,
    // Two independent simulated user actions. No choice is inherited from
    // another device, the discussion grant, or the other object.
    select: [bool; 2],
    first: [Option<Arrival>; 2],
}

impl Peer {
    fn new(mut node: Node, select: [bool; 2]) -> Result<Self> {
        multisource::install(&mut node)?;
        node.share(true);
        Ok(Self {
            node,
            session: Session::default(),
            select,
            first: [None; 2],
        })
    }

    fn arrived(&mut self, source: &Peer, item: usize, id: Id, round: usize) -> Result<()> {
        let stored = self
            .node
            .store
            .read(live(id))?
            .expect("missing committed body");
        assert_eq!(stored.id(), id);
        let origin = source.first[item].expect("supplier has not received this object");
        assert!(origin.round < round);
        self.first[item].get_or_insert(Arrival {
            round,
            hops: origin.hops + 1,
        });
        Ok(())
    }

    fn choose(&mut self, ids: [Id; 2], round: usize) -> Result<()> {
        for (i, id) in ids.into_iter().enumerate() {
            if self.select[i] && self.first[i].is_some_and(|a| a.round == round) {
                self.node.keep(id, Keep::Relay)?;
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug)]
struct Pair {
    a: usize,
    b: usize,
    // Interrupt the link before the next frame, in either direction.
    limit: usize,
}

fn pair(a: usize, b: usize) -> Pair {
    Pair {
        a,
        b,
        limit: usize::MAX,
    }
}

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
struct Usage {
    contacts: usize,
    interruptions: usize,
    frames: usize,
    bytes: usize,
    bodies: [usize; 2],
    proofs: usize,
}

#[derive(Clone, Copy)]
enum Transport {
    Encoded,
    Tcp,
}

struct Network {
    peers: Vec<Peer>,
    ids: [Id; 2],
    round: usize,
    usage: Usage,
    // Drop all SQLite connections before retiring the fixture directory.
    dir: TempDir,
}

impl Network {
    fn new(choices: &[[bool; 2]]) -> Result<Self> {
        assert!(!choices.is_empty() && choices.len() <= 240);
        let f = forum(1);
        let ids = [f.post.id(), f.comments[0].id()];
        let mut seed = Peer::new(f.carrier, BOTH)?;
        for id in ids {
            seed.node.keep(id, Keep::Relay)?;
        }
        seed.first = [Some(Arrival { round: 0, hops: 0 }); 2];
        // Neither author participates in the contact graph.
        drop((f.author, f.writer, f.reader));
        let mut peers = vec![seed];
        for (i, &choice) in choices.iter().enumerate() {
            let n = node(&f.dir, Device(10 + i as u8, 1));
            assert!(n.store.grant()?.is_none());
            peers.push(Peer::new(n, choice)?);
        }
        Ok(Self {
            peers,
            ids,
            round: 0,
            usage: Usage::default(),
            dir: f.dir,
        })
    }

    fn step(&mut self, pairs: &[Pair], transport: Transport) -> Result<()> {
        // A peer can meet at most one other device in a round. Offline and
        // unmatched peers do no work. No source lookup influences matching.
        let mut busy = vec![false; self.peers.len()];
        for &Pair { a, b, .. } in pairs {
            assert!(a != b && !busy[a] && !busy[b]);
            busy[a] = true;
            busy[b] = true;
        }
        self.round += 1;
        for &contact in pairs {
            self.meet(contact, transport)?;
        }
        Ok(())
    }

    fn meet(&mut self, pair: Pair, transport: Transport) -> Result<()> {
        let [a, b] = self.peers.get_disjoint_mut([pair.a, pair.b]).unwrap();
        let mut transcript = Vec::new();
        let mut tcp = match transport {
            Transport::Encoded => None,
            Transport::Tcp => Some(loopback(&mut transcript)),
        };
        let usage = &mut self.usage;
        usage.contacts += 1;
        let start = *usage;
        let mut interrupted = false;
        let mut transfer = |source: &mut Peer, reader: &mut Peer, reverse: bool| {
            let mut wire = |to_reader: bool, bytes: &[u8]| {
                assert!(bytes.len() <= FRAME);
                if usage.frames - start.frames == pair.limit {
                    interrupted = true;
                    return Vec::new();
                }
                usage.frames += 1;
                usage.bytes += bytes.len();
                match &mut tcp {
                    Some(send) => send(to_reader ^ reverse, bytes),
                    None => bytes.to_vec(),
                }
            };
            let now = self.round as u64;
            let post = exchange(&source.node, &mut reader.node, POST, now, &mut wire)?;
            assert!(!post.more);
            usage.proofs += post.proofs;
            usage.bodies[ARTICLE] += post.bodies;
            if post.bodies != 0 {
                reader.arrived(source, ARTICLE, self.ids[ARTICLE], self.round)?;
            }

            // A post may have just supplied the reader's first grant. A
            // comment-only relay still works when another peer supplied it.
            if let Some(grant) = reader.node.store.grant()?
                && !reader.node.store.closed()?
                && source.node.store.grant()? == Some(grant)
            {
                let report = multisource::visit(
                    &mut source.node,
                    &mut reader.node,
                    Scope::Comments(grant),
                    &mut reader.session,
                    now,
                    &mut wire,
                )?;
                usage.proofs += report.cost.proofs;
                usage.bodies[COMMENT] += report.cost.bodies;
                if report.cost.bodies != 0 {
                    reader.arrived(source, COMMENT, self.ids[COMMENT], self.round)?;
                }
            }
            Ok(())
        };
        let result = transfer(a, b, false).and_then(|()| transfer(b, a, true));
        drop(tcp);
        if interrupted {
            assert_eq!(result, Err(Error::Invalid));
            usage.interruptions += 1;
        } else {
            result?;
        }
        // One post and one comment per direction, including their requests.
        assert!(usage.frames - start.frames <= 14);
        assert!(usage.bytes - start.bytes <= exchange::TURN);
        if matches!(transport, Transport::Tcp) {
            assert_eq!(transcript.len(), usage.bytes - start.bytes);
        }
        a.node.disconnect(b.node.store.device);
        b.node.disconnect(a.node.store.device);
        // The link is gone before new selections can be offered. A post
        // committed before an interruption remains eligible for selection.
        a.choose(self.ids, self.round)?;
        b.choose(self.ids, self.round)
    }
}
