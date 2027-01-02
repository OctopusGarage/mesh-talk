//! Stage six. The observer inspects present bodies and offers, never the
//! historical arrival log. A fresh, non-serving reader tests actual access.
use super::*;
use trials::{Trace, draw};

#[path = "scarcity.rs"]
mod scarcity;
#[path = "survival_tests.rs"]
mod tests;

impl Network {
    // Every profile here belongs to this fixture's TempDir. Retire the
    // connection and its database, then start with no rows or old choices.
    fn replace(&mut self, slot: usize, select: [bool; 2]) -> Result<()> {
        let Device(account, device) = self.peers[slot].node.store.device;
        let path = self.dir.path().join(format!("{account}-{device}.db"));
        let next = Device(account, device.checked_add(1).unwrap());
        let fresh = Peer::new(node(&self.dir, next), select)?;
        assert!(fresh.node.store.grant()?.is_none());
        let retired = std::mem::replace(&mut self.peers[slot], fresh);
        drop(retired);
        // Some hosts leave sidecars after close. Uninstall the whole
        // disposable profile, including any remaining WAL and shared memory.
        for file in [
            path.with_extension("db-wal"),
            path.with_extension("db-shm"),
            path,
        ] {
            if file.try_exists().unwrap() {
                std::fs::remove_file(&file).unwrap();
            }
            assert!(!file.try_exists().unwrap());
        }
        Ok(())
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct Copies {
    public: usize,
    private: usize,
    cache: usize,
}

impl Copies {
    fn total(self) -> usize {
        self.public + self.private + self.cache
    }
}

// Exclude slot 0 (the initial carrier or a disposable late reader). Include
// currently disconnected holders. A stored proof is never a live copy.
fn inventory(n: &Network) -> Result<[Copies; 2]> {
    let mut counts = [Copies::default(); 2];
    for peer in &n.peers[1..] {
        let node = &peer.node;
        if node.store.closed()? {
            continue;
        }
        let Some(grant) = node.store.grant()? else {
            continue;
        };
        for (i, scope) in [POST, Scope::Comments(grant)].into_iter().enumerate() {
            let id = n.ids[i];
            let offered = node.offers(scope)?.contains(&live(id));
            let row = node.store.read(live(id))?;
            if offered {
                assert_eq!(row.unwrap().id(), id);
                counts[i].public += 1;
            } else if row.is_some() {
                let saved: bool =
                    node.store
                        .db
                        .query_row("SELECT saved FROM objects WHERE id=?", [id], |r| r.get(0))?;
                if saved {
                    counts[i].private += 1;
                } else {
                    counts[i].cache += 1;
                }
            }
        }
    }
    Ok(counts)
}

fn can_bootstrap(copies: [Copies; 2]) -> bool {
    copies.iter().all(|c| c.public > 0)
}

const READERS: usize = 24;
const WARMUP: usize = 24;
const WINDOW: usize = 12;
const PERIODS: usize = 20;
const RUNS: u32 = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Scenario {
    Quiet,
    Clear,
    Stop,
    Uninstall,
    Both,
    Replenish,
}

impl Scenario {
    fn churn(self, n: &mut Network, seed: u32, period: usize) -> Result<()> {
        for slot in 1..n.peers.len() {
            // Independent draws, shared across scenarios. Replacements have
            // a fresh device identity and no inherited publication rights.
            let bits = draw(seed, 5, period, slot);
            if matches!(self, Self::Uninstall | Self::Both | Self::Replenish) && bits[0] < 32 {
                let select = if self == Self::Replenish {
                    [bits[3] < 128, bits[4] < 128]
                } else {
                    NEITHER
                };
                n.replace(slot, select)?;
                continue;
            }
            let peer = &mut n.peers[slot];
            if matches!(self, Self::Stop | Self::Both | Self::Replenish) {
                for (i, id) in n.ids.into_iter().enumerate() {
                    if bits[i + 1] < 32 && peer.node.store.read(live(id))?.is_some() {
                        let scope = if i == ARTICLE {
                            POST
                        } else {
                            Scope::Comments(peer.node.store.grant()?.unwrap())
                        };
                        if peer.node.offers(scope)?.contains(&live(id)) {
                            peer.node.keep(id, Keep::Private)?;
                        }
                    }
                }
            }
            if self != Self::Quiet {
                peer.node.clear_cache()?;
            }
        }
        Ok(())
    }
}

#[derive(Default)]
struct Timeline {
    // One observation after each loss event, before subsequent contacts.
    public: Vec<bool>,
    late: Vec<bool>,
    last: [Copies; 2],
    bodies: [usize; 2],
    bytes: usize,
}

impl Timeline {
    fn first_loss(&self) -> Option<usize> {
        self.public.iter().position(|&alive| !alive).map(|i| i + 1)
    }
}

fn replay(seed: u32, scenario: Scenario) -> Result<Timeline> {
    let mut trace = Trace::new(seed, READERS, WARMUP + PERIODS * WINDOW);
    // Isolate retention from link failures. Every arm gets identical pairs.
    for contact in trace.pairs.iter_mut().flatten() {
        contact.limit = usize::MAX;
    }
    let choices: Vec<_> = trace
        .ranks
        .iter()
        .map(|rank| rank.map(|r| r < READERS / 2))
        .collect();
    let mut n = Network::new(&choices)?;
    for links in &trace.pairs[..WARMUP] {
        n.step(links, Transport::Encoded)?;
    }
    let initial = inventory(&n)?;
    assert!(can_bootstrap(initial));
    let before = n.usage;
    let mut track = Timeline::default();
    for (i, window) in trace.pairs[WARMUP..].chunks(WINDOW).enumerate() {
        // The initial carrier is uninstalled at the start of period 1.
        // Subsequent probes never keep or serve any object.
        n.replace(0, NEITHER)?;
        scenario.churn(&mut n, seed, i + 1)?;
        let remaining = inventory(&n)?;
        let available = can_bootstrap(remaining);
        track.public.push(available);
        for links in window {
            n.step(links, Transport::Encoded)?;
        }
        let probe = &n.peers[0].node;
        let complete = probe.store.read(live(n.ids[ARTICLE]))?.is_some()
            && probe.store.read(live(n.ids[COMMENT]))?.is_some();
        assert!(!complete || available);
        track.late.push(complete);
        track.last = inventory(&n)?;
        for item in [ARTICLE, COMMENT] {
            // Without a new explicit decision about a retained body, no
            // contact can recreate an offer whose last provider vanished.
            if remaining[item].public == 0 {
                assert_eq!(track.last[item].public, 0);
            }
        }
    }
    track.bytes = n.usage.bytes - before.bytes;
    track.bodies = std::array::from_fn(|i| n.usage.bodies[i] - before.bodies[i]);
    assert!(track.public.windows(2).all(|p| p[0] || !p[1]));
    if matches!(scenario, Scenario::Quiet | Scenario::Clear) {
        assert!(track.first_loss().is_none());
    }
    Ok(track)
}

#[test]
#[ignore = "paired attrition and replenishment with fresh-reader probes"]
fn relay_survival_lifetime() -> Result<()> {
    use Scenario::*;
    for case in [Quiet, Clear, Stop, Uninstall, Both, Replenish] {
        let runs: Vec<_> = (1..=RUNS)
            .map(|seed| replay(seed, case))
            .collect::<Result<_>>()?;
        let alive = [1, 5, 10, 15, 20].map(|p| runs.iter().filter(|r| r.public[p - 1]).count());
        let late = runs.iter().flat_map(|r| &r.late).filter(|&&ok| ok).count();
        let final_late = runs.iter().filter(|r| r.late[PERIODS - 1]).count();
        let retained = runs
            .iter()
            .filter(|r| r.last.iter().all(|c| c.total() > 0))
            .count();
        let empty = runs
            .iter()
            .filter(|r| r.last.iter().all(|c| c.total() == 0))
            .count();
        let private: usize = runs.iter().flat_map(|r| r.last).map(|c| c.private).sum();
        let first: Vec<_> = runs.iter().map(Timeline::first_loss).collect();
        let bodies = [ARTICLE, COMMENT].map(|i| runs.iter().map(|r| r.bodies[i]).sum::<usize>());
        let bytes: usize = runs.iter().map(|r| r.bytes).sum();
        println!(
            "case={case:?} alive={alive:?} late={late} final_late={final_late} retained={retained} empty={empty} private={private} loss={first:?} bodies={bodies:?} bytes={bytes}"
        );
    }
    Ok(())
}
