//! Ephemeral device-addressed WebRTC signaling. Direct calls bind the sender to
//! the pinned Noise channel. A directory-introduced route carries an endpoint-
//! signed and sealed signal through an opted-in post office.
mod conference;
pub use conference::{ConferenceGrants, ConferenceHost, ConferenceMode, ConferenceScope};
mod member_media;
pub use member_media::MeetingMediaGrant;
mod relayed;
use crate::discovery::Announce;
use crate::identity::device::PublicIdentity;
pub(in crate::node) use relayed::RelayCallClient;

mod turn;
use super::*;
use crate::discovery::roster::UserId;
use crate::eventlog::{ConversationId, LogError};
use crate::node::session::SessionError;
use crate::node::wire::{frame, unframe};
use crate::transport::SecureChannel;
use serde::{Deserialize, Serialize};
use tokio::net::TcpStream;

const CALL_MAGIC: &[u8] = b"MTCS1";

// Shared-route meetings require listener-bound audio keys. Never negotiate
// the earlier raw-key protocol, even through a member-carried envelope.
const DISTRIBUTED_VOICE: &str = "group-voice-3";

#[derive(Deserialize)]
struct CallScope<'a> {
    kind: &'a str,
    protocol: Option<&'a str>,
    group: Option<&'a str>,
    meeting: Option<&'a str>,
}

/// The wire form: an opaque application payload (the app's JSON — call id, kind, SDP). The
/// node checks group scope when applying personal admission and never persists the payload. Uses the shared magic-frame helper ([`crate::node::wire`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CallSignal {
    pub payload: Vec<u8>,
}

impl CallSignal {
    pub fn encode(&self) -> Vec<u8> {
        frame(CALL_MAGIC, self)
    }

    pub fn decode(bytes: &[u8]) -> Option<Self> {
        unframe(CALL_MAGIC, bytes)
    }
}

/// A received call signal, surfaced live to the app. `from` is the AUTHENTICATED sender
/// device authenticated by the direct channel or endpoint signature.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReceivedCallSignal {
    pub from: UserId,
    pub payload: Vec<u8>,
}

impl Node {
    /// A local quality observation with the conservative default upload target.
    pub fn report_call_pressure(&self, congested: bool) {
        self.bulk_upload.report(congested);
    }

    /// Apply an expiring desktop upload target in KiB/s. No raw media
    /// statistics or call identifiers leave the media owner.
    pub fn set_call_upload_limit(&self, kib: Option<u32>) {
        self.bulk_upload.set_limit(kib);
    }

    /// Resolve an authenticated device to an accepted account in one exact group.
    /// Unpublished or stale checkpoints never grant meeting access.
    pub fn group_voice_member(
        &self,
        group: ConversationId,
        device_id: &str,
    ) -> Result<Option<String>, NodeError> {
        Ok(self
            .accepted_voice_device(group, device_id)?
            .and_then(|proof| proof.account_id()))
    }

    fn accepted_voice_device(
        &self,
        group: ConversationId,
        device_id: &str,
    ) -> Result<Option<Announce>, NodeError> {
        use super::account_group::AccountGroupRole;

        let own = self.own_group_proof();
        let log = self.log.lock().expect("log lock not poisoned");
        let projection = match self.account_group_projection_with_log(&log, group) {
            Ok(projection) => projection,
            Err(LogError::StaleCursor) => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        drop(log);
        let proof = if device_id == self.user_id() {
            own.clone()
        } else {
            let live = {
                let roster = self.roster.lock().expect("roster lock not poisoned");
                roster.get(device_id).map(|peer| {
                    (
                        peer.public.clone(),
                        roster.announcement(&peer.public).cloned(),
                    )
                })
            };
            let public = live.as_ref().map(|(public, _)| public);
            let Some(proof) = self
                .historical_identity_proof(device_id)
                .filter(|proof| public.is_none_or(|public| *public == proof.public()))
                .or_else(|| live.as_ref().and_then(|(_, proof)| proof.clone()))
                .or_else(|| {
                    // The signed group grant can identify a participant that this
                    // device has never discovered across the site boundary.
                    projection
                        .authority
                        .accepted_device_proof(device_id)
                        .cloned()
                })
                .filter(|proof| public.is_none_or(|public| *public == proof.public()))
                .filter(|proof| !proof.post_office && self.known_account_allowed(&proof.public()))
            else {
                return Ok(None);
            };
            proof
        };
        if proof.account_id().is_none() || !proof.verify() {
            return Ok(None);
        }
        let accepted = |proof: &crate::discovery::Announce| {
            Self::public_account_group_source(group, &projection, &proof.public(), proof)
                .is_some_and(|source| {
                    matches!(
                        source.role,
                        AccountGroupRole::Owner | AccountGroupRole::Member
                    )
                })
        };
        Ok((accepted(&own) && accepted(&proof)).then_some(proof))
    }

    /// Send to one exact device via a direct channel or fresh post-office introduction.
    pub async fn send_call_signal(
        &self,
        target_user_id: &str,
        payload: &[u8],
    ) -> Result<(), NodeError> {
        self.send_call_signal_if(target_user_id, payload, |commit| commit())
            .await
    }

    /// Authorize frame encryption after dial and policy waits, before any payload write.
    pub async fn send_call_signal_if(
        &self,
        target_user_id: &str,
        payload: &[u8],
        mut authorize: impl FnMut(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError>
        + Send,
    ) -> Result<(), NodeError> {
        let directory = self
            .bridge_generation
            .load(std::sync::atomic::Ordering::Acquire);
        authorize(&mut || Ok(()))?;
        let peer = self
            .routing_peer(target_user_id)
            .ok_or_else(|| NodeError::UnknownPeer(target_user_id.to_string()))?;
        if self.personal_contacts_only()
            && serde_json::from_slice::<CallScope<'_>>(payload)
                .is_ok_and(|scope| scope.protocol.is_none() && scope.kind == "offer")
        {
            self.initiate_device_locally_if(&peer.public, &mut authorize)
                .await?;
        }
        if payload.starts_with(relayed::VIEW_PREFIX)
            && (relayed::RelayScope::parse(payload).is_none()
                || !self.certified_sibling(&peer.public)
                || peer.public == self.identity.public())
        {
            return Err(NodeError::Authorization("Linked device required".into()));
        }
        if !self.known_account_allowed(&peer.public) {
            return Err(NodeError::Session(SessionError::Transport(
                crate::transport::TransportError::AdmissionDenied,
            )));
        }
        let direct = peer.has_direct_route() || peer.routes.is_empty();
        let relay =
            relayed::RelayScope::parse(payload).filter(|_| self.has_relay_call_route(&peer));
        if !direct {
            return if let Some(scope) = relay {
                self.send_relay_call(&peer, payload, directory, scope, &mut authorize)
                    .await
            } else {
                Err(NodeError::CallRouteUnavailable)
            };
        }
        let dial = self.privacy_dial_interactive(peer.addr, &peer.public);
        let channel = if let Some(scope) = relay {
            // A departed LAN route cannot consume the entire ringing window.
            match tokio::time::timeout(std::time::Duration::from_secs(2), dial).await {
                Err(_) => {
                    return self
                        .send_relay_call(&peer, payload, directory, scope, &mut authorize)
                        .await;
                }
                Ok(Err(crate::transport::TransportError::Io(error))) if unreachable(&error) => {
                    return self
                        .send_relay_call(&peer, payload, directory, scope, &mut authorize)
                        .await;
                }
                Ok(result) => result,
            }
        } else {
            dial.await
        };
        let mut channel = channel
            .map_err(SessionError::Transport)
            .map_err(NodeError::Session)?;
        if payload.starts_with(relayed::VIEW_PREFIX)
            && !self.call_sender_allowed(
                channel.peer_identity(),
                channel.peer_announcement(),
                payload,
            )
        {
            return Err(NodeError::Authorization("Linked device required".into()));
        }
        let frame = CallSignal {
            payload: payload.to_vec(),
        }
        .encode();
        channel
            .send_if(&frame, |commit| authorized_write(&mut authorize, commit))
            .await
            .map_err(SessionError::Transport)
            .map_err(NodeError::Session)?;
        Ok(())
    }

    pub(super) fn call_privacy_allowed(
        &self,
        channel: &SecureChannel<TcpStream>,
        signal: &CallSignal,
    ) -> bool {
        self.call_sender_allowed(
            channel.peer_identity(),
            channel.peer_announcement(),
            &signal.payload,
        )
    }

    fn call_sender_allowed(
        &self,
        sender: &PublicIdentity,
        proof: Option<&Announce>,
        payload: &[u8],
    ) -> bool {
        if payload.starts_with(relayed::VIEW_PREFIX) {
            return relayed::RelayScope::parse(payload)
                .is_some_and(|scope| scope.admits(self, sender, proof));
        }
        if self.personal_peer_allowed(sender, proof) {
            return true;
        }
        let Ok(scope) = serde_json::from_slice::<CallScope<'_>>(payload) else {
            return false;
        };
        let mut id = [0; 32];
        matches!(scope.protocol, Some("group-voice-1" | DISTRIBUTED_VOICE))
            && scope
                .group
                .is_some_and(|group| hex::decode_to_slice(group, &mut id).is_ok())
            && self
                .group_voice_member(ConversationId::new(id), &sender.user_id())
                .is_ok_and(|member| member.is_some())
    }

    /// Surface an inbound, already-decoded call-signal to the app, binding its sender to the
    /// channel's cryptographically-authenticated identity. Non-persisted; best-effort (a
    /// dropped legacy receiver means no app is listening). Bounded production
    /// inbox pressure is an explicit admission failure, never an unbounded queue.
    pub(in crate::node) fn serve_call_signal(
        &self,
        channel: &SecureChannel<TcpStream>,
        signal: CallSignal,
    ) -> Result<(), SessionError> {
        let from = channel.peer_identity().user_id();
        self.call_signal_incoming
            .send(ReceivedCallSignal {
                from,
                payload: signal.payload,
            })
            .map_err(|_| SessionError::Transport(crate::transport::TransportError::AdmissionDenied))
    }
}

fn unreachable(error: &std::io::Error) -> bool {
    matches!(
        error.kind(),
        std::io::ErrorKind::TimedOut
            | std::io::ErrorKind::ConnectionRefused
            | std::io::ErrorKind::NetworkUnreachable
            | std::io::ErrorKind::HostUnreachable
            | std::io::ErrorKind::AddrNotAvailable
    )
}

fn authorized_write(
    authorize: &mut impl FnMut(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError>,
    commit: &mut dyn FnMut() -> Result<(), crate::transport::TransportError>,
) -> Result<(), crate::transport::TransportError> {
    authorize(&mut || {
        commit()
            .map_err(SessionError::Transport)
            .map_err(NodeError::Session)
    })
    .map_err(|e| match e {
        NodeError::Session(SessionError::Transport(e)) => e,
        _ => crate::transport::TransportError::AdmissionDenied,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn call_signal_round_trips() {
        let sig = CallSignal {
            payload: b"{\"kind\":\"offer\",\"sdp\":\"v=0...\"}".to_vec(),
        };
        assert_eq!(CallSignal::decode(&sig.encode()), Some(sig));
    }

    #[test]
    fn a_non_call_frame_does_not_decode() {
        // Bytes without the magic (e.g. a pairing or sync frame) must not decode as a signal.
        assert!(CallSignal::decode(b"not a call frame").is_none());
        assert!(CallSignal::decode(&[0u8, 1, 2, 3, 4, 5]).is_none());
    }

    #[test]
    fn an_oversized_frame_is_rejected_before_decode() {
        let mut huge = CALL_MAGIC.to_vec();
        huge.resize(crate::node::wire::MAX_WIRE_FRAME + 1, 0);
        assert!(CallSignal::decode(&huge).is_none());
    }
}
