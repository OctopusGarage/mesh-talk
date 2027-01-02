//! A capability probe precedes each nearby-post exchange on a dedicated Noise channel.
use crate::account::DeviceCertificate;
use bincode::Options;
use serde::{Deserialize, Serialize, de::DeserializeOwned};

pub const MOMENTS_PROBE: &[u8] = b"MTMO\x01?";
pub const PROBE_V2: &[u8] = b"MTFP\x02?";
pub const SUPPORTED_V2: &[u8] = b"MTFP\x02!";
pub const PROBE: &[u8] = b"MTFP\x01?";
pub const SUPPORTED: &[u8] = b"MTFP\x01!";
/// Optional final frame following a successful first page. Requests one hint
/// after the author's next index change; older peers may simply close.
pub const WATCH_INDEX: &[u8] = b"MTFP\x02watch";
pub const INDEX_CHANGED: &[u8] = b"MTFP\x02changed";
pub const PAGE_SIZE: usize = 32;
pub const MAX_BODY_BYTES: usize = 8192;
/// Cached post ID, revision and content digest for conditional status requests.
pub type KnownRevision = ([u8; 16], u64, [u8; 32]);
mod content;
pub mod discussion;
pub mod replica;
pub use content::*;

const MAX_FRAME: usize = 32768;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ForumSummary {
    pub certificate: DeviceCertificate,
    pub post_id: [u8; 16],
    pub revision: u64,
    pub created_at_ms: u64,
    pub updated_at_ms: u64,
    pub withdrawn: bool,
    pub preview: String,
    pub digest: [u8; 32],
    pub signature: Vec<u8>,
}

#[derive(Debug, Serialize, Deserialize)]
pub enum Request {
    Page {
        before: Option<i64>,
    },
    Status {
        known: Vec<([u8; 16], u64)>,
    },
    Body {
        id: [u8; 16],
        revision: u64,
        digest: [u8; 32],
    },
    Image {
        id: [u8; 16],
        revision: u64,
        digest: [u8; 32],
        offset: u32,
    },
    StatusWithDigest {
        known: Vec<KnownRevision>,
    },
    // Optional extension after a V2 index exchange. Old servers close the channel.
    Carried,
    CarriedBody {
        author: [u8; 32],
        id: [u8; 16],
        digest: [u8; 32],
    },
    CarriedImage {
        author: [u8; 32],
        id: [u8; 16],
        post_digest: [u8; 32],
        digest: [u8; 32],
        offset: u32,
    },
}

#[derive(Debug, Serialize, Deserialize)]
pub enum Response {
    Page(Vec<(i64, ForumSummary)>),
    Status(Vec<ForumSummary>),
    Body(Box<ForumSummary>, String),
    Changed,
    Image(Vec<u8>),
    Carried(Vec<(ForumSummary, Vec<u8>)>),
}

fn encode<T: Serialize>(value: &T) -> Option<Vec<u8>> {
    bincode::options()
        .with_limit(MAX_FRAME as u64)
        .serialize(value)
        .ok()
}

fn decode<T: DeserializeOwned>(bytes: &[u8]) -> Option<T> {
    if bytes.len() > MAX_FRAME {
        return None;
    }
    bincode::options()
        .with_limit(MAX_FRAME as u64)
        .deserialize(bytes)
        .ok()
}

impl Request {
    pub fn encode(&self) -> Option<Vec<u8>> {
        encode(self)
    }
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        let request = decode(bytes)?;
        match &request {
            Self::Status { known } if known.is_empty() || known.len() > PAGE_SIZE => None,
            Self::StatusWithDigest { known } if known.is_empty() || known.len() > PAGE_SIZE => None,
            Self::Image { offset, .. } | Self::CarriedImage { offset, .. }
                if *offset as usize >= MAX_IMAGE_BYTES
                    || !(*offset as usize).is_multiple_of(IMAGE_CHUNK_BYTES) =>
            {
                None
            }
            Self::Page { before: Some(seq) } if *seq <= 0 => None,
            _ => Some(request),
        }
    }
}

impl Response {
    pub fn encode(&self) -> Option<Vec<u8>> {
        encode(self)
    }
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        let response = decode(bytes)?;
        match &response {
            Self::Carried(rows)
                if rows.len() > PAGE_SIZE || rows.iter().any(|(_, proof)| proof.len() != 64) =>
            {
                None
            }
            Self::Page(rows) if rows.len() > PAGE_SIZE => None,
            Self::Status(rows) if rows.len() > PAGE_SIZE => None,
            Self::Image(bytes) if bytes.is_empty() || bytes.len() > IMAGE_CHUNK_BYTES => None,
            Self::Body(_, body) if body.len() > MAX_BODY_BYTES => None,
            _ => Some(response),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limits_and_trailing_bytes_are_rejected() {
        let bytes = Request::Status {
            known: vec![([1; 16], 1); PAGE_SIZE + 1],
        }
        .encode()
        .unwrap();
        assert!(Request::decode(&bytes).is_none());
        for known in [Vec::new(), vec![([7; 16], 9, [0xab; 32]); PAGE_SIZE + 1]] {
            let bytes = Request::StatusWithDigest { known }.encode().unwrap();
            assert!(Request::decode(&bytes).is_none());
        }
        let valid = Request::StatusWithDigest {
            known: vec![([7; 16], 9, [0xab; 32]); PAGE_SIZE],
        }
        .encode()
        .unwrap();
        assert!(
            matches!(Request::decode(&valid), Some(Request::StatusWithDigest { known }) if known.len() == PAGE_SIZE)
        );
        let image = Request::CarriedImage {
            author: [1; 32],
            id: [2; 16],
            post_digest: [3; 32],
            digest: [4; 32],
            offset: 1,
        };
        assert!(Request::decode(&image.encode().unwrap()).is_none());
        let mut page = Request::Page { before: None }.encode().unwrap();
        page.push(1);
        assert!(Request::decode(&page).is_none());
        assert!(Response::decode(&vec![0; MAX_FRAME + 1]).is_none());
    }
}
