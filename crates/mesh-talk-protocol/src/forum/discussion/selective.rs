//! Selective discussions. V4 is account history only. Cross-account relay
//! negotiates an independent capability and never exports journal prefixes.
pub mod relay;
use super::{
    Action, Audience, Cursor, DeviceCertificate, DeviceIdentity, ForumSummary, HISTORY_PAGE, Id,
    Post, Record, signed,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const PROBE: &[u8] = b"MTFD\x04?";
pub const SUPPORTED: &[u8] = b"MTFD\x04!";
const VERSION: [u8; 5] = *b"MTFG\x02";
// Comment, reply, delete. Unknown bits, including a future vote bit, are invalid.
const ACTIONS: u8 = 0b111;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SelectiveGrant {
    version: [u8; 5],
    pub post: Post,
    pub audience: Audience,
    actions: u8,
    signer: DeviceCertificate,
    created: u64,
    original: Id,
    signature: Vec<u8>,
}

impl SelectiveGrant {
    /// The application also authenticates the post on admission.
    pub fn issue(key: &DeviceIdentity, s: &ForumSummary, audience: Audience) -> Option<Self> {
        if s.revision != 1
            || s.withdrawn
            || !s.certificate.verify_for_device(&key.public().ed25519_pub)
        {
            return None;
        }
        let mut grant = Self {
            version: VERSION,
            post: s.into(),
            audience,
            actions: ACTIONS,
            signer: s.certificate.clone(),
            created: s.created_at_ms,
            original: super::Grant::initial(s),
            signature: vec![],
        };
        grant.signature = key.sign(&grant.bytes()).to_vec();
        Some(grant)
    }

    fn bytes(&self) -> Vec<u8> {
        bincode::serialize(&(
            b"mesh-talk-selective-grant-v2",
            self.version,
            self.post,
            self.audience,
            self.actions,
            &self.signer,
            self.created,
            self.original,
        ))
        .expect("fixed grant")
    }

    pub fn id(&self) -> Id {
        Sha256::digest(self.bytes()).into()
    }

    pub fn valid(&self) -> bool {
        self.version == VERSION
            && self.actions == ACTIONS
            && self.post.author == self.signer.account_ed25519_pub
            && signed(&self.signer, &self.bytes(), &self.signature)
    }

    pub fn matches(&self, s: &ForumSummary) -> bool {
        self.post == s.into()
            && s.created_at_ms == self.created
            && !s.withdrawn
            && s.revision > 0
            && (s.revision != 1 || self.original == super::Grant::initial(s))
    }

    pub fn closes(&self, s: &ForumSummary) -> bool {
        self.post == s.into() && s.created_at_ms == self.created && s.withdrawn
    }

    pub fn issue_record(
        &self,
        key: &DeviceIdentity,
        signer: DeviceCertificate,
        nonce: [u8; 16],
        action: Action,
    ) -> Option<Record> {
        if !self.valid() || !matches!(action, Action::Comment { .. } | Action::Delete { .. }) {
            return None;
        }
        Record::issue_bound(key, signer, self.post, self.id(), nonce, action)
    }
}

/// A complete unit of admission. A removal never needs to include the old text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Evidence {
    Live {
        header: Record,
        text: String,
    },
    // Keep the second signed record out of the common live-frame allocation.
    Removed {
        header: Record,
        deletion: Box<Record>,
    },
}
impl Evidence {
    pub fn header(&self) -> &Record {
        match self {
            Self::Live { header, .. } | Self::Removed { header, .. } => header,
        }
    }
    pub fn deletion(&self) -> Option<&Record> {
        match self {
            Self::Removed { deletion, .. } => Some(deletion),
            Self::Live { .. } => None,
        }
    }
    pub fn valid(&self, grant: &SelectiveGrant) -> bool {
        let header = self.header();
        if !matches!(header.action, Action::Comment { .. })
            || !grant.valid()
            || !header.valid_bound(grant.post, grant.id())
        {
            return false;
        }
        match self {
            Self::Live { text, .. } => header.accepts_body(Some(text)),
            Self::Removed { deletion, .. } => {
                matches!(deletion.action, Action::Delete { target } if target == header.id())
                    && deletion.signer.account_ed25519_pub == header.signer.account_ed25519_pub
                    && deletion.valid_bound(grant.post, grant.id())
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryRequest {
    pub post: Post,
    pub grant: Id,
    pub cursor: Cursor,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryPage {
    pub grant: Id,
    pub base: Cursor,
    // A deleted comment's original journal position can carry its proof.
    pub entries: Vec<(Id, Evidence)>,
}

impl HistoryRequest {
    pub fn encode(&self) -> Option<Vec<u8>> {
        super::super::encode(self)
    }
    pub fn decode(raw: &[u8]) -> Option<Self> {
        super::super::decode(raw)
    }
}
impl HistoryPage {
    pub fn encode(&self) -> Option<Vec<u8>> {
        if self.entries.len() > HISTORY_PAGE {
            return None;
        }
        super::super::encode(self)
    }
    pub fn decode(raw: &[u8]) -> Option<Self> {
        let page: Self = super::super::decode(raw)?;
        (page.entries.len() <= HISTORY_PAGE).then_some(page)
    }
}

#[cfg(test)]
mod tests;
