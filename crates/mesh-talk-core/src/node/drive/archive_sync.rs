//! Coalesce local changes and watch only outstanding destinations for route
//! changes. No periodic scans, no per-file tasks and no Drive reader on startup.
use super::*;
use crate::node::{OptionalFeature, feature_registry};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
    time::Duration,
};

#[derive(Clone)]
struct Notice {
    local: String,
    account: String,
    device: String,
    group: String,
    remote: String,
    digest: [u8; 32],
    withdraw: bool,
    via: Option<String>,
}

impl Node {
    fn archive_queue(&self) -> Result<Vec<Notice>, NodeError> {
        if !self.drive_root().exists() {
            return Ok(Vec::new());
        }
        self.drive_read(|c, owner| {
            let mut q = c.prepare(
                "SELECT f.id,f.account,f.device,w.space,f.id,w.digest,1,NULL
                FROM drive_follower_v1 f JOIN drive_withdrawn_v1 w USING(owner,id)
                WHERE f.owner=?1 AND f.confirmed=0
                UNION ALL SELECT a.id,coalesce(v.source,o.source),coalesce(v.device,o.device),
                    a.space,coalesce(v.remote,o.remote),a.digest,0,CASE WHEN v.id IS NOT NULL THEN o.device END
                FROM drive_origin_v1 o JOIN drive_archive_v1 a USING(owner,id)
                LEFT JOIN drive_chain_v2 v USING(owner,id) WHERE o.owner=?1 AND (o.registered=0 OR v.id IS NULL)",
            )?;
            let rows = q.query_map([owner], |r| {
                Ok(Notice {
                    local: r.get(0)?,
                    account: r.get(1)?,
                    device: r.get(2)?,
                    group: r.get(3)?,
                    remote: r.get(4)?,
                    digest: r.get(5)?,
                    withdraw: r.get(6)?,
                    via: r.get(7)?,
                })
            })?;
            Ok(rows.collect::<Result<_, _>>()?)
        })
    }

    fn record_archive_reply(&self, item: &Notice, reply: &[u8]) -> Result<(), NodeError> {
        if !item.withdraw && reply == b"withdrawn" {
            return self.apply_withdrawal(
                &item.account,
                &item.device,
                &item.group,
                &item.remote,
                &item.digest,
            );
        }
        self.storage.database().transaction(|c| {
            self.storage.check_participant_account_on(c)?;
            let key = params![self.account_id(), item.local, item.account, item.device];
            let owner = self.account_id();
            if item.withdraw {
                if reply != b"removed" {
                    return Err(LogError::StaleCursor);
                }
                c.execute(
                    "UPDATE drive_follower_v1 SET confirmed=1
                WHERE owner=? AND id=? AND account=? AND device=?",
                    key,
                )?;
                return Ok(());
            }
            // Ignore replies for deleted copies or a superseded referral.
            let current = c.query_row(
                "SELECT EXISTS(SELECT 1 FROM drive_origin_v1 o
            LEFT JOIN drive_chain_v2 v USING(owner,id) WHERE o.owner=?1 AND o.id=?2
            AND coalesce(v.source,o.source)=?3 AND coalesce(v.device,o.device)=?4
            AND coalesce(v.remote,o.remote)=?5 AND (v.id IS NULL OR v.verified=0))",
                params![owner, item.local, item.account, item.device, item.remote],
                |r| r.get::<_, bool>(0),
            )?;
            if !current {
                return Ok(());
            }
            let (root, verified) = match reply {
                b"personal" if item.via.is_none() => {
                    c.execute(
                        "DELETE FROM drive_origin_v1 WHERE owner=? AND id=? AND source=? AND device=?",
                        key,
                    )?;
                    return Ok(());
                }
                b"registered" => (
                    withdrawal::Publication {
                        source: item.account.clone(),
                        device: item.device.clone(),
                        remote: item.remote.clone(),
                    },
                    true,
                ),
                bytes if item.via.is_none() && bytes.len() <= 256 => {
                    let root: withdrawal::Publication =
                        serde_json::from_slice(bytes).map_err(|_| LogError::StaleCursor)?;
                    let valid = |id: &str| id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit());
                    if !valid(&root.device)
                        || !valid(&root.source)
                        || root.device == self.user_id()
                        || root.device == item.device
                        || Uuid::parse_str(&root.remote).is_err()
                    {
                        return Err(LogError::StaleCursor);
                    }
                    (root, false)
                }
                _ => return Err(LogError::StaleCursor),
            };
            c.execute(
                "INSERT OR REPLACE INTO drive_chain_v2 VALUES(?,?,?,?,?,?)",
                params![
                    owner,
                    item.local,
                    root.source,
                    root.device,
                    root.remote,
                    verified
                ],
            )?;
            c.execute(
                "UPDATE drive_origin_v1 SET registered=? WHERE owner=? AND id=?",
                params![verified, owner, item.local],
            )?;
            Ok(())
        })?;
        if !item.withdraw && reply != b"registered" && reply != b"personal" {
            self.archive_changed.notify_one();
        }
        if item.withdraw {
            self.publish_archive_receipt();
        } else {
            self.publish_archive_change();
        }
        Ok(())
    }

    async fn deliver_archive_notice(self: &Arc<Self>, item: Notice) -> Option<()> {
        let node = self.clone();
        let check = item.clone();
        let allowed = self
            .runtime_work
            .admit()?
            .spawn_blocking(move || {
                let peer = node.routing_peer(&check.device)?;
                if peer.post_office || peer.account_id.as_ref() != Some(&check.account) {
                    return None;
                }
                node.archive_member(&check.account, &peer.public, &check.group)
                    .ok()
            })
            .await
            .ok()?
            .into_inner()?;
        if !allowed {
            return None;
        }
        let (g, id, hash) = (
            item.group.clone(),
            item.remote.clone(),
            hex::encode(item.digest),
        );
        let req = if item.withdraw {
            Request::Withdraw(g, id, hash)
        } else if let Some(parent) = &item.via {
            Request::FollowVia(g, id, hash, parent.clone())
        } else {
            Request::Follow(g, id, hash)
        };
        let mut ch = self
            .drive_request(&item.account, &item.device, req)
            .await
            .ok()?;
        let reply = ch.recv().await.ok()?;
        if self.authenticated_peer_account(&ch).as_ref() != Some(&item.account) {
            return None;
        }
        let public = ch.peer_identity().clone();
        let node = self.clone();
        let lease = self.feature_lease(OptionalFeature::DriveSharing)?;
        self.runtime_work
            .admit()?
            .spawn_blocking(move || {
                if lease.has_changed().unwrap_or(true)
                    || !node
                        .archive_member(&item.account, &public, &item.group)
                        .ok()?
                {
                    return None;
                }
                node.record_archive_reply(&item, &reply).ok()
            })
            .await
            .ok()?
            .into_inner()
    }

    pub(in crate::node) async fn run_archive_sync(self: &Arc<Self>) {
        let mut roster = self.subscribe_roster_changes();
        use tokio::time::Instant;
        // A failed destination gets one slot and one rotating cursor even
        // when it holds many copies. All slots share a single wake-up.
        let mut retries = BTreeMap::<String, (u32, Instant, String)>::new();
        let mut previous = BTreeMap::new();
        let mut reload = true;
        let mut pending = Vec::new();
        loop {
            if self.runtime_work.is_closed() {
                return;
            }
            if reload {
                pending.clear();
                if self.feature_enabled(OptionalFeature::DriveSharing)
                    && self.feature_enabled(OptionalFeature::Drive)
                {
                    let node = self.clone();
                    let Some(permit) = self.runtime_work.admit() else {
                        return;
                    };
                    if let Ok(result) = permit.spawn_blocking(move || node.archive_queue()).await {
                        pending = result.into_inner().unwrap_or_default();
                    }
                }
                reload = false;
            }
            if !pending.is_empty() {
                let devices = pending
                    .iter()
                    .map(|n| n.device.as_str())
                    .collect::<BTreeSet<_>>();
                let routes = self
                    .roster
                    .lock()
                    .expect("roster")
                    .peers()
                    .into_iter()
                    .filter(|p| !p.post_office && devices.contains(p.public.user_id().as_str()))
                    .map(|p| (p.public.user_id(), (p.account_id, p.addr)))
                    .collect::<BTreeMap<_, _>>();
                let Some(sharing) = self.feature_lease(OptionalFeature::DriveSharing) else {
                    reload = true;
                    continue;
                };
                let Some(drive) = self.feature_lease(OptionalFeature::Drive) else {
                    reload = true;
                    continue;
                };
                let mut remaining = Vec::new();
                retries.retain(|device, _| {
                    routes.contains_key(device) && routes.get(device) == previous.get(device)
                });
                // Rotate across publications after a failure, independent of SQLite row order.
                if !retries.is_empty() {
                    pending.sort_by_cached_key(|item| {
                        let wrapped = retries
                            .get(&item.device)
                            .is_some_and(|(_, _, last)| item.local <= *last);
                        (wrapped, item.local.clone())
                    });
                }
                for item in pending.drain(..) {
                    if !routes.contains_key(&item.device)
                        || retries
                            .get(&item.device)
                            .is_some_and(|(_, at, _)| *at > Instant::now())
                    {
                        remaining.push(item);
                        continue;
                    }
                    let attempt = tokio::time::timeout(
                        Duration::from_secs(3),
                        self.deliver_archive_notice(item.clone()),
                    );
                    match feature_registry::during(
                        &drive,
                        feature_registry::during(&sharing, attempt),
                    )
                    .await
                    {
                        Some(Some(Ok(Some(())))) => {
                            retries.remove(&item.device);
                        }
                        None | Some(None) => {
                            reload = true;
                            break;
                        }
                        _ => {
                            let count = retries
                                .get(&item.device)
                                .map_or(1, |(n, _, _)| (n + 1).min(6));
                            let delay = Duration::from_secs((1u64 << count).min(60));
                            retries.insert(
                                item.device.clone(),
                                (count, Instant::now() + delay, item.local.clone()),
                            );
                            remaining.push(item);
                        }
                    }
                }
                previous = routes;
                pending = remaining;
                if pending.is_empty() {
                    previous.clear();
                }
                if reload {
                    continue;
                }
            }
            if pending.is_empty() {
                retries.clear();
                previous.clear();
            }
            let next = retries.values().map(|(_, at, _)| *at).min();
            tokio::select! {
                _=async {if let Some(at)=next {tokio::time::sleep_until(at).await}}, if next.is_some()=>{},
                _=self.archive_changed.notified()=>reload=true,
                state=roster.changed(), if !pending.is_empty()=>{if state.is_err(){return;}},
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forwarding_survives_restart_and_local_removal_never_queues_notices() {
        let root = tempfile::tempdir().unwrap();
        let node = super::super::tests::open(root.path());
        let owner = node.account_id();
        let file = Uuid::new_v4().to_string();
        let local = Uuid::new_v4().to_string();
        let upstream = Uuid::new_v4().to_string();
        std::fs::create_dir_all(node.drive_root()).unwrap();
        assert!(node.archive_queue().unwrap().is_empty());
        node.storage.database().transaction(|c| {
            for id in [&file,&local] {
                c.execute("INSERT INTO drive_archive_v1 VALUES(?,?,'space',?,0,zeroblob(32),zeroblob(32),1)",
                    params![owner,id,id])?;
                c.execute("INSERT INTO drive_follower_v1(owner,id,account,device) VALUES(?,?,'recipient','next')",
                    params![owner,id])?;
            }
            c.execute("INSERT INTO drive_origin_v1(owner,id,source,device,remote,registered)
                VALUES(?,?,'publisher','original',?,1)",params![owner,file,upstream])?;
            c.execute("INSERT INTO drive_chain_v2 VALUES(?,?,'publisher','original',?,1)",params![owner,file,upstream])?;
            Ok(())
        }).unwrap();
        node.archive_remove("space", &local, false).unwrap();
        assert!(node.archive_queue().unwrap().is_empty());
        for (source, device, space, id, digest) in [
            ("foreign", "original", "space", upstream.as_str(), [0; 32]),
            ("publisher", "other", "space", &upstream, [0; 32]),
            ("publisher", "original", "other", &upstream, [0; 32]),
            ("publisher", "original", "space", "other", [0; 32]),
            ("publisher", "original", "space", &upstream, [1; 32]),
        ] {
            node.apply_withdrawal(source, device, space, id, &digest)
                .unwrap();
            assert!(node.archive_object(&file, "space").is_ok());
            assert!(node.archive_queue().unwrap().is_empty());
        }
        for _ in 0..2 {
            node.apply_withdrawal("publisher", "original", "space", &upstream, &[0; 32])
                .unwrap();
        }
        drop(node);
        let node = super::super::tests::open(root.path());
        let mut queue = node.archive_queue().unwrap();
        assert_eq!(queue.len(), 1);
        let item = queue.remove(0);
        assert!(item.withdraw);
        assert_eq!(item.remote, file);
        assert_eq!(item.device, "next");
        assert!(node.record_archive_reply(&item, b"registered").is_err());
        assert_eq!(node.archive_queue().unwrap().len(), 1);
        node.record_archive_reply(&item, b"removed").unwrap();
        assert!(node.archive_queue().unwrap().is_empty());
    }
}
