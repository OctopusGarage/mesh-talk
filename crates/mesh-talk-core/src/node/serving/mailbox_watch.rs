//! Participant-owned mailbox watches; hints invalidate, existing drains ingest.
use super::*;
use crate::node::work_observation::reason as work;
use crate::storage::work_summary::{self, WatchChange};
use futures_util::{FutureExt, StreamExt, stream::FuturesUnordered};
use mesh_talk_protocol::mailbox::{RelayMailbox, rpc::MailboxCursor, watch::MailboxWatchToken};

type Watch = (SecureChannel<TcpStream>, Box<Observation>);
const WATCH_REPAIR: Duration = Duration::from_secs(300);
const LOCAL_REPAIR_COALESCE: Duration = Duration::from_secs(1);
const REPEAT_DELTA_INTERVAL: Duration = Duration::from_secs(1);

// A completed pass covers at most 64 observed scopes. Keep their exact
// owners across socket replacement, never a grant to ingest or acknowledge.
struct Observation {
    peers: Vec<DrainPeer>,
    federated: bool,
    owners: Vec<usize>,
    tokens: Vec<MailboxWatchToken>,
    source: u64,
    repair_at: tokio::time::Instant,
    changed: Option<u64>,
    // A socket loss permits one rearm after ordinary receive. Only a
    // validated WAIT response restores this opportunity on that observation.
    recovering: bool,
}

impl Observation {
    fn matches(&self, peers: &[DrainPeer], federated: bool) -> bool {
        self.federated == federated && self.peers == peers
    }

    fn after_disconnect(mut self: Box<Self>, error: &SessionError) -> Option<Box<Self>> {
        if self.recovering || !super::super::session_pool::retryable_sync_error(error) {
            return None;
        }
        // Keep the last validated predicate to cover arrivals during the
        // replacement pass. The old peer subset cannot establish coverage.
        self.changed = None;
        self.recovering = true;
        Some(self)
    }

    fn can_resume(&self, source: u64, now: tokio::time::Instant) -> bool {
        !self.recovering || (self.source == source && now < self.repair_at)
    }

    // The session already validated token count, order and conversation IDs.
    // A replacement store, destructive change or equal repair response
    // requires another full pass. Either mailbox selects the whole peer.
    // Only another revision-only wake of the same peer set can be paced.
    // A changed eligibility floor can expose older work and stays immediate.
    fn advance(&mut self, next: Vec<MailboxWatchToken>) -> Option<WatchChange> {
        let mut mask = 0u64;
        let mut change = None;
        for ((old, new), owner) in self.tokens.iter().zip(&next).zip(&self.owners) {
            if old == new {
                continue;
            }
            mask |= 1u64 << owner;
            change = change.max(Some(if old.store_uuid != new.store_uuid {
                WatchChange::Store
            } else if old.epoch != new.epoch {
                WatchChange::Epoch
            } else if new.revision < old.revision {
                WatchChange::Rewind
            } else if old.first_seen != new.first_seen {
                WatchChange::FirstSeen
            } else {
                WatchChange::Revision
            }));
        }
        if change == Some(WatchChange::Revision) && self.changed == Some(mask) {
            change = Some(WatchChange::Repeat);
        }
        self.changed = match change {
            Some(WatchChange::Revision | WatchChange::Repeat | WatchChange::FirstSeen) => {
                Some(mask)
            }
            _ => None,
        };
        self.recovering = false;
        self.tokens = next;
        change
    }

    fn changed_peers(&self, source: u64, now: tokio::time::Instant) -> Option<u64> {
        self.changed
            .filter(|_| self.source == source && now < self.repair_at)
    }

    // MTOM1 and MTOW1 read the same store revision. Only an already
    // consumed revision can replace WAIT's predicate. Never sample the
    // relay after draining: that could hide an arrival in the rearm gap.
    fn covered_revision(&self, cursor: &MailboxCursor) -> Option<(usize, i64)> {
        let index = self
            .tokens
            .binary_search_by(|t| {
                t.conversation
                    .as_bytes()
                    .cmp(cursor.conversation.as_bytes())
            })
            .ok()?;
        let token = &self.tokens[index];
        (cursor.window.is_none()
            && cursor.store_uuid == token.store_uuid
            && cursor.epoch == token.epoch
            && cursor.first_seen == token.first_seen
            && cursor.revision > token.revision)
            .then_some((index, cursor.revision))
    }
}

fn selected_turns(
    batch: std::ops::Range<usize>,
    peers: usize,
    changed: Option<u64>,
) -> impl Iterator<Item = usize> {
    batch.filter(move |turn| changed.is_none_or(|mask| mask & (1u64 << (turn % peers)) != 0))
}

enum Completion {
    Drain {
        result: Option<bool>,
        watch: Option<Box<Watch>>,
        retry_watch: Option<Duration>,
        fallback_completed: Option<tokio::time::Instant>,
    },
    Watch(Box<Observation>),
    WatchLost(Option<Box<Observation>>),
    Repair,
}

struct DrainCancellation {
    key: DrainKey,
    abort: futures_util::future::AbortHandle,
    // Only a successfully rearmed watch carries a completed pass's source.
    watch_source: Option<u64>,
}

impl Node {
    // Called only after dropping the watch socket. The existing abortable
    // wait owns this delay, without reserving a drain slot. Never move the
    // deadline forward on new arrivals or overwrite the observed tokens.
    async fn pace_watch_delta(&self, state: &Observation, armed_at: tokio::time::Instant) {
        let until = (armed_at + REPEAT_DELTA_INTERVAL).min(state.repair_at);
        if until > tokio::time::Instant::now()
            && self
                .storage
                .database()
                .with_source_epoch(state.source, || ())
                .is_some()
        {
            crate::storage::work_summary::activity(
                crate::storage::work_summary::Activity::WatchPaced,
            );
            tokio::time::sleep_until(until).await;
        }
    }

    fn apply_local_receive_repair(
        &self,
        attempts: &[DrainCancellation],
        dirty: &mut Vec<DrainKey>,
        ready: &mut Vec<(DrainKey, Box<Observation>)>,
    ) {
        // A remote wake can finish a fresh pass before the coalesced local
        // deadline. Verify its original source without waiting on a writer.
        // A later commit retains its own notification on the same subscription.
        let database = self.storage.database();
        let epoch = database.source_epoch();
        let current = database.with_source_epoch(epoch, || epoch);
        let mut covered = 0;
        for attempt in attempts {
            if let Some(source) = attempt.watch_source {
                if Some(source) == current {
                    covered += 1;
                    continue;
                }
                attempt.abort.abort();
            }
            // Keep in-flight drains alive, with at most one pending follow-up.
            if !dirty.contains(&attempt.key) {
                dirty.push(attempt.key.clone());
            }
        }
        // A matching ready watch still has to process its remote notification.
        ready.retain(|(_, state)| Some(state.source) == current);
        covered += ready.len();
        if covered != 0 {
            crate::storage::work_summary::activity_count(
                crate::storage::work_summary::Activity::WatchCovered,
                covered as u64,
            );
        }
    }

    fn parked_receive_deadline(
        &self,
        candidates: &[PeerRecord],
        active: &[DrainKey],
        watching: &[DrainKey],
        now: tokio::time::Instant,
    ) -> tokio::time::Instant {
        // Expiring retry cooldowns do not publish an event. Only fully watched
        // or currently owned relays may use the long quiet deadline.
        let waiting = candidates
            .iter()
            .filter(|peer| {
                let key = self.drain_key(peer);
                !active.contains(&key) && !watching.contains(&key)
            })
            .map(|peer| peer.public.user_id())
            .collect::<Vec<_>>();
        let retries = self
            .relay_retry_after
            .lock()
            .expect("relay retry lock not poisoned");
        waiting.iter().fold(now + WATCH_REPAIR, |deadline, id| {
            let due = retries
                .get(id)
                .copied()
                .map(tokio::time::Instant::from_std)
                .unwrap_or(now + POST_OFFICE_DRAIN_INTERVAL);
            deadline.min(due.max(now))
        })
    }

    fn receive_watch_scopes(
        &self,
        po: &PeerRecord,
        peers: &[DrainPeer],
        federated: bool,
    ) -> Option<(Vec<ConversationId>, Vec<usize>)> {
        if peers.is_empty() || peers.len() > if federated { 32 } else { 64 } {
            return None;
        }
        let mut scopes = Vec::new();
        for (index, peer) in peers.iter().enumerate() {
            if peer.history_only && !federated {
                return None;
            }
            let other = &peer.public;
            if !peer.history_only {
                scopes.push((
                    RelayMailbox::derive_id(&self.identity, other, Some(&po.public)).ok()?,
                    index,
                ));
            }
            if federated {
                scopes.push((
                    RelayMailbox::derive_id(&self.identity, other, None).ok()?,
                    index,
                ));
            }
        }
        scopes.sort_unstable_by_key(|(conversation, _)| *conversation.as_bytes());
        if scopes.is_empty() || scopes.windows(2).any(|w| w[0].0 == w[1].0) {
            return None;
        }
        Some(scopes.into_iter().unzip())
    }

    async fn drain_with_watch(
        &self,
        po: PeerRecord,
        try_watch: bool,
        mut observed: Option<Box<Observation>>,
    ) -> Completion {
        self.observe_mailbox_work(work::RECEIVE_DRAIN_START, None);
        if self.cached_peer_snapshot_async().await.is_err() {
            log::warn!("verified discovery cache update failed");
        }
        let source = self.storage.database().source_epoch();
        let (peers, pending) = self.post_office_drain_peers();
        let federated = self.bridge_directory_allowed();
        // A partial scope cannot establish quietness. Drain current peers now
        // and let the existing drain deadline revisit missing authority.
        if pending
            || observed.as_ref().is_some_and(|state| {
                !state.matches(&peers, federated)
                    || !state.can_resume(source, tokio::time::Instant::now())
            })
        {
            observed = None;
        }
        if peers.is_empty() {
            self.observe_mailbox_work(work::RECEIVE_DRAIN_EMPTY, None);
            return Completion::Drain {
                result: None,
                watch: None,
                retry_watch: None,
                fallback_completed: None,
            };
        }
        let mut retry_watch = None;
        let mut legacy_channel = None;
        if !pending && observed.is_none() && try_watch {
            if let Some((scopes, owners)) = self.receive_watch_scopes(&po, &peers, federated) {
                let negotiation = tokio::time::timeout(self.mailbox_exchange_budget(&po), async {
                    let mut channel = self.privacy_watch_dial(po.addr, &po.public).await?;
                    if !super::super::session::mailbox_watch::negotiate(&mut channel).await? {
                        // Explicit legacy support stays on this authenticated
                        // connection. Transfer actual capacity before using it
                        // as an ordinary sequential exchange; no second dial.
                        channel.retain_connection_permits(self.sessions.receive_outbound().await?);
                        return Ok((None, Some(channel)));
                    }
                    let tokens =
                        super::super::session::mailbox_watch::observe(&mut channel, &scopes)
                            .await?;
                    Ok::<_, SessionError>((Some(tokens), None))
                })
                .await;
                match negotiation {
                    Ok(Ok((Some(tokens), _))) => {
                        self.observe_mailbox_work(work::RECEIVE_NEGOTIATE_SUPPORTED, None);
                        observed = Some(Box::new(Observation {
                            peers: peers.clone(),
                            federated,
                            owners,
                            tokens,
                            source,
                            repair_at: tokio::time::Instant::now() + WATCH_REPAIR,
                            changed: None,
                            recovering: false,
                        }));
                    }
                    Ok(Ok((None, channel))) => {
                        self.observe_mailbox_work(work::RECEIVE_NEGOTIATE_LEGACY, None);
                        legacy_channel = channel;
                        retry_watch = Some(WATCH_REPAIR);
                    }
                    _ => {
                        self.observe_mailbox_work(work::RECEIVE_NEGOTIATE_ERROR, None);
                        retry_watch = Some(Duration::from_secs(30));
                    }
                }
            } else {
                self.observe_mailbox_work(work::RECEIVE_SCOPE_LIMIT, None);
                retry_watch = Some(WATCH_REPAIR);
            }
        }
        // Only tokens survive connection replacement. Never park a watch socket
        // during a drain or while waiting for a drain slot.
        // Only a complete pass can supply a baseline. Keep the original cursor
        // coordinates so interruptions still rotate fairly across the full set.
        let changed = observed
            .as_ref()
            .and_then(|state| state.changed_peers(source, tokio::time::Instant::now()));
        #[cfg(test)]
        if let Some(mask) = changed {
            self.trace_account_client(&po.public, || {
                format!(
                    "watch_delta selected={} total={}",
                    mask.count_ones(),
                    peers.len()
                )
            });
        }
        if changed.is_some() {
            crate::storage::work_summary::activity(
                crate::storage::work_summary::Activity::WatchDelta,
            );
        }
        // One pass visits each unique scope once (at most 64). Keep only
        // advances and drop them with the attempt on any interruption.
        let advances = std::sync::Mutex::new(Vec::new());
        let report = |cursor: &MailboxCursor| {
            if let Some(update) = observed.as_ref().and_then(|s| s.covered_revision(cursor)) {
                advances.lock().expect("watch advances").push(update);
            }
        };
        let mode = DrainMode::Background(changed.is_some().then_some(&report));
        for batch in self.drain_batches(&po.public.user_id(), peers.len()) {
            let mut batch = selected_turns(batch, peers.len(), changed).peekable();
            if batch.peek().is_none() {
                continue;
            }
            if let Some(reason) = self
                .drain_one_post_office_with_channel(&po, &peers, batch, legacy_channel.take(), mode)
                .await
                .watch_interruption()
            {
                self.observe_mailbox_work(reason, None);
                return Completion::Drain {
                    result: Some(false),
                    watch: None,
                    retry_watch: Some(Duration::from_secs(30)),
                    fallback_completed: None,
                };
            }
        }
        let mut watch = None;
        let mut fallback_completed = None;
        if let Some(mut state) = observed {
            let advances = advances.into_inner().expect("watch advances");
            if changed.is_none() {
                state.source = source;
                state.changed = None;
                state.repair_at = tokio::time::Instant::now() + WATCH_REPAIR;
            } else if !advances.is_empty()
                && tokio::time::Instant::now() < state.repair_at
                && self
                    .storage
                    .database()
                    .with_source_epoch(source, || {
                        for &(index, revision) in &advances {
                            state.tokens[index].revision = revision;
                        }
                    })
                    .is_some()
            {
                work_summary::activity_count(
                    work_summary::Activity::WatchConsumed,
                    advances.len() as u64,
                );
                #[cfg(test)]
                for _ in &advances {
                    self.trace_account_client(&po.public, || "mailbox_watch_covered".into());
                }
            }
            #[cfg(test)]
            self.trace_account_client(&po.public, || "mailbox_watch_rearming".into());
            // Spend the ordinary receive delay on rearming. A failed dial
            // must not start another delay after consuming that interval.
            let now = tokio::time::Instant::now();
            let deadline = if state.recovering {
                fallback_completed = Some(now);
                now + POST_OFFICE_DRAIN_INTERVAL
            } else {
                now + self.mailbox_exchange_budget(&po)
            };
            let rearmed = tokio::time::timeout_at(deadline, async {
                let mut channel = self.privacy_watch_dial(po.addr, &po.public).await?;
                if !super::super::session::mailbox_watch::negotiate(&mut channel).await? {
                    return Err(SessionError::ResourceUnavailable);
                }
                Ok::<_, SessionError>((channel, state))
            })
            .await;
            match rearmed {
                Ok(Ok(current)) => {
                    self.observe_mailbox_work(work::RECEIVE_REARM_OK, None);
                    #[cfg(test)]
                    self.trace_account_client(&po.public, || "mailbox_watch_armed".into());
                    watch = Some(current);
                }
                _ => {
                    self.observe_mailbox_work(work::RECEIVE_REARM_ERROR, None);
                    retry_watch = Some(Duration::from_secs(30));
                }
            }
        }
        self.observe_mailbox_work(work::RECEIVE_DRAIN_SUCCESS, None);
        Completion::Drain {
            result: Some(true),
            watch: watch.map(Box::new),
            retry_watch,
            fallback_completed,
        }
    }

    pub(super) async fn run_watched_post_office_drains(self: Arc<Self>) {
        let mut network = self.network_changes.subscribe();
        let mut members = self
            .account_devices
            .lock()
            .expect("account devices")
            .subscribe_membership_changes();
        let mut roster = self
            .roster
            .lock()
            .expect("roster mutex not poisoned")
            .subscribe_changes();
        let mut source = self.storage.database().subscribe_source_changes();
        loop {
            let _ = *source.borrow_and_update();
            let generation = self
                .privacy
                .generation
                .load(std::sync::atomic::Ordering::SeqCst);
            let mut candidates = self.post_office_drain_candidates();
            let mut schedule = PostOfficeDrainSchedule::default();
            let mut active = Vec::new();
            let mut watching = Vec::new();
            let mut dirty = Vec::new();
            let mut ready: Vec<(DrainKey, Box<Observation>)> = Vec::new();
            let mut retry_watch: Vec<(DrainKey, tokio::time::Instant)> = Vec::new();
            let mut cancellations = Vec::new();
            let mut attempts = FuturesUnordered::new();
            let mut local_repair_at = None;
            loop {
                let eligible = candidates
                    .iter()
                    .filter(|po| {
                        self.relay_receive_allowed(&po.public) && self.relay_retry_due(&po.public)
                    })
                    .map(|po| (self.drain_key(po), po.clone()))
                    .filter(|(key, _)| !watching.contains(key))
                    .collect::<Vec<_>>();
                while let Some(index) =
                    schedule.select(&eligible, &active, tokio::time::Instant::now())
                {
                    let (key, po) = eligible[index].clone();
                    let watch = ready
                        .iter()
                        .position(|(k, _)| k == &key)
                        .map(|i| ready.swap_remove(i).1);
                    let has_watch_slot = candidates
                        .iter()
                        .take(super::super::session_pool::MAX_WATCH_CONNECTIONS)
                        .any(|candidate| self.drain_key(candidate) == key);
                    let watch = watch.filter(|state| !state.recovering || has_watch_slot);
                    let try_watch = has_watch_slot
                        && !retry_watch
                            .iter()
                            .any(|(k, at)| k == &key && *at > tokio::time::Instant::now());
                    active.push(key.clone());
                    let (abort, registration) = futures_util::future::AbortHandle::new_pair();
                    cancellations.push(DrainCancellation {
                        key: key.clone(),
                        abort,
                        watch_source: None,
                    });
                    // Own the peer in the drain so the queue can box the abortable
                    // attempt directly, without another large async frame.
                    attempts.push(
                        futures_util::future::Abortable::new(
                            self.drain_with_watch(po, try_watch, watch),
                            registration,
                        )
                        .map(move |result| (key, result))
                        .boxed(),
                    );
                }
                let wake = if eligible.is_empty() {
                    self.parked_receive_deadline(
                        &candidates,
                        &active,
                        &watching,
                        tokio::time::Instant::now(),
                    )
                } else {
                    schedule.next_wake(&eligible, &active, tokio::time::Instant::now())
                };
                tokio::select! {
                    finished = attempts.next(), if !attempts.is_empty() => {
                        if let Some((key, result)) = finished {
                            let was_watching = watching.contains(&key);
                            active.retain(|k| k != &key);
                            watching.retain(|k| k != &key);
                            cancellations.retain(|attempt| attempt.key != key);
                            match result {
                                Ok(Completion::Drain { result, mut watch, retry_watch: delay, fallback_completed }) => {
                                    let follow_up = dirty.contains(&key);
                                    dirty.retain(|k| k != &key);
                                    if follow_up {
                                        self.observe_mailbox_work(work::RECEIVE_DRAIN_DIRTY, None);
                                        watch = None;
                                    }
                                    schedule.completed(key.clone(), result, follow_up, fallback_completed.unwrap_or_else(tokio::time::Instant::now));
                                    if let Some(delay) = delay {
                                        retry_watch.retain(|(k,_)| k != &key);
                                        retry_watch.push((key.clone(), tokio::time::Instant::now()+delay));
                                    }
                                    if let Some(watch) = watch {
                                        let (mut channel, mut state) = *watch;
                                        watching.push(key.clone());
                                        let (abort, registration) = futures_util::future::AbortHandle::new_pair();
                                        cancellations.push(DrainCancellation {
                                            key: key.clone(),
                                            abort,
                                            watch_source: Some(state.source),
                                        });
                                        let node = &self;
                                        let armed_at = tokio::time::Instant::now();
                                        attempts.push(async move {
                                            let wait = async {
                                                // Repeated changes cannot renew the full-repair deadline.
                                                let deadline = if state.changed.is_some() {
                                                    state.repair_at
                                                } else {
                                                    state.repair_at + Duration::from_secs(10)
                                                };
                                                let reply = tokio::time::timeout_at(deadline, super::super::session::mailbox_watch::wait(&mut channel, &state.tokens)).await;
                                                drop(channel);
                                                match reply {
                                                    Ok(Ok(next)) => {
                                                        let change = state.advance(next);
                                                        if let Some(cause) = change {
                                                            work_summary::watch_changed(cause);
                                                            node.record_work_trace(work::RECEIVE_WAIT_CHANGED, None);
                                                        } else {
                                                            node.record_work_trace(work::RECEIVE_WAIT_EQUAL, None);
                                                        }
                                                        if change == Some(WatchChange::Repeat) {
                                                            node.pace_watch_delta(&state, armed_at).await;
                                                        }
                                                        Completion::Watch(state)
                                                    },
                                                    Err(_) if state.changed.is_some() => Completion::Repair,
                                                    failure => {
                                                        node.observe_mailbox_work(work::RECEIVE_WAIT_ERROR, None);
                                                        let previous = match failure {
                                                            Ok(Err(error)) => state.after_disconnect(&error),
                                                            _ => None,
                                                        };
                                                        Completion::WatchLost(previous)
                                                    },
                                                }
                                            };
                                            let result = futures_util::future::Abortable::new(wait, registration).await;
                                            (key, result)
                                        }.boxed());
                                    }
                                }
                                Ok(Completion::Repair) => {
                                    schedule.due.retain(|(k,_)| k != &key);
                                }
                                Ok(Completion::Watch(watch)) => {
                                    schedule.due.retain(|(k,_)| k != &key);
                                    ready.push((key, watch));
                                }
                                Ok(Completion::WatchLost(previous)) => {
                                    let now = tokio::time::Instant::now();
                                    // No early wake or extra OBSERVE. Use the next scheduled full
                                    // receive, at most once per existing capability cooldown.
                                    if let Some(state) = previous
                                        && !retry_watch.iter().any(|(k, at)| k == &key && *at > now)
                                    {
                                        ready.push((key.clone(), state));
                                    }
                                    retry_watch.retain(|(k,_)| k != &key);
                                    retry_watch.push((key.clone(), now + Duration::from_secs(30)));
                                    schedule.completed(key, Some(false), false, now);
                                }
                                Err(_) => {
                                    if was_watching { self.observe_mailbox_work(work::RECEIVE_WATCH_ABORT, None); }
                                    if dirty.contains(&key) {
                                        dirty.retain(|k| k != &key);
                                        schedule.due.retain(|(k,_)| k != &key);
                                    }
                                }
                            }
                        }
                    }
                    _ = tokio::time::sleep_until(wake) => {}
                    changed = members.changed() => {
                        if changed.is_err() { return; }
                        break;
                    },
                    _ = self.post_office_receive_notify.notified() => {
                        self.observe_mailbox_work(work::RECEIVE_EXPLICIT_RESTART, None);
                        break;
                    },
                    changed = source.changed() => {
                        if changed.is_err() { return; }
                        self.observe_mailbox_work(work::RECEIVE_SOURCE_WAKE, None);
                        // A broad commit can unblock a pending parent, but a burst
                        // shares a fixed deadline and never renews it.
                        if !watching.is_empty() || !active.is_empty() || !ready.is_empty() {
                            local_repair_at.get_or_insert_with(|| tokio::time::Instant::now() + LOCAL_REPAIR_COALESCE);
                        }
                        if generation == self.privacy.generation.load(std::sync::atomic::Ordering::SeqCst) {
                            continue;
                        }
                    },
                    _ = tokio::time::sleep_until(local_repair_at.unwrap_or_else(tokio::time::Instant::now)), if local_repair_at.is_some() => {
                        local_repair_at = None;
                        self.apply_local_receive_repair(&cancellations, &mut dirty, &mut ready);
                    },
                    _ = network.changed() => {
                        self.observe_mailbox_work(work::RECEIVE_NETWORK_RESTART, None);
                        break;
                    },
                    _ = roster.changed() => {}
                }
                if generation
                    != self
                        .privacy
                        .generation
                        .load(std::sync::atomic::Ordering::SeqCst)
                {
                    self.observe_mailbox_work(work::RECEIVE_POLICY_RESTART, None);
                    break;
                }
                candidates = self.post_office_drain_candidates();
                let current = candidates
                    .iter()
                    .map(|po| self.drain_key(po))
                    .collect::<Vec<_>>();
                for attempt in &cancellations {
                    if !current.contains(&attempt.key) {
                        self.observe_mailbox_work(work::RECEIVE_TOPOLOGY_CANCEL, None);
                        attempt.abort.abort();
                    }
                }
                dirty.retain(|key| current.contains(key));
                ready.retain(|(key, _)| current.contains(key));
                retry_watch.retain(|(key, _)| current.contains(key));
                schedule.due.retain(|(key, _)| current.contains(key));
                if schedule
                    .primary
                    .as_ref()
                    .is_some_and(|key| !current.contains(key))
                {
                    schedule.primary = None;
                }
            }
            // All socket futures live in this owner. Dropping a partial encrypted
            // read also drops its channel; it can never re-enter session reuse.
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        discovery::Announce,
        identity::{account::Account, device::DeviceIdentity},
    };

    #[test]
    fn watch_deltas_preserve_scope_owners_and_never_extend_full_repair() {
        let now = tokio::time::Instant::now();
        let peers: Vec<_> = (0..3)
            .map(|i| DrainPeer {
                public: DeviceIdentity::generate().public(),
                history_only: i == 2,
            })
            .collect();
        let mut state = Observation {
            peers: peers.clone(),
            federated: true,
            owners: vec![1, 0, 2, 1, 0],
            tokens: (0..5)
                .map(|i| MailboxWatchToken {
                    store_uuid: [1; 16],
                    conversation: ConversationId::new([i; 32]),
                    epoch: 0,
                    first_seen: None,
                    revision: 1,
                })
                .collect(),
            source: 5,
            repair_at: now + WATCH_REPAIR,
            changed: None,
            recovering: false,
        };
        assert!(state.matches(&peers, true));
        assert!(!state.matches(&peers, false));
        assert!(!state.matches(&peers[..2], true));
        let mut replaced = peers.clone();
        replaced[2].history_only = false;
        assert!(!state.matches(&replaced, true));
        assert_eq!(state.changed_peers(5, now), None);
        let covered = MailboxCursor {
            store_uuid: [1; 16],
            conversation: state.tokens[3].conversation,
            epoch: 0,
            first_seen: None,
            revision: 2,
            after: 17,
            window: None,
        };
        assert_eq!(state.covered_revision(&covered), Some((3, 2)));
        for mismatch in 0..7 {
            let mut cursor = covered.clone();
            match mismatch {
                0 => cursor.store_uuid[0] += 1,
                1 => cursor.conversation = ConversationId::new([99; 32]),
                2 => cursor.epoch += 1,
                3 => cursor.first_seen = Some(4),
                4 => cursor.revision = 0,
                5 => cursor.revision = 1,
                _ => cursor.window = Some((18, 3)),
            }
            assert_eq!(state.covered_revision(&cursor), None);
        }
        let mut next = state.tokens.clone();
        next[0].revision += 1;
        next[3].first_seen = Some(7);
        assert_eq!(state.advance(next), Some(WatchChange::FirstSeen));
        let mask = state.changed_peers(5, now);
        assert_eq!(selected_turns(2..5, 3, mask).collect::<Vec<_>>(), vec![4]);
        assert_eq!(state.changed_peers(6, now), None);
        let mut next = state.tokens.clone();
        next[2].revision += 1;
        next[1].revision += 1;
        assert_eq!(state.advance(next), Some(WatchChange::Revision));
        assert_eq!(state.changed_peers(5, now), Some(5));
        assert_eq!(state.changed_peers(5, now + WATCH_REPAIR), None);
        let mut next = state.tokens.clone();
        next[2].first_seen = Some(3);
        next[1].revision += 1;
        assert_eq!(state.advance(next), Some(WatchChange::FirstSeen));
        assert_eq!(state.advance(state.tokens.clone()), None);
        assert_eq!(state.changed_peers(5, now), None);
        for change in 0..3 {
            let mut next = state.tokens.clone();
            next[0].revision += 1;
            match change {
                0 => next[4].store_uuid = [3; 16],
                1 => next[4].epoch += 1,
                _ => next[4].revision = 0,
            }
            let expected = [WatchChange::Store, WatchChange::Epoch, WatchChange::Rewind][change];
            assert_eq!(state.advance(next), Some(expected));
            assert_eq!(state.changed_peers(5, now), None);
        }
        assert_eq!(
            selected_turns(60..68, 64, Some(1 << 63)).collect::<Vec<_>>(),
            vec![63]
        );
        assert_eq!(selected_turns(250..257, 257, None).count(), 7);
    }

    #[test]
    fn disconnected_watch_requires_full_coverage_and_one_valid_reply_before_reuse() {
        use std::io::ErrorKind;
        let now = tokio::time::Instant::now();
        let fresh = || {
            Box::new(Observation {
                peers: vec![DrainPeer {
                    public: DeviceIdentity::generate().public(),
                    history_only: false,
                }],
                federated: false,
                owners: vec![0],
                tokens: vec![MailboxWatchToken {
                    store_uuid: [1; 16],
                    conversation: ConversationId::new([2; 32]),
                    epoch: 1,
                    first_seen: Some(1),
                    revision: 1,
                }],
                source: 5,
                repair_at: now + WATCH_REPAIR,
                changed: Some(1),
                recovering: false,
            })
        };
        let io = |kind: ErrorKind| {
            SessionError::Transport(crate::transport::TransportError::Io(kind.into()))
        };
        for error in [
            SessionError::ResourceUnavailable,
            SessionError::UnexpectedMessage,
            SessionError::Transport(crate::transport::TransportError::AdmissionDenied),
            io(ErrorKind::InvalidData),
            io(ErrorKind::TimedOut),
        ] {
            assert!(fresh().after_disconnect(&error).is_none());
        }
        let eof = io(ErrorKind::UnexpectedEof);
        let prior = fresh();
        let tokens = prior.tokens.clone();
        let state = prior.after_disconnect(&eof).unwrap();
        assert!(state.can_resume(5, now));
        assert!(!state.can_resume(6, now));
        assert!(!state.can_resume(5, now + WATCH_REPAIR));
        assert_eq!(state.tokens, tokens);
        assert_eq!(state.changed_peers(5, now), None);
        assert!(state.after_disconnect(&eof).is_none());

        let mut state = fresh()
            .after_disconnect(&io(ErrorKind::ConnectionReset))
            .unwrap();
        let mut arrived = state.tokens.clone();
        arrived[0].revision += 1;
        assert_eq!(state.advance(arrived), Some(WatchChange::Revision));
        assert_eq!(state.changed_peers(5, now), Some(1));
        assert!(state.after_disconnect(&eof).is_some());
    }

    #[test]
    fn fairness_yield_interrupts_watch_without_masking_prior_errors() {
        assert_eq!(DrainBatchOutcome::Complete.watch_interruption(), None);
        assert_eq!(
            DrainBatchOutcome::interrupted_by_limit(true).watch_interruption(),
            Some(work::RECEIVE_DRAIN_YIELDED)
        );
        for outcome in [
            DrainBatchOutcome::Failed,
            DrainBatchOutcome::interrupted_by_limit(false),
        ] {
            assert_eq!(
                outcome.watch_interruption(),
                Some(work::RECEIVE_DRAIN_FAILED)
            );
        }
    }

    #[test]
    fn watched_drain_freezes_start_and_never_wraps_a_partial_batch_twice() {
        let root = tempfile::tempdir().unwrap();
        let peer = Announce::new_with_account(
            &DeviceIdentity::generate(),
            &Account::generate(),
            "Peer",
            9,
        );
        let (node, _, _) = super::super::super::test_support::node_with_files(
            root.path(),
            DeviceIdentity::generate(),
            Account::generate(),
            &peer,
        );
        for n in [0, 1, 7, 8, 9, 15, 16, 17, 257] {
            node.relay_drain_cursor
                .lock()
                .unwrap()
                .insert("relay".into(), 7);
            let mut batches = node.drain_batches("relay", n);
            let mut turns = Vec::new();
            for batch in &mut batches {
                assert!((1..=8).contains(&batch.len()));
                turns.extend(batch.map(|i| i % n));
                // Simulate a concurrent foreground drain changing the next pass.
                node.relay_drain_cursor
                    .lock()
                    .unwrap()
                    .insert("relay".into(), 2);
            }
            assert_eq!(turns, (0..n).map(|i| (7 + i) % n).collect::<Vec<_>>());
        }
    }

    #[tokio::test(start_paused = true)]
    async fn repeated_watch_delta_keeps_the_pending_tokens_and_fixed_deadline() {
        use tokio::time::Instant;
        let root = tempfile::tempdir().unwrap();
        let relay = Announce::new_post_office(&DeviceIdentity::generate(), "Relay", 10);
        let (node, _, _) = super::super::super::test_support::node_with_files(
            root.path(),
            DeviceIdentity::generate(),
            Account::generate(),
            &relay,
        );
        let key = node.drain_key(&node.post_office_drain_candidates()[0]);
        let epoch = node.storage.database().source_epoch();
        let start = Instant::now();
        let mut state = Box::new(Observation {
            peers: vec![DrainPeer {
                public: DeviceIdentity::generate().public(),
                history_only: false,
            }],
            federated: false,
            owners: vec![0],
            tokens: vec![MailboxWatchToken {
                store_uuid: [1; 16],
                conversation: ConversationId::new([2; 32]),
                epoch: 1,
                first_seen: Some(1),
                revision: 1,
            }],
            source: epoch,
            repair_at: start + WATCH_REPAIR,
            changed: None,
            recovering: false,
        });
        let mut next = state.tokens.clone();
        next[0].revision = 2;
        assert_eq!(state.advance(next.clone()), Some(WatchChange::Revision));
        next[0].revision = 3;
        assert_eq!(state.advance(next.clone()), Some(WatchChange::Repeat));
        tokio::time::advance(Duration::from_millis(750)).await;
        node.pace_watch_delta(&state, start).await;
        assert!(
            (REPEAT_DELTA_INTERVAL..=REPEAT_DELTA_INTERVAL + Duration::from_millis(2))
                .contains(&start.elapsed())
        );
        let mut ready = vec![(key, state)];
        node.apply_local_receive_repair(&[], &mut Vec::new(), &mut ready);
        let state = &mut ready[0].1;
        assert_eq!(state.tokens, next);
        assert_eq!(state.changed_peers(epoch, Instant::now()), Some(1));
        assert_eq!(state.repair_at, start + WATCH_REPAIR);

        let now = Instant::now();
        node.pace_watch_delta(state, start).await;
        assert_eq!(Instant::now(), now, "a quiet wait consumed the interval");
        state.repair_at = now + Duration::from_millis(25);
        node.pace_watch_delta(state, now).await;
        assert!(now.elapsed() <= Duration::from_millis(27));
        assert_eq!(state.changed_peers(epoch, Instant::now()), None);

        state.repair_at = start + WATCH_REPAIR;
        node.set_attachment_global_auto(false).unwrap();
        node.set_attachment_global_auto(true).unwrap();
        let now = Instant::now();
        node.pace_watch_delta(state, now).await;
        assert_eq!(Instant::now(), now, "local changes bypass pacing");
        node.apply_local_receive_repair(&[], &mut Vec::new(), &mut ready);
        assert!(ready.is_empty(), "stale observation needs full coverage");
    }

    #[test]
    fn local_repair_preserves_only_watches_covering_the_committed_source() {
        let root = tempfile::tempdir().unwrap();
        let relay = Announce::new_post_office(&DeviceIdentity::generate(), "Relay", 10);
        let (node, _, _) = super::super::super::test_support::node_with_files(
            root.path(),
            DeviceIdentity::generate(),
            Account::generate(),
            &relay,
        );
        let key = node.drain_key(&node.post_office_drain_candidates()[0]);
        let repair = |watch_source| {
            let (abort, _) = futures_util::future::AbortHandle::new_pair();
            let attempts = [DrainCancellation {
                key: key.clone(),
                abort,
                watch_source,
            }];
            let mut dirty = Vec::new();
            for _ in 0..2 {
                node.apply_local_receive_repair(&attempts, &mut dirty, &mut Vec::new());
            }
            (dirty.len(), attempts[0].abort.is_aborted())
        };
        let database = node.storage.database();
        node.set_attachment_global_auto(false).unwrap();
        let old = database.source_epoch();
        node.set_attachment_global_auto(true).unwrap();
        let covered = database.source_epoch();
        assert_ne!(old, covered);
        // A relay wake completed a full pass inside the one-second window.
        assert_eq!(repair(Some(covered)), (0, false));
        assert_eq!(repair(Some(old)), (1, true));
        assert_eq!(repair(None), (1, false), "active drains keep one follow-up");
        database
            .read(|_| {
                assert_eq!(repair(Some(covered)), (1, true), "busy writer fence");
                Ok(())
            })
            .unwrap();
        node.set_attachment_global_auto(false).unwrap();
        assert_eq!(repair(Some(covered)), (1, true), "later commit");
    }

    #[test]
    fn failed_relay_retains_its_deadline_while_modern_watches_park() {
        let root = tempfile::tempdir().unwrap();
        let peer = Announce::new_with_account(
            &DeviceIdentity::generate(),
            &Account::generate(),
            "Peer",
            9,
        );
        let (node, _, _) = super::super::super::test_support::node_with_files(
            root.path(),
            DeviceIdentity::generate(),
            Account::generate(),
            &peer,
        );
        let relay = DeviceIdentity::generate();
        let proof = Announce::new_post_office(&relay, "Relay", 10);
        node.roster
            .lock()
            .unwrap()
            .update(&proof, "127.0.0.1".parse().unwrap(), &node.user_id());
        let candidates = node.post_office_drain_candidates();
        assert_eq!(candidates.len(), 1);
        // A fast exchange must not hide a more recent slow handshake from
        // watch negotiation, drain and rearm. Neither sample changes retry due.
        let po = &candidates[0];
        let fast = Duration::from_millis(25);
        node.sessions.control_succeeded(&po.public, po.addr, fast);
        assert_eq!(node.mailbox_exchange_budget(po), Duration::from_secs(5));
        node.sessions
            .authentication_succeeded(&po.public, po.addr, Duration::from_secs(8));
        assert_eq!(node.mailbox_exchange_budget(po), Duration::from_secs(30));
        node.sessions.control_succeeded(&po.public, po.addr, fast);
        assert_eq!(node.mailbox_exchange_budget(po), Duration::from_secs(5));
        assert!(node.relay_retry_due(&po.public));
        let now = tokio::time::Instant::now();
        let key = node.drain_key(&candidates[0]);
        assert_eq!(
            node.parked_receive_deadline(&candidates, &[], &[key], now),
            now + WATCH_REPAIR
        );
        node.record_relay_attempt(&relay.public(), false);
        assert!(!node.relay_retry_due(&relay.public()));
        let due = node.parked_receive_deadline(&candidates, &[], &[], now);
        assert!(
            due > now + Duration::from_secs(9) && due <= now + Duration::from_secs(11),
            "failed relay must wake at its ten-second retry, not five-minute quiet repair"
        );
    }
}
