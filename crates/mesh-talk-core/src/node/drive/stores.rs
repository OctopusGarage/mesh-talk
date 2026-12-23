//! Explicit, account-local endpoint pins. These never enter discovery or mailbox routing.
use super::*;
use crate::identity::device::PublicIdentity;
use std::net::SocketAddr;

fn parse(pin: &str) -> Option<(PublicIdentity, SocketAddr)> {
    let (keys, address) = pin.split_once('@')?;
    let address = address.parse::<SocketAddr>().ok()?;
    if keys.len() != 128
        || address.port() == 0
        || address.ip().is_unspecified()
        || address.ip().is_multicast()
    {
        return None;
    }
    let keys = hex::decode(keys).ok()?;
    Some((
        PublicIdentity {
            ed25519_pub: keys[..32].try_into().ok()?,
            x25519_pub: keys[32..].try_into().ok()?,
        },
        address,
    ))
}

pub(super) fn list(c: &Connection, owner: &str) -> Result<DrivePage, LogError> {
    let mut stmt =
        c.prepare("SELECT device,pin FROM drive_store_v1 WHERE owner=? ORDER BY device LIMIT 16")?;
    let stores = stmt
        .query_map([owner], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(DrivePage {
        stores,
        ..Default::default()
    })
}

pub(super) fn register(c: &Connection, owner: &str, pin: &str) -> Result<(), LogError> {
    let (identity, _) = parse(pin).ok_or_else(|| reject("Invalid storage node"))?;
    let device = identity.user_id();
    let page = list(c, owner)?;
    if let Some((_, prev)) = page.stores.iter().find(|(id, _)| *id == device) {
        if parse(prev).is_none_or(|(old, _)| old != identity) {
            return Err(reject("Storage key changed"));
        }
    } else if page.stores.len() >= 16 {
        return Err(reject("Storage node limit reached"));
    }
    c.execute(
        "INSERT OR REPLACE INTO drive_store_v1 VALUES(?,?,?)",
        params![owner, device, pin],
    )?;
    Ok(())
}

pub(super) fn remove(c: &Connection, owner: &str, device: &str) -> Result<(), LogError> {
    if c.execute(
        "DELETE FROM drive_store_v1 WHERE owner=?1 AND device=?2 AND NOT EXISTS
        (SELECT 1 FROM drive_replica_v1 WHERE owner=?1 AND office=?2) AND NOT EXISTS(SELECT 1 FROM drive_policy_v1 WHERE owner=?1 AND device=?2)",
        params![owner, device],
    )? != 1
    {
        return Err(reject("Disable automatic copies and release stored copies before removing this node"));
    }
    Ok(())
}

impl Node {
    pub(super) fn pinned_store(
        &self,
        device: &str,
    ) -> Result<Option<(PublicIdentity, SocketAddr)>, NodeError> {
        self.drive_read(|c, owner| {
            let pin: Option<String> = c
                .query_row(
                    "SELECT pin FROM drive_store_v1 WHERE owner=? AND device=?",
                    params![owner, device],
                    |r| r.get(0),
                )
                .optional()?;
            pin.map(|p| {
                parse(&p)
                    .filter(|(key, _)| key.user_id() == device)
                    .ok_or_else(|| reject("Invalid storage node"))
            })
            .transpose()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{list, open, run};
    use super::*;
    use crate::{
        identity::device::DeviceIdentity, postoffice::DriveService, transport::SecureChannel,
    };
    use std::sync::Arc;

    #[derive(Default)]
    struct Ranges {
        requests: std::sync::Mutex<Vec<(String, u64)>>,
        head_started: tokio::sync::Notify,
        tail_served: tokio::sync::Notify,
    }

    async fn host(
        node: &Node,
        root: &std::path::Path,
        ranges: Arc<Ranges>,
    ) -> (String, tokio::task::JoinHandle<()>) {
        let key = DeviceIdentity::generate();
        let public = key.public();
        let config = root.join("library.json");
        let vault = root.join(public.user_id());
        std::fs::create_dir(&vault).unwrap();
        std::fs::write(&config,serde_json::json!({"readers":[node.user_id()],"files":[],"vault":{"root":vault,"bytes_per_device":16777216,"reserve_bytes":67108864}}).to_string()).unwrap();
        let service = Arc::new(DriveService::load(&config).unwrap());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let pin = format!(
            "{}{}@{}",
            hex::encode(public.ed25519_pub),
            hex::encode(public.x25519_pub),
            listener.local_addr().unwrap()
        );
        run(node, DriveAction::AddStore { pin }).unwrap();
        (
            public.user_id(),
            tokio::spawn(async move {
                let mut busy_once = true;
                while let Ok((stream, _)) = listener.accept().await {
                    if let Ok(mut channel) = SecureChannel::accept(stream, &key).await
                        && let Ok(first) = channel.recv().await
                    {
                        if busy_once
                            && first.strip_prefix(PREFIX).is_some_and(|bytes| {
                                matches!(
                                    serde_json::from_slice::<Request>(bytes),
                                    Ok(Request::Retain(..))
                                )
                            })
                        {
                            busy_once = false;
                            channel.send(RETAIN_BUSY).await.unwrap();
                            continue;
                        }
                        if let Some(Request::Range(_, offset, _)) = first
                            .strip_prefix(PREFIX)
                            .and_then(|bytes| serde_json::from_slice(bytes).ok())
                        {
                            let first_pair = {
                                let mut requests = ranges.requests.lock().unwrap();
                                requests.push((key.public().user_id(), offset));
                                requests.len() <= 2
                            };
                            // The first head cannot complete until a second
                            // connection has served the tail. No timing race.
                            if first_pair && offset == 0 {
                                ranges.head_started.notify_one();
                                ranges.tail_served.notified().await;
                            } else if first_pair {
                                ranges.head_started.notified().await;
                            }
                            service.serve(&mut channel, &first).await;
                            if first_pair && offset > 0 {
                                ranges.tail_served.notify_one();
                            }
                            continue;
                        }
                        service.serve(&mut channel, &first).await;
                    }
                }
            }),
        )
    }

    #[tokio::test]
    async fn storage_only_loopback_requires_pin_and_preserves_receipts() {
        use DriveAction::*;
        let root = tempfile::tempdir().unwrap();
        let n = open(root.path());
        assert!(
            run(
                &n,
                AddStore {
                    pin: "bad@127.0.0.1:2".into()
                }
            )
            .is_err()
        );
        let ranges = Arc::new(Ranges::default());
        let (device, server) = host(&n, root.path(), ranges.clone()).await;
        assert!(n.routing_peer(&device).is_none());
        assert_eq!(run(&n, Stores).unwrap().stores.len(), 1);
        assert!(
            n.drive_browse("office", &device, 0)
                .await
                .unwrap()
                .entries
                .is_empty()
        );
        let path = root.path().join("data.bin");
        std::fs::write(&path, vec![7; 3_000_001]).unwrap();
        run(
            &n,
            Import {
                parent: String::new(),
                path,
            },
        )
        .unwrap();
        let id = list(&n, false)[0].id.clone();
        let copy = |action| n.drive_replica(&device, &id, 1, action, |commit| commit());
        copy(ReplicaAction::Retain).await.unwrap();
        assert!(
            run(
                &n,
                RemoveStore {
                    device: device.clone()
                }
            )
            .is_err()
        );
        let path = n.drive_root().join(&id);
        let bytes = std::fs::read(&path).unwrap();
        let remote = std::fs::read_dir(root.path().join(&device).join(n.user_id()))
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        let upload = remote.with_extension("upload");
        std::fs::write(&upload, b"broken").unwrap();
        assert!(copy(ReplicaAction::Retain).await.is_err());
        assert!(!upload.exists());
        assert_eq!(std::fs::read(&remote).unwrap(), bytes);
        std::fs::write(&upload, &bytes[..70001]).unwrap();
        copy(ReplicaAction::Retain).await.unwrap();
        assert!(!upload.exists());
        assert_eq!(std::fs::read(&remote).unwrap(), bytes);
        std::fs::remove_file(&path).unwrap();
        copy(ReplicaAction::Repair).await.unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        let protect = |enabled| {
            run(
                &n,
                Protect {
                    id: id.clone(),
                    revision: 1,
                    enabled,
                },
            )
        };
        assert!(protect(true).is_err());
        let (second, other) = host(&n, root.path(), ranges.clone()).await;
        protect(true).unwrap();
        for _ in 0..2 {
            n.drive_place(&id, 1, |commit| commit()).await.unwrap();
        }
        assert_eq!(list(&n, false)[0].replicas, 2);
        assert!(copy(ReplicaAction::Release).await.is_err());
        protect(false).unwrap();
        assert!(n.drive_place(&id, 1, |commit| commit()).await.is_err());
        let part = path.with_extension("partial");
        // Neither replica can repair this file alone. The first holder in
        // request order has a broken head but is the only usable tail.
        let second_remote = std::fs::read_dir(root.path().join(&second).join(n.user_id()))
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        let (first, last) = if device < second {
            (&remote, &second_remote)
        } else {
            (&second_remote, &remote)
        };
        // Reject after seven valid frames to exercise digest rollback.
        let bad_frame = 7 * ((256 << 10) + 28);
        let mut damaged = bytes.clone();
        damaged[bad_frame] ^= 1;
        std::fs::write(first, &damaged).unwrap();
        std::fs::write(last, &damaged).unwrap();
        std::fs::write(&path, b"untouched").unwrap();
        assert!(n.drive_resume(&id, 1, |commit| commit()).await.is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"untouched");
        assert_eq!(part.metadata().unwrap().len(), 0);
        let requests = std::mem::take(&mut *ranges.requests.lock().unwrap());
        assert_eq!(requests.len(), 3);
        assert_ne!(requests[0].0, requests[1].0);
        assert_ne!(requests[0].1, requests[1].1);
        assert_eq!(requests[2].1, 0);
        damaged[bad_frame] ^= 1;
        *damaged.last_mut().unwrap() ^= 1;
        std::fs::write(last, damaged).unwrap();
        n.drive_resume(&id, 1, |commit| commit()).await.unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        assert!(!part.exists());
        // Each holder supplied each offset exactly once, including
        // the corrupt prefetched tail and its replacement.
        {
            let requests = ranges.requests.lock().unwrap();
            assert_eq!(requests.len(), 4);
            assert_eq!(
                requests
                    .iter()
                    .collect::<std::collections::HashSet<_>>()
                    .len(),
                4
            );
        }
        std::fs::write(first, &bytes).unwrap();
        std::fs::write(last, &bytes).unwrap();
        std::fs::write(&part, &bytes[..262200]).unwrap();
        std::fs::write(&path, b"untouched").unwrap();
        let mut calls = 0;
        assert!(
            n.drive_resume(&id, 1, |commit| {
                calls += 1;
                if calls >= 6 {
                    return Err(NodeError::RequestConflict);
                }
                commit()
            })
            .await
            .is_err()
        );
        assert_eq!(std::fs::read(&path).unwrap(), b"untouched");
        assert!(part.metadata().unwrap().len() > 2 << 20);
        other.abort();
        let _ = other.await;
        n.drive_resume(&id, 1, |commit| commit()).await.unwrap();
        assert!(!part.exists());
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        copy(ReplicaAction::Release).await.unwrap();
        run(
            &n,
            RemoveStore {
                device: device.clone(),
            },
        )
        .unwrap();
        assert!(n.drive_browse("office", &device, 0).await.is_err());
        server.abort();
        let _ = server.await;
    }
}
