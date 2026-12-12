//! Participant accessors. Collectors are explicit compatibility operations;
//! ordinary event reads and network export do not retain their results here.
use super::pages::PageBudget;
use super::*;
use std::collections::{HashMap, HashSet};
impl EventRepository {
    pub(crate) fn committed_headers_page(
        &self,
        after: Option<i64>,
        limit: usize,
    ) -> Result<Vec<CommittedHeader>, LogError> {
        if !(1..=128).contains(&limit) || after.is_some_and(|n| n < 0) {
            return Err(LogError::InvalidPageBudget);
        }
        self.database.read(|c| {
            let columns = HEADER_COLUMNS.split(',').map(|s| format!("e.{s}"))
                .collect::<Vec<_>>().join(",");
            let mut statement = c.prepare(&format!(
                "SELECT {columns},e.commit_ordinal,s.lifecycle FROM retained_events e JOIN event_conversations s ON s.domain=e.domain AND s.conversation=e.conversation WHERE e.domain=?1 AND e.commit_ordinal>?2 ORDER BY e.commit_ordinal LIMIT ?3"
            ))?;
            let mut rows = statement.query(params![self.domain.0.as_slice(), after.unwrap_or(-1), limit as i64])?;
            let mut result = Vec::new();
            while let Some(row) = rows.next()? {
                let lifecycle: i64 = row.get(13)?;
                if !(0..=1).contains(&lifecycle) { return Err(corrupt("invalid discovery lifecycle")); }
                result.push(CommittedHeader { ordinal: nonnegative(row.get(12)?)?, header: read_header(row)?, active: lifecycle == 0 });
            }
            Ok(result)
        })
    }
    pub(crate) fn sync(&self) -> Result<(), LogError> {
        // FULL-synchronous transactions already committed their WAL. Retain the
        // delivery boundary's fault check without a checkpoint or history scan.
        self.database.read(|_| Ok(()))
    }
    pub(crate) fn append_with_precommit(
        &self,
        event: &Event,
        precommit: impl FnOnce() -> Result<(), LogError>,
    ) -> Result<AppendOutcome, LogError> {
        self.database.transaction(|tx| {
            match self.append_with_gate_on(tx, event, |_| {
                precommit()?;
                Ok(AppendGate::<std::convert::Infallible>::Accept)
            })? {
                GatedAppend::Accepted(outcome) => Ok(outcome),
                GatedAppend::Blocked(never) => match never {},
            }
        })
    }
    pub(crate) fn collect_events(
        &self,
        conversation: &ConversationId,
    ) -> Result<Vec<Event>, LogError> {
        self.project_events(conversation, |event| event)
    }
    pub(crate) fn project_events<T>(
        &self,
        conversation: &ConversationId,
        mut project: impl FnMut(Event) -> T,
    ) -> Result<Vec<T>, LogError> {
        let mut result = Vec::new();
        let mut after = None;
        let mut budget = PageBudget::default();
        loop {
            let page = match self.events_page(conversation, after.as_ref(), budget) {
                Err(LogError::PageBudgetTooSmall { required }) => {
                    budget = PageBudget {
                        rows: 1,
                        bytes: required,
                    };
                    continue;
                }
                result => result?,
            };
            result.extend(page.items.into_iter().map(&mut project));
            after = page.next;
            if after.is_none() {
                return Ok(result);
            }
            budget = PageBudget::default();
        }
    }
    pub(crate) fn collect_conversations(&self) -> Result<Vec<ConversationId>, LogError> {
        let mut result = Vec::new();
        let mut after = None;
        loop {
            let page = self.conversations_page(after.as_ref(), PageBudget::default())?;
            result.extend(page.items.into_iter().map(|m| m.conversation));
            after = page.next;
            if after.is_none() {
                return Ok(result);
            }
        }
    }
    pub(crate) fn collect_ids(&self) -> Result<Vec<EventId>, LogError> {
        let mut result = Vec::new();
        for conversation in self.collect_conversations()? {
            let mut after = None;
            loop {
                let page = self.ids_page(&conversation, after.as_ref(), PageBudget::default())?;
                result.extend(page.items);
                after = page.next;
                if after.is_none() {
                    break;
                }
            }
        }
        Ok(result)
    }
    pub(crate) fn collect_author_maxima(
        &self,
        conversation: &ConversationId,
    ) -> Result<HashMap<Author, u64>, LogError> {
        let mut result = HashMap::new();
        let mut after = None;
        loop {
            let page =
                self.author_maxima_page(conversation, after.as_ref(), PageBudget::default())?;
            result.extend(page.items.into_iter().map(|m| (m.author, m.max_seq)));
            after = page.next;
            if after.is_none() {
                return Ok(result);
            }
        }
    }
    pub(crate) fn message_keys_after(
        &self,
        conversation: ConversationId,
        author: Author,
        after: Option<(u64, EventId)>,
        limit: usize,
    ) -> Result<Vec<(u64, EventId)>, LogError> {
        self.database.read(|c| {
            self.require_active_on(c, &conversation)?;
            let select = |condition: &str, remaining: usize| -> Result<Vec<_>, LogError> {
                let mut selected = Vec::new();
                if remaining == 0 { return Ok(selected); }
                // Each covering kind range reads at most the remaining page.
                // Bound both inputs before merging; a mixed-kind ORDER BY over
                // the whole history would defeat the custody scan budget.
                let range = |kind: EventKind| format!(
                    "SELECT lamport,id FROM retained_events WHERE domain=?1 AND conversation=?2 AND author=?3 AND kind={} AND {condition} ORDER BY lamport,id LIMIT ?6", kind as u8
                );
                let mut statement = c.prepare_cached(&format!(
                    "SELECT lamport,id FROM ({}) UNION ALL SELECT lamport,id FROM ({}) ORDER BY lamport,id LIMIT ?6",
                    range(EventKind::Message), range(EventKind::FileManifest)
                ))?;
                let mut rows = statement.query(params![
                    self.domain.0.as_slice(), conversation.as_bytes().as_slice(),
                    author.ed25519_pub().as_slice(),
                    after.map_or(0, |value| value.0).to_be_bytes().as_slice(),
                    after.map_or([0;32], |value| *value.1.as_bytes()).as_slice(), integer(remaining)?,
                ])?;
                while let Some(row) = rows.next()? {
                    selected.push((u64::from_be_bytes(blob(row,0)?), EventId::new(blob(row,1)?)));
                }
                Ok(selected)
            };
            let mut result = select(if after.is_some() { "(lamport,id)>(?4,?5)" } else { "1" }, limit)?;
            // Custody retry cursors rotate. A second disjoint covering range
            // fills only the remaining budget; no COUNT, body read or duplicate.
            let remaining = limit - result.len();
            if after.is_some() && remaining > 0 {
                result.extend(select("(lamport,id)<=(?4,?5)", remaining)?);
            }
            Ok(result)
        })
    }

    pub(crate) fn retain_conversations(
        &self,
        keep: &HashSet<ConversationId>,
    ) -> Result<usize, LogError> {
        let conversations = self.collect_conversations()?;
        let removed = self.database.transaction(|tx| {
            let mut removed = 0usize;
            for conversation in conversations {
                if !keep.contains(&conversation) {
                    removed = removed
                        .checked_add(self.drop_conversation_on(tx, &conversation)?)
                        .ok_or(LogError::RepositoryCounterExhausted)?;
                }
            }
            Ok(removed)
        })?;
        self.reap_payload_files()?;
        Ok(removed)
    }
    #[cfg(test)]
    pub(crate) fn before_mutation(&mut self, hook: Box<dyn FnOnce() + Send + Sync>) {
        *self.before_mutation.get_mut().unwrap() = Some(hook);
    }
}
