//! Account replicas bind the entire original summary and every causal predecessor.
use super::ForumSummary;
use serde::{Deserialize, Serialize};
pub const PROBE: &[u8] = b"MTFA\x02?";
pub const PAGE: usize = 8;
pub const MAX_HEADS: usize = 64;
pub const MAX_HEADER: u64 = 16_384;

#[derive(Clone, Serialize, Deserialize)]
pub struct ForumOperation {
    pub summary: ForumSummary,
    pub parents: Vec<[u8; 32]>,
    pub signature: Vec<u8>,
}

impl ForumOperation {
    pub fn signing_bytes(&self) -> Vec<u8> {
        // Only fixed-width integers, length-delimited strings and bounded arrays
        // enter this canonical v2 encoding.
        bincode::serialize(&(b"mesh-talk-forum-account-v2", &self.summary, &self.parents))
            .expect("forum operation serializes to memory")
    }
    pub fn valid_parents(&self) -> bool {
        self.parents.len() <= MAX_HEADS && self.parents.windows(2).all(|p| p[0] < p[1])
    }
}

#[derive(Serialize, Deserialize)]
pub struct Record {
    pub cursor: i64,
    pub operation: ForumOperation,
    pub body: Option<String>,
    pub sizes: Vec<u32>,
}
