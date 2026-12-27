//! Durable, disposable comparisons and bounded adaptive listings.
//! A visit has exclusive access to both synthetic profiles. All SQLite
//! transactions finish before the next wire callback.
use super::*;
use rusqlite::{OptionalExtension, params};

#[path = "multisource.rs"]
pub mod multisource;

const INDEX: u8 = 0;
const RECEIPT: u8 = 1;
const FANOUT: usize = 16;

// Both slots are fixed in size. A checksum catches a damaged cache or a
// change of owner, scope or format. It never authorizes a read or write.
fn seal(slot: u8, ticket: Ticket, bytes: &[u8]) -> Id {
    let reader = (slot == RECEIPT).then_some(ticket.reader);
    digest(&encode(&(
        "adaptive-v1",
        slot,
        ticket.source,
        reader,
        ticket.topic,
        ticket.scope,
        bytes,
    )))
}

pub fn install(n: &mut Node) -> Result<()> {
    let tx = n.store.db.transaction()?;
    tx.execute_batch(include_str!("adaptive.sql"))?;
    tx.commit()?;
    Ok(())
}

fn load(n: &Node, slot: u8, ticket: Ticket) -> Result<Option<Hashes>> {
    let row = n
        .store
        .db
        .query_row(
            "SELECT payload,seal FROM relay_cache WHERE slot=? AND length(payload)<=32768",
            [slot],
            |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, Vec<u8>>(1)?)),
        )
        .optional()?;
    let Some((bytes, stored)) = row else {
        return Ok(None);
    };
    if seal(slot, ticket, &bytes) != stored.as_slice() {
        return Ok(None);
    }
    Ok(decode::<Hashes>(&bytes)
        .ok()
        .filter(|h| h.iter().all(|g| g.len() == PARTS)))
}

fn save(n: &mut Node, slot: u8, ticket: Ticket, hashes: &Hashes) -> Result<()> {
    let bytes = encode(hashes);
    let tx = n.store.db.transaction()?;
    tx.execute(
        "INSERT INTO relay_cache VALUES(?,?,?)
        ON CONFLICT(slot) DO UPDATE SET payload=excluded.payload,seal=excluded.seal",
        params![slot, &bytes, seal(slot, ticket, &bytes)],
    )?;
    if slot == INDEX {
        tx.execute("DELETE FROM relay_dirty", [])?;
    }
    tx.commit()?;
    Ok(())
}

// Paths consume a byte at the top, then one nibble per subdivision.
// Ordered, disjoint ranges reconstruct the parent without offsets.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
struct Prefix {
    low: Id,
    digits: u8,
}

impl Prefix {
    fn top(byte: u8) -> Self {
        let mut low = [0; 32];
        low[0] = byte;
        Self { low, digits: 2 }
    }

    fn high(self) -> Id {
        let mut high = self.low;
        let i = self.digits as usize;
        high[i.div_ceil(2)..].fill(255);
        if !i.is_multiple_of(2) {
            high[i / 2] |= 15;
        }
        high
    }

    fn child(mut self, value: usize) -> Result<Self> {
        let i = self.digits as usize;
        if i >= 64 || value >= FANOUT {
            return Err(Error::Invalid);
        }
        self.low[i / 2] |= (value as u8) << if i.is_multiple_of(2) { 4 } else { 0 };
        self.digits += 1;
        Ok(self)
    }
}

#[derive(Serialize, Deserialize)]
enum Listing {
    Leaf(Vec<Id>),
    Branch(Vec<Id>),
}

impl Listing {
    fn hash(&self) -> Id {
        match self {
            Self::Leaf(ids) => digest(&encode(ids)),
            Self::Branch(children) => digest(&encode(&("branch-v1", children))),
        }
    }
}

fn listing(
    source: &Node,
    scope: Scope,
    path: Prefix,
    work: &mut usize,
    remember: &mut impl FnMut(Prefix, &[Listing; 2]),
) -> Result<[Listing; 2]> {
    let offers = source
        .store
        .range(scope, path.low, path.high(), (MAX_BUCKET + 1) as i64)?;
    *work += offers.len();
    let mut groups = [Vec::new(), Vec::new()];
    if offers.len() <= MAX_BUCKET {
        for o in offers {
            groups[usize::from(!o.control)].push(o.id);
        }
        return Ok(groups.map(Listing::Leaf));
    }
    // The extra row is an overflow signal only. Discard the incomplete
    // sample and derive both groups from the complete child ranges.
    drop(offers);
    for i in 0..FANOUT {
        let child_path = path.child(i)?;
        let children = listing(source, scope, child_path, work, remember)?;
        remember(child_path, &children);
        for (group, child) in groups.iter_mut().zip(children) {
            group.push(child.hash());
        }
    }
    let empty = empty();
    Ok(groups.map(|children| {
        if children.iter().all(|&h| h == empty) {
            Listing::Leaf(Vec::new())
        } else {
            Listing::Branch(children)
        }
    }))
}

fn prepare(source: &mut Node, ticket: Ticket, cost: &mut Cost) -> Result<Hashes> {
    if !matches!(ticket.scope, Scope::Comments(id) if source.store.grant()? == Some(id)) {
        return Err(Error::Denied);
    }
    let saved = load(source, INDEX, ticket)?;
    let dirty = if saved.is_some() {
        source
            .store
            .db
            .prepare_cached("SELECT prefix FROM relay_dirty")?
            .query_map([], |r| r.get::<_, [u8; 1]>(0).map(|k| k[0]))?
            .collect::<rusqlite::Result<Vec<_>>>()?
    } else {
        (0..=255).collect()
    };
    let mut hashes = saved.unwrap_or_else(blank);
    if !dirty.is_empty() {
        for prefix in dirty {
            let buckets = listing(
                source,
                ticket.scope,
                Prefix::top(prefix),
                &mut cost.indexed,
                &mut |_, _| {},
            )?;
            for (group, list) in hashes.iter_mut().zip(buckets) {
                group[prefix as usize] = list.hash();
            }
        }
        save(source, INDEX, ticket, &hashes)?;
    }
    Ok(hashes)
}

impl<F: FnMut(bool, &[u8]) -> Vec<u8>> Visit<'_, F> {
    fn descend(&mut self, group: usize, path: Prefix, expected: Id, unseen: bool) -> Result<bool> {
        // Reuse only branch descriptors computed while answering this prefix
        // request. At most 64 * 16 digests, no retained leaves or bodies.
        self.walk(group, path, expected, unseen, &mut HashMap::new())
    }

    fn walk(
        &mut self,
        group: usize,
        path: Prefix,
        expected: Id,
        unseen: bool,
        branches: &mut HashMap<Prefix, Vec<Id>>,
    ) -> Result<bool> {
        self.request((group as u8, path))?;
        let outgoing = if let Some(children) = branches.remove(&path) {
            Listing::Branch(children)
        } else {
            let [proofs, live] = listing(
                self.source,
                self.ticket.scope,
                path,
                &mut self.wire.cost.listed,
                &mut |key, pair| {
                    if branches.len() < 64
                        && let Listing::Branch(children) = &pair[group]
                    {
                        branches.insert(key, children.clone());
                    }
                },
            )?;
            if group == PROOFS { proofs } else { live }
        };
        let page = self.wire.frame(&outgoing, true)?;
        if page.hash() != expected {
            return Err(Error::Invalid);
        }
        match page {
            Listing::Leaf(ids) => {
                let high = path.high();
                if ids.len() > MAX_BUCKET
                    || ids.iter().any(|id| *id < path.low || *id > high)
                    || !ids.windows(2).all(|w| w[0] < w[1])
                {
                    return Err(Error::Invalid);
                }
                self.wire.cost.max_leaf = self.wire.cost.max_leaf.max(ids.len());
                self.wire.cost.ids += ids.len();
                self.reconcile(group, ids, unseen)
            }
            Listing::Branch(children) => {
                if children.len() != FANOUT {
                    return Err(Error::Invalid);
                }
                self.wire.cost.splits += 1;
                let mut pending = false;
                let empty = empty();
                for (i, hash) in children.into_iter().enumerate() {
                    if hash != empty {
                        pending |= self.walk(group, path.child(i)?, hash, unseen, branches)?;
                    }
                    if self.reader.store.closed()? {
                        break;
                    }
                }
                Ok(pending)
            }
        }
    }
}

fn roots(h: &Hashes) -> [Id; 2] {
    h.each_ref().map(|g| digest(&encode(g)))
}

pub fn visit(
    source: &mut Node,
    reader: &mut Node,
    scope: Scope,
    wal_path: Option<&Path>,
    send: impl FnMut(bool, &[u8]) -> Vec<u8>,
) -> Result<Cost> {
    let mut ticket = source.ticket(reader, scope)?;
    let mut wire = Wire {
        send,
        turn: Traffic::default(),
        cost: Cost {
            turns: 1,
            ..Cost::default()
        },
        wal_path: wal_path.map(Path::to_owned),
    };
    let hashes = prepare(source, ticket, &mut wire.cost)?;
    let current = roots(&hashes);
    ticket.digest = seal(RECEIPT, ticket, &encode(&current));
    let (received, remote) = wire.frame(&(ticket, current), true)?;
    if received != ticket || seal(RECEIPT, received, &encode(&remote)) != received.digest {
        return Err(Error::Invalid);
    }
    let previous = load(reader, RECEIPT, ticket)?.unwrap_or_else(blank);
    let prior = roots(&previous);
    if prior == remote {
        return Ok(wire.cost);
    }
    let mut exchange = Visit {
        source,
        reader,
        ticket,
        wire,
    };
    if let Some(completed) = exchange.compare_roots(&hashes, remote, &[previous])? {
        save(exchange.reader, RECEIPT, ticket, &completed)?;
        exchange.wire.sample_wal();
    }
    Ok(exchange.wire.cost)
}

impl<F: FnMut(bool, &[u8]) -> Vec<u8>> Visit<'_, F> {
    fn read_group(&mut self, group: usize, hashes: &Hashes, expected: Id) -> Result<Vec<Id>> {
        self.request(group as u8)?;
        let next = self.wire.frame(&hashes[group], true)?;
        if next.len() != PARTS || digest(&encode(&next)) != expected {
            return Err(Error::Invalid);
        }
        Ok(next)
    }

    // Only hashes already proved against retained rows can skip an ID walk.
    // Return no completion receipt if a withdrawal terminates the visit.
    fn compare_roots(
        &mut self,
        hashes: &Hashes,
        remote: [Id; 2],
        known: &[Hashes],
    ) -> Result<Option<Hashes>> {
        let empty = empty();
        let mut completed = blank();
        let none = roots(&completed);
        for group in [PROOFS, LIVE] {
            if remote[group] == none[group] {
                continue;
            }
            if let Some(found) = known
                .iter()
                .find(|set| digest(&encode(&set[group])) == remote[group])
            {
                completed[group].clone_from(&found[group]);
                continue;
            }
            let next = self.read_group(group, hashes, remote[group])?;
            let mut pending = Vec::new();
            for (prefix, &hash) in next.iter().enumerate() {
                if hash == empty || known.iter().any(|set| set[group][prefix] == hash) {
                    continue;
                }
                let path = Prefix::top(prefix as u8);
                if self.descend(group, path, hash, false)? {
                    pending.push((path, hash));
                }
                if self.reader.store.closed()? {
                    return Ok(None);
                }
            }
            for (path, hash) in pending {
                self.descend(group, path, hash, true)?;
                if self.reader.store.closed()? {
                    return Ok(None);
                }
            }
            completed[group] = next;
        }
        self.source.current(self.reader, self.ticket)?;
        self.reader.admit(self.ticket.scope)?;
        Ok(Some(completed))
    }
}
