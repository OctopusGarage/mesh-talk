//! Second experiment. One source index, one disposable reader checkpoint.
//! The two endpoints exchange serialized summaries, ID lists and signed pages.
use super::*;

#[path = "adaptive.rs"]
pub mod adaptive;

const PARTS: usize = 256;
const MAX_BUCKET: usize = 960;
const PROOFS: usize = 0;
const LIVE: usize = 1;

#[derive(Default, Debug)]
pub struct Cost {
    pub bytes: usize,
    pub ids: usize,
    pub bodies: usize,
    pub proofs: usize,
    pub frames: usize,
    pub turns: usize,
    pub max_turn: usize,
    pub max_frame: usize,
    pub indexed: usize,
    pub listed: usize,
    pub lookups: usize,
    pub wal: u64,
    pub splits: usize,
    pub max_leaf: usize,
}

type Hashes = [Vec<Id>; 2];

fn empty() -> Id {
    digest(&encode(&Vec::<Id>::new()))
}
fn blank() -> Hashes {
    [vec![empty(); PARTS], vec![empty(); PARTS]]
}

fn bucket(source: &Node, scope: Scope, prefix: u8) -> Result<[Vec<Id>; 2]> {
    let (mut low, mut high) = ([0; 32], [255; 32]);
    low[0] = prefix;
    high[0] = prefix;
    let offers = source
        .store
        .range(scope, low, high, (MAX_BUCKET + 1) as i64)?;
    if offers.len() > MAX_BUCKET {
        return Err(Error::Full);
    }
    let mut groups = [Vec::new(), Vec::new()];
    for offer in offers {
        groups[usize::from(!offer.control)].push(offer.id);
    }
    Ok(groups)
}

// No retained list of object IDs. The source can share this index between
// readers eligible for the same scope in this single-policy fixture.
#[derive(Default)]
pub struct Directory {
    binding: Option<(u64, u64, Scope)>,
    hashes: Hashes,
    roots: [Id; 2],
    dirty: Vec<bool>,
}

fn binding(n: &Node, scope: Scope) -> (u64, u64, Scope) {
    (n.publication, n.store.db.total_changes(), scope)
}

impl Directory {
    // Only a successful mutation of one comment can use the narrow invalidation.
    // Any untracked write, reopening or policy transition forces a full rebuild.
    fn mark(&mut self, before: (u64, u64, Scope), source: &Node, id: Id) {
        if self.binding == Some(before) {
            self.dirty[id[0] as usize] = true;
            self.binding = Some(binding(source, before.2));
        }
    }

    pub fn choose(&mut self, source: &mut Node, scope: Scope, id: Id, keep: Keep) -> Result<()> {
        let before = binding(source, scope);
        source.keep(id, keep)?;
        if source.publication != before.0 {
            self.mark(before, source, id);
        }
        Ok(())
    }

    pub fn deletion(
        &mut self,
        source: &mut Node,
        writer: &Node,
        scope: Scope,
        id: Id,
    ) -> Result<()> {
        let before = binding(source, scope);
        let (ticket, _) = writer.start(source, scope)?;
        let want = [Offer { id, control: true }];
        let page = writer.release(source, ticket, &want)?;
        source.commit(writer.store.device, ticket, &want, &page)?;
        if page[0].post_revision().is_none() {
            self.mark(before, source, id);
        }
        Ok(())
    }

    fn prepare(&mut self, n: &Node, scope: Scope, cost: &mut Cost) -> Result<()> {
        let key = binding(n, scope);
        if self.binding != Some(key) {
            self.binding = None;
            self.hashes = blank();
            self.dirty = vec![true; PARTS];
        }
        if !self.dirty.contains(&true) {
            return Ok(());
        }
        for (prefix, dirty) in self.dirty.iter_mut().enumerate() {
            if !*dirty {
                continue;
            }
            for (group, ids) in bucket(n, scope, prefix as u8)?.iter().enumerate() {
                cost.indexed += ids.len();
                self.hashes[group][prefix] = digest(&encode(ids));
            }
            *dirty = false;
        }
        self.roots = self.hashes.each_ref().map(|hashes| digest(&encode(hashes)));
        self.binding = Some(key);
        Ok(())
    }
}

#[derive(Default)]
pub struct Checkpoint {
    // Reader-local proof of previously completed comparisons. No sender
    // generation here: after a reconnect we still verify the fresh roots.
    owner: Option<(Device, Device, u64, Scope)>,
    hashes: Hashes,
    roots: [Id; 2],
}

struct Wire<F> {
    send: F,
    turn: Traffic,
    cost: Cost,
    wal_path: Option<std::path::PathBuf>,
}

impl<F: FnMut(bool, &[u8]) -> Vec<u8>> Wire<F> {
    fn frame<T: Serialize + DeserializeOwned>(&mut self, value: &T, to_reader: bool) -> Result<T> {
        let before = self.turn.bytes;
        let v = self.turn.send(value, &mut self.send, to_reader)?;
        let len = self.turn.bytes - before;
        self.cost.max_frame = self.cost.max_frame.max(len);
        self.cost.max_turn = self.cost.max_turn.max(self.turn.bytes);
        self.cost.frames += 1;
        self.cost.bytes += len;
        Ok(v)
    }

    // A turn can end only before a request. Rebind the next turn to the same
    // snapshot, and reserve enough for a bounded request and one full reply.
    fn reserve(&mut self, ticket: Ticket) -> Result<()> {
        if self.turn.bytes + FRAME + 1024 > TURN {
            self.turn = Traffic::default();
            self.cost.turns += 1;
            if self.frame(&ticket, true)? != ticket {
                return Err(Error::Stale);
            }
        }
        Ok(())
    }

    fn sample_wal(&mut self) {
        if let Some(p) = &self.wal_path {
            self.cost.wal = self.cost.wal.max(p.metadata().map_or(0, |m| m.len()));
        }
    }
}

struct Visit<'a, F> {
    source: &'a Node,
    reader: &'a mut Node,
    ticket: Ticket,
    wire: Wire<F>,
}

impl<F: FnMut(bool, &[u8]) -> Vec<u8>> Visit<'_, F> {
    fn request<T: Serialize + DeserializeOwned + PartialEq>(&mut self, arg: T) -> Result<()> {
        self.source.current(self.reader, self.ticket)?;
        self.reader.admit(self.ticket.scope)?;
        self.wire.reserve(self.ticket)?;
        let req = (self.ticket, arg);
        if self.wire.frame(&req, false)? != req {
            return Err(Error::Invalid);
        }
        Ok(())
    }

    fn fetch(&mut self, missing: &[Offer]) -> Result<()> {
        for page in missing.chunks(PAGE) {
            self.request(page.to_vec())?;
            let mut reply = Vec::new();
            for offer in page {
                // The memoized summaries never grant read access.
                let id = offer.id;
                if !self
                    .source
                    .store
                    .range(self.ticket.scope, id, id, 2)?
                    .contains(offer)
                {
                    return Err(Error::Denied);
                }
                reply.push(self.source.store.read(*offer)?.ok_or(Error::Stale)?);
            }
            self.source.current(self.reader, self.ticket)?;
            let received = self.wire.frame(&reply, true)?;
            self.reader
                .commit(self.source.store.device, self.ticket, page, &received)?;
            self.wire.sample_wal();
            self.wire.cost.proofs += page.iter().filter(|o| o.control).count();
            self.wire.cost.bodies += page.iter().filter(|o| !o.control).count();
        }
        Ok(())
    }

    fn compare(&mut self, group: usize, prefix: u8, hash: Id, unseen: bool) -> Result<bool> {
        self.request((group as u8, prefix))?;
        let mut lists = bucket(self.source, self.ticket.scope, prefix)?;
        self.wire.cost.listed += lists.iter().map(Vec::len).sum::<usize>();
        let ids = self.wire.frame(&std::mem::take(&mut lists[group]), true)?;
        if ids.len() > MAX_BUCKET
            || digest(&encode(&ids)) != hash
            || ids.iter().any(|id| id[0] != prefix)
            || !ids.windows(2).all(|w| w[0] < w[1])
        {
            return Err(Error::Invalid);
        }
        self.wire.cost.ids += ids.len();
        self.reconcile(group, ids, unseen)
    }

    fn reconcile(&mut self, group: usize, ids: Vec<Id>, unseen: bool) -> Result<bool> {
        let mut pending = false;
        let mut missing = Vec::new();
        for id in ids {
            let offer = Offer {
                id,
                control: group == PROOFS,
            };
            self.wire.cost.lookups += 1;
            if self.reader.store.has(offer)? {
                continue;
            }
            if offer.control && !unseen && !self.reader.store.has(Offer { id, control: false })? {
                pending = true;
            } else {
                missing.push(offer);
            }
        }
        self.fetch(&missing)?;
        Ok(pending)
    }
}

pub fn visit(
    source: &Node,
    reader: &mut Node,
    scope: Scope,
    index: &mut Directory,
    progress: &mut Checkpoint,
    wal_path: Option<&Path>,
    send: impl FnMut(bool, &[u8]) -> Vec<u8>,
) -> Result<Cost> {
    if !matches!(scope, Scope::Comments(_)) {
        return Err(Error::Denied);
    }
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
    index.prepare(source, scope, &mut wire.cost)?;
    let bind = |t: Ticket, roots: [Id; 2]| {
        digest(&encode(&(
            "parts-v1", t.source, t.reader, t.topic, t.scope, roots,
        )))
    };
    ticket.digest = bind(ticket, index.roots);
    let (header, roots) = wire.frame(&(ticket, index.roots), true)?;
    if header != ticket || bind(header, roots) != header.digest {
        return Err(Error::Invalid);
    }
    let owner = (ticket.source, ticket.reader, ticket.admission, scope);
    if progress.owner != Some(owner) {
        progress.owner = Some(owner);
        progress.hashes = blank();
        progress.roots = progress.hashes.each_ref().map(|h| digest(&encode(h)));
    }
    let mut visit = Visit {
        source,
        reader,
        ticket,
        wire,
    };
    let empty = empty();
    for group in [PROOFS, LIVE] {
        if roots[group] == progress.roots[group] {
            continue;
        }
        visit.request(group as u8)?;
        let hashes = visit.wire.frame(&index.hashes[group], true)?;
        if hashes.len() != PARTS || digest(&encode(&hashes)) != roots[group] {
            return Err(Error::Invalid);
        }
        let mut pending = Vec::new();
        for (prefix, &hash) in hashes.iter().enumerate() {
            if hash == empty || hash == progress.hashes[group][prefix] {
                continue;
            }
            if visit.compare(group, prefix as u8, hash, false)? {
                pending.push((prefix as u8, hash));
            }
            if visit.reader.store.closed()? {
                return Ok(visit.wire.cost);
            }
        }
        // Give all known replacements priority, even across distinct buckets.
        for (prefix, hash) in pending {
            visit.compare(group, prefix, hash, true)?;
            if visit.reader.store.closed()? {
                return Ok(visit.wire.cost);
            }
        }
        source.current(visit.reader, ticket)?;
        progress.hashes[group] = hashes;
        progress.roots[group] = roots[group];
    }
    Ok(visit.wire.cost)
}
