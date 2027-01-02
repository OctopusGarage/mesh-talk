//! Durable monotonic expiry policy; no history walk or idle mutation.
use super::*;
use mesh_talk_protocol::mailbox::{
    RelayMailbox, SHORT_ATTACHMENT_MAX_EXPIRY, SHORT_FEDERATED_PREFIX, SHORT_LOCAL_PREFIX,
};

const SHORT_RETENTION_SCHEMA: &str = "CREATE TABLE relay_short_retention(singleton INTEGER PRIMARY KEY CHECK(singleton=1), cutoff BLOB NOT NULL CHECK(typeof(cutoff)='blob' AND length(cutoff)=8));";

pub(super) fn initialize_short_retention(c: &Connection) -> Result<(), LogError> {
    let exists: bool = c.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='relay_short_retention')",
        [],
        |r| r.get(0),
    )?;
    if !exists {
        c.execute_batch(SHORT_RETENTION_SCHEMA)?;
        c.execute(
            "INSERT INTO relay_short_retention VALUES(1,?1)",
            [0u64.to_be_bytes().as_slice()],
        )?;
    }
    validate_ddl(c, SHORT_RETENTION_SCHEMA)
}

/// Locator prefixes and big-endian deadlines form contiguous primary-key ranges.
fn short_scope_bound(prefix: &[u8; 8], expiry: u64, last: bool) -> [u8; 32] {
    let mut key = if last { [255; 32] } else { [0; 32] };
    key[..8].copy_from_slice(prefix);
    key[8..16].copy_from_slice(&expiry.to_be_bytes());
    key
}

pub(super) const SELECT_NEXT_AFTER: &str = "SELECT first_seen FROM relay_mailboxes WHERE domain=CAST(?1 AS BLOB) AND pending=0 AND first_seen>CAST(?2 AS BLOB) ORDER BY first_seen,conversation LIMIT 1";
pub(super) const SELECT_NEXT_FIRST: &str = "SELECT first_seen FROM relay_mailboxes WHERE domain=CAST(?1 AS BLOB) AND pending=0 ORDER BY first_seen,conversation LIMIT 1";
impl IndexedRelayState {
    pub(super) fn short_cutoff_on(&self, c: &Connection) -> Result<u64, LogError> {
        decode_time(
            c.prepare_cached("SELECT cutoff FROM relay_short_retention WHERE singleton=1")?
                .query_row([], |row| row.get(0))?,
        )
    }

    pub(super) fn short_scope_on(
        &self,
        c: &Connection,
        after: Option<u64>,
        through: u64,
    ) -> Result<Option<ConversationId>, LogError> {
        let through = through.min(SHORT_ATTACHMENT_MAX_EXPIRY);
        let lower = after.map_or(0, |cutoff| cutoff.saturating_add(1));
        if lower > through {
            return Ok(None);
        }
        let mut selected = None;
        let mut query = c.prepare_cached(
            "SELECT conversation FROM relay_mailboxes WHERE domain=CAST(?1 AS BLOB) AND conversation>=CAST(?2 AS BLOB) AND conversation<=CAST(?3 AS BLOB) AND pending=0 ORDER BY conversation LIMIT 1"
        )?;
        for prefix in [SHORT_LOCAL_PREFIX, SHORT_FEDERATED_PREFIX] {
            let value: Option<Vec<u8>> = query
                .query_row(
                    params![
                        RELAY_ARRIVALS.as_slice(),
                        short_scope_bound(prefix, lower, false).as_slice(),
                        short_scope_bound(prefix, through, true).as_slice()
                    ],
                    |r| r.get(0),
                )
                .optional()?;
            if let Some(value) = value {
                let id = ConversationId::new(
                    value
                        .try_into()
                        .map_err(|_| invalid("invalid short relay scope"))?,
                );
                if selected.is_none_or(|current| {
                    RelayMailbox::short_expiry(&id) < RelayMailbox::short_expiry(&current)
                }) {
                    selected = Some(id);
                }
            }
        }
        Ok(selected)
    }

    pub(super) fn next_short_deadline_on(&self, c: &Connection) -> Result<Option<u64>, LogError> {
        let cutoff = self.short_cutoff_on(c)?;
        Ok(self
            .short_scope_on(c, Some(cutoff), u64::MAX)?
            .as_ref()
            .and_then(RelayMailbox::short_expiry))
    }

    pub(super) fn ensure_short_scope_available(
        &self,
        c: &Connection,
        scope: &ConversationId,
    ) -> Result<(), LogError> {
        if let Some(expiry) = RelayMailbox::short_expiry(scope)
            && expiry <= self.short_cutoff_on(c)?
        {
            return Err(LogError::RelayMailboxUnavailable);
        }
        Ok(())
    }

    pub(super) fn cutoff_on(&self, c: &Connection) -> Result<Option<u64>, LogError> {
        let value: Option<Vec<u8>> = c
            .prepare_cached("SELECT expired_cutoff FROM relay_runtime WHERE singleton=1")?
            .query_row([], |r| r.get(0))?;
        value.map(decode_time).transpose()
    }
    pub(super) fn next_arrival_on(
        &self,
        c: &Connection,
        cutoff: Option<u64>,
    ) -> Result<Option<u64>, LogError> {
        let value: Option<Vec<u8>> = if let Some(cutoff) = cutoff {
            c.prepare_cached(SELECT_NEXT_AFTER)?
                .query_row(
                    params![RELAY_ARRIVALS.as_slice(), cutoff.to_be_bytes().as_slice()],
                    |r| r.get(0),
                )
                .optional()?
        } else {
            c.prepare_cached(SELECT_NEXT_FIRST)?
                .query_row([RELAY_ARRIVALS.as_slice()], |r| r.get(0))
                .optional()?
        };
        value.map(decode_time).transpose()
    }
    pub(super) fn advance_cutoff_on(
        &self,
        c: &Connection,
        now: u64,
    ) -> Result<Option<u64>, LogError> {
        let short_cutoff = self.short_cutoff_on(c)?;
        if self.short_scope_on(c, Some(short_cutoff), now)?.is_some() {
            c.execute(
                "UPDATE relay_short_retention SET cutoff=?1 WHERE singleton=1",
                [now.to_be_bytes().as_slice()],
            )?;
            inventory::invalidate_visibility_on(c)?;
        }
        let cutoff = self.cutoff_on(c)?;
        let deadline = self
            .next_arrival_on(c, cutoff)?
            .and_then(|first| first.checked_add(super::super::super::MAX_RELAY_AGE.as_secs()));
        if deadline.is_some_and(|deadline| deadline <= now) {
            let candidate = now
                .checked_sub(super::super::super::MAX_RELAY_AGE.as_secs())
                .ok_or_else(|| invalid("relay deadline arithmetic disagrees"))?;
            let next = cutoff.map_or(candidate, |old| old.max(candidate));
            c.execute(
                "UPDATE relay_runtime SET expired_cutoff=?1 WHERE singleton=1",
                [next.to_be_bytes().as_slice()],
            )?;
            inventory::invalidate_visibility_on(c)?;
            fault_cut(c, "cutoff")?;
            return Ok(Some(next));
        }
        Ok(cutoff)
    }
    /// Expected local availability outcomes commit policy state before observation.
    /// All authoritative storage and validation failures retain rollback semantics.
    pub(super) fn policy_transaction<T>(
        &self,
        now: u64,
        operation: impl FnOnce(&Connection, Option<u64>) -> Result<T, LogError>,
    ) -> Result<T, LogError> {
        self.transaction_notifying(now, true, operation)
    }
    pub(super) fn derived_transaction<T>(
        &self,
        now: u64,
        operation: impl FnOnce(&Connection, Option<u64>) -> Result<T, LogError>,
    ) -> Result<T, LogError> {
        self.transaction_notifying(now, false, operation)
    }
    /// Session authority fences the whole callback, including initial failures
    /// after cutoff advancement. Expected availability is commit-preserving only
    /// while the current session still owns authority.
    pub(super) fn session_derived_transaction<T>(
        &self,
        now: u64,
        session: Option<&crate::postoffice::storage::federation::SessionLease>,
        complete: bool,
        operation: impl FnOnce(&Connection, Option<u64>) -> Result<T, LogError>,
    ) -> Result<T, LogError> {
        self.transaction_with_session(now, session, complete, false, operation)
    }
    pub(super) fn session_policy_transaction<T>(
        &self,
        now: u64,
        session: &crate::postoffice::storage::federation::SessionLease,
        complete: bool,
        operation: impl FnOnce(&Connection, Option<u64>) -> Result<T, LogError>,
    ) -> Result<T, LogError> {
        self.transaction_with_session(now, Some(session), complete, true, operation)
    }
    fn transaction_with_session<T>(
        &self,
        now: u64,
        session: Option<&crate::postoffice::storage::federation::SessionLease>,
        complete: bool,
        visible_writes: bool,
        operation: impl FnOnce(&Connection, Option<u64>) -> Result<T, LogError>,
    ) -> Result<T, LogError> {
        if session.is_some_and(|s| !s.belongs_to(&self.profile)) {
            return Err(LogError::StaleCursor);
        }
        self.transaction_notifying(now, visible_writes, |c, cutoff| {
            let result = (|| {
                if let Some(session) = session {
                    session.validate_on(c, complete)?;
                }
                operation(c, cutoff)
            })();
            match session {
                Some(session) => session.finish_on(c, complete, result),
                None => result,
            }
        })
    }
    fn transaction_notifying<T>(
        &self,
        now: u64,
        visible_writes: bool,
        operation: impl FnOnce(&Connection, Option<u64>) -> Result<T, LogError>,
    ) -> Result<T, LogError> {
        let (result, changed, visible_changed) = self.profile.database().transaction(|c| {
            require_ready(c)?;
            let before = c.total_changes();
            let visibility: i64 = c
                .prepare_cached(
                    "SELECT inventory_visibility_epoch FROM relay_runtime WHERE singleton=1",
                )?
                .query_row([], |r| r.get(0))?;
            let cutoff = self.advance_cutoff_on(c, now)?;
            let result = operation(c, cutoff);
            let result = match result {
                Err(
                    error @ (LogError::RelayMailboxUnavailable
                    | LogError::ConversationRetiring
                    | LogError::StaleCursor
                    | LogError::RelayCapacityUnavailable
                    | LogError::RelayEventTooLarge),
                ) => Err(error),
                Err(error) => return Err(error),
                Ok(value) => Ok(value),
            };
            fault_cut(c, "commit")?;
            let after_visibility: i64 = c
                .prepare_cached(
                    "SELECT inventory_visibility_epoch FROM relay_runtime WHERE singleton=1",
                )?
                .query_row([], |r| r.get(0))?;
            Ok((
                result,
                c.total_changes() != before,
                visibility != after_visibility,
            ))
        })?;
        if changed {
            self.work_changes
                .send_modify(|generation| *generation = generation.wrapping_add(1));
        }
        if changed && (visible_writes || visible_changed) {
            self.changes
                .send_modify(|generation| *generation = generation.wrapping_add(1));
        }
        result
    }
}

impl IndexedRelayState {
    pub(super) fn eligible_on(
        &self,
        c: &Connection,
        conv: &ConversationId,
        cutoff: Option<u64>,
    ) -> Result<Option<MailboxMetadata>, LogError> {
        Ok(self.eligible_observation_on(c, conv, cutoff)?.metadata)
    }
    pub(super) fn eligible_observation_on(
        &self,
        c: &Connection,
        conv: &ConversationId,
        cutoff: Option<u64>,
    ) -> Result<MailboxObservation, LogError> {
        self.ensure_short_scope_available(c, conv)?;
        let mut observation = self.observe_mailbox_on(c, conv)?;
        observation.metadata = Self::eligible_metadata(observation.metadata, cutoff)?;
        Ok(observation)
    }
    pub(super) fn eligible_metadata(
        metadata: Option<MailboxMetadata>,
        cutoff: Option<u64>,
    ) -> Result<Option<MailboxMetadata>, LogError> {
        if let Some(m) = metadata {
            if m.retained.retiring {
                return Err(LogError::ConversationRetiring);
            }
            if cutoff.is_some_and(|cutoff| m.first_seen <= cutoff) {
                return Err(LogError::RelayMailboxUnavailable);
            }
        }
        Ok(metadata)
    }
    #[cfg(test)]
    pub(crate) fn mailbox_metadata_at(
        &self,
        conv: &ConversationId,
        now: u64,
    ) -> Result<Option<MailboxMetadata>, LogError> {
        self.policy_transaction(now, |c, cutoff| self.eligible_on(c, conv, cutoff))
    }
    #[cfg(test)]
    pub(crate) fn retained_event_at(
        &self,
        id: &EventId,
        now: u64,
    ) -> Result<Option<Event>, LogError> {
        self.policy_transaction(now, |c, cutoff| {
            let Some(conv) = self.repository.event_conversation_on(c, id)? else {
                return Ok(None);
            };
            self.eligible_on(c, &conv, cutoff)?
                .ok_or_else(|| invalid("retained relay event lacks arrival"))?;
            self.repository.get_on(c, id)
        })
    }
    pub(crate) fn durable_have_at(
        &self,
        conv: &ConversationId,
        id: &EventId,
        now: u64,
    ) -> Result<bool, LogError> {
        self.policy_transaction(now, |c, cutoff| {
            if self.eligible_on(c, conv, cutoff)?.is_none() {
                return Ok(false);
            }
            self.repository.retained_in_scope_on(c, conv, id)
        })
    }
    #[cfg(test)]
    pub(crate) fn policy_view_at(
        &self,
        conv: &ConversationId,
        now: u64,
    ) -> Result<Option<RelayPolicyView>, LogError> {
        self.policy_transaction(now, |c, cutoff| {
            let Some(metadata) = self.eligible_on(c, conv, cutoff)? else {
                return Ok(None);
            };
            Ok(Some(RelayPolicyView {
                repository: self.repository.policy_view_on(c, conv)?,
                conversation: *conv,
                cutoff,
                first_seen: metadata.first_seen,
            }))
        })
    }
    #[cfg(test)]
    pub(crate) fn validate_policy_view_at(
        &self,
        view: &RelayPolicyView,
        now: u64,
    ) -> Result<(), LogError> {
        self.policy_transaction(now, |c, cutoff| {
            // Compare policy identity before interpreting a newer scope's job.
            if cutoff != view.cutoff {
                return Err(LogError::StaleCursor);
            }
            let arrival = self.arrival_on(c, &view.conversation)?;
            if arrival.is_none_or(|a| a.pending || a.first_seen != view.first_seen) {
                return Err(LogError::StaleCursor);
            }
            // Repository binding includes actual connection, lease, UUID, domain
            // and destructive epoch. Append/touch do not retire a finite view.
            self.repository
                .validate_policy_view_on(c, &view.repository, &view.conversation)?;
            let metadata = match self.eligible_on(c, &view.conversation, cutoff) {
                Ok(Some(m)) => m,
                Ok(None)
                | Err(LogError::ConversationRetiring | LogError::RelayMailboxUnavailable) => {
                    return Err(LogError::StaleCursor);
                }
                Err(error) => return Err(error),
            };
            if cutoff != view.cutoff || metadata.first_seen != view.first_seen {
                return Err(LogError::StaleCursor);
            }
            Ok(())
        })
    }
}
