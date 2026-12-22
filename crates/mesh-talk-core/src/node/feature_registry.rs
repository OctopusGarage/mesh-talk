//! Built-in features only. Each node owns its switches. No polling, global
//! tasks or stored policy here. A disabled generation can never resume.
use tokio::sync::watch;

#[derive(Clone, Copy, Debug)]
pub enum OptionalFeature {
    Forum,
    Moments,
    Status,
    Drive,
    DriveSharing,
}

pub(super) struct FeatureRegistry {
    forum: watch::Sender<bool>,
    moments: watch::Sender<bool>,
    status: watch::Sender<bool>,
    drive: watch::Sender<bool>,
    drive_sharing: watch::Sender<bool>,
}

impl Default for FeatureRegistry {
    fn default() -> Self {
        let enabled = || watch::channel(true).0;
        Self {
            forum: enabled(),
            moments: enabled(),
            status: enabled(),
            drive: enabled(),
            drive_sharing: enabled(),
        }
    }
}

impl FeatureRegistry {
    fn switch(&self, feature: OptionalFeature) -> &watch::Sender<bool> {
        match feature {
            OptionalFeature::Forum => &self.forum,
            OptionalFeature::Moments => &self.moments,
            OptionalFeature::Status => &self.status,
            OptionalFeature::Drive => &self.drive,
            OptionalFeature::DriveSharing => &self.drive_sharing,
        }
    }

    pub fn set(&self, feature: OptionalFeature, enabled: bool) -> bool {
        self.switch(feature).send_if_modified(|current| {
            if *current == enabled {
                return false;
            }
            *current = enabled;
            true
        })
    }

    pub fn enabled(&self, feature: OptionalFeature) -> bool {
        *self.switch(feature).borrow()
    }

    pub fn lease(&self, feature: OptionalFeature) -> Option<watch::Receiver<bool>> {
        let lease = self.switch(feature).subscribe();
        let enabled = *lease.borrow();
        enabled.then_some(lease)
    }
}

/// Never acknowledge a switch change on the original lease. Repeated calls
/// and concurrent readers all retire together, including queued events.
pub(super) async fn during<T>(
    lease: &watch::Receiver<bool>,
    work: impl Future<Output = T>,
) -> Option<T> {
    let mut cancellation = lease.clone();
    tokio::select! {
        biased;
        _ = cancellation.changed() => None,
        result = work => (!lease.has_changed().unwrap_or(true)).then_some(result),
    }
}

// Single-use handlers consume their receiver and publish no return value.
pub(super) async fn serve(mut lease: watch::Receiver<bool>, work: impl Future<Output = ()>) {
    tokio::select! {
        biased;
        _ = lease.changed() => {},
        _ = work => {},
    }
}

#[cfg(test)]
mod tests {
    use super::{OptionalFeature::*, *};

    #[tokio::test]
    async fn retired_lease_wins_over_ready_work_and_other_services_continue() {
        let registry = FeatureRegistry::default();
        let old = registry.lease(DriveSharing).unwrap();
        let other = registry.lease(Forum).unwrap();
        assert!(!registry.set(DriveSharing, true));
        assert!(registry.set(DriveSharing, false));
        assert!(registry.lease(DriveSharing).is_none());
        assert!(registry.set(DriveSharing, true));
        serve(old, async { panic!("retired work ran") }).await;
        let mut count = 0;
        serve(other, async { count += 1 }).await;
        serve(registry.lease(DriveSharing).unwrap(), async { count += 1 }).await;
        assert_eq!(count, 2);
    }
}
