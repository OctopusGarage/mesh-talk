//! A committed explicit send retains its original source provenance privately.
use super::*;
use crate::eventlog::{Event, EventKind};

impl Node {
    /// Scheduling qualification for settled ordinary publications only. Pending
    /// requests/lookups need live query, forwarding and capability decisions;
    /// Recall and expiring File results likewise keep their existing live path.
    /// This witness contains metadata only and never grants retained custody.
    pub(in crate::node) fn operation_publication_input(
        &self,
        group: ConversationId,
    ) -> Result<Option<[u8; 32]>, NodeError> {
        use sha2::{Digest, Sha256};
        let selected = {
            let journal = self
                .group_operations
                .lock()
                .expect("operation journal mutex");
            if journal.lookups.values().any(|lookup| lookup.group == group) {
                return Ok(None);
            }
            // Match projection selection without copying retained plaintext or
            // allocating a list proportional to the terminal journal history.
            let mut selected = Vec::with_capacity(17);
            for entry in journal.entries.values().filter(|entry| {
                entry.reference.group == group
                    && !journal.legacy_children.contains_key(&entry.reference.id)
            }) {
                if !entry.source {
                    if !entry.terminal() {
                        return Ok(None);
                    }
                    continue;
                }
                selected.push((
                    entry.reference.id,
                    entry.sequence,
                    entry.reference.kind,
                    entry.status.primary_event,
                    entry.status.phase == AccountGroupOperationPhase::Committed,
                    entry.terminal(),
                ));
                selected.sort_by_key(|entry| std::cmp::Reverse(entry.1));
                selected.truncate(16);
            }
            if selected.iter().any(|entry| {
                !entry.5
                    || !matches!(
                        entry.2,
                        AccountGroupOperationKind::Text
                            | AccountGroupOperationKind::Sticker
                            | AccountGroupOperationKind::File
                    )
            }) {
                return Ok(None);
            }
            selected
        };
        let source = {
            let log = self.log.lock().expect("log mutex");
            let Ok(repository) = log.repository() else {
                return Ok(None);
            };
            repository.projection_revisions()?
        };
        let events: Vec<_> = selected
            .iter()
            .filter_map(|&(_, _, kind, primary, committed, _)| {
                primary.filter(|_| committed && kind == AccountGroupOperationKind::File)
            })
            .collect();
        let mut files = Vec::with_capacity(events.len());
        if !events.is_empty() {
            // At most 16 exact keys in projection order. Each owner releases
            // its lock and connection before the next one is consulted.
            let (headers, revision) = {
                let rows = self.received_files.lock().expect("received files mutex");
                (
                    rows.headers_in(&group, &events)?,
                    (rows.revision(), rows.rewrite_revision()),
                )
            };
            if headers.iter().flatten().any(|row| row.deadline.is_some()) {
                return Ok(None);
            }
            let suppressed = self
                .account_suppression
                .lock()
                .expect("suppression mutex")
                .contains_page(group, &events)?;
            let (recalled, recall_revision) = {
                let recalls = self.recalls.lock().expect("recalls mutex");
                (recalls.contains_page(group, &events)?, recalls.revision())
            };
            for (index, row) in headers.into_iter().enumerate() {
                let row = row.map(|row| {
                    (
                        row.ordinal,
                        row.wall_clock,
                        row.plaintext_sha256,
                        row.file_conversation,
                        row.body_bytes,
                    )
                });
                files.push((
                    events[index],
                    row,
                    revision,
                    suppressed[index],
                    (recall_revision, recalled[index]),
                ));
            }
        }
        let encoded = bincode::serialize(&(
            self.account_id(),
            self.identity.public(),
            group,
            selected,
            source,
            files,
        ))
        .map_err(|error| crate::eventlog::LogError::Serialization(error.to_string()))?;
        Ok(Some(Sha256::digest(encoded).into()))
    }

    pub(super) fn account_group_committed_message_event(
        &self,
        reference: &journal::OperationReference,
        status: &AccountGroupOperationStatus,
    ) -> Result<Option<Event>, NodeError> {
        if status.phase != AccountGroupOperationPhase::Committed {
            return Ok(None);
        }
        let kind = match reference.kind {
            AccountGroupOperationKind::Text | AccountGroupOperationKind::Sticker => {
                EventKind::Message
            }
            AccountGroupOperationKind::File => EventKind::FileManifest,
            AccountGroupOperationKind::Reaction => EventKind::React,
            AccountGroupOperationKind::Recall => EventKind::Delete,
            _ => return Ok(None),
        };
        let Some(primary_event) = status.primary_event else {
            return Ok(None);
        };
        let event = self
            .log
            .lock()
            .expect("log mutex")
            .get(&primary_event)?
            .filter(|event| {
                event.conversation_id == reference.group
                    && event.kind == kind
                    && event.author.ed25519_pub() == &reference.executor.device.ed25519_pub
            });
        let Some(event) = event else {
            return Ok(None);
        };
        if reference.kind == AccountGroupOperationKind::File {
            // Projection also runs under the host's existing delivery guard
            // during admission preflight. Use durable lifecycle owners directly;
            // never reacquire delivery or infer retirement from cache contention.
            let suppressed = self
                .account_suppression
                .lock()
                .expect("suppression mutex")
                .contains(reference.group, event.id)?;
            let recalled = self
                .recalls
                .lock()
                .expect("recalls mutex")
                .contains(reference.group, event.id)?;
            if suppressed || recalled {
                return Ok(None);
            }
            let row = self
                .received_files
                .lock()
                .expect("received files mutex")
                .entry_in(&reference.group, event.id)?;
            let Some(row) = row else {
                return Ok(None);
            };
            if row.conversation != reference.group
                || row.from != reference.executor.device.user_id()
                || row.wall_clock != event.wall_clock
                || self.recipient_expired(&row.plaintext, event.id, event.wall_clock)
                || crate::node::files::eligible_manifest_row(&row, Some(&event), None).is_none()
            {
                return Ok(None);
            }
        }
        Ok(Some(event))
    }

    pub(super) fn account_group_committed_recall_mark(
        &self,
        reference: &journal::OperationReference,
        event: &Event,
    ) -> Result<Option<crate::node::recall::RecallMark>, NodeError> {
        if reference.kind != AccountGroupOperationKind::Recall || event.kind != EventKind::Delete {
            return Ok(None);
        }
        let Some(sealed) = crate::node::channel::SealedPayload::decode(&event.ciphertext) else {
            return Ok(None);
        };
        let Some(plaintext) = sealed.open(&self.identity, &self.identity.public().x25519_pub)
        else {
            return Ok(None);
        };
        let Some(payload) = crate::node::recall::DeletePayload::decode(&plaintext) else {
            return Ok(None);
        };
        let target = payload.target;
        if journal::operation_digest(reference.group, &AccountGroupOperation::Recall { target })
            != reference.digest
        {
            return Ok(None);
        }
        if let Some(mark) = self
            .recalls
            .lock()
            .expect("recalls mutex")
            .mark(reference.group, target)?
        {
            return Ok(Some(mark));
        }
        Ok(self
            .log
            .lock()
            .expect("log mutex")
            .get(&target)?
            .filter(|original| {
                original.conversation_id == reference.group && original.author == event.author
            })
            .map(|original| crate::node::recall::RecallMark {
                conversation: reference.group,
                target,
                wall_clock: original.wall_clock,
            }))
    }

    pub(super) fn import_account_group_action_copy(
        &self,
        result: &ResultProjection,
        body: Option<&AccountGroupOperation>,
        source_proof: &crate::discovery::Announce,
    ) -> Result<(), NodeError> {
        if result.status.phase != AccountGroupOperationPhase::Committed {
            return Ok(());
        }
        if result.reference.kind == AccountGroupOperationKind::Recall {
            if !result.valid_message_event()
                || body.is_some_and(|body| {
                    !matches!(body, AccountGroupOperation::Recall { .. })
                        || journal::operation_digest(result.reference.group, body)
                            != result.reference.digest
                })
            {
                return Err(NodeError::Authorization(
                    "invalid committed account recall proof".into(),
                ));
            }
            let mark = result
                .recall_mark
                .as_ref()
                .filter(|_| result.message_event.is_some())
                .ok_or_else(|| {
                    NodeError::Channel("committed account recall proof is reconciling".into())
                })?;
            if result.message_event.as_ref().is_some_and(|event| {
                event.wall_clock.saturating_sub(mark.wall_clock)
                    > crate::node::recall::RECALL_WINDOW_MS
            }) && self
                .group_message_rule(mark.conversation, mark.target)?
                .is_none()
            {
                return Err(NodeError::Channel(
                    "group recall policy is reconciling".into(),
                ));
            }
            // The source already committed the signed public effect. Persist its
            // exact existing tombstone before trimming the requester's intent.
            return self.record_my_recall(mark.conversation, mark.target, mark.wall_clock);
        }
        let Some(
            body @ AccountGroupOperation::React {
                target,
                emoji,
                remove,
            },
        ) = body
        else {
            return Ok(());
        };
        if result.reference.kind != AccountGroupOperationKind::Reaction
            || journal::operation_digest(result.reference.group, body) != result.reference.digest
            || !result.valid_message_event()
        {
            return Err(NodeError::Authorization(
                "invalid committed account action proof".into(),
            ));
        }
        let event = result.message_event.as_ref().ok_or_else(|| {
            NodeError::Channel("committed account action proof is reconciling".into())
        })?;
        let source_certificate = source_proof
            .account_cert
            .as_ref()
            .filter(|certificate| {
                source_proof.verify()
                    && source_proof.public() == result.reference.executor.device
                    && certificate.verify()
                    && certificate.account_ed25519_pub == self.account.public().ed25519_pub
            })
            .cloned()
            .ok_or_else(|| {
                NodeError::Authorization("invalid account reaction source certificate".into())
            })?;
        self.my_dm_reactions
            .lock()
            .expect("reaction projection mutex")
            .record_channel_bound(
                result.reference.group,
                result.reference.executor.device.clone(),
                event.id,
                event.wall_clock,
                crate::node::reaction::ReactionPayload {
                    target: *target,
                    emoji: emoji.clone(),
                    remove: *remove,
                },
                source_certificate,
            )
            .map_err(NodeError::Log)
    }

    pub(super) fn import_account_group_message_copy(
        &self,
        result: &ResultProjection,
        body: Option<&AccountGroupOperation>,
        source_proof: &crate::discovery::Announce,
    ) -> Result<(), NodeError> {
        if result.reference.kind == AccountGroupOperationKind::File {
            if result.status.phase != AccountGroupOperationPhase::Committed {
                return Ok(());
            }
            if !result.valid_message_event() {
                return Err(NodeError::Authorization(
                    "invalid committed File proof".into(),
                ));
            }
            // Retired File receipts preserve immutable terminal status without
            // releasing a decryption key, installing a card or scheduling bytes.
            if result.file_descriptor.is_none() && result.message_event.is_none() {
                return Ok(());
            }
            let descriptor = result.file_descriptor.as_ref().ok_or_else(|| {
                NodeError::Channel("committed File descriptor is reconciling".into())
            })?;
            let event = result
                .message_event
                .as_ref()
                .ok_or_else(|| NodeError::Channel("committed File source is reconciling".into()))?;
            if let Some(body) = body {
                let AccountGroupOperation::Send { message } = body else {
                    return Err(NodeError::Authorization(
                        "invalid original File intent".into(),
                    ));
                };
                let payload =
                    super::file_preparation::GroupFilePayload::decode(message.encoded_body())
                        .filter(|payload| {
                            message.kind == AccountGroupOperationKind::File
                                && message.staged_assets == [payload.logical.checksum]
                        })
                        .ok_or_else(|| {
                            NodeError::Authorization("invalid original File intent".into())
                        })?;
                if journal::operation_digest(result.reference.group, body)
                    != result.reference.digest
                    || !descriptor.valid_for(&result.reference, &payload.logical)
                    || payload
                        .descriptor
                        .as_ref()
                        .is_some_and(|original| original != descriptor)
                {
                    return Err(NodeError::Authorization(
                        "committed File preparation changed".into(),
                    ));
                }
            }
            return self.import_explicit_account_group_file_card(
                &result.reference,
                event,
                descriptor,
                source_proof,
            );
        }
        let Some(AccountGroupOperation::Send { message }) = body else {
            return Ok(());
        };
        if result.status.phase != AccountGroupOperationPhase::Committed {
            return Ok(());
        }
        if !result.valid_message_event()
            || journal::operation_digest(result.reference.group, body.expect("retained send"))
                != result.reference.digest
            || message.kind != result.reference.kind
            || PreparedAccountGroupMessage::from_plaintext(
                message.kind,
                message.encoded_body.clone(),
            )
            .is_none()
        {
            return Err(NodeError::Authorization(
                "invalid committed account message proof".into(),
            ));
        }
        let event = result.message_event.as_ref().ok_or_else(|| {
            NodeError::Channel("committed account message proof is reconciling".into())
        })?;
        self.import_own_account_channel_copy(&crate::node::received_log::ReceivedEntry {
            event_id: event.id,
            conversation: result.reference.group,
            from: result.reference.executor.device.user_id(),
            wall_clock: event.wall_clock,
            plaintext: message.encoded_body.clone(),
        })
    }
}
