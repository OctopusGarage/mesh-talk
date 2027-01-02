//! Exact file-offer decisions transported inside encrypted peer sessions and pairwise mailboxes.
//! These signed controls never enter the public event projection or chat history.

use super::{Node, ReceiveDecision, file_consent_store::SignedControl};
use crate::eventlog::{ConversationId, Event, EventId, EventKind, LogError};
use crate::identity::device::{DeviceIdentity, PublicIdentity};
use bincode::Options;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub(in crate::node) struct ConsentReply {
    pub status: crate::eventlog::sync::FileConsentStatus,
    pub first_unconfirmed_pending: bool,
}

impl ConsentReply {
    fn ordinary(status: crate::eventlog::sync::FileConsentStatus) -> Self {
        Self {
            status,
            first_unconfirmed_pending: false,
        }
    }
}

const FRAME: &[u8] = b"mesh-talk-file-consent-control-v1\0\0\0\0\0\0\0\0";
const MAX_BYTES: usize = 1024;

fn plain_completion(file: ConversationId, offer: EventId) -> EventId {
    let mut hash = Sha256::new();
    hash.update(b"mesh-talk/plain-file-completion/v1\0");
    hash.update(file.as_bytes());
    hash.update(offer.as_bytes());
    EventId::new(hash.finalize().into())
}

fn expected_file_completion(
    card: &super::delivery_store::FileCard,
    offer: EventId,
) -> Option<EventId> {
    if card.transfer_mode == crate::file::TransferMode::PlainTcp {
        Some(plain_completion(card.file_conversation, offer))
    } else {
        card.final_chunk
    }
}

#[cfg(test)]
pub(super) mod signature_observations {
    thread_local! {
        static CHECKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }
    pub fn reset() {
        CHECKS.with(|checks| checks.set(0));
    }
    pub fn count() -> usize {
        CHECKS.with(std::cell::Cell::get)
    }
    pub(super) fn check() {
        CHECKS.with(|checks| checks.set(checks.get() + 1));
    }
}

#[cfg(test)]
pub(super) mod offered_observations {
    thread_local! {
        static CHECKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }
    pub fn reset() {
        CHECKS.with(|checks| checks.set(0));
    }
    pub fn count() -> usize {
        CHECKS.with(std::cell::Cell::get)
    }
    pub(super) fn check() {
        CHECKS.with(|checks| checks.set(checks.get() + 1));
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Decision {
    pub file: ConversationId,
    pub manifest: EventId,
    pub sender: PublicIdentity,
    pub recipient: PublicIdentity,
    pub sender_account: Option<String>,
    pub recipient_account: String,
    pub decision: ReceiveDecision,
    /// Last original-author chunk, set only after verified durable local save.
    pub completion: Option<EventId>,
}

impl Decision {
    fn scope(&self) -> ConversationId {
        let mut hash = Sha256::new();
        hash.update(b"mesh-talk-file-consent-v1");
        hash.update(self.file.as_bytes());
        hash.update(self.manifest.as_bytes());
        hash.update(self.sender.ed25519_pub);
        hash.update(self.recipient.ed25519_pub);
        ConversationId::new(hash.finalize().into())
    }

    pub(super) fn event(
        &self,
        identity: &DeviceIdentity,
        revision: u64,
    ) -> Result<Event, LogError> {
        let mut wire = FRAME.to_vec();
        wire.extend(bincode::serialize(self).map_err(|e| LogError::Serialization(e.to_string()))?);
        Ok(Event::new(
            identity,
            self.scope(),
            revision,
            vec![],
            revision,
            0,
            EventKind::Message,
            wire,
        ))
    }

    pub(super) fn open(event: &Event) -> Option<Self> {
        let body = event.ciphertext.strip_prefix(FRAME)?;
        if event.ciphertext.len() > MAX_BYTES
            || event.seq == 0
            || event.lamport != event.seq
            || event.wall_clock != 0
            || !event.parents.is_empty()
            || event.kind != EventKind::Message
            || !event.is_canonical()
            || !event.verify_integrity()
            || !{
                #[cfg(test)]
                signature_observations::check();
                event.verify_signature()
            }
        {
            return None;
        }
        let decision: Self = bincode::DefaultOptions::new()
            .with_fixint_encoding()
            .with_limit(MAX_BYTES as u64)
            .reject_trailing_bytes()
            .deserialize(body)
            .ok()?;
        let account_valid = |id: &str| id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit());
        (decision.scope() == event.conversation_id
            && event.author.ed25519_pub() == &decision.recipient.ed25519_pub
            && decision.sender != decision.recipient
            && account_valid(&decision.recipient_account)
            && decision.sender_account.as_deref().is_none_or(account_valid))
        .then_some(decision)
    }
}

/// Qualified per-offer preparation, returned after every source guard releases.
/// An absent result is unqualified; only this explicit pending branch proves
/// that a background publication currently owes no control.
pub(in crate::node) enum ConsentControlOutcome {
    // These IDs come from the exact signed decision checked at publication.
    Prepared(Event, (ConversationId, EventId)),
    // Signed chunk completion is independent of an external plaintext file.
    // Pending revocations stay on the ordinary repair schedule.
    EncryptedDecision(Event, (ConversationId, EventId)),
    PendingNoPublishedControl(ConversationId, EventId),
}

impl ConsentControlOutcome {
    pub(super) fn into_prepared(self) -> Option<(Event, (ConversationId, EventId))> {
        match self {
            Self::Prepared(event, offer) | Self::EncryptedDecision(event, offer) => {
                Some((event, offer))
            }
            Self::PendingNoPublishedControl(..) => None,
        }
    }
}

#[derive(Clone, Copy)]
enum ConsentSelection {
    Batch { include_pending: bool },
    Next,
}

impl Node {
    /// One fixed batch per mailbox exchange. The current decisions are refreshed
    /// before each send; this cursor is discovery progress, never delivery truth.
    pub(in crate::node) fn file_consent_offers(
        &self,
        sender: &PublicIdentity,
    ) -> Result<Vec<(ConversationId, EventId)>, LogError> {
        if self
            .delivery_suspended
            .load(std::sync::atomic::Ordering::Acquire)
            || (!self.known_account_allowed(sender) && !self.group_member(sender)?)
            || self
                .historical_author(&sender.ed25519_pub)
                .is_none_or(|proof| proof.public() != *sender)
        {
            return Ok(Vec::new());
        }
        let files = self.files.lock().expect("files lock").clone();
        let (before, shared_page) = self
            .file_consent
            .lock()
            .expect("file consent lock")
            .begin_offer_scan(&sender.ed25519_pub, &files)?;
        let shared = shared_page.is_some();
        let offers = match shared_page {
            Some(page) => page,
            None => files.wrapping_author_offers_page(
                crate::eventlog::Author::from_ed25519(sender.ed25519_pub),
                before,
            )?,
        };
        // Only an unchanged position read together with the offers is
        // settled. Revalidate every move after releasing the read guard.
        if let Some(last) = offers.last()
            && (!shared || last.ordinal != before)
        {
            self.file_consent
                .lock()
                .expect("file consent lock")
                .advance_offer_scan(&sender.ed25519_pub, before, last.ordinal)?;
        }
        Ok(offers
            .into_iter()
            .map(|offer| (offer.file, offer.event))
            .collect())
    }

    #[cfg(test)]
    pub(in crate::node) fn file_consent_events(
        &self,
        sender: &PublicIdentity,
    ) -> Result<Vec<Event>, LogError> {
        let offers = self.file_consent_offers(sender)?;
        self.file_consent_controls(sender, &offers, false)
    }

    pub(in crate::node) fn direct_file_consent_control(
        &self,
        sender: &PublicIdentity,
        file: ConversationId,
        manifest: EventId,
    ) -> Result<Option<Event>, LogError> {
        Ok(self
            .file_consent_controls(sender, &[(file, manifest)], true)?
            .into_iter()
            .next())
    }

    pub(in crate::node) fn file_consent_controls(
        &self,
        sender: &PublicIdentity,
        offers: &[(ConversationId, EventId)],
        include_pending: bool,
    ) -> Result<Vec<Event>, LogError> {
        Ok(self
            .prepare_file_consent_controls(sender, offers, include_pending)?
            .into_iter()
            .filter_map(|outcome| outcome.into_prepared().map(|(event, _)| event))
            .collect())
    }

    pub(in crate::node) fn prepare_file_consent_controls(
        &self,
        sender: &PublicIdentity,
        offers: &[(ConversationId, EventId)],
        include_pending: bool,
    ) -> Result<Vec<ConsentControlOutcome>, LogError> {
        self.select_consent_controls(sender, offers, ConsentSelection::Batch { include_pending })
    }

    /// Consume up to the next send within the eligible prefix. Keep the
    /// suffix as IDs. No publication, authorization or group view crosses I/O.
    pub(super) fn next_file_consent_control(
        &self,
        sender: &PublicIdentity,
        offers: &mut Vec<(ConversationId, EventId)>,
        limit: usize,
    ) -> Result<Vec<ConsentControlOutcome>, LogError> {
        if offers.len() > 8 || limit > offers.len() || (limit == 0 && !offers.is_empty()) {
            return Err(LogError::InvalidPageBudget);
        }
        let outcomes =
            self.select_consent_controls(sender, &offers[..limit], ConsentSelection::Next)?;
        if let Some(
            ConsentControlOutcome::Prepared(_, selected)
            | ConsentControlOutcome::EncryptedDecision(_, selected),
        ) = outcomes.last()
        {
            let end = offers
                .iter()
                .position(|offer| offer == selected)
                .expect("selected input");
            offers.drain(..=end);
        } else {
            offers.drain(..limit);
        }
        Ok(outcomes)
    }

    fn select_consent_controls(
        &self,
        sender: &PublicIdentity,
        offers: &[(ConversationId, EventId)],
        selection: ConsentSelection,
    ) -> Result<Vec<ConsentControlOutcome>, LogError> {
        if offers.is_empty() {
            return Ok(Vec::new());
        }
        if offers.len() > 8 {
            return Err(LogError::InvalidPageBudget);
        }
        if self
            .delivery_suspended
            .load(std::sync::atomic::Ordering::Acquire)
            || (!self.known_account_allowed(sender) && !self.group_member(sender)?)
        {
            return Ok(Vec::new());
        }
        let Some(proof) = self
            .historical_author(&sender.ed25519_pub)
            .filter(|p| p.public() == *sender)
        else {
            return Ok(Vec::new());
        };
        let mut controls = Vec::new();
        let scope = super::conversation::dm_conversation_id(&self.identity.public(), sender);
        // Select at most eight scopes under one log guard. Release it before
        // group and delivery work. The incoming offer still loads the live
        // event or rechecks its retention after group completion handling.
        // Incremental selection may stop at the first offer. Do not read
        // the remaining parents again on every trip around the network.
        let parents = if offers.len() > 1 && matches!(selection, ConsentSelection::Batch { .. }) {
            let ids: Vec<_> = offers.iter().map(|&(_, manifest)| manifest).collect();
            Some(
                self.log
                    .lock()
                    .expect("log lock")
                    .event_conversation_page(&ids)?,
            )
        } else {
            None
        };
        let mut group_page = super::group_file_delivery::GroupOfferPage::default();
        for (index, &(file, manifest)) in offers.iter().enumerate() {
            let route = {
                let log = self.log.lock().expect("log lock");
                match &parents {
                    Some(page) => page[index]
                        .map(|parent| {
                            self.channel_checkpoints
                                .file_offer_scope_in(log.repository()?, parent)
                        })
                        .transpose()?,
                    None => self.channel_checkpoints.file_offer_scope(&log, &manifest)?,
                }
            };
            #[cfg(test)]
            offered_observations::check();
            let Some(route) = route else { continue };
            let group_offer = if route.possible_group {
                // At most four repeated scopes fit in eight offers. A single
                // post-wait recheck always loads its own projection.
                let repeated = match &parents {
                    Some(page) => page
                        .iter()
                        .filter(|&&candidate| candidate == Some(route.parent))
                        .nth(1)
                        .is_some(),
                    None => offers.len() > 1 && group_page.can_share(route.parent),
                };
                self.group_file_offer_on_page(
                    file,
                    manifest,
                    sender,
                    repeated.then_some(&mut group_page),
                )?
            } else {
                None
            };
            if !(route.parent == scope && self.known_account_allowed(sender))
                && group_offer.is_none()
            {
                continue;
            }
            if let Some((event, row)) = group_offer.as_ref() {
                self.retain_group_file_completion(event, row)?;
            }
            let Some(((class, account, _, _), parsed)) = self.incoming_offer_with_retained_event(
                file,
                Some(manifest),
                Some(sender),
                group_offer.as_ref().map(|(event, _)| event),
            )?
            else {
                continue;
            };
            // Use the same authenticated binding as the receive classification.
            let encrypted = parsed.transfer_mode().is_encrypted();
            let plain_ready = parsed.uses_verified_ranges()
                && super::raw_receive_store::NodeRawReceiveStore::new(self.storage.clone())
                    .completed_replica_available(&self.raw_receive_claims, &parsed);
            drop(parsed);
            let delivery = self.delivery.lock().expect("delivery lock not poisoned");
            if self
                .delivery_suspended
                .load(std::sync::atomic::Ordering::Acquire)
            {
                return Ok(Vec::new());
            }
            if delivery.manifest_event_erased(manifest) {
                continue;
            }
            let policy = self
                .attachment_consent
                .lock()
                .expect("consent lock not poisoned");
            let mut store = self
                .file_consent
                .lock()
                .expect("file consent lock not poisoned");
            {
                let (snapshot, previous) =
                    store.publication_inputs(&policy, file, class, &account, manifest)?;
                let generation = snapshot.generation;
                let action_sequence = snapshot.action_sequence;
                let decision = snapshot.decision;
                let card = delivery.file_card(manifest).filter(|card| {
                    card.completion_binding.as_ref().is_some_and(|binding| {
                        binding.owner_account == self.account_id()
                            && binding.source == *sender
                            && binding.certificate == proof.account_cert
                    })
                });
                let completion = if card
                    .is_some_and(|card| card.transfer_mode == crate::file::TransferMode::PlainTcp)
                {
                    plain_ready.then(|| plain_completion(file, manifest))
                } else {
                    card.and_then(|_| delivery.file_completion(manifest))
                };
                let payload = Decision {
                    file,
                    manifest,
                    sender: sender.clone(),
                    recipient: self.identity.public(),
                    sender_account: proof.account_id(),
                    recipient_account: self.account_id(),
                    decision,
                    completion,
                };
                if decision == ReceiveDecision::Pending
                    && previous.is_none()
                    && !matches!(
                        selection,
                        ConsentSelection::Batch {
                            include_pending: true
                        }
                    )
                {
                    controls.push(ConsentControlOutcome::PendingNoPublishedControl(
                        file, manifest,
                    ));
                    continue;
                }
                let event = if let Some(row) = previous.as_ref().filter(|row| {
                    row.action_sequence == Some(action_sequence) && row.decision == payload
                }) {
                    row.event.clone()
                } else {
                    let revision = previous
                        .map_or(Some(1), |row| row.event.seq.checked_add(1))
                        .ok_or_else(|| {
                            LogError::Serialization("file consent revision exhausted".into())
                        })?;
                    let event = payload.event(&self.identity, revision)?;
                    store.publish_control_for_action(event.clone(), generation, action_sequence)?;
                    event
                };
                let offer = (file, manifest);
                controls.push(if encrypted && decision != ReceiveDecision::Pending {
                    ConsentControlOutcome::EncryptedDecision(event, offer)
                } else {
                    ConsentControlOutcome::Prepared(event, offer)
                });
                if matches!(selection, ConsentSelection::Next) {
                    break;
                }
            }
        }
        Ok(controls)
    }

    /// Return true for this reserved control frame, including invalid/unrelated
    /// controls, so none can be interpreted as a chat message or file chunk.
    pub(in crate::node) fn accept_file_consent_event(
        &self,
        event: &Event,
        peer: &PublicIdentity,
    ) -> Result<bool, LogError> {
        self.accept_file_consent_control(event, peer, false, None)
    }

    pub(super) fn accept_exact_group_file_consent(
        &self,
        event: &Event,
        peer: &PublicIdentity,
        file: ConversationId,
        manifest: EventId,
    ) -> Result<(), LogError> {
        self.accept_file_consent_control(event, peer, true, Some((file, manifest)))?;
        Ok(())
    }

    fn accept_file_consent_control(
        &self,
        event: &Event,
        peer: &PublicIdentity,
        direct: bool,
        expected_offer: Option<(ConversationId, EventId)>,
    ) -> Result<bool, LogError> {
        if !event.ciphertext.starts_with(FRAME) {
            return Ok(false);
        }
        let Some(control) = SignedControl::open(event) else {
            return Ok(true);
        };
        let payload = control.decision();
        if expected_offer.is_some_and(|offer| offer != (payload.file, payload.manifest))
            || payload.sender != self.identity.public()
            || payload.recipient != *peer
            || payload
                .sender_account
                .as_deref()
                .is_some_and(|id| id != self.account_id())
            || self.historical_author(&peer.ed25519_pub).is_none_or(|p| {
                p.public() != *peer
                    || p.account_id()
                        .is_some_and(|id| id != payload.recipient_account)
            })
        {
            return Ok(true);
        }
        // Replayed relay decisions cannot supersede the same or a later
        // recipient sequence. This does not acknowledge a mailbox cursor.
        if !direct
            && !self
                .file_consent
                .lock()
                .expect("file consent lock")
                .relay_control_needed(&control)?
        {
            return Ok(true);
        }
        let group_offer = self.group_file_offer(payload.file, payload.manifest, peer)?;
        if group_offer.is_none() && !self.known_account_allowed(peer) {
            return Ok(true);
        }
        if let Some((original, row)) = group_offer {
            let invalid_completion = if let Some(id) = payload.completion {
                let expected = super::files::validated_manifest(&row.plaintext);
                if expected
                    .as_ref()
                    .is_some_and(|value| value.uses_verified_ranges())
                {
                    id != plain_completion(payload.file, payload.manifest)
                } else {
                    let log = self.log.lock().expect("log lock");
                    let (count, last) = log.count_and_last_id(&payload.file)?;
                    Some(count) != expected.map(|manifest| u64::from(manifest.chunk_count()))
                        || last != Some(id)
                }
            } else {
                false
            };
            if original.author.ed25519_pub() != &self.identity.public().ed25519_pub
                || invalid_completion
            {
                return Ok(true);
            }
            let accepted = self.record_file_consent_control(&control, direct)?;
            if accepted {
                self.file_pull_notify.notify_one();
                let queued = payload.decision == ReceiveDecision::Accepted
                    && payload.completion.is_none()
                    && self.request_group_file_custody(
                        original.conversation_id,
                        payload.file,
                        payload.manifest,
                        peer,
                        event.id,
                    );
                // A newly committed relay demand already woke its exact job.
                // Direct answers can override a decision at the same sequence.
                if queued && !direct {
                    self.note_file_progress_change();
                } else {
                    self.note_file_change();
                }
            }
            return Ok(true);
        }
        let delivery = self.delivery.lock().expect("delivery lock not poisoned");
        if self
            .delivery_suspended
            .load(std::sync::atomic::Ordering::Acquire)
        {
            return Ok(true);
        }
        let card = delivery
            .cards_for_file(payload.file)
            .into_iter()
            .find(|card| {
                card.destinations.iter().any(|d| {
                    d.binding.event_id == payload.manifest
                        && d.binding.device == *peer
                        && d.binding
                            .account
                            .as_ref()
                            .is_none_or(|id| id == &payload.recipient_account)
                })
            })
            .filter(|card| {
                payload.completion.is_none_or(|chunk| {
                    expected_file_completion(card, payload.manifest) == Some(chunk)
                })
            })
            .map(|card| card.id);
        let Some(card) = card else { return Ok(true) };
        let accepted = self.record_file_consent_control(&control, direct)?;
        drop(delivery);
        if accepted {
            self.outgoing_file_consents
                .lock()
                .expect("outgoing consent lock not poisoned")
                .insert((card, payload.manifest), status(payload.decision));
            self.delivery_notify.notify_one();
            self.note_file_progress_change();
        }
        Ok(true)
    }

    fn record_file_consent_control(
        &self,
        control: &SignedControl<'_>,
        direct: bool,
    ) -> Result<bool, LogError> {
        self.file_consent
            .lock()
            .expect("file consent lock")
            .commit_received_control(control, direct)
    }

    /// Prefer an ordered signed answer. Legacy endpoints reconnect before their
    /// original query, whose restrictive answers remain authoritative until a
    /// causally fresh direct answer is obtained.
    pub(in crate::node) async fn query_file_consent(
        &self,
        channel: &mut crate::transport::SecureChannel<tokio::net::TcpStream>,
        peer: &PublicIdentity,
        card: EventId,
        file: ConversationId,
        manifest: EventId,
    ) -> Result<ConsentReply, super::session::SessionError> {
        use super::session::{self, SessionError};
        let pending = crate::eventlog::sync::FileConsentStatus::Pending;
        let signed = session::request_signed_file_consent(channel, file, manifest).await;
        let missing_control = match signed {
            Ok(Some(event)) => {
                let Some(payload) = Decision::open(&event).filter(|p| {
                    p.file == file
                        && p.manifest == manifest
                        && p.sender == self.identity.public()
                        && p.recipient == *peer
                }) else {
                    return Ok(ConsentReply::ordinary(pending));
                };
                if self
                    .accept_file_consent_control(&event, peer, true, Some((file, manifest)))
                    .is_err()
                {
                    return Ok(ConsentReply::ordinary(pending));
                }
                // Use the validated durable decision, never an unadmitted payload.
                let answer = self
                    .outgoing_file_consent_status(card, manifest)
                    .map_err(SessionError::Store)?
                    .unwrap_or(pending);
                if answer != status(payload.decision) {
                    return Ok(ConsentReply::ordinary(pending));
                }
                return Ok(ConsentReply::ordinary(answer));
            }
            Ok(None) => true,
            Err(_) => {
                let route = self
                    .routing_peer(&peer.user_id())
                    .filter(|route| route.public == *peer)
                    .ok_or(SessionError::UnexpectedMessage)?;
                *channel = self.privacy_dial(route.addr, peer).await?;
                false
            }
        };
        let answer = session::request_file_consent(channel, file, manifest).await?;
        Ok(self.record_consent_fallback(card, manifest, answer, missing_control))
    }

    pub(in crate::node) fn record_consent_fallback(
        &self,
        card: EventId,
        manifest: EventId,
        answer: crate::eventlog::sync::FileConsentStatus,
        missing_control: bool,
    ) -> ConsentReply {
        let pending = crate::eventlog::sync::FileConsentStatus::Pending;
        let Ok(first) = self.record_outgoing_file_consent(card, manifest, answer) else {
            return ConsentReply::ordinary(pending);
        };
        ConsentReply {
            status: answer,
            first_unconfirmed_pending: missing_control && first && answer == pending,
        }
    }

    /// Returns whether this is the first observation for this active destination.
    pub(in crate::node) fn record_outgoing_file_consent(
        &self,
        card: EventId,
        manifest: EventId,
        answer: crate::eventlog::sync::FileConsentStatus,
    ) -> Result<bool, LogError> {
        let decision = match answer {
            crate::eventlog::sync::FileConsentStatus::Pending => ReceiveDecision::Pending,
            crate::eventlog::sync::FileConsentStatus::Accepted => ReceiveDecision::Accepted,
            crate::eventlog::sync::FileConsentStatus::Declined => ReceiveDecision::Declined,
        };
        self.file_consent
            .lock()
            .expect("consent lock not poisoned")
            .observe_remote_decision(manifest, decision)?;
        let previous = self
            .outgoing_file_consents
            .lock()
            .expect("outgoing consent lock not poisoned")
            .insert((card, manifest), answer);
        if previous != Some(answer) {
            self.note_file_progress_change();
            self.delivery_notify.notify_one();
        }
        Ok(previous.is_none())
    }

    #[track_caller]
    pub(in crate::node) fn outgoing_file_consent_status(
        &self,
        card: EventId,
        manifest: EventId,
    ) -> Result<Option<crate::eventlog::sync::FileConsentStatus>, LogError> {
        let durable = self
            .file_consent
            .lock()
            .expect("consent lock not poisoned")
            .remote_decision(manifest)?
            .map(status);
        Ok(durable.or_else(|| {
            self.outgoing_file_consents
                .lock()
                .expect("outgoing consent lock not poisoned")
                .get(&(card, manifest))
                .copied()
        }))
    }

    pub(in crate::node) fn recipient_completed_file(
        &self,
        file: &super::delivery_store::FileCard,
        destination: &super::delivery_store::FileDestination,
    ) -> Result<bool, LogError> {
        let binding = &destination.binding;
        let control = self
            .file_consent
            .lock()
            .expect("file consent lock not poisoned")
            .received_completion(binding.event_id)?;
        Ok(control.as_ref().is_some_and(|payload| {
            payload.file == file.file_conversation
                && payload.manifest == binding.event_id
                && payload.sender == self.identity.public()
                && payload.recipient == binding.device
                && payload
                    .sender_account
                    .as_deref()
                    .is_none_or(|id| id == self.account_id())
                && binding
                    .account
                    .as_ref()
                    .is_none_or(|id| id == &payload.recipient_account)
                && payload.completion.is_some()
                && payload.completion == expected_file_completion(file, binding.event_id)
        }))
    }
}

fn status(decision: ReceiveDecision) -> crate::eventlog::sync::FileConsentStatus {
    match decision {
        ReceiveDecision::Pending => crate::eventlog::sync::FileConsentStatus::Pending,
        ReceiveDecision::Accepted => crate::eventlog::sync::FileConsentStatus::Accepted,
        ReceiveDecision::Declined => crate::eventlog::sync::FileConsentStatus::Declined,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::node::file_consent_store::FileConsentStore;

    #[tokio::test]
    async fn consent_scope_page_rejects_a_failed_tail_before_processing_any_offer() {
        use crate::{discovery::Announce, identity::account::Account};
        let dir = tempfile::tempdir().unwrap();
        let sender = DeviceIdentity::generate();
        let proof = Announce::new_with_account(&sender, &Account::generate(), "Sender", 47475);
        let (node, _, _) = crate::node::test_support::node_with_files(
            dir.path(),
            DeviceIdentity::generate(),
            Account::generate(),
            &proof,
        );
        node.cached_peer_snapshot_async().await.unwrap();
        let offers = std::array::from_fn::<_, 8, _>(|i| {
            (
                ConversationId::new([i as u8; 32]),
                EventId::new([i as u8; 32]),
            )
        });
        node.log.lock().unwrap().fail_read_for(Some(offers[7].1));
        offered_observations::reset();
        assert!(
            node.prepare_file_consent_controls(&sender.public(), &offers, false)
                .is_err()
        );
        assert_eq!(offered_observations::count(), 0);
        node.log.lock().unwrap().fail_read_for(None);
        assert!(
            node.prepare_file_consent_controls(&sender.public(), &offers, false)
                .unwrap()
                .is_empty()
        );
        assert_eq!(offered_observations::count(), offers.len());
    }

    fn payload(recipient: &DeviceIdentity) -> Decision {
        Decision {
            file: ConversationId::new([1; 32]),
            manifest: EventId::new([2; 32]),
            sender: DeviceIdentity::generate().public(),
            recipient: recipient.public(),
            sender_account: Some("a".repeat(32)),
            recipient_account: "b".repeat(32),
            decision: ReceiveDecision::Accepted,
            completion: None,
        }
    }

    #[test]
    fn signed_consent_requires_both_account_length_and_hex_encoding() {
        let recipient = DeviceIdentity::generate();
        for invalid in ["a".repeat(31), "g".repeat(32)] {
            let mut decision = payload(&recipient);
            decision.recipient_account = invalid;
            assert!(Decision::open(&decision.event(&recipient, 1).unwrap()).is_none());
        }
    }

    #[test]
    fn signed_consent_rejects_another_author_or_scope_and_allows_revocation_to_pending() {
        let recipient = DeviceIdentity::generate();
        let mut payload = payload(&recipient);
        let accepted = payload.event(&recipient, 1).unwrap();
        assert!(Decision::open(&accepted).is_some());
        let wrong_author = payload.event(&DeviceIdentity::generate(), 1).unwrap();
        assert!(Decision::open(&wrong_author).is_none());
        let wrong_scope = Event::new(
            &recipient,
            ConversationId::new([9; 32]),
            1,
            vec![],
            1,
            0,
            EventKind::Message,
            accepted.ciphertext.clone(),
        );
        assert!(Decision::open(&wrong_scope).is_none());
        payload.decision = ReceiveDecision::Pending;
        assert!(
            Decision::open(&payload.event(&recipient, 2).unwrap()).is_some(),
            "turning off automatic receive must revoke an earlier automatic acceptance"
        );
    }

    #[test]
    fn decline_revision_survives_compaction_restart_and_delayed_acceptance() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("consent");
        let recipient = DeviceIdentity::generate();
        let mut payload = payload(&recipient);
        let accepted = payload.event(&recipient, 1).unwrap();
        payload.decision = ReceiveDecision::Declined;
        let declined = payload.event(&recipient, 2).unwrap();
        let mut store = FileConsentStore::open(&path, "pw").unwrap();
        assert!(store.receive_control(accepted.clone()).unwrap());
        assert!(store.receive_control(declined.clone()).unwrap());
        assert!(!store.receive_control(accepted.clone()).unwrap());
        drop(store);
        let mut store = FileConsentStore::open(&path, "pw").unwrap();
        assert!(!store.receive_control(accepted).unwrap());
        assert_eq!(
            store
                .received_control(payload.manifest)
                .unwrap()
                .unwrap()
                .id,
            declined.id
        );
    }
}
