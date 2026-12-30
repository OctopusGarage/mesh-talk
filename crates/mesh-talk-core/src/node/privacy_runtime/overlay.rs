//! Host-supplied, one-shot overlay streams. Never learn the bridge address,
//! place the stream in a LAN pool, or equate overlay membership with authority.
use super::{Arc, Node, Ordering, PublicIdentity, SecureChannel, TcpStream, TransportError, io};
use crate::eventlog::{ConversationId, EventId};
use crate::node::{
    NodeError,
    conversation::dm_conversation_id,
    route_timing,
    session::{self, Served, SessionError},
};
use tokio::time::timeout;

mod routing;
pub(in crate::node) use routing::Directory;
pub use routing::MessageRoute;
#[cfg(any(test, feature = "embedded-tailscale"))]
pub use routing::tailscale::{
    EmbeddedNode as EmbeddedTailscale, PathProbe as TailscalePathProbe, Status as TailscaleStatus,
    TailscaleManager, TailscalePin,
};

#[cfg(test)]
mod tests;

type Channel = SecureChannel<TcpStream>;

/// One bounded reconciliation turn. Only Complete indicates convergence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OverlaySync {
    Complete,
    More,
    Limited,
}

/// A committed, device-addressed message and its remote storage evidence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OverlayMessage {
    pub id: EventId,
    pub remote_stored: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Purpose {
    Serve,
    Sync,
    SendDm,
}

impl Node {
    async fn overlay_channel(
        &self,
        stream: TcpStream,
        expected: &PublicIdentity,
        purpose: Purpose,
    ) -> Result<Channel, TransportError> {
        let incoming = purpose == Purpose::Serve;
        let authenticate = async {
            let mut permits = if incoming {
                self.sessions.inbound().await?
            } else {
                self.sessions.outbound().await?
            };
            permits.push(self.sessions.peer_socket(expected, false)?);
            stream.set_nodelay(true)?;
            let policy = self.privacy.gate.read().await;
            // A route-free peer needs signed account presence so that
            // ordinary reception can resolve its historical author.
            let own = self.own_presence().ok_or(TransportError::AdmissionDenied)?;
            let transitions = self.own_account_transitions();
            let announcement = self
                .roster
                .lock()
                .expect("roster")
                .announcement(expected)
                .cloned();
            if expected == &self.identity.public()
                || announcement.as_ref().is_some_and(|a| a.post_office)
            {
                return Err(TransportError::AdmissionDenied);
            }
            // Keep outbound disclosure at least as strict as a normal dial.
            if !incoming
                && !self.account_allowed(expected, announcement.as_ref())
                && !self.group_member(expected).map_err(io::Error::other)?
                && !self.group_departure_peer(expected)
            {
                return Err(TransportError::AdmissionDenied);
            }
            let permitted = |peer: &crate::transport::VerifiedPeer| {
                peer.public_identity() == expected
                    && peer.announcement().is_some_and(|a| {
                        !a.post_office && a.account_id().is_some() && a.valid_presence()
                    })
                    && self.admitted(peer).unwrap_or(false)
            };
            let mut channel = if incoming {
                SecureChannel::accept_with_transitions(
                    stream,
                    &self.identity,
                    Some(&own),
                    false,
                    &transitions,
                    permitted,
                )
                .await?
            } else {
                SecureChannel::connect_with_transitions(
                    stream,
                    &self.identity,
                    Some(expected),
                    Some(&own),
                    false,
                    &transitions,
                )
                .await?
            };
            if !incoming && !permitted(channel.verified_peer()) {
                return Err(TransportError::AdmissionDenied);
            }
            self.apply_account_transition(channel.verified_peer())?;
            self.remember_authenticated_peer(expected, channel.peer_announcement(), None)?;
            channel.retain_connection_permits(permits);
            let generation = self.privacy.generation.load(Ordering::SeqCst);
            if purpose == Purpose::SendDm {
                let account = channel
                    .peer_announcement()
                    .and_then(|a| a.account_id())
                    .ok_or(TransportError::AdmissionDenied)?;
                if !self.local_contact_grant_current(&account) {
                    // A first outbound DM grants contact permission. That changes
                    // the generation. Commit before arming the channel, and
                    // reject any concurrent policy change during lock handoff.
                    drop(policy);
                    let _wake = self.profile_policy_wake();
                    let _commit = self.privacy.gate.write().await;
                    if self.privacy.generation.load(Ordering::SeqCst) != generation {
                        return Err(TransportError::AdmissionDenied);
                    }
                    self.change_allowed_locked(
                        &account,
                        true,
                        crate::node::PermissionSource::Initiated,
                        || Ok(()),
                    )?;
                    self.guard_channel(
                        &mut channel,
                        self.privacy.generation.load(Ordering::SeqCst),
                    );
                    return Ok(channel);
                }
            }
            self.guard_channel(&mut channel, generation);
            Ok(channel)
        };
        timeout(route_timing::MAX_AUTHENTICATION_DEADLINE, authenticate)
            .await
            .map_err(|_| TransportError::Io(io::ErrorKind::TimedOut.into()))?
    }

    /// Serve a pinned, sync-only overlay stream. The caller owns cancellation.
    /// Pairing, local network services and relay operations are never dispatched.
    pub async fn serve_overlay(
        self: &Arc<Self>,
        stream: TcpStream,
        expected: &PublicIdentity,
    ) -> Result<(), NodeError> {
        let mut channel = self
            .overlay_channel(stream, expected, Purpose::Serve)
            .await
            .map_err(transport)?;
        let store = self.serve_sync_store(expected);
        let reception = self
            .request_reception_scope(&store, &channel)
            .ok_or_else(retired)?;
        let mut ranges = session::range_sync::Service::default();
        let service = async {
            for _ in 0..crate::node::serving::MAX_SERVE_ROUNDS {
                let result = timeout(crate::node::serving::SERVE_IDLE_TIMEOUT, async {
                    let Ok(bytes) = channel.recv().await else {
                        return Ok(Served::Closed);
                    };
                    if let Some(result) = Box::pin(session::range_sync::serve(
                        &mut channel,
                        &store,
                        &mut ranges,
                        &bytes,
                    ))
                    .await?
                    {
                        Ok(result)
                    } else {
                        session::serve_wire_bytes_paged(&mut channel, &store, &bytes).await
                    }
                })
                .await;
                reception.dispatch();
                match result
                    .map_err(|_| timed_out())?
                    .map_err(NodeError::Session)?
                {
                    Served::Closed => break,
                    Served::Handled(_) => {}
                }
            }
            Ok(())
        };
        let result = service.await;
        ranges.retire(&store);
        result
    }

    /// Synchronize a known conversation without creating a host route. The
    /// ordinary guarded projection controls which events the peer can see.
    pub async fn sync_overlay(
        self: &Arc<Self>,
        stream: TcpStream,
        expected: &PublicIdentity,
        conversation: ConversationId,
    ) -> Result<OverlaySync, NodeError> {
        let mut channel = self
            .overlay_channel(stream, expected, Purpose::Sync)
            .await
            .map_err(transport)?;
        self.overlay_round(&mut channel, conversation).await
    }

    async fn overlay_round(
        self: &Arc<Self>,
        channel: &mut Channel,
        conversation: ConversationId,
    ) -> Result<OverlaySync, NodeError> {
        let store = self.sync_store(channel.peer_identity());
        let reception = self
            .request_reception_scope(&store, channel)
            .ok_or_else(retired)?;
        let result = timeout(route_timing::MAX_CONTROL_DEADLINE, async {
            if conversation == dm_conversation_id(&self.identity.public(), channel.peer_identity())
            {
                session::request_legacy_turn_paged(channel, &store, conversation).await?;
                return Ok(OverlaySync::Complete);
            }
            let turn = Box::pin(session::request_sync_turn_paged(
                channel,
                &store,
                conversation,
            ))
            .await?;
            Ok(if turn.complete {
                OverlaySync::Complete
            } else if turn.limited {
                OverlaySync::Limited
            } else {
                OverlaySync::More
            })
        })
        .await;
        reception.dispatch();
        result.map_err(|_| timed_out())?.map_err(NodeError::Session)
    }

    /// Send to a pinned device. The ID denotes durable local acceptance.
    /// The remote_stored field reports the peer's durable-have response, never a read receipt.
    /// A lost acknowledgement leaves the same event with ordinary delivery recovery.
    pub async fn send_overlay_dm(
        self: &Arc<Self>,
        stream: TcpStream,
        expected: &PublicIdentity,
        text: &[u8],
    ) -> Result<OverlayMessage, NodeError> {
        let mut channel = self
            .overlay_channel(stream, expected, Purpose::SendDm)
            .await
            .map_err(transport)?;
        let conversation = dm_conversation_id(&self.identity.public(), expected);
        // Complete mutual admission and repair missing parents before committing.
        self.overlay_round(&mut channel, conversation).await?;
        let id = self
            .enqueue_device_dm_if(expected.clone(), text, None, &mut |commit| commit())
            .await?;
        let held = self.overlay_round(&mut channel, conversation).await.is_ok()
            && matches!(
                timeout(
                    route_timing::MAX_CONTROL_DEADLINE,
                    session::request_durable_have(&mut channel, conversation, id)
                )
                .await,
                Ok(Ok(true))
            );
        Ok(OverlayMessage {
            id,
            remote_stored: held,
        })
    }
}

fn transport(error: TransportError) -> NodeError {
    NodeError::Session(SessionError::Transport(error))
}
fn timed_out() -> NodeError {
    transport(TransportError::Io(io::ErrorKind::TimedOut.into()))
}
fn retired() -> NodeError {
    NodeError::Session(SessionError::ResourceUnavailable)
}
