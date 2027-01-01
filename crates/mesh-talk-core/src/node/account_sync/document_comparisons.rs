//! Checkpoint ownership between bounded document worker turns.
use super::*;

pub(super) struct ControlInputs<'a> {
    requests: &'a HashMap<wake::WakeIdentity, ControlDemand>,
    hints: &'a [wake::ControlWakeHint],
}
impl<'a> ControlInputs<'a> {
    pub(super) fn new(
        requests: &'a HashMap<wake::WakeIdentity, ControlDemand>,
        hints: &'a [wake::ControlWakeHint],
    ) -> Self {
        Self { requests, hints }
    }
    fn for_peer(
        &self,
        key: &DocumentPeer,
    ) -> (Option<&ControlDemand>, Option<&wake::ControlWakeHint>) {
        (
            self.requests.get(&key.identity()),
            self.hints.iter().find(|hint| hint.public == key.public()),
        )
    }
}

// Only the first short admission retry may hold back the exact interrupted
// peer. The replacement itself stays protected until an admitted attempt.
struct ControlReplacement {
    interrupted: wake::WakeIdentity,
    resume_after: Option<std::time::Instant>,
}

#[derive(Default)]
pub(super) struct DocumentComparisons {
    queued: HashMap<DocumentPeer, DocumentCheckpoint>,
    refreshes: HashSet<DocumentPeer>,
    resumes: HashSet<DocumentPeer>,
    replacements: HashMap<wake::WakeIdentity, ControlReplacement>,
    pairs: HashMap<DocumentPeer, ControlComparisonPair>,
}

pub(super) struct PageOutcome {
    pub(super) projection: DocumentStatus,
    pub(super) continuation: bool,
    #[cfg(test)]
    pub(super) retired_pair: bool,
}

impl DocumentComparisons {
    pub(super) fn resume_pending(&self, key: &DocumentPeer) -> bool {
        self.resumes.contains(key)
    }

    pub(super) fn replace_for_wake(
        &mut self,
        sender: wake::WakeIdentity,
        interrupted: &DocumentPeer,
    ) {
        self.replacements
            .entry(sender)
            .or_insert(ControlReplacement {
                interrupted: interrupted.identity(),
                resume_after: None,
            });
    }

    pub(super) fn replacement_pending(&self, key: &DocumentPeer) -> bool {
        key.lane == DocumentLane::Control && self.replacements.contains_key(&key.identity())
    }

    pub(super) fn control_priority(
        &self,
        key: &DocumentPeer,
        selected: bool,
        hint: Option<usize>,
    ) -> (u8, usize) {
        let credit = self.credit(key);
        control_queue_priority(
            selected,
            self.replacement_pending(key) || credit == Some(ControlPairCredit::Prefix),
            self.resume_pending(key) || credit == Some(ControlPairCredit::Resume),
            hint,
        )
    }

    pub(super) fn paired(&self, key: &DocumentPeer) -> bool {
        self.pairs.contains_key(key)
    }

    pub(super) fn credit(&self, key: &DocumentPeer) -> Option<ControlPairCredit> {
        self.pairs
            .get(key)
            .and_then(|pair| pair.current_turn_owed().then_some(pair.credit))
    }
    #[cfg(test)]
    pub(super) fn resuming_background(&self, key: &DocumentPeer) -> bool {
        self.pairs.get(key).is_some_and(|pair| !pair.foreground)
    }

    pub(super) fn observe_protocol(
        &mut self,
        observed: impl Fn(&DocumentPeer) -> Option<std::time::Instant>,
    ) {
        for (key, state) in &mut self.queued {
            state.observe_group_protocol(observed(key));
        }
        for (key, pair) in &mut self.pairs {
            pair.parked.observe_group_protocol(observed(key));
        }
    }

    pub(super) fn dispatch_deadline(
        &self,
        key: &DocumentPeer,
        selected: &HashSet<wake::WakeIdentity>,
    ) -> Option<std::time::Instant> {
        let own = self.deadline(key);
        if self.replacements.is_empty()
            || !self.resume_pending(key)
            || selected.contains(&key.identity())
        {
            return own;
        }
        let gate = self
            .replacements
            .values()
            .filter(|turn| turn.interrupted == key.identity())
            .filter_map(|turn| turn.resume_after)
            .max();
        own.max(gate)
    }

    fn deadline(&self, key: &DocumentPeer) -> Option<std::time::Instant> {
        let current = self.queued.get(key);
        self.pairs.get(key).map_or_else(
            || current.and_then(|s| s.retry_at),
            |pair| pair.deadline(current),
        )
    }
    #[cfg(test)]
    pub(super) fn cursor_retry(&self, key: &DocumentPeer) -> Option<std::time::Instant> {
        self.queued.get(key).and_then(|s| s.retry_at)
    }

    pub(super) fn enqueue_refresh(
        &mut self,
        key: DocumentPeer,
        active: &HashSet<DocumentPeer>,
        queue: &mut std::collections::VecDeque<(DocumentPeer, PeerRecord)>,
        directed: bool,
        route: impl FnOnce() -> Option<PeerRecord>,
    ) {
        if active.contains(&key) {
            self.refreshes.insert(key);
        } else if queue.iter().any(|(queued, _)| queued == &key) {
            // A queued continuation can already have compared the published
            // domain. Keep one follow-up without replacing its page or deadline.
            if directed {
                self.refresh_checkpoint(&key);
            }
        } else if let Some(peer) = route()
            && peer.public == key.public()
        {
            self.refresh_checkpoint(&key);
            queue.push_back((key, peer));
        }
    }

    fn refresh_checkpoint(&mut self, key: &DocumentPeer) {
        if !self.paired(key)
            && self
                .queued
                .get_mut(key)
                .is_some_and(|state| !state.begin_refresh())
        {
            self.refreshes.insert(key.clone());
        }
    }
    #[cfg(test)]
    pub(super) fn paid_resume(&self, key: &DocumentPeer, protected: bool) -> bool {
        paid_control_resume_for_test(self.pairs.get(key), protected)
    }

    pub(super) fn refresh_timeouts(
        &mut self,
        active: &HashSet<DocumentPeer>,
        inputs: &ControlInputs<'_>,
        mut refreshed: impl FnMut(&DocumentPeer),
    ) {
        for (key, state) in &mut self.queued {
            if key.lane != DocumentLane::Control
                || active.contains(key)
                || self.pairs.contains_key(key)
            {
                continue;
            }
            let (requests, hint) = inputs.for_peer(key);
            if state.refresh_timed_out_control_for_requests(&key.public(), requests, hint) {
                refreshed(key);
            }
        }
    }

    pub(super) fn observe_demand(
        &mut self,
        inputs: &ControlInputs<'_>,
        _notify: impl Fn(&DocumentPeer),
    ) {
        for (key, pair) in &mut self.pairs {
            let (requests, hint) = inputs.for_peer(key);
            #[cfg(test)]
            let previous = (pair.followup, pair.wake.clone());
            pair.observe(requests.cloned().unwrap_or_default(), hint);
            #[cfg(test)]
            if pair.followup && (!previous.0 || previous.1 != pair.wake) {
                _notify(key);
            }
        }
    }

    fn park(
        &mut self,
        key: &DocumentPeer,
        current: &mut DocumentCheckpoint,
        requests: ControlDemand,
        hint: Option<&wake::ControlWakeHint>,
    ) {
        let foreground = current.fresh_control_comparison();
        let background = std::mem::replace(current, foreground);
        self.pairs.insert(
            key.clone(),
            ControlComparisonPair::new(background, requests, hint.cloned()),
        );
    }

    pub(super) fn dispatch(
        &mut self,
        key: &DocumentPeer,
        inputs: &ControlInputs<'_>,
    ) -> DocumentCheckpoint {
        let mut state = self
            .queued
            .remove(key)
            .unwrap_or_else(|| key.lane.cursor().into());
        if key.lane == DocumentLane::Control {
            let (requests, hint) = inputs.for_peer(key);
            let empty = ControlDemand::new();
            let requests = requests.unwrap_or(&empty);
            if !self.pairs.contains_key(key) && state.predates_control_demand(requests, hint) {
                if state.control_comparison_complete() {
                    let refreshed = state.begin_refresh();
                    debug_assert!(refreshed);
                } else {
                    self.park(key, &mut state, requests.clone(), hint);
                }
            }
            state.start_control_comparison(requests, hint);
        }
        state
    }

    pub(super) fn restore(
        &mut self,
        key: &DocumentPeer,
        mut state: DocumentCheckpoint,
        demand: Option<&ControlInputs<'_>>,
        policy: impl FnOnce() -> DeviceSyncPolicy,
    ) -> Option<DocumentStatus> {
        if let Some(inputs) = demand {
            let (requests, hint) = inputs.for_peer(key);
            self.park(key, &mut state, requests.cloned().unwrap_or_default(), hint);
        }
        self.resumes.insert(key.clone());
        let projection = self
            .pairs
            .get(key)
            .map(|pair| pair.status(&state, policy()));
        self.queued.insert(key.clone(), state);
        projection
    }
    pub(super) fn finish(
        &mut self,
        key: &DocumentPeer,
        mut state: DocumentCheckpoint,
        demand: Option<&ControlInputs<'_>>,
        policy: DeviceSyncPolicy,
    ) -> PageOutcome {
        if key.lane == DocumentLane::Control {
            if !state.admission_deferred() {
                self.replacements.remove(&key.identity());
            } else if let Some(turn) = self.replacements.get_mut(&key.identity())
                && turn.resume_after.is_none()
            {
                // Share the cursor's deadline without delaying any other peer
                // or extending the hold into sustained admission backoff.
                turn.resume_after = state.first_control_admission_retry();
            }
        }
        // A local slot rejection exchanged no bytes. Keep the interrupted
        // turn protected at its existing retry deadline. Paired comparisons
        // already own their own prefix and resume credits.
        if !state.admission_deferred() || self.paired(key) || demand.is_some() {
            self.resumes.remove(key);
        }
        let retired_pair = if let Some(inputs) = demand {
            let (requests, hint) = inputs.for_peer(key);
            self.park(key, &mut state, requests.cloned().unwrap_or_default(), hint);
            false
        } else {
            self.pairs
                .get_mut(key)
                .is_some_and(|pair| pair.finish_page(&mut state))
        };
        if retired_pair {
            self.pairs.remove(key);
        }
        let pair = self.pairs.get(key);
        let refresh = self.refreshes.contains(key);
        if pair.is_none() && refresh && state.begin_refresh() {
            self.refreshes.remove(key);
        }
        let continuation = pair.is_some()
            || (refresh && !state.admission_deferred())
            || state.pending
            || state.admission_deferred();
        let projection =
            pair.map_or_else(|| state.status(policy), |pair| pair.status(&state, policy));
        self.queued.insert(key.clone(), state);
        PageOutcome {
            projection,
            continuation,
            #[cfg(test)]
            retired_pair,
        }
    }
    pub(super) fn remove(&mut self, key: &DocumentPeer) {
        if key.lane == DocumentLane::Control {
            self.replacements.retain(|sender, turn| {
                *sender != key.identity() && turn.interrupted != key.identity()
            });
        }
        self.pairs.remove(key);
        self.queued.remove(key);
        self.resumes.remove(key);
        self.refreshes.remove(key);
    }
    pub(super) fn retain(&mut self, identities: &HashSet<wake::WakeIdentity>) {
        self.replacements.retain(|sender, turn| {
            identities.contains(sender) && identities.contains(&turn.interrupted)
        });
        self.resumes
            .retain(|key| identities.contains(&key.identity()));
        self.refreshes
            .retain(|key| identities.contains(&key.identity()));
        self.queued
            .retain(|key, _| identities.contains(&key.identity()));
        self.pairs
            .retain(|key, _| identities.contains(&key.identity()));
    }
}

/// Cross-peer scheduling credits belong only to the initial replacement and
/// exact interrupted resume. A later same-peer refresh retains its checkpoints,
/// but does not renew either credit ahead of another authenticated sender.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum ControlPairCredit {
    Prefix,
    Resume,
    Repaid,
}

#[cfg(test)]
fn paid_control_resume_for_test(pair: Option<&ControlComparisonPair>, protected: bool) -> bool {
    protected && pair.is_some_and(ControlComparisonPair::resume_turn_owed)
}

struct ControlComparisonPair {
    credit: ControlPairCredit,
    parked: DocumentCheckpoint,
    foreground: bool,
    followup: bool,
    local_requests: ControlDemand,
    wake: Option<wake::ControlWakeHint>,
}
impl ControlComparisonPair {
    fn new(
        background: DocumentCheckpoint,
        local_requests: ControlDemand,
        wake: Option<wake::ControlWakeHint>,
    ) -> Self {
        Self {
            credit: ControlPairCredit::Prefix,
            parked: background,
            foreground: true,
            followup: false,
            local_requests,
            wake,
        }
    }
    fn prefix_turn_owed(&self) -> bool {
        self.credit == ControlPairCredit::Prefix && self.foreground
    }
    fn resume_turn_owed(&self) -> bool {
        self.credit == ControlPairCredit::Resume && !self.foreground
    }
    fn current_turn_owed(&self) -> bool {
        self.prefix_turn_owed() || self.resume_turn_owed()
    }
    fn observe(&mut self, local_requests: ControlDemand, wake: Option<&wake::ControlWakeHint>) {
        if !local_requests.is_subset(&self.local_requests) {
            self.followup = true;
        }
        self.local_requests = local_requests;
        if let Some(wake) = wake
            && self.wake.as_ref() != Some(wake)
        {
            self.wake = Some(wake.clone());
            self.followup = true;
        }
    }
    fn deadline(&self, current: Option<&DocumentCheckpoint>) -> Option<std::time::Instant> {
        self.parked
            .control_retry_deadline()
            .into_iter()
            .chain(current.and_then(|state| state.control_retry_deadline()))
            .max()
    }
    fn finish_page(&mut self, current: &mut DocumentCheckpoint) -> bool {
        // A rejected admission or failed read did not pay for a page turn.
        // Keep this owner and its checkpoint until a validated Complete.
        if !current.control_page_completed() {
            return false;
        }
        if self.prefix_turn_owed() {
            self.credit = if self.parked.control_comparison_complete() {
                ControlPairCredit::Repaid
            } else {
                ControlPairCredit::Resume
            };
        } else if self.resume_turn_owed() {
            self.credit = ControlPairCredit::Repaid;
        }
        let foreground = if self.foreground {
            &mut *current
        } else {
            &mut self.parked
        };
        if self.followup && foreground.control_comparison_complete() {
            let refreshed = foreground.begin_refresh();
            debug_assert!(refreshed);
            self.followup = false;
        }
        let current_complete = current.control_comparison_complete();
        let parked_complete = self.parked.control_comparison_complete();
        if self.followup
            && ((self.foreground && !current_complete && parked_complete)
                || (!self.foreground && current_complete && !parked_complete))
        {
            // A new publication need not wait for a stale foreground suffix
            // when the other comparison has already completed. Reuse only that
            // completed slot; preserve the unfinished checkpoint as background.
            if self.foreground {
                std::mem::swap(current, &mut self.parked);
            }
            let refreshed = current.begin_refresh();
            debug_assert!(refreshed);
            self.foreground = true;
            self.followup = false;
            // The fresh prefix runs next. Its validated page then repays the
            // exact parked continuation through ordinary page alternation.
            return false;
        }
        if current.control_comparison_complete() && self.parked.control_comparison_complete() {
            // Retain the foreground's independently verified comparison, never
            // combine after keys, digest sets or support booleans.
            let settled = current.up_to_date && self.parked.up_to_date;
            if !self.foreground {
                std::mem::swap(current, &mut self.parked);
            }
            current.up_to_date = settled;
            return true;
        }
        if !self.parked.control_comparison_complete() {
            std::mem::swap(current, &mut self.parked);
            self.foreground = !self.foreground;
        }
        false
    }
    fn status(&self, current: &DocumentCheckpoint, policy: DeviceSyncPolicy) -> DocumentStatus {
        let current = current.status(policy);
        let parked = self.parked.status(policy);
        if current.0 == SyncPhase::Error {
            return (current.0, current.1, current.2 || parked.2);
        }
        if parked.0 == SyncPhase::Error {
            return (parked.0, parked.1, current.2 || parked.2);
        }
        if current.0 == SyncPhase::Disabled {
            return current;
        }
        if parked.0 == SyncPhase::Disabled {
            return parked;
        }
        (SyncPhase::CatchingUp, None, current.2 || parked.2)
    }
}

#[cfg(test)]
#[path = "document_comparison_tests.rs"]
mod tests;
