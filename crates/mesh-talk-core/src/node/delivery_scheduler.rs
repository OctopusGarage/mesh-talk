//! File delivery scheduling state and worker orchestration.
use super::*;

pub enum FileHoldKind {
    ConsentWait { observed_files: Option<u64> },
    RelayHeld(Box<RelayHeldObservation>),
}
pub struct FileHold {
    pub(super) key: FileKey,
    pub(super) until: std::time::Instant,
    pub(super) kind: FileHoldKind,
}

#[derive(Default)]
pub struct FileDeliveryScheduler {
    pub(super) pending_cursor: Option<FileKey>,
    pub(super) active_cursor: Option<FileKey>,
    pub(super) transfers: std::collections::HashMap<FileKey, FileTransfer>,
    pub(super) workers: tokio::task::JoinSet<FileStepResult>,
    pub(super) running_sockets: std::collections::HashSet<FileKey>,
    pub(super) retries: super::delivery_retry::RetrySchedule<FileKey, FileRoutes>,
    pub(super) parked: std::collections::HashMap<FileKey, FileContinuation>,
    // Bounded scheduling hints, not custody/delivery truth. Eviction merely
    // permits an earlier retry after other destinations have had their turn.
    pub(super) relay_cooldowns: std::collections::VecDeque<FileHold>,
}

#[derive(Clone, Copy)]
pub struct FileScan {
    pub(super) cursor: Option<FileKey>,
    pub(super) slots: usize,
}

impl FileScan {
    pub(super) fn read(self, store: &DeliveryStore) -> (Vec<FileWork>, Option<FileKey>) {
        let mut files = Vec::with_capacity(self.slots);
        let mut cursor = self.cursor;
        for _ in 0..self.slots {
            let Some((file, destination)) = store.next_file_destination(cursor) else {
                break;
            };
            let key = (file.id, destination.binding.event_id);
            if files.iter().any(|(previous, reference): &FileWork| {
                (previous.id, reference.binding.event_id) == key
            }) {
                break;
            }
            cursor = Some(key);
            files.push((file, destination));
        }
        (files, cursor)
    }
}

impl FileDeliveryScheduler {
    pub(super) fn park_failed_transfer(
        &mut self,
        key: FileKey,
        transfer: Option<FileTransfer>,
        routes: FileRoutes,
        observed_files: Option<u64>,
    ) {
        let parked = match transfer {
            None => FileContinuation {
                routes,
                observed_files,
                recipient_observation: None,
                candidate_cursor: 0,
                legacy: false,
                sticker_proof_attempted: false,
                identity_offered: false,
            },
            Some(transfer) => transfer.into_continuation(routes, observed_files),
        };
        self.parked.insert(key, parked);
    }

    pub(super) async fn reset_network(&mut self) {
        self.workers.shutdown().await;
        self.running_sockets.clear();
        self.transfers.clear();
        self.relay_cooldowns.clear();
        self.retries.clear();
        self.parked.clear();
    }

    pub(super) fn scan(&mut self, node: &Node) -> FileScan {
        self.scan_at(node, std::time::Instant::now())
    }

    pub(super) fn refresh_held(&mut self, node: &Node, now: std::time::Instant) -> bool {
        let before = self.relay_cooldowns.len();
        let roster = node.roster.lock().expect("roster lock not poisoned");
        self.relay_cooldowns
            .retain_mut(|hold| match &mut hold.kind {
                FileHoldKind::ConsentWait { .. } => true,
                FileHoldKind::RelayHeld(observation) => !observation.refresh(&roster, now),
            });
        self.relay_cooldowns.len() < before
    }

    pub(super) fn scan_at(&mut self, node: &Node, now: std::time::Instant) -> FileScan {
        node.prune_file_transfers(&mut self.transfers);
        let generation = node.privacy.generation.load(Ordering::Acquire);
        let files = *node.file_changes.borrow();
        self.relay_cooldowns.retain_mut(|hold| {
            if hold.until <= now {
                return false;
            }
            match &mut hold.kind {
                FileHoldKind::RelayHeld(observation) => observation.policy_generation == generation,
                FileHoldKind::ConsentWait { observed_files } => {
                    if *observed_files == Some(files) {
                        return true;
                    }
                    match node.outgoing_file_consent_status(hold.key.0, hold.key.1) {
                        Ok(status) => {
                            *observed_files = Some(files);
                            status != Some(crate::eventlog::sync::FileConsentStatus::Accepted)
                        }
                        Err(error) => {
                            log::warn!("file consent retry observation failed: {error}");
                            true
                        }
                    }
                }
            }
        });
        node.prune_outgoing_file_acks();
        FileScan {
            cursor: self.pending_cursor,
            slots: MAX_FILE_TRANSFERS - self.transfers.len() - self.workers.len(),
        }
    }

    pub(super) fn admit(&mut self, node: &Node, files: Vec<FileWork>, cursor: Option<FileKey>) {
        self.admit_at(node, files, cursor, std::time::Instant::now());
    }

    pub(super) fn admit_at(
        &mut self,
        node: &Node,
        files: Vec<FileWork>,
        cursor: Option<FileKey>,
        now: std::time::Instant,
    ) {
        self.pending_cursor = cursor;
        node.prune_file_transfers(&mut self.transfers);
        for (file, destination) in files {
            let key = (file.id, destination.binding.event_id);
            // Queued transfers and workers own their next authority check.
            // A held destination must wait for scan to release it.
            if self.transfers.contains_key(&key)
                || self.running_sockets.contains(&key)
                || self.relay_cooldowns.iter().any(|hold| hold.key == key)
            {
                continue;
            }
            if !node.file_destination_current(&file, &destination) {
                self.parked.remove(&key);
                self.retries.forget(&key);
                continue;
            }
            if self.transfers.len() + self.workers.len() >= MAX_FILE_TRANSFERS {
                continue;
            }

            let waiting = self.retries.waiting(&key, now);
            let mut continuation = None;
            if waiting || self.parked.contains_key(&key) {
                let files = *node.file_changes.borrow();
                // The hint can only keep a failed destination asleep. Compare
                // live policy, relay eligibility and endpoints on every wake.
                // A changed route or deadline still needs a fresh consent read
                // before restoring a cursor. Never pass this hint to a worker.
                if waiting
                    && let Some(previous) = self.parked.get(&key)
                    && previous.observed_files == Some(files)
                    && previous.routes
                        == node.file_route_inputs(&destination, true, previous.routes.custody)
                    && self
                        .retries
                        .remaining(&key, &previous.routes, now)
                        .is_some()
                {
                    continue;
                }
                let routes = node.file_retry_routes(&file, &destination);
                if !routes.current {
                    self.parked.remove(&key);
                    self.retries.forget(&key);
                    continue;
                }
                if !self.retries.ready(&key, &routes, now) {
                    if let Some(previous) = self.parked.get_mut(&key)
                        && previous.routes == routes
                    {
                        previous.observed_files = routes.custody.then_some(files);
                    }
                    continue;
                }
                continuation = self
                    .parked
                    .remove(&key)
                    .filter(|previous| previous.routes == routes);
            }
            // Fresh work has no prior cursor or deadline to qualify. Its
            // first route observation belongs to advance_at, before reserve.
            let mut transfer = FileTransfer::new(file, destination);
            if let Some(continuation) = continuation {
                transfer.apply_continuation(continuation);
            }
            self.transfers.insert(key, transfer);
        }
    }

    pub(super) fn advance(&mut self, node: &std::sync::Arc<Node>) {
        self.advance_at(node, std::time::Instant::now());
    }

    // Only a clean, already admitted continuation can reuse the retry
    // fingerprint. Current I/O authority remains entirely with the worker.
    pub(super) fn step_routes(
        &self,
        node: &Node,
        key: FileKey,
        transfer: &FileTransfer,
        files: u64,
        now: std::time::Instant,
    ) -> (FileRoutes, bool) {
        if transfer.retry_observed_files == Some(files)
            && !matches!(transfer.phase, FilePhase::Dial)
            && self
                .retries
                .status(&key)
                .is_some_and(|s| !s.reserved && s.next <= now)
            && node.file_destination_current(&transfer.file, &transfer.destination)
        {
            let routes = node.file_route_inputs(&transfer.destination, true, true);
            if !self.retries.routes_changed(&key, &routes) {
                return (routes, true);
            }
        }
        (
            node.file_retry_routes(&transfer.file, &transfer.destination),
            false,
        )
    }

    pub(super) fn advance_at(&mut self, node: &std::sync::Arc<Node>, now: std::time::Instant) {
        // Each exchange owns its socket until a clean protocol boundary. Slow
        // peers consume one bounded worker, never the serial delivery loop.
        let mut keys = self.transfers.keys().copied().collect::<Vec<_>>();
        keys.sort_unstable();
        if let Some(cursor) = self.active_cursor {
            let offset = keys.partition_point(|key| *key <= cursor);
            keys.rotate_left(offset);
        }
        let mut sockets = self.running_sockets.len()
            + self
                .transfers
                .values()
                .filter(|t| t.channel.is_some())
                .count();
        for key in keys {
            let transfer = &self.transfers[&key];
            let dial = matches!(transfer.phase, FilePhase::Dial);
            if dial && sockets >= MAX_FILE_SOCKETS {
                continue;
            }
            self.active_cursor = Some(key);
            let Some(work) = node.runtime_work.admit() else {
                return;
            };
            let files = *node.file_changes.borrow();
            let (routes, reused) = self.step_routes(node, key, transfer, files, now);
            let Some((token, evicted)) = self.retries.reserve(key, routes.clone(), now) else {
                // Cooled/capacity-deferred keys retain durable intent but own no
                // transfer or socket slot. The scan cursor already passed them.
                self.transfers.remove(&key);
                continue;
            };
            if let Some(evicted) = evicted {
                self.parked.remove(&evicted);
            }
            if dial {
                sockets += 1;
            }
            self.running_sockets.insert(key);
            #[cfg(test)]
            node.file_transfer_peak.fetch_max(
                self.transfers.len() + self.workers.len(),
                std::sync::atomic::Ordering::SeqCst,
            );
            let mut transfer = self.transfers.remove(&key).unwrap();
            transfer.retry_observed_files = None;
            let file = transfer.file.clone();
            let destination = transfer.destination.clone();
            let node = node.clone();
            self.workers.spawn(work.track(async move {
                let mut transfers = std::collections::HashMap::from([(key, transfer)]);
                let outcome = node
                    .retry_file_step_outcome(&file, &destination, &mut transfers)
                    .await;
                (
                    key,
                    transfers,
                    FileStepCompletion {
                        // A reused hint must never qualify a new failure cooldown.
                        observed_files: (routes.custody
                            && (!reused || matches!(outcome, FileStepOutcome::Clean(false))))
                        .then_some(files),
                        token,
                        routes,
                        outcome,
                    },
                )
            }));
        }
    }

    pub(super) fn finish(
        &mut self,
        node: &Node,
        result: Result<FileStepResult, tokio::task::JoinError>,
        diagnostic: &mut DeliveryDiagnosticThrottle,
    ) -> bool {
        self.finish_at(node, result, diagnostic, std::time::Instant::now())
    }

    pub(super) fn finish_at(
        &mut self,
        node: &Node,
        result: Result<FileStepResult, tokio::task::JoinError>,
        diagnostic: &mut DeliveryDiagnosticThrottle,
        now: std::time::Instant,
    ) -> bool {
        let Ok((key, mut transfers, completion)) = result else {
            // Never retain reservations after a panicked child; drop cancels the
            // other workers and the owning accept loop retires on this failure.
            self.running_sockets.clear();
            self.workers.abort_all();
            return false;
        };
        if !self.retries.owns(&key, completion.token) {
            return false;
        }
        self.running_sockets.remove(&key);
        let mut failed = matches!(completion.outcome, FileStepOutcome::Failed);
        if completion.outcome.complete() {
            if node.retire_delivered_file(key.0, key.1).is_err() {
                diagnostic.warn_if_due();
                failed = true;
            } else {
                node.delivery_notify.notify_one();
                node.outgoing_file_acks
                    .lock()
                    .expect("outgoing file progress lock not poisoned")
                    .remove(&key);
                // Retiring a private destination changes sender progress only.
                // Keep the completed group discovery cursor parked.
                node.note_file_progress_change();
            }
        }
        if !failed
            && let Some(transfer) = transfers.get(&key)
            && !matches!(
                transfer.phase,
                FilePhase::RelayHeld | FilePhase::ConsentWait { .. }
            )
        {
            self.retries.continue_transfer(&key, completion.token, now);
        } else {
            self.retries.complete(&key, completion.token, !failed, now);
        }
        if failed {
            // Exhausting all candidates drops the socket and transfer. The
            // retry deadline and its observation must survive that boundary.
            self.park_failed_transfer(
                key,
                transfers.remove(&key),
                completion.routes,
                completion.observed_files,
            );
            // Failure never manufactures an immediate wake.
            return false;
        }
        if let Some(mut transfer) = transfers.remove(&key) {
            let kind = match transfer.phase {
                FilePhase::RelayHeld => transfer.held_observation.and_then(|mut observation| {
                    let generation = node.privacy.generation.load(Ordering::Acquire);
                    let changed = {
                        let roster = node.roster.lock().expect("roster lock not poisoned");
                        observation.refresh(&roster, now)
                    };
                    (!changed && observation.policy_generation == generation)
                        .then_some(FileHoldKind::RelayHeld(Box::new(observation)))
                }),
                FilePhase::ConsentWait { .. } => Some(FileHoldKind::ConsentWait {
                    observed_files: None,
                }),
                _ => {
                    transfer.retry_observed_files = completion.observed_files;
                    self.transfers.insert(key, transfer);
                    // This admitted transfer owns its next exchange. The
                    // durable destination, receipt and peer queues did not change.
                    return true;
                }
            };
            if let Some(kind) = kind {
                let delay = match transfer.phase {
                    FilePhase::ConsentWait { retry_after } => retry_after,
                    _ => FILE_RELAY_RETRY,
                };
                if self.relay_cooldowns.len() == MAX_RELAY_CUSTODY_HINTS {
                    self.relay_cooldowns.pop_front();
                }
                self.relay_cooldowns.push_back(FileHold {
                    key,
                    until: now + delay,
                    kind,
                });
                #[cfg(test)]
                if matches!(
                    self.relay_cooldowns.back().unwrap().kind,
                    FileHoldKind::RelayHeld(_)
                ) {
                    node.trace_account_client(&node.identity.public(), || {
                        "file_relay_held_installed".into()
                    });
                }
                node.delivery_notify.notify_one();
            }
        }
        false
    }
}
