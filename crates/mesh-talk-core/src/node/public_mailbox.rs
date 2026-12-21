//! Device-scoped public custody for a signed-in participant. The desktop
//! never runs the office listener, imports a bridge grant or holds its keys.
use super::{Node, delivery_store::DeliveryDestination, peer_mailbox::eligible};
use crate::{
    identity::device::PublicIdentity,
    postoffice::mailbox_http::{MailboxHttp, fixed_hex},
};
use serde::Deserialize;
use std::{
    io,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicI64, Ordering},
    },
};
use tokio::sync::{Notify, Semaphore};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    account: String,
    device: String,
    url: String,
    office: PublicIdentity,
    peers: Vec<PublicIdentity>,
    send: bool,
    receive: bool,
}

const UNLOADED: i64 = -1;

struct Correspondent {
    checkpoint: [u8; 32],
    peer: PublicIdentity,
    after: AtomicI64,
    pending: AtomicBool,
}

impl Correspondent {
    fn new(settings: &Settings, me: &PublicIdentity, peer: PublicIdentity) -> Self {
        use sha2::{Digest, Sha256};
        // A different authority or endpoint may have a different cursor space.
        let mut digest = Sha256::new();
        digest.update(b"mesh-talk/desktop-mailbox/page-v1/");
        digest.update(settings.account.as_bytes());
        for identity in [me, &settings.office, &peer] {
            digest.update(identity.ed25519_pub);
            digest.update(identity.x25519_pub);
        }
        digest.update(settings.url.as_bytes());
        Self {
            checkpoint: digest.finalize().into(),
            peer,
            after: AtomicI64::new(UNLOADED),
            pending: AtomicBool::new(true),
        }
    }

    async fn resume(&self, node: &Arc<Node>) -> io::Result<i64> {
        let cached = self.after.load(Ordering::Acquire);
        if cached != UNLOADED {
            return Ok(cached);
        }
        let permit = node.runtime_work.admit().ok_or_else(denied)?;
        let node = node.clone();
        let key = self.checkpoint;
        let saved = permit
            .spawn_blocking(move || {
                node.opaque_receive_cache
                    .lock()
                    .expect("receive cache")
                    .get_checkpoint(&key)
            })
            .await
            .map_err(io::Error::other)?
            .into_inner()
            .map_err(io::Error::other)?;
        // Eviction or malformed progress can only cause a replay.
        let after = saved
            .and_then(|bytes| bytes.try_into().ok())
            .map(i64::from_be_bytes)
            .filter(|n| (1..=9_007_199_254_740_991).contains(n))
            .unwrap_or(0);
        self.after.store(after, Ordering::Release);
        Ok(after)
    }

    // Only the single page consumer writes this position. A failed database
    // write leaves both positions unchanged so the committed prefix replays.
    fn commit_page(&self, node: &Node, previous: i64, next: i64) -> io::Result<()> {
        if previous != self.after.load(Ordering::Acquire) || previous < 0 || next <= previous {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let saved = node
            .opaque_receive_cache
            .lock()
            .expect("receive cache")
            .put_checkpoint(&self.checkpoint, &next.to_be_bytes())
            .map_err(io::Error::other)?;
        if !saved {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        self.after.store(next, Ordering::Release);
        Ok(())
    }
}

pub(super) struct PublicMailbox {
    client: MailboxHttp,
    office: PublicIdentity,
    peers: Vec<Correspondent>,
    send: bool,
    receive: bool,
    writer: Semaphore,
    refresh: Notify,
    policy: Notify,
}

fn denied() -> io::Error {
    io::ErrorKind::PermissionDenied.into()
}

impl Node {
    /// The session owner supplies an explicit grant for this exact installation.
    /// An unrelated profile must remain usable without contacting the endpoint.
    pub fn configure_public_mailbox(
        &self,
        settings: &str,
        ca_der: Option<&[u8]>,
    ) -> io::Result<bool> {
        if settings.len() > 16384 {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let config: Settings =
            serde_json::from_str(settings).map_err(|_| io::ErrorKind::InvalidInput)?;
        let me = self.identity.public();
        if fixed_hex::<32>(&config.device)? != me.ed25519_pub
            || fixed_hex::<32>(&config.account)? != self.account.public().ed25519_pub
        {
            return Ok(false);
        }
        if !(1..=12).contains(&config.peers.len())
            || !(config.send || config.receive)
            || config.office.ed25519_pub == me.ed25519_pub
        {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let mut peers = Vec::<Correspondent>::new();
        for peer in &config.peers {
            if peer.ed25519_pub == me.ed25519_pub
                || peer.ed25519_pub == config.office.ed25519_pub
                || peers.iter().any(|p| p.peer.ed25519_pub == peer.ed25519_pub)
            {
                return Err(io::ErrorKind::InvalidInput.into());
            }
            peers.push(Correspondent::new(&config, &me, peer.clone()));
        }
        let client = MailboxHttp::new(&config.url, config.office.ed25519_pub, ca_der)?;
        self.public_mailbox
            .set(PublicMailbox {
                client,
                office: config.office,
                peers,
                send: config.send,
                receive: config.receive,
                writer: Semaphore::new(1),
                refresh: Notify::new(),
                policy: Notify::new(),
            })
            .map_err(|_| io::ErrorKind::AlreadyExists)?;
        Ok(true)
    }

    fn authorize_public_mail(
        &self,
        route: &PublicMailbox,
        peer: &PublicIdentity,
        sending: bool,
        generation: u64,
    ) -> io::Result<()> {
        if self.runtime_work.is_closed()
            || self.delivery_suspended.load(Ordering::Acquire)
            || self.physical_lan_only()
            || self.privacy.generation.load(Ordering::Acquire) != generation
            || !(if sending {
                route.send && self.relay_send_allowed(&route.office)
            } else {
                route.receive && self.relay_receive_allowed(&route.office)
            })
            || self
                .privacy
                .state
                .read()
                .expect("privacy")
                .as_ref()
                .is_some_and(|s| s.policy.invisible())
        {
            return Err(denied());
        }
        let proof = self
            .historical_identity_proof(&peer.user_id())
            .ok_or_else(denied)?;
        if proof.public() != *peer
            || proof.post_office
            || !self.personal_peer_allowed(peer, Some(&proof))
        {
            return Err(denied());
        }
        Ok(())
    }

    pub(super) async fn deposit_public_mail(&self, d: &DeliveryDestination) -> Option<i64> {
        let route = self.public_mailbox.get()?;
        if !route.send
            || !route.peers.iter().any(|p| p.peer == d.device)
            || !eligible(&d.event, &self.identity.public(), &d.device)
        {
            return None;
        }
        let _permit = route.writer.try_acquire().ok()?;
        let generation = self.privacy.generation.load(Ordering::Acquire);
        let allowed = || {
            self.authorize_public_mail(route, &d.device, true, generation)?;
            if !self.delivery_destination_allowed(d)
                || !self
                    .delivery
                    .lock()
                    .expect("delivery")
                    .contains_work_event(d.event.id)
            {
                return Err(denied());
            }
            Ok(())
        };
        allowed().ok()?;
        let cert = self.account.certify(&self.identity.public().ed25519_pub);
        let mailbox = route
            .client
            .device_mailbox(&self.identity, cert, &d.device)
            .ok()?;
        let expires = mailbox
            .authorized_by(&allowed)
            .deposit(&d.event)
            .await
            .ok()?;
        self.observe_exact_relay_custody(d, &route.office, generation);
        Some(expires)
    }

    pub(super) fn public_mailbox_send_enabled(&self) -> bool {
        self.public_mailbox.get().is_some_and(|r| {
            r.send && !self.physical_lan_only() && self.relay_send_allowed(&r.office)
        })
    }

    pub(super) fn request_public_mail(&self, device: Option<&str>) {
        if let Some(route) = self.public_mailbox.get().filter(|r| r.receive) {
            for source in &route.peers {
                if device.is_none_or(|id| id == source.peer.user_id())
                    && !source.pending.swap(true, Ordering::AcqRel)
                {
                    route.refresh.notify_one();
                }
            }
        }
    }

    async fn fetch_public_page(
        self: &Arc<Self>,
        route: &PublicMailbox,
        source: &Correspondent,
    ) -> io::Result<bool> {
        let generation = self.privacy.generation.load(Ordering::Acquire);
        let allowed = || self.authorize_public_mail(route, &source.peer, false, generation);
        allowed()?;
        let me = self.identity.public();
        let mailbox = route
            .client
            .device_mailbox(
                &self.identity,
                self.account.certify(&me.ed25519_pub),
                &source.peer,
            )?
            .authorized_by(&allowed);
        let mut batch = Vec::new();
        let after = source.resume(self).await?;
        allowed()?;
        let (_, more) = mailbox
            .read(after, |event, previous, next| {
                batch.push((event, previous, next));
                Ok(())
            })
            .await?;
        if batch.is_empty() {
            return Ok(false);
        }
        let node = self.clone();
        let peer = source.peer.clone();
        let permit = self.runtime_work.admit().ok_or_else(denied)?;
        permit
            .spawn_blocking(move || {
                let route = node.public_mailbox.get().ok_or_else(denied)?;
                let source = route
                    .peers
                    .iter()
                    .find(|p| p.peer == peer)
                    .ok_or_else(denied)?;
                let store = node.sync_store(&route.office);
                let mut committed = after;
                for (event, previous, next) in batch {
                    node.authorize_public_mail(route, &peer, false, generation)?;
                    if previous != committed {
                        return Err(io::ErrorKind::Interrupted.into());
                    }
                    if eligible(&event, &peer, &me) {
                        let conv = event.conversation_id;
                        let id = event.id;
                        store
                            .lock()
                            .expect("projection")
                            .ingest_with_mailbox_peer(event, Some(&peer))
                            .map_err(io::Error::other)?;
                        if !node
                            .log
                            .lock()
                            .expect("event log")
                            .has(&id)
                            .map_err(io::Error::other)?
                        {
                            return Err(io::ErrorKind::WouldBlock.into());
                        }
                        node.emit_new_messages(conv);
                    }
                    // Own echoes and other conversations never enter the DM projection.
                    committed = next;
                }
                node.authorize_public_mail(route, &peer, false, generation)?;
                source.commit_page(&node, after, committed)?;
                Ok(more)
            })
            .await
            .map_err(io::Error::other)?
            .into_inner()
    }

    pub(super) fn public_mail_policy_changed(&self) {
        if let Some(route) = self.public_mailbox.get() {
            route.policy.notify_one();
            self.request_public_mail(None);
        }
    }

    async fn listen_public_group(
        &self,
        route: &PublicMailbox,
        group: &[Correspondent],
    ) -> io::Result<()> {
        use futures_util::{SinkExt, StreamExt};
        use tokio::time::{Duration, Instant, sleep_until, timeout};
        use tokio_tungstenite::tungstenite::Message;
        let generation = self.privacy.generation.load(Ordering::Acquire);
        let selected: Vec<_> = group
            .iter()
            .filter(|s| {
                self.authorize_public_mail(route, &s.peer, false, generation)
                    .is_ok()
            })
            .collect();
        if selected.is_empty() {
            return Err(denied());
        }
        let allowed = || {
            selected
                .iter()
                .try_for_each(|s| self.authorize_public_mail(route, &s.peer, false, generation))
        };
        let cert = self.account.certify(&self.identity.public().ed25519_pub);
        let subscriptions = selected
            .iter()
            .map(|s| {
                route
                    .client
                    .device_mailbox(&self.identity, cert.clone(), &s.peer)
                    .map(|m| m.authorized_by(&allowed))
            })
            .collect::<io::Result<Vec<_>>>()?;
        let (mut socket, slots) = subscriptions[0]
            .subscribe_available(&subscriptions[1..])
            .await?;
        let selected: Vec<_> = slots.into_iter().map(|slot| selected[slot]).collect();
        allowed()?;
        // The server took its snapshot before heartbeat-v1. A read now
        // covers deposits between the previous cursor and socket admission.
        for source in &selected {
            self.request_public_mail(Some(&source.peer.user_id()));
        }
        let mut deadline = Instant::now() + Duration::from_secs(25);
        let mut awaiting = false;
        loop {
            tokio::select! {
                biased;
                _ = sleep_until(deadline) => {
                    allowed()?;
                    if awaiting {
                        return Err(io::ErrorKind::TimedOut.into());
                    }
                    timeout(Duration::from_secs(5), socket.send(Message::Text("ping".into())))
                        .await.map_err(|_| io::ErrorKind::TimedOut)?.map_err(io::Error::other)?;
                    awaiting = true;
                    deadline = Instant::now() + Duration::from_secs(10);
                }
                frame = socket.next() => {
                    allowed()?;
                    let Some(Ok(Message::Text(message))) = frame else {
                        return Err(io::ErrorKind::ConnectionReset.into());
                    };
                    let index = match message.as_str() {
                        "pong" if awaiting => {
                            awaiting = false;
                            deadline = Instant::now() + Duration::from_secs(25);
                            continue;
                        }
                        "changed" => 0,
                        "changed/1" => 1,
                        "changed/2" => 2,
                        "directory" => continue,
                        _ => return Err(io::ErrorKind::InvalidData.into()),
                    };
                    let source = selected.get(index).ok_or(io::ErrorKind::InvalidData)?;
                    self.request_public_mail(Some(&source.peer.user_id()));
                }
            }
        }
    }

    async fn watch_public_mail(&self, route: &PublicMailbox) {
        let mut network = self.network_changes.subscribe();
        loop {
            let sessions = route.peers.chunks(3).map(|group| async move {
                let mut retry = 5u64;
                loop {
                    let start = tokio::time::Instant::now();
                    let failure = self.listen_public_group(route, group).await;
                    if failure.is_err_and(|e| e.kind() == io::ErrorKind::PermissionDenied) {
                        return std::future::pending::<()>().await;
                    }
                    if start.elapsed().as_secs() > 60 {
                        retry = 5;
                    }
                    // Dephase reconnects after a shared office outage.
                    let delay = retry * 1000
                        - u64::from(rand_core::RngCore::next_u32(&mut rand_core::OsRng)) % 1000;
                    tokio::time::sleep(std::time::Duration::from_millis(delay)).await;
                    retry = (2 * retry).min(60);
                }
            });
            tokio::select! {
                _ = futures_util::future::join_all(sessions) => return,
                changed = network.changed() => if changed.is_err() { return; },
                _ = route.policy.notified() => {},
            }
        }
    }

    pub(super) async fn run_public_mailbox(self: Arc<Self>) {
        let Some(route) = self.public_mailbox.get().filter(|r| r.receive) else {
            return;
        };
        tokio::select! {
            _ = self.watch_public_mail(route) => {},
            _ = self.drain_public_mail(route) => {},
        }
    }
    async fn drain_public_mail(self: &Arc<Self>, route: &PublicMailbox) {
        let mut network = self.network_changes.subscribe();
        loop {
            if self.runtime_work.is_closed() {
                return;
            }
            for source in &route.peers {
                if source.pending.swap(false, Ordering::AcqRel)
                    && self.fetch_public_page(route, source).await.unwrap_or(false)
                {
                    source.pending.store(true, Ordering::Release);
                    route.refresh.notify_one();
                }
            }
            tokio::select! {
                _ = route.refresh.notified() => {},
                changed = network.changed() => {
                    if changed.is_err() {
                        return;
                    }
                    self.request_public_mail(None);
                },
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        discovery::Announce,
        identity::{account::Account, device::DeviceIdentity},
    };

    #[tokio::test]
    async fn desktop_mailbox_restarts_at_last_committed_page_and_isolates_sources() {
        let dir = tempfile::tempdir().unwrap();
        let device = DeviceIdentity::generate();
        let keys = device.secret_bytes();
        let account = Account::generate();
        let secret = account.secret_bytes();
        let peer = DeviceIdentity::generate();
        let proof = Announce::new_with_account(&peer, &Account::generate(), "Peer", 47475);
        let open = || {
            super::super::test_support::node_with_files(
                dir.path(),
                DeviceIdentity::from_secret_bytes(keys.0, keys.1),
                Account::from_secret_bytes(secret),
                &proof,
            )
            .0
        };
        let mut settings = Settings {
            account: hex::encode(account.public().ed25519_pub),
            device: hex::encode(device.public().ed25519_pub),
            url: "https://office.example".into(),
            office: DeviceIdentity::generate().public(),
            peers: vec![peer.public()],
            send: false,
            receive: true,
        };
        let source = |s: &Settings| Correspondent::new(s, &device.public(), peer.public());
        let node = open();
        let first = source(&settings);
        assert_eq!(first.resume(&node).await.unwrap(), 0);
        first.commit_page(&node, 0, 12).unwrap();
        assert!(first.commit_page(&node, 0, 16).is_err());
        assert!(first.commit_page(&node, 12, 11).is_err());
        node.storage
            .database()
            .transaction(|c| {
                c.execute_batch(
                    "CREATE TEMP TRIGGER fail_public_checkpoint BEFORE UPDATE ON opaque_checkpoints
                 BEGIN SELECT RAISE(ABORT,'checkpoint interrupted'); END;
                 CREATE TEMP TRIGGER fail_public_insert BEFORE INSERT ON opaque_checkpoints
                 BEGIN SELECT RAISE(ABORT,'checkpoint interrupted'); END;",
                )?;
                Ok(())
            })
            .unwrap();
        assert!(first.commit_page(&node, 12, 19).is_err());
        assert_eq!(first.resume(&node).await.unwrap(), 12);
        drop(node);
        let node = open();
        let resumed = source(&settings);
        assert_eq!(resumed.resume(&node).await.unwrap(), 12);
        resumed.commit_page(&node, 12, 19).unwrap();
        assert_eq!(source(&settings).resume(&node).await.unwrap(), 19);
        for bad in [
            vec![1],
            (-1i64).to_be_bytes().to_vec(),
            i64::MAX.to_be_bytes().to_vec(),
        ] {
            assert!(
                node.opaque_receive_cache
                    .lock()
                    .unwrap()
                    .put_checkpoint(&resumed.checkpoint, &bad)
                    .unwrap()
            );
            assert_eq!(source(&settings).resume(&node).await.unwrap(), 0);
        }
        resumed.commit_page(&node, 19, 20).unwrap();
        assert_eq!(source(&settings).resume(&node).await.unwrap(), 20);
        let other = DeviceIdentity::generate().public();
        for row in [
            Correspondent::new(&settings, &other, peer.public()),
            Correspondent::new(&settings, &device.public(), other.clone()),
        ] {
            assert_eq!(row.resume(&node).await.unwrap(), 0);
        }
        let original = settings.account.clone();
        settings.account = hex::encode(Account::generate().public().ed25519_pub);
        assert_eq!(source(&settings).resume(&node).await.unwrap(), 0);
        settings.account = original;
        settings.url.push_str(":8443");
        assert_eq!(source(&settings).resume(&node).await.unwrap(), 0);
        settings.url = "https://office.example".into();
        settings.office = other;
        assert_eq!(source(&settings).resume(&node).await.unwrap(), 0);
    }
}
