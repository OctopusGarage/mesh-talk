//! Network-local alternatives never supply a LAN endpoint. Each operation
//! captures a revocable binding, separate from the account policy guard.
use super::{
    Arc, Channel, ConversationId, Node, NodeError, OverlaySync, PublicIdentity, Purpose, TcpStream,
    TransportError, io, route_timing, timeout, transport,
};
use crate::node::session_pool::{AuthenticationAdmission, remote_dial_timed_out};
use std::{
    net::SocketAddr,
    sync::{Mutex, Weak},
    time::Duration,
};
use tokio::sync::{oneshot, watch};

#[cfg(any(test, feature = "embedded-tailscale"))]
pub(crate) mod tailscale;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MessageRoute {
    Direct,
    Embedded,
}

#[derive(Default)]
pub(in crate::node) struct Directory(Mutex<Weak<Bindings>>);

#[derive(Default)]
struct Bindings(Mutex<Vec<Binding>>);

type Dial = Arc<dyn Fn() -> io::Result<oneshot::Receiver<io::Result<TcpStream>>> + Send + Sync>;

struct Binding {
    revision: u64,
    device: PublicIdentity,
    account: String,
    dial: Dial,
    lifetime: watch::Sender<()>,
    #[cfg(any(test, feature = "embedded-tailscale"))]
    peer: String,
}

pub(in crate::node) struct Lease {
    binding: Dial,
    revoked: watch::Receiver<()>,
}

impl Directory {
    fn lookup<T>(&self, f: impl FnOnce(&[Binding]) -> T) -> T {
        let Some(bindings) = self.0.lock().expect("overlay").upgrade() else {
            return f(&[]);
        };
        f(&bindings.0.lock().expect("bindings"))
    }

    pub(in crate::node) fn revision(&self, device: &PublicIdentity) -> Option<u64> {
        self.lookup(|entries| {
            entries
                .iter()
                .find(|b| b.device == *device)
                .map(|b| b.revision)
        })
    }

    pub(in crate::node) fn device(&self, user: &str) -> Option<PublicIdentity> {
        self.lookup(|bindings| {
            bindings
                .iter()
                .find(|b| b.device.user_id() == user)
                .map(|b| b.device.clone())
        })
    }

    pub(in crate::node) fn devices(&self, account: &str) -> Vec<PublicIdentity> {
        self.lookup(|bindings| {
            bindings
                .iter()
                .filter(|b| b.account == account)
                .map(|b| b.device.clone())
                .collect()
        })
    }

    pub(in crate::node) fn lease(&self, device: &PublicIdentity) -> Option<Lease> {
        self.lookup(|bindings| {
            bindings
                .iter()
                .find(|b| b.device == *device)
                .map(|b| Lease {
                    binding: b.dial.clone(),
                    revoked: b.lifetime.subscribe(),
                })
        })
    }
}

impl Lease {
    pub(in crate::node) async fn run<T>(&self, operation: impl Future<Output = T>) -> Option<T> {
        let mut revoked = self.revoked.clone();
        tokio::select! {
            biased;
            _ = revoked.changed() => None,
            result = operation => Some(result),
        }
    }

    async fn open(
        &self,
        node: &Node,
        expected: &PublicIdentity,
    ) -> Result<Channel, TransportError> {
        if !node.known_account_allowed(expected) {
            return Err(TransportError::AdmissionDenied);
        }
        let stream = (self.binding)()?
            .await
            .map_err(|_| io::Error::from(io::ErrorKind::NotConnected))??;
        let mut channel = node
            .overlay_channel(stream, expected, Purpose::Sync)
            .await?;
        let generation = channel
            .host_generation()
            .ok_or(TransportError::AdmissionDenied)?;
        let control = node.privacy.clone();
        let revoked = self.revoked.clone();
        channel.set_io_admission(
            control.gate.clone(),
            Arc::new(move || {
                control.generation.load(std::sync::atomic::Ordering::SeqCst) == generation
                    && revoked.has_changed().is_ok()
            }),
        );
        Ok(channel)
    }
}

// Only a missing or unreachable path permits fallback. Authentication,
// policy failures and local admission pressure retain their original meaning.
fn permits_overlay_fallback(error: &TransportError) -> bool {
    remote_dial_timed_out(error)
        || matches!(error, TransportError::Noise(reason) if reason == super::super::NO_PEER_ROUTE)
        || matches!(error, TransportError::Io(err) if matches!(err.kind(),
            io::ErrorKind::ConnectionRefused | io::ErrorKind::TimedOut |
            io::ErrorKind::NetworkUnreachable | io::ErrorKind::HostUnreachable |
            io::ErrorKind::AddrNotAvailable | io::ErrorKind::NetworkDown))
}

impl Node {
    // Keep the failing route even when a historical LAN candidate preceded
    // this dial. The presence of an address does not identify the last leg.
    pub(in crate::node) async fn message_dial(
        &self,
        address: Option<SocketAddr>,
        expected: &PublicIdentity,
        admission: AuthenticationAdmission,
        fresh: bool,
        fallback: Option<&Lease>,
    ) -> Result<(Channel, bool, MessageRoute), (MessageRoute, TransportError)> {
        if let Some(address) = address {
            let direct = async {
                if fresh {
                    self.privacy_dial_with_admission(address, expected, admission)
                        .await
                        .map(|c| (c, false))
                } else {
                    self.privacy_sync_dial_with_admission(address, expected, admission)
                        .await
                }
            };
            let result = if fallback.is_some() {
                timeout(Duration::from_secs(3), direct)
                    .await
                    .unwrap_or_else(|_| Err(TransportError::Io(io::ErrorKind::TimedOut.into())))
            } else {
                direct.await
            };
            match result {
                Ok((channel, reused)) => return Ok((channel, reused, MessageRoute::Direct)),
                Err(err) if fallback.is_none() || !permits_overlay_fallback(&err) => {
                    return Err((MessageRoute::Direct, err));
                }
                Err(_) => {}
            }
        }
        let route = fallback.ok_or((MessageRoute::Direct, TransportError::AdmissionDenied))?;
        let channel = route
            .run(Box::pin(route.open(self, expected)))
            .await
            .unwrap_or(Err(TransportError::AdmissionDenied))
            .map_err(|error| (MessageRoute::Embedded, error))?;
        Ok((channel, false, MessageRoute::Embedded))
    }

    /// Reconcile an existing conversation. Direct connections get the first
    /// opportunity on every turn, including after a previous embedded success.
    pub async fn sync_auto(
        self: &Arc<Self>,
        expected: &PublicIdentity,
        conversation: ConversationId,
    ) -> Result<(MessageRoute, OverlaySync), NodeError> {
        let address = self
            .routing_peer(&expected.user_id())
            .filter(|p| p.public == *expected && !p.post_office)
            .map(|p| p.addr);
        let lease = self.privacy.overlay.lease(expected);
        let attempt = async {
            let (mut channel, _, route) = self
                .message_dial(
                    address,
                    expected,
                    AuthenticationAdmission::RecipientDelivery,
                    true,
                    lease.as_ref(),
                )
                .await
                .map_err(|(_, error)| transport(error))?;
            let work = Box::pin(self.overlay_round(&mut channel, conversation));
            let turn = if let Some(lease) = lease.filter(|_| route == MessageRoute::Embedded) {
                lease.run(work).await.ok_or_else(super::retired)??
            } else {
                work.await?
            };
            Ok((route, turn))
        };
        timeout(route_timing::MAX_CONTROL_DEADLINE, attempt)
            .await
            .map_err(|_| super::timed_out())?
    }
}

#[cfg(test)]
mod outage_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::identity::device::DeviceIdentity;
    use crate::node::session_pool::DialFailure;
    use tokio::sync::mpsc;

    #[tokio::test]
    async fn exhausted_embedded_dials_pause_without_retiring_or_multiplying_work() {
        use super::super::tests::open;
        use crate::node::{DeliveryObservationKind, DeliveryRecoveryReason, DeliveryStatus};
        use std::sync::atomic::{AtomicUsize, Ordering};
        let dir = tempfile::tempdir().unwrap();
        let (sender, _out) = open(&dir.path().join("sender"));
        let (peer, _inbox) = open(&dir.path().join("peer"));
        sender.set_post_office_enabled(false);
        sender
            .remember_authenticated_peer(
                &peer.identity.public(),
                Some(&peer.signed_announce("peer", 47480)),
                None,
            )
            .unwrap();
        let account = peer.account_id();
        sender.set_allowed(&account, true).await.unwrap();
        let count = Arc::new(AtomicUsize::new(0));
        let calls = count.clone();
        let owner = Arc::new(Bindings(Mutex::new(vec![Binding {
            revision: 1,
            device: peer.identity.public(),
            account: account.clone(),
            peer: "peer".into(),
            lifetime: watch::channel(()).0,
            dial: Arc::new(move || {
                calls.fetch_add(1, Ordering::Relaxed);
                let (tx, rx) = oneshot::channel();
                tx.send(Err(io::ErrorKind::TimedOut.into())).unwrap();
                Ok(rx)
            }),
        }])));
        *sender.privacy.overlay.0.lock().unwrap() = Arc::downgrade(&owner);
        let event = sender
            .enqueue_to_account(&account, b"pending", None)
            .await
            .unwrap();
        let worker = tokio::spawn(sender.clone().run_delivery_loop());
        let mut handoffs = 0;
        timeout(Duration::from_secs(12), async {
            loop {
                let fact = sender.account_delivery_observations(&account, &[event])[0].2;
                if let Some(fact) = fact
                    && fact.kind == DeliveryObservationKind::EmbeddedRetryPaused
                {
                    assert_eq!(fact.reason, Some(DeliveryRecoveryReason::AttemptTimedOut));
                    break;
                }
                // Let a real interface change release each delayed turn early.
                // Neither change can replenish the two quick attempts.
                if handoffs < 2
                    && count.load(Ordering::Relaxed) == 5 + 2 * handoffs
                    && fact
                        .is_some_and(|f| f.kind == DeliveryObservationKind::EmbeddedRetryScheduled)
                {
                    sender.network_changes.send_modify(|n| *n += 1);
                    handoffs += 1;
                }
                tokio::time::sleep(Duration::from_millis(30)).await;
            }
        })
        .await
        .expect("two quick and two delayed retries must exhaust this binding's budget");
        assert_eq!(handoffs, 2);
        assert_eq!(
            sender.delivery_status(event),
            Some(DeliveryStatus::Awaiting)
        );
        // One foreground payload, then one payload and one receipt per retry.
        assert_eq!(count.load(Ordering::Relaxed), 9);
        assert!(
            sender
                .delivery
                .lock()
                .unwrap()
                .next_ready_destination(None, crate::node::node::now_millis())
                .is_none()
        );
        worker.abort();
        let _ = worker.await;
    }

    #[tokio::test]
    async fn stalled_first_reply_recovers_without_a_new_send_or_lan_presence() {
        Box::pin(exercise_stalled_reply(false)).await;
    }

    #[tokio::test]
    async fn stalled_first_reply_recovers_with_only_a_cached_address_and_binding() {
        Box::pin(exercise_stalled_reply(true)).await;
    }

    pub(super) async fn allow_pair(a: &Node, b: &Node) {
        for (local, remote) in [(a, b), (b, a)] {
            local.set_post_office_enabled(false);
            local
                .remember_authenticated_peer(
                    &remote.identity.public(),
                    Some(&remote.signed_announce("peer", 47480)),
                    None,
                )
                .unwrap();
            local.set_allowed(&remote.account_id(), true).await.unwrap();
        }
    }

    async fn exercise_stalled_reply(cached_address: bool) {
        use super::super::tests::{exchange, open, pair};
        use crate::node::{DeliveryObservationKind, DeliveryRecoveryReason, DeliveryStatus};
        let dir = tempfile::tempdir().unwrap();
        let (a, mut inbox) = open(&dir.path().join("a"));
        let (b, mut replies) = open(&dir.path().join("b"));
        allow_pair(&a, &b).await;
        // Establish the first direction on a real, authenticated stream.
        exchange(&a, &b, &mut replies, pair().await, b"hello").await;
        if cached_address {
            // A signed desktop introduction survives expiry of the live roster.
            // The old address is retained even when no direct dial is eligible.
            b.privacy
                .state
                .write()
                .unwrap()
                .as_mut()
                .unwrap()
                .routes
                .record(&a.identity.public(), std::net::Ipv4Addr::LOCALHOST.into())
                .unwrap();
            assert!(b.routing_peer(&a.user_id()).is_some());
            assert!(b.roster.lock().unwrap().peers().is_empty());
        }
        // "hello" has a genuine signed receipt to publish. That independent
        // background owner must not be mistaken for a speculative receipt
        // query inside the interactive reply. Stall only the latter's payload.
        assert_eq!(
            b.delivery
                .lock()
                .unwrap()
                .retry_receipts_after(None, 1)
                .len(),
            1
        );
        let (interactive, mut first_dials) = mpsc::unbounded_channel();
        let (tx, mut dials) = mpsc::unbounded_channel();
        let binding = Binding {
            revision: 1,
            device: a.identity.public(),
            account: a.account_id(),
            peer: "left".into(),
            lifetime: watch::channel(()).0,
            dial: Arc::new(move || {
                let (give, take) = oneshot::channel();
                if crate::node::session_pool::is_live_chat() {
                    interactive.send(give).unwrap();
                } else {
                    tx.send(give).unwrap();
                }
                Ok(take)
            }),
        };
        let owner = Arc::new(Bindings(Mutex::new(vec![binding])));
        *b.privacy.overlay.0.lock().unwrap() = Arc::downgrade(&owner);
        let id = b
            .enqueue_to_account(&a.account_id(), b"first reply", None)
            .await
            .unwrap();
        let worker = tokio::spawn(b.clone().run_delivery_loop());
        let first = timeout(Duration::from_secs(4), first_dials.recv())
            .await
            .unwrap()
            .unwrap();
        let (client, stalled) = pair().await;
        first.send(Ok(client)).unwrap();
        let stream = timeout(Duration::from_secs(6), async {
            let mut channel = a
                .overlay_channel(stalled, &b.identity.public(), Purpose::Serve)
                .await
                .unwrap();
            let first_frame = channel.recv().await.unwrap();
            let dm = super::super::dm_conversation_id(&a.identity.public(), &b.identity.public());
            assert!(
                crate::node::session::is_followup(&first_frame, dm),
                "the authorized reply must leave before any history round trip"
            );
            channel
        })
        .await
        .expect("reply must initiate an authenticated exchange");
        // The previous message's receipt can complete even with the new
        // payload stalled. It cannot retire the reply in the reverse direction.
        timeout(Duration::from_secs(6), async {
            let receipt = dials.recv().await.unwrap();
            let (outgoing, incoming) = pair().await;
            receipt.send(Ok(outgoing)).unwrap();
            a.serve_overlay(incoming, &b.identity.public())
                .await
                .unwrap();
            while !b
                .delivery
                .lock()
                .unwrap()
                .retry_receipts_after(None, 1)
                .is_empty()
            {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the previous message's signed receipt must make progress");
        assert!(
            first_dials.try_recv().is_err(),
            "no speculative receipt dial before the first reply"
        );
        // The authenticated connection now stops making progress.
        tokio::time::pause();
        tokio::time::advance(Duration::from_secs(70)).await;
        tokio::time::resume();
        timeout(Duration::from_secs(3), async {
            while !b.account_delivery_observations(&a.account_id(), &[id])[0]
                .2
                .is_some_and(|v| {
                    v.kind == DeliveryObservationKind::EmbeddedRetryScheduled
                        && v.reason == Some(DeliveryRecoveryReason::AttemptTimedOut)
                })
            {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("timeout must be observable before retry");
        drop(stream);
        assert_eq!(b.delivery_status(id), Some(DeliveryStatus::Awaiting));
        let author = b.identity.public();
        let tasks = tokio::spawn(async move {
            let mut serving = tokio::task::JoinSet::new();
            while let Some(request) = dials.recv().await {
                if request.is_closed() {
                    continue;
                }
                let (client, server) = pair().await;
                if request.send(Ok(client)).is_ok() {
                    let (node, peer) = (a.clone(), author.clone());
                    serving.spawn(async move {
                        let _ = node.serve_overlay(server, &peer).await;
                    });
                }
            }
        });
        let dm = timeout(Duration::from_secs(7), inbox.recv())
            .await
            .expect("the same reply must recover without another send")
            .unwrap();
        assert_eq!(dm.text, b"first reply");
        assert_eq!(dm.from, b.user_id());
        timeout(Duration::from_secs(5), async {
            while b.delivery_status(id) != Some(DeliveryStatus::Delivered) {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("the original reply must gain a genuine receipt");
        assert!(
            first_dials.try_recv().is_err(),
            "a retry never takes foreground priority"
        );
        assert!(inbox.try_recv().is_err());
        assert!(b.roster.lock().unwrap().peers().is_empty());
        worker.abort();
        tasks.abort();
        let _ = tokio::join!(worker, tasks);
    }

    #[tokio::test]
    async fn embedded_missing_parent_repairs_history_on_the_same_stream() {
        use super::super::tests::{open, pair};
        use crate::node::DeliveryStatus;
        let dir = tempfile::tempdir().unwrap();
        let (a, _) = open(&dir.path().join("left"));
        let (b, mut inbox) = open(&dir.path().join("right"));
        allow_pair(&a, &b).await;
        let (tx, mut dials) = mpsc::unbounded_channel();
        let owner = Arc::new(Bindings(Mutex::new(vec![Binding {
            revision: 1,
            device: b.identity.public(),
            account: b.account_id(),
            peer: "right".into(),
            lifetime: watch::channel(()).0,
            dial: Arc::new(move || {
                let (give, take) = oneshot::channel();
                tx.send(give).unwrap();
                Ok(take)
            }),
        }])));
        *a.privacy.overlay.0.lock().unwrap() = Arc::downgrade(&owner);
        let account = b.account_id();
        a.enqueue_to_account(&account, b"parent", None)
            .await
            .unwrap();
        let child = a
            .enqueue_to_account(&account, b"child", None)
            .await
            .unwrap();
        // Flush only the child. Its signed body alone cannot advance the
        // receiver's causal log. Existing range repair must supply the parent.
        let serve = async {
            let request = dials.recv().await.unwrap();
            let (client, server) = pair().await;
            request.send(Ok(client)).unwrap();
            b.serve_overlay(server, &a.identity.public()).await.unwrap();
        };
        Box::pin(timeout(Duration::from_secs(10), async {
            tokio::join!(a.flush_delivery(child), serve);
            assert_eq!(inbox.recv().await.unwrap().text, b"parent");
            assert_eq!(inbox.recv().await.unwrap().text, b"child");
        }))
        .await
        .unwrap();
        assert_eq!(a.delivery_status(child), Some(DeliveryStatus::Delivered));
        assert!(dials.try_recv().is_err());
        assert!(inbox.try_recv().is_err());
    }

    #[test]
    fn fallback_requires_a_path_failure() {
        for error in [
            TransportError::AdmissionDenied,
            TransportError::IdentityMismatch,
            TransportError::Noise("bad authentication".into()),
            DialFailure::Peer.transport(),
            DialFailure::Tcp.transport(),
            DialFailure::Authentication.transport(),
        ] {
            assert!(!permits_overlay_fallback(&error));
        }
        for error in [
            TransportError::Io(io::ErrorKind::ConnectionRefused.into()),
            DialFailure::RemoteTimeout.transport(),
            TransportError::Noise(super::super::super::NO_PEER_ROUTE.into()),
        ] {
            assert!(permits_overlay_fallback(&error));
        }
    }

    #[tokio::test]
    async fn replacement_cannot_revive_an_in_flight_binding() {
        let directory = Directory::default();
        let owner = Arc::new(Bindings::default());
        *directory.0.lock().unwrap() = Arc::downgrade(&owner);
        let device = DeviceIdentity::generate().public();
        let binding = |revision| Binding {
            revision,
            device: device.clone(),
            account: "contact".into(),
            peer: "peer".into(),
            dial: Arc::new(|| panic!("only an explicit operation may dial")),
            lifetime: watch::channel(()).0,
        };
        owner.0.lock().unwrap().push(binding(1));
        let old = directory.lease(&device).unwrap();
        assert_eq!(directory.revision(&device), Some(1));
        assert_eq!(directory.devices("contact"), vec![device.clone()]);
        let pending = old.run(std::future::pending::<()>());
        tokio::pin!(pending);
        assert!(futures_util::poll!(&mut pending).is_pending());
        owner.0.lock().unwrap()[0] = binding(2);
        assert!(
            timeout(Duration::from_secs(1), pending)
                .await
                .unwrap()
                .is_none()
        );
        assert_eq!(directory.revision(&device), Some(2));
        assert_eq!(
            directory
                .lease(&device)
                .unwrap()
                .run(std::future::ready(1))
                .await,
            Some(1)
        );
        drop(owner);
        assert!(directory.device(&device.user_id()).is_none());
    }
}
