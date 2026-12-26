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
            let mut delays = [100, 300, 900].into_iter();
            let (mut channel, response) = loop {
                guard(&mut || Ok(()))?;
                let mut channel = self
                    .drive_request("office", office, request.clone())
                    .await?;
                let response = tokio::time::timeout(Duration::from_secs(12), channel.recv())
                    .await
                    .map_err(|_| failed())?
                    .map_err(|_| failed())?;
                if !matches!(action, ReplicaAction::Retain) || response != RETAIN_BUSY {
                    break (channel, response);
                }
                drop(channel);
                let delay = delays.next().ok_or_else(failed)?;
                let jitter = u64::from(Uuid::new_v4().as_bytes()[0]) % 100;
                tokio::time::sleep(Duration::from_millis(delay + jitter)).await;
                guard(&mut || self.drive_object(id, revision).map(|_| ()))?;
            };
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
                    let mut staged = crate::node::content::StagedWrite::new(&root).map_err(io)?;
                    let mut reader = crate::node::content::FrameReader::fixed(len, 32768);
                    let mut verify = Verifier::new(&object);
                    while let Some(part) = reader.next(&mut channel).await.map_err(|_| failed())? {
                        guard(&mut || Ok(()))?;
                        staged.output.write_all(&part).await.map_err(io)?;
                        verify.push(&part)?;
                    }
                    verify.finish(&object)?;
                    let mut temp = Some(staged.finish().await.map_err(io)?);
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
    stream: mesh_blob::BlobStreamVerifier,
    frame: Vec<u8>,
}
impl Verifier {
    pub(super) fn new(object: &Object) -> Self {
        Self {
            key: mesh_storage::EncryptionKey::from_derived_key(object.key),
            stream: mesh_blob::BlobStreamVerifier::new(object.size),
            frame: Vec::new(),
        }
    }

    fn authenticate(
        key: &mesh_storage::EncryptionKey,
        stream: &mut mesh_blob::BlobStreamVerifier,
        frame: &[u8],
    ) -> Result<(), NodeError> {
        let nonce = frame[..12].try_into().map_err(|_| failed())?;
        let plain = mesh_storage::decrypt_data(&frame[12..], &nonce, key).map_err(|_| failed())?;
        stream.push(&plain).map_err(|_| failed())
    }

    pub(super) fn push(&mut self, mut part: &[u8]) -> Result<(), NodeError> {
        while !part.is_empty() {
            if self.stream.remaining() == 0 {
                return Err(failed());
            }
            let size = self.stream.remaining().min(256 << 10) as usize + 28;
            if self.frame.is_empty() && part.len() >= size {
                Self::authenticate(&self.key, &mut self.stream, &part[..size])?;
                part = &part[size..];
            } else {
                let take = part.len().min(size - self.frame.len());
                self.frame.extend_from_slice(&part[..take]);
                part = &part[take..];
                if self.frame.len() == size {
                    Self::authenticate(&self.key, &mut self.stream, &self.frame)?;
                    self.frame.clear();
                }
            }
        }
        Ok(())
    }

    // Range boundaries must coincide with frame boundaries. A late bad
    // frame must roll back even the valid frames from this same holder.
    fn accept_segment(&mut self, segment: &[u8]) -> bool {
        if !self.frame.is_empty() || segment.is_empty() {
            return false;
        }
        let prefix = self.stream.clone();
        if self.push(segment).is_err() || !self.frame.is_empty() {
            self.stream = prefix;
            self.frame.clear();
            return false;
        }
        true
    }

    pub(super) fn finish(self, object: &Object) -> Result<(), NodeError> {
        if !self.frame.is_empty() {
            return Err(failed());
        }
        self.stream
            .finish(&object.digest)
            .map(|_| ())
            .map_err(|_| failed())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retry_preserves_prefix_and_borrows_complete_frames() {
        let plain = vec![17; (256 << 10) + 19];
        let object = Object {
            id: Uuid::new_v4(),
            size: plain.len() as u64,
            key: [9; 32],
            digest: Sha256::digest(&plain).into(),
        };
        let key = mesh_storage::EncryptionKey::from_derived_key(object.key);
        let mut bytes = Vec::new();
        for chunk in plain.chunks(256 << 10) {
            let (sealed, nonce) = mesh_storage::encrypt_data(chunk, &key).unwrap();
            bytes.extend_from_slice(&nonce);
            bytes.extend_from_slice(&sealed);
        }
        let mut verify = Verifier::new(&object);
        let (first, tail) = bytes.split_at((256 << 10) + 28);
        assert!(verify.accept_segment(first));
        assert_eq!(verify.frame.capacity(), 0);
        assert!(!verify.accept_segment(&tail[..tail.len() - 1]));
        assert!(!verify.accept_segment(&[tail, &[1]].concat()));
        assert!(verify.accept_segment(tail));
        verify.finish(&object).unwrap();

        let mut split = Verifier::new(&object);
        split.push(&bytes[..5]).unwrap();
        assert!(!split.accept_segment(first));
        split.push(&bytes[5..]).unwrap();
        split.finish(&object).unwrap();
    }
}
