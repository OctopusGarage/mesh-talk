//! Shared channel message-action preparation and immutable replay evidence.
//!
//! Integration contract: callers snapshot expiry/protected-file metadata before
//! locking the public log, then retain membership and delivery allocation guards
//! through preparation and WAL admission. Recovery validates the saved causal
//! parent view and admission clock, never mutable caches or the current clock.
//! The existing per-member sealed-payload format remains unchanged.

use crate::{
    discovery::Announce,
    eventlog::{Author, ConversationId, Event, EventId, EventKind, persist::PersistentEventLog},
    identity::device::{DeviceIdentity, PublicIdentity},
    node::{
        AccountGroupOperation, AccountGroupRole, Node, NodeError,
        channel::{ChannelMembershipProjection, SealedPayload},
        reaction::ReactionPayload,
        recall::{DeletePayload, RECALL_WINDOW_MS, RecallMark},
    },
};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum MessageActionInput {
    React {
        target: EventId,
        emoji: String,
        remove: bool,
    },
    Recall {
        target: EventId,
    },
    // Append-only encrypted WAL variant. The signed original references the owner rule.
    ExtendedRecall {
        target: EventId,
        rule: EventId,
    },
}
impl MessageActionInput {
    pub(in crate::node) fn with_rule(self, rule: Option<EventId>) -> Self {
        match (self, rule) {
            (Self::Recall { target }, Some(rule)) => Self::ExtendedRecall { target, rule },
            (input, _) => input,
        }
    }
    pub(in crate::node) fn operation(&self) -> AccountGroupOperation {
        match self {
            Self::React {
                target,
                emoji,
                remove,
            } => AccountGroupOperation::React {
                target: *target,
                emoji: emoji.clone(),
                remove: *remove,
            },
            Self::Recall { target } | Self::ExtendedRecall { target, .. } => {
                AccountGroupOperation::Recall { target: *target }
            }
        }
    }
}

/// Metadata is captured from the existing source sidecars, before the log lock.
/// It is local encrypted WAL evidence, never a public authority claim.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(in crate::node) struct MessageActionTarget {
    pub original: Event,
    pub expires_at_ms: Option<u64>,
    #[serde(rename = "protected_file")] // Preserve persisted action witnesses.
    pub validated_file: bool,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct MessageActionWitness {
    pub(in crate::node) own: Announce,
    pub(in crate::node) target: Option<MessageActionTarget>,
    pub(in crate::node) parents: Vec<EventId>,
    pub(in crate::node) admitted_at_ms: u64,
}
/// Source-owned metadata captured before taking the event-log lock.
pub(in crate::node) struct MessageActionAdmission {
    pub own: Announce,
    pub target: Option<MessageActionTarget>,
    pub admitted_at_ms: u64,
}
pub(in crate::node) struct PreparedMessageAction {
    pub event: Event,
    pub witness: MessageActionWitness,
    pub recall: Option<RecallMark>,
}

#[cfg(test)]
fn validate_recall_target(
    group: ConversationId,
    author: Author,
    target: &Event,
    validated_file: bool,
    expires_at_ms: Option<u64>,
    admitted_at_ms: u64,
) -> Result<(), &'static str> {
    validate_recall_target_inner(
        false,
        group,
        author,
        target,
        validated_file,
        expires_at_ms,
        admitted_at_ms,
    )
}
fn validate_recall_target_inner(
    unlimited: bool,
    group: ConversationId,
    author: Author,
    target: &Event,
    validated_file: bool,
    expires_at_ms: Option<u64>,
    admitted_at_ms: u64,
) -> Result<(), &'static str> {
    if target.conversation_id != group {
        return Err("recall target belongs to another group");
    }
    if target.author != author {
        return Err("can only recall your own message");
    }
    if target.kind != EventKind::Message
        && !(target.kind == EventKind::FileManifest && validated_file)
    {
        return Err("not a message");
    }
    if !unlimited && admitted_at_ms.saturating_sub(target.wall_clock) > RECALL_WINDOW_MS {
        return Err("the 2-minute recall window has passed");
    }
    if expires_at_ms.is_some_and(|deadline| deadline <= admitted_at_ms) {
        return Err("recall target has expired");
    }
    Ok(())
}

/// Owns the one payload decision shared by preparation and saved-view replay.
/// React intentionally retains existing arbitrary target/emoji semantics.
pub(in crate::node) fn expected_payload(
    group: ConversationId,
    input: &MessageActionInput,
    witness: &MessageActionWitness,
) -> Result<(EventKind, Vec<u8>, Option<RecallMark>), NodeError> {
    match input {
        MessageActionInput::React {
            target,
            emoji,
            remove,
        } => {
            if witness.target.is_some() {
                return Err(NodeError::InvalidInput(
                    "unexpected reaction target witness".into(),
                ));
            }
            Ok((
                EventKind::React,
                ReactionPayload {
                    target: *target,
                    emoji: emoji.clone(),
                    remove: *remove,
                }
                .encode(),
                None,
            ))
        }
        MessageActionInput::Recall { target }
        | MessageActionInput::ExtendedRecall { target, .. } => {
            let source = witness.target.as_ref().ok_or_else(|| {
                NodeError::InvalidInput("recall original event unavailable".into())
            })?;
            if source.original.id != *target
                || !source.original.is_canonical()
                || !source.original.verify_integrity()
                || !source.original.verify_signature()
            {
                return Err(NodeError::InvalidInput(
                    "invalid recall original event".into(),
                ));
            }
            let unlimited = if let MessageActionInput::ExtendedRecall { rule, .. } = input {
                if !source.original.parents.contains(rule) || !witness.parents.contains(target) {
                    return Err(NodeError::InvalidInput(
                        "missing signed recall policy link".into(),
                    ));
                }
                true
            } else {
                false
            };
            validate_recall_target_inner(
                unlimited,
                group,
                Author::from_ed25519(witness.own.ed25519_pub),
                &source.original,
                source.validated_file,
                source.expires_at_ms,
                witness.admitted_at_ms,
            )
            .map_err(|reason| NodeError::Channel(reason.into()))?;
            Ok((
                EventKind::Delete,
                DeletePayload { target: *target }.encode(),
                Some(RecallMark {
                    conversation: group,
                    target: *target,
                    wall_clock: source.original.wall_clock,
                }),
            ))
        }
    }
}

/// The sender can open its own recipient entry; other entries retain the
/// existing ephemeral sealed-box crypto. Exact recipient membership is checked
/// independently. No plaintext is persisted in the action witness.
pub(in crate::node) fn validate_self_payload(
    identity: &DeviceIdentity,
    input: &MessageActionInput,
    witness: &MessageActionWitness,
    event: &Event,
    recipients: &[PublicIdentity],
) -> Result<(), NodeError> {
    let (kind, payload, _) = expected_payload(event.conversation_id, input, witness)?;
    let sealed = SealedPayload::decode(&event.ciphertext)
        .ok_or_else(|| NodeError::InvalidInput("invalid sealed message action".into()))?;
    if identity.public() != witness.own.public()
        || event.kind != kind
        || sealed.sender != identity.public().user_id()
        || sealed
            .entries
            .iter()
            .map(|entry| entry.user_id.clone())
            .collect::<Vec<_>>()
            != recipients
                .iter()
                .map(PublicIdentity::user_id)
                .collect::<Vec<_>>()
        || sealed
            .open(identity, &identity.public().x25519_pub)
            .as_deref()
            != Some(payload.as_slice())
    {
        return Err(NodeError::InvalidInput(
            "message action payload binding failed".into(),
        ));
    }
    Ok(())
}

/// Dispatch requires evidence that the host executed the local commit.
pub(super) fn commit_control_if<T>(
    authorize: impl FnOnce(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError>,
    commit: impl FnOnce() -> Result<T, NodeError>,
) -> Result<T, NodeError> {
    let mut commit = Some(commit);
    let mut committed = None;
    authorize(&mut || {
        let apply = commit
            .take()
            .ok_or_else(|| NodeError::Authorization("control commit is single-use".into()))?;
        committed = Some(apply()?);
        Ok(())
    })?;
    committed.ok_or_else(|| NodeError::Authorization("control was not committed".into()))
}

/// Controls published by the device-scoped group APIs.
pub(super) enum ChannelControl {
    Reaction(ReactionPayload),
    Recall { target: EventId, wall: u64 },
}

impl Node {
    pub(super) async fn publish_channel_control(
        self: &std::sync::Arc<Self>,
        channel: ConversationId,
        action: ChannelControl,
        authorize: impl FnOnce(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError>
        + Send,
    ) -> Result<(), NodeError> {
        let (members, epoch) = {
            let book = self.channels.lock().expect("channels mutex not poisoned");
            let state = book
                .state(&channel)
                .ok_or_else(|| NodeError::Channel(format!("unknown channel {channel:?}")))?;
            if !self.channel_identity_is_current(state)? {
                return Err(NodeError::Channel("not a channel member".into()));
            }
            (state.recipient_members(), state.epoch())
        };
        let (kind, plaintext, label) = match &action {
            ChannelControl::Reaction(payload) => (EventKind::React, payload.encode(), "reaction"),
            ChannelControl::Recall { target, .. } => (
                EventKind::Delete,
                DeletePayload { target: *target }.encode(),
                "recall",
            ),
        };
        let sealed = SealedPayload::seal(&self.identity, &members, &plaintext)
            .map_err(|error| NodeError::Channel(format!("{label} seal failed: {error}")))?;
        commit_control_if(authorize, || {
            let _membership = self
                .channel_membership_commit
                .lock()
                .expect("channel membership commit lock");
            {
                let book = self.channels.lock().expect("channels lock");
                let state = book
                    .state(&channel)
                    .ok_or_else(|| NodeError::Channel("unknown channel".into()))?;
                if state.epoch() != epoch || !self.channel_identity_is_current(state)? {
                    return Err(NodeError::Channel(
                        "channel membership changed; retry the operation".into(),
                    ));
                }
            }
            if let ChannelControl::Recall { target, wall } = &action {
                let now = self.expiry_now();
                let source = self.account_group_action_target(
                    channel,
                    &MessageActionInput::Recall { target: *target },
                )?;
                if source
                    .is_none_or(|row| row.expires_at_ms.is_some_and(|deadline| deadline <= now))
                    || (now.saturating_sub(*wall) > RECALL_WINDOW_MS
                        && self.group_message_rule(channel, *target)?.is_none())
                {
                    return Err(NodeError::Channel(
                        "recall window or message expired".into(),
                    ));
                }
            }
            self.append_event(channel, kind, sealed.encode())?;
            if let ChannelControl::Recall { target, wall } = &action {
                self.record_my_recall(channel, *target, *wall)?;
            }
            Ok(())
        })?;
        self.distribute_channel(channel, &members).await;
        Ok(())
    }

    /// No locking, appending or I/O: the integration owner retains the immutable
    /// membership/log view and supplies the original source metadata snapshot.
    pub(in crate::node) fn prepare_channel_message_action_locked(
        &self,
        group: ConversationId,
        log: &PersistentEventLog,
        projection: &ChannelMembershipProjection,
        input: &MessageActionInput,
        admission: MessageActionAdmission,
    ) -> Result<PreparedMessageAction, NodeError> {
        let MessageActionAdmission {
            own,
            target,
            admitted_at_ms,
        } = admission;
        let state = projection
            .state
            .as_ref()
            .ok_or_else(|| NodeError::Channel("unknown channel".into()))?;
        let source =
            Self::public_account_group_source(group, projection, &self.identity.public(), &own)
                .ok_or_else(|| NodeError::Channel("not a channel member".into()))?;
        if !matches!(
            source.role,
            AccountGroupRole::Member | AccountGroupRole::Owner
        ) || own.public() != self.identity.public()
        {
            return Err(NodeError::Channel("not a channel member".into()));
        }
        if let Some(target) = &target
            && log.get(&target.original.id)?.as_ref() != Some(&target.original)
        {
            return Err(NodeError::Channel(
                "recall original event is reconciling".into(),
            ));
        }
        let (mut parents, lamport) = log.prepare(&group).map_err(NodeError::Log)?;
        if let MessageActionInput::ExtendedRecall { target, .. } = input {
            parents.push(*target);
            parents.sort();
            parents.dedup();
        }
        let witness = MessageActionWitness {
            own,
            target,
            parents: parents.clone(),
            admitted_at_ms,
        };
        let (kind, plaintext, recall) = expected_payload(group, input, &witness)?;
        let recipients = state.recipient_members();
        let sealed = SealedPayload::seal(&self.identity, &recipients, &plaintext)
            .map_err(|error| NodeError::Channel(format!("message action seal failed: {error}")))?;
        let seq = log
            .next_sequence(
                &group,
                &Author::from_ed25519(self.identity.public().ed25519_pub),
            )
            .map_err(NodeError::Log)?;
        let event = Event::new(
            &self.identity,
            group,
            seq,
            parents,
            lamport,
            admitted_at_ms,
            kind,
            sealed.encode(),
        );
        if !super::session::event_fits_frame(&event) {
            return Err(NodeError::InvalidInput(
                "message action exceeds supported frame".into(),
            ));
        }
        validate_self_payload(&self.identity, input, &witness, &event, &recipients)?;
        Ok(PreparedMessageAction {
            event,
            witness,
            recall,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        eventlog::{Author, ConversationId, Event, EventId, EventKind},
        identity::device::DeviceIdentity,
        node::recall::RECALL_WINDOW_MS,
    };

    fn target(identity: &DeviceIdentity, group: ConversationId, kind: EventKind) -> Event {
        Event::new(
            identity,
            group,
            1,
            vec![EventId::new([3; 32])],
            2,
            1_000,
            kind,
            vec![],
        )
    }

    #[test]
    fn control_dispatch_requires_a_successful_single_use_commit() {
        assert!(matches!(
            commit_control_if::<()>(|_| Ok(()), || panic!("skipped commit was executed")),
            Err(NodeError::Authorization(_))
        ));
        assert!(
            commit_control_if::<()>(
                |commit| {
                    let _ = commit();
                    Ok(())
                },
                || Err(NodeError::InvalidInput("rejected".into()))
            )
            .is_err()
        );
        let mut writes = 0;
        let result = commit_control_if(
            |commit| {
                commit()?;
                commit()
            },
            || {
                writes += 1;
                Ok(())
            },
        );
        assert!(matches!(result, Err(NodeError::Authorization(_))));
        assert_eq!(writes, 1);
    }

    #[test]
    fn recall_rejects_target_from_another_group() {
        let identity = DeviceIdentity::generate();
        let group = ConversationId::new([1; 32]);
        let event = target(&identity, ConversationId::new([2; 32]), EventKind::Message);
        assert!(validate_recall_target(group, event.author, &event, false, None, 1_001).is_err());
    }

    #[test]
    fn recall_rejects_a_different_device_author() {
        let identity = DeviceIdentity::generate();
        let other = DeviceIdentity::generate();
        let group = ConversationId::new([1; 32]);
        let event = target(&identity, group, EventKind::Message);
        let author = Author::from_ed25519(other.public().ed25519_pub);
        assert!(validate_recall_target(group, author, &event, false, None, 1_001).is_err());
    }

    #[test]
    fn recall_keeps_original_two_minute_window() {
        let identity = DeviceIdentity::generate();
        let group = ConversationId::new([1; 32]);
        let event = target(&identity, group, EventKind::Message);
        assert!(
            validate_recall_target(
                group,
                event.author,
                &event,
                false,
                None,
                1_000 + RECALL_WINDOW_MS
            )
            .is_ok()
        );
        assert!(
            validate_recall_target(
                group,
                event.author,
                &event,
                false,
                None,
                1_001 + RECALL_WINDOW_MS
            )
            .is_err()
        );
    }

    #[test]
    fn recall_rejects_expired_source_at_admission() {
        let identity = DeviceIdentity::generate();
        let group = ConversationId::new([1; 32]);
        let event = target(&identity, group, EventKind::Message);
        assert!(
            validate_recall_target(group, event.author, &event, false, Some(1_001), 1_001).is_err()
        );
    }

    #[test]
    fn recall_requires_validation_for_file_manifests() {
        let identity = DeviceIdentity::generate();
        let group = ConversationId::new([1; 32]);
        let event = target(&identity, group, EventKind::FileManifest);
        assert!(validate_recall_target(group, event.author, &event, true, None, 1_001).is_ok());
        assert!(validate_recall_target(group, event.author, &event, false, None, 1_001).is_err());
    }
}
