//! Retry-safe message acceptance shared by local integrations and ordinary sends.
use super::delivery_store::{DeliveryTransaction, RequestRecord};
use super::node::now_millis;
use super::*;
use crate::eventlog::event::{Author, ConversationId, Event, EventId, EventKind};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum MessageDestination {
    Account(String),
    Channel(ConversationId),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutgoingMessageRequest {
    pub request_id: [u8; 32],
    pub destination: MessageDestination,
    pub text: Vec<u8>,
    pub reply_to: Option<EventId>,
    pub expires_at_ms: Option<u64>,
    /// Optional pre-framed message body. None preserves the legacy text path.
    pub body: Option<Vec<u8>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageAcceptance {
    pub message_id: EventId,
    pub duplicate: bool,
}

impl OutgoingMessageRequest {
    fn digest(&self) -> [u8; 32] {
        use sha2::{Digest, Sha256};
        let content = bincode::serialize(&(
            &self.destination,
            &self.text,
            self.reply_to,
            self.expires_at_ms,
            &self.body,
        ))
        .expect("message request encoding");
        Sha256::digest(content).into()
    }
}

impl Node {
    /// The callback must run the supplied synchronous operation exactly once while
    /// retaining the host's authorization guard, and propagate its error.
    pub async fn enqueue_message_once_if(
        &self,
        request: &OutgoingMessageRequest,
        mut authorize: impl FnMut(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError>,
    ) -> Result<MessageAcceptance, NodeError> {
        let _serial = self.outgoing_requests_gate.lock().await;
        authorize(&mut || Ok(()))?;
        let digest = request.digest();
        let existing = self
            .delivery
            .lock()
            .expect("delivery lock")
            .request(&request.request_id)
            .cloned();
        if let Some(existing) = existing {
            let mut acceptance = None;
            authorize(&mut || {
                if existing.digest != digest {
                    return Err(NodeError::RequestConflict);
                }
                acceptance = Some(MessageAcceptance {
                    message_id: existing.message_id,
                    duplicate: true,
                });
                Ok(())
            })?;
            return acceptance.ok_or_else(|| {
                NodeError::Authorization("authorization did not execute lookup".into())
            });
        }
        if let Some(reply_to) = request.reply_to
            && !self.integration_reply_retained(&request.destination, reply_to)?
        {
            return Err(NodeError::InvalidInput(
                "reply target is not retained within the most recent 500 records per destination history".into(),
            ));
        }
        super::expiry_policy::validate_outgoing(request.expires_at_ms)?;
        let wrapped = crate::expiry::wrap(
            &request.body.clone().unwrap_or_else(|| {
                MessageBody::new(request.text.clone(), request.reply_to).encode()
            }),
            request.expires_at_ms,
        );
        let record = RequestRecord {
            request_id: request.request_id,
            digest,
            destination: request.destination.clone(),
            message_id: EventId::new([0; 32]),
            accepted_at_ms: now_millis(),
        };
        let message_id = match &request.destination {
            MessageDestination::Account(target) => {
                self.enqueue_account_inner(target, wrapped, Some(record), &mut authorize)
                    .await?
            }
            MessageDestination::Channel(channel) => {
                self.enqueue_channel_body_if(*channel, wrapped, Some(record), &mut authorize)?
            }
        };
        Ok(MessageAcceptance {
            message_id,
            duplicate: false,
        })
    }

    /// Bounded admission lookup: at most 500 records per plaintext sidecar.
    /// This validates a retained destination reference, not read permission or
    /// current content visibility (retained slots can include recalls/own expiry).
    /// Older references are deliberately rejected rather than materializing and
    /// sorting an unbounded conversation on the integration request path.
    fn integration_reply_retained(
        &self,
        destination: &MessageDestination,
        reply_to: EventId,
    ) -> Result<bool, NodeError> {
        const RECENT_RECORDS: usize = 500;
        let conversation = match destination {
            MessageDestination::Account(account) => {
                super::conversation::account_conversation_id(&self.account_id(), account)
            }
            MessageDestination::Channel(channel) => *channel,
        };
        let channel_seq = match destination {
            MessageDestination::Channel(_) => self
                .log
                .lock()
                .expect("log lock")
                .repository()?
                .header(&reply_to)?
                .filter(|event| {
                    event.conversation == conversation && event.author.user_id() == self.user_id()
                })
                .map(|event| event.seq),
            MessageDestination::Account(_) => None,
        };
        for kind in [1, 2, 3] {
            let mut before = None;
            let mut remaining = RECENT_RECORDS;
            while remaining > 0 {
                let limit = super::transcript_repository::TranscriptPageLimit::new(
                    remaining.min(128),
                    8 * 1024 * 1024,
                )?;
                let page = match kind {
                    1 => self
                        .sentlog
                        .lock()
                        .expect("sent mutex")
                        .header_reverse_scan_page(&conversation, before, limit)?,
                    2 => self
                        .received
                        .lock()
                        .expect("received mutex")
                        .header_reverse_scan_page(&conversation, before, limit)?,
                    _ => self
                        .received_files
                        .lock()
                        .expect("files mutex")
                        .header_reverse_scan_page(&conversation, before, limit)?,
                };
                remaining -= page.rows.len();
                for header in page.rows {
                    let matches = if kind == 1 {
                        match destination {
                            MessageDestination::Account(_) => header.logical_id == Some(reply_to),
                            MessageDestination::Channel(_) => Some(header.sequence) == channel_seq,
                        }
                    } else {
                        let original =
                            EventId::new(header.key.as_slice().try_into().map_err(|_| {
                                crate::eventlog::LogError::CorruptFile(
                                    "invalid reply identity".into(),
                                )
                            })?);
                        let id =
                            if kind == 2 && matches!(destination, MessageDestination::Account(_)) {
                                header.logical_id.unwrap_or(original)
                            } else {
                                original
                            };
                        id == reply_to
                            && !header.deadline.is_some_and(|deadline| {
                                self.recipient_metadata_expired(
                                    deadline,
                                    original,
                                    header.wall_clock,
                                )
                            })
                    };
                    if matches {
                        return Ok(true);
                    }
                }
                let Some(next) = page.next else {
                    break;
                };
                before = Some(next);
            }
        }
        Ok(false)
    }

    /// Capture the authorization scope and accepted message from one ledger entry.
    pub fn message_request_receipt(
        &self,
        request_id: &[u8; 32],
    ) -> Option<(MessageDestination, MessageAcceptance)> {
        self.delivery
            .lock()
            .expect("delivery lock")
            .request(request_id)
            .map(|record| {
                (
                    record.destination.clone(),
                    MessageAcceptance {
                        message_id: record.message_id,
                        duplicate: true,
                    },
                )
            })
    }

    pub fn message_request_status(
        &self,
        request_id: &[u8; 32],
    ) -> Result<Option<MessageAcceptance>, NodeError> {
        Ok(self
            .message_request_receipt(request_id)
            .map(|(_, acceptance)| acceptance))
    }

    pub fn message_request_destination(
        &self,
        request_id: &[u8; 32],
    ) -> Result<Option<MessageDestination>, NodeError> {
        Ok(self
            .message_request_receipt(request_id)
            .map(|(destination, _)| destination))
    }

    pub async fn flush_accepted_message(
        self: &std::sync::Arc<Self>,
        destination: &MessageDestination,
        message_id: EventId,
    ) {
        match destination {
            MessageDestination::Account(_) => self.flush_delivery(message_id).await,
            MessageDestination::Channel(channel) => {
                self.flush_accepted_channel_message(*channel, message_id)
                    .await
            }
        }
    }

    pub(in crate::node) async fn flush_accepted_channel_message(
        self: &std::sync::Arc<Self>,
        channel: ConversationId,
        message_id: EventId,
    ) {
        let ready = {
            let mut store = self.delivery.lock().expect("delivery lock");
            match self.recover_delivery(&mut store) {
                Ok(()) => true,
                Err(error) => {
                    log::warn!("accepted channel delivery recovery deferred: {error}");
                    false
                }
            }
        };
        if !ready {
            return;
        }
        let members = self
            .channels
            .lock()
            .expect("channels lock")
            .state(&channel)
            .map(|s| s.members().to_vec());
        if let Some(members) = members {
            super::session_pool::live_chat(
                self.distribute_channel_message(channel, &members, message_id),
            )
            .await;
        }
    }

    pub(in crate::node) fn enqueue_channel_body_if(
        &self,
        channel: ConversationId,
        wrapped: Vec<u8>,
        request: Option<RequestRecord>,
        authorize: &mut impl FnMut(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError>,
    ) -> Result<EventId, NodeError> {
        self.enqueue_channel_payload_if(channel, wrapped, EventKind::Message, request, authorize)
    }

    /// Prepare the existing sender-key batch while the caller holds membership,
    /// delivery, current channel state and event-log guards. The caller validates
    /// its full source projection and actual channel epoch before entering here.
    /// This syncs retained causal parents but neither appends nor publishes events.
    pub(in crate::node) fn prepare_channel_outgoing_locked(
        &self,
        channel: ConversationId,
        wrapped: Vec<u8>,
        kind: EventKind,
        log: &crate::eventlog::PersistentEventLog,
        state: &crate::channel::ChannelState,
    ) -> Result<(DeliveryTransaction, EventId), NodeError> {
        self.require_live_chat(channel)?;
        let wrapped = if kind == EventKind::FileManifest
            && crate::expiry::split(&wrapped).is_some_and(|(_, body)| body.starts_with(b"MFM5"))
            && !self.channel_image_frame_current(state.members())
        {
            crate::file::manifest::legacy_image_projection(&wrapped).unwrap_or(wrapped)
        } else {
            wrapped
        };
        let (payload, rotation, senders) = state
            .prepare_sender_message(&wrapped)
            .map_err(|e| NodeError::Channel(e.to_string()))?;
        let author = Author::from_ed25519(self.identity.public().ed25519_pub);
        let (mut parents, mut lamport) = log.prepare(&channel).map_err(NodeError::Log)?;
        let mut seq = log
            .next_sequence(&channel, &author)
            .map_err(NodeError::Log)?;
        let clock = now_millis();
        let mut events = Vec::new();
        if let Some(distribution) = rotation {
            let sealed = super::channel::seal_keys_for(
                &self.identity,
                &state.recipient_members(),
                &distribution,
                state.epoch(),
            )
            .map_err(|e| NodeError::Channel(e.to_string()))?;
            let event = Event::new(
                &self.identity,
                channel,
                seq,
                parents,
                lamport,
                clock,
                EventKind::KeyRotation,
                sealed.encode(),
            );
            parents = vec![event.id];
            lamport = lamport
                .checked_add(1)
                .ok_or(NodeError::Log(crate::eventlog::LogError::ClockExhausted))?;
            seq = seq
                .checked_add(1)
                .ok_or(NodeError::Log(crate::eventlog::LogError::SequenceExhausted))?;
            events.push(event);
        }
        // Keep the causal heads during catch-up. Only a complete index can
        // supply an extra signed rule parent. Membership was checked above.
        let ready = match self.recall_index_ready_locked(log, channel) {
            // Projection churn and an obsolete account handle both report
            // StaleCursor. Only the former can skip the optional grant.
            Err(crate::eventlog::LogError::StaleCursor) => {
                self.channel_checkpoints.check_account()?;
                false
            }
            result => result?,
        };
        if ready
            && let Some(rule) = self.group_recall_parent(channel)?
            && !parents.contains(&rule)
        {
            parents.push(rule);
        }
        let event = Event::new(
            &self.identity,
            channel,
            seq,
            parents,
            lamport,
            clock,
            kind,
            payload,
        );
        if !super::session::event_fits_frame(&event) {
            return Err(NodeError::InvalidInput(
                "message exceeds transport frame".into(),
            ));
        }
        let id = event.id;
        events.push(event);
        log.sync().map_err(NodeError::Log)?;
        let transaction = DeliveryTransaction::ChannelOutgoing {
            events,
            sent: super::sentlog::SentEntry {
                conversation: channel,
                seq,
                wall_clock: clock,
                plaintext: wrapped,
            },
            senders,
        };
        Ok((transaction, id))
    }

    pub(in crate::node) fn enqueue_channel_payload_if(
        &self,
        channel: ConversationId,
        wrapped: Vec<u8>,
        kind: EventKind,
        request: Option<RequestRecord>,
        authorize: &mut impl FnMut(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError>,
    ) -> Result<EventId, NodeError> {
        let mut result = None;
        let mut wrapped = Some(wrapped);
        let mut request = request;
        let mut preparation = crate::eventlog::sync::network::PreparationBudget::default();
        authorize(&mut || {
            let _membership = self
                .channel_membership_commit
                .lock()
                .expect("channel membership commit lock");
            {
                let mut store = self.delivery.lock().expect("delivery lock");
                self.recover_delivery(&mut store).map_err(NodeError::Log)?;
            }
            self.prepare_channel_admission(channel, &mut preparation)?;
            // A signed account departure can reach this device before its public
            // control cut. It is a terminal negative, never a replacement for
            // the physical membership and full-identity checks below.
            if matches!(
                self.account_group_access(channel)?.role,
                super::AccountGroupRole::Left | super::AccountGroupRole::Dissolved
            ) {
                return Err(NodeError::Channel("not an active channel member".into()));
            }
            let mut store = self.delivery.lock().expect("delivery lock");
            self.recover_delivery(&mut store).map_err(NodeError::Log)?;
            let wrapped = wrapped
                .take()
                .ok_or_else(|| NodeError::InvalidInput("accept is single-use".into()))?;
            let book = self.channels.lock().expect("channels lock");
            let state = book
                .state(&channel)
                .ok_or_else(|| NodeError::Channel("unknown channel".into()))?;
            if !self.channel_identity_is_current(state)?
                || state.pending_invite()
                || state.is_dissolved()
            {
                return Err(NodeError::Channel("not an active channel member".into()));
            }
            let log = self.log.lock().expect("log lock");
            let (mut transaction, id) =
                self.prepare_channel_outgoing_locked(channel, wrapped, kind, &log, state)?;
            drop(log);
            if let Some(mut record) = request.take() {
                record.message_id = id;
                record.accepted_at_ms = now_millis();
                transaction = DeliveryTransaction::Requested {
                    request: record,
                    transaction: Box::new(transaction),
                };
            }
            self.begin_delivery_intent(&mut store, transaction)
                .map_err(NodeError::Log)?;
            drop(book);
            result = Some(id);
            Ok(())
        })?;
        let id = result.ok_or_else(|| {
            NodeError::Authorization("authorization did not execute acceptance".into())
        })?;
        let mut store = self.delivery.lock().expect("delivery lock");
        if let Err(error) = self.recover_delivery(&mut store) {
            log::warn!("accepted channel message awaits local recovery: {error}");
        }
        drop(store);
        // Acceptance already committed: preparation failure cannot turn its
        // exact returned ID into a retryable send failure. The worker resumes it.
        if let Err(error) = self.prepare_channel_admission(channel, &mut preparation) {
            log::debug!("accepted channel metadata awaits preparation: {error}");
        }
        self.process_channel(channel);
        Ok(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::channel::ChannelMeta;
    use crate::discovery::Announce;
    use crate::eventlog::LogError;
    use crate::identity::{account::Account, device::DeviceIdentity};

    #[tokio::test]
    async fn local_channel_admission_prepares_each_accepted_tail_without_a_worker() {
        let dir = tempfile::tempdir().unwrap();
        let peer = Announce::new_with_account(
            &DeviceIdentity::generate(),
            &Account::generate(),
            "peer",
            9,
        );
        let (node, _, _) = super::super::test_support::node_with_files(
            dir.path(),
            DeviceIdentity::generate(),
            Account::generate(),
            &peer,
        );
        let channel = node
            .create_channel("local admission", vec![])
            .await
            .unwrap();
        for index in 0..4 {
            let body = format!("accepted {index}");
            let id = node
                .enqueue_channel_message_reply_expiring_if(
                    channel,
                    body.as_bytes(),
                    None,
                    None,
                    |commit| {
                        assert!(node.delivery.try_lock().is_ok());
                        commit()
                    },
                )
                .unwrap();
            assert!(node.log.lock().unwrap().get(&id).unwrap().is_some());
            assert!(
                node.channel_checkpoints
                    .current_state(channel)
                    .unwrap()
                    .is_some()
            );
        }
        assert!(
            node.delivery
                .lock()
                .unwrap()
                .pending_transactions()
                .is_empty()
        );
        assert_eq!(node.channel_history(channel, 10).unwrap().len(), 4);
    }

    #[tokio::test]
    async fn local_channel_admission_leaves_a_large_backlog_pending_with_one_budget() {
        use crate::eventlog::sync::network::PreparationBudget;
        let dir = tempfile::tempdir().unwrap();
        let peer = Announce::new_with_account(
            &DeviceIdentity::generate(),
            &Account::generate(),
            "peer",
            9,
        );
        let (node, _, _) = super::super::test_support::node_with_files(
            dir.path(),
            DeviceIdentity::generate(),
            Account::generate(),
            &peer,
        );
        let channel = node
            .create_channel("pending admission", vec![])
            .await
            .unwrap();
        {
            let mut log = node.log.lock().unwrap();
            for _ in 0..129 {
                let (parents, lamport) = log.prepare(&channel).unwrap();
                let event = Event::new(
                    &node.identity,
                    channel,
                    log.next_sequence(
                        &channel,
                        &Author::from_ed25519(node.identity.public().ed25519_pub),
                    )
                    .unwrap(),
                    parents,
                    lamport,
                    0,
                    EventKind::Message,
                    vec![0],
                );
                log.append(event).unwrap();
            }
        }
        let count = || {
            node.storage
                .database()
                .read(|c| {
                    Ok(c.query_row(
                        "SELECT count(*) FROM channel_event_authority WHERE channel=?1",
                        [channel.as_bytes().as_slice()],
                        |row| row.get::<_, i64>(0),
                    )?)
                })
                .unwrap()
        };
        let before = count();
        let mut budget = PreparationBudget::default();
        assert!(matches!(
            node.prepare_channel_admission(channel, &mut budget),
            Err(LogError::StaleCursor)
        ));
        assert!(budget.rows < PreparationBudget::default().rows);
        assert!(usize::try_from(count() - before).unwrap() <= PreparationBudget::default().rows);
        assert!(node.channel_checkpoints.current_state(channel).is_err());
        assert!(
            node.delivery
                .lock()
                .unwrap()
                .pending_transactions()
                .is_empty()
        );
    }

    #[tokio::test]
    async fn two_event_rotation_clock_exhaustion_leaves_wal_and_sender_unchanged() {
        let dir = tempfile::tempdir().unwrap();
        let peer = Announce::new_with_account(
            &DeviceIdentity::generate(),
            &Account::generate(),
            "peer",
            9,
        );
        let (node, _, _) = super::super::test_support::node_with_files(
            dir.path(),
            DeviceIdentity::generate(),
            Account::generate(),
            &peer,
        );
        let channel = crate::channel::new_channel_id();
        let meta = ChannelMeta {
            name: "clock boundary".into(),
            members: vec![node.identity.public()],
            epoch: 0,
            owner: node.user_id(),
        };
        // A valid genesis without a distributed sender key forces the next send
        // to prepare both a KeyRotation and a Message. One clock slot remains.
        let genesis = Event::new(
            &node.identity,
            channel,
            1,
            vec![],
            u64::MAX - 1,
            0,
            EventKind::MembershipChange,
            meta.encode(),
        );
        node.log
            .lock()
            .unwrap()
            .append_durable(genesis.clone())
            .unwrap();
        node.await_channel_metadata(channel).await.unwrap();
        let before_senders = node
            .channels
            .lock()
            .unwrap()
            .state(&channel)
            .unwrap()
            .export_my_senders();
        assert!(before_senders.is_empty());
        assert!(
            node.delivery
                .lock()
                .unwrap()
                .pending_transactions()
                .is_empty()
        );
        let snapshot = || {
            [
                "events.log",
                "sent.log",
                "delivery-transactions.log",
                "delivery-outbox.log",
                "channel.senders",
            ]
            .map(|name| match std::fs::read(dir.path().join(name)) {
                Ok(bytes) => Some(bytes),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
                Err(error) => panic!("cannot snapshot {name}: {error}"),
            })
        };
        let before_files = snapshot();

        let result = node.enqueue_channel_body_if(
            channel,
            b"must not commit".to_vec(),
            None,
            &mut |commit| commit(),
        );

        assert!(matches!(
            result,
            Err(NodeError::Log(LogError::ClockExhausted))
        ));
        assert_eq!(snapshot(), before_files);
        assert!(
            node.delivery
                .lock()
                .unwrap()
                .pending_transactions()
                .is_empty()
        );
        assert_eq!(
            node.channels
                .lock()
                .unwrap()
                .state(&channel)
                .unwrap()
                .export_my_senders(),
            before_senders,
        );
        let log = node.log.lock().unwrap();
        assert_eq!(log.heads(&channel).unwrap(), vec![genesis.id]);
        assert_eq!(log.events(&channel).unwrap().len(), 1);
        assert_eq!(log.prepare(&channel).unwrap().1, u64::MAX);
    }
}
