//! Dedicated relay facade. All history access is bounded and policy qualified.
pub use super::storage::role::network::{
    IndexedRelayExportCursor, IndexedRelayHaveCursor, IndexedRelayView,
};
use super::storage::role::{IndexedRelayState, RelayAdmission};

/// Native v3 carries whole-second mailbox origins. Round down once and use
/// the earliest admitted origin, including corrections on signed duplicates.
pub(super) fn custody_origin(expires_ms: u64, now: u64) -> Result<u64, LogError> {
    let deadline = expires_ms / 1000;
    if deadline <= now {
        return Err(LogError::RelayMailboxUnavailable);
    }
    Ok(deadline
        .saturating_sub(super::MAX_RELAY_AGE.as_secs())
        .min(now))
}
use crate::{
    eventlog::{
        AppendOutcome, ConversationId, Event, EventId, LogError,
        sync::{FileConsentStatus, network::*},
    },
    identity::device::DeviceIdentity,
    storage::profile::{ProfileStorageLease, context::ProfileStorage},
};
use mesh_talk_protocol::mailbox::{
    rpc::{MailboxCursor, MailboxDeltaPage},
    watch::MailboxWatchToken,
};
use std::{collections::HashSet, path::Path, sync::Arc};

/// Read-only scalar relay storage state; excludes identities and message data.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RelayStorageObservation {
    pub retained_count: u64,
    pub retained_bytes: u64,
    pub drain_requested: bool,
    pub source_revision: u64,
    pub next_commit: u64,
    pub visibility: u64,
    pub database_changes: u64,
    pub page_size: u64,
    pub page_count: u64,
    pub free_pages: u64,
    pub write_observer_enabled: bool,
}

#[derive(Clone)]
pub struct IndexedPostOffice {
    pub(crate) state: Arc<IndexedRelayState>,
    pub(crate) public_custody: Option<super::public_custody::PublicCustody>,
}
impl IndexedPostOffice {
    /// Compiled ciphertext budget before slack. Available without opening a profile.
    pub const INDEXED_MIB: usize = super::INDEXED_RELAY_BYTES / (1024 * 1024);

    /// Optional cumulative ingest outcomes in fixed order: appended, duplicate,
    /// peer-classified rejection, locally unavailable, authoritative failure.
    /// Peer classification includes admission revocation; it does not assign blame.
    pub fn ingest_observation(&self) -> Option<[u64; 5]> {
        self.state.ingest_observation()
    }
    /// Enables scalar counters only during exclusive startup, before sharing the office.
    /// Never resets counters that an existing observer may have sampled.
    pub fn enable_activity_observation(&mut self) -> bool {
        let Some(state) = Arc::get_mut(&mut self.state) else {
            return false;
        };
        state.counters.get_or_insert_with(Box::default);
        true
    }

    /// Approximate process-local totals. No storage access or protocol authority.
    pub fn activity_observation(&self) -> Option<super::diagnostics::RelayActivity> {
        self.state.counters.as_ref().map(|c| c.snapshot())
    }

    /// Samples durable metadata without advancing expiry or committing changes.
    pub fn storage_observation(&self) -> Result<RelayStorageObservation, LogError> {
        self.state.storage_observation()
    }
    /// Consumes the caller's existing profile lease; never reacquires node.lock.
    pub fn open_with_lease(
        lease: ProfileStorageLease,
        path: &Path,
        password: &str,
        identity: impl std::borrow::Borrow<DeviceIdentity>,
    ) -> Result<Self, LogError> {
        let profile = ProfileStorage::open_relay(
            lease,
            &identity.borrow().public(),
            path,
            password,
            super::network::unix_now(),
        )?;
        let public_custody = super::public_custody::PublicCustody::existing(profile.clone())?;
        Ok(Self {
            public_custody,
            state: Arc::new(IndexedRelayState::from_profile(
                profile,
                RelayAdmission::OpaqueOnly,
            )?),
        })
    }
    /// Provision the opt-in public data plane with the already held profile lease.
    pub fn enable_public_custody(
        &mut self,
    ) -> Result<super::public_custody::PublicCustody, LogError> {
        let custody = match self.public_custody.as_ref() {
            Some(custody) => custody.clone(),
            None => super::public_custody::PublicCustody::open(self.state.profile().clone())?,
        };
        self.public_custody = Some(custody.clone());
        Ok(custody)
    }
    pub fn browser_mail_receipt(
        &self,
        scope: &ConversationId,
        id: &EventId,
    ) -> Result<Option<(i64, u64)>, LogError> {
        self.state.browser_mail_receipt(scope, id)
    }

    pub fn live_mail(
        &self,
        arrival: &super::live::Arrival,
    ) -> Result<Option<super::browser_mail_page::BrowserMail>, LogError> {
        self.state.live_mail(&arrival.mailbox, &arrival.id)
    }

    pub fn browser_mail_page(
        &self,
        scope: &ConversationId,
        after: i64,
    ) -> Result<super::browser_mail_page::BrowserMailPage, LogError> {
        self.state.browser_mail_page(scope, after)
    }

    /// Open the outbound connector's inbound checkpoint in the leased relay profile.
    pub fn office_ingress(
        &self,
        peer: [u8; 32],
        account: [u8; 32],
        mailbox: [u8; 32],
    ) -> Result<super::office_ingress::OfficeIngress, LogError> {
        super::office_ingress::OfficeIngress::open(
            self.state.profile().clone(),
            peer,
            account,
            mailbox,
        )
    }

    pub fn import_office_mail(
        &self,
        upstream: &super::office_ingress::OfficeIngress,
        event: &Event,
        previous: i64,
        cursor: i64,
        expires_ms: u64,
    ) -> Result<(), LogError> {
        self.state
            .record_upstream(upstream, event, previous, cursor, expires_ms)
    }

    /// Accept a bridge's signed deposit under the same retention rule as an upstream read.
    pub fn ingest_bridge(&self, event: &Event, expires_ms: u64) -> Result<AppendOutcome, LogError> {
        let now = super::network::unix_now();
        self.state
            .record(event, now, Some(custody_origin(expires_ms, now)?))
    }

    /// Process-local hint for outbound preparation waiters. Every exchange
    /// still checks current durable readiness before opening a connection.
    pub fn preparation_epoch(&self) -> u64 {
        self.state
            .preparation_epoch
            .load(std::sync::atomic::Ordering::Acquire)
    }

    pub fn subscribe_changes(&self) -> tokio::sync::watch::Receiver<u64> {
        self.state.subscribe_changes()
    }
    pub fn mailbox_watch_snapshot(
        &self,
        scopes: &[ConversationId],
    ) -> Result<Vec<MailboxWatchToken>, LogError> {
        self.state
            .mailbox_watch_snapshot_at(scopes, super::network::unix_now())
    }
    pub(crate) fn mailbox_delta_page(
        &self,
        conv: &ConversationId,
        prior: Option<&MailboxCursor>,
        limit: usize,
    ) -> Result<MailboxDeltaPage, LogError> {
        self.state
            .mailbox_delta_page_at(conv, prior, limit, super::network::unix_now())
    }
    pub(crate) fn mailbox_delta_events(
        &self,
        conv: &ConversationId,
        cursor: &MailboxCursor,
        ids: &[EventId],
        max_bytes: usize,
    ) -> Result<Vec<Event>, LogError> {
        self.state
            .mailbox_delta_events_at(conv, cursor, ids, max_bytes, super::network::unix_now())
    }
}
impl NetworkSyncStore for IndexedPostOffice {
    type View = IndexedRelayView;
    type HaveCursor = IndexedRelayHaveCursor;
    type ExportCursor = IndexedRelayExportCursor;
    fn open_view(&self, conv: &ConversationId) -> Result<Self::View, LogError> {
        self.state.network_view_at(conv, super::network::unix_now())
    }
    fn metadata(&self, view: &Self::View) -> Result<SyncMetadata, LogError> {
        self.state
            .network_metadata_at(view, super::network::unix_now())
    }
    fn validate_view(&self, view: &Self::View) -> Result<(), LogError> {
        self.state
            .network_validate_at(view, super::network::unix_now())
    }
    fn have_page(
        &self,
        view: &Self::View,
        after: Option<&Self::HaveCursor>,
        budget: IdPageBudget,
    ) -> Result<SyncPage<EventId, Self::HaveCursor>, LogError> {
        self.state
            .network_have_at(view, after, budget, super::network::unix_now())
    }
    fn export_page(
        &self,
        view: &Self::View,
        have: &HashSet<EventId>,
        after: Option<&Self::ExportCursor>,
        budget: ExportPageBudget,
    ) -> Result<ExportPage<Self::ExportCursor>, LogError> {
        self.state
            .network_export_at(view, have, after, budget, super::network::unix_now())
    }
    fn ingest(&mut self, event: Event) -> Result<AppendOutcome, LogError> {
        self.state.record(&event, super::network::unix_now(), None)
    }
    fn durable_have(&self, conv: &ConversationId, id: &EventId) -> Result<bool, LogError> {
        self.state
            .durable_have_at(conv, id, super::network::unix_now())
    }
    fn file_consent(&self, _: &ConversationId, _: &EventId) -> Result<FileConsentStatus, LogError> {
        Ok(FileConsentStatus::Pending)
    }
    fn signed_file_consent(
        &self,
        _: &ConversationId,
        _: &EventId,
    ) -> Result<Option<Event>, LogError> {
        Ok(None)
    }
    fn admission_denied(&self) -> bool {
        false
    }
}

/// Session-owned network authority. It contains no inventory collection and its
/// cloned lease cannot extend the separately owned exchange lifetime.
pub(crate) struct IndexedFederationStore {
    office: IndexedPostOffice,
    session: super::storage::federation::SessionLease,
}
impl IndexedFederationStore {
    pub(crate) fn new(
        office: &IndexedPostOffice,
        session: super::storage::federation::SessionLease,
    ) -> Self {
        Self {
            office: office.clone(),
            session,
        }
    }
    fn check_view(&self, view: &IndexedRelayView) -> Result<(), LogError> {
        IndexedRelayState::network_session_matches(view, &self.session)
    }
}
impl NetworkSyncStore for IndexedFederationStore {
    type View = IndexedRelayView;
    type HaveCursor = IndexedRelayHaveCursor;
    type ExportCursor = IndexedRelayExportCursor;
    fn open_view(&self, conv: &ConversationId) -> Result<Self::View, LogError> {
        self.office.state.network_view_with_session_at(
            conv,
            super::network::unix_now(),
            Some(&self.session),
        )
    }
    fn metadata(&self, view: &Self::View) -> Result<SyncMetadata, LogError> {
        self.check_view(view)?;
        self.office.metadata(view)
    }
    fn validate_view(&self, view: &Self::View) -> Result<(), LogError> {
        self.check_view(view)?;
        self.office.validate_view(view)
    }
    fn have_page(
        &self,
        view: &Self::View,
        after: Option<&Self::HaveCursor>,
        budget: IdPageBudget,
    ) -> Result<SyncPage<EventId, Self::HaveCursor>, LogError> {
        self.check_view(view)?;
        self.office.have_page(view, after, budget)
    }
    fn export_page(
        &self,
        view: &Self::View,
        have: &HashSet<EventId>,
        after: Option<&Self::ExportCursor>,
        budget: ExportPageBudget,
    ) -> Result<ExportPage<Self::ExportCursor>, LogError> {
        self.check_view(view)?;
        self.office.export_page(view, have, after, budget)
    }
    fn ingest(&mut self, event: Event) -> Result<AppendOutcome, LogError> {
        self.office
            .state
            .record_with_session_at(&event, super::network::unix_now(), &self.session)
    }
    fn durable_have(&self, conv: &ConversationId, id: &EventId) -> Result<bool, LogError> {
        self.office
            .state
            .session_custody_at(&self.session, conv, id, super::network::unix_now())
    }
    fn file_consent(
        &self,
        conv: &ConversationId,
        _: &EventId,
    ) -> Result<FileConsentStatus, LogError> {
        self.office
            .state
            .session_consent_at(&self.session, conv, super::network::unix_now())?;
        Ok(FileConsentStatus::Pending)
    }
    fn signed_file_consent(
        &self,
        conv: &ConversationId,
        _: &EventId,
    ) -> Result<Option<Event>, LogError> {
        self.office
            .state
            .session_consent_at(&self.session, conv, super::network::unix_now())?;
        Ok(None)
    }
    fn admission_denied(&self) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn relay_storage_observation_is_read_only() {
        let root = tempfile::tempdir().unwrap();
        let office = IndexedPostOffice::open_with_lease(
            ProfileStorageLease::acquire(root.path()).unwrap(),
            &root.path().join("relay.log"),
            "pw",
            DeviceIdentity::generate(),
        )
        .unwrap();
        let db = office.state.profile().database();
        let before = db.read(|c| Ok(c.total_changes())).unwrap();
        let commits = db.successful_write_commits();
        let first = office.storage_observation().unwrap();
        for _ in 0..8 {
            assert_eq!(office.storage_observation().unwrap(), first);
        }
        assert_eq!(first.retained_count, 0);
        assert!(!first.drain_requested);
        assert_eq!(db.read(|c| Ok(c.total_changes())).unwrap(), before);
        assert_eq!(db.successful_write_commits(), commits);
    }
    #[test]
    fn relay_ingest_observation_counts_real_outcomes_without_changing_business_state() {
        use crate::postoffice::diagnostics::HEALTH_TARGET;
        // libtest runs other fixtures concurrently. Capture only this test thread.
        thread_local! {
            static CAPTURE: std::cell::RefCell<Option<Vec<String>>> = const { std::cell::RefCell::new(None) };
        }
        struct Capture;
        impl log::Log for Capture {
            fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
                metadata.target() == HEALTH_TARGET && CAPTURE.with_borrow(Option::is_some)
            }
            fn log(&self, record: &log::Record<'_>) {
                if self.enabled(record.metadata()) {
                    CAPTURE.with_borrow_mut(|rows| {
                        rows.as_mut().unwrap().push(record.args().to_string())
                    });
                }
            }
            fn flush(&self) {}
        }
        log::set_logger(&Capture).unwrap();
        log::set_max_level(log::LevelFilter::Info);
        CAPTURE.set(Some(Vec::new()));
        let mut business = Vec::new();
        for enabled in [false, true] {
            let root = tempfile::tempdir().unwrap();
            let mut office = IndexedPostOffice::open_with_lease(
                ProfileStorageLease::acquire(root.path()).unwrap(),
                &root.path().join("relay.log"),
                "pw",
                DeviceIdentity::generate(),
            )
            .unwrap();
            Arc::get_mut(&mut office.state)
                .unwrap()
                .set_ingest_observation_for_test(enabled);
            let author = DeviceIdentity::generate();
            let recipient = DeviceIdentity::generate();
            let inner = Event::new(
                &author,
                ConversationId::new([186; 32]),
                1,
                vec![],
                1,
                1,
                crate::eventlog::EventKind::Message,
                vec![42],
            );
            let mailbox =
                crate::postoffice::opaque::RelayMailbox::federated(&author, &recipient.public())
                    .unwrap();
            let event = mailbox.wrap(&inner).unwrap();
            let profile = office.state.profile().clone();
            let database = profile.database();
            let before = database.read(|c| Ok(c.total_changes())).unwrap();
            assert!(matches!(
                office.ingest(event.clone()).unwrap(),
                AppendOutcome::Appended
            ));
            assert!(matches!(
                office.ingest(event.clone()).unwrap(),
                AppendOutcome::Duplicate
            ));
            assert!(matches!(
                office.ingest(inner),
                Err(LogError::AdmissionRejected(_))
            ));
            database.transaction(|c| {
                c.execute_batch("CREATE TEMP TRIGGER fail_observed_ingest BEFORE INSERT ON retained_events BEGIN SELECT RAISE(ABORT,'ingest fixture failure'); END;")?;
                Ok(())
            }).unwrap();
            let next = Event::new(
                &author,
                ConversationId::new([186; 32]),
                2,
                vec![],
                2,
                1,
                crate::eventlog::EventKind::Message,
                vec![43],
            );
            assert!(matches!(
                office.ingest(mailbox.wrap(&next).unwrap()),
                Err(LogError::Database(_))
            ));
            assert!(
                office
                    .durable_have(&event.conversation_id, &event.id)
                    .unwrap()
            );
            let after = database.read(|c| Ok(c.total_changes())).unwrap();
            let reads = office.state.body_read_counts();
            for _ in 0..8 {
                assert_eq!(
                    office.ingest_observation(),
                    enabled.then_some([1, 1, 1, 0, 1])
                );
            }
            assert_eq!(database.read(|c| Ok(c.total_changes())).unwrap(), after);
            assert_eq!(office.state.body_read_counts(), reads);
            business.push((
                after - before,
                office.state.physical_charge().unwrap().event_count,
            ));
            assert!(matches!(
                office.ingest(mailbox.wrap(&next).unwrap()),
                Err(LogError::Database(_))
            ));
            database
                .transaction(|c| {
                    c.execute_batch("DROP TRIGGER fail_observed_ingest")?;
                    Ok(())
                })
                .unwrap();
            assert!(matches!(
                office.ingest(mailbox.wrap(&next).unwrap()).unwrap(),
                AppendOutcome::Appended
            ));
            let lines = CAPTURE.replace(Some(Vec::new())).unwrap();
            assert_eq!(lines.len(), 2);
            assert!(
                lines[0]
                    .starts_with("operation=ingest_write state=deferred failures=1 elapsed_ms=")
            );
            assert!(
                lines[1]
                    .starts_with("operation=ingest_write state=recovered failures=2 elapsed_ms=")
            );
            assert!(lines.iter().all(|line| !line.contains("fixture")));
        }
        assert_eq!(
            business[0], business[1],
            "observation must preserve SQL/business outcomes"
        );
    }

    #[test]
    fn federation_store_cancellation_revokes_every_network_endpoint() {
        use crate::postoffice::storage::federation::{Direction, SessionOwner};
        use std::time::Instant;
        let root = tempfile::tempdir().unwrap();
        let office = IndexedPostOffice::open_with_lease(
            ProfileStorageLease::acquire(root.path()).unwrap(),
            &root.path().join("relay.log"),
            "pw",
            DeviceIdentity::generate(),
        )
        .unwrap();
        let owner = SessionOwner::begin(
            office.state.profile().clone(),
            Direction::Outbound,
            super::super::network::unix_now(),
            Instant::now(),
        )
        .unwrap();
        owner
            .lease()
            .receive_page(&[], true, super::super::network::unix_now())
            .unwrap();
        let mut store = IndexedFederationStore::new(&office, owner.lease());
        let conv = ConversationId::new([1; 32]);
        let view = store.open_view(&conv).unwrap();
        drop(owner);
        assert!(
            store.metadata(&view).is_err(),
            "cancelled authority must revoke metadata"
        );
        assert!(store.validate_view(&view).is_err());
        assert!(
            store
                .have_page(
                    &view,
                    None,
                    IdPageBudget {
                        ids: 1,
                        examined: 1
                    }
                )
                .is_err()
        );
        assert!(
            store
                .export_page(
                    &view,
                    &HashSet::new(),
                    None,
                    ExportPageBudget {
                        examined: 1,
                        events: 1,
                        encoded_bytes: 65519,
                        allocated_bytes: 65519
                    }
                )
                .is_err()
        );
        assert!(store.open_view(&conv).is_err());
        assert!(store.durable_have(&conv, &EventId::new([2; 32])).is_err());
        assert!(store.file_consent(&conv, &EventId::new([2; 32])).is_err());
        assert!(
            store
                .signed_file_consent(&conv, &EventId::new([2; 32]))
                .is_err()
        );
        let event = Event::new(
            &DeviceIdentity::generate(),
            conv,
            1,
            vec![],
            1,
            1,
            crate::eventlog::EventKind::Message,
            vec![1],
        );
        assert!(store.ingest(event).is_err());
    }
    #[test]
    fn relay_session_ingest_observation_counts_only_final_transaction_outcomes() {
        use crate::postoffice::storage::federation::{Direction, SessionOwner};
        let mut business = Vec::new();
        for enabled in [false, true] {
            let root = tempfile::tempdir().unwrap();
            let mut office = IndexedPostOffice::open_with_lease(
                ProfileStorageLease::acquire(root.path()).unwrap(),
                &root.path().join("relay.log"),
                "pw",
                DeviceIdentity::generate(),
            )
            .unwrap();
            Arc::get_mut(&mut office.state)
                .unwrap()
                .set_ingest_observation_for_test(enabled);
            let profile = office.state.profile().clone();
            let database = profile.database();
            let now = super::super::network::unix_now();
            let owner = SessionOwner::begin(
                profile.clone(),
                Direction::Outbound,
                now,
                std::time::Instant::now(),
            )
            .unwrap();
            let lease = owner.lease();
            lease.receive_page(&[], true, now).unwrap();
            let author = DeviceIdentity::generate();
            let recipient = DeviceIdentity::generate();
            let mailbox =
                crate::postoffice::opaque::RelayMailbox::federated(&author, &recipient.public())
                    .unwrap();
            let event = mailbox
                .wrap(&Event::new(
                    &author,
                    ConversationId::new([187; 32]),
                    1,
                    vec![],
                    1,
                    1,
                    crate::eventlog::EventKind::Message,
                    vec![42],
                ))
                .unwrap();
            let next = mailbox
                .wrap(&Event::new(
                    &author,
                    ConversationId::new([187; 32]),
                    2,
                    vec![],
                    2,
                    1,
                    crate::eventlog::EventKind::Message,
                    vec![43],
                ))
                .unwrap();
            let before = database.read(|c| Ok(c.total_changes())).unwrap();
            let mut store = IndexedFederationStore::new(&office, lease.clone());
            assert!(matches!(
                store.ingest(event.clone()).unwrap(),
                AppendOutcome::Appended
            ));
            assert!(matches!(
                store.ingest(event.clone()).unwrap(),
                AppendOutcome::Duplicate
            ));
            database.transaction(|c| {
                c.execute_batch("CREATE TEMP TRIGGER fail_observed_session AFTER INSERT ON retained_events BEGIN UPDATE relay_federation_sessions SET live=0; SELECT RAISE(FAIL,'observed authoritative failure'); END;")?;
                Ok(())
            }).unwrap();
            assert!(matches!(
                store.ingest(next.clone()),
                Err(LogError::Database(_))
            ));
            database.read(|c| lease.validate_on(c, true)).unwrap();
            assert!(
                office
                    .durable_have(&event.conversation_id, &event.id)
                    .unwrap()
            );
            assert!(
                !office
                    .durable_have(&next.conversation_id, &next.id)
                    .unwrap(),
                "rolled-back insert must not grant custody"
            );
            owner.cancel().unwrap();
            assert!(matches!(
                store.ingest(next.clone()),
                Err(LogError::AdmissionRejected(_))
            ));
            // A session from another actual profile fails before policy can
            // classify admission revocation as a peer-facing rejection.
            let foreign_root = tempfile::tempdir().unwrap();
            let foreign = IndexedPostOffice::open_with_lease(
                ProfileStorageLease::acquire(foreign_root.path()).unwrap(),
                &foreign_root.path().join("relay.log"),
                "pw",
                DeviceIdentity::generate(),
            )
            .unwrap();
            let foreign_owner = SessionOwner::begin(
                foreign.state.profile().clone(),
                Direction::Outbound,
                now,
                std::time::Instant::now(),
            )
            .unwrap();
            let mut mismatched = IndexedFederationStore::new(&office, foreign_owner.lease());
            assert!(matches!(
                mismatched.ingest(next),
                Err(LogError::StaleCursor)
            ));
            let after = database.read(|c| Ok(c.total_changes())).unwrap();
            let reads = office.state.body_read_counts();
            for _ in 0..8 {
                assert_eq!(
                    office.ingest_observation(),
                    enabled.then_some([1, 1, 1, 1, 1])
                );
            }
            assert_eq!(database.read(|c| Ok(c.total_changes())).unwrap(), after);
            assert_eq!(office.state.body_read_counts(), reads);
            business.push((
                after - before,
                office.state.physical_charge().unwrap().event_count,
            ));
        }
        assert_eq!(business[0], business[1]);
    }

    #[test]
    fn authoritative_write_error_survives_simultaneous_session_authority_loss() {
        use crate::postoffice::storage::federation::{Direction, SessionOwner};
        let root = tempfile::tempdir().unwrap();
        let office = IndexedPostOffice::open_with_lease(
            ProfileStorageLease::acquire(root.path()).unwrap(),
            &root.path().join("relay.log"),
            "pw",
            DeviceIdentity::generate(),
        )
        .unwrap();
        let author = DeviceIdentity::generate();
        let recipient = DeviceIdentity::generate();
        let inner = Event::new(
            &author,
            ConversationId::new([4; 32]),
            1,
            vec![],
            1,
            1,
            crate::eventlog::EventKind::Message,
            vec![42],
        );
        let event =
            crate::postoffice::opaque::RelayMailbox::federated(&author, &recipient.public())
                .unwrap()
                .wrap(&inner)
                .unwrap();
        let now = super::super::network::unix_now();
        let owner = SessionOwner::begin(
            office.state.profile().clone(),
            Direction::Outbound,
            now,
            std::time::Instant::now(),
        )
        .unwrap();
        let lease = owner.lease();
        lease.receive_page(&[], true, now).unwrap();
        office.state.profile().database().transaction(|c| {
            c.execute_batch("CREATE TRIGGER fail_session_insert AFTER INSERT ON retained_events BEGIN UPDATE relay_federation_sessions SET live=0; SELECT RAISE(FAIL,'authoritative-write-fixture'); END;")?;
            Ok(())
        }).unwrap();
        let mut store = IndexedFederationStore::new(&office, lease.clone());
        assert!(
            matches!(store.ingest(event.clone()), Err(LogError::Database(_))),
            "original database failure must survive authority loss"
        );
        assert_eq!(office.state.physical_charge().unwrap().event_count, 0);
        assert!(
            !office
                .durable_have(&event.conversation_id, &event.id)
                .unwrap()
        );
        office
            .state
            .profile()
            .database()
            .read(|c| lease.validate_on(c, true))
            .unwrap();
    }
    #[test]
    fn expected_local_unavailability_rolls_back_if_session_authority_is_lost() {
        use crate::postoffice::storage::federation::{Direction, SessionOwner};
        let root = tempfile::tempdir().unwrap();
        let office = IndexedPostOffice::open_with_lease(
            ProfileStorageLease::acquire(root.path()).unwrap(),
            &root.path().join("relay.log"),
            "pw",
            DeviceIdentity::generate(),
        )
        .unwrap();
        let now = super::super::network::unix_now();
        let owner = SessionOwner::begin(
            office.state.profile().clone(),
            Direction::Outbound,
            now,
            std::time::Instant::now(),
        )
        .unwrap();
        let lease = owner.lease();
        lease.receive_page(&[], true, now).unwrap();
        let result: Result<(), LogError> =
            office.state.session_transaction(now, Some(&lease), |c, _| {
                c.execute("UPDATE relay_federation_sessions SET live=0", [])?;
                c.execute(
                    "UPDATE relay_runtime SET next_touch=x'0000000000000009'",
                    [],
                )?;
                Err(LogError::RelayCapacityUnavailable)
            });
        assert!(matches!(result, Err(LogError::AdmissionRejected(_))));
        office
            .state
            .profile()
            .database()
            .read(|c| {
                lease.validate_on(c, true)?;
                let touch: Vec<u8> =
                    c.query_row("SELECT next_touch FROM relay_runtime", [], |r| r.get(0))?;
                assert_eq!(touch, 1u64.to_be_bytes());
                Ok(())
            })
            .unwrap();
    }
    #[test]
    fn constructor_consumes_one_lease_and_clones_hold_it_until_last_drop() {
        let root = tempfile::tempdir().unwrap();
        let identity = DeviceIdentity::generate();
        let (ed, x) = identity.secret_bytes();
        let office = IndexedPostOffice::open_with_lease(
            ProfileStorageLease::acquire(root.path()).unwrap(),
            &root.path().join("relay.log"),
            "pw",
            identity,
        )
        .unwrap();
        let clone = office.clone();
        drop(office);
        assert!(ProfileStorageLease::acquire(root.path()).is_err());
        drop(clone);
        let lease = ProfileStorageLease::acquire(root.path()).unwrap();
        assert!(
            IndexedPostOffice::open_with_lease(
                lease,
                &root.path().join("relay.log"),
                "wrong password",
                DeviceIdentity::from_secret_bytes(ed, x)
            )
            .is_err()
        );
        assert!(
            ProfileStorageLease::acquire(root.path()).is_ok(),
            "constructor errors must release the transferred lease"
        );
    }
    fn authority_fixture() -> (tempfile::TempDir, IndexedPostOffice, Event) {
        let root = tempfile::tempdir().unwrap();
        let office = IndexedPostOffice::open_with_lease(
            ProfileStorageLease::acquire(root.path()).unwrap(),
            &root.path().join("relay.log"),
            "pw",
            DeviceIdentity::generate(),
        )
        .unwrap();
        let author = DeviceIdentity::generate();
        let recipient = DeviceIdentity::generate();
        let event =
            crate::postoffice::opaque::RelayMailbox::federated(&author, &recipient.public())
                .unwrap()
                .wrap(&Event::new(
                    &author,
                    ConversationId::new([9; 32]),
                    1,
                    vec![],
                    1,
                    0,
                    crate::eventlog::EventKind::Message,
                    vec![1],
                ))
                .unwrap();
        office.state.record(&event, 100, None).unwrap();
        (root, office, event)
    }
    type AuthoritySnapshot = (Option<Vec<u8>>, i64, i64, Vec<u8>, i64, i64);
    fn authority_snapshot(office: &IndexedPostOffice) -> AuthoritySnapshot {
        office.state.profile().database().read(|c|Ok(c.query_row("SELECT expired_cutoff,inventory_visibility_epoch,(SELECT queued FROM relay_digest_preparation),next_touch,(SELECT sum(event_count) FROM event_conversations),(SELECT count(*) FROM relay_federation_local_entries) FROM relay_runtime",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?)))?)).unwrap()
    }
    #[test]
    fn initially_lost_session_authority_rolls_back_due_policy_across_every_role_boundary() {
        use crate::postoffice::storage::federation::{Direction, SessionOwner};
        use std::time::{Duration, Instant};
        for expired in [false, true] {
            for boundary in [
                "network",
                "record",
                "origins",
                "inventory",
                "frame",
                "mismatch_begin",
                "mismatch_step",
            ] {
                let (_root, office, event) = authority_fixture();
                let view = office.state.inventory_view_at(100).unwrap();
                let started = if expired {
                    Instant::now() - Duration::from_secs(31)
                } else {
                    Instant::now()
                };
                let owner = SessionOwner::begin(
                    office.state.profile().clone(),
                    Direction::Outbound,
                    100,
                    started,
                )
                .unwrap();
                let lease = owner.lease();
                if !expired {
                    lease.receive_page(&[], true, 100).unwrap();
                }
                let retained_owner = if expired {
                    Some(owner)
                } else {
                    drop(owner);
                    None
                };
                let before = authority_snapshot(&office);
                let now = 100 + super::super::MAX_RELAY_AGE.as_secs();
                let result = match boundary {
                    "network" => office
                        .state
                        .network_view_with_session_at(&event.conversation_id, now, Some(&lease))
                        .map(|_| ()),
                    "record" => office
                        .state
                        .record_with_session_at(&event, now, &lease)
                        .map(|_| ()),
                    "origins" => office
                        .state
                        .correct_known_origins_at(&lease, None, 512, now)
                        .map(|_| ()),
                    "inventory" => office
                        .state
                        .selected_inventory_page_at(&view, &lease, None, 512, now)
                        .map(|_| ()),
                    "frame" => office
                        .state
                        .finish_inventory_frame_at(&view, &lease, 0, true, now),
                    "mismatch_begin" => office
                        .state
                        .begin_inventory_mismatch_at(&view, &lease, None, now),
                    _ => office
                        .state
                        .inventory_mismatch_step_at(&view, &lease, 512, 16, now)
                        .map(|_| ()),
                };
                assert_eq!(
                    authority_snapshot(&office),
                    before,
                    "{boundary}: initially canceled/expired authority must roll back cutoff, visibility and derived mutations (expired={expired})"
                );
                assert!(
                    matches!(result, Err(LogError::AdmissionRejected(_))),
                    "{boundary}: lost session authority must cause rollback: {result:?}"
                );
                drop(retained_owner);
            }
        }
    }
    #[test]
    fn cancelled_missing_cache_inventory_cannot_commit_digest_demand() {
        use crate::postoffice::storage::federation::{Direction, SessionOwner};
        let (_root, office, _event) = authority_fixture();
        let view = office.state.inventory_view_at(100).unwrap();
        let owner = SessionOwner::begin(
            office.state.profile().clone(),
            Direction::Outbound,
            100,
            std::time::Instant::now(),
        )
        .unwrap();
        let lease = owner.lease();
        drop(owner);
        let before = authority_snapshot(&office);
        let result = office
            .state
            .selected_inventory_page_at(&view, &lease, None, 512, 100);
        assert_eq!(
            authority_snapshot(&office),
            before,
            "canceled cache miss must not commit derived demand"
        );
        assert!(matches!(result, Err(LogError::AdmissionRejected(_))));
    }
}
