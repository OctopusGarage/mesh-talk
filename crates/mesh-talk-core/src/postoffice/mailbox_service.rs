//! Serve authenticated mailbox requests against the indexed relay store.
use super::IndexedPostOffice;
use crate::eventlog::{ConversationId, Event, EventId};
use crate::node::session::{RemoteHaveBudget, Served, SessionError, serve_wire_bytes_budgeted};
use crate::transport::SecureChannel;
use mesh_talk_protocol::mailbox::{
    rpc::{Frame, MailboxCursor, MailboxDeltaPage, encode_frame, is_mailbox_frame},
    service::{DispatchError, MailboxStore, dispatch, probe_scope},
};
use std::sync::Mutex;
use tokio::io::{AsyncRead, AsyncWrite};

struct IndexedMailboxStore<'a>(&'a Mutex<IndexedPostOffice>);

impl MailboxStore for IndexedMailboxStore<'_> {
    type Error = crate::eventlog::LogError;

    fn delta(
        &self,
        scope: &ConversationId,
        prior: Option<&MailboxCursor>,
        limit: usize,
    ) -> Result<MailboxDeltaPage, Self::Error> {
        self.0
            .lock()
            .expect("relay store lock not poisoned")
            .mailbox_delta_page(scope, prior, limit)
    }

    fn bodies(
        &self,
        scope: &ConversationId,
        cursor: &MailboxCursor,
        ids: &[EventId],
        max_bytes: usize,
    ) -> Result<Vec<Event>, Self::Error> {
        self.0
            .lock()
            .expect("relay store lock not poisoned")
            .mailbox_delta_events(scope, cursor, ids, max_bytes)
    }
}

/// Ordinary clients retain the existing bounded handler for every legacy frame.
/// Only a successful marker exchange on this exact connection enables MTOM1.
pub(crate) async fn serve<IO: AsyncRead + AsyncWrite + Unpin + Send>(
    channel: &mut SecureChannel<IO>,
    store: &Mutex<IndexedPostOffice>,
    bytes: &[u8],
    budget: &RemoteHaveBudget,
    authorized: &mut Option<ConversationId>,
) -> Result<Served, SessionError> {
    if let Some(bytes) = mesh_talk_protocol::mailbox::capacity::encrypted_file_capacity(bytes) {
        let _permit = budget.try_admit()?;
        let office = store.lock().expect("relay store lock not poisoned").clone();
        let answer = office.state.file_capacity(bytes)?;
        channel.send(&answer.encode()).await?;
        return Ok(Served::Closed);
    }
    if is_mailbox_frame(bytes) {
        let _permit = budget.try_admit()?;
        let reply =
            dispatch(&IndexedMailboxStore(store), *authorized, bytes).map_err(
                |error| match error {
                    DispatchError::Wire(error) => SessionError::from(error),
                    DispatchError::Store(error) => SessionError::from(error),
                },
            )?;
        channel.send(&reply.bytes).await?;
        return Ok(Served::Handled(reply.scope));
    }
    if let Some(scope) = probe_scope(bytes) {
        // Advertise the extension against one current role observation.
        // Creating the first event during negotiation cannot stale a view
        // that will never be used for the subsequent delta request.
        let office = store.lock().expect("relay store lock not poisoned").clone();
        office
            .state
            .check_mailbox_probe_at(&scope, super::network::unix_now())?;
        let response = if super::opaque::RelayMailbox::short_expiry(&scope).is_some() {
            Frame::ShortRetentionSupported {
                conversation: scope,
            }
        } else {
            Frame::Supported {
                conversation: scope,
            }
        };
        channel.send(&encode_frame(&response)?).await?;
        *authorized = Some(scope);
        return Ok(Served::Handled(scope));
    }
    serve_wire_bytes_budgeted(channel, store, bytes, budget).await
}
