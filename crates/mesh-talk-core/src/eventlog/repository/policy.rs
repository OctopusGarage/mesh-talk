//! Narrow role-policy identities and exact scope lookup, never body reads.
use super::*;
#[cfg(test)]
#[derive(Clone, Copy, PartialEq, Eq)]
struct Binding {
    store_uuid: [u8; 16],
    domain: EventDomainId,
    conversation: ConversationId,
    epoch: i64,
}
#[cfg(test)]
pub(crate) struct RepositoryPolicyView {
    binding: Binding,
    _lease: RepositoryOwner,
}
impl EventRepository {
    pub(crate) fn uses_database(&self, database: &EncryptedDatabase) -> bool {
        std::ptr::eq(&*self.database, database)
    }

    /// A retained offer can be checked again after another owner releases
    /// its guard. Reuse only the last active scope on this leased repository.
    #[track_caller]
    pub(crate) fn event_conversation(
        &self,
        id: &EventId,
    ) -> Result<Option<ConversationId>, LogError> {
        self.database
            .read(|c| self.active_event_conversation_on(c, id))
    }

    /// The caller must hold this repository's database guard. Keep the same
    /// retirement and committed-source checks as the scalar read.
    pub(crate) fn active_event_conversation_on(
        &self,
        c: &Connection,
        id: &EventId,
    ) -> Result<Option<ConversationId>, LogError> {
        let source = self.committed_source_on(c)?;
        if let Some(current) = source
            && let Ok(last) = self.last_active_event.try_lock()
            && let Some((recorded, event, conversation)) = *last
            && recorded == current
            && event == *id
        {
            return Ok(Some(conversation));
        }
        let Some(conversation) = self.event_conversation_on(c, id)? else {
            return Ok(None);
        };
        self.require_active_on(c, &conversation)?;
        if let Some(source) = source
            && let Ok(mut last) = self.last_active_event.try_lock()
        {
            *last = Some((source, *id, conversation));
        }
        Ok(Some(conversation))
    }

    /// Select scope metadata only. Any later publication must reacquire its
    /// own live evidence after releasing this connection.
    #[track_caller]
    pub(in crate::eventlog) fn event_conversation_page(
        &self,
        ids: &[EventId],
    ) -> Result<Vec<Option<ConversationId>>, LogError> {
        self.database.read(|c| {
            let mut active = std::collections::HashSet::with_capacity(ids.len());
            let mut page = Vec::with_capacity(ids.len());
            for id in ids {
                let scope = self.event_conversation_on(c, id)?;
                if let Some(channel) = scope
                    && active.insert(channel)
                {
                    self.require_active_on(c, &channel)?;
                }
                page.push(scope);
            }
            Ok(page)
        })
    }

    #[track_caller]
    pub(in crate::eventlog) fn page_in_conversation(
        &self,
        expected: ConversationId,
        ids: &[EventId],
        #[cfg(test)] check_read: impl Fn(&EventId) -> Result<(), LogError>,
    ) -> Result<bool, LogError> {
        self.database.read(|c| {
            for (index, id) in ids.iter().enumerate() {
                #[cfg(test)]
                check_read(id)?;
                let Some(actual) = self.event_conversation_on(c, id)? else {
                    return Ok(false);
                };
                // The connection excludes retirement throughout this page.
                // A foreign scope can itself be retiring: propagate that
                // error before returning a mismatch, as the scalar read does.
                if index == 0 || actual != expected {
                    self.require_active_on(c, &actual)?;
                }
                if actual != expected {
                    return Ok(false);
                }
            }
            Ok(true)
        })
    }

    /// Physical membership only. The caller checks current mailbox eligibility.
    pub(crate) fn retained_in_scope_on(
        &self,
        c: &Connection,
        conv: &ConversationId,
        id: &EventId,
    ) -> Result<bool, LogError> {
        Ok(c.prepare_cached(SELECT_SCOPED_RETAINED_ID)?
            .exists(params![
                self.domain.0.as_slice(),
                conv.as_bytes().as_slice(),
                id.as_bytes().as_slice()
            ])?)
    }

    pub(crate) fn event_conversation_on(
        &self,
        c: &Connection,
        id: &EventId,
    ) -> Result<Option<ConversationId>, LogError> {
        let value: Option<Vec<u8>> = c
            .prepare_cached("SELECT conversation FROM retained_events WHERE domain=?1 AND id=?2")?
            .query_row(
                params![self.domain.0.as_slice(), id.as_bytes().as_slice()],
                |r| r.get(0),
            )
            .optional()?;
        value
            .map(|v| {
                Ok(ConversationId::new(
                    v.try_into().map_err(|_| corrupt("invalid event scope"))?,
                ))
            })
            .transpose()
    }
    #[cfg(test)]
    pub(crate) fn policy_view_on(
        &self,
        c: &Connection,
        conv: &ConversationId,
    ) -> Result<RepositoryPolicyView, LogError> {
        self.require_retirement_connection_on(c)?;
        self.require_active_on(c, conv)?;
        Ok(RepositoryPolicyView {
            binding: Binding {
                store_uuid: self.store_uuid,
                domain: self.domain,
                conversation: *conv,
                epoch: self.network_epoch_on(c, conv)?,
            },
            _lease: self.database.clone(),
        })
    }
    #[cfg(test)]
    pub(crate) fn validate_policy_view_on(
        &self,
        c: &Connection,
        view: &RepositoryPolicyView,
        conv: &ConversationId,
    ) -> Result<(), LogError> {
        self.require_retirement_connection_on(c)?;
        let expected = Binding {
            store_uuid: self.store_uuid,
            domain: self.domain,
            conversation: *conv,
            epoch: self.network_epoch_on(c, conv)?,
        };
        if expected != view.binding || self.scope_on(c, conv)?.is_some_and(|s| s.lifecycle == 1) {
            return Err(LogError::StaleCursor);
        }
        Ok(())
    }
}
