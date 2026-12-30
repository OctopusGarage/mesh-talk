//! Sparse local observations for a managed relay activity sample.
//! There is no record key, address, mailbox, event ID or error text.
use std::{
    collections::HashMap,
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Hash, PartialEq, Eq)]
pub(crate) enum Stage {
    Local,
    Received,
    Forwarded,
    Returned,
    NoRoute,
    Failed,
    Queued,
    Exported,
    Repaired,
    ExportFailed,
}

impl Stage {
    fn label(self) -> &'static str {
        match self {
            Self::Local => "local_append",
            Self::Received => "upstream_import",
            Self::Forwarded => "exporter_accepted",
            Self::Returned => "participant_office_accepted",
            Self::NoRoute => "offer_miss",
            Self::Failed => "offer_failed",
            Self::Queued => "export_queued",
            Self::Exported => "upstream_accepted",
            Self::Repaired => "cursor_upload_accepted",
            Self::ExportFailed => "export_failed",
        }
    }
}

struct Sampler {
    until: Instant,
    slots: HashMap<Stage, (Instant, u8)>,
}

impl Sampler {
    fn new(start: Instant) -> Self {
        Self {
            until: start + Duration::from_secs(65 * 60),
            slots: HashMap::new(),
        }
    }

    fn take(&mut self, stage: Stage, now: Instant) -> bool {
        if now >= self.until {
            return false;
        }
        let (next, remaining) = self.slots.entry(stage).or_insert((now, 64));
        if now < *next || *remaining == 0 {
            return false;
        }
        *next = now + Duration::from_secs(10);
        *remaining -= 1;
        true
    }
}

static SAMPLE: OnceLock<Mutex<Sampler>> = OnceLock::new();

pub(super) fn enable() {
    SAMPLE.get_or_init(|| Mutex::new(Sampler::new(Instant::now())));
}

pub(crate) fn note(stage: Stage, elapsed: Duration) {
    let Some(sample) = SAMPLE.get() else { return };
    if sample
        .try_lock()
        .is_ok_and(|mut sampler| sampler.take(stage, Instant::now()))
    {
        log::info!(target: mesh_talk_core::postoffice::diagnostics::HEALTH_TARGET,
            "operation=relay_live state={} elapsed_ms={}", stage.label(), elapsed.as_millis());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn samples_are_opt_in_bounded_independent_and_expire_without_a_timer() {
        let start = Instant::now();
        let mut sampler = Sampler::new(start);
        assert!(sampler.take(Stage::Exported, start));
        assert!(!sampler.take(Stage::Exported, start));
        assert!(sampler.take(Stage::Forwarded, start));
        assert!(sampler.take(Stage::NoRoute, start));
        for n in 1..64 {
            assert!(sampler.take(Stage::Exported, start + Duration::from_secs(10 * n)));
        }
        assert!(!sampler.take(Stage::Exported, start + Duration::from_secs(900)));
        assert!(!sampler.take(Stage::Received, start + Duration::from_secs(3900)));
        assert!(!sampler.take(Stage::Failed, start + Duration::from_secs(4000)));
    }
}
