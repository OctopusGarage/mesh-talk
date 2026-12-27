//! Independent V1 discussion capability. No change to either post protocol.
pub mod exchange;
pub mod selective;
use super::ForumSummary;
use crate::{account::DeviceCertificate, device::DeviceIdentity};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const PROBE: &[u8] = b"MTFD\x01?";
pub const SUPPORTED: &[u8] = b"MTFD\x01!";
pub const MAX_PARENTS: usize = 64;
pub const MAX_TEXT: usize = 4096;
pub type Id = [u8; 32];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Post {
    pub author: Id,
    pub id: [u8; 16],
}
impl From<&ForumSummary> for Post {
    fn from(s: &ForumSummary) -> Self {
        Self {
            author: s.certificate.account_ed25519_pub,
            id: s.post_id,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Audience {
    Lan,
    AllEligible,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Policy {
    pub audience: Audience,
    pub comments: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Grant {
    pub post: Post,
    pub policy: Policy,
    pub signer: DeviceCertificate,
    created: u64,
    original: Id,
    signature: Vec<u8>,
}

fn signed(cert: &DeviceCertificate, bytes: &[u8], sig: &[u8]) -> bool {
    let device = &cert.device_ed25519_pub;
    sig.try_into().is_ok_and(|signature| {
        cert.verify_for_device(device) && DeviceIdentity::verify(device, bytes, signature)
    })
}

impl Grant {
    // A hosted copy may be re-attested by another certified device. Bind
    // the immutable first revision fields shared by both representations.
    fn initial(s: &ForumSummary) -> Id {
        Sha256::new()
            .chain_update(b"mesh-talk-discussion-initial-v1")
            .chain_update(s.updated_at_ms.to_be_bytes())
            .chain_update(s.digest)
            .chain_update(s.preview.as_bytes())
            .finalize()
            .into()
    }
    pub fn issue(identity: &DeviceIdentity, s: &ForumSummary, policy: Policy) -> Option<Self> {
        if s.revision != 1
            || s.withdrawn
            || !s
                .certificate
                .verify_for_device(&identity.public().ed25519_pub)
        {
            return None;
        }
        let mut grant = Self {
            post: s.into(),
            signer: s.certificate.clone(),
            policy,
            original: Self::initial(s),
            created: s.created_at_ms,
            signature: Vec::new(),
        };
        grant.signature = identity.sign(&grant.bytes()).to_vec();
        Some(grant)
    }
    fn bytes(&self) -> Vec<u8> {
        bincode::serialize(&(
            b"mesh-talk-discussion-grant-v1",
            self.post,
            &self.signer,
            self.policy,
            self.created,
            self.original,
        ))
        .expect("fixed grant")
    }
    pub fn id(&self) -> Id {
        Sha256::digest(self.bytes()).into()
    }
    pub fn valid(&self) -> bool {
        self.signer.account_ed25519_pub == self.post.author
            && signed(&self.signer, &self.bytes(), &self.signature)
    }
    /// Caller verifies the signed withdrawal independently of the transport peer.
    pub fn closes(&self, s: &ForumSummary) -> bool {
        s.withdrawn && self.post == s.into() && self.created == s.created_at_ms
    }
    /// Caller authenticates the live revision separately.
    pub fn matches(&self, s: &ForumSummary) -> bool {
        !s.withdrawn
            && s.revision > 0
            && self.post == s.into()
            && self.created == s.created_at_ms
            && (s.revision != 1 || self.original == Self::initial(s))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Action {
    Vote { liked: bool, parents: Vec<Id> },
    Comment { reply_to: Option<Id>, digest: Id },
    Delete { target: Id },
}

impl Action {
    pub fn permitted(&self, policy: Policy) -> bool {
        match self {
            Self::Vote { parents, .. } => {
                parents.len() <= MAX_PARENTS && parents.windows(2).all(|w| w[0] < w[1])
            }
            _ => policy.comments,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Record {
    pub post: Post,
    pub grant: Id,
    pub signer: DeviceCertificate,
    pub nonce: [u8; 16],
    pub action: Action,
    signature: Vec<u8>,
}

impl Record {
    fn bytes(&self) -> Vec<u8> {
        bincode::serialize(&(
            b"mesh-talk-discussion-record-v1",
            self.post,
            self.grant,
            &self.signer,
            self.nonce,
            &self.action,
        ))
        .expect("bounded record")
    }
    pub fn id(&self) -> Id {
        Sha256::digest(self.bytes()).into()
    }
    pub fn issue(
        identity: &DeviceIdentity,
        signer: DeviceCertificate,
        grant: &Grant,
        nonce: [u8; 16],
        action: Action,
    ) -> Option<Self> {
        if !action.permitted(grant.policy) {
            return None;
        }
        Self::issue_bound(identity, signer, grant.post, grant.id(), nonce, action)
    }

    fn issue_bound(
        identity: &DeviceIdentity,
        signer: DeviceCertificate,
        post: Post,
        grant: Id,
        nonce: [u8; 16],
        action: Action,
    ) -> Option<Self> {
        if !signer.verify_for_device(&identity.public().ed25519_pub) {
            return None;
        }
        let mut record = Self {
            post,
            grant,
            signer,
            nonce,
            action,
            signature: Vec::new(),
        };
        record.signature = identity.sign(&record.bytes()).to_vec();
        Some(record)
    }
    pub fn valid(&self, grant: &Grant) -> bool {
        self.action.permitted(grant.policy) && self.valid_bound(grant.post, grant.id())
    }
    fn valid_bound(&self, post: Post, grant: Id) -> bool {
        self.post == post
            && self.grant == grant
            && signed(&self.signer, &self.bytes(), &self.signature)
    }
    pub fn accepts_body(&self, body: Option<&str>) -> bool {
        match (&self.action, body) {
            (Action::Comment { digest, .. }, Some(text)) => {
                text.len() <= MAX_TEXT
                    && !text.trim().is_empty()
                    && *digest == <Id>::from(Sha256::digest(text.as_bytes()))
            }
            (_, None) => true, // A retained header can accompany a deletion.
            _ => false,
        }
    }
}

pub const HISTORY_PAGE: usize = 4;
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cursor {
    pub ordinal: u32,
    pub prefix: Id,
}
impl Cursor {
    pub fn next(self, id: Id) -> Option<Self> {
        Some(Self {
            ordinal: self.ordinal.checked_add(1)?,
            prefix: Sha256::new()
                .chain_update(b"mesh-talk-discussion-prefix-v1")
                .chain_update(self.prefix)
                .chain_update(id)
                .finalize()
                .into(),
        })
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct History {
    pub base: Cursor,
    pub records: Vec<(Record, Option<String>)>,
}

/// The requester already holds this exact signed revision. A grant probe
/// cannot enumerate private actions or another reader's post cache.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Request {
    Grant {
        post: Post,
        revision: u64,
        digest: Id,
    },
    Offers {
        after: Option<Id>,
    },
    History {
        post: Post,
        grant: Id,
        cursor: Cursor,
    },
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Response {
    Grant(Option<Box<Grant>>),
    Offers(Vec<Id>),
    History(History),
}
impl Request {
    pub fn encode(&self) -> Option<Vec<u8>> {
        super::encode(self)
    }
    pub fn decode(data: &[u8]) -> Option<Self> {
        super::decode(data)
    }
}
impl Response {
    pub fn encode(&self) -> Option<Vec<u8>> {
        super::encode(self)
    }
    pub fn decode(data: &[u8]) -> Option<Self> {
        let value: Self = super::decode(data)?;
        if let Self::Offers(ids) = &value
            && (ids.len() > super::PAGE_SIZE || !ids.windows(2).all(|p| p[0] < p[1]))
        {
            return None;
        }
        if let Self::History(page) = &value
            && (page.records.len() > HISTORY_PAGE
                || page
                    .records
                    .iter()
                    .any(|(r, b)| !r.accepts_body(b.as_deref())))
        {
            return None;
        }
        Some(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scoped_signatures_and_bounded_frames() {
        let key = DeviceIdentity::from_secret_bytes([2; 32], [4; 32]);
        let cert =
            crate::account::Account::from_secret_bytes([1; 32]).certify(&key.public().ed25519_pub);
        let mut post = ForumSummary {
            certificate: cert.clone(),
            post_id: [3; 16],
            revision: 1,
            created_at_ms: 5,
            updated_at_ms: 6,
            withdrawn: false,
            preview: "text".into(),
            digest: [7; 32],
            signature: vec![],
        };
        let policy = Policy {
            audience: Audience::Lan,
            comments: false,
        };
        let mut grant = Grant::issue(&key, &post, policy).unwrap();
        assert!(grant.valid() && grant.matches(&post));
        post.digest = [8; 32];
        assert!(!grant.matches(&post));
        let vote = |parents| {
            Record::issue(
                &key,
                cert.clone(),
                &grant,
                [9; 16],
                Action::Vote {
                    liked: true,
                    parents,
                },
            )
        };
        assert!(vote(vec![[0; 32]; 2]).is_none());
        assert!(vote((0..65).map(|i| [i; 32]).collect()).is_none());
        let mut op = vote(vec![]).unwrap();
        assert!(op.valid(&grant));
        op.nonce[0] ^= 1;
        assert!(!op.valid(&grant));
        grant.policy.audience = Audience::AllEligible;
        assert!(!grant.valid());
        assert!(Response::decode(&Response::Offers(vec![[0; 32]; 33]).encode().unwrap()).is_none());
        let mut raw = Request::Offers { after: None }.encode().unwrap();
        raw.push(0);
        assert!(Request::decode(&raw).is_none());
    }
}
