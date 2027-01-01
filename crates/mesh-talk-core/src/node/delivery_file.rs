//! File destination routing and transfer protocol operations.
use super::*;
use crate::node::filebook::CustodySettlement;

impl Node {
    pub(super) fn file_card_manifest_matches(
        &self,
        file: &super::delivery_store::FileCard,
        entry: &super::received_log::ReceivedEntry,
        original: Option<&Event>,
    ) -> bool {
        entry.conversation == file.conversation
            && entry.from == self.user_id()
            && super::files::eligible_manifest_row(entry, original, None).is_some_and(|manifest| {
                manifest.file_conv() == file.file_conversation
                    && manifest.chunk_count() == file.chunk_count
            })
    }

    pub(super) fn file_card_scope(
        &self,
        file: &super::delivery_store::FileCard,
        destination: &super::delivery_store::FileDestination,
        event: &Event,
    ) -> Option<super::privacy_runtime::ManifestScope> {
        (event.id == destination.binding.event_id
            && event.kind == crate::eventlog::EventKind::FileManifest
            && event.author.ed25519_pub() == &self.identity.public().ed25519_pub
            && event.conversation_id
                == super::conversation::dm_conversation_id(
                    &self.identity.public(),
                    &destination.binding.device,
                )
            && event.conversation_id != file.file_conversation
            && event.verify_signature()
            && event.verify_integrity())
        .then_some(super::privacy_runtime::ManifestScope {
            parent: event.conversation_id,
            author: event.author,
            event: event.id,
        })
    }

    /// The accepted WAL already owns complete signed destinations. Resolve and
    /// validate this overlay before retirement, without a post-retirement read.
    pub(super) fn prepare_manifest_transaction_scopes(
        &self,
        message: &OutgoingDelivery,
        entry: &super::received_log::ReceivedEntry,
        file: &super::delivery_store::FileCard,
    ) -> Result<Vec<(ConversationId, super::privacy_runtime::ManifestScope)>, LogError> {
        let invalid = || {
            LogError::CorruptFile(
                "accepted manifest journal has incomplete or invalid scope material".into(),
            )
        };
        // A personal file with no transport destinations has no external scopes.
        // The delivery owner validates its local account/profile binding.
        if message.destinations.is_empty() && file.destinations.is_empty() {
            return Ok(Vec::new());
        }
        let events: std::collections::HashMap<_, _> = message
            .destinations
            .iter()
            .map(|destination| (destination.event.id, destination))
            .collect();
        let original = events
            .get(&entry.event_id)
            .map(|destination| &destination.event);
        if message.logical_id != file.id
            || entry.event_id != file.id
            || !self.file_card_manifest_matches(file, entry, original)
        {
            return Err(invalid());
        }
        let mut scopes = Vec::with_capacity(file.destinations.len());
        for destination in &file.destinations {
            let signed = events
                .get(&destination.binding.event_id)
                .ok_or_else(invalid)?;
            if signed.device != destination.binding.device
                || signed.account != destination.binding.account
            {
                return Err(invalid());
            }
            let scope = self
                .file_card_scope(file, destination, &signed.event)
                .ok_or_else(invalid)?;
            scopes.push((file.file_conversation, scope));
        }
        Ok(scopes)
    }

    pub(super) fn install_file_card_scopes(
        &self,
        scopes: Vec<(ConversationId, super::privacy_runtime::ManifestScope)>,
    ) {
        for (file, scope) in scopes {
            self.remember_manifest_scope(file, scope.parent, scope.author, scope.event);
        }
    }

    pub(super) async fn retry_file_destination(
        self: &Arc<Self>,
        file: &super::delivery_store::FileCard,
        destination: &super::delivery_store::FileDestination,
    ) -> bool {
        self.retry_file_destination_inner(file, destination, true)
            .await
    }

    pub(super) fn file_destination_current(
        &self,
        file: &super::delivery_store::FileCard,
        destination: &super::delivery_store::FileDestination,
    ) -> bool {
        let binding = &destination.binding;
        self.delivery
            .lock()
            .expect("delivery lock not poisoned")
            .contains_file_destination(file.id, binding.event_id, &binding.device, &binding.account)
            && !self
                .delivery_suspended
                .load(std::sync::atomic::Ordering::Acquire)
            && self
                .historical_author(&binding.device.ed25519_pub)
                .is_some_and(|proof| {
                    proof.public() == binding.device && proof.account_id() == binding.account
                })
            && self.known_account_allowed(&binding.device)
    }

    /// Encrypted custody is independent of the recipient's local download
    /// approval. An explicit refusal still stops further custody publication.
    #[track_caller]
    pub(super) fn file_relay_custody_current(
        &self,
        file: &super::delivery_store::FileCard,
        destination: &super::delivery_store::FileDestination,
    ) -> bool {
        self.file_destination_current(file, destination)
            && self.file_dispatch_consent_allows(file, destination)
    }

    #[track_caller]
    pub(super) fn file_dispatch_consent_allows(
        &self,
        file: &super::delivery_store::FileCard,
        destination: &super::delivery_store::FileDestination,
    ) -> bool {
        match self.outgoing_file_consent_status(file.id, destination.binding.event_id) {
            Ok(status) => status != Some(crate::eventlog::sync::FileConsentStatus::Declined),
            Err(error) => {
                log::warn!("file dispatch deferred after consent read failure: {error}");
                false
            }
        }
    }

    pub(super) fn file_retry_routes(
        &self,
        file: &super::delivery_store::FileCard,
        destination: &super::delivery_store::FileDestination,
    ) -> FileRoutes {
        #[cfg(test)]
        FILE_RETRY_ROUTE_READS.with(|reads| reads.set(reads.get() + 1));
        let current = self.file_destination_current(file, destination);
        let custody = current && self.file_dispatch_consent_allows(file, destination);
        self.file_route_inputs(destination, current, custody)
    }

    pub(super) fn file_route_inputs(
        &self,
        destination: &super::delivery_store::FileDestination,
        current: bool,
        custody: bool,
    ) -> FileRoutes {
        let binding = &destination.binding;
        let mut relay_inputs = std::collections::BTreeSet::new();
        let mut endpoints = std::collections::BTreeSet::new();
        if current
            && let Some(peer) = self
                .routing_peer(&binding.device.user_id())
                .filter(|peer| peer.public == binding.device && peer.account_id == binding.account)
        {
            endpoints.insert((
                false,
                peer.public.user_id(),
                peer.account_id.clone(),
                peer.addr,
            ));
            endpoints.extend(
                peer.routes
                    .iter()
                    .filter(|route| {
                        route.source != crate::discovery::roster::RouteSource::PostOffice
                    })
                    .map(|route| {
                        (
                            false,
                            peer.public.user_id(),
                            peer.account_id.clone(),
                            route.addr,
                        )
                    }),
            );
        }
        if custody {
            let relays = {
                let roster = self.roster.lock().expect("roster lock not poisoned");
                self.post_office_candidates_for(&roster, &binding.device)
            };
            relay_inputs.extend(
                relays
                    .into_iter()
                    .filter(|peer| self.relay_send_allowed(&peer.public))
                    .map(|peer| RelayRouteInput::observe(&peer)),
            );
        }
        FileRoutes {
            relays: relay_inputs,
            policy_generation: self.privacy.generation.load(Ordering::Acquire),
            endpoints,
            current,
            custody,
        }
    }

    #[cfg(test)]
    pub(in crate::node) async fn retry_file_step(
        self: &Arc<Self>,
        file: &super::delivery_store::FileCard,
        destination: &super::delivery_store::FileDestination,
        transfers: &mut std::collections::HashMap<(EventId, EventId), FileTransfer>,
    ) -> bool {
        self.retry_file_step_outcome(file, destination, transfers)
            .await
            .complete()
    }

    pub(super) async fn retry_file_step_outcome(
        self: &Arc<Self>,
        file: &super::delivery_store::FileCard,
        destination: &super::delivery_store::FileDestination,
        transfers: &mut std::collections::HashMap<(EventId, EventId), FileTransfer>,
    ) -> FileStepOutcome {
        self.prune_file_transfers(transfers);
        let key = (file.id, destination.binding.event_id);
        if !self.file_destination_current(file, destination) {
            transfers.remove(&key);
            return FileStepOutcome::Clean(false);
        }
        match self.recipient_completed_file(file, destination) {
            Ok(true) => {
                transfers.remove(&key);
                return FileStepOutcome::Clean(true);
            }
            Ok(false) => {}
            Err(error) => {
                log::warn!("file completion observation deferred: {error}");
                return FileStepOutcome::Failed;
            }
        }
        if !transfers.contains_key(&key) {
            if transfers.len() == MAX_FILE_TRANSFERS {
                // The worker admits only available slots; standalone callers
                // leave excess work durable for the next scheduled turn.
                return FileStepOutcome::Clean(false);
            }
            transfers.insert(key, FileTransfer::new(file.clone(), destination.clone()));
        }
        #[cfg(test)]
        self.file_transfer_peak
            .fetch_max(transfers.len(), std::sync::atomic::Ordering::SeqCst);
        // Retained file sockets share the node's outbound admission pool with
        // receipts, privacy refresh, and mailbox reconciliation. Leave one
        // directional slot available instead of timing out a Dial every pass.
        if transfers
            .get(&key)
            .is_some_and(|transfer| matches!(transfer.phase, FilePhase::Dial))
            && transfers
                .values()
                .filter(|transfer| transfer.channel.is_some())
                .count()
                >= MAX_FILE_SOCKETS
        {
            return FileStepOutcome::Clean(false);
        }
        let transfer = transfers.get_mut(&key).unwrap();
        // Standalone callers may resume a clean consent boundary directly;
        // the shared scheduler normally parks it outside active capacity.
        if matches!(transfer.phase, FilePhase::ConsentWait { .. }) {
            transfer.phase = FilePhase::Dial;
        }
        transfer.last_used = std::time::Instant::now();
        #[cfg(test)]
        let mut timing = TestTiming::new(match transfer.phase {
            FilePhase::Dial => "file-dial",
            FilePhase::Manifest => "file-manifest-exchange",
            FilePhase::ManifestCustody => "file-manifest-custody",
            FilePhase::Consent => "file-consent",
            FilePhase::ConsentWait { .. } => "file-consent-wait",
            FilePhase::InitialCustody => "file-initial-custody",
            FilePhase::Chunks => "file-chunk-exchange",
            FilePhase::RawChunks => "file-raw-chunk-exchange",
            FilePhase::FinalCustody => "file-final-custody",
            FilePhase::RelayManifestLegacy => "file-relay-legacy-manifest",
            FilePhase::RelayManifestFederated => "file-relay-federated-manifest",
            FilePhase::RelayChunksLegacy => "file-relay-legacy-chunks",
            FilePhase::RelayChunksFederated => "file-relay-federated-chunks",
            FilePhase::RelayCustody => "file-relay-custody",
            FilePhase::RelayPlainBytes => "file-relay-plain-bytes",
            FilePhase::RelayHeld => "file-relay-held",
        });
        let outcome = match (transfer.phase, transfer.file.transfer_mode) {
            (
                FilePhase::RawChunks | FilePhase::RelayPlainBytes,
                crate::file::TransferMode::PlainTcp,
            ) => Ok(self.advance_file_transfer(transfer).await),
            (FilePhase::RawChunks, _) => {
                let timeout =
                    super::session::raw_file::legacy_exchange_timeout(transfer.file.chunk_count);
                tokio::time::timeout(timeout, self.advance_file_transfer(transfer)).await
            }
            _ => {
                tokio::time::timeout(FILE_EXCHANGE_TIMEOUT, self.advance_file_transfer(transfer))
                    .await
            }
        };
        #[cfg(test)]
        let phase = transfer.phase;
        #[cfg(test)]
        {
            timing.mark(match &outcome {
                Ok(Ok(true)) => "file-retirable",
                Ok(Ok(false)) => "file-clean-boundary",
                Ok(Err(_)) => "file-error",
                Err(_) => "file-exchange-cancelled",
            });
            timing.finish();
        }
        match outcome {
            Ok(Ok(true)) => {
                if let Some(mut transfer) = transfers.remove(&key)
                    && matches!(
                        transfer.phase,
                        FilePhase::InitialCustody | FilePhase::FinalCustody
                    )
                    && transfer.route.as_ref().is_some_and(|(relay, _)| !relay)
                    && let Some(channel) = transfer.channel.take()
                {
                    self.recycle_sync_channel(channel);
                }
                FileStepOutcome::Clean(true)
            }
            Ok(Ok(false)) => FileStepOutcome::Clean(false),
            _ => {
                #[cfg(test)]
                eprintln!(
                    "file-step failure stage={phase:?} timeout={}",
                    outcome.is_err()
                );
                // A cancelled read/write may have consumed part of a frame.
                // Close the socket and restart from the remote's durable Have.
                let transfer = transfers.get_mut(&key).unwrap();
                transfer.restart_after_failure();
                if transfer.candidate_cursor >= transfer.candidate_count {
                    transfers.remove(&key);
                }
                FileStepOutcome::Failed
            }
        }
    }

    pub(super) fn prune_file_transfers(
        &self,
        transfers: &mut std::collections::HashMap<(EventId, EventId), FileTransfer>,
    ) {
        transfers.retain(|_, transfer| {
            transfer.last_used.elapsed() < FILE_TRANSFER_IDLE
                && self.file_destination_current(&transfer.file, &transfer.destination)
                && transfer
                    .channel
                    .as_ref()
                    .is_none_or(|channel| channel.io_admitted())
        });
    }

    pub(super) fn prune_outgoing_file_acks(&self) {
        let delivery = self.delivery.lock().expect("delivery lock not poisoned");
        self.outgoing_file_acks
            .lock()
            .expect("outgoing file progress lock not poisoned")
            .retain(|(id, destination_id), _| {
                delivery.file_card(*id).is_some_and(|card| {
                    card.destinations
                        .iter()
                        .any(|d| d.active && d.binding.event_id == *destination_id)
                })
            });
        self.outgoing_file_consents
            .lock()
            .expect("outgoing consent lock not poisoned")
            .retain(|(id, destination_id), _| {
                delivery.file_card(*id).is_some_and(|card| {
                    card.destinations
                        .iter()
                        .any(|d| d.active && d.binding.event_id == *destination_id)
                })
            });
    }

    pub(super) async fn advance_file_transfer(
        self: &Arc<Self>,
        transfer: &mut FileTransfer,
    ) -> Result<bool, SessionError> {
        let file = &transfer.file;
        let destination = &transfer.destination;
        let binding = &destination.binding;
        if !self.file_destination_current(file, destination) {
            return Err(SessionError::UnexpectedMessage);
        }
        if matches!(transfer.phase, FilePhase::Dial) {
            if transfer.recipient_observation.is_none() {
                let now = std::time::Instant::now();
                let roster = self.roster.lock().expect("roster lock not poisoned");
                let observation = roster
                    .get(&binding.device.user_id())
                    .filter(|peer| {
                        peer.public == binding.device && peer.account_id == binding.account
                    })
                    .map(|peer| super::participant_runtime::FilePullPeer::observe(peer, now));
                transfer.recipient_observation = Some(HeldPeer {
                    public: binding.device.clone(),
                    account: binding.account.clone(),
                    observation,
                });
            }
            let mut candidates = self.file_route_candidates(file, destination, true);
            if candidates.is_empty() {
                return Err(SessionError::UnexpectedMessage);
            }
            transfer.candidate_count = candidates.len();
            let index = transfer.candidate_cursor;
            if index >= candidates.len() {
                return Err(SessionError::NoProgress);
            }
            let (relay, peer) = candidates.swap_remove(index);
            if self
                .file_route_backpressured(file, relay, &peer, index + 1 < transfer.candidate_count)
                .await
            {
                return Err(SessionError::ResourceUnavailable);
            }
            transfer.held_observation = relay.then(|| {
                let mut observation = RelayHeldObservation::capture(
                    self,
                    destination,
                    &peer,
                    std::time::Instant::now(),
                );
                observation.peers[0] = transfer
                    .recipient_observation
                    .as_ref()
                    .expect("dial observation captured")
                    .clone();
                observation
            });
            let channel = self.privacy_sync_dial(peer.addr, &peer.public).await?;
            if !self.file_destination_current(file, destination)
                || channel.peer_identity() != &peer.public
                || channel
                    .peer_announcement()
                    .is_some_and(|proof| proof.account_id() != peer.account_id)
            {
                return Err(SessionError::UnexpectedMessage);
            }
            transfer.route = Some((relay, peer));
            transfer.channel = Some(channel);
            transfer.phase = if relay {
                FilePhase::RelayManifestLegacy
            } else {
                FilePhase::Manifest
            };
            return Ok(false);
        }
        if transfer.route.as_ref().is_some_and(|(relay, _)| *relay) {
            return self.advance_relay_file_transfer(transfer).await;
        }
        let channel = transfer
            .channel
            .as_mut()
            .ok_or(SessionError::UnexpectedMessage)?;
        if !channel.io_admitted() || channel.peer_identity() != &binding.device {
            return Err(SessionError::UnexpectedMessage);
        }
        let store = self.sync_store(&binding.device);
        // Raw mode has no chunk events in the event log, so `final_chunk` is
        // absent. It is only used by event-log chunk phases, which Raw skips
        // (it goes straight to RawChunks). Fall back to the manifest event id.
        let final_chunk = match file.final_chunk {
            Some(id) => id,
            None if !file.transfer_mode.is_encrypted() => binding.event_id,
            None => return Err(SessionError::UnexpectedMessage),
        };
        match transfer.phase {
            FilePhase::Manifest => {
                let conversation = super::conversation::dm_conversation_id(
                    &self.identity.public(),
                    &binding.device,
                );
                let reception = self
                    .request_reception_scope(&store, channel)
                    .ok_or(SessionError::UnexpectedMessage)?;
                let result = transfer
                    .sync
                    .step_burst_paged(channel, &store, conversation, 1)
                    .await;
                self.dispatch_received_sync_work(&store);
                drop(reception);
                if result? {
                    transfer.sync = super::session::SyncProgress::default();
                    transfer.phase = if transfer.legacy {
                        FilePhase::Chunks
                    } else {
                        FilePhase::ManifestCustody
                    };
                }
            }
            FilePhase::ManifestCustody => {
                let conversation = super::conversation::dm_conversation_id(
                    &self.identity.public(),
                    &binding.device,
                );
                if !transfer.legacy {
                    match super::session::request_durable_have(
                        channel,
                        conversation,
                        binding.event_id,
                    )
                    .await
                    {
                        Ok(true) if self.file_destination_current(file, destination) => {
                            let mut delivery =
                                self.delivery.lock().expect("delivery lock not poisoned");
                            if delivery.completed_work(file.id).is_some() {
                                delivery
                                    .retire_destination(file.id, binding.event_id)
                                    .map_err(|error| {
                                        SessionError::Serialization(error.to_string())
                                    })?;
                            }
                        }
                        Ok(_) => {}
                        Err(error) if super::session::file_requires_range(file.chunk_count) => {
                            return Err(error);
                        }
                        Err(_) => {
                            transfer.restart_legacy_dial();
                            return Ok(false);
                        }
                    }
                }
                transfer.phase = if transfer.legacy {
                    FilePhase::Chunks
                } else {
                    FilePhase::Consent
                };
            }
            FilePhase::Consent => {
                if !transfer.identity_offered {
                    transfer.identity_offered = true;
                    if self
                        .offer_file_message_identity(channel, binding.event_id)
                        .await
                        .is_err()
                    {
                        transfer.restart_dial();
                        return Ok(false);
                    }
                }
                if !transfer.sticker_proof_attempted {
                    transfer.sticker_proof_attempted = true;
                    if let Some(headers) = self.sticker_chunk_proof(file.file_conversation)? {
                        match super::session::request_sticker_file_consent(
                            channel,
                            file.file_conversation,
                            binding.event_id,
                            headers,
                        )
                        .await
                        {
                            Ok(Some(control)) => {
                                let _ = self.accept_file_consent_event(&control, &binding.device);
                            }
                            Ok(None) => {}
                            Err(_) => {
                                // Older endpoints close on optional appended messages.
                                // Reconnect once, then use their ordinary consent path.
                                transfer.restart_dial();
                                return Ok(false);
                            }
                        }
                    }
                }
                match self
                    .query_file_consent(
                        channel,
                        &binding.device,
                        file.id,
                        file.file_conversation,
                        binding.event_id,
                    )
                    .await
                {
                    Ok(reply) => {
                        let status = reply.status;
                        if status == crate::eventlog::sync::FileConsentStatus::Accepted {
                            // Raw transfers skip initial custody and proceed directly to chunks.
                            transfer.phase = if transfer.file.transfer_mode.is_encrypted() {
                                FilePhase::InitialCustody
                            } else {
                                FilePhase::RawChunks
                            };
                        } else {
                            // The consent reply ended this request. Return a
                            // healthy channel to the bounded, policy-fenced pool.
                            if let Some(channel) = transfer.channel.take() {
                                self.recycle_sync_channel(channel);
                            }
                            transfer.sync = super::session::SyncProgress::default();
                            // A pending local download must not pin this file on
                            // its direct route while encrypted custody is available.
                            if status == crate::eventlog::sync::FileConsentStatus::Pending
                                && transfer.candidate_cursor + 1 < transfer.candidate_count
                            {
                                transfer.candidate_cursor += 1;
                                transfer.phase = FilePhase::Dial;
                            } else {
                                transfer.phase = FilePhase::ConsentWait {
                                    retry_after: consent_retry_after(
                                        &reply,
                                        file.transfer_mode,
                                        binding.account.as_deref()
                                            == Some(self.account_id().as_str()),
                                    ),
                                };
                            }
                        }
                    }
                    Err(error) if super::session::file_requires_range(file.chunk_count) => {
                        return Err(error);
                    }
                    Err(_) => {
                        // Pre-consent clients do not understand the appended query.
                        // Their old automatic transfer path remains available.
                        transfer.restart_legacy_dial();
                    }
                }
            }
            FilePhase::InitialCustody => {
                if super::session::file_requires_range(file.chunk_count) {
                    transfer.phase = FilePhase::Chunks;
                    return Ok(false);
                }
                if super::session::request_durable_have(
                    channel,
                    file.file_conversation,
                    final_chunk,
                )
                .await?
                {
                    return Ok(self.file_destination_current(file, destination));
                }
                transfer.phase = FilePhase::Chunks;
            }
            FilePhase::Chunks => {
                if !file.transfer_mode.is_encrypted() {
                    transfer.phase = FilePhase::RawChunks;
                    return Ok(false);
                }
                if super::session::file_requires_range(file.chunk_count) {
                    if super::session::request_large_file_turn(
                        channel,
                        &store,
                        file.file_conversation,
                        Some(final_chunk),
                    )
                    .await?
                    {
                        transfer.phase = FilePhase::FinalCustody;
                        return Ok(self.file_destination_current(file, destination));
                    }
                    return Ok(false);
                }
                if !transfer.legacy && !transfer.ordinary_signed_push_unavailable {
                    match super::session::linear_file::request(
                        channel,
                        &store,
                        file.file_conversation,
                        Some(final_chunk),
                    )
                    .await?
                    {
                        Some(complete) => {
                            if complete {
                                transfer.phase = FilePhase::FinalCustody;
                            }
                            return Ok(complete && self.file_destination_current(file, destination));
                        }
                        None => transfer.ordinary_signed_push_unavailable = true,
                    }
                }
                let complete = transfer
                    .sync
                    .step_burst_paged(
                        channel,
                        &store,
                        file.file_conversation,
                        super::session::FILE_FOLLOWUP_BURST,
                    )
                    .await?;
                if let Some(confirmed) = transfer.sync.remote_have_count() {
                    let confirmed = confirmed.min(file.chunk_count as usize) as u32;
                    let previous = self
                        .outgoing_file_acks
                        .lock()
                        .expect("outgoing file progress lock not poisoned")
                        .insert((file.id, binding.event_id), confirmed);
                    if previous != Some(confirmed) {
                        self.note_file_progress_change();
                    }
                }
                if complete {
                    transfer.phase = FilePhase::FinalCustody;
                }
            }
            FilePhase::RawChunks => {
                return self
                    .send_raw_file_turn(channel, file, destination, false)
                    .await;
            }
            FilePhase::FinalCustody => {
                if super::session::request_durable_have(
                    channel,
                    file.file_conversation,
                    final_chunk,
                )
                .await?
                {
                    return Ok(self.file_destination_current(file, destination));
                }
                return Err(SessionError::NoProgress);
            }
            FilePhase::Dial
            | FilePhase::ConsentWait { .. }
            | FilePhase::RelayManifestLegacy
            | FilePhase::RelayManifestFederated
            | FilePhase::RelayChunksLegacy
            | FilePhase::RelayChunksFederated
            | FilePhase::RelayCustody
            | FilePhase::RelayPlainBytes
            | FilePhase::RelayHeld => unreachable!(),
        }
        Ok(false)
    }

    pub(super) async fn send_raw_file_turn(
        &self,
        channel: &mut crate::transport::SecureChannel<tokio::net::TcpStream>,
        file: &super::delivery_store::FileCard,
        destination: &super::delivery_store::FileDestination,
        feedback: bool,
    ) -> Result<bool, SessionError> {
        let key = (file.id, destination.binding.event_id);
        let _turn = super::session::raw_file::FileTurn::try_acquire(
            &self.raw_send_claims,
            (
                file.file_conversation,
                destination.binding.device.ed25519_pub,
            ),
            MAX_FILE_TRANSFERS,
        )
        .ok_or(SessionError::ResourceUnavailable)?;
        let manifest = self
            .files
            .lock()
            .expect("files lock")
            .manifest(file.file_conversation)?;
        let Some(manifest) = manifest else {
            return Err(SessionError::ResourceUnavailable);
        };
        let source = self
            .load_raw_source(&manifest)
            .map_err(|error| SessionError::Transport(error.into()))?;
        let current = || {
            self.file_destination_current(file, destination)
                && self.file_dispatch_consent_allows(file, destination)
        };
        let done = super::session::raw_file::send_from_file(
            channel,
            &manifest,
            &source,
            feedback,
            current,
            |confirmed| {
                let previous = self
                    .outgoing_file_acks
                    .lock()
                    .expect("outgoing file progress lock not poisoned")
                    .insert(key, confirmed);
                if previous != Some(confirmed) {
                    self.note_file_progress_change();
                }
            },
        )
        .await?;
        if !done {
            return Err(SessionError::NoProgress);
        }
        Ok(current())
    }

    pub(in crate::node) async fn serve_plain_file_fetch(
        &self,
        channel: &mut crate::transport::SecureChannel<tokio::net::TcpStream>,
        file: ConversationId,
        feedback: bool,
    ) -> Result<bool, SessionError> {
        let manifest = self.files.lock().expect("files lock").manifest(file)?;
        let Some(manifest) = manifest.filter(|value| value.uses_verified_ranges()) else {
            return Ok(false);
        };
        let cards = self
            .delivery
            .lock()
            .expect("delivery lock not poisoned")
            .cards_for_file(file);
        for card in cards {
            let destination = card.destinations.iter().find(|destination| {
                destination.active && &destination.binding.device == channel.peer_identity()
            });
            let Some(destination) = destination else {
                continue;
            };
            if !self.file_destination_current(&card, destination)
                || !self.file_dispatch_consent_allows(&card, destination)
            {
                continue;
            }
            let finished = self
                .send_raw_file_turn(channel, &card, destination, feedback)
                .await?;
            if finished {
                self.retire_delivered_file(card.id, destination.binding.event_id)?;
            }
            return Ok(finished);
        }
        self.serve_plain_channel_file_fetch(channel, &manifest, feedback)
            .await
    }

    pub(super) fn retire_delivered_file(
        &self,
        id: EventId,
        original: EventId,
    ) -> Result<(), LogError> {
        let mut delivery = self.delivery.lock().expect("delivery lock not poisoned");
        delivery.retire_file_destination(id, original)?;
        if let Some(file) = delivery.file_card(id)
            && !file.transfer_mode.is_encrypted()
        {
            self.reclaim_inactive_raw_source(&delivery, file.file_conversation);
        }
        Ok(())
    }

    pub(super) fn record_private_attachment_custody(
        &self,
        file: &super::delivery_store::FileCard,
        recipient: &PublicIdentity,
    ) -> Result<(), LogError> {
        let book = self.files.lock().expect("files lock").clone();
        if book.settle_attachment_custody(file.file_conversation, file.id, recipient, None)?
            == CustodySettlement::Changed
        {
            self.note_file_progress_change();
        }
        Ok(())
    }

    pub(super) async fn advance_relay_file_transfer(
        &self,
        transfer: &mut FileTransfer,
    ) -> Result<bool, SessionError> {
        use crate::postoffice::opaque::RelayMailbox;
        let file = &transfer.file;
        let destination = &transfer.destination;
        let binding = &destination.binding;
        let (_, relay) = transfer
            .route
            .as_ref()
            .ok_or(SessionError::UnexpectedMessage)?;
        let current = || {
            self.file_relay_custody_current(file, destination)
                && self.relay_send_allowed(&relay.public)
                && self
                    .roster
                    .lock()
                    .expect("roster lock not poisoned")
                    .get(&relay.public.user_id())
                    .is_some_and(|peer| {
                        peer.post_office
                            && peer.public == relay.public
                            && peer.account_id == relay.account_id
                    })
        };
        if matches!(transfer.phase, FilePhase::RelayHeld) {
            return Ok(false);
        }
        if matches!(transfer.phase, FilePhase::RelayPlainBytes) {
            let mut channel = self.privacy_dial(relay.addr, &relay.public).await?;
            self.upload_plain_relay(&mut channel, file, destination, current)
                .await?;
            self.record_private_attachment_custody(file, &binding.device)?;
            transfer.phase = FilePhase::RelayHeld;
            return Ok(false);
        }
        let channel = transfer
            .channel
            .as_mut()
            .ok_or(SessionError::UnexpectedMessage)?;
        // A pure history continuation checks live consent after its cooperative
        // yield, before reading or sending a row. Do not also read it before
        // the yield. Negotiation, deltas and custody still need admission here.
        let history_first = !matches!(transfer.phase, FilePhase::RelayCustody)
            && transfer
                .opaque
                .as_ref()
                .is_some_and(|progress| progress.private_file_history_continuation());
        if (!history_first && !current())
            || !channel.io_admitted()
            || channel.peer_identity() != &relay.public
        {
            return Err(SessionError::UnexpectedMessage);
        }
        if matches!(transfer.phase, FilePhase::RelayCustody) {
            let (mailbox, final_chunk) = transfer
                .relay_custody
                .ok_or(SessionError::UnexpectedMessage)?;
            if !super::session::request_durable_have(channel, mailbox, final_chunk).await?
                || !current()
            {
                return Err(SessionError::NoProgress);
            }
            self.record_private_attachment_custody(file, &binding.device)?;
            // Exact custody consumed the terminal reply. Reuse this clean
            // sync channel without claiming recipient completion.
            if let Some(channel) = transfer.channel.take() {
                self.recycle_sync_channel(channel);
            }
            transfer.phase = FilePhase::RelayHeld;
            return Ok(false);
        }
        let federated = matches!(
            transfer.phase,
            FilePhase::RelayManifestFederated | FilePhase::RelayChunksFederated
        );
        if federated && !self.bridge_directory_allowed() {
            return Err(SessionError::UnexpectedMessage);
        }
        let chunks = matches!(
            transfer.phase,
            FilePhase::RelayChunksLegacy | FilePhase::RelayChunksFederated
        );
        if transfer.opaque.is_none() {
            let expiry = if chunks {
                self.short_attachment_deadline(file.file_conversation, file.id)?
            } else {
                None
            };
            let mailbox = if let Some(expiry) = expiry {
                if expiry <= super::node::now_millis() / 1000 {
                    return Err(SessionError::ResourceUnavailable);
                }
                RelayMailbox::short_attachment(
                    &self.identity,
                    &binding.device,
                    (!federated).then_some(&relay.public),
                    file.file_conversation,
                    expiry,
                )
            } else if federated {
                RelayMailbox::federated(&self.identity, &binding.device)
            } else {
                RelayMailbox::new(&self.identity, &binding.device, &relay.public)
            }
            .map_err(|error| SessionError::Serialization(error.to_string()))?;
            let conversation = if chunks {
                file.file_conversation
            } else {
                super::conversation::dm_conversation_id(&self.identity.public(), &binding.device)
            };
            transfer.opaque = Some(
                super::opaque_relay::OpaqueMailboxProgress::new_file_dispatch(
                    &relay.public,
                    &binding.device,
                    conversation,
                    mailbox,
                    Some((file.file_conversation, binding.event_id)),
                ),
            );
        }
        let opaque = transfer.opaque.as_mut().unwrap();
        let complete = self
            .advance_opaque_mailbox_if(channel, opaque, &|| {
                current() && (!federated || self.bridge_directory_allowed())
            })
            .await?;
        // A pure continuation already rechecked each network reply. It hands
        // no authority to the next step, which must check again after yielding.
        if history_first && !complete && opaque.private_file_history_continuation() {
            return Ok(false);
        }
        // Final chunk resolution starts with this same live check plus channel
        // and bridge generation validation, before looking up the certificate.
        if !(complete && chunks) && (!current() || (federated && !self.bridge_directory_allowed()))
        {
            return Err(SessionError::UnexpectedMessage);
        }
        if complete {
            if chunks {
                let final_chunk = file.final_chunk.ok_or(SessionError::UnexpectedMessage)?;
                let bridge = self.bridge_generation.load(Ordering::SeqCst);
                let outer = self
                    .resolve_opaque_confirmation(opaque, final_chunk, &|| {
                        current()
                            && channel.io_admitted()
                            && (!federated
                                || (self.bridge_directory_allowed()
                                    && self.bridge_generation.load(Ordering::SeqCst) == bridge))
                    })
                    .await?;
                if !current()
                    || !channel.io_admitted()
                    || (federated
                        && (!self.bridge_directory_allowed()
                            || self.bridge_generation.load(Ordering::SeqCst) != bridge))
                {
                    return Err(SessionError::UnexpectedMessage);
                }
                let outer = outer.ok_or(SessionError::NoProgress)?;
                transfer.relay_custody = Some((opaque.mailbox_id(), outer));
            }
            transfer.opaque = None;
            transfer.phase = match transfer.phase {
                FilePhase::RelayManifestLegacy if self.bridge_directory_allowed() => {
                    FilePhase::RelayManifestFederated
                }
                FilePhase::RelayManifestLegacy | FilePhase::RelayManifestFederated => {
                    if file.transfer_mode.is_encrypted() {
                        FilePhase::RelayChunksLegacy
                    } else {
                        transfer.channel.take();
                        FilePhase::RelayPlainBytes
                    }
                }
                FilePhase::RelayChunksLegacy if self.bridge_directory_allowed() => {
                    FilePhase::RelayChunksFederated
                }
                FilePhase::RelayChunksLegacy | FilePhase::RelayChunksFederated => {
                    FilePhase::RelayCustody
                }
                _ => return Err(SessionError::UnexpectedMessage),
            };
        }
        Ok(false)
    }

    pub(super) async fn upload_plain_relay(
        &self,
        channel: &mut crate::transport::SecureChannel<tokio::net::TcpStream>,
        file: &super::delivery_store::FileCard,
        destination: &super::delivery_store::FileDestination,
        current: impl Fn() -> bool + Send,
    ) -> Result<(), SessionError> {
        use super::session::raw_file;
        use mesh_talk_protocol::plain_custody::Frame;
        let offer = self
            .received_files
            .lock()
            .expect("received files lock")
            .entry(file.id)?
            .ok_or(SessionError::ResourceUnavailable)?;
        let manifest = super::files::validated_manifest(&offer.plaintext)
            .filter(|manifest| {
                manifest.uses_verified_ranges() && manifest.file_conv() == file.file_conversation
            })
            .ok_or(SessionError::ResourceUnavailable)?;
        if !current() {
            return Err(SessionError::ResourceUnavailable);
        }
        let grant = raw_file::custody_grant(
            (&self.identity, &self.account),
            destination.binding.device.clone(),
            channel.peer_identity().clone(),
            file.file_conversation,
            &offer.plaintext,
            file.wall_clock,
        )?;
        let source = self
            .load_raw_source(&manifest)
            .map_err(|error| SessionError::Transport(error.into()))?;
        match raw_file::request_custody(channel, &Frame::Reserve(Box::new(grant))).await? {
            Frame::Held if current() => Ok(()),
            Frame::Admitted => {
                let held =
                    raw_file::send_from_file(channel, &manifest, &source, false, current, |_| {})
                        .await?;
                held.then_some(()).ok_or(SessionError::NoProgress)
            }
            Frame::Unavailable => {
                self.record_attachment_relay_notice(
                    file.file_conversation,
                    super::AttachmentRelayNotice::PlainCustodyUnavailable,
                );
                Err(SessionError::ResourceUnavailable)
            }
            _ => Err(SessionError::ResourceUnavailable),
        }
    }

    /// A separate short probe preserves already admitted sync channels when an
    /// older relay has no capacity preview. The write-side checks remain authoritative.
    pub(in crate::node) async fn encrypted_relay_backpressured(
        &self,
        relay: &crate::discovery::PeerRecord,
        file: ConversationId,
    ) -> bool {
        use mesh_talk_protocol::mailbox::capacity::{FileCapacity, file_capacity_request};
        let manifest = self.files.lock().expect("files lock").manifest(file);
        let Ok(Some(manifest)) = manifest else {
            return false;
        };
        // The relay needs a capacity class, while the encrypted manifest
        // remains the owner of the exact length.
        const CAPACITY_BUCKET: u64 = 16 * 1024 * 1024;
        let estimated_bytes = super::files::estimated_signed_attachment_storage(
            manifest.size(),
            u64::from(manifest.chunk_count()),
        )
        .div_ceil(CAPACITY_BUCKET)
        .saturating_mul(CAPACITY_BUCKET);
        let answer = tokio::time::timeout(std::time::Duration::from_secs(2), async {
            let mut channel = self.privacy_dial(relay.addr, &relay.public).await.ok()?;
            channel
                .send(&file_capacity_request(estimated_bytes))
                .await
                .ok()?;
            FileCapacity::decode(&channel.recv().await.ok()?)
        })
        .await
        .ok()
        .flatten();
        if answer == Some(FileCapacity::Unavailable) {
            self.record_attachment_relay_notice(
                file,
                super::AttachmentRelayNotice::CapacityUnavailable,
            );
            return true;
        }
        false
    }

    pub(super) async fn request_file_manifest_with_reception(
        self: &Arc<Self>,
        channel: &mut crate::transport::SecureChannel<tokio::net::TcpStream>,
        store: &std::sync::Mutex<super::privacy_sync::GuardedSyncStore<'_>>,
        conversation: ConversationId,
    ) -> Result<(), SessionError> {
        let reception = self
            .request_reception_scope(store, channel)
            .ok_or(SessionError::UnexpectedMessage)?;
        let result = super::session::request_round_paged(channel, store, conversation).await;
        self.dispatch_received_sync_work(store);
        drop(reception);
        result.map(|_| ())
    }

    pub(super) fn file_route_candidates(
        &self,
        file: &super::delivery_store::FileCard,
        destination: &super::delivery_store::FileDestination,
        direct: bool,
    ) -> Vec<(bool, crate::discovery::PeerRecord)> {
        let binding = &destination.binding;
        let mut candidates = Vec::new();
        if direct
            && let Some(peer) = self
                .routing_peer(&binding.device.user_id())
                .filter(|peer| peer.public == binding.device && peer.account_id == binding.account)
        {
            candidates.push((false, peer));
        }
        if self.file_relay_custody_current(file, destination) {
            let relays = {
                let roster = self.roster.lock().expect("roster lock not poisoned");
                self.post_office_candidates_for(&roster, &binding.device)
            };
            candidates.extend(
                relays
                    .into_iter()
                    .filter(|peer| self.relay_send_allowed(&peer.public))
                    .map(|peer| (true, peer)),
            );
        }
        candidates
    }

    pub(super) async fn file_route_backpressured(
        &self,
        file: &super::delivery_store::FileCard,
        relay: bool,
        peer: &crate::discovery::PeerRecord,
        has_alternative: bool,
    ) -> bool {
        // A preview only affects route selection. The selected relay always
        // applies the authoritative capacity check of its payload protocol.
        has_alternative
            && relay
            && file.transfer_mode.is_encrypted()
            && self
                .encrypted_relay_backpressured(peer, file.file_conversation)
                .await
    }

    pub(super) async fn retry_file_destination_inner(
        self: &Arc<Self>,
        file: &super::delivery_store::FileCard,
        destination: &super::delivery_store::FileDestination,
        direct: bool,
    ) -> bool {
        let binding = &destination.binding;
        let current = || self.file_destination_current(file, destination);
        if !current() {
            return false;
        }
        match self.recipient_completed_file(file, destination) {
            Ok(true) => return true,
            Ok(false) => {}
            Err(error) => {
                log::warn!("file completion observation deferred: {error}");
                return false;
            }
        }
        let manifest_conv =
            super::conversation::dm_conversation_id(&self.identity.public(), &binding.device);
        let candidates = self.file_route_candidates(file, destination, direct);
        let candidate_count = candidates.len();
        for (index, (relay, peer)) in candidates.into_iter().enumerate() {
            if (relay && !self.relay_send_allowed(&peer.public))
                || (!relay && (peer.public != binding.device || peer.account_id != binding.account))
            {
                continue;
            }
            if self
                .file_route_backpressured(file, relay, &peer, index + 1 < candidate_count)
                .await
            {
                continue;
            }
            #[cfg(test)]
            let phase = std::sync::atomic::AtomicU8::new(0);
            let timeout = match file.transfer_mode {
                crate::file::TransferMode::PlainTcp => FILE_PLAIN_FLUSH_TURN,
                crate::file::TransferMode::Raw => {
                    super::session::raw_file::legacy_exchange_timeout(file.chunk_count)
                }
                crate::file::TransferMode::Encrypted => FILE_EXCHANGE_TIMEOUT,
            };
            let outcome = tokio::time::timeout(timeout, async {
                let Ok(mut channel) = self.privacy_dial(peer.addr, &peer.public).await else {
                    return false;
                };
                #[cfg(test)]
                phase.store(1, std::sync::atomic::Ordering::Relaxed);
                if !current()
                    || (relay && !self.relay_send_allowed(&peer.public))
                    || channel
                        .peer_announcement()
                        .is_some_and(|proof| proof.account_id() != peer.account_id)
                {
                    return false;
                }
                if relay {
                    // Reuse the retained worker's guarded publication state
                    // machine so refusal/cancellation/relay-role changes are
                    // rechecked on every opaque payload page in immediate sends.
                    let mut transfer = FileTransfer::new(file.clone(), destination.clone());
                    transfer.route = Some((true, peer.clone()));
                    transfer.channel = Some(channel);
                    transfer.phase = FilePhase::RelayManifestLegacy;
                    #[cfg(test)]
                    phase.store(6, std::sync::atomic::Ordering::Relaxed);
                    while !matches!(transfer.phase, FilePhase::RelayHeld) {
                        if self
                            .advance_relay_file_transfer(&mut transfer)
                            .await
                            .is_err()
                        {
                            return false;
                        }
                    }
                    #[cfg(test)]
                    phase.store(7, std::sync::atomic::Ordering::Relaxed);
                    return file.transfer_mode.is_encrypted()
                        && self.file_relay_custody_current(file, destination);
                }
                let store = self.sync_store(channel.peer_identity());
                // Publish the manifest first so private recipients/relays can
                // durably reconstruct chunk scope before any chunk disclosure.
                if self
                    .request_file_manifest_with_reception(&mut channel, &store, manifest_conv)
                    .await
                    .is_err()
                {
                    return false;
                }
                if !current() || (relay && !self.relay_send_allowed(&peer.public)) {
                    return false;
                }
                if !relay {
                    if self
                        .offer_file_message_identity(&mut channel, binding.event_id)
                        .await
                        .is_err()
                    {
                        drop(channel);
                        let Ok(reconnected) = self.privacy_dial(peer.addr, &peer.public).await
                        else {
                            return false;
                        };
                        channel = reconnected;
                    }
                    let headers = match self.sticker_chunk_proof(file.file_conversation) {
                        Ok(headers) => headers,
                        Err(error) => {
                            log::warn!("sticker proof lookup deferred: {error}");
                            return false;
                        }
                    };
                    if let Some(headers) = headers {
                        match super::session::request_sticker_file_consent(
                            &mut channel,
                            file.file_conversation,
                            binding.event_id,
                            headers,
                        )
                        .await
                        {
                            Ok(Some(control)) => {
                                let _ = self.accept_file_consent_event(&control, &binding.device);
                            }
                            Ok(None) => {}
                            Err(_) => {
                                drop(channel);
                                let Ok(reconnected) =
                                    self.privacy_dial(peer.addr, &peer.public).await
                                else {
                                    return false;
                                };
                                channel = reconnected;
                            }
                        }
                    }
                    match self
                        .query_file_consent(
                            &mut channel,
                            &peer.public,
                            file.id,
                            file.file_conversation,
                            binding.event_id,
                        )
                        .await
                    {
                        Ok(reply) => {
                            if reply.status != crate::eventlog::sync::FileConsentStatus::Accepted {
                                return false;
                            }
                        }
                        Err(_) if super::session::file_requires_range(file.chunk_count) => {
                            return false;
                        }
                        Err(_) => {
                            // Reconnect before speaking the original chunk protocol.
                            drop(channel);
                            let Ok(reconnected) = self.privacy_dial(peer.addr, &peer.public).await
                            else {
                                return false;
                            };
                            channel = reconnected;
                            if self
                                .request_file_manifest_with_reception(
                                    &mut channel,
                                    &store,
                                    manifest_conv,
                                )
                                .await
                                .is_err()
                            {
                                return false;
                            }
                        }
                    }
                }
                if !file.transfer_mode.is_encrypted() {
                    return self
                        .send_raw_file_turn(&mut channel, file, destination, false)
                        .await
                        .unwrap_or(false);
                }
                let Some(final_chunk) = file.final_chunk else {
                    return false;
                };
                // A target may have verified/saved the file and reclaimed chunks
                // while its early card receipt was already in flight.
                if !relay && !super::session::file_requires_range(file.chunk_count) {
                    #[cfg(test)]
                    phase.store(2, std::sync::atomic::Ordering::Relaxed);
                    match super::session::request_durable_have(
                        &mut channel,
                        file.file_conversation,
                        final_chunk,
                    )
                    .await
                    {
                        Ok(true) => return current(),
                        Ok(false) => {}
                        Err(_) => {
                            #[cfg(test)]
                            phase.store(3, std::sync::atomic::Ordering::Relaxed);
                            // Legacy endpoints may close on the optional probe.
                            // Reconnect and preserve manifest-first ordinary transfer.
                            drop(channel);
                            let Ok(reconnected) = self.privacy_dial(peer.addr, &peer.public).await
                            else {
                                return false;
                            };
                            channel = reconnected;
                            if !current()
                                || channel
                                    .peer_announcement()
                                    .is_some_and(|proof| proof.account_id() != peer.account_id)
                            {
                                return false;
                            }
                            if self
                                .request_file_manifest_with_reception(
                                    &mut channel,
                                    &store,
                                    manifest_conv,
                                )
                                .await
                                .is_err()
                            {
                                return false;
                            }
                        }
                    }
                }
                #[cfg(test)]
                phase.store(4, std::sync::atomic::Ordering::Relaxed);
                if super::session::file_requires_range(file.chunk_count) {
                    if !matches!(
                        super::session::request_large_file_turn(
                            &mut channel,
                            &store,
                            file.file_conversation,
                            Some(final_chunk),
                        )
                        .await,
                        Ok(true)
                    ) {
                        return false;
                    }
                    return current() && (!relay || self.relay_send_allowed(&peer.public));
                } else if super::session::request_file_round_paged(
                    &mut channel,
                    &store,
                    file.file_conversation,
                )
                .await
                .is_err()
                {
                    return false;
                }
                #[cfg(test)]
                phase.store(5, std::sync::atomic::Ordering::Relaxed);
                let held = super::session::request_durable_have(
                    &mut channel,
                    file.file_conversation,
                    final_chunk,
                )
                .await
                .unwrap_or(false);
                held && current() && (!relay || self.relay_send_allowed(&peer.public))
            })
            .await;
            #[cfg(test)]
            if !matches!(outcome, Ok(true)) {
                let stage = [
                    "dial",
                    "manifest",
                    "initial-custody",
                    "legacy-reconnect",
                    "chunks",
                    "final-custody",
                    "relay-chunks",
                    "relay-custody",
                ][phase.load(std::sync::atomic::Ordering::Relaxed) as usize];
                eprintln!(
                    "file-attempt failure stage={stage} timeout={} relay={relay}",
                    outcome.is_err()
                );
            }
            let held = outcome.unwrap_or(false);
            if held {
                return !relay;
            }
        }
        false
    }

    pub(in crate::node) async fn flush_file_delivery(self: &Arc<Self>, id: EventId) {
        let file = {
            let mut store = self.delivery.lock().expect("delivery lock not poisoned");
            if let Err(error) = self.recover_delivery(&mut store) {
                log::warn!("delivery recovery deferred: {error}");
                return;
            }
            store.file_card(id).cloned()
        };
        let Some(file) = file else {
            return;
        };
        for destination in &file.destinations {
            if destination.active
                && self.retry_file_destination(&file, destination).await
                && self
                    .retire_delivered_file(file.id, destination.binding.event_id)
                    .is_ok()
            {
                self.outgoing_file_acks
                    .lock()
                    .expect("outgoing file progress lock not poisoned")
                    .remove(&(file.id, destination.binding.event_id));
            }
        }
    }
}

#[cfg(test)]
enum HistoryRefusal {
    ColdAtYield,
    CachedAtYield,
    CachedAtReply,
    CachedMissAtReply,
    StaleHistoryAtMiss,
}

#[cfg(test)]
#[tokio::test]
async fn private_file_history_continuation_rechecks_consent_after_yield_before_io() {
    assert_private_file_history_continuation(HistoryRefusal::CachedMissAtReply).await;
    assert_private_file_history_continuation(HistoryRefusal::StaleHistoryAtMiss).await;
    assert_private_file_history_continuation(HistoryRefusal::ColdAtYield).await;
    assert_private_file_history_continuation(HistoryRefusal::CachedAtYield).await;
    assert_private_file_history_continuation(HistoryRefusal::CachedAtReply).await;
}

#[cfg(test)]
async fn assert_private_file_history_continuation(refusal: HistoryRefusal) {
    use crate::discovery::Announce;
    use crate::identity::{account::Account, device::DeviceIdentity};
    use crate::node::opaque_relay::{OpaqueMailboxProgress, incremental::HISTORY_PROBE_CHECKS};
    use crate::postoffice::{IndexedPostOffice, federation::IndexedRelayEndpoint};
    use crate::storage::profile::ProfileStorageLease;

    let dir = tempfile::tempdir().unwrap();
    let relay_dir = tempfile::tempdir().unwrap();
    let peer =
        Announce::new_with_account(&DeviceIdentity::generate(), &Account::generate(), "Peer", 9);
    let (node, _, _) = crate::node::test_support::node_with_files(
        dir.path(),
        DeviceIdentity::generate(),
        Account::generate(),
        &peer,
    );
    let account = peer.account_id().unwrap();
    for i in 0..4 {
        node.enqueue_to_account(&account, &[b'a' + i], None)
            .await
            .unwrap();
    }
    let source = dir.path().join("attachment.bin");
    std::fs::write(&source, [91; 64]).unwrap();
    let (card, _) = node
        .enqueue_file_to_account(&account, &source, crate::file::FileKind::File)
        .await
        .unwrap();
    let file = node
        .delivery
        .lock()
        .unwrap()
        .file_card(card)
        .unwrap()
        .clone();
    let destination = file.destinations[0].clone();
    let manifest = destination.binding.event_id;
    let mut transfer = FileTransfer::new(file, destination);

    let identity = DeviceIdentity::generate();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let proof =
        Announce::new_post_office(&identity, "Relay", listener.local_addr().unwrap().port());
    let relay = {
        let mut roster = node.roster.lock().unwrap();
        roster.update(&proof, "127.0.0.1".parse().unwrap(), &node.user_id());
        roster.get(&proof.user_id).unwrap().clone()
    };
    let missing = matches!(
        refusal,
        HistoryRefusal::CachedMissAtReply | HistoryRefusal::StaleHistoryAtMiss
    );
    let open = |dir: &std::path::Path| {
        IndexedPostOffice::open_with_lease(
            ProfileStorageLease::acquire(dir).unwrap(),
            &dir.join("relay.log"),
            "pw",
            DeviceIdentity::from_secret_bytes(identity.secret_bytes().0, identity.secret_bytes().1),
        )
        .unwrap()
    };
    let office = open(relay_dir.path());
    // Same relay key, empty replacement store. Keep the sender's wrapper
    // cache but force real negative HAVE replies during the dispatch.
    let seed_dir = missing.then(|| tempfile::tempdir().unwrap());
    let seed_office = seed_dir.as_ref().map(|dir| open(dir.path()));
    let endpoint = office.clone();
    let server = tokio::spawn(async move {
        for store in seed_office.into_iter().chain([endpoint]) {
            let (stream, _) = listener.accept().await.unwrap();
            let channel = crate::node::transport::secure_accept(stream, &identity)
                .await
                .unwrap();
            IndexedRelayEndpoint::new(store, None, None)
                .serve_connection_checked(channel, None)
                .await
                .unwrap();
        }
    });
    let mut channel = node
        .privacy_sync_dial(relay.addr, &relay.public)
        .await
        .unwrap();
    let cached = !matches!(refusal, HistoryRefusal::ColdAtYield);
    if cached {
        // Publish through a different intent so only the wrapper identities
        // and remote bytes, never the dispatch cursor, can be reused.
        let mut seed = OpaqueMailboxProgress::new_history_publication(
            &relay.public,
            &peer.public(),
            super::conversation::dm_conversation_id(&node.identity.public(), &peer.public()),
            crate::postoffice::opaque::RelayMailbox::new(
                &node.identity,
                &peer.public(),
                &relay.public,
            )
            .unwrap(),
        );
        for _ in 0..128 {
            if node
                .advance_opaque_mailbox(&mut channel, &mut seed)
                .await
                .unwrap()
            {
                break;
            }
        }
        assert!(seed.uploaded().len() >= 4);
        if missing {
            drop(channel);
            channel = node
                .privacy_sync_dial(relay.addr, &relay.public)
                .await
                .unwrap();
        }
    }
    transfer.channel = Some(channel);
    transfer.route = Some((true, relay));
    transfer.phase = FilePhase::RelayManifestLegacy;
    for _ in 0..128 {
        node.advance_relay_file_transfer(&mut transfer)
            .await
            .unwrap();
        if transfer
            .opaque
            .as_ref()
            .is_some_and(|progress| progress.uploaded().len() == 1)
        {
            break;
        }
    }
    let progress = transfer.opaque.as_ref().unwrap();
    assert!(progress.private_file_history_continuation());
    let mailbox = progress.mailbox_id();
    let reads = || {
        node.file_consent
            .lock()
            .unwrap()
            .remote_decision_reads
            .get()
    };
    let before = reads();
    HISTORY_PROBE_CHECKS.set(0);
    node.advance_relay_file_transfer(&mut transfer)
        .await
        .unwrap();
    assert_eq!(transfer.opaque.as_ref().unwrap().uploaded().len(), 2);
    // Cold selection, send and acknowledgement. A miss also needs admission
    // to the initial HAVE. A hit needs just the two checks around HAVE.
    let (consent, probes) = match (cached, missing) {
        (true, true) => (4, 1),
        (true, false) => (2, 2),
        (false, _) => (3, 0),
    };
    assert_eq!(reads() - before, consent);
    assert_eq!(HISTORY_PROBE_CHECKS.get(), probes);
    let held = || office.mailbox_delta_page(&mailbox, None, 64).unwrap().ids;
    let previous = held();
    let before = reads();
    if missing || matches!(refusal, HistoryRefusal::CachedAtReply) {
        let stale = matches!(refusal, HistoryRefusal::StaleHistoryAtMiss);
        let source = node.clone();
        transfer
            .channel
            .as_mut()
            .unwrap()
            .set_test_frame_observer(std::sync::Arc::new(move |sent, bytes| {
                if !sent
                    && let Some((_, _, present)) =
                        crate::node::session::durable_have_response_for_test(bytes)
                {
                    assert_ne!(present, missing);
                    if stale {
                        source
                            .privacy
                            .generation
                            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    } else {
                        source
                            .record_outgoing_file_consent(
                                card,
                                manifest,
                                crate::eventlog::sync::FileConsentStatus::Declined,
                            )
                            .unwrap();
                    }
                }
            }));
        let result = node.advance_relay_file_transfer(&mut transfer).await;
        if stale {
            assert!(matches!(
                result,
                Err(SessionError::Store(LogError::StaleCursor))
            ));
        } else {
            assert!(matches!(result, Err(SessionError::UnexpectedMessage)));
        }
        assert_eq!(
            reads() - before,
            2,
            "refusal at the reply must abort before progress"
        );
    } else {
        transfer
            .channel
            .as_mut()
            .unwrap()
            .set_test_frame_observer(std::sync::Arc::new(|sent, _| {
                assert!(!sent, "refusal at the yield must prevent any request");
            }));
        let turn = node.advance_relay_file_transfer(&mut transfer);
        tokio::pin!(turn);
        assert!(futures_util::poll!(&mut turn).is_pending());
        assert_eq!(reads(), before, "no consent pre-read before the yield");
        node.record_outgoing_file_consent(
            card,
            manifest,
            crate::eventlog::sync::FileConsentStatus::Declined,
        )
        .unwrap();
        assert!(matches!(turn.await, Err(SessionError::UnexpectedMessage)));
        assert_eq!(reads() - before, 1, "a failed check must abort immediately");
    }
    assert_eq!(transfer.opaque.as_ref().unwrap().uploaded().len(), 2);
    assert!(
        transfer
            .opaque
            .as_ref()
            .unwrap()
            .private_file_history_continuation()
    );
    assert_eq!(held(), previous);
    drop(transfer);
    server.await.unwrap();
}
