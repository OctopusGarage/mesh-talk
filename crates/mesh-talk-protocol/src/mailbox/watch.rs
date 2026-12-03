//! MTOW1 invalidation frames used on authenticated mailbox watch sessions.
use super::rpc::RpcError;
use crate::legacy_event::ConversationId;
use bincode::Options;
use serde::{Deserialize, Serialize};

pub const MAGIC: &[u8; 5] = b"MTOW1";
const FRAME_LIMIT: usize = 16_384;

/// Read-only invalidation hint; never a delivery checkpoint or receipt.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MailboxWatchToken {
    pub store_uuid: [u8; 16],
    pub conversation: ConversationId,
    pub epoch: i64,
    pub first_seen: Option<u64>,
    pub revision: i64,
}

#[derive(Debug, Serialize, Deserialize)]
pub enum Frame {
    Supported,
    Busy,
    Observe(Vec<ConversationId>),
    Wait(Vec<MailboxWatchToken>),
    Snapshot(Vec<MailboxWatchToken>),
}

pub fn encode_frame(frame: &Frame) -> Result<Vec<u8>, RpcError> {
    let body = bincode::DefaultOptions::new()
        .with_fixint_encoding()
        .with_limit(FRAME_LIMIT as u64)
        .serialize(frame)
        .map_err(|e| RpcError::Serialization(e.to_string()))?;
    let mut bytes = MAGIC.to_vec();
    bytes.extend(body);
    Ok(bytes)
}

pub fn decode_frame(bytes: &[u8]) -> Result<Frame, RpcError> {
    if !bytes.starts_with(MAGIC) || bytes.len() > FRAME_LIMIT {
        return Err(RpcError::UnexpectedMessage);
    }
    bincode::DefaultOptions::new()
        .with_fixint_encoding()
        .with_limit(FRAME_LIMIT as u64)
        .reject_trailing_bytes()
        .deserialize(&bytes[MAGIC.len()..])
        .map_err(|e| RpcError::Serialization(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn historical_watch_frames_preserve_tags_and_token_layout() {
        let scope = ConversationId::new([0x31; 32]);
        let token = MailboxWatchToken {
            store_uuid: [0x42; 16],
            conversation: scope,
            epoch: 7,
            first_seen: Some(8),
            revision: 9,
        };
        for (tag, frame) in [
            (0u32, Frame::Supported),
            (1, Frame::Busy),
            (2, Frame::Observe(vec![scope])),
            (3, Frame::Wait(vec![token.clone()])),
            (4, Frame::Snapshot(vec![token])),
        ] {
            let mut historical = b"MTOW1".to_vec();
            historical.extend(tag.to_le_bytes());
            if tag >= 2 {
                historical.extend(1u64.to_le_bytes());
                if tag >= 3 {
                    historical.extend([0x42; 16]);
                }
                historical.extend([0x31; 32]);
                if tag >= 3 {
                    historical.extend(7i64.to_le_bytes());
                    historical.push(1);
                    historical.extend(8u64.to_le_bytes());
                    historical.extend(9i64.to_le_bytes());
                }
            }
            assert_eq!(encode_frame(&frame).unwrap(), historical);
            assert_eq!(
                encode_frame(&decode_frame(&historical).unwrap()).unwrap(),
                historical
            );
            historical.push(0);
            assert!(decode_frame(&historical).is_err());
        }
    }
}
