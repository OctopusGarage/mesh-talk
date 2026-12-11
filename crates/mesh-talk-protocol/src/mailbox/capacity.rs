pub use mesh_mailbox::capacity::*;

const FILE_CAPACITY: &[u8; 4] = b"MBC1";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum FileCapacity {
    Unavailable,
    Partial,
    Entire,
}

pub fn file_capacity_request(estimated_bytes: u64) -> [u8; 12] {
    let mut frame = [0; 12];
    frame[..4].copy_from_slice(FILE_CAPACITY);
    frame[4..].copy_from_slice(&estimated_bytes.to_le_bytes());
    frame
}

pub fn encrypted_file_capacity(bytes: &[u8]) -> Option<u64> {
    let bytes = bytes.strip_prefix(FILE_CAPACITY)?.try_into().ok()?;
    Some(u64::from_le_bytes(bytes))
}

impl FileCapacity {
    pub fn encode(self) -> [u8; 5] {
        [b'M', b'B', b'C', b'1', self as u8]
    }

    pub fn decode(bytes: &[u8]) -> Option<Self> {
        match bytes.strip_prefix(FILE_CAPACITY)? {
            [0] => Some(Self::Unavailable),
            [1] => Some(Self::Partial),
            [2] => Some(Self::Entire),
            _ => None,
        }
    }
}
