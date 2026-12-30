//! Demand-scoped next-hop selection. Only verified office identities are
//! eligible. Never send a device directory or an address to another office.
use super::*;

pub(super) const VIA: &[u8] = b"MTFL2Q";
const PATH: &[u8] = b"MTFL2R";
const LIMIT: usize = 6;
const WINDOW: Duration = Duration::from_secs(120);
type Hop = [u8; 32];

#[derive(Clone)]
struct Neighbour {
    addr: SocketAddr,
    verified: Instant,
    retry: [Instant; 2],
}
#[derive(Default)]
pub(in crate::postoffice::federation::indexed) struct Routes {
    peers: HashMap<PeerKey, Neighbour>,
    learned: HashMap<Query, (PeerKey, Instant)>,
}

impl Routes {
    pub(in crate::postoffice::federation::indexed) fn verified(
        &mut self,
        key: PeerKey,
        addr: SocketAddr,
    ) {
        let now = Instant::now();
        self.peers
            .retain(|_, p| now.saturating_duration_since(p.verified) < WINDOW);
        if let Some(peer) = self.peers.get_mut(&key) {
            if peer.addr != addr {
                peer.retry = [now; 2];
            }
            peer.addr = addr;
            peer.verified = now;
        } else if self.peers.len() < 256 {
            self.peers.insert(
                key,
                Neighbour {
                    addr,
                    verified: now,
                    retry: [now; 2],
                },
            );
        }
    }

    fn preferred(&self, scope: &Query, now: Instant) -> Option<PeerKey> {
        self.learned
            .get(scope)
            .filter(|(_, until)| *until > now)
            .map(|(key, _)| *key)
    }

    fn remember(&mut self, scope: Query, key: PeerKey, now: Instant) {
        if self.learned.len() >= 256 {
            self.learned.retain(|_, (_, until)| *until > now);
        }
        if self.learned.len() < 256 || self.learned.contains_key(&scope) {
            self.learned.insert(scope, (key, now + WINDOW));
        }
    }

    pub(super) fn miss(&mut self, scope: Query, key: PeerKey, started: Instant) {
        // A new export can land while an older return probe is in flight.
        if self
            .learned
            .get(&scope)
            .is_some_and(|(k, until)| *k == key && *until <= started + WINDOW)
        {
            self.learned.remove(&scope);
        }
    }

    fn choose(&self, scope: &Query, visited: &[Hop]) -> Vec<(PeerKey, SocketAddr)> {
        let now = Instant::now();
        let best = self.preferred(scope, now);
        let mut eligible = self
            .peers
            .iter()
            .filter(|((ed, _), p)| {
                !visited.contains(ed)
                    && p.retry[scope.destination as usize] <= now
                    && now.saturating_duration_since(p.verified) < WINDOW
            })
            .collect::<Vec<_>>();
        eligible.sort_unstable_by_key(|(key, p)| {
            (Some(**key) != best, std::cmp::Reverse(p.verified), **key)
        });
        eligible
            .into_iter()
            .take(2)
            .map(|(k, p)| (*k, p.addr))
            .collect()
    }

    fn finish(
        &mut self,
        scope: Query,
        key: PeerKey,
        addr: SocketAddr,
        started: Instant,
        success: bool,
        failed: bool,
    ) {
        let now = Instant::now();
        let Some(p) = self.peers.get_mut(&key).filter(|p| p.addr == addr) else {
            return;
        };
        if success {
            p.retry[scope.destination as usize] = now;
            self.remember(scope, key, now);
        } else {
            if failed {
                p.retry[scope.destination as usize] = now + Duration::from_secs(5);
            }
            self.miss(scope, key, started);
        }
    }
}

fn decode(bytes: &[u8]) -> Result<Vec<Hop>, IndexedRelayError> {
    if bytes.is_empty() || bytes.len() > LIMIT * 32 || !bytes.len().is_multiple_of(32) {
        return Err("invalid live path length".into());
    }
    let mut path = Vec::with_capacity(bytes.len() / 32);
    for &key in bytes.as_chunks::<32>().0 {
        if path.contains(&key) {
            return Err("repeated live hop".into());
        }
        path.push(key);
    }
    Ok(path)
}

pub(super) struct Link {
    pub channel: SecureChannel<TcpStream>,
    pub path: Vec<Hop>,
    key: PeerKey,
    addr: SocketAddr,
    started: Instant,
}

impl IndexedRelayEndpoint {
    /// Rank an independently discovered peer for a single mailbox. The
    /// caller must still validate the address, trust and current outlet.
    pub fn live_participant_hint(&self, mailbox: &ConversationId) -> Option<PublicIdentity> {
        let query = Query {
            mailbox: *mailbox,
            destination: Destination::Participant,
        };
        let (ed25519_pub, x25519_pub) = self
            .live_routes
            .lock()
            .expect("live routes")
            .preferred(&query, Instant::now())?;
        Some(PublicIdentity {
            ed25519_pub,
            x25519_pub,
        })
    }

    pub(super) fn remember_participant(&self, mailbox: ConversationId, peer: &PublicIdentity) {
        let query = Query {
            mailbox,
            destination: Destination::Participant,
        };
        self.live_routes.lock().expect("live routes").remember(
            query,
            (peer.ed25519_pub, peer.x25519_pub),
            Instant::now(),
        );
    }

    pub(super) async fn probe(
        &self,
        identity: &DeviceIdentity,
        addr: SocketAddr,
        peer: &PublicIdentity,
        scope: &Query,
        visited: &[Hop],
        credits: u8,
    ) -> Result<Option<Link>, IndexedRelayError> {
        if visited.is_empty()
            || visited.len() >= LIMIT
            || visited.contains(&peer.ed25519_pub)
            || visited.last() != Some(&identity.public().ed25519_pub)
            || !(matches!(&self.trust, Some(IndexedRelayTrust::Network(_)))
                || matches!(&self.trust,Some(IndexedRelayTrust::Pinned(pins)) if pins.contains(&peer.user_id())))
        {
            return Ok(None);
        }
        let started = Instant::now();
        let mut channel = connect_outbound(addr, identity, peer, self.network()).await?;
        channel.send(scope.destination.request()).await?;
        if channel.recv().await? != SCOPE {
            return Ok(None);
        }
        channel.send(scope.mailbox.as_bytes()).await?;
        let mut path = visited.to_vec();
        path.push(peer.ed25519_pub);
        let answer = channel.recv().await?;
        if answer == VIA && credits > 0 && path.len() < LIMIT {
            // Only a new server without a local outlet asks for the prefix.
            // Legacy callers stop on the unrecognised response.
            let mut request = vec![credits];
            request.extend_from_slice(visited.as_flattened());
            channel.send(&request).await?;
            let answer = channel.recv().await?;
            let Some(route) = answer.strip_prefix(PATH) else {
                return Ok(None);
            };
            let complete = decode(route)?;
            if !complete.starts_with(&path) || complete.len() <= path.len() {
                return Err("invalid live suffix".into());
            }
            path = complete;
        } else if answer != READY {
            return Ok(None);
        }
        Ok(Some(Link {
            channel,
            path,
            key: (peer.ed25519_pub, peer.x25519_pub),
            addr,
            started,
        }))
    }

    pub(super) async fn onward<IO: AsyncRead + AsyncWrite + Unpin + Send>(
        &self,
        channel: &mut SecureChannel<IO>,
        identity: &DeviceIdentity,
        scope: Query,
    ) -> Result<Option<Link>, IndexedRelayError> {
        channel.send(VIA).await?;
        let request = channel.recv().await?;
        let Some((&credits, prefix)) = request.split_first() else {
            return Err("missing path budget".into());
        };
        let mut path = decode(prefix)?;
        let me = identity.public().ed25519_pub;
        if path.last() != Some(&channel.peer_identity().ed25519_pub)
            || path.contains(&me)
            || path.len() + 1 >= LIMIT
            || !(1..=7).contains(&credits)
        {
            return Err("invalid live prefix or budget".into());
        }
        path.push(me);
        let candidates = self
            .live_routes
            .lock()
            .expect("live routes")
            .choose(&scope, &path);
        let mut remaining = credits;
        for (key, addr) in candidates {
            if remaining == 0 {
                break;
            }
            // Reserve one terminal attempt for an alternate. Nested attempts
            // consume the delegated budget even when the peer goes silent.
            let delegated = remaining.saturating_sub(2);
            remaining -= 1 + delegated;
            let peer = PublicIdentity {
                ed25519_pub: key.0,
                x25519_pub: key.1,
            };
            let started = Instant::now();
            let result = tokio::time::timeout(
                Duration::from_millis(650),
                self.probe(identity, addr, &peer, &scope, &path, delegated),
            )
            .await;
            let failed = !matches!(result, Ok(Ok(_)));
            if let Ok(Ok(Some(link))) = result {
                let mut reply = PATH.to_vec();
                reply.extend_from_slice(link.path.as_flattened());
                channel.send(&reply).await?;
                return Ok(Some(link));
            }
            self.live_routes
                .lock()
                .expect("live routes")
                .finish(scope, key, addr, started, false, failed);
        }
        channel.send(MISS).await?;
        Ok(None)
    }

    pub(super) fn finish_link(&self, scope: Query, link: &Link, success: bool) {
        self.live_routes.lock().expect("live routes").finish(
            scope,
            link.key,
            link.addr,
            link.started,
            success,
            !success,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::postoffice::federation::indexed::tests::{office, opaque_event};
    use tokio::net::TcpListener;

    fn pins(ids: &[&DeviceIdentity]) -> Option<IndexedRelayTrust> {
        Some(IndexedRelayTrust::Pinned(Arc::new(
            ids.iter().map(|p| p.user_id()).collect(),
        )))
    }
    #[test]
    fn repeated_truncated_and_overlong_paths_are_rejected() {
        for bytes in [vec![], vec![2; 31], vec![3; 33], vec![9; 64], vec![1; 224]] {
            assert!(decode(&bytes).is_err());
        }
        let valid: Vec<_> = (0..6).map(|i| [i; 32]).collect();
        assert_eq!(decode(valid.as_flattened()).unwrap(), valid);
    }

    #[test]
    fn return_preferences_expire_without_leasing_a_peer_or_losing_newer_evidence() {
        let mut routes = Routes::default();
        let at = Instant::now();
        let peer = ([9; 32], [10; 32]);
        let scope = |n: u8| Query {
            mailbox: ConversationId::new([n; 32]),
            destination: Destination::Participant,
        };
        for n in 0..=255 {
            routes.remember(scope(n), peer, at);
        }
        let export = Query {
            destination: Destination::Exporter,
            ..scope(5)
        };
        routes.remember(export, peer, at);
        assert_eq!(routes.preferred(&export, at), None);
        assert!(routes.choose(&scope(5), &[]).is_empty());
        let later = at + Duration::from_secs(1);
        routes.remember(scope(5), peer, later);
        routes.miss(scope(5), peer, at);
        assert_eq!(routes.preferred(&scope(5), at + WINDOW), Some(peer));
        assert_eq!(routes.preferred(&scope(6), at + WINDOW), None);
        routes.remember(export, peer, at + WINDOW);
        assert_eq!(routes.learned.len(), 2);
        routes.miss(scope(5), peer, later);
        assert_eq!(routes.preferred(&scope(5), later), None);
        assert_eq!(routes.preferred(&export, at + WINDOW), Some(peer));
    }
    #[tokio::test]
    async fn live_chain_requires_terminal_outlet_deduplicates_and_preserves_age() {
        check_chain(Destination::Exporter).await;
    }

    #[tokio::test]
    async fn upstream_chain_requires_participant_and_rechecks_after_ready() {
        check_chain(Destination::Participant).await;
    }

    async fn check_chain(destination: Destination) {
        let (_da, a) = office(DeviceIdentity::generate());
        let (_db, b) = office(DeviceIdentity::generate());
        let (_dc, c) = office(DeviceIdentity::generate());
        let alice = Arc::new(DeviceIdentity::generate());
        let bridge = DeviceIdentity::generate();
        let exit = Arc::new(DeviceIdentity::generate());
        let alternate = DeviceIdentity::generate();
        let (_dd, d) = office(DeviceIdentity::generate());
        let alternate_public = alternate.public();
        let alt = IndexedRelayEndpoint::new(d.clone(), None, pins(&[&bridge]));
        let exit_public = exit.public();
        let bridge_public = bridge.public();
        let origin = IndexedRelayEndpoint::new(a.clone(), None, pins(&[&bridge]));
        let mid = IndexedRelayEndpoint::new(b.clone(), None, pins(&[&alice, &exit, &alternate]));
        let end = IndexedRelayEndpoint::new(c.clone(), None, pins(&[&bridge]));
        let sender = DeviceIdentity::generate();
        let recipient = DeviceIdentity::generate();
        let event = opaque_event(2, &sender, &recipient);
        let mut received = c.subscribe_arrivals();
        let mut local = a.subscribe_arrivals();
        let now = unix_now();
        let register = |office: &IndexedPostOffice| match destination {
            Destination::Exporter => office.live_outlet(),
            Destination::Participant => office.participant_watch(),
        };
        // The wrong terminal type cannot absorb this direction, even when
        // it matches the exact same bidirectional mailbox.
        let wrong = match destination {
            Destination::Exporter => c.participant_watch(),
            Destination::Participant => c.live_outlet(),
        };
        wrong.replace(std::iter::once(*event.conversation_id.as_bytes()));
        match destination {
            Destination::Exporter => {
                a.state.record(&event, now - 20, None).unwrap();
            }
            Destination::Participant => {
                let upstream = a
                    .office_ingress([1; 32], [2; 32], *event.conversation_id.as_bytes())
                    .unwrap();
                let expires = (now - 20 + MAX_RELAY_AGE.as_secs()) * 1000;
                assert!(
                    a.import_office_mail(&upstream, &event, 1, 2, expires)
                        .is_err()
                );
                assert!(local.try_recv().is_err());
                a.import_office_mail(&upstream, &event, 0, 1, expires)
                    .unwrap();
                a.import_office_mail(&upstream, &event, 1, 2, expires)
                    .unwrap();
                assert_eq!(upstream.cursor().unwrap(), 2);
            }
        }
        let arrival = local.try_recv().unwrap();
        assert!(local.try_recv().is_err());
        let (lx, ly) = (
            TcpListener::bind("127.0.0.1:0").await.unwrap(),
            TcpListener::bind("127.0.0.1:0").await.unwrap(),
        );
        let addr = lx.local_addr().unwrap();
        mid.note_call_route(&exit_public, ly.local_addr().unwrap());
        // A reverse edge is not a valid onward route, even if fresher.
        mid.note_call_route(&alice.public(), addr);
        end.note_call_route(&bridge_public, addr);
        let serve = |endpoint: IndexedRelayEndpoint,
                     listener: TcpListener,
                     identity: Arc<DeviceIdentity>| {
            tokio::spawn(async move {
                loop {
                    let channel =
                        SecureChannel::accept(listener.accept().await.unwrap().0, &identity)
                            .await
                            .unwrap();
                    let _ = endpoint
                        .serve_connection_checked(channel, Some(&identity))
                        .await;
                }
            })
        };
        let learned = mid.clone();
        let terminal = end.clone();
        let s1 = serve(mid, lx, Arc::new(bridge));
        let s2 = serve(end, ly, exit.clone());
        let send = || {
            tokio::time::timeout(
                Duration::from_secs(3),
                origin.offer_live_mail(addr, &alice, &bridge_public, arrival),
            )
        };
        assert!(!send().await.unwrap().unwrap());
        assert!(b.live_mail(&arrival).unwrap().is_none());
        let learned_peer =
            |endpoint: &IndexedRelayEndpoint| endpoint.live_participant_hint(&arrival.mailbox);
        assert_eq!(learned_peer(&terminal), None);
        let outlet = register(&c);
        outlet.replace(std::iter::once(*event.conversation_id.as_bytes()));
        for _ in 0..2 {
            assert!(send().await.unwrap().unwrap());
        }
        let hint = received.try_recv().unwrap();
        assert!(hint.source == ArrivalSource::Federation && received.try_recv().is_err());
        if destination == Destination::Exporter {
            assert_eq!(learned_peer(&terminal), Some(bridge_public.clone()));
            assert_eq!(learned_peer(&learned), Some(alice.public()));
        } else {
            assert_eq!(learned_peer(&terminal), None);
        }
        let item = a.live_mail(&arrival).unwrap().unwrap();
        for store in [&b, &c] {
            let copy = store.live_mail(&arrival).unwrap().unwrap();
            assert_eq!(copy.wire, item.wire);
            assert_eq!(copy.expires_ms, item.expires_ms);
            assert_eq!(
                store
                    .browser_mail_page(&arrival.mailbox, 0)
                    .unwrap()
                    .items
                    .len(),
                1
            );
        }
        // The alternate can be negotiated, then lose its outlet between
        // READY and the frame. The intermediate copy must not count as success.
        let lz = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let alternate_addr = lz.local_addr().unwrap();
        let s3 = serve(alt, lz, Arc::new(alternate));
        if destination == Destination::Exporter {
            // Both A and D can accept this opaque mailbox. Even a newer
            // inventory exchange with D must not divert C -> B -> A.
            let la = TcpListener::bind("127.0.0.1:0").await.unwrap();
            learned.note_call_route(&alice.public(), la.local_addr().unwrap());
            let home = serve(origin.clone(), la, alice.clone());
            let competing = d.participant_watch();
            competing.replace(std::iter::once(*arrival.mailbox.as_bytes()));
            learned.note_call_route(&alternate_public, alternate_addr);
            let reply = opaque_event(3, &recipient, &sender);
            assert_eq!(reply.conversation_id, arrival.mailbox);
            let source = c
                .office_ingress([1; 32], [2; 32], *arrival.mailbox.as_bytes())
                .unwrap();
            c.import_office_mail(
                &source,
                &reply,
                0,
                1,
                (now + MAX_RELAY_AGE.as_secs()) * 1000,
            )
            .unwrap();
            let returning = received.try_recv().unwrap();
            assert_eq!(returning.source, ArrivalSource::Upstream);
            let hop = learned_peer(&terminal).unwrap();
            assert!(
                tokio::time::timeout(
                    Duration::from_secs(3),
                    terminal.offer_live_mail(addr, &exit, &hop, returning)
                )
                .await
                .unwrap()
                .unwrap()
            );
            assert_eq!(local.try_recv().unwrap().id, reply.id);
            assert!(d.live_mail(&returning).unwrap().is_none());
            home.abort();
            let _ = home.await;
        } else {
            learned.note_call_route(&alternate_public, alternate_addr);
        }
        let other = register(&d);
        other.replace(std::iter::once(*event.conversation_id.as_bytes()));
        outlet.clear();
        let mut link = tokio::time::timeout(
            Duration::from_secs(3),
            origin.probe(
                &alice,
                addr,
                &bridge_public,
                &Query {
                    mailbox: arrival.mailbox,
                    destination,
                },
                &[alice.public().ed25519_pub],
                7,
            ),
        )
        .await
        .unwrap()
        .unwrap()
        .unwrap();
        assert_eq!(
            link.path,
            [
                alice.public().ed25519_pub,
                bridge_public.ed25519_pub,
                alternate_public.ed25519_pub
            ]
        );
        other.clear();
        let mut frame = (now - 20).to_be_bytes().to_vec();
        frame.extend_from_slice(&item.wire);
        link.channel.send(&frame).await.unwrap();
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(3), link.channel.recv())
                .await
                .unwrap()
                .unwrap(),
            MISS
        );
        assert!(d.live_mail(&arrival).unwrap().is_none());
        assert!(!send().await.unwrap().unwrap());
        s3.abort();
        let _ = s3.await;
        s1.abort();
        s2.abort();
        let _ = s1.await;
        let _ = s2.await;
    }
}
