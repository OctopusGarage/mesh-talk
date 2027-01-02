//! V5 and V6. Offers, matches and requests live on a single authenticated connection.
//! No arbitrary grant or object lookup, sender ledger or global coverage.
use super::{Evidence, ForumSummary, Id, Post, SelectiveGrant};
use crate::forum::{
    PAGE_SIZE, decode,
    discussion::{
        HISTORY_PAGE,
        exchange::{MAX_OFFERS, Offers, Scan},
    },
    encode,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const PROBE: &[u8] = b"MTFD\x05?";
pub const SUPPORTED: &[u8] = b"MTFD\x05!";
/// V6 is only for explicit receive-only pulls. All V5 frame tags stay fixed.
pub const BATCH_PROBE: &[u8] = b"MTFD\x06?";
pub const BATCH_SUPPORTED: &[u8] = b"MTFD\x06!";
pub const PAGE_IDS: usize = 128;

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct GrantRequest {
    pub post: Post,
    pub digest: Id,
    pub revision: u64,
    exact: Id,
}

impl GrantRequest {
    pub fn for_post(summary: &ForumSummary) -> Option<Self> {
        if summary.withdrawn || summary.revision == 0 {
            return None;
        }
        Some(Self {
            post: summary.into(),
            digest: summary.digest,
            revision: summary.revision,
            exact: Sha256::digest(encode(summary)?).into(),
        })
    }
}

/// Complete the known-body pass before filling space with other proofs.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    #[default]
    Replacements,
    Removals,
    Live,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Page {
    pub kind: Kind,
    pub ids: Vec<Id>,
}

// The two endpoints count the same plaintext frames, including the probes.
// Leave room for a full Items frame and the final Stored and Done controls.
pub fn can_stream_more(charged: usize) -> bool {
    charged <= crate::forum::discussion::exchange::TURN_BYTES - crate::forum::MAX_FRAME - 32
}

impl Page {
    pub fn request_limit(&self, batch: bool) -> usize {
        if batch && self.kind == Kind::Live {
            PAGE_IDS
        } else {
            HISTORY_PAGE
        }
    }

    pub fn accepts_request(&self, indices: &[u8], batch: bool) -> bool {
        indices.len() <= self.request_limit(batch)
            && sorted(indices)
            && indices.iter().all(|i| (*i as usize) < self.ids.len())
    }

    pub fn accepts(&self, indices: &[u8]) -> bool {
        self.accepts_request(indices, false)
    }

    pub fn matches(&self, grant: &SelectiveGrant, indices: &[u8], items: &[Evidence]) -> bool {
        self.accepts(indices)
            && items.len() == indices.len()
            && indices.iter().zip(items).all(|(i, item)| {
                (item.deletion().is_none() == (self.kind == Kind::Live))
                    && item.valid(grant)
                    && item.header().id() == self.ids[*i as usize]
            })
    }
}

fn sorted<T: Ord>(items: &[T]) -> bool {
    items.windows(2).all(|pair| pair[0] < pair[1])
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum Frame {
    RequestGrant(GrantRequest),
    Grant(Option<Box<SelectiveGrant>>),
    Start {
        scan: Scan,
        read_only: bool,
        sweep: [u8; 16],
    },
    Offers(Offers),
    Pick(u8),
    Skip,
    Open,
    Closed(Box<ForumSummary>),
    Page(Page),
    Need(Vec<u8>),
    Items(Vec<Evidence>),
    Stored,
    Done {
        pending: bool,
    },
    BatchNeed(Vec<u8>),
}

impl Frame {
    fn valid(&self) -> bool {
        match self {
            Self::Start {
                scan, read_only, ..
            } => {
                scan.outbound <= MAX_OFFERS
                    && scan.inbound <= MAX_OFFERS
                    && (!read_only || scan.outbound == MAX_OFFERS)
            }
            Self::Offers(o) => {
                o.ids.len() <= PAGE_SIZE && sorted(&o.ids) && (!o.more || o.ids.len() == PAGE_SIZE)
            }
            Self::Pick(i) => (*i as usize) < PAGE_SIZE,
            Self::Closed(s) => s.withdrawn,
            Self::Page(p) => p.ids.len() <= PAGE_IDS && sorted(&p.ids),
            Self::Need(indices) | Self::BatchNeed(indices) => {
                let limit = if matches!(self, Self::BatchNeed(_)) {
                    PAGE_IDS
                } else {
                    HISTORY_PAGE
                };
                indices.len() <= limit
                    && sorted(indices)
                    && indices.iter().all(|i| (*i as usize) < PAGE_IDS)
            }
            Self::Items(rows) => rows.len() <= HISTORY_PAGE,
            _ => true,
        }
    }
    pub fn encode(&self) -> Option<Vec<u8>> {
        if !self.valid() {
            return None;
        }
        encode(self)
    }
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        let frame: Self = decode(bytes)?;
        frame.valid().then_some(frame)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        account::Account,
        device::DeviceIdentity,
        forum::discussion::{Action, Audience, MAX_TEXT},
    };

    #[test]
    fn requests_pin_the_attestation_and_replies_bind_the_page_kind_and_targets() {
        let key = DeviceIdentity::generate();
        let cert = Account::generate().certify(&key.public().ed25519_pub);
        let mut post = ForumSummary {
            certificate: cert.clone(),
            post_id: [1; 16],
            revision: 1,
            created_at_ms: 1,
            updated_at_ms: 2,
            withdrawn: false,
            preview: "post".into(),
            digest: [2; 32],
            signature: vec![3; 64],
        };
        let grant = SelectiveGrant::issue(&key, &post, Audience::Lan).unwrap();
        let request = GrantRequest::for_post(&post).unwrap();
        post.signature[0] ^= 1;
        assert_ne!(GrantRequest::for_post(&post), Some(request));
        post.withdrawn = true;
        assert!(GrantRequest::for_post(&post).is_none());
        let text = "a".repeat(MAX_TEXT);
        let mut rows: Vec<_> = (1..=4)
            .map(|i| Evidence::Live {
                header: grant
                    .issue_record(
                        &key,
                        cert.clone(),
                        [i; 16],
                        Action::Comment {
                            reply_to: Some([7; 32]),
                            digest: Sha256::digest(text.as_bytes()).into(),
                        },
                    )
                    .unwrap(),
                text: text.clone(),
            })
            .collect();
        rows.sort_by_key(|r| r.header().id());
        let mut page = Page {
            kind: Kind::Live,
            ids: rows.iter().map(|r| r.header().id()).collect(),
        };
        let bytes = Frame::Items(rows.clone()).encode().unwrap();
        assert_eq!(Frame::decode(&bytes), Some(Frame::Items(rows.clone())));
        assert!(page.matches(&grant, &[0, 1, 2, 3], &rows));
        assert!(!page.matches(&grant, &[0], &rows[1..2]));
        assert!(!page.matches(&grant, &[], &rows));
        page.kind = Kind::Removals;
        assert!(!page.matches(&grant, &[0, 1, 2, 3], &rows));
    }

    #[test]
    fn selections_are_indices_into_one_bounded_ordered_page() {
        let page = Page {
            kind: Kind::Live,
            ids: (0..128u8).map(|n| [n; 32]).collect(),
        };
        let f = Frame::Page(page.clone());
        let mut raw = f.encode().unwrap();
        assert_eq!(Frame::decode(&raw), Some(f));
        raw.push(0);
        assert!(Frame::decode(&raw).is_none());
        assert!(page.accepts(&[0, 1, 3, 127]));
        assert!(!page.accepts(&[128]));
        let short = Page {
            kind: Kind::Removals,
            ids: vec![[8; 32]],
        };
        assert!(!short.accepts(&[1]));
        let all: Vec<_> = (0..PAGE_IDS as u8).collect();
        assert!(page.accepts_request(&all, true));
        assert!(!page.accepts_request(&all, false));
        assert!(!short.accepts_request(&[1], true));
        let proofs = Page {
            kind: Kind::Removals,
            ids: page.ids.clone(),
        };
        assert!(!proofs.accepts_request(&all, true));
        let request = Frame::BatchNeed(all);
        assert_eq!(Frame::decode(&request.encode().unwrap()), Some(request));
        assert_eq!(
            PROBE.len() + SUPPORTED.len(),
            BATCH_PROBE.len() + BATCH_SUPPORTED.len()
        );
        assert!(
            Frame::Stored.encode().unwrap().len()
                + Frame::Done { pending: true }.encode().unwrap().len()
                <= 32
        );
        for bad in [
            Frame::BatchNeed(vec![1, 1]),
            Frame::BatchNeed(vec![1, 0]),
            Frame::BatchNeed(vec![128]),
            Frame::Need(vec![1, 1]),
            Frame::Need(vec![127, 1]),
            Frame::Need(vec![0, 1, 2, 3, 4]),
            Frame::Need(vec![128]),
            Frame::Pick(32),
            Frame::Page(Page {
                kind: Kind::Live,
                ids: vec![[1; 32]; 2],
            }),
            Frame::Page(Page {
                kind: Kind::Live,
                ids: (0..129u8).map(|n| [n; 32]).collect(),
            }),
            Frame::Offers(Offers {
                ids: vec![[2; 32], [1; 32]],
                more: false,
            }),
            Frame::Offers(Offers {
                ids: vec![],
                more: true,
            }),
            Frame::Start {
                scan: Scan::default(),
                read_only: true,
                sweep: [1; 16],
            },
        ] {
            assert!(bad.encode().is_none());
            assert!(Frame::decode(&encode(&bad).unwrap()).is_none());
        }
        assert!(Frame::decode(&[0; 32769]).is_none());
    }
}
