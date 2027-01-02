//! Channel lifecycle: create, membership, sender-key distribution, and sends. Split out of node.rs (one `impl Node` block per domain).

pub(in crate::node) mod account_invitation;
pub(in crate::node) mod account_self_control;
pub(in crate::node) mod owner_control;
mod simple_control;
pub(in crate::node) use simple_control::{SimpleControl, normalize_simple_name};

use super::channel::{ChannelBook, ChannelMembershipProjection};
use super::channel_account_controls::{AccountChannelMutation, ChannelControlPublication};
use super::channel_custody::RepairPeerPage;
use super::node::now_millis;
use super::*;
use crate::channel::{ChannelMeta, ChannelState};
use crate::discovery::roster::{PeerRecord, participant_addresses};
use crate::eventlog::LogError;
use crate::eventlog::event::{ConversationId, EventId, EventKind};
use crate::identity::device::PublicIdentity;
use crate::node::channel::seal_keys_for;
use crate::node::session::request_durable_have;
use crate::storage::work_summary::FullReplay;
use futures_util::future::join_all;
use futures_util::stream::{self, StreamExt};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::Notify;

/// Limit one background recovery tick even when routes are stale or a peer stalls.
const CHANNEL_RECOVERY_PEERS_PER_TICK: usize = 3;
const CHANNEL_RECOVERY_PEER_TIMEOUT: Duration = Duration::from_secs(15);
// One stalled peer must not delay another peer's clean range continuation.
// Each child retains the existing whole-attempt deadline, protocol turn limits
// and fair scheduling. A finite batch hands unfinished work back to its owner.
const CHANNEL_FANOUT_PEER_TURNS: usize = 4;
const CHANNEL_REMOTE_PREPARATION_DELAY: Duration = Duration::from_millis(500);
const CHANNEL_RECOVERY_INTERVAL: Duration = Duration::from_secs(3);
const CHANNEL_RECOVERY_WAKE_BATCH: usize = 8;
const CHANNEL_RECOVERY_QUEUE_LIMIT: usize = 4096;
pub(in crate::node) const CHANNEL_RECOVERY_MAX_INTERVAL: Duration = Duration::from_secs(60);
const CHANNEL_RECOVERY_GROUP_CONCURRENCY: usize = 2;

// Targeted notifications and periodic repair share these bounded hints.
// Heartbeats do not change the route, but relocation and reconnect do.
type MemberRoute = (Vec<std::net::SocketAddr>, u64, u64);
type MemberRetries =
    super::delivery_retry::RetrySchedule<(ConversationId, [u8; 32], [u8; 32]), MemberRoute>;

fn member_retry_route(peer: &PeerRecord, network: u64, privacy: u64) -> MemberRoute {
    (
        participant_addresses(&peer.scheduling_endpoints()),
        network,
        privacy,
    )
}

pub(super) struct RecoveryRetries {
    members: MemberRetries,
    // Only a scheduling hint. The member table still owns route eligibility.
    capacity_retry_at: Option<Instant>,
    finish: FinishDiagnostics,
}

pub(super) fn recovery_retries() -> RecoveryRetries {
    RecoveryRetries {
        members: MemberRetries::with_failure_bounds(
            CHANNEL_RECOVERY_INTERVAL,
            CHANNEL_RECOVERY_MAX_INTERVAL,
        ),
        capacity_retry_at: None,
        finish: FinishDiagnostics::default(),
    }
}

impl RecoveryRetries {
    fn pause_for_capacity(
        &mut self,
        key: (ConversationId, [u8; 32], [u8; 32]),
        route: MemberRoute,
        now: Instant,
    ) {
        self.members
            .pause_ready(key, route.clone(), CHANNEL_RECOVERY_INTERVAL, now);
        if let Some(delay) = self.members.remaining(&key, &route, now) {
            let due = now + delay;
            self.capacity_retry_at = Some(self.capacity_retry_at.map_or(due, |old| old.min(due)));
        }
    }

    // Consume once after all bounded batches and peer children retire. A
    // clean pass discards stale hints, and no hint can create a new sweep.
    fn bound_failure_delay(&mut self, delay: Option<Duration>, now: Instant) -> Option<Duration> {
        let Some(due) = self.capacity_retry_at.take() else {
            return delay;
        };
        delay.map(|d| d.min(due.saturating_duration_since(now)))
    }
}

#[derive(Default)]
struct FinishDiagnostics {
    next: Option<Instant>,
    pending: FinishCounts,
}

#[derive(Default, Debug, PartialEq, Eq)]
struct FinishCounts {
    eof: u64,
    reused: u64,
    after_failure: u64,
    with_reception: u64,
}

impl FinishDiagnostics {
    fn observe(
        &mut self,
        now: Instant,
        reused: bool,
        after_failure: bool,
        received: bool,
    ) -> Option<FinishCounts> {
        let counts = &mut self.pending;
        counts.eof = counts.eof.saturating_add(1);
        counts.reused = counts.reused.saturating_add(u64::from(reused));
        counts.after_failure = counts
            .after_failure
            .saturating_add(u64::from(after_failure));
        counts.with_reception = counts.with_reception.saturating_add(u64::from(received));
        if self.next.is_some_and(|next| now < next) {
            return None;
        }
        self.next = Some(now + Duration::from_secs(60));
        Some(std::mem::take(counts))
    }
}

// Owned by the caller of timeout so cancellation leaves the last pending
// operation observable. A fresh connection replaces the prior request phase.
enum RecoveryWait {
    Local,
    Dial,
    Request(super::session::range_sync::RequestPhase),
}

impl RecoveryWait {
    fn begin_request(&mut self) -> &mut super::session::range_sync::RequestPhase {
        *self = Self::Request(super::session::range_sync::RequestPhase::Probe);
        let Self::Request(phase) = self else {
            unreachable!()
        };
        phase
    }

    fn timeout_activity(self) -> crate::storage::work_summary::Activity {
        use super::session::range_sync::RequestPhase;
        use crate::storage::work_summary::Activity;
        match self {
            Self::Local => Activity::GroupWaitLocal,
            Self::Dial => Activity::GroupWaitDial,
            Self::Request(phase) => match phase {
                RequestPhase::Probe => Activity::GroupWaitProbe,
                RequestPhase::Forward => Activity::GroupWaitForward,
                RequestPhase::Finish => Activity::GroupWaitFinish,
                RequestPhase::Reverse => Activity::GroupWaitReverse,
                RequestPhase::Legacy => Activity::GroupWaitLegacy,
                // Continuation labels describe a completed turn.
                RequestPhase::RemotePreparation
                | RequestPhase::LocalPreparation
                | RequestPhase::BothPending => Activity::GroupWaitLocal,
            },
        }
    }
}

/// Only transport failures contribute negative route evidence.
enum RecoveryFailure {
    Transport,
    FinishEof {
        origin: super::session_pool::SyncOrigin,
        turn: usize,
        received: bool,
    },
    LocalPressure,
    Deferred,
}

struct RecoveryProgress {
    applied: usize,
    clean: bool,
    rejected: bool,
    needs_reception: bool,
}

/// Scheduling evidence only: no pending row or cached authority grants progress.
#[derive(Default)]
pub(super) struct LocalRecoveryWork {
    pub(super) more: bool,
    pub(super) retry_after: Option<Duration>,
}
impl LocalRecoveryWork {
    fn merge(&mut self, other: Self) {
        self.more |= other.more;
        self.retry_after = match (self.retry_after, other.retry_after) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
    }
}
const CHANNEL_RECOVERY_QUIET_INTERVAL: Duration = Duration::from_secs(300);

/// A volatile retry hint. Membership, route and session authority are checked
/// again on every attempt; periodic repair selects its own rotating peer batch.
enum ChannelRetry {
    Group,
    // A delayed batch contains only cooling routes or remote preparation.
    Members(Vec<PublicIdentity>, Option<Instant>),
}

impl ChannelRetry {
    fn members(&self) -> Option<&[PublicIdentity]> {
        match self {
            Self::Group => None,
            Self::Members(peers, _) => Some(peers),
        }
    }

    fn merge(&mut self, other: Self) {
        if let (Self::Members(previous, due), Self::Members(new, other_due)) = (&mut *self, other) {
            *due = due.zip(other_due).map(|(a, b)| a.min(b));
            for peer in new {
                if !previous.contains(&peer) {
                    previous.push(peer);
                }
            }
            if previous.len() <= CHANNEL_RECOVERY_PEERS_PER_TICK {
                return;
            }
        }
        *self = Self::Group;
    }
}

// Carry only the earliest skipped member across the bounded batches of one
// sweep. A sweep that made no failed attempt must not double its backoff.
#[derive(Default)]
struct RecoverySweep {
    cooling_until: Option<Instant>,
    attempted_failure: bool,
}

impl RecoverySweep {
    fn observe(&mut self, retry: &ChannelRetry) {
        match retry {
            ChannelRetry::Members(_, Some(at)) => {
                self.cooling_until = Some(self.cooling_until.map_or(*at, |old| old.min(*at)));
            }
            _ => self.attempted_failure = true,
        }
    }

    fn delay(&self, backoff: &mut ChannelRecoveryBackoff, jitter: u8, now: Instant) -> Duration {
        if !self.attempted_failure
            && let Some(at) = self.cooling_until
        {
            return at.saturating_duration_since(now);
        }
        backoff.next_delay(jitter)
    }
}

/// Bounded peer children retain participant admission through actual retirement.
/// A completed applied page cancels and joins the remaining sessions.
pub(super) async fn complete_channel_peer_rounds<F>(
    node: &Arc<Node>,
    rounds: impl IntoIterator<Item = F>,
) -> (bool, bool, bool)
where
    F: std::future::Future<Output = Option<(usize, bool)>> + Send + 'static,
{
    let mut rounds = rounds.into_iter();
    let mut children = tokio::task::JoinSet::new();
    let mut checked = false;
    let mut applied_progress = false;
    let mut clean = true;
    let mut closed = false;
    let mut failure = None;
    loop {
        while !closed && children.len() < CHANNEL_RECOVERY_PEERS_PER_TICK {
            let Some(round) = rounds.next() else { break };
            let Some(permit) = node.runtime_work.admit() else {
                closed = true;
                children.abort_all();
                break;
            };
            children.spawn(permit.track(round));
        }
        let Some(result) = children.join_next().await else {
            break;
        };
        match result {
            Ok(Some((applied, peer_clean))) => {
                checked = true;
                clean &= peer_clean;
                if applied > 0 {
                    applied_progress = true;
                    #[cfg(test)]
                    node.trace_account_client(&node.identity.public(), || {
                        "channel_recovery_parent_first_applied".into()
                    });
                    break;
                }
            }
            Ok(None) => {}
            Err(error) if closed && error.is_cancelled() => {}
            Err(error) => {
                failure = Some(error);
                break;
            }
        }
    }
    // Abort is a request, not retirement. A first applied page keeps this
    // group's lane until every cancelled child has actually dropped its scope.
    #[cfg(test)]
    node.trace_account_client(&node.identity.public(), || {
        "channel_recovery_parent_retirement_begin".into()
    });
    children.abort_all();
    while let Some(result) = children.join_next().await {
        if let Err(error) = result
            && !error.is_cancelled()
            && failure.is_none()
        {
            failure = Some(error);
        }
    }
    #[cfg(test)]
    node.trace_account_client(&node.identity.public(), || {
        "channel_recovery_parent_retirement_complete".into()
    });
    if let Some(error) = failure {
        if error.is_panic() {
            std::panic::resume_unwind(error.into_panic());
        }
        panic!("owned channel peer child was unexpectedly cancelled");
    }
    (checked, clean, applied_progress)
}

/// The queue coalesces by group. Route repair and protocol continuations
/// narrow the audience. A fresh group wake always wins in either order.
/// A route wake also requires local repair and control reconciliation.
#[derive(Default)]
pub(super) struct PendingRecovery {
    groups: HashSet<ConversationId>,
    continuations: HashMap<ConversationId, ChannelRetry>,
    route_repairs: HashSet<ConversationId>,
}

impl PendingRecovery {
    fn enqueue(&mut self, channel: ConversationId, member: Option<PublicIdentity>) {
        self.enqueue_at(channel, member, None);
    }

    fn enqueue_at(
        &mut self,
        channel: ConversationId,
        member: Option<PublicIdentity>,
        due: Option<Instant>,
    ) {
        if self.groups.len() >= CHANNEL_RECOVERY_QUEUE_LIMIT && !self.groups.contains(&channel) {
            return;
        }
        let fresh = self.groups.insert(channel);
        let Some(member) = member else {
            self.continuations.remove(&channel);
            return;
        };
        let next = ChannelRetry::Members(vec![member], due);
        if let Some(existing) = self.continuations.get_mut(&channel) {
            existing.merge(next);
            if matches!(existing, ChannelRetry::Group) {
                self.continuations.remove(&channel);
            }
        } else if fresh && self.continuations.len() < 256 {
            self.continuations.insert(channel, next);
        }
    }

    fn enqueue_route(&mut self, channel: ConversationId, member: PublicIdentity) {
        self.enqueue(channel, Some(member));
        if self.groups.contains(&channel) {
            self.route_repairs.insert(channel);
        }
    }

    // A fresh group or route wake wins over a remote preparation delay.
    // Only bounded member continuations can have a future deadline.
    fn next_wake(
        &self,
        more: bool,
        retry: Option<Instant>,
        now: Instant,
    ) -> (Option<Instant>, bool) {
        let continuation = if more || self.groups.len() > self.continuations.len() {
            Some(now)
        } else {
            self.continuations
                .values()
                .map(|scope| match scope {
                    ChannelRetry::Members(_, Some(at)) => (*at).max(now),
                    _ => now,
                })
                .min()
        };
        match continuation {
            Some(at) if retry.is_none_or(|due| at < due) => (Some(at), true),
            _ => (retry, false),
        }
    }

    fn take(
        &mut self,
        last: &mut Option<(ConversationId, usize)>,
    ) -> Vec<(ConversationId, usize, ChannelRetry, bool)> {
        let now = tokio::time::Instant::now().into_std();
        take_channel_recovery_targets(&mut self.groups, last, |id| {
            !matches!(self.continuations.get(id), Some(ChannelRetry::Members(_, Some(at))) if *at > now)
        })
            .into_iter()
            .map(|(group, cycle)| {
                let scope = self
                    .continuations
                    .remove(&group)
                    .unwrap_or(ChannelRetry::Group);
                (group, cycle, scope, self.route_repairs.remove(&group))
            })
            .collect()
    }

    #[cfg(test)]
    fn is_empty(&self) -> bool {
        self.groups.is_empty()
    }

    #[cfg(test)]
    pub(super) fn contains(&self, channel: &ConversationId) -> bool {
        self.groups.contains(channel)
    }

    #[cfg(test)]
    pub(super) fn remove(&mut self, channel: &ConversationId) -> bool {
        self.route_repairs.remove(channel);
        self.continuations.remove(channel);
        self.groups.remove(channel)
    }

    #[cfg(test)]
    fn clear(&mut self) {
        *self = Self::default();
    }
}

/// Select a bounded lexical successor batch. A hot requeued low ID cannot
/// displace later pending groups, even when the previously served ID was removed.
fn take_channel_recovery_targets(
    pending: &mut HashSet<ConversationId>,
    last_served: &mut Option<(ConversationId, usize)>,
    ready: impl Fn(&ConversationId) -> bool,
) -> Vec<(ConversationId, usize)> {
    let mut targets: Vec<_> = pending.iter().copied().filter(ready).collect();
    targets.sort_unstable_by_key(|id| *id.as_bytes());
    if let Some((last, _)) = last_served {
        let next = targets
            .iter()
            .position(|id| id.as_bytes() > last.as_bytes())
            .unwrap_or(0);
        targets.rotate_left(next);
    }
    targets.truncate(CHANNEL_RECOVERY_WAKE_BATCH);
    let mut selected = Vec::with_capacity(targets.len());
    for target in targets {
        // Advance once per lexical sweep, including a wrap inside a batch.
        // Advancing per batch aliases peer rotation when group/batch counts
        // share a divisor with the number of peers in a group.
        let cycle = last_served.as_ref().map_or(0, |(last, cycle)| {
            cycle.wrapping_add(usize::from(target.as_bytes() <= last.as_bytes()))
        });
        *last_served = Some((target, cycle));
        pending.remove(&target);
        selected.push((target, cycle));
    }
    selected
}

#[derive(Default)]
struct ChannelRecoveryBackoff {
    idle_rounds: u32,
}
impl ChannelRecoveryBackoff {
    fn reset(&mut self) {
        self.idle_rounds = 0;
    }
    fn next_delay(&mut self, jitter: u8) -> Duration {
        self.next_delay_capped(jitter, CHANNEL_RECOVERY_MAX_INTERVAL)
    }
    fn next_delay_capped(&mut self, jitter: u8, cap: Duration) -> Duration {
        let millis =
            CHANNEL_RECOVERY_INTERVAL.as_millis() as u64 * (1u64 << self.idle_rounds.min(7));
        self.idle_rounds = self.idle_rounds.saturating_add(1);
        Duration::from_millis(
            (millis + millis * u64::from(jitter) / 1024).min(cap.as_millis() as u64),
        )
    }
}
type ControlDevice = ([u8; 32], [u8; 32]);
#[derive(PartialEq, Eq)]
enum ControlRosterRoute {
    Member(
        crate::discovery::roster::SchedulingEndpoints,
        Option<String>,
        bool,
    ),
    // Endpoint changes affect the full digest, but do not introduce an office.
    Office(Option<String>, bool),
}

struct ChannelRouteInput {
    direct_changes: HashSet<ControlDevice>,
    digest: [u8; 32],
    metadata_epoch: u64,
    renewed: bool,
    offices_changed: bool,
    cache_change: ControlCacheChange,
    authority: (u64, u64),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ControlCacheChange {
    Scoped,
    OfficeRoute,
    SiblingPort,
    Sibling,
    Shared,
}

#[derive(Default)]
struct ControlRouteObservation {
    roster: HashMap<ControlDevice, ControlRosterRoute>,
    cached: Option<(u64, u64)>,
}

impl ControlRouteObservation {
    /// Read both suffixes under the same privacy guard. A gap or an identity
    /// that cannot be classified as an ordinary recipient requires full repair.
    fn observe_cache(
        &mut self,
        state: &super::privacy_runtime::PrivacyState,
        changed: &mut HashSet<ControlDevice>,
    ) -> ControlCacheChange {
        use super::privacy_routes::RouteChange;
        let proofs = state.proofs.changes();
        let routes = state.routes.changes();
        let now = (proofs.revision(), routes.revision());
        let Some((before_proofs, before_routes)) = self.cached.replace(now) else {
            return ControlCacheChange::Shared;
        };
        let (Some(proofs), Some(routes)) = (
            proofs.changes_since(before_proofs),
            routes.changes_since(before_routes),
        ) else {
            return ControlCacheChange::Shared;
        };
        let mut impact = ControlCacheChange::Scoped;
        for (device, change) in proofs.chain(routes) {
            // Consume display-only entries on this cursor. All other
            // observers retain the full committed directory revision.
            if *change == RouteChange::Display {
                continue;
            }
            let Some(proof) = state.proofs.by_id(&device.user_id()) else {
                return ControlCacheChange::Shared;
            };
            let (Some(cert), Some(own)) = (&proof.account_cert, &state.own.account_cert) else {
                return ControlCacheChange::Shared;
            };
            if proof.public() != *device || proof.tcp_port == 0 {
                return ControlCacheChange::Shared;
            }
            if cert.account_ed25519_pub == own.account_ed25519_pub {
                // Only a previously certified device changing its signed
                // port may use the endpoint cooldown. A new binding or IP
                // and a lost suffix always require broad recovery.
                if *change != RouteChange::Port {
                    return ControlCacheChange::Sibling;
                }
                impact = ControlCacheChange::SiblingPort;
                continue;
            }
            // A new office or role transition invalidates the suffix.
            // A known office can refresh its address or signed port alone.
            // Keep looking for a simultaneous member route.
            if proof.post_office {
                if impact == ControlCacheChange::Scoped {
                    impact = ControlCacheChange::OfficeRoute;
                }
                continue;
            }
            changed.insert((device.ed25519_pub, device.x25519_pub));
        }
        impact
    }
}

type ChannelRouteDeadlines = HashMap<([u8; 32], [u8; 32]), Option<Instant>>;

// Negative scheduling hints for one outstanding control sweep only. A clean
// direct turn and a complete post-office round are independent. Neither bit
// establishes delivery or authorizes the next attempt. The real sender still
// checks current membership, consent and routes.
pub(in crate::node) struct ControlReplayTargets {
    pub(in crate::node) history: super::opaque_relay::ControlHistoryBudget,
    pub(in crate::node) account: Option<Box<super::account_sync::AccountRelayTurn>>,
    members: Vec<PublicIdentity>,
    expires: tokio::time::Instant,
    direct: std::sync::atomic::AtomicU32,
    relay: std::sync::atomic::AtomicU32,
    first_relay: usize,
    attempted: std::sync::atomic::AtomicUsize,
    completed: std::sync::atomic::AtomicUsize,
}

impl ControlReplayTargets {
    const GROUPS: usize = 32;
    const DEVICES: usize = u32::BITS as usize;

    // New account attempts carry only the rotation. The journal owner can
    // additionally bind an interrupted suffix to one exact publication.
    pub(in crate::node) fn account_turn(
        history: &super::opaque_relay::ControlHistoryBudget,
        first_relay: usize,
    ) -> Self {
        Self {
            first_relay,
            ..Self::new(history, &[])
        }
    }

    pub(in crate::node) fn invalidate_account_suffix(&self) {
        if let Some(account) = &self.account {
            account.invalidate();
        }
    }

    pub(in crate::node) fn account_relay_start(&self) -> usize {
        self.first_relay
    }

    pub(in crate::node) fn completed_relays(&self) -> usize {
        self.completed.load(std::sync::atomic::Ordering::Relaxed)
    }

    pub(in crate::node) fn next_account_relay(&self) -> Option<usize> {
        use std::sync::atomic::Ordering::Relaxed;
        let attempted = self.attempted.load(Relaxed);
        // A sibling can exhaust the shared window between recipients. Resume
        // at the first unfinished one, even if it hasn't started yet. A route
        // failure still yields to its successor.
        (attempted != 0).then(|| {
            let advance = if self.history.refused_at().is_some() {
                self.completed.load(Relaxed)
            } else {
                attempted
            };
            self.first_relay.wrapping_add(advance)
        })
    }

    pub(in crate::node) fn new(
        history: &super::opaque_relay::ControlHistoryBudget,
        members: &[PublicIdentity],
    ) -> Self {
        Self {
            history: history.new_attempt(),
            account: None,
            members: if members.len() <= Self::DEVICES {
                members.to_vec()
            } else {
                Vec::new()
            },
            expires: tokio::time::Instant::now() + CHANNEL_RECOVERY_MAX_INTERVAL,
            direct: Default::default(),
            relay: Default::default(),
            first_relay: 0,
            attempted: Default::default(),
            completed: Default::default(),
        }
    }

    fn current(&self, members: &[PublicIdentity]) -> bool {
        !self.members.is_empty()
            && self.members == members
            && tokio::time::Instant::now() < self.expires
    }

    fn bit(&self, peer: &PublicIdentity) -> u32 {
        self.members
            .iter()
            .position(|m| m == peer)
            .map_or(0, |i| 1 << i)
    }

    fn direct_done(&self, peer: &PublicIdentity) -> bool {
        self.direct.load(std::sync::atomic::Ordering::Relaxed) & self.bit(peer) != 0
    }

    fn finish_direct(&self, peer: &PublicIdentity) {
        self.direct
            .fetch_or(self.bit(peer), std::sync::atomic::Ordering::Relaxed);
    }

    pub(in crate::node) fn order_relay_targets(&self, targets: &mut Vec<PublicIdentity>) {
        if !targets.is_empty() {
            let start = self.first_relay % targets.len();
            targets.rotate_left(start);
        }
        let done = self.relay.load(std::sync::atomic::Ordering::Relaxed);
        if done != 0 {
            targets.retain(|peer| done & self.bit(peer) == 0);
        }
    }

    pub(in crate::node) fn order_publication_targets(
        &self,
        node: &Node,
        group: ConversationId,
        confirm: Option<EventId>,
        targets: &mut Vec<PublicIdentity>,
    ) {
        let remaining = self
            .account
            .as_ref()
            .and_then(|turn| turn.remaining(node, group, confirm, targets));
        self.order_relay_targets(targets);
        if let Some(count) = remaining
            && count < targets.len()
        {
            use crate::storage::work_summary::{self, Activity};
            let skipped = targets.len() - count;
            targets.truncate(count);
            work_summary::activity_count(Activity::AccountRelayPrefixSkipped, skipped as u64);
        }
    }

    pub(in crate::node) fn start_relay(&self) {
        self.attempted
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }

    pub(in crate::node) fn finish_relay(&self, peer: &PublicIdentity) {
        self.relay
            .fetch_or(self.bit(peer), std::sync::atomic::Ordering::Relaxed);
        self.completed
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
struct PendingControl {
    first_relay: usize,
    limited_until: Option<tokio::time::Instant>,
    waiting_for_history: bool,
}

/// One finite replay sweep. These are scheduling cursors, never remote ACKs.
struct ChannelControlReplay {
    targets: HashMap<ConversationId, ControlReplayTargets>,
    history: super::opaque_relay::ControlHistoryBudget,
    active: bool,
    upper: Option<[u8; 32]>,
    after: Option<[u8; 32]>,
    pending_full: Option<FullReplay>,
    // Keep the rotation offset and retry conditions with each unfinished group.
    pending: BTreeMap<[u8; 32], PendingControl>,
    last_first_group: Option<[u8; 32]>,
    wrap_until: Option<[u8; 32]>,
    gave_priority: bool,
    retrying: bool,
    quiet: bool,
    // A notification about one group cannot postpone repair of other groups.
    full_at: Option<tokio::time::Instant>,
    selected_groups: BTreeSet<[u8; 32]>,
    // One shared retry for ordinary work. Carry the earliest skipped deadline
    // through a whole sweep, including pages after the rotation wraps.
    ordinary_at: Option<tokio::time::Instant>,
    earliest_retry: Option<tokio::time::Instant>,
    at: tokio::time::Instant,
    backoff: ChannelRecoveryBackoff,
    pending_progress: FanoutProgress,
}
impl ChannelControlReplay {
    fn new() -> Self {
        Self {
            targets: HashMap::new(),
            history: super::opaque_relay::ControlHistoryBudget::background(),
            active: false,
            upper: None,
            after: None,
            pending_full: None,
            pending: BTreeMap::new(),
            last_first_group: None,
            wrap_until: None,
            gave_priority: false,
            retrying: false,
            quiet: false,
            full_at: None,
            selected_groups: BTreeSet::new(),
            ordinary_at: None,
            earliest_retry: None,
            at: tokio::time::Instant::now(),
            backoff: ChannelRecoveryBackoff::default(),
            pending_progress: FanoutProgress::Complete,
        }
    }
    fn take_targets(
        &mut self,
        group: ConversationId,
        members: &[PublicIdentity],
    ) -> ControlReplayTargets {
        let mut targets = self
            .targets
            .remove(&group)
            .filter(|prior| {
                self.retrying && self.selected_groups.is_empty() && prior.current(members)
            })
            .unwrap_or_else(|| ControlReplayTargets::new(&self.history, members));
        targets.first_relay = self
            .pending
            .get(group.as_bytes())
            .map(|pending| pending.first_relay)
            .unwrap_or_default();
        *targets.attempted.get_mut() = 0;
        *targets.completed.get_mut() = 0;
        if targets.history.refused_at().is_some() {
            targets.history = self.history.new_attempt();
        }
        targets
    }

    fn record_progress(
        &mut self,
        group: ConversationId,
        targets: ControlReplayTargets,
        progress: FanoutProgress,
    ) {
        let limited_until = match progress {
            FanoutProgress::Complete => {
                self.pending.remove(group.as_bytes());
                return;
            }
            FanoutProgress::Limited => {
                Some(tokio::time::Instant::now() + CHANNEL_RECOVERY_QUIET_INTERVAL)
            }
            FanoutProgress::Deferred => targets.history.held_retry_at(),
            FanoutProgress::More => None,
        };
        let schedule = if let Some(at) = limited_until {
            // A known per-group deadline is independent of the shared
            // capacity release and must not spend a failure backoff step.
            self.keep_retry(at);
            FanoutProgress::Limited
        } else {
            progress
        };
        self.pending_progress = self.pending_progress.combine(schedule);
        let waiting_for_history =
            progress == FanoutProgress::Deferred && targets.history.waiting_for_history();
        let pending = self.retain_targets(group, targets);
        pending.limited_until = limited_until;
        pending.waiting_for_history = waiting_for_history;
    }

    fn retain_targets(
        &mut self,
        group: ConversationId,
        targets: ControlReplayTargets,
    ) -> &mut PendingControl {
        let pending = self.pending.entry(*group.as_bytes()).or_default();
        // Only the first unfinished relay turn gets a guaranteed position.
        // A later turn may already be out of budget. Advancing all cursors
        // together could repeatedly skip the same recipient on every wrap.
        if !self.gave_priority
            && self.selected_groups.is_empty()
            && targets.attempted.load(std::sync::atomic::Ordering::Relaxed) != 0
        {
            self.gave_priority = true;
            self.last_first_group = Some(*group.as_bytes());
            pending.first_relay = pending.first_relay.wrapping_add(1);
        }
        if self.targets.len() < ControlReplayTargets::GROUPS
            && !targets.members.is_empty()
            && tokio::time::Instant::now() < targets.expires
        {
            self.targets.insert(group, targets);
        }
        pending
    }

    fn keep_retry(&mut self, at: tokio::time::Instant) {
        self.earliest_retry = Some(self.earliest_retry.map_or(at, |old| old.min(at)));
    }

    fn ready(&mut self, group: ConversationId) -> bool {
        let Some(pending) = self.pending.get_mut(group.as_bytes()) else {
            return true;
        };
        // Fresh metadata, route and broad selections recheck even a limited
        // group. A failure during that recheck must own its new retry.
        if self.retrying && self.selected_groups.is_empty() {
            let mut wait = match pending.limited_until {
                Some(at) => (at > tokio::time::Instant::now()).then_some(at),
                None => self.ordinary_at,
            };
            // An earlier group in this sweep can spend the next window.
            // Recheck before metadata preparation only if history was the
            // sole interruption. Direct retries keep their own deadline.
            if pending.waiting_for_history {
                wait = wait.max(self.history.resume_at());
            }
            if let Some(at) = wait {
                self.keep_retry(at);
                return false;
            }
        }
        pending.limited_until = None;
        pending.waiting_for_history = false;
        true
    }

    fn start_sweep(&mut self, upper: Option<[u8; 32]>) {
        // Admit ordinary retries together, even if a limited group became due
        // first and its sweep runs across the ordinary deadline.
        if !self.retrying
            || self
                .ordinary_at
                .is_some_and(|at| at <= tokio::time::Instant::now())
        {
            self.ordinary_at = None;
        }
        self.upper = upper;
        self.gave_priority = false;
        self.after = self
            .last_first_group
            .filter(|last| self.selected_groups.is_empty() && upper.is_some_and(|end| *last < end));
        self.wrap_until = self.after;
        self.active = true;
    }

    fn more_in_sweep(&mut self, more: bool) -> bool {
        if more {
            return true;
        }
        if let Some(end) = self.wrap_until.take() {
            self.after = None;
            self.upper = Some(end);
            return true;
        }
        false
    }

    fn retry_page(&self, upper: [u8; 32]) -> (Vec<ConversationId>, bool) {
        use std::ops::Bound::{Excluded, Included, Unbounded};
        let bounds = (self.after.map_or(Unbounded, Excluded), Included(upper));
        fn page(mut ids: impl Iterator<Item = [u8; 32]>) -> (Vec<ConversationId>, bool) {
            let groups = ids.by_ref().take(32).map(ConversationId::new).collect();
            (groups, ids.next().is_some())
        }
        if self.selected_groups.is_empty() {
            page(self.pending.range(bounds).map(|(id, _)| *id))
        } else {
            page(self.selected_groups.range(bounds).copied())
        }
    }

    fn pending_delay(&mut self) -> Duration {
        if self.pending_progress == FanoutProgress::Deferred
            && let Some(at) = self.history.resume_at()
        {
            // Do not spend a failure step or wake just to be refused again.
            return at.saturating_duration_since(tokio::time::Instant::now());
        }
        match self.pending_progress {
            FanoutProgress::More => Duration::from_millis(500),
            FanoutProgress::Limited => CHANNEL_RECOVERY_QUIET_INTERVAL,
            _ => self.backoff.next_delay(0),
        }
    }
    fn next_retry(&mut self, previous: Option<tokio::time::Instant>) -> tokio::time::Instant {
        if let Some(at) = previous
            && self.pending_progress == FanoutProgress::Complete
        {
            return at;
        }
        let next = tokio::time::Instant::now() + self.pending_delay();
        if self.pending_progress != FanoutProgress::Limited {
            self.ordinary_at = Some(self.ordinary_at.map_or(next, |old| old.min(next)));
        }
        previous.map_or(next, |at| at.min(next))
    }
    fn preserve_full_deadline(&mut self, now: tokio::time::Instant) {
        if !self.active
            && let Some(full_at) = self.full_at
        {
            // Pending work introduced by a scoped wake may stay blocked.
            // It cannot hide a previously scheduled repair of other groups.
            self.at = self.at.min(full_at);
            if now >= full_at {
                self.invalidate(FullReplay::Repair);
            }
        }
    }
    fn invalidate(&mut self, reason: FullReplay) {
        // An in-flight sweep may see more changes across several pages.
        // Attribute the single follow-up to the first broad invalidation.
        self.pending_full.get_or_insert(reason);
        self.targets.clear();
        self.full_at = None;
        if !self.active {
            self.selected_groups.clear();
            self.earliest_retry = None;
            self.retrying = false;
            self.at = tokio::time::Instant::now();
            self.quiet = false;
        }
    }
}

const CONTROL_WAKE_GROUPS: usize = 32;
pub(super) const CHANNEL_CHANGE_CAPACITY: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ControlWake {
    Scoped,
    Full(FullReplay),
}

enum ControlRouteScope {
    Full(FullReplay),
    Groups(BTreeSet<[u8; 32]>),
}

impl ControlRouteScope {
    fn merge_into(self, ready: &mut BTreeSet<[u8; 32]>) -> ControlWake {
        match self {
            Self::Full(reason) => ControlWake::Full(reason),
            Self::Groups(groups) => {
                if ready.len() + groups.len() > CONTROL_WAKE_GROUPS
                    && ready.union(&groups).count() > CONTROL_WAKE_GROUPS
                {
                    return ControlWake::Full(FullReplay::Overflow);
                }
                ready.extend(groups);
                ControlWake::Scoped
            }
        }
    }
}

/// Keep deferred route changes separate from immediately eligible metadata.
#[derive(Default)]
struct ControlRosterWake {
    next: Option<tokio::time::Instant>,
    pending: Option<ControlRouteScope>,
}

impl ControlRosterWake {
    fn queue(&mut self, scope: ControlRouteScope) {
        match &mut self.pending {
            None => self.pending = Some(scope),
            Some(ControlRouteScope::Full(_)) => {}
            Some(ControlRouteScope::Groups(groups)) => {
                if let ControlWake::Full(reason) = scope.merge_into(groups) {
                    self.pending = Some(ControlRouteScope::Full(reason));
                }
            }
        }
    }

    fn release(
        &mut self,
        retrying: bool,
        now: tokio::time::Instant,
        ready: &mut BTreeSet<[u8; 32]>,
    ) -> ControlWake {
        if retrying && self.next.is_some_and(|next| next > now) {
            return ControlWake::Scoped;
        }
        let Some(scope) = self.pending.take() else {
            return ControlWake::Scoped;
        };
        self.next = retrying.then_some(now + CHANNEL_RECOVERY_MAX_INTERVAL);
        scope.merge_into(ready)
    }

    fn deadline(&self) -> Option<tokio::time::Instant> {
        self.next.filter(|_| self.pending.is_some())
    }
}

/// Independent retained inputs share the canonical recovery parent's task.
/// Remembered leases are scheduling evidence only, never dial authorization.
struct ChannelControlInputs {
    metadata: tokio::sync::broadcast::Receiver<ConversationId>,
    roster: tokio::sync::watch::Receiver<u64>,
    network: tokio::sync::watch::Receiver<u64>,
    availability: tokio::sync::watch::Receiver<u64>,
    maintenance: tokio::sync::watch::Receiver<u64>,
    roster_wake: ControlRosterWake,
    history: super::opaque_relay::ControlHistoryBudget,
    shared_refresh_at: Option<tokio::time::Instant>,
    // Eligibility alone never arms the timer. Retain at most one follow-up.
    next_shared_refresh: Option<tokio::time::Instant>,
    authority: (u64, u64),
    // Bounded by one replay page. Only the owning loop drains these IDs,
    // after an in-flight page has released its cursor and recipient snapshot.
    changed_groups: BTreeSet<[u8; 32]>,
    input: [u8; 32],
    deadlines: ChannelRouteDeadlines,
    direct: ControlRouteObservation,
}
impl ChannelControlInputs {
    fn new(node: &Node, history: super::opaque_relay::ControlHistoryBudget) -> Self {
        let metadata = node.subscribe_channel_changes();
        let roster = node.subscribe_roster_changes();
        let network = node.network_changes.subscribe();
        let availability = node.subscribe_sibling_availability();
        let maintenance = node.storage.database().subscribe_maintenance_changes();
        let mut deadlines = HashMap::new();
        let mut direct = ControlRouteObservation::default();
        let routes = node.channel_route_input(&mut deadlines, Some(&mut direct));
        Self {
            metadata,
            roster,
            network,
            availability,
            maintenance,
            roster_wake: ControlRosterWake::default(),
            history,
            shared_refresh_at: None,
            next_shared_refresh: None,
            authority: routes.authority,
            changed_groups: BTreeSet::new(),
            input: routes.digest,
            deadlines,
            direct,
        }
    }
    fn apply_changes(&mut self, replay: &mut ChannelControlReplay, wake: ControlWake) {
        if let ControlWake::Full(reason) = wake {
            self.roster_wake.pending = None;
            self.shared_refresh_at = None;
            self.changed_groups.clear();
            replay.invalidate(reason);
            return;
        }
        if replay.active || self.changed_groups.is_empty() {
            return;
        }
        // An already scheduled full cut covers all retained IDs. Keep an
        // existing pending retry's scope separate from unrelated quiet groups.
        let now = tokio::time::Instant::now();
        if replay.quiet {
            if replay.at <= now {
                self.changed_groups.clear();
                replay.invalidate(FullReplay::Repair);
                return;
            }
            replay.full_at = Some(replay.at);
        } else if replay.retrying {
            // A due retry goes first. Keep these IDs until that page retires.
            if replay.at <= now {
                return;
            }
            replay.keep_retry(replay.at);
        } else {
            self.changed_groups.clear();
            return;
        }
        for changed in &self.changed_groups {
            replay.targets.remove(&ConversationId::new(*changed));
        }
        replay.selected_groups = std::mem::take(&mut self.changed_groups);
        replay.retrying = true;
        replay.quiet = false;
        replay.at = now;
    }

    // Coalesce at most one broadcast buffer before starting a sweep. A
    // continuous producer cannot hold this owner or hide later changes.
    fn collect_metadata(&mut self, first: ConversationId) -> bool {
        use tokio::sync::broadcast::error::TryRecvError;
        for index in 0..CHANNEL_CHANGE_CAPACITY {
            let channel = if index == 0 {
                first
            } else {
                match self.metadata.try_recv() {
                    Ok(channel) => channel,
                    Err(TryRecvError::Lagged(_)) => return false,
                    Err(TryRecvError::Empty | TryRecvError::Closed) => break,
                }
            };
            if self.changed_groups.len() == CONTROL_WAKE_GROUPS
                && !self.changed_groups.contains(channel.as_bytes())
            {
                return false;
            }
            self.changed_groups.insert(*channel.as_bytes());
        }
        true
    }

    fn take_due_refresh(&mut self, now: tokio::time::Instant) -> bool {
        if self.shared_refresh_at.take_if(|at| *at <= now).is_none() {
            return false;
        }
        self.next_shared_refresh = Some(now + super::opaque_relay::ControlHistoryBudget::WINDOW);
        // The full cut covers the roster suffix collected before release.
        self.roster_wake.pending = None;
        true
    }

    async fn changed(&mut self, node: &Node, retrying: bool) -> Option<ControlWake> {
        use super::work_observation::reason;
        let roster_due = self
            .roster_wake
            .deadline()
            .into_iter()
            .chain(self.shared_refresh_at)
            .min();
        let mut scoped_metadata = false;
        let (force, cause, counter) = tokio::select! {
            _ = async {
                if let Some(at) = roster_due { tokio::time::sleep_until(at).await; }
                else { std::future::pending::<()>().await }
            } => {
                let now = tokio::time::Instant::now();
                if self.take_due_refresh(now) {
                    return Some(ControlWake::Full(FullReplay::Coalesced));
                }
                return Some(self.roster_wake.release(retrying, now, &mut self.changed_groups));
            },

            change = self.metadata.recv() => {
                scoped_metadata = match change {
                    Ok(channel) => self.collect_metadata(channel),
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => false,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => return None,
                };
                if !scoped_metadata {
                    // The upcoming full cut covers the entire backlog. Never
                    // discard a notification at the end of a running sweep.
                    self.metadata = self.metadata.resubscribe();
                }
                (true, "metadata", reason::REPLAY_METADATA_INPUT)
            },
            change = self.network.changed() => { change.ok()?; (true, "network", reason::REPLAY_NETWORK_INPUT) },
            change = self.roster.changed() => { change.ok()?; (false, "roster", reason::REPLAY_ROSTER_INPUT) },
            change = self.availability.changed() => { change.ok()?; (false, "availability", reason::REPLAY_AVAILABILITY_INPUT) },
            change = self.maintenance.changed() => { change.ok()?; (false, "maintenance", reason::REPLAY_MAINTENANCE_INPUT) },
        };
        let ChannelRouteInput {
            digest: input,
            renewed,
            offices_changed,
            cache_change,
            authority,
            direct_changes,
            ..
        } = node.channel_route_input(&mut self.deadlines, Some(&mut self.direct));
        let shared_cache_changed = cache_change != ControlCacheChange::Scoped;
        let authority_changed = std::mem::replace(&mut self.authority, authority) != authority;
        let mut global = renewed || shared_cache_changed || input != self.input;
        let route_changed = global || !direct_changes.is_empty();
        let changed = force || route_changed;
        if changed {
            node.observe_mailbox_work(counter, None);
            #[cfg(test)]
            node.trace_account_client(&node.identity.public(), || format!(
                "channel_control_input cause={cause} force={force} renewed={renewed} routes_changed={route_changed}",
            ));
        }
        #[cfg(not(test))]
        let _ = cause;
        self.input = input;
        // Limit broad preparation itself. A known office or sibling can
        // otherwise spend no history credits and wake all groups
        // on every notification. An authority change or recovery stays urgent.
        let refresh = !renewed && !offices_changed;
        if global
            && (matches!(
                counter,
                reason::REPLAY_ROSTER_INPUT | reason::REPLAY_MAINTENANCE_INPUT
            ) || (scoped_metadata && refresh))
            && !matches!(
                cache_change,
                ControlCacheChange::Shared | ControlCacheChange::Sibling
            )
            && !authority_changed
            && (refresh || direct_changes.is_empty())
        {
            use crate::storage::work_summary::{Activity, activity};
            let now = tokio::time::Instant::now();
            let cooling = self.next_shared_refresh.filter(|at| refresh && *at > now);
            if let Some(at) = self.history.resume_at().max(cooling) {
                self.shared_refresh_at = Some(self.shared_refresh_at.map_or(at, |old| old.min(at)));
                activity(Activity::ReplayPaced);
                if direct_changes.is_empty() {
                    return Some(ControlWake::Scoped);
                }
                // One watch edge can include an office refresh and a member
                // move. Retain the broad work above and scope the member now.
                // Unknown group membership still falls back to a full sweep.
                global = false;
            } else if refresh {
                self.next_shared_refresh =
                    Some(now + super::opaque_relay::ControlHistoryBudget::WINDOW);
            }
        }
        // Metadata stays immediately eligible even when it observes a direct
        // route change first. Only the route scope belongs to roster cooldown.
        if scoped_metadata && !global && direct_changes.is_empty() {
            return Some(ControlWake::Scoped);
        }
        // Network changes, lag and metadata overflow still force a full turn.
        let direct_only = (!force || scoped_metadata) && !global && !direct_changes.is_empty();
        // A shared cache invalidation is consumed here even if the roster
        // woke first. Its follow-up maintenance signal sees an empty suffix.
        if !changed {
            return Some(ControlWake::Scoped);
        }
        let reason = if counter == reason::REPLAY_NETWORK_INPUT {
            FullReplay::Network
        } else if authority_changed {
            FullReplay::Authority
        } else if force && !scoped_metadata {
            FullReplay::Metadata
        } else {
            match cache_change {
                ControlCacheChange::Shared => FullReplay::Directory,
                ControlCacheChange::Sibling | ControlCacheChange::SiblingPort => {
                    FullReplay::Sibling
                }
                _ => FullReplay::Office,
            }
        };
        // A simultaneous policy change must never borrow a roster cooldown.
        let roster_only =
            counter == reason::REPLAY_ROSTER_INPUT && !shared_cache_changed && !authority_changed;
        if roster_only || direct_only {
            let scope = if global {
                ControlRouteScope::Full(reason)
            } else {
                match node.direct_control_groups(&direct_changes) {
                    Ok(groups) if groups.is_empty() => return Some(ControlWake::Scoped),
                    Ok(groups) => ControlRouteScope::Groups(groups),
                    Err(cause) => ControlRouteScope::Full(cause),
                }
            };
            self.roster_wake.queue(scope);
            return Some(self.roster_wake.release(
                retrying,
                tokio::time::Instant::now(),
                &mut self.changed_groups,
            ));
        }
        // A full wake already includes the retained roster change.
        self.roster_wake.pending = None;
        Some(ControlWake::Full(reason))
    }
}

#[derive(Default)]
struct ChannelDistributionOutcome {
    deferred: bool,
    failed: bool,
    more: bool,
    limited: bool,
}

/// Completion belongs to the original journal owner across bounded turns.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::node) enum FanoutProgress {
    Complete,
    More,
    Limited,
    Deferred,
}

impl FanoutProgress {
    pub(in crate::node) fn observation_offset(self) -> usize {
        match self {
            Self::Complete => 0,
            Self::More => 1,
            Self::Limited => 2,
            Self::Deferred => 3,
        }
    }
    fn combine(self, other: Self) -> Self {
        match (self, other) {
            (Self::Deferred, _) | (_, Self::Deferred) => Self::Deferred,
            (Self::More, _) | (_, Self::More) => Self::More,
            (Self::Limited, _) | (_, Self::Limited) => Self::Limited,
            _ => Self::Complete,
        }
    }
}

impl ChannelDistributionOutcome {
    fn progress(&self) -> FanoutProgress {
        if self.deferred {
            FanoutProgress::Deferred
        } else if self.more {
            FanoutProgress::More
        } else if self.limited {
            FanoutProgress::Limited
        } else {
            FanoutProgress::Complete
        }
    }
}

#[derive(Debug)]
struct ChannelSyncTurn {
    bytes: u64,
    complete: bool,
    limited: bool,
}

const SMALL_CHANNEL_MEMBER_LIMIT: usize = 5;
const SMALL_CHANNEL_RELAY_GRACE: Duration = Duration::from_secs(2);
const LARGE_CHANNEL_INITIAL_FANOUT: usize = 2;
const CHANNEL_CONTROL_FANOUT_CONCURRENCY: usize = 4;
const CHANNEL_CUSTODY_SCAN_PER_TICK: usize = 128;
const CHANNEL_CUSTODY_RECHECK_INTERVAL: Duration = Duration::from_secs(60);
const CHANNEL_CUSTODY_QUIET_INTERVAL: Duration = Duration::from_secs(300);

enum CustodyProbe {
    Recheck,
    MissingSiblingReport,
}

#[derive(Default)]
struct CustodyRetryProgress {
    quiet_complete: bool,
    retry_after: Option<Duration>,
}

// One owner replaces the existing parallel retry position/cycle maps. Sweep
// qualification adds fixed scalar fields per existing channel cursor, not a new
// history- or channel-cardinality cache. Physical position survives invalidation.
#[derive(Default)]
struct CustodyRetryCursor {
    after: Option<(u64, EventId)>,
    cycle: usize,
    generation: u64,
    boundary: Option<(u64, EventId)>,
    wraps: u8,
    complete: bool,
    retry_at: Option<tokio::time::Instant>,
    backoff: ChannelRecoveryBackoff,
}
impl CustodyRetryCursor {
    fn restart_sweep(&mut self) {
        self.boundary = self.after;
        self.wraps = 0;
        self.complete = false;
    }

    // message_keys_after fills a page with two ordered ranges: keys after
    // the cursor, then keys from the beginning. Keep the original boundary
    // inclusive on the first wrap. A cold sweep or a second wrap (removed
    // boundary) has already visited the entire suffix. Only advance() commits
    // a position, so a failed peer lookup cannot skip an unchecked key.
    fn trim_to_sweep(&self, keys: &mut Vec<(u64, EventId)>) {
        let Some(after) = self.after else { return };
        let split = keys.partition_point(|key| *key > after);
        let end = match self.boundary {
            None => split,
            Some(boundary) if self.wraps == 0 => {
                split + keys[split..].partition_point(|key| *key <= boundary)
            }
            Some(boundary) => keys[..split].partition_point(|key| *key <= boundary),
        };
        keys.truncate(end);
    }

    fn advance(&mut self, key: (u64, EventId)) -> (usize, bool) {
        if self.after.is_some_and(|old| key <= old) {
            self.cycle = self.cycle.wrapping_add(1);
            self.wraps = self.wraps.saturating_add(1);
        }
        self.after = Some(key);
        let covered = self.wraps > 0
            && (self.boundary.is_none()
            || self.boundary.is_some_and(|boundary| key >= boundary)
            // A removed boundary can lie above every surviving key.
            || self.wraps > 1);
        (self.cycle, covered)
    }
}

/// Members in canonical order: sorted by `user_id` and de-duplicated. `ChannelMeta` encodes
/// the membership Vec positionally, and the same-epoch convergence tie-break in
/// `ChannelState::apply_meta` compares those encodings — so every node MUST order an
/// identical member SET identically, or two concurrent same-epoch membership changes could
/// encode differently and the tie-break would pick different winners on different nodes
/// (divergence). Canonicalizing at every construction site keeps the wire form deterministic.
fn canonical_members(mut members: Vec<PublicIdentity>) -> Vec<PublicIdentity> {
    members.sort_by_key(|m| m.user_id());
    members.dedup_by(|a, b| a.user_id() == b.user_id());
    members
}

// Poll the single relay publisher before the bounded direct batch can claim
// both live send slots. Keep both futures in the initiating scope so cancellation
// retires their sockets together and neither path inherits a detached retry.
async fn join_message_routes<T, R>(
    direct: impl std::future::Future<Output = T>,
    relay: impl std::future::Future<Output = R>,
) -> T {
    let (_, result) = tokio::join!(biased; Box::pin(relay), Box::pin(direct));
    result
}

fn prioritize_present_members(
    recipients: &mut [PublicIdentity],
    peers: &[PeerRecord],
    now: Instant,
) {
    // Presence affects order only. A cached dial route is not live evidence.
    recipients.sort_by_key(|member| {
        !peers
            .iter()
            .any(|peer| peer.public == *member && peer.presence_deadline(now).is_some())
    });
}

#[derive(Default)]
pub(super) struct LiveMailboxTurns(std::sync::Mutex<Vec<LiveMailboxTurn>>);

struct LiveMailboxTurn {
    channel: ConversationId,
    recipient: PublicIdentity,
    owner: std::sync::Weak<tokio::sync::Mutex<()>>,
}

impl LiveMailboxTurns {
    // A scheduling hint, never a prerequisite for sending. Contenders wait
    // before dialing so they cannot consume a socket or an upload lease.
    fn register(
        &self,
        channel: ConversationId,
        recipient: &PublicIdentity,
    ) -> Option<Arc<tokio::sync::Mutex<()>>> {
        const MAX_KEYS: usize = 32;
        const MAX_WAITERS: usize = 4;
        let mut turns = self.0.lock().expect("live mailbox turns");
        turns.retain(|turn| turn.owner.strong_count() != 0);
        if let Some(turn) = turns
            .iter_mut()
            .find(|turn| turn.channel == channel && turn.recipient == *recipient)
        {
            if let Some(owner) = turn.owner.upgrade() {
                return (Arc::strong_count(&owner) <= 1 + MAX_WAITERS).then_some(owner);
            }
            let owner = Arc::new(tokio::sync::Mutex::new(()));
            turn.owner = Arc::downgrade(&owner);
            return Some(owner);
        }
        if turns.len() >= MAX_KEYS {
            return None;
        }
        let owner = Arc::new(tokio::sync::Mutex::new(()));
        turns.push(LiveMailboxTurn {
            channel,
            recipient: recipient.clone(),
            owner: Arc::downgrade(&owner),
        });
        Some(owner)
    }

    async fn enter(
        &self,
        channel: ConversationId,
        recipient: &PublicIdentity,
    ) -> Option<tokio::sync::OwnedMutexGuard<()>> {
        let owner = self.register(channel, recipient)?;
        tokio::time::timeout(SMALL_CHANNEL_RELAY_GRACE, owner.lock_owned())
            .await
            .ok()
    }
}

async fn publish_small_group<F: std::future::Future<Output = ()>>(
    publications: impl Iterator<Item = F>,
) {
    let mut pending = futures_util::stream::FuturesUnordered::new();
    for publication in publications {
        if pending.len() == 2 {
            pending.next().await;
        } else if !pending.is_empty() {
            // Time out only the wait for a free lane. The first publication
            // stays owned by this send and keeps its original network deadline.
            let _ = tokio::time::timeout(SMALL_CHANNEL_RELAY_GRACE, pending.next()).await;
        }
        pending.push(publication);
    }
    while pending.next().await.is_some() {}
}

fn select_channel_targets(
    mut peers: Vec<PeerRecord>,
    member_count: usize,
    start: usize,
    fanout: usize,
) -> Vec<PeerRecord> {
    peers.sort_by_key(|peer| peer.public.user_id());
    if member_count <= SMALL_CHANNEL_MEMBER_LIMIT || peers.len() <= fanout {
        return peers;
    }
    let peer_count = peers.len();
    peers.rotate_left(start % peer_count);
    peers.truncate(fanout);
    peers
}

fn advance_custody_cursor(
    channel: ConversationId,
    key: (u64, EventId),
    after: &mut HashMap<ConversationId, (u64, EventId)>,
    cycles: &mut HashMap<ConversationId, usize>,
) -> usize {
    let previous = after.insert(channel, key);
    let cycle = cycles.entry(channel).or_default();
    if previous.is_some_and(|old| key <= old) {
        *cycle = cycle.wrapping_add(1);
    }
    *cycle
}

#[cfg(test)]
fn next_custody_retry_key(
    candidates: &mut impl Iterator<Item = (u64, EventId)>,
    channel: ConversationId,
    after: &mut HashMap<ConversationId, (u64, EventId)>,
    cycles: &mut HashMap<ConversationId, usize>,
) -> Option<(EventId, usize)> {
    let key = candidates.next()?;
    // Commit progress before an attempt: a failed sync cannot pin the next
    // tick to this message and starve later messages in the same batch.
    let cycle = advance_custody_cursor(channel, key, after, cycles);
    Some((key.1, cycle))
}

fn select_custody_peer(mut peers: Vec<PeerRecord>, cycle: usize) -> Option<PeerRecord> {
    peers.sort_unstable_by_key(|peer| peer.public.ed25519_pub);
    let len = peers.len();
    (len > 0).then(|| peers.swap_remove(cycle % len))
}

// Two competing work classes share the existing recovery slot. Advance peer
// rotation once per pair, so alternating classes cannot skip every other peer.
fn custody_retry_order(cycle: usize) -> (bool, usize) {
    (!cycle.is_multiple_of(2), cycle / 2)
}

/// Local bounded recovery observations. A successful peer exchange never proves
/// that offline members have no additional events.
#[derive(Debug, Clone, serde::Serialize)]
pub struct ChannelRecovery {
    pub phase: &'static str,
    pub checked_at: Option<u64>,
}

/// Only intrinsic signature results survive between rows in one bounded request.
/// Membership, document bindings and policy are always read by their owners.
#[derive(Hash, PartialEq, Eq)]
struct CustodyCertificateKey {
    account: [u8; 32],
    device: [u8; 32],
    signature: [u8; 64],
}

type ChannelCustodyRow = (Option<usize>, Option<usize>);
type ChannelCustodyCounts = Vec<ChannelCustodyRow>;

struct CustodyWitnesses {
    principals: HashSet<String>,
    unreadable: bool,
    post_offices: Option<usize>,
}

enum CustodyWitnessUse<'a> {
    Exact,
    MemberRepair(&'a mut RepairPeerPage),
}

type RepairWitnessBindings = HashMap<([u8; 32], u32), (PublicIdentity, Option<String>)>;

#[derive(Default)]
pub(in crate::node) struct CustodyCertificateVerifier {
    verified: HashMap<CustodyCertificateKey, bool>,
    // Only the background selector shares immutable bodies across rows of one page.
    pub(in crate::node) repair_bindings: Option<RepairWitnessBindings>,
}

impl CustodyCertificateVerifier {
    pub(in crate::node) fn verify(
        &mut self,
        node: &Node,
        holder: &PublicIdentity,
        certificate: &crate::identity::account::DeviceCertificate,
    ) -> bool {
        let key = CustodyCertificateKey {
            account: certificate.account_ed25519_pub,
            device: certificate.device_ed25519_pub,
            signature: certificate.signature,
        };
        if let Some(result) = self.verified.get(&key) {
            return *result;
        }
        #[cfg(test)]
        node.trace_account_client(holder, || "custody_holder_certificate_verify".into());
        #[cfg(not(test))]
        let _ = (node, holder);
        let result = certificate.verify();
        if self.verified.len() < 256 {
            self.verified.insert(key, result);
        }
        result
    }
}

impl Node {
    /// Historical membership belonging to an account other than the active one.
    pub fn channel_previous_account(
        &self,
        channel: ConversationId,
    ) -> Result<Option<String>, LogError> {
        let projection = self.account_group_projection(channel)?;
        let Some(state) = projection.state.as_ref() else {
            return Ok(None);
        };
        let public = self.identity.public();
        if projection.authority.current_event().is_none() || !state.members().contains(&public) {
            return Ok(None);
        }
        let Some(previous) = state.member_account_id(&public.user_id()) else {
            return Ok(None);
        };
        if previous == self.account_id() {
            return Ok(None);
        }
        // A current account grant or invitation may name another certified
        // device. Its account authority takes precedence over the old tuple.
        if projection
            .authority
            .account_grant(&self.account.public().ed25519_pub)
            .is_some()
        {
            return Ok(None);
        }
        Ok(Some(previous.to_owned()))
    }

    /// A historical device grant does not authorize a newly adopted account.
    pub(in crate::node) fn channel_identity_matches_account(&self, state: &ChannelState) -> bool {
        let public = self.identity.public();
        state.members().contains(&public)
            && (state.owner_account_id().is_none()
                || state.member_account_id(&public.user_id()) == Some(self.account_id().as_str()))
    }
    pub(in crate::node) fn channel_identity_is_current(
        &self,
        state: &ChannelState,
    ) -> Result<bool, LogError> {
        let current = self.account_group_projection(state.id())?;
        Ok(self.channel_identity_is_current_in(state, &current))
    }

    pub(in crate::node) fn channel_identity_is_current_in(
        &self,
        state: &ChannelState,
        current: &ChannelMembershipProjection,
    ) -> bool {
        if !state.is_accepted_member(&self.user_id())
            || !state.members().contains(&self.identity.public())
        {
            return false;
        }
        if current.authority.current_event().is_some() {
            current.authority.key_epoch() == Some(state.epoch())
                && current
                    .authority
                    .is_member(&self.identity.public(), &self.own_group_proof())
        } else {
            state.owner_account_id().is_none()
                && current.state.as_ref().is_some_and(|fresh| {
                    fresh.epoch() == state.epoch()
                        && fresh.members() == state.members()
                        && fresh.owner() == state.owner()
                        && fresh.is_accepted_member(&self.user_id())
                        && !fresh.is_dissolved()
                })
        }
    }

    pub(in crate::node) fn channel_identity_can_manage(
        &self,
        state: &ChannelState,
    ) -> Result<bool, LogError> {
        let current = self.account_group_projection(state.id())?;
        Ok(self.channel_identity_can_manage_in(state, &current))
    }

    fn channel_identity_can_manage_in(
        &self,
        state: &ChannelState,
        current: &ChannelMembershipProjection,
    ) -> bool {
        if !self.channel_identity_is_current_in(state, current) {
            return false;
        }
        if current.authority.current_event().is_some() {
            current
                .authority
                .can_admin(&self.identity.public(), &self.own_group_proof())
        } else {
            state.can_admin(&self.user_id())
        }
    }

    pub(in crate::node) fn project_channel_member_accounts(
        &self,
        members: &[PublicIdentity],
    ) -> (
        std::collections::BTreeSet<String>,
        std::collections::BTreeSet<String>,
    ) {
        let mut accounts = std::collections::BTreeSet::new();
        let mut unbound = std::collections::BTreeSet::new();
        for member in members {
            if self.device_is_post_office(member) {
                continue;
            }
            if let Some(account) = self.account_id_for_device(member) {
                accounts.insert(account);
            } else {
                unbound.insert(member.user_id());
            }
        }
        (accounts, unbound)
    }
    /// The same verified account projection feeds group summaries and presence.
    pub fn channel_member_account_sets(
        &self,
        channel: ConversationId,
    ) -> Result<
        (
            std::collections::BTreeSet<String>,
            std::collections::BTreeSet<String>,
        ),
        NodeError,
    > {
        let accepted_devices = |state: &ChannelState| {
            state
                .accepted_roster()
                .map(|(member, _)| member.clone())
                .collect::<Vec<_>>()
        };
        let members = {
            let book = self.channels.lock().expect("channels mutex not poisoned");
            if let Some(state) = book.state(&channel)
                && state.owner_account_id().is_some()
            {
                let accounts = state
                    .accepted_member_accounts()
                    .map(str::to_owned)
                    .collect();
                return Ok((accounts, std::collections::BTreeSet::new()));
            }
            book.state(&channel).map(accepted_devices)
        };
        let members = match members {
            Some(members) => members,
            None => self
                .account_group_projection(channel)?
                .state
                .as_ref()
                .map(accepted_devices)
                .unwrap_or_default(),
        };
        Ok(self.project_channel_member_accounts(&members))
    }

    /// Read validated controls independently of delayed plaintext persistence.
    fn channel_control_state(&self, channel: ConversationId) -> Result<ChannelState, NodeError> {
        let state = self
            .account_group_projection(channel)?
            .state
            .ok_or_else(|| NodeError::Channel(format!("unknown channel {channel:?}")))?;
        if state.is_dissolved() {
            return Err(NodeError::Channel("channel is dissolved".into()));
        }
        Ok(state)
    }

    /// Membership decisions use verified identity, not routing visibility grants.
    fn channel_member_account_id(&self, member: &PublicIdentity) -> Option<String> {
        if *member == self.identity.public() {
            return Some(self.account_id());
        }
        if let Some(account) = self
            .privacy
            .state
            .read()
            .expect("privacy lock not poisoned")
            .as_ref()
            .and_then(|state| state.proofs.account_for(member))
        {
            return Some(account);
        }
        self.roster
            .lock()
            .expect("roster mutex not poisoned")
            .historical_announcements()
            .into_iter()
            .find(|proof| proof.public() == *member && proof.valid_presence())
            .and_then(|proof| proof.account_id())
    }

    /// Bounded invalidations of accepted group information. After lag, consumers
    /// must reload their group inventory; messages do not emit metadata changes.
    pub fn subscribe_channel_changes(&self) -> tokio::sync::broadcast::Receiver<ConversationId> {
        self.channel_changes.subscribe()
    }

    pub(in crate::node) fn schedule_channel_recovery(&self, channel: ConversationId) {
        self.enqueue_channel_recovery(channel, None);
    }

    // A member-only continuation can only come from a child joined by
    // complete_channel_recovery_turn. The owner consumes its queue below.
    fn enqueue_channel_recovery(&self, channel: ConversationId, member: Option<PublicIdentity>) {
        let fresh_input = member.is_none();
        self.channel_recovery_pending
            .lock()
            .expect("recovery queue not poisoned")
            .enqueue(channel, member);
        if fresh_input {
            self.channel_recovery_notify.notify_one();
        }
    }

    pub fn channel_recovery(&self, channel: ConversationId) -> Option<ChannelRecovery> {
        let me = self.user_id();
        let book = self.channels.lock().expect("channels mutex not poisoned");
        let state = book.state(&channel)?;
        if !state.is_accepted_member(&me) || state.is_dissolved() || state.members().len() <= 1 {
            return None;
        }
        self.channel_recovery
            .lock()
            .expect("channel recovery lock not poisoned")
            .get(&channel)
            .cloned()
    }

    fn record_channel_recovery(&self, channel: ConversationId, phase: &'static str, checked: bool) {
        let mut observations = self
            .channel_recovery
            .lock()
            .expect("channel recovery lock not poisoned");
        let previous = observations.get(&channel).and_then(|item| item.checked_at);
        if observations.len() >= 4096 && !observations.contains_key(&channel) {
            let oldest = observations
                .iter()
                .min_by_key(|(id, item)| (item.checked_at.unwrap_or(0), *id.as_bytes()))
                .map(|(id, _)| *id);
            if let Some(oldest) = oldest {
                observations.remove(&oldest);
            }
        }
        observations.insert(
            channel,
            ChannelRecovery {
                phase,
                checked_at: if checked {
                    Some(now_millis())
                } else {
                    previous
                },
            },
        );
    }

    /// Pick one verified account sibling for an owner-signed channel invitation.
    /// Discovery and the durable route cache only expose account ids from verified
    /// device certificates; never infer account ownership from display names.
    pub(in crate::node) fn auto_enrollment_candidate(
        &self,
    ) -> Result<Option<(ConversationId, PublicIdentity)>, NodeError> {
        let me = self.user_id();
        let own_account = self.account_id();
        let mut peers = self.routing_peers();
        peers.retain(|peer| !peer.post_office && peer.account_id.is_some());
        peers.sort_unstable_by_key(|peer| peer.public.user_id());
        let by_device: HashMap<_, _> = peers
            .iter()
            .map(|peer| (peer.public.user_id(), peer))
            .collect();

        let book = self.channels.lock().expect("channels mutex not poisoned");
        let mut channel_ids = book.channel_ids();
        channel_ids.sort_unstable_by_key(|id| *id.as_bytes());
        for channel in channel_ids {
            let Some(state) = book.state(&channel) else {
                continue;
            };
            if state.owner() != me || state.is_dissolved() || state.owner_account_id().is_some() {
                continue;
            }
            let projection = self.account_group_projection(channel)?;
            let Some(root) = projection
                .accepted
                .iter()
                .find(|member| member.public == self.identity.public())
                .map(|member| member.membership_event)
            else {
                continue;
            };
            if !self
                .channel_migration
                .lock()
                .expect("channel migration lock")
                .permits(channel, root)
            {
                continue;
            }
            let accepted_accounts: HashSet<&str> = state
                .accepted_roster()
                .filter_map(|(member, id)| {
                    if id == me {
                        Some(own_account.as_str())
                    } else {
                        by_device
                            .get(&id)
                            .filter(|peer| peer.public == *member)
                            .and_then(|peer| peer.account_id.as_deref())
                    }
                })
                .collect();
            for peer in &peers {
                if peer
                    .account_id
                    .as_deref()
                    .is_some_and(|account| accepted_accounts.contains(account))
                    && !state.is_member(&peer.public.user_id())
                {
                    return Ok(Some((channel, peer.public.clone())));
                }
            }
        }
        Ok(None)
    }

    /// Persist an owner-signed invitation for one sibling per pass. The ordinary
    /// channel distribution and recovery paths deliver it to the new device.
    pub(in crate::node) async fn auto_enroll_one_channel_sibling(
        self: &Arc<Self>,
    ) -> Result<bool, NodeError> {
        // Candidate selection reads a published canonical membership cut. Local
        // control appended since the last turn must be prepared before an
        // idempotence check can distinguish "already enrolled" from stale data.
        let channels = self
            .run_channel_repair_turn(|node| {
                let me = node.user_id();
                let book = node.channels.lock().expect("channels mutex not poisoned");
                Ok(book
                    .channel_ids()
                    .into_iter()
                    .filter(|id| {
                        book.state(id).is_some_and(|state| {
                            state.owner() == me
                                && !state.is_dissolved()
                                && state.owner_account_id().is_none()
                        })
                    })
                    .collect::<Vec<_>>())
            })
            .await?;
        for channel in channels {
            self.await_channel_metadata_owned(channel).await?;
        }
        let candidate = self
            .run_channel_repair_turn(|node| Ok(node.auto_enrollment_candidate()))
            .await??;
        let Some((channel, device)) = candidate else {
            return Ok(false);
        };
        self.add_channel_member_checked_if(channel, device, true, |commit| commit())
            .await
    }

    /// An invitation may be accepted automatically only when an already accepted
    /// member is a certified sibling of this device's account. Ordinary invitations
    /// continue to require the user's explicit consent.
    pub(in crate::node) fn linked_invite_candidate(&self) -> Option<ConversationId> {
        let me = self.user_id();
        let account = self.account_id();
        let peers = self.linked_invite_peers();
        let book = self.channels.lock().expect("channels mutex not poisoned");
        let mut channels = book.channel_ids();
        channels.sort_unstable_by_key(|id| *id.as_bytes());
        channels.into_iter().find(|channel| {
            book.state(channel)
                .is_some_and(|state| Self::linked_invite_eligible(state, &peers, &me, &account))
        })
    }

    fn linked_invite_peers(&self) -> HashMap<String, PeerRecord> {
        self.routing_peers()
            .into_iter()
            .map(|peer| (peer.public.user_id(), peer))
            .collect()
    }

    fn linked_invite_eligible(
        state: &ChannelState,
        peers: &HashMap<String, PeerRecord>,
        me: &str,
        account: &str,
    ) -> bool {
        state.pending_invite()
            && !state.is_dissolved()
            && state.is_member(me)
            && state.accepted_roster().any(|(member, id)| {
                id != me
                    && peers.get(&id).is_some_and(|peer| {
                        peer.public == *member
                            && !peer.post_office
                            && peer.account_id.as_deref() == Some(account)
                    })
            })
    }

    pub(in crate::node) async fn auto_accept_one_linked_invite(
        self: &Arc<Self>,
    ) -> Result<bool, NodeError> {
        let Some(channel) = self.linked_invite_candidate() else {
            return Ok(false);
        };
        self.accept_channel_invite_inner(channel, true, |commit| commit())
            .await
    }

    /// Run bounded anti-entropy for every host that serves TCP, including CLI and SDK nodes.
    pub(in crate::node) async fn run_channel_recovery_loop(self: Arc<Self>, changes: Arc<Notify>) {
        let periodic = true;
        let maintenance = Arc::clone(&self).run_account_channel_maintenance_loop(periodic);
        Box::pin(self.run_channel_recovery_with_maintenance(changes, periodic, maintenance)).await;
    }

    fn channel_recovery_periodic_enabled(&self, periodic: bool) -> bool {
        // Tests may finish cold recovery before measuring notification-only work.
        // An explicitly disabled worker remains disabled throughout its lifetime.
        #[cfg(test)]
        {
            periodic
                && !self
                    .channel_recovery_periodic_disabled
                    .load(std::sync::atomic::Ordering::Relaxed)
        }
        #[cfg(not(test))]
        {
            periodic
        }
    }

    /// One parent owns all four futures; cancellation drops them without detached work.
    pub(super) async fn run_channel_recovery_with_maintenance(
        self: Arc<Self>,
        changes: Arc<Notify>,
        periodic: bool,
        maintenance: impl std::future::Future<Output = ()>,
    ) {
        use crate::storage::work_summary::DbOwner;
        let custody = Arc::clone(&self).run_channel_custody_recovery_loop(periodic);
        let controls = Arc::clone(&self).run_channel_control_recovery_loop(periodic);
        tokio::select! {
            _ = Box::pin(DbOwner::Control.scope(controls)) => {}
            _ = Box::pin(self.run_local_channel_recovery_loop(changes, periodic)) => {}
            _ = DbOwner::Maintenance.scope(maintenance) => {}
            _ = DbOwner::Custody.scope(custody) => {}
        }
    }

    async fn run_account_channel_maintenance_loop(self: Arc<Self>, periodic: bool) {
        let mut work = super::channel_account_maintenance::ChannelAccountMaintenance::default();
        // Reconcile the first wake immediately. Only a subsequent signal can
        // start a wait, so an idle owner schedules no extra timer.
        let mut followup_at = None;
        // These subscriptions do not consume the local recovery/roster Notify
        // permits. The existing maintenance state survives every local wake.
        let mut metadata = self.subscribe_channel_changes();
        let mut network = self.network_changes.subscribe();
        let mut ui = self.subscribe_ui_changes();
        let mut documents = self.account_document_updates.subscribe();
        let mut roster = self.subscribe_roster_changes();
        let mut availability = self.subscribe_sibling_availability();
        loop {
            let periodic_wake = tokio::select! {
                _ = tokio::time::sleep_until(tokio::time::Instant::from_std(work.deadline())),
                    if self.channel_recovery_periodic_enabled(periodic) => true,
                change = availability.changed() => { if change.is_err() { return; } false },
                change = ui.changed() => { if change.is_err() { return; } false },
                change = documents.changed() => { if change.is_err() { return; } false },
                change = roster.changed() => { if change.is_err() { return; } false },
                change = metadata.recv() => match change {
                    Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => false,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
                },
                change = network.changed() => {
                    if change.is_err() { return; }
                    false
                },
            };
            // The test policy can change while the selected timer is pending.
            if periodic_wake && !self.channel_recovery_periodic_enabled(periodic) {
                continue;
            }
            let timed = self.channel_recovery_periodic_enabled(periodic);
            if timed {
                // Spaced notifications can otherwise each reopen storage just
                // to discover the same revision. Keep the first pending wake
                // in this future and never postpone an existing repair.
                if !periodic_wake && let Some(at) = followup_at {
                    let due = tokio::time::Instant::from_std(work.deadline());
                    let until = due.min(at);
                    if until > tokio::time::Instant::now() {
                        tokio::time::sleep_until(until).await;
                    }
                }
                // Each signal requests the same current-state observation.
                // Only retire backlog before capturing inputs. Updates during
                // storage or network waits remain queued for the next turn.
                availability.mark_unchanged();
                ui.mark_unchanged();
                documents.mark_unchanged();
                roster.mark_unchanged();
                network.mark_unchanged();
                if !metadata.is_empty() {
                    metadata = metadata.resubscribe();
                }
            }
            #[cfg(test)]
            if periodic_wake {
                self.trace_account_client(&self.identity.public(), || {
                    "channel_recovery_maintenance_periodic_begin".into()
                });
            }
            #[cfg(test)]
            self.trace_account_client(&self.identity.public(), || {
                "channel_recovery_maintenance_begin".into()
            });
            self.maintain_account_channels_after_wake(&mut work, timed)
                .await;
            followup_at = (timed && !periodic_wake)
                .then(|| tokio::time::Instant::now() + Duration::from_millis(500));
            #[cfg(test)]
            self.trace_account_client(&self.identity.public(), || {
                "channel_recovery_maintenance_done".into()
            });
            tokio::task::yield_now().await;
        }
    }

    fn note_local_channel_recovery_input(&self) {
        self.note_channel_plaintext_recovery_input();
        self.note_group_metadata_recovery_input();
        self.note_join_history_recovery_input();
    }

    pub(in crate::node) async fn run_channel_repair_turn<T: Send + 'static>(
        self: &Arc<Self>,
        turn: impl FnOnce(&Self) -> Result<T, LogError> + Send + 'static,
    ) -> Result<T, LogError> {
        let retired = || LogError::AdmissionRejected("participant runtime retired".into());
        let capacity = self
            .runtime_work
            .local_repair_capacity()
            .await
            .ok_or_else(retired)?;
        let work = self.runtime_work.admit().ok_or_else(retired)?;
        let node = self.clone();
        match work
            .spawn_local_repair_blocking(capacity, move || turn(&node))
            .await
        {
            Ok(value) => value.into_inner(),
            Err(error) if error.is_panic() => std::panic::resume_unwind(error.into_panic()),
            Err(error) => Err(LogError::Io(std::io::Error::other(error))),
        }
    }

    async fn prepare_local_channel_recovery_owned(
        self: &Arc<Self>,
        input: bool,
    ) -> LocalRecoveryWork {
        self.run_channel_repair_turn(move |node| {
            if input {
                node.note_local_channel_recovery_input();
            }
            Ok(node.prepare_local_channel_recovery_turn())
        })
        .await
        .unwrap_or_else(|error| {
            log::warn!("channel local recovery deferred: {error}");
            LocalRecoveryWork {
                more: false,
                retry_after: Some(CHANNEL_RECOVERY_INTERVAL),
            }
        })
    }

    fn prepare_local_channel_recovery_turn(&self) -> LocalRecoveryWork {
        let work = match self.retry_channel_plaintext_turn() {
            Ok(work) => work,
            Err(error) => {
                log::warn!("channel work discovery deferred: {error}");
                #[cfg(test)]
                self.trace_account_client(&self.identity.public(), || {
                    "channel_recovery_local_failure".into()
                });
                LocalRecoveryWork {
                    more: false,
                    retry_after: Some(CHANNEL_RECOVERY_INTERVAL),
                }
            }
        };
        #[cfg(test)]
        self.trace_account_client(&self.identity.public(), || {
            "channel_recovery_plaintext_done".into()
        });
        work
    }

    /// Keep one remote turn and its leases alive while notified local work advances.
    /// The outer selection is inactive here, so this Notify has one consumer.
    async fn complete_channel_recovery_turn(
        self: &Arc<Self>,
        mut remote: std::pin::Pin<&mut impl std::future::Future<Output = LocalRecoveryWork>>,
    ) -> LocalRecoveryWork {
        let mut work = LocalRecoveryWork::default();
        let mut consumed_notification = false;
        let mut local: Option<futures_util::future::BoxFuture<'_, LocalRecoveryWork>> = None;
        let mut dirty = false;
        loop {
            tokio::select! {
                result = remote.as_mut() => { work.merge(result); break; },
                () = self.channel_recovery_notify.notified() => {
                    consumed_notification = true;
                    if local.is_none() {
                        local = Some(Box::pin(self.prepare_local_channel_recovery_owned(true)));
                    } else {
                        dirty = true;
                    }
                }
                result = async { local.as_mut().expect("active local turn").await }, if local.is_some() => {
                    work.merge(result);
                    local = if std::mem::take(&mut dirty) {
                        Some(Box::pin(self.prepare_local_channel_recovery_owned(true)))
                    } else {
                        None
                    };
                }
            }
        }
        // A local notification may also own a pending network target. Preserve
        // one outer turn without restarting the active exchange or adding a queue.
        if consumed_notification {
            self.channel_recovery_notify.notify_one();
        }
        work
    }

    // Independent subscriptions never consume the local recovery Notify permit.
    async fn run_channel_custody_recovery_loop(self: Arc<Self>, periodic: bool) {
        let mut metadata = self.subscribe_channel_changes();
        let mut network = self.network_changes.subscribe();
        let mut ui = self.subscribe_ui_changes();
        let mut documents = self.account_document_updates.subscribe();
        let mut roster = self.subscribe_roster_changes();
        let mut availability = self.subscribe_sibling_availability();
        let mut source = self.storage.database().subscribe_source_changes();
        let mut deadlines = ChannelRouteDeadlines::new();
        let mut last_hint = None;
        let mut custody_cursor = 0usize;
        let mut recheck_cursor = 0usize;
        let mut retry_cursors = HashMap::<ConversationId, CustodyRetryCursor>::new();
        let mut generation = 1u64;
        let mut recheck_after = HashMap::new();
        let mut recheck_cycle = HashMap::new();
        let mut input = None;
        let mut settled = false;
        let mut retry_at = tokio::time::Instant::now();
        let mut recheck_at = retry_at;
        loop {
            let mut roster_wake = false;
            {
                let timer = tokio::time::sleep_until(retry_at.min(recheck_at));
                tokio::pin!(timer);
                #[cfg(test)]
                let timer = std::future::poll_fn(|cx| {
                    use std::future::Future;
                    let polled = timer.as_mut().poll(cx);
                    if polled.is_pending() {
                        self.trace_account_client(&self.identity.public(), || {
                            "channel_recovery_custody_wait".into()
                        });
                    }
                    polled
                });
                tokio::select! {
                    _ = timer => {},
                    change = ui.changed() => { if change.is_err() { return; } },
                    change = source.changed() => { if change.is_err() { return; } },
                    change = documents.changed() => { if change.is_err() { return; } },
                    change = roster.changed() => { if change.is_err() { return; } roster_wake = true; },
                    change = network.changed() => { if change.is_err() { return; } input = None; },
                    change = availability.changed() => { if change.is_err() { return; } },
                    change = metadata.recv() => match change {
                        Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {},
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
                    },
                }
            }
            if !self.channel_recovery_periodic_enabled(periodic) {
                retry_at = tokio::time::Instant::now() + CHANNEL_RECOVERY_INTERVAL;
                recheck_at = retry_at;
                continue;
            }
            // Capture before awaiting storage. Concurrent changes retain their own
            // watch permits. A failed read cannot establish a reusable baseline.
            let routes = self.channel_route_input(&mut deadlines, None);
            let custody = self
                .channel_custody
                .lock()
                .expect("custody mutex")
                .revision();
            let paused = self.group_file_sharing_status().paused;
            let hint = (routes.digest, routes.metadata_epoch, custody, paused);
            if roster_wake
                && !routes.renewed
                && last_hint == Some(hint)
                && tokio::time::Instant::now() < retry_at.min(recheck_at)
            {
                #[cfg(test)]
                self.trace_account_client(&self.identity.public(), || {
                    "channel_recovery_custody_heartbeat".into()
                });
                tokio::task::yield_now().await;
                continue;
            }
            #[cfg(test)]
            self.trace_account_client(&self.identity.public(), || {
                "channel_recovery_custody_input_begin".into()
            });
            let observed = self
                .observe_channel_custody_revision()
                .await
                .ok()
                .map(|projection| (projection, routes.digest, custody, paused));
            last_hint = observed.map(|_| hint);
            #[cfg(test)]
            self.trace_account_client(&self.identity.public(), || {
                format!(
                    "channel_recovery_custody_input_done unchanged={}",
                    observed.is_some() && observed == input
                )
            });
            if observed.is_none()
                || routes.renewed
                || observed != input
                || (settled && tokio::time::Instant::now() >= retry_at)
            {
                generation = match generation.checked_add(1) {
                    Some(next) => next,
                    None => {
                        for state in retry_cursors.values_mut() {
                            state.generation = 0;
                        }
                        1
                    }
                };
                settled = false;
                retry_at = tokio::time::Instant::now();
            }
            if tokio::time::Instant::now() >= retry_at {
                #[cfg(test)]
                self.trace_account_client(&self.identity.public(), || {
                    "channel_recovery_custody_begin".into()
                });
                let mut progress = CustodyRetryProgress::default();
                if let Some((channel, event, peer)) = self
                    .retry_channel_custody_turn(
                        custody_cursor,
                        &mut retry_cursors,
                        generation,
                        &mut progress,
                    )
                    .await
                {
                    self.probe_channel_custody_peer(
                        channel,
                        event,
                        &peer,
                        CustodyProbe::MissingSiblingReport,
                    )
                    .await;
                }
                custody_cursor = custody_cursor.wrapping_add(1);
                // A captured pre-work input cannot acknowledge a concurrent or
                // self-produced update. Its retained subscription wakes the owner.
                input = observed;
                settled = input.is_some() && progress.quiet_complete;
                retry_at = tokio::time::Instant::now()
                    + if settled {
                        CHANNEL_CUSTODY_QUIET_INTERVAL
                    } else {
                        progress.retry_after.unwrap_or(CHANNEL_RECOVERY_INTERVAL)
                    };
                #[cfg(test)]
                self.trace_account_client(&self.identity.public(), || {
                    "channel_recovery_custody_done".into()
                });
            }
            if tokio::time::Instant::now() >= recheck_at {
                #[cfg(test)]
                self.trace_account_client(&self.identity.public(), || {
                    "channel_recovery_custody_recheck_begin".into()
                });
                self.recheck_one_channel_custody(
                    recheck_cursor,
                    &mut recheck_after,
                    &mut recheck_cycle,
                )
                .await;
                recheck_cursor = recheck_cursor.wrapping_add(1);
                recheck_at = tokio::time::Instant::now() + CHANNEL_CUSTODY_RECHECK_INTERVAL;
            }
            #[cfg(test)]
            self.trace_account_client(&self.identity.public(), || {
                "channel_recovery_custody_cycle_done".into()
            });
            tokio::task::yield_now().await;
        }
    }

    // Raw observations do not grant replay credit. Canonical routing facts,
    // actual availability and privacy changes do; each dial still authorizes now.
    // Inspect the existing book in bounded pages. No roster lock, database
    // access or async work here. Include invitees and retained departures,
    // whose recipient rules differ from joined-group history recovery.
    fn direct_control_groups(
        &self,
        devices: &HashSet<ControlDevice>,
    ) -> Result<BTreeSet<[u8; 32]>, FullReplay> {
        let mut groups = BTreeSet::new();
        // This runs inline with the replay future. If the book is busy or
        // too large to inspect inline, leave it to the normal paged owner.
        let Some(upper) = self
            .channels
            .try_lock()
            .map_err(|_| FullReplay::Busy)?
            .control_replay_upper()
        else {
            return Ok(groups);
        };
        let mut budget = CHANNEL_RECOVERY_QUEUE_LIMIT;
        let mut after = None;
        loop {
            let book = self.channels.try_lock().map_err(|_| FullReplay::Busy)?;
            let (page, last, more) = book.control_replay_page(after, upper);
            budget = budget.checked_sub(page.len()).ok_or(FullReplay::Overflow)?;
            for id in page {
                let Some(state) = book.state(&id) else {
                    continue;
                };
                budget = budget
                    .checked_sub(state.members().len())
                    .ok_or(FullReplay::Overflow)?;
                if state
                    .members()
                    .iter()
                    .any(|m| devices.contains(&(m.ed25519_pub, m.x25519_pub)))
                {
                    if groups.len() == CONTROL_WAKE_GROUPS {
                        return Err(FullReplay::Overflow);
                    }
                    groups.insert(*id.as_bytes());
                }
            }
            if !more {
                return Ok(groups);
            }
            after = last;
        }
    }

    fn channel_route_input(
        &self,
        deadlines: &mut ChannelRouteDeadlines,
        mut direct: Option<&mut ControlRouteObservation>,
    ) -> ChannelRouteInput {
        use sha2::{Digest, Sha256};
        let now = Instant::now();
        let mut current_deadlines = HashMap::new();
        let mut direct_changes = HashSet::new();
        let mut renewed = false;
        let roster = self.roster.lock().expect("roster mutex");
        let metadata_epoch = roster.metadata_epoch();
        let mut peers: Vec<_> = roster
            .peer_records()
            // Only control publication can target an office. The member
            // repair loop selects ordinary members and certified siblings.
            // Signed role and binding changes still invalidate its metadata.
            .filter(|peer| direct.is_some() || !peer.post_office)
            .map(|peer| {
                let endpoints = peer.scheduling_endpoints();
                let identity = (peer.public.ed25519_pub, peer.public.x25519_pub);
                let deadline = peer.scheduling_deadline(now);
                // Same rule as FanoutRoutes: refresh remembered leases without
                // granting ordinary heartbeats retry credit. An expired lease
                // followed by fresh evidence is a new availability edge even
                // when no intermediate observation saw the peer offline.
                let recovered = deadlines.get(&identity).is_some_and(|old| {
                    old.is_none_or(|at| at <= now) && deadline.is_some_and(|at| at > now)
                });
                if recovered {
                    if direct.is_some() && !peer.post_office {
                        direct_changes.insert(identity);
                    } else {
                        renewed = true;
                    }
                }
                current_deadlines.insert(identity, deadline);
                let online = deadline.is_some();
                (
                    peer.public.clone(),
                    peer.account_id.clone(),
                    peer.post_office,
                    endpoints,
                    online,
                )
            })
            .collect();
        drop(roster);
        // For controls only post offices are shared destinations. Ordinary
        // routes belong to exact recipients. Custody keeps its own route set.
        let mut offices_changed = false;
        if let Some(observation) = direct.as_deref_mut() {
            let previous = &mut observation.roster;
            let mut current = HashMap::with_capacity(peers.len());
            peers = peers
                .into_iter()
                .filter_map(|row| {
                    let id = (row.0.ed25519_pub, row.0.x25519_pub);
                    let prior = previous.remove(&id);
                    if row.2 {
                        let route = ControlRosterRoute::Office(row.1.clone(), row.4);
                        offices_changed |= prior.as_ref() != Some(&route);
                        current.insert(id, route);
                        return Some(row);
                    }
                    let route = ControlRosterRoute::Member(row.3, row.1, row.4);
                    if prior.as_ref() != Some(&route) {
                        direct_changes.insert(id);
                    }
                    current.insert(id, route);
                    None
                })
                .collect();
            for (device, prior) in previous.drain() {
                match prior {
                    ControlRosterRoute::Member(..) => {
                        direct_changes.insert(device);
                    }
                    ControlRosterRoute::Office(..) => offices_changed = true,
                }
            }
            *previous = current;
        }
        peers.sort_unstable_by_key(|peer| (peer.0.ed25519_pub, peer.0.x25519_pub));
        let members_only = direct.is_none();
        let mut cache_change = ControlCacheChange::Scoped;
        let custody_cache = self
            .privacy
            .state
            .read()
            .expect("privacy state")
            .as_ref()
            .and_then(|state| {
                if let Some(observation) = direct {
                    cache_change = observation.observe_cache(state, &mut direct_changes);
                    None
                } else {
                    Some((state.routes.scheduling_digest(), state.proofs.revision()))
                }
            });
        let authority = (
            self.privacy
                .generation
                .load(std::sync::atomic::Ordering::Acquire),
            self.sibling_availability_revision(),
        );
        // Custody dials members and siblings directly. A new introducing office
        // can affect control publication without changing a member listener.
        let bytes = if members_only {
            let members: Vec<_> = peers
                .into_iter()
                .map(|(public, account, _, routes, online)| {
                    (public, account, participant_addresses(&routes), online)
                })
                .collect();
            bincode::serialize(&(members, custody_cache, authority))
        } else {
            bincode::serialize(&(peers, authority))
        }
        .expect("routing scheduling input serializes");
        *deadlines = current_deadlines;
        ChannelRouteInput {
            direct_changes,
            digest: Sha256::digest(bytes).into(),
            metadata_epoch,
            renewed,
            offices_changed,
            cache_change,
            authority,
        }
    }

    async fn replay_channel_controls_turn(self: &Arc<Self>, replay: &mut ChannelControlReplay) {
        if !replay.active {
            use crate::storage::work_summary::{Activity, activity};
            if !replay.retrying {
                replay.targets.clear();
            } else {
                let now = tokio::time::Instant::now();
                replay.targets.retain(|_, prior| now < prior.expires);
            }
            // Count a sweep once. Its continuation pages have the same cause.
            if !replay.selected_groups.is_empty() {
                activity(Activity::ReplayScoped);
            } else if replay.retrying {
                activity(Activity::ReplayRetry);
            } else if replay.quiet {
                activity(Activity::ReplayQuiet);
            } else {
                replay
                    .pending_full
                    .take()
                    .unwrap_or(FullReplay::Startup)
                    .observe();
            }
            replay.pending_progress = FanoutProgress::Complete;
            let upper = if !replay.selected_groups.is_empty() {
                replay.selected_groups.last().copied()
            } else if replay.retrying {
                replay.pending.last_key_value().map(|(id, _)| *id)
            } else {
                self.channels
                    .lock()
                    .expect("channels mutex")
                    .control_replay_upper()
            };
            replay.start_sweep(upper);
        }
        let (page, mut more) = replay
            .upper
            .map(|upper| {
                if replay.retrying {
                    replay.retry_page(upper)
                } else {
                    let (page, _, more) = self
                        .channels
                        .lock()
                        .expect("channels mutex")
                        .control_replay_page(replay.after, upper);
                    (page, more)
                }
            })
            .unwrap_or_default();
        #[cfg(test)]
        self.trace_account_client(&self.identity.public(), || {
            format!("channel_control_retry_selected count={}", page.len())
        });
        let mut after = replay.after;
        let page_len = page.len();
        for (offset, channel) in page.into_iter().enumerate() {
            after = Some(*channel.as_bytes());
            // Visit at most one page of IDs and advance past cooling groups
            // before reading channel state or preparing any metadata.
            if !replay.ready(channel) {
                continue;
            }
            // Do not retain a recipient/authority view while preparation awaits.
            if self
                .channels
                .lock()
                .expect("channels mutex")
                .pending_control_state(channel, &self.user_id())
                .is_none()
            {
                replay.pending.remove(channel.as_bytes());
                replay.targets.remove(&channel);
                continue;
            }
            // One preparation/distribution per owner turn. Unvisited book rows
            // stay behind this cursor, so other local/remote lanes get a turn.
            more |= offset + 1 < page_len;
            if let Err(error) = self.await_channel_metadata_owned(channel).await {
                log::warn!("channel replay preparation deferred: {error}");
                replay.pending.entry(*channel.as_bytes()).or_default();
                replay.pending_progress = FanoutProgress::Deferred;
                break;
            }
            let members = self
                .channels
                .lock()
                .expect("channels mutex")
                .pending_control_members(channel, &self.user_id());
            if let Some(members) = members {
                if self.sessions.group_repair_busy() {
                    replay.pending.entry(*channel.as_bytes()).or_default();
                    replay.pending_progress = FanoutProgress::Deferred;
                    break;
                }
                self.observe_distribution_origin(std::panic::Location::caller(), false);
                let targets = replay.take_targets(channel, &members);
                let outcome = self
                    .distribute_channel_targets_outcome(
                        channel,
                        &members,
                        None,
                        true,
                        None,
                        Some(&targets),
                    )
                    .await;
                let progress = if outcome.failed {
                    FanoutProgress::Deferred
                } else {
                    outcome.progress()
                };
                self.observe_mailbox_work(
                    super::work_observation::reason::FANOUT_REPLAY_COMPLETE
                        + progress.observation_offset(),
                    None,
                );
                replay.record_progress(channel, targets, progress);
                #[cfg(test)]
                self.trace_account_client(&self.identity.public(), || {
                    format!("channel_control_retry_distributed {channel:?}")
                });
            } else {
                replay.targets.remove(&channel);
                replay.pending.remove(channel.as_bytes());
            }
            break;
        }
        replay.after = after;
        if replay.more_in_sweep(more) {
            replay.at = tokio::time::Instant::now();
            return;
        }
        replay.active = false;
        replay.selected_groups.clear();
        let previous_retry = replay.earliest_retry.take();
        if replay.pending_full.is_some() {
            // Do not acknowledge a notification received during the captured cut.
            replay.retrying = false;
            replay.at = tokio::time::Instant::now();
            replay.quiet = false;
        } else if !replay.pending.is_empty() {
            replay.retrying = true;
            replay.at = replay.next_retry(previous_retry);
            replay.quiet = false;
        } else {
            replay.retrying = false;
            replay.ordinary_at = None;
            replay.backoff.reset();
            replay.at = replay
                .full_at
                .take()
                .unwrap_or_else(|| tokio::time::Instant::now() + CHANNEL_RECOVERY_QUIET_INTERVAL);
            replay.quiet = true;
        }
        #[cfg(test)]
        self.trace_account_client(&self.identity.public(), || {
            "channel_control_retry_complete".into()
        });
    }

    async fn run_channel_control_recovery_loop(self: Arc<Self>, periodic: bool) {
        let mut replay = ChannelControlReplay::new();
        let mut inputs = ChannelControlInputs::new(&self, replay.history.clone());
        loop {
            // A pending retry can become due at the same instant. Select the
            // full cut once before starting either sweep.
            if inputs.take_due_refresh(tokio::time::Instant::now()) {
                inputs.apply_changes(&mut replay, ControlWake::Full(FullReplay::Coalesced));
            }
            if self.channel_recovery_periodic_enabled(periodic) {
                replay.preserve_full_deadline(tokio::time::Instant::now());
            }
            let retrying = !replay.pending.is_empty();
            if tokio::time::Instant::now() >= replay.at
                && (!replay.quiet || self.channel_recovery_periodic_enabled(periodic))
            {
                let mut dirty = ControlWake::Scoped;
                {
                    let step = self.replay_channel_controls_turn(&mut replay);
                    tokio::pin!(step);
                    loop {
                        tokio::select! {
                            () = &mut step => break,
                            changed = inputs.changed(&self, retrying) => match changed {
                                Some(changed) => if dirty == ControlWake::Scoped { dirty = changed; },
                                None => return,
                            },
                        }
                    }
                }
                // Inputs are captured before/while work, never acknowledged by
                // its completion. Preserve one follow-up without restarting I/O.
                inputs.apply_changes(&mut replay, dirty);
                tokio::task::yield_now().await;
            } else {
                let wait = async {
                    tokio::select! {
                    _ = tokio::time::sleep_until(replay.at),
                        if !replay.quiet || self.channel_recovery_periodic_enabled(periodic) => {},
                    changed = inputs.changed(&self, retrying) => return changed,
                    }
                    Some(ControlWake::Scoped)
                };
                #[cfg(not(test))]
                let changed = wait.await;
                #[cfg(test)]
                let changed = {
                    let quiet = replay.quiet && !replay.active && replay.pending.is_empty();
                    tokio::pin!(wait);
                    let mut observed = false;
                    std::future::poll_fn(|cx| {
                        let result = std::future::Future::poll(wait.as_mut(), cx);
                        if quiet
                            && result.is_pending()
                            && tokio::task::coop::has_budget_remaining()
                            && !observed
                        {
                            observed = true;
                            self.trace_account_client(&self.identity.public(), || {
                                "channel_control_retry_idle_wait".into()
                            });
                        }
                        result
                    })
                    .await
                };
                #[cfg(test)]
                self.trace_account_client(&self.identity.public(), || {
                    "channel_control_retry_wait_resumed".into()
                });
                match changed {
                    Some(wake) => inputs.apply_changes(&mut replay, wake),
                    None => return,
                }
            }
        }
    }

    async fn run_local_channel_recovery_loop(
        self: Arc<Self>,
        changes: Arc<Notify>,
        periodic: bool,
    ) {
        use crate::storage::work_summary::DbOwner;
        let mut cursor = 0usize;
        let mut last_target = None;
        let mut fallback_remaining = 0usize;
        let mut failed_groups: HashMap<ConversationId, ChannelRetry> = HashMap::new();
        let mut sweep_groups = Vec::new();
        let mut retry_cursor = 0usize;
        let mut retry_sweep = false;
        let mut sweep = RecoverySweep::default();
        let mut fallback_resweep = false;
        let mut fallback_retry = false;
        let node = &self;
        let mut metadata = self.subscribe_channel_changes();
        let mut network = self.network_changes.subscribe();
        let mut backoff = ChannelRecoveryBackoff::default();
        let mut fallback_at = tokio::time::Instant::now();
        let mut full_repair_at = fallback_at;
        let mut local_at = Some(fallback_at);
        let mut local_continuation = false;
        let mut local_retry_at: Option<Instant> = None;
        let mut membership_needed = true;
        let mut history_retry_at = None;
        let mut metadata_retry_at = None;
        let mut metadata_refresh_pending = false;
        let mut membership_retry_at = None;
        loop {
            let mut discovered = false;
            let mut roster_wake = false;
            let mut input = true;
            let mut first_change = None;
            // Share the exact wait between production and the test observer.
            // A Pending poll certifies that retained inputs have been consumed;
            // a lane's mid-turn completion cannot establish that boundary.
            macro_rules! wait_for_input {
                () => {
                    async {
                        tokio::select! {
                            _ = changes.notified() => {
                                roster_wake = true;
                                input = false;
                            },
                            _ = network.changed() => { discovered = true; },
                            _ = self.channel_recovery_notify.notified() => {},
                            change = metadata.recv() => match change {
                                Ok(channel) => first_change = Some(channel),
                                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => discovered = true,
                                Err(tokio::sync::broadcast::error::RecvError::Closed) => return false,
                            },
                            _ = tokio::time::sleep_until(local_at.unwrap_or_else(tokio::time::Instant::now)), if local_at.is_some() => { input = !local_continuation; },
                            _ = tokio::time::sleep_until(fallback_at), if self.channel_recovery_periodic_enabled(periodic) => { input = false; },
                        }
                        true
                    }
                };
            }
            #[cfg(not(test))]
            if !wait_for_input!().await {
                return;
            }
            #[cfg(test)]
            {
                let quiet = local_at.is_none()
                    && !fallback_retry
                    && self.channel_recovery_pending.lock().unwrap().is_empty();
                let wait = wait_for_input!();
                tokio::pin!(wait);
                let mut observed = false;
                let open = std::future::poll_fn(|cx| {
                    let result = std::future::Future::poll(wait.as_mut(), cx);
                    // Cooperative budget exhaustion can also return Pending
                    // while an input is ready. Only observe an actual idle wait.
                    if result.is_pending() && tokio::task::coop::has_budget_remaining() && !observed
                    {
                        observed = true;
                        self.trace_account_client(&self.identity.public(), || {
                            "channel_recovery_local_wait".into()
                        });
                        self.trace_account_client(&self.identity.public(), || {
                            format!("channel_recovery_local_wait_state continuation={local_continuation} retry_ms={:?} fallback_retry={fallback_retry}",
                                local_at.map(|at| at.saturating_duration_since(tokio::time::Instant::now()).as_millis()))
                        });
                        if quiet {
                            self.trace_account_client(&self.identity.public(), || {
                                "channel_recovery_local_idle_wait".into()
                            });
                        }
                    }
                    result
                })
                .await;
                if !open {
                    return;
                }
            }
            // This owner is already awake. Queue the group directly so the
            // remote phase cannot consume a self-issued permit as a new input.
            // A continuation may have won select before metadata arrived.
            for _ in 0..CHANNEL_CHANGE_CAPACITY {
                let channel = match first_change.take().map_or_else(|| metadata.try_recv(), Ok) {
                    Ok(channel) => channel,
                    Err(tokio::sync::broadcast::error::TryRecvError::Lagged(_)) => {
                        input = true;
                        discovered = true;
                        break;
                    }
                    Err(_) => break,
                };
                input = true;
                let mut pending = self
                    .channel_recovery_pending
                    .lock()
                    .expect("recovery queue not poisoned");
                pending.enqueue(channel, None);
                // A full queue can drop the targeted wake. Keep the full sweep
                // requested even if a later channel fits in the same turn.
                if !pending.groups.contains(&channel) {
                    discovered = true;
                }
            }
            if roster_wake && self.channel_recovery_periodic_enabled(periodic) {
                let peers = self
                    .roster
                    .lock()
                    .expect("roster mutex")
                    .take_channel_routes();
                // A fresh full sweep already admits all these members. A sweep
                // in progress may have passed their group, so retain the hint.
                if !peers.is_empty()
                    && !discovered
                    && (fallback_remaining != 0 || tokio::time::Instant::now() < full_repair_at)
                {
                    let scoped = self
                        .run_channel_repair_turn(move |node| {
                            Ok(node.queue_channel_route_repairs(peers))
                        })
                        .await;
                    // Capacity overflow or a failed worker keeps full repair.
                    discovered = !matches!(scoped, Ok(true));
                }
            }
            // Check both deadlines together. A timer that becomes due
            // during local work must not silently promote a member retry into
            // a full sweep without also checking the local owners.
            let now = tokio::time::Instant::now();
            let fallback_due = self.channel_recovery_periodic_enabled(periodic)
                && (discovered || now >= fallback_at);
            let full_due = discovered || now >= full_repair_at;
            if discovered || local_retry_at.is_some_and(|at| at <= now.into_std()) {
                input = true;
            }
            if !input && fallback_due && fallback_remaining == 0 {
                // A Group failure can include local repair errors. A members-only
                // sweep still reconciles each failed group before dialing.
                input = full_due
                    || failed_groups
                        .values()
                        .any(|retry| matches!(retry, ChannelRetry::Group));
            }
            // Even a withdrawal can reveal a sibling route. Recheck invitations
            // without invalidating settled local scans for a roster change alone.
            if input || roster_wake {
                membership_needed = true;
                membership_retry_at = None;
            }
            if input {
                history_retry_at = None;
                metadata_retry_at = None;
            }
            let mut work = self.prepare_local_channel_recovery_owned(input).await;
            let remote = async {
                let mut result = LocalRecoveryWork::default();
                let mut failure_delay = None;
                if history_retry_at.is_none_or(|at| tokio::time::Instant::now() >= at) {
                    history_retry_at = None;
                    match self
                        .run_channel_repair_turn(|node| Ok(node.retry_join_history_owned()))
                        .await
                        .map_err(NodeError::from)
                        .and_then(|result| result)
                    {
                        Ok((channels, more)) => {
                            result.more |= more;
                            for channel in channels {
                                let members = self.channel_members(channel);
                                self.distribute_channel(channel, &members).await;
                            }
                        }
                        Err(error) => {
                            log::warn!("channel history recovery deferred: {error}");
                            history_retry_at =
                                Some(tokio::time::Instant::now() + CHANNEL_RECOVERY_INTERVAL);
                        }
                    }
                }
                #[cfg(test)]
                self.trace_account_client(&self.identity.public(), || {
                    "channel_recovery_join_history_done".into()
                });
                if metadata_retry_at.is_none_or(|at| tokio::time::Instant::now() >= at) {
                    metadata_retry_at = None;
                    match self
                        .run_channel_repair_turn(|node| Ok(node.retry_group_metadata_turn()))
                        .await
                        .map_err(NodeError::from)
                        .and_then(|result| result)
                    {
                        Ok((channels, more)) => {
                            // A partial recovery still owes the consumer a
                            // refresh. It must not fabricate a due retry that
                            // invalidates the scan on every subsequent page.
                            if !more && std::mem::take(&mut metadata_refresh_pending) {
                                self.note_ui_change();
                            }
                            result.more |= more;
                            for channel in channels {
                                let members = self.channel_members(channel);
                                self.distribute_channel(channel, &members).await;
                            }
                        }
                        Err(error) => {
                            log::warn!("channel metadata recovery deferred: {error}");
                            #[cfg(test)]
                            self.trace_account_client(&self.identity.public(), || {
                                "channel_recovery_metadata_failed".into()
                            });
                            metadata_refresh_pending = true;
                            metadata_retry_at =
                                Some(tokio::time::Instant::now() + CHANNEL_RECOVERY_INTERVAL);
                        }
                    }
                }
                #[cfg(test)]
                self.trace_account_client(&self.identity.public(), || {
                    "channel_recovery_group_metadata_done".into()
                });
                if membership_needed
                    && membership_retry_at.is_none_or(|at| tokio::time::Instant::now() >= at)
                {
                    membership_needed = false;
                    membership_retry_at = None;
                    for (name, outcome) in [
                        ("invitation", self.auto_enroll_one_channel_sibling().await),
                        ("acceptance", self.auto_accept_one_linked_invite().await),
                    ] {
                        match outcome {
                            Ok(changed) => {
                                result.more |= changed;
                                membership_needed |= changed;
                            }
                            Err(error) => {
                                log::warn!("linked channel {name} failed; will retry: {error}");
                                membership_retry_at =
                                    Some(tokio::time::Instant::now() + CHANNEL_RECOVERY_INTERVAL);
                                membership_needed = true;
                            }
                        }
                    }
                    #[cfg(test)]
                    self.trace_account_client(&self.identity.public(), || {
                        "channel_recovery_membership_entered".into()
                    });
                }
                #[cfg(test)]
                self.trace_account_client(&self.identity.public(), || {
                    "channel_recovery_membership_done".into()
                });
                let targets = {
                    let mut pending = self
                        .channel_recovery_pending
                        .lock()
                        .expect("recovery queue not poisoned");
                    pending.take(&mut last_target)
                };
                // Targeted queue activity does not make a failed broad repair
                // healthy. Only a broad invalidation or a clean sweep resets it.
                if discovered {
                    backoff.reset();
                }
                #[cfg(test)]
                self.trace_account_client(&self.identity.public(), || {
                    format!("channel_recovery_targets_begin count={}", targets.len())
                });
                let mut targeted: Option<RecoverySweep> = None;
                let mut attempts = stream::iter(targets)
                    .map(|(channel, cycle, scope, reconcile)| async move {
                        (
                            channel,
                            DbOwner::Target
                                .scope(node.pull_channel_from_members(
                                    channel,
                                    cycle,
                                    reconcile,
                                    Some(&scope),
                                ))
                                .await,
                        )
                    })
                    .buffer_unordered(CHANNEL_RECOVERY_GROUP_CONCURRENCY);
                while let Some((channel, failed)) = attempts.next().await {
                    if let Some(retry) = failed {
                        targeted.get_or_insert_default().observe(&retry);
                        if self.channel_recovery_periodic_enabled(periodic) {
                            match failed_groups.entry(channel) {
                                std::collections::hash_map::Entry::Vacant(entry) => {
                                    entry.insert(retry);
                                }
                                std::collections::hash_map::Entry::Occupied(mut entry) => {
                                    entry.get_mut().merge(retry)
                                }
                            }
                        }
                    }
                }
                #[cfg(test)]
                self.trace_account_client(&self.identity.public(), || {
                    "channel_recovery_targets_done".into()
                });
                // Notification-only tests exclude discovery-triggered repair as well.
                if fallback_due {
                    #[cfg(test)]
                    self.trace_account_client(&self.identity.public(), || {
                        "channel_recovery_fallback_begin".into()
                    });

                    if discovered {
                        full_repair_at = tokio::time::Instant::now();
                        fallback_resweep |= fallback_remaining != 0;
                    }
                    if fallback_remaining == 0 {
                        sweep = RecoverySweep::default();
                        retry_sweep = !full_due;
                        if retry_sweep {
                            sweep_groups.extend(failed_groups.keys().copied());
                            sweep_groups.sort_unstable_by_key(|id: &ConversationId| *id.as_bytes());
                        } else {
                            // Startup may select the timer before a retained roster
                            // permit. The new full cut subsumes those older hints.
                            self.roster
                                .lock()
                                .expect("roster mutex")
                                .take_channel_routes();
                            sweep_groups = self.joined_channels_for_recovery();
                            failed_groups.retain(|id, _| {
                                sweep_groups
                                    .binary_search_by_key(id.as_bytes(), |id| *id.as_bytes())
                                    .is_ok()
                            });
                        }
                        fallback_remaining = sweep_groups.len();
                    }
                    let batch = fallback_remaining.min(CHANNEL_RECOVERY_WAKE_BATCH);
                    fallback_remaining -= batch;
                    // Early retries do not advance the quiet sweep's peer rotation.
                    let batch_cursor = if retry_sweep {
                        &mut retry_cursor
                    } else {
                        &mut cursor
                    };
                    let start = *batch_cursor;
                    *batch_cursor = start.wrapping_add(batch);
                    let targets = (start..start.saturating_add(batch)).map(|index| {
                        (
                            sweep_groups[index % sweep_groups.len()],
                            index / sweep_groups.len(),
                        )
                    });
                    let targets: Vec<_> = targets
                        .map(|(channel, cycle)| {
                            let retry = if retry_sweep {
                                failed_groups.remove(&channel)
                            } else {
                                None
                            };
                            (channel, cycle, retry)
                        })
                        .collect();
                    let owner = if retry_sweep {
                        DbOwner::Retry
                    } else {
                        DbOwner::Sweep
                    };
                    let mut pulls = stream::iter(targets)
                        .map(|(channel, cycle, retry)| async move {
                            (
                                channel,
                                owner
                                    .scope(node.pull_channel_from_members(
                                        channel,
                                        cycle,
                                        true,
                                        retry.as_ref(),
                                    ))
                                    .await,
                            )
                        })
                        .buffer_unordered(CHANNEL_RECOVERY_GROUP_CONCURRENCY);
                    while let Some((channel, failed)) = pulls.next().await {
                        if let Some(retry) = failed {
                            sweep.observe(&retry);
                            failed_groups.insert(channel, retry);
                        } else {
                            failed_groups.remove(&channel);
                        }
                    }
                    drop(pulls);
                    if fallback_remaining == 0 {
                        sweep_groups = Vec::new();
                        if !retry_sweep && !fallback_resweep {
                            full_repair_at =
                                tokio::time::Instant::now() + CHANNEL_RECOVERY_QUIET_INTERVAL;
                        }
                    }
                    // Independent bounded jitter prevents synchronized idle repair bursts.
                    let jitter =
                        (now_millis() ^ u64::from(self.identity.public().ed25519_pub[0])) as u8;
                    let delay = if fallback_remaining != 0 || std::mem::take(&mut fallback_resweep)
                    {
                        result.more = true;
                        Duration::ZERO
                    } else if !failed_groups.is_empty() {
                        let delay = sweep.delay(&mut backoff, jitter, Instant::now());
                        failure_delay = Some(delay);
                        delay
                    } else {
                        fallback_retry = false;
                        backoff.reset();
                        full_repair_at.saturating_duration_since(tokio::time::Instant::now())
                    };
                    fallback_at = tokio::time::Instant::now() + delay;
                    if retry_sweep && fallback_remaining == 0 {
                        fallback_at = fallback_at.min(full_repair_at);
                    }
                }
                #[cfg(test)]
                self.trace_account_client(&self.identity.public(), || {
                    "channel_recovery_fallback_done".into()
                });
                if failure_delay.is_none() && fallback_remaining == 0 {
                    failure_delay =
                        targeted.map(|turn| turn.delay(&mut backoff, 0, Instant::now()));
                }
                if fallback_remaining == 0 {
                    failure_delay = self
                        .channel_recovery_retries
                        .lock()
                        .unwrap()
                        .bound_failure_delay(failure_delay, Instant::now());
                }
                if let Some(delay) = failure_delay {
                    // Preserve the existing deadline when all remaining routes are cooling.
                    // Successful target invalidations do not rearm quiet scans.
                    fallback_retry = self.channel_recovery_periodic_enabled(periodic);
                    fallback_at = fallback_at.min(tokio::time::Instant::now() + delay);
                    // The periodic owner already has the retry deadline. Copying
                    // it to local work would reopen all completed scans. Only
                    // notification-only workers lack a fallback timer.
                    if !fallback_retry {
                        result.retry_after = Some(delay);
                    }
                }
                for deadline in [history_retry_at, metadata_retry_at, membership_retry_at]
                    .into_iter()
                    .flatten()
                {
                    result.merge(LocalRecoveryWork {
                        more: false,
                        retry_after: Some(
                            deadline.saturating_duration_since(tokio::time::Instant::now()),
                        ),
                    });
                }
                result
            };
            tokio::pin!(remote);
            work.merge(self.complete_channel_recovery_turn(remote.as_mut()).await);
            // Keep earlier local retries across comparison-only turns. They
            // require input processing, while queue continuations do not.
            let now = tokio::time::Instant::now().into_std();
            if input {
                local_retry_at = None;
            }
            if let Some(delay) = work.retry_after {
                let at = now + delay;
                local_retry_at = Some(local_retry_at.map_or(at, |old| old.min(at)));
            }
            let (next, continuation) = self.channel_recovery_pending.lock().unwrap().next_wake(
                work.more,
                local_retry_at,
                now,
            );
            local_at = next.map(tokio::time::Instant::from_std);
            local_continuation = continuation;
            // Notify can remain immediately ready after bounded local work.
            // Yield so the other owned recovery futures can always be polled.
            tokio::task::yield_now().await;
        }
    }

    // Snapshot matching members under the channel book only. Never hold the
    // roster or queue across membership lookup, blocking work or network I/O.
    fn queue_channel_route_repairs(&self, peers: Vec<PublicIdentity>) -> bool {
        let changed: HashSet<_> = peers
            .into_iter()
            .map(|peer| (peer.ed25519_pub, peer.x25519_pub))
            .collect();
        let me = self.user_id();
        let mut targets = Vec::new();
        {
            let book = self.channels.lock().expect("channels mutex not poisoned");
            for channel in book.channel_ids() {
                let Some(state) = book.state(&channel) else {
                    continue;
                };
                if state.is_dissolved() || !state.is_member(&me) {
                    continue;
                }
                for (member, _, accepted) in state.roster_entries_matching(|member| {
                    changed.contains(&(member.ed25519_pub, member.x25519_pub))
                }) {
                    if !accepted {
                        continue;
                    }
                    if targets.len() >= CHANNEL_RECOVERY_QUEUE_LIMIT {
                        return false;
                    }
                    targets.push((channel, member.clone()));
                }
            }
        }
        let mut pending = self
            .channel_recovery_pending
            .lock()
            .expect("recovery queue not poisoned");
        for (channel, member) in targets {
            pending.enqueue_route(channel, member);
            if !pending.groups.contains(&channel) {
                return false;
            }
        }
        true
    }

    fn joined_channels_for_recovery(&self) -> Vec<ConversationId> {
        let me = self.user_id();
        let book = self.channels.lock().expect("channels mutex not poisoned");
        let mut channels: Vec<_> = book
            .channel_ids()
            .into_iter()
            .filter(|id| book.state(id).is_some_and(|state| state.is_member(&me)))
            .collect();
        channels.sort_unstable_by_key(|id| *id.as_bytes());
        channels
    }

    #[cfg(test)]
    pub(in crate::node) fn joined_channel_count(&self) -> usize {
        self.joined_channels_for_recovery().len()
    }

    /// Publish this device's signed per-channel replica preference. Receiving
    /// messages continues normally; when disabled, inbound peers cannot fetch
    /// this device's channel log or file chunks as a recovery source.
    pub async fn set_channel_replica_enabled(
        self: &Arc<Self>,
        channel: ConversationId,
        enabled: bool,
    ) -> Result<(), NodeError> {
        self.set_channel_replica_enabled_if(channel, enabled, |commit| commit())
            .await
    }

    pub async fn set_channel_replica_enabled_if(
        self: &Arc<Self>,
        channel: ConversationId,
        enabled: bool,
        authorize: impl FnOnce(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError>,
    ) -> Result<(), NodeError> {
        self.await_channel_metadata(channel).await?;
        let mut distribution = None;
        super::message_actions::commit_control_if(authorize, || {
            let _membership = self
                .channel_membership_commit
                .lock()
                .expect("channel membership commit lock");
            let members = {
                let book = self.channels.lock().expect("channels mutex not poisoned");
                let state = book
                    .state(&channel)
                    .ok_or_else(|| NodeError::Channel("unknown channel".into()))?;
                if !self.channel_identity_is_current(state)? || state.is_dissolved() {
                    return Err(NodeError::Channel("not an active channel member".into()));
                }
                state.members().to_vec()
            };
            self.append_event(channel, EventKind::ChannelReplica, vec![u8::from(enabled)])?;
            self.process_channel(channel);
            distribution = Some(members.clone());
            Ok(())
        })?;
        let Some(members) = distribution else {
            return Ok(());
        };
        self.distribute_channel(channel, &members).await;
        Ok(())
    }

    /// Close a channel for every member while retaining each device's local history.
    pub async fn dissolve_channel(
        self: &Arc<Self>,
        channel: ConversationId,
    ) -> Result<(), NodeError> {
        self.dissolve_channel_if(channel, |commit| commit()).await
    }

    pub async fn dissolve_channel_if(
        self: &Arc<Self>,
        channel: ConversationId,
        authorize: impl FnOnce(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError>,
    ) -> Result<(), NodeError> {
        self.await_channel_metadata(channel).await?;
        let mut distribution = None;
        super::message_actions::commit_control_if(authorize, || {
            let _membership = self
                .channel_membership_commit
                .lock()
                .expect("channel membership commit lock");
            let members = {
                let book = self.channels.lock().expect("channels mutex not poisoned");
                let state = book
                    .state(&channel)
                    .ok_or_else(|| NodeError::Channel(format!("unknown channel {channel:?}")))?;
                if !self.channel_identity_can_manage(state)? {
                    return Err(NodeError::Channel(
                        "only the channel owner can dissolve it".into(),
                    ));
                }
                if state.is_dissolved() {
                    return Err(NodeError::Channel("channel is already dissolved".into()));
                }
                state.members().to_vec()
            };
            self.append_event(channel, EventKind::ChannelDissolve, Vec::new())?;
            self.process_channel(channel);
            distribution = Some(members.clone());
            Ok(())
        })?;
        let Some(members) = distribution else {
            return Ok(());
        };
        self.distribute_channel(channel, &members).await;
        Ok(())
    }

    /// Stable selected-content cache binding. Ordinary content tails preserve
    /// this token; control changes and reordered canonical history replace it.
    pub(in crate::node) fn channel_content_generation(
        &self,
        channel: ConversationId,
    ) -> Result<Option<([u8; 16], i64)>, NodeError> {
        let Some(source) = self.channel_checkpoints.source_binding(channel)? else {
            return Ok(None);
        };
        Ok(Some((
            source.job,
            self.channel_checkpoints.control_stamp(&source)?,
        )))
    }

    /// Exact invitation cutoff for one selected event, including own authors.
    /// Receive-chain admission has a separate stricter owner.
    pub(in crate::node) fn channel_content_visible(
        &self,
        channel: ConversationId,
        event: crate::eventlog::EventId,
    ) -> Result<bool, LogError> {
        self.channel_checkpoints.content_visible(channel, event)
    }

    /// Event ids visible to this device after it accepted an invitation.
    /// `None` means this channel has no acceptance cutoff (or is not a channel).
    #[cfg(test)]
    pub(in crate::node) fn channel_content_gate(
        &self,
        channel: ConversationId,
    ) -> Result<Option<HashSet<EventId>>, LogError> {
        let status = {
            let book = self.channels.lock().expect("channels mutex not poisoned");
            book.state(&channel)
                .map(|state| (state.pending_invite(), state.accepted_event_id()))
        };
        let Some(status) = status else {
            return Ok(None);
        };
        if status.0 {
            return Ok(Some(HashSet::new()));
        }
        let Some(accepted) = status.1 else {
            return Ok(None);
        };
        let log = self.log.lock().expect("log mutex not poisoned");
        let mut descendants = HashSet::new();
        for event in log.events(&channel)? {
            if event.id == accepted
                || event
                    .parents
                    .iter()
                    .any(|parent| descendants.contains(parent))
            {
                descendants.insert(event.id);
            }
        }
        Ok(Some(descendants))
    }
    /// Create a channel named `name` with `members` (the creator is added
    /// automatically). Mints a channel id, posts the membership event, builds our own
    /// channel state, then distributes our epoch-0 sender-key distribution to the
    /// members via a `KeyRotation` event so they can follow our chain.
    pub async fn create_channel(
        self: &Arc<Self>,
        name: &str,
        members: Vec<PublicIdentity>,
    ) -> Result<ConversationId, NodeError> {
        self.create_channel_with_consent(name, members, false, None, None, |commit| commit())
            .await
    }

    /// Legacy device-only invitations for compatibility consumers. Desktop
    /// creation uses `create_account_channel_invited_if` and account acceptance.
    pub async fn create_channel_invited(
        self: &Arc<Self>,
        name: &str,
        members: Vec<PublicIdentity>,
    ) -> Result<ConversationId, NodeError> {
        self.create_channel_invited_if(name, members, |commit| commit())
            .await
    }

    pub async fn create_channel_invited_if(
        self: &Arc<Self>,
        name: &str,
        members: Vec<PublicIdentity>,
        authorize: impl FnOnce(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError>,
    ) -> Result<ConversationId, NodeError> {
        self.create_channel_with_consent(name, members, true, None, None, authorize)
            .await
    }

    /// Create an account-owned group using verified account invitations.
    pub async fn create_account_channel_invited_if(
        self: &Arc<Self>,
        name: &str,
        member_account_ids: Vec<String>,
        authorize: impl FnOnce(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError>,
    ) -> Result<ConversationId, NodeError> {
        self.create_account_chat_if(name, member_account_ids, None, authorize)
            .await
    }

    pub async fn create_account_chat_if(
        self: &Arc<Self>,
        name: &str,
        member_account_ids: Vec<String>,
        temporary: Option<super::TemporaryChat>,
        authorize: impl FnOnce(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError>,
    ) -> Result<ConversationId, NodeError> {
        use super::channel_account_authority::{AccountAuthorityControl, AccountGrant};
        // Account IDs stay authoritative while the shared invitation owner selects routes.
        // Authenticate bindings and format support before creating any group.
        let mut member_account_ids: std::collections::BTreeSet<_> =
            member_account_ids.into_iter().collect();
        member_account_ids.remove(&self.account_id());
        if member_account_ids.len() > 255 {
            return Err(NodeError::Channel("too many invitation targets".into()));
        }
        // Verification belongs to one caller lifetime, even when selected
        // accounts advertise many stalled devices. Expiry rejects the complete
        // selection before host admission or any durable group creation.
        let mut bindings =
            tokio::time::timeout(super::route_timing::MAX_AUTHENTICATION_DEADLINE, async {
                let mut bindings = std::collections::BTreeMap::new();
                for expected_account in member_account_ids {
                    let proof = self
                        .verified_account_invitation_target(&expected_account)
                        .await?;
                    let account = proof
                        .account_cert
                        .as_ref()
                        .expect("verified account certificate")
                        .account_ed25519_pub;
                    bindings.insert(account, proof);
                }
                Ok::<_, NodeError>(bindings)
            })
            .await
            .map_err(|_| {
                NodeError::Channel(
                    "account invitation compatibility: verification timed out".into(),
                )
            })??;
        let own = self.own_group_proof();
        bindings.insert(self.account.public().ed25519_pub, own.clone());
        let authority = AccountAuthorityControl {
            version: 1,
            previous: None,
            issuer: own,
            owner_account: self.account.public().ed25519_pub,
            grants: bindings
                .iter()
                .map(|(account, proof)| {
                    let mut incarnation = [0; 16];
                    rand_core::RngCore::fill_bytes(&mut rand_core::OsRng, &mut incarnation);
                    AccountGrant {
                        incarnation,
                        pending: *account != self.account.public().ed25519_pub,
                        original: proof.clone(),
                        membership_event: EventId::new([0; 32]),
                        acceptance_event: None,
                    }
                })
                .collect(),
            revoked: Vec::new(),
            legacy_bindings: bindings.into_values().collect(),
            account_signature: vec![0; 64],
        };
        if AccountAuthorityControl::decode(&authority.encode()).is_none() {
            return Err(NodeError::Channel(
                "account invitations exceed group format limits".into(),
            ));
        }
        let members = authority
            .legacy_bindings
            .iter()
            .map(|proof| proof.public())
            .collect();
        self.create_channel_with_consent(name, members, true, Some(authority), temporary, authorize)
            .await
    }

    async fn create_channel_with_consent(
        self: &Arc<Self>,
        name: &str,
        mut members: Vec<PublicIdentity>,
        invite: bool,
        mut authority: Option<super::channel_account_authority::AccountAuthorityControl>,
        temporary: Option<super::TemporaryChat>,
        authorize: impl FnOnce(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError>,
    ) -> Result<ConversationId, NodeError> {
        let (channel, members) = super::message_actions::commit_control_if(authorize, || {
            let me = self.identity.public();
            let owner = me.user_id();
            if !members.iter().any(|m| m.user_id() == owner) {
                members.push(me);
            }
            let members = canonical_members(members);
            let wall = now_millis();
            let meta = ChannelMeta {
                name: name.to_string(),
                members: members.clone(),
                epoch: 0,
                // The creator is the initial owner. Administration can later transfer
                // through a separately signed control event.
                owner: owner.clone(),
            };

            let (channel, membership) = if let Some(rule) = temporary {
                rule.invitation(wall, &meta)?
            } else {
                (
                    crate::channel::new_channel_id(),
                    if invite {
                        meta.encode_invitation()
                    } else {
                        meta.encode()
                    },
                )
            };
            let history_policy = || {
                super::join_history::encode_policy(if temporary.is_some() {
                    crate::channel::HistoryPolicy::Off
                } else {
                    crate::channel::HistoryPolicy::LastTenWithinThreeDays
                })
            };
            if let Some(control) = authority.as_mut() {
                // A crash must not publish a device-only genesis without its
                // account grants. Reuse the existing atomic new-channel store.
                let mut delivery = self.delivery.lock().expect("delivery mutex");
                self.recover_delivery(&mut delivery)
                    .map_err(NodeError::Log)?;
                let mut log = self.log.lock().expect("log mutex");
                let root = crate::eventlog::Event::new(
                    &self.identity,
                    channel,
                    1,
                    vec![],
                    1,
                    wall,
                    EventKind::MembershipChange,
                    membership,
                );
                for grant in &mut control.grants {
                    grant.membership_event = root.id;
                }
                let account = crate::eventlog::Event::new(
                    &self.identity,
                    channel,
                    2,
                    vec![root.id],
                    2,
                    wall,
                    EventKind::ChannelAccountAuthority,
                    control.signed_encode(channel, &self.account),
                );
                let policy = crate::eventlog::Event::new(
                    &self.identity,
                    channel,
                    3,
                    vec![account.id],
                    3,
                    wall,
                    EventKind::ChannelHistoryPolicy,
                    history_policy(),
                );
                log.append_channel_batch_atomic(&[root, account, policy])
                    .map_err(NodeError::Log)?;
            } else {
                self.append_event(channel, EventKind::MembershipChange, membership)?;
                if invite {
                    self.append_event(channel, EventKind::ChannelHistoryPolicy, history_policy())?;
                }
            }
            Ok((channel, members))
        })?;
        self.await_channel_metadata(channel).await?;
        self.distribute_my_sender_key(channel, &members)?;
        // Key publication advances the signed source too. Complete that local
        // intent before exposing a newly created channel to immediate sends.
        self.await_channel_metadata(channel).await?;
        // This grants automatic account migration permission. Grant it only
        // after creation's final source read, so maintenance cannot append an
        // authority upgrade between sender publication and metadata completion.
        self.record_channel_owner_origin(channel)?;
        self.distribute_channel(channel, &members).await;
        Ok(channel)
    }

    /// Generate (if needed) our current-epoch sender-key distribution for `channel`
    /// and post a `KeyRotation` event carrying it sealed to each member. Members open
    /// their entry to follow our chain from `n = 0`. Called at create and on each
    /// membership change so members at a new epoch can read our new messages.
    pub(in crate::node) fn distribute_my_sender_key(
        &self,
        channel: ConversationId,
        members: &[PublicIdentity],
    ) -> Result<(), NodeError> {
        self.commit_my_sender_key(channel, members)?;
        self.process_channel(channel);
        Ok(())
    }

    /// Commit the same sender WAL without spending another canonical allowance.
    /// Bounded maintenance prepares its accepted tail with its existing budget.
    pub(in crate::node) fn commit_my_sender_key(
        &self,
        channel: ConversationId,
        members: &[PublicIdentity],
    ) -> Result<(), NodeError> {
        let _ = members;
        let mut delivery = self.delivery.lock().expect("delivery lock");
        self.recover_delivery(&mut delivery)
            .map_err(NodeError::Log)?;
        let book = self.channels.lock().expect("channels lock");
        let state = book
            .state(&channel)
            .ok_or_else(|| NodeError::Channel("unknown channel".into()))?;
        if !self.channel_identity_is_current(state)? || state.is_dissolved() {
            return Err(NodeError::Channel("not an active channel member".into()));
        }
        let mut senders = state.export_my_senders();
        let key = senders
            .iter()
            .find(|(epoch, _)| *epoch == state.epoch())
            .and_then(|(_, bytes)| crate::channel::sender_key::SenderKey::deserialize(bytes))
            .unwrap_or_else(crate::channel::sender_key::SenderKey::generate);
        senders.retain(|(epoch, _)| *epoch != state.epoch());
        senders.push((state.epoch(), key.serialize()));
        let sealed = seal_keys_for(
            &self.identity,
            &state.recipient_members(),
            &key.distribution(),
            state.epoch(),
        )
        .map_err(|e| NodeError::Channel(e.to_string()))?;
        let log = self.log.lock().expect("log lock");
        let author =
            crate::eventlog::event::Author::from_ed25519(self.identity.public().ed25519_pub);
        let seq = log
            .next_sequence(&channel, &author)
            .map_err(NodeError::Log)?;
        let (parents, lamport) = log.prepare(&channel).map_err(NodeError::Log)?;
        let clock = now_millis();
        let event = crate::eventlog::event::Event::new(
            &self.identity,
            channel,
            seq,
            parents,
            lamport,
            clock,
            EventKind::KeyRotation,
            sealed.encode(),
        );
        log.sync().map_err(NodeError::Log)?;
        drop(log);
        delivery
            .begin(
                super::delivery_store::DeliveryTransaction::ChannelOutgoing {
                    events: vec![event],
                    senders,
                    sent: super::sentlog::SentEntry {
                        conversation: channel,
                        seq,
                        wall_clock: clock,
                        plaintext: vec![],
                    },
                },
            )
            .map_err(NodeError::Log)?;
        drop(book);
        self.recover_delivery(&mut delivery)
            .map_err(NodeError::Log)?;
        drop(delivery);
        Ok(())
    }

    /// Add `new_member` to `channel`, bumping the epoch. Posts a `MembershipChange`
    /// carrying the new member set at `old_epoch + 1`, adopts it locally, then pushes
    /// the channel to the new member set (so the joiner gets the membership event). The
    /// fresh-epoch sender key is distributed lazily on our next send (the
    /// `has_my_sender(new_epoch)` guard in the send path), so the joiner can read
    /// post-join messages but not pre-join ones.
    pub async fn add_channel_member(
        self: &Arc<Self>,
        channel: ConversationId,
        new_member: PublicIdentity,
    ) -> Result<(), NodeError> {
        self.add_channel_member_if(channel, new_member, |commit| commit())
            .await
    }

    pub async fn add_channel_member_if(
        self: &Arc<Self>,
        channel: ConversationId,
        new_member: PublicIdentity,
        authorize: impl FnOnce(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError>,
    ) -> Result<(), NodeError> {
        self.add_channel_member_checked_if(channel, new_member, false, authorize)
            .await
            .map(|_| ())
    }

    /// Auto-enrollment must revalidate its accepted-account evidence inside the
    /// same commit boundary as account removal, before signing an invitation.
    pub(in crate::node) async fn add_channel_member_checked_if(
        self: &Arc<Self>,
        channel: ConversationId,
        new_member: PublicIdentity,
        require_account_sibling: bool,
        authorize: impl FnOnce(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError>,
    ) -> Result<bool, NodeError> {
        super::temporary::require_mutable_members(channel)?;
        self.await_channel_metadata(channel).await?;
        let upgraded = self
            .account_group_projection(channel)?
            .authority
            .current_event()
            .is_some();
        let verified = if upgraded {
            let peer = self
                .routing_peer(&new_member.user_id())
                .filter(|peer| peer.public == new_member)
                .ok_or_else(|| {
                    NodeError::Channel("account invitation compatibility: unreachable".into())
                })?;
            let Some((
                super::channel_account_bootstrap::AccountGroupResponse::Capability {
                    version: 1,
                    ..
                },
                proof,
            )) = self
                .query_account_groups_verified(
                    &peer,
                    super::channel_account_bootstrap::AccountGroupRequest::Capability,
                )
                .await
            else {
                return Err(NodeError::Channel(
                    "account invitation compatibility: verification unavailable".into(),
                ));
            };
            if peer.account_id != proof.account_id() {
                return Err(NodeError::Channel(
                    "account invitation compatibility: identity changed; refresh contacts and retry"
                        .into(),
                ));
            }
            Some(proof)
        } else {
            None
        };
        // Policy serialization precedes host authorization and membership locks.
        // Never retain it during network distribution.
        let policy = self.privacy.gate.read().await;
        let mut distribution = None;
        super::message_actions::commit_control_if(authorize, || {
            let _membership = self
                .channel_membership_commit
                .lock()
                .expect("channel membership commit lock");
            if self
                .account_group_projection(channel)?
                .authority
                .current_event()
                .is_some()
            {
                let proof = verified.as_ref().ok_or_else(|| {
                    NodeError::Channel(
                        "group authority changed; retry the account invitation".into(),
                    )
                })?;
                match self.try_account_channel_invite(channel, &new_member, proof)? {
                    AccountChannelMutation::Applied(publication) => {
                        if let Some(publication) = publication {
                            distribution = Some(publication);
                        }
                        return Ok(());
                    }
                    AccountChannelMutation::Legacy => {
                        return Err(NodeError::Channel(
                            "group authority changed; retry the account invitation".into(),
                        ));
                    }
                }
            }
            if require_account_sibling
                && self.auto_enrollment_candidate()? != Some((channel, new_member.clone()))
            {
                return Ok(());
            }
            if require_account_sibling {
                let durable = self.channel_control_state(channel)?;
                let book = self.channels.lock().expect("channels mutex not poisoned");
                if book.state(&channel).is_none_or(|state| {
                    state.epoch() != durable.epoch()
                        || state.owner() != durable.owner()
                        || state.members() != durable.members()
                }) {
                    return Ok(());
                }
            }
            let (name, mut new_members, new_epoch, owner) = {
                let state = self.channel_control_state(channel)?;
                (
                    state.name().to_string(),
                    state.members().to_vec(),
                    state.epoch() + 1,
                    state.owner().to_string(),
                )
            };
            // Only the owner may change membership — a non-owner's event would be rejected by
            // every node's `process`, so refuse it locally too (no useless event/epoch bump).
            if !self.channel_can_manage(channel)? {
                return Err(NodeError::Channel(
                    "only the channel owner can change membership".into(),
                ));
            }
            // Already a member → no-op. Don't bump the epoch / force a re-key for nothing.
            if new_members
                .iter()
                .any(|m| m.user_id() == new_member.user_id())
            {
                return Ok(());
            }
            new_members.push(new_member.clone());
            let new_members = canonical_members(new_members);
            let meta = ChannelMeta {
                name,
                members: new_members.clone(),
                epoch: new_epoch,
                owner,
            };
            let policy = self.channel_history_policy(channel)?;
            let selected = self.select_join_history(channel, policy, now_millis())?;
            self.append_invitation_with_history(channel, &meta, &new_member, selected, policy)?;
            self.process_channel(channel);
            distribution = Some(ChannelControlPublication::recipients(new_members.clone()));
            Ok(())
        })?;
        drop(policy);
        let Some(publication) = distribution else {
            return Ok(false);
        };
        let recipients = publication.admitted_recipients(self, channel).await?;
        self.distribute_channel(channel, &recipients).await;
        Ok(true)
    }

    /// Remove the member with `member_user_id` from `channel`, bumping the epoch. Posts
    /// a `MembershipChange` carrying the reduced member set at `old_epoch + 1`, adopts it
    /// locally, then pushes the channel to the remaining members only — the removed
    /// member never receives the new epoch's events or sender keys, so it cannot read
    /// post-removal messages.
    pub async fn remove_channel_member(
        self: &Arc<Self>,
        channel: ConversationId,
        member_user_id: &str,
    ) -> Result<(), NodeError> {
        self.remove_channel_member_if(channel, member_user_id, |commit| commit())
            .await
    }

    pub async fn remove_channel_member_if(
        self: &Arc<Self>,
        channel: ConversationId,
        member_user_id: &str,
        authorize: impl FnOnce(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError>,
    ) -> Result<(), NodeError> {
        super::temporary::require_mutable_members(channel)?;
        self.await_channel_metadata(channel).await?;
        // Policy serialization precedes host authorization and membership locks.
        // Never retain it during network distribution.
        let policy = self.privacy.gate.read().await;
        let mut distribution = None;
        super::message_actions::commit_control_if(authorize, || {
            let _membership = self
                .channel_membership_commit
                .lock()
                .expect("channel membership commit lock");
            let projection = self.account_group_projection(channel)?;
            if projection.authority.current_event().is_some() {
                let account = projection
                    .state
                    .as_ref()
                    .and_then(|state| state.member_account_id(member_user_id))
                    .unwrap_or("");
                match self.try_account_channel_remove(channel, account)? {
                    AccountChannelMutation::Applied(publication) => {
                        if let Some(publication) = publication {
                            distribution = Some(publication);
                        }
                        return Ok(());
                    }
                    AccountChannelMutation::Legacy => {
                        return Err(NodeError::Channel(
                            "group authority changed; retry account removal".into(),
                        ));
                    }
                }
            }
            let (name, mut new_members, new_epoch, owner) = {
                let state = self.channel_control_state(channel)?;
                (
                    state.name().to_string(),
                    state.members().to_vec(),
                    state.epoch() + 1,
                    state.owner().to_string(),
                )
            };
            // Only the owner may change membership — reject a non-owner's removal locally
            // (every node would reject the resulting event anyway).
            if !self.channel_can_manage(channel)? {
                return Err(NodeError::Channel(
                    "only the channel owner can change membership".into(),
                ));
            }
            if member_user_id == owner {
                return Err(NodeError::Channel(
                    "transfer channel ownership before the owner leaves".into(),
                ));
            }
            // Not a member → no-op (don't bump the epoch / re-key for nothing).
            if !new_members.iter().any(|m| m.user_id() == member_user_id) {
                return Ok(());
            }
            // Refuse to remove the last member — it would leave an unreadable, keyless channel.
            if new_members.len() <= 1 {
                return Err(NodeError::Channel(
                    "cannot remove the last member of a channel".into(),
                ));
            }
            new_members.retain(|m| m.user_id() != member_user_id);
            let new_members = canonical_members(new_members);
            let meta = ChannelMeta {
                name,
                members: new_members.clone(),
                epoch: new_epoch,
                owner,
            };
            self.append_event(channel, EventKind::MembershipChange, meta.encode())?;
            self.process_channel(channel);
            distribution = Some(ChannelControlPublication::recipients(new_members.clone()));
            Ok(())
        })?;
        drop(policy);
        let Some(publication) = distribution else {
            return Ok(());
        };
        let recipients = publication.admitted_recipients(self, channel).await?;
        self.distribute_channel(channel, &recipients).await;
        Ok(())
    }

    /// Remove a person and all of its currently certified channel devices in
    /// one owner-signed epoch. Never infer an account from a display name.
    pub async fn remove_channel_account_members_if(
        self: &Arc<Self>,
        channel: ConversationId,
        account_id: &str,
        authorize: impl FnOnce(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError>,
    ) -> Result<(), NodeError> {
        super::temporary::require_mutable_members(channel)?;
        self.await_channel_metadata(channel).await?;
        // Policy serialization precedes host authorization and membership locks.
        // Never retain it during network distribution.
        let policy = self.privacy.gate.read().await;
        let mut distribution = None;
        super::message_actions::commit_control_if(authorize, || {
            let _membership = self
                .channel_membership_commit
                .lock()
                .expect("channel membership commit lock");
            match self.try_account_channel_remove(channel, account_id)? {
                AccountChannelMutation::Applied(publication) => {
                    if let Some(publication) = publication {
                        distribution = Some(publication);
                    }
                    return Ok(());
                }
                AccountChannelMutation::Legacy => {}
            }
            let (name, members, epoch, owner) = {
                let state = self.channel_control_state(channel)?;
                (
                    state.name().to_owned(),
                    state.members().to_vec(),
                    state.epoch(),
                    state.owner().to_owned(),
                )
            };
            if !self.channel_can_manage(channel)? {
                return Err(NodeError::Channel(
                    "only the channel owner can change membership".into(),
                ));
            }
            let own_account = self.account_id();
            let belongs = |member: &PublicIdentity| {
                if member.user_id() == self.user_id() {
                    own_account == account_id
                } else {
                    self.channel_member_account_id(member).as_deref() == Some(account_id)
                }
            };
            if members
                .iter()
                .any(|member| member.user_id() == owner && belongs(member))
            {
                return Err(NodeError::Channel(
                    "transfer channel ownership before the owner leaves".into(),
                ));
            }
            let remaining = canonical_members(
                members
                    .iter()
                    .filter(|member| !belongs(member))
                    .cloned()
                    .collect(),
            );
            if remaining.len() == members.len() {
                return Ok(());
            }
            if remaining.is_empty() {
                return Err(NodeError::Channel(
                    "cannot remove the last member of a channel".into(),
                ));
            }
            let meta = ChannelMeta {
                name,
                members: remaining.clone(),
                epoch: epoch
                    .checked_add(1)
                    .ok_or_else(|| NodeError::Channel("channel epoch exhausted".into()))?,
                owner,
            };
            self.append_event(channel, EventKind::MembershipChange, meta.encode())?;
            self.process_channel(channel);
            distribution = Some(ChannelControlPublication::recipients(remaining));
            Ok(())
        })?;
        drop(policy);
        if let Some(publication) = distribution {
            let recipients = publication.admitted_recipients(self, channel).await?;
            self.distribute_channel(channel, &recipients).await;
        }
        Ok(())
    }

    /// Rename `channel` to `new_name`. Posts a `ChannelRename` event carrying just the new
    /// name; it's applied last-writer-wins by `(lamport, id)`, INDEPENDENT of the membership
    /// epoch — so a rename neither rotates sender keys nor races a concurrent add/remove (a
    /// shared-epoch `MembershipChange` could clobber, or be clobbered by, a rename). Owner-
    /// only: a non-owner's event is dropped by every node's `process`, so it's refused here
    /// too. The new name converges on every member via the usual distribution.
    pub async fn rename_channel(
        self: &Arc<Self>,
        channel: ConversationId,
        new_name: &str,
    ) -> Result<(), NodeError> {
        self.rename_channel_if(channel, new_name, |commit| commit())
            .await
    }

    pub async fn rename_channel_if(
        self: &Arc<Self>,
        channel: ConversationId,
        new_name: &str,
        authorize: impl FnOnce(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError>,
    ) -> Result<(), NodeError> {
        self.await_channel_metadata(channel).await?;
        let mut distribution = None;
        super::message_actions::commit_control_if(authorize, || {
            let _membership = self
                .channel_membership_commit
                .lock()
                .expect("channel membership commit lock");
            let (current_name, members) = {
                let book = self.channels.lock().expect("channels mutex not poisoned");
                let state = book
                    .state(&channel)
                    .ok_or_else(|| NodeError::Channel(format!("unknown channel {channel:?}")))?;
                (state.name().to_string(), state.members().to_vec())
            };
            // Only the owner may rename — a non-owner's event would be rejected by every node's
            // `process`, so refuse it locally too.
            if !self.channel_can_manage(channel)? {
                return Err(NodeError::Channel(
                    "only the channel owner can rename the channel".into(),
                ));
            }
            let new_name = normalize_simple_name(new_name)?;
            // Unchanged name → no-op (don't post a redundant event).
            if new_name == current_name {
                return Ok(());
            }
            self.append_event(
                channel,
                EventKind::ChannelRename,
                new_name.as_bytes().to_vec(),
            )?;
            self.process_channel(channel);
            distribution = Some(members.clone());
            Ok(())
        })?;
        let Some(members) = distribution else {
            return Ok(());
        };
        self.distribute_channel(channel, &members).await;
        Ok(())
    }

    /// Hand channel administration to an existing member. The owner-signed event
    /// changes authority without changing membership or rotating message keys.
    pub async fn transfer_channel_owner(
        self: &Arc<Self>,
        channel: ConversationId,
        new_owner: &str,
    ) -> Result<(), NodeError> {
        self.transfer_channel_owner_if(channel, new_owner, |commit| commit())
            .await
    }

    pub async fn transfer_channel_owner_if(
        self: &Arc<Self>,
        channel: ConversationId,
        new_owner: &str,
        authorize: impl FnOnce(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError>,
    ) -> Result<(), NodeError> {
        self.await_channel_metadata(channel).await?;
        if super::temporary::marked(channel) {
            return Err(NodeError::Channel(
                "temporary chat ownership is fixed".into(),
            ));
        }
        let mut distribution = None;
        let mut transfer = None;
        super::message_actions::commit_control_if(authorize, || {
            let _membership = self
                .channel_membership_commit
                .lock()
                .expect("channel membership commit lock");
            match self.try_account_channel_transfer(channel, new_owner)? {
                AccountChannelMutation::Applied(publication) => {
                    if let Some(publication) = publication {
                        distribution = Some(publication);
                    }
                    return Ok(());
                }
                AccountChannelMutation::Legacy => {}
            }
            let (owner, accepted, members) = {
                let book = self.channels.lock().expect("channels mutex not poisoned");
                let state = book
                    .state(&channel)
                    .ok_or_else(|| NodeError::Channel(format!("unknown channel {channel:?}")))?;
                (
                    state.owner().to_string(),
                    state.is_accepted_member(new_owner),
                    state.members().to_vec(),
                )
            };
            if !self.channel_can_manage(channel)? {
                return Err(NodeError::Channel(
                    "only the channel owner can transfer ownership".into(),
                ));
            }
            if new_owner == owner {
                return Ok(());
            }
            if !accepted {
                return Err(NodeError::Channel(
                    "new owner must have accepted the channel invitation".into(),
                ));
            }
            let (_, event) = self.append_event_with_profile_parent(
                channel,
                EventKind::ChannelOwnerTransfer,
                new_owner.as_bytes().to_vec(),
                None,
            )?;
            transfer = Some(event);
            distribution = Some(ChannelControlPublication::recipients(members));
            Ok(())
        })?;
        let Some(publication) = distribution else {
            return Ok(());
        };
        let recipients = publication.admitted_recipients(self, channel).await?;
        self.await_channel_metadata(channel).await?;
        if let Some(event) = transfer {
            let projection = self.account_group_projection(channel)?;
            if projection.ownership != Some(event)
                || projection
                    .state
                    .as_ref()
                    .is_none_or(|state| state.owner() != new_owner)
            {
                return Err(NodeError::Channel(
                    "channel membership changed before ownership transfer completed".into(),
                ));
            }
        }
        self.distribute_channel(channel, &recipients).await;
        Ok(())
    }

    /// Publish a self-signed departure, then stop participating locally. The event is
    /// first offered to the old member set while our old group route is still active.
    pub async fn leave_channel(self: &Arc<Self>, channel: ConversationId) -> Result<(), NodeError> {
        self.leave_channel_if(channel, |commit| commit()).await
    }

    pub async fn leave_channel_if(
        self: &Arc<Self>,
        channel: ConversationId,
        authorize: impl FnOnce(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError>,
    ) -> Result<(), NodeError> {
        self.await_channel_metadata(channel).await?;
        let own_proof = self.own_group_proof();
        let mut distribution = None;
        super::message_actions::commit_control_if(authorize, || {
            let _membership = self
                .channel_membership_commit
                .lock()
                .expect("channel membership commit lock");
            if self
                .account_group_projection(channel)?
                .authority
                .current_event()
                .is_some()
            {
                distribution = Some(self.apply_account_self_control(
                    channel,
                    account_self_control::AccountSelfControlInput::Leave,
                    &own_proof,
                )?);
                return Ok(());
            }
            distribution = Some(self.apply_legacy_member_leave(channel, &own_proof)?);
            Ok(())
        })?;
        let Some((members, event)) = distribution else {
            return Ok(());
        };
        self.await_channel_metadata(channel).await?;
        if !self
            .account_group_projection(channel)?
            .is_authorized(event)?
        {
            return Err(NodeError::Channel(
                "legacy departure was not admitted".into(),
            ));
        }
        self.distribute_channel(channel, &members).await;
        self.process_channel(channel);
        Ok(())
    }

    /// Accept a pending invitation. The signed event makes the decision survive
    /// restart and sync to other copies of this device's log.
    pub async fn accept_channel_invite(
        self: &Arc<Self>,
        channel: ConversationId,
    ) -> Result<(), NodeError> {
        self.accept_channel_invite_if(channel, |commit| commit())
            .await
    }

    pub async fn accept_channel_invite_if(
        self: &Arc<Self>,
        channel: ConversationId,
        authorize: impl FnOnce(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError>,
    ) -> Result<(), NodeError> {
        self.accept_channel_invite_inner(channel, false, authorize)
            .await
            .map(|_| ())
    }

    async fn accept_channel_invite_inner(
        self: &Arc<Self>,
        channel: ConversationId,
        automatic: bool,
        authorize: impl FnOnce(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError>,
    ) -> Result<bool, NodeError> {
        self.await_channel_metadata(channel).await?;
        self.require_live_chat(channel)?;
        let own_proof = self.own_group_proof();
        // Route collection may advance unrelated channel admission. Capture
        // bindings before serialization, then check this group's signed state.
        let linked_peers = automatic.then(|| self.linked_invite_peers());
        let mut distribution = None;
        super::message_actions::commit_control_if(authorize, || {
            let _membership = self
                .channel_membership_commit
                .lock()
                .expect("channel membership commit lock");
            let projection = self.account_group_projection(channel)?;
            if let Some(peers) = &linked_peers
                && !projection.state.as_ref().is_some_and(|state| {
                    Self::linked_invite_eligible(state, peers, &self.user_id(), &self.account_id())
                })
            {
                return Ok(());
            }
            if projection.authority.current_event().is_some() {
                let (members, event) = self.apply_account_self_control(
                    channel,
                    account_self_control::AccountSelfControlInput::Accept,
                    &own_proof,
                )?;
                distribution = Some((members, Some(event)));
                return Ok(());
            }
            let members = {
                let book = self.channels.lock().expect("channels mutex not poisoned");
                let state = book
                    .state(&channel)
                    .ok_or_else(|| NodeError::Channel(format!("unknown channel {channel:?}")))?;
                if !state.pending_invite() || !self.channel_identity_matches_account(state) {
                    return Err(NodeError::Channel("no pending invitation".into()));
                }
                state.members().to_vec()
            };
            self.append_event(channel, EventKind::ChannelAccept, vec![])?;
            self.process_channel(channel);
            distribution = Some((members, None));
            Ok(())
        })?;
        let Some((members, event)) = distribution else {
            return Ok(false);
        };
        self.await_channel_metadata(channel).await?;
        if let Some(event) = event
            && !self
                .account_group_projection(channel)?
                .is_authorized(event)?
        {
            return Err(NodeError::Channel(
                "account self control was not admitted".into(),
            ));
        }
        self.distribute_channel(channel, &members).await;
        Ok(true)
    }

    /// Retry signed departures after a peer was offline during the initial push.
    /// The channel book keeps only departures that were valid when replayed, so a
    /// forged leave event cannot open an outbound route to an unrelated peer.
    pub async fn retry_channel_departures(self: &Arc<Self>) {
        self.retry_channel_controls().await;
    }

    pub async fn retry_channel_controls(self: &Arc<Self>) {
        let mut released = self.retry_join_history().unwrap_or_else(|error| {
            log::warn!("channel join history retry failed: {error}");
            Vec::new()
        });
        released.extend(self.retry_group_metadata().unwrap_or_else(|error| {
            log::warn!("group metadata retry failed: {error}");
            Vec::new()
        }));
        let mut pending = {
            let book = self.channels.lock().expect("channels mutex not poisoned");
            let own = self.user_id();
            let mut controls = std::collections::HashMap::new();
            for id in book.channel_ids() {
                if let Some(members) = book.pending_control_members(id, &own) {
                    controls.insert(id, members);
                }
            }
            for channel in released {
                if let Some(state) = book.state(&channel) {
                    controls.insert(channel, state.members().to_vec());
                }
            }
            controls.into_iter().collect::<Vec<_>>()
        };
        pending.sort_by_key(|(id, _)| *id.as_bytes());
        let len = pending.len();
        #[cfg(test)]
        self.trace_account_client(&self.identity.public(), || {
            format!("channel_control_retry_selected count={len}")
        });
        if len == 0 {
            return;
        }
        let offset = (now_millis() / 10_000) as usize % len;
        for (channel, members) in pending.into_iter().cycle().skip(offset).take(len.min(32)) {
            self.distribute_channel(channel, &members).await;
            #[cfg(test)]
            self.trace_account_client(&self.identity.public(), || {
                format!("channel_control_retry_distributed {channel:?}")
            });
        }
    }

    /// Send a message to a channel we hold the key for. Distribution is best-effort
    /// and fail-soft: returns `Ok(())` once the event is appended locally, regardless
    /// of how many members were reachable (an offline member catches up via sync).
    pub async fn send_channel_message(
        self: &Arc<Self>,
        channel: ConversationId,
        text: &[u8],
    ) -> Result<(), NodeError> {
        self.send_channel_message_reply(channel, text, None).await
    }

    /// Send a channel message that replies to `reply_to` (or `None` for a normal message).
    pub async fn send_channel_message_reply(
        self: &Arc<Self>,
        channel: ConversationId,
        text: &[u8],
        reply_to: Option<EventId>,
    ) -> Result<(), NodeError> {
        self.send_channel_message_reply_expiring(channel, text, reply_to, None)
            .await
    }

    pub async fn send_channel_message_reply_expiring(
        self: &Arc<Self>,
        channel: ConversationId,
        text: &[u8],
        reply_to: Option<EventId>,
        expires_at_ms: Option<u64>,
    ) -> Result<(), NodeError> {
        self.send_channel_message_reply_expiring_if(
            channel,
            text,
            reply_to,
            expires_at_ms,
            |commit| commit(),
        )
        .await
    }

    pub async fn send_channel_message_reply_expiring_if(
        self: &Arc<Self>,
        channel: ConversationId,
        text: &[u8],
        reply_to: Option<EventId>,
        expires_at_ms: Option<u64>,
        mut authorize: impl FnMut(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError>
        + Send,
    ) -> Result<(), NodeError> {
        self.await_channel_metadata(channel).await?;
        let id = self.enqueue_channel_message_reply_expiring_if(
            channel,
            text,
            reply_to,
            expires_at_ms,
            &mut authorize,
        )?;
        self.flush_accepted_channel_message(channel, id).await;
        if let Err(error) = self.await_channel_metadata(channel).await {
            log::debug!("accepted channel metadata preparation deferred: {error}");
        }
        Ok(())
    }

    /// Send an animated sticker to a channel: `sticker_id` is the bundled sticker's
    /// codepoint id, `fallback` the emoji char shown if a member lacks it.
    pub async fn send_sticker_channel(
        self: &Arc<Self>,
        channel: ConversationId,
        sticker_id: &str,
        fallback: &[u8],
    ) -> Result<(), NodeError> {
        self.send_sticker_channel_expiring(channel, sticker_id, fallback, None)
            .await
    }

    pub async fn send_sticker_channel_expiring(
        self: &Arc<Self>,
        channel: ConversationId,
        sticker_id: &str,
        fallback: &[u8],
        expires_at_ms: Option<u64>,
    ) -> Result<(), NodeError> {
        self.send_sticker_channel_expiring_if(
            channel,
            sticker_id,
            fallback,
            expires_at_ms,
            |commit| commit(),
        )
        .await
    }

    pub async fn send_sticker_channel_expiring_if(
        self: &Arc<Self>,
        channel: ConversationId,
        sticker_id: &str,
        fallback: &[u8],
        expires_at_ms: Option<u64>,
        mut authorize: impl FnMut(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError>
        + Send,
    ) -> Result<(), NodeError> {
        self.await_channel_metadata(channel).await?;
        let id = self.enqueue_sticker_channel_expiring_if(
            channel,
            sticker_id,
            fallback,
            expires_at_ms,
            &mut authorize,
        )?;
        self.flush_accepted_channel_message(channel, id).await;
        if let Err(error) = self.await_channel_metadata(channel).await {
            log::debug!("accepted channel metadata preparation deferred: {error}");
        }
        Ok(())
    }

    /// Commit a channel message locally without waiting for network fanout.
    pub fn enqueue_channel_message_reply_expiring_if(
        &self,
        channel: ConversationId,
        text: &[u8],
        reply_to: Option<EventId>,
        expires_at_ms: Option<u64>,
        mut authorize: impl FnMut(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError>,
    ) -> Result<EventId, NodeError> {
        super::expiry_policy::validate_outgoing(expires_at_ms)?;
        self.enqueue_channel_body_if(
            channel,
            crate::expiry::wrap(
                &MessageBody::new(text.to_vec(), reply_to).encode(),
                expires_at_ms,
            ),
            None,
            &mut authorize,
        )
    }

    pub fn enqueue_protected_channel_message_reply_expiring_if(
        &self,
        channel: ConversationId,
        text: &[u8],
        reply_to: Option<EventId>,
        expires_at_ms: Option<u64>,
        protection: super::MessageProtection,
        mut authorize: impl FnMut(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError>,
    ) -> Result<EventId, NodeError> {
        super::expiry_policy::validate_outgoing(expires_at_ms)?;
        self.enqueue_channel_body_if(
            channel,
            crate::expiry::wrap(
                &MessageBody::protected(text.to_vec(), reply_to, protection).encode(),
                expires_at_ms,
            ),
            None,
            &mut authorize,
        )
    }

    /// Commit a channel sticker locally; custody progresses independently.
    pub fn enqueue_sticker_channel_expiring_if(
        &self,
        channel: ConversationId,
        sticker_id: &str,
        fallback: &[u8],
        expires_at_ms: Option<u64>,
        mut authorize: impl FnMut(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError>,
    ) -> Result<EventId, NodeError> {
        super::expiry_policy::validate_outgoing(expires_at_ms)?;
        self.enqueue_channel_body_if(
            channel,
            crate::expiry::wrap(
                &MessageBody::sticker(sticker_id.to_owned(), fallback.to_vec()).encode(),
                expires_at_ms,
            ),
            None,
            &mut authorize,
        )
    }

    /// Push a control event to every known member, including on large channels.
    /// Membership changes and key rotations must not depend on gossip convergence.
    #[track_caller]
    pub(in crate::node) fn distribute_channel<'a>(
        self: &'a Arc<Self>,
        channel: ConversationId,
        members: &'a [PublicIdentity],
    ) -> impl std::future::Future<Output = ()> + Send + 'a {
        let origin = std::panic::Location::caller();
        async move {
            self.observe_distribution_origin(origin, false);
            if let Err(error) = self.await_channel_metadata_owned(channel).await {
                log::warn!("accepted channel control preparation deferred: {error}");
                return;
            }
            self.distribute_channel_targets(channel, members, None, true, None)
                .await;
        }
    }

    /// Full control distribution with one exact-message custody probe on each
    /// existing sync exchange. Account operations retain all-member fanout.
    #[track_caller]
    pub(in crate::node) fn distribute_channel_confirming<'a>(
        self: &'a Arc<Self>,
        channel: ConversationId,
        members: &'a [PublicIdentity],
        event: Option<EventId>,
    ) -> impl std::future::Future<Output = FanoutProgress> + Send + 'a {
        self.distribute_channel_confirming_with_recovery(channel, members, event, None)
    }

    #[track_caller]
    pub(in crate::node) fn distribute_channel_confirming_with_recovery<'a>(
        self: &'a Arc<Self>,
        channel: ConversationId,
        members: &'a [PublicIdentity],
        event: Option<EventId>,
        recovery: Option<&'a ControlReplayTargets>,
    ) -> impl std::future::Future<Output = FanoutProgress> + Send + 'a {
        let origin = std::panic::Location::caller();
        async move {
            self.observe_distribution_origin(origin, true);
            // An empty target list proves completion only for an installed
            // channel. Unknown scopes have no accepted control to distribute.
            if self
                .channels
                .lock()
                .expect("channels mutex")
                .state(&channel)
                .is_none()
            {
                return FanoutProgress::Deferred;
            }
            if let Err(error) = self.await_channel_metadata_owned(channel).await {
                log::warn!("accepted channel control preparation deferred: {error}");
                return FanoutProgress::Deferred;
            }
            self.distribute_channel_targets_outcome(channel, members, None, true, event, recovery)
                .await
                .progress()
        }
    }

    /// Finish direct offer/chunk fanout before optional relay custody. Waiting
    /// for a relay after the offer but before the chunks strands live receivers
    /// at "receiving" despite an available direct application route.
    pub(in crate::node) async fn distribute_channel_file(
        self: &Arc<Self>,
        channel: ConversationId,
        file: ConversationId,
        members: &[PublicIdentity],
        automatic_inline: bool,
        confirming: Option<EventId>,
    ) {
        self.distribute_channel_targets(channel, members, None, false, confirming)
            .await;
        #[cfg(test)]
        self.trace_account_client(&self.identity.public(), || {
            "inline_fanout_offer_done".into()
        });
        if automatic_inline {
            self.distribute_channel_targets(file, members, None, false, None)
                .await;
        }
        #[cfg(test)]
        self.trace_account_client(&self.identity.public(), || {
            "inline_fanout_chunks_done".into()
        });
        let recipients: Vec<_> = members
            .iter()
            .filter(|member| member.user_id() != self.user_id())
            .cloned()
            .collect();
        let _ = self
            .replicate_to_post_office_targets_confirming(channel, recipients.clone(), confirming)
            .await;
        if automatic_inline {
            let _ = self
                .replicate_to_post_office_targets(file, recipients)
                .await;
        }
    }

    /// For a large channel, seed a few replicas and let member gossip plus
    /// anti-entropy complete the distribution. Small channels retain direct fanout.
    pub(in crate::node) async fn distribute_channel_message(
        self: &Arc<Self>,
        channel: ConversationId,
        members: &[PublicIdentity],
        event_id: EventId,
    ) {
        let started = Instant::now();
        let me = self.user_id();
        let peers: Vec<_> = members
            .iter()
            .filter(|member| member.user_id() != me)
            .filter_map(|member| {
                self.routing_peer(&member.user_id())
                    .filter(|peer| peer.public == *member)
            })
            .collect();
        let targets = select_channel_targets(
            peers,
            members.len(),
            usize::from(event_id.as_bytes()[0]),
            LARGE_CHANNEL_INITIAL_FANOUT,
        );
        let seeded = targets.len();
        // There are at most four targets (a small channel's other members) or
        // two (a large channel's seed replicas). Start them together so a
        // stalled handshake cannot block delivery to another reachable member.
        let direct = join_all(targets.iter().map(|peer| async {
            tokio::time::timeout(
                CHANNEL_RECOVERY_PEER_TIMEOUT,
                self.sync_and_confirm_custody(channel, event_id, peer),
            )
            .await
            .unwrap_or_default()
        }));
        let mut recipients: Vec<_> = members
            .iter()
            .filter(|member| member.user_id() != me)
            .cloned()
            .collect();
        let small_group = members.len() <= SMALL_CHANNEL_MEMBER_LIMIT && recipients.len() > 1;
        if small_group {
            prioritize_present_members(&mut recipients, &targets, started);
        }
        let relay = async {
            // A failed or slow mailbox must not suppress the next small-group
            // recipient. Keep live-chat admission and cancellation on this task.
            if small_group {
                publish_small_group(recipients.into_iter().map(|recipient| async move {
                    let _turn = self.live_mailbox_turns.enter(channel, &recipient).await;
                    let _ = self
                        .replicate_to_post_office_targets_confirming(
                            channel,
                            vec![recipient],
                            Some(event_id),
                        )
                        .await;
                }))
                .await;
            } else {
                let _ = self
                    .replicate_to_post_office_targets_confirming(
                        channel,
                        recipients,
                        Some(event_id),
                    )
                    .await;
            }
        };
        let (sent_frame_bytes, legacy_replies) = join_message_routes(direct, relay)
            .await
            .into_iter()
            .fold((0u64, 0usize), |(bytes, replies), (sent, replied)| {
                (bytes.saturating_add(sent), replies + usize::from(replied))
            });
        #[cfg(test)]
        {
            *self
                .channel_last_send
                .lock()
                .expect("channel send mutex not poisoned") = Some((seeded, sent_frame_bytes));
        }
        log::debug!(
            target: crate::postoffice::diagnostics::CHANNEL_FANOUT_TARGET,
            "channel_send_turn_completed targets={seeded} legacy_replies={legacy_replies}"
        );
        log::debug!(
            target: "mesh_talk::channel",
            "send conv={} members={} seeded={} confirmed={} sent_frame_bytes={} elapsed_ms={}",
            hex::encode(&channel.as_bytes()[..4]),
            members.len(),
            seeded,
            match self.channel_custody_count(channel, event_id) {
                Ok(count) => count.unwrap_or(0),
                Err(error) => { log::warn!("channel send custody observation deferred: {error}"); return; }
            },
            sent_frame_bytes,
            started.elapsed().as_millis(),
        );
    }

    /// Number of distinct other accepted member accounts with historical
    /// authenticated custody evidence. This never establishes delivery or reading.
    /// A sibling-authored row without synchronized evidence remains unknown.
    pub fn channel_custody_count(
        &self,
        channel: ConversationId,
        id: EventId,
    ) -> Result<Option<usize>, NodeError> {
        Ok(self
            .channel_custody_row(channel, id, &mut CustodyCertificateVerifier::default())?
            .0)
    }

    // Both counts describe the same row. Only the intrinsic certificate verifier
    // can survive into the next display row, even if the ID is repeated.
    fn channel_custody_row(
        &self,
        channel: ConversationId,
        id: EventId,
        verifier: &mut CustodyCertificateVerifier,
    ) -> Result<ChannelCustodyRow, NodeError> {
        let physical_member = {
            let book = self.channels.lock().expect("channels mutex");
            book.state(&channel)
                .is_some_and(|state| self.channel_identity_matches_account(state))
        };
        let local_device = self.user_id();
        let own_devices: HashSet<_> = self
            .linked_devices()
            .into_iter()
            .map(|device| device.public.user_id())
            .chain(std::iter::once(local_device.clone()))
            .collect();
        // One validated signed record supports both authorship predicates. Keep
        // it row-local so repeated IDs still observe intervening changes.
        let author = self
            .log
            .lock()
            .expect("log mutex")
            .get(&id)?
            .filter(|event| {
                event.conversation_id == channel
                    && matches!(event.kind, EventKind::Message | EventKind::FileManifest)
            })
            .map(|event| event.author.user_id());
        let own_local = author.as_deref() == Some(local_device.as_str());
        let own_signed = author
            .as_ref()
            .is_some_and(|device| own_devices.contains(device));
        if !own_signed
            && !self
                .received
                .lock()
                .expect("received mutex")
                .entry(id)?
                .is_some_and(|row| row.conversation == channel && own_devices.contains(&row.from))
        {
            return Ok((None, None));
        }
        let observations = self.channel_custody_observations(channel, id);
        if !physical_member {
            // Only signed negatives and an empty effective journal can establish
            // zero for account-private history without a physical grant.
            let confirmed =
                self.effective_channel_custody_peers(id, &observations, CustodyWitnessUse::Exact)?;
            let zero = (!observations.is_empty()
                && observations.iter().all(|meta| meta.tombstone)
                && confirmed.is_empty()
                && self.account_group_access(channel).is_ok_and(|access| {
                    matches!(
                        access.role,
                        super::AccountGroupRole::Owner | super::AccountGroupRole::Member
                    )
                }))
            .then_some(0);
            return Ok((zero, zero));
        }
        if !own_local && observations.is_empty() {
            return Ok((None, None));
        }
        let witnesses = self.channel_custody_witnesses(
            channel,
            id,
            &observations,
            verifier,
            CustodyWitnessUse::Exact,
        )?;
        if witnesses.principals.is_empty() && witnesses.unreadable {
            return Ok((None, None));
        }
        Ok((Some(witnesses.principals.len()), witnesses.post_offices))
    }

    /// One verified principal rule owns display, retry budgets and recheck peers.
    /// A certificate cannot expand a legacy device-only membership grant.
    pub(in crate::node) fn channel_custody_member_principal(
        &self,
        channel: ConversationId,
        member: &PublicIdentity,
        witnessed_account: Option<String>,
    ) -> Option<String> {
        if *member == self.identity.public()
            || self.certified_sibling(member)
            || self.device_is_post_office(member)
        {
            return None;
        }
        let account = self.account_id_for_device(member).or(witnessed_account);
        if account.as_deref() == Some(self.account_id().as_str()) {
            return None;
        }
        let book = self.channels.lock().expect("channels mutex");
        let state = book.state(&channel)?;
        if !book.replica_enabled(channel, &member.user_id()) {
            return None;
        }
        if state.members().contains(member) && state.is_accepted_member(&member.user_id()) {
            return match state
                .member_account_id(&member.user_id())
                .map(str::to_owned)
                .or(account)
            {
                Some(account) if account != self.account_id() => Some(format!("account:{account}")),
                Some(_) => None,
                None if state.owner_account_id().is_none() => {
                    Some(format!("device:{}", member.user_id()))
                }
                None => None,
            };
        }
        let account = account?;
        (state.owner_account_id().is_some()
            && state
                .accepted_member_accounts()
                .any(|accepted| accepted == account))
        .then(|| format!("account:{account}"))
    }

    fn channel_custody_repair_members(&self, channel: ConversationId) -> Vec<PublicIdentity> {
        // Legacy grants only cover the listed devices. An account roster
        // can additionally cover other devices of an accepted external account.
        let own = self.account_id();
        let (mut members, accounts) = {
            let book = self.channels.lock().expect("channels mutex");
            let Some(state) = book.state(&channel) else {
                return Vec::new();
            };
            let members = state.members().to_vec();
            if state.owner_account_id().is_none() {
                return members;
            }
            let accounts: HashSet<_> = state
                .accepted_member_accounts()
                .filter(|account| *account != own.as_str())
                .map(str::to_owned)
                .collect();
            (members, accounts)
        };
        if accounts.is_empty() {
            return members;
        }
        // The snapshot can rule out unrelated history. Resolve the exact
        // device and current membership again before adding any candidate.
        let device = |peer: &PublicIdentity| (peer.ed25519_pub, peer.x25519_pub);
        let mut seen: HashSet<_> = members.iter().map(device).collect();
        for proof in self.historical_peer_proofs() {
            let public = proof.public();
            if !proof.post_office
                && !seen.contains(&device(&public))
                && proof
                    .account_id()
                    .is_some_and(|account| accounts.contains(&account))
                && self
                    .channel_custody_member_principal(channel, &public, None)
                    .is_some()
            {
                seen.insert(device(&public));
                members.push(public);
            }
        }
        members
    }

    fn effective_channel_custody_peers(
        &self,
        id: EventId,
        observations: &[super::account_documents::AccountDocumentMeta],
        purpose: CustodyWitnessUse<'_>,
    ) -> Result<HashSet<String>, NodeError> {
        let mut confirmed = {
            let store = self.channel_custody.lock().expect("custody mutex");
            match purpose {
                CustodyWitnessUse::Exact => store.peers(id)?,
                CustodyWitnessUse::MemberRepair(page) => store.repair_peers(page, id)?,
            }
        };
        for meta in observations {
            if let super::account_documents::AccountDocumentKey::ChannelCustody { holder, .. } =
                &meta.key
            {
                if meta.tombstone {
                    confirmed.remove(holder);
                } else {
                    confirmed.insert(holder.clone());
                }
            }
        }
        Ok(confirmed)
    }

    fn channel_custody_witnesses(
        &self,
        channel: ConversationId,
        id: EventId,
        observations: &[super::account_documents::AccountDocumentMeta],
        verifier: &mut CustodyCertificateVerifier,
        purpose: CustodyWitnessUse<'_>,
    ) -> Result<CustodyWitnesses, NodeError> {
        let repair = matches!(purpose, CustodyWitnessUse::MemberRepair(_));
        let confirmed = self.effective_channel_custody_peers(id, observations, purpose)?;
        let members = self
            .channels
            .lock()
            .expect("channels mutex")
            .state(&channel)
            .map(|state| state.members().to_vec())
            .unwrap_or_default();
        // Member repair treats an unknown count and zero identically. A relay
        // supplies no member principal, so only display needs its readability
        // to distinguish an unknown zero. Each row selects its current document.
        let mut bindings = HashMap::new();
        for chunk in observations.chunks(super::media_store::PRESENCE_BATCH) {
            // Repair already shares immutable member bodies and skips relays.
            // Display can share the SQL lookup, never a body or a permission.
            let locators = if !repair && chunk.len() > 1 {
                self.account_documents
                    .lock()
                    .expect("documents mutex")
                    .custody_locators(chunk)
            } else {
                None
            };
            for meta in chunk.iter().filter(|meta| !meta.tombstone) {
                let super::account_documents::AccountDocumentKey::ChannelCustody { holder, .. } =
                    &meta.key
                else {
                    continue;
                };
                if repair && holder.starts_with("relay:") {
                    continue;
                }
                let binding = self.channel_custody_holder_binding_with_verifier(
                    &meta.key,
                    verifier,
                    locators.as_ref(),
                );
                bindings.insert(holder.as_str(), binding);
            }
        }
        let unreadable = bindings.values().any(Option::is_none);
        // A relay can have only a local journal entry. Count it after applying
        // signed negatives, but keep an unreadable positive relay unknown.
        let post_offices = (!repair
            && !bindings
                .iter()
                .any(|(holder, binding)| holder.starts_with("relay:") && binding.is_none()))
        .then(|| {
            confirmed
                .iter()
                .filter(|peer| peer.starts_with("relay:"))
                .count()
        });
        let principals = confirmed
            .into_iter()
            .filter_map(|device| {
                if device.starts_with("relay:") {
                    return None;
                }
                if let Some(binding) = bindings.get(device.as_str()) {
                    let (holder, account) = binding.as_ref()?;
                    return self.channel_custody_member_principal(channel, holder, account.clone());
                }
                let member = members.iter().find(|member| member.user_id() == device)?;
                self.channel_custody_member_principal(channel, member, None)
            })
            .collect();
        Ok(CustodyWitnesses {
            principals,
            unreadable,
            post_offices,
        })
    }

    /// Observe at most 256 message rows in input order, preserving unknown counts.
    pub fn channel_custody_counts(
        &self,
        channel: ConversationId,
        ids: &[EventId],
    ) -> Result<ChannelCustodyCounts, NodeError> {
        if ids.len() > 256 {
            return Err(NodeError::InvalidInput(
                "at most 256 message ids are allowed".into(),
            ));
        }
        let mut counts = Vec::with_capacity(ids.len());
        let mut verifier = CustodyCertificateVerifier::default();
        for id in ids {
            #[cfg(test)]
            self.trace_account_client(&self.identity.public(), || {
                "custody_batch_before_row".into()
            });
            counts.push(self.channel_custody_row(channel, *id, &mut verifier)?);
        }
        Ok(counts)
    }

    /// Historical exact-wrapper custody confirmed by post offices, separate
    /// from member-copy targets used by recovery and replication policy.
    pub fn channel_post_office_custody_count(
        &self,
        channel: ConversationId,
        id: EventId,
    ) -> Result<Option<usize>, NodeError> {
        Ok(self
            .channel_custody_row(channel, id, &mut CustodyCertificateVerifier::default())?
            .1)
    }

    async fn sync_and_confirm_custody(
        self: &Arc<Self>,
        channel: ConversationId,
        event_id: EventId,
        peer: &PeerRecord,
    ) -> (u64, bool) {
        let mut legacy_reply = false;
        let mut bytes = 0u64;
        for tick in 0..CHANNEL_FANOUT_PEER_TURNS {
            let Ok(turn) = self
                .sync_and_confirm_custody_observed(channel, event_id, peer, &mut legacy_reply)
                .await
            else {
                break;
            };
            bytes = bytes.saturating_add(turn.bytes);
            if turn.complete || turn.limited {
                break;
            }
            self.schedule_channel_recovery(channel);
            if tick + 1 < CHANNEL_FANOUT_PEER_TURNS {
                // A bounded successful continuation is active work, not retry
                // backoff. Yield without delaying exact custody publication.
                tokio::task::yield_now().await;
            }
        }
        (bytes, legacy_reply)
    }

    async fn sync_and_confirm_custody_admitted(
        self: &Arc<Self>,
        channel: ConversationId,
        event_id: EventId,
        peer: &PeerRecord,
    ) -> Result<ChannelSyncTurn, super::session::SessionError> {
        self.sync_and_confirm_custody_observed(channel, event_id, peer, &mut false)
            .await
    }

    // Explicit group publications can require the peer's exact Have to
    // authorize locally authored descendants. A range summary cannot prove
    // that closure. Choose the existing bounded Have turn before negotiation,
    // never as a retry after a remote limit, error or incomplete exchange.
    async fn publish_group_turn(
        &self,
        connection: &mut crate::transport::SecureChannel<tokio::net::TcpStream>,
        store: &std::sync::Mutex<super::privacy_sync::GuardedSyncStore<'_>>,
        channel: ConversationId,
        legacy_reply: &mut bool,
    ) -> Result<super::session::SyncTurnOutcome, super::session::SessionError> {
        if !self.network_assistance().shares_messages()
            && !self.certified_sibling(connection.peer_identity())
        {
            let report =
                super::session::request_legacy_turn_paged(connection, store, channel).await?;
            return Ok(super::session::SyncTurnOutcome {
                report,
                complete: true,
                limited: false,
            });
        }
        super::session::request_sync_turn_paged_observed(
            connection,
            store,
            channel,
            legacy_reply,
            &mut super::session::range_sync::RequestPhase::Probe,
        )
        .await
    }

    async fn sync_and_confirm_custody_observed(
        self: &Arc<Self>,
        channel: ConversationId,
        event_id: EventId,
        peer: &PeerRecord,
        legacy_reply: &mut bool,
    ) -> Result<ChannelSyncTurn, super::session::SessionError> {
        // An ordinary dial can own this endpoint while it waits for common
        // TCP capacity. Let the live turn reach its reserved send slot after
        // that owner retires, within the existing per-peer fanout deadline.
        let mut conn = if super::session_pool::is_live_chat() {
            self.privacy_delivery_sync_dial_with_reuse(peer.addr, &peer.public)
                .await?
                .0
        } else {
            self.privacy_sync_dial(peer.addr, &peer.public).await?
        };
        let before = conn.sent_frame_bytes();
        let store = self.sync_store(conn.peer_identity());
        let _reception = self
            .request_reception_scope(&store, &conn)
            .ok_or(crate::transport::TransportError::AdmissionDenied)?;
        let round = self
            .publish_group_turn(&mut conn, &store, channel, legacy_reply)
            .await;
        self.dispatch_received_sync_work(&store);
        if let Ok(outcome) = &round
            && !outcome.complete
        {
            // A bounded turn is not a failed exchange or proof about one exact
            // message. Retire its captured view before asking for fresh custody.
            let bytes = conn.sent_frame_bytes().saturating_sub(before);
            let continue_history = !outcome.limited;
            drop(_reception);
            drop(store);
            self.recycle_sync_channel(conn);
            self.recheck_channel_custody_peer(channel, event_id, peer)
                .await;
            return Ok(ChannelSyncTurn {
                bytes,
                complete: false,
                limited: !continue_history,
            });
        }
        if let Err(error) = round {
            // A failed whole-history exchange cannot establish completion. Its
            // partially consumed connection and reception capacity must retire
            // before an independent exact-message query can be admitted.
            drop(_reception);
            drop(store);
            drop(conn);
            // A locally invalidated history view says nothing about this
            // peer's retained copy. Query it independently, just as for an
            // incomplete reconciliation, without acknowledging the failed round.
            if matches!(
                error,
                super::session::SessionError::NoProgress
                    | super::session::SessionError::Store(LogError::StaleCursor)
            ) {
                self.recheck_channel_custody_peer(channel, event_id, peer)
                    .await;
            }
            return Err(error);
        }
        let reusable = {
            match request_durable_have(&mut conn, channel, event_id).await {
                Ok(held) => {
                    if held {
                        let _ = self.publish_and_record_channel_custody(
                            channel,
                            event_id,
                            &peer.public,
                            true,
                            false,
                        );
                    }
                    true
                }
                Err(_) => false,
            }
        };
        let bytes = conn.sent_frame_bytes().saturating_sub(before);
        if reusable {
            self.recycle_sync_channel(conn);
        }
        Ok(ChannelSyncTurn {
            bytes,
            complete: true,
            limited: false,
        })
    }

    /// Periodically verify one old claim without first syncing the missing
    /// event back to that peer. A negative answer retracts the displayed copy;
    /// the normal retry queue may subsequently restore and reconfirm it.
    async fn recheck_one_channel_custody(
        &self,
        cursor: usize,
        after: &mut HashMap<ConversationId, (u64, EventId)>,
        cycles: &mut HashMap<ConversationId, usize>,
    ) {
        let result: Result<(), NodeError> = async {
            let me = self.user_id();
            let author =
                crate::eventlog::event::Author::from_ed25519(self.identity.public().ed25519_pub);
            let mut channels: Vec<_> = {
                let book = self.channels.lock().expect("channels mutex not poisoned");
                book.channel_ids()
                    .into_iter()
                    .filter(|channel| {
                        book.state(channel)
                            .is_some_and(|state| state.is_member(&me) && !state.is_dissolved())
                    })
                    .collect()
            };
            if channels.is_empty() {
                return Ok(());
            }
            channels.sort_unstable_by_key(|channel| *channel.as_bytes());
            let channel = channels[cursor % channels.len()];
            let previous = after.get(&channel).copied();
            let Some((lamport, event_id)) = self
                .log
                .lock()
                .expect("log mutex not poisoned")
                .message_keys_after(channel, author, previous, 1)?
                .into_iter()
                .next()
            else {
                return Ok(());
            };
            let cycle = advance_custody_cursor(channel, (lamport, event_id), after, cycles);
            let confirmed = self.effective_channel_custody_peers(
                event_id,
                &self.channel_custody_observations(channel, event_id),
                CustodyWitnessUse::Exact,
            )?;
            if confirmed.is_empty() {
                return Ok(());
            }
            let members = self.channel_custody_repair_members(channel);
            let peers = members
                .iter()
                .filter(|member| {
                    confirmed.contains(&member.user_id())
                        && self
                            .channel_custody_member_principal(channel, member, None)
                            .is_some()
                })
                .filter_map(|member| {
                    self.routing_peer(&member.user_id())
                        .filter(|peer| peer.public == *member)
                })
                .collect();
            let peer = select_custody_peer(peers, cycle);
            let Some(peer) = peer else { return Ok(()) };
            self.recheck_channel_custody_peer(channel, event_id, &peer)
                .await;

            Ok(())
        }
        .await;
        if let Err(error) = result {
            log::warn!("recheck_one_channel_custody deferred after storage failure: {error}");
        }
    }

    /// The authenticated reply is separate from successful local publication.
    /// No reply must stay distinguishable from an explicit absence.
    pub(in crate::node) async fn recheck_channel_custody_peer(
        &self,
        channel: ConversationId,
        event_id: EventId,
        peer: &PeerRecord,
    ) -> Option<bool> {
        self.probe_channel_custody_peer(channel, event_id, peer, CustodyProbe::Recheck)
            .await
    }

    fn sibling_custody_route(&self, public: &PublicIdentity, account: &str) -> Option<PeerRecord> {
        self.routing_peer(&public.user_id()).filter(|peer| {
            peer.public == *public
                && !peer.post_office
                && peer.account_id.as_deref() == Some(account)
        })
    }

    async fn probe_channel_custody_peer(
        &self,
        channel: ConversationId,
        event_id: EventId,
        peer: &PeerRecord,
        probe: CustodyProbe,
    ) -> Option<bool> {
        let check = async {
            let mut dial = self.privacy_sync_dial(peer.addr, &peer.public).await;
            // History can occupy all sibling sockets while the first report is
            // missing. The denied dial released its permits and sent no query.
            // A release only allows one fresh admission under this turn's deadline.
            if matches!(probe, CustodyProbe::MissingSiblingReport)
                && dial
                    .as_ref()
                    .is_err_and(super::session_pool::DialFailure::peer_busy)
            {
                #[cfg(test)]
                self.trace_account_client(&peer.public, || "custody_probe_peer_capacity".into());
                if !self.sessions.wait_for_peer_socket(&peer.public).await
                    || self.runtime_work.is_closed()
                    || !self.certified_sibling(&peer.public)
                    || self
                        .sibling_custody_route(&peer.public, &self.account_id())
                        .is_none_or(|current| current.addr != peer.addr)
                    || !self
                        .channel_custody_observations(channel, event_id)
                        .is_empty()
                {
                    return None;
                }
                dial = self.privacy_sync_dial(peer.addr, &peer.public).await;
            }
            // Exact custody uses the responder's qualified prepared-view entry
            // point independently of any range continuation on this session.
            let mut conn = match dial {
                Ok(conn) => conn,
                Err(_error) => {
                    #[cfg(test)]
                    self.trace_account_client(&peer.public, || {
                        format!("custody_probe_failed stage=dial error={_error}")
                    });
                    return None;
                }
            };
            let held = match request_durable_have(&mut conn, channel, event_id).await {
                Ok(held) => held,
                Err(_error) => {
                    #[cfg(test)]
                    self.trace_account_client(&peer.public, || {
                        format!("custody_probe_failed stage=query error={_error}")
                    });
                    return None;
                }
            };
            #[cfg(test)]
            self.trace_account_client(&peer.public, || format!("custody_probe_result held={held}"));
            self.recycle_sync_channel(conn);
            Some(held)
        };
        let Ok(Some(held)) = tokio::time::timeout(CHANNEL_RECOVERY_PEER_TIMEOUT, check).await
        else {
            #[cfg(test)]
            self.trace_account_client(&peer.public, || "custody_probe_unconfirmed".into());
            return None;
        };
        let _result =
            self.publish_and_record_channel_custody(channel, event_id, &peer.public, held, false);
        #[cfg(test)]
        self.trace_account_client(&peer.public, || match _result {
            Ok(changed) => format!("custody_probe_recorded changed={changed}"),
            Err(error) => format!("custody_probe_failed stage=publish_and_record error={error}"),
        });
        Some(held)
    }

    /// Retry one insufficiently replicated own message per tick. The event log is
    /// the durable pending queue, so a restart cannot forget local-only messages.
    /// Alternate competing replication and missing-report work across message
    /// scan cycles. Return at most one read-only query instead of a replication
    /// exchange, preserving the existing recovery slot and peer rotation.
    #[cfg(test)]
    pub(in crate::node) async fn retry_one_channel_custody(
        self: &Arc<Self>,
        cursor: usize,
        after: &mut HashMap<ConversationId, (u64, EventId)>,
        cycles: &mut HashMap<ConversationId, usize>,
    ) -> Option<(ConversationId, EventId, PeerRecord)> {
        // Existing real-protocol controls own the legacy position/cycle maps.
        // Adapt only this test-facing call; production retains typed cursors.
        let mut cursors: HashMap<_, _> = after
            .iter()
            .map(|(channel, key)| {
                (
                    *channel,
                    CustodyRetryCursor {
                        after: Some(*key),
                        cycle: cycles.get(channel).copied().unwrap_or(0),
                        ..Default::default()
                    },
                )
            })
            .collect();
        for (channel, cycle) in cycles.iter() {
            cursors
                .entry(*channel)
                .or_insert_with(|| CustodyRetryCursor {
                    cycle: *cycle,
                    ..Default::default()
                });
        }
        let report = self
            .retry_channel_custody_turn(
                cursor,
                &mut cursors,
                1,
                &mut CustodyRetryProgress::default(),
            )
            .await;
        for (channel, state) in cursors {
            if let Some(key) = state.after {
                after.insert(channel, key);
                cycles.insert(channel, state.cycle);
            }
        }
        report
    }

    async fn retry_channel_custody_turn(
        self: &Arc<Self>,
        cursor: usize,
        cursors: &mut HashMap<ConversationId, CustodyRetryCursor>,
        generation: u64,
        progress: &mut CustodyRetryProgress,
    ) -> Option<(ConversationId, EventId, PeerRecord)> {
        let mut selected_channel = None;
        let mut quiet_turn = false;
        let mut active_channels = Vec::new();
        let result: Result<Option<(ConversationId, EventId, PeerRecord)>, NodeError> = async {
            let me = self.user_id();
            active_channels = {
                let book = self.channels.lock().expect("channels mutex not poisoned");
                book.channel_ids()
                    .into_iter()
                    .filter_map(|id| {
                        let state = book.state(&id)?;
                        (state.is_member(&me) && !state.is_dissolved()).then_some(id)
                    })
                    .collect()
            };
            if active_channels.is_empty() {
                progress.quiet_complete = true;
                return Ok(None);
            }
            active_channels.sort_unstable_by_key(|channel| *channel.as_bytes());
            cursors.retain(|id, _| {
                active_channels
                    .binary_search_by(|value| value.as_bytes().cmp(id.as_bytes()))
                    .is_ok()
            });
            let now = tokio::time::Instant::now();
            let Some(channel) = active_channels
                .iter()
                .cycle()
                .skip(cursor % active_channels.len())
                .take(active_channels.len())
                .copied()
                .find(|id| {
                    cursors.get(id).is_none_or(|state| {
                        state.generation != generation
                            || (!state.complete && state.retry_at.is_none_or(|at| at <= now))
                    })
                })
            else {
                quiet_turn = true;
                return Ok(None);
            };
            selected_channel = Some(channel);
            let state = cursors.entry(channel).or_default();
            if state.generation != generation {
                state.generation = generation;
                state.restart_sweep();
                state.retry_at = None;
                state.backoff.reset();
            }
            let author =
                crate::eventlog::event::Author::from_ed25519(self.identity.public().ed25519_pub);
            let mut candidates = {
                let log = self.log.lock().expect("log mutex not poisoned");
                log.message_keys_after(channel, author, state.after, CHANNEL_CUSTODY_SCAN_PER_TICK)?
            };
            state.trim_to_sweep(&mut candidates);
            if candidates.is_empty() {
                // The common epilogue still checks every active channel and
                // its generation before the owner can park.
                state.complete = true;
                quiet_turn = true;
                return Ok(None);
            }
            let members = self.channel_custody_repair_members(channel);
            let short_page = candidates.len() < CHANNEL_CUSTODY_SCAN_PER_TICK;
            let mut covered = false;
            // A read-only custody report does not require a physical group grant.
            // Pairing's current full-device/account binding selects the endpoint;
            // the ordinary durable-have responder still owns original visibility.
            let own_account = self.account_id();
            let report_peers: Vec<_> = self
                .linked_devices()
                .into_iter()
                .filter(|device| {
                    device.public != self.identity.public()
                        && device.certificate.verify()
                        && device.certificate.account_ed25519_pub
                            == self.account.public().ed25519_pub
                        && device.certificate.device_ed25519_pub == device.public.ed25519_pub
                })
                .filter_map(|device| self.sibling_custody_route(&device.public, &own_account))
                .collect();
            // This page only schedules work. Route changes wake the owner and a
            // selected transfer still resolves its exact member route below.
            let mut eligible_principals = HashSet::new();
            let mut reachable_members = Vec::new();
            for member in &members {
                if let Some(principal) =
                    self.channel_custody_member_principal(channel, member, None)
                {
                    eligible_principals.insert(principal.clone());
                    if let Some(peer) = self.routing_peer(&member.user_id())
                        && peer.public == *member
                    {
                        reachable_members.push((principal, peer));
                    }
                }
            }
            let target = eligible_principals.len().min(2);
            let mut missing_report = None;
            let mut verifier = CustodyCertificateVerifier {
                repair_bindings: Some(HashMap::new()),
                ..Default::default()
            };
            let mut peer_page = RepairPeerPage::default();
            for (index, &key) in candidates.iter().enumerate() {
                if !reachable_members.is_empty() && index.is_multiple_of(RepairPeerPage::WIDTH) {
                    let end = (index + RepairPeerPage::WIDTH).min(candidates.len());
                    peer_page = self
                        .channel_custody
                        .lock()
                        .expect("custody mutex")
                        .repair_page(&candidates[index..end])?;
                }
                // Advance fair scheduling before any attempt, while retaining
                // the generation's original boundary across quiet pages.
                let (cycle, reached) = state.advance(key);
                covered |= reached;
                let event_id = key.1;
                let (report_first, report_cycle) = custody_retry_order(cycle);
                let need_report = !report_peers.is_empty() && missing_report.is_none();
                if !need_report && reachable_members.is_empty() {
                    continue;
                }
                let observations = self.channel_custody_observations(channel, event_id);
                if need_report && observations.is_empty() {
                    missing_report = select_custody_peer(report_peers.clone(), cycle)
                        .map(|peer| (channel, event_id, peer));
                }
                if reachable_members.is_empty() {
                    continue;
                }
                let principals = self
                    .channel_custody_witnesses(
                        channel,
                        event_id,
                        &observations,
                        &mut verifier,
                        CustodyWitnessUse::MemberRepair(&mut peer_page),
                    )?
                    .principals;
                let peers: Vec<_> = reachable_members
                    .iter()
                    .filter(|(principal, _)| !principals.contains(principal))
                    .map(|(_, peer)| peer.clone())
                    .collect();
                // This page already selected locally authored messages/manifests.
                // Current verified external holders can suppress a redundant repair
                // without reading the payload. Report/display and actual transfers
                // still have their own source and authority checks.
                if peers.is_empty()
                    || (principals.len() >= target
                        && self
                            .channels
                            .lock()
                            .expect("channels mutex")
                            .state(&channel)
                            .is_some_and(|state| self.channel_identity_matches_account(state)))
                {
                    continue;
                }
                let competing_report = missing_report
                    .as_ref()
                    .is_some_and(|(_, report_event, _)| *report_event == event_id);
                let peer_cycle = if competing_report {
                    report_cycle
                } else {
                    cycle
                };
                if let Some(peer) = select_custody_peer(peers, peer_cycle) {
                    if competing_report && report_first {
                        return Ok(select_custody_peer(report_peers.clone(), report_cycle)
                            .map(|peer| (channel, event_id, peer)));
                    }
                    // The page snapshot only rules out unneeded reads. Recheck
                    // current replica policy and the route before selecting work.
                    if self
                        .channel_custody_member_principal(channel, &peer.public, None)
                        .is_none_or(|principal| principals.contains(&principal))
                    {
                        continue;
                    }
                    let Some(peer) = self
                        .routing_peer(&peer.public.user_id())
                        .filter(|current| current.public == peer.public)
                    else {
                        continue;
                    };
                    let _ = tokio::time::timeout(
                        CHANNEL_RECOVERY_PEER_TIMEOUT,
                        self.sync_and_confirm_custody(channel, event_id, &peer),
                    )
                    .await;
                    return Ok(None);
                }
            }
            quiet_turn = missing_report.is_none();
            state.complete = quiet_turn && (short_page || covered);
            progress.quiet_complete = active_channels.iter().all(|id| {
                cursors
                    .get(id)
                    .is_some_and(|state| state.generation == generation && state.complete)
            });
            Ok(missing_report)
        }
        .await;
        if !quiet_turn
            && let Some(channel) = selected_channel
            && let Some(state) = cursors.get_mut(&channel)
        {
            // A selected exchange/report or failed classification does not
            // certify a quiet pass. Resume fairly from its committed position.
            state.restart_sweep();
            state.retry_at = Some(
                tokio::time::Instant::now()
                    + state
                        .backoff
                        .next_delay_capped(0, CHANNEL_CUSTODY_QUIET_INTERVAL),
            );
            progress.quiet_complete = false;
        }
        // Only blocked peers wait. Untouched groups and unfinished local pages
        // retain prompt continuation; a new semantic generation bypasses waits.
        let now = tokio::time::Instant::now();
        let mut next = None;
        let mut complete = result.is_ok();
        for channel in active_channels {
            let state = cursors
                .get(&channel)
                .filter(|state| state.generation == generation);
            if state.is_some_and(|state| state.complete) {
                continue;
            }
            complete = false;
            let delay = state
                .and_then(|state| state.retry_at)
                .filter(|at| *at > now)
                .map_or(CHANNEL_RECOVERY_INTERVAL, |at| at.duration_since(now));
            next = Some(next.map_or(delay, |previous: Duration| previous.min(delay)));
        }
        progress.quiet_complete = complete;
        progress.retry_after = next;
        match result {
            Ok(report) => report,
            Err(error) => {
                log::warn!("channel custody recovery deferred: {error}");
                None
            }
        }
    }

    async fn distribute_channel_targets(
        self: &Arc<Self>,
        channel: ConversationId,
        members: &[PublicIdentity],
        fanout: Option<usize>,
        replicate_to_post_office: bool,
        confirming: Option<EventId>,
    ) -> bool {
        self.distribute_channel_targets_outcome(
            channel,
            members,
            fanout,
            replicate_to_post_office,
            confirming,
            None,
        )
        .await
        .progress()
            != FanoutProgress::Complete
    }

    /// Sharing-off must still publish this device's own public preference.
    /// This supplements reconciliation; its exact Have never completes other
    /// pending group effects or grants access to another author's history.
    async fn publish_own_replica_preference(
        &self,
        channel: ConversationId,
        peer: &PeerRecord,
    ) -> Result<(), super::session::SessionError> {
        let own_device = self.user_id();
        let current = || {
            let book = self.channels.lock().expect("channels mutex");
            let event = book.disabled_replica_preference_event(channel, &own_device)?;
            let state = book.state(&channel)?;
            (!state.is_dissolved()
                && state.is_accepted_member(&own_device)
                && state.is_accepted_member(&peer.public.user_id())
                && state.members().contains(&peer.public)
                && state.members().contains(&self.identity.public()))
            .then_some(event)
        };
        let Some(event_id) = current() else {
            return Ok(());
        };
        let Some(event) = self.log.lock().expect("log mutex").get(&event_id)? else {
            return Err(super::session::SessionError::ResourceUnavailable);
        };
        if event.conversation_id != channel
            || event.kind != EventKind::ChannelReplica
            || event.author.ed25519_pub() != &self.identity.public().ed25519_pub
            || event.ciphertext != [0]
        {
            return Err(super::session::SessionError::ResourceUnavailable);
        }
        let permitted = || -> Result<bool, super::session::SessionError> {
            if current() != Some(event_id) {
                return Ok(false);
            }
            let projection = self
                .account_group_projection(channel)
                .map_err(|_| super::session::SessionError::ResourceUnavailable)?;
            if projection.authority.current_event().is_none() {
                return Ok(true);
            }
            let Some(proof) = self
                .historical_author(&peer.public.ed25519_pub)
                .filter(|proof| proof.public() == peer.public)
            else {
                return Ok(false);
            };
            Ok(projection
                .authority
                .grant_for_device(&peer.public, &proof)
                .is_some()
                && projection
                    .authority
                    .grant_for_device(&self.identity.public(), &self.own_group_proof())
                    .is_some())
        };
        if !permitted()? {
            return Err(super::session::SessionError::ResourceUnavailable);
        }
        let mut connection = self.privacy_sync_dial(peer.addr, &peer.public).await?;
        if !permitted()? {
            return Err(super::session::SessionError::ResourceUnavailable);
        }
        let _stored = super::session::push_signed_record(&mut connection, &event).await?;
        if !permitted()? {
            return Err(super::session::SessionError::ResourceUnavailable);
        }
        // No fanout completion or effective preference is inferred here. A
        // missing parent/unsupported peer leaves the original retry work intact.
        self.recycle_sync_channel(connection);
        Ok(())
    }

    async fn distribute_channel_targets_outcome(
        self: &Arc<Self>,
        channel: ConversationId,
        members: &[PublicIdentity],
        fanout: Option<usize>,
        replicate_to_post_office: bool,
        confirming: Option<EventId>,
        replay: Option<&ControlReplayTargets>,
    ) -> ChannelDistributionOutcome {
        let failed = std::sync::atomic::AtomicBool::new(false);
        let more = std::sync::atomic::AtomicBool::new(false);
        let limited = std::sync::atomic::AtomicBool::new(false);
        let result: Result<bool, NodeError> =
            async {
                let me = self.user_id();
                let peers: Vec<PeerRecord> = members
                    .iter()
                    .filter_map(|member| {
                        let device = member.user_id();
                        if device == me || replay.is_some_and(|targets| targets.direct_done(member)) {
                            return None;
                        }
                        self.routing_peer(&device)
                            .filter(|peer| peer.public == *member)
                    })
                    .collect();
                let targets = if let Some(limit) = fanout {
                    let start = self
                        .log
                        .lock()
                        .expect("log mutex not poisoned")
                        .conversation_len(&channel)?
                        .wrapping_add(self.identity.public().ed25519_pub[0] as usize);
                    select_channel_targets(peers, members.len(), start, limit)
                } else {
                    peers
                };
                // Controls still reach every routed member, but a stalled route must
                // neither block healthy members nor create an unbounded dial burst.
                let deferred = std::sync::atomic::AtomicBool::new(false);
                let direct = async { stream::iter(targets)
                .for_each_concurrent(CHANNEL_CONTROL_FANOUT_CONCURRENCY, |peer| {
                    let deferred = &deferred;
                    let failed = &failed;
                    let more = &more;
                    let limited = &limited;
                    async move {
                        let result = tokio::time::timeout(CHANNEL_RECOVERY_PEER_TIMEOUT, async {
                            self.publish_own_replica_preference(channel, &peer).await?;
                            let mut exchange = super::session_pool::SyncExchange::default();
                            for turn in 0..CHANNEL_FANOUT_PEER_TURNS {
                                let continuing = std::sync::atomic::AtomicBool::new(false);
                                let result = if let Some(event) = confirming {
                                    self.sync_and_confirm_custody_admitted(channel, event, &peer)
                                        .await
                                        .map(|turn| {
                                            #[cfg(test)]
                                            self.trace_account_client(&peer.public, || format!(
                                                "control_fanout_custody complete={} limited={}",
                                                turn.complete, turn.limited
                                            ));
                                            if !turn.complete {
                                                if turn.limited { limited } else { &continuing }
                                                    .store(
                                                        true,
                                                        std::sync::atomic::Ordering::Relaxed,
                                                    );
                                            }
                                        })
                                } else {
                                    let (mut ch, origin) = exchange.dial(self, &peer).await?;
                                    let store = self.sync_store(ch.peer_identity());
                                    let _reception = self
                                        .request_reception_scope(&store, &ch)
                                        .ok_or(crate::transport::TransportError::AdmissionDenied)?;
                                    let round = self.publish_group_turn(
                                        &mut ch, &store, channel, &mut false,
                                    )
                                    .await;
                                    #[cfg(test)]
                                    if let Ok(report) = &round {
                                        self.trace_account_client(&peer.public, || format!(
                                            "control_fanout_scope scope={channel:?} turn={turn} applied={} complete={} limited={}", report.applied, report.complete, report.limited,
                                        ));
                                    }
                                    if round.as_ref().is_ok_and(|outcome| !outcome.complete) {
                                        // Preserve the existing fanout ticket across a
                                        // successful bounded turn with more work.
                                        if round.as_ref().is_ok_and(|turn| turn.limited) {
                                            limited
                                        } else {
                                            &continuing
                                        }
                                        .store(true, std::sync::atomic::Ordering::Relaxed);
                                    }
                                    self.dispatch_received_sync_work(&store);
                                    #[cfg(test)]
                                    self.trace_account_client(&peer.public, || {
                                        match &round {
                                        Ok(turn) if turn.complete => "control_fanout_round_ok",
                                        Ok(turn) if turn.limited => "control_fanout_round_limited",
                                        Ok(_) => "control_fanout_round_more",
                                        Err(super::session::SessionError::Store(
                                            LogError::StaleCursor,
                                        )) => "control_fanout_round_stale",
                                        Err(error)
                                            if super::session_pool::retryable_sync_error(error) =>
                                        {
                                            "control_fanout_round_failed kind=transport_closed"
                                        }
                                        Err(super::session::SessionError::Transport(_)) => {
                                            "control_fanout_round_failed kind=transport"
                                        }
                                        Err(super::session::SessionError::Store(_)) => {
                                            "control_fanout_round_failed kind=store"
                                        }
                                        Err(super::session::SessionError::Serialization(_)) => {
                                            "control_fanout_round_failed kind=serialization"
                                        }
                                        Err(super::session::SessionError::UnexpectedMessage) => {
                                            "control_fanout_round_failed kind=unexpected_message"
                                        }
                                        Err(super::session::SessionError::NoProgress) => {
                                            "control_fanout_round_failed kind=no_progress"
                                        }
                                        Err(super::session::SessionError::ResourceUnavailable | super::session::SessionError::ShortCustodyUnsupported) => {
                                            "control_fanout_round_failed kind=resource_unavailable"
                                        }
                                    }
                                    .into()
                                    });
                                    if turn + 1 < CHANNEL_FANOUT_PEER_TURNS
                                        && round.as_ref().is_err_and(|error| exchange.retry_closed(origin, error))
                                    {
                                        // A remote close can race pooled liveness checking.
                                        // Spend one existing turn on a fresh authenticated
                                        // stream before deferring this committed fanout.
                                        drop(ch);
                                        #[cfg(test)]
                                        self.trace_account_client(&peer.public, || {
                                            "control_fanout_retry_fresh".into()
                                        });
                                        tokio::task::yield_now().await;
                                        continue;
                                    }
                                    if round.as_ref().is_err_and(|error| {
                                        !matches!(
                                            error,
                                            super::session::SessionError::Transport(
                                                crate::transport::TransportError::AdmissionDenied
                                            )
                                        )
                                    }) {
                                        failed.store(true, std::sync::atomic::Ordering::Relaxed);
                                    }
                                    if let Some(targets) = replay
                                        && round.as_ref().is_ok_and(|r| r.complete && !r.limited && r.rejected.is_empty())
                                    {
                                        targets.finish_direct(&peer.public);
                                    }
                                    if round.is_ok() {
                                        self.recycle_sync_channel(ch);
                                    } else if round.as_ref().is_err_and(|error| {
                                        matches!(
                                            error,
                                            super::session::SessionError::Store(
                                                LogError::StaleCursor
                                            )
                                        ) || super::session_pool::retryable_sync_error(error)
                                    }) {
                                        // A changed local view or closed remote session did
                                        // not finish this round. Keep the journal ticket
                                        // for a fresh view through the existing backoff.
                                        deferred.store(true, std::sync::atomic::Ordering::Relaxed);
                                    }
                                    Ok::<(), super::session::SessionError>(())
                                };
                                if result.is_ok()
                                    && continuing.load(std::sync::atomic::Ordering::Relaxed)
                                {
                                    if turn + 1 < CHANNEL_FANOUT_PEER_TURNS {
                                        // Preserve the four-turn owner budget while
                                        // advancing preparation/comparison promptly.
                                        tokio::task::yield_now().await;
                                        continue;
                                    }
                                    more.store(true, std::sync::atomic::Ordering::Relaxed);
                                }
                                return result;
                            }
                            unreachable!("finite peer turn batch returns its final result")
                        })
                        .await;
                        if !matches!(
                            &result,
                            Ok(Ok(()))
                                | Ok(Err(super::session::SessionError::Transport(
                                    crate::transport::TransportError::AdmissionDenied
                                )))
                        ) {
                            failed.store(true, std::sync::atomic::Ordering::Relaxed);
                        }
                        if result.is_err() {
                            // Expiry cancels unfinished work; it cannot retire
                            // the existing committed group fanout revision.
                            deferred.store(true, std::sync::atomic::Ordering::Relaxed);
                        }
                        if let Ok(Err(error)) = result
                            && (matches!(
                                &error,
                                super::session::SessionError::NoProgress
                                    | super::session::SessionError::ResourceUnavailable
                                    | super::session::SessionError::Store(LogError::StaleCursor)
                            ) || super::session_pool::retryable_sync_error(&error)
                                || matches!(&error, super::session::SessionError::Transport(error)
                                    if super::session_pool::local_capacity_busy(error)))
                        {
                            deferred.store(true, std::sync::atomic::Ordering::Relaxed);
                        }
                    }
                }).await };
                let mut history_refused = false;
                let relay = async {
                    if !replicate_to_post_office {
                        return;
                    }
                    let recipients: Vec<_> = members
                        .iter()
                        .filter(|member| member.user_id() != me)
                        .cloned()
                        .collect();
                    if recipients.is_empty() {
                        return;
                    }
                    let mut publish = std::pin::pin!(self.replicate_to_post_office_targets_observing(
                        channel, recipients, confirming, Some(&failed), replay,
                    ));
                    // Only the initiating account request bypasses the history
                    // budget. Yield its unfinished relay work to the same journal
                    // revision without cancelling direct delivery or blaming a peer.
                    let result = if confirming.is_some() && replay.is_none()
                        && let Some(until) = super::session_pool::live_chat_deadline()
                    {
                        let Some(result) = super::route_timing::poll_before(
                            until.into(), publish.as_mut(),
                        ).await else {
                            deferred.store(true, std::sync::atomic::Ordering::Relaxed);
                            return;
                        };
                        result
                    } else {
                        publish.await
                    };
                    // Local exhaustion leaves work pending without blaming this office.
                    if matches!(result, Err(super::session::SessionError::ResourceUnavailable))
                        && replay.is_some_and(|targets| targets.history.refused_at().is_some()) {
                        history_refused = true;
                        return;
                    }
                    if result.is_err() {
                        failed.store(true, std::sync::atomic::Ordering::Relaxed);
                    }
                    if let Err(super::session::SessionError::Transport(error)) = result
                        && super::session_pool::local_capacity_busy(&error)
                    {
                        deferred.store(true, std::sync::atomic::Ordering::Relaxed);
                    }
                };
                if confirming.is_some() && replicate_to_post_office {
                    join_message_routes(direct, relay).await;
                } else {
                    direct.await;
                    relay.await;
                }
                // A simultaneous direct failure must not look like a pure
                // budget interruption when the aggregate outcome is Deferred.
                use std::sync::atomic::Ordering::Relaxed;
                if let Some(turn) = replay
                    && (deferred.load(Relaxed) || failed.load(Relaxed) || more.load(Relaxed) || limited.load(Relaxed))
                {
                    turn.history.keep_ordinary_retry();
                    turn.invalidate_account_suffix();
                }
                Ok(history_refused || deferred.load(Relaxed))
            }
            .await;
        match result {
            Ok(deferred) => ChannelDistributionOutcome {
                deferred,
                failed: failed.load(std::sync::atomic::Ordering::Relaxed),
                more: more.load(std::sync::atomic::Ordering::Relaxed),
                limited: limited.load(std::sync::atomic::Ordering::Relaxed),
            },
            Err(error) => {
                log::warn!("channel distribution deferred: {error}");
                ChannelDistributionOutcome {
                    deferred: true,
                    failed: true,
                    ..Default::default()
                }
            }
        }
    }

    #[cfg(test)]
    pub(in crate::node) fn member_retry_remaining(
        &self,
        channel: ConversationId,
        member: &str,
    ) -> Option<Duration> {
        let peer = self.routing_peer(member)?;
        let key = (channel, peer.public.ed25519_pub, peer.public.x25519_pub);
        let route = member_retry_route(
            &peer,
            *self.network_changes.borrow(),
            self.privacy
                .generation
                .load(std::sync::atomic::Ordering::Acquire),
        );
        self.channel_recovery_retries
            .lock()
            .unwrap()
            .members
            .remaining(&key, &route, Instant::now())
    }

    /// Reconcile one joined channel with an online member. A rotating cursor gives
    /// every channel and member a turn without making the background loop dial the
    /// full group. Any member holding an event can serve it, even if its author is
    /// offline. The ordinary sync store enforces membership and validates events.
    #[cfg(test)]
    pub(in crate::node) async fn pull_one_channel_from_member(
        self: &Arc<Self>,
        cursor: usize,
    ) -> bool {
        let channels = self.joined_channels_for_recovery();
        if let Some(channel) = channels.get(cursor % channels.len().max(1)) {
            return self
                .pull_channel_from_members(*channel, cursor / channels.len(), true, None)
                .await
                .is_some();
        }
        false
    }

    async fn pull_channel_peer(
        self: &Arc<Self>,
        channel: ConversationId,
        peer: &PeerRecord,
        remote_preparation_delay: Option<Duration>,
        waiting: &mut RecoveryWait,
    ) -> Result<RecoveryProgress, RecoveryFailure> {
        if !self.sessions.group_repair_ready().await {
            return Err(RecoveryFailure::LocalPressure);
        }
        let mut exchange = super::session_pool::SyncExchange::default();
        // A fresh connection consumes the remaining turns of the same peer budget.
        let mut turns = 0..CHANNEL_FANOUT_PEER_TURNS;
        let mut had_reception = false;
        let mut preparation_replies = 0;
        'connect: loop {
            *waiting = RecoveryWait::Dial;
            let (mut conn, origin) = match exchange.dial(self, peer).await {
                Ok(conn) => conn,
                Err(error) => {
                    let remote_timeout = super::session_pool::remote_dial_timed_out(&error);
                    return Err(if super::session_pool::local_capacity_busy(&error) {
                        use crate::storage::work_summary::{Activity, activity};
                        activity(Activity::GroupDialBusy);
                        RecoveryFailure::LocalPressure
                    } else if remote_timeout
                        || matches!(error, crate::transport::TransportError::Io(_))
                    {
                        self.observe_group_dial_failure(remote_timeout);
                        RecoveryFailure::Transport
                    } else {
                        use crate::storage::work_summary::{Activity, activity};
                        activity(Activity::GroupDialDeferred);
                        RecoveryFailure::Deferred
                    });
                }
            };
            #[cfg(test)]
            self.trace_account_client(&peer.public, || {
                format!("channel_recovery_connection_ready channel={channel:?}")
            });
            // Recovery fetches retained history; it must not turn an
            // outbound connection into a sharing-preference bypass.
            let sharing = match self.shares_replica(&channel) {
                Ok(sharing) => sharing,
                Err(error) => {
                    self.observe_mailbox_work(
                        super::work_observation::reason::CHANNEL_SYNC_STORE_FAILED,
                        None,
                    );
                    log::warn!("channel replica export deferred: {error}");
                    return Err(RecoveryFailure::Deferred);
                }
            };
            let store = if sharing {
                self.sync_store(conn.peer_identity())
            } else {
                self.pull_sync_store(conn.peer_identity())
            };
            #[cfg(test)]
            self.trace_account_client(&peer.public, || {
                format!("channel_recovery_sync_begin channel={channel:?}")
            });
            let reception = self
                .request_reception_scope_with_arrival(
                    &store,
                    &conn,
                    super::reception_effects::ArrivalKind::CatchUp,
                )
                .ok_or(RecoveryFailure::Deferred)?;
            for turn in turns.by_ref() {
                let phase = waiting.begin_request();
                let round = super::session::request_sync_turn_paged_observed(
                    &mut conn, &store, channel, &mut false, phase,
                )
                .await;
                let phase = *phase;
                *waiting = RecoveryWait::Local;
                let received = reception.dispatch();
                had_reception |= received;
                if phase == super::session::range_sync::RequestPhase::RemotePreparation {
                    preparation_replies += 1;
                }
                let reason = match &round {
                    Ok(report) if report.applied > 0 => {
                        super::work_observation::reason::CHANNEL_SYNC_OK_APPLIED
                    }
                    Ok(report) => {
                        use super::session::range_sync::RequestPhase;
                        use crate::storage::work_summary::{Activity, GroupContinuation, activity};
                        let pending = match phase {
                            RequestPhase::RemotePreparation => GroupContinuation::RemotePrepare,
                            RequestPhase::LocalPreparation => GroupContinuation::LocalPrepare,
                            RequestPhase::Forward | RequestPhase::Finish => {
                                GroupContinuation::Forward
                            }
                            RequestPhase::Reverse => GroupContinuation::Reverse,
                            RequestPhase::BothPending => GroupContinuation::Both,
                            RequestPhase::Legacy | RequestPhase::Probe => {
                                GroupContinuation::Unknown
                            }
                        };
                        activity(Activity::group_zero(
                            report.complete,
                            report.limited,
                            !report.rejected.is_empty(),
                            pending,
                        ));
                        super::work_observation::reason::CHANNEL_SYNC_OK_ZERO
                    }
                    Err(super::session::SessionError::NoProgress) => {
                        super::work_observation::reason::CHANNEL_SYNC_NO_PROGRESS
                    }
                    Err(super::session::SessionError::Transport(_)) => {
                        super::work_observation::reason::CHANNEL_SYNC_TRANSPORT_FAILED
                    }
                    Err(super::session::SessionError::Store(_)) => {
                        super::work_observation::reason::CHANNEL_SYNC_STORE_FAILED
                    }
                    Err(
                        super::session::SessionError::Serialization(_)
                        | super::session::SessionError::UnexpectedMessage
                        | super::session::SessionError::ResourceUnavailable
                        | super::session::SessionError::ShortCustodyUnsupported,
                    ) => super::work_observation::reason::CHANNEL_SYNC_PROTOCOL_FAILED,
                };
                self.observe_mailbox_work(reason, None);
                let report = match round {
                    Ok(report) => report,
                    Err(error) => {
                        // Only the read-only opening probe can be replayed.
                        // The next iteration drops the old scope and socket
                        // before acquiring capacity, under the original deadline.
                        if turn == 0
                            && phase == super::session::range_sync::RequestPhase::Probe
                            && !received
                            && exchange.retry_closed(origin, &error)
                        {
                            use crate::storage::work_summary::{Activity, activity};
                            activity(Activity::GroupProbeRetry);
                            continue 'connect;
                        }
                        if phase == super::session::range_sync::RequestPhase::Finish
                            && matches!(&error, super::session::SessionError::Transport(
                                crate::transport::TransportError::Io(io)
                            ) if io.kind() == std::io::ErrorKind::UnexpectedEof)
                        {
                            return Err(RecoveryFailure::FinishEof {
                                origin,
                                turn,
                                received,
                            });
                        }
                        let failure = match &error {
                            super::session::SessionError::Transport(cause)
                                if !super::session_pool::local_capacity_busy(cause) =>
                            {
                                RecoveryFailure::Transport
                            }
                            _ => RecoveryFailure::Deferred,
                        };
                        log::warn!(
                            "channel recovery exchange deferred: {error} origin={origin:?} turn={turn} phase={phase:?}"
                        );
                        return Err(failure);
                    }
                };
                #[cfg(test)]
                self.trace_account_client(&peer.public, || {
                    format!("channel_recovery_sync_done channel={channel:?}")
                });
                #[cfg(test)]
                self.trace_account_client(&peer.public, || {
                    format!(
                        "channel_recovery_report applied={} rejected={} complete={} limited={}",
                        report.applied,
                        report.rejected.len(),
                        report.complete,
                        report.limited
                    )
                });
                if report.applied == 0
                    && report.rejected.is_empty()
                    && !report.complete
                    && !report.limited
                    && turn + 1 < CHANNEL_FANOUT_PEER_TURNS
                {
                    // More is a bounded continuation, not a failed attempt:
                    // preparation, comparison and parent repair can advance
                    // without applying a message in this turn. Keep the clean
                    // stream and yield fairly; the four-turn cap still bounds
                    // this peer's slot and failures retain their own backoff.
                    tokio::task::yield_now().await;
                    continue;
                }
                let more = !report.complete && !report.limited;
                let clean = report.complete && report.rejected.is_empty();
                let pure_more =
                    more && report.applied == 0 && report.rejected.is_empty() && !had_reception;
                if pure_more
                    && preparation_replies == CHANNEL_FANOUT_PEER_TURNS
                    && let Some(delay) = remote_preparation_delay
                {
                    let due = tokio::time::Instant::now() + delay;
                    self.channel_recovery_pending.lock().unwrap().enqueue_at(
                        channel,
                        Some(peer.public.clone()),
                        Some(due.into_std()),
                    );
                } else if more {
                    // Only this peer exhausted its comparison turns. Applied
                    // data, reception or rejection still merits group repair.
                    self.enqueue_channel_recovery(channel, pure_more.then(|| peer.public.clone()));
                }
                self.recycle_sync_channel(conn);
                return Ok(RecoveryProgress {
                    applied: report.applied,
                    clean,
                    rejected: !report.rejected.is_empty(),
                    // More alone is comparison progress, not local input.
                    needs_reception: !received && !pure_more && (report.applied > 0 || !clean),
                });
            }
            unreachable!("finite peer turn batch returns its final result")
        }
    }

    async fn pull_channel_from_members(
        self: &Arc<Self>,
        channel: ConversationId,
        cursor: usize,
        reconcile_controls: bool,
        retry: Option<&ChannelRetry>,
    ) -> Option<ChannelRetry> {
        let retry_members = retry.and_then(ChannelRetry::members);
        let channel_id = &channel;
        let me = self.user_id();
        let members = {
            let book = self.channels.lock().expect("channels mutex not poisoned");
            let state = book.state(channel_id)?;
            if !state.is_member(&me) || state.is_dissolved() {
                return None;
            }
            state
                .roster_entries_matching(|member| {
                    retry_members.is_none_or(|peers| peers.contains(member))
                })
                .filter(|(_, id, accepted)| {
                    *accepted && (reconcile_controls || book.replica_enabled(channel, id))
                })
                .map(|(member, _, _)| member.clone())
                .collect::<Vec<_>>()
        };
        // Only a targeted continuation carries member IDs without control
        // reconciliation. Its preceding pass already serviced local work.
        // Fresh wakes broaden the queue entry and failed-member sweeps still
        // run local repair even when all peers have gone offline.
        let continuing = !reconcile_controls && retry_members.is_some();
        // Only an all-preparing continuation enters the pending queue with
        // a deadline. Let the first wait be short. If a whole batch after
        // that wait still finds no ready range, use the ordinary interval.
        // Fresh input and comparison progress remove the deadline on merge.
        let remote_preparation_delay = continuing.then_some(match retry {
            Some(ChannelRetry::Members(_, Some(_))) => CHANNEL_RECOVERY_INTERVAL,
            _ => CHANNEL_REMOTE_PREPARATION_DELAY,
        });
        let local_failed = if continuing {
            false
        } else {
            #[cfg(test)]
            self.trace_account_client(&self.identity.public(), || {
                format!("channel_recovery_local_begin channel={channel:?}")
            });
            let result = self.process_channel_recovery_local(*channel_id);
            #[cfg(test)]
            self.trace_account_client(&self.identity.public(), || {
                format!("channel_recovery_local_done channel={channel:?}")
            });
            if let Err(error) = result {
                log::warn!("channel local recovery deferred: {error}");
                true
            } else {
                false
            }
        };
        // Local repairs above must still run offline. A durable routing hint
        // alone cannot qualify a member or arm the failed-member timer.
        let now = Instant::now();
        let peers: Vec<_> = members
            .iter()
            .filter_map(|member| {
                let id = member.user_id();
                if id == me {
                    return None;
                }
                self.roster
                    .lock()
                    .expect("roster lock")
                    .get(&id)
                    .filter(|peer| peer.public == *member && peer.presence_deadline(now).is_some())
                    .cloned()
            })
            .collect();
        if peers.is_empty() {
            self.record_channel_recovery(*channel_id, "waiting_for_peer", false);
            return local_failed.then_some(ChannelRetry::Group);
        }
        self.record_channel_recovery(*channel_id, "catching_up", false);
        // Identity/channel-specific rotation spreads simultaneous gossip wakes
        // across replicas while the cursor still visits every known member.
        let own = self.identity.public();
        let rotation = usize::from(u16::from_le_bytes([
            own.ed25519_pub[0] ^ channel_id.as_bytes()[0],
            own.ed25519_pub[1] ^ channel_id.as_bytes()[1],
        ]));
        let start = rotation.wrapping_add(cursor) % peers.len();
        let failed = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let network = *self.network_changes.borrow();
        let privacy = self
            .privacy
            .generation
            .load(std::sync::atomic::Ordering::Acquire);
        let mut pending = Vec::new();
        let mut cooling_until: Option<Instant> = None;
        let selected = {
            let retries = self.channel_recovery_retries.lock().unwrap();
            let now = Instant::now();
            peers
                .iter()
                .cycle()
                .skip(start)
                .take(peers.len())
                .filter_map(|peer| {
                    let key = (channel, peer.public.ed25519_pub, peer.public.x25519_pub);
                    let route = member_retry_route(peer, network, privacy);
                    if let Some(remaining) = retries.members.remaining(&key, &route, now) {
                        let due = now + remaining;
                        cooling_until = Some(cooling_until.map_or(due, |at| at.min(due)));
                        // Keep repair eligible without spending a slot or renewing the deadline.
                        if pending.len() <= CHANNEL_RECOVERY_PEERS_PER_TICK {
                            pending.push(peer.public.clone());
                        }
                        return None;
                    }
                    Some((peer.clone(), key, route))
                })
                .take(CHANNEL_RECOVERY_PEERS_PER_TICK)
                .collect::<Vec<_>>()
        };
        // Failure bits follow admitted peers, excluding deferred routes.
        let admitted: Vec<_> = selected
            .iter()
            .map(|(peer, _, _)| peer.public.clone())
            .collect();
        let rounds = selected
            .into_iter()
            .enumerate()
            .map(|(offset, (peer, key, route))| {
                let failed = failed.clone();
                let node = self.clone();
                async move {
                    #[cfg(test)]
                    node.trace_account_client(&peer.public, || {
                        format!("channel_recovery_peer_begin channel={channel:?}")
                    });
                    let mut waiting = RecoveryWait::Local;
                    let result = tokio::time::timeout(
                        CHANNEL_RECOVERY_PEER_TIMEOUT,
                        node.pull_channel_peer(channel, &peer, remote_preparation_delay, &mut waiting),
                    )
                    .await;
                    let now = Instant::now();
                    match &result {
                        Ok(Err(RecoveryFailure::FinishEof { origin, turn, received })) => {
                            // Use the same route-qualified evidence as the retry owner.
                            // Never hold the scheduler lock across the synchronous log sink.
                            let summary = {
                                let mut retries = node.channel_recovery_retries.lock().unwrap();
                                let prior = retries.members.previously_failed(&key, &route);
                                retries.members.finished(key, route, false, now);
                                retries.finish.observe(now, *origin == super::session_pool::SyncOrigin::Reused, prior, *received)
                            };
                            if let Some(counts) = summary {
                                log::warn!("channel recovery exchange deferred: phase=Finish last_origin={origin:?} last_turn={turn} finish_eof_since_report={} reused={} after_route_failure={} with_reception={}",
                                    counts.eof, counts.reused, counts.after_failure, counts.with_reception);
                            }
                        }
                        Ok(Err(RecoveryFailure::Transport)) => {
                            node.channel_recovery_retries.lock().unwrap().members.finished(key, route, false, now);
                        }
                        // The outer deadline includes local work. Pace duplicate
                        // wakes without assigning a new failure to the peer.
                        Ok(Err(RecoveryFailure::LocalPressure)) => {
                            node.channel_recovery_retries.lock().unwrap().pause_for_capacity(key, route, now);
                        }
                        Err(_) | Ok(Err(RecoveryFailure::Deferred)) => {
                            node.channel_recovery_retries.lock().unwrap().members.pause_ready(
                                key, route, CHANNEL_RECOVERY_INTERVAL, now,
                            );
                        }
                        Ok(Ok(_)) => node.channel_recovery_retries.lock().unwrap().members.forget(&key),
                    }
                    if result.is_err() {
                        crate::storage::work_summary::activity(waiting.timeout_activity());
                        node.observe_mailbox_work(
                            super::work_observation::reason::CHANNEL_SYNC_TIMEOUT,
                            None,
                        );
                    }
                    #[cfg(test)]
                    node.trace_account_client(&peer.public, || {
                        let outcome = match &result {
                            Ok(Ok(_)) => "complete",
                            Ok(Err(_)) => "failed",
                            Err(_) => "timeout",
                        };
                        format!("channel_recovery_peer_end channel={channel:?} outcome={outcome}")
                    });
                    if let Ok(Ok(RecoveryProgress {
                        applied,
                        clean,
                        rejected,
                        needs_reception,
                    })) = result
                    {
                        if rejected {
                            failed.fetch_or(1 << offset, std::sync::atomic::Ordering::Relaxed);
                        }
                        if needs_reception {
                            #[cfg(test)]
                            node.trace_account_client(&peer.public, || {
                                "channel_recovery_reception_begin".into()
                            });
                            node.process_channel_reception(channel, "catch_up");
                            #[cfg(test)]
                            node.trace_account_client(&peer.public, || {
                                "channel_recovery_channel_reception_end".into()
                            });
                            node.process_file_events_reception(channel, "catch_up");
                            #[cfg(test)]
                            node.trace_account_client(&peer.public, || {
                                "channel_recovery_reception_end".into()
                            });
                        }
                        Some((applied, clean))
                    } else {
                        failed.fetch_or(1 << offset, std::sync::atomic::Ordering::Relaxed);
                        None
                    }
                }
            });
        let (checked, clean, applied_progress) = complete_channel_peer_rounds(self, rounds).await;
        if applied_progress {
            self.schedule_channel_recovery(channel);
        }
        #[cfg(test)]
        self.trace_account_client(&self.identity.public(), || {
            format!("channel_recovery_group_progress applied={applied_progress}")
        });
        #[cfg(test)]
        self.trace_account_client(&self.identity.public(), || {
            format!(
                "channel_recovery_group_done channel={channel:?} checked={checked} clean={clean}"
            )
        });
        self.record_channel_recovery(
            channel,
            if !checked {
                "waiting_for_peer"
            } else if clean {
                "peer_checked"
            } else {
                "catching_up"
            },
            checked,
        );
        // Incomplete successful pages already own a targeted continuation.
        // Only actual failures should arm the broad anti-entropy fallback.
        let failures = failed.load(std::sync::atomic::Ordering::Relaxed);
        pending.extend(
            admitted
                .into_iter()
                .enumerate()
                .filter_map(|(offset, peer)| (failures & (1 << offset) != 0).then_some(peer)),
        );
        if local_failed
            || (!checked && pending.is_empty())
            || pending.len() > CHANNEL_RECOVERY_PEERS_PER_TICK
        {
            return Some(ChannelRetry::Group);
        }
        (!pending.is_empty()).then_some(ChannelRetry::Members(
            pending,
            if failures == 0 { cooling_until } else { None },
        ))
    }
}

#[cfg(test)]
mod fanout_tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn live_channel_relay_yields_a_stalled_publication_at_the_request_deadline() {
        use crate::node::session_pool;

        let dir = tempfile::tempdir().unwrap();
        let node = control_retry_node(dir.path());
        let members = [DeviceIdentity::generate().public()];
        let group = ConversationId::new([1; 32]);
        let event = Some(EventId::new([2; 32]));
        let office = Announce::new_post_office(&DeviceIdentity::generate(), "office", 12345);
        let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, office.tcp_port));
        node.roster
            .lock()
            .unwrap()
            .update(&office, addr.ip(), &node.user_id());
        let key = node.peer_endpoint_key(addr, &office.public());
        let owner = node
            .sessions
            .authentication_admission(key.clone())
            .await
            .unwrap();
        let before = node.sessions.test_capacity_snapshot();
        // No route to the member. Only the office can hold this turn open.
        let publish =
            || node.distribute_channel_targets_outcome(group, &members, None, true, event, None);
        let until = tokio::time::Instant::now() + Duration::from_secs(1);
        let mut live = Box::pin(session_pool::live_chat_until(until.into_std(), publish()));
        assert!(futures_util::poll!(&mut live).is_pending());
        tokio::time::advance(Duration::from_secs(1)).await;
        let std::task::Poll::Ready(outcome) = futures_util::poll!(&mut live) else {
            panic!("live relay kept polling outside its request");
        };
        assert_eq!(outcome.progress(), FanoutProgress::Deferred);
        assert!(!outcome.failed);
        assert_eq!(node.sessions.test_capacity_snapshot(), before);
        drop(owner);
        assert!(node.sessions.authentication_admission(key).await.is_ok());
    }

    #[tokio::test(start_paused = true)]
    async fn live_channel_relay_expiry_preserves_direct_work_and_budgeted_recovery() {
        use crate::node::session_pool;

        let dir = tempfile::tempdir().unwrap();
        let node = control_retry_node(dir.path());
        let member = Announce::new(&DeviceIdentity::generate(), "member", 12345);
        let members = [member.public()];
        let group = ConversationId::new([1; 32]);
        let event = Some(EventId::new([2; 32]));
        let expired = tokio::time::Instant::now().into_std();
        session_pool::live_chat_until(expired, async {
            // Even a ready publication must not start after preparation used
            // the whole window. A recovery with the same event uses its budget.
            let outcome = node
                .distribute_channel_targets_outcome(group, &members, None, true, event, None)
                .await;
            assert_eq!(outcome.progress(), FanoutProgress::Deferred);
            assert!(!outcome.failed);
            let recovery = ControlReplayTargets::account_turn(&Default::default(), 0);
            let retry = node
                .distribute_channel_targets_outcome(
                    group,
                    &members,
                    None,
                    true,
                    event,
                    Some(&recovery),
                )
                .await;
            assert_eq!(retry.progress(), FanoutProgress::Complete);
            assert_eq!(recovery.next_account_relay(), Some(1));

            // A fresh attempt shares the window but must discover its own
            // refusal before advancing to the first recipient.
            recovery.history.exhaust_selection_for_test();
            let blocked = ControlReplayTargets::account_turn(&recovery.history, 0);
            assert!(blocked.history.refused_at().is_none());
            let refused = node
                .distribute_channel_targets_outcome(
                    group,
                    &members,
                    None,
                    true,
                    event,
                    Some(&blocked),
                )
                .await;
            assert_eq!(refused.progress(), FanoutProgress::Deferred);
            assert!(!refused.failed);
            assert!(blocked.history.refused_at().is_some());
            assert_eq!(blocked.next_account_relay(), None);

            let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, member.tcp_port));
            node.roster
                .lock()
                .unwrap()
                .update(&member, addr.ip(), &node.user_id());
            let key = node.peer_endpoint_key(addr, &member.public());
            let _owner = node.sessions.authentication_admission(key).await.unwrap();
            let mut direct = Box::pin(
                node.distribute_channel_targets_outcome(group, &members, None, true, event, None),
            );
            assert!(futures_util::poll!(&mut direct).is_pending());
        })
        .await;
    }

    #[tokio::test(start_paused = true)]
    async fn live_channel_relay_serializes_only_matching_mailboxes_before_dial() {
        use futures_util::FutureExt;
        let turns = LiveMailboxTurns::default();
        let group = ConversationId::new([4; 32]);
        let peer = crate::identity::device::DeviceIdentity::generate().public();
        let mut other = peer.clone();
        other.x25519_pub[0] ^= 1;
        let first = turns.enter(group, &peer).await.unwrap();
        let mut waiters: Vec<_> = (0..4)
            .map(|_| Box::pin(turns.enter(group, &peer)))
            .collect();
        for waiter in &mut waiters {
            assert!(waiter.as_mut().now_or_never().is_none());
        }
        assert!(turns.enter(group, &peer).now_or_never().unwrap().is_none());
        assert!(turns.enter(group, &other).now_or_never().unwrap().is_some());
        assert!(
            turns
                .enter(ConversationId::new([5; 32]), &peer)
                .now_or_never()
                .unwrap()
                .is_some()
        );
        drop(waiters.remove(0));
        drop(first);
        let second = waiters.remove(0).now_or_never().unwrap().unwrap();
        tokio::time::advance(SMALL_CHANNEL_RELAY_GRACE).await;
        assert!(waiters.remove(0).now_or_never().unwrap().is_none());
        drop(waiters);
        drop(second);
        let mut held = Vec::new();
        for id in 0..32 {
            held.push(
                turns
                    .enter(ConversationId::new([id; 32]), &peer)
                    .await
                    .unwrap(),
            );
        }
        let next = ConversationId::new([32; 32]);
        assert!(turns.enter(next, &peer).await.is_none());
        held.pop();
        assert!(turns.enter(next, &peer).await.is_some());
    }

    #[test]
    fn live_channel_relay_priority_expires_without_losing_a_recipient() {
        use crate::{
            discovery::Announce,
            identity::{account::Account, device::DeviceIdentity},
            node::test_support::node_with_files,
        };
        let root = tempfile::tempdir().unwrap();
        let present = DeviceIdentity::generate();
        let proof = Announce::new_with_account(&present, &Account::generate(), "recent", 1);
        let (source, _, _) = node_with_files(
            root.path(),
            DeviceIdentity::generate(),
            Account::generate(),
            &proof,
        );
        source.roster.lock().unwrap().forget(&proof.public());
        source.observe_directory_for_test(&proof);
        let peer = source.routing_peer(&proof.user_id).unwrap();
        let first = DeviceIdentity::generate().public();
        let last = DeviceIdentity::generate().public();
        let original = [first.clone(), present.public(), last.clone()];
        let now = std::time::Instant::now();
        let mut current = original.clone();
        prioritize_present_members(&mut current, std::slice::from_ref(&peer), now);
        assert_eq!(current, [present.public(), first, last]);
        let mut expired = original.clone();
        prioritize_present_members(&mut expired, &[peer], now + Duration::from_secs(16));
        assert_eq!(expired, original);
    }

    #[tokio::test(start_paused = true)]
    async fn live_channel_relay_staggers_only_while_waiting_and_caps_active_requests() {
        use futures_util::FutureExt;
        let gates = [Notify::new(), Notify::new()];
        let order = std::cell::RefCell::new(Vec::new());
        let publish = publish_small_group((0..4).map(|index| {
            let gates = &gates;
            let order = &order;
            async move {
                order.borrow_mut().push(index);
                if let Some(gate) = gates.get(index) {
                    gate.notified().await;
                }
            }
        }));
        tokio::pin!(publish);
        assert!(publish.as_mut().now_or_never().is_none());
        assert_eq!(*order.borrow(), [0]);
        tokio::time::advance(SMALL_CHANNEL_RELAY_GRACE).await;
        assert!(publish.as_mut().now_or_never().is_none());
        assert_eq!(*order.borrow(), [0, 1]);
        tokio::time::advance(SMALL_CHANNEL_RELAY_GRACE).await;
        assert!(publish.as_mut().now_or_never().is_none());
        assert_eq!(*order.borrow(), [0, 1]);
        gates[0].notify_one();
        assert!(publish.as_mut().now_or_never().is_none());
        assert_eq!(*order.borrow(), [0, 1, 2, 3]);
        gates[1].notify_one();
        assert!(publish.as_mut().now_or_never().is_some());
    }

    // Keep paused Tokio time fixed while a real blocking worker acknowledges
    // its phase. A fixed count of reactor yields cannot certify OS-thread work.
    async fn await_owner_phase(budget: Duration, mut ready: impl FnMut() -> bool) -> bool {
        let until = Instant::now() + budget;
        loop {
            if ready() {
                return true;
            }
            if Instant::now() >= until {
                return false;
            }
            tokio::task::yield_now().await;
        }
    }

    #[tokio::test]
    async fn account_maintenance_paces_followup_without_sliding_under_churn() {
        let dir = tempfile::tempdir().unwrap();
        let node = control_retry_node(dir.path());
        let (events, mut observed) = tokio::sync::mpsc::unbounded_channel();
        *node.account_client_test_hook.lock().unwrap() =
            Some(Arc::new(move |_, event| match event.as_str() {
                "channel_recovery_maintenance_begin" => events.send(false).unwrap(),
                "channel_recovery_maintenance_done" => events.send(true).unwrap(),
                _ => {}
            }));
        let worker = node.clone().run_account_channel_maintenance_loop(true);
        tokio::pin!(worker);
        // Initial deadline and the first isolated wake both run immediately.
        for early in [false, true] {
            if early {
                node.note_ui_change();
            }
            tokio::time::timeout(Duration::from_secs(15), async {
                tokio::select! {
                    () = &mut worker => panic!("maintenance owner stopped"),
                    () = async {
                        assert_eq!(observed.recv().await, Some(false));
                        assert_eq!(observed.recv().await, Some(true));
                    } => {}
                }
            })
            .await
            .unwrap();
        }
        tokio::time::pause();
        for _ in 0..4 {
            node.note_ui_change();
            tokio::time::advance(Duration::from_millis(100)).await;
            assert!(futures_util::poll!(&mut worker).is_pending());
            assert!(observed.is_empty(), "each spaced update reopened storage");
        }
        // No new notification is needed to deliver the retained wake.
        tokio::time::advance(Duration::from_millis(101)).await;
        assert!(futures_util::poll!(&mut worker).is_pending());
        assert_eq!(observed.try_recv(), Ok(false));
    }

    #[tokio::test]
    async fn account_maintenance_coalesces_backlog_and_retains_inflight_changes() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let dir = tempfile::tempdir().unwrap();
        let node = control_retry_node(dir.path());
        let channel = crate::channel::new_channel_id();
        let begins = Arc::new(AtomicUsize::new(0));
        let (done, mut completed) = tokio::sync::mpsc::unbounded_channel();
        *node.account_client_test_hook.lock().unwrap() = Some(Arc::new({
            let begins = begins.clone();
            let updates = node.channel_changes.clone();
            move |_, event| match event.as_str() {
                "channel_recovery_maintenance_begin" => {
                    if begins.fetch_add(1, Ordering::Relaxed) == 1 {
                        // Already admitted work cannot consume this next generation.
                        updates.send(channel).unwrap();
                    }
                }
                "channel_recovery_maintenance_done" => {
                    done.send(()).unwrap();
                }
                _ => {}
            }
        }));
        let worker = node.clone().run_account_channel_maintenance_loop(true);
        tokio::pin!(worker);
        // Consume the initial deadline before building a burst.
        tokio::time::timeout(Duration::from_secs(15), async {
            tokio::select! {
                biased;
                phase = completed.recv() => phase.unwrap(),
                () = &mut worker => panic!("maintenance owner stopped"),
            }
        })
        .await
        .unwrap();
        for _ in 0..300 {
            node.channel_changes.send(channel).unwrap();
        }
        node.note_ui_change();
        node.account_document_updates
            .send_modify(|r| *r = r.wrapping_add(1));
        tokio::time::timeout(Duration::from_secs(15), async {
            tokio::select! {
                () = &mut worker => panic!("maintenance owner stopped"),
                () = async {
                    completed.recv().await.unwrap();
                    completed.recv().await.unwrap();
                } => {}
            }
        })
        .await
        .expect("pending and in-flight updates must each run");
        // Drive through the owner's yield and poll its next receive directly.
        assert!(futures_util::poll!(&mut worker).is_pending());
        assert_eq!(begins.load(Ordering::Relaxed), 3);
    }

    #[tokio::test(start_paused = true)]
    async fn roster_churn_retains_one_wake_during_unfinished_control_repair() {
        let mut wake = ControlRosterWake::default();
        let start = tokio::time::Instant::now();
        let broad = |wake: &mut ControlRosterWake, retrying, now| {
            wake.queue(ControlRouteScope::Full(FullReplay::Office));
            wake.release(retrying, now, &mut BTreeSet::new())
                == ControlWake::Full(FullReplay::Office)
        };
        assert!(broad(&mut wake, true, start));
        assert!(wake.deadline().is_none());
        for seconds in [1, 20, 59] {
            assert!(!broad(
                &mut wake,
                true,
                start + Duration::from_secs(seconds)
            ));
            assert_eq!(wake.deadline(), Some(start + CHANNEL_RECOVERY_MAX_INTERVAL));
        }
        assert_eq!(
            wake.release(
                true,
                start + CHANNEL_RECOVERY_MAX_INTERVAL,
                &mut BTreeSet::new()
            ),
            ControlWake::Full(FullReplay::Office)
        );
        assert!(wake.deadline().is_none());
        assert!(broad(&mut wake, false, start + Duration::from_secs(61)));
        assert!(broad(&mut wake, true, start + Duration::from_secs(62)));
    }

    #[tokio::test(start_paused = true)]
    async fn direct_control_routes_coalesce_only_affected_groups_during_cooldown() {
        let mut ready = BTreeSet::new();
        let start = tokio::time::Instant::now();
        let deadline = start + CHANNEL_RECOVERY_MAX_INTERVAL;
        let mut wake = ControlRosterWake::default();
        let narrow = |id| ControlRouteScope::Groups(BTreeSet::from([[id; 32]]));
        wake.queue(narrow(1));
        assert_eq!(wake.release(true, start, &mut ready), ControlWake::Scoped);
        assert_eq!(std::mem::take(&mut ready), BTreeSet::from([[1; 32]]));
        for id in [2, 3, 2] {
            wake.queue(narrow(id));
            assert_eq!(
                wake.release(true, start + Duration::from_secs(1), &mut ready),
                ControlWake::Scoped
            );
            assert!(ready.is_empty());
            assert_eq!(wake.deadline(), Some(deadline));
        }
        // Another metadata wake can be ready while the roster is cooling down.
        ready.insert([4; 32]);
        assert_eq!(
            wake.release(true, deadline, &mut ready),
            ControlWake::Scoped
        );
        assert_eq!(
            std::mem::take(&mut ready),
            BTreeSet::from([[2; 32], [3; 32], [4; 32]])
        );
        assert!(wake.deadline().is_none());

        for id in 0..=32 {
            wake.queue(narrow(id));
        }
        assert_eq!(
            wake.release(true, deadline + CHANNEL_RECOVERY_MAX_INTERVAL, &mut ready),
            ControlWake::Full(FullReplay::Overflow)
        );
        assert!(ready.is_empty());
        wake.queue(narrow(5));
        wake.queue(ControlRouteScope::Full(FullReplay::Office));
        wake.queue(narrow(6));
        assert_eq!(
            wake.release(false, deadline + CHANNEL_RECOVERY_MAX_INTERVAL, &mut ready),
            ControlWake::Full(FullReplay::Office)
        );
        assert!(ready.is_empty());

        // Distinct scopes are bounded together. A duplicate at the limit
        // fits while the next distinct group requires a full pass.
        ready.extend((0..32).map(|id| [id; 32]));
        assert_eq!(narrow(31).merge_into(&mut ready), ControlWake::Scoped);
        assert_eq!(
            narrow(32).merge_into(&mut ready),
            ControlWake::Full(FullReplay::Overflow)
        );
        assert_eq!(ready.len(), CONTROL_WAKE_GROUPS);
    }

    #[tokio::test]
    async fn ready_channel_send_does_not_wait_for_unrelated_repair_capacity() {
        use crate::{identity::account::Account, node::test_support::node_with_files};
        let dir = tempfile::tempdir().unwrap();
        let proof = Announce::new_with_account(
            &DeviceIdentity::generate(),
            &Account::generate(),
            "fixture",
            9,
        );
        let (node, _, _) = node_with_files(
            dir.path(),
            DeviceIdentity::generate(),
            Account::generate(),
            &proof,
        );
        let channel = node
            .create_channel("independent send", Vec::new())
            .await
            .unwrap();
        let capacity = node.runtime_work.local_repair_capacity().await.unwrap();
        let (entered, started) = tokio::sync::oneshot::channel();
        let (release, held) = std::sync::mpsc::channel();
        let worker = node
            .runtime_work
            .admit()
            .unwrap()
            .spawn_local_repair_blocking(capacity, move || {
                entered.send(()).unwrap();
                held.recv().unwrap();
            });
        started.await.unwrap();
        let sent = tokio::time::timeout(
            Duration::from_millis(200),
            node.send_channel_message(channel, b"independent"),
        )
        .await;
        // Always release and join the actual held owner before asserting.
        release.send(()).unwrap();
        worker.await.unwrap().into_inner();
        node.runtime_work.drain().await;
        assert!(
            sent.as_ref().is_ok_and(|result| result.is_ok()),
            "a ready local send cannot borrow unrelated repair capacity: {sent:?}"
        );
        assert!(
            node.channel_history(channel, 10)
                .unwrap()
                .iter()
                .any(|row| row.text == b"independent")
        );
    }

    #[tokio::test(start_paused = true)]
    async fn control_retry_targets_keep_legs_separate_and_expire_without_sliding() {
        let members = (0..3)
            .map(|_| DeviceIdentity::generate().public())
            .collect::<Vec<_>>();
        let mut replay = ChannelControlReplay::new();
        let group = ConversationId::new([7; 32]);
        let attempt = replay.take_targets(group, &members);
        attempt.finish_direct(&members[0]);
        attempt.finish_relay(&members[1]);
        attempt.start_relay();
        replay.retain_targets(group, attempt);
        replay.retrying = true;
        tokio::time::advance(CHANNEL_RECOVERY_MAX_INTERVAL / 2).await;
        let retry = replay.take_targets(group, &members);
        assert!(retry.direct_done(&members[0]));
        assert!(!retry.direct_done(&members[1]));
        let mut targets = members.clone();
        retry.order_relay_targets(&mut targets);
        assert_eq!(targets, vec![members[2].clone(), members[0].clone()]);
        replay.retain_targets(group, retry);
        tokio::time::advance(CHANNEL_RECOVERY_MAX_INTERVAL / 2).await;
        let fresh = replay.take_targets(group, &members);
        assert!(!fresh.direct_done(&members[0]));
        let mut targets = members.clone();
        fresh.order_relay_targets(&mut targets);
        // A scheduling offset cannot suppress a recipient, even after expiry.
        assert_eq!(
            targets,
            vec![members[1].clone(), members[2].clone(), members[0].clone()]
        );

        fresh.finish_direct(&members[0]);
        replay.retain_targets(group, fresh);
        let mut changed = members.clone();
        changed[2].x25519_pub[0] ^= 1;
        let replaced = replay.take_targets(group, &changed);
        assert!(!replaced.direct_done(&members[0]));
        replaced.finish_direct(&changed[0]);
        replay.retain_targets(group, replaced);
        replay.selected_groups.insert(*group.as_bytes());
        assert!(
            !replay
                .take_targets(group, &changed)
                .direct_done(&changed[0])
        );
        replay.selected_groups.clear();
        let oversized = vec![members[0].clone(); ControlReplayTargets::DEVICES + 1];
        let large = replay.take_targets(group, &oversized);
        large.finish_direct(&members[0]);
        assert!(!large.direct_done(&members[0]));
        replay.retain_targets(group, large);
        assert!(replay.targets.is_empty());
        for i in 0..=ControlReplayTargets::GROUPS {
            let id = ConversationId::new([i as u8; 32]);
            let previous = replay.take_targets(id, &members);
            replay.retain_targets(id, previous);
        }
        assert_eq!(replay.targets.len(), ControlReplayTargets::GROUPS);
        replay.invalidate(FullReplay::Network);
        assert!(replay.targets.is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn control_retry_targets_rotate_groups_and_large_rosters_across_expiry() {
        let members = (0..=ControlReplayTargets::DEVICES)
            .map(|_| DeviceIdentity::generate().public())
            .collect::<Vec<_>>();
        let mut replay = ChannelControlReplay::new();
        let count = ControlReplayTargets::GROUPS + 1;
        for i in 0..count {
            replay.pending.entry([i as u8; 32]).or_default();
        }
        for round in 0..count * 3 {
            // Even a broad wake or a backoff as long as the hint TTL cannot
            // cause a permanent restart from the first group or recipient.
            replay.invalidate(FullReplay::Network);
            replay.retrying = true;
            replay.start_sweep(Some([(count - 1) as u8; 32]));
            let mut seen = BTreeSet::new();
            loop {
                let (groups, more) = replay.retry_page(replay.upper.unwrap());
                for group in groups {
                    assert!(seen.insert(*group.as_bytes()));
                    let turn = replay.take_targets(group, &members);
                    let mut peers = members.clone();
                    turn.order_relay_targets(&mut peers);
                    if seen.len() == 1 {
                        assert_eq!(group.as_bytes(), &[(round % count) as u8; 32]);
                        assert_eq!(peers[0], members[round / count]);
                    }
                    // Even if later turns reach a dial before being refused,
                    // they cannot consume the next first position.
                    turn.start_relay();
                    replay.retain_targets(group, turn);
                    replay.after = Some(*group.as_bytes());
                }
                if !replay.more_in_sweep(more) {
                    break;
                }
            }
            assert_eq!(seen.len(), count);
            assert!(replay.targets.is_empty());
            replay.active = false;
            tokio::time::advance(CHANNEL_RECOVERY_MAX_INTERVAL).await;
        }
    }

    #[tokio::test]
    async fn control_retry_targets_do_not_redial_a_completed_member_on_another_failure() {
        let root = tempfile::tempdir().unwrap();
        let node = control_retry_node(root.path());
        let healthy = DeviceIdentity::generate();
        let failed = DeviceIdentity::generate();
        let members = vec![healthy.public(), failed.public()];
        let group = node.create_channel("retry", members.clone()).await.unwrap();
        let quiet = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let busy = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        for (identity, listener) in [(&healthy, &quiet), (&failed, &busy)] {
            let addr = listener.local_addr().unwrap();
            let proof = Announce::new(identity, "member", addr.port());
            node.roster
                .lock()
                .unwrap()
                .update(&proof, addr.ip(), &node.user_id());
        }
        let mut replay = ChannelControlReplay::new();
        let attempt = replay.take_targets(group, &members);
        attempt.finish_direct(&healthy.public());
        replay.retain_targets(group, attempt);
        replay.retrying = true;
        let retry = replay.take_targets(group, &members);
        let attempt = Box::pin(node.distribute_channel_targets_outcome(
            group,
            &members,
            None,
            false,
            None,
            Some(&retry),
        ));
        let (outcome, ()) = tokio::time::timeout(Duration::from_secs(5), async {
            tokio::join!(attempt, async {
                drop(busy.accept().await.unwrap());
            })
        })
        .await
        .unwrap();
        assert!(outcome.failed || outcome.deferred);
        assert!(
            tokio::time::timeout(Duration::from_millis(30), quiet.accept())
                .await
                .is_err()
        );
        replay.retain_targets(group, retry);
        replay.invalidate(FullReplay::Network);
        let fresh = replay.take_targets(group, &members);
        tokio::select! {
            _ = node.distribute_channel_targets_outcome(group,&members,None,false,None,Some(&fresh)) => panic!("fresh replay skipped completed member"),
            result = quiet.accept() => { result.unwrap(); }
            _ = tokio::time::sleep(Duration::from_secs(5)) => panic!("fresh replay stalled"),
        }
    }

    #[tokio::test(start_paused = true)]
    async fn control_retry_targets_keep_limited_groups_parked_across_more_pages() {
        let dir = tempfile::tempdir().unwrap();
        let node = control_retry_node(dir.path());
        let limited = node.create_channel("limited", Vec::new()).await.unwrap();
        let active = node.create_channel("active", Vec::new()).await.unwrap();
        let probe = control_retry_probe(&node);
        let mut replay = ChannelControlReplay::new();
        let now = tokio::time::Instant::now();
        // Seed one page of cooling IDs plus two real groups. A retry must
        // advance through the page without preparing a limited group.
        for group in (0..32)
            .map(|i| ConversationId::new([i; 32]))
            .chain([limited])
        {
            let targets = replay.take_targets(group, &[]);
            replay.record_progress(group, targets, FanoutProgress::Limited);
        }
        let targets = replay.take_targets(active, &[]);
        replay.record_progress(active, targets, FanoutProgress::More);
        let prior = replay.earliest_retry.take();
        replay.at = replay.next_retry(prior);
        replay.retrying = true;
        assert_eq!(replay.at, now + Duration::from_millis(500));
        tokio::time::advance(Duration::from_millis(500)).await;
        for _ in 0..3 {
            node.replay_channel_controls_turn(&mut replay).await;
            if !replay.active {
                break;
            }
        }
        assert!(!replay.active);
        assert_eq!(replay.pending.len(), 33);
        assert_eq!(
            *probe.groups.lock().unwrap(),
            HashSet::from([format!("{active:?}")])
        );
        assert_eq!(replay.at, now + CHANNEL_RECOVERY_QUIET_INTERVAL);
        assert_eq!(replay.backoff.idle_rounds, 0);

        let mut inputs = ChannelControlInputs::new(&node, Default::default());
        inputs.changed_groups.insert(*limited.as_bytes());
        inputs.apply_changes(&mut replay, ControlWake::Scoped);
        node.replay_channel_controls_turn(&mut replay).await;
        assert!(!replay.pending.contains_key(limited.as_bytes()));
        assert!(
            probe
                .groups
                .lock()
                .unwrap()
                .contains(&format!("{limited:?}"))
        );
        assert_eq!(replay.at, now + CHANNEL_RECOVERY_QUIET_INTERVAL);

        tokio::time::advance(replay.at.duration_since(tokio::time::Instant::now())).await;
        node.replay_channel_controls_turn(&mut replay).await;
        assert!(replay.pending.is_empty());
        assert!(replay.quiet);
    }

    #[tokio::test(start_paused = true)]
    async fn control_retry_targets_recheck_history_before_preparing_parked_groups() {
        let dir = tempfile::tempdir().unwrap();
        let node = control_retry_node(dir.path());
        let group = node.create_channel("parked", Vec::new()).await.unwrap();
        let probe = control_retry_probe(&node);
        let mut replay = ChannelControlReplay::new();
        let targets = replay.take_targets(group, &[]);
        targets.history.exhaust_selection_for_test();
        let first = replay.history.resume_at().unwrap();
        replay.record_progress(group, targets, FanoutProgress::Deferred);
        // Include another page of pending IDs without retained target hints.
        for i in 0..32 {
            let other = ConversationId::new([i; 32]);
            let targets = replay.take_targets(other, &[]);
            assert!(targets.history.blocked());
            replay.record_progress(other, targets, FanoutProgress::Deferred);
        }
        replay.retrying = true;
        replay.at = replay.next_retry(None);
        assert_eq!(replay.at, first);
        tokio::time::sleep_until(first).await;
        // A preceding group consumes the new window before these IDs run.
        replay.history.new_attempt().exhaust_selection_for_test();
        let next = replay.history.resume_at().unwrap();
        let install = &node.channel_metadata_install_test_hook;
        *install.lock().unwrap() = Some(Box::new(|| {}));
        for _ in 0..2 {
            node.replay_channel_controls_turn(&mut replay).await;
        }
        assert!(!replay.active);
        assert_eq!(replay.pending.len(), 33);
        assert_eq!(replay.at, next);
        assert_eq!(replay.backoff.idle_rounds, 0);
        assert!(install.lock().unwrap().is_some());
        assert!(probe.groups.lock().unwrap().is_empty());

        tokio::time::sleep_until(next).await;
        for _ in 0..3 {
            node.replay_channel_controls_turn(&mut replay).await;
            if !replay.active {
                break;
            }
        }
        assert!(replay.pending.is_empty());
        assert!(install.lock().unwrap().is_none());
        assert_eq!(
            *probe.groups.lock().unwrap(),
            HashSet::from([format!("{group:?}")])
        );
    }

    #[tokio::test(start_paused = true)]
    async fn control_retry_targets_only_park_history_without_direct_or_fresh_work() {
        let mut replay = ChannelControlReplay::new();
        let held = ConversationId::new([1; 32]);
        let mixed = ConversationId::new([2; 32]);
        let fresh = ConversationId::new([3; 32]);
        let targets = replay.take_targets(held, &[]);
        targets.history.refuse_held_history_for_test();
        let first = replay.history.resume_at().unwrap();
        let held_at = targets.history.held_retry_at().unwrap();
        replay.record_progress(held, targets, FanoutProgress::Deferred);
        for group in [mixed, fresh] {
            let targets = replay.take_targets(group, &[]);
            assert!(targets.history.blocked());
            if group == mixed {
                targets.history.keep_ordinary_retry();
            }
            replay.record_progress(group, targets, FanoutProgress::Deferred);
        }
        let prior = replay.earliest_retry.take();
        assert_eq!(replay.next_retry(prior), first);
        replay.retrying = true;
        tokio::time::sleep_until(first + Duration::from_secs(1)).await;
        replay.start_sweep(Some(*fresh.as_bytes()));
        replay.history.new_attempt().exhaust_selection_for_test();
        let release = replay.history.resume_at().unwrap();
        assert!(release > held_at);
        assert!(!replay.ready(held));
        assert!(!replay.ready(fresh));
        assert_eq!(replay.earliest_retry, Some(release));
        assert!(replay.ready(mixed));

        replay.selected_groups.insert(*fresh.as_bytes());
        assert!(replay.ready(fresh));
        replay.selected_groups.clear();
        // Preparation can fail or find a busy session before record_progress.
        assert!(replay.ready(fresh), "old history refusal must not survive");
        replay.active = false;
        replay.invalidate(FullReplay::Repair);
        assert!(replay.ready(held));
    }

    #[tokio::test(start_paused = true)]
    async fn control_retry_targets_held_history_does_not_park_other_groups() {
        let group = ConversationId::new([1; 32]);
        let other = ConversationId::new([2; 32]);
        let mut replay = ChannelControlReplay::new();
        let targets = replay.take_targets(group, &[]);
        targets.history.refuse_held_history_for_test();
        let shared = replay.history.resume_at().unwrap();
        let retry = shared + super::super::opaque_relay::ControlHistoryBudget::WINDOW;
        replay.record_progress(group, targets, FanoutProgress::Deferred);
        let prior = replay.earliest_retry.take();
        assert_eq!(replay.next_retry(prior), retry);
        assert!(replay.ordinary_at.is_none());
        assert_eq!(replay.backoff.idle_rounds, 0);
        tokio::time::sleep_until(shared).await;
        replay.retrying = true;
        assert!(!replay.ready(group));
        assert!(replay.ready(other));
        assert!(!replay.take_targets(other, &[]).history.blocked());
        assert_eq!(replay.earliest_retry, Some(retry));
        replay.selected_groups.insert(*group.as_bytes());
        assert!(
            replay.ready(group),
            "fresh group input bypasses the quiet wait"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn control_retry_targets_limited_deadline_does_not_advance_failure_backoff() {
        let limited = ConversationId::new([1; 32]);
        let failed = ConversationId::new([2; 32]);
        let mut replay = ChannelControlReplay::new();
        let now = tokio::time::Instant::now();
        let targets = replay.take_targets(limited, &[]);
        replay.record_progress(limited, targets, FanoutProgress::Limited);
        tokio::time::advance(CHANNEL_RECOVERY_QUIET_INTERVAL - Duration::from_secs(1)).await;
        let targets = replay.take_targets(failed, &[]);
        replay.record_progress(failed, targets, FanoutProgress::Deferred);
        let retry = tokio::time::Instant::now() + CHANNEL_RECOVERY_INTERVAL;
        let prior = replay.earliest_retry.take();
        assert_eq!(
            replay.next_retry(prior),
            now + CHANNEL_RECOVERY_QUIET_INTERVAL
        );
        tokio::time::advance(Duration::from_secs(1)).await;
        replay.retrying = true;
        replay.start_sweep(Some(*failed.as_bytes()));
        assert!(replay.ready(limited));
        assert!(!replay.ready(failed));
        assert_eq!(replay.earliest_retry, Some(retry));
        assert_eq!(replay.backoff.idle_rounds, 1);
        // A shared invalidation bypasses both kinds of wait.
        let targets = replay.take_targets(limited, &[]);
        replay.record_progress(limited, targets, FanoutProgress::Limited);
        replay.active = false;
        replay.invalidate(FullReplay::Network);
        replay.start_sweep(Some(*failed.as_bytes()));
        assert!(replay.ready(limited) && replay.ready(failed));
    }

    #[tokio::test(start_paused = true)]
    async fn replay_progress_keeps_normal_continuations_out_of_failure_backoff() {
        let mut replay = ChannelControlReplay::new();
        for _ in 0..8 {
            replay.pending_progress = FanoutProgress::More;
            assert_eq!(replay.pending_delay(), Duration::from_millis(500));
        }
        assert_eq!(replay.backoff.idle_rounds, 0);
        replay.pending_progress = FanoutProgress::Deferred;
        assert_eq!(replay.pending_delay(), CHANNEL_RECOVERY_INTERVAL);
        replay.pending_progress = FanoutProgress::More;
        assert_eq!(replay.pending_delay(), Duration::from_millis(500));
        replay.pending_progress = FanoutProgress::Deferred;
        assert_eq!(replay.pending_delay(), CHANNEL_RECOVERY_INTERVAL * 2);
        replay.pending_progress = FanoutProgress::Limited;
        assert_eq!(replay.pending_delay(), CHANNEL_RECOVERY_QUIET_INTERVAL);
        assert_eq!(replay.backoff.idle_rounds, 2);
        assert_eq!(
            FanoutProgress::More.combine(FanoutProgress::Limited),
            FanoutProgress::More
        );
        assert_eq!(
            FanoutProgress::More.combine(FanoutProgress::Deferred),
            FanoutProgress::Deferred
        );
    }

    use crate::discovery::Announce;
    use crate::identity::device::DeviceIdentity;
    use std::net::{Ipv4Addr, SocketAddr};
    use std::time::Instant;

    #[tokio::test(start_paused = true)]
    async fn live_channel_fanout_outwaits_ordinary_admission_without_taking_tcp() {
        use crate::identity::account::Account;
        use crate::node::{session::SessionError, session_pool, test_support::node_with_files};

        let dir = tempfile::tempdir().unwrap();
        let proof = Announce::new_with_account(
            &DeviceIdentity::generate(),
            &Account::generate(),
            "member",
            12345,
        );
        let (source, _, _) = node_with_files(
            dir.path(),
            DeviceIdentity::generate(),
            Account::generate(),
            &proof,
        );
        let peer = source.routing_peer(&proof.public().user_id()).unwrap();
        let key = source.peer_endpoint_key(peer.addr, &peer.public);
        let owner = source
            .sessions
            .authentication_admission(key.clone())
            .await
            .unwrap();
        let before = source.sessions.test_capacity_snapshot();
        // Neither attempt can reach the wire while the same endpoint is held.
        let attempt = || {
            source.sync_and_confirm_custody_admitted(
                ConversationId::new([1; 32]),
                EventId::new([2; 32]),
                &peer,
            )
        };
        let mut repair = Box::pin(attempt());
        let mut live = Box::pin(session_pool::live_chat(attempt()));
        assert!(futures_util::poll!(&mut repair).is_pending());
        assert!(futures_util::poll!(&mut live).is_pending());
        tokio::time::advance(Duration::from_secs(3)).await;
        assert!(matches!(
            futures_util::poll!(&mut repair),
            std::task::Poll::Ready(Err(SessionError::Transport(error)))
                if session_pool::local_capacity_busy(&error)
        ));
        assert!(futures_util::poll!(&mut live).is_pending());
        assert_eq!(source.sessions.test_capacity_snapshot(), before);
        drop(live);
        drop(owner);
        assert!(source.sessions.authentication_admission(key).await.is_ok());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn confirming_fanout_retains_retry_after_authenticated_sync_closes() {
        confirming_fanout_failed_exchange_fixture(false).await;
    }

    #[tokio::test]
    async fn confirming_fanout_retains_retry_after_authenticated_sync_times_out() {
        confirming_fanout_failed_exchange_fixture(true).await;
    }

    async fn confirming_fanout_failed_exchange_fixture(hold_until_timeout: bool) {
        use crate::{identity::account::Account, node::test_support::node_with_files};
        let dir = tempfile::tempdir().unwrap();
        let holder_identity = DeviceIdentity::generate();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let proof = Announce::new_with_account(
            &holder_identity,
            &Account::generate(),
            "holder",
            listener.local_addr().unwrap().port(),
        );
        let (source, _, _) = node_with_files(
            dir.path(),
            DeviceIdentity::generate(),
            Account::generate(),
            &proof,
        );
        source.roster.lock().unwrap().forget(&proof.public());
        assert!(source.routing_peer(&proof.public().user_id()).is_none());
        let channel = source
            .create_channel("retry sync", vec![proof.public()])
            .await
            .unwrap();
        let event = source
            .enqueue_channel_message_reply_expiring_if(channel, b"retry me", None, None, |commit| {
                commit()
            })
            .unwrap();
        source
            .roster
            .lock()
            .unwrap()
            .update(&proof, Ipv4Addr::LOCALHOST.into(), &source.user_id());
        let (ready, authenticated) = tokio::sync::oneshot::channel();
        let server_proof = proof.clone();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut connection = crate::transport::SecureChannel::accept_with_presence(
                stream,
                &holder_identity,
                Some(&server_proof),
                |_| true,
            )
            .await
            .unwrap();
            connection.recv().await.unwrap();
            ready.send(()).unwrap();
            if hold_until_timeout {
                assert!(
                    connection.recv().await.is_err(),
                    "timed-out exchange must retire its socket"
                );
            }
            // Authentication and the first sync frame precede either failure.
        });
        let sender = source.clone();
        let target = proof.public();
        let client = tokio::spawn(async move {
            sender
                .distribute_channel_targets_outcome(
                    channel,
                    &[target],
                    None,
                    false,
                    Some(event),
                    None,
                )
                .await
        });
        tokio::time::timeout(CHANNEL_RECOVERY_PEER_TIMEOUT, authenticated)
            .await
            .unwrap()
            .unwrap();
        if hold_until_timeout {
            // Real I/O and authentication are already complete; only advance
            // the existing caller-owned exchange deadline.
            tokio::time::pause();
            tokio::time::advance(CHANNEL_RECOVERY_PEER_TIMEOUT + Duration::from_secs(1)).await;
        }
        let outcome = client.await.unwrap();
        if hold_until_timeout {
            tokio::time::resume();
        }
        server.await.unwrap();
        assert!(
            outcome.failed,
            "a failed sync must reach the distribution owner"
        );
        assert!(
            outcome.deferred,
            "the committed fanout must retain its retry ticket"
        );
        assert_eq!(
            source.channel_custody_count(channel, event).unwrap(),
            Some(0)
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn channel_exact_custody_positive_after_local_stale_history_confirms_second_account() {
        local_stale_history_custody_fixture(true, false).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn channel_exact_custody_negative_after_local_stale_history_preserves_first_account() {
        local_stale_history_custody_fixture(false, false).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn channel_exact_custody_file_record_survives_stale_history() {
        local_stale_history_custody_fixture(true, true).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn channel_exact_custody_file_record_negative_does_not_claim_copy() {
        local_stale_history_custody_fixture(false, true).await;
    }

    async fn local_stale_history_custody_fixture(held: bool, file_record: bool) {
        use crate::{
            identity::account::Account,
            node::test_support::{IndependentPeerRuntime, node_with_files},
        };
        use futures_util::FutureExt;
        use std::sync::atomic::{AtomicUsize, Ordering};
        let dir = tempfile::tempdir().unwrap();
        let mut listeners = Vec::new();
        let mut identities = Vec::new();
        let mut accounts = Vec::new();
        let mut proofs = Vec::new();
        for _ in 0..3 {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let identity = DeviceIdentity::generate();
            let account = Account::generate();
            proofs.push(Announce::new_with_account(
                &identity,
                &account,
                "exact holder",
                listener.local_addr().unwrap().port(),
            ));
            listeners.push(listener);
            identities.push(identity);
            accounts.push(account);
        }
        let nodes: Vec<_> = identities
            .into_iter()
            .zip(accounts)
            .enumerate()
            .map(|(index, (identity, account))| {
                node_with_files(
                    &dir.path().join(format!("stale-{index}")),
                    identity,
                    account,
                    &proofs[0],
                )
                .0
            })
            .collect();
        for node in &nodes {
            for proof in &proofs {
                node.roster.lock().unwrap().update(
                    proof,
                    Ipv4Addr::LOCALHOST.into(),
                    &node.user_id(),
                );
            }
        }
        let mut hosts = Vec::new();
        for (node, listener) in nodes.iter().cloned().zip(listeners) {
            let mut host = IndependentPeerRuntime::start_multithreaded_with(
                node,
                listener,
                |node, listener| node.run_inbound_connections_for_test(listener),
            )
            .await;
            host.launch();
            hosts.push(host);
        }
        let source = &nodes[0];
        let first = &nodes[1];
        let target = &nodes[2];
        let outcome = std::panic::AssertUnwindSafe(async {
            let channel = source.create_channel("Exact custody independent of stale history",
                vec![first.identity.public(), target.identity.public()]).await.unwrap();
            tokio::time::timeout(Duration::from_secs(30), async {
                loop {
                    let mut local = true;
                    for node in [source, target] {
                        match node.prepare_account_group_fanout(channel).await {
                            Ok(()) => {}
                            Err(NodeError::Log(LogError::StaleCursor)) => { local = false; continue; }
                            Err(error) => panic!("cold exact-holder preparation failed: {error}"),
                        }
                        local &= node.account_group_access(channel).unwrap().execution
                            == crate::node::AccountGroupExecution::Local;
                    }
                    if local { break; }
                    source.distribute_account_group_effects(channel, &source.channel_members(channel)).await;
                    tokio::time::sleep(Duration::from_millis(500)).await;
                }
            }).await.expect("cold group metadata must settle before injecting view invalidation");
            source.roster.lock().unwrap().forget(&target.identity.public());
            source.sessions.clear();
            let event = if file_record {
                let path = dir.path().join("record.bin");
                std::fs::write(&path, b"file bytes are separate from the message record").unwrap();
                source.send_file_channel(channel, &path, crate::file::FileKind::File).await.unwrap();
                source.log.lock().unwrap().events(&channel).unwrap().into_iter()
                    .find(|event| event.kind == EventKind::FileManifest).unwrap().id
            } else {
                source.send_channel_message(channel, b"Original retained before unrelated history failure").await.unwrap();
                source.log.lock().unwrap().message_keys_after(channel,
                    crate::eventlog::event::Author::from_ed25519(source.identity.public().ed25519_pub), None, 2)
                    .unwrap().into_iter().next().unwrap().1
            };
            tokio::time::timeout(CHANNEL_RECOVERY_PEER_TIMEOUT, async {
                while source.channel_custody_count(channel, event).unwrap() != Some(1)
                    || first.log.lock().unwrap().get(&event).unwrap().is_none() {
                    source.distribute_channel_confirming(channel, &[first.identity.public()], Some(event)).await;
                    tokio::time::sleep(Duration::from_millis(500)).await;
                }
            }).await.expect("normal first-holder setup must finish before view invalidation");
            assert_eq!(source.channel_custody_count(channel, event).unwrap(), Some(1));
            assert!(first.log.lock().unwrap().get(&event).unwrap().is_some());
            assert!(target.log.lock().unwrap().get(&event).unwrap().is_none());
            if held {
                target.roster.lock().unwrap().forget(&source.identity.public());
                target.sessions.clear();
                tokio::time::timeout(CHANNEL_RECOVERY_PEER_TIMEOUT, async {
                    while target.log.lock().unwrap().get(&event).unwrap().is_none() {
                        target.pull_channel_from_members(channel, 0, false, None).await;
                        tokio::time::sleep(Duration::from_millis(500)).await;
                    }
                }).await.expect("normal adjacent member pull must finish before view invalidation");
                assert!(target.log.lock().unwrap().get(&event).unwrap().is_some(),
                    "positive custody must be backed by a real member pull and retained original");
            }
            for node in &nodes {
                for proof in &proofs { node.roster.lock().unwrap().update(proof, Ipv4Addr::LOCALHOST.into(), &node.user_id()); }
            }
            let group_members = source.channel_members(channel);
            let peer = source.routing_peer(&target.user_id()).unwrap();
            let invalidations = Arc::new(AtomicUsize::new(0));
            *source.account_client_test_hook.lock().unwrap() = Some(Arc::new({
                let weak = Arc::downgrade(source);
                let expected = target.identity.public();
                let invalidations = invalidations.clone();
                move |peer, phase| {
                    if peer == expected && (phase == "network_view_captured" || phase == "network_view_requalified") && invalidations.load(Ordering::SeqCst) < 2 {
                        let node = weak.upgrade().unwrap();
                        let profile = node.device_sync_policy().profile;
                        // Invalidate the actual finite source view through a real
                        // private policy revision. Group grant, wrapper and
                        // sharing policy remain unchanged.
                        node.set_device_sync_category(crate::node::SyncCategory::Profile, !profile).unwrap();
                        invalidations.fetch_add(1, Ordering::SeqCst);
                    }
                }
            }));
            let failure = tokio::time::timeout(CHANNEL_RECOVERY_PEER_TIMEOUT, async {
                loop {
                    let round = source.sync_and_confirm_custody_admitted(channel, event, &peer).await;
                    match &round {
                        Ok(turn) if !turn.complete && !turn.limited => {
                            // A remote preparation More precedes capture of a
                            // local view, so it has not reached the fault yet.
                            tokio::time::sleep(Duration::from_millis(500)).await;
                        }
                        _ => break round,
                    }
                }
            }).await.expect("the real local view capture must reach its injected invalidation");
            assert!(matches!(failure, Err(super::super::session::SessionError::Store(LogError::StaleCursor))),
                "the helper must preserve the actual local stale-view failure: {failure:?}");
            let distribution = tokio::time::timeout(CHANNEL_RECOVERY_PEER_TIMEOUT, async {
                loop {
                    let turn = source.distribute_channel_targets_outcome(channel,
                        &[target.identity.public()], None, false, Some(event), None).await;
                    if turn.more && !turn.failed && !turn.deferred {
                        tokio::time::sleep(Duration::from_millis(500)).await;
                    } else {
                        break turn;
                    }
                }
            }).await.expect("the distribution must reach the second actual source invalidation");
            assert!(distribution.failed && distribution.deferred,
                "independent exact custody must not falsely finish the interrupted history/control round");
            assert_eq!(invalidations.load(Ordering::SeqCst), 2);
            assert_eq!(source.channel_members(channel), group_members);
            assert_eq!(target.log.lock().unwrap().get(&event).unwrap().is_some(), held,
                "the failed whole-history exchange must not copy or delete the exact target");
            assert_eq!(source.channel_custody_count(channel, event).unwrap(), Some(1 + usize::from(held)),
                "a stale unrelated history view cannot suppress independent exact holder evidence");
            let observations = source.channel_custody_observations(channel, event);
            assert!(observations.iter().any(|meta| matches!(&meta.key,
                crate::node::account_documents::AccountDocumentKey::ChannelCustody { holder, .. }
                    if holder == &target.user_id()) && meta.tombstone != held),
                "both positive and negative answers require a fresh authenticated exact observation");
        }).catch_unwind().await;
        source.account_client_test_hook.lock().unwrap().take();
        for host in hosts {
            host.stop().await;
        }
        if let Err(error) = outcome {
            std::panic::resume_unwind(error);
        }
    }

    async fn custody_notification_probe_fixture(sync: bool) {
        use crate::{
            identity::account::Account,
            node::test_support::{IndependentPeerRuntime, node_with_files},
        };
        use futures_util::FutureExt;
        let dir = tempfile::tempdir().unwrap();
        let account = Account::generate();
        let remote_account = Account::generate();
        let identity = DeviceIdentity::generate();
        let remote_identity = DeviceIdentity::generate();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let proof =
            Announce::new_with_account(&remote_identity, &remote_account, "holder", address.port());
        let (source, _, _) = node_with_files(&dir.path().join("source"), identity, account, &proof);
        let own = Announce::new_with_account(&source.identity, &source.account, "source", 1);
        let (holder, _, _) = node_with_files(
            &dir.path().join("holder"),
            remote_identity,
            remote_account,
            &own,
        );
        let mut server = IndependentPeerRuntime::start_multithreaded_with(
            holder.clone(),
            listener,
            |node, listener| node.run_inbound_connections_for_test(listener),
        )
        .await;
        server.launch();
        let outcome = std::panic::AssertUnwindSafe(async {
            let channel = source
                .create_channel("custody notification", vec![holder.identity.public()])
                .await
                .unwrap();
            let event = source
                .enqueue_channel_message_reply_expiring_if(
                    channel,
                    b"held probe",
                    None,
                    None,
                    |commit| commit(),
                )
                .unwrap();
            let peer = source.routing_peer(&holder.user_id()).unwrap();
            tokio::time::timeout(CHANNEL_RECOVERY_PEER_TIMEOUT, async {
                loop {
                    let turn = source
                        .sync_and_confirm_custody_admitted(channel, event, &peer)
                        .await
                        .unwrap();
                    holder.process_channel(channel);
                    if turn.complete
                        && holder.log.lock().unwrap().get(&event).unwrap().is_some()
                        && source.channel_custody_count(channel, event).unwrap() == Some(1)
                    {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(500)).await;
                }
            })
            .await
            .expect("normal exact-copy setup must finish before measuring notifications");
            assert!(holder.log.lock().unwrap().get(&event).unwrap().is_some());
            // Leave the published positive witness unchanged. The first probe
            // must still notify when it repairs only the local custody fact.
            source
                .channel_custody
                .lock()
                .unwrap()
                .revoke(event, &holder.user_id())
                .unwrap();
            let first = source.delivery_status_notify.notified();
            tokio::pin!(first);
            first.as_mut().enable();
            if sync {
                source
                    .sync_and_confirm_custody_admitted(channel, event, &peer)
                    .await
                    .unwrap();
            } else {
                source
                    .recheck_channel_custody_peer(channel, event, &peer)
                    .await;
            }
            assert!(
                first.as_mut().now_or_never().is_some(),
                "first held fact must notify even with an unchanged document"
            );
            assert!(
                source
                    .channel_custody
                    .lock()
                    .unwrap()
                    .peers(event)
                    .unwrap()
                    .contains(&holder.user_id())
            );
            let repeated = source.delivery_status_notify.notified();
            tokio::pin!(repeated);
            repeated.as_mut().enable();
            if sync {
                source
                    .sync_and_confirm_custody_admitted(channel, event, &peer)
                    .await
                    .unwrap();
            } else {
                source
                    .recheck_channel_custody_peer(channel, event, &peer)
                    .await;
            }
            let unchanged_held_woke = repeated.as_mut().now_or_never().is_some();
            // An authenticated negative for an absent event retracts a real
            // journal positive, then remains quiet on the identical next probe.
            let absent = EventId::new([243; 32]);
            source
                .publish_channel_custody(channel, absent, &peer.public, false, false, false)
                .unwrap();
            source
                .channel_custody
                .lock()
                .unwrap()
                .confirm(absent, &holder.user_id())
                .unwrap();
            let revoked = source.delivery_status_notify.notified();
            tokio::pin!(revoked);
            revoked.as_mut().enable();
            source
                .recheck_channel_custody_peer(channel, absent, &peer)
                .await;
            assert!(
                revoked.as_mut().now_or_never().is_some(),
                "first negative must notify when it retracts custody"
            );
            assert!(
                !source
                    .channel_custody
                    .lock()
                    .unwrap()
                    .peers(absent)
                    .unwrap()
                    .contains(&holder.user_id())
            );
            let negative = source.delivery_status_notify.notified();
            tokio::pin!(negative);
            negative.as_mut().enable();
            source
                .recheck_channel_custody_peer(channel, absent, &peer)
                .await;
            let unchanged_negative_woke = negative.as_mut().now_or_never().is_some();
            let document = source.delivery_status_notify.notified();
            tokio::pin!(document);
            document.as_mut().enable();
            source
                .publish_channel_custody(
                    channel,
                    EventId::new([244; 32]),
                    &peer.public,
                    false,
                    false,
                    false,
                )
                .unwrap();
            assert!(
                document.as_mut().now_or_never().is_some(),
                "a changed shared witness retains its independent notification"
            );
            assert!(
                !unchanged_held_woke,
                "unchanged held probe must not wake delivery status"
            );
            assert!(
                !unchanged_negative_woke,
                "unchanged negative probe must not wake delivery status"
            );
        })
        .catch_unwind()
        .await;
        server.stop().await;
        source.runtime_work.close();
        source.runtime_work.drain().await;
        if let Err(panic) = outcome {
            std::panic::resume_unwind(panic);
        }
    }

    struct ControlRetryProbe {
        wake_reasons: Arc<std::sync::Mutex<std::collections::VecDeque<String>>>,
        scans: Arc<std::sync::atomic::AtomicUsize>,
        dispatches: Arc<std::sync::atomic::AtomicUsize>,
        groups: Arc<std::sync::Mutex<HashSet<String>>>,
        per_group: Arc<std::sync::Mutex<HashMap<String, usize>>>,
        local_lanes: Arc<std::sync::Mutex<HashMap<String, usize>>>,
        distributed: tokio::sync::mpsc::UnboundedReceiver<()>,
        completed: tokio::sync::mpsc::UnboundedReceiver<()>,
        selected: tokio::sync::mpsc::UnboundedReceiver<()>,
        local_idle: tokio::sync::mpsc::UnboundedReceiver<()>,
        control_idle: tokio::sync::watch::Receiver<Option<(usize, usize)>>,
    }

    fn control_retry_probe(node: &Node) -> ControlRetryProbe {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let wake_reasons = Arc::new(std::sync::Mutex::new(std::collections::VecDeque::new()));
        let scans = Arc::new(AtomicUsize::new(0));
        let dispatches = Arc::new(AtomicUsize::new(0));
        let groups = Arc::new(std::sync::Mutex::new(HashSet::new()));
        let per_group = Arc::new(std::sync::Mutex::new(HashMap::<String, usize>::new()));
        let local_lanes = Arc::new(std::sync::Mutex::new(HashMap::<String, usize>::new()));
        let (distributed, distribution_receiver) = tokio::sync::mpsc::unbounded_channel();
        let (completed, completion_receiver) = tokio::sync::mpsc::unbounded_channel();
        let (selected, receiver) = tokio::sync::mpsc::unbounded_channel();
        let (local_idle, idle_receiver) = tokio::sync::mpsc::unbounded_channel();
        let (control_idle, control_idle_receiver) = tokio::sync::watch::channel(None);
        *node.account_client_test_hook.lock().unwrap() = Some(Arc::new({
            let wake_reasons = wake_reasons.clone();
            let scans = scans.clone();
            let dispatches = dispatches.clone();
            let groups = groups.clone();
            let per_group = per_group.clone();
            let local_lanes = local_lanes.clone();
            move |_, phase| {
                if phase.starts_with("channel_control_input ") {
                    let mut reasons = wake_reasons.lock().unwrap();
                    if reasons.len() == 128 {
                        reasons.pop_front();
                    }
                    reasons.push_back(phase.to_owned());
                }

                if phase == "channel_control_retry_wait_resumed"
                    || phase.starts_with("channel_control_retry_selected count=")
                {
                    control_idle.send_replace(None);
                }
                if phase == "channel_control_retry_idle_wait" {
                    control_idle.send_replace(Some((
                        scans.load(Ordering::SeqCst),
                        dispatches.load(Ordering::SeqCst),
                    )));
                }
                if phase.starts_with("channel_recovery_") && phase.ends_with("_entered") {
                    *local_lanes
                        .lock()
                        .unwrap()
                        .entry(phase.to_owned())
                        .or_default() += 1;
                }
                if phase == "channel_recovery_local_idle_wait" {
                    let _ = local_idle.send(());
                }
                if phase == "channel_control_retry_complete" {
                    let _ = completed.send(());
                }
                if let Some(channel) = phase.strip_prefix("channel_control_retry_distributed ") {
                    dispatches.fetch_add(1, Ordering::SeqCst);
                    groups.lock().unwrap().insert(channel.to_owned());
                    *per_group
                        .lock()
                        .unwrap()
                        .entry(channel.to_owned())
                        .or_default() += 1;
                    let _ = distributed.send(());
                }
                if phase.starts_with("channel_control_retry_selected count=") {
                    scans.fetch_add(1, Ordering::SeqCst);
                    let _ = selected.send(());
                }
            }
        }));
        ControlRetryProbe {
            wake_reasons,
            scans,
            dispatches,
            groups,
            per_group,
            local_lanes,
            distributed: distribution_receiver,
            completed: completion_receiver,
            selected: receiver,
            local_idle: idle_receiver,
            control_idle: control_idle_receiver,
        }
    }

    fn control_retry_node(path: &std::path::Path) -> Arc<Node> {
        let (dm, _) = tokio::sync::mpsc::unbounded_channel();
        let (messages, _) = tokio::sync::mpsc::unbounded_channel();
        let (files, _) = tokio::sync::mpsc::unbounded_channel();
        Node::open(
            DeviceIdentity::generate(),
            Arc::new(std::sync::Mutex::new(
                crate::discovery::roster::Roster::default(),
            )),
            dm,
            messages,
            files,
            &path.join("events.log"),
            &path.join("sent.log"),
            "pw",
        )
        .unwrap()
    }

    async fn stop_control_retry_owner(node: &Arc<Node>, worker: tokio::task::JoinHandle<()>) {
        worker.abort();
        let _ = worker.await;
        node.runtime_work.close();
        node.sessions.clear();
        node.runtime_work.drain().await;
    }

    #[tokio::test]
    async fn accept_owner_held_control_keeps_background_metadata_publication_progressing() {
        use std::sync::atomic::Ordering;
        // Explicit legacy-Core factory: no modern account auto-enrollment can
        // prepare this metadata on behalf of the recovery owner under test.
        let dir = tempfile::tempdir().unwrap();
        let node = control_retry_node(dir.path());
        let peer = DeviceIdentity::generate();
        let channel = node
            .create_channel("held control metadata", vec![peer.public()])
            .await
            .unwrap();
        node.set_channel_replica_enabled(channel, true)
            .await
            .unwrap();
        node.set_channel_announcement_if(channel, Some("signed metadata"), None, |commit| commit())
            .await
            .unwrap();
        let publication = node
            .log
            .lock()
            .unwrap()
            .events(&channel)
            .unwrap()
            .into_iter()
            .find(|event| event.kind == EventKind::ChannelMetadata)
            .unwrap();
        // Finish initial local preparation BEFORE introducing the held remote.
        for _ in 0..128 {
            node.retry_channel_plaintext();
            let _ = node.retry_group_metadata().unwrap();
        }
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let proof = Announce::new(&peer, "held control peer", address.port());
        let (accepted, mut arrivals) = tokio::sync::mpsc::unbounded_channel();
        let (release, mut held) = tokio::sync::oneshot::channel();
        let server = tokio::spawn(async move {
            let mut sockets = Vec::new();
            loop {
                tokio::select! {
                    _ = &mut held => break,
                    incoming = listener.accept(), if sockets.len() < 16 => {
                        let (socket, _) = incoming.unwrap();
                        // Hold the actual TCP/Noise handshake owner. No fake
                        // future stands in for the production control exchange.
                        sockets.push(socket);
                        let _ = accepted.send(());
                    }
                }
            }
            drop(sockets);
        });
        let mut probe = control_retry_probe(&node);
        let original_hook = node
            .account_client_test_hook
            .lock()
            .unwrap()
            .clone()
            .unwrap();
        let (local_done, mut local_completions) = tokio::sync::mpsc::unbounded_channel();
        *node.account_client_test_hook.lock().unwrap() = Some(Arc::new(move |peer, phase| {
            if phase == "channel_recovery_group_metadata_done" {
                let _ = local_done.send(());
            }
            original_hook(peer, phase);
        }));
        // Keep BOTH actual local/control children under their production parent,
        // but exclude independent account and periodic joined-group networking.
        let roster_changes = node.roster.lock().unwrap().changes();
        let worker = tokio::spawn(node.clone().run_channel_recovery_with_maintenance(
            roster_changes,
            false,
            std::future::pending(),
        ));
        let local_settled =
            tokio::time::timeout(Duration::from_secs(3), local_completions.recv()).await;
        let controls_settled =
            tokio::time::timeout(Duration::from_secs(3), probe.completed.recv()).await;
        let before = probe.dispatches.load(Ordering::SeqCst);
        while probe.selected.try_recv().is_ok() {}
        // Keep the production roster source attached. Notification-only mode
        // prevents an unrelated periodic pull from owning the held endpoint.
        node.roster
            .lock()
            .unwrap()
            .update(&proof, address.ip(), &node.user_id());
        let selected = tokio::time::timeout(Duration::from_secs(3), probe.selected.recv()).await;
        let connected = tokio::time::timeout(Duration::from_secs(3), arrivals.recv()).await;
        // Reuse a valid owner-signed publication envelope with a fresh signed
        // event/ancestry. The mutator does NOT call a metadata display getter,
        // set_channel_announcement, retry_group_metadata, or await_metadata.
        node.append_event(
            channel,
            EventKind::ChannelMetadata,
            publication.ciphertext.clone(),
        )
        .unwrap();
        let pending = node
            .log
            .lock()
            .unwrap()
            .events(&channel)
            .unwrap()
            .into_iter()
            .find(|event| event.kind == EventKind::ChannelMetadata && event.id != publication.id)
            .unwrap();
        node.process_channel(channel); // Canonical reception only; no field index preparation.
        let database = node.channel_checkpoints.profile().database();
        let published = || {
            database
                .read(|c| {
                    Ok(c.query_row(
                        "SELECT EXISTS(SELECT 1 FROM group_metadata_publications WHERE event=?1)",
                        [pending.id.as_bytes().as_slice()],
                        |row| row.get::<_, bool>(0),
                    )?)
                })
                .unwrap()
        };
        let initially_unpublished = !published();
        // Actual retained wake after a real source append. Read-only SQL is the
        // oracle; observing metadata must never prepare it in this fixture.
        node.channel_recovery_notify.notify_one();
        let progress = tokio::time::timeout(Duration::from_secs(1), async {
            loop {
                if published() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await;
        let control_still_held = probe.dispatches.load(Ordering::SeqCst) == before;
        let server_still_held = !server.is_finished();
        // Preserve the observation BEFORE releasing the real control socket.
        let _ = release.send(());
        server.await.unwrap();
        worker.abort();
        let _ = worker.await;
        // Validation only AFTER preserving the before-release result. This is
        // not the progress oracle: it diagnoses an invalid publication fixture.
        for _ in 0..128 {
            let _ = node.retry_group_metadata().unwrap();
        }
        let valid_after_release = published();
        node.runtime_work.close();
        node.sessions.clear();
        node.runtime_work.drain().await;
        eprintln!(
            "held metadata: local_settled={} controls_settled={} before_release={} after_release_valid={valid_after_release}",
            matches!(local_settled, Ok(Some(()))),
            matches!(controls_settled, Ok(Some(()))),
            progress.is_ok()
        );
        assert!(
            matches!(local_settled, Ok(Some(()))) && matches!(controls_settled, Ok(Some(()))),
            "both real child owners must settle before introducing the held peer"
        );
        assert!(
            valid_after_release,
            "manual post-release validation must accept the actual signed publication fixture"
        );
        assert!(
            matches!(selected, Ok(Some(()))),
            "actual control owner must select its durable replay"
        );
        assert!(
            matches!(connected, Ok(Some(()))),
            "actual pending control must reach a TCP/Noise owner"
        );
        assert!(
            initially_unpublished,
            "foreground source mutation must not satisfy the field-index oracle"
        );
        assert!(
            control_still_held && server_still_held,
            "control network ownership must remain held during local observation"
        );
        assert!(
            progress.is_ok(),
            "background metadata publication must finish before held control release"
        );
    }

    // Only the optimistic source guard's explicit stale result is pending.
    // Publication checks that guard before allocation/append; other failures
    // must not become successful fixture preparation or a quiet baseline.
    fn control_metadata_setup_value<T>(result: Result<T, NodeError>) -> Option<T> {
        match result {
            Ok(value) => Some(value),
            Err(NodeError::Log(LogError::StaleCursor)) => None,
            Err(error) => panic!("control metadata setup failed: {error}"),
        }
    }

    async fn retry_control_metadata_setup<T, F>(mut operation: impl FnMut() -> F) -> T
    where
        F: std::future::Future<Output = Result<T, NodeError>>,
    {
        loop {
            if let Some(value) = control_metadata_setup_value(operation().await) {
                return value;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    #[tokio::test]
    async fn accept_owner_metadata_setup_retries_stale_operation_until_ready() {
        let mut responses = [Err(NodeError::Log(LogError::StaleCursor)), Ok(42)].into_iter();
        let value = retry_control_metadata_setup(|| {
            std::future::ready(responses.next().expect("unexpected extra attempt"))
        })
        .await;
        assert_eq!(value, 42);
        assert!(responses.next().is_none());
    }

    #[test]
    fn accept_owner_metadata_setup_preserves_ready_and_explicitly_stale_results() {
        assert_eq!(control_metadata_setup_value(Ok(())), Some(()));
        assert!(
            control_metadata_setup_value::<()>(Err(NodeError::Log(LogError::StaleCursor)))
                .is_none()
        );
    }

    #[test]
    #[should_panic(expected = "control metadata setup failed:")]
    fn accept_owner_metadata_setup_rejects_storage_failure() {
        control_metadata_setup_value::<()>(Err(NodeError::Log(LogError::Io(
            std::io::Error::other("failed storage"),
        ))));
    }

    #[test]
    #[should_panic(expected = "control metadata setup failed:")]
    fn accept_owner_metadata_setup_rejects_authorization_failure() {
        control_metadata_setup_value::<()>(Err(NodeError::Authorization("denied".into())));
    }

    #[test]
    #[should_panic(expected = "control metadata setup failed:")]
    fn accept_owner_metadata_setup_rejects_revision_conflict() {
        control_metadata_setup_value::<()>(Err(NodeError::RequestConflict));
    }

    fn fixture_accept_ids(node: &Node, group: ConversationId) -> Result<Vec<EventId>, NodeError> {
        Ok(node
            .log
            .lock()
            .unwrap()
            .events(&group)?
            .into_iter()
            .filter(|event| {
                event.kind == EventKind::ChannelAccept
                    && event.author.ed25519_pub() == &node.identity.public().ed25519_pub
            })
            .map(|event| event.id)
            .collect())
    }

    async fn accept_fixture_invitation(node: &Arc<Node>, group: ConversationId) {
        retry_control_metadata_setup(|| async {
            // Acceptance can return StaleCursor during the read after commit.
            // Recover that exact signed event before considering another write.
            let accepts = fixture_accept_ids(node, group)?;
            match accepts.as_slice() {
                [] => node.accept_channel_invite(group).await?,
                [event] => {
                    node.await_channel_metadata(group).await?;
                    let projection = node.account_group_projection(group)?;
                    assert!(projection.is_authorized(*event)?);
                    node.distribute_channel(group, &node.channel_members(group))
                        .await;
                }
                _ => panic!("fixture authored duplicate accept events"),
            }
            Ok(())
        })
        .await;
    }

    // These two real accept loops have no discovery sender. Keep their signed
    // observations live until both owners park, without restarting setup or
    // leaving a heartbeat task running during the unchanged-input measurement.
    async fn with_control_fixture_presence<T>(
        setup: impl std::future::Future<Output = T>,
        mut refresh: impl FnMut(),
    ) -> Result<T, tokio::time::error::Elapsed> {
        crate::node::account_group::functional_account_convergence(async {
            tokio::pin!(setup);
            loop {
                refresh();
                tokio::select! {
                    result = &mut setup => return result,
                    _ = tokio::time::sleep(crate::discovery::roster::PUBLIC_PRESENCE_TTL / 2) => {}
                }
            }
        })
        .await
    }

    #[tokio::test(start_paused = true)]
    async fn accept_owner_slow_setup_keeps_presence_until_idle_only() {
        let ttl = crate::discovery::roster::PUBLIC_PRESENCE_TTL;
        let mut observations = Vec::new();
        let start = tokio::time::Instant::now();
        with_control_fixture_presence(tokio::time::sleep(Duration::from_secs(21)), || {
            observations.push(start.elapsed());
        })
        .await
        .unwrap();
        assert_eq!(observations.len(), 3);
        assert!(
            observations.last().copied().unwrap() + ttl > start.elapsed() + Duration::from_secs(3)
        );
        let mut attempts = 0;
        let timeout =
            with_control_fixture_presence(std::future::pending::<()>(), || attempts += 1).await;
        assert!(timeout.is_err());
        assert!(attempts > 1);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn two_full_accept_owners_settle_signed_controls_without_replay_feedback() {
        use crate::{
            identity::account::Account,
            node::test_support::{node_with_files, settle_group_metadata},
        };
        use futures_util::FutureExt;
        use std::sync::atomic::Ordering;

        let dirs = [tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap()];
        let identities = [DeviceIdentity::generate(), DeviceIdentity::generate()];
        let accounts = [Account::generate(), Account::generate()];
        let left_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let right_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addresses = [
            left_listener.local_addr().unwrap(),
            right_listener.local_addr().unwrap(),
        ];
        let proofs = [
            Announce::new_with_account(&identities[0], &accounts[0], "left", addresses[0].port()),
            Announce::new_with_account(&identities[1], &accounts[1], "right", addresses[1].port()),
        ];
        let [left_identity, right_identity] = identities;
        let [left_account, right_account] = accounts;
        let (left, _left_messages, _left_files) =
            node_with_files(dirs[0].path(), left_identity, left_account, &proofs[1]);
        let (right, _right_messages, _right_files) =
            node_with_files(dirs[1].path(), right_identity, right_account, &proofs[0]);
        let nodes = [left, right];
        for node in &nodes {
            node.set_post_office_enabled(false);
        }
        let mut probes = [
            control_retry_probe(&nodes[0]),
            control_retry_probe(&nodes[1]),
        ];
        // Both listeners run the complete production parent, including account,
        // custody, local metadata and the independent control recovery child.
        let workers = [
            tokio::spawn(nodes[0].clone().run_accept_loop(left_listener)),
            tokio::spawn(nodes[1].clone().run_accept_loop(right_listener)),
        ];
        let phase = std::cell::Cell::new("invitation setup");
        let outcome = std::panic::AssertUnwindSafe(async {
            let refresh = || {
                for (index, node) in nodes.iter().enumerate() {
                    assert!(node.roster.lock().unwrap().update(
                        &proofs[1 - index],
                        std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST),
                        &node.user_id(),
                    ).accepted());
                }
            };
            let warmup = Box::pin(async {
                let group = nodes[0].create_channel_invited("settled duplex controls", vec![nodes[1].identity.public()]).await.unwrap();
                settle_group_metadata(&nodes[1], group);
                accept_fixture_invitation(&nodes[1], group).await;
                for node in &nodes {
                    retry_control_metadata_setup(|| node.set_channel_replica_enabled(group, true)).await;
                }
                // Both real parents can advance this source between preparation
                // and its guarded append. Retry only that precommit rejection
                // inside the original shared twenty-second fixture deadline.
                retry_control_metadata_setup(|| nodes[0].set_channel_announcement_if(group, Some("signed metadata before observation"), None, |commit| commit())).await;
                phase.set("authenticated duplex warmup");
                // Explicit authenticated warmup is not the measured oracle: each
                // full parent must serve the real session in both directions.
                for (from, to) in [(0, 1), (1, 0)] {
                    loop {
                        // The live parents also dial during setup. Local admission
                        // pressure can defer this warmup before a session exists.
                        let mut connection = match nodes[from].privacy_dial(addresses[to], &nodes[to].identity.public()).await {
                            Ok(connection) => connection,
                            Err(error) if super::super::session_pool::local_capacity_busy(&error) => {
                                tokio::task::yield_now().await;
                                continue;
                            }
                            Err(error) => panic!("authenticated duplex dial failed: {error}"),
                        };
                        let store = nodes[from].sync_store(&nodes[to].identity.public());
                        match super::super::session::request_round(&mut connection, &store, group).await {
                            Ok(_) => break,
                            Err(super::super::session::SessionError::Store(LogError::StaleCursor)) => {},
                            Err(error) if super::super::session_pool::retryable_sync_error(&error) => {},
                            Err(error) => panic!("authenticated duplex warmup failed: {error}"),
                        }
                        // Concurrent control publication can invalidate this
                        // setup stream. Reopen within the original outer budget;
                        // the later unchanged-source window remains the oracle.
                        tokio::task::yield_now().await;
                    }
                }
                phase.set("signed account authority convergence");
                // Accepting the invitation makes the group eligible for an
                // independent authority upgrade. Both control owners can park
                // before that final signed event is published and replicated.
                loop {
                    let [left, right] = nodes.each_ref().map(|node| {
                        control_metadata_setup_value(
                            node.account_group_projection(group).map_err(NodeError::Log),
                        )
                        .and_then(|projection| projection.authority.current_event())
                    });
                    if left.is_some() && left == right {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
                phase.set("local metadata query readiness");
                for node in &nodes {
                    settle_group_metadata(node, group);
                    assert!(node.channels.lock().unwrap().pending_control_state(group, &node.user_id()).is_some(), "retained signed controls remain permanent replay facts after successful sync");
                    // Canonical presentation and the selected field index own
                    // separate bounded continuations. Finish actual field-query
                    // readiness during warmup, inside the original outer budget.
                    let metadata = loop {
                        if let Some(metadata) = control_metadata_setup_value(node.channel_metadata(group))
                            && !metadata.query_pending {
                            break metadata;
                        }
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    };
                    assert!(!metadata.query_pending);
                    assert_eq!(metadata.announcement.unwrap().content.as_deref(), Some("signed metadata before observation"));
                }
                group
            });
            let setup = async {
                // The warmup keeps its own limit inside the shared convergence
                // budget. Only the actual parents can establish simultaneous idle.
                let group = tokio::time::timeout(Duration::from_secs(20), warmup)
                    .await.unwrap_or_else(|_| panic!("duplex warmup timed out: phase={}", phase.get()));
                phase.set("control owners idle observation");
                // Observe retained CURRENT idle state, not queued historical
                // acknowledgements. Leaving the real wait clears this state.
                loop {
                    for probe in &mut probes {
                        loop {
                            let idle = *probe.control_idle.borrow_and_update();
                            if idle == Some((
                                probe.scans.load(Ordering::SeqCst),
                                probe.dispatches.load(Ordering::SeqCst),
                            )) {
                                break;
                            }
                            probe.control_idle.changed().await
                                .expect("the actual control owner must remain observable");
                        }
                    }
                    if probes.iter().all(|probe| *probe.control_idle.borrow() == Some((
                        probe.scans.load(Ordering::SeqCst),
                        probe.dispatches.load(Ordering::SeqCst),
                    ))) {
                        break;
                    }
                }
                group
            };
            let group = with_control_fixture_presence(setup, refresh).await.unwrap_or_else(|_| {
                let wake_reasons: Vec<_> = probes.iter().map(|probe| probe.wake_reasons.lock().unwrap().clone()).collect();
                panic!("real two-parent control fixture must finish setup within its bounded protocol window: phase={} wake_reasons={wake_reasons:?}", phase.get());
            });
            let snapshot = || nodes.iter().zip(&probes).map(|(node, probe)| (
                node.log.lock().unwrap().repository().unwrap().source_revision().unwrap(),
                probe.scans.load(Ordering::SeqCst),
                probe.dispatches.load(Ordering::SeqCst),
            )).collect::<Vec<_>>();
            // The unchanged-input oracle is valid only while the public
            // route evidence remains live for the entire quiet window.
            let quiet_window = Duration::from_secs(3);
            let quiet_end = Instant::now() + quiet_window;
            for (index, node) in nodes.iter().enumerate() {
                let deadline = node.roster.lock().unwrap()
                    .get(&proofs[1 - index].user_id)
                    .and_then(|peer| peer.presence_deadline(Instant::now()));
                assert!(deadline.is_some_and(|at| at > quiet_end),
                    "quiet observation requires a live public route on node {index}: {deadline:?} vs {quiet_end:?}");
            }
            for probe in &probes { probe.wake_reasons.lock().unwrap().clear(); }
            let before = snapshot();
            assert!(before.iter().all(|(_, scans, dispatches)| *scans > 0 && *dispatches > 0), "both real control owners must have selected and completed outbound work before observation: {before:?}");
            // No foreground preparation, manual retry, fake publisher or
            // source mutation occurs inside this sub-repair window.
            tokio::time::sleep(quiet_window).await;
            let after = snapshot();
            eprintln!("two full authenticated parents (source, scans, distributions): {before:?} -> {after:?}");
            assert_eq!(before.iter().map(|row| row.0).collect::<Vec<_>>(), after.iter().map(|row| row.0).collect::<Vec<_>>(), "source movement indicates unfinished catch-up rather than a qualified unchanged-source replay regression");
            let wake_reasons: Vec<_> = probes.iter().map(|probe| probe.wake_reasons.lock().unwrap().clone()).collect();
            assert_eq!(after, before, "successful retained controls must settle across two full authenticated parents before sparse repair: wake_reasons={wake_reasons:?}");
            // Re-enter setup after the quiet-window oracle with a committed accept.
            let signed = fixture_accept_ids(&nodes[1], group).unwrap();
            assert_eq!(signed.len(), 1);
            tokio::time::timeout(Duration::from_secs(10), accept_fixture_invitation(&nodes[1], group))
                .await.expect("committed invitation recovery must finish");
            assert_eq!(fixture_accept_ids(&nodes[1], group).unwrap(), signed);
        }).catch_unwind().await;
        for (node, worker) in nodes.iter().zip(workers) {
            stop_control_retry_owner(node, worker).await;
        }
        if let Err(panic) = outcome {
            std::panic::resume_unwind(panic);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn accept_owner_metadata_replays_one_group_without_postponing_full_repair() {
        let dir = tempfile::tempdir().unwrap();
        let node = control_retry_node(dir.path());
        let first = node
            .create_account_channel_invited_if("one", Vec::new(), |commit| commit())
            .await
            .unwrap();
        let second = node
            .create_account_channel_invited_if("two", Vec::new(), |commit| commit())
            .await
            .unwrap();
        node.set_channel_replica_enabled(first, false)
            .await
            .unwrap();
        node.set_channel_replica_enabled(second, false)
            .await
            .unwrap();
        let mut probe = control_retry_probe(&node);
        let worker = tokio::spawn(node.clone().run_channel_control_recovery_loop(true));
        let counts = || {
            let groups = probe.per_group.lock().unwrap();
            [first, second].map(|id| groups.get(&format!("{id:?}")).copied().unwrap_or(0))
        };
        let started = await_owner_phase(Duration::from_secs(5), || {
            probe.completed.try_recv().is_ok()
        })
        .await;
        let initial = counts();
        tokio::time::advance(CHANNEL_RECOVERY_QUIET_INTERVAL - Duration::from_secs(1)).await;
        node.channel_changes.send(first).unwrap();
        let changed = await_owner_phase(Duration::from_secs(5), || {
            probe.completed.try_recv().is_ok()
        })
        .await;
        let scoped = counts();
        tokio::time::advance(Duration::from_secs(1)).await;
        let repaired = await_owner_phase(Duration::from_secs(5), || {
            probe.completed.try_recv().is_ok()
        })
        .await;
        let final_counts = counts();
        stop_control_retry_owner(&node, worker).await;
        assert!(started && changed && repaired);
        assert_eq!(initial, [1, 1]);
        assert_eq!(scoped, [2, 1]);
        assert_eq!(final_counts, [3, 2]);
    }

    #[tokio::test(start_paused = true)]
    async fn control_metadata_failed_turn_cannot_hide_existing_repair_deadline() {
        let mut replay = ChannelControlReplay::new();
        let now = tokio::time::Instant::now();
        let due = now + Duration::from_secs(3);
        replay.full_at = Some(due);
        replay.at = now + CHANNEL_RECOVERY_QUIET_INTERVAL;
        replay.pending.entry([1; 32]).or_default();
        replay.retrying = true;
        replay.preserve_full_deadline(now);
        assert_eq!(replay.at, due);
        assert!(replay.retrying);
        tokio::time::advance(Duration::from_secs(3)).await;
        replay.preserve_full_deadline(tokio::time::Instant::now());
        assert!(!replay.retrying && replay.full_at.is_none());
        assert_eq!(replay.at, due);
        assert!(replay.pending.contains_key(&[1; 32]));
    }

    #[tokio::test(start_paused = true)]
    async fn control_metadata_coalesces_backlog_and_keeps_changes_during_preparation() {
        let dir = tempfile::tempdir().unwrap();
        let node = control_retry_node(dir.path());
        let mut groups = [
            node.create_channel("one", Vec::new()).await.unwrap(),
            node.create_channel("two", Vec::new()).await.unwrap(),
        ];
        groups.sort_by_key(|id| *id.as_bytes());
        let [first, second] = groups;
        for group in groups {
            node.await_channel_metadata_owned(group).await.unwrap();
        }
        let probe = control_retry_probe(&node);
        let mut inputs = ChannelControlInputs::new(&node, Default::default());
        let mut replay = ChannelControlReplay::new();
        let due = tokio::time::Instant::now() + CHANNEL_RECOVERY_QUIET_INTERVAL;
        replay.quiet = true;
        replay.at = due;
        for group in [first, first, second] {
            node.channel_changes.send(group).unwrap();
        }
        assert_eq!(
            inputs.changed(&node, false).await,
            Some(ControlWake::Scoped)
        );
        assert!(inputs.metadata.is_empty());
        inputs.apply_changes(&mut replay, ControlWake::Scoped);
        assert_eq!(
            replay.selected_groups,
            BTreeSet::from(groups.map(|id| *id.as_bytes()))
        );

        // Invalidate the first group while its current metadata is being installed.
        let updates = node.channel_changes.clone();
        *node.channel_metadata_install_test_hook.lock().unwrap() = Some(Box::new(move || {
            updates.send(first).unwrap();
        }));
        node.replay_channel_controls_turn(&mut replay).await;
        assert!(replay.active && !inputs.metadata.is_empty());
        inputs.maintenance.mark_unchanged();
        assert_eq!(
            inputs.changed(&node, false).await,
            Some(ControlWake::Scoped)
        );
        inputs.apply_changes(&mut replay, ControlWake::Scoped);
        node.replay_channel_controls_turn(&mut replay).await;
        assert!(!replay.active);
        inputs.apply_changes(&mut replay, ControlWake::Scoped);
        assert_eq!(replay.selected_groups, BTreeSet::from([*first.as_bytes()]));
        node.replay_channel_controls_turn(&mut replay).await;
        assert!(replay.quiet && replay.at == due);
        let counts = probe.per_group.lock().unwrap();
        assert_eq!(counts.get(&format!("{first:?}")), Some(&2));
        assert_eq!(counts.get(&format!("{second:?}")), Some(&1));
    }

    #[tokio::test(start_paused = true)]
    async fn control_metadata_overflow_replaces_backlog_with_one_full_sweep() {
        let dir = tempfile::tempdir().unwrap();
        let node = control_retry_node(dir.path());
        let mut inputs = ChannelControlInputs::new(&node, Default::default());
        let mut replay = ChannelControlReplay::new();
        for index in 0..CONTROL_WAKE_GROUPS {
            node.channel_changes
                .send(ConversationId::new([index as u8; 32]))
                .unwrap();
        }
        let duplicate = ConversationId::new([0; 32]);
        node.channel_changes.send(duplicate).unwrap();
        assert_eq!(
            inputs.changed(&node, false).await,
            Some(ControlWake::Scoped)
        );
        assert_eq!(inputs.changed_groups.len(), CONTROL_WAKE_GROUPS);
        assert!(inputs.metadata.is_empty());

        replay.quiet = true;
        replay.at = tokio::time::Instant::now() + CHANNEL_RECOVERY_QUIET_INTERVAL;
        for group in [ConversationId::new([255; 32]), duplicate] {
            node.channel_changes.send(group).unwrap();
        }
        assert_eq!(
            inputs.changed(&node, false).await,
            Some(ControlWake::Full(FullReplay::Metadata))
        );
        assert!(inputs.metadata.is_empty());
        inputs.apply_changes(&mut replay, ControlWake::Full(FullReplay::Metadata));
        assert!(inputs.changed_groups.is_empty());
        assert!(!replay.quiet && !replay.retrying && replay.at == tokio::time::Instant::now());
        node.channel_changes.send(duplicate).unwrap();
        assert_eq!(
            inputs.changed(&node, false).await,
            Some(ControlWake::Scoped)
        );
        assert_eq!(inputs.changed_groups, BTreeSet::from([[0; 32]]));
    }

    #[tokio::test(start_paused = true)]
    async fn control_metadata_keeps_unrelated_retry_and_broadens_on_lag() {
        let dir = tempfile::tempdir().unwrap();
        let node = control_retry_node(dir.path());
        let mut inputs = ChannelControlInputs::new(&node, Default::default());
        let mut replay = ChannelControlReplay::new();
        replay.pending.entry([1; 32]).or_default();
        replay.retrying = true;
        let due = tokio::time::Instant::now() + Duration::from_secs(30);
        replay.at = due;
        let changed = ConversationId::new([2; 32]);
        for _ in 0..2 {
            node.channel_changes.send(changed).unwrap();
            assert_eq!(inputs.changed(&node, true).await, Some(ControlWake::Scoped));
        }
        inputs.apply_changes(&mut replay, ControlWake::Scoped);
        assert_eq!(replay.selected_groups, BTreeSet::from([[2; 32]]));
        node.replay_channel_controls_turn(&mut replay).await;
        assert_eq!(
            replay.pending,
            BTreeMap::from([([1; 32], PendingControl::default())])
        );
        assert_eq!(replay.at, due);
        assert_eq!(replay.backoff.idle_rounds, 0);
        // A retained change behind the cursor must survive an active turn.
        replay.active = true;
        inputs.changed_groups.insert([3; 32]);
        inputs.apply_changes(&mut replay, ControlWake::Scoped);
        assert!(inputs.changed_groups.contains(&[3; 32]));
        for _ in 0..300 {
            node.channel_changes.send(changed).unwrap();
        }
        let full = inputs.changed(&node, true).await.unwrap();
        assert_eq!(full, ControlWake::Full(FullReplay::Metadata));
        assert!(inputs.metadata.is_empty());
        inputs.apply_changes(&mut replay, full);
        assert_eq!(replay.pending_full, Some(FullReplay::Metadata));
        assert!(inputs.changed_groups.is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn accept_owner_control_retry_is_quiet_before_its_repair_deadline() {
        use std::sync::atomic::Ordering;
        let dir = tempfile::tempdir().unwrap();
        let node = control_retry_node(dir.path());
        let mut probe = control_retry_probe(&node);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let worker = tokio::spawn(
            node.clone()
                .run_accept_loop_without_account_repair(listener),
        );
        let started = tokio::time::timeout(Duration::from_secs(5), probe.selected.recv())
            .await
            .is_ok_and(|value| value.is_some());
        for _ in 0..128 {
            tokio::task::yield_now().await;
        }
        let before = probe.scans.load(Ordering::SeqCst);
        let source = node
            .log
            .lock()
            .unwrap()
            .repository()
            .unwrap()
            .source_revision()
            .unwrap();
        tokio::time::advance(Duration::from_secs(10)).await;
        for _ in 0..128 {
            tokio::task::yield_now().await;
        }
        tokio::time::advance(Duration::from_secs(10)).await;
        for _ in 0..128 {
            tokio::task::yield_now().await;
        }
        let after = probe.scans.load(Ordering::SeqCst);
        let after_source = node
            .log
            .lock()
            .unwrap()
            .repository()
            .unwrap()
            .source_revision()
            .unwrap();
        stop_control_retry_owner(&node, worker).await;
        eprintln!(
            "actual accept-owner control scans {before}->{after}; source {source}->{after_source}"
        );
        assert!(
            started && before > 0,
            "actual production accept owner completes its initial real control selection"
        );
        assert_eq!(
            source, after_source,
            "no source change qualifies another scan"
        );
        assert_eq!(
            after, before,
            "settled controls must not be rescanned on legacy ten-second ticks before sparse repair"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn accept_owner_pending_control_parks_but_explicit_manual_retry_still_runs() {
        use std::sync::atomic::Ordering;
        let dir = tempfile::tempdir().unwrap();
        let node = control_retry_node(dir.path());
        let channel = node
            .create_account_channel_invited_if("durable replica control", Vec::new(), |commit| {
                commit()
            })
            .await
            .unwrap();
        node.set_channel_replica_enabled(channel, false)
            .await
            .unwrap();
        let durable = node
            .channels
            .lock()
            .unwrap()
            .pending_replica_preferences(&node.user_id())
            .iter()
            .any(|(id, _)| *id == channel);
        let mut probe = control_retry_probe(&node);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let worker = tokio::spawn(
            node.clone()
                .run_accept_loop_without_account_repair(listener),
        );
        let started = await_owner_phase(Duration::from_secs(5), || {
            probe.dispatches.load(Ordering::SeqCst) > 0 && probe.completed.try_recv().is_ok()
        })
        .await;
        let before = probe.dispatches.load(Ordering::SeqCst);
        tokio::time::advance(Duration::from_secs(10)).await;
        for _ in 0..128 {
            tokio::task::yield_now().await;
        }
        tokio::time::advance(Duration::from_secs(10)).await;
        for _ in 0..128 {
            tokio::task::yield_now().await;
        }
        let after = probe.dispatches.load(Ordering::SeqCst);
        while probe.selected.try_recv().is_ok() {}
        while probe.completed.try_recv().is_ok() {}
        let changed_at = tokio::time::Instant::now();
        // This foreground operation distributes too; only the actual owner
        // selector/completion witness can establish retained replay admission.
        node.set_channel_replica_enabled(channel, true)
            .await
            .unwrap();
        let value_selected =
            await_owner_phase(Duration::from_secs(1), || probe.selected.try_recv().is_ok()).await;
        let value_completed = await_owner_phase(Duration::from_secs(1), || {
            probe.completed.try_recv().is_ok()
        })
        .await;
        for _ in 0..128 {
            tokio::task::yield_now().await;
        }
        let changed = probe.dispatches.load(Ordering::SeqCst);
        let change_elapsed = changed_at.elapsed();
        tokio::time::advance(Duration::from_secs(10)).await;
        for _ in 0..128 {
            tokio::task::yield_now().await;
        }
        let parked = probe.dispatches.load(Ordering::SeqCst);
        node.retry_channel_controls().await;
        let manual = probe.dispatches.load(Ordering::SeqCst);
        let still_durable = node
            .channels
            .lock()
            .unwrap()
            .pending_replica_preferences(&node.user_id())
            .iter()
            .any(|(id, _)| *id == channel);
        stop_control_retry_owner(&node, worker).await;
        eprintln!("actual pending-control dispatches {before}->{after}; explicit manual {manual}");
        assert!(
            durable && still_durable,
            "a successful pass never clears signed durable replay facts as if they were remote ACKs"
        );
        assert!(
            started && before > 0,
            "valid retained replica preference is actually offered by the accept owner"
        );
        assert!(
            manual > parked,
            "the explicit public retry API remains forceful"
        );
        assert!(
            value_selected
                && value_completed
                && changed > after
                && change_elapsed < CHANNEL_RECOVERY_QUIET_INTERVAL,
            "a real replica preference value change promptly admits an owner replay, without periodic rescue"
        );
        assert_eq!(
            parked, changed,
            "the changed control settles again after its finite replay"
        );
        assert_eq!(
            after, before,
            "unchanged retained control facts do not require continuous background redistribution"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn accept_owner_pending_control_tail_drains_beyond_thirty_two_before_parking() {
        let dir = tempfile::tempdir().unwrap();
        let node = control_retry_node(dir.path());
        for _ in 0..33 {
            let channel = node
                .create_account_channel_invited_if("bounded control tail", Vec::new(), |commit| {
                    commit()
                })
                .await
                .unwrap();
            node.set_channel_replica_enabled(channel, false)
                .await
                .unwrap();
        }
        let mut probe = control_retry_probe(&node);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let worker = tokio::spawn(
            node.clone()
                .run_accept_loop_without_account_repair(listener),
        );
        let started = tokio::time::timeout(Duration::from_secs(5), probe.selected.recv())
            .await
            .is_ok_and(|value| value.is_some());
        // Wait on the actual owner's finite continuation, bounded strictly below
        // the legacy ten-second timer and the new sparse repair deadline.
        let drained = tokio::time::timeout(Duration::from_secs(1), async {
            loop {
                if probe.groups.lock().unwrap().len() == 33 {
                    break;
                }
                if probe.distributed.recv().await.is_none() {
                    break;
                }
            }
        })
        .await
        .is_ok();
        let actual = probe.groups.lock().unwrap().len();
        stop_control_retry_owner(&node, worker).await;
        eprintln!("actual accept-owner pending-control tail visited {actual}/33");
        assert!(
            started,
            "the real accept owner starts its pending-control cut"
        );
        assert!(
            drained && actual == 33,
            "all retained controls, including the thirty-third, own a prompt finite continuation"
        );
    }

    #[tokio::test]
    async fn direct_control_routes_ignore_strangers_and_select_exact_recipients() {
        let dir = tempfile::tempdir().unwrap();
        let node = control_retry_node(dir.path());
        let member = DeviceIdentity::generate();
        let first = node
            .create_channel("one", vec![member.public()])
            .await
            .unwrap();
        node.create_channel("two", vec![DeviceIdentity::generate().public()])
            .await
            .unwrap();
        let mut inputs = ChannelControlInputs::new(&node, Default::default());
        let publish = |peer: &DeviceIdentity, addr: &str| {
            node.roster.lock().unwrap().update(
                &Announce::new(peer, "peer", 9),
                addr.parse().unwrap(),
                &node.user_id(),
            );
        };
        let stranger = DeviceIdentity::generate();
        let public = member.public();
        let key = (public.ed25519_pub, public.x25519_pub);
        {
            let _busy = node.channels.lock().unwrap();
            assert_eq!(
                node.direct_control_groups(&HashSet::from([key])),
                Err(FullReplay::Busy)
            );
        }
        publish(&stranger, "127.0.0.2");
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(5), inputs.changed(&node, true))
                .await
                .unwrap(),
            Some(ControlWake::Scoped)
        );
        assert!(inputs.changed_groups.is_empty());
        assert!(inputs.roster_wake.next.is_none());
        publish(&member, "127.0.0.3");
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(5), inputs.changed(&node, true))
                .await
                .unwrap(),
            Some(ControlWake::Scoped)
        );
        assert_eq!(
            std::mem::take(&mut inputs.changed_groups),
            BTreeSet::from([*first.as_bytes()])
        );
        // Renewal of the same endpoint still counts once its lease expired.
        inputs.deadlines.insert(key, None);
        publish(&member, "127.0.0.3");
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(5), inputs.changed(&node, false))
                .await
                .unwrap(),
            Some(ControlWake::Scoped)
        );
        assert_eq!(
            std::mem::take(&mut inputs.changed_groups),
            BTreeSet::from([*first.as_bytes()])
        );
        publish(&member, "127.0.0.6");
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(5), inputs.changed(&node, true))
                .await
                .unwrap(),
            Some(ControlWake::Scoped)
        );
        assert_eq!(
            std::mem::take(&mut inputs.changed_groups),
            BTreeSet::from([*first.as_bytes()])
        );
        publish(&stranger, "127.0.0.4");
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(5), inputs.changed(&node, true))
                .await
                .unwrap(),
            Some(ControlWake::Scoped)
        );
        assert!(inputs.roster_wake.deadline().is_none());
        publish(&member, "127.0.0.5");
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(5), inputs.changed(&node, true))
                .await
                .unwrap(),
            Some(ControlWake::Scoped)
        );
        assert!(inputs.roster_wake.deadline().is_some());
        // Drive the real deadline branch without a minute of wall time.
        inputs.roster_wake.next = Some(tokio::time::Instant::now());
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(5), inputs.changed(&node, true))
                .await
                .unwrap(),
            Some(ControlWake::Scoped)
        );
        assert_eq!(inputs.changed_groups, BTreeSet::from([*first.as_bytes()]));
        assert!(inputs.roster_wake.deadline().is_none());
    }

    #[tokio::test]
    async fn direct_control_routes_keep_scope_when_maintenance_observes_the_change_first() {
        let dir = tempfile::tempdir().unwrap();
        let node = control_retry_node(dir.path());
        let member = DeviceIdentity::generate();
        let group = node
            .create_channel("member", vec![member.public()])
            .await
            .unwrap();
        node.create_channel("other", vec![DeviceIdentity::generate().public()])
            .await
            .unwrap();
        let mut inputs = ChannelControlInputs::new(&node, Default::default());
        let publish = |inputs: &mut ChannelControlInputs, proof: &Announce| {
            node.roster.lock().unwrap().update(
                proof,
                "127.0.0.2".parse().unwrap(),
                &node.user_id(),
            );
            // Force the maintenance branch without changing the roster
            // snapshot it observes or depending on randomized select order.
            inputs.roster.mark_unchanged();
            node.storage.database().maintenance_waker().notify();
        };
        let stranger = DeviceIdentity::generate();
        publish(&mut inputs, &Announce::new(&stranger, "stranger", 9));
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(5), inputs.changed(&node, true))
                .await
                .unwrap(),
            Some(ControlWake::Scoped)
        );
        assert!(inputs.changed_groups.is_empty());
        assert!(inputs.roster_wake.next.is_none());

        publish(&mut inputs, &Announce::new(&member, "member", 9));
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(5), inputs.changed(&node, true))
                .await
                .unwrap(),
            Some(ControlWake::Scoped)
        );
        assert_eq!(inputs.changed_groups, BTreeSet::from([*group.as_bytes()]));
        assert!(inputs.roster_wake.next.is_some());

        // A shared destination must still wake the entire replay immediately.
        let relay = DeviceIdentity::generate();
        publish(&mut inputs, &Announce::new_post_office(&relay, "relay", 9));
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(5), inputs.changed(&node, true))
                .await
                .unwrap(),
            Some(ControlWake::Full(FullReplay::Office))
        );
    }

    #[tokio::test]
    async fn direct_control_routes_keep_metadata_independent_of_roster_cooldown() {
        use crate::identity::account::Account;

        async fn changed(inputs: &mut ChannelControlInputs, node: &Node) -> bool {
            matches!(
                tokio::time::timeout(Duration::from_secs(5), inputs.changed(node, true))
                    .await
                    .unwrap()
                    .unwrap(),
                ControlWake::Full(_)
            )
        }

        let dir = tempfile::tempdir().unwrap();
        let node = control_retry_node(dir.path());
        node.configure_privacy(
            dir.path(),
            "pw",
            &node.signed_announce("owner", 1),
            Arc::new(crate::discovery::DiscoveryVisibility::new(true)),
        )
        .unwrap();
        let member = DeviceIdentity::generate();
        let group = node
            .create_channel("member", vec![member.public()])
            .await
            .unwrap();
        let metadata = ConversationId::new([1; 32]);
        let retained = [2; 32];
        let member = Announce::new_with_account(&member, &Account::generate(), "member", 9);
        let stranger = Announce::new_with_account(
            &DeviceIdentity::generate(),
            &Account::generate(),
            "other",
            9,
        );
        let publish = |proof: &Announce, ip: &str| {
            node.roster
                .lock()
                .unwrap()
                .update(proof, ip.parse().unwrap(), &node.user_id());
            node.cached_peer_snapshot().unwrap();
        };
        let notify_metadata = |inputs: &mut ChannelControlInputs| {
            // Select metadata deterministically without advancing the observer's
            // roster, proof or route snapshots.
            inputs.roster.mark_unchanged();
            inputs.maintenance.mark_unchanged();
            node.channel_changes.send(metadata).unwrap();
        };
        let mut inputs = ChannelControlInputs::new(&node, Default::default());
        publish(&stranger, "127.0.0.2");
        notify_metadata(&mut inputs);
        assert!(!changed(&mut inputs, &node).await);
        assert_eq!(
            std::mem::take(&mut inputs.changed_groups),
            BTreeSet::from([[1; 32]])
        );
        assert!(inputs.roster_wake.next.is_none());

        // Two independent observers see the same change in opposite orders.
        let mut roster_first = ChannelControlInputs::new(&node, Default::default());
        publish(&member, "127.0.0.3");
        roster_first.maintenance.mark_unchanged();
        assert!(!changed(&mut roster_first, &node).await);
        notify_metadata(&mut inputs);
        assert!(!changed(&mut inputs, &node).await);
        assert!(!changed(&mut roster_first, &node).await);
        assert_eq!(inputs.changed_groups, roster_first.changed_groups);
        assert_eq!(
            std::mem::take(&mut inputs.changed_groups),
            BTreeSet::from([[1; 32], *group.as_bytes()])
        );
        let deadline = inputs.roster_wake.next.unwrap();
        inputs
            .roster_wake
            .queue(ControlRouteScope::Groups(BTreeSet::from([retained])));
        for (peer, ip) in [(&stranger, "127.0.0.4"), (&member, "127.0.0.5")] {
            publish(peer, ip);
            notify_metadata(&mut inputs);
            assert!(!changed(&mut inputs, &node).await);
            assert_eq!(
                std::mem::take(&mut inputs.changed_groups),
                BTreeSet::from([[1; 32]])
            );
            assert_eq!(inputs.roster_wake.deadline(), Some(deadline));
        }
        assert_eq!(
            inputs
                .roster_wake
                .release(true, deadline, &mut inputs.changed_groups),
            ControlWake::Scoped
        );
        assert_eq!(
            std::mem::take(&mut inputs.changed_groups),
            BTreeSet::from([retained, *group.as_bytes()])
        );

        // A shared destination still requires an immediate full pass.
        inputs
            .roster_wake
            .queue(ControlRouteScope::Groups(BTreeSet::from([retained])));
        let office = Announce::new_post_office_with_account(
            &DeviceIdentity::generate(),
            &Account::generate(),
            "office",
            9,
        );
        publish(&office, "127.0.0.6");
        notify_metadata(&mut inputs);
        assert!(changed(&mut inputs, &node).await);
        assert!(inputs.roster_wake.pending.is_none());
    }

    #[tokio::test(start_paused = true)]
    async fn direct_control_routes_ignore_signed_renames_but_keep_simultaneous_endpoint_changes() {
        use crate::identity::account::Account;
        let dir = tempfile::tempdir().unwrap();
        let node = control_retry_node(dir.path());
        node.configure_privacy(
            dir.path(),
            "pw",
            &node.signed_announce("owner", 1),
            Arc::new(crate::discovery::DiscoveryVisibility::new(true)),
        )
        .unwrap();
        let member = DeviceIdentity::generate();
        let account = Account::generate();
        let sibling = DeviceIdentity::generate();
        let relay = DeviceIdentity::generate();
        let group = node
            .create_channel("selected", vec![member.public()])
            .await
            .unwrap();
        let persist = |name: &str, port| {
            for proof in [
                Announce::new_with_account(&sibling, &node.account, name, 7),
                Announce::new_with_account(&member, &account, name, port),
                Announce::new_post_office_with_account(&relay, &account, name, 9),
            ] {
                node.remember_peer(&proof.public(), Some(&proof), "127.0.0.2".parse().unwrap())
                    .unwrap();
            }
            node.privacy
                .state
                .read()
                .unwrap()
                .as_ref()
                .unwrap()
                .proofs
                .revision()
        };
        let initial = persist("before", 8);
        let mut inputs = ChannelControlInputs::new(&node, Default::default());
        let mut full = 0;
        for i in 0..8 {
            assert_eq!(persist(&format!("renamed {i}"), 8), initial + (i + 1) * 3);
            full += usize::from(matches!(
                inputs.changed(&node, false).await.unwrap(),
                ControlWake::Full(_)
            ));
        }
        assert_eq!(
            full, 0,
            "renaming known devices must not reopen every group"
        );
        assert!(inputs.changed_groups.is_empty());
        assert!(inputs.shared_refresh_at.is_none());
        assert!(inputs.roster_wake.next.is_none());

        // Other observers still see every committed proof.
        assert_eq!(
            node.privacy
                .state
                .read()
                .unwrap()
                .as_ref()
                .unwrap()
                .proofs
                .changes()
                .since(initial)
                .unwrap()
                .count(),
            24
        );
        persist("renamed again", 10);
        assert_eq!(
            inputs.changed(&node, false).await,
            Some(ControlWake::Scoped)
        );
        assert_eq!(inputs.changed_groups, BTreeSet::from([*group.as_bytes()]));

        // Once 33 updates have displaced a suffix, the last proof alone
        // cannot establish that the intervening changes were cosmetic.
        for i in 0..11 {
            persist(&format!("after {i}"), 10);
        }
        assert_eq!(
            inputs.changed(&node, false).await,
            Some(ControlWake::Full(FullReplay::Directory))
        );
    }

    #[tokio::test(start_paused = true)]
    async fn direct_control_routes_coalesce_known_sibling_ports_without_hiding_new_bindings() {
        let dir = tempfile::tempdir().unwrap();
        let node = control_retry_node(dir.path());
        node.configure_privacy(
            dir.path(),
            "pw",
            &node.signed_announce("owner", 1),
            Arc::new(crate::discovery::DiscoveryVisibility::new(true)),
        )
        .unwrap();
        let sibling = DeviceIdentity::generate();
        let persist = |device: &DeviceIdentity, port| {
            let proof = Announce::new_with_account(device, &node.account, "sibling", port);
            // Isolate the private proof wake from the public roster.
            node.remember_peer_with_visibility(
                &proof.public(),
                Some(&proof),
                "127.0.0.2".parse().unwrap(),
                false,
            )
            .unwrap();
        };
        persist(&sibling, 10);
        let mut inputs = ChannelControlInputs::new(&node, Default::default());
        let start = tokio::time::Instant::now();
        persist(&sibling, 11);
        assert_eq!(
            inputs.changed(&node, false).await,
            Some(ControlWake::Full(FullReplay::Sibling))
        );
        let mut full = 0;
        for port in 12..20 {
            tokio::time::advance(Duration::from_secs(1)).await;
            persist(&sibling, port);
            full += usize::from(matches!(
                inputs.changed(&node, false).await.unwrap(),
                ControlWake::Full(_)
            ));
        }
        assert_eq!(
            full, 0,
            "repeated port refreshes must share one pending sweep"
        );
        // A concurrent group edit stays immediate without promoting the
        // already deferred port refresh to a second broad sweep.
        persist(&sibling, 42);
        inputs.maintenance.mark_unchanged();
        let group = ConversationId::new([42; 32]);
        node.channel_changes.send(group).unwrap();
        assert_eq!(
            inputs.changed(&node, false).await,
            Some(ControlWake::Scoped)
        );
        assert_eq!(
            std::mem::take(&mut inputs.changed_groups),
            BTreeSet::from([*group.as_bytes()])
        );
        assert_eq!(
            inputs.changed(&node, false).await,
            Some(ControlWake::Full(FullReplay::Coalesced))
        );
        let due = start + Duration::from_secs(30);
        assert!((due..=due + Duration::from_millis(1)).contains(&tokio::time::Instant::now()));

        persist(&sibling, 20);
        assert_eq!(
            inputs.changed(&node, false).await,
            Some(ControlWake::Scoped)
        );
        node.privacy
            .state
            .write()
            .unwrap()
            .as_mut()
            .unwrap()
            .routes
            .record(&sibling.public(), "127.0.0.3".parse().unwrap())
            .unwrap();
        node.storage.database().maintenance_waker().notify();
        assert_eq!(
            inputs.changed(&node, false).await,
            Some(ControlWake::Full(FullReplay::Sibling))
        );
        // Do not delay a new binding, even when mixed with another port refresh.
        persist(&sibling, 21);
        persist(&DeviceIdentity::generate(), 22);
        assert_eq!(
            inputs.changed(&node, false).await,
            Some(ControlWake::Full(FullReplay::Sibling))
        );
        let mut replay = ChannelControlReplay::new();
        inputs.apply_changes(&mut replay, ControlWake::Full(FullReplay::Sibling));
        assert!(inputs.shared_refresh_at.is_none());
        assert!(
            tokio::time::timeout(Duration::from_secs(61), inputs.changed(&node, false))
                .await
                .is_err()
        );
    }

    #[tokio::test(start_paused = true)]
    async fn direct_control_routes_policy_changes_bypass_roster_cooldown_and_preserve_the_first_reason()
     {
        let dir = tempfile::tempdir().unwrap();
        let node = control_retry_node(dir.path());
        node.configure_privacy(
            dir.path(),
            "pw",
            &node.signed_announce("owner", 1),
            Arc::new(crate::discovery::DiscoveryVisibility::new(true)),
        )
        .unwrap();
        let mut inputs = ChannelControlInputs::new(&node, Default::default());
        let mut replay = ChannelControlReplay::new();
        replay.active = true;
        inputs.roster_wake.next = Some(tokio::time::Instant::now() + CHANNEL_RECOVERY_MAX_INTERVAL);
        node.set_invisible(true).await.unwrap();
        // The roster observer can win before the maintenance signal. Both
        // consume the same authority revision, so the first must act on it.
        inputs.maintenance.mark_unchanged();
        inputs.network.mark_unchanged();
        inputs.availability.mark_unchanged();
        node.roster.lock().unwrap().update(
            &Announce::new(&DeviceIdentity::generate(), "stranger", 8),
            "127.0.0.2".parse().unwrap(),
            &node.user_id(),
        );
        let wake = tokio::time::timeout(Duration::from_secs(1), inputs.changed(&node, true))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(wake, ControlWake::Full(FullReplay::Authority));
        inputs.apply_changes(&mut replay, wake);
        assert_eq!(replay.pending_full, Some(FullReplay::Authority));
        assert!(inputs.roster_wake.pending.is_none());
        // An input received during the last page is applied after the
        // cursor retires. It still shares the already scheduled sweep.
        node.replay_channel_controls_turn(&mut replay).await;
        assert!(!replay.active && !replay.quiet);
        inputs.apply_changes(&mut replay, ControlWake::Full(FullReplay::Network));
        assert_eq!(replay.pending_full, Some(FullReplay::Authority));
        node.replay_channel_controls_turn(&mut replay).await;
        assert!(replay.pending_full.is_none() && replay.quiet);
    }

    #[tokio::test(start_paused = true)]
    async fn office_endpoint_bursts_coalesce_without_postponing_members_or_role_changes() {
        use crate::identity::account::Account;
        let dir = tempfile::tempdir().unwrap();
        let node = control_retry_node(dir.path());
        node.configure_privacy(
            dir.path(),
            "pw",
            &node.signed_announce("owner", 1),
            Arc::new(crate::discovery::DiscoveryVisibility::new(true)),
        )
        .unwrap();
        let member = DeviceIdentity::generate();
        let group = node
            .create_channel("selected", vec![member.public()])
            .await
            .unwrap();
        let relay = DeviceIdentity::generate();
        let account = Account::generate();
        let office =
            |port| Announce::new_post_office_with_account(&relay, &account, "office", port);
        let live = |proof: &Announce, last| {
            node.roster.lock().unwrap().update(
                proof,
                std::net::Ipv4Addr::new(127, 0, 0, last).into(),
                &node.user_id(),
            );
        };
        let persist = |proof: &Announce| {
            node.privacy
                .state
                .write()
                .unwrap()
                .as_mut()
                .unwrap()
                .proofs
                .record(proof)
                .unwrap();
            node.storage.database().maintenance_waker().notify();
        };
        live(&office(9), 1);
        persist(&office(9));
        let mut inputs = ChannelControlInputs::new(&node, Default::default());
        let start = tokio::time::Instant::now();
        let due = start + Duration::from_secs(30);
        // The first usable change after settling remains prompt. Repeated
        // roster and committed port changes share its original deadline.
        live(&office(9), 2);
        assert_eq!(
            inputs.changed(&node, false).await,
            Some(ControlWake::Full(FullReplay::Office))
        );
        for last in 3..=10 {
            tokio::time::advance(Duration::from_secs(1)).await;
            if last % 2 == 0 {
                persist(&office(10 + u16::from(last)));
            } else {
                live(&office(9), last);
            }
            assert_eq!(
                inputs.changed(&node, false).await,
                Some(ControlWake::Scoped),
                "update {last}"
            );
            assert_eq!(inputs.shared_refresh_at, Some(due));
        }
        // The roster watch coalesces both writes into a single observation.
        // Keep the office deadline and deliver the member scope immediately.
        live(&office(9), 21);
        live(&Announce::new(&member, "member", 9), 11);
        assert_eq!(
            inputs.changed(&node, false).await,
            Some(ControlWake::Scoped)
        );
        assert_eq!(
            std::mem::take(&mut inputs.changed_groups),
            BTreeSet::from([*group.as_bytes()])
        );
        assert_eq!(inputs.shared_refresh_at, Some(due));
        assert_eq!(
            inputs.changed(&node, false).await,
            Some(ControlWake::Full(FullReplay::Coalesced))
        );
        assert!((due..=due + Duration::from_millis(1)).contains(&tokio::time::Instant::now()));
        assert!(inputs.shared_refresh_at.is_none());

        persist(&office(99));
        assert_eq!(
            inputs.changed(&node, false).await,
            Some(ControlWake::Scoped)
        );
        let mut replay = ChannelControlReplay::new();
        // A new office cannot inherit another office's delay.
        live(
            &Announce::new_post_office(&DeviceIdentity::generate(), "new", 9),
            12,
        );
        assert_eq!(
            inputs.changed(&node, false).await,
            Some(ControlWake::Full(FullReplay::Office))
        );
        inputs.apply_changes(&mut replay, ControlWake::Full(FullReplay::Office));
        assert!(inputs.shared_refresh_at.is_none());
        // A signed transition away and back between observations leaves a gap.
        persist(&Announce::new_with_account(&relay, &account, "member", 9));
        persist(&office(100));
        assert_eq!(
            inputs.changed(&node, false).await,
            Some(ControlWake::Full(FullReplay::Directory))
        );
        assert!(
            tokio::time::timeout(Duration::from_secs(61), inputs.changed(&node, false))
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn direct_control_routes_scope_persisted_proofs_and_endpoint_changes() {
        use crate::identity::account::Account;
        let dir = tempfile::tempdir().unwrap();
        let node = control_retry_node(dir.path());
        node.configure_privacy(
            dir.path(),
            "pw",
            &node.signed_announce("owner", 1),
            Arc::new(crate::discovery::DiscoveryVisibility::new(true)),
        )
        .unwrap();
        let member = DeviceIdentity::generate();
        let group = node
            .create_channel("selected", vec![member.public()])
            .await
            .unwrap();
        node.create_channel("unrelated", vec![DeviceIdentity::generate().public()])
            .await
            .unwrap();
        let stranger = DeviceIdentity::generate();
        let account = Account::generate();
        let stranger_proof = Announce::new_with_account(&stranger, &account, "other", 9);
        let member_account = Account::generate();
        let member_proof = Announce::new_with_account(&member, &member_account, "member", 9);
        let replay = ChannelControlReplay::new();
        let mut inputs = ChannelControlInputs::new(&node, replay.history.clone());
        let mut custody_deadlines = ChannelRouteDeadlines::new();
        let custody = node
            .channel_route_input(&mut custody_deadlines, None)
            .digest;
        let persist = |inputs: &mut ChannelControlInputs, proof: &Announce, ip: &str| {
            node.roster
                .lock()
                .unwrap()
                .update(proof, ip.parse().unwrap(), &node.user_id());
            node.cached_peer_snapshot().unwrap();
            inputs.roster.mark_unchanged();
            node.storage.database().maintenance_waker().notify();
        };
        // Persist both signed proofs and route IPs, including a coalesced
        // change to an unrelated device. Custody still observes the full set.
        persist(&mut inputs, &stranger_proof, "127.0.0.2");
        persist(&mut inputs, &stranger_proof, "127.0.0.3");
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(5), inputs.changed(&node, true))
                .await
                .unwrap(),
            Some(ControlWake::Scoped)
        );
        assert!(inputs.changed_groups.is_empty());
        assert!(inputs.roster_wake.next.is_none());
        assert_ne!(
            node.channel_route_input(&mut custody_deadlines, None)
                .digest,
            custody
        );

        persist(&mut inputs, &member_proof, "127.0.0.4");
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(5), inputs.changed(&node, false))
                .await
                .unwrap(),
            Some(ControlWake::Scoped)
        );
        assert_eq!(
            std::mem::take(&mut inputs.changed_groups),
            BTreeSet::from([*group.as_bytes()])
        );

        // A signed port change alone also matters without a live roster edge.
        let moved = Announce::new_with_account(&member, &member_account, "member", 10);
        node.privacy
            .state
            .write()
            .unwrap()
            .as_mut()
            .unwrap()
            .proofs
            .record(&moved)
            .unwrap();
        node.storage.database().maintenance_waker().notify();
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(5), inputs.changed(&node, false))
                .await
                .unwrap(),
            Some(ControlWake::Scoped)
        );
        assert_eq!(
            std::mem::take(&mut inputs.changed_groups),
            BTreeSet::from([*group.as_bytes()])
        );

        // No roster delta: a new private endpoint alone must select the
        // member's group, while an identical write must stay quiet.
        for changed in [true, false] {
            node.privacy
                .state
                .write()
                .unwrap()
                .as_mut()
                .unwrap()
                .routes
                .record(&member.public(), "127.0.0.5".parse().unwrap())
                .unwrap();
            node.storage.database().maintenance_waker().notify();
            assert_eq!(
                tokio::time::timeout(Duration::from_secs(5), inputs.changed(&node, false))
                    .await
                    .unwrap(),
                Some(ControlWake::Scoped)
            );
            assert_eq!(inputs.changed_groups.remove(group.as_bytes()), changed);
            assert!(inputs.changed_groups.is_empty());
        }

        // A role change and then an address-only change on the cached
        // office must each wake shared repair, even during roster cooldown.
        inputs.roster_wake.next = Some(tokio::time::Instant::now() + CHANNEL_RECOVERY_MAX_INTERVAL);
        let office = Announce::new_post_office_with_account(&stranger, &account, "office", 9);
        for role_change in [true, false] {
            {
                let mut guard = node.privacy.state.write().unwrap();
                let state = guard.as_mut().unwrap();
                if role_change {
                    state.proofs.record(&office).unwrap();
                } else {
                    state
                        .routes
                        .record(&office.public(), "127.0.0.6".parse().unwrap())
                        .unwrap();
                }
            }
            if role_change {
                node.roster.lock().unwrap().update(
                    &stranger_proof,
                    "127.0.0.7".parse().unwrap(),
                    &node.user_id(),
                );
                inputs.maintenance.mark_unchanged();
            } else {
                node.storage.database().maintenance_waker().notify();
            }
            assert_eq!(
                tokio::time::timeout(Duration::from_secs(5), inputs.changed(&node, true))
                    .await
                    .unwrap(),
                Some(ControlWake::Full(if role_change {
                    FullReplay::Directory
                } else {
                    FullReplay::Office
                }))
            );
        }

        // No new direct destination: several private addresses of the
        // same office are one opportunity at the existing budget deadline.
        tokio::time::pause();
        replay.history.exhaust_selection_for_test();
        let due = replay.history.resume_at().unwrap();
        inputs.roster_wake.next = None;
        for last in 8..16 {
            node.privacy
                .state
                .write()
                .unwrap()
                .as_mut()
                .unwrap()
                .routes
                .record(
                    &office.public(),
                    std::net::Ipv4Addr::new(127, 0, 0, last).into(),
                )
                .unwrap();
            node.storage.database().maintenance_waker().notify();
            assert_eq!(inputs.changed(&node, true).await, Some(ControlWake::Scoped));
            assert!(inputs.changed_groups.is_empty());
            tokio::time::advance(Duration::from_secs(1)).await;
        }
        // The maintenance watch observes both committed routes at once.
        // A member's new direct endpoint must still reach its own group.
        node.privacy
            .state
            .write()
            .unwrap()
            .as_mut()
            .unwrap()
            .routes
            .record(&office.public(), "127.0.0.21".parse().unwrap())
            .unwrap();
        node.privacy
            .state
            .write()
            .unwrap()
            .as_mut()
            .unwrap()
            .routes
            .record(&member.public(), "127.0.0.22".parse().unwrap())
            .unwrap();
        node.storage.database().maintenance_waker().notify();
        assert_eq!(inputs.changed(&node, true).await, Some(ControlWake::Scoped));
        assert_eq!(
            std::mem::take(&mut inputs.changed_groups),
            BTreeSet::from([*group.as_bytes()])
        );
        assert!(tokio::time::Instant::now() < due);
        inputs
            .roster_wake
            .queue(ControlRouteScope::Full(FullReplay::Office));
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(31), inputs.changed(&node, true))
                .await
                .unwrap(),
            Some(ControlWake::Full(FullReplay::Coalesced))
        );
        assert!((due..=due + Duration::from_millis(1)).contains(&tokio::time::Instant::now()));
        assert!(
            tokio::time::timeout(Duration::from_secs(61), inputs.changed(&node, true))
                .await
                .is_err()
        );
        // The retry timer can win the same race before changed() is polled.
        let now = tokio::time::Instant::now();
        inputs
            .roster_wake
            .queue(ControlRouteScope::Full(FullReplay::Office));
        inputs.shared_refresh_at = Some(now);
        assert!(inputs.take_due_refresh(now));
        assert!(inputs.roster_wake.pending.is_none());
        assert!(!inputs.take_due_refresh(now));
    }

    #[tokio::test]
    async fn accept_owner_identical_presence_is_quiet_and_new_route_replays_controls() {
        use std::sync::atomic::Ordering;
        let dir = tempfile::tempdir().unwrap();
        let node = control_retry_node(dir.path());
        let channel = node
            .create_account_channel_invited_if("retained control", Vec::new(), |commit| commit())
            .await
            .unwrap();
        node.set_channel_replica_enabled(channel, false)
            .await
            .unwrap();
        let peer = DeviceIdentity::generate();
        let proof = Announce::new_post_office(&peer, "route input", 9);
        node.roster
            .lock()
            .unwrap()
            .update(&proof, "127.0.0.2".parse().unwrap(), &node.user_id());
        let mut probe = control_retry_probe(&node);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let worker = tokio::spawn(
            node.clone()
                .run_accept_loop_without_account_repair(listener),
        );
        let started = tokio::time::timeout(Duration::from_secs(5), probe.completed.recv())
            .await
            .is_ok_and(|v| v.is_some());
        for _ in 0..128 {
            tokio::task::yield_now().await;
        }
        while probe.completed.try_recv().is_ok() {}
        let before = probe.dispatches.load(Ordering::SeqCst);
        node.roster
            .lock()
            .unwrap()
            .update(&proof, "127.0.0.2".parse().unwrap(), &node.user_id());
        for _ in 0..128 {
            tokio::task::yield_now().await;
        }
        let identical = probe.dispatches.load(Ordering::SeqCst);
        node.roster
            .lock()
            .unwrap()
            .update(&proof, "127.0.0.3".parse().unwrap(), &node.user_id());
        let changed = tokio::time::timeout(Duration::from_secs(1), probe.completed.recv())
            .await
            .is_ok_and(|v| v.is_some());
        let after = probe.dispatches.load(Ordering::SeqCst);
        stop_control_retry_owner(&node, worker).await;
        assert!(started && before > 0);
        assert_eq!(
            identical, before,
            "unchanged signed presence does not earn replay credit"
        );
        assert!(
            changed && after > identical,
            "new route fact promptly replays durable controls"
        );
    }

    #[tokio::test]
    async fn accept_owner_failed_control_retries_without_replaying_healthy_or_local_lanes() {
        use std::sync::atomic::Ordering;
        let dir = tempfile::tempdir().unwrap();
        let node = control_retry_node(dir.path());
        let peer = DeviceIdentity::generate();
        let failed = node
            .create_channel("unreachable control", vec![peer.public()])
            .await
            .unwrap();
        node.set_channel_replica_enabled(failed, false)
            .await
            .unwrap();
        let healthy = node
            .create_account_channel_invited_if("settled control", Vec::new(), |commit| commit())
            .await
            .unwrap();
        node.set_channel_replica_enabled(healthy, false)
            .await
            .unwrap();
        // Keep ownership of the listener: an accepted Noise preamble followed
        // by EOF proves a real failed attempt, unlike an unreserved free port.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let attempts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let server = tokio::spawn({
            let attempts = attempts.clone();
            async move {
                use tokio::io::AsyncReadExt;
                loop {
                    let (mut socket, _) = listener.accept().await.unwrap();
                    let mut byte = [0u8; 1];
                    if tokio::time::timeout(Duration::from_secs(1), socket.read(&mut byte))
                        .await
                        .is_ok_and(|read| read.is_ok_and(|count| count > 0))
                    {
                        attempts.fetch_add(1, Ordering::SeqCst);
                    }
                    // Dropping the accepted socket ends the real handshake.
                }
            }
        });
        let mut probe = control_retry_probe(&node);
        // Keep the canonical control/local parent while excluding unrelated
        // account migration and sparse network repair for this deadline case.
        // The local discovery input is deliberately disconnected; control replay
        // retains its own real roster subscription.
        let worker = tokio::spawn(node.clone().run_channel_recovery_with_maintenance(
            Arc::new(Notify::new()),
            false,
            std::future::pending(),
        ));
        let startup = tokio::time::timeout(Duration::from_secs(5), async {
            let (control, local) = tokio::join!(probe.completed.recv(), probe.local_idle.recv());
            control.is_some() && local.is_some()
        })
        .await
        .unwrap_or(false);
        while probe.completed.try_recv().is_ok() {}
        // Publish only after the actual local owner has consumed startup wakes
        // and parked, so its bounded history sweep cannot enter the retry window.
        let proof = Announce::new(&peer, "EOF route", port);
        node.roster
            .lock()
            .unwrap()
            .update(&proof, "127.0.0.1".parse().unwrap(), &node.user_id());
        let started = tokio::time::timeout(Duration::from_secs(5), async {
            while probe.completed.recv().await.is_some() {
                if attempts.load(Ordering::SeqCst) > 0 {
                    return true;
                }
            }
            false
        })
        .await
        .unwrap_or(false);
        let before = probe.per_group.lock().unwrap().clone();
        let local_before = probe.local_lanes.lock().unwrap().clone();
        let scans = probe.scans.load(Ordering::SeqCst);
        let failure_at = tokio::time::Instant::now();
        let attempted = attempts.load(Ordering::SeqCst);
        tokio::time::sleep(Duration::from_secs(2)).await;
        for _ in 0..128 {
            tokio::task::yield_now().await;
        }
        let early = probe.scans.load(Ordering::SeqCst);
        tokio::time::sleep_until(failure_at + Duration::from_secs(3)).await;
        let retried = tokio::time::timeout(Duration::from_millis(500), probe.completed.recv())
            .await
            .is_ok_and(|v| v.is_some());
        let after = probe.per_group.lock().unwrap().clone();
        let local_after = probe.local_lanes.lock().unwrap().clone();
        stop_control_retry_owner(&node, worker).await;
        server.abort();
        let _ = server.await;
        eprintln!(
            "control failure startup={startup} TCP_completed={started} retry={retried} actual_TCP_attempts={attempted} scans={scans}->{early}"
        );
        assert!(
            attempted > 0,
            "the owned EOF listener observed an actual Noise handshake attempt"
        );
        assert!(
            startup && started && retried,
            "settled startup and actual failed TCP control attempt retain the three-second retry"
        );
        assert!(
            before.get(&format!("{healthy:?}")).copied().unwrap_or(0) > 0
                && before.get(&format!("{failed:?}")).copied().unwrap_or(0) > 0,
            "both healthy and failed controls were actually selected before retry"
        );
        assert_eq!(
            before.get(&format!("{healthy:?}")),
            Some(&1),
            "the other member's route must leave a settled control parked"
        );
        assert_eq!(early, scans, "no retry before the owned failure deadline");
        assert_eq!(
            before.get(&format!("{healthy:?}")),
            after.get(&format!("{healthy:?}")),
            "a failed group cannot reset successful group replay"
        );
        assert!(
            after.get(&format!("{failed:?}")).copied().unwrap_or(0)
                > before.get(&format!("{failed:?}")).copied().unwrap_or(0),
            "failed signed control is actually offered again"
        );
        assert_eq!(
            local_before, local_after,
            "control retry cannot restart settled history/metadata/membership lanes"
        );
    }

    #[tokio::test]
    async fn accept_owner_same_endpoint_expired_presence_replays_retained_control() {
        use std::sync::atomic::Ordering;
        let dir = tempfile::tempdir().unwrap();
        let node = control_retry_node(dir.path());
        let channel = node
            .create_account_channel_invited_if("retained replay", Vec::new(), |commit| commit())
            .await
            .unwrap();
        node.set_channel_replica_enabled(channel, false)
            .await
            .unwrap();
        let peer = DeviceIdentity::generate();
        let proof = Announce::new_post_office(&peer, "returning peer", 9);
        let ip = "127.0.0.2".parse().unwrap();
        node.roster
            .lock()
            .unwrap()
            .update(&proof, ip, &node.user_id());
        let mut probe = control_retry_probe(&node);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let worker = tokio::spawn(
            node.clone()
                .run_accept_loop_without_account_repair(listener),
        );
        let started = tokio::time::timeout(Duration::from_secs(5), probe.completed.recv())
            .await
            .is_ok_and(|v| v.is_some());
        for _ in 0..128 {
            tokio::task::yield_now().await;
        }
        while probe.completed.try_recv().is_ok() {}
        let before = probe.scans.load(Ordering::SeqCst);
        node.roster
            .lock()
            .unwrap()
            .update(&proof, ip, &node.user_id());
        for _ in 0..128 {
            tokio::task::yield_now().await;
        }
        let ordinary = probe.scans.load(Ordering::SeqCst);
        // These authoritative leases use std::Instant. Real time deliberately
        // crosses15s public expiry while staying below30s route pruning.
        tokio::time::sleep(crate::discovery::roster::PUBLIC_PRESENCE_TTL + Duration::from_secs(1))
            .await;
        let before_refresh = probe.scans.load(Ordering::SeqCst);
        let expired = node
            .roster
            .lock()
            .unwrap()
            .get(&peer.public().user_id())
            .is_some_and(|record| record.presence_deadline(Instant::now()).is_none());
        let fresh_at = tokio::time::Instant::now();
        node.roster
            .lock()
            .unwrap()
            .update(&proof, ip, &node.user_id());
        let renewed = tokio::time::timeout(Duration::from_secs(1), probe.completed.recv())
            .await
            .is_ok_and(|v| v.is_some());
        let after = probe.scans.load(Ordering::SeqCst);
        stop_control_retry_owner(&node, worker).await;
        assert!(started && before > 0);
        assert_eq!(
            ordinary, before,
            "an unexpired identical heartbeat is quiet"
        );
        assert!(
            expired && before_refresh == ordinary,
            "the owner did not observe/replay an intermediate offline state"
        );
        assert!(
            renewed
                && after > before_refresh
                && fresh_at.elapsed() < CHANNEL_RECOVERY_QUIET_INTERVAL,
            "identical endpoint/proof with newly renewed availability promptly replays retained controls"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn accept_owner_policy_only_change_replays_retained_control_without_public_roster_wake() {
        use std::sync::atomic::Ordering;
        let dir = tempfile::tempdir().unwrap();
        let node = control_retry_node(dir.path());
        node.configure_privacy(
            dir.path(),
            "pw",
            &node.signed_announce("owner", 9),
            Arc::new(crate::discovery::DiscoveryVisibility::new(true)),
        )
        .unwrap();
        let channel = node
            .create_account_channel_invited_if("policy replay", Vec::new(), |commit| commit())
            .await
            .unwrap();
        node.set_channel_replica_enabled(channel, false)
            .await
            .unwrap();
        let mut probe = control_retry_probe(&node);
        let mut maintenance = node.storage.database().subscribe_maintenance_changes();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let worker = tokio::spawn(
            node.clone()
                .run_accept_loop_without_account_repair(listener),
        );
        let started = tokio::time::timeout(Duration::from_secs(5), probe.completed.recv())
            .await
            .is_ok_and(|v| v.is_some());
        for _ in 0..128 {
            tokio::task::yield_now().await;
        }
        while probe.completed.try_recv().is_ok() {}
        maintenance.borrow_and_update();
        let before = probe.scans.load(Ordering::SeqCst);
        let generation = node.privacy.generation.load(Ordering::Acquire);
        let changed_at = tokio::time::Instant::now();
        node.set_invisible(true).await.unwrap();
        let committed = node.privacy.generation.load(Ordering::Acquire) > generation;
        let retained = maintenance.has_changed().unwrap();
        let empty_roster = node.roster.lock().unwrap().peers().is_empty();
        let replayed = tokio::time::timeout(Duration::from_secs(1), probe.completed.recv())
            .await
            .is_ok_and(|v| v.is_some());
        let after = probe.scans.load(Ordering::SeqCst);
        stop_control_retry_owner(&node, worker).await;
        assert!(
            started && before > 0 && committed && retained && empty_roster,
            "actual privacy commit publishes retained dependency wake without public presence"
        );
        assert!(
            replayed && after > before && changed_at.elapsed() < CHANNEL_RECOVERY_QUIET_INTERVAL,
            "policy-only changes promptly revalidate retained control replay before sparse repair"
        );
    }

    #[tokio::test]
    async fn channel_custody_noop_sync_confirmation_does_not_notify_delivery_status() {
        custody_notification_probe_fixture(true).await;
    }

    #[tokio::test]
    async fn channel_custody_noop_recheck_does_not_notify_delivery_status() {
        custody_notification_probe_fixture(false).await;
    }

    #[tokio::test(start_paused = true)]
    async fn local_channel_owner_consumes_metadata_once_and_keeps_changes_during_work() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let dir = tempfile::tempdir().unwrap();
        let node = control_retry_node(dir.path());
        // A removed group leaves no durable work. Isolate the wake itself.
        let group = ConversationId::new([42; 32]);
        let idle = Arc::new(AtomicUsize::new(0));
        let history = Arc::new(AtomicUsize::new(0));
        let targets = Arc::new(AtomicUsize::new(0));
        *node.account_client_test_hook.lock().unwrap() = Some(Arc::new({
            let idle = idle.clone();
            let history = history.clone();
            let targets = targets.clone();
            let changes = node.channel_changes.clone();
            move |_, phase| match phase.as_str() {
                "channel_recovery_local_idle_wait" => {
                    idle.fetch_add(1, Ordering::SeqCst);
                }
                "channel_recovery_history_entered" => {
                    history.fetch_add(1, Ordering::SeqCst);
                }
                "channel_recovery_targets_begin count=1"
                    if targets.fetch_add(1, Ordering::SeqCst) == 0 =>
                {
                    // The owner has already taken the first batch.
                    changes.send(group).unwrap();
                }
                _ => {}
            }
        }));
        let worker = tokio::spawn(
            node.clone()
                .run_local_channel_recovery_loop(Arc::new(Notify::new()), false),
        );
        let settled =
            await_owner_phase(Duration::from_secs(5), || idle.load(Ordering::SeqCst) > 0).await;
        let before = history.load(Ordering::SeqCst);
        let waits = idle.load(Ordering::SeqCst);
        for _ in 0..3 {
            node.channel_changes.send(group).unwrap();
        }
        let finished = await_owner_phase(Duration::from_secs(5), || {
            targets.load(Ordering::SeqCst) >= 2 && idle.load(Ordering::SeqCst) > waits
        })
        .await;
        stop_control_retry_owner(&node, worker).await;
        assert!(settled && finished);
        assert_eq!(targets.load(Ordering::SeqCst), 2);
        assert_eq!(
            history.load(Ordering::SeqCst) - before,
            2,
            "each batch starts one local sweep without notifying the owner again"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn local_channel_owner_notify_advances_local_work_without_restarting_held_remote() {
        use crate::{identity::account::Account, node::test_support::node_with_files};
        use futures_util::FutureExt;
        use std::sync::atomic::{AtomicUsize, Ordering};
        let dir = tempfile::tempdir().unwrap();
        let proof = Announce::new_with_account(
            &DeviceIdentity::generate(),
            &Account::generate(),
            "fixture",
            9,
        );
        let (node, _, _) = node_with_files(
            dir.path(),
            DeviceIdentity::generate(),
            Account::generate(),
            &proof,
        );
        let entered = Arc::new(AtomicUsize::new(0));
        *node.account_client_test_hook.lock().unwrap() = Some(Arc::new({
            let entered = entered.clone();
            move |_, phase| {
                if phase == "channel_recovery_plaintext_done" {
                    entered.fetch_add(1, Ordering::SeqCst);
                }
            }
        }));
        let (release, held) = tokio::sync::oneshot::channel();
        let worker = tokio::spawn({
            let node = node.clone();
            async move {
                let remote = async {
                    let _ = held.await;
                    LocalRecoveryWork::default()
                };
                tokio::pin!(remote);
                node.complete_channel_recovery_turn(remote.as_mut()).await
            }
        });
        node.channel_recovery_notify.notify_one();
        let progressed = await_owner_phase(Duration::from_secs(5), || {
            entered.load(Ordering::SeqCst) > 0
        })
        .await;
        let local_progress = entered.load(Ordering::SeqCst);
        let held_alive = !worker.is_finished();
        release.send(()).unwrap();
        let _ = worker.await.unwrap();
        node.runtime_work.drain().await;
        assert!(
            progressed && local_progress > 0,
            "local SQL work progresses before remote release"
        );
        assert!(
            held_alive,
            "the same remote remains owned until explicitly released"
        );
        assert!(
            node.channel_recovery_notify
                .notified()
                .now_or_never()
                .is_some(),
            "held-turn notification retains an outer turn"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn local_channel_owner_drains_history_tail_and_metadata_cache_capacity_then_settles() {
        use crate::{identity::account::Account, node::test_support::node_with_files};
        use std::sync::atomic::{AtomicUsize, Ordering};
        let dir = tempfile::tempdir().unwrap();
        let proof = Announce::new_with_account(
            &DeviceIdentity::generate(),
            &Account::generate(),
            "fixture",
            9,
        );
        let (node, _, _) = node_with_files(
            dir.path(),
            DeviceIdentity::generate(),
            Account::generate(),
            &proof,
        );
        for _ in 0..65 {
            let channel = node
                .create_channel("bounded maintenance", Vec::new())
                .await
                .unwrap();
            node.set_channel_announcement_if(
                channel,
                Some("tiny current publication"),
                None,
                |commit| commit(),
            )
            .await
            .unwrap();
        }
        let entered = Arc::new(AtomicUsize::new(0));
        let history = Arc::new(std::sync::Mutex::new(HashSet::new()));
        let lanes = Arc::new(std::sync::Mutex::new(HashMap::<String, usize>::new()));
        let idle = Arc::new(AtomicUsize::new(0));
        let wait_state = Arc::new(std::sync::Mutex::new(String::new()));
        *node.account_client_test_hook.lock().unwrap() = Some(Arc::new({
            let entered = entered.clone();
            let history = history.clone();
            let lanes = lanes.clone();
            let idle = idle.clone();
            let wait_state = wait_state.clone();
            move |_, phase| {
                if phase.starts_with("channel_recovery_local_wait_state ") {
                    *wait_state.lock().unwrap() = phase.clone();
                }
                if phase == "channel_recovery_local_idle_wait" {
                    idle.fetch_add(1, Ordering::SeqCst);
                }
                if (phase.ends_with("_entered") && phase.starts_with("channel_recovery_"))
                    || phase == "channel_recovery_fallback_begin"
                {
                    *lanes.lock().unwrap().entry(phase.to_owned()).or_default() += 1;
                }
                if phase == "channel_recovery_plaintext_done" {
                    entered.fetch_add(1, Ordering::SeqCst);
                }
                if let Some(channel) = phase.strip_prefix("channel_recovery_history_selected ") {
                    history.lock().unwrap().insert(channel.to_owned());
                }
            }
        }));
        let worker = tokio::spawn(
            node.clone()
                .run_local_channel_recovery_loop(Arc::new(Notify::new()), true),
        );
        // The fixture has 65 independent durable publications. A scheduler
        // yield cannot acknowledge their blocking work, and a single startup
        // wall-clock budget measures database throughput rather than settling.
        // Bound each observable owner step; retain the original finite turn cap.
        let mut completed = false;
        for _ in 0..4096 {
            if history.lock().unwrap().len() == 65 && idle.load(Ordering::SeqCst) > 0 {
                completed = true;
                break;
            }
            let before = entered.load(Ordering::SeqCst);
            assert!(
                await_owner_phase(Duration::from_secs(5), || {
                    entered.load(Ordering::SeqCst) > before || idle.load(Ordering::SeqCst) > 0
                })
                .await,
                "each admitted owner step must finish before its progress deadline"
            );
        }
        node.runtime_work.drain().await;
        let before = entered.load(Ordering::SeqCst);
        let visited = history.lock().unwrap().len();
        let before_lanes = lanes.lock().unwrap().clone();
        let indexed: i64 = node
            .channel_checkpoints
            .profile()
            .database()
            .read(|c| {
                Ok(
                    c.query_row("SELECT COUNT(*) FROM group_metadata_index", [], |row| {
                        row.get(0)
                    })?,
                )
            })
            .unwrap();
        tokio::time::advance(Duration::from_secs(9)).await;
        for _ in 0..512 {
            tokio::task::yield_now().await;
        }
        worker.abort();
        let _ = worker.await;
        node.runtime_work.drain().await;
        let after = entered.load(Ordering::SeqCst);
        let after_lanes = lanes.lock().unwrap().clone();
        eprintln!(
            "valid65 owner turns {before}->{after}; visited={visited} idle={} state={}; entered lanes before={before_lanes:?} after={after_lanes:?}",
            idle.load(Ordering::SeqCst),
            wait_state.lock().unwrap()
        );
        assert!(
            completed,
            "all 65 channels must reach the actual completed owner boundary"
        );
        assert_eq!(
            indexed, 65,
            "the actual metadata index exceeds its 64-entry reconciliation cache; fixture cannot skip the v5 owner"
        );
        assert_eq!(
            visited, 65,
            "all history rows drain before sparse repair, not only the first channel"
        );
        assert_eq!(
            before, after,
            "65 reconciled metadata channels must reach a fixed point despite the 64-entry cache"
        );
        assert_eq!(
            before_lanes, after_lanes,
            "every local lane retains its completed fixed point"
        );
        let history_turns = before_lanes
            .get("channel_recovery_history_entered")
            .copied()
            .unwrap_or(0);
        let membership_turns = before_lanes
            .get("channel_recovery_membership_entered")
            .copied()
            .unwrap_or(0);
        assert!(history_turns >= 65);
        assert!(
            membership_turns > 0 && membership_turns < history_turns,
            "settled membership is not re-enumerated for every history continuation"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn local_channel_owner_retries_real_discovery_failure_then_recovers_on_notify() {
        use crate::{identity::account::Account, node::test_support::node_with_files};
        use std::sync::atomic::{AtomicUsize, Ordering};
        let dir = tempfile::tempdir().unwrap();
        let proof = Announce::new_with_account(
            &DeviceIdentity::generate(),
            &Account::generate(),
            "fixture",
            9,
        );
        let (node, _, _) = node_with_files(
            dir.path(),
            DeviceIdentity::generate(),
            Account::generate(),
            &proof,
        );
        node.create_channel("discovery failure", Vec::new())
            .await
            .unwrap();
        node.channel_checkpoints.profile().database().transaction(|c| {
            c.execute_batch("CREATE TEMP TRIGGER fail_channel_discovery BEFORE UPDATE ON channel_source_scan BEGIN SELECT RAISE(ABORT,'injected discovery failure'); END;")?;
            Ok(())
        }).unwrap();
        let failures = Arc::new(AtomicUsize::new(0));
        let entered = Arc::new(AtomicUsize::new(0));
        let waits = Arc::new(AtomicUsize::new(0));
        let idle = Arc::new(AtomicUsize::new(0));
        *node.account_client_test_hook.lock().unwrap() = Some(Arc::new({
            let failures = failures.clone();
            let entered = entered.clone();
            let waits = waits.clone();
            let idle = idle.clone();
            move |_, phase| {
                if phase == "channel_recovery_local_wait" {
                    waits.fetch_add(1, Ordering::SeqCst);
                }
                if phase == "channel_recovery_local_idle_wait" {
                    idle.fetch_add(1, Ordering::SeqCst);
                }
                if phase == "channel_recovery_local_failure" {
                    failures.fetch_add(1, Ordering::SeqCst);
                }
                if phase.starts_with("channel_recovery_runtime_queue ") {
                    entered.fetch_add(1, Ordering::SeqCst);
                }
            }
        }));
        let worker = tokio::spawn(
            node.clone()
                .run_local_channel_recovery_loop(Arc::new(Notify::new()), false),
        );
        let started = await_owner_phase(Duration::from_secs(5), || {
            failures.load(Ordering::SeqCst) > 0 && waits.load(Ordering::SeqCst) > 0
        })
        .await;
        let first = failures.load(Ordering::SeqCst);
        tokio::time::advance(Duration::from_secs(2)).await;
        for _ in 0..128 {
            tokio::task::yield_now().await;
        }
        let early = failures.load(Ordering::SeqCst);
        let before_waits = waits.load(Ordering::SeqCst);
        tokio::time::advance(Duration::from_secs(1)).await;
        let retried_observed = await_owner_phase(Duration::from_secs(5), || {
            failures.load(Ordering::SeqCst) > first && waits.load(Ordering::SeqCst) > before_waits
        })
        .await;
        let retried = failures.load(Ordering::SeqCst);
        node.channel_checkpoints
            .profile()
            .database()
            .transaction(|c| {
                c.execute_batch("DROP TRIGGER fail_channel_discovery")?;
                Ok(())
            })
            .unwrap();
        node.channel_recovery_notify.notify_one();
        let recovered_observed = await_owner_phase(Duration::from_secs(5), || {
            entered.load(Ordering::SeqCst) > 0 && idle.load(Ordering::SeqCst) > 0
        })
        .await;
        let recovered = entered.load(Ordering::SeqCst);
        let settled = failures.load(Ordering::SeqCst);
        tokio::time::advance(Duration::from_secs(9)).await;
        for _ in 0..128 {
            tokio::task::yield_now().await;
        }
        let final_failures = failures.load(Ordering::SeqCst);
        worker.abort();
        let _ = worker.await;
        node.runtime_work.drain().await;
        assert!(started && first > 0, "a real SQL error was injected");
        assert_eq!(early, first, "failure backoff does not admit an early turn");
        assert!(
            retried_observed && retried > early,
            "failure retries at its owned three-second deadline"
        );
        assert!(
            recovered_observed && recovered > 0,
            "Notify resumes successful discovery without waiting for quiet repair"
        );
        assert_eq!(final_failures, settled);
    }

    #[tokio::test(start_paused = true)]
    async fn local_channel_owner_revisits_existing_lower_row_and_postcut_arrival_without_spinning()
    {
        use crate::{identity::account::Account, node::test_support::node_with_files};
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
        let dir = tempfile::tempdir().unwrap();
        let proof = Announce::new_with_account(
            &DeviceIdentity::generate(),
            &Account::generate(),
            "fixture",
            9,
        );
        let (node, _, _) = node_with_files(
            dir.path(),
            DeviceIdentity::generate(),
            Account::generate(),
            &proof,
        );
        let mut channels = Vec::new();
        for _ in 0..3 {
            channels.push(
                node.create_channel("blocked current channel", Vec::new())
                    .await
                    .unwrap(),
            );
        }
        channels.sort_by_key(|id| *id.as_bytes());
        for channel in &channels {
            node.channel_checkpoints.queue_runtime(*channel).unwrap();
            node.defer_channel_plaintext_for_test(
                *channel,
                std::time::Instant::now() + Duration::from_secs(60),
            );
        }
        let after_cut = ConversationId::new([255; 32]);
        assert!(after_cut.as_bytes() > channels.last().unwrap().as_bytes());
        let visits = Arc::new(std::sync::Mutex::new(HashMap::<String, usize>::new()));
        let injected = Arc::new(AtomicBool::new(false));
        let turns = Arc::new(AtomicUsize::new(0));
        let parked = Arc::new(AtomicBool::new(false));
        let weak = Arc::downgrade(&node);
        let second = format!("{:?}", channels[1]);
        let first_channel = channels[0];
        *node.account_client_test_hook.lock().unwrap() = Some(Arc::new({
            let visits = visits.clone();
            let injected = injected.clone();
            let turns = turns.clone();
            let parked = parked.clone();
            move |_, phase| {
                if phase == "channel_recovery_local_wait" {
                    parked.store(true, Ordering::SeqCst);
                }
                if phase == "channel_recovery_plaintext_entered" {
                    parked.store(false, Ordering::SeqCst);
                }
                if phase == "channel_recovery_plaintext_done" {
                    turns.fetch_add(1, Ordering::SeqCst);
                }
                if let Some(channel) = phase.strip_prefix("channel_recovery_plaintext_selected ") {
                    *visits
                        .lock()
                        .unwrap()
                        .entry(channel.to_owned())
                        .or_default() += 1;
                    if channel == second && !injected.swap(true, Ordering::SeqCst) {
                        let node = weak.upgrade().unwrap();
                        // Existing blocked identity: enqueue is deliberately a durable no-op.
                        node.channel_checkpoints
                            .queue_runtime(first_channel)
                            .unwrap();
                        node.channel_checkpoints.queue_runtime(after_cut).unwrap();
                        node.channel_recovery_notify.notify_one();
                    }
                }
            }
        }));
        let worker = tokio::spawn(
            node.clone()
                .run_local_channel_recovery_loop(Arc::new(Notify::new()), true),
        );
        let completed = await_owner_phase(Duration::from_secs(5), || {
            let observed = visits.lock().unwrap();
            parked.load(Ordering::SeqCst)
                && observed
                    .get(&format!("{first_channel:?}"))
                    .copied()
                    .unwrap_or(0)
                    >= 2
                && observed.contains_key(&format!("{after_cut:?}"))
        })
        .await;
        node.runtime_work.drain().await;
        let before = turns.load(Ordering::SeqCst);
        let observed = visits.lock().unwrap().clone();
        tokio::time::advance(Duration::from_secs(9)).await;
        for _ in 0..256 {
            tokio::task::yield_now().await;
        }
        worker.abort();
        let _ = worker.await;
        node.runtime_work.drain().await;
        let after = turns.load(Ordering::SeqCst);
        assert!(
            completed,
            "the finite post-cut sweep must reach its actual wait boundary"
        );
        assert!(injected.load(Ordering::SeqCst));
        assert!(
            observed
                .get(&format!("{first_channel:?}"))
                .copied()
                .unwrap_or(0)
                >= 2,
            "already visited existing work is revisited after a held cut"
        );
        assert!(
            observed.contains_key(&format!("{after_cut:?}")),
            "post-cut demand owns a later finite sweep"
        );
        assert_eq!(
            before, after,
            "blocked rows do not turn pending into immediate progress forever"
        );
    }
    #[tokio::test]
    async fn local_channel_owner_retains_file_discovery_failure_and_recovers_without_new_source() {
        use crate::{identity::account::Account, node::test_support::node_with_files};
        use std::sync::atomic::{AtomicUsize, Ordering};
        let dir = tempfile::tempdir().unwrap();
        let proof = Announce::new_with_account(
            &DeviceIdentity::generate(),
            &Account::generate(),
            "fixture",
            9,
        );
        let (node, _, _) = node_with_files(
            dir.path(),
            DeviceIdentity::generate(),
            Account::generate(),
            &proof,
        );
        let channel = node
            .create_channel("file failure demand", Vec::new())
            .await
            .unwrap();
        node.channel_checkpoints.profile().database().transaction(|c| {
            c.execute_batch("UPDATE file_receive_scan SET after_commit=NULL; CREATE TEMP TRIGGER fail_channel_file_scan BEFORE UPDATE ON file_receive_scan BEGIN SELECT RAISE(ABORT,'injected file discovery failure'); END;")?;
            Ok(())
        }).unwrap();
        let failures = Arc::new(AtomicUsize::new(0));
        let turns = Arc::new(AtomicUsize::new(0));
        let idle = Arc::new(AtomicUsize::new(0));
        *node.account_client_test_hook.lock().unwrap() = Some(Arc::new({
            let failures = failures.clone();
            let turns = turns.clone();
            let idle = idle.clone();
            move |_, phase| {
                if phase == "channel_recovery_local_idle_wait" {
                    idle.fetch_add(1, Ordering::SeqCst);
                }
                if phase == "channel_recovery_file_failure" {
                    failures.fetch_add(1, Ordering::SeqCst);
                }
                if phase == "channel_recovery_plaintext_done" {
                    turns.fetch_add(1, Ordering::SeqCst);
                }
            }
        }));
        let worker = tokio::spawn(
            node.clone()
                .run_local_channel_recovery_loop(Arc::new(Notify::new()), false),
        );
        let started = await_owner_phase(Duration::from_secs(5), || {
            failures.load(Ordering::SeqCst) > 0
        })
        .await;
        let first = failures.load(Ordering::SeqCst);
        let retained = node
            .channel_checkpoints
            .next_runtime(None)
            .unwrap()
            .is_some_and(|(queued, _)| queued == channel);
        tokio::time::sleep(Duration::from_millis(200)).await;
        let early = failures.load(Ordering::SeqCst);
        let retried = tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                let count = failures.load(Ordering::SeqCst);
                if count > first {
                    break count;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await;
        let retried_count = retried.as_ref().copied().unwrap_or(first);
        node.channel_checkpoints
            .profile()
            .database()
            .transaction(|c| {
                c.execute_batch("DROP TRIGGER fail_channel_file_scan")?;
                Ok(())
            })
            .unwrap();
        node.channel_recovery_notify.notify_one();
        let completed = tokio::time::timeout(Duration::from_secs(4), async {
            loop {
                if node
                    .channel_checkpoints
                    .next_runtime(None)
                    .unwrap()
                    .is_none()
                    && idle.load(Ordering::SeqCst) > 0
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .is_ok();
        let before = turns.load(Ordering::SeqCst);
        tokio::time::sleep(Duration::from_millis(200)).await;
        for _ in 0..128 {
            tokio::task::yield_now().await;
        }
        worker.abort();
        let _ = worker.await;
        node.runtime_work.drain().await;
        let after = turns.load(Ordering::SeqCst);
        assert!(
            started && first > 0,
            "a real file-discovery SQL error reached the owner"
        );
        assert!(
            retained,
            "file failure restores durable demand even after plaintext completes"
        );
        assert_eq!(
            early, first,
            "a real per-channel deadline prevents early I/O retry"
        );
        assert!(
            retried_count > first,
            "file I/O failure retains its own retry without periodic repair"
        );
        assert!(
            completed,
            "successful retry retires the exact queued demand"
        );
        assert_eq!(
            before, after,
            "successful repair reaches a quiet fixed point"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn local_channel_owner_field_read_failure_recovery_publishes_one_ui_refresh() {
        use crate::{identity::account::Account, node::test_support::node_with_files};
        use std::sync::atomic::{AtomicUsize, Ordering};
        let dir = tempfile::tempdir().unwrap();
        let proof = Announce::new_with_account(
            &DeviceIdentity::generate(),
            &Account::generate(),
            "fixture",
            9,
        );
        let (node, _, _) = node_with_files(
            dir.path(),
            DeviceIdentity::generate(),
            Account::generate(),
            &proof,
        );
        let channel = node
            .create_channel("field recovery", Vec::new())
            .await
            .unwrap();
        // Cross the metadata page boundary. While recovering, a page
        // continuation must not mark the active scan dirty again.
        for _ in 0..32 {
            node.create_channel("another group", Vec::new())
                .await
                .unwrap();
        }
        node.set_channel_announcement_if(channel, Some("visible after recovery"), None, |commit| {
            commit()
        })
        .await
        .unwrap();
        for _ in 0..128 {
            node.retry_channel_plaintext();
        }
        let mut ready = false;
        for _ in 0..128 {
            if !node.channel_metadata(channel).unwrap().query_pending {
                ready = true;
                break;
            }
        }
        assert!(
            ready,
            "the durable index has already published its ready transition"
        );
        let source = node.channel_checkpoints.source_binding(channel).unwrap();
        node.channel_checkpoints
            .profile()
            .database()
            .transaction(|c| {
                c.execute_batch(
                    "ALTER TABLE group_metadata_publications RENAME TO held_metadata_publications;",
                )?;
                Ok(())
            })
            .unwrap();
        node.clear_metadata_display_values_for_test();
        let consumer_failed = node.channel_metadata(channel).is_err();
        let failures = Arc::new(AtomicUsize::new(0));
        let waits = Arc::new(AtomicUsize::new(0));
        *node.account_client_test_hook.lock().unwrap() = Some(Arc::new({
            let failures = failures.clone();
            let waits = waits.clone();
            move |_, phase| {
                if phase == "channel_recovery_local_wait" {
                    waits.fetch_add(1, Ordering::SeqCst);
                }
                if phase == "channel_recovery_metadata_failed" {
                    failures.fetch_add(1, Ordering::SeqCst);
                }
            }
        }));
        let mut ui = node.subscribe_ui_changes();
        let worker = tokio::spawn(
            node.clone()
                .run_local_channel_recovery_loop(Arc::new(Notify::new()), true),
        );
        let failed_observed = await_owner_phase(Duration::from_secs(5), || {
            failures.load(Ordering::SeqCst) > 0 && waits.load(Ordering::SeqCst) > 0
        })
        .await;
        let failed = failures.load(Ordering::SeqCst);
        ui.borrow_and_update();
        node.channel_checkpoints
            .profile()
            .database()
            .transaction(|c| {
                c.execute_batch(
                    "ALTER TABLE held_metadata_publications RENAME TO group_metadata_publications;",
                )?;
                Ok(())
            })
            .unwrap();
        let before_waits = waits.load(Ordering::SeqCst);
        tokio::time::advance(Duration::from_secs(3)).await;
        let recovered = await_owner_phase(Duration::from_secs(5), || {
            waits.load(Ordering::SeqCst) > before_waits && ui.has_changed().unwrap()
        })
        .await;
        let recovered_ui = ui.has_changed().unwrap();
        let metadata = node.channel_metadata(channel).unwrap();
        ui.borrow_and_update();
        tokio::time::advance(Duration::from_secs(9)).await;
        for _ in 0..128 {
            tokio::task::yield_now().await;
        }
        let after_source = node.channel_checkpoints.source_binding(channel).unwrap();
        worker.abort();
        let _ = worker.await;
        node.runtime_work.drain().await;
        let repeated_ui = ui.has_changed().unwrap();
        assert!(
            consumer_failed,
            "the actual display query encountered the field I/O failure"
        );
        assert!(
            failed_observed && failed > 0,
            "a real field hydration SELECT failed after index readiness"
        );
        assert!(
            recovered && recovered_ui,
            "successful owner retry refreshes consumers that swallowed the first field error"
        );
        assert!(!metadata.query_pending);
        assert_eq!(
            metadata.announcement.unwrap().content.as_deref(),
            Some("visible after recovery")
        );
        assert!(
            source == after_source,
            "recovery is not fabricated source change"
        );
        assert!(
            !repeated_ui,
            "read-only successful followups emit no UI feedback"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn settled_local_channel_owner_does_not_reenter_business_between_repair_deadlines() {
        use crate::{identity::account::Account, node::test_support::node_with_files};
        use std::sync::atomic::{AtomicUsize, Ordering};
        let dir = tempfile::tempdir().unwrap();
        let proof = Announce::new_with_account(
            &DeviceIdentity::generate(),
            &Account::generate(),
            "fixture peer",
            9,
        );
        let (node, _, _) = node_with_files(
            dir.path(),
            DeviceIdentity::generate(),
            Account::generate(),
            &proof,
        );
        assert_eq!(node.joined_channel_count(), 0);
        let entered = Arc::new(AtomicUsize::new(0));
        let fallbacks = Arc::new(AtomicUsize::new(0));
        let idle = Arc::new(AtomicUsize::new(0));
        *node.account_client_test_hook.lock().unwrap() = Some(Arc::new({
            let entered = entered.clone();
            let fallbacks = fallbacks.clone();
            let idle = idle.clone();
            move |_, phase| {
                if phase == "channel_recovery_local_idle_wait" {
                    idle.fetch_add(1, Ordering::SeqCst);
                }
                // This existing hook runs only after orphan/discovery/resume and
                // next-runtime SQL completed; it is not a scheduler mirror count.
                if phase.starts_with("channel_recovery_runtime_queue ") {
                    entered.fetch_add(1, Ordering::SeqCst);
                }
                if phase == "channel_recovery_fallback_begin" {
                    fallbacks.fetch_add(1, Ordering::SeqCst);
                }
            }
        }));
        let worker = tokio::spawn(
            node.clone()
                .run_local_channel_recovery_loop(Arc::new(Notify::new()), true),
        );
        async fn drain_ready() {
            for _ in 0..64 {
                tokio::task::yield_now().await;
            }
        }
        let started =
            await_owner_phase(Duration::from_secs(5), || idle.load(Ordering::SeqCst) > 0).await;
        node.runtime_work.drain().await;
        // Permit all legitimate cold-start work. The old repair backoff grows
        // through 3/6/12/24 seconds; four 60-second steps put its next repair beyond the
        // following nine-second measurement. A settled 300-second owner has no due repair either.
        for _ in 0..4 {
            tokio::time::advance(Duration::from_secs(60)).await;
            drain_ready().await;
        }
        let baseline = entered.load(Ordering::SeqCst);
        let before_fallbacks = fallbacks.load(Ordering::SeqCst);
        let empty = node
            .channel_checkpoints
            .next_runtime(None)
            .unwrap()
            .is_none()
            && node.channel_recovery_pending.lock().unwrap().is_empty();
        for _ in 0..3 {
            tokio::time::advance(CHANNEL_RECOVERY_INTERVAL).await;
            drain_ready().await;
        }
        worker.abort();
        let _ = worker.await;
        node.runtime_work.drain().await;
        let after = entered.load(Ordering::SeqCst);
        let after_fallbacks = fallbacks.load(Ordering::SeqCst);
        eprintln!(
            "settled local owner measured postSQL turns {baseline}->{after}, fallback turns {before_fallbacks}->{after_fallbacks}, empty={empty}"
        );
        assert!(
            started && baseline > 0,
            "Actual owner startup must have entered business work"
        );
        assert!(
            empty,
            "Measure only after durable and in-memory queues are empty"
        );
        assert_eq!(
            after_fallbacks, before_fallbacks,
            "No real repair deadline falls within the measured interval"
        );
        assert_eq!(
            after, baseline,
            "An empty settled owner must not reenter post-SQL business work on quiet three-second ticks"
        );
    }

    #[derive(Clone, Debug, Default)]
    struct CustodyOwnerObservation {
        entered: usize,
        inputs: usize,
        unchanged_input: bool,
        cycles: usize,
        scans: usize,
        begun: usize,
        rechecks: usize,
        waiting: bool,
    }

    fn observe_custody_owner(node: &Node) -> Arc<std::sync::Mutex<CustodyOwnerObservation>> {
        let observed = Arc::new(std::sync::Mutex::new(CustodyOwnerObservation::default()));
        *node.account_client_test_hook.lock().unwrap() = Some(Arc::new({
            let observed = observed.clone();
            move |_, phase| {
                let mut state = observed.lock().unwrap();
                match phase.as_str() {
                    "channel_recovery_custody_input_begin" => {
                        state.entered += 1;
                        state.waiting = false;
                    }
                    phase if phase.starts_with("channel_recovery_custody_input_done ") => {
                        state.inputs += 1;
                        state.unchanged_input = phase.ends_with("unchanged=true");
                    }
                    "channel_recovery_custody_begin" => state.begun += 1,
                    "channel_recovery_custody_done" => state.scans += 1,
                    "channel_recovery_custody_recheck_begin" => state.rechecks += 1,
                    "channel_recovery_custody_heartbeat" => {
                        state.waiting = false;
                        state.unchanged_input = true;
                        state.cycles += 1;
                    }
                    "channel_recovery_custody_cycle_done" => state.cycles += 1,
                    "channel_recovery_custody_wait" => state.waiting = true,
                    _ => {}
                }
            }
        }));
        observed
    }

    async fn await_custody_observation(
        observed: &std::sync::Mutex<CustodyOwnerObservation>,
        ready: impl Fn(&CustodyOwnerObservation) -> bool,
    ) -> CustodyOwnerObservation {
        let until = Instant::now() + Duration::from_secs(5);
        loop {
            let snapshot = observed.lock().unwrap().clone();
            if ready(&snapshot) {
                return snapshot;
            }
            assert!(
                Instant::now() < until,
                "custody owner phase did not complete: {snapshot:?}"
            );
            tokio::task::yield_now().await;
        }
    }

    // A real same-proof heartbeat gives the owner an input cycle without
    // manufacturing semantic demand. Wait through comparison and rearm.
    async fn observe_custody_heartbeat(
        node: &Node,
        proof: &Announce,
        ip: &str,
        observed: &std::sync::Mutex<CustodyOwnerObservation>,
    ) -> CustodyOwnerObservation {
        let before = observed.lock().unwrap().cycles;
        node.roster
            .lock()
            .unwrap()
            .update(proof, ip.parse().unwrap(), &node.user_id());
        let completed =
            await_custody_observation(observed, |state| state.cycles > before && state.waiting)
                .await;
        assert!(
            completed.unchanged_input,
            "the actual owner must compare an unchanged heartbeat input: {completed:?}"
        );
        completed
    }

    async fn stop_custody_owner(node: &Arc<Node>, worker: tokio::task::JoinHandle<()>) {
        node.runtime_work.close();
        worker.abort();
        let _ = worker.await;
        node.runtime_work.drain().await;
    }

    #[tokio::test(start_paused = true)]
    async fn channel_custody_empty_page_and_device_only_roster_skip_history() {
        use crate::node::privacy_routing::FULL_PROOF_READS;
        let dir = tempfile::tempdir().unwrap();
        let node = control_retry_node(dir.path());
        let group = node
            .create_channel("empty repair", vec![DeviceIdentity::generate().public()])
            .await
            .unwrap();
        let before = FULL_PROOF_READS.get();
        let mut cursors = HashMap::new();
        let mut progress = CustodyRetryProgress::default();
        assert!(
            node.retry_channel_custody_turn(0, &mut cursors, 1, &mut progress)
                .await
                .is_none()
        );
        assert!(progress.quiet_complete && cursors[&group].complete);
        assert!(progress.retry_after.is_none());
        assert_eq!(
            node.channel_custody_repair_members(group),
            node.channel_members(group)
        );
        assert_eq!(FULL_PROOF_READS.get(), before);

        node.send_channel_message(group, b"new work").await.unwrap();
        let before = FULL_PROOF_READS.get();
        node.retry_channel_custody_turn(0, &mut cursors, 2, &mut progress)
            .await;
        assert_eq!(cursors[&group].generation, 2);
        assert!(cursors[&group].after.is_some());
        assert_eq!(FULL_PROOF_READS.get(), before);

        // A roster that could expand to other devices must still skip
        // historical proofs until there is a local message to repair.
        let peer = DeviceIdentity::generate().public();
        let modern = node
            .create_channel("account repair", vec![peer.clone()])
            .await
            .unwrap();
        let own = node.account_id();
        node.channels
            .lock()
            .unwrap()
            .state_mut(&modern)
            .unwrap()
            .install_account_projection(
                own.clone(),
                vec![(node.identity.public(), own), (peer, "external".to_owned())],
                1,
            );
        let before = FULL_PROOF_READS.get();
        assert_eq!(node.channel_custody_repair_members(modern).len(), 2);
        assert_eq!(FULL_PROOF_READS.get(), before + 1);
        assert!(cursors[&group].complete);
        node.retry_channel_custody_turn(0, &mut cursors, 2, &mut progress)
            .await;
        assert!(progress.quiet_complete && cursors[&modern].complete);
        assert_eq!(FULL_PROOF_READS.get(), before + 1);
    }

    #[tokio::test(start_paused = true)]
    async fn settled_channel_custody_waits_for_semantic_change_instead_of_three_second_scan() {
        use crate::{identity::account::Account, node::test_support::node_with_files};
        let dir = tempfile::tempdir().unwrap();
        let peer = DeviceIdentity::generate();
        let peer_account = Account::generate();
        let proof = Announce::new_with_account(&peer, &peer_account, "known peer", 12345);
        let (node, _, _) = node_with_files(
            dir.path(),
            DeviceIdentity::generate(),
            Account::generate(),
            &proof,
        );
        node.roster
            .lock()
            .unwrap()
            .update(&proof, "127.0.0.2".parse().unwrap(), &node.user_id());
        let channel = node
            .create_channel("settled local group", Vec::new())
            .await
            .unwrap();
        node.send_channel_message(channel, b"durable startup message")
            .await
            .unwrap();
        // Slow instrumented preparation must not consume the measured online
        // baseline's ordinary presence lease. Reuse its exact proof and route.
        node.roster
            .lock()
            .unwrap()
            .update(&proof, "127.0.0.2".parse().unwrap(), &node.user_id());
        let observed = observe_custody_owner(&node);
        let worker = tokio::spawn(node.clone().run_channel_custody_recovery_loop(true));
        let result = async {
            let initial =
                await_custody_observation(&observed, |state| state.scans >= 1 && state.waiting)
                    .await
                    .scans;
            tokio::time::advance(Duration::from_secs(15)).await;
            observe_custody_heartbeat(&node, &proof, "127.0.0.2", &observed).await;
            assert_eq!(
                observed.lock().unwrap().scans,
                initial,
                "settled unchanged custody must not rescan own-message keys every three seconds"
            );
            let before = observed.lock().unwrap().entered;
            for ip in ["127.0.0.1", "127.0.0.2"].into_iter().cycle().take(16) {
                observe_custody_heartbeat(&node, &proof, ip, &observed).await;
                assert_eq!(
                    observed.lock().unwrap().scans,
                    initial,
                    "known-route freshness/preference renewal must not admit custody scans"
                );
            }
            assert_eq!(
                observed.lock().unwrap().entered,
                before,
                "equal heartbeats must skip the projection reader"
            );
            tokio::time::advance(Duration::from_secs(45)).await;
            await_custody_observation(&observed, |state| state.rechecks >= 2 && state.waiting)
                .await;
            assert!(
                observed.lock().unwrap().rechecks >= 2,
                "old claims retain independent sixty-second repair"
            );
            assert_eq!(
                observed.lock().unwrap().scans,
                initial,
                "old-claim recheck must not invoke the 128-row retry scan"
            );
            tokio::time::advance(Duration::from_secs(240)).await;
            await_custody_observation(&observed, |state| state.scans > initial && state.waiting)
                .await;
            let initial = observed.lock().unwrap().scans;
            node.send_channel_message(channel, b"new durable message")
                .await
                .unwrap();
            await_custody_observation(&observed, |state| state.scans > initial && state.waiting)
                .await;
            let after_message = observed.lock().unwrap().scans;
            node.roster.lock().unwrap().update(
                &proof,
                "127.0.0.3".parse().unwrap(),
                &node.user_id(),
            );
            await_custody_observation(&observed, |state| {
                state.scans > after_message && state.waiting
            })
            .await;
            let after_route = observed.lock().unwrap().scans;
            let renamed = Announce::new_with_account(&peer, &peer_account, "renamed", 12345);
            node.roster.lock().unwrap().update(
                &renamed,
                "127.0.0.3".parse().unwrap(),
                &node.user_id(),
            );
            await_custody_observation(&observed, |state| {
                state.scans > after_route && state.waiting
            })
            .await;
        };
        use futures_util::FutureExt;
        let outcome = std::panic::AssertUnwindSafe(result).catch_unwind().await;
        stop_custody_owner(&node, worker).await;
        if let Err(panic) = outcome {
            std::panic::resume_unwind(panic);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn channel_custody_member_introductions_keep_settled_repair_asleep() {
        use crate::identity::account::Account;
        let dir = tempfile::tempdir().unwrap();
        let node = control_retry_node(dir.path());
        let member = DeviceIdentity::generate();
        let account = Account::generate();
        let proof = |port| Announce::new_with_account(&member, &account, "Member", port);
        let original = proof(22001);
        let group = node.create_channel("Local", Vec::new()).await.unwrap();
        node.send_channel_message(group, b"one retained message")
            .await
            .unwrap();
        let update = |proof: &Announce| {
            assert!(
                node.roster
                    .lock()
                    .unwrap()
                    .update(proof, Ipv4Addr::LOCALHOST.into(), &node.user_id())
                    .accepted()
            );
        };
        update(&original);
        let observed = observe_custody_owner(&node);
        let worker = tokio::spawn(node.clone().run_channel_custody_recovery_loop(true));
        let result = async {
            let initial = await_custody_observation(&observed, |s| s.scans > 0 && s.waiting).await;
            let mut deadlines = ChannelRouteDeadlines::new();
            let mut control = ControlRouteObservation::default();
            node.channel_route_input(&mut deadlines, Some(&mut control));
            let mut last = initial.clone();
            for port in 23000..23006 {
                assert!(
                    node.roster
                        .lock()
                        .unwrap()
                        .update_relayed(
                            &original,
                            std::net::SocketAddr::new(Ipv4Addr::LOCALHOST.into(), port),
                            &node.user_id()
                        )
                        .accepted()
                );
                let routes = node.channel_route_input(&mut deadlines, Some(&mut control));
                assert!(
                    routes
                        .direct_changes
                        .contains(&(original.public().ed25519_pub, original.public().x25519_pub)),
                    "control publication still observes an introducing office"
                );
                last =
                    await_custody_observation(&observed, |s| s.cycles > last.cycles && s.waiting)
                        .await;
            }
            assert_eq!(
                (last.entered - initial.entered, last.scans - initial.scans),
                (0, 0),
                "directory introductions ran custody projection reads or sweeps"
            );
            update(&proof(22002));
            await_custody_observation(&observed, |s| s.scans > last.scans && s.waiting).await;
        };
        use futures_util::FutureExt;
        let outcome = std::panic::AssertUnwindSafe(result).catch_unwind().await;
        stop_custody_owner(&node, worker).await;
        if let Err(panic) = outcome {
            std::panic::resume_unwind(panic);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn channel_custody_relay_endpoint_changes_leave_member_repair_settled() {
        use crate::{identity::account::Account, node::test_support::node_with_files};
        let dir = tempfile::tempdir().unwrap();
        let peer = DeviceIdentity::generate();
        let account = Account::generate();
        let office = Announce::new_post_office_with_account(&peer, &account, "Relay", 12345);
        let (node, _, _) = node_with_files(
            dir.path(),
            DeviceIdentity::generate(),
            Account::generate(),
            &office,
        );
        let group = node.create_channel("Local", Vec::new()).await.unwrap();
        node.send_channel_message(group, b"one retained message")
            .await
            .unwrap();
        let update = |proof: &Announce, ip| {
            node.roster.lock().unwrap().update(
                proof,
                std::net::Ipv4Addr::new(127, 0, 0, ip).into(),
                &node.user_id(),
            );
        };
        update(&office, 1);
        let observed = observe_custody_owner(&node);
        let worker = tokio::spawn(node.clone().run_channel_custody_recovery_loop(true));
        let result = async {
            let initial = await_custody_observation(&observed, |s| s.scans > 0 && s.waiting).await;
            let mut deadlines = ChannelRouteDeadlines::new();
            let mut direct = ControlRouteObservation::default();
            let mut digest = node
                .channel_route_input(&mut deadlines, Some(&mut direct))
                .digest;
            let mut last = initial.clone();
            // No elapsed retry deadline or new signed metadata. Only the relay endpoint changes.
            for ip in 2..=9 {
                update(&office, ip);
                let current = node
                    .channel_route_input(&mut deadlines, Some(&mut direct))
                    .digest;
                assert_ne!(
                    current, digest,
                    "control publication still needs relay routes"
                );
                digest = current;
                last =
                    await_custody_observation(&observed, |s| s.cycles > last.cycles && s.waiting)
                        .await;
            }
            assert_eq!(
                last.scans - initial.scans,
                0,
                "no extra member repair turns"
            );
            assert_eq!(
                last.entered, initial.entered,
                "no projection reads for relay endpoints"
            );

            // A signed role transition still reopens the settled group.
            let ordinary = Announce::new_with_account(&peer, &account, "Device", 12345);
            update(&ordinary, 9);
            await_custody_observation(&observed, |s| s.scans > last.scans && s.waiting).await;
        };
        use futures_util::FutureExt;
        let outcome = std::panic::AssertUnwindSafe(result).catch_unwind().await;
        stop_custody_owner(&node, worker).await;
        if let Err(panic) = outcome {
            std::panic::resume_unwind(panic);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn channel_custody_failed_remote_work_backs_off_without_losing_event_recovery() {
        use crate::{identity::account::Account, node::test_support::node_with_files};
        let dir = tempfile::tempdir().unwrap();
        let peer = DeviceIdentity::generate();
        // Own the failure endpoint: closing an accepted socket fails Noise
        // without depending on platform-specific closed-port retry delays.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let dropper = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                drop(stream);
            }
        });
        let proof =
            Announce::new_with_account(&peer, &Account::generate(), "unavailable peer", port);
        let (node, _, _) = node_with_files(
            dir.path(),
            DeviceIdentity::generate(),
            Account::generate(),
            &proof,
        );
        let channel = node
            .create_channel("pending custody", vec![peer.public()])
            .await
            .unwrap();
        node.send_channel_message(channel, b"retain pending custody")
            .await
            .unwrap();
        // Slow instrumented preparation must not consume the measured online
        // baseline's ordinary presence lease. Reuse its exact proof and route.
        node.roster
            .lock()
            .unwrap()
            .update(&proof, "127.0.0.1".parse().unwrap(), &node.user_id());
        let observed = observe_custody_owner(&node);
        let worker = tokio::spawn(node.clone().run_channel_custody_recovery_loop(true));
        let mut senders = tokio::task::JoinSet::new();
        let result = async {
            await_custody_observation(&observed, |state| state.scans >= 1 && state.waiting).await;
            assert_eq!(
                observed.lock().unwrap().scans,
                1,
                "initial pending work is prompt"
            );
            tokio::time::advance(Duration::from_secs(3)).await;
            await_custody_observation(&observed, |state| state.scans >= 2 && state.waiting).await;
            assert_eq!(
                observed.lock().unwrap().scans,
                2,
                "first retry remains prompt"
            );
            tokio::time::advance(Duration::from_secs(3)).await;
            observe_custody_heartbeat(&node, &proof, "127.0.0.1", &observed).await;
            assert_eq!(
                observed.lock().unwrap().begun,
                2,
                "unchanged failed peer work must back off instead of rescanning every three seconds"
            );
            let before = tokio::time::Instant::now();
            let sender = node.clone();
            senders.spawn(async move {
                sender
                    .send_channel_message(channel, b"new local demand")
                    .await
            });
            await_custody_observation(&observed, |state| state.begun >= 3).await;
            assert_eq!(
                tokio::time::Instant::now(),
                before,
                "committed new work bypasses the old retry deadline"
            );
            senders.join_next().await.unwrap().unwrap().unwrap();
        };
        use futures_util::FutureExt;
        let outcome = std::panic::AssertUnwindSafe(result).catch_unwind().await;
        node.runtime_work.close();
        senders.abort_all();
        while senders.join_next().await.is_some() {}
        dropper.abort();
        let _ = dropper.await;
        stop_custody_owner(&node, worker).await;
        if let Err(panic) = outcome {
            std::panic::resume_unwind(panic);
        }
    }

    #[tokio::test]
    async fn channel_custody_blocked_group_does_not_delay_other_groups_or_keep_rescanning() {
        use crate::{identity::account::Account, node::test_support::node_with_files};
        let dir = tempfile::tempdir().unwrap();
        let peer = DeviceIdentity::generate();
        let proof = Announce::new_with_account(&peer, &Account::generate(), "offline peer", 9);
        let (node, _, _) = node_with_files(
            dir.path(),
            DeviceIdentity::generate(),
            Account::generate(),
            &proof,
        );
        let blocked = node
            .create_channel("blocked custody", vec![peer.public()])
            .await
            .unwrap();
        let local = node
            .create_channel("local pages", Vec::new())
            .await
            .unwrap();
        node.send_channel_message(blocked, b"unconfirmed copy")
            .await
            .unwrap();
        for _ in 0..CHANNEL_CUSTODY_SCAN_PER_TICK + 1 {
            node.send_channel_message(local, b"unfinished local page")
                .await
                .unwrap();
        }
        let start = usize::from(blocked.as_bytes() > local.as_bytes());
        let mut cursors = HashMap::new();
        let mut progress = CustodyRetryProgress::default();
        node.retry_channel_custody_turn(start, &mut cursors, 1, &mut progress)
            .await;
        assert!(cursors[&blocked].retry_at.is_some());
        let failed_cycle = cursors[&blocked].cycle;
        // The same starting position must skip the deferred group and continue
        // both local pages without waiting for the failed group's deadline.
        for _ in 0..2 {
            node.retry_channel_custody_turn(start, &mut cursors, 1, &mut progress)
                .await;
        }
        assert!(cursors[&local].complete);
        assert_eq!(cursors[&blocked].cycle, failed_cycle);
        node.retry_channel_custody_turn(start, &mut cursors, 1, &mut progress)
            .await;
        assert_eq!(
            cursors[&blocked].cycle, failed_cycle,
            "a deferred group must not scan again"
        );
        assert!(
            !progress.quiet_complete,
            "waiting is not confirmed custody or completed work"
        );
        assert!(
            progress
                .retry_after
                .is_some_and(|delay| delay > Duration::ZERO)
        );
        node.retry_channel_custody_turn(start, &mut cursors, 2, &mut progress)
            .await;
        assert_eq!(
            cursors[&blocked].generation, 2,
            "fresh semantic demand bypasses the old wait"
        );
        assert!(cursors[&blocked].cycle > failed_cycle);
    }

    #[test]
    fn custody_retry_backoff_is_bounded_without_changing_other_recovery_limits() {
        let mut custody = ChannelRecoveryBackoff::default();
        let delays: Vec<_> = (0..12)
            .map(|_| custody.next_delay_capped(0, CHANNEL_CUSTODY_QUIET_INTERVAL))
            .collect();
        assert_eq!(
            &delays[..3],
            &[
                Duration::from_secs(3),
                Duration::from_secs(6),
                Duration::from_secs(12)
            ]
        );
        assert_eq!(delays[11], Duration::from_secs(300));
        custody.reset();
        assert_eq!(
            custody.next_delay_capped(0, CHANNEL_CUSTODY_QUIET_INTERVAL),
            Duration::from_secs(3)
        );
        let mut other = ChannelRecoveryBackoff::default();
        for _ in 0..12 {
            assert!(other.next_delay(255) <= Duration::from_secs(60));
        }
    }

    #[tokio::test(start_paused = true)]
    async fn channel_custody_startup_continues_beyond_one_bounded_page_before_parking() {
        use crate::{identity::account::Account, node::test_support::node_with_files};
        let dir = tempfile::tempdir().unwrap();
        let proof = Announce::new_with_account(
            &DeviceIdentity::generate(),
            &Account::generate(),
            "peer",
            9,
        );
        let (node, _, _) = node_with_files(
            dir.path(),
            DeviceIdentity::generate(),
            Account::generate(),
            &proof,
        );
        let channel = node
            .create_channel("startup durable queue", Vec::new())
            .await
            .unwrap();
        for _ in 0..CHANNEL_CUSTODY_SCAN_PER_TICK + 1 {
            node.send_channel_message(channel, b"durable startup message")
                .await
                .unwrap();
        }
        // Slow instrumented preparation must not consume the measured online
        // baseline's ordinary presence lease. Reuse its exact proof and route.
        node.roster
            .lock()
            .unwrap()
            .update(&proof, "127.0.0.1".parse().unwrap(), &node.user_id());
        let observed = observe_custody_owner(&node);
        let capacity = node.runtime_work.local_repair_capacity().await.unwrap();
        let (release, held) = std::sync::mpsc::channel();
        let held_work = node
            .runtime_work
            .admit()
            .unwrap()
            .spawn_local_repair_blocking(capacity, move || {
                let _ = held.recv();
            });
        let mut release = Some(release);
        let mut held_work = Some(held_work);
        let worker = tokio::spawn(node.clone().run_channel_custody_recovery_loop(true));
        let result = async {
            let blocked = await_custody_observation(&observed, |state| state.entered >= 1).await;
            assert_eq!(
                blocked.inputs, 0,
                "the real local-repair slot still holds the metadata observation"
            );
            assert_eq!(
                blocked.scans, 0,
                "entering an async input is not a completed custody page"
            );
            release.take().unwrap().send(()).unwrap();
            drop(held_work.take().unwrap().await.unwrap());
            await_custody_observation(&observed, |state| state.scans >= 1 && state.waiting).await;
            assert_eq!(observed.lock().unwrap().scans, 1);
            tokio::time::advance(CHANNEL_RECOVERY_INTERVAL).await;
            await_custody_observation(&observed, |state| state.scans >= 2 && state.waiting).await;
            assert_eq!(
                observed.lock().unwrap().scans,
                2,
                "a full first page cannot acknowledge the unvisited startup tail"
            );
            tokio::time::advance(Duration::from_secs(15)).await;
            observe_custody_heartbeat(&node, &proof, "127.0.0.1", &observed).await;
            assert_eq!(
                observed.lock().unwrap().scans,
                2,
                "the completed unchanged sweep must then become quiet"
            );
        };
        use futures_util::FutureExt;
        let outcome = std::panic::AssertUnwindSafe(result).catch_unwind().await;
        if let Some(release) = release.take() {
            let _ = release.send(());
        }
        if let Some(held_work) = held_work.take() {
            drop(held_work.await.unwrap());
        }
        stop_custody_owner(&node, worker).await;
        if let Err(panic) = outcome {
            std::panic::resume_unwind(panic);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn channel_custody_input_change_requires_complete_sweep_from_retained_cursor() {
        use crate::{identity::account::Account, node::test_support::node_with_files};
        let dir = tempfile::tempdir().unwrap();
        let proof = Announce::new_with_account(
            &DeviceIdentity::generate(),
            &Account::generate(),
            "peer",
            9,
        );
        let (node, _, _) = node_with_files(
            dir.path(),
            DeviceIdentity::generate(),
            Account::generate(),
            &proof,
        );
        let channel = node
            .create_channel("generation-qualified startup sweep", Vec::new())
            .await
            .unwrap();
        for _ in 0..CHANNEL_CUSTODY_SCAN_PER_TICK * 2 + 1 {
            node.send_channel_message(channel, b"durable startup message")
                .await
                .unwrap();
        }
        // Slow instrumented preparation must not consume the measured online
        // baseline's ordinary presence lease. Reuse its exact proof and route.
        node.roster
            .lock()
            .unwrap()
            .update(&proof, "127.0.0.1".parse().unwrap(), &node.user_id());
        let observed = observe_custody_owner(&node);
        let worker = tokio::spawn(node.clone().run_channel_custody_recovery_loop(true));
        let result = async {
            await_custody_observation(&observed, |state| state.scans >= 1 && state.waiting).await;
            assert_eq!(observed.lock().unwrap().scans, 1);
            // The retained fair cursor is now #128. A new source generation
            // must cover that boundary too, not settle on the earlier key wrap.
            node.send_channel_message(channel, b"new source generation")
                .await
                .unwrap();
            await_custody_observation(&observed, |state| state.scans >= 2 && state.waiting).await;
            assert_eq!(observed.lock().unwrap().scans, 2);
            tokio::time::advance(CHANNEL_RECOVERY_INTERVAL).await;
            await_custody_observation(&observed, |state| state.scans >= 3 && state.waiting).await;
            assert_eq!(observed.lock().unwrap().scans, 3);
            tokio::time::advance(CHANNEL_RECOVERY_INTERVAL).await;
            await_custody_observation(&observed, |state| state.scans >= 4 && state.waiting).await;
            assert_eq!(
                observed.lock().unwrap().scans,
                4,
                "wrapping to #1 cannot settle a generation whose scan began after #128; the boundary must be reconsidered"
            );
            tokio::time::advance(Duration::from_secs(15)).await;
            observe_custody_heartbeat(&node, &proof, "127.0.0.1", &observed).await;
            assert_eq!(
                observed.lock().unwrap().scans,
                4,
                "a completed current-generation sweep must then park"
            );
        };
        use futures_util::FutureExt;
        let outcome = std::panic::AssertUnwindSafe(result).catch_unwind().await;
        stop_custody_owner(&node, worker).await;
        if let Err(panic) = outcome {
            std::panic::resume_unwind(panic);
        }
    }

    #[tokio::test]
    async fn channel_custody_sweeps_accumulate_across_offset_channel_cursors() {
        use crate::{identity::account::Account, node::test_support::node_with_files};
        let dir = tempfile::tempdir().unwrap();
        let proof = Announce::new_with_account(
            &DeviceIdentity::generate(),
            &Account::generate(),
            "peer",
            9,
        );
        let (node, _, _) = node_with_files(
            dir.path(),
            DeviceIdentity::generate(),
            Account::generate(),
            &proof,
        );
        let mut channels = Vec::new();
        for name in ["first quiet sweep", "offset quiet sweep"] {
            let channel = node.create_channel(name, Vec::new()).await.unwrap();
            for _ in 0..CHANNEL_CUSTODY_SCAN_PER_TICK * 3 {
                node.send_channel_message(channel, b"quiet durable startup message")
                    .await
                    .unwrap();
            }
            channels.push(channel);
        }
        channels.sort_unstable_by_key(|id| *id.as_bytes());
        let keys = node
            .log
            .lock()
            .unwrap()
            .message_keys_after(
                channels[1],
                crate::eventlog::event::Author::from_ed25519(node.identity.public().ed25519_pub),
                None,
                CHANNEL_CUSTODY_SCAN_PER_TICK * 3,
            )
            .unwrap();
        let mut cursors = HashMap::from([(
            channels[1],
            CustodyRetryCursor {
                after: Some(keys[CHANNEL_CUSTODY_SCAN_PER_TICK * 2 - 1]),
                ..Default::default()
            },
        )]);
        let mut progress = CustodyRetryProgress::default();
        for turn in 0..8 {
            progress = CustodyRetryProgress::default();
            assert!(
                node.retry_channel_custody_turn(turn, &mut cursors, 1, &mut progress)
                    .await
                    .is_none()
            );
            if turn == 5 {
                assert!(cursors[&channels[1]].complete);
                assert!(!cursors[&channels[0]].complete);
            }
            if turn > 5 {
                assert!(
                    cursors[&channels[1]].complete,
                    "another channel's unfinished page cannot erase completed sweep qualification"
                );
            }
        }
        assert!(
            progress.quiet_complete,
            "independently completed current-generation sweeps must park"
        );
        assert_eq!(cursors.len(), 2);
    }

    #[tokio::test]
    async fn channel_custody_batch_skips_already_checked_keys_when_a_page_wraps() {
        let dir = tempfile::tempdir().unwrap();
        let node = control_retry_node(dir.path());
        node.set_post_office_enabled(false);
        let holder = DeviceIdentity::generate();
        let channel = node
            .create_channel("bounded custody sweep", vec![holder.public()])
            .await
            .unwrap();
        let peer_reads = || node.channel_custody.lock().unwrap().peer_reads.get();
        // One reachable, confirmed holder keeps every row on the quiet path.
        for count in 1..=129 {
            let id = node
                .enqueue_channel_message_reply_expiring_if(channel, b"held", None, None, |commit| {
                    commit()
                })
                .unwrap();
            node.channel_custody
                .lock()
                .unwrap()
                .confirm(id, &holder.user_id())
                .unwrap();
            if count < 128 {
                continue;
            }
            node.roster.lock().unwrap().update(
                &Announce::new(&holder, "holder", 9),
                "127.0.0.1".parse().unwrap(),
                &node.user_id(),
            );
            let before = peer_reads();
            let mut cursors = HashMap::new();
            let mut progress = CustodyRetryProgress::default();
            for turn in 0..2 {
                assert!(
                    node.retry_channel_custody_turn(0, &mut cursors, 1, &mut progress)
                        .await
                        .is_none()
                );
                assert_eq!(progress.quiet_complete, turn == 1);
            }
            assert_eq!(peer_reads() - before, if count == 128 { 8 } else { 9 });
            assert_eq!(cursors[&channel].after.unwrap().1, id);
            assert_eq!(cursors[&channel].cycle, 0);
        }
    }

    #[test]
    fn channel_custody_cursor_qualifies_generation_boundary_without_resetting_fair_position() {
        let key = |lamport| (lamport, EventId::new([lamport as u8; 32]));
        let mut state = CustodyRetryCursor {
            after: Some(key(128)),
            ..Default::default()
        };
        state.restart_sweep();
        assert!(!state.advance(key(256)).1);
        let mut page = vec![key(300), key(1), key(128), key(256)];
        state.trim_to_sweep(&mut page);
        assert_eq!(page, [key(300), key(1), key(128)]);
        assert_eq!(state.after, Some(key(256)), "preview must not commit");
        assert!(
            !state.advance(key(1)).1,
            "first wrap does not revisit the captured boundary"
        );
        assert!(!state.advance(key(127)).1);
        let mut page = vec![key(128), key(256), key(1)];
        state.trim_to_sweep(&mut page);
        assert_eq!(page, [key(128)]);
        assert!(state.advance(key(128)).1);
        assert_eq!(state.after, Some(key(128)));
        state.restart_sweep();
        assert_eq!(
            state.after,
            Some(key(128)),
            "invalidation preserves fair position"
        );
        assert!(!state.advance(key(1)).1);
        assert!(!state.advance(key(127)).1);
        let mut page = vec![key(1), key(127)];
        state.trim_to_sweep(&mut page);
        assert!(page.is_empty(), "a removed boundary needs no second wrap");
        assert!(
            state.advance(key(1)).1,
            "a removed boundary completes after the next full traversal"
        );
    }

    #[test]
    fn channel_custody_batch_verifier_keys_full_certificate_and_bounds_retention() {
        use crate::{
            discovery::Announce, identity::account::Account, node::test_support::node_with_files,
        };
        let dir = tempfile::tempdir().unwrap();
        let account = Account::generate();
        let identity = DeviceIdentity::generate();
        let proof = Announce::new_with_account(&identity, &account, "verifier", 9);
        let (node, _, _) = node_with_files(dir.path(), identity, account, &proof);
        let holder = DeviceIdentity::generate();
        let certificate = node.account.certify(&holder.public().ed25519_pub);
        let mut verifier = CustodyCertificateVerifier::default();
        assert!(verifier.verify(&node, &holder.public(), &certificate));
        let mut changed = certificate.clone();
        changed.signature[0] ^= 1;
        assert!(!verifier.verify(&node, &holder.public(), &changed));
        changed = certificate.clone();
        changed.account_ed25519_pub[0] ^= 1;
        assert!(!verifier.verify(&node, &holder.public(), &changed));
        changed = certificate.clone();
        changed.device_ed25519_pub[0] ^= 1;
        assert!(!verifier.verify(&node, &holder.public(), &changed));
        for value in 0u16..300 {
            let mut changed = certificate.clone();
            changed.signature[..2].copy_from_slice(&value.to_le_bytes());
            verifier.verify(&node, &holder.public(), &changed);
        }
        assert_eq!(verifier.verified.len(), 256);
        // Cache authority covers signatures only, never the asserted holder.
        assert!(verifier.verify(&node, &node.identity.public(), &certificate));
        assert_ne!(
            certificate.device_ed25519_pub,
            node.identity.public().ed25519_pub
        );
    }

    #[tokio::test]
    async fn channel_custody_retry_turn_verifies_shared_certificate_once_across_rows() {
        use crate::{identity::account::Account, node::test_support::node_with_files};
        use std::sync::atomic::{AtomicUsize, Ordering};
        let dir = tempfile::tempdir().unwrap();
        let holder = DeviceIdentity::generate();
        let holder_account = Account::generate();
        let proof = Announce::new_with_account(&holder, &holder_account, "holder", 9);
        let (node, _, _) = node_with_files(
            dir.path(),
            DeviceIdentity::generate(),
            Account::generate(),
            &proof,
        );
        node.set_post_office_enabled(false);
        // Unadvertised members keep the target at two independent
        // principals. Each row already has the only reachable witness.
        let other = DeviceIdentity::generate();
        let third = DeviceIdentity::generate();
        let channel = node
            .create_channel(
                "multirow custody intrinsic reuse",
                vec![holder.public(), other.public(), third.public()],
            )
            .await
            .unwrap();
        let relay = DeviceIdentity::generate();
        let mut ids = Vec::new();
        for body in [
            b"first".as_slice(),
            b"second".as_slice(),
            b"third".as_slice(),
        ] {
            let event = node
                .enqueue_channel_message_reply_expiring_if(channel, body, None, None, |commit| {
                    commit()
                })
                .unwrap();
            node.publish_channel_custody(channel, event, &holder.public(), true, false, false)
                .unwrap();
            assert_eq!(node.channel_custody_count(channel, event).unwrap(), Some(1));
            node.publish_channel_custody(channel, event, &relay.public(), true, false, true)
                .unwrap();
            assert_eq!(
                node.channel_post_office_custody_count(channel, event)
                    .unwrap(),
                Some(1)
            );
            ids.push(event);
        }
        let members = node.channel_custody_repair_members(channel);
        assert_eq!(
            members
                .iter()
                .filter_map(|member| node.channel_custody_member_principal(channel, member, None))
                .collect::<HashSet<_>>()
                .len(),
            3
        );
        let keys = node
            .log
            .lock()
            .unwrap()
            .message_keys_after(
                channel,
                crate::eventlog::event::Author::from_ed25519(node.identity.public().ed25519_pub),
                None,
                CHANNEL_CUSTODY_SCAN_PER_TICK,
            )
            .unwrap();
        assert_eq!(keys.len(), ids.len());
        let source = node
            .log
            .lock()
            .unwrap()
            .repository()
            .unwrap()
            .source_revision()
            .unwrap();
        let body_reads = || {
            node.log
                .lock()
                .unwrap()
                .repository()
                .unwrap()
                .body_read_counts()
        };
        let witness_reads = || node.account_documents.lock().unwrap().body_read_count();
        let before_witnesses = witness_reads();
        let peer_reads = || node.channel_custody.lock().unwrap().peer_reads.get();
        let before_peers = peer_reads();
        use crate::node::media_store::PRESENCE_READS;
        PRESENCE_READS.set(0);
        assert_eq!(
            node.channel_custody_counts(channel, &ids).unwrap(),
            vec![(Some(1), Some(1)); ids.len()]
        );
        assert_eq!(peer_reads() - before_peers, ids.len());
        assert_eq!(
            witness_reads() - before_witnesses,
            2 * ids.len(),
            "one read each for the member and post office on every display row"
        );
        assert_eq!(
            PRESENCE_READS.get(),
            ids.len(),
            "one media locator query per row covers both witnesses"
        );
        let before_reads = body_reads();
        let before_witnesses = witness_reads();
        let database = node.storage.database();
        // Shadow only this fixture's local lookup. A failed page cannot move
        // the cursor or certify a quiet sweep. New demand can retry the same keys.
        database
            .transaction(|c| {
                c.execute_batch(
                    "CREATE TEMP TABLE channel_custody_observations(unavailable INTEGER)",
                )?;
                Ok(())
            })
            .unwrap();
        let mut cursors = HashMap::new();
        let mut progress = CustodyRetryProgress::default();
        let before_failure = peer_reads();
        assert!(
            node.retry_channel_custody_turn(0, &mut cursors, 1, &mut progress)
                .await
                .is_none()
        );
        assert_eq!(peer_reads() - before_failure, 1);
        assert!(cursors[&channel].after.is_none());
        assert!(!progress.quiet_complete && progress.retry_after.is_some());
        database
            .transaction(|c| {
                c.execute_batch("DROP TABLE temp.channel_custody_observations")?;
                Ok(())
            })
            .unwrap();
        let before_peers = peer_reads();
        let changes = database.read(|c| Ok(c.total_changes())).unwrap();
        let commits = database.successful_write_commits();
        let verifies = Arc::new(AtomicUsize::new(0));
        *node.account_client_test_hook.lock().unwrap() = Some(Arc::new({
            let verifies = verifies.clone();
            move |_, phase| {
                if phase == "custody_holder_certificate_verify" {
                    verifies.fetch_add(1, Ordering::SeqCst);
                }
            }
        }));
        assert!(
            node.retry_channel_custody_turn(0, &mut cursors, 2, &mut progress)
                .await
                .is_none()
        );
        *node.account_client_test_hook.lock().unwrap() = None;
        assert_eq!(
            body_reads(),
            before_reads,
            "an already witnessed reachable member needs no signed message body"
        );
        assert_eq!(
            witness_reads() - before_witnesses,
            1,
            "the three signed rows reference one immutable member witness"
        );
        assert_eq!(
            peer_reads() - before_peers,
            1,
            "one held-peer read for the repair page"
        );
        let actual = verifies.load(Ordering::SeqCst);
        assert_eq!(
            cursors[&channel].after,
            keys.last().copied(),
            "the actual bounded owner must traverse all three witnessed rows"
        );
        assert!(cursors[&channel].complete && progress.quiet_complete);
        assert_eq!(
            node.log
                .lock()
                .unwrap()
                .repository()
                .unwrap()
                .source_revision()
                .unwrap(),
            source
        );
        assert_eq!(database.read(|c| Ok(c.total_changes())).unwrap(), changes);
        assert_eq!(database.successful_write_commits(), commits);
        eprintln!(
            "actual custody turn traversed {} rows with {actual} identical-certificate verifications",
            keys.len()
        );
        assert_eq!(
            actual, 1,
            "one bounded custody retry turn must reuse identical certificate intrinsics across count and principal decisions"
        );
        // A third reachable member has no claim. Two independently witnessed
        // holders already meet the target. Counting and peer selection must
        // use the same two verified documents for this row.
        for id in &ids {
            node.publish_channel_custody(channel, *id, &other.public(), true, false, false)
                .unwrap();
            assert_eq!(node.channel_custody_count(channel, *id).unwrap(), Some(2));
        }
        node.roster.lock().unwrap().update(
            &Announce::new_with_account(&third, &Account::generate(), "third", 9),
            "127.0.0.1".parse().unwrap(),
            &node.user_id(),
        );
        let witness_reads = || node.account_documents.lock().unwrap().body_read_count();
        let before = witness_reads();
        let before_bodies = body_reads();
        let mut progress = CustodyRetryProgress::default();
        assert!(
            node.retry_channel_custody_turn(0, &mut HashMap::new(), 2, &mut progress)
                .await
                .is_none()
        );
        assert!(progress.quiet_complete);
        assert_eq!(
            body_reads(),
            before_bodies,
            "enough verified holders must not hydrate a message to skip repair"
        );
        assert_eq!(witness_reads() - before, 2);

        let mut verifier = CustodyCertificateVerifier {
            repair_bindings: Some(HashMap::new()),
            ..Default::default()
        };
        let key = crate::node::account_documents::AccountDocumentKey::ChannelCustody {
            channel: hex::encode(channel.as_bytes()),
            event: hex::encode(ids[0].as_bytes()),
            holder: holder.user_id(),
        };
        assert!(
            node.channel_custody_holder_binding_with_verifier(&key, &mut verifier, None)
                .is_some()
        );
        node.publish_channel_custody(channel, ids[0], &holder.public(), false, false, false)
            .unwrap();
        assert!(
            node.channel_custody_holder_binding_with_verifier(&key, &mut verifier, None)
                .is_none()
        );
    }

    #[tokio::test]
    async fn missing_sibling_custody_report_reclaims_capacity_in_the_same_turn() {
        sibling_report_under_pressure(false).await;
    }

    #[tokio::test]
    async fn missing_sibling_custody_report_drops_a_replaced_route_after_waiting() {
        sibling_report_under_pressure(true).await;
    }

    async fn sibling_report_under_pressure(replace_route: bool) {
        use crate::{
            identity::account::Account,
            node::{account_devices::AccountDevice, account_documents::tests::node, session},
            transport::SecureChannel,
        };
        use futures_util::FutureExt;
        use tokio::net::TcpListener;

        let dir = tempfile::tempdir().unwrap();
        let account = Account::generate();
        let source = node(&dir.path().join("source"), &account);
        let sibling = DeviceIdentity::generate();
        let public = sibling.public();
        source
            .account_devices
            .lock()
            .unwrap()
            .insert(AccountDevice {
                public: public.clone(),
                certificate: account.certify(&public.ed25519_pub),
            })
            .unwrap();
        let group = source
            .create_channel("report", vec![public.clone()])
            .await
            .unwrap();
        source
            .send_channel_message(group, b"missing report")
            .await
            .unwrap();
        let event = source.channel_history(group, 10).unwrap()[0].id;
        let advertise = |listener: &TcpListener| {
            let address = listener.local_addr().unwrap();
            source.roster.lock().unwrap().update(
                &Announce::new_with_account(&sibling, &account, "sibling", address.port()),
                address.ip(),
                &source.user_id(),
            );
            assert_eq!(
                source.routing_peer(&public.user_id()).unwrap().addr,
                address
            );
        };
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        advertise(&listener);
        let mut occupied: Vec<_> = (0..4)
            .map(|_| source.sessions.peer_socket(&public, false).unwrap())
            .collect();
        let before = source.sessions.test_capacity_snapshot();
        let peer = source.routing_peer(&public.user_id()).unwrap();
        assert_eq!(
            source
                .recheck_channel_custody_peer(group, event, &peer)
                .await,
            None,
            "ordinary rechecks must leave a busy peer unconfirmed"
        );
        let (phases, mut events) = tokio::sync::mpsc::channel(2);
        *source.account_client_test_hook.lock().unwrap() = Some(Arc::new(move |_, phase| {
            if matches!(
                phase.as_str(),
                "custody_probe_peer_capacity" | "channel_recovery_custody_done"
            ) {
                phases.try_send(phase).unwrap();
            }
        }));
        let exercise = async {
            assert_eq!(events.recv().await.unwrap(), "custody_probe_peer_capacity");
            assert_eq!(source.sessions.test_capacity_snapshot(), before);
            assert!(source.channel_custody_observations(group, event).is_empty());
            if replace_route {
                let other = TcpListener::bind("127.0.0.1:0").await.unwrap();
                advertise(&other);
                drop(occupied.pop());
                assert_eq!(
                    events.recv().await.unwrap(),
                    "channel_recovery_custody_done"
                );
                assert!(listener.accept().now_or_never().is_none());
                assert!(other.accept().now_or_never().is_none());
                return;
            }
            drop(occupied.pop());
            let (stream, _) = listener.accept().await.unwrap();
            let mut conn = SecureChannel::accept(stream, &sibling).await.unwrap();
            assert_eq!(conn.peer_identity(), &source.identity.public());
            let bytes = conn.recv().await.unwrap();
            assert_eq!(
                session::durable_have_query_for_test(&bytes),
                Some((group, event))
            );
            // A remote close after the query must end this turn without a replay
            // or a manufactured negative report.
            drop(conn);
            assert_eq!(
                events.recv().await.unwrap(),
                "channel_recovery_custody_done"
            );
        };
        tokio::select! {
            biased;
            result = tokio::time::timeout(Duration::from_secs(8), exercise) => result.unwrap(),
            _ = Box::pin(source.clone().run_channel_custody_recovery_loop(true)) => panic!("custody owner exited"),
        }
        assert!(source.channel_custody_observations(group, event).is_empty());
        source.runtime_work.close();
        source.runtime_work.drain().await;
    }

    #[tokio::test]
    async fn channel_custody_retry_skips_own_siblings_and_already_confirmed_account() {
        use crate::{
            discovery::Announce,
            identity::account::Account,
            node::{account_devices::AccountDevice, test_support::node_with_files},
        };
        for external in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let account = Account::generate();
            let holder_account = if external {
                Account::generate()
            } else {
                Account::from_secret_bytes(account.secret_bytes())
            };
            let holder = DeviceIdentity::generate();
            let alternate = DeviceIdentity::generate();
            let proof = Announce::new_with_account(&holder, &holder_account, "holder", 9);
            let (node, _, _) = node_with_files(
                dir.path(),
                DeviceIdentity::generate(),
                Account::from_secret_bytes(account.secret_bytes()),
                &proof,
            );
            if !external {
                node.account_devices
                    .lock()
                    .unwrap()
                    .insert(AccountDevice {
                        public: holder.public(),
                        certificate: account.certify(&holder.public().ed25519_pub),
                    })
                    .unwrap();
            }
            let members = if external {
                vec![holder.public(), alternate.public()]
            } else {
                vec![holder.public()]
            };
            let channel = node
                .create_channel("retry custody fixture", members)
                .await
                .unwrap();
            node.send_channel_message(channel, b"synthetic retry target")
                .await
                .unwrap();
            let event = node.channel_history(channel, 10).unwrap()[0].id;
            if external {
                node.publish_channel_custody(channel, event, &holder.public(), true, false, false)
                    .unwrap();
                node.channel_custody
                    .lock()
                    .unwrap()
                    .confirm(event, &holder.public().user_id())
                    .unwrap();
                assert_eq!(node.channel_custody_count(channel, event).unwrap(), Some(1));
            }
            // A newly advertised endpoint accepts TCP but intentionally never
            // completes Noise. Any unnecessary retry is observable at this socket.
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            for identity in [&holder, &alternate] {
                node.roster.lock().unwrap().update(
                    &Announce::new_with_account(
                        identity,
                        &holder_account,
                        "holder",
                        address.port(),
                    ),
                    address.ip(),
                    &node.user_id(),
                );
            }
            let report = tokio::time::timeout(
                Duration::from_millis(250),
                node.retry_one_channel_custody(0, &mut HashMap::new(), &mut HashMap::new()),
            )
            .await
            .expect("a satisfied or empty external-principal target must not open a retry");
            assert_eq!(
                report.is_some(),
                !external,
                "only a missing own-sibling report proposes a read-only query; confirmed external custody needs neither work"
            );
            assert!(
                tokio::time::timeout(Duration::from_millis(20), listener.accept())
                    .await
                    .is_err()
            );
        }
    }

    #[test]
    fn applied_group_continuations_rotate_past_requeued_low_ids_and_deleted_cursor() {
        let groups: Vec<_> = (0..17).map(|id| ConversationId::new([id; 32])).collect();
        let mut pending: HashSet<_> = groups.iter().copied().collect();
        let mut last = None;
        let first = take_channel_recovery_targets(&mut pending, &mut last, |_| true);
        assert_eq!(
            first,
            groups[..8].iter().map(|id| (*id, 0)).collect::<Vec<_>>()
        );
        pending.extend(first.into_iter().map(|(id, _)| id));
        assert_eq!(
            take_channel_recovery_targets(&mut pending, &mut last, |_| true),
            groups[8..16].iter().map(|id| (*id, 0)).collect::<Vec<_>>()
        );
        let third = take_channel_recovery_targets(&mut pending, &mut last, |_| true);
        let expected: Vec<_> = std::iter::once((groups[16], 0))
            .chain(groups[..7].iter().map(|id| (*id, 1)))
            .collect();
        assert_eq!(
            third, expected,
            "the seventeenth group precedes wrap, and the cycle changes inside the batch"
        );
        assert_eq!(pending, HashSet::from([groups[7]]));
        pending = HashSet::from([groups[2], groups[9]]);
        assert_eq!(last, Some((groups[6], 1)));
        assert_eq!(
            take_channel_recovery_targets(&mut pending, &mut last, |_| true),
            vec![(groups[9], 1), (groups[2], 2)]
        );
        assert!(pending.is_empty());
        assert!(take_channel_recovery_targets(&mut pending, &mut last, |_| true).is_empty());
        assert_eq!(
            last,
            Some((groups[2], 2)),
            "an empty poll retains identity and cycle"
        );
    }

    #[test]
    fn hot_group_sweeps_do_not_alias_four_peer_rotation_across_four_batches() {
        let groups: Vec<_> = (0..32).map(|id| ConversationId::new([id; 32])).collect();
        let mut pending: HashSet<_> = groups.iter().copied().collect();
        let mut last = None;
        let mut cycles: HashMap<_, Vec<usize>> = HashMap::new();
        let mut peers: HashMap<_, HashSet<usize>> = HashMap::new();
        for _ in 0..16 {
            let batch = take_channel_recovery_targets(&mut pending, &mut last, |_| true);
            assert_eq!(batch.len(), CHANNEL_RECOVERY_WAKE_BATCH);
            for &(group, cycle) in &batch {
                cycles.entry(group).or_default().push(cycle);
                let rotation = usize::from(group.as_bytes()[0]);
                let start = rotation.wrapping_add(cycle) % 4;
                for offset in 0..CHANNEL_RECOVERY_PEERS_PER_TICK {
                    peers.entry(group).or_default().insert((start + offset) % 4);
                }
            }
            // Every group stays hot: the four-batch schedule must not cause
            // a group's peer start to advance by four modulo four forever.
            pending.extend(batch.into_iter().map(|(group, _)| group));
        }
        for group in groups {
            assert_eq!(cycles[&group], vec![0, 1, 2, 3]);
            assert_eq!(
                peers[&group],
                HashSet::from([0, 1, 2, 3]),
                "all four peers must receive a turn despite three-peer rounds"
            );
        }
    }

    #[tokio::test]
    async fn applied_metadata_only_recovery_retains_one_fresh_group_turn_without_quiet_spin() {
        metadata_recovery_fixture(false).await;
    }

    #[tokio::test]
    async fn early_retry_only_contacts_the_failed_member_of_a_mixed_group() {
        metadata_recovery_fixture(true).await;
    }

    async fn assert_mixed_member_retry(
        source: &Arc<Node>,
        recipient: &Arc<Node>,
        group: ConversationId,
        failing: &DeviceIdentity,
        servers: &mut tokio::task::JoinSet<()>,
    ) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let proof = Announce::new(failing, "failing", listener.local_addr().unwrap().port());
        recipient.roster.lock().unwrap().update(
            &proof,
            Ipv4Addr::LOCALHOST.into(),
            &recipient.user_id(),
        );
        servers.spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                drop(socket);
            }
        });
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let healthy = source.identity.public();
        let bad = failing.public();
        *recipient.account_client_test_hook.lock().unwrap() = Some(Arc::new(move |peer, phase| {
            if peer == healthy && phase.starts_with("channel_recovery_sync_done ") {
                let _ = tx.send("healthy");
            }
            if peer == bad && phase.contains("outcome=failed") {
                let _ = tx.send("failed");
            }
            if phase == "channel_recovery_fallback_done" {
                let _ = tx.send("end");
            }
        }));
        servers.spawn(
            recipient
                .clone()
                .run_local_channel_recovery_loop(Arc::new(Notify::new()), true),
        );
        let observed = tokio::time::timeout(Duration::from_secs(45), async {
            let (mut healthy, mut failures) = (0, 0);
            let mut first = None;
            loop {
                match rx.recv().await.unwrap() {
                    "healthy" => healthy += 1,
                    "failed" => failures += 1,
                    "end" if failures >= 2 => {
                        if let Some(first) = first {
                            return (first, healthy, failures);
                        }
                    }
                    "end" if failures == 1 && healthy > 0 => {
                        first.get_or_insert(healthy);
                    }
                    _ => {}
                }
            }
        })
        .await;
        let (first, total, failures) =
            observed.expect("initial mixed round followed by failed-member retry");
        assert_eq!(
            total, first,
            "healthy sync requests after initial round; failed member attempted {failures} times"
        );
        // A route change reopens the full roster even while this group's
        // failure hint is pending. The source has no push route to the recipient.
        source
            .rename_channel(group, "after reconnect")
            .await
            .unwrap();
        crate::node::test_support::settle_group_metadata(source, group);
        recipient
            .network_changes
            .send_modify(|rev| *rev = rev.wrapping_add(1));
        tokio::time::timeout(Duration::from_secs(30), async {
            loop {
                if recipient
                    .channels
                    .lock()
                    .unwrap()
                    .state(&group)
                    .unwrap()
                    .name()
                    == "after reconnect"
                {
                    return;
                }
                rx.recv().await.expect("recovery worker remains live");
            }
        })
        .await
        .expect("a full repair must fetch fresh signed metadata from the healthy member");
    }

    async fn metadata_recovery_fixture(mixed: bool) {
        use crate::{
            identity::account::Account,
            node::test_support::{node_with_files, settle_group_metadata},
        };
        use futures_util::FutureExt;
        let source_dir = tempfile::tempdir().unwrap();
        let recipient_dir = tempfile::tempdir().unwrap();
        let source_identity = DeviceIdentity::generate();
        let recipient_identity = DeviceIdentity::generate();
        let source_account = Account::generate();
        let recipient_account = Account::generate();
        let failing = DeviceIdentity::generate();
        let source_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let recipient_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let source_proof = Announce::new_with_account(
            &source_identity,
            &source_account,
            "source",
            source_listener.local_addr().unwrap().port(),
        );
        let recipient_proof = Announce::new_with_account(
            &recipient_identity,
            &recipient_account,
            "recipient",
            recipient_listener.local_addr().unwrap().port(),
        );
        let (source, _, _) = node_with_files(
            source_dir.path(),
            source_identity,
            source_account,
            &recipient_proof,
        );
        let (recipient, _, _) = node_with_files(
            recipient_dir.path(),
            recipient_identity,
            recipient_account,
            &source_proof,
        );
        // Serve real Noise sessions without starting an independent recovery
        // consumer that could consume the pending work being asserted here.
        let mut servers = tokio::task::JoinSet::new();
        for (node, listener) in [
            (source.clone(), source_listener),
            (recipient.clone(), recipient_listener),
        ] {
            servers.spawn(async move {
                loop {
                    let (stream, _) = listener.accept().await.unwrap();
                    let channel = node.privacy_accept(stream).await.unwrap();
                    node.serve_connection(channel).await;
                }
            });
        }
        let observed = std::panic::AssertUnwindSafe(async {
            let mut members = vec![recipient.identity.public()];
            if mixed { members.push(failing.public()); }
            let group = source.create_channel("original", members).await.unwrap();
            settle_group_metadata(&source, group);
            settle_group_metadata(&recipient, group);
            assert_eq!(recipient.channels.lock().unwrap().state(&group).unwrap().name(), "original");
            // Produce a real owner-signed rename through its public owner,
            // withholding only the push route so recovery must fetch it.
            source.roster.lock().unwrap().forget(&recipient.identity.public());
            source.rename_channel(group, "metadata-only progress").await.unwrap();
            settle_group_metadata(&source, group);
            recipient.channel_recovery_pending.lock().unwrap().clear();
            assert!(recipient.channel_history(group, 10).unwrap().is_empty());
            recipient.pull_channel_from_members(group, 0, false, None).await;
            settle_group_metadata(&recipient, group);
            assert_eq!(recipient.channels.lock().unwrap().state(&group).unwrap().name(), "metadata-only progress", "the real signed metadata must have been applied through Noise");
            assert!(recipient.channel_history(group, 10).unwrap().is_empty(), "metadata-only progress must not manufacture a NewChannelMessage wake");
            assert!(recipient.channel_recovery_pending.lock().unwrap().remove(&group), "applied metadata-only progress must retain this group's fresh recovery turn after aborting stale peer children");
            recipient.pull_channel_from_members(group, 1, false, None).await;
            settle_group_metadata(&recipient, group);
            assert!(!recipient.channel_recovery_pending.lock().unwrap().contains(&group), "an identical quiet sync must not requeue the group and spin");
            if mixed {
                assert_mixed_member_retry(&source, &recipient, group, &failing, &mut servers).await;
            }
        }).catch_unwind().await;
        for node in [&source, &recipient] {
            node.runtime_work.close();
            node.sessions.clear();
        }
        servers.abort_all();
        while servers.join_next().await.is_some() {}
        for node in [&source, &recipient] {
            node.runtime_work.drain().await;
        }
        if let Err(panic) = observed {
            std::panic::resume_unwind(panic);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn failed_group_repair_does_not_revisit_a_quiet_group_before_its_deadline() {
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

        let dir = tempfile::tempdir().unwrap();
        let failed_peer = DeviceIdentity::generate();
        let proof = Announce::new(&failed_peer, "failed peer", 9);
        let (node, _, _) = crate::node::test_support::node_with_files(
            dir.path(),
            DeviceIdentity::generate(),
            crate::identity::account::Account::generate(),
            &proof,
        );
        let quiet = node.create_channel("quiet", vec![]).await.unwrap();
        let failed = node
            .create_channel("failed", vec![failed_peer.public()])
            .await
            .unwrap();
        let refusing = tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
            .await
            .unwrap();
        let route = Announce::new(
            &failed_peer,
            "failed peer",
            refusing.local_addr().unwrap().port(),
        );
        node.roster.lock().unwrap().update(
            &route,
            std::net::Ipv4Addr::LOCALHOST.into(),
            &node.user_id(),
        );
        let refusing_peer = tokio::spawn(async move {
            while let Ok((socket, _)) = refusing.accept().await {
                drop(socket);
            }
        });
        node.channel_recovery_pending.lock().unwrap().clear();
        let quiet_attempts = Arc::new(AtomicUsize::new(0));
        let failed_attempts = Arc::new(AtomicUsize::new(0));
        // Per-group control repair and the shared local scans are distinct.
        // A failed member must still receive its own control checks on retry.
        let scans = Arc::new(std::sync::Mutex::new((0usize, 0usize)));
        let retry_wait = Arc::new(AtomicBool::new(false));
        *node.account_client_test_hook.lock().unwrap() = Some(Arc::new({
            let quiet_attempts = quiet_attempts.clone();
            let failed_attempts = failed_attempts.clone();
            let retry_wait = retry_wait.clone();
            let scans = scans.clone();
            let quiet_history = format!("channel_recovery_history_selected {quiet:?}");
            let quiet_begin = format!("channel_recovery_local_begin channel={quiet:?}");
            let failed_begin = format!("channel_recovery_local_begin channel={failed:?}");
            move |_, phase| {
                if phase == quiet_history {
                    scans.lock().unwrap().0 += 1;
                }
                if phase == "channel_recovery_plaintext_entered" {
                    scans.lock().unwrap().1 += 1;
                }
                if phase.contains("fallback_retry=true") && phase.contains("continuation=false") {
                    retry_wait.store(true, Ordering::Relaxed);
                }
                if phase == quiet_begin {
                    quiet_attempts.fetch_add(1, Ordering::Relaxed);
                }
                if phase == failed_begin {
                    failed_attempts.fetch_add(1, Ordering::Relaxed);
                }
            }
        }));
        let worker = tokio::spawn(
            node.clone()
                .run_local_channel_recovery_loop(Arc::new(Notify::new()), true),
        );
        let started = await_owner_phase(Duration::from_secs(10), || {
            retry_wait.load(Ordering::Relaxed)
        })
        .await;
        let before = *scans.lock().unwrap();
        let quiet_before = quiet_attempts.load(Ordering::Relaxed);
        let failed_before = failed_attempts.load(Ordering::Relaxed);
        retry_wait.store(false, Ordering::Relaxed);
        tokio::time::advance(CHANNEL_RECOVERY_MAX_INTERVAL).await;
        let retried = await_owner_phase(Duration::from_secs(10), || {
            retry_wait.load(Ordering::Relaxed)
                && failed_attempts.load(Ordering::Relaxed) > failed_before
        })
        .await;
        let after = *scans.lock().unwrap();
        let quiet_after = quiet_attempts.load(Ordering::Relaxed);
        tokio::time::advance(CHANNEL_RECOVERY_QUIET_INTERVAL).await;
        let repaired = await_owner_phase(Duration::from_secs(10), || {
            let (history, plaintext) = *scans.lock().unwrap();
            history > after.0
                && plaintext > after.1
                && quiet_attempts.load(Ordering::Relaxed) > quiet_after
        })
        .await;
        worker.abort();
        let _ = worker.await;
        refusing_peer.abort();
        let _ = refusing_peer.await;
        node.runtime_work.drain().await;
        assert!(started && quiet_before > 0 && failed_before > 0);
        assert!(retried, "the failed peer must still receive a retry");
        assert!(before.0 > 0 && before.1 > 0, "startup must run both scans");
        assert_eq!(
            after, before,
            "member retries must leave settled local scans parked"
        );
        assert!(
            repaired,
            "full repair must still recheck the quiet group and both scans"
        );
        assert_eq!(
            quiet_after, quiet_before,
            "a peer failure must not force an unrelated healthy group to rerun local recovery"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn group_recovery_timeout_keeps_only_the_pending_wait() {
        use crate::node::session::range_sync::RequestPhase;
        use crate::storage::work_summary::Activity;
        let mut wait = RecoveryWait::Local;
        let result = tokio::time::timeout(Duration::from_secs(1), async {
            *wait.begin_request() = RequestPhase::Finish;
            std::future::pending::<()>().await;
        })
        .await;
        assert!(result.is_err());
        assert!(matches!(wait.timeout_activity(), Activity::GroupWaitFinish));

        let mut retry = RecoveryWait::Dial;
        assert_eq!(*retry.begin_request(), RequestPhase::Probe);
        assert!(matches!(retry.timeout_activity(), Activity::GroupWaitProbe));
    }

    // Real loopback I/O must progress before the accept deadline. A paused
    // runtime can advance directly to the timeout while the dial is pending.
    #[tokio::test]
    async fn group_recovery_unrelated_routes_leave_quiet_groups_parked() {
        let dir = tempfile::tempdir().unwrap();
        let node = control_retry_node(dir.path());
        let member = DeviceIdentity::generate();
        let group = node
            .create_channel("joined", vec![member.public()])
            .await
            .unwrap();
        let unrelated = node
            .create_channel("unrelated", vec![DeviceIdentity::generate().public()])
            .await
            .unwrap();
        let changes = node.roster.lock().unwrap().changes();
        let mut probe = control_retry_probe(&node);
        let worker = tokio::spawn(node.clone().run_local_channel_recovery_loop(changes, true));
        let startup = await_owner_phase(Duration::from_secs(5), || {
            node.channel_recovery.lock().unwrap().contains_key(&group)
                && probe.local_idle.try_recv().is_ok()
        })
        .await;
        node.channel_recovery.lock().unwrap().clear();
        while probe.local_idle.try_recv().is_ok() {}
        let local_passes = |probe: &ControlRetryProbe| {
            let lanes = probe.local_lanes.lock().unwrap();
            let count = |phase: &str| lanes.get(phase).copied().unwrap_or_default();
            (
                [
                    count("channel_recovery_plaintext_entered"),
                    count("channel_recovery_metadata_entered"),
                    count("channel_recovery_history_entered"),
                ],
                count("channel_recovery_membership_entered"),
            )
        };
        let before = local_passes(&probe);
        assert!(
            before.0.iter().all(|&n| n > 0),
            "initial local scans: {before:?}"
        );
        let stranger = Announce::new(&DeviceIdentity::generate(), "stranger", 9);
        node.roster.lock().unwrap().update(
            &stranger,
            "127.0.0.1".parse().unwrap(),
            &node.user_id(),
        );
        let settled = await_owner_phase(Duration::from_secs(5), || {
            probe.local_idle.try_recv().is_ok()
        })
        .await;
        let added = local_passes(&probe);
        node.roster.lock().unwrap().forget(&stranger.public());
        let removed = await_owner_phase(Duration::from_secs(5), || {
            probe.local_idle.try_recv().is_ok()
        })
        .await;
        let withdrawn = local_passes(&probe);
        let quiet = node.channel_recovery.lock().unwrap().is_empty();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let proof = Announce::new(&member, "member", addr.port());
        node.roster
            .lock()
            .unwrap()
            .update(&proof, addr.ip(), &node.user_id());
        let connected = await_owner_phase(Duration::from_secs(5), || {
            node.channel_recovery.lock().unwrap().contains_key(&group)
        })
        .await;
        let attempted = tokio::time::timeout(Duration::from_secs(2), listener.accept())
            .await
            .is_ok_and(|r| r.is_ok());
        let untouched = !node
            .channel_recovery
            .lock()
            .unwrap()
            .contains_key(&unrelated);
        stop_control_retry_owner(&node, worker).await;
        assert!(
            startup && settled && quiet,
            "stranger wake: startup={startup}, settled={settled}, quiet={quiet}"
        );
        assert!(
            removed && before.1 < added.1 && added.1 < withdrawn.1,
            "sibling discovery must see arrivals and withdrawals: {before:?} {added:?} {withdrawn:?}"
        );
        assert_eq!(before.0, added.0, "arrival reopened settled local work");
        assert_eq!(
            before.0, withdrawn.0,
            "withdrawal reopened settled local work"
        );
        assert!(
            connected && attempted && untouched,
            "member wake: connected={connected}, attempted={attempted}, untouched={untouched}"
        );
    }

    #[tokio::test]
    async fn group_recovery_route_scope_coalesces_and_keeps_fresh_group_work() {
        let dir = tempfile::tempdir().unwrap();
        let node = control_retry_node(dir.path());
        let a = DeviceIdentity::generate().public();
        let b = DeviceIdentity::generate().public();
        let id = node
            .create_channel("pair", vec![a.clone(), b.clone()])
            .await
            .unwrap();
        node.channel_recovery_pending.lock().unwrap().clear();
        node.channels
            .lock()
            .unwrap()
            .state_mut(&id)
            .unwrap()
            .mark_invited(&b.user_id());
        let mut mixed = a.clone();
        mixed.x25519_pub = b.x25519_pub;
        assert!(node.queue_channel_route_repairs(vec![mixed, b.clone()]));
        assert!(node.channel_recovery_pending.lock().unwrap().is_empty());
        assert!(node.queue_channel_route_repairs(vec![a.clone(), a.clone(), b.clone()]));
        let mut queue = node.channel_recovery_pending.lock().unwrap();
        let mut last = None;
        let batch = queue.take(&mut last);
        assert_eq!(batch.len(), 1);
        assert_eq!(batch[0].2.members(), Some(std::slice::from_ref(&a)));
        assert!(batch[0].3);
        queue.enqueue(id, Some(b.clone()));
        queue.enqueue_route(id, a.clone());
        let batch = queue.take(&mut last);
        assert_eq!(batch[0].2.members(), Some([b, a.clone()].as_slice()));
        assert!(batch[0].3);
        for fresh_first in [true, false] {
            if fresh_first {
                queue.enqueue(id, None);
            }
            queue.enqueue_route(id, a.clone());
            if !fresh_first {
                queue.enqueue(id, None);
            }
            let batch = queue.take(&mut last);
            assert!(batch[0].2.members().is_none() && batch[0].3);
            assert!(queue.is_empty() && queue.route_repairs.is_empty());
        }
    }

    #[tokio::test(start_paused = true)]
    async fn group_recovery_reconnect_resets_idle_backoff_immediately() {
        let dir = tempfile::tempdir().unwrap();
        let (dm, _) = tokio::sync::mpsc::unbounded_channel();
        let (messages, _) = tokio::sync::mpsc::unbounded_channel();
        let (file, _) = tokio::sync::mpsc::unbounded_channel();
        let node = Node::open(
            DeviceIdentity::generate(),
            Arc::new(std::sync::Mutex::new(
                crate::discovery::roster::Roster::default(),
            )),
            dm,
            messages,
            file,
            &dir.path().join("node.log"),
            &dir.path().join("sent.log"),
            "pw",
        )
        .unwrap();
        let channel = node
            .create_channel("reconnect", vec![DeviceIdentity::generate().public()])
            .await
            .unwrap();
        let mut probe = control_retry_probe(&node);
        let worker = tokio::spawn(
            node.clone()
                .run_channel_recovery_loop(Arc::new(Notify::new())),
        );
        // Establish the real owner's settled startup before observing its
        // sparse quiet-repair deadline. No peer/transport failure owns a retry.
        let startup_completed = await_owner_phase(Duration::from_secs(5), || {
            node.channel_recovery.lock().unwrap().contains_key(&channel)
                && probe.local_idle.try_recv().is_ok()
        })
        .await;
        let startup = node.channel_recovery.lock().unwrap().contains_key(&channel);
        node.channel_recovery.lock().unwrap().clear();
        tokio::time::advance(CHANNEL_RECOVERY_QUIET_INTERVAL - Duration::from_secs(1)).await;
        for _ in 0..128 {
            tokio::task::yield_now().await;
        }
        let early = node.channel_recovery.lock().unwrap().contains_key(&channel);
        tokio::time::advance(Duration::from_secs(1)).await;
        let repair_completed = await_owner_phase(Duration::from_secs(5), || {
            node.channel_recovery.lock().unwrap().contains_key(&channel)
                && probe.local_idle.try_recv().is_ok()
        })
        .await;
        let repaired = node.channel_recovery.lock().unwrap().contains_key(&channel);
        node.channel_recovery.lock().unwrap().clear();
        tokio::time::advance(CHANNEL_RECOVERY_QUIET_INTERVAL - Duration::from_secs(1)).await;
        for _ in 0..128 {
            tokio::task::yield_now().await;
        }
        let before_network = node.channel_recovery.lock().unwrap().contains_key(&channel);
        let notified_at = tokio::time::Instant::now();
        node.network_changes
            .send_modify(|revision| *revision = revision.wrapping_add(1));
        let network_completed = await_owner_phase(Duration::from_secs(5), || {
            node.channel_recovery.lock().unwrap().contains_key(&channel)
                && probe.local_idle.try_recv().is_ok()
        })
        .await;
        let restored = node.channel_recovery.lock().unwrap().contains_key(&channel);
        let completed_at = tokio::time::Instant::now();
        node.channel_recovery.lock().unwrap().clear();
        tokio::time::advance(CHANNEL_RECOVERY_QUIET_INTERVAL - Duration::from_secs(1)).await;
        for _ in 0..128 {
            tokio::task::yield_now().await;
        }
        let repeated = node.channel_recovery.lock().unwrap().contains_key(&channel);
        tokio::time::advance(Duration::from_secs(1)).await;
        let next_repair = await_owner_phase(Duration::from_secs(5), || {
            node.channel_recovery.lock().unwrap().contains_key(&channel)
                && probe.local_idle.try_recv().is_ok()
        })
        .await;
        worker.abort();
        let _ = worker.await;
        node.runtime_work.drain().await;
        assert!(
            startup_completed && repair_completed && network_completed,
            "each recovery turn reaches its actual parked boundary"
        );
        assert!(
            !repeated,
            "reconnect must return to the sparse repair cadence"
        );
        assert!(
            next_repair,
            "the parked worker must still repair at its deadline"
        );
        assert!(startup, "startup repair visits the joined channel");
        assert!(
            !early,
            "settled owner does not repair before its quiet deadline"
        );
        assert!(
            repaired,
            "the fallback at 300 seconds still repairs without notifications"
        );
        assert!(
            !before_network,
            "the next quiet deadline has not yet arrived"
        );
        assert!(
            restored,
            "network restoration repairs immediately despite the quiet deadline"
        );
        assert_eq!(
            notified_at, completed_at,
            "network wake requires no timer advancement"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn group_recovery_targets_coalesced_wakes_and_rotates_after_lost_notifications() {
        let dir = tempfile::tempdir().unwrap();
        let (dm, _) = tokio::sync::mpsc::unbounded_channel();
        let (messages, _) = tokio::sync::mpsc::unbounded_channel();
        let (file, _) = tokio::sync::mpsc::unbounded_channel();
        let node = Node::open(
            DeviceIdentity::generate(),
            Arc::new(std::sync::Mutex::new(
                crate::discovery::roster::Roster::default(),
            )),
            dm,
            messages,
            file,
            &dir.path().join("node.log"),
            &dir.path().join("sent.log"),
            "pw",
        )
        .unwrap();
        let mut channels = Vec::new();
        for index in 0..12 {
            channels.push(
                node.create_channel(
                    &format!("group {index}"),
                    vec![DeviceIdentity::generate().public()],
                )
                .await
                .unwrap(),
            );
        }
        channels.sort_unstable_by_key(|id| *id.as_bytes());
        // Creation notifications precede subscription. Startup must drain the
        // captured sweep of 12 groups in bounded turns of 8 and 4 groups before it can settle.
        let mut probe = control_retry_probe(&node);
        let worker = tokio::spawn(
            node.clone()
                .run_channel_recovery_loop(Arc::new(Notify::new())),
        );
        let startup_completed = await_owner_phase(Duration::from_secs(5), || {
            node.channel_recovery.lock().unwrap().len() == channels.len()
                && probe.local_idle.try_recv().is_ok()
        })
        .await;
        let startup = node.channel_recovery.lock().unwrap().len();
        node.channel_recovery.lock().unwrap().clear();
        let target = channels[11];
        for _ in 0..1000 {
            node.schedule_channel_recovery(target);
        }
        let coalesced = node.channel_recovery_pending.lock().unwrap().groups.len();
        let target_completed = await_owner_phase(Duration::from_secs(5), || {
            node.channel_recovery.lock().unwrap().contains_key(&target)
                && probe.local_idle.try_recv().is_ok()
        })
        .await;
        let targeted = node.channel_recovery.lock().unwrap().contains_key(&target);
        let unrelated = node
            .channel_recovery
            .lock()
            .unwrap()
            .contains_key(&channels[10]);
        tokio::time::advance(CHANNEL_RECOVERY_QUIET_INTERVAL - Duration::from_secs(1)).await;
        for _ in 0..128 {
            tokio::task::yield_now().await;
        }
        let early_unrelated = node
            .channel_recovery
            .lock()
            .unwrap()
            .contains_key(&channels[10]);
        // No further notification is sent. At the owned repair deadline the
        // rotating fallback must still visit every group, including the tail.
        tokio::time::advance(Duration::from_secs(1)).await;
        let repair_completed = await_owner_phase(Duration::from_secs(5), || {
            node.channel_recovery.lock().unwrap().len() == channels.len()
                && probe.local_idle.try_recv().is_ok()
        })
        .await;
        let repaired = node.channel_recovery.lock().unwrap().len();
        worker.abort();
        let _ = worker.await;
        node.runtime_work.drain().await;
        assert!(
            startup_completed && target_completed && repair_completed,
            "each finite sweep must reach its actual parked boundary"
        );
        assert_eq!(
            startup,
            channels.len(),
            "all lost startup notifications are covered by the finite sweep"
        );
        assert_eq!(
            coalesced, 1,
            "1,000 wakes for one group retain one pending target"
        );
        assert!(
            targeted,
            "targeted wake visits its group before rotating repair"
        );
        assert!(
            !unrelated && !early_unrelated,
            "target priority does not create early unrelated repair"
        );
        assert_eq!(
            repaired,
            channels.len(),
            "deadline repair reconciles all groups without new notifications"
        );
    }

    #[tokio::test]
    async fn group_recovery_reused_close_tries_one_fresh_exchange() {
        reused_close_case(ProbeCase::CloseAgain).await;
    }

    #[tokio::test]
    async fn group_recovery_reused_close_accepts_fresh_limited_reply() {
        reused_close_case(ProbeCase::Recover).await;
    }

    #[tokio::test]
    async fn group_recovery_reused_close_never_replays_after_first_reply() {
        reused_close_case(ProbeCase::AfterReply).await;
    }

    #[derive(Clone, Copy)]
    enum ProbeCase {
        CloseAgain,
        Recover,
        AfterReply,
    }

    async fn reused_close_case(case: ProbeCase) {
        let dir = tempfile::tempdir().unwrap();
        let remote_dir = tempfile::tempdir().unwrap();
        let node = control_retry_node(dir.path());
        let remote = control_retry_node(remote_dir.path());
        let group = node
            .create_channel("retry", vec![remote.identity.public()])
            .await
            .unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        node.roster.lock().unwrap().update(
            &Announce::new(
                &remote.identity,
                "peer",
                listener.local_addr().unwrap().port(),
            ),
            Ipv4Addr::LOCALHOST.into(),
            &node.user_id(),
        );
        let accept = || async {
            let (socket, _) = listener.accept().await.unwrap();
            remote.privacy_accept(socket).await.unwrap()
        };
        let peer = node.routing_peer(&remote.user_id()).unwrap();
        let (client, mut server) =
            tokio::join!(node.privacy_sync_dial(peer.addr, &peer.public), accept());
        let mut client = client.unwrap();
        let store = remote.serve_sync_store(server.peer_identity());
        let local = node.sync_store(client.peer_identity());
        let (round, served) = tokio::join!(
            super::super::session::request_round(
                &mut client,
                &local,
                ConversationId::new([33; 32])
            ),
            super::super::session::serve_one(&mut server, &store)
        );
        round.unwrap();
        served.unwrap();
        node.recycle_sync_channel(client);
        let responder = async {
            server.recv().await.unwrap();
            if matches!(case, ProbeCase::AfterReply) {
                server
                    .send(&[b"MRP1".as_slice(), group.as_bytes()].concat())
                    .await
                    .unwrap();
                server.recv().await.unwrap();
                return;
            }
            drop(server);
            let mut fresh = accept().await;
            fresh.recv().await.unwrap();
            if matches!(case, ProbeCase::Recover) {
                fresh
                    .send(&[b"MRL1".as_slice(), group.as_bytes()].concat())
                    .await
                    .unwrap();
            }
        };
        let (result, ()) = tokio::time::timeout(Duration::from_secs(5), async {
            tokio::join!(
                node.pull_channel_from_members(group, 0, false, None),
                responder
            )
        })
        .await
        .expect("the peer must not wait for an extra connection");
        if matches!(case, ProbeCase::Recover) {
            assert!(result.is_none());
        } else {
            assert!(matches!(result, Some(ChannelRetry::Members(..))));
        }
    }

    #[test]
    fn group_recovery_pressure_deadline_survives_unrelated_failure_backoff() {
        let mut retries = recovery_retries();
        let now = Instant::now();
        let key = (ConversationId::new([1; 32]), [2; 32], [3; 32]);
        let route = (vec![], 1, 2);
        let slow = Some(CHANNEL_RECOVERY_MAX_INTERVAL);
        retries.pause_for_capacity(key, route.clone(), now);
        let later = now + Duration::from_secs(1);
        retries.pause_for_capacity(key, route.clone(), later);
        assert_eq!(
            retries.bound_failure_delay(slow, later),
            Some(Duration::from_secs(2))
        );
        assert_eq!(retries.bound_failure_delay(slow, later), slow);
        let next = now + CHANNEL_RECOVERY_INTERVAL;
        retries.pause_for_capacity(key, route.clone(), next);
        assert_eq!(
            retries.bound_failure_delay(slow, next),
            Some(CHANNEL_RECOVERY_INTERVAL * 2)
        );
        assert!(!retries.members.previously_failed(&key, &route));
        retries.pause_for_capacity(key, (vec![], 2, 2), next);
        assert_eq!(retries.bound_failure_delay(None, next), None);
        assert_eq!(retries.bound_failure_delay(slow, next), slow);
    }

    #[tokio::test]
    async fn group_recovery_local_pressure_defers_repeat_wakes_without_losing_route_change() {
        group_recovery_deferral(false).await;
    }

    #[test]
    fn group_recovery_finish_diagnostics_keep_counts_across_bursts_without_sliding() {
        let mut retries = recovery_retries();
        let now = Instant::now();
        let key = (ConversationId::new([1; 32]), [2; 32], [3; 32]);
        let route = (vec![], 1, 2);
        assert!(!retries.members.previously_failed(&key, &route));
        retries.members.finished(key, route.clone(), false, now);
        assert!(retries.members.previously_failed(&key, &route));
        assert!(!retries.members.previously_failed(&key, &(vec![], 2, 2)));
        assert_eq!(
            retries
                .finish
                .observe(now, false, false, false)
                .unwrap()
                .eof,
            1
        );
        for sec in 1..60 {
            assert!(
                retries
                    .finish
                    .observe(now + Duration::from_secs(sec), sec == 1, true, sec == 2)
                    .is_none()
            );
        }
        assert_eq!(
            retries
                .finish
                .observe(now + Duration::from_secs(60), false, false, false),
            Some(FinishCounts {
                eof: 60,
                reused: 1,
                after_failure: 59,
                with_reception: 1
            })
        );
        assert_eq!(retries.finish.pending, FinishCounts::default());
        retries.members.forget(&key);
        assert!(!retries.members.previously_failed(&key, &route));
    }

    #[tokio::test]
    async fn group_recovery_whole_attempt_timeout_defers_repeat_wakes_until_route_change() {
        group_recovery_deferral(true).await;
    }

    async fn group_recovery_deferral(stall_probe: bool) {
        let dir = tempfile::tempdir().unwrap();
        let remote_dir = tempfile::tempdir().unwrap();
        let node = control_retry_node(dir.path());
        let remote = control_retry_node(remote_dir.path());
        let group = node
            .create_channel("retry", vec![remote.identity.public()])
            .await
            .unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let proof = Announce::new_with_account(
            &remote.identity,
            &remote.account,
            "peer",
            listener.local_addr().unwrap().port(),
        );
        node.roster
            .lock()
            .unwrap()
            .update(&proof, Ipv4Addr::LOCALHOST.into(), &node.user_id());
        if stall_probe {
            // Start the real encrypted exchange before moving the runtime clock.
            // Keep the responder alive until the requester retires the socket.
            let stalled = async {
                let (stream, _) = listener.accept().await.unwrap();
                let mut channel = remote.privacy_accept(stream).await.unwrap();
                channel.recv().await.unwrap();
                tokio::time::pause();
                tokio::time::advance(CHANNEL_RECOVERY_PEER_TIMEOUT + Duration::from_secs(1)).await;
                tokio::time::resume();
                assert!(channel.recv().await.is_err());
            };
            let (retry, ()) = tokio::time::timeout(Duration::from_secs(30), async {
                tokio::join!(
                    node.pull_channel_from_members(group, 0, false, None),
                    stalled
                )
            })
            .await
            .expect("a timed-out peer must release its connection");
            assert!(matches!(retry, Some(ChannelRetry::Members(..))));
        } else {
            let mut held = Vec::new();
            while let Some(permits) = node.sessions.try_outbound() {
                held.push(permits);
            }
            assert!(matches!(
                node.pull_channel_from_members(group, 0, false, None).await,
                Some(ChannelRetry::Members(..))
            ));
            drop(held);
        }
        let delay = node
            .channel_recovery_retries
            .lock()
            .unwrap()
            .bound_failure_delay(Some(CHANNEL_RECOVERY_MAX_INTERVAL), Instant::now())
            .unwrap();
        if stall_probe {
            assert_eq!(delay, CHANNEL_RECOVERY_MAX_INTERVAL);
        } else {
            assert!(delay <= CHANNEL_RECOVERY_INTERVAL);
            assert!(
                node.roster
                    .lock()
                    .unwrap()
                    .update_relayed(&proof, "127.0.0.2:23000".parse().unwrap(), &node.user_id())
                    .accepted()
            );
        }
        tokio::select! {
            biased;
            accepted = listener.accept() => panic!("duplicate dial after deferral: {accepted:?}"),
            result = node.pull_channel_from_members(group, 1, true, None) => assert!(matches!(result, Some(ChannelRetry::Members(..)))),
        }
        node.network_changes
            .send_modify(|generation| *generation += 1);
        tokio::time::timeout(Duration::from_secs(3), async {
            tokio::join!(
                node.pull_channel_from_members(group, 2, true, None),
                async {
                    let (stream, _) = listener.accept().await.unwrap();
                    drop(remote.privacy_accept(stream).await.unwrap());
                }
            );
        })
        .await
        .expect("a changed network must bypass local deferral");
    }

    #[test]
    fn group_recovery_continuations_merge_without_narrowing_a_fresh_wake() {
        let group = ConversationId::new([1; 32]);
        let peers: Vec<_> = (0..=CHANNEL_RECOVERY_PEERS_PER_TICK)
            .map(|_| DeviceIdentity::generate().public())
            .collect();
        let mut queue = PendingRecovery::default();
        let mut last = None;
        for i in [0, 1, 0] {
            queue.enqueue(group, Some(peers[i].clone()));
        }
        assert_eq!(queue.take(&mut last)[0].2.members(), Some(&peers[..2]));
        for broad_first in [true, false] {
            if broad_first {
                queue.enqueue(group, None);
            }
            queue.enqueue(group, Some(peers[0].clone()));
            if !broad_first {
                queue.enqueue(group, None);
            }
            assert!(queue.take(&mut last)[0].2.members().is_none());
        }
        for peer in peers {
            queue.enqueue(group, Some(peer));
        }
        assert!(queue.take(&mut last)[0].2.members().is_none());
        assert!(queue.continuations.is_empty());
        let peer = DeviceIdentity::generate().public();
        for i in 0..4097u64 {
            let mut id = [0; 32];
            id[..8].copy_from_slice(&i.to_le_bytes());
            queue.enqueue(ConversationId::new(id), Some(peer.clone()));
        }
        assert_eq!(queue.groups.len(), 4096);
        assert_eq!(queue.continuations.len(), 256);
        queue.enqueue(ConversationId::new([0; 32]), None);
        assert_eq!(queue.continuations.len(), 255);
    }

    #[tokio::test(start_paused = true)]
    async fn group_recovery_continuation_paces_only_remote_preparation() {
        let now = tokio::time::Instant::now().into_std();
        let due = now + CHANNEL_REMOTE_PREPARATION_DELAY;
        let peer = DeviceIdentity::generate().public();
        let mut queue = PendingRecovery::default();
        let mut last = None;
        for i in 0..CHANNEL_RECOVERY_WAKE_BATCH {
            queue.enqueue_at(
                ConversationId::new([i as u8; 32]),
                Some(peer.clone()),
                Some(due),
            );
        }
        assert_eq!(queue.next_wake(false, None, now), (Some(due), true));
        let retry = now + Duration::from_millis(40);
        assert_eq!(
            queue.next_wake(false, Some(retry), now),
            (Some(retry), false)
        );
        assert_eq!(queue.next_wake(false, Some(due), now), (Some(due), false));
        assert_eq!(queue.next_wake(true, None, now), (Some(now), true));

        // Delayed low IDs cannot fill a batch or consume a rotation.
        let other = ConversationId::new([99; 32]);
        queue.enqueue(other, None);
        assert_eq!(queue.next_wake(false, None, now), (Some(now), true));
        let batch = queue.take(&mut last);
        assert_eq!(batch.len(), 1);
        assert_eq!(batch[0].0, other);
        tokio::time::advance(Duration::from_millis(499)).await;
        assert!(queue.take(&mut last).is_empty());
        assert_eq!(last, Some((other, 0)));
        tokio::time::advance(Duration::from_millis(1)).await;
        assert_eq!(queue.take(&mut last).len(), CHANNEL_RECOVERY_WAKE_BATCH);
        assert_eq!(queue.next_wake(false, None, due), (None, false));

        for delayed_first in [true, false] {
            if delayed_first {
                queue.enqueue_at(
                    other,
                    Some(peer.clone()),
                    Some(due + Duration::from_secs(1)),
                );
            }
            queue.enqueue_route(other, peer.clone());
            if !delayed_first {
                queue.enqueue_at(
                    other,
                    Some(peer.clone()),
                    Some(due + Duration::from_secs(1)),
                );
            }
            assert!(queue.take(&mut last)[0].3);
        }
    }

    #[tokio::test]
    async fn group_recovery_continuation_drains_batches_without_local_invalidation() {
        use futures_util::FutureExt;
        let dir = tempfile::tempdir().unwrap();
        let node = control_retry_node(dir.path());
        // Consume Node::open's startup wake as the outer recovery loop would.
        assert!(
            node.channel_recovery_notify
                .notified()
                .now_or_never()
                .is_some()
        );
        let peer = DeviceIdentity::generate().public();
        let group = ConversationId::new([0; 32]);
        let mut last = None;
        let remote = async {
            for i in 0..=CHANNEL_RECOVERY_WAKE_BATCH {
                node.enqueue_channel_recovery(
                    ConversationId::new([i as u8; 32]),
                    Some(peer.clone()),
                );
            }
            tokio::task::yield_now().await;
            LocalRecoveryWork::default()
        };
        tokio::pin!(remote);
        let work = node.complete_channel_recovery_turn(remote.as_mut()).await;
        let next = |work: LocalRecoveryWork| {
            let now = Instant::now();
            node.channel_recovery_pending
                .lock()
                .unwrap()
                .next_wake(work.more, None, now)
                == (Some(now), true)
        };
        assert!(next(work));
        assert!(
            node.channel_recovery_notify
                .notified()
                .now_or_never()
                .is_none()
        );
        for (expected, more) in [(CHANNEL_RECOVERY_WAKE_BATCH, true), (1, false)] {
            let batch = node
                .channel_recovery_pending
                .lock()
                .unwrap()
                .take(&mut last);
            assert_eq!(batch.len(), expected);
            assert!(
                batch
                    .iter()
                    .all(|(_, _, scope, _)| scope.members() == Some(std::slice::from_ref(&peer)))
            );
            let remote = std::future::ready(LocalRecoveryWork::default());
            tokio::pin!(remote);
            assert_eq!(
                next(node.complete_channel_recovery_turn(remote.as_mut()).await),
                more
            );
            assert!(
                node.channel_recovery_notify
                    .notified()
                    .now_or_never()
                    .is_none()
            );
        }
        node.enqueue_channel_recovery(group, Some(peer.clone()));
        node.schedule_channel_recovery(group);
        assert!(
            node.channel_recovery_notify
                .notified()
                .now_or_never()
                .is_some()
        );
        assert!(
            node.channel_recovery_pending
                .lock()
                .unwrap()
                .take(&mut last)[0]
                .2
                .members()
                .is_none()
        );
    }

    #[tokio::test]
    async fn group_recovery_continuation_skips_both_local_scans_until_fresh_input() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let dir = tempfile::tempdir().unwrap();
        let remote_dir = tempfile::tempdir().unwrap();
        let node = control_retry_node(dir.path());
        let remote = control_retry_node(remote_dir.path());
        let group = node
            .create_channel("paging", vec![remote.identity.public()])
            .await
            .unwrap();
        node.channel_recovery_pending.lock().unwrap().clear();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        node.roster.lock().unwrap().update(
            &Announce::new(
                &remote.identity,
                "peer",
                listener.local_addr().unwrap().port(),
            ),
            Ipv4Addr::LOCALHOST.into(),
            &node.user_id(),
        );
        let scans = Arc::new(AtomicUsize::new(0));
        *node.account_client_test_hook.lock().unwrap() = Some(Arc::new({
            let scans = scans.clone();
            move |_, phase| {
                if phase.starts_with("channel_recovery_local_begin ")
                    || phase == "channel_recovery_reception_begin"
                {
                    scans.fetch_add(1, Ordering::Relaxed);
                }
            }
        }));
        let responder = async {
            let (socket, _) = listener.accept().await.unwrap();
            let mut server = remote.privacy_accept(socket).await.unwrap();
            for _ in 0..3 * CHANNEL_FANOUT_PEER_TURNS {
                server.recv().await.unwrap();
                server
                    .send(&[b"MRP1".as_slice(), group.as_bytes()].concat())
                    .await
                    .unwrap();
            }
        };
        let client = async {
            assert!(
                node.pull_channel_from_members(group, 0, false, None)
                    .await
                    .is_none()
            );
            assert_eq!(scans.load(Ordering::Relaxed), 1);
            let (_, cycle, scope, _) = node
                .channel_recovery_pending
                .lock()
                .unwrap()
                .take(&mut None)
                .pop()
                .unwrap();
            assert_eq!(scope.members(), Some([remote.identity.public()].as_slice()));
            let before = tokio::time::Instant::now().into_std();
            assert!(
                node.pull_channel_from_members(group, cycle, false, Some(&scope))
                    .await
                    .is_none()
            );
            // Eight real preparation replies have now used two full batches.
            // Subsequent polling waits on the owner, and a fresh group wake
            // below must still bypass the delay.
            let (next, continuation) = node
                .channel_recovery_pending
                .lock()
                .unwrap()
                .next_wake(false, None, before);
            assert!(continuation);
            let next = next.unwrap();
            assert!(next >= before + CHANNEL_REMOTE_PREPARATION_DELAY);
            assert!(
                next <= tokio::time::Instant::now().into_std() + CHANNEL_REMOTE_PREPARATION_DELAY
            );
            tokio::time::sleep_until(next.into()).await;
            let (_, cycle, scope, _) = node
                .channel_recovery_pending
                .lock()
                .unwrap()
                .take(&mut None)
                .pop()
                .unwrap();
            let before = tokio::time::Instant::now().into_std();
            assert!(
                node.pull_channel_from_members(group, cycle, false, Some(&scope))
                    .await
                    .is_none()
            );
            // All four responses after the short wait still say preparing.
            let (next, continuation) = node
                .channel_recovery_pending
                .lock()
                .unwrap()
                .next_wake(false, None, before);
            assert!(continuation);
            assert!(
                next.unwrap() >= before + CHANNEL_RECOVERY_INTERVAL,
                "repeated remote preparation stayed on the fast retry"
            );
            assert_eq!(scans.load(Ordering::Relaxed), 1);
        };
        tokio::time::timeout(Duration::from_secs(5), async {
            tokio::join!(client, responder)
        })
        .await
        .unwrap();
        node.schedule_channel_recovery(group);
        *node.roster.lock().unwrap() = Default::default();
        let (_, cycle, scope, _) = node
            .channel_recovery_pending
            .lock()
            .unwrap()
            .take(&mut None)
            .pop()
            .unwrap();
        assert!(scope.members().is_none());
        node.pull_channel_from_members(group, cycle, false, Some(&scope))
            .await;
        assert_eq!(
            scans.load(Ordering::Relaxed),
            2,
            "fresh offline work still runs"
        );
    }

    #[tokio::test]
    async fn group_recovery_continuation_dials_only_the_unfinished_member() {
        let dir = tempfile::tempdir().unwrap();
        let node = control_retry_node(dir.path());
        let first = DeviceIdentity::generate();
        let second = DeviceIdentity::generate();
        let group = node
            .create_channel("mixed", vec![first.public(), second.public()])
            .await
            .unwrap();
        node.channel_recovery_pending.lock().unwrap().clear();
        let quiet = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let unfinished = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        for (device, listener) in [(&first, &quiet), (&second, &unfinished)] {
            let addr = listener.local_addr().unwrap();
            let proof = Announce::new(device, "member", addr.port());
            node.roster
                .lock()
                .unwrap()
                .update(&proof, addr.ip(), &node.user_id());
        }
        node.enqueue_channel_recovery(group, Some(second.public()));
        let (id, cycle, scope, _) = node
            .channel_recovery_pending
            .lock()
            .unwrap()
            .take(&mut None)
            .pop()
            .unwrap();
        let server = async {
            let (socket, _) = unfinished.accept().await.unwrap();
            drop(socket);
        };
        let (_, retry) = tokio::time::timeout(Duration::from_secs(5), async {
            tokio::join!(
                server,
                node.pull_channel_from_members(id, cycle, false, Some(&scope))
            )
        })
        .await
        .unwrap();
        assert_eq!(
            retry.as_ref().and_then(ChannelRetry::members),
            Some([second.public()].as_slice())
        );
        assert!(
            tokio::time::timeout(Duration::from_millis(30), quiet.accept())
                .await
                .is_err()
        );
        node.schedule_channel_recovery(group);
        let (_, _, scope, _) = node
            .channel_recovery_pending
            .lock()
            .unwrap()
            .take(&mut None)
            .pop()
            .unwrap();
        assert!(scope.members().is_none());
        tokio::select! {
            _ = node.pull_channel_from_members(group, cycle, false, Some(&scope)) => panic!("fresh wake skipped healthy member"),
            result = quiet.accept() => { result.unwrap(); }
            _ = tokio::time::sleep(Duration::from_secs(3)) => panic!("fresh wake stalled"),
        }
    }

    #[tokio::test]
    async fn group_recovery_waits_for_live_members_before_arming_retries() {
        let dir = tempfile::tempdir().unwrap();
        let node = control_retry_node(dir.path());
        let peer = DeviceIdentity::generate();
        let group = node
            .create_channel("presence", vec![peer.public()])
            .await
            .unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let proof = Announce::new_with_account(
            &peer,
            &crate::identity::account::Account::generate(),
            "peer",
            addr.port(),
        );
        node.observe_directory_for_test(&proof);
        node.roster.lock().unwrap().set_directory_expiry(
            &proof.user_id,
            "127.0.0.1:9".parse().unwrap(),
            Instant::now(),
            1,
        );
        assert!(
            node.pull_channel_from_members(group, 0, true, None)
                .await
                .is_none()
        );
        node.roster
            .lock()
            .unwrap()
            .update(&proof, addr.ip(), &node.user_id());
        tokio::select! {
            _ = node.pull_channel_from_members(group, 1, true, None) => panic!("live peer skipped"),
            result = listener.accept() => { result.unwrap(); }
            _ = tokio::time::sleep(Duration::from_secs(3)) => panic!("rediscovery did not resume recovery"),
        }
    }

    #[tokio::test]
    async fn group_recovery_closed_exchange_paces_repeat_wakes_and_allows_reconnect() {
        let dir = tempfile::tempdir().unwrap();
        let remote_dir = tempfile::tempdir().unwrap();
        let node = control_retry_node(dir.path());
        let remote = control_retry_node(remote_dir.path());
        let group = node
            .create_channel("retry", vec![remote.identity.public()])
            .await
            .unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        node.roster.lock().unwrap().update(
            &Announce::new(
                &remote.identity,
                "peer",
                listener.local_addr().unwrap().port(),
            ),
            Ipv4Addr::LOCALHOST.into(),
            &node.user_id(),
        );
        let close_exchange = || async {
            let (socket, _) = tokio::time::timeout(Duration::from_secs(3), listener.accept())
                .await
                .expect("expected a recovery connection")
                .unwrap();
            drop(remote.privacy_accept(socket).await.unwrap());
        };
        let (failed, ()) = tokio::join!(
            node.pull_channel_from_members(group, 0, false, None),
            close_exchange()
        );
        assert!(
            matches!(failed, Some(ChannelRetry::Members(ref members, None)) if members == &[remote.identity.public()])
        );
        tokio::select! {
            accepted = listener.accept() => panic!("early duplicate dial: {accepted:?}"),
            failed = node.pull_channel_from_members(group, 1, true, None) => {
                let skipped = failed.unwrap();
                assert_eq!(skipped.members(), Some(&[remote.identity.public()][..]));
                let mut sweep = RecoverySweep::default();
                sweep.observe(&skipped);
                let mut backoff = ChannelRecoveryBackoff::default();
                let now = Instant::now();
                let delay = sweep.delay(&mut backoff, 0, now);
                assert!(delay <= CHANNEL_RECOVERY_INTERVAL + Duration::from_millis(250));
                assert_eq!(backoff.idle_rounds, 0);
                assert_eq!(sweep.delay(&mut backoff, 0, now + delay), Duration::ZERO);
                sweep.observe(&ChannelRetry::Group);
                assert_eq!(sweep.delay(&mut backoff, 0, now), CHANNEL_RECOVERY_INTERVAL);
                assert_eq!(backoff.idle_rounds, 1);
            }
        }
        node.network_changes.send_modify(|revision| *revision += 1);
        tokio::time::timeout(Duration::from_secs(3), async {
            tokio::join!(
                node.pull_channel_from_members(group, 2, false, None),
                close_exchange()
            );
        })
        .await
        .expect("a new network must bypass the old failure");
    }

    #[tokio::test]
    async fn targeted_recovery_skips_known_non_sharing_and_unaccepted_peers() {
        use crate::discovery::announce::Announce;
        use crate::eventlog::event::Event;
        use std::net::IpAddr;
        let dir = tempfile::tempdir().unwrap();
        let peer = DeviceIdentity::generate();
        let (dm, _) = tokio::sync::mpsc::unbounded_channel();
        let (messages, _) = tokio::sync::mpsc::unbounded_channel();
        let (file, _) = tokio::sync::mpsc::unbounded_channel();
        let node = Node::open(
            DeviceIdentity::generate(),
            Arc::new(std::sync::Mutex::new(
                crate::discovery::roster::Roster::default(),
            )),
            dm,
            messages,
            file,
            &dir.path().join("node.log"),
            &dir.path().join("sent.log"),
            "pw",
        )
        .unwrap();
        let channel = node
            .create_channel("accepted", vec![peer.public()])
            .await
            .unwrap();
        let invited = node
            .create_channel_invited("pending", vec![peer.public()])
            .await
            .unwrap();
        let (parents, lamport) = node.log.lock().unwrap().prepare(&channel).unwrap();
        let preference = Event::new(
            &peer,
            channel,
            1,
            parents,
            lamport,
            1,
            EventKind::ChannelReplica,
            vec![0],
        );
        node.log.lock().unwrap().append(preference).unwrap();
        node.process_channel(channel);
        crate::node::test_support::settle_group_metadata(&node, channel);
        assert!(!node.channel_replica_enabled(channel, &peer.public().user_id()));
        let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .unwrap();
        node.roster.lock().unwrap().update(
            &Announce::new(&peer, "Peer", listener.local_addr().unwrap().port()),
            IpAddr::V4(Ipv4Addr::LOCALHOST),
            &node.user_id(),
        );
        for id in [channel, invited] {
            tokio::time::timeout(
                Duration::from_millis(200),
                node.pull_channel_from_members(id, 0, false, None),
            )
            .await
            .expect("targeted recovery must skip ineligible sources without dialing");
        }
        assert!(
            tokio::time::timeout(Duration::from_millis(20), listener.accept())
                .await
                .is_err()
        );
        // The lower-frequency control pass must still contact an opted-out peer
        // to discover a later signed re-enable, without needing its push route.
        let probe = tokio::spawn({
            let node = Arc::clone(&node);
            async move {
                node.pull_channel_from_members(channel, 0, true, None).await;
            }
        });
        tokio::time::timeout(Duration::from_secs(1), listener.accept())
            .await
            .expect("fallback must reconcile preferences")
            .unwrap();
        probe.abort();
    }

    #[tokio::test]
    async fn group_info_changes_publish_once_and_messages_stay_quiet() {
        let dir = tempfile::tempdir().unwrap();
        let (dm, _) = tokio::sync::mpsc::unbounded_channel();
        let (messages, _) = tokio::sync::mpsc::unbounded_channel();
        let (file, _) = tokio::sync::mpsc::unbounded_channel();
        let node = Node::open(
            DeviceIdentity::generate(),
            Arc::new(std::sync::Mutex::new(
                crate::discovery::roster::Roster::default(),
            )),
            dm,
            messages,
            file,
            &dir.path().join("node.log"),
            &dir.path().join("sent.log"),
            "pw",
        )
        .unwrap();
        let mut changes = node.subscribe_channel_changes();
        let channel = node.create_channel("original", vec![]).await.unwrap();
        assert_eq!(changes.try_recv().unwrap(), channel);
        node.rename_channel(channel, "renamed").await.unwrap();
        assert_eq!(changes.try_recv().unwrap(), channel);
        node.set_channel_replica_enabled(channel, false)
            .await
            .unwrap();
        assert_eq!(changes.try_recv().unwrap(), channel);
        node.set_channel_replica_enabled(channel, false)
            .await
            .unwrap();
        node.process_channel(channel);
        node.send_channel_message(channel, b"quiet metadata")
            .await
            .unwrap();
        assert!(matches!(
            changes.try_recv(),
            Err(tokio::sync::broadcast::error::TryRecvError::Empty)
        ));
        node.dissolve_channel(channel).await.unwrap();
        assert_eq!(changes.try_recv().unwrap(), channel);
    }

    #[test]
    fn group_recovery_fallback_backs_off_with_bounded_jitter_and_resets() {
        let mut backoff = ChannelRecoveryBackoff::default();
        let first = backoff.next_delay(0);
        assert_eq!(first, CHANNEL_RECOVERY_INTERVAL);
        assert!(backoff.next_delay(0) > first);
        for _ in 0..20 {
            backoff.next_delay(255);
        }
        assert!(backoff.next_delay(255) <= CHANNEL_RECOVERY_MAX_INTERVAL);
        backoff.reset();
        assert_eq!(backoff.next_delay(0), first);
    }

    #[tokio::test]
    async fn channel_commit_authorization_rejects_control_and_message_writes() {
        let dir = tempfile::tempdir().unwrap();
        let (dm, _) = tokio::sync::mpsc::unbounded_channel();
        let (channel_events, _) = tokio::sync::mpsc::unbounded_channel();
        let (file, _) = tokio::sync::mpsc::unbounded_channel();
        let node = Node::open(
            DeviceIdentity::generate(),
            Arc::new(std::sync::Mutex::new(
                crate::discovery::roster::Roster::default(),
            )),
            dm,
            channel_events,
            file,
            &dir.path().join("node.log"),
            &dir.path().join("sent.log"),
            "pw",
        )
        .unwrap();
        let deny = |_: &mut dyn FnMut() -> Result<(), NodeError>| {
            Err(NodeError::Authorization("session replaced".into()))
        };
        assert!(
            node.create_channel_invited_if("denied", vec![], deny)
                .await
                .is_err()
        );
        assert!(node.list_channels().unwrap().is_empty());
        let channel = node.create_channel("original", vec![]).await.unwrap();
        let before = node.log.lock().unwrap().events(&channel).unwrap().len();
        assert!(
            node.rename_channel_if(channel, "denied", deny)
                .await
                .is_err()
        );
        assert!(node.dissolve_channel_if(channel, deny).await.is_err());
        assert!(
            node.set_channel_replica_enabled_if(channel, false, deny)
                .await
                .is_err()
        );
        assert!(
            node.send_channel_message_reply_expiring_if(channel, b"denied", None, None, deny)
                .await
                .is_err()
        );
        assert!(
            node.send_sticker_channel_expiring_if(channel, "wave", b"denied", None, deny)
                .await
                .is_err()
        );
        assert_eq!(
            node.log.lock().unwrap().events(&channel).unwrap().len(),
            before
        );
        assert_eq!(node.list_channels().unwrap()[0].name, "original");
        assert!(!node.list_channels().unwrap()[0].dissolved);
    }

    #[test]
    fn group_reception_recovery_observations_are_bounded() {
        let dir = tempfile::tempdir().unwrap();
        let (dm, _) = tokio::sync::mpsc::unbounded_channel();
        let (channel, _) = tokio::sync::mpsc::unbounded_channel();
        let (file, _) = tokio::sync::mpsc::unbounded_channel();
        let node = Node::open(
            DeviceIdentity::generate(),
            Arc::new(std::sync::Mutex::new(
                crate::discovery::roster::Roster::default(),
            )),
            dm,
            channel,
            file,
            &dir.path().join("node.log"),
            &dir.path().join("sent.log"),
            "pw",
        )
        .unwrap();
        for id in 0..4100u64 {
            let mut bytes = [0; 32];
            bytes[..8].copy_from_slice(&id.to_be_bytes());
            node.record_channel_recovery(ConversationId::new(bytes), "waiting_for_peer", false);
        }
        assert_eq!(node.channel_recovery.lock().unwrap().len(), 4096);
    }

    #[test]
    fn large_channel_limits_and_rotates_initial_targets() {
        let peers: Vec<_> = (0..5)
            .map(|port| PeerRecord {
                public: DeviceIdentity::generate().public(),
                addr: SocketAddr::from((Ipv4Addr::LOCALHOST, 4000 + port)),
                routes: Vec::new(),
                name: String::new(),
                post_office: false,
                account_id: None,
                last_seen: Instant::now(),
            })
            .collect();
        let first = select_channel_targets(peers.clone(), 6, 0, 2);
        let next = select_channel_targets(peers.clone(), 6, 1, 2);
        assert_eq!(first.len(), 2);
        assert_eq!(next.len(), 2);
        assert_ne!(first[0].public, next[0].public);
        assert_eq!(select_channel_targets(peers.clone(), 5, 0, 2).len(), 5);
    }

    #[test]
    fn custody_retry_classes_each_rotate_through_all_competing_peers() {
        for peer_count in 2..=4 {
            let peers: Vec<_> = (0..peer_count)
                .map(|port| PeerRecord {
                    public: DeviceIdentity::generate().public(),
                    addr: SocketAddr::from((Ipv4Addr::LOCALHOST, 4300 + port)),
                    routes: Vec::new(),
                    name: String::new(),
                    post_office: false,
                    account_id: None,
                    last_seen: Instant::now(),
                })
                .collect();
            let mut replication = HashSet::new();
            let mut reports = HashSet::new();
            for cycle in 0..2 * peers.len() {
                let (report_first, peer_cycle) = custody_retry_order(cycle);
                let peer = select_custody_peer(peers.clone(), peer_cycle).unwrap();
                if report_first {
                    reports.insert(peer.public.user_id());
                } else {
                    replication.insert(peer.public.user_id());
                }
            }
            assert_eq!(replication.len(), peers.len());
            assert_eq!(reports.len(), peers.len());
            assert_eq!(replication, reports);
        }
    }

    #[test]
    fn custody_recheck_rotates_confirmed_peers_after_each_message_cycle() {
        let channel = ConversationId::new([9; 32]);
        let key = (1, EventId::new([7; 32]));
        let mut after = HashMap::new();
        let mut cycles = HashMap::new();
        let peers: Vec<_> = (0..2)
            .map(|port| PeerRecord {
                public: DeviceIdentity::generate().public(),
                addr: SocketAddr::from((Ipv4Addr::LOCALHOST, 4100 + port)),
                routes: Vec::new(),
                name: String::new(),
                post_office: false,
                account_id: None,
                last_seen: Instant::now(),
            })
            .collect();
        let first_cycle = advance_custody_cursor(channel, key, &mut after, &mut cycles);
        let second_cycle = advance_custody_cursor(channel, key, &mut after, &mut cycles);
        let first = select_custody_peer(peers.clone(), first_cycle).unwrap();
        let second = select_custody_peer(peers, second_cycle).unwrap();
        assert_eq!(first_cycle, 0);
        assert_eq!(second_cycle, 1);
        assert_ne!(first.public, second.public);
    }

    #[test]
    fn custody_retry_rotates_after_a_failed_first_candidate() {
        let channel = ConversationId::new([8; 32]);
        let last_in_batch = (2, EventId::new([8; 32]));
        let mut after = HashMap::new();
        let mut cycles = HashMap::new();
        let peers: Vec<_> = (0..2)
            .map(|port| PeerRecord {
                public: DeviceIdentity::generate().public(),
                addr: SocketAddr::from((Ipv4Addr::LOCALHOST, 4200 + port)),
                routes: Vec::new(),
                name: String::new(),
                post_office: false,
                account_id: None,
                last_seen: Instant::now(),
            })
            .collect();
        let first = select_custody_peer(
            peers.clone(),
            advance_custody_cursor(channel, last_in_batch, &mut after, &mut cycles),
        )
        .unwrap();
        let second = select_custody_peer(
            peers,
            advance_custody_cursor(channel, last_in_batch, &mut after, &mut cycles),
        )
        .unwrap();
        assert_ne!(first.public, second.public);
    }

    #[test]
    fn failed_retry_does_not_starve_a_later_message_in_the_same_batch() {
        let channel = ConversationId::new([6; 32]);
        let first = (1, EventId::new([1; 32]));
        let later = (2, EventId::new([2; 32]));
        let mut after = HashMap::new();
        let mut cycles = HashMap::new();

        // The first attempt fails and this tick stops. Only the examined key
        // should be committed; the next tick must start at the later message.
        let mut first_tick = [first, later].into_iter();
        assert_eq!(
            next_custody_retry_key(&mut first_tick, channel, &mut after, &mut cycles),
            Some((first.1, 0))
        );
        assert_eq!(after.get(&channel), Some(&first));
        let mut next_tick = [later, first].into_iter();
        assert_eq!(
            next_custody_retry_key(&mut next_tick, channel, &mut after, &mut cycles),
            Some((later.1, 0))
        );
        assert_eq!(after.get(&channel), Some(&later));
    }
}
