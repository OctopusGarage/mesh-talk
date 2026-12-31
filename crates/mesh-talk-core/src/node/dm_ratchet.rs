//! The DM ratchet service: per-peer session establishment + encrypt/decrypt with
//! durable session persistence. Bootstrap is deterministic — the shared root secret
//! is the identity-key DH; the first sender is the initiator (`init_alice`), the
//! receiver bootstraps (`init_bob`); simultaneous init is resolved by a user-id
//! tie-break. The wire payload frames the ratchet header + ciphertext.

use crate::eventlog::{ConversationId, EventId, LogError};
use crate::identity::device::{DeviceIdentity, PublicIdentity};
use crate::node::ratchet_sessions::RatchetSessions;
use crate::ratchet::{Header, init_alice};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::time::Duration;
use tokio::time::Instant;

/// Derive the shared root secret from the two identities' X25519 keys (symmetric).
fn shared_root(me: &DeviceIdentity, peer: &PublicIdentity) -> Result<[u8; 32], LogError> {
    let mut out = [0; 32];
    me.foundation_identity()
        .derive_peer_key(&peer.x25519_pub, None, b"MeshTalk-DM-Root", &mut out)
        .map_err(|_| LogError::Serialization("invalid ratchet peer key".into()))?;
    Ok(out)
}

/// Frame a header + ciphertext into one wire blob: `u16-BE header_len ‖ header ‖ ct`.
fn frame(header: &Header, ct: &[u8]) -> Vec<u8> {
    let h = header.encode();
    let mut out = Vec::with_capacity(2 + h.len() + ct.len());
    out.extend_from_slice(&(h.len() as u16).to_be_bytes());
    out.extend_from_slice(&h);
    out.extend_from_slice(ct);
    out
}

fn unframe(wire: &[u8]) -> Option<(Header, &[u8])> {
    if wire.len() < 2 {
        return None;
    }
    let hlen = u16::from_be_bytes([wire[0], wire[1]]) as usize;
    if wire.len() < 2 + hlen {
        return None;
    }
    let header = Header::decode(&wire[2..2 + hlen])?;
    Some((header, &wire[2 + hlen..]))
}

/// Owns the durable session store + this node's identity; manages per-peer ratchets.
pub struct DmRatchet {
    sessions: RatchetSessions,
    deferred: VecDeque<DeferredReceive>,
}

// Match the receive selector's eight hot pages of 128 IDs. Only a failed
// open of an immutable retained event earns a hint. No payload, permission,
// session secret or durable completion is retained here.
const DEFERRED_PEERS: usize = 8;
const DEFERRED_IDS: usize = 128;
const RECEIVE_RECHECK: Duration = Duration::from_secs(30 * 60);

struct DeferredReceive {
    conversation: ConversationId,
    peer: PublicIdentity,
    sibling: bool,
    retry_at: Instant,
    ids: VecDeque<EventId>,
}

/// Secret transition intended only for encrypted local transaction journals.
#[derive(Serialize, Deserialize)]
pub(crate) struct PreparedRatchet {
    pub(crate) peer: String,
    pub(crate) state: Vec<u8>,
    previous: Option<Vec<u8>>,
}

const SENT_COPY_PREFIX: &str = "sent-copy/";

pub(super) fn sent_copy_key(peer: &PublicIdentity) -> String {
    format!("{SENT_COPY_PREFIX}{}", peer.user_id())
}

impl DmRatchet {
    pub fn new(sessions: RatchetSessions) -> Self {
        Self {
            sessions,
            deferred: VecDeque::new(),
        }
    }

    // Called with the same guard that observed both unsuccessful attempts.
    pub(super) fn defer_receive(
        &mut self,
        conversation: ConversationId,
        id: EventId,
        peer: &PublicIdentity,
        sibling: bool,
    ) {
        let now = Instant::now();
        self.deferred.retain(|page| {
            page.retry_at > now
                && (page.conversation != conversation
                    || (page.peer == *peer && page.sibling == sibling))
        });
        let page = match self
            .deferred
            .iter_mut()
            .find(|page| page.conversation == conversation)
        {
            Some(page) => page,
            None => {
                if self.deferred.len() == DEFERRED_PEERS {
                    self.deferred.pop_front();
                }
                self.deferred.push_back(DeferredReceive {
                    conversation,
                    peer: peer.clone(),
                    sibling,
                    retry_at: now + RECEIVE_RECHECK,
                    ids: VecDeque::new(),
                });
                self.deferred.back_mut().expect("just inserted")
            }
        };
        if !page.ids.contains(&id) {
            if page.ids.len() == DEFERRED_IDS {
                page.ids.pop_front();
            }
            page.ids.push_back(id);
        }
    }

    pub(super) fn deferred_receive(
        &self,
        conversation: ConversationId,
        id: EventId,
    ) -> Option<(PublicIdentity, bool)> {
        let page = self
            .deferred
            .iter()
            .find(|page| page.conversation == conversation)?;
        (page.retry_at > Instant::now() && page.ids.contains(&id))
            .then(|| (page.peer.clone(), page.sibling))
    }

    /// Encrypt `plaintext` to `peer`. Establishes the session (as initiator) on first
    /// use. Returns the wire blob (header + ciphertext). Persists the advanced session.
    pub fn encrypt(
        &mut self,
        me: &DeviceIdentity,
        peer: &PublicIdentity,
        plaintext: &[u8],
    ) -> Result<Vec<u8>, LogError> {
        let (wire, prepared) = self.prepare_encrypt(me, peer, plaintext)?;
        self.commit_prepared(&prepared)?;
        Ok(wire)
    }

    pub(crate) fn prepare_encrypt(
        &self,
        me: &DeviceIdentity,
        peer: &PublicIdentity,
        plaintext: &[u8],
    ) -> Result<(Vec<u8>, PreparedRatchet), LogError> {
        let peer_id = peer.user_id();
        let mut state = match self.sessions.get(&peer_id) {
            Some(s) => s,
            None => init_alice(&shared_root(me, peer)?, &peer.x25519_pub),
        };
        let (header, ct) = state
            .ratchet_encrypt(plaintext)
            .map_err(|_| LogError::Serialization("ratchet encrypt".into()))?;
        Ok((frame(&header, &ct), self.prepared(peer_id, &state)))
    }

    /// Decrypt a wire blob from `peer`. Bootstraps as responder on first contact;
    /// resolves a simultaneous-init race by a user-id tie-break. Persists the session.
    pub fn decrypt(
        &mut self,
        me: &DeviceIdentity,
        peer: &PublicIdentity,
        wire: &[u8],
    ) -> Result<Vec<u8>, LogError> {
        let (plain, prepared) = self.prepare_decrypt(me, peer, wire)?;
        self.commit_prepared(&prepared)?;
        Ok(plain)
    }

    pub(crate) fn prepare_decrypt(
        &self,
        me: &DeviceIdentity,
        peer: &PublicIdentity,
        wire: &[u8],
    ) -> Result<(Vec<u8>, PreparedRatchet), LogError> {
        let (header, ct) =
            unframe(wire).ok_or_else(|| LogError::Serialization("bad wire".into()))?;
        let peer_id = peer.user_id();

        let mut state = match self.sessions.get(&peer_id) {
            Some(s) => s,
            None => me
                .foundation_identity()
                .init_ratchet_responder(&shared_root(me, peer)?),
        };
        let established_receiving_chain = state.has_receiving_chain();
        match state.ratchet_decrypt(&header, ct) {
            Ok(pt) => Ok((pt, self.prepared(peer_id, &state))),
            Err(_) => {
                // Possible simultaneous init: we set up as initiator, but the peer's
                // message expects us to be the responder. Tie-break: the LOWER user-id
                // is the canonical initiator. If the PEER is canonical-initiator, drop
                // our initial sending session, re-bootstrap as responder, and retry
                // once. An established receiving chain must never be reset by an
                // old ciphertext that still authenticates against fresh bootstrap.
                if !established_receiving_chain && peer_id < me.public().user_id() {
                    let mut fresh = me
                        .foundation_identity()
                        .init_ratchet_responder(&shared_root(me, peer)?);
                    let pt = fresh
                        .ratchet_decrypt(&header, ct)
                        .map_err(|_| LogError::Serialization("ratchet decrypt".into()))?;
                    Ok((pt, self.prepared(peer_id, &fresh)))
                } else {
                    Err(LogError::Serialization("ratchet decrypt".into()))
                }
            }
        }
    }

    // Only after normal decryption failed for a certified sibling. A phone
    // sends history without reading our outbound chain. Preserve that chain
    // and never bootstrap over a receive state, even on authenticated replay.
    pub(super) fn prepare_crossed_copy(
        &self,
        me: &DeviceIdentity,
        peer: &PublicIdentity,
        wire: &[u8],
    ) -> Result<(Vec<u8>, PreparedRatchet), LogError> {
        let denied = || LogError::Serialization("invalid crossed sent copy".into());
        let key = sent_copy_key(peer);
        let (header, ct) = unframe(wire).ok_or_else(denied)?;
        let mut state = match self.sessions.get(&key) {
            Some(state) => state,
            None => {
                let id = peer.user_id();
                if id <= me.public().user_id()
                    || self
                        .sessions
                        .get(&id)
                        .is_none_or(|s| s.has_receiving_chain())
                {
                    return Err(denied());
                }
                me.foundation_identity()
                    .init_ratchet_responder(&shared_root(me, peer)?)
            }
        };
        let plain = state.ratchet_decrypt(&header, ct).map_err(|_| denied())?;
        Ok((plain, self.prepared(key, &state)))
    }

    fn prepared(&self, peer: String, state: &crate::ratchet::RatchetState) -> PreparedRatchet {
        let previous = self.sessions.get(&peer).map(|s| s.serialize());
        PreparedRatchet {
            peer,
            state: state.serialize(),
            previous,
        }
    }

    pub(crate) fn commit_prepared(&mut self, prepared: &PreparedRatchet) -> Result<(), LogError> {
        let state = crate::ratchet::RatchetState::deserialize(&prepared.state)
            .ok_or_else(|| LogError::Serialization("invalid prepared ratchet".into()))?;
        let current = self.sessions.get(&prepared.peer).map(|s| s.serialize());
        if current.as_deref() == Some(prepared.state.as_slice()) {
            return self.sessions.sync();
        }
        if current != prepared.previous {
            return Err(LogError::Serialization("stale prepared ratchet".into()));
        }
        self.sessions.put_durable(&prepared.peer, &state)?;
        // Both chains can unblock the next receive. Publish invalidation under
        // the session guard, including commits recovered from a journal.
        let peer = prepared
            .peer
            .strip_prefix(SENT_COPY_PREFIX)
            .unwrap_or(&prepared.peer);
        self.deferred.retain(|page| page.peer.user_id() != peer);
        Ok(())
    }

    pub fn has_session(&self, peer: &PublicIdentity) -> bool {
        self.sessions.has(&peer.user_id())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::identity::device::DeviceIdentity;

    fn manager(dir: &std::path::Path, name: &str) -> DmRatchet {
        DmRatchet::new(RatchetSessions::open(&dir.join(name), "pw").unwrap())
    }

    #[tokio::test(start_paused = true)]
    async fn deferred_receive_is_bounded_expires_and_follows_only_its_peer() {
        let dir = tempfile::tempdir().unwrap();
        let local = DeviceIdentity::generate();
        let peer = DeviceIdentity::generate().public();
        let other = DeviceIdentity::generate().public();
        let mut sessions = manager(dir.path(), "local");
        let conv = ConversationId::new([0; 32]);
        let id = |n| EventId::new([n; 32]);
        for index in 0..=DEFERRED_IDS {
            sessions.defer_receive(conv, id(index as u8), &peer, false);
        }
        assert!(sessions.deferred_receive(conv, id(0)).is_none());
        assert_eq!(
            sessions.deferred_receive(conv, id(1)),
            Some((peer.clone(), false))
        );
        sessions.encrypt(&local, &other, b"unrelated").unwrap();
        tokio::time::advance(RECEIVE_RECHECK - Duration::from_secs(1)).await;
        assert!(sessions.deferred_receive(conv, id(1)).is_some());
        sessions.defer_receive(conv, id(1), &peer, false);
        tokio::time::advance(Duration::from_secs(1)).await;
        assert!(sessions.deferred_receive(conv, id(1)).is_none());
        sessions.defer_receive(conv, id(1), &peer, false);
        sessions.defer_receive(conv, id(2), &peer, true);
        assert!(sessions.deferred_receive(conv, id(1)).is_none());
        assert_eq!(
            sessions.deferred_receive(conv, id(2)),
            Some((peer.clone(), true))
        );
        for index in 1..=DEFERRED_PEERS {
            sessions.defer_receive(ConversationId::new([index as u8; 32]), id(1), &other, false);
        }
        assert_eq!(sessions.deferred.len(), DEFERRED_PEERS);
        assert!(sessions.deferred_receive(conv, id(2)).is_none());
        drop(sessions);
        assert!(manager(dir.path(), "local").deferred.is_empty());
    }

    #[test]
    fn crossed_phone_copy_keeps_outbound_and_rejects_replay_after_restart() {
        let dir = tempfile::tempdir().unwrap();
        let mut pair = [DeviceIdentity::generate(), DeviceIdentity::generate()];
        pair.sort_by_key(|d| d.public().user_id());
        let [pc, phone] = pair;
        let mut desktop = manager(dir.path(), "desktop");
        let mut mobile = manager(dir.path(), "phone");
        let sent = desktop.encrypt(&pc, &phone.public(), b"existing").unwrap();
        let copy = mobile.encrypt(&phone, &pc.public(), b"first").unwrap();
        assert!(
            desktop
                .prepare_decrypt(&pc, &phone.public(), &copy)
                .is_err()
        );
        let mut forged = copy.clone();
        *forged.last_mut().unwrap() ^= 1;
        assert!(
            desktop
                .prepare_crossed_copy(&pc, &phone.public(), &forged)
                .is_err()
        );
        let (plain, prepared) = desktop
            .prepare_crossed_copy(&pc, &phone.public(), &copy)
            .unwrap();
        assert_eq!(plain, b"first");
        let conv = super::super::conversation::dm_conversation_id(&pc.public(), &phone.public());
        let id = EventId::new([1; 32]);
        desktop.defer_receive(conv, id, &phone.public(), true);
        assert!(desktop.deferred_receive(conv, id).is_some());
        desktop.commit_prepared(&prepared).unwrap();
        assert!(desktop.deferred_receive(conv, id).is_none());
        drop(desktop);
        let mut desktop = manager(dir.path(), "desktop");
        assert!(
            desktop
                .prepare_crossed_copy(&pc, &phone.public(), &copy)
                .is_err()
        );
        let next = mobile.encrypt(&phone, &pc.public(), b"second").unwrap();
        assert_eq!(
            desktop
                .prepare_crossed_copy(&pc, &phone.public(), &next)
                .unwrap()
                .0,
            b"second"
        );
        let mut reader = manager(dir.path(), "reader");
        assert_eq!(
            reader.decrypt(&phone, &pc.public(), &sent).unwrap(),
            b"existing"
        );
        let later = desktop.encrypt(&pc, &phone.public(), b"later").unwrap();
        assert_eq!(
            reader.decrypt(&phone, &pc.public(), &later).unwrap(),
            b"later"
        );
        let mut established = manager(dir.path(), "established");
        established.decrypt(&pc, &phone.public(), &copy).unwrap();
        assert!(
            established
                .prepare_crossed_copy(&pc, &phone.public(), &copy)
                .is_err()
        );
    }

    #[test]
    fn bootstrap_root_preserves_profile_and_rejects_invalid_peer() {
        let secret =
            hex::decode("77076d0a7318a57d3c16c17251b26645df4c2f87ebc0992ab177fba51db92c2a")
                .unwrap();
        let me = DeviceIdentity::from_secret_bytes([0; 32], secret.try_into().unwrap());
        let mut peer = me.public();
        peer.x25519_pub =
            hex::decode("de9edb7d7b7dc1b4d35b61c2ece435373f8343c85b78674dadfc7e146f882b4f")
                .unwrap()
                .try_into()
                .unwrap();
        assert_eq!(
            hex::encode(shared_root(&me, &peer).unwrap()),
            "c9221ce5ad84e4382e702935bbe63c475619065eeb9115e71be22af35937ea01"
        );
        peer.x25519_pub = [0; 32];
        assert!(shared_root(&me, &peer).is_err());
    }

    #[test]
    fn two_parties_exchange_and_persist() {
        let dir = tempfile::tempdir().unwrap();
        let alice = DeviceIdentity::generate();
        let bob = DeviceIdentity::generate();
        let mut am = manager(dir.path(), "a.sess");
        let mut bm = manager(dir.path(), "b.sess");

        let w1 = am.encrypt(&alice, &bob.public(), b"hi bob").unwrap();
        assert_eq!(bm.decrypt(&bob, &alice.public(), &w1).unwrap(), b"hi bob");
        let w2 = bm.encrypt(&bob, &alice.public(), b"hi alice").unwrap();
        assert_eq!(am.decrypt(&alice, &bob.public(), &w2).unwrap(), b"hi alice");

        // Reload both managers from disk; the session continues.
        let mut am2 = manager(dir.path(), "a.sess");
        let w3 = am2.encrypt(&alice, &bob.public(), b"still works").unwrap();
        assert_eq!(
            bm.decrypt(&bob, &alice.public(), &w3).unwrap(),
            b"still works"
        );
    }

    #[test]
    fn prepared_transitions_leave_sessions_unchanged_until_commit() {
        let dir = tempfile::tempdir().unwrap();
        let alice = DeviceIdentity::generate();
        let bob = DeviceIdentity::generate();
        let mut am = manager(dir.path(), "a.sess");
        let mut bm = manager(dir.path(), "b.sess");
        let before = std::fs::read(dir.path().join("a.sess")).unwrap();
        let (wire, prepared) = am
            .prepare_encrypt(&alice, &bob.public(), b"prepared")
            .unwrap();
        assert!(!am.has_session(&bob.public()));
        assert_eq!(std::fs::read(dir.path().join("a.sess")).unwrap(), before);
        let (plain, received) = bm.prepare_decrypt(&bob, &alice.public(), &wire).unwrap();
        assert_eq!(plain, b"prepared");
        assert!(!bm.has_session(&alice.public()));
        assert!(!manager(dir.path(), "a.sess").has_session(&bob.public()));
        assert!(!manager(dir.path(), "b.sess").has_session(&alice.public()));
        am.commit_prepared(&prepared).unwrap();
        bm.commit_prepared(&received).unwrap();
        am.commit_prepared(&prepared).unwrap();
        let mut am = manager(dir.path(), "a.sess");
        am.commit_prepared(&prepared).unwrap();
        let reply = bm.encrypt(&bob, &alice.public(), b"reply").unwrap();
        assert_eq!(am.decrypt(&alice, &bob.public(), &reply).unwrap(), b"reply");
        assert!(am.commit_prepared(&prepared).is_err());
        let before_disk = std::fs::read(dir.path().join("a.sess")).unwrap();
        let before_live = am
            .sessions
            .get(&bob.public().user_id())
            .unwrap()
            .serialize();
        am.prepare_encrypt(&alice, &bob.public(), b"uncommitted")
            .unwrap();
        assert_eq!(
            std::fs::read(dir.path().join("a.sess")).unwrap(),
            before_disk
        );
        assert_eq!(
            am.sessions
                .get(&bob.public().user_id())
                .unwrap()
                .serialize(),
            before_live
        );
        let (_, mut bad) = am.prepare_encrypt(&alice, &bob.public(), b"bad").unwrap();
        let before = am
            .sessions
            .get(&bob.public().user_id())
            .unwrap()
            .serialize();
        bad.state = vec![255; 3];
        assert!(am.commit_prepared(&bad).is_err());
        assert_eq!(
            am.sessions
                .get(&bob.public().user_id())
                .unwrap()
                .serialize(),
            before
        );
    }

    #[test]
    fn out_of_order_delivery_opens() {
        let dir = tempfile::tempdir().unwrap();
        let alice = DeviceIdentity::generate();
        let bob = DeviceIdentity::generate();
        let mut am = manager(dir.path(), "a.sess");
        let mut bm = manager(dir.path(), "b.sess");
        let w0 = am.encrypt(&alice, &bob.public(), b"m0").unwrap();
        let w1 = am.encrypt(&alice, &bob.public(), b"m1").unwrap();
        let w2 = am.encrypt(&alice, &bob.public(), b"m2").unwrap();
        assert_eq!(bm.decrypt(&bob, &alice.public(), &w2).unwrap(), b"m2");
        assert_eq!(bm.decrypt(&bob, &alice.public(), &w0).unwrap(), b"m0");
        assert_eq!(bm.decrypt(&bob, &alice.public(), &w1).unwrap(), b"m1");
    }

    #[test]
    fn prepared_receive_replay_preserves_buffered_skipped_keys() {
        let dir = tempfile::tempdir().unwrap();
        let alice = DeviceIdentity::generate();
        let bob = DeviceIdentity::generate();
        let mut am = manager(dir.path(), "a.sess");
        let mut bm = manager(dir.path(), "b.sess");
        let first = am.encrypt(&alice, &bob.public(), b"first").unwrap();
        let later = am.encrypt(&alice, &bob.public(), b"later").unwrap();
        let (plain, prepared) = bm.prepare_decrypt(&bob, &alice.public(), &later).unwrap();
        assert_eq!(plain, b"later");
        bm.commit_prepared(&prepared).unwrap();
        drop(bm);
        let mut bm = manager(dir.path(), "b.sess");
        bm.commit_prepared(&prepared).unwrap();
        assert_eq!(bm.decrypt(&bob, &alice.public(), &first).unwrap(), b"first");
    }

    #[test]
    fn simultaneous_init_is_resolved_by_tie_break() {
        // Both sides send first (each becomes initiator), then each receives the
        // other's first message. The tie-break re-bootstraps the higher-id side as
        // responder so at least the canonical-initiator's messages open.
        let dir = tempfile::tempdir().unwrap();
        let alice = DeviceIdentity::generate();
        let bob = DeviceIdentity::generate();
        let mut am = manager(dir.path(), "a.sess");
        let mut bm = manager(dir.path(), "b.sess");
        let wa = am.encrypt(&alice, &bob.public(), b"from-a").unwrap();
        let wb = bm.encrypt(&bob, &alice.public(), b"from-b").unwrap();
        // Identify the canonical initiator (lower user-id) and assert its message opens
        // on the other side after the tie-break.
        if alice.public().user_id() < bob.public().user_id() {
            assert_eq!(bm.decrypt(&bob, &alice.public(), &wa).unwrap(), b"from-a");
        } else {
            assert_eq!(am.decrypt(&alice, &bob.public(), &wb).unwrap(), b"from-b");
        }
    }

    #[test]
    fn replayed_initial_message_cannot_reset_established_responder() {
        let dir = tempfile::tempdir().unwrap();
        let first = DeviceIdentity::generate();
        let second = DeviceIdentity::generate();
        let (alice, bob) = if first.user_id() < second.user_id() {
            (first, second)
        } else {
            (second, first)
        };
        let mut am = manager(dir.path(), "a.sess");
        let mut bm = manager(dir.path(), "b.sess");
        let w1 = am.encrypt(&alice, &bob.public(), b"first").unwrap();
        assert_eq!(bm.decrypt(&bob, &alice.public(), &w1).unwrap(), b"first");
        let w2 = bm.encrypt(&bob, &alice.public(), b"reply").unwrap();
        assert_eq!(am.decrypt(&alice, &bob.public(), &w2).unwrap(), b"reply");
        let w3 = am.encrypt(&alice, &bob.public(), b"third").unwrap();
        assert_eq!(bm.decrypt(&bob, &alice.public(), &w3).unwrap(), b"third");
        let w4 = bm.encrypt(&bob, &alice.public(), b"fourth").unwrap();
        assert_eq!(am.decrypt(&alice, &bob.public(), &w4).unwrap(), b"fourth");
        drop(am);
        drop(bm);
        let mut am = manager(dir.path(), "a.sess");
        let mut bm = manager(dir.path(), "b.sess");
        let before = std::fs::read(dir.path().join("b.sess")).unwrap();
        let before_live = bm.sessions.get(&alice.user_id()).unwrap().serialize();
        let replay = bm.decrypt(&bob, &alice.public(), &w1);
        let unchanged = std::fs::read(dir.path().join("b.sess")).unwrap() == before;
        assert!(
            bm.sessions.get(&alice.user_id()).unwrap().serialize() == before_live,
            "replay changed the live responder state"
        );
        let next = bm.encrypt(&bob, &alice.public(), b"after replay").unwrap();
        let continued = am.decrypt(&alice, &bob.public(), &next);
        assert!(
            replay.is_err(),
            "established session accepted initial replay"
        );
        assert!(unchanged, "replay changed the durable responder state");
        assert_eq!(continued.unwrap(), b"after replay");
    }
}
