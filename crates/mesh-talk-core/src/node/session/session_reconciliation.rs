//! Reconciliation progress adapter and bounded turn admission.
//!
//! Wire compatibility lives in `session_protocol`; server orchestration stays
//! in the parent session module.
use super::*;

/// Aggregate compatibility-turn admission. Exhaustion is explicitly deferred,
/// never interpreted as a completed inventory or successful convergence.
#[derive(Clone, Copy)]
pub(in crate::node) struct SyncTurnBudget {
    pub(in crate::node) records: usize,
    pub(in crate::node) body_bytes: usize,
}
impl Default for SyncTurnBudget {
    fn default() -> Self {
        Self {
            records: 200,
            body_bytes: 1024 * 1024,
        }
    }
}
impl SyncTurnBudget {
    pub(in crate::node) fn charge(
        &mut self,
        records: usize,
        body_bytes: usize,
    ) -> Result<(), SessionError> {
        let records = self
            .records
            .checked_sub(records)
            .ok_or(SessionError::ResourceUnavailable)?;
        let body_bytes = self
            .body_bytes
            .checked_sub(body_bytes)
            .ok_or(SessionError::ResourceUnavailable)?;
        self.records = records;
        self.body_bytes = body_bytes;
        Ok(())
    }
    pub(in crate::node) fn charge_events(
        &mut self,
        events: &[crate::eventlog::Event],
    ) -> Result<(), SessionError> {
        let mut bytes = 0usize;
        for event in events {
            let encoded = bincode::serialized_size(event)
                .map_err(|error| SessionError::Serialization(error.to_string()))?;
            let encoded =
                usize::try_from(encoded).map_err(|_| SessionError::ResourceUnavailable)?;
            bytes = bytes
                .checked_add(encoded)
                .ok_or(SessionError::ResourceUnavailable)?;
        }
        self.charge(events.len(), bytes)
    }
}

/// Mesh Talk bindings for the SDK requester.
#[derive(Default)]
pub(in crate::node) struct SyncProgress(pub(in crate::node) legacy_round::SyncProgress);

impl SyncProgress {
    pub(in crate::node) fn remote_have_count(&self) -> Option<usize> {
        self.0.remote_have_count
    }

    pub(in crate::node) async fn step<S, IO>(
        &mut self,
        channel: &mut SecureChannel<IO>,
        store: &Mutex<S>,
        conversation: ConversationId,
    ) -> Result<bool, SessionError>
    where
        S: SyncStore,
        IO: AsyncRead + AsyncWrite + Unpin + Send,
    {
        self.step_burst(channel, store, conversation, 1).await
    }

    pub(in crate::node) async fn step_burst<S, IO>(
        &mut self,
        channel: &mut SecureChannel<IO>,
        store: &Mutex<S>,
        conversation: ConversationId,
        max_followups: usize,
    ) -> Result<bool, SessionError>
    where
        S: SyncStore,
        IO: AsyncRead + AsyncWrite + Unpin + Send,
    {
        self.step_backend(
            channel,
            &LegacyCollectingNetworkAdapter(store),
            conversation,
            max_followups,
        )
        .await
    }

    pub(in crate::node) async fn step_burst_paged<
        S: NetworkSyncStore,
        IO: AsyncRead + AsyncWrite + Unpin + Send,
    >(
        &mut self,
        channel: &mut SecureChannel<IO>,
        store: &Mutex<S>,
        conversation: ConversationId,
        max_followups: usize,
    ) -> Result<bool, SessionError> {
        self.step_backend(
            channel,
            &PagedNetworkBackend(store, None),
            conversation,
            max_followups,
        )
        .await
    }
    pub(super) async fn step_backend<B: SessionBackend>(
        &mut self,
        channel: &mut impl ReconciliationSession,
        backend: &B,
        conversation: ConversationId,
        max_followups: usize,
    ) -> Result<bool, SessionError> {
        self.0
            .step(
                channel,
                &backend::RoundStoreAdapter(backend, None),
                conversation,
                max_followups,
            )
            .await
    }
}
