//! Sequential federation rounds on one authenticated socket. The scheduler owns idle clients.
use super::*;

pub(super) const REQUEST_V6: &[u8] = b"MTFI6Q";
const KEEP: &[u8] = b"MTFI6K";
const ONCE: &[u8] = b"MTFI6R";
const IDLE: Duration = Duration::from_secs(60);
const MAX_AGE: Duration = Duration::from_secs(300);
const MAX_ROUNDS: usize = 64;
const MAX_IDLE_SERVERS: usize = 8;
const NEGATIVE_CACHE_LIMIT: usize = 256;

pub(super) struct ReuseState {
    slots: tokio::sync::Semaphore,
    legacy: Mutex<HashMap<PeerKey, Instant>>,
}
impl Default for ReuseState {
    fn default() -> Self {
        Self {
            slots: tokio::sync::Semaphore::new(MAX_IDLE_SERVERS),
            legacy: Mutex::default(),
        }
    }
}
impl ReuseState {
    fn probe(&self, peer: &PublicIdentity, now: Instant) -> bool {
        self.legacy
            .lock()
            .expect("federation capability cache")
            .get(&(peer.ed25519_pub, peer.x25519_pub))
            .is_none_or(|until| now >= *until)
    }
    fn unsupported(&self, peer: &PublicIdentity, now: Instant) {
        let mut cache = self.legacy.lock().expect("federation capability cache");
        cache.retain(|_, until| now < *until);
        if cache.len() >= NEGATIVE_CACHE_LIMIT
            && let Some(oldest) = cache
                .iter()
                .min_by_key(|(_, until)| *until)
                .map(|(key, _)| *key)
        {
            cache.remove(&oldest);
        }
        cache.insert((peer.ed25519_pub, peer.x25519_pub), now + CAPABILITY_RETRY);
    }
}

// An idle checkout must leave a full round before the hard lifetime cap.
// Keep the server's absolute expiry unchanged for older peers.
fn reuse_until(created: Instant, completed: Instant) -> Instant {
    (completed + IDLE).min(created + (MAX_AGE - ROUND_TIMEOUT))
}

/// Only V6 has a scheduler-owned connection to carry a short batch forward.
pub(super) struct MailboxBudget {
    pub(super) deadline: tokio::time::Instant,
    pub(super) deferred: bool,
}

struct Established {
    channel: SecureChannel<TcpStream>,
    endpoint: Arc<ReuseState>,
    local: PublicIdentity,
    addr: SocketAddr,
    created: Instant,
    idle_deadline: Instant,
    rounds: usize,
}
/// Exclusively owned by one outbound scheduler job or its bounded idle cache.
#[derive(Default)]
pub struct FederationConnection {
    socket: Option<Established>,
    local_wait: Option<u64>,
    deferred: bool,
}
impl FederationConnection {
    /// Only a local preparation miss can be released by this office's publication.
    /// A peer may return the same error class over the wire.
    pub fn local_preparation_wait(&self) -> Option<u64> {
        self.local_wait
    }

    /// A successful short V6 batch left selected mailboxes for a paced follow-up.
    /// This is independent of whether the peer retained the transport.
    pub fn deferred_mailboxes(&self) -> bool {
        self.deferred
    }

    pub fn is_connected(&self) -> bool {
        self.socket.is_some()
    }
    pub fn idle_deadline(&self) -> Option<Instant> {
        self.socket.as_ref().map(|s| s.idle_deadline)
    }
    pub fn expire(&mut self, now: Instant) {
        if self.idle_deadline().is_some_and(|due| now >= due) {
            self.socket = None;
        }
    }
}
impl IndexedRelayEndpoint {
    /// Negotiate retention before exchanging metadata. Any cancellation or
    /// partial round drops the checked-out socket before another job can use it.
    pub async fn sync_with_relay_reusing(
        &self,
        addr: SocketAddr,
        identity: &DeviceIdentity,
        expected: &PublicIdentity,
        connection: &mut FederationConnection,
    ) -> Result<usize, IndexedRelayError> {
        let started = Instant::now();
        connection.deferred = false;
        connection.expire(started);
        let existing = connection.socket.take().filter(|s| {
            s.addr == addr
                && s.local == identity.public()
                && s.channel.peer_identity() == expected
                && Arc::ptr_eq(&s.endpoint, &self.reuse)
        });
        connection.local_wait = None;
        let epoch = self.office.preparation_epoch();
        if let Err(error) = self.prepared() {
            if matches!(error, IndexedRelayError::PreparationPending) {
                // No request or membership frame was sent. Keep only the
                // already matched idle socket, with its original expiry.
                connection.socket = existing;
                connection.local_wait = Some(epoch);
            }
            return Err(error);
        }
        let network = self.network();
        let deadline = existing.as_ref().map_or(started + ROUND_TIMEOUT, |s| {
            (started + ROUND_TIMEOUT).min(s.created + MAX_AGE)
        });
        let resumed = existing.is_some();
        let mut legacy = false;
        let result = tokio::time::timeout_at(deadline.into(), async {
            if existing.is_none() && !self.reuse.probe(expected, started) {
                legacy = true;
                return self.sync_versions(addr, identity, expected, started).await;
            }
            let owner = self.conditional_owner(expected, started)?;
            let mut socket = match existing {
                Some(mut socket) => {
                    if let Some(network) = network {
                        network.connect(&mut socket.channel).await?;
                    }
                    socket
                }
                None => Established {
                    channel: connect_outbound(addr, identity, expected, network).await?,
                    endpoint: self.reuse.clone(),
                    local: identity.public(),
                    addr,
                    created: started,
                    idle_deadline: started,
                    rounds: 0,
                },
            };
            socket.channel.send(REQUEST_V6).await?;
            let keep = match conditional::receive_acceptance(&mut socket.channel).await {
                Ok(bytes) if bytes == KEEP => true,
                Ok(bytes) if bytes == ONCE => false,
                Ok(_) => return Err("invalid federation reuse acceptance".into()),
                Err(IndexedRelayError::UnsupportedVersion) if !resumed => {
                    drop(owner);
                    drop(socket);
                    self.reuse.unsupported(expected, started);
                    legacy = true;
                    return self.sync_versions(addr, identity, expected, started).await;
                }
                Err(IndexedRelayError::UnsupportedVersion) => {
                    return Err("established federation socket closed".into());
                }
                Err(error) => return Err(error),
            };
            // Authorization precedes inventory preparation. A stale or busy
            // history cursor must not erase a verified live neighbour.
            self.live_routes
                .lock()
                .expect("live routes")
                .verified((expected.ed25519_pub, expected.x25519_pub), addr);
            let mut budget = MailboxBudget {
                deadline: deadline.into(),
                deferred: false,
            };
            let result = self
                .sync_conditional_on(
                    &mut socket.channel,
                    expected,
                    started,
                    owner,
                    Some(&mut budget),
                )
                .await?;
            // Only a validated END/ACK can turn a short batch into a success.
            connection.deferred = budget.deferred;
            socket.rounds += 1;
            socket.idle_deadline = reuse_until(socket.created, Instant::now());
            if keep && socket.rounds < MAX_ROUNDS && Instant::now() < socket.idle_deadline {
                connection.socket = Some(socket);
            }
            Ok(result)
        })
        .await
        .map_err(|_| "federation exchange deadline exceeded".to_string())?;
        if result.is_ok() {
            // A checkout alone is not a hit. Require authorization and a complete round.
            if let Some(counts) = &self.office.state.counters {
                crate::postoffice::diagnostics::RelayCounters::increment(if legacy {
                    &counts.legacy
                } else if resumed {
                    &counts.reused
                } else {
                    &counts.fresh
                });
            }
            self.note_call_route(expected, addr);
        }
        result
    }

    pub(super) async fn serve_reusing<IO: AsyncRead + AsyncWrite + Unpin + Send>(
        &self,
        channel: &mut SecureChannel<IO>,
        created: Instant,
    ) -> Result<(), IndexedRelayError> {
        let permit = self.reuse.slots.try_acquire().ok();
        let expires = created + MAX_AGE;
        let mut started = created;
        for index in 0..MAX_ROUNDS {
            let keep = permit.is_some() && index + 1 < MAX_ROUNDS;
            tokio::time::timeout_at((started + ROUND_TIMEOUT).min(expires).into(), async {
                send_frame(channel, if keep { KEEP } else { ONCE }).await?;
                self.serve_conditional(channel, started).await
            })
            .await
            .map_err(|_| "federation exchange deadline exceeded".to_string())??;
            if !keep {
                return Ok(());
            }
            let first = match tokio::time::timeout_at(
                (Instant::now() + IDLE).min(expires).into(),
                channel.recv(),
            )
            .await
            {
                Err(_) => return Ok(()),
                Ok(Err(crate::transport::TransportError::Io(e)))
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::UnexpectedEof | std::io::ErrorKind::ConnectionReset
                    ) =>
                {
                    return Ok(());
                }
                Ok(bytes) => bytes?,
            };
            started = Instant::now();
            let request = match &self.trust {
                Some(IndexedRelayTrust::Network(network)) => {
                    tokio::time::timeout_at((started + ROUND_TIMEOUT).min(expires).into(), async {
                        network.accept(channel, &first).await?;
                        Ok::<_, IndexedRelayError>(channel.recv().await?)
                    })
                    .await
                    .map_err(|_| "federation authorization deadline exceeded".to_string())??
                }
                Some(IndexedRelayTrust::Pinned(pins))
                    if pins.contains(&channel.peer_identity().user_id()) =>
                {
                    first
                }
                _ => return Err("federation peer is not authorized".into()),
            };
            if request != REQUEST_V6 {
                return Err("invalid federation reuse request".into());
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::conditional_tests::pair_fixture;
    use super::super::tests::{opaque_event, prepare};
    use super::*;
    use crate::eventlog::sync::network::NetworkSyncStore;
    use tokio::net::TcpListener;

    #[tokio::test]
    async fn slow_mailbox_finishes_before_resuming_on_the_same_socket() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let pair = pair_fixture();
        let events = Arc::new(std::array::from_fn::<_, 2, _>(|_| {
            opaque_event(1, &DeviceIdentity::generate(), &DeviceIdentity::generate())
        }));
        for event in events.iter() {
            pair.local
                .office
                .state
                .record(event, unix_now(), None)
                .unwrap();
        }
        prepare(&pair.local.office);
        let expected = pair.server.public();
        let remote = pair.remote.clone();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let slow = Arc::new(AtomicBool::new(true));
        let delaying = slow.clone();
        let watched = events.clone();
        let task = tokio::spawn(async move {
            let (mut tcp, _) = listener.accept().await.unwrap();
            tcp.set_nodelay(true).unwrap();
            let (server, relay) = tokio::io::duplex(65536);
            let (mut responses, mut requests) = tokio::io::split(relay);
            let (mut reader, mut writer) = tcp.split();
            let serve = async {
                let channel = SecureChannel::accept(server, &pair.server).await.unwrap();
                remote
                    .serve_connection_checked(channel, None)
                    .await
                    .unwrap();
            };
            let upload = async {
                tokio::io::copy(&mut reader, &mut requests).await.unwrap();
                requests.shutdown().await.unwrap();
            };
            let download = async {
                let mut buf = [0; 8192];
                let mut delivered = 0;
                loop {
                    let n = responses.read(&mut buf).await.unwrap();
                    if n == 0 {
                        break;
                    }
                    // Delay the reply after each new durable mailbox, without
                    // parsing the encrypted stream or sleeping in real time.
                    let count = watched
                        .iter()
                        .filter(|e| {
                            remote
                                .office
                                .durable_have(&e.conversation_id, &e.id)
                                .unwrap()
                        })
                        .count();
                    if count > delivered && delaying.load(Ordering::Relaxed) {
                        tokio::time::pause();
                        tokio::time::advance(Duration::from_secs(16)).await;
                        tokio::time::resume();
                    }
                    delivered = count;
                    writer.write_all(&buf[..n]).await.unwrap();
                }
            };
            tokio::join!(serve, upload, download);
        });
        let mut connection = FederationConnection::default();
        for (count, deferred) in [(1, true), (1, false), (0, false)] {
            let result = pair
                .local
                .sync_with_relay_reusing(addr, &pair.client, &expected, &mut connection)
                .await;
            assert_eq!(result.unwrap(), count);
            assert!(connection.is_connected());
            assert_eq!(connection.deferred_mailboxes(), deferred);
            if deferred {
                assert_eq!(
                    events
                        .iter()
                        .filter(|event| pair
                            .remote
                            .office
                            .durable_have(&event.conversation_id, &event.id)
                            .unwrap())
                        .count(),
                    1
                );
            }
            slow.store(false, Ordering::Relaxed);
            prepare(&pair.remote.office);
            prepare(&pair.local.office);
        }
        for event in events.iter() {
            assert!(
                pair.remote
                    .office
                    .durable_have(&event.conversation_id, &event.id)
                    .unwrap()
            );
        }
        drop(connection);
        task.await.unwrap();
    }

    #[test]
    fn idle_checkout_preserves_the_whole_next_round() {
        let start = Instant::now();
        let last_start = start + MAX_AGE - ROUND_TIMEOUT;
        assert_eq!(reuse_until(start, start), start + IDLE);
        assert_eq!(
            reuse_until(start, last_start - Duration::from_secs(1)),
            last_start
        );
        assert_eq!(reuse_until(start, last_start), last_start);
        assert!(reuse_until(start, last_start + Duration::from_secs(1)) <= last_start);
    }

    #[tokio::test]
    async fn local_preparation_wait_is_cleared_before_transport() {
        let pair = pair_fixture();
        let event = opaque_event(1, &DeviceIdentity::generate(), &DeviceIdentity::generate());
        pair.local
            .office
            .state
            .record(&event, unix_now(), None)
            .unwrap();
        let epoch = pair.local.office.preparation_epoch();
        let mut connection = FederationConnection::default();
        let addr = "127.0.0.1:0".parse().unwrap();
        let result = pair
            .local
            .sync_with_relay_reusing(addr, &pair.client, &pair.server.public(), &mut connection)
            .await;
        assert!(matches!(result, Err(IndexedRelayError::PreparationPending)));
        assert_eq!(connection.local_preparation_wait(), Some(epoch));
        prepare(&pair.local.office);
        assert_ne!(pair.local.office.preparation_epoch(), epoch);
        assert!(
            pair.local
                .sync_with_relay_reusing(addr, &pair.client, &pair.server.public(), &mut connection)
                .await
                .is_err()
        );
        assert_eq!(connection.local_preparation_wait(), None);
    }

    #[tokio::test]
    async fn repeated_rounds_share_one_handshake_and_deliver_new_mail() {
        let mut pair = pair_fixture();
        assert!(pair.local.office.enable_activity_observation());
        let expected = pair.server.public();
        let remote = pair.remote.clone();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let task = tokio::spawn(async move {
            let channel = SecureChannel::accept(listener.accept().await.unwrap().0, &pair.server)
                .await
                .unwrap();
            remote
                .serve_connection_checked(channel, None)
                .await
                .unwrap();
            assert_eq!(remote.reuse.slots.available_permits(), MAX_IDLE_SERVERS);
        });
        let mut connection = FederationConnection::default();
        for _ in 0..2 {
            assert_eq!(
                pair.local
                    .sync_with_relay_reusing(addr, &pair.client, &expected, &mut connection)
                    .await
                    .unwrap(),
                0
            );
            assert!(connection.is_connected());
        }
        let event = opaque_event(1, &DeviceIdentity::generate(), &DeviceIdentity::generate());
        pair.local
            .office
            .state
            .record(&event, unix_now(), None)
            .unwrap();
        let expiry = connection.idle_deadline().unwrap();
        for _ in 0..3 {
            let result = pair
                .local
                .sync_with_relay_reusing(addr, &pair.client, &expected, &mut connection)
                .await;
            assert!(matches!(result, Err(IndexedRelayError::PreparationPending)));
            assert!(connection.local_preparation_wait().is_some());
            assert_eq!(connection.idle_deadline(), Some(expiry));
        }
        prepare(&pair.local.office);
        assert_eq!(
            pair.local
                .sync_with_relay_reusing(addr, &pair.client, &expected, &mut connection)
                .await
                .unwrap(),
            1
        );
        assert!(
            pair.remote
                .office
                .durable_have(&event.conversation_id, &event.id)
                .unwrap()
        );
        let observed = pair.local.office.activity_observation().unwrap();
        assert_eq!(
            (observed.fresh, observed.reused, observed.legacy),
            (1, 2, 0)
        );
        // Model a later completed round without sleeping or backdating the clock.
        let socket = connection.socket.as_mut().unwrap();
        let cutoff = socket.created + MAX_AGE - ROUND_TIMEOUT;
        socket.idle_deadline = reuse_until(socket.created, cutoff - Duration::from_secs(1));
        connection.expire(cutoff - Duration::from_millis(1));
        assert!(connection.is_connected());
        connection.expire(cutoff);
        assert!(!connection.is_connected());
        task.await.unwrap();
    }

    #[tokio::test]
    async fn network_membership_is_required_again_on_a_retained_socket() {
        use crate::postoffice::network::{NetworkMembership, NetworkPolicy, RelayNetwork};
        let mut pair = pair_fixture();
        let authority = DeviceIdentity::generate();
        let now = unix_now();
        let network = |peer: &DeviceIdentity| {
            RelayNetwork::new(
                NetworkPolicy::new(authority.public().ed25519_pub),
                NetworkMembership::issue(
                    &authority,
                    &peer.user_id(),
                    now,
                    Duration::from_secs(3600),
                )
                .unwrap(),
                &peer.public(),
                now,
            )
            .unwrap()
        };
        pair.local.trust = Some(IndexedRelayTrust::Network(network(&pair.client)));
        pair.remote.trust = Some(IndexedRelayTrust::Network(network(&pair.server)));
        let expected = pair.server.public();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let task = tokio::spawn(async move {
            let channel = SecureChannel::accept(listener.accept().await.unwrap().0, &pair.server)
                .await
                .unwrap();
            pair.remote.serve_connection_checked(channel, None).await
        });
        let mut connection = FederationConnection::default();
        for _ in 0..2 {
            assert_eq!(
                pair.local
                    .sync_with_relay_reusing(addr, &pair.client, &expected, &mut connection)
                    .await
                    .unwrap(),
                0
            );
        }
        // Try to start a third round without presenting the approval again.
        let mut channel = connection.socket.take().unwrap().channel;
        channel.send(REQUEST_V6).await.unwrap();
        assert!(
            task.await
                .unwrap()
                .unwrap_err()
                .to_string()
                .contains("membership")
        );
        assert!(channel.recv().await.is_err());
    }

    #[tokio::test]
    async fn saturated_reuse_permits_still_serve_one_complete_round() {
        let pair = pair_fixture();
        let expected = pair.server.public();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let _slots = pair
            .remote
            .reuse
            .slots
            .try_acquire_many(MAX_IDLE_SERVERS as u32)
            .unwrap();
        let remote = pair.remote.clone();
        let task = tokio::spawn(async move {
            let channel = SecureChannel::accept(listener.accept().await.unwrap().0, &pair.server)
                .await
                .unwrap();
            remote
                .serve_connection_checked(channel, None)
                .await
                .unwrap();
        });
        let mut connection = FederationConnection::default();
        assert_eq!(
            pair.local
                .sync_with_relay_reusing(addr, &pair.client, &expected, &mut connection)
                .await
                .unwrap(),
            0
        );
        assert!(!connection.is_connected());
        task.await.unwrap();
    }

    #[tokio::test]
    async fn accepted_but_interrupted_round_drops_socket_without_downgrade() {
        let mut pair = pair_fixture();
        assert!(pair.local.office.enable_activity_observation());
        let expected = pair.server.public();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let task = tokio::spawn(async move {
            let mut channel =
                SecureChannel::accept(listener.accept().await.unwrap().0, &pair.server)
                    .await
                    .unwrap();
            assert_eq!(channel.recv().await.unwrap(), REQUEST_V6);
            channel.send(KEEP).await.unwrap();
            let _offer = channel.recv().await.unwrap();
            drop(channel);
            let mut next = SecureChannel::accept(listener.accept().await.unwrap().0, &pair.server)
                .await
                .unwrap();
            assert_eq!(next.recv().await.unwrap(), REQUEST_V6);
            next.send(conditional::DENIED).await.unwrap();
        });
        let mut connection = FederationConnection::default();
        for _ in 0..2 {
            assert!(
                pair.local
                    .sync_with_relay_reusing(addr, &pair.client, &expected, &mut connection)
                    .await
                    .is_err()
            );
            assert!(!connection.is_connected());
            assert!(pair.local.reuse.probe(&expected, Instant::now()));
            assert_eq!(
                pair.local.office.activity_observation().unwrap(),
                Default::default()
            );
        }
        task.await.unwrap();
    }

    #[tokio::test]
    async fn pre_acceptance_legacy_close_falls_back_and_remembers_capability() {
        let mut pair = pair_fixture();
        assert!(pair.local.office.enable_activity_observation());
        let expected = pair.server.public();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let task = tokio::spawn(async move {
            let mut unsupported =
                SecureChannel::accept(listener.accept().await.unwrap().0, &pair.server)
                    .await
                    .unwrap();
            assert_eq!(unsupported.recv().await.unwrap(), REQUEST_V6);
            drop(unsupported);
            for _ in 0..2 {
                let mut channel =
                    SecureChannel::accept(listener.accept().await.unwrap().0, &pair.server)
                        .await
                        .unwrap();
                assert_eq!(channel.recv().await.unwrap(), REQUEST_V5);
                pair.remote
                    .serve_federation(&mut channel, REQUEST_V5, Instant::now())
                    .await
                    .unwrap();
            }
        });
        let mut connection = FederationConnection::default();
        for _ in 0..2 {
            assert_eq!(
                pair.local
                    .sync_with_relay_reusing(addr, &pair.client, &expected, &mut connection)
                    .await
                    .unwrap(),
                0
            );
            assert!(!connection.is_connected());
        }
        task.await.unwrap();
        let observed = pair.local.office.activity_observation().unwrap();
        assert_eq!(
            (observed.fresh, observed.reused, observed.legacy),
            (0, 0, 2)
        );
    }
}
