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
        Arc, Mutex,
        atomic::{AtomicBool, AtomicI64, Ordering},
    },
    time::{Duration, Instant},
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
    #[serde(default)]
    peer_accounts: Vec<String>,
    #[serde(default)]
    prefer_direct: bool,
    #[serde(default)]
    enabled: Option<bool>,
    send: bool,
    receive: bool,
}

const WATCH_SLOTS: usize = 4;
const UNLOADED: i64 = -1;

#[derive(Default)]
struct Health {
    sample: Option<super::route_timing::Sample>,
    observed: Option<Instant>,
    failed: Option<Instant>,
}

impl Health {
    fn success(&mut self, start: Instant, sent: bool) {
        super::route_timing::Sample::observe(&mut self.sample, start.elapsed());
        self.observed = Some(Instant::now());
        if sent {
            self.failed = None;
        }
    }

    // Keep failed writes behind untried offices even if the read grant works.
    fn rank(&self, now: Instant) -> (bool, Duration) {
        let recent = |at| now.saturating_duration_since(at) < Duration::from_secs(120);
        let cost = self
            .sample
            .as_ref()
            .filter(|_| self.observed.is_some_and(recent))
            .map_or(Duration::MAX, super::route_timing::Sample::margin);
        (self.failed.is_some_and(recent), cost)
    }
}

struct Correspondent {
    health: Mutex<Health>,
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
            health: Mutex::default(),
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

pub(super) struct PublicMailboxes {
    routes: Vec<Arc<PublicMailbox>>,
    writer: Semaphore,
    readers: Semaphore,
    watches: Semaphore,
    groups: usize,
}

struct PublicMailbox {
    origin: String,
    client: MailboxHttp,
    office: PublicIdentity,
    peers: Vec<Correspondent>,
    prefer_direct: bool,
    send: bool,
    receive: bool,
    refresh: Notify,
    policy: Notify,
}

fn denied() -> io::Error {
    io::ErrorKind::PermissionDenied.into()
}

impl PublicMailbox {
    fn wake(&self, source: &Correspondent) {
        if !source.pending.swap(true, Ordering::AcqRel) {
            self.refresh.notify_one();
        }
    }
}

/// Operator-owned public pins only. An environment override takes precedence.
/// Ignore unreadable or malformed optional files without blocking login.
pub(super) fn local_settings(base: &std::path::Path) -> Option<String> {
    use std::io::Read;
    let path = base.join("desktop-offices.json");
    if !path.symlink_metadata().ok()?.is_file() {
        return None;
    }
    let mut data = String::new();
    std::fs::File::open(path)
        .ok()?
        .take(65537)
        .read_to_string(&mut data)
        .ok()?;
    (data.len() <= 65536).then_some(data)
}

impl Node {
    /// Publish the installation's routes together, before starting producers.
    pub fn configure_public_mailboxes(
        &self,
        settings: &str,
        ca_der: Option<&[u8]>,
    ) -> io::Result<bool> {
        let invalid = || io::Error::from(io::ErrorKind::InvalidInput);
        if settings.len() > 65536 {
            return Err(invalid());
        }
        let configs: Vec<Settings> = serde_json::from_str(settings).map_err(|_| invalid())?;
        if configs.is_empty() {
            return Err(invalid());
        }
        let me = self.identity.public();
        let mut routes = Vec::new();
        let mut sockets = 0;
        let mut keys = std::collections::HashSet::new();
        let mut origins = std::collections::HashSet::new();
        for mut config in configs {
            if config.enabled == Some(false)
                || fixed_hex::<32>(&config.device)? != me.ed25519_pub
                || fixed_hex::<32>(&config.account)? != self.account.public().ed25519_pub
            {
                continue;
            }
            if !config.peer_accounts.is_empty() {
                if config.peer_accounts.len() > 12
                    || config
                        .peer_accounts
                        .iter()
                        .any(|id| fixed_hex::<16>(id).is_err())
                {
                    return Err(invalid());
                }
                // Explicitly named accounts may include linked phone devices.
                // Only signed bindings from the profile are eligible. Prefer
                // explicit pins and keep startup selection deterministic.
                let mut known = self.historical_dm_peers();
                known.sort_unstable_by_key(|p| p.ed25519_pub);
                for proof in known {
                    if config.peers.len() >= 12 {
                        break;
                    }
                    if proof
                        .account_id()
                        .as_ref()
                        .is_some_and(|id| config.peer_accounts.contains(id))
                        && !config
                            .peers
                            .iter()
                            .any(|p| p.ed25519_pub == proof.ed25519_pub)
                    {
                        config.peers.push(proof.public());
                    }
                }
            }
            let origin =
                crate::browser_gateway::https_origin(&config.url).map_err(|_| invalid())?;
            if config.receive {
                sockets += config.peers.len().div_ceil(3);
            }
            if !(1..=12).contains(&config.peers.len())
                || !(config.send || config.receive)
                || config.office.ed25519_pub == me.ed25519_pub
                || !keys.insert(config.office.ed25519_pub)
                || !origins.insert(origin.origin().ascii_serialization())
            {
                return Err(invalid());
            }
            let mut peers = Vec::<Correspondent>::new();
            for peer in &config.peers {
                if peer.ed25519_pub == me.ed25519_pub
                    || peer.ed25519_pub == config.office.ed25519_pub
                    || peers.iter().any(|p| p.peer.ed25519_pub == peer.ed25519_pub)
                {
                    return Err(invalid());
                }
                peers.push(Correspondent::new(&config, &me, peer.clone()));
            }
            let client = MailboxHttp::new(&config.url, config.office.ed25519_pub, ca_der)?;
            routes.push(Arc::new(PublicMailbox {
                origin: origin.origin().ascii_serialization(),
                client,
                office: config.office,
                peers,
                send: config.send,
                prefer_direct: config.prefer_direct,
                receive: config.receive,
                refresh: Notify::new(),
                policy: Notify::new(),
            }));
        }
        if routes.is_empty() {
            return Ok(false);
        }
        self.public_mailbox
            .set(PublicMailboxes {
                routes,
                writer: Semaphore::new(1),
                readers: Semaphore::new(WATCH_SLOTS),
                watches: Semaphore::new(WATCH_SLOTS),
                groups: sockets,
            })
            .map_err(|_| io::ErrorKind::AlreadyExists)?;
        Ok(true)
    }

    // No grants, contact list, directions or credentials cross this boundary.
    pub(super) fn public_office_origins(&self) -> impl Iterator<Item = (&str, String)> {
        self.public_mailbox
            .get()
            .into_iter()
            .flat_map(|set| set.routes.iter())
            .map(|route| (route.origin.as_str(), hex::encode(route.office.ed25519_pub)))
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
        let offices = self.public_mailbox.get()?;
        if !eligible(&d.event, &self.identity.public(), &d.device) {
            return None;
        }
        let _permit = offices.writer.try_acquire().ok()?;
        let generation = self.privacy.generation.load(Ordering::Acquire);
        let now = Instant::now();
        let mut candidates = Vec::new();
        for route in &offices.routes {
            if route.send
                && let Some(source) = route.peers.iter().find(|p| p.peer == d.device)
                && self
                    .authorize_public_mail(route, &d.device, true, generation)
                    .is_ok()
            {
                let rank = source.health.lock().expect("mailbox health").rank(now);
                candidates.push((rank, route, source));
            }
        }
        candidates.sort_by_key(|entry| entry.0);
        // A long settings file must not reduce each attempted exchange to
        // milliseconds. Reserve time for the next two choices, not every row.
        let mut remaining = candidates.len() as u32;
        for (_, route, source) in candidates {
            let start = Instant::now();
            let budget = super::route_timing::MAX_CONTROL_DEADLINE.saturating_sub(now.elapsed())
                / remaining.min(3);
            if budget.is_zero() {
                break;
            }
            remaining -= 1;
            let result =
                tokio::time::timeout(budget, self.deposit_at_office(route, d, generation)).await;
            if let Ok(Some(expires)) = result {
                source
                    .health
                    .lock()
                    .expect("mailbox health")
                    .success(start, true);
                return Some(expires);
            }
            if self.privacy.generation.load(Ordering::Acquire) != generation
                || self.runtime_work.is_closed()
            {
                break;
            }
            source.health.lock().expect("mailbox health").failed = Some(Instant::now());
        }
        None
    }

    async fn deposit_at_office(
        &self,
        route: &PublicMailbox,
        d: &DeliveryDestination,
        generation: u64,
    ) -> Option<i64> {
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
        let peer = self.historical_identity_proof(&d.device.user_id())?;
        let account = peer.account_id();
        if peer.public() != d.device
            || d.account
                .as_ref()
                .is_some_and(|id| Some(id) != account.as_ref())
        {
            return None;
        }
        let expires = mailbox
            .addressed_to(account.as_deref())
            .authorized_by(&allowed)
            .deposit(&d.event)
            .await
            .ok()?;
        self.observe_exact_relay_custody(d, &route.office, generation);
        Some(expires)
    }

    pub(super) fn prefers_public_mail(&self, destination: &DeliveryDestination) -> bool {
        self.public_mailbox.get().is_some_and(|set| {
            eligible(
                &destination.event,
                &self.identity.public(),
                &destination.device,
            ) && set.routes.iter().any(|route| {
                route.prefer_direct
                    && route.send
                    && route.peers.iter().any(|p| p.peer == destination.device)
            })
        })
    }

    pub(super) fn public_mailbox_send_enabled(&self) -> bool {
        self.public_mailbox.get().is_some_and(|offices| {
            !self.physical_lan_only()
                && offices
                    .routes
                    .iter()
                    .any(|r| r.send && self.relay_send_allowed(&r.office))
        })
    }

    pub(super) fn request_public_mail(&self, device: Option<&str>) {
        if let Some(offices) = self.public_mailbox.get() {
            for route in offices.routes.iter().filter(|r| r.receive) {
                for source in &route.peers {
                    if device.is_none_or(|id| id == source.peer.user_id()) {
                        route.wake(source);
                    }
                }
            }
        }
    }

    async fn fetch_public_page(
        self: &Arc<Self>,
        route: &Arc<PublicMailbox>,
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
        let start = Instant::now();
        let (_, more) = mailbox
            .read(after, |event, previous, next| {
                batch.push((event, previous, next));
                Ok(())
            })
            .await?;
        source
            .health
            .lock()
            .expect("mailbox health")
            .success(start, false);
        if batch.is_empty() {
            return Ok(false);
        }
        let node = self.clone();
        let route = route.clone();
        let peer = source.peer.clone();
        let permit = self.runtime_work.admit().ok_or_else(denied)?;
        permit
            .spawn_blocking(move || {
                let source = route
                    .peers
                    .iter()
                    .find(|p| p.peer == peer)
                    .ok_or_else(denied)?;
                let store = node.sync_store(&route.office);
                let mut committed = after;
                for (event, previous, next) in batch {
                    node.authorize_public_mail(&route, &peer, false, generation)?;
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
                node.authorize_public_mail(&route, &peer, false, generation)?;
                source.commit_page(&node, after, committed)?;
                Ok(more)
            })
            .await
            .map_err(io::Error::other)?
            .into_inner()
    }

    pub(super) fn public_mail_policy_changed(&self) {
        if let Some(offices) = self.public_mailbox.get() {
            for route in &offices.routes {
                route.policy.notify_one();
            }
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
            route.wake(source);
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
                    route.wake(source);
                }
            }
        }
    }

    async fn watch_public_mail(&self, route: &PublicMailbox, offices: &PublicMailboxes) {
        let mut network = self.network_changes.subscribe();
        loop {
            let sessions = route.peers.chunks(3).map(|group| async move {
                let mut retry = 5u64;
                loop {
                    // FIFO admission keeps a large set of healthy permanent
                    // watches from starving a later office. Drop the socket
                    // before releasing the permit, including on policy change.
                    let Ok(slot) = offices.watches.acquire().await else {
                        return;
                    };
                    let start = tokio::time::Instant::now();
                    let failure = if offices.groups > WATCH_SLOTS {
                        let slice = 60 + u64::from(route.office.ed25519_pub[0] % 15);
                        match tokio::time::timeout(
                            Duration::from_secs(slice),
                            self.listen_public_group(route, group),
                        )
                        .await
                        {
                            Ok(result) => result,
                            Err(_) => {
                                retry = 5;
                                continue;
                            }
                        }
                    } else {
                        self.listen_public_group(route, group).await
                    };
                    drop(slot);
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
        let Some(offices) = self.public_mailbox.get() else {
            return;
        };
        let node = &self;
        futures_util::future::join_all(offices.routes.iter().filter(|r| r.receive).map(
            |route| async move {
                tokio::select! {
                    _ = node.watch_public_mail(route, offices) => {},
                    _ = node.drain_public_mail(route, offices) => {},
                }
            },
        ))
        .await;
    }
    async fn drain_public_mail(
        self: &Arc<Self>,
        route: &Arc<PublicMailbox>,
        offices: &PublicMailboxes,
    ) {
        let mut network = self.network_changes.subscribe();
        loop {
            if self.runtime_work.is_closed() {
                return;
            }
            for source in &route.peers {
                if !source.pending.swap(false, Ordering::AcqRel) {
                    continue;
                }
                let Ok(_reader) = offices.readers.acquire().await else {
                    return;
                };
                if self.runtime_work.is_closed() {
                    return;
                }
                if self.fetch_public_page(route, source).await.unwrap_or(false) {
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
                    for source in &route.peers {route.wake(source);}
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

    #[test]
    fn public_office_ranking_expires_and_read_success_does_not_clear_write_failure() {
        let now = Instant::now();
        let mut slow = Health::default();
        let mut fast = Health::default();
        slow.success(now - Duration::from_secs(2), true);
        fast.success(now, false);
        assert!(fast.rank(now) < slow.rank(now));
        fast.failed = Some(now);
        fast.success(now, false);
        assert!(fast.rank(now) > Health::default().rank(now));
        fast.success(now, true);
        assert!(fast.rank(now) < slow.rank(now));
        assert_eq!(
            fast.rank(Instant::now() + Duration::from_secs(121)),
            Health::default().rank(now)
        );
    }

    fn desktop_offices(
        dir: &std::path::Path,
        count: usize,
    ) -> (Arc<Node>, DeviceIdentity, Vec<serde_json::Value>) {
        use serde_json::json;
        let device = DeviceIdentity::generate();
        let account = Account::generate();
        let peer = DeviceIdentity::generate();
        let proof = Announce::new_with_account(&peer, &Account::generate(), "Peer", 47475);
        let office = |id| {
            json!({
                "account": hex::encode(account.public().ed25519_pub),
                "device": hex::encode(device.public().ed25519_pub),
                "url": format!("https://office{id}.example"),
                "office": DeviceIdentity::generate().public(),
                "peers": [peer.public()], "send": false, "receive": true
            })
        };
        let routes = (0..count).map(office).collect();
        let node = super::super::test_support::node_with_files(dir, device, account, &proof).0;
        (node, peer, routes)
    }

    #[tokio::test]
    async fn desktop_subscription_budget_and_mail_wakes_are_scoped_to_each_office() {
        use serde_json::json;
        let dir = tempfile::tempdir().unwrap();
        let (node, peer, mut routes) = desktop_offices(dir.path(), 25);
        routes[4]["enabled"] = json!(false);
        let configure = |routes: &[serde_json::Value]| {
            node.configure_public_mailboxes(&json!(routes).to_string(), None)
        };
        let mut duplicate = routes.clone();
        duplicate.push(routes[0].clone());
        assert!(configure(&duplicate).is_err());
        for _ in 0..3 {
            routes[0]["peers"]
                .as_array_mut()
                .unwrap()
                .push(json!(DeviceIdentity::generate().public()));
        }
        assert!(configure(&routes).unwrap());
        let pool = node.public_mailbox.get().unwrap();
        assert_eq!(pool.groups, 25);
        assert_eq!(pool.watches.available_permits(), 4);
        assert_eq!(pool.readers.available_permits(), 4);
        assert!(
            !pool
                .routes
                .iter()
                .any(|route| route.origin == "https://office4.example")
        );
        let offices = &node.public_mailbox.get().unwrap().routes;
        assert_eq!(offices.len(), 24);
        for route in offices {
            route.peers[0].pending.store(false, Ordering::Release);
        }
        offices[1].wake(&offices[1].peers[0]);
        for (i, route) in offices.iter().enumerate() {
            assert_eq!(route.peers[0].pending.load(Ordering::Acquire), i == 1);
        }
        node.request_public_mail(Some(&peer.user_id()));
        assert!(
            offices
                .iter()
                .all(|route| route.peers[0].pending.load(Ordering::Acquire))
        );
    }

    #[tokio::test]
    async fn queued_office_reads_preserve_wakes_and_release_slots_on_policy_denial_and_stop() {
        use futures_util::poll;
        use serde_json::json;
        for count in [1, WATCH_SLOTS + 1] {
            let dir = tempfile::tempdir().unwrap();
            let (node, _, routes) = desktop_offices(dir.path(), count);
            assert!(
                node.configure_public_mailboxes(&json!(routes).to_string(), None)
                    .unwrap()
            );
            // Suspend before admission so both the single and rotating watch paths
            // must park without starting a network request or loading a cursor.
            node.delivery_suspended.store(true, Ordering::Release);
            let pool = node.public_mailbox.get().unwrap();
            let pending = |expected| {
                pool.routes
                    .iter()
                    .all(|r| r.peers[0].pending.load(Ordering::Acquire) == expected)
            };
            let watches = pool.watches.try_acquire_many(WATCH_SLOTS as u32).unwrap();
            let readers = pool.readers.try_acquire_many(WATCH_SLOTS as u32).unwrap();
            let mut work = std::pin::pin!(node.clone().run_public_mailbox());
            assert!(poll!(&mut work).is_pending());
            assert!(pending(false));
            // Repeated wakes during admission coalesce, but the first one must
            // survive until the queued read and its follow-up have both run.
            node.public_mail_policy_changed();
            node.request_public_mail(None);
            assert!(poll!(&mut work).is_pending());
            assert!(pending(true));
            drop(watches);
            drop(readers);
            // A released permit can go straight to a queued reader whose
            // future was already polled this turn. Drive the finite backlog
            // without advancing a retry timer or assuming a scheduling order.
            for _ in 0..=count {
                assert!(poll!(&mut work).is_pending());
                if pending(false) && pool.readers.available_permits() == WATCH_SLOTS {
                    break;
                }
            }
            assert!(pending(false));
            assert_eq!(pool.watches.available_permits(), WATCH_SLOTS);
            assert_eq!(pool.readers.available_permits(), WATCH_SLOTS);

            let readers = pool.readers.try_acquire_many(WATCH_SLOTS as u32).unwrap();
            node.request_public_mail(None);
            assert!(poll!(&mut work).is_pending());
            assert!(pending(false));
            node.runtime_work.close();
            drop(readers);
            assert!(poll!(&mut work).is_ready());
            assert_eq!(pool.readers.available_permits(), WATCH_SLOTS);
            assert!(
                pool.routes
                    .iter()
                    .all(|r| r.peers[0].after.load(Ordering::Acquire) == UNLOADED)
            );
        }
    }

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
            peer_accounts: vec![],
            prefer_direct: false,
            enabled: None,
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
