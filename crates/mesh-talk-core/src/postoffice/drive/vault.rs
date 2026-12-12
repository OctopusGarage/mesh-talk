//! Device-isolated, quota-limited ciphertext. No user-controlled path components.
use super::*;
use tokio::io::{AsyncSeekExt, AsyncWriteExt};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Vault {
    pub root: PathBuf,
    pub bytes_per_device: u64,
    pub reserve_bytes: u64,
    #[serde(skip)]
    writer: tokio::sync::Mutex<()>,
}
impl Vault {
    pub(super) fn valid(&self) -> bool {
        self.root.is_absolute()
            && self.root.symlink_metadata().is_ok_and(|m| m.is_dir())
            && self.bytes_per_device > 0
            && self.reserve_bytes >= 64 << 20
    }
    fn directory(&self, reader: &str) -> Option<PathBuf> {
        if reader.len() != 32 || !reader.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let root = self.root.join(reader);
        if !root.exists() {
            std::fs::create_dir(&root).ok()?;
            crate::node::media_store::sync_parent(&root).ok()?;
        }
        root.symlink_metadata().ok()?.is_dir().then_some(root)
    }
    async fn admit(&self, root: &Path, len: u64) -> Option<()> {
        let mut entries = tokio::fs::read_dir(root).await.ok()?;
        let mut bytes = len;
        let mut count = 0;
        while let Some(entry) = entries.next_entry().await.ok()? {
            count += 1;
            if count > 4096 || !entry.file_type().await.ok()?.is_file() {
                return None;
            }
            bytes = bytes.checked_add(entry.metadata().await.ok()?.len())?;
        }
        (count < 4096
            && bytes <= self.bytes_per_device
            && crate::storage::space::available_bytes(root).ok()?
                >= self.reserve_bytes.checked_add(len)?)
        .then_some(())
    }
    pub(super) async fn serve<IO: AsyncRead + AsyncWrite + Unpin + Send>(
        &self,
        ch: &mut SecureChannel<IO>,
        request: Request,
    ) -> Option<()> {
        let _guard = self.writer.try_lock().ok()?;
        let root = self.directory(&ch.peer_identity().user_id())?;
        match request {
            Request::Retain(id, len) if len <= 65 << 30 => {
                let path = root.join(id.to_string());
                self.admit(&root, len).await?;
                let (file, temp) = tempfile::NamedTempFile::new_in(&root).ok()?.into_parts();
                let mut file = tokio::fs::File::from_std(file);
                ch.send(b"ready").await.ok()?;
                let mut left = len;
                let mut digest = Sha256::new();
                while left > 0 {
                    let block = tokio::time::timeout(Duration::from_secs(10), ch.recv())
                        .await
                        .ok()?
                        .ok()?;
                    if block.len() as u64 != left.min(32768) {
                        return None;
                    }
                    file.write_all(&block).await.ok()?;
                    digest.update(&block);
                    left -= block.len() as u64;
                }
                let hash: [u8; 32] = digest.finalize().into();
                if ch.recv().await.ok()?.as_slice() != hash {
                    return None;
                }
                file.flush().await.ok()?;
                file.sync_all().await.ok()?;
                drop(file);
                temp.persist(&path).ok()?;
                crate::node::media_store::sync_parent(&path).ok()?;
                ch.send(&hash).await.ok()?;
            }
            Request::Retrieve(id) | Request::Range(id, _, _) => {
                let path = root.join(id.to_string());
                let meta = tokio::fs::symlink_metadata(&path).await.ok()?;
                if !meta.is_file() || meta.len() > self.bytes_per_device {
                    return None;
                }
                let mut file = tokio::fs::File::open(path).await.ok()?;
                let mut left = if let Request::Range(_, offset, len) = request {
                    if len == 0 || len > 3 << 20 || offset.checked_add(len)? > meta.len() {
                        return None;
                    }
                    file.seek(std::io::SeekFrom::Start(offset)).await.ok()?;
                    len
                } else {
                    meta.len()
                };
                ch.send(&left.to_le_bytes()).await.ok()?;
                let mut buf = vec![0; 32768];
                while left > 0 {
                    let len = left.min(32768) as usize;
                    file.read_exact(&mut buf[..len]).await.ok()?;
                    ch.send(&buf[..len]).await.ok()?;
                    left -= len as u64;
                }
            }
            Request::Release(id) => {
                let path = root.join(id.to_string());
                match tokio::fs::remove_file(&path).await {
                    Ok(()) => crate::node::media_store::sync_parent(&path).ok()?,
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                    _ => return None,
                }
                ch.send(b"released").await.ok()?;
            }
            _ => return None,
        }
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::identity::device::DeviceIdentity;
    #[tokio::test]
    async fn quota_integrity_receipt_and_device_isolation() {
        let root = tempfile::tempdir().unwrap();
        let vault = Vault {
            root: root.path().into(),
            bytes_per_device: 10,
            reserve_bytes: 64 << 20,
            writer: Default::default(),
        };
        let office = DeviceIdentity::generate();
        let client = DeviceIdentity::generate();
        let other = DeviceIdentity::generate();
        let id = Uuid::new_v4();
        let payload = b"cipher";
        for (reader, request, allowed) in [
            (&client, Request::Retain(id, 6), true),
            (&client, Request::Retain(Uuid::new_v4(), 5), false),
            (&other, Request::Retrieve(id), false),
            (&client, Request::Retrieve(id), true),
            (&client, Request::Release(id), true),
            (&client, Request::Retrieve(id), false),
        ] {
            let (a, b) = tokio::io::duplex(64 * 1024);
            let public = office.public();
            let (served, received) = tokio::join!(
                async {
                    let mut ch = SecureChannel::accept(a, &office).await.unwrap();
                    vault.serve(&mut ch, request.clone()).await
                },
                async {
                    let mut ch = SecureChannel::connect(b, reader, Some(&public))
                        .await
                        .unwrap();
                    let first = ch.recv().await.ok()?;
                    match request {
                        Request::Retain(..) => {
                            assert_eq!(first, b"ready");
                            ch.send(payload).await.unwrap();
                            let digest: [u8; 32] = Sha256::digest(payload).into();
                            ch.send(&digest).await.unwrap();
                            assert_eq!(ch.recv().await.unwrap(), digest);
                        }
                        Request::Retrieve(..) => assert_eq!(ch.recv().await.unwrap(), payload),
                        Request::Release(..) => assert_eq!(first, b"released"),
                        _ => unreachable!(),
                    }
                    Some(())
                }
            );
            assert_eq!((served.is_some(), received.is_some()), (allowed, allowed));
        }
    }
}
