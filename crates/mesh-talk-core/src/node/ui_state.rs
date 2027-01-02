//! Coalesced host invalidation. Queries remain authoritative; no plaintext is queued.
use super::Node;
use tokio::sync::watch;

/// Cumulative desktop invalidations. Queries, not these counters, own state.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DesktopUiRevisions {
    pub state: u64,
    pub delivery: u64,
    pub private_delivery: u64,
    pub reception: u64,
    pub documents: u64,
    pub sync_status: u64,
    pub read_receipts: u64,
}

/// Coalesced scheduling signals for the sender's authored manifest scan.
/// An incoming offer decision cannot change the sender's eligible recipients.
#[derive(Clone, Copy, Default)]
pub(in crate::node) struct GroupFileChanges {
    pub(super) files: u64,
    pub(super) policy: u64,
}

pub(in crate::node) enum DocumentUiScope {
    State,
    Documents,
    ReadReceipts,
}

#[derive(Clone)]
pub(in crate::node) struct UiChanges {
    legacy: watch::Sender<u64>,
    desktop: watch::Sender<DesktopUiRevisions>,
}
impl Default for UiChanges {
    fn default() -> Self {
        watch::channel(0).0.into()
    }
}
impl From<watch::Sender<u64>> for UiChanges {
    fn from(legacy: watch::Sender<u64>) -> Self {
        Self {
            legacy,
            desktop: watch::channel(DesktopUiRevisions::default()).0,
        }
    }
}
impl UiChanges {
    pub(in crate::node) fn subscribe(&self) -> watch::Receiver<u64> {
        self.legacy.subscribe()
    }
    fn subscribe_desktop(&self) -> watch::Receiver<DesktopUiRevisions> {
        self.desktop.subscribe()
    }
    // Unclassified producer notifications conservatively invalidate broad state.
    pub(in crate::node) fn send_modify(&self, update: impl FnOnce(&mut u64)) {
        self.legacy.send_modify(update);
        self.desktop.send_modify(|revisions| {
            revisions.state = revisions.state.wrapping_add(1);
        });
    }
    fn notify(&self, update: impl FnOnce(&mut DesktopUiRevisions)) {
        self.legacy
            .send_modify(|revision| *revision = revision.wrapping_add(1));
        self.desktop.send_modify(update);
    }
    // The existing delivery Notify wakes internal workers. A legacy UI
    // wake here would restart unrelated replication and profile work.
    fn delivery(&self, private_only: bool) {
        self.desktop.send_modify(|revisions| {
            let counter = if private_only {
                &mut revisions.private_delivery
            } else {
                &mut revisions.delivery
            };
            *counter = counter.wrapping_add(1);
        });
    }
    fn reception(&self) {
        self.notify(|revision| revision.reception = revision.reception.wrapping_add(1));
    }
    pub(in crate::node) fn sync_status(&self) {
        self.notify(|revision| revision.sync_status = revision.sync_status.wrapping_add(1));
    }
    // An access exchange can report progress without changing credentials.
    // Keep that observation off the legacy replication wake.
    pub(in crate::node) fn access_status(&self) {
        self.desktop.send_modify(|revision| {
            revision.sync_status = revision.sync_status.wrapping_add(1);
        });
    }
    pub(in crate::node) fn documents(&self, scope: DocumentUiScope, status_changed: bool) {
        self.notify(|revision| {
            let counter = match scope {
                DocumentUiScope::State => &mut revision.state,
                DocumentUiScope::Documents => &mut revision.documents,
                DocumentUiScope::ReadReceipts => &mut revision.read_receipts,
            };
            *counter = counter.wrapping_add(1);
            if status_changed {
                revision.sync_status = revision.sync_status.wrapping_add(1);
            }
        });
    }
}

impl Node {
    /// Durable receipt producers publish only a coalesced observation wake.
    pub(in crate::node) fn note_reception_change(&self) {
        self.ui_changes.reception();
    }
    /// True when this instance has no legacy message/profile payload queues.
    pub fn bounded_delivery(&self) -> bool {
        !self.incoming.is_legacy()
    }
    /// Ephemeral calls are a separately bounded admission class. A too-small
    /// page leaves the first signal queued; accepted signals are not durable.
    pub fn take_call_signals(
        &self,
        rows: usize,
        bytes: usize,
    ) -> Result<Vec<super::ReceivedCallSignal>, crate::eventlog::LogError> {
        self.call_signal_incoming.take(rows, bytes)
    }
    /// Retains only the newest generation even when a host is slow or absent.
    pub fn subscribe_ui_changes(&self) -> tokio::sync::watch::Receiver<u64> {
        self.ui_changes.subscribe()
    }

    /// Observe changes to the network paths used by this participant.
    pub fn subscribe_network_changes(&self) -> watch::Receiver<u64> {
        self.network_changes.subscribe()
    }

    /// Desktop consumers retain all coalesced domains independently. Internal
    /// workers keep the legacy subscription and its existing wake semantics.
    /// Copy the revision value before running queries or awaiting other work.
    pub fn subscribe_desktop_ui_changes(&self) -> watch::Receiver<DesktopUiRevisions> {
        self.ui_changes.subscribe_desktop()
    }
    pub fn subscribe_file_changes(&self) -> tokio::sync::watch::Receiver<u64> {
        self.file_changes.subscribe()
    }
    pub fn subscribe_roster_changes(&self) -> tokio::sync::watch::Receiver<u64> {
        self.roster
            .lock()
            .expect("roster lock not poisoned")
            .subscribe_changes()
    }
    pub(in crate::node) fn note_delivery_change(&self) {
        self.delivery_status_notify.notify_waiters();
        self.ui_changes.delivery(false);
    }
    pub(in crate::node) fn note_private_delivery_change(&self) {
        self.delivery_status_notify.notify_waiters();
        self.ui_changes.delivery(true);
    }
    pub(in crate::node) fn note_file_change(&self) {
        self.group_file_changes
            .send_modify(|changes| changes.files = changes.files.wrapping_add(1));
        self.note_file_progress_change();
    }
    pub(in crate::node) fn note_file_policy_change(&self) {
        self.group_file_changes
            .send_modify(|changes| changes.policy = changes.policy.wrapping_add(1));
        self.note_file_progress_change();
    }
    /// Sender progress updates the UI and private delivery observers. It cannot
    /// change which historical group manifests need custody.
    pub(in crate::node) fn note_file_progress_change(&self) {
        self.file_changes
            .send_modify(|generation| *generation = generation.wrapping_add(1));
    }
    pub(in crate::node) fn note_ui_change(&self) {
        self.ui_changes
            .send_modify(|generation| *generation = generation.wrapping_add(1));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_delivery_does_not_restart_background_ui_consumers() {
        let changes = UiChanges::default();
        let legacy = changes.subscribe();
        let desktop = changes.subscribe_desktop();
        changes.delivery(true);
        assert_eq!(desktop.borrow().private_delivery, 1);
        assert_eq!(desktop.borrow().delivery, 0);
        changes.delivery(false);
        changes.delivery(true);
        assert_eq!(desktop.borrow().private_delivery, 2);
        assert_eq!(desktop.borrow().delivery, 1);
        assert_eq!(desktop.borrow().state, 0);
        assert!(!legacy.has_changed().unwrap());
    }

    #[test]
    fn cumulative_domains_preserve_broad_and_narrow_work_in_one_observation() {
        let changes = UiChanges::default();
        let legacy = changes.subscribe();
        let desktop = changes.subscribe_desktop();
        changes.sync_status();
        changes.documents(DocumentUiScope::Documents, true);
        changes.documents(DocumentUiScope::ReadReceipts, false);
        changes.send_modify(|revision| *revision = revision.wrapping_add(1));
        assert_eq!(
            *legacy.borrow(),
            4,
            "one legacy wake per committed publication"
        );
        assert_eq!(
            *desktop.borrow(),
            DesktopUiRevisions {
                delivery: 0,
                private_delivery: 0,
                state: 1,
                reception: 0,
                documents: 1,
                sync_status: 2,
                read_receipts: 1,
            },
            "a later broad event must retain both narrow domains"
        );
        changes.documents(DocumentUiScope::State, false);
        assert_eq!(
            *desktop.borrow(),
            DesktopUiRevisions {
                delivery: 0,
                private_delivery: 0,
                state: 2,
                reception: 0,
                documents: 1,
                sync_status: 2,
                read_receipts: 1,
            },
            "unclassified documents stay broad without manufacturing status work"
        );
        assert_eq!(*legacy.borrow(), 5);
    }

    #[test]
    fn committed_reception_wakes_legacy_and_desktop_without_dirtying_projections() {
        let changes = UiChanges::default();
        let legacy = changes.subscribe();
        let desktop = changes.subscribe_desktop();
        changes.reception();
        assert_eq!(*legacy.borrow(), 1);
        assert_eq!(desktop.borrow().state, 0);
        assert_eq!(desktop.borrow().reception, 1);
    }

    #[test]
    fn legacy_sender_conversion_and_late_desktop_subscription_retain_revisions() {
        let (legacy, observer) = watch::channel(7u64);
        let changes = UiChanges::from(legacy);
        changes.documents(DocumentUiScope::Documents, false);
        changes.sync_status();
        assert_eq!(*observer.borrow(), 9);
        assert_eq!(
            *changes.subscribe_desktop().borrow(),
            DesktopUiRevisions {
                delivery: 0,
                private_delivery: 0,
                state: 0,
                reception: 0,
                documents: 1,
                sync_status: 1,
                read_receipts: 0,
            },
            "a slow or not-yet-installed desktop loses no coalesced domain"
        );
    }
}
