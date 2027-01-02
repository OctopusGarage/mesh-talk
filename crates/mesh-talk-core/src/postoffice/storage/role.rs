//! Internal indexed relay policy and bounded reclamation. Network serving and
//! scheduler/runtime adoption remain separate owner work.
use super::*;
use crate::postoffice::{diagnostics::RelayCounters, live::ArrivalSource};
use crate::{
    eventlog::{
        AppendOutcome, ConversationId, Event, EventId,
        repository::{ConversationChargeMetadata, DomainChargeMetadata},
    },
    storage::profile::context::ProfileStorage,
};
use std::sync::Arc;

#[derive(Clone, Copy)]
pub(crate) enum RelayAdmission {
    OpaqueOnly,
    #[cfg(test)]
    LegacyCompatible,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct MailboxMetadata {
    pub first_seen: u64,
    pub touched: u64,
    /// Physical row count/charge, preserved by future logical retirement until GC.
    pub retained: ConversationChargeMetadata,
}

// A retired mailbox can have no arrival row and still have a nonzero
// version. Only a never-seen scope defaults to (0, 0).
struct MailboxObservation {
    metadata: Option<MailboxMetadata>,
    epoch: i64,
    revision: i64,
}

#[cfg(test)]
impl MailboxMetadata {
    pub(crate) fn expiry_deadline(&self) -> Option<u64> {
        self.first_seen
            .checked_add(super::super::MAX_RELAY_AGE.as_secs())
    }
}

#[cfg(test)]
pub(crate) struct RelayPolicyView {
    repository: crate::eventlog::repository::RepositoryPolicyView,
    conversation: ConversationId,
    cutoff: Option<u64>,
    first_seen: u64,
}
struct ArrivalState {
    first_seen: u64,
    touched: u64,
    pending: bool,
}

type FederationPeerKey = ([u8; 32], [u8; 32]);
#[derive(Default)]
struct FederationOrder {
    recent: Option<(u64, ConversationId)>,
    peers: std::collections::HashMap<FederationPeerKey, FederationCursor>,
}
#[derive(Default)]
struct FederationCursor {
    after: Option<ConversationId>,
    consumed: Option<u64>,
    fair_turn_due: bool,
}
impl FederationOrder {
    fn cursor(&mut self, peer: &crate::identity::device::PublicIdentity) -> &mut FederationCursor {
        let key = (peer.ed25519_pub, peer.x25519_pub);
        if self.peers.len() >= 1024 && !self.peers.contains_key(&key) {
            self.peers.clear();
        }
        self.peers.entry(key).or_default()
    }
}
pub(crate) struct IndexedRelayState {
    pub(in crate::postoffice) plain: super::super::plain_custody::PlainCustody,
    profile: Arc<ProfileStorage>,
    repository: EventRepository,
    admission: RelayAdmission,
    pub(in crate::postoffice) preparation_epoch: std::sync::atomic::AtomicU64,
    changes: tokio::sync::watch::Sender<u64>,
    limits: capacity::RelayLimits,
    work_changes: tokio::sync::watch::Sender<u64>,
    pub(in crate::postoffice) live: crate::postoffice::live::LiveMail,
    federation_order: std::sync::Mutex<FederationOrder>,
    ingest_health: std::sync::Mutex<super::super::diagnostics::FailureSeries>,
    pub(in crate::postoffice) counters: Option<Box<RelayCounters>>,
}
impl IndexedRelayState {
    /// Takes the existing shared profile; never opens another connection/KDF/cache.
    /// This internal foundation deliberately implements no serving/sync trait.
    pub(crate) fn from_profile(
        profile: Arc<ProfileStorage>,
        admission: RelayAdmission,
    ) -> Result<Self, LogError> {
        validate(profile.database())?;
        profile.database().transaction(|c| {
            require_ready(c)?;
            c.execute_batch("CREATE TABLE IF NOT EXISTS relay_pressure_retired(
                id BLOB PRIMARY KEY CHECK(length(id)=32), expires INTEGER NOT NULL
            ) STRICT;
            CREATE INDEX IF NOT EXISTS relay_pressure_expiry ON relay_pressure_retired(expires);
            CREATE TABLE IF NOT EXISTS relay_pressure_target(
                singleton INTEGER PRIMARY KEY CHECK(singleton=1), cost INTEGER NOT NULL CHECK(cost>0)
            ) STRICT;")?;
            policy::initialize_short_retention(c)
        })?;
        let repository = profile.events()?;
        Ok(Self {
            plain: super::super::plain_custody::PlainCustody::open(profile.clone())?,
            profile,
            repository,
            admission,
            preparation_epoch: Default::default(),
            changes: tokio::sync::watch::channel(0).0,
            limits: capacity::RelayLimits::default(),
            work_changes: tokio::sync::watch::channel(0).0,
            live: Default::default(),
            federation_order: Default::default(),
            ingest_health: Default::default(),
            counters: (std::env::var_os("MESH_TALK_TRACE_WORK").as_deref()
                == Some(std::ffi::OsStr::new("1")))
            .then(Box::default),
        })
    }
    pub(crate) fn storage_observation(
        &self,
    ) -> Result<crate::postoffice::indexed::RelayStorageObservation, LogError> {
        self.profile.database().read(|c| {
            require_ready(c)?;
            let values: (i64, i64, bool, i64, i64, i64) = c.prepare_cached(
                "SELECT d.event_count,d.estimated_bytes,r.drain_requested,d.source_revision,d.next_commit,r.inventory_visibility_epoch FROM event_domains d CROSS JOIN relay_runtime r WHERE d.domain=?1 AND r.singleton=1",
            )?.query_row([RELAY_EVENTS.0.as_slice()], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?)))?;
            let checked = |value: i64| u64::try_from(value).map_err(|_| invalid("negative relay observation counter"));
            let physical = crate::storage::database::PhysicalStats::read_on(c)?;
            Ok(crate::postoffice::indexed::RelayStorageObservation {
                retained_count: checked(values.0)?,
                retained_bytes: checked(values.1)?,
                drain_requested: values.2,
                source_revision: checked(values.3)?,
                next_commit: checked(values.4)?,
                visibility: checked(values.5)?,
                database_changes: c.total_changes(),
                page_size: physical.page_size,
                page_count: physical.page_count,
                free_pages: physical.freelist_count,
                write_observer_enabled: self.profile.database().work_observation_enabled(),
            })
        })
    }
    /// Cumulative committed append, duplicate, peer-classified rejection, local
    /// unavailability and authoritative failure counts. No storage access.
    pub(crate) fn ingest_observation(&self) -> Option<[u64; 5]> {
        // Independent relaxed loads are an approximate concurrent snapshot;
        // cumulative committed appends are not current retained-store growth.
        self.counters.as_ref().map(|counts| {
            std::array::from_fn(|index| {
                counts.ingest[index].load(std::sync::atomic::Ordering::Relaxed)
            })
        })
    }
    fn observe_ingest(&self, result: &Result<AppendOutcome, LogError>) {
        let index = match result {
            Ok(AppendOutcome::Appended) => 0,
            Ok(AppendOutcome::Duplicate) => 1,
            Err(error) if error.is_peer_rejection() => 2,
            Err(
                LogError::RelayMailboxUnavailable
                | LogError::ConversationRetiring
                | LogError::StaleCursor
                | LogError::RelayCapacityUnavailable
                | LogError::RelayEventTooLarge,
            ) => 3,
            Err(_) => 4,
        };
        if matches!(index, 0 | 4)
            && log::log_enabled!(target: super::super::diagnostics::HEALTH_TARGET, log::Level::Warn)
        {
            let change = self.ingest_health.lock().ok().and_then(|mut health| {
                if let Err(error) = result {
                    health.failure_at(
                        std::time::Instant::now(),
                        super::super::diagnostics::failure_class(error),
                    )
                } else {
                    health.recovery()
                }
            });
            if let Some(change) = change {
                change.emit("ingest_write");
            }
        }
        if let Some(counts) = &self.counters {
            RelayCounters::increment(&counts.ingest[index]);
        }
    }
    #[cfg(test)]
    pub(crate) fn set_ingest_observation_for_test(&mut self, enabled: bool) {
        self.counters = enabled.then(Box::default);
    }
    pub(crate) fn subscribe_changes(&self) -> tokio::sync::watch::Receiver<u64> {
        self.changes.subscribe()
    }
    pub(crate) fn subscribe_work(&self) -> tokio::sync::watch::Receiver<u64> {
        self.work_changes.subscribe()
    }
    pub(in crate::postoffice) fn notify_plain_custody_work(&self) {
        self.work_changes
            .send_modify(|generation| *generation = generation.wrapping_add(1));
    }
    pub(crate) fn profile(&self) -> &Arc<ProfileStorage> {
        &self.profile
    }
    pub(crate) fn federation_cursor(
        &self,
        peer: &crate::identity::device::PublicIdentity,
    ) -> Option<ConversationId> {
        self.federation_order
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .peers
            .get(&(peer.ed25519_pub, peer.x25519_pub))
            .and_then(|cursor| cursor.after)
    }
    /// Reorder only proven mismatches. A failed expedited transfer cannot
    /// advance the regular pivot or win the next turn, even under new arrivals.
    pub(crate) fn prioritize_local_arrival(
        &self,
        peer: &crate::identity::device::PublicIdentity,
        ids: &mut [ConversationId],
    ) -> bool {
        if ids.len() < 2 {
            return false;
        }
        let mut order = self
            .federation_order
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let Some((generation, recent)) = order.recent else {
            return false;
        };
        let Some(index) = ids.iter().position(|id| *id == recent) else {
            return false;
        };
        let cursor = order.cursor(peer);
        if cursor.fair_turn_due || cursor.consumed == Some(generation) {
            return false;
        }
        cursor.consumed = Some(generation);
        if index == 0 {
            return false;
        }
        ids[..=index].rotate_right(1);
        cursor.fair_turn_due = true;
        true
    }
    pub(crate) fn advance_federation_cursor(
        &self,
        peer: &crate::identity::device::PublicIdentity,
        id: ConversationId,
    ) {
        let mut order = self
            .federation_order
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let cursor = order.cursor(peer);
        cursor.after = Some(id);
        cursor.fair_turn_due = false;
    }
    #[cfg(test)]
    pub(crate) fn body_read_counts(&self) -> (usize, usize) {
        self.repository.body_read_counts()
    }
    #[cfg(test)]
    pub(crate) fn physical_charge(
        &self,
    ) -> Result<crate::eventlog::repository::DomainChargeMetadata, LogError> {
        self.profile.database().read(|c| {
            require_ready(c)?;
            self.repository.domain_charge_on(c)
        })
    }
    #[cfg(test)]
    pub(crate) fn mailbox_metadata(
        &self,
        conversation: &ConversationId,
    ) -> Result<Option<MailboxMetadata>, LogError> {
        self.profile.database().read(|c| {
            require_ready(c)?;
            self.mailbox_on(c, conversation)
        })
    }
    fn arrival_on(
        &self,
        c: &Connection,
        conversation: &ConversationId,
    ) -> Result<Option<ArrivalState>, LogError> {
        let arrival: Option<(Vec<u8>,Vec<u8>,i64)> = c.prepare_cached("SELECT first_seen,touched,pending FROM relay_mailboxes WHERE domain=?1 AND conversation=?2")?.query_row(
            params![RELAY_ARRIVALS.as_slice(),conversation.as_bytes().as_slice()],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional()?;
        arrival
            .map(|(first, touched, pending)| {
                if !(0..=1).contains(&pending) {
                    return Err(invalid("invalid relay pending marker"));
                }
                Ok(ArrivalState {
                    first_seen: decode_time(first)?,
                    touched: decode_time(touched)?,
                    pending: pending == 1,
                })
            })
            .transpose()
    }
    fn mailbox_on(
        &self,
        c: &Connection,
        conversation: &ConversationId,
    ) -> Result<Option<MailboxMetadata>, LogError> {
        Ok(self.observe_mailbox_on(c, conversation)?.metadata)
    }
    fn observe_mailbox_on(
        &self,
        c: &Connection,
        conversation: &ConversationId,
    ) -> Result<MailboxObservation, LogError> {
        let arrival = self.arrival_on(c, conversation)?;
        self.mailbox_with_arrival_on(c, conversation, arrival)
    }
    // Reuse only inside the caller's current connection transaction. This does
    // not cache arrival state across operations or skip retained-role checks.
    fn mailbox_with_arrival_on(
        &self,
        c: &Connection,
        conversation: &ConversationId,
        arrival: Option<ArrivalState>,
    ) -> Result<MailboxObservation, LogError> {
        let charge = self.repository.conversation_charge_on(c, conversation)?;
        let metadata = match (arrival, charge.filter(|m| m.count > 0 || m.retiring)) {
            (None, None) => None,
            (Some(arrival), Some(retained)) => {
                if arrival.pending != retained.retiring {
                    return Err(invalid("relay pending and repository lifecycle disagree"));
                }
                Some(MailboxMetadata {
                    first_seen: arrival.first_seen,
                    touched: arrival.touched,
                    retained,
                })
            }
            _ => return Err(invalid("relay arrival and retained mailbox disagree")),
        };
        Ok(MailboxObservation {
            metadata,
            epoch: charge.map_or(0, |scope| scope.destructive_epoch),
            revision: charge.map_or(0, |scope| scope.revision),
        })
    }
    /// Exact physically retained row, revalidated on the shared current connection.
    /// This does NOT assert expiry-safe positive custody; no runtime may serve it yet.
    #[cfg(test)]
    pub(crate) fn retained_event(&self, id: &EventId) -> Result<Option<Event>, LogError> {
        self.profile.database().read(|c| {
            require_ready(c)?;
            let event = self.repository.get_on(c, id)?;
            if let Some(event) = &event {
                self.mailbox_on(c, &event.conversation_id)?
                    .ok_or_else(|| invalid("retained relay event lacks arrival"))?;
            }
            Ok(event)
        })
    }
    /// A full direct deposit may spend one existing maintenance slice and
    /// retry once. Never wait for a sweeper under the caller's grant lock.
    /// Larger deficits stay with the durable maintenance owner.
    pub(crate) fn record_with_reclaim(
        &self,
        event: &Event,
        origin: Option<u64>,
    ) -> Result<AppendOutcome, LogError> {
        let now = crate::postoffice::network::unix_now;
        match self.record(event, now(), origin) {
            Err(LogError::RelayCapacityUnavailable) => {
                self.maintenance_step_at(now(), maintenance::RelayMaintenanceBudget::default())?;
                self.record(event, now(), origin)
            }
            result => result,
        }
    }

    /// `origin` is a session hint from an authenticated trusted federation peer.
    /// Unknown inventory alone has no durable-write operation. Validate again at
    /// actual acceptance; an earlier origin can correct a signed duplicate.
    pub(crate) fn record(
        &self,
        event: &Event,
        now: u64,
        origin: Option<u64>,
    ) -> Result<AppendOutcome, LogError> {
        let result = self.policy_transaction(now, |c, cutoff| {
            self.record_on(c, cutoff, event, now, origin)
        });
        self.observe_ingest(&result);
        if matches!(result, Ok(AppendOutcome::Appended)) {
            let source = if origin.is_none() {
                ArrivalSource::Participant
            } else {
                ArrivalSource::Federation
            };
            self.notify_committed_mail(event, source);
        }
        result
    }
    // An import can race a directed offer or inventory repair. Only the
    // first durable append publishes the hint. Replicas never start a search.
    fn notify_committed_mail(&self, event: &Event, source: ArrivalSource) {
        use crate::postoffice::opaque::RelayMailbox;
        let mailbox = event.conversation_id;
        if !RelayMailbox::is_federated_id(&mailbox)
            || RelayMailbox::short_expiry(&mailbox).is_some()
        {
            return;
        }
        if source == ArrivalSource::Participant {
            self.live
                .note_participant(mailbox, std::time::Instant::now());
        }
        if source != ArrivalSource::Federation {
            let mut order = self
                .federation_order
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let generation = order.recent.map_or(1, |(last, _)| last.wrapping_add(1));
            order.recent = Some((generation, mailbox));
        }
        let _ = self.live.arrivals.send(crate::postoffice::live::Arrival {
            mailbox,
            id: event.id,
            source,
        });
    }

    pub(crate) fn record_upstream(
        &self,
        upstream: &crate::postoffice::office_ingress::OfficeIngress,
        event: &Event,
        previous: i64,
        cursor: i64,
        expires_ms: u64,
    ) -> Result<(), LogError> {
        if !upstream.matches(&self.profile, event.conversation_id.as_bytes()) {
            return Err(LogError::StaleCursor);
        }
        let now = crate::postoffice::network::unix_now();
        let result = self.policy_transaction(now, |c, cutoff| {
            // The policy owner may commit housekeeping on a stale cursor.
            // Check it before accepting mail under the same write transaction.
            upstream.validate_import_on(c, previous, cursor)?;
            let origin = super::super::indexed::custody_origin(expires_ms, now)?;
            let outcome = match self.record_on(c, cutoff, event, now, Some(origin)) {
                // A verified replay of an intentionally discarded envelope
                // must not pin the import cursor ahead of newer mail.
                Err(LogError::RelayCopyRetired) => {
                    upstream.advance_on(c, previous, cursor)?;
                    return Ok(AppendOutcome::Duplicate);
                }
                result => result?,
            };
            if self
                .eligible_on(c, &event.conversation_id, cutoff)?
                .is_none()
            {
                return Err(LogError::RelayMailboxUnavailable);
            }
            if matches!(outcome, AppendOutcome::Appended) {
                upstream.mark_echo_on(c, event.id.as_bytes())?;
            }
            upstream.advance_on(c, previous, cursor)?;
            Ok(outcome)
        });
        self.observe_ingest(&result);
        if matches!(result, Ok(AppendOutcome::Appended)) {
            self.notify_committed_mail(event, ArrivalSource::Upstream);
        }
        result.map(|_| ())
    }

    fn record_on(
        &self,
        c: &Connection,
        cutoff: Option<u64>,
        event: &Event,
        now: u64,
        origin: Option<u64>,
    ) -> Result<AppendOutcome, LogError> {
        let next_touch = require_ready(c)?;
        let short_deadline =
            super::super::opaque::RelayMailbox::short_expiry(&event.conversation_id);
        if let Some(deadline) = short_deadline {
            if deadline <= now
                || deadline > now.saturating_add(super::super::SHORT_ATTACHMENT_AGE.as_secs())
            {
                return Err(LogError::RelayMailboxUnavailable);
            }
            self.ensure_short_scope_available(c, &event.conversation_id)?;
        }
        if matches!(self.admission, RelayAdmission::OpaqueOnly)
            && !super::super::opaque::envelope_shape(event)
        {
            return Err(LogError::AdmissionRejected(
                "post office requires an opaque envelope".into(),
            ));
        }
        if let Some(seen) = origin {
            let expired = seen
                .checked_add(super::super::MAX_RELAY_AGE.as_secs())
                .is_some_and(|deadline| deadline <= now);
            let future = now.checked_add(300).is_some_and(|latest| seen > latest);
            if !super::super::opaque::RelayMailbox::is_federated_id(&event.conversation_id)
                || expired
                || future
                || (short_deadline.is_some()
                    && seen
                        != super::super::federation_retention_origin(&event.conversation_id, seen))
            {
                return Err(LogError::AdmissionRejected(
                    "federated mailbox arrival is expired or invalid".into(),
                ));
            }
        }
        // The short federation wire horizon is a compatibility value.
        // Local residence still starts at actual admission.
        let origin = origin.filter(|_| short_deadline.is_none());
        let prior = self.mailbox_on(c, &event.conversation_id)?;
        let first = origin.unwrap_or(now).min(now);
        let lowered = prior.is_some_and(|m| origin.is_some() && first < m.first_seen);
        let effective_first = prior.map_or(first, |m| if lowered { first } else { m.first_seen });
        // The repository authenticates duplicates and all new growth before
        // this role may schedule drain or persist an origin correction.
        let mut following_touch = None;
        let outcome = self.repository.append_with_gate_on(c, event, |cost| {
            if cutoff.is_some_and(|cutoff| effective_first <= cutoff) {
                return Ok(crate::eventlog::repository::AppendGate::Block(
                    capacity::RelayBlock::Unavailable,
                ));
            }
            following_touch = Some(
                next_touch
                    .checked_add(1)
                    .ok_or(LogError::RepositoryCounterExhausted)?,
            );
            if c.prepare_cached(
                "SELECT EXISTS(SELECT 1 FROM relay_pressure_retired WHERE id=?1 AND expires>?2)",
            )?
            .query_row(
                params![
                    event.id.as_bytes().as_slice(),
                    i64::try_from(now).unwrap_or(i64::MAX)
                ],
                |r| r.get::<_, bool>(0),
            )? {
                return Err(LogError::RelayCopyRetired);
            }
            self.capacity_gate_on(c, cost)
        })?;
        let outcome = match outcome {
            crate::eventlog::repository::GatedAppend::Accepted(outcome) => outcome,
            crate::eventlog::repository::GatedAppend::Blocked(reason) => return Err(reason.error()),
        };
        fault_cut(c, "event")?;
        let appended = matches!(outcome, AppendOutcome::Appended);
        let mailbox = event.conversation_id.as_bytes().as_slice();
        if appended {
            let following = following_touch
                .ok_or_else(|| invalid("accepted relay growth lacks reserved touch"))?;
            if prior.is_none() {
                c.execute(
                        "INSERT INTO relay_mailboxes(domain,conversation,first_seen,touched) VALUES(?1,?2,?3,?4)",
                        params![RELAY_ARRIVALS.as_slice(), mailbox,
                            first.to_be_bytes().as_slice(), next_touch.to_be_bytes().as_slice()],
                    )?;
            } else if lowered {
                c.execute(
                    "UPDATE relay_mailboxes SET first_seen=?3 WHERE domain=?1 AND conversation=?2",
                    params![
                        RELAY_ARRIVALS.as_slice(),
                        mailbox,
                        first.to_be_bytes().as_slice()
                    ],
                )?;
            }
            fault_cut(c, "arrival")?;
            c.execute(
                "UPDATE relay_mailboxes SET touched=?3 WHERE domain=?1 AND conversation=?2",
                params![
                    RELAY_ARRIVALS.as_slice(),
                    mailbox,
                    next_touch.to_be_bytes().as_slice()
                ],
            )?;
            fault_cut(c, "touch")?;
            c.execute(
                "UPDATE relay_runtime SET next_touch=?1 WHERE singleton=1",
                [following.to_be_bytes().as_slice()],
            )?;
        } else if lowered {
            c.execute(
                "UPDATE relay_mailboxes SET first_seen=?3 WHERE domain=?1 AND conversation=?2",
                params![
                    RELAY_ARRIVALS.as_slice(),
                    mailbox,
                    first.to_be_bytes().as_slice()
                ],
            )?;
        }
        if lowered {
            inventory::invalidate_visibility_on(c)?;
        }
        if appended && prior.is_none() {
            let epoch:i64=c.query_row("SELECT destructive_epoch FROM event_conversations WHERE domain=?1 AND conversation=?2",params![RELAY_EVENTS.0.as_slice(),mailbox],|r|r.get(0))?;
            if epoch > 0 {
                inventory::invalidate_visibility_on(c)?;
            }
        }
        fault_cut(c, "runtime")?;
        let cutoff = self.advance_cutoff_on(c, now)?;
        self.eligible_on(c, &event.conversation_id, cutoff)?;

        Ok(outcome)
    }
}
pub(super) fn decode_time(bytes: Vec<u8>) -> Result<u64, LogError> {
    Ok(u64::from_be_bytes(
        bytes
            .try_into()
            .map_err(|_| invalid("invalid relay timestamp"))?,
    ))
}
pub(super) fn fault_cut(_c: &Connection, _point: &str) -> Result<(), LogError> {
    #[cfg(test)]
    if super::role_tests::CUT.with(|v| v.get() == Some(_point)) {
        if _point == "commit" {
            // A genuine deferred constraint fails COMMIT, after the closure has
            // succeeded. rusqlite rolls back on drop; the database owner faults.
            _c.execute_batch("CREATE TEMP TABLE relay_fault_parent(id INTEGER PRIMARY KEY); CREATE TEMP TABLE relay_fault_child(id INTEGER REFERENCES relay_fault_parent(id) DEFERRABLE INITIALLY DEFERRED); INSERT INTO relay_fault_child VALUES(1);")?;
        } else {
            return Err(invalid("injected relay transaction cut"));
        }
    }
    Ok(())
}

mod capacity;
pub(crate) mod delta;
pub(crate) mod maintenance;
pub(crate) mod network;
mod policy;

mod federation;

pub(crate) mod inventory;
