//! Compare suggestions with identical local storage and contact budgets.
//! Only simulated user confirmation calls keep. No peer sees the evaluator's
//! per-object distribution or the other readers' decisions.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Order {
    Arrival,
    Shuffled,
    Fewest,
    Mixed,
}

fn candidates(reader: &Node) -> Result<Vec<Id>> {
    if reader.store.closed()? {
        return Ok(Vec::new());
    }
    let mut query = reader.store.db.prepare_cached(
        "SELECT id FROM objects WHERE NOT post AND NOT saved AND NOT authored ORDER BY id",
    )?;
    Ok(query
        .query_map([], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}

fn suggest(reader: &Node, willing: &[Id], order: Order, now: u64) -> Result<Vec<Id>> {
    let pinned: u32 = reader
        .store
        .db
        .query_row("SELECT pinned FROM profile", [], |r| r.get(0))?;
    let free = reader.store.pins.saturating_sub(pinned) as usize;
    if free == 0 {
        return Ok(Vec::new());
    }
    let eligible = candidates(reader)?;
    let mut pool = Vec::new();
    for &id in willing {
        if eligible.binary_search(&id).is_ok() && !pool.contains(&id) {
            pool.push(id);
        }
    }
    if order != Order::Arrival {
        // Per-device tie breaking keeps equally ranked devices from all
        // choosing the same lexicographic prefix.
        pool.sort_by_cached_key(|id| digest(&encode(&(reader.store.device, id))));
    }
    let quota = match order {
        Order::Fewest => free,
        Order::Mixed => free / 2,
        _ => 0,
    };
    let mut picked = Vec::new();
    if quota > 0 {
        // Zero observations means unknown. Expired observations give an
        // object no priority. Fall back to the same shuffled order.
        let mut observed: Vec<_> = pool
            .iter()
            .filter_map(|&id| {
                let seen = reader.sources(id, now);
                (seen > 0).then_some((id, seen))
            })
            .collect();
        observed.sort_by_key(|&(_, seen)| seen);
        picked.extend(observed.into_iter().take(quota).map(|(id, _)| id));
    }
    for id in pool {
        if picked.len() == free {
            break;
        }
        if !picked.contains(&id) {
            picked.push(id);
        }
    }
    Ok(picked)
}

#[test]
fn suggestions_expire_and_cannot_replace_or_publish_saved_rows() -> Result<()> {
    let mut f = forum(5);
    let ids: Vec<_> = f.comments.iter().map(Object::id).collect();
    f.carrier.store.keep_many(&ids[..3], Keep::Relay)?;
    f.carrier.share(true);
    pull(&f.writer, &mut f.reader, f.scope, 1)?;
    pull(&f.carrier, &mut f.reader, f.scope, 2)?;
    f.reader.store.pins = 3;
    f.reader.keep(ids[0], Keep::Private)?;
    f.reader.keep(ids[1], Keep::Relay)?;
    let willing = [ids[0], ids[1], ids[2], ids[2], ids[3]];
    let before = f.reader.store.db.total_changes();
    assert_eq!(suggest(&f.reader, &willing, Order::Fewest, 2)?, [ids[3]]);
    assert_eq!(
        suggest(&f.reader, &willing, Order::Fewest, 62)?,
        suggest(&f.reader, &willing, Order::Shuffled, 62)?
    );
    assert_eq!(f.reader.store.db.total_changes(), before);
    assert_eq!(
        f.reader.store.keep_many(&ids[2..4], Keep::Relay),
        Err(Error::Full)
    );
    f.reader.share(true);
    assert_eq!(f.reader.offers(f.scope)?, [live(ids[1])]);
    f.reader.keep(ids[3], Keep::Relay)?;
    assert!(suggest(&f.reader, &willing, Order::Fewest, 3)?.is_empty());
    f.reader.clear_cache()?;
    assert!(f.reader.store.read(live(ids[0]))?.is_some());
    assert!(!f.reader.offers(f.scope)?.contains(&live(ids[0])));
    assert_eq!(f.reader.offers(f.scope)?.len(), 2);
    Ok(())
}

const ITEMS: usize = 64;
const SUPPLIERS: usize = 12;
const SAVERS: usize = 16;
const FREE: usize = 4;

// Eight items start on all suppliers, 24 on four and 32 on one.
// The classification is used only for setup and measurement.
fn suppliers(f: &Forum) -> Result<Vec<Node>> {
    let mut sources = Vec::new();
    for i in 0..SUPPLIERS {
        let mut source = joined(&f.dir, &f.author, Device(7, i as u8 + 1));
        pull(&f.writer, &mut source, f.scope, 0)?;
        source.keep(f.post.id(), Keep::Relay)?;
        for (j, item) in f.comments.iter().enumerate() {
            let width = match j {
                0..8 => SUPPLIERS,
                8..32 => 4,
                _ => 1,
            };
            if (i + j) % SUPPLIERS < width {
                source.keep(item.id(), Keep::Relay)?;
            }
        }
        source.clear_cache()?;
        multisource::install(&mut source)?;
        source.share(true);
        sources.push(source);
    }
    Ok(sources)
}

fn prepare_saver(
    n: &mut Node,
    sources: &mut [Node],
    seed: u32,
    index: usize,
    order: Order,
) -> Result<usize> {
    multisource::install(n)?;
    n.store.slots = ITEMS as u32 + 1;
    n.store.pins = FREE as u32 + 1;
    let mut peers: Vec<_> = (0..SUPPLIERS).collect();
    peers.sort_by_cached_key(|&src| draw(seed, 6, index, src));
    let mut bytes = pull(&sources[peers[0]], n, POST, 0)?.bytes;
    let scope = Scope::Comments(n.store.grant()?.unwrap());
    let post: Id = n
        .store
        .db
        .query_row("SELECT head FROM profile", [], |r| r.get(0))?;
    n.keep(post, Keep::Relay)?;
    let mut session = Session::default();
    let mut arrival = Vec::new();
    for (t, &src) in peers.iter().take(6).enumerate() {
        let report = multisource::visit(
            &mut sources[src],
            n,
            scope,
            &mut session,
            t as u64,
            |_, b| b.to_vec(),
        )?;
        bytes += report.cost.bytes;
        let before = arrival.len();
        for id in candidates(n)? {
            if !arrival.contains(&id) {
                arrival.push(id);
            }
        }
        assert_eq!(arrival.len() - before, report.cost.bodies);
    }
    // The same simulated user considers the same subset in every arm.
    // Only the confirmed shortlist is saved, before local caches are cleared.
    let willing: Vec<_> = arrival
        .into_iter()
        .enumerate()
        .filter(|(j, _)| draw(seed, 7, index, *j)[0] < 192)
        .map(|(_, id)| id)
        .collect();
    let selected = suggest(n, &willing, order, 6)?;
    assert_eq!(selected.len(), FREE);
    n.store.keep_many(&selected, Keep::Relay)?;
    n.clear_cache()?;
    n.share(true);
    assert_eq!(n.offers(scope)?.len(), FREE);
    let used: (u32, u32) = n
        .store
        .db
        .query_row("SELECT used,pinned FROM profile", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })?;
    assert_eq!(used, (n.store.pins, n.store.pins));
    Ok(bytes)
}

fn recover(reader: &mut Node, savers: &mut [Node], items: &[Object]) -> Result<[usize; 3]> {
    multisource::install(reader)?;
    assert!(reader.store.grant()?.is_none());
    assert_eq!(pull(&savers[0], reader, POST, 0)?.bodies, 1);
    let scope = Scope::Comments(reader.store.grant()?.unwrap());
    let mut session = Session::default();
    let mut bodies = 0;
    for saver in savers {
        bodies += multisource::visit(saver, reader, scope, &mut session, 1, |_, b| b.to_vec())?
            .cost
            .bodies;
    }
    let mut counts = [0; 3];
    for (i, o) in items.iter().enumerate() {
        if let Some(copy) = reader.store.read(live(o.id()))? {
            assert_eq!(copy.id(), o.id());
            counts[usize::from(i >= 8) + usize::from(i >= 32)] += 1;
        }
    }
    assert_eq!(counts.iter().sum::<usize>(), bodies);
    Ok(counts)
}

#[test]
#[ignore = "compare four local suggestions with the same four free pins and signed inputs"]
fn relay_survival_scarcity() -> Result<()> {
    let f = forum(ITEMS as u32);
    let mut sources = suppliers(&f)?;
    drop((f.author, f.writer, f.carrier, f.reader));
    let mut reference = None;
    for order in [Order::Arrival, Order::Shuffled, Order::Fewest, Order::Mixed] {
        let mut totals = [[0usize; 3]; 2];
        let mut bytes = 0;
        for seed in 1..=RUNS {
            let dir = tempfile::tempdir().unwrap();
            let mut savers = Vec::new();
            for source in &mut sources {
                source.share(true);
            }
            for i in 0..SAVERS {
                let mut n = node(&dir, Device(10 + i as u8, 1));
                bytes += prepare_saver(&mut n, &mut sources, seed, i, order)?;
                savers.push(n);
            }
            for source in &mut sources {
                source.share(false);
            }
            for (pass, total) in totals.iter_mut().enumerate() {
                if pass == 1 {
                    savers.truncate(SAVERS / 2);
                }
                let counts = recover(
                    &mut node(&dir, Device(100 + pass as u8, 1)),
                    &mut savers,
                    &f.comments,
                )?;
                for (sum, n) in total.iter_mut().zip(counts) {
                    *sum += n;
                }
            }
        }
        assert_eq!(*reference.get_or_insert(bytes), bytes);
        println!(
            "order={order:?} recovered={totals:?} total={:?} initial_bytes={bytes}",
            totals.map(|tiers| tiers.iter().sum::<usize>())
        );
    }
    Ok(())
}
