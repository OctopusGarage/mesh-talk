//! Bounded, process-local desktop diagnostics. No timer or data-bearing keys.
use std::{
    collections::HashMap,
    fmt,
    hash::{BuildHasher, Hash},
    panic::Location,
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

const INTERVAL: Duration = Duration::from_secs(30);
const LIMIT: usize = 1024;
const SLOW_HOLD: Duration = Duration::from_millis(100);
static COLLECTOR: OnceLock<Collector> = OnceLock::new();

struct Collector {
    detail_windows: Option<&'static AtomicU64>,
    window: Mutex<Window>,
    dropped: AtomicU64,
    emit: fn(Summary),
}

/// Install once from the desktop logger. Other hosts remain disabled.
/// The callback receives only fixed counters and static source sites.
pub fn install(emit: fn(Summary)) {
    install_with_site_budget(emit, None);
}

/// The desktop owns and decrements its optional site-detail budget. Sampling
/// uses that same switch without installing a callback or taking another lock.
pub fn install_with_site_budget(emit: fn(Summary), detail_windows: Option<&'static AtomicU64>) {
    COLLECTOR.get_or_init(|| Collector {
        detail_windows,
        window: Mutex::new(Window::new(Instant::now())),
        dropped: AtomicU64::new(0),
        emit,
    });
}

pub(crate) fn is_installed() -> bool {
    COLLECTOR.get().is_some()
}

#[derive(Clone, Copy, Eq, PartialEq, Hash)]
struct Site {
    file: &'static str,
    line: u32,
}
impl fmt::Display for Site {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Never include an absolute build path or a developer's home directory.
        let mut parts = self.file.rsplit(['/', '\\']);
        let file = match (parts.next(), parts.next()) {
            // Only static labels may disambiguate colliding basenames.
            (Some("network.rs"), Some("privacy_sync")) => "participant_network.rs",
            (Some("indexed.rs"), Some("media_store")) => "media_indexed.rs",
            (Some("indexed.rs"), Some("recall")) => "recall_indexed.rs",
            (Some("indexed.rs"), Some("filebook")) => "filebook_indexed.rs",
            (Some("indexed.rs"), Some("account_profile_data")) => "profile_indexed.rs",
            (Some("indexed.rs"), Some("attachment_consent")) => "consent_indexed.rs",
            (Some("indexed.rs"), Some("file_message_identity")) => "identity_indexed.rs",
            (Some("indexed.rs"), Some("file_consent_store")) => "file_consent_indexed.rs",
            (Some("preparation.rs"), Some("selection")) => "selection_preparation.rs",
            (Some("preparation.rs"), Some("presentation")) => "presentation_preparation.rs",
            (Some("metadata.rs"), Some("repository")) => "event_metadata.rs",
            (Some("metadata.rs"), Some("selection")) => "selection_metadata.rs",
            (Some("metadata.rs"), Some("transcript_repository")) => "transcript_metadata.rs",
            (file, _) => file.unwrap_or(""),
        };
        if file.len() <= 64
            && file.ends_with(".rs")
            && file
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_-.".contains(&b))
        {
            write!(f, "{file}:{}", self.line)
        } else {
            write!(f, "other:{}", self.line)
        }
    }
}

#[derive(Default)]
struct Cost {
    calls: u64,
    rows: u64,
    pages: u64,
    us: u64,
    max_us: u64,
}
impl Cost {
    fn add(&mut self, rows: u64, pages: u64, us: u64) {
        self.calls = self.calls.saturating_add(1);
        self.rows = self.rows.saturating_add(rows);
        self.pages = self.pages.saturating_add(pages);
        self.us = self.us.saturating_add(us);
        self.max_us = self.max_us.max(us);
    }
}
impl fmt::Display for Cost {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "calls={} rows={} pages={} us={} max_us={}",
            self.calls, self.rows, self.pages, self.us, self.max_us
        )
    }
}

// Label the initiating task, never infer it from a shared repository call site.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum DbOwner {
    #[default]
    Other,
    Inbound,
    Mailbox,
    Delivery,
    Recovery,
    Custody,
    Control,
    Target,
    Sweep,
    Retry,
    Maintenance,
    Account,
    Profile,
    FileReceive,
    GroupFile,
    Expiry,
}
const OWNER_NAMES: [&str; DbOwner::Expiry as usize + 1] = [
    "other",
    "inbound",
    "mailbox",
    "delivery",
    "recovery",
    "custody",
    "control",
    "target",
    "sweep",
    "retry",
    "maintenance",
    "account",
    "profile",
    "file_receive",
    "group_file",
    "expiry",
];

tokio::task_local! { static OWNER: DbOwner; }
// Only the synchronous database calls in this request future are classified.
// Spawned work retains normal owner accounting and cannot inherit a stale frame.
tokio::task_local! { static INBOUND_COUNTER: usize; }

#[derive(Clone, Copy)]
pub(crate) enum InboundWork {
    Have,
    Request,
    Chunk,
    ChunkAvailability,
    Probe,
}

impl InboundWork {
    // Resolve under the request task local and retain only the category
    // across send. A different frame or a disabled host has no outcome.
    pub(crate) fn chunk_reply(bitmap: Option<&[bool]>) -> Option<Activity> {
        let counter = INBOUND_COUNTER.try_with(|&counter| counter).ok()?;
        (counter == Activity::InboundChunkMap as usize).then(|| match bitmap {
            None => Activity::ChunkReplyAbsent,
            Some(bits) if bits.contains(&true) => Activity::ChunkReplyAvailable,
            Some(_) => Activity::ChunkReplyEmpty,
        })
    }

    /// Count dispatch once, even if its handler yields or does no database work.
    /// The task-local activity still counts each guard with its original owner.
    pub(crate) fn scope<F: std::future::Future>(
        self,
        operation: F,
    ) -> impl std::future::Future<Output = F::Output> {
        self.scope_with(operation, activity)
    }

    fn scope_with<F: std::future::Future>(
        self,
        operation: F,
        record_frame: impl FnOnce(Activity),
    ) -> impl std::future::Future<Output = F::Output> {
        use Activity::*;
        let (frame, guard) = match self {
            Self::Have => (FramesHave, InboundHave),
            Self::Request => (FramesRequest, InboundRequest),
            Self::Chunk => (FramesChunkGet, InboundChunkGet),
            Self::ChunkAvailability => (FramesChunkMap, InboundChunkMap),
            Self::Probe => (FramesProbe, InboundProbe),
        };
        record_frame(frame);
        INBOUND_COUNTER.scope(guard as usize, operation)
    }
}

impl DbOwner {
    pub(crate) fn current() -> Self {
        OWNER.try_with(|owner| *owner).unwrap_or_default()
    }

    pub(crate) fn scope<F: std::future::Future>(
        self,
        future: F,
    ) -> impl std::future::Future<Output = F::Output> {
        OWNER.scope(self, future)
    }

    pub(crate) fn run<T>(self, work: impl FnOnce() -> T) -> T {
        OWNER.sync_scope(self, work)
    }
}

#[derive(Default)]
struct OwnerCost {
    cost: Cost,
    wait_us: u64,
    wait_max_us: u64,
}

#[derive(Default)]
struct SiteCost {
    misses: u64,
    source_changes: u32,
    cost: Cost,
    calls: [u32; OWNER_NAMES.len()],
}

// One correlated sample per window. Never combine maxima from different calls.
struct SlowHold {
    site: Site,
    owner: DbOwner,
    wait_us: u64,
    held_us: u64,
    thread_cpu_us: Option<u64>,
    cache: Option<(u64, u64)>,
    commit_us: Option<u64>,
    release_us: u64,
}

/// A completed bounded lookup, reported only in opt-in site windows.
#[derive(Default)]
pub(crate) struct WrapperLookup {
    pub queried: bool,
    pub invalidated: bool,
}

#[derive(Default)]
struct WrapperPages {
    pages: u64,
    sql: u64,
    invalidated: u64,
    deferred: u64,
}

impl WrapperPages {
    fn record(&mut self, lookup: WrapperLookup, deferred: bool) {
        self.pages = self.pages.saturating_add(1);
        self.sql = self.sql.saturating_add(u64::from(lookup.queried));
        self.invalidated = self
            .invalidated
            .saturating_add(u64::from(lookup.invalidated));
        self.deferred = self.deferred.saturating_add(u64::from(deferred));
    }
}

fn detail_collector() -> Option<&'static Collector> {
    COLLECTOR.get().filter(|collector| {
        collector
            .detail_windows
            .is_some_and(|n| n.load(Ordering::Relaxed) != 0)
    })
}

pub(crate) fn wrapper_page(semantic: bool, lookup: WrapperLookup, deferred: bool) {
    if let Some(collector) = detail_collector() {
        collector.update(|window| {
            window.pager.wrappers[usize::from(semantic)].record(lookup, deferred);
        });
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum GroupPageReason {
    Overflow,
    First,
    Files,
    Policy,
    Sharing,
    Authority,
    Transcript,
    Repair,
    Resume,
    Retry,
}

const GROUP_PAGE_LABELS: [&str; 10] = [
    "overflow",
    "first",
    "files",
    "policy",
    "sharing",
    "authority",
    "transcript",
    "repair",
    "resume",
    "retry",
];

pub(crate) fn group_discovery_page(reason: GroupPageReason) {
    if let Some(collector) = detail_collector() {
        collector.update(|window| {
            let pages = &mut window.pager.group_pages[reason as usize];
            *pages = pages.saturating_add(1);
        });
    }
}

#[derive(Default)]
struct PagerActivity {
    wrappers: [WrapperPages; 2],
    group_pages: [u64; GROUP_PAGE_LABELS.len()],
    measured: u64,
    quiet: u64,
    hits: u64,
    misses: u64,
}

// These tags use the random seed of just this observation window. They
// never leave the collector and cannot qualify a cache hit or a retry.
struct EmptyRequest {
    peer: u64,
    file: u64,
    slots: u64,
}

struct Window {
    pager: PagerActivity,
    slow_hold: Option<SlowHold>,
    owners: [OwnerCost; OWNER_NAMES.len()],
    started: Instant,
    sites: HashMap<Site, SiteCost>,
    empty_requests: Vec<EmptyRequest>,
    total: Cost,
    longest_commit_us: u64,
    longest_release_us: u64,
    overflow: u64,
    unknown: u64,
    work: [u64; ACTIVITY_COUNT],
    proof_writes: [ProofWrites; PROOF_WRITERS.len()],
    full_replays: [u64; FULL_REPLAY_LABELS.len()],
    publication_rejections: [u64; REJECTION_LABELS.len()],
    phases: [[u64; PHASE_COUNT]; FAILURE_COUNT],
}
impl Window {
    fn new(started: Instant) -> Self {
        Self {
            slow_hold: None,
            pager: Default::default(),
            owners: Default::default(),
            started,
            sites: Default::default(),
            empty_requests: Vec::new(),
            total: Default::default(),
            longest_commit_us: 0,
            longest_release_us: 0,
            overflow: 0,
            unknown: 0,
            work: [0; ACTIVITY_COUNT],
            proof_writes: Default::default(),
            full_replays: Default::default(),
            publication_rejections: Default::default(),
            phases: [[0; PHASE_COUNT]; FAILURE_COUNT],
        }
    }
    fn record(&mut self, site: Site, rows: u64, pages: Option<u64>, us: u64, wait_us: u64) {
        let owner = DbOwner::current();
        if owner == DbOwner::Inbound {
            // One subset of the existing guard total. No second collector lock.
            let _ = INBOUND_COUNTER.try_with(|&counter| {
                self.work[counter] = self.work[counter].saturating_add(1);
            });
        }
        let index = owner as usize;
        let owner = &mut self.owners[index];
        owner.cost.add(rows, pages.unwrap_or_default(), us);
        owner.wait_us = owner.wait_us.saturating_add(wait_us);
        owner.wait_max_us = owner.wait_max_us.max(wait_us);
        if pages.is_none() {
            self.unknown = self.unknown.saturating_add(1);
        }
        let pages = pages.unwrap_or_default();
        self.total.add(rows, pages, us);
        if self.sites.len() < LIMIT || self.sites.contains_key(&site) {
            let entry = self.sites.entry(site).or_default();
            entry.cost.add(rows, pages, us);
            entry.calls[index] = entry.calls[index].saturating_add(1);
        } else {
            self.overflow = self.overflow.saturating_add(1);
        }
    }
    // Record after the ordinary guard so overflow cannot create a new site.
    fn record_source_change(&mut self, site: Site) {
        if let Some(entry) = self.sites.get_mut(&site) {
            entry.source_changes = entry.source_changes.saturating_add(1);
        }
    }
    fn record_pager(&mut self, site: Site, (hits, misses): (u64, u64)) {
        self.pager.measured = self.pager.measured.saturating_add(1);
        self.pager.hits = self.pager.hits.saturating_add(hits);
        self.pager.misses = self.pager.misses.saturating_add(misses);
        if hits == 0 && misses == 0 {
            self.pager.quiet = self.pager.quiet.saturating_add(1);
        }
        if misses != 0
            && let Some(entry) = self.sites.get_mut(&site)
        {
            entry.misses = entry.misses.saturating_add(misses);
        }
    }

    fn observe_hold(&mut self, sample: SlowHold) {
        self.longest_commit_us = self
            .longest_commit_us
            .max(sample.commit_us.unwrap_or_default());
        self.longest_release_us = self.longest_release_us.max(sample.release_us);
        if u128::from(sample.held_us) >= SLOW_HOLD.as_micros()
            && self
                .slow_hold
                .as_ref()
                .is_none_or(|prior| sample.held_us > prior.held_us)
        {
            self.slow_hold = Some(sample);
        }
    }
    fn take_due(&mut self, now: Instant) -> Option<Summary> {
        let elapsed = now.saturating_duration_since(self.started);
        if elapsed < INTERVAL {
            return None;
        }
        // Only the counts cross the reporting boundary.
        self.empty_requests = Vec::new();
        Some(Summary {
            window: std::mem::replace(self, Self::new(now)),
            elapsed,
            dropped: 0,
        })
    }
}

/// Displayed only in local operational logs. Counts describe completed work.
pub struct Summary {
    window: Window,
    elapsed: Duration,
    dropped: u64,
}
impl Summary {
    /// Bounded local diagnostics. Missing or reset counters never count as
    /// quiet guards. Rank actual pager misses independently of calls and time.
    pub fn pager_details(&self) -> String {
        use std::fmt::Write;
        let p = &self.window.pager;
        let mut out = format!(
            "pager_measured={} pager_quiet={} pager_hits={} pager_misses={}",
            p.measured, p.quiet, p.hits, p.misses
        );
        for (name, counts) in ["history", "semantic"].into_iter().zip(&p.wrappers) {
            if counts.pages != 0 {
                write!(
                    out,
                    " wrapper_{name}={} wrapper_{name}_sql={} wrapper_{name}_invalidated={} wrapper_{name}_deferred={}",
                    counts.pages, counts.sql, counts.invalidated, counts.deferred
                ).expect("string write");
            }
        }
        for (label, pages) in GROUP_PAGE_LABELS.into_iter().zip(p.group_pages) {
            if pages != 0 {
                write!(out, " group_page_{label}={pages}").expect("string write");
            }
        }
        if let Some((hits, misses)) = self.window.slow_hold.as_ref().and_then(|h| h.cache) {
            write!(out, " slow_hits={hits} slow_misses={misses}").expect("string write");
        }
        if p.misses != 0 {
            let mut sites: Vec<_> = self
                .window
                .sites
                .iter()
                .filter(|(_, entry)| entry.misses != 0)
                .collect();
            sites.sort_unstable_by_key(|(site, entry)| {
                (std::cmp::Reverse(entry.misses), site.file, site.line)
            });
            for (site, entry) in sites.into_iter().take(3) {
                write!(out, " pager_site=[{site} n={}]", entry.misses).expect("string write");
            }
        }
        // A page write can be derived progress. Rank only callbacks which
        // actually advanced the source epoch, once per published change.
        let mut sources: Vec<_> = self
            .window
            .sites
            .iter()
            .filter(|(_, entry)| entry.source_changes != 0)
            .collect();
        sources.sort_unstable_by_key(|(site, entry)| {
            (
                std::cmp::Reverse(entry.source_changes),
                site.file,
                site.line,
            )
        });
        for (site, entry) in sources.into_iter().take(5) {
            let start = out.len();
            write!(out, " source_site=[{site} n={}]", entry.source_changes).expect("string write");
            // Leave room for the desktop prefix and a full 6 KiB site page.
            if out.len() > 1536 {
                out.truncate(start);
                break;
            }
        }
        out
    }

    /// Opt in on a detached window only. No work is added to database callbacks.
    pub fn site_details(&self) -> (Vec<String>, u64) {
        // The desktop sink caps each record at 8 KiB including its prefix.
        // Retain the most frequent complete rows within two 6 KiB payloads.
        const PAGE: usize = 6 * 1024;
        let mut sites: Vec<_> = self.window.sites.iter().collect();
        sites.sort_unstable_by_key(|(site, entry)| {
            (std::cmp::Reverse(entry.cost.calls), site.file, site.line)
        });
        let mut omitted = self.window.total.calls;
        let mut pages = Vec::new();
        let mut page = String::new();
        let mut row = String::new();
        for (site, entry) in sites {
            use std::fmt::Write;
            row.clear();
            write!(row, "{site}").expect("string write");
            let mut represented = 0u64;
            for (name, &count) in OWNER_NAMES.iter().zip(&entry.calls) {
                if count > 0 {
                    write!(row, ",{name}={count}").expect("string write");
                    represented += u64::from(count);
                }
            }
            row.push(';');
            if row.len() > PAGE {
                break;
            }
            if page.len() + row.len() > PAGE {
                pages.push(std::mem::take(&mut page));
                if pages.len() == 2 {
                    break;
                }
            }
            page.push_str(&row);
            omitted = omitted.saturating_sub(represented);
        }
        if !page.is_empty() {
            pages.push(page);
        }
        (pages, omitted)
    }
}
impl fmt::Display for Summary {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let w = &self.window;
        let [
            drains,
            failed,
            topology,
            authority,
            duplex_probes,
            other_misses,
            retries,
            rejected,
            more_unknown,
            applied,
            exchange_failed,
            ipc,
            yielded,
            success,
            timeout,
            ..,
        ] = w.work;
        let more_zero = more_unknown
            .saturating_add(w.work[Activity::GroupMoreRemotePrepare as usize])
            .saturating_add(w.work[Activity::GroupMoreLocalPrepare as usize])
            .saturating_add(w.work[Activity::GroupMoreForward as usize])
            .saturating_add(w.work[Activity::GroupMoreReverse as usize])
            .saturating_add(w.work[Activity::GroupMoreBoth as usize]);
        let empty = more_zero
            .saturating_add(w.work[Activity::GroupCompleteZero as usize])
            .saturating_add(w.work[Activity::GroupLimitedZero as usize])
            .saturating_add(w.work[Activity::GroupRejectedZero as usize]);
        let budgeted = w.work[Activity::BudgetedAccountProbe as usize];
        let account_probes = w.work[Activity::AccountProbe as usize].saturating_add(budgeted);
        let profile_probes = w.work[Activity::ProfileProbe as usize];
        // Increment only the initiating frame's bucket. Derive the existing
        // totals from the same window even if it rolls during a request.
        let chunk_map = w.work[Activity::InboundChunkMap as usize];
        let chunk_get = w.work[Activity::InboundChunkGet as usize];
        let map_frames = w.work[Activity::FramesChunkMap as usize];
        let get_frames = w.work[Activity::FramesChunkGet as usize];
        let publication_probes = w.work[Activity::PublicationProbe as usize]
            .saturating_add(w.work[Activity::ReplayProbe as usize])
            .saturating_add(profile_probes)
            .saturating_add(account_probes);
        let earlier = w.work[Activity::FileDmPriorProbe as usize];
        let dm_probes = w.work[Activity::FileDmTargetProbe as usize].saturating_add(earlier);
        let file_probes = dm_probes
            .saturating_add(w.work[Activity::FileChunkProbe as usize])
            .saturating_add(w.work[Activity::FileGroupProbe as usize]);
        // Each completion decision occupies one bucket, including at rollover.
        let history = |other: Activity, file: Activity| {
            w.work[other as usize].saturating_add(w.work[file as usize])
        };
        let misses = other_misses
            .saturating_add(w.work[Activity::AccountMiss as usize])
            .saturating_add(w.work[Activity::ControlMiss as usize])
            .saturating_add(w.work[Activity::DeliveryMiss as usize])
            .saturating_add(w.work[Activity::ProfileMiss as usize]);
        let probes = duplex_probes
            .saturating_add(publication_probes)
            .saturating_add(file_probes);
        let dial_timeout = w.work[Activity::GroupDialTimeout as usize];
        let dial_io = w.work[Activity::GroupDialIo as usize];
        let transport = exchange_failed
            .saturating_add(dial_timeout)
            .saturating_add(dial_io);
        write!(
            f,
            "window_ms={} sql=[{}] unknown_pages={} overflow={} dropped={} drains={drains} drain_failed={failed} topology_cancel={topology} history_checks={authority} probes={probes} misses={misses} retries={retries} rejected={rejected} group_empty={empty} group_applied={applied} group_transport_failed={transport} ipc={ipc} drain_yielded={yielded} drain_success={success} drain_timeout={timeout}",
            self.elapsed.as_millis(),
            w.total,
            w.unknown,
            w.overflow,
            self.dropped
        )?;
        // Keep quiet windows small. Absent reason fields mean zero observed.
        for (event, label) in [
            (Activity::Gate, "gate"),
            (Activity::Membership, "membership"),
            (Activity::NoProgress, "no_progress"),
            (Activity::Store, "store"),
            (Activity::Protocol, "protocol"),
            (Activity::Resource, "resource"),
            (Activity::LeaseHistoryFull, "lease_history_full"),
            (Activity::LeaseReceiveFull, "lease_receive_full"),
            (Activity::LeaseLocked, "lease_locked"),
            (Activity::LeaseActive, "lease_active"),
            (Activity::LeaseDeadline, "lease_deadline"),
            (Activity::Capacity, "capacity"),
            (Activity::Stale, "stale"),
            (Activity::SourceWake, "source_wake"),
            (Activity::Dirty, "dirty"),
            (Activity::WatchChanged, "watch_changed"),
            (Activity::WatchAbort, "watch_abort"),
            (Activity::Explicit, "restart"),
            (Activity::WatchError, "watch_error"),
            (Activity::WatchDelta, "delta"),
            (Activity::WatchPaced, "watch_paced"),
            (Activity::WatchCovered, "watch_covered"),
            (Activity::WatchConsumed, "watch_consumed"),
            (Activity::WatchRevision, "watch_revision"),
            (Activity::WatchRepeat, "watch_repeat"),
            (Activity::WatchFirstSeen, "watch_first_seen"),
            (Activity::WatchRewind, "watch_rewind"),
            (Activity::WatchEpoch, "watch_epoch"),
            (Activity::WatchStore, "watch_store"),
            (Activity::ProbeClosedReused, "probe_closed_reused"),
            (Activity::ProbeClosedFresh, "probe_closed_fresh"),
            (Activity::ProbeClosedReplacement, "probe_closed_replacement"),
            (Activity::ProbeRedial, "probe_redial"),
            (Activity::ProbeRecovered, "probe_recovered"),
            (Activity::MailboxDialFresh, "dial_fresh"),
            (Activity::MailboxDialReused, "dial_reused"),
            (Activity::TimeoutDial, "timeout_dial"),
            (Activity::TimeoutHistory, "timeout_history"),
            (Activity::TimeoutExchange, "timeout_exchange"),
        ] {
            let count = w.work[event as usize];
            if count != 0 {
                write!(f, " drain_{label}={count}")?;
            }
        }
        let transport_failures = w.phases[DrainFailure::Transport as usize]
            .iter()
            .copied()
            .fold(0u64, u64::saturating_add);
        if transport_failures != 0 {
            write!(f, " drain_transport={transport_failures}")?;
        }
        for (failure, prefix) in [
            (DrainFailure::Stall, "stall"),
            (DrainFailure::Resource, "resource"),
            (DrainFailure::Transport, "transport"),
        ] {
            let labels: [&str; PHASE_COUNT] = [
                "gate",
                "history",
                "foreground",
                "turn",
                "negotiate",
                "lease",
                "receipt",
                "delta",
                "entry",
                "retry",
                "control",
                "control_have",
                "control_upload",
                "control_have_send",
                "control_recheck",
                "legacy",
                "dial",
            ];
            for (label, count) in labels.into_iter().zip(w.phases[failure as usize]) {
                if count != 0 {
                    write!(f, " drain_{prefix}_{label}={count}")?;
                }
            }
        }
        for (event, label) in [
            (Activity::HistoricalSkip, "skipped"),
            (Activity::HistoricalBackoff, "backoff"),
            (Activity::HistoricalSpecFailed, "spec_failed"),
            (Activity::HistoricalStandardFailed, "standard_failed"),
            (Activity::HistoricalEvicted, "evicted"),
            (Activity::HistoricalChanged, "changed"),
            (Activity::HistoricalReset, "reset"),
            (Activity::HistoricalNetwork, "network"),
            (Activity::HistoricalSecond, "second_failed"),
            (Activity::HistoricalMature, "mature_failed"),
            (Activity::HistoricalScheduled, "scheduled_failed"),
            (Activity::HistoricalConnect, "connect_failed"),
            (Activity::HistoricalConnectExpired, "connect_expired"),
            (Activity::HistoricalSuccess, "success"),
        ] {
            let count = w.work[event as usize];
            if count != 0 {
                write!(f, " historical_{label}={count}")?;
            }
        }
        for (label, count) in [
            ("commit_max_us", w.longest_commit_us),
            ("release_max_us", w.longest_release_us),
            ("profile_no_hint", w.work[Activity::ProfileNoHint as usize]),
            (
                "profile_original_missing",
                w.work[Activity::ProfileOriginalMissing as usize],
            ),
            (
                "profile_mismatch",
                w.work[Activity::ProfileMismatch as usize],
            ),
            ("profile_reused", w.work[Activity::ProfileReused as usize]),
            (
                "profile_relay_wakes",
                w.work[Activity::ProfileRelayWakes as usize],
            ),
            (
                "profile_direct_kept",
                w.work[Activity::ProfileDirectKept as usize],
            ),
            ("profile_start", w.work[Activity::ProfileStart as usize]),
            (
                "profile_revision",
                w.work[Activity::ProfileRevision as usize],
            ),
            ("profile_binding", w.work[Activity::ProfileBinding as usize]),
            ("profile_policy", w.work[Activity::ProfilePolicy as usize]),
            ("profile_revived", w.work[Activity::ProfileRevived as usize]),
            (
                "profile_endpoint",
                w.work[Activity::ProfileEndpoint as usize],
            ),
            ("profile_relay", w.work[Activity::ProfileRelay as usize]),
            (
                "profile_pair_kept",
                w.work[Activity::ProfilePairKept as usize],
            ),
            (
                "profile_appended",
                w.work[Activity::ProfileAppended as usize],
            ),
            (
                "profile_scan_deferred",
                w.work[Activity::ProfileScanDeferred as usize],
            ),
            (
                "profile_scan_stale",
                w.work[Activity::ProfileScanStale as usize],
            ),
            (
                "profile_scan_headers",
                w.work[Activity::ProfileScanHeaders as usize],
            ),
            (
                "profile_scan_staged",
                w.work[Activity::ProfileScanStaged as usize],
            ),
            (
                "profile_scan_dropped",
                w.work[Activity::ProfileScanDropped as usize],
            ),
            ("group_dial_busy", w.work[Activity::GroupDialBusy as usize]),
            (
                "rejection_paused",
                w.work[Activity::RejectionPaused as usize],
            ),
            ("rejection_busy", w.work[Activity::RejectionBusy as usize]),
            (
                "rejection_repeated",
                w.work[Activity::RejectionRepeated as usize],
            ),
            (
                "group_complete_zero",
                w.work[Activity::GroupCompleteZero as usize],
            ),
            ("group_more_zero", more_zero),
            (
                "group_limited_zero",
                w.work[Activity::GroupLimitedZero as usize],
            ),
            (
                "group_rejected_zero",
                w.work[Activity::GroupRejectedZero as usize],
            ),
            (
                "group_more_remote_prepare",
                w.work[Activity::GroupMoreRemotePrepare as usize],
            ),
            (
                "group_more_local_prepare",
                w.work[Activity::GroupMoreLocalPrepare as usize],
            ),
            (
                "group_more_forward",
                w.work[Activity::GroupMoreForward as usize],
            ),
            (
                "group_more_reverse",
                w.work[Activity::GroupMoreReverse as usize],
            ),
            ("group_more_both", w.work[Activity::GroupMoreBoth as usize]),
            (
                "group_more_unknown",
                w.work[Activity::GroupMoreUnknown as usize],
            ),
            (
                "group_probe_retry",
                w.work[Activity::GroupProbeRetry as usize],
            ),
            (
                "group_dial_deferred",
                w.work[Activity::GroupDialDeferred as usize],
            ),
            ("group_dial_timeout", dial_timeout),
            ("group_dial_io", dial_io),
            ("group_exchange_failed", exchange_failed),
            (
                "group_attempt_timeout",
                w.work[Activity::GroupAttemptTimeout as usize],
            ),
            (
                "group_wait_local",
                w.work[Activity::GroupWaitLocal as usize],
            ),
            ("group_wait_dial", w.work[Activity::GroupWaitDial as usize]),
            (
                "group_wait_probe",
                w.work[Activity::GroupWaitProbe as usize],
            ),
            (
                "group_wait_forward",
                w.work[Activity::GroupWaitForward as usize],
            ),
            (
                "group_wait_reverse",
                w.work[Activity::GroupWaitReverse as usize],
            ),
            (
                "group_wait_finish",
                w.work[Activity::GroupWaitFinish as usize],
            ),
            (
                "group_wait_legacy",
                w.work[Activity::GroupWaitLegacy as usize],
            ),
            (
                "history_missing",
                history(Activity::HistoryMissing, Activity::FileHistoryMissing),
            ),
            (
                "history_unknown",
                history(Activity::HistoryUnknown, Activity::FileHistoryUnknown),
            ),
            (
                "history_local_changed",
                history(
                    Activity::HistoryLocalChanged,
                    Activity::FileHistoryLocalChanged,
                ),
            ),
            (
                "history_remote_changed",
                history(
                    Activity::HistoryRemoteChanged,
                    Activity::FileHistoryRemoteChanged,
                ),
            ),
            (
                "history_cleared",
                history(Activity::HistoryCleared, Activity::FileHistoryCleared),
            ),
            (
                "history_skipped",
                history(Activity::HistorySkipped, Activity::FileHistorySkipped),
            ),
            (
                "slow_cached_handshake",
                w.work[Activity::SlowCachedHandshake as usize],
            ),
            (
                "slow_cached_connect",
                w.work[Activity::SlowCachedConnect as usize],
            ),
            ("slow_handshake", w.work[Activity::SlowHandshake as usize]),
            ("slow_connect", w.work[Activity::SlowConnect as usize]),
            ("dial_deadline", w.work[Activity::DialDeadline as usize]),
            (
                "slow_retry_expired",
                w.work[Activity::SlowRetryExpired as usize],
            ),
            (
                "publication_missing",
                w.work[Activity::PublicationMissing as usize],
            ),
            (
                "publication_rejected",
                w.publication_rejections
                    .iter()
                    .copied()
                    .fold(0, u64::saturating_add),
            ),
            (
                "publication_read_error",
                w.work[Activity::PublicationReadError as usize],
            ),
            (
                "publication_accepted",
                w.work[Activity::PublicationAccepted as usize],
            ),
            (
                "publication_refused",
                w.work[Activity::PublicationRefused as usize],
            ),
            (
                "publication_reserved",
                w.work[Activity::PublicationReserved as usize],
            ),
            (
                "publication_write_error",
                w.work[Activity::PublicationWriteError as usize],
            ),
            (
                "partial_saved",
                w.work[Activity::PartialPublicationSaved as usize],
            ),
            (
                "partial_declined",
                w.work[Activity::PartialPublicationDeclined as usize],
            ),
            (
                "partial_loaded",
                w.work[Activity::PartialPublicationLoaded as usize],
            ),
            (
                "budget_cursor_empty",
                w.work[Activity::BudgetCursorEmpty as usize]
                    .saturating_add(w.work[Activity::BudgetAccountEmpty as usize]),
            ),
            (
                "budget_cursor_kept",
                w.work[Activity::BudgetCursorKept as usize]
                    .saturating_add(w.work[Activity::BudgetAccountKept as usize]),
            ),
            (
                "budget_cursor_reset",
                w.work[Activity::BudgetCursorReset as usize]
                    .saturating_add(w.work[Activity::BudgetAccountReset as usize]),
            ),
            (
                "budget_account_empty",
                w.work[Activity::BudgetAccountEmpty as usize],
            ),
            (
                "budget_account_kept",
                w.work[Activity::BudgetAccountKept as usize],
            ),
            (
                "budget_account_reset",
                w.work[Activity::BudgetAccountReset as usize],
            ),
            (
                "budget_account_advanced",
                w.work[Activity::BudgetAccountAdvanced as usize],
            ),
            (
                "budget_account_finished",
                w.work[Activity::BudgetAccountFinished as usize],
            ),
            (
                "budget_replay_advanced",
                w.work[Activity::BudgetReplayAdvanced as usize],
            ),
            (
                "budget_replay_finished",
                w.work[Activity::BudgetReplayFinished as usize],
            ),
            (
                "budget_reset_plan",
                w.work[Activity::BudgetResetPlan as usize],
            ),
            (
                "budget_reset_stale",
                w.work[Activity::BudgetResetStale as usize],
            ),
            (
                "budget_reset_shared",
                w.work[Activity::BudgetResetShared as usize],
            ),
            (
                "budget_reset_reopen",
                w.work[Activity::BudgetResetReopen as usize],
            ),
            (
                "budget_cursor_refreshed",
                w.work[Activity::BudgetCursorRefreshed as usize],
            ),
            (
                "range_source_ids",
                w.work[Activity::RangeSourceIds as usize],
            ),
            (
                "range_receiver_ids",
                w.work[Activity::RangeReceiverIds as usize],
            ),
            ("range_starts", w.work[Activity::RangeStarts as usize]),
            (
                "range_extended_pages",
                w.work[Activity::RangeExtendedPages as usize],
            ),
            ("range_ends", w.work[Activity::RangeEnds as usize]),
            ("range_reset", w.work[Activity::RangeReset as usize]),
            ("view_new", w.work[Activity::ViewNew as usize]),
            ("view_absent", w.work[Activity::ViewAbsent as usize]),
            ("view_scope_miss", w.work[Activity::ViewScopeMiss as usize]),
            ("view_stamp_miss", w.work[Activity::ViewStampMiss as usize]),
            ("view_invalid", w.work[Activity::ViewInvalid as usize]),
            (
                "view_reject_repository",
                w.work[Activity::ViewRejectRepository as usize],
            ),
            (
                "view_reject_policy",
                w.work[Activity::ViewRejectPolicy as usize],
            ),
            (
                "view_changed_destructive",
                w.work[Activity::ViewChangedDestructive as usize],
            ),
            (
                "view_changed_roster",
                w.work[Activity::ViewChangedRoster as usize],
            ),
            (
                "view_changed_proofs",
                w.work[Activity::ViewChangedProofs as usize],
            ),
            (
                "view_changed_files",
                w.work[Activity::ViewChangedFiles as usize],
            ),
            (
                "view_changed_controls",
                w.work[Activity::ViewChangedControls as usize],
            ),
            (
                "view_changed_receipts",
                w.work[Activity::ViewChangedReceipts as usize],
            ),
            (
                "view_changed_members",
                w.work[Activity::ViewChangedMembers as usize],
            ),
            (
                "view_directory_refresh",
                w.work[Activity::ViewDirectoryRefresh as usize],
            ),
            (
                "meta_directory_refresh",
                w.work[Activity::MetaDirectoryRefresh as usize],
            ),
            (
                "history_directory_refresh",
                w.work[Activity::HistoryDirectoryRefresh as usize],
            ),
            (
                "relay_direct_name_kept",
                w.work[Activity::RelayDirectNameKept as usize],
            ),
            (
                "relay_source_name_kept",
                w.work[Activity::RelaySourceNameKept as usize],
            ),
            (
                "relay_signature_reused",
                w.work[Activity::RelaySignatureReused as usize],
            ),
            ("view_reused", w.work[Activity::ViewReused as usize]),
            ("view_not_cached", w.work[Activity::ViewNotCached as usize]),
            ("view_changed", w.work[Activity::ViewChanged as usize]),
            ("view_ineligible", w.work[Activity::ViewIneligible as usize]),
            (
                "view_resume_miss",
                w.work[Activity::ViewResumeMiss as usize],
            ),
            ("view_resumed", w.work[Activity::ViewResumed as usize]),
            ("view_pressure", w.work[Activity::ViewPressure as usize]),
            ("view_displaced", w.work[Activity::ViewDisplaced as usize]),
            (
                "view_source_kept",
                w.work[Activity::ViewSourceKept as usize],
            ),
            ("probe_duplex", duplex_probes),
            ("probe_publication", publication_probes),
            ("probe_file", file_probes),
            ("view_retained", w.work[Activity::ViewRetained as usize]),
            ("replay_metadata", w.work[Activity::ReplayMetadata as usize]),
            ("replay_network", w.work[Activity::ReplayNetwork as usize]),
            ("replay_roster", w.work[Activity::ReplayRoster as usize]),
            (
                "replay_availability",
                w.work[Activity::ReplayAvailability as usize],
            ),
            (
                "replay_maintenance",
                w.work[Activity::ReplayMaintenance as usize],
            ),
            ("replay_paced", w.work[Activity::ReplayPaced as usize]),
            ("replay_complete", w.work[Activity::ReplayComplete as usize]),
            ("replay_more", w.work[Activity::ReplayMore as usize]),
            ("replay_limited", w.work[Activity::ReplayLimited as usize]),
            ("replay_deferred", w.work[Activity::ReplayDeferred as usize]),
            (
                "control_history_limited",
                w.work[Activity::ControlHistoryLimited as usize],
            ),
            ("replay_full", w.work[Activity::ReplayFull as usize]),
            ("replay_quiet", w.work[Activity::ReplayQuiet as usize]),
            ("replay_retry", w.work[Activity::ReplayRetry as usize]),
            ("replay_scoped", w.work[Activity::ReplayScoped as usize]),
            ("miss_account", w.work[Activity::AccountMiss as usize]),
            ("miss_control", w.work[Activity::ControlMiss as usize]),
            ("miss_delivery", w.work[Activity::DeliveryMiss as usize]),
            ("miss_profile", w.work[Activity::ProfileMiss as usize]),
            ("probe_replay", w.work[Activity::ReplayProbe as usize]),
            ("probe_account", account_probes),
            (
                "fanout_account_complete",
                w.work[Activity::AccountFanoutComplete as usize],
            ),
            (
                "fanout_account_more",
                w.work[Activity::AccountFanoutMore as usize],
            ),
            (
                "fanout_account_limited",
                w.work[Activity::AccountFanoutLimited as usize],
            ),
            (
                "fanout_account_deferred",
                w.work[Activity::AccountFanoutDeferred as usize],
            ),
            (
                "fanout_account_prefix_skipped",
                w.work[Activity::AccountRelayPrefixSkipped as usize],
            ),
            ("probe_account_budgeted", budgeted),
            ("probe_profile", profile_probes),
            ("receive_due", w.work[Activity::ReceiveDue as usize]),
            ("receive_signal", w.work[Activity::ReceiveSignal as usize]),
            ("receive_network", w.work[Activity::ReceiveNetwork as usize]),
            (
                "receive_available",
                w.work[Activity::ReceiveAvailable as usize],
            ),
            ("receive_channel", w.work[Activity::ReceiveChannel as usize]),
            ("receive_route", w.work[Activity::ReceiveRoute as usize]),
            ("receive_repair", w.work[Activity::ReceiveRepair as usize]),
            ("receive_covered", w.work[Activity::ReceiveCovered as usize]),
            ("receive_partial", w.work[Activity::ReceivePartial as usize]),
            ("dm_loaded", w.work[Activity::DmLoaded as usize]),
            ("dm_unresolved", w.work[Activity::DmUnresolved as usize]),
            ("dm_held", w.work[Activity::DmHeld as usize]),
            ("dm_receipt", w.work[Activity::DmReceipt as usize]),
            ("dm_unopened", w.work[Activity::DmUnopened as usize]),
            ("dm_receipt_held", w.work[Activity::DmReceiptHeld as usize]),
            (
                "dm_receipt_no_proof",
                w.work[Activity::DmReceiptNoProof as usize],
            ),
            ("dm_receipt_own", w.work[Activity::DmReceiptOwn as usize]),
            (
                "dm_receipt_rejected",
                w.work[Activity::DmReceiptRejected as usize],
            ),
            (
                "dm_receipt_missing",
                w.work[Activity::DmReceiptMissing as usize],
            ),
            (
                "dm_receipt_mismatch",
                w.work[Activity::DmReceiptMismatch as usize],
            ),
            (
                "custody_live_changes",
                w.work[Activity::CustodyLiveChange as usize],
            ),
            (
                "custody_migration_pages",
                w.work[Activity::CustodyMigrationPage as usize],
            ),
            (
                "custody_gap_pages",
                w.work[Activity::CustodyGapPage as usize],
            ),
            (
                "custody_repair_pages",
                w.work[Activity::CustodyRepairPage as usize],
            ),
            ("consent_hit", w.work[Activity::ConsentHit as usize]),
            (
                "consent_main_changed",
                w.work[Activity::ConsentMainChanged as usize],
            ),
            (
                "consent_policy_changed",
                w.work[Activity::ConsentPolicyChanged as usize],
            ),
            (
                "consent_remote_changed",
                w.work[Activity::ConsentRemoteChanged as usize],
            ),
            (
                "consent_floor_changed",
                w.work[Activity::ConsentFloorChanged as usize],
            ),
            ("consent_expired", w.work[Activity::ConsentExpired as usize]),
            ("consent_absent", w.work[Activity::ConsentAbsent as usize]),
            ("consent_learned", w.work[Activity::ConsentLearned as usize]),
            (
                "consent_prepare_moved",
                w.work[Activity::ConsentPrepareMoved as usize],
            ),
            (
                "consent_unscoped",
                w.work[Activity::ConsentUnscoped as usize],
            ),
            ("consent_pruned", w.work[Activity::ConsentPruned as usize]),
            ("consent_evicted", w.work[Activity::ConsentEvicted as usize]),
            (
                "consent_rechecked",
                w.work[Activity::ConsentRechecked as usize],
            ),
            (
                "consent_watch_coalesced",
                w.work[Activity::ConsentWatchCoalesced as usize],
            ),
            ("probe_file_dm", dm_probes),
            ("probe_file_dm_prior", earlier),
            (
                "probe_file_chunks",
                w.work[Activity::FileChunkProbe as usize],
            ),
            (
                "probe_file_group",
                w.work[Activity::FileGroupProbe as usize],
            ),
            (
                "file_history_missing",
                w.work[Activity::FileHistoryMissing as usize],
            ),
            (
                "file_history_unknown",
                w.work[Activity::FileHistoryUnknown as usize],
            ),
            (
                "file_history_local_changed",
                w.work[Activity::FileHistoryLocalChanged as usize],
            ),
            (
                "file_history_remote_changed",
                w.work[Activity::FileHistoryRemoteChanged as usize],
            ),
            (
                "file_history_cleared",
                w.work[Activity::FileHistoryCleared as usize],
            ),
            (
                "file_history_skipped",
                w.work[Activity::FileHistorySkipped as usize],
            ),
            ("inbound_have", w.work[Activity::InboundHave as usize]),
            ("inbound_request", w.work[Activity::InboundRequest as usize]),
            ("inbound_chunk", chunk_map.saturating_add(chunk_get)),
            ("inbound_probe", w.work[Activity::InboundProbe as usize]),
            ("frames_have", w.work[Activity::FramesHave as usize]),
            ("frames_request", w.work[Activity::FramesRequest as usize]),
            ("frames_chunk", map_frames.saturating_add(get_frames)),
            ("frames_probe", w.work[Activity::FramesProbe as usize]),
            ("inbound_chunk_map", chunk_map),
            ("inbound_chunk_get", chunk_get),
            ("frames_chunk_map", map_frames),
            ("frames_chunk_get", get_frames),
            (
                "chunk_reply_absent",
                w.work[Activity::ChunkReplyAbsent as usize],
            ),
            (
                "chunk_reply_empty",
                w.work[Activity::ChunkReplyEmpty as usize],
            ),
            (
                "chunk_reply_available",
                w.work[Activity::ChunkReplyAvailable as usize],
            ),
            ("chunk_empty_first", w.work[Activity::EmptyFirst as usize]),
            ("chunk_empty_file", w.work[Activity::EmptyFile as usize]),
            ("chunk_empty_range", w.work[Activity::EmptyRange as usize]),
            ("chunk_empty_repeat", w.work[Activity::EmptyRepeat as usize]),
            ("chunk_empty_limit", w.work[Activity::EmptyLimit as usize]),
            ("phone_pages", w.work[Activity::PhonePages as usize]),
            ("phone_batches", w.work[Activity::PhoneBatches as usize]),
            ("phone_keys", w.work[Activity::PhoneKeys as usize]),
            ("phone_lookups", w.work[Activity::PhoneLookups as usize]),
            ("phone_deferred", w.work[Activity::PhoneDeferred as usize]),
            ("phone_samples", w.work[Activity::PhoneSamples as usize]),
            ("phone_capped", w.work[Activity::PhoneCapped as usize]),
            ("phone_changed", w.work[Activity::PhoneChanged as usize]),
            ("phone_expired", w.work[Activity::PhoneExpired as usize]),
            ("phone_retries", w.work[Activity::PhoneRetries as usize]),
            (
                "file_clear_store",
                w.work[Activity::FileClearStore as usize],
            ),
            (
                "file_clear_epoch",
                w.work[Activity::FileClearEpoch as usize],
            ),
            (
                "file_clear_first_seen",
                w.work[Activity::FileClearFirstSeen as usize],
            ),
            (
                "file_clear_upper",
                w.work[Activity::FileClearUpper as usize],
            ),
            (
                "file_clear_revision",
                w.work[Activity::FileClearRevision as usize],
            ),
            (
                "file_clear_reset",
                w.work[Activity::FileClearReset as usize],
            ),
            (
                "file_clear_cursor",
                w.work[Activity::FileClearCursor as usize],
            ),
            ("file_clear_kept", w.work[Activity::FileClearKept as usize]),
        ] {
            if count != 0 {
                write!(f, " {label}={count}")?;
            }
        }
        for (writer, counts) in PROOF_WRITERS.iter().zip(w.proof_writes) {
            for (kind, count) in [
                ("display", counts.display),
                ("port", counts.port),
                ("other", counts.other),
            ] {
                if count != 0 {
                    write!(f, " proof_{writer}_{kind}={count}")?;
                }
            }
        }
        for (label, count) in FULL_REPLAY_LABELS.iter().zip(w.full_replays) {
            if count != 0 {
                write!(f, " replay_full_{label}={count}")?;
            }
        }
        for (label, count) in REJECTION_LABELS.iter().zip(w.publication_rejections) {
            if count != 0 {
                write!(f, " publication_reject_{label}={count}")?;
            }
        }
        if let Some(h) = &w.slow_hold {
            write!(
                f,
                " slow_hold=[{} owner={} wait_us={} held_us={}",
                h.site, OWNER_NAMES[h.owner as usize], h.wait_us, h.held_us
            )?;
            if let Some(cpu) = h.thread_cpu_us {
                write!(f, " thread_cpu_us={cpu}")?;
            }
            if let Some(commit) = h.commit_us {
                write!(f, " commit_us={commit}")?;
            }
            write!(f, " release_us={}]", h.release_us)?;
        }
        for (name, owner) in OWNER_NAMES.iter().zip(&w.owners) {
            if owner.cost.calls != 0 {
                write!(
                    f,
                    " db_{name}=[{} wait_us={} wait_max_us={}]",
                    owner.cost, owner.wait_us, owner.wait_max_us
                )?;
            }
        }
        let mut sites: Vec<_> = w.sites.iter().collect();
        for label in ["writes", "time"] {
            let score = |cost: &Cost| {
                if label == "writes" {
                    cost.pages
                } else {
                    cost.us
                }
            };
            sites.sort_unstable_by_key(|(_, entry)| std::cmp::Reverse(score(&entry.cost)));
            for (site, entry) in sites
                .iter()
                .take(3)
                .filter(|(_, entry)| score(&entry.cost) > 0)
            {
                write!(f, " {label}=[{site} {}]", entry.cost)?;
            }
        }
        sites.sort_unstable_by_key(|(site, entry)| {
            (std::cmp::Reverse(entry.cost.calls), site.file, site.line)
        });
        for (site, entry) in sites.iter().take(3) {
            write!(f, " frequent=[{site} n={}] by_task=[", entry.cost.calls)?;
            let mut separator = "";
            for (name, count) in OWNER_NAMES.iter().zip(&entry.calls) {
                if *count != 0 {
                    write!(f, "{separator}{name}={count}")?;
                    separator = " ";
                }
            }
            write!(f, "]")?;
        }
        // Reuse the detached window. Busy account sync can otherwise hide
        // every mailbox lookup from the global call ranking.
        let mailbox = DbOwner::Mailbox as usize;
        if sites.len() > 3 && w.owners[mailbox].cost.calls != 0 {
            let rest = &mut sites[3..];
            rest.sort_unstable_by_key(|(site, entry)| {
                (
                    std::cmp::Reverse(entry.calls[mailbox]),
                    site.file,
                    site.line,
                )
            });
            for (site, entry) in rest.iter().take(3) {
                let count = entry.calls[mailbox];
                if count == 0 {
                    break;
                }
                write!(f, " mailbox_site=[{site} n={count}]")?;
            }
        }
        Ok(())
    }
}

impl Collector {
    fn update(&self, change: impl FnOnce(&mut Window)) {
        let Ok(mut window) = self.window.try_lock() else {
            self.dropped.fetch_add(1, Ordering::Relaxed);
            return;
        };
        change(&mut window);
        let Some(mut summary) = window.take_due(Instant::now()) else {
            return;
        };
        summary.dropped = self.dropped.swap(0, Ordering::Relaxed);
        drop(window);
        (self.emit)(summary);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DrainPhase {
    Gate,
    History,
    Foreground,
    Turn,
    Negotiate,
    Lease,
    Receipt,
    Delta,
    Entry,
    Retry,
    Control,
    ControlHave,
    ControlUpload,
    ControlHaveSend,
    ControlRecheck,
    Legacy,
    Dial,
}
const PHASE_COUNT: usize = DrainPhase::Dial as usize + 1;
pub(crate) enum DrainFailure {
    Stall,
    Resource,
    Transport,
}
const FAILURE_COUNT: usize = DrainFailure::Transport as usize + 1;
pub(crate) fn drain_phase(failure: DrainFailure, phase: DrainPhase) {
    if let Some(collector) = COLLECTOR.get() {
        collector.update(|w| {
            let count = &mut w.phases[failure as usize][phase as usize];
            *count = count.saturating_add(1);
        });
    }
}

/// One batch per writer guard. The caller releases the guard before
/// reporting, even when a later route write fails.
#[derive(Clone, Copy)]
pub(crate) enum ProofWriter {
    Peer,
    Snapshot,
}
const PROOF_WRITERS: [&str; ProofWriter::Snapshot as usize + 1] = ["peer", "snapshot"];

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub(crate) struct ProofWrites {
    pub(crate) display: u64,
    pub(crate) port: u64,
    pub(crate) other: u64,
}
impl ProofWrites {
    fn add(&mut self, writes: Self) {
        self.display = self.display.saturating_add(writes.display);
        self.port = self.port.saturating_add(writes.port);
        self.other = self.other.saturating_add(writes.other);
    }
    pub(crate) fn observe(self, writer: ProofWriter) {
        if self != Self::default()
            && let Some(collector) = COLLECTOR.get()
        {
            collector.update(|w| w.proof_writes[writer as usize].add(self));
        }
    }
}

/// One reason for each started broad control sweep. Record it in the
/// same collector update as the total, after coalescing and admission.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FullReplay {
    Startup,
    Repair,
    Network,
    Metadata,
    Authority,
    Directory,
    Sibling,
    Office,
    Coalesced,
    Busy,
    Overflow,
}
const FULL_REPLAY_LABELS: [&str; FullReplay::Overflow as usize + 1] = [
    "startup",
    "repair",
    "network",
    "metadata",
    "authority",
    "directory",
    "sibling",
    "office",
    "coalesced",
    "busy",
    "overflow",
];
impl FullReplay {
    pub(crate) fn observe(self) {
        if let Some(collector) = COLLECTOR.get() {
            collector.update(|w| w.record_full_replay(self));
        }
    }
}

/// One outcome per rejected cold publication read. Derive the aggregate
/// from these buckets so a dropped observation cannot split the two.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum PublicationRejection {
    Envelope,
    Body,
    Epoch,
    Source,
    Session,
    Shape,
}
const REJECTION_LABELS: [&str; PublicationRejection::Shape as usize + 1] =
    ["envelope", "body", "epoch", "source", "session", "shape"];

impl PublicationRejection {
    pub(crate) fn observe(self) {
        if let Some(collector) = COLLECTOR.get() {
            collector.update(|w| {
                let count = &mut w.publication_rejections[self as usize];
                *count = count.saturating_add(1);
            });
        }
    }
}

// Highest priority wins within a reply, independent of scope order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum WatchChange {
    Revision,
    Repeat,
    FirstSeen,
    Rewind,
    Epoch,
    Store,
}

// One successful zero-apply continuation has one terminal cause. Keep
// the aggregate and its partition on a single collector update.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GroupContinuation {
    RemotePrepare,
    LocalPrepare,
    Forward,
    Reverse,
    Both,
    Unknown,
}

/// Describe just the local checkout. Remote custody and delivery have
/// different owners. Keep each outcome and its subset in a single window.
#[derive(Clone, Copy)]
pub(crate) enum BudgetCursor {
    Empty,
    Kept,
    Refreshed,
    MissingPlan,
    Stale,
    Shared,
    Reopened,
}

impl BudgetCursor {
    pub(crate) fn observe(self) {
        if let Some(collector) = COLLECTOR.get() {
            collector.update(|w| w.record_budget_cursor(self));
        }
    }
}

pub(crate) enum Activity {
    Drain,
    Failed,
    Topology,
    Authority,
    DuplexProbe,
    Miss,
    Retry,
    Rejected,
    GroupMoreUnknown,
    Applied,
    GroupExchangeFailed,
    Ipc,
    Yielded,
    Success,
    Timeout,
    Gate,
    Membership,
    NoProgress,
    Store,
    Protocol,
    Resource,
    Capacity,
    Stale,
    SourceWake,
    Dirty,
    WatchChanged,
    WatchAbort,
    Explicit,
    WatchError,
    WatchDelta,
    WatchPaced,
    WatchCovered,
    WatchConsumed,
    WatchRevision,
    WatchRepeat,
    WatchFirstSeen,
    WatchRewind,
    WatchEpoch,
    WatchStore,
    ProbeClosedReused,
    ProbeClosedFresh,
    ProbeClosedReplacement,
    ProbeRedial,
    ProbeRecovered,
    MailboxDialFresh,
    MailboxDialReused,
    TimeoutDial,
    TimeoutHistory,
    TimeoutExchange,
    HistoricalSkip,
    HistoricalBackoff,
    HistoricalSpecFailed,
    HistoricalStandardFailed,
    HistoricalEvicted,
    HistoricalChanged,
    HistoricalReset,
    HistoricalNetwork,
    HistoricalSecond,
    HistoricalMature,
    HistoricalScheduled,
    HistoricalConnect,
    HistoricalConnectExpired,
    HistoricalSuccess,
    ProfileReused,
    ProfileRelayWakes,
    ProfileDirectKept,
    ProfileStart,
    ProfileRevision,
    ProfileBinding,
    ProfilePolicy,
    ProfileRevived,
    ProfileEndpoint,
    ProfileRelay,
    ProfilePairKept,
    ProfileAppended,
    ProfileNoHint,
    ProfileOriginalMissing,
    ProfileMismatch,
    ProfileScanDeferred,
    ProfileScanStale,
    ProfileScanHeaders,
    ProfileScanStaged,
    ProfileScanDropped,
    GroupDialBusy,
    RejectionPaused,
    RejectionRepeated,
    RejectionBusy,
    GroupCompleteZero,
    GroupLimitedZero,
    GroupRejectedZero,
    GroupMoreRemotePrepare,
    GroupMoreLocalPrepare,
    GroupMoreForward,
    GroupMoreReverse,
    GroupMoreBoth,
    GroupDialDeferred,
    HistoryMissing,
    HistoryUnknown,
    HistoryLocalChanged,
    HistoryRemoteChanged,
    HistoryCleared,
    HistorySkipped,
    SlowCachedHandshake,
    SlowCachedConnect,
    SlowHandshake,
    SlowConnect,
    DialDeadline,
    SlowRetryExpired,
    GroupProbeRetry,
    GroupDialTimeout,
    GroupDialIo,
    GroupAttemptTimeout,
    LeaseHistoryFull,
    LeaseReceiveFull,
    LeaseLocked,
    LeaseActive,
    LeaseDeadline,
    GroupWaitLocal,
    GroupWaitDial,
    GroupWaitProbe,
    GroupWaitForward,
    GroupWaitReverse,
    GroupWaitFinish,
    GroupWaitLegacy,
    PublicationMissing,
    PublicationReadError,
    PublicationAccepted,
    PublicationRefused,
    PublicationReserved,
    PublicationWriteError,
    PartialPublicationSaved,
    PartialPublicationDeclined,
    PartialPublicationLoaded,
    BudgetCursorEmpty,
    BudgetCursorKept,
    BudgetCursorReset,
    BudgetAccountEmpty,
    BudgetAccountKept,
    BudgetAccountReset,
    BudgetAccountAdvanced,
    BudgetAccountFinished,
    BudgetReplayAdvanced,
    BudgetReplayFinished,
    BudgetResetPlan,
    BudgetResetStale,
    BudgetResetShared,
    BudgetResetReopen,
    BudgetCursorRefreshed,
    AccountMiss,
    ControlMiss,
    DeliveryMiss,
    ProfileMiss,
    RangeSourceIds,
    RangeReceiverIds,
    RangeStarts,
    RangeExtendedPages,
    RangeEnds,
    RangeReset,
    ViewNew,
    ViewAbsent,
    ViewScopeMiss,
    ViewStampMiss,
    ViewInvalid,
    ViewRejectRepository,
    ViewRejectPolicy,
    ViewChangedDestructive,
    ViewChangedRoster,
    ViewChangedProofs,
    ViewChangedFiles,
    ViewChangedControls,
    ViewChangedReceipts,
    ViewChangedMembers,
    ViewDirectoryRefresh,
    MetaDirectoryRefresh,
    HistoryDirectoryRefresh,
    RelayDirectNameKept,
    RelaySourceNameKept,
    RelaySignatureReused,
    ViewReused,
    ViewNotCached,
    ViewChanged,
    ViewIneligible,
    ViewResumeMiss,
    ViewResumed,
    ViewPressure,
    ViewDisplaced,
    ViewSourceKept,
    PublicationProbe,
    ViewRetained,
    ReplayMetadata,
    ReplayNetwork,
    ReplayRoster,
    ReplayAvailability,
    ReplayMaintenance,
    ReplayPaced,
    ReplayComplete,
    ReplayMore,
    ReplayLimited,
    ReplayDeferred,
    ControlHistoryLimited,
    ReplayFull,
    ReplayQuiet,
    ReplayRetry,
    ReplayScoped,
    ReplayProbe,
    ReceiveDue,
    ReceiveSignal,
    ReceiveNetwork,
    ReceiveAvailable,
    ReceiveChannel,
    ReceiveRoute,
    ReceiveRepair,
    ReceiveCovered,
    ReceivePartial,
    DmLoaded,
    DmUnresolved,
    DmHeld,
    DmReceipt,
    DmUnopened,
    DmReceiptHeld,
    DmReceiptNoProof,
    DmReceiptOwn,
    DmReceiptRejected,
    DmReceiptMissing,
    DmReceiptMismatch,
    CustodyLiveChange,
    CustodyMigrationPage,
    CustodyGapPage,
    CustodyRepairPage,
    ConsentHit,
    ConsentMainChanged,
    ConsentPolicyChanged,
    ConsentRemoteChanged,
    ConsentFloorChanged,
    ConsentExpired,
    ConsentAbsent,
    ConsentLearned,
    ConsentPrepareMoved,
    ConsentUnscoped,
    ConsentPruned,
    ConsentEvicted,
    ConsentRechecked,
    ConsentWatchCoalesced,
    AccountFanoutComplete,
    AccountFanoutMore,
    AccountFanoutLimited,
    AccountFanoutDeferred,
    AccountRelayPrefixSkipped,
    AccountProbe,
    BudgetedAccountProbe,
    ProfileProbe,
    FileDmTargetProbe,
    FileDmPriorProbe,
    FileChunkProbe,
    FileGroupProbe,
    FileHistoryMissing,
    FileHistoryUnknown,
    FileHistoryLocalChanged,
    FileHistoryRemoteChanged,
    FileHistoryCleared,
    FileHistorySkipped,
    InboundHave,
    InboundRequest,
    InboundChunkMap,
    InboundChunkGet,
    InboundProbe,
    FramesHave,
    FramesRequest,
    FramesChunkMap,
    FramesChunkGet,
    FramesProbe,
    ChunkReplyAbsent,
    ChunkReplyEmpty,
    ChunkReplyAvailable,
    EmptyFirst,
    EmptyFile,
    EmptyRange,
    EmptyRepeat,
    EmptyLimit,
    PhonePages,
    PhoneBatches,
    PhoneKeys,
    PhoneLookups,
    PhoneDeferred,
    PhoneSamples,
    PhoneCapped,
    PhoneChanged,
    PhoneExpired,
    PhoneRetries,
    FileClearStore,
    FileClearEpoch,
    FileClearFirstSeen,
    FileClearUpper,
    FileClearRevision,
    FileClearReset,
    FileClearCursor,
    FileClearKept,
}
impl Activity {
    pub(crate) fn budget_cursor(had_cursor: bool, kept_cursor: bool) -> Self {
        // Store the subset instead of updating two counters across a window boundary.
        match (DbOwner::current(), had_cursor, kept_cursor) {
            (DbOwner::Account, _, true) => Self::BudgetAccountKept,
            (DbOwner::Account, true, false) => Self::BudgetAccountReset,
            (DbOwner::Account, false, false) => Self::BudgetAccountEmpty,
            (_, _, true) => Self::BudgetCursorKept,
            (_, true, false) => Self::BudgetCursorReset,
            (_, false, false) => Self::BudgetCursorEmpty,
        }
    }

    pub(crate) fn budget_page_progress(advanced: bool, complete: bool) -> Option<Self> {
        if !advanced {
            return None;
        }
        // Use the probe owner even for an empty terminal page. No probe
        // occurs in that case and progress must not increment its count.
        match (Self::publication_probe(true), complete) {
            (Self::BudgetedAccountProbe, false) => Some(Self::BudgetAccountAdvanced),
            (Self::BudgetedAccountProbe, true) => Some(Self::BudgetAccountFinished),
            (Self::ReplayProbe, false) => Some(Self::BudgetReplayAdvanced),
            (Self::ReplayProbe, true) => Some(Self::BudgetReplayFinished),
            _ => None,
        }
    }

    // One bucket per admission. Reconstruct the parent counts at formatting
    // time so contention or window rollover cannot split an observation.
    pub(crate) fn custody_miss() -> Self {
        match DbOwner::current() {
            DbOwner::Account => Self::AccountMiss,
            DbOwner::Control => Self::ControlMiss,
            DbOwner::Delivery => Self::DeliveryMiss,
            DbOwner::Profile => Self::ProfileMiss,
            _ => Self::Miss,
        }
    }

    pub(crate) fn publication_probe(budgeted: bool) -> Self {
        match (DbOwner::current(), budgeted) {
            (DbOwner::Account, true) => Self::BudgetedAccountProbe,
            (DbOwner::Account, false) => Self::AccountProbe,
            (DbOwner::Profile, _) => Self::ProfileProbe,
            (_, false) => Self::PublicationProbe,
            (_, true) => Self::ReplayProbe,
        }
    }

    pub(crate) fn group_zero(
        complete: bool,
        limited: bool,
        rejected: bool,
        pending: GroupContinuation,
    ) -> Self {
        if rejected {
            Self::GroupRejectedZero
        } else if complete {
            Self::GroupCompleteZero
        } else if limited {
            Self::GroupLimitedZero
        } else {
            match pending {
                GroupContinuation::RemotePrepare => Self::GroupMoreRemotePrepare,
                GroupContinuation::LocalPrepare => Self::GroupMoreLocalPrepare,
                GroupContinuation::Forward => Self::GroupMoreForward,
                GroupContinuation::Reverse => Self::GroupMoreReverse,
                GroupContinuation::Both => Self::GroupMoreBoth,
                GroupContinuation::Unknown => Self::GroupMoreUnknown,
            }
        }
    }
}
const ACTIVITY_COUNT: usize = Activity::FileClearKept as usize + 1;
/// Observe one successful participant SQL page, never the keys or digests.
pub(crate) fn range_page(lane: u8, prior: u64, ids: usize, more: bool) {
    if let Some(collector) = COLLECTOR.get() {
        collector.update(|w| w.range_page(lane, prior, ids, more));
    }
}

impl Window {
    fn record_budget_cursor(&mut self, cursor: BudgetCursor) {
        use BudgetCursor::*;
        let kept = matches!(cursor, Kept | Refreshed);
        self.record_activity(Activity::budget_cursor(!matches!(cursor, Empty), kept), 1);
        let detail = match cursor {
            Empty | Kept => return,
            Refreshed => Activity::BudgetCursorRefreshed,
            MissingPlan => Activity::BudgetResetPlan,
            Stale => Activity::BudgetResetStale,
            Shared => Activity::BudgetResetShared,
            Reopened => Activity::BudgetResetReopen,
        };
        self.record_activity(detail, 1);
    }

    fn record_file_clear(&mut self, reason: Activity, kept: bool) {
        self.record_activity(Activity::FileHistoryCleared, 1);
        self.record_activity(reason, 1);
        if kept {
            self.record_activity(Activity::FileClearKept, 1);
        }
    }

    fn record_watch_change(&mut self, change: WatchChange) {
        self.record_activity(Activity::WatchChanged, 1);
        self.record_activity(
            match change {
                WatchChange::Revision => Activity::WatchRevision,
                WatchChange::Repeat => Activity::WatchRepeat,
                WatchChange::FirstSeen => Activity::WatchFirstSeen,
                WatchChange::Rewind => Activity::WatchRewind,
                WatchChange::Epoch => Activity::WatchEpoch,
                WatchChange::Store => Activity::WatchStore,
            },
            1,
        );
    }

    fn record_full_replay(&mut self, reason: FullReplay) {
        self.record_activity(Activity::ReplayFull, 1);
        let count = &mut self.full_replays[reason as usize];
        *count = count.saturating_add(1);
    }

    fn record_chunk_reply(
        &mut self,
        reply: Activity,
        peer: impl Hash,
        file: impl Hash,
        slots: impl Hash,
    ) {
        if matches!(reply, Activity::ChunkReplyEmpty) {
            let seed = self.sites.hasher();
            let request = EmptyRequest {
                peer: seed.hash_one(peer),
                file: seed.hash_one(file),
                slots: seed.hash_one(slots),
            };
            let kind = self.observe_empty_request(request);
            self.record_activity(kind, 1);
        }
        self.record_activity(reply, 1);
    }

    fn observe_empty_request(&mut self, request: EmptyRequest) -> Activity {
        let mut known_peer = false;
        let mut known_file = false;
        for prior in self
            .empty_requests
            .iter()
            .filter(|p| p.peer == request.peer)
        {
            known_peer = true;
            if prior.file != request.file {
                continue;
            }
            if prior.slots == request.slots {
                return Activity::EmptyRepeat;
            }
            known_file = true;
        }
        if self.empty_requests.len() == 64 {
            return Activity::EmptyLimit;
        }
        self.empty_requests.push(request);
        if known_file {
            Activity::EmptyRange
        } else if known_peer {
            Activity::EmptyFile
        } else {
            Activity::EmptyFirst
        }
    }

    fn record_activity(&mut self, event: Activity, amount: u64) {
        let counter = &mut self.work[event as usize];
        *counter = counter.saturating_add(amount);
    }

    fn range_page(&mut self, lane: u8, prior: u64, ids: usize, more: bool) {
        let direction = match lane {
            0 => Activity::RangeSourceIds,
            1 => Activity::RangeReceiverIds,
            _ => return,
        };
        let mut add = |event: Activity, amount: u64| {
            let counter = &mut self.work[event as usize];
            *counter = counter.saturating_add(amount);
        };
        if ids != 0 {
            add(direction, ids as u64);
            add(
                if prior == 0 {
                    Activity::RangeStarts
                } else {
                    Activity::RangeExtendedPages
                },
                1,
            );
        }
        if !more {
            add(Activity::RangeEnds, 1);
        }
    }
}

/// Count actual removals separately from subsequent lookups of missing keys.
pub(crate) fn consent_removals(pruned: u64, evicted: u64) {
    if (pruned != 0 || evicted != 0)
        && let Some(collector) = COLLECTOR.get()
    {
        collector.update(|w| {
            w.record_activity(Activity::ConsentPruned, pruned);
            w.record_activity(Activity::ConsentEvicted, evicted);
        });
    }
}

// Keep the parent, cause and optional cursor observation in the same window.
pub(crate) fn file_history_clear(reason: impl FnOnce() -> Activity, kept: bool) {
    if let Some(collector) = COLLECTOR.get() {
        collector.update(|w| w.record_file_clear(reason(), kept));
    }
}

pub(crate) fn watch_changed(change: WatchChange) {
    if let Some(collector) = COLLECTOR.get() {
        collector.update(|w| w.record_watch_change(change));
    }
}

/// Classify successful sends in the same nonblocking update as their outcome.
pub(crate) fn chunk_reply_sent(
    reply: Activity,
    peer: impl Hash,
    file: impl Hash,
    slots: impl Hash,
) {
    if let Some(collector) = COLLECTOR.get() {
        collector.update(|w| w.record_chunk_reply(reply, peer, file, slots));
    }
}

/// One nonblocking observation per signed directory selection, including
/// any retry. Only counts leave the synchronous page.
#[derive(Clone, Copy, Default)]
pub(crate) struct PhoneHistoryWork {
    pub batches: u64,
    pub keys: u64,
    pub lookups: u64,
    pub deferred: u64,
    pub samples: u64,
    pub capped: u64,
    pub changed: u64,
    pub expired: u64,
    pub retries: u64,
}

impl PhoneHistoryWork {
    pub(crate) fn submit(self) {
        if let Some(collector) = COLLECTOR.get() {
            collector.update(|w| self.record(w));
        }
    }

    fn record(self, w: &mut Window) {
        w.record_activity(Activity::PhonePages, 1);
        w.record_activity(Activity::PhoneBatches, self.batches);
        w.record_activity(Activity::PhoneKeys, self.keys);
        w.record_activity(Activity::PhoneLookups, self.lookups);
        w.record_activity(Activity::PhoneDeferred, self.deferred);
        w.record_activity(Activity::PhoneSamples, self.samples);
        w.record_activity(Activity::PhoneCapped, self.capped);
        w.record_activity(Activity::PhoneChanged, self.changed);
        w.record_activity(Activity::PhoneExpired, self.expired);
        w.record_activity(Activity::PhoneRetries, self.retries);
    }
}

pub(crate) fn activity(event: Activity) {
    activity_count(event, 1);
}

pub(crate) fn activity_count(event: Activity, amount: u64) {
    if let Some(collector) = COLLECTOR.get() {
        collector.update(|w| w.record_activity(event, amount));
    }
}
/// Count a handled desktop dispatch without retaining its name or arguments.
pub fn ipc() {
    activity(Activity::Ipc);
}

#[cfg(test)]
thread_local! {
    // Observe the same boundary without installing a process-wide collector in tests.
    pub(crate) static LAST_SITE: std::cell::Cell<Option<&'static Location<'static>>> = const { std::cell::Cell::new(None) };
}

// The database callback is synchronous. Both samples run on the thread
// holding the connection, without identifying the thread or the account.
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn thread_cpu() -> Option<Duration> {
    let mut time = std::mem::MaybeUninit::<libc::timespec>::uninit();
    // SAFETY: clock_gettime writes one timespec to this aligned local on
    // success. The pointer never escapes and a failed call is not read.
    let value = unsafe {
        if libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, time.as_mut_ptr()) != 0 {
            return None;
        }
        time.assume_init()
    };
    Some(Duration::new(
        value.tv_sec.try_into().ok()?,
        value.tv_nsec.try_into().ok()?,
    ))
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn thread_cpu() -> Option<Duration> {
    None
}

pub(super) struct Measurement {
    observe_pager: bool,
    site: Site,
    start: Instant,
    wait_us: u64,
    cpu_start: Option<Duration>,
}
impl Measurement {
    #[track_caller]
    pub(super) fn begin() -> Option<Self> {
        #[cfg(test)]
        LAST_SITE.set(Some(Location::caller()));
        let collector = COLLECTOR.get()?;
        let location = Location::caller();
        Some(Self {
            observe_pager: collector
                .detail_windows
                .is_some_and(|n| n.load(Ordering::Relaxed) != 0),
            site: Site {
                file: location.file(),
                line: location.line(),
            },
            start: Instant::now(),
            wait_us: 0,
            cpu_start: None,
        })
    }
    pub(super) fn observe_pager(&self) -> bool {
        self.observe_pager
    }
    pub(super) fn acquired(mut self) -> Self {
        let acquired = Instant::now();
        self.wait_us = acquired
            .duration_since(self.start)
            .as_micros()
            .min(u64::MAX as u128) as u64;
        self.start = acquired;
        self.cpu_start = thread_cpu();
        self
    }
    pub(super) fn releasing(&self) -> (Instant, Option<u64>) {
        let release = Instant::now();
        let cpu = self
            .cpu_start
            .filter(|_| release.duration_since(self.start) >= SLOW_HOLD)
            .and_then(|start| thread_cpu()?.checked_sub(start))
            .and_then(|elapsed| elapsed.as_micros().try_into().ok());
        (release, cpu)
    }
    pub(super) fn finish(
        self,
        rows: u64,
        pages: Option<u64>,
        commit: Option<Duration>,
        (release, thread_cpu_us): (Instant, Option<u64>),
        cache: Option<(u64, u64)>,
        source_changed: bool,
    ) {
        let end = Instant::now();
        let us = end
            .duration_since(self.start)
            .as_micros()
            .min(u64::MAX as u128) as u64;
        if let Some(collector) = COLLECTOR.get() {
            let release_us = end
                .duration_since(release)
                .as_micros()
                .min(u64::MAX as u128) as u64;
            let commit_us = commit.map(|t| t.as_micros().min(u64::MAX as u128) as u64);
            let held_us = release
                .duration_since(self.start)
                .as_micros()
                .min(u64::MAX as u128) as u64;
            collector.update(|w| {
                w.observe_hold(SlowHold {
                    site: self.site,
                    owner: DbOwner::current(),
                    wait_us: self.wait_us,
                    held_us,
                    thread_cpu_us,
                    cache,
                    commit_us,
                    release_us,
                });
                w.record(self.site, rows, pages, us, self.wait_us);
                if self.observe_pager && source_changed {
                    w.record_source_change(self.site);
                }
                if let Some(cache) = cache {
                    w.record_pager(self.site, cache);
                }
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn zero_apply_turns_partition_the_total_once_even_when_flags_overlap() {
        let now = Instant::now();
        let mut w = Window::new(now);
        for complete in [false, true] {
            for limited in [false, true] {
                for rejected in [false, true] {
                    w.work[Activity::group_zero(
                        complete,
                        limited,
                        rejected,
                        GroupContinuation::Unknown,
                    ) as usize] += 1;
                }
            }
        }
        let text = w.take_due(now + INTERVAL).unwrap().to_string();
        assert!(text.contains("group_empty=8 group_applied=0"));
        assert!(text.contains(
            "group_complete_zero=2 group_more_zero=1 group_limited_zero=1 group_rejected_zero=4"
        ));
    }

    #[test]
    fn group_more_phases_are_sparse_and_reconcile_in_the_same_window() {
        use GroupContinuation::*;
        let now = Instant::now();
        let mut w = Window::new(now);
        for (index, cause) in [RemotePrepare, LocalPrepare, Forward, Reverse, Both, Unknown]
            .into_iter()
            .enumerate()
        {
            w.record_activity(
                Activity::group_zero(false, false, false, cause),
                index as u64 + 1,
            );
        }
        let text = w.take_due(now + INTERVAL).unwrap().to_string();
        assert!(text.contains("group_empty=21 group_applied=0"));
        assert!(text.contains("group_more_zero=21"));
        assert!(text.contains("group_more_remote_prepare=1"));
        assert!(text.contains("group_more_local_prepare=2"));
        assert!(text.contains("group_more_forward=3"));
        assert!(text.contains("group_more_reverse=4"));
        assert!(text.contains("group_more_both=5"));
        assert!(text.contains("group_more_unknown=6"));
        let quiet = w.take_due(now + INTERVAL * 2).unwrap().to_string();
        assert!(!quiet.contains("group_more_"));
        w.record_activity(Activity::GroupMoreForward, u64::MAX);
        w.record_activity(Activity::GroupMoreBoth, 1);
        let saturated = w.take_due(now + INTERVAL * 3).unwrap().to_string();
        assert!(saturated.contains(&format!("group_more_zero={}", u64::MAX)));
    }

    #[test]
    fn slow_hold_cpu_clock_excludes_queue_time_and_omits_unavailable_samples() {
        let mut m = Measurement {
            observe_pager: false,
            site: Site {
                file: "test.rs",
                line: 1,
            },
            start: Instant::now() - Duration::from_secs(1),
            wait_us: 0,
            cpu_start: None,
        }
        .acquired();
        assert!(m.wait_us >= 1_000_000);
        // Move the hold boundary without sleeping or relying on scheduler speed.
        m.start -= SLOW_HOLD;
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        assert!(m.releasing().1.is_some());
        m.cpu_start = Some(Duration::MAX);
        assert!(m.releasing().1.is_none());
        m.cpu_start = None;
        assert!(m.releasing().1.is_none());
    }

    #[test]
    fn group_page_reasons_are_sparse_and_expire_with_site_details() {
        let now = Instant::now();
        let mut w = Window::new(now);
        w.pager.group_pages[GroupPageReason::Files as usize] = 2;
        w.pager.group_pages[GroupPageReason::Repair as usize] = 1;
        let summary = w.take_due(now + INTERVAL).unwrap();
        let details = summary.pager_details();
        assert!(details.contains(" group_page_files=2 group_page_repair=1"));
        assert_eq!(details.matches(" group_page_").count(), 2);
        assert!(!summary.to_string().contains("group_page_"));
        assert!(
            !w.take_due(now + 2 * INTERVAL)
                .unwrap()
                .pager_details()
                .contains("group_page_")
        );
    }

    #[test]
    fn wrapper_page_counts_are_bounded_and_only_in_pager_details() {
        let now = Instant::now();
        let mut w = Window::new(now);
        w.pager.wrappers[0].record(WrapperLookup::default(), false);
        w.pager.wrappers[1].record(
            WrapperLookup {
                queried: true,
                invalidated: true,
            },
            true,
        );
        w.pager.wrappers[1].record(WrapperLookup::default(), true);
        let summary = w.take_due(now + INTERVAL).unwrap();
        let details = summary.pager_details();
        assert!(details.contains("wrapper_history=1 wrapper_history_sql=0 wrapper_history_invalidated=0 wrapper_history_deferred=0"));
        assert!(details.contains("wrapper_semantic=2 wrapper_semantic_sql=1 wrapper_semantic_invalidated=1 wrapper_semantic_deferred=2"));
        assert!(!summary.to_string().contains("wrapper_semantic="));
        assert!(
            !w.take_due(now + 2 * INTERVAL)
                .unwrap()
                .pager_details()
                .contains("wrapper_")
        );
    }

    #[test]
    fn pager_details_keep_cache_activity_separate_from_call_frequency() {
        let now = Instant::now();
        let mut w = Window::new(now);
        let site = Site {
            file: "/private/sync.rs",
            line: 1,
        };
        for n in 0..10 {
            w.record(site, 0, Some(0), 1, 0);
            if n != 0 {
                w.record_pager(site, (0, 0));
            }
        }
        for line in 2..=5 {
            let cold = Site { line, ..site };
            w.record(cold, 0, Some(0), 1, 0);
            w.record_pager(cold, (1, u64::from(line)));
        }
        let summary = w.take_due(now + INTERVAL).unwrap();
        let details = summary.pager_details();
        assert_eq!(
            details,
            "pager_measured=13 pager_quiet=9 pager_hits=4 pager_misses=14 pager_site=[sync.rs:5 n=5] pager_site=[sync.rs:4 n=4] pager_site=[sync.rs:3 n=3]"
        );
        assert!(summary.to_string().contains("frequent=[sync.rs:1 n=10]"));
        assert!(!summary.to_string().contains("pager_site"));
        assert!(
            summary
                .site_details()
                .0
                .iter()
                .all(|row| row.len() + details.len() < 7 * 1024)
        );
        assert_eq!(
            w.take_due(now + 2 * INTERVAL).unwrap().pager_details(),
            "pager_measured=0 pager_quiet=0 pager_hits=0 pager_misses=0"
        );
    }

    #[test]
    fn source_sites_rank_epoch_changes_independently_of_pager_writes() {
        let now = Instant::now();
        let mut w = Window::new(now);
        let derived = Site {
            file: "/private/recall/indexed.rs",
            line: 211,
        };
        w.record(derived, 500, Some(100), 1, 0);
        for line in 1..=6 {
            let source = Site {
                file: "/private/filebook/indexed.rs",
                line,
            };
            for _ in 0..line {
                w.record(source, 1, Some(0), 1, 0);
                w.record_source_change(source);
            }
        }
        let summary = w.take_due(now + INTERVAL).unwrap();
        let details = summary.pager_details();
        assert_eq!(details.matches("source_site=").count(), 5);
        assert!(details.contains(
            "source_site=[filebook_indexed.rs:6 n=6] source_site=[filebook_indexed.rs:5 n=5]"
        ));
        assert!(!details.contains("filebook_indexed.rs:1 "));
        assert!(!details.contains("recall"));
        assert!(!details.contains("private"));
        assert_eq!(derived.to_string(), "recall_indexed.rs:211");
        assert!(!summary.to_string().contains("source_site"));
        assert!(
            !w.take_due(now + 2 * INTERVAL)
                .unwrap()
                .pager_details()
                .contains("source_site")
        );
    }

    #[test]
    fn slow_hold_keeps_one_operation_together_and_resets() {
        let now = Instant::now();
        let mut w = Window::new(now);
        let sample = |line, held_us, commit_us, release_us| SlowHold {
            site: Site {
                file: "/private/sync.rs",
                line,
            },
            owner: DbOwner::Mailbox,
            wait_us: line.into(),
            held_us,
            thread_cpu_us: (line != 5).then_some(u64::from(line) * 100),
            cache: (line != 5).then_some((u64::from(line), 1)),
            commit_us,
            release_us,
        };
        w.observe_hold(sample(1, 99_999, None, 1));
        assert!(w.slow_hold.is_none());
        w.observe_hold(sample(2, 100_000, None, 2));
        assert!(w.slow_hold.is_some());
        w.observe_hold(sample(3, 200_000, Some(10), 3));
        w.observe_hold(sample(4, 150_000, Some(120_000), 800_000));
        let summary = w.take_due(now + INTERVAL).unwrap();
        assert!(
            summary
                .pager_details()
                .contains("slow_hits=3 slow_misses=1")
        );
        let text = summary.to_string();
        assert!(text.contains(
            "slow_hold=[sync.rs:3 owner=mailbox wait_us=3 held_us=200000 thread_cpu_us=300 commit_us=10 release_us=3]"
        ));
        assert!(text.contains("commit_max_us=120000 release_max_us=800000"));
        assert!(!text.contains("private"));
        assert!(w.slow_hold.is_none());
        w.observe_hold(sample(5, 110_000, None, 4));
        let summary = w.take_due(now + 2 * INTERVAL).unwrap();
        assert!(!summary.pager_details().contains("slow_hits"));
        let text = summary.to_string();
        assert!(text.contains("held_us=110000 release_us=4]"));
    }

    #[test]
    fn proof_writes_are_sparse_and_independent_of_sweep_admission() {
        let now = Instant::now();
        let mut window = Window::new(now);
        let peer = &mut window.proof_writes[ProofWriter::Peer as usize];
        peer.add(ProofWrites {
            port: 3,
            ..Default::default()
        });
        peer.add(ProofWrites {
            port: 5,
            ..Default::default()
        });
        window.proof_writes[ProofWriter::Snapshot as usize].add(ProofWrites {
            display: 2,
            other: 1,
            ..Default::default()
        });
        let summary = window.take_due(now + INTERVAL).unwrap().to_string();
        assert!(
            summary.contains(" proof_peer_port=8 proof_snapshot_display=2 proof_snapshot_other=1")
        );
        assert!(!summary.contains("proof_peer_display=") && !summary.contains("replay_full"));
        let quiet = window.take_due(now + INTERVAL * 2).unwrap().to_string();
        assert!(!quiet.contains(" proof_"));
        let all = ProofWrites {
            display: u64::MAX,
            port: u64::MAX,
            other: u64::MAX,
        };
        for writes in &mut window.proof_writes {
            writes.add(all);
            writes.add(all);
            assert_eq!(*writes, all);
        }
        let saturated = window.take_due(now + INTERVAL * 3).unwrap().to_string();
        assert_eq!(saturated.matches(" proof_").count(), 6);
        assert!(saturated.len() - quiet.len() <= 288);
    }

    #[test]
    fn control_replay_breakdown_tracks_started_sweeps_in_one_window() {
        let now = Instant::now();
        let mut window = Window::new(now);
        for cause in [
            FullReplay::Directory,
            FullReplay::Sibling,
            FullReplay::Sibling,
            FullReplay::Busy,
        ] {
            window.record_full_replay(cause);
        }
        let summary = window.take_due(now + INTERVAL).unwrap().to_string();
        assert!(summary.contains(" replay_full=4 "));
        assert!(
            summary.contains(" replay_full_directory=1 replay_full_sibling=2 replay_full_busy=1")
        );
        assert!(!summary.contains("replay_full_office="));
        let quiet = window.take_due(now + INTERVAL * 2).unwrap().to_string();
        assert!(!quiet.contains("replay_full"));
        window.full_replays.fill(u64::MAX);
        window.record_full_replay(FullReplay::Office);
        let saturated = window.take_due(now + INTERVAL * 3).unwrap().to_string();
        assert!(saturated.contains(&format!(" replay_full_office={}", u64::MAX)));
        assert_eq!(
            saturated.matches(" replay_full_").count(),
            FULL_REPLAY_LABELS.len()
        );
        assert!(saturated.len() - quiet.len() <= 512);
    }

    #[test]
    fn control_replay_counts_are_sparse_bounded_and_reset_with_the_window() {
        let now = Instant::now();
        let mut w = Window::new(now);
        w.work[Activity::ReplayMetadata as usize] = 1;
        w.work[Activity::ReplayNetwork as usize] = 2;
        w.work[Activity::ReplayRoster as usize] = 3;
        w.work[Activity::ReplayAvailability as usize] = 4;
        w.work[Activity::ReplayMaintenance as usize] = 5;
        w.record_activity(Activity::ReplayPaced, 2);
        w.work[Activity::ReplayComplete as usize] = 6;
        w.work[Activity::ReplayMore as usize] = 7;
        w.work[Activity::ReplayLimited as usize] = 8;
        w.work[Activity::ReplayDeferred as usize] = 9;
        w.work[Activity::ControlHistoryLimited as usize] = 10;
        w.work[Activity::ReplayFull as usize] = 11;
        w.work[Activity::ReplayQuiet as usize] = 12;
        w.work[Activity::ReplayRetry as usize] = 13;
        w.work[Activity::ReplayScoped as usize] = 14;
        w.work[Activity::ReplayProbe as usize] = 15;
        w.work[Activity::ReceiveDue as usize] = 16;
        w.work[Activity::ReceiveSignal as usize] = 17;
        w.work[Activity::ReceiveNetwork as usize] = 18;
        w.work[Activity::ReceiveAvailable as usize] = 19;
        w.work[Activity::ReceiveChannel as usize] = 20;
        w.work[Activity::ReceiveRoute as usize] = 21;
        w.work[Activity::ReceiveRepair as usize] = 22;
        w.work[Activity::AccountFanoutComplete as usize] = 23;
        w.work[Activity::AccountFanoutMore as usize] = 24;
        w.work[Activity::AccountFanoutLimited as usize] = 25;
        w.work[Activity::AccountFanoutDeferred as usize] = 26;
        w.record_activity(Activity::AccountRelayPrefixSkipped, 3);
        w.record_activity(Activity::AccountRelayPrefixSkipped, 5);
        DbOwner::Account.run(|| {
            w.record_activity(Activity::publication_probe(false), 17);
            w.record_activity(Activity::publication_probe(true), 10);
        });
        let text = w.take_due(now + INTERVAL).unwrap().to_string();
        assert!(text.contains("replay_metadata=1 replay_network=2 replay_roster=3 replay_availability=4 replay_maintenance=5 replay_paced=2"));
        assert!(text.contains("replay_complete=6 replay_more=7 replay_limited=8 replay_deferred=9 control_history_limited=10"));
        let quiet = w.take_due(now + INTERVAL * 2).unwrap().to_string();
        assert!(
            !quiet.contains("replay_")
                && !quiet.contains("control_history_limited")
                && !quiet.contains("receive_")
                && !quiet.contains("probe_replay=")
                && !quiet.contains("fanout_account_")
                && !quiet.contains("probe_account=")
                && !quiet.contains("probe_account_budgeted=")
                && !quiet.contains("probe_profile=")
        );
        assert!(text.contains(
            "replay_full=11 replay_quiet=12 replay_retry=13 replay_scoped=14 probe_replay=15"
        ));
        assert!(text.contains("receive_due=16 receive_signal=17 receive_network=18 receive_available=19 receive_channel=20 receive_route=21 receive_repair=22"));
        assert!(text.contains("probe_account=27 fanout_account_complete=23 fanout_account_more=24 fanout_account_limited=25 fanout_account_deferred=26"));
        assert!(text.contains(" probes=42 ") && text.contains(" probe_publication=42"));

        assert!(text.contains(" fanout_account_prefix_skipped=8 probe_account_budgeted=10 "));
        // Keep the same hard limit including the sparse owner fields.
        w.work[Activity::ReplayMetadata as usize..=Activity::ReceiveRepair as usize].fill(u64::MAX);
        w.work[Activity::AccountFanoutComplete as usize..=Activity::ProfileProbe as usize]
            .fill(u64::MAX);
        let saturated = w.take_due(now + INTERVAL * 3).unwrap().to_string();
        let n = u64::MAX;
        let extra = format!(
            " fanout_account_prefix_skipped={n} probe_account_budgeted={n} probe_profile={n}"
        );
        assert!(saturated.contains(&extra));
        assert!(saturated.contains(&format!(" probe_account={} ", u64::MAX)));
        let paced = format!(" replay_paced={n}");
        assert!(saturated.contains(&paced));
        assert_eq!(
            saturated.len(),
            quiet.len() + 1068 + extra.len() + paced.len()
        );
        assert!(saturated.len() < 1536);
    }

    #[test]
    fn receive_pass_coverage_is_sparse_and_bounded_separately_from_wakes() {
        let now = Instant::now();
        let mut window = Window::new(now);
        window.record_activity(Activity::ReceiveCovered, 3);
        window.record_activity(Activity::ReceivePartial, 2);
        let text = window.take_due(now + INTERVAL).unwrap().to_string();
        assert!(text.contains(" receive_covered=3 receive_partial=2"));
        assert!(!text.contains("receive_route=") && !text.contains("receive_repair="));
        let quiet = window.take_due(now + INTERVAL * 2).unwrap().to_string();
        assert!(!quiet.contains("receive_"));
        for event in [Activity::ReceiveCovered, Activity::ReceivePartial] {
            window.record_activity(event, u64::MAX);
        }
        let saturated = window.take_due(now + INTERVAL * 3).unwrap().to_string();
        let n = u64::MAX;
        let fields = format!(" receive_covered={n} receive_partial={n}");
        assert!(saturated.contains(&fields));
        assert_eq!(saturated.len(), quiet.len() + fields.len());
        assert!(fields.len() <= 74);
    }

    #[test]
    fn retained_dm_counters_are_sparse_and_reset_with_the_window() {
        let now = Instant::now();
        let mut window = Window::new(now);
        for (activity, n) in [
            (Activity::DmLoaded, 57),
            (Activity::DmUnresolved, 1),
            (Activity::DmHeld, 171),
            (Activity::DmReceipt, 2),
            (Activity::DmUnopened, 54),
            (Activity::DmReceiptHeld, 132),
            (Activity::DmReceiptNoProof, 3),
            (Activity::DmReceiptOwn, 4),
            (Activity::DmReceiptRejected, 5),
            (Activity::DmReceiptMissing, 6),
            (Activity::DmReceiptMismatch, 7),
        ] {
            window.record_activity(activity, n);
        }
        let text = window.take_due(now + INTERVAL).unwrap().to_string();
        assert!(
            text.contains(" dm_loaded=57 dm_unresolved=1 dm_held=171 dm_receipt=2 dm_unopened=54")
        );
        assert!(text.contains(" dm_receipt_held=132 dm_receipt_no_proof=3 dm_receipt_own=4 dm_receipt_rejected=5 dm_receipt_missing=6 dm_receipt_mismatch=7"));
        let quiet = window.take_due(now + 2 * INTERVAL).unwrap().to_string();
        assert!(!quiet.contains(" dm_"));
    }

    #[test]
    fn custody_misses_keep_one_total_across_owners_and_window_rollover() {
        let now = Instant::now();
        let mut w = Window::new(now);
        for (owner, count) in [
            (DbOwner::Account, 1),
            (DbOwner::Control, 2),
            (DbOwner::Delivery, 3),
            (DbOwner::Profile, 4),
            (DbOwner::Mailbox, 5),
        ] {
            owner.run(|| w.record_activity(Activity::custody_miss(), count));
        }
        let text = w.take_due(now + INTERVAL).unwrap().to_string();
        assert!(text.contains(" probes=0 misses=15 "));
        assert!(text.contains("miss_account=1 miss_control=2 miss_delivery=3 miss_profile=4"));
        w.record_activity(Activity::Miss, u64::MAX);
        DbOwner::Control.run(|| w.record_activity(Activity::custody_miss(), 1));
        let text = w.take_due(now + INTERVAL * 2).unwrap().to_string();
        assert!(text.contains(&format!(" misses={} ", u64::MAX)));
        assert!(
            text.split_ascii_whitespace()
                .any(|field| field == "miss_control=1")
                && !text.contains(" miss_account=")
        );
    }

    #[test]
    fn budget_cursor_counts_separate_empty_kept_and_reset_without_counting_probes() {
        let now = Instant::now();
        let mut w = Window::new(now);
        w.record_activity(Activity::budget_cursor(false, false), 1);
        w.record_activity(Activity::budget_cursor(true, true), 2);
        w.record_activity(Activity::budget_cursor(true, false), 3);
        let text = w.take_due(now + INTERVAL).unwrap().to_string();
        assert!(text.contains("budget_cursor_empty=1 budget_cursor_kept=2 budget_cursor_reset=3"));
        assert!(text.contains(" probes=0 ") && !text.contains("probe_publication="));
        w.record_activity(Activity::ViewReused, 1);
        let quiet = w.take_due(now + INTERVAL * 2).unwrap().to_string();
        assert!(!quiet.contains("budget_cursor_"));
        assert!(!quiet.contains("budget_account_"));
        assert!(!quiet.contains("budget_replay_"));
        DbOwner::Account.run(|| {
            w.record_activity(Activity::budget_cursor(false, false), 4);
            w.record_activity(Activity::budget_cursor(true, true), 5);
            w.record_activity(Activity::budget_cursor(true, false), 6);
            assert!(Activity::budget_page_progress(false, true).is_none());
            w.record_activity(Activity::budget_page_progress(true, false).unwrap(), 7);
            w.record_activity(Activity::budget_page_progress(true, true).unwrap(), 8);
        });
        DbOwner::Control.run(|| {
            w.record_activity(Activity::budget_cursor(true, true), 3);
            assert!(Activity::budget_page_progress(false, false).is_none());
            w.record_activity(Activity::budget_page_progress(true, false).unwrap(), 9);
            w.record_activity(Activity::budget_page_progress(true, true).unwrap(), 10);
        });
        DbOwner::Profile.run(|| {
            assert!(Activity::budget_page_progress(true, false).is_none());
        });
        let mixed = w.take_due(now + INTERVAL * 3).unwrap().to_string();
        assert!(mixed.contains("budget_cursor_empty=4 budget_cursor_kept=8 budget_cursor_reset=6"));
        assert!(
            mixed.contains("budget_account_empty=4 budget_account_kept=5 budget_account_reset=6")
        );
        assert!(mixed.contains("budget_account_advanced=7 budget_account_finished=8"));
        assert!(mixed.contains("budget_replay_advanced=9 budget_replay_finished=10"));
        assert!(mixed.contains(" probes=0 ") && !mixed.contains("probe_replay="));
        let n = u64::MAX;
        w.work[Activity::BudgetCursorEmpty as usize..=Activity::BudgetCursorReset as usize].fill(n);
        w.record_activity(Activity::BudgetAccountKept, 1);
        let saturated = w.take_due(now + INTERVAL * 4).unwrap().to_string();
        assert!(!saturated.contains("budget_account_advanced="));
        assert!(!saturated.contains("budget_account_finished="));
        assert!(!saturated.contains("budget_replay_"));
        let fields =
            format!(" budget_cursor_empty={n} budget_cursor_kept={n} budget_cursor_reset={n}");
        assert!(saturated.contains(&fields));
        assert!(fields.len() <= 128);
    }

    #[test]
    fn budget_cursor_reason_is_counted_with_its_owner_and_clears_on_rotation() {
        use BudgetCursor::*;
        let now = Instant::now();
        let mut w = Window::new(now);
        DbOwner::Account.run(|| {
            for outcome in [Empty, Kept, Refreshed, MissingPlan, Stale] {
                w.record_budget_cursor(outcome);
            }
        });
        DbOwner::Control.run(|| {
            w.record_budget_cursor(Shared);
            w.record_budget_cursor(Reopened);
        });
        let first = w.take_due(now + INTERVAL).unwrap().to_string();
        assert!(first.contains("budget_cursor_empty=1 budget_cursor_kept=2 budget_cursor_reset=4"));
        assert!(
            first.contains("budget_account_empty=1 budget_account_kept=2 budget_account_reset=2")
        );
        for label in ["plan", "stale", "shared", "reopen"] {
            assert!(first.contains(&format!(" budget_reset_{label}=1 ")));
        }
        assert!(first.contains(" budget_cursor_refreshed=1"));
        w.record_budget_cursor(Kept);
        let next = w.take_due(now + INTERVAL * 2).unwrap().to_string();
        assert!(!next.contains(" budget_reset_") && !next.contains(" budget_cursor_refreshed="));
    }

    #[test]
    fn watch_scheduling_counters_are_sparse_and_reset_between_windows() {
        let now = Instant::now();
        let mut w = Window::new(now);
        w.record_activity(Activity::SourceWake, 1);
        w.record_activity(Activity::Dirty, 2);
        for change in [
            WatchChange::Revision,
            WatchChange::Repeat,
            WatchChange::FirstSeen,
            WatchChange::Rewind,
            WatchChange::Epoch,
            WatchChange::Store,
        ] {
            w.record_watch_change(change);
        }
        w.record_activity(Activity::WatchDelta, 4);
        w.record_activity(Activity::WatchPaced, 1);
        w.record_activity(Activity::WatchCovered, 5);
        w.record_activity(Activity::WatchCovered, 1);
        w.record_activity(Activity::WatchConsumed, 2);
        let text = w.take_due(now + INTERVAL).unwrap().to_string();
        assert!(text.contains("drain_source_wake=1 drain_dirty=2 drain_watch_changed=6"));
        for label in [
            "revision",
            "repeat",
            "first_seen",
            "rewind",
            "epoch",
            "store",
        ] {
            assert!(text.contains(&format!("drain_watch_{label}=1")));
        }
        assert!(text.contains("drain_delta=4 drain_watch_paced=1 drain_watch_covered=6"));
        assert!(text.contains("drain_watch_consumed=2"));
        assert!(text.contains("drains=0 drain_failed=0"));
        let quiet = w.take_due(now + INTERVAL * 2).unwrap().to_string();
        assert!(!quiet.contains("drain_watch_") && !quiet.contains("drain_delta="));
        assert!(!quiet.contains("drain_source_wake=") && !quiet.contains("drain_dirty="));
    }

    #[test]
    fn custody_work_separates_live_changes_from_nonempty_pages_and_resets() {
        let now = Instant::now();
        let mut w = Window::new(now);
        w.record_activity(Activity::CustodyLiveChange, 17);
        w.record_activity(Activity::CustodyMigrationPage, 3);
        w.record_activity(Activity::CustodyGapPage, 2);
        w.record_activity(Activity::CustodyRepairPage, 1);
        let text = w.take_due(now + INTERVAL).unwrap().to_string();
        assert!(text.contains("custody_live_changes=17 custody_migration_pages=3 custody_gap_pages=2 custody_repair_pages=1"));
        let quiet = w.take_due(now + INTERVAL * 2).unwrap().to_string();
        assert!(!quiet.contains("custody_"));
        w.work[Activity::CustodyLiveChange as usize..=Activity::CustodyRepairPage as usize]
            .fill(u64::MAX);
        let saturated = w.take_due(now + INTERVAL * 3).unwrap().to_string();
        assert!(saturated.len() <= quiet.len() + 176);
    }

    #[test]
    fn consent_hint_counts_are_sparse_bounded_and_reset_with_the_window() {
        let now = Instant::now();
        let mut w = Window::new(now);
        w.work[Activity::ConsentHit as usize] = 1;
        w.work[Activity::ConsentMainChanged as usize] = 2;
        w.work[Activity::ConsentPolicyChanged as usize] = 3;
        w.work[Activity::ConsentRemoteChanged as usize] = 4;
        w.work[Activity::ConsentFloorChanged as usize] = 5;
        w.work[Activity::ConsentExpired as usize] = 6;
        w.work[Activity::ConsentAbsent as usize] = 7;
        w.work[Activity::ConsentLearned as usize] = 8;
        w.work[Activity::ConsentPrepareMoved as usize] = 9;
        w.work[Activity::ConsentUnscoped as usize] = 10;
        w.record_activity(Activity::ConsentPruned, 11);
        w.record_activity(Activity::ConsentEvicted, 12);
        w.record_activity(Activity::ConsentRechecked, 13);
        w.record_activity(Activity::ConsentWatchCoalesced, 14);
        let text = w.take_due(now + INTERVAL).unwrap().to_string();
        assert!(text.contains("consent_hit=1 consent_main_changed=2 consent_policy_changed=3"));
        assert!(text.contains("consent_pruned=11 consent_evicted=12 consent_rechecked=13"));
        assert!(text.contains("consent_watch_coalesced=14"));
        assert!(
            text.contains("consent_remote_changed=4 consent_floor_changed=5 consent_expired=6")
        );
        assert!(text.contains(
            "consent_absent=7 consent_learned=8 consent_prepare_moved=9 consent_unscoped=10"
        ));
        let quiet = w.take_due(now + INTERVAL * 2).unwrap().to_string();
        assert!(!quiet.contains("consent_"));
        w.work[Activity::ConsentHit as usize..=Activity::ConsentWatchCoalesced as usize]
            .fill(u64::MAX);
        let saturated = w.take_due(now + INTERVAL * 3).unwrap().to_string();
        let extra = format!(
            " consent_pruned={0} consent_evicted={0} consent_rechecked={0} consent_watch_coalesced={0}",
            u64::MAX
        );
        assert_eq!(saturated.len(), quiet.len() + 397 + extra.len());
        assert!(saturated.len() < 1024);
    }

    #[test]
    fn probe_intents_reconcile_and_colliding_sites_use_only_static_labels() {
        let now = Instant::now();
        let mut w = Window::new(now);
        w.work[Activity::DuplexProbe as usize] = 2;
        w.record_activity(Activity::publication_probe(false), 1);
        DbOwner::Profile.run(|| {
            w.record_activity(Activity::publication_probe(true), 1);
            w.record_activity(Activity::publication_probe(false), 1);
        });
        DbOwner::Control.run(|| w.record_activity(Activity::publication_probe(true), 7));
        DbOwner::Account.run(|| {
            w.record_activity(Activity::FileDmTargetProbe, 1);
            w.record_activity(Activity::FileDmPriorProbe, 2);
            w.record_activity(Activity::FileChunkProbe, 3);
            w.record_activity(Activity::FileGroupProbe, 1);
            w.record_activity(Activity::publication_probe(false), 6);
            w.record_activity(Activity::publication_probe(true), 5);
        });
        w.record_activity(Activity::HistoryMissing, 4);
        w.record_activity(Activity::FileHistoryMissing, 2);
        w.record_activity(Activity::FileHistoryUnknown, 3);
        w.record_activity(Activity::FileHistoryLocalChanged, 4);
        w.record_activity(Activity::FileHistoryRemoteChanged, 5);
        w.record_activity(Activity::FileHistoryCleared, 6);
        w.record_activity(Activity::FileHistorySkipped, 7);
        for file in [
            "/private/media_store/indexed.rs",
            r"C:\private\account_profile_data\indexed.rs",
            "/private/attachment_consent/indexed.rs",
            "/private/file_message_identity/indexed.rs",
            r"C:\private\file_consent_store\indexed.rs",
            "/private/selection/preparation.rs",
            r"C:\private\presentation\preparation.rs",
            "/private/unlisted/preparation.rs",
            "/private/repository/metadata.rs",
            r"C:\private\selection\metadata.rs",
            "/private/transcript_repository/metadata.rs",
            r"C:\private\unlisted\metadata.rs",
            "/private/unlisted/indexed.rs",
            "/private/privacy_sync/network.rs",
            r"C:\private\other\network.rs",
        ] {
            w.record(Site { file, line: 197 }, 0, None, 1, 0);
        }
        let summary = w.take_due(now + INTERVAL).unwrap();
        let text = summary.to_string();
        assert!(text.contains(" probes=30 "));
        assert!(text.contains(" probe_duplex=2 probe_publication=21 probe_file=7"));
        assert!(text.contains(" probe_replay=7 probe_account=11 probe_account_budgeted=5"));
        assert!(text.contains(" probe_profile=2"));
        assert!(text.contains(
            " probe_file_dm=3 probe_file_dm_prior=2 probe_file_chunks=3 probe_file_group=1"
        ));
        assert!(text.contains(" history_missing=6 history_unknown=3 history_local_changed=4 history_remote_changed=5 history_cleared=6 history_skipped=7"));
        assert!(text.contains(" file_history_missing=2 file_history_unknown=3 file_history_local_changed=4 file_history_remote_changed=5 file_history_cleared=6 file_history_skipped=7"));
        let (pages, omitted) = summary.site_details();
        assert_eq!(omitted, 0);
        let labels = pages.concat();
        assert!(!labels.contains("private") && !labels.contains("unlisted"));
        for name in [
            "participant_network.rs",
            "network.rs",
            "selection_preparation.rs",
            "presentation_preparation.rs",
            "preparation.rs",
            "event_metadata.rs",
            "selection_metadata.rs",
            "transcript_metadata.rs",
            "metadata.rs",
        ] {
            assert!(
                labels
                    .split(';')
                    .any(|row| row == format!("{name}:197,other=1"))
            );
        }
        for prefix in [
            "media_",
            "profile_",
            "consent_",
            "identity_",
            "file_consent_",
            "",
        ] {
            assert!(
                labels
                    .split(';')
                    .any(|row| row == format!("{prefix}indexed.rs:197,other=1"))
            );
        }
        w.work[Activity::DuplexProbe as usize] = u64::MAX;
        w.work[Activity::FileChunkProbe as usize] = 1;
        let text = w.take_due(now + 2 * INTERVAL).unwrap().to_string();
        assert!(text.contains(&format!(" probes={} ", u64::MAX)));
        assert!(!text.contains("probe_publication="));
        assert!(!text.contains("probe_profile="));
        assert!(!text.contains("probe_file_dm=") && !text.contains("file_history_"));
        let quiet = w.take_due(now + 3 * INTERVAL).unwrap().to_string();
        assert!(!quiet.contains("probe_file"));
        w.work[Activity::FileDmTargetProbe as usize..=Activity::FileHistorySkipped as usize]
            .fill(u64::MAX);
        w.record_activity(Activity::HistoryMissing, 1);
        let saturated = w.take_due(now + 4 * INTERVAL).unwrap().to_string();
        assert!(saturated.contains(&format!(" probe_file={} ", u64::MAX)));
        assert!(saturated.contains(&format!(" history_missing={} ", u64::MAX)));
        assert!(saturated.contains(&format!(" probe_file_dm={} ", u64::MAX)));
        // Ten sparse fields add 418 bytes. Existing totals add another 286.
        assert_eq!(saturated.len(), quiet.len() + 704);
        assert!(saturated.len() < 1024);
    }

    #[tokio::test]
    async fn chunk_replies_require_an_inbound_map_and_do_not_count_as_requests() {
        let now = Instant::now();
        let mut window = Window::new(now);
        let offered = Some(&[false, true][..]);
        assert!(InboundWork::chunk_reply(offered).is_none());
        InboundWork::Chunk
            .scope_with(
                async {
                    assert!(InboundWork::chunk_reply(offered).is_none());
                },
                |_| {},
            )
            .await;
        InboundWork::ChunkAvailability
            .scope_with(
                async {
                    for (answer, count) in [(None, 1), (Some(&[false, false][..]), 2), (offered, 3)]
                    {
                        window.record_activity(InboundWork::chunk_reply(answer).unwrap(), count);
                    }
                },
                |_| {},
            )
            .await;
        let text = window.take_due(now + INTERVAL).unwrap().to_string();
        assert!(text.contains(" chunk_reply_absent=1 chunk_reply_empty=2 chunk_reply_available=3"));
        assert!(!text.contains("frames_chunk") && !text.contains("inbound_chunk"));
        let quiet = window.take_due(now + 2 * INTERVAL).unwrap().to_string();
        assert!(!quiet.contains("chunk_reply_"));
        window.work[Activity::ChunkReplyAbsent as usize..=Activity::ChunkReplyAvailable as usize]
            .fill(u64::MAX);
        let saturated = window.take_due(now + 3 * INTERVAL).unwrap().to_string();
        let added = format!(
            " chunk_reply_absent={0} chunk_reply_empty={0} chunk_reply_available={0}",
            u64::MAX
        );
        assert_eq!(saturated.len(), quiet.len() + added.len());
    }

    #[test]
    fn empty_chunk_observations_separate_peers_files_and_ranges_then_expire() {
        let start = Instant::now();
        let mut window = Window::new(start);
        let range = (123456u64, 7, 2);
        let record = |w: &mut Window, peer, file, slots| {
            w.record_chunk_reply(Activity::ChunkReplyEmpty, peer, file, slots);
        };
        window.record_chunk_reply(Activity::ChunkReplyAvailable, 1, 0, range);
        window.record_chunk_reply(Activity::ChunkReplyAbsent, 1, 0, range);
        assert_eq!(window.empty_requests.capacity(), 0);
        record(&mut window, 1, 0, range);
        record(&mut window, 2, 0, range);
        record(&mut window, 1, 0, (123456, 8, 2));
        record(&mut window, 1, 0, (123456, 7, 1));
        record(&mut window, 1, 0, (123457, 7, 2));
        for file in 1..=60 {
            record(&mut window, 1, file, range);
        }
        assert_eq!(window.empty_requests.len(), 64);
        // Preserve existing matches after saturation without admitting new keys.
        record(&mut window, 1, 0, range);
        record(&mut window, 1, 60, range);
        let summary = window.take_due(start + INTERVAL).unwrap();
        assert_eq!(summary.window.empty_requests.capacity(), 0);
        let line = summary.to_string();
        assert!(line.contains(" chunk_reply_empty=67 "));
        assert!(line.contains(" chunk_empty_first=2 chunk_empty_file=59 chunk_empty_range=3 chunk_empty_repeat=1 chunk_empty_limit=2"));
        assert!(!line.contains("123456") && !line.contains("123457"));
        assert_eq!(window.empty_requests.capacity(), 0);
        record(&mut window, 1, 0, range);
        let line = window.take_due(start + 2 * INTERVAL).unwrap().to_string();
        assert!(line.contains(" chunk_empty_first=1"));
        assert!(!line.contains("chunk_empty_repeat"));
        window.work[Activity::EmptyFirst as usize..=Activity::EmptyLimit as usize].fill(u64::MAX);
        let full = window.take_due(start + 3 * INTERVAL).unwrap().to_string();
        let quiet = window.take_due(start + 4 * INTERVAL).unwrap().to_string();
        assert_eq!(full.len(), quiet.len() + 195);
        assert!(!quiet.contains("chunk_empty_"));
    }

    #[tokio::test]
    async fn inbound_frame_counts_are_sparse_subsets_of_the_same_guard_totals() {
        let now = Instant::now();
        let records = std::cell::RefCell::new(Window::new(now));
        let site = Site {
            file: "/private/lookup.rs",
            line: 7,
        };
        DbOwner::Inbound
            .scope(async {
                for (kind, guards) in [
                    (InboundWork::Have, 1),
                    (InboundWork::Request, 3),
                    (InboundWork::Chunk, 2),
                    (InboundWork::ChunkAvailability, 4),
                    (InboundWork::ChunkAvailability, 0),
                    (InboundWork::Probe, 0),
                    (InboundWork::Probe, 1),
                ] {
                    kind.scope_with(
                        async {
                            for _ in 0..guards {
                                tokio::task::yield_now().await;
                                records.borrow_mut().record(site, 0, Some(0), 1, 0);
                            }
                            DbOwner::Mailbox
                                .run(|| records.borrow_mut().record(site, 0, Some(0), 1, 0));
                        },
                        |frame| records.borrow_mut().record_activity(frame, 1),
                    )
                    .await;
                }
                records.borrow_mut().record(site, 0, Some(0), 1, 0);
            })
            .await;
        let mut window = records.into_inner();
        let summary = window.take_due(now + INTERVAL).unwrap();
        let text = summary.to_string();
        assert!(text.contains("inbound_have=1 inbound_request=3 inbound_chunk=6 inbound_probe=1"));
        assert!(text.contains("frames_have=1 frames_request=1 frames_chunk=3 frames_probe=2"));
        assert!(text.contains(
            "inbound_chunk_map=4 inbound_chunk_get=2 frames_chunk_map=2 frames_chunk_get=1"
        ));
        assert!(text.contains("db_inbound=[calls=12 "));
        assert!(text.contains("db_mailbox=[calls=7 "));
        let (pages, omitted) = summary.site_details();
        assert_eq!(pages, ["lookup.rs:7,inbound=12,mailbox=7;"]);
        assert_eq!(omitted, 0);
        let quiet = window.take_due(now + 2 * INTERVAL).unwrap().to_string();
        assert!(!quiet.contains("inbound_"));
        assert!(!quiet.contains("frames_"));
        window.work[Activity::InboundHave as usize..=Activity::FramesProbe as usize].fill(u64::MAX);
        let saturated = window.take_due(now + 3 * INTERVAL).unwrap().to_string();
        let expected = format!(
            " inbound_have={0} inbound_request={0} inbound_chunk={0} inbound_probe={0} frames_have={0} frames_request={0} frames_chunk={0} frames_probe={0} inbound_chunk_map={0} inbound_chunk_get={0} frames_chunk_map={0} frames_chunk_get={0}",
            u64::MAX
        );
        assert_eq!(saturated.len(), quiet.len() + expected.len());
    }

    #[test]
    fn file_clear_reasons_share_the_parent_window() {
        let now = Instant::now();
        let mut w = Window::new(now);
        for cause in [
            Activity::FileClearStore,
            Activity::FileClearEpoch,
            Activity::FileClearFirstSeen,
            Activity::FileClearUpper,
            Activity::FileClearRevision,
            Activity::FileClearReset,
            Activity::FileClearCursor,
        ] {
            w.record_file_clear(cause, false);
        }
        w.record_file_clear(Activity::FileClearStore, true);
        let text = w.take_due(now + INTERVAL).unwrap().to_string();
        assert!(text.contains(" history_cleared=8 "));
        assert!(text.contains(" file_history_cleared=8 "));
        assert!(text.contains(" file_clear_store=2 file_clear_epoch=1 file_clear_first_seen=1 file_clear_upper=1 file_clear_revision=1 file_clear_reset=1 file_clear_cursor=1 file_clear_kept=1"));
        let quiet = w.take_due(now + 2 * INTERVAL).unwrap().to_string();
        assert!(!quiet.contains("file_clear_"));
        w.work[Activity::FileClearStore as usize..=Activity::FileClearKept as usize].fill(u64::MAX);
        let saturated = w.take_due(now + 3 * INTERVAL).unwrap().to_string();
        assert_eq!(saturated.len(), quiet.len() + 312);
    }

    #[test]
    fn detailed_sites_reconcile_owners_and_bound_unlisted_calls() {
        let now = Instant::now();
        let mut w = Window::new(now);
        let site = Site {
            file: "/private/lookup.rs",
            line: 7,
        };
        w.record(site, 0, None, 1, 0);
        DbOwner::Inbound.run(|| w.record(site, 0, None, 1, 0));
        let summary = w.take_due(now + INTERVAL).unwrap();
        assert!(!summary.to_string().contains("site_calls="));
        let (pages, omitted) = summary.site_details();
        assert_eq!(pages, ["lookup.rs:7,other=1,inbound=1;"]);
        assert_eq!(omitted, 0);
        assert!(summary.to_string().contains("frequent=[lookup.rs:7 n=2]"));
        for line in 0..1100 {
            w.record(Site { line, ..site }, 0, None, 1, 0);
        }
        let (pages, tail) = w.take_due(now + 2 * INTERVAL).unwrap().site_details();
        assert_eq!(pages.len(), 2);
        assert!(
            pages
                .iter()
                .all(|p| p.len() <= 6 * 1024 && p.ends_with(';') && !p.contains("private"))
        );
        assert!(tail > 1100 - LIMIT as u64);
        assert_eq!(pages.concat().matches(';').count() as u64 + tail, 1100);
    }

    #[test]
    fn mailbox_sites_exclude_global_leaders_and_count_only_mailbox_calls() {
        let now = Instant::now();
        let mut w = Window::new(now);
        for line in 1..=7 {
            let site = Site {
                file: "/private/lookup.rs",
                line,
            };
            for _ in 0..(8 - line) {
                DbOwner::Mailbox.run(|| w.record(site, 0, None, 1, 0));
            }
            DbOwner::Account.run(|| w.record(site, 0, None, 1, 0));
        }
        let text = w.take_due(now + INTERVAL).unwrap().to_string();
        assert_eq!(text.matches(" mailbox_site=").count(), 3);
        assert!(text.contains("mailbox_site=[lookup.rs:4 n=4] mailbox_site=[lookup.rs:5 n=3] mailbox_site=[lookup.rs:6 n=2]"));
        assert!(!text.contains("private"));
        w.record(
            Site {
                file: "lookup.rs",
                line: 8,
            },
            0,
            None,
            1,
            0,
        );
        assert!(
            !w.take_due(now + 2 * INTERVAL)
                .unwrap()
                .to_string()
                .contains("mailbox_site=")
        );
    }

    #[test]
    fn recovery_lanes_have_exclusive_labels() {
        for (owner, name) in [
            (DbOwner::Custody, "custody"),
            (DbOwner::Control, "control"),
            (DbOwner::Target, "target"),
            (DbOwner::Sweep, "sweep"),
            (DbOwner::Retry, "retry"),
            (DbOwner::FileReceive, "file_receive"),
            (DbOwner::GroupFile, "group_file"),
        ] {
            DbOwner::Recovery.run(|| {
                owner.run(|| assert_eq!(OWNER_NAMES[DbOwner::current() as usize], name));
                assert_eq!(DbOwner::current(), DbOwner::Recovery);
            });
        }
    }

    #[test]
    fn shared_site_counts_each_owner_once_and_separates_wait_from_work() {
        let now = Instant::now();
        let mut w = Window::new(now);
        let site = Site {
            file: "/private/sync.rs",
            line: 7,
        };
        DbOwner::Recovery.run(|| {
            for _ in 0..6 {
                w.record(site, 0, Some(0), 1, 4);
            }
            DbOwner::Maintenance.run(|| w.record(site, 2, Some(1), 20, 50));
            w.record(site, 0, Some(0), 1, 0);
        });
        for line in 8..12 {
            w.record(Site { line, ..site }, 3, Some(10), 100, 0);
        }
        let text = w.take_due(now + INTERVAL).unwrap().to_string();
        assert!(text.contains("sql=[calls=12 rows=14 pages=41 us=427 max_us=100]"));
        assert!(text.contains(
            "db_recovery=[calls=7 rows=0 pages=0 us=7 max_us=1 wait_us=24 wait_max_us=4]"
        ));
        assert!(text.contains(
            "db_maintenance=[calls=1 rows=2 pages=1 us=20 max_us=20 wait_us=50 wait_max_us=50]"
        ));
        assert!(text.contains("db_other=[calls=4 "));
        assert!(text.contains("frequent=[sync.rs:7 n=8] by_task=[recovery=7 maintenance=1]"));
        assert!(!text.contains("private"));
        assert!(!text.contains("db_profile="));
        assert!(
            !w.take_due(now + 2 * INTERVAL)
                .unwrap()
                .to_string()
                .contains("db_")
        );
    }

    #[test]
    fn mailbox_transport_total_shares_the_phase_window_and_excludes_stalls() {
        let now = Instant::now();
        let mut w = Window::new(now);
        let phases = &mut w.phases[DrainFailure::Transport as usize];
        phases[DrainPhase::Dial as usize] = 1;
        phases[DrainPhase::History as usize] = 2;
        phases[DrainPhase::ControlHave as usize] = 3;
        w.phases[DrainFailure::Stall as usize][DrainPhase::Lease as usize] = 4;
        w.phases[DrainFailure::Resource as usize][DrainPhase::Entry as usize] = 5;
        w.work[Activity::ProbeClosedReused as usize] = 1;
        w.work[Activity::ProbeClosedFresh as usize] = 2;
        w.work[Activity::ProbeClosedReplacement as usize] = 3;
        w.work[Activity::ProbeRedial as usize] = 4;
        w.work[Activity::ProbeRecovered as usize] = 5;
        w.work[Activity::MailboxDialFresh as usize] = 6;
        w.work[Activity::MailboxDialReused as usize] = 7;
        let text = w.take_due(now + INTERVAL).unwrap().to_string();
        assert!(text.contains(" drain_probe_closed_reused=1 "));
        assert!(text.contains(" drain_probe_closed_fresh=2 "));
        assert!(text.contains(" drain_probe_closed_replacement=3 "));
        assert!(text.contains(" drain_probe_redial=4 "));
        assert!(text.contains(" drain_probe_recovered=5 "));
        assert!(text.contains(" drain_dial_fresh=6 "));
        assert!(text.contains(" drain_dial_reused=7 "));
        assert!(text.contains(" drain_transport=6 "));
        assert!(text.contains(" drain_transport_dial=1"));
        assert!(text.contains(" drain_transport_history=2"));
        assert!(text.contains(" drain_transport_control_have=3"));
        assert!(!text.contains(" drain_transport_lease="));
        assert!(!text.contains(" drain_transport_entry="));
        let phases = &mut w.phases[DrainFailure::Transport as usize];
        phases[DrainPhase::Receipt as usize] = u64::MAX;
        phases[DrainPhase::Retry as usize] = 1;
        let text = w.take_due(now + INTERVAL * 2).unwrap().to_string();
        assert!(text.contains(&format!(" drain_transport={}", u64::MAX)));
        assert!(!text.contains(" drain_transport_dial="));
        assert!(!text.contains(" drain_probe_"));
    }

    #[test]
    fn group_transport_total_excludes_local_pressure_and_outer_deadlines() {
        let now = Instant::now();
        let mut w = Window::new(now);
        w.work[Activity::GroupDialTimeout as usize] = 2;
        w.work[Activity::GroupDialIo as usize] = 3;
        w.work[Activity::GroupExchangeFailed as usize] = 4;
        w.work[Activity::GroupProbeRetry as usize] = 1;
        w.work[Activity::GroupDialBusy as usize] = 7;
        w.work[Activity::GroupAttemptTimeout as usize] = 5;
        w.work[Activity::GroupWaitDial as usize] = 2;
        w.work[Activity::GroupWaitFinish as usize] = 3;
        w.work[Activity::LeaseHistoryFull as usize] = 1;
        w.work[Activity::LeaseDeadline as usize] = 2;
        let text = w.take_due(now + INTERVAL).unwrap().to_string();
        assert!(text.contains("group_transport_failed=9 "));
        assert!(text.contains("group_wait_dial=2 group_wait_finish=3"));
        assert!(text.contains("drain_lease_history_full=1 drain_lease_deadline=2"));
        assert!(!text.contains("drain_lease_locked="));
        assert!(text.contains(
            "group_dial_timeout=2 group_dial_io=3 group_exchange_failed=4 group_attempt_timeout=5"
        ));
        w.work[Activity::GroupDialIo as usize] = u64::MAX;
        w.work[Activity::GroupExchangeFailed as usize] = 1;
        let text = w.take_due(now + INTERVAL * 2).unwrap().to_string();
        assert!(text.contains(&format!("group_transport_failed={}", u64::MAX)));
        assert!(!text.contains("group_dial_timeout="));
        assert!(!text.contains("group_attempt_timeout="));
        assert!(!text.contains("group_wait_"));
        assert!(!text.contains("drain_lease_"));
    }

    #[test]
    fn view_validation_evidence_is_sparse_and_independent_of_checkout_counts() {
        let now = Instant::now();
        let mut w = Window::new(now);
        w.record_activity(Activity::ViewRejectPolicy, 1);
        w.record_activity(Activity::ViewChangedControls, 2);
        w.record_activity(Activity::ViewChangedFiles, 1);
        w.record_activity(Activity::ViewDirectoryRefresh, 3);
        w.record_activity(Activity::MetaDirectoryRefresh, 4);
        w.record_activity(Activity::HistoryDirectoryRefresh, 5);
        let text = w.take_due(now + INTERVAL).unwrap().to_string();
        assert!(
            text.contains(" view_reject_policy=1 view_changed_files=1 view_changed_controls=2")
        );
        assert!(text.contains(
            " view_directory_refresh=3 meta_directory_refresh=4 history_directory_refresh=5"
        ));
        assert!(!text.contains("view_changed="));
        assert!(!text.contains("view_invalid="));
        let next = w.take_due(now + 2 * INTERVAL).unwrap().to_string();
        assert!(!next.contains("view_changed_") && !next.contains("view_reject_"));
        assert!(!next.contains("directory_refresh="));
    }

    #[test]
    fn relay_staging_counters_are_sparse_and_independent_of_proof_writes() {
        let now = Instant::now();
        let mut w = Window::new(now);
        w.record_activity(Activity::RelayDirectNameKept, 6);
        w.record_activity(Activity::RelaySourceNameKept, 2);
        w.record_activity(Activity::RelaySourceNameKept, 5);
        w.record_activity(Activity::RelaySignatureReused, u64::MAX);
        w.record_activity(Activity::RelaySignatureReused, 1);
        let text = w.take_due(now + INTERVAL).unwrap().to_string();
        assert!(text.contains(" relay_direct_name_kept=6 relay_source_name_kept=7 "));
        assert!(text.contains(&format!(" relay_signature_reused={}", u64::MAX)));
        assert!(!text.contains(" proof_snapshot_") && !text.contains(" proof_peer_"));
        let next = w.take_due(now + 2 * INTERVAL).unwrap().to_string();
        assert!(!next.contains("relay_direct_name_kept="));
        assert!(!next.contains("relay_source_name_kept="));
        assert!(!next.contains("relay_signature_reused="));
    }

    #[test]
    fn range_pages_separate_committed_ids_from_sql_changes_and_view_counts() {
        let now = Instant::now();
        let mut w = Window::new(now);
        w.range_page(0, 0, 32, true);
        w.range_page(0, 32, 7, false);
        w.range_page(1, 0, 3, true);
        w.range_page(1, 3, 0, false);
        w.range_page(2, 0, 4, false);
        w.work[Activity::ViewReused as usize] = 5;
        w.record_activity(Activity::ViewSourceKept, 2);
        let text = w.take_due(now + INTERVAL).unwrap().to_string();
        assert!(text.contains("range_source_ids=39 range_receiver_ids=3 range_starts=2 range_extended_pages=1 range_ends=2 view_reused=5"));
        assert!(!text.contains("view_absent="));
        assert!(text.contains(" view_source_kept=2") && !text.contains("view_displaced="));
        w.range_page(0, 0, 0, false);
        let text = w.take_due(now + INTERVAL * 2).unwrap().to_string();
        assert!(text.contains("range_ends=1"));
        assert!(!text.contains("view_source_kept="));
        assert!(!text.contains("range_source_ids=") && !text.contains("range_starts="));
    }

    #[test]
    fn profile_append_causes_are_sparse_and_distinct_from_relay_misses() {
        let now = Instant::now();
        let mut w = Window::new(now);
        w.work[Activity::ProfileNoHint as usize] = 2;
        w.work[Activity::ProfileOriginalMissing as usize] = 3;
        w.work[Activity::ProfileMismatch as usize] = 4;
        w.work[Activity::ProfileAppended as usize] = 9;
        w.record_activity(Activity::ProfileRelayWakes, 1);
        w.record_activity(Activity::ProfileDirectKept, 16);
        let causes = [
            (Activity::ProfileStart, "profile_start"),
            (Activity::ProfileRevision, "profile_revision"),
            (Activity::ProfileBinding, "profile_binding"),
            (Activity::ProfilePolicy, "profile_policy"),
            (Activity::ProfileRevived, "profile_revived"),
            (Activity::ProfileEndpoint, "profile_endpoint"),
            (Activity::ProfileRelay, "profile_relay"),
            (Activity::ProfilePairKept, "profile_pair_kept"),
            (Activity::ProfileScanDeferred, "profile_scan_deferred"),
            (Activity::ProfileScanStale, "profile_scan_stale"),
            (Activity::ProfileScanHeaders, "profile_scan_headers"),
            (Activity::ProfileScanStaged, "profile_scan_staged"),
            (Activity::ProfileScanDropped, "profile_scan_dropped"),
        ];
        let mut labels = Vec::new();
        for (index, (cause, name)) in causes.into_iter().enumerate() {
            w.record_activity(cause, (index + 1) as u64);
            labels.push(name);
        }
        let text = w.take_due(now + INTERVAL).unwrap().to_string();
        assert!(text.contains("profile_no_hint=2 profile_original_missing=3 profile_mismatch=4"));
        assert!(text.contains("profile_appended=9"));
        assert!(text.contains("profile_relay_wakes=1 profile_direct_kept=16"));
        assert!(!text.contains("publication_missing="));
        assert!(text.len() < 1536);
        let quiet = w.take_due(now + 2 * INTERVAL).unwrap().to_string();
        assert!(!quiet.contains("profile_relay_wakes") && !quiet.contains("profile_direct_kept"));
        for (index, name) in labels.iter().enumerate() {
            assert!(text.contains(&format!(" {name}={}", index + 1)));
            assert!(!quiet.contains(&format!(" {name}=")));
        }
    }

    #[test]
    fn phone_directory_work_is_sparse_and_retires_with_the_window() {
        let now = Instant::now();
        let mut window = Window::new(now);
        let work = PhoneHistoryWork {
            batches: 8,
            keys: 1024,
            lookups: 2,
            deferred: 5,
            samples: 1,
            ..Default::default()
        };
        work.record(&mut window);
        work.record(&mut window);
        let text = window.take_due(now + INTERVAL).unwrap().to_string();
        assert!(text.contains("phone_pages=2 phone_batches=16 phone_keys=2048 phone_lookups=4 phone_deferred=10 phone_samples=2"));
        assert!(!text.contains("phone_capped="));
        PhoneHistoryWork {
            capped: 1,
            changed: 2,
            expired: 1,
            retries: 1,
            ..Default::default()
        }
        .record(&mut window);
        let next = window.take_due(now + INTERVAL * 2).unwrap().to_string();
        assert!(next.contains(
            "phone_pages=1 phone_capped=1 phone_changed=2 phone_expired=1 phone_retries=1"
        ));
        assert!(!next.contains("phone_keys="));
    }

    #[test]
    fn partial_publication_counts_are_sparse_and_reset_each_window() {
        let now = Instant::now();
        let mut w = Window::new(now);
        w.work[Activity::PublicationMissing as usize] = 5;
        w.work[Activity::PartialPublicationSaved as usize] = 3;
        w.work[Activity::PartialPublicationDeclined as usize] = 4;
        w.work[Activity::PartialPublicationLoaded as usize] = 2;
        let text = w.take_due(now + INTERVAL).unwrap().to_string();
        assert!(text.contains("partial_saved=3 partial_declined=4 partial_loaded=2"));
        assert!(text.contains("publication_missing=5"));
        assert!(!text.contains("publication_accepted="));
        assert!(text.len() < 1536);

        w.work[Activity::PartialPublicationLoaded as usize] = 1;
        let next = w.take_due(now + INTERVAL * 2).unwrap().to_string();
        assert!(next.contains("partial_loaded=1"));
        assert!(!next.contains("partial_saved="));
        assert!(!next.contains("partial_declined="));
    }

    #[test]
    fn window_is_bounded_redacted_and_keeps_write_and_latency_outliers() {
        let now = Instant::now();
        let mut w = Window::new(now);
        for line in 0..=LIMIT {
            w.record(
                Site {
                    file: "/Users/private/src/scope.rs",
                    line: line as u32,
                },
                1,
                Some(if line == 2 { 99 } else { 0 }),
                if line == 9 { 50000 } else { 1 },
                0,
            );
        }
        assert_eq!(w.sites.len(), LIMIT);
        assert!(
            w.take_due(now + INTERVAL - Duration::from_millis(1))
                .is_none()
        );
        w.phases[DrainFailure::Stall as usize][DrainPhase::Delta as usize] = 2;
        w.phases[DrainFailure::Resource as usize][DrainPhase::Lease as usize] = 1;
        w.phases[DrainFailure::Stall as usize][DrainPhase::ControlHave as usize] = 3;
        w.phases[DrainFailure::Stall as usize][DrainPhase::ControlHaveSend as usize] = 5;
        w.phases[DrainFailure::Stall as usize][DrainPhase::ControlRecheck as usize] = 6;
        w.phases[DrainFailure::Resource as usize][DrainPhase::ControlUpload as usize] = 4;
        w.work[Activity::Yielded as usize] = 2;
        w.work[Activity::Success as usize] = 1;
        w.work[Activity::Capacity as usize] = 3;
        w.work[Activity::Stale as usize] = 4;
        w.work[Activity::WatchError as usize] = 5;
        w.work[Activity::TimeoutDial as usize] = 3;
        w.work[Activity::TimeoutHistory as usize] = 2;
        w.work[Activity::HistoricalSkip as usize] = 7;
        w.work[Activity::HistoricalSpecFailed as usize] = 2;
        w.work[Activity::HistoricalEvicted as usize] = 6;
        w.work[Activity::HistoricalScheduled as usize] = 3;
        w.work[Activity::HistoricalConnectExpired as usize] = 4;
        w.longest_commit_us = 1234;
        w.longest_release_us = 4321;
        w.work[Activity::GroupCompleteZero as usize] = 7;
        w.work[Activity::HistoryMissing as usize] = 2;
        w.work[Activity::SlowHandshake as usize] = 1;
        w.work[Activity::DialDeadline as usize] = 2;
        w.work[Activity::PublicationMissing as usize] = 1;
        w.publication_rejections[PublicationRejection::Envelope as usize] = 1;
        w.publication_rejections[PublicationRejection::Epoch as usize] = 1;
        w.work[Activity::PublicationReadError as usize] = 3;
        w.work[Activity::PublicationAccepted as usize] = 4;
        w.work[Activity::PublicationRefused as usize] = 5;
        w.work[Activity::PublicationReserved as usize] = 7;
        w.work[Activity::PublicationWriteError as usize] = 6;
        let text = w.take_due(now + INTERVAL).unwrap().to_string();
        assert!(!text.contains("partial_"));
        assert!(text.contains("commit_max_us=1234 release_max_us=4321 group_complete_zero=7"));
        assert!(!text.contains("group_probe_retry="));
        assert!(text.contains("publication_missing=1 publication_rejected=2 publication_read_error=3 publication_accepted=4 publication_refused=5 publication_reserved=7 publication_write_error=6"));
        assert!(text.contains("publication_reject_envelope=1 publication_reject_epoch=1"));
        assert!(!text.contains("publication_reject_body="));
        assert!(text.contains("history_missing=2 slow_handshake=1"));
        assert!(text.contains("dial_deadline=2"));
        assert!(text.contains("drain_yielded=2 drain_success=1 drain_timeout=0"));
        assert!(text.contains("drain_failed=0"));
        assert!(text.contains("drain_capacity=3 drain_stale=4 drain_watch_error=5"));
        assert!(text.contains("drain_timeout_dial=3 drain_timeout_history=2"));
        assert!(text.contains("drain_stall_delta=2 drain_stall_control_have=3"));
        assert!(text.contains("drain_stall_control_have_send=5 drain_stall_control_recheck=6"));
        assert!(text.contains("drain_resource_lease=1 drain_resource_control_upload=4"));
        assert!(!text.contains("drain_stall_lease="));
        assert!(!text.contains("drain_timeout_exchange="));
        assert!(!text.contains("drain_transport="));
        assert!(text.contains("historical_skipped=7 historical_spec_failed=2"));
        assert!(text.contains("historical_evicted=6 historical_scheduled_failed=3"));
        assert!(text.contains("historical_connect_expired=4"));
        assert!(!text.contains("historical_success="));
        assert!(text.contains("writes=[scope.rs:2 ") && text.contains("time=[scope.rs:9 "));
        assert!(text.contains("overflow=1") && !text.contains("private"));
        assert!(text.len() < 1536 && w.sites.is_empty());
        assert!(w.take_due(now + INTERVAL).is_none());
    }
}
