//! Optional extension of the opaque conditional offer. Only a responder that
//! explicitly tags its nonce-bound token can receive a tail proposal. The tag
//! merely advertises decoding support; agreement requires both prior stamps.
use super::*;
pub(super) const CAPABILITY: &[u8] = b"MTtail01";
const FRAME: &[u8] = b"MTFI5T";
const LIMIT: usize = MAX_MAILBOXES_PER_EXCHANGE;

pub(super) fn capable(stamp: Option<Stamp>) -> bool {
    stamp.is_some_and(|s| s.starts_with(CAPABILITY))
}
pub(super) struct Offer {
    pub(super) base: Pair,
    ids: Vec<ConversationId>,
}
pub(super) fn encode(offer: &Offer) -> Vec<u8> {
    let mut bytes = FRAME.to_vec();
    bytes.extend_from_slice(&offer.base.0);
    bytes.extend_from_slice(&offer.base.1);
    for id in &offer.ids {
        bytes.extend_from_slice(id.as_bytes());
    }
    bytes
}
pub(super) fn decode(bytes: &[u8]) -> Result<Option<Offer>, IndexedRelayError> {
    let Some(body) = bytes.strip_prefix(FRAME) else {
        return Ok(None);
    };
    if body.len() < 64 || body.len() > 64 + 32 * LIMIT || !body.len().is_multiple_of(32) {
        return Err("invalid inventory tail length".into());
    }
    let base = (
        body[..32].try_into().unwrap(),
        body[32..64].try_into().unwrap(),
    );
    let mut ids = Vec::new();
    for chunk in body[64..].chunks_exact(32) {
        let id = ConversationId::new(chunk.try_into().unwrap());
        if !crate::postoffice::opaque::RelayMailbox::is_federated_id(&id) || ids.contains(&id) {
            return Err("invalid inventory tail key".into());
        }
        ids.push(id);
    }
    Ok(Some(Offer { base, ids }))
}
pub(super) fn agreed(
    local: &Offer,
    remote: &Offer,
) -> Result<Vec<ConversationId>, IndexedRelayError> {
    if local.base != (remote.base.1, remote.base.0) {
        return Err("inventory tail lacks a shared comparison".into());
    }
    let mut ids = local.ids.clone();
    for id in &remote.ids {
        if !ids.contains(id) {
            ids.push(*id);
        }
    }
    ids.sort_by_key(|id| *id.as_bytes());
    Ok(ids)
}
impl IndexedRelayEndpoint {
    pub(super) fn append_offer(
        &self,
        peer: &PublicIdentity,
        current: Option<InventoryCheckpoint>,
    ) -> Result<Option<Offer>, IndexedRelayError> {
        let Some(current) = current else {
            return Ok(None);
        };
        let previous = self
            .conditional
            .peers
            .lock()
            .expect("conditional peer cache")
            .get(&key(peer))
            .and_then(|entry| Some((entry.proof?, entry.checkpoint?)));
        let Some((base, checkpoint)) = previous else {
            return Ok(None);
        };
        if !capable(Some(base.1)) {
            return Ok(None);
        }
        Ok(self
            .office
            .state
            .inventory_append_tail(checkpoint, current, LIMIT)?
            .map(|ids| Offer { base, ids }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mailbox(n: u8) -> ConversationId {
        let mut key = [n; 32];
        key[..4].copy_from_slice(b"MTF3");
        ConversationId::new(key)
    }

    #[test]
    fn tail_frames_bound_raw_ids_and_require_the_same_comparison_on_both_sides() {
        let mut client = Offer {
            base: ([1; 32], [2; 32]),
            ids: vec![mailbox(3), mailbox(1)],
        };
        let mut server = Offer {
            base: ([2; 32], [1; 32]),
            ids: vec![mailbox(1), mailbox(2)],
        };
        let roundtrip = decode(&encode(&client)).unwrap().unwrap();
        assert_eq!(
            agreed(&roundtrip, &server).unwrap(),
            vec![mailbox(1), mailbox(2), mailbox(3)]
        );
        server.base.0 = [4; 32];
        assert!(agreed(&client, &server).is_err());
        client.ids.push(mailbox(1));
        assert!(decode(&encode(&client)).is_err());
        client.ids = vec![ConversationId::new([0; 32])];
        assert!(decode(&encode(&client)).is_err());
        client.ids = (0..=LIMIT as u8).map(mailbox).collect();
        assert!(decode(&encode(&client)).is_err());
        assert!(decode(FRAME).is_err());
        assert!(decode(&decision(1)).unwrap().is_none());
    }
}

#[cfg(test)]
mod fallback_tests {
    use super::super::super::conditional_tests::{pair_fixture, pair_round};
    use super::super::super::tests::{opaque_event, prepare};
    use super::*;

    #[tokio::test]
    async fn delayed_proof_publication_and_diverging_base_require_current_comparison() {
        let pair = pair_fixture();
        pair_round(&pair).await.unwrap();
        let local = pair.local.conditional_snapshot().unwrap().unwrap();
        let remote = pair.remote.conditional_stamp().unwrap();
        let delayed = ProofContext {
            peer: pair.server.public(),
            local: Some(local.0),
            remote,
            checkpoint: Some(local.1),
            subset: None,
        };
        let event = opaque_event(1, &DeviceIdentity::generate(), &DeviceIdentity::generate());
        pair.local
            .office
            .state
            .record(&event, unix_now(), None)
            .unwrap();
        prepare(&pair.local.office);
        // Publish a completed old comparison after an append, as a racing
        // finisher can. The next offer must fence it on the current snapshot.
        pair.local.conditional.remember(&delayed);
        assert!(!pair.local.stamp_matches(delayed.local).unwrap());
        let peer = pair.client.public();
        let mut diverging = pair
            .remote
            .conditional
            .peers
            .lock()
            .unwrap()
            .get(&key(&peer))
            .unwrap()
            .proof
            .unwrap();
        diverging.1[31] ^= 1;
        pair.remote.conditional.put(
            &peer,
            Some(diverging),
            Some(pair.remote.conditional_snapshot().unwrap().unwrap().1),
            None,
        );
        assert_eq!(pair_round(&pair).await.unwrap(), 1);
        prepare(&pair.remote.office);
        assert_eq!(pair_round(&pair).await.unwrap(), 0);
        let after = pair
            .local
            .office
            .state
            .profile()
            .database()
            .successful_write_commits();
        assert_eq!(pair_round(&pair).await.unwrap(), 0);
        assert_eq!(
            after,
            pair.local
                .office
                .state
                .profile()
                .database()
                .successful_write_commits()
        );
    }

    #[tokio::test]
    async fn same_identity_reconnecting_with_an_untagged_v5_stamp_receives_full_inventory() {
        let pair = pair_fixture();
        pair_round(&pair).await.unwrap();
        let event = opaque_event(1, &DeviceIdentity::generate(), &DeviceIdentity::generate());
        pair.local
            .office
            .state
            .record(&event, unix_now(), None)
            .unwrap();
        prepare(&pair.local.office);
        let remote = pair.remote.clone();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let identity = pair.server;
        let expected = identity.public();
        let server = tokio::spawn(async move {
            let mut channel = SecureChannel::accept(listener.accept().await.unwrap().0, &identity)
                .await
                .unwrap();
            assert_eq!(channel.recv().await.unwrap(), REQUEST_V5);
            send_frame(&mut channel, SUPPORTED).await.unwrap();
            let requester = receive_offer(&mut channel).await.unwrap();
            let stamp = Some([7; 32]);
            send_frame(&mut channel, &encode_offer(stamp))
                .await
                .unwrap();
            assert_eq!(decode_decision(&channel.recv().await.unwrap()).unwrap(), 0);
            send_frame(&mut channel, &decision(0)).await.unwrap();
            let proof = ProofContext {
                peer: channel.peer_identity().clone(),
                local: stamp,
                remote: requester,
                checkpoint: None,
                subset: None,
            };
            remote
                .serve_inventory_on(&mut channel, REQUEST_V4, Instant::now(), Some(&proof))
                .await
                .unwrap();
        });
        assert_eq!(
            pair.local
                .sync_with_relay_checked(addr, &pair.client, &expected)
                .await
                .unwrap(),
            1
        );
        server.await.unwrap();
    }
}
