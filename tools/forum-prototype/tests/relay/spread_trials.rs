//! The schedule and consent ranks are fixed before opening any profile.
//! Every policy replays the same contacts, including unproductive ones.
use super::*;

const READERS: usize = 80;
const ROUNDS: usize = 60;
const TRACES: u32 = 8;
const DEPART: usize = 10;

pub(super) struct Trace {
    pub(super) pairs: Vec<Vec<Pair>>,
    pub(super) ranks: Vec<[usize; 2]>,
}

#[derive(Clone, Copy)]
struct Case {
    percent: [usize; 2],
    stays: bool,
    cuts: bool,
}

fn policy(post: usize, comment: usize) -> Case {
    Case {
        percent: [post, comment],
        stays: false,
        cuts: false,
    }
}

pub(super) fn draw(seed: u32, domain: u8, round: usize, i: usize) -> Id {
    digest(&encode(&(seed, domain, round as u32, i as u32)))
}

impl Trace {
    pub(super) fn new(seed: u32, readers: usize, rounds: usize) -> Self {
        let mut ranks = vec![[0; 2]; readers];
        for item in [ARTICLE, COMMENT] {
            let mut order: Vec<_> = (0..readers).collect();
            order.sort_by_cached_key(|&i| draw(seed, item as u8, 0, i));
            for (rank, i) in order.into_iter().enumerate() {
                ranks[i][item] = rank;
            }
        }
        let mut online = vec![false; readers];
        let mut pairs = Vec::new();
        for round in 1..=rounds {
            let mut active = vec![0];
            for (i, state) in online.iter_mut().enumerate() {
                let bits = draw(seed, 2, round, i);
                // About 60% online. Refresh a quarter of the cohort each
                // round, leaving the rest in their previous state.
                if round == 1 || bits[0] < 64 {
                    *state = bits[1] < 154;
                }
                if *state {
                    active.push(i + 1);
                }
            }
            active.sort_by_cached_key(|&i| draw(seed, 3, round, i));
            let mut contacts = Vec::new();
            for &[a, b] in active.as_chunks::<2>().0 {
                let mut link = pair(a, b);
                let bits = draw(seed, 4, round, link.a);
                if bits[0] < 32 {
                    link.limit = [1, 3, 5][bits[1] as usize % 3];
                }
                contacts.push(link);
            }
            pairs.push(contacts);
        }
        Self { pairs, ranks }
    }

    fn run(&self, case: Case, transport: Transport) -> Result<Outcome> {
        let choices: Vec<_> = self
            .ranks
            .iter()
            .map(|rank| std::array::from_fn(|i| rank[i] < case.percent[i] * self.ranks.len() / 100))
            .collect();
        let mut network = Network::new(&choices)?;
        let mut possible = vec![[None; 2]; network.peers.len()];
        possible[0] = [Some(0); 2];
        for (index, scheduled) in self.pairs.iter().enumerate() {
            let round = index + 1;
            let mut links = Vec::new();
            for mut link in scheduled.iter().copied() {
                if !case.stays && round > DEPART && (link.a == 0 || link.b == 0) {
                    continue;
                }
                if !case.cuts {
                    link.limit = usize::MAX;
                }
                links.push(link);
            }
            network.step(&links, transport)?;
            // Independent reachability check after the real exchange. This
            // model never chooses peers or tells the protocol what to send.
            for link in links {
                for (src, dst) in [(link.a, link.b), (link.b, link.a)] {
                    let allow = if src == 0 { BOTH } else { choices[src - 1] };
                    for item in [ARTICLE, COMMENT] {
                        if allow[item]
                            && possible[src][item].is_some_and(|r| r < round)
                            && (item == ARTICLE || possible[dst][ARTICLE].is_some())
                        {
                            possible[dst][item].get_or_insert(round);
                        }
                    }
                }
            }
        }
        let mut arrivals = Vec::new();
        for (index, peer) in network.peers.iter().enumerate().skip(1) {
            for (item, arrival) in peer.first.iter().enumerate() {
                let actual = arrival.map(|a| a.round);
                let earliest = possible[index][item];
                if !case.cuts {
                    assert_eq!(actual, earliest, "reader {index} object {item}");
                }
                if let Some(round) = actual {
                    assert!(earliest.is_some_and(|r| r <= round));
                }
                let body = peer.node.store.read(live(network.ids[item]))?;
                assert_eq!(body.is_some(), actual.is_some());
            }
            arrivals.push(peer.first);
        }
        let result = Outcome {
            usage: network.usage,
            arrivals,
        };
        assert_eq!(result.usage.bodies, result.reach(self.pairs.len()));
        Ok(result)
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Outcome {
    usage: Usage,
    arrivals: Vec<[Option<Arrival>; 2]>,
}

impl Outcome {
    fn reach(&self, round: usize) -> [usize; 2] {
        std::array::from_fn(|i| {
            self.arrivals
                .iter()
                .filter(|p| p[i].is_some_and(|a| a.round <= round))
                .count()
        })
    }

    fn comment_t90(&self) -> Option<usize> {
        let mut times: Vec<_> = self
            .arrivals
            .iter()
            .filter_map(|p| p[COMMENT].map(|a| a.round))
            .collect();
        times.sort_unstable();
        times
            .get((9 * self.arrivals.len()).div_ceil(10) - 1)
            .copied()
    }
}

#[test]
fn dynamic_contacts_match_reachable_paths_and_do_not_count_the_seed() -> Result<()> {
    let trace = Trace::new(19, 12, 24);
    let none = trace.run(policy(0, 0), Transport::Encoded)?;
    let full = trace.run(policy(100, 100), Transport::Encoded)?;
    assert_eq!(none.reach(DEPART), none.reach(24));
    assert_eq!(none.reach(24)[ARTICLE], none.reach(24)[COMMENT]);
    assert!(none.reach(24)[COMMENT] < full.reach(24)[COMMENT]);
    assert!(
        full.arrivals
            .iter()
            .any(|p| p[COMMENT].is_some_and(|a| a.hops > 1))
    );
    assert_eq!(full.usage.contacts, none.usage.contacts);
    Ok(())
}

#[test]
#[ignore = "replay the same dynamic trace with encoded frames and real loopback sockets"]
fn relay_spread_tcp_replay() -> Result<()> {
    let trace = Trace::new(1, READERS, ROUNDS);
    let case = Case {
        cuts: true,
        ..policy(50, 50)
    };
    let memory = trace.run(case, Transport::Encoded)?;
    let sockets = trace.run(case, Transport::Tcp)?;
    assert_eq!(sockets, memory);
    assert!(sockets.usage.interruptions > 0);
    assert!(
        sockets
            .arrivals
            .iter()
            .any(|p| p[COMMENT].is_some_and(|a| a.hops >= 3))
    );
    println!(
        "tcp_replay {:?} at10={:?} at30={:?} t90={:?}",
        sockets.usage,
        sockets.reach(10),
        sockets.reach(30),
        sockets.comment_t90()
    );
    Ok(())
}

#[test]
#[ignore = "paired multi-hop propagation with churn, consent, early departure and cut links"]
fn relay_spread_sweep() -> Result<()> {
    for case in [
        policy(0, 0),
        policy(10, 10),
        policy(25, 25),
        policy(50, 50),
        policy(100, 100),
        policy(100, 0),
        policy(0, 100),
        Case {
            stays: true,
            ..policy(10, 10)
        },
        Case {
            cuts: true,
            ..policy(50, 50)
        },
    ] {
        let mut samples = Vec::new();
        for seed in 1..=TRACES {
            let outcome = Trace::new(seed, READERS, ROUNDS).run(case, Transport::Encoded)?;
            if case.percent.contains(&0) {
                assert_eq!(
                    outcome.reach(DEPART)[COMMENT],
                    outcome.reach(ROUNDS)[COMMENT]
                );
            }
            if case.percent[ARTICLE] == 0 {
                assert_eq!(outcome.reach(DEPART), outcome.reach(ROUNDS));
            }
            samples.push(outcome);
        }
        let reach = [DEPART, 30, ROUNDS].map(|r| {
            [ARTICLE, COMMENT].map(|i| samples.iter().map(|s| s.reach(r)[i]).sum::<usize>())
        });
        let final_comments: Vec<_> = samples.iter().map(|s| s.reach(ROUNDS)[COMMENT]).collect();
        let t90: Vec<_> = samples.iter().filter_map(Outcome::comment_t90).collect();
        let bytes: usize = samples.iter().map(|s| s.usage.bytes).sum();
        let contacts: usize = samples.iter().map(|s| s.usage.contacts).sum();
        let cuts: usize = samples.iter().map(|s| s.usage.interruptions).sum();
        let hops = samples
            .iter()
            .flat_map(|s| &s.arrivals)
            .filter_map(|a| a[COMMENT].map(|c| c.hops))
            .max()
            .unwrap();
        println!(
            "policy={:?} stays={} cuts={cuts} contacts={contacts} at10_30_60={reach:?} comments={final_comments:?} t90={t90:?} max_hops={hops} bytes={bytes}",
            case.percent, case.stays
        );
    }
    Ok(())
}

#[test]
#[ignore = "two isolated groups with a single scheduled cross-group contact"]
fn relay_spread_bridge() -> Result<()> {
    const MID: usize = READERS / 2;
    let trace = Trace::new(17, READERS, ROUNDS);
    // No random contacts between groups. Explicit meetings replace any
    // scheduled contact for their two participants, even in the control.
    for bridge in [None, Some(NEITHER), Some([true, false]), Some(BOTH)] {
        let mut network = Network::new(&[BOTH; READERS])?;
        let mut reached = Vec::new();
        for (index, scheduled) in trace.pairs.iter().enumerate() {
            let round = index + 1;
            let mut links = Vec::new();
            for &Pair { a, b, .. } in scheduled {
                if (a <= MID) != (b <= MID)
                    || ((a == 0 || b == 0) && round > DEPART)
                    || (round == 1 && (a <= 1 || b <= 1))
                    || (round == 30 && [a, b].iter().any(|&p| p == 1 || p == MID + 1))
                {
                    continue;
                }
                links.push(pair(a, b));
            }
            if round == 1 {
                links.push(pair(0, 1));
            }
            if round == 30
                && let Some(select) = bridge
            {
                // The traveler still holds both bodies, but can stop
                // serving either of them before entering the second group.
                for (item, relay) in select.into_iter().enumerate() {
                    if !relay {
                        network.peers[1]
                            .node
                            .keep(network.ids[item], Keep::Private)?;
                    }
                }
                links.push(pair(1, MID + 1));
            }
            network.step(&links, Transport::Encoded)?;
            if [29, 30, 45, 60].contains(&round) {
                reached.push([ARTICLE, COMMENT].map(|item| {
                    network.peers[MID + 1..]
                        .iter()
                        .filter(|peer| peer.first[item].is_some())
                        .count()
                }));
            }
        }
        println!("bridge={bridge:?} right_at29_30_45_60={reached:?}");
        assert_eq!(reached[0], [0, 0]);
        let selected = bridge.unwrap_or(NEITHER);
        for (item, enabled) in selected.into_iter().enumerate() {
            assert_eq!(reached[1][item], usize::from(enabled));
            if enabled {
                assert!(reached[3][item] > 1);
            } else {
                assert_eq!(reached[3][item], 0);
            }
        }
    }
    Ok(())
}

#[test]
#[ignore = "same proportion of volunteers, with both selections made by the same readers"]
fn relay_spread_joint_choices() -> Result<()> {
    for percent in [10, 25] {
        let mut comments = Vec::new();
        let mut t90 = Vec::new();
        let mut bytes = 0;
        let mut mid = 0;
        for seed in 1..=TRACES {
            let mut trace = Trace::new(seed, READERS, ROUNDS);
            // Hold the post volunteers and all contact times fixed.
            // These users explicitly select both objects on receipt.
            for ranks in &mut trace.ranks {
                ranks[COMMENT] = ranks[ARTICLE];
            }
            let s = trace.run(policy(percent, percent), Transport::Encoded)?;
            for first in &s.arrivals {
                assert_eq!(first[ARTICLE], first[COMMENT]);
            }
            mid += s.reach(30)[COMMENT];
            comments.push(s.reach(ROUNDS)[COMMENT]);
            t90.extend(s.comment_t90());
            bytes += s.usage.bytes;
        }
        println!(
            "joint={percent} at30={mid} at60={} comments={comments:?} t90={t90:?} bytes={bytes}",
            comments.iter().sum::<usize>()
        );
    }
    Ok(())
}
