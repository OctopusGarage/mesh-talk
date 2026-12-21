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

struct Correspondent {
    peer: PublicIdentity,
    after: AtomicI64,
    pending: AtomicBool,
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
        for peer in config.peers {
            if peer.ed25519_pub == me.ed25519_pub
                || peer.ed25519_pub == config.office.ed25519_pub
                || peers.iter().any(|p| p.peer.ed25519_pub == peer.ed25519_pub)
            {
                return Err(io::ErrorKind::InvalidInput.into());
            }
            peers.push(Correspondent {
                peer,
                after: AtomicI64::new(0),
                pending: AtomicBool::new(true),
            });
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
        let after = source.after.load(Ordering::Acquire);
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
                for (event, previous, next) in batch {
                    node.authorize_public_mail(route, &peer, false, generation)?;
                    if previous != source.after.load(Ordering::Acquire) {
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
                    source.after.store(next, Ordering::Release);
                }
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
        let mut socket = subscriptions[0].subscribe(&subscriptions[1..]).await?;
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
                let mut retry = 5;
                loop {
                    let start = tokio::time::Instant::now();
                    let failure = self.listen_public_group(route, group).await;
                    if failure.is_err_and(|e| e.kind() == io::ErrorKind::PermissionDenied) {
                        return std::future::pending::<()>().await;
                    }
                    if start.elapsed().as_secs() > 60 {
                        retry = 5;
                    }
                    tokio::time::sleep(std::time::Duration::from_secs(retry)).await;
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
