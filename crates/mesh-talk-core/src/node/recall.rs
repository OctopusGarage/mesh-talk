//! Message recall (unsend): retract a message I sent so it disappears for everyone,
//! within a short window. Recall is ADDITIVE — it appends a `Delete` event that
//! references the target message and propagates exactly like a reaction (DM/account:
//! sealed-box + account fan-out; channel: per-member sealed). It never removes the
//! target from the synced log. At read time `history`/`account_history` collect the
//! recalled ids and render a placeholder. Mirrors `reactions.rs`.
//!
//! Authorization: only the message's own author can recall it. Account recalls bind the
//! claimed sender account to the authenticating peer (like account reactions) and are
//! only honoured when that account is the target message's author; channel recalls are
//! honoured only when the `Delete` event's author equals the target event's author.

mod indexed;
pub(in crate::node) mod policy;
use super::node::{Node, now_millis};
#[cfg(test)]
use crate::eventlog::LogError;
use crate::eventlog::event::{Author, ConversationId, Event, EventId, EventKind};
use crate::node::NodeError;
use crate::node::conversation::account_conversation_id;
#[cfg(test)]
use crate::node::conversation::dm_conversation_id;
use crate::node::dm_envelope::RecallEnvelope;
#[cfg(test)]
use crate::storage::record_log::EncryptedRecordLog;
use bincode::Options;
pub(crate) use indexed::IndexedRecallLog;
use serde::{Deserialize, Serialize};
#[cfg(test)]
use std::collections::HashMap;
#[cfg(test)]
use std::collections::HashSet;
#[cfg(test)]
use std::path::Path;

/// How long after sending a message it may still be recalled (WeChat's 2 minutes).
pub const RECALL_WINDOW_MS: u64 = 2 * 60 * 1000;

const RECALL_LOG_MAGIC: &[u8; 6] = b"MTRECL";

/// The plaintext payload of a channel/DM `Delete` event: the message being recalled.
/// Sealed like a reaction before it ships.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeletePayload {
    pub target: EventId,
}

impl DeletePayload {
    pub fn encode(&self) -> Vec<u8> {
        bincode::DefaultOptions::new()
            .with_fixint_encoding()
            .serialize(self)
            .expect("delete payload serializes")
    }
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        bincode::DefaultOptions::new()
            .with_fixint_encoding()
            .reject_trailing_bytes()
            .deserialize(bytes)
            .ok()
    }
}

/// One of OUR OWN recalls, recorded durably. Our recall payloads are sealed to peers, so
/// we can't recover them from our own log after restart — this is how `history` keeps
/// showing our recalled messages as placeholders across restarts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecallMark {
    pub conversation: ConversationId,
    pub target: EventId,
    pub wall_clock: u64,
}

/// A local-only, password-encrypted log of our own recalls, indexed by conversation.
#[cfg(test)]
pub struct RecallLog {
    file: EncryptedRecordLog<RecallMark>,
    by_conversation: HashMap<ConversationId, Vec<RecallMark>>,
    revision: u64,
}

#[cfg(test)]
impl RecallLog {
    pub fn open(path: &Path, password: &str) -> Result<Self, LogError> {
        let (file, marks) =
            EncryptedRecordLog::<RecallMark>::open(path, password, RECALL_LOG_MAGIC)?;
        let mut by_conversation: HashMap<ConversationId, Vec<RecallMark>> = HashMap::new();
        for mark in marks {
            by_conversation
                .entry(mark.conversation)
                .or_default()
                .push(mark);
        }
        Ok(Self {
            file,
            revision: by_conversation.values().map(Vec::len).sum::<usize>() as u64,
            by_conversation,
        })
    }

    /// Record one of our own recalls (idempotent per `(conversation, target)` — recalling
    /// the same message twice doesn't grow the log).
    pub fn record(
        &mut self,
        conversation: ConversationId,
        target: EventId,
        wall_clock: u64,
    ) -> Result<(), LogError> {
        let already = self
            .by_conversation
            .get(&conversation)
            .is_some_and(|v| v.iter().any(|m| m.target == target));
        if already {
            return Ok(());
        }
        let mark = RecallMark {
            conversation,
            target,
            wall_clock,
        };
        self.file.append_durable(&mark)?;
        self.revision = self.revision.wrapping_add(1);
        self.by_conversation
            .entry(conversation)
            .or_default()
            .push(mark);
        Ok(())
    }

    /// The targets we ourselves recalled in `conversation`.
    pub fn targets(&self, conversation: &ConversationId) -> Vec<EventId> {
        self.by_conversation
            .get(conversation)
            .map(|v| v.iter().map(|m| m.target).collect())
            .unwrap_or_default()
    }

    /// Own recall tombstones retained for a portable snapshot.
    pub(crate) fn snapshot_marks(&self) -> Vec<RecallMark> {
        let mut marks: Vec<_> = self.by_conversation.values().flatten().cloned().collect();
        marks.sort_by(|a, b| {
            a.conversation
                .as_bytes()
                .cmp(b.conversation.as_bytes())
                .then_with(|| a.target.cmp(&b.target))
        });
        marks
    }
}

#[cfg(test)]
mod recovery_snapshot_tests {
    use super::*;

    #[test]
    fn own_recall_marks_can_be_enumerated_after_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("recalls.log");
        let conversation = ConversationId::new([1; 32]);
        let target = EventId::new([2; 32]);
        RecallLog::open(&path, "pw")
            .unwrap()
            .record(conversation, target, 42)
            .unwrap();
        let reopened = RecallLog::open(&path, "pw").unwrap();
        assert_eq!(
            reopened.snapshot_marks(),
            vec![RecallMark {
                conversation,
                target,
                wall_clock: 42
            }]
        );
    }
}

pub(in crate::node) enum ChannelRecallPreparation {
    Retry(Option<EventId>),
    Preparing,
    Ignored,
    Mark(RecallMark),
}

impl Node {
    pub(in crate::node) fn prepare_channel_recall(
        &self,
        event: &Event,
        author_x: Option<[u8; 32]>,
        content_admitted: bool,
    ) -> Result<ChannelRecallPreparation, NodeError> {
        if !content_admitted
            || event.kind != EventKind::Delete
            || !event.verify_integrity()
            || !event.verify_signature()
        {
            return Ok(ChannelRecallPreparation::Ignored);
        }
        let Some(author_x) = author_x.or_else(|| {
            self.historical_author(event.author.ed25519_pub())
                .map(|p| p.x25519_pub)
        }) else {
            return Ok(ChannelRecallPreparation::Retry(None));
        };
        let Some(payload) = super::channel::SealedPayload::decode(&event.ciphertext)
            .and_then(|sealed| sealed.open(&self.identity, &author_x))
            .and_then(|plain| DeletePayload::decode(&plain))
        else {
            return Ok(ChannelRecallPreparation::Ignored);
        };
        let Some(target) = self
            .log
            .lock()
            .expect("log mutex")
            .repository()?
            .header(&payload.target)?
        else {
            return Ok(ChannelRecallPreparation::Retry(Some(payload.target)));
        };
        if target.author != event.author
            || target.conversation != event.conversation_id
            || !matches!(target.kind, EventKind::Message | EventKind::FileManifest)
        {
            return Ok(ChannelRecallPreparation::Ignored);
        }
        if event.wall_clock < target.wall_clock
            || self.recall_target_expired(
                event.conversation_id,
                payload.target,
                event.wall_clock,
            )?
        {
            return Ok(ChannelRecallPreparation::Ignored);
        }
        if event.wall_clock.saturating_sub(target.wall_clock) > RECALL_WINDOW_MS {
            if !self.recall_index_ready(event.conversation_id)? {
                return Ok(ChannelRecallPreparation::Preparing);
            }
            if !self.unlimited_recall(
                event.conversation_id,
                payload.target,
                false,
                false,
                target.wall_clock,
            )? {
                return Ok(ChannelRecallPreparation::Ignored);
            }
        }
        Ok(ChannelRecallPreparation::Mark(RecallMark {
            conversation: event.conversation_id,
            target: payload.target,
            wall_clock: target.wall_clock,
        }))
    }

    /// Recall (unsend) one of OUR OWN account messages: `target` is the logical msg id from
    /// account history. Fails if the message isn't ours or the 2-minute window has passed.
    /// Fans a `RecallEnvelope` (a `Delete` event) out to every device of `target_account_id`
    /// and our own, then records our own recall durably.
    pub async fn recall_account(
        self: &std::sync::Arc<Self>,
        target_account_id: &str,
        target: EventId,
    ) -> Result<(), NodeError> {
        self.recall_account_if(target_account_id, target, |commit| commit())
            .await
    }

    /// Enclose signed events and local recall projection in host commit authority.
    pub async fn recall_account_if(
        self: &std::sync::Arc<Self>,
        target_account_id: &str,
        target: EventId,
        authorize: impl FnMut(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError> + Send,
    ) -> Result<(), NodeError> {
        self.accept_account_recall_if(target_account_id, target, authorize)?
            .flush()
            .await;
        Ok(())
    }

    /// Check authorship, lifetime and host authority before committing a recall.
    pub fn accept_account_recall_if(
        self: &std::sync::Arc<Self>,
        target_account_id: &str,
        target: EventId,
        mut authorize: impl FnMut(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError>
        + Send,
    ) -> Result<super::AccountControlDispatch, NodeError> {
        authorize(&mut || Ok(()))?;
        let my_account = self.account.account_id();
        let acct_conv = account_conversation_id(&my_account, target_account_id);
        // Sibling copies preserve original account authorship and send time.
        let wall = self
            .private_dm_target_route(target_account_id, target)?
            .filter(|(sender, recipient, _)| {
                sender == &my_account && recipient == target_account_id
            })
            .map(|(_, _, wall)| wall);
        let file = wall.is_none();
        let wall = match wall {
            Some(wall) => Some(wall),
            None => self
                .received_files
                .lock()
                .expect("files mutex")
                .entry_in(&acct_conv, target)?
                .filter(|row| {
                    row.from == self.user_id()
                        && super::files::validated_manifest(&row.plaintext).is_some()
                })
                .map(|row| row.wall_clock),
        };
        let Some(wall) = wall else {
            return Err(NodeError::Channel(
                "can only recall your own message".into(),
            ));
        };
        let already_accepted = self
            .recalls
            .lock()
            .expect("recalls mutex")
            .contains(acct_conv, target)?;
        let check_window = || -> Result<(), NodeError> {
            if already_accepted {
                return Ok(());
            }
            let now = self.expiry_now();
            if self.recall_target_expired(acct_conv, target, now)? {
                return Err(NodeError::Channel("message expired".into()));
            }
            if now.saturating_sub(wall) > RECALL_WINDOW_MS
                && !self.unlimited_recall(acct_conv, target, true, file, wall)?
                && (file || !self.unlimited_recall(acct_conv, target, true, true, wall)?)
            {
                return Err(NodeError::Channel(
                    "the 2-minute recall window has passed".into(),
                ));
            }
            Ok(())
        };
        check_window()?;

        let control = super::dm::AccountControl::Recall(RecallEnvelope::new(
            my_account.clone(),
            target_account_id.to_string(),
            *target.as_bytes(),
        ));
        self.commit_account_control(
            control,
            |commit| {
                authorize(&mut || {
                    check_window()?;
                    commit()
                })
            },
            || {
                {
                    let mut delivery = self.delivery.lock().expect("delivery lock not poisoned");
                    if let Some(file) = delivery.file_card(target) {
                        let active: Vec<_> = file
                            .destinations
                            .iter()
                            .filter(|destination| destination.active)
                            .map(|destination| destination.binding.event_id)
                            .collect();
                        let file_conversation = file.file_conversation;
                        let direct = !file.transfer_mode.is_encrypted();
                        for original in active {
                            delivery.retire_file_destination(target, original)?;
                        }
                        if direct {
                            self.reclaim_inactive_raw_source(&delivery, file_conversation);
                        }
                    }
                }
                self.record_my_recall(acct_conv, target, wall)?;
                self.publish_own_account_recall(target_account_id, target, wall)
            },
        )
    }

    /// Recall (unsend) one of OUR OWN channel messages by its event id. Fails if the message
    /// isn't ours / isn't a message / the window has passed. Seals a `DeletePayload`
    /// per-member (like a channel reaction) as a `Delete` event and distributes it.
    pub async fn recall_channel(
        self: &std::sync::Arc<Self>,
        channel: ConversationId,
        target: EventId,
    ) -> Result<(), NodeError> {
        self.recall_channel_if(channel, target, |commit| commit())
            .await
    }

    /// Enclose signed events and local recall projection in host commit authority.
    pub async fn recall_channel_if(
        self: &std::sync::Arc<Self>,
        channel: ConversationId,
        target: EventId,
        mut authorize: impl FnMut(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError>
        + Send,
    ) -> Result<(), NodeError> {
        authorize(&mut || Ok(()))?;
        // Authorization precedes derived preparation, and the durable callback
        // still rejects a membership change after this bounded continuation.
        self.await_channel_metadata(channel).await?;
        let me = Author::from_ed25519(self.identity.public().ed25519_pub);
        let recallable_file_target = self
            .received_files
            .lock()
            .expect("received files lock")
            .entry_in(&channel, target)?
            .is_some_and(|row| super::files::validated_manifest(&row.plaintext).is_some());
        let wall = {
            let log = self.log.lock().expect("log mutex not poisoned");
            let event = log
                .get(&target)?
                .ok_or_else(|| NodeError::Channel("unknown message".into()))?;
            if event.conversation_id != channel {
                return Err(NodeError::Channel(
                    "recall target belongs to another group".into(),
                ));
            }
            if event.author != me {
                return Err(NodeError::Channel(
                    "can only recall your own message".into(),
                ));
            }
            if event.kind != EventKind::Message
                && !(event.kind == EventKind::FileManifest && recallable_file_target)
            {
                return Err(NodeError::Channel("not a message".into()));
            }
            event.wall_clock
        };
        if self.expiry_now().saturating_sub(wall) > RECALL_WINDOW_MS
            && self.group_message_rule(channel, target)?.is_none()
        {
            return Err(NodeError::Channel(
                "the 2-minute recall window has passed".into(),
            ));
        }

        let action = super::message_actions::ChannelControl::Recall { target, wall };
        self.publish_channel_control(channel, action, authorize)
            .await
    }

    pub(super) fn record_my_recall(
        &self,
        conv: ConversationId,
        target: EventId,
        wall_clock: u64,
    ) -> Result<(), NodeError> {
        self.recalls
            .lock()
            .expect("recalls mutex not poisoned")
            .record_owned(conv, target, wall_clock)
            .map_err(NodeError::Log)?;
        self.file_pull_notify.notify_one();
        self.note_ui_change();
        Ok(())
    }

    pub(super) async fn flush_plain_custody_withdrawals(&self) {
        use futures_util::stream::{self, StreamExt};
        use mesh_talk_protocol::plain_custody::{Frame, Withdrawal};
        let now = now_millis();
        let demand = self
            .recalls
            .lock()
            .expect("recall lock")
            .prepare_withdrawals(now);
        if !matches!(demand, Ok(true)) {
            return;
        }
        let mut relays = {
            let roster = self.roster.lock().expect("roster lock");
            self.post_office_candidates(&roster)
        };
        if !relays.is_empty() {
            let cursor = self
                .file_pull_cursor
                .load(std::sync::atomic::Ordering::Relaxed)
                / 8;
            let offset = cursor % relays.len();
            relays.rotate_left(offset);
        }
        stream::iter(
            relays
                .into_iter()
                .filter(|relay| self.relay_send_allowed(&relay.public))
                .take(3),
        )
        .for_each_concurrent(2, |relay| async move {
            let peer = relay.public.ed25519_pub;
            let pending = self
                .recalls
                .lock()
                .expect("recall lock")
                .withdrawals_for(&peer, now);
            let Ok(pending) = pending else {
                return;
            };
            for (file, expiry) in pending {
                let result = tokio::time::timeout(std::time::Duration::from_secs(5), async {
                    let mut channel = self.privacy_dial(relay.addr, &relay.public).await.ok()?;
                    if !self.relay_send_allowed(&relay.public) || expiry <= now_millis() {
                        return None;
                    }
                    let notice = Withdrawal::issue(&self.account, *file.as_bytes(), expiry);
                    super::session::raw_file::request_custody(
                        &mut channel,
                        &Frame::Withdraw(Box::new(notice)),
                    )
                    .await
                    .ok()
                })
                .await;
                if !matches!(result, Ok(Some(Frame::Withdrawn))) {
                    break;
                }
                if self
                    .recalls
                    .lock()
                    .expect("recall lock")
                    .acknowledge_withdrawal(file, &peer)
                    .is_err()
                {
                    break;
                }
            }
        })
        .await;
    }

    /// Selected-row visibility. The caller supplies the author from its already
    /// authenticated transcript/manifest. Producers persist verified peer recall
    /// marks; account-private claims are read by their exact certified key.
    pub(crate) fn message_recalled_selected(
        &self,
        conversation: ConversationId,
        id: EventId,
        account: Option<&str>,
        author_account: Option<&str>,
    ) -> Result<bool, NodeError> {
        if account
            .is_some_and(|peer| account_conversation_id(&self.account_id(), peer) != conversation)
        {
            return Ok(false);
        }
        let (logical, mut aliases) = {
            let identities = self
                .file_message_identities
                .lock()
                .expect("file identity mutex");
            identities.recall_identity(conversation, id)?
        };
        if !aliases.contains(&logical) {
            aliases.push(logical);
        }
        if !aliases.contains(&id) {
            aliases.push(id);
        }
        for target in aliases {
            if self
                .recalls
                .lock()
                .expect("recalls mutex")
                .contains(conversation, target)?
            {
                return Ok(true);
            }
            if let (Some(peer), Some(author)) = (account, author_account)
                && self.private_dm_recall_selected(peer, target, author)?
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Compatibility enumeration for legacy recall fixtures.
    #[cfg(test)]
    pub(in crate::node) fn recalled_targets_channel(
        &self,
        conv: ConversationId,
    ) -> Result<HashSet<EventId>, NodeError> {
        let mut out = HashSet::new();
        let mut after = None;
        loop {
            let page = self
                .recalls
                .lock()
                .expect("recalls mutex")
                .page(Some(conv), after, 128)?;
            if page.is_empty() {
                break;
            }
            for mark in page {
                after = Some((mark.conversation, mark.target));
                out.insert(mark.target);
            }
        }
        Ok(out)
    }
    #[cfg(test)]
    pub(in crate::node) fn recalled_targets_account(
        &self,
        peer: &str,
    ) -> Result<HashSet<EventId>, NodeError> {
        for author in self.historical_dm_peers() {
            if matches!(author.account_id().as_deref(),Some(a) if a==peer||a==self.account_id()) {
                self.project_private_dm_controls(dm_conversation_id(
                    &self.identity.public(),
                    &author.public(),
                ))?;
            }
        }
        let conv = account_conversation_id(&self.account_id(), peer);
        let mut out = self.recalled_targets_channel(conv)?;
        for (target, actor) in self.private_dm_recall_claims(peer) {
            if let Some((author, _, wall)) = self.private_dm_target_route(peer, target)?
                && actor == author
                && self.private_dm_recall_selected(peer, target, &actor)?
            {
                self.recalls
                    .lock()
                    .expect("recalls mutex")
                    .record(conv, target, wall)?;
                out.insert(target);
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delete_payload_round_trips_and_rejects_trailing() {
        let p = DeletePayload {
            target: EventId::new([9u8; 32]),
        };
        assert_eq!(DeletePayload::decode(&p.encode()), Some(p.clone()));
        let mut junk = p.encode();
        junk.push(0x01);
        assert_eq!(DeletePayload::decode(&junk), None);
    }

    #[test]
    fn recall_log_records_dedups_and_survives_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("recalls.log");
        let conv = ConversationId::new([1u8; 32]);
        let t1 = EventId::new([1u8; 32]);
        let t2 = EventId::new([2u8; 32]);
        {
            let mut r = RecallLog::open(&path, "pw").unwrap();
            r.record(conv, t1, 1000).unwrap();
            r.record(conv, t1, 1000).unwrap(); // duplicate target → no growth
            r.record(conv, t2, 2000).unwrap();
            let mut targets = r.targets(&conv);
            targets.sort_by_key(|e| *e.as_bytes());
            assert_eq!(targets, vec![t1, t2]);
        }
        // Survives reopen (durable, unlike own reactions).
        let r = RecallLog::open(&path, "pw").unwrap();
        assert_eq!(r.targets(&conv).len(), 2);
        assert!(r.targets(&ConversationId::new([9u8; 32])).is_empty());
    }
}

#[cfg(test)]
mod acceptance_tests {
    use super::*;
    use crate::discovery::Announce;
    use crate::identity::{account::Account, device::DeviceIdentity};

    #[tokio::test]
    async fn sibling_recalls_imported_account_message_without_original_device_sentlog() {
        use crate::node::test_support::IndependentPeerRuntime;
        use std::sync::Arc;
        use std::time::Duration;
        let dir = tempfile::tempdir().unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let source_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let sibling_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let account = Account::generate();
        let source_identity = DeviceIdentity::generate();
        let sibling_identity = DeviceIdentity::generate();
        let recipient_identity = DeviceIdentity::generate();
        let recipient_account = Account::generate();
        let source_proof = Announce::new_with_account(
            &source_identity,
            &account,
            "source",
            source_listener.local_addr().unwrap().port(),
        );
        let sibling_proof = Announce::new_with_account(
            &sibling_identity,
            &account,
            "sibling",
            sibling_listener.local_addr().unwrap().port(),
        );
        let recipient_proof = Announce::new_with_account(
            &recipient_identity,
            &recipient_account,
            "recipient",
            listener.local_addr().unwrap().port(),
        );
        let (source, _, _) = super::super::test_support::node_with_files(
            &dir.path().join("source"),
            source_identity,
            Account::from_secret_bytes(account.secret_bytes()),
            &recipient_proof,
        );
        let (sibling, _, _) = super::super::test_support::node_with_files(
            &dir.path().join("sibling"),
            sibling_identity,
            account,
            &recipient_proof,
        );
        let (recipient, mut incoming, _) = super::super::test_support::node_with_files(
            &dir.path().join("recipient"),
            recipient_identity,
            recipient_account,
            &source_proof,
        );
        for (node, folder, proof) in [
            (&source, "source", &source_proof),
            (&sibling, "sibling", &sibling_proof),
            (&recipient, "recipient", &recipient_proof),
        ] {
            node.configure_privacy(
                &dir.path().join(folder),
                "pw",
                proof,
                Arc::new(crate::discovery::DiscoveryVisibility::new(true)),
            )
            .unwrap();
        }
        let mut receiver = IndependentPeerRuntime::start(recipient.clone(), listener).await;
        let mut sender = IndependentPeerRuntime::start(source.clone(), source_listener).await;
        receiver.launch();
        sender.launch();
        let id = source
            .enqueue_to_account(&recipient.account_id(), b"account-owned original", None)
            .await
            .unwrap();
        // Admission and one direct attempt cannot establish the prerequisite
        // for a remote recall. Observe the actual receiver before backfill.
        let original = tokio::time::timeout(Duration::from_secs(60), incoming.recv())
            .await
            .expect("recipient receives the original through the sender's delivery worker")
            .expect("recipient still owns its message stream");
        assert_eq!(original.message_id, Some(id));
        assert_eq!(
            original.from_account.as_deref(),
            Some(source.account_id().as_str())
        );
        assert_eq!(original.text, b"account-owned original");
        let history = recipient.account_history(&source.account_id(), 10).unwrap();
        assert!(
            history
                .iter()
                .any(|entry| entry.id == id && !entry.recalled)
        );
        sender.pause().await;
        sibling
            .import_account_backfill(&source.export_account_backfill().unwrap())
            .unwrap();
        let conversation = account_conversation_id(&sibling.account_id(), &recipient.account_id());
        assert!(
            sibling
                .sentlog
                .lock()
                .unwrap()
                .entries(&conversation)
                .is_empty()
        );
        let imported = sibling
            .account_history(&recipient.account_id(), 10)
            .unwrap();
        assert_eq!(imported[0].id, id);
        assert!(imported[0].from_me);
        let mut linked = IndependentPeerRuntime::start(sibling.clone(), sibling_listener).await;
        linked.launch();
        sibling
            .recall_account(&recipient.account_id(), id)
            .await
            .expect("a certified sibling can recall the account's imported own message");
        tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                if recipient
                    .account_history(&source.account_id(), 10)
                    .unwrap()
                    .iter()
                    .any(|row| {
                        row.id == id
                            && row.recalled
                            && row.text.is_empty()
                            && row.recalled_text.is_none()
                    })
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("external recipient accepts the sibling's account-authorized recall");
        let recalled = sibling
            .account_history(&recipient.account_id(), 10)
            .unwrap();
        assert!(recalled[0].recalled);
        assert_eq!(
            recalled[0].recalled_text.as_deref(),
            Some(b"account-owned original".as_slice())
        );
        linked.stop().await;
        receiver.stop().await;
    }

    #[tokio::test]
    async fn imported_recall_keeps_original_window_and_rejects_foreign_or_wrong_peer() {
        let dir = tempfile::tempdir().unwrap();
        let account = Account::generate();
        let foreign_account = Account::generate();
        let foreign =
            Announce::new_with_account(&DeviceIdentity::generate(), &foreign_account, "foreign", 9);
        let (source, _, _) = super::super::test_support::node_with_files(
            &dir.path().join("source"),
            DeviceIdentity::generate(),
            Account::from_secret_bytes(account.secret_bytes()),
            &foreign,
        );
        let (sibling, _, _) = super::super::test_support::node_with_files(
            &dir.path().join("sibling"),
            DeviceIdentity::generate(),
            account,
            &foreign,
        );
        let own = source.account_id();
        let peer = foreign_account.account_id();
        let personal = account_conversation_id(&own, &own);
        let external = account_conversation_id(&own, &peer);
        let old = EventId::new([51; 32]);
        let incoming = EventId::new([52; 32]);
        let old_wall = now_millis() - RECALL_WINDOW_MS - 10_000;
        let body = super::super::MessageBody::new(b"original".to_vec(), None).encode();
        source
            .sentlog
            .lock()
            .unwrap()
            .record(
                personal,
                1,
                old_wall,
                &super::super::DmEnvelope::new(
                    own.clone(),
                    own.clone(),
                    *old.as_bytes(),
                    body.clone(),
                )
                .encode(),
            )
            .unwrap();
        source
            .received
            .lock()
            .unwrap()
            .record(
                external,
                peer.clone(),
                now_millis(),
                &super::super::DmEnvelope::new(
                    peer.clone(),
                    own.clone(),
                    *incoming.as_bytes(),
                    body,
                )
                .encode(),
                incoming,
            )
            .unwrap();
        sibling
            .import_account_backfill(&source.export_account_backfill().unwrap())
            .unwrap();
        assert!(
            sibling
                .sentlog
                .lock()
                .unwrap()
                .entries(&personal)
                .is_empty()
        );
        assert_eq!(
            sibling.account_history(&own, 10).unwrap()[0].wall_clock,
            old_wall
        );
        assert!(sibling.account_history(&own, 10).unwrap()[0].from_me);
        assert!(!sibling.account_history(&peer, 10).unwrap()[0].from_me);
        assert!(matches!(
            sibling.recall_account(&own, old).await,
            Err(NodeError::Channel(message)) if message.contains("2-minute"),
        ));
        for target in [old, incoming] {
            assert!(matches!(
                sibling.recall_account(&peer, target).await,
                Err(NodeError::Channel(message)) if message.contains("own message"),
            ));
        }
        for conversation in [personal, external] {
            assert!(
                sibling
                    .recalls
                    .lock()
                    .unwrap()
                    .targets(&conversation)
                    .is_empty()
            );
        }
        assert!(
            sibling
                .account_documents(super::super::AccountDocumentDomain::DmRecall, None, 64,)
                .unwrap()
                .items
                .is_empty()
        );
    }

    #[tokio::test]
    async fn rejected_channel_recall_append_does_not_create_tombstone() {
        let dir = tempfile::tempdir().unwrap();
        let own = DeviceIdentity::generate();
        let peer = DeviceIdentity::generate();
        let proof = Announce::new_with_account(&peer, &Account::generate(), "peer", 1);
        let (node, _, _) = super::super::test_support::node_with_files(
            dir.path(),
            own,
            Account::generate(),
            &proof,
        );
        let channel = node.create_channel("local", vec![]).await.unwrap();
        let target = {
            let mut log = node.log.lock().unwrap();
            let (parents, clock) = log.prepare(&channel).unwrap();
            let target = Event::new(
                &node.identity,
                channel,
                100,
                parents,
                clock,
                now_millis(),
                EventKind::Message,
                vec![],
            );
            log.append(target.clone()).unwrap();
            log.append(Event::new(
                &peer,
                channel,
                1,
                vec![target.id],
                u64::MAX,
                now_millis(),
                EventKind::Message,
                vec![],
            ))
            .unwrap();
            target
        };
        // Preserve the send sidecar so the operation reaches the exhausted
        // Lamport clock instead of failing at the earlier expiry check.
        node.sentlog
            .lock()
            .unwrap()
            .record(channel, target.seq, target.wall_clock, b"original")
            .unwrap();
        super::super::test_support::settle_group_metadata(&node, channel);
        let other = node.create_channel("other", vec![]).await.unwrap();
        assert!(matches!(
            node.recall_channel(other, target.id).await,
            Err(NodeError::Channel(reason)) if reason == "recall target belongs to another group"
        ));
        assert!(node.recalls.lock().unwrap().targets(&other).is_empty());
        assert!(matches!(
            node.recall_channel(channel, target.id).await,
            Err(NodeError::Log(LogError::ClockExhausted))
        ));
        assert!(node.recalls.lock().unwrap().targets(&channel).is_empty());
    }
}

#[cfg(test)]
mod selected_lookup_tests {
    use super::*;
    use crate::{
        discovery::Announce,
        identity::{account::Account, device::DeviceIdentity},
    };
    #[test]
    fn selected_recall_lookup_binds_scope_and_authenticated_author() {
        let dir = tempfile::tempdir().unwrap();
        let own = Account::generate();
        let peer = Account::generate();
        let proof = Announce::new_with_account(&DeviceIdentity::generate(), &peer, "peer", 9);
        let (node, _, _) = crate::node::test_support::node_with_files(
            dir.path(),
            DeviceIdentity::generate(),
            Account::from_secret_bytes(own.secret_bytes()),
            &proof,
        );
        let host = account_conversation_id(&own.account_id(), &peer.account_id());
        let selected = EventId::new([19; 32]);
        {
            use crate::storage::database::observations::READ_GUARDS;
            let identities = node.file_message_identities.lock().unwrap();
            let before = READ_GUARDS.get();
            for _ in 0..32 {
                assert_eq!(
                    identities.recall_identity(host, selected).unwrap(),
                    (selected, vec![])
                );
            }
            assert_eq!(READ_GUARDS.get() - before, 32);
        }
        assert!(
            !node
                .message_recalled_selected(
                    host,
                    selected,
                    Some(&peer.account_id()),
                    Some(&own.account_id())
                )
                .unwrap()
        );
        node.publish_own_account_recall(&peer.account_id(), selected, 100)
            .unwrap();
        assert!(
            node.message_recalled_selected(
                host,
                selected,
                Some(&peer.account_id()),
                Some(&own.account_id())
            )
            .unwrap()
        );
        assert!(
            !node
                .message_recalled_selected(
                    host,
                    selected,
                    Some(&peer.account_id()),
                    Some(&peer.account_id())
                )
                .unwrap()
        );
        assert!(
            !node
                .message_recalled_selected(host, selected, Some(&peer.account_id()), None)
                .unwrap()
        );
        assert!(
            !node
                .message_recalled_selected(
                    ConversationId::new([42; 32]),
                    selected,
                    Some(&peer.account_id()),
                    Some(&own.account_id())
                )
                .unwrap()
        );
        node.record_my_recall(host, selected, 100).unwrap();
        assert!(
            node.message_recalled_selected(host, selected, None, None)
                .unwrap()
        );
        assert!(
            !node
                .message_recalled_selected(ConversationId::new([42; 32]), selected, None, None)
                .unwrap()
        );
    }
}
