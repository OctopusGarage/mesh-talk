//! An encrypted binding preserves the original AEAD context for immutable
//! ciphertext shared by two independently authorized file IDs.
use super::*;
use crate::storage::encryption::{NONCE_SIZE, decrypt_data, encrypt_data};
use std::{fs, io};
impl PreparedMediaWrite {
    pub(in crate::node) fn id(&self) -> ConversationId {
        self.conversation
    }
}
#[derive(serde::Serialize, serde::Deserialize)]
struct Binding {
    file: [u8; 32],
    digest: [u8; 32],
    original: [u8; 32],
    prefix: Option<[u8; 8]>,
    #[serde(default)]
    previous: Option<([u8; 8], [u8; 32])>,
}
impl MediaStore {
    fn receipt(&self, id: ConversationId) -> PathBuf {
        self.dir
            .join(format!(".{}.binding", hex::encode(id.as_bytes())))
    }
    fn binding(&self, id: ConversationId) -> io::Result<Option<Binding>> {
        let path = self.receipt(id);
        if !path.try_exists()? {
            return Ok(None);
        }
        let meta = fs::symlink_metadata(&path)?;
        if !meta.is_file() || meta.len() > 2048 {
            return Err(invalid("invalid favorite binding"));
        }
        let mut bytes = Vec::new();
        fs::File::open(&path)?.take(2049).read_to_end(&mut bytes)?;
        if bytes.len() > 2048 {
            return Err(invalid("oversized favorite binding"));
        }
        let (nonce, data) = bytes
            .split_at_checked(NONCE_SIZE)
            .ok_or_else(|| invalid("invalid favorite binding"))?;
        let plain =
            decrypt_data(data, nonce.try_into().unwrap(), &self.key).map_err(io::Error::other)?;
        let value: Binding = serde_json::from_slice(&plain)?;
        if &value.file != id.as_bytes() {
            return Err(invalid("favorite binding mismatch"));
        }
        Ok(Some(value))
    }
    fn write_binding(&self, value: &Binding) -> io::Result<()> {
        let path = self.receipt(ConversationId::new(value.file));
        let (bytes, nonce) =
            encrypt_data(&serde_json::to_vec(value)?, &self.key).map_err(io::Error::other)?;
        let mut out = tempfile::NamedTempFile::new_in(&self.dir)?;
        out.write_all(&nonce)?;
        out.write_all(&bytes)?;
        out.as_file().sync_all()?;
        out.persist(&path).map_err(|e| e.error)?;
        sync_parent(&path)
    }
    pub(in crate::node) fn remember_expected(
        &self,
        id: ConversationId,
        digest: [u8; 32],
    ) -> io::Result<()> {
        if let Some(old) = self.binding(id)? {
            if old.digest != digest {
                return Err(invalid("favorite digest changed"));
            }
            return Ok(());
        }
        self.write_binding(&Binding {
            file: *id.as_bytes(),
            digest,
            original: *id.as_bytes(),
            prefix: None,
            previous: None,
        })
    }
    pub(in crate::node) fn expected_digest(
        &self,
        id: ConversationId,
    ) -> io::Result<Option<[u8; 32]>> {
        Ok(self.binding(id)?.map(|b| b.digest))
    }
    pub(in crate::node) fn was_retained(&self, id: ConversationId) -> bool {
        self.binding(id)
            .ok()
            .flatten()
            .is_some_and(|b| b.prefix.is_some())
    }
    pub(super) fn context_id(
        &self,
        id: ConversationId,
        prefix: [u8; 8],
    ) -> io::Result<ConversationId> {
        if !self.retention {
            return Ok(id);
        }
        Ok(self
            .binding(id)?
            .and_then(|b| {
                if b.prefix == Some(prefix) {
                    Some(b.original)
                } else {
                    b.previous
                        .filter(|(old, _)| *old == prefix)
                        .map(|(_, id)| id)
                }
            })
            .map_or(id, ConversationId::new))
    }
    fn prefix(path: &Path) -> io::Result<[u8; 8]> {
        let mut header = [0; 16];
        fs::File::open(path)?.read_exact(&mut header)?;
        Ok(header[8..].try_into().unwrap())
    }
    pub(in crate::node) fn reuse_ciphertext(
        &self,
        mut write: PreparedMediaWrite,
        digest: [u8; 32],
        size: u64,
        mut check: impl FnMut() -> io::Result<()>,
    ) -> io::Result<PreparedMediaWrite> {
        write.digest = Some(digest);
        let Some(candidate) = self.by_digest.lock().unwrap().get(&digest).copied() else {
            return Ok(write);
        };
        if candidate == write.conversation {
            return Ok(write);
        }
        let Some((path, false)) = self.selected_file(candidate)? else {
            return Ok(write);
        };
        let link = write.directory.path().join("shared.part");
        if fs::hard_link(path, &link).is_err() {
            return Ok(write);
        }
        if self
            .verify_file(&link, candidate, size, &mut check)
            .is_err()
        {
            check()?;
            return Ok(write);
        }
        let prefix = Self::prefix(&link)?;
        let Some(binding) = self.binding(candidate)? else {
            return Ok(write);
        };
        if binding.prefix != Some(prefix) || binding.digest != digest {
            return Ok(write);
        }
        write.shared = Some(binding.original);
        Ok(write)
    }
    pub(in crate::node) fn publish_retained(&self, write: PreparedMediaWrite) -> io::Result<()> {
        let id = write.conversation;
        let digest = write.digest;
        if let Some(digest) = digest {
            if self.expected_digest(id)?.is_some_and(|old| old != digest) {
                return Err(invalid("favorite attachment checksum mismatch"));
            }
            let name = if write.shared.is_some() {
                "shared.part"
            } else {
                "ciphertext.part"
            };
            let prefix = Self::prefix(&write.directory.path().join(name))?;
            // Keep the authentication context of the currently published
            // object until the rename succeeds, including across a crash.
            let previous = if let Some((current, false)) = self.selected_file(id)? {
                Self::prefix(&current)
                    .ok()
                    .map(|old| {
                        self.context_id(id, old)
                            .map(|original| (old, *original.as_bytes()))
                    })
                    .transpose()?
            } else {
                None
            };
            self.write_binding(&Binding {
                previous,
                file: *id.as_bytes(),
                digest,
                original: write.shared.unwrap_or(*id.as_bytes()),
                prefix: Some(prefix),
            })?;
        }
        self.publish_prepared(write)?;
        if let Some(digest) = digest {
            let mut index = self.by_digest.lock().unwrap();
            if index.len() >= 4096 {
                index.clear()
            }
            index.insert(digest, id);
        }
        Ok(())
    }
}
