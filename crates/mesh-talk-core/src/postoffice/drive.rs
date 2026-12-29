//! Operator-published files. Only explicit immutable snapshots are served.
//! This role never enters the mailbox capacity or federation inventory.
mod vault;
use crate::{
    node::{
        DriveEntry,
        drive::{PREFIX, Request},
    },
    transport::SecureChannel,
};
use mesh_blob::BlobStreamVerifier;
use serde::Deserialize;
#[cfg(test)]
use sha2::{Digest, Sha256};
use std::{
    io::{self, Read},
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite};
use uuid::Uuid;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Library {
    readers: Vec<String>,
    files: Vec<Publication>,
    vault: Option<vault::Vault>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Publication {
    path: PathBuf,
    sha256: String,
    size: u64,
}
impl Publication {
    fn entry(&self) -> Option<DriveEntry> {
        let digest = self.digest()?;
        let name = self.path.file_name()?.to_str()?;
        crate::node::drive::name_ok(name).ok()?;
        let id = Uuid::from_slice(&digest[..16]).ok()?.to_string();
        Some(DriveEntry {
            publication: None,
            sha256: Some(hex::encode(digest)),
            access_mask: 16,
            id,
            name: name.into(),
            parent: String::new(),
            size: self.size,
            revision: 1,
            modified: 0,
            folder: false,
            shared: true,
            replicas: 0,
        })
    }
    fn digest(&self) -> Option<[u8; 32]> {
        hex::decode(&self.sha256).ok()?.try_into().ok()
    }
}
pub struct Service {
    library: Library,
    slots: tokio::sync::Semaphore,
    waiting: tokio::sync::Semaphore,
}
async fn busy<IO: AsyncRead + AsyncWrite + Unpin + Send>(
    ch: &mut SecureChannel<IO>,
    request: &Request,
) {
    if matches!(request, Request::Retain(..)) {
        let _ = tokio::time::timeout(
            Duration::from_secs(1),
            ch.send(crate::node::drive::RETAIN_BUSY),
        )
        .await;
    }
}

impl Service {
    async fn acquire(&self, request: &Request) -> Option<tokio::sync::SemaphorePermit<'_>> {
        if let Ok(permit) = self.slots.try_acquire() {
            return Some(permit);
        }
        if !matches!(request, Request::Retain(..)) {
            return None;
        }
        let _waiting = self.waiting.try_acquire().ok()?;
        tokio::time::timeout(Duration::from_millis(500), self.slots.acquire())
            .await
            .ok()?
            .ok()
    }

    pub fn load(path: &Path) -> io::Result<Self> {
        let mut data = Vec::new();
        std::fs::File::open(path)?
            .take(262145)
            .read_to_end(&mut data)?;
        if data.len() > 262144 {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let library: Library = serde_json::from_slice(&data)?;
        let mut ids = std::collections::HashSet::new();
        if library.vault.as_ref().is_some_and(|v| !v.valid())
            || library.readers.is_empty()
            || library.readers.len() > 1024
            || library
                .readers
                .iter()
                .any(|id| id.len() != 32 || !id.bytes().all(|b| b.is_ascii_hexdigit()))
            || library.files.len() > 512
            || library.files.iter().any(|file| {
                !file.path.is_absolute()
                    || file.size > 64 << 30
                    || file.entry().is_none_or(|item| !ids.insert(item.id))
            })
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Invalid drive library",
            ));
        }
        Ok(Self {
            library,
            slots: tokio::sync::Semaphore::new(2),
            waiting: tokio::sync::Semaphore::new(6),
        })
    }
    pub async fn serve<IO: AsyncRead + AsyncWrite + Unpin + Send>(
        &self,
        ch: &mut SecureChannel<IO>,
        first: &[u8],
    ) {
        if !first.starts_with(PREFIX)
            || first.len() > 256
            || !self.library.readers.contains(&ch.peer_identity().user_id())
        {
            return;
        }
        let Ok(request) = serde_json::from_slice::<Request>(&first[PREFIX.len()..]) else {
            return;
        };
        let _ = tokio::time::timeout(Duration::from_secs(300), async {
            let Some(_permit) = self.acquire(&request).await else {
                busy(ch, &request).await;
                return None;
            };
            match request {
                Request::List(offset) => {
                    let page: Vec<_> = self
                        .library
                        .files
                        .iter()
                        .skip(offset as usize)
                        .take(21)
                        .filter_map(Publication::entry)
                        .collect();
                    ch.send(&serde_json::to_vec(&page).ok()?).await.ok()?;
                }
                Request::Get(id, 1) => {
                    let file = self
                        .library
                        .files
                        .iter()
                        .find(|f| f.entry().is_some_and(|e| e.id == id))?;
                    if !tokio::fs::symlink_metadata(&file.path)
                        .await
                        .ok()?
                        .is_file()
                    {
                        return None;
                    }
                    let mut input = tokio::fs::File::open(&file.path).await.ok()?;
                    let meta = input.metadata().await.ok()?;
                    if !meta.is_file() || meta.len() != file.size {
                        return None;
                    }
                    // Verify the entire selected snapshot before releasing any bytes.
                    let expected = file.digest()?;
                    let mut buf = vec![0u8; 32768];
                    if crate::storage::space::available_bytes(&std::env::temp_dir()).ok()?
                        < file.size.saturating_mul(2) + (64 << 20)
                    {
                        return None;
                    }
                    let mut verifier = BlobStreamVerifier::new(file.size);
                    let mut staged = tokio::fs::File::from_std(tempfile::tempfile().ok()?);
                    while verifier.remaining() > 0 {
                        let len = verifier.remaining().min(buf.len() as u64) as usize;
                        input.read_exact(&mut buf[..len]).await.ok()?;
                        verifier.push(&buf[..len]).ok()?;
                        tokio::io::AsyncWriteExt::write_all(&mut staged, &buf[..len])
                            .await
                            .ok()?;
                    }
                    verifier.finish(&expected).ok()?;
                    tokio::io::AsyncSeekExt::rewind(&mut staged).await.ok()?;
                    ch.send(&serde_json::to_vec(&(file.size, expected)).ok()?)
                        .await
                        .ok()?;
                    while let n @ 1..=usize::MAX = staged.read(&mut buf).await.ok()? {
                        ch.send(&buf[..n]).await.ok()?;
                    }
                }
                other => return self.library.vault.as_ref()?.serve(ch, other).await,
            }
            Some(())
        })
        .await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::identity::device::DeviceIdentity;
    #[tokio::test(start_paused = true)]
    async fn upload_queue_is_bounded_fifo_and_reclaims_cancelled_waiters() {
        let root = tempfile::tempdir().unwrap();
        let config = root.path().join("library.json");
        let reader = DeviceIdentity::generate();
        std::fs::write(
            &config,
            serde_json::json!({"readers":[reader.user_id()],"files":[]}).to_string(),
        )
        .unwrap();
        let service = Service::load(&config).unwrap();
        let req = Request::Retain(Uuid::new_v4(), 1);
        let first = service.acquire(&req).await.unwrap();
        let _second = service.acquire(&req).await.unwrap();
        let mut queue = Vec::new();
        for _ in 0..6 {
            let mut waiting = Box::pin(service.acquire(&req));
            assert!(futures_util::poll!(&mut waiting).is_pending());
            queue.push(waiting);
        }
        assert!(service.acquire(&req).await.is_none());
        assert!(service.acquire(&Request::List(0)).await.is_none());
        drop(queue.pop());
        assert_eq!(service.waiting.available_permits(), 1);
        drop(first);
        assert!(futures_util::poll!(&mut queue[1]).is_pending());
        let _next = queue.remove(0).await.unwrap();
        for waiting in queue {
            assert!(waiting.await.is_none());
        }
        assert_eq!(service.waiting.available_permits(), 6);
    }

    async fn fetch(service: &Service, reader: &DeviceIdentity, id: String) -> Option<Vec<u8>> {
        let office = DeviceIdentity::generate();
        let (client, server) = tokio::io::duplex(64 * 1024);
        let peer = office.public();
        let (send, receive) = tokio::join!(
            async {
                let mut channel = SecureChannel::accept(server, &office).await.unwrap();
                let first = channel.recv().await.unwrap();
                service.serve(&mut channel, &first).await;
            },
            async {
                let mut channel = SecureChannel::connect(client, reader, Some(&peer))
                    .await
                    .unwrap();
                let mut bytes = PREFIX.to_vec();
                bytes.extend(serde_json::to_vec(&Request::Get(id, 1)).unwrap());
                channel.send(&bytes).await.unwrap();
                channel.recv().await.ok()?;
                channel.recv().await.ok()
            }
        );
        let () = send;
        receive
    }
    #[tokio::test]
    async fn pinned_publication_requires_enrollment_and_exact_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("config.json");
        let file = dir.path().join("guide.txt");
        let reader = DeviceIdentity::generate();
        std::fs::write(&file, b"guide").unwrap();
        let body = serde_json::json!({"readers":[reader.user_id()],"files":[{"path":file,"size":5,"sha256":hex::encode(Sha256::digest(b"guide"))}]});
        std::fs::write(&config, body.to_string()).unwrap();
        let service = Service::load(&config).unwrap();
        let id = service.library.files[0].entry().unwrap().id;
        assert_eq!(
            fetch(&service, &reader, id.clone()).await.unwrap(),
            b"guide"
        );
        assert!(
            fetch(&service, &DeviceIdentity::generate(), id.clone())
                .await
                .is_none()
        );
        std::fs::write(file, b"other").unwrap();
        assert!(fetch(&service, &reader, id).await.is_none());
    }
}
