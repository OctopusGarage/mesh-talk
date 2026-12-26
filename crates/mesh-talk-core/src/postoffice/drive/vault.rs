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
    active: std::sync::Mutex<std::collections::BTreeMap<String, u64>>,
}
// A device owns its quota scan, partials and publications for the entire
// operation. The map lock protects counters only and never spans I/O.
struct Claim<'a> {
    vault: &'a Vault,
    device: String,
}

impl Drop for Claim<'_> {
    fn drop(&mut self) {
        self.vault
            .active
            .lock()
            .expect("vault admission")
            .remove(&self.device);
    }
}

impl Claim<'_> {
    fn reserve(&self, suffix: u64) -> Option<u64> {
        let mut active = self.vault.active.lock().expect("vault admission");
        *active.get_mut(&self.device)? = suffix;
        active
            .values()
            .try_fold(self.vault.reserve_bytes, |total, bytes| {
                total.checked_add(*bytes)
            })
    }
}

impl Vault {
    fn claim(&self, device: String) -> Option<Claim<'_>> {
        let mut active = self.active.lock().expect("vault admission");
        if active.contains_key(&device) {
            return None;
        }
        active.insert(device.clone(), 0);
        Some(Claim {
            vault: self,
            device,
        })
    }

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
    async fn admit(&self, root: &Path, partial: &Path, len: u64) -> Option<u64> {
        let mut entries = tokio::fs::read_dir(root).await.ok()?;
        let mut bytes = len;
        let mut count = 0;
        let mut reclaimed = 0;
        let mut saved = None;
        while let Some(entry) = entries.next_entry().await.ok()? {
            count += 1;
            if count > 4096 || !entry.file_type().await.ok()?.is_file() {
                return None;
            }
            let meta = entry.metadata().await.ok()?;
            if entry.path().extension().is_some_and(|ext| ext == "upload")
                && entry.path().file_stem()?.to_str()?.parse::<Uuid>().is_ok()
                && meta
                    .modified()
                    .ok()?
                    .elapsed()
                    .is_ok_and(|age| age >= Duration::from_secs(86400))
            {
                tokio::fs::remove_file(entry.path()).await.ok()?;
                reclaimed += 1;
                continue;
            }
            if entry.path() == partial {
                saved = Some(meta.len());
            } else {
                bytes = bytes.checked_add(meta.len())?;
            }
        }
        let offset = saved.unwrap_or(0);
        ((count - reclaimed < 4096 || saved.is_some())
            && bytes <= self.bytes_per_device
            && offset <= len)
            .then_some(offset)
    }
    pub(super) async fn serve<IO: AsyncRead + AsyncWrite + Unpin + Send>(
        &self,
        ch: &mut SecureChannel<IO>,
        request: Request,
    ) -> Option<()> {
        let Some(claim) = self.claim(ch.peer_identity().user_id()) else {
            super::busy(ch, &request).await;
            return None;
        };
        let root = self.directory(&claim.device)?;
        match request {
            Request::Retain(id, len) if len <= 65 << 30 => {
                let path = root.join(id.to_string());
                let partial = path.with_extension("upload");
                let offset = self.admit(&root, &partial, len).await?;
                // Publish our reservation before sampling free space. Later
                // admissions count our entire suffix until this claim drops.
                let required = claim.reserve(len.checked_sub(offset)?)?;
                if crate::storage::space::available_bytes(&root).ok()? < required {
                    return None;
                }
                let mut file = tokio::fs::OpenOptions::new()
                    .create(true)
                    .truncate(false)
                    .read(true)
                    .write(true)
                    .open(&partial)
                    .await
                    .ok()?;
                if offset == 0 {
                    ch.send(b"ready").await.ok()?;
                } else {
                    ch.send(&offset.to_le_bytes()).await.ok()?;
                }
                let mut verifier = BlobStreamVerifier::new(len);
                let mut prefix = offset;
                let mut buf = vec![0; 32768];
                while prefix > 0 {
                    let size = prefix.min(32768) as usize;
                    file.read_exact(&mut buf[..size]).await.ok()?;
                    verifier.push(&buf[..size]).ok()?;
                    prefix -= size as u64;
                }
                // The client authenticates the prefix before sending the suffix.
                // Keep the absolute transfer deadline even when that scan is slow.
                let mut wait = if offset == 0 { 10 } else { 300 };
                while verifier.remaining() > 0 {
                    let block = tokio::time::timeout(Duration::from_secs(wait), ch.recv())
                        .await
                        .ok()?
                        .ok()?;
                    wait = 10;
                    if block.len() as u64 != verifier.remaining().min(32768) {
                        return None;
                    }
                    file.write_all(&block).await.ok()?;
                    verifier.push(&block).ok()?;
                }
                // A fully retained prefix may still be undergoing the client scan.
                // Otherwise apply the same idle limit as the next data frame.
                let trailer = tokio::time::timeout(Duration::from_secs(wait), ch.recv())
                    .await
                    .ok()?
                    .ok()?;
                let Ok(hash) = verifier.finish(&trailer) else {
                    drop(file);
                    tokio::fs::remove_file(&partial).await.ok()?;
                    return None;
                };
                file.flush().await.ok()?;
                file.sync_all().await.ok()?;
                drop(file);
                tokio::fs::rename(&partial, &path).await.ok()?;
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
                for item in [&path, &path.with_extension("upload")] {
                    match tokio::fs::remove_file(item).await {
                        Ok(()) => crate::node::media_store::sync_parent(&path).ok()?,
                        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                        _ => return None,
                    }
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
    #[test]
    fn device_claims_isolate_cleanup_and_share_checked_disk_reservations() {
        let vault = Vault {
            root: PathBuf::new(),
            bytes_per_device: 10,
            reserve_bytes: 64 << 20,
            active: Default::default(),
        };
        let one = vault.claim("first".into()).unwrap();
        assert!(vault.claim("first".into()).is_none());
        assert_eq!(one.reserve(4), Some(vault.reserve_bytes + 4));
        let two = vault.claim("second".into()).unwrap();
        assert_eq!(two.reserve(6), Some(vault.reserve_bytes + 10));
        drop(one);
        let replacement = vault.claim("first".into()).unwrap();
        assert_eq!(replacement.reserve(0), Some(vault.reserve_bytes + 6));
        assert_eq!(replacement.reserve(u64::MAX), None);
        drop(replacement);
        drop(two);
        assert!(vault.active.lock().unwrap().is_empty());
    }

    async fn burst(devices: usize, rounds: usize) {
        let root = tempfile::tempdir().unwrap();
        let config = root.path().join("library.json");
        let clients: Vec<_> = (0..devices).map(|_| DeviceIdentity::generate()).collect();
        let readers: Vec<_> = clients.iter().map(|client| client.user_id()).collect();
        let office = DeviceIdentity::generate();
        let body = serde_json::json!({"readers":readers,"files":[],"vault":{
            "root":root.path(),"bytes_per_device":16777216,"reserve_bytes":67108864
        }});
        std::fs::write(&config, body.to_string()).unwrap();
        let service = Service::load(&config).unwrap();
        let mut busy_count = 0;
        for _ in 0..rounds {
            let id = Uuid::new_v4();
            // Neither first writer can finish until a second device has
            // received ready. A global writer mutex cannot pass this barrier.
            let barrier = tokio::sync::Barrier::new(2);
            let arrivals = std::sync::atomic::AtomicUsize::new(0);
            let upload = |index: usize| {
                let (a, b) = tokio::io::duplex(65536);
                let (service, office, root, barrier, arrivals) =
                    (&service, &office, root.path(), &barrier, &arrivals);
                let client = &clients[index];
                async move {
                    let public = office.public();
                    let path = root.join(client.user_id()).join(id.to_string());
                    let (_, ok) = tokio::join!(
                        async {
                            let mut ch = SecureChannel::accept(a, office).await.unwrap();
                            let first = ch.recv().await.unwrap();
                            service.serve(&mut ch, &first).await;
                        },
                        async {
                            let mut ch = SecureChannel::connect(b, client, Some(&public))
                                .await
                                .unwrap();
                            let mut first = PREFIX.to_vec();
                            first.extend(serde_json::to_vec(&Request::Retain(id, 32768)).unwrap());
                            ch.send(&first).await.unwrap();
                            let response = ch.recv().await.unwrap();
                            if response == crate::node::drive::RETAIN_BUSY {
                                assert!(!path.exists());
                                return false;
                            }
                            assert_eq!(response, b"ready");
                            if arrivals.fetch_add(1, std::sync::atomic::Ordering::Relaxed) < 2 {
                                barrier.wait().await;
                            }
                            let data = vec![index as u8; 32768];
                            let hash: [u8; 32] = Sha256::digest(&data).into();
                            ch.send(&data).await.unwrap();
                            ch.send(&hash).await.unwrap();
                            assert_eq!(ch.recv().await.unwrap(), hash);
                            assert_eq!(std::fs::read(path).unwrap(), data);
                            true
                        }
                    );
                    ok
                }
            };
            let results = tokio::time::timeout(
                Duration::from_secs(30),
                futures_util::future::join_all((0..devices).map(upload)),
            )
            .await
            .unwrap();
            assert!(results.iter().filter(|ok| **ok).count() >= 2);
            for (client, ok) in results.into_iter().enumerate() {
                if !ok {
                    busy_count += 1;
                    assert!(upload(client).await);
                }
            }
            assert_eq!(service.slots.available_permits(), 2);
            assert_eq!(service.waiting.available_permits(), 6);
            assert!(
                service
                    .library
                    .vault
                    .as_ref()
                    .unwrap()
                    .active
                    .lock()
                    .unwrap()
                    .is_empty()
            );
        }
        eprintln!(
            "{} uploads verified, {busy_count} busy replies retried",
            devices * rounds
        );
    }

    #[tokio::test]
    async fn independent_devices_can_write_the_same_object_id_concurrently() {
        burst(2, 1).await;
    }

    #[tokio::test]
    #[ignore = "explicit multi-device pressure run"]
    async fn bounded_vault_pressure() {
        burst(128, 8).await;
    }

    #[tokio::test(start_paused = true)]
    async fn missing_trailer_releases_writer_and_allows_full_prefix_retry() {
        let root = tempfile::tempdir().unwrap();
        let vault = Vault {
            root: root.path().into(),
            bytes_per_device: 10,
            reserve_bytes: 64 << 20,
            active: Default::default(),
        };
        let office = DeviceIdentity::generate();
        let client = DeviceIdentity::generate();
        let id = Uuid::new_v4();
        let path = vault
            .directory(&client.public().user_id())
            .unwrap()
            .join(id.to_string());
        let partial = path.with_extension("upload");
        for retry in [false, true] {
            let (a, b) = tokio::io::duplex(4096);
            let public = office.public();
            let (served, ()) = tokio::join!(
                async {
                    let mut ch = SecureChannel::accept(a, &office).await.unwrap();
                    vault.serve(&mut ch, Request::Retain(id, 6)).await
                },
                async {
                    let mut ch = SecureChannel::connect(b, &client, Some(&public))
                        .await
                        .unwrap();
                    let first = ch.recv().await.unwrap();
                    if retry {
                        assert_eq!(first, 6u64.to_le_bytes());
                        tokio::time::sleep(Duration::from_secs(12)).await;
                        let hash: [u8; 32] = Sha256::digest(b"cipher").into();
                        ch.send(&hash).await.unwrap();
                        assert_eq!(ch.recv().await.unwrap(), hash);
                    } else {
                        assert_eq!(first, b"ready");
                        ch.send(b"cipher").await.unwrap();
                        assert!(vault.claim(client.public().user_id()).is_none());
                        assert!(
                            tokio::time::timeout(Duration::from_secs(20), ch.recv())
                                .await
                                .unwrap()
                                .is_err()
                        );
                    }
                }
            );
            assert!(vault.active.lock().unwrap().is_empty());
            assert_eq!(served.is_some(), retry);
            assert_eq!(path.exists(), retry);
            assert_eq!(partial.exists(), !retry);
        }
        assert_eq!(std::fs::read(path).unwrap(), b"cipher");
    }

    #[tokio::test]
    async fn resumed_receipt_requires_the_entire_ciphertext() {
        let root = tempfile::tempdir().unwrap();
        let vault = Vault {
            root: root.path().into(),
            bytes_per_device: 10,
            reserve_bytes: 64 << 20,
            active: Default::default(),
        };
        let office = DeviceIdentity::generate();
        let client = DeviceIdentity::generate();
        let id = Uuid::new_v4();
        let path = vault
            .directory(&client.public().user_id())
            .unwrap()
            .join(id.to_string());
        let partial = path.with_extension("upload");
        for valid in [false, true] {
            std::fs::write(&partial, b"cip").unwrap();
            let (a, b) = tokio::io::duplex(4096);
            let public = office.public();
            let hash: [u8; 32] = Sha256::digest(if valid { &b"cipher"[..] } else { b"her" }).into();
            let (served, receipt) = tokio::join!(
                async {
                    let mut ch = SecureChannel::accept(a, &office).await.unwrap();
                    vault.serve(&mut ch, Request::Retain(id, 6)).await
                },
                async {
                    let mut ch = SecureChannel::connect(b, &client, Some(&public))
                        .await
                        .unwrap();
                    assert_eq!(ch.recv().await.unwrap(), 3u64.to_le_bytes());
                    ch.send(b"her").await.unwrap();
                    ch.send(&hash).await.unwrap();
                    ch.recv().await.ok()
                }
            );
            assert_eq!(served.is_some(), valid);
            assert_eq!(receipt.as_deref(), valid.then_some(hash.as_slice()));
            assert!(!partial.exists());
            assert_eq!(path.exists(), valid);
        }
        assert_eq!(std::fs::read(path).unwrap(), b"cipher");
    }

    #[tokio::test]
    async fn interrupted_uploads_count_against_quota_until_resumed_or_expired() {
        let root = tempfile::tempdir().unwrap();
        let vault = Vault {
            root: root.path().into(),
            bytes_per_device: 10,
            reserve_bytes: 64 << 20,
            active: Default::default(),
        };
        let partial = root.path().join(format!("{}.upload", Uuid::new_v4()));
        let other = root.path().join(format!("{}.upload", Uuid::new_v4()));
        std::fs::write(&partial, b"prefix").unwrap();
        assert_eq!(vault.admit(root.path(), &partial, 10).await, Some(6));
        assert_eq!(vault.admit(root.path(), &other, 5).await, None);
        std::fs::File::options()
            .write(true)
            .open(&partial)
            .unwrap()
            .set_modified(std::time::UNIX_EPOCH + Duration::from_secs(1_000_000_000))
            .unwrap();
        assert_eq!(vault.admit(root.path(), &other, 10).await, Some(0));
        assert!(!partial.exists());
    }

    #[tokio::test]
    async fn quota_integrity_receipt_and_device_isolation() {
        let root = tempfile::tempdir().unwrap();
        let vault = Vault {
            root: root.path().into(),
            bytes_per_device: 10,
            reserve_bytes: 64 << 20,
            active: Default::default(),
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
