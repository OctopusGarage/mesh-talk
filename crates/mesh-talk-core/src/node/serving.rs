//! Outbound delivery (direct + post-office replication) and the inbound serve loop. Split out of node.rs (one `impl Node` block per domain).

use super::*;
use crate::discovery::roster::PeerRecord;
use crate::eventlog::LogError;
use crate::eventlog::event::{Author, ConversationId, Event, EventId, EventKind};
use crate::node::conversation::account_conversation_id;
use crate::node::session::{
    Served, SessionError, request_legacy_turn_paged, request_range_round_paged, serve_inbound_frame,
};
use crate::transport::SecureChannel;
use std::sync::Arc;
use std::time::Duration;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Semaphore;

mod mailbox_watch;
mod progressive;
pub(super) use progressive::THUMBNAIL;

fn remember_drain_cursor(
    cursors: &mut std::collections::HashMap<String, usize>,
    relay: &str,
    next: usize,
) {
    if cursors.len() >= 256
        && !cursors.contains_key(relay)
        && let Some(key) = cursors.keys().next().cloned()
    {
        cursors.remove(&key);
    }
    cursors.insert(relay.to_owned(), next);
}

type ChunkClaims = std::sync::Mutex<std::collections::HashSet<(Author, u32)>>;
type PendingChunks = std::sync::Mutex<
    std::collections::BTreeMap<
        (u32, [u8; 32]),
        (
            crate::identity::device::PublicIdentity,
            crate::eventlog::Event,
        ),
    >,
>;

#[derive(Default)]
struct ChunkRound {
    claims: ChunkClaims,
    pending: PendingChunks,
}

pub(super) const DOWNLOAD_SLOTS: usize = 2;
const DOWNLOAD_BULK_RESUME_GRACE: Duration = Duration::from_secs(3);

// Per-source pacing is advisory. Only background work consults it, after
// selecting live authorized peers. Neither a bitmap nor a grant is retained.
type RepairKey = (ConversationId, [u8; 32]);
pub(super) type FileSourceRetries = super::delivery_retry::RetrySchedule<RepairKey, RepairSource>;

// A wake can preempt any queue turn, but only the changed file earns a
// fresh source attempt. Keep no offers, grants or chunk maps in the watch.
#[derive(Default)]
pub(super) struct FileDownloadDemand {
    pub(super) generation: u64,
    floor: u64,
    recent: std::collections::VecDeque<(ConversationId, u64)>,
}

impl FileDownloadDemand {
    const CAPACITY: usize = 256;

    fn note(&mut self, file: ConversationId) {
        self.generation = self.generation.wrapping_add(1);
        if let Some(index) = self.recent.iter().position(|(id, _)| *id == file) {
            self.recent.remove(index);
        } else if self.recent.len() == Self::CAPACITY {
            // An evicted signal must not resurrect a wait from before that
            // signal. Files outside the retained set may conservatively retry.
            self.floor = self.recent.pop_front().expect("full demand history").1;
        }
        self.recent.push_back((file, self.generation));
    }

    fn for_pass(&self, file: ConversationId, started: u64) -> u64 {
        // Never let a late reply consume demand that raced queue selection.
        self.recent
            .iter()
            .rev()
            .find(|(id, _)| *id == file)
            .map_or(self.floor, |(_, stamp)| *stamp)
            .min(started)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct RepairEpoch {
    demand: u64,
    network: u64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct RepairInput {
    epoch: RepairEpoch,
    author: Author,
    retained: u32,
    cached_media: bool,
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct RepairSource {
    input: RepairInput,
    revision: i64,
    exchange_key: [u8; 32],
    account: Option<String>,
    route: RepairRoute,
}

#[derive(Clone, PartialEq, Eq)]
struct RepairRoute {
    listeners: Vec<std::net::SocketAddr>,
    available: bool,
    recovered: Option<std::time::Instant>,
}

impl RepairRoute {
    fn capture(
        peer: &PeerRecord,
        recovered: Option<std::time::Instant>,
        now: std::time::Instant,
    ) -> Self {
        Self {
            listeners: crate::discovery::roster::participant_addresses(
                &peer.scheduling_endpoints(),
            ),
            available: peer.scheduling_deadline(now).is_some(),
            recovered,
        }
    }
}

struct EmptyFileSource {
    key: RepairKey,
    authenticated: Option<RepairRoute>,
}

struct RepairAttempt {
    key: RepairKey,
    source: RepairSource,
    delay: Duration,
    confirmed_empty: bool,
}

impl RepairAttempt {
    fn record_result(
        self,
        retries: &mut FileSourceRetries,
        retained: u32,
        cached: bool,
        now: std::time::Instant,
    ) {
        let input = self.source.input;
        if retained != input.retained {
            return;
        }
        if input.cached_media {
            if cached || self.confirmed_empty {
                retries.settled(self.key, self.source, self.delay, now);
            }
        } else if self.confirmed_empty {
            // Independent queue wakes can outpace the worker's own backoff.
            // Grow only this source's local pause, with no peer failure credit.
            retries.pause_ready(self.key, self.source, self.delay, now);
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum SignedPull {
    Advanced,
    EmptyWindow,
    Unchanged,
}

struct DownloadJob {
    work: super::filebook::FileDownload,
    manifest: Result<Option<crate::file::AnyManifest>, LogError>,
    short: bool,
    wait_for_previous_receive: bool,
}

impl DownloadJob {
    fn new(
        book: &super::filebook::indexed::IndexedFileBook,
        work: super::filebook::FileDownload,
    ) -> Self {
        let manifest = book.manifest(work.file);
        let small_file_bytes =
            (crate::file::CHUNK_SIZE * crate::eventlog::repository::STAGING_BATCH) as u64;
        let short = manifest.as_ref().is_ok_and(|manifest| {
            manifest
                .as_ref()
                .is_some_and(|file| file.size() <= small_file_bytes)
        });
        Self {
            work,
            manifest,
            short,
            wait_for_previous_receive: false,
        }
    }
}

struct ActiveDownload {
    work: super::filebook::FileDownload,
    short: bool,
    abort: futures_util::future::AbortHandle,
}

struct EncryptedDownload {
    work: super::filebook::FileDownload,
    offer: EventId,
    source: crate::identity::device::PublicIdentity,
    short_custody: bool,
    admission: super::session_pool::AuthenticationAdmission,
    repair: Option<(RepairEpoch, bool)>,
}

const SIGNED_PULL_AVAILABILITY_LIMIT: u32 = 32;
const SIGNED_PULL_WINDOWS_PER_TURN: usize = 4;
const SIGNED_PULL_MULTI_SOURCE_WINDOW: u32 = 4;

const RECOVERY_SOURCE_LIMIT: usize = 3;

/// Scheduling evidence for a route-triggered pass only. This says nothing
/// about whether a transfer completed or a peer is authorized.
#[derive(Default, Debug, PartialEq, Eq)]
pub(super) enum FilePullCoverage {
    AllCandidates,
    #[default]
    Partial,
}

#[derive(Default)]
struct AttachmentPullStatus {
    complete: bool,
    notify: bool,
    coverage: FilePullCoverage,
}

struct ChunkClaim<'a> {
    _flight: Option<super::content_flights::Flight<'a>>,
    claims: &'a ChunkClaims,
    key: (Author, u32),
}

impl Drop for ChunkClaim<'_> {
    fn drop(&mut self) {
        self.claims
            .lock()
            .expect("chunk claims lock")
            .remove(&self.key);
    }
}

/// Per-connection round ceiling for an inbound serve loop (matches the requester-side
/// `MAX_SYNC_ROUNDS`); a real reconciliation converges far below this.
const MAX_SERVE_ROUNDS: usize = 10_000;
/// Drop an inbound connection that sends nothing for this long.
const SERVE_IDLE_TIMEOUT: Duration = Duration::from_secs(30);
/// Leave one shared TCP slot available to outbound progress. Excess inbound
/// streams wait in the OS queue; the Node's shared pool also counts handshakes.
pub(super) const MAX_CONCURRENT_CONNS: usize = super::session_pool::INBOUND_CAPACITY;

/// Accepted payloads outlive a failed or cancelled connection future. The
/// connection owns one admission through actual blocking cleanup; Drop never
/// performs reception callbacks or SQL while unwinding.
pub(in crate::node) struct SyncReceptionScope<'a, 'node> {
    node: Arc<Node>,
    store: &'a std::sync::Mutex<super::privacy_sync::GuardedSyncStore<'node>>,
    permit: Option<super::runtime_work::WorkPermit>,
    capacity: Option<Arc<tokio::sync::OwnedSemaphorePermit>>,
    transport_capacity: Vec<Arc<tokio::sync::OwnedSemaphorePermit>>,
    runtime: tokio::runtime::Handle,
    arrival: super::reception_effects::ArrivalKind,
}

impl SyncReceptionScope<'_, '_> {
    pub(in crate::node) fn dispatch(&self) -> bool {
        self.node
            .dispatch_received_sync_work_with_arrival(self.store, self.arrival)
    }
}

impl Drop for SyncReceptionScope<'_, '_> {
    fn drop(&mut self) {
        let conversations = match self.store.lock() {
            Ok(mut store) => store.take_received_conversations(),
            Err(_) => return,
        };
        if conversations.is_empty() {
            return;
        }
        let Some(permit) = self.permit.take() else {
            return;
        };
        let node = self.node.clone();
        let capacity = self.capacity.take();
        let transport_capacity = std::mem::take(&mut self.transport_capacity);
        let arrival = self.arrival;
        // WorkPermit keeps the captured Node and SQL work inside retirement's
        // drain even though cancellation has destroyed the awaiting connection.
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _runtime = self.runtime.enter();
            drop(permit.spawn_blocking(move || {
                // Releasing the socket does not release SQL cleanup capacity.
                let _capacity = capacity;
                let _transport_capacity = transport_capacity;
                node.dispatch_received_conversations(conversations, arrival);
            }));
        }));
    }
}

/// Retry scheduling retains a conversation and deadline, never plaintext or
/// receiver keys. The durable pending row is the complete retry authority.
#[derive(Default)]
pub(in crate::node) struct PendingChannelPlaintext {
    // Explicit pause used by the owning delivery retry boundary. Per-channel
    // failures below never stop other current channels from progressing.
    pub(in crate::node) retry_at: Option<std::time::Instant>,
    lanes: std::collections::HashMap<ConversationId, ChannelPlaintextRetry>,
    cursor: Option<ConversationId>,
    owner_cursor: Option<ConversationId>,
    owner_upper: Option<ConversationId>,
    owner_active: bool,
    owner_complete: bool,
    pub(super) owner_resweep: bool,
}
#[derive(Default)]
struct ChannelPlaintextRetry {
    retry_at: Option<std::time::Instant>,
    delay_ms: u64,
    continuation: Option<super::reception_effects::ArrivalKind>,
    // The durable batch can mix silent startup repairs with new arrivals. Keep
    // legacy terminal visibility until that same batch is committed complete;
    // its last source row may be old or physically retired in the meantime.
    legacy_batch_visible: bool,
}

impl ChannelPlaintextRetry {
    /// A source revision change resumes the same bounded work; it is not a
    /// persistence failure and must not inherit exponential storage backoff.
    fn record_failure(&mut self, error: &NodeError, now: std::time::Instant) -> bool {
        if matches!(error, NodeError::Log(LogError::StaleCursor)) {
            return false;
        }
        if matches!(
            error,
            NodeError::Log(LogError::Io(_) | LogError::Database(_) | LogError::Storage(_))
        ) && let Some(arrival) = &mut self.continuation
        {
            *arrival = super::reception_effects::ArrivalKind::CatchUp;
        }
        let delay = self.delay_ms.max(1000);
        self.retry_at = Some(now + Duration::from_millis(delay));
        self.delay_ms = (delay * 2).min(30_000);
        true
    }
}

const POST_OFFICE_DRAIN_INTERVAL: Duration = Duration::from_secs(3);
const MAX_DRAIN_DUE_ENTRIES: usize = 256;
// Work identity only. Physical sessions remain keyed by their exact dial endpoint.
#[derive(Debug, Clone, PartialEq, Eq)]
struct DrainKey {
    identity: crate::identity::device::PublicIdentity,
    endpoints: crate::discovery::roster::SchedulingEndpoints,
    account: Option<String>,
    post_office: bool,
    generation: u64,
}

// Ordinary peers retain their existing exchange rights. A certificate alone
// adds only a receive scope for the account's federated history mailbox.
#[derive(Clone, PartialEq)]
struct DrainPeer {
    public: crate::identity::device::PublicIdentity,
    history_only: bool,
}

#[derive(Clone, Copy)]
enum DrainMode<'a> {
    Foreground,
    Background(Option<&'a super::opaque_relay::CoveredMailbox<'a>>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DrainBatchOutcome {
    Complete,
    Failed,
    Yielded,
}

impl DrainBatchOutcome {
    fn interrupted_by_limit(prior_success: bool) -> Self {
        // A later fairness yield must not obscure an earlier lookup error.
        if prior_success {
            Self::Yielded
        } else {
            Self::Failed
        }
    }

    fn watch_interruption(self) -> Option<usize> {
        use super::work_observation::reason;
        match self {
            Self::Complete => None,
            Self::Failed => Some(reason::RECEIVE_DRAIN_FAILED),
            Self::Yielded => Some(reason::RECEIVE_DRAIN_YIELDED),
        }
    }
}

impl Node {
    fn drain_key(&self, peer: &PeerRecord) -> DrainKey {
        DrainKey {
            identity: peer.public.clone(),
            endpoints: peer.scheduling_endpoints(),
            account: peer.account_id.clone(),
            post_office: peer.post_office,
            generation: self
                .privacy
                .generation
                .load(std::sync::atomic::Ordering::SeqCst),
        }
    }
}

#[derive(Default)]
struct PostOfficeDrainSchedule {
    primary: Option<DrainKey>,
    due: std::collections::VecDeque<(DrainKey, tokio::time::Instant)>,
    alternative_cursor: usize,
}

impl PostOfficeDrainSchedule {
    fn due_at(&self, key: &DrainKey, now: tokio::time::Instant) -> tokio::time::Instant {
        self.due
            .iter()
            .find(|(candidate, _)| candidate == key)
            .map_or(now, |(_, at)| *at)
    }

    fn select(
        &mut self,
        candidates: &[(DrainKey, PeerRecord)],
        active: &[DrainKey],
        now: tokio::time::Instant,
    ) -> Option<usize> {
        self.due.retain(|(_, at)| *at > now);
        // Reserve one bounded due entry for every active exchange. Never evict
        // an unexpired deadline merely because many other relays finish quickly.
        if active.len() >= 2 || self.due.len() + active.len() >= MAX_DRAIN_DUE_ENTRIES {
            return None;
        }
        let ready = |key: &DrainKey| !active.contains(key) && self.due_at(key, now) <= now;
        if let Some(primary) = self.primary.as_ref() {
            if let Some(index) = candidates
                .iter()
                .position(|(key, _)| key == primary && ready(key))
            {
                return Some(index);
            }
            // Reserve the primary's idle slot instead of filling both slots
            // with slower alternatives before its next scheduled pull.
            if active.iter().any(|key| key != primary) {
                return None;
            }
        } else if active.is_empty() {
            return candidates.iter().position(|(key, _)| ready(key));
        }
        for offset in 0..candidates.len() {
            let index = self.alternative_cursor.wrapping_add(offset) % candidates.len();
            let key = &candidates[index].0;
            if self.primary.as_ref() != Some(key) && ready(key) {
                self.alternative_cursor = index.wrapping_add(1);
                return Some(index);
            }
        }
        None
    }

    fn completed(
        &mut self,
        key: DrainKey,
        result: Option<bool>,
        source_changed: bool,
        now: tokio::time::Instant,
    ) {
        if result == Some(true) && self.primary.is_none() {
            self.primary = Some(key.clone());
        } else if result != Some(true) && self.primary.as_ref() == Some(&key) {
            self.primary = None;
        }
        self.due.retain(|(candidate, _)| candidate != &key);
        // Only a completed pass can become quiet on an outdated observation.
        // A broad source wake cannot bypass the retry interval after a local
        // deferral, a failed pass or an empty scope.
        if source_changed && result == Some(true) {
            return;
        }
        if self.due.len() >= MAX_DRAIN_DUE_ENTRIES {
            self.due.pop_front();
        }
        self.due.push_back((key, now + POST_OFFICE_DRAIN_INTERVAL));
    }

    fn next_wake(
        &self,
        candidates: &[(DrainKey, PeerRecord)],
        active: &[DrainKey],
        now: tokio::time::Instant,
    ) -> tokio::time::Instant {
        candidates
            .iter()
            .filter(|(key, _)| {
                !active.contains(key)
                    && active.len() < 2
                    && (self.primary.as_ref() == Some(key)
                        || self
                            .primary
                            .as_ref()
                            .is_none_or(|primary| !active.iter().any(|key| key != primary)))
            })
            .map(|(key, _)| {
                let due = self.due_at(key, now);
                if due <= now && self.due.len() + active.len() >= MAX_DRAIN_DUE_ENTRIES {
                    self.due
                        .iter()
                        .map(|(_, at)| *at)
                        .min()
                        .unwrap_or(now + POST_OFFICE_DRAIN_INTERVAL)
                } else {
                    due
                }
            })
            .min()
            .unwrap_or(now + POST_OFFICE_DRAIN_INTERVAL)
            .min(now + POST_OFFICE_DRAIN_INTERVAL)
    }
}

impl Node {
    /// Best-effort propagation of already published per-device events. Keep
    /// both attempts independent so an offline device can use office custody.
    pub(super) async fn sync_published_device_events(
        self: &std::sync::Arc<Self>,
        accepted: impl IntoIterator<Item = (PeerRecord, ConversationId)>,
    ) {
        use futures_util::{StreamExt, stream};

        // Bound live recipients and retain an attempt for every committed control.
        // Both routes borrow this operation; cancellation drops their sockets.
        stream::iter(accepted)
            .for_each_concurrent(2, |(peer, conv)| async move {
                let _ = tokio::join!(
                    self.adaptive_control_timeout(&peer.public, self.deliver_direct(&peer, conv)),
                    tokio::time::timeout(
                        super::route_timing::MAX_CONTROL_DEADLINE,
                        self.replicate_published_device_to_office(&peer.public, conv),
                    )
                );
            })
            .await;
    }

    /// Retained profile revisions already have a recovery owner. Limit the
    /// entire foreground flush even when the number of eligible devices grows.
    pub(super) async fn flush_published_profile(
        self: &Arc<Self>,
        deliveries: Vec<(PeerRecord, ConversationId)>,
    ) {
        let _ = tokio::time::timeout(
            super::route_timing::MAX_CONTROL_DEADLINE,
            self.sync_published_device_events(deliveries),
        )
        .await;
    }

    /// Dial `peer` directly and run one sync round for `conv`. Best-effort: the
    /// peer may be offline, in which case the dial fails.
    pub(in crate::node) async fn deliver_direct(
        self: &std::sync::Arc<Self>,
        peer: &PeerRecord,
        conv: ConversationId,
    ) -> Result<(), SessionError> {
        if peer.post_office {
            return Err(SessionError::UnexpectedMessage);
        }
        let mut exchange = super::session_pool::SyncExchange::default();
        let (channel, origin) = exchange.dial(self, peer).await?;
        self.reconcile_direct(peer, conv, exchange, channel, origin)
            .await
    }

    // A profile dial without an eligible signed pair has sent no frames.
    // Reconcile on that same channel with its original closed-session retry budget.
    pub(super) async fn reconcile_direct(
        self: &Arc<Self>,
        peer: &PeerRecord,
        conv: ConversationId,
        mut exchange: super::session_pool::SyncExchange,
        mut channel: SecureChannel<TcpStream>,
        mut origin: super::session_pool::SyncOrigin,
    ) -> Result<(), SessionError> {
        let is_dm =
            conv == super::conversation::dm_conversation_id(&self.identity.public(), &peer.public);
        loop {
            let store = self.sync_store(channel.peer_identity());
            let _reception = self
                .request_reception_scope(&store, &channel)
                .ok_or(SessionError::UnexpectedMessage)?;
            // Explicit DM control and manifest callers expect this exchange
            // to finish within the existing compatibility-turn budget.
            let result = if is_dm {
                request_legacy_turn_paged(&mut channel, &store, conv).await
            } else {
                request_range_round_paged(&mut channel, &store, conv).await
            };
            self.dispatch_received_sync_work(&store);
            match result {
                Ok(_) => {
                    if is_dm
                        && !self.certified_sibling(&peer.public)
                        && self.file_identity_capability_due(peer.addr, &peer.public)
                    {
                        let requests = self.pending_file_message_identities(&peer.public)?;
                        let offers = self.file_message_identity_controls_for(&peer.public, true)?;
                        if (!requests.is_empty() || !offers.is_empty())
                            && self
                                .exchange_file_message_identities(&mut channel, requests, offers)
                                .await
                                .is_err()
                        {
                            // An optional metadata query may close an old endpoint;
                            // the preceding ordinary reconciliation is already durable.
                            return Ok(());
                        }
                    }
                    self.recycle_sync_channel(channel);
                    return Ok(());
                }
                Err(error) if exchange.retry_closed(origin, &error) => {}
                Err(error) => return Err(error),
            }
            // A peer can close immediately after the idle liveness check.
            // Signed idempotent reconciliation safely retries a fresh session.
            drop(_reception);
            drop(store);
            drop(channel);
            (channel, origin) = exchange.dial(self, peer).await?;
        }
    }

    /// Replicate `conv` to eligible post offices. `Ok(true)` means a required
    /// round returned nonempty selected inner/wrapper pairs; those pairs may be
    /// retained or reused and do not imply newly uploaded bytes. `Ok(false)`
    /// includes qualified unchanged history and missing or unfinished rounds.
    /// Neither result proves durable custody.
    #[cfg(test)]
    pub(in crate::node) async fn replicate_to_post_office(
        &self,
        conv: ConversationId,
    ) -> Result<bool, SessionError> {
        let me = self.identity.public();
        let targets = self
            .historical_dm_peers()
            .into_iter()
            .map(|proof| proof.public())
            .filter(|recipient| {
                conv == crate::node::conversation::dm_conversation_id(&me, recipient)
                    || conv
                        == crate::node::delivery_receipt::delivery_conversation_id(&me, recipient)
            })
            .collect();
        self.replicate_to_post_office_targets(conv, targets).await
    }

    fn published_office_targets(
        &self,
        recipient: &crate::identity::device::PublicIdentity,
        conv: ConversationId,
    ) -> Vec<crate::identity::device::PublicIdentity> {
        if !self
            .post_office_enabled
            .load(std::sync::atomic::Ordering::Acquire)
            || !self
                .post_office_send_enabled
                .load(std::sync::atomic::Ordering::Acquire)
        {
            return Vec::new();
        }
        let me = self.identity.public();
        self.historical_author(&recipient.ed25519_pub)
            .filter(|proof| {
                proof.public() == *recipient
                    && self.historical_dm_peer_allowed(proof)
                    && conv == crate::node::conversation::dm_conversation_id(&me, recipient)
            })
            .map(|proof| proof.public())
            .into_iter()
            .collect()
    }

    pub(super) async fn replicate_published_device_to_office(
        &self,
        recipient: &crate::identity::device::PublicIdentity,
        conv: ConversationId,
    ) -> Result<bool, SessionError> {
        self.replicate_to_post_office_targets(conv, self.published_office_targets(recipient, conv))
            .await
    }

    pub(in crate::node) async fn observe_profile_relay(
        &self,
        recipient: &crate::identity::device::PublicIdentity,
        prepared: super::profile_io::PreparedProfile,
        history: &super::opaque_relay::ControlHistoryBudget,
    ) -> Result<
        (
            super::opaque_relay::PublicationObservation,
            Vec<super::opaque_relay::PublicationProof>,
        ),
        SessionError,
    > {
        let targets = self.published_office_targets(recipient, prepared.conversation);
        let (_, observation, proofs) = self
            .replicate_profile_observing(prepared, targets, history)
            .await?;
        Ok((observation, proofs))
    }

    pub(in crate::node) async fn replicate_to_post_office_targets(
        &self,
        conv: ConversationId,
        targets: Vec<crate::identity::device::PublicIdentity>,
    ) -> Result<bool, SessionError> {
        self.replicate_to_post_office_targets_confirming(conv, targets, None)
            .await
    }

    pub(in crate::node) async fn replicate_to_post_office_targets_confirming(
        &self,
        conv: ConversationId,
        targets: Vec<crate::identity::device::PublicIdentity>,
        confirm: Option<EventId>,
    ) -> Result<bool, SessionError> {
        self.replicate_to_post_office_targets_observing(conv, targets, confirm, None, None)
            .await
    }

    pub(in crate::node) async fn replicate_to_post_office_targets_observing(
        &self,
        conv: ConversationId,
        targets: Vec<crate::identity::device::PublicIdentity>,
        confirm: Option<EventId>,
        failure: Option<&std::sync::atomic::AtomicBool>,
        replay: Option<&super::channels::ControlReplayTargets>,
    ) -> Result<bool, SessionError> {
        use super::opaque_relay::RoundObservation;
        // Recovery can also carry a previous message's confirmation target.
        let mode = replay.map_or(RoundObservation::None, RoundObservation::ControlReplay);
        Ok(self
            .replicate_publication(conv, targets, confirm, failure, mode)
            .await?
            .0)
    }

    pub(in crate::node) async fn replicate_profile_observing(
        &self,
        prepared: super::profile_io::PreparedProfile,
        targets: Vec<crate::identity::device::PublicIdentity>,
        history: &super::opaque_relay::ControlHistoryBudget,
    ) -> Result<
        (
            bool,
            super::opaque_relay::PublicationObservation,
            Vec<super::opaque_relay::PublicationProof>,
        ),
        SessionError,
    > {
        use super::opaque_relay::RoundObservation;
        let contact = prepared.contact.as_ref().filter(|_| targets.len() == 1);
        self.replicate_publication(
            prepared.conversation,
            targets,
            None,
            None,
            RoundObservation::Publication(history, contact),
        )
        .await
    }

    async fn replicate_publication(
        &self,
        conv: ConversationId,
        mut targets: Vec<crate::identity::device::PublicIdentity>,
        confirm: Option<EventId>,
        failure: Option<&std::sync::atomic::AtomicBool>,
        mode: super::opaque_relay::RoundObservation<'_>,
    ) -> Result<
        (
            bool,
            super::opaque_relay::PublicationObservation,
            Vec<super::opaque_relay::PublicationProof>,
        ),
        SessionError,
    > {
        use super::opaque_relay::RoundObservation;
        let replay = match mode {
            RoundObservation::ControlReplay(replay) => {
                if !targets.is_empty()
                    && let Some(account) = &replay.account
                    && replay.history.blocked()
                {
                    account.suspend();
                    return Err(SessionError::ResourceUnavailable);
                }
                replay.order_publication_targets(self, conv, confirm, &mut targets);
                Some(replay)
            }
            _ => None,
        };
        let history = match mode {
            RoundObservation::ControlReplay(r) => Some(&r.history),
            RoundObservation::Publication(history, _) => Some(history),
            _ => None,
        };
        let throttled = || history.is_some_and(|budget| budget.blocked());
        if targets.is_empty() {
            return Ok((
                false,
                super::opaque_relay::PublicationObservation::Deferred,
                Vec::new(),
            ));
        }
        let abandon_suffix = || {
            if let Some(turn) = replay {
                turn.invalidate_account_suffix();
            }
        };
        let mut uploaded = false;
        let mut quiet = true;
        let mut proofs = Vec::new();
        for recipient in &targets {
            if throttled() {
                return Err(SessionError::ResourceUnavailable);
            }
            if let Some(progress) = replay {
                progress.start_relay();
            }
            let candidates = {
                let roster = self.roster.lock().expect("roster mutex not poisoned");
                self.post_office_candidates_for(&roster, recipient)
            };
            let mut complete = false;
            let mut attempted = false;
            let mut capacity_error = None;
            for po in candidates {
                if throttled() {
                    return Err(SessionError::ResourceUnavailable);
                }
                if !self.relay_send_allowed(&po.public) {
                    abandon_suffix();
                    quiet = false;
                    continue;
                }
                let mut channel = match self.privacy_sync_dial(po.addr, &po.public).await {
                    Ok(channel) => {
                        attempted = true;
                        channel
                    }
                    Err(error) => {
                        abandon_suffix();
                        quiet = false;
                        attempted |=
                            !matches!(error, crate::transport::TransportError::AdmissionDenied);
                        if super::session_pool::local_capacity_busy(&error) {
                            capacity_error = Some(error);
                        }
                        continue;
                    }
                };
                if !self.relay_send_allowed(&po.public) {
                    abandon_suffix();
                    quiet = false;
                    continue;
                }
                let result = if matches!(mode, RoundObservation::Publication(..)) {
                    self.observe_history_publication(&mut channel, recipient, conv, mode)
                        .await
                        .map(|(events, observation, proofs)| (events, observation, proofs, false))
                } else {
                    self.publish_history_round(&mut channel, recipient, conv, confirm, mode)
                        .await
                        .map(|(events, held)| {
                            (
                                events,
                                super::opaque_relay::PublicationObservation::Deferred,
                                Vec::new(),
                                held,
                            )
                        })
                };
                let Ok((events, observation, round_proofs, held)) = result else {
                    if history.is_some_and(|budget| budget.refused_at().is_some()) {
                        return Err(SessionError::ResourceUnavailable);
                    }
                    abandon_suffix();
                    quiet = false;
                    continue;
                };
                proofs.extend(round_proofs);
                quiet &=
                    observation == super::opaque_relay::PublicationObservation::QualifiedUnchanged;
                if let Some(id) = confirm.filter(|_| held) {
                    self.publish_and_record_channel_custody(conv, id, &po.public, true, true)
                        .map_err(|error| SessionError::Serialization(error.to_string()))?;
                }
                if let Some(progress) = replay
                    && progress.account.is_some()
                    && ((confirm.is_some() && !held)
                        || !channel.io_admitted()
                        || !self.relay_send_allowed(&po.public))
                {
                    progress.invalidate_account_suffix();
                }
                self.recycle_sync_channel(channel);
                uploaded |= !events.is_empty();
                if let Some(progress) = replay {
                    progress.finish_relay(recipient);
                }
                complete = true;
                break;
            }
            if !complete {
                if attempted && let Some(failure) = failure {
                    failure.store(true, std::sync::atomic::Ordering::Relaxed);
                }
                if let Some(error) = capacity_error {
                    return Err(SessionError::Transport(error));
                }
                return Ok((
                    false,
                    super::opaque_relay::PublicationObservation::Deferred,
                    Vec::new(),
                ));
            }
        }
        Ok((
            uploaded,
            if uploaded {
                super::opaque_relay::PublicationObservation::SelectedResults
            } else if quiet && self.publication_proofs_current(&proofs)? {
                super::opaque_relay::PublicationObservation::QualifiedUnchanged
            } else {
                super::opaque_relay::PublicationObservation::Deferred
            },
            proofs,
        ))
    }

    /// Accept inbound connections and maintain deferred profile compactions.
    /// Deferred compactions run on the blocking pool; dropping this future stops
    /// new maintenance scheduling.
    /// CLI and SDK hosts get the same log maintenance as the desktop runtime.
    /// Dropping this future requests listener cancellation; participant retirement
    /// drains its actual child work before stores may be closed or reopened.
    pub async fn run_accept_loop(self: Arc<Self>, listener: TcpListener) {
        Box::pin(self.run_accept_loop_inner(
            listener,
            #[cfg(test)]
            true,
            #[cfg(test)]
            None,
        ))
        .await;
    }

    #[cfg(test)]
    pub(in crate::node) async fn run_accept_loop_with_wake_gate(
        self: Arc<Self>,
        listener: TcpListener,
        start: tokio::sync::oneshot::Receiver<()>,
    ) {
        Box::pin(self.run_accept_loop_inner(listener, true, Some(start))).await;
    }

    #[cfg(test)]
    pub(in crate::node) async fn run_accept_loop_without_account_repair(
        self: Arc<Self>,
        listener: TcpListener,
    ) {
        Box::pin(self.run_accept_loop_inner(listener, false, None)).await;
    }

    /// Direct protocol fixtures retain the bounded production connection owner
    /// while their independent runtime owns retirement. Autonomous host tests
    /// continue to use run_accept_loop and its complete background services.
    #[cfg(test)]
    pub(in crate::node) async fn run_inbound_connections_for_test(
        self: Arc<Self>,
        listener: TcpListener,
    ) {
        self.accept_connections(listener).await;
    }

    async fn run_accept_loop_inner(
        self: Arc<Self>,
        listener: TcpListener,
        #[cfg(test)] account_periodic_repair: bool,
        #[cfg(test)] wake_gate: Option<tokio::sync::oneshot::Receiver<()>>,
    ) {
        #[cfg(test)]
        let account_history = {
            let node = Arc::clone(&self);
            async move {
                if account_periodic_repair {
                    Box::pin(node.run_account_history_loop()).await;
                } else {
                    Box::pin(node.run_account_history_loop_with_tick(None)).await;
                }
            }
        };
        #[cfg(not(test))]
        let account_history = Arc::clone(&self).run_account_history_loop();
        let account_wake = Arc::clone(&self).run_account_wake_loop();
        #[cfg(test)]
        let account_wake = async move {
            if let Some(start) = wake_gate
                && start.await.is_err()
            {
                return;
            }
            account_wake.await;
        };
        let changes = self
            .roster
            .lock()
            .expect("roster mutex not poisoned")
            .changes();
        // select! branches share one task. A synchronous maintenance turn must
        // not prevent an available host worker from accepting a new connection.
        // The parent owns cancellation; the actual child owns its retirement
        // permit through destruction of its listener and captured Node.
        let Some(accept_work) = self.runtime_work.admit() else {
            return;
        };
        use crate::storage::work_summary::DbOwner;
        let mut inbound = tokio::task::JoinSet::new();
        inbound.spawn(
            accept_work
                .track(DbOwner::Inbound.scope(Arc::clone(&self).accept_connections(listener))),
        );
        tokio::select! {
            _ = DbOwner::Profile.scope(Arc::clone(&self).run_profile_compaction_loop()) => {}
            _ = DbOwner::Delivery.scope(Arc::clone(&self).run_delivery_loop()) => {}
            _ = DbOwner::Recovery.scope(Arc::clone(&self).run_channel_recovery_loop(changes)) => {}
            _ = DbOwner::Account.scope(account_history) => {}
            _ = self.run_forum_saved_sync() => {}
            _ = self.run_discussion_sync() => {}
            _ = self.run_forum_catalog_notifications() => {}
            _ = DbOwner::Account.scope(account_wake) => {}
            _ = DbOwner::Expiry.scope(Arc::clone(&self).run_expiry_loop()) => {}
            result = inbound.join_next() => {
                if let Some(Err(error)) = result {
                    if error.is_panic() {
                        std::panic::resume_unwind(error.into_panic());
                    }
                    log::warn!("inbound listener task cancelled: {error}");
                }
            }
        }
        // Preserve completed-parent retirement too. Cancellation of this parent
        // drops the JoinSet; runtime_work retains the child's actual lifetime.
        inbound.shutdown().await;
    }

    pub(in crate::node) async fn run_expiry_loop(self: Arc<Self>) {
        const CLOCK_CHECK: Duration = Duration::from_secs(1);
        const QUIET_REPAIR: Duration = Duration::from_secs(300);
        let mut source = self.storage.database().subscribe_source_changes();
        let mut journal = self
            .delivery
            .lock()
            .expect("delivery lock not poisoned")
            .subscribe_expiry_changes();
        let mut favorites = self
            .favorites
            .lock()
            .expect("favorites mutex")
            .subscribe_changes();
        let mut needs_clock_check = true;
        loop {
            let next_allowed = tokio::time::Instant::now() + CLOCK_CHECK;
            if !needs_clock_check {
                tokio::select! {
                    result = source.changed() => { if result.is_err() { return; } }
                    result = journal.changed() => { if result.is_err() { return; } }
                    result = favorites.changed() => { if result.is_err() { return; } }
                    _ = tokio::time::sleep(QUIET_REPAIR) => {}
                }
            }
            // Bound sustained write traffic to the previous maintenance cadence.
            // Active deadlines keep the one-second bound for forward wall-clock jumps.
            tokio::time::sleep_until(next_allowed).await;
            source.borrow_and_update();
            journal.borrow_and_update();
            favorites.borrow_and_update();
            let Some(work) = self.runtime_work.admit() else {
                return;
            };
            let node = Arc::clone(&self);
            needs_clock_check = match work
                .spawn_blocking(move || {
                    #[cfg(test)]
                    if let Some(hook) = node.expiry_cleanup_hook.lock().unwrap().take() {
                        hook();
                    }
                    node.clean_expiry()
                })
                .await
                .map(|value| value.into_inner())
            {
                Ok(Ok((_, has_deadlines))) => has_deadlines,
                Ok(Err(error)) => {
                    log::warn!("message expiry cleanup failed: {error}");
                    true
                }
                Err(error) => {
                    log::warn!("message expiry task failed: {error}");
                    true
                }
            };
        }
    }

    async fn accept_connections(self: Arc<Self>, listener: TcpListener) {
        let conns = Arc::new(Semaphore::new(MAX_CONCURRENT_CONNS));
        // Dropping this loop aborts children; their runtime work permits remain
        // held until Tokio actually destroys each connection future.
        let mut connections = tokio::task::JoinSet::new();
        #[cfg(test)]
        let mut observer_sequence = 0u64;
        loop {
            #[cfg(test)]
            {
                observer_sequence = observer_sequence.wrapping_add(1);
            }
            #[cfg(test)]
            self.trace_account_client(&self.identity.public(), || {
                format!(
                    "responder_connection_wait sequence={observer_sequence} capacity={:?}",
                    self.sessions.test_capacity_snapshot()
                )
            });
            while connections.try_join_next().is_some() {}
            // Reserve a connection slot BEFORE accepting, so we never serve more than the cap;
            // excess inbound connections wait in the OS accept queue until a slot frees.
            let permit = match self.sessions.accept_connection_slot(&conns).await {
                Ok(p) => p,
                Err(_) => return, // semaphore closed — shouldn't happen, stop cleanly
            };
            #[cfg(test)]
            self.trace_account_client(&self.identity.public(), || {
                format!(
                    "responder_admission_wait sequence={observer_sequence} capacity={:?}",
                    self.sessions.test_capacity_snapshot()
                )
            });
            let tcp_permits = match self.sessions.inbound().await {
                Ok(permits) => permits,
                Err(_) => {
                    #[cfg(test)]
                    self.trace_account_client(&self.identity.public(), || {
                        format!(
                            "responder_admission_failed sequence={observer_sequence} capacity={:?}",
                            self.sessions.test_capacity_snapshot()
                        )
                    });
                    drop(permit);
                    continue;
                }
            };
            #[cfg(test)]
            self.trace_account_client(&self.identity.public(), || format!("responder_admission_acquired_accept_begin sequence={observer_sequence} capacity={:?}", self.sessions.test_capacity_snapshot()));
            // Only the (fast) TCP accept runs on the loop; the Noise handshake runs in the
            // spawned task (bounded by HANDSHAKE_TIMEOUT), so a peer that connects then stalls
            // mid-handshake can't park the loop and block all other inbound connections.
            let stream = match listener.accept().await {
                Ok((stream, _addr)) => stream,
                Err(_) => {
                    // A listener-level error (e.g. fd exhaustion) shouldn't stop the loop;
                    // back off briefly so a persistent error can't become a busy-spin.
                    drop(permit);
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    continue;
                }
            };
            #[cfg(test)]
            self.trace_account_client(&self.identity.public(), || {
                format!(
                    "responder_accept_end sequence={observer_sequence} socket_ports={:?}",
                    (
                        stream.local_addr().ok().map(|addr| addr.port()),
                        stream.peer_addr().ok().map(|addr| addr.port())
                    )
                )
            });
            let node = Arc::clone(&self);
            let Some(work) = self.runtime_work.admit() else {
                return;
            };
            connections.spawn(work.track(async move {
                let capacity = Arc::new(permit);
                #[cfg(test)]
                if let Some(hook) = node.accepted_hook.lock().unwrap().take() {
                    let _ = hook.send(());
                }
                #[cfg(test)]
                node.trace_account_client(&node.identity.public(), || {
                    format!("gossip_diag_incoming_tcp sequence={observer_sequence}")
                });
                #[cfg(test)]
                node.trace_account_client(&node.identity.public(), || {
                    format!("gossip_diag_incoming_noise_begin sequence={observer_sequence}")
                });
                let accepted = node.privacy_accept_with_permits(stream, tcp_permits).await;
                #[cfg(test)]
                node.trace_account_client(&node.identity.public(), || {
                    format!(
                        "gossip_diag_incoming_noise_end sequence={observer_sequence} ok={}",
                        accepted.is_ok()
                    )
                });
                #[cfg(test)]
                if let Err(error) = &accepted {
                    node.trace_account_client(&node.identity.public(), || {
                        format!("history_wire_failed outcome=admission error={error}")
                    });
                }
                if let Ok(channel) = accepted {
                    Box::pin(node.serve_connection_with_capacity(channel, Some(capacity))).await;
                }
                #[cfg(test)]
                node.trace_account_client(&node.identity.public(), || {
                    format!("responder_connection_finished sequence={observer_sequence}")
                });
            }));
        }
    }

    /// Serve one authenticated inbound connection: handle sync rounds and surface
    /// any newly-received DMs, until the peer disconnects. The first frame is peeked:
    /// a device-pairing request gets the linking handler; anything else is a sync wire
    /// and is served normally (then the loop continues).
    /// Direct protocol hosts own their own concurrent connection admission.
    /// The production listener supplies its retained semaphore capacity below.
    pub async fn serve_connection(self: &Arc<Self>, channel: SecureChannel<TcpStream>) {
        Box::pin(self.serve_connection_with_capacity(channel, None)).await;
    }

    async fn serve_connection_with_capacity(
        self: &Arc<Self>,
        mut channel: SecureChannel<TcpStream>,
        capacity: Option<Arc<tokio::sync::OwnedSemaphorePermit>>,
    ) {
        if channel.pairing_only() {
            // A retired account proof can recover an interrupted authorized link,
            // but can never enter sync, account history, attachments or call IPC.
            if let Ok(Ok(first)) = tokio::time::timeout(SERVE_IDLE_TIMEOUT, channel.recv()).await {
                if let Some((request, history)) = PairingRequest::decode_install(&first) {
                    self.serve_pairing_install(&mut channel, request, history)
                        .await;
                } else if let Some(request) = PairingRequest::decode_login(&first) {
                    self.serve_pairing_login(&mut channel, request).await;
                } else if let Some((request, history)) = PairingRequest::decode_access(&first) {
                    self.serve_pairing_access(&mut channel, request, history)
                        .await;
                } else if let Some((request, history, metadata)) =
                    PairingRequest::decode_negotiated(&first)
                {
                    self.serve_pairing_negotiated(&mut channel, request, history, metadata)
                        .await;
                }
            }
            return;
        }
        // A relay may initiate a sync round too. The account preference applies to
        // inbound relay sessions as well as our own upload/drain dials.
        let is_relay = channel.peer_announcement().is_some_and(|a| a.post_office)
            || self
                .roster
                .lock()
                .expect("roster mutex not poisoned")
                .get(&channel.peer_identity().user_id())
                .is_some_and(|peer| peer.public == *channel.peer_identity() && peer.post_office);
        if is_relay && !self.relay_allowed(channel.peer_identity()) {
            return;
        }
        // Relay traffic is initiated by this node through opaque pairwise
        // mailboxes. An inbound relay must never be able to request the local
        // signed event log, whose headers and channel controls are readable.
        if is_relay {
            return;
        }
        let Some(permit) = self.runtime_work.admit() else {
            return;
        };
        let store = self.serve_sync_store(channel.peer_identity());
        let _reception = SyncReceptionScope {
            node: self.clone(),
            store: &store,
            permit: Some(permit),
            capacity,
            transport_capacity: Vec::new(),
            runtime: tokio::runtime::Handle::current(),
            arrival: super::reception_effects::ArrivalKind::Live,
        };
        // Bound the connection so an authenticated peer can't pin a task forever: an idle
        // timeout on every recv + a per-connection round ceiling (mirrors the relay).
        #[cfg(test)]
        self.trace_account_client(channel.peer_identity(), || {
            format!(
                "responder_first_frame_wait peer_port={:?}",
                channel.tcp_peer_addr().ok().map(|addr| addr.port())
            )
        });
        let first = match tokio::time::timeout(SERVE_IDLE_TIMEOUT, channel.recv()).await {
            Ok(Ok(b)) => {
                #[cfg(test)]
                self.trace_account_client(channel.peer_identity(), || {
                    format!(
                        "responder_first_frame_received peer_port={:?}",
                        channel.tcp_peer_addr().ok().map(|addr| addr.port())
                    )
                });
                b
            }
            _ => return, // peer error or idle past the timeout
        };
        if is_relay && !self.relay_allowed(channel.peer_identity()) {
            return;
        }
        use super::service_router::ServiceRequest;
        if let Some(service) = ServiceRequest::decode(&first) {
            let Some(admission) = service.admit(is_relay, |feature| self.feature_lease(feature))
            else {
                return;
            };
            admission
                .run(async {
                    match service {
                        ServiceRequest::Browser { submit, body } => {
                            let _ = tokio::time::timeout(SERVE_IDLE_TIMEOUT, async {
                                let receipt = {
                                    let _guard = self.privacy.gate.read().await;
                                    channel.peer_announcement().and_then(|gateway| {
                                        if submit {
                                            self.receive_browser_message(gateway, body)
                                        } else {
                                            self.browser_reply(gateway, body)
                                        }
                                    })
                                };
                                if let Some(receipt) = receipt {
                                    let _ = channel.send(&receipt).await;
                                }
                            })
                            .await;
                        }
                        ServiceRequest::Thumbnail => {
                            let _ = tokio::time::timeout(SERVE_IDLE_TIMEOUT, async {
                                if let Some(bytes) = self.thumbnail_response(&store, &first).await {
                                    let _ = channel.send(&bytes).await;
                                }
                            })
                            .await;
                        }
                        ServiceRequest::ImageProbe => {
                            let _ = channel.send(super::files::IMAGE_FRAME_SUPPORTED).await;
                        }

                        ServiceRequest::PersonalPull(request) => {
                            let _ = Box::pin(self.serve_personal_pull(channel, request)).await;
                        }
                        ServiceRequest::LiveFile(request) => {
                            Box::pin(self.receive_direct_file(channel, request)).await;
                        }
                        ServiceRequest::ForumReplica => {
                            let _ = tokio::time::timeout(
                                SERVE_IDLE_TIMEOUT,
                                self.serve_forum_replica(&mut channel, &first),
                            )
                            .await;
                        }
                        ServiceRequest::DiscussionExchange { carry } => {
                            Box::pin(self.serve_discussion_exchange(&mut channel, carry)).await
                        }
                        ServiceRequest::Discussion => self.serve_discussion(&mut channel).await,
                        ServiceRequest::SelectiveHistory => {
                            Box::pin(self.serve_selective_history(&mut channel)).await
                        }
                        ServiceRequest::SelectiveRelay { batch } => {
                            Box::pin(self.serve_selective_relay(&mut channel, batch)).await
                        }
                        ServiceRequest::ForumHint => {
                            self.receive_forum_catalog_hint(&channel);
                        }
                        ServiceRequest::Moments => self.serve_moments(&mut channel).await,
                        ServiceRequest::Forum { v2 } => self.serve_forum(&mut channel, v2).await,
                        ServiceRequest::Drive(request) => {
                            self.serve_drive(&mut channel, request).await
                        }
                        ServiceRequest::PeerMailbox => {
                            let _ = tokio::time::timeout(
                                SERVE_IDLE_TIMEOUT,
                                self.serve_peer_mailbox(&mut channel, &first),
                            )
                            .await;
                        }
                    }
                })
                .await;
            return;
        }
        if let Some(request) = super::channel_account_bootstrap::AccountGroupRequest::decode(&first)
        {
            self.serve_account_group_request(&mut channel, request)
                .await;
            return;
        }
        if let Some(request) = super::account_access::AccessRequest::decode(&first) {
            self.serve_account_access(&mut channel, request).await;
            return;
        }
        if let Some((request, history)) = PairingRequest::decode_install(&first) {
            if self.account_allowed(channel.peer_identity(), channel.peer_announcement()) {
                self.serve_pairing_install(&mut channel, request, history)
                    .await;
            }
            return;
        }
        if let Some(request) = PairingRequest::decode_login(&first) {
            if self.account_allowed(channel.peer_identity(), channel.peer_announcement()) {
                self.serve_pairing_login(&mut channel, request).await;
            }
            return;
        }
        if let Some((request, history)) = PairingRequest::decode_access(&first) {
            if self.account_allowed(channel.peer_identity(), channel.peer_announcement()) {
                self.serve_pairing_access(&mut channel, request, history)
                    .await;
            }
            return;
        }
        if let Some((req, history, metadata)) = PairingRequest::decode_negotiated(&first) {
            if !self.account_allowed(channel.peer_identity(), channel.peer_announcement()) {
                return;
            }
            self.serve_pairing_negotiated(&mut channel, req, history, metadata)
                .await;
            return;
        }
        match super::account_sync_wire::AccountHistoryFrame::decode_versioned(&first) {
            Some((
                super::account_sync_wire::AccountSyncVersion::V2,
                super::account_sync_wire::AccountHistoryFrame::SessionRequest {
                    request_id,
                    request,
                },
            )) => {
                self.serve_account_session(channel, request_id, request)
                    .await;
                return;
            }
            Some((
                version,
                super::account_sync_wire::AccountHistoryFrame::Wake {
                    account_id,
                    epoch,
                    revision,
                },
            )) => {
                self.serve_account_wake(&mut channel, version, &account_id, epoch, revision)
                    .await;
                return;
            }
            Some((
                super::account_sync_wire::AccountSyncVersion::V2,
                super::account_sync_wire::AccountHistoryFrame::DocumentsRequest { body },
            )) => {
                if let Some(request) =
                    super::account_documents::wire::DocumentRequest::decode(&body)
                {
                    self.serve_account_documents(&mut channel, request).await;
                }
                return;
            }
            Some((
                super::account_sync_wire::AccountSyncVersion::V2,
                super::account_sync_wire::AccountHistoryFrame::FavoritesRequest {
                    version: 1,
                    account_id,
                    after,
                    known_digest,
                    ..
                },
            )) => {
                self.serve_message_favorites(&mut channel, &account_id, after, known_digest)
                    .await;
                return;
            }
            Some((
                super::account_sync_wire::AccountSyncVersion::V2,
                super::account_sync_wire::AccountHistoryFrame::FavoriteAttachmentRequest {
                    version: 1,
                    account_id,
                    file_conv,
                },
            )) => {
                self.serve_favorite_attachment(
                    &mut channel,
                    &account_id,
                    crate::eventlog::event::ConversationId::new(file_conv),
                )
                .await;
                return;
            }
            Some((
                version,
                super::account_sync_wire::AccountHistoryFrame::Request {
                    account_id,
                    cursor,
                    known_digest,
                    wanted,
                    ..
                },
            )) => {
                self.serve_account_history(
                    &mut channel,
                    version,
                    &account_id,
                    cursor,
                    known_digest,
                    wanted,
                )
                .await;
                return;
            }
            Some((
                super::account_sync_wire::AccountSyncVersion::V2,
                super::account_sync_wire::AccountHistoryFrame::FileMessageIdentitiesRequest {
                    account_id,
                    requests,
                },
            )) => {
                self.serve_account_file_message_identities(&mut channel, &account_id, requests)
                    .await;
                return;
            }
            Some((
                super::account_sync_wire::AccountSyncVersion::V2,
                super::account_sync_wire::AccountHistoryFrame::AttachmentRequestChecked {
                    account_id,
                    file_conv,
                },
            )) => {
                self.serve_account_attachment_checked(
                    &mut channel,
                    &account_id,
                    crate::eventlog::event::ConversationId::new(file_conv),
                )
                .await;
                return;
            }
            Some((
                version,
                super::account_sync_wire::AccountHistoryFrame::AttachmentRequest {
                    account_id,
                    file_conv,
                    ..
                },
            )) => {
                self.serve_account_attachment(
                    &mut channel,
                    version,
                    &account_id,
                    crate::eventlog::event::ConversationId::new(file_conv),
                )
                .await;
                return;
            }
            _ => {}
        }
        // A call signal (SDP/bye): surface it live (bound to the authenticated peer) and
        // close — it is ephemeral and never enters the sync/event-log path.
        if let Some(signal) = crate::node::call::CallSignal::decode(&first) {
            let _operation = self.privacy.gate.read().await;
            if !channel.io_admitted() {
                return;
            }
            if !self.account_allowed(channel.peer_identity(), channel.peer_announcement())
                || !self.call_privacy_allowed(&channel, &signal)
            {
                return;
            }
            if self.serve_call_signal(&channel, signal).is_err() {
                log::warn!("call signal admission rejected: host inbox unavailable or full");
            }
            return;
        }
        // The first frame may be a Request, which makes the responder await the peer's
        // streamed have-chunks — so it needs the same idle timeout as the loop, or a peer that
        // sends one Request then stalls would pin this task (and its connection permit) forever.
        let mut range_state = super::session::range_sync::Service::default();
        let mut recent_state = super::session::recent_history::Service::default();
        if super::session::raw_file::may_open(&first) {
            let _ = self.serve_direct_attachment(&mut channel, &first).await;
            return;
        }
        let result = tokio::time::timeout(
            SERVE_IDLE_TIMEOUT,
            serve_inbound_frame(
                &mut channel,
                &store,
                &mut range_state,
                &mut recent_state,
                &first,
            ),
        )
        .await;
        self.dispatch_received_sync_work(&store);
        if !matches!(result, Ok(Ok(Served::Handled(_conversation)))) {
            #[cfg(test)]
            if let Ok(Err(error)) = &result {
                self.trace_account_client(channel.peer_identity(), || {
                    format!(
                        "history_wire_failed outcome=error frame={:02x?} error={error}",
                        first.get(..4)
                    )
                });
            }
            range_state.retire(&store);
            recent_state.retire(&store);
            return;
        }
        for _ in 0..MAX_SERVE_ROUNDS {
            if is_relay && !self.relay_allowed(channel.peer_identity()) {
                break;
            }
            #[cfg(test)]
            let mut frame_tag = [0_u8; 4];
            let Ok(Ok(bytes)) = tokio::time::timeout(SERVE_IDLE_TIMEOUT, channel.recv()).await
            else {
                break;
            };
            if super::session::raw_file::may_open(&bytes) {
                let _ = self.serve_direct_attachment(&mut channel, &bytes).await;
                break;
            }
            #[cfg(test)]
            if let Some(tag) = bytes.get(..4) {
                frame_tag.copy_from_slice(tag);
            }
            let result = tokio::time::timeout(
                SERVE_IDLE_TIMEOUT,
                serve_inbound_frame(
                    &mut channel,
                    &store,
                    &mut range_state,
                    &mut recent_state,
                    &bytes,
                ),
            )
            .await;
            self.dispatch_received_sync_work(&store);
            if !matches!(result, Ok(Ok(Served::Handled(_conversation)))) {
                #[cfg(test)]
                if let Ok(Err(error)) = &result {
                    self.trace_account_client(channel.peer_identity(), || {
                        format!(
                            "history_wire_failed outcome=error frame={frame_tag:02x?} error={error}"
                        )
                    });
                }
                break; // peer closed, error, or idle past the timeout
            }
        }
        range_state.retire(&store);
        recent_state.retire(&store);
    }

    async fn serve_direct_attachment(
        &self,
        channel: &mut SecureChannel<TcpStream>,
        offer: &[u8],
    ) -> Result<Served, super::session::SessionError> {
        use super::session::raw_file;
        if let Some((file, feedback)) = raw_file::fetch_conversation(offer) {
            return Box::pin(self.serve_plain_file_fetch(channel, file, feedback))
                .await
                .map(|handled| {
                    if handled {
                        Served::Handled(file)
                    } else {
                        Served::Closed
                    }
                });
        }
        let Some(conv) = raw_file::offer_conversation(offer) else {
            return Ok(Served::Closed);
        };
        let Some(manifest) = self.files.lock().expect("files lock").manifest(conv)? else {
            return Ok(Served::Closed);
        };
        if manifest.transfer_mode().is_encrypted()
            || manifest.protection().is_some()
            || self.storage.participant_database().is_none()
        {
            return Ok(Served::Closed);
        }
        let author = channel.peer_identity().ed25519_pub;
        let authorized = || {
            self.attachment_chunk_author_allowed(conv, &author)
                .unwrap_or(false)
        };
        if !authorized() {
            return Ok(Served::Closed);
        }
        self.receive_plain_offer(channel, offer, manifest, authorized)
            .await
    }

    async fn receive_plain_offer(
        &self,
        channel: &mut SecureChannel<TcpStream>,
        offer: &[u8],
        manifest: crate::file::AnyManifest,
        authorized: impl Fn() -> bool + Send,
    ) -> Result<Served, super::session::SessionError> {
        use super::session::raw_file::{self, ReceiveOutcome};
        if let Err(error) = self.check_attachment_space(&manifest) {
            if matches!(&error, crate::eventlog::LogError::Io(e) if e.kind() == std::io::ErrorKind::StorageFull)
            {
                let _ = raw_file::reject_capacity(channel).await;
            }
            return Err(error.into());
        }
        let conv = manifest.file_conv();
        let mode = manifest.transfer_mode();
        let chunks = manifest.chunk_count();
        let store = super::raw_receive_store::NodeRawReceiveStoreWithManifest::new(
            self.storage.clone(),
            manifest,
        )
        .with_publication_guard(&self.raw_receive_claims);
        let Some(_receive) = store.claim(&self.raw_receive_claims) else {
            return Ok(Served::Closed);
        };
        let receive = raw_file::receive_preluded(channel, &store, conv, offer, authorized, || {
            self.note_file_progress_change()
        });
        let outcome = if mode == crate::file::TransferMode::PlainTcp {
            receive.await
        } else {
            let Ok(outcome) =
                tokio::time::timeout(raw_file::legacy_exchange_timeout(chunks), receive).await
            else {
                return Ok(Served::Closed);
            };
            outcome
        };
        match outcome? {
            ReceiveOutcome::Complete { .. } => {
                self.note_file_change();
                Ok(Served::Handled(conv))
            }
            ReceiveOutcome::AlreadyComplete => Ok(Served::Handled(conv)),
            ReceiveOutcome::Partial { .. } => Ok(Served::Closed),
        }
    }

    pub(in crate::node) fn request_reception_scope<'a, 'node>(
        self: &Arc<Self>,
        store: &'a std::sync::Mutex<super::privacy_sync::GuardedSyncStore<'node>>,
        channel: &SecureChannel<TcpStream>,
    ) -> Option<SyncReceptionScope<'a, 'node>> {
        self.request_reception_scope_with_arrival(
            store,
            channel,
            super::reception_effects::ArrivalKind::Live,
        )
    }

    pub(in crate::node) fn request_reception_scope_with_arrival<'a, 'node>(
        self: &Arc<Self>,
        store: &'a std::sync::Mutex<super::privacy_sync::GuardedSyncStore<'node>>,
        channel: &SecureChannel<TcpStream>,
        arrival: super::reception_effects::ArrivalKind,
    ) -> Option<SyncReceptionScope<'a, 'node>> {
        let node = self.clone();
        let permit = self.runtime_work.admit()?;
        store.lock().expect("sync store lock").track_reception();
        Some(SyncReceptionScope {
            node,
            store,
            permit: Some(permit),
            capacity: None,
            transport_capacity: channel.reception_capacity(),
            runtime: tokio::runtime::Handle::current(),
            arrival,
        })
    }

    pub(in crate::node) fn dispatch_received_sync_work(
        &self,
        store: &std::sync::Mutex<super::privacy_sync::GuardedSyncStore<'_>>,
    ) -> bool {
        self.dispatch_received_sync_work_with_arrival(
            store,
            super::reception_effects::ArrivalKind::Live,
        )
    }

    fn dispatch_received_sync_work_with_arrival(
        &self,
        store: &std::sync::Mutex<super::privacy_sync::GuardedSyncStore<'_>>,
        arrival: super::reception_effects::ArrivalKind,
    ) -> bool {
        let conversations = store
            .lock()
            .expect("sync store lock")
            .take_received_conversations();
        // Release the adapter guard before reception acquires log/book owners.
        let received = !conversations.is_empty();
        self.dispatch_received_conversations(conversations, arrival);
        received
    }

    fn dispatch_received_conversations(
        &self,
        conversations: std::collections::HashSet<ConversationId>,
        arrival: super::reception_effects::ArrivalKind,
    ) {
        let context = match arrival {
            super::reception_effects::ArrivalKind::Live => "live",
            super::reception_effects::ArrivalKind::CatchUp => "catch_up",
            super::reception_effects::ArrivalKind::HistorySync => "history_sync",
        };
        for conversation in conversations {
            self.emit_new_messages(conversation);
            self.process_channel_reception(conversation, context);
            self.process_file_events_reception(conversation, context);
            self.process_profile_events(conversation);
        }
    }

    /// Open and surface any new `FileManifest` events in `conv`. Channel manifests
    /// open with the channel group key; DM manifests with the DM sealed-box (the
    /// author's X25519 from the roster). A no-op for conversations with no new
    /// manifest events. Own manifests are skipped (the sender already knows).
    pub(in crate::node) fn process_file_events(&self, conv: ConversationId) {
        self.process_file_events_reception(conv, "live");
    }

    /// Return whether the next conversation can advance another discovery page.
    fn discover_file_receives(&self) -> Result<bool, NodeError> {
        const PAGE: usize = 128;
        #[cfg(test)]
        file_recovery_tests::DISCOVERY_PASSES.set(file_recovery_tests::DISCOVERY_PASSES.get() + 1);
        let files = self.files.lock().expect("files lock").clone();
        let (after, pending) = files.receive_scan()?;
        if !pending {
            return Ok(false);
        }
        let headers = self
            .log
            .lock()
            .expect("log lock")
            .repository()?
            .committed_headers_page(after, PAGE)?;
        files.discover_receives(
            after,
            &headers,
            Author::from_ed25519(self.identity.public().ed25519_pub),
        )?;
        Ok(headers.len() == PAGE)
    }

    pub(in crate::node) fn retry_file_receives(&self) {
        let result = (|| -> Result<(), NodeError> {
            let mut more = self.discover_file_receives()?;
            if let Some(channel) = self.pending_channel_file() {
                self.process_channel_file_reception(channel, "catch_up")?;
            }
            let conversations = self
                .files
                .lock()
                .expect("files lock")
                .receive_conversations()?;
            // Share only this pass's empty tail. A full page retains the
            // previous work allowance. Live calls, subsequent turns and the
            // producer's scheduling check observe new commits independently.
            for conversation in conversations {
                let result = (|| {
                    if more {
                        more = self.discover_file_receives()?;
                    }
                    self.process_discovered_file_events(conversation, "catch_up")
                })();
                Self::report_file_reception(result);
            }
            Ok(())
        })();
        if let Err(error) = result {
            log::warn!("file receive discovery deferred: {error}");
        }
    }

    pub(in crate::node) fn process_file_events_reception(
        &self,
        conv: ConversationId,
        context: &'static str,
    ) {
        Self::report_file_reception(self.process_file_events_reception_turn(conv, context));
    }

    fn report_file_reception(result: Result<(), NodeError>) {
        if let Err(error) = result {
            log::warn!("process_file_events_reception deferred after storage failure: {error}");
        }
    }

    fn process_file_events_reception_turn(
        &self,
        conv: ConversationId,
        context: &'static str,
    ) -> Result<(), NodeError> {
        self.discover_file_receives()?;
        self.process_discovered_file_events(conv, context)
    }

    fn process_discovered_file_events(
        &self,
        conv: ConversationId,
        context: &'static str,
    ) -> Result<(), NodeError> {
        (|| -> Result<(), NodeError> {
            let is_channel = self
                .channels
                .lock()
                .expect("channels lock")
                .state(&conv)
                .is_some();
            if is_channel {
                // Rotate a fixed generic-discovery page even when channel keys
                // are unavailable, so other conversations retain a fair turn.
                self.files.lock().expect("files lock").receive_candidates(
                    conv,
                    8,
                    8 * 1024 * 1024,
                )?;
                return self.process_channel_file_reception(conv, context);
            }
            let candidates = self.files.lock().expect("files lock").receive_candidates(
                conv,
                128,
                8 * 1024 * 1024,
            )?;
            if candidates.is_empty() {
                // Release the file-book guard before completion re-enters it.
                let known_file = self.files.lock().expect("files lock").contains_file(conv)?;
                if known_file && self.persist_media_if_complete(conv) {
                    self.note_file_change();
                }
                return Ok(());
            }
            for id in candidates {
                let selected = match self.log.lock().expect("log lock").get(&id) {
                    Err(LogError::ConversationRetiring) => None,
                    result => result?,
                };
                let Some(event) = selected else {
                    self.files.lock().expect("files lock").forget_receive(id)?;
                    continue;
                };
                if self
                    .account_suppression
                    .lock()
                    .expect("suppression lock")
                    .contains(conv, event.id)?
                    || self.files.lock().expect("files lock").processed(event.id)?
                {
                    continue;
                }
                let Some(proof) = self.historical_author(event.author.ed25519_pub()) else {
                    continue;
                };
                if self.certified_sibling(&proof.public())
                    || !self.personal_peer_allowed(&proof.public(), Some(&proof))
                    || conv
                        != super::conversation::dm_conversation_id(
                            &self.identity.public(),
                            &proof.public(),
                        )
                {
                    continue;
                }
                let Ok(plaintext) =
                    crate::dm::open(&self.identity, &proof.x25519_pub, &event.ciphertext)
                else {
                    continue;
                };
                if self.recipient_expired(&plaintext, event.id, event.wall_clock) {
                    self.files
                        .lock()
                        .expect("files lock")
                        .mark_processed(event.id)?;
                    continue;
                }
                let Some(manifest) = super::files::validated_manifest(&plaintext) else {
                    continue;
                };
                if !self.files.lock().expect("files lock").accepts(&manifest)? {
                    continue;
                }
                let erased = self
                    .delivery
                    .lock()
                    .expect("delivery lock")
                    .manifest_event_erased(event.id);
                if erased {
                    // The durable erasure follows this signed event across
                    // account aliases. Retire its ticket with the processing
                    // marker so rediscovery cannot reopen the same manifest.
                    self.files
                        .lock()
                        .expect("files lock")
                        .mark_processed(event.id)?;
                    continue;
                }
                let my_account = self.account.account_id();
                let host_conv = match proof.account_id() {
                    Some(account) if account != my_account => {
                        account_conversation_id(&my_account, &account)
                    }
                    _ => conv,
                };
                let entry = super::received_log::ReceivedEntry {
                    event_id: event.id,
                    conversation: host_conv,
                    from: event.author.user_id(),
                    wall_clock: event.wall_clock,
                    plaintext,
                };
                // The existing direct-delivery journal owns publication after
                // durable FILES/body/effect installation and receiver recovery.
                self.accept_manifest_event(&event, &proof, entry)?;
                if let Err(error) = self.complete_sticker_aliases(manifest.file_conv()) {
                    log::warn!("sticker completion deferred: {error}");
                }
            }
            Ok(())
        })()
    }

    /// Fetch chunks for any file we've surfaced a manifest for but don't fully hold yet,
    /// pulling DIRECTLY from connected peers. The post-office drain covers file convs only
    /// when a post office exists; on a plain peer-to-peer LAN the sender's one-shot push is
    /// otherwise the only delivery, so a push that missed (discovery race) would leave the
    /// recipient stuck at 0 chunks. Best-effort + idempotent: a complete file is dropped
    /// from the pending set; an unreachable peer is just skipped and retried next tick.
    /// Fetch only from the signed sender or accepted sharing members. Work is
    /// bounded across files and sources; an unresponsive holder cannot pin the queue.
    /// Test-only DM-manifest sync. Pulls the DM conversation directly and
    /// processes file manifests, bypassing background discovery timing.
    #[doc(hidden)]
    /// Test-only: flush one outgoing file card by its file conversation.
    pub async fn test_flush_file_by_conv(
        self: &std::sync::Arc<Self>,
        conv: crate::eventlog::ConversationId,
    ) {
        let cards = {
            let delivery = self.delivery.lock().expect("delivery lock");
            delivery.cards_for_file(conv);
            let scanned: Vec<_> = delivery
                .file_cards()
                .filter(|card| card.file_conversation == conv)
                .cloned()
                .collect();
            scanned
        };
        for card in cards {
            self.flush_file_delivery(card.id).await;
        }
    }

    pub async fn test_sync_dm_manifest(
        self: &std::sync::Arc<Self>,
        peer: &crate::discovery::PeerRecord,
    ) -> Result<(), super::session::SessionError> {
        let conv = super::conversation::dm_conversation_id(&self.identity.public(), &peer.public);
        self.deliver_direct(peer, conv).await?;
        self.process_file_events(conv);
        Ok(())
    }

    /// Test-only convenience: resolve a peer by user ID and sync the DM manifest.
    #[doc(hidden)]
    pub async fn test_sync_dm_manifest_by_user_id(
        self: &std::sync::Arc<Self>,
        user_id: &str,
    ) -> Result<(), super::session::SessionError> {
        let peer = self
            .routing_peer(user_id)
            .ok_or(super::session::SessionError::ResourceUnavailable)?;
        self.test_sync_dm_manifest(&peer).await
    }

    pub async fn pull_pending_files(&self) {
        tokio::join!(
            self.pull_pending_files_direct(),
            self.retry_group_file_delivery()
        );
    }
    pub(super) async fn pull_pending_files_direct(&self) {
        tokio::join!(
            self.pull_pending_files_with_inventory_limit(super::session::MAX_HAVE_IDS_TOTAL),
            self.flush_plain_custody_withdrawals(),
        );
    }

    async fn pull_direct_file(
        &self,
        manifest: &crate::file::AnyManifest,
        cursor: usize,
    ) -> Result<bool, super::session::raw_file::NativePullFailure> {
        use super::session::raw_file::{self, NativePullFailure};
        use futures_util::stream::{FuturesUnordered, StreamExt};
        let file = manifest.file_conv();
        let Some((_, _, offer, source)) = self
            .incoming_offer(file, None, None)
            .map_err(|_| NativePullFailure::LocalStorage)?
        else {
            return Ok(false);
        };
        if self
            .attachment_consent_for_peer(file, offer, &source)
            .map_err(|_| NativePullFailure::LocalStorage)?
            != super::attachment_consent::ReceiveDecision::Accepted
        {
            return Err(NativePullFailure::AuthorizationChanged);
        }
        let parent = self
            .log
            .lock()
            .expect("log lock")
            .event_conversation(&offer)
            .map_err(|_| NativePullFailure::LocalStorage)?;
        let group_seed_page = parent.map_or(0, |channel| {
            self.plain_group_seed_page(channel, &source, manifest.chunk_count())
        });
        use mesh_talk_protocol::plain_custody::Frame;
        let original = self
            .routing_peer(&source.user_id())
            .filter(|peer| peer.public == source);
        let (replicas, failure) = match self.file_recovery_sources(file, cursor, None) {
            Ok(replicas) => (replicas, None),
            Err(_) => (Vec::new(), Some(NativePullFailure::LocalStorage)),
        };
        let manifest_digest: Option<[u8; 32]> = {
            use sha2::Digest;
            self.received_files
                .lock()
                .expect("received files lock")
                .entry(offer)
                .map_err(|_| NativePullFailure::LocalStorage)?
                .and_then(|row| {
                    crate::file::snapshot_layout::custody_manifest(&row.plaintext)
                        .map(|public| sha2::Sha256::digest(public.as_ref()).into())
                })
        };
        let direct = original
            .into_iter()
            .chain(replicas.into_iter().filter(|peer| peer.public != source))
            .take(2)
            .map(|peer| (false, peer));
        let mut relays = self.post_office_drain_candidates();
        if !relays.is_empty() {
            let offset = cursor % relays.len();
            relays.rotate_left(offset);
        }
        let relays = relays.into_iter().take(2).map(|peer| (true, peer));
        let current = || {
            self.attachment_consent_for_peer(file, offer, &source)
                .is_ok_and(|value| value == super::attachment_consent::ReceiveDecision::Accepted)
        };
        let connect_source = |(relay, peer): (bool, PeerRecord)| {
            let source = &source;
            let current = &current;
            async move {
                let public = peer.public.clone();
                let authorized = move || {
                    current()
                        && if relay {
                            self.relay_receive_allowed(&public)
                        } else {
                            public == *source
                                || self.network_assistance().receive_files
                                    && parent.is_some_and(|channel| {
                                        self.plain_group_replica_current(channel, &public)
                                            .unwrap_or(false)
                                    })
                        }
                };
                if !authorized() {
                    return Err(NativePullFailure::AuthorizationChanged);
                }
                let dial = || async {
                    self.privacy_dial(peer.addr, &peer.public)
                        .await
                        .map_err(|error| NativePullFailure::from(SessionError::from(error)))
                };
                let mut channel = dial().await?;
                let (preface, feedback) = if relay {
                    let Some(digest) = manifest_digest else {
                        return Ok(None);
                    };
                    match raw_file::request_custody(
                        &mut channel,
                        &Frame::Fetch {
                            file: *file.as_bytes(),
                            manifest_digest: digest,
                        },
                    )
                    .await?
                    {
                        Frame::Admitted => {}
                        Frame::Unavailable => return Ok(None),
                        _ => return Err(NativePullFailure::RouteInterrupted),
                    }
                    (raw_file::read_fetch_offer(&mut channel, file).await?, false)
                } else {
                    match raw_file::request_fetch(&mut channel, file, true).await {
                        Ok(offer) => (offer, true),
                        Err(_) if authorized() => {
                            // An older responder closes on the optional fetch.
                            // Reconcile on a fresh channel to the same authenticated peer.
                            drop(channel);
                            channel = dial().await?;
                            (
                                raw_file::request_fetch(&mut channel, file, false).await?,
                                false,
                            )
                        }
                        Err(_) => return Err(NativePullFailure::AuthorizationChanged),
                    }
                };
                Ok(Some(
                    raw_file::RangePeer::new(channel, preface, authorized).with_feedback(feedback),
                ))
            }
        };
        let mut attempts: FuturesUnordered<_> = direct.chain(relays).map(connect_source).collect();
        let mut failure = failure;
        let first = loop {
            match attempts.next().await {
                Some(Ok(Some(peer))) => break peer.with_group_seed_page(group_seed_page),
                Some(Ok(None)) => continue,
                Some(Err(error)) => failure = failure.max(Some(error)),
                None => return failure.map_or(Ok(false), Err),
            }
        };
        // The bounded dial and control futures stay owned by this receive.
        // Poll them beside the first lane until they settle or the file is complete.
        let others = attempts.filter_map(|attempt| std::future::ready(attempt.transpose()));
        let prior_failures = futures_util::stream::iter(failure.map(Err));
        let sources = prior_failures
            .chain(futures_util::stream::once(std::future::ready(Ok(first))))
            .chain(others);
        let store = super::raw_receive_store::NodeRawReceiveStoreWithManifest::new(
            self.storage.clone(),
            manifest.clone(),
        )
        .with_publication_guard(&self.raw_receive_claims);
        let Some(receive) = store.claim(&self.raw_receive_claims) else {
            return Ok(false);
        };
        let Some(permit) = self.runtime_work.admit() else {
            return Ok(false);
        };
        let advanced = std::sync::atomic::AtomicBool::new(false);
        let outcome = raw_file::receive_from_sources(
            sources,
            store,
            receive,
            permit,
            manifest.clone(),
            current,
            || {
                advanced.store(true, std::sync::atomic::Ordering::Relaxed);
                self.note_file_progress_change();
            },
        )
        .await;
        if advanced.into_inner() {
            self.file_pull_notify.notify_one();
        }
        outcome
    }

    pub(in crate::node) fn plain_group_replica_current(
        &self,
        channel: ConversationId,
        replica: &crate::identity::device::PublicIdentity,
    ) -> Result<bool, LogError> {
        let book = self.channels.lock().expect("channels lock");
        let Some(state) = book.state(&channel) else {
            return Ok(false);
        };
        let user = replica.user_id();
        Ok(self.channel_identity_is_current(state)?
            && state.is_accepted_member(&user)
            && state.members().contains(replica)
            && book.replica_enabled(channel, &user))
    }

    /// Preferred verified page for this group recipient. The allocator still
    /// claims every missing page and immediately falls back when a source
    /// lacks the preferred one. No assignments need to survive a restart.
    fn plain_group_seed_page(
        &self,
        channel: ConversationId,
        original: &crate::identity::device::PublicIdentity,
        chunks: u32,
    ) -> usize {
        use crate::file::verified_ranges::PAGE_CHUNKS;
        let pages = chunks.div_ceil(PAGE_CHUNKS) as usize;
        if pages < 2 || self.group_file_sharing_status().paused {
            return 0;
        }
        let own = self.identity.public();
        let book = self.channels.lock().expect("channels lock");
        let Some(state) = book.state(&channel) else {
            return 0;
        };
        if !state.is_accepted_member(&own.user_id())
            || !book.replica_enabled(channel, &own.user_id())
        {
            return 0;
        }
        state
            .members()
            .iter()
            .filter(|member| {
                *member != original
                    && member.ed25519_pub < own.ed25519_pub
                    && state.is_accepted_member(&member.user_id())
                    && book.replica_enabled(channel, &member.user_id())
            })
            .count()
            % pages
    }

    /// Wake both the receive producer and an in-flight pass after the durable
    /// queue accepts new demand. Progress-only mailbox and file wakes stay separate.
    pub(in crate::node) fn note_file_download_demand(&self, file: ConversationId) {
        self.file_download_demand
            .send_modify(|demand| demand.note(file));
        self.file_pull_notify.notify_one();
    }

    pub(super) async fn pull_pending_files_with_inventory_limit(&self, inventory_limit: usize) {
        if let Err(error) = self.pull_download_queue(inventory_limit, None).await {
            log::warn!("pull_pending_files deferred after storage failure: {error}");
        }
    }

    pub(super) async fn pull_pending_files_in_runtime(self: &Arc<Self>) -> FilePullCoverage {
        let (result, ()) = tokio::join!(
            self.pull_download_queue(super::session::MAX_HAVE_IDS_TOTAL, Some(self)),
            self.flush_plain_custody_withdrawals()
        );
        result.unwrap_or_else(|error| {
            log::warn!("pull_pending_files deferred after storage failure: {error}");
            FilePullCoverage::Partial
        })
    }

    async fn pull_download_queue(
        &self,
        inventory_limit: usize,
        runtime: Option<&Arc<Self>>,
    ) -> Result<FilePullCoverage, NodeError> {
        use futures_util::{StreamExt, future::Abortable, stream::FuturesUnordered};
        let Ok(_pull) = self.file_pull_gate.try_lock() else {
            return Ok(FilePullCoverage::Partial);
        };
        // Subscribe before observing the durable queue. Progress-only
        // notifications are separate from this attachment demand signal.
        let mut changes = self.file_download_demand.subscribe();
        // A notification racing this pass must invalidate even a late result.
        let epoch = runtime.map(|_| RepairEpoch {
            demand: changes.borrow().generation,
            network: *self.network_changes.borrow(),
        });
        let book = self.files.lock().expect("files lock").clone();
        let super::filebook::DownloadTurn {
            mut frontier,
            jobs: pending,
            has_more,
        } = self
            .attachment_consent
            .lock()
            .expect("consent lock")
            .begin_download_turn(&book)?;
        let mut coverage = if has_more {
            FilePullCoverage::Partial
        } else {
            FilePullCoverage::AllCandidates
        };
        let mut observed_end = frontier;
        let cursor = self
            .file_pull_cursor
            .fetch_add(8, std::sync::atomic::Ordering::Relaxed)
            / 8;
        let seen: std::collections::HashMap<_, _> = pending
            .iter()
            .map(|work| (work.file, work.revision))
            .collect();
        let mut pending: Vec<_> = pending
            .into_iter()
            .map(|work| DownloadJob::new(&book, work))
            .collect();
        pending.sort_by_key(|job| !job.short);
        let mut pending = std::collections::VecDeque::from(pending);
        let mut turns = FuturesUnordered::new();
        let mut active = Vec::with_capacity(DOWNLOAD_SLOTS);
        let mut observed = std::collections::VecDeque::new();
        let mut demand_available = true;
        let mut preempting = None;
        let mut next_preemption = tokio::time::Instant::now();
        loop {
            while active.len() < DOWNLOAD_SLOTS {
                let Some(job) = pending.pop_front() else {
                    break;
                };
                if job.wait_for_previous_receive {
                    next_preemption = tokio::time::Instant::now() + DOWNLOAD_BULK_RESUME_GRACE;
                }
                let file = job.work.file;
                let (abort, registration) = futures_util::future::AbortHandle::new_pair();
                active.push(ActiveDownload {
                    work: job.work,
                    short: job.short,
                    abort,
                });
                let book = &book;
                turns.push(async move {
                    let outcome = if let Some(runtime) = runtime {
                        let Some(permit) = runtime.runtime_work.admit() else {
                            return (file, Ok(Ok(FilePullCoverage::Partial)));
                        };
                        let runtime = Arc::clone(runtime);
                        let book = book.clone();
                        // Drive each file on its own tracked task. A blocking
                        // filesystem checkpoint cannot stall another file's
                        // state machine inside a single parent future.
                        let mut worker = tokio::task::JoinSet::new();
                        worker.spawn(permit.track(async move {
                            Abortable::new(
                                runtime.run_download_job(
                                    &book,
                                    job,
                                    cursor,
                                    inventory_limit,
                                    epoch,
                                ),
                                registration,
                            )
                            .await
                        }));
                        match worker.join_next().await.expect("download worker") {
                            Ok(outcome) => outcome,
                            Err(error) => {
                                Ok(Err(NodeError::File(format!("download worker: {error}"))))
                            }
                        }
                    } else {
                        let attempt =
                            self.run_download_job(book, job, cursor, inventory_limit, None);
                        Abortable::new(attempt, registration).await
                    };
                    (file, outcome)
                });
            }
            if active.is_empty() {
                break;
            }
            tokio::select! {
                Some((file, result)) = turns.next() => {
                    if preempting == Some(file) {
                        preempting = None;
                    }
                    let index = active
                        .iter()
                        .position(|turn| turn.work.file == file)
                        .expect("download completion belongs to an active turn");
                    let turn = active.remove(index);
                    match result {
                        Ok(Err(error)) => {
                            coverage = FilePullCoverage::Partial;
                            log::warn!("file receive deferred after storage failure: {error}");
                        }
                        Err(_) => {
                            // The original durable ticket is still pending.
                            // Give the promoted job first use of the slot, then
                            // resume this turn without waiting for another file.
                            let next = usize::from(pending.front().is_some_and(|job| job.short));
                            let mut job = DownloadJob::new(&book, turn.work);
                            job.wait_for_previous_receive = true;
                            pending.insert(next, job);
                        }
                        Ok(Ok(FilePullCoverage::Partial)) => coverage = FilePullCoverage::Partial,
                        Ok(Ok(FilePullCoverage::AllCandidates)) => {}
                    }
                }
                _ = tokio::time::sleep_until(next_preemption),
                    if preempting.is_none()
                        && active.len() == DOWNLOAD_SLOTS
                        && active.iter().all(|turn| !turn.short)
                        && pending.front().is_some_and(|job| job.short) =>
                {
                    // Keep the older bulk turn running. The displaced turn
                    // receives an uninterrupted grace period after it returns.
                    let turn = active.last().expect("occupied download slot");
                    preempting = Some(turn.work.file);
                    turn.abort.abort();
                }
                observe = async {
                    if !observed.is_empty() || frontier < observed_end {
                        tokio::task::yield_now().await;
                        false
                    } else {
                        let _ = changes.changed().await;
                        true
                    }
                }, if demand_available && !pending.front().is_some_and(|job| job.short) => {
                    // One watch notification may represent many commits. Page
                    // through its finite snapshot without losing the rest of
                    // a page when one small file becomes ready to schedule.
                    if observed.is_empty() {
                        let page = (|| -> Result<_, crate::eventlog::LogError> {
                            if observe {
                                observed_end = book.download_ticket_frontier()?;
                            }
                            book.download_ticket_page(frontier, observed_end)
                        })();
                        match page {
                            Ok((recent, next)) => {
                                observed.extend(recent);
                                frontier = next;
                            }
                            Err(error) => {
                                log::warn!("new download demand observation deferred: {error}");
                                coverage = FilePullCoverage::Partial;
                                demand_available = false;
                                continue;
                            }
                        }
                    }
                    while let Some(work) = observed.pop_front() {
                        if seen.get(&work.file).is_some_and(|&revision| revision >= work.revision)
                            || active.iter().any(|turn| turn.work.file == work.file)
                            || pending.iter().any(|job| job.work.file == work.file)
                        {
                            continue;
                        }
                        let job = DownloadJob::new(&book, work);
                        if !job.short || !matches!(
                            self.attachment_consent_status(work.file),
                            Ok(Some(super::attachment_consent::ReceiveDecision::Accepted))
                        ) {
                            continue;
                        }
                        pending.push_front(job);
                        break;
                    }
                }
            }
        }
        Ok(coverage)
    }

    async fn run_download_job(
        &self,
        book: &super::filebook::indexed::IndexedFileBook,
        job: DownloadJob,
        cursor: usize,
        inventory_limit: usize,
        epoch: Option<RepairEpoch>,
    ) -> Result<FilePullCoverage, NodeError> {
        if job.wait_for_previous_receive {
            self.raw_receive_claims
                .wait_until_released(job.work.file)
                .await;
        }
        let _slot = self
            .file_download_slots
            .acquire()
            .await
            .map_err(|_| NodeError::File("download admission closed".into()))?;
        let work = job.work;
        let Some((offer, source)) = self.accepted_download_source(work.file)? else {
            book.finish_download(work)?;
            return Ok(FilePullCoverage::AllCandidates);
        };
        let status = match job.manifest? {
            Some(manifest) if !manifest.transfer_mode().is_encrypted() => {
                self.pull_native_attachment(&manifest, cursor).await?
            }
            manifest => {
                let short_custody = manifest
                    .as_ref()
                    .is_some_and(|m| m.size() > crate::postoffice::LARGE_ATTACHMENT_BYTES);
                let repair = epoch.zip(manifest.as_ref()).map(|(mut epoch, manifest)| {
                    epoch.demand = self
                        .file_download_demand
                        .borrow()
                        .for_pass(work.file, epoch.demand);
                    // Only small cached media can pace an inconclusive attempt.
                    // Larger files need an empty window and an unchanged fallback.
                    let pace_cached_media =
                        !short_custody && super::media_store::manifest_is_media(manifest);
                    (epoch, pace_cached_media)
                });
                self.pull_encrypted_attachment(
                    EncryptedDownload {
                        work,
                        offer,
                        source,
                        short_custody,
                        admission: if job.short {
                            super::session_pool::AuthenticationAdmission::Receive
                        } else {
                            super::session_pool::AuthenticationAdmission::Backpressure
                        },
                        repair,
                    },
                    cursor,
                    inventory_limit,
                )
                .await?
            }
        };
        if status.complete {
            book.finish_download(work)?;
        }
        if status.notify {
            self.note_file_change();
        }
        Ok(status.coverage)
    }

    async fn pull_native_attachment(
        &self,
        manifest: &crate::file::AnyManifest,
        cursor: usize,
    ) -> Result<AttachmentPullStatus, NodeError> {
        if self.file_ready_to_save(manifest.file_conv())? {
            return Ok(AttachmentPullStatus {
                complete: true,
                notify: false,
                coverage: FilePullCoverage::AllCandidates,
            });
        }
        self.check_attachment_space(manifest)?;
        let complete = if manifest.uses_verified_ranges() {
            match self.pull_direct_file(manifest, cursor).await {
                Ok(complete) => complete,
                Err(failure) => {
                    if failure == super::session::raw_file::NativePullFailure::LocalStorage {
                        self.note_file_progress_change();
                    }
                    self.observe_native_pull_failure(failure);
                    false
                }
            }
        } else {
            false
        };
        Ok(AttachmentPullStatus {
            complete,
            notify: complete,
            coverage: if complete {
                FilePullCoverage::AllCandidates
            } else {
                FilePullCoverage::Partial
            },
        })
    }

    /// UI progress also counts exportable group or account copies. A receiver
    /// still needs the original signed chunks to establish its own completion.
    /// A concurrent verified save can reclaim them while a pull is in flight.
    fn encrypted_receive_progress(
        &self,
        file: ConversationId,
    ) -> Result<Option<FileProgress>, NodeError> {
        Ok(self.encrypted_receive_state(file)?.0)
    }

    pub(super) fn has_verified_media(&self, file: ConversationId) -> bool {
        self.media.contains(file) && self.has_verified_file_completion(file)
    }

    fn encrypted_receive_state(
        &self,
        file: ConversationId,
    ) -> Result<(Option<FileProgress>, bool), NodeError> {
        let Some(manifest) = self.active_attachment_manifest(file)? else {
            return Ok((None, false));
        };
        let mut progress = self.retained_attachment_progress(&manifest)?;
        let cached = progress.done < progress.total
            && manifest.transfer_mode().is_encrypted()
            && self.media.path_for(file, manifest.name()).is_file();
        if cached && self.has_verified_file_completion(file) {
            progress.done = progress.total;
        }
        Ok((Some(progress), cached))
    }

    fn select_file_repairs(
        &self,
        work: super::filebook::FileDownload,
        input: RepairInput,
        candidates: &mut Vec<PeerRecord>,
        now: std::time::Instant,
    ) -> Vec<RepairAttempt> {
        let mut attempts = Vec::with_capacity(candidates.len());
        // The usual source selector has already rotated and capped this page
        // at three peers. Snapshot recovery before taking the schedule lock.
        candidates.retain(|peer| {
            let key = (work.file, peer.public.ed25519_pub);
            let recovered = self
                .roster
                .lock()
                .expect("roster lock")
                .last_direct_repair(&peer.public.user_id());
            let source = RepairSource {
                input,
                revision: work.revision,
                exchange_key: peer.public.x25519_pub,
                account: peer.account_id.clone(),
                route: RepairRoute::capture(peer, recovered, now),
            };
            let mut retries = self
                .file_source_retries
                .lock()
                .expect("file source retries");
            if !retries.ready(&key, &source, now) {
                return false;
            }
            // Do not delay the producer's first 500 ms publication repair.
            let delay = if retries.status(&key).is_none() || retries.routes_changed(&key, &source) {
                Duration::from_millis(500)
            } else if input.cached_media {
                Duration::from_secs(60)
            } else {
                // Use the ordinary interval as the floor after the publication grace.
                Duration::from_secs(super::participant_runtime::FILE_PULL_INTERVAL_SECS)
            };
            attempts.push(RepairAttempt {
                key,
                source,
                delay,
                confirmed_empty: false,
            });
            true
        });
        attempts
    }

    async fn pull_encrypted_attachment(
        &self,
        download: EncryptedDownload,
        cursor: usize,
        inventory_limit: usize,
    ) -> Result<AttachmentPullStatus, NodeError> {
        use futures_util::stream::{self, StreamExt};
        let EncryptedDownload {
            work,
            offer,
            source,
            short_custody,
            admission,
            repair,
        } = download;
        let fc = work.file;
        if self.local_media_recovery_complete(fc)? {
            let progressed = match self.complete_sticker_aliases(fc) {
                Ok(progressed) => progressed,
                Err(error) => {
                    log::warn!("sticker completion deferred: {error}");
                    return Ok(AttachmentPullStatus::default());
                }
            };
            let pending = self.pending_sticker_aliases(fc)?;
            if !pending {
                self.commit_file_completion(fc, &[])?;
            }
            if progressed || !pending {
                return Ok(AttachmentPullStatus {
                    complete: !pending,
                    notify: false,
                    coverage: FilePullCoverage::AllCandidates,
                });
            }
        }
        let (initial, cached) = self.encrypted_receive_state(fc)?;
        let mut attempts = Vec::new();
        let mut coverage = FilePullCoverage::AllCandidates;
        if initial.is_none_or(|p| p.done < p.total) {
            let (mut candidates, page) = match self.file_recovery_page(fc, cursor, Some(&source)) {
                Ok(candidates) => candidates,
                Err(error) => {
                    log::warn!("file recovery deferred: {error}");
                    return Ok(AttachmentPullStatus::default());
                }
            };
            // A short-custody fallback selects its own office independently.
            coverage = if short_custody {
                FilePullCoverage::Partial
            } else {
                page
            };
            let signed_author = Author::from_ed25519(source.ed25519_pub);
            if let (Some((epoch, media)), Some(progress)) = (repair, initial)
                && (progress.total as usize <= inventory_limit || (cached && media))
            {
                attempts = self.select_file_repairs(
                    work,
                    RepairInput {
                        epoch,
                        author: signed_author,
                        retained: progress.done,
                        cached_media: cached && media,
                    },
                    &mut candidates,
                    std::time::Instant::now(),
                );
            }
            // An empty direct page has no bearing on the independent office.
            // Only check disk space for a transfer that is still eligible.
            if (candidates.is_empty() && !short_custody)
                || !self.encrypted_attachment_receive_available(fc)?
            {
                return Ok(AttachmentPullStatus {
                    coverage,
                    ..Default::default()
                });
            }
            let range_required = initial
                .as_ref()
                .is_some_and(|progress| progress.total as usize > inventory_limit);
            let mut received = initial.map(|progress| progress.done);
            // A replica can hold the original author's signed
            // blocks even though it did not issue its own offer.
            let source_count = candidates.len() as u32;
            let round = ChunkRound::default();
            let round = &round;
            let mut pulls = stream::iter(candidates)
                .map(|peer| {
                    tokio::time::timeout(
                        super::delivery_runtime::FILE_EXCHANGE_TIMEOUT,
                        self.pull_encrypted_attachment_source(
                            peer,
                            fc,
                            signed_author,
                            (source_count, round),
                            range_required,
                            admission,
                        ),
                    )
                })
                .buffer_unordered(2);
            while let Some(result) = pulls.next().await {
                // A failed, cancelled, or unpolled lane gives no evidence about
                // its chunks. A concurrent advance is checked after every lane.
                if let Ok(Some(empty)) = result
                    && let Some(attempt) = attempts.iter_mut().find(|a| a.key == empty.key)
                {
                    attempt.confirmed_empty = true;
                    if let Some(route) = empty.authenticated {
                        attempt.source.route = route;
                    }
                } else {
                    // A returning route may be busy or temporarily unavailable.
                    // Keep its prompt follow-up unless the round proves empty.
                    coverage = FilePullCoverage::Partial;
                }
                let progress = self.encrypted_receive_progress(fc)?;
                let next = progress.as_ref().map(|progress| progress.done);
                if next > received {
                    self.note_file_change();
                    // New chunks justify a prompt continuation; an
                    // unchanged/failed peer attempt must not reset backoff.
                    self.file_pull_notify.notify_one();
                }
                received = next;
                if progress.is_some_and(|p| p.done >= p.total) {
                    break;
                }
            }
            drop(pulls);
            if let Err(error) = self.retry_round_file_chunks(fc, round) {
                log::debug!("staged signed chunks deferred: {error}");
            }
            if short_custody
                && self
                    .encrypted_receive_progress(fc)?
                    .is_some_and(|p| p.done < p.total)
            {
                self.pull_short_attachment_from_post_office(fc, offer, &source, cursor)
                    .await?;
                if self.encrypted_receive_progress(fc)?.map(|p| p.done) > received {
                    self.note_file_change();
                    self.file_pull_notify.notify_one();
                }
            }
        }
        let (progress, cached) = self.encrypted_receive_state(fc)?;
        if progress.is_some_and(|p| p.done >= p.total) {
            let saved = self.persist_media_if_complete(fc);
            let managed = self
                .files
                .lock()
                .expect("files lock poisoned")
                .manifest(fc)?
                .as_ref()
                .is_some_and(super::media_store::manifest_is_media);
            let complete = !managed || self.local_media_recovery_complete(fc)?;
            // Incomplete media remains queued for a real change or the repair deadline.
            return Ok(AttachmentPullStatus {
                complete,
                notify: saved || complete,
                coverage: FilePullCoverage::AllCandidates,
            });
        }
        // Only a finished, unchanged turn earns a delay. A skip, cancellation,
        // failed progress read or advance cannot move a deadline forward.
        if !attempts.is_empty()
            && let Some(progress) = progress
        {
            let now = std::time::Instant::now();
            let mut retries = self
                .file_source_retries
                .lock()
                .expect("file source retries");
            for attempt in attempts {
                attempt.record_result(&mut retries, progress.done, cached, now);
            }
        }
        Ok(AttachmentPullStatus {
            coverage,
            ..Default::default()
        })
    }

    // A fresh handshake can publish its own recovery wake. Cover only the
    // endpoint we actually reached and only observations before the probe.
    fn authenticated_file_route(
        &self,
        selected: &PeerRecord,
        connected: std::net::SocketAddr,
    ) -> Option<RepairRoute> {
        if connected != selected.addr {
            return None;
        }
        let id = selected.public.user_id();
        let roster = self.roster.lock().expect("roster lock");
        let peer = roster.get(&id)?;
        if peer.public != selected.public
            || peer.account_id != selected.account_id
            || peer.post_office
            || peer.addr != connected
        {
            return None;
        }
        let recovered = roster.last_direct_repair(&id);
        // Fold in only this handshake's extra provenance. A different route
        // learned during the dial must still compare unequal at the next wake.
        let confirmed = peer
            .routes
            .iter()
            .find(|route| {
                route.addr == connected
                    && route.source == crate::discovery::roster::RouteSource::Authenticated
            })?
            .clone();
        drop(roster);
        let mut observed = selected.clone();
        observed.routes.push(confirmed);
        Some(RepairRoute::capture(
            &observed,
            recovered,
            std::time::Instant::now(),
        ))
    }

    async fn pull_encrypted_attachment_source(
        &self,
        peer: PeerRecord,
        fc: ConversationId,
        signed_author: Author,
        lane: (u32, &ChunkRound),
        range_required: bool,
        admission: super::session_pool::AuthenticationAdmission,
    ) -> Option<EmptyFileSource> {
        #[cfg(test)]
        self.trace_account_client(&peer.public, || "signed_attachment_source".into());
        let dial = || self.privacy_sync_dial_with_admission(peer.addr, &peer.public, admission);
        let (source_count, _) = lane;
        let Ok((mut channel, mut reused)) = dial().await else {
            return None;
        };
        use super::attachment_consent::AttachmentPeerRole;
        let offered_manifest = match self.attachment_peer_role(fc, channel.peer_identity()) {
            Ok(AttachmentPeerRole::Blocked) => return None,
            Ok(AttachmentPeerRole::Replica) => None,
            Ok(AttachmentPeerRole::Sender(manifest)) => Some(manifest),
            Err(error) => {
                log::warn!("attachment consent lookup deferred: {error}");
                return None;
            }
        };
        let store = self.sync_store(channel.peer_identity());
        if let Some(manifest) = offered_manifest
            && self
                .exchange_file_message_identities(&mut channel, vec![(fc, manifest)], vec![])
                .await
                .is_err()
        {
            drop(channel);
            let Ok(reconnected) = dial().await else {
                return None;
            };
            (channel, reused) = reconnected;
        }
        let sticker_offer = match self.sticker_recovery_offer(fc, &peer.public) {
            Ok(offer) => offer,
            Err(error) => {
                log::warn!("sticker recovery deferred: {error}");
                return None;
            }
        };
        if let Some(manifest) = sticker_offer {
            match super::session::request_sticker_file_proof(&mut channel, fc, manifest).await {
                Ok(Some(headers)) => {
                    use crate::eventlog::sync::SyncStore;
                    if let Err(error) = store
                        .lock()
                        .expect("sync store lock")
                        .sticker_file_consent(&fc, &manifest, headers)
                    {
                        log::warn!("sticker consent deferred: {error}");
                        return None;
                    }
                    if self.has_verified_media(fc)
                        && match self.pending_sticker_aliases(fc) {
                            Ok(pending) => !pending,
                            Err(error) => {
                                log::warn!("sticker completion deferred: {error}");
                                return None;
                            }
                        }
                    {
                        self.recycle_sync_channel(channel);
                        return None;
                    }
                }
                Ok(None) => {}
                Err(_) => {
                    drop(channel);
                    let Ok(reconnected) = dial().await else {
                        return None;
                    };
                    (channel, reused) = reconnected;
                    if !matches!(
                        self.attachment_consent_status(fc),
                        Ok(Some(super::attachment_consent::ReceiveDecision::Accepted))
                    ) {
                        return None;
                    }
                }
            }
        }
        let authenticated = if !range_required && !reused {
            channel
                .tcp_peer_addr()
                .ok()
                .and_then(|addr| self.authenticated_file_route(&peer, addr))
        } else {
            None
        };
        let mut empty_window = false;
        if !range_required || source_count > 1 {
            match self
                .pull_signed_file_turn(&mut channel, &store, fc, signed_author, lane)
                .await
            {
                Ok(SignedPull::Advanced) => {
                    self.recycle_sync_channel(channel);
                    return None;
                }
                Ok(SignedPull::EmptyWindow) => empty_window = true,
                Ok(SignedPull::Unchanged) => {}
                Err(error) => {
                    log::debug!("signed chunk request deferred: {error}");
                    drop(channel);
                    let Ok((reconnected, _)) = dial().await else {
                        return None;
                    };
                    channel = reconnected;
                }
            }
            if !matches!(
                self.attachment_consent_status(fc),
                Ok(Some(super::attachment_consent::ReceiveDecision::Accepted))
            ) {
                return None;
            }
            if self.encrypted_receive_progress(fc).is_ok_and(|progress| {
                progress.is_some_and(|progress| progress.done >= progress.total)
            }) {
                self.recycle_sync_channel(channel);
                return None;
            }
        }
        if range_required {
            let store = self.pull_sync_store(channel.peer_identity());
            if let Ok(complete) =
                super::session::request_large_file_turn(&mut channel, &store, fc, None).await
            {
                self.recycle_sync_channel(channel);
                if !complete {
                    self.file_pull_notify.notify_one();
                }
            }
            return None;
        }
        // Empty only describes the requested slots. Keep legacy reconciliation
        // and require a completed, unchanged exchange before delaying this peer.
        let report = super::session::request_file_round_paged(&mut channel, &store, fc)
            .await
            .ok()?;
        self.recycle_sync_channel(channel);
        (empty_window && report.applied == 0).then_some(EmptyFileSource {
            key: (fc, peer.public.ed25519_pub),
            authenticated,
        })
    }

    async fn pull_signed_file_turn(
        &self,
        channel: &mut SecureChannel<TcpStream>,
        store: &std::sync::Mutex<super::privacy_sync::GuardedSyncStore<'_>>,
        file: ConversationId,
        author: Author,
        lane: (u32, &ChunkRound),
    ) -> Result<SignedPull, SessionError> {
        let (sources, round) = lane;
        let max_window = SIGNED_PULL_AVAILABILITY_LIMIT / sources;
        let mut window = if sources == 1 {
            max_window
        } else {
            SIGNED_PULL_MULTI_SOURCE_WINDOW
        };
        let mut outcome = SignedPull::Unchanged;
        for _ in 0..SIGNED_PULL_WINDOWS_PER_TURN {
            let started = tokio::time::Instant::now();
            let step = self
                .try_pull_signed_file_chunk(channel, store, file, author, (sources, round), window)
                .await?;
            if step != SignedPull::Advanced {
                if outcome == SignedPull::Unchanged {
                    return Ok(step);
                }
                break;
            }
            outcome = SignedPull::Advanced;
            window = crate::file::next_receive_window(
                window as usize,
                max_window as usize,
                started.elapsed(),
            ) as u32;
        }
        Ok(outcome)
    }

    async fn try_pull_signed_file_chunk<
        IO: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
    >(
        &self,
        channel: &mut crate::transport::SecureChannel<IO>,
        store: &std::sync::Mutex<super::privacy_sync::GuardedSyncStore<'_>>,
        file: ConversationId,
        author: Author,
        lane: (u32, &ChunkRound),
        window: u32,
    ) -> Result<SignedPull, SessionError> {
        let Some(progress) = self
            .encrypted_receive_progress(file)
            .map_err(|_| SessionError::UnexpectedMessage)?
        else {
            return Ok(SignedPull::Unchanged);
        };
        if progress.done >= progress.total {
            return Ok(SignedPull::Unchanged);
        }
        // Progress already validated the live manifest for this window.
        // Recheck the original author's prefix before each network wait.
        let Some((base, _)) = self.signed_attachment_prefix(file, author, progress.total)? else {
            // Irregular retained history needs ordinary range reconciliation.
            return Ok(SignedPull::Unchanged);
        };
        let (source_count, round) = lane;
        let claims = &round.claims;
        let count = progress
            .total
            .saturating_sub(base)
            .min((source_count * window).min(SIGNED_PULL_AVAILABILITY_LIMIT));
        if count == 0 {
            return Ok(SignedPull::Unchanged);
        }
        let Some(availability) =
            super::session::request_signed_chunk_availability(channel, file, author, base, count)
                .await?
        else {
            return Ok(SignedPull::Unchanged);
        };
        let empty = !availability.iter().any(|&present| present);
        let mut requested = Vec::with_capacity(window as usize);
        // Prefer the earliest available run so its signed records can share
        // a durable write. The round still gives each chunk a single owner.
        for offset in 0..count {
            if requested.len() == window as usize {
                break;
            }
            if !availability[offset as usize] {
                continue;
            }
            let index = base + offset;
            let key = (author, index);
            let pending_key = (index, *author.ed25519_pub());
            if round
                .pending
                .lock()
                .expect("pending chunk lock")
                .contains_key(&pending_key)
            {
                continue;
            }
            if !claims.lock().expect("chunk claims lock").insert(key) {
                continue;
            }
            let claim = ChunkClaim {
                claims,
                key,
                _flight: self.signed_downloads.track(file, author, index),
            };

            if self
                .log
                .lock()
                .expect("log lock")
                .repository()?
                .authored_header(&file, author, u64::from(index) + 1)?
                .is_some_and(|header| header.kind == EventKind::Message)
            {
                continue;
            }
            if !matches!(
                self.attachment_consent_status(file)?,
                Some(super::attachment_consent::ReceiveDecision::Accepted)
            ) {
                break;
            }
            requested.push(claim);
        }
        // A bounded window uses the existing per-chunk frames but sends the
        // requests together, so a large transfer does not pay an RTT per chunk.
        for claim in &requested {
            super::session::send_signed_chunk_request(channel, file, author, claim.key.1).await?;
        }
        let peer = channel.peer_identity().clone();
        let batch = crate::eventlog::repository::STAGING_BATCH;
        let mut buffered = Vec::with_capacity(batch);
        let mut flush_at = None;
        for claim in &requested {
            let mut read = std::pin::pin!(super::session::read_signed_chunk_response(
                channel,
                file,
                author,
                claim.key.1,
            ));
            let response = if let Some(deadline) = flush_at {
                match tokio::time::timeout_at(deadline, read.as_mut()).await {
                    Ok(response) => response,
                    Err(_) => {
                        // A slow or interrupted peer must leave a usable prefix.
                        // Retain the partially read frame while syncing this window.
                        self.commit_signed_file_window(store, file, round, &peer, &mut buffered)?;
                        flush_at = None;
                        read.await
                    }
                }
            } else {
                read.await
            };
            let event = match response {
                Ok(Some(event)) => event,
                Ok(None) => continue,
                Err(error) => {
                    self.commit_signed_file_window(store, file, round, &peer, &mut buffered)?;
                    return Err(error);
                }
            };
            buffered.push(event);
            if buffered.len() == batch {
                self.commit_signed_file_window(store, file, round, &peer, &mut buffered)?;
                flush_at = None;
            } else if flush_at.is_none() {
                flush_at =
                    Some(tokio::time::Instant::now() + super::session::SIGNED_FILE_FLUSH_AFTER);
            }
        }
        self.commit_signed_file_window(store, file, round, &peer, &mut buffered)?;
        self.retry_round_file_chunks(file, round)?;
        self.encrypted_receive_progress(file)
            .map(|current| match current {
                Some(current) if current.done > progress.done => SignedPull::Advanced,
                Some(current) if empty && current.done == progress.done => SignedPull::EmptyWindow,
                _ => SignedPull::Unchanged,
            })
            .map_err(|_| SessionError::UnexpectedMessage)
    }

    fn commit_signed_file_window(
        &self,
        store: &std::sync::Mutex<super::privacy_sync::GuardedSyncStore<'_>>,
        file: ConversationId,
        round: &ChunkRound,
        peer: &crate::identity::device::PublicIdentity,
        events: &mut Vec<Event>,
    ) -> Result<(), SessionError> {
        use crate::eventlog::sync::network::NetworkSyncStore;
        if events.is_empty() {
            return Ok(());
        }
        let batched = store
            .lock()
            .expect("sync store lock")
            .try_ingest_file_window(events);
        match batched {
            Ok(true) => {
                self.remember_direct_attachment_chunks(
                    events.iter().map(|event| (event.author, event.id)),
                );
                events.clear();
                return self.retry_round_file_chunks(file, round);
            }
            Ok(false) => {}
            // A bad or out-of-order record must not discard its valid neighbors.
            Err(error) if error.is_peer_rejection() => {}
            Err(error) => return Err(error.into()),
        }
        for event in events.drain(..) {
            let author = event.author;
            let index = (event.seq - 1) as u32;
            let pending_key = (index, *author.ed25519_pub());
            if !matches!(
                self.attachment_consent_status(file)?,
                Some(super::attachment_consent::ReceiveDecision::Accepted)
            ) {
                return Err(SessionError::UnexpectedMessage);
            }
            // The ordinary image admission expects chunk one first. Keep a
            // verified later block in the same finite window until its exact
            // predecessor arrives, then apply normal admission unchanged.
            if let [parent] = event.parents.as_slice()
                && !self.log.lock().expect("log lock").has(parent)?
                && event.verify_signed_event()
                && self.attachment_chunk_author_allowed(file, author.ed25519_pub())?
            {
                round
                    .pending
                    .lock()
                    .expect("pending chunk lock")
                    .insert(pending_key, (peer.clone(), event));
                continue;
            }
            let admission = store.lock().expect("sync store lock").ingest(event.clone());
            match admission {
                Ok(outcome) => {
                    if matches!(outcome, crate::eventlog::AppendOutcome::Appended) {
                        self.remember_direct_attachment_chunks([(event.author, event.id)]);
                    }
                    self.retry_round_file_chunks(file, round)?;
                }
                Err(LogError::MissingParents(_)) if event.verify_signed_event() => {
                    round
                        .pending
                        .lock()
                        .expect("pending chunk lock")
                        .insert(pending_key, (peer.clone(), event));
                }
                Err(error) if error.is_peer_rejection() => {}
                Err(error) => return Err(error.into()),
            }
        }
        Ok(())
    }

    fn retry_round_file_chunks(
        &self,
        file: ConversationId,
        round: &ChunkRound,
    ) -> Result<(), SessionError> {
        use crate::eventlog::sync::network::NetworkSyncStore;
        // Drain the finite window in author/sequence order. Keeping the round
        // guard serializes competing replays without holding it during I/O.
        let mut pending = round.pending.lock().expect("pending chunk lock");
        let mut failure = None;
        pending.retain(|_, (peer, event)| {
            if failure.is_some() {
                return true;
            }
            match self.attachment_consent_status(file) {
                Ok(Some(super::attachment_consent::ReceiveDecision::Accepted)) => {}
                Ok(_) => return false,
                Err(error) => {
                    failure = Some(error);
                    return true;
                }
            }
            if let [parent] = event.parents.as_slice() {
                match self.log.lock().expect("log lock").has(parent) {
                    Ok(true) => {}
                    Ok(false) => return true,
                    Err(error) => {
                        failure = Some(error);
                        return true;
                    }
                }
            }
            let store = self.sync_store(peer);
            let admission = NetworkSyncStore::ingest(
                &mut *store.lock().expect("sync store lock"),
                event.clone(),
            );
            match admission {
                Ok(outcome) => {
                    if matches!(outcome, crate::eventlog::AppendOutcome::Appended) {
                        self.remember_direct_attachment_chunks([(event.author, event.id)]);
                    }
                    false
                }
                Err(LogError::MissingParents(_)) => true,
                Err(error) if error.is_peer_rejection() => false,
                Err(error) => {
                    failure = Some(error);
                    true
                }
            }
        });
        failure.map_or(Ok(()), |error| Err(error.into()))
    }

    fn file_recovery_sources(
        &self,
        file: ConversationId,
        cursor: usize,
        original: Option<&crate::identity::device::PublicIdentity>,
    ) -> Result<Vec<PeerRecord>, NodeError> {
        self.file_recovery_page(file, cursor, original)
            .map(|(peers, _)| peers)
    }

    fn file_recovery_page(
        &self,
        file: ConversationId,
        cursor: usize,
        original: Option<&crate::identity::device::PublicIdentity>,
    ) -> Result<(Vec<PeerRecord>, FilePullCoverage), NodeError> {
        let mut candidates: Vec<_> = self
            .routing_peers()
            .into_iter()
            .filter(|peer| !peer.post_office && peer.public != self.identity.public())
            .map(|peer| (peer, false))
            .collect();
        if candidates.is_empty() {
            return Ok((Vec::new(), FilePullCoverage::AllCandidates));
        }
        // The all-author offer pages already carry the signing keys. Sent
        // scopes are local to this device, excluded from the candidates above.
        // Keep one flag per candidate, never a set sized by historical offers.
        let mut authors: std::collections::HashMap<_, _> = candidates
            .iter()
            .map(|(peer, _)| (peer.public.ed25519_pub, false))
            .collect();
        let mut channel_bound = false;
        for scope in self.manifest_scopes(file) {
            let scope = scope?;
            if let Some(offered) = authors.get_mut(scope.author.ed25519_pub()) {
                *offered = true;
            }
            let parent = scope.parent;
            let book = self.channels.lock().expect("channels lock");
            if let Some(state) = book.state(&parent) {
                channel_bound = true;
                for (peer, allowed) in &mut candidates {
                    *allowed |= state.is_accepted_member(&peer.public.user_id())
                        && book.replica_enabled(parent, &peer.public.user_id());
                }
            }
        }
        let mut peers = Vec::new();
        for (peer, channel_allowed) in candidates {
            let offered = authors[&peer.public.ed25519_pub];
            let eligible = if channel_bound {
                channel_allowed
                    && (offered
                        || self.network_assistance().receive_files
                        || original == Some(&peer.public)
                        || self.certified_sibling(&peer.public))
            } else {
                offered
            };
            if eligible {
                peers.push(peer);
            }
        }
        peers.sort_unstable_by_key(|peer| peer.public.user_id());
        peers.dedup_by_key(|peer| peer.public.user_id());
        if !peers.is_empty() {
            // Independent group receivers spread their first replica probe.
            // The retry cursor still rotates over every permitted route.
            let group_offset = if channel_bound {
                let key = self.identity.public().ed25519_pub;
                usize::from(u16::from_be_bytes([key[0], key[1]]))
            } else {
                0
            };
            let offset = cursor.wrapping_add(group_offset) % peers.len();
            peers.rotate_left(offset);
        }
        if let Some(original) = original
            && let Some(index) = peers.iter().position(|peer| peer.public == *original)
            && index > 1
        {
            // Keep one author lane for a missing parent or sparse replica,
            // while the other lane rotates among currently eligible holders.
            let author = peers.remove(index);
            peers.insert(1, author);
        }
        let coverage = if peers.len() > RECOVERY_SOURCE_LIMIT {
            peers.truncate(RECOVERY_SOURCE_LIMIT);
            FilePullCoverage::Partial
        } else {
            FilePullCoverage::AllCandidates
        };
        Ok((peers, coverage))
    }

    /// Run the channel book over `conv`'s events and stream any newly-decryptable
    /// channel messages. A no-op for DM conversations (no channel state).
    pub(in crate::node) fn process_channel(&self, conv: ConversationId) {
        self.process_channel_reception(conv, "live");
    }

    /// Install validated control metadata independently of plaintext retries,
    /// preserving local crypto state and the pending plaintext batch.
    #[cfg(test)]
    pub(in crate::node) fn refresh_channel_control_metadata(
        &self,
        conv: ConversationId,
    ) -> Result<(), crate::eventlog::LogError> {
        self.prepare_channel_metadata_turn(conv).map(|_| ())
    }

    /// A single canonical or presentation turn. Only a fresh, completed
    /// canonical state may replace membership; last presentation stays visible
    /// until its independently budgeted selectors finish.
    fn prepare_channel_metadata_turn(&self, conv: ConversationId) -> Result<bool, LogError> {
        use crate::eventlog::sync::network::PreparationBudget;
        let step = {
            let log = self.log.lock().expect("log lock");
            self.channel_checkpoints.queue_metadata_runtime(conv)?;
            self.channel_checkpoints.project_step_with_budget(
                log.repository()?,
                &self.identity,
                conv,
                PreparationBudget::default(),
            )?
        };
        if !step.ready {
            self.channel_recovery_notify.notify_one();
            return Ok(false);
        }
        #[cfg(test)]
        {
            let hook = self
                .channel_metadata_install_test_hook
                .lock()
                .expect("channel metadata hook lock")
                .take();
            if let Some(hook) = hook {
                hook();
            }
        }
        // Custody observes both canonical history and installed membership.
        // Publish only after installation released its book/log/SQL guards.
        // Preserve the paid canonical wake on installation errors too: source
        // replacement needs another paid turn, while sender-key restore may
        // fail after current membership has already been installed. Every
        // awakened attempt independently checks the current authority fences.
        let installed = self.install_current_channel_metadata(conv);
        if step.rows != 0 || step.edges != 0 || step.bytes != 0 {
            self.wake_group_file_checkpoint(conv);
        }
        if !installed? {
            if self.channel_checkpoints.finish_runtime(conv, None)? {
                self.channel_recovery_notify.notify_one();
            }
            return Ok(true);
        }
        // The canonical step already consumed this turn's allowance. Do not
        // reset the budget when it published the final control.
        if step.rows != 0 || step.edges != 0 || step.bytes != 0 {
            self.channel_recovery_notify.notify_one();
            self.account_sync_notify.notify_one();
            return Ok(false);
        }
        let step = {
            let log = self.log.lock().expect("log lock");
            self.channel_checkpoints.prepare_presentation_step(
                log.repository()?,
                &self.identity,
                conv,
                PreparationBudget::default(),
            )?
        };
        if step.ready {
            // Deferred presentation can finish after account publication observed
            // no current group or an unprepared policy. Resume that existing lane
            // now; unchanged ready reads must not create a publication wake loop.
            if step.rows != 0 || step.edges != 0 || step.bytes != 0 {
                self.account_sync_notify.notify_one();
            }
            let mut book = self.channels.lock().expect("channel book lock");
            let before = book.info_projection(conv);
            self.channel_checkpoints.install_prepared_presentation(
                &mut book,
                &self.user_id(),
                conv,
            )?;
            if before != book.info_projection(conv) {
                let _ = self.channel_changes.send(conv);
            }
        } else {
            self.channel_recovery_notify.notify_one();
        }
        let ready = step.ready && step.rows == 0 && step.edges == 0 && step.bytes == 0;
        if !ready {
            self.channel_recovery_notify.notify_one();
        }
        Ok(ready)
    }

    /// Install one already-published snapshot, using the same source fence and
    /// lock order for runtime turns and local admission.
    fn install_current_channel_metadata(&self, conv: ConversationId) -> Result<bool, LogError> {
        // Keep the book -> log commit order, but leave the book available to
        // transport while an unrelated history writer owns the log.
        let (mut book, log) = loop {
            let book = self.channels.lock().expect("channel book lock");
            match self.log.try_lock() {
                Ok(log) => break (book, log),
                Err(std::sync::TryLockError::Poisoned(_)) => panic!("log lock poisoned"),
                Err(std::sync::TryLockError::WouldBlock) => {
                    drop(book);
                    drop(self.log.lock().expect("log lock"));
                }
            }
        };
        let before = book.info_projection(conv);
        self.channel_checkpoints.queue_metadata_runtime(conv)?;
        let state = self.channel_checkpoints.current_state(conv)?;
        let Some(state) = state else {
            return Ok(false);
        };
        book.install_indexed_state(state);
        if let Some(state) = book.state_mut(&conv)
            && !state.has_my_sender(state.epoch())
            && let Some(bytes) = self
                .channel_senders
                .lock()
                .expect("sender store lock")
                .current(&conv, state.epoch())?
        {
            let key = crate::channel::sender_key::SenderKey::deserialize(&bytes)
                .ok_or_else(|| LogError::CorruptFile("invalid channel sender checkpoint".into()))?;
            state.import_my_sender(state.epoch(), key);
        }
        drop(log);
        if before != book.info_projection(conv) {
            let _ = self.channel_changes.send(conv);
        }
        Ok(true)
    }

    /// Local acceptance can finish a short appended tail without inheriting a
    /// stale authority snapshot. All phases consume one allowance; a backlog
    /// remains pending for the existing worker instead of draining here.
    pub(in crate::node) fn prepare_channel_admission(
        &self,
        channel: ConversationId,
        budget: &mut crate::eventlog::sync::network::PreparationBudget,
    ) -> Result<(), LogError> {
        // A caller without a preparation allowance must still retain durable
        // retry demand. Otherwise qualify completed work under the same log
        // guard as preparation, before any preparation mutation can run.
        if budget.rows < 2 || budget.edges == 0 || budget.bytes < 512 {
            self.channel_checkpoints.queue_runtime(channel)?;
        }
        let mut advanced = false;
        while budget.rows >= 2 && budget.edges > 0 && budget.bytes >= 512 {
            let step = {
                let log = self.log.lock().expect("log lock");
                self.channel_checkpoints.queue_metadata_runtime(channel)?;
                match self.channel_checkpoints.project_step_with_budget(
                    log.repository()?,
                    &self.identity,
                    channel,
                    *budget,
                ) {
                    Err(LogError::PageBudgetTooSmall { required })
                        if required
                            <= crate::eventlog::sync::network::PreparationBudget::default()
                                .bytes =>
                    {
                        break;
                    }
                    result => result?,
                }
            };
            advanced |= step.rows != 0 || step.edges != 0 || step.bytes != 0;
            // A phase-only transition also consumes a scheduling row, so even
            // zero-I/O continuation changes cannot create an unbounded loop.
            budget.rows = budget
                .rows
                .checked_sub(step.rows.max(usize::from(!step.ready)))
                .ok_or(LogError::InvalidPageBudget)?;
            budget.edges = budget
                .edges
                .checked_sub(step.edges)
                .ok_or(LogError::InvalidPageBudget)?;
            budget.bytes = budget
                .bytes
                .checked_sub(step.bytes)
                .ok_or(LogError::InvalidPageBudget)?;
            if step.ready {
                self.install_current_channel_metadata(channel)?;
                if advanced {
                    self.account_sync_notify.notify_one();
                }
                return Ok(());
            }
        }
        self.channel_recovery_notify.notify_one();
        Err(LogError::StaleCursor)
    }

    /// Local control APIs may await their accepted intent, yielding between
    /// bounded turns. They never hold the log/book or delivery guard over await.
    pub(in crate::node) async fn await_channel_metadata(
        &self,
        channel: ConversationId,
    ) -> Result<(), NodeError> {
        loop {
            if self.prepare_channel_metadata_wait_turn(channel)? {
                return Ok(());
            }
            tokio::task::yield_now().await;
        }
    }

    fn prepare_channel_metadata_wait_turn(
        &self,
        channel: ConversationId,
    ) -> Result<bool, LogError> {
        match self.prepare_channel_metadata_turn(channel) {
            Ok(ready) => Ok(ready),
            Err(LogError::StaleCursor) => {
                // The source may change between bounded preparation and
                // installation. Retry only while this exact participant
                // owner is still valid; adoption also returns StaleCursor.
                self.channel_checkpoints.check_account()?;
                // Physical retirement may have finished before derived
                // checkpoint cleanup. That empty source cannot advance.
                let retained = self
                    .log
                    .lock()
                    .expect("log lock")
                    .repository()?
                    .metadata(&channel)?
                    .is_some_and(|metadata| metadata.count > 0);
                if !retained {
                    return Err(LogError::StaleCursor);
                }
                Ok(false)
            }
            Err(error) => Err(error),
        }
    }

    /// Runtime recovery must keep the transport reactor free even when a
    /// bounded metadata turn is waiting for a contended synchronous store.
    pub(in crate::node) async fn await_channel_metadata_owned(
        self: &Arc<Self>,
        channel: ConversationId,
    ) -> Result<(), NodeError> {
        loop {
            // This is a bounded leaf of an already-owned control/fanout lane,
            // not a top-level maintenance turn. Taking the serial repair slot
            // here would couple network progress to unrelated local maintenance.
            let work = self
                .runtime_work
                .admit()
                .ok_or_else(|| LogError::AdmissionRejected("participant runtime retired".into()))?;
            let node = self.clone();
            let ready = match work
                .spawn_blocking(move || node.prepare_channel_metadata_wait_turn(channel))
                .await
            {
                Ok(value) => value.into_inner()?,
                Err(error) if error.is_panic() => std::panic::resume_unwind(error.into_panic()),
                Err(error) => return Err(LogError::Io(std::io::Error::other(error)).into()),
            };
            if ready {
                return Ok(());
            }
            tokio::task::yield_now().await;
        }
    }

    /// Recovery provenance is supplied by the operation, never inferred from a
    /// sender's wall clock. Receiver consumption, body and receipt commit together.
    pub(in crate::node) fn process_channel_reception(
        &self,
        conv: ConversationId,
        context: &'static str,
    ) {
        if let Err(error) = self.process_channel_reception_inner(conv, context) {
            let mut pending = self
                .pending_channel_plaintext
                .lock()
                .expect("channel retry lock");
            let lane = pending.lanes.entry(conv).or_default();
            let delayed = lane.record_failure(&error, std::time::Instant::now());
            self.channel_recovery_notify.notify_one();
            if delayed {
                log::warn!("channel reception deferred after storage failure: {error}");
            }
        }
    }

    pub(in crate::node) fn process_channel_reception_inner(
        &self,
        conv: ConversationId,
        context: &'static str,
    ) -> Result<(), NodeError> {
        use super::reception_effects::{ArrivalKind, ReceptionMetadata};
        #[cfg(test)]
        struct PublishedMessages<'a> {
            node: &'a Node,
            channel: ConversationId,
            ids: Vec<crate::eventlog::EventId>,
        }
        #[cfg(test)]
        impl Drop for PublishedMessages<'_> {
            fn drop(&mut self) {
                // Declared before pending: callbacks run after its guard drops,
                // including bounded-turn early returns and failure unwinding.
                for id in &self.ids {
                    self.node
                        .trace_account_client(&self.node.identity.public(), || {
                            format!(
                                "gossip_diag_plaintext_published channel={} event={}",
                                hex::encode(self.channel.as_bytes()),
                                id.to_hex()
                            )
                        });
                }
            }
        }
        #[cfg(test)]
        let mut published = PublishedMessages {
            node: self,
            channel: conv,
            ids: Vec::new(),
        };
        let mut pending = self
            .pending_channel_plaintext
            .lock()
            .expect("channel retry lock");
        {
            // Ordinary DMs share this receive callback. Only signed group
            // controls or a prior local group checkpoint justify channel work.
            // Keep the source guard through negative demand cleanup so a newly
            // appended membership cannot lose its queued continuation.
            let log = self.log.lock().expect("log lock");
            if !log
                .repository()?
                .has_kind(&conv, crate::eventlog::EventKind::MembershipChange)?
                && !self
                    .channel_checkpoints
                    .has_local_channel_checkpoint(conv)?
            {
                let more = self.channel_checkpoints.finish_runtime(conv, None)?;
                pending.lanes.remove(&conv);
                if more {
                    self.channel_recovery_notify.notify_one();
                }
                return Ok(());
            }
        }
        if pending
            .retry_at
            .is_some_and(|deadline| std::time::Instant::now() < deadline)
            || pending
                .lanes
                .get(&conv)
                .and_then(|lane| lane.retry_at)
                .is_some_and(|deadline| std::time::Instant::now() < deadline)
        {
            return Ok(());
        }
        let fresh = !pending.lanes.contains_key(&conv);
        let lane = pending.lanes.entry(conv).or_default();
        let mut arrival = *lane.continuation.get_or_insert_with(|| {
            if context == "live" {
                ArrivalKind::Live
            } else {
                ArrivalKind::CatchUp
            }
        });
        if !self.prepare_channel_metadata_turn(conv)? {
            return Ok(());
        }
        // The plaintext owner serializes receive continuations. Release
        // the history lock before touching storage or the receive barrier.
        let check_idle = fresh
            && !self
                .join_history_work
                .lock()
                .expect("history retry lock")
                .receiving(conv);
        let Some((state, source, idle)) = self
            .channel_checkpoints
            .current_state_and_idle(conv, check_idle)?
        else {
            pending.lanes.remove(&conv);
            return Ok(());
        };
        if idle {
            self.received
                .lock()
                .expect("received lock")
                .check_publication()?;
            // No durable entry was observed. Never clear work that raced
            // this observation, or reuse the result on another wake.
            pending.lanes.remove(&conv);
            return Ok(());
        }
        let name = state.name().to_owned();
        // A deferred startup may expose current display metadata, but no
        // plaintext handoff precedes the admitted recall attempt boundary.
        let (recalls_ready, recall_work) = self.process_channel_recalls(conv)?;
        if !recalls_ready || recall_work {
            self.channel_recovery_notify.notify_one();
            return Ok(());
        }
        let own_devices: std::collections::HashSet<_> = self
            .linked_devices()
            .into_iter()
            .map(|device| device.public.user_id())
            .collect();
        let mut budget = super::channel::checkpoint::ChannelReceiveBudget::default();
        loop {
            self.received
                .lock()
                .expect("received lock")
                .check_publication()?;
            let turn = {
                let log = self.log.lock().expect("log lock");
                self.channel_checkpoints.prepare_message_turn_with_budget(
                    log.repository()?,
                    conv,
                    &mut budget,
                )?
            };
            if turn.candidates.len() > 1 {
                arrival = ArrivalKind::CatchUp;
            }
            for candidate in turn.candidates {
                let own = own_devices.contains(candidate.author());
                let suppressed = self
                    .account_suppression
                    .lock()
                    .expect("account suppression lock")
                    .contains(conv, candidate.event_id())?;
                let pre_open = candidate.retained_before_open();
                let expired = if pre_open && !own {
                    crate::expiry::deadline(candidate.plaintext()).is_some()
                } else {
                    self.recipient_expired(
                        candidate.plaintext(),
                        candidate.event_id(),
                        candidate.wall_clock(),
                    )
                };
                let entry = super::received_log::ReceivedEntry {
                    event_id: candidate.event_id(),
                    conversation: conv,
                    from: candidate.author().to_owned(),
                    wall_clock: candidate.wall_clock(),
                    plaintext: candidate.plaintext().to_vec(),
                };
                let metadata = ReceptionMetadata {
                    from_device: entry.from.clone(),
                    received_at: super::node::now_millis(),
                    arrival_kind: arrival,
                    own_device: own,
                    batch_id: None,
                    batch_complete: true,
                    batch_size: 1,
                    reception_only: false,
                };
                let committed = self.channel_checkpoints.commit_reception(
                    &candidate,
                    &mut self.received.lock().expect("received lock"),
                    &entry,
                    metadata,
                    !suppressed && !expired && !self.temporary_hidden(conv)?,
                )?;
                if let Some(metadata) = committed {
                    self.note_reception_change();
                    #[cfg(test)]
                    published.ids.push(entry.event_id);
                    if !own && entry.from != self.user_id() {
                        self.note_account_local_change();
                    }
                    if !pre_open && self.channel_incoming.is_legacy() {
                        if metadata.batch_id.is_some() {
                            pending.lanes.entry(conv).or_default().legacy_batch_visible = true;
                        }
                        let body = super::message::MessageBody::decode(&entry.plaintext);
                        let _ =
                            self.channel_incoming
                                .send(super::channel::ReceivedChannelMessage {
                                    received_via: if metadata.own_device {
                                        None
                                    } else {
                                        self.reception_effects.received_via(conv, entry.event_id)?
                                    },
                                    channel_id: conv,
                                    channel_name: name.clone(),
                                    from: entry.from,
                                    text: body.text,
                                    protection: body.protection,
                                    reply_to: body.reply_to,
                                    event_id: entry.event_id,
                                    wall_clock: entry.wall_clock,
                                    wrapped: entry.plaintext,
                                    received_at: metadata.received_at,
                                    arrival_kind: match metadata.arrival_kind {
                                        ArrivalKind::Live => "live",
                                        ArrivalKind::CatchUp => "catch_up",
                                        ArrivalKind::HistorySync => "history_sync",
                                    },
                                    own_device: metadata.own_device,
                                    batch_id: metadata.batch_id,
                                    batch_complete: metadata.batch_complete,
                                    batch_size: metadata.batch_size,
                                    reception_only: false,
                                });
                    }
                    self.schedule_channel_recovery(conv);
                }
            }
            if !turn.more_work {
                break;
            }
            if budget.exhausted() {
                let lane = pending.lanes.entry(conv).or_default();
                lane.continuation = Some(arrival);
                lane.retry_at = None;
                self.channel_recovery_notify.notify_one();
                return Ok(());
            }
        }
        if budget.spent() {
            pending.lanes.entry(conv).or_default().continuation = Some(arrival);
            self.channel_recovery_notify.notify_one();
            return Ok(());
        }
        if !self.process_join_history_reception(conv)? {
            pending.lanes.entry(conv).or_default().continuation = Some(arrival);
            return Ok(());
        }
        if let Some((event, metadata)) = self.channel_checkpoints.finish_batch(conv)? {
            self.note_reception_change();
            let visible =
                std::mem::take(&mut pending.lanes.entry(conv).or_default().legacy_batch_visible);
            if visible && self.channel_incoming.is_legacy() {
                let _ = self
                    .channel_incoming
                    .send(super::channel::ReceivedChannelMessage {
                        received_via: None,
                        channel_id: conv,
                        channel_name: name,
                        from: metadata.from_device,
                        text: Vec::new(),
                        protection: None,
                        reply_to: None,
                        event_id: event,
                        wall_clock: 0,
                        wrapped: Vec::new(),
                        received_at: metadata.received_at,
                        arrival_kind: "catch_up",
                        own_device: metadata.own_device,
                        batch_id: metadata.batch_id,
                        batch_complete: true,
                        batch_size: metadata.batch_size,
                        reception_only: true,
                    });
            }
        }
        if self
            .channel_checkpoints
            .finish_runtime(conv, Some(&source))?
        {
            self.channel_recovery_notify.notify_one();
        }
        pending.lanes.remove(&conv);
        Ok(())
    }

    #[cfg(test)]
    pub(in crate::node) fn channel_plaintext_pending_for_test(
        &self,
        channel: ConversationId,
    ) -> bool {
        self.pending_channel_plaintext
            .lock()
            .expect("channel retry lock")
            .lanes
            .contains_key(&channel)
    }

    #[cfg(test)]
    pub(in crate::node) fn channel_plaintext_retry_pending_for_test(
        &self,
        channel: ConversationId,
    ) -> bool {
        self.pending_channel_plaintext
            .lock()
            .expect("channel retry lock")
            .lanes
            .get(&channel)
            .is_some_and(|lane| {
                lane.retry_at.is_some()
                    && matches!(
                        lane.continuation,
                        Some(super::reception_effects::ArrivalKind::CatchUp)
                    )
            })
    }

    /// Retry the exact durable ciphertext work with no reachable peer or new event.
    #[cfg(test)]
    pub(in crate::node) fn retry_channel_plaintext(&self) {
        if let Err(error) = self.retry_channel_plaintext_inner(false) {
            log::warn!("channel work discovery deferred: {error}");
        }
    }

    #[cfg(test)]
    pub(super) fn defer_channel_plaintext_for_test(
        &self,
        channel: ConversationId,
        deadline: std::time::Instant,
    ) {
        self.pending_channel_plaintext
            .lock()
            .expect("channel retry lock")
            .lanes
            .entry(channel)
            .or_default()
            .retry_at = Some(deadline);
    }

    /// One local recovery admission keeps file failures attached to the same
    /// durable runtime demand after plaintext independently finishes.
    pub(super) fn process_channel_recovery_local(
        &self,
        channel: ConversationId,
    ) -> Result<(), NodeError> {
        let previous_delay = {
            let pending = self
                .pending_channel_plaintext
                .lock()
                .expect("channel retry lock");
            let lane = pending.lanes.get(&channel);
            if lane
                .and_then(|lane| lane.retry_at)
                .is_some_and(|at| std::time::Instant::now() < at)
            {
                return Ok(());
            }
            lane.map_or(0, |lane| lane.delay_ms)
        };
        let plaintext = self.process_channel_reception_inner(channel, "catch_up");
        let files = self.process_file_events_reception_turn(channel, "catch_up");
        #[cfg(test)]
        let file_failed = files.is_err();
        let result = match plaintext {
            Err(error) => Err(error),
            Ok(()) => files,
        };
        if let Err(error) = &result {
            self.channel_checkpoints.queue_runtime(channel)?;
            {
                let mut pending = self
                    .pending_channel_plaintext
                    .lock()
                    .expect("channel retry lock");
                let lane = pending.lanes.entry(channel).or_default();
                lane.delay_ms = lane.delay_ms.max(previous_delay);
                if !lane.record_failure(error, std::time::Instant::now()) {
                    self.channel_recovery_notify.notify_one();
                }
            }
        }
        #[cfg(test)]
        if file_failed {
            self.trace_account_client(&self.identity.public(), || {
                "channel_recovery_file_failure".into()
            });
        }
        result
    }

    pub(super) fn note_channel_plaintext_recovery_input(&self) {
        let mut pending = self
            .pending_channel_plaintext
            .lock()
            .expect("channel retry lock");
        if pending.owner_active {
            pending.owner_resweep = true;
        } else {
            pending.owner_complete = false;
        }
    }

    pub(super) fn retry_channel_plaintext_turn(
        &self,
    ) -> Result<super::channels::LocalRecoveryWork, NodeError> {
        self.retry_channel_plaintext_inner(true)
    }

    fn retry_channel_plaintext_inner(
        &self,
        owned_turn: bool,
    ) -> Result<super::channels::LocalRecoveryWork, NodeError> {
        use super::channels::LocalRecoveryWork;
        let turn = || -> Result<LocalRecoveryWork, NodeError> {
            if owned_turn {
                let pending = self
                    .pending_channel_plaintext
                    .lock()
                    .expect("channel retry lock");
                if pending.owner_complete {
                    let now = std::time::Instant::now();
                    let retry_after = pending
                        .lanes
                        .values()
                        .filter_map(|lane| lane.retry_at)
                        .chain(pending.retry_at)
                        .filter(|at| *at > now)
                        .map(|at| at.duration_since(now))
                        .min();
                    return Ok(LocalRecoveryWork {
                        more: false,
                        retry_after,
                    });
                }
            }
            #[cfg(test)]
            if owned_turn {
                self.trace_account_client(&self.identity.public(), || {
                    "channel_recovery_plaintext_entered".into()
                });
            }
            if self.channel_checkpoints.retire_orphan_step(128)? != 0 {
                self.channel_recovery_notify.notify_one();
                return Ok(LocalRecoveryWork {
                    more: true,
                    retry_after: None,
                });
            }
            let more = {
                let log = self.log.lock().expect("log lock");
                self.channel_checkpoints.discover_step(log.repository()?)?
            };
            let bootstrap = self.channel_checkpoints.resume_current_channels_step()?;
            let channel = {
                let mut pending = self
                    .pending_channel_plaintext
                    .lock()
                    .expect("channel retry lock");
                if pending
                    .retry_at
                    .is_some_and(|deadline| std::time::Instant::now() < deadline)
                {
                    return Ok(LocalRecoveryWork {
                        more: more || bootstrap,
                        retry_after: pending
                            .retry_at
                            .map(|at| at.saturating_duration_since(std::time::Instant::now())),
                    });
                }
                if owned_turn {
                    if !pending.owner_active {
                        pending.owner_upper = self.channel_checkpoints.runtime_upper()?;
                        pending.owner_cursor = None;
                        pending.owner_active = true;
                    }
                    if more || bootstrap {
                        pending.owner_resweep = true;
                    }
                    let channel = match pending.owner_upper {
                        Some(upper) => self
                            .channel_checkpoints
                            .next_runtime_through(pending.owner_cursor, upper)?,
                        None => None,
                    };
                    pending.owner_cursor = channel.map(|(channel, _)| channel);
                    channel
                } else {
                    let channel = self.channel_checkpoints.next_runtime(pending.cursor)?;
                    pending.cursor = channel.map(|(channel, _)| channel);
                    channel
                }
            };
            if more || bootstrap {
                self.channel_recovery_notify.notify_one();
            }
            let mut local_failed = false;
            if let Some((channel, _)) = channel {
                #[cfg(test)]
                self.trace_account_client(&self.identity.public(), || {
                    format!("channel_recovery_plaintext_selected {channel:?}")
                });
                let result = self.process_channel_recovery_local(channel);
                local_failed = result.is_err();
                if let Err(error) = result {
                    log::warn!("channel local recovery deferred: {error}");
                }
            }
            #[cfg(test)]
            self.trace_account_client(&self.identity.public(), || {
                let pending = self
                    .pending_channel_plaintext
                    .lock()
                    .expect("channel retry lock");
                let now = std::time::Instant::now();
                let next = self.channel_checkpoints.next_runtime(pending.cursor);
                let next_id = next.as_ref().ok().and_then(|row| row.as_ref().map(|row| row.0));
                let global_delayed = pending.retry_at.is_some_and(|at| now < at);
                let next_delayed = next_id.is_some_and(|id| {
                    pending.lanes.get(&id).and_then(|lane| lane.retry_at)
                        .is_some_and(|at| now < at)
                });
                format!(
                    "channel_recovery_runtime_queue selected={:?} cursor={:?} next={:?} global_delayed={} next_delayed={} read_error={} lanes={} discovery_more={} bootstrap_more={}",
                    channel.map(|row| row.0), pending.cursor, next_id,
                    global_delayed, next_delayed, next.is_err(), pending.lanes.len(), more, bootstrap
                )
            });
            let mut pending = self
                .pending_channel_plaintext
                .lock()
                .expect("channel retry lock");
            let runtime_more = if owned_turn {
                let next = match pending.owner_upper {
                    Some(upper) => self
                        .channel_checkpoints
                        .next_runtime_through(pending.owner_cursor, upper)?,
                    None => None,
                };
                if next.is_some() {
                    true
                } else {
                    pending.owner_active = false;
                    let again = std::mem::take(&mut pending.owner_resweep);
                    pending.owner_complete = !again && !local_failed && !more && !bootstrap;
                    again
                }
            } else {
                false
            };
            let now = std::time::Instant::now();
            let retry_after = pending
                .lanes
                .values()
                .filter_map(|lane| lane.retry_at)
                .chain(pending.retry_at)
                .filter(|at| *at > now)
                .map(|at| at.duration_since(now))
                .chain(local_failed.then_some(Duration::from_secs(3)))
                .min();
            Ok(LocalRecoveryWork {
                more: more || bootstrap || runtime_more,
                retry_after,
            })
        };
        turn()
    }

    /// Receive producer owned by the participant runtime task set. A healthy
    /// relay keeps its own cadence while one alternative makes bounded progress.
    pub(in crate::node) async fn run_post_office_drains(self: Arc<Self>) {
        crate::storage::work_summary::DbOwner::Mailbox
            .scope(self.run_watched_post_office_drains())
            .await;
    }

    pub(super) fn post_office_drain_candidates(&self) -> Vec<PeerRecord> {
        let candidates = {
            let roster = self.roster.lock().expect("roster mutex not poisoned");
            self.post_office_candidates(&roster)
        };
        candidates
            .into_iter()
            .filter(|po| self.relay_receive_allowed(&po.public))
            .collect()
    }

    /// Pull from every known post office. Mailboxes are relay-specific, so a
    /// message accepted during failover may remain on the fallback relay after
    /// the preferred one returns.
    pub async fn drain_from_post_office(&self) {
        if self.cached_peer_snapshot_async().await.is_err() {
            log::warn!("verified discovery cache update failed");
        }
        let post_offices = {
            let roster = self.roster.lock().expect("roster mutex not poisoned");
            self.post_office_candidates(&roster)
        };
        if post_offices.is_empty() {
            return;
        }
        use futures_util::stream::{self, StreamExt};
        let (peers, _) = self.post_office_drain_peers();
        if peers.is_empty() {
            return;
        }
        let post_offices = self.relay_candidate_batch("drain:relays", post_offices);
        stream::iter(post_offices)
            .for_each_concurrent(2, |po| {
                let peers = &peers;
                async move {
                    self.drain_one_post_office(&po, peers).await;
                }
            })
            .await;
    }

    // Use the same measured route as relay ordering. Cold watches need room
    // for authentication, negotiation and observation before a sample exists.
    fn mailbox_exchange_budget(&self, po: &PeerRecord) -> std::time::Duration {
        use std::time::Duration;
        self.sessions
            .routing_cost(&po.public, self.relay_cost_endpoint(po))
            .unwrap_or(Duration::from_secs(if po.has_lan_route() { 5 } else { 15 }))
            .clamp(
                super::delivery_runtime::RELAY_EXCHANGE_TIMEOUT,
                Duration::from_secs(30),
            )
    }

    fn post_office_drain_peers(&self) -> (Vec<DrainPeer>, bool) {
        let proofs = self.historical_peer_proofs();
        let mut peers: Vec<_> = proofs
            .iter()
            .filter(|proof| {
                self.historical_dm_peer_allowed(proof)
                    && self.personal_peer_allowed(&proof.public(), Some(proof))
                    && self.verified_dm_pull_peer(&proof.public().user_id())
            })
            .map(|proof| DrainPeer {
                public: proof.public(),
                history_only: false,
            })
            .collect();
        // Only ordinary DM scopes already cover a group mailbox. Add
        // history-only devices after discovery so they cannot suppress it.
        let (groups, pending) =
            self.group_mailbox_peers(&proofs, peers.iter().map(|peer| &peer.public));
        peers.extend(groups.into_iter().map(|proof| DrainPeer {
            public: proof.public(),
            history_only: false,
        }));
        if self.bridge_directory_allowed() && self.device_sync_policy().history {
            let own = self.identity.public();
            peers.extend(
                self.linked_devices()
                    .into_iter()
                    .filter(|device| device.public != own)
                    .map(|device| DrainPeer {
                        public: device.public,
                        history_only: true,
                    }),
            );
        }
        peers.sort_unstable_by_key(|peer| (peer.public.user_id(), peer.history_only));
        peers.dedup_by(|a, b| a.public == b.public);
        (peers, pending)
    }

    fn drain_batches(
        &self,
        relay_id: &str,
        count: usize,
    ) -> impl Iterator<Item = std::ops::Range<usize>> + use<> {
        let start = self
            .relay_drain_cursor
            .lock()
            .expect("relay cursor lock not poisoned")
            .get(relay_id)
            .copied()
            .unwrap_or(0)
            % count.max(1);
        const BATCH: usize = 8;
        (0..count)
            .step_by(BATCH)
            .map(move |offset| start + offset..start + (offset + BATCH).min(count))
    }

    async fn drain_one_post_office(&self, po: &PeerRecord, peers: &[DrainPeer]) -> bool {
        let Some(batch) = self.drain_batches(&po.public.user_id(), peers.len()).next() else {
            return false;
        };
        self.drain_one_post_office_with_channel(po, peers, batch, None, DrainMode::Foreground)
            .await
            == DrainBatchOutcome::Complete
    }

    fn drain_peer_allowed(&self, peer: &DrainPeer) -> Result<bool, LogError> {
        if peer.history_only || self.verified_dm_pull_peer(&peer.public.user_id()) {
            return Ok(true);
        }
        self.group_member(&peer.public)
    }

    // An interrupted probe cannot carry old authority across a new handshake.
    fn check_drain_replacement(
        &self,
        po: &PeerRecord,
        peer: &DrainPeer,
        generation: u64,
    ) -> Result<(), SessionError> {
        if self
            .privacy
            .generation
            .load(std::sync::atomic::Ordering::SeqCst)
            != generation
            || !self.relay_receive_allowed(&po.public)
            || !self.drain_peer_allowed(peer).map_err(SessionError::Store)?
        {
            return Err(SessionError::Store(LogError::StaleCursor));
        }
        Ok(())
    }

    async fn drain_peer_turn(
        &self,
        po: &PeerRecord,
        peer: &DrainPeer,
        mode: DrainMode<'_>,
        channel: &mut Option<SecureChannel<TcpStream>>,
        exchange: &mut super::session_pool::SyncExchange,
        budget: &super::opaque_relay::DrainBudget,
    ) -> Result<Result<(), SessionError>, super::opaque_relay::DrainExpiry> {
        use super::session_pool::{SyncOrigin, retryable_sync_error};
        use crate::storage::work_summary::{Activity, DrainPhase, activity};

        // A supplied channel has already served a watch probe or an earlier peer.
        let mut origin = SyncOrigin::Reused;
        let mut replacing = None;
        loop {
            let attempt = async {
                if channel.is_none() {
                    budget.set_phase(DrainPhase::Dial);
                    if replacing.is_some() {
                        activity(Activity::ProbeRedial);
                    }
                    let (connected, source) = exchange
                        .dial_mailbox(self, po)
                        .await
                        .map_err(SessionError::Transport)?;
                    match source {
                        SyncOrigin::Fresh => activity(Activity::MailboxDialFresh),
                        SyncOrigin::Reused => activity(Activity::MailboxDialReused),
                        SyncOrigin::Replacement => {}
                    }
                    *channel = Some(connected);
                    origin = source;
                }
                if let Some(generation) = replacing {
                    self.check_drain_replacement(po, peer, generation)?;
                } else if !self.relay_receive_allowed(&po.public) {
                    return Err(SessionError::ResourceUnavailable);
                }
                let connected = channel.as_mut().expect("authenticated drain");
                if peer.history_only {
                    budget.set_phase(DrainPhase::History);
                    return self
                        .receive_sibling_history(connected, &peer.public, budget)
                        .await;
                }
                if let DrainMode::Background(covered) = mode {
                    self.drain_opaque_relay(connected, &peer.public, budget, covered)
                        .await
                } else {
                    budget.set_phase(DrainPhase::Foreground);
                    self.opaque_relay_round(connected, &peer.public, None)
                        .await
                        .map(|_| ())
                }
            };
            // Keep both original deadlines. An expired turn cannot poll a new dial.
            let result = budget.run(attempt).await?;
            let Err(error) = &result else {
                if replacing.is_some() {
                    activity(Activity::ProbeRecovered);
                }
                return Ok(result);
            };
            if peer.history_only
                || !matches!(mode, DrainMode::Background(_))
                || !budget.awaiting_first_probe()
                || !retryable_sync_error(error)
            {
                return Ok(result);
            }
            activity(match origin {
                SyncOrigin::Reused => Activity::ProbeClosedReused,
                SyncOrigin::Fresh => Activity::ProbeClosedFresh,
                SyncOrigin::Replacement => Activity::ProbeClosedReplacement,
            });
            let Some(generation) = channel.as_ref().and_then(|ch| ch.host_generation()) else {
                return Ok(result);
            };
            if !exchange.retry_closed(origin, error) {
                return Ok(result);
            }
            // Release the stale stream and its permits before checking live
            // authority and requesting a single fresh mailbox admission.
            *channel = None;
            if let Err(error) = self.check_drain_replacement(po, peer, generation) {
                return Ok(Err(error));
            }
            replacing = Some(generation);
        }
    }

    async fn drain_one_post_office_with_channel(
        &self,
        po: &PeerRecord,
        peers: &[DrainPeer],
        batch: impl Iterator<Item = usize> + Send,
        mut channel: Option<SecureChannel<TcpStream>>,
        mode: DrainMode<'_>,
    ) -> DrainBatchOutcome {
        use super::opaque_relay::{DrainBudget, DrainExpiry};
        if !self.relay_receive_allowed(&po.public) || !self.relay_retry_due(&po.public) {
            self.observe_mailbox_work(super::work_observation::reason::DRAIN_RECEIVE_GATE, None);
            return DrainBatchOutcome::Failed;
        }
        let relay_id = po.public.user_id();
        let mut success = true;
        let mut exchange_error = None;
        let mut exchange = super::session_pool::SyncExchange::default();
        for turn in batch {
            let index = turn % peers.len();
            // Record the turn before awaiting. Neither a huge mailbox
            // nor a silent relay can pin all later mailbox scopes.
            {
                let mut cursors = self
                    .relay_drain_cursor
                    .lock()
                    .expect("relay cursor lock not poisoned");
                remember_drain_cursor(&mut cursors, &relay_id, index.wrapping_add(1));
            }
            let peer = &peers[index];
            match self.drain_peer_allowed(peer) {
                Ok(true) => {}
                Ok(false) => continue,
                Err(error) => {
                    self.observe_mailbox_work(
                        super::work_observation::reason::DRAIN_GROUP_LOOKUP_FAILED,
                        None,
                    );
                    log::warn!("relay group membership lookup deferred: {error}");
                    // Preserve local backpressure if authority changed after discovery.
                    // A later transport failure still supersedes this local result.
                    exchange_error = Some(super::session::SessionError::Store(error));
                    success = false;
                    continue;
                }
            }
            let budget = DrainBudget::new(self.mailbox_exchange_budget(po));
            use crate::storage::work_summary::{DrainFailure, DrainPhase, drain_phase};
            let result = self
                .drain_peer_turn(po, peer, mode, &mut channel, &mut exchange, &budget)
                .await;
            match &result {
                Ok(Ok(())) => {}
                Ok(Err(error)) => {
                    if matches!(error, super::session::SessionError::ResourceUnavailable) {
                        drain_phase(DrainFailure::Resource, budget.phase());
                    }
                    self.observe_drain_error(error, || {
                        // A channel is published only after authentication.
                        // Sample before discarding the failed stream.
                        if channel.is_none() {
                            DrainPhase::Dial
                        } else {
                            budget.phase()
                        }
                    });
                }
                Err(DrainExpiry::LocalTurn) => {
                    drain_phase(DrainFailure::Resource, DrainPhase::Turn);
                    exchange_error = Some(super::session::SessionError::ResourceUnavailable);
                    self.observe_mailbox_work(
                        super::work_observation::reason::DRAIN_RESOURCE,
                        None,
                    );
                    success = false;
                    channel = None;
                    break;
                }
                Err(DrainExpiry::Stalled) => {
                    use crate::storage::work_summary::{Activity, activity};
                    // The dial publishes a channel only after authentication.
                    // Inspect it before the failure path discards the stream.
                    activity(if channel.is_none() {
                        Activity::TimeoutDial
                    } else {
                        drain_phase(DrainFailure::Stall, budget.phase());
                        if peer.history_only {
                            Activity::TimeoutHistory
                        } else {
                            Activity::TimeoutExchange
                        }
                    });
                    self.observe_mailbox_work(super::work_observation::reason::DRAIN_TIMEOUT, None);
                }
                Err(DrainExpiry::Yield) => {
                    // Our fairness cap expired with live progress. Discard the
                    // partial stream without cooling down unrelated relay sends.
                    return DrainBatchOutcome::interrupted_by_limit(success);
                }
            }
            if !matches!(result, Ok(Ok(()))) {
                exchange_error = result.ok().and_then(Result::err);
                success = false;
                channel = None;
                break;
            }
        }
        if let Some(channel) = channel {
            self.recycle_channel(super::session_pool::SessionProtocol::Mailbox, channel);
        }
        if self.record_relay_attempt_result(
            &po.public,
            exchange_error.as_ref().map_or(Ok(success), Err),
        ) {
            DrainBatchOutcome::Complete
        } else {
            DrainBatchOutcome::Failed
        }
    }

    // Only suppress a repeated attempt. A new identity or new eligibility for
    // the sibling fallback must run normal admission. Drop the session guard
    // before consulting the directory and privacy owners.
    fn receive_waits_for_session(&self, conv: ConversationId, id: EventId) -> bool {
        let deferred = self
            .dm_ratchet
            .lock()
            .expect("ratchet lock not poisoned")
            .deferred_receive(conv, id);
        let Some((peer, sibling)) = deferred else {
            return false;
        };
        self.certified_sibling(&peer) == sibling
            && self
                .historical_author(&peer.ed25519_pub)
                .map_or(sibling, |proof| proof.public() == peer)
    }

    /// Decrypt (via the Double Ratchet) and emit any not-yet-emitted, non-self
    /// `Message` events in `conv`. A message is marked emitted ONLY after it
    /// successfully decrypts and is recorded — so a transiently-undecryptable one
    /// (author not yet in the roster, or its ratchet key not yet derivable) is
    /// retried on a later sync rather than lost.
    pub(in crate::node) fn emit_new_messages(&self, conv: ConversationId) {
        let result = (|| -> Result<(), NodeError> {
            let mut delivery = self.delivery.lock().expect("delivery lock not poisoned");
            if let Err(error) = self.recover_delivery(&mut delivery) {
                log::warn!("DM processing awaits local delivery recovery: {error}");
                return Ok(());
            }
            let candidates = {
                let log = self.log.lock().expect("log mutex not poisoned");
                log.repository()?
                    .pending_receive_ids(conv, 128, 8 * 1024 * 1024)?
            };
            use crate::storage::work_summary::{Activity, activity_count};
            let (mut loaded, mut unresolved, mut held) = (0, 0, 0);
            let mut receipt_held = 0;
            if !candidates.is_empty() {
                delivery.refresh_receipt_waits(conv, |author| self.historical_author(author));
            }
            for id in candidates {
                if delivery.receipt_waits_for_input(conv, id) {
                    receipt_held += 1;
                    continue;
                }
                if self.receive_waits_for_session(conv, id) {
                    held += 1;
                    continue;
                }
                let Some(event) = self
                    .log
                    .lock()
                    .expect("log mutex not poisoned")
                    .get_verified_retained(&id)?
                else {
                    continue;
                };
                loaded += 1;
                let author = event.event().author.ed25519_pub();
                if let Some(proof) = self.historical_author(author) {
                    let _ = self.accept_dm_event(&event, &proof, &mut delivery)?;
                } else if let Some(device) = self
                    .linked_devices()
                    .into_iter()
                    .find(|device| device.public.ed25519_pub == *author)
                {
                    let _ = self.accept_dm_event_with_author(
                        &event,
                        &device.public,
                        None,
                        &mut delivery,
                    )?;
                } else {
                    unresolved += 1;
                }
            }
            drop(delivery);
            for (activity, count) in [
                (Activity::DmLoaded, loaded),
                (Activity::DmUnresolved, unresolved),
                (Activity::DmHeld, held),
                (Activity::DmReceiptHeld, receipt_held),
            ] {
                if count > 0 {
                    activity_count(activity, count);
                }
            }
            if let Err(error) = self.project_private_dm_controls(conv) {
                log::warn!("private DM controls await durable projection: {error}");
            }
            Ok(())
        })();
        if let Err(error) = result {
            log::warn!("emit_new_messages deferred after storage failure: {error}");
        }
    }
}

#[cfg(test)]
mod channel_metadata_wait_tests {
    use super::*;
    use crate::identity::{account::Account, device::DeviceIdentity};

    fn node(path: &std::path::Path) -> Arc<Node> {
        let peer = crate::discovery::Announce::new_with_account(
            &DeviceIdentity::generate(),
            &Account::generate(),
            "Peer",
            9,
        );
        super::super::test_support::node_with_files(
            path,
            DeviceIdentity::generate(),
            Account::generate(),
            &peer,
        )
        .0
    }

    #[tokio::test]
    async fn local_channel_directory_progresses_while_maintenance_is_held() {
        use crate::{
            channel::ChannelMeta,
            discovery::{Announce, DiscoveryVisibility},
            eventlog::{Event, EventKind},
            node::{AccountDocumentKey, SyncCategory, account_devices::AccountDevice},
        };
        use futures_util::FutureExt;
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
        struct Held(Arc<AtomicBool>);
        impl Drop for Held {
            fn drop(&mut self) {
                self.0.store(false, Ordering::Release);
            }
        }
        let directory = tempfile::tempdir().unwrap();
        let account = Account::generate();
        let source_identity = DeviceIdentity::generate();
        let target_identity = DeviceIdentity::generate();
        let source_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let target_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let source_proof = Announce::new_with_account(
            &source_identity,
            &account,
            "Source",
            source_listener.local_addr().unwrap().port(),
        );
        let target_proof = Announce::new_with_account(
            &target_identity,
            &account,
            "Target",
            target_listener.local_addr().unwrap().port(),
        );
        let source_path = directory.path().join("source");
        let target_path = directory.path().join("target");
        std::fs::create_dir_all(&source_path).unwrap();
        std::fs::create_dir_all(&target_path).unwrap();
        let source = super::super::test_support::node_with_files(
            &source_path,
            source_identity,
            Account::from_secret_bytes(account.secret_bytes()),
            &target_proof,
        )
        .0;
        let target = super::super::test_support::node_with_files(
            &target_path,
            target_identity,
            Account::from_secret_bytes(account.secret_bytes()),
            &source_proof,
        )
        .0;
        for (node, peer, path, proof) in [
            (&source, &target, &source_path, &source_proof),
            (&target, &source, &target_path, &target_proof),
        ] {
            node.account_devices
                .lock()
                .unwrap()
                .insert(AccountDevice {
                    public: peer.identity.public(),
                    certificate: account.certify(&peer.identity.public().ed25519_pub),
                })
                .unwrap();
            node.configure_privacy(path, "pw", proof, Arc::new(DiscoveryVisibility::default()))
                .unwrap();
            for category in [
                SyncCategory::History,
                SyncCategory::Attachments,
                SyncCategory::Appearance,
                SyncCategory::Contacts,
                SyncCategory::Profile,
            ] {
                node.set_device_sync_category(category, false).unwrap();
            }
        }
        let channel = crate::channel::new_channel_id();
        let key = AccountDocumentKey::GroupInventory {
            channel: hex::encode(channel.as_bytes()),
            source_device: source.user_id(),
        };
        let active = Arc::new(AtomicBool::new(false));
        let (entered, entry) = tokio::sync::oneshot::channel();
        let held = active.clone();
        // This is an owned maintenance-future gate, not a simulated Capability
        // RPC. Its lifetime cannot expire and accidentally rescue local work.
        let maintenance = async move {
            held.store(true, Ordering::Release);
            let _held = Held(held);
            let _ = entered.send(());
            std::future::pending::<()>().await;
        };
        let mut tasks = tokio::task::JoinSet::new();
        tasks.spawn(source.clone().run_channel_recovery_with_maintenance(
            Arc::new(tokio::sync::Notify::new()),
            false,
            maintenance,
        ));
        let serving = source.clone();
        tasks.spawn(async move { serving.accept_connections(source_listener).await });
        tasks.spawn(source.clone().run_account_history_loop());
        tasks.spawn(source.clone().run_account_wake_loop());
        tasks.spawn(target.clone().run_accept_loop(target_listener));
        let turns = Arc::new(AtomicUsize::new(0));
        let first_pending = Arc::new(AtomicBool::new(false));
        let observed = std::panic::AssertUnwindSafe(async {
            tokio::time::timeout(Duration::from_secs(30), entry)
                .await
                .unwrap()
                .unwrap();
            assert!(active.load(Ordering::Acquire));
            let event = Event::new(
                &source.identity,
                channel,
                1,
                vec![],
                1,
                1,
                EventKind::MembershipChange,
                ChannelMeta {
                    name: "new local inventory".into(),
                    members: vec![source.identity.public()],
                    epoch: 0,
                    owner: source.user_id(),
                }
                .encode(),
            );
            assert!(event.verify_signature() && event.verify_integrity());
            source.log.lock().unwrap().append_durable(event).unwrap();
            assert!(
                source
                    .channel_checkpoints
                    .source_binding(channel)
                    .unwrap()
                    .is_none()
            );
            assert!(target.account_document_meta(&key).is_none());
            let weak = Arc::downgrade(&source);
            let counted = turns.clone();
            let pending = first_pending.clone();
            *source.account_client_test_hook.lock().unwrap() = Some(Arc::new(move |_, phase| {
                if phase == "channel_recovery_plaintext_done"
                    && counted.fetch_add(1, Ordering::Relaxed) == 0
                {
                    let node = weak.upgrade().unwrap();
                    let unfinished = match node.channel_checkpoints.source_binding(channel) {
                        Ok(None) | Err(LogError::StaleCursor) => true,
                        Ok(Some(_)) => false,
                        Err(_) => panic!("first local turn failed outside bounded preparation"),
                    };
                    pending.store(unfinished, Ordering::Relaxed);
                }
            }));
            // One retained-input demand; subsequent turns must come from the
            // actual bounded owners. No manual projection/history driver runs.
            source.channel_recovery_notify.notify_one();
            tokio::time::timeout(Duration::from_secs(8), async {
                let mut required = None;
                loop {
                    if required.is_none() {
                        required = source.account_document_meta(&key);
                    }
                    let imported = required.as_ref().is_some_and(|head| {
                        target
                            .account_document(&key)
                            .unwrap()
                            .is_some_and(|document| {
                                !document.meta.tombstone
                                    && document.meta.account_public == account.public().ed25519_pub
                                    && &document.meta == head
                            })
                    });
                    let presented = match target.list_channels() {
                        Ok(rows) => rows.iter().any(|row| {
                            row.id == channel && row.name == "new local inventory" && row.archived
                        }),
                        Err(NodeError::Log(LogError::StaleCursor)) => false,
                        Err(_) => {
                            panic!("Directory presentation failed outside bounded preparation")
                        }
                    };
                    if imported && presented {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .expect(
                "new signed Directory state must progress while account maintenance remains held",
            );
            assert!(
                active.load(Ordering::Acquire),
                "maintenance must still be held at publication"
            );
            assert!(
                first_pending.load(Ordering::Relaxed),
                "one local turn must not have completed the cold source"
            );
            assert!(
                turns.load(Ordering::Relaxed) > 1,
                "local preparation must resume across bounded turns"
            );
        })
        .catch_unwind()
        .await;
        eprintln!(
            "maintenance isolation local_turns={} first_pending={} held={} source_head={} target_head={}",
            turns.load(Ordering::Relaxed),
            first_pending.load(Ordering::Relaxed),
            active.load(Ordering::Acquire),
            source.account_document_meta(&key).is_some(),
            target.account_document_meta(&key).is_some(),
        );
        *source.account_client_test_hook.lock().unwrap() = None;
        for node in [&source, &target] {
            node.runtime_work.close();
            node.sessions.clear();
        }
        tasks.abort_all();
        let worker_failures = tokio::time::timeout(Duration::from_secs(15), async {
            let mut failed = 0;
            while let Some(result) = tasks.join_next().await {
                if let Err(error) = result
                    && !error.is_cancelled()
                {
                    failed += 1;
                }
            }
            for node in [&source, &target] {
                node.runtime_work.drain().await;
            }
            failed
        })
        .await
        .expect("all composition fixture owners must join");
        assert_eq!(
            worker_failures, 0,
            "a worker failure must not masquerade as blocked Directory progress"
        );
        assert!(
            !active.load(Ordering::Acquire),
            "parent cancellation must drop held maintenance"
        );
        if let Err(error) = observed {
            std::panic::resume_unwind(error);
        }
    }

    #[tokio::test]
    async fn public_send_resumes_a_source_change_before_metadata_installation() {
        let directory = tempfile::tempdir().unwrap();
        let node = node(directory.path());
        let channel = node.create_channel("before", vec![]).await.unwrap();
        let source = node
            .channel_checkpoints
            .source_binding(channel)
            .unwrap()
            .unwrap();
        let weak = Arc::downgrade(&node);
        *node.channel_metadata_install_test_hook.lock().unwrap() = Some(Box::new(move || {
            let node = weak.upgrade().unwrap();
            assert!(node.log.try_lock().is_ok());
            assert!(node.channels.try_lock().is_ok());
            assert!(node.delivery.try_lock().is_ok());
            node.append_event(
                channel,
                crate::eventlog::EventKind::ChannelRename,
                b"after".to_vec(),
            )
            .unwrap();
            assert!(matches!(
                node.channel_checkpoints.check_source(&source),
                Err(LogError::StaleCursor)
            ));
        }));
        let result = tokio::time::timeout(
            Duration::from_secs(5),
            node.send_channel_message(channel, b"one accepted message"),
        )
        .await
        .expect("selected metadata preparation must finish after a finite source change");
        assert!(result.is_ok());
        assert!(
            node.channel_metadata_install_test_hook
                .lock()
                .unwrap()
                .is_none()
        );
        assert_eq!(
            node.sentlog.lock().unwrap().count(Some(&channel)).unwrap(),
            1
        );
        assert!(
            node.delivery
                .lock()
                .unwrap()
                .pending_transactions()
                .is_empty()
        );
        let state = node
            .channel_checkpoints
            .current_state(channel)
            .unwrap()
            .unwrap();
        assert!(state.name() == "after");
    }

    #[tokio::test]
    async fn metadata_wait_rejects_retired_participant_generation() {
        let directory = tempfile::tempdir().unwrap();
        let node = node(directory.path());
        let channel = node.create_channel("owner fence", vec![]).await.unwrap();
        let weak = Arc::downgrade(&node);
        *node.channel_metadata_install_test_hook.lock().unwrap() = Some(Box::new(move || {
            let node = weak.upgrade().unwrap();
            node.storage.database().transaction(|connection| {
                connection.execute(
                    "UPDATE participant_event_ownership SET generation=generation+1 WHERE singleton=1",
                    [],
                )?;
                Ok(())
            }).unwrap();
        }));
        let result =
            tokio::time::timeout(Duration::from_secs(5), node.await_channel_metadata(channel))
                .await
                .expect("an invalid participant owner must fail without retrying");
        assert!(matches!(result, Err(NodeError::Log(LogError::StaleCursor))));
        assert!(
            node.delivery
                .lock()
                .unwrap()
                .pending_transactions()
                .is_empty()
        );
    }

    #[tokio::test]
    async fn metadata_wait_rejects_retired_source_before_checkpoint_cleanup() {
        let directory = tempfile::tempdir().unwrap();
        let node = node(directory.path());
        let channel = node.create_channel("retired source", vec![]).await.unwrap();
        let weak = Arc::downgrade(&node);
        *node.channel_metadata_install_test_hook.lock().unwrap() = Some(Box::new(move || {
            let node = weak.upgrade().unwrap();
            assert!(
                node.log
                    .lock()
                    .unwrap()
                    .drop_conversation(&channel)
                    .unwrap()
                    > 0
            );
            assert!(
                node.log
                    .lock()
                    .unwrap()
                    .repository()
                    .unwrap()
                    .metadata(&channel)
                    .unwrap()
                    .is_some_and(|metadata| metadata.count == 0)
            );
            let checkpoint_retained: bool = node
                .storage
                .database()
                .read(|connection| {
                    Ok(connection.query_row(
                        "SELECT EXISTS(SELECT 1 FROM channel_current WHERE channel=?1)",
                        [channel.as_bytes().as_slice()],
                        |row| row.get(0),
                    )?)
                })
                .unwrap();
            assert!(
                checkpoint_retained,
                "source removal precedes independent checkpoint cleanup"
            );
        }));
        let result =
            tokio::time::timeout(Duration::from_secs(5), node.await_channel_metadata(channel))
                .await
                .expect("a retired source must fail without waiting for background cleanup");
        assert!(matches!(result, Err(NodeError::Log(LogError::StaleCursor))));
        // Empty channels that have no obsolete checkpoint keep their existing
        // successful preparation result; this guard only classifies a failure.
        assert!(
            node.await_channel_metadata(ConversationId::new([91; 32]))
                .await
                .is_ok()
        );
    }

    #[tokio::test]
    async fn metadata_wait_propagates_corrupt_current_state() {
        let directory = tempfile::tempdir().unwrap();
        let node = node(directory.path());
        let channel = node
            .create_channel("storage failure", vec![])
            .await
            .unwrap();
        let weak = Arc::downgrade(&node);
        *node.channel_metadata_install_test_hook.lock().unwrap() = Some(Box::new(move || {
            let node = weak.upgrade().unwrap();
            node.storage
                .database()
                .transaction(|connection| {
                    connection.execute(
                        "UPDATE channel_current SET state=X'00' WHERE channel=?1",
                        [channel.as_bytes().as_slice()],
                    )?;
                    Ok(())
                })
                .unwrap();
        }));
        let result =
            tokio::time::timeout(Duration::from_secs(5), node.await_channel_metadata(channel))
                .await
                .expect("storage corruption must not become a preparation retry");
        assert!(matches!(
            result,
            Err(NodeError::Log(LogError::CorruptFile(_)))
        ));
        assert!(
            node.delivery
                .lock()
                .unwrap()
                .pending_transactions()
                .is_empty()
        );
    }
}

#[cfg(test)]
mod channel_plaintext_retry_tests {
    use super::*;
    use crate::node::reception_effects::ArrivalKind;

    #[test]
    fn source_revision_continuation_preserves_arrival_and_storage_backoff() {
        let now = std::time::Instant::now();
        let stale = NodeError::Log(LogError::StaleCursor);
        let mut lane = ChannelPlaintextRetry {
            continuation: Some(ArrivalKind::Live),
            legacy_batch_visible: true,
            ..Default::default()
        };
        for _ in 0..16 {
            assert!(!lane.record_failure(&stale, now));
            assert!(lane.legacy_batch_visible);
        }
        assert!(lane.retry_at.is_none());
        assert_eq!(lane.delay_ms, 0);
        assert!(matches!(lane.continuation, Some(ArrivalKind::Live)));

        let failures = [
            NodeError::Log(LogError::Io(std::io::Error::other("retry test"))),
            NodeError::Log(LogError::Database(Box::new(std::io::Error::other(
                "retry test",
            )))),
            NodeError::Log(LogError::Storage(
                crate::storage::errors::StorageError::KeyDerivationFailed,
            )),
        ];
        for (error, seconds) in failures.iter().zip([1, 2, 4]) {
            assert!(lane.record_failure(error, now));
            assert!(lane.legacy_batch_visible);
            let deadline = now + Duration::from_secs(seconds);
            assert_eq!(lane.retry_at, Some(deadline));
            assert_eq!(lane.delay_ms, seconds * 2000);
            assert!(matches!(lane.continuation, Some(ArrivalKind::CatchUp)));
            assert!(!lane.record_failure(&stale, now));
            assert!(lane.legacy_batch_visible);
            assert_eq!(lane.retry_at, Some(deadline));
            assert_eq!(lane.delay_ms, seconds * 2000);
        }
    }
}

#[cfg(test)]
mod post_office_drain_schedule_tests {
    use super::*;
    use crate::identity::{account::Account, device::DeviceIdentity};

    fn candidates(node: &Node, count: u16) -> Vec<(DrainKey, PeerRecord)> {
        (1..=count)
            .map(|port| {
                let identity = DeviceIdentity::generate();
                let proof = crate::discovery::Announce::new_post_office(&identity, "Relay", port);
                let mut roster = crate::discovery::Roster::default();
                roster.update(&proof, "127.0.0.1".parse().unwrap(), &node.user_id());
                let peer = roster.peers().into_iter().next().unwrap();
                (node.drain_key(&peer), peer)
            })
            .collect()
    }

    fn node(dir: &std::path::Path) -> Arc<Node> {
        let peer = crate::discovery::Announce::new_with_account(
            &DeviceIdentity::generate(),
            &Account::generate(),
            "Peer",
            9,
        );
        super::super::test_support::node_with_files(
            dir,
            DeviceIdentity::generate(),
            Account::generate(),
            &peer,
        )
        .0
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum ProbeCase {
        Pooled,
        Certified,
        CertifiedLegacy,
        Recover,
        Fresh,
        Malformed,
        Revoked,
        SecondMailbox,
        CloseAgain,
        NextPeer,
    }

    #[tokio::test]
    async fn mailbox_probe_reuses_completed_office_turns_on_one_socket() {
        mailbox_probe_case(ProbeCase::Pooled, DrainBatchOutcome::Complete, 1, 2).await;
    }

    #[tokio::test]
    async fn mailbox_probe_reuses_a_certified_office_only_with_session_presence() {
        // Both advertise the same kind of pinned office. A legacy listener
        // still serves the mailbox but cannot lend its device-only channel.
        mailbox_probe_case(
            ProbeCase::CertifiedLegacy,
            DrainBatchOutcome::Complete,
            2,
            2,
        )
        .await;
        mailbox_probe_case(ProbeCase::Certified, DrainBatchOutcome::Complete, 1, 2).await;
    }

    #[tokio::test]
    async fn mailbox_probe_recovers_a_reused_close_after_checkout() {
        mailbox_probe_case(ProbeCase::Recover, DrainBatchOutcome::Complete, 2, 2).await;
    }

    #[tokio::test]
    async fn mailbox_probe_never_replays_a_later_generation_or_invalid_exchange() {
        use ProbeCase::*;
        for case in [Fresh, Malformed, Revoked, SecondMailbox] {
            mailbox_probe_case(
                case,
                DrainBatchOutcome::Failed,
                1,
                if case == SecondMailbox { 2 } else { 1 },
            )
            .await;
        }
    }

    #[tokio::test]
    async fn mailbox_probe_replacement_is_bounded_across_the_batch() {
        mailbox_probe_case(ProbeCase::CloseAgain, DrainBatchOutcome::Failed, 2, 2).await;
        mailbox_probe_case(ProbeCase::NextPeer, DrainBatchOutcome::Failed, 2, 3).await;
    }

    async fn mailbox_probe_case(
        case: ProbeCase,
        expected: DrainBatchOutcome,
        connections: usize,
        probes: usize,
    ) {
        use crate::discovery::Announce;
        use crate::node::session::{RemoteHaveBudget, mailbox};
        use crate::postoffice::{IndexedPostOffice, mailbox_service, opaque::RelayMailbox};
        use crate::storage::profile::ProfileStorageLease;
        use mesh_talk_protocol::mailbox::service::probe_scope;

        let dir = tempfile::tempdir().unwrap();
        let rd = tempfile::tempdir().unwrap();
        let client = node(dir.path());
        client.set_bridge_discovery_enabled(case == ProbeCase::SecondMailbox);
        let peers: Vec<_> = (0..if case == ProbeCase::NextPeer { 2 } else { 1 })
            .map(|_| DrainPeer {
                public: DeviceIdentity::generate().public(),
                history_only: false,
            })
            .collect();
        client.replace_verified_dm_pull_peers(peers.iter().map(|p| p.public.user_id()).collect());
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let relay = DeviceIdentity::generate();
        let certified = matches!(case, ProbeCase::Certified | ProbeCase::CertifiedLegacy);
        let port = listener.local_addr().unwrap().port();
        let proof = if certified {
            client
                .configure_privacy(
                    dir.path(),
                    "pw",
                    &client.signed_announce("Client", 1),
                    Arc::new(crate::discovery::DiscoveryVisibility::new(true)),
                )
                .unwrap();
            Announce::new_post_office_with_account(&relay, &Account::generate(), "Office", port)
        } else {
            Announce::new_post_office(&relay, "Office", port)
        };
        client.roster.lock().unwrap().update(
            &proof,
            "127.0.0.1".parse().unwrap(),
            &client.user_id(),
        );
        if certified {
            client.cache_discovered_peers().unwrap();
        }
        let po = client.routing_peer(&proof.user_id).unwrap();
        let office = std::sync::Mutex::new(
            IndexedPostOffice::open_with_lease(
                ProfileStorageLease::acquire(rd.path()).unwrap(),
                &rd.path().join("office.log"),
                "pw",
                &relay,
            )
            .unwrap(),
        );
        let budget = RemoteHaveBudget::default();
        let warm = RelayMailbox::derive_id(
            &client.identity,
            &DeviceIdentity::generate().public(),
            Some(&po.public),
        )
        .unwrap();
        let mut accepted = 0;
        let mut requested = Vec::new();
        let server = async {
            loop {
                let (socket, _) = listener.accept().await.unwrap();
                accepted += 1;
                let mut channel = if case == ProbeCase::Certified {
                    socket.set_nodelay(true).unwrap();
                    SecureChannel::accept_with_presence(socket, &relay, Some(&proof), |_| true)
                        .await
                        .unwrap()
                } else {
                    crate::node::transport::secure_accept(socket, &relay)
                        .await
                        .unwrap()
                };
                let mut authorized = None;
                while let Ok(frame) = channel.recv().await {
                    if let Some(scope) = probe_scope(&frame)
                        && scope != warm
                    {
                        requested.push(scope);
                        // Close only once the probe has crossed the checkout liveness check.
                        let close = match case {
                            ProbeCase::SecondMailbox => requested.len() == 2,
                            ProbeCase::NextPeer => requested.len() != 2,
                            ProbeCase::Pooled
                            | ProbeCase::Certified
                            | ProbeCase::CertifiedLegacy => false,
                            ProbeCase::Recover => accepted == 1,
                            ProbeCase::Malformed => {
                                channel.send(b"invalid").await.unwrap();
                                true
                            }
                            ProbeCase::Revoked => {
                                client.replace_verified_dm_pull_peers(Vec::new());
                                true
                            }
                            ProbeCase::Fresh | ProbeCase::CloseAgain => true,
                        };
                        if close {
                            break;
                        }
                    }
                    mailbox_service::serve(&mut channel, &office, &frame, &budget, &mut authorized)
                        .await
                        .unwrap();
                }
            }
        };
        let drain = async {
            let run = |connection| {
                client.drain_one_post_office_with_channel(
                    &po,
                    &peers,
                    0..peers.len(),
                    connection,
                    DrainMode::Background(None),
                )
            };
            let connection = match case {
                ProbeCase::Pooled | ProbeCase::Certified | ProbeCase::CertifiedLegacy => {
                    assert_eq!(run(None).await, DrainBatchOutcome::Complete);
                    None
                }
                ProbeCase::Fresh => None,
                _ => {
                    // An already used stream can also arrive directly from a
                    // legacy watch negotiation or a previous peer in the batch.
                    let mut channel = client.privacy_sync_dial(po.addr, &po.public).await.unwrap();
                    assert!(mailbox::negotiate(&mut channel, warm).await.unwrap());
                    Some(channel)
                }
            };
            run(connection).await
        };
        let outcome = tokio::select! {
            _ = Box::pin(server) => unreachable!(),
            result = tokio::time::timeout(Duration::from_secs(5), Box::pin(drain)) => result.unwrap(),
        };
        assert_eq!(outcome, expected, "{case:?}");
        assert_eq!(
            (accepted, requested.len()),
            (connections, probes),
            "{case:?}"
        );
        if connections == 2 {
            assert_eq!(requested[0], requested[1], "replace only the failed scope");
        }
        if case == ProbeCase::SecondMailbox {
            assert_ne!(requested[0], requested[1]);
        }
        if case == ProbeCase::NextPeer {
            assert_ne!(requested[1], requested[2]);
        }
    }

    #[tokio::test]
    async fn mailbox_discovery_reuses_dm_coverage_but_keeps_pending_group_repair() {
        let dir = tempfile::tempdir().unwrap();
        let other = DeviceIdentity::generate();
        let proof =
            crate::discovery::Announce::new_with_account(&other, &Account::generate(), "Peer", 9);
        let (node, _, _) = super::super::test_support::node_with_files(
            dir.path(),
            DeviceIdentity::generate(),
            Account::generate(),
            &proof,
        );
        let group = node
            .create_channel("Shared", vec![proof.public()])
            .await
            .unwrap();
        let discover = |expected_pending| {
            let before = node.channel_checkpoints.state_hydrations();
            let (peers, pending) = node.post_office_drain_peers();
            assert_eq!(pending, expected_pending);
            assert_eq!(peers.len(), 1);
            assert!(!peers[0].history_only && peers[0].public == proof.public());
            node.channel_checkpoints.state_hydrations() - before
        };
        node.replace_verified_dm_pull_peers(vec![proof.user_id.clone()]);
        let projections = || node.channel_checkpoints.projection_hydrations();
        let cold = projections();
        assert_eq!(discover(false), 0, "DM already covers this exact device");
        let warm = projections();
        assert_eq!(warm, cold + 1, "check for pending repair before learning");
        for _ in 0..6 {
            assert_eq!(discover(false), 0);
        }
        assert_eq!(
            projections(),
            warm,
            "unchanged DM coverage must not restore membership"
        );

        node.replace_verified_dm_pull_peers(Vec::new());
        assert_eq!(
            discover(false),
            1,
            "group-only coverage needs current membership"
        );
        assert!(
            projections() > warm,
            "removing DM coverage needs fresh authority"
        );

        node.replace_verified_dm_pull_peers(vec![proof.user_id.clone()]);
        assert_eq!(discover(false), 0);
        let ready = projections();
        assert_eq!(discover(false), 0);
        assert_eq!(projections(), ready);
        {
            let mut log = node.log.lock().unwrap();
            let (parents, lamport) = log.prepare(&group).unwrap();
            log.append(Event::new(
                &other,
                group,
                1,
                parents,
                lamport,
                1,
                EventKind::ChannelLeave,
                vec![],
            ))
            .unwrap();
        }
        assert_eq!(
            discover(true),
            0,
            "a stale group must prevent a quiet watch"
        );
        node.await_channel_metadata(group).await.unwrap();
        assert_eq!(discover(false), 0);
        node.replace_verified_dm_pull_peers(Vec::new());
        let (peers, pending) = node.post_office_drain_peers();
        assert!(!pending && peers.is_empty());
    }

    #[test]
    fn phone_mailbox_without_presence_requires_certified_membership_and_history() {
        use crate::node::{SyncCategory, account_devices::AccountDevice};
        let dir = tempfile::tempdir().unwrap();
        let pc = node(dir.path());
        let phone = DeviceIdentity::generate().public();
        pc.set_post_office_enabled(true);
        pc.set_bridge_discovery_enabled(true);
        let before = pc.post_office_drain_peers().0.len();
        assert!(!pc.verified_dm_pull_peer(&phone.user_id()));
        assert!(pc.historical_author(&phone.ed25519_pub).is_none());
        pc.account_devices
            .lock()
            .unwrap()
            .insert(AccountDevice {
                certificate: pc.account.certify(&phone.ed25519_pub),
                public: phone.clone(),
            })
            .unwrap();
        assert_eq!(pc.post_office_drain_peers().0.len(), before + 1);
        assert!(
            pc.post_office_drain_peers()
                .0
                .iter()
                .any(|p| p.history_only && p.public == phone)
        );
        pc.set_bridge_discovery_enabled(false);
        assert_eq!(pc.post_office_drain_peers().0.len(), before);
        pc.set_bridge_discovery_enabled(true);
        pc.set_device_sync_category(SyncCategory::History, false)
            .unwrap();
        assert_eq!(pc.post_office_drain_peers().0.len(), before);
        pc.set_device_sync_category(SyncCategory::History, true)
            .unwrap();
        assert_eq!(pc.post_office_drain_peers().0.len(), before + 1);
    }

    #[test]
    fn empty_dirty_drain_retains_deadline_while_active_scope_retries() {
        let dir = tempfile::tempdir().unwrap();
        let node = node(dir.path());
        let candidates = candidates(&node, 1);
        let key = candidates[0].0.clone();
        let now = tokio::time::Instant::now();
        let due = now + POST_OFFICE_DRAIN_INTERVAL;
        let mut moved = candidates[0].1.clone();
        moved.routes[0].addr.set_ip("127.0.0.2".parse().unwrap());
        moved.addr = moved.routes[0].addr;
        let relocated = [(node.drain_key(&moved), moved)];

        for (result, dirty) in [(None, true), (Some(false), true), (Some(true), false)] {
            let mut schedule = PostOfficeDrainSchedule::default();
            schedule.completed(key.clone(), result, dirty, now);
            assert!(schedule.select(&candidates, &[], now).is_none());
            assert_eq!(schedule.next_wake(&candidates, &[], now), due);
            assert_eq!(schedule.select(&relocated, &[], now), Some(0));
            assert_eq!(schedule.select(&candidates, &[], due), Some(0));
        }

        let mut schedule = PostOfficeDrainSchedule::default();
        schedule.completed(key, Some(true), true, now);
        assert_eq!(schedule.select(&candidates, &[], now), Some(0));
    }

    #[test]
    fn drain_work_identity_ignores_preference_but_preserves_endpoint_and_authority_changes() {
        let dir = tempfile::tempdir().unwrap();
        let node = node(dir.path());
        let mut peer = candidates(&node, 1).remove(0).1;
        let mut second = peer.routes[0].clone();
        second.addr.set_ip("127.0.0.2".parse().unwrap());
        peer.routes.push(second);
        let original = node.drain_key(&peer);
        peer.routes.reverse();
        peer.addr = peer.routes[0].addr;
        assert_eq!(node.drain_key(&peer), original);
        let mut changed = peer.clone();
        changed.routes.pop();
        changed.addr = changed.routes[0].addr;
        assert_ne!(node.drain_key(&changed), original);
        changed = peer.clone();
        changed.routes[0].source = crate::discovery::roster::RouteSource::Gateway;
        assert_ne!(node.drain_key(&changed), original);
        changed = peer.clone();
        changed.account_id = Some("replacement".into());
        assert_ne!(node.drain_key(&changed), original);
        changed = peer.clone();
        changed.post_office = false;
        assert_ne!(node.drain_key(&changed), original);
        changed = peer.clone();
        changed.routes.clear();
        let legacy = node.drain_key(&changed);
        changed.addr.set_port(2);
        assert_ne!(
            node.drain_key(&changed),
            legacy,
            "legacy preferred-only records retain their endpoint"
        );
        node.privacy
            .generation
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        assert_ne!(node.drain_key(&peer), original);
    }

    #[test]
    fn primary_reserves_capacity_while_alternatives_rotate_without_duplicate_exchanges() {
        let dir = tempfile::tempdir().unwrap();
        let node = node(dir.path());
        let candidates = candidates(&node, 4);
        let now = tokio::time::Instant::now();
        let mut schedule = PostOfficeDrainSchedule::default();
        assert_eq!(schedule.select(&candidates, &[], now), Some(0));
        let mut active = vec![candidates[0].0.clone()];
        assert_eq!(schedule.select(&candidates, &active, now), Some(1));
        active.push(candidates[1].0.clone());
        assert_eq!(schedule.select(&candidates, &active, now), None);
        active.pop();
        schedule.completed(candidates[1].0.clone(), Some(true), false, now);
        assert_eq!(
            schedule.select(&candidates, &active, now),
            None,
            "a third office cannot take the idle healthy office's slot"
        );
        assert_eq!(
            schedule.next_wake(&candidates, &active, now),
            now + POST_OFFICE_DRAIN_INTERVAL
        );
        let next = now + POST_OFFICE_DRAIN_INTERVAL;
        assert_eq!(schedule.select(&candidates, &active, next), Some(1));
        active.clear();
        schedule.completed(candidates[0].0.clone(), Some(true), false, next);
        schedule.completed(candidates[1].0.clone(), Some(true), false, next);
        assert_eq!(schedule.select(&candidates, &active, next), Some(2));
        schedule.completed(candidates[2].0.clone(), Some(true), false, next);
        assert_eq!(schedule.select(&candidates, &active, next), Some(3));
        schedule.completed(candidates[1].0.clone(), Some(false), false, next);
        assert!(
            schedule.primary.is_none(),
            "an actual failure yields the primary role"
        );
    }

    #[test]
    fn bounded_due_metadata_never_discards_a_live_cadence_deadline() {
        let dir = tempfile::tempdir().unwrap();
        let node = node(dir.path());
        let candidates = candidates(&node, MAX_DRAIN_DUE_ENTRIES as u16 + 1);
        let now = tokio::time::Instant::now();
        let mut schedule = PostOfficeDrainSchedule::default();
        for (key, _) in &candidates[..MAX_DRAIN_DUE_ENTRIES] {
            schedule.completed(key.clone(), None, false, now);
        }
        assert_eq!(schedule.due.len(), MAX_DRAIN_DUE_ENTRIES);
        assert_eq!(schedule.select(&candidates, &[], now), None);
        assert_eq!(
            schedule.next_wake(&candidates, &[], now),
            now + POST_OFFICE_DRAIN_INTERVAL
        );
        assert!(
            schedule
                .select(&candidates, &[], now + POST_OFFICE_DRAIN_INTERVAL)
                .is_some()
        );
        assert!(
            schedule.due.is_empty(),
            "expired cadence hints require no background cleanup"
        );
    }
}

#[cfg(test)]
mod file_recovery_tests {
    use crate::discovery::Announce;
    use crate::identity::{account::Account, device::DeviceIdentity};

    std::thread_local! {
        pub(super) static DISCOVERY_PASSES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    fn recovery_node(path: &std::path::Path) -> std::sync::Arc<crate::node::Node> {
        let peer = Announce::new_with_account(
            &DeviceIdentity::generate(),
            &Account::generate(),
            "peer",
            9,
        );
        crate::node::test_support::node_with_files(
            path,
            DeviceIdentity::generate(),
            Account::generate(),
            &peer,
        )
        .0
    }

    #[test]
    fn cached_media_retry_preserves_deadline_and_wakes_on_progress_or_network_change() {
        use crate::storage::database::observations::READ_GUARDS;
        use std::time::{Duration, Instant};
        let dir = tempfile::tempdir().unwrap();
        let node = recovery_node(dir.path());
        let peers = node.roster.lock().unwrap().peers();
        assert_eq!(peers.len(), 1);
        let work = crate::node::filebook::FileDownload {
            file: super::ConversationId::new([13; 32]),
            revision: 7,
        };
        let start = Instant::now();
        let select = |ms, retained, network| {
            let epoch = super::RepairEpoch { demand: 3, network };
            let mut selected = peers.clone();
            let result = node.select_file_repairs(
                work,
                super::RepairInput {
                    epoch,
                    retained,
                    author: super::Author::from_ed25519(peers[0].public.ed25519_pub),
                    cached_media: true,
                },
                &mut selected,
                start + Duration::from_millis(ms),
            );
            assert_eq!(result.len(), selected.len());
            result
        };
        let before = READ_GUARDS.get();
        let first = select(0, 0, 1).pop().unwrap();
        assert_eq!(first.delay, Duration::from_millis(500));
        node.file_source_retries.lock().unwrap().settled(
            first.key,
            first.source,
            first.delay,
            start,
        );
        assert!(select(0, 0, 1).is_empty());
        assert_eq!(select(100, 1, 1).len(), 1);
        assert_eq!(select(200, 0, 2).len(), 1);
        assert!(select(499, 0, 1).is_empty());
        let second = select(500, 0, 1).pop().unwrap();
        assert_eq!(second.delay, Duration::from_secs(60));
        assert_eq!(READ_GUARDS.get(), before);
    }

    #[test]
    fn file_download_demand_preserves_late_wakes_and_bounds_history() {
        let mut demand = super::FileDownloadDemand::default();
        let id = |n: usize| {
            let mut bytes = [0u8; 32];
            bytes[..8].copy_from_slice(&(n as u64).to_be_bytes());
            super::ConversationId::new(bytes)
        };
        let file = id(0);
        demand.note(file);
        let pass = demand.generation;
        for _ in 0..512 {
            demand.note(id(1));
        }
        assert_eq!(demand.recent.len(), 2);
        assert_eq!(demand.for_pass(file, demand.generation), pass);
        demand.note(file);
        assert_eq!(demand.for_pass(file, pass), pass);
        assert!(demand.for_pass(file, demand.generation) > pass);
        for n in 1..=super::FileDownloadDemand::CAPACITY {
            demand.note(id(n));
        }
        assert_eq!(demand.recent.len(), super::FileDownloadDemand::CAPACITY);
        assert!(demand.for_pass(file, demand.generation) > pass);
        assert_eq!(demand.for_pass(file, pass), pass);
    }

    #[test]
    fn empty_file_source_covers_only_the_route_used_before_the_request() {
        use crate::storage::database::observations::READ_GUARDS;
        use std::time::Instant;
        let dir = tempfile::tempdir().unwrap();
        let node = recovery_node(dir.path());
        let selected = node.roster.lock().unwrap().peers().pop().unwrap();
        let public = &selected.public;
        let proof = node
            .roster
            .lock()
            .unwrap()
            .announcement(public)
            .unwrap()
            .clone();
        let mut other = selected.addr;
        other.set_port(10);
        node.remember_peer(public, Some(&proof), selected.addr.ip())
            .unwrap();
        let before = READ_GUARDS.get();
        let route = node
            .authenticated_file_route(&selected, selected.addr)
            .unwrap();
        assert!(node.authenticated_file_route(&selected, other).is_none());
        let current = || {
            let roster = node.roster.lock().unwrap();
            let id = public.user_id();
            super::RepairRoute::capture(
                roster.get(&id).unwrap(),
                roster.last_direct_repair(&id),
                Instant::now(),
            )
        };
        assert!(route == current());
        // The reply to the first request must leave a newer endpoint eligible.
        node.roster
            .lock()
            .unwrap()
            .mark_authenticated(public, other);
        assert!(route != current());
        assert!(
            node.authenticated_file_route(&selected, selected.addr)
                .is_none()
        );
        // Even if the original address wins again, a second address learned
        // during the dial is outside that handshake's coverage.
        node.roster
            .lock()
            .unwrap()
            .mark_authenticated(public, selected.addr);
        assert!(
            node.authenticated_file_route(&selected, selected.addr)
                .unwrap()
                != current()
        );
        assert_eq!(READ_GUARDS.get(), before);
    }

    #[test]
    fn empty_file_source_skips_do_not_slide_the_deadline_or_block_new_work() {
        use crate::storage::database::observations::READ_GUARDS;
        use std::time::{Duration, Instant};
        let dir = tempfile::tempdir().unwrap();
        let node = recovery_node(dir.path());
        let peers = node.roster.lock().unwrap().peers();
        let work = crate::node::filebook::FileDownload {
            file: super::ConversationId::new([9; 32]),
            revision: 7,
        };
        let start = Instant::now();
        let input = super::RepairInput {
            epoch: super::RepairEpoch {
                demand: 3,
                network: 2,
            },
            retained: 0,
            author: super::Author::from_ed25519(peers[0].public.ed25519_pub),
            cached_media: false,
        };
        let select = |ms, job, source| {
            let now = start + Duration::from_millis(ms);
            // Simulate fresh LAN announcements for the same endpoint. Letting
            // presence expire would legitimately start a new source attempt.
            let mut selected = peers.clone();
            selected[0].last_seen = now;
            for route in &mut selected[0].routes {
                route.last_seen = now;
            }
            assert!(selected[0].scheduling_deadline(now).is_some());
            let mut result = node.select_file_repairs(job, source, &mut selected, now);
            assert_eq!(result.len(), selected.len());
            result.pop()
        };
        let before = READ_GUARDS.get();
        let record = |turn: super::RepairAttempt, ms, retained| {
            turn.record_result(
                &mut node.file_source_retries.lock().unwrap(),
                retained,
                false,
                start + Duration::from_millis(ms),
            );
        };
        // An interrupted exchange and a concurrent advance give no empty result.
        record(select(0, work, input).unwrap(), 0, 0);
        let mut advanced = select(0, work, input).unwrap();
        advanced.confirmed_empty = true;
        record(advanced, 0, 1);
        let mut admitted = Vec::new();
        // An unrelated queue keeps waking the receiver at 10 Hz. Exercise
        // the full idle repair interval, not just the initial publication.
        for ms in (0..900_000).step_by(100) {
            if let Some(mut turn) = select(ms, work, input) {
                admitted.push(ms);
                turn.confirmed_empty = true;
                record(turn, ms, 0);
            }
        }
        assert_eq!(
            admitted,
            [
                0, 500, 3500, 9500, 21_500, 45_500, 93_500, 189_500, 381_500, 681_500
            ],
            "only confirmed empty rounds advance this source to sparse repair"
        );
        let newer = crate::node::filebook::FileDownload {
            revision: 8,
            ..work
        };
        let another = super::RepairInput {
            author: super::Author::from_ed25519([23; 32]),
            ..input
        };
        // Silent availability must still get another attempt after five
        // minutes, even when no notification can identify the file.
        let edge = 981_499;
        assert!(select(edge, newer, input).is_some());
        assert!(select(edge, work, another).is_some());
        assert!(
            select(
                edge,
                work,
                super::RepairInput {
                    retained: 1,
                    ..input
                }
            )
            .is_some()
        );
        let mut network = input;
        network.epoch.network += 1;
        assert!(select(edge, work, network).is_some());
        assert!(select(edge, work, input).is_none());
        let due = select(edge + 1, work, input).unwrap();
        assert!(
            !node
                .file_source_retries
                .lock()
                .unwrap()
                .previously_failed(&due.key, &due.source)
        );

        // A real wake resets the short publication grace period for this file.
        let mut requested = input;
        requested.epoch.demand += 1;
        let mut fresh = select(edge + 1, work, requested).unwrap();
        fresh.confirmed_empty = true;
        record(fresh, edge + 1, 0);
        assert!(select(edge + 500, work, requested).is_none());
        assert!(select(edge + 501, work, requested).is_some());
        assert_eq!(READ_GUARDS.get(), before);
    }

    #[test]
    fn receive_discovery_empty_tail_uses_one_read() {
        use crate::storage::database::observations::READ_GUARDS;
        let dir = tempfile::tempdir().unwrap();
        let node = recovery_node(dir.path());
        node.discover_file_receives().unwrap();
        let before = READ_GUARDS.get();
        for _ in 0..16 {
            node.discover_file_receives().unwrap();
        }
        assert_eq!(READ_GUARDS.get() - before, 16);
    }

    #[test]
    fn erased_file_receive_retires_only_after_checked_commit() {
        use crate::eventlog::{ConversationId, Event, EventKind};
        use crate::node::conversation::{account_conversation_id, dm_conversation_id};

        let dir = tempfile::tempdir().unwrap();
        let node = recovery_node(dir.path());
        let sender = DeviceIdentity::generate();
        let account = Account::generate();
        let proof = Announce::new_with_account(&sender, &account, "sender", 9);
        let conv = dm_conversation_id(&sender.public(), &node.identity.public());
        let host = account_conversation_id(&account.account_id(), &node.account_id());
        let manifest = crate::file::FileManifest {
            name: "erased.txt".into(),
            size: 0,
            mime: "text/plain".into(),
            checksum: crate::file::file_checksum(&[]),
            file_key: [3; 32],
            file_conv: ConversationId::new([4; 32]),
            chunk_count: 1,
        };
        let event = Event::new(
            &sender,
            conv,
            1,
            vec![],
            1,
            100,
            EventKind::FileManifest,
            crate::dm::seal(
                &sender,
                &node.identity.public().x25519_pub,
                &manifest.encode(),
            )
            .unwrap(),
        );
        let id = event.id;
        node.log.lock().unwrap().append_durable(event).unwrap();
        node.delivery.lock().unwrap().erase_file(host, id).unwrap();
        let files = node.files.lock().unwrap().clone();
        let receive = || node.process_file_events_reception_turn(conv, "catch_up");
        receive().unwrap();
        assert!(!files.processed(id).unwrap(), "missing sender proof");
        assert_eq!(files.receive_conversations().unwrap(), vec![conv]);

        node.roster
            .lock()
            .unwrap()
            .update(&proof, "127.0.0.1".parse().unwrap(), &node.user_id());
        let db = node.storage.database();
        db.transaction(|c| {
            c.execute_batch(
                "CREATE TEMP TRIGGER reject_file_retirement BEFORE DELETE ON file_receive_pending
                 BEGIN SELECT RAISE(ABORT, 'failed file retirement'); END",
            )?;
            Ok(())
        })
        .unwrap();
        assert!(matches!(
            receive(),
            Err(super::NodeError::Log(super::LogError::Database(_)))
        ));
        assert!(!files.processed(id).unwrap());
        assert_eq!(files.receive_conversations().unwrap(), vec![conv]);
        db.transaction(|c| {
            c.execute_batch("DROP TRIGGER reject_file_retirement")?;
            Ok(())
        })
        .unwrap();
        node.retry_file_receives();
        assert!(files.processed(id).unwrap());
        assert!(files.receive_conversations().unwrap().is_empty());
        let writes = db.successful_write_commits();
        node.retry_file_receives();
        assert_eq!(db.successful_write_commits(), writes);
        assert!(files.manifest(manifest.file_conv).unwrap().is_none());
        assert!(node.delivery.lock().unwrap().retry_receipts(1).is_empty());
    }

    #[test]
    fn receive_discovery_empty_tail_is_shared_by_eight_conversations() {
        let dir = tempfile::tempdir().unwrap();
        let node = recovery_node(dir.path());
        node.discover_file_receives().unwrap();
        node.storage.database().transaction(|c| {
            for index in 1..=8u8 {
                c.execute("INSERT INTO file_receive_pending SELECT account,?1,?2,64,next_ticket+?3 FROM file_receive_scan",
                    rusqlite::params![[index;32].as_slice(),[index+8;32].as_slice(),index])?;
            }
            Ok(())
        }).unwrap();
        assert_eq!(
            node.files
                .lock()
                .unwrap()
                .receive_conversations()
                .unwrap()
                .len(),
            8
        );
        DISCOVERY_PASSES.set(0);
        node.retry_file_receives();
        assert!(
            node.files
                .lock()
                .unwrap()
                .receive_conversations()
                .unwrap()
                .is_empty()
        );
        assert_eq!(DISCOVERY_PASSES.get(), 1);
    }

    #[test]
    fn receive_discovery_rechecks_new_commits_rewinds_and_full_pages() {
        use crate::eventlog::{ConversationId, Event, EventKind};
        let dir = tempfile::tempdir().unwrap();
        let node = recovery_node(dir.path());
        let files = node.files.lock().unwrap().clone();
        let sender = DeviceIdentity::generate();
        let conversation = ConversationId::new([23; 32]);
        let append = |sequence| {
            node.log
                .lock()
                .unwrap()
                .append_durable(Event::new(
                    &sender,
                    conversation,
                    sequence,
                    vec![],
                    sequence,
                    0,
                    EventKind::Message,
                    vec![1],
                ))
                .unwrap();
        };
        node.retry_file_receives();
        assert!(!files.receive_scan().unwrap().1);
        for sequence in 1..=129 {
            append(sequence);
        }
        node.storage.database().transaction(|c| {
            c.execute("INSERT INTO file_receive_pending SELECT account,?1,?2,64,next_ticket FROM file_receive_scan",
                      rusqlite::params![[51u8;32].as_slice(),[52u8;32].as_slice()])?;
            Ok(())
        }).unwrap();
        DISCOVERY_PASSES.set(0);
        node.retry_file_receives();
        assert_eq!(DISCOVERY_PASSES.get(), 2);
        let (after, pending) = files.receive_scan().unwrap();
        assert!(after.is_some() && !pending);
        append(130);
        assert!(files.receive_scan().unwrap().1);
        node.process_file_events_reception(conversation, "live");
        let (end, pending) = files.receive_scan().unwrap();
        assert!(end > after && !pending);
        node.storage
            .database()
            .transaction(|c| {
                c.execute("UPDATE file_receive_scan SET after_commit=?1", [after])?;
                Ok(())
            })
            .unwrap();
        assert!(files.receive_scan().unwrap().1);
        node.retry_file_receives();
        assert_eq!(files.receive_scan().unwrap(), (end, false));
        node.storage
            .database()
            .transaction(|c| {
                c.execute("DELETE FROM file_receive_scan", [])?;
                Ok(())
            })
            .unwrap();
        assert!(node.discover_file_receives().is_err());
    }

    #[tokio::test]
    async fn successive_small_attachments_advance_and_resume_yielded_bulk() {
        use super::TcpListener;
        use crate::file::{CHUNK_SIZE, FileKind};
        use crate::node::{Node, test_support::node_with_files};
        use std::time::Duration;

        let profiles = tempfile::tempdir().unwrap();
        let bulk_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let other_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let small_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let bulk_identity = DeviceIdentity::generate();
        let other_identity = DeviceIdentity::generate();
        let small_identity = DeviceIdentity::generate();
        let receiver_identity = DeviceIdentity::generate();
        let bulk_account = Account::generate();
        let other_account = Account::generate();
        let small_account = Account::generate();
        let receiver_account = Account::generate();
        let bulk_proof = Announce::new_with_account(
            &bulk_identity,
            &bulk_account,
            "Bulk",
            bulk_listener.local_addr().unwrap().port(),
        );
        let other_proof = Announce::new_with_account(
            &other_identity,
            &other_account,
            "Other bulk",
            other_listener.local_addr().unwrap().port(),
        );
        let small_proof = Announce::new_with_account(
            &small_identity,
            &small_account,
            "Small",
            small_listener.local_addr().unwrap().port(),
        );
        let receiver_proof =
            Announce::new_with_account(&receiver_identity, &receiver_account, "Receiver", 9);
        for name in ["bulk", "other", "small", "receiver"] {
            std::fs::create_dir(profiles.path().join(name)).unwrap();
        }
        let (bulk, _, _) = node_with_files(
            &profiles.path().join("bulk"),
            bulk_identity,
            bulk_account,
            &receiver_proof,
        );
        let (other_bulk, _, _) = node_with_files(
            &profiles.path().join("other"),
            other_identity,
            other_account,
            &receiver_proof,
        );
        let (small, _, _) = node_with_files(
            &profiles.path().join("small"),
            small_identity,
            small_account,
            &receiver_proof,
        );
        let (receiver, _, _) = node_with_files(
            &profiles.path().join("receiver"),
            receiver_identity,
            receiver_account,
            &bulk_proof,
        );
        for proof in [&small_proof, &other_proof] {
            receiver.roster.lock().unwrap().update(
                proof,
                "127.0.0.1".parse().unwrap(),
                &receiver.user_id(),
            );
        }
        receiver.cached_peer_snapshot_async().await.unwrap();
        receiver.set_post_office_enabled(false);
        receiver.set_attachment_global_auto(true).unwrap();

        async fn prepare_offer(
            sender: &std::sync::Arc<Node>,
            receiver: &Node,
            path: &std::path::Path,
            bytes: &[u8],
        ) -> (crate::eventlog::ConversationId, crate::eventlog::Event) {
            std::fs::write(path, bytes).unwrap();
            let (id, file) = sender
                .enqueue_file_to_account(&receiver.account_id(), path, FileKind::File)
                .await
                .unwrap();
            let offer = sender
                .delivery
                .lock()
                .unwrap()
                .message(id)
                .unwrap()
                .destinations[0]
                .event
                .clone();
            (file, offer)
        }

        fn admit_offer(
            receiver: &Node,
            (file, offer): (crate::eventlog::ConversationId, crate::eventlog::Event),
        ) -> crate::eventlog::ConversationId {
            receiver
                .log
                .lock()
                .unwrap()
                .append_durable(offer.clone())
                .unwrap();
            receiver.process_file_events(offer.conversation_id);
            assert!(
                receiver.file_progress(file).unwrap().is_some(),
                "fixture received its signed manifest"
            );
            assert!(receiver.files.lock().unwrap().pending_for_test(file));
            file
        }

        let bulk_bytes = vec![0x95; 16 * CHUNK_SIZE];
        let first = prepare_offer(
            &bulk,
            &receiver,
            &profiles.path().join("first"),
            &bulk_bytes,
        )
        .await;
        let second = prepare_offer(
            &other_bulk,
            &receiver,
            &profiles.path().join("second"),
            &bulk_bytes,
        )
        .await;
        let first = admit_offer(&receiver, first);
        let second = admit_offer(&receiver, second);
        let wanted = b"latency-sensitive attachment";
        let small_offer = prepare_offer(
            &small,
            &receiver,
            &profiles.path().join("small-input"),
            wanted,
        )
        .await;
        let second_small_bytes = b"second latency-sensitive attachment";
        let second_small_offer = prepare_offer(
            &small,
            &receiver,
            &profiles.path().join("small-second"),
            second_small_bytes,
        )
        .await;
        let mut burst = Vec::new();
        for index in 0..8 {
            burst.push(
                prepare_offer(
                    &bulk,
                    &receiver,
                    &profiles.path().join(format!("bulk-{index}")),
                    &bulk_bytes,
                )
                .await,
            );
        }
        let remote = small.clone();
        let small_server = tokio::spawn(remote.run_accept_loop(small_listener));
        let running = receiver.clone();
        let pull = tokio::spawn(async move { running.pull_pending_files_in_runtime().await });
        let result = tokio::time::timeout(Duration::from_secs(12), async {
            // Both bulk turns must reach their source before the small offer
            // arrives. Keep the surviving turn blocked until the other resumes.
            let (stalled_first, _) = bulk_listener.accept().await.unwrap();
            let (stalled_second, _) = other_listener.accept().await.unwrap();
            let mut changes = receiver.subscribe_file_changes();
            // Install the entire burst without yielding to the scheduler so
            // the demand watch can coalesce both small offers into one page.
            let file = admit_offer(&receiver, small_offer);
            let second_small = admit_offer(&receiver, second_small_offer);
            for offer in burst {
                admit_offer(&receiver, offer);
            }
            while !receiver.file_ready_to_save(file).unwrap() {
                changes.changed().await.unwrap();
            }
            assert!(!pull.is_finished());
            assert!(!receiver.file_ready_to_save(first).unwrap());
            assert!(!receiver.file_ready_to_save(second).unwrap());
            let exported = profiles.path().join("saved");
            receiver.save_file(file, &exported).unwrap();
            assert_eq!(std::fs::read(exported).unwrap(), wanted);
            let resumed = tokio::time::timeout(Duration::from_secs(2), async {
                tokio::select! {
                    socket = bulk_listener.accept() => socket,
                    socket = other_listener.accept() => socket,
                }
            })
            .await
            .expect("the yielded bulk job must reuse the free slot in this pass")
            .unwrap();
            tokio::time::timeout(Duration::from_secs(6), async {
                while !receiver.file_ready_to_save(second_small).unwrap() {
                    changes.changed().await.unwrap();
                }
            })
            .await
            .expect("the next small file must advance during the same bulk pass");
            let exported = profiles.path().join("saved-second");
            receiver.save_file(second_small, &exported).unwrap();
            assert_eq!(std::fs::read(exported).unwrap(), second_small_bytes);
            assert!(!pull.is_finished());
            drop((stalled_first, stalled_second, resumed));
        })
        .await;
        pull.abort();
        let _ = pull.await;
        small_server.abort();
        let _ = small_server.await;
        result.expect("a small attachment must complete while a bulk route remains stalled");
    }

    #[tokio::test]
    async fn encrypted_original_push_commits_a_page_in_one_transaction() {
        use crate::file::{CHUNK_SIZE, FileKind};
        use crate::node::{session::linear_file, test_support::node_with_files};
        use crate::transport::SecureChannel;

        let source = tempfile::tempdir().unwrap();
        let target = tempfile::tempdir().unwrap();
        let alice = DeviceIdentity::generate();
        let bob = DeviceIdentity::generate();
        let alice_account = Account::generate();
        let bob_account = Account::generate();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let ap = Announce::new_with_account(&alice, &alice_account, "Alice", 9);
        let bp = Announce::new_with_account(&bob, &bob_account, "Bob", address.port());
        let (a, _, _) = node_with_files(source.path(), alice, alice_account, &bp);
        let (b, _, _) = node_with_files(target.path(), bob, bob_account, &ap);
        b.set_attachment_global_auto(true).unwrap();
        let path = source.path().join("source.bin");
        let payload = vec![0x53; 4 * CHUNK_SIZE];
        std::fs::write(&path, &payload).unwrap();
        let (id, file) = a
            .enqueue_file_to_account(&b.account_id(), &path, FileKind::File)
            .await
            .unwrap();
        let offer = a.delivery.lock().unwrap().message(id).unwrap().destinations[0]
            .event
            .clone();
        b.log.lock().unwrap().append_durable(offer.clone()).unwrap();
        b.process_file_events(offer.conversation_id);
        let tail = a
            .log
            .lock()
            .unwrap()
            .count_and_last_id(&file)
            .unwrap()
            .1
            .unwrap();
        let commits = b.storage.database().successful_write_commits();
        let receiver = async {
            let (stream, _) = listener.accept().await.unwrap();
            let mut channel = SecureChannel::accept(stream, &b.identity).await.unwrap();
            let store = b.serve_sync_store(channel.peer_identity());
            let request = channel.recv().await.unwrap();
            assert!(
                linear_file::serve(&mut channel, &store, &request)
                    .await
                    .unwrap()
                    .is_some()
            );
        };
        let sender = async {
            let socket = tokio::net::TcpStream::connect(address).await.unwrap();
            let public = b.identity.public();
            let mut channel = SecureChannel::connect(socket, &a.identity, Some(&public))
                .await
                .unwrap();
            let store = a.sync_store(channel.peer_identity());
            assert_eq!(
                linear_file::request(&mut channel, &store, file, Some(tail))
                    .await
                    .unwrap(),
                Some(true)
            );
        };
        tokio::join!(sender, receiver);
        assert_eq!(b.file_progress(file).unwrap().unwrap().done, 4);
        // A new pack reserves its name once, then publishes the entire page.
        assert_eq!(b.storage.database().successful_write_commits() - commits, 2);
        let export = target.path().join("export.bin");
        b.save_file(file, &export).unwrap();
        assert_eq!(std::fs::read(export).unwrap(), payload);
    }

    #[tokio::test]
    async fn inline_image_pull_uses_receive_capacity_while_ordinary_dials_are_queued() {
        use crate::node::{session_pool::MAX_DIRECTION_CONNECTIONS, test_support::node_with_files};
        let source = tempfile::tempdir().unwrap();
        let target = tempfile::tempdir().unwrap();
        let alice = DeviceIdentity::generate();
        let bob = DeviceIdentity::generate();
        let alice_account = Account::generate();
        let bob_account = Account::generate();
        let listener = super::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let ap = Announce::new_with_account(
            &alice,
            &alice_account,
            "Alice",
            listener.local_addr().unwrap().port(),
        );
        let bp = Announce::new_with_account(&bob, &bob_account, "Bob", 9);
        let (a, _, _) = node_with_files(source.path(), alice, alice_account, &bp);
        let (b, _, _) = node_with_files(target.path(), bob, bob_account, &ap);
        b.set_post_office_enabled(false);
        b.set_attachment_global_auto(true).unwrap();
        b.cached_peer_snapshot_async().await.unwrap();
        let path = source.path().join("photo.png");
        let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
        bytes.resize(342 * 1024, 0x53);
        std::fs::write(&path, &bytes).unwrap();
        let (id, file) = a
            .enqueue_file_to_account(&b.account_id(), &path, crate::file::FileKind::Media)
            .await
            .unwrap();
        let offer = a.delivery.lock().unwrap().message(id).unwrap().destinations[0]
            .event
            .clone();
        b.log.lock().unwrap().append_durable(offer.clone()).unwrap();
        b.process_file_events(offer.conversation_id);
        assert!(b.files.lock().unwrap().pending_for_test(file));
        assert!(b.read_media_checked(file).unwrap().is_none());
        let server = tokio::spawn(a.run_accept_loop(listener));
        let mut held = (0..MAX_DIRECTION_CONNECTIONS)
            .map(|_| b.sessions.try_outbound().unwrap())
            .collect::<Vec<_>>();
        let mut first = Box::pin(b.sessions.outbound());
        let mut second = Box::pin(b.sessions.outbound());
        assert!(futures_util::poll!(&mut first).is_pending());
        assert!(futures_util::poll!(&mut second).is_pending());
        // Leave the ordinary head unpolled after its permit is assigned.
        // The next free socket must serve the actual encrypted download.
        drop(held.pop().unwrap());
        drop(held.pop().unwrap());
        b.pull_pending_files_direct().await;
        server.abort();
        let _ = server.await;
        let received = b.read_media_checked(file).unwrap().expect("image bytes");
        assert_eq!(received.len(), bytes.len());
        assert!(received == bytes);
        drop(first.await.unwrap());
        drop(second.await.unwrap());
    }

    #[tokio::test]
    async fn download_admission_selects_the_source_once_and_rechecks_after_dial() {
        use crate::node::filebook::indexed::{MANIFEST_BODY_READS, OFFER_PAGE_QUERIES};
        use crate::node::{attachment_consent::AttachmentPeerRole, test_support::node_with_files};
        use crate::storage::database::observations::READ_GUARDS;
        let source = tempfile::tempdir().unwrap();
        let target = tempfile::tempdir().unwrap();
        let alice = DeviceIdentity::generate();
        let bob = DeviceIdentity::generate();
        let alice_account = Account::generate();
        let bob_account = Account::generate();
        let ap = Announce::new_with_account(&alice, &alice_account, "Alice", 9);
        let bp = Announce::new_with_account(&bob, &bob_account, "Bob", 9);
        let (a, _, _) = node_with_files(source.path(), alice, alice_account, &bp);
        let (b, _, _) = node_with_files(target.path(), bob, bob_account, &ap);
        let path = source.path().join("offer.bin");
        std::fs::write(&path, [0x53; 64]).unwrap();
        let (card, file) = a
            .enqueue_file_to_account(&b.account_id(), &path, crate::file::FileKind::File)
            .await
            .unwrap();
        let offer = a
            .delivery
            .lock()
            .unwrap()
            .message(card)
            .unwrap()
            .destinations[0]
            .event
            .clone();
        b.log.lock().unwrap().append_durable(offer.clone()).unwrap();
        b.process_file_events(offer.conversation_id);
        b.set_attachment_global_auto(false).unwrap();
        assert!(b.accepted_download_source(file).unwrap().is_none());
        b.decide_attachment(file, true).unwrap();
        let peer = ap.public();
        let expected = (offer.id, peer.clone());
        assert_eq!(
            b.accepted_download_source(file).unwrap(),
            Some(expected.clone())
        );
        let start = READ_GUARDS.get();
        assert_eq!(
            b.attachment_consent_status(file).unwrap(),
            Some(crate::node::ReceiveDecision::Accepted)
        );
        let one_pass = READ_GUARDS.get() - start;
        let pages = OFFER_PAGE_QUERIES.get();
        let bodies = MANIFEST_BODY_READS.get();
        let commits = b.storage.database().successful_write_commits();
        let start = READ_GUARDS.get();
        assert_eq!(b.accepted_download_source(file).unwrap(), Some(expected));
        let selection = READ_GUARDS.get() - start;
        let start = READ_GUARDS.get();
        assert_eq!(
            b.attachment_peer_role(file, &peer).unwrap(),
            AttachmentPeerRole::Sender(offer.id)
        );
        let after_dial = READ_GUARDS.get() - start;
        assert!(one_pass > 0);
        assert_eq!((selection, after_dial), (one_pass, one_pass));
        assert_eq!(OFFER_PAGE_QUERIES.get() - pages, 2);
        assert_eq!(MANIFEST_BODY_READS.get() - bodies, 2);
        assert_eq!(b.storage.database().successful_write_commits(), commits);
        // An unrelated wake may still visit the durable ticket. After admission
        // and the slot wait, skip a paced peer without reading the same manifest
        // and retained count again to check space for a transfer we won't start.
        let book = b.files.lock().unwrap().clone();
        let work = book.claim_downloads().unwrap().pop().unwrap();
        assert_eq!(work.file, file);
        let epoch = super::RepairEpoch {
            demand: b.file_download_demand.borrow().generation,
            network: *b.network_changes.borrow(),
        };
        let input = super::RepairInput {
            epoch,
            author: super::Author::from_ed25519(peer.ed25519_pub),
            retained: 0,
            cached_media: false,
        };
        let now = std::time::Instant::now();
        let (mut peers, _) = b.file_recovery_page(file, 0, Some(&peer)).unwrap();
        let turn = b
            .select_file_repairs(work, input, &mut peers, now)
            .pop()
            .unwrap();
        b.file_source_retries.lock().unwrap().settled(
            turn.key,
            turn.source,
            std::time::Duration::from_secs(60),
            now,
        );
        let job = super::DownloadJob::new(&book, work);
        let before = MANIFEST_BODY_READS.get();
        let guards = READ_GUARDS.get();
        let coverage = b
            .run_download_job(&book, job, 0, 32, Some(epoch))
            .await
            .unwrap();
        assert_eq!(coverage, super::FilePullCoverage::AllCandidates);
        assert_eq!(READ_GUARDS.get() - guards, 11, "paced file admission");
        assert_eq!(
            MANIFEST_BODY_READS.get() - before,
            2,
            "one live consent read and one active manifest for progress"
        );
        assert!(book.pending_for_test(file));

        let mut other = peer.clone();
        other.x25519_pub = bp.public().x25519_pub;
        assert_eq!(
            b.attachment_peer_role(file, &other).unwrap(),
            AttachmentPeerRole::Replica
        );
        b.decide_attachment(file, false).unwrap();
        assert_eq!(
            b.attachment_peer_role(file, &peer).unwrap(),
            AttachmentPeerRole::Blocked
        );
        assert!(b.accepted_download_source(file).unwrap().is_none());
    }

    #[tokio::test]
    async fn encrypted_signed_pull_commits_a_window_in_one_transaction() {
        use super::{ChunkRound, TcpListener};
        use crate::eventlog::{Author, sync::network::NetworkSyncStore};
        use crate::file::{CHUNK_SIZE, FileKind};
        use crate::node::{session, test_support::node_with_files};

        let source = tempfile::tempdir().unwrap();
        let target = tempfile::tempdir().unwrap();
        let alice = DeviceIdentity::generate();
        let bob = DeviceIdentity::generate();
        let alice_account = Account::generate();
        let bob_account = Account::generate();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let ap = Announce::new_with_account(&alice, &alice_account, "Alice", address.port());
        let bp = Announce::new_with_account(&bob, &bob_account, "Bob", 9);
        let (a, _, _) = node_with_files(source.path(), alice, alice_account, &bp);
        let (b, _, _) = node_with_files(target.path(), bob, bob_account, &ap);
        b.set_attachment_global_auto(true).unwrap();
        let path = source.path().join("source.bin");
        let payload = vec![0x53; 70 * CHUNK_SIZE];
        std::fs::write(&path, &payload).unwrap();
        let (id, file) = a
            .enqueue_file_to_account(&b.account_id(), &path, FileKind::File)
            .await
            .unwrap();
        let offer = a.delivery.lock().unwrap().message(id).unwrap().destinations[0]
            .event
            .clone();
        b.log.lock().unwrap().append_durable(offer.clone()).unwrap();
        b.process_file_events(offer.conversation_id);
        let author = Author::from_ed25519(ap.public().ed25519_pub);
        let server = tokio::spawn(a.run_accept_loop(listener));
        let mut channel = b.privacy_sync_dial(address, &ap.public()).await.unwrap();
        let store = b.sync_store(channel.peer_identity());
        let first = session::request_signed_chunk(&mut channel, file, author, 0)
            .await
            .unwrap()
            .unwrap();
        store.lock().unwrap().ingest(first).unwrap();
        let database = b.storage.database();
        database
            .transaction(|connection| {
                connection.execute_batch(
                    "CREATE TEMP TRIGGER reject_third_chunk BEFORE INSERT ON retained_events
                 WHEN NEW.seq=x'0000000000000003'
                 BEGIN SELECT RAISE(ABORT,'injected chunk index failure'); END;",
                )?;
                Ok(())
            })
            .unwrap();
        let failed = b
            .try_pull_signed_file_chunk(
                &mut channel,
                &store,
                file,
                author,
                (1, &ChunkRound::default()),
                crate::eventlog::repository::STAGING_BATCH as u32,
            )
            .await
            .unwrap_err();
        assert!(
            matches!(
                &failed,
                session::SessionError::Store(crate::eventlog::LogError::Database(error))
                    if matches!(error.downcast_ref::<rusqlite::Error>(),
                        Some(rusqlite::Error::SqliteFailure(error, _))
                            if error.extended_code == rusqlite::ffi::SQLITE_CONSTRAINT_TRIGGER)
            ),
            "expected the injected SQL trigger failure: {failed:?}"
        );
        assert_eq!(b.file_progress(file).unwrap().unwrap().done, 1);
        database
            .transaction(|connection| {
                connection.execute_batch("DROP TRIGGER reject_third_chunk")?;
                Ok(())
            })
            .unwrap();
        let commits = b.storage.database().successful_write_commits();
        assert_eq!(
            b.try_pull_signed_file_chunk(
                &mut channel,
                &store,
                file,
                author,
                (2, &ChunkRound::default()),
                crate::eventlog::repository::STAGING_BATCH as u32,
            )
            .await
            .unwrap(),
            super::SignedPull::Advanced
        );
        assert_eq!(b.file_progress(file).unwrap().unwrap().done, 9);
        assert_eq!(b.storage.database().successful_write_commits() - commits, 1);
        assert_eq!(
            b.pull_signed_file_turn(
                &mut channel,
                &store,
                file,
                author,
                (1, &ChunkRound::default()),
            )
            .await
            .unwrap(),
            super::SignedPull::Advanced
        );
        assert_eq!(
            b.file_progress(file).unwrap().unwrap().done,
            70,
            "one admitted connection must drain multiple independently durable request windows"
        );
        // A queued pass can observe completion after admission. Check the
        // manifest once even when no request remains to send.
        let bodies = crate::node::filebook::indexed::MANIFEST_BODY_READS.get();
        assert_eq!(
            b.pull_signed_file_turn(
                &mut channel,
                &store,
                file,
                author,
                (1, &ChunkRound::default()),
            )
            .await
            .unwrap(),
            super::SignedPull::Unchanged
        );
        assert_eq!(
            crate::node::filebook::indexed::MANIFEST_BODY_READS.get() - bodies,
            1,
            "a completed signed turn needs one live manifest"
        );
        let export = target.path().join("export.bin");
        b.save_file(file, &export).unwrap();
        assert_eq!(std::fs::read(export).unwrap(), payload);
        server.abort();
    }

    #[tokio::test]
    async fn attachment_recovery_scans_file_scopes_once_for_multiple_peers() {
        use crate::node::filebook::{indexed::OFFER_PAGE_QUERIES, scopes::SCOPE_PAGE_QUERIES};
        use crate::storage::database::observations::READ_GUARDS;
        let source = tempfile::tempdir().unwrap();
        let target = tempfile::tempdir().unwrap();
        let alice = DeviceIdentity::generate();
        let bob = DeviceIdentity::generate();
        let aa = Account::generate();
        let bob_account = Account::generate();
        let ap = Announce::new_with_account(&alice, &aa, "Alice", 9);
        let bp = Announce::new_with_account(&bob, &bob_account, "Bob", 9);
        let (a, _, _) = super::super::test_support::node_with_files(source.path(), alice, aa, &bp);
        let (b, _, _) =
            super::super::test_support::node_with_files(target.path(), bob, bob_account, &ap);
        for _ in 0..4 {
            let unrelated = Announce::new_with_account(
                &DeviceIdentity::generate(),
                &Account::generate(),
                "Unrelated",
                9,
            );
            b.roster
                .lock()
                .unwrap()
                .update(&unrelated, "127.0.0.1".parse().unwrap(), &b.user_id());
        }
        let path = source.path().join("source.bin");
        std::fs::write(&path, b"source-aware recovery query count").unwrap();
        let (id, file) = a
            .enqueue_file_to_account(&b.account_id(), &path, crate::file::FileKind::File)
            .await
            .unwrap();
        let event = a.delivery.lock().unwrap().message(id).unwrap().destinations[0]
            .event
            .clone();
        b.log.lock().unwrap().append_durable(event.clone()).unwrap();
        // The ordinary DM and the as-yet unbound file both have an empty
        // offer page. Only a later traversal can observe a newly bound file.
        OFFER_PAGE_QUERIES.set(0);
        SCOPE_PAGE_QUERIES.set(0);
        let before = READ_GUARDS.get();
        for conversation in [event.conversation_id, file] {
            assert!(b.manifest_scopes(conversation).next().is_none());
        }
        assert_eq!(OFFER_PAGE_QUERIES.get(), 2);
        assert_eq!(SCOPE_PAGE_QUERIES.get(), 0);
        assert_eq!(READ_GUARDS.get() - before, 2);
        b.process_file_events(event.conversation_id);
        assert!(
            b.routing_peers()
                .iter()
                .filter(|peer| !peer.post_office && peer.public != b.identity.public())
                .count()
                >= 5
        );
        OFFER_PAGE_QUERIES.with(|count| count.set(0));
        SCOPE_PAGE_QUERIES.with(|count| count.set(0));
        let writes = b.storage.database().successful_write_commits();
        let reads = READ_GUARDS.get();
        let sources = b.file_recovery_sources(file, 0, None).unwrap();
        assert_eq!(
            READ_GUARDS.get() - reads,
            2,
            "the offer and sent pages must also cover all author checks"
        );
        assert_eq!(sources.len(), 1);
        assert_eq!(sources[0].public, ap.public());
        assert_eq!(
            OFFER_PAGE_QUERIES.with(|count| count.get()),
            1,
            "one call must traverse the real offer page once, independent of routing peers"
        );
        assert_eq!(
            SCOPE_PAGE_QUERIES.with(|count| count.get()),
            1,
            "one call must traverse the real sent-scope page once, independent of routing peers"
        );
        assert_eq!(b.storage.database().successful_write_commits(), writes);
        // Exercise actual fallible page reads, then restore the same owner.
        // A missing scope table is not evidence that direct fallback is safe.
        for table in ["file_book_offers", "sent_file_scopes"] {
            b.storage
                .database()
                .transaction(|c| {
                    c.execute_batch(&format!(
                        "ALTER TABLE {table} RENAME TO recovery_unavailable"
                    ))?;
                    Ok(())
                })
                .unwrap();
            let failed = b.file_recovery_sources(file, 0, None);
            b.storage
                .database()
                .transaction(|c| {
                    c.execute_batch(&format!(
                        "ALTER TABLE recovery_unavailable RENAME TO {table}"
                    ))?;
                    Ok(())
                })
                .unwrap();
            assert!(failed.is_err(), "{table} read failure must propagate");
            let restored = b.file_recovery_sources(file, 0, None).unwrap();
            assert_eq!(restored.len(), 1);
            assert_eq!(restored[0].public, ap.public());
        }
        // Even with the same roster, withdrawal must take effect on the next pass.
        b.storage
            .database()
            .transaction(|c| {
                assert_eq!(
                    c.execute(
                        "DELETE FROM file_book_offers WHERE file=?1",
                        [file.as_bytes().as_slice()]
                    )?,
                    1
                );
                Ok(())
            })
            .unwrap();
        let reads = READ_GUARDS.get();
        assert!(b.file_recovery_sources(file, 0, None).unwrap().is_empty());
        assert_eq!(READ_GUARDS.get() - reads, 1);
    }

    #[tokio::test]
    async fn attachment_recovery_keeps_current_members_replica_policy_and_rotation() {
        use crate::eventlog::{Author, Event, EventKind};
        let target = tempfile::tempdir().unwrap();
        let identities: Vec<_> = (0..5).map(|_| DeviceIdentity::generate()).collect();
        let accounts: Vec<_> = (0..5).map(|_| Account::generate()).collect();
        let announcements: Vec<_> = identities
            .iter()
            .zip(&accounts)
            .map(|(id, account)| Announce::new_with_account(id, account, "Member", 9))
            .collect();
        let (node, _, _) = super::super::test_support::node_with_files(
            target.path(),
            DeviceIdentity::generate(),
            Account::generate(),
            &announcements[0],
        );
        for announce in &announcements[1..] {
            node.roster.lock().unwrap().update(
                announce,
                "127.0.0.1".parse().unwrap(),
                &node.user_id(),
            );
        }
        let group = node
            .create_channel(
                "Recovery sources",
                identities.iter().map(DeviceIdentity::public).collect(),
            )
            .await
            .unwrap();
        let path = target.path().join("group-source.bin");
        std::fs::write(&path, b"group recovery selection").unwrap();
        let file = node
            .send_file_channel(group, &path, crate::file::FileKind::File)
            .await
            .unwrap();
        let mut expected: Vec<_> = identities.iter().map(DeviceIdentity::public).collect();
        expected.sort_unstable_by_key(|peer| peer.user_id());
        let key = node.identity.public().ed25519_pub;
        let group_offset = usize::from(u16::from_be_bytes([key[0], key[1]]));
        let expected_three = |all: &[crate::identity::device::PublicIdentity], cursor: usize| {
            let mut order = all.to_vec();
            if !order.is_empty() {
                let offset = cursor.wrapping_add(group_offset) % order.len();
                order.rotate_left(offset);
            }
            order.truncate(3);
            order
        };
        for cursor in [0, 2, 7] {
            let actual: Vec<_> = node
                .file_recovery_sources(file, cursor, None)
                .unwrap()
                .into_iter()
                .map(|peer| peer.public)
                .collect();
            assert_eq!(actual, expected_three(&expected, cursor));
            let original = &expected[4];
            let (candidates, coverage) = node
                .file_recovery_page(file, cursor, Some(original))
                .unwrap();
            assert_eq!(coverage, super::FilePullCoverage::Partial);
            assert!(
                candidates
                    .iter()
                    .take(2)
                    .any(|peer| &peer.public == original)
            );
        }
        // Publish an actual member-signed replica opt-out and install it through
        // the canonical metadata owner before asking for recovery sources again.
        let history = node.log.lock().unwrap().events(&group).unwrap();
        let parent = history.last().unwrap();
        let peer = &identities[0];
        let sequence = node
            .log
            .lock()
            .unwrap()
            .next_sequence(&group, &Author::from_ed25519(peer.public().ed25519_pub))
            .unwrap();
        let disabled = Event::new(
            peer,
            group,
            sequence,
            vec![parent.id],
            parent.lamport + 1,
            0,
            EventKind::ChannelReplica,
            vec![0],
        );
        node.log.lock().unwrap().append_durable(disabled).unwrap();
        node.await_channel_metadata(group).await.unwrap();
        assert!(
            !node
                .channels
                .lock()
                .unwrap()
                .replica_enabled(group, &peer.user_id())
        );
        expected.retain(|public| public != &peer.public());
        let actual: Vec<_> = node
            .file_recovery_sources(file, 0, None)
            .unwrap()
            .into_iter()
            .map(|peer| peer.public)
            .collect();
        assert_eq!(actual, expected_three(&expected, 0));
        node.remove_channel_member(group, &identities[1].user_id())
            .await
            .unwrap();
        expected.retain(|public| public != &identities[1].public());
        let (candidates, coverage) = node.file_recovery_page(file, 0, None).unwrap();
        assert_eq!(coverage, super::FilePullCoverage::AllCandidates);
        let actual: Vec<_> = candidates.into_iter().map(|peer| peer.public).collect();
        assert_eq!(actual, expected_three(&expected, 0));
    }

    #[tokio::test]
    async fn attachment_recovery_excludes_unrelated_roster_peers() {
        let source = tempfile::tempdir().unwrap();
        let target = tempfile::tempdir().unwrap();
        let alice = DeviceIdentity::generate();
        let bob = DeviceIdentity::generate();
        let aa = Account::generate();
        let bob_account = Account::generate();
        let ap = Announce::new_with_account(&alice, &aa, "Alice", 9);
        let bp = Announce::new_with_account(&bob, &bob_account, "Bob", 9);
        let (a, _, _) = super::super::test_support::node_with_files(source.path(), alice, aa, &bp);
        let (b, _, _) =
            super::super::test_support::node_with_files(target.path(), bob, bob_account, &ap);
        let unrelated = Announce::new_with_account(
            &DeviceIdentity::generate(),
            &Account::generate(),
            "Unrelated",
            9,
        );
        b.roster
            .lock()
            .unwrap()
            .update(&unrelated, "127.0.0.1".parse().unwrap(), &b.user_id());
        let path = source.path().join("source.bin");
        std::fs::write(&path, b"source aware recovery").unwrap();
        let (id, file) = a
            .enqueue_file_to_account(&b.account_id(), &path, crate::file::FileKind::File)
            .await
            .unwrap();
        let event = a.delivery.lock().unwrap().message(id).unwrap().destinations[0]
            .event
            .clone();
        b.log.lock().unwrap().append_durable(event.clone()).unwrap();
        b.process_file_events(event.conversation_id);
        let sources = b.file_recovery_sources(file, 0, None).unwrap();
        assert_eq!(sources.len(), 1);
        assert_eq!(sources[0].public, ap.public());
    }
}

#[cfg(test)]
mod inbound_idle_capacity_tests {
    use super::*;
    use crate::node::session_pool::{INBOUND_CAPACITY, MAX_TCP_CONNECTIONS};
    use crate::{
        discovery::Announce,
        identity::{account::Account, device::DeviceIdentity},
        node::{AccountDocumentKey, account_devices::AccountDevice},
    };

    #[tokio::test]
    async fn cancelled_timed_out_and_external_drop_owners_retain_capacity_until_reception_drains() {
        use crate::eventlog::sync::network::NetworkSyncStore;
        use futures_util::FutureExt;
        struct HeldDelivery {
            release: Option<std::sync::mpsc::Sender<()>>,
            thread: Option<std::thread::JoinHandle<()>>,
        }
        impl HeldDelivery {
            fn release(&mut self) {
                if let Some(release) = self.release.take() {
                    let _ = release.send(());
                }
                if let Some(thread) = self.thread.take() {
                    assert!(thread.join().is_ok());
                }
            }
        }
        impl Drop for HeldDelivery {
            fn drop(&mut self) {
                if let Some(release) = self.release.take() {
                    let _ = release.send(());
                }
                if let Some(thread) = self.thread.take() {
                    let _ = thread.join();
                }
            }
        }
        for (requester, mode) in [false, true]
            .into_iter()
            .flat_map(|requester| [0, 1, 2].map(|mode| (requester, mode)))
        {
            let source_dir = tempfile::tempdir().unwrap();
            let target_dir = tempfile::tempdir().unwrap();
            let source_identity = DeviceIdentity::generate();
            let target_identity = DeviceIdentity::generate();
            let source_account = Account::generate();
            let target_account = Account::generate();
            let source_proof =
                Announce::new_with_account(&source_identity, &source_account, "Source", 9);
            let target_proof =
                Announce::new_with_account(&target_identity, &target_account, "Target", 9);
            let (source, _, _) = super::super::test_support::node_with_files(
                source_dir.path(),
                source_identity,
                source_account,
                &target_proof,
            );
            let (target, mut incoming, _) = super::super::test_support::node_with_files(
                target_dir.path(),
                target_identity,
                target_account,
                &source_proof,
            );
            target.cached_peer_snapshot_async().await.unwrap();
            let id = source
                .enqueue_to_account(&target.account_id(), b"accepted before cancellation", None)
                .await
                .unwrap();
            let event = source
                .delivery
                .lock()
                .unwrap()
                .message(id)
                .unwrap()
                .destinations[0]
                .event
                .clone();
            let wire = event.id;
            let peer = source.identity.public();
            let capacity_slots = Arc::new(Semaphore::new(1));
            let capacity = capacity_slots.clone().acquire_owned().await.unwrap();
            let transport_before = target.sessions.test_capacity_snapshot();
            let (channel, _remote_channel, capacity) = if requester {
                let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
                let address = listener.local_addr().unwrap();
                let (outgoing, incoming_channel) =
                    tokio::time::timeout(Duration::from_secs(3), async {
                        tokio::join!(
                            async {
                                let stream = TcpStream::connect(address).await.unwrap();
                                SecureChannel::connect(stream, &target.identity, Some(&peer))
                                    .await
                                    .unwrap()
                            },
                            async {
                                let (stream, _) = listener.accept().await.unwrap();
                                SecureChannel::accept(stream, &source.identity)
                                    .await
                                    .unwrap()
                            }
                        )
                    })
                    .await
                    .expect("the requester must own a real authenticated TCP channel");
                let mut outgoing = outgoing;
                // Retain both real Node pool permits and the one-slot pressure
                // witness on the channel, exactly as a production requester does.
                let mut permits = target.sessions.try_outbound().unwrap();
                permits.push(capacity);
                outgoing.retain_connection_permits(permits);
                (Some(outgoing), Some(incoming_channel), None)
            } else {
                (None, None, Some(Arc::new(capacity)))
            };
            let (release, released) = std::sync::mpsc::channel();
            let (locked, holding) = tokio::sync::oneshot::channel();
            let held_target = target.clone();
            let mut gate = HeldDelivery {
                release: Some(release),
                thread: Some(std::thread::spawn(move || {
                    let _delivery = held_target.delivery.lock().unwrap();
                    locked.send(()).unwrap();
                    let _ = released.recv();
                })),
            };
            tokio::time::timeout(Duration::from_secs(3), holding)
                .await
                .unwrap()
                .unwrap();
            let receiving = target.clone();
            let (accepted, ready) = tokio::sync::oneshot::channel();
            let mut task = tokio::spawn(async move {
                let operation = async {
                    let channel = channel;
                    let store = if requester {
                        receiving.sync_store(&peer)
                    } else {
                        receiving.serve_sync_store(&peer)
                    };
                    let _owner = if let Some(channel) = channel.as_ref() {
                        receiving
                            .request_reception_scope(&store, channel)
                            .expect("a live requester must admit reception ownership")
                    } else {
                        SyncReceptionScope {
                            node: receiving.clone(),
                            store: &store,
                            permit: Some(receiving.runtime_work.admit().unwrap()),
                            capacity,
                            transport_capacity: Vec::new(),
                            runtime: tokio::runtime::Handle::current(),
                            arrival: super::reception_effects::ArrivalKind::Live,
                        }
                    };
                    NetworkSyncStore::ingest(&mut *store.lock().unwrap(), event).unwrap();
                    accepted.send(()).unwrap();
                    // Exercise the actual adapter/admission owner at a suspended
                    // protocol boundary; no fake ciphertext or reception callback.
                    std::future::pending::<()>().await;
                };
                if mode == 0 {
                    operation.await;
                } else if mode == 2 {
                    let mut operation = Box::pin(operation);
                    std::future::poll_fn(|context| {
                        assert!(
                            std::future::Future::poll(operation.as_mut(), context).is_pending()
                        );
                        std::task::Poll::Ready(())
                    })
                    .await;
                    std::thread::scope(|scope| {
                        scope.spawn(move || {
                            assert!(tokio::runtime::Handle::try_current().is_err(), "the cancellation drop must actually occur outside Tokio context");
                            drop(operation);
                        }).join().unwrap();
                    });
                } else {
                    assert!(
                        tokio::time::timeout(Duration::from_millis(10), operation)
                            .await
                            .is_err()
                    );
                }
            });
            let outcome = std::panic::AssertUnwindSafe(async {
            tokio::time::timeout(Duration::from_secs(3), ready)
                .await
                .unwrap()
                .unwrap();
            assert!(target.log.lock().unwrap().get(&wire).unwrap().is_some());
            if mode == 0 {
                task.abort();
                assert!((&mut task).await.unwrap_err().is_cancelled());
            } else {
                tokio::time::timeout(Duration::from_secs(3), &mut task)
                    .await
                    .unwrap()
                    .unwrap();
            }
            assert!(
                capacity_slots.clone().try_acquire_owned().is_err(),
                "a cancelled connection must not admit another cleanup while its real reception SQL is blocked"
            );
            if requester {
                let held = target.sessions.test_capacity_snapshot();
                assert_eq!(held.0 + 1, transport_before.0, "accepted requester cleanup must retain real shared TCP capacity");
                assert_eq!(held.2 + 1, transport_before.2, "accepted requester cleanup must retain real outbound TCP capacity");
            }
            let drained = target.runtime_work.drain();
            tokio::pin!(drained);
            assert!(
                tokio::time::timeout(Duration::from_millis(20), &mut drained)
                    .await
                    .is_err(),
                "retirement must remain blocked by actual accepted reception work"
            );
            gate.release();
            tokio::time::timeout(Duration::from_secs(3), &mut drained)
                .await
                .expect("releasing actual SQL work must finish retirement's drain");
            assert_eq!(
                capacity_slots.available_permits(),
                1,
                "connection capacity retires only after actual reception completes"
            );
            if requester {
                let retired = target.sessions.test_capacity_snapshot();
                assert_eq!(retired.0, transport_before.0, "shared TCP capacity retires after reception completes");
                assert_eq!(retired.2, transport_before.2, "outbound TCP capacity retires after reception completes");
            }
            let received = incoming.try_recv().expect("accepted reception must survive its suspended owner disappearing without another query");
            assert_eq!(received.message_id, Some(id));
            assert_eq!(received.text, b"accepted before cancellation");
            assert!(target.received.lock().unwrap().processed(wire).unwrap());
            let receipts = target.delivery.lock().unwrap().retry_receipts(8);
            assert_eq!(receipts.len(), 1);
            assert_eq!(receipts[0].original_event_id, wire);
            assert!(incoming.try_recv().is_err());
            }).catch_unwind().await;
            let cleanup = std::panic::AssertUnwindSafe(async {
                gate.release();
                if !task.is_finished() {
                    task.abort();
                    let _ = (&mut task).await;
                }
                if let Some(retirement) = target.retire_prepared_sync_views() {
                    retirement.await.unwrap();
                }
                target.runtime_work.drain().await;
            })
            .catch_unwind()
            .await;
            if let Err(error) = outcome {
                std::panic::resume_unwind(error);
            }
            if let Err(error) = cleanup {
                std::panic::resume_unwind(error);
            }
        }
    }

    struct Fixture {
        _dir: tempfile::TempDir,
        source: Arc<Node>,
        clients: Vec<Arc<Node>>,
        listener: TcpListener,
        control_key: AccountDocumentKey,
        expected: super::super::AccountDocumentMeta,
    }
    async fn fixture() -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        let account = Account::generate();
        let source_identity = DeviceIdentity::generate();
        let identities: Vec<_> = (0..=INBOUND_CAPACITY)
            .map(|_| DeviceIdentity::generate())
            .collect();
        let first_proof = Announce::new_with_account(&identities[0], &account, "First", 9);
        let source_path = dir.path().join("source");
        std::fs::create_dir_all(&source_path).unwrap();
        let source = super::super::test_support::node_with_files(
            &source_path,
            source_identity,
            Account::from_secret_bytes(account.secret_bytes()),
            &first_proof,
        )
        .0;
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let source_proof =
            Announce::new_with_account(&source.identity, &account, "Source", address.port());
        let clients: Vec<_> = identities
            .into_iter()
            .enumerate()
            .map(|(index, identity)| {
                let path = dir.path().join(format!("client-{index}"));
                std::fs::create_dir_all(&path).unwrap();
                let client = super::super::test_support::node_with_files(
                    &path,
                    identity,
                    Account::from_secret_bytes(account.secret_bytes()),
                    &source_proof,
                )
                .0;
                for (node, peer) in [(&source, &client), (&client, &source)] {
                    node.account_devices
                        .lock()
                        .unwrap()
                        .insert(AccountDevice {
                            public: peer.identity.public(),
                            certificate: account.certify(&peer.identity.public().ed25519_pub),
                        })
                        .unwrap();
                }
                client
            })
            .collect();
        let group = source
            .create_channel("Inbound capacity", vec![])
            .await
            .unwrap();
        source.publish_account_group_access(&mut None);
        let control_key = AccountDocumentKey::GroupControl {
            channel: hex::encode(group.as_bytes()),
            source_device: source.user_id(),
        };
        let expected = source.account_document_meta(&control_key).unwrap();
        Fixture {
            _dir: dir,
            source,
            clients,
            listener,
            control_key,
            expected,
        }
    }

    #[tokio::test]
    async fn saturated_idle_authenticated_inbound_sessions_do_not_block_a_fresh_control_peer() {
        let Fixture {
            _dir,
            source,
            clients,
            listener,
            control_key,
            expected,
        } = fixture().await;
        let serving = source.clone();
        // Exercise the production accept owner without unrelated periodic workers.
        let server = tokio::spawn(async move { serving.accept_connections(listener).await });
        for client in clients.iter().take(INBOUND_CAPACITY) {
            let peer = client.routing_peer(&source.user_id()).unwrap();
            let mut exchange = client
                .begin_account_exchange(
                    &peer,
                    super::super::account_sync_wire::AccountSyncVersion::V2,
                    super::super::account_sync_wire::AccountHistoryFrame::Wake {
                        account_id: source.account_id(),
                        epoch: [1; 16],
                        revision: 1,
                    },
                )
                .await
                .unwrap();
            let ack = exchange.recv().await.unwrap();
            assert!(
                matches!(super::super::account_sync_wire::AccountHistoryFrame::decode_versioned(&ack),
                Some((super::super::account_sync_wire::AccountSyncVersion::V2,
                    super::super::account_sync_wire::AccountHistoryFrame::WakeAck { epoch, revision: 1 })) if epoch == [1; 16])
            );
            assert!(exchange.reusable());
            exchange.recycle(client);
            assert_eq!(
                client.sessions.test_capacity_snapshot().3,
                Some(1),
                "the completed authenticated exchange must be retained idle by its client"
            );
        }
        let before = source.sessions.test_capacity_snapshot();
        assert_eq!(
            before.0,
            MAX_TCP_CONNECTIONS - INBOUND_CAPACITY,
            "completed channels and the accept reservation retain shared accounting"
        );
        assert_eq!(
            before.1, 0,
            "every eligible inbound slot is occupied, including the pending accept"
        );
        assert_eq!(
            before.3,
            Some(0),
            "source has no outbound cached channel to evict"
        );
        let fresh = &clients[INBOUND_CAPACITY];
        let peer = fresh.routing_peer(&source.user_id()).unwrap();
        let mut cursor = super::super::account_documents::sync::DocumentSyncCursor::control();
        let result = tokio::time::timeout(
            Duration::from_secs(8),
            fresh.pull_account_documents_page(&peer, &mut cursor),
        )
        .await;
        // Release every owned connection before reporting a progress failure.
        source.runtime_work.close();
        server.abort();
        let _ = server.await;
        for client in &clients {
            client.sessions.clear();
        }
        tokio::time::timeout(Duration::from_secs(5), source.runtime_work.drain())
            .await
            .unwrap();
        assert!(
            matches!(result, Ok(Ok(()))),
            "a fresh authenticated Control exchange must not wait for remote idle expiry; initial_capacity={before:?} completed={}",
            result.is_ok()
        );
        assert_eq!(fresh.account_document_meta(&control_key), Some(expected));
        assert!(
            fresh
                .group_operation_versions
                .lock()
                .unwrap()
                .get(&source.user_id())
                .is_some_and(|support| support.public == source.identity.public())
        );
    }
    #[tokio::test]
    async fn inbound_capacity_never_retires_an_active_response_and_resumes_after_completion() {
        let Fixture {
            _dir,
            source,
            clients,
            listener,
            control_key,
            expected,
        } = fixture().await;
        let active: std::collections::HashSet<_> = clients
            .iter()
            .take(INBOUND_CAPACITY)
            .map(|node| node.user_id())
            .collect();
        let arrived = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let release = Arc::new(tokio::sync::Semaphore::new(0));
        let seen = arrived.clone();
        let gate = release.clone();
        *source.account_session_test_hook.lock().unwrap() = Some(Arc::new(move |peer, frame| {
            let held = active.contains(&peer.user_id())
                && matches!(
                    frame,
                    super::super::account_sync_wire::AccountHistoryFrame::DocumentsComplete { .. }
                );
            let seen = seen.clone();
            let gate = gate.clone();
            Box::pin(async move {
                if held {
                    seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    gate.acquire().await.unwrap().forget();
                }
            })
        }));
        let serving = source.clone();
        let server = tokio::spawn(async move { serving.accept_connections(listener).await });
        let mut requests = Vec::new();
        for client in clients.iter().take(INBOUND_CAPACITY) {
            let client = Arc::clone(client);
            let peer = client.routing_peer(&source.user_id()).unwrap();
            requests.push(tokio::spawn(async move {
                let mut cursor =
                    super::super::account_documents::sync::DocumentSyncCursor::control();
                client.pull_account_documents_page(&peer, &mut cursor).await
            }));
        }
        tokio::time::timeout(Duration::from_secs(8), async {
            while arrived.load(std::sync::atomic::Ordering::SeqCst) != INBOUND_CAPACITY {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("all admitted responses must reach their terminal write gate");
        let before = source.sessions.test_capacity_snapshot();
        assert_eq!(before.1, 0);
        assert_eq!(before.0, MAX_TCP_CONNECTIONS - INBOUND_CAPACITY);
        let fresh = clients[INBOUND_CAPACITY].clone();
        let peer = fresh.routing_peer(&source.user_id()).unwrap();
        let final_request = tokio::spawn(async move {
            let mut cursor = super::super::account_documents::sync::DocumentSyncCursor::control();
            tokio::time::timeout(
                Duration::from_secs(8),
                fresh.pull_account_documents_page(&peer, &mut cursor),
            )
            .await
        });
        tokio::time::sleep(Duration::from_secs(2)).await;
        let active_preserved =
            requests.iter().all(|request| !request.is_finished()) && !final_request.is_finished();
        release.add_permits(1);
        let fresh_result = final_request.await.unwrap();
        let remaining = requests
            .iter()
            .filter(|request| !request.is_finished())
            .count();
        release.add_permits(INBOUND_CAPACITY - 1);
        let mut completed = Vec::new();
        for request in requests {
            completed.push(request.await.unwrap());
        }
        source.runtime_work.close();
        server.abort();
        let _ = server.await;
        for client in &clients {
            client.sessions.clear();
        }
        tokio::time::timeout(Duration::from_secs(5), source.runtime_work.drain())
            .await
            .unwrap();
        assert!(
            active_preserved,
            "capacity pressure must never cancel a response before its terminal write"
        );
        assert!(
            matches!(fresh_result, Ok(Ok(()))),
            "only a completed idle response may make room for the new Control"
        );
        assert_eq!(
            remaining,
            INBOUND_CAPACITY - 1,
            "all other active responses must remain admitted and untouched"
        );
        assert!(completed.into_iter().all(|result| result.is_ok()));
        assert_eq!(
            clients[INBOUND_CAPACITY].account_document_meta(&control_key),
            Some(expected)
        );
    }
}

#[cfg(test)]
mod custody_notification_tests {
    use super::*;
    use crate::{
        discovery::Announce,
        identity::{account::Account, device::DeviceIdentity},
        node::test_support::node_with_files,
    };
    use futures_util::FutureExt;
    use std::sync::Mutex;

    #[tokio::test]
    async fn published_device_office_lookup_is_targeted_and_rechecks_permission() {
        use crate::node::privacy_routing::FULL_PROOF_READS;
        let root = tempfile::tempdir().unwrap();
        let peers: Vec<_> = (0..8)
            .map(|_| {
                Announce::new_with_account(
                    &DeviceIdentity::generate(),
                    &Account::generate(),
                    "Peer",
                    9,
                )
            })
            .collect();
        let (source, _, _) = node_with_files(
            root.path(),
            DeviceIdentity::generate(),
            Account::generate(),
            &peers[0],
        );
        for proof in &peers[1..] {
            source.roster.lock().unwrap().update(
                proof,
                "127.0.0.1".parse().unwrap(),
                &source.user_id(),
            );
        }
        source.set_post_office_enabled(true);
        source.set_post_office_permissions(true, true);
        let pairs: Vec<_> = peers
            .iter()
            .take(2)
            .map(|p| {
                let recipient = p.public();
                let conv = super::super::conversation::dm_conversation_id(
                    &source.identity.public(),
                    &recipient,
                );
                (recipient, conv)
            })
            .collect();
        FULL_PROOF_READS.with(|reads| reads.set(0));
        for (_, conv) in &pairs {
            source.replicate_to_post_office(*conv).await.unwrap();
        }
        assert_eq!(FULL_PROOF_READS.with(|reads| reads.replace(0)), 2);
        for (peer, conv) in &pairs {
            assert_eq!(
                source.published_office_targets(peer, *conv),
                vec![peer.clone()]
            );
            source
                .replicate_published_device_to_office(peer, *conv)
                .await
                .unwrap();
        }
        assert_eq!(FULL_PROOF_READS.with(|reads| reads.get()), 0);
        assert!(
            source
                .published_office_targets(&pairs[0].0, pairs[1].1)
                .is_empty()
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let relay = Announce::new_post_office(&DeviceIdentity::generate(), "Office", addr.port());
        source
            .roster
            .lock()
            .unwrap()
            .update(&relay, addr.ip(), &source.user_id());
        source.set_post_office_permissions(false, true);
        for (peer, conv) in pairs {
            assert!(source.published_office_targets(&peer, conv).is_empty());
            assert!(
                !source
                    .replicate_published_device_to_office(&peer, conv)
                    .await
                    .unwrap()
            );
        }
        assert!(listener.accept().now_or_never().is_none());
    }

    #[tokio::test]
    async fn live_channel_relay_failure_does_not_skip_another_recipient() {
        independent_channel_mailboxes(false).await;
    }

    #[tokio::test]
    async fn live_channel_relay_stall_does_not_block_another_recipient() {
        independent_channel_mailboxes(true).await;
    }

    async fn independent_channel_mailboxes(stall: bool) {
        use crate::node::{postbox::serve_relay_connection, transport::secure_accept};
        let dir = tempfile::tempdir().unwrap();
        let first = DeviceIdentity::generate();
        let second = DeviceIdentity::generate();
        let proof = Announce::new_with_account(&first, &Account::generate(), "first", 1);
        let (source, _, _) = node_with_files(
            &dir.path().join("source"),
            DeviceIdentity::generate(),
            Account::generate(),
            &proof,
        );
        source.roster.lock().unwrap().forget(&proof.public());
        let recipients = [first.public(), second.public()];
        let group = source
            .create_channel("independent mailboxes", recipients.to_vec())
            .await
            .unwrap();
        let id = source
            .enqueue_channel_message_reply_expiring_if(
                group,
                b"one message",
                None,
                None,
                |commit| commit(),
            )
            .unwrap();
        let original = source.log.lock().unwrap().get(&id).unwrap().unwrap();
        let identity = DeviceIdentity::generate();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let office = Announce::new_post_office(&identity, "office", address.port());
        source
            .roster
            .lock()
            .unwrap()
            .update(&office, address.ip(), &source.user_id());
        let secret = identity.secret_bytes();
        let relay = Arc::new(Mutex::new(
            crate::postoffice::PostOffice::open(
                &dir.path().join("office"),
                "pw",
                DeviceIdentity::from_secret_bytes(secret.0, secret.1),
            )
            .unwrap(),
        ));
        let wrappers = recipients.each_ref().map(|peer| {
            crate::postoffice::opaque::RelayMailbox::new(&source.identity, peer, &identity.public())
                .unwrap()
                .wrap(&original)
                .unwrap()
                .id
        });
        let serve = async {
            let mut broken = secure_accept(listener.accept().await.unwrap().0, &identity)
                .await
                .unwrap();
            broken.recv().await.unwrap();
            let mut gate = Some(broken);
            if !stall {
                drop(gate.take());
            }
            let healthy = secure_accept(listener.accept().await.unwrap().0, &identity)
                .await
                .unwrap();
            let release = async {
                if let Some(broken) = gate {
                    // Only evidence on the healthy connection may release the stall.
                    while !wrappers.iter().any(|id| relay.lock().unwrap().has(id)) {
                        tokio::time::sleep(Duration::from_millis(5)).await;
                    }
                    drop(broken);
                }
            };
            tokio::join!(serve_relay_connection(healthy, relay.clone()), release);
        };
        tokio::time::timeout(Duration::from_secs(10), async {
            tokio::select! {
                _ = Box::pin(serve) => panic!("the healthy relay connection ended early"),
                _ = Box::pin(source.distribute_channel_message(group, &recipients, id)) => {}
            }
        })
        .await
        .unwrap();
        source.sessions.clear();
        let store = relay.lock().unwrap();
        assert_eq!(
            wrappers.iter().filter(|wrapper| store.has(wrapper)).count(),
            1,
            "closing one authenticated request must leave the other recipient's encrypted message on the office"
        );
    }

    #[tokio::test]
    async fn channel_custody_noop_relay_confirmation_does_not_notify_delivery_status() {
        let dir = tempfile::tempdir().unwrap();
        let recipient = DeviceIdentity::generate();
        let proof =
            Announce::new_with_account(&recipient, &Account::generate(), "offline member", 1);
        let (source, _, _) = node_with_files(
            &dir.path().join("source"),
            DeviceIdentity::generate(),
            Account::generate(),
            &proof,
        );
        let relay_identity = DeviceIdentity::generate();
        let secret = relay_identity.secret_bytes();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let relay_proof = Announce::new_post_office(&relay_identity, "relay", address.port());
        source
            .roster
            .lock()
            .unwrap()
            .update(&relay_proof, address.ip(), &source.user_id());
        let relay = Arc::new(Mutex::new(
            crate::postoffice::PostOffice::open(&dir.path().join("relay"), "pw", relay_identity)
                .unwrap(),
        ));
        let worker = tokio::spawn(super::super::postbox::run_relay_accept_loop(
            DeviceIdentity::from_secret_bytes(secret.0, secret.1),
            listener,
            relay.clone(),
        ));
        let outcome = std::panic::AssertUnwindSafe(async {
            let channel = source
                .create_channel("relay status notification", vec![recipient.public()])
                .await
                .unwrap();
            let event = source
                .enqueue_channel_message_reply_expiring_if(
                    channel,
                    b"retained relay custody",
                    None,
                    None,
                    |commit| commit(),
                )
                .unwrap();
            let first = source.delivery_status_notify.notified();
            tokio::pin!(first);
            first.as_mut().enable();
            assert!(
                source
                    .replicate_to_post_office_targets_confirming(
                        channel,
                        vec![recipient.public()],
                        Some(event)
                    )
                    .await
                    .unwrap()
            );
            assert!(
                first.as_mut().now_or_never().is_some(),
                "first durable relay custody must notify"
            );
            let mailbox = crate::postoffice::opaque::RelayMailbox::new(
                &source.identity,
                &recipient.public(),
                &relay_proof.public(),
            )
            .unwrap();
            let original = source.log.lock().unwrap().get(&event).unwrap().unwrap();
            assert!(
                relay
                    .lock()
                    .unwrap()
                    .has(&mailbox.wrap(&original).unwrap().id),
                "real recipient-encrypted wrapper must be held by the relay"
            );
            let journal_peer = format!("relay:{}", relay_proof.user_id);
            assert!(
                source
                    .channel_custody
                    .lock()
                    .unwrap()
                    .peers(event)
                    .unwrap()
                    .contains(&journal_peer)
            );
            let before = source.channel_custody_observations(channel, event);
            let repeated = source.delivery_status_notify.notified();
            tokio::pin!(repeated);
            repeated.as_mut().enable();
            assert!(
                source
                    .replicate_to_post_office_targets_confirming(
                        channel,
                        vec![recipient.public()],
                        Some(event)
                    )
                    .await
                    .unwrap()
            );
            let unchanged_woke = repeated.as_mut().now_or_never().is_some();
            let after = source.channel_custody_observations(channel, event);
            assert_eq!(
                before
                    .iter()
                    .map(|m| (&m.key, m.revision, m.content_hash))
                    .collect::<Vec<_>>(),
                after
                    .iter()
                    .map(|m| (&m.key, m.revision, m.content_hash))
                    .collect::<Vec<_>>(),
                "the repeated exchange must retain the same published witness"
            );
            // An unchanged document must not suppress repair of a real local
            // custody change after a successfully authenticated held answer.
            source
                .channel_custody
                .lock()
                .unwrap()
                .revoke(event, &journal_peer)
                .unwrap();
            let repair = source.delivery_status_notify.notified();
            tokio::pin!(repair);
            repair.as_mut().enable();
            source
                .replicate_to_post_office_targets_confirming(
                    channel,
                    vec![recipient.public()],
                    Some(event),
                )
                .await
                .unwrap();
            assert!(
                repair.as_mut().now_or_never().is_some(),
                "local custody repair must notify independently of the unchanged document"
            );
            assert!(
                source
                    .channel_custody
                    .lock()
                    .unwrap()
                    .peers(event)
                    .unwrap()
                    .contains(&journal_peer)
            );
            // Real policy rejection still produces no custody publication.
            source.set_post_office_permissions(false, true);
            let denied = source.delivery_status_notify.notified();
            tokio::pin!(denied);
            denied.as_mut().enable();
            assert!(
                !source
                    .replicate_to_post_office_targets_confirming(
                        channel,
                        vec![recipient.public()],
                        Some(event)
                    )
                    .await
                    .unwrap()
            );
            assert!(denied.as_mut().now_or_never().is_none());
            assert!(
                !unchanged_woke,
                "unchanged relay-held confirmation must not wake delivery status"
            );
        })
        .catch_unwind()
        .await;
        source.sessions.clear();
        worker.abort();
        let _ = worker.await;
        // The existing relay accept helper spawns bounded connection workers.
        // Closing pooled sockets must retire their store owners before cleanup,
        // including when an assertion failed before the policy-rejection cut.
        tokio::time::timeout(Duration::from_secs(2), async {
            while Arc::strong_count(&relay) != 1 {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        })
        .await
        .expect("relay connection workers must release their profile");
        source.runtime_work.close();
        source.runtime_work.drain().await;
        if let Err(panic) = outcome {
            std::panic::resume_unwind(panic);
        }
    }
}

#[test]
fn relay_drain_cursor_evicts_only_when_adding_a_new_relay_at_capacity() {
    let mut cursors = std::collections::HashMap::new();
    for i in 0..256 {
        remember_drain_cursor(&mut cursors, &i.to_string(), i);
    }
    assert_eq!(cursors.len(), 256);
    remember_drain_cursor(&mut cursors, "1", 99);
    assert_eq!(cursors.len(), 256);
    assert_eq!(cursors["1"], 99);
    remember_drain_cursor(&mut cursors, "new", 7);
    assert_eq!(cursors.len(), 256);
    assert_eq!(cursors["new"], 7);
}
