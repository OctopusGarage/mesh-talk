//! Shared preparation and completion of a durable delivery journal head.
use std::ops::DerefMut;

use super::{
    account_group::operations::{journal::OperationReference, persist_action_recall_completion},
    delivery_store::{DeliveryStore, DeliveryTransaction},
    recall::{IndexedRecallLog, RecallMark},
};
use crate::{
    eventlog::{ConversationId, Event, LogError, persist::PersistentEventLog},
    identity::device::DeviceIdentity,
};

#[derive(Default)]
pub(super) struct PendingDeliveryReplay {
    pub(super) control_channel: Option<ConversationId>,
    recall: Option<RecallMark>,
}

impl PendingDeliveryReplay {
    pub(super) fn prepare(
        store: &DeliveryStore,
        log: &PersistentEventLog,
        identity: &DeviceIdentity,
    ) -> Result<Self, LogError> {
        let Some(transaction) = store.pending_transactions().first() else {
            return Ok(Self::default());
        };
        store.validate_message_action_transaction(transaction, log, identity)?;
        let mut prepared = Self::default();
        match transaction.body() {
            DeliveryTransaction::ChannelControl { events }
            | DeliveryTransaction::AccountSelfControl { events, .. }
            | DeliveryTransaction::LegacyMemberLeave { events, .. }
            | DeliveryTransaction::AccountOwnerControl { events, .. } => {
                prepared.control_channel = events.first().map(|event| event.conversation_id);
            }
            DeliveryTransaction::ChannelMessageAction { recall, .. } => {
                prepared.recall = recall.clone();
            }
            _ => {}
        }
        Ok(prepared)
    }

    pub(super) fn complete_group_operation(
        &self,
        reference: &OperationReference,
        events: &[Event],
        mut recalls: impl DerefMut<Target = IndexedRecallLog>,
        complete: impl FnOnce(&OperationReference, &[Event]) -> Result<(), LogError>,
    ) -> Result<(), LogError> {
        persist_action_recall_completion(reference, self.recall.as_ref(), &mut recalls)?;
        // The live host may supply a guard. Release it before the journal can
        // acquire its own locks or publish a completion.
        drop(recalls);
        complete(reference, events)
    }
}
