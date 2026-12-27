//! Stage four. Reuse evidence of local possession across matching catalogs.
//! The ticket, eligibility checks and observations always belong to this visit.
use super::*;
use std::collections::VecDeque;

pub const INLINE: usize = 4;
// One Offer is a 32-byte ID and a status byte. Compare the encoded lists
// against a single array of 256 hashes, including equal vector framing.
pub const SHORT: usize = PARTS * 32 / 33;
pub const ROOTS: usize = 32;
pub const DETAILS: usize = 4;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mode {
    Inline,
    Compact,
    Partitioned,
}

#[derive(Debug)]
pub struct Report {
    pub mode: Mode,
    pub cost: Cost,
    pub hit: bool,
}

#[derive(Serialize, Deserialize)]
enum Summary {
    Inline(Vec<Offer>),
    Compact(u16, Id),
    Partitioned(u32, [Id; 2]),
}

pub fn install(node: &mut Node) -> Result<()> {
    super::install(node)?;
    let tx = node.store.db.transaction()?;
    tx.execute_batch(include_str!("multisource.sql"))?;
    tx.commit()?;
    Ok(())
}

// Reusable short lists avoid asking another supplier for identical IDs.
// They are hints only. Recheck every item against current retained evidence.
#[derive(Default)]
pub struct Session {
    owner: Option<(u64, Scope)>,
    short: VecDeque<(Id, Vec<Offer>)>,
    // Optional direct availability check for one open object on large catalogs.
    pub watch: Option<Id>,
}

impl Session {
    pub fn lists(&self) -> usize {
        self.short.len()
    }

    fn bind(&mut self, ticket: Ticket) {
        let owner = Some((ticket.admission, ticket.scope));
        if self.owner != owner {
            self.short.clear();
            self.owner = owner;
        }
    }

    fn remember(&mut self, key: Id, offers: Vec<Offer>, contributed: bool) {
        if self.short.len() == SOURCES {
            if !contributed {
                return;
            }
            self.short.pop_front();
        }
        self.short.push_back((key, offers));
    }
}

fn set_key(t: Ticket, roots: [Id; 2]) -> Id {
    digest(&encode(&(
        "local-sets-v1",
        t.reader,
        t.topic,
        t.scope,
        roots,
    )))
}

fn check_sum(key: Id, parts: &Option<Vec<u8>>) -> Id {
    digest(&encode(&("local-sets-row-v1", key, parts)))
}

fn known_sets(reader: &Node, t: Ticket, target: Id) -> Result<Option<Vec<Hashes>>> {
    // On an exact match validate only that row. On a miss consult at most
    // four full sets of prefix hashes. Root-only entries cannot skip a prefix.
    let db = &reader.store.db;
    if let Some((payload, stored)) = db
        .query_row(
            "SELECT parts,check_sum FROM relay_sets WHERE root=?",
            [target],
            |r| Ok((r.get(0)?, r.get::<_, Id>(1)?)),
        )
        .optional()?
        && check_sum(target, &payload) == stored
    {
        return Ok(None);
    }
    let mut query = db.prepare_cached(
        "SELECT root,parts,check_sum FROM relay_sets WHERE parts IS NOT NULL ORDER BY seq DESC LIMIT ?",
    )?;
    let mut rows = query.query([DETAILS as i64])?;
    let mut known = Vec::new();
    while let Some(row) = rows.next()? {
        let key: Id = row.get(0)?;
        let bytes: Option<Vec<u8>> = row.get(1)?;
        let stored: Id = row.get(2)?;
        if check_sum(key, &bytes) != stored {
            continue;
        }
        if let Some(payload) = bytes
            && let Ok(parts) = decode::<Hashes>(&payload)
            && parts.iter().all(|p| p.len() == PARTS)
            && set_key(t, roots(&parts)) == key
        {
            known.push(parts);
        }
    }
    Ok(Some(known))
}

fn retain(reader: &mut Node, key: Id, parts: &Hashes, contributed: bool) -> Result<()> {
    // FIFO writes only on admission. Once full, a sweep of already-covered
    // catalogs must not evict the next useful entry at every encounter.
    // A miss for an existing key means the stored row failed validation.
    let db = &mut reader.store.db;
    let (rows, details): (u32, u32) = db.query_row(
        "SELECT count(*),count(parts) FROM relay_sets WHERE root<>?",
        [key],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    if rows as usize >= ROOTS && !contributed {
        return Ok(());
    }
    let tx = db.transaction()?;
    tx.execute("DELETE FROM relay_sets WHERE root=?", [key])?;
    if rows as usize >= ROOTS {
        tx.execute(
            "DELETE FROM relay_sets WHERE seq=(SELECT min(seq) FROM relay_sets)",
            [],
        )?;
    }
    let keep_detail = contributed || (details as usize) < DETAILS;
    if keep_detail {
        let victim = tx
            .query_row(
                "SELECT root FROM relay_sets WHERE parts IS NOT NULL
             ORDER BY seq DESC LIMIT 1 OFFSET ?",
                [(DETAILS - 1) as i64],
                |r| r.get::<_, Id>(0),
            )
            .optional()?;
        if let Some(v) = victim {
            tx.execute(
                "UPDATE relay_sets SET parts=NULL,check_sum=? WHERE root=?",
                params![check_sum(v, &None), v],
            )?;
        }
    }
    let payload = keep_detail.then(|| encode(parts));
    tx.execute(
        "INSERT INTO relay_sets(root,parts,check_sum) VALUES(?,?,?)",
        params![key, &payload, check_sum(key, &payload)],
    )?;
    tx.commit()?;
    Ok(())
}

fn list_key(ticket: Ticket, offers: &[Offer]) -> Id {
    digest(&encode(&(
        "short-v1",
        ticket.reader,
        ticket.topic,
        ticket.scope,
        offers,
    )))
}

impl<F: FnMut(bool, &[u8]) -> Vec<u8>> Visit<'_, F> {
    fn reconcile_offers(&mut self, offers: &[Offer]) -> Result<()> {
        let controls: Vec<Id> = offers.iter().filter(|o| o.control).map(|o| o.id).collect();
        if self.reconcile(PROOFS, controls.clone(), false)? {
            self.reconcile(PROOFS, controls, true)?;
        }
        if self.reader.store.closed()? {
            return Ok(());
        }
        self.reconcile(
            LIVE,
            offers.iter().filter(|o| !o.control).map(|o| o.id).collect(),
            false,
        )?;
        self.source.current(self.reader, self.ticket)?;
        self.reader.admit(self.ticket.scope)
    }

    fn short_inventory(&mut self, offers: &[Offer], now: u64) -> Result<()> {
        self.reconcile_offers(offers)?;
        self.reader.remember(self.ticket, now, offers)
    }

    // Without previous evidence, ask for one bounded list instead of a
    // request per occupied prefix. At this size every prefix is a leaf.
    fn cold_list(&mut self, count: usize, remote: [Id; 2]) -> Result<Hashes> {
        self.request(())?;
        let flat = self.source.store.range(
            self.ticket.scope,
            [0; 32],
            [255; 32],
            (MAX_BUCKET + 1) as i64,
        )?;
        if flat.len() != count {
            return Err(Error::Stale);
        }
        self.wire.cost.listed += flat.len();
        let offers = self.wire.frame(&flat, true)?;
        if offers.len() != count {
            return Err(Error::Invalid);
        }
        self.wire.cost.ids += count;
        let mut hashes = blank();
        for group in offers.chunk_by(|a, b| a.control == b.control && a.id[0] == b.id[0]) {
            let first = group[0];
            let ids: Vec<_> = group.iter().map(|o| o.id).collect();
            let slot = &mut hashes[usize::from(!first.control)][first.id[0] as usize];
            if *slot != empty() || !ids.windows(2).all(|w| w[0] < w[1]) {
                return Err(Error::Invalid);
            }
            *slot = digest(&encode(&ids));
        }
        if roots(&hashes) != remote {
            return Err(Error::Invalid);
        }
        self.reconcile_offers(&offers)?;
        Ok(hashes)
    }

    // For a live-only bootstrap, pack consecutive *complete* prefixes into
    // one page. The extra row identifies the first prefix to leave out.
    // Mixed inventories still use the two-pass proof walk before live data.
    fn cold_live_pages(&mut self, hashes: &Hashes, expected: Id, count: usize) -> Result<Hashes> {
        let next = self.read_group(LIVE, hashes, expected)?;
        let mut start = 0;
        while start < PARTS {
            let path = Prefix::top(start as u8);
            self.request((*b"range", start as u8))?;
            let rows = self.source.store.range(
                self.ticket.scope,
                path.low,
                [255; 32],
                (MAX_BUCKET + 1) as i64,
            )?;
            self.wire.cost.listed += rows.len();
            if rows.iter().any(|o| o.control) {
                return Err(Error::Stale);
            }
            let stop = rows.get(MAX_BUCKET).map_or(PARTS, |o| o.id[0] as usize);
            let page: Vec<_> = rows
                .into_iter()
                .take_while(|o| (o.id[0] as usize) < stop)
                .map(|o| o.id)
                .collect();
            let (end, ids) = self.wire.frame(&(stop as u16, page), true)?;
            let end = end as usize;
            if !(start..=PARTS).contains(&end)
                || ids.len() > MAX_BUCKET
                || !ids.windows(2).all(|p| p[0] < p[1])
                || ids
                    .iter()
                    .any(|id| !(start..end).contains(&(id[0] as usize)))
            {
                return Err(Error::Invalid);
            }
            if end == start {
                // Even a single prefix overflows. Revisit its full subtree.
                self.descend(LIVE, path, next[start], false)?;
                start += 1;
                continue;
            }
            let mut rest = ids.as_slice();
            for (prefix, &hash) in next.iter().enumerate().take(end).skip(start) {
                let len = rest.partition_point(|id| id[0] as usize == prefix);
                let (bucket, tail) = rest.split_at(len);
                if digest(&encode(&bucket)) != hash {
                    return Err(Error::Invalid);
                }
                rest = tail;
            }
            self.wire.cost.ids += ids.len();
            self.reconcile(LIVE, ids, false)?;
            start = end;
        }
        if self.wire.cost.ids != count {
            return Err(Error::Invalid);
        }
        self.source.current(self.reader, self.ticket)?;
        self.reader.admit(self.ticket.scope)?;
        Ok([vec![empty(); PARTS], next])
    }

    fn observe(&mut self, id: Id, now: u64) -> Result<()> {
        // No implicit query for unlisted objects. The explicit watch is
        // restricted to one locally known live comment and charged on wire.
        let offer = Offer { id, control: false };
        if !self.reader.store.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM objects WHERE id=? AND NOT post)",
            [id],
            |r| r.get::<_, bool>(0),
        )? {
            return Ok(());
        }
        self.request((*b"watch", id))?;
        let available = self
            .source
            .store
            .range(self.ticket.scope, id, id, 2)?
            .contains(&offer);
        if self.wire.frame(&available, true)? != available {
            return Err(Error::Invalid);
        }
        if available {
            self.reader.remember(self.ticket, now, &[offer])?;
        }
        Ok(())
    }
}

pub fn visit(
    source: &mut Node,
    reader: &mut Node,
    scope: Scope,
    session: &mut Session,
    now: u64,
    send: impl FnMut(bool, &[u8]) -> Vec<u8>,
) -> Result<Report> {
    reader.coverage.remove(&(source.store.device, scope));
    let mut ticket = source.ticket(reader, scope)?;
    if !matches!(scope,Scope::Comments(id) if source.store.grant()?==Some(id)) {
        return Err(Error::Denied);
    }
    session.bind(ticket);
    let mut wire = Wire {
        send,
        turn: Traffic::default(),
        cost: Cost {
            turns: 1,
            ..Cost::default()
        },
        wal_path: None,
    };
    let closed = source.store.closed()?;
    let count: u32 = source
        .store
        .db
        .query_row("SELECT visible FROM relay_size", [], |r| r.get(0))?;
    let mut flat = Vec::new();
    let mut parts = None;
    let summary = if closed || count as usize <= SHORT {
        flat = source
            .store
            .range(scope, [0; 32], [255; 32], (SHORT + 1) as i64)?;
        if flat.len() > SHORT || (!closed && flat.len() != count as usize) {
            return Err(Error::Stale);
        }
        wire.cost.listed += flat.len();
        if flat.len() <= INLINE {
            Summary::Inline(flat.clone())
        } else {
            Summary::Compact(flat.len() as u16, list_key(ticket, &flat))
        }
    } else {
        let hashes = prepare(source, ticket, &mut wire.cost)?;
        let summary = Summary::Partitioned(count, roots(&hashes));
        parts = Some(hashes);
        summary
    };

    // The announcement replaces the initial ticket digest. Both endpoints
    // derive the request ticket from the same serialized header.
    let header = (
        ticket.source,
        ticket.reader,
        ticket.topic,
        ticket.scope,
        ticket.publication,
        ticket.admission,
        summary,
    );
    ticket.digest = digest(&encode(&header));
    let received = wire.frame(&header, true)?;
    if digest(&encode(&received)) != ticket.digest {
        return Err(Error::Invalid);
    }
    let mut x = Visit {
        source,
        reader,
        ticket,
        wire,
    };
    let mut hit = false;
    let mode = match received.6 {
        Summary::Inline(offers) => {
            if offers.len() > INLINE {
                return Err(Error::Invalid);
            }
            x.wire.cost.ids += offers.len();
            x.short_inventory(&offers, now)?;
            Mode::Inline
        }
        Summary::Compact(n, key) => {
            let cached = session.short.iter().find(|(k, _)| *k == key);
            let offers = if let Some((_, ids)) = cached {
                hit = true;
                ids.clone()
            } else {
                x.request(())?;
                let ids = x.wire.frame(&flat, true)?;
                x.wire.cost.ids += ids.len();
                ids
            };
            if offers.len() != n as usize
                || offers.len() > SHORT
                || list_key(ticket, &offers) != key
            {
                return Err(Error::Invalid);
            }
            x.short_inventory(&offers, now)?;
            if !hit && !x.reader.store.closed()? {
                session.remember(key, offers, x.wire.cost.bodies + x.wire.cost.proofs > 0);
            }
            Mode::Compact
        }
        Summary::Partitioned(count, remote) => {
            let key = set_key(ticket, remote);
            if let Some(known) = known_sets(x.reader, ticket, key)? {
                let hashes = parts.ok_or(Error::Invalid)?;
                let completed = if known.is_empty() && count as usize <= MAX_BUCKET {
                    Some(x.cold_list(count as usize, remote)?)
                } else if known.is_empty() && remote[PROOFS] == roots(&blank())[PROOFS] {
                    Some(x.cold_live_pages(&hashes, remote[LIVE], count as usize)?)
                } else {
                    x.compare_roots(&hashes, remote, &known)?
                };
                if let Some(complete) = completed {
                    let useful = x.wire.cost.bodies + x.wire.cost.proofs > 0;
                    retain(x.reader, key, &complete, useful)?;
                }
            } else {
                hit = true;
            }
            if let Some(id) = session.watch
                && !x.reader.store.closed()?
            {
                x.observe(id, now)?;
            }
            Mode::Partitioned
        }
    };
    x.source.current(x.reader, ticket)?;
    Ok(Report {
        mode,
        cost: x.wire.cost,
        hit,
    })
}
