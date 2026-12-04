//! Log targets admitted by the headless service. Only fixed labels and numeric
//! observations belong here. Raw dependency records stay with the host.
use crate::eventlog::LogError;
use std::time::{Duration, Instant};

pub const HEALTH_TARGET: &str = "mesh_talk::relay_health";
pub const CHANNEL_FANOUT_TARGET: &str = "mesh_talk::channel_fanout_work";
pub const PHYSICAL_WORK_TARGET: &str = "mesh_talk::relay_physical_work";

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

impl FederationSyncHealth {
    pub fn observe(&mut self, result: &Result<usize, super::federation::IndexedRelayError>) {
        use super::federation::IndexedRelayError::*;
        let class = match result {
            Ok(_) => return self.0.recovered("federation_sync"),
            Err(PreparationPending) => return,
            Err(Store(e)) => failure_class(e),
            Err(Session(_)) => "session",
            Err(Transport(_)) => "transport",
            Err(UnsupportedVersion) => "unsupported_version",
            Err(Protocol(_)) => "protocol",
        };
        self.0.failed("federation_sync", class);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
