//! Validate a bounded path to an active outlet before sending any envelope.
//! History reconciliation remains independent of the live transfer.
pub(super) mod path;
use super::*;
use crate::postoffice::{
    live::{Arrival, ArrivalSource},
    opaque::RelayMailbox,
};

// A participant and a public exporter can be on opposite sides of
// the same bidirectional mailbox. Negotiate the destination before
// disclosing the scope. Older offices continue to use MTFL1Q and repair.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Destination {
    Exporter,
    Participant,
}

impl Destination {
    pub(super) fn decode(request: &[u8]) -> Option<Self> {
        match request {
            b"MTFL1Q" => Some(Self::Exporter),
            b"MTFL1D" => Some(Self::Participant),
            _ => None,
        }
    }

    fn request(self) -> &'static [u8] {
        match self {
            Self::Exporter => b"MTFL1Q",
            Self::Participant => b"MTFL1D",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Query {
    mailbox: ConversationId,
    destination: Destination,
}

impl Query {
    fn available(self, office: &IndexedPostOffice) -> bool {
        match self.destination {
            Destination::Exporter => office.has_live_outlet(&self.mailbox),
            Destination::Participant => office.has_live_participant(&self.mailbox),
        }
    }
}

const SCOPE: &[u8] = b"MTFL1S";
const READY: &[u8] = b"MTFL1R";
const MISS: &[u8] = b"MTFL1N";
const ACCEPTED: &[u8] = b"MTFL1A";

fn eligible(scope: &ConversationId) -> bool {
    RelayMailbox::is_federated_id(scope) && RelayMailbox::short_expiry(scope).is_none()
}

impl IndexedRelayEndpoint {
    /// Only neighbours in the configured trust domain can see an opaque scope.
    /// The positive answer is custody of one ID, never recipient delivery.
    pub async fn offer_live_mail(
        &self,
        addr: SocketAddr,
        identity: &DeviceIdentity,
        expected: &PublicIdentity,
        arrival: Arrival,
    ) -> Result<bool, IndexedRelayError> {
        if !eligible(&arrival.mailbox) {
            return Ok(false);
        }
        let query = Query {
            mailbox: arrival.mailbox,
            destination: match arrival.source {
                ArrivalSource::Participant => Destination::Exporter,
                ArrivalSource::Upstream => Destination::Participant,
                ArrivalSource::Federation => return Ok(false),
            },
        };
        let started = Instant::now();
        let Some(mut link) = self
            .probe(
                identity,
                addr,
                expected,
                &query,
                &[identity.public().ed25519_pub],
                7,
            )
            .await?
        else {
            self.live_routes.lock().expect("live routes").miss(
                query,
                (expected.ed25519_pub, expected.x25519_pub),
                started,
            );
            return Ok(false);
        };
        let Some(item) = self.office.live_mail(&arrival)? else {
            return Ok(false);
        };
        let origin = super::super::super::indexed::custody_origin(item.expires_ms, unix_now())?;
        let mut frame = origin.to_be_bytes().to_vec();
        frame.extend_from_slice(&item.wire);
        let result = link.channel.send(&frame).await;
        let accepted = match result {
            Ok(()) => link.channel.recv().await.map(|reply| {
                reply.strip_prefix(ACCEPTED) == Some(arrival.id.as_bytes().as_slice())
            }),
            Err(err) => Err(err),
        };
        self.finish_link(query, &link, matches!(accepted, Ok(true)));
        Ok(accepted?)
    }

    pub(super) async fn serve_live_mail<IO: AsyncRead + AsyncWrite + Unpin + Send>(
        &self,
        channel: &mut SecureChannel<IO>,
        identity: Option<&DeviceIdentity>,
        destination: Destination,
    ) -> Result<(), IndexedRelayError> {
        let Ok(_permit) = self.live_permits.try_acquire() else {
            channel.send(MISS).await?;
            return Ok(());
        };
        channel.send(SCOPE).await?;
        let scope = ConversationId::new(
            channel
                .recv()
                .await?
                .as_slice()
                .try_into()
                .map_err(|_| "invalid live mailbox")?,
        );
        if !eligible(&scope) {
            channel.send(MISS).await?;
            return Ok(());
        }
        let query = Query {
            mailbox: scope,
            destination,
        };
        let mut onward = if query.available(&self.office) {
            channel.send(READY).await?;
            None
        } else if let Some(identity) = identity {
            let Some(link) = self.onward(channel, identity, query).await? else {
                return Ok(());
            };
            Some(link)
        } else {
            channel.send(MISS).await?;
            return Ok(());
        };
        let frame = channel.recv().await?;
        let Some((time, wire)) = frame.split_at_checked(8) else {
            return Err("missing live origin".into());
        };
        let origin = u64::from_be_bytes(time.try_into().expect("origin length"));
        let event: Event = bincode::DefaultOptions::new()
            .with_fixint_encoding()
            .with_limit(MAX_PLAINTEXT as u64)
            .reject_trailing_bytes()
            .deserialize(wire)
            .map_err(|_| "invalid live envelope")?;
        if event.conversation_id != scope || (onward.is_none() && !query.available(&self.office)) {
            return Err("live mailbox no longer eligible".into());
        }
        let outcome = self.office.state.record(&event, unix_now(), Some(origin))?;
        if !self
            .office
            .state
            .durable_have_at(&scope, &event.id, unix_now())?
        {
            return Err("live mailbox unavailable".into());
        }
        let promoted = onward.is_none()
            && destination == Destination::Exporter
            && outcome == crate::eventlog::AppendOutcome::Duplicate
            && self.office.state.live.take_repair(event.id, Instant::now());
        if let Some(link) = onward.as_mut() {
            // A local copy can be older than the offer. Re-read its original
            // expiry before forwarding. This relay never creates another origin.
            let Some((_, expires)) = self.office.browser_mail_receipt(&scope, &event.id)? else {
                return Err("live row expired".into());
            };
            let origin = origin.min(super::super::super::indexed::custody_origin(
                expires,
                unix_now(),
            )?);
            let mut next = origin.to_be_bytes().to_vec();
            next.extend_from_slice(wire);
            let accepted = link.channel.send(&next).await.is_ok()
                && link.channel.recv().await.is_ok_and(|ack| {
                    ack.strip_prefix(ACCEPTED) == Some(event.id.as_bytes().as_slice())
                });
            self.finish_link(query, link, accepted);
            if !accepted {
                channel.send(MISS).await?;
                return Ok(());
            }
        }
        // A committed export, including a single promotion after repair,
        // identifies only the authenticated adjacent peer. Never learn from
        // the advertised prefix, a probe, a failed onward leg or a replay.
        if destination == Destination::Exporter
            && (outcome == crate::eventlog::AppendOutcome::Appended || promoted)
        {
            self.remember_participant(scope, channel.peer_identity());
        }
        if promoted {
            let _ = self.office.state.live.arrivals.send(Arrival {
                mailbox: scope,
                id: event.id,
                source: ArrivalSource::Federation,
            });
        }
        let mut reply = ACCEPTED.to_vec();
        reply.extend_from_slice(event.id.as_bytes());
        channel.send(&reply).await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{office, opaque_event};
    use super::*;

    #[tokio::test]
    async fn live_handoff_requires_current_outlet_and_preserves_history_and_origin() {
        let (_a, a) = office(DeviceIdentity::generate());
        let (_b, b) = office(DeviceIdentity::generate());
        let sender = DeviceIdentity::generate();
        let receiver = DeviceIdentity::generate();
        let first = opaque_event(1, &sender, &receiver);
        let next = opaque_event(2, &sender, &receiver);
        let scope = next.conversation_id;
        let upstream = a
            .office_ingress([1; 32], [2; 32], *scope.as_bytes())
            .unwrap();
        upstream.enable_export().unwrap();
        let other = a
            .office_ingress([3; 32], [2; 32], *scope.as_bytes())
            .unwrap();
        other.enable_export().unwrap();
        let now = unix_now();
        a.state.record(&first, now - 60, None).unwrap();
        let mut incoming = a.subscribe_arrivals();
        a.state.record(&next, now, None).unwrap();
        a.state.record(&next, now, None).unwrap();
        let arrival = incoming.try_recv().unwrap();
        assert!(arrival.source == ArrivalSource::Participant && incoming.try_recv().is_err());
        let item = a.live_mail(&arrival).unwrap().unwrap();
        assert_eq!(item.id, *next.id.as_bytes());
        assert_eq!(item.expires_ms / 1000, now - 60 + MAX_RELAY_AGE.as_secs());
        let client = DeviceIdentity::generate();
        let server = DeviceIdentity::generate();
        let expected = server.public();
        let trust = |id| Some(IndexedRelayTrust::Pinned(Arc::new(HashSet::from([id]))));
        let remote = IndexedRelayEndpoint::new(b.clone(), None, trust(client.user_id()));
        let local = IndexedRelayEndpoint::new(a.clone(), None, trust(server.user_id()));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let mut handoffs = b.subscribe_arrivals();
        let serve = tokio::spawn(async move {
            for _ in 0..5 {
                let channel = SecureChannel::accept(listener.accept().await.unwrap().0, &server)
                    .await
                    .unwrap();
                let _ = remote.serve_connection_checked(channel, None).await;
            }
        });
        let outlet = b.live_outlet();
        outlet.replace(std::iter::once([7; 32]));
        let offer = || local.offer_live_mail(addr, &client, &expected, arrival);
        assert!(!offer().await.unwrap());
        outlet.replace(std::iter::once(*scope.as_bytes()));
        assert!(
            local
                .offer_live_mail(addr, &DeviceIdentity::generate(), &expected, arrival)
                .await
                .is_err()
        );
        assert!(b.live_mail(&arrival).unwrap().is_none());
        assert!(offer().await.unwrap());
        assert!(offer().await.unwrap());
        drop(outlet);
        assert!(!offer().await.unwrap());
        serve.await.unwrap();
        let handoff = handoffs.try_recv().unwrap();
        assert!(handoff.source == ArrivalSource::Federation && handoffs.try_recv().is_err());
        assert!(
            !local
                .offer_live_mail(addr, &client, &expected, handoff)
                .await
                .unwrap()
        );
        let received = b.live_mail(&handoff).unwrap().unwrap();
        assert_eq!(received.expires_ms, item.expires_ms);
        assert_eq!(received.wire, item.wire);
        assert_eq!(b.browser_mail_page(&scope, 0).unwrap().items.len(), 1);
        upstream.exported_ahead(&item.id, item.cursor).unwrap();
        assert_eq!(upstream.export_cursor().unwrap(), 0);
        assert!(!upstream.export_excluded(first.id.as_bytes()).unwrap());
        assert!(upstream.export_excluded(&item.id).unwrap());
        assert!(!other.export_excluded(&item.id).unwrap());
        let (first_cursor, _) = a.browser_mail_receipt(&scope, &first.id).unwrap().unwrap();
        upstream
            .advance_export(0, first_cursor, first.id.as_bytes())
            .unwrap();
        upstream
            .advance_export(first_cursor, item.cursor, &item.id)
            .unwrap();
        assert!(!upstream.export_excluded(&item.id).unwrap());
    }
}
