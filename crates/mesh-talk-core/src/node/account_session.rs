//! Negotiated, exclusive sibling exchanges over the shared bounded TCP pool.
//! Capability discovery rides the first request without another request round trip.
use super::Node;
use super::account_sync_wire::{AccountHistoryFrame, AccountSessionRequest, AccountSyncVersion};
use super::node::NodeError;
use super::session_pool::{DialFailure, InboundReuse, SessionProtocol, retryable_transport_error};
use crate::discovery::PeerRecord;
use crate::transport::{SecureChannel, TransportError};
use rand_core::RngCore;
use std::ops::{Deref, DerefMut};
use std::sync::Arc;
use std::time::Duration;
use tokio::net::TcpStream;

#[cfg(test)]
pub(in crate::node) type AccountSessionTestHook = dyn Fn(
        crate::identity::device::PublicIdentity,
        AccountHistoryFrame,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>
    + Send
    + Sync;

#[cfg(test)]
pub(in crate::node) type AccountControlDispatchTestHook = dyn Fn(
        crate::identity::device::PublicIdentity,
        bool,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>
    + Send
    + Sync;

#[cfg(test)]
pub(in crate::node) type AccountClientTestHook =
    dyn Fn(crate::identity::device::PublicIdentity, String) + Send + Sync;

#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::node) enum ClientTransportOutcome {
    Ok,
    NoiseTimeout,
    Authorization,
    Other,
}
#[cfg(test)]
pub(in crate::node) fn client_transport_outcome<T>(
    result: &Result<T, TransportError>,
) -> ClientTransportOutcome {
    match result {
        Ok(_) => ClientTransportOutcome::Ok,
        Err(TransportError::Noise(message)) if message == "dial timed out" => {
            ClientTransportOutcome::NoiseTimeout
        }
        Err(TransportError::AdmissionDenied) => ClientTransportOutcome::Authorization,
        Err(_) => ClientTransportOutcome::Other,
    }
}

#[cfg(test)]
pub(in crate::node) fn client_trace_outcome<T>(result: &Result<T, NodeError>) -> &'static str {
    match result {
        Ok(_) => "ok",
        Err(error) if super::account_sync::local_sync_capacity_busy(error) => "capacity_busy",
        Err(NodeError::Channel(message)) if message == "account session negotiation timed out" => {
            "negotiation_timeout"
        }
        Err(NodeError::Session(super::session::SessionError::Transport(
            TransportError::Noise(message),
        ))) if message == "dial timed out" => "noise_timeout",
        Err(NodeError::Authorization(_)) => "authorization",
        Err(NodeError::Session(super::session::SessionError::Transport(_))) => "transport",
        Err(NodeError::Log(_)) => "storage",
        Err(_) => "invalid_or_interrupted",
    }
}

/// This transport deadline encloses TCP/Noise only after local permits were
/// admitted. The outer negotiation deadline can include local waiting and must
/// not qualify policy rejection, malformed responses or capacity backpressure.
pub(in crate::node) fn account_dial_timed_out(error: &NodeError) -> bool {
    matches!(error, NodeError::Session(super::session::SessionError::Transport(error))
        if super::session_pool::remote_dial_timed_out(error))
}

pub(in crate::node) const NEGOTIATION_TIMEOUT: Duration = Duration::from_secs(5);
const SESSION_IDLE_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_SESSION_REQUESTS: usize = 10_000;

pub(in crate::node) struct AccountExchange {
    channel: SecureChannel<TcpStream>,
    reusable: bool,
}
impl Deref for AccountExchange {
    type Target = SecureChannel<TcpStream>;
    fn deref(&self) -> &Self::Target {
        &self.channel
    }
}
impl DerefMut for AccountExchange {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.channel
    }
}
impl AccountExchange {
    pub(in crate::node) fn reusable(&self) -> bool {
        self.reusable
    }
    /// Only a fully validated, completed response may return to the pool.
    pub(in crate::node) fn recycle(self, node: &Node) {
        if self.reusable {
            node.recycle_account_channel(self.channel);
        }
    }
}
fn transport(error: TransportError) -> NodeError {
    NodeError::Session(super::session::SessionError::Transport(error))
}
async fn send(
    channel: &mut SecureChannel<TcpStream>,
    version: AccountSyncVersion,
    frame: &AccountHistoryFrame,
) -> Result<(), TransportError> {
    let bytes = frame
        .encode_version(version)
        .ok_or_else(|| TransportError::Serialization("invalid account session request".into()))?;
    channel.send(&bytes).await
}
#[cfg(test)]
tokio::task_local! {
    static CONTROL_TASK_TEST_LIFETIME: std::sync::Weak<()>;
}

#[cfg(test)]
pub(in crate::node) fn observed_control_task_lifetime() -> Option<std::sync::Weak<()>> {
    CONTROL_TASK_TEST_LIFETIME.try_with(Clone::clone).ok()
}

impl Node {
    #[cfg(test)]
    pub(in crate::node) fn trace_control_task(
        &self,
        peer: &crate::identity::device::PublicIdentity,
        event: String,
        lifetime: std::sync::Weak<()>,
    ) {
        CONTROL_TASK_TEST_LIFETIME.sync_scope(lifetime, || {
            self.trace_account_client(peer, || event);
        });
    }

    #[cfg(test)]
    pub(in crate::node) fn trace_account_client(
        &self,
        peer: &crate::identity::device::PublicIdentity,
        event: impl FnOnce() -> String,
    ) {
        let hook = self.account_client_test_hook.lock().unwrap().clone();
        if let Some(hook) = hook {
            hook(peer.clone(), event());
        }
    }

    pub(in crate::node) async fn begin_account_exchange(
        &self,
        peer: &PeerRecord,
        version: AccountSyncVersion,
        request: AccountHistoryFrame,
    ) -> Result<AccountExchange, NodeError> {
        #[cfg(test)]
        let trace = {
            let enabled = self.account_client_test_hook.lock().unwrap().is_some();
            enabled.then(|| {
                let domain = match &request {
                    AccountHistoryFrame::DocumentsRequest { body } => {
                        super::account_documents::wire::DocumentRequest::decode(body)
                            .map(|request| request.domain)
                    }
                    _ => None,
                };
                self.trace_account_client(&peer.public, || {
                    format!("negotiation_begin domain={domain:?}")
                });
                (std::time::Instant::now(), domain)
            })
        };
        if peer.account_id.as_deref() != Some(self.account_id().as_str())
            || !self.certified_sibling(&peer.public)
        {
            #[cfg(test)]
            if let Some(trace) = trace {
                self.trace_account_client(&peer.public, || {
                    format!(
                        "negotiation_end domain={:?} elapsed_ms={} outcome=authorization",
                        trace.1,
                        trace.0.elapsed().as_millis()
                    )
                });
            }
            return Err(NodeError::Authorization(
                "account session requires a certified sibling".into(),
            ));
        }
        let started = std::time::Instant::now();
        let mut phase = "checkout";
        let result = match tokio::time::timeout(
            NEGOTIATION_TIMEOUT,
            self.begin_account_exchange_inner(peer, version, request, &mut phase),
        )
        .await
        {
            Ok(result) => result,
            Err(_) => {
                // Static phase labels only: no identity, address or message content.
                log::warn!(target: "mesh_talk::delivery",
                    "account session negotiation timed out phase={} elapsed_ms={}",
                    phase, started.elapsed().as_millis());
                Err(NodeError::Channel(
                    "account session negotiation timed out".into(),
                ))
            }
        };
        #[cfg(test)]
        if let Some(trace) = trace {
            self.trace_account_client(&peer.public, || {
                format!(
                    "negotiation_end domain={:?} elapsed_ms={} outcome={}",
                    trace.1,
                    trace.0.elapsed().as_millis(),
                    client_trace_outcome(&result)
                )
            });
        }
        result
    }

    async fn checkout_account_transport(
        &self,
        peer: &PeerRecord,
        authentication_priority: super::session_pool::AuthenticationPriority,
        fresh: bool,
        phase: &mut &'static str,
        capacity_wait: &mut Option<&'static str>,
    ) -> Result<(SecureChannel<TcpStream>, bool), NodeError> {
        loop {
            *phase = "checkout";
            #[cfg(test)]
            self.trace_account_client(&peer.public, || {
                format!("session_checkout_begin fresh={fresh}")
            });
            let pooled = if fresh {
                None
            } else {
                self.checkout_reusable_channel(SessionProtocol::Account, peer.addr, &peer.public)
                    .await
                    .map_err(transport)?
            };
            #[cfg(test)]
            self.trace_account_client(&peer.public, || {
                format!("session_checkout_end reused={}", pooled.is_some())
            });
            if let Some(channel) = pooled {
                return Ok((channel, true));
            }
            *phase = "authenticated_dial";
            let error = match self
                .privacy_dial_priority(peer.addr, &peer.public, authentication_priority)
                .await
            {
                Ok(channel) => return Ok((channel, false)),
                Err(error) => error,
            };
            // Only local denial before this dial wrote a request can wait.
            // The failed dial released its permits. A returned socket may
            // satisfy normal checkout, but a fresh dial must remain fresh.
            if !DialFailure::peer_busy(&error) {
                return Err(transport(error));
            }
            let Some(wait_phase) = capacity_wait.take() else {
                return Err(transport(error));
            };
            *phase = wait_phase;
            #[cfg(test)]
            self.trace_account_client(&peer.public, || wait_phase.into());
            if !self.sessions.wait_for_peer_socket(&peer.public).await {
                return Err(transport(error));
            }
            if !self.certified_sibling(&peer.public) {
                return Err(NodeError::Authorization(
                    "account session requires a certified sibling".into(),
                ));
            }
        }
    }

    async fn begin_account_exchange_inner(
        &self,
        peer: &PeerRecord,
        version: AccountSyncVersion,
        request: AccountHistoryFrame,
        phase: &mut &'static str,
    ) -> Result<AccountExchange, NodeError> {
        if version == AccountSyncVersion::V1 {
            *phase = "authenticated_dial";
            let mut channel = self
                .privacy_dial(peer.addr, &peer.public)
                .await
                .map_err(transport)?;
            *phase = "request_write";
            send(&mut channel, version, &request)
                .await
                .map_err(transport)?;
            return Ok(AccountExchange {
                channel,
                reusable: false,
            });
        }
        let body = AccountSessionRequest::from_frame(&request)
            .ok_or_else(|| NodeError::Channel("invalid reusable account request".into()))?;
        // A history negotiation failure says nothing about the current
        // document responder. Every page needs its own matching SessionReady.
        // Release the decoded cursor and asset probe before any network await.
        let document = match &body {
            AccountSessionRequest::Documents { body } => {
                let request = super::account_documents::wire::DocumentRequest::decode(body)
                    .ok_or_else(|| NodeError::Channel("invalid account document request".into()))?;
                Some((request.version, request.domain))
            }
            _ => None,
        };
        let retry_document = document.is_some_and(|(version, domain)| {
            version == 1
                || matches!(
                    domain,
                    super::AccountDocumentDomain::GroupInventory
                        | super::AccountDocumentDomain::DeviceHostname
                        | super::AccountDocumentDomain::ChannelCustody
                )
        });
        let session_only = document.is_some()
            || matches!(
                &body,
                AccountSessionRequest::AttachmentChecked { .. }
                    | AccountSessionRequest::FileMessageIdentities { .. }
            );
        let authentication_priority = if matches!(
            document,
            Some((_, super::AccountDocumentDomain::GroupControl))
        ) {
            super::session_pool::AuthenticationPriority::Control
        } else {
            super::session_pool::AuthenticationPriority::Ordinary
        };
        let mut capacity_wait = match &body {
            AccountSessionRequest::Wake { .. } => Some("wake_peer_capacity"),
            AccountSessionRequest::History { wanted, .. }
                if wanted.appearance
                    && !wanted.history
                    && !wanted.attachments
                    && !wanted.contacts =>
            {
                Some("preference_peer_capacity")
            }
            _ => None,
        };
        for fresh in [false, true] {
            if fresh {
                // Replacing a stale pooled stream or a document probe cannot
                // grant another capacity wait after the session write.
                capacity_wait = None;
            }
            let (mut channel, reused) = self
                .checkout_account_transport(
                    peer,
                    authentication_priority,
                    fresh,
                    phase,
                    &mut capacity_wait,
                )
                .await?;
            #[cfg(test)]
            self.trace_account_client(&peer.public, || "session_channel_ready".into());
            let key = self.peer_endpoint_key(
                channel
                    .tcp_peer_addr()
                    .map_err(|error| transport(TransportError::Io(error)))?,
                &peer.public,
            );
            if document.is_none() && !reused && !self.sessions.account_capability_due(&key) {
                *phase = "request_write";
                send(&mut channel, version, &request)
                    .await
                    .map_err(transport)?;
                return Ok(AccountExchange {
                    channel,
                    reusable: false,
                });
            }
            let mut request_id = [0; 16];
            while request_id == [0; 16] {
                rand_core::OsRng.fill_bytes(&mut request_id);
            }
            let opening = async {
                *phase = "request_write";
                #[cfg(test)]
                self.trace_account_client(&peer.public, || "session_request_send_begin".into());
                send(
                    &mut channel,
                    AccountSyncVersion::V2,
                    &AccountHistoryFrame::SessionRequest {
                        request_id,
                        request: body.clone(),
                    },
                )
                .await?;
                #[cfg(test)]
                self.trace_account_client(&peer.public, || {
                    "session_request_send_end_ready_wait".into()
                });
                *phase = "ready_wait";
                channel.recv().await
            }
            .await;
            #[cfg(test)]
            self.trace_account_client(&peer.public, || {
                format!("session_ready_wait_end ok={}", opening.is_ok())
            });
            match opening {
                Ok(bytes) => {
                    if !matches!(AccountHistoryFrame::decode_versioned(&bytes), Some((AccountSyncVersion::V2, AccountHistoryFrame::SessionReady { request_id: echoed })) if echoed == request_id)
                    {
                        return Err(NodeError::Channel(
                            "invalid account session acknowledgement".into(),
                        ));
                    }
                    self.sessions.note_account_supported(&key);
                    return Ok(AccountExchange {
                        channel,
                        reusable: true,
                    });
                }
                Err(error)
                    if retryable_transport_error(&error)
                        && (reused || (retry_document && !fresh)) =>
                {
                    // A single pre-ack close cannot distinguish a busy responder
                    // from an unsupported directory or custody page. Spend at most
                    // one replacement dial, including stale pooled streams.
                    drop(channel);
                }
                Err(error) if retryable_transport_error(&error) => {
                    if session_only {
                        // An unknown appended request says nothing about the
                        // peer's support for the older reusable session owner.
                        return Err(transport(error));
                    }
                    // Old peers close on the appended optional tag. Only an
                    // authenticated pre-ack close permits legacy fallback.
                    drop(channel);
                    self.sessions.note_account_unsupported(key);
                    // The one-shot Wake still needs its first socket. It may
                    // spend only the unspent wait from the original negotiation.
                    if !matches!(&body, AccountSessionRequest::Wake { .. }) {
                        capacity_wait = None;
                    }
                    let (mut channel, _) = self
                        .checkout_account_transport(
                            peer,
                            authentication_priority,
                            true,
                            phase,
                            &mut capacity_wait,
                        )
                        .await?;
                    *phase = "request_write";
                    send(&mut channel, version, &request)
                        .await
                        .map_err(transport)?;
                    return Ok(AccountExchange {
                        channel,
                        reusable: false,
                    });
                }
                Err(error) => return Err(transport(error)),
            }
        }
        Err(NodeError::Channel("reused account session closed".into()))
    }
    pub(in crate::node) async fn serve_account_session(
        self: &Arc<Self>,
        mut channel: SecureChannel<TcpStream>,
        mut request_id: [u8; 16],
        mut request: AccountSessionRequest,
    ) {
        for _ in 0..MAX_SESSION_REQUESTS {
            let frame = request.into_frame();
            let account_id = match &frame {
                AccountHistoryFrame::Request { account_id, .. }
                | AccountHistoryFrame::AttachmentRequest { account_id, .. }
                | AccountHistoryFrame::Wake { account_id, .. } => account_id,
                AccountHistoryFrame::AttachmentRequestChecked { account_id, .. }
                | AccountHistoryFrame::FileMessageIdentitiesRequest { account_id, .. } => {
                    account_id
                }
                AccountHistoryFrame::DocumentsRequest { body } => {
                    // The document owner repeats exact account authorization.
                    if super::account_documents::wire::DocumentRequest::decode(body).is_none() {
                        return;
                    }
                    // Own account is borrowed only until this admission block ends.
                    &self.account_id()
                }
                _ => return,
            };
            #[cfg(test)]
            self.trace_account_client(channel.peer_identity(), || {
                format!(
                    "responder_session_admission_begin peer_port={:?}",
                    channel.tcp_peer_addr().ok().map(|addr| addr.port())
                )
            });
            {
                let _operation = self.privacy.gate.read().await;
                if account_id != &self.account_id()
                    || !channel.io_admitted()
                    || !self.certified_sibling(channel.peer_identity())
                    || !self.account_allowed(channel.peer_identity(), channel.peer_announcement())
                {
                    return;
                }
            }
            #[cfg(test)]
            self.trace_account_client(channel.peer_identity(), || {
                format!(
                    "responder_session_ready_send_begin peer_port={:?}",
                    channel.tcp_peer_addr().ok().map(|addr| addr.port())
                )
            });
            if !matches!(
                tokio::time::timeout(
                    NEGOTIATION_TIMEOUT,
                    send(
                        &mut channel,
                        AccountSyncVersion::V2,
                        &AccountHistoryFrame::SessionReady { request_id }
                    )
                )
                .await,
                Ok(Ok(()))
            ) {
                return;
            }
            #[cfg(test)]
            self.trace_account_client(channel.peer_identity(), || {
                format!(
                    "responder_session_ready_send_complete peer_port={:?}",
                    channel.tcp_peer_addr().ok().map(|addr| addr.port())
                )
            });
            // Wake has a shared pre-commit hook in serve_account_wake so that
            // a one-shot V2 request and a session request each enter it once.
            #[cfg(test)]
            if !matches!(&frame, AccountHistoryFrame::Wake { .. }) {
                let hook = self.account_session_test_hook.lock().unwrap().clone();
                if let Some(hook) = hook {
                    hook(channel.peer_identity().clone(), frame.clone()).await;
                }
            }
            let complete = match frame {
                AccountHistoryFrame::FileMessageIdentitiesRequest {
                    account_id,
                    requests,
                } => {
                    self.serve_account_file_message_identities(&mut channel, &account_id, requests)
                        .await
                }
                AccountHistoryFrame::AttachmentRequestChecked {
                    account_id,
                    file_conv,
                } => {
                    self.serve_account_attachment_checked(
                        &mut channel,
                        &account_id,
                        crate::eventlog::event::ConversationId::new(file_conv),
                    )
                    .await
                }
                AccountHistoryFrame::Request {
                    account_id,
                    cursor,
                    known_digest,
                    wanted,
                    ..
                } => {
                    self.serve_account_history(
                        &mut channel,
                        AccountSyncVersion::V2,
                        &account_id,
                        cursor,
                        known_digest,
                        wanted,
                    )
                    .await
                }
                AccountHistoryFrame::AttachmentRequest {
                    account_id,
                    file_conv,
                    ..
                } => {
                    self.serve_account_attachment(
                        &mut channel,
                        AccountSyncVersion::V2,
                        &account_id,
                        crate::eventlog::event::ConversationId::new(file_conv),
                    )
                    .await
                }
                AccountHistoryFrame::DocumentsRequest { body } => {
                    let Some(request) =
                        super::account_documents::wire::DocumentRequest::decode(&body)
                    else {
                        return;
                    };
                    self.serve_account_documents(&mut channel, request).await
                }
                AccountHistoryFrame::Wake {
                    account_id,
                    epoch,
                    revision,
                } => {
                    self.serve_account_wake(
                        &mut channel,
                        AccountSyncVersion::V2,
                        &account_id,
                        epoch,
                        revision,
                    )
                    .await
                }
                _ => return,
            };
            if !complete {
                return;
            }
            let bytes = match tokio::time::timeout(
                SESSION_IDLE_TIMEOUT,
                self.recv_inbound_reuse(&mut channel),
            )
            .await
            {
                Ok(Ok(InboundReuse::Frame(bytes))) => bytes,
                Ok(Ok(InboundReuse::Retired(retirement))) => {
                    // Keep pressure coalesced until the actual socket/permits
                    // have been released by their owning channel.
                    drop(channel);
                    drop(retirement);
                    return;
                }
                _ => return,
            };
            match AccountHistoryFrame::decode_versioned(&bytes) {
                Some((
                    AccountSyncVersion::V2,
                    AccountHistoryFrame::SessionRequest {
                        request_id: next_id,
                        request: next,
                    },
                )) => {
                    request_id = next_id;
                    request = next;
                }
                _ => return,
            }
        }
    }
}

#[cfg(test)]
mod timeout_tests {
    use super::*;

    #[test]
    fn control_task_lifetime_scope_restores_outer_witness_after_panic() {
        assert!(observed_control_task_lifetime().is_none());
        let outer = Arc::new(());
        let inner = Arc::new(());
        CONTROL_TASK_TEST_LIFETIME.sync_scope(Arc::downgrade(&outer), || {
            assert!(
                observed_control_task_lifetime()
                    .unwrap()
                    .ptr_eq(&Arc::downgrade(&outer))
            );
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                CONTROL_TASK_TEST_LIFETIME.sync_scope(Arc::downgrade(&inner), || {
                    assert!(
                        observed_control_task_lifetime()
                            .unwrap()
                            .ptr_eq(&Arc::downgrade(&inner))
                    );
                    panic!("deliberate synchronous observation panic");
                });
            }));
            assert!(result.is_err());
            assert!(
                observed_control_task_lifetime()
                    .unwrap()
                    .ptr_eq(&Arc::downgrade(&outer))
            );
        });
        assert!(observed_control_task_lifetime().is_none());
    }

    #[test]
    fn only_remote_dial_timeout_allows_wake_recovery() {
        assert!(account_dial_timed_out(&transport(TransportError::Noise(
            "dial timed out".into()
        ))));
        for error in [
            NodeError::Channel("account session negotiation timed out".into()),
            NodeError::Authorization("account session requires a certified sibling".into()),
            transport(TransportError::AdmissionDenied),
            transport(TransportError::Noise("TCP connection capacity busy".into())),
            transport(TransportError::Noise("dial deadline exceeded".into())),
            transport(TransportError::Noise("invalid handshake".into())),
            NodeError::Channel("invalid account document exchange".into()),
        ] {
            assert!(
                !account_dial_timed_out(&error),
                "only the remote dial's own deadline establishes recovery eligibility: {error}"
            );
        }
    }
}
