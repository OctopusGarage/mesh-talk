//! Log targets admitted by the headless service. Only fixed labels and numeric
//! observations belong here. Raw dependency records stay with the host.
use crate::eventlog::LogError;
use std::time::{Duration, Instant};

pub const HEALTH_TARGET: &str = "mesh_talk::relay_health";
pub const CHANNEL_FANOUT_TARGET: &str = "mesh_talk::channel_fanout_work";
pub const PHYSICAL_WORK_TARGET: &str = "mesh_talk::relay_physical_work";

/// Successful outbound scheduler rounds and committed mailbox maintenance.
/// Each field is sampled independently and never participates in scheduling.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RelayActivity {
    pub fresh: u64,
    pub reused: u64,
    pub legacy: u64,
    pub expired: u64,
    pub pressure: u64,
    pub retired: u64,
}

use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Default)]
pub(crate) struct RelayCounters {
    pub ingest: [AtomicU64; 5],
    pub fresh: AtomicU64,
    pub reused: AtomicU64,
    pub legacy: AtomicU64,
    pub expired: AtomicU64,
    pub pressure: AtomicU64,
    pub retired: AtomicU64,
}
impl RelayCounters {
    pub fn increment(counter: &AtomicU64) {
        let mut current = counter.load(Ordering::Relaxed);
        while let Err(observed) = counter.compare_exchange_weak(
            current,
            current.saturating_add(1),
            Ordering::Relaxed,
            Ordering::Relaxed,
        ) {
            current = observed;
        }
    }
    pub fn snapshot(&self) -> RelayActivity {
        RelayActivity {
            fresh: self.fresh.load(Ordering::Relaxed),
            reused: self.reused.load(Ordering::Relaxed),
            legacy: self.legacy.load(Ordering::Relaxed),
            expired: self.expired.load(Ordering::Relaxed),
            pressure: self.pressure.load(Ordering::Relaxed),
            retired: self.retired.load(Ordering::Relaxed),
        }
    }
}

pub(crate) fn failure_class(error: &LogError) -> &'static str {
    match error {
        LogError::Database(_) => "database",
        LogError::Storage(_) => "storage",
        LogError::Io(e) => match e.kind() {
            std::io::ErrorKind::PermissionDenied => "access_denied",
            std::io::ErrorKind::StorageFull => "storage_full",
            _ => "io",
        },
        LogError::RelayCapacityUnavailable => "capacity",
        LogError::StaleCursor
        | LogError::ConversationRetiring
        | LogError::RelayMailboxUnavailable => "state_changed",
        _ => "local_error",
    }
}

#[derive(Default)]
pub(crate) struct FailureSeries {
    episode: Option<Episode>,
}

struct Episode {
    id: u64,
    last_class: &'static str,
    start: Instant,
    last_report: Instant,
    failures: u64,
}

#[derive(Clone, Copy)]
pub(crate) struct Transition {
    episode: u64,
    sequence: u64,
    class: &'static str,
    state: &'static str,
    level: log::Level,
    failures: u64,
    elapsed: Duration,
}

impl Transition {
    pub(crate) fn emit(self, operation: &'static str) {
        log::log!(target: HEALTH_TARGET, self.level,
            "operation={operation} state={} failures={} elapsed_ms={} class={} episode={} sequence={}",
            self.state, self.failures, self.elapsed.as_millis(), self.class, self.episode, self.sequence);
    }
}

// Allocate while the operation owner still serializes transitions. Log I/O happens later.
fn next_sequence() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

impl FailureSeries {
    pub(crate) fn failed(&mut self, operation: &'static str, class: &'static str) {
        if let Some(change) = self.failure_at(Instant::now(), class) {
            change.emit(operation);
        }
    }

    pub(crate) fn recovered(&mut self, operation: &'static str) {
        if let Some(change) = self.recovery() {
            change.emit(operation);
        }
    }

    pub(crate) fn failure_at(&mut self, now: Instant, class: &'static str) -> Option<Transition> {
        let episode = self.episode.get_or_insert(Episode {
            id: 0,
            last_class: class,
            start: now,
            last_report: now,
            failures: 0,
        });
        episode.last_class = class;
        episode.failures = episode.failures.saturating_add(1);
        if episode.failures == 1
            || now.duration_since(episode.last_report) >= Duration::from_secs(60)
        {
            episode.last_report = now;
            let sequence = next_sequence();
            if episode.failures == 1 {
                episode.id = sequence;
            }
            return Some(Transition {
                sequence,
                episode: episode.id,
                class,
                state: "deferred",
                level: log::Level::Warn,
                failures: episode.failures,
                elapsed: now.duration_since(episode.start),
            });
        }
        None
    }

    pub(crate) fn recovery(&mut self) -> Option<Transition> {
        self.episode.take().map(|episode| Transition {
            sequence: next_sequence(),
            episode: episode.id,
            class: episode.last_class,
            state: "recovered",
            level: log::Level::Info,
            failures: episode.failures,
            elapsed: episode.start.elapsed(),
        })
    }
}

/// Health of one known federation peer, shared by all its route aliases.
#[derive(Default)]
pub struct FederationSyncHealth(FailureSeries);

fn federation_store_class(error: &LogError) -> &'static str {
    match error {
        LogError::StaleCursor => "stale_cursor",
        LogError::ConversationRetiring => "conversation_retiring",
        LogError::RelayMailboxUnavailable => "mailbox_unavailable",
        // Distinguish failures that require different recovery actions. Never
        // format payloads, identifiers, sequence numbers or dependency text.
        LogError::AdmissionRejected(_) => "admission_rejected",
        LogError::MissingParents(_) => "missing_parents",
        LogError::AuthorEquivocation { .. } => "author_equivocation",
        LogError::CorruptId | LogError::BadSignature | LogError::NonCanonical => "invalid_event",
        LogError::RelayEventTooLarge => "event_too_large",
        LogError::InvalidPageBudget | LogError::PageBudgetTooSmall { .. } => "page_budget",
        LogError::ClockExhausted
        | LogError::SequenceExhausted
        | LogError::RepositoryCounterExhausted => "counter_exhausted",
        LogError::IncompatibleEventSchema => "incompatible_schema",
        LogError::Serialization(_) => "serialization",
        LogError::CorruptFile(_) => "invalid_store",
        other => failure_class(other),
    }
}

impl FederationSyncHealth {
    pub fn observe(&mut self, result: &Result<usize, super::federation::IndexedRelayError>) {
        use super::federation::IndexedRelayError::*;
        use crate::node::session::SessionError;
        let class = match result {
            Ok(_) => return self.0.recovered("federation_sync"),
            Err(PreparationPending) => return,
            // Preserve the boundary that returned backpressure. Inventory
            // staging or a cold digest says nothing about mailbox headroom.
            Err(Store(LogError::RelayCapacityUnavailable)) => "inventory_capacity",
            Err(Session(SessionError::Store(LogError::RelayCapacityUnavailable))) => {
                "mailbox_capacity"
            }
            Err(Store(e) | Session(SessionError::Store(e))) => federation_store_class(e),
            Err(Session(SessionError::NoProgress)) => "no_progress",
            Err(Session(SessionError::ResourceUnavailable)) => "resource_unavailable",
            Err(Session(SessionError::Transport(_))) => "transport",
            Err(Session(_)) => "session",
            Err(Transport(_)) => "transport",
            Err(UnsupportedVersion) => "unsupported_version",
            // Legacy wire helpers return strings. Only recognize exact local
            // sentinels. Never pass through arbitrary protocol error text.
            Err(Protocol(message)) => match message.as_str() {
                "established federation socket closed" => "reuse_closed",
                "conditional federation closed after negotiation" => "conditional_closed",
                "federation exchange deadline exceeded"
                | "federation inventory deadline exceeded"
                | "federation write deadline exceeded"
                | "relay round deadline exceeded" => "exchange_timeout",
                _ => "protocol",
            },
        };
        self.0.failed("federation_sync", class);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn federation_health_distinguishes_local_retries_and_closed_connections() {
        use super::super::federation::IndexedRelayError::*;
        use crate::node::session::SessionError;
        for (error, expected) in [
            (Store(LogError::StaleCursor), "stale_cursor"),
            (
                Store(LogError::CorruptFile("private path".into())),
                "invalid_store",
            ),
            (
                Store(LogError::Serialization("private payload".into())),
                "serialization",
            ),
            (
                Session(SessionError::Store(LogError::AdmissionRejected(
                    "private reason".into(),
                ))),
                "admission_rejected",
            ),
            (Store(LogError::MissingParents(vec![])), "missing_parents"),
            (
                Store(LogError::PageBudgetTooSmall { required: 123 }),
                "page_budget",
            ),
            (Store(LogError::RelayEventTooLarge), "event_too_large"),
            (
                Store(LogError::RelayCapacityUnavailable),
                "inventory_capacity",
            ),
            (
                Session(SessionError::Store(LogError::RelayCapacityUnavailable)),
                "mailbox_capacity",
            ),
            (
                Session(SessionError::Store(LogError::ConversationRetiring)),
                "conversation_retiring",
            ),
            (
                Store(LogError::RelayMailboxUnavailable),
                "mailbox_unavailable",
            ),
            (Session(SessionError::NoProgress), "no_progress"),
            (
                Session(SessionError::ResourceUnavailable),
                "resource_unavailable",
            ),
            (
                Protocol("established federation socket closed".into()),
                "reuse_closed",
            ),
            (
                Protocol("conditional federation closed after negotiation".into()),
                "conditional_closed",
            ),
            (
                Protocol("federation exchange deadline exceeded".into()),
                "exchange_timeout",
            ),
            (
                Protocol("established federation socket closed: private".into()),
                "protocol",
            ),
        ] {
            let mut health = FederationSyncHealth::default();
            health.observe(&Err(error));
            health.observe(&Err(PreparationPending));
            let recovery = health.0.recovery().unwrap();
            assert_eq!(recovery.class, expected);
            assert_eq!(recovery.failures, 1);
        }
    }

    #[test]
    fn federation_recovery_belongs_to_the_peer_that_completed_an_exchange() {
        use super::super::federation::IndexedRelayError;
        let mut affected = FederationSyncHealth::default();
        let mut healthy = FederationSyncHealth::default();
        affected.observe(&Err(IndexedRelayError::Protocol("private endpoint".into())));
        healthy.observe(&Ok(0));
        affected.observe(&Err(IndexedRelayError::PreparationPending));
        let episode = affected.0.episode.as_ref().unwrap();
        assert_eq!(episode.last_class, "protocol");
        assert_eq!(episode.failures, 1);
        affected.observe(&Ok(0));
        assert!(affected.0.episode.is_none());
    }

    #[test]
    fn repeated_failures_report_on_activity_then_recover_once() {
        let mut series = FailureSeries::default();
        let now = Instant::now();
        let first = series.failure_at(now, "io").unwrap();
        assert_eq!(first.failures, 1);
        assert!(
            series
                .failure_at(now + Duration::from_secs(59), "io")
                .is_none()
        );
        let summary = series
            .failure_at(now + Duration::from_secs(60), "io")
            .unwrap();
        assert_eq!(summary.failures, 3);
        assert_eq!(summary.elapsed, Duration::from_secs(60));
        let recovery = series.recovery().unwrap();
        assert_eq!(recovery.failures, 3);
        assert_eq!(first.episode, recovery.episode);
        assert!(first.sequence < summary.sequence && summary.sequence < recovery.sequence);
        assert!(series.recovery().is_none());
    }
}
