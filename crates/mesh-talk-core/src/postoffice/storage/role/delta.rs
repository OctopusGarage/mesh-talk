//! Finite append-only mailbox prefixes qualified by current relay policy.
use super::*;
use crate::postoffice::browser_mail_page::{BrowserMail, BrowserMailPage};
use mesh_talk_protocol::mailbox::delta::{DeltaError, DeltaSelection};

use mesh_talk_protocol::mailbox::rpc::{MailboxCursor, MailboxDeltaPage};

use mesh_talk_protocol::mailbox::watch::MailboxWatchToken;

const SELECT_DELTA: &str = "SELECT commit_ordinal,id FROM retained_events INDEXED BY retained_events_commit WHERE domain=?1 AND conversation=?2 AND commit_ordinal>=?3 AND commit_ordinal<?4 ORDER BY commit_ordinal,id LIMIT ?5";

impl IndexedRelayState {
    /// Resolve a committed event's receipt in the eligible LAN mailbox.
    pub(crate) fn browser_mail_receipt(
        &self,
        scope: &ConversationId,
        id: &EventId,
    ) -> Result<Option<(i64, u64)>, LogError> {
        Ok(self
            .browser_mail_entry(scope, id)?
            .map(|(_, cursor, expires)| (cursor, expires)))
    }

    fn browser_mail_entry(
        &self,
        scope: &ConversationId,
        id: &EventId,
    ) -> Result<Option<(Event, i64, u64)>, LogError> {
        let now = crate::postoffice::network::unix_now();
        self.session_transaction(now, None, |connection, cutoff| {
            let Some(mailbox) = self.eligible_on(connection, scope, cutoff)? else {
                return Ok(None);
            };
            let ordinal = connection.prepare_cached(
                "SELECT commit_ordinal FROM retained_events WHERE domain=?1 AND conversation=?2 AND id=?3",
            )?.query_row(
                params![RELAY_EVENTS.0.as_slice(), scope.as_bytes().as_slice(), id.as_bytes().as_slice()],
                |row| row.get::<_, i64>(0),
            ).optional()?;
            let Some(ordinal) = ordinal else {
                return Ok(None);
            };
            let event = self.repository.get_on(connection, id)?.ok_or(LogError::StaleCursor)?;
            let expires = mailbox
                .first_seen
                .saturating_add(crate::postoffice::MAX_RELAY_AGE.as_secs())
                .saturating_mul(1000);
            let next = ordinal.checked_add(1).ok_or(LogError::RepositoryCounterExhausted)?;
            Ok(Some((event, next, expires)))
        })
    }

    /// One exact, still eligible row. Never page or move a history cursor here.
    pub(crate) fn live_mail(
        &self,
        scope: &ConversationId,
        id: &EventId,
    ) -> Result<Option<BrowserMail>, LogError> {
        let Some((event, cursor, expires_ms)) = self.browser_mail_entry(scope, id)? else {
            return Ok(None);
        };
        Ok(Some(BrowserMail {
            id: *id.as_bytes(),
            cursor,
            wire: bincode::serialize(&event)
                .map_err(|_| invalid("invalid stored mailbox event"))?,
            expires_ms,
        }))
    }

    pub(crate) fn browser_mail_page(
        &self,
        scope: &ConversationId,
        after: i64,
    ) -> Result<BrowserMailPage, LogError> {
        let now = crate::postoffice::network::unix_now();
        self.session_transaction(now, None, |connection, cutoff| {
            let mut page = BrowserMailPage::default();
            let Some(mailbox) = self.eligible_on(connection, scope, cutoff)? else {
                return Ok(page);
            };
            let expires_ms = mailbox
                .first_seen
                .saturating_add(crate::postoffice::MAX_RELAY_AGE.as_secs())
                .saturating_mul(1000);
            let mut statement = connection.prepare_cached(
                "SELECT commit_ordinal,id FROM retained_events INDEXED BY retained_events_commit
                 WHERE domain=?1 AND conversation=?2 AND commit_ordinal>=?3
                 ORDER BY commit_ordinal,id LIMIT ?4",
            )?;
            let mut rows = statement.query(params![
                RELAY_EVENTS.0.as_slice(),
                scope.as_bytes().as_slice(),
                after,
                BrowserMailPage::scan_limit(),
            ])?;
            while let Some(row) = rows.next()? {
                let ordinal: i64 = row.get(0)?;
                let id = EventId::new(row.get(1)?);
                let event = self
                    .repository
                    .get_on(connection, &id)?
                    .ok_or(LogError::StaleCursor)?;
                let wire = bincode::serialize(&event)
                    .map_err(|_| invalid("invalid stored mailbox event"))?;
                let next = ordinal
                    .checked_add(1)
                    .ok_or(LogError::RepositoryCounterExhausted)?;
                if !page.append(*id.as_bytes(), next, wire, expires_ms) {
                    break;
                }
            }
            Ok(page)
        })
    }

    pub(crate) fn mailbox_watch_snapshot_at(
        &self,
        scopes: &[ConversationId],
        now: u64,
    ) -> Result<Vec<MailboxWatchToken>, LogError> {
        if scopes.len() > 64
            || scopes
                .iter()
                .enumerate()
                .any(|(i, c)| scopes[..i].contains(c))
        {
            return Err(LogError::InvalidPageBudget);
        }
        self.profile.database().read(|c| {
            require_ready(c)?;
            let uuid: Vec<u8> = c
                .prepare_cached("SELECT store_uuid FROM mesh_database_metadata WHERE singleton=1")?
                .query_row([], |r| r.get(0))?;
            let store_uuid: [u8; 16] = uuid
                .try_into()
                .map_err(|_| invalid("invalid mailbox store identity"))?;
            let durable_cutoff: Option<Vec<u8>> = c
                .prepare_cached("SELECT expired_cutoff FROM relay_runtime WHERE singleton=1")?
                .query_row([], |r| r.get(0))?;
            let durable_cutoff = durable_cutoff.map(decode_time).transpose()?;
            scopes
                .iter()
                .map(|conv| {
                    let MailboxObservation {
                        metadata,
                        epoch,
                        revision,
                    } = self.observe_mailbox_on(c, conv)?;
                    let short_live = crate::postoffice::opaque::RelayMailbox::short_expiry(conv)
                        .is_none_or(|deadline| deadline > now);
                    let retained = match self.ensure_short_scope_available(c, conv) {
                        Ok(()) => short_live,
                        Err(LogError::RelayMailboxUnavailable) => false,
                        Err(error) => return Err(error),
                    };
                    let first_seen = metadata
                        .filter(|m| {
                            retained
                                && !m.retained.retiring
                                && durable_cutoff.is_none_or(|cutoff| m.first_seen > cutoff)
                                && m.first_seen
                                    .saturating_add(crate::postoffice::MAX_RELAY_AGE.as_secs())
                                    > now
                        })
                        .map(|m| m.first_seen);
                    Ok(MailboxWatchToken {
                        store_uuid,
                        conversation: *conv,
                        epoch,
                        first_seen,
                        revision,
                    })
                })
                .collect()
        })
    }

    /// An authenticated capability probe only asks whether this mailbox can
    /// currently serve requests. No finite view or watermark survives this
    /// check. Delta and body requests requalify their own scope.
    pub(crate) fn check_mailbox_probe_at(
        &self,
        scope: &ConversationId,
        now: u64,
    ) -> Result<(), LogError> {
        self.session_transaction(now, None, |c, cutoff| {
            self.eligible_on(c, scope, cutoff).map(|_| ())
        })
    }

    fn mailbox_cursor_on(
        &self,
        c: &Connection,
        conv: &ConversationId,
        cutoff: Option<u64>,
    ) -> Result<MailboxCursor, LogError> {
        let MailboxObservation {
            metadata: mailbox,
            epoch,
            revision,
        } = self.eligible_observation_on(c, conv, cutoff)?;
        let uuid: Vec<u8> = c
            .prepare_cached("SELECT store_uuid FROM mesh_database_metadata WHERE singleton=1")?
            .query_row([], |r| r.get(0))?;
        let after: i64 = c
            .prepare_cached("SELECT coalesce(max(commit_ordinal)+1,0) FROM retained_events INDEXED BY retained_events_commit WHERE domain=?1 AND conversation=?2")?
            .query_row(params![RELAY_EVENTS.0.as_slice(), conv.as_bytes().as_slice()], |r| r.get(0))?;
        if after < 0 {
            return Err(invalid("negative mailbox checkpoint authority"));
        }
        Ok(MailboxCursor {
            store_uuid: uuid
                .try_into()
                .map_err(|_| invalid("invalid mailbox store identity"))?,
            conversation: *conv,
            epoch,
            first_seen: mailbox.map(|m| m.first_seen),
            revision,
            after,
            window: None,
        })
    }

    pub(crate) fn mailbox_delta_page_at(
        &self,
        conv: &ConversationId,
        prior: Option<&MailboxCursor>,
        limit: usize,
        now: u64,
    ) -> Result<MailboxDeltaPage, LogError> {
        crate::eventlog::sync::network::IdPageBudget {
            ids: limit,
            examined: limit,
        }
        .validate()?;
        self.session_transaction(now, None, |c, cutoff| {
            let current = self.mailbox_cursor_on(c, conv, cutoff)?;
            let mut scan =
                match DeltaSelection::open(&current, prior, limit).map_err(delta_error)? {
                    DeltaSelection::Unchanged(page) => return Ok(page),
                    DeltaSelection::Scan(scan) => scan,
                };
            let mut stmt = c.prepare_cached(SELECT_DELTA)?;
            let mut rows = stmt.query(params![
                RELAY_EVENTS.0.as_slice(),
                conv.as_bytes().as_slice(),
                scan.lower(),
                scan.upper(),
                scan.query_limit(),
            ])?;
            while let Some(row) = rows.next()? {
                if !scan.accept_row() {
                    break;
                }
                let ordinal: i64 = row.get(0)?;
                let id: Vec<u8> = row.get(1)?;
                let id = EventId::new(
                    id.try_into()
                        .map_err(|_| invalid("invalid mailbox event identity"))?,
                );
                scan.push(ordinal, id).map_err(delta_error)?;
            }
            Ok(scan.finish())
        })
    }

    pub(crate) fn mailbox_delta_events_at(
        &self,
        conv: &ConversationId,
        cursor: &MailboxCursor,
        ids: &[EventId],
        max_bytes: usize,
        now: u64,
    ) -> Result<Vec<Event>, LogError> {
        if ids.len() > 1500 || max_bytes == 0 || max_bytes > crate::transport::MAX_PLAINTEXT {
            return Err(LogError::InvalidPageBudget);
        }
        self.session_transaction(now, None, |c, cutoff| {
            let current = self.mailbox_cursor_on(c, conv, cutoff)?;
            if !cursor.accepts(&current) { return Err(LogError::StaleCursor); }
            let mut encoded = 0usize;
            let mut allocated = 0usize;
            // Check every selected scalar before reading the first body. No
            // supplied ID can escape its mailbox or the delivered prefix.
            for id in ids {
                let sizes: Option<(i64,i64)> = c.prepare_cached("SELECT encoded_bytes,stored_bytes FROM retained_events WHERE domain=?1 AND id=?2 AND conversation=?3 AND commit_ordinal<?4")?.query_row(params![RELAY_EVENTS.0.as_slice(), id.as_bytes().as_slice(),conv.as_bytes().as_slice(),cursor.after], |r| Ok((r.get(0)?,r.get(1)?))).optional()?;
                let (wire, stored) = sizes.ok_or(LogError::StaleCursor)?;
                let wire = usize::try_from(wire).map_err(|_| invalid("negative mailbox wire size"))?;
                let stored = usize::try_from(stored).map_err(|_| invalid("negative mailbox stored size"))?;
                encoded = encoded.checked_add(wire).ok_or(LogError::RepositoryCounterExhausted)?;
                allocated = stored.checked_mul(3).and_then(|n| n.checked_add(std::mem::size_of::<Event>())).and_then(|n| n.checked_add(allocated)).ok_or(LogError::RepositoryCounterExhausted)?;
            }
            if encoded > max_bytes { return Err(LogError::PageBudgetTooSmall { required: encoded }); }
            if allocated > 4 * 1024 * 1024 { return Err(LogError::PageBudgetTooSmall { required: allocated }); }
            ids.iter().map(|id| self.repository.get_on(c,id)?.ok_or(LogError::StaleCursor)).collect()
        })
    }
}

fn delta_error(error: DeltaError) -> LogError {
    match error {
        DeltaError::InvalidLimit => LogError::InvalidPageBudget,
        DeltaError::OrdinalExhausted => LogError::RepositoryCounterExhausted,
        DeltaError::InvalidOrdinal => LogError::StaleCursor,
    }
}

#[cfg(test)]
mod tests;
