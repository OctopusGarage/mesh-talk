//! Local message lifecycle: delete a single message, clear a conversation, and prune by
//! age (retention). Split out of `node.rs` (one `impl Node` block per domain).
//!
//! These are LOCAL erases — they rewrite only the private plaintext sidecars
//! ([`SentLog`], [`ReceivedLog`], and the `received_files` store), never the synced event
//! log. The synced log keeps only ciphertext, deduped by event id, so a purged received
//! message is not re-ingested on a later sync, and DM plaintext can't be re-derived (the
//! ratchet key is single-use). The erased content is therefore genuinely gone on this
//! device and cannot be resurrected. Recall (which DOES propagate to peers) lives
//! separately in `recall.rs`.

use super::node::Node;
use crate::eventlog::event::{ConversationId, EventId, EventKind};
use crate::node::NodeError;
use crate::node::conversation::account_conversation_id;
use std::collections::{HashMap, HashSet};

impl Node {
    /// Delete one message in the account conversation with `peer_account_id` (resolves the
    /// conversation id, then [`Self::delete_message`] in the account id space).
    pub fn delete_account_message(
        &self,
        peer_account_id: &str,
        target: EventId,
    ) -> Result<usize, NodeError> {
        let conv = account_conversation_id(&self.account.account_id(), peer_account_id);
        self.delete_message(conv, target, true)
    }

    /// Clear the account conversation with `peer_account_id` (resolves the conversation id).
    pub fn clear_account_conversation(&self, peer_account_id: &str) -> Result<usize, NodeError> {
        let conv = account_conversation_id(&self.account.account_id(), peer_account_id);
        self.clear_conversation(conv)
    }
}

impl Node {
    /// Delete one message from THIS device only (no placeholder, not propagated). `target`
    /// is the logical message id as the UI knows it: for an account conversation that's the
    /// `DmEnvelope` msg id, otherwise the event id. `account` selects which id space to match.
    /// Returns how many sidecar entries were removed (0 if the message wasn't found locally).
    pub fn delete_message(
        &self,
        conv: ConversationId,
        target: EventId,
        account: bool,
    ) -> Result<usize, NodeError> {
        use super::transcript_repository::TranscriptPageLimit;
        let target = self.file_message_logical_id(conv, target)?;
        // Local erasure needs channel identity, not a ready display projection.
        // Preserve retained/archived channels, shared references and legacy RAM
        // state without depending on unrelated channels' publication progress.
        let suppress = if account {
            true
        } else {
            let retained_channel = {
                let log = self.log.lock().expect("log mutex");
                log.repository()?
                    .has_kind(&conv, EventKind::MembershipChange)?
            };
            retained_channel
                || self.channel_shared_reference(conv).is_some()
                || self
                    .channels
                    .lock()
                    .expect("channels mutex")
                    .state(&conv)
                    .is_some()
        };
        let mut delivery = self.delivery.lock().expect("delivery mutex");
        self.recover_delivery(&mut delivery)?;
        let mut aliases = self
            .file_message_identities
            .lock()
            .expect("file identity mutex")
            .aliases(conv, target)?;
        if !aliases.contains(&target) {
            aliases.push(target);
        }
        let mut file_ids = Vec::new();
        let mut media = Vec::new();
        for id in &aliases {
            let row = self
                .received_files
                .lock()
                .expect("files mutex")
                .entry_in(&conv, *id)?;
            if let Some(row) = row
                && self.file_message_row_logical_id(&row)? == target
            {
                file_ids.push(row.event_id);
                if let Some(manifest) = super::files::validated_manifest(&row.plaintext) {
                    media.push(manifest.file_conv());
                }
            }
        }
        delivery.check_file_erasure_capacity(file_ids.iter().map(|id| (conv, *id)))?;
        if suppress {
            self.account_suppression
                .lock()
                .expect("suppression mutex")
                .suppress(conv, target)?;
        }
        for id in &file_ids {
            self.account_suppression
                .lock()
                .expect("suppression mutex")
                .suppress(conv, *id)?;
        }
        self.my_dm_reactions
            .lock()
            .expect("reactions mutex")
            .remove_matching(|c, _, id| Ok(c == conv && (id == target || aliases.contains(&id))))?;
        if delivery.cancel(conv, target)? {
            self.privacy
                .generation
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
        for id in &file_ids {
            let direct = delivery
                .file_card(*id)
                .filter(|file| !file.transfer_mode.is_encrypted())
                .map(|file| file.file_conversation);
            if delivery.erase_file(conv, *id)? {
                if let Some(file) = direct {
                    self.reclaim_inactive_raw_source(&delivery, file);
                }
                self.privacy
                    .generation
                    .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            }
        }
        self.delivery_control_ids
            .lock()
            .expect("control ids mutex")
            .replace(delivery.control_ids());
        // Once erasure facts commit, revoke file keys even if physical row
        // removal later fails and needs a retry.
        // Text erasure has no file keys to revoke. Reconciling unrelated live
        // offers here can fail on concurrent file acceptance (StaleCursor) or
        // unrelated storage reads after the suppression fact already committed.
        if !file_ids.is_empty() {
            self.reseed_live_file_book(&delivery)?;
        }
        let mut removed = 0;
        for kind in [
            super::transcript_repository::RECEIVED,
            super::transcript_repository::FILES,
            super::transcript_repository::SENT,
        ] {
            #[cfg(test)]
            if kind == super::transcript_repository::SENT
                && let Some(hook) = self.before_sent_delete_hook.lock().unwrap().take()
            {
                hook();
            }
            let mut after = None;
            loop {
                let page = match kind {
                    super::transcript_repository::SENT => self
                        .sentlog
                        .lock()
                        .expect("sent mutex")
                        .header_scan_page(Some(&conv), after, TranscriptPageLimit::default())?,
                    super::transcript_repository::RECEIVED => self
                        .received
                        .lock()
                        .expect("received mutex")
                        .header_scan_page(Some(&conv), after, TranscriptPageLimit::default())?,
                    _ => self
                        .received_files
                        .lock()
                        .expect("files mutex")
                        .header_scan_page(Some(&conv), after, TranscriptPageLimit::default())?,
                };
                if page.rows.is_empty() {
                    break;
                }
                let mut ordinals = Vec::new();
                for header in page.rows {
                    after = Some(header.ordinal);
                    let id = if kind == super::transcript_repository::SENT {
                        if account {
                            header.logical_id.unwrap_or(EventId::new([0; 32]))
                        } else {
                            self.sent_header_identity(&header)?
                        }
                    } else {
                        let original =
                            EventId::new(header.key.as_slice().try_into().map_err(|_| {
                                crate::eventlog::LogError::CorruptFile(
                                    "invalid received identity".into(),
                                )
                            })?);
                        if kind == super::transcript_repository::FILES {
                            if file_ids.contains(&original) {
                                target
                            } else {
                                continue;
                            }
                        } else if account {
                            header.logical_id.unwrap_or(original)
                        } else {
                            original
                        }
                    };
                    if id == target {
                        ordinals.push(header.ordinal);
                    }
                }
                removed += match kind {
                    super::transcript_repository::SENT => self
                        .sentlog
                        .lock()
                        .expect("sent mutex")
                        .remove_ordinals(&ordinals)?,
                    super::transcript_repository::RECEIVED => self
                        .received
                        .lock()
                        .expect("received mutex")
                        .remove_ordinals(&ordinals)?,
                    _ => self
                        .received_files
                        .lock()
                        .expect("files mutex")
                        .remove_ordinals(&ordinals)?,
                };
            }
        }
        self.remove_unreferenced_media(media)?;
        Ok(removed)
    }

    /// Clear all locally-stored history for `conversation` (text + file messages, both
    /// directions) from this device. Returns how many sidecar entries were removed.
    pub fn clear_conversation(&self, conversation: ConversationId) -> Result<usize, NodeError> {
        self.remove_matching(|c, _| c == conversation)
    }

    /// Erase an older personal-deletion scope while preserving content whose
    /// signed ancestry proves it followed a currently authorized fresh lifetime.
    /// The caller holds the membership guard and validates these current lifetimes.
    pub(in crate::node) fn clear_channel_conversation_preserving_lifetimes(
        &self,
        conversation: ConversationId,
        fresh: &[super::account_group::MembershipLifetime],
    ) -> Result<usize, NodeError> {
        let mut delivery = self.delivery.lock().expect("delivery lock not poisoned");
        self.recover_delivery(&mut delivery)
            .map_err(NodeError::Log)?;
        // Capture existing orphaned projections before the public cut. New rows
        // arriving after this snapshot must never be mistaken for old history.
        let mut remove = HashSet::new();
        for kind in [
            super::transcript_repository::SENT,
            super::transcript_repository::RECEIVED,
            super::transcript_repository::FILES,
        ] {
            let mut after = None;
            loop {
                let page = match kind {
                    super::transcript_repository::SENT => {
                        self.sentlog.lock().expect("sent mutex").header_scan_page(
                            Some(&conversation),
                            after,
                            super::transcript_repository::TranscriptPageLimit::default(),
                        )?
                    }
                    super::transcript_repository::RECEIVED => self
                        .received
                        .lock()
                        .expect("received mutex")
                        .header_scan_page(
                            Some(&conversation),
                            after,
                            super::transcript_repository::TranscriptPageLimit::default(),
                        )?,
                    _ => self
                        .received_files
                        .lock()
                        .expect("files mutex")
                        .header_scan_page(
                            Some(&conversation),
                            after,
                            super::transcript_repository::TranscriptPageLimit::default(),
                        )?,
                };
                if page.rows.is_empty() {
                    break;
                }
                for header in page.rows {
                    after = Some(header.ordinal);
                    let id = if kind == super::transcript_repository::SENT {
                        self.sent_header_identity(&header)?
                    } else {
                        EventId::new(header.key.as_slice().try_into().map_err(|_| {
                            crate::eventlog::LogError::CorruptFile(
                                "invalid transcript identity".into(),
                            )
                        })?)
                    };
                    remove.insert(id);
                }
            }
        }
        {
            let log = self.log.lock().expect("log mutex not poisoned");
            let mut pending = Vec::new();
            for lifetime in fresh {
                let id = lifetime.acceptance.unwrap_or(lifetime.membership);
                if log
                    .get(&id)?
                    .is_some_and(|event| event.conversation_id == conversation)
                {
                    pending.push(id);
                }
            }
            let events = log.events(&conversation)?;
            let mut children: HashMap<EventId, Vec<EventId>> = HashMap::new();
            for event in &events {
                if matches!(event.kind, EventKind::Message | EventKind::FileManifest) {
                    remove.insert(event.id);
                }
                for parent in &event.parents {
                    children.entry(*parent).or_default().push(event.id);
                }
            }
            // Follow actual signed edges: remote Lamport timestamps need not
            // be honest, and unrelated wall clocks never establish ancestry.
            let mut protected = HashSet::new();
            while let Some(id) = pending.pop() {
                if protected.insert(id)
                    && let Some(children) = children.get(&id)
                {
                    pending.extend(children);
                }
            }
            remove.retain(|id| !protected.contains(id));
        }
        self.remove_matching_events_with_store(
            None,
            |c, _, id| c == conversation && id.is_some_and(|id| remove.contains(&id)),
            &mut delivery,
        )
    }

    /// Retention prune: erase every locally-stored message older than `cutoff_ms`
    /// (`wall_clock < cutoff_ms`) across all conversations. Returns how many entries were
    /// removed. The caller derives the cutoff from the retention setting (now − N days); a
    /// cutoff of 0 removes nothing.
    pub fn prune_older_than(&self, cutoff_ms: u64) -> Result<usize, NodeError> {
        self.remove_matching(|_, wall_clock| wall_clock < cutoff_ms)
    }

    /// Shared erase across all three plaintext sidecars (sent, received, received-files),
    /// keeping only entries for which `keep_removes(conversation, wall_clock)` is false.
    fn remove_matching(
        &self,
        should_remove: impl Fn(ConversationId, u64) -> bool,
    ) -> Result<usize, NodeError> {
        let mut delivery = self.delivery.lock().expect("delivery mutex");
        self.remove_matching_with_store(should_remove, &mut delivery)
    }
    pub(in crate::node) fn clear_account_conversation_with_store(
        &self,
        peer: &str,
        delivery: &mut super::delivery_store::DeliveryStore,
    ) -> Result<usize, NodeError> {
        let conversation = account_conversation_id(&self.account_id(), peer);
        self.remove_matching_with_store(|c, _| c == conversation, delivery)
    }
    fn remove_matching_with_store(
        &self,
        should_remove: impl Fn(ConversationId, u64) -> bool,
        delivery: &mut super::delivery_store::DeliveryStore,
    ) -> Result<usize, NodeError> {
        self.remove_matching_events_with_store(None, |c, wall, _| should_remove(c, wall), delivery)
    }
    pub(super) fn clear_temporary_history(&self, id: ConversationId) -> Result<usize, NodeError> {
        let mut delivery = self.delivery.lock().expect("delivery mutex");
        self.remove_matching_events_with_store(Some(id), |c, _, _| c == id, &mut delivery)
    }
    fn remove_matching_events_with_store(
        &self,
        scope: Option<ConversationId>,
        should_remove: impl Fn(ConversationId, u64, Option<EventId>) -> bool,
        delivery: &mut super::delivery_store::DeliveryStore,
    ) -> Result<usize, NodeError> {
        use super::transcript_repository::{FILES, RECEIVED, SENT, TranscriptPageLimit};
        let channels = if let Some(channel) = scope {
            HashSet::from([channel])
        } else {
            let mut channels: HashSet<_> = self
                .channels
                .lock()
                .expect("channels mutex")
                .channel_ids()
                .into_iter()
                .chain(self.archived_channels.iter().map(|channel| channel.id))
                .collect();
            // Erasure needs known identities even when a retained channel's display
            // projection is pending. Membership events are readable at that boundary.
            {
                let log = self.log.lock().expect("log mutex");
                let repository = log.repository()?;
                for conversation in repository.collect_conversations()? {
                    if repository.has_kind(&conversation, EventKind::MembershipChange)? {
                        channels.insert(conversation);
                    }
                }
            }
            for reference in self
                .group_inventory_references_excluding_local(&channels)
                .into_values()
            {
                let mut id = [0; 32];
                if hex::decode_to_slice(&reference.channel_id, &mut id).is_ok() {
                    channels.insert(ConversationId::new(id));
                }
            }
            channels
        };
        self.recover_delivery(delivery)?;
        let mut after = None;
        let mut additional = 0;
        loop {
            let page = self
                .received_files
                .lock()
                .expect("files mutex")
                .header_scan_page(scope.as_ref(), after, TranscriptPageLimit::default())?;
            if page.rows.is_empty() {
                break;
            }
            for h in page.rows {
                after = Some(h.ordinal);
                let id = EventId::new(h.key.as_slice().try_into().map_err(|_| {
                    crate::eventlog::LogError::CorruptFile("invalid file identity".into())
                })?);
                if should_remove(h.conversation, h.wall_clock, Some(id))
                    && delivery.file_erasure_needs_slot(h.conversation, id)
                {
                    additional += 1;
                    delivery.check_file_erasure_count(additional)?;
                }
            }
        }
        // Suppress signed content even when a crash left no plaintext projection.
        for channel in &channels {
            let log = self.log.lock().expect("log mutex");
            let mut cursor = None;
            loop {
                let page = log.repository()?.headers_page(
                    channel,
                    cursor.as_ref(),
                    crate::eventlog::repository::pages::PageBudget {
                        rows: 128,
                        bytes: 65536,
                    },
                )?;
                for header in page.items {
                    if matches!(header.kind, EventKind::Message | EventKind::FileManifest)
                        && should_remove(*channel, header.wall_clock, Some(header.id))
                    {
                        self.account_suppression
                            .lock()
                            .expect("suppression mutex")
                            .suppress(*channel, header.id)?;
                    }
                }
                cursor = page.next;
                if cursor.is_none() {
                    break;
                }
            }
        }
        let mut removed = 0;
        for kind in [SENT, RECEIVED, FILES] {
            let mut after = None;
            loop {
                let page = match kind {
                    SENT => self.sentlog.lock().expect("sent mutex").header_scan_page(
                        scope.as_ref(),
                        after,
                        TranscriptPageLimit::default(),
                    )?,
                    RECEIVED => self
                        .received
                        .lock()
                        .expect("received mutex")
                        .header_scan_page(scope.as_ref(), after, TranscriptPageLimit::default())?,
                    _ => self
                        .received_files
                        .lock()
                        .expect("files mutex")
                        .header_scan_page(scope.as_ref(), after, TranscriptPageLimit::default())?,
                };
                if page.rows.is_empty() {
                    break;
                }
                let mut ordinals = Vec::new();
                let mut media = Vec::new();
                for h in page.rows {
                    after = Some(h.ordinal);
                    let id = if kind == SENT {
                        h.logical_id.or(if channels.contains(&h.conversation) {
                            Some(self.sent_header_identity(&h)?)
                        } else {
                            None
                        })
                    } else {
                        Some(EventId::new(h.key.as_slice().try_into().map_err(|_| {
                            crate::eventlog::LogError::CorruptFile(
                                "invalid transcript identity".into(),
                            )
                        })?))
                    };
                    if !should_remove(h.conversation, h.wall_clock, id) {
                        continue;
                    }
                    if let Some(id) = id {
                        if kind == FILES
                            || channels.contains(&h.conversation)
                            || h.logical_id.is_some()
                        {
                            self.account_suppression
                                .lock()
                                .expect("suppression mutex")
                                .suppress(h.conversation, h.logical_id.unwrap_or(id))?;
                        }
                        if kind == FILES {
                            let logical = self
                                .file_message_identities
                                .lock()
                                .expect("file identity mutex")
                                .logical_for_ordinal(h.ordinal)?
                                .ok_or_else(|| {
                                    crate::eventlog::LogError::CorruptFile(
                                        "missing file selector".into(),
                                    )
                                })?;
                            self.account_suppression
                                .lock()
                                .expect("suppression mutex")
                                .suppress(h.conversation, logical)?;
                            let direct = delivery
                                .file_card(id)
                                .filter(|file| !file.transfer_mode.is_encrypted())
                                .map(|file| file.file_conversation);
                            if delivery.erase_file(h.conversation, id)? {
                                if let Some(file) = direct {
                                    self.reclaim_inactive_raw_source(delivery, file);
                                }
                                self.privacy
                                    .generation
                                    .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                            }
                            if let Some(file) = h.file_conversation {
                                media.push(file);
                            }
                        }
                    }
                    ordinals.push(h.ordinal);
                }
                removed += match kind {
                    SENT => self
                        .sentlog
                        .lock()
                        .expect("sent mutex")
                        .remove_ordinals(&ordinals)?,
                    RECEIVED => self
                        .received
                        .lock()
                        .expect("received mutex")
                        .remove_ordinals(&ordinals)?,
                    _ => self
                        .received_files
                        .lock()
                        .expect("files mutex")
                        .remove_ordinals(&ordinals)?,
                };
                self.remove_unreferenced_media(media)?;
            }
        }
        self.my_dm_reactions
            .lock()
            .expect("reactions mutex")
            .remove_matching(|conv, wall, target| {
                if should_remove(conv, wall, Some(target)) {
                    return Ok(true);
                }
                self.account_suppression
                    .lock()
                    .expect("suppression mutex")
                    .contains(conv, target)
            })?;
        for (conv, id, clock) in delivery.cancellation_rows() {
            if should_remove(conv, clock, Some(id)) && delivery.cancel(conv, id)? {
                self.privacy
                    .generation
                    .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            }
        }
        self.delivery_control_ids
            .lock()
            .expect("control ids mutex")
            .replace(delivery.control_ids());
        self.reseed_live_file_book(delivery)?;
        Ok(removed)
    }

    pub(in crate::node) fn remove_unreferenced_media(
        &self,
        candidates: Vec<ConversationId>,
    ) -> Result<(), NodeError> {
        if candidates.is_empty() {
            return Ok(());
        }
        for file_conv in candidates {
            let mut after = None;
            let mut live = false;
            loop {
                let page = self
                    .received_files
                    .lock()
                    .expect("files mutex")
                    .file_headers(
                        &file_conv,
                        after,
                        super::transcript_repository::TranscriptPageLimit::default(),
                    )?;
                if page.rows.is_empty() {
                    break;
                }
                for header in page.rows {
                    after = Some(header.ordinal);
                    let row = self
                        .received_files
                        .lock()
                        .expect("files mutex")
                        .row_by_ordinal(header.ordinal)?;
                    if let Some(row) = row
                        && !self.file_message_row_suppressed(&row)?
                    {
                        live = true;
                        break;
                    }
                }
                if live {
                    break;
                }
            }
            if !live {
                super::raw_receive_store::NodeRawReceiveStore::new(self.storage.clone())
                    .remove_unreferenced(&self.raw_receive_claims, file_conv)
                    .map_err(|error| NodeError::Log(error.into()))?;
                self.media
                    .remove(file_conv)
                    .map_err(|e| NodeError::Log(e.into()))?;
            }
        }

        Ok(())
    }
}

#[cfg(test)]
mod personal_scope_tests {
    use super::*;
    use crate::{
        channel::ChannelMeta,
        discovery::Roster,
        eventlog::Event,
        identity::{account::Account, device::DeviceIdentity},
        node::account_group::AccountGroupRole,
    };
    use std::sync::{Arc, Mutex};

    #[tokio::test]
    async fn local_erasure_uses_channel_identity_while_display_projection_is_pending() {
        let dir = tempfile::tempdir().unwrap();
        let identity = DeviceIdentity::generate();
        let account = Account::generate();
        let open = || {
            let (dm, _) = tokio::sync::mpsc::unbounded_channel();
            let (channels, _) = tokio::sync::mpsc::unbounded_channel();
            let (files, _) = tokio::sync::mpsc::unbounded_channel();
            Node::open_with_account(
                DeviceIdentity::from_secret_bytes(
                    identity.secret_bytes().0,
                    identity.secret_bytes().1,
                ),
                Account::from_secret_bytes(account.secret_bytes()),
                Arc::new(Mutex::new(Roster::default())),
                dm,
                channels,
                files,
                &dir.path().join("events.log"),
                &dir.path().join("sent.log"),
                "pw",
            )
            .unwrap()
        };
        let node = open();
        let group = ConversationId::new([43; 32]);
        let remote = DeviceIdentity::generate();
        let genesis = Event::new(
            &remote,
            group,
            1,
            vec![],
            1,
            10,
            EventKind::MembershipChange,
            ChannelMeta {
                name: "Legacy channel".into(),
                members: vec![remote.public()],
                epoch: 0,
                owner: remote.public().user_id(),
            }
            .encode(),
        );
        node.log
            .lock()
            .unwrap()
            .append_durable(genesis.clone())
            .unwrap();
        node.process_channel(group);
        crate::node::test_support::settle_group_metadata(&node, group);
        assert!(
            node.list_channels()
                .unwrap()
                .iter()
                .any(|channel| channel.id == group && channel.archived)
        );
        let message = Event::new(
            &remote,
            group,
            2,
            vec![genesis.id],
            2,
            11,
            EventKind::Message,
            vec![1],
        );
        node.log
            .lock()
            .unwrap()
            .append_durable(message.clone())
            .unwrap();
        node.received
            .lock()
            .unwrap()
            .record(
                group,
                identity.public().user_id(),
                11,
                b"erase this",
                message.id,
            )
            .unwrap();
        {
            let log = node.log.lock().unwrap();
            node.channel_checkpoints
                .project_step_with_budget(
                    log.repository().unwrap(),
                    &node.identity,
                    group,
                    crate::eventlog::sync::network::PreparationBudget {
                        rows: 1,
                        ..Default::default()
                    },
                )
                .unwrap();
        }
        assert!(
            matches!(
                node.list_channels(),
                Err(NodeError::Log(crate::eventlog::LogError::StaleCursor))
            ),
            "real appended source work must leave the display projection pending"
        );

        // Ordinary and unknown conversations must not acquire channel markers,
        // even while an unrelated channel display is pending.
        for conv in [
            crate::node::conversation::dm_conversation_id(&identity.public(), &remote.public()),
            ConversationId::new([45; 32]),
        ] {
            let target = EventId::new(*conv.as_bytes());
            node.received
                .lock()
                .unwrap()
                .record(
                    conv,
                    identity.public().user_id(),
                    12,
                    b"ordinary message",
                    target,
                )
                .unwrap();
            assert_eq!(node.delete_message(conv, target, false).unwrap(), 1);
            assert!(
                !node
                    .account_suppression
                    .lock()
                    .unwrap()
                    .contains(conv, target)
                    .unwrap()
            );
        }
        // Suppression failure must leave plaintext available and propagate.
        node.channel_checkpoints.profile().database().transaction(|c| {
            c.execute_batch("CREATE TRIGGER reject_local_suppression BEFORE INSERT ON transcript_suppression BEGIN SELECT RAISE(ABORT, 'suppression failure'); END;")?;
            Ok(())
        }).unwrap();
        let failure = node.delete_message(group, message.id, false).unwrap_err();
        assert!(
            matches!(
                failure,
                NodeError::Log(crate::eventlog::LogError::Database(_))
            ),
            "suppression database failure must propagate: {failure}"
        );
        assert_eq!(node.received.lock().unwrap().entries(&group).len(), 1);
        assert!(
            !node
                .account_suppression
                .lock()
                .unwrap()
                .contains(group, message.id)
                .unwrap()
        );
        node.channel_checkpoints
            .profile()
            .database()
            .transaction(|c| {
                c.execute_batch("DROP TRIGGER reject_local_suppression;")?;
                Ok(())
            })
            .unwrap();
        assert_eq!(node.delete_message(group, message.id, false).unwrap(), 1);
        assert!(node.received.lock().unwrap().entries(&group).is_empty());
        assert!(
            node.account_suppression
                .lock()
                .unwrap()
                .contains(group, message.id)
                .unwrap()
        );
        // Retain two signed messages with no plaintext projection. Retention
        // and clear-history must suppress them even while the roster is stale.
        let retained = [12, 13].map(|wall_clock| {
            let event = Event::new(
                &remote,
                group,
                wall_clock - 9,
                vec![message.id],
                wall_clock - 9,
                wall_clock,
                EventKind::Message,
                vec![1],
            );
            let id = event.id;
            node.log.lock().unwrap().append_durable(event).unwrap();
            id
        });
        let suppressed = |node: &Node, id| {
            node.account_suppression
                .lock()
                .unwrap()
                .contains(group, id)
                .unwrap()
        };
        assert_eq!(node.prune_older_than(13).unwrap(), 0);
        assert!(suppressed(&node, retained[0]));
        assert!(!suppressed(&node, retained[1]));
        assert_eq!(node.clear_conversation(group).unwrap(), 0);
        assert!(suppressed(&node, retained[1]));
        drop(node);
        let restored = open();
        assert!(retained.into_iter().all(|id| suppressed(&restored, id)));
        assert!(
            restored
                .account_suppression
                .lock()
                .unwrap()
                .contains(group, message.id)
                .unwrap()
        );
        assert!(restored.received.lock().unwrap().entries(&group).is_empty());
        // The same signed event remains retained; erasure never removes sync history.
        assert!(
            restored
                .log
                .lock()
                .unwrap()
                .get(&message.id)
                .unwrap()
                .is_some()
        );
    }

    #[tokio::test]
    async fn late_group_clear_preserves_only_fresh_lifetime_ancestry() {
        let dir = tempfile::tempdir().unwrap();
        let (dm, _) = tokio::sync::mpsc::unbounded_channel();
        let (channels, _) = tokio::sync::mpsc::unbounded_channel();
        let (files, _) = tokio::sync::mpsc::unbounded_channel();
        let node = Node::open_with_account(
            DeviceIdentity::generate(),
            Account::generate(),
            Arc::new(Mutex::new(Roster::default())),
            dm,
            channels,
            files,
            &dir.path().join("events.log"),
            &dir.path().join("sent.log"),
            "pw",
        )
        .unwrap();
        let owner = DeviceIdentity::generate();
        let group = ConversationId::new([42; 32]);
        let meta = |epoch| ChannelMeta {
            name: "Scope proof".into(),
            members: vec![owner.public(), node.identity.public()],
            epoch,
            owner: owner.public().user_id(),
        };
        let genesis = Event::new(
            &owner,
            group,
            1,
            vec![],
            1,
            10,
            EventKind::MembershipChange,
            meta(0).encode(),
        );
        let old = Event::new(
            &node.identity,
            group,
            1,
            vec![genesis.id],
            2,
            10,
            EventKind::Message,
            vec![1],
        );
        let leave = Event::new(
            &node.identity,
            group,
            2,
            vec![old.id],
            3,
            10,
            EventKind::ChannelLeave,
            vec![],
        );
        let rejoin = Event::new(
            &owner,
            group,
            2,
            vec![leave.id],
            4,
            10,
            EventKind::MembershipChange,
            meta(2).encode_invitation(),
        );
        let accept = Event::new(
            &node.identity,
            group,
            3,
            vec![rejoin.id],
            5,
            10,
            EventKind::ChannelAccept,
            vec![],
        );
        let fresh = Event::new(
            &node.identity,
            group,
            4,
            vec![accept.id],
            6,
            10,
            EventKind::Message,
            vec![2],
        );
        // This late-arriving old branch has a larger wall clock, but no fresh
        // membership ancestor. Wall clocks are never scope evidence.
        let stale_branch = Event::new(
            &owner,
            group,
            3,
            vec![old.id],
            3,
            u64::MAX,
            EventKind::Message,
            vec![3],
        );
        for event in [
            &genesis,
            &old,
            &leave,
            &rejoin,
            &accept,
            &fresh,
            &stale_branch,
        ] {
            node.log
                .lock()
                .unwrap()
                .append_durable(event.clone())
                .unwrap();
        }
        node.process_channel(group);
        crate::node::test_support::settle_group_metadata(&node, group);
        let access = node.account_group_access(group).unwrap();
        assert_eq!(access.role, AccountGroupRole::Member);
        let lifetime = access
            .sources
            .iter()
            .find(|source| source.device == node.identity.public())
            .unwrap()
            .lifetime
            .clone();
        assert_eq!(lifetime.membership, rejoin.id);
        assert_eq!(lifetime.acceptance, Some(accept.id));
        for event in [&old, &fresh] {
            node.sentlog
                .lock()
                .unwrap()
                .record(
                    group,
                    event.seq,
                    event.wall_clock,
                    if event.id == old.id { b"old" } else { b"fresh" },
                )
                .unwrap();
        }
        for event in [&stale_branch, &fresh] {
            node.received
                .lock()
                .unwrap()
                .record(
                    group,
                    owner.public().user_id(),
                    event.wall_clock,
                    if event.id == fresh.id {
                        b"fresh received"
                    } else {
                        b"old received"
                    },
                    event.id,
                )
                .unwrap();
        }
        let _membership = node.channel_membership_commit.lock().unwrap();
        node.clear_channel_conversation_preserving_lifetimes(group, &[lifetime])
            .unwrap();
        let sent = node.sentlog.lock().unwrap().entries(&group);
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].plaintext, b"fresh");
        let received = node.received.lock().unwrap().entries(&group);
        assert_eq!(received.len(), 1);
        assert_eq!(received[0].event_id, fresh.id);
        let suppression = node.account_suppression.lock().unwrap();
        assert!(suppression.contains(group, old.id).unwrap());
        assert!(suppression.contains(group, stale_branch.id).unwrap());
        assert!(!suppression.contains(group, fresh.id).unwrap());
        drop(suppression);
        drop(_membership);
        let dissolve = Event::new(
            &owner,
            group,
            4,
            vec![fresh.id, stale_branch.id],
            7,
            10,
            EventKind::ChannelDissolve,
            vec![],
        );
        node.log.lock().unwrap().append_durable(dissolve).unwrap();
        node.process_channel(group);
        crate::node::test_support::settle_group_metadata(&node, group);
        let closed = node.account_group_access_with_closed(group).unwrap();
        assert_eq!(closed.role, AccountGroupRole::Dissolved);
        assert_eq!(closed.sources.len(), 1);
        assert_eq!(closed.sources[0].lifetime.membership, rejoin.id);
        assert_eq!(closed.sources[0].lifetime.acceptance, Some(accept.id));
        assert!(
            node.account_group_access(group).unwrap().sources.is_empty(),
            "terminal cleanup provenance is never an executable public source"
        );
    }
}
