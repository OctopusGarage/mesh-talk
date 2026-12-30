//! Durable direct and account-addressed DM enqueue and compatibility send APIs.
use super::conversation::{account_conversation_id, dm_conversation_id};
use super::delivery_store::{DeliveryDestination, DeliveryTransaction, OutgoingDelivery};
use super::node::now_millis;
use super::sentlog::SentEntry;
use super::*;
use crate::discovery::roster::PeerRecord;
use crate::eventlog::event::{Author, ConversationId, Event, EventId, EventKind};
use crate::identity::device::PublicIdentity;

/// Application controls using the historical per-device v1 envelope.
pub(super) enum AccountControl {
    Reaction(ReactionEnvelope),
    Recall(RecallEnvelope),
}

// An explicit device needs no IP address. Account fanout always selects
// destinations from the final authorized snapshot.
enum DmTarget {
    Device(PublicIdentity),
    Account(String),
}

impl Node {
    pub(in crate::node) fn account_fanout_targets(
        &self,
        target_account_id: &str,
    ) -> Vec<PeerRecord> {
        self.select_account_fanout_targets(target_account_id, self.routing_peers())
    }

    pub(super) async fn publish_device_reaction(
        self: &std::sync::Arc<Self>,
        recipient: &str,
        payload: ReactionPayload,
        authorize: impl FnOnce(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError>
        + Send,
    ) -> Result<(), NodeError> {
        let peer = self
            .roster
            .lock()
            .expect("roster mutex not poisoned")
            .get(recipient)
            .cloned()
            .ok_or_else(|| NodeError::UnknownPeer(recipient.to_string()))?;
        let conv = dm_conversation_id(&self.identity.public(), &peer.public);
        let sealed = crate::dm::seal(&self.identity, &peer.public.x25519_pub, &payload.encode())
            .map_err(NodeError::Seal)?;
        super::message_actions::commit_control_if(authorize, || {
            self.append_event(conv, EventKind::React, sealed)?;
            self.record_my_reaction(conv, now_millis(), payload)
        })?;
        self.sync_published_device_events([(peer, conv)]).await;
        Ok(())
    }

    pub(super) async fn publish_account_control(
        self: &std::sync::Arc<Self>,
        control: AccountControl,
        authorize: impl FnOnce(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError>
        + Send,
        commit_effect: impl FnOnce() -> Result<(), NodeError> + Send,
    ) -> Result<(), NodeError> {
        // Sample reaction destinations before host admission. Recalls sample
        // inside the commit and retain their local tombstone on fanout failure.
        let route = match &control {
            AccountControl::Reaction(action) => &action.route,
            AccountControl::Recall(action) => &action.route,
        };
        let select_targets = || self.account_fanout_targets(&route.recipient_account);
        let is_reaction = matches!(control, AccountControl::Reaction(_));
        let reaction_targets = is_reaction.then(select_targets);
        let mut accepted = Vec::new();
        super::message_actions::commit_control_if(authorize, || {
            let targets = reaction_targets.unwrap_or_else(select_targets);
            let failure = self.append_account_controls(&targets, &control, &mut accepted);
            if is_reaction
                && accepted.is_empty()
                && let Some(error) = failure
            {
                return Err(error);
            }
            commit_effect()
        })?;
        self.sync_published_device_events(accepted).await;
        Ok(())
    }

    /// Append each sealed control inside the caller's authorization boundary.
    /// The caller owns the local effect and decides how to handle append failures.
    pub(super) fn append_account_controls(
        &self,
        targets: &[PeerRecord],
        control: &AccountControl,
        accepted: &mut Vec<(PeerRecord, ConversationId)>,
    ) -> Option<NodeError> {
        let own = self.identity.public();
        let (kind, envelope) = match control {
            AccountControl::Reaction(action) => (EventKind::React, action.encode()),
            AccountControl::Recall(action) => (EventKind::Delete, action.encode()),
        };
        let mut last_error = None;
        for peer in targets {
            let conv = dm_conversation_id(&own, &peer.public);
            let result = crate::dm::seal(&self.identity, &peer.public.x25519_pub, &envelope)
                .map_err(NodeError::Seal)
                .and_then(|wire| self.append_event(conv, kind, wire));
            match result {
                Ok(_) => accepted.push((peer.clone(), conv)),
                Err(error) => last_error = Some(error),
            }
        }
        last_error
    }

    /// Prepare the signed device offers from one synchronized log snapshot.
    /// File admission commits all destinations together with the logical message.
    pub(super) fn prepare_dm_manifest_destinations(
        &self,
        peers: &[PeerRecord],
        target_account: Option<&str>,
        clock: u64,
        plaintext: &[u8],
    ) -> Result<Vec<DeliveryDestination>, NodeError> {
        let own = self.identity.public();
        let author = Author::from_ed25519(own.ed25519_pub);
        let mut destinations = Vec::with_capacity(peers.len());
        let log = self.log.lock().expect("log lock not poisoned");
        for peer in peers {
            let conv = dm_conversation_id(&own, &peer.public);
            let (mut parents, lamport) = log.prepare(&conv).map_err(NodeError::Log)?;
            if let Some(peer) = target_account
                && let Some(rule) = self.manifest_recall_parent(peer, conv)?
                && !parents.contains(&rule)
            {
                parents.push(rule);
            }
            let seq = log.next_sequence(&conv, &author).map_err(NodeError::Log)?;
            let wire = crate::dm::seal(&self.identity, &peer.public.x25519_pub, plaintext)
                .map_err(NodeError::Seal)?;
            let event = crate::eventlog::Event::new(
                &self.identity,
                conv,
                seq,
                parents,
                lamport,
                clock,
                EventKind::FileManifest,
                wire,
            );
            if !super::session::event_fits_frame(&event) {
                return Err(NodeError::InvalidInput(
                    "file manifest exceeds transport frame".into(),
                ));
            }
            destinations.push(DeliveryDestination {
                device: peer.public.clone(),
                account: peer.account_id.clone(),
                event,
                receipt_eligible: peer.account_id.is_some()
                    && peer.account_id.as_deref() == target_account
                    && peer.account_id.as_deref() != Some(self.account_id().as_str()),
            });
        }
        log.sync().map_err(NodeError::Log)?;
        Ok(destinations)
    }

    fn select_account_fanout_targets(
        &self,
        target_account_id: &str,
        peers: Vec<PeerRecord>,
    ) -> Vec<PeerRecord> {
        let my_account = self.account_id();
        let me = self.user_id();
        let mut seen = std::collections::HashSet::new();
        peers
            .into_iter()
            .filter(|p| {
                (p.account_id.as_deref() == Some(target_account_id)
                    && target_account_id != my_account)
                    || (p.account_id.as_deref() == Some(my_account.as_str())
                        && self.device_sync_policy().history)
            })
            .filter(|p| p.public.user_id() != me)
            .filter(|p| seen.insert(p.public.user_id()))
            .collect()
    }

    pub async fn send_dm(
        self: &std::sync::Arc<Self>,
        recipient: &str,
        text: &[u8],
    ) -> Result<(), NodeError> {
        self.send_dm_reply(recipient, text, None).await
    }

    /// Preserves the SDK return type. Durable acceptance succeeds even offline.
    pub async fn send_dm_reply(
        self: &std::sync::Arc<Self>,
        recipient: &str,
        text: &[u8],
        reply_to: Option<EventId>,
    ) -> Result<(), NodeError> {
        self.send_dm_reply_if(recipient, text, reply_to, |commit| commit())
            .await
    }

    /// Capture host authority around local grants and final durable acceptance.
    pub async fn send_dm_reply_if(
        self: &std::sync::Arc<Self>,
        recipient: &str,
        text: &[u8],
        reply_to: Option<EventId>,
        mut authorize: impl FnMut(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError>
        + Send,
    ) -> Result<(), NodeError> {
        authorize(&mut || Ok(()))?;
        let device = self
            .routing_peer(recipient)
            .map(|p| p.public)
            .or_else(|| self.privacy.overlay.device(recipient))
            .ok_or_else(|| NodeError::UnknownPeer(recipient.to_string()))?;
        let id = self
            .enqueue_device_dm_if(device, text, reply_to, &mut authorize)
            .await?;
        self.flush_delivery(id).await;
        Ok(())
    }

    /// Accept one logical account message durably without waiting for TCP.
    pub async fn enqueue_to_account(
        &self,
        target: &str,
        text: &[u8],
        reply_to: Option<EventId>,
    ) -> Result<EventId, NodeError> {
        self.enqueue_to_account_if(target, text, reply_to, |accept| accept())
            .await
    }

    /// Calls `authorize` initially, around the synchronous local privacy grant,
    /// and at final WAL acceptance.
    /// For each successful invocation, the callback must execute the supplied
    /// synchronous operation exactly once and propagate its result. The final
    /// operation is single-use; retaining a synchronous owner guard through it
    /// makes authorization and durable acceptance atomic.
    pub async fn enqueue_to_account_if(
        &self,
        target: &str,
        text: &[u8],
        reply_to: Option<EventId>,
        authorize: impl FnMut(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError>,
    ) -> Result<EventId, NodeError> {
        self.enqueue_to_account_expiring_if(target, text, reply_to, None, authorize)
            .await
    }

    /// Durably accept an account message with one absolute UTC deadline.
    pub async fn enqueue_to_account_expiring_if(
        &self,
        target: &str,
        text: &[u8],
        reply_to: Option<EventId>,
        expires_at_ms: Option<u64>,
        authorize: impl FnMut(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError>,
    ) -> Result<EventId, NodeError> {
        super::expiry_policy::validate_outgoing(expires_at_ms)?;
        self.enqueue_account_inner(
            target,
            crate::expiry::wrap(
                &MessageBody::new(text.to_vec(), reply_to).encode(),
                expires_at_ms,
            ),
            None,
            authorize,
        )
        .await
    }

    pub async fn enqueue_protected_to_account_expiring_if(
        &self,
        target: &str,
        text: &[u8],
        reply_to: Option<EventId>,
        expires_at_ms: Option<u64>,
        protection: super::MessageProtection,
        authorize: impl FnMut(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError>,
    ) -> Result<EventId, NodeError> {
        super::expiry_policy::validate_outgoing(expires_at_ms)?;
        self.enqueue_account_inner(
            target,
            crate::expiry::wrap(
                &MessageBody::protected(text.to_vec(), reply_to, protection).encode(),
                expires_at_ms,
            ),
            None,
            authorize,
        )
        .await
    }

    pub async fn enqueue_sticker_to_account(
        &self,
        target: &str,
        sticker_id: &str,
        fallback: &[u8],
    ) -> Result<EventId, NodeError> {
        self.enqueue_sticker_to_account_if(target, sticker_id, fallback, |accept| accept())
            .await
    }

    /// Calls `authorize` initially, around the synchronous local privacy grant,
    /// and at final WAL acceptance.
    /// For each successful invocation, execute the supplied synchronous operation
    /// exactly once and propagate its result; the final WAL operation is single-use.
    pub async fn enqueue_sticker_to_account_if(
        &self,
        target: &str,
        sticker_id: &str,
        fallback: &[u8],
        authorize: impl FnMut(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError>,
    ) -> Result<EventId, NodeError> {
        self.enqueue_sticker_to_account_expiring_if(target, sticker_id, fallback, None, authorize)
            .await
    }

    pub async fn enqueue_sticker_to_account_expiring_if(
        &self,
        target: &str,
        sticker_id: &str,
        fallback: &[u8],
        expires_at_ms: Option<u64>,
        authorize: impl FnMut(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError>,
    ) -> Result<EventId, NodeError> {
        super::expiry_policy::validate_outgoing(expires_at_ms)?;
        self.enqueue_account_inner(
            target,
            crate::expiry::wrap(
                &MessageBody::sticker(sticker_id.to_owned(), fallback.to_vec()).encode(),
                expires_at_ms,
            ),
            None,
            authorize,
        )
        .await
    }

    pub async fn send_to_account(
        self: &std::sync::Arc<Self>,
        target: &str,
        text: &[u8],
        reply_to: Option<EventId>,
    ) -> Result<(), NodeError> {
        self.send_to_account_if(target, text, reply_to, |accept| accept())
            .await
    }

    pub async fn send_to_account_if(
        self: &std::sync::Arc<Self>,
        target: &str,
        text: &[u8],
        reply_to: Option<EventId>,
        authorize: impl FnMut(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError>,
    ) -> Result<(), NodeError> {
        let id = self
            .enqueue_to_account_if(target, text, reply_to, authorize)
            .await?;
        self.flush_delivery(id).await;
        Ok(())
    }

    pub async fn send_sticker_to_account(
        self: &std::sync::Arc<Self>,
        target: &str,
        sticker_id: &str,
        fallback: &[u8],
    ) -> Result<(), NodeError> {
        self.send_sticker_to_account_expiring_if(target, sticker_id, fallback, None, |accept| {
            accept()
        })
        .await
    }

    pub async fn send_sticker_to_account_expiring_if(
        self: &std::sync::Arc<Self>,
        target: &str,
        sticker_id: &str,
        fallback: &[u8],
        expires_at_ms: Option<u64>,
        authorize: impl FnMut(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError>,
    ) -> Result<(), NodeError> {
        let id = self
            .enqueue_sticker_to_account_expiring_if(
                target,
                sticker_id,
                fallback,
                expires_at_ms,
                authorize,
            )
            .await?;
        self.flush_delivery(id).await;
        Ok(())
    }

    pub(in crate::node) async fn enqueue_account_inner(
        &self,
        target: &str,
        inner: Vec<u8>,
        request: Option<super::delivery_store::RequestRecord>,
        mut authorize: impl FnMut(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError>,
    ) -> Result<EventId, NodeError> {
        let started = std::time::Instant::now();
        authorize(&mut || Ok(()))?;
        let self_target = target == self.account_id();
        let dests = self.account_fanout_targets(target);
        if !self_target
            && self.privacy.overlay.devices(target).is_empty()
            && !dests
                .iter()
                .any(|p| p.account_id.as_deref() == Some(target))
        {
            return Err(NodeError::UnknownPeer(target.to_string()));
        }
        if !self_target {
            self.initiate_contact_locally_if(target, &mut authorize)
                .await?;
        }
        // Host admission -> account policy -> delivery journal. No network
        // wait or host callback can intervene between grant selection and WAL.
        let mut inputs = Some((inner, request));
        let mut accepted = None;
        authorize(&mut || {
            let (inner, request) = inputs
                .take()
                .ok_or_else(|| NodeError::Authorization("accept is single-use".into()))?;
            let _guard = self.recall_policy_commit.lock().expect("recall policy");
            let msg_id = self.dm_message_id(target)?;
            let envelope =
                DmEnvelope::new(self.account_id(), target.to_owned(), msg_id, inner).encode();
            accepted = Some(self.enqueue_encoded_authorized(
                DmTarget::Account(target.to_owned()),
                envelope,
                Some(EventId::new(msg_id)),
                request,
            )?);
            Ok(())
        })?;
        if accepted.is_some() {
            crate::transport::diagnostics::record_message(|m| {
                m.local_acceptance.observe(started.elapsed())
            });
        }
        accepted.ok_or_else(|| {
            NodeError::Authorization("authorization did not execute acceptance".into())
        })
    }

    pub(super) async fn enqueue_device_dm_if(
        &self,
        device: PublicIdentity,
        text: &[u8],
        reply_to: Option<EventId>,
        authorize: &mut (
                 impl FnMut(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError> + Send
             ),
    ) -> Result<EventId, NodeError> {
        self.initiate_device_locally_if(&device, authorize).await?;
        let plaintext = MessageBody::new(text.to_vec(), reply_to).encode();
        authorize(&mut || {
            let mut store = self.delivery.lock().expect("delivery lock not poisoned");
            self.recover_delivery(&mut store).map_err(NodeError::Log)
        })?;
        let mut inputs = Some((device, plaintext));
        let mut accepted = None;
        authorize(&mut || {
            let (device, plaintext) = inputs
                .take()
                .ok_or_else(|| NodeError::Authorization("accept is single-use".into()))?;
            accepted = Some(self.enqueue_encoded_authorized(
                DmTarget::Device(device),
                plaintext,
                None,
                None,
            )?);
            Ok(())
        })?;
        accepted.ok_or_else(|| {
            NodeError::Authorization("authorization did not execute acceptance".into())
        })
    }

    pub(super) fn prepare_online_account_copy(
        &self,
        peer: &PublicIdentity,
        account: &str,
        observed: u64,
        after: Option<(u64, EventId)>,
    ) -> Result<Option<(u64, EventId)>, NodeError> {
        let mut store = self.delivery.lock().expect("delivery lock");
        self.recover_delivery(&mut store)?;
        let Some(key) = store.next_account_retry(account, observed, after) else {
            return Ok(None);
        };
        let Some(proof) = self.historical_author(&peer.ed25519_pub).filter(|p| {
            p.public() == *peer && p.account_id().as_deref() == Some(account) && p.verify()
        }) else {
            return Ok(None);
        };
        if account == self.account_id()
            || !self.known_account_allowed(peer)
            || !self.personal_peer_allowed(peer, Some(&proof))
            || !self.routing_peer(&peer.user_id()).is_some_and(|p| {
                p.public == *peer
                    && p.account_id.as_deref() == Some(account)
                    && p.presence_deadline(std::time::Instant::now()).is_some()
            })
        {
            return Ok(None);
        }
        let m = store.message(key.1).expect("pending account index");
        if m.destinations.iter().any(|d| d.device == *peer) {
            return Ok(Some(key));
        }
        if store.destination_limit_reached(m) {
            log::debug!(
                "skipping full destination list for pending account message {}",
                m.logical_id.to_hex()
            );
            return Ok(Some(key));
        }
        let Some(sent) = self
            .sentlog
            .lock()
            .expect("sent lock")
            .account_entry(&m.conversation, *m.logical_id.as_bytes())?
        else {
            return Ok(Some(key));
        };
        let Some(envelope) = super::dm_envelope::DmEnvelope::decode_ref(&sent.plaintext) else {
            return Ok(Some(key));
        };
        if envelope.msg_id != *m.logical_id.as_bytes()
            || envelope.route.sender_account != self.account_id()
            || envelope.route.recipient_account != account
            || crate::expiry::deadline(envelope.body).is_some_and(|ms| ms <= now_millis())
            || self.message_recalled_selected(
                m.conversation,
                m.logical_id,
                Some(account),
                Some(&self.account_id()),
            )?
        {
            return Ok(Some(key));
        }
        let mut message = m.clone();
        let (wire, prepared) = self
            .dm_ratchet
            .lock()
            .expect("ratchet lock")
            .prepare_encrypt(&self.identity, peer, &sent.plaintext)?;
        let conv = dm_conversation_id(&self.identity.public(), peer);
        let event = {
            let log = self.log.lock().expect("log lock");
            let (parents, lamport) = log.prepare(&conv)?;
            let author = Author::from_ed25519(self.identity.public().ed25519_pub);
            Event::new(
                &self.identity,
                conv,
                log.next_sequence(&conv, &author)?,
                parents,
                lamport,
                message.wall_clock,
                EventKind::Message,
                wire,
            )
        };
        message.destinations.push(DeliveryDestination {
            device: peer.clone(),
            account: Some(account.to_owned()),
            event,
            receipt_eligible: true,
        });
        let copy =
            DeliveryTransaction::AccountDeviceCopy(Box::new(DeliveryTransaction::Outgoing {
                message,
                sent,
                ratchets: vec![prepared],
            }));
        self.commit_outgoing_transaction(&mut store, copy)?;
        Ok(Some(key))
    }

    // Host authority precedes the delivery journal across preparation and WAL.
    fn enqueue_encoded_authorized(
        &self,
        recipient: DmTarget,
        plaintext: Vec<u8>,
        logical: Option<EventId>,
        request: Option<super::delivery_store::RequestRecord>,
    ) -> Result<EventId, NodeError> {
        let (target, dests) = match recipient {
            DmTarget::Device(device) => (None, vec![(device, None)]),
            DmTarget::Account(account) => {
                let target_account = account.as_str();
                // Account fanout needs durable bindings for own siblings as well as
                // the external recipient. Select from this exact persisted snapshot
                // inside final host authorization, after the awaited privacy grant.
                let mut peers = self
                    .cached_peer_snapshot()
                    .map_err(|error| NodeError::Log(crate::eventlog::LogError::Io(error)))?;
                let mut seen: std::collections::HashSet<_> =
                    peers.iter().map(|peer| peer.public.user_id()).collect();
                peers.extend(
                    self.cached_routing_peers()
                        .into_iter()
                        .filter(|peer| seen.insert(peer.public.user_id())),
                );
                let mut dests: Vec<_> = self
                    .select_account_fanout_targets(target_account, peers)
                    .into_iter()
                    .map(|p| (p.public, p.account_id))
                    .collect();
                let own = self.account_id();
                for id in [target_account, own.as_str()] {
                    if id == own && !self.device_sync_policy().history {
                        continue;
                    }
                    for device in self.privacy.overlay.devices(id) {
                        if !dests
                            .iter()
                            .any(|(known, _)| known.user_id() == device.user_id())
                        {
                            dests.push((device, Some(id.to_owned())));
                        }
                    }
                }
                if target_account != own
                    && !dests
                        .iter()
                        .any(|(_, id)| id.as_deref() == Some(target_account))
                {
                    return Err(NodeError::UnknownPeer(target_account.to_owned()));
                }
                (Some(account), dests)
            }
        };
        let mut store = self.delivery.lock().expect("delivery lock not poisoned");
        self.recover_delivery(&mut store).map_err(NodeError::Log)?;
        let mut bindings: Vec<_> = dests
            .into_iter()
            .map(|(device, account)| {
                let proof_account = self
                    .historical_author(&device.ed25519_pub)
                    .filter(|p| p.public() == device)
                    .and_then(|p| p.account_id());
                if target.is_some() && proof_account != account {
                    return Err(NodeError::Authorization(
                        "account fanout binding changed before acceptance".into(),
                    ));
                }
                Ok((device, proof_account))
            })
            .collect::<Result<_, NodeError>>()?;
        if let Some(account) = target.as_deref().filter(|a| *a != self.account_id()) {
            // Post-office routes expire without leaving a dialable IP. A
            // previous DM session can still receive a mailbox copy, even
            // when the desktop confirms before the next phone lease.
            let candidates = self
                .privacy
                .state
                .read()
                .expect("privacy")
                .as_ref()
                .map(|state| state.proofs.mailbox_candidates(account))
                .unwrap_or_default();
            for (device, browser) in candidates {
                if bindings.iter().any(|(known, _)| known == &device)
                    || !self.known_account_allowed(&device)
                    || !self.personal_peer_allowed(&device, None)
                    || (!browser
                        && !self
                            .dm_ratchet
                            .lock()
                            .expect("ratchet")
                            .has_session(&device))
                {
                    continue;
                }
                bindings.push((device, Some(account.to_owned())));
            }
        }
        store.check_capacity(bindings.len(), plaintext.len() as u64)?;
        let ratchet = self.dm_ratchet.lock().expect("ratchet lock not poisoned");
        let log = self.log.lock().expect("log lock not poisoned");
        let own = self.identity.public();
        let account = self.account_id();
        let author = Author::from_ed25519(own.ed25519_pub);
        let clock = now_millis();
        let mut destinations = Vec::with_capacity(bindings.len());
        let mut prepared = Vec::with_capacity(bindings.len());
        for (peer, proof_account) in bindings {
            let conv = dm_conversation_id(&own, &peer);
            let (wire, transition) = ratchet
                .prepare_encrypt(&self.identity, &peer, &plaintext)
                .map_err(NodeError::Log)?;
            let (parents, lamport) = log.prepare(&conv).map_err(NodeError::Log)?;
            let seq = log.next_sequence(&conv, &author).map_err(NodeError::Log)?;
            let event = Event::new(
                &self.identity,
                conv,
                seq,
                parents,
                lamport,
                clock,
                EventKind::Message,
                wire,
            );
            if !super::session::event_fits_frame(&event) {
                return Err(NodeError::InvalidInput(
                    "message exceeds transport frame".into(),
                ));
            }
            let eligible =
                proof_account.is_some() && proof_account.as_deref() != Some(account.as_str());
            destinations.push(DeliveryDestination {
                device: peer,
                account: proof_account,
                event,
                receipt_eligible: eligible,
            });
            prepared.push(transition);
        }
        let id = logical.unwrap_or_else(|| destinations[0].event.id);
        let conv = target.as_ref().map_or_else(
            || destinations[0].event.conversation_id,
            |t| account_conversation_id(&account, t),
        );
        let recipient = target.or_else(|| destinations[0].account.clone());
        let seq = if logical.is_some() {
            self.sentlog
                .lock()
                .expect("sent lock not poisoned")
                .maximum_sequence(&conv)?
                .checked_add(1)
                .ok_or(crate::eventlog::LogError::RepositoryCounterExhausted)?
        } else {
            destinations[0].event.seq
        };
        drop(log);
        drop(ratchet);
        let transaction = DeliveryTransaction::Outgoing {
            message: OutgoingDelivery {
                logical_id: id,
                sender_account: account,
                recipient_account: recipient,
                conversation: conv,
                wall_clock: clock,
                destinations,
            },
            sent: SentEntry {
                conversation: conv,
                seq,
                wall_clock: clock,
                plaintext,
            },
            ratchets: prepared,
        };
        let transaction = if let Some(mut record) = request {
            record.message_id = id;
            record.accepted_at_ms = now_millis();
            DeliveryTransaction::Requested {
                request: record,
                transaction: Box::new(transaction),
            }
        } else {
            transaction
        };
        // WAL acceptance cannot turn into a failed send inviting duplicates.
        if !self.commit_outgoing_transaction(&mut store, transaction)? {
            log::warn!("accepted delivery awaits local recovery");
        }
        self.account_sync_notify.notify_one();
        Ok(id)
    }
}
