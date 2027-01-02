//! One explicit pull. No persistent cursor, polling or peer-to-peer counts.
use super::{model::*, store::*};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
    collections::HashMap,
    path::Path,
    sync::atomic::{AtomicU64, Ordering},
};

const PAGE: usize = 4;
pub const TURN: usize = 256 * 1024;
const TTL: u64 = 60;
const SOURCES: usize = 32;

#[path = "partitioned.rs"]
pub mod partitioned;

fn generation() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Ticket {
    source: Device,
    reader: Device,
    topic: Topic,
    scope: Scope,
    publication: u64,
    admission: u64,
    digest: Id,
}

impl Ticket {
    fn fingerprint(&self, offers: &[Offer]) -> Id {
        digest(&encode(&(
            "relay-v1",
            self.source,
            self.reader,
            self.topic,
            self.scope,
            offers,
        )))
    }
}

struct Coverage {
    ticket: Ticket,
    seen: u64,
    live: Vec<Id>,
}

pub struct Node {
    pub store: Store,
    sharing: bool,
    publication: u64,
    admission: u64,
    coverage: HashMap<(Device, Scope), Coverage>,
}

impl Node {
    pub fn open(path: &Path, device: Device, topic: Topic) -> Result<Self> {
        Ok(Self {
            store: Store::open(path, device, topic)?,
            sharing: false,
            publication: generation(),
            admission: generation(),
            coverage: HashMap::new(),
        })
    }

    fn reset(&mut self) {
        self.publication = generation();
        self.admission = generation();
        self.coverage.clear();
    }

    pub fn share(&mut self, on: bool) {
        if on != self.sharing {
            self.sharing = on;
            self.reset();
        }
    }

    pub fn publish(&mut self, object: &Object) -> Result<()> {
        self.store
            .apply(self.store.device, std::slice::from_ref(object))?;
        self.publication = generation();
        self.coverage.clear();
        Ok(())
    }

    pub fn keep(&mut self, id: Id, keep: Keep) -> Result<()> {
        if self.store.keep(id, keep)? {
            self.publication = generation();
        }
        Ok(())
    }

    pub fn clear_cache(&mut self) -> Result<usize> {
        let n = self.store.clear_cache()?;
        self.reset();
        Ok(n)
    }

    pub fn disconnect(&mut self, device: Device) {
        self.coverage.retain(|(d, _), _| *d != device);
        self.admission = generation();
    }

    pub fn sources(&self, id: Id, now: u64) -> usize {
        self.coverage
            .values()
            .filter(|c| now.saturating_sub(c.seen) < TTL && c.live.contains(&id))
            .count()
    }

    pub fn offers(&self, scope: Scope) -> Result<Vec<Offer>> {
        if !self.sharing {
            return Err(Error::Denied);
        }
        self.store.catalog(scope)
    }

    fn admit(&self, scope: Scope) -> Result<()> {
        if let Scope::Comments(id) = scope
            && (self.store.grant()? != Some(id) || self.store.closed()?)
        {
            return Err(Error::Denied);
        }
        Ok(())
    }

    pub fn start(&self, reader: &Node, scope: Scope) -> Result<(Ticket, Vec<Offer>)> {
        let mut ticket = self.ticket(reader, scope)?;
        let offers = self.offers(scope)?;
        ticket.digest = ticket.fingerprint(&offers);
        Ok((ticket, offers))
    }

    fn ticket(&self, reader: &Node, scope: Scope) -> Result<Ticket> {
        if !self.sharing
            || self.store.device == reader.store.device
            || self.store.topic != reader.store.topic
        {
            return Err(Error::Denied);
        }
        reader.admit(scope)?;
        Ok(Ticket {
            source: self.store.device,
            reader: reader.store.device,
            topic: self.store.topic,
            scope,
            publication: self.publication,
            admission: reader.admission,
            digest: [0; 32],
        })
    }

    // The authenticated endpoints and generation are local session state.
    // Recheck even if the caller still has a byte-identical old manifest.
    fn current(&self, reader: &Node, ticket: Ticket) -> Result<()> {
        if !self.sharing
            || ticket.source != self.store.device
            || ticket.reader != reader.store.device
            || self.publication != ticket.publication
            || reader.admission != ticket.admission
            || self.store.topic != ticket.topic
            || reader.store.topic != ticket.topic
        {
            return Err(Error::Stale);
        }
        Ok(())
    }

    pub fn release(&self, reader: &Node, ticket: Ticket, want: &[Offer]) -> Result<Vec<Object>> {
        self.current(reader, ticket)?;
        reader.admit(ticket.scope)?;
        if want.is_empty() || want.len() > PAGE {
            return Err(Error::Denied);
        }
        let offers = self.offers(ticket.scope)?;
        if ticket.fingerprint(&offers) != ticket.digest {
            return Err(Error::Stale);
        }
        let mut objects = Vec::new();
        for (index, offer) in want.iter().enumerate() {
            if !offers.contains(offer) || want[..index].contains(offer) {
                return Err(Error::Denied);
            }
            objects.push(self.store.read(*offer)?.ok_or(Error::Stale)?);
        }
        Ok(objects)
    }

    pub fn commit(
        &mut self,
        source: Device,
        ticket: Ticket,
        want: &[Offer],
        items: &[Object],
    ) -> Result<()> {
        if ticket.reader != self.store.device
            || ticket.source != source
            || self.admission != ticket.admission
            || self.store.topic != ticket.topic
        {
            return Err(Error::Stale);
        }
        self.admit(ticket.scope)?;
        if items.len() > PAGE || !items.iter().map(Offer::from).eq(want.iter().copied()) {
            return Err(Error::Invalid);
        }
        for item in items {
            match (ticket.scope, item.header.kind) {
                (Scope::Post, Kind::Post(_)) => {}
                (Scope::Comments(g), Kind::Comment { grant, .. }) if g == grant => {}
                (Scope::Comments(_), Kind::Post(_)) if item.terminal() => {}
                _ => return Err(Error::Denied),
            }
        }
        let before = self.store.db.total_changes();
        self.store.apply(source, items)?;
        if before != self.store.db.total_changes()
            && items
                .iter()
                .any(|o| o.terminal() || o.post_revision().is_some())
        {
            self.publication = generation();
            self.coverage.clear();
        }
        Ok(())
    }

    fn remember(&mut self, ticket: Ticket, seen: u64, offers: &[Offer]) -> Result<()> {
        let mut live = Vec::new();
        if !self.store.closed()? {
            for offer in offers.iter().filter(|x| !x.control) {
                let usable: bool = self.store.db.query_row(
                    "SELECT EXISTS(SELECT 1 FROM objects WHERE id=? AND
                     (NOT post OR id=(SELECT head FROM profile)))",
                    [offer.id],
                    |r| r.get(0),
                )?;
                if usable {
                    live.push(offer.id);
                }
            }
        }
        if self.coverage.len() >= SOURCES {
            let oldest = *self.coverage.iter().min_by_key(|(_, c)| c.seen).unwrap().0;
            self.coverage.remove(&oldest);
        }
        self.coverage.insert(
            (ticket.source, ticket.scope),
            Coverage { ticket, seen, live },
        );
        Ok(())
    }
}

#[derive(Default, Debug)]
pub struct Traffic {
    pub ids: usize,
    pub bodies: usize,
    pub proofs: usize,
    pub bytes: usize,
    pub frames: usize,
    pub more: bool,
}

impl Traffic {
    fn send<T: Serialize + DeserializeOwned>(
        &mut self,
        value: &T,
        send: &mut impl FnMut(bool, &[u8]) -> Vec<u8>,
        to_reader: bool,
    ) -> Result<T> {
        let bytes = encode(value);
        if bytes.len() > FRAME || self.bytes + bytes.len() > TURN {
            return Err(Error::Full);
        }
        self.frames += 1;
        self.bytes += bytes.len();
        decode(&send(to_reader, &bytes))
    }
}

pub fn pull(source: &Node, reader: &mut Node, scope: Scope, now: u64) -> Result<Traffic> {
    exchange(source, reader, scope, now, |_, bytes| bytes.to_vec())
}

pub fn exchange(
    source: &Node,
    reader: &mut Node,
    scope: Scope,
    now: u64,
    mut send: impl FnMut(bool, &[u8]) -> Vec<u8>,
) -> Result<Traffic> {
    let mut traffic = Traffic::default();
    let key = (source.store.device, scope);
    let (ticket, snapshot) = match source.start(reader, scope) {
        Ok(pair) => pair,
        Err(e) => {
            reader.coverage.remove(&key);
            return Err(e);
        }
    };
    let received = traffic.send(&ticket, &mut send, true)?;
    if received != ticket {
        return Err(Error::Invalid);
    }
    if let Some(entry) = reader.coverage.get_mut(&key)
        && entry.ticket == received
    {
        entry.seen = now;
        return Ok(traffic);
    }
    reader.coverage.remove(&key);
    let mut checked = Vec::new();
    for page in snapshot.chunks(PAGE) {
        source.current(reader, ticket)?;
        let ids = traffic.send(&page.to_vec(), &mut send, true)?;
        if ids != page {
            return Err(Error::Invalid);
        }
        traffic.ids += ids.len();
        checked.extend_from_slice(&ids);
    }
    if received.fingerprint(&checked) != received.digest {
        return Err(Error::Stale);
    }
    // Never roll back a reserved replacement because a new row needs space.
    // Check across page boundaries before spending slots on unknown targets.
    let mut replacements = Vec::new();
    let mut other_proofs = Vec::new();
    let mut bodies = Vec::new();
    for &offer in &checked {
        if reader.store.has(offer)? {
            continue;
        }
        if !offer.control {
            bodies.push(offer);
        } else if reader.store.has(Offer {
            control: false,
            ..offer
        })? {
            replacements.push(offer);
        } else {
            other_proofs.push(offer);
        }
    }
    for missing in [replacements, other_proofs, bodies]
        .iter()
        .flat_map(|group| group.chunks(PAGE))
    {
        // Leave space for both directions. An interrupted turn has no coverage
        // entry. The next pull compares the manifest against committed rows.
        let query = (ticket, missing.to_vec());
        if traffic.bytes + encode(&query).len() + FRAME > TURN {
            traffic.more = true;
            return Ok(traffic);
        }
        let (request, want) = traffic.send(&query, &mut send, false)?;
        if request != ticket || want != missing {
            return Err(Error::Invalid);
        }
        let reply = source.release(reader, request, &want)?;
        let delivered = traffic.send(&reply, &mut send, true)?;
        traffic.proofs += reply.iter().filter(|o| o.terminal()).count();
        traffic.bodies += reply.iter().filter(|o| !o.terminal()).count();
        reader.commit(source.store.device, received, missing, &delivered)?;
    }
    source.current(reader, ticket)?;
    reader.remember(received, now, &checked)?;
    Ok(traffic)
}
