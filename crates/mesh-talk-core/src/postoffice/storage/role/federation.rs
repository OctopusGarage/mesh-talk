//! Session authority, exact origin lookup and acceptance share one transaction.
use super::*;
use crate::postoffice::storage::federation::{OriginCursor, SessionLease};
pub(crate) struct OriginCorrectionProgress {
    pub examined: usize,
    pub after: Option<OriginCursor>,
    /// Maintenance finishes one local retirement before it selects another.
    /// This mailbox is still advertised by the peer but cannot be opened here.
    pub retiring: Option<ConversationId>,
}
impl IndexedRelayState {
    pub(crate) fn record_with_session_at(
        &self,
        event: &Event,
        now: u64,
        session: &SessionLease,
    ) -> Result<AppendOutcome, LogError> {
        let result = if !session.belongs_to(&self.profile) {
            Err(LogError::StaleCursor)
        } else {
            self.session_policy_transaction(now, session, true, |c, cutoff| {
                let origin = session.origin_on(c, &event.conversation_id, now)?;
                self.record_on(c, cutoff, event, now, origin)
            })
        };
        // Count only after final session authority and commit/rollback finish.
        self.observe_ingest(&result);
        // session_policy_transaction already wakes the mailbox change
        // watch after commit. Bulk repair must not evict directed traffic
        // from the 64-ID broadcast or compete for expedited uploads.
        if matches!(result, Ok(AppendOutcome::Appended)) {
            self.live.note_repair(event.id, std::time::Instant::now());
        }
        result
    }
    pub(crate) fn correct_known_origins_at(
        &self,
        session: &SessionLease,
        after: Option<&OriginCursor>,
        examined: usize,
        now: u64,
    ) -> Result<OriginCorrectionProgress, LogError> {
        if !session.belongs_to(&self.profile) {
            return Err(LogError::StaleCursor);
        }
        self.session_policy_transaction(now, session, true, |c, _| {
            let page = session.origins_page_on(c, after, examined, now)?;
            let mut retiring = None;
            for (id, first) in &page.entries {
                let Some(prior) = self.mailbox_on(c, id)? else { continue };
                if prior.retained.retiring {
                    retiring = Some(*id);
                } else if *first < prior.first_seen
                    && crate::postoffice::opaque::RelayMailbox::short_expiry(id).is_none()
                {
                    // A short attachment encodes its deadline in the legacy
                    // horizon. As on ingest, keep the actual local admission.
                    c.execute(
                        "UPDATE relay_mailboxes SET first_seen=?3 WHERE domain=?1 AND conversation=?2",
                        params![RELAY_ARRIVALS.as_slice(), id.as_bytes().as_slice(), first.to_be_bytes().as_slice()],
                    )?;
                    inventory::invalidate_visibility_on(c)?;
                }
            }
            self.advance_cutoff_on(c, now)?;
            Ok(OriginCorrectionProgress { examined: page.entries.len(), after: page.after, retiring })
        })
    }
}
