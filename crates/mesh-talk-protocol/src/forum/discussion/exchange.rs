//! One bounded exchange on an authenticated channel. The wire order pins
//! each selection to a previously offered ID, then to an exact inventory.
use super::{Action, Cursor, ForumSummary, HISTORY_PAGE, Id, MAX_PARENTS, Record};
use crate::forum::{PAGE_SIZE, decode, encode};
use serde::{Deserialize, Serialize};

pub const PROBE: &[u8] = b"MTFD\x02?";
pub const SUPPORTED: &[u8] = b"MTFD\x02!";
pub const CARRY_PROBE: &[u8] = b"MTFD\x03?";
pub const CARRY_SUPPORTED: &[u8] = b"MTFD\x03!";
pub const MAX_OFFERS: u16 = 256;
pub const TURN_BYTES: usize = 256 * 1024;
const PRIORITY: usize = 3; // One cancellation, one deletion and one requested dependency.

#[derive(Debug, Default, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct Scan {
    pub outbound: u16,
    pub inbound: u16,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Offers {
    pub ids: Vec<Id>,
    pub more: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Inventory {
    pub base: Cursor,
    pub tip: Cursor,
    pub ids: Vec<Id>,
    pub priority: Vec<Id>,
}

impl Inventory {
    pub fn all(&self) -> impl Iterator<Item = &Id> {
        self.ids.iter().chain(&self.priority)
    }
    /// Only a locally recomputed prefix can advance durable coverage.
    pub fn end(&self) -> Option<Cursor> {
        let remaining = self.tip.ordinal.checked_sub(self.base.ordinal)?;
        if self.ids.len() != HISTORY_PAGE.min(remaining as usize)
            || self.priority.len() > PRIORITY
            || self
                .all()
                .enumerate()
                .any(|(i, id)| self.all().take(i).any(|other| other == id))
        {
            return None;
        }
        let end = self.ids.iter().try_fold(self.base, |c, id| c.next(*id))?;
        (end.ordinal < self.tip.ordinal || end == self.tip).then_some(end)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Evidence {
    pub record: Record,
    pub body: Option<String>,
    /// Deleted comments and deletions travel with their counterpart.
    pub counterpart: Option<Record>,
}

impl Evidence {
    pub fn complete(&self) -> bool {
        let op = &self.record;
        if !op.accepts_body(self.body.as_deref()) || op.signature.len() != 64 {
            return false;
        }
        match (&op.action, &self.counterpart) {
            (Action::Vote { parents, .. }, None) => parents.len() <= MAX_PARENTS,
            (Action::Comment { .. }, None) => self.body.is_some(),
            (Action::Comment { .. }, Some(proof)) => {
                self.body.is_none()
                    && matches!(&proof.action,Action::Delete { target } if *target == op.id())
            }
            (Action::Delete { target }, Some(header)) => {
                matches!(header.action, Action::Comment { .. }) && header.id() == *target
            }
            _ => false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum Frame {
    Start(Scan),
    Offers(Offers),
    Skip,
    Pick(u8),
    Closed(u8, Box<ForumSummary>),
    Since(Cursor, Option<Id>),
    Paused,
    Inventory(Inventory),
    Need(Vec<Id>),
    Records(Vec<Evidence>),
    Stored(Cursor),
    /// V3 only. After an exact grant match, offer a page of eligible
    /// third-party streams. A Pick refers only to an index in this frame.
    Actors {
        streams: Vec<(Id, Cursor)>,
        more: bool,
    },
    /// One transient sweep of this peer. Not a receipt or a durable cursor.
    StartCarry(Scan, [u8; 16]),
    ClosureStored,
}

impl Frame {
    fn valid(&self) -> bool {
        match self {
            Self::Start(s) | Self::StartCarry(s, _) => {
                s.outbound <= MAX_OFFERS && s.inbound <= MAX_OFFERS
            }
            Self::Offers(o) => {
                o.ids.len() <= PAGE_SIZE
                    && (!o.more || o.ids.len() == PAGE_SIZE)
                    && o.ids.windows(2).all(|p| p[0] < p[1])
            }
            Self::Pick(i) | Self::Closed(i, _) => (*i as usize) < PAGE_SIZE,
            Self::Actors { streams, .. } => {
                streams.len() <= PAGE_SIZE
                    && streams.windows(2).all(|p| p[0].0 < p[1].0)
                    && streams.iter().all(|(_, tip)| tip.ordinal > 0)
            }
            Self::Inventory(page) => page.end().is_some(),
            Self::Need(ids) => ids.len() <= HISTORY_PAGE + PRIORITY,
            Self::Records(rows) => {
                rows.len() <= HISTORY_PAGE + PRIORITY && rows.iter().all(Evidence::complete)
            }
            _ => true,
        }
    }

    pub fn encode(&self) -> Option<Vec<u8>> {
        self.valid().then(|| encode(self)).flatten()
    }

    pub fn decode(bytes: &[u8]) -> Option<Self> {
        let frame: Self = decode(bytes)?;
        frame.valid().then_some(frame)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn carrier_selection_is_distinct_ordered_and_bounded() {
        let tip = Cursor::default().next([1; 32]).unwrap();
        let page = |streams| Frame::Actors {
            streams,
            more: false,
        };
        let valid = page(vec![([1; 32], tip), ([2; 32], tip)]);
        assert_eq!(Frame::decode(&valid.encode().unwrap()), Some(valid));
        for invalid in [
            page(vec![([1; 32], Cursor::default())]),
            page(vec![([2; 32], tip), ([1; 32], tip)]),
            page(vec![([1; 32], tip); 2]),
            page((0..=PAGE_SIZE).map(|n| ([n as u8; 32], tip)).collect()),
        ] {
            assert!(Frame::decode(&encode(&invalid).unwrap()).is_none());
        }
    }

    #[test]
    fn bounded_selection_and_prefix() {
        let base = Cursor::default();
        let mut page = Inventory {
            base,
            tip: base.next([1; 32]).unwrap(),
            ids: vec![[1; 32]],
            priority: vec![],
        };
        let frame = Frame::Inventory(page.clone());
        let mut raw = frame.encode().unwrap();
        assert_eq!(Frame::decode(&raw), Some(frame));
        raw.push(0);
        assert!(Frame::decode(&raw).is_none());
        page.ids[0] = [2; 32];
        assert!(Frame::decode(&encode(&Frame::Inventory(page)).unwrap()).is_none());
        assert!(
            Frame::Offers(Offers {
                ids: vec![[0; 32]; 2],
                more: false
            })
            .encode()
            .is_none()
        );
        assert!(Frame::Need(vec![[0; 32]; 8]).encode().is_none());
        assert!(Frame::Pick(32).encode().is_none());
        assert!(Frame::decode(&[0; 32769]).is_none());
    }
}
