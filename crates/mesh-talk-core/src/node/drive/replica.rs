//! A receipt applies to one immutable object and one device. It says nothing
//! about current reachability. No decryption key is sent to an office.
use super::*;
use sha2::{Digest, Sha256};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ReplicaAction {
    Retain,
    Repair,
    Release,
}

fn failed() -> NodeError {
    invalid("Office unavailable, storage refused, or replica incomplete")
}

mod resume;
fn opaque(object: &Object, office: &str) -> Result<Uuid, NodeError> {
    let mut digest = Sha256::new();
    digest.update(b"mesh-drive-office-v1");
    digest.update(object.id.as_bytes());
    digest.update(office.as_bytes());
    Uuid::from_slice(&digest.finalize()[..16]).map_err(|_| failed())
}
impl Node {
    pub async fn drive_replica(
        &self,
        office: &str,
        id: &str,
        revision: i64,
        action: ReplicaAction,
        mut guard: impl FnMut(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError> + Send,
    ) -> Result<(), NodeError> {
        let object = self.drive_object(id, revision)?;
        if matches!(action, ReplicaAction::Release)
            && self.drive_read(|c, owner| {
                Ok(c.query_row(
                "SELECT EXISTS(SELECT 1 FROM drive_policy_v1 WHERE owner=? AND id=? AND device=?)",
                params![owner, id, office],
                |r| r.get::<_, bool>(0),
            )?)
            })?
        {
            return Err(invalid(
                "Disable automatic copies before releasing this replica",
            ));
        }
        let opaque = opaque(&object, office)?;
        let len = object.size + object.size.div_ceil(256 * 1024) * 28;
        let root = self.drive_root();
        let path = root.join(object.id.to_string());
        let request = match action {
            ReplicaAction::Retain => Request::Retain(opaque, len),
            ReplicaAction::Repair => Request::Retrieve(opaque),
            ReplicaAction::Release => Request::Release(opaque),
        };
        let transfer = async {
            guard(&mut || Ok(()))?;
            let mut channel = self.drive_request("office", office, request).await?;
            let response = tokio::time::timeout(Duration::from_secs(12), channel.recv())
                .await
                .map_err(|_| failed())?
                .map_err(|_| failed())?;
            match action {
                ReplicaAction::Retain => {
                    let offset = if response == b"ready" {
                        0
                    } else {
                        u64::from_le_bytes(response.as_slice().try_into().map_err(|_| failed())?)
                    };
                    if offset > len {
                        return Err(failed());
                    }
                    let mut input = tokio::fs::File::open(&path).await.map_err(io)?;
                    if input.metadata().await.map_err(io)?.len() != len {
                        return Err(failed());
                    }
                    let mut hash = Sha256::new();
                    let mut verify = Verifier::new(&object);
                    let mut buf = vec![0; 32768];
                    let mut left = len;
                    while left > 0 {
                        let pos = len - left;
                        let remaining = if pos < offset { offset - pos } else { left };
                        let n = remaining.min(32768) as usize;
                        input.read_exact(&mut buf[..n]).await.map_err(io)?;
                        guard(&mut || Ok(()))?;
                        verify.push(&buf[..n])?;
                        hash.update(&buf[..n]);
                        if pos >= offset {
                            channel.send(&buf[..n]).await.map_err(|_| failed())?;
                        }
                        left -= n as u64;
                    }
                    verify.finish(&object)?;
                    let expected: [u8; 32] = hash.finalize().into();
                    guard(&mut || self.drive_object(id, revision).map(|_| ()))?;
                    channel.send(&expected).await.map_err(|_| failed())?;
                    if channel.recv().await.map_err(|_| failed())?.as_slice() != expected {
                        return Err(failed());
                    }
                }
                ReplicaAction::Repair => {
                    if response != len.to_le_bytes() {
                        return Err(failed());
                    }
                    tokio::fs::create_dir_all(&root).await.map_err(io)?;
                    if crate::storage::space::available_bytes(&root).map_err(io)? < len + (64 << 20)
                    {
                        return Err(failed());
                    }
                    let (file, temp) = tempfile::NamedTempFile::new_in(&root)
                        .map_err(io)?
                        .into_parts();
                    let mut output = tokio::fs::File::from_std(file);
                    let mut left = len;
                    let mut verify = Verifier::new(&object);
                    while left > 0 {
                        let part = channel.recv().await.map_err(|_| failed())?;
                        if part.len() as u64 != left.min(32768) {
                            return Err(failed());
                        }
                        guard(&mut || Ok(()))?;
                        output.write_all(&part).await.map_err(io)?;
                        left -= part.len() as u64;
                        verify.push(&part)?;
                    }
                    verify.finish(&object)?;
                    output.flush().await.map_err(io)?;
                    output.sync_all().await.map_err(io)?;
                    drop(output);
                    let mut temp = Some(temp);
                    guard(&mut || {
                        self.drive_object(id, revision)?;
                        temp.take()
                            .ok_or_else(failed)?
                            .persist(&path)
                            .map_err(|e| io(e.error))?;
                        super::super::media_store::sync_parent(&path).map_err(io)
                    })?;
                }
                ReplicaAction::Release => {
                    if response != b"released" {
                        return Err(failed());
                    }
                }
            }
            guard(&mut || {
                self.storage.database().transaction(|c| {
                    self.storage.check_participant_account_on(c)?;
                    let owner = self.account_id();
                    if matches!(action, ReplicaAction::Release) {
                        let sql =
                            "DELETE FROM drive_replica_v1 WHERE owner=? AND id=? AND office=?";
                        c.execute(sql, params![owner, id, office])?;
                    } else {
                        let sql = "INSERT OR REPLACE INTO drive_replica_v1 SELECT owner,id,?
                            FROM drive_v1 WHERE owner=? AND id=? AND revision=? AND trash=0";
                        if c.execute(sql, params![office, owner, id, revision])? != 1 {
                            return Err(LogError::StaleCursor);
                        }
                    }
                    Ok(())
                })?;
                Ok(())
            })
        };
        tokio::time::timeout(Duration::from_secs(300), transfer)
            .await
            .map_err(|_| failed())?
    }
}

// Never confirm an upload over a good replica until the local bytes have
// passed the same authentication and ordering checks as a repair.
pub(super) struct Verifier {
    key: mesh_storage::EncryptionKey,
    remaining: u64,
    digest: Sha256,
    frame: Vec<u8>,
}
impl Verifier {
    pub(super) fn new(object: &Object) -> Self {
        Self {
            key: mesh_storage::EncryptionKey::from_derived_key(object.key),
            remaining: object.size,
            digest: Sha256::new(),
            frame: Vec::with_capacity(300_000),
        }
    }
    pub(super) fn push(&mut self, part: &[u8]) -> Result<(), NodeError> {
        self.frame.extend_from_slice(part);
        while self.remaining > 0 {
            let n = self.remaining.min(256 * 1024) as usize;
            if self.frame.len() < n + 28 {
                break;
            }
            let nonce = self.frame[..12].try_into().map_err(|_| failed())?;
            let plain = mesh_storage::decrypt_data(&self.frame[12..n + 28], &nonce, &self.key)
                .map_err(|_| failed())?;
            self.digest.update(&plain);
            self.remaining -= n as u64;
            self.frame.drain(..n + 28);
        }
        Ok(())
    }
    pub(super) fn finish(self, object: &Object) -> Result<(), NodeError> {
        if !self.frame.is_empty()
            || self.remaining != 0
            || <[u8; 32]>::from(self.digest.finalize()) != object.digest
        {
            return Err(failed());
        }
        Ok(())
    }
}
