//! Optional, pinned LAN volunteers. The ordinary contact identity never
//! acquires post-office privileges or access to another account's history.
mod host;
use super::{Node, delivery_store::DeliveryDestination};
use crate::{
    discovery::roster::RouteSource,
    eventlog::{ConversationId, Event, EventKind, sync::SyncStore},
    identity::device::PublicIdentity,
    postoffice::opaque::RelayMailbox,
    transport::SecureChannel,
};
use mesh_talk_protocol::mailbox::peer::{Frame, Grant, LEASE_SECONDS, Permit};
use serde::{Deserialize, Serialize};
use std::{
    net::SocketAddr,
    sync::{Arc, atomic::Ordering},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::net::TcpStream;
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct PeerMailboxPolicy {
    pub send: bool,
    pub receive: bool,
    pub helper: String,
    pub correspondents: Vec<String>,
    pub host: bool,
    pub clients: Vec<String>,
}
impl PeerMailboxPolicy {
    pub fn normalize(&mut self) {
        fn valid(s: &str) -> bool {
            s.len() == 32
                && s.bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        }
        if !valid(&self.helper) {
            self.helper.clear()
        }
        for list in [&mut self.correspondents, &mut self.clients] {
            list.retain(|s| valid(s));
            list.sort();
            list.dedup();
            list.truncate(16);
        }
    }
}
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
async fn local(addr: SocketAddr) -> bool {
    use crate::discovery::scope;
    addr.ip().is_loopback()
        || tokio::task::spawn_blocking(move || scope::permits(&scope::inventory(), addr))
            .await
            .unwrap_or(false)
}
pub(super) fn eligible(event: &Event, sender: &PublicIdentity, recipient: &PublicIdentity) -> bool {
    event.kind == EventKind::Message
        && event.author.ed25519_pub() == &sender.ed25519_pub
        && (event.conversation_id == super::conversation::dm_conversation_id(sender, recipient)
            || event.conversation_id
                == super::delivery_receipt::delivery_conversation_id(sender, recipient))
}
struct Route {
    helper: PublicIdentity,
    addr: SocketAddr,
    mailbox: RelayMailbox,
}
impl Node {
    pub fn set_peer_mailbox(&self, mut policy: PeerMailboxPolicy) {
        policy.normalize();
        if self.peer_mailbox.send_if_modified(|old| {
            if *old == policy {
                return false;
            }
            *old = policy;
            true
        }) {
            self.clear_peer_mailbox_details();
            self.delivery_notify.notify_one();
        }
    }
    fn helper_route(&self, p: &PeerMailboxPolicy) -> Option<(PublicIdentity, SocketAddr)> {
        if p.helper.is_empty() || self.delivery_suspended.load(Ordering::Acquire) {
            return None;
        }
        let record = self.roster.lock().expect("roster").get(&p.helper)?.clone();
        if record.post_office || !self.known_account_allowed(&record.public) {
            return None;
        }
        let addr = record
            .presence_routes(Instant::now())
            .find(|(route, _, _)| {
                route.source == RouteSource::Lan || route.addr.ip().is_loopback()
            })?
            .0
            .addr;
        Some((record.public, addr))
    }
    pub(super) fn peer_mailbox_helper_available(&self) -> bool {
        let p = self.peer_mailbox.borrow().clone();
        p.send && !p.correspondents.is_empty() && self.helper_route(&p).is_some()
    }
    fn route_for(&self, other: &PublicIdentity, sending: bool) -> Option<Route> {
        let p = self.peer_mailbox.borrow().clone();
        if !(if sending { p.send } else { p.receive })
            || !p.correspondents.contains(&other.user_id())
            || !self.known_account_allowed(other)
        {
            return None;
        }
        let (helper, addr) = self.helper_route(&p)?;
        if helper == *other {
            return None;
        }
        Some(Route {
            addr,
            mailbox: RelayMailbox::new(&self.identity, other, &helper).ok()?,
            helper,
        })
    }
    async fn mail_rpc(
        &self,
        route: &Route,
        request: Frame,
        allowed: impl Fn() -> bool,
    ) -> Option<Frame> {
        if !local(route.addr).await || !allowed() {
            return None;
        }
        let mut channel = self.privacy_dial(route.addr, &route.helper).await.ok()?;
        if channel.tcp_peer_addr().ok()? != route.addr || !allowed() {
            return None;
        }
        channel.send(&request.encode()?).await.ok()?;
        let response = channel.recv().await.ok()?;
        if !allowed() {
            return None;
        }
        Frame::decode(&response)
    }
    pub(super) async fn try_peer_deposit(&self, d: &DeliveryDestination) -> Option<()> {
        let policy = self.peer_mailbox.subscribe();
        let generation = self.privacy.generation.load(Ordering::SeqCst);
        if !policy.borrow().send {
            return None;
        }
        let me = self.identity.public();
        if !eligible(&d.event, &me, &d.device) || self.certified_sibling(&d.device) {
            return None;
        }
        let proof = self.historical_identity_proof(&d.device.user_id())?;
        if proof.post_office
            || proof.public() != d.device
            || !self.personal_peer_allowed(&d.device, Some(&proof))
        {
            return None;
        }
        let route = self.route_for(&d.device, true)?;
        let scope = route.mailbox.id();
        let recipient = d.device.user_id();
        let allowed = || {
            self.route_for(&d.device, true)
                .is_some_and(|r| r.helper == route.helper)
                && self.personal_peer_allowed(&d.device, Some(&proof))
                && self.delivery_destination_allowed(d)
                && self
                    .delivery
                    .lock()
                    .expect("delivery")
                    .contains_work_event(d.event.id)
        };
        let Frame::Granted(p) = self
            .mail_rpc(
                &route,
                Frame::Probe {
                    recipient: recipient.clone(),
                    scope,
                },
                allowed,
            )
            .await?
        else {
            return None;
        };
        let g = &p.grant;
        if g.scope != scope
            || g.recipient != d.device
            || g.sender != me
            || g.helper != route.helper
            || !p.valid(now())
        {
            return None;
        }
        self.assistance_activity
            .grant
            .store(now(), Ordering::Relaxed);
        let envelope = Box::new(route.mailbox.wrap(&d.event).ok()?);
        matches!(
            self.mail_rpc(
                &route,
                Frame::Deposit {
                    scope,
                    recipient,
                    envelope
                },
                || allowed() && p.valid(now())
            )
            .await?,
            Frame::Held
        )
        .then(|| {
            let confirmed_at = now();
            self.assistance_activity
                .held
                .store(confirmed_at, Ordering::Relaxed);
            self.observe_peer_deposit(
                d.event.id,
                super::PeerMailboxDetail {
                    helper: route.helper.user_id(),
                    confirmed_at,
                    grant_until: g.until,
                },
                generation,
                &policy,
            );
        })
    }
    pub(super) async fn fetch_peer_mail(&self, id: &str) -> Option<()> {
        let proof = self.historical_identity_proof(id)?;
        let sender = proof.public();
        if proof.post_office || self.certified_sibling(&sender) {
            return None;
        }
        let route = self.route_for(&sender, false)?;
        let scope = route.mailbox.id();
        let recipient = self.identity.public();
        let allowed = || {
            self.route_for(&sender, false)
                .is_some_and(|r| r.helper == route.helper)
                && self.personal_peer_allowed(&sender, Some(&proof))
        };
        let mut after = None;
        for _ in 0..16 {
            match self
                .mail_rpc(&route, Frame::Fetch { scope, after }, allowed)
                .await?
            {
                Frame::Renew => {
                    let grant = Grant {
                        sender: sender.clone(),
                        recipient,
                        helper: route.helper.clone(),
                        scope,
                        until: now() + LEASE_SECONDS,
                    };
                    return matches!(
                        self.mail_rpc(&route, Frame::Register(grant.sign(&self.identity)), allowed)
                            .await?,
                        Frame::Empty
                    )
                    .then_some(());
                }
                Frame::Empty => return Some(()),
                Frame::Envelope(outer) => {
                    after = Some(outer.id);
                    let Ok(event) = route.mailbox.open(&outer) else {
                        continue;
                    };
                    if !eligible(&event, &sender, &recipient) || !allowed() {
                        continue;
                    }
                    let conv = event.conversation_id;
                    let store = self.sync_store(&route.helper);
                    if store.lock().expect("projection").ingest(event).is_err() {
                        continue;
                    }
                    self.emit_new_messages(conv);
                    self.mail_rpc(
                        &route,
                        Frame::Acknowledge {
                            scope,
                            id: outer.id,
                        },
                        allowed,
                    )
                    .await?;
                    after = None;
                }
                _ => return None,
            }
        }
        Some(())
    }
    pub(super) async fn run_peer_mailbox(self: Arc<Self>) {
        let mut changes = self.peer_mailbox.subscribe();
        let mut previous = PeerMailboxPolicy::default();
        let mut cleanup = Instant::now();
        loop {
            let p = changes.borrow_and_update().clone();
            if (previous.host && (!p.host || previous.clients != p.clients))
                || (p.host && Instant::now() >= cleanup)
            {
                self.prune_peer_mail();
                cleanup = Instant::now() + Duration::from_secs(3600);
            }
            if previous.receive {
                for id in &previous.correspondents {
                    if p.receive && p.helper == previous.helper && p.correspondents.contains(id) {
                        continue;
                    }
                    if let Some((helper, addr)) = self.helper_route(&previous)
                        && let Some(proof) = self.historical_identity_proof(id)
                        && let Ok(mailbox) =
                            RelayMailbox::new(&self.identity, &proof.public(), &helper)
                    {
                        let scope = mailbox.id();
                        let route = Route {
                            helper,
                            addr,
                            mailbox,
                        };
                        let _ = tokio::time::timeout(
                            Duration::from_secs(2),
                            self.mail_rpc(&route, Frame::Revoke { scope }, || {
                                !self.delivery_suspended.load(Ordering::Acquire)
                            }),
                        )
                        .await;
                    }
                }
            }
            previous = p.clone();
            tokio::select! {
                result = changes.changed() => if result.is_err() { return },
                _ = self.mailbox_round(&p, cleanup) => {}
            }
        }
    }

    async fn mailbox_round(&self, p: &PeerMailboxPolicy, cleanup: Instant) {
        let maintenance = async {
            if p.host {
                tokio::time::sleep_until(cleanup.into()).await;
            } else {
                std::future::pending::<()>().await;
            }
        };
        let retrieve = async {
            if !p.receive || p.correspondents.is_empty() || p.helper.is_empty() {
                return std::future::pending::<()>().await;
            }
            // Subscribe before looking up the route. With the helper absent
            // there is no polling timer, even when other devices are online.
            let mut roster = self.roster.lock().expect("roster").subscribe_changes();
            while self.helper_route(p).is_none() {
                if roster.changed().await.is_err() {
                    return std::future::pending::<()>().await;
                }
            }
            for id in &p.correspondents {
                let _ =
                    tokio::time::timeout(Duration::from_secs(5), self.fetch_peer_mail(id)).await;
            }
            tokio::time::sleep(Duration::from_secs(60)).await;
        };
        tokio::select! {
            _ = retrieve => {},
            _ = maintenance => {},
        }
    }
}
