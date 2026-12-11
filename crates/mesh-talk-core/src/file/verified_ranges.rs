//! Author-authenticated digest pages, independent of the serving connection.

use super::{AnyManifest, FileManifestV2};
use crate::eventlog::ConversationId;
use crate::identity::device::DeviceIdentity;
use serde::{Deserialize, Serialize};
use std::io::{self, Seek, SeekFrom, Write};

const DOMAIN: &[u8] = b"mesh-talk/attachment-digest-page/v1\0";
pub(crate) const PAGE_CHUNKS: u32 = 256;
pub(crate) const MAX_CHUNK_BYTES: usize = 256 * 1024;
const DIGEST_BYTES: u64 = 32;
const SIGNATURE_BYTES: u64 = 64;

/// Keep small files responsive and reduce native I/O calls and index entries
/// on large files. The chosen size is immutable in the signed manifest.
pub(crate) fn chunk_bytes(length: u64) -> usize {
    const TARGET_CHUNKS: u64 = 8192;
    let desired = length.div_ceil(TARGET_CHUNKS);
    if desired <= super::CHUNK_SIZE as u64 {
        return super::CHUNK_SIZE;
    }
    desired.next_power_of_two().min(MAX_CHUNK_BYTES as u64) as usize
}

#[derive(Clone, Copy)]
pub(crate) struct Binding {
    file: ConversationId,
    length: u64,
    checksum: [u8; 32],
    count: u32,
    chunk_size: u32,
}

impl Binding {
    pub(crate) fn from_staged(manifest: &FileManifestV2) -> Self {
        Self {
            file: manifest.file_conv,
            length: manifest.size,
            checksum: manifest.checksum,
            count: manifest.chunk_count,
            chunk_size: manifest.chunk_size,
        }
    }

    pub(crate) fn from_manifest(manifest: &AnyManifest) -> Option<Self> {
        Some(Self {
            file: manifest.file_conv(),
            length: manifest.size(),
            checksum: manifest.checksum(),
            count: manifest.chunk_count(),
            chunk_size: manifest.chunk_size()?,
        })
    }

    pub(crate) fn index_bytes(self) -> u64 {
        u64::from(self.count) * DIGEST_BYTES
            + u64::from(self.count.div_ceil(PAGE_CHUNKS)) * SIGNATURE_BYTES
    }

    fn page_count(self, page: u32) -> Option<usize> {
        let first = page.checked_mul(PAGE_CHUNKS)?;
        (first < self.count).then(|| ((self.count - first).min(PAGE_CHUNKS)) as usize)
    }

    fn signable(self, page: u32, hashes: &[[u8; 32]]) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(DOMAIN.len() + 84 + hashes.len() * 32);
        bytes.extend_from_slice(DOMAIN);
        bytes.extend_from_slice(self.file.as_bytes());
        bytes.extend_from_slice(&self.length.to_be_bytes());
        bytes.extend_from_slice(&self.checksum);
        bytes.extend_from_slice(&self.count.to_be_bytes());
        bytes.extend_from_slice(&self.chunk_size.to_be_bytes());
        bytes.extend_from_slice(&page.to_be_bytes());
        for hash in hashes {
            bytes.extend_from_slice(hash);
        }
        bytes
    }

    pub(crate) fn append_index(
        self,
        mut writer: impl Write,
        hashes: &[[u8; 32]],
        author: &DeviceIdentity,
    ) -> io::Result<()> {
        if hashes.len() != self.count as usize {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        for (page, hashes) in hashes.chunks(PAGE_CHUNKS as usize).enumerate() {
            let signature = author.sign(&self.signable(page as u32, hashes));
            writer.write_all(&signature)?;
            for hash in hashes {
                writer.write_all(hash)?;
            }
        }
        writer.flush()
    }

    fn offset(page: u32) -> u64 {
        u64::from(page) * (SIGNATURE_BYTES + u64::from(PAGE_CHUNKS) * DIGEST_BYTES)
    }

    pub(crate) fn read_page(
        self,
        file: &std::fs::File,
        base: u64,
        page: u32,
    ) -> io::Result<DigestPage> {
        let count = self.page_count(page).ok_or(io::ErrorKind::InvalidInput)?;
        let mut bytes = vec![0; SIGNATURE_BYTES as usize + count * DIGEST_BYTES as usize];
        crate::transport::net::read_file_at(file, base + Self::offset(page), &mut bytes)?;
        let (signature, hashes) = bytes.split_at(SIGNATURE_BYTES as usize);
        Ok(DigestPage {
            page,
            signature: signature.to_vec(),
            hashes: hashes.as_chunks::<32>().0.to_vec(),
        })
    }

    pub(crate) fn write_page(self, file: &mut std::fs::File, page: &DigestPage) -> io::Result<()> {
        if self.page_count(page.page) != Some(page.hashes.len())
            || page.signature.len() != SIGNATURE_BYTES as usize
        {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        file.seek(SeekFrom::Start(Self::offset(page.page)))?;
        file.write_all(&page.signature)?;
        file.write_all(page.hashes.as_flattened())
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct DigestPage {
    pub(crate) page: u32,
    signature: Vec<u8>,
    hashes: Vec<[u8; 32]>,
}

impl DigestPage {
    pub(crate) fn is_authentic(&self, binding: Binding, author: &[u8; 32]) -> bool {
        let Ok(signature) = self.signature.as_slice().try_into() else {
            return false;
        };
        binding.page_count(self.page) == Some(self.hashes.len())
            && DeviceIdentity::verify(
                author,
                &binding.signable(self.page, &self.hashes),
                signature,
            )
    }

    pub(crate) fn hash(&self, chunk: u32) -> Option<[u8; 32]> {
        if chunk / PAGE_CHUNKS != self.page {
            return None;
        }
        self.hashes.get((chunk % PAGE_CHUNKS) as usize).copied()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_caps_chunk_size_and_reduces_index_cost_on_large_files() {
        assert_eq!(chunk_bytes(0), super::super::CHUNK_SIZE);
        assert_eq!(chunk_bytes(16 * 1024 * 1024), super::super::CHUNK_SIZE);
        assert_eq!(chunk_bytes(1024 * 1024 * 1024), 128 * 1024);
        assert_eq!(
            chunk_bytes(crate::file::MAX_TRANSFER_BYTES),
            MAX_CHUNK_BYTES
        );
    }

    #[test]
    fn page_proves_its_exact_file_version_position_and_author() {
        let binding = Binding {
            file: ConversationId::new([1; 32]),
            length: u64::from(PAGE_CHUNKS) * 48 * 1024 + 123,
            checksum: [2; 32],
            count: PAGE_CHUNKS + 1,
            chunk_size: 48 * 1024,
        };
        let author = DeviceIdentity::generate();
        let public = author.public().ed25519_pub;
        let hashes = vec![[3; 32]];
        let signature = author.sign(&binding.signable(1, &hashes)).to_vec();
        let mut page = DigestPage {
            page: 1,
            signature,
            hashes,
        };
        assert!(page.is_authentic(binding, &public));
        assert_eq!(page.hash(PAGE_CHUNKS), Some([3; 32]));
        assert_eq!(page.hash(0), None);
        assert!(!page.is_authentic(
            Binding {
                file: ConversationId::new([4; 32]),
                ..binding
            },
            &public
        ));
        assert!(!page.is_authentic(binding, &DeviceIdentity::generate().public().ed25519_pub));
        page.hashes[0][0] ^= 1;
        assert!(!page.is_authentic(binding, &public));
    }
}
