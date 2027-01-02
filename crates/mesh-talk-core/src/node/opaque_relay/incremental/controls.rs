//! Runtime work hints for confirmed controls or qualified no-control outcomes. These skip
//! repeated preparation, never grant permission or certify new custody.
use super::*;
use sha2::{Digest, Sha256};
use std::time::{Duration, Instant};

// The previous 256 inline scopes allowed 128 KiB of keys alone.
// Share equal scope evidence, keeping both metadata and offer counts bounded.
const MAX_QUIET_CONSENTS: usize = 512;
const MAX_SHARED_SCOPE_BYTES: usize = 128 * 1024;
const MAX_SCOPE_BYTES: usize = 512;
const QUIET_CONSENT_TTL: Duration = Duration::from_secs(300);
const MAX_ENCRYPTED_REPAIR: Duration = Duration::from_secs(30 * 60);
// Retain a due interval for comparison on the next rotation, never as a hit.
const MAX_REPAIR_HISTORY: Duration = Duration::from_secs(60 * 60);
const WATCH_RECHECK_INTERVAL: Duration = Duration::from_secs(30);
type Offer = (ConversationId, EventId);

/// Only identifiers survive a network wait. Consent decisions have no event
/// ID until the corresponding offer reaches the front of the send queue.
#[derive(Default)]
pub(super) struct ControlQueue {
    identities: VecDeque<SelectedOpaqueControl>,
    offers: Vec<Offer>,
    // A negative HAVE nominates only the exact IDs to reopen on a later
    // turn. These replace dequeued offers within the same eight slots.
    repairs: VecDeque<(Offer, EventId)>,
    identity_due: bool,
    // A reset invalidates hints for the entire discovery page, including
    // later turns where the delta frame is no longer available.
    allow_recheck: bool,
}

impl ControlQueue {
    pub(super) fn is_empty(&self) -> bool {
        self.identities.is_empty() && self.offers.is_empty() && self.repairs.is_empty()
    }

    // A slow series of identity HAVE requests can exhaust the entire drain
    // budget. Start with a consent turn and alternate while both have work.
    fn next_identity(&mut self) -> Option<SelectedOpaqueControl> {
        if self.offers.is_empty() || self.identity_due {
            self.identity_due = false;
            self.identities.pop_front()
        } else {
            self.identity_due = !self.identities.is_empty();
            None
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct ControlScope {
    key: Vec<u8>,
    source: [u8; 32],
    work_stamp: crate::storage::database::WorkStamp,
    remote: RemoteBinding,
    floor: (i64, i64),
}
impl ControlScope {
    fn accepts_remote_floor(floor: (i64, i64), current: &Self) -> bool {
        // The upper uses a domain-wide ordinal. Only this mailbox's
        // revision describes its content. Keep confirmation and admission exact.
        floor.0 >= 0 && floor.0 <= current.floor.0 && floor.1 >= 0 && floor.1 == current.floor.1
    }

    pub(super) fn permits_reuse(&self, current: &Self) -> bool {
        self.key == current.key
            && self.source == current.source
            && self.work_stamp.unchanged_since(&current.work_stamp)
            && self.remote == current.remote
            && Self::accepts_remote_floor(self.floor, current)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum QuietConsentKind {
    // The exact wrapper is a candidate for HAVE only. The floor belongs to
    // this offer, even when several confirmations share the original scope.
    Confirmed {
        id: EventId,
        outer: EventId,
        floor: (i64, i64),
    },
    NoControlDue,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct ConsentRecheck {
    id: EventId,
    outer: EventId,
    checked: Instant,
    floor: (i64, i64),
}

enum ConsentTurn {
    Prepare(usize),
    Recheck(ConsentRecheck),
}

enum ControlBody {
    Prepared(Event),
    EncryptedDecision(Event),
    Repair(Event),
    Recheck(ConsentRecheck),
}

#[derive(Clone, Copy)]
struct ConfirmedControl {
    offer: Offer,
    id: EventId,
    outer: EventId,
    proof: ControlProof,
}

#[derive(Clone, Copy)]
enum ControlProof {
    Ordinary,
    EncryptedHave,
    Recheck(ConsentRecheck),
}

// Only a successful HAVE recheck opens this interval. The last observed
// append detects regressions and is never a confirmed custody floor.
struct WatchRecheck {
    confirmed_at: Instant,
    observed: (i64, i64),
}

struct QuietConsent {
    watch: Option<WatchRecheck>,
    // Set only by a positive HAVE after full encrypted decision selection.
    encrypted_repair: Option<Duration>,
    kind: QuietConsentKind,
    scope: Arc<ControlScope>,
    offer: Offer,
    checked: Instant,
    #[cfg(test)]
    extra_age: Duration,
}

impl QuietConsent {
    fn repair_after(&self) -> Duration {
        self.encrypted_repair.unwrap_or(QUIET_CONSENT_TTL)
    }

    fn lookup_reason(&self, scope: &ControlScope, now: Instant) -> usize {
        // An isolated local profile append can leave a settled offer quiet.
        // Keep full comparisons for rechecks, new evidence and publication.
        if !self
            .scope
            .work_stamp
            .settled_offers_unchanged_since(&scope.work_stamp)
        {
            reason::CONSENT_MAIN_CHANGED
        } else if self.scope.source != scope.source {
            reason::CONSENT_POLICY_CHANGED
        } else if self.scope.remote != scope.remote {
            reason::CONSENT_REMOTE_CHANGED
        } else if !self.accepts_lookup_floor(scope) {
            reason::CONSENT_FLOOR_CHANGED
        } else if self.elapsed_at(now) >= self.repair_after() {
            reason::CONSENT_EXPIRED
        } else {
            reason::CONSENT_HIT
        }
    }

    // Only delay repeat probes on a watch delta, never receipt processing.
    // Taking the interval first disarms it before any fresh work can fail.
    fn coalesce_watch_recheck(
        &mut self,
        scope: &ControlScope,
        now: Instant,
        class: usize,
        watch_delta: bool,
    ) -> bool {
        let Some(mut watch) = self.watch.take() else {
            return false;
        };
        if now.saturating_duration_since(watch.confirmed_at) >= WATCH_RECHECK_INTERVAL
            || !(ControlScope::accepts_remote_floor(watch.observed, scope)
                || self.advanced(watch.observed, scope))
        {
            return false;
        }
        let coalesce = watch_delta
            && class == reason::CONSENT_FLOOR_CHANGED
            && self.recheck(scope, self.offer, now).is_some();
        if coalesce || class == reason::CONSENT_HIT {
            watch.observed = scope.floor;
            self.watch = Some(watch);
        }
        coalesce
    }

    // The caller checked the exact local producer, offer and remote binding.
    // A remote append cannot create a local decision or a first publication.
    // It can change the evidence needed for a previously sent control.
    fn accepts_lookup_floor(&self, current: &ControlScope) -> bool {
        match self.kind {
            QuietConsentKind::Confirmed { floor, .. } => {
                ControlScope::accepts_remote_floor(floor, current)
            }
            QuietConsentKind::NoControlDue => {
                ControlScope::accepts_remote_floor(self.scope.floor, current)
                    || self.advanced(self.scope.floor, current)
            }
        }
    }

    fn advanced(&self, (upper, revision): (i64, i64), current: &ControlScope) -> bool {
        self.scope.remote.first_seen.is_some()
            && upper >= 0
            && revision >= 0
            && upper < current.floor.0
            && revision < current.floor.1
    }

    fn recheck(&self, scope: &ControlScope, offer: Offer, now: Instant) -> Option<ConsentRecheck> {
        let QuietConsentKind::Confirmed { id, outer, floor } = self.kind else {
            return None;
        };
        (self.offer == offer
            && self.scope.key == scope.key
            && self.scope.remote == scope.remote
            && self.scope.source == scope.source
            && self.scope.work_stamp.unchanged_since(&scope.work_stamp)
            && self.advanced(floor, scope)
            && self.elapsed_at(now) < QUIET_CONSENT_TTL)
            .then_some(ConsentRecheck {
                id,
                outer,
                checked: self.checked,
                floor,
            })
    }

    fn elapsed_at(&self, now: Instant) -> Duration {
        let elapsed = now.saturating_duration_since(self.checked);
        #[cfg(test)]
        let elapsed = elapsed.saturating_add(self.extra_age);
        elapsed
    }
}

#[derive(Default)]
pub(super) struct QuietConsentCache {
    entries: VecDeque<QuietConsent>,
    scope_bytes: usize,
    victim: usize,
    pending_victim: usize,
    // Detached once per admission batch, before observing outside the lock.
    pruned: u64,
    evicted: u64,
}

impl QuietConsentCache {
    // An ordered sweep one offer larger than the available slots must not
    // evict exactly the next offer on every admission. The pending subset
    // can have any size, so scale the reversed rank instead of masking it.
    fn eviction_rank(cursor: &mut usize, slots: usize) -> usize {
        const { assert!(MAX_QUIET_CONSENTS.is_power_of_two()) };
        debug_assert!((1..=MAX_QUIET_CONSENTS).contains(&slots));
        let rank = cursor.reverse_bits() >> (usize::BITS - MAX_QUIET_CONSENTS.ilog2());
        *cursor = cursor.wrapping_add(1);
        rank * slots / MAX_QUIET_CONSENTS
    }

    pub(super) fn len(&self) -> usize {
        self.entries.len()
    }
    #[cfg(test)]
    fn observed_reason(&self, scope: &ControlScope, offer: &Offer, now: Instant) -> usize {
        let Some(hint) = self
            .entries
            .iter()
            .find(|hint| hint.offer == *offer && hint.scope.key == scope.key)
        else {
            return reason::CONSENT_ABSENT;
        };
        hint.lookup_reason(scope, now)
    }

    #[cfg(test)]
    fn contains(&self, scope: &ControlScope, offer: &Offer, now: Instant) -> bool {
        self.observed_reason(scope, offer, now) == reason::CONSENT_HIT
    }

    // Shared scopes never escape this cache. The last offer releases the
    // charge for its exact key, binding and local observation.
    fn scope_cost(scope: &ControlScope) -> usize {
        std::mem::size_of::<ControlScope>()
            + 2 * std::mem::size_of::<usize>()
            + scope.key.capacity()
    }

    fn remove(&mut self, index: usize) {
        let entry = self.entries.remove(index).expect("selected consent hint");
        if let Some(scope) = Arc::into_inner(entry.scope) {
            self.scope_bytes -= Self::scope_cost(&scope);
        }
    }

    #[cfg(test)]
    fn remember(&mut self, scope: &ControlScope, offer: Offer, now: Instant) -> bool {
        self.remember_outcome(
            scope,
            offer,
            now,
            QuietConsentKind::Confirmed {
                id: offer.1,
                outer: offer.1,
                floor: scope.floor,
            },
        )
    }

    // A late reply can refresh only the exact live entry. Never reinstate
    // an evicted offer, advance its siblings or move the local repair clock.
    fn record_recheck(
        &mut self,
        scope: &ControlScope,
        offer: Offer,
        proof: ConsentRecheck,
        now: Instant,
    ) -> bool {
        let Some(hint) = self
            .entries
            .iter_mut()
            .find(|hint| hint.recheck(scope, offer, now) == Some(proof))
        else {
            return false;
        };
        hint.kind = QuietConsentKind::Confirmed {
            id: proof.id,
            outer: proof.outer,
            floor: scope.floor,
        };
        hint.encrypted_repair = None;
        hint.watch = Some(WatchRecheck {
            confirmed_at: now,
            observed: scope.floor,
        });
        true
    }

    fn remember_outcome(
        &mut self,
        scope: &ControlScope,
        offer: Offer,
        now: Instant,
        kind: QuietConsentKind,
    ) -> bool {
        self.admit(scope, offer, now, kind, None)
    }

    // Only a full local selection and a fresh, positive durable HAVE can
    // grow the interval. Reads, uploads and remote-only rechecks cannot.
    fn remember_confirmation(
        &mut self,
        scope: &ControlScope,
        offer: Offer,
        now: Instant,
        id: EventId,
        outer: EventId,
        encrypted_have: bool,
    ) -> bool {
        let repair = (encrypted_have && scope.remote.first_seen.is_some()).then(|| {
            let previous = self
                .entries
                .iter()
                .find(|prior| prior.offer == offer && prior.scope.key == scope.key);
            previous
                .and_then(|prior| {
                    let interval = prior.encrypted_repair?;
                    let elapsed = prior.elapsed_at(now);
                    let QuietConsentKind::Confirmed {
                        id: inner,
                        outer: wrapper,
                        ..
                    } = prior.kind
                    else {
                        return None;
                    };
                    (inner == id
                        && wrapper == outer
                        && (interval..MAX_REPAIR_HISTORY).contains(&elapsed)
                        && prior.scope.permits_reuse(scope))
                    .then_some((interval * 2).min(MAX_ENCRYPTED_REPAIR))
                })
                .unwrap_or(QUIET_CONSENT_TTL)
        });
        self.admit(
            scope,
            offer,
            now,
            QuietConsentKind::Confirmed {
                id,
                outer,
                floor: scope.floor,
            },
            repair,
        )
    }

    fn admit(
        &mut self,
        scope: &ControlScope,
        offer: Offer,
        now: Instant,
        kind: QuietConsentKind,
        encrypted_repair: Option<Duration>,
    ) -> bool {
        if scope.key.len() > MAX_SCOPE_BYTES {
            return false;
        }
        // Entries are ordered by admission time. A long quiet interval must
        // not hide later short-lived entries. Reclaim due history first under
        // pressure so it never takes a slot from live work.
        let mut i = 0;
        while let Some(entry) = self.entries.get(i) {
            let age = entry.elapsed_at(now);
            if age < QUIET_CONSENT_TTL {
                break;
            }
            if age >= entry.repair_after()
                && (entry.encrypted_repair.is_none()
                    || age >= MAX_REPAIR_HISTORY
                    || self.entries.len() == MAX_QUIET_CONSENTS
                    || self.scope_bytes + Self::scope_cost(scope) > MAX_SHARED_SCOPE_BYTES
                    || (entry.offer == offer && entry.scope.key == scope.key))
            {
                self.remove(i);
                self.pruned = self.pruned.saturating_add(1);
            } else {
                i += 1;
            }
        }
        // Reserve the exact scope before removing its last offer. A newer
        // upper can qualify a lookup, but must never replace the original
        // floor or lifetime of any other confirmation.
        let (scope, cost) = match self
            .entries
            .iter()
            .rev()
            .find(|hint| hint.scope.as_ref() == scope)
        {
            Some(entry) => (Arc::clone(&entry.scope), 0),
            None => {
                let owned = Arc::new(scope.clone());
                let cost = Self::scope_cost(&owned);
                (owned, cost)
            }
        };
        let needed = (self.scope_bytes + cost).saturating_sub(MAX_SHARED_SCOPE_BYTES);
        let fits = |hint: &QuietConsent| {
            needed == 0
                || (Arc::strong_count(&hint.scope) == 1 && Self::scope_cost(&hint.scope) >= needed)
        };
        // Plan at most one removal. Refusal leaves all live hints intact.
        if let Some(index) = self
            .entries
            .iter()
            .position(|hint| hint.offer == offer && hint.scope.key == scope.key)
        {
            let old = &self.entries[index];
            if !fits(old)
                || (kind == QuietConsentKind::NoControlDue
                    && matches!(old.kind, QuietConsentKind::Confirmed { .. }))
            {
                return false;
            }
            self.remove(index);
        } else if self.entries.len() == MAX_QUIET_CONSENTS || needed != 0 {
            let mut pending = self.entries.iter().enumerate().filter_map(|(index, hint)| {
                (hint.kind == QuietConsentKind::NoControlDue && fits(hint)).then_some(index)
            });
            let slots = pending.clone().count();
            if slots != 0 {
                let rank = Self::eviction_rank(&mut self.pending_victim, slots);
                let index = pending.nth(rank).expect("eligible pending entry");
                self.remove(index);
            } else if matches!(kind, QuietConsentKind::Confirmed { .. }) && needed == 0 {
                let rank = Self::eviction_rank(&mut self.victim, MAX_QUIET_CONSENTS);
                self.remove(rank);
            } else {
                return false;
            }
            self.evicted = self.evicted.saturating_add(1);
        }
        self.scope_bytes += cost;
        self.entries.push_back(QuietConsent {
            watch: None,
            encrypted_repair,
            kind,
            scope,
            offer,
            checked: now,
            #[cfg(test)]
            extra_age: Duration::ZERO,
        });
        true
    }
}

impl Node {
    #[cfg(test)]
    pub(in crate::node::opaque_relay) fn expire_pending_consent_for_test(&self, offer: Offer) {
        let mut cache = self.opaque_upload_cache.lock().expect("upload cache");
        let hint = cache
            .quiet_consents
            .entries
            .iter_mut()
            .find(|hint| hint.offer == offer && hint.kind == QuietConsentKind::NoControlDue)
            .expect("pending offer must be warm");
        hint.extra_age = QUIET_CONSENT_TTL;
    }

    #[cfg(test)]
    pub(in crate::node::opaque_relay) fn age_quiet_consent_hints_for_test(
        &self,
        elapsed: Duration,
    ) -> usize {
        let mut cache = self.opaque_upload_cache.lock().expect("upload cache");
        for hint in &mut cache.quiet_consents.entries {
            hint.extra_age = hint.extra_age.saturating_add(elapsed);
        }
        cache.quiet_consents.len()
    }

    pub(super) fn consent_control_scope(
        &self,
        p: &OpaqueMailboxProgress,
    ) -> Result<Option<ControlScope>, LogError> {
        #[cfg(test)]
        CONTROL_SCOPE_READS.with(|reads| reads.set(reads.get() + 1));
        let Some((work_stamp, source)) = self.consent_control_source(&p.recipient)? else {
            return Ok(None);
        };
        let (Some(remote), Some(floor)) = (state(p).remote.clone(), state(p).remote_floor) else {
            return Ok(None);
        };
        Ok(Some(ControlScope {
            key: state(p).key.clone(),
            source,
            work_stamp,
            remote,
            floor,
        }))
    }

    fn consent_control_source(
        &self,
        recipient: &PublicIdentity,
    ) -> Result<Option<(crate::storage::database::WorkStamp, [u8; 32])>, LogError> {
        let Some(database) = self.storage.participant_database() else {
            return Ok(None);
        };
        let Some(proof) = self
            .historical_author(&recipient.ed25519_pub)
            .filter(|proof| proof.public() == *recipient)
        else {
            return Ok(None);
        };
        // Runtime-only owner evidence excludes guarded disposable selection work.
        // Default writes and unknown observations retain normal preparation.
        let Some(work_stamp) = database.work_hint_stamp()? else {
            return Ok(None);
        };
        let generation = self.privacy.generation.load(Ordering::Acquire);
        let projection = self.privacy.projection_revision.load(Ordering::Acquire);
        let bytes = bincode::serialize(&(
            generation,
            projection,
            &proof.account_cert,
            self.device_sync_policy_snapshot().1,
            self.delivery_suspended.load(Ordering::Acquire),
            self.group_file_sharing_status().paused,
        ))
        .map_err(|error| LogError::Serialization(error.to_string()))?;
        if !database
            .work_hint_stamp()?
            .is_some_and(|current| work_stamp.unchanged_since(&current))
            || generation != self.privacy.generation.load(Ordering::Acquire)
            || projection != self.privacy.projection_revision.load(Ordering::Acquire)
        {
            return Ok(None);
        }
        Ok(Some((work_stamp, Sha256::digest(bytes).into())))
    }

    pub(in crate::node::opaque_relay) fn quiet_control_proof_current(
        &self,
        proof: &QuietControlProof,
        recipient: &PublicIdentity,
    ) -> Result<bool, LogError> {
        Ok(self
            .consent_control_source(recipient)?
            .is_some_and(|(work_stamp, source)| {
                proof.0.source == source && proof.0.work_stamp.unchanged_since(&work_stamp)
            }))
    }

    fn unsettled_consent_offers(
        &self,
        key: &[u8],
        scope: Option<&ControlScope>,
        mut offers: Vec<Offer>,
        watch_delta: bool,
    ) -> Vec<Offer> {
        use crate::node::filebook::indexed::CONSENT_OFFER_PAGE as PAGE;
        use crate::storage::work_summary::{self, Activity};
        let mut cache = self.opaque_upload_cache.lock().expect("upload cache");
        let entries = &mut cache.quiet_consents.entries;
        let Some(scope) = scope else {
            // A reset or unknown producer restores ordinary work, including
            // the next attempt if this one fails before a new confirmation.
            for hint in entries {
                if hint.scope.key == key {
                    hint.watch = None;
                    hint.encrypted_repair = None;
                }
            }
            drop(cache);
            work_summary::activity_count(Activity::ConsentUnscoped, offers.len() as u64);
            return offers;
        };
        let now = Instant::now();
        // Classify once under the cache lock. Neither observer runs inside it.
        let mut reasons = [0; PAGE];
        let mut count = 0;
        let mut coalesced = 0;
        offers.retain(|offer| {
            let mut class = reason::CONSENT_ABSENT;
            let mut defer = false;
            if let Some(hint) = entries
                .iter_mut()
                .find(|hint| hint.offer == *offer && hint.scope.key == scope.key)
            {
                class = hint.lookup_reason(scope, now);
                if !matches!(class, reason::CONSENT_HIT | reason::CONSENT_EXPIRED) {
                    hint.encrypted_repair = None;
                }
                defer = hint.coalesce_watch_recheck(scope, now, class, watch_delta);
            }
            if count < PAGE {
                reasons[count] = class;
                count += 1;
            }
            coalesced += u64::from(defer);
            class != reason::CONSENT_HIT && !defer
        });
        drop(cache);
        if self.order_work_observation.is_some() || work_summary::is_installed() {
            for &class in &reasons[..count] {
                self.observe_mailbox_work(class, None);
            }
            if coalesced != 0 {
                work_summary::activity_count(Activity::ConsentWatchCoalesced, coalesced);
            }
        }
        offers
    }

    // Prepare ordinary offers only up to the first possible HAVE. A pending
    // or unroutable prefix must not make us hydrate a confirmed offer. Never
    // carry a proof across prefix work or a network wait.
    fn consent_turn(&self, p: &OpaqueMailboxProgress) -> Result<ConsentTurn, LogError> {
        let active = state(p);
        let queue = active.controls.as_ref().expect("discovered controls");
        let all = ConsentTurn::Prepare(queue.offers.len());
        let Some(before) = active
            .control_scope
            .as_ref()
            .filter(|_| queue.allow_recheck)
        else {
            return Ok(all);
        };
        let candidate = {
            let cache = self.opaque_upload_cache.lock().expect("upload cache");
            let now = Instant::now();
            queue.offers.iter().enumerate().find_map(|(index, &offer)| {
                cache
                    .quiet_consents
                    .entries
                    .iter()
                    .find_map(|hint| hint.recheck(before, offer, now))
                    .map(|proof| (index, proof))
            })
        };
        let Some((index, proof)) = candidate else {
            return Ok(all);
        };
        if index > 0 {
            return Ok(ConsentTurn::Prepare(index));
        }
        // Release the cache before consulting any other owner. A changed
        // producer invalidates every candidate from this discovery scope.
        if self
            .consent_control_scope(p)?
            .is_some_and(|live| before.permits_reuse(&live))
        {
            Ok(ConsentTurn::Recheck(proof))
        } else {
            Ok(all)
        }
    }

    /// Return the live deadline for the local work at the end of this step.
    /// The caller knows whether another exchange is necessary. Never carry a
    /// deadline captured before a HAVE or upload across that network wait.
    pub(super) async fn advance_incremental_control<IO, F>(
        &self,
        channel: &mut crate::transport::SecureChannel<IO>,
        p: &mut OpaqueMailboxProgress,
        current: &F,
        observe: RoundObservation<'_>,
        reset: bool,
    ) -> Result<Option<tokio::time::Instant>, session::SessionError>
    where
        IO: AsyncRead + AsyncWrite + Unpin,
        F: Fn() -> bool + Sync,
    {
        let control_deadline = observe.start_preparation(DrainPhase::Control);
        let mut pending = Vec::new();
        let Some((selected, body)) =
            self.next_incremental_control(p, current, observe, reset, &mut pending)?
        else {
            #[cfg(test)]
            if !pending.is_empty() {
                self.trace_account_client(&p.recipient, || "pending_controls_checked".into());
            }
            self.remember_control_results(p, &[], &pending)?;
            #[cfg(test)]
            expire_preparation_for_test(DrainPhase::Control).await;
            return Ok(control_deadline);
        };
        if !self.optional_upload_permitted(p, current)? {
            return Ok(control_deadline);
        }
        let known = match &body {
            ControlBody::Prepared(_) | ControlBody::EncryptedDecision(_) => {
                self.known_upload_wrapper(p.mailbox.id(), selected.id)
            }
            ControlBody::Repair(_) => None,
            ControlBody::Recheck(proof) => Some(proof.outer),
        };
        observe.check_preparation(control_deadline)?;
        // Only a drain with no competing work can spend this turn on a
        // window. Keep generic streams and mixed queues one request at a time.
        if let ControlBody::Recheck(proof) = &body
            && let SelectedOpaqueControlKind::Consent(file, manifest) = &selected.kind
            && pending.is_empty()
            && p.intent == MailboxIntent::Duplex
            && p.conversation.is_none()
            && channel.supports_small_request_window()
            && state(p).remote_done
            && state(p).retry.as_ref().is_some_and(VecDeque::is_empty)
            && state(p)
                .controls
                .as_ref()
                .is_some_and(|queue| queue.identities.is_empty() && !queue.offers.is_empty())
        {
            return self
                .recheck_consent_window(channel, p, current, observe, ((*file, *manifest), *proof))
                .await;
        }
        if known.is_some() {
            observe.phase(DrainPhase::ControlHaveSend);
        }
        let (outer, proof) = if let Some(outer) = known
            && session::request_durable_have_observed(channel, p.mailbox.id(), outer, || {
                observe.phase(DrainPhase::ControlHave);
            })
            .await?
        {
            observe.phase(DrainPhase::ControlRecheck);
            if !self.upload_permitted(p, current) {
                return Err(session::SessionError::UnexpectedMessage);
            }
            let proof = match body {
                ControlBody::Recheck(proof) => ControlProof::Recheck(proof),
                ControlBody::EncryptedDecision(_)
                    if state(p).controls.as_ref().is_some_and(|q| q.allow_recheck) =>
                {
                    ControlProof::EncryptedHave
                }
                _ => ControlProof::Ordinary,
            };
            (outer, proof)
        } else {
            // A duplex relay can miss a known wrapper after its offer was
            // revoked or replaced. Reopen only the selected binding after the
            // wait. A new decision belongs to the next ordinary selection.
            // A recheck carries no body and cannot authorize an upload.
            let event = if let ControlBody::Prepared(prepared)
            | ControlBody::EncryptedDecision(prepared)
            | ControlBody::Repair(prepared) = body
                && (known.is_none() || p.intent != MailboxIntent::Duplex)
            {
                prepared
            } else {
                let deadline = observe.start_preparation(DrainPhase::ControlRecheck);
                let fresh = self.selected_opaque_control(p, &selected, current)?;
                observe.check_preparation(deadline)?;
                let Some(fresh) = fresh else {
                    if !self.upload_permitted(p, current) {
                        return Err(session::SessionError::UnexpectedMessage);
                    }
                    observe.phase(DrainPhase::Control);
                    return Ok(deadline);
                };
                fresh
            };
            observe.phase(DrainPhase::ControlUpload);
            let upload = self.prepare_single_upload(p, event, current, false)?;
            (
                self.upload_wrapped_event(channel, p, upload, current)
                    .await?,
                ControlProof::Ordinary,
            )
        };
        let deadline = observe.start_preparation(DrainPhase::Control);
        if !matches!(proof, ControlProof::Recheck(_)) {
            self.remember_upload_wrapper(p.mailbox.id(), selected.id, outer);
        }
        // No negative-hint bookkeeping between selecting a decision and
        // sending it. A failed/revoked turn discards the whole prefix.
        if let SelectedOpaqueControlKind::Consent(file, manifest) = selected.kind {
            self.remember_control_results(
                p,
                &[ConfirmedControl {
                    offer: (file, manifest),
                    id: selected.id,
                    outer,
                    proof,
                }],
                &pending,
            )?;
        }
        self.opaque_receive_cache
            .lock()
            .expect("opaque cache")
            .remember_session(p.mailbox.id(), &[outer]);
        Ok(deadline)
    }

    async fn recheck_consent_window<IO, F>(
        &self,
        channel: &mut crate::transport::SecureChannel<IO>,
        p: &mut OpaqueMailboxProgress,
        current: &F,
        observe: RoundObservation<'_>,
        first: (Offer, ConsentRecheck),
    ) -> Result<Option<tokio::time::Instant>, session::SessionError>
    where
        IO: AsyncRead + AsyncWrite + Unpin,
        F: Fn() -> bool + Sync,
    {
        // Same small, ordered frames as the history HAVE window. Select
        // each subsequent ID only after the previous send has completed.
        const WINDOW: usize = 8;
        let mailbox = p.mailbox.id();
        let mut probes = Vec::with_capacity(WINDOW);
        let mut next = first;
        loop {
            if !channel.io_admitted() || !self.upload_permitted(p, current) {
                return Err(session::SessionError::UnexpectedMessage);
            }
            observe.phase(DrainPhase::ControlHaveSend);
            session::send_durable_have(channel, mailbox, next.1.outer).await?;
            probes.push(next);
            if probes.len() == WINDOW {
                break;
            }
            let deadline = observe.start_preparation(DrainPhase::Control);
            let turn = self.consent_turn(p)?;
            observe.check_preparation(deadline)?;
            let ConsentTurn::Recheck(proof) = turn else {
                break;
            };
            let queue = state_mut(p).controls.as_mut().expect("discovered controls");
            next = (queue.offers.remove(0), proof);
        }

        // No effects for a partial, mismatched or cancelled window. The
        // session owner retires the stream on any error.
        observe.phase(DrainPhase::ControlHave);
        let mut held = [false; WINDOW];
        for ((_, proof), present) in probes.iter().zip(&mut held) {
            *present = session::receive_durable_have(channel, mailbox, proof.outer).await?;
            if !channel.io_admitted() || !self.upload_permitted(p, current) {
                return Err(session::SessionError::UnexpectedMessage);
            }
        }
        let deadline = observe.start_preparation(DrainPhase::ControlRecheck);
        let mut confirmed = Vec::with_capacity(probes.len());
        let mut wrappers = Vec::with_capacity(probes.len());
        let queue = state_mut(p).controls.as_mut().expect("discovered controls");
        for ((offer, proof), present) in probes.into_iter().zip(held) {
            if present {
                confirmed.push(ConfirmedControl {
                    offer,
                    id: proof.id,
                    outer: proof.outer,
                    proof: ControlProof::Recheck(proof),
                });
                wrappers.push(proof.outer);
            } else {
                queue.repairs.push_back((offer, proof.id));
            }
        }
        if !confirmed.is_empty() {
            self.remember_control_results(p, &confirmed, &[])?;
            self.opaque_receive_cache
                .lock()
                .expect("opaque cache")
                .remember_session(mailbox, &wrappers);
        }
        Ok(deadline)
    }

    fn next_incremental_control<F: Fn() -> bool + Sync>(
        &self,
        p: &mut OpaqueMailboxProgress,
        current: &F,
        observe: RoundObservation<'_>,
        reset: bool,
        pending: &mut Vec<Offer>,
    ) -> Result<Option<(SelectedOpaqueControl, ControlBody)>, session::SessionError> {
        if state(p).controls.is_none() {
            if p.intent == MailboxIntent::FileDispatch {
                // Dispatch already names its manifest. Resolve the live guarded
                // binding once, at admission, with no deferred descriptor.
                let mut control = None;
                if let Some((file, manifest)) = p.dispatch_identity
                    && self.optional_upload_permitted(p, current)?
                    && let Some(event) = self
                        .sync_store(&p.recipient)
                        .lock()
                        .expect("projection lock")
                        .file_message_identity(&file, &manifest)?
                {
                    control = Some((
                        SelectedOpaqueControl {
                            id: event.id,
                            kind: SelectedOpaqueControlKind::Identity(vec![(file, manifest)]),
                        },
                        ControlBody::Prepared(event),
                    ));
                }
                state_mut(p).controls_initially_empty = control.is_none();
                state_mut(p).controls = Some(ControlQueue::default());
                return Ok(control);
            }
            // A profile publication must cover identity discovery too, even
            // when it finds no controls and later claims a quiet round.
            if p.intent == MailboxIntent::HistoryPublication
                && matches!(observe, RoundObservation::Publication(..))
            {
                state_mut(p).control_scope = self.consent_control_scope(p)?;
            }
            let mut queue = ControlQueue::default();
            if RelayMailbox::short_expiry(&p.mailbox.id()).is_none()
                && self.upload_permitted(p, current)
            {
                // Discovery already resolves each bundle using the guarded
                // store. The exact binding is rechecked when dequeued.
                let mut seen = HashSet::new();
                for event in self.file_message_identity_controls_for(&p.recipient, false)? {
                    if seen.insert(event.id) {
                        queue
                            .identities
                            .push_back(SelectedOpaqueControl::from_prepared(event, None));
                    }
                }
                if p.intent == MailboxIntent::Duplex {
                    let offers = self.file_consent_offers(&p.recipient)?;
                    // Discovery returns IDs only. Capture evidence before
                    // the first hint lookup or decision, then check it again
                    // in remember_control_results before learning any outcome.
                    if !offers.is_empty() {
                        let scope = self.consent_control_scope(p)?;
                        // Even a rollback to a previously seen floor must run discovery
                        // cold. Fresh results can still be learned after the normal fence.
                        queue.allow_recheck = !reset;
                        queue.offers = self.unsettled_consent_offers(
                            &state(p).key,
                            scope.as_ref().filter(|_| !reset),
                            offers,
                            matches!(observe, RoundObservation::Drain(_, Some(_))),
                        );
                        state_mut(p).control_scope = scope;
                    }
                }
            }
            #[cfg(test)]
            if p.intent == MailboxIntent::Duplex {
                self.trace_account_client(&p.recipient, || "consent_controls_prepared".into());
            }
            state_mut(p).controls_initially_empty = queue.is_empty();
            state_mut(p).controls = Some(queue);
        }
        let queue = state_mut(p).controls.as_mut().expect("discovered controls");
        if reset {
            queue.allow_recheck = false;
        }
        if let Some(((file, manifest), id)) = queue.repairs.pop_front() {
            let selected = SelectedOpaqueControl {
                id,
                kind: SelectedOpaqueControlKind::Consent(file, manifest),
            };
            // Every repair sees the current decision, including changes
            // during a previous upload. Never probe a known miss twice.
            return Ok(self
                .selected_opaque_control(p, &selected, current)?
                .map(|event| (selected, ControlBody::Repair(event))));
        }
        if let Some(selected) = queue.next_identity() {
            return Ok(self
                .selected_opaque_control(p, &selected, current)?
                .map(|event| (selected, ControlBody::Prepared(event))));
        }
        if queue.offers.is_empty() {
            return Ok(None);
        }
        loop {
            if !self.upload_permitted(p, current) {
                // No selection can run on this stream. Leave discovery to the
                // next operation rather than spinning on a revoked offer.
                state_mut(p).controls = Some(ControlQueue::default());
                return Ok(None);
            }
            let turn = self.consent_turn(p)?;
            let recipient = p.recipient.clone();
            let queue = state_mut(p).controls.as_mut().expect("discovered controls");
            let limit = match turn {
                ConsentTurn::Recheck(proof) => {
                    let (file, manifest) = queue.offers.remove(0);
                    let selected = SelectedOpaqueControl {
                        id: proof.id,
                        kind: SelectedOpaqueControlKind::Consent(file, manifest),
                    };
                    return Ok(Some((selected, ControlBody::Recheck(proof))));
                }
                ConsentTurn::Prepare(limit) => limit,
            };
            let outcomes = self.next_file_consent_control(&recipient, &mut queue.offers, limit)?;
            for outcome in outcomes {
                use crate::node::file_consent::ConsentControlOutcome;
                let (id, (file, manifest), body) = match outcome {
                    ConsentControlOutcome::Prepared(event, offer) => {
                        (event.id, offer, ControlBody::Prepared(event))
                    }
                    ConsentControlOutcome::EncryptedDecision(event, offer) => {
                        (event.id, offer, ControlBody::EncryptedDecision(event))
                    }
                    ConsentControlOutcome::PendingNoPublishedControl(file, manifest) => {
                        pending.push((file, manifest));
                        continue;
                    }
                };
                let selected = SelectedOpaqueControl {
                    id,
                    kind: SelectedOpaqueControlKind::Consent(file, manifest),
                };
                return Ok(Some((selected, body)));
            }
            if queue.offers.is_empty() {
                return Ok(None);
            }
        }
    }

    fn remember_control_results(
        &self,
        p: &OpaqueMailboxProgress,
        confirmed: &[ConfirmedControl],
        pending: &[Offer],
    ) -> Result<(), LogError> {
        if confirmed.is_empty() && pending.is_empty() {
            return Ok(());
        }
        let Some(before) = state(p).control_scope.as_ref() else {
            return Ok(());
        };
        let after = self.consent_control_scope(p)?;
        if after
            .as_ref()
            .is_some_and(|after| before.permits_reuse(after))
        {
            let mut cache = self.opaque_upload_cache.lock().expect("upload cache");
            let now = Instant::now();
            // Share the live producer observation only at this commit point.
            // Each ID, previous floor and original expiry must still match.
            let mut learned = 0;
            let mut rechecked = 0;
            for &ConfirmedControl {
                offer,
                id,
                outer,
                proof,
            } in confirmed
            {
                if let ControlProof::Recheck(proof) = proof {
                    rechecked += u64::from(
                        cache
                            .quiet_consents
                            .record_recheck(before, offer, proof, now),
                    );
                } else if cache.quiet_consents.remember_confirmation(
                    before,
                    offer,
                    now,
                    id,
                    outer,
                    matches!(proof, ControlProof::EncryptedHave),
                ) {
                    learned += 1;
                }
            }
            for &offer in pending {
                cache.quiet_consents.remember_outcome(
                    before,
                    offer,
                    now,
                    QuietConsentKind::NoControlDue,
                );
            }
            let pruned = std::mem::take(&mut cache.quiet_consents.pruned);
            let evicted = std::mem::take(&mut cache.quiet_consents.evicted);
            drop(cache);
            crate::storage::work_summary::consent_removals(pruned, evicted);
            if rechecked != 0 {
                use crate::storage::work_summary::{self, Activity};
                work_summary::activity_count(Activity::ConsentRechecked, rechecked);
            }
            for _ in 0..learned {
                self.observe_mailbox_work(reason::CONSENT_LEARNED, None);
            }
        } else if !confirmed.is_empty() {
            let class = after.as_ref().map(|after| {
                if !before.work_stamp.unchanged_since(&after.work_stamp) {
                    reason::CONSENT_MAIN_CHANGED
                } else if before.source != after.source {
                    reason::CONSENT_POLICY_CHANGED
                } else if before.remote != after.remote {
                    reason::CONSENT_REMOTE_CHANGED
                } else {
                    reason::CONSENT_FLOOR_CHANGED
                }
            });
            for _ in confirmed {
                self.observe_mailbox_work(reason::CONSENT_PREPARE_MOVED, None);
                // Keep the trace's failure breakdown without counting the
                // post-upload check as another desktop offer lookup.
                if let Some(class) = class {
                    self.record_work_trace(class, None);
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn consent_turns_alternate_with_backlogged_identity_controls() {
        let mut queue = ControlQueue::default();
        for index in 1..=8 {
            let id = EventId::new([index; 32]);
            let file = ConversationId::new([index; 32]);
            queue.identities.push_back(SelectedOpaqueControl {
                id,
                kind: SelectedOpaqueControlKind::Identity(vec![(file, id)]),
            });
            queue.offers.push((file, id));
        }
        for index in 1..=8 {
            assert!(queue.next_identity().is_none());
            queue.offers.remove(0);
            assert_eq!(queue.next_identity().unwrap().id, EventId::new([index; 32]));
        }
        assert!(queue.is_empty());
    }

    #[tokio::test]
    async fn duplex_control_miss_rechecks_a_replaced_consent_before_upload() {
        for recheck in [false, true] {
            consent_during_miss(recheck, true).await;
        }
    }

    #[tokio::test]
    async fn quiet_consent_missing_wrapper_repairs_only_after_fresh_selection() {
        consent_during_miss(true, false).await;
    }

    async fn consent_during_miss(recheck: bool, replace: bool) {
        use crate::{
            discovery::Announce,
            file::FileManifest,
            identity::{account::Account, device::DeviceIdentity},
            node::{
                ReceiveDecision, conversation::dm_conversation_id, received_log::ReceivedEntry,
            },
            transport::SecureChannel,
        };
        use mesh_talk_protocol::{
            legacy_wire::SyncWire,
            mailbox::{
                rpc::{Frame, encode_frame},
                service::probe_scope,
            },
        };

        let directory = tempfile::tempdir().unwrap();
        let sender = DeviceIdentity::generate();
        let proof = Announce::new_with_account(&sender, &Account::generate(), "Sender", 47475);
        let (node, _, _) = crate::node::test_support::node_with_files(
            directory.path(),
            DeviceIdentity::generate(),
            Account::generate(),
            &proof,
        );
        node.set_bridge_discovery_enabled(true);
        node.set_attachment_global_auto(false).unwrap();
        node.cached_peer_snapshot_async().await.unwrap();
        let conversation = dm_conversation_id(&sender.public(), &node.identity.public());
        let file = ConversationId::new([7; 32]);
        let manifest = FileManifest {
            name: "empty.txt".into(),
            size: 0,
            mime: "text/plain".into(),
            checksum: crate::file::file_checksum(&[]),
            file_key: [3; 32],
            file_conv: file,
            chunk_count: 1,
        };
        let offer = Event::new(
            &sender,
            conversation,
            1,
            vec![],
            1,
            1,
            EventKind::FileManifest,
            crate::dm::seal(
                &sender,
                &node.identity.public().x25519_pub,
                &manifest.encode(),
            )
            .unwrap(),
        );
        node.accept_manifest_event(
            &offer,
            &proof,
            ReceivedEntry {
                event_id: offer.id,
                conversation,
                from: sender.user_id(),
                wall_clock: 1,
                plaintext: manifest.encode(),
            },
        )
        .unwrap();
        let pending = node
            .direct_file_consent_control(&sender.public(), file, offer.id)
            .unwrap()
            .unwrap();
        let relay = DeviceIdentity::generate();
        let mailbox = RelayMailbox::federated(&node.identity, &sender.public()).unwrap();
        let id = mailbox.id();
        let outer = mailbox.wrap(&pending).unwrap().id;
        if !recheck {
            node.remember_upload_wrapper(id, pending.id, outer);
        }
        let mut progress =
            OpaqueMailboxProgress::new(&relay.public(), &sender.public(), None, mailbox);
        if recheck {
            // Finish the durable first scan before taking the producer stamp.
            assert_eq!(
                node.file_consent_offers(&sender.public()).unwrap(),
                vec![(file, offer.id)]
            );
            // Leave the wrapper cache cold. Only the previous confirmation
            // can nominate this wrapper, even after its mapping is evicted.
            let (work_stamp, source) = node
                .consent_control_source(&sender.public())
                .unwrap()
                .unwrap();
            let prior = ControlScope {
                key: cache_key(&progress).unwrap(),
                source,
                work_stamp,
                remote: RemoteBinding {
                    store_uuid: [1; 16],
                    conversation: id,
                    epoch: 0,
                    first_seen: Some(1),
                },
                floor: (1, 1),
            };
            assert!(
                node.opaque_upload_cache
                    .lock()
                    .unwrap()
                    .quiet_consents
                    .remember_outcome(
                        &prior,
                        (file, offer.id),
                        Instant::now(),
                        QuietConsentKind::Confirmed {
                            id: pending.id,
                            outer,
                            floor: prior.floor
                        },
                    )
            );
        }
        let (a, b) = tokio::io::duplex(65536);
        let (client, server) = tokio::join!(
            SecureChannel::connect(a, &node.identity, None),
            SecureChannel::accept(b, &relay)
        );
        let mut client = client.unwrap();
        let mut server = server.unwrap();
        crate::node::file_consent::offered_observations::reset();
        let exchange = async {
            assert!(
                !node
                    .advance_opaque_mailbox(&mut client, &mut progress)
                    .await
                    .unwrap()
            );
            // A repair schedules the usual final delta. Stop at the end
            // of the control turn so no later page can mask a stale upload.
            let done = node
                .advance_opaque_mailbox(&mut client, &mut progress)
                .await
                .unwrap();
            assert_eq!(done, replace);
            drop(client);
        };
        let revoke = async {
            assert_eq!(probe_scope(&server.recv().await.unwrap()), Some(id));
            server
                .send(&encode_frame(&Frame::Supported { conversation: id }).unwrap())
                .await
                .unwrap();
            let page = MailboxDeltaPage {
                cursor: MailboxCursor {
                    store_uuid: [1; 16],
                    conversation: id,
                    epoch: 0,
                    first_seen: recheck.then_some(1),
                    revision: if recheck { 2 } else { 0 },
                    after: if recheck { 2 } else { 0 },
                    window: None,
                },
                ids: vec![],
                complete: true,
                reset: false,
            };
            assert!(matches!(
                mesh_talk_protocol::mailbox::rpc::decode_frame(&server.recv().await.unwrap()).unwrap(),
                Frame::Delta { conversation, prior: None } if conversation == id
            ));
            server
                .send(&encode_frame(&Frame::Page(page)).unwrap())
                .await
                .unwrap();
            assert!(matches!(
                session::decode(&server.recv().await.unwrap()).unwrap(),
                SyncWire::DurableHaveRequest { conversation, event_id }
                    if conversation == id && event_id == outer
            ));
            if replace {
                node.decide_attachment(file, false).unwrap();
            }
            server
                .send(
                    &session::encode(&SyncWire::DurableHaveResponse {
                        conversation: id,
                        event_id: outer,
                        stored: false,
                    })
                    .unwrap(),
                )
                .await
                .unwrap();
            if !replace {
                // No second preflight. Upload just this previously missing
                // wrapper, then require the normal post-upload acknowledgement.
                assert!(matches!(
                    session::decode(&server.recv().await.unwrap()).unwrap(),
                    SyncWire::Followup(batch) if batch.conversation == id
                        && batch.events.len() == 1 && batch.events[0].id == outer
                ));
                assert!(matches!(
                    session::decode(&server.recv().await.unwrap()).unwrap(),
                    SyncWire::DurableHaveRequest { conversation, event_id }
                        if conversation == id && event_id == outer
                ));
                server
                    .send(
                        &session::encode(&SyncWire::DurableHaveResponse {
                            conversation: id,
                            event_id: outer,
                            stored: true,
                        })
                        .unwrap(),
                    )
                    .await
                    .unwrap();
            }
            assert!(
                server.recv().await.is_err(),
                "unexpected control after the missing HAVE"
            );
        };
        tokio::time::timeout(Duration::from_secs(10), async {
            tokio::join!(exchange, revoke)
        })
        .await
        .unwrap();
        assert_eq!(state(&progress).wrote, !replace);
        assert_eq!(
            crate::node::file_consent::offered_observations::count(),
            if recheck { 1 } else { 2 },
            "a negative HAVE always requires one fresh check"
        );
        if !replace {
            return;
        }
        {
            let cache = node.opaque_upload_cache.lock().unwrap();
            assert!(cache.observed_control_hints() <= usize::from(recheck));
            for hint in &cache.quiet_consents.entries {
                assert!(matches!(
                    hint.kind,
                    QuietConsentKind::Confirmed { floor: (1, 1), .. }
                ));
            }
        }
        let (declined, decision) = node
            .file_consent
            .lock()
            .unwrap()
            .published_control_with_decision(offer.id)
            .unwrap()
            .unwrap();
        assert_eq!(decision.decision, ReceiveDecision::Declined);
        assert_ne!(declined.id, pending.id);
        assert_eq!(
            node.file_consent_events(&sender.public()).unwrap(),
            vec![declined]
        );
    }

    fn scope() -> ControlScope {
        ControlScope {
            key: vec![1; 128],
            source: [2; 32],
            work_stamp: Default::default(),
            remote: RemoteBinding {
                store_uuid: [3; 16],
                conversation: ConversationId::new([4; 32]),
                epoch: 1,
                first_seen: Some(5),
            },
            floor: (6, 7),
        }
    }

    #[test]
    fn quiet_consent_only_fresh_encrypted_have_can_extend_a_due_repair() {
        let source = scope();
        let start = Instant::now();
        let key = (ConversationId::new([21; 32]), EventId::new([22; 32]));
        let id = EventId::new([23; 32]);
        let outer = EventId::new([24; 32]);
        let mut cache = QuietConsentCache::default();
        let mut now = start;
        for minutes in [5, 10, 20, 30, 30] {
            assert!(cache.remember_confirmation(&source, key, now, id, outer, true));
            let deadline = now + Duration::from_secs(minutes * 60);
            assert!(cache.contains(&source, &key, deadline - Duration::from_millis(1)));
            assert!(!cache.contains(&source, &key, deadline));
            now = deadline;
        }
        assert!(cache.remember_confirmation(&source, key, now, id, outer, true));
        let changed = ControlScope {
            source: [0; 32],
            ..source.clone()
        };
        let replaced = ControlScope {
            remote: RemoteBinding {
                epoch: source.remote.epoch + 1,
                ..source.remote.clone()
            },
            ..source.clone()
        };
        let append = ControlScope {
            floor: (7, 8),
            ..source.clone()
        };
        let rollback = ControlScope {
            floor: (5, 7),
            ..source.clone()
        };
        for other in [&changed, &replaced, &append, &rollback] {
            assert!(!cache.contains(other, &key, now + QUIET_CONSENT_TTL));
        }
        // A remote append after five minutes must force live selection,
        // even when an unchanged mailbox could have remained parked.
        assert!(
            cache.entries[0]
                .recheck(&append, key, now + QUIET_CONSENT_TTL)
                .is_none()
        );
        for (producer, inner, wrapper, encrypted) in [
            (&source, id, outer, false),
            (&changed, id, outer, true),
            (&replaced, id, outer, true),
            (&append, id, outer, true),
            (&source, key.1, outer, true),
            (&source, id, key.1, true),
        ] {
            let mut cache = QuietConsentCache::default();
            assert!(cache.remember_confirmation(&source, key, start, id, outer, true));
            assert!(cache.remember_confirmation(
                producer,
                key,
                start + QUIET_CONSENT_TTL,
                inner,
                wrapper,
                encrypted
            ));
            assert!(!cache.contains(producer, &key, start + 2 * QUIET_CONSENT_TTL));
        }
    }

    #[test]
    fn quiet_consent_reclaims_due_history_before_live_offers() {
        let source = scope();
        let now = Instant::now();
        let mut cache = QuietConsentCache::default();
        let offer = |i: usize| {
            let mut bytes = [0; 32];
            bytes[..8].copy_from_slice(&(i as u64).to_le_bytes());
            (ConversationId::new(bytes), EventId::new(bytes))
        };
        let key = offer(0);
        let due = now + QUIET_CONSENT_TTL;
        assert!(cache.remember_confirmation(&source, key, now, key.1, key.1, true));
        assert!(cache.remember_confirmation(&source, key, due, key.1, key.1, true));
        // An older, still-live entry cannot hide the five-minute entries behind it.
        assert!(cache.remember(&source, offer(1), due));
        let old = offer(2);
        assert!(cache.remember_confirmation(&source, old, due, old.1, old.1, true));
        for i in 3..=MAX_QUIET_CONSENTS + 1 {
            assert!(cache.remember(&source, offer(i), due + QUIET_CONSENT_TTL));
        }
        assert_eq!(cache.len(), MAX_QUIET_CONSENTS);
        assert_eq!(cache.evicted, 0);
        assert!(cache.contains(&source, &key, due + QUIET_CONSENT_TTL));
        assert_eq!(
            cache.observed_reason(&source, &old, due + QUIET_CONSENT_TTL),
            reason::CONSENT_ABSENT
        );
        assert!(cache.remember(&source, offer(9), due + MAX_REPAIR_HISTORY));
        assert_eq!(cache.len(), 1);
        assert_eq!(cache.scope_bytes, QuietConsentCache::scope_cost(&source));
    }

    #[test]
    fn quiet_consent_requires_exact_source_scope_and_remote_incarnation() {
        let mut cache = QuietConsentCache::default();
        let scope = scope();
        let offer = (ConversationId::new([8; 32]), EventId::new([9; 32]));
        let now = Instant::now();
        cache.remember(&scope, offer, now);
        assert!(cache.contains(&scope, &offer, now));
        assert_eq!(
            cache.observed_reason(&scope, &offer, now),
            reason::CONSENT_HIT
        );
        for (changed, expected) in [
            (
                ControlScope {
                    key: vec![0],
                    ..scope.clone()
                },
                reason::CONSENT_ABSENT,
            ),
            (
                ControlScope {
                    source: [0; 32],
                    ..scope.clone()
                },
                reason::CONSENT_POLICY_CHANGED,
            ),
            (
                ControlScope {
                    remote: RemoteBinding {
                        epoch: 2,
                        ..scope.remote.clone()
                    },
                    ..scope.clone()
                },
                reason::CONSENT_REMOTE_CHANGED,
            ),
            (
                ControlScope {
                    remote: RemoteBinding {
                        store_uuid: [0; 16],
                        ..scope.remote.clone()
                    },
                    ..scope.clone()
                },
                reason::CONSENT_REMOTE_CHANGED,
            ),
            (
                ControlScope {
                    floor: (7, 8),
                    ..scope.clone()
                },
                reason::CONSENT_FLOOR_CHANGED,
            ),
        ] {
            assert!(!cache.contains(&changed, &offer, now));
            assert_eq!(cache.observed_reason(&changed, &offer, now), expected);
        }
        assert!(!cache.contains(&scope, &(offer.0, EventId::new([0; 32])), now));
        assert!(cache.contains(&scope, &offer, now + Duration::from_secs(59)));
        assert!(
            !cache.contains(&scope, &offer, now + QUIET_CONSENT_TTL),
            "ordinary reads cannot renew the external-state fallback deadline"
        );
    }

    #[test]
    fn no_control_due_pressure_preserves_live_confirmations() {
        let mut cache = QuietConsentCache::default();
        let scope = scope();
        let now = Instant::now();
        let offer = |index: usize| {
            let mut id = [0; 32];
            id[..8].copy_from_slice(&(index as u64).to_le_bytes());
            (ConversationId::new([8; 32]), EventId::new(id))
        };
        for index in 0..MAX_QUIET_CONSENTS {
            assert!(cache.remember(&scope, offer(index), now));
        }
        assert!(!cache.remember_outcome(
            &scope,
            offer(MAX_QUIET_CONSENTS),
            now,
            QuietConsentKind::NoControlDue
        ));
        assert!(!cache.remember_outcome(&scope, offer(0), now, QuietConsentKind::NoControlDue));
        assert_eq!(cache.len(), MAX_QUIET_CONSENTS);
        for index in 0..MAX_QUIET_CONSENTS {
            assert!(cache.contains(&scope, &offer(index), now));
            assert!(cache.entries.iter().any(|hint| hint.offer == offer(index)
                && matches!(hint.kind, QuietConsentKind::Confirmed { .. })));
        }
        let mut cache = QuietConsentCache::default();
        for index in 0..MAX_QUIET_CONSENTS - 1 {
            assert!(cache.remember(&scope, offer(index), now));
        }
        let negative = offer(MAX_QUIET_CONSENTS);
        assert!(cache.remember_outcome(&scope, negative, now, QuietConsentKind::NoControlDue));
        let new_positive = offer(MAX_QUIET_CONSENTS + 1);
        assert!(cache.remember(&scope, new_positive, now));
        assert!(
            !cache.contains(&scope, &negative, now),
            "eviction reenables normal preparation"
        );
        assert!(cache.contains(&scope, &new_positive, now));
        for index in 0..MAX_QUIET_CONSENTS - 1 {
            assert!(
                cache.contains(&scope, &offer(index), now),
                "positive admission must evict negative scheduling knowledge first"
            );
        }
    }

    #[test]
    fn no_control_due_scope_changes_and_expiry_reenable_preparation_without_renewal() {
        let mut cache = QuietConsentCache::default();
        let scope = scope();
        let offer = (ConversationId::new([8; 32]), EventId::new([9; 32]));
        let now = Instant::now();
        assert!(cache.remember_outcome(&scope, offer, now, QuietConsentKind::NoControlDue));
        for seconds in [1, 30, 59] {
            assert!(cache.contains(&scope, &offer, now + Duration::from_secs(seconds)));
        }
        assert!(!cache.contains(&scope, &offer, now + QUIET_CONSENT_TTL));
        for changed in [
            ControlScope {
                source: [0; 32],
                ..scope.clone()
            },
            ControlScope {
                key: vec![0],
                ..scope.clone()
            },
            ControlScope {
                floor: (6, 8),
                ..scope.clone()
            },
            ControlScope {
                remote: RemoteBinding {
                    epoch: 2,
                    ..scope.remote.clone()
                },
                ..scope.clone()
            },
        ] {
            assert!(!cache.contains(&changed, &offer, now));
        }
    }

    #[test]
    fn quiet_consent_mailbox_append_only_preserves_unpublished_pending_work() {
        let prior = scope();
        let mut cache = QuietConsentCache::default();
        let now = Instant::now();
        let pending = (ConversationId::new([8; 32]), EventId::new([9; 32]));
        let confirmed = (pending.0, EventId::new([10; 32]));
        assert!(cache.remember_outcome(&prior, pending, now, QuietConsentKind::NoControlDue));
        assert!(cache.remember(&prior, confirmed, now));
        let mut current = prior.clone();
        for step in 1..=64 {
            current.floor = (prior.floor.0 + 3 * step, prior.floor.1 + step);
            let time = now + Duration::from_secs(step as u64);
            assert!(
                !prior.permits_reuse(&current),
                "admission still requires the exact revision"
            );
            assert!(cache.contains(&current, &pending, time));
            assert_eq!(
                cache.observed_reason(&current, &pending, time),
                reason::CONSENT_HIT
            );
            assert!(!cache.contains(&current, &confirmed, time));
            assert_eq!(
                cache.observed_reason(&current, &confirmed, time),
                reason::CONSENT_FLOOR_CHANGED
            );
        }
        assert_eq!(
            cache.observed_reason(&current, &pending, now + QUIET_CONSENT_TTL),
            reason::CONSENT_EXPIRED
        );
        let mut replaced = current.clone();
        replaced.remote.epoch += 1;
        assert!(!cache.contains(&replaced, &pending, now));
        current.source = [0; 32];
        assert!(!cache.contains(&current, &pending, now));
        let mut unbound = prior.clone();
        unbound.remote.first_seen = None;
        assert!(cache.remember_outcome(&unbound, pending, now, QuietConsentKind::NoControlDue));
        unbound.floor = (7, 8);
        assert!(!cache.contains(&unbound, &pending, now));
    }

    #[test]
    fn quiet_consent_watch_burst_keeps_the_first_probe_and_fixed_repair_deadlines() {
        let mut cache = QuietConsentCache::default();
        let now = Instant::now();
        let offer = (ConversationId::new([1; 32]), EventId::new([2; 32]));
        let prior = scope();
        assert!(cache.remember(&prior, offer, now));
        let at = |step: i64| ControlScope {
            floor: (prior.floor.0 + step, prior.floor.1 + step),
            ..prior.clone()
        };
        let due = |hint: &mut QuietConsent, step, t| {
            let scope = at(step);
            let class = hint.lookup_reason(&scope, t);
            !hint.coalesce_watch_recheck(&scope, t, class, true)
        };
        let mut probes = 0;
        for step in 1..=90 {
            let t = now + Duration::from_secs(step);
            if due(&mut cache.entries[0], step as i64, t) {
                let current = at(step as i64);
                let proof = cache.entries[0].recheck(&current, offer, t).unwrap();
                assert!(cache.record_recheck(&current, offer, proof, t));
                probes += 1;
            }
        }
        assert_eq!(probes, 3, "probe immediately, then at 31s and 61s");
        let hint = &mut cache.entries[0];
        assert_eq!(hint.checked, now);
        assert_eq!(
            hint.recheck(&at(91), offer, now + Duration::from_secs(90))
                .unwrap()
                .floor,
            at(61).floor
        );
        // A rollback relative to the latest observation must bypass pacing,
        // even when it is still above the last confirmed floor.
        assert!(due(hint, 89, now + Duration::from_secs(90)));
        assert!(due(hint, 91, now + Duration::from_secs(90)));

        let near_expiry = now + QUIET_CONSENT_TTL - Duration::from_secs(1);
        let proof = hint.recheck(&at(92), offer, near_expiry).unwrap();
        assert!(cache.record_recheck(&at(92), offer, proof, near_expiry));
        let hint = &mut cache.entries[0];
        assert!(!due(hint, 93, near_expiry));
        assert!(due(hint, 94, now + QUIET_CONSENT_TTL));
        assert!(
            hint.recheck(&at(94), offer, now + QUIET_CONSENT_TTL)
                .is_none()
        );
    }

    #[test]
    fn quiet_consent_watch_burst_disarms_before_a_changed_or_failed_exchange() {
        let mut cache = QuietConsentCache::default();
        let offer = (ConversationId::new([1; 32]), EventId::new([2; 32]));
        let prior = scope();
        let mut next = prior.clone();
        next.floor = (7, 8);
        let mut append = prior.clone();
        append.floor = (8, 9);
        let now = Instant::now();
        for boundary in ["source", "epoch", "first_seen", "revision", "upper", "full"] {
            assert!(cache.remember(&prior, offer, now));
            let proof = cache.entries[0].recheck(&next, offer, now).unwrap();
            assert!(cache.record_recheck(&next, offer, proof, now));
            let mut changed = append.clone();
            match boundary {
                "source" => changed.source[0] ^= 1,
                "epoch" => changed.remote.epoch += 1,
                "first_seen" => changed.remote.first_seen = None,
                "revision" => changed.floor.1 = 7,
                "upper" => changed.floor.0 = 7,
                "full" => {}
                _ => unreachable!(),
            }
            let hint = &mut cache.entries[0];
            let class = hint.lookup_reason(&changed, now);
            assert_ne!(class, reason::CONSENT_HIT);
            assert!(!hint.coalesce_watch_recheck(&changed, now, class, boundary != "full"));
            // No positive reply arrived. A later watch must try immediately.
            let class = hint.lookup_reason(&append, now);
            assert!(!hint.coalesce_watch_recheck(&append, now, class, true));
        }
    }

    #[test]
    fn quiet_consent_recheck_updates_only_the_live_confirmation_without_renewing_it() {
        let mut cache = QuietConsentCache::default();
        let prior = scope();
        let mut current = prior.clone();
        current.floor = (9, 8);
        let offer = (ConversationId::new([1; 32]), EventId::new([2; 32]));
        let other = (offer.0, EventId::new([3; 32]));
        let now = Instant::now();
        assert!(cache.remember(&prior, offer, now));
        assert!(cache.remember(&prior, other, now));
        let proof = cache.entries[0].recheck(&current, offer, now).unwrap();
        for floor in [(6, 7), (5, 8), (6, 8), (7, 6), (7, 7)] {
            let changed = ControlScope {
                floor,
                ..current.clone()
            };
            assert!(cache.entries[0].recheck(&changed, offer, now).is_none());
        }
        let mut stale = current.clone();
        stale.source[0] ^= 1;
        assert!(!cache.record_recheck(&stale, offer, proof, now));
        stale = current.clone();
        stale.remote.epoch += 1;
        assert!(!cache.record_recheck(&stale, offer, proof, now));
        assert!(!cache.record_recheck(&current, other, proof, now));
        assert!(!cache.record_recheck(&current, offer, proof, now + QUIET_CONSENT_TTL));
        let later = now + Duration::from_secs(10);
        assert!(cache.record_recheck(&current, offer, proof, later));
        assert!(!cache.record_recheck(&current, offer, proof, later));
        assert!(cache.contains(&current, &offer, later));
        assert!(!cache.contains(&prior, &offer, later));
        assert!(!cache.contains(&current, &other, later));
        assert!(!cache.contains(&current, &offer, now + QUIET_CONSENT_TTL));
        assert!(cache.remember(&prior, offer, later));
        assert!(!cache.record_recheck(&current, offer, proof, later));
    }

    #[test]
    fn quiet_consent_scope_and_time_fences_survive_mailbox_growth() {
        for kind in [
            QuietConsentKind::Confirmed {
                id: EventId::new([5; 32]),
                outer: EventId::new([6; 32]),
                floor: scope().floor,
            },
            QuietConsentKind::NoControlDue,
        ] {
            let mut cache = QuietConsentCache::default();
            let prior = scope();
            let offer = (ConversationId::new([8; 32]), EventId::new([9; 32]));
            let now = Instant::now();
            assert!(cache.remember_outcome(&prior, offer, now, kind));
            let advanced = ControlScope {
                floor: (prior.floor.0 + 100, prior.floor.1),
                ..prior.clone()
            };
            assert!(cache.contains(&advanced, &offer, now));
            assert_eq!(
                cache.observed_reason(&advanced, &offer, now),
                reason::CONSENT_HIT,
                "trace-enabled and ordinary scheduling must make the same decision"
            );
            for changed in [
                ControlScope {
                    floor: (prior.floor.0 - 1, prior.floor.1),
                    ..prior.clone()
                },
                ControlScope {
                    floor: (prior.floor.0, prior.floor.1 + 1),
                    ..prior.clone()
                },
                ControlScope {
                    floor: (prior.floor.0, prior.floor.1 - 1),
                    ..prior.clone()
                },
                ControlScope {
                    remote: RemoteBinding {
                        epoch: prior.remote.epoch + 1,
                        ..prior.remote.clone()
                    },
                    ..advanced.clone()
                },
                ControlScope {
                    remote: RemoteBinding {
                        store_uuid: [0; 16],
                        ..prior.remote.clone()
                    },
                    ..advanced.clone()
                },
                ControlScope {
                    remote: RemoteBinding {
                        first_seen: Some(99),
                        ..prior.remote.clone()
                    },
                    ..advanced.clone()
                },
                ControlScope {
                    remote: RemoteBinding {
                        conversation: ConversationId::new([0; 32]),
                        ..prior.remote.clone()
                    },
                    ..advanced.clone()
                },
                ControlScope {
                    source: [0; 32],
                    ..advanced.clone()
                },
                ControlScope {
                    key: vec![0],
                    ..advanced.clone()
                },
            ] {
                assert!(!cache.contains(&changed, &offer, now));
                assert_ne!(
                    cache.observed_reason(&changed, &offer, now),
                    reason::CONSENT_HIT
                );
            }
            assert!(cache.contains(&advanced, &offer, now + Duration::from_secs(59)));
            assert!(
                !cache.contains(&advanced, &offer, now + QUIET_CONSENT_TTL),
                "upper advances must not renew the original recovery deadline"
            );
            assert_eq!(
                cache.observed_reason(&advanced, &offer, now + QUIET_CONSENT_TTL),
                reason::CONSENT_EXPIRED
            );
        }
    }

    #[test]
    fn quiet_consent_metadata_is_bounded_and_eviction_only_reenables_work() {
        let mut cache = QuietConsentCache::default();
        let scope = scope();
        let now = Instant::now();
        let offer = (ConversationId::new([8; 32]), EventId::new([9; 32]));
        cache.remember(&scope, offer, now);
        for index in 0..MAX_QUIET_CONSENTS {
            let mut id = [0; 32];
            id[..8].copy_from_slice(&index.to_le_bytes());
            cache.remember(&scope, (offer.0, EventId::new(id)), now);
        }
        assert_eq!(cache.entries.len(), MAX_QUIET_CONSENTS);
        assert!(!cache.contains(&scope, &offer, now));
        assert_eq!((cache.pruned, cache.evicted), (0, 1));
        cache.remember(
            &ControlScope {
                key: vec![0; MAX_SCOPE_BYTES + 1],
                ..scope
            },
            offer,
            now,
        );
        assert_eq!(cache.entries.len(), MAX_QUIET_CONSENTS);
    }

    #[test]
    fn quiet_consent_shares_exact_scopes_and_reclaims_all_charges() {
        let mut cache = QuietConsentCache::default();
        let now = Instant::now();
        let first = scope();
        let offer = |i: u8| (ConversationId::new([8; 32]), EventId::new([i; 32]));
        assert!(cache.remember(&first, offer(0), now));
        let charge = cache.scope_bytes;
        assert!(cache.remember(&first, offer(1), now + Duration::from_secs(1)));
        assert_eq!(cache.scope_bytes, charge);
        let newer = ControlScope {
            floor: (first.floor.0 + 1, first.floor.1),
            ..first.clone()
        };
        assert!(cache.remember(&newer, offer(2), now + Duration::from_secs(2)));
        assert_eq!(cache.scope_bytes, 2 * charge);
        assert!(!cache.contains(&first, &offer(2), now));
        assert!(cache.remember(&newer, offer(0), now + QUIET_CONSENT_TTL));
        assert_eq!(
            cache.scope_bytes,
            2 * charge,
            "second offer retains its earlier floor"
        );
        assert!(cache.remember(
            &newer,
            offer(3),
            now + QUIET_CONSENT_TTL + Duration::from_secs(1)
        ));
        assert_eq!(cache.scope_bytes, charge);
        assert!(cache.remember(&first, offer(4), now + 3 * QUIET_CONSENT_TTL));
        assert_eq!((cache.len(), cache.scope_bytes), (1, charge));
    }

    #[test]
    fn quiet_consent_scope_pressure_does_not_spend_live_confirmations_on_refusal() {
        let mut cache = QuietConsentCache::default();
        let now = Instant::now();
        let offer = (ConversationId::new([8; 32]), EventId::new([9; 32]));
        let large = |i: usize| {
            let mut key = vec![0; MAX_SCOPE_BYTES];
            key[..8].copy_from_slice(&(i as u64).to_le_bytes());
            ControlScope { key, ..scope() }
        };
        let limit = MAX_SHARED_SCOPE_BYTES / QuietConsentCache::scope_cost(&large(0));
        assert!(limit > 1 && limit < MAX_QUIET_CONSENTS);
        assert!(cache.remember_outcome(&large(0), offer, now, QuietConsentKind::NoControlDue));
        for i in 1..=limit {
            assert!(cache.remember(&large(i), offer, now));
            assert!(cache.scope_bytes <= MAX_SHARED_SCOPE_BYTES);
        }
        assert!(!cache.contains(&large(0), &offer, now));
        let charged = cache.scope_bytes;
        assert_eq!((cache.pruned, cache.evicted), (0, 1));
        assert!(!cache.remember(&large(limit + 1), offer, now));
        assert_eq!((cache.len(), cache.scope_bytes), (limit, charged));
        for i in 1..=limit {
            assert!(cache.contains(&large(i), &offer, now));
        }
        // The same scope is reusable even at the byte bound.
        assert!(cache.remember(&large(1), (offer.0, EventId::new([10; 32])), now));
        assert_eq!(cache.scope_bytes, charged);
        assert_eq!((cache.pruned, cache.evicted), (0, 1));
        let expired = cache.len() as u64;
        assert!(cache.remember(&large(limit + 1), offer, now + QUIET_CONSENT_TTL));
        assert_eq!(cache.len(), 1);
        assert_eq!((cache.pruned, cache.evicted), (expired, 1));
    }

    #[test]
    fn quiet_consent_pending_sweeps_keep_hits_without_displacing_confirmations() {
        let scope = scope();
        let now = Instant::now();
        let offer = |index: usize| {
            let mut id = [0; 32];
            id[..8].copy_from_slice(&(index as u64).to_le_bytes());
            (ConversationId::new([8; 32]), EventId::new(id))
        };
        for slots in [7, 8, MAX_QUIET_CONSENTS] {
            let mut cache = QuietConsentCache::default();
            let confirmed = MAX_QUIET_CONSENTS - slots;
            for index in 0..confirmed {
                assert!(cache.remember(&scope, offer(index), now));
            }
            for pass in 0..4 {
                let at = now + Duration::from_secs(pass);
                let mut misses = 0;
                for index in confirmed..=MAX_QUIET_CONSENTS {
                    if !cache.contains(&scope, &offer(index), at) {
                        misses += 1;
                        assert!(cache.remember_outcome(
                            &scope,
                            offer(index),
                            at,
                            QuietConsentKind::NoControlDue
                        ));
                    }
                }
                assert_eq!(cache.len(), MAX_QUIET_CONSENTS);
                assert!(
                    pass == 0 || misses <= 4,
                    "slots={slots} pass={pass} misses={misses}"
                );
                assert!((0..confirmed).all(|index| cache.contains(&scope, &offer(index), at)));
                assert_eq!(cache.scope_bytes, QuietConsentCache::scope_cost(&scope));
            }
            for hint in &cache.entries {
                assert!(!cache.contains(&scope, &hint.offer, hint.checked + QUIET_CONSENT_TTL));
            }
        }
    }

    #[test]
    fn quiet_consent_repeated_scans_keep_confirmations_without_extending_expiry() {
        let mut scope = scope();
        scope.key.resize(193, 0);
        let now = Instant::now();
        for count in [256u32, 257, 320, 512, 513, 640, 1024] {
            let mut cache = QuietConsentCache::default();
            for pass in 0..4 {
                let mut hits = 0;
                for index in 0..count {
                    scope.key[0] = (index % 8) as u8;
                    let mut id = [0; 32];
                    id[..4].copy_from_slice(&index.to_le_bytes());
                    let offer = (ConversationId::new([8; 32]), EventId::new(id));
                    if cache.contains(&scope, &offer, now + Duration::from_secs(pass)) {
                        hits += 1;
                    } else {
                        assert!(cache.remember(&scope, offer, now));
                    }
                }
                assert_eq!(cache.len(), (count as usize).min(MAX_QUIET_CONSENTS));
                assert!(cache.scope_bytes <= 8 * QuietConsentCache::scope_cost(&scope));
                if pass > 0 {
                    let minimum = match count {
                        0..=512 => count,
                        513 => 500,
                        640 => 320,
                        _ => 128,
                    };
                    assert!(hits >= minimum, "count={count} pass={pass} hits={hits}");
                }
            }
            for hint in &cache.entries {
                assert!(!cache.contains(&hint.scope, &hint.offer, now + QUIET_CONSENT_TTL));
            }
        }
    }
}
