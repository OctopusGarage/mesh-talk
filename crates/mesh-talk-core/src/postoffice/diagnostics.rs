//! Log targets admitted by the headless service. Only fixed labels and numeric
//! observations belong here. Raw dependency records stay with the host.
use crate::eventlog::LogError;
use std::time::{Duration, Instant};

pub const HEALTH_TARGET: &str = "mesh_talk::relay_health";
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
    last_class: &'static str,
    start: Instant,
    last_report: Instant,
    failures: u64,
}

#[derive(Clone, Copy)]
pub(crate) struct Transition {
    class: &'static str,
    state: &'static str,
    level: log::Level,
    failures: u64,
    elapsed: Duration,
}

impl Transition {
    pub(crate) fn emit(self, operation: &'static str) {
        log::log!(target: HEALTH_TARGET, self.level,
            "operation={operation} state={} failures={} elapsed_ms={} class={}",
            self.state, self.failures, self.elapsed.as_millis(), self.class);
    }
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
            return Some(Transition {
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
            class: episode.last_class,
            state: "recovered",
            level: log::Level::Info,
            failures: episode.failures,
            elapsed: episode.start.elapsed(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn repeated_failures_report_on_activity_then_recover_once() {
        let mut series = FailureSeries::default();
        let now = Instant::now();
        assert_eq!(series.failure_at(now, "io").unwrap().failures, 1);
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
        assert_eq!(series.recovery().unwrap().failures, 3);
        assert!(series.recovery().is_none());
    }
}
